//! Read-only ZIP archive access without extracting entries to disk.
//!
//! The central directory is parsed into small entry descriptors. DICOM
//! headers and frames are then streamed from the archive file on demand;
//! only the central directory descriptors and one entry buffer are kept in
//! memory.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::cancel::CancelFlag;
use crate::dicom::{self, HeaderMeta, LoadError, MAX_FILE_BYTES};
use crate::series::{self, Catalog};
use crate::source::{FrameSource, SourceBudget, ZipEntryRef, ZipMethod};

pub const MAX_ENTRIES: usize = 100_000;
pub const MAX_ENTRY_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: u64 = 8 * 1024 * 1024 * 1024;

const EOCD_SIG: u32 = 0x0605_4b50;
const ZIP64_EOCD_SIG: u32 = 0x0606_4b50;
const ZIP64_LOCATOR_SIG: u32 = 0x0706_4b50;
const CENTRAL_SIG: u32 = 0x0201_4b50;
const LOCAL_SIG: u32 = 0x0403_4b50;

const FLAG_ENCRYPTED: u16 = 0x0001;
const FLAG_DATA_DESCRIPTOR: u16 = 0x0008;
const FLAG_UTF8: u16 = 0x0800;
const FLAG_STRONG_ENCRYPTION: u16 = 0x0040;
const FLAG_CENTRAL_ENCRYPTION: u16 = 0x2000;

const METHOD_STORED: u16 = 0;
const METHOD_DEFLATE: u16 = 8;
const METHOD_AES: u16 = 99;

const ZIP64_EXTRA_ID: u16 = 0x0001;
const AES_EXTRA_ID: u16 = 0x9901;

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes([
        bytes[at],
        bytes[at + 1],
        bytes[at + 2],
        bytes[at + 3],
        bytes[at + 4],
        bytes[at + 5],
        bytes[at + 6],
        bytes[at + 7],
    ])
}

fn read_exact_at<R: Read + Seek>(
    reader: &mut R,
    offset: u64,
    buffer: &mut [u8],
) -> Result<(), LoadError> {
    reader
        .seek(SeekFrom::Start(offset))
        .map_err(|_| LoadError::Io)?;
    reader.read_exact(buffer).map_err(|_| LoadError::Corrupt)
}

/// Read an entry name as UTF-8. Names flagged as UTF-8 must be valid; older
/// archives without that flag are accepted when they contain UTF-8 too, and
/// otherwise decoded lossily (their bytes cannot affect DICOM parsing).
fn decode_name(bytes: &[u8], flags: u16) -> Result<String, LoadError> {
    match std::str::from_utf8(bytes) {
        Ok(name) => Ok(name.to_string()),
        Err(_) if flags & FLAG_UTF8 != 0 => Err(LoadError::Corrupt),
        Err(_) => Ok(String::from_utf8_lossy(bytes).into_owned()),
    }
}

struct ExtraFields {
    zip64_uncompressed: Option<u64>,
    zip64_compressed: Option<u64>,
    zip64_offset: Option<u64>,
    zip64_disk: Option<u32>,
    aes: bool,
}

fn parse_extra(
    extra: &[u8],
    need_uncompressed: bool,
    need_compressed: bool,
    need_offset: bool,
    need_disk: bool,
) -> Result<ExtraFields, LoadError> {
    let mut fields = ExtraFields {
        zip64_uncompressed: None,
        zip64_compressed: None,
        zip64_offset: None,
        zip64_disk: None,
        aes: false,
    };
    let needed = need_uncompressed || need_compressed || need_offset || need_disk;
    let mut pos = 0usize;
    while pos + 4 <= extra.len() {
        let id = u16_at(extra, pos);
        let len = usize::from(u16_at(extra, pos + 2));
        let start = pos + 4;
        let end = start.checked_add(len).ok_or(LoadError::Corrupt)?;
        if end > extra.len() {
            return Err(LoadError::Corrupt);
        }
        let data = &extra[start..end];
        if id == AES_EXTRA_ID {
            fields.aes = true;
        }
        if id == ZIP64_EXTRA_ID && needed {
            let mut at = 0usize;
            if need_uncompressed {
                if data.len() < at + 8 {
                    return Err(LoadError::Corrupt);
                }
                fields.zip64_uncompressed = Some(u64_at(data, at));
                at += 8;
            }
            if need_compressed {
                if data.len() < at + 8 {
                    return Err(LoadError::Corrupt);
                }
                fields.zip64_compressed = Some(u64_at(data, at));
                at += 8;
            }
            if need_offset {
                if data.len() < at + 8 {
                    return Err(LoadError::Corrupt);
                }
                fields.zip64_offset = Some(u64_at(data, at));
                at += 8;
            }
            if need_disk {
                if data.len() < at + 4 {
                    return Err(LoadError::Corrupt);
                }
                fields.zip64_disk = Some(u32_at(data, at));
            }
        }
        pos = end;
    }
    if pos != extra.len() {
        return Err(LoadError::Corrupt);
    }
    Ok(fields)
}

/// Filter rules match the browser importer. Rejected entries are not
/// candidates and never count as skipped. Backslashes are path separators.
pub(crate) fn is_candidate_entry(name: &str, directory: bool) -> bool {
    if directory {
        return false;
    }
    let normalized = name.replace('\\', "/");
    if normalized.is_empty() || normalized.ends_with('/') {
        return false;
    }
    if normalized.starts_with("__MACOSX/") || normalized.contains("/__MACOSX/") {
        return false;
    }
    if normalized == ".DS_Store" || normalized.ends_with("/.DS_Store") {
        return false;
    }
    if normalized.starts_with("._") || normalized.contains("/._") {
        return false;
    }
    let base = normalized.rsplit('/').next().unwrap_or(&normalized);
    if base.eq_ignore_ascii_case("info.famed") {
        return false;
    }
    let lower = base.to_ascii_lowercase();
    const IGNORED_EXTENSIONS: &[&str] = &[
        ".txt", ".md", ".pdf", ".xml", ".json", ".html", ".htm", ".exe", ".dll", ".bat", ".cmd",
        ".sh", ".ini", ".inf", ".jpg", ".jpeg", ".png", ".gif", ".bmp", ".zip",
    ];
    if IGNORED_EXTENSIONS
        .iter()
        .any(|extension| lower.ends_with(extension))
    {
        return false;
    }
    true
}

fn normalize_name(name: &str) -> String {
    name.replace('\\', "/")
}

struct Candidate {
    index: usize,
    normalized: String,
    method: u16,
    crc32: u32,
    compressed_size: u64,
    uncompressed_size: u64,
    local_offset: u64,
}

fn unsupported_encryption(flags: u16, method: u16, extra: &ExtraFields) -> bool {
    flags & FLAG_ENCRYPTED != 0
        || flags & FLAG_STRONG_ENCRYPTION != 0
        || flags & FLAG_CENTRAL_ENCRYPTION != 0
        || method == METHOD_AES
        || extra.aes
}

struct Eocd {
    entries_total: u64,
    cd_size: u64,
    cd_offset: u64,
    directory_limit: u64,
}

fn read_eocd<R: Read + Seek>(reader: &mut R, file_len: u64) -> Result<Eocd, LoadError> {
    if file_len < 22 {
        return Err(LoadError::Corrupt);
    }
    let tail_len = file_len.min(22 + u64::from(u16::MAX)) as usize;
    let tail_start = file_len - tail_len as u64;
    let mut tail = vec![0u8; tail_len];
    read_exact_at(reader, tail_start, &mut tail)?;
    let mut found = None;
    for pos in (0..=tail_len - 22).rev() {
        if u32_at(&tail, pos) != EOCD_SIG {
            continue;
        }
        let comment_len = usize::from(u16_at(&tail, pos + 20));
        if pos + 22 + comment_len == tail_len {
            found = Some(pos);
            break;
        }
    }
    let pos = found.ok_or(LoadError::Corrupt)?;
    let eocd_offset = tail_start + pos as u64;
    let disk_number = u16_at(&tail, pos + 4);
    let cd_disk = u16_at(&tail, pos + 6);
    let entries_disk = u16_at(&tail, pos + 8);
    let entries_total = u16_at(&tail, pos + 10);
    let cd_size = u32_at(&tail, pos + 12);
    let cd_offset = u32_at(&tail, pos + 16);

    let needs_zip64 = entries_disk == u16::MAX
        || entries_total == u16::MAX
        || cd_size == u32::MAX
        || cd_offset == u32::MAX;

    if needs_zip64 {
        if eocd_offset < 20 {
            return Err(LoadError::Corrupt);
        }
        let locator_offset = eocd_offset - 20;
        let mut locator = [0u8; 20];
        read_exact_at(reader, locator_offset, &mut locator)?;
        if u32_at(&locator, 0) != ZIP64_LOCATOR_SIG {
            return Err(LoadError::Corrupt);
        }
        let zip64_disk = u32_at(&locator, 4);
        let zip64_offset = u64_at(&locator, 8);
        let total_disks = u32_at(&locator, 16);
        if zip64_disk != 0 || total_disks > 1 {
            return Err(LoadError::Unsupported);
        }
        if zip64_offset > file_len.saturating_sub(56) {
            return Err(LoadError::Corrupt);
        }
        let mut record = [0u8; 56];
        read_exact_at(reader, zip64_offset, &mut record)?;
        if u32_at(&record, 0) != ZIP64_EOCD_SIG {
            return Err(LoadError::Corrupt);
        }
        let record_size = u64_at(&record, 4);
        if record_size < 44 {
            return Err(LoadError::Corrupt);
        }
        let record_end = zip64_offset
            .checked_add(12)
            .and_then(|value| value.checked_add(record_size))
            .ok_or(LoadError::Corrupt)?;
        if record_end > file_len || record_end > locator_offset {
            return Err(LoadError::Corrupt);
        }
        let disk_number64 = u32_at(&record, 16);
        let cd_disk64 = u32_at(&record, 20);
        if disk_number64 != 0 || cd_disk64 != 0 {
            return Err(LoadError::Unsupported);
        }
        let entries_disk64 = u64_at(&record, 24);
        let entries_total64 = u64_at(&record, 32);
        let cd_size64 = u64_at(&record, 40);
        let cd_offset64 = u64_at(&record, 48);
        if entries_disk64 != entries_total64 {
            return Err(LoadError::Corrupt);
        }
        if entries_disk != u16::MAX && u64::from(entries_disk) != entries_disk64 {
            return Err(LoadError::Corrupt);
        }
        if entries_total != u16::MAX && u64::from(entries_total) != entries_total64 {
            return Err(LoadError::Corrupt);
        }
        if cd_size != u32::MAX && u64::from(cd_size) != cd_size64 {
            return Err(LoadError::Corrupt);
        }
        if cd_offset != u32::MAX && u64::from(cd_offset) != cd_offset64 {
            return Err(LoadError::Corrupt);
        }
        let cd_end = cd_offset64
            .checked_add(cd_size64)
            .ok_or(LoadError::Corrupt)?;
        if cd_end > zip64_offset {
            return Err(LoadError::Corrupt);
        }
        return Ok(Eocd {
            entries_total: entries_total64,
            cd_size: cd_size64,
            cd_offset: cd_offset64,
            directory_limit: zip64_offset,
        });
    }

    if disk_number != 0 || cd_disk != 0 {
        return Err(LoadError::Unsupported);
    }
    if entries_disk != entries_total {
        return Err(LoadError::Corrupt);
    }
    let cd_end = u64::from(cd_offset)
        .checked_add(u64::from(cd_size))
        .ok_or(LoadError::Corrupt)?;
    if cd_end > eocd_offset {
        return Err(LoadError::Corrupt);
    }
    Ok(Eocd {
        entries_total: u64::from(entries_total),
        cd_size: u64::from(cd_size),
        cd_offset: u64::from(cd_offset),
        directory_limit: eocd_offset,
    })
}

fn parse_archive_with_cancel<R: Read + Seek>(
    reader: &mut R,
    archive: &Path,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<Vec<ZipEntryRef>>, LoadError> {
    parse_archive_with_budget(reader, archive, cancelled, None)
}

fn parse_archive_with_budget<R: Read + Seek>(
    reader: &mut R,
    archive: &Path,
    cancelled: &dyn Fn() -> bool,
    mut budget: Option<&mut SourceBudget>,
) -> Result<Option<Vec<ZipEntryRef>>, LoadError> {
    if cancelled() {
        return Ok(None);
    }
    let file_len = reader.seek(SeekFrom::End(0)).map_err(|_| LoadError::Io)?;
    let eocd = read_eocd(reader, file_len)?;
    if eocd.entries_total > MAX_ENTRIES as u64 {
        return Err(LoadError::TooLarge);
    }
    let cd_end = eocd
        .cd_offset
        .checked_add(eocd.cd_size)
        .ok_or(LoadError::Corrupt)?;
    if cd_end > eocd.directory_limit || cd_end > file_len {
        return Err(LoadError::Corrupt);
    }

    let entry_count = usize::try_from(eocd.entries_total).map_err(|_| LoadError::TooLarge)?;
    if let Some(accounting) = budget.as_deref_mut() {
        if !accounting.try_reserve(entry_count, 0) {
            return Err(LoadError::TooLarge);
        }
    }
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut pos = eocd.cd_offset;
    let mut total_uncompressed = 0u64;

    for index in 0..entry_count {
        if cancelled() {
            return Ok(None);
        }
        let fixed_end = pos.checked_add(46).ok_or(LoadError::Corrupt)?;
        if fixed_end > cd_end {
            return Err(LoadError::Corrupt);
        }
        let mut fixed = [0u8; 46];
        read_exact_at(reader, pos, &mut fixed)?;
        if u32_at(&fixed, 0) != CENTRAL_SIG {
            return Err(LoadError::Corrupt);
        }
        let flags = u16_at(&fixed, 8);
        let method = u16_at(&fixed, 10);
        let crc32 = u32_at(&fixed, 16);
        let compressed32 = u32_at(&fixed, 20);
        let uncompressed32 = u32_at(&fixed, 24);
        let name_len = usize::from(u16_at(&fixed, 28));
        let extra_len = usize::from(u16_at(&fixed, 30));
        let comment_len = usize::from(u16_at(&fixed, 32));
        let disk_start = u16_at(&fixed, 34);
        let external_attrs = u32_at(&fixed, 38);
        let local_offset32 = u32_at(&fixed, 42);

        let name_end = fixed_end
            .checked_add(name_len as u64)
            .ok_or(LoadError::Corrupt)?;
        let extra_end = name_end
            .checked_add(extra_len as u64)
            .ok_or(LoadError::Corrupt)?;
        let entry_end = extra_end
            .checked_add(comment_len as u64)
            .ok_or(LoadError::Corrupt)?;
        if entry_end > cd_end {
            return Err(LoadError::Corrupt);
        }
        let mut name_bytes = vec![0u8; name_len];
        if name_len > 0 {
            read_exact_at(reader, fixed_end, &mut name_bytes)?;
        }
        let mut extra_bytes = vec![0u8; extra_len];
        if extra_len > 0 {
            read_exact_at(reader, name_end, &mut extra_bytes)?;
        }
        pos = entry_end;

        let decoded_name = decode_name(&name_bytes, flags)?;
        let normalized = normalize_name(&decoded_name);
        let unix_mode = (external_attrs >> 16) & 0o170000;
        let directory =
            normalized.ends_with('/') || decoded_name.ends_with('\\') || unix_mode == 0o040000;
        if !is_candidate_entry(&normalized, directory) {
            continue;
        }

        let need_uncomp = uncompressed32 == u32::MAX;
        let need_comp = compressed32 == u32::MAX;
        let need_offset = local_offset32 == u32::MAX;
        let need_disk = disk_start == u16::MAX;
        let extra = parse_extra(&extra_bytes, need_uncomp, need_comp, need_offset, need_disk)?;

        if unsupported_encryption(flags, method, &extra) {
            return Err(LoadError::Unsupported);
        }
        let mut resolved_disk = u32::from(disk_start);
        if need_disk {
            resolved_disk = extra.zip64_disk.ok_or(LoadError::Corrupt)?;
        }
        if resolved_disk != 0 {
            return Err(LoadError::Unsupported);
        }
        let method = match method {
            METHOD_STORED => ZipMethod::Stored,
            METHOD_DEFLATE => ZipMethod::Deflate,
            _ => return Err(LoadError::Unsupported),
        };
        let mut uncompressed_size = u64::from(uncompressed32);
        if need_uncomp {
            uncompressed_size = extra.zip64_uncompressed.ok_or(LoadError::Corrupt)?;
        }
        let mut compressed_size = u64::from(compressed32);
        if need_comp {
            compressed_size = extra.zip64_compressed.ok_or(LoadError::Corrupt)?;
        }
        let mut local_offset = u64::from(local_offset32);
        if need_offset {
            local_offset = extra.zip64_offset.ok_or(LoadError::Corrupt)?;
        }
        if uncompressed_size > MAX_ENTRY_BYTES {
            return Err(LoadError::TooLarge);
        }
        total_uncompressed = total_uncompressed
            .checked_add(uncompressed_size)
            .ok_or(LoadError::TooLarge)?;
        if total_uncompressed > MAX_TOTAL_BYTES {
            return Err(LoadError::TooLarge);
        }
        if let Some(accounting) = budget.as_deref_mut() {
            if !accounting.try_reserve(0, uncompressed_size) {
                return Err(LoadError::TooLarge);
            }
        }
        candidates.push(Candidate {
            index,
            normalized,
            method: match method {
                ZipMethod::Stored => METHOD_STORED,
                ZipMethod::Deflate => METHOD_DEFLATE,
            },
            crc32,
            compressed_size,
            uncompressed_size,
            local_offset,
        });
        if candidates.len() > MAX_ENTRIES {
            return Err(LoadError::TooLarge);
        }
    }
    if pos != cd_end {
        return Err(LoadError::Corrupt);
    }
    let mut entries = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        if cancelled() {
            return Ok(None);
        }
        let entry = resolve_local(reader, archive, file_len, &eocd, &candidate)?;
        entries.push(entry);
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.index.cmp(&b.index)));
    if cancelled() {
        return Ok(None);
    }
    Ok(Some(entries))
}

fn resolve_local<R: Read + Seek>(
    reader: &mut R,
    archive: &Path,
    file_len: u64,
    eocd: &Eocd,
    candidate: &Candidate,
) -> Result<ZipEntryRef, LoadError> {
    if candidate.local_offset.checked_add(30).is_none()
        || candidate.local_offset.checked_add(30).unwrap_or(u64::MAX) > eocd.cd_offset
    {
        return Err(LoadError::Corrupt);
    }
    let mut header = [0u8; 30];
    read_exact_at(reader, candidate.local_offset, &mut header)?;
    if u32_at(&header, 0) != LOCAL_SIG {
        return Err(LoadError::Corrupt);
    }
    let flags = u16_at(&header, 6);
    let method = u16_at(&header, 8);
    let crc32 = u32_at(&header, 14);
    let compressed32 = u32_at(&header, 18);
    let uncompressed32 = u32_at(&header, 22);
    let name_len = usize::from(u16_at(&header, 26));
    let extra_len = usize::from(u16_at(&header, 28));
    if flags & (FLAG_ENCRYPTED | FLAG_STRONG_ENCRYPTION | FLAG_CENTRAL_ENCRYPTION) != 0
        || method == METHOD_AES
    {
        return Err(LoadError::Unsupported);
    }
    if method != candidate.method {
        return Err(LoadError::Corrupt);
    }
    let data_start = candidate
        .local_offset
        .checked_add(30)
        .and_then(|value| value.checked_add(name_len as u64))
        .and_then(|value| value.checked_add(extra_len as u64))
        .ok_or(LoadError::Corrupt)?;
    if data_start > eocd.cd_offset || data_start > file_len {
        return Err(LoadError::Corrupt);
    }
    let mut local_extra_bytes = vec![0u8; extra_len];
    if extra_len > 0 {
        let extra_offset = data_start - extra_len as u64;
        read_exact_at(reader, extra_offset, &mut local_extra_bytes)?;
    }
    let need_uncomp = uncompressed32 == u32::MAX;
    let need_comp = compressed32 == u32::MAX;
    let extra = parse_extra(&local_extra_bytes, need_uncomp, need_comp, false, false)?;
    if extra.aes {
        return Err(LoadError::Unsupported);
    }
    let local_uncompressed = if need_uncomp {
        extra.zip64_uncompressed.ok_or(LoadError::Corrupt)?
    } else {
        u64::from(uncompressed32)
    };
    let local_compressed = if need_comp {
        extra.zip64_compressed.ok_or(LoadError::Corrupt)?
    } else {
        u64::from(compressed32)
    };
    let data_descriptor = flags & FLAG_DATA_DESCRIPTOR != 0;
    if !data_descriptor {
        if local_uncompressed != candidate.uncompressed_size
            || local_compressed != candidate.compressed_size
        {
            return Err(LoadError::Corrupt);
        }
        if crc32 != candidate.crc32 {
            return Err(LoadError::Corrupt);
        }
    }
    if candidate.method == METHOD_STORED && candidate.compressed_size != candidate.uncompressed_size
    {
        return Err(LoadError::Corrupt);
    }
    let data_end = data_start
        .checked_add(candidate.compressed_size)
        .ok_or(LoadError::Corrupt)?;
    if data_end > eocd.cd_offset || data_end > file_len {
        return Err(LoadError::Corrupt);
    }
    Ok(ZipEntryRef {
        archive: archive.to_path_buf(),
        index: candidate.index,
        name: PathBuf::from(&candidate.normalized),
        method: match candidate.method {
            METHOD_STORED => ZipMethod::Stored,
            METHOD_DEFLATE => ZipMethod::Deflate,
            _ => unreachable!("method validated"),
        },
        data_offset: data_start,
        compressed_size: candidate.compressed_size,
        uncompressed_size: candidate.uncompressed_size,
        crc32: candidate.crc32,
    })
}

struct SectionReader<R> {
    inner: R,
    remaining: u64,
}

impl<R: Read> Read for SectionReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.remaining == 0 || buf.is_empty() {
            return Ok(0);
        }
        let max = self.remaining.min(buf.len() as u64) as usize;
        let read = self.inner.read(&mut buf[..max])?;
        self.remaining -= read as u64;
        Ok(read)
    }
}

enum EntryInner<R> {
    Stored(SectionReader<R>),
    Deflate(flate2::read::DeflateDecoder<SectionReader<R>>),
}

/// Counting reader over one uncompressed entry. It never produces more than
/// the declared size; asking past that probes the underlying stream so extra
/// bytes are reported as corruption instead of being truncated silently.
struct EntryReader<R> {
    inner: EntryInner<R>,
    declared: u64,
    produced: u64,
}

impl<R: Read> EntryReader<R> {
    fn new(inner: R, entry: &ZipEntryRef) -> Self {
        let section = SectionReader {
            inner,
            remaining: entry.compressed_size,
        };
        let inner = match entry.method {
            ZipMethod::Stored => EntryInner::Stored(section),
            ZipMethod::Deflate => EntryInner::Deflate(flate2::read::DeflateDecoder::new(section)),
        };
        Self {
            inner,
            declared: entry.uncompressed_size,
            produced: 0,
        }
    }

    fn produced(&self) -> u64 {
        self.produced
    }

    fn compressed_consumed(&self) -> Option<u64> {
        match &self.inner {
            EntryInner::Deflate(decoder) => Some(decoder.total_in()),
            EntryInner::Stored(_) => None,
        }
    }
}

impl<R: Read> Read for EntryReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let remaining = self.declared.saturating_sub(self.produced);
        if remaining == 0 {
            let mut probe = [0u8; 1];
            let read = match &mut self.inner {
                EntryInner::Stored(reader) => reader.read(&mut probe)?,
                EntryInner::Deflate(reader) => reader.read(&mut probe)?,
            };
            if read > 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "entry exceeds declared size",
                ));
            }
            return Ok(0);
        }
        let max = remaining.min(buf.len() as u64) as usize;
        let read = match &mut self.inner {
            EntryInner::Stored(reader) => reader.read(&mut buf[..max])?,
            EntryInner::Deflate(reader) => reader.read(&mut buf[..max])?,
        };
        if read > max {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "entry exceeds declared size",
            ));
        }
        self.produced += read as u64;
        Ok(read)
    }
}

fn open_entry_seek<R: Read + Seek>(reader: &mut R, entry: &ZipEntryRef) -> Result<(), LoadError> {
    reader
        .seek(SeekFrom::Start(entry.data_offset))
        .map_err(|_| LoadError::Io)?;
    Ok(())
}

/// Stream only the DICOM header of one entry (up to PixelData).
pub(crate) fn read_header_entry_from<R: Read + Seek>(
    reader: &mut R,
    entry: &ZipEntryRef,
) -> Result<(HeaderMeta, u64), LoadError> {
    if entry.uncompressed_size > MAX_FILE_BYTES {
        return Err(LoadError::TooLarge);
    }
    open_entry_seek(reader, entry)?;
    let mut entry_reader = EntryReader::new(reader, entry);
    let header = dicom::parse_header_reader(&mut entry_reader)?;
    Ok((header, entry_reader.produced()))
}

/// Parse an archive's central directory for a batch open, charging entries
/// and candidate sizes to the shared budget. The caller restores the budget
/// snapshot when this source fails.
pub(crate) fn collect_archive_entries_with_budget(
    root: &Path,
    cancel: &CancelFlag,
    budget: &mut SourceBudget,
) -> Result<Option<Vec<ZipEntryRef>>, LoadError> {
    let cancelled = || cancel.is_cancelled();
    if cancelled() {
        return Ok(None);
    }
    let metadata = std::fs::metadata(root).map_err(|_| LoadError::Io)?;
    if !metadata.is_file() {
        return Err(LoadError::Io);
    }
    let mut file = File::open(root).map_err(|_| LoadError::Io)?;
    parse_archive_with_budget(&mut file, root, &cancelled, Some(budget))
}

pub(crate) fn read_header_entry(entry: &ZipEntryRef) -> Result<HeaderMeta, LoadError> {
    let mut file = File::open(&entry.archive).map_err(|_| LoadError::Io)?;
    let metadata = file.metadata().map_err(|_| LoadError::Io)?;
    if !metadata.is_file() {
        return Err(LoadError::Io);
    }
    read_header_entry_from(&mut file, entry).map(|(header, _)| header)
}

const CRC_TABLE: [u32; 256] = make_crc_table();

const fn make_crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut index = 0usize;
    while index < 256 {
        let mut value = index as u32;
        let mut bit = 0;
        while bit < 8 {
            if value & 1 != 0 {
                value = (value >> 1) ^ 0xEDB8_8320;
            } else {
                value >>= 1;
            }
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
}

pub(crate) fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        let index = ((crc ^ u32::from(byte)) & 0xFF) as usize;
        crc = (crc >> 8) ^ CRC_TABLE[index];
    }
    !crc
}

pub(crate) fn read_entry_verified_from<R: Read + Seek>(
    reader: &mut R,
    entry: &ZipEntryRef,
) -> Result<Vec<u8>, LoadError> {
    if entry.uncompressed_size > MAX_FILE_BYTES {
        return Err(LoadError::TooLarge);
    }
    open_entry_seek(reader, entry)?;
    let declared = usize::try_from(entry.uncompressed_size).map_err(|_| LoadError::TooLarge)?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(declared)
        .map_err(|_| LoadError::TooLarge)?;
    let mut entry_reader = EntryReader::new(reader, entry);
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = entry_reader
            .read(&mut buffer)
            .map_err(|_| LoadError::Corrupt)?;
        if read == 0 {
            break;
        }
        if bytes.len().saturating_add(read) > declared {
            return Err(LoadError::Corrupt);
        }
        bytes.extend_from_slice(&buffer[..read]);
    }
    if bytes.len() != declared {
        return Err(LoadError::Corrupt);
    }
    if crc32(&bytes) != entry.crc32 {
        return Err(LoadError::Corrupt);
    }
    if let Some(consumed) = entry_reader.compressed_consumed() {
        if consumed != entry.compressed_size {
            return Err(LoadError::Corrupt);
        }
    }
    Ok(bytes)
}

pub fn read_entry_verified(entry: &ZipEntryRef) -> Result<Vec<u8>, LoadError> {
    let mut file = File::open(&entry.archive).map_err(|_| LoadError::Io)?;
    let metadata = file.metadata().map_err(|_| LoadError::Io)?;
    if !metadata.is_file() {
        return Err(LoadError::Io);
    }
    read_entry_verified_from(&mut file, entry)
}

/// Parse a ZIP image and return its sorted candidate entries.
#[cfg(test)]
pub(crate) fn parse_archive_bytes(
    bytes: &[u8],
    archive: &Path,
) -> Result<Vec<ZipEntryRef>, LoadError> {
    let mut cursor = std::io::Cursor::new(bytes);
    parse_archive_with_cancel(&mut cursor, archive, &|| false)?.ok_or(LoadError::Io)
}

pub fn index_archive_with_progress<F, G>(
    root: &Path,
    cancel: &CancelFlag,
    on_total: F,
    mut on_file: G,
) -> Result<Option<Catalog>, LoadError>
where
    F: FnOnce(usize),
    G: FnMut(),
{
    let cancelled = || cancel.is_cancelled();
    if cancelled() {
        return Ok(None);
    }
    let metadata = std::fs::metadata(root).map_err(|_| LoadError::Io)?;
    if !metadata.is_file() {
        return Err(LoadError::Io);
    }
    let mut file = File::open(root).map_err(|_| LoadError::Io)?;
    let Some(entries) = parse_archive_with_cancel(&mut file, root, &cancelled)? else {
        return Ok(None);
    };
    drop(file);
    on_total(entries.len());
    if cancelled() {
        return Ok(None);
    }
    let Some(mut catalog) = series::index_candidates_with_cancellable(
        &entries,
        |entry| {
            let header = read_header_entry(entry);
            on_file();
            header.map(|header| (entry.name.clone(), FrameSource::Zip(entry.clone()), header))
        },
        &cancelled,
    )?
    else {
        return Ok(None);
    };
    if cancelled() {
        return Ok(None);
    }
    catalog.sources_total = 1;
    Ok(Some(catalog))
}

pub fn index_archive(root: &Path) -> Result<Catalog, LoadError> {
    let cancel = CancelFlag::new();
    index_archive_with_progress(root, &cancel, |_| {}, || {})?.ok_or(LoadError::Io)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Image;
    use crate::open::{
        open_sources, open_sources_with_progress, LoadedTarget, OpenProgress, OpenResult,
    };
    use crate::session::{DecodeResponse, Position, ResponseOutcome, Session};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempFile(PathBuf);

    impl TempFile {
        fn new(tag: &str, bytes: &[u8]) -> Self {
            let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "kddv-native-zip-{tag}-{}-{id}.zip",
                std::process::id()
            ));
            std::fs::write(&path, bytes).expect("write temp zip");
            Self(path)
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "kddv-native-zip-dir-{tag}-{}-{id}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn elem_short(group: u16, element: u16, vr: &[u8; 2], value: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&group.to_le_bytes());
        out.extend_from_slice(&element.to_le_bytes());
        out.extend_from_slice(vr);
        out.extend_from_slice(&(value.len() as u16).to_le_bytes());
        out.extend_from_slice(value);
        out
    }

    fn elem_long(group: u16, element: u16, vr: &[u8; 2], value: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&group.to_le_bytes());
        out.extend_from_slice(&element.to_le_bytes());
        out.extend_from_slice(vr);
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&(value.len() as u32).to_le_bytes());
        out.extend_from_slice(value);
        out
    }

    fn text_bytes(text: &str, pad: u8) -> Vec<u8> {
        let mut bytes = text.as_bytes().to_vec();
        if bytes.len() % 2 != 0 {
            bytes.push(pad);
        }
        bytes
    }

    fn text_elem(group: u16, element: u16, vr: &[u8; 2], text: &str, pad: u8) -> Vec<u8> {
        elem_short(group, element, vr, &text_bytes(text, pad))
    }

    fn us_elem(group: u16, element: u16, value: u16) -> Vec<u8> {
        elem_short(group, element, b"US", &value.to_le_bytes())
    }

    #[derive(Clone)]
    struct DicomSpec {
        study: String,
        series: String,
        sop: String,
        z: f64,
        series_number: i64,
        study_date: Option<String>,
        series_description: Option<String>,
        slice_thickness: Option<String>,
        rows: u16,
        columns: u16,
        orientation: [&'static str; 6],
        first_pixel: u16,
    }

    impl DicomSpec {
        fn new(sop: &str, z: f64) -> Self {
            Self {
                study: "1.2.826.0.1.3680043.10.543.9".into(),
                series: "1.2.826.0.1.3680043.10.543.9.1".into(),
                sop: format!("1.2.826.0.1.3680043.10.543.9.1.{sop}"),
                z,
                series_number: 1,
                study_date: Some("20240115".into()),
                series_description: Some("Chest CT".into()),
                slice_thickness: Some("5".into()),
                rows: 2,
                columns: 2,
                orientation: ["1", "0", "0", "0", "1", "0"],
                first_pixel: 24,
            }
        }

        fn build(&self) -> Vec<u8> {
            const CT_IMAGE_STORAGE: &str = "1.2.840.10008.5.1.4.1.1.2";
            const EXPLICIT_LE: &str = "1.2.840.10008.1.2.1";
            let mut meta_body = Vec::new();
            meta_body.extend(text_elem(0x0002, 0x0002, b"UI", CT_IMAGE_STORAGE, 0));
            meta_body.extend(text_elem(0x0002, 0x0003, b"UI", &self.sop, 0));
            meta_body.extend(text_elem(0x0002, 0x0010, b"UI", EXPLICIT_LE, 0));
            let mut meta = elem_short(
                0x0002,
                0x0000,
                b"UL",
                &(meta_body.len() as u32).to_le_bytes(),
            );
            meta.extend(meta_body);

            let mut dataset = Vec::new();
            dataset.extend(text_elem(0x0008, 0x0016, b"UI", CT_IMAGE_STORAGE, 0));
            dataset.extend(text_elem(0x0008, 0x0018, b"UI", &self.sop, 0));
            if let Some(date) = &self.study_date {
                dataset.extend(text_elem(0x0008, 0x0020, b"DA", date, b' '));
            }
            dataset.extend(text_elem(0x0008, 0x0060, b"CS", "CT", b' '));
            if let Some(description) = &self.series_description {
                dataset.extend(text_elem(0x0008, 0x103E, b"LO", description, b' '));
            }
            if let Some(thickness) = &self.slice_thickness {
                dataset.extend(text_elem(0x0018, 0x0050, b"DS", thickness, b' '));
            }
            dataset.extend(text_elem(0x0020, 0x000D, b"UI", &self.study, 0));
            dataset.extend(text_elem(0x0020, 0x000E, b"UI", &self.series, 0));
            dataset.extend(text_elem(
                0x0020,
                0x0011,
                b"IS",
                &self.series_number.to_string(),
                b' ',
            ));
            dataset.extend(text_elem(
                0x0020,
                0x0032,
                b"DS",
                &format!("0\\0\\{}", self.z),
                b' ',
            ));
            dataset.extend(text_elem(
                0x0020,
                0x0037,
                b"DS",
                &self.orientation.join("\\"),
                b' ',
            ));
            dataset.extend(text_elem(
                0x0020,
                0x0052,
                b"UI",
                "1.2.826.0.1.3680043.10.543.9.2",
                0,
            ));
            dataset.extend(us_elem(0x0028, 0x0002, 1));
            dataset.extend(text_elem(0x0028, 0x0004, b"CS", "MONOCHROME2", b' '));
            dataset.extend(us_elem(0x0028, 0x0010, self.rows));
            dataset.extend(us_elem(0x0028, 0x0011, self.columns));
            dataset.extend(text_elem(0x0028, 0x0030, b"DS", "1\\1", b' '));
            dataset.extend(us_elem(0x0028, 0x0100, 16));
            dataset.extend(us_elem(0x0028, 0x0101, 16));
            dataset.extend(us_elem(0x0028, 0x0102, 15));
            dataset.extend(us_elem(0x0028, 0x0103, 0));
            dataset.extend(text_elem(0x0028, 0x1052, b"DS", "-1024", b' '));
            dataset.extend(text_elem(0x0028, 0x1053, b"DS", "1", b' '));
            let pixels = usize::from(self.rows) * usize::from(self.columns);
            let mut pixel_bytes = Vec::with_capacity(pixels * 2);
            for index in 0..pixels {
                let value = if index == 0 {
                    self.first_pixel
                } else {
                    self.first_pixel
                };
                pixel_bytes.extend_from_slice(&value.to_le_bytes());
            }
            dataset.extend(elem_long(0x7FE0, 0x0010, b"OW", &pixel_bytes));

            let mut file = vec![0u8; 128];
            file.extend_from_slice(b"DICM");
            file.extend_from_slice(&meta);
            file.extend_from_slice(&dataset);
            file
        }
    }

    fn dicom(sop: &str, z: f64) -> Vec<u8> {
        DicomSpec::new(sop, z).build()
    }

    #[derive(Clone)]
    struct ZipInput {
        name: String,
        data: Vec<u8>,
        method: u16,
        flags: u16,
        descriptor: bool,
        local_zip64: bool,
        central_zip64: bool,
        crc_override: Option<u32>,
        declared_uncompressed: Option<u64>,
        declared_compressed: Option<u64>,
        local_method: Option<u16>,
        central_method: Option<u16>,
        local_offset_override: Option<u32>,
        extra_local: Vec<u8>,
        extra_central: Vec<u8>,
        external_attrs: u32,
        raw_compressed: Option<Vec<u8>>,
    }

    impl ZipInput {
        fn new(name: &str, data: &[u8]) -> Self {
            Self {
                name: name.to_string(),
                data: data.to_vec(),
                method: METHOD_STORED,
                flags: 0,
                descriptor: false,
                local_zip64: false,
                central_zip64: false,
                crc_override: None,
                declared_uncompressed: None,
                declared_compressed: None,
                local_method: None,
                central_method: None,
                local_offset_override: None,
                extra_local: Vec::new(),
                extra_central: Vec::new(),
                external_attrs: 0,
                raw_compressed: None,
            }
        }

        fn deflate(name: &str, data: &[u8]) -> Self {
            let mut input = Self::new(name, data);
            input.method = METHOD_DEFLATE;
            input
        }
    }

    fn deflate_raw(data: &[u8]) -> Vec<u8> {
        use flate2::write::DeflateEncoder;
        use flate2::Compression;
        use std::io::Write;
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(data).expect("write deflate");
        encoder.finish().expect("finish deflate")
    }

    fn zip64_extra(values: &[u64]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&ZIP64_EXTRA_ID.to_le_bytes());
        out.extend_from_slice(&((values.len() * 8) as u16).to_le_bytes());
        for value in values {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    }

    fn build_zip_with(inputs: &[ZipInput], force_zip64_eocd: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        struct Central {
            index: usize,
            name: Vec<u8>,
            flags: u16,
            method: u16,
            crc: u32,
            compressed: u64,
            uncompressed: u64,
            local_offset: u64,
            external_attrs: u32,
            central_zip64: bool,
            extra_central: Vec<u8>,
        }
        let mut centrals = Vec::new();
        for (index, input) in inputs.iter().enumerate() {
            let name = input.name.as_bytes().to_vec();
            let compressed = match &input.raw_compressed {
                Some(raw) => raw.clone(),
                None => match input.method {
                    METHOD_STORED => input.data.clone(),
                    METHOD_DEFLATE => deflate_raw(&input.data),
                    _ => input.data.clone(),
                },
            };
            let crc = input.crc_override.unwrap_or_else(|| crc32(&input.data));
            let uncompressed = input
                .declared_uncompressed
                .unwrap_or(input.data.len() as u64);
            let compressed_size = input.declared_compressed.unwrap_or(compressed.len() as u64);
            let local_offset = bytes.len() as u64;

            let descriptor = input.descriptor;
            let flags = input.flags | if descriptor { FLAG_DATA_DESCRIPTOR } else { 0 };
            let local_extra = if input.local_zip64 {
                let mut extra = zip64_extra(&[uncompressed, compressed_size]);
                extra.extend_from_slice(&input.extra_local);
                extra
            } else {
                input.extra_local.clone()
            };
            let local_uncompressed = if input.local_zip64 {
                0xFFFF_FFFFu32
            } else if descriptor {
                0
            } else {
                u32::try_from(uncompressed).unwrap_or(u32::MAX)
            };
            let local_compressed = if input.local_zip64 {
                0xFFFF_FFFFu32
            } else if descriptor {
                0
            } else {
                u32::try_from(compressed_size).unwrap_or(u32::MAX)
            };
            let local_crc = if descriptor { 0 } else { crc };

            bytes.extend_from_slice(&LOCAL_SIG.to_le_bytes());
            bytes.extend_from_slice(&(if input.local_zip64 { 45u16 } else { 20u16 }).to_le_bytes());
            bytes.extend_from_slice(&flags.to_le_bytes());
            bytes.extend_from_slice(&input.local_method.unwrap_or(input.method).to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&local_crc.to_le_bytes());
            bytes.extend_from_slice(&local_compressed.to_le_bytes());
            bytes.extend_from_slice(&local_uncompressed.to_le_bytes());
            bytes.extend_from_slice(&(name.len() as u16).to_le_bytes());
            bytes.extend_from_slice(&(local_extra.len() as u16).to_le_bytes());
            bytes.extend_from_slice(&name);
            bytes.extend_from_slice(&local_extra);
            bytes.extend_from_slice(&compressed);
            if descriptor {
                bytes.extend_from_slice(&0x0807_4b50u32.to_le_bytes());
                bytes.extend_from_slice(&crc.to_le_bytes());
                if input.local_zip64 {
                    bytes.extend_from_slice(&compressed_size.to_le_bytes());
                    bytes.extend_from_slice(&uncompressed.to_le_bytes());
                } else {
                    bytes.extend_from_slice(&(compressed_size as u32).to_le_bytes());
                    bytes.extend_from_slice(&(uncompressed as u32).to_le_bytes());
                }
            }
            centrals.push(Central {
                index,
                name,
                flags,
                method: input.central_method.unwrap_or(input.method),
                crc,
                compressed: compressed_size,
                uncompressed,
                local_offset: input
                    .local_offset_override
                    .map(u64::from)
                    .unwrap_or(local_offset),
                external_attrs: input.external_attrs,
                central_zip64: input.central_zip64,
                extra_central: input.extra_central.clone(),
            });
        }
        let cd_offset = bytes.len() as u64;
        for central in &centrals {
            let mut extra = Vec::new();
            let (uncompressed32, compressed32, offset32) = if central.central_zip64 {
                extra.extend_from_slice(&zip64_extra(&[
                    central.uncompressed,
                    central.compressed,
                    central.local_offset,
                ]));
                (u32::MAX, u32::MAX, u32::MAX)
            } else {
                (
                    u32::try_from(central.uncompressed).unwrap_or(u32::MAX),
                    u32::try_from(central.compressed).unwrap_or(u32::MAX),
                    u32::try_from(central.local_offset).unwrap_or(u32::MAX),
                )
            };
            extra.extend_from_slice(&central.extra_central);
            bytes.extend_from_slice(&CENTRAL_SIG.to_le_bytes());
            bytes.extend_from_slice(&0x031eu16.to_le_bytes());
            bytes.extend_from_slice(
                &(if central.central_zip64 { 45u16 } else { 20u16 }).to_le_bytes(),
            );
            bytes.extend_from_slice(&central.flags.to_le_bytes());
            bytes.extend_from_slice(&central.method.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&central.crc.to_le_bytes());
            bytes.extend_from_slice(&compressed32.to_le_bytes());
            bytes.extend_from_slice(&uncompressed32.to_le_bytes());
            bytes.extend_from_slice(&(central.name.len() as u16).to_le_bytes());
            bytes.extend_from_slice(&(extra.len() as u16).to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&central.external_attrs.to_le_bytes());
            bytes.extend_from_slice(&offset32.to_le_bytes());
            bytes.extend_from_slice(&central.name);
            bytes.extend_from_slice(&extra);
        }
        let cd_size = bytes.len() as u64 - cd_offset;
        let count = centrals.len() as u64;
        if force_zip64_eocd {
            let zip64_offset = bytes.len() as u64;
            bytes.extend_from_slice(&ZIP64_EOCD_SIG.to_le_bytes());
            bytes.extend_from_slice(&44u64.to_le_bytes());
            bytes.extend_from_slice(&45u16.to_le_bytes());
            bytes.extend_from_slice(&45u16.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&count.to_le_bytes());
            bytes.extend_from_slice(&count.to_le_bytes());
            bytes.extend_from_slice(&cd_size.to_le_bytes());
            bytes.extend_from_slice(&cd_offset.to_le_bytes());
            bytes.extend_from_slice(&ZIP64_LOCATOR_SIG.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&zip64_offset.to_le_bytes());
            bytes.extend_from_slice(&1u32.to_le_bytes());
            bytes.extend_from_slice(&EOCD_SIG.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&u16::MAX.to_le_bytes());
            bytes.extend_from_slice(&u16::MAX.to_le_bytes());
            bytes.extend_from_slice(&u32::MAX.to_le_bytes());
            bytes.extend_from_slice(&u32::MAX.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
        } else {
            bytes.extend_from_slice(&EOCD_SIG.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&(count as u16).to_le_bytes());
            bytes.extend_from_slice(&(count as u16).to_le_bytes());
            bytes.extend_from_slice(&(cd_size as u32).to_le_bytes());
            bytes.extend_from_slice(&(cd_offset as u32).to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
        }
        let _ = centrals.iter().map(|central| central.index).count();
        bytes
    }

    fn build_zip(inputs: &[ZipInput]) -> Vec<u8> {
        build_zip_with(inputs, false)
    }

    fn entries_for(bytes: &[u8]) -> Result<Vec<ZipEntryRef>, LoadError> {
        parse_archive_bytes(bytes, Path::new("test.zip"))
    }

    fn cursor(bytes: &[u8]) -> std::io::Cursor<&[u8]> {
        std::io::Cursor::new(bytes)
    }

    fn read_header(bytes: &[u8], entry: &ZipEntryRef) -> Result<(HeaderMeta, u64), LoadError> {
        let mut cursor = cursor(bytes);
        read_header_entry_from(&mut cursor, entry)
    }

    fn read_verified(bytes: &[u8], entry: &ZipEntryRef) -> Result<Vec<u8>, LoadError> {
        let mut cursor = cursor(bytes);
        read_entry_verified_from(&mut cursor, entry)
    }

    #[test]
    fn stored_and_deflate_roundtrip_nested_names_and_same_basenames() {
        let first = dicom("1", 0.0);
        let second = dicom("2", 1.0);
        let mut a = ZipInput::new("a/ct.dcm", &first);
        let mut b = ZipInput::deflate("b/ct.dcm", &second);
        a.descriptor = true;
        b.descriptor = true;
        let bytes = build_zip(&[a, b]);
        let entries = entries_for(&bytes).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, PathBuf::from("a/ct.dcm"));
        assert_eq!(entries[1].name, PathBuf::from("b/ct.dcm"));
        assert_eq!(entries[0].method, ZipMethod::Stored);
        assert_eq!(entries[1].method, ZipMethod::Deflate);
        for (entry, source) in entries.iter().zip([&first, &second]) {
            let (header, _) = read_header(&bytes, entry).unwrap();
            assert!(header
                .sop_instance_uid
                .ends_with(if entry.name.ends_with("a/ct.dcm") {
                    ".1"
                } else {
                    ".2"
                }));
            let unpacked = read_verified(&bytes, entry).unwrap();
            assert_eq!(&unpacked, source);
            let image = dicom::parse_bytes(&unpacked).unwrap();
            assert_eq!(image.hu()[0], -1000.0);
        }
    }

    #[test]
    fn filters_sidecars_directories_extensions_and_backslashes() {
        assert!(!is_candidate_entry("dir/", false));
        assert!(!is_candidate_entry("dir", true));
        assert!(!is_candidate_entry("__MACOSX/a.dcm", false));
        assert!(!is_candidate_entry("nested/__MACOSX/a.dcm", false));
        assert!(!is_candidate_entry(".DS_Store", false));
        assert!(!is_candidate_entry("nested/.DS_Store", false));
        assert!(!is_candidate_entry("._a.dcm", false));
        assert!(!is_candidate_entry("nested/._a.dcm", false));
        assert!(!is_candidate_entry("nested/INFO.FAMED", false));
        assert!(!is_candidate_entry("info.famed", false));
        for ext in [
            "txt", "md", "pdf", "xml", "json", "html", "htm", "exe", "dll", "bat", "cmd", "sh",
            "ini", "inf", "jpg", "jpeg", "png", "gif", "bmp", "zip",
        ] {
            assert!(!is_candidate_entry(&format!("nested/a.{ext}"), false));
        }
        assert!(!is_candidate_entry("nested\\README.TXT", false));
        assert!(!is_candidate_entry("nested\\info.famed", false));
        assert!(is_candidate_entry("nested/a.dcm", false));
        assert!(is_candidate_entry("unknown.famed", false));
        assert!(is_candidate_entry("DICOMDIR", false));
        assert!(is_candidate_entry("nested\\ct.dcm", false));
    }

    #[test]
    fn directories_and_ignored_entries_do_not_become_candidates_or_skipped() {
        let ct = dicom("1", 0.0);
        let mut dir = ZipInput::new("nested/empty/", b"");
        dir.external_attrs = 0o040755 << 16;
        let mut txt = ZipInput::new("README.TXT", b"text");
        txt.flags = FLAG_UTF8;
        let mut famed = ZipInput::new("nested/info.famed", b"sidecar");
        famed.flags = FLAG_UTF8;
        let bytes = build_zip(&[dir, txt, famed, ZipInput::new("nested/ct.dcm", &ct)]);
        let entries = entries_for(&bytes).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, PathBuf::from("nested/ct.dcm"));
    }

    #[test]
    fn zip64_eocd_extra_and_local_extra_are_supported() {
        let ct = dicom("1", 0.0);
        let mut input = ZipInput::deflate("nested/ct.dcm", &ct);
        input.local_zip64 = true;
        input.central_zip64 = true;
        input.descriptor = true;
        let bytes = build_zip_with(&[input], true);
        let entries = entries_for(&bytes).unwrap();
        assert_eq!(entries.len(), 1);
        let (header, _) = read_header(&bytes, &entries[0]).unwrap();
        assert_eq!(header.rows, 2);
        assert_eq!(read_verified(&bytes, &entries[0]).unwrap(), ct);
    }

    #[test]
    fn crc_error_is_rejected_before_pixels_are_returned() {
        let ct = dicom("1", 0.0);
        let mut bad_header = ZipInput::new("bad-crc.dcm", &ct);
        bad_header.crc_override = Some(0x1234_5678);
        let bytes = build_zip(&[bad_header]);
        let entry = &entries_for(&bytes).unwrap()[0];
        // Header parsing does not verify the whole entry CRC.
        let (header, _) = read_header(&bytes, entry).unwrap();
        assert_eq!(header.rows, 2);
        assert_eq!(
            read_verified(&bytes, entry).unwrap_err(),
            LoadError::Corrupt
        );

        // Corrupt a byte after the DICOM header: the header still parses,
        // while the full decode must refuse the CRC mismatch.
        let mut input = ZipInput::new("stored.dcm", &ct);
        let last = ct.len() - 1;
        input.data[last] ^= 1;
        input.crc_override = Some(crc32(&ct));
        let bytes = build_zip(&[input]);
        let entry = &entries_for(&bytes).unwrap()[0];
        assert!(read_header(&bytes, entry).is_ok());
        assert_eq!(
            read_verified(&bytes, entry).unwrap_err(),
            LoadError::Corrupt
        );
    }

    #[test]
    fn corrupt_and_truncated_archives_are_rejected_without_panics() {
        assert_eq!(entries_for(b"not ZIP").unwrap_err(), LoadError::Corrupt);
        let ct = dicom("1", 0.0);
        let bytes = build_zip(&[ZipInput::new("ct.dcm", &ct)]);
        for cut in [0, 10, 22, 30, bytes.len() - 1] {
            assert!(entries_for(&bytes[..cut]).is_err(), "cut {cut}");
        }
        let mut garbage = bytes.clone();
        garbage[0] ^= 1;
        assert!(entries_for(&garbage).is_err());
        let mut bad_eocd = bytes.clone();
        let len = bad_eocd.len();
        bad_eocd[len - 22] ^= 1;
        assert_eq!(entries_for(&bad_eocd).unwrap_err(), LoadError::Corrupt);

        // Contradictory central directory and local header sizes.
        let mut input = ZipInput::new("ct.dcm", &ct);
        input.local_method = Some(METHOD_DEFLATE);
        let bytes = build_zip(&[input]);
        assert_eq!(entries_for(&bytes).unwrap_err(), LoadError::Corrupt);

        // Garbage offsets into the archive and over u64 arithmetic.
        let mut input = ZipInput::new("ct.dcm", &ct);
        input.local_offset_override = Some(0xffff_fff0);
        let bytes = build_zip(&[input]);
        assert_eq!(entries_for(&bytes).unwrap_err(), LoadError::Corrupt);
    }

    #[test]
    fn encryption_unsupported_methods_and_multivolume_are_rejected() {
        let ct = dicom("1", 0.0);
        let mut encrypted = ZipInput::new("ct.dcm", &ct);
        encrypted.flags = FLAG_ENCRYPTED;
        assert_eq!(
            entries_for(&build_zip(&[encrypted])).unwrap_err(),
            LoadError::Unsupported
        );
        let mut aes = ZipInput::new("ct.dcm", &ct);
        aes.method = METHOD_AES;
        assert_eq!(
            entries_for(&build_zip(&[aes])).unwrap_err(),
            LoadError::Unsupported
        );
        let mut unsupported = ZipInput::new("ct.dcm", &ct);
        unsupported.method = 12;
        assert_eq!(
            entries_for(&build_zip(&[unsupported])).unwrap_err(),
            LoadError::Unsupported
        );
        // Encrypted ignored sidecar does not fail the archive.
        let mut sidecar = ZipInput::new("secret.txt", b"secret");
        sidecar.flags = FLAG_ENCRYPTED;
        let bytes = build_zip(&[sidecar, ZipInput::new("ct.dcm", &ct)]);
        assert_eq!(entries_for(&bytes).unwrap().len(), 1);

        let mut multi = build_zip(&[ZipInput::new("ct.dcm", &ct)]);
        let len = multi.len();
        multi[len - 22 + 6] = 1; // central directory disk field
        assert_eq!(entries_for(&multi).unwrap_err(), LoadError::Unsupported);

        let mut disk = ZipInput::new("ct.dcm", &ct);
        let mut bytes = build_zip(&[disk.clone()]);
        // Patch central directory disk_start to 1.
        let central = bytes
            .windows(4)
            .position(|window| window == CENTRAL_SIG.to_le_bytes())
            .unwrap();
        bytes[central + 34] = 1;
        assert_eq!(entries_for(&bytes).unwrap_err(), LoadError::Unsupported);
        disk.extra_local.clear();
    }

    #[test]
    fn limits_entries_single_size_and_total_size() {
        // 100000 filtered entries are allowed; 100001 are rejected before parsing entries.
        fn many(count: usize) -> Vec<u8> {
            let inputs: Vec<ZipInput> = (0..count)
                .map(|index| ZipInput::new(&format!("f{index}.txt"), b""))
                .collect();
            let mut bytes = Vec::new();
            // Build a minimal ZIP64 archive directly to keep this test fast.
            let base = build_zip_with(&inputs, true);
            bytes.extend_from_slice(&base);
            bytes
        }
        let allowed = many(MAX_ENTRIES);
        assert_eq!(entries_for(&allowed).unwrap().len(), 0);
        let too_many = many(MAX_ENTRIES + 1);
        assert_eq!(entries_for(&too_many).unwrap_err(), LoadError::TooLarge);

        let mut huge = ZipInput::deflate("big.dcm", b"");
        huge.descriptor = true;
        huge.declared_uncompressed = Some(MAX_ENTRY_BYTES);
        huge.declared_compressed = Some(0);
        let bytes = build_zip(&[huge.clone()]);
        assert_eq!(entries_for(&bytes).unwrap().len(), 1);
        huge.declared_uncompressed = Some(MAX_ENTRY_BYTES + 1);
        let bytes = build_zip(&[huge]);
        assert_eq!(entries_for(&bytes).unwrap_err(), LoadError::TooLarge);

        let mut sixteen = Vec::new();
        for index in 0..16 {
            let mut input = ZipInput::deflate(&format!("big/{index}.dcm"), b"");
            input.descriptor = true;
            input.declared_uncompressed = Some(MAX_ENTRY_BYTES);
            input.declared_compressed = Some(0);
            sixteen.push(input);
        }
        let bytes = build_zip(&sixteen);
        assert_eq!(entries_for(&bytes).unwrap().len(), 16);
        let mut one_more = sixteen.clone();
        let mut tail = ZipInput::deflate("big/tail.dcm", b"");
        tail.descriptor = true;
        tail.declared_uncompressed = Some(1);
        tail.declared_compressed = Some(0);
        one_more.push(tail);
        let bytes = build_zip(&one_more);
        assert_eq!(entries_for(&bytes).unwrap_err(), LoadError::TooLarge);
    }

    #[test]
    fn stream_never_exceeds_declared_size_and_detects_truncation() {
        let ct = dicom("1", 0.0);
        let mut input = ZipInput::deflate("ct.dcm", &ct);
        input.raw_compressed = Some(deflate_raw(&ct));
        input.declared_uncompressed = Some((ct.len() - 1) as u64);
        let bytes = build_zip(&[input]);
        let entry = &entries_for(&bytes).unwrap()[0];
        assert_eq!(
            read_verified(&bytes, entry).unwrap_err(),
            LoadError::Corrupt
        );

        let mut input = ZipInput::deflate("ct.dcm", &ct);
        let compressed = deflate_raw(&ct);
        input.raw_compressed = Some(compressed[..compressed.len() - 3].to_vec());
        input.declared_compressed = Some((compressed.len() - 3) as u64);
        input.declared_uncompressed = Some(ct.len() as u64);
        let bytes = build_zip(&[input]);
        let entry = &entries_for(&bytes).unwrap()[0];
        assert!(
            matches!(
                read_verified(&bytes, entry),
                Err(LoadError::Corrupt | LoadError::Unsupported)
            ),
            "truncated deflate stream must fail"
        );
    }

    #[test]
    fn index_streams_header_only_and_decode_reads_only_requested_entry() {
        let mut big = DicomSpec::new("1", 0.0);
        big.rows = 256;
        big.columns = 256;
        let big_bytes = big.build();
        let mut second = ZipInput::new("second.dcm", &dicom("2", 1.0));
        second.crc_override = Some(0);
        let bytes = build_zip(&[ZipInput::deflate("first.dcm", &big_bytes), second]);
        let entries = entries_for(&bytes).unwrap();
        assert_eq!(entries.len(), 2);
        let first = entries
            .iter()
            .find(|entry| entry.name == PathBuf::from("first.dcm"))
            .unwrap();
        let (_, produced) = read_header(&bytes, first).unwrap();
        assert!(
            produced < big_bytes.len() as u64 / 2,
            "header read {produced} of {} bytes",
            big_bytes.len()
        );

        // Full decode of the requested entry must not touch the other one,
        // whose CRC is deliberately wrong.
        struct Counting<R> {
            inner: R,
            read: u64,
        }
        impl<R: Read> Read for Counting<R> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let read = self.inner.read(buf)?;
                self.read += read as u64;
                Ok(read)
            }
        }
        impl<R: Seek> Seek for Counting<R> {
            fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
                self.inner.seek(pos)
            }
        }
        let mut counting = Counting {
            inner: std::io::Cursor::new(&bytes),
            read: 0,
        };
        let unpacked = read_entry_verified_from(&mut counting, first).unwrap();
        assert_eq!(unpacked, big_bytes);
        assert!(counting.read <= first.compressed_size.max(1));
    }

    #[test]
    fn catalog_order_and_skips_match_folder_for_multi_series_and_duplicates() {
        let temp = TempDir::new("catalog");
        let dir = temp.0.join("study");
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::create_dir_all(dir.join("b")).unwrap();
        let mut f1 = DicomSpec::new("1", 2.0);
        f1.series = "1.2.826.0.1.3680043.10.543.9.1".into();
        f1.series_description = Some("Arterial".into());
        f1.slice_thickness = Some("1".into());
        let mut f2 = DicomSpec::new("2", 1.0);
        f2.series = f1.series.clone();
        f2.study_date = Some("20240116".into());
        f2.series_description = Some("Arterial".into());
        f2.slice_thickness = Some("2".into());
        let mut other_series = DicomSpec::new("3", 0.0);
        other_series.series = "1.2.826.0.1.3680043.10.543.9.2".into();
        other_series.series_number = 2;
        other_series.study_date = None;
        other_series.series_description = None;
        other_series.slice_thickness = None;
        let mut incompatible = DicomSpec::new("4", 3.0);
        incompatible.series = "1.2.826.0.1.3680043.10.543.9.3".into();
        incompatible.rows = 3;
        let mut incompatible2 = incompatible.clone();
        incompatible2.sop = "1.2.826.0.1.3680043.10.543.9.1.5".into();
        incompatible2.rows = 4;
        let mut dup = f2.clone();
        dup.sop = "1.2.826.0.1.3680043.10.543.9.1.2".into();
        let files = [
            ("a/ct.dcm", f1.build()),
            ("b/ct.dcm", f2.build()),
            ("b/other.dcm", other_series.build()),
            ("bad.dcm", incompatible.build()),
            ("bad2.dcm", incompatible2.build()),
            ("dup.dcm", dup.build()),
        ];
        let mut zip_inputs = Vec::new();
        for (name, data) in &files {
            let path = dir.join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(&path, data).unwrap();
            zip_inputs.push(ZipInput::deflate(name, data));
        }
        zip_inputs.push(ZipInput::new("notes.txt", b"ignored in zip"));
        zip_inputs.push(ZipInput::new("info.famed", b"ignored sidecar"));
        let zip_path = temp.0.join("study.zip");
        std::fs::write(&zip_path, build_zip(&zip_inputs)).unwrap();

        let folder = series::index_directory(&dir).unwrap();
        let archive = index_archive(&zip_path).unwrap();
        assert_eq!(archive.series.len(), folder.series.len());
        assert_eq!(archive.skipped, folder.skipped);
        assert_eq!(archive.frame_count(), folder.frame_count());
        // Incompatible geometry keeps one compatible frame; duplicate SOP counted skipped.
        assert_eq!(archive.series.len(), 3);
        assert_eq!(archive.skipped, 2);
        for (a, b) in archive.series.iter().zip(folder.series.iter()) {
            assert_eq!(a.series_instance_uid, b.series_instance_uid);
            assert_eq!(a.series_number, b.series_number);
            assert_eq!(a.study_date, b.study_date);
            assert_eq!(a.series_description, b.series_description);
            assert_eq!(a.slice_thickness, b.slice_thickness);
            assert_eq!(a.image_count(), b.image_count());
            let a_sops: Vec<_> = a.frames.iter().map(|f| &f.sop_instance_uid).collect();
            let b_sops: Vec<_> = b.frames.iter().map(|f| &f.sop_instance_uid).collect();
            assert_eq!(a_sops, b_sops);
            let a_proj: Vec<_> = a.frames.iter().map(|f| f.projection_mm).collect();
            let b_proj: Vec<_> = b.frames.iter().map(|f| f.projection_mm).collect();
            assert_eq!(a_proj, b_proj);
            for frame in &a.frames {
                assert!(matches!(frame.source, FrameSource::Zip(_)));
                let image = dicom::load_source(&frame.source).unwrap();
                assert_eq!(image.hu()[0], -1000.0);
            }
        }
        let varied = &folder.series[0];
        assert_eq!(varied.study_date, series::StudyDate::Conflicting);
        assert_eq!(varied.series_description.as_deref(), Some("Arterial"));
        assert_eq!(varied.slice_thickness, series::SliceThickness::Varying);
        assert_eq!(varied.image_count(), 2);
        let outlier = folder
            .series
            .iter()
            .find(|series| series.series_instance_uid == "1.2.826.0.1.3680043.10.543.9.3")
            .expect("incompatible series keeps its compatible frame");
        assert_eq!(outlier.image_count(), 1);
        let missing = folder
            .series
            .iter()
            .find(|series| series.series_instance_uid == "1.2.826.0.1.3680043.10.543.9.2")
            .expect("other series is present");
        assert_eq!(missing.study_date, series::StudyDate::Missing);
        assert_eq!(missing.series_description, None);
        assert_eq!(missing.slice_thickness, series::SliceThickness::Missing);
        assert_eq!(missing.image_count(), 1);
    }

    #[test]
    fn zip_progress_cancellation_and_session_navigation_keep_sources() {
        let inputs: Vec<ZipInput> = (1..=12)
            .map(|instance| {
                ZipInput::new(
                    &format!("nested/{instance:02}/ct.dcm"),
                    &dicom(&instance.to_string(), f64::from(instance)),
                )
            })
            .collect();
        let bytes = build_zip(&inputs);
        let temp = TempFile::new("progress", &bytes);
        let cancel = CancelFlag::new();
        let seen = std::rc::Rc::new(AtomicUsize::new(0));
        let seen_cb = seen.clone();
        let cancel_cb = cancel.clone();
        let mut total = None;
        let catalog = index_archive_with_progress(
            &temp.0,
            &cancel,
            |count| total = Some(count),
            || {
                if seen_cb.fetch_add(1, Ordering::Relaxed) + 1 == 2 {
                    cancel_cb.cancel();
                }
            },
        )
        .unwrap();
        assert!(catalog.is_none(), "cancelled index must not publish");
        assert_eq!(total, Some(12));
        assert_eq!(seen.load(Ordering::Relaxed), 2);

        let catalog = index_archive(&temp.0).unwrap();
        assert_eq!(catalog.series.len(), 1);
        assert_eq!(catalog.frame_count(), 12);
        let mut session = Session::with_generation(catalog, 7);
        let first = session.sync().unwrap();
        assert!(matches!(first.source, FrameSource::Zip(_)));
        assert_eq!(
            first.position,
            Position {
                series: 0,
                slice: 0
            }
        );
        assert!(session.navigate_slice(1));
        let second = session.sync().unwrap();
        assert_ne!(first.source, second.source);
        let image = Image::new(2, 2, [1.0, 1.0], vec![-1000.0; 4]).unwrap();
        let outcome = session.handle_response(
            DecodeResponse {
                generation: 7,
                id: second.id,
                result: Ok(image),
            },
            8192,
        );
        assert!(matches!(outcome, ResponseOutcome::Shown { .. }));
        // Older generation response is stale.
        let outcome = session.handle_response(
            DecodeResponse {
                generation: 6,
                id: 99,
                result: Err(LoadError::Corrupt),
            },
            8192,
        );
        assert!(matches!(outcome, ResponseOutcome::Stale));
        assert_eq!(session.shown().unwrap().position.slice, 1);
    }

    #[test]
    fn single_frame_crc_error_fails_decode_without_replacing_pixels() {
        let ct = dicom("1", 0.0);
        let mut input = ZipInput::new("ct.dcm", &ct);
        input.crc_override = Some(0);
        let bytes = build_zip(&[input]);
        let temp = TempFile::new("single-bad", &bytes);
        let catalog = index_archive(&temp.0).unwrap();
        assert_eq!(catalog.series.len(), 1);
        assert_eq!(catalog.frame_count(), 1);
        assert_eq!(
            catalog.series[0].study_date,
            series::StudyDate::Date("20240115".to_string())
        );
        assert_eq!(
            catalog.series[0].series_description.as_deref(),
            Some("Chest CT")
        );
        assert_eq!(
            catalog.series[0].slice_thickness,
            series::SliceThickness::Uniform(5.0)
        );
        let mut session = Session::new(catalog);
        let request = session.sync().unwrap();
        let result = dicom::load_source(&request.source);
        assert_eq!(result.as_ref().unwrap_err(), &LoadError::Corrupt);
        let outcome = session.handle_response(
            DecodeResponse {
                generation: 0,
                id: request.id,
                result,
            },
            8192,
        );
        assert!(matches!(outcome, ResponseOutcome::Failed { .. }));
        assert!(session.shown().is_none());
        assert_eq!(session.error_message(), Some("Повреждённые данные"));
        assert_eq!(session.series_count(), 1);
    }

    #[test]
    #[ignore = "needs synthetic fixtures: set KDDV_N07_FIXTURES to the fixture root"]
    fn external_synthetic_zip_fixtures_match_folder() {
        let root = std::env::var_os("KDDV_N07_FIXTURES").expect("KDDV_N07_FIXTURES is not set");
        let root = PathBuf::from(root);
        let folder = series::index_directory(&root.join("directory")).unwrap();
        assert_eq!(folder.series.len(), 1);
        assert_eq!(folder.frame_count(), 3);
        for name in ["stored.zip", "deflate.ZIP"] {
            let archive = index_archive(&root.join(name)).unwrap_or_else(|error| {
                panic!("{name}: {error:?}");
            });
            assert_eq!(archive.series.len(), folder.series.len(), "{name}");
            assert_eq!(archive.frame_count(), folder.frame_count(), "{name}");
            assert_eq!(archive.skipped, folder.skipped, "{name}");
            for (zip_series, folder_series) in archive.series.iter().zip(folder.series.iter()) {
                assert_eq!(
                    zip_series.series_instance_uid,
                    folder_series.series_instance_uid
                );
                assert_eq!(zip_series.series_number, folder_series.series_number);
                for (zip_frame, folder_frame) in
                    zip_series.frames.iter().zip(folder_series.frames.iter())
                {
                    assert_eq!(zip_frame.sop_instance_uid, folder_frame.sop_instance_uid);
                    assert_eq!(zip_frame.projection_mm, folder_frame.projection_mm);
                    assert_eq!(zip_frame.instance_number, folder_frame.instance_number);
                    let zipped = dicom::load_source(&zip_frame.source).unwrap();
                    let ordinary = crate::dicom::load_path(&folder_frame.path).unwrap();
                    assert_eq!(zipped.instance_number(), ordinary.instance_number());
                    assert_eq!(zipped.hu(), ordinary.hu(), "{name}");
                    assert_eq!(zipped.pixel_spacing(), ordinary.pixel_spacing());
                    assert_eq!(
                        (zipped.columns(), zipped.rows()),
                        (ordinary.columns(), ordinary.rows())
                    );
                }
            }
        }

        let zip64 = index_archive(&root.join("zip64.zip")).unwrap();
        assert_eq!(zip64.series.len(), 1);
        assert_eq!(zip64.frame_count(), 1);
        let image = dicom::load_source(&zip64.series[0].frames[0].source).unwrap();
        assert_eq!(image.hu()[0], -1000.0);

        let charset = index_archive(&root.join("charset.zip")).unwrap();
        assert_eq!(charset.frame_count(), 3);

        let empty = index_archive(&root.join("empty.zip")).unwrap();
        assert!(empty.is_empty());
        assert_eq!(empty.skipped, 0);
        assert_eq!(series::NO_SERIES_MESSAGE, "Нет доступных серий");

        assert_eq!(
            index_archive(&root.join("invalid.zip")).unwrap_err(),
            LoadError::Corrupt
        );
        assert_eq!(
            index_archive(&root.join("encrypted.zip")).unwrap_err(),
            LoadError::Unsupported
        );
        let crc = index_archive(&root.join("crc-error.zip")).unwrap();
        assert_eq!(crc.series.len(), 1);
        assert_eq!(crc.frame_count(), 2);
        assert_eq!(crc.skipped, 2);

        for name in [
            "companion.zip",
            "companion-damaged.zip",
            "companion-unknown.zip",
        ] {
            let archive = index_archive(&root.join(name)).unwrap();
            assert_eq!(archive.series.len(), 1, "{name}");
            assert_eq!(archive.frame_count(), 1, "{name}");
            let expected_skipped = if name == "companion.zip" { 0 } else { 1 };
            assert_eq!(archive.skipped, expected_skipped, "{name}");
            let image = dicom::load_source(&archive.series[0].frames[0].source).unwrap();
            assert_eq!(image.hu()[0], -1000.0);
        }
    }

    #[test]
    #[ignore = "needs synthetic fixtures: set KDDV_N07_FIXTURES to the fixture root"]
    fn external_synthetic_two_dates_match_folder_zip_and_source_set() {
        use crate::series_list::SeriesKey;
        use crate::thumbnail::{
            decode_thumbnail_job, middle_frame_index, thumbnail_window, ThumbnailJob,
        };
        use std::collections::BTreeSet;

        let root = std::env::var_os("KDDV_N07_FIXTURES").expect("KDDV_N07_FIXTURES is not set");
        let root = PathBuf::from(root);
        let folder_path = root.join("two-dates");
        let zip_path = root.join("two-dates.zip");
        let folder = series::index_directory(&folder_path).unwrap();
        let archive = index_archive(&zip_path).unwrap();
        let cancel = CancelFlag::new();
        let set_paths = [folder_path, zip_path];
        let set = match open_sources(&set_paths, &cancel) {
            OpenResult::Ready(LoadedTarget::Directory(Ok(catalog))) => catalog,
            OpenResult::Ready(LoadedTarget::Directory(Err(error))) => {
                panic!("two-source open failed: {error:?}")
            }
            OpenResult::Ready(LoadedTarget::File(_)) => {
                panic!("two-source open returned a file")
            }
            OpenResult::Ready(LoadedTarget::Failed(_)) => {
                panic!("two-source open failed")
            }
            OpenResult::Cancelled => panic!("two-source open cancelled"),
        };
        assert_eq!(set.sources_total, 2);
        assert_eq!(set.sources_failed, 0);
        let expected: [(&str, usize, &str, &[f64]); 2] = [
            ("20240115", 2, "Synthetic older study", &[186.0, 196.0]),
            (
                "20240220",
                3,
                "Synthetic newer study",
                &[1186.0, 1196.0, 1206.0],
            ),
        ];
        assert_eq!(folder.series.len(), expected.len());
        assert_eq!(archive.series.len(), expected.len());
        assert_eq!(set.series.len(), expected.len());
        assert_eq!(archive.skipped, 0);
        assert_eq!(folder.skipped, 0);
        assert_eq!(
            set.skipped,
            folder.frame_count(),
            "overlap must be deduplicated"
        );
        for catalog in [&folder, &archive, &set] {
            assert_eq!(catalog.frame_count(), 5);
            for (series, (date, count, description, hus)) in
                catalog.series.iter().zip(expected.iter())
            {
                assert_eq!(series.study_date, series::StudyDate::Date((*date).into()));
                assert_eq!(series.series_number, Some(1));
                assert_eq!(series.series_description.as_deref(), Some(*description));
                assert_eq!(series.image_count(), *count);
                for (frame, hu) in series.frames.iter().zip(hus.iter()) {
                    let image = dicom::load_source(&frame.source).unwrap();
                    assert_eq!(image.hu()[0], *hu);
                }
            }
            let sops: BTreeSet<&str> = catalog
                .series
                .iter()
                .flat_map(|series| series.frames.iter())
                .map(|frame| frame.sop_instance_uid.as_str())
                .collect();
            assert_eq!(sops.len(), catalog.frame_count());
        }
        assert!(folder
            .series
            .iter()
            .flat_map(|series| series.frames.iter())
            .all(|frame| matches!(frame.source, FrameSource::File(_))));
        assert!(archive
            .series
            .iter()
            .flat_map(|series| series.frames.iter())
            .all(|frame| matches!(frame.source, FrameSource::Zip(_))));
        assert!(set
            .series
            .iter()
            .flat_map(|series| series.frames.iter())
            .all(|frame| matches!(frame.source, FrameSource::File(_))));

        let thumbnail = |catalog: &Catalog, series_index: usize| {
            let series = &catalog.series[series_index];
            let frame_index = middle_frame_index(series.frames.len()).unwrap();
            let job = ThumbnailJob {
                generation: 7,
                key: SeriesKey::new(series),
                frame_index,
                source: series.frames[frame_index].source.clone(),
            };
            decode_thumbnail_job(&job, &CancelFlag::new())
                .expect("thumbnail outcome")
                .result
                .expect("thumbnail")
        };
        for series_index in 0..expected.len() {
            let expected_gray =
                thumbnail_window().gray(if series_index == 0 { 186.0 } else { 1196.0 });
            let old_thumb = thumbnail(&folder, series_index);
            assert_eq!(thumbnail(&archive, series_index), old_thumb);
            assert_eq!(thumbnail(&set, series_index), old_thumb);
            assert!(old_thumb
                .pixels()
                .iter()
                .all(|&pixel| pixel == expected_gray));
        }
        assert_ne!(thumbnail(&folder, 0), thumbnail(&folder, 1));
    }

    fn spec(sop: &str, z: f64, first_pixel: u16) -> DicomSpec {
        let mut value = DicomSpec::new(sop, z);
        value.first_pixel = first_pixel;
        value
    }

    fn write_zip(path: &Path, inputs: &[ZipInput]) {
        std::fs::write(path, build_zip(inputs)).expect("write batch zip");
    }

    fn open_catalog(paths: &[PathBuf]) -> Catalog {
        let cancel = CancelFlag::new();
        match open_sources(paths, &cancel) {
            OpenResult::Ready(LoadedTarget::Directory(Ok(catalog))) => catalog,
            OpenResult::Ready(LoadedTarget::Directory(Err(error))) => {
                panic!("batch open failed: {error:?}")
            }
            OpenResult::Ready(other) => panic!("unexpected batch target: {other:?}"),
            OpenResult::Cancelled => panic!("unexpected cancellation"),
        }
    }

    #[test]
    fn batch_merges_folder_and_zip_with_overlap_split_and_repeat() {
        let temp = TempDir::new("batch-split");
        let folder = temp.0.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        let first = spec("1", 1.0, 1124);
        let second = spec("2", 2.0, 2124);
        let third = spec("3", 3.0, 3124);
        std::fs::write(folder.join("ct-1.dcm"), first.build()).unwrap();
        std::fs::write(folder.join("ct-2.dcm"), second.build()).unwrap();
        let zip_path = temp.0.join("second.zip");
        let mut duplicate = spec("2", 2.0, 2224);
        duplicate.series_description = Some("Duplicate copy".into());
        write_zip(
            &zip_path,
            &[
                ZipInput::deflate("ct-2.dcm", &duplicate.build()),
                ZipInput::deflate("ct-3.dcm", &third.build()),
                ZipInput::new("notes.txt", b"ignored"),
            ],
        );

        let catalog = open_catalog(&[zip_path.clone(), folder.clone()]);
        assert_eq!(catalog.sources_total, 2);
        assert_eq!(catalog.sources_failed, 0);
        assert!(!catalog.has_partial_failure());
        assert_eq!(catalog.series.len(), 1);
        assert_eq!(catalog.skipped, 1, "overlapping SOP must be kept once");
        let series = &catalog.series[0];
        let sops: Vec<&str> = series
            .frames
            .iter()
            .map(|frame| frame.sop_instance_uid.as_str())
            .collect();
        assert_eq!(
            sops,
            vec![
                "1.2.826.0.1.3680043.10.543.9.1.1",
                "1.2.826.0.1.3680043.10.543.9.1.2",
                "1.2.826.0.1.3680043.10.543.9.1.3",
            ]
        );
        assert!(matches!(series.frames[0].source, FrameSource::File(_)));
        assert!(matches!(series.frames[1].source, FrameSource::File(_)));
        assert!(matches!(series.frames[2].source, FrameSource::Zip(_)));
        let h0 = dicom::load_source(&series.frames[0].source).unwrap();
        let h1 = dicom::load_source(&series.frames[1].source).unwrap();
        let h2 = dicom::load_source(&series.frames[2].source).unwrap();
        assert_eq!(h0.hu()[0], 100.0);
        assert_eq!(h1.hu()[0], 1100.0);
        assert_eq!(h2.hu()[0], 2100.0);

        let reversed = open_catalog(&[folder.clone(), zip_path]);
        assert_eq!(
            catalog, reversed,
            "source order must not change the catalog"
        );

        let repeated = open_catalog(&[folder.clone(), folder]);
        assert_eq!(repeated.sources_total, 1);
        assert_eq!(repeated.series.len(), 1);
        assert_eq!(repeated.frame_count(), 2);
        assert_eq!(repeated.skipped, 0);
    }

    #[test]
    fn batch_keeps_studies_separate_with_same_day_and_numbers() {
        let temp = TempDir::new("batch-studies");
        let archive = temp.0.join("studies.zip");
        let mut a1 = spec("101", 0.0, 1024);
        a1.study = "1.2.826.0.1.3680043.10.543.20.1".into();
        a1.series = "1.2.826.0.1.3680043.10.543.20.1.1".into();
        a1.series_number = 1;
        a1.study_date = Some("20240115".into());
        let mut a2 = spec("102", 1.0, 1025);
        a2.study = "1.2.826.0.1.3680043.10.543.20.1".into();
        a2.series = "1.2.826.0.1.3680043.10.543.20.1.1".into();
        a2.series_number = 1;
        a2.study_date = Some("20240115".into());
        let mut b1 = spec("201", 0.0, 1026);
        b1.study = "1.2.826.0.1.3680043.10.543.20.2".into();
        b1.series = "1.2.826.0.1.3680043.10.543.20.1.1".into();
        b1.series_number = 1;
        b1.study_date = Some("20240115".into());
        let mut c1 = spec("301", 0.0, 1027);
        c1.study = "1.2.826.0.1.3680043.10.543.20.3".into();
        c1.series = "1.2.826.0.1.3680043.10.543.20.3.1".into();
        c1.series_number = 1;
        c1.study_date = Some("20240220".into());
        write_zip(
            &archive,
            &[
                ZipInput::new("a2.dcm", &a2.build()),
                ZipInput::new("b1.dcm", &b1.build()),
                ZipInput::new("a1.dcm", &a1.build()),
                ZipInput::new("c1.dcm", &c1.build()),
            ],
        );

        let catalog = open_catalog(&[archive]);
        assert_eq!(catalog.sources_total, 1);
        assert_eq!(catalog.series.len(), 3);
        let studies: Vec<(&str, usize)> = catalog
            .series
            .iter()
            .map(|series| (series.study_instance_uid.as_str(), series.image_count()))
            .collect();
        assert_eq!(
            studies,
            vec![
                ("1.2.826.0.1.3680043.10.543.20.1", 2),
                ("1.2.826.0.1.3680043.10.543.20.2", 1),
                ("1.2.826.0.1.3680043.10.543.20.3", 1),
            ]
        );
        assert_eq!(
            catalog.series[0].study_date,
            series::StudyDate::Date("20240115".into())
        );
        assert_eq!(
            catalog.series[1].study_date,
            series::StudyDate::Date("20240115".into())
        );
        assert_eq!(
            catalog.series[2].study_date,
            series::StudyDate::Date("20240220".into())
        );
        assert_eq!(
            catalog.series[0]
                .frames
                .iter()
                .map(|frame| frame.sop_instance_uid.as_str())
                .collect::<Vec<_>>(),
            vec![
                "1.2.826.0.1.3680043.10.543.9.1.101",
                "1.2.826.0.1.3680043.10.543.9.1.102",
            ]
        );
        assert!(catalog.series[1].frames[0]
            .sop_instance_uid
            .ends_with(".201"));
        assert!(catalog.series[2].frames[0]
            .sop_instance_uid
            .ends_with(".301"));
    }

    #[test]
    fn batch_reports_partial_failure_and_rejects_all_failed_or_empty_sets() {
        let temp = TempDir::new("batch-failures");
        let valid = temp.0.join("valid.zip");
        write_zip(
            &valid,
            &[ZipInput::new("ct.dcm", &spec("9", 0.0, 24).build())],
        );
        let bad = temp.0.join("bad.zip");
        std::fs::write(&bad, b"not ZIP").unwrap();
        let missing = temp.0.join("missing.zip");

        let catalog = open_catalog(&[valid.clone(), bad.clone(), missing.clone()]);
        assert_eq!(catalog.sources_total, 3);
        assert_eq!(catalog.sources_failed, 2);
        assert!(catalog.has_partial_failure());
        assert_eq!(catalog.series.len(), 1);
        assert_eq!(catalog.frame_count(), 1);
        let image = dicom::load_source(&catalog.series[0].frames[0].source).unwrap();
        assert_eq!(image.hu()[0], -1000.0);

        let cancel = CancelFlag::new();
        match open_sources(&[bad.clone(), missing.clone()], &cancel) {
            OpenResult::Ready(LoadedTarget::Directory(Err(error))) => {
                assert_eq!(error, LoadError::Corrupt);
            }
            _ => panic!("all failed sources must return a clear error"),
        }

        let plain = temp.0.join("plain.dcm");
        std::fs::write(&plain, b"not DICOM").unwrap();
        match open_sources(&[bad, plain], &cancel) {
            OpenResult::Ready(LoadedTarget::Directory(Err(error))) => {
                assert_eq!(error, LoadError::Corrupt);
            }
            _ => panic!("an unreadable single-file source must fail clearly"),
        }

        let empty = temp.0.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let catalog = open_catalog(&[empty]);
        assert!(catalog.is_empty());
        assert_eq!(catalog.sources_total, 1);
        assert_eq!(catalog.sources_failed, 0);
    }

    #[test]
    fn batch_progress_and_cancellation_cover_the_whole_set() {
        let temp = TempDir::new("batch-progress");
        let folder = temp.0.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("ct.dcm"), spec("41", 0.0, 24).build()).unwrap();
        std::fs::write(folder.join("notes.txt"), b"ignored").unwrap();
        let archive = temp.0.join("more.zip");
        write_zip(
            &archive,
            &[
                ZipInput::new("p2.dcm", &spec("42", 1.0, 24).build()),
                ZipInput::deflate("p3.dcm", &spec("43", 2.0, 24).build()),
                ZipInput::new("readme.txt", b"ignored in zip"),
            ],
        );
        let paths = [folder.clone(), archive.clone()];

        let cancel = CancelFlag::new();
        let progress = OpenProgress::new();
        progress.reset(9);
        let notifications = AtomicUsize::new(0);
        let result = open_sources_with_progress(
            &paths,
            9,
            &progress,
            &|| {
                notifications.fetch_add(1, Ordering::Relaxed);
            },
            &cancel,
        );
        assert!(matches!(
            result,
            OpenResult::Ready(LoadedTarget::Directory(Ok(_)))
        ));
        let snapshot = progress.snapshot();
        assert_eq!(snapshot.generation, 9);
        assert_eq!(snapshot.total, Some(4));
        assert_eq!(snapshot.done, 4);
        assert!(notifications.load(Ordering::Relaxed) > 0);

        let cancel = CancelFlag::new();
        let progress = OpenProgress::new();
        progress.reset(3);
        let result = open_sources_with_progress(
            &paths,
            3,
            &progress,
            &|| {
                if progress.snapshot().done >= 1 {
                    cancel.cancel();
                }
            },
            &cancel,
        );
        assert!(matches!(result, OpenResult::Cancelled));
        assert_eq!(progress.snapshot().done, 1);

        let cancelled = CancelFlag::new();
        cancelled.cancel();
        assert!(matches!(
            open_sources(&paths, &cancelled),
            OpenResult::Cancelled
        ));
    }

    #[test]
    fn batch_rejects_too_many_sources() {
        let cancel = CancelFlag::new();
        let paths: Vec<PathBuf> = (0..=crate::source::MAX_BATCH_SOURCES)
            .map(|index| PathBuf::from(format!("/not/here/{index}")))
            .collect();
        match open_sources(&paths, &cancel) {
            OpenResult::Ready(LoadedTarget::Directory(Err(LoadError::TooLarge))) => {}
            _ => panic!("source count limit must reject the batch"),
        }
    }
}
