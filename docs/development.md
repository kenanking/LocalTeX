# Developing LocalTeX

[Back to the user guide](../README.md)

[Build and run](#build-and-run) · [Models](#models) · [Checks](#checks) · [Packaging and releases](#packaging-and-releases) · [Project layout](#project-layout)

LocalTeX is one Rust package and one application process. Supported desktop targets are Windows and Linux X11. Wayland is out of scope.

## Build and run

Use the latest stable Rust (edition 2024) and clone the repository:

```sh
git clone https://github.com/kenanking/LocalTeX.git
cd LocalTeX
```

The Rust binding is pinned to `ort` rc.15. The build script links ONNX Runtime 1.28.0 for the screenshot and handwriting models. It reuses the rc.13 native library cache under `ort.pyke.io/dfbin` in the user cache directory. A first build without that cache downloads the target archive from cdn.pyke.io and checks its SHA-256 before extracting it.

### Windows

Install the MSVC Rust toolchain and Visual Studio Build Tools with the C++ desktop workload and Windows SDK. The GPUI build needs the SDK shader compiler (`fxc.exe`); if it is not discovered, set `GPUI_FXC_PATH` to its full path. The [Windows CI setup](../.github/workflows/check.yml) shows the lookup.

```powershell
cargo build --profile dev-opt
.\target\dev-opt\localtex.exe
```

### Linux X11

On Ubuntu 24.04 LTS, install the build dependencies used by the release workflow:

```sh
sudo apt-get update
sudo apt-get install clang libclang-dev cmake pkg-config \
  libfontconfig-dev libgbm-dev libegl1-mesa-dev libvulkan-dev \
  libpipewire-0.3-dev libx11-dev libx11-xcb-dev libxcb1-dev libxkbcommon-x11-dev

cargo build --profile dev-opt
./target/dev-opt/localtex
```

Run from an X11 graphical session with a working Vulkan driver. Linux release packages target Ubuntu 24.04 LTS and require glibc 2.39 or newer; Ubuntu 22.04 is not supported. If linking fails on `-lgbm`, install `libgbm-dev`; machine-local linker configuration is documented in [`.cargo/config.toml.example`](../.cargo/config.toml.example).

Use `cargo build --release` for a shipping binary. The `dev-opt` profile skips LTO for faster iteration; its output is separate from `target/release`.

### Build identity

The footer of Settings → System shows the version from `Cargo.toml` and the build-time Git commit. Builds without Git metadata still succeed and show `Git unavailable`. Uncommitted changes are not reflected.

## Models

The home screen, drawing board and **Settings → System** download the packs independently. To preload both for offline use, run `.\scripts\download-models.ps1` or `./scripts/download-models.sh` on a connected machine and copy its model directory to the destination.

| Folder | Used for |
|---|---|
| `opendoc/` | Text, formulas, and tables in images |
| `handwriting/` | Formulas written on the drawing board |

Weights are downloaded separately and stay outside the executable. They are not needed to compile the app, but recognition requires them. Existing installed models are discovered automatically.

By default, the download scripts use `%LOCALAPPDATA%\localtex\models` on Windows and `~/.local/share/localtex/models` on Linux. Set `LOCALTEX_MODELS` to use a different model directory. This override takes precedence, so it must point to a valid installation.

LocalTeX leaves an explicit `LOCALTEX_MODELS` directory under your control. Without an override it verifies each user pack and imports matching legacy packs from installed or portable copies. Unavailable storage leaves the originals usable in place. Recognition and startup do not require a network connection.

The app pins transfer sizes and SHA-256 digests for archives and individual files in [`models/downloads.json`](../models/downloads.json). Keep these aligned with [`models/manifest.json`](../models/manifest.json) and both download scripts. **Check model updates** reads the model release at `v0.0.0`, checks the manifest digest and runtime contracts, then selects the exact assets named by the manifest. Reuse of an ID for different weights is invalid.

The [V2 catalog entry](../models/legacy/opendoc-v2.json) pins the official v0.1.5 files, including installs without a receipt. At first use, the layout session's ONNX inputs and outputs select [V2 dynamic detection](../src/ocr/layout/v2.rs) or [V4 quadrilateral detection and D²RO ordering](../src/ocr/layout/v4.rs). Both use UniRec from the active pack. Only the active pipeline loads.

Managed installs compare verified IDs with the bundled catalog offline. Automatic checks also query the model release after local verification and every six hours unless the user selects manual mode. The reminder opens **Settings → System**. A paused transfer stays paused. Switching packs keeps the previous directory for recovery and atomically replaces the root manifest with metadata for the installed packs. Startup repairs stale manifests.

The ignored `download_and_resume_models` test uses a new absolute `LOCALTEX_TEST_ROOT` with `LOCALTEX_MODELS` unset and downloads both real packs. To inspect the empty home screen on Windows, set `LOCALTEX_TEST_EMPTY=1` for the isolated `interactive_windows_ui` test.

Set `LOCALTEX_V2_MODELS` and `LOCALTEX_MODELS` to model roots containing the official V2 and V4 `opendoc/` folders. Run `cargo test upgrade_legacy_opendoc_without_receipt -- --ignored` to check import, a failed manifest write, upgrade, rollback, and digest enforcement on temporary copies.

## Checks

```sh
cargo fmt --all -- --check
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --profile dev-opt
```

Normal unit tests skip model inference. With weights installed:

```sh
cargo test smoke_if_weights_exist -- --ignored --nocapture --test-threads=1
```

For an isolated Windows UI session, set an absolute, disposable `LOCALTEX_TEST_ROOT` and run the ignored `interactive_windows_ui` test. Set `LOCALTEX_TEST_COMPACT=1` to inspect the minimum window size. The normal application ignores test-only overrides. See [AGENTS.md](../AGENTS.md) for UI verification rules.

## Packaging and releases

```sh
./scripts/bundle-linux.sh
```

```powershell
.\scripts\bundle-windows.ps1
```

Both scripts build the release binary and write application-only packages to `dist/`:

- **Windows:** installer and ZIP. Building the installer requires Inno Setup 7.
- **Linux** produces an AppImage, a DEB, and a tar.gz archive. Install `dpkg-dev`, `curl`, and `squashfs-tools` for packaging.

The Linux script verifies the SHA-256 digest of the [AppImage runtime](https://github.com/AppImage/type2-runtime/releases/tag/20251108) and caches it under `target/appimage/20251108/`. For offline builds, put the matching `runtime-x86_64` or `runtime-aarch64` there first. Update both digests and the bundled runtime license when changing runtimes. The AppImage uses the system graphics libraries and the same glibc baseline as the other Linux packages.

For an older portable installation, keep its `models/` or `share/localtex/models/` directory until the new app has imported the weights. The Debian pre-install script preserves old package-owned weights in `/var/lib/localtex/models` before dpkg removes them.

### Application updates

**Settings → About** checks the latest stable GitHub release. The default is a background check one second after restoring local state and every six hours thereafter. Manual mode disables scheduled requests. Background downloads are opt-in, respect a user pause across restarts, and never install without confirmation. LocalTeX selects the installer for a registered Windows installation, an AppImage for a running AppImage, the DEB for a dpkg installation, or a portable archive elsewhere. The `updates/` directory under the app data directory holds pending downloads.

AppImage updates require a writable directory with space for a second copy and support for atomic file exchange. After saving work, LocalTeX verifies the copy in that directory, swaps it with the running image, and restarts at the same path. A failed `exec` swaps the previous image back. The new version removes the backup after confirming the upgrade. Both FUSE mounts and `--appimage-extract-and-run` use the persistent AppImage path for updates and autostart.

The publish job signs the exact bytes of `SHA256SUMS` with the Ed25519 private key in the Actions secret `LOCALTEX_UPDATE_SIGNING_KEY` (PKCS#8 PEM). It verifies the detached signature against [the public key](../resources/update-key.der) before publishing `SHA256SUMS.sig`. Keep the private key out of the repository and use the same key across releases. Changing the embedded key breaks the update path for installed clients that trust the previous key.

To verify the signature from a checkout, place both files in the repository root and run

```sh
openssl pkeyutl -verify -rawin -pubin -keyform DER -inkey resources/update-key.der \
  -in SHA256SUMS -sigfile SHA256SUMS.sig
```

The client also matches the exact versioned filename and GitHub asset digest to the signed checksum and rechecks the file before handoff. Exercise upgrades using isolated app data and a separate test signing key.

### Release workflow

Use `LocalTeX-v<version>-<platform>-<arch>` as the filename prefix, for example `LocalTeX-v0.1.3-Windows-x86_64-Setup.exe` or `LocalTeX-v0.1.3-Linux-x86_64.deb`. Both portable archives include `-Portable` before the extension. Keep the bundle scripts, release workflow and `Package::file_name` in sync. Installed clients look up the exact filenames in GitHub and the signed checksums.

The [Check workflow](../.github/workflows/check.yml) runs formatting, tests, and Clippy on Windows and Ubuntu 24.04 for pull requests and pushes to `main`. It can also be run manually; newer runs on the same ref cancel older checks.

To publish an application release, update the version in `Cargo.toml` and `Cargo.lock`, push to `main`, and wait for Check to pass before pushing a matching `v*` tag. The [release workflow](../.github/workflows/release.yml) requires a successful Check run for that exact commit, then builds and uploads the application packages without repeating tests or Clippy. If Check is pending or failed, Release stops before building; rerun Release after Check passes. Check [Releases](https://github.com/kenanking/LocalTeX/releases) for available downloads.

## Project layout

| Path | Responsibility |
|---|---|
| `src/main.rs`, `src/identity.rs` | Startup, native menus, app identity, and data/model paths |
| `src/state/` | Document state, capture lifecycle, and OCR jobs |
| `src/capture.rs`, `src/desktop/` | Screen capture, native overlays, hotkeys, and tray integration |
| `src/ocr/` | Layout, image recognition, and handwriting inference |
| `src/doc.rs`, `src/export.rs` | Recognized blocks and export behavior |
| `src/store/` | Local SQLite history and image storage |
| `src/ui/`, `src/preview/` | GPUI interface, source editor, and formula rendering |
| `assets/`, `resources/` | Icons, Linux desktop entry, and Windows installer resources |
| `scripts/`, `.github/workflows/` | Model downloads, packaging, and CI |

Read [AGENTS.md](../AGENTS.md) before changing platform code or the OCR pipeline.
