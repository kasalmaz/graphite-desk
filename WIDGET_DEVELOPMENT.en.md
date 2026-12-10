# Writing Widgets for Graphite Desk

[Русская версия](WIDGET_DEVELOPMENT.md)

A widget is a folder inside `widgets/<id>/` with at least two files: `manifest.json` for metadata and grid layout, and `index.html` for UI and logic. The host polls `widgets/` every two seconds, so edits appear on the desktop without restarting `GraphiteDesk.exe`. Folders starting with `_` or `.` are ignored.

## `manifest.json` format

Example manifest with declarative settings rendered automatically inside the Settings panel:

```json
{
  "id": "example-widget",
  "name": "Example Widget",
  "description": "Short summary shown in the Widgets tab",
  "slot": "grid",
  "order": 50,
  "default_enabled": true,
  "default_col": 4,
  "default_row": 0,
  "default_size": "m",
  "sizes": {
    "s": [3, 2],
    "m": [4, 2],
    "l": [5, 4]
  },
  "permissions": ["storage"],
  "entry": "index.html",
  "settings_schema": [
    {
      "key": "refresh_sec",
      "label": "Refresh interval",
      "kind": "select",
      "default": "60",
      "options": [
        { "value": "30", "label": "30 seconds" },
        { "value": "60", "label": "1 minute" }
      ]
    },
    {
      "key": "compact",
      "label": "Compact layout",
      "kind": "toggle",
      "default": false
    }
  ]
}
```

Field reference:

| Field | Type | Purpose |
| --- | --- | --- |
| `id` | `string` | Unique identifier (`a-z`, `0-9`, `-`, `_`). Storage writes to `storage/<id>.json`. |
| `name` | `string` | Display name in Settings and edit mode. |
| `description` | `string` | Short summary shown in the Widgets tab. |
| `slot` | `"grid" \| "dock"` | `"grid"` places the card on the `12×8` grid; `"dock"` reserves it for the edge bar. |
| `order` | `number` | Sort order in widget lists. |
| `default_enabled` | `boolean` | Whether the widget starts enabled on a fresh config. |
| `default_col`, `default_row` | `number` | Initial grid cell (`col` `0..11`, `row` `0..7`). |
| `default_size` | `"s" \| "m" \| "l"` | Default size preset. |
| `sizes` | `object` | Grid spans `[width_cells, height_cells]` for `s`, `m`, and `l`. |
| `permissions` | `string[]` | `"storage"` for disk persistence, `"shell"` for `DeskAPI.exec` calls. |
| `entry` | `string` | Entry HTML file (typically `"index.html"`). |
| `settings_schema` | `array` | Declarative setting fields (`kind`: `"text"`, `"toggle"`, `"date"`, `"select"`). |

## Shared theme (`/shell/theme.css`)

Include the stylesheet in `<head>`:

```html
<link rel="stylesheet" href="/shell/theme.css" />
```

The shell propagates `data-surface`, `data-accent`, `data-scale`, `data-paused`, and `--desk-card-alpha` into every widget `iframe`, so cards match the user's selected surface, opacity, and accent color.

Helper classes from `theme.css`:
- `.desk-island` — card container with rounded corners, border, and surface background.
- `.desk-head`, `.desk-title`, `.desk-note` — header layout and muted labels.
- `.desk-btn`, `.desk-btn--primary` — standard and primary buttons.
- `.desk-mono` — monospace font with tabular numbers (`Cascadia Mono`).
- `.desk-meter-track` and `.desk-meter-fill` — progress bar scaled via `transform: scaleX(0..1)`.

Core CSS custom properties:
- Surfaces: `--desk-island`, `--desk-island-deep`, `--desk-island-hover`, `--desk-island-active`, `--desk-drawer`
- Text: `--desk-ink`, `--desk-ink-2`, `--desk-muted`
- Accents and borders: `--desk-accent`, `--desk-accent-ink`, `--desk-steel`, `--desk-edge`, `--desk-divider`, `--desk-specular`
- Radii: `--desk-radius-panel` (`18px`), `--desk-radius-island-lg` (`14px`), `--desk-radius-island` (`12px`), `--desk-radius-pill` (`8px`)

## Host bridge `window.DeskAPI` (`/shell/sdk.js`)

Load the SDK right before your script at the end of `<body>`:

```html
<script src="/shell/sdk.js"></script>
```

Subscriptions:
- `DeskAPI.onSettings(cb)` — fires on init and whenever a setting from `settings_schema` changes.
- `DeskAPI.getSettings()` — returns the current widget settings object synchronously.
- `DeskAPI.saveSettings(patch)` — merges fields into `storage/config.json`.
- `DeskAPI.onSystem(cb)` — fires once per second while the desktop is visible:

```js
{
  cpu_percent,
  ram_percent,
  ram_used_gb,
  ram_total_gb,
  uptime_minutes,
  is_muted,
  volume_percent,
  disks: [{ mount, free_gb, total_gb, used_percent }],
  battery_percent, // number or null on desktop PCs
  battery_charging // boolean
}
```

- `DeskAPI.onMedia(cb)` — current Windows SMTC media session (`has_session`, `source`, `title`, `artist`, `album`, `is_playing`, `position_sec`, `duration_sec`, `cover_data_url`).
- `DeskAPI.onClipboard(cb)` — recent Windows clipboard text entries `[{ text, preview, is_url, ts }]`.
- `DeskAPI.onSurface(cb)` and `DeskAPI.onConfig(cb)` — surface mode and full config updates.

Actions and storage:
- `await DeskAPI.storage.get(defaultObj)` and `await DeskAPI.storage.set(obj)` — read and write `storage/<id>.json`.
- `DeskAPI.media.playPause()`, `.next()`, `.prev()`, `.seek(seconds)` — control active playback.
- `DeskAPI.system.toggleMute()` and `.setVolume(0..100)` — control system master audio.
- `DeskAPI.clipboard.copy(text)` — write text to the Windows clipboard.
- `DeskAPI.shelf.{ list, addFile, addText, copy, open, reveal, remove, clear }` — interact with Drop Shelf storage.
- `await DeskAPI.exec.open(target)` — open a file, URL, or app via `ShellExecuteW` (requires `"shell"` permission).
- `await DeskAPI.exec.run(cmd, args)` — run a command without a console window; returns `{ ok, code, stdout, stderr }` (requires `"shell"` permission).

## Minimal example

```html
<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8" />
  <link rel="stylesheet" href="/shell/theme.css" />
  <style>
    html, body { width: 100%; height: 100%; overflow: hidden; }
    .card { width: 100%; height: 100%; padding: 14px; display: flex; flex-direction: column; justify-content: space-between; }
    .val { font-size: 28px; color: var(--desk-ink); }
  </style>
</head>
<body>
  <div class="desk-island card">
    <div class="desk-head"><span class="desk-title">CPU Load</span></div>
    <div id="cpu" class="val desk-mono">0%</div>
  </div>
  <script src="/shell/sdk.js"></script>
  <script>
    DeskAPI.onSystem((s) => {
      document.getElementById('cpu').textContent = `${s.cpu_percent ?? 0}%`;
    });
  </script>
</body>
</html>
```
