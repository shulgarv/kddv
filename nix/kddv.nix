# KDDV: Crane переиспользует сборку зависимостей между правками Rust.
# winit и wgpu загружают оконные библиотеки и Vulkan loader через dlopen,
# поэтому бинарнику нужен LD_LIBRARY_PATH. Обёртка добавляет только этот
# бинарник и только пути из pinned nixpkgs, сохраняя пользовательское
# окружение; графику, драйверы и ICD по-прежнему выбирает хост.
{ lib
, pkgs
, crane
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
  version = (builtins.fromTOML (builtins.readFile ../Cargo.toml)).package.version;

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

  craneLib = crane.mkLib pkgs;

  # Только исходники крейта: cleanCargoSource оставляет Cargo.toml,
  # Cargo.lock, .cargo/ и .rs, отбрасывая target/, tasks/ и README.md.
  src = craneLib.cleanCargoSource ../.;

  # Общие аргументы обоих выводов: одной копией, чтобы deps и крейт
  # собирались одинаковыми флагами и против одинаковых библиотек.
  commonArgs = {
    pname = "kddv";
    inherit version src;
    nativeBuildInputs = [ makeWrapper ];
    buildInputs = runtimeLibs;
  };

  # Зависимости: версии зафиксированы в Cargo.lock, crane сам их вендорит.
  # Тесты здесь только компилируются (cargo test --no-run) — это кладёт в
  # артефакты dev-зависимости, а сами тесты прогоняет второй вывод.
  cargoArtifacts = craneLib.buildDepsOnly commonArgs;
in
craneLib.buildPackage (commonArgs // {
  inherit cargoArtifacts;

  # Тесты крейта (LinearWindow, кадр, выбор пресета) не требуют дисплея.
  doCheck = true;

  postFixup = ''
    wrapProgram "$out/bin/kddv" \
      --prefix LD_LIBRARY_PATH : "${lib.makeLibraryPath runtimeLibs}"
    ln -s kddv "$out/bin/kddv-native"
  '';

  meta = {
    description = "KDDV — CT viewer written in Rust";
    homepage = "https://github.com/shulgarv/kddv";
    mainProgram = "kddv";
    license = lib.licenses.mit;
    platforms = lib.platforms.linux;
  };
})
