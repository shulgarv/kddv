//! KDDV: локальный сервер вьюера.
//!
//! Перенос `server.py`: отдаёт собранный вьюер из `www` и разбирает метаданные
//! DICOM для файлов, которые не осилил dcmjs. Контракт с окном и бандлом
//! описан в AGENTS.md: `KDDV_PORT`, `KDDV_SITE`, строка `KDDV: http://…`.

mod dicom;
mod http;

use std::env;
use std::path::PathBuf;

const DEFAULT_PORT: u16 = 3000;

/// Каталог со сборкой вьюера. Порядок как в server.py: явная переменная важнее
/// всего, дальше `www` рядом с исполняемым файлом (так раскладывает Nix и
/// упакованное окно), в конце — `www` в рабочем каталоге.
fn site_directory() -> PathBuf {
    for name in ["KDDV_SITE", "OHIF_SITE"] {
        if let Ok(value) = env::var(name) {
            if !value.is_empty() {
                return PathBuf::from(value);
            }
        }
    }
    if let Ok(executable) = env::current_exe() {
        if let Some(directory) = executable.parent() {
            let candidate = directory.join("www");
            if candidate.is_dir() {
                return candidate;
            }
        }
    }
    PathBuf::from("www")
}

fn main() {
    // Как в server.py: мусор в KDDV_PORT — это отказ запускаться, а не тихий
    // откат на 3000, где уже может стоять юнит.
    let port: u16 = match env::var("KDDV_PORT") {
        Ok(value) => value.parse().unwrap_or_else(|_| {
            eprintln!("kddv-server: KDDV_PORT must be a port number, got {value:?}");
            std::process::exit(2);
        }),
        Err(_) => DEFAULT_PORT,
    };
    // KDDV_PORT=0 отдаёт выбор свободного порта операционной системе: так окно
    // может держать рядом второе окно и не спорить с юнитом, занявшим 3000.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .unwrap_or_else(|error| panic!("cannot listen on 127.0.0.1:{port}: {error}"));
        http::serve(listener, site_directory()).await;
    });
}
