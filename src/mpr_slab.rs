//! Thick-slab projections (N17h): average HU and MIP along a symmetric
//! physical ray through a validated parallel source stack. The CPU reference and
//! optional GPU worker both return HU before windowing. The regular plane
//! path in `mpr.rs` is untouched.
//!
//! Contract, discretization and tolerances: `docs/mpr-slab.md`.

pub mod gpu;
mod transverse;

use crate::cancel::CancelFlag;
use crate::hu_store::HuStore;
use crate::mpr::{
    plane_sample_bytes, MprVolume, PlaneMask, PlaneSampleSpec, SampleError, SampledPlane,
    StackSampler, MPR_MAX_PLANE_PIXELS, SAMPLE_EXACT_TOLERANCE_MM,
};
use crate::slice_geometry::{
    SlicePlane, SliceStack, MAX_SLICE_GAP_MM, ORIENTATION_TOLERANCE, POSITION_TOLERANCE_MM,
};

/// Maximum supported slab thickness in millimetres, inclusive.
pub const MAX_SLAB_THICKNESS_MM: f64 = 100.0;

/// Projection used to collapse the covered part of a thick slab ray.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SlabProjection {
    /// Length-weighted mean HU over covered ray sections.
    Average,
    /// Maximum valid (finite) HU over covered ray sections, before W/C.
    Mip,
}

/// Requested slab calculation for one physical plane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlabSpec {
    pub projection: SlabProjection,
    pub thickness_mm: f64,
}

/// Errors of thick-slab calculation. Validation and budget checks never
/// allocate the output plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlabError {
    /// Geometry is not a supported validated parallel frame stack.
    UnsupportedGeometry,
    InvalidPlane,
    InvalidThickness,
    ThicknessTooLarge,
    PlaneTooLarge,
    Overflow,
    BudgetExceeded {
        required_bytes: usize,
        budget_bytes: usize,
    },
    AllocationFailed,
    Cancelled,
}

impl SlabError {
    pub fn message(self) -> &'static str {
        match self {
            Self::UnsupportedGeometry => "Геометрия серии не поддерживается для толстого слоя.",
            Self::InvalidPlane => "Неверные параметры плоскости толстого слоя.",
            Self::InvalidThickness => "Толщина слоя должна быть положительной и конечной.",
            Self::ThicknessTooLarge => "Толщина слоя не может превышать 100 мм.",
            Self::PlaneTooLarge => "Слишком большой размер плоскости толстого слоя.",
            Self::Overflow => "Слишком большой размер расчёта толстого слоя.",
            Self::BudgetExceeded { .. } => "Недостаточно бюджета памяти для толстого слоя.",
            Self::AllocationFailed => "Не удалось выделить память для толстого слоя.",
            Self::Cancelled => "Расчёт толстого слоя отменён.",
        }
    }
}

/// Controlled output bytes of one slab plane: `f64` HU slots plus the N11h
/// coverage mask. The slab algorithm has no full-plane temporary buffers.
pub fn slab_plane_bytes(columns: usize, rows: usize) -> Option<usize> {
    plane_sample_bytes(columns, rows)
}

fn map_sample_error(error: SampleError) -> SlabError {
    match error {
        SampleError::Geometry => SlabError::UnsupportedGeometry,
        SampleError::InvalidPlane => SlabError::InvalidPlane,
        SampleError::PlaneTooLarge => SlabError::PlaneTooLarge,
        SampleError::Overflow => SlabError::Overflow,
        SampleError::AllocationFailed => SlabError::AllocationFailed,
        SampleError::Cancelled => SlabError::Cancelled,
    }
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn finite3(a: [f64; 3]) -> bool {
    a.iter().all(|value| value.is_finite())
}

fn normalized(vector: [f64; 3]) -> Option<[f64; 3]> {
    if !finite3(vector) {
        return None;
    }
    let length = dot(vector, vector).sqrt();
    if !length.is_finite() || !(length > 0.0) {
        return None;
    }
    Some([vector[0] / length, vector[1] / length, vector[2] / length])
}

/// Explicit structural validation of a target stack. MprVolume normally hands
/// over a validated model; the lower-level entry point also rejects manually
/// built unsupported geometry instead of guessing.
fn validate_stack_for_slab(stack: &SliceStack, store: &HuStore) -> Result<(), SlabError> {
    let [columns, rows, slices] = store.dimensions();
    if columns == 0 || rows == 0 || slices == 0 || slices < 2 {
        return Err(SlabError::UnsupportedGeometry);
    }
    if stack.frames.len() != slices || stack.frames.len() != store.frame_count() {
        return Err(SlabError::UnsupportedGeometry);
    }
    let expected_voxels = columns
        .checked_mul(rows)
        .and_then(|pixels| pixels.checked_mul(slices))
        .ok_or(SlabError::Overflow)?;
    if store.voxel_count() != Some(expected_voxels) {
        return Err(SlabError::UnsupportedGeometry);
    }
    if !finite3(stack.origin) || !finite3(stack.normal) {
        return Err(SlabError::UnsupportedGeometry);
    }
    let normal_length = dot(stack.normal, stack.normal).sqrt();
    if !normal_length.is_finite() || (normal_length - 1.0).abs() > ORIENTATION_TOLERANCE {
        return Err(SlabError::UnsupportedGeometry);
    }
    let mut previous_depth: Option<f64> = None;
    for frame in &stack.frames {
        if frame.columns != columns || frame.rows != rows {
            return Err(SlabError::UnsupportedGeometry);
        }
        if !finite3(frame.position)
            || !finite3(frame.column_dir)
            || !finite3(frame.row_dir)
            || !frame.depth_mm.is_finite()
        {
            return Err(SlabError::UnsupportedGeometry);
        }
        let column_length = dot(frame.column_dir, frame.column_dir).sqrt();
        let row_length = dot(frame.row_dir, frame.row_dir).sqrt();
        if !column_length.is_finite()
            || !row_length.is_finite()
            || (column_length - 1.0).abs() > ORIENTATION_TOLERANCE
            || (row_length - 1.0).abs() > ORIENTATION_TOLERANCE
            || dot(frame.column_dir, frame.row_dir).abs() > ORIENTATION_TOLERANCE
        {
            return Err(SlabError::UnsupportedGeometry);
        }
        let column_spacing = frame.column_spacing_mm();
        let row_spacing = frame.row_spacing_mm();
        if !column_spacing.is_finite()
            || !row_spacing.is_finite()
            || !(column_spacing > 0.0)
            || !(row_spacing > 0.0)
        {
            return Err(SlabError::UnsupportedGeometry);
        }
        let expected_depth = dot(sub(frame.position, stack.origin), stack.normal);
        if !expected_depth.is_finite()
            || (expected_depth - frame.depth_mm).abs() > POSITION_TOLERANCE_MM
        {
            return Err(SlabError::UnsupportedGeometry);
        }
        if let Some(previous) = previous_depth {
            let gap = frame.depth_mm - previous;
            if !gap.is_finite() || gap <= POSITION_TOLERANCE_MM || gap > MAX_SLICE_GAP_MM {
                return Err(SlabError::UnsupportedGeometry);
            }
        }
        previous_depth = Some(frame.depth_mm);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug)]
enum DepthBracket {
    Exact(usize),
    Between { lower: usize, upper: usize },
}

/// Same bracketing rule and N11h exact-node tolerance as `StackSampler`.
fn bracket_at_depth(stack: &SliceStack, depth: f64) -> Option<DepthBracket> {
    if !depth.is_finite() || stack.frames.len() < 2 {
        return None;
    }
    let first = stack.frames.first()?.depth_mm;
    let last = stack.frames.last()?.depth_mm;
    if depth < first - SAMPLE_EXACT_TOLERANCE_MM || depth > last + SAMPLE_EXACT_TOLERANCE_MM {
        return None;
    }
    if depth <= first + SAMPLE_EXACT_TOLERANCE_MM {
        return Some(DepthBracket::Exact(0));
    }
    if depth >= last - SAMPLE_EXACT_TOLERANCE_MM {
        return Some(DepthBracket::Exact(stack.frames.len() - 1));
    }
    let upper = stack.frames.partition_point(|frame| frame.depth_mm < depth);
    if upper >= stack.frames.len() || upper == 0 {
        return None;
    }
    let lower = upper - 1;
    let lower_depth = stack.frames[lower].depth_mm;
    let upper_depth = stack.frames[upper].depth_mm;
    if !(upper_depth > lower_depth) {
        return None;
    }
    if depth - lower_depth <= SAMPLE_EXACT_TOLERANCE_MM {
        return Some(DepthBracket::Exact(lower));
    }
    if upper_depth - depth <= SAMPLE_EXACT_TOLERANCE_MM {
        return Some(DepthBracket::Exact(upper));
    }
    Some(DepthBracket::Between { lower, upper })
}

/// Linear projection of a patient ray `P(s) = p0 + s * normal` into one
/// frame's continuous pixel coordinates, with the same bounds/tolerances as
/// `StackSampler::sample_frame`.
#[derive(Clone, Copy, Debug)]
struct RayFrame {
    base_column: f64,
    slope_column: f64,
    base_row: f64,
    slope_row: f64,
    max_column: f64,
    max_row: f64,
    tol_column: f64,
    tol_row: f64,
}

impl RayFrame {
    fn new(frame: &SlicePlane, p0: [f64; 3], normal: [f64; 3]) -> Option<Self> {
        if frame.columns == 0 || frame.rows == 0 {
            return None;
        }
        let column_spacing = frame.column_spacing_mm();
        let row_spacing = frame.row_spacing_mm();
        if !column_spacing.is_finite()
            || !row_spacing.is_finite()
            || !(column_spacing > 0.0)
            || !(row_spacing > 0.0)
        {
            return None;
        }
        let inv_column = [
            frame.column_dir[0] / column_spacing,
            frame.column_dir[1] / column_spacing,
            frame.column_dir[2] / column_spacing,
        ];
        let inv_row = [
            frame.row_dir[0] / row_spacing,
            frame.row_dir[1] / row_spacing,
            frame.row_dir[2] / row_spacing,
        ];
        let column_offset = dot(frame.position, inv_column);
        let row_offset = dot(frame.position, inv_row);
        let base_column = dot(p0, inv_column) - column_offset;
        let slope_column = dot(normal, inv_column);
        let base_row = dot(p0, inv_row) - row_offset;
        let slope_row = dot(normal, inv_row);
        if ![
            base_column,
            slope_column,
            base_row,
            slope_row,
            column_offset,
            row_offset,
        ]
        .iter()
        .all(|value| value.is_finite())
        {
            return None;
        }
        Some(Self {
            base_column,
            slope_column,
            base_row,
            slope_row,
            max_column: (frame.columns - 1) as f64,
            max_row: (frame.rows - 1) as f64,
            tol_column: (SAMPLE_EXACT_TOLERANCE_MM / column_spacing).min(1e-3),
            tol_row: (SAMPLE_EXACT_TOLERANCE_MM / row_spacing).min(1e-3),
        })
    }

    fn covers_base(&self) -> bool {
        self.base_column >= -self.tol_column
            && self.base_column <= self.max_column + self.tol_column
            && self.base_row >= -self.tol_row
            && self.base_row <= self.max_row + self.tol_row
    }

    fn clip(&self, mut low: f64, mut high: f64) -> Option<(f64, f64)> {
        clip_linear(
            &mut low,
            &mut high,
            self.base_column,
            self.slope_column,
            -self.tol_column,
            self.max_column + self.tol_column,
        )?;
        clip_linear(
            &mut low,
            &mut high,
            self.base_row,
            self.slope_row,
            -self.tol_row,
            self.max_row + self.tol_row,
        )?;
        (high > low).then_some((low, high))
    }
}

/// Intersect `[low, high]` with `min_value <= base + slope * s <= max_value`.
fn clip_linear(
    low: &mut f64,
    high: &mut f64,
    base: f64,
    slope: f64,
    min_value: f64,
    max_value: f64,
) -> Option<()> {
    if !base.is_finite() || !slope.is_finite() || !min_value.is_finite() || !max_value.is_finite() {
        return None;
    }
    if slope == 0.0 {
        return (base >= min_value && base <= max_value).then_some(());
    }
    let first = (min_value - base) / slope;
    let second = (max_value - base) / slope;
    if first.is_nan() || second.is_nan() {
        return None;
    }
    let (lower, upper) = if first <= second {
        (first, second)
    } else {
        (second, first)
    };
    *low = low.max(lower);
    *high = high.min(upper);
    (high > low).then_some(())
}

#[derive(Clone, Copy, Debug)]
struct ActiveFrames {
    frames: [RayFrame; 2],
    len: usize,
}

impl ActiveFrames {
    fn for_bracket(
        stack: &SliceStack,
        bracket: DepthBracket,
        p0: [f64; 3],
        normal: [f64; 3],
    ) -> Option<Self> {
        match bracket {
            DepthBracket::Exact(index) => {
                let frame = RayFrame::new(stack.frames.get(index)?, p0, normal)?;
                Some(Self {
                    frames: [frame, frame],
                    len: 1,
                })
            }
            DepthBracket::Between { lower, upper } => {
                let lower_frame = RayFrame::new(stack.frames.get(lower)?, p0, normal)?;
                let upper_frame = RayFrame::new(stack.frames.get(upper)?, p0, normal)?;
                Some(Self {
                    frames: [lower_frame, upper_frame],
                    len: 2,
                })
            }
        }
    }

    fn slice(&self) -> &[RayFrame] {
        &self.frames[..self.len]
    }
}

fn bracket_center_covered(
    stack: &SliceStack,
    bracket: DepthBracket,
    p0: [f64; 3],
    normal: [f64; 3],
) -> bool {
    let Some(frames) = ActiveFrames::for_bracket(stack, bracket, p0, normal) else {
        return false;
    };
    frames.slice().iter().all(RayFrame::covers_base)
}

/// Cell-boundary crossing iterator for one frame pixel axis along the ray.
/// Only integers `1..=max_index-1` change the bilinear cell; coverage
/// clipping handles the outer `0` and `max_index` edges.
#[derive(Clone, Copy, Debug)]
struct AxisCursor {
    base: f64,
    slope: f64,
    first_index: i64,
    last_index: i64,
    current: Option<i64>,
}

impl AxisCursor {
    fn new(base: f64, slope: f64, max_index: f64, start: f64) -> Self {
        let last_index = max_index.round() as i64 - 1;
        let mut cursor = Self {
            base,
            slope,
            first_index: 1,
            last_index,
            current: None,
        };
        if !base.is_finite() || !slope.is_finite() || slope == 0.0 || last_index < 1 {
            return cursor;
        }
        let coordinate = base + slope * start;
        if !coordinate.is_finite() {
            return cursor;
        }
        let initial = if slope > 0.0 {
            (coordinate.floor() as i64 + 1).max(1)
        } else {
            (coordinate.ceil() as i64 - 1).min(last_index)
        };
        cursor.current = Some(initial);
        cursor.advance_past(start);
        cursor
    }

    fn advance_past(&mut self, position: f64) {
        let Some(mut index) = self.current else {
            return;
        };
        let direction = if self.slope > 0.0 { 1 } else { -1 };
        loop {
            if index < self.first_index || index > self.last_index {
                self.current = None;
                return;
            }
            let crossing = (index as f64 - self.base) / self.slope;
            if !crossing.is_finite() {
                self.current = None;
                return;
            }
            if crossing > position {
                self.current = Some(index);
                return;
            }
            index += direction;
        }
    }

    fn crossing(&self) -> Option<f64> {
        let index = self.current?;
        let crossing = (index as f64 - self.base) / self.slope;
        crossing.is_finite().then_some(crossing)
    }
}

#[derive(Clone, Copy, Debug)]
struct Accumulator {
    projection: SlabProjection,
    length: f64,
    integral: f64,
    has_samples: bool,
    any_finite: bool,
    maximum: f64,
}

impl Accumulator {
    fn new(projection: SlabProjection) -> Self {
        Self {
            projection,
            length: 0.0,
            integral: 0.0,
            has_samples: false,
            any_finite: false,
            maximum: f64::NEG_INFINITY,
        }
    }

    fn add_length(&mut self, length: f64) {
        self.length += length;
    }

    fn add_max_candidate(&mut self, value: f64) {
        self.has_samples = true;
        if value.is_finite() && (!self.any_finite || value > self.maximum) {
            self.maximum = value;
            self.any_finite = true;
        }
    }

    fn finish(self) -> Option<f64> {
        if !(self.length > 0.0) || !self.length.is_finite() {
            return None;
        }
        match self.projection {
            SlabProjection::Average => Some(self.integral / self.length),
            SlabProjection::Mip => {
                if self.any_finite {
                    Some(self.maximum)
                } else if self.has_samples {
                    Some(f64::NAN)
                } else {
                    None
                }
            }
        }
    }
}

fn sample_ray<const ENDPOINT: bool>(
    sampler: &StackSampler<'_>,
    p0: [f64; 3],
    normal: [f64; 3],
    position: f64,
) -> Option<f64> {
    if !position.is_finite() {
        return None;
    }
    let point = [
        p0[0] + normal[0] * position,
        p0[1] + normal[1] * position,
        p0[2] + normal[2] * position,
    ];
    if ENDPOINT {
        sampler.sample_clipped_endpoint(point)
    } else {
        sampler.sample_patient(point)
    }
}

fn eval_cubic(v0: f64, a1: f64, a2: f64, a3: f64, u: f64) -> f64 {
    v0 + u * (a1 + u * (a2 + u * a3))
}

fn cubic_antiderivative(v0: f64, a1: f64, a2: f64, a3: f64, u: f64) -> f64 {
    v0 * u + a1 * u * u / 2.0 + a2 * u * u * u / 3.0 + a3 * u * u * u * u / 4.0
}

/// Exact integration and maximum of the trilinear field on one segment where
/// both frame cells and the depth bracket are fixed. In the normalized
/// parameter `u` the field is a cubic; four interior samples determine it,
/// its integral is analytic, and MIP checks endpoints plus derivative roots.
fn process_cell(
    sampler: &StackSampler<'_>,
    p0: [f64; 3],
    normal: [f64; 3],
    start: f64,
    end: f64,
    accumulator: &mut Accumulator,
) {
    let length = end - start;
    if !length.is_finite() || !(length > 0.0) {
        return;
    }
    let mut values = [0.0; 4];
    for (slot, t) in [0.2, 0.4, 0.6, 0.8].into_iter().enumerate() {
        let Some(value) = sample_ray::<false>(sampler, p0, normal, start + length * t) else {
            let midpoint = start + length * 0.5;
            if let Some(fallback) = sample_ray::<false>(sampler, p0, normal, midpoint) {
                accumulator.add_length(length);
                match accumulator.projection {
                    SlabProjection::Average => accumulator.integral += fallback * length,
                    SlabProjection::Mip => accumulator.add_max_candidate(fallback),
                }
            }
            return;
        };
        values[slot] = value;
    }
    let [v0, v1, v2, v3] = values;
    let d1 = v1 - v0;
    let d2 = v2 - 2.0 * v1 + v0;
    let d3 = v3 - 3.0 * v2 + 3.0 * v1 - v0;
    let a1 = d1 - d2 / 2.0 + d3 / 3.0;
    let a2 = (d2 - d3) / 2.0;
    let a3 = d3 / 6.0;
    accumulator.add_length(length);
    match accumulator.projection {
        SlabProjection::Average => {
            // The four nodes are at u = 0,1,2,3 for t = 0.2,0.4,0.6,0.8.
            // The cell covers t in [0,1], i.e. u in [-1,4].
            let integral_u = cubic_antiderivative(v0, a1, a2, a3, 4.0)
                - cubic_antiderivative(v0, a1, a2, a3, -1.0);
            let integral = length * 0.2 * integral_u;
            accumulator.integral += integral;
        }
        SlabProjection::Mip => {
            for value in values {
                accumulator.add_max_candidate(value);
            }
            if let Some(value) = sample_ray::<true>(sampler, p0, normal, start) {
                accumulator.add_max_candidate(value);
            } else {
                accumulator.add_max_candidate(eval_cubic(v0, a1, a2, a3, -1.0));
            }
            if let Some(value) = sample_ray::<true>(sampler, p0, normal, end) {
                accumulator.add_max_candidate(value);
            } else {
                accumulator.add_max_candidate(eval_cubic(v0, a1, a2, a3, 4.0));
            }
            // P'(u) = 3*a3*u^2 + 2*a2*u + a1.
            let qa = 3.0 * a3;
            let qb = 2.0 * a2;
            let qc = a1;
            let mut roots = [f64::NAN; 2];
            let mut root_count = 0usize;
            if qa.is_finite() && qb.is_finite() && qc.is_finite() {
                if qa == 0.0 {
                    if qb != 0.0 {
                        roots[0] = -qc / qb;
                        root_count = 1;
                    }
                } else {
                    let discriminant = qb * qb - 4.0 * qa * qc;
                    if discriminant.is_finite() && discriminant >= 0.0 {
                        let root = discriminant.sqrt();
                        // Stable quadratic formula avoids cancellation of the
                        // near-zero root when the cubic term is only rounding
                        // noise on a quadratic segment.
                        let signed_root = if qb >= 0.0 { root } else { -root };
                        let q = -0.5 * (qb + signed_root);
                        if q != 0.0 {
                            roots[0] = q / qa;
                            roots[1] = qc / q;
                            root_count = 2;
                        } else {
                            roots[0] = -qb / (2.0 * qa);
                            root_count = 1;
                        }
                    }
                }
            }
            for root in roots.into_iter().take(root_count) {
                if root.is_finite() && root >= -1.0 && root <= 4.0 {
                    let t = (0.2 + 0.2 * root).clamp(0.0, 1.0);
                    let position = start + length * t;
                    if let Some(value) = sample_ray::<false>(sampler, p0, normal, position) {
                        accumulator.add_max_candidate(value);
                    } else {
                        accumulator.add_max_candidate(eval_cubic(v0, a1, a2, a3, root));
                    }
                }
            }
        }
    }
}

/// Split one covered ray interval at active-frame pixel cell boundaries.
fn process_covered_interval(
    frames: &ActiveFrames,
    start: f64,
    end: f64,
    sampler: &StackSampler<'_>,
    p0: [f64; 3],
    normal: [f64; 3],
    accumulator: &mut Accumulator,
) {
    let mut cursors = [AxisCursor {
        base: 0.0,
        slope: 0.0,
        first_index: 1,
        last_index: 0,
        current: None,
    }; 4];
    let mut cursor_count = 0usize;
    for frame in frames.slice() {
        for (base, slope, max_index) in [
            (frame.base_column, frame.slope_column, frame.max_column),
            (frame.base_row, frame.slope_row, frame.max_row),
        ] {
            if cursor_count < cursors.len() {
                cursors[cursor_count] = AxisCursor::new(base, slope, max_index, start);
                cursor_count += 1;
            }
        }
    }
    let mut current = start;
    loop {
        let mut next = end;
        for cursor in &cursors[..cursor_count] {
            if let Some(crossing) = cursor.crossing() {
                if crossing > current && crossing < next {
                    next = crossing;
                }
            }
        }
        if next <= current {
            break;
        }
        process_cell(sampler, p0, normal, current, next, accumulator);
        if next >= end {
            break;
        }
        current = next;
        for cursor in &mut cursors[..cursor_count] {
            cursor.advance_past(current);
        }
    }
}

fn clip_to_active_frames(
    frames: &ActiveFrames,
    mut start: f64,
    mut end: f64,
) -> Option<(f64, f64)> {
    for frame in frames.slice() {
        let (low, high) = frame.clip(start, end)?;
        start = low;
        end = high;
    }
    (end > start).then_some((start, end))
}

fn next_depth_crossing(
    stack: &SliceStack,
    depth0: f64,
    depth_slope: f64,
    position: f64,
    end: f64,
) -> Option<f64> {
    if depth_slope > 0.0 {
        let depth_now = depth0 + depth_slope * position;
        let mut index = stack
            .frames
            .partition_point(|frame| frame.depth_mm <= depth_now);
        while let Some(frame) = stack.frames.get(index) {
            let crossing = (frame.depth_mm - depth0) / depth_slope;
            if !crossing.is_finite() {
                return None;
            }
            if crossing > position {
                return (crossing <= end).then_some(crossing);
            }
            index += 1;
        }
        None
    } else {
        let depth_now = depth0 + depth_slope * position;
        let mut index = stack
            .frames
            .partition_point(|frame| frame.depth_mm < depth_now);
        while index > 0 {
            index -= 1;
            let frame = &stack.frames[index];
            let crossing = (frame.depth_mm - depth0) / depth_slope;
            if !crossing.is_finite() {
                return None;
            }
            if crossing > position {
                return (crossing <= end).then_some(crossing);
            }
        }
        None
    }
}

fn evaluate_pixel(
    sampler: &StackSampler<'_>,
    stack: &SliceStack,
    projection: SlabProjection,
    half_thickness: f64,
    p0: [f64; 3],
    normal: [f64; 3],
) -> Option<f64> {
    let depth0 = dot(sub(p0, stack.origin), stack.normal);
    let center_bracket = bracket_at_depth(stack, depth0)?;
    if !bracket_center_covered(stack, center_bracket, p0, normal) {
        return None;
    }
    let depth_slope = dot(normal, stack.normal);
    let mut accumulator = Accumulator::new(projection);
    if depth_slope == 0.0 {
        let frames = ActiveFrames::for_bracket(stack, center_bracket, p0, normal)?;
        if let Some((start, end)) = clip_to_active_frames(&frames, -half_thickness, half_thickness)
        {
            process_covered_interval(&frames, start, end, sampler, p0, normal, &mut accumulator);
        }
    } else {
        let min_depth = stack.frames.first()?.depth_mm;
        let max_depth = stack.frames.last()?.depth_mm;
        let first_s = (min_depth - depth0) / depth_slope;
        let last_s = (max_depth - depth0) / depth_slope;
        if !first_s.is_finite() || !last_s.is_finite() {
            return None;
        }
        let (depth_start, depth_end) = if first_s <= last_s {
            (first_s, last_s)
        } else {
            (last_s, first_s)
        };
        let mut position = (-half_thickness).max(depth_start);
        let end = half_thickness.min(depth_end);
        while position < end {
            let next = next_depth_crossing(stack, depth0, depth_slope, position, end)
                .unwrap_or(end)
                .min(end);
            if next <= position {
                break;
            }
            let midpoint = 0.5 * (position + next);
            let midpoint_depth = depth0 + depth_slope * midpoint;
            if let Some(bracket) = bracket_at_depth(stack, midpoint_depth) {
                if let Some(frames) = ActiveFrames::for_bracket(stack, bracket, p0, normal) {
                    if let Some((start, clipped_end)) =
                        clip_to_active_frames(&frames, position, next)
                    {
                        process_covered_interval(
                            &frames,
                            start,
                            clipped_end,
                            sampler,
                            p0,
                            normal,
                            &mut accumulator,
                        );
                    }
                }
            }
            position = next;
        }
    }
    accumulator.finish()
}

// A maximum is one of its inputs: keep the original precision in L1,
// widen once per output pixel, and still interpolate clipped ends in f64.
fn tiled_mip<'a, T: Copy + PartialOrd + Into<f64> + Sync + 'a>(
    stack: &SliceStack,
    read: impl Fn(usize) -> Option<&'a [T]> + Sync,
    lo: f64,
    hi: f64,
    out: &mut [f64],
    cancel: &CancelFlag,
) -> Result<bool, SlabError> {
    let frames = &stack.frames;
    let first = frames.partition_point(|f| f.depth_mm < lo);
    let end = frames.partition_point(|f| f.depth_mm <= hi);
    if first >= end {
        return Ok(false); // Only two fractional endpoints, no knots to reduce.
    }
    let start_frame = first - usize::from(frames[first].depth_mm > lo);
    let end_frame = end + usize::from(frames[end - 1].depth_mm < hi);
    if !(start_frame..end_frame).all(|z| read(z).is_some()) {
        return Ok(false);
    }
    let mut edges = [None; 2];
    for (edge, (depth, z)) in edges.iter_mut().zip([(lo, first), (hi, end)]) {
        if z == 0
            || z == frames.len()
            || frames[z].depth_mm == depth
            || frames[z - 1].depth_mm == depth
        {
            continue;
        }
        let a = frames[z - 1].depth_mm;
        let t = (depth - a) / (frames[z].depth_mm - a);
        let left = read(z - 1).ok_or(SlabError::UnsupportedGeometry)?;
        let right = read(z).ok_or(SlabError::UnsupportedGeometry)?;
        *edge = Some((left, right, t));
    }
    let initial = read(first).ok_or(SlabError::UnsupportedGeometry)?;
    const TILE: usize = 2048;
    let parallel = out.len().saturating_mul(end - first) >= 4 * 1024 * 1024;
    let tiles = std::sync::Mutex::new(out.chunks_mut(TILE).enumerate());
    run_workers(parallel, || loop {
        let Some((tile, dst)) = tiles.lock().unwrap().next() else {
            return;
        };
        if cancel.is_cancelled() {
            return;
        }
        let base = tile * TILE;
        let mut peaks = [initial[base]; TILE];
        peaks[..dst.len()].copy_from_slice(&initial[base..base + dst.len()]);
        for z in first + 1..end {
            // The complete range was checked against the immutable store above.
            let frame = read(z).expect("validated MIP frame");
            for (peak, &v) in peaks.iter_mut().zip(&frame[base..base + dst.len()]) {
                if v > *peak {
                    *peak = v;
                }
            }
        }
        for (value, peak) in dst.iter_mut().zip(peaks.iter()) {
            *value = (*peak).into();
        }
        for &(left, right, t) in edges.iter().flatten() {
            for ((value, &l), &r) in dst.iter_mut().zip(&left[base..]).zip(&right[base..]) {
                *value = value.max(l.into() * (1.0 - t) + r.into() * t);
            }
        }
    });
    if cancel.is_cancelled() {
        return Err(SlabError::Cancelled);
    }
    Ok(true)
}

// When each ray follows one column of voxels, HU is piecewise linear
// in physical depth. Traverse contiguous frames instead of solving a
// separate cubic for every pixel and interval. No extra plane allocation.
fn aligned_slab(
    stack: &SliceStack,
    store: &HuStore,
    spec: &PlaneSampleSpec,
    slab: SlabSpec,
    out: &mut [f64],
    cancel: &CancelFlag,
) -> Result<bool, SlabError> {
    use crate::hu_store::FrameValues;

    let n = stack.normal;
    let offset = sub(spec.origin, stack.origin);
    let center = dot(offset, n);
    let aligned = |v: [f64; 3], depth: f64| (0..3).all(|i| (v[i] - depth * n[i]).abs() <= 1e-10);
    if !aligned(offset, center)
        || bracket_at_depth(stack, center).is_none()
        || dot(spec.column_dir, spec.row_dir).abs() > 1e-13
        || (dot(spec.column_dir, spec.column_dir) - 1.0).abs() > 1e-13
        || (dot(spec.row_dir, spec.row_dir) - 1.0).abs() > 1e-13
        // A symmetric slab is independent of the stack's traversal sign.
        || !(aligned(cross(spec.column_dir, spec.row_dir), 1.0)
            || aligned(cross(spec.column_dir, spec.row_dir), -1.0))
        || stack.frames.iter().any(|f| {
            f.columns != spec.columns
                || f.rows != spec.rows
                || f.column_dir != spec.column_dir
                || f.row_dir != spec.row_dir
                || f.pixel_spacing != [spec.row_step_mm, spec.column_step_mm]
                || !aligned(sub(f.position, stack.origin), f.depth_mm)
        })
    {
        return Ok(false);
    }
    let frames = &stack.frames;
    let lo = (center - slab.thickness_mm * 0.5).max(frames[0].depth_mm);
    let hi = (center + slab.thickness_mm * 0.5).min(frames[frames.len() - 1].depth_mm);
    if hi <= lo {
        return Ok(false);
    }
    let mip = slab.projection == SlabProjection::Mip;
    if mip {
        let first = frames.partition_point(|f| f.depth_mm < lo);
        let done = match store.frame_values(first) {
            Some(FrameValues::I16(_)) => tiled_mip(
                stack,
                |z| match store.frame_values(z)? {
                    FrameValues::I16(v) => Some(v),
                    _ => None,
                },
                lo,
                hi,
                out,
                cancel,
            )?,
            Some(FrameValues::F32(_)) => tiled_mip(
                stack,
                |z| match store.frame_values(z)? {
                    FrameValues::F32(v) => Some(v),
                    _ => None,
                },
                lo,
                hi,
                out,
                cancel,
            )?,
            _ => false,
        };
        if done {
            return Ok(true);
        }
    }
    out.fill(if mip { f64::NEG_INFINITY } else { 0.0 });
    for (z, f) in frames.iter().enumerate() {
        let d = f.depth_mm;
        let prev = frames[z.saturating_sub(1)].depth_mm;
        let next = frames[(z + 1).min(frames.len() - 1)].depth_mm;
        if next <= lo || prev >= hi {
            continue;
        }
        if cancel.is_cancelled() {
            return Err(SlabError::Cancelled);
        }
        // Integral of the triangular basis function on each clipped side.
        let side = |end: f64| {
            let a = d.min(end).max(lo);
            let b = d.max(end).min(hi);
            if b <= a {
                return 0.0;
            }
            (b - a) * ((a - end) + (b - end)) / (2.0 * (d - end))
        };
        let weight = (side(prev) + side(next)) / (hi - lo);
        let data = store
            .frame_values(z)
            .ok_or(SlabError::UnsupportedGeometry)?;
        match data {
            FrameValues::F64(v) if v.iter().any(|x| !x.is_finite()) => {
                out.fill(f64::NAN);
                return Ok(false);
            }
            _ if mip && (d < lo || d > hi) => continue,
            FrameValues::I16(v) => reduce_frame(out, v, mip, weight),
            FrameValues::F32(v) => reduce_frame(out, v, mip, weight),
            FrameValues::F64(v) => reduce_frame(out, v, mip, weight),
        }
    }
    if mip {
        // Interior maxima occur at knots; fractional endpoints can win too.
        for depth in [lo, hi] {
            let z = frames.partition_point(|f| f.depth_mm < depth);
            if z == 0 || z == frames.len() || frames[z].depth_mm == depth {
                continue;
            }
            let a = frames[z - 1].depth_mm;
            let t = (depth - a) / (frames[z].depth_mm - a);
            let left = store
                .frame_values(z - 1)
                .ok_or(SlabError::UnsupportedGeometry)?;
            let right = store
                .frame_values(z)
                .ok_or(SlabError::UnsupportedGeometry)?;
            let read = |frame, i: usize| match frame {
                FrameValues::I16(v) => f64::from(v[i]),
                FrameValues::F32(v) => f64::from(v[i]),
                FrameValues::F64(v) => v[i],
            };
            for (i, dst) in out.iter_mut().enumerate() {
                if i % 4096 == 0 && cancel.is_cancelled() {
                    return Err(SlabError::Cancelled);
                }
                *dst = dst.max(read(left, i) * (1.0 - t) + read(right, i) * t);
            }
        }
    }
    Ok(true)
}

fn reduce_frame<T: Copy + Into<f64>>(out: &mut [f64], src: &[T], mip: bool, weight: f64) {
    if mip {
        for (dst, &value) in out.iter_mut().zip(src) {
            *dst = dst.max(value.into());
        }
    } else {
        for (dst, &value) in out.iter_mut().zip(src) {
            *dst += value.into() * weight;
        }
    }
}

/// Sample one thick-slab plane from a validated stack and compact HU store.
/// The center plane is clipped to source coverage, not expanded by the slab.
/// Validation and budget checks precede any output-plane allocation.
pub fn sample_slab_plane(
    stack: &SliceStack,
    store: &HuStore,
    spec: &PlaneSampleSpec,
    slab: SlabSpec,
    budget_bytes: usize,
    cancel: &CancelFlag,
) -> Result<SampledPlane, SlabError> {
    sample_observed(stack, store, spec, slab, budget_bytes, cancel, |_| {})
}

fn run_workers(parallel: bool, run: impl Fn() + Sync) {
    if !parallel {
        run();
        return;
    }
    let workers =
        std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1).clamp(1, 4));
    std::thread::scope(|scope| {
        for _ in 1..workers {
            // The caller drains any remaining work if a thread cannot start.
            if std::thread::Builder::new()
                .spawn_scoped(scope, &run)
                .is_err()
            {
                break;
            }
        }
        run();
    });
}

// A ray and its coverage bit belong to one worker. No partial image is
// published and the order of arithmetic within each ray is unchanged.
fn sample_ray_bands(
    values: &mut [f64],
    mask: &mut PlaneMask,
    cancel: &CancelFlag,
    sample: impl Fn(usize) -> Option<f64> + Sync,
) -> Result<(), SlabError> {
    const BAND: usize = 1024;
    let parallel = values.len() >= 16384;
    mask.fill_words(|words| {
        let bands = std::sync::Mutex::new(
            values
                .chunks_mut(BAND)
                .zip(words.chunks_mut(BAND / 64))
                .enumerate(),
        );
        let run = || loop {
            let Some((band, (pixels, bits))) = bands.lock().unwrap().next() else {
                break;
            };
            for (i, dst) in pixels.iter_mut().enumerate() {
                if i % 64 == 0 && cancel.is_cancelled() {
                    return;
                }
                if let Some(value) = sample(band * BAND + i) {
                    *dst = value;
                    bits[i / 64] |= 1 << (i % 64);
                }
            }
        };
        run_workers(parallel, run);
    });
    if cancel.is_cancelled() {
        return Err(SlabError::Cancelled);
    }
    Ok(())
}

// For parallel source planes the in-frame coordinates are constant along
// each ray, even when IPP shifts between frames. The interpolant between
// their bilinear samples is linear, so only knots and clipped ends can win.
// Missing coverage or nonfinite data requires the full interval clipper.
fn parallel_mip(
    sampler: &StackSampler<'_>,
    stack: &SliceStack,
    p0: [f64; 3],
    normal: [f64; 3],
    half: f64,
) -> Option<f64> {
    let frames = &stack.frames;
    let center = dot(sub(p0, stack.origin), stack.normal);
    let slope = dot(normal, stack.normal);
    let radius = half * slope.abs();
    let lo = (center - radius).max(frames.first()?.depth_mm);
    let hi = (center + radius).min(frames.last()?.depth_mm);
    if hi <= lo || !sampler.sample_patient(p0)?.is_finite() {
        return None;
    }
    let endpoint = |depth| {
        sample_ray::<true>(sampler, p0, normal, (depth - center) / slope).filter(|v| v.is_finite())
    };
    let mut peak = endpoint(lo)?.max(endpoint(hi)?);
    let first = frames.partition_point(|f| f.depth_mm <= lo);
    let end = frames.partition_point(|f| f.depth_mm < hi);
    for z in first..end {
        let value = sampler.sample_on_frame(z, p0)?;
        if !value.is_finite() {
            return None;
        }
        peak = peak.max(value);
    }
    Some(peak)
}

fn sample_observed(
    stack: &SliceStack,
    store: &HuStore,
    spec: &PlaneSampleSpec,
    slab: SlabSpec,
    budget_bytes: usize,
    cancel: &CancelFlag,
    on_path: impl FnOnce(bool),
) -> Result<SampledPlane, SlabError> {
    if cancel.is_cancelled() {
        return Err(SlabError::Cancelled);
    }
    spec.validate().map_err(map_sample_error)?;
    if !slab.thickness_mm.is_finite() || !(slab.thickness_mm > 0.0) {
        return Err(SlabError::InvalidThickness);
    }
    if slab.thickness_mm > MAX_SLAB_THICKNESS_MM {
        return Err(SlabError::ThicknessTooLarge);
    }
    let pixels = spec
        .columns
        .checked_mul(spec.rows)
        .ok_or(SlabError::Overflow)?;
    if pixels == 0 {
        return Err(SlabError::InvalidPlane);
    }
    if pixels > MPR_MAX_PLANE_PIXELS {
        return Err(SlabError::PlaneTooLarge);
    }
    let required_bytes = slab_plane_bytes(spec.columns, spec.rows).ok_or(SlabError::Overflow)?;
    validate_stack_for_slab(stack, store)?;
    if required_bytes > budget_bytes {
        return Err(SlabError::BudgetExceeded {
            required_bytes,
            budget_bytes,
        });
    }
    let normal = normalized(cross(spec.column_dir, spec.row_dir)).ok_or(SlabError::InvalidPlane)?;
    let sampler = StackSampler::new(stack, store).map_err(map_sample_error)?;
    if cancel.is_cancelled() {
        return Err(SlabError::Cancelled);
    }
    let mut mask = PlaneMask::empty(pixels).map_err(map_sample_error)?;
    let mut values: Vec<f64> = Vec::new();
    values
        .try_reserve_exact(pixels)
        .map_err(|_| SlabError::AllocationFailed)?;
    values.resize(pixels, f64::NAN);
    let aligned = aligned_slab(stack, store, spec, slab, &mut values, cancel)?
        || transverse::project(stack, store, spec, slab, &mut values, cancel)?;
    let parallel = !aligned
        && slab.projection == SlabProjection::Mip
        && (dot(normal, stack.normal).abs() - 1.0).abs() <= 1e-13
        && stack.frames.iter().all(|f| {
            dot(normal, f.column_dir).abs() <= 1e-13 && dot(normal, f.row_dir).abs() <= 1e-13
        });
    on_path(aligned || parallel);
    if aligned {
        mask.mark_all_valid();
        return Ok(SampledPlane {
            spec: *spec,
            values,
            mask,
        });
    }
    // A later row may have required fallback. Do not retain partial results.
    values.fill(f64::NAN);
    let half_thickness = slab.thickness_mm * 0.5;
    sample_ray_bands(&mut values, &mut mask, cancel, |index| {
        let row_f = (index / spec.columns) as f64;
        let column_f = (index % spec.columns) as f64;
        let mut p0 = spec.origin;
        for axis in 0..3 {
            p0[axis] += spec.column_dir[axis] * column_f * spec.column_step_mm
                + spec.row_dir[axis] * row_f * spec.row_step_mm;
        }
        if parallel {
            if let Some(value) = parallel_mip(&sampler, stack, p0, normal, half_thickness) {
                return Some(value);
            }
        }
        evaluate_pixel(&sampler, stack, slab.projection, half_thickness, p0, normal)
    })?;
    Ok(SampledPlane {
        spec: *spec,
        values,
        mask,
    })
}

impl MprVolume {
    /// Sample a thick-slab plane from this volume without copying the volume
    /// or building intermediate planes. The regular plane path is unchanged.
    pub fn sample_slab_plane_spec(
        &self,
        spec: &PlaneSampleSpec,
        slab: SlabSpec,
        budget_bytes: usize,
        cancel: &CancelFlag,
    ) -> Result<SampledPlane, SlabError> {
        self.sample_slab_observed(spec, slab, budget_bytes, cancel, |_| {})
    }

    /// Notify once per plane after attempting the grid paths, before any fallback.
    pub fn sample_slab_observed(
        &self,
        spec: &PlaneSampleSpec,
        slab: SlabSpec,
        budget_bytes: usize,
        cancel: &CancelFlag,
        on_path: impl FnOnce(bool),
    ) -> Result<SampledPlane, SlabError> {
        let stack = self.slab_stack().ok_or(SlabError::UnsupportedGeometry)?;
        sample_observed(
            &stack,
            self.hu_store(),
            spec,
            slab,
            budget_bytes,
            cancel,
            on_path,
        )
    }
}
