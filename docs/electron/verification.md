# Electron/OHIF: проверки

Из корня репозитория, вне Raspberry Pi для команд со сборкой Rust.
Для UI и замеров используйте только синтетику в отдельном временном каталоге.
Ниже принят путь `/tmp/kddv-fixtures`; если он занят, выберите новый путь.

```bash
node verification/test-config-sync.cjs
nix develop -c python3 verification/make-import-fixtures.py /tmp/kddv-fixtures
nix develop -c python3 verification/make-zip-fixtures.py /tmp/kddv-fixtures
```

Контракт и паритет метаданных — [сервер](server.md).

## Сервер для браузера

Сервер для браузерных проверок должен слушать `127.0.0.1:3000` и отдавать
`www` из рабочего каталога:

```bash
KDDV_SITE=$PWD/www ./result/bin/kddv-local &      # или: nix run .#kddv-local
```

## Геометрия и CPU-MPR

Чистая геометрия реслайса (Node, без браузера и без сервера):

```bash
node verification/test-mpr-reslice.cjs
```

Загрузка и отрисовка `F7`: запустить `node verification/test-f7-image-quality.cjs
<каталог mpr-slab из make-import-fixtures.py>` с настройками Playwright ниже.
Тест проверяет отсутствие `IMAGE_LOAD_ERROR` от Cornerstone, размеры и шаг
пикселей трёх плоскостей, рендер новых кадров и возврат при прокрутке колесом.
Готовый `kddv-mpr` кадр помечается `ImageQualityStatus.FULL_RESOLUTION`:
без этого progressive loader сообщает `Couldn't decode` даже при отрисовке.

Выбор способа, геометрия и `J/K`: `node verification/test-mpr-method.cjs
<корень make-import-fixtures.py>` с настройками Playwright ниже. Проверяет
реальные кадры CPU-MPR, HU и координаты пациента при двух знаках оси объёма,
переключение проекций `Tab` без 3D-текстур и лишних записей в Studies, а
в браузере также выбор GPU и неизменность соседней панели. С `KDDV_ELECTRON_PATH`
проверяет `Tab` после перезапуска на другом loopback-порту.

Кеш `F7`: сгенерировать `verification/make-large-volume-fixture.py
<output.zip> ramp 341`, распаковать архив в отдельный каталог и запустить
`node verification/test-cpu-mpr-cache.cjs <каталог>` с настройками Playwright.
Тест проверяет длинный проход колесом, реверс, перетаскивание и бюджет кеша.
Адрес сервера можно переопределить через `KDDV_TEST_URL`.

## Playwright и фикстуры

Запуск одной строкой:

```bash
OHIF_PLAYWRIGHT_PATH=/tmp/ohif-browser-check/node_modules/playwright \
OHIF_CHROMIUM_PATH=/run/current-system/sw/bin/brave \
node verification/test-kddv-ui.cjs /tmp/kddv-fixtures/two-series
```

`/usr/bin/chromium` на стенде замеров не было — задавай `OHIF_CHROMIUM_PATH`.
Для настоящего GPU добавь `OHIF_BROWSER_GL=1`, иначе SwiftShader и нет
`EXT_texture_norm16`. Playwright ставь во временную папку и указывай
`OHIF_PLAYWRIGHT_PATH`.

Готовые фикстуры (пересоздаются `verification/make-import-fixtures.py`):

| Каталог | Что внутри | Кто использует |
| --- | --- | --- |
| `/tmp/kddv-fixtures/mpr` | одна серия, 64 среза | `test-mpr-*`, `test-3d-hotkey`, `test-common-tab` |
| `/tmp/kddv-fixtures/mpr-slab` | серия для slab/MIP | `test-mpr-slab` |
| `/tmp/kddv-fixtures/two-series` | две серии по 64 среза | `test-kddv-ui`, `test-compact-studies`, `test-desktop-shell` |
| `/tmp/kddv-fixtures/service-series` | читаемая серия, скаут `LOCALIZER` и отчёт о дозе `DOSE_INFO` | `test-series-filter` |
| `/tmp/kddv-fixtures` (корень) | подкаталог `directory` | `test-default-scroll` (тест сам добавляет `directory`) |

## Оболочка и журнал

Оболочка проверяется отдельно, без сервера на 3000:

```bash
OHIF_PLAYWRIGHT_PATH=/tmp/ohif-browser-check/node_modules/playwright \
KDDV_ELECTRON_PATH=/nix/store/2sq…/bin/electron \
node verification/test-desktop-shell.cjs /tmp/kddv-fixtures/two-series
```

Настройка журнала: `node verification/test-desktop-logging.cjs` с теми же
переменными и каталогом `mpr-slab`. Тест сравнивает содержимое `kddv.log`
после реального F7, выключения записи и перезапуска изолированного профиля.
Для готового Linux-пакета `KDDV_ELECTRON_PATH` указывает на его исполняемый
файл, а `KDDV_TEST_PACKAGED=1` запускает его без аргумента `desktop/`.

## Управление и настройки

LOD вращения 3D: `node verification/test-3d-drag-quality.cjs /tmp/kddv-fixtures/mpr`.
Падает, если `volumeRotateSampleFactor` в `app-config.js` и `expectedFactor`
в тесте разошлись.

Настройки и всё, что от них зависит:

```bash
OHIF_PLAYWRIGHT_PATH=/tmp/ohif-browser-check/node_modules/playwright \
OHIF_CHROMIUM_PATH=/run/current-system/sw/bin/brave \
node verification/test-settings.cjs /tmp/kddv-fixtures/mpr
```

Проверяет окна W/C из настроек (и что штатные `1`–`4` сняты), захват клавиши
в окне `F12`, сохранение в `localStorage` и чтение его же после перезагрузки,
направление `Ctrl+H`, удержание центра линейки при зуме клавишами и ПКМ в
режиме `D`, обычный якорь ПКМ вне этого режима и
скрытие курсора по бездействию.

Служебные серии и клавиши экрана загрузки:

```bash
OHIF_PLAYWRIGHT_PATH=/tmp/ohif-browser-check/node_modules/playwright \
OHIF_CHROMIUM_PATH=/run/current-system/sw/bin/brave \
node verification/test-series-filter.cjs /tmp/kddv-fixtures/service-series
```

Проверяет `1`/`2` на экране выбора (каждая открывает свой `<input type=file>`),
что скаут и dose report скрыты, `F6` показывает их и снова прячет,
`Shift+.` не уходит на скрытую серию (её же пропускает и `j`/`k`), а `F5`
возвращает на экран выбора. Каждая клавиша получает свою страницу: второй
диалог выбора файла на той же странице Chromium не открывает.

## Замер импорта

`node verification/test-import-loading.cjs <каталог mpr>` проверяет рамку
до выбора файлов, только знак и заполнение клавиш во время реального импорта,
затем — отрисовку первого среза. Адрес сервера задаёт `KDDV_TEST_URL`.

```bash
OHIF_PLAYWRIGHT_PATH=/tmp/ohif-browser-check/node_modules/playwright \
OHIF_CHROMIUM_PATH=/run/current-system/sw/bin/brave \
node verification/measure-import.cjs /tmp/kddv-fixtures/deflate.ZIP /tmp/report.json
```

Печатает `selectToFirstImageMs` (выбор файлов → первый отрисованный срез),
время барьера импорта и разбивку по фазам из `window.__ohifLocalImportTiming`
(`compatibility/files-to-studies.js`), кучу JS и объём прочитанных байт. Там же
`window.__ohifLocalImport` — `done`/`total`/`finishedAt` для индикатора загрузки;
первым он получает разметку (`kddv-theme.css`), поэтому правишь его — сверься
с `localLoadingMark()` в `app-config.js`.
Суммы фаз — по файлам, а не по времени: чтения перекрываются восемью задачами,
а разбор синхронный, то есть `parseMs` — это ещё и время, которое разбор держит
поток рендерера. Для настоящего GPU добавь `OHIF_BROWSER_GL=1`.

Замеры 04.12.2026 (Linux, Brave, SwiftShader), до и после чтения префикса
метаданных (`compatibility/dicom-prefix.js`):

| ZIP | до первой картинки | барьер импорта |
| --- | --- | --- |
| 81 МБ / 377 файлов | 3,08 → 2,59 с | 2,55 → 1,88 с |
| 368 МБ / 1117 файлов | 8,65 → 5,98 с | 8,04 → 5,41 с |

Метаданные занимают 0,5% файла: тег PixelData стоит на ~2430 из 526726 байт.
Поэтому импорт читает только начало записи и убирает второй полный проход
(`loadFile` — 9,4 с суммы — стал нулём), а пиксели Cornerstone читает из той же
записи при показе среза (патч `loadFileRequest` в `apply-local-compatibility.py`).
Остаток барьера — собственно распаковка записей в zip.js: она не зависит от
того, сколько байт нужно (сжатый и несжатый архивы из одних файлов дают
одинаковое время), поэтому следующий шаг — не этот путь, а перенос импорта
за открытие вьюера.

## Устаревшие сценарии

Устаревшие проверки — не тратить время на их «починку», не связанную с правкой:
`verification/test-common-drop-orientation.cjs` и `test-layout-transition.cjs`
кликают кнопку «Change layout», которой в KDDV нет (тулбар снят).
