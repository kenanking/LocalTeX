use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use anyhow::{Context, Result, ensure};
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{INK_FILES, ModelRuntimeState, OPENDOC_FILES, inktex, onnx_meta, pipeline};
use crate::download::{self, Event, Phase, ReleaseAsset, Reporter};
use crate::identity;

const MANIFEST: &str = include_str!("../../models/manifest.json");
const RECEIPT: &str = ".localtex.json";
const MAX_UNPACKED: u64 = 1024 * 1024 * 1024;
pub static SHIPPED: LazyLock<[Package; 2]> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../models/downloads.json"))
        .expect("bundled model catalog")
});

// Existing sessions can keep inferring during an upgrade. Only opening a new
// session and changing the directory under it need to exclude one another.
pub(super) static SWITCH: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pack {
    Screen,
    Ink,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Package {
    pub id: String,
    pub size: u64,
    pub sha256: String,
    unpacked: u64,
    files: BTreeMap<String, String>,
}

pub fn pack_date(id: &str) -> Option<&str> {
    id.split('_')
        .find(|part| part.len() == 8 && part.bytes().all(|b| b.is_ascii_digit()))
}

impl Package {
    pub fn updates(&self, installed: &str) -> bool {
        self.id != installed && pack_date(&self.id) >= pack_date(installed)
    }
}

#[derive(Debug, Clone)]
pub struct Installed {
    pub root: PathBuf,
    pub id: String,
    pub bytes: u64,
}

impl Pack {
    pub const ALL: [Self; 2] = [Self::Screen, Self::Ink];

    pub fn name(self) -> &'static str {
        match self {
            Self::Screen => "opendoc",
            Self::Ink => "handwriting",
        }
    }

    fn files(self) -> &'static [&'static str] {
        match self {
            Self::Screen => &OPENDOC_FILES,
            Self::Ink => &INK_FILES,
        }
    }

    pub(super) fn file_bytes(self, root: &Path) -> u64 {
        self.files()
            .iter()
            .filter_map(|f| root.join(self.name()).join(f).metadata().ok())
            .map(|m| m.len())
            .sum()
    }

    pub(super) fn rollback(self, root: &Path) -> Option<Installed> {
        let previous = root.join(".previous");
        let mut old = self.installed(&previous).ok()?;
        let active = root.join(self.name());
        let failed = root.join(format!(".failed-{}", self.name()));
        fs::rename(&active, &failed).ok()?;
        if fs::rename(previous.join(self.name()), &active).is_err() {
            let _ = fs::rename(failed, active);
            return None;
        }
        let _ = fs::remove_dir_all(failed);
        old.root = root.to_owned();
        Some(old)
    }

    pub(super) fn metadata(self, root: &Path) -> super::PackReport {
        let dir = root.join(self.name());
        match self {
            Self::Screen => onnx_meta::inspect_onnx_files(&[
                (&dir.join(pipeline::LAYOUT_ONNX), "layout"),
                (&dir.join(pipeline::ENCODER_ONNX), "unirec_encoder"),
                (&dir.join(pipeline::DECODER_ONNX), "unirec_decoder"),
            ]),
            Self::Ink => onnx_meta::inspect_onnx_files(&[
                (&dir.join(inktex::ENCODER_ONNX), "inktex_encoder"),
                (&dir.join(inktex::DECODER_ONNX), "inktex_decoder_step"),
            ]),
        }
    }

    fn inspect(self, root: &Path) -> Result<String> {
        let report = self.metadata(root);
        ensure!(
            report.state == ModelRuntimeState::Verified,
            "invalid model metadata"
        );
        report.pack_id.context("missing pack ID")
    }

    fn installed(self, root: &Path) -> Result<Installed> {
        let dir = root.join(self.name());
        let id = self.inspect(root)?;
        let default = &SHIPPED[self as usize];
        let receipt;
        let package = if id == default.id {
            default
        } else {
            receipt = serde_json::from_slice::<Package>(&fs::read(dir.join(RECEIPT))?)?;
            ensure!(receipt.id == id, "model receipt mismatch");
            &receipt
        };
        let mut bytes = 0;
        for &name in self.files() {
            let path = dir.join(name);
            let expected = package.files.get(name).context("missing model digest")?;
            ensure!(download::file_hash(&path)? == *expected, "invalid {name}");
            bytes += path.metadata()?.len();
        }
        Ok(Installed {
            root: root.to_owned(),
            id,
            bytes,
        })
    }

    pub fn discover(self, root: &Path, legacy: &[PathBuf]) -> Option<Installed> {
        let previous = root.join(".previous");
        if !root.join(self.name()).exists() && previous.join(self.name()).is_dir() {
            let _ = fs::rename(previous.join(self.name()), root.join(self.name()));
        }
        if let Ok(local) = self.installed(root) {
            return Some(local);
        }
        if let Some(previous) = self.rollback(root) {
            return Some(previous);
        }
        for src in legacy {
            let Ok(mut old) = self.installed(src) else {
                continue;
            };
            // Old ZIPs and per-machine installs may disappear on the next upgrade.
            let copied = self.stage(root, |dest| {
                for &file in self.files() {
                    fs::copy(src.join(self.name()).join(file), dest.join(file))?;
                }
                if old.id == SHIPPED[self as usize].id {
                    fs::write(
                        dest.join(RECEIPT),
                        serde_json::to_vec(&SHIPPED[self as usize])?,
                    )?;
                } else {
                    fs::copy(src.join(self.name()).join(RECEIPT), dest.join(RECEIPT))?;
                }
                Ok(())
            });
            match copied {
                Ok(()) => old.root = root.to_owned(),
                Err(e) => eprintln!("localtex: using legacy {} in place: {e:#}", self.name()),
            }
            return Some(old);
        }
        None
    }

    fn stage(self, root: &Path, populate: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
        let stage = root.join(format!(".staging-{}", self.name()));
        let next = stage.join(self.name());
        if stage.exists() {
            fs::remove_dir_all(&stage)?;
        }
        fs::create_dir_all(&next)?;
        let result = (|| {
            populate(&next)?;
            let installed = self.installed(&stage)?;
            let _guard = SWITCH.lock().expect("model switch");
            if installed.id == SHIPPED[self as usize].id && !root.join("manifest.json").exists() {
                fs::write(root.join("manifest.json"), MANIFEST)?;
            }
            let current = root.join(self.name());
            let backup = root.join(".previous").join(self.name());
            if current.exists() {
                fs::create_dir_all(root.join(".previous"))?;
                if backup.exists() {
                    fs::remove_dir_all(&backup)?;
                }
                fs::rename(&current, &backup)?;
            }
            if let Err(err) = fs::rename(&next, &current) {
                if backup.exists() {
                    fs::rename(&backup, &current)?;
                }
                return Err(err.into());
            }
            Ok(())
        })();
        let _ = fs::remove_dir_all(stage);
        result
    }

    pub fn pending(self) -> Option<(Package, u64)> {
        let cache = identity::models_dir().join(".downloads");
        let raw = fs::read(cache.join(format!("{}.json", self.name()))).ok()?;
        let package: Package = serde_json::from_slice(&raw).ok()?;
        if !self.valid_id(&package.id)
            || !valid_digest(&package.sha256)
            || !(1..=MAX_UNPACKED).contains(&package.size)
            || package.unpacked > MAX_UNPACKED
        {
            return None;
        }
        let received = download::received(&download::partial(&cache, &package.sha256));
        (received > 0 && received <= package.size).then_some((package, received))
    }

    fn valid_id(self, id: &str) -> bool {
        id.starts_with(self.name())
            && id.len() < 128
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    }

    pub fn download(self, package: &Package, progress: Reporter) -> Result<Option<Installed>> {
        let root = identity::models_dir();
        let cache = root.join(".downloads");
        fs::create_dir_all(&cache)?;
        let pending = cache.join(format!("{}.json", self.name()));
        fs::write(&pending, serde_json::to_vec(package)?)?;
        let url = format!("{}/v0.0.0/{}.tar.gz", download::RELEASES, package.id);
        let Some(archive) = download::fetch(
            &url,
            &cache,
            package.size,
            &package.sha256,
            package.unpacked + 1024 * 1024,
            &progress,
        )?
        else {
            return Ok(None);
        };
        progress.report(Event::Phase(Phase::Installing));
        let mut receipt = package.clone();
        self.stage(&root, |dest| {
            self.extract(&archive, dest, &mut receipt)?;
            fs::write(dest.join(RECEIPT), serde_json::to_vec(&receipt)?)?;
            Ok(())
        })?;
        let _ = fs::remove_file(archive);
        let _ = fs::remove_file(pending);
        Ok(Some(Installed {
            root,
            id: package.id.clone(),
            bytes: receipt.unpacked,
        }))
    }

    fn extract(self, path: &Path, dest: &Path, package: &mut Package) -> Result<()> {
        let archive = GzDecoder::new(File::open(path)?);
        let mut tar = tar::Archive::new(archive.take(MAX_UNPACKED + 1024 * 1024));
        let mut bytes = 0;
        let prefix = Path::new(&package.id);
        for entry in tar.entries()? {
            let mut entry = entry?;
            let kind = entry.header().entry_type();
            if kind.is_dir() {
                continue;
            }
            ensure!(kind.is_file(), "unexpected link or device");
            let path = entry.path()?.into_owned();
            if path == prefix.join("manifest.json") {
                continue;
            }
            let name = self
                .files()
                .iter()
                .find(|name| path == prefix.join(name))
                .context("unexpected model archive entry")?;
            ensure!(
                entry.size() <= MAX_UNPACKED - bytes,
                "model archive too large"
            );
            bytes += entry.size();
            let out = dest.join(name);
            let mut file = File::create_new(&out)?;
            std::io::copy(&mut entry, &mut file)?;
            file.sync_all()?;
            if !package.files.contains_key(*name) {
                package
                    .files
                    .insert(name.to_string(), download::file_hash(&out)?);
            }
        }
        ensure!(
            self.inspect(dest.parent().unwrap())? == package.id,
            "wrong model version"
        );
        package.unpacked = bytes;
        Ok(())
    }
}

fn valid_digest(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Deserialize)]
struct Release {
    assets: Vec<ReleaseAsset>,
}

pub fn check() -> Result<[Package; 2]> {
    let release: Release = serde_json::from_slice(&download::metadata(&format!(
        "{}/tags/v0.0.0",
        download::API
    ))?)?;
    let raw = download::metadata(&format!("{}/v0.0.0/manifest.json", download::RELEASES))?;
    catalog(&release.assets, &raw)
}

fn catalog(assets: &[ReleaseAsset], raw: &[u8]) -> Result<[Package; 2]> {
    let find = |name: &str| {
        assets
            .iter()
            .find(|a| a.name == name)
            .context("missing asset")
    };
    ensure!(
        download::hex(&Sha256::digest(raw)) == find("manifest.json")?.sha256()?,
        "model manifest checksum mismatch"
    );
    let current: serde_json::Value = serde_json::from_str(MANIFEST)?;
    let manifest: serde_json::Value = serde_json::from_slice(raw)?;
    for key in [
        "/metadata_schema",
        "/layout/contract",
        "/decoder_contract",
        "/inktex/input",
        "/inktex/output",
    ] {
        ensure!(
            current.pointer(key) == manifest.pointer(key),
            "incompatible {key}"
        );
    }
    let mut packages = SHIPPED.clone();
    for pack in Pack::ALL {
        let id = manifest["packs"][pack.name()]
            .as_str()
            .context("missing pack")?;
        ensure!(pack.valid_id(id), "invalid model ID");
        let asset = find(&format!("{id}.tar.gz"))?;
        let hash = asset.sha256()?;
        let target = &mut packages[pack as usize];
        if id == target.id {
            ensure!(
                hash == target.sha256 && asset.size == target.size,
                "model ID reused"
            );
        } else {
            ensure!(
                (1..=MAX_UNPACKED).contains(&asset.size),
                "invalid model size"
            );
            *target = Package {
                id: id.into(),
                sha256: hash.into(),
                size: asset.size,
                unpacked: (asset.size * 2).min(MAX_UNPACKED),
                files: BTreeMap::new(),
            };
        }
    }
    Ok(packages)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::download::Transfer;

    #[test]
    fn shipped_catalog_matches_the_manifest_and_required_files() {
        let manifest: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
        for pack in Pack::ALL {
            let entry = &SHIPPED[pack as usize];
            assert_eq!(entry.id, manifest["packs"][pack.name()]);
            assert_eq!(entry.sha256.len(), 64);
            for &file in pack.files() {
                assert_eq!(entry.files[file].len(), 64);
            }
        }
        assert_eq!(
            SHIPPED[0].files["layout.onnx"],
            manifest["layout"]["sha256"]
        );
    }

    #[test]
    fn older_catalogs_do_not_offer_a_downgrade() {
        let current = &SHIPPED[1];
        assert!(!current.updates(&current.id));
        assert!(!current.updates("handwriting_e10_20991231_abcdef0"));
        assert!(current.updates("handwriting_e10_20200101_abcdef0"));
    }

    #[test]
    fn independent_update_requires_a_matching_manifest_and_compatible_contract() {
        let mut manifest: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
        let next = "handwriting_e10_20261210_aabbcc0";
        manifest["packs"]["handwriting"] = next.into();
        let mut assets: Vec<_> = SHIPPED
            .iter()
            .map(|package| ReleaseAsset {
                name: format!("{}.tar.gz", package.id),
                size: package.size,
                digest: Some(format!("sha256:{}", package.sha256)),
            })
            .collect();
        assets.push(ReleaseAsset {
            name: format!("{next}.tar.gz"),
            size: 13579,
            digest: Some(format!("sha256:{}", "a".repeat(64))),
        });
        let raw = serde_json::to_vec(&manifest).unwrap();
        assets.push(ReleaseAsset {
            name: "manifest.json".into(),
            size: raw.len() as u64,
            digest: Some(format!("sha256:{}", download::hex(&Sha256::digest(&raw)))),
        });
        let [page, hand] = catalog(&assets, &raw).unwrap();
        assert_eq!(page.id, SHIPPED[0].id);
        assert_eq!(hand.id, next);
        assert_eq!(hand.size, 13579);
        assert!(catalog(&assets, MANIFEST.as_bytes()).is_err());
        manifest["metadata_schema"] = "2".into();
        let incompatible = serde_json::to_vec(&manifest).unwrap();
        assets.last_mut().unwrap().digest = Some(format!(
            "sha256:{}",
            download::hex(&Sha256::digest(&incompatible))
        ));
        assert!(catalog(&assets, &incompatible).is_err());
    }

    #[test]
    #[ignore = "requires both pinned packs in LOCALTEX_MODELS"]
    fn import_split_models_offline_and_recover_an_interrupted_switch() {
        let source = identity::models_override().unwrap();
        let temp = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let root = temp.join("user");
        let legacy = temp.join("old-install");
        for (dir, kind) in [(&root, Pack::Screen), (&legacy, Pack::Ink)] {
            fs::create_dir_all(dir.join(kind.name())).unwrap();
            for name in kind.files() {
                let path = Path::new(kind.name()).join(name);
                fs::copy(source.join(&path), dir.join(path)).unwrap();
            }
        }
        let layout = root.join("opendoc/layout.onnx");
        let stamp = layout.metadata().unwrap().modified().unwrap();
        for pack in Pack::ALL {
            let found = pack.discover(&root, std::slice::from_ref(&legacy)).unwrap();
            assert_eq!(found.root, root);
            assert_eq!(found.id, SHIPPED[pack as usize].id);
        }
        assert_eq!(layout.metadata().unwrap().modified().unwrap(), stamp);
        assert!(legacy.join("handwriting/vocab.json").is_file());
        let ink = root.join("handwriting");
        let previous = root.join(".previous/handwriting");
        fs::create_dir_all(previous.parent().unwrap()).unwrap();
        fs::rename(&ink, &previous).unwrap();
        assert!(Pack::Ink.discover(&root, &[]).is_some());
        fs::rename(&ink, &previous).unwrap();
        fs::create_dir(&ink).unwrap();
        fs::write(ink.join("vocab.json"), "broken").unwrap();
        assert!(Pack::Ink.discover(&root, &[]).is_some());
        fs::write(ink.join("vocab.json"), "broken").unwrap();
        assert!(Pack::Ink.discover(&root, &[]).is_none());
        assert!(Pack::Ink.discover(&root, &[legacy]).is_some());
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn failed_install_preserves_the_previous_pack() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let current = root.join("handwriting");
        fs::create_dir_all(&current).unwrap();
        fs::write(current.join("vocab.json"), "existing").unwrap();
        let result = Pack::Ink.stage(&root, |dest| {
            fs::write(dest.join("vocab.json"), "incomplete")?;
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(
            fs::read_to_string(current.join("vocab.json")).unwrap(),
            "existing"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore = "real GitHub model downloads; requires a fresh LOCALTEX_TEST_ROOT"]
    fn download_and_resume_models() {
        let test = PathBuf::from(std::env::var_os("LOCALTEX_TEST_ROOT").unwrap());
        assert!(test.is_absolute() && identity::models_override().is_none());
        assert!(!identity::models_dir().exists());
        let catalog = check().expect("check release");
        for kind in [Pack::Ink, Pack::Screen] {
            let target = &catalog[kind as usize];
            let mut transfer = Transfer::default();
            let (progress, rx) = transfer.start();
            std::thread::scope(|s| {
                let task = s.spawn(move || kind.download(target, progress));
                while let Ok(ev) = rx.recv_blocking() {
                    transfer.apply(ev);
                    if transfer.received != 0 {
                        transfer.pause();
                    }
                }
                assert!(task.join().unwrap().unwrap().is_none());
            });
            let cache = identity::models_dir().join(".downloads");
            let offset = download::received(&download::partial(&cache, &target.sha256));
            assert!(offset > 0 && offset < target.size);
            eprintln!("{} paused after {offset} bytes", kind.name());
            let (progress, _rx) = transfer.start();
            let installed = kind.download(target, progress).unwrap().unwrap();
            assert_eq!(installed.id, target.id);
            assert_eq!(installed.bytes, target.unpacked);
            assert!(kind.installed(&installed.root).is_ok());
            eprintln!("{} installed {} bytes", kind.name(), installed.bytes);
            if kind == Pack::Ink {
                assert!(!installed.root.join("opendoc").exists());
            }
        }
    }
}
