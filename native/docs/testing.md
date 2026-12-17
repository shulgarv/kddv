# Проверки KDDV Native

## Raspberry Pi

Только статическое ревью кода и тестов, форматирование и проверка diff
[по правилам проекта](../../AGENTS.md#проверки-и-публикация).
Все команды ниже — **для пользователя на ноутбуке с NixOS после push**,
из корня локального клона, в одной оболочке. Только синтетика.

## Автоматический проход на ноутбуке

В чистом клоне ветки `kddv-native` после `git pull --ff-only`:

```sh
nix develop -c python3 verification/native-check.py full
```

`quick` — формат и штатные debug-тесты; `full` — формат, генерация синтетики
и все release-тесты, включая внешние и замеры; `bench` — формат и только
большие release-пробы. Временный профиль и синтетика удаляются. Сверьте
итоговый SHA, передайте итоги Cargo и Native. Для замеров сразу выберите
`full --details` или `bench`. При сбое `full` пришлите `failures:` или ошибки компилятора и `Native … FAILED`.
Для экрана замените `full` на `manual`: скрипт запускает
через `nix run` папку mpr-inferior, тот же объём из ZIP и две серии по очереди
с общим временным профилем. Закройте окно для перехода к следующему.
Оцените результат сами по сценарию ниже: закрытие окон не означает приёмку.

## Сборка и штатные тесты

Для обычной проверки — [запуск опубликованной версии](../README.md#nixos).
Чтобы воспроизвести результат точно, замените имя ветки в URL полным хешем.
Для проверки конкретного кода в клоне сверьте `git rev-parse HEAD` и
`git status -sb`. Для явного прогона без дисплея и release-сборки:

```sh
nix develop -c cargo test --locked --manifest-path native/Cargo.toml
nix develop -c cargo build --release --locked --manifest-path native/Cargo.toml
```

Эти команды не проверяют Nix-обёртку. При изменениях сборки:

```sh
nix flake check --no-build --no-write-lock-file
nix eval .#packages.x86_64-linux.kddv-native.drvPath
nix eval .#packages.aarch64-linux.kddv-native.drvPath
nix build .#kddv-native --out-link result-native
./result-native/bin/kddv-native --synthetic --startup-trace
```

Оценка derivation не доказывает сборку на другой архитектуре.
Проверяйте Wayland и X11 отдельно, указывайте фактическую сессию и драйвер.

## Синтетика и внешние тесты

Один временный корень для DICOM, серий и ZIP. Сначала создайте каталоги,
затем архивы, в том числе обе ориентации для сравнения объёмов:

```sh
fixtures=$(mktemp -d)
nix develop -c python3 verification/make-import-fixtures.py "$fixtures"
nix develop -c python3 verification/make-zip-fixtures.py "$fixtures"
nix develop -c python3 -m zipfile -c "$fixtures/superior.zip" "$fixtures/mpr-superior"
nix develop -c python3 -m zipfile -c "$fixtures/inferior.zip" "$fixtures/mpr-inferior"
```

Полный проход, включая `#[ignore]` (нужен запас памяти и для двух больших
синтетических проб). Release нужен для замеров. Последовательный запуск
уменьшает конкуренцию за память и процессор.

```sh
KDDV_N03_FIXTURES="$fixtures" KDDV_N04_FIXTURES="$fixtures" \
  KDDV_N07_FIXTURES="$fixtures" nix develop -c cargo test --release --locked \
  --manifest-path native/Cargo.toml -- --include-ignored --test-threads=1
```

Для запуска **только** внешних тестов замените хвост после `Cargo.toml`
на `external_ -- --ignored`, сохранив все три переменные. Это не замена
полному проходу. N03 сверяет значения с эталоном pydicom, N04 — порядок,
пиксели, геометрию, HU и равенство объёмов папки и ZIP, N07 — архивы, включая
`two-dates`: два исследования с разными датами — папка, ZIP и набор с перекрытием без дублей, с тем же кадром и миниатюрой.
Новые внешние тесты должны использовать тот же корень. Обязательные случаи
и частоту запуска определяет пакет.

## Ручная проверка

Запускайте по очереди, закрывая предыдущее окно. Для проверки сохранения
настроек используйте один временный профиль, а не основной профиль пользователя.

```sh
profile=$(mktemp -d)
XDG_CONFIG_HOME="$profile" nix run .#kddv-native -- "$fixtures/two-series"
XDG_CONFIG_HOME="$profile" nix run .#kddv-native -- "$fixtures/mpr-superior"
XDG_CONFIG_HOME="$profile" nix run .#kddv-native -- "$fixtures/inferior.zip"
```

- 2D: проверьте первый кадр, `J/K`, реверс, колесо, ЛКМ, смену серии,
  зум, `Space`, W/C, сохранение F2 и F12 после перезапуска, поиск F1.
- Измерения: закрепите отрезок и эллипс, измените окно и масштаб, уйдите
  с кадра и вернитесь. Проверьте числа, привязку и удаление.
- MPR: на каждой ориентации сравните папку и одноимённый по направлению ZIP.
  Пройдите `Tab` трижды → `M` → `H/L` → `C` → сдвиг точки → `M` → исходный
  срез и `Im` → `F5`. На `mpr-inferior` для срезов 1 и 64 ожидаются
  `Im 64` и `Im 1`. Проверьте отмену подготовки и смену серии.
- Вращение MPR: в одной и трёх панелях удерживайте `R`+`H`/`L`, `A`,
  реверс и отпускание в разном порядке; проверьте `Shift+R`, `C` при скрытых
  линиях, `D`-шкалу, `Tab`/`M` без сброса угла, двойной наклон из двух
  панелей, подписи угла и `Исх. срез`/`Im`. На косой плоскости закрепите
  отрезок и эллипс: проверьте физические мм/площадь, подпись «интерп. срез»,
  частичное покрытие, разные ключи при том же индексе, возврат/`Shift+R`,
  `Delete` на показанной плоскости и отсутствие чужих подписей.
- Сквозной сценарий: синтетика папка/ZIP → прокрутка 2D (`ЛКМ` и `J/K` одним
  маршрутом) → `Tab` → MPR в одной/трёх панелях на прямом/косом срезе →
  вращение из двух панелей → измерения → `Shift+R` → HU/`Im` → смена серии (2D) → `F5`.
- Бюджет MPR: при отказе проверьте стадию и сообщение «нужно не менее … МиБ,
  бюджет … МиБ»; остаётся 2D. Повторите после `F5` и в другой серии, затем
  верните первую — при том же доступном бюджете результат и `Im` должны
  совпасть.
- Каталог N13: из `$fixtures` без аргумента (`nix run "path:$OLDPWD#kddv-native"`) отметьте
  `two-dates` и `two-dates.zip`, откройте набор, переключите серии обеих дат, отмените список, проверьте `F1`, MPR и `F5` во время загрузки; чужие кадры и измерения не должны появляться.
- Выбирайте сценарии по изменениям. Визуальный просмотр не доказывает
  точность HU. Xvfb с lavapipe не подтверждает поведение дисплея и GPU.

## Замеры

Сравнивайте две указанные ревизии в release на одинаковых входах и оборудовании.
Фиксируйте ОС, CPU/GPU, драйвер, сессию, режим сборки, размеры, прогрев,
число выборок, медиану и p95. Не вводите аппаратный порог в CI.
Отделяйте расчёт буферов от измерения RSS и время подготовки от вывода на экран.

- Старт: используйте уже собранный бинарник из `result-native`, не длительность
  `nix run`. С `--startup-trace` ожидаются `ui_init` и `first_ui_frame` по разу,
  без флага — ни одной метки.
- Прокрутка: `nix run .#kddv-native -- --scroll-trace "$fixtures/two-series"`.
  Сравните удержание с ускорителем A и без, реверс и отпускание. Различайте
  шаги, подготовленные кадры, задержки и заменённые запросы.
- MPR: изолированные пробы без внешних файлов. N11a/N11b/N11e/N11k — 512×512×341;
  N12a — 341/554 по одному объёму: панели, `C`, этапы геометрии/выборки/W-C/текстур,
  оверлей и CPU-отрисовка egui. N12d — те же 341/554: прокрутка 2D/MPR `ЛКМ` и `J/K`,
  одна/три панели, прямой/косой срез, подготовка/отрисовка, события/обновления; GPU, дисплей/ввод не измеряются.

```sh
nix develop -c cargo test --release --locked --manifest-path native/Cargo.toml \
  n11k_large_rotation_hold_timing -- --ignored --nocapture
nix develop -c cargo test --release --locked --manifest-path native/Cargo.toml \
  n11a_large_synthetic_batch_builds_and_timing -- --ignored --nocapture
nix develop -c cargo test --release --locked --manifest-path native/Cargo.toml \
  n11b_large_plane_sampling_timing -- --ignored --nocapture
nix develop -c cargo test --release --locked --manifest-path native/Cargo.toml \
  n11e_large_storage_and_plane_sampling_timing -- --ignored --nocapture
nix develop -c cargo test --release --locked --manifest-path native/Cargo.toml \
  n12 -- --ignored --nocapture --test-threads=1
```

Для каждой серии — 5 прогревочных и 100 зачётных измерений в мкс. Медиана — среднее
двух центральных, p95 — 95-е значение по возрастанию. N11e печатает байты HU; N12a/N12d —
строки `N12A_LARGE`/`N12D_LARGE`, `full --details` выводит строки `N11`/`N12`. Сравнивайте
ревизии с одинаковой методикой; старые пробы с 5 и 16 выборками неравноценны. Время шага
не подменяет интерактивный замер и FPS; искусственный график N11k/N12a не моделирует задержку реального ввода.

Приводите фактические результаты по каждому пути отдельно; если прогон невозможен, укажите причину и сценарий, а не ожидаемые числа.
