# Разработка виджетов для Graphite Desk

[English version](WIDGET_DEVELOPMENT.en.md)

Виджет — это обычная папка внутри `widgets/<id>/`, в которой лежат два файла: `manifest.json` с описанием карточки и `index.html` с её интерфейсом и логикой. Хост сам раз в две секунды проверяет папку `widgets/` на изменения, поэтому правки подхватываются на столе без перезапуска `GraphiteDesk.exe`. Папки, чьё имя начинается с `_` или `.`, сканер пропускает.

## Формат `manifest.json`

Пример манифеста с настройками, которые автоматически появятся в окне Настроек:

```json
{
  "id": "example-widget",
  "name": "Пример виджета",
  "description": "Краткое описание для вкладки виджетов",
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
      "label": "Интервал обновления",
      "kind": "select",
      "default": "60",
      "options": [
        { "value": "30", "label": "30 секунд" },
        { "value": "60", "label": "1 минута" }
      ]
    },
    {
      "key": "compact",
      "label": "Компактный вид",
      "kind": "toggle",
      "default": false
    }
  ]
}
```

Описание полей:

| Поле | Тип | Что делает |
| --- | --- | --- |
| `id` | `string` | Уникальный идентификатор (`a-z`, `0-9`, `-`, `_`). Под этим именем создаётся файл хранения `storage/<id>.json`. |
| `name` | `string` | Название в Настройках и в режиме редактирования. |
| `description` | `string` | Короткая подпись во вкладке «Виджеты». |
| `slot` | `"grid" \| "dock"` | `"grid"` — обычная карточка на сетке `12×8`; `"dock"` — боковая панель. |
| `order` | `number` | Порядок сортировки в списке виджетов. |
| `default_enabled` | `boolean` | Включён ли виджет сразу при чистом конфиге. |
| `default_col`, `default_row` | `number` | Стартовая позиция на сетке (`col` от `0` до `11`, `row` от `0` до `7`). |
| `default_size` | `"s" \| "m" \| "l"` | Начальный размер. |
| `sizes` | `object` | Размеры в ячейках сетки `[ширина, высота]` для вариантов `s`, `m` и `l`. |
| `permissions` | `string[]` | Права виджета: `"storage"` для записи на диск, `"shell"` для запуска файлов и команд через `DeskAPI.exec`. |
| `entry` | `string` | Входной HTML-файл (обычно `"index.html"`). |
| `settings_schema` | `array` | Описание полей настроек (`kind`: `"text"`, `"toggle"`, `"date"`, `"select"`). |

## Тема оформления (`/shell/theme.css`)

Подключите общую таблицу стилей в `<head>`:

```html
<link rel="stylesheet" href="/shell/theme.css" />
```

Оболочка синхронизирует с каждым `iframe` текущие атрибуты `data-surface`, `data-accent`, `data-scale`, `data-paused` и переменную `--desk-card-alpha`, так что карточка автоматически подстраивается под выбранную пользователем тему и прозрачность.

Базовые классы из `theme.css`:
- `.desk-island` — контейнер карточки со скруглением, рамкой и фоном.
- `.desk-head`, `.desk-title`, `.desk-note` — шапка и вспомогательные подписи.
- `.desk-btn`, `.desk-btn--primary` — кнопки в общем стиле.
- `.desk-mono` — моноширинный шрифт с табличными цифрами (`Cascadia Mono`).
- `.desk-meter-track` и `.desk-meter-fill` — полоса индикатора (значение задаётся через `transform: scaleX(0..1)`).

Основные CSS-переменные:
- Фоны: `--desk-island`, `--desk-island-deep`, `--desk-island-hover`, `--desk-island-active`, `--desk-drawer`
- Текст: `--desk-ink`, `--desk-ink-2`, `--desk-muted`
- Акценты и границы: `--desk-accent`, `--desk-accent-ink`, `--desk-steel`, `--desk-edge`, `--desk-divider`, `--desk-specular`
- Скругления: `--desk-radius-panel` (`18px`), `--desk-radius-island-lg` (`14px`), `--desk-radius-island` (`12px`), `--desk-radius-pill` (`8px`)

## Системный мост `window.DeskAPI` (`/shell/sdk.js`)

Подключите скрипт перед своим кодом в конце `<body>`:

```html
<script src="/shell/sdk.js"></script>
```

Подписки на данные:
- `DeskAPI.onSettings(cb)` — вызывается при загрузке и сразу после правки настроек из `settings_schema`.
- `DeskAPI.getSettings()` — возвращает текущий объект настроек виджета.
- `DeskAPI.saveSettings(patch)` — обновляет поля в `storage/config.json`.
- `DeskAPI.onSystem(cb)` — приходит раз в секунду, когда стол не перекрыт полноэкранным окном. Формат объекта:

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
  battery_percent, // число или null, если нет батареи
  battery_charging // boolean
}
```

- `DeskAPI.onMedia(cb)` — отдаёт состояние активного плеера Windows SMTC (`has_session`, `source`, `title`, `artist`, `album`, `is_playing`, `position_sec`, `duration_sec`, `cover_data_url`).
- `DeskAPI.onClipboard(cb)` — последние скопированные в Windows строки `[{ text, preview, is_url, ts }]`.
- `DeskAPI.onSurface(cb)` и `DeskAPI.onConfig(cb)` — изменения режима стола и общего конфига.

Методы управления и хранения:
- `await DeskAPI.storage.get(defaultObj)` и `await DeskAPI.storage.set(obj)` — сохраняют данные виджета в `storage/<id>.json`.
- `DeskAPI.media.playPause()`, `.next()`, `.prev()`, `.seek(seconds)` — управление воспроизведением.
- `DeskAPI.system.toggleMute()` и `.setVolume(0..100)` — системная громкость.
- `DeskAPI.clipboard.copy(text)` — записывает строку в системный буфер обмена.
- `DeskAPI.shelf.{ list, addFile, addText, copy, open, reveal, remove, clear }` — доступ к хранилищу «Кармана».
- `await DeskAPI.exec.open(target)` — открывает файл, URL или программу через `ShellExecuteW` (требует `"shell"` в `permissions`).
- `await DeskAPI.exec.run(cmd, args)` — запускает фоновую команду без консольного окна и возвращает `{ ok, code, stdout, stderr }` (требует `"shell"` в `permissions`).

## Минимальный пример

```html
<!DOCTYPE html>
<html lang="ru">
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
    <div class="desk-head"><span class="desk-title">Загрузка CPU</span></div>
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
