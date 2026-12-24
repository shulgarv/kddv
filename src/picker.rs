//! Built-in file/folder picker model and asynchronous directory listing,
//! independent of egui.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::cancel::CancelFlag;
use crate::dicom::LoadError;
use crate::open::is_zip_path;
use crate::pool::{JobFn, LatestPool};

/// Kind of entry shown in the picker.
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
        let modified = entry.metadata().and_then(|meta| meta.modified()).ok();
        entries.push((
            modified,
            Entry {
                path,
                name: entry.file_name(),
                kind,
            },
        ));
    }
    if cancel.is_cancelled() {
        return None;
    }
    // Newest first across folders and ZIPs; unknown timestamps sort last.
    entries.sort_unstable_by(|(left, a), (right, b)| {
        right.cmp(left).then_with(|| a.name.cmp(&b.name))
    });
    if cancel.is_cancelled() {
        return None;
    }
    Some(Ok(entries.into_iter().map(|(_, entry)| entry).collect()))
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

    /// Keep the current rows usable until a new snapshot arrives.
    pub fn request_refresh(&mut self) -> Option<u64> {
        if !self.listed || self.pending.is_some() || self.error.is_some() {
            return None;
        }
        self.next_id += 1;
        self.pending = Some(PendingRequest {
            id: self.next_id,
            preserve_selection: None,
        });
        Some(self.next_id)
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
        let mut pending = self.pending.take().expect("pending request checked");
        if self.listed {
            // A background refresh must not replace good rows on transient
            // errors or restore a selection made before the user moved.
            if !matches!(&result, Ok(entries) if entries != &self.entries) {
                return false;
            }
            pending.preserve_selection = self.selected_entry().map(|entry| entry.path.clone());
        }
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

const WORKDIR_FILE_NAME: &str = "kddv-native-workdir";
const WORKDIR_FILE_MAX_BYTES: usize = 8192;

fn env_non_empty(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|value| !value.is_empty())
}

/// Path of the single explicitly chosen working directory file next to the
/// app profile directory, never inside it.
pub fn linux_working_directory_file(
    xdg_config_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> Option<PathBuf> {
    if let Some(xdg) = xdg_config_home {
        let path = PathBuf::from(xdg);
        if path.is_absolute() {
            return Some(path.join(WORKDIR_FILE_NAME));
        }
    }
    let home = home.filter(|value| !value.is_empty())?;
    Some(PathBuf::from(home).join(".config").join(WORKDIR_FILE_NAME))
}

#[cfg(windows)]
pub fn windows_working_directory_file(appdata: Option<&OsStr>) -> Option<PathBuf> {
    let appdata = appdata.filter(|value| !value.is_empty())?;
    Some(PathBuf::from(appdata).join(WORKDIR_FILE_NAME))
}

fn platform_working_directory_file() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let appdata = env_non_empty("APPDATA");
        windows_working_directory_file(appdata.as_deref())
    }
    #[cfg(not(windows))]
    {
        let xdg = env_non_empty("XDG_CONFIG_HOME");
        let home = env_non_empty("HOME");
        linux_working_directory_file(xdg.as_deref(), home.as_deref())
    }
}

pub fn working_directory_file_path() -> Option<PathBuf> {
    platform_working_directory_file()
}

/// A directory can be used as a workdir only when it exists and can be read.
pub fn usable_directory(path: &Path) -> bool {
    fs::metadata(path)
        .map(|metadata| metadata.is_dir())
        .unwrap_or(false)
        && fs::read_dir(path).is_ok()
}

fn read_workdir_text(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(WORKDIR_FILE_MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > WORKDIR_FILE_MAX_BYTES {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Read one explicitly saved directory, resolving relative paths from `cwd`.
/// Missing, malformed or inaccessible paths return `None` for safe fallback.
pub fn load_working_directory_from(path: &Path, cwd: Option<&Path>) -> Option<PathBuf> {
    let text = read_workdir_text(path)?;
    let line = text.strip_suffix('\n').unwrap_or(&text);
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.is_empty() || line.chars().any(|c| matches!(c, '\n' | '\r' | '\0')) {
        return None;
    }
    let raw = PathBuf::from(line);
    let resolved = if raw.is_absolute() {
        raw
    } else {
        cwd?.join(raw)
    };
    usable_directory(&resolved).then_some(resolved)
}

/// Save one explicit directory using a sibling temp file and rename.
pub fn save_working_directory_to(path: &Path, dir: &Path) -> bool {
    if !usable_directory(dir) {
        return false;
    }
    let Some(text) = dir.to_str() else {
        return false;
    };
    if text.is_empty() || text.chars().any(|c| matches!(c, '\n' | '\r' | '\0')) {
        return false;
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    let parent = parent.unwrap_or_else(|| Path::new("."));
    if fs::create_dir_all(parent).is_err() {
        return false;
    }
    let Some(file_name) = path.file_name() else {
        return false;
    };
    let mut temp_name = OsString::from(".");
    temp_name.push(file_name);
    temp_name.push(format!(".tmp.{}", std::process::id()));
    let temp_path = parent.join(temp_name);
    let result = (|| -> std::io::Result<()> {
        let mut file = File::create(&temp_path)?;
        file.write_all(text.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp_path, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
        return false;
    }
    true
}

pub fn clear_working_directory_at(path: &Path) -> bool {
    match fs::remove_file(path) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Err(_) => false,
    }
}

/// Explicit startup working directory loaded from its separate file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PickerWorkdir {
    file: Option<PathBuf>,
    directory: Option<PathBuf>,
    notice: Option<&'static str>,
}

impl PickerWorkdir {
    pub fn load(file: Option<PathBuf>) -> Self {
        let cwd = std::env::current_dir().ok();
        let directory = file
            .as_deref()
            .and_then(|path| load_working_directory_from(path, cwd.as_deref()));
        Self {
            file,
            directory,
            notice: None,
        }
    }

    pub fn directory(&self) -> Option<&Path> {
        self.directory.as_deref()
    }

    pub fn notice(&self) -> Option<&'static str> {
        self.notice
    }

    pub fn set_current(&mut self, folder: &Path) -> bool {
        let saved = self
            .file
            .as_deref()
            .is_some_and(|path| save_working_directory_to(path, folder));
        if saved {
            self.directory = Some(folder.to_path_buf());
            self.notice = Some("Рабочая папка сохранена");
        } else {
            self.notice = Some("Не удалось сохранить рабочую папку");
        }
        saved
    }

    pub fn clear(&mut self) -> bool {
        let cleared = self.file.as_deref().is_some_and(clear_working_directory_at);
        if cleared {
            self.directory = None;
            self.notice = Some("Рабочая папка сброшена");
        } else {
            self.notice = Some("Не удалось сбросить рабочую папку");
        }
        cleared
    }
}

/// In-session counts of successful opens from the picker only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PickerHistory {
    folders: BTreeMap<PathBuf, FolderStat>,
    next_seq: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FolderStat {
    count: usize,
    last: u64,
}

impl PickerHistory {
    pub fn record(&mut self, folder: PathBuf) {
        let seq = self.next_seq;
        self.next_seq += 1;
        let stat = self
            .folders
            .entry(folder)
            .or_insert(FolderStat { count: 0, last: 0 });
        stat.count += 1;
        stat.last = seq;
    }

    pub fn preferred(&self) -> Option<&Path> {
        self.folders
            .iter()
            .max_by_key(|(_, stat)| (stat.count, stat.last))
            .map(|(folder, _)| folder.as_path())
    }

    /// Most frequent still-readable folder; equal counts prefer the latest.
    pub fn preferred_usable(&self) -> Option<PathBuf> {
        let mut entries: Vec<(&PathBuf, &FolderStat)> = self.folders.iter().collect();
        entries.sort_by_key(|(_, stat)| std::cmp::Reverse((stat.count, stat.last)));
        entries
            .into_iter()
            .find_map(|(folder, _)| usable_directory(folder).then(|| folder.clone()))
    }
}

/// Pick the startup directory, using an explicit working directory only when
/// it is readable and otherwise falling back to the ordinary home/cwd start.
pub fn start_candidates_with(
    working: Option<PathBuf>,
    home: Option<PathBuf>,
    cwd: Option<PathBuf>,
) -> (PathBuf, Option<PathBuf>) {
    let (normal, normal_fallback) = start_candidates(home, cwd);
    let Some(working) = working.filter(|path| usable_directory(path)) else {
        return (normal, normal_fallback);
    };
    if working == normal {
        return (normal, normal_fallback);
    }
    (working, Some(normal))
}

pub fn start_directories_with(working: Option<PathBuf>) -> (PathBuf, Option<PathBuf>) {
    start_candidates_with(working, home_directory(), std::env::current_dir().ok())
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
        let mut entries = entries;
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<String> = entries.iter().map(Entry::display_name).collect();
        assert_eq!(names, vec!["alpha", "read.ZIP", "scan.zip", "zeta"]);
        assert_eq!(entries[0].kind, EntryKind::Directory);
        assert_eq!(entries[1].kind, EntryKind::File);
        assert_eq!(entries[1].path, temp.0.join("read.ZIP"));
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
        // Equal, older timestamps exercise the name tie-break without sleeps.
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        for name in ["scan.zip", "read.ZIP", "ignore.txt", "image.dcm"] {
            File::create(temp.0.join(name))
                .unwrap()
                .set_modified(old)
                .unwrap();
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
            vec!["alpha", "read.ZIP", "scan.zip"]
        );
        assert!(picker.move_selection(1));
        assert!(picker.toggle_mark_selected());
        assert!(picker.is_marked(&temp.0.join("read.ZIP")));
        assert!(!picker.is_marked(&temp.0.join("scan.zip")));
        picker.select(0);
        assert!(picker.toggle_mark_selected());
        picker.select(1);

        std::fs::write(temp.0.join("aaa.txt"), b"x").unwrap();
        let newer = temp.0.join("alpha").metadata().unwrap().modified().unwrap()
            + std::time::Duration::from_secs(60);
        File::create(temp.0.join("zzz.ZIP"))
            .unwrap()
            .set_modified(newer)
            .unwrap();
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
            vec!["zzz.ZIP", "alpha", "read.ZIP", "scan.zip"]
        );
        assert_eq!(picker.selected(), Some(2));
        assert_eq!(
            picker.selected_entry().map(|entry| entry.path.clone()),
            Some(temp.0.join("read.ZIP"))
        );
        assert!(picker.is_marked(&temp.0.join("alpha")));
        assert!(picker.is_marked(&temp.0.join("read.ZIP")));
        assert!(!picker.is_marked(&temp.0.join("zzz.ZIP")));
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
    fn background_refresh_tracks_live_focus_and_yields_to_navigation() {
        let mut picker = PickerModel::new(PathBuf::from("root"));
        let id = picker.request(PathBuf::from("root"));
        let a = entry("a.zip", EntryKind::File);
        let b = entry("b.zip", EntryKind::File);
        picker.apply_result(id, Ok(vec![a.clone(), b.clone()]));
        let refresh = picker.request_refresh().unwrap();
        assert!(picker.request_refresh().is_none());
        assert!(picker.select(1));
        assert!(picker.toggle_mark_selected());
        assert!(picker.apply_result(refresh, Ok(vec![b.clone(), a])));
        assert_eq!(picker.selected(), Some(0));
        assert!(picker.is_marked(&b.path));

        let refresh = picker.request_refresh().unwrap();
        assert!(!picker.apply_result(refresh, Err(LoadError::Io)));
        assert_eq!(picker.selected_entry(), Some(&b));
        assert!(picker.error_message().is_none());
        let stale = picker.request_refresh().unwrap();
        let next = picker.request(PathBuf::from("elsewhere"));
        assert!(!picker.apply_result(stale, Ok(vec![b])));
        assert!(picker.is_pending(next));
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

    #[cfg(windows)]
    #[test]
    fn windows_profile_and_workdir_use_separate_appdata_paths() {
        let root = OsStr::new(r"C:\Новый профиль\AppData\Roaming");
        assert_eq!(
            crate::settings::windows_config_dir(Some(root)),
            Some(Path::new(root).join("kddv-native"))
        );
        assert_eq!(
            windows_working_directory_file(Some(root)),
            Some(Path::new(root).join("kddv-native-workdir"))
        );
        assert_eq!(windows_working_directory_file(None), None);
        assert_eq!(
            crate::settings::windows_config_dir(Some(OsStr::new(""))),
            None
        );
    }

    #[test]
    fn working_directory_file_stays_next_to_profile_not_inside_it() {
        let xdg = std::env::temp_dir().join("xdg");
        assert_eq!(
            linux_working_directory_file(Some(xdg.as_os_str()), Some(OsStr::new("/home/user"))),
            Some(xdg.join("kddv-native-workdir"))
        );
        assert_eq!(
            linux_working_directory_file(
                Some(OsStr::new("relative/config")),
                Some(OsStr::new("/home/user")),
            ),
            Some(PathBuf::from("/home/user/.config/kddv-native-workdir"))
        );
        assert_eq!(
            linux_working_directory_file(Some(OsStr::new("")), Some(OsStr::new("/home/user"))),
            Some(PathBuf::from("/home/user/.config/kddv-native-workdir"))
        );
        assert_eq!(
            linux_working_directory_file(None, Some(OsStr::new("/home/user"))),
            Some(PathBuf::from("/home/user/.config/kddv-native-workdir"))
        );
        assert_eq!(linux_working_directory_file(None, None), None);
        assert_eq!(
            linux_working_directory_file(Some(OsStr::new("rel")), None),
            None
        );
    }

    #[test]
    fn workdir_file_roundtrip_resolves_relative_and_handles_disappearance() {
        let temp = TempDir::new("workdir");
        let file = temp.0.join("kddv-native-workdir");
        let directory = temp.0.join("work");
        std::fs::create_dir_all(&directory).unwrap();
        assert!(save_working_directory_to(&file, &directory));
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("{}\n", directory.display())
        );
        assert_eq!(
            load_working_directory_from(&file, None),
            Some(directory.clone())
        );

        std::fs::write(&file, "work\n").unwrap();
        assert_eq!(
            load_working_directory_from(&file, Some(&temp.0)),
            Some(directory.clone())
        );
        assert_eq!(load_working_directory_from(&file, None), None);

        std::fs::write(&file, "\n").unwrap();
        assert_eq!(load_working_directory_from(&file, Some(&temp.0)), None);
        std::fs::write(&file, b"one\ntwo").unwrap();
        assert_eq!(load_working_directory_from(&file, Some(&temp.0)), None);
        std::fs::write(&file, vec![b'a'; WORKDIR_FILE_MAX_BYTES + 1]).unwrap();
        assert_eq!(load_working_directory_from(&file, Some(&temp.0)), None);
        assert_eq!(
            load_working_directory_from(&temp.0.join("missing-file"), Some(&temp.0)),
            None
        );

        std::fs::write(&file, format!("{}\n", directory.display())).unwrap();
        std::fs::remove_dir_all(&directory).unwrap();
        assert_eq!(load_working_directory_from(&file, Some(&temp.0)), None);
        assert!(!save_working_directory_to(&file, &directory));
        assert!(clear_working_directory_at(&file));
        assert!(clear_working_directory_at(&file));
    }

    #[test]
    fn workdir_loads_in_a_new_process_and_reports_save_errors() {
        let temp = TempDir::new("workdir-state");
        let file = temp.0.join("kddv-native-workdir");
        let directory = temp.0.join("work");
        std::fs::create_dir_all(&directory).unwrap();

        let mut workdir = PickerWorkdir::load(Some(file.clone()));
        assert_eq!(workdir.directory(), None);
        assert!(workdir.set_current(&directory));
        assert_eq!(workdir.directory(), Some(directory.as_path()));
        assert_eq!(workdir.notice(), Some("Рабочая папка сохранена"));

        // A fresh process loads only the single saved path.
        let reloaded = PickerWorkdir::load(Some(file.clone()));
        assert_eq!(reloaded.directory(), Some(directory.as_path()));
        assert_eq!(reloaded.notice(), None);

        let mut cleared = reloaded;
        assert!(cleared.clear());
        assert_eq!(cleared.directory(), None);
        assert_eq!(cleared.notice(), Some("Рабочая папка сброшена"));
        assert!(!file.exists());

        // A failed save keeps the previous directory and reports an error.
        let mut stateful = PickerWorkdir::load(Some(file.clone()));
        assert!(stateful.set_current(&directory));
        assert!(!stateful.set_current(&temp.0.join("missing")));
        assert_eq!(stateful.directory(), Some(directory.as_path()));
        assert_eq!(
            stateful.notice(),
            Some("Не удалось сохранить рабочую папку")
        );
        let blocker = temp.0.join("blocker");
        std::fs::write(&blocker, b"not a directory").unwrap();
        let mut unwritable = PickerWorkdir::load(Some(blocker.join("workdir")));
        assert!(!unwritable.set_current(&directory));
        assert_eq!(unwritable.directory(), None);
        // Removing a directory as a file fails on both Windows and Unix.
        let mut not_a_file = PickerWorkdir::load(Some(directory.clone()));
        assert!(!not_a_file.clear());
        assert!(directory.is_dir());
    }

    #[test]
    fn start_candidates_with_prefers_usable_workdir_and_falls_back() {
        let temp = TempDir::new("workdir-start");
        let work = temp.0.join("work");
        let home = temp.0.join("home");
        std::fs::create_dir_all(&work).unwrap();
        let (start, fallback) =
            start_candidates_with(Some(work.clone()), Some(home.clone()), Some(temp.0.clone()));
        assert_eq!(start, work);
        assert_eq!(fallback, Some(home.clone()));

        let (start, fallback) = start_candidates_with(
            Some(temp.0.join("missing")),
            Some(home.clone()),
            Some(temp.0.clone()),
        );
        assert_eq!(start, home);
        assert_eq!(fallback, Some(temp.0.clone()));

        let (start, fallback) =
            start_candidates_with(Some(home.clone()), Some(home.clone()), Some(temp.0.clone()));
        assert_eq!(start, home);
        assert_eq!(fallback, Some(temp.0.clone()));
        let file = temp.0.join("file");
        std::fs::write(&file, b"x").unwrap();
        let (start, fallback) =
            start_candidates_with(Some(file), Some(home.clone()), Some(temp.0.clone()));
        assert_eq!(start, home);
        assert_eq!(fallback, Some(temp.0.clone()));
    }

    #[test]
    fn history_prefers_frequent_then_latest_and_skips_disappeared_folders() {
        let temp = TempDir::new("workdir-history");
        let a = temp.0.join("a");
        let b = temp.0.join("b");
        let missing = temp.0.join("missing");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let mut history = PickerHistory::default();
        history.record(a.clone());
        history.record(a.clone());
        history.record(b.clone());
        assert_eq!(history.preferred(), Some(a.as_path()));
        assert_eq!(history.preferred_usable(), Some(a.clone()));

        history.record(b.clone());
        assert_eq!(history.preferred(), Some(b.as_path()));
        assert_eq!(history.preferred_usable(), Some(b.clone()));

        history.record(missing.clone());
        history.record(missing.clone());
        assert_eq!(history.preferred(), Some(missing.as_path()));
        assert_eq!(history.preferred_usable(), Some(b.clone()));
        std::fs::remove_dir_all(&b).unwrap();
        assert_eq!(history.preferred_usable(), Some(a.clone()));
        std::fs::remove_dir_all(&a).unwrap();
        assert_eq!(history.preferred_usable(), None);
    }
}
