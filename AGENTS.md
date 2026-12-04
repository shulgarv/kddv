# OHIF: продолжение работы

Перед продолжением настройки OHIF прочитай [HANDOFF.md](HANDOFF.md): там статус
подтверждённых пользователем правок и команды проверок. Подробности установки
и прежних адаптаций находятся в [README.md](README.md).

Основная конфигурация — `app-config.js`. После её изменения скопируй его в
`www/app-config.js`: сервер отдаёт именно эту копию, а `.gz`-дубли не нужны
(SimpleHTTPRequestHandler не умеет отдавать gzip по Accept-Encoding). Для браузерных проверок используй
искусственные серии из `verification/make-import-fixtures.py`; сохраняй исходные
исследования пользователя без изменений.

Патчи бандлов идемпотентны: после правки скрипта перегенерируется бандл из
`.gz`-бэкапа и сверяется SHA-256. Какой скрипт за что отвечает:

| Файл бандла | Правит | Применить |
|-|-|-|
| `www/app.bundle.*.js` | `apply-local-compatibility.py`, `viewer_ui.py` (`patch_ui_bundle`), `kddv_ui.py` (`patch`), `split_volume_texture.py` | `python3 apply-local-compatibility.py` |
| `www/89.bundle.*.js` | `viewer_ui.py` (`patch_default_bundle`) — шапка, Studies, раскладка | `python3 viewer_ui.py` |
| `www/6749.bundle.*.js` | `apply-kddv-modes.py` — SEG/PMAP/RT/video | `python3 apply-kddv-modes.py` |

`viewer_ui.py` и `kddv_ui.py` попадают сразу в два бандла, поэтому после их
правки прогони оба скрипта: `python3 apply-local-compatibility.py` и
`python3 viewer_ui.py`. Признак успеха — сообщение «already applied» при
повторном запуске и `git status`, в котором меняются только ожидаемые файлы.

Браузерные проверки: `/usr/bin/chromium` в этой системе нет — задай
`OHIF_CHROMIUM_PATH=/run/current-system/sw/bin/brave`; для настоящего GPU
добавь `OHIF_BROWSER_GL=1` (иначе SwiftShader и нет `EXT_texture_norm16`), а
Playwright установи во временную папку и укажи `OHIF_PLAYWRIGHT_PATH`, например
`/tmp/ohif-browser-check/node_modules/playwright`.

Готовые фикстуры (пересоздаются `verification/make-import-fixtures.py` и
`make-large-volume-fixture.py`):

| Каталог | Что внутри | Кто использует |
|-|-|-|
| `/tmp/kddv-fixtures/mpr` | одна серия, 64 среза | `test-mpr-*`, `test-3d-hotkey`, `test-common-tab` |
| `/tmp/kddv-fixtures/mpr-slab` | серия для slab/MIP | `test-mpr-slab` |
| `/tmp/kddv-fixtures/two-series` | две серии по 64 среза | `test-kddv-ui`, `test-compact-studies` |
| `/tmp/kddv-fixtures` | корень с подкаталогом `directory` | `test-default-scroll` (аргумент — корень, тест сам добавляет `directory`) |

Запуск без devShell, одной строкой:

```bash
cd ~/Work/kddv && \
OHIF_PLAYWRIGHT_PATH=/tmp/ohif-browser-check/node_modules/playwright \
OHIF_CHROMIUM_PATH=/run/current-system/sw/bin/brave \
node verification/test-kddv-ui.cjs /tmp/kddv-fixtures/two-series
```

Сервер для проверок уже поднят как `kddv-local.service` и отдаёт `www` из
рабочего каталога (см. `KDDV_SITE`): правки `www/app-config.js` и бандлов видны
после `Ctrl+Shift+R`, перезапуск службы не нужен.

## Окно Electron (`desktop/`)

`desktop/main.js` — оболочка: запускает `server.py` дочерним процессом и
показывает его адрес в окне без браузерной оболочки. Меню снято целиком
(`Menu.setApplicationMenu(null)`), поэтому браузерных акселераторов
(`Ctrl+R/W/L/H`, `Ctrl+Shift+I`) в окне нет вовсе, а `will-navigate` запрещает
уход с адреса вьюера — перезагрузка документа теряла бы набор файлов,
который живёт в памяти страницы (см. `send_head` в `server.py`).

Запуск и проверка:

```bash
nix run .#kddv-desktop                            # пакет из flake (www/ внутрь включён)
nix shell nixpkgs#electron -c electron desktop    # из рабочего каталога
OHIF_PLAYWRIGHT_PATH=/tmp/ohif-browser-check/node_modules/playwright \
KDDV_ELECTRON_PATH=/nix/store/2sq…/bin/electron \
node verification/test-desktop-shell.cjs /tmp/kddv-fixtures/two-series
```

LOD вращения 3D проверяется отдельно (нужен сервер на 3000, как и для остальных
браузерных проверок): `node verification/test-3d-drag-quality.cjs /tmp/kddv-fixtures/mpr`.
Он падает, если `volumeRotateSampleFactor` в `app-config.js` и `expectedFactor`
в самом тесте разошлись.

Контракт оболочки с сервером: `KDDV_PORT=0` (порт выбирает ОС, чтобы второе окно
не спорило с юнитом за 3000), адрес оболочка читает из строки
`KDDV: http://…`, которую печатает `server.py` после bind. `KDDV_SERVER_BIN` —
исполняемый сервер (Nix-обёртка `kddv-server` или `server-dist/kddv-server.exe`
от PyInstaller), `KDDV_SITE` — каталог сборки вьюера. Правишь формат строки —
правь `SERVER_URL_PATTERN` в `desktop/main.js`.

NixOS: GPU-процесс Electron не входит в песочницу из `/nix/store` (бит setuid не
выставить), поэтому на Linux в `main.js` включён `disable-gpu-sandbox`; WebGL2 и
`EXT_texture_norm16` при этом доступны, Cornerstone пишет «using GPU rendering».

Windows: `.github/workflows/build-windows.yml` собирает `kddv-server.exe`
(PyInstaller, pydicom 3.0.2) и окно (electron-builder, NSIS + portable).
Локально этот путь не проверен — первый прогон на windows-раннере и есть проверка.

Устаревшие проверки — не тратить время на их «починку», не связанную с правкой:
`verification/test-common-drop-orientation.cjs` и
`verification/test-layout-transition.cjs` кликают кнопку «Change layout»,
которой в KDDV нет (тулбар снят).
