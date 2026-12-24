//! Persisted viewer settings (N06b/N06c1) and F2 window presets (N06d).
//!
//! `scroll.conf` is deliberately tiny and dependency-free: a version line and
//! five parameters. Version 1 files (`start_ms`/`interval_ms`) are still read
//! and get defaults for the N06c1 fields; anything missing, corrupt,
//! out-of-range or of an unknown version falls back to safe defaults instead
//! of failing startup.
//!
//! `windows.conf` lives next to it and uses the same path and atomic-replace
//! helpers. It is a separate versioned UTF-8 file with 4–10 `name/width/center`
//! rows; malformed, oversized or unknown-version files load defaults without
//! being rewritten.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::camera::{
    KEYBOARD_ZOOM_DEFAULT_PERCENT, KEYBOARD_ZOOM_MAX_PERCENT, KEYBOARD_ZOOM_MIN_PERCENT,
};
use crate::frame::{WindowLevel, WindowLevels, WindowSlot, WindowValues};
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
const VERSION_V2: u32 = 2;
const VERSION_V3: u32 = 3;
const VERSION_V4: u32 = 4;
const VERSION_V5: u32 = 5;
const VERSION_V6: u32 = 6;
const VERSION: u32 = 7;
const APP_DIR: &str = "kddv-native";
const FILE_NAME: &str = "scroll.conf";
const WINDOWS_FILE_NAME: &str = "windows.conf";
const WINDOWS_VERSION_V1: u32 = 1;
const WINDOWS_VERSION: u32 = 2;
/// Upper bound for `windows.conf`, enough for ten 40-character UTF-8 names
/// plus numbers and headers while rejecting absurd files before parsing.
pub const WINDOWS_FILE_MAX_BYTES: usize = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveError {
    Invalid,
    Io,
}

/// An opaque RGB colour edited in F12, stored normalized as `#RRGGBB`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl RgbColor {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

/// N09 palette entry used when no user colour was chosen.
pub const DEFAULT_LINE_COLOR: RgbColor = RgbColor::new(255, 184, 77);
pub const DEFAULT_RULER_COLOR: RgbColor = DEFAULT_LINE_COLOR;
pub const DEFAULT_ELLIPSE_COLOR: RgbColor = DEFAULT_LINE_COLOR;

fn parse_hex_component(text: &str) -> Option<u8> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u8::from_str_radix(text, 16).ok()
}

fn parse_decimal_component(text: &str) -> Option<u8> {
    let trimmed = text.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value: u16 = trimmed.parse().ok()?;
    (value <= 255).then_some(value as u8)
}

/// Parse `#RRGGBB`, `RRGGBB` or `R,G,B` (decimal 0..255 with optional spaces).
/// Alpha channels, extra components and out-of-range values are rejected.
pub fn parse_rgb(text: &str) -> Option<RgbColor> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if text.contains(',') {
        let mut parts = text.split(',');
        let r = parse_decimal_component(parts.next()?)?;
        let g = parse_decimal_component(parts.next()?)?;
        let b = parse_decimal_component(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        return Some(RgbColor::new(r, g, b));
    }
    let hex = text.strip_prefix('#').unwrap_or(text);
    if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(RgbColor::new(
        parse_hex_component(&hex[0..2])?,
        parse_hex_component(&hex[2..4])?,
        parse_hex_component(&hex[4..6])?,
    ))
}

/// Optional custom colours: `None` keeps the N09 palette for that type
/// (temporary/fixed colours and active markers); `Some` applies one chosen
/// colour to both temporary and fixed measurements of that type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct MeasurementColors {
    pub line: Option<RgbColor>,
    pub ruler: Option<RgbColor>,
    pub ellipse: Option<RgbColor>,
}

impl MeasurementColors {
    pub fn line_color(self) -> RgbColor {
        self.line.unwrap_or(DEFAULT_LINE_COLOR)
    }

    pub fn ruler_color(self) -> RgbColor {
        self.ruler.unwrap_or(DEFAULT_RULER_COLOR)
    }

    pub fn ellipse_color(self) -> RgbColor {
        self.ellipse.unwrap_or(DEFAULT_ELLIPSE_COLOR)
    }
}

pub const ELLIPSE_MOVE_MIN_PX: f64 = 0.1;
pub const ELLIPSE_MOVE_MAX_PX: f64 = 5.0;
pub const ELLIPSE_MOVE_STEP_PX: f64 = 0.1;
pub const ELLIPSE_MOVE_DEFAULT_PX: f64 = 1.0;
pub const ELLIPSE_RESIZE_MIN_MM: f64 = 0.1;
pub const ELLIPSE_RESIZE_MAX_MM: f64 = 5.0;
pub const ELLIPSE_RESIZE_STEP_MM: f64 = 0.1;
pub const ELLIPSE_RESIZE_DEFAULT_MM: f64 = 1.0;
pub const ELLIPSE_SCALE_MIN_PERCENT: f64 = 1.0;
pub const ELLIPSE_SCALE_MAX_PERCENT: f64 = 50.0;
pub const ELLIPSE_SCALE_STEP_PERCENT: f64 = 1.0;
pub const ELLIPSE_SCALE_DEFAULT_PERCENT: f64 = 10.0;

/// Independent keyboard step sizes for the ellipse tool in F12.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EllipseSpeed {
    /// Center movement for H/J/K/L in image pixels per step.
    pub move_px: f64,
    /// One semi-axis change for Shift+H/J/K/L in millimetres per step.
    pub resize_mm: f64,
    /// Proportional +/- semi-axis change in percent per step.
    pub scale_percent: f64,
}

impl Default for EllipseSpeed {
    fn default() -> Self {
        Self {
            move_px: ELLIPSE_MOVE_DEFAULT_PX,
            resize_mm: ELLIPSE_RESIZE_DEFAULT_MM,
            scale_percent: ELLIPSE_SCALE_DEFAULT_PERCENT,
        }
    }
}

fn valid_speed(value: f64, min: f64, max: f64) -> bool {
    value.is_finite() && value >= min && value <= max
}

/// Parse a finite decimal number written with a dot or a comma. Signs,
/// exponents, NaN, infinities and empty strings are rejected before range
/// validation, matching the F12 numeric fields.
pub fn parse_decimal(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let separators = text
        .bytes()
        .filter(|byte| *byte == b'.' || *byte == b',')
        .count();
    if separators > 1
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.' || byte == b',')
    {
        return None;
    }
    if let Some(index) = text.find(['.', ',']) {
        if index == 0 || index + 1 == text.len() {
            return None;
        }
    }
    let normalized = text.replace(',', ".");
    let value: f64 = normalized.parse().ok()?;
    value.is_finite().then_some(value)
}

fn format_decimal_value(value: f64) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    let rounded = (value * 1_000_000.0).round() / 1_000_000.0;
    format!("{rounded}")
}

/// Independent metrics shown in an ellipse label. At least one is required;
/// a new profile and F12 reset enable only the mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DensityMetrics {
    pub mean: bool,
    pub min: bool,
    pub max: bool,
    pub sd: bool,
    pub area: bool,
}

impl Default for DensityMetrics {
    fn default() -> Self {
        Self {
            mean: true,
            min: false,
            max: false,
            sd: false,
            area: false,
        }
    }
}

impl DensityMetrics {
    pub const fn any_enabled(self) -> bool {
        self.mean || self.min || self.max || self.sd || self.area
    }
}

/// All values edited by F12 "Управление". Scroll timing stays the same
/// `ScrollTiming` used by the repeat scheduler; zoom step and pan inversion
/// only affect camera gestures; density metrics only affect ellipse labels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewerSettings {
    pub timing: ScrollTiming,
    pub zoom_step_percent: u32,
    pub invert_pan: bool,
    pub density: DensityMetrics,
    pub colors: MeasurementColors,
    pub ellipse_speed: EllipseSpeed,
    /// N11d: hide the pointer after one idle second over the viewer.
    pub hide_cursor: bool,
}

impl Default for ViewerSettings {
    fn default() -> Self {
        Self {
            timing: ScrollTiming::default(),
            zoom_step_percent: ZOOM_STEP_DEFAULT_PERCENT,
            invert_pan: false,
            density: DensityMetrics::default(),
            colors: MeasurementColors::default(),
            ellipse_speed: EllipseSpeed::default(),
            hide_cursor: true,
        }
    }
}

/// All parameters must be inside the limits shown in the F12 dialog and the
/// density label set must not be empty.
pub fn valid(settings: ViewerSettings) -> bool {
    (START_MIN_MS..=START_MAX_MS).contains(&settings.timing.start_ms)
        && (INTERVAL_MIN_MS..=INTERVAL_MAX_MS).contains(&settings.timing.interval_ms)
        && (ZOOM_STEP_MIN_PERCENT..=ZOOM_STEP_MAX_PERCENT).contains(&settings.zoom_step_percent)
        && settings.density.any_enabled()
        && valid_speed(
            settings.ellipse_speed.move_px,
            ELLIPSE_MOVE_MIN_PX,
            ELLIPSE_MOVE_MAX_PX,
        )
        && valid_speed(
            settings.ellipse_speed.resize_mm,
            ELLIPSE_RESIZE_MIN_MM,
            ELLIPSE_RESIZE_MAX_MM,
        )
        && valid_speed(
            settings.ellipse_speed.scale_percent,
            ELLIPSE_SCALE_MIN_PERCENT,
            ELLIPSE_SCALE_MAX_PERCENT,
        )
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
        density: DensityMetrics::default(),
        colors: MeasurementColors::default(),
        ellipse_speed: EllipseSpeed::default(),
        hide_cursor: true,
    };
    valid(settings).then_some(settings)
}

fn parse_density_and_base<'a>(lines: &mut impl Iterator<Item = &'a str>) -> Option<ViewerSettings> {
    let start_ms = parse_value(lines.next()?, "start_ms=")?;
    let interval_ms = parse_value(lines.next()?, "interval_ms=")?;
    let zoom_step_percent = parse_value(lines.next()?, "zoom_step_percent=")?;
    let invert_pan = parse_bool(lines.next()?, "invert_pan=")?;
    let density = DensityMetrics {
        mean: parse_bool(lines.next()?, "density_mean=")?,
        min: parse_bool(lines.next()?, "density_min=")?,
        max: parse_bool(lines.next()?, "density_max=")?,
        sd: parse_bool(lines.next()?, "density_sd=")?,
        area: parse_bool(lines.next()?, "density_area=")?,
    };
    Some(ViewerSettings {
        timing: ScrollTiming {
            start_ms,
            interval_ms,
        },
        zoom_step_percent,
        invert_pan,
        density,
        colors: MeasurementColors::default(),
        ellipse_speed: EllipseSpeed::default(),
        hide_cursor: true,
    })
}

fn parse_color_line(line: &str, key: &str) -> Option<RgbColor> {
    parse_rgb(line.strip_prefix(key)?)
}

fn custom_color(color: RgbColor, default: RgbColor) -> Option<RgbColor> {
    (color != default).then_some(color)
}

fn parse_v3<'a>(mut lines: impl Iterator<Item = &'a str>) -> Option<ViewerSettings> {
    let settings = parse_density_and_base(&mut lines)?;
    if lines.next().is_some() {
        return None;
    }
    valid(settings).then_some(settings)
}

fn parse_speed_line(line: &str, key: &str) -> Option<f64> {
    parse_decimal(line.strip_prefix(key)?)
}

fn parse_colors<'a>(lines: &mut impl Iterator<Item = &'a str>) -> Option<MeasurementColors> {
    let line = parse_color_line(lines.next()?, "line_color=")?;
    let ruler = parse_color_line(lines.next()?, "ruler_color=")?;
    let ellipse = parse_color_line(lines.next()?, "ellipse_color=")?;
    Some(MeasurementColors {
        line: custom_color(line, DEFAULT_LINE_COLOR),
        ruler: custom_color(ruler, DEFAULT_RULER_COLOR),
        ellipse: custom_color(ellipse, DEFAULT_ELLIPSE_COLOR),
    })
}

fn parse_v4<'a>(mut lines: impl Iterator<Item = &'a str>) -> Option<ViewerSettings> {
    let mut settings = parse_density_and_base(&mut lines)?;
    settings.colors = parse_colors(&mut lines)?;
    if lines.next().is_some() {
        return None;
    }
    valid(settings).then_some(settings)
}

fn parse_v5<'a>(mut lines: impl Iterator<Item = &'a str>) -> Option<ViewerSettings> {
    let mut settings = parse_density_and_base(&mut lines)?;
    settings.colors = parse_colors(&mut lines)?;
    let move_px = parse_speed_line(lines.next()?, "ellipse_move_px=")?;
    let resize_mm = parse_speed_line(lines.next()?, "ellipse_resize_mm=")?;
    let scale_percent = parse_speed_line(lines.next()?, "ellipse_scale_percent=")?;
    if lines.next().is_some() {
        return None;
    }
    settings.ellipse_speed = EllipseSpeed {
        move_px,
        resize_mm,
        scale_percent,
    };
    // Version 5 predates the cursor auto-hide setting; it starts enabled.
    settings.hide_cursor = true;
    valid(settings).then_some(settings)
}

fn parse_v6<'a>(mut lines: impl Iterator<Item = &'a str>) -> Option<ViewerSettings> {
    let mut settings = parse_density_and_base(&mut lines)?;
    settings.colors = parse_colors(&mut lines)?;
    let move_px = parse_speed_line(lines.next()?, "ellipse_move_px=")?;
    let resize_mm = parse_speed_line(lines.next()?, "ellipse_resize_mm=")?;
    let scale_percent = parse_speed_line(lines.next()?, "ellipse_scale_percent=")?;
    let hide_cursor = parse_bool(lines.next()?, "hide_cursor=")?;
    if lines.next().is_some() {
        return None;
    }
    settings.ellipse_speed = EllipseSpeed {
        move_px,
        resize_mm,
        scale_percent,
    };
    settings.hide_cursor = hide_cursor;
    valid(settings).then_some(settings)
}

/// Strict parser for the versioned file format. Returns `None` for anything
/// unexpected so the caller can use defaults without guessing.
fn parse_checked(text: &str) -> Option<ViewerSettings> {
    let mut lines = text.lines();
    let version = parse_value(lines.next()?, "version=")?;
    let mut settings = match version {
        VERSION_V1 => parse_v1(lines),
        VERSION_V2 => parse_v2(lines),
        VERSION_V3 => parse_v3(lines),
        VERSION_V4 => parse_v4(lines),
        VERSION_V5 => parse_v5(lines),
        VERSION_V6 | VERSION => parse_v6(lines),
        _ => None,
    }?;
    // Older files stored the default as literal RGB. In v7 mint is selectable again.
    if version <= VERSION_V6 {
        let colors = &mut settings.colors;
        for color in [&mut colors.line, &mut colors.ruler, &mut colors.ellipse] {
            if *color == Some(RgbColor::new(127, 215, 171)) {
                *color = None;
            }
        }
    }
    Some(settings)
}

/// Parse saved text; malformed or unsafe data becomes `ViewerSettings::default()`.
pub fn parse(text: &str) -> ViewerSettings {
    parse_checked(text).unwrap_or_default()
}

/// Serialize all parameters in the small versioned format.
pub fn format(settings: ViewerSettings) -> String {
    format!(
        "version={VERSION}\nstart_ms={}\ninterval_ms={}\nzoom_step_percent={}\ninvert_pan={}\ndensity_mean={}\ndensity_min={}\ndensity_max={}\ndensity_sd={}\ndensity_area={}\nline_color={}\nruler_color={}\nellipse_color={}\nellipse_move_px={}\nellipse_resize_mm={}\nellipse_scale_percent={}\nhide_cursor={}\n",
        settings.timing.start_ms,
        settings.timing.interval_ms,
        settings.zoom_step_percent,
        u8::from(settings.invert_pan),
        u8::from(settings.density.mean),
        u8::from(settings.density.min),
        u8::from(settings.density.max),
        u8::from(settings.density.sd),
        u8::from(settings.density.area),
        settings.colors.line_color().to_hex(),
        settings.colors.ruler_color().to_hex(),
        settings.colors.ellipse_color().to_hex(),
        format_decimal_value(settings.ellipse_speed.move_px),
        format_decimal_value(settings.ellipse_speed.resize_mm),
        format_decimal_value(settings.ellipse_speed.scale_percent),
        u8::from(settings.hide_cursor)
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

fn platform_config_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let appdata = env_non_empty("APPDATA");
        windows_config_dir(appdata.as_deref())
    }
    #[cfg(not(windows))]
    {
        let xdg = env_non_empty("XDG_CONFIG_HOME");
        let home = env_non_empty("HOME");
        linux_config_dir(xdg.as_deref(), home.as_deref())
    }
}

pub fn config_file_path() -> Option<PathBuf> {
    platform_config_dir().map(|dir| dir.join(FILE_NAME))
}

/// Path of the separate F2 window presets file, next to `scroll.conf`.
pub fn windows_config_file_path() -> Option<PathBuf> {
    platform_config_dir().map(|dir| dir.join(WINDOWS_FILE_NAME))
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
    save_atomic(path, &format(settings))
}

/// Shared safe replacement for `scroll.conf` and `windows.conf`: write a
/// sibling temp file, sync it, rename over the target and clean up on failure.
fn save_atomic(path: &Path, text: &str) -> Result<(), SaveError> {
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

fn read_limited_utf8(path: &Path, max_bytes: usize) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > max_bytes {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Parse one unsigned decimal field with its exact key prefix.
fn parse_windows_uint(line: &str, key: &str) -> Option<u32> {
    let value = line.strip_prefix(key)?;
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

/// Parse a signed decimal field with its exact key prefix. Only an optional
/// leading `-` is accepted; `+`, spaces and empty values are rejected.
fn parse_windows_int(line: &str, key: &str) -> Option<i32> {
    let value = line.strip_prefix(key)?;
    let digits = value.strip_prefix('-').unwrap_or(value);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

fn parse_windows_checked(text: &str) -> Option<WindowLevels> {
    let mut lines = text.lines();
    let version = parse_windows_uint(lines.next()?, "version=")?;
    let mut slots = WindowSlot::BUILT_IN.to_vec();
    match version {
        WINDOWS_VERSION_V1 => {}
        WINDOWS_VERSION => {
            let keys = lines.next()?.strip_prefix("extra=")?;
            if keys.is_empty() {
                return None;
            }
            for key in keys.chars() {
                let slot = WindowSlot::for_key_number(key.to_digit(10)? as u8)?;
                if slots.contains(&slot) {
                    return None;
                }
                slots.push(slot);
            }
        }
        _ => return None,
    }
    let mut levels = WindowLevels::default();
    for slot in slots {
        let number = slot.number();
        let name_key = format!("name{number}=");
        let width_key = format!("width{number}=");
        let center_key = format!("center{number}=");
        let name = lines.next()?.strip_prefix(&name_key)?;
        let width = parse_windows_uint(lines.next()?, &width_key)?;
        let center = parse_windows_int(lines.next()?, &center_key)?;
        levels.set(slot, WindowLevel::new(name, width, center)?);
    }
    if lines.next().is_some() {
        return None;
    }
    Some(levels)
}

/// Parse saved `windows.conf`; malformed or unknown-version data becomes defaults.
pub fn parse_windows(text: &str) -> WindowLevels {
    parse_windows_checked(text).unwrap_or_default()
}

/// Preserve the original format for profiles without extra keys. Names are
/// single-line control-free UTF-8, so everything after `nameN=` is the name
/// verbatim, including spaces and punctuation such as `=` or `/`.
pub fn format_windows(levels: &WindowLevels) -> String {
    let extra: String = WindowSlot::EXTRA
        .into_iter()
        .filter(|&slot| levels.contains(slot))
        .map(WindowSlot::key_label)
        .collect();
    let mut out = if extra.is_empty() {
        format!("version={WINDOWS_VERSION_V1}\n")
    } else {
        format!("version={WINDOWS_VERSION}\nextra={extra}\n")
    };
    for slot in levels.slots() {
        let level = levels.level(slot);
        let number = slot.number();
        out.push_str(&format!("name{number}={}\n", level.name()));
        out.push_str(&format!("width{number}={}\n", level.width()));
        out.push_str(&format!("center{number}={}\n", level.center()));
    }
    out
}

/// Load window presets from an explicit path, falling back to safe defaults.
pub fn load_windows_from(path: &Path) -> WindowLevels {
    read_limited_utf8(path, WINDOWS_FILE_MAX_BYTES)
        .map(|text| parse_windows(&text))
        .unwrap_or_default()
}

/// Save window presets to an explicit path using the same safe replacement as
/// F12 settings. Invalid rows or an I/O failure leave any existing file intact.
pub fn save_windows_to(path: &Path, levels: &WindowLevels) -> Result<(), SaveError> {
    for slot in levels.slots() {
        let level = levels.level(slot);
        if WindowLevel::new(level.name(), level.width(), level.center()).as_ref() != Some(level) {
            return Err(SaveError::Invalid);
        }
        if WindowValues::new(level.width(), level.center()) != Some(level.values()) {
            return Err(SaveError::Invalid);
        }
    }
    save_atomic(path, &format_windows(levels))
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
            density: DensityMetrics {
                mean: true,
                min: false,
                max: true,
                sd: false,
                area: true,
            },
            colors: MeasurementColors {
                line: Some(RgbColor::new(1, 2, 3)),
                ruler: Some(RgbColor::new(255, 128, 0)),
                ellipse: Some(RgbColor::new(0, 0, 0)),
            },
            ellipse_speed: EllipseSpeed {
                move_px: 0.3,
                resize_mm: 2.5,
                scale_percent: 25.0,
            },
            hide_cursor: false,
        }
    }

    #[test]
    fn default_is_zero_delay_fifteen_ms_two_percent_and_not_inverted() {
        let settings = ViewerSettings::default();
        assert_eq!(settings.timing.start_ms, 0);
        assert_eq!(settings.timing.interval_ms, 15);
        assert_eq!(settings.zoom_step_percent, 2);
        assert!(!settings.invert_pan);
        assert!(settings.hide_cursor);
        assert_eq!(settings.density, DensityMetrics::default());
        assert!(settings.density.mean);
        assert!(
            !settings.density.min
                && !settings.density.max
                && !settings.density.sd
                && !settings.density.area
        );
        assert!(valid(settings));
    }

    #[test]
    fn format_roundtrip_and_exact_shape() {
        let settings = sample();
        let text = format(settings);
        assert_eq!(
            text,
            "version=7\nstart_ms=120\ninterval_ms=30\nzoom_step_percent=10\ninvert_pan=1\ndensity_mean=1\ndensity_min=0\ndensity_max=1\ndensity_sd=0\ndensity_area=1\nline_color=#010203\nruler_color=#FF8000\nellipse_color=#000000\nellipse_move_px=0.3\nellipse_resize_mm=2.5\nellipse_scale_percent=25\nhide_cursor=0\n"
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
                density: DensityMetrics::default(),
                colors: MeasurementColors::default(),
                ellipse_speed: EllipseSpeed::default(),
                hide_cursor: true,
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
        save_to(&path, updated).expect("write v3");
        assert_eq!(
            fs::read_to_string(&path).expect("read v3"),
            "version=7\nstart_ms=120\ninterval_ms=30\nzoom_step_percent=7\ninvert_pan=1\ndensity_mean=1\ndensity_min=0\ndensity_max=0\ndensity_sd=0\ndensity_area=0\nline_color=#FFB84D\nruler_color=#FFB84D\nellipse_color=#FFB84D\nellipse_move_px=1\nellipse_resize_mm=1\nellipse_scale_percent=10\nhide_cursor=1\n"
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
        assert!(!valid(ViewerSettings {
            density: DensityMetrics {
                mean: false,
                min: false,
                max: false,
                sd: false,
                area: false,
            },
            ..ViewerSettings::default()
        }));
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
            "version=3\nstart_ms=120\ninterval_ms=30\nzoom_step_percent=2\ninvert_pan=0\n",
            "version=3\nstart_ms=120\ninterval_ms=30\nzoom_step_percent=2\ninvert_pan=0\ndensity_mean=0\ndensity_min=0\ndensity_max=0\ndensity_sd=0\ndensity_area=0\n",
            "version=3\nstart_ms=120\ninterval_ms=30\nzoom_step_percent=2\ninvert_pan=0\ndensity_mean=2\ndensity_min=0\ndensity_max=0\ndensity_sd=0\ndensity_area=0\n",
            "version=3\nstart_ms=120\ninterval_ms=30\nzoom_step_percent=2\ninvert_pan=0\ndensity_mean=1\ndensity_min=0\ndensity_max=0\ndensity_sd=0\nextra=1\n",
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
                density: DensityMetrics::default(),
                colors: MeasurementColors::default(),
                ellipse_speed: EllipseSpeed::default(),
                hide_cursor: true,
            }
        );
        // A version-2 profile keeps every old value and gets the new default
        // density metric set (mean only).
        let old_profile =
            "version=2\nstart_ms=90\ninterval_ms=42\nzoom_step_percent=6\ninvert_pan=1\n";
        assert_eq!(
            parse(old_profile),
            ViewerSettings {
                timing: ScrollTiming {
                    start_ms: 90,
                    interval_ms: 42
                },
                zoom_step_percent: 6,
                invert_pan: true,
                density: DensityMetrics::default(),
                colors: MeasurementColors::default(),
                ellipse_speed: EllipseSpeed::default(),
                hide_cursor: true,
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
        let xdg = std::env::temp_dir().join("xdg");
        assert_eq!(
            linux_config_dir(Some(xdg.as_os_str()), Some(home)),
            Some(xdg.join("kddv-native"))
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
            "version=7\nstart_ms=120\ninterval_ms=30\nzoom_step_percent=10\ninvert_pan=1\ndensity_mean=1\ndensity_min=0\ndensity_max=1\ndensity_sd=0\ndensity_area=1\nline_color=#010203\nruler_color=#FF8000\nellipse_color=#000000\nellipse_move_px=0.3\nellipse_resize_mm=2.5\nellipse_scale_percent=25\nhide_cursor=0\n"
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

    fn custom_windows() -> WindowLevels {
        WindowLevels::from_array([
            WindowLevel::new("Мягкие ткани, 1/2 = тест", 1, -32000).unwrap(),
            WindowLevel::new("Лёгкие (проверка)  ", 32000, 32000).unwrap(),
            WindowLevel::new("Кости / 4", 2500, 480).unwrap(),
            WindowLevel::new("Ангио: A=B", 600, -1).unwrap(),
        ])
    }

    #[test]
    fn windows_conf_roundtrip_keeps_spaces_punctuation_and_cyrillic() {
        let levels = custom_windows();
        let text = format_windows(&levels);
        assert_eq!(
            text,
            "version=1\n\
             name1=Мягкие ткани, 1/2 = тест\n\
             width1=1\n\
             center1=-32000\n\
             name2=Лёгкие (проверка)\n\
             width2=32000\n\
             center2=32000\n\
             name3=Кости / 4\n\
             width3=2500\n\
             center3=480\n\
             name4=Ангио: A=B\n\
             width4=600\n\
             center4=-1\n"
        );
        assert_eq!(parse_windows(&text), levels);
        assert_eq!(
            parse_windows(&format_windows(&WindowLevels::default())),
            WindowLevels::default()
        );
        // Standard CRLF line endings are accepted.
        let crlf = text.replace('\n', "\r\n");
        assert_eq!(parse_windows(&crlf), levels);
    }

    #[test]
    fn extra_window_keys_roundtrip_and_require_unique_complete_rows() {
        let mut levels = custom_windows();
        levels.set(
            WindowSlot::Zero,
            WindowLevel::new("Свое", 900, -20).unwrap(),
        );
        levels.set(
            WindowSlot::Seven,
            WindowLevel::new("Второе", 35, 10).unwrap(),
        );
        let text = format_windows(&levels);
        assert!(text.starts_with("version=2\nextra=70\n"));
        assert_eq!(parse_windows(&text), levels);
        for bad in ["77", "17", "75", "7", "", "7a"] {
            let invalid = text.replace("extra=70", &format!("extra={bad}"));
            assert!(parse_windows_checked(&invalid).is_none());
        }
        assert!(parse_windows_checked(&text.replace("width0=900", "width0=0")).is_none());
        assert!(parse_windows_checked(&text.replace("center0=-20\n", "")).is_none());
    }

    #[test]
    fn windows_conf_corrupt_unknown_or_oversized_uses_defaults_without_rewrite() {
        let cases = [
            "",
            "garbage",
            "version=2\nname1=А\nwidth1=400\ncenter1=40\n",
            "version=1\nname1=А\nwidth1=400\ncenter1=40\n",
            "version=1\nname1=\nwidth1=400\ncenter1=40\n",
            "version=1\nname1=   \nwidth1=400\ncenter1=40\n",
            "version=1\nname1=А\nwidth1=0\ncenter1=40\n",
            "version=1\nname1=А\nwidth1=32001\ncenter1=40\n",
            "version=1\nname1=А\nwidth1=400\ncenter1=-32001\n",
            "version=1\nname1=А\nwidth1=400\ncenter1=+40\n",
            "version=1\nname1=А\nwidth1=400\ncenter1=-\n",
            "version=1\nname1=А\nwidth1=400\ncenter1=40\nextra=1\n",
            "version=1\nname1=две\nстроки\nwidth1=400\ncenter1=40\n",
            "version=1\nname1=таб\tвнутри\nwidth1=400\ncenter1=40\n",
        ];
        for text in cases {
            assert_eq!(parse_windows(text), WindowLevels::default(), "{text:?}");
        }

        let dir = TempDir::new("windows-corrupt");
        let path = dir.0.join("windows.conf");
        let bad = b"version=99\nbroken".to_vec();
        fs::write(&path, &bad).expect("write corrupt file");
        assert_eq!(load_windows_from(&path), WindowLevels::default());
        assert_eq!(fs::read(&path).expect("file still there"), bad);

        let oversized = vec![b'a'; WINDOWS_FILE_MAX_BYTES + 1];
        fs::write(&path, &oversized).expect("write oversized");
        assert_eq!(load_windows_from(&path), WindowLevels::default());
        assert_eq!(fs::read(&path).expect("file still there"), oversized);

        fs::write(&path, [0xff, 0xfe]).expect("write non-utf8");
        assert_eq!(load_windows_from(&path), WindowLevels::default());
        assert_eq!(
            load_windows_from(&dir.0.join("missing.conf")),
            WindowLevels::default()
        );
    }

    #[test]
    fn windows_conf_save_uses_separate_atomic_file_and_keeps_old_on_error() {
        let dir = TempDir::new("windows-save");
        let scroll = dir.0.join("scroll.conf");
        let windows = dir.0.join("windows.conf");
        let settings = sample();
        let levels = custom_windows();
        save_to(&scroll, settings).expect("save scroll");
        save_windows_to(&windows, &levels).expect("save windows");
        assert_eq!(load_from(&scroll), settings);
        assert_eq!(load_windows_from(&windows), levels);
        assert_eq!(
            fs::read_to_string(&windows).expect("read windows"),
            format_windows(&levels)
        );
        let mut names: Vec<_> = fs::read_dir(&dir.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec![
                std::ffi::OsString::from("scroll.conf"),
                std::ffi::OsString::from("windows.conf"),
            ]
        );

        // Saving F12 settings does not touch windows.conf, and vice versa.
        let before_windows = fs::read(&windows).expect("windows bytes");
        save_to(&scroll, ViewerSettings::default()).expect("replace scroll");
        assert_eq!(fs::read(&windows).expect("windows intact"), before_windows);
        let before_scroll = fs::read(&scroll).expect("scroll bytes");
        let defaults = WindowLevels::default();
        save_windows_to(&windows, &defaults).expect("replace windows");
        assert_eq!(fs::read(&scroll).expect("scroll intact"), before_scroll);
        assert_eq!(load_windows_from(&windows), defaults);

        // A failed write keeps the previous file and leaves no temp files.
        let before = fs::read(&windows).expect("old file");
        let blocker = dir.0.join("blocker");
        fs::write(&blocker, b"keep").expect("write blocker");
        assert_eq!(
            save_windows_to(&blocker.join("windows.conf"), &levels),
            Err(SaveError::Io)
        );
        assert_eq!(fs::read(&blocker).expect("blocker intact"), b"keep");
        let target = dir.0.join("occupied");
        fs::create_dir_all(&target).expect("dir target");
        fs::write(target.join("marker"), b"old").expect("marker");
        assert_eq!(save_windows_to(&target, &levels), Err(SaveError::Io));
        assert_eq!(
            fs::read(target.join("marker")).expect("marker intact"),
            b"old"
        );
        assert_eq!(fs::read(&windows).expect("windows intact"), before);
        let leftovers: Vec<_> = fs::read_dir(&dir.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name.to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty());
    }
    #[test]
    fn color_parser_accepts_three_forms_and_rejects_alpha_extra_or_overflow() {
        for text in ["#7FD7AB", "#7fd7ab", "7FD7AB", "7fd7ab", "  #7FD7AB  "] {
            assert_eq!(parse_rgb(text), Some(RgbColor::new(127, 215, 171)));
        }
        for text in ["#10ff2A", "10FF2a", "  #10ff2A  "] {
            assert_eq!(parse_rgb(text), Some(RgbColor::new(0x10, 0xff, 0x2a)));
        }
        assert_eq!(parse_rgb("127,215,171"), Some(RgbColor::new(127, 215, 171)));
        assert_eq!(parse_rgb(" 0 , 05 ,255 "), Some(RgbColor::new(0, 5, 255)));
        assert_eq!(parse_rgb("255,0,0"), Some(RgbColor::new(255, 0, 0)));
        for bad in [
            "",
            "#",
            "#FFF",
            "FFF",
            "#7FD7ABFF",
            "7FD7ABFF",
            "127,215,171,1",
            "127,215",
            "127,215,256",
            "127,215,-1",
            "127,215,+1",
            "127,,171",
            "127;215;171",
            " 12 7,215,171",
            "#GGGGGG",
            "NaN,0,0",
        ] {
            assert_eq!(parse_rgb(bad), None, "{bad:?}");
        }
        let normalized = RgbColor::new(1, 2, 255).to_hex();
        assert_eq!(normalized, "#0102FF");
    }

    #[test]
    fn old_profiles_get_default_colors_and_v4_roundtrips_custom_colors() {
        let old_v3 = "version=3\nstart_ms=90\ninterval_ms=42\nzoom_step_percent=6\ninvert_pan=1\ndensity_mean=1\ndensity_min=0\ndensity_max=0\ndensity_sd=0\ndensity_area=0\n";
        let loaded = parse(old_v3);
        assert_eq!(loaded.timing.start_ms, 90);
        assert_eq!(loaded.colors, MeasurementColors::default());
        assert_eq!(loaded.colors.line_color(), DEFAULT_LINE_COLOR);
        assert_eq!(loaded.colors.ruler_color(), DEFAULT_RULER_COLOR);
        assert_eq!(loaded.colors.ellipse_color(), DEFAULT_ELLIPSE_COLOR);

        let custom = ViewerSettings {
            colors: MeasurementColors {
                line: Some(RgbColor::new(1, 2, 3)),
                ruler: Some(RgbColor::new(4, 5, 6)),
                ellipse: Some(RgbColor::new(250, 251, 252)),
            },
            ..ViewerSettings::default()
        };
        let text = format(custom);
        assert!(text.starts_with("version=7\n"));
        assert!(text.contains("line_color=#010203\n"));
        assert!(text.contains("ruler_color=#040506\n"));
        assert!(text.contains("ellipse_color=#FAFBFC\n"));
        assert!(text.contains("ellipse_move_px=1\nellipse_resize_mm=1\nellipse_scale_percent=10\n"));
        assert_eq!(parse(&text), custom);

        // Defaults serialize as the N09 palette and parse back as no custom
        // colour, keeping the fixed/temporary two-tone palette.
        let defaults = ViewerSettings::default();
        let text = format(defaults);
        assert!(text.contains("line_color=#FFB84D\n"));
        assert!(text.contains("ruler_color=#FFB84D\n"));
        assert!(text.contains("ellipse_color=#FFB84D\n"));
        assert_eq!(parse(&text), defaults);

        for bad in [
            "version=4\nstart_ms=0\ninterval_ms=15\nzoom_step_percent=2\ninvert_pan=0\ndensity_mean=1\ndensity_min=0\ndensity_max=0\ndensity_sd=0\ndensity_area=0\nline_color=bad\nruler_color=#7FD7AB\nellipse_color=#7FD7AB\n",
            "version=4\nstart_ms=0\ninterval_ms=15\nzoom_step_percent=2\ninvert_pan=0\ndensity_mean=1\ndensity_min=0\ndensity_max=0\ndensity_sd=0\ndensity_area=0\nline_color=#7FD7AB\nruler_color=#7FD7AB\nellipse_color=#7FD7AB\nextra=1\n",
            "version=5\nstart_ms=0\ninterval_ms=15\nzoom_step_percent=2\ninvert_pan=0\ndensity_mean=1\ndensity_min=0\ndensity_max=0\ndensity_sd=0\ndensity_area=0\nline_color=#7FD7AB\nruler_color=#7FD7AB\nellipse_color=#7FD7AB\nellipse_move_px=0.1\nellipse_scale_percent=10\n",
            "version=5\nstart_ms=0\ninterval_ms=15\nzoom_step_percent=2\ninvert_pan=0\ndensity_mean=1\ndensity_min=0\ndensity_max=0\ndensity_sd=0\ndensity_area=0\nline_color=#7FD7AB\nruler_color=#7FD7AB\nellipse_color=#7FD7AB\nellipse_move_px=0\nellipse_resize_mm=1\nellipse_scale_percent=10\n",
        ] {
            assert_eq!(parse(bad), ViewerSettings::default(), "{bad:?}");
        }
    }
    #[test]
    fn mint_is_a_default_only_in_legacy_profiles() {
        let text = format(ViewerSettings::default()).replace("#FFB84D", "#7FD7AB");
        assert_eq!(parse(&text).colors.line, Some(RgbColor::new(127, 215, 171)));
        assert_eq!(
            parse(&text.replace("version=7", "version=6")).colors,
            MeasurementColors::default()
        );
    }

    #[test]
    fn hide_cursor_roundtrips_and_old_profiles_default_enabled() {
        let defaults = ViewerSettings::default();
        assert!(defaults.hide_cursor);
        let v5 = "version=5\nstart_ms=90\ninterval_ms=42\nzoom_step_percent=6\ninvert_pan=1\ndensity_mean=1\ndensity_min=0\ndensity_max=0\ndensity_sd=0\ndensity_area=0\nline_color=#010203\nruler_color=#7FD7AB\nellipse_color=#FAFBFC\nellipse_move_px=0.3\nellipse_resize_mm=2.5\nellipse_scale_percent=25\n";
        let loaded = parse(v5);
        assert!(loaded.hide_cursor);
        assert_eq!(loaded.timing.start_ms, 90);
        assert_eq!(loaded.colors.line, Some(RgbColor::new(1, 2, 3)));
        assert_eq!(loaded.ellipse_speed.move_px, 0.3);
        let migrated = format(loaded);
        assert!(migrated.starts_with("version=7\n"));
        assert!(migrated.ends_with("hide_cursor=1\n"));
        assert_eq!(parse(&migrated), loaded);

        let disabled = ViewerSettings {
            hide_cursor: false,
            ..defaults
        };
        let text = format(disabled);
        assert!(text.ends_with("hide_cursor=0\n"));
        assert!(!parse(&text).hide_cursor);
        assert_eq!(parse(&text), disabled);

        // Malformed or missing hide_cursor in version 6 falls back to defaults.
        let base = format(ViewerSettings {
            zoom_step_percent: 7,
            ..defaults
        });
        let without_hide = base
            .lines()
            .filter(|line| !line.starts_with("hide_cursor="))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        assert_eq!(parse(&without_hide), defaults);
        for bad in [
            text.replace("hide_cursor=0", "hide_cursor=2"),
            text.replace("hide_cursor=0", "hide_cursor=true"),
            text.clone() + "extra=1\n",
        ] {
            assert_eq!(parse(&bad), defaults, "{bad:?}");
        }
    }

    #[test]
    fn ellipse_speed_parsing_ranges_decimal_separator_and_old_profiles() {
        for (text, expected) in [
            ("1", 1.0),
            ("1.0", 1.0),
            ("0,5", 0.5),
            ("0.5", 0.5),
            (" 5 ", 5.0),
            ("0.1", 0.1),
            (" 2,25 ", 2.25),
        ] {
            assert_eq!(parse_decimal(text), Some(expected), "{text:?}");
        }
        for bad in [
            "", " ", "0,", ",5", "1,2,3", "NaN", "nan", "inf", "Infinity", "-1", "+1", "1e1",
            "1 2", "abc", ".", ",",
        ] {
            assert_eq!(parse_decimal(bad), None, "{bad:?}");
        }

        let defaults = ViewerSettings::default();
        assert_eq!(defaults.ellipse_speed.move_px, 1.0);
        assert_eq!(defaults.ellipse_speed.resize_mm, 1.0);
        assert_eq!(defaults.ellipse_speed.scale_percent, 10.0);
        assert!(valid(defaults));

        // Version 4 profile keeps colors and gets default ellipse speeds.
        let v4 = "version=4\nstart_ms=90\ninterval_ms=42\nzoom_step_percent=6\ninvert_pan=1\ndensity_mean=1\ndensity_min=0\ndensity_max=0\ndensity_sd=0\ndensity_area=0\nline_color=#010203\nruler_color=#7FD7AB\nellipse_color=#FAFBFC\n";
        let loaded = parse(v4);
        assert_eq!(loaded.timing.start_ms, 90);
        assert_eq!(loaded.colors.line, Some(RgbColor::new(1, 2, 3)));
        assert_eq!(loaded.colors.ellipse, Some(RgbColor::new(250, 251, 252)));
        assert_eq!(loaded.colors.ruler, None);
        assert_eq!(loaded.ellipse_speed, EllipseSpeed::default());

        // Each speed roundtrips independently, including fractional values.
        for speed in [
            EllipseSpeed {
                move_px: 0.1,
                resize_mm: 0.2,
                scale_percent: 1.0,
            },
            EllipseSpeed {
                move_px: 5.0,
                resize_mm: 4.3,
                scale_percent: 50.0,
            },
            EllipseSpeed {
                move_px: 2.25,
                resize_mm: 1.75,
                scale_percent: 12.5,
            },
        ] {
            let settings = ViewerSettings {
                ellipse_speed: speed,
                ..defaults
            };
            assert!(valid(settings));
            let text = format(settings);
            assert_eq!(parse(&text), settings, "{text}");
        }

        // Invalid speeds are rejected by validation and by the strict parser.
        for speed in [
            EllipseSpeed {
                move_px: 0.0,
                ..EllipseSpeed::default()
            },
            EllipseSpeed {
                move_px: 5.1,
                ..EllipseSpeed::default()
            },
            EllipseSpeed {
                resize_mm: f64::NAN,
                ..EllipseSpeed::default()
            },
            EllipseSpeed {
                resize_mm: f64::INFINITY,
                ..EllipseSpeed::default()
            },
            EllipseSpeed {
                scale_percent: 0.0,
                ..EllipseSpeed::default()
            },
            EllipseSpeed {
                scale_percent: 50.1,
                ..EllipseSpeed::default()
            },
        ] {
            assert!(!valid(ViewerSettings {
                ellipse_speed: speed,
                ..defaults
            }));
        }
    }
}
