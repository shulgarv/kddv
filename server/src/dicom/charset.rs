//! Декодирование текста DICOM: одиночные наборы, UTF-8 и ISO 2022.
//!
//! Поведение повторяет pydicom из `local_metadata.py`: неизвестный код в
//! (0008,0005) и битый текст — ошибка, а не замена символов. Из этого следует
//! и весь state machine ISO 2022: `encoding_rs` декодирует один набор, а DICOM
//! переключает наборы escape-последовательностями внутри значения
//! (`ESC - A` — latin-1 в G1, `ESC - L` — кириллица в G1 и так далее).
//!
//! Модель взята из pydicom.charset:
//! * значение режется на фрагменты по ESC;
//! * фрагмент без ESC декодируется первым набором из (0008,0005);
//! * фрагмент с ESC — набором из escape-последовательности, но только если
//!   этот набор объявлен в (0008,0005) (набор по умолчанию разрешён всегда);
//! * переводы строки, табуляция и form feed внутри фрагмента возвращают
//!   декодирование к первому набору.

use encoding_rs;

const ESC: u8 = 0x1B;

/// Разделители, после которых pydicom возвращает первый набор
/// (pydicom.valuerep.TEXT_VR_DELIMS).
pub const TEXT_DELIMS: &[u8] = &[0x0D, 0x0A, 0x09, 0x0C];

#[derive(Debug)]
pub enum CharsetError {
    /// Код (0008,0005) не удалось сопоставить ни одному набору (LookupError).
    UnknownCode(String),
    /// Байты не декодируются объявленным набором (UnicodeDecodeError).
    InvalidText(Encoding),
    /// Escape-последовательность вне объявленных наборов (ValueError).
    UnknownEscape(Vec<u8>),
}

/// Python-имена pydicom, приведённые к вариантам: там, где pydicom различает
/// `iso8859` и `latin_1` (оба — latin-1), различие сохранено, потому что от
/// него зависит проверка «набор объявлен в (0008,0005)».
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Encoding {
    /// iso8859: набор по умолчанию, ISO IR 6
    Iso8859,
    /// latin_1: ISO IR 100
    Latin1,
    Iso8859_2,
    Iso8859_3,
    Iso8859_4,
    Iso8859_5,
    Iso8859_6,
    Iso8859_7,
    Iso8859_8,
    Iso8859_9,
    Tis620,
    ShiftJis,
    Iso2022Jp,
    Iso2022Jp2,
    EucKr,
    Gb2312,
    Gbk,
    Gb18030,
    Utf8,
}

impl Encoding {
    /// Наборы, которые pydicom отдаёт Python-кодеку целиком вместе с ESC
    /// (кодек сам вырезает escape-последовательности).
    fn handles_escapes(self) -> bool {
        matches!(self, Encoding::Iso2022Jp | Encoding::Iso2022Jp2)
    }

    fn decode(self, bytes: &[u8]) -> Result<String, CharsetError> {
        match self {
            // latin-1 — это посимвольное отображение байта в code point;
            // encoding_rs его не содержит, потому что в WHATWG его нет.
            Encoding::Iso8859 | Encoding::Latin1 => Ok(bytes.iter().map(|&b| b as char).collect()),
            Encoding::Iso8859_9 => Ok(bytes.iter().map(|&b| turkish(b)).collect()),
            Encoding::Tis620 => decode_tis620(bytes),
            Encoding::Iso8859_2 => decode_with(encoding_rs::ISO_8859_2, bytes),
            Encoding::Iso8859_3 => decode_with(encoding_rs::ISO_8859_3, bytes),
            Encoding::Iso8859_4 => decode_with(encoding_rs::ISO_8859_4, bytes),
            Encoding::Iso8859_5 => decode_with(encoding_rs::ISO_8859_5, bytes),
            Encoding::Iso8859_6 => decode_with(encoding_rs::ISO_8859_6, bytes),
            Encoding::Iso8859_7 => decode_with(encoding_rs::ISO_8859_7, bytes),
            Encoding::Iso8859_8 => decode_with(encoding_rs::ISO_8859_8, bytes),
            Encoding::ShiftJis => decode_with(encoding_rs::SHIFT_JIS, bytes),
            Encoding::Iso2022Jp => decode_with(encoding_rs::ISO_2022_JP, bytes),
            // JIS X 0212 (ISO 2022 IR 159) в encoding_rs отсутствует, ближайший
            // декодер — ISO-2022-JP; файл с IR 159 в итоге получит отказ, а не
            // молча испорченный текст.
            Encoding::Iso2022Jp2 => decode_with(encoding_rs::ISO_2022_JP, bytes),
            Encoding::EucKr => decode_with(encoding_rs::EUC_KR, bytes),
            Encoding::Gb2312 | Encoding::Gbk => decode_with(encoding_rs::GBK, bytes),
            Encoding::Gb18030 => decode_with(encoding_rs::GB18030, bytes),
            Encoding::Utf8 => decode_with(encoding_rs::UTF_8, bytes),
        }
    }
}

fn decode_with(enc: &'static encoding_rs::Encoding, bytes: &[u8]) -> Result<String, CharsetError> {
    let (text, had_errors) = enc.decode_without_bom_handling(bytes);
    if had_errors {
        // encoding_rs подменяет символы на U+FFFD; pydicom при RAISE падает.
        Err(CharsetError::InvalidText(Encoding::Utf8))
    } else {
        Ok(text.into_owned())
    }
}

/// ISO-8859-9 отличается от latin-1 шестью позициями.
fn turkish(b: u8) -> char {
    match b {
        0xD0 => 'Ğ',
        0xDD => 'İ',
        0xDE => 'Ş',
        0xF0 => 'ğ',
        0xFD => 'ı',
        0xFE => 'ş',
        _ => b as char,
    }
}

/// TIS-620 (ISO 2022 IR 166): 0x00–0x9F — те же code points, 0xA1–0xFB — тайские
/// буквы, 0xA0 и 0xFC–0xFF не определены. В encoding_rs есть только
/// WINDOWS-874, который на 0x80–0x9F подставляет типографские символы, поэтому
/// берём из него лишь тайский диапазон.
fn decode_tis620(bytes: &[u8]) -> Result<String, CharsetError> {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        match b {
            0x00..=0x9F => out.push(b as char),
            0xA1..=0xFB => {
                let single = [b];
                let (text, had_errors) =
                    encoding_rs::WINDOWS_874.decode_without_bom_handling(&single);
                if had_errors {
                    return Err(CharsetError::InvalidText(Encoding::Tis620));
                }
                out.push_str(&text);
            }
            _ => return Err(CharsetError::InvalidText(Encoding::Tis620)),
        }
    }
    Ok(out)
}

/// Наборы, объявленные в (0008,0005) для одного набора данных.
#[derive(Clone, Debug)]
pub struct Encodings(Vec<Encoding>);

impl Default for Encodings {
    fn default() -> Self {
        Encodings(vec![Encoding::Iso8859])
    }
}

impl Encodings {
    /// Соответствие коду (0008,0005) — как в pydicom.charset.python_encoding.
    pub fn from_dicom_code(code: &str) -> Option<Encoding> {
        Some(match code {
            "" | "ISO_IR 6" | "ISO 2022 IR 6" => Encoding::Iso8859,
            "ISO_IR 13" | "ISO 2022 IR 13" => Encoding::ShiftJis,
            "ISO 2022 IR 87" => Encoding::Iso2022Jp,
            "ISO_IR 100" | "ISO 2022 IR 100" => Encoding::Latin1,
            "ISO_IR 101" | "ISO 2022 IR 101" => Encoding::Iso8859_2,
            "ISO_IR 109" | "ISO 2022 IR 109" => Encoding::Iso8859_3,
            "ISO_IR 110" | "ISO 2022 IR 110" => Encoding::Iso8859_4,
            "ISO_IR 126" | "ISO 2022 IR 126" => Encoding::Iso8859_7,
            "ISO_IR 127" | "ISO 2022 IR 127" => Encoding::Iso8859_6,
            "ISO_IR 138" | "ISO 2022 IR 138" => Encoding::Iso8859_8,
            "ISO_IR 144" | "ISO 2022 IR 144" => Encoding::Iso8859_5,
            "ISO_IR 148" | "ISO 2022 IR 148" => Encoding::Iso8859_9,
            "ISO_IR 166" | "ISO 2022 IR 166" => Encoding::Tis620,
            "ISO 2022 IR 149" => Encoding::EucKr,
            "ISO 2022 IR 159" => Encoding::Iso2022Jp2,
            "ISO 2022 IR 58" | "ISO 2022 58" => Encoding::Gb2312,
            "ISO_IR 192" => Encoding::Utf8,
            "ISO 2022 GBK" | "GBK" => Encoding::Gbk,
            "GB18030" => Encoding::Gb18030,
            _ => return None,
        })
    }

    /// Имя Python-кодека: pydicom принимает его, если код (0008,0005) не
    /// совпал с таблицей DICOM.
    fn from_python_name(name: &str) -> Option<Encoding> {
        let lower = name.to_ascii_lowercase();
        Some(match lower.as_str() {
            "iso8859" | "iso8859_1" => Encoding::Iso8859,
            "latin_1" | "latin1" | "iso8859-1" | "iso-8859-1" | "l1" => Encoding::Latin1,
            "iso8859_2" | "iso8859-2" | "iso-8859-2" => Encoding::Iso8859_2,
            "iso8859_3" | "iso8859-3" | "iso-8859-3" => Encoding::Iso8859_3,
            "iso8859_4" | "iso8859-4" | "iso-8859-4" => Encoding::Iso8859_4,
            "iso8859_5" | "iso8859-5" | "iso-8859-5" => Encoding::Iso8859_5,
            "iso8859_6" | "iso8859-6" | "iso-8859-6" => Encoding::Iso8859_6,
            "iso8859_7" | "iso8859-7" | "iso-8859-7" => Encoding::Iso8859_7,
            "iso8859_8" | "iso8859-8" | "iso-8859-8" => Encoding::Iso8859_8,
            "iso8859_9" | "iso8859-9" | "iso-8859-9" => Encoding::Iso8859_9,
            "tis-620" | "tis_620" | "iso8859_11" | "iso-8859-11" => Encoding::Tis620,
            "shift_jis" | "shift-jis" | "sjis" => Encoding::ShiftJis,
            "iso2022_jp" | "iso-2022-jp" => Encoding::Iso2022Jp,
            "iso2022_jp_2" | "iso-2022-jp-2" => Encoding::Iso2022Jp2,
            "euc_kr" | "euc-kr" => Encoding::EucKr,
            "gb2312" | "euc_cn" | "euc-cn" => Encoding::Gb2312,
            "gbk" => Encoding::Gbk,
            "gb18030" => Encoding::Gb18030,
            "utf8" | "utf_8" | "utf-8" => Encoding::Utf8,
            _ => return None,
        })
    }

    /// Разобрать значения (0008,0005) так же, как pydicom.convert_encodings:
    /// пустое значение — ISO IR 6, а stand-alone наборы (UTF-8, GBK, GB18030)
    /// несовместимы с code extensions и отбрасываются.
    pub fn resolve(values: &[String]) -> Result<Encodings, CharsetError> {
        let mut codes: Vec<String> = values.to_vec();
        if codes.is_empty() {
            codes.push(String::new());
        }
        if codes[0].is_empty() {
            codes[0] = "ISO_IR 6".to_string();
        }
        let mut resolved = Vec::with_capacity(codes.len());
        for code in &codes {
            resolved.push(resolve_code(code)?);
        }
        let standalone = [Encoding::Utf8, Encoding::Gbk, Encoding::Gb18030];
        if resolved.len() > 1 {
            if standalone.contains(&resolved[0]) {
                resolved.truncate(1);
            } else {
                resolved.retain(|enc| !standalone.contains(enc));
            }
        }
        Ok(Encodings(resolved))
    }

    pub fn first(&self) -> Encoding {
        self.0[0]
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.0.len()
    }
}

fn resolve_code(code: &str) -> Result<Encoding, CharsetError> {
    if let Some(encoding) = Encodings::from_dicom_code(code) {
        return Ok(encoding);
    }
    // pydicom правит частые опечатки производителей до того, как упасть:
    // "ISO IR 100" -> "ISO_IR 100", "ISO.2022.IR.144" -> "ISO 2022 IR 144".
    if let Some(patched) = patch_code(code) {
        if let Some(encoding) = Encodings::from_dicom_code(&patched) {
            return Ok(encoding);
        }
    }
    Encodings::from_python_name(code).ok_or_else(|| CharsetError::UnknownCode(code.to_string()))
}

fn patch_code(code: &str) -> Option<String> {
    if !code.is_ascii() {
        return None;
    }
    let bytes = code.as_bytes();
    // ^ISO[^_]IR
    if bytes.len() >= 6 && &bytes[0..3] == b"ISO" && bytes[3] != b'_' && &bytes[4..6] == b"IR" {
        return Some(format!("ISO_IR{}", &code[6..]));
    }
    // ^(?=ISO.2022.IR.)(?!ISO 2022 IR )
    if bytes.len() > 12
        && &bytes[0..3] == b"ISO"
        && &bytes[4..8] == b"2022"
        && &bytes[9..11] == b"IR"
        && !code.starts_with("ISO 2022 IR ")
    {
        return Some(format!("ISO 2022 IR {}", &code[12..]));
    }
    None
}

/// Декодировать значение элемента. Разбиение по `\` делает вызывающий:
/// pydicom сначала декодирует, потом делит на значения.
pub fn decode_bytes(
    value: &[u8],
    encodings: &Encodings,
    delims: &[u8],
) -> Result<String, CharsetError> {
    let first = encodings.first();
    if !value.contains(&ESC) {
        return first.decode(value);
    }
    let mut out = String::new();
    for fragment in fragments(value) {
        out.push_str(&decode_fragment(fragment, encodings, delims)?);
    }
    Ok(out)
}

/// Фрагменты ровно как в pydicom: первый — до первого ESC, каждый следующий
/// начинается с ESC.
fn fragments(value: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start = 0usize;
    if value.first() != Some(&ESC) {
        let next = value.iter().position(|&b| b == ESC).unwrap_or(value.len());
        start = next;
        if next > 0 {
            out.push(&value[..next]);
        }
    }
    while start < value.len() {
        let end = value[start + 1..]
            .iter()
            .position(|&b| b == ESC)
            .map(|offset| start + 1 + offset)
            .unwrap_or(value.len());
        out.push(&value[start..end]);
        start = end;
    }
    out
}

fn decode_fragment(
    fragment: &[u8],
    encodings: &Encodings,
    delims: &[u8],
) -> Result<String, CharsetError> {
    if fragment.first() != Some(&ESC) {
        return encodings.first().decode(fragment);
    }
    // Все четырёхбайтовые escape-коды начинаются с ESC $ ( или ESC $ )
    let sequence_len = if fragment.starts_with(b"\x1b$(") || fragment.starts_with(b"\x1b$)") {
        4
    } else {
        3
    };
    let sequence = fragment.get(..sequence_len).unwrap_or(fragment);
    let declared = encodings
        .0
        .iter()
        .copied()
        .find(|encoding| escape_sequence(sequence) == Some(*encoding));
    match declared {
        // Набор по умолчанию разрешён всегда, даже если его нет в списке.
        Some(encoding) if encodings.0.contains(&encoding) || encoding == Encoding::Iso8859 => {
            let body = &fragment[sequence_len..];
            if encoding.handles_escapes() {
                return encoding.decode(fragment);
            }
            if let Some(index) = body.iter().position(|b| delims.contains(b)) {
                let head = encoding.decode(&body[..index])?;
                let tail = encodings.first().decode(&body[index..])?;
                return Ok(head + &tail);
            }
            encoding.decode(body)
        }
        _ => Err(CharsetError::UnknownEscape(sequence.to_vec())),
    }
}

/// Escape-код DICOM (PS3.3 C.12.3/C.12.4) и соответствующий набор.
fn escape_sequence(sequence: &[u8]) -> Option<Encoding> {
    Some(match sequence {
        b"\x1b(B" => Encoding::Iso8859,
        b"\x1b-A" => Encoding::Latin1,
        b"\x1b)I" | b"\x1b(J" => Encoding::ShiftJis,
        b"\x1b$B" => Encoding::Iso2022Jp,
        b"\x1b-B" => Encoding::Iso8859_2,
        b"\x1b-C" => Encoding::Iso8859_3,
        b"\x1b-D" => Encoding::Iso8859_4,
        b"\x1b-F" => Encoding::Iso8859_7,
        b"\x1b-G" => Encoding::Iso8859_6,
        b"\x1b-H" => Encoding::Iso8859_8,
        b"\x1b-L" => Encoding::Iso8859_5,
        b"\x1b-M" => Encoding::Iso8859_9,
        b"\x1b-T" => Encoding::Tis620,
        b"\x1b$)C" => Encoding::EucKr,
        b"\x1b$(D" => Encoding::Iso2022Jp2,
        b"\x1b$)A" => Encoding::Gb2312,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn multi() -> Encodings {
        Encodings::resolve(&["ISO 2022 IR 100".to_string(), "ISO 2022 IR 144".to_string()]).unwrap()
    }

    #[test]
    fn latin1_without_escapes() {
        let encodings = Encodings::resolve(&["ISO_IR 100".to_string()]).unwrap();
        assert_eq!(
            decode_bytes(b"TEST^LATIN", &encodings, TEXT_DELIMS).unwrap(),
            "TEST^LATIN"
        );
    }

    #[test]
    fn cyrillic_after_escape() {
        // ESC - L (кириллица в G1) и байты ISO-8859-5 из файла 6873553:
        // "Тестовая серия".
        let mut value = vec![0x1B, 0x2D, 0x4C];
        value.extend_from_slice(&[
            0xC2, 0xD5, 0xE1, 0xE2, 0xDE, 0xD2, 0xD0, 0xEF, 0x20, 0xE1, 0xD5, 0xE0, 0xD8, 0xEF,
        ]);
        assert_eq!(
            decode_bytes(&value, &multi(), TEXT_DELIMS).unwrap(),
            "Тестовая серия"
        );
    }

    #[test]
    fn ascii_before_escape_stays_latin1() {
        let value = b"TEST^\x1b-L\xBF\xC0\xB8\xBC\xB5\xC0";
        assert_eq!(
            decode_bytes(value, &multi(), TEXT_DELIMS).unwrap(),
            "TEST^ПРИМЕР"
        );
    }

    #[test]
    fn unknown_code_is_rejected() {
        assert!(matches!(
            Encodings::resolve(&["NO_SUCH_CS".to_string()]),
            Err(CharsetError::UnknownCode(_))
        ));
    }

    #[test]
    fn invalid_utf8_is_rejected() {
        let encodings = Encodings::resolve(&["ISO_IR 192".to_string()]).unwrap();
        assert!(matches!(
            decode_bytes(b"TEST^\xD0\x9F\xFF", &encodings, TEXT_DELIMS),
            Err(CharsetError::InvalidText(_))
        ));
    }

    #[test]
    fn escape_of_undeclared_set_is_rejected() {
        let encodings = Encodings::resolve(&["ISO 2022 IR 100".to_string()]).unwrap();
        assert!(matches!(
            decode_bytes(b"\x1b-L\xCF\xD1", &encodings, TEXT_DELIMS),
            Err(CharsetError::UnknownEscape(_))
        ));
    }

    #[test]
    fn stand_alone_encoding_ignores_extensions() {
        let encodings =
            Encodings::resolve(&["ISO_IR 192".to_string(), "ISO 2022 IR 144".to_string()]).unwrap();
        assert_eq!(encodings.len(), 1);
    }
}
