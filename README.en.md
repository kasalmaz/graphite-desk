# Graphite Desk

[Русская версия](README.md)

An interactive desktop overlay for Windows 10 and Windows 11 in a matte dark style. Built with Rust on top of the Win32 API and the system WebView2 runtime. It does not touch system files or inject into `explorer.exe`, and your standard desktop icons come back when you exit.

<!-- Place a screenshot in docs/preview.png and uncomment the line below -->
<!-- ![Graphite Desk](docs/preview.png) -->

## How it works

On launch, `GraphiteDesk.exe` hides the native Windows desktop icon view (`SysListView32`). Your actual shortcuts and files in the `Desktop` folder stay untouched. The app opens a borderless window pinned to the bottom Z-order (`HWND_BOTTOM`), so it stays out of `Alt+Tab` and does not cover browsers or games.

There are three background modes: wallpaper cutout, smoked glass, and solid matte graphite. In cutout mode, the host masks the window to the active widget shapes via `SetWindowRgn`. Empty space between cards has no window at all, so mouse selection and the regular Windows desktop menu pass straight through to your wallpaper. When a game or fullscreen window covers the screen, animations and background polling pause automatically.

The Rust host takes around 10–15 MB of RAM. The WebView2 process tree adds roughly 100–160 MB depending on how many widgets are enabled.

## Grid and widgets

The default layout uses a `12×8` grid, and you can adjust its density anywhere from `8×6` to `24×16` (presets included: `10×6`, `12×8`, `16×10`, `20×12`). In edit mode, cards can be dragged to any cell and resized from their edges or corners, or switched between `S / M / L` presets in Settings.

| Widget | What it does |
| --- | --- |
| Clock & weather (`clock`) | 24h or 12h clock with optional seconds, date, Open-Meteo weather without API keys, and a 15 / 25 / 50-minute focus timer with an end chime. |
| File pocket (`drop-shelf`) | Temporary tray for files, screenshots, and links stored in `storage/shelf/` with two-way folder sync. Supports `Ctrl+C`, `Ctrl+X`, `Ctrl+V` (including clipboard screenshots) and `F2` rename. Copied items go onto the Windows clipboard as real `CF_HDROP` files you can paste into Telegram or Explorer. |
| Music player (`spotify-vinyl`) | Vinyl controller hooked up to Windows SMTC (works with Spotify, browsers, and other players with no login). Click the outer ring to seek, scroll to change volume, middle-click to mute. Switches to a horizontal layout when stretched wide. Includes a two-layer WASAPI equalizer (reactive glow and outer wave rings), both toggleable. |
| Notes & clipboard (`notes`) | Task list, scratchpad, and Windows clipboard text history (up to 25 entries) with pinning. |
| System pulse (`system-pulse`) | Laptop battery status, CPU and RAM usage, and local drive space with high-load highlights. |
| Calendar & countdown (`countdown`) | Current month grid and day counter to a target date (off by default, enable in Settings). |
| App dock (`app-dock`) | Slide-out bar on the left or right edge pulling shell icons from your Desktop shortcuts. Lets you drag items into custom folders or hide entries you do not need. |

## Color themes

The Appearance tab comes with 7 presets ranging from Matte Graphite and pure OLED to a light theme. You can tune hue, saturation, brightness, card tint, and border contrast by hand, or click "Match wallpaper" to pull three palette options from your current Windows background. Custom setups can be saved as personal profiles or shared via a `GD1:...` code.

## Download and run

Prebuilt binaries are in [Releases](https://github.com/kasalmaz/graphite-desk/releases/latest) (`GraphiteDesk-v1.0-win64.zip`). Extract the archive anywhere and run `GraphiteDesk.exe`. Administrator rights are not required.

Because the executable is not signed with a commercial certificate, Windows SmartScreen may show a warning on the first launch — click "More info" → "Run anyway".

Requirements: Windows 10 (1903+) or Windows 11 x64 and Microsoft Edge WebView2 Runtime (already preinstalled on Windows 11). Keep `WebView2Loader.dll` in the same folder as `GraphiteDesk.exe`.

Right-click any widget or use the tray icon to open Settings or edit the layout. All changes apply right away and save to `storage/config.json`.

## Restoring the default desktop

Exiting through the tray menu or the quit button in Settings turns Windows desktop icons back on immediately. Panic hooks handle unexpected crashes, and `restore-icons.bat` (`GraphiteDesk.exe --restore-icons`) is included in the folder to force-close the app and bring your icons back if needed.

## Building from source

Install Rust (`rustup`) along with either the Windows `msvc` toolchain (Visual Studio Build Tools) or `x86_64-pc-windows-gnullvm` with `llvm-mingw`.

```powershell
git clone https://github.com/kasalmaz/graphite-desk.git
cd graphite-desk
cargo test
cargo build --release
```

Copy `graphite-desk.exe` from `target/.../release/` to the repository root as `GraphiteDesk.exe` next to `shell/` and `widgets/`. For `gnullvm` builds, also copy `WebView2Loader.dll` from the `webview2-com-sys` build output next to the executable.

## Custom widgets

Each widget lives in its own folder under `widgets/` with a `manifest.json` and `index.html`. The host checks that folder every two seconds and reloads edits without restarting the app. See [WIDGET_DEVELOPMENT.en.md](WIDGET_DEVELOPMENT.en.md) for the manifest schema, theme tokens, and `window.DeskAPI` methods.

## Current limitations

The overlay currently targets the primary monitor only. Multi-monitor layout support is not implemented yet.

## License

Released under the [MIT License](LICENSE).
