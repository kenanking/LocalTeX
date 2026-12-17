//! Shared, resumable release asset downloads. Call only on a background thread.
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const API: &str = "https://api.github.com/repos/kenanking/LocalTeX/releases";
pub const RELEASES: &str = "https://github.com/kenanking/LocalTeX/releases/download";

#[derive(Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub size: u64,
    pub digest: Option<String>,
}

impl ReleaseAsset {
    pub fn sha256(&self) -> Result<&str> {
        self.digest
            .as_deref()
            .and_then(|s| s.strip_prefix("sha256:"))
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .context("missing SHA-256 digest")
    }
}

pub fn agent() -> ureq::Agent {
    let timeout = Some(Duration::from_secs(20));
    ureq::Agent::config_builder()
        .https_only(true)
        .user_agent(concat!("LocalTeX/", env!("CARGO_PKG_VERSION")))
        .timeout_resolve(timeout)
        .timeout_connect(timeout)
        // ureq also checks the preceding phase's deadline on each body read.
        // Keep a stalled read bounded without capping a healthy long transfer.
        .timeout_send_request(timeout)
        .timeout_recv_body(timeout)
        .build()
        .into()
}

pub fn metadata(url: &str) -> Result<Vec<u8>> {
    Ok(agent()
        .get(url)
        .config()
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .call()?
        .body_mut()
        .with_config()
        .limit(1024 * 1024)
        .read_to_vec()?)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Phase {
    #[default]
    Idle,
    Downloading,
    Pausing,
    Paused,
    Verifying,
    Installing,
    Failed(Problem),
}

impl Phase {
    pub fn busy(self) -> bool {
        matches!(
            self,
            Self::Downloading | Self::Pausing | Self::Verifying | Self::Installing
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Problem {
    Network,
    Integrity,
    Space,
    Write,
    Install,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl Problem {
    pub fn from_error(err: &anyhow::Error) -> Self {
        eprintln!("localtex: {err:#}");
        if let Some(problem) = err.downcast_ref::<Self>() {
            *problem
        } else if let Some(io) = err.downcast_ref::<std::io::Error>() {
            match io.kind() {
                std::io::ErrorKind::StorageFull => Self::Space,
                _ => Self::Write,
            }
        } else {
            Self::Install
        }
    }
}

#[derive(Default)]
pub struct Transfer {
    pub phase: Phase,
    pub received: u64,
    pub previous: u64,
    pause: Arc<AtomicBool>,
}

pub enum Event {
    Bytes(u64),
    Phase(Phase),
}

pub struct Reporter {
    pause: Arc<AtomicBool>,
    sender: async_channel::Sender<Event>,
}

impl Reporter {
    pub fn report(&self, event: Event) {
        let _ = self.sender.try_send(event);
    }
}

impl Transfer {
    pub fn start(&mut self) -> (Reporter, async_channel::Receiver<Event>) {
        self.phase = Phase::Downloading;
        self.pause.store(false, Ordering::Relaxed);
        let (sender, receiver) = async_channel::unbounded();
        (
            Reporter {
                pause: self.pause.clone(),
                sender,
            },
            receiver,
        )
    }

    pub fn pause(&mut self) {
        if self.phase == Phase::Downloading {
            self.pause.store(true, Ordering::Relaxed);
            self.phase = Phase::Pausing;
        }
    }

    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Bytes(n) => {
                self.previous = self.received;
                self.received = n;
            }
            Event::Phase(phase) => self.phase = phase,
        }
    }
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut out, "{byte:02x}").unwrap();
    }
    out
}

pub fn file_hash(path: &Path) -> Result<String> {
    hash_file(&mut File::open(path)?)
}

pub fn hash_file(reader: &mut File) -> Result<String> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 128 * 1024];
    loop {
        let len = reader.read(&mut buffer)?;
        if len == 0 {
            break;
        }
        hash.update(&buffer[..len]);
    }
    Ok(hex(&hash.finalize()))
}

pub fn partial(dir: &Path, hash: &str) -> PathBuf {
    dir.join(format!("{hash}.part"))
}

pub fn received(path: &Path) -> u64 {
    path.metadata().map(|m| m.len()).unwrap_or(0)
}

/// A paused job leaves its digest-specific file in place for the next launch.
pub fn fetch(
    url: &str,
    dir: &Path,
    size: u64,
    hash: &str,
    extra_space: u64,
    progress: &Reporter,
) -> Result<Option<PathBuf>> {
    fs::create_dir_all(dir)?;
    let path = partial(dir, hash);
    let mut offset = received(&path);
    if offset > size {
        fs::remove_file(&path)?;
        offset = 0;
    }
    progress.report(Event::Bytes(offset));
    if let Some(free) = crate::sysmon::drive_stats(dir).1 {
        ensure!(free >= size - offset + extra_space, Problem::Space);
    }
    if offset < size {
        let client = agent();
        let request = || {
            let mut request = client.get(url);
            if offset != 0 {
                request = request.header("Range", format!("bytes={offset}-"));
            }
            request.call()
        };
        let mut response = match request() {
            Ok(response) => response,
            Err(
                ureq::Error::Timeout(_) | ureq::Error::Io(_) | ureq::Error::StatusCode(500..=599),
            ) => {
                if progress.pause.load(Ordering::Relaxed) {
                    return Ok(None);
                }
                request().context(Problem::Network)?
            }
            Err(err) => return Err(err).context(Problem::Network),
        };
        let range = response
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok());
        offset = resume_offset(response.status().as_u16(), range, offset, size)?;
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(offset == 0)
            .append(offset != 0)
            .open(&path)?;
        let mut reader = response.body_mut().as_reader();
        let mut buffer = vec![0; 128 * 1024];
        let mut last = Instant::now();
        while offset < size {
            if progress.pause.load(Ordering::Relaxed) || progress.sender.is_closed() {
                progress.report(Event::Bytes(offset));
                return Ok(None);
            }
            let count = reader.read(&mut buffer).context(Problem::Network)?;
            ensure!(count != 0, Problem::Network);
            ensure!(offset + count as u64 <= size, Problem::Network);
            file.write_all(&buffer[..count])?;
            offset += count as u64;
            if last.elapsed() >= Duration::from_millis(90) {
                progress.report(Event::Bytes(offset));
                last = Instant::now();
            }
        }
        file.sync_all()?;
    }
    progress.report(Event::Bytes(size));
    progress.report(Event::Phase(Phase::Verifying));
    if file_hash(&path)? != hash {
        fs::remove_file(&path)?;
        progress.report(Event::Bytes(0));
        anyhow::bail!(Problem::Integrity);
    }
    Ok(Some(path))
}

fn resume_offset(status: u16, range: Option<&str>, offset: u64, size: u64) -> Result<u64> {
    if status == 200 {
        return Ok(0);
    }
    let expected = format!("bytes {offset}-{}/{size}", size - 1);
    ensure!(status == 206 && range == Some(&expected), Problem::Network);
    Ok(offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_only_appends_the_exact_remainder() {
        assert_eq!(resume_offset(200, None, 20, 100).unwrap(), 0);
        assert_eq!(
            resume_offset(206, Some("bytes 20-99/100"), 20, 100).unwrap(),
            20
        );
        for range in [None, Some("bytes 10-99/100"), Some("bytes 20-89/90")] {
            assert!(resume_offset(206, range, 20, 100).is_err());
        }
    }

    #[test]
    fn insufficient_unpack_space_stops_before_downloading() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let (progress, _rx) = Transfer::default().start();
        let err = fetch("", &root, 1, "small", u64::MAX - 1, &progress).unwrap_err();
        assert_eq!(Problem::from_error(&err), Problem::Space);
        assert!(!partial(&root, "small").exists());
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn a_corrupt_complete_file_is_discarded_before_retry() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&root).unwrap();
        let path = partial(&root, "bad");
        fs::write(&path, b"different").unwrap();
        let (progress, _rx) = Transfer::default().start();
        let err = fetch("", &root, 9, "bad", 0, &progress).unwrap_err();
        assert_eq!(Problem::from_error(&err), Problem::Integrity);
        assert!(!path.exists());
        fs::remove_dir(root).unwrap();
    }
}
