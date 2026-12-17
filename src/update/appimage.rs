use std::ffi::CString;
use std::fs::{self, File, Permissions};
use std::io::{self, Read, Seek};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};
use uuid::Uuid;

use super::Update;
use crate::download;

pub(crate) fn current(exe: &Path) -> Option<PathBuf> {
    let appdir = PathBuf::from(std::env::var_os("APPDIR")?);
    let image = PathBuf::from(std::env::var_os("APPIMAGE")?);
    running_image(exe, &appdir, &image)
}

fn running_image(exe: &Path, appdir: &Path, image: &Path) -> Option<PathBuf> {
    // Other applications launched by an AppImage can inherit both variables.
    if !image.is_absolute()
        || !appdir.is_absolute()
        || appdir.canonicalize().ok()?.join("usr/bin/localtex") != exe
        || appdir.join("AppRun").canonicalize().ok()? != exe
    {
        return None;
    }
    let image = image.canonicalize().ok()?;
    if !image.is_file() {
        return None;
    }
    let mut header = [0; 11];
    File::open(&image).ok()?.read_exact(&mut header).ok()?;
    (&header[..4] == b"\x7fELF" && &header[8..] == b"AI\x02").then_some(image)
}

pub(crate) fn extracted() -> bool {
    // The runtime consumes --appimage-extract-and-run before invoking AppRun.
    std::env::var_os("APPDIR").is_some_and(|dir| {
        Path::new(&dir)
            .file_name()
            .is_some_and(|s| s.as_bytes().starts_with(b"appimage_extracted_"))
    })
}

fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    let a = CString::new(a.as_os_str().as_bytes())?;
    let b = CString::new(b.as_os_str().as_bytes())?;
    // Both paths are in the same directory. The old image remains available for rollback.
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn backup_path(image: &Path, id: Uuid) -> PathBuf {
    image.with_file_name(format!(".localtex-{id}.AppImage"))
}

pub(super) fn install(update: &Update, source: File, dir: &Path) -> Result<()> {
    let image = current(&std::env::current_exe()?).context("not running from an AppImage")?;
    replace(update, source, &image, &dir.join("installing"))
}

fn replace(update: &Update, mut source: File, image: &Path, marker: &Path) -> Result<()> {
    let id = Uuid::new_v4();
    let staged = backup_path(image, id);
    let mut file = File::options()
        .create_new(true)
        .mode(0o600)
        .read(true)
        .write(true)
        .open(&staged)?;
    let prepare = || -> Result<()> {
        source.rewind()?;
        io::copy(&mut source, &mut file)?;
        file.rewind()?;
        ensure!(
            download::hash_file(&mut file)? == update.sha256,
            "AppImage copy failed verification"
        );
        let mode = image.metadata()?.permissions().mode() & 0o777;
        file.set_permissions(Permissions::from_mode(mode))?;
        file.sync_all()?;
        drop(file);
        fs::write(marker, format!("{}\n{id}", update.version))?;
        exchange(&staged, image)?;
        Ok(())
    };
    let result = match prepare() {
        Err(err) => Err(err),
        Ok(()) => {
            let mut command = Command::new(image);
            command.env_remove("TARGET_APPIMAGE");
            if extracted() {
                command.arg("--appimage-extract-and-run");
            }
            let err = command.exec();
            // exec returns only on failure. Never delete the backup if rollback fails.
            exchange(&staged, image)?;
            Err(err.into())
        }
    };
    let _ = fs::remove_file(marker);
    let _ = fs::remove_file(staged);
    result
}

pub(super) fn finish(attempt: &str) {
    if let Some(id) = attempt.lines().nth(1).and_then(|s| s.parse::<Uuid>().ok())
        && let Ok(exe) = std::env::current_exe()
        && let Some(image) = current(&exe)
    {
        let _ = fs::remove_file(backup_path(&image, id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn inherited_appimage_environment_cannot_redirect_a_different_executable() {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let appdir = dir.join("appdir");
        let image = dir.join("LocalTeX stable.AppImage");
        let exe = appdir.join("usr/bin/localtex");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, b"binary").unwrap();
        symlink("usr/bin/localtex", appdir.join("AppRun")).unwrap();
        fs::write(&image, b"\x7fELF\x02\x01\x01\0AI\x02").unwrap();
        assert_eq!(running_image(&exe, &appdir, &image).as_ref(), Some(&image));
        assert!(running_image(Path::new("/usr/bin/localtex"), &appdir, &image).is_none());
        fs::write(&image, b"not an AppImage").unwrap();
        assert!(running_image(&exe, &appdir, &image).is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn copy_or_exec_failure_keeps_the_previous_image_and_cleans_staging() {
        let (update, _) = crate::update::tests::signed_release();
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&dir).unwrap();
        let image = dir.join("Local TeX.AppImage");
        let source = dir.join("download");
        let marker = dir.join("installing");
        fs::write(&image, b"old version").unwrap();
        // Deny execution to exercise rollback without launching anything.
        fs::set_permissions(&image, Permissions::from_mode(0o600)).unwrap();
        for bytes in [b"tampered", b"original"] {
            fs::write(&source, bytes).unwrap();
            let err = replace(&update, File::open(&source).unwrap(), &image, &marker).unwrap_err();
            if bytes == b"original" {
                assert_eq!(
                    err.downcast_ref::<io::Error>().unwrap().kind(),
                    io::ErrorKind::PermissionDenied
                );
            } else {
                assert!(err.to_string().contains("verification"));
            }
            assert_eq!(fs::read(&image).unwrap(), b"old version");
            assert!(!marker.exists());
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
