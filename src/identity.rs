#[cfg(target_os = "windows")]
use std::ffi::OsString;
use std::path::PathBuf;

/// Window title, tray label, and user-facing product name.
pub const APP_NAME: &str = "LocalTeX";
pub const APP_SLUG: &str = "localtex";
/// Freedesktop / GPUI application id.
pub const APP_ID: &str = "com.localtex.app";

/// Linux: `~/.config/localtex`. Windows: `%APPDATA%\localtex`.
pub fn config_dir() -> PathBuf {
    #[cfg(test)]
    if let Some(root) = std::env::var_os("LOCALTEX_TEST_ROOT") {
        return PathBuf::from(root).join("config");
    }
    dirs::config_dir()
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".config")
        })
        .join(APP_SLUG)
}

pub fn models_dir() -> PathBuf {
    models_override().unwrap_or_else(|| data_dir().join("models"))
}

pub fn models_override() -> Option<PathBuf> {
    std::env::var_os("LOCALTEX_MODELS")
        .filter(|s| !s.to_string_lossy().trim().is_empty())
        .map(PathBuf::from)
}

/// Old distributions kept the two packs beside the binary or in a system prefix.
pub fn legacy_model_dirs() -> Vec<PathBuf> {
    #[cfg(test)]
    if std::env::var_os("LOCALTEX_TEST_ROOT").is_some() {
        return Vec::new();
    }
    let mut roots = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(bin) = exe.parent()
    {
        roots.push(bin.join("models"));
        if bin.file_name().is_some_and(|name| name == "deps")
            && let Some(parent) = bin.parent()
        {
            roots.push(parent.join("models"));
        }
        #[cfg(target_os = "linux")]
        if let Some(prefix) = bin.parent() {
            roots.push(prefix.join("share/localtex/models"));
            roots.push(PathBuf::from("/var/lib/localtex/models"));
        }
    }
    #[cfg(target_os = "windows")]
    roots.extend(installed_models_dirs());
    roots
}

/// `{data_local_dir}/{APP_SLUG}` — models, snip library, PNG files.
pub fn data_dir() -> PathBuf {
    #[cfg(test)]
    if let Some(root) = std::env::var_os("LOCALTEX_TEST_ROOT") {
        return PathBuf::from(root).join("data");
    }
    data_local_dir().join(APP_SLUG)
}

fn data_local_dir() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(|| {
        PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".local/share")
    })
}

#[cfg(target_os = "windows")]
fn installed_models_dirs() -> Vec<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::*;
    use windows::core::w;

    let mut paths = Vec::new();
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let mut key = HKEY::default();
            unsafe {
                if RegOpenKeyExW(
                    root,
                    w!(
                        "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{4B509438-D116-4E0A-87F7-76023183DEA0}_is1"
                    ),
                    None,
                    KEY_QUERY_VALUE | view,
                    &mut key,
                ) != ERROR_SUCCESS
                {
                    continue;
                }
                let mut bytes = 0;
                let flags = RRF_RT_REG_SZ;
                if RegGetValueW(
                    key,
                    None,
                    w!("InstallLocation"),
                    flags,
                    None,
                    None,
                    Some(&mut bytes),
                ) == ERROR_SUCCESS
                    && bytes > 2
                {
                    let mut value = vec![0u16; (bytes as usize).div_ceil(2)];
                    if RegGetValueW(
                        key,
                        None,
                        w!("InstallLocation"),
                        flags,
                        None,
                        Some(value.as_mut_ptr().cast()),
                        Some(&mut bytes),
                    ) == ERROR_SUCCESS
                    {
                        let end = value
                            .iter()
                            .position(|unit| *unit == 0)
                            .unwrap_or(value.len());
                        if end > 0 {
                            paths.push(
                                PathBuf::from(OsString::from_wide(&value[..end])).join("models"),
                            );
                        }
                    }
                }
                let _ = RegCloseKey(key);
            }
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        paths.push(PathBuf::from(local).join("Programs/LocalTeX/models"));
    }
    paths
}
