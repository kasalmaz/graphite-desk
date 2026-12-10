# Graphite Desk

[Русская версия](README.md)

A native desktop overlay for Windows 10 and Windows 11 in a matte dark graphite style. It is written in Rust using the Win32 API and the built-in Windows WebView2 runtime. The app does not patch system files or inject into `explorer.exe`, and your standard desktop icons come back automatically when you exit.

<!-- Place a screenshot in docs/preview.png and uncomment the line below -->
<!-- ![Graphite Desk](docs/preview.png) -->

## How it works

On startup, `GraphiteDesk.exe` hides the native Windows desktop icon list (`SysListView32`) without deleting or moving any files in your `Desktop` folder. It creates a borderless host window pinned to the bottom Z-order (`HWND_BOTTOM`), so it stays out of `Alt+Tab` and never jumps over browsers or games.

In wallpaper cutout mode, the host masks the window to the exact shapes of active cards via `SetWindowRgn`. Empty space between widgets is not part of the window at all, so mouse selection and the native Windows context menu pass straight through to your wallpaper. When a maximized window or fullscreen game covers the monitor, the engine pauses animations and background polling.

The Rust host uses around 10–15 MB of RAM, and the shared system WebView2 process tree adds roughly 100–160 MB depending on active widgets.

## Built-in widgets

All widgets live on a `12×8` grid where you can drag cards, switch sizes (`S / M / L`), or toggle them off:

- Clock, weather, and focus timer — shows time, date, and current weather via Open-Meteo (no API key needed; city defaults to your system timezone or any custom city). Includes a built-in 15 / 25 / 50 minute focus timer.
- File pocket (Drop Shelf) — a staging tray for temporary files, screenshots, and links. Dropped files are kept in `storage/shelf/`, and the `Ctrl+V` button puts them on the Windows clipboard as real `CF_HDROP` file objects so you can paste them straight into Telegram, Discord, or File Explorer.
- Notes and clipboard — a task list, a plain scratchpad, and recent Windows clipboard text history with pinning.
- Music player — a vinyl-style controller wired to Windows SMTC. Works with Spotify, browsers, and other media apps without accounts or tokens. Clicking the outer ring seeks the track, scrolling adjusts system volume, and middle-clicking toggles mute.
- System pulse — laptop battery state, CPU and RAM usage, and free space on local drives.
- Calendar and countdown — current month grid and a day counter to a chosen date (disabled by default; toggle it in Settings).
- App dock — a slide-out launcher on the left or right edge that pulls real 64×64 shell icons from your Desktop shortcuts. You can sort shortcuts into custom folders by dragging them in Settings or via right-click.

## Download and run

Grab `GraphiteDesk-v1.0-win64.zip` from **Releases**, extract it anywhere, and run `GraphiteDesk.exe`. Administrator privileges are not required.

Requires Windows 10 (1903+) or Windows 11 x64 with Microsoft Edge WebView2 Runtime installed (preinstalled on Windows 11). Keep `WebView2Loader.dll` next to `GraphiteDesk.exe`.

Right-click any widget or use the tray icon to open Settings or layout editing. Changes apply immediately and are saved to `storage/config.json`.

## Restoring the default desktop

Exiting through the tray menu or Settings restores Windows desktop icons right away. Crash and panic hooks also restore icon visibility on unexpected termination. If anything still gets stuck, run `restore-icons.bat` (or `GraphiteDesk.exe --restore-icons`).

## Building from source

Install Rust (`rustup`) with either the standard Windows `msvc` toolchain (Visual Studio Build Tools) or `x86_64-pc-windows-gnullvm` with `llvm-mingw`.

```powershell
git clone https://github.com/kasalmaz/graphite-desk.git
cd graphite-desk
cargo test
cargo build --release
```

Copy the built executable as `GraphiteDesk.exe` into the repository root alongside `shell/` and `widgets/`. For `gnullvm` builds, also keep `WebView2Loader.dll` from the `webview2-com-sys` build directory next to the executable.

## Writing custom widgets

Each widget is a folder inside `widgets/` containing `manifest.json` and `index.html`. The host watches the folder and hot-reloads edits automatically. See [WIDGET_DEVELOPMENT.en.md](WIDGET_DEVELOPMENT.en.md) for the manifest schema, theme variables, and `window.DeskAPI` reference.

## Current limitations

Right now the overlay targets the primary monitor. Per-monitor layouts are planned for a later update.

## License

Licensed under the [MIT License](LICENSE).
