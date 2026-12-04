# Rust-сервер KDDV: отдаёт собранный вьюер и разбирает метаданные DICOM.
#
# Отдельный output, а не замена kddv-local: питоновский сервер остаётся
# рабочим, окно выбирает сервер через KDDV_SERVER_BIN, поэтому перевод
# установки на Rust не требует правок ни в сервисе, ни в home.nix.
#
# В пакет входит только исполняемый файл: сборка вьюера (www/) по-прежнему
# передаётся снаружи через KDDV_SITE, как и у kddv-local.
{ lib
, rustPlatform
}:

rustPlatform.buildRustPackage {
  pname = "kddv-server";
  version = lib.removeSuffix "\n" (builtins.readFile ./../VERSION);

  # src — только крейт: server/Cargo.toml, Cargo.lock и src/. Каталог target
  # исключён, иначе в сборку попал бы результат локального cargo build.
  src = lib.cleanSourceWith {
    src = ./../server;
    filter = path: _type: builtins.baseNameOf (toString path) != "target";
  };

  # Версии зависимостей зафиксированы в Cargo.lock: importCargoLock тянет
  # ровно их, отдельный cargoHash для этого не нужен.
  cargoLock.lockFile = ./../server/Cargo.lock;

  # Тесты крейта (charset, UID, разбор) не требуют ни fixtures, ни сети.
  doCheck = true;

  meta = {
    description = "KDDV: loopback server for the patched OHIF viewer and DICOM metadata fallback";
    homepage = "https://github.com/shulgarv/kddv";
    mainProgram = "kddv-server";
    license = lib.licenses.mit;
    platforms = lib.platforms.unix;
  };
}
