# Electron/OHIF: правки вьюера и оболочки

## Раскладка

| Путь | Роль |
| --- | --- |
| `app-config.js` | основная конфигурация: хоткеи, команды, стили. Рабочая копия — `www/app-config.js` |
| `kddv-theme.css` | палитра и правки вида поверх `app.bundle.css`. Рабочая копия — `www/kddv-theme.css` |
| `mpr-reslice.js` | CPU-реслайс плоскостей MPR: выборка из массива вокселей, без 3D-текстуры. Рабочая копия — `www/mpr-reslice.js`, ссылку ставит `apply-viewer-fixes.py` |
| `compatibility/` | патчи бандлов, их оригиналы (`*.original.js.gz`) и записи применения |
| `viewer_ui.py`, `kddv_ui.py`, `apply-*.py`, `split_volume_texture.py` | скрипты, которые пересобирают бандлы из оригиналов и патчей |
| `server/` | Rust-сервер: раздача `www`, метаданные для импортёра |
| `desktop/` | оболочка Electron |
| `www/` | замороженная сборка OHIF 3.13.12 |
| `verification/` | проверки и генераторы искусственных серий |
| `nix/`, `flake.nix` | пакеты `kddv-desktop`, `kddv-local`, `kddv-server` |
| `local_metadata.py` | эталон чтения метаданных на pydicom для `verification/compare-metadata.py` |

## Правила

- Исследования пользователя не изменять. Для проверок — искусственные серии
  из `verification/make-import-fixtures.py` и `make-large-volume-fixture.py`.
- После правки `app-config.js` скопировать его в `www/app-config.js`; то же для
  `kddv-theme.css`. Расхождение копий ловит `node verification/test-config-sync.cjs`.
  Перезапуск службы не нужен: сервер отдаёт файл с диска, в окне достаточно
  `Ctrl+Shift+R`. `.gz`-дубли не нужны — сервер не отдаёт gzip по
  `Accept-Encoding`.
- Ссылку на `kddv-theme.css` ставит `apply-viewer-fixes.py` в `www/index.html`
  (сразу после `app.bundle.css`). Из `app-config.js` так делать нельзя: он
  исполняется, пока `<head>` ещё разбирается, и `<link>` окажется перед
  `app.bundle.css` — выиграют цвета сборки. Токены живут только в
  `kddv-theme.css`; правила вида «жёлтая рамка при удержании Z» — в
  `kddvStyle` внутри `app-config.js`.
- Настройки пользователя (`F12`: скорости, окна W/C и их клавиши) живут в
  `localStorage` под ключом `kddv.settings.v1`, а не в файле: `www/` в пакете
  только для чтения. Значения по умолчанию — `defaultSettings` в
  `app-config.js`; штатные привязки `1`–`4` к CT-пресетам из сборки сняты
  фильтром в `ohif.hotkeyBindings`, иначе одна клавиша делала бы две вещи.
  `localStorage` принадлежит origin (`http://127.0.0.1:<порт>`), поэтому порт
  окна постоянный — см. лестницу портов в разделе «Оболочка»: со случайным
  портом настройки пропадали при каждом перезапуске.
  Каждая скорость — ползунок и числовое поле на одно значение: подпись и
  подсказка лежат в `speedFields`, границы и шаг — в `speedLimits`.
  Максимумы там 3–5× от значений по умолчанию намеренно: на линейном ползунке
  широкий диапазон сжимает всё рабочее в первую десятую хода. Ползунок пишет в
  то же хранилище, что и поле, поэтому `speeds()` видит правку сразу.
  `panInvert` — галочка направления: она переворачивает жест
  `Ctrl+H/J/K/L`, а таблица `panKeys` остаётся в смысле «сторона, куда едет
  изображение» (`panOnce` умножает шаг на −1).
- Служебные серии (топограмма, отчёт о дозе, SR) определяет один предикат —
  `window.__kddvSeriesFilter` в конце `app-config.js`. Его спрашивают три
  места: колонка Studies (`compatibility/compact-studies.js`), пропуск серий в
  `updateViewportDisplaySet` (`viewer_ui.py`) и прокрутка `j`/`k` в
  `onModeEnter`; разметку открывает первая «настоящая» серия — за это
  отвечает критерий `service` в сортировке совпадений (`_matchImages` в
  `apply-local-compatibility.py`). Признаки не дублировать в других файлах:
  иначе панель, навигация и прокрутка разойдутся. `F6` пишет выбор в
  `localStorage` под ключ `kddv.seriesFilter.v1` (отдельно от `kddv.settings.v1`).
- Патчи бандлов идемпотентны: скрипт перегенерирует бандл из `.gz`-оригинала,
  сверяет SHA-256 и на повторном запуске сообщает «already applied». Признак
  успеха — `git status`, в котором меняются только ожидаемые файлы.
- `viewer_ui.py` и `kddv_ui.py` правят оба бандла, поэтому после изменения
  любого из них прогони `python3 apply-local-compatibility.py` и
  `python3 viewer_ui.py`.
- `www/` руками не редактировать: любые правки бандлов живут в
  `compatibility/`, иначе их потеряет следующая перегенерация.
- Режимы `D` (линейка) и `F3` (перекрестье MPR) взаимоисключающие: оба живут
  в одной панели и оба забирают `H/J/K/L`, поэтому вход в один вызывает
  `setCrosshairs(false)` / `setMeasureMode(false)`. Клавиши перекрестья — ветка
  `crosshairKeysActive()` в `onHoldKeyDown` (после `measureMode` и до
  переключения панелей `h`/`l`), шаг — `speeds().crosshairStep`. Клавиатурный
  зум в обоих режимах держит свой якорь (`zoomAnchor`): центр линейки и центр
  перекрестья остаются на своём вокселе. ПКМ в `D` передаёт тот же центр
  линейки штатному `Zoom`; вне `D` мышиный якорь не меняется.

### Какой скрипт за что отвечает

| Файл бандла | Правит | Применить |
| --- | --- | --- |
| `www/app.bundle.*.js` | `apply-local-compatibility.py`, `viewer_ui.py` (`patch_ui_bundle`), `kddv_ui.py` (`patch`), `split_volume_texture.py` | `python3 apply-local-compatibility.py` |
| `www/89.bundle.*.js` | `viewer_ui.py` (`patch_default_bundle`) — шапка, Studies, раскладка | `python3 viewer_ui.py` |
| `www/6749.bundle.*.js` | `apply-kddv-modes.py` — SEG/PMAP/RT/video | `python3 apply-kddv-modes.py` |
| tracking bundle | `compatibility/delete-measurements.js`, `clear-measurements-command.js` | `python3 apply-viewer-fixes.py` |

`www/local-zip.js` и `www/dicom-prefix.js` — не бандлы, а отдельные модули:
их копирует `apply-local-compatibility.py`, а бандл импортирует их динамически.

## Знак и тема

| Файл | Роль |
| --- | --- |
| `www/assets/kddv-mark.svg` | знак на модалке выбора исследования; надпись рядом — текст из `kddv-theme.css` |
| `www/assets/kddv-icon.svg` | иконка вкладки браузера |
| `desktop/build/icon.ico` | ярлык и окно Windows (из него electron-builder берёт иконку `.exe`) |
| `desktop/build/icon.png` | окно под Linux (`icon:` в `desktop/main.js`, файл кладёт `nix/kddv-desktop.nix`) |

Иконки получаются из `kddv-icon.svg` одной командой
([рецепт в README](../../README.md#внешний-вид)). Меняешь `kddv-icon.svg` —
перегенерируй оба файла в
`desktop/build/`, иначе ярлык останется старым.

Знак на модалке подменяет собой svg OHIF селекторами по классам бандла
(`div.bg-muted.border-dashed > div.flex.items-center.justify-center`) — это
единственный хук, который сборка оставляет. Версия OHIF прибита дайджестом
образа в `install-viewer.py`, поэтому цепочка не поедет незаметно; при смене
версии смотри, что знак остался на месте.

Индикатор загрузки — другая подмена, уже через сервис, а не селекторы:
`customizationService.global['ui.loadingIndicatorProgress']` в `app-config.js`
равен строке `'kddv-loading'`. Строка попадает прямо в `React.createElement`,
поэтому в DOM оказывается одноимённый кастомный элемент; `localLoadingMark()`
в конце `app-config.js` кладёт в него разметку клавиатуры, а вид и анимация —
в `kddv-theme.css`. Прогресс — `window.__ohifLocalImport` из
`compatibility/files-to-studies.js` (`done`/`total`, `finishedAt`); пока чисел
нет, идёт волна по клавишам. С началом импорта карточка убирается и остаётся
только знак; отдельной полосы и видимой подписи нет. Класс `h-full w-full`
от сборки до элемента не доходит (React ставит неизвестному тегу `classname`,
а не `class`), поэтому размер и подложку задаёт только `kddv-theme.css`.

## Оболочка (`desktop/`)

`main.js` запускает сервер дочерним процессом и показывает его адрес в окне
без браузерной оболочки. Меню снято целиком (`Menu.setApplicationMenu(null)`),
поэтому акселераторов (`Ctrl+R/W/L/H`, `Ctrl+Shift+I`) в окне нет, а
`will-navigate` запрещает уход с адреса вьюера: перезагрузка документа теряла
бы набор файлов, который живёт в памяти страницы.

```bash
nix run .#kddv-desktop                             # пакет (www/ и сервер внутри)
cargo build --manifest-path server/Cargo.toml       # иначе окну нечего запускать
nix shell nixpkgs#electron -c electron desktop     # из рабочего каталога
```

Контракт: адрес читается из строки `KDDV: http://…` после `bind`,
`KDDV_SERVER_BIN` — готовый бинарь сервера. Меняешь формат строки — меняй
`SERVER_URL_PATTERN` в `main.js`.

Порт — не `0`, а первый свободный из лестницы `3128`–`3131`: `localStorage`,
а в нём настройки `F12`, привязан к origin, и со случайным портом каждый
запуск был новым профилем — настройки выглядели потерянными. Лестница даёт
постоянный origin и второму окну (первому `3128`, второму `3129`). `3000` не
занят намеренно: там живёт `kddv-local`. Задаёшь `KDDV_PORT` сам — лестница
не используется, `KDDV_PORT=0` возвращает выбор ОС.

NixOS: GPU-процесс Electron не входит в песочницу из `/nix/store` (бит setuid
не выставить), поэтому на Linux включён `disable-gpu-sandbox`; WebGL2 и
`EXT_texture_norm16` при этом доступны, Cornerstone пишет «using GPU rendering».

Windows: `.github/workflows/build-windows.yml` собирает `kddv-server.exe`
(cargo, без интерпретатора) и окно (electron-builder). CI прогоняет `cargo test`
под Windows и складывает `.exe` в артефакт `kddv-windows`; запуск готового
`.exe` на настоящей машине ещё не проверялся.

### Журнал падений

`F12` → «Диагностика» → «Записывать диагностический журнал» в окне Electron.
По умолчанию выключено. `diagnostic-logging.json` в `userData` читается до
запуска сервера: настройка не зависит от порта или `localStorage`. Включение
пишет снимок состояния GPU, выключение останавливает запись и heartbeat,
но не удаляет имеющиеся файлы и не меняет локальные минидампы Electron.
`desktop/preload.js` даёт странице только чтение/изменение этой галочки;
его нужно включать и в файлы electron-builder, и в `nix/kddv-desktop.nix`.

При включённой записи `main.js` пишет в `app.getPath('userData')/logs/kddv.log` (Linux:
`~/.config/KDDV/logs/kddv.log`, Windows: `%APPDATA%\KDDV\logs\kddv.log`,
одна ротация при 4 МиБ): версии GPU и статус ускорения, `child-process-gone`
(туда падает GPU-процесс), `render-process-gone`, зависание страницы и её
сообщения с пометкой `[kddv]`. Журнал не отправляется в сеть; сообщения движка
могут содержать пути и идентификаторы. Для проверки используйте синтетику.

Строки с этой пометкой добавляет `app-config.js`: лимиты устройства
(`MAX_TEXTURE_SIZE`, `MAX_3D_TEXTURE_SIZE`, `EXT_texture_norm16`), каждая
потеря/восстановление WebGL-контекста и три отметки на каждое нажатие `F2`:

| Строка | Что значит |
| --- | --- |
| `mpr open imageIds=… pixelSpacing=… position=… textureMiB=… factor=…` | нажатие дошло до смены протокола; чисел хватает, чтобы узнать серию по геометрии |
| `mpr frame 1 after N ms` | композитор отдал первый кадр после `F2` |
| `mpr frames N in 20000 ms` | сколько кадров прошло за окно наблюдения |

Читаются они вместе: нет третьей строки — заблокирован цикл событий страницы
(рендерер застрял в синхронном вызове); есть, но `N = 0` — цикл жив, а кадры
не доходят до экрана (завис GPU-процесс или композитор). Параллельно
`main.js` после `mpr open` пишет `[kddv] heartbeat N ms` каждые 5 с (и глохнет
после `mpr frames`): идут отметки — жив процесс окна и мёртв только рендерер;
кончились вместе со страницей — завис или умер весь процесс.

`split_volume_texture.py` пишет туда же три отметки про аллокацию объёма:

| Строка | Где она |
| --- | --- |
| `volume texture WxHxD MiB=… split=… data=… uploadChunkMiB=…` | **до** аллокации: зависание внутри `texStorage3D` возврата не даёт, поэтому в журнале должна остаться хотя бы попытка |
| `volume storage ok N ms, contextLost=…` | после неё: значит выделение прошло за N мс и контекст жив |
| `volume upload i/n layers=… z=…` | по строке на каждую пачку `texSubImage3D` (по 8 МиБ): последняя написанная — та, на которой драйвер встал |

Объём грузится пачками, а не одним `texSubImage3D`: одна синхронная копия
всего объёма уже не возвращалась на Windows. После аллокации читается
`glGetError` — отказ ANGLE приходит ошибкой, а не исключением. Если в шейдер
уходит NaN, пишется отдельная строка `volume mapper samples NaN …` с `spacing`,
`origin` и `bounds` объёма — из них он и посчитан (`sampleDistance` есть
`(spacing[0]+spacing[1]+spacing[2])/6`).
