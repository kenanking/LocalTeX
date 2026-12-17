//! Build identity and Windows PE resources. GPUI `load_icon` reads `HICON` resource id 1 from
//! this exe; Explorer and the taskbar use the same ICON. Do not embed a
//! second RT_MANIFEST here — gpui already ships PerMonitorV2.

#[path = "src/icon_mark.rs"]
mod icon_mark;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon_mark.rs");
    link_onnxruntime().expect("link ONNX Runtime 1.28.0");
    embed_git_commit();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    embed_windows_icon();
}

fn link_onnxruntime() -> Result<(), Box<dyn std::error::Error>> {
    use sha2::{Digest, Sha256};

    // Reuse the 1.28.0 archives and cache keys from ort-sys rc.13. The rc.15
    // downloader selects 1.31.0, which changes UniRec's greedy predictions.
    let target = std::env::var("TARGET")?;
    let hash = match target.as_str() {
        "x86_64-pc-windows-msvc" => {
            "f7c654b3729cb9e5ad2a36a0c38e5b48e63bf4eed22968931aed33a0ad0b527d"
        }
        "aarch64-pc-windows-msvc" => {
            "56df72970baeea08295db33f15f985cd74f4d4cd00e0099c44aba1504c5d140e"
        }
        "x86_64-unknown-linux-gnu" => {
            "e454f710f8a49f53aa5b4ff51e3454ae1835777e431c6c35c5255ce6f205fd68"
        }
        "aarch64-unknown-linux-gnu" => {
            "06a050ab9137ccb32421d0cb49e9ccf72d9e18ab0aeb8f8d038d1b5cc844b35a"
        }
        _ => return Err(format!("no pinned ONNX Runtime archive for {target}").into()),
    };
    let windows = target.ends_with("windows-msvc");
    let cache = dirs::cache_dir()
        .ok_or("missing user cache directory")?
        .join("ort.pyke.io/dfbin")
        .join(&target);
    let dir = cache.join(hash);
    if !dir.is_dir() {
        let suffix = if windows { "+directml" } else { "" };
        let url = format!("https://cdn.pyke.io/0/pyke:ort-rs/ms@1.28.0/{target}{suffix}.tar.lzma2");
        let data = ureq::get(&url)
            .call()?
            .body_mut()
            .with_config()
            .limit(256 * 1024 * 1024)
            .read_to_vec()?;
        let actual = Sha256::digest(&data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        if actual != hash {
            return Err(format!("checksum mismatch for {url}").into());
        }
        std::fs::create_dir_all(&cache)?;
        let tmp = tempfile::tempdir_in(&cache)?;
        let decoder = lzma_rust2::Lzma2Reader::new(&data[..], 1 << 26, None);
        tar::Archive::new(decoder).unpack(tmp.path())?;
        std::fs::rename(tmp.path(), &dir)?;
    }
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=static=onnxruntime");
    if windows {
        for lib in ["dxguid", "DXCORE", "DXGI", "D3D12", "DirectML"] {
            println!("cargo:rustc-link-lib={lib}");
        }
    } else {
        println!("cargo:rustc-link-lib=stdc++");
    }
    Ok(())
}

fn embed_git_commit() {
    let root = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let git = |args: &[&str]| -> Option<String> {
        let output = std::process::Command::new("git")
            .current_dir(&root)
            .args(args)
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };

    // Require this project's metadata so a source archive cannot inherit a parent repo's HEAD.
    if !root.join(".git").is_dir() {
        println!("cargo:rerun-if-changed={}", root.join(".git").display());
    }
    let commit = if root.join(".git").exists() {
        for name in ["HEAD", "refs", "packed-refs"] {
            if let Some(path) = git(&["rev-parse", "--git-path", name]) {
                let path = root.join(path);
                if path.exists() {
                    println!("cargo:rerun-if-changed={}", path.display());
                }
            }
        }
        git(&["rev-parse", "--verify", "HEAD^{commit}"]).unwrap_or_default()
    } else {
        String::new()
    };
    println!("cargo:rustc-env=LOCALTEX_GIT_COMMIT={commit}");
}

fn embed_windows_icon() {
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let ico_path = out_dir.join("localtex.ico");
    write_ico(&ico_path);
    // Inno SetupIconFile cannot see OUT_DIR. bundle-windows.ps1 reads this copy.
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(
                std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"),
            )
            .join("target")
        });
    let published = target_dir.join("localtex.ico");
    if let Some(parent) = published.parent() {
        std::fs::create_dir_all(parent).expect("create target dir for ICO");
    }
    std::fs::copy(&ico_path, &published).expect("publish ICO for Inno Setup");

    let icon = ico_path.to_string_lossy().replace('\\', "\\\\");
    let package_version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let mut fields = package_version
        .split(['.', '-', '+'])
        .map(|field| field.parse::<u16>().unwrap_or(0))
        .chain(std::iter::repeat(0));
    let file_version = format!(
        "{},{},{},{}",
        fields.next().unwrap_or(0),
        fields.next().unwrap_or(0),
        fields.next().unwrap_or(0),
        fields.next().unwrap_or(0),
    );
    let description = rc_escape(
        &std::env::var("CARGO_PKG_DESCRIPTION")
            .unwrap_or_default()
            .replace(['\u{2014}', '\u{2013}'], "-"),
    );

    let resources = format!(
        r#"1 ICON "{icon}"

1 VERSIONINFO
FILEVERSION {file_version}
PRODUCTVERSION {file_version}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "FileDescription", "{description}\0"
            VALUE "FileVersion", "{package_version}\0"
            VALUE "InternalName", "localtex\0"
            VALUE "OriginalFilename", "localtex.exe\0"
            VALUE "ProductName", "LocalTeX\0"
            VALUE "ProductVersion", "{package_version}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
    );

    let script = out_dir.join("localtex.rc");
    std::fs::write(&script, resources).expect("write the resource script");

    embed_resource::compile(&script, embed_resource::NONE)
        .manifest_optional()
        .expect("compile Windows resources");
}

fn write_ico(path: &std::path::Path) {
    use image::ExtendedColorType;
    use image::codecs::ico::{IcoEncoder, IcoFrame};
    use image::imageops::{self, FilterType};

    let src = icon_mark::raster(256);
    let sizes = [16_u32, 32, 48, 256];
    let rasters: Vec<image::RgbaImage> = sizes
        .iter()
        .copied()
        .map(|size| {
            if size == 256 {
                src.clone()
            } else {
                imageops::resize(&src, size, size, FilterType::Lanczos3)
            }
        })
        .collect();
    let frames: Vec<IcoFrame<'_>> = rasters
        .iter()
        .map(|img| {
            IcoFrame::as_png(
                img.as_raw(),
                img.width(),
                img.height(),
                ExtendedColorType::Rgba8,
            )
            .expect("encode ICO PNG frame")
        })
        .collect();
    let file = std::fs::File::create(path).expect("create ICO");
    IcoEncoder::new(file)
        .encode_images(&frames)
        .expect("encode ICO");
}

fn rc_escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}
