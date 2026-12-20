<p align="center">
  <img src="assets/icon.svg" width="80" height="80" alt="LocalTeX icon">
</p>
<h1 align="center">LocalTeX</h1>
<p align="center"><strong>Offline OCR for text, equations and tables.</strong><br>
Turn screenshots and handwritten formulas into editable Markdown or LaTeX.</p>
<p align="center">
  <a href="https://github.com/kenanking/LocalTeX/releases/latest">Download LocalTeX</a> ·
  <a href="docs/development.md">Development guide</a> ·
  <a href="https://github.com/kenanking/LocalTeX/issues">Report an issue</a>
</p>

![LocalTeX showing the Gaussian integral above its Markdown source and rendered preview](docs/images/main-window.png)

## Get LocalTeX

LocalTeX runs on **Windows x64** and **Ubuntu 24.04 LTS** (x86_64, X11).

1. Download the screenshot model from the home screen. The drawing board offers a separate handwriting model. You can also [preload both models](docs/development.md#models).
2. Press **Ctrl+Alt+M** to capture a region or **Ctrl+V** to paste an image.
3. Press **Ctrl+E** to edit the source alongside the preview. Copy the result as Markdown or LaTeX, or open it in Word.

Search your local history, mark snips as correct or wrong, and export wrong samples or all snips from **Settings → Data**.

## Upgrading to v0.1.6

- **v0.1.4 or earlier** — In-app installation may be unavailable. Save your work, quit LocalTeX and [reinstall v0.1.6 manually](https://github.com/kenanking/LocalTeX/releases/tag/v0.1.6).
- **v0.1.5** — Open **Settings → About → Check for updates**.

Your existing OpenDoc V2 model still works offline. After upgrading the app, you can download V4 (223.6 MB) from **Settings → System → OCR models**.

If you might downgrade, back up your data folder before first launch. Older versions cannot open the upgraded library. The default folder is `%LOCALAPPDATA%\localtex` on Windows and `~/.local/share/localtex` on Linux.

## License

[MIT](LICENSE). Dependencies and model weights retain their respective licenses.
