//! Strict single-frame CT decoder on top of dicom-rs, independent of egui.

use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use dicom_core::value::{PrimitiveValue, Value};
use dicom_object::file::ReadPreamble;
use dicom_object::{DefaultDicomObject, OpenFileOptions, ReadError, Tag};

use crate::frame::Image;
use crate::source::FrameSource;

/// Upper bound for the whole DICOM file read into memory.
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Upper bound for pixels in the decoded frame.
pub const MAX_PIXELS: usize = 16_000_000;
/// Upper bound for SeriesDescription characters kept as a display hint.
pub const MAX_SERIES_DESCRIPTION_CHARS: usize = 64;

const CT_IMAGE_STORAGE_UID: &str = "1.2.840.10008.5.1.4.1.1.2";
const EXPLICIT_VR_LITTLE_ENDIAN_UID: &str = "1.2.840.10008.1.2.1";
const IMPLICIT_VR_LITTLE_ENDIAN_UID: &str = "1.2.840.10008.1.2";
const JPEG_LOSSLESS_SV1_UID: &str = "1.2.840.10008.1.2.4.70";
const JPEG_LS_LOSSLESS_UID: &str = "1.2.840.10008.1.2.4.80";

const TAG_SPECIFIC_CHARACTER_SET: Tag = Tag(0x0008, 0x0005);
const TAG_SOP_CLASS_UID: Tag = Tag(0x0008, 0x0016);
const TAG_SOP_INSTANCE_UID: Tag = Tag(0x0008, 0x0018);
const TAG_STUDY_DATE: Tag = Tag(0x0008, 0x0020);
const TAG_SERIES_DATE: Tag = Tag(0x0008, 0x0021);
const TAG_SERIES_TIME: Tag = Tag(0x0008, 0x0031);
const TAG_MODALITY: Tag = Tag(0x0008, 0x0060);
const TAG_SERIES_DESCRIPTION: Tag = Tag(0x0008, 0x103E);
const TAG_PROTOCOL_NAME: Tag = Tag(0x0018, 0x1030);
const TAG_SLICE_THICKNESS: Tag = Tag(0x0018, 0x0050);
const TAG_STUDY_INSTANCE_UID: Tag = Tag(0x0020, 0x000D);
const TAG_SERIES_INSTANCE_UID: Tag = Tag(0x0020, 0x000E);
const TAG_SERIES_NUMBER: Tag = Tag(0x0020, 0x0011);
const TAG_INSTANCE_NUMBER: Tag = Tag(0x0020, 0x0013);
const TAG_IMAGE_POSITION_PATIENT: Tag = Tag(0x0020, 0x0032);
const TAG_IMAGE_ORIENTATION_PATIENT: Tag = Tag(0x0020, 0x0037);
const TAG_FRAME_OF_REFERENCE_UID: Tag = Tag(0x0020, 0x0052);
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

/// Series and geometry metadata read from a file header without PixelData.
#[derive(Clone, Debug, PartialEq)]
pub struct HeaderMeta {
    pub sop_instance_uid: String,
    pub study_instance_uid: String,
    pub series_instance_uid: String,
    pub frame_of_reference_uid: Option<String>,
    pub series_number: Option<i64>,
    /// StudyDate (0008,0020) in YYYYMMDD form; display hint, not an identifier.
    pub study_date: Option<String>,
    /// Display only: SeriesDate and SeriesTime, not acquisition or study time.
    pub series_stamp: Option<String>,
    /// Bounded, sanitized SeriesDescription (0008,103E) display hint.
    pub series_description: Option<String>,
    pub protocol_name: Option<String>,
    /// SliceThickness (0018,0050) in millimetres; never used for geometry.
    pub slice_thickness_mm: Option<f64>,
    pub instance_number: Option<i64>,
    pub rows: usize,
    pub columns: usize,
    pub pixel_spacing: [f64; 2],
    pub orientation: [f64; 6],
    pub position: [f64; 3],
}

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

/// Decode a frame from either a regular file or a ZIP archive entry.
pub fn load_source(source: &FrameSource) -> Result<Image, LoadError> {
    match source {
        FrameSource::File(path) => load_path(path),
        FrameSource::Zip(entry) => {
            if entry.uncompressed_size > MAX_FILE_BYTES {
                return Err(LoadError::TooLarge);
            }
            let bytes = crate::zip::read_entry_verified(entry)?;
            parse_bytes(&bytes)
        }
    }
}

fn supported_transfer_syntax(uid: &str) -> bool {
    uid == EXPLICIT_VR_LITTLE_ENDIAN_UID
        || uid == IMPLICIT_VR_LITTLE_ENDIAN_UID
        || uid == JPEG_LOSSLESS_SV1_UID
        || uid == JPEG_LS_LOSSLESS_UID
}

#[derive(Clone, Copy)]
enum EncapsulatedCodec {
    JpegLosslessSv1,
    JpegLs,
}

/// Determine the enclosed codec from the JPEG markers. Needed when the file
/// meta declares a VR Little Endian syntax but the pixel data is still
/// encapsulated: some PACS exports leave a stale file meta group in front of
/// the original file.
fn sniff_encapsulated_codec(stream: &[u8]) -> Result<EncapsulatedCodec, LoadError> {
    if stream.len() < 4 || stream[0] != 0xFF || stream[1] != 0xD8 {
        return Err(LoadError::Corrupt);
    }
    let mut pos = 2usize;
    loop {
        if pos + 1 >= stream.len() || stream[pos] != 0xFF {
            return Err(LoadError::Corrupt);
        }
        let marker = stream[pos + 1];
        pos += 2;
        match marker {
            0xFF => pos -= 1,
            0x01 | 0xD0..=0xD8 => {}
            0xF7 => return Ok(EncapsulatedCodec::JpegLs),
            0xC3 => return Ok(EncapsulatedCodec::JpegLosslessSv1),
            0xC0..=0xCF | 0xDA => return Err(LoadError::Unsupported),
            0xD9 => return Err(LoadError::Corrupt),
            _ => {
                let length_bytes = stream.get(pos..pos + 2).ok_or(LoadError::Corrupt)?;
                let length = usize::from(u16::from_be_bytes([length_bytes[0], length_bytes[1]]));
                if length < 2 {
                    return Err(LoadError::Corrupt);
                }
                pos = pos.checked_add(length).ok_or(LoadError::Corrupt)?;
                if pos > stream.len() {
                    return Err(LoadError::Corrupt);
                }
            }
        }
    }
}

fn is_long_vr(vr: [u8; 2]) -> bool {
    matches!(
        vr,
        [b'O', b'B']
            | [b'O', b'W']
            | [b'O', b'F']
            | [b'O', b'D']
            | [b'O', b'L']
            | [b'O', b'V']
            | [b'S', b'Q']
            | [b'U', b'T']
            | [b'U', b'N']
            | [b'U', b'C']
            | [b'U', b'R']
            | [b'S', b'V']
            | [b'U', b'V']
    )
}

struct FileMetaHeader {
    /// Preamble, DICM and a normalized file meta group for dicom-rs.
    prefix: Vec<u8>,
    transfer_syntax: String,
    media_storage_sop_class_uid: String,
}

fn meta_uid(value: &[u8]) -> Result<String, LoadError> {
    let text = std::str::from_utf8(value).map_err(|_| LoadError::Corrupt)?;
    if !text
        .chars()
        .all(|c| c == '.' || c.is_ascii_digit() || c == '\0' || c.is_ascii_whitespace())
    {
        return Err(LoadError::Corrupt);
    }
    Ok(trim_text(text))
}

struct NormalizedMeta {
    body: Vec<u8>,
    transfer_syntax: String,
    media_storage_sop_class_uid: String,
}

fn normalize_file_meta(meta: &[u8]) -> Result<NormalizedMeta, LoadError> {
    let mut normalized = Vec::with_capacity(meta.len());
    let mut transfer_syntax = None;
    let mut media_storage_sop_class_uid = None;
    let mut pos = 0usize;
    while pos < meta.len() {
        let remaining = meta.len() - pos;
        if remaining < 8 || meta[pos] != 0x02 || meta[pos + 1] != 0x00 {
            return Err(LoadError::Corrupt);
        }
        let element = u16::from_le_bytes([meta[pos + 2], meta[pos + 3]]);
        let vr = [meta[pos + 4], meta[pos + 5]];
        let (header_len, value_len) = if is_long_vr(vr) {
            if remaining < 12 {
                return Err(LoadError::Corrupt);
            }
            let len =
                u32::from_le_bytes([meta[pos + 8], meta[pos + 9], meta[pos + 10], meta[pos + 11]]);
            (
                12usize,
                usize::try_from(len).map_err(|_| LoadError::TooLarge)?,
            )
        } else {
            (
                8usize,
                usize::from(u16::from_le_bytes([meta[pos + 6], meta[pos + 7]])),
            )
        };
        let value_end = pos
            .checked_add(header_len)
            .and_then(|start| start.checked_add(value_len))
            .ok_or(LoadError::Corrupt)?;
        if value_end > meta.len() {
            return Err(LoadError::Corrupt);
        }
        let value = &meta[pos + header_len..value_end];
        if element == 0x0001 && value_len != 2 {
            // Some GE scanners write FileMetaInformationVersion with a
            // non-standard length (for example 4 bytes "0 1\0").
            normalized.extend_from_slice(&[
                0x02, 0x00, 0x01, 0x00, b'O', b'B', 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x01,
            ]);
        } else {
            if element == 0x0002 {
                media_storage_sop_class_uid = Some(meta_uid(value)?);
            } else if element == 0x0010 {
                transfer_syntax = Some(meta_uid(value)?);
            }
            normalized.extend_from_slice(&meta[pos..value_end]);
        }
        pos = value_end;
    }
    Ok(NormalizedMeta {
        body: normalized,
        transfer_syntax: transfer_syntax.ok_or(LoadError::Corrupt)?,
        media_storage_sop_class_uid: media_storage_sop_class_uid.unwrap_or_default(),
    })
}

/// Read preamble and file meta group while normalizing non-conformant meta
/// elements before dicom-rs parses them.
fn read_file_meta<R: Read>(mut reader: R) -> Result<(FileMetaHeader, R), LoadError> {
    let mut preamble = [0u8; 132];
    reader
        .read_exact(&mut preamble)
        .map_err(|_| LoadError::Unsupported)?;
    if &preamble[128..132] != b"DICM" {
        return Err(LoadError::Unsupported);
    }

    let mut length_element = [0u8; 12];
    reader
        .read_exact(&mut length_element)
        .map_err(|_| LoadError::Corrupt)?;
    if length_element[..4] != [0x02, 0x00, 0x00, 0x00]
        || &length_element[4..6] != b"UL"
        || u16::from_le_bytes([length_element[6], length_element[7]]) != 4
    {
        return Err(LoadError::Corrupt);
    }
    let group_length = u32::from_le_bytes([
        length_element[8],
        length_element[9],
        length_element[10],
        length_element[11],
    ]);
    if u64::from(group_length) > MAX_FILE_BYTES {
        return Err(LoadError::TooLarge);
    }
    let group_length = usize::try_from(group_length).map_err(|_| LoadError::TooLarge)?;
    let mut meta = Vec::new();
    meta.try_reserve_exact(group_length)
        .map_err(|_| LoadError::TooLarge)?;
    meta.resize(group_length, 0);
    reader
        .read_exact(&mut meta)
        .map_err(|_| LoadError::Corrupt)?;
    let meta = normalize_file_meta(&meta)?;
    let normalized_len = u32::try_from(meta.body.len()).map_err(|_| LoadError::TooLarge)?;

    let mut prefix = Vec::with_capacity(132 + 12 + meta.body.len());
    prefix.extend_from_slice(&[0u8; 128]);
    prefix.extend_from_slice(b"DICM");
    prefix.extend_from_slice(&[0x02, 0x00, 0x00, 0x00, b'U', b'L', 0x04, 0x00]);
    prefix.extend_from_slice(&normalized_len.to_le_bytes());
    prefix.extend_from_slice(&meta.body);
    Ok((
        FileMetaHeader {
            prefix,
            transfer_syntax: meta.transfer_syntax,
            media_storage_sop_class_uid: meta.media_storage_sop_class_uid,
        },
        reader,
    ))
}

/// Read only the header up to (excluding) PixelData, never the pixel buffer.
/// The file limits and format checks are shared with `load_path`.
pub fn load_header(path: &Path) -> Result<HeaderMeta, LoadError> {
    let metadata = std::fs::metadata(path).map_err(|_| LoadError::Io)?;
    if !metadata.is_file() {
        return Err(LoadError::Io);
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(LoadError::TooLarge);
    }
    let file = File::open(path).map_err(|_| LoadError::Io)?;
    parse_header_reader(file.take(MAX_FILE_BYTES + 1))
}

/// Parse a DICOM Part 10 header from a streaming source, stopping before the
/// PixelData value. Used by ZIP indexing so pixels are never inflated.
pub fn parse_header_reader<R: Read>(reader: R) -> Result<HeaderMeta, LoadError> {
    let (meta, remaining) = read_file_meta(reader)?;
    if !supported_transfer_syntax(&meta.transfer_syntax)
        || meta.media_storage_sop_class_uid != CT_IMAGE_STORAGE_UID
    {
        return Err(LoadError::Unsupported);
    }
    let stream = std::io::Cursor::new(meta.prefix).chain(remaining);
    let obj = OpenFileOptions::new()
        .read_preamble(ReadPreamble::Always)
        .read_until(TAG_PIXEL_DATA)
        .from_reader(stream)
        .map_err(map_read_error)?;
    if !supported_transfer_syntax(obj.meta().transfer_syntax()) {
        return Err(LoadError::Unsupported);
    }
    validate_header_dataset(&obj)
}

/// Decode Part 10 bytes already in memory.
pub fn parse_bytes(bytes: &[u8]) -> Result<Image, LoadError> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(LoadError::TooLarge);
    }
    if bytes.len() < 132 || &bytes[128..132] != b"DICM" {
        return Err(LoadError::Unsupported);
    }
    let (meta, remaining) = read_file_meta(bytes)?;
    if !supported_transfer_syntax(&meta.transfer_syntax)
        || meta.media_storage_sop_class_uid != CT_IMAGE_STORAGE_UID
    {
        return Err(LoadError::Unsupported);
    }
    let stream = std::io::Cursor::new(meta.prefix).chain(remaining);
    let obj = OpenFileOptions::new()
        .read_preamble(ReadPreamble::Always)
        .from_reader(stream)
        .map_err(map_read_error)?;
    if !supported_transfer_syntax(obj.meta().transfer_syntax()) {
        return Err(LoadError::Unsupported);
    }
    validate_dataset(&obj)
}

fn map_read_error(error: ReadError) -> LoadError {
    match error {
        ReadError::ReadUnrecognizedTransferSyntax { .. }
        | ReadError::ReadUnsupportedTransferSyntax { .. }
        | ReadError::ReadUnsupportedTransferSyntaxWithSuggestion { .. } => LoadError::Unsupported,
        ReadError::OpenFile { .. } | ReadError::ReadFile { .. } => LoadError::Io,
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

struct CommonFields {
    rows: usize,
    columns: usize,
    pixel_count: usize,
    expected_bytes: usize,
    expected_bytes_u32: u32,
    pixel_spacing: [f64; 2],
    bits_stored: u16,
    signed: bool,
    slope: f64,
    intercept: f64,
}

/// Metadata checks shared by single-frame decoding and header-only indexing.
fn validate_common(obj: &DefaultDicomObject) -> Result<CommonFields, LoadError> {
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

    Ok(CommonFields {
        rows,
        columns,
        pixel_count,
        expected_bytes,
        expected_bytes_u32,
        pixel_spacing,
        bits_stored,
        signed,
        slope,
        intercept,
    })
}

fn required_uid(obj: &DefaultDicomObject, tag: Tag) -> Result<String, LoadError> {
    let value = required_text(obj, tag)?;
    if value.is_empty() {
        return Err(LoadError::Corrupt);
    }
    Ok(value)
}

fn required_position(
    obj: &DefaultDicomObject,
    tag: Tag,
    count: usize,
) -> Result<Vec<f64>, LoadError> {
    let values = required_float_values(obj, tag)?;
    if values.len() != count || !values.iter().all(|value| value.is_finite()) {
        return Err(LoadError::Corrupt);
    }
    Ok(values)
}

/// Parse one optional DICOM IS value for InstanceNumber. Whitespace and NUL
/// padding around one signed integer are accepted; absent, empty, multi-valued,
/// non-numeric or overflowing values yield `None` without failing the frame.
pub fn parse_instance_number(text: &str) -> Option<i64> {
    let trimmed = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if trimmed.is_empty() || trimmed.contains('\\') {
        return None;
    }
    let (negative, digits) = if let Some(rest) = trimmed.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = trimmed.strip_prefix('+') {
        (false, rest)
    } else {
        (false, trimmed)
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let mut value = 0_i64;
    for byte in digits.bytes() {
        let digit = i64::from(byte - b'0');
        value = value.checked_mul(10)?;
        value = if negative {
            value.checked_sub(digit)?
        } else {
            value.checked_add(digit)?
        };
    }
    Some(value)
}

fn optional_instance_number(obj: &DefaultDicomObject) -> Option<i64> {
    let element = obj.get(TAG_INSTANCE_NUMBER)?;
    let value = element.value().to_str().ok()?;
    parse_instance_number(&value)
}

fn parse_study_date(text: &str) -> Option<String> {
    let trimmed = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if trimmed.len() != 8 || !trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let year = trimmed[0..4].parse::<u32>().ok()?;
    let month = trimmed[4..6].parse::<u32>().ok()?;
    let day = trimmed[6..8].parse::<u32>().ok()?;
    if year == 0 || !(1..=12).contains(&month) {
        return None;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if day == 0 || day > days_in_month {
        return None;
    }
    Some(trimmed.to_string())
}

fn parse_slice_thickness(text: &str) -> Option<f64> {
    let trimmed = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if trimmed.is_empty() || trimmed.contains('\\') {
        return None;
    }
    let value = trimmed.parse::<f64>().ok()?;
    (value.is_finite() && value > 0.0).then_some(value)
}

/// Whether the declared SpecificCharacterSet is one this reader decodes
/// reliably for text outside the basic printable ASCII repertoire.
fn character_set_supported(obj: &DefaultDicomObject) -> bool {
    let Some(element) = obj.get(TAG_SPECIFIC_CHARACTER_SET) else {
        return true;
    };
    let Ok(text) = element.value().to_str() else {
        return false;
    };
    let trimmed = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.contains('\\') {
        return false;
    }
    matches!(
        trimmed,
        "Default"
            | "ISO_IR_6"
            | "ISO_IR 6"
            | "ISO 2022 IR 6"
            | "ISO_IR_13"
            | "ISO_IR 13"
            | "ISO 2022 IR 13"
            | "ISO_IR_87"
            | "ISO_IR 87"
            | "ISO 2022 IR 87"
            | "ISO_IR_100"
            | "ISO_IR 100"
            | "ISO 2022 IR 100"
            | "ISO_IR_101"
            | "ISO_IR 101"
            | "ISO 2022 IR 101"
            | "ISO_IR_109"
            | "ISO_IR 109"
            | "ISO 2022 IR 109"
            | "ISO_IR_110"
            | "ISO_IR 110"
            | "ISO 2022 IR 110"
            | "ISO_IR_126"
            | "ISO_IR 126"
            | "ISO 2022 IR 126"
            | "ISO_IR_127"
            | "ISO_IR 127"
            | "ISO 2022 IR 127"
            | "ISO_IR_138"
            | "ISO_IR 138"
            | "ISO 2022 IR 138"
            | "ISO_IR_144"
            | "ISO_IR 144"
            | "ISO 2022 IR 144"
            | "ISO_IR_149"
            | "ISO_IR 149"
            | "ISO 2022 IR 149"
            | "ISO_IR_166"
            | "ISO_IR 166"
            | "ISO 2022 IR 166"
            | "ISO_IR_192"
            | "ISO_IR 192"
            | "GB18030"
            | "GBK"
            | "GB2312"
            | "ISO 2022 IR 58"
    )
}

fn series_clock(text: &str) -> Option<String> {
    let value = text.trim_matches([' ', '\0']);
    let digits = if let Some((whole, fraction)) = value.split_once('.') {
        if whole.len() != 6
            || !(1..=6).contains(&fraction.len())
            || !fraction.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        whole
    } else {
        value
    };
    if !matches!(digits.len(), 2 | 4 | 6) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hour = &digits[..2];
    if hour > "23" {
        return None;
    }
    let mut time = format!("{hour} ч");
    if let Some(minute) = digits.get(2..4) {
        if minute > "59" {
            return None;
        }
        time = format!("{hour}:{minute}");
    }
    if let Some(second) = digits.get(4..6) {
        if second > "60" {
            return None;
        }
        time.push(':');
        time.push_str(second);
    }
    Some(time)
}

fn optional_series_stamp(obj: &DefaultDicomObject) -> Option<String> {
    let date = obj
        .get(TAG_SERIES_DATE)
        .and_then(|e| parse_study_date(&e.value().to_str().ok()?))
        .map(|d| format!("{}.{}.{}", &d[6..], &d[4..6], &d[..4]));
    let time = obj
        .get(TAG_SERIES_TIME)
        .and_then(|e| series_clock(&e.value().to_str().ok()?));
    match (date, time) {
        (Some(d), Some(t)) => Some(format!("{d} {t}")),
        (d, t) => d.or(t),
    }
}

fn optional_study_date(obj: &DefaultDicomObject) -> Option<String> {
    let element = obj.get(TAG_STUDY_DATE)?;
    let text = element.value().to_str().ok()?;
    parse_study_date(&text)
}

fn optional_slice_thickness_mm(obj: &DefaultDicomObject) -> Option<f64> {
    let element = obj.get(TAG_SLICE_THICKNESS)?;
    let text = element.value().to_str().ok()?;
    parse_slice_thickness(&text)
}

fn optional_display_text(obj: &DefaultDicomObject, tag: Tag) -> Option<String> {
    let element = obj.get(tag)?;
    let text = element.value().to_str().ok()?;
    // A backslash separates multiple values or marks bytes the codec could
    // not map; neither is a reliable single description.
    if text.contains('\\') || text.contains('\x1b') {
        return None;
    }
    // A dataset may declare several alphabets for other attributes while
    // this particular label uses only the default printable repertoire.
    let plain_ascii = text.bytes().all(|byte| (b' '..=b'~').contains(&byte));
    if !plain_ascii && !character_set_supported(obj) {
        return None;
    }
    let filtered: String = text.chars().filter(|c| !c.is_control()).collect();
    let trimmed = filtered.trim();
    if trimmed.is_empty() {
        return None;
    }
    let capped: String = trimmed.chars().take(MAX_SERIES_DESCRIPTION_CHARS).collect();
    let capped = capped.trim_end();
    (!capped.is_empty()).then(|| capped.to_string())
}

fn validate_header_dataset(obj: &DefaultDicomObject) -> Result<HeaderMeta, LoadError> {
    let common = validate_common(obj)?;
    let sop_instance_uid = required_uid(obj, TAG_SOP_INSTANCE_UID)?;
    let study_instance_uid = required_uid(obj, TAG_STUDY_INSTANCE_UID)?;
    let series_instance_uid = required_uid(obj, TAG_SERIES_INSTANCE_UID)?;
    let frame_of_reference_uid =
        optional_text(obj, TAG_FRAME_OF_REFERENCE_UID)?.filter(|value| !value.is_empty());

    let series_number = match obj.get(TAG_SERIES_NUMBER) {
        Some(element) => {
            let text = element.value().to_str().map_err(|_| LoadError::Corrupt)?;
            trim_text(&text).parse::<i64>().ok()
        }
        None => None,
    };
    let instance_number = optional_instance_number(obj);
    let study_date = optional_study_date(obj);
    let series_description = optional_display_text(obj, TAG_SERIES_DESCRIPTION);
    let slice_thickness_mm = optional_slice_thickness_mm(obj);

    let position_values = required_position(obj, TAG_IMAGE_POSITION_PATIENT, 3)?;
    let orientation_values = required_position(obj, TAG_IMAGE_ORIENTATION_PATIENT, 6)?;
    let position = [position_values[0], position_values[1], position_values[2]];
    let orientation = [
        orientation_values[0],
        orientation_values[1],
        orientation_values[2],
        orientation_values[3],
        orientation_values[4],
        orientation_values[5],
    ];

    Ok(HeaderMeta {
        sop_instance_uid,
        study_instance_uid,
        series_instance_uid,
        frame_of_reference_uid,
        series_number,
        study_date,
        series_stamp: optional_series_stamp(obj),
        series_description,
        protocol_name: optional_display_text(obj, TAG_PROTOCOL_NAME),
        slice_thickness_mm,
        instance_number,
        rows: common.rows,
        columns: common.columns,
        pixel_spacing: common.pixel_spacing,
        orientation,
        position,
    })
}

fn validate_dataset(obj: &DefaultDicomObject) -> Result<Image, LoadError> {
    let common = validate_common(obj)?;
    let instance_number = optional_instance_number(obj);
    let transfer_syntax = obj.meta().transfer_syntax().to_owned();
    let declared_compressed =
        transfer_syntax == JPEG_LOSSLESS_SV1_UID || transfer_syntax == JPEG_LS_LOSSLESS_UID;

    let pixel_element = obj.get(TAG_PIXEL_DATA).ok_or(LoadError::Corrupt)?;
    let hu = if let Some(fragments) = pixel_element.value().fragments() {
        if fragments.is_empty() {
            return Err(LoadError::Corrupt);
        }
        let total = fragments
            .iter()
            .try_fold(0usize, |sum, fragment| sum.checked_add(fragment.len()))
            .ok_or(LoadError::TooLarge)?;
        let mut stream = Vec::new();
        stream
            .try_reserve_exact(total)
            .map_err(|_| LoadError::TooLarge)?;
        for fragment in fragments {
            stream.extend_from_slice(fragment);
        }
        let codec = if transfer_syntax == JPEG_LS_LOSSLESS_UID {
            EncapsulatedCodec::JpegLs
        } else if transfer_syntax == JPEG_LOSSLESS_SV1_UID {
            EncapsulatedCodec::JpegLosslessSv1
        } else {
            sniff_encapsulated_codec(&stream)?
        };
        let mut hu = Vec::new();
        hu.try_reserve_exact(common.pixel_count)
            .map_err(|_| LoadError::TooLarge)?;
        {
            let mut push = |raw: u16| -> Result<(), LoadError> {
                let value = stored_to_hu(
                    raw,
                    common.bits_stored,
                    common.signed,
                    common.slope,
                    common.intercept,
                )
                .ok_or(LoadError::Corrupt)?;
                hu.push(value);
                Ok(())
            };
            match codec {
                EncapsulatedCodec::JpegLs => {
                    crate::jpeg_ls::decode(&stream, common.rows, common.columns, &mut push)?;
                }
                EncapsulatedCodec::JpegLosslessSv1 => {
                    crate::jpeg_lossless::decode(&stream, common.rows, common.columns, &mut push)?;
                }
            }
        }
        hu
    } else {
        if declared_compressed {
            return Err(LoadError::Corrupt);
        }
        match pixel_element.header().len.get() {
            Some(length) if length == common.expected_bytes_u32 => {}
            Some(_) => return Err(LoadError::Corrupt),
            None => return Err(LoadError::Unsupported),
        }

        match pixel_element.value() {
            Value::Primitive(PrimitiveValue::U16(words)) => {
                if words.len() != common.pixel_count {
                    return Err(LoadError::Corrupt);
                }
                convert_pixels(
                    words.iter().copied(),
                    common.pixel_count,
                    common.bits_stored,
                    common.signed,
                    common.slope,
                    common.intercept,
                )?
            }
            Value::Primitive(PrimitiveValue::U8(bytes)) => {
                if bytes.len() != common.expected_bytes {
                    return Err(LoadError::Corrupt);
                }
                convert_pixels(
                    bytes
                        .chunks_exact(2)
                        .map(|pair| u16::from_le_bytes([pair[0], pair[1]])),
                    common.pixel_count,
                    common.bits_stored,
                    common.signed,
                    common.slope,
                    common.intercept,
                )?
            }
            Value::Primitive(PrimitiveValue::Empty) => return Err(LoadError::Corrupt),
            _ => return Err(LoadError::Unsupported),
        }
    };

    Image::new(common.columns, common.rows, common.pixel_spacing, hu)
        .map(|image| image.with_instance_number(instance_number))
        .ok_or(LoadError::Corrupt)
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
    use crate::frame::{FrameState, WindowLevels, WindowSlot};
    use std::path::PathBuf;

    const IMPLEMENTATION_CLASS_UID: &str = "1.2.826.0.1.3680043.10.543.9.2";
    const SOP_INSTANCE_UID: &str = "1.2.826.0.1.3680043.10.543.9.1.1";

    struct TestDicom {
        rows: u16,
        columns: u16,
        pixel_spacing: String,
        modality: String,
        sop_class: String,
        transfer_syntax: String,
        meta_information_version: Vec<u8>,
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
        sop_instance_uid: String,
        study_instance_uid: String,
        series_instance_uid: String,
        series_number: Option<String>,
        study_date: Option<String>,
        series_description: Option<Vec<u8>>,
        protocol_name: Option<Vec<u8>>,
        specific_character_set: Option<String>,
        slice_thickness: Option<String>,
        instance_number: Option<String>,
        position: String,
        orientation: String,
        frame_of_reference_uid: Option<String>,
        /// Encapsulated codec forced by a test when the meta names an
        /// uncompressed transfer syntax.
        encapsulated_codec: Option<&'static str>,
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
                meta_information_version: vec![0, 1],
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
                sop_instance_uid: SOP_INSTANCE_UID.to_string(),
                study_instance_uid: "1.2.826.0.1.3680043.10.543.9".to_string(),
                series_instance_uid: "1.2.826.0.1.3680043.10.543.9.1".to_string(),
                series_number: Some("1".to_string()),
                study_date: Some("20240115".to_string()),
                series_description: Some(b"Chest CT".to_vec()),
                protocol_name: None,
                specific_character_set: None,
                slice_thickness: Some("5".to_string()),
                instance_number: Some("1".to_string()),
                position: "0\\0\\0".to_string(),
                orientation: "1\\0\\0\\0\\1\\0".to_string(),
                frame_of_reference_uid: Some("1.2.826.0.1.3680043.10.543.9.2".to_string()),
                encapsulated_codec: None,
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
            body.extend_from_slice(&elem_long(
                (0x0002, 0x0001),
                b"OB",
                &self.meta_information_version,
            ));
            body.extend_from_slice(&elem_ui((0x0002, 0x0002), self.sop_class.as_bytes()));
            body.extend_from_slice(&elem_ui((0x0002, 0x0003), self.sop_instance_uid.as_bytes()));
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
            if let Some(charset) = &self.specific_character_set {
                elements.push((
                    (0x0008, 0x0005),
                    elem_text((0x0008, 0x0005), b"CS", charset.as_bytes(), b' '),
                ));
            }
            elements.push((
                (0x0008, 0x0016),
                elem_ui((0x0008, 0x0016), self.sop_class.as_bytes()),
            ));
            elements.push((
                (0x0008, 0x0018),
                elem_ui((0x0008, 0x0018), self.sop_instance_uid.as_bytes()),
            ));
            if let Some(date) = &self.study_date {
                elements.push((
                    (0x0008, 0x0020),
                    elem_text((0x0008, 0x0020), b"DA", date.as_bytes(), b' '),
                ));
            }
            elements.push((
                (0x0008, 0x0060),
                elem_text((0x0008, 0x0060), b"CS", self.modality.as_bytes(), b' '),
            ));
            elements.push((
                (0x0008, 0x0021),
                elem_text((0x0008, 0x0021), b"DA", b"20240116", b' '),
            ));
            elements.push((
                (0x0008, 0x0031),
                elem_text((0x0008, 0x0031), b"TM", b"091207.42", b' '),
            ));
            if let Some(description) = &self.series_description {
                elements.push((
                    (0x0008, 0x103E),
                    elem_text((0x0008, 0x103E), b"LO", description, b' '),
                ));
            }
            if let Some(name) = &self.protocol_name {
                elements.push((
                    (0x0018, 0x1030),
                    elem_text((0x0018, 0x1030), b"LO", name, b' '),
                ));
            }
            if let Some(thickness) = &self.slice_thickness {
                elements.push((
                    (0x0018, 0x0050),
                    elem_text((0x0018, 0x0050), b"DS", thickness.as_bytes(), b' '),
                ));
            }
            elements.push((
                (0x0020, 0x000D),
                elem_ui((0x0020, 0x000D), self.study_instance_uid.as_bytes()),
            ));
            elements.push((
                (0x0020, 0x000E),
                elem_ui((0x0020, 0x000E), self.series_instance_uid.as_bytes()),
            ));
            if let Some(number) = &self.series_number {
                elements.push((
                    (0x0020, 0x0011),
                    elem_text((0x0020, 0x0011), b"IS", number.as_bytes(), b' '),
                ));
            }
            if let Some(number) = &self.instance_number {
                elements.push((
                    (0x0020, 0x0013),
                    elem_text((0x0020, 0x0013), b"IS", number.as_bytes(), b' '),
                ));
            }
            elements.push((
                (0x0020, 0x0032),
                elem_text((0x0020, 0x0032), b"DS", self.position.as_bytes(), b' '),
            ));
            elements.push((
                (0x0020, 0x0037),
                elem_text((0x0020, 0x0037), b"DS", self.orientation.as_bytes(), b' '),
            ));
            if let Some(uid) = &self.frame_of_reference_uid {
                elements.push(((0x0020, 0x0052), elem_ui((0x0020, 0x0052), uid.as_bytes())));
            }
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

            let encapsulated_codec = if self.transfer_syntax == JPEG_LOSSLESS_SV1_UID {
                Some(JPEG_LOSSLESS_SV1_UID)
            } else if self.transfer_syntax == JPEG_LS_LOSSLESS_UID {
                Some(JPEG_LS_LOSSLESS_UID)
            } else {
                self.encapsulated_codec
            };
            let pixel_element = if let Some(codec) = encapsulated_codec {
                encapsulated_pixel_data(&self.pixels, self.rows, self.columns, codec)
            } else {
                let mut pixel_bytes = Vec::with_capacity(self.pixels.len() * 2);
                for pixel in &self.pixels {
                    pixel_bytes.extend_from_slice(&pixel.to_le_bytes());
                }
                elem_long((0x7FE0, 0x0010), b"OW", &pixel_bytes)
            };
            elements.push(((0x7FE0, 0x0010), pixel_element));

            elements.sort_by_key(|(tag, _)| *tag);
            let mut out = Vec::new();
            for (_, bytes) in elements {
                out.extend_from_slice(&bytes);
            }
            if self.transfer_syntax == IMPLICIT_VR_LITTLE_ENDIAN_UID {
                explicit_to_implicit(&out)
            } else {
                out
            }
        }
    }

    #[derive(Default)]
    struct TestBitWriter {
        byte: u8,
        bits: u8,
        out: Vec<u8>,
    }

    impl TestBitWriter {
        fn write_bits(&mut self, value: u32, count: u8) {
            for shift in (0..count).rev() {
                let bit = ((value >> shift) & 1) as u8;
                self.byte = (self.byte << 1) | bit;
                self.bits += 1;
                if self.bits == 8 {
                    self.push_byte();
                }
            }
        }

        fn push_byte(&mut self) {
            self.out.push(self.byte);
            if self.byte == 0xFF {
                self.out.push(0x00);
            }
            self.byte = 0;
            self.bits = 0;
        }

        fn finish(mut self, out: &mut Vec<u8>) {
            if self.bits != 0 {
                let pad = 8 - self.bits;
                self.byte = (self.byte << pad) | ((1u16 << pad) - 1) as u8;
                self.push_byte();
            }
            out.extend_from_slice(&self.out);
        }
    }

    fn encode_jpeg_lossless(pixels: &[u16], rows: u16, columns: u16) -> Vec<u8> {
        let width = usize::from(columns);
        let height = usize::from(rows);
        let precision = 16u8;
        let mut out = vec![0xFF, 0xD8];

        let mut sof = Vec::new();
        sof.push(precision);
        sof.extend_from_slice(&rows.to_be_bytes());
        sof.extend_from_slice(&columns.to_be_bytes());
        sof.extend_from_slice(&[1, 0, 0x11, 0]);
        out.extend_from_slice(&[0xFF, 0xC3]);
        out.extend_from_slice(&((sof.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(&sof);

        let mut dht = vec![0x00];
        let mut counts = [0u8; 16];
        counts[4] = 17;
        dht.extend_from_slice(&counts);
        dht.extend(0u8..=16);
        out.extend_from_slice(&[0xFF, 0xC4]);
        out.extend_from_slice(&((dht.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(&dht);

        let sos = [1u8, 0, 0, 1, 0, 0];
        out.extend_from_slice(&[0xFF, 0xDA]);
        out.extend_from_slice(&((sos.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(&sos);

        let mut writer = TestBitWriter::default();
        for y in 0..height {
            for x in 0..width {
                let sample = i32::from(pixels[y * width + x]);
                let prediction = if x == 0 {
                    if y == 0 {
                        1i32 << (precision - 1)
                    } else {
                        i32::from(pixels[(y - 1) * width])
                    }
                } else {
                    i32::from(pixels[y * width + x - 1])
                };
                let raw = (sample - prediction) & 0xFFFF;
                if raw == 0x8000 {
                    writer.write_bits(16, 5);
                } else {
                    let difference = if raw > 0x7FFF { raw - 0x10000 } else { raw };
                    let magnitude = difference.unsigned_abs();
                    let category = if magnitude == 0 {
                        0u8
                    } else {
                        (32 - magnitude.leading_zeros()) as u8
                    };
                    writer.write_bits(u32::from(category), 5);
                    if category > 0 {
                        let amplitude = if difference < 0 {
                            difference + ((1i32 << category) - 1)
                        } else {
                            difference
                        };
                        writer.write_bits(amplitude as u32, category);
                    }
                }
            }
        }
        writer.finish(&mut out);
        out.extend_from_slice(&[0xFF, 0xD9]);
        out
    }

    fn encode_jpeg_ls(pixels: &[u16], rows: u16, columns: u16) -> Vec<u8> {
        let mut options = jpegls::EncodeOptions::default();
        options.precision = Some(16);
        let mut stream = Vec::new();
        jpegls::encode_with_options(
            pixels,
            u32::from(columns),
            u32::from(rows),
            &options,
            &mut stream,
        )
        .expect("encode JPEG-LS");
        stream
    }

    fn encapsulated_pixel_data(
        pixels: &[u16],
        rows: u16,
        columns: u16,
        transfer_syntax: &str,
    ) -> Vec<u8> {
        let mut jpeg = if transfer_syntax == JPEG_LS_LOSSLESS_UID {
            encode_jpeg_ls(pixels, rows, columns)
        } else {
            encode_jpeg_lossless(pixels, rows, columns)
        };
        if jpeg.len() % 2 == 1 {
            jpeg.push(0);
        }
        let mut value = Vec::new();
        value.extend_from_slice(&[0xFE, 0xFF, 0x00, 0xE0]);
        value.extend_from_slice(&0u32.to_le_bytes());
        value.extend_from_slice(&[0xFE, 0xFF, 0x00, 0xE0]);
        value.extend_from_slice(&(jpeg.len() as u32).to_le_bytes());
        value.extend_from_slice(&jpeg);
        value.extend_from_slice(&[0xFE, 0xFF, 0xDD, 0xE0]);
        value.extend_from_slice(&0u32.to_le_bytes());

        let mut element = Vec::new();
        element.extend_from_slice(&0x7FE0u16.to_le_bytes());
        element.extend_from_slice(&0x0010u16.to_le_bytes());
        element.extend_from_slice(b"OB");
        element.extend_from_slice(&[0, 0]);
        element.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        element.extend_from_slice(&value);
        element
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

    fn explicit_to_implicit(bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut pos = 0usize;
        while pos < bytes.len() {
            let vr = [bytes[pos + 4], bytes[pos + 5]];
            let (header_len, value_len, implicit_len) = if is_long_vr(vr) {
                let declared = u32::from_le_bytes(
                    bytes[pos + 8..pos + 12].try_into().expect("long VR length"),
                );
                if declared == u32::MAX {
                    // Encapsulated pixels are the last element and carry the
                    // undefined length plus item sequence up to the end.
                    (12usize, bytes.len() - (pos + 12), u32::MAX)
                } else {
                    (12usize, declared as usize, declared)
                }
            } else {
                let declared = u32::from(u16::from_le_bytes(
                    bytes[pos + 6..pos + 8].try_into().expect("short VR length"),
                ));
                (8usize, declared as usize, declared)
            };
            let value_start = pos + header_len;
            let value_end = value_start + value_len;
            out.extend_from_slice(&bytes[pos..pos + 4]);
            out.extend_from_slice(&implicit_len.to_le_bytes());
            out.extend_from_slice(&bytes[value_start..value_end]);
            pos = value_end;
        }
        out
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
        let defaults = WindowLevels::default();
        let two = defaults.level(WindowSlot::Two).values();
        let one = defaults.level(WindowSlot::One).values();
        assert!(frame.set_preset(WindowSlot::Two, two));
        assert_eq!(
            frame.pixels(),
            &[-1000.0, 40.0, 500.0].map(|value| two.window().gray(value))
        );
        assert!(!frame.set_preset(WindowSlot::Two, two));
        assert!(frame.set_preset(WindowSlot::One, one));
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
    fn rejects_multiframe_and_unsupported_compressed_syntax() {
        let mut multiframe = TestDicom::valid();
        multiframe.number_of_frames = Some("2".to_string());
        assert_eq!(
            parse_bytes(&multiframe.build()),
            Err(LoadError::Unsupported)
        );

        let mut compressed = TestDicom::valid();
        compressed.transfer_syntax = "1.2.840.10008.1.2.4.50".to_string();
        assert_eq!(
            parse_bytes(&compressed.build()),
            Err(LoadError::Unsupported)
        );
    }

    #[test]
    fn decodes_jpeg_lossless_sv1_encapsulated_pixels() {
        let mut dicom = TestDicom::valid();
        dicom.transfer_syntax = JPEG_LOSSLESS_SV1_UID.to_string();
        dicom.bits_stored = 12;
        dicom.high_bit = 11;
        dicom.pixels = vec![0, 24, 1064, 4095];
        let bytes = dicom.build();

        let header = parse_header_reader(bytes.as_slice()).expect("lossless header");
        assert_eq!(header.rows, 2);
        assert_eq!(header.columns, 2);

        let image = parse_bytes(&bytes).expect("lossless decode");
        assert_eq!(image.hu(), &[-1024.0, -1000.0, 40.0, 3071.0]);

        let path = temp_header_path("lossless");
        std::fs::write(&path, &bytes).unwrap();
        let loaded = load_path(&path).expect("load lossless file");
        assert_eq!(loaded.hu(), image.hu());
    }

    #[test]
    fn decodes_encapsulated_pixels_under_uncompressed_meta() {
        for codec in [JPEG_LS_LOSSLESS_UID, JPEG_LOSSLESS_SV1_UID] {
            let mut dicom = TestDicom::valid();
            dicom.transfer_syntax = IMPLICIT_VR_LITTLE_ENDIAN_UID.to_string();
            dicom.encapsulated_codec = Some(codec);
            dicom.bits_stored = 12;
            dicom.high_bit = 11;
            dicom.pixels = vec![0, 24, 1064, 4095];
            let bytes = dicom.build();

            let header = parse_header_reader(bytes.as_slice()).expect("stale meta header");
            assert_eq!((header.rows, header.columns), (2, 2));

            let image = parse_bytes(&bytes).expect("stale meta decode");
            assert_eq!(image.hu(), &[-1024.0, -1000.0, 40.0, 3071.0]);
        }
    }

    #[test]
    fn decodes_jpeg_ls_lossless_encapsulated_pixels() {
        let mut dicom = TestDicom::valid();
        dicom.transfer_syntax = JPEG_LS_LOSSLESS_UID.to_string();
        dicom.bits_stored = 12;
        dicom.high_bit = 11;
        dicom.pixels = vec![0, 24, 1064, 4095];
        let bytes = dicom.build();

        let header = parse_header_reader(bytes.as_slice()).expect("jpeg-ls header");
        assert_eq!(header.rows, 2);
        assert_eq!(header.columns, 2);

        let image = parse_bytes(&bytes).expect("jpeg-ls decode");
        assert_eq!(image.hu(), &[-1024.0, -1000.0, 40.0, 3071.0]);

        let path = temp_header_path("jpeg-ls");
        std::fs::write(&path, &bytes).unwrap();
        let loaded = load_path(&path).expect("load jpeg-ls file");
        assert_eq!(loaded.hu(), image.hu());
    }

    #[test]
    fn accepts_implicit_vr_little_endian() {
        let mut dicom = TestDicom::valid();
        dicom.transfer_syntax = IMPLICIT_VR_LITTLE_ENDIAN_UID.to_string();
        let bytes = dicom.build();
        let header = parse_header_reader(bytes.as_slice()).expect("implicit header");
        assert_eq!(header.rows, 2);
        assert_eq!(header.columns, 2);
        assert_eq!(header.pixel_spacing, [1.0, 1.0]);
        let path = temp_header_path("implicit");
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(
            load_header(&path)
                .expect("load implicit header")
                .series_number,
            Some(1)
        );
        let _ = std::fs::remove_file(&path);
        assert_eq!(parse_valid(&dicom).hu(), &[-1000.0, 40.0, 500.0, 1024.0]);
    }

    #[test]
    fn normalizes_nonstandard_file_meta_version_length() {
        let mut dicom = TestDicom::valid();
        dicom.meta_information_version = b"0 1\0".to_vec();
        let bytes = dicom.build();
        let header = parse_header_reader(bytes.as_slice()).expect("normalized header");
        assert_eq!(header.series_description.as_deref(), Some("Chest CT"));
        let path = temp_header_path("meta-version");
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(load_header(&path).expect("load normalized header").rows, 2);
        let _ = std::fs::remove_file(&path);
        assert_eq!(parse_valid(&dicom).hu(), &[-1000.0, 40.0, 500.0, 1024.0]);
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

    fn temp_header_path(name: &str) -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "kddv-native-n04-{name}-{}-{id}.dcm",
            std::process::id()
        ))
    }

    #[test]
    fn header_reads_metadata_without_reading_pixel_bytes() {
        let mut dicom = TestDicom::valid();
        dicom.series_number = Some("7".to_string());
        dicom.position = "1\\2\\3".to_string();
        dicom.orientation = "0\\1\\0\\0.8\\0\\0.6".to_string();
        let full = dicom.build();
        let pixel_value_bytes = dicom.pixels.len() * 2;
        let header_only = &full[..full.len() - pixel_value_bytes];
        let path = temp_header_path("header-only");
        std::fs::write(&path, header_only).unwrap();

        let header = load_header(&path).expect("header must not need PixelData value");
        assert_eq!(header.sop_instance_uid, dicom.sop_instance_uid);
        assert_eq!(header.study_instance_uid, dicom.study_instance_uid);
        assert_eq!(header.series_instance_uid, dicom.series_instance_uid);
        assert_eq!(header.series_number, Some(7));
        assert_eq!(header.study_date.as_deref(), Some("20240115"));
        assert_eq!(header.series_stamp.as_deref(), Some("16.01.2024 09:12:07"));
        assert_eq!(header.series_description.as_deref(), Some("Chest CT"));
        assert_eq!(header.slice_thickness_mm, Some(5.0));
        assert_eq!(header.rows, 2);
        assert_eq!(header.columns, 2);
        assert_eq!(header.pixel_spacing, [1.0, 1.0]);
        assert_eq!(header.position, [1.0, 2.0, 3.0]);
        assert_eq!(header.orientation, [0.0, 1.0, 0.0, 0.8, 0.0, 0.6]);
        assert!(header.frame_of_reference_uid.is_some());

        // The full N03 decoder still requires and validates the pixel value.
        assert_eq!(load_path(&path).err(), Some(LoadError::Corrupt));
        let _ = std::fs::remove_file(&path);

        let full_path = temp_header_path("full");
        std::fs::write(&full_path, &full).unwrap();
        let full_header = load_header(&full_path).expect("full file header");
        assert_eq!(full_header.sop_instance_uid, dicom.sop_instance_uid);
        assert!(load_path(&full_path).is_ok());
        let _ = std::fs::remove_file(&full_path);
    }

    #[test]
    fn header_rejects_missing_uids_bad_geometry_and_unsupported_objects() {
        let mut empty_sop = TestDicom::valid();
        empty_sop.sop_instance_uid.clear();
        assert_eq!(parse_header_error(&empty_sop), Err(LoadError::Corrupt));

        let mut empty_study = TestDicom::valid();
        empty_study.study_instance_uid.clear();
        assert_eq!(parse_header_error(&empty_study), Err(LoadError::Corrupt));

        let mut nan_position = TestDicom::valid();
        nan_position.position = "0\\NaN\\0".to_string();
        assert_eq!(parse_header_error(&nan_position), Err(LoadError::Corrupt));

        let mut short_orientation = TestDicom::valid();
        short_orientation.orientation = "1\\0\\0".to_string();
        assert_eq!(
            parse_header_error(&short_orientation),
            Err(LoadError::Corrupt)
        );

        let mut bad_number = TestDicom::valid();
        bad_number.series_number = Some("not-a-number".to_string());
        let header = parse_header_ok(&bad_number);
        assert_eq!(header.series_number, None);

        let mut missing_number = TestDicom::valid();
        missing_number.series_number = None;
        assert_eq!(parse_header_ok(&missing_number).series_number, None);

        let mut missing_for = TestDicom::valid();
        missing_for.frame_of_reference_uid = None;
        assert_eq!(parse_header_ok(&missing_for).frame_of_reference_uid, None);

        let mut dicomdir = TestDicom::valid();
        dicomdir.sop_class = "1.2.840.10008.1.3.10".to_string();
        assert_eq!(parse_header_error(&dicomdir), Err(LoadError::Unsupported));
    }

    fn parse_header_error(dicom: &TestDicom) -> Result<HeaderMeta, LoadError> {
        let bytes = dicom.build();
        let path = temp_header_path("parse-error");
        std::fs::write(&path, &bytes).unwrap();
        let result = load_header(&path);
        let _ = std::fs::remove_file(&path);
        result
    }

    fn parse_header_ok(dicom: &TestDicom) -> HeaderMeta {
        parse_header_error(dicom).expect("header must parse")
    }

    #[test]
    fn header_rejects_non_dicom_and_file_over_limit() {
        let path = temp_header_path("non-dicom");
        std::fs::write(&path, b"not DICOM").unwrap();
        assert_eq!(load_header(&path), Err(LoadError::Unsupported));
        let _ = std::fs::remove_file(&path);

        let path = temp_header_path("limit");
        {
            let file = File::create(&path).expect("create sparse temp file");
            file.set_len(MAX_FILE_BYTES + 1)
                .expect("set sparse file length");
        }
        assert_eq!(load_header(&path), Err(LoadError::TooLarge));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn metadata_optional_fields_are_empty_without_rejecting_frame() {
        let mut dicom = TestDicom::valid();
        dicom.study_date = None;
        dicom.series_description = None;
        dicom.slice_thickness = None;
        let header = parse_header_ok(&dicom);
        assert_eq!(header.study_date, None);
        assert_eq!(header.series_description, None);
        assert_eq!(header.slice_thickness_mm, None);
        assert_eq!(parse_valid(&dicom).hu(), &[-1000.0, 40.0, 500.0, 1024.0]);
    }

    #[test]
    fn series_clock_validates_precision_and_ranges() {
        assert_eq!(series_clock("0912").as_deref(), Some("09:12"));
        assert_eq!(series_clock("00").as_deref(), Some("00 ч"));
        for invalid in [
            "",
            "240000",
            "1260",
            "120061",
            "1200.1",
            "120000.",
            "113012.1234567",
            "12:30",
            "1234\\1235",
        ] {
            assert!(series_clock(invalid).is_none());
        }
    }

    #[test]
    fn study_date_and_slice_thickness_accept_only_valid_values() {
        for (raw, expected) in [
            ("20240115", Some("20240115")),
            (" 20240229 ", Some("20240229")),
            ("", None),
            ("20230229", None),
            ("20241301", None),
            ("20240000", None),
            ("2024-01-15", None),
            ("not-a-date", None),
            ("202401150", None),
            ("00000101", None),
        ] {
            let mut dicom = TestDicom::valid();
            dicom.study_date = Some(raw.to_string());
            assert_eq!(parse_header_ok(&dicom).study_date.as_deref(), expected);
            assert!(parse_bytes(&dicom.build()).is_ok());
        }

        for (raw, expected) in [
            ("0.5", Some(0.5)),
            ("5", Some(5.0)),
            (" 2.5 ", Some(2.5)),
            ("1e0", Some(1.0)),
            ("0", None),
            ("-2", None),
            ("NaN", None),
            ("inf", None),
            ("1\\2", None),
            ("", None),
            ("abc", None),
        ] {
            let mut dicom = TestDicom::valid();
            dicom.slice_thickness = Some(raw.to_string());
            assert_eq!(parse_header_ok(&dicom).slice_thickness_mm, expected);
            assert!(parse_bytes(&dicom.build()).is_ok());
        }
    }

    #[test]
    fn series_description_respects_character_set_and_invalid_encoding() {
        let mut utf8 = TestDicom::valid();
        utf8.specific_character_set = Some("ISO_IR 192".to_string());
        utf8.series_description = Some("Грудь".as_bytes().to_vec());
        utf8.protocol_name = Some("  КТ\n  ".as_bytes().to_vec());
        let header = parse_header_ok(&utf8);
        assert_eq!(header.series_description.as_deref(), Some("Грудь"));
        assert_eq!(header.protocol_name.as_deref(), Some("КТ"));
        assert_eq!(header.study_date.as_deref(), Some("20240115"));
        assert_eq!(header.slice_thickness_mm, Some(5.0));
        assert!(parse_bytes(&utf8.build()).is_ok());

        let mut latin = TestDicom::valid();
        latin.specific_character_set = Some("ISO_IR 100".to_string());
        latin.series_description = Some(b"K\xf6ln".to_vec());
        assert_eq!(
            parse_header_ok(&latin).series_description.as_deref(),
            Some("Köln")
        );

        let mut unknown = TestDicom::valid();
        unknown.specific_character_set = Some("ISO_IR 999".to_string());
        unknown.series_description = Some(b"Chest".to_vec());
        let header = parse_header_ok(&unknown);
        assert_eq!(header.series_description.as_deref(), Some("Chest"));
        assert_eq!(header.study_date.as_deref(), Some("20240115"));
        assert!(parse_bytes(&unknown.build()).is_ok());

        let mut multi = TestDicom::valid();
        multi.specific_character_set = Some("ISO_IR 100\\ISO_IR 192".to_string());
        multi.series_description = Some(b"Chest".to_vec());
        assert_eq!(
            parse_header_ok(&multi).series_description.as_deref(),
            Some("Chest")
        );
        assert!(parse_bytes(&multi.build()).is_ok());

        let mut invalid_utf8 = TestDicom::valid();
        invalid_utf8.specific_character_set = Some("ISO_IR 192".to_string());
        invalid_utf8.series_description = Some(b"Chest\xff".to_vec());
        assert_eq!(parse_header_ok(&invalid_utf8).series_description, None);
        assert!(parse_bytes(&invalid_utf8.build()).is_ok());
        assert_eq!(parse_valid(&invalid_utf8).hu()[0], -1000.0);
    }

    #[test]
    fn ascii_labels_do_not_require_a_single_dataset_character_set() {
        for charset in ["ISO 2022 IR 6\\ISO 2022 IR 144", "ISO_IR 999"] {
            let mut dicom = TestDicom::valid();
            dicom.specific_character_set = Some(charset.into());
            dicom.series_description = Some(b"Test A 2,0".to_vec());
            dicom.protocol_name = Some(b"Test protocol".to_vec());
            let bytes = dicom.build();
            let header = parse_header_reader(bytes.as_slice()).unwrap();
            assert_eq!(header.series_description.as_deref(), Some("Test A 2,0"));
            assert_eq!(header.protocol_name.as_deref(), Some("Test protocol"));

            for invalid in [b"A\x1b-B".as_slice(), b"A\\B", b"A\xffB"] {
                dicom.series_description = Some(invalid.to_vec());
                assert_eq!(parse_header_ok(&dicom).series_description, None);
            }
        }
    }

    #[test]
    fn series_description_sanitizes_controls_and_caps_length() {
        let mut control = TestDicom::valid();
        control.series_description = Some(b"  Chest\x07\n CT\t ".to_vec());
        assert_eq!(
            parse_header_ok(&control).series_description.as_deref(),
            Some("Chest CT")
        );

        let mut whitespace = TestDicom::valid();
        whitespace.series_description = Some(b" \t\n ".to_vec());
        assert_eq!(parse_header_ok(&whitespace).series_description, None);

        let mut multi_value = TestDicom::valid();
        multi_value.series_description = Some(b"Arterial\\Venous".to_vec());
        assert_eq!(parse_header_ok(&multi_value).series_description, None);

        let mut long = TestDicom::valid();
        long.specific_character_set = Some("ISO_IR 192".to_string());
        long.series_description = Some("Ж".repeat(100).into_bytes());
        let description = parse_header_ok(&long)
            .series_description
            .expect("capped description");
        assert_eq!(description.chars().count(), MAX_SERIES_DESCRIPTION_CHARS);
        assert!(description.chars().all(|c| c == 'Ж'));
    }

    #[test]
    fn index_directory_ignores_names_and_instance_numbers_for_geometry_order() {
        let dir = temp_header_path("index-order");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let entries = [
            ("z-last.dcm", "3", "0\\0\\1"),
            ("a-first.dcm", "1", "0\\0\\3"),
            ("m-middle.dcm", "2", "0\\0\\2"),
        ];
        for (name, instance_number, position) in entries {
            let mut dicom = TestDicom::valid();
            dicom.sop_instance_uid = format!("1.2.826.0.1.3680043.10.543.9.1.{instance_number}");
            dicom.instance_number = Some(instance_number.to_string());
            dicom.position = position.to_string();
            std::fs::write(dir.join(name), dicom.build()).unwrap();
        }
        let catalog = crate::series::index_directory(&dir).expect("index generated files");
        assert_eq!(catalog.skipped, 0);
        assert_eq!(catalog.series.len(), 1);
        assert_eq!(catalog.series[0].frames.len(), 3);
        let projections: Vec<f64> = catalog.series[0]
            .frames
            .iter()
            .map(|frame| frame.projection_mm)
            .collect();
        assert_eq!(projections, vec![1.0, 2.0, 3.0]);
        // Files with positions 1, 2, 3 were named z-last, m-middle, a-first.
        let names: Vec<String> = catalog.series[0]
            .frames
            .iter()
            .map(|frame| {
                frame
                    .path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(names, vec!["z-last.dcm", "m-middle.dcm", "a-first.dcm"]);
        let instance_numbers: Vec<Option<i64>> = catalog.series[0]
            .frames
            .iter()
            .map(|frame| frame.instance_number)
            .collect();
        assert_eq!(instance_numbers, vec![Some(3), Some(2), Some(1)]);
        let _ = std::fs::remove_dir_all(&dir);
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

    #[test]
    fn instance_number_parser_accepts_spaces_sign_zero_and_rejects_invalid() {
        assert_eq!(parse_instance_number("205"), Some(205));
        assert_eq!(parse_instance_number(" 205 "), Some(205));
        assert_eq!(parse_instance_number("+7"), Some(7));
        assert_eq!(parse_instance_number("-3"), Some(-3));
        assert_eq!(parse_instance_number("0"), Some(0));
        assert_eq!(parse_instance_number("+0"), Some(0));
        assert_eq!(parse_instance_number("-0"), Some(0));
        assert_eq!(parse_instance_number("\0 42 \0"), Some(42));
        assert_eq!(parse_instance_number("9223372036854775807"), Some(i64::MAX));
        assert_eq!(
            parse_instance_number("-9223372036854775808"),
            Some(i64::MIN)
        );
        for bad in [
            "",
            "   ",
            "1\\2",
            "abc",
            "12.5",
            "1 2",
            "+",
            "-",
            "--1",
            "++1",
            "9223372036854775808",
            "-9223372036854775809",
        ] {
            assert_eq!(parse_instance_number(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn instance_number_is_optional_and_never_fails_header_or_frame() {
        for (raw, expected) in [
            (None, None),
            (Some(""), None),
            (Some(" 205 "), Some(205)),
            (Some("+7"), Some(7)),
            (Some("-0"), Some(0)),
            (Some("-3"), Some(-3)),
            (Some("1\\2"), None),
            (Some("bad"), None),
            (Some("999999999999999999999999"), None),
        ] {
            let mut dicom = TestDicom::valid();
            dicom.instance_number = raw.map(str::to_string);
            let header = parse_header_ok(&dicom);
            let image = parse_valid(&dicom);
            assert_eq!(header.instance_number, expected, "{raw:?}");
            assert_eq!(image.instance_number(), expected, "{raw:?}");
        }
    }
}
