# Electron/OHIF: метаданные и HTTP

Команды со сборкой Rust — только вне Raspberry Pi. Для сравнения используйте
[синтетику](verification.md), а не исследования пользователей.

## Сервер (`server/`)

Рабочий сервер обоих пакетов. Эталон — `local_metadata.py`: паритет
сверяет `verification/compare-metadata.py` (JSON на каждом файле против
pydicom), а `test-local-metadata.py` описывает правила чтения тестами.
HTTP-контракт — `contract_checks` в том же скрипте: редиректы,
COOP/COEP/CSP/CORP, MIME, 403/413/422/404, SPA-фолбэк. Правишь формат ответа
или заголовки — прогоняй паритет: другого эталона нет.

```bash
nix develop -c python3 test-local-metadata.py  # эталон pydicom
cargo test --manifest-path server/Cargo.toml   # charset, UID, US-or-SS
KDDV_PORT=0 KDDV_SITE=$PWD/www cargo run --manifest-path server/Cargo.toml
nix build .#kddv-server                        # в пакете только бинарь
```

```bash
nix develop -c python3 verification/compare-metadata.py /tmp/kddv-fixtures/mpr
KDDV_SERVER_BIN=$PWD/result/bin/kddv-server nix develop -c \
  python3 verification/compare-metadata.py /tmp/kddv-fixtures/mpr
```

Скрипт сам поднимает сервер на свободном порту, проверяет контракт (302, COOP/COEP,
CSP, MIME, 403/413/404) и сравнивает JSON на каждом файле. Расхождения с
pydicom (приватные теги, пустые числовые значения, `UN` с неопределённой
длиной) идут отдельной строкой «private tags differ», а не в `differs`.

### Декодирование текста

`(0008,0005)` — ISO 2022: `encoding_rs` декодирует один набор, а DICOM
переключает наборы escape-последовательностями внутри значения. Поэтому
`charset.rs` повторяет `pydicom.charset.decode_bytes`, а не берёт «похожий»
набор: на файлах с `ISO 2022 IR 6` + `IR 87`/`IR 144` разница видна сразу.
Ошибка кодировки — отказ 422, а не замена на `U+FFFD`.
