# RenkuCapture

[![CI](https://github.com/ltouati/RenkuCapture/actions/workflows/ci.yml/badge.svg)](https://github.com/ltouati/RenkuCapture/actions/workflows/ci.yml)

Fast floating-HUD screenshot and screen recording tool for RenkuOS with window selection, timed captures, corner previews, and a Deskbar stop indicator.

![Capture HUD and Options Popover](docs/screenshots/capture-hud-options.png)

| Window Capture (Dark, French) | Floating Corner Preview |
| :---: | :---: |
| ![Capture Window Dark FR](docs/screenshots/capture-window-dark-fr.png) | ![Capture Corner Thumbnail](docs/screenshots/capture-corner-thumb.png) |

![Deskbar Recording Stop Indicator](docs/screenshots/capture-recording-tray.png)

## What It Does

- **Five capture modes in one floating bar:** Capture the **Entire Screen**, a single **Window** (with live hover highlight and title badge), a custom **Selection** marquee, or **Record Screen** / **Record Portion**.
- **Crisp PNG stills & reliable video recordings:** Saves collision-free PNG screenshots and records H.264 MP4 videos via `ffmpeg` when installed—falling back automatically to a built-in pure-Rust MJPEG AVI recorder with atomic finalization.
- **Instant corner preview with `Copy File Path`:** After every capture, a floating corner thumbnail lets you click to open the file, **Copy File Path** to the clipboard, or move it to **Trash** (with drag-off safety and hover-to-pause auto-dismiss).
- **Compact Deskbar recording indicator:** While recording, a stop button sits in Deskbar (and pressing your capture shortcut again cleanly stops and saves the recording).
- **Clear error feedback (`ErrorToastView`):** If a screenshot or recording fails, a Deskbar-aware localized toast explains what happened and lets you dismiss with `Esc`, `Enter`, or **Close**—never silently exiting.
- **Configurable options, 5 languages & HiDPI scaling:** Choose your save folder, timer (**None / 3 s / 5 s / 10 s**), cursor visibility, and selection memory; automatically matches your RenkuOS language (**English, French, German, Spanish, Japanese**), Light/Dark theme, and HiDPI font size with **0 Hz** idle overhead.

## Quick Start

Download the latest `.hpkg` from [GitHub Releases](https://github.com/ltouati/RenkuCapture/releases) and install it on RenkuOS (`x86_64`):

```bash
pkgman install -y renku_capture-<version>-1-x86_64.hpkg
```

Installing the package automatically registers the global shortcuts **`PrintScreen`** and **`Ctrl+Shift+5`**. You can also open **Capture** from Deskbar **Applications → Capture** or run `renku-capture` in Terminal.

## Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `PrintScreen` or `Ctrl+Shift+5` | Open Capture HUD (or stop an active recording) |
| `1` / `2` / `3` | Switch to **Entire Screen**, **Window**, or **Selection** |
| `4` / `5` | Switch to **Record Screen** or **Record Portion** |
| `Enter` | Capture / start recording (or dismiss an error toast) |
| `Esc` | Cancel countdown, close **Options**, stop recording, or dismiss HUD / preview |

---

<details>
<summary><strong>Command-Line Options</strong></summary>

```bash
renku-capture --mode <screen|window|selection|record|record-portion>
renku-capture --capture-now                # Trigger capture immediately
renku-capture --record-seconds <N>         # Record for 1–60 seconds and finalize
renku-capture --stop-recording             # Stop an active recording via IPC
renku-capture --has-tray                   # Exit 0 if the Deskbar recording indicator is active
renku-capture --open-options               # Open with the Options popover expanded
renku-capture --install-shortcuts          # Register PrintScreen & Ctrl+Shift+5 in shortcuts_settings
renku-capture --dark | --light             # Force Dark or Light theme
renku-capture --locale <en|fr|de|es|ja>    # Override UI language
```

</details>

<details>
<summary><strong>Building from Source</strong></summary>

```bash
# Host unit & headless GPUI tests + Clippy
cargo test --target x86_64-unknown-linux-gnu
cargo clippy --target x86_64-unknown-linux-gnu --all-targets -- -D warnings

# Cross-compile & package .hpkg for RenkuOS x86_64
cargo build -Z build-std=std,panic_unwind --release --target x86_64-unknown-haiku
./scripts/build-hpkg.sh
```

</details>

<details>
<summary><strong>Architecture &amp; Privacy/Security</strong></summary>

- **Safe Rust + Minimal C++ Bridge:** Core UI, layout, settings, PNG/AVI/MP4 capture orchestration, and shortcuts management enforce `#![forbid(unsafe_code)]`; thin C++ helpers in `cpp/` wrap Haiku's `BScreen::GetBitmap`, window list queries, Deskbar tray add-on, and `shortcuts_settings` registration.
- **Symlink-Safe Atomic Storage:** Settings (`~/config/settings/RenkuCapture/settings.json`) and captured files use `O_NOFOLLOW` checks, private temporary files, and atomic renames so partial captures or symlink tricks cannot overwrite unrelated files.
- **100% Local:** Captures stay strictly on your local filesystem with zero network access.

</details>

## License

MIT — see [LICENSE](LICENSE).
