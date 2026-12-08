# KDDV для рабочего стола: окно Electron поверх локального сервера.
#
# Отдельно от kddv-local.nix, который остаётся браузерной дорогой (systemd-юнит
# и обычная вкладка). Здесь в пакет входит и сборка вьюера (www/, ~48 МБ): без
# неё окно нечего показывать, а держать путь в рабочий каталог разработки пакет
# не может. В /nix/store сборка попадает один раз и переиспользуется.
#
# Сервер — kddv-server (server/, Rust): отдельного интерпретатора в установке
# нет. main.js (desktop/) запускает его дочерним процессом и открывает адрес,
# который тот напечатал после bind.
{ lib
, stdenv
, electron
, kddv-server
, makeWrapper
}:

stdenv.mkDerivation {
  pname = "kddv-desktop";
  version = lib.removeSuffix "\n" (builtins.readFile ./../VERSION);

  # src — корень flake: нужны и www, и desktop/. Фильтр отбрасывает то, что
  # лежит в рабочем дереве, но в сборку не идёт: вход flake в /etc/nixos — это
  # path:, поэтому Nix видит каталог целиком, а не только версионированные
  # файлы. Без фильтра в /nix/store поехали бы server/target (сотни МБ после
  # cargo build), node_modules после npm install и backups/.
  src = lib.cleanSourceWith {
    src = lib.cleanSource ./..;
    filter = path: _type:
      let name = builtins.baseNameOf (toString path);
      in !(builtins.elem name [ "target" "node_modules" "dist" "server-dist"
                                 "backups" ".venv" "__pycache__" ".image-cache" ])
         && !(lib.hasPrefix "result" name);
  };

  dontBuild = true;
  doCheck = false; # проверки требуют фикстур и браузера, гоняются в devShell

  nativeBuildInputs = [ makeWrapper ];

  installPhase = ''
    runHook preInstall
    install -d "$out/share/kddv/desktop" "$out/bin"

    # Раскладка повторяет репозиторий: main.js считает корнем каталог выше себя
    # и ищет рядом www/ и собранный сервер (в упакованном окне — resources/).
    install -m 0644 desktop/main.js desktop/preload.js desktop/package.json "$out/share/kddv/desktop/"
    # Значок окна: main.js берёт его по пути относительно себя.
    install -d "$out/share/kddv/desktop/build"
    install -m 0644 desktop/build/icon.png "$out/share/kddv/desktop/build/"
    cp -r www "$out/share/kddv/www"

    # KDDV_SERVER_BIN — исполняемый файл сервера, запускается без аргументов.
    # KDDV_SITE — сборка вьюера, которую сервер отдаёт.
    makeWrapper ${electron}/bin/electron "$out/bin/kddv-desktop" \
      --add-flags "$out/share/kddv/desktop" \
      --set KDDV_SERVER_BIN "${kddv-server}/bin/kddv-server" \
      --set KDDV_SITE "$out/share/kddv/www"

    runHook postInstall
  '';

  meta = {
    description = "KDDV: keyboard-driven DICOM viewer, Electron window over the loopback server";
    homepage = "https://github.com/shulgarv/kddv";
    mainProgram = "kddv-desktop";
    license = lib.licenses.mit;
    platforms = lib.platforms.linux;
  };
}
