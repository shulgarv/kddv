//! Patient-space interpolation and masked plane sampling.

use super::*;

const MASK_WORD_BITS: usize = u64::BITS as usize;
const CANCEL_CHECK_MASK: usize = 0x0FFF;

/// Errors of patient-plane sampling (N11h). They are separate from load
/// errors because sampling never creates a second full volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleError {
    Geometry,
    InvalidPlane,
    PlaneTooLarge,
    Overflow,
    AllocationFailed,
    Cancelled,
}

impl SampleError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Geometry => "Геометрия серии несовместима с выборкой HU.",
            Self::InvalidPlane => "Неверные параметры плоскости выборки.",
            Self::PlaneTooLarge => "Слишком большой размер плоскости выборки.",
            Self::Overflow => "Слишком большой размер выборки.",
            Self::AllocationFailed => "Не удалось выделить память для плоскости выборки.",
            Self::Cancelled => "Выборка отменена.",
        }
    }
}

/// Bit-packed coverage mask: one bit per row-major plane pixel, `1` means the
/// value is a valid HU sample at that pixel centre. `0` means the point is
/// outside the convex hull of source pixel centres, outside the source depth
/// range, or one positive-weight source frame does not cover it. The mask, not
/// any special HU value or NaN, is the contract for N11i0/N11i/N11j.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaneMask {
    bits: Vec<u64>,
    len: usize,
    valid_count: usize,
}

impl PlaneMask {
    pub(crate) fn empty(len: usize) -> Result<Self, SampleError> {
        if len == 0 {
            return Err(SampleError::InvalidPlane);
        }
        let words = len
            .checked_add(MASK_WORD_BITS - 1)
            .ok_or(SampleError::Overflow)?
            / MASK_WORD_BITS;
        let mut bits: Vec<u64> = Vec::new();
        bits.try_reserve_exact(words)
            .map_err(|_| SampleError::AllocationFailed)?;
        bits.resize(words, 0);
        Ok(Self {
            bits,
            len,
            valid_count: 0,
        })
    }

    pub(crate) fn mark_valid(&mut self, index: usize) {
        let Some(word) = self.bits.get_mut(index / MASK_WORD_BITS) else {
            return;
        };
        let bit = 1u64 << (index % MASK_WORD_BITS);
        if *word & bit == 0 {
            *word |= bit;
            self.valid_count += 1;
        }
    }

    fn or_words(&mut self, first_word: usize, words: &[u64]) {
        for (offset, &word) in words.iter().enumerate() {
            if let Some(slot) = self.bits.get_mut(first_word + offset) {
                *slot |= word;
            }
        }
    }

    pub(crate) fn mark_all_valid(&mut self) {
        self.bits.fill(u64::MAX);
        if let Some(last) = self.bits.last_mut() {
            *last >>= (MASK_WORD_BITS - self.len % MASK_WORD_BITS) % MASK_WORD_BITS;
        }
        self.valid_count = self.len;
    }

    /// Give disjoint sampling bands access to whole words, then restore the count.
    pub(crate) fn fill_words(&mut self, fill: impl FnOnce(&mut [u64])) {
        fill(&mut self.bits);
        self.recount_valid();
    }

    fn recount_valid(&mut self) {
        self.valid_count = self
            .bits
            .iter()
            .map(|word| word.count_ones() as usize)
            .sum();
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
            .get(index / MASK_WORD_BITS)
            .is_some_and(|word| word & (1u64 << (index % MASK_WORD_BITS)) != 0)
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

/// Physical plane request in patient LPS millimetres. `origin` is pixel `(0,0)`
/// centre, `column_dir` and `row_dir` are unit orthogonal directions of
/// increasing column/row, and both steps are positive millimetres between
/// adjacent pixel centres. Pixel `(c,r)` centre is
/// `origin + c*column_dir*column_step_mm + r*row_dir*row_step_mm`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaneSampleSpec {
    pub origin: [f64; 3],
    pub column_dir: [f64; 3],
    pub row_dir: [f64; 3],
    pub column_step_mm: f64,
    pub row_step_mm: f64,
    pub columns: usize,
    pub rows: usize,
}

impl PlaneSampleSpec {
    pub(crate) fn validate(&self) -> Result<(), SampleError> {
        if self.columns == 0 || self.rows == 0 {
            return Err(SampleError::InvalidPlane);
        }
        if !finite3(self.origin) || !finite3(self.column_dir) || !finite3(self.row_dir) {
            return Err(SampleError::InvalidPlane);
        }
        let column_length = dot(self.column_dir, self.column_dir).sqrt();
        let row_length = dot(self.row_dir, self.row_dir).sqrt();
        if !column_length.is_finite()
            || !row_length.is_finite()
            || (column_length - 1.0).abs() > ORIENTATION_TOLERANCE
            || (row_length - 1.0).abs() > ORIENTATION_TOLERANCE
            || dot(self.column_dir, self.row_dir).abs() > ORIENTATION_TOLERANCE
        {
            return Err(SampleError::InvalidPlane);
        }
        if !self.column_step_mm.is_finite()
            || !self.row_step_mm.is_finite()
            || !(self.column_step_mm > 0.0)
            || !(self.row_step_mm > 0.0)
        {
            return Err(SampleError::InvalidPlane);
        }
        Ok(())
    }
}

/// Controlled allocation size for a sampled plane's `f64` values and bit mask.
/// This is the value to include in the N11f/N11i0 budget before sampling.
pub fn plane_sample_bytes(columns: usize, rows: usize) -> Option<usize> {
    let pixels = columns.checked_mul(rows)?;
    let words = pixels
        .checked_add(MASK_WORD_BITS - 1)?
        .checked_div(MASK_WORD_BITS)?;
    pixels
        .checked_mul(std::mem::size_of::<f64>())?
        .checked_add(words.checked_mul(std::mem::size_of::<u64>())?)
}

/// One sampled physical plane. Only elements with `mask.is_valid(index) == true`
/// carry HU; invalid slots are not HU and must not be read (use `hu_at`).
#[derive(Clone, Debug, PartialEq)]
pub struct SampledPlane {
    pub spec: PlaneSampleSpec,
    pub values: Vec<f64>,
    pub mask: PlaneMask,
}

impl SampledPlane {
    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    fn index(&self, column: usize, row: usize) -> Option<usize> {
        if column >= self.spec.columns || row >= self.spec.rows {
            return None;
        }
        row.checked_mul(self.spec.columns)?.checked_add(column)
    }

    pub fn is_valid(&self, column: usize, row: usize) -> bool {
        self.index(column, row)
            .is_some_and(|index| self.mask.is_valid(index))
    }

    pub fn hu_at(&self, column: usize, row: usize) -> Option<f64> {
        let index = self.index(column, row)?;
        if !self.mask.is_valid(index) {
            return None;
        }
        self.values.get(index).copied()
    }

    pub fn bytes_used(&self) -> usize {
        self.values
            .capacity()
            .saturating_mul(std::mem::size_of::<f64>())
            .saturating_add(self.mask.bytes_used())
    }

    /// Convert a sampled plane into a display/measurement `Image`.
    /// Coverage travels with the image and uncovered slots are never read.
    /// An all-valid mask is dropped by `Image::with_coverage`; mismatched
    /// dimensions, spacing or mask values are rejected.
    pub fn into_image(self) -> Option<Image> {
        let Self { spec, values, mask } = self;
        let pixels = spec.columns.checked_mul(spec.rows)?;
        if mask.len != pixels {
            return None;
        }
        let image = Image::new(
            spec.columns,
            spec.rows,
            [spec.row_step_mm, spec.column_step_mm],
            values,
        )?;
        let coverage = CoverageMask::from_words(mask.len, mask.bits)?;
        image.with_coverage(coverage)
    }
}

/// Constant per-frame inverse transform from LPS millimetres to continuous
/// frame pixel coordinates, plus physical spacing and depth.
#[derive(Clone, Copy, Debug)]
struct FrameTransform {
    columns: usize,
    max_column: f64,
    max_row: f64,
    tol_column: f64,
    tol_row: f64,
    inv_column: [f64; 3],
    inv_row: [f64; 3],
    column_offset: f64,
    row_offset: f64,
}

impl FrameTransform {
    fn new(plane: &SlicePlane) -> Option<Self> {
        if plane.columns == 0 || plane.rows == 0 {
            return None;
        }
        if !finite3(plane.position)
            || !finite3(plane.column_dir)
            || !finite3(plane.row_dir)
            || !plane.depth_mm.is_finite()
        {
            return None;
        }
        let column_spacing_mm = plane.column_spacing_mm();
        let row_spacing_mm = plane.row_spacing_mm();
        if !column_spacing_mm.is_finite()
            || !row_spacing_mm.is_finite()
            || !(column_spacing_mm > 0.0)
            || !(row_spacing_mm > 0.0)
        {
            return None;
        }
        let inv_column = [
            plane.column_dir[0] / column_spacing_mm,
            plane.column_dir[1] / column_spacing_mm,
            plane.column_dir[2] / column_spacing_mm,
        ];
        let inv_row = [
            plane.row_dir[0] / row_spacing_mm,
            plane.row_dir[1] / row_spacing_mm,
            plane.row_dir[2] / row_spacing_mm,
        ];
        if !finite3(inv_column) || !finite3(inv_row) {
            return None;
        }
        let column_offset = dot(plane.position, inv_column);
        let row_offset = dot(plane.position, inv_row);
        if !column_offset.is_finite() || !row_offset.is_finite() {
            return None;
        }
        // Tolerances and node bounds only depend on the frame spacing and
        // size; precomputing the same expressions once per frame avoids two
        // divisions and size conversions inside every pixel's frame lookup.
        let tol_column = (SAMPLE_EXACT_TOLERANCE_MM / column_spacing_mm).min(1e-3);
        let tol_row = (SAMPLE_EXACT_TOLERANCE_MM / row_spacing_mm).min(1e-3);
        Some(Self {
            columns: plane.columns,
            max_column: (plane.columns - 1) as f64,
            max_row: (plane.rows - 1) as f64,
            tol_column,
            tol_row,
            inv_column,
            inv_row,
            column_offset,
            row_offset,
        })
    }

    fn patient_to_pixel(&self, patient: [f64; 3]) -> Option<[f64; 2]> {
        let column = dot(patient, self.inv_column) - self.column_offset;
        let row = dot(patient, self.inv_row) - self.row_offset;
        (column.is_finite() && row.is_finite()).then_some([column, row])
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DepthBracket {
    Exact(usize),
    Between {
        lower: usize,
        upper: usize,
        upper_weight: f64,
    },
}

#[derive(Clone, Copy, Debug)]
struct PlaneFrameTransform {
    base_column: f64,
    plane_column_step_column: f64,
    plane_row_step_column: f64,
    base_row: f64,
    plane_column_step_row: f64,
    plane_row_step_row: f64,
}

#[derive(Clone, Debug)]
struct PlaneTransform {
    depth_base: f64,
    depth_column_step: f64,
    depth_row_step: f64,
    frames: Vec<PlaneFrameTransform>,
}

trait PlaneMaskSink {
    fn mark(&mut self, index: usize);
}

struct DirectMask<'a>(&'a mut PlaneMask);

impl PlaneMaskSink for DirectMask<'_> {
    #[inline]
    fn mark(&mut self, index: usize) {
        self.0.mark_valid(index);
    }
}

struct LocalMask {
    first_word: usize,
    words: Vec<u64>,
}

impl LocalMask {
    fn new(first_word: usize, word_count: usize) -> Result<Self, SampleError> {
        let mut words = Vec::new();
        words
            .try_reserve_exact(word_count)
            .map_err(|_| SampleError::AllocationFailed)?;
        words.resize(word_count, 0);
        Ok(Self { first_word, words })
    }
}

impl PlaneMaskSink for LocalMask {
    #[inline]
    fn mark(&mut self, index: usize) {
        let word = index / MASK_WORD_BITS - self.first_word;
        let bit = 1u64 << (index % MASK_WORD_BITS);
        if let Some(slot) = self.words.get_mut(word) {
            *slot |= bit;
        }
    }
}

trait SampleValue: Copy {
    fn to_f64(self) -> f64;
}

impl SampleValue for i16 {
    #[inline]
    fn to_f64(self) -> f64 {
        f64::from(self)
    }
}

impl SampleValue for f32 {
    #[inline]
    fn to_f64(self) -> f64 {
        f64::from(self)
    }
}

impl SampleValue for f64 {
    #[inline]
    fn to_f64(self) -> f64 {
        self
    }
}

#[inline]
fn sample_values<T: SampleValue>(
    values: &[T],
    columns: usize,
    top: usize,
    column_fraction: Option<f64>,
    row_fraction: Option<f64>,
) -> Option<f64> {
    let top_left = values[top].to_f64();
    match (column_fraction, row_fraction) {
        (None, None) => Some(top_left),
        (Some(wx), None) => {
            let top_right = values[top + 1].to_f64();
            Some(top_left + (top_right - top_left) * wx)
        }
        (None, Some(wy)) => {
            let bottom_left = values[top + columns].to_f64();
            Some(top_left + (bottom_left - top_left) * wy)
        }
        (Some(wx), Some(wy)) => {
            let top_right = values[top + 1].to_f64();
            let bottom_left = values[top + columns].to_f64();
            let bottom_right = values[top + columns + 1].to_f64();
            let top_value = top_left + (top_right - top_left) * wx;
            let bottom_value = bottom_left + (bottom_right - bottom_left) * wx;
            Some(top_value + (bottom_value - top_value) * wy)
        }
    }
}

fn snap_axis(value: f64, max_index: f64, tolerance: f64) -> (usize, Option<f64>) {
    let nearest = value.round();
    if (value - nearest).abs() <= tolerance {
        (nearest.clamp(0.0, max_index) as usize, None)
    } else {
        let base = value.floor();
        (base as usize, Some(value - base))
    }
}

/// Precomputed patient-LPS sampler over the validated N11g stack and compact
/// N11e store. Construction precomputes each frame's inverse plane transform;
/// plane sampling additionally precomputes its constant affine mapping, reuses
/// the monotone depth bracket along a row and reads typed frame slices without
/// per-neighbour linear-index division or a linear frame scan per pixel. The
/// sampler borrows the store and does not create a second full volume.
///
/// Depth is measured in millimetres along `SliceStack::normal` from the stack
/// origin. Adjacent frame weights come from physical depth distances, so an
/// irregular step never gets equal weights. Within a frame the point is
/// projected into that frame's own IPP/IOP/PixelSpacing and bilinearly
/// interpolated; exact source nodes return stored bits without arithmetic.
/// Edges never access zero-weight neighbours. Outside coverage, or when any
/// positive-weight frame lacks coverage, the result is `None`/mask `0`; no
/// zero HU is mixed in and gaps are not filled (N11g rejects gaps above
/// `MAX_SLICE_GAP_MM`).
pub struct StackSampler<'a> {
    stack: &'a SliceStack,
    store: &'a HuStore,
    frames: Vec<FrameTransform>,
    depths: Vec<f64>,
    normal: [f64; 3],
    normal_origin: f64,
}

impl<'a> StackSampler<'a> {
    pub fn new(stack: &'a SliceStack, store: &'a HuStore) -> Result<Self, SampleError> {
        let [columns, rows, slices] = store.dimensions();
        if columns == 0 || rows == 0 || slices == 0 {
            return Err(SampleError::Geometry);
        }
        if stack.frames.is_empty() || stack.frames.len() != slices || store.frame_count() != slices
        {
            return Err(SampleError::Geometry);
        }
        let expected_voxels = columns
            .checked_mul(rows)
            .and_then(|pixels| pixels.checked_mul(slices))
            .ok_or(SampleError::Overflow)?;
        if store.voxel_count() != Some(expected_voxels) {
            return Err(SampleError::Geometry);
        }
        if !finite3(stack.origin) || !finite3(stack.normal) {
            return Err(SampleError::Geometry);
        }
        let normal_origin = dot(stack.origin, stack.normal);
        if !normal_origin.is_finite() {
            return Err(SampleError::Geometry);
        }
        let mut frames = Vec::new();
        frames
            .try_reserve_exact(slices)
            .map_err(|_| SampleError::AllocationFailed)?;
        let mut depths = Vec::new();
        depths
            .try_reserve_exact(slices)
            .map_err(|_| SampleError::AllocationFailed)?;
        let mut previous_depth: Option<f64> = None;
        for plane in &stack.frames {
            if plane.columns != columns || plane.rows != rows {
                return Err(SampleError::Geometry);
            }
            let transform = FrameTransform::new(plane).ok_or(SampleError::Geometry)?;
            let depth = plane.depth_mm;
            if let Some(previous) = previous_depth {
                let gap: f64 = depth - previous;
                if !gap.is_finite() || gap <= POSITION_TOLERANCE_MM || gap > MAX_SLICE_GAP_MM {
                    return Err(SampleError::Geometry);
                }
            }
            previous_depth = Some(depth);
            frames.push(transform);
            depths.push(depth);
        }
        Ok(Self {
            stack,
            store,
            frames,
            depths,
            normal: stack.normal,
            normal_origin,
        })
    }

    pub fn frame_count(&self) -> usize {
        self.stack.frames.len()
    }

    fn bracket_from_upper(&self, upper: usize, depth: f64) -> Option<DepthBracket> {
        let depths = &self.depths;
        let lower = upper.checked_sub(1)?;
        let lower_depth = depths[lower];
        let upper_depth = depths[upper];
        if depth - lower_depth <= SAMPLE_EXACT_TOLERANCE_MM {
            return Some(DepthBracket::Exact(lower));
        }
        if upper_depth - depth <= SAMPLE_EXACT_TOLERANCE_MM {
            return Some(DepthBracket::Exact(upper));
        }
        let span = upper_depth - lower_depth;
        if !span.is_finite() || !(span > 0.0) {
            return None;
        }
        let upper_weight = (depth - lower_depth) / span;
        if !upper_weight.is_finite() || upper_weight <= 0.0 || upper_weight >= 1.0 {
            return None;
        }
        Some(DepthBracket::Between {
            lower,
            upper,
            upper_weight,
        })
    }

    fn bracket_depth(&self, depth: f64) -> Option<DepthBracket> {
        if !depth.is_finite() {
            return None;
        }
        let depths = &self.depths;
        let first = *depths.first()?;
        let last = *depths.last()?;
        if depth < first - SAMPLE_EXACT_TOLERANCE_MM || depth > last + SAMPLE_EXACT_TOLERANCE_MM {
            return None;
        }
        if depths.len() == 1 || depth <= first + SAMPLE_EXACT_TOLERANCE_MM {
            return Some(DepthBracket::Exact(0));
        }
        if depth >= last - SAMPLE_EXACT_TOLERANCE_MM {
            return Some(DepthBracket::Exact(depths.len() - 1));
        }
        let upper = depths.partition_point(|&frame_depth| frame_depth < depth);
        if upper >= depths.len() {
            return None;
        }
        self.bracket_from_upper(upper, depth)
    }

    /// Same bracket as `bracket_depth`, but reuses the previous column's
    /// partition point while depth moves monotonically along a row. Early
    /// range exits and exact-node tests are unchanged; the search never keeps
    /// accumulated coordinates, only the frame index bracket.
    fn bracket_depth_with_cursor(
        &self,
        depth: f64,
        cursor: &mut usize,
        forward: bool,
    ) -> Option<DepthBracket> {
        if !depth.is_finite() {
            return None;
        }
        let depths = &self.depths;
        let first = *depths.first()?;
        let last = *depths.last()?;
        if depth < first - SAMPLE_EXACT_TOLERANCE_MM || depth > last + SAMPLE_EXACT_TOLERANCE_MM {
            return None;
        }
        if depths.len() == 1 || depth <= first + SAMPLE_EXACT_TOLERANCE_MM {
            return Some(DepthBracket::Exact(0));
        }
        if depth >= last - SAMPLE_EXACT_TOLERANCE_MM {
            return Some(DepthBracket::Exact(depths.len() - 1));
        }
        let mut upper = (*cursor).clamp(1, depths.len() - 1);
        if forward {
            while upper < depths.len() && depths[upper] < depth {
                upper += 1;
            }
        } else {
            while upper > 0 && depths[upper - 1] >= depth {
                upper -= 1;
            }
        }
        if upper >= depths.len() {
            return None;
        }
        *cursor = upper;
        self.bracket_from_upper(upper, depth)
    }

    /// Project onto a known source frame without another depth search.
    pub(crate) fn sample_on_frame(&self, index: usize, patient: [f64; 3]) -> Option<f64> {
        self.sample_frame(index, self.frames.get(index)?.patient_to_pixel(patient)?)
    }

    fn sample_frame(&self, frame_index: usize, coordinates: [f64; 2]) -> Option<f64> {
        let frame = self.frames.get(frame_index)?;
        let [column, row] = coordinates;
        if !column.is_finite() || !row.is_finite() {
            return None;
        }
        if column < -frame.tol_column
            || column > frame.max_column + frame.tol_column
            || row < -frame.tol_row
            || row > frame.max_row + frame.tol_row
        {
            return None;
        }
        let column = column.clamp(0.0, frame.max_column);
        let row = row.clamp(0.0, frame.max_row);
        let (column_index, column_fraction) = snap_axis(column, frame.max_column, frame.tol_column);
        let (row_index, row_fraction) = snap_axis(row, frame.max_row, frame.tol_row);
        let top = row_index
            .checked_mul(frame.columns)?
            .checked_add(column_index)?;
        let values = self.store.frame_values(frame_index)?;
        match values {
            crate::hu_store::FrameValues::I16(slice) => {
                sample_values(slice, frame.columns, top, column_fraction, row_fraction)
            }
            crate::hu_store::FrameValues::F32(slice) => {
                sample_values(slice, frame.columns, top, column_fraction, row_fraction)
            }
            crate::hu_store::FrameValues::F64(slice) => {
                sample_values(slice, frame.columns, top, column_fraction, row_fraction)
            }
        }
    }

    #[inline]
    fn plane_coordinates(map: &PlaneFrameTransform, column_f: f64, row_f: f64) -> Option<[f64; 2]> {
        let column_coord = map.base_column
            + map.plane_column_step_column * column_f
            + map.plane_row_step_column * row_f;
        let row_coord =
            map.base_row + map.plane_column_step_row * column_f + map.plane_row_step_row * row_f;
        (column_coord.is_finite() && row_coord.is_finite()).then_some([column_coord, row_coord])
    }

    #[inline]
    fn sample_plane_point(
        &self,
        transform: &PlaneTransform,
        bracket: DepthBracket,
        column_f: f64,
        row_f: f64,
    ) -> Option<f64> {
        match bracket {
            DepthBracket::Exact(index) => {
                let map = transform.frames.get(index)?;
                let point = Self::plane_coordinates(map, column_f, row_f)?;
                self.sample_frame(index, point)
            }
            DepthBracket::Between {
                lower,
                upper,
                upper_weight,
            } => {
                let lower_map = transform.frames.get(lower)?;
                let lower_point = Self::plane_coordinates(lower_map, column_f, row_f)?;
                let lower_value = self.sample_frame(lower, lower_point)?;
                let upper_map = transform.frames.get(upper)?;
                let upper_point = Self::plane_coordinates(upper_map, column_f, row_f)?;
                let upper_value = self.sample_frame(upper, upper_point)?;
                Some(lower_value + (upper_value - lower_value) * upper_weight)
            }
        }
    }

    fn sample_bracket<F>(&self, bracket: DepthBracket, mut coordinates: F) -> Option<f64>
    where
        F: FnMut(usize) -> Option<[f64; 2]>,
    {
        match bracket {
            DepthBracket::Exact(index) => {
                let point = coordinates(index)?;
                self.sample_frame(index, point)
            }
            DepthBracket::Between {
                lower,
                upper,
                upper_weight,
            } => {
                let lower_point = coordinates(lower)?;
                let lower_value = self.sample_frame(lower, lower_point)?;
                let upper_point = coordinates(upper)?;
                let upper_value = self.sample_frame(upper, upper_point)?;
                Some(lower_value + (upper_value - lower_value) * upper_weight)
            }
        }
    }

    /// Sample one patient LPS point in millimetres. `None` means outside source
    /// coverage; it is never replaced with zero HU. Stored non-finite values
    /// are returned as data at covered points and are not used as a mask.
    pub fn sample_patient(&self, patient: [f64; 3]) -> Option<f64> {
        self.sample_point::<false>(patient)
    }

    /// Only for a ray already clipped to the active frames. Reprojecting its
    /// endpoint can put it a few ulps past the inclusive pixel tolerance.
    pub(crate) fn sample_clipped_endpoint(&self, patient: [f64; 3]) -> Option<f64> {
        self.sample_point::<true>(patient)
    }

    fn sample_point<const CLIPPED: bool>(&self, patient: [f64; 3]) -> Option<f64> {
        if !finite3(patient) {
            return None;
        }
        let depth = dot(patient, self.normal) - self.normal_origin;
        if !depth.is_finite() {
            return None;
        }
        let bracket = self.bracket_depth(depth)?;
        self.sample_bracket(bracket, |frame_index| {
            let frame = self.frames.get(frame_index)?;
            let mut xy = frame.patient_to_pixel(patient)?;
            if CLIPPED {
                let restore = |v: f64, max: f64, tol: f64| {
                    let bound = v.clamp(-tol, max + tol);
                    if (v - bound).abs() <= 16.0 * f64::EPSILON * max.max(1.0) {
                        bound
                    } else {
                        v
                    }
                };
                xy[0] = restore(xy[0], frame.max_column, frame.tol_column);
                xy[1] = restore(xy[1], frame.max_row, frame.tol_row);
            }
            Some(xy)
        })
    }

    fn build_plane_transform(&self, spec: &PlaneSampleSpec) -> Result<PlaneTransform, SampleError> {
        let column_step = [
            spec.column_dir[0] * spec.column_step_mm,
            spec.column_dir[1] * spec.column_step_mm,
            spec.column_dir[2] * spec.column_step_mm,
        ];
        let row_step = [
            spec.row_dir[0] * spec.row_step_mm,
            spec.row_dir[1] * spec.row_step_mm,
            spec.row_dir[2] * spec.row_step_mm,
        ];
        let depth_base = dot(spec.origin, self.normal) - self.normal_origin;
        let depth_column_step = dot(column_step, self.normal);
        let depth_row_step = dot(row_step, self.normal);
        if ![depth_base, depth_column_step, depth_row_step]
            .iter()
            .all(|value| value.is_finite())
        {
            return Err(SampleError::InvalidPlane);
        }
        let mut frames = Vec::new();
        frames
            .try_reserve_exact(self.frames.len())
            .map_err(|_| SampleError::AllocationFailed)?;
        for frame in &self.frames {
            let map = PlaneFrameTransform {
                base_column: dot(spec.origin, frame.inv_column) - frame.column_offset,
                plane_column_step_column: dot(column_step, frame.inv_column),
                plane_row_step_column: dot(row_step, frame.inv_column),
                base_row: dot(spec.origin, frame.inv_row) - frame.row_offset,
                plane_column_step_row: dot(column_step, frame.inv_row),
                plane_row_step_row: dot(row_step, frame.inv_row),
            };
            if ![
                map.base_column,
                map.plane_column_step_column,
                map.plane_row_step_column,
                map.base_row,
                map.plane_column_step_row,
                map.plane_row_step_row,
            ]
            .iter()
            .all(|value| value.is_finite())
            {
                return Err(SampleError::InvalidPlane);
            }
            frames.push(map);
        }
        Ok(PlaneTransform {
            depth_base,
            depth_column_step,
            depth_row_step,
            frames,
        })
    }

    /// Sample a physical plane through the source stack. Values are raw HU in
    /// patient units; no W/C is involved. Pixels without coverage keep mask
    /// bit `0` and `hu_at` returns `None`; no extrapolation, edge stretching or
    /// zero-HU substitution is performed. Size shares `MPR_MAX_PLANE_PIXELS`
    /// with N11f and cancellation is polled before allocation, per row and
    /// every 4096 pixels. Large planes split independent rows across available
    /// threads; results are bit-identical to the sequential path.
    pub fn sample_plane(
        &self,
        spec: &PlaneSampleSpec,
        cancel: &CancelFlag,
    ) -> Result<SampledPlane, SampleError> {
        let threads = std::thread::available_parallelism()
            .map(|parallelism| parallelism.get())
            .unwrap_or(1);
        self.sample_plane_with_threads(spec, cancel, threads)
    }

    pub(super) fn sample_plane_with_threads(
        &self,
        spec: &PlaneSampleSpec,
        cancel: &CancelFlag,
        max_threads: usize,
    ) -> Result<SampledPlane, SampleError> {
        if cancel.is_cancelled() {
            return Err(SampleError::Cancelled);
        }
        spec.validate()?;
        let pixels = spec
            .columns
            .checked_mul(spec.rows)
            .ok_or(SampleError::Overflow)?;
        if pixels > MPR_MAX_PLANE_PIXELS {
            return Err(SampleError::PlaneTooLarge);
        }
        let transform = self.build_plane_transform(spec)?;
        let mut mask = PlaneMask::empty(pixels)?;
        let mut values: Vec<f64> = Vec::new();
        values
            .try_reserve_exact(pixels)
            .map_err(|_| SampleError::AllocationFailed)?;
        // Invalid slots are not HU; the mask is authoritative. NaN only poisons
        // accidental direct reads and is never a coverage marker.
        values.resize(pixels, f64::NAN);
        let threads = max_threads.max(1).min(spec.rows);
        if threads <= 1 || pixels < PARALLEL_MIN_PIXELS {
            let mut sink = DirectMask(&mut mask);
            self.sample_rows(
                &transform,
                spec,
                0,
                spec.rows,
                &mut values,
                cancel,
                &mut sink,
            )?;
            return Ok(SampledPlane {
                spec: *spec,
                values,
                mask,
            });
        }
        let rows_per_band = (spec.rows + threads - 1) / threads;
        let band_pixels = rows_per_band
            .checked_mul(spec.columns)
            .ok_or(SampleError::Overflow)?;
        let transform_ref = &transform;
        let results = std::thread::scope(|scope| {
            let handles: Vec<_> = values
                .chunks_mut(band_pixels)
                .enumerate()
                .map(|(band, chunk)| {
                    let start_row = band * rows_per_band;
                    let band_rows = chunk.len() / spec.columns;
                    let first_pixel = start_row * spec.columns;
                    let end_pixel = (start_row + band_rows) * spec.columns;
                    let first_word = first_pixel / MASK_WORD_BITS;
                    let word_count = (end_pixel + MASK_WORD_BITS - 1) / MASK_WORD_BITS - first_word;
                    scope.spawn(move || -> Result<LocalMask, SampleError> {
                        let mut sink = LocalMask::new(first_word, word_count)?;
                        self.sample_rows(
                            transform_ref,
                            spec,
                            start_row,
                            band_rows,
                            chunk,
                            cancel,
                            &mut sink,
                        )?;
                        Ok(sink)
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| match handle.join() {
                    Ok(result) => result,
                    Err(payload) => std::panic::resume_unwind(payload),
                })
                .collect::<Vec<Result<LocalMask, SampleError>>>()
        });
        let mut sinks = Vec::with_capacity(results.len());
        for result in results {
            sinks.push(result?);
        }
        for sink in sinks {
            mask.or_words(sink.first_word, &sink.words);
        }
        mask.recount_valid();
        Ok(SampledPlane {
            spec: *spec,
            values,
            mask,
        })
    }

    fn sample_rows<S: PlaneMaskSink>(
        &self,
        transform: &PlaneTransform,
        spec: &PlaneSampleSpec,
        start_row: usize,
        band_rows: usize,
        values: &mut [f64],
        cancel: &CancelFlag,
        sink: &mut S,
    ) -> Result<(), SampleError> {
        debug_assert_eq!(values.len(), band_rows * spec.columns);
        let forward = transform.depth_column_step >= 0.0;
        let initial_cursor = if forward {
            1usize.min(self.depths.len().saturating_sub(1))
        } else {
            self.depths.len().saturating_sub(1)
        };
        for local_row in 0..band_rows {
            let row = start_row + local_row;
            if cancel.is_cancelled() {
                return Err(SampleError::Cancelled);
            }
            let row_f = row as f64;
            let depth_row = transform.depth_base + transform.depth_row_step * row_f;
            let local_base = local_row
                .checked_mul(spec.columns)
                .ok_or(SampleError::Overflow)?;
            let global_base = row.checked_mul(spec.columns).ok_or(SampleError::Overflow)?;
            let mut cursor = initial_cursor;
            for column in 0..spec.columns {
                if (column & CANCEL_CHECK_MASK) == 0 && cancel.is_cancelled() {
                    return Err(SampleError::Cancelled);
                }
                let column_f = column as f64;
                let depth = depth_row + transform.depth_column_step * column_f;
                let Some(bracket) = self.bracket_depth_with_cursor(depth, &mut cursor, forward)
                else {
                    continue;
                };
                let sampled = self.sample_plane_point(transform, bracket, column_f, row_f);
                if let Some(value) = sampled {
                    values[local_base + column] = value;
                    sink.mark(global_base + column);
                }
            }
        }
        Ok(())
    }
}
