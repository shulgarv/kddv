//! Локальный HTTP-сервер: раздача собранного вьюера и приём файлов на разбор.
//!
//! Контракт перенесён из `server.py` один в один, потому что его знает окно
//! (`KDDV: http://…`), бандл (`POST /api/local-dicom-metadata`) и браузер
//! (COOP/COEP, без них нет `SharedArrayBuffer` и wasm-воркеров Cornerstone).

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, Request, StatusCode};
use axum::response::Response;
use axum::Router;
use tokio::sync::Semaphore;
use tokio_util::io::ReaderStream;

use crate::dicom;

/// Как в server.py: тело больше 512 МБ не принимается вовсе.
const MAX_BODY: usize = 512 * 1024 * 1024;
/// Одновременных разборов, как `METADATA_WORKERS = 4` питоновской версии:
/// каждый держит файл в памяти, поэтому число ограничено.
const METADATA_WORKERS: usize = 4;
const SERVER_NAME: &str = "KDDV";

const COOP: &str = "same-origin";
const COEP: &str = "require-corp";
const CSP: &str = "default-src 'self' data: blob:; \
script-src 'self' 'unsafe-inline' 'unsafe-eval' 'wasm-unsafe-eval'; \
style-src 'self' 'unsafe-inline'; connect-src 'self' blob:; \
worker-src 'self' blob:; object-src 'none'; base-uri 'self'; \
frame-ancestors 'none'; form-action 'self'";

pub struct Config {
    pub site: PathBuf,
    pub origin: String,
    workers: Semaphore,
}

pub async fn serve(listener: tokio::net::TcpListener, site: PathBuf) {
    let addr: SocketAddr = listener.local_addr().expect("bound socket has an address");
    let config = Arc::new(Config {
        site,
        origin: format!("http://127.0.0.1:{}", addr.port()),
        workers: Semaphore::new(METADATA_WORKERS),
    });
    let app = Router::new().fallback(handle).with_state(config);
    // Строка печатается после bind и содержит фактический порт: оболочка
    // читает адрес отсюда, поэтому не угадывает его и не проверяет занятость.
    println!("KDDV: http://127.0.0.1:{}/localbasic", addr.port());
    if let Err(error) = axum::serve(listener, app).await {
        eprintln!("kddv-server: {error}");
    }
}

async fn handle(State(config): State<Arc<Config>>, request: Request<Body>) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    let response = match method {
        Method::POST => {
            if path == "/api/local-dicom-metadata" {
                metadata(&config, request).await
            } else {
                // Как server.py: любой другой POST — 404.
                plain(StatusCode::NOT_FOUND)
            }
        }
        Method::GET | Method::HEAD => {
            let head = method == Method::HEAD;
            static_file(&config, &path, request, head).await
        }
        _ => plain(StatusCode::NOT_IMPLEMENTED),
    };
    with_common_headers(response)
}

/// Разбор метаданных для бандла: `getDataset` в `compatibility/dicom-loader.js`
/// обращается сюда, когда dcmjs не справляется с кодировкой DICOM.
async fn metadata(config: &Config, request: Request<Body>) -> Response {
    // Только вьюер, открытый с этого сервера, может вызвать разбор. Порт
    // берётся у самого сервера: его мог выбрать ОС, а не 3000.
    let origin = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok());
    if origin != Some(config.origin.as_str()) {
        return plain(StatusCode::FORBIDDEN);
    }
    let length = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    if length == 0 || length > MAX_BODY {
        return plain(StatusCode::PAYLOAD_TOO_LARGE);
    }

    // Разрешение на разбор берётся до чтения тела, как в server.py: иначе
    // десяток одновременных запросов положит в память десяток файлов.
    let Ok(_permit) = config.workers.acquire().await else {
        return plain(StatusCode::SERVICE_UNAVAILABLE);
    };
    let Ok(body) = axum::body::to_bytes(request.into_body(), length).await else {
        return plain(StatusCode::UNPROCESSABLE_ENTITY);
    };
    if body.len() != length {
        return plain(StatusCode::UNPROCESSABLE_ENTITY);
    }

    // Разбор не отдаёт событийному циклу — уводим его в блокирующий пул.
    let result = tokio::task::spawn_blocking(move || dicom::read_metadata(&body)).await;
    match result {
        Ok(Ok(value)) => match serde_json::to_vec(&value) {
            Ok(body) => json_response(body),
            Err(_) => plain(StatusCode::UNPROCESSABLE_ENTITY),
        },
        Ok(Err(error)) => {
            // Ни текст файла, ни его имя в лог не попадают — только причина.
            eprintln!("kddv-server: metadata rejected: {}", error.reason());
            plain(StatusCode::UNPROCESSABLE_ENTITY)
        }
        Err(_) => plain(StatusCode::UNPROCESSABLE_ENTITY),
    }
}

fn json_response(body: Vec<u8>) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header(header::CONTENT_LENGTH, body.len())
        .body(Body::from(body))
        .expect("valid response")
}

async fn static_file(config: &Config, path: &str, request: Request<Body>, head: bool) -> Response {
    // Навигация внутри клиента после импорта сохраняет файлы в памяти страницы.
    // Перезагрузка или адрес в строке браузера их теряет, поэтому и `/`, и
    // локальный вьюер ведут на `/localbasic` (см. `send_head` в server.py).
    let query = request.uri().query().unwrap_or("");
    let local_viewer = path == "/viewer/dicomlocal" || query_datasources_local(query);
    if path == "/" || local_viewer {
        return Response::builder()
            .status(StatusCode::FOUND)
            .header(header::LOCATION, "/localbasic")
            .header(header::CONTENT_LENGTH, 0)
            .body(Body::empty())
            .expect("valid response");
    }

    let relative = translate_path(path);
    let mut target = config.site.join(&relative);
    if !is_file(&target) {
        // SPA: путь без расширения — это маршрут вьюера, а не файл.
        let last = path.rsplit('/').next().unwrap_or("");
        if !last.contains('.') {
            target = config.site.join("index.html");
        } else {
            return plain(StatusCode::NOT_FOUND);
        }
    }

    let Ok(metadata) = tokio::fs::metadata(&target).await else {
        return plain(StatusCode::NOT_FOUND);
    };
    if !metadata.is_file() {
        return plain(StatusCode::NOT_FOUND);
    }

    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs());
    if let Some(modified) = modified {
        if not_modified_since(&request, modified) {
            return Response::builder()
                .status(StatusCode::NOT_MODIFIED)
                .body(Body::empty())
                .expect("valid response");
        }
    }

    let Ok(file) = tokio::fs::File::open(&target).await else {
        return plain(StatusCode::NOT_FOUND);
    };

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type(&target))
        .header(header::CONTENT_LENGTH, metadata.len());
    if let Some(modified) = modified {
        builder = builder.header(header::LAST_MODIFIED, format_http_date(modified));
    }
    let body = if head {
        Body::empty()
    } else {
        Body::from_stream(ReaderStream::new(file))
    };
    builder.body(body).expect("valid response")
}

/// `datasources=dicomlocal` в адресе вьюера — тот же локальный набор файлов.
fn query_datasources_local(query: &str) -> bool {
    query.split('&').any(|pair| {
        let mut parts = pair.splitn(2, '=');
        let key = parts.next().unwrap_or("");
        let value = parts.next().unwrap_or("");
        key == "datasources" && value.split(',').any(|item| item == "dicomlocal")
    })
}

/// Путь из адреса превращается в путь внутри `www`. Пустые сегменты, `.` и `..`
/// отбрасываются — как в `translate_path` из http.server.
fn translate_path(path: &str) -> PathBuf {
    let decoded = percent_decode(path);
    let mut out = PathBuf::new();
    for part in decoded.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            continue;
        }
        out.push(part);
    }
    out
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = (bytes[index + 1] as char).to_digit(16);
            let low = (bytes[index + 2] as char).to_digit(16);
            if let (Some(high), Some(low)) = (high, low) {
                out.push((high * 16 + low) as u8);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_file(path: &Path) -> bool {
    path.metadata()
        .map(|metadata| metadata.is_file())
        .unwrap_or(false)
}

/// `text/javascript` и `application/wasm` — не догадка mime_guess, а требование
/// Cornerstone: wasm-воркеры не запустятся с другим типом.
fn content_type(path: &Path) -> HeaderValue {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let value = match extension.as_str() {
        "js" | "mjs" => "text/javascript",
        "wasm" => "application/wasm",
        "json" | "map" => "application/json",
        _ => {
            let guessed = mime_guess::from_path(path).first_or_octet_stream();
            return HeaderValue::from_str(guessed.essence_str())
                .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
        }
    };
    HeaderValue::from_static(value)
}

fn plain(status: StatusCode) -> Response {
    let body = status.canonical_reason().unwrap_or("").to_string();
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(header::CONTENT_LENGTH, body.len())
        .body(Body::from(body))
        .expect("valid response")
}

/// Заголовки, которые server.py добавлял к каждому ответу, включая ошибки:
/// COOP/COEP нужны для `SharedArrayBuffer`, CSP — вторая половина той же
/// изоляции.
fn with_common_headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::SERVER, HeaderValue::from_static(SERVER_NAME));
    headers.insert("Cross-Origin-Opener-Policy", HeaderValue::from_static(COOP));
    headers.insert(
        "Cross-Origin-Embedder-Policy",
        HeaderValue::from_static(COEP),
    );
    headers.insert(
        "Cross-Origin-Resource-Policy",
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    response
}

fn not_modified_since(request: &Request<Body>, modified: u64) -> bool {
    let Some(value) = request
        .headers()
        .get(header::IF_MODIFIED_SINCE)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    parse_http_date(value)
        .map(|since| modified <= since)
        .unwrap_or(false)
}

/// RFC 7231 IMF-fixdate без зависимости от внешнего ящика: серверу нужны
/// только форматирование и разбор Last-Modified.
fn format_http_date(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let time = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    let weekday = ((days + 4) % 7 + 7) % 7;
    const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{}, {:02} {} {} {:02}:{:02}:{:02} GMT",
        WEEKDAYS[weekday as usize],
        day,
        MONTHS[(month - 1) as usize],
        year,
        time / 3600,
        (time % 3600) / 60,
        time % 60
    )
}

fn parse_http_date(text: &str) -> Option<u64> {
    // Sun, 06 Nov 1994 08:49:37 GMT
    let text = text.trim();
    let rest = text.strip_suffix(" GMT")?;
    let mut parts = rest.splitn(2, ", ");
    parts.next()?;
    let fields: Vec<&str> = parts.next()?.split(' ').collect();
    if fields.len() != 5 {
        return None;
    }
    let day: i64 = fields[0].parse().ok()?;
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = MONTHS.iter().position(|name| *name == fields[1])? as i64 + 1;
    let year: i64 = fields[2].parse().ok()?;
    let time: Vec<i64> = fields[3]
        .split(':')
        .map(|part| part.parse().ok())
        .collect::<Option<Vec<i64>>>()?;
    if time.len() != 3 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some((days * 86_400 + time[0] * 3600 + time[1] * 60 + time[2]) as u64)
}

/// Дни от 1970-01-01 до даты (алгоритм Говарда Хиннанта).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Обратный к `days_from_civil`.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    (year + i64::from(month <= 2), month, day)
}
