# KDDV: сборка и графика на NixOS

[Flake](../flake.nix) объявляет пакет и приложение `kddv` для
`x86_64-linux` и `aarch64-linux`. Устанавливать Rust отдельно не нужно.
[Рецепт сборки](../nix/kddv.nix) использует Crane и [Cargo.lock](../Cargo.lock):

- `cleanCargoSource` отделяет исходники от документации и карточек.
  `buildDepsOnly` готовит зависимости на подставных исходниках.
  При обычной правке Rust-кода зависимости можно использовать повторно.
- `buildPackage` получает `cargoArtifacts`, собирает сам крейт и запускает
  штатные тесты без дисплея (`doCheck = true`). При использовании готового
  пакета тесты заново не запускаются. Внешние и `#[ignore]` — отдельно.

winit и wgpu открывают оконные библиотеки и Vulkan loader динамически, поэтому
обёртка только для `bin/kddv` добавляет в `LD_LIBRARY_PATH` пути Wayland,
X11/XCB, `libxkbcommon` и `vulkan-loader` из nixpkgs, сохраняя остальное
окружение. Обёртка не выбирает X11 или Wayland, не задаёт `VK_ICD_FILENAMES`,
конкретный ICD и не включает программный рендеринг: графическая сессия и
драйверы (Mesa/Vulkan ICD) — со стороны хоста.

Необязательный пример подключения пакета к существующему флаку или Home Manager
(системные настройки в репозиторий не добавляются):

```nix
# NixOS configuration.nix, если KDDV подключён как input `kddv`
environment.systemPackages = [
  inputs.kddv.packages.${pkgs.stdenv.hostPlatform.system}.kddv
];
# или Home Manager:
home.packages = [
  inputs.kddv.packages.${pkgs.stdenv.hostPlatform.system}.kddv
];
```

Для существующих ярлыков оставлены атрибуты `kddv-native` и ссылка
`bin/kddv-native` на обёрнутый бинарник. Если ярлык указывает на ветку
`github:shulgarv/kddv/kddv-native`, замените её на `github:shulgarv/kddv`,
чтобы получать обновления из `main`. Пакеты `kddv-desktop`, `kddv-local`
и `kddv-server` доступны только в архиве OHIF. При обновлении внешнего flake
сначала замените ссылки на них или закрепите старый input отдельно.

Если окно не открывается, сначала проверить сессию и Vulkan на хосте:

```sh
echo "$XDG_SESSION_TYPE"
nix shell nixpkgs#vulkan-tools -c vulkaninfo --summary
ls /run/opengl-driver/share/vulkan/icd.d
```

Для NixOS нужны включённые графика и Vulkan-драйвер со стороны хоста
(`hardware.graphics` и Mesa/драйвер GPU); ошибка загрузки `libvulkan.so.1` или
отсутствие ICD — это настройка хоста, а не репозитория.
