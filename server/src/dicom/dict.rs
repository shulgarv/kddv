//! VR элемента: имя для JSON и поиск по словарю для implicit VR.
//!
//! Имена совпадают с тем, что печатает pydicom (`"US or SS"` и т. п.):
//! ответ читает dcmjs, а он ждёт DICOM JSON в том же виде, что и раньше.

use dicom_core::dictionary::{DataDictionary, DataDictionaryEntry, VirtualVr};
use dicom_core::header::Tag as DictTag;
use dicom_core::VR as CoreVr;
use dicom_dictionary_std::StandardDataDictionary;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Vr {
    AE,
    AS,
    AT,
    CS,
    DA,
    DS,
    DT,
    FD,
    FL,
    IS,
    LO,
    LT,
    OB,
    OD,
    OF,
    OL,
    OV,
    OW,
    PN,
    SH,
    SL,
    SQ,
    SS,
    ST,
    SV,
    TM,
    UC,
    UI,
    UL,
    UN,
    UR,
    US,
    UT,
    UV,
    /// (0028,0106) и родня: US либо SS в зависимости от Pixel Representation
    UsOrSs,
    /// (7FE0,0010), (60xx,3000) и родня
    ObOrOw,
    /// (0028,3006) LUT Data
    UsOrOw,
}

impl Vr {
    pub fn name(self) -> &'static str {
        match self {
            Vr::AE => "AE",
            Vr::AS => "AS",
            Vr::AT => "AT",
            Vr::CS => "CS",
            Vr::DA => "DA",
            Vr::DS => "DS",
            Vr::DT => "DT",
            Vr::FD => "FD",
            Vr::FL => "FL",
            Vr::IS => "IS",
            Vr::LO => "LO",
            Vr::LT => "LT",
            Vr::OB => "OB",
            Vr::OD => "OD",
            Vr::OF => "OF",
            Vr::OL => "OL",
            Vr::OV => "OV",
            Vr::OW => "OW",
            Vr::PN => "PN",
            Vr::SH => "SH",
            Vr::SL => "SL",
            Vr::SQ => "SQ",
            Vr::SS => "SS",
            Vr::ST => "ST",
            Vr::SV => "SV",
            Vr::TM => "TM",
            Vr::UC => "UC",
            Vr::UI => "UI",
            Vr::UL => "UL",
            Vr::UN => "UN",
            Vr::UR => "UR",
            Vr::US => "US",
            Vr::UT => "UT",
            Vr::UV => "UV",
            Vr::UsOrSs => "US or SS",
            Vr::ObOrOw => "OB or OW",
            Vr::UsOrOw => "US or OW",
        }
    }

    /// VR, который DICOM хранит в 12-байтовом заголовке (2 резервных байта
    /// и 4 байта длины). Остальные — 8-байтовый заголовок с 2-байтовой длиной.
    pub fn has_long_length(self) -> bool {
        matches!(
            self,
            Vr::OB
                | Vr::OD
                | Vr::OF
                | Vr::OL
                | Vr::OV
                | Vr::OW
                | Vr::SQ
                | Vr::SV
                | Vr::UC
                | Vr::UN
                | Vr::UR
                | Vr::UT
                | Vr::UV
        )
    }

    /// Байтовые VR: значение уходит в JSON как base64, без разбора.
    pub fn is_bytes(self) -> bool {
        matches!(
            self,
            Vr::OB | Vr::OD | Vr::OF | Vr::OL | Vr::OV | Vr::OW | Vr::UN
        ) || matches!(self, Vr::ObOrOw | Vr::UsOrOw)
    }

    pub fn from_core(vr: CoreVr) -> Vr {
        match vr {
            CoreVr::AE => Vr::AE,
            CoreVr::AS => Vr::AS,
            CoreVr::AT => Vr::AT,
            CoreVr::CS => Vr::CS,
            CoreVr::DA => Vr::DA,
            CoreVr::DS => Vr::DS,
            CoreVr::DT => Vr::DT,
            CoreVr::FD => Vr::FD,
            CoreVr::FL => Vr::FL,
            CoreVr::IS => Vr::IS,
            CoreVr::LO => Vr::LO,
            CoreVr::LT => Vr::LT,
            CoreVr::OB => Vr::OB,
            CoreVr::OD => Vr::OD,
            CoreVr::OF => Vr::OF,
            CoreVr::OL => Vr::OL,
            CoreVr::OV => Vr::OV,
            CoreVr::OW => Vr::OW,
            CoreVr::PN => Vr::PN,
            CoreVr::SH => Vr::SH,
            CoreVr::SL => Vr::SL,
            CoreVr::SQ => Vr::SQ,
            CoreVr::SS => Vr::SS,
            CoreVr::ST => Vr::ST,
            CoreVr::SV => Vr::SV,
            CoreVr::TM => Vr::TM,
            CoreVr::UC => Vr::UC,
            CoreVr::UI => Vr::UI,
            CoreVr::UL => Vr::UL,
            CoreVr::UN => Vr::UN,
            CoreVr::UR => Vr::UR,
            CoreVr::US => Vr::US,
            CoreVr::UT => Vr::UT,
            CoreVr::UV => Vr::UV,
        }
    }

    /// Две заглавные латинские буквы из потока — известный VR.
    pub fn from_bytes(bytes: [u8; 2]) -> Option<Vr> {
        let vr = CoreVr::from_binary(bytes)?;
        Some(Vr::from_core(vr))
    }
}

/// VR для implicit VR: его в файле нет, его берут из словаря.
/// Неизвестный тег — UN, как и у pydicom.
pub fn vr_by_tag(tag: u32) -> Vr {
    let entry = StandardDataDictionary.by_tag(DictTag((tag >> 16) as u16, (tag & 0xFFFF) as u16));
    match entry.map(|entry| entry.vr()) {
        Some(VirtualVr::Exact(vr)) => Vr::from_core(vr),
        Some(VirtualVr::Xs) => Vr::UsOrSs,
        Some(VirtualVr::Ox) | Some(VirtualVr::Px) => Vr::ObOrOw,
        Some(VirtualVr::Lt) => Vr::UsOrOw,
        _ => Vr::UN,
    }
}
