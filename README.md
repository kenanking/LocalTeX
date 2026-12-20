<p align="center">
  <img src="assets/icon.svg" width="96" height="96" alt="LocalTeX icon">
</p>
<h1 align="center">LocalTeX</h1>
<p align="center"><strong>Turn screenshots into text, formulas, and tables you can use.</strong></p>
<p align="center">Offline OCR for papers, lecture notes, and everyday research.<br>Capture a region, review the result, and copy Markdown or LaTeX.</p>
<p align="center">
  <a href="#get-localtex">Get LocalTeX</a> ·
  <a href="docs/development.md">Development</a> ·
  <a href="https://github.com/kenanking/LocalTeX/issues">Report an issue</a>
</p>
<p align="center">
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux%20X11-555555" alt="Windows and Linux X11">
  <img src="https://img.shields.io/badge/OCR-offline-287a50" alt="Offline OCR">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>

![LocalTeX main window with an original equation image, recognized text and formulas, and the snip history](docs/images/main-window.png)

## Why LocalTeX?

- **Offline and private.** Recognize locally without an account, API key, or cloud service.
- **Images and handwriting.** Extract text, formulas, and tables from screenshots, or write formulas on the drawing board.
- **Ready to reuse.** Copy Markdown or LaTeX, or open the result in Word.
- **Review and revisit.** Edit recognized content and find earlier results in a searchable local history.

## Get LocalTeX

Check [Releases](https://github.com/kenanking/LocalTeX/releases) for available builds and release notes.

| Platform | Support |
|---|---|
| Windows x86_64 | Native desktop app, screen capture, global shortcuts, and system tray |
| Linux x86_64, X11 | Ubuntu 24.04 LTS (glibc 2.39); Ubuntu 22.04 is not supported |
| Linux Wayland | Not supported; use an X11 session |
| macOS | Outside the supported platforms |

Download the screenshot model (224 MB) from the home screen. The drawing board offers the handwriting model separately (20.2 MB). **Settings → System** lets you pause, resume, and check for model updates. LocalTeX reuses compatible installed models and recognizes content offline. For an offline setup, [preload the models](docs/development.md#models).

**Upgrading from v0.1.5 or earlier?** Update LocalTeX to v0.1.6 or later before downloading OpenDoc V4. Older versions may report that the new model is incompatible. Your existing V2 model keeps working offline after the app update. Choose **Review** in the model update notification or open **Settings → System** to download V4. You can pause the download and resume it after restarting.

**Before upgrading**, if you might return to an older app version, quit LocalTeX and back up its data folder (`%LOCALAPPDATA%\localtex` on Windows or `$XDG_DATA_HOME/localtex`, normally `~/.local/share/localtex`, on Linux). On first launch, v0.1.6 upgrades the snip library to schema v4. Older versions cannot open the upgraded library. Switching back to the V2 model leaves the library at v4.

**Settings → About** controls automatic checks for app and model updates at startup and every six hours. Background downloads apply only to app updates. You choose when to install the app update and when to download a model.

When a download is ready, the main window offers to install it. Choose **Later** to dismiss the prompt for that version, even across restarts. The tray menu and **About** keep the update available.

| Package | How to update |
|---|---|
| Windows installer | Choose **Restart and install**. LocalTeX saves your work, installs the update, and reopens. |
| Linux AppImage | Choose **Restart and install**. LocalTeX replaces the file in place and reopens at the same path. |
| Linux DEB | Open the system installer, confirm the upgrade, and reopen LocalTeX. |
| ZIP or tar.gz | Open the download location, quit LocalTeX, and extract the new archive. |

For AppImage updates, save the file in a writable folder, mark it executable, and launch it from there. If FUSE is unavailable, run it with `--appimage-extract-and-run`. The same X11 and Ubuntu requirements apply. If your version has no About tab, upgrade once from [Releases](https://github.com/kenanking/LocalTeX/releases).

## Feedback

[Open an issue](https://github.com/kenanking/LocalTeX/issues) with your OS, the version shown in **Settings → About**, and steps to reproduce. For OCR issues, include an image you are comfortable sharing and the expected result.

## For developers

LocalTeX is a single Rust package built with [GPUI](https://github.com/zed-industries/gpui). Recognition uses local ONNX models: PP-DocLayoutV4 + UniRec-0.1B for images, and a separate stroke-based model for the drawing board.

- [Development guide](docs/development.md): prerequisites, build/run commands, model setup, checks, packaging, and project layout.
- [Agent guide](AGENTS.md): project conventions and platform constraints.

## License

LocalTeX is [MIT licensed](LICENSE). Built with [GPUI](https://github.com/zed-industries/gpui), [ONNX Runtime](https://github.com/microsoft/onnxruntime), [xcap](https://github.com/nashaofu/xcap), [MathGlyph](https://crates.io/crates/mathglyph), and [RaTeX](https://crates.io/crates/ratex-layout). Dependencies and model weights retain their respective licenses.
