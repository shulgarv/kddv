//! Разбор DICOM-файла до уровня «тег, VR и сырые байты значения».
//!
//! Разбор отделён от декодирования текста и сборки JSON: pydicom тоже сначала
//! читает структуру, а значения превращает позже. Так (0008,0005), объявленный
//! в любом месте набора, действует на весь набор, а не на элементы после себя.

use std::io::Read;

use super::dict::{vr_by_tag, Vr};

const UNDEFINED_LENGTH: u32 = 0xFFFF_FFFF;
const PREAMBLE_LENGTH: usize = 128;
const DICM: &[u8; 4] = b"DICM";

// Теги элементов последовательностей и пиксельных данных.
const ITEM: u32 = 0xFFFE_E000;
const ITEM_DELIMITER: u32 = 0xFFFE_E00D;
const SEQUENCE_DELIMITER: u32 = 0xFFFE_E0DD;
const PIXEL_DATA: u32 = 0x7FE0_0010;
const FLOAT_PIXEL_DATA: u32 = 0x7FE0_0008;
const DOUBLE_FLOAT_PIXEL_DATA: u32 = 0x7FE0_0009;
const TRANSFER_SYNTAX_UID: u32 = 0x0002_0010;

#[derive(Debug)]
pub struct Dataset {
    pub elements: Vec<RawElement>,
    /// Набор записан implicit VR: от этого зависит разбор неоднозначных VR.
    pub implicit: bool,
    /// Порядок байтов нужен, чтобы разбирать числовые значения при сборке JSON.
    pub little_endian: bool,
}

#[derive(Debug)]
pub struct RawElement {
    pub tag: u32,
    pub vr: Vr,
    pub value: RawValue,
}

#[derive(Debug)]
pub enum RawValue {
    Bytes(Vec<u8>),
    Items(Vec<Dataset>),
}

#[derive(Debug)]
pub struct ParsedFile {
    pub file_meta: Dataset,
    pub dataset: Dataset,
}

#[derive(Debug)]
pub struct ParseError(pub &'static str);

/// Пиксельные данные не нужны: Cornerstone читает их из исходного файла.
pub fn is_pixel_data(tag: u32) -> bool {
    tag == PIXEL_DATA || tag == FLOAT_PIXEL_DATA || tag == DOUBLE_FLOAT_PIXEL_DATA
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    little_endian: bool,
    explicit: bool,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8], pos: usize, little_endian: bool, explicit: bool) -> Self {
        Reader {
            data,
            pos,
            little_endian,
            explicit,
        }
    }

    fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    fn peek_tag(&self) -> Option<u32> {
        let bytes = self.data.get(self.pos..self.pos + 4)?;
        Some(self.read_tag(bytes))
    }

    fn read_tag(&self, bytes: &[u8]) -> u32 {
        let group = self.read_u16(bytes);
        let element = self.read_u16(&bytes[2..]);
        u32::from(group) << 16 | u32::from(element)
    }

    fn read_u16(&self, bytes: &[u8]) -> u16 {
        let pair = [bytes[0], bytes[1]];
        if self.little_endian {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        }
    }

    fn read_u32(&self, bytes: &[u8]) -> u32 {
        let quad = [bytes[0], bytes[1], bytes[2], bytes[3]];
        if self.little_endian {
            u32::from_le_bytes(quad)
        } else {
            u32::from_be_bytes(quad)
        }
    }

    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let bytes = self.data.get(self.pos..self.pos + length)?;
        self.pos += length;
        Some(bytes)
    }

    fn u16(&mut self) -> Option<u16> {
        let bytes = self.take(2)?;
        Some(self.read_u16(bytes))
    }

    fn u32(&mut self) -> Option<u32> {
        let bytes = self.take(4)?;
        Some(self.read_u32(bytes))
    }
}

pub fn parse_file(payload: &[u8]) -> Result<ParsedFile, ParseError> {
    if payload.len() < PREAMBLE_LENGTH + 4 || &payload[PREAMBLE_LENGTH..PREAMBLE_LENGTH + 4] != DICM
    {
        return Err(ParseError("not a DICOM file"));
    }
    // File meta всегда explicit VR little endian (PS3.10 7.1).
    let mut reader = Reader::new(payload, PREAMBLE_LENGTH + 4, true, true);
    let file_meta = parse_elements(&mut reader, None, Some(0x0002))?;
    let file_meta = Dataset {
        elements: file_meta,
        implicit: false,
        little_endian: true,
    };

    let transfer_syntax = transfer_syntax(&file_meta);
    let (explicit, little_endian) = transfer_syntax_encoding(&transfer_syntax);
    reader.little_endian = little_endian;

    let dataset = if is_deflated(&transfer_syntax) {
        let inflated = inflate(&payload[reader.pos..])?;
        let mut inflated_reader = Reader::new(&inflated, 0, true, true);
        check_vr_encoding(&inflated_reader, explicit)?;
        build_dataset(&mut inflated_reader, explicit)?
    } else {
        check_vr_encoding(&reader, explicit)?;
        build_dataset(&mut reader, explicit)?
    };

    Ok(ParsedFile { file_meta, dataset })
}

fn build_dataset(reader: &mut Reader, explicit: bool) -> Result<Dataset, ParseError> {
    let elements = parse_elements(reader, None, None)?;
    Ok(Dataset {
        elements,
        implicit: !explicit,
        little_endian: reader.little_endian,
    })
}

/// Значение (0002,0010) без хвостовых NUL и пробелов.
fn transfer_syntax(file_meta: &Dataset) -> String {
    let Some(element) = file_meta
        .elements
        .iter()
        .find(|e| e.tag == TRANSFER_SYNTAX_UID)
    else {
        return String::new();
    };
    let RawValue::Bytes(bytes) = &element.value else {
        return String::new();
    };
    let value: String = bytes.iter().map(|&b| b as char).collect();
    value.trim_end_matches(['\u{0}', ' ']).to_string()
}

/// Как pydicom: implicit только у 1.2.840.10008.1.2, big endian только у
/// 1.2.840.10008.1.2.2, deflated — тоже explicit little endian. Всё остальное
/// (включая сжатые transfer syntax) — explicit little endian.
fn transfer_syntax_encoding(uid: &str) -> (bool, bool) {
    match uid {
        "1.2.840.10008.1.2" => (false, true),
        "1.2.840.10008.1.2.2" => (true, false),
        _ => (true, true),
    }
}

fn is_deflated(uid: &str) -> bool {
    uid == "1.2.840.10008.1.2.1.99"
}

/// Deflated Explicit VR Little Endian: поток без заголовка zlib, но некоторые
/// писатели добавляют заголовок — pydicom тоже пробует оба варианта.
fn inflate(data: &[u8]) -> Result<Vec<u8>, ParseError> {
    let mut out = Vec::new();
    if flate2::read::DeflateDecoder::new(data)
        .read_to_end(&mut out)
        .is_ok()
        && !out.is_empty()
    {
        return Ok(out);
    }
    out.clear();
    flate2::read::ZlibDecoder::new(data)
        .read_to_end(&mut out)
        .map_err(|_| ParseError("cannot inflate dataset"))?;
    Ok(out)
}

/// Проверка, что настоящий VR совпадает с объявленным transfer syntax.
/// pydicom в режиме RAISE падает здесь, а не разбирает файл мусором
/// (`_is_implicit_vr`): в explicit VR первые два байта значения — заглавные
/// латинские буквы, в implicit на этом месте длина.
fn check_vr_encoding(reader: &Reader, explicit: bool) -> Result<(), ParseError> {
    let Some(vr_bytes) = reader.data.get(reader.pos + 4..reader.pos + 6) else {
        return Ok(());
    };
    let looks_explicit = vr_bytes[0].is_ascii_uppercase() && vr_bytes[1].is_ascii_uppercase();
    if looks_explicit == explicit {
        Ok(())
    } else {
        Err(ParseError(
            "transfer syntax does not match element encoding",
        ))
    }
}

/// Читать элементы до конца буфера, до `limit` байт или до разделителя.
/// `stop_group` нужен для file meta: она кончается на первом элементе другой
/// группы.
fn parse_elements(
    reader: &mut Reader,
    limit: Option<usize>,
    stop_group: Option<u16>,
) -> Result<Vec<RawElement>, ParseError> {
    let end = limit.unwrap_or(reader.data.len());
    let mut elements = Vec::new();
    while reader.pos < end {
        let Some(tag) = reader.peek_tag() else { break };
        if let Some(group) = stop_group {
            if (tag >> 16) as u16 != group {
                break;
            }
        }
        if tag == ITEM_DELIMITER || tag == SEQUENCE_DELIMITER {
            // Разделитель принадлежит контейнеру: съедаем тег и длину.
            reader.take(8).ok_or(ParseError("truncated delimiter"))?;
            break;
        }
        if tag == ITEM {
            return Err(ParseError("unexpected item tag"));
        }
        elements.push(parse_element(reader)?);
    }
    Ok(elements)
}

fn parse_element(reader: &mut Reader) -> Result<RawElement, ParseError> {
    let tag_bytes = reader.take(4).ok_or(ParseError("truncated element tag"))?;
    let tag = reader.read_tag(tag_bytes);
    let (vr, length) = read_header(reader, tag)?;

    let value = if length == UNDEFINED_LENGTH {
        if is_pixel_data(tag) {
            skip_fragments(reader)?;
            RawValue::Bytes(Vec::new())
        } else {
            RawValue::Items(read_items(reader, None)?)
        }
    } else if is_pixel_data(tag) {
        if length as usize <= reader.remaining() {
            reader.take(length as usize);
        } else {
            // Обрезанные пиксельные данные не мешают метаданным: pydicom тоже
            // читает такие файлы до конца доступных байт.
            reader.pos = reader.data.len();
        }
        RawValue::Bytes(Vec::new())
    } else if vr == Vr::SQ {
        let end = reader.pos + length as usize;
        if end > reader.data.len() {
            return Err(ParseError("truncated sequence"));
        }
        RawValue::Items(read_items(reader, Some(end))?)
    } else {
        let bytes = reader
            .take(length as usize)
            .ok_or(ParseError("truncated element value"))?;
        RawValue::Bytes(bytes.to_vec())
    };

    Ok(RawElement { tag, vr, value })
}

/// VR и длина элемента. В implicit VR длина 4-байтовая, в explicit — 2 или 4
/// байта в зависимости от VR. Если в explicit VR на месте VR мусор, pydicom
/// считает это переключением на implicit, и мы поступаем так же.
fn read_header(reader: &mut Reader, tag: u32) -> Result<(Vr, u32), ParseError> {
    if !reader.explicit {
        let length = reader.u32().ok_or(ParseError("truncated element length"))?;
        return Ok((vr_by_tag(tag), length));
    }
    let vr_bytes = reader
        .take(2)
        .ok_or(ParseError("truncated element header"))?;
    let pair = [vr_bytes[0], vr_bytes[1]];
    match Vr::from_bytes(pair) {
        Some(vr) if vr.has_long_length() => {
            reader.u16().ok_or(ParseError("truncated element header"))?;
            let length = reader.u32().ok_or(ParseError("truncated element length"))?;
            Ok((vr, length))
        }
        Some(vr) => {
            let length = reader.u16().ok_or(ParseError("truncated element length"))?;
            Ok((vr, u32::from(length)))
        }
        None if pair[0].is_ascii_uppercase() && pair[1].is_ascii_uppercase() => {
            // Неизвестный, но всё же VR: pydicom читает его как explicit с
            // двухбайтовой длиной.
            let length = reader.u16().ok_or(ParseError("truncated element length"))?;
            Ok((Vr::UN, u32::from(length)))
        }
        None => {
            // В explicit файле встретился элемент в implicit виде: 2 прочитанных
            // байта — старшая половина 4-байтовой длины.
            let low = reader.u16().ok_or(ParseError("truncated element length"))?;
            let length = if reader.little_endian {
                u32::from(pair[0]) | (u32::from(pair[1]) << 8) | (u32::from(low) << 16)
            } else {
                (u32::from(pair[0]) << 24) | (u32::from(pair[1]) << 16) | u32::from(low)
            };
            Ok((vr_by_tag(tag), length))
        }
    }
}

fn read_items(reader: &mut Reader, limit: Option<usize>) -> Result<Vec<Dataset>, ParseError> {
    let end = limit.unwrap_or(reader.data.len());
    let mut items = Vec::new();
    while reader.pos < end {
        let Some(tag) = reader.peek_tag() else {
            return Err(ParseError("unterminated sequence"));
        };
        if tag == SEQUENCE_DELIMITER {
            reader.take(8).ok_or(ParseError("truncated delimiter"))?;
            break;
        }
        if tag != ITEM {
            return Err(ParseError("expected item tag"));
        }
        reader.take(4).ok_or(ParseError("truncated item tag"))?;
        let length = reader.u32().ok_or(ParseError("truncated item length"))?;
        let item_implicit = item_encoding(reader);
        let elements = if length == UNDEFINED_LENGTH {
            let saved = std::mem::replace(&mut reader.explicit, !item_implicit);
            let elements = parse_elements(reader, None, None);
            reader.explicit = saved;
            elements?
        } else {
            let item_end = reader.pos + length as usize;
            if item_end > reader.data.len() {
                return Err(ParseError("truncated item"));
            }
            let saved = std::mem::replace(&mut reader.explicit, !item_implicit);
            let elements = parse_elements(reader, Some(item_end), None);
            reader.explicit = saved;
            elements?
        };
        items.push(Dataset {
            elements,
            implicit: item_implicit,
            little_endian: reader.little_endian,
        });
    }
    Ok(items)
}

/// Элементы последовательности обычно записаны так же, как набор, но
/// нестандартные файлы пишут их implicit VR. pydicom проверяет первые два
/// байта значения и в этом случае переключается на implicit (`_is_implicit_vr`).
fn item_encoding(reader: &Reader) -> bool {
    if !reader.explicit {
        return true;
    }
    let Some(vr_bytes) = reader.data.get(reader.pos + 4..reader.pos + 6) else {
        return false;
    };
    !(vr_bytes[0].is_ascii_uppercase() && vr_bytes[1].is_ascii_uppercase())
}

/// Инкапсулированные пиксельные данные: череда item'ов с фрагментами, пока не
/// встретится разделитель последовательности. Содержимое не нужно.
fn skip_fragments(reader: &mut Reader) -> Result<(), ParseError> {
    loop {
        let Some(tag) = reader.peek_tag() else {
            return Err(ParseError("unterminated pixel data"));
        };
        if tag == SEQUENCE_DELIMITER {
            reader.take(8).ok_or(ParseError("truncated delimiter"))?;
            return Ok(());
        }
        if tag != ITEM {
            return Err(ParseError("expected pixel data fragment"));
        }
        reader.take(4).ok_or(ParseError("truncated fragment tag"))?;
        let length = reader
            .u32()
            .ok_or(ParseError("truncated fragment length"))?;
        if length == UNDEFINED_LENGTH || length as usize > reader.remaining() {
            return Err(ParseError("truncated pixel data fragment"));
        }
        reader.take(length as usize);
    }
}
