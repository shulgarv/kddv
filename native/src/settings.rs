//! Persisted viewer settings (N06b/N06c1).
//!
//! The file is deliberately tiny and dependency-free: a version line and five
//! parameters. Version 1 files (`start_ms`/`interval_ms`) are still read and
//! get defaults for the N06c1 fields; anything missing, corrupt, out-of-range
//! or of an unknown version falls back to safe defaults instead of failing
//! startup.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::camera::{
    KEYBOARD_ZOOM_DEFAULT_PERCENT, KEYBOARD_ZOOM_MAX_PERCENT, KEYBOARD_ZOOM_MIN_PERCENT,
};
use crate::scroll::ScrollTiming;

pub const START_MIN_MS: u32 = 0;
pub const START_MAX_MS: u32 = 600;
pub const START_SLIDER_STEP_MS: u32 = 10;
pub const INTERVAL_MIN_MS: u32 = 4;
pub const INTERVAL_MAX_MS: u32 = 120;
pub const INTERVAL_SLIDER_STEP_MS: u32 = 1;
pub const ZOOM_STEP_MIN_PERCENT: u32 = KEYBOARD_ZOOM_MIN_PERCENT;
pub const ZOOM_STEP_MAX_PERCENT: u32 = KEYBOARD_ZOOM_MAX_PERCENT;
pub const ZOOM_STEP_DEFAULT_PERCENT: u32 = KEYBOARD_ZOOM_DEFAULT_PERCENT;
pub const ZOOM_STEP_SLIDER_STEP: u32 = 1;

const VERSION_V1: u32 = 1;
const VERSION: u32 = 2;
const APP_DIR: &str = "kddv-native";
const FILE_NAME: &str = "scroll.conf";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveError {
    Invalid,
    Io,
}

/// All values edited by F12 "Управление". Scroll timing stays the same
/// `ScrollTiming` used by the repeat scheduler; zoom step and pan inversion
/// only affect camera gestures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewerSettings {
    pub timing: ScrollTiming,
    pub zoom_step_percent: u32,
    pub invert_pan: bool,
}

impl Default for ViewerSettings {
    fn default() -> Self {
        Self {
            timing: ScrollTiming::default(),
            zoom_step_percent: ZOOM_STEP_DEFAULT_PERCENT,
            invert_pan: false,
        }
    }
}

/// All parameters must be inside the limits shown in the F12 dialog.
pub fn valid(settings: ViewerSettings) -> bool {
    (START_MIN_MS..=START_MAX_MS).contains(&settings.timing.start_ms)
        && (INTERVAL_MIN_MS..=INTERVAL_MAX_MS).contains(&settings.timing.interval_ms)
        && (ZOOM_STEP_MIN_PERCENT..=ZOOM_STEP_MAX_PERCENT).contains(&settings.zoom_step_percent)
}

fn parse_value(line: &str, key: &str) -> Option<u32> {
    let value = line.strip_prefix(key)?;
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

fn parse_bool(line: &str, key: &str) -> Option<bool> {
    match line.strip_prefix(key)? {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

fn parse_v1<'a>(mut lines: impl Iterator<Item = &'a str>) -> Option<ViewerSettings> {
    let start_ms = parse_value(lines.next()?, "start_ms=")?;
    let interval_ms = parse_value(lines.next()?, "interval_ms=")?;
    if lines.next().is_some() {
        return None;
    }
    let settings = ViewerSettings {
        timing: ScrollTiming {
            start_ms,
            interval_ms,
        },
        ..ViewerSettings::default()
    };
    valid(settings).then_some(settings)
}

fn parse_v2<'a>(mut lines: impl Iterator<Item = &'a str>) -> Option<ViewerSettings> {
    let start_ms = parse_value(lines.next()?, "start_ms=")?;
    let interval_ms = parse_value(lines.next()?, "interval_ms=")?;
    let zoom_step_percent = parse_value(lines.next()?, "zoom_step_percent=")?;
    let invert_pan = parse_bool(lines.next()?, "invert_pan=")?;
    if lines.next().is_some() {
        return None;
    }
    let settings = ViewerSettings {
        timing: ScrollTiming {
            start_ms,
            interval_ms,
        },
        zoom_step_percent,
        invert_pan,
    };
    valid(settings).then_some(settings)
}

/// Strict parser for the versioned file format. Returns `None` for anything
/// unexpected so the caller can use defaults without guessing.
fn parse_checked(text: &str) -> Option<ViewerSettings> {
    let mut lines = text.lines();
    let version = parse_value(lines.next()?, "version=")?;
    match version {
        VERSION_V1 => parse_v1(lines),
        VERSION => parse_v2(lines),
        _ => None,
    }
}

/// Parse saved text; malformed or unsafe data becomes `ViewerSettings::default()`.
pub fn parse(text: &str) -> ViewerSettings {
    parse_checked(text).unwrap_or_default()
}

/// Serialize all parameters in the small versioned format.
pub fn format(settings: ViewerSettings) -> String {
    format!(
        "version={VERSION}\nstart_ms={}\ninterval_ms={}\nzoom_step_percent={}\ninvert_pan={}\n",
        settings.timing.start_ms,
        settings.timing.interval_ms,
        settings.zoom_step_percent,
        u8::from(settings.invert_pan)
    )
}

/// Config directory below `XDG_CONFIG_HOME` or `$HOME/.config`.
/// Relative XDG values are ignored as required by the XDG spec.
pub fn linux_config_dir(xdg_config_home: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf> {
    if let Some(xdg) = xdg_config_home {
        let path = PathBuf::from(xdg);
        if path.is_absolute() {
            return Some(path.join(APP_DIR));
        }
    }
    let home = home.filter(|value| !value.is_empty())?;
    Some(PathBuf::from(home).join(".config").join(APP_DIR))
}

#[cfg(windows)]
pub fn windows_config_dir(appdata: Option<&OsStr>) -> Option<PathBuf> {
    let appdata = appdata.filter(|value| !value.is_empty())?;
    Some(PathBuf::from(appdata).join(APP_DIR))
}

fn env_non_empty(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name).filter(|value| !value.is_empty())
}

pub fn config_file_path() -> Option<PathBuf> {
    #[cfg(windows)]
    let dir = {
        let appdata = env_non_empty("APPDATA");
        windows_config_dir(appdata.as_deref())
    };
    #[cfg(not(windows))]
    let dir = {
        let xdg = env_non_empty("XDG_CONFIG_HOME");
        let home = env_non_empty("HOME");
        linux_config_dir(xdg.as_deref(), home.as_deref())
    };
    dir.map(|dir| dir.join(FILE_NAME))
}

/// Load settings from the platform config location without creating anything.
pub fn load() -> ViewerSettings {
    config_file_path()
        .map(|path| load_from(&path))
        .unwrap_or_default()
}

/// Load settings from an explicit path (used by tests with isolated folders).
pub fn load_from(path: &Path) -> ViewerSettings {
    match fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(_) => ViewerSettings::default(),
    }
}

/// Save settings to the platform config location via a temp file and rename.
pub fn save(settings: ViewerSettings) -> Result<(), SaveError> {
    let path = config_file_path().ok_or(SaveError::Io)?;
    save_to(&path, settings)
}

/// Save settings to an explicit path using a sibling temporary file and rename.
/// An existing file is only replaced after the new content was fully written.
pub fn save_to(path: &Path, settings: ViewerSettings) -> Result<(), SaveError> {
    if !valid(settings) {
        return Err(SaveError::Invalid);
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    let parent = match parent {
        Some(parent) => parent,
        None => Path::new("."),
    };
    let file_name = path.file_name().ok_or(SaveError::Io)?;
    fs::create_dir_all(parent).map_err(|_| SaveError::Io)?;

    let mut temp_name = std::ffi::OsString::from(".");
    temp_name.push(file_name);
    temp_name.push(format!(".tmp.{}", std::process::id()));
    let temp_path = parent.join(temp_name);

    let text = format(settings);
    let write_result = (|| -> std::io::Result<()> {
        let mut file = File::create(&temp_path)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp_path, path)?;
        Ok(())
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&temp_path);
        return Err(SaveError::Io);
    }
    Ok(())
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
            let path = std::env::temp_dir()
                .join(format!("kddv-settings-{tag}-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn sample() -> ViewerSettings {
        ViewerSettings {
            timing: ScrollTiming {
                start_ms: 120,
                interval_ms: 30,
            },
            zoom_step_percent: 10,
            invert_pan: true,
        }
    }

    #[test]
    fn default_is_zero_delay_fifteen_ms_two_percent_and_not_inverted() {
        let settings = ViewerSettings::default();
        assert_eq!(settings.timing.start_ms, 0);
        assert_eq!(settings.timing.interval_ms, 15);
        assert_eq!(settings.zoom_step_percent, 2);
        assert!(!settings.invert_pan);
        assert!(valid(settings));
    }

    #[test]
    fn format_roundtrip_and_exact_shape() {
        let settings = sample();
        let text = format(settings);
        assert_eq!(
            text,
            "version=2\nstart_ms=120\ninterval_ms=30\nzoom_step_percent=10\ninvert_pan=1\n"
        );
        assert_eq!(parse(&text), settings);
        assert_eq!(
            parse("version=2\nstart_ms=0\ninterval_ms=15\nzoom_step_percent=2\ninvert_pan=0"),
            ViewerSettings::default()
        );
    }

    #[test]
    fn version_one_keeps_user_timing_and_fills_new_defaults() {
        let v1 = "version=1\nstart_ms=120\ninterval_ms=30\n";
        let loaded = parse(v1);
        assert_eq!(
            loaded,
            ViewerSettings {
                timing: ScrollTiming {
                    start_ms: 120,
                    interval_ms: 30
                },
                zoom_step_percent: 2,
                invert_pan: false,
            }
        );
        assert_eq!(parse(&format(loaded)), loaded);
    }

    #[test]
    fn load_v1_write_v2_and_reload_in_isolated_directory() {
        let dir = TempDir::new("migrate");
        let path = dir.0.join("kddv-native").join("scroll.conf");
        fs::create_dir_all(path.parent().unwrap()).expect("config dir");
        fs::write(&path, "version=1\nstart_ms=120\ninterval_ms=30\n").expect("write v1");

        let loaded = load_from(&path);
        assert_eq!(loaded.timing.start_ms, 120);
        assert_eq!(loaded.timing.interval_ms, 30);
        assert_eq!(loaded.zoom_step_percent, 2);
        assert!(!loaded.invert_pan);

        let updated = ViewerSettings {
            zoom_step_percent: 7,
            invert_pan: true,
            ..loaded
        };
        save_to(&path, updated).expect("write v2");
        assert_eq!(
            fs::read_to_string(&path).expect("read v2"),
            "version=2\nstart_ms=120\ninterval_ms=30\nzoom_step_percent=7\ninvert_pan=1\n"
        );
        assert_eq!(load_from(&path), updated);
    }

    #[test]
    fn value_ranges_are_enforced() {
        for (start_ms, interval_ms, expected) in [
            (0, 4, true),
            (600, 120, true),
            (0, 15, true),
            (601, 15, false),
            (0, 3, false),
            (0, 121, false),
            (1, 4, true),
            (599, 119, true),
        ] {
            let settings = ViewerSettings {
                timing: ScrollTiming {
                    start_ms,
                    interval_ms,
                },
                ..ViewerSettings::default()
            };
            assert_eq!(valid(settings), expected, "{start_ms}/{interval_ms}");
        }
        for (zoom_step_percent, expected) in [(0, false), (1, true), (10, true), (11, false)] {
            let settings = ViewerSettings {
                zoom_step_percent,
                ..ViewerSettings::default()
            };
            assert_eq!(valid(settings), expected, "zoom {zoom_step_percent}%");
        }
        assert_eq!(
            save_to(
                &TempDir::new("invalid").0.join("scroll.conf"),
                ViewerSettings {
                    timing: ScrollTiming {
                        start_ms: 601,
                        interval_ms: 15
                    },
                    ..ViewerSettings::default()
                }
            ),
            Err(SaveError::Invalid)
        );
    }

    #[test]
    fn invalid_settings_do_not_replace_existing_file() {
        let dir = TempDir::new("invalid-keep");
        let path = dir.0.join("scroll.conf");
        let good = sample();
        save_to(&path, good).expect("save good");
        let before = fs::read_to_string(&path).expect("read good");
        let bad = ViewerSettings {
            zoom_step_percent: 11,
            ..good
        };
        assert_eq!(save_to(&path, bad), Err(SaveError::Invalid));
        assert_eq!(fs::read_to_string(&path).expect("read good"), before);
    }

    #[test]
    fn corrupt_or_unknown_data_falls_back_to_defaults() {
        let cases = [
            "",
            "garbage",
            "version=3\nstart_ms=120\ninterval_ms=30\nzoom_step_percent=2\ninvert_pan=0\n",
            "version=1\nstart_ms=120\n",
            "version=1\nstart_ms=-1\ninterval_ms=30\n",
            "version=1\nstart_ms=120\ninterval_ms=+30\n",
            "version=1\nstart_ms=120\ninterval_ms=30\nextra=1\n",
            "version=1\nstart_ms=601\ninterval_ms=30\n",
            "version=1\nstart_ms=120\ninterval_ms=3\n",
            "version=2\nstart_ms=120\ninterval_ms=30\n",
            "version=2\nstart_ms=120\ninterval_ms=30\nzoom_step_percent=0\ninvert_pan=0\n",
            "version=2\nstart_ms=120\ninterval_ms=30\nzoom_step_percent=11\ninvert_pan=0\n",
            "version=2\nstart_ms=120\ninterval_ms=30\nzoom_step_percent=2\ninvert_pan=2\n",
            "version=2\nstart_ms=120\ninterval_ms=30\nzoom_step_percent=2\ninvert_pan=true\n",
            "version=2\nstart_ms=120\ninterval_ms=30\nzoom_step_percent=2\ninvert_pan=0\nextra=1\n",
            "version=2\nstart_ms=120\ninterval_ms=30\nzoom_step_percent=2 \ninvert_pan=0\n",
        ];
        for text in cases {
            assert_eq!(parse(text), ViewerSettings::default(), "{text:?}");
        }
        // Standard CRLF line endings are accepted by `str::lines`.
        assert_eq!(
            parse("version=2\r\nstart_ms=120\r\ninterval_ms=30\r\nzoom_step_percent=5\r\ninvert_pan=1\r\n"),
            ViewerSettings {
                timing: ScrollTiming {
                    start_ms: 120,
                    interval_ms: 30
                },
                zoom_step_percent: 5,
                invert_pan: true,
            }
        );
        // A missing file and non-UTF-8 bytes also use safe defaults.
        let dir = TempDir::new("missing");
        assert_eq!(
            load_from(&dir.0.join("absent.conf")),
            ViewerSettings::default()
        );
        let bad = dir.0.join("bad.conf");
        fs::write(&bad, [0xff, 0xfe, 0x00]).expect("write invalid utf8");
        assert_eq!(load_from(&bad), ViewerSettings::default());
    }

    #[test]
    fn linux_config_dir_prefers_absolute_xdg_and_ignores_relative() {
        let home = OsStr::new("/home/user");
        assert_eq!(
            linux_config_dir(Some(OsStr::new("/tmp/xdg")), Some(home)),
            Some(PathBuf::from("/tmp/xdg/kddv-native"))
        );
        assert_eq!(
            linux_config_dir(Some(OsStr::new("relative/config")), Some(home)),
            Some(PathBuf::from("/home/user/.config/kddv-native"))
        );
        assert_eq!(
            linux_config_dir(Some(OsStr::new("")), Some(home)),
            Some(PathBuf::from("/home/user/.config/kddv-native"))
        );
        assert_eq!(
            linux_config_dir(None, Some(home)),
            Some(PathBuf::from("/home/user/.config/kddv-native"))
        );
        assert_eq!(linux_config_dir(Some(OsStr::new("rel")), None), None);
        assert_eq!(linux_config_dir(None, None), None);
    }

    #[test]
    fn save_then_load_in_isolated_directory() {
        let dir = TempDir::new("roundtrip");
        let path = dir.0.join("kddv-native").join("scroll.conf");
        let settings = sample();
        save_to(&path, settings).expect("save settings");
        assert_eq!(load_from(&path), settings);
        assert_eq!(
            fs::read_to_string(&path).expect("read saved file"),
            "version=2\nstart_ms=120\ninterval_ms=30\nzoom_step_percent=10\ninvert_pan=1\n"
        );
        let mut names: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, vec![std::ffi::OsString::from("scroll.conf")]);

        let reset = ViewerSettings::default();
        save_to(&path, reset).expect("replace settings");
        assert_eq!(load_from(&path), reset);
    }

    #[test]
    fn write_errors_are_reported_without_touching_existing_data() {
        let dir = TempDir::new("write-error");

        // A regular file in place of a directory makes creating the target fail.
        let blocker = dir.0.join("blocker");
        fs::write(&blocker, b"keep").expect("write blocker");
        let path = blocker.join("scroll.conf");
        let settings = sample();
        assert_eq!(save_to(&path, settings), Err(SaveError::Io));
        assert_eq!(fs::read(&blocker).expect("blocker intact"), b"keep");

        // Renaming a file onto a non-empty directory fails; the temp file is
        // removed and the existing target stays intact.
        let target = dir.0.join("occupied");
        fs::create_dir_all(&target).expect("create directory target");
        fs::write(target.join("marker"), b"old").expect("write marker");
        assert_eq!(save_to(&target, settings), Err(SaveError::Io));
        assert_eq!(
            fs::read(target.join("marker")).expect("marker intact"),
            b"old"
        );
        let leftovers: Vec<_> = fs::read_dir(&dir.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name.to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty());
    }
}
