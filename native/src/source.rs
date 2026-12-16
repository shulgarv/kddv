//! Frame sources shared by ordinary files and ZIP archive entries.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZipMethod {
    Stored,
    Deflate,
}

/// Metadata needed to read one DICOM entry from a ZIP archive without
/// touching the rest of the archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZipEntryRef {
    pub archive: PathBuf,
    /// Index in the central directory; together with `name` it gives a
    /// deterministic order for equal normalized names.
    pub index: usize,
    /// Normalized entry name (`\` is treated as `/`), used as the frame's
    /// sort key and as the frame path for deterministic ordering.
    pub name: PathBuf,
    pub method: ZipMethod,
    pub data_offset: u64,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub crc32: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameSource {
    File(PathBuf),
    Zip(ZipEntryRef),
}
