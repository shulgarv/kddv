//! Frame sources shared by ordinary files and ZIP archive entries.

use std::cmp::Ordering;
use std::path::PathBuf;

/// Aggregate limits for opening several sources in one batch. Per-archive
/// ZIP limits and per-file decoder limits remain unchanged.
pub const MAX_BATCH_SOURCES: usize = 64;
pub const MAX_BATCH_ENTRIES: usize = 100_000;
pub const MAX_BATCH_BYTES: u64 = 8 * 1024 * 1024 * 1024;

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

impl PartialOrd for FrameSource {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Deterministic source key: files compare by their full path, ZIP entries
/// by archive, normalized entry name and central-directory index. This keeps
/// duplicate resolution and frame ordering independent of the order in which
/// sources were selected or opened.
impl Ord for FrameSource {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (FrameSource::File(a), FrameSource::File(b)) => a.cmp(b),
            (FrameSource::File(_), FrameSource::Zip(_)) => Ordering::Less,
            (FrameSource::Zip(_), FrameSource::File(_)) => Ordering::Greater,
            (FrameSource::Zip(a), FrameSource::Zip(b)) => a
                .archive
                .cmp(&b.archive)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.index.cmp(&b.index)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BudgetState {
    entries: usize,
    bytes: u64,
}

/// Shared accounting for one batch open attempt. Snapshots make a failed
/// source transactional: its partial charges are returned to the batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceBudget {
    entries: usize,
    bytes: u64,
    max_entries: usize,
    max_bytes: u64,
}

impl Default for SourceBudget {
    fn default() -> Self {
        Self::new()
    }
}

impl SourceBudget {
    pub fn new() -> Self {
        Self::with_limits(MAX_BATCH_ENTRIES, MAX_BATCH_BYTES)
    }

    pub fn with_limits(max_entries: usize, max_bytes: u64) -> Self {
        Self {
            entries: 0,
            bytes: 0,
            max_entries,
            max_bytes,
        }
    }

    pub fn state(&self) -> BudgetState {
        BudgetState {
            entries: self.entries,
            bytes: self.bytes,
        }
    }

    pub fn restore(&mut self, state: BudgetState) {
        self.entries = state.entries;
        self.bytes = state.bytes;
    }

    pub fn try_reserve(&mut self, entries: usize, bytes: u64) -> bool {
        let Some(next_entries) = self.entries.checked_add(entries) else {
            return false;
        };
        let Some(next_bytes) = self.bytes.checked_add(bytes) else {
            return false;
        };
        if next_entries > self.max_entries || next_bytes > self.max_bytes {
            return false;
        }
        self.entries = next_entries;
        self.bytes = next_bytes;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(archive: &str, name: &str, index: usize) -> ZipEntryRef {
        ZipEntryRef {
            archive: PathBuf::from(archive),
            index,
            name: PathBuf::from(name),
            method: ZipMethod::Stored,
            data_offset: 0,
            compressed_size: 0,
            uncompressed_size: 0,
            crc32: 0,
        }
    }

    #[test]
    fn frame_source_order_is_independent_of_listing_order() {
        let mut sources = vec![
            FrameSource::Zip(entry("b.zip", "ct.dcm", 1)),
            FrameSource::File(PathBuf::from("a.dcm")),
            FrameSource::Zip(entry("a.zip", "ct.dcm", 2)),
            FrameSource::Zip(entry("a.zip", "ct.dcm", 1)),
        ];
        sources.sort();
        let keys: Vec<_> = sources
            .iter()
            .map(|source| match source {
                FrameSource::File(path) => format!("F:{}", path.display()),
                FrameSource::Zip(entry) => format!(
                    "Z:{}:{}:{}",
                    entry.archive.display(),
                    entry.name.display(),
                    entry.index
                ),
            })
            .collect();
        assert_eq!(
            keys,
            vec![
                "F:a.dcm",
                "Z:a.zip:ct.dcm:1",
                "Z:a.zip:ct.dcm:2",
                "Z:b.zip:ct.dcm:1",
            ]
        );
    }

    #[test]
    fn budget_limits_entries_bytes_and_restores_snapshots() {
        let mut budget = SourceBudget::with_limits(2, 10);
        let before = budget.state();
        assert!(budget.try_reserve(1, 4));
        assert!(!budget.try_reserve(2, 0));
        assert!(!budget.try_reserve(0, 7));
        assert_eq!(
            budget.state(),
            BudgetState {
                entries: 1,
                bytes: 4
            }
        );
        budget.restore(before);
        assert!(budget.try_reserve(2, 10));
        assert!(!budget.try_reserve(0, 1));
    }
}
