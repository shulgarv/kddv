//! Synthetic and decoded image frames, CT window presets and geometry,
//! independent of any GUI.

use std::collections::BTreeMap;

use crate::LinearWindow;

/// Side length of the synthetic square frame, in pixels.
pub const FRAME_SIDE: usize = 512;
/// Number of pixels in the synthetic frame.
pub const FRAME_PIXELS: usize = FRAME_SIDE * FRAME_SIDE;
/// Bits in one packed coverage-mask word.
const COVERAGE_WORD_BITS: usize = u64::BITS as usize;

/// Number of built-in window slots bound to the physical digit keys 1–4.
pub const WINDOW_SLOT_COUNT: usize = 4;
/// Maximum name length in Unicode scalar values.
pub const WINDOW_NAME_MAX_CHARS: usize = 40;
/// Allowed window width range.
pub const WINDOW_WIDTH_MIN: u32 = 1;
pub const WINDOW_WIDTH_MAX: u32 = 32000;
/// Allowed window center range.
pub const WINDOW_CENTER_MIN: i32 = -32000;
pub const WINDOW_CENTER_MAX: i32 = 32000;

/// Identifier of a window slot, independent from its width, center and name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WindowSlot {
    One,
    Two,
    Three,
    Four,
    Five,
    Six,
    Seven,
    Eight,
    Nine,
    Zero,
}

impl Default for WindowSlot {
    fn default() -> Self {
        Self::One
    }
}

impl WindowSlot {
    pub const BUILT_IN: [Self; WINDOW_SLOT_COUNT] = [Self::One, Self::Two, Self::Three, Self::Four];
    pub const EXTRA: [Self; 6] = [
        Self::Five,
        Self::Six,
        Self::Seven,
        Self::Eight,
        Self::Nine,
        Self::Zero,
    ];

    pub fn all() -> impl Iterator<Item = Self> {
        Self::BUILT_IN.into_iter().chain(Self::EXTRA)
    }

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn number(self) -> u8 {
        (self.index() as u8 + 1) % 10
    }

    pub const fn key_label(self) -> &'static str {
        ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"][self.number() as usize]
    }

    /// Map a physical digit key to its slot.
    pub const fn for_key_number(number: u8) -> Option<Self> {
        match number {
            1..=4 => Some(Self::BUILT_IN[number as usize - 1]),
            5..=9 => Some(Self::EXTRA[number as usize - 5]),
            0 => Some(Self::Zero),
            _ => None,
        }
    }
}

/// Names must be non-empty after trimming, single-line and control-free.
pub fn window_name_is_valid(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty()
        && trimmed.chars().count() <= WINDOW_NAME_MAX_CHARS
        && !name.chars().any(char::is_control)
}

pub const fn window_width_is_valid(width: u32) -> bool {
    width >= WINDOW_WIDTH_MIN && width <= WINDOW_WIDTH_MAX
}

pub const fn window_center_is_valid(center: i32) -> bool {
    center >= WINDOW_CENTER_MIN && center <= WINDOW_CENTER_MAX
}

/// Width and center of one window. Slot identity is kept separately.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowValues {
    width: u32,
    center: i32,
}

impl WindowValues {
    pub fn new(width: u32, center: i32) -> Option<Self> {
        (window_width_is_valid(width) && window_center_is_valid(center))
            .then_some(Self { width, center })
    }

    pub const fn width(self) -> u32 {
        self.width
    }

    pub const fn center(self) -> i32 {
        self.center
    }

    pub fn label(self) -> String {
        format!("{}/{}", self.width, self.center)
    }

    pub fn window(self) -> LinearWindow {
        LinearWindow::new(f64::from(self.width), f64::from(self.center))
            .expect("validated window values are accepted by LinearWindow")
    }
}

/// Logical points per unit of window change while dragging W/C with held W.
pub const WINDOW_DRAG_POINTS_PER_UNIT: f64 = 4.0;

fn adjust_width_from_anchor(start: u32, dx: f64) -> u32 {
    if dx.is_nan() {
        return start;
    }
    let raw = f64::from(start) + WINDOW_DRAG_POINTS_PER_UNIT * dx;
    if raw.is_nan() {
        return start;
    }
    let min = f64::from(WINDOW_WIDTH_MIN);
    let max = f64::from(WINDOW_WIDTH_MAX);
    if raw <= min {
        return WINDOW_WIDTH_MIN;
    }
    if raw >= max {
        return WINDOW_WIDTH_MAX;
    }
    let rounded = raw.round();
    if rounded <= min {
        WINDOW_WIDTH_MIN
    } else if rounded >= max {
        WINDOW_WIDTH_MAX
    } else {
        rounded as u32
    }
}

fn adjust_center_from_anchor(start: i32, dy: f64) -> i32 {
    if dy.is_nan() {
        return start;
    }
    let raw = f64::from(start) + WINDOW_DRAG_POINTS_PER_UNIT * dy;
    if raw.is_nan() {
        return start;
    }
    let min = f64::from(WINDOW_CENTER_MIN);
    let max = f64::from(WINDOW_CENTER_MAX);
    if raw <= min {
        return WINDOW_CENTER_MIN;
    }
    if raw >= max {
        return WINDOW_CENTER_MAX;
    }
    let rounded = raw.round();
    if rounded <= min {
        WINDOW_CENTER_MIN
    } else if rounded >= max {
        WINDOW_CENTER_MAX
    } else {
        rounded as i32
    }
}

/// Recompute a window from the gesture anchor and its starting values:
/// `W = clamp(round(W0 + 4*dx), 1, 32000)` and
/// `C = clamp(round(C0 + 4*dy), -32000, 32000)`.
///
/// Non-finite deltas never panic: NaN leaves that axis unchanged and
/// infinities or huge finite values clamp to the bounds. Because the result
/// is always computed from the anchor, returning the pointer to the anchor
/// restores the exact start values and hitting a bound leaves no hidden debt.
pub fn adjust_window_from_anchor(
    start: WindowValues,
    anchor: [f64; 2],
    pointer: [f64; 2],
) -> WindowValues {
    let dx = pointer[0] - anchor[0];
    let dy = pointer[1] - anchor[1];
    let width = adjust_width_from_anchor(start.width(), dx);
    let center = adjust_center_from_anchor(start.center(), dy);
    WindowValues::new(width, center).expect("adjusted window values stay in range")
}

/// Editable row of the F2 window table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowLevel {
    name: String,
    values: WindowValues,
}

impl WindowLevel {
    pub fn new(name: impl Into<String>, width: u32, center: i32) -> Option<Self> {
        let name = name.into();
        if !window_name_is_valid(&name) {
            return None;
        }
        let values = WindowValues::new(width, center)?;
        Some(Self {
            name: name.trim().to_string(),
            values,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn values(&self) -> WindowValues {
        self.values
    }

    pub fn width(&self) -> u32 {
        self.values.width()
    }

    pub fn center(&self) -> i32 {
        self.values.center()
    }

    pub fn label(&self) -> String {
        self.values.label()
    }

    pub fn window(&self) -> LinearWindow {
        self.values.window()
    }
}

/// Four built-in presets and optional presets keyed by physical digit. Values are validated on construction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowLevels {
    levels: [WindowLevel; WINDOW_SLOT_COUNT],
    extra: BTreeMap<WindowSlot, WindowLevel>,
}

impl Default for WindowLevels {
    fn default() -> Self {
        Self {
            extra: BTreeMap::new(),
            levels: [
                WindowLevel::new("Мягкие ткани", 400, 40).expect("default window is valid"),
                WindowLevel::new("Лёгкие", 1500, -600).expect("default window is valid"),
                WindowLevel::new("Кости", 2500, 480).expect("default window is valid"),
                WindowLevel::new("Ангио", 600, 300).expect("default window is valid"),
            ],
        }
    }
}

impl WindowLevels {
    pub fn from_array(levels: [WindowLevel; WINDOW_SLOT_COUNT]) -> Self {
        Self {
            levels,
            extra: BTreeMap::new(),
        }
    }

    pub fn set(&mut self, slot: WindowSlot, level: WindowLevel) {
        if let Some(target) = self.levels.get_mut(slot.index()) {
            *target = level;
        } else {
            self.extra.insert(slot, level);
        }
    }

    pub fn slots(&self) -> impl Iterator<Item = WindowSlot> + '_ {
        WindowSlot::BUILT_IN
            .into_iter()
            .chain(self.extra.keys().copied())
    }

    pub fn contains(&self, slot: WindowSlot) -> bool {
        slot.index() < WINDOW_SLOT_COUNT || self.extra.contains_key(&slot)
    }

    /// A stale selection after removing a shortcut renders with preset 1.
    pub fn level(&self, slot: WindowSlot) -> &WindowLevel {
        self.levels
            .get(slot.index())
            .or_else(|| self.extra.get(&slot))
            .unwrap_or(&self.levels[0])
    }

    /// Built-in presets in key order.
    pub fn levels(&self) -> &[WindowLevel; WINDOW_SLOT_COUNT] {
        &self.levels
    }
}

/// Modality value (HU) of column `x`: `4*x - 1024`, evaluated as signed.
fn column_hu(x: usize) -> f64 {
    debug_assert!(x < FRAME_SIDE);
    f64::from(4 * x as i32 - 1024)
}

/// Bit-packed per-pixel coverage for an image with regions without data.
/// Row-major; `true` means the matching HU slot is a valid sample. Fully covered
/// images keep no mask at all. Absence of data is represented by this mask, not
/// by NaN or a special HU value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoverageMask {
    bits: Vec<u64>,
    len: usize,
    valid_count: usize,
}

impl CoverageMask {
    /// Allocation size in bytes for `pixels` one-bit coverage flags.
    pub fn bytes_for(pixels: usize) -> Option<usize> {
        let words = pixels
            .checked_add(COVERAGE_WORD_BITS - 1)?
            .checked_div(COVERAGE_WORD_BITS)?;
        words.checked_mul(std::mem::size_of::<u64>())
    }

    fn empty(len: usize) -> Option<Self> {
        if len == 0 {
            return None;
        }
        let words = len
            .checked_add(COVERAGE_WORD_BITS - 1)?
            .checked_div(COVERAGE_WORD_BITS)?;
        let mut bits = Vec::new();
        bits.try_reserve_exact(words).ok()?;
        bits.resize(words, 0);
        Some(Self {
            bits,
            len,
            valid_count: 0,
        })
    }

    /// Build a mask from a per-pixel validity predicate. Rejects zero length.
    pub fn from_validity(len: usize, mut is_valid: impl FnMut(usize) -> bool) -> Option<Self> {
        let mut mask = Self::empty(len)?;
        for index in 0..len {
            if is_valid(index) {
                mask.mark_valid(index);
            }
        }
        Some(mask)
    }

    /// Build a mask from packed little-endian bits. Rejects zero length,
    /// wrong word count and non-zero unused high bits in the last word.
    pub fn from_words(len: usize, bits: Vec<u64>) -> Option<Self> {
        if len == 0 {
            return None;
        }
        let expected_words = len
            .checked_add(COVERAGE_WORD_BITS - 1)?
            .checked_div(COVERAGE_WORD_BITS)?;
        if bits.len() != expected_words {
            return None;
        }
        let used_in_last = len % COVERAGE_WORD_BITS;
        if used_in_last != 0 {
            let allowed = (1u64 << used_in_last) - 1;
            if bits[expected_words - 1] & !allowed != 0 {
                return None;
            }
        }
        let valid_count = bits
            .iter()
            .map(|word| word.count_ones() as usize)
            .sum::<usize>();
        Some(Self {
            bits,
            len,
            valid_count,
        })
    }

    fn mark_valid(&mut self, index: usize) {
        let Some(word) = self.bits.get_mut(index / COVERAGE_WORD_BITS) else {
            return;
        };
        let bit = 1u64 << (index % COVERAGE_WORD_BITS);
        if *word & bit == 0 {
            *word |= bit;
            self.valid_count += 1;
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn is_valid(&self, index: usize) -> bool {
        if index >= self.len {
            return false;
        }
        self.bits
            .get(index / COVERAGE_WORD_BITS)
            .is_some_and(|word| word & (1u64 << (index % COVERAGE_WORD_BITS)) != 0)
    }

    pub fn valid_count(&self) -> usize {
        self.valid_count
    }

    pub fn invalid_count(&self) -> usize {
        self.len - self.valid_count
    }

    pub fn all_valid(&self) -> bool {
        self.valid_count == self.len
    }

    pub fn bytes_used(&self) -> usize {
        self.bits
            .capacity()
            .saturating_mul(std::mem::size_of::<u64>())
    }
}

/// Controlled CPU bytes for an image with `pixels` slots: f64 HU storage
/// plus the worst-case one-bit coverage mask. Used to validate and reserve
/// memory before decoding allocates a frame.
pub fn image_bytes_for_pixels(pixels: usize) -> Option<usize> {
    pixels
        .checked_mul(std::mem::size_of::<f64>())?
        .checked_add(CoverageMask::bytes_for(pixels)?)
}

/// Controlled CPU bytes for the 8-bit display copy of a `FrameState`.
pub fn display_gray_bytes_for_pixels(pixels: usize) -> Option<usize> {
    Some(pixels)
}

/// CPU staging estimate for egui's 32-bit `ColorImage` copy while uploading a
/// grayscale frame. This is a temporary allocation, not a second stored frame.
pub fn display_staging_bytes_for_pixels(pixels: usize) -> Option<usize> {
    pixels.checked_mul(std::mem::size_of::<u32>())
}

/// Estimate for one uploaded RGBA8 texture. This is a GPU estimate kept apart
/// from exact controlled CPU byte accounting.
pub fn texture_estimate_bytes_for_pixels(pixels: usize) -> Option<usize> {
    pixels.checked_mul(4)
}

/// Decoded image in row-major order: one value per pixel, already in HU.
/// Pixel spacing is `[row_spacing, column_spacing]` as in DICOM PixelSpacing.
/// An optional coverage mask marks samples without data; the raw `hu` slot at an
/// uncovered pixel is not a measurement and must not be read (`hu_at`).
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    columns: usize,
    rows: usize,
    pixel_spacing: [f64; 2],
    hu: Vec<f64>,
    instance_number: Option<i64>,
    coverage: Option<CoverageMask>,
    gpu: Option<std::sync::Arc<crate::mpr_slab::gpu::GpuPlane>>,
}

impl Image {
    /// Build an image from validated dimensions, geometry and HU values.
    /// Returns `None` for zero sizes, invalid spacing or a length mismatch.
    pub fn new(columns: usize, rows: usize, pixel_spacing: [f64; 2], hu: Vec<f64>) -> Option<Self> {
        if columns == 0 || rows == 0 {
            return None;
        }
        if !pixel_spacing[0].is_finite()
            || pixel_spacing[0] <= 0.0
            || !pixel_spacing[1].is_finite()
            || pixel_spacing[1] <= 0.0
        {
            return None;
        }
        let pixels = columns.checked_mul(rows)?;
        if hu.len() != pixels {
            return None;
        }
        Some(Self {
            columns,
            rows,
            pixel_spacing,
            hu,
            instance_number: None,
            coverage: None,
            gpu: None,
        })
    }

    pub(crate) fn from_gpu(
        spec: crate::mpr::PlaneSampleSpec,
        plane: std::sync::Arc<crate::mpr_slab::gpu::GpuPlane>,
    ) -> Self {
        Self {
            columns: spec.columns,
            rows: spec.rows,
            pixel_spacing: [spec.row_step_mm, spec.column_step_mm],
            hu: Vec::new(),
            coverage: None,
            instance_number: None,
            gpu: Some(plane),
        }
    }

    pub fn gpu_plane(&self) -> Option<&crate::mpr_slab::gpu::GpuPlane> {
        self.gpu.as_deref()
    }

    /// Geometry and memory queries never force a measurement readback.
    fn stored(&self) -> &Self {
        self.gpu_plane().map_or(self, |plane| plane.cpu_image())
    }

    /// Attach a coverage mask after validating its length against the image.
    /// An all-valid mask is dropped: fully covered images allocate no second
    /// array. Use `Image::new` for regular 2D and orthogonal MPR frames.
    pub fn with_coverage(mut self, mask: CoverageMask) -> Option<Self> {
        if let Some(plane) = self.gpu.take() {
            let image = plane
                .cpu_image()
                .clone()
                .with_instance_number(self.instance_number);
            return image.with_coverage(mask);
        }
        if mask.len() != self.hu.len() {
            return None;
        }
        if mask.all_valid() {
            self.coverage = None;
        } else {
            self.coverage = Some(mask);
        }
        Some(self)
    }

    pub fn coverage(&self) -> Option<&CoverageMask> {
        self.stored().coverage.as_ref()
    }

    /// Row-major coverage of one stored pixel. Unmasked images are covered.
    pub fn is_covered_index(&self, index: usize) -> bool {
        if index >= self.columns * self.rows {
            return false;
        }
        self.coverage().is_none_or(|mask| mask.is_valid(index))
    }

    pub fn is_pixel_covered(&self, column: usize, row: usize) -> bool {
        if column >= self.columns || row >= self.rows {
            return false;
        }
        let Some(index) = row
            .checked_mul(self.columns)
            .and_then(|value| value.checked_add(column))
        else {
            return false;
        };
        self.is_covered_index(index)
    }

    /// Whether the pixel displayed under a continuous pixel-centre point has
    /// data. The point maps to the containing pixel (`[-0.5, columns-0.5)`);
    /// out-of-image or non-finite points are uncovered.
    pub fn is_point_covered(&self, point: [f64; 2]) -> bool {
        if !point[0].is_finite() || !point[1].is_finite() {
            return false;
        }
        let epsilon = 1e-9;
        if point[0] < -0.5 - epsilon
            || point[1] < -0.5 - epsilon
            || point[0] > self.columns as f64 - 0.5 + epsilon
            || point[1] > self.rows as f64 - 0.5 + epsilon
        {
            return false;
        }
        let column =
            ((point[0] + 0.5).floor() as isize).clamp(0, self.columns as isize - 1) as usize;
        let row = ((point[1] + 0.5).floor() as isize).clamp(0, self.rows as isize - 1) as usize;
        self.is_pixel_covered(column, row)
    }

    /// HU of one covered pixel. Returns `None` outside the image or outside
    /// coverage, so raw invalid slots never become numeric results.
    pub fn hu_at(&self, column: usize, row: usize) -> Option<f64> {
        if column >= self.columns || row >= self.rows {
            return None;
        }
        let index = row.checked_mul(self.columns)?.checked_add(column)?;
        if !self.is_covered_index(index) {
            return None;
        }
        self.hu().get(index).copied()
    }

    /// CPU bytes for HU and coverage, reserving the full readback for a GPU plane.
    pub fn bytes_used(&self) -> usize {
        if self.gpu.is_some() {
            return crate::mpr::plane_sample_bytes(self.columns, self.rows).unwrap_or(usize::MAX);
        }
        self.hu
            .capacity()
            .saturating_mul(std::mem::size_of::<f64>())
            .saturating_add(self.coverage.as_ref().map_or(0, |mask| mask.bytes_used()))
    }

    /// Attach optional DICOM InstanceNumber (0020,0013) parsed alongside the
    /// frame. It is display metadata only and never affects geometry or HU.
    pub fn with_instance_number(mut self, instance_number: Option<i64>) -> Self {
        self.instance_number = instance_number;
        self
    }

    pub fn instance_number(&self) -> Option<i64> {
        self.instance_number
    }

    pub fn columns(&self) -> usize {
        self.columns
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    /// `[row_spacing, column_spacing]` from DICOM PixelSpacing.
    pub fn pixel_spacing(&self) -> [f64; 2] {
        self.pixel_spacing
    }

    pub fn hu(&self) -> &[f64] {
        &self.stored().hu
    }

    /// Physical width on screen: `Columns * PixelSpacing[1]`.
    pub fn display_width(&self) -> f64 {
        self.columns as f64 * self.pixel_spacing[1]
    }

    /// Physical height on screen: `Rows * PixelSpacing[0]`.
    pub fn display_height(&self) -> f64 {
        self.rows as f64 * self.pixel_spacing[0]
    }

    /// Width divided by height in physical units, for aspect-preserving layout.
    pub fn display_aspect_ratio(&self) -> f64 {
        self.display_width() / self.display_height()
    }

    /// Convert cached HU values to 8-bit gray through the given window.
    /// Uncovered slots become `0` here and are never passed to the window; the
    /// display uses `render_rgb`/the cached coverage to paint them as background.
    pub fn render(&self, window: LinearWindow) -> Vec<u8> {
        if self.gpu.is_some() {
            return self.stored().render(window);
        }
        let mut pixels = Vec::with_capacity(self.hu.len());
        for (index, &value) in self.hu.iter().enumerate() {
            pixels.push(if self.is_covered_index(index) {
                window.gray(value)
            } else {
                0
            });
        }
        pixels
    }

    /// Render row-major RGB8. Covered pixels pass through the window; uncovered
    /// pixels receive `background` verbatim for every W/C and never read the
    /// raw HU slot.
    pub fn render_rgb(&self, window: LinearWindow, background: [u8; 3]) -> Vec<u8> {
        if self.gpu.is_some() {
            return self.stored().render_rgb(window, background);
        }
        let mut pixels = Vec::with_capacity(self.hu.len().saturating_mul(3));
        for (index, &value) in self.hu.iter().enumerate() {
            if self.is_covered_index(index) {
                let gray = window.gray(value);
                pixels.extend_from_slice(&[gray, gray, gray]);
            } else {
                pixels.extend_from_slice(&background);
            }
        }
        pixels
    }
}

/// Synthetic 512x512 frame: value in column `x` equals `4*x - 1024` HU.
pub fn synthetic_image() -> Image {
    let mut hu = Vec::with_capacity(FRAME_PIXELS);
    for _ in 0..FRAME_SIDE {
        for x in 0..FRAME_SIDE {
            hu.push(column_hu(x));
        }
    }
    Image::new(FRAME_SIDE, FRAME_SIDE, [1.0, 1.0], hu).expect("synthetic image is valid")
}

/// Per-place window selection: a shared preset slot plus an optional manual
/// W/C override. Preset definitions stay in the shared `WindowLevels`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowChoice {
    preset: WindowSlot,
    manual: Option<WindowValues>,
}

impl WindowChoice {
    pub fn new(preset: WindowSlot) -> Self {
        Self {
            preset,
            manual: None,
        }
    }

    pub const fn preset(self) -> WindowSlot {
        self.preset
    }

    pub const fn manual(self) -> Option<WindowValues> {
        self.manual
    }

    /// Select a preset slot and drop any manual override for this place.
    /// Returns true only when the selection actually changed.
    pub fn set_preset(&mut self, preset: WindowSlot) -> bool {
        if self.preset == preset && self.manual.is_none() {
            return false;
        }
        self.preset = preset;
        self.manual = None;
        true
    }

    /// Removing a preset must not discard a neighboring place's manual W/C.
    pub fn reconcile(&mut self, levels: &WindowLevels) {
        if !levels.contains(self.preset) {
            self.preset = WindowSlot::default();
        }
    }

    /// Set an explicit manual W/C override for this place.
    pub fn set_manual(&mut self, values: WindowValues) -> bool {
        if self.manual == Some(values) {
            return false;
        }
        self.manual = Some(values);
        true
    }

    /// Return to the shared preset without changing the selected slot.
    pub fn clear_manual(&mut self) -> bool {
        self.manual.take().is_some()
    }

    /// Effective values for rendering this place with the shared presets.
    pub fn values(self, levels: &WindowLevels) -> WindowValues {
        self.manual
            .unwrap_or_else(|| levels.level(self.preset).values())
    }
}

/// Active slot, its current window values and cached grayscale pixels for one image.
#[derive(Clone, Debug)]
pub struct FrameState {
    slot: WindowSlot,
    values: WindowValues,
    image: Image,
    pixels: std::sync::OnceLock<Vec<u8>>,
}

impl Default for FrameState {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameState {
    /// Synthetic frame with the default slot and its default values.
    pub fn new() -> Self {
        let defaults = WindowLevels::default();
        let slot = WindowSlot::default();
        Self::from_image_with_window(synthetic_image(), slot, defaults.level(slot).values())
    }

    /// Decoded image with the default slot and its default values.
    pub fn from_image(image: Image) -> Self {
        let defaults = WindowLevels::default();
        let slot = WindowSlot::default();
        Self::from_image_with_window(image, slot, defaults.level(slot).values())
    }

    /// Decoded image rendered through the given slot and current window values.
    /// Used when a new slice arrives while the user already changed W/C.
    pub fn from_image_with_window(image: Image, slot: WindowSlot, values: WindowValues) -> Self {
        let pixels = Self::initial_pixels(&image, values);
        Self {
            slot,
            values,
            image,
            pixels,
        }
    }

    pub fn slot(&self) -> WindowSlot {
        self.slot
    }

    pub fn values(&self) -> WindowValues {
        self.values
    }

    pub fn image(&self) -> &Image {
        &self.image
    }

    pub fn pixels(&self) -> &[u8] {
        self.pixels
            .get_or_init(|| self.image.render(self.values.window()))
    }

    fn initial_pixels(image: &Image, values: WindowValues) -> std::sync::OnceLock<Vec<u8>> {
        if image.gpu.is_some() {
            std::sync::OnceLock::new()
        } else {
            std::sync::OnceLock::from(image.render(values.window()))
        }
    }

    /// Switch slots and/or update the numbers under the same slot. Returns
    /// `true` only when the slot or the actual window values changed, so a
    /// rename or an edit of another slot never re-renders the cached frame.
    #[must_use]
    pub fn set_preset(&mut self, slot: WindowSlot, values: WindowValues) -> bool {
        if self.slot == slot && self.values == values {
            return false;
        }
        self.slot = slot;
        self.values = values;
        self.pixels = Self::initial_pixels(&self.image, values);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(pixels: &[u8], x: usize, y: usize) -> u8 {
        pixels[y * FRAME_SIDE + x]
    }

    fn default_values(slot: WindowSlot) -> WindowValues {
        WindowLevels::default().level(slot).values()
    }

    #[test]
    fn defaults_match_app_config_window_levels() {
        let levels = WindowLevels::default();
        let expected = [
            (WindowSlot::One, "Мягкие ткани", 400, 40),
            (WindowSlot::Two, "Лёгкие", 1500, -600),
            (WindowSlot::Three, "Кости", 2500, 480),
            (WindowSlot::Four, "Ангио", 600, 300),
        ];
        for (slot, name, width, center) in expected {
            let level = levels.level(slot);
            assert_eq!(level.name(), name);
            assert_eq!(level.width(), width);
            assert_eq!(level.center(), center);
            assert_eq!(level.label(), format!("{width}/{center}"));
        }
    }

    #[test]
    fn window_choice_keeps_preset_and_manual_separate_and_uses_shared_levels() {
        let levels = WindowLevels::default();
        let mut choice = WindowChoice::default();
        assert_eq!(choice.preset(), WindowSlot::One);
        assert_eq!(choice.manual(), None);
        assert_eq!(choice.values(&levels), default_values(WindowSlot::One));

        assert!(choice.set_preset(WindowSlot::Three));
        assert!(!choice.set_preset(WindowSlot::Three));
        assert_eq!(choice.values(&levels), default_values(WindowSlot::Three));

        let manual = WindowValues::new(777, -123).expect("valid manual window");
        assert!(choice.set_manual(manual));
        assert!(!choice.set_manual(manual));
        assert_eq!(choice.preset(), WindowSlot::Three);
        assert_eq!(choice.manual(), Some(manual));
        assert_eq!(choice.values(&levels), manual);

        // Selecting a preset of the same slot also drops manual W/C.
        assert!(choice.set_preset(WindowSlot::Three));
        assert_eq!(choice.manual(), None);
        assert_eq!(choice.values(&levels), default_values(WindowSlot::Three));

        assert!(choice.set_manual(manual));
        assert!(choice.clear_manual());
        assert!(!choice.clear_manual());
        assert_eq!(choice.values(&levels), default_values(WindowSlot::Three));
    }

    #[test]
    fn frame_is_512_square_with_identical_rows() {
        let frame = FrameState::new();
        let pixels = frame.pixels();
        assert_eq!(FRAME_SIDE, 512);
        assert_eq!(pixels.len(), 262_144);
        assert_eq!(frame.image().columns(), 512);
        assert_eq!(frame.image().rows(), 512);

        let first_row = &pixels[..FRAME_SIDE];
        for row in pixels.chunks_exact(FRAME_SIDE).skip(1) {
            assert_eq!(row, first_row);
        }
    }

    #[test]
    fn default_window_columns_match_expected_gray() {
        let frame = FrameState::new();
        assert_eq!(frame.slot(), WindowSlot::One);
        assert_eq!(frame.values(), default_values(WindowSlot::One));
        let pixels = frame.pixels();
        assert_eq!(pixel(pixels, 0, 0), 0);
        assert_eq!(pixel(pixels, 266, 0), 128);
        assert_eq!(pixel(pixels, 511, 0), 255);
    }

    #[test]
    fn all_four_slots_select_their_numeric_windows() {
        let start = WindowValues::new(1, 0).expect("valid window");
        let mut frame =
            FrameState::from_image_with_window(synthetic_image(), WindowSlot::Four, start);
        for slot in WindowSlot::BUILT_IN {
            let values = default_values(slot);
            assert!(frame.set_preset(slot, values), "{slot:?}");
            assert_eq!(frame.slot(), slot);
            assert_eq!(frame.values(), values);
            assert_eq!(
                pixel(frame.pixels(), 266, 0),
                values.window().gray(column_hu(266))
            );
            assert!(!frame.set_preset(slot, values));
        }
        let one = default_values(WindowSlot::One);
        assert!(frame.set_preset(WindowSlot::One, one));
        assert_eq!(pixel(frame.pixels(), 266, 0), 128);
    }

    #[test]
    fn same_slot_with_new_numbers_rerenders_and_w1_negative_center_thresholds() {
        let mut frame = FrameState::new();
        let threshold = WindowValues::new(1, -2).expect("valid W=1 C<0");
        assert!(frame.set_preset(WindowSlot::One, threshold));
        assert_eq!(frame.slot(), WindowSlot::One);
        assert_eq!(frame.values(), threshold);
        // Column 266 is 40 HU; column 265 is 36 HU. With W=1, C=-2 the
        // threshold is between -2.5 and -2.49, so both are white.
        assert_eq!(pixel(frame.pixels(), 265, 0), 255);
        // Synthetic column 0 is -1024 HU, still below threshold.
        assert_eq!(pixel(frame.pixels(), 0, 0), 0);

        let image =
            Image::new(4, 1, [1.0, 1.0], vec![-2.5, -2.49, -2.0, 0.0]).expect("valid image");
        let mut frame = FrameState::from_image_with_window(image, WindowSlot::Three, threshold);
        assert_eq!(frame.slot(), WindowSlot::Three);
        assert_eq!(frame.pixels(), &[0, 255, 255, 255]);
        assert!(frame.set_preset(WindowSlot::Three, default_values(WindowSlot::Three)));
        assert_ne!(frame.values(), threshold);
    }

    #[test]
    fn key_two_changes_column_266_and_key_one_restores_it() {
        let mut frame = FrameState::new();
        let initial = pixel(frame.pixels(), 266, 0);
        assert_eq!(initial, 128);

        let key_two = WindowSlot::for_key_number(2).expect("slot for key 2");
        assert!(frame.set_preset(key_two, default_values(key_two)));
        let changed = pixel(frame.pixels(), 266, 0);
        assert_ne!(changed, initial);
        assert_eq!(
            changed,
            default_values(key_two).window().gray(column_hu(266))
        );
        assert!(!frame.set_preset(key_two, default_values(key_two)));

        let key_one = WindowSlot::for_key_number(1).expect("slot for key 1");
        assert!(frame.set_preset(key_one, default_values(key_one)));
        assert_eq!(pixel(frame.pixels(), 266, 0), initial);
        assert_eq!(WindowSlot::for_key_number(10), None);
    }

    #[test]
    fn slot_numbers_are_separate_from_names_and_ranges() {
        assert_eq!(WindowSlot::BUILT_IN.map(WindowSlot::number), [1, 2, 3, 4]);
        assert_eq!(
            WindowSlot::EXTRA.map(WindowSlot::number),
            [5, 6, 7, 8, 9, 0]
        );
        for slot in WindowSlot::all() {
            assert_eq!(WindowSlot::for_key_number(slot.number()), Some(slot));
            assert_eq!(slot.key_label(), slot.number().to_string());
        }
        assert_eq!(WindowSlot::for_key_number(1), Some(WindowSlot::One));
        assert_eq!(WindowSlot::for_key_number(2), Some(WindowSlot::Two));
        assert_eq!(WindowSlot::for_key_number(3), Some(WindowSlot::Three));
        assert_eq!(WindowSlot::for_key_number(4), Some(WindowSlot::Four));
    }

    #[test]
    fn window_validation_bounds_and_names() {
        assert!(WindowValues::new(1, -32000).is_some());
        assert!(WindowValues::new(32000, 32000).is_some());
        assert!(WindowValues::new(0, 0).is_none());
        assert!(WindowValues::new(32001, 0).is_none());
        assert!(WindowValues::new(1, -32001).is_none());
        assert!(WindowValues::new(1, 32001).is_none());

        assert!(WindowLevel::new("Мягкие ткани, 1/2", 400, 40).is_some());
        assert!(WindowLevel::new("  с пробелами  ", 400, 40)
            .map(|level| level.name() == "с пробелами")
            .unwrap_or(false));
        let forty = "ж".repeat(WINDOW_NAME_MAX_CHARS);
        assert!(WindowLevel::new(forty.clone(), 400, 40).is_some());
        assert!(WindowLevel::new("ж".repeat(WINDOW_NAME_MAX_CHARS + 1), 400, 40).is_none());
        assert!(WindowLevel::new("", 400, 40).is_none());
        assert!(WindowLevel::new("   ", 400, 40).is_none());
        assert!(WindowLevel::new("две\nстроки", 400, 40).is_none());
        assert!(WindowLevel::new("табуляция\tвнутри", 400, 40).is_none());
        assert!(WindowLevel::new("управляющий\u{0007}", 400, 40).is_none());
    }

    #[test]
    fn geometry_uses_pixel_spacing_without_transpose() {
        let image = Image::new(4, 2, [2.0, 0.5], vec![0.0; 8]).expect("valid image");
        assert_eq!(image.columns(), 4);
        assert_eq!(image.rows(), 2);
        assert_eq!(image.pixel_spacing(), [2.0, 0.5]);
        assert_eq!(image.display_width(), 2.0);
        assert_eq!(image.display_height(), 4.0);
        assert_eq!(image.display_aspect_ratio(), 0.5);
    }

    #[test]
    fn render_keeps_row_major_order() {
        let image = Image::new(
            3,
            2,
            [1.0, 1.0],
            vec![0.0, 100.0, 200.0, 50.0, 150.0, 250.0],
        )
        .expect("valid image");
        let window = LinearWindow::new(256.0, 128.0).expect("valid window");
        assert_eq!(image.render(window), vec![0, 100, 200, 50, 150, 250]);
    }

    #[test]
    fn image_rejects_invalid_geometry_and_length() {
        assert!(Image::new(0, 1, [1.0, 1.0], vec![0.0]).is_none());
        assert!(Image::new(1, 0, [1.0, 1.0], vec![0.0]).is_none());
        assert!(Image::new(1, 1, [0.0, 1.0], vec![0.0]).is_none());
        assert!(Image::new(1, 1, [1.0, -1.0], vec![0.0]).is_none());
        assert!(Image::new(1, 1, [f64::NAN, 1.0], vec![0.0]).is_none());
        assert!(Image::new(1, 1, [1.0, f64::INFINITY], vec![0.0]).is_none());
        assert!(Image::new(2, 2, [1.0, 1.0], vec![0.0; 3]).is_none());
    }

    #[test]
    fn arriving_image_keeps_slot_and_values_selected_during_decode() {
        let image = Image::new(3, 1, [1.0, 1.0], vec![-1000.0, 40.0, 500.0]).expect("valid image");
        let values = default_values(WindowSlot::Two);
        let frame = FrameState::from_image_with_window(image.clone(), WindowSlot::Two, values);
        assert_eq!(frame.slot(), WindowSlot::Two);
        assert_eq!(frame.values(), values);
        assert_eq!(
            frame.pixels(),
            &[-1000.0, 40.0, 500.0].map(|value| values.window().gray(value))
        );

        let mut old =
            FrameState::from_image(Image::new(1, 1, [1.0, 1.0], vec![40.0]).expect("valid image"));
        assert!(old.set_preset(WindowSlot::Two, values));
        assert_eq!(old.slot(), WindowSlot::Two);
        assert_eq!(old.values(), values);
    }

    #[test]
    fn manual_window_drag_directions_diagonal_scale_rounding_and_return() {
        let start = WindowValues::new(400, 40).expect("valid start");
        let anchor = [0.0, 0.0];
        // Right widens, left narrows, down raises center, up lowers it.
        assert_eq!(
            adjust_window_from_anchor(start, anchor, [10.0, 0.0]),
            WindowValues::new(440, 40).unwrap()
        );
        assert_eq!(
            adjust_window_from_anchor(start, anchor, [-10.0, 0.0]),
            WindowValues::new(360, 40).unwrap()
        );
        assert_eq!(
            adjust_window_from_anchor(start, anchor, [0.0, 10.0]),
            WindowValues::new(400, 80).unwrap()
        );
        assert_eq!(
            adjust_window_from_anchor(start, anchor, [0.0, -10.0]),
            WindowValues::new(400, 0).unwrap()
        );
        assert_eq!(
            adjust_window_from_anchor(start, anchor, [5.0, -2.0]),
            WindowValues::new(420, 32).unwrap()
        );

        // Four units per logical point and rounding after scaling.
        assert_eq!(
            adjust_window_from_anchor(start, anchor, [0.25, 0.25]),
            WindowValues::new(401, 41).unwrap()
        );
        assert_eq!(
            adjust_window_from_anchor(start, anchor, [0.124, 0.124]),
            WindowValues::new(400, 40).unwrap()
        );
        assert_eq!(
            adjust_window_from_anchor(start, anchor, [0.125, 0.125]),
            WindowValues::new(401, 41).unwrap()
        );
        assert_eq!(
            adjust_window_from_anchor(start, anchor, [1.5, -1.5]),
            WindowValues::new(406, 34).unwrap()
        );

        // Large offsets and returning exactly to the anchor are reversible.
        let far = adjust_window_from_anchor(start, anchor, [50.0, -30.0]);
        assert_eq!(far, WindowValues::new(600, -80).unwrap());
        assert_eq!(adjust_window_from_anchor(start, anchor, anchor), start);
        // Fractional anchor/pointer coordinates use logical points.
        assert_eq!(
            adjust_window_from_anchor(start, [10.25, -3.5], [12.25, 1.5],),
            WindowValues::new(408, 60).unwrap()
        );
    }

    #[test]
    fn manual_window_drag_bounds_no_debt_and_unnumeric_coordinates() {
        let start = WindowValues::new(400, 40).unwrap();
        let anchor = [100.0, 100.0];

        // Hitting a bound clamps without accumulating hidden debt; the next
        // pointer position still computes from the original anchor.
        let max_w = adjust_window_from_anchor(start, anchor, [100000.0, 100.0]);
        assert_eq!(max_w.width(), WINDOW_WIDTH_MAX);
        assert_eq!(max_w.center(), 40);
        let near = adjust_window_from_anchor(start, anchor, [101.0, 100.0]);
        assert_eq!(near, WindowValues::new(404, 40).unwrap());
        assert_eq!(adjust_window_from_anchor(start, anchor, anchor), start);

        let min_c = adjust_window_from_anchor(start, anchor, [100.0, -100000.0]);
        assert_eq!(min_c.center(), WINDOW_CENTER_MIN);
        let max_c = adjust_window_from_anchor(start, anchor, [100.0, 100000.0]);
        assert_eq!(max_c.center(), WINDOW_CENTER_MAX);
        assert_eq!(
            adjust_window_from_anchor(start, anchor, [100.0, -999.0]),
            WindowValues::new(400, -4356).unwrap()
        );

        // Narrow window at W=1 with a negative center.
        let narrow = WindowValues::new(1, -2).unwrap();
        assert_eq!(
            adjust_window_from_anchor(narrow, anchor, [100.0, 100.0]),
            WindowValues::new(1, -2).unwrap()
        );
        assert_eq!(
            adjust_window_from_anchor(narrow, anchor, [100.5, 100.0]),
            WindowValues::new(3, -2).unwrap()
        );

        // Zero shift changes nothing.
        assert_eq!(
            adjust_window_from_anchor(start, [1.5, 2.5], [1.5, 2.5]),
            start
        );

        // NaN leaves the affected axis unchanged; infinities and huge
        // coordinates clamp to the legal bounds without panicking.
        assert_eq!(
            adjust_window_from_anchor(start, anchor, [f64::NAN, 105.0]),
            WindowValues::new(400, 60).unwrap()
        );
        assert_eq!(
            adjust_window_from_anchor(start, anchor, [105.0, f64::NAN]),
            WindowValues::new(420, 40).unwrap()
        );
        assert_eq!(
            adjust_window_from_anchor(start, anchor, [f64::NAN, f64::NAN]),
            start
        );
        assert_eq!(
            adjust_window_from_anchor(start, anchor, [f64::INFINITY, f64::NEG_INFINITY]),
            WindowValues::new(WINDOW_WIDTH_MAX, WINDOW_CENTER_MIN).unwrap()
        );
        assert_eq!(
            adjust_window_from_anchor(start, anchor, [f64::NEG_INFINITY, f64::INFINITY]),
            WindowValues::new(WINDOW_WIDTH_MIN, WINDOW_CENTER_MAX).unwrap()
        );
        assert_eq!(
            adjust_window_from_anchor(start, anchor, [1.0e300, -1.0e300]),
            WindowValues::new(WINDOW_WIDTH_MAX, WINDOW_CENTER_MIN).unwrap()
        );
        assert_eq!(
            adjust_window_from_anchor(start, [f64::NAN, f64::NAN], [5.0, 5.0]),
            start
        );
    }

    #[test]
    fn decoded_image_presets_and_return() {
        // Same values as the synthetic fixture: -1000, 40, 500 HU.
        let image = Image::new(3, 1, [1.0, 1.0], vec![-1000.0, 40.0, 500.0]).expect("valid image");
        let mut frame = FrameState::from_image(image);
        assert_eq!(frame.pixels(), &[0, 128, 255]);

        let two = default_values(WindowSlot::Two);
        assert!(frame.set_preset(WindowSlot::Two, two));
        assert_eq!(
            frame.pixels(),
            &[-1000.0, 40.0, 500.0].map(|value| two.window().gray(value))
        );
        assert!(!frame.set_preset(WindowSlot::Two, two));

        let one = default_values(WindowSlot::One);
        assert!(frame.set_preset(WindowSlot::One, one));
        assert_eq!(frame.pixels(), &[0, 128, 255]);
    }

    #[test]
    fn image_instance_number_is_optional_display_metadata() {
        let image = Image::new(1, 1, [1.0, 1.0], vec![0.0]).unwrap();
        assert_eq!(image.instance_number(), None);
        let image = image.with_instance_number(Some(205));
        assert_eq!(image.instance_number(), Some(205));
        assert_eq!(image.pixel_spacing(), [1.0, 1.0]);
        assert_eq!(image.hu(), &[0.0]);
    }

    #[test]
    fn n11i0_coverage_mask_validation_bytes_and_hu_at() {
        let mask =
            CoverageMask::from_validity(5, |index| matches!(index, 0 | 2 | 4)).expect("mask");
        assert_eq!(mask.len(), 5);
        assert_eq!(mask.valid_count(), 3);
        assert_eq!(mask.invalid_count(), 2);
        assert!(!mask.all_valid());
        assert!(mask.is_valid(0) && !mask.is_valid(1) && mask.is_valid(4));
        assert!(!mask.is_valid(5));
        assert_eq!(CoverageMask::bytes_for(5), Some(8));
        assert_eq!(CoverageMask::bytes_for(0), Some(0));
        assert_eq!(CoverageMask::bytes_for(usize::MAX), None);
        assert!(CoverageMask::from_validity(0, |_| true).is_none());
        assert_eq!(
            CoverageMask::from_words(5, vec![0b10101]),
            Some(mask.clone())
        );
        assert!(CoverageMask::from_words(5, vec![0b101010]).is_none());
        assert!(CoverageMask::from_words(5, vec![0b10101, 0]).is_none());
        assert!(CoverageMask::from_words(5, Vec::new()).is_none());
        assert!(CoverageMask::from_words(64, vec![0; 2]).is_none());
        assert!(CoverageMask::from_words(64, vec![u64::MAX]).is_some());

        let image =
            Image::new(2, 2, [1.0, 1.0], vec![0.0, -1000.0, f64::NAN, 40.0]).expect("image");
        assert!(image.coverage().is_none());
        assert!(image.is_point_covered([0.0, 0.0]));
        assert_eq!(image.hu_at(1, 0), Some(-1000.0));
        assert_eq!(image.hu_at(2, 0), None);
        assert_eq!(image.hu_at(0, 2), None);
        let wrong = CoverageMask::from_validity(3, |index| index == 0).expect("wrong mask");
        assert!(image.clone().with_coverage(wrong).is_none());

        let partial =
            CoverageMask::from_validity(4, |index| index == 0 || index == 3).expect("partial");
        let masked = image.with_coverage(partial.clone()).expect("valid mask");
        assert_eq!(masked.coverage(), Some(&partial));
        assert_eq!(masked.hu_at(0, 0), Some(0.0));
        assert_eq!(masked.hu_at(1, 0), None);
        assert_eq!(masked.hu_at(0, 1), None);
        assert_eq!(masked.hu_at(1, 1), Some(40.0));
        assert!(!masked.is_point_covered([1.0, 0.0]));
        assert!(masked.is_point_covered([0.0, 0.0]));
        assert!(masked.is_pixel_covered(0, 0));
        assert!(!masked.is_pixel_covered(2, 0));
        assert!(
            masked.bytes_used()
                >= masked.hu().len() * std::mem::size_of::<f64>()
                    + CoverageMask::bytes_for(4).expect("mask bytes")
        );

        let all_valid = CoverageMask::from_validity(4, |_| true).expect("all valid");
        let covered = Image::new(2, 2, [1.0, 1.0], vec![0.0; 4])
            .expect("image")
            .with_coverage(all_valid)
            .expect("mask");
        assert!(covered.coverage().is_none());
    }

    #[test]
    fn n11i0_masked_render_uses_background_at_boundary_for_any_wc() {
        let rows = 4;
        let columns = 5;
        let valid = [
            true, true, false, false, true, true, false, false, true, true, false, true, true,
            false, false, true, false, true, true, false,
        ];
        let mut hu = Vec::with_capacity(valid.len());
        for (index, &covered) in valid.iter().enumerate() {
            hu.push(if covered {
                if index % 2 == 0 {
                    0.0
                } else {
                    -1000.0
                }
            } else if index % 3 == 0 {
                f64::NAN
            } else if index % 3 == 1 {
                0.0
            } else {
                -1000.0
            });
        }
        let mask = CoverageMask::from_validity(valid.len(), |index| valid[index]).expect("mask");
        let image = Image::new(columns, rows, [1.0, 1.0], hu)
            .expect("image")
            .with_coverage(mask)
            .expect("mask");
        let background = [20, 20, 22];
        let windows = [
            LinearWindow::new(400.0, 40.0).expect("window 1"),
            LinearWindow::new(1200.0, -500.0).expect("window 2"),
        ];
        for window in windows {
            let rgb = image.render_rgb(window, background);
            let gray = image.render(window);
            for (index, &covered) in valid.iter().enumerate() {
                let rgb_pixel = [rgb[index * 3], rgb[index * 3 + 1], rgb[index * 3 + 2]];
                if covered {
                    let value = if index % 2 == 0 { 0.0 } else { -1000.0 };
                    let expected = window.gray(value);
                    assert_eq!(gray[index], expected);
                    assert_eq!(rgb_pixel, [expected, expected, expected]);
                } else {
                    assert_eq!(gray[index], 0);
                    assert_eq!(rgb_pixel, background);
                }
            }
            assert_ne!(&rgb[0..3], &background[..]);
            assert_ne!(&rgb[3..6], &background[..]);
        }
        let first = image.render_rgb(windows[0], background);
        let second = image.render_rgb(windows[1], background);
        assert_ne!(first, second);
        for (index, &covered) in valid.iter().enumerate() {
            if !covered {
                assert_eq!(&first[index * 3..index * 3 + 3], &background[..]);
                assert_eq!(&second[index * 3..index * 3 + 3], &background[..]);
            }
        }
    }
}
