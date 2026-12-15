//! Strict single-frame CT decoder on top of dicom-rs, independent of egui.

use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use dicom_core::value::{PrimitiveValue, Value};
use dicom_object::file::ReadPreamble;
use dicom_object::{DefaultDicomObject, FileMetaTable, OpenFileOptions, ReadError, Tag};

use crate::frame::Image;

/// Upper bound for the whole DICOM file read into memory.
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Upper bound for pixels in the decoded frame.
pub const MAX_PIXELS: usize = 16_000_000;

const CT_IMAGE_STORAGE_UID: &str = "1.2.840.10008.5.1.4.1.1.2";
const EXPLICIT_VR_LITTLE_ENDIAN_UID: &str = "1.2.840.10008.1.2.1";

const TAG_SOP_CLASS_UID: Tag = Tag(0x0008, 0x0016);
const TAG_MODALITY: Tag = Tag(0x0008, 0x0060);
const TAG_SAMPLES_PER_PIXEL: Tag = Tag(0x0028, 0x0002);
const TAG_PHOTOMETRIC_INTERPRETATION: Tag = Tag(0x0028, 0x0004);
const TAG_NUMBER_OF_FRAMES: Tag = Tag(0x0028, 0x0008);
const TAG_ROWS: Tag = Tag(0x0028, 0x0010);
const TAG_COLUMNS: Tag = Tag(0x0028, 0x0011);
const TAG_PIXEL_SPACING: Tag = Tag(0x0028, 0x0030);
const TAG_BITS_ALLOCATED: Tag = Tag(0x0028, 0x0100);
const TAG_BITS_STORED: Tag = Tag(0x0028, 0x0101);
const TAG_HIGH_BIT: Tag = Tag(0x0028, 0x0102);
const TAG_PIXEL_REPRESENTATION: Tag = Tag(0x0028, 0x0103);
const TAG_MODALITY_LUT_SEQUENCE: Tag = Tag(0x0028, 0x3000);
const TAG_RESCALE_INTERCEPT: Tag = Tag(0x0028, 0x1052);
const TAG_RESCALE_SLOPE: Tag = Tag(0x0028, 0x1053);
const TAG_RESCALE_TYPE: Tag = Tag(0x0028, 0x1054);
const TAG_UNITS: Tag = Tag(0x0054, 0x1001);
const TAG_PIXEL_DATA: Tag = Tag(0x7FE0, 0x0010);

/// Short user-facing reason without paths, UIDs or parser details.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadError {
    Io,
    TooLarge,
    Corrupt,
    Unsupported,
}

impl LoadError {
    pub const fn message(self) -> &'static str {
        match self {
            Self::Io => "Ошибка ввода-вывода",
            Self::TooLarge => "Превышен лимит",
            Self::Corrupt => "Повреждённые данные",
            Self::Unsupported => "Неподдерживаемый формат",
        }
    }
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for LoadError {}

/// Read one DICOM file with a size limit and decode it in the caller's thread.
pub fn load_path(path: &Path) -> Result<Image, LoadError> {
    let metadata = std::fs::metadata(path).map_err(|_| LoadError::Io)?;
    if !metadata.is_file() {
        return Err(LoadError::Io);
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(LoadError::TooLarge);
    }

    let file = File::open(path).map_err(|_| LoadError::Io)?;
    let capacity = usize::try_from(metadata.len())
        .map_or(0, |len| len)
        .min(MAX_FILE_BYTES as usize);
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(capacity)
        .map_err(|_| LoadError::TooLarge)?;

    // Read at most one byte over the limit, even if the file grows meanwhile.
    let mut limited = file.take(MAX_FILE_BYTES + 1);
    limited.read_to_end(&mut bytes).map_err(|_| LoadError::Io)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(LoadError::TooLarge);
    }
    parse_bytes(&bytes)
}

/// Decode Part 10 bytes already in memory.
pub fn parse_bytes(bytes: &[u8]) -> Result<Image, LoadError> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(LoadError::TooLarge);
    }
    if bytes.len() < 132 || &bytes[128..132] != b"DICM" {
        return Err(LoadError::Unsupported);
    }

    // Check the file meta group before decoding the data set, so unsupported
    // transfer syntaxes never reach a dataset parser or a codec.
    let meta = FileMetaTable::from_reader(&bytes[128..]).map_err(|_| LoadError::Corrupt)?;
    if meta.transfer_syntax() != EXPLICIT_VR_LITTLE_ENDIAN_UID {
        return Err(LoadError::Unsupported);
    }
    if meta.media_storage_sop_class_uid() != CT_IMAGE_STORAGE_UID {
        return Err(LoadError::Unsupported);
    }

    let obj = OpenFileOptions::new()
        .read_preamble(ReadPreamble::Always)
        .from_reader(bytes)
        .map_err(map_read_error)?;
    if obj.meta().transfer_syntax() != EXPLICIT_VR_LITTLE_ENDIAN_UID {
        return Err(LoadError::Unsupported);
    }

    validate_dataset(&obj)
}

fn map_read_error(error: ReadError) -> LoadError {
    match error {
        ReadError::ReadUnrecognizedTransferSyntax { .. }
        | ReadError::ReadUnsupportedTransferSyntax { .. }
        | ReadError::ReadUnsupportedTransferSyntaxWithSuggestion { .. } => LoadError::Unsupported,
        _ => LoadError::Corrupt,
    }
}

fn trim_text(value: &str) -> String {
    value
        .trim_matches(|c: char| c == '\0' || c.is_whitespace())
        .to_string()
}

fn required_text(obj: &DefaultDicomObject, tag: Tag) -> Result<String, LoadError> {
    let element = obj.get(tag).ok_or(LoadError::Corrupt)?;
    let value = element.value().to_str().map_err(|_| LoadError::Corrupt)?;
    Ok(trim_text(&value))
}

fn optional_text(obj: &DefaultDicomObject, tag: Tag) -> Result<Option<String>, LoadError> {
    match obj.get(tag) {
        Some(element) => {
            let value = element.value().to_str().map_err(|_| LoadError::Corrupt)?;
            Ok(Some(trim_text(&value)))
        }
        None => Ok(None),
    }
}

fn required_u16(obj: &DefaultDicomObject, tag: Tag) -> Result<u16, LoadError> {
    let element = obj.get(tag).ok_or(LoadError::Corrupt)?;
    let values = element
        .value()
        .to_multi_int::<u16>()
        .map_err(|_| LoadError::Corrupt)?;
    if values.len() != 1 {
        return Err(LoadError::Corrupt);
    }
    Ok(values[0])
}

fn optional_u32(obj: &DefaultDicomObject, tag: Tag) -> Result<Option<u32>, LoadError> {
    let Some(element) = obj.get(tag) else {
        return Ok(None);
    };
    let values = element
        .value()
        .to_multi_int::<i64>()
        .map_err(|_| LoadError::Corrupt)?;
    if values.len() != 1 || values[0] < 0 || values[0] > i64::from(u32::MAX) {
        return Err(LoadError::Corrupt);
    }
    Ok(Some(values[0] as u32))
}

fn required_float_values(obj: &DefaultDicomObject, tag: Tag) -> Result<Vec<f64>, LoadError> {
    let element = obj.get(tag).ok_or(LoadError::Corrupt)?;
    element
        .value()
        .to_multi_float64()
        .map_err(|_| LoadError::Corrupt)
}

fn optional_float(obj: &DefaultDicomObject, tag: Tag) -> Result<Option<f64>, LoadError> {
    let Some(element) = obj.get(tag) else {
        return Ok(None);
    };
    let values = element
        .value()
        .to_multi_float64()
        .map_err(|_| LoadError::Corrupt)?;
    if values.len() != 1 {
        return Err(LoadError::Corrupt);
    }
    Ok(Some(values[0]))
}

fn validate_dataset(obj: &DefaultDicomObject) -> Result<Image, LoadError> {
    let sop_class = required_text(obj, TAG_SOP_CLASS_UID)?;
    if sop_class != CT_IMAGE_STORAGE_UID {
        return Err(LoadError::Unsupported);
    }

    let modality = required_text(obj, TAG_MODALITY)?;
    if modality != "CT" {
        return Err(LoadError::Unsupported);
    }

    if obj.get(TAG_MODALITY_LUT_SEQUENCE).is_some() {
        return Err(LoadError::Unsupported);
    }
    if let Some(rescale_type) = optional_text(obj, TAG_RESCALE_TYPE)? {
        if rescale_type != "HU" {
            return Err(LoadError::Unsupported);
        }
    }
    if let Some(units) = optional_text(obj, TAG_UNITS)? {
        if units != "HU" {
            return Err(LoadError::Unsupported);
        }
    }

    let samples_per_pixel = required_u16(obj, TAG_SAMPLES_PER_PIXEL)?;
    if samples_per_pixel != 1 {
        return Err(LoadError::Unsupported);
    }

    let photometric = required_text(obj, TAG_PHOTOMETRIC_INTERPRETATION)?;
    if photometric != "MONOCHROME2" {
        return Err(LoadError::Unsupported);
    }

    let bits_allocated = required_u16(obj, TAG_BITS_ALLOCATED)?;
    if bits_allocated != 16 {
        return Err(LoadError::Unsupported);
    }

    let bits_stored = required_u16(obj, TAG_BITS_STORED)?;
    if !(1..=16).contains(&bits_stored) {
        return Err(LoadError::Unsupported);
    }

    let high_bit = required_u16(obj, TAG_HIGH_BIT)?;
    if high_bit != bits_stored - 1 {
        return Err(LoadError::Unsupported);
    }

    let pixel_representation = required_u16(obj, TAG_PIXEL_REPRESENTATION)?;
    if pixel_representation > 1 {
        return Err(LoadError::Unsupported);
    }
    let signed = pixel_representation == 1;

    if let Some(frames) = optional_u32(obj, TAG_NUMBER_OF_FRAMES)? {
        if frames != 1 {
            return Err(LoadError::Unsupported);
        }
    }

    let rows = usize::from(required_u16(obj, TAG_ROWS)?);
    let columns = usize::from(required_u16(obj, TAG_COLUMNS)?);
    if rows == 0 || columns == 0 {
        return Err(LoadError::Corrupt);
    }
    let pixel_count = rows.checked_mul(columns).ok_or(LoadError::TooLarge)?;
    if pixel_count > MAX_PIXELS {
        return Err(LoadError::TooLarge);
    }
    let expected_bytes = pixel_count.checked_mul(2).ok_or(LoadError::TooLarge)?;
    let expected_bytes_u32 = u32::try_from(expected_bytes).map_err(|_| LoadError::TooLarge)?;

    let spacing_values = required_float_values(obj, TAG_PIXEL_SPACING)?;
    if spacing_values.len() != 2 {
        return Err(LoadError::Corrupt);
    }
    let pixel_spacing = [spacing_values[0], spacing_values[1]];
    if !pixel_spacing
        .iter()
        .all(|value| value.is_finite() && *value > 0.0)
    {
        return Err(LoadError::Corrupt);
    }

    let slope = optional_float(obj, TAG_RESCALE_SLOPE)?.ok_or(LoadError::Corrupt)?;
    let intercept = optional_float(obj, TAG_RESCALE_INTERCEPT)?.ok_or(LoadError::Corrupt)?;
    if !slope.is_finite() || !intercept.is_finite() || slope == 0.0 {
        return Err(LoadError::Corrupt);
    }

    let pixel_element = obj.get(TAG_PIXEL_DATA).ok_or(LoadError::Corrupt)?;
    match pixel_element.header().len.get() {
        Some(length) if length == expected_bytes_u32 => {}
        Some(_) => return Err(LoadError::Corrupt),
        None => return Err(LoadError::Unsupported),
    }

    let hu = match pixel_element.value() {
        Value::Primitive(PrimitiveValue::U16(words)) => {
            if words.len() != pixel_count {
                return Err(LoadError::Corrupt);
            }
            convert_pixels(
                words.iter().copied(),
                pixel_count,
                bits_stored,
                signed,
                slope,
                intercept,
            )?
        }
        Value::Primitive(PrimitiveValue::U8(bytes)) => {
            if bytes.len() != expected_bytes {
                return Err(LoadError::Corrupt);
            }
            convert_pixels(
                bytes
                    .chunks_exact(2)
                    .map(|pair| u16::from_le_bytes([pair[0], pair[1]])),
                pixel_count,
                bits_stored,
                signed,
                slope,
                intercept,
            )?
        }
        Value::Primitive(PrimitiveValue::Empty) => return Err(LoadError::Corrupt),
        _ => return Err(LoadError::Unsupported),
    };

    Image::new(columns, rows, pixel_spacing, hu).ok_or(LoadError::Corrupt)
}

/// Mask unused high bits, sign-extend from `BitsStored`, and convert to HU once.
fn stored_to_hu(
    raw: u16,
    bits_stored: u16,
    signed: bool,
    slope: f64,
    intercept: f64,
) -> Option<f64> {
    debug_assert!((1..=16).contains(&bits_stored));
    let mask = if bits_stored == 16 {
        0xFFFF
    } else {
        (1u16 << bits_stored) - 1
    };
    let masked = raw & mask;
    let value = if signed {
        let sign_bit = 1u16 << (bits_stored - 1);
        if masked & sign_bit != 0 {
            i32::from(masked) - (1i32 << bits_stored)
        } else {
            i32::from(masked)
        }
    } else {
        i32::from(masked)
    };
    let hu = f64::from(value) * slope + intercept;
    hu.is_finite().then_some(hu)
}

fn convert_pixels<I>(
    raw_values: I,
    count: usize,
    bits_stored: u16,
    signed: bool,
    slope: f64,
    intercept: f64,
) -> Result<Vec<f64>, LoadError>
where
    I: Iterator<Item = u16>,
{
    let mut hu = Vec::new();
    hu.try_reserve_exact(count)
        .map_err(|_| LoadError::TooLarge)?;
    for raw in raw_values {
        let value =
            stored_to_hu(raw, bits_stored, signed, slope, intercept).ok_or(LoadError::Corrupt)?;
        hu.push(value);
    }
    if hu.len() != count {
        return Err(LoadError::Corrupt);
    }
    Ok(hu)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{FrameState, WindowPreset};

    const IMPLEMENTATION_CLASS_UID: &str = "1.2.826.0.1.3680043.10.543.9.2";
    const SOP_INSTANCE_UID: &str = "1.2.826.0.1.3680043.10.543.9.1.1";

    struct TestDicom {
        rows: u16,
        columns: u16,
        pixel_spacing: String,
        modality: String,
        sop_class: String,
        transfer_syntax: String,
        samples_per_pixel: u16,
        photometric: String,
        bits_allocated: u16,
        bits_stored: u16,
        high_bit: u16,
        pixel_representation: u16,
        number_of_frames: Option<String>,
        rescale_slope: Option<String>,
        rescale_intercept: Option<String>,
        rescale_type: Option<String>,
        modality_lut: bool,
        pixels: Vec<u16>,
    }

    impl TestDicom {
        fn valid() -> Self {
            Self {
                rows: 2,
                columns: 2,
                pixel_spacing: "1\\1".to_string(),
                modality: "CT".to_string(),
                sop_class: CT_IMAGE_STORAGE_UID.to_string(),
                transfer_syntax: EXPLICIT_VR_LITTLE_ENDIAN_UID.to_string(),
                samples_per_pixel: 1,
                photometric: "MONOCHROME2".to_string(),
                bits_allocated: 16,
                bits_stored: 16,
                high_bit: 15,
                pixel_representation: 0,
                number_of_frames: None,
                rescale_slope: Some("1".to_string()),
                rescale_intercept: Some("-1024".to_string()),
                rescale_type: None,
                modality_lut: false,
                pixels: vec![24, 1064, 1524, 2048],
            }
        }

        fn build(&self) -> Vec<u8> {
            let meta = self.meta_bytes();
            let dataset = self.dataset_bytes();
            let mut file = vec![0u8; 128];
            file.extend_from_slice(b"DICM");
            file.extend_from_slice(&meta);
            file.extend_from_slice(&dataset);
            file
        }

        fn meta_bytes(&self) -> Vec<u8> {
            let mut body = Vec::new();
            body.extend_from_slice(&elem_long((0x0002, 0x0001), b"OB", &[0, 1]));
            body.extend_from_slice(&elem_ui((0x0002, 0x0002), self.sop_class.as_bytes()));
            body.extend_from_slice(&elem_ui((0x0002, 0x0003), SOP_INSTANCE_UID.as_bytes()));
            body.extend_from_slice(&elem_ui((0x0002, 0x0010), self.transfer_syntax.as_bytes()));
            body.extend_from_slice(&elem_ui(
                (0x0002, 0x0012),
                IMPLEMENTATION_CLASS_UID.as_bytes(),
            ));

            let mut meta = Vec::new();
            meta.extend_from_slice(&elem_short(
                (0x0002, 0x0000),
                b"UL",
                &(body.len() as u32).to_le_bytes(),
            ));
            meta.extend_from_slice(&body);
            meta
        }

        fn dataset_bytes(&self) -> Vec<u8> {
            let mut elements: Vec<((u16, u16), Vec<u8>)> = Vec::new();
            elements.push((
                (0x0008, 0x0016),
                elem_ui((0x0008, 0x0016), self.sop_class.as_bytes()),
            ));
            elements.push((
                (0x0008, 0x0060),
                elem_text((0x0008, 0x0060), b"CS", self.modality.as_bytes(), b' '),
            ));
            elements.push((
                (0x0028, 0x0002),
                elem_short(
                    (0x0028, 0x0002),
                    b"US",
                    &self.samples_per_pixel.to_le_bytes(),
                ),
            ));
            elements.push((
                (0x0028, 0x0004),
                elem_text((0x0028, 0x0004), b"CS", self.photometric.as_bytes(), b' '),
            ));
            if let Some(frames) = &self.number_of_frames {
                elements.push((
                    (0x0028, 0x0008),
                    elem_text((0x0028, 0x0008), b"IS", frames.as_bytes(), b' '),
                ));
            }
            elements.push((
                (0x0028, 0x0010),
                elem_short((0x0028, 0x0010), b"US", &self.rows.to_le_bytes()),
            ));
            elements.push((
                (0x0028, 0x0011),
                elem_short((0x0028, 0x0011), b"US", &self.columns.to_le_bytes()),
            ));
            elements.push((
                (0x0028, 0x0030),
                elem_text((0x0028, 0x0030), b"DS", self.pixel_spacing.as_bytes(), b' '),
            ));
            elements.push((
                (0x0028, 0x0100),
                elem_short((0x0028, 0x0100), b"US", &self.bits_allocated.to_le_bytes()),
            ));
            elements.push((
                (0x0028, 0x0101),
                elem_short((0x0028, 0x0101), b"US", &self.bits_stored.to_le_bytes()),
            ));
            elements.push((
                (0x0028, 0x0102),
                elem_short((0x0028, 0x0102), b"US", &self.high_bit.to_le_bytes()),
            ));
            elements.push((
                (0x0028, 0x0103),
                elem_short(
                    (0x0028, 0x0103),
                    b"US",
                    &self.pixel_representation.to_le_bytes(),
                ),
            ));
            if let Some(intercept) = &self.rescale_intercept {
                elements.push((
                    (0x0028, 0x1052),
                    elem_text((0x0028, 0x1052), b"DS", intercept.as_bytes(), b' '),
                ));
            }
            if let Some(slope) = &self.rescale_slope {
                elements.push((
                    (0x0028, 0x1053),
                    elem_text((0x0028, 0x1053), b"DS", slope.as_bytes(), b' '),
                ));
            }
            if let Some(rescale_type) = &self.rescale_type {
                elements.push((
                    (0x0028, 0x1054),
                    elem_text((0x0028, 0x1054), b"CS", rescale_type.as_bytes(), b' '),
                ));
            }
            if self.modality_lut {
                elements.push(((0x0028, 0x3000), elem_long((0x0028, 0x3000), b"SQ", &[])));
            }

            let mut pixel_bytes = Vec::with_capacity(self.pixels.len() * 2);
            for pixel in &self.pixels {
                pixel_bytes.extend_from_slice(&pixel.to_le_bytes());
            }
            elements.push((
                (0x7FE0, 0x0010),
                elem_long((0x7FE0, 0x0010), b"OW", &pixel_bytes),
            ));

            elements.sort_by_key(|(tag, _)| *tag);
            let mut out = Vec::new();
            for (_, bytes) in elements {
                out.extend_from_slice(&bytes);
            }
            out
        }
    }

    fn pad_to_even(bytes: &[u8], pad: u8) -> Vec<u8> {
        let mut out = bytes.to_vec();
        if out.len() % 2 == 1 {
            out.push(pad);
        }
        out
    }

    fn elem_short(tag: (u16, u16), vr: &[u8; 2], value: &[u8]) -> Vec<u8> {
        let value = pad_to_even(value, b' ');
        let mut out = Vec::new();
        out.extend_from_slice(&tag.0.to_le_bytes());
        out.extend_from_slice(&tag.1.to_le_bytes());
        out.extend_from_slice(vr);
        out.extend_from_slice(&(value.len() as u16).to_le_bytes());
        out.extend_from_slice(&value);
        out
    }

    fn elem_long(tag: (u16, u16), vr: &[u8; 2], value: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&tag.0.to_le_bytes());
        out.extend_from_slice(&tag.1.to_le_bytes());
        out.extend_from_slice(vr);
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&(value.len() as u32).to_le_bytes());
        out.extend_from_slice(value);
        out
    }

    fn elem_ui(tag: (u16, u16), value: &[u8]) -> Vec<u8> {
        let value = pad_to_even(value, 0);
        elem_short(tag, b"UI", &value)
    }

    fn elem_text(tag: (u16, u16), vr: &[u8; 2], value: &[u8], pad: u8) -> Vec<u8> {
        let value = pad_to_even(value, pad);
        elem_short(tag, vr, &value)
    }

    fn parse_valid(dicom: &TestDicom) -> Image {
        parse_bytes(&dicom.build()).expect("valid test DICOM must decode")
    }

    #[test]
    fn generated_part10_decodes_to_expected_hu_and_gray() {
        let mut dicom = TestDicom::valid();
        dicom.rows = 1;
        dicom.columns = 3;
        dicom.pixel_spacing = "1\\1".to_string();
        dicom.rescale_slope = Some("1".to_string());
        dicom.rescale_intercept = Some("-1024".to_string());
        dicom.pixels = vec![24, 1064, 1524];
        let image = parse_valid(&dicom);

        assert_eq!(image.columns(), 3);
        assert_eq!(image.rows(), 1);
        assert_eq!(image.pixel_spacing(), [1.0, 1.0]);
        assert_eq!(image.hu(), &[-1000.0, 40.0, 500.0]);

        let mut frame = FrameState::from_image(image);
        assert_eq!(frame.pixels(), &[0, 128, 255]);
        assert!(frame.set_preset(WindowPreset::Wide));
        assert_eq!(frame.pixels(), &[0, 94, 153]);
        assert!(!frame.set_preset(WindowPreset::Wide));
        assert!(frame.set_preset(WindowPreset::SoftTissue));
        assert_eq!(frame.pixels(), &[0, 128, 255]);
    }

    #[test]
    fn signed_12_bit_sign_extends_and_masks_upper_bits() {
        let mut dicom = TestDicom::valid();
        dicom.rows = 2;
        dicom.columns = 2;
        dicom.bits_stored = 12;
        dicom.high_bit = 11;
        dicom.pixel_representation = 1;
        dicom.rescale_slope = Some("1".to_string());
        dicom.rescale_intercept = Some("0".to_string());
        // 0x0800 -> -2048, 0x0FFF -> -1, 0xA7FF -> +2047, 0xF800 -> -2048.
        // Upper bits outside BitsStored are ignored.
        dicom.pixels = vec![0x0800, 0x0FFF, 0xA7FF, 0xF800];
        let image = parse_valid(&dicom);
        assert_eq!(image.hu(), &[-2048.0, -1.0, 2047.0, -2048.0]);
    }

    #[test]
    fn unsigned_16_bit_values_above_32767_are_not_signed() {
        let mut dicom = TestDicom::valid();
        dicom.rows = 1;
        dicom.columns = 2;
        dicom.bits_stored = 16;
        dicom.high_bit = 15;
        dicom.pixel_representation = 0;
        dicom.rescale_slope = Some("1".to_string());
        dicom.rescale_intercept = Some("-1024".to_string());
        dicom.pixels = vec![0xFFFF, 0x8000];
        let image = parse_valid(&dicom);
        assert_eq!(image.hu(), &[64511.0, 31744.0]);
    }

    #[test]
    fn fractional_slope_and_negative_intercept_keep_precision() {
        let mut dicom = TestDicom::valid();
        dicom.rows = 1;
        dicom.columns = 2;
        dicom.rescale_slope = Some("0.25".to_string());
        dicom.rescale_intercept = Some("-1024.5".to_string());
        dicom.pixels = vec![100, 1];
        let image = parse_valid(&dicom);
        assert_eq!(image.hu(), &[-999.5, -1024.25]);
    }

    #[test]
    fn rectangular_frame_keeps_order_and_pixel_spacing() {
        let mut dicom = TestDicom::valid();
        dicom.rows = 2;
        dicom.columns = 3;
        dicom.pixel_spacing = "2\\0.5".to_string();
        dicom.rescale_slope = Some("1".to_string());
        dicom.rescale_intercept = Some("-1024".to_string());
        dicom.pixels = vec![24, 1064, 1524, 1024, 2024, 3024];
        let image = parse_valid(&dicom);

        assert_eq!(image.columns(), 3);
        assert_eq!(image.rows(), 2);
        assert_eq!(image.pixel_spacing(), [2.0, 0.5]);
        assert_eq!(image.display_width(), 1.5);
        assert_eq!(image.display_height(), 4.0);
        assert_eq!(image.display_aspect_ratio(), 0.375);
        assert_eq!(image.hu(), &[-1000.0, 40.0, 500.0, 0.0, 1000.0, 2000.0]);
        assert_eq!(
            FrameState::from_image(image).pixels(),
            &[0, 128, 255, 102, 255, 255]
        );
    }

    #[test]
    fn number_of_frames_one_is_accepted() {
        let mut dicom = TestDicom::valid();
        dicom.number_of_frames = Some("1".to_string());
        assert!(parse_bytes(&dicom.build()).is_ok());
    }

    #[test]
    fn rejects_non_dicom_and_truncated_data() {
        assert_eq!(parse_bytes(b"not DICOM"), Err(LoadError::Unsupported));

        let valid = TestDicom::valid().build();
        let mut truncated = valid.clone();
        truncated.truncate(truncated.len() - 4);
        assert_eq!(parse_bytes(&truncated), Err(LoadError::Corrupt));

        let mut short_preamble = valid.clone();
        short_preamble.truncate(120);
        assert_eq!(parse_bytes(&short_preamble), Err(LoadError::Unsupported));
    }

    #[test]
    fn rejects_invalid_dimensions_and_high_bit() {
        let mut zero_rows = TestDicom::valid();
        zero_rows.rows = 0;
        assert_eq!(parse_bytes(&zero_rows.build()), Err(LoadError::Corrupt));

        let mut zero_columns = TestDicom::valid();
        zero_columns.columns = 0;
        assert_eq!(parse_bytes(&zero_columns.build()), Err(LoadError::Corrupt));

        let mut bad_high_bit = TestDicom::valid();
        bad_high_bit.bits_stored = 12;
        bad_high_bit.high_bit = 10;
        assert_eq!(
            parse_bytes(&bad_high_bit.build()),
            Err(LoadError::Unsupported)
        );

        let mut wrong_length = TestDicom::valid();
        wrong_length.pixels = vec![1, 2, 3];
        assert_eq!(parse_bytes(&wrong_length.build()), Err(LoadError::Corrupt));
    }

    #[test]
    fn rejects_multiframe_and_unsupported_syntax() {
        let mut multiframe = TestDicom::valid();
        multiframe.number_of_frames = Some("2".to_string());
        assert_eq!(
            parse_bytes(&multiframe.build()),
            Err(LoadError::Unsupported)
        );

        let mut implicit = TestDicom::valid();
        implicit.transfer_syntax = "1.2.840.10008.1.2".to_string();
        assert_eq!(parse_bytes(&implicit.build()), Err(LoadError::Unsupported));

        let mut compressed = TestDicom::valid();
        compressed.transfer_syntax = "1.2.840.10008.1.2.4.50".to_string();
        assert_eq!(
            parse_bytes(&compressed.build()),
            Err(LoadError::Unsupported)
        );
    }

    #[test]
    fn rejects_wrong_sop_class_and_modality() {
        let mut wrong_sop = TestDicom::valid();
        wrong_sop.sop_class = "1.2.840.10008.5.1.4.1.1.4".to_string();
        assert_eq!(parse_bytes(&wrong_sop.build()), Err(LoadError::Unsupported));

        let mut wrong_modality = TestDicom::valid();
        wrong_modality.modality = "MR".to_string();
        assert_eq!(
            parse_bytes(&wrong_modality.build()),
            Err(LoadError::Unsupported)
        );
    }

    #[test]
    fn rejects_invalid_rescale_and_units() {
        let mut zero_slope = TestDicom::valid();
        zero_slope.rescale_slope = Some("0".to_string());
        assert_eq!(parse_bytes(&zero_slope.build()), Err(LoadError::Corrupt));

        let mut nan_slope = TestDicom::valid();
        nan_slope.rescale_slope = Some("NaN".to_string());
        assert_eq!(parse_bytes(&nan_slope.build()), Err(LoadError::Corrupt));

        let mut inf_intercept = TestDicom::valid();
        inf_intercept.rescale_intercept = Some("inf".to_string());
        assert_eq!(parse_bytes(&inf_intercept.build()), Err(LoadError::Corrupt));

        let mut missing_slope = TestDicom::valid();
        missing_slope.rescale_slope = None;
        assert_eq!(parse_bytes(&missing_slope.build()), Err(LoadError::Corrupt));

        let mut missing_intercept = TestDicom::valid();
        missing_intercept.rescale_intercept = None;
        assert_eq!(
            parse_bytes(&missing_intercept.build()),
            Err(LoadError::Corrupt)
        );

        let mut wrong_type = TestDicom::valid();
        wrong_type.rescale_type = Some("US".to_string());
        assert_eq!(
            parse_bytes(&wrong_type.build()),
            Err(LoadError::Unsupported)
        );

        let mut lut = TestDicom::valid();
        lut.modality_lut = true;
        assert_eq!(parse_bytes(&lut.build()), Err(LoadError::Unsupported));
    }

    #[test]
    fn rejects_bad_pixel_spacing_and_pixel_fields() {
        for spacing in ["0\\1", "-1\\1", "1", "1\\1\\1", "1\\NaN"] {
            let mut dicom = TestDicom::valid();
            dicom.pixel_spacing = spacing.to_string();
            assert_eq!(parse_bytes(&dicom.build()), Err(LoadError::Corrupt));
        }

        let mut samples = TestDicom::valid();
        samples.samples_per_pixel = 2;
        assert_eq!(parse_bytes(&samples.build()), Err(LoadError::Unsupported));

        let mut photometric = TestDicom::valid();
        photometric.photometric = "MONOCHROME1".to_string();
        assert_eq!(
            parse_bytes(&photometric.build()),
            Err(LoadError::Unsupported)
        );

        let mut bits_allocated = TestDicom::valid();
        bits_allocated.bits_allocated = 8;
        assert_eq!(
            parse_bytes(&bits_allocated.build()),
            Err(LoadError::Unsupported)
        );

        let mut pixel_rep = TestDicom::valid();
        pixel_rep.pixel_representation = 2;
        assert_eq!(parse_bytes(&pixel_rep.build()), Err(LoadError::Unsupported));
    }

    #[test]
    fn rejects_pixel_count_over_limit_before_allocating() {
        let mut huge = TestDicom::valid();
        huge.rows = 5000;
        huge.columns = 5000;
        assert_eq!(parse_bytes(&huge.build()), Err(LoadError::TooLarge));
    }

    #[test]
    fn rejects_file_over_limit_before_reading() {
        let path =
            std::env::temp_dir().join(format!("kddv-native-n03-limit-{}.dcm", std::process::id()));
        {
            let file = File::create(&path).expect("create sparse temp file");
            file.set_len(MAX_FILE_BYTES + 1)
                .expect("set sparse file length");
        }
        let result = load_path(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(result.err(), Some(LoadError::TooLarge));
    }

    #[test]
    #[ignore = "needs synthetic fixtures: set KDDV_N03_FIXTURES to the fixture root"]
    fn external_synthetic_fixtures_match_pydicom_values() {
        let root = std::env::var_os("KDDV_N03_FIXTURES").expect("KDDV_N03_FIXTURES is not set");
        let root = Path::new(&root);

        let slab = load_path(&root.join("mpr-slab/ct-038.dcm")).expect("decode mpr-slab");
        assert_eq!((slab.columns(), slab.rows()), (64, 64));
        let hu = slab.hu();
        let at = |x: usize, y: usize| hu[y * 64 + x];
        assert_eq!(at(0, 0), -1000.0);
        assert_eq!(at(32, 32), 40.0);
        assert_eq!(at(38, 38), 500.0);

        let frame = FrameState::from_image(slab);
        let gray = frame.pixels();
        assert_eq!(gray[0], 0);
        assert_eq!(gray[32 * 64 + 32], 128);
        assert_eq!(gray[38 * 64 + 38], 255);

        let superior =
            load_path(&root.join("mpr-superior/ct-001.dcm")).expect("decode mpr-superior");
        assert_eq!((superior.columns(), superior.rows()), (64, 64));
        assert_eq!(superior.pixel_spacing(), [0.8, 0.6]);
        assert_eq!(superior.display_width(), 64.0 * 0.6);
        assert_eq!(superior.display_height(), 64.0 * 0.8);
        assert!((superior.display_aspect_ratio() - 0.75).abs() < 1e-12);

        let invalid = load_path(&root.join("invalid/invalid.dcm"));
        assert!(matches!(
            invalid.err(),
            Some(LoadError::Unsupported | LoadError::Corrupt)
        ));
    }
}
