# Пакет приложения: сервер, который отдаёт собранный вьюер KDDV.
#
# В пакет попадает только код: собранный вьюер (www/, ~49 МБ бандлов) лежит
# в git рядом и передаётся серверу во время запуска через переменную KDDV_SITE.
# Поэтому каталог www исключён из src: незачем копировать 49 МБ в /nix/store
# ради одного исполняемого файла.
#
# Сервер — kddv-server (server/, Rust): интерпретатора в установке нет.
{ lib
, stdenv
, kddv-server
}:

stdenv.mkDerivation {
  pname = "kddv";
  version = lib.removeSuffix "\n" (builtins.readFile ./../VERSION);

  # src указывает на корень flake: в сборку попадают только файлы из git.
  # Фильтр отбрасывает каталог www (готовую сборку вьюера).
  src = lib.cleanSourceWith {
    src = lib.cleanSource ./..;
    filter = path: _type: builtins.baseNameOf (toString path) != "www";
  };

  # Компиляции нет: здесь только обёртка и документы. Сервер собран отдельно.
  dontBuild = true;
  doCheck = false; # проверки требуют фикстур и браузера, гоняются в devShell

  installPhase = ''
    runHook preInstall
    install -d "$out/share/kddv" "$out/bin"
    install -m 0644 installed-version.json "$out/share/kddv/"
    install -m 0644 README.md HANDOFF.md LICENSE "$out/share/kddv/"

    sed -e "s|@server@|${kddv-server}/bin/kddv-server|" \
        ${./kddv-local.sh} > "$out/bin/kddv-local"
    chmod 0755 "$out/bin/kddv-local"

    runHook postInstall
  '';

  meta = {
    description = "KDDV: keyboard-driven DICOM viewer, loopback server for the patched OHIF 3.13.12 build";
    homepage = "https://github.com/shulgarv/ohif";
    mainProgram = "kddv-local";
    license = lib.licenses.mit;
    platforms = lib.platforms.linux;
  };
}
