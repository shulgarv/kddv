//! Built-in file/folder picker model and asynchronous directory listing,
//! independent of egui.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::cancel::CancelFlag;
use crate::dicom::LoadError;
use crate::open::is_zip_path;
use crate::pool::{JobFn, LatestPool};

/// Kind of entry shown in the picker. Folders always sort before files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Directory,
    File,
}

/// One entry of a listed directory. The real `PathBuf` is kept, never rebuilt
/// from the displayed text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: OsString,
    pub path: PathBuf,
    pub kind: EntryKind,
}

impl Entry {
    pub fn display_name(&self) -> String {
        self.name.to_string_lossy().into_owned()
    }
}

/// What activating the selected entry does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerActivate {
    OpenFile(PathBuf),
    EnterDirectory(PathBuf),
}

/// Outcome of listing one directory. `None` from the worker means cancelled.
pub fn list_directory(path: &Path, cancel: &CancelFlag) -> Option<Result<Vec<Entry>, LoadError>> {
    if cancel.is_cancelled() {
        return None;
    }
    let read_dir = match std::fs::read_dir(path) {
        Ok(read_dir) => read_dir,
        Err(_) => return Some(Err(LoadError::Io)),
    };
    let mut entries = Vec::new();
    for item in read_dir {
        if cancel.is_cancelled() {
            return None;
        }
        let Ok(entry) = item else {
            continue;
        };
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        let kind = if file_type.is_dir() {
            EntryKind::Directory
        } else if file_type.is_file() {
            if !is_zip_path(&path) {
                continue;
            }
            EntryKind::File
        } else {
            continue;
        };
        entries.push(Entry {
            path,
            name: entry.file_name(),
            kind,
        });
    }
    if cancel.is_cancelled() {
        return None;
    }
    entries.sort_by(|a, b| {
        let rank = |kind| match kind {
            EntryKind::Directory => 0u8,
            EntryKind::File => 1u8,
        };
        rank(a.kind)
            .cmp(&rank(b.kind))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.path.cmp(&b.path))
    });
    if cancel.is_cancelled() {
        return None;
    }
    Some(Ok(entries))
}

/// Persistent bounded pool for directory listing requests.
pub struct ListPool {
    pool: LatestPool<PathBuf, Result<Vec<Entry>, LoadError>>,
}

impl ListPool {
    pub fn spawn(wake: impl Fn() + Send + Sync + 'static) -> Option<Self> {
        let job: JobFn<PathBuf, Result<Vec<Entry>, LoadError>> =
            Arc::new(|path, cancel| list_directory(path, cancel));
        LatestPool::spawn("kddv-list", 2, wake, job).map(|pool| Self { pool })
    }

    pub fn submit(&self, id: u64, path: PathBuf) {
        self.pool.submit(id, path);
    }

    pub fn take_result(&self) -> Option<(u64, Result<Vec<Entry>, LoadError>)> {
        self.pool.take_result()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingRequest {
    id: u64,
    preserve_selection: Option<PathBuf>,
}

/// Selection and navigation state of the built-in picker.
pub struct PickerModel {
    current: PathBuf,
    entries: Vec<Entry>,
    selected: Option<usize>,
    /// Marked sources keyed by full path, so list refreshes and directory
    /// changes never move a mark to another row with the same name.
    marked: BTreeSet<PathBuf>,
    error: Option<&'static str>,
    last_good: Option<PathBuf>,
    pending: Option<PendingRequest>,
    next_id: u64,
    listed: bool,
}

impl PickerModel {
    pub fn new(start: PathBuf) -> Self {
        Self {
            current: start,
            entries: Vec::new(),
            selected: None,
            marked: BTreeSet::new(),
            error: None,
            last_good: None,
            pending: None,
            next_id: 0,
            listed: false,
        }
    }

    pub fn current_path(&self) -> &Path {
        &self.current
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
        self.selected.and_then(|index| self.entries.get(index))
    }

    pub fn is_marked(&self, path: &Path) -> bool {
        self.marked.contains(path)
    }

    pub fn has_marks(&self) -> bool {
        !self.marked.is_empty()
    }

    pub fn marked_count(&self) -> usize {
        self.marked.len()
    }

    /// Marked sources in deterministic path order, independent of the order
    /// in which they were toggled or listed.
    pub fn marked_paths(&self) -> Vec<PathBuf> {
        self.marked.iter().cloned().collect()
    }

    /// Toggle a mark without changing focus. Returns true when the mark state
    /// changed (an existing path is unmarked, a new path is marked).
    pub fn toggle_mark(&mut self, path: &Path) -> bool {
        if !self.marked.remove(path) {
            self.marked.insert(path.to_path_buf());
        }
        true
    }

    /// Toggle the focused entry's mark while keeping the selection in place.
    pub fn toggle_mark_selected(&mut self) -> bool {
        let Some(path) = self.selected_entry().map(|entry| entry.path.clone()) else {
            return false;
        };
        self.toggle_mark(&path)
    }

    pub fn clear_marks(&mut self) -> bool {
        if self.marked.is_empty() {
            return false;
        }
        self.marked.clear();
        true
    }

    /// Take the marked sources and clear the selection so an open action never
    /// leaves hidden marks behind.
    pub fn take_marked(&mut self) -> Vec<PathBuf> {
        let paths: Vec<PathBuf> = self.marked.iter().cloned().collect();
        self.marked.clear();
        paths
    }

    pub fn error_message(&self) -> Option<&'static str> {
        self.error
    }

    pub fn is_loading(&self) -> bool {
        self.pending.is_some()
    }

    pub fn is_listed(&self) -> bool {
        self.listed
    }

    pub fn is_pending(&self, id: u64) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.id == id)
    }

    pub fn last_good(&self) -> Option<&Path> {
        self.last_good.as_deref()
    }

    /// Start an asynchronous listing request. The path becomes the current
    /// one immediately so Backspace and errors still have a concrete folder.
    pub fn request(&mut self, path: PathBuf) -> u64 {
        let preserve_selection = if path == self.current {
            self.selected_entry().map(|entry| entry.path.clone())
        } else {
            None
        };
        self.next_id += 1;
        let id = self.next_id;
        self.current = path;
        self.entries.clear();
        self.selected = None;
        self.error = None;
        self.listed = false;
        self.pending = Some(PendingRequest {
            id,
            preserve_selection,
        });
        id
    }

    /// Apply a listing result only if it belongs to the newest request.
    /// Returns true when the model changed.
    pub fn apply_result(&mut self, id: u64, result: Result<Vec<Entry>, LoadError>) -> bool {
        let Some(pending) = &self.pending else {
            return false;
        };
        if pending.id != id {
            return false;
        }
        let pending = self.pending.take().expect("pending request checked");
        self.listed = true;
        match result {
            Ok(entries) => {
                self.last_good = Some(self.current.clone());
                let preserved = pending
                    .preserve_selection
                    .and_then(|path| entries.iter().position(|entry| entry.path == path));
                self.entries = entries;
                self.selected = if self.entries.is_empty() {
                    None
                } else {
                    Some(preserved.unwrap_or(0))
                };
                self.error = None;
            }
            Err(error) => {
                self.entries.clear();
                self.selected = None;
                self.error = Some(error.message());
            }
        }
        true
    }

    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.entries.len() || self.selected == Some(index) {
            return false;
        }
        self.selected = Some(index);
        true
    }

    /// Move selection by `delta` rows, clamped to the list bounds.
    pub fn move_selection(&mut self, delta: i32) -> bool {
        if delta == 0 || self.entries.is_empty() {
            return false;
        }
        let count = self.entries.len();
        let current = self.selected.unwrap_or(0) as i64;
        let next = (current + i64::from(delta)).clamp(0, (count - 1) as i64) as usize;
        if self.selected == Some(next) {
            return false;
        }
        self.selected = Some(next);
        true
    }

    pub fn activate_selected(&self) -> Option<PickerActivate> {
        let entry = self.selected_entry()?;
        Some(match entry.kind {
            EntryKind::Directory => PickerActivate::EnterDirectory(entry.path.clone()),
            EntryKind::File => PickerActivate::OpenFile(entry.path.clone()),
        })
    }

    pub fn selected_file(&self) -> Option<PathBuf> {
        let entry = self.selected_entry()?;
        (entry.kind == EntryKind::File).then(|| entry.path.clone())
    }

    pub fn selected_directory(&self) -> Option<PathBuf> {
        let entry = self.selected_entry()?;
        (entry.kind == EntryKind::Directory).then(|| entry.path.clone())
    }

    pub fn current_folder(&self) -> PathBuf {
        self.current.clone()
    }

    /// Parent directory for Backspace, or `None` at the filesystem root.
    pub fn up_target(&self) -> Option<PathBuf> {
        let parent = self.current.parent()?;
        if parent.as_os_str().is_empty() || parent == self.current {
            None
        } else {
            Some(parent.to_path_buf())
        }
    }

    /// Previous successfully listed directory for the "back" action.
    pub fn back_target(&self) -> Option<PathBuf> {
        let last = self.last_good.as_ref()?;
        (*last != self.current).then(|| last.clone())
    }
}

/// Home directory from the environment without touching the filesystem.
pub fn home_directory() -> Option<PathBuf> {
    #[cfg(windows)]
    let candidate = std::env::var_os("USERPROFILE");
    #[cfg(not(windows))]
    let candidate = std::env::var_os("HOME");
    candidate
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Pick the first directory to show and an optional fallback if listing it
/// fails: home when available, otherwise the current working directory.
pub fn start_candidates(home: Option<PathBuf>, cwd: Option<PathBuf>) -> (PathBuf, Option<PathBuf>) {
    match (home, cwd) {
        (Some(home), Some(cwd)) if home != cwd => (home, Some(cwd)),
        (Some(home), _) => (home, None),
        (None, Some(cwd)) => (cwd, None),
        (None, None) => (PathBuf::from("."), None),
    }
}

pub fn start_directories() -> (PathBuf, Option<PathBuf>) {
    start_candidates(home_directory(), std::env::current_dir().ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("kddv-picker-{tag}-{}-{id}", std::process::id()));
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

    fn entry(name: &str, kind: EntryKind) -> Entry {
        Entry {
            name: OsString::from(name),
            path: PathBuf::from(format!("/data/{name}")),
            kind,
        }
    }

    #[test]
    fn listing_keeps_folders_and_zip_case_insensitively_and_skips_other_files() {
        let temp = TempDir::new("sort");
        std::fs::create_dir_all(temp.0.join("zeta")).unwrap();
        std::fs::create_dir_all(temp.0.join("alpha")).unwrap();
        for name in [
            "read.ZIP",
            "scan.zip",
            "image.dcm",
            "ignore.txt",
            "archive.zip.txt",
        ] {
            std::fs::write(temp.0.join(name), b"x").unwrap();
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(temp.0.join("ignore.txt"), temp.0.join("link-file"))
                .unwrap();
            std::os::unix::fs::symlink(temp.0.join("alpha"), temp.0.join("link-dir")).unwrap();
        }
        let entries = list_directory(&temp.0, &CancelFlag::new())
            .unwrap()
            .expect("listing succeeded");
        let names: Vec<String> = entries.iter().map(Entry::display_name).collect();
        assert_eq!(names, vec!["alpha", "zeta", "read.ZIP", "scan.zip"]);
        assert_eq!(entries[0].kind, EntryKind::Directory);
        assert_eq!(entries[2].kind, EntryKind::File);
        assert_eq!(entries[2].path, temp.0.join("read.ZIP"));
    }

    #[test]
    fn listing_empty_directory_and_inaccessible_directory() {
        let temp = TempDir::new("empty");
        let empty = list_directory(&temp.0, &CancelFlag::new())
            .unwrap()
            .expect("empty listing succeeds");
        assert!(empty.is_empty());

        let missing = list_directory(&temp.0.join("missing"), &CancelFlag::new())
            .expect("missing directory returns a result");
        assert!(matches!(missing, Err(LoadError::Io)));

        let file = temp.0.join("not-a-directory");
        std::fs::write(&file, b"x").unwrap();
        let not_directory =
            list_directory(&file, &CancelFlag::new()).expect("file path returns a result");
        assert!(matches!(not_directory, Err(LoadError::Io)));
    }

    #[test]
    fn filtering_preserves_focus_and_marks_by_full_path() {
        let temp = TempDir::new("filtered-indices");
        std::fs::create_dir_all(temp.0.join("alpha")).unwrap();
        std::fs::create_dir_all(temp.0.join("zeta")).unwrap();
        for name in ["read.ZIP", "scan.zip", "ignore.txt", "image.dcm"] {
            std::fs::write(temp.0.join(name), b"x").unwrap();
        }
        let mut picker = PickerModel::new(temp.0.clone());
        let id = picker.request(temp.0.clone());
        let entries = list_directory(&temp.0, &CancelFlag::new())
            .unwrap()
            .expect("listing succeeded");
        assert!(picker.apply_result(id, Ok(entries)));
        assert_eq!(
            picker
                .entries()
                .iter()
                .map(Entry::display_name)
                .collect::<Vec<_>>(),
            vec!["alpha", "zeta", "read.ZIP", "scan.zip"]
        );
        assert!(picker.move_selection(2));
        assert!(picker.toggle_mark_selected());
        assert!(picker.is_marked(&temp.0.join("read.ZIP")));
        assert!(!picker.is_marked(&temp.0.join("scan.zip")));
        picker.select(0);
        assert!(picker.toggle_mark_selected());
        picker.select(2);

        std::fs::write(temp.0.join("aaa.txt"), b"x").unwrap();
        std::fs::write(temp.0.join("aaa.ZIP"), b"x").unwrap();
        let id = picker.request(temp.0.clone());
        let entries = list_directory(&temp.0, &CancelFlag::new())
            .unwrap()
            .expect("listing succeeded");
        assert!(picker.apply_result(id, Ok(entries)));
        assert_eq!(
            picker
                .entries()
                .iter()
                .map(Entry::display_name)
                .collect::<Vec<_>>(),
            vec!["alpha", "zeta", "aaa.ZIP", "read.ZIP", "scan.zip"]
        );
        assert_eq!(picker.selected(), Some(3));
        assert_eq!(
            picker.selected_entry().map(|entry| entry.path.clone()),
            Some(temp.0.join("read.ZIP"))
        );
        assert!(picker.is_marked(&temp.0.join("alpha")));
        assert!(picker.is_marked(&temp.0.join("read.ZIP")));
        assert!(!picker.is_marked(&temp.0.join("aaa.ZIP")));
        assert_eq!(
            picker.marked_paths(),
            vec![temp.0.join("alpha"), temp.0.join("read.ZIP")]
        );
    }

    #[test]
    fn damaged_zip_is_listed_without_reading_and_open_reports_corruption() {
        let temp = TempDir::new("damaged-zip");
        std::fs::write(temp.0.join("broken.ZIP"), b"not a ZIP").unwrap();
        std::fs::write(temp.0.join("ignored.dcm"), b"not a DICOM").unwrap();
        let entries = list_directory(&temp.0, &CancelFlag::new())
            .unwrap()
            .expect("listing succeeds without opening the archive");
        assert_eq!(
            entries.iter().map(Entry::display_name).collect::<Vec<_>>(),
            vec!["broken.ZIP"]
        );
        let broken = temp.0.join("broken.ZIP");
        match crate::open::open_path(&broken, &CancelFlag::new()) {
            crate::open::OpenResult::Ready(crate::open::LoadedTarget::Directory(Err(error))) => {
                assert_eq!(error, LoadError::Corrupt);
            }
            _ => panic!("unexpected damaged archive result"),
        }
    }

    #[test]
    fn cancelled_listing_returns_none_before_publication() {
        let temp = TempDir::new("cancel");
        for index in 0..10 {
            std::fs::write(temp.0.join(format!("f{index}")), b"x").unwrap();
        }
        let cancel = CancelFlag::new();
        cancel.cancel();
        assert!(list_directory(&temp.0, &cancel).is_none());
    }

    #[test]
    fn navigation_clamps_selection_and_starts_in_folder() {
        let mut picker = PickerModel::new(PathBuf::from("/data"));
        let id = picker.request(PathBuf::from("/data"));
        assert!(picker.apply_result(
            id,
            Ok(vec![
                entry("alpha", EntryKind::Directory),
                entry("zeta", EntryKind::Directory),
                entry("a.dcm", EntryKind::File),
            ])
        ));
        assert_eq!(picker.selected(), Some(0));
        assert!(!picker.move_selection(-1));
        assert_eq!(picker.selected(), Some(0));
        assert!(picker.move_selection(1));
        assert!(picker.move_selection(1));
        assert_eq!(picker.selected(), Some(2));
        assert!(!picker.move_selection(1));
        assert_eq!(
            picker.activate_selected(),
            Some(PickerActivate::OpenFile(PathBuf::from("/data/a.dcm")))
        );
        assert_eq!(picker.selected_file(), Some(PathBuf::from("/data/a.dcm")));
        assert_eq!(picker.current_folder(), PathBuf::from("/data"));

        picker.select(0);
        assert_eq!(
            picker.activate_selected(),
            Some(PickerActivate::EnterDirectory(PathBuf::from("/data/alpha")))
        );
        assert_eq!(picker.selected_file(), None);
    }

    #[test]
    fn empty_folder_keeps_no_selection_and_does_not_open_file() {
        let mut picker = PickerModel::new(PathBuf::from("/empty"));
        let id = picker.request(PathBuf::from("/empty"));
        assert!(picker.apply_result(id, Ok(Vec::new())));
        assert_eq!(picker.selected(), None);
        assert!(!picker.move_selection(1));
        assert_eq!(picker.activate_selected(), None);
        assert_eq!(picker.selected_file(), None);
    }

    #[test]
    fn up_and_back_work_after_access_error() {
        let mut picker = PickerModel::new(PathBuf::from("/home/user"));
        let id = picker.request(PathBuf::from("/home/user"));
        assert!(picker.apply_result(id, Ok(vec![entry("secret", EntryKind::Directory)])));
        // Enter an inaccessible subdirectory.
        let id = picker.request(PathBuf::from("/home/user/secret"));
        assert!(picker.is_loading());
        assert!(picker.apply_result(id, Err(LoadError::Io)));
        assert_eq!(picker.current_path(), Path::new("/home/user/secret"));
        assert_eq!(picker.error_message(), Some(LoadError::Io.message()));
        assert_eq!(picker.up_target(), Some(PathBuf::from("/home/user")));
        assert_eq!(picker.back_target(), Some(PathBuf::from("/home/user")));

        // Back to the last good directory.
        let back = picker.back_target().unwrap();
        let id = picker.request(back);
        assert!(picker.apply_result(id, Ok(vec![entry("secret", EntryKind::Directory)])));
        assert_eq!(picker.current_path(), Path::new("/home/user"));
        assert_eq!(picker.error_message(), None);

        // Root has no parent.
        let root = PickerModel::new(PathBuf::from("/"));
        assert_eq!(root.up_target(), None);
    }

    #[test]
    fn stale_listing_cannot_replace_newer_request() {
        let mut picker = PickerModel::new(PathBuf::from("/a"));
        let first = picker.request(PathBuf::from("/a"));
        let second = picker.request(PathBuf::from("/b"));
        assert!(second > first);
        assert!(!picker.apply_result(first, Ok(vec![entry("old", EntryKind::File)])));
        assert_eq!(picker.current_path(), Path::new("/b"));
        assert!(picker.is_loading());

        assert!(picker.apply_result(second, Ok(vec![entry("new", EntryKind::File)])));
        assert_eq!(picker.current_path(), Path::new("/b"));
        assert_eq!(picker.entries().len(), 1);
        assert_eq!(picker.entries()[0].display_name(), "new");

        // An even later old id is still ignored.
        assert!(!picker.apply_result(first, Err(LoadError::Io)));
        assert_eq!(picker.error_message(), None);
        assert_eq!(picker.entries().len(), 1);
    }

    #[test]
    fn refresh_same_folder_preserves_selected_entry() {
        let mut picker = PickerModel::new(PathBuf::from("/data"));
        let id = picker.request(PathBuf::from("/data"));
        assert!(picker.apply_result(
            id,
            Ok(vec![
                entry("a", EntryKind::File),
                entry("b", EntryKind::File),
            ])
        ));
        picker.select(1);
        let id = picker.request(PathBuf::from("/data"));
        assert!(picker.apply_result(
            id,
            Ok(vec![
                entry("a", EntryKind::File),
                entry("b", EntryKind::File),
                entry("c", EntryKind::File),
            ])
        ));
        assert_eq!(picker.selected(), Some(1));
        assert_eq!(picker.selected_entry().unwrap().display_name(), "b");
    }

    #[test]
    fn marks_are_independent_of_focus_refresh_and_directory_changes() {
        let mut picker = PickerModel::new(PathBuf::from("/data"));
        let id = picker.request(PathBuf::from("/data"));
        assert!(picker.apply_result(
            id,
            Ok(vec![
                entry("alpha", EntryKind::Directory),
                entry("a.dcm", EntryKind::File),
                entry("same.dcm", EntryKind::File),
            ])
        ));
        assert_eq!(picker.selected(), Some(0));
        assert!(!picker.has_marks());
        assert!(picker.toggle_mark_selected());
        assert!(picker.is_marked(Path::new("/data/alpha")));
        assert_eq!(picker.selected(), Some(0), "marking must not move focus");
        assert_eq!(picker.marked_count(), 1);

        // Focus can move independently; Ctrl+click style toggles another path
        // without changing the focused row.
        picker.select(2);
        assert!(picker.toggle_mark(Path::new("/data/same.dcm")));
        assert_eq!(picker.selected(), Some(2));
        assert_eq!(
            picker.marked_paths(),
            vec![
                PathBuf::from("/data/alpha"),
                PathBuf::from("/data/same.dcm"),
            ]
        );

        // Refresh with a reordering and a different entry having the same name
        // keeps marks on full paths, not indices or names.
        let id = picker.request(PathBuf::from("/data"));
        assert!(picker.apply_result(
            id,
            Ok(vec![
                entry("new.dcm", EntryKind::File),
                entry("same.dcm", EntryKind::File),
            ])
        ));
        assert!(picker.is_marked(Path::new("/data/alpha")));
        assert!(picker.is_marked(Path::new("/data/same.dcm")));
        assert!(!picker.is_marked(Path::new("/data/new.dcm")));

        // Entering another folder preserves marks from both directories.
        let id = picker.request(PathBuf::from("/other"));
        assert!(picker.apply_result(id, Ok(vec![entry("third.dcm", EntryKind::File)])));
        assert!(picker.toggle_mark(Path::new("/other/third.dcm")));
        assert_eq!(picker.marked_count(), 3);
        assert_eq!(
            picker.marked_paths(),
            vec![
                PathBuf::from("/data/alpha"),
                PathBuf::from("/data/same.dcm"),
                PathBuf::from("/other/third.dcm"),
            ]
        );

        // Toggling the same source twice removes it and never doubles it.
        assert!(picker.toggle_mark(Path::new("/data/alpha")));
        assert!(!picker.is_marked(Path::new("/data/alpha")));
        assert_eq!(picker.marked_count(), 2);
        let taken = picker.take_marked();
        assert_eq!(
            taken,
            vec![
                PathBuf::from("/data/same.dcm"),
                PathBuf::from("/other/third.dcm"),
            ]
        );
        assert!(!picker.has_marks());
        assert!(!picker.clear_marks());
    }

    #[test]
    fn marks_ignore_empty_focus_and_respect_selected_directory() {
        let mut picker = PickerModel::new(PathBuf::from("/data"));
        let id = picker.request(PathBuf::from("/data"));
        assert!(picker.apply_result(id, Ok(Vec::new())));
        assert!(!picker.toggle_mark_selected());
        assert!(!picker.has_marks());
        assert_eq!(picker.selected_directory(), None);

        let id = picker.request(PathBuf::from("/data"));
        assert!(picker.apply_result(
            id,
            Ok(vec![
                entry("alpha", EntryKind::Directory),
                entry("a.dcm", EntryKind::File),
            ])
        ));
        assert_eq!(
            picker.selected_directory(),
            Some(PathBuf::from("/data/alpha"))
        );
        picker.select(1);
        assert_eq!(picker.selected_directory(), None);
    }

    #[test]
    fn start_prefers_home_and_falls_back_to_cwd() {
        let (start, fallback) = start_candidates(
            Some(PathBuf::from("/home/user")),
            Some(PathBuf::from("/work")),
        );
        assert_eq!(start, PathBuf::from("/home/user"));
        assert_eq!(fallback, Some(PathBuf::from("/work")));

        let (start, fallback) = start_candidates(None, Some(PathBuf::from("/work")));
        assert_eq!(start, PathBuf::from("/work"));
        assert_eq!(fallback, None);

        let (start, fallback) =
            start_candidates(Some(PathBuf::from("/same")), Some(PathBuf::from("/same")));
        assert_eq!(start, PathBuf::from("/same"));
        assert_eq!(fallback, None);
    }
}
