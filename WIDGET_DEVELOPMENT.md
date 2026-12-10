# Разработка виджетов для Graphite Desk

[English version](WIDGET_DEVELOPMENT.en.md)

Виджет лежит в отдельной папке `widgets/<id>/` и состоит из двух обязательных файлов: `manifest.json` с описанием карточки и `index.html` с разметкой и скриптом. Хост проверяет папку `widgets/` каждые две секунды, поэтому изменения применяются сразу без перезапуска `GraphiteDesk.exe`. Папки с префиксом `_` или `.` сканер пропускает.

## Формат `manifest.json`

Пример манифеста с настройками, которые автоматически появляются на вкладке «Виджеты»:

```json
{
  "id": "example-widget",
  "name": "Пример виджета",
  "description": "Короткое описание для вкладки виджетов",
  "slot": "grid",
  "order": 50,
  "default_enabled": true,
  "default_col": 4,
  "default_row": 0,
  "default_size": "m",
  "min_cols": 2,
  "min_rows": 2,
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
      "key": "opacity_boost",
      "label": "Масштаб эффекта",
      "kind": "range",
      "default": 100,
      "min": 50,
      "max": 200,
      "step": 10,
      "unit": "%"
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

Поля манифеста:

| Поле | Тип | Назначение |
| --- | --- | --- |
| `id` | `string` | Идентификатор (`a-z`, `0-9`, `-`, `_`). Под этим именем создаётся файл `storage/<id>.json`. |
| `name` | `string` | Название в Настройках и в режиме редактирования. |
| `description` | `string` | Короткая подпись во вкладке «Виджеты». |
| `slot` | `"grid" \| "dock"` | `"grid"` ставит карточку на сетку; `"dock"` закрепляет её как боковую панель. |
| `order` | `number` | Порядок сортировки в списке виджетов. |
| `default_enabled` | `boolean` | Включён ли виджет при первом запуске. |
| `default_col`, `default_row` | `number` | Стартовая ячейка на базовой сетке `12×8` (`col` `0..11`, `row` `0..7`). При другой плотности сетки позиция масштабируется. |
| `default_size` | `"s" \| "m" \| "l"` | Начальный пресет размера. |
| `min_cols`, `min_rows` | `number` | Минимальный размер в клетках при растягивании (по умолчанию `2` и `1`). |
| `sizes` | `object` | Размеры `[ширина, высота]` под сетку `12×8` для `s`, `m` и `l`. Если пользователь сменил плотность сетки, они пересчитываются пропорционально. |
| `permissions` | `string[]` | `"storage"` разрешает запись на диск, `"shell"` открывает доступ к `DeskAPI.exec`. |
| `entry` | `string` | Входной HTML-файл (обычно `"index.html"`). |
| `settings_schema` | `array` | Описание полей настроек (`kind`: `"text"`, `"toggle"`, `"date"`, `"select"`, `"range"`). Для `range` поддерживаются `min`, `max`, `step` и `unit`. |

## Тема оформления (`/shell/theme.css`)

Подключите общую таблицу стилей в `<head>`:

```html
<link rel="stylesheet" href="/shell/theme.css" />
```

Оболочка передаёт внутрь каждого `iframe` атрибуты `data-surface`, `data-accent`, `data-scale`, `data-paused` и переменную `--desk-card-alpha`, так что карточка сама подстраивается под выбранный фон, прозрачность и акцент.

Корневой контейнер виджета лучше растягивать на `width: 100%; height: 100%`. Поскольку пользователь может свободно менять размер карточки перетягиванием границ, для адаптации внутри удобно использовать `container-type: size` и единицы `cqw` / `cqh`.

Если у элемента внутри виджета есть своё контекстное меню (например, на строке файла), добавьте ему атрибут `data-own-context="true"`, чтобы оболочка не перехватывала правый клик.

Готовые классы из `theme.css`:
- `.desk-island`: контейнер карточки со скруглением, рамкой и фоном.
- `.desk-head`, `.desk-title`, `.desk-note`: шапка и подписи.
- `.desk-btn`, `.desk-btn--primary`: кнопки в общем стиле.
- `.desk-mono`: моноширинный шрифт с табличными цифрами (`Cascadia Mono`).
- `.desk-meter-track` и `.desk-meter-fill`: полоса прогресса (`transform: scaleX(0..1)`).

Основные CSS-переменные:
- Фоны: `--desk-island`, `--desk-island-deep`, `--desk-island-hover`, `--desk-island-active`, `--desk-drawer`
- Текст: `--desk-ink`, `--desk-ink-2`, `--desk-muted`
- Акценты и границы: `--desk-accent`, `--desk-accent-ink`, `--desk-steel`, `--desk-edge`, `--desk-divider`, `--desk-specular`, `--desk-danger`
- Скругления: `--desk-radius-panel` (`18px`), `--desk-radius-island-lg` (`14px`), `--desk-radius-island` (`12px`), `--desk-radius-pill` (`8px`)

## Мост `window.DeskAPI` (`/shell/sdk.js`)

Подключите SDK перед своим скриптом в конце `<body>`:

```html
<script src="/shell/sdk.js"></script>
```

Подписки на данные:
- `DeskAPI.onSettings(cb)` срабатывает при инициализации и после каждого изменения настроек из `settings_schema`.
- `DeskAPI.getSettings()` синхронно возвращает текущий объект настроек.
- `DeskAPI.saveSettings(patch)` сохраняет изменения настроек в `storage/config.json`.
- `DeskAPI.onSystem(cb)` вызывается раз в секунду, пока стол не перекрыт полноэкранным окном:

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
  battery_percent, // число или null на ПК без батареи
  battery_charging // boolean
}
```

- `DeskAPI.onMedia(cb)` отдаёт состояние активного плеера Windows SMTC (`has_session`, `source`, `title`, `artist`, `album`, `is_playing`, `position_sec`, `duration_sec`, `cover_data_url`).
- `DeskAPI.onAudio(cb)` присылает кадры спектра системного звука из WASAPI Loopback (до ~30 FPS, пока играет звук и стол виден): `{ active, bands, bass, level }`, где `bands` это массив из 24 значений `0..255`, а `bass` и `level` тоже в диапазоне `0..255`.
- `DeskAPI.onClipboard(cb)` возвращает последние скопированные строки Windows `[{ text, preview, is_url, ts }]`.
- `DeskAPI.onSurface(cb)` и `DeskAPI.onConfig(cb)` сообщают о смене режима фона и правках общего конфига.
- `DeskAPI.onShelfChanged(cb)` и `DeskAPI.onDesktopItemsChanged(cb)` оповещают об изменениях в папке Кармана и ярлыков на Рабочем столе.

Методы управления и хранения:
- `await DeskAPI.storage.get(defaultObj)` и `await DeskAPI.storage.set(obj)` читают и сохраняют данные виджета в `storage/<id>.json`.
- `DeskAPI.media.playPause()`, `.next()`, `.prev()`, `.seek(seconds)` управляют системным воспроизведением.
- `DeskAPI.system.toggleMute()` и `.setVolume(0..100)` меняют общую громкость.
- `DeskAPI.clipboard.copy(text)` копирует строку в буфер обмена Windows.
- `DeskAPI.shelf.{ list, addFile, addText, copy, cut, rename, paste, open, reveal, remove, clear }` управляют объектами Кармана.
- `DeskAPI.explorer.reveal(path)` выделяет файл в Проводнике, `DeskAPI.explorer.openWidgetsDir()` открывает папку `widgets/`.
- `DeskAPI.desktop.{ openSettings, enterEditMode, requestRegions, setSurface, reload, quit }` управляют оболочкой. В режиме «На своих обоях» вызывайте `DeskAPI.desktop.requestRegions()`, если внутренние размеры элементов изменились.
- `await DeskAPI.exec.open(target)` открывает файл, URL или программу через `ShellExecuteW` (нужно право `"shell"`).
- `await DeskAPI.exec.run(cmd, args)` запускает команду без консольного окна и возвращает `{ ok, code, stdout, stderr }` (нужно право `"shell"`).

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
