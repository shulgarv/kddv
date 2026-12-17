# KDDV: правила работы

Что это за проект и как им пользоваться — [README.md](README.md). Здесь —
как продолжать работу: раскладка файлов, правила правок и команды проверок.

## Работа с инструментами

**На протяжении всей сессии** перед каждым шагом проверь, какие запросы
независимы. Если их два и более и доступен `codemode`, объедини их через
`Promise.allSettled`: при изучении карточки, поиске по коду, после правок
и при финальных проверках (`cargo fmt --check`, `git diff --check`, просмотр
diff). Одну простую операцию вызывай напрямую. Зависимые шаги выполняй
строго по очереди: правка → проверки и ревью diff → коммит → push.

- Ориентир на **весь ответ** `codemode` — не более 2–4 тыс. токенов. Сначала
  найди нужные места, затем читай точные диапазоны через `tools.read`.
  Фильтруй внутри скрипта: выводи пути, номера строк, фрагменты, сводки и
  ошибки. Не печатай целые файлы и логи через `console.log`, `text` или `return`.
  Если вывод обрезан, дочитай нужную часть, не повторяй весь запрос.
- Для повторного анализа сохраняй небольшие сводки или найденные диапазоны
  через `store(key, value)` и используй `load(key)`. После правки обнови
  затронутые данные. Не сохраняй исследования пользователей и секреты.
- Проверяй **каждый** результат. Для текста `tools.read` возвращает строку,
  а не объект с `.data`. У `tools.bash` даже при `fulfilled` проверяй
  `exit_code` и `truncated`. Не считай успешный запуск скрипта подтверждением
  успеха всех команд. При ошибке проверки разберись с ней до коммита.

Пример: начало пакета и состояние ветки (подставь нужный путь и диапазон):

```js
// @options: {"max_output_tokens": 3000}
const path = "native/tasks/N11.md", offset = 1;
const results = await Promise.allSettled([
  tools.read({path, offset, limit: 12}),
  tools.bash({command: "git status -sb", timeout: 15}),
]);
for (const [i, r] of results.entries()) {
  const label = i === 0 ? path : "git status";
  if (r.status === "rejected") { text(`${label}: ${r.reason}`); continue; }
  const v = r.value;
  if (typeof v === "string") {
    text(v.split("\n").map((line, n) => `${label}:${offset + n}: ${line}`).join("\n"));
  } else if (v.exit_code !== 0 || v.truncated) {
    text({label, exit: v.exit_code, truncated: v.truncated, tail: v.output.slice(-1200)});
  } else {
    text(v.output.split("\n").slice(0, 20));
  }
}
```

## Публикация KDDV Native

На ветке `kddv-native` после каждой завершённой задачи или исправления выполни
доступные проверки, проверь diff, закоммить только изменения задачи и сразу
выполни `git push -u origin kddv-native` без дополнительного запроса. Это
тестовая ветка для ноутбука с NixOS. В отчёте укажи хеш и результат push,
отдельно отметь непроверенное. При провале проверок или отказе push сообщи
об этом; не применяй force push. Правило не касается `main`, других веток
и тегов. Если пользователь явно просит не пушить, не публикуй.

## Проверки KDDV Native: Raspberry Pi и ноутбук

На Raspberry Pi **не компилируй Rust**. Пиши код и тесты, проверяй их статически,
выполняй `cargo fmt --manifest-path native/Cargo.toml --check` и `git diff --check`
из корня, просматривай diff. Не запускай здесь `cargo check/test/build/run/clippy`,
`rust-analyzer`, сборку через Nix или скрипты, которые компилируют проект.
Это правило действует и для команд из карточек и старых инструкций ниже.

В KDDV `.pi-lens.json` отключает Rust LSP и Clippy. На Pi для отключения
фоновых тестов нужен `"tests": { "enabled": false }` в `~/.pi-lens/config.json`
или запуск `pi --no-tests`: проектный файл этот переключатель не поддерживает.

После успешных локальных проверок публикуй по правилу выше. Сборку, тесты
и замеры выполняет пользователь на ноутбуке с NixOS после push. В отчёте
отделяй их от выполненных проверок, давай команду запуска и сценарий проверки.
Не отмечай отложенные тесты и замеры как пройденные.

## Пакеты KDDV Native

По явной команде «Имплементируй весь пакет N09» или списку карточек выполняй согласованный набор последовательно, без промежуточного ревью. Состав и порядок пакета задаёт `native/tasks/N09.md` (для других пакетов — аналогичный файл). Проверки, отдельный коммит и немедленный push по правилу выше обязательны **для каждой карточки**. После последней — единый отчёт и остановка до ревью. При блокере, неустранённом провале проверок или отказе push остановись, укажи завершённые и оставшиеся карточки. Не расширяй набор без согласования. Подробности и правило для одиночных задач — в `native/README.md`.

## Раскладка

| Путь | Роль |
|-|-|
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
|-|-|-|
| `www/app.bundle.*.js` | `apply-local-compatibility.py`, `viewer_ui.py` (`patch_ui_bundle`), `kddv_ui.py` (`patch`), `split_volume_texture.py` | `python3 apply-local-compatibility.py` |
| `www/89.bundle.*.js` | `viewer_ui.py` (`patch_default_bundle`) — шапка, Studies, раскладка | `python3 viewer_ui.py` |
| `www/6749.bundle.*.js` | `apply-kddv-modes.py` — SEG/PMAP/RT/video | `python3 apply-kddv-modes.py` |
| tracking bundle | `compatibility/delete-measurements.js`, `clear-measurements-command.js` | `python3 apply-viewer-fixes.py` |

`www/local-zip.js` и `www/dicom-prefix.js` — не бандлы, а отдельные модули:
их копирует `apply-local-compatibility.py`, а бандл импортирует их динамически.

## Знак и тема

| Файл | Роль |
|-|-|
| `www/assets/kddv-mark.svg` | знак на модалке выбора исследования; надпись рядом — текст из `kddv-theme.css` |
| `www/assets/kddv-icon.svg` | иконка вкладки браузера |
| `desktop/build/icon.ico` | ярлык и окно Windows (из него electron-builder берёт иконку `.exe`) |
| `desktop/build/icon.png` | окно под Linux (`icon:` в `desktop/main.js`, файл кладёт `nix/kddv-desktop.nix`) |

Иконки получаются из `kddv-icon.svg` одной командой (рецепт — в README,
раздел «Внешний вид»). Меняешь `kddv-icon.svg` — перегенерируй оба файла в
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

## Сервер (`server/`)

Рабочий сервер обоих пакетов. Эталон — `local_metadata.py`: паритет
сверяет `verification/compare-metadata.py` (JSON на каждом файле против
pydicom), а `test-local-metadata.py` описывает правила чтения тестами.
HTTP-контракт — `contract_checks` в том же скрипте: редиректы,
COOP/COEP/CSP/CORP, MIME, 403/413/422/404, SPA-фолбэк. Правишь формат ответа
или заголовки — прогоняй паритет: другого эталона нет.

```bash
cargo test --manifest-path server/Cargo.toml   # charset, UID, US-or-SS
KDDV_PORT=0 KDDV_SITE=$PWD/www cargo run --manifest-path server/Cargo.toml
nix build .#kddv-server                        # в пакете только бинарь
```

```bash
nix develop -c python3 verification/compare-metadata.py /tmp/kddv-fixtures/mpr
KDDV_SERVER_BIN=$PWD/result/bin/kddv-server nix develop -c \
  python3 verification/compare-metadata.py ~/Downloads/study
```

Скрипт сам поднимает сервер на свободном порту, проверяет контракт (302, COOP/COEP,
CSP, MIME, 403/413/404) и сравнивает JSON на каждом файле. Расхождения с
pydicom (приватные теги, пустые числовые значения, `UN` с неопределённой
длиной) идут отдельной строкой «private tags differ», а не в `differs`.

### Декодирование текста

`(0008,0005)` — ISO 2022: `encoding_rs` декодирует один набор, а DICOM
переключает наборы escape-последовательностями внутри значения. Поэтому
`charset.rs` повторяет `pydicom.charset.decode_bytes`, а не берёт «похожий»
набор: на файлах с `ISO 2022 IR 6` + `IR 87`/`IR 144` разница видна сразу.
Ошибка кодировки — отказ 422, а не замена на `U+FFFD`.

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
|-|-|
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
|-|-|
| `volume texture WxHxD MiB=… split=… data=… uploadChunkMiB=…` | **до** аллокации: зависание внутри `texStorage3D` возврата не даёт, поэтому в журнале должна остаться хотя бы попытка |
| `volume storage ok N ms, contextLost=…` | после неё: значит выделение прошло за N мс и контекст жив |
| `volume upload i/n layers=… z=…` | по строке на каждую пачку `texSubImage3D` (по 8 МиБ): последняя написанная — та, на которой драйвер встал |

Объём грузится пачками, а не одним `texSubImage3D`: одна синхронная копия
всего объёма уже не возвращалась на Windows. После аллокации читается
`glGetError` — отказ ANGLE приходит ошибкой, а не исключением. Если в шейдер
уходит NaN, пишется отдельная строка `volume mapper samples NaN …` с `spacing`,
`origin` и `bounds` объёма — из них он и посчитан (`sampleDistance` есть
`(spacing[0]+spacing[1]+spacing[2])/6`).

### MPR без 3D-текстуры

Одна 3D-текстура на всю серию — единственная точка отказа MPR: на Windows КТ
512x512x341 (171 МиБ одной аллокацией) вешает рендерер, тогда как 61 МиБ
работают. Нативные просмотрщики (RadiAnt, Weasis, OsiriX) в этой ситуации не
падают, потому что строят плоскости на CPU из массива вокселей, а GPU отдают
только экран.

`mpr-reslice.js` — первая часть этого пути: чистая геометрия без DOM и без
сборки (осевые проекции выборкой с шагом, произвольная плоскость трилинейной
интерполяцией, мировые координаты чере́з `direction`/`spacing`). Проверяется
численно на синтетическом объёме, где значение вокселя кодирует свои индексы:
`node verification/test-mpr-reslice.cjs`. В вьюере модуль доступен как
`window.kddvReslice`. Cornerstone хранит оси `direction` тройками (column-major).
Порядок axial CPU-MPR и строк sagittal/coronal задаётся знаком оси объёма по Z
пациента; позиция и ориентация кадров должны совпадать с выборкой вокселей.

У стримингового объёма `voxelManager.getScalarData()` бросает
`No scalar data available`: данные лежат по срезам в кеше изображений.
`getCompleteScalarDataArray()` собирает отдельный плотный массив поверх этих
срезов, а `mpr-reslice.js` кеширует его по объекту объёма. При разных типах
исходных срезов CPU сам заполняет один буфер общего типа: сборка Cornerstone
в тип первого среза может исказить HU. `getRange()` даёт min/max сразу.

`F7` всегда открывает CPU-MPR; `F2` и `Tab` в Common читают настройку `F12`.
GPU остаётся способом по умолчанию. В Electron выбор хранится в `userData/mpr-method.json`
через preload, в браузере — в `kddv.settings.v1`.

`imageLoader` на схеме `kddv-mpr`, метаданные срезов (`imagePlaneModule`,
`imagePixelModule`, `generalSeriesModule`, `voiLutModule`), три набора со
стеком плоскостей и протокол `mprCpu` на stack-вьюпортах. Объём создаётся тем
же стриминговым загрузчиком, но без volume-вьюпорта, поэтому 3D-текстуры не
возникает вовсе (проверено перехватом `texStorage3D`/`texImage3D`: ноль вызовов).

Три вещи, без которых OHIF не показывал наши плоскости, — на будущее, они не
очевидны из кода:

- `SOPClassHandlerId` у набора: по нему выбирается компонент вьюпорта, без него
  «Viewport Not Supported Yet»;
- `stackImageIds` в `cornerstoneCacheService`: OHIF выводит imageIds стека из
  SOP-инстансов и перезаписывает поле набора, если в кеше пусто, — наши наборы
  инстансов не имеют;
- производные наборы регистрируются только в `getDisplaySetCache()`, без
  `addDisplaySets`: явные селекторы протокола и Common находят их по UID, а
  Studies не считает их отдельными сериями. `Tab`, `F2` и `F7` используют
  один набор из трёх плоскостей на исходную серию. Удалять производные UID
  надо из обоих кешей, не через `deleteDisplaySet` (он меняет активный список);
- `width`, `height`, `numberOfComponents` и `imageFrame` у изображения:
  `ensureVoxelManager` в cornerstone сразу после загрузки заводит VoxelManager и
  обращается к `imageFrame.pixelData`.

В одном из замеров сборка плоскости после кеширования массива занимала 1–3 мс
(до кеша было 340 мс: `getCompleteScalarDataArray()` собирал массив заново на
каждую загрузку изображения). Это время реслайса, не задержка от ввода до кадра.

Ещё две вещи, найденные на настоящих исследованиях:

- **Метаданные надо отдавать в нормализованном виде.** `getImagePlaneModule`
  cornerstone принимает модуль, только если в нём есть `columnPixelSpacing`,
  `rowPixelSpacing`, `columnCosines`, `rowCosines` и позиция с ориентацией;
  DICOM-полей `pixelSpacing`/`imageOrientationPatient` ему мало — иначе он
  ставит `usingDefaultValues: true`, шаг 1 мм и стандартные косинусы. Внешне
  это видно как «сплюснутую» сагитталь: 512x343 рисуется квадратным пикселем
  вместо 206x171 мм. Axial при этом выглядит нормально (квадратные пиксели), а
  разница проявляется тем сильнее, чем больше отношение шага среза к шагу
  пикселя.
- **Бюджет кеша производных плоскостей `F7` — 48 МиБ.** Штатная предзагрузка
  OHIF для `kddv-mpr:` отключена в обоих путях монтажа стека (`viewer_ui.py`).
  KDDV греет до трёх плоскостей по направлению прокрутки, по одной за вызов
  `requestIdleCallback`. `removeImageLoadObject` вытесняет старые плоскости из
  кеша Cornerstone; видимые, запрошенные и занятые объёмом кадры защищены.
  Бюджет не включает исходные срезы и плотный массив вокселей и не измеряет
  память процесса или GPU. В журнале `cacheMiB` и `evicted` показывают размер
  этого кеша и накопленное число вытеснений.
- **Не фильтровать общий пул по списку `imageId` при скролле.** Один срез
  может быть запрошен и другой панелью или загрузчиком объёма. Кроме того,
  `filterRequests` в Cornerstone *оставляет* запросы с истинным предикатом.
  `StackViewport` сам проверяет текущий индекс перед показом запоздавшего ответа.
- **Готовность объёма нельзя проверять через массив вокселей.**
  `getCompleteScalarDataArray()` каждый раз собирает весь объём (830x768x768 —
  почти гигабайт), и опрос этим способом каждые 200 мс вешал главный поток на
  секунды: открытие `F7` на такой серии занимало 11.6 с. Считать надо по кешу
  изображений (`cornerstone.cache.isLoaded(imageId)`), а собирать массив один
  раз, после готовности. Стало 7.4 с, из которых 0.35 с — сборка, остальное —
  дочитывание 830 срезов.

В CPU-пути пока нет перекрестья, наклонных плоскостей (нужен `plane()` вместо
`axisAligned` + поворот осей) и slab/MIP (`T`).

Отдельно проверен встроенный путь cornerstone: `setConfiguration({rendering:
{useGenericViewport: true}})` действительно пересоздаёт вьюпорты как
`planarNext` (`PlanarViewportLegacyAdapter`) с рендер-путями `CPU_VOLUME` и
`VTK_VOLUME_SLICE`, то есть без 3D-текстуры на всю серию. Но OHIF 3.13.12 не
передаёт таким вьюпортам данные: после открытия MPR у них `renderPaths: []` и
чёрный экран. Чтобы это включить, надо патчить сервис вьюпортов бандла ради
незаконченного чужого кода — дороже, чем свой реслайс.

## Проверки

Сервер для браузерных проверок должен слушать `127.0.0.1:3000` и отдавать
`www` из рабочего каталога:

```bash
KDDV_SITE=$PWD/www ./result/bin/kddv-local &      # или: nix run .#kddv-local
```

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

Запуск одной строкой:

```bash
OHIF_PLAYWRIGHT_PATH=/tmp/ohif-browser-check/node_modules/playwright \
OHIF_CHROMIUM_PATH=/run/current-system/sw/bin/brave \
node verification/test-kddv-ui.cjs /tmp/kddv-fixtures/two-series
```

`/usr/bin/chromium` в этой системе нет — задавай `OHIF_CHROMIUM_PATH`.
Для настоящего GPU добавь `OHIF_BROWSER_GL=1`, иначе SwiftShader и нет
`EXT_texture_norm16`. Playwright ставь во временную папку и указывай
`OHIF_PLAYWRIGHT_PATH`.

Готовые фикстуры (пересоздаются `verification/make-import-fixtures.py`):

| Каталог | Что внутри | Кто использует |
|-|-|-|
| `/tmp/kddv-fixtures/mpr` | одна серия, 64 среза | `test-mpr-*`, `test-3d-hotkey`, `test-common-tab` |
| `/tmp/kddv-fixtures/mpr-slab` | серия для slab/MIP | `test-mpr-slab` |
| `/tmp/kddv-fixtures/two-series` | две серии по 64 среза | `test-kddv-ui`, `test-compact-studies`, `test-desktop-shell` |
| `/tmp/kddv-fixtures/service-series` | читаемая серия, скаут `LOCALIZER` и отчёт о дозе `DOSE_INFO` | `test-series-filter` |
| `/tmp/kddv-fixtures` (корень) | подкаталог `directory` | `test-default-scroll` (тест сам добавляет `directory`) |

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

### Замер импорта

`node verification/test-import-loading.cjs <каталог mpr>` проверяет рамку
до выбора файлов, только знак и заполнение клавиш во время реального импорта,
затем — отрисовку первого среза. Адрес сервера задаёт `KDDV_TEST_URL`.

```bash
OHIF_PLAYWRIGHT_PATH=/tmp/ohif-browser-check/node_modules/playwright \
OHIF_CHROMIUM_PATH=/run/current-system/sw/bin/brave \
node verification/measure-import.cjs ~/Downloads/dicoms_7248829.zip /tmp/report.json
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
|-|-|-|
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

Устаревшие проверки — не тратить время на их «починку», не связанную с правкой:
`verification/test-common-drop-orientation.cjs` и `test-layout-transition.cjs`
кликают кнопку «Change layout», которой в KDDV нет (тулбар снят).
