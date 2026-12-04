# KDDV для рабочего стола: окно Electron поверх локального сервера.
#
# Отдельно от kddv-local.nix, который остаётся браузерной дорогой (systemd-юнит
# и обычная вкладка). Здесь в пакет входит и сборка вьюера (www/, ~48 МБ): без
# неё окно нечего показывать, а держать путь в рабочий каталог разработки пакет
# не может. В /nix/store сборка попадает один раз и переиспользуется.
#
# Как устроено: main.js (desktop/) запускает дочерний процесс — сервер
# из server.py — и открывает его адрес в окне без браузерной оболочки.
# Порты и пути оболочка получает от обёртки ниже.
{ lib
, stdenv
, electron
, python3
, makeWrapper
}:

let
  # pydicom — единственная внешняя зависимость Python (см. requirements-conversion.txt)
  pythonEnv = python3.withPackages (ps: [ ps.pydicom ]);
in
stdenv.mkDerivation {
  pname = "kddv-desktop";
  version = lib.removeSuffix "\n" (builtins.readFile ./../VERSION);

  # src — корень flake. Фильтра нет: нужны и www, и server.py, и desktop/.
  src = lib.cleanSource ./..;

  dontBuild = true;
  doCheck = false; # проверки требуют фикстур и браузера, гоняются в devShell

  nativeBuildInputs = [ makeWrapper ];

  installPhase = ''
    runHook preInstall
    install -d "$out/share/kddv/desktop" "$out/bin"

    # Раскладка повторяет репозиторий: main.js считает корнем каталог выше себя
    # и ищет рядом www/ и server.py.
    install -m 0644 server.py local_metadata.py "$out/share/kddv/"
    install -m 0644 desktop/main.js desktop/package.json "$out/share/kddv/desktop/"
    cp -r www "$out/share/kddv/www"

    # KDDV_SERVER_BIN — готовый исполняемый файл: оболочка запускает его без
    # аргументов. KDDV_SITE — сборка вьюера для server.py.
    makeWrapper ${electron}/bin/electron "$out/bin/kddv-desktop" \
      --add-flags "$out/share/kddv/desktop" \
      --set KDDV_SERVER_BIN "$out/bin/kddv-server" \
      --set KDDV_SITE "$out/share/kddv/www"

    cat > "$out/bin/kddv-server" <<EOF
#!${stdenv.shell}
exec ${pythonEnv.interpreter} "$out/share/kddv/server.py" "\$@"
EOF
    chmod 0755 "$out/bin/kddv-server"

    runHook postInstall
  '';

  meta = {
    description = "KDDV: keyboard-driven DICOM viewer, Electron window over the loopback server";
    homepage = "https://github.com/shulgarv/ohif";
    mainProgram = "kddv-desktop";
    license = lib.licenses.mit;
    platforms = lib.platforms.linux;
  };
}
