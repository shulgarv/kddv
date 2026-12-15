# KDDV Native

Экспериментальный просмотрщик на Rust. Основная платформа — NixOS. Сейчас это окно с синтетическим кадром, не программа для диагностики. Ближайшая цель — чтение КТ. [Сборка и замеры Windows](tasks/N02-Windows.md) отложены и не блокируют разработку.

Ветка `kddv-native`, отдельный Cargo-пакет в `native/`. Рабочий KDDV на Electron остаётся эталоном поведения. Не меняем `server/`, `desktop/`, `www/`, патчи и Windows-сборку Electron ради прототипа. Никаких данных пациентов в тестах, логах и репозитории. Используем только синтетику из `verification/` или генерируем в памяти.

```sh
cd native
cargo fmt --check
cargo test --locked
cargo build --release --locked
```

## NixOS

На ноутбуке без локального клона запускай последнюю опубликованную версию ветки. `--refresh` обновляет кеш ссылки на ветку:

```sh
nix run --refresh github:shulgarv/kddv/kddv-native#kddv-native
```

Если уже есть локальный клон, в нём выполни `git switch kddv-native` (перед первым переключением — `git fetch origin`), затем для каждого обновления `git pull --ff-only && nix run .#kddv-native`.

Из корня репозитория:

```sh
nix flake check --no-build --no-write-lock-file
nix eval .#packages.x86_64-linux.kddv-native.drvPath
nix eval .#packages.aarch64-linux.kddv-native.drvPath
nix build .#kddv-native --out-link result-native
./result-native/bin/kddv-native
nix run .#kddv-native
nix run .#kddv-native -- --startup-trace
```

`packages.<system>.kddv-native` и `apps.<system>.kddv-native` объявлены для
`x86_64-linux` и `aarch64-linux`. Сборка идёт через
`rustPlatform.buildRustPackage` по `native/Cargo.lock`, тесты запускаются без
дисплея (`doCheck = true`), установленный пользователем Rust не нужен. В `src`
попадают только `Cargo.toml`, `Cargo.lock` и `src/` крейта. Pinned nixpkgs из
`flake.lock` даёт `rustc 1.95.0`; максимальный MSRV всего `native/Cargo.lock` —
1.95 (`eframe`/`egui` 0.38.0), то есть lock с этим nixpkgs совместим.

winit и wgpu открывают оконные библиотеки и Vulkan loader динамически, поэтому
обёртка только для `bin/kddv-native` добавляет в `LD_LIBRARY_PATH` пути Wayland,
X11/XCB, `libxkbcommon` и `vulkan-loader` из nixpkgs, сохраняя остальное
окружение. Обёртка не выбирает X11 или Wayland, не задаёт `VK_ICD_FILENAMES`,
конкретный ICD и не включает программный рендеринг: графическая сессия и
драйверы (Mesa/Vulkan ICD) — со стороны хоста.

Необязательный пример подключения пакета к существующему флаку или Home Manager
(системные настройки в репозиторий не добавляются):

```nix
# NixOS configuration.nix, если KDDV подключён как input `kddv`
environment.systemPackages = [
  inputs.kddv.packages.${pkgs.stdenv.hostPlatform.system}.kddv-native
];
# или Home Manager:
home.packages = [
  inputs.kddv.packages.${pkgs.stdenv.hostPlatform.system}.kddv-native
];
```

Если окно не открывается, сначала проверить сессию и Vulkan на хосте:

```sh
echo "$XDG_SESSION_TYPE"
nix shell nixpkgs#vulkan-tools -c vulkaninfo --summary
ls /run/opengl-driver/share/vulkan/icd.d
```

Для NixOS нужны включённые графика и Vulkan-драйвер со стороны хоста
(`hardware.graphics` и Mesa/драйвер GPU); ошибка загрузки `libvulkan.so.1` или
отсутствие ICD — это настройка хоста, а не репозитория.

Проверено реально: сборка и unit-тесты `cargo fmt --check`, `cargo test
--locked`, `cargo build --release --locked` и запуск под Xvfb с программным
Vulkan (`lavapipe`) на Debian 13 aarch64 с rustc 1.100.1, включая
`--startup-trace` (обе метки). Сборка и проверка Nix-пакета на NixOS
(`nix build`, `nix eval`, запуск в настоящей X11/Wayland-сессии) на машине
разработки не выполнялась: там нет `nix` — это нужно проверить на хосте
командами выше.

## Итерации

| ID | Результат и критерий приёмки |
|---|---|
| N00 ✓ | `LinearWindow` переводит значения после rescale в серый MONOCHROME2. Тесты: диапазон, округление, порог, невалидные параметры. |
| [N01](tasks/N01.md) | Окно и трассировка проверены на Linux/Xvfb. [N01-R1](tasks/N01-R1.md) ✓: пресеты по физическим клавишам. |
| [N02](tasks/N02.md) | NixOS: отдельный пакет и приложение во flake, запуск вне devShell, проверка графики и управления. |
| N03 | Один файл по пути из CLI. Через dicom-rs прочитать однокадровую CT Explicit VR Little Endian, MONOCHROME2, 16 бит, signed/unsigned. Учесть BitsStored, HighBit, slope/intercept ровно один раз. Сравнить значения и отображение с независимым эталоном pydicom. Прочие форматы и повреждённые данные — явная ошибка без паники. |
| N04 | Папка: группировка по Study/Series UID, проверка совместимости геометрии, порядок по проекции ImagePositionPatient на нормаль из ImageOrientationPatient. Тесты `mpr-superior`, `mpr-inferior`, `two-series` с перемешанными именами. J/K меняют срез, а не только счётчик. |
| N05 | Первый срез до завершения индексации. Фоновый ввод, отмена при смене папки, стабильный текущий SOP UID, ограниченный кеш. Тест с намеренно задержанным последним файлом; сравнить время до кадра, до готовности серии и пик RAM с N04. |
| N06 | Паритет базового управления с `app-config.js`: зум, панорамирование, W/C, смена серии. Проверить соотношение сторон при неквадратном пикселе. |
| N07 | ZIP без полной распаковки на диск, ограничение ресурсов; те же тесты порядка и значений, что для папки. |

После N05 решаем по замерам, продолжать ли с выбранным графическим бэкендом. MPR, линейка, сжатые синтаксисы и 3D — отдельные этапы после проверки 2D. Не переносим OHIF целиком и не оптимизируем размер бинарника в ущерб времени запуска без измерений.

## Как работаем

Одна задача → один небольшой diff → проверка → ревью → уточнение следующей задачи. Исполнитель читает `AGENTS.md`, этот файл и только активную карточку. Не начинает следующий этап без ревью. `Cargo.lock` отслеживается. В ответе нужны список изменений, команды и результаты, что не проверено, известные проблемы. После каждой завершённой задачи публикуй коммит в `origin/kddv-native` по правилу из `AGENTS.md`, не дожидаясь ревью или отдельной просьбы. В отчёте укажи хеш и результат push.

## N01: сборка, запуск и ручная проверка

### Требования и версии

- Rust stable: `rustc 1.100.1`, `cargo 1.100.1` (проверено); `eframe`
  `0.38.0` требует Rust не ниже 1.95. `Cargo.lock` отслеживается, команды
  ниже используют `--locked`.
- `eframe 0.38.0` с `egui` через реэкспорт, только один графический бэкенд
  `wgpu`: `default-features = false`, включены `wgpu`, `default_fonts`, `x11`,
  `wayland`. Собственного GPU-пайплайна нет.
- Linux (проверено на aarch64, Debian 13): оконная система X11 или Wayland и
  Vulkan-драйвер (Mesa). Дополнительные системные dev-пакеты в проверенном
  окружении не ставились; в headless-режиме достаточно Xvfb и программного
  Vulkan (`lavapipe`):
  `VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json`.
- Windows x64: поддержка оставлена в зависимостях; предполагается стандартный
  Rust toolchain (MSVC) и Windows SDK, но сборка и запуск на Windows не
  проверялись. Не считать Windows проверенной по Linux-прогону.

### Команды

Из каталога `native/`:

```sh
cargo fmt --check
cargo test --locked
cargo build --release --locked
cargo run --release --locked
cargo run --release --locked -- --startup-trace
```

Готовый бинарник: `target/release/kddv-native`.

Опция `--startup-trace` пишет в stderr ровно две строки:

```text
event=ui_init elapsed_us=N
event=first_ui_frame elapsed_us=N
```

Обе метки считаются от одного `Instant` в начале `main()`. Вторая метка —
момент добавления первого изображения в UI, а не вывода кадра на монитор и не
полное время от клика. Без опции строк `event=` нет. Пути и метаданные в лог
не пишутся.

### Управление

- `1` — окно `400/40`.
- `2` — окно `2000/300`.
- `Esc` — закрыть окно.

Пресеты выбираются по физической позиции клавиши (`physical_key` события
`Event::Key`), логический символ используется только как запасной вариант,
когда физической клавиши в событии нет. Модификаторы берутся из самого
события: нажатие с `Shift`/`Ctrl`/`Alt` не меняет окно, даже если модификатор
отпущен в том же кадре. Если за кадр пришло несколько подходящих нажатий,
побеждает последнее. `egui` объединяет верхний ряд цифр и цифровой блок в одну
клавишу (`Digit1`/`Numpad1` → `Num1`), поэтому `1` и `2` срабатывают с обеих
групп, а различить их нельзя.

Кадр 512x512 синтетический: значение в столбце `x` равно `4*x - 1024` HU,
преобразование — через `kddv_native::LinearWindow`, без повторной
нормализации. Кадр и текстура пересоздаются только при смене окна яркости,
не при изменении размера окна.

### Ручная проверка

1. Запустить `cargo run --release --locked -- --startup-trace`. Убедиться, что
   в stderr есть по одной строке `event=ui_init` и `event=first_ui_frame`, и
   что без `--startup-trace` таких строк нет.
2. Проверить заголовок `KDDV Native`, тёмный фон, одну надпись `SYNTHETIC` и
   W/C `400/40`, квадратное изображение с сохранением пропорций. Изменить
   размер окна (узкое, широкое, высокое): квадрат остаётся квадратом, метки
   не дублируются.
3. Нажать `2`: W/C становится `2000/300`, столбец 266 темнеет; нажать `1`:
   возвращаются `400/40` и прежний градиент.
4. Оставить окно в покое, не двигая мышь: процесс не должен постоянно
   рисовать (CPU в простое около нуля, без непрерывного repaint).
5. Нажать `Esc`: окно и процесс завершаются.
6. Проверить, что с зажатым модификатором (`Shift`/`Ctrl`/`Alt`) клавиши `1`
   и `2` не меняют окно.

Результат Linux-проверки: сборка, unit-тесты и запуск под Xvfb с программным
Vulkan (`lavapipe`) на Linux aarch64. Физический дисплей/GPU, Wayland и
Windows x64 не проверялись.
