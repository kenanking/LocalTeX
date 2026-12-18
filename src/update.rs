//! Release selection, verification and installer handoff. Only run off the UI thread.
use std::fs::{self, File};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use ring::signature;
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::download::{self, Phase, Problem, ReleaseAsset, Reporter, Transfer};
use crate::identity;
use crate::prefs::{Prefs, UpdateMode};

#[cfg(target_os = "linux")]
pub(crate) mod appimage;

const PUBLIC_KEY: &[u8; 44] = include_bytes!("../resources/update-key.der");
const MAX_PACKAGE: u64 = 512 * 1024 * 1024;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn check_error(problem: Problem) -> &'static str {
    match problem {
        Problem::Network => "update.offline",
        Problem::Integrity => "update.untrusted",
        _ => "update.no_package",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Package {
    Setup,
    Zip,
    AppImage,
    Deb,
    Tar,
}

impl Package {
    pub fn restarts(self) -> bool {
        matches!(self, Self::Setup | Self::AppImage)
    }

    pub fn action_label(self) -> &'static str {
        match self {
            Self::Setup | Self::AppImage => "update.install",
            Self::Deb => "update.open_deb",
            Self::Zip | Self::Tar => "update.open_dir",
        }
    }

    fn detect() -> Result<Self> {
        let exe = std::env::current_exe()?;
        #[cfg(target_os = "windows")]
        {
            let installed = identity::installed_dirs().iter().any(|dir| {
                dir.join("localtex.exe")
                    .as_os_str()
                    .eq_ignore_ascii_case(exe.as_os_str())
            });
            Ok(if installed { Self::Setup } else { Self::Zip })
        }
        #[cfg(target_os = "linux")]
        {
            if appimage::current(&exe).is_some() {
                return Ok(Self::AppImage);
            }
            let installed = exe == Path::new("/usr/bin/localtex")
                && Path::new("/var/lib/dpkg/info/localtex.list").is_file();
            Ok(if installed { Self::Deb } else { Self::Tar })
        }
    }

    fn file_name(self, version: &str) -> Result<String> {
        let arch = match (self, std::env::consts::ARCH) {
            (_, "x86_64") => "x86_64",
            (Self::AppImage | Self::Deb | Self::Tar, "aarch64") => "arm64",
            _ => anyhow::bail!("unsupported architecture"),
        };
        Ok(match self {
            Self::Setup => format!("LocalTeX-v{version}-Windows-{arch}-Setup.exe"),
            Self::Zip => format!("LocalTeX-v{version}-Windows-{arch}-Portable.zip"),
            Self::AppImage => format!("LocalTeX-v{version}-Linux-{arch}.AppImage"),
            Self::Deb => format!("LocalTeX-v{version}-Linux-{arch}.deb"),
            Self::Tar => format!("LocalTeX-v{version}-Linux-{arch}-Portable.tar.gz"),
        })
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
    assets: Vec<ReleaseAsset>,
}

fn stable_version(version: &str) -> Result<Version> {
    let parsed = Version::parse(version)?;
    ensure!(
        parsed.pre.is_empty() && parsed.build.is_empty() && parsed != Version::new(0, 0, 0),
        "not a stable application release"
    );
    Ok(parsed)
}

impl Release {
    fn newer_than(&self, current: &str) -> Result<Option<String>> {
        ensure!(!self.draft && !self.prerelease, "not a published release");
        let version = self
            .tag_name
            .strip_prefix('v')
            .context("invalid release tag")?;
        Ok((stable_version(version)? > Version::parse(current)?).then(|| version.to_owned()))
    }

    fn asset(&self, name: &str) -> Result<&ReleaseAsset> {
        self.assets
            .iter()
            .find(|a| a.name == name)
            .context("missing release asset")
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Update {
    pub version: String,
    pub package: Package,
    pub size: u64,
    pub notes: String,
    sha256: String,
    sums: String,
    signature: Vec<u8>,
}

pub fn check() -> Result<Updater> {
    let raw = download::metadata(&format!("{}/latest", download::API)).context(Problem::Network)?;
    let release: Release = serde_json::from_slice(&raw)?;
    let Some(version) = release.newer_than(VERSION)? else {
        return Ok(Updater {
            status: Status::Current,
            ..Updater::default()
        });
    };
    let package = Package::detect()?;
    let name = package.file_name(&version)?;
    let asset = release.asset(&name)?;
    let signed = |file: &str| {
        release.asset(file).context(Problem::Integrity)?;
        download::metadata(&format!("{}/v{version}/{file}", download::RELEASES))
            .context(Problem::Network)
    };
    let update = Update {
        signature: signed("SHA256SUMS.sig")?,
        sums: String::from_utf8(signed("SHA256SUMS")?).context(Problem::Integrity)?,
        size: asset.size,
        sha256: asset.sha256().context(Problem::Integrity)?.into(),
        notes: release
            .body
            .as_deref()
            .unwrap_or_default()
            .chars()
            .take(4000)
            .collect(),
        package,
        version,
    };
    Updater::from_release(update, &folder(), VERSION, PUBLIC_KEY)
}

fn folder() -> PathBuf {
    identity::data_dir().join("updates")
}

impl Update {
    pub fn same_release(&self, other: &Self) -> bool {
        self.version == other.version
            && self.package == other.package
            && self.sha256 == other.sha256
    }

    fn verify(&self, der: &[u8; 44]) -> Result<String> {
        stable_version(&self.version)?;
        ensure!(
            (1..=MAX_PACKAGE).contains(&self.size),
            "invalid release size"
        );
        // Ed25519 SubjectPublicKeyInfo has a 12-byte prefix followed by the raw key.
        signature::UnparsedPublicKey::new(&signature::ED25519, &der[12..])
            .verify(self.sums.as_bytes(), &self.signature)
            .map_err(|_| anyhow::anyhow!("invalid release signature"))?;
        let name = self.package.file_name(&self.version)?;
        ensure!(
            self.sha256.len() == 64 && self.sha256.bytes().all(|c| c.is_ascii_hexdigit()),
            "invalid asset digest"
        );
        let expected = format!("{}  {name}", self.sha256);
        ensure!(
            self.sums.lines().any(|line| line == expected),
            "asset not in signed checksums"
        );
        Ok(name)
    }

    pub fn download(&self, progress: Reporter) -> Result<bool> {
        let dir = folder();
        let name = self.verify(PUBLIC_KEY).context(Problem::Integrity)?;
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("pending.json"), serde_json::to_vec(self)?)?;
        let url = format!("{}/v{}/{name}", download::RELEASES, self.version);
        let Some(file) = download::fetch(&url, &dir, self.size, &self.sha256, 0, &progress)? else {
            return Ok(false);
        };
        fs::rename(file, dir.join(name))?;
        Ok(true)
    }

    pub fn discard(&self) {
        self.discard_in(&folder());
    }

    fn discard_in(&self, dir: &Path) {
        let pending = dir.join("pending.json");
        // Different package formats share a cache. Only retire our own verified target.
        if let Ok(bytes) = fs::read(&pending)
            && let Ok(saved) = serde_json::from_slice::<Update>(&bytes)
            && self.same_release(&saved)
            && let Ok(name) = self.package.file_name(&self.version)
        {
            let _ = fs::remove_file(pending);
            let _ = fs::remove_file(dir.join(name));
            let _ = fs::remove_file(download::partial(dir, &self.sha256));
        }
    }

    fn verified_file(&self, dir: &Path, key: &[u8; 44]) -> Result<(PathBuf, File)> {
        let name = self.verify(key).context(Problem::Integrity)?;
        let path = dir.join(name);
        let mut options = File::options();
        options.read(true);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Deny modifications and replacement until CreateProcess has opened the image.
            options.share_mode(windows::Win32::Storage::FileSystem::FILE_SHARE_READ.0);
        }
        let mut file = options.open(&path).context(Problem::Integrity)?;
        ensure!(
            file.metadata()?.len() == self.size && download::hash_file(&mut file)? == self.sha256,
            Problem::Integrity
        );
        Ok((path, file))
    }

    pub fn handoff(&self) -> Result<Option<PathBuf>> {
        ensure!(
            self.package == Package::detect().context(Problem::Install)?
                && stable_version(&self.version)? > Version::parse(VERSION)?,
            Problem::Install
        );
        let dir = folder();
        let (path, _guard) = self
            .verified_file(&dir, PUBLIC_KEY)
            .context(Problem::Integrity)?;
        #[cfg(target_os = "linux")]
        if self.package == Package::AppImage {
            appimage::install(self, _guard, &dir).context(Problem::Install)?;
            return Ok(None);
        }
        #[cfg(target_os = "windows")]
        if self.package == Package::Setup {
            let exe = std::env::current_exe().context(Problem::Install)?;
            let app = exe.parent().context(Problem::Install)?;
            let marker = dir.join("installing");
            fs::write(&marker, &self.version).context(Problem::Install)?;
            let spawned = std::process::Command::new(&path)
                .args([
                    "/VERYSILENT",
                    "/SUPPRESSMSGBOXES",
                    "/SP-",
                    "/NORESTART",
                    "/NOCLOSEAPPLICATIONS",
                    "/NORESTARTAPPLICATIONS",
                ])
                .arg(format!("/LOCALTEXUPDATE={}", std::process::id()))
                .arg(format!("/DIR={}", app.display()))
                .current_dir(&dir)
                .spawn();
            if let Err(err) = spawned {
                let _ = fs::remove_file(marker);
                return Err(err).context(Problem::Install);
            }
            return Ok(None);
        }
        #[cfg(target_os = "linux")]
        if self.package == Package::Deb {
            let status = std::process::Command::new("xdg-open").arg(&path).status();
            if status.is_ok_and(|s| s.success()) {
                return Ok(None);
            }
        }
        Ok(Some(path))
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    #[default]
    Idle,
    Checking,
    Current,
    Available,
    Ready,
    Installing,
    Updated,
    CheckFailed(Problem),
    InstallFailed,
}

#[derive(Default)]
pub struct Updater {
    pub status: Status,
    pub target: Option<Update>,
    pub transfer: Transfer,
    pub auto_downloading: bool,
}

impl Updater {
    pub fn ready(&self) -> Option<&Update> {
        self.target
            .as_ref()
            .filter(|_| self.status == Status::Ready)
    }

    pub fn reminder(&self, prefs: &Prefs) -> Option<&Update> {
        self.ready()
            .filter(|target| prefs.dismissed_update.as_deref() != Some(&target.version))
    }

    pub fn should_download(&self, prefs: &Prefs) -> bool {
        prefs.update_mode == UpdateMode::Download
            && self.status == Status::Available
            && !self.transfer.phase.busy()
            && self
                .target
                .as_ref()
                .is_some_and(|target| prefs.paused_update.as_deref() != Some(&target.version))
    }

    pub fn restore() -> Result<Self> {
        let dir = folder();
        let pending = dir.join("pending.json");
        if !pending.is_file() {
            return Ok(Self::default());
        }
        let update: Update = serde_json::from_slice(&fs::read(&pending)?)?;
        if update.package != Package::detect()? {
            return Ok(Self::default());
        }
        Self::from_release(update, &dir, VERSION, PUBLIC_KEY)
    }

    fn from_release(update: Update, dir: &Path, current: &str, key: &[u8; 44]) -> Result<Self> {
        let name = update.verify(key).context(Problem::Integrity)?;
        let marker = dir.join("installing");
        let path = dir.join(name);
        let partial = download::partial(dir, &update.sha256);
        let attempt = fs::read_to_string(&marker).unwrap_or_default();
        let attempted = attempt.lines().next() == Some(&update.version);
        if attempted {
            #[cfg(target_os = "linux")]
            if update.package == Package::AppImage && current == update.version {
                appimage::finish(&attempt);
            }
            let _ = fs::remove_file(marker);
        }
        if stable_version(&update.version)? <= Version::parse(current)? {
            let completed = current == update.version && (attempted || path.is_file());
            let _ = fs::remove_file(&path);
            let _ = fs::remove_file(partial);
            let _ = fs::remove_file(dir.join("pending.json"));
            return Ok(Self {
                status: if completed {
                    Status::Updated
                } else {
                    Status::Idle
                },
                ..Self::default()
            });
        }
        let mut transfer = Transfer::default();
        let mut status = Status::Available;
        if path.is_file() {
            if update.verified_file(dir, key).is_ok() {
                status = if attempted {
                    Status::InstallFailed
                } else {
                    Status::Ready
                };
            } else {
                transfer.phase = Phase::Failed(Problem::Integrity);
            }
        } else {
            let bytes = download::received(&partial);
            if bytes > 0 && bytes <= update.size {
                transfer.received = bytes;
                transfer.previous = bytes;
                transfer.phase = Phase::Paused;
            }
        }
        Ok(Self {
            status,
            target: Some(update),
            transfer,
            auto_downloading: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use sha2::{Digest, Sha256};

    #[test]
    fn only_newer_stable_application_versions_are_offered() {
        let mut release = Release {
            tag_name: "v0.1.10".into(),
            draft: false,
            prerelease: false,
            body: None,
            assets: vec![],
        };
        assert_eq!(
            release.newer_than("0.1.9").unwrap().as_deref(),
            Some("0.1.10")
        );
        for current in ["0.1.10", "0.2.0", "1.0.0"] {
            assert!(release.newer_than(current).unwrap().is_none());
        }
        release.draft = true;
        assert!(release.newer_than("0.1.2").is_err());
        release.draft = false;
        release.prerelease = true;
        assert!(release.newer_than("0.1.2").is_err());
        release.prerelease = false;
        for tag in [
            "v0.0.0",
            "v1.0.0-rc.1",
            "v1.0.0+test",
            "v../1.0.0",
            "1.0.0",
            "latest",
        ] {
            release.tag_name = tag.into();
            assert!(release.newer_than("0.1.2").is_err(), "{tag}");
        }
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn package_names_match_the_bundlers() {
        for (package, name) in [
            (Package::Setup, "LocalTeX-v1.2.3-Windows-x86_64-Setup.exe"),
            (Package::Zip, "LocalTeX-v1.2.3-Windows-x86_64-Portable.zip"),
            (Package::AppImage, "LocalTeX-v1.2.3-Linux-x86_64.AppImage"),
            (Package::Deb, "LocalTeX-v1.2.3-Linux-x86_64.deb"),
            (Package::Tar, "LocalTeX-v1.2.3-Linux-x86_64-Portable.tar.gz"),
        ] {
            assert_eq!(package.file_name("1.2.3").unwrap(), name);
        }
    }

    pub(super) fn signed_release() -> (Update, [u8; 44]) {
        let key = Ed25519KeyPair::from_seed_unchecked(&[71; 32]).unwrap();
        let mut der = *PUBLIC_KEY;
        assert_eq!(&der[..12], &[48, 42, 48, 5, 6, 3, 43, 101, 112, 3, 33, 0]);
        der[12..].copy_from_slice(key.public_key().as_ref());
        let package = Package::Tar;
        let name = package.file_name("1.2.3").unwrap();
        let bytes = b"original";
        let sha256 = download::hex(&Sha256::digest(bytes));
        let sums = format!("{sha256}  {name}\n");
        let signed = Update {
            version: "1.2.3".into(),
            package,
            size: bytes.len() as u64,
            notes: String::new(),
            sha256,
            signature: key.sign(sums.as_bytes()).as_ref().to_vec(),
            sums,
        };
        (signed, der)
    }

    #[test]
    fn automatic_downloads_require_consent_and_respect_a_per_version_pause() {
        let (target, _) = signed_release();
        let mut updater = Updater {
            status: Status::Available,
            target: Some(target),
            ..Default::default()
        };
        let mut prefs = Prefs::default();
        assert!(updater.should_download(&prefs));
        for off in [UpdateMode::Check, UpdateMode::Manual] {
            prefs.update_mode = off;
            assert!(!updater.should_download(&prefs));
        }
        prefs.update_mode = UpdateMode::Download;
        assert!(updater.should_download(&prefs));
        updater.transfer.phase = Phase::Downloading;
        assert!(!updater.should_download(&prefs));
        updater.transfer.phase = Phase::Paused;
        assert!(updater.should_download(&prefs));
        prefs.paused_update = Some("1.2.3".into());
        assert!(!updater.should_download(&prefs));
        prefs.paused_update = Some("1.2.2".into());
        assert!(updater.should_download(&prefs));
        updater.status = Status::Ready;
        assert!(!updater.should_download(&prefs));
    }

    #[test]
    fn deferring_hides_only_the_current_reminder_and_keeps_the_tray_action() {
        let (target, _) = signed_release();
        let mut updater = Updater {
            status: Status::Ready,
            target: Some(target),
            ..Updater::default()
        };
        let mut prefs = Prefs::default();
        assert!(updater.reminder(&prefs).is_some());
        prefs.dismissed_update = Some("1.2.3".into());
        assert!(updater.reminder(&prefs).is_none());
        assert!(updater.ready().is_some());
        updater.target.as_mut().unwrap().version = "1.2.4".into();
        assert!(updater.reminder(&prefs).is_some());
        for status in [
            Status::Available,
            Status::Checking,
            Status::Installing,
            Status::InstallFailed,
        ] {
            updater.status = status;
            assert!(updater.reminder(&prefs).is_none());
            assert!(updater.ready().is_none());
        }
    }

    #[test]
    fn signature_binds_file_name_version_and_digest_before_handoff() {
        let (signed, der) = signed_release();
        let name = signed.package.file_name(&signed.version).unwrap();
        assert_eq!(signed.verify(&der).unwrap(), name);
        assert!(signed.verify(PUBLIC_KEY).is_err());
        let mut bad = signed.clone();
        bad.package = Package::Deb;
        assert!(bad.verify(&der).is_err());
        let mut bad = signed.clone();
        bad.version = "2.0.0".into();
        assert!(bad.verify(&der).is_err());
        let mut bad = signed.clone();
        bad.sha256 = "a".repeat(64);
        assert!(bad.verify(&der).is_err());
        bad.sums = format!("{}  {name}\n", bad.sha256);
        assert!(bad.verify(&der).is_err());
        let mut bad = signed.clone();
        bad.signature[0] ^= 1;
        assert!(bad.verify(&der).is_err());

        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&dir).unwrap();
        let path = dir.join(name);
        fs::write(&path, b"original").unwrap();
        assert!(signed.verified_file(&dir, &der).is_ok());
        fs::write(&path, b"tampered").unwrap();
        assert!(signed.verified_file(&dir, &der).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_withdrawn_release_cannot_reappear_from_the_cache_on_an_offline_restart() {
        let (target, _) = signed_release();
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&dir).unwrap();
        let pending = dir.join("pending.json");
        let file = dir.join(target.package.file_name(&target.version).unwrap());
        let partial = download::partial(&dir, &target.sha256);
        fs::write(&file, b"original").unwrap();
        fs::write(&partial, b"ori").unwrap();
        fs::write(&pending, serde_json::to_vec(&target).unwrap()).unwrap();
        let mut next = target.clone();
        assert!(next.same_release(&target));
        next.version = "1.2.4".into();
        assert!(!next.same_release(&target));
        next.discard_in(&dir);
        assert!(pending.is_file() && file.is_file() && partial.is_file());
        target.discard_in(&dir);
        assert!(!pending.exists() && !file.exists() && !partial.exists());
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn recheck_keeps_verified_downloads_and_recovers_the_actual_offset() {
        let (signed, der) = signed_release();
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&dir).unwrap();
        let restore = |current| Updater::from_release(signed.clone(), &dir, current, &der).unwrap();
        let path = dir.join(signed.package.file_name(&signed.version).unwrap());
        let partial = download::partial(&dir, &signed.sha256);
        fs::write(&partial, b"ori").unwrap();
        let paused = restore("1.2.2");
        assert_eq!(paused.status, Status::Available);
        assert_eq!(paused.transfer.phase, Phase::Paused);
        assert_eq!(paused.transfer.received, 3);
        assert_eq!(restore("1.2.3").status, Status::Idle);
        assert!(!partial.exists());

        fs::write(&path, b"tampered").unwrap();
        let invalid = restore("1.2.2");
        assert_eq!(invalid.status, Status::Available);
        assert_eq!(invalid.transfer.phase, Phase::Failed(Problem::Integrity));
        fs::write(&path, b"original").unwrap();
        assert_eq!(restore("1.2.2").status, Status::Ready);
        fs::write(dir.join("installing"), &signed.version).unwrap();
        assert_eq!(restore("1.2.2").status, Status::InstallFailed);
        assert_eq!(restore("1.2.2").status, Status::Ready);
        fs::write(
            dir.join("pending.json"),
            serde_json::to_vec(&signed).unwrap(),
        )
        .unwrap();
        assert_eq!(restore("1.2.3").status, Status::Updated);
        assert!(!path.exists());
        assert!(!dir.join("pending.json").exists());
        assert_eq!(restore("1.2.4").status, Status::Idle);
        fs::remove_dir(dir).unwrap();
    }
}
