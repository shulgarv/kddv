//! Сборка DICOM JSON (PS3.18 F) из разобранного набора.
//!
//! Формат повторяет `Dataset.to_json_dict` из pydicom, потому что ответ
//! читает dcmjs (`naturalizeDataset`): теги восемью hex-цифрами, `vr` у каждого
//! элемента, `Value` с числами для числовых VR, `Alphabetic`/`Ideographic`/
//! `Phonetic` для PN, base64 в `InlineBinary` для байтовых VR.
//!
//! Пустое значение — это отсутствие ключа `Value`, а не пустой список:
//! так pydicom отличает элемент без значения от пустой последовательности.

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde_json::{Map, Value};

use super::charset::{self, Encodings};
use super::dict::Vr;
use super::parse::{Dataset, RawElement, RawValue};
use super::Error;

const SPECIFIC_CHARACTER_SET: u32 = 0x0008_0005;
const PIXEL_REPRESENTATION: u32 = 0x0028_0103;
const PIXEL_DATA: u32 = 0x7FE0_0010;
const LUT_DESCRIPTOR: u32 = 0x0028_3002;
const WAVEFORM_BITS_ALLOCATED: u32 = 0x5400_1004;

/// Теги, у которых VR «US or SS» зависит от (0028,0103) Pixel Representation.
/// Список из pydicom.filewriter._AMBIGUOUS_US_SS_TAGS.
fn is_ambiguous_us_ss(tag: u32) -> bool {
    matches!(
        tag,
        0x0018_9810
            | 0x0022_1452
            | 0x0028_0104
            | 0x0028_0105
            | 0x0028_0106
            | 0x0028_0107
            | 0x0028_0108
            | 0x0028_0109
            | 0x0028_0110
            | 0x0028_0111
            | 0x0028_0120
            | 0x0028_0121
            | 0x0028_1101
            | 0x0028_1102
            | 0x0028_1103
            | 0x0028_3002
            | 0x0040_9211
            | 0x0040_9216
            | 0x0060_3004
            | 0x0060_3006
    )
}

pub fn dataset(
    ds: &Dataset,
    parent_encodings: &Encodings,
    ancestors: &[&Dataset],
) -> Result<Map<String, Value>, Error> {
    let encodings = match ds.elements.iter().find(|e| e.tag == SPECIFIC_CHARACTER_SET) {
        Some(element) => encodings_of(element)?,
        None => parent_encodings.clone(),
    };

    // Вложенный набор видит текущий как ближайшего предка: от этого зависят
    // Pixel Representation и проверка на неоднозначный VR.
    let mut chain: Vec<&Dataset> = Vec::with_capacity(ancestors.len() + 1);
    chain.push(ds);
    chain.extend_from_slice(ancestors);

    let mut out = Map::new();
    for element in &ds.elements {
        out.insert(
            format!("{:08X}", element.tag),
            element_json(element, &encodings, &chain)?,
        );
    }
    Ok(out)
}

/// Значения (0008,0005) так, как их видит pydicom: CS декодируется набором по
/// умолчанию, затем `convert_encodings`.
fn encodings_of(element: &RawElement) -> Result<Encodings, Error> {
    let RawValue::Bytes(bytes) = &element.value else {
        return Ok(Encodings::default());
    };
    let text = default_encoding(bytes);
    let text = text.trim_end_matches(['\u{0}', ' ']);
    let values: Vec<String> = text.split('\\').map(str::to_string).collect();
    Ok(Encodings::resolve(&values)?)
}

fn element_json(
    element: &RawElement,
    encodings: &Encodings,
    ancestors: &[&Dataset],
) -> Result<Value, Error> {
    let mut object = Map::new();
    let bytes = match &element.value {
        RawValue::Bytes(bytes) => bytes,
        RawValue::Items(items) => {
            // Элемент с неопределённой длиной, но не SQ: некоторые
            // производители так пишут последовательности. pydicom в этом
            // случае выдаёт ошибку сериализации; отдаём SQ, чтобы вьюер
            // увидел вложенные атрибуты.
            object.insert("vr".to_string(), Value::String("SQ".to_string()));
            let mut value = Vec::with_capacity(items.len());
            for item in items {
                value.push(Value::Object(dataset(item, encodings, ancestors)?));
            }
            object.insert("Value".to_string(), Value::Array(value));
            return Ok(Value::Object(object));
        }
    };

    let vr = resolve_vr(element, ancestors)?;
    object.insert("vr".to_string(), Value::String(vr.name().to_string()));
    if bytes.is_empty() {
        return Ok(Value::Object(object));
    }

    let little_endian = ancestors[0].little_endian;
    let value = if vr.is_bytes() {
        Some(Value::String(BASE64.encode(bytes)))
    } else {
        match vr {
            Vr::PN => person_name_value(bytes, encodings)?,
            Vr::AT => Some(Value::Array(attribute_tag_value(bytes, little_endian))),
            Vr::UI => uid_value(bytes)?,
            Vr::AE => text_values(&default_encoding(bytes), true),
            Vr::AS | Vr::CS | Vr::DA | Vr::DT | Vr::TM => {
                text_values(&default_encoding(bytes), false)
            }
            Vr::UR => {
                let text = default_encoding(bytes);
                non_empty_value(vec![Value::String(text.trim_end().to_string())])
            }
            Vr::SH | Vr::LO | Vr::UC => {
                let text = charset::decode_bytes(bytes, encodings, charset::TEXT_DELIMS)?;
                non_empty_value(
                    text.split('\\')
                        .map(|item| {
                            Value::String(item.trim_end_matches(['\u{0}', ' ']).to_string())
                        })
                        .collect(),
                )
            }
            Vr::ST | Vr::LT | Vr::UT => {
                // Одиночный текст не делится по `\`, но в `Value` всё равно
                // попадает списком из одного элемента, как у pydicom.
                let text = charset::decode_bytes(bytes, encodings, charset::TEXT_DELIMS)?;
                non_empty_value(vec![Value::String(
                    text.trim_end_matches(['\u{0}', ' ']).to_string(),
                )])
            }
            Vr::IS => Some(Value::Array(integer_string_value(bytes)?)),
            Vr::DS => Some(Value::Array(decimal_string_value(bytes)?)),
            Vr::US | Vr::UL | Vr::UV | Vr::SS | Vr::SL | Vr::SV => {
                Some(Value::Array(integer_values(vr, bytes, little_endian)?))
            }
            Vr::FL | Vr::FD => Some(Value::Array(float_values(vr, bytes, little_endian)?)),
            Vr::SQ => None,
            Vr::OB | Vr::OD | Vr::OF | Vr::OL | Vr::OV | Vr::OW | Vr::UN => {
                Some(Value::String(BASE64.encode(bytes)))
            }
            Vr::UsOrSs | Vr::ObOrOw | Vr::UsOrOw => None,
        }
    };

    if let Some(value) = value {
        let key = if vr.is_bytes() {
            "InlineBinary"
        } else {
            "Value"
        };
        object.insert(key.to_string(), value);
    }
    Ok(Value::Object(object))
}

/// Неоднозначные VR, которые есть только в implicit VR файлах: pydicom
/// разрешает их по контексту (Pixel Representation, LUT Descriptor,
/// Waveform Bits Allocated).
fn resolve_vr(element: &RawElement, ancestors: &[&Dataset]) -> Result<Vr, Error> {
    Ok(match element.vr {
        Vr::UsOrSs if is_ambiguous_us_ss(element.tag) => {
            if pixel_representation(ancestors) == 0 {
                Vr::US
            } else {
                Vr::SS
            }
        }
        Vr::UsOrOw => {
            if first_integer(ancestors, LUT_DESCRIPTOR) == Some(1) {
                Vr::US
            } else {
                Vr::OW
            }
        }
        Vr::ObOrOw => {
            let group = element.tag >> 16;
            let is_overlay_data =
                (0x6000..0x601F).contains(&group) && element.tag & 0xFFFF == 0x3000;
            if is_overlay_data {
                Vr::OW
            } else if group == 0x5400 {
                // Из pydicom: в implicit VR всегда OW, в explicit — OW при
                // Bits Allocated > 8, иначе OB.
                let bits = first_integer(ancestors, WAVEFORM_BITS_ALLOCATED).unwrap_or(0);
                if ancestors[0].implicit || bits <= 8 {
                    Vr::OW
                } else {
                    Vr::OB
                }
            } else {
                Vr::ObOrOw
            }
        }
        vr => vr,
    })
}

fn pixel_representation(ancestors: &[&Dataset]) -> i64 {
    if let Some(value) = first_integer(ancestors, PIXEL_REPRESENTATION) {
        return value;
    }
    // pydicom: без Pixel Representation и без Pixel Data неоднозначность не
    // важна, отсчёт идёт от нуля.
    if ancestors[0].elements.iter().any(|e| e.tag == PIXEL_DATA) {
        1
    } else {
        0
    }
}

/// Первое целое значение тега в текущем наборе или у предков.
fn first_integer(ancestors: &[&Dataset], tag: u32) -> Option<i64> {
    for ds in ancestors {
        // pydicom ищет тег по всей цепочке: Pixel Representation обычно лежит
        // в корневом наборе, а неоднозначный VR — внутри элемента последовательности.
        let Some(element) = ds.elements.iter().find(|e| e.tag == tag) else {
            continue;
        };
        let RawValue::Bytes(bytes) = &element.value else {
            continue;
        };
        let vr = match element.vr {
            Vr::US | Vr::SS | Vr::UL | Vr::SL | Vr::UV | Vr::SV => element.vr,
            _ => continue,
        };
        let width = match vr {
            Vr::US | Vr::SS => 2,
            Vr::UL | Vr::SL => 4,
            _ => 8,
        };
        if bytes.len() < width {
            continue;
        }
        let chunk = &bytes[..width];
        return Some(match vr {
            Vr::US => u16::from_bytes(chunk, ds.little_endian) as i64,
            Vr::SS => i16::from_bytes(chunk, ds.little_endian) as i64,
            Vr::UL => u32::from_bytes(chunk, ds.little_endian) as i64,
            Vr::SL => i32::from_bytes(chunk, ds.little_endian) as i64,
            Vr::UV => u64::from_bytes(chunk, ds.little_endian) as i64,
            Vr::SV => i64::from_bytes(chunk, ds.little_endian),
            _ => return None,
        });
    }
    None
}

fn default_encoding(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

/// Строковые VR без символов набора: pydicom снимает хвостовые пробелы и NUL
/// со всего значения и делит по `\`, не трогая отдельные значения (AE — трогает,
/// там пробелы незначимы с обеих сторон).
fn text_values(text: &str, strip_each: bool) -> Option<Value> {
    let text = text.trim_end_matches(['\u{0}', ' ']);
    let items: Vec<Value> = if strip_each {
        text.split('\\')
            .map(|item| Value::String(item.trim().to_string()))
            .collect()
    } else {
        text.split('\\')
            .map(|item| Value::String(item.to_string()))
            .collect()
    };
    non_empty_value(items)
}

/// Элемент без значения — это отсутствие `Value`, а не пустой список.
fn non_empty_value(items: Vec<Value>) -> Option<Value> {
    if items.is_empty() {
        return None;
    }
    if items.len() == 1 {
        if let Value::String(text) = &items[0] {
            if text.is_empty() {
                return None;
            }
        }
    }
    Some(Value::Array(items))
}

fn attribute_tag_value(bytes: &[u8], little_endian: bool) -> Vec<Value> {
    bytes
        .chunks_exact(4)
        .map(|chunk| {
            let (group, element) = if little_endian {
                (
                    u16::from_le_bytes([chunk[0], chunk[1]]),
                    u16::from_le_bytes([chunk[2], chunk[3]]),
                )
            } else {
                (
                    u16::from_be_bytes([chunk[0], chunk[1]]),
                    u16::from_be_bytes([chunk[2], chunk[3]]),
                )
            };
            Value::String(format!("{:04X}{:04X}", group, element))
        })
        .collect()
}

/// UI: хвостовые NUL и пробелы незначимы, каждая часть проверяется на формат
/// (pydicom падает на невалидном UID и при чтении файла).
fn uid_value(bytes: &[u8]) -> Result<Option<Value>, Error> {
    let text = default_encoding(bytes);
    let text = text.trim_end_matches(['\u{0}', ' ']);
    let mut items = Vec::new();
    for part in text.split('\\') {
        let part = part.trim();
        if !is_valid_uid(part) {
            return Err(Error::new("invalid UID"));
        }
        items.push(Value::String(part.to_string()));
    }
    Ok(non_empty_value(items))
}

/// `^(0|[1-9][0-9]*)(\.(0|[1-9][0-9]*))*$` и не длиннее 64 символов
/// (pydicom.valuerep.VR_REGEXES["UI"]).
pub fn is_valid_uid(text: &str) -> bool {
    if text.is_empty() {
        return true;
    }
    if text.len() > 64 {
        return false;
    }
    text.split('.').all(|part| {
        !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_digit())
            && (part == "0" || !part.starts_with('0'))
    })
}

fn integer_string_value(bytes: &[u8]) -> Result<Vec<Value>, Error> {
    let text = default_encoding(bytes);
    let mut items = Vec::new();
    for part in text.trim().split('\\') {
        let part = part.trim();
        if part.is_empty() {
            // Пустое числовое значение pydicom отвергает; для вьюера полезнее
            // пропустить его, чем потерять весь набор.
            continue;
        }
        let number: i64 = part.parse().map_err(|_| Error::new("invalid IS value"))?;
        items.push(Value::Number(number.into()));
    }
    Ok(items)
}

fn decimal_string_value(bytes: &[u8]) -> Result<Vec<Value>, Error> {
    let text = default_encoding(bytes);
    let mut items = Vec::new();
    for part in text.trim().split('\\') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let number: f64 = part.parse().map_err(|_| Error::new("invalid DS value"))?;
        items.push(json_number(number)?);
    }
    Ok(items)
}

fn integer_values(vr: Vr, bytes: &[u8], little_endian: bool) -> Result<Vec<Value>, Error> {
    let width = match vr {
        Vr::US | Vr::SS => 2,
        Vr::UL | Vr::SL => 4,
        Vr::UV | Vr::SV => 8,
        _ => return Err(Error::new("not an integer VR")),
    };
    if bytes.len() % width != 0 {
        return Err(Error::new("integer value of odd length"));
    }
    Ok(bytes
        .chunks_exact(width)
        .map(|chunk| match vr {
            Vr::US => Value::Number((u16::from_bytes(chunk, little_endian) as u64).into()),
            Vr::SS => Value::Number((i16::from_bytes(chunk, little_endian) as i64).into()),
            Vr::UL => Value::Number((u32::from_bytes(chunk, little_endian) as u64).into()),
            Vr::SL => Value::Number((i32::from_bytes(chunk, little_endian) as i64).into()),
            Vr::UV => Value::Number(u64::from_bytes(chunk, little_endian).into()),
            Vr::SV => Value::Number(i64::from_bytes(chunk, little_endian).into()),
            _ => unreachable!(),
        })
        .collect())
}

fn float_values(vr: Vr, bytes: &[u8], little_endian: bool) -> Result<Vec<Value>, Error> {
    let width = if vr == Vr::FL { 4 } else { 8 };
    if bytes.len() % width != 0 {
        return Err(Error::new("float value of odd length"));
    }
    let mut items = Vec::with_capacity(bytes.len() / width);
    for chunk in bytes.chunks_exact(width) {
        let value = if vr == Vr::FL {
            let quad = [chunk[0], chunk[1], chunk[2], chunk[3]];
            let bits = if little_endian {
                u32::from_le_bytes(quad)
            } else {
                u32::from_be_bytes(quad)
            };
            f32::from_bits(bits) as f64
        } else {
            let octet = [
                chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
            ];
            let bits = if little_endian {
                u64::from_le_bytes(octet)
            } else {
                u64::from_be_bytes(octet)
            };
            f64::from_bits(bits)
        };
        items.push(json_number(value)?);
    }
    Ok(items)
}

fn json_number(value: f64) -> Result<Value, Error> {
    // server.py пишет JSON с allow_nan=False: NaN и бесконечность — отказ.
    serde_json::Number::from_f64(value)
        .map(Value::Number)
        .ok_or_else(|| Error::new("non-finite number"))
}

/// PN: компоненты через `=`, значения через `\`, хвостовые пустые компоненты
/// отбрасываются (pydicom.valuerep.PersonName).
fn person_name_value(bytes: &[u8], encodings: &Encodings) -> Result<Option<Value>, Error> {
    let text = charset::decode_bytes(bytes, encodings, charset::TEXT_DELIMS)?;
    let text = text.trim_end_matches(['\u{0}', ' ']);
    let mut items = Vec::new();
    for group in text.split('\\') {
        let mut components: Vec<&str> = group.split('=').collect();
        while components.last() == Some(&"") {
            components.pop();
        }
        if components.is_empty() {
            continue;
        }
        let mut object = Map::new();
        object.insert(
            "Alphabetic".to_string(),
            Value::String(components[0].to_string()),
        );
        if let Some(ideographic) = components.get(1) {
            object.insert(
                "Ideographic".to_string(),
                Value::String(ideographic.to_string()),
            );
        }
        if let Some(phonetic) = components.get(2) {
            object.insert("Phonetic".to_string(), Value::String(phonetic.to_string()));
        }
        items.push(Value::Object(object));
    }
    Ok(non_empty_value(items))
}

trait FromBytes: Sized {
    fn from_bytes(bytes: &[u8], little_endian: bool) -> Self;
}

macro_rules! impl_from_bytes {
    ($type:ty, $width:expr) => {
        impl FromBytes for $type {
            fn from_bytes(bytes: &[u8], little_endian: bool) -> Self {
                let mut array = [0u8; $width];
                array.copy_from_slice(&bytes[..$width]);
                if little_endian {
                    <$type>::from_le_bytes(array)
                } else {
                    <$type>::from_be_bytes(array)
                }
            }
        }
    };
}

impl_from_bytes!(u16, 2);
impl_from_bytes!(i16, 2);
impl_from_bytes!(u32, 4);
impl_from_bytes!(i32, 4);
impl_from_bytes!(u64, 8);
impl_from_bytes!(i64, 8);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dicom::dict::Vr;
    use crate::dicom::parse::{Dataset, RawElement, RawValue};

    fn raw_dataset(elements: Vec<RawElement>, implicit: bool) -> Dataset {
        Dataset {
            elements,
            implicit,
            little_endian: true,
        }
    }

    fn us(tag: u32, value: u16) -> RawElement {
        RawElement {
            tag,
            vr: Vr::US,
            value: RawValue::Bytes(value.to_le_bytes().to_vec()),
        }
    }

    #[test]
    fn uid_format_matches_pydicom() {
        assert!(is_valid_uid("1.2.840.10008.5.1.4.1.1.2"));
        assert!(is_valid_uid("0"));
        // Ведущий ноль в компоненте: pydicom отвергает такой UID.
        assert!(!is_valid_uid("1.2.826.0.1.3680043.00.543.9"));
        assert!(!is_valid_uid("1.2.840."));
        assert!(!is_valid_uid("1.2.abc"));
        assert!(!is_valid_uid(&"1.".repeat(40)));
    }

    #[test]
    fn ambiguous_us_ss_follows_parent_pixel_representation() {
        // (0028,0103) лежит в корневом наборе, (0028,0106) — во вложенном:
        // значение должно читаться как SS, а не как US.
        let negative = (-5i16).to_le_bytes().to_vec();
        let item = raw_dataset(
            vec![RawElement {
                tag: 0x0028_0106,
                vr: Vr::UsOrSs,
                value: RawValue::Bytes(negative),
            }],
            true,
        );
        let root = raw_dataset(vec![us(0x0028_0103, 1)], true);
        let json = dataset(&item, &Encodings::default(), &[&root]).unwrap();
        assert_eq!(json["00280106"]["vr"], "SS");
        assert_eq!(json["00280106"]["Value"][0], -5);
    }
}
