# KDDV Native: экспериментальный просмотрщик на Rust (синтетический кадр).
#
# Собирается из native/ через rustPlatform.buildRustPackage с Cargo.lock из
# крейта: пользовательский Rust для сборки не нужен. В src попадают только
# Cargo.toml, Cargo.lock и src/, без target/, карточек задач и README.
#
# winit и wgpu загружают оконные библиотеки и Vulkan loader через dlopen,
# поэтому бинарнику нужен LD_LIBRARY_PATH. Обёртка добавляет только этот
# бинарник и только пути из pinned nixpkgs, сохраняя пользовательское
# окружение; графику, драйверы и ICD по-прежнему выбирает хост.
{ lib
, rustPlatform
, makeWrapper
, wayland
, libxkbcommon
, vulkan-loader
, libx11
, libxcb
, libxcursor
, libxi
, libxinerama
, libxt
}:

let
  version = (builtins.fromTOML (builtins.readFile ./../native/Cargo.toml)).package.version;

  # Wayland, X11/XCB, xkbcommon и Vulkan loader — то, что winit/wgpu
  # открывают во время работы. Backend и конкретный ICD не фиксируются.
  runtimeLibs = [
    wayland
    libxkbcommon
    vulkan-loader
    libx11
    libxcb
    libxcursor
    libxi
    libxinerama
    libxt
  ];
in
rustPlatform.buildRustPackage {
  pname = "kddv-native";
  inherit version;

  # Только исходники крейта. target/ — результат локального cargo build,
  # tasks/ — карточки задач, README в сборке не участвует.
  src = lib.cleanSourceWith {
    src = ./../native;
    filter = path: _type:
      let name = builtins.baseNameOf (toString path);
      in !(builtins.elem name [ "target" "tasks" "README.md" ]);
  };

  # Версии зависимостей зафиксированы в Cargo.lock: importCargoLock тянет
  # ровно их, отдельный cargoHash не нужен.
  cargoLock.lockFile = ./../native/Cargo.lock;

  # Тесты крейта (LinearWindow, кадр, выбор пресета) не требуют дисплея.
  doCheck = true;

  nativeBuildInputs = [ makeWrapper ];
  buildInputs = runtimeLibs;

  postFixup = ''
    wrapProgram "$out/bin/kddv-native" \
      --prefix LD_LIBRARY_PATH : "${lib.makeLibraryPath runtimeLibs}"
  '';

  meta = {
    description = "KDDV Native: experimental Rust viewer with a synthetic frame";
    homepage = "https://github.com/shulgarv/kddv";
    mainProgram = "kddv-native";
    license = lib.licenses.mit;
    platforms = lib.platforms.linux;
  };
}
