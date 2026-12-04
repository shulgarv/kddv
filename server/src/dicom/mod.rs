//! Метаданные DICOM для `POST /api/local-dicom-metadata`.
//!
//! Это перенос `local_metadata.py`: тот же контракт (DICOM JSON из `dict` и
//! `meta`, без пиксельных данных), те же отказы на битом тексте и неверных
//! UID. Отличия от pydicom намеренные и перечислены в HANDOFF.md.

pub mod charset;
pub mod dict;
pub mod json;
pub mod parse;

use serde_json::{Map, Value};

use charset::Encodings;

const IMPLEMENTATION_CLASS_UID: u32 = 0x0002_0012;

/// Ошибка чтения метаданных. Текст сообщения никогда не содержит значений из
/// файла: он уходит только в лог сервера, а не в браузер.
#[derive(Debug)]
pub struct Error(String);

impl Error {
    pub fn new(reason: impl Into<String>) -> Self {
        Error(reason.into())
    }

    pub fn reason(&self) -> &str {
        &self.0
    }
}

impl From<charset::CharsetError> for Error {
    fn from(error: charset::CharsetError) -> Self {
        // Вид ошибки важен для отладки, но не её содержимое: текст из файла
        // в лог не попадает.
        // Код набора и байты escape-последовательности — не данные пациента,
        // их можно писать в лог: иначе непонятно, какой файл не прошёл.
        Error(match error {
            charset::CharsetError::UnknownCode(code) => {
                format!("unknown character set {code:?}")
            }
            charset::CharsetError::InvalidText(encoding) => {
                format!("text does not decode as {encoding:?}")
            }
            charset::CharsetError::UnknownEscape(sequence) => {
                format!("unknown ISO 2022 escape {sequence:02X?}")
            }
        })
    }
}

impl From<parse::ParseError> for Error {
    fn from(error: parse::ParseError) -> Self {
        Error(error.0.to_string())
    }
}

/// `{"dict": …, "meta": …}` — формат, который ждёт `getDataset` в бандле.
pub fn read_metadata(payload: &[u8]) -> Result<Value, Error> {
    let parsed = parse::parse_file(payload)?;

    let mut file_meta = parsed.file_meta;
    // Кривой Implementation Class UID встречается у некоторых экспортёров: он
    // описывает записавшее ПО, а не снимок, поэтому pydicom отбрасывает только
    // его, а не весь файл. Остальные невалидные UID по-прежнему отвергаются.
    file_meta.elements.retain(|element| {
        !(element.tag == IMPLEMENTATION_CLASS_UID && !implementation_uid_is_valid(element))
    });

    let mut dataset = parsed.dataset;
    // Cornerstone читает пиксели из исходного файла; в метаданных они лишние.
    dataset
        .elements
        .retain(|element| !parse::is_pixel_data(element.tag));

    let default = Encodings::default();
    let dict = json::dataset(&dataset, &default, &[])?;
    let meta = json::dataset(&file_meta, &default, &[])?;

    let mut out = Map::new();
    out.insert("dict".to_string(), Value::Object(dict));
    out.insert("meta".to_string(), Value::Object(meta));
    Ok(Value::Object(out))
}

fn implementation_uid_is_valid(element: &parse::RawElement) -> bool {
    let parse::RawValue::Bytes(bytes) = &element.value else {
        return true;
    };
    let text: String = bytes.iter().map(|&b| b as char).collect();
    let text = text.trim_end_matches(['\u{0}', ' ']);
    json::is_valid_uid(text.trim())
}
