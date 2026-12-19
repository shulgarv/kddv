//! Coronal and sagittal slabs on a common source grid. Each output row
//! has constant physical depth. Along its rays HU is piecewise linear.
use super::*;
use crate::hu_store::FrameValues;

struct Strip {
    // Source pixel strides along the ray and across output columns.
    ray: usize,
    across: usize,
    reverse: bool,
    lo: f64,
    hi: f64,
}

impl Strip {
    fn plan(stack: &SliceStack, spec: &PlaneSampleSpec, half: f64) -> Option<Self> {
        let f = stack.frames.first()?;
        let x = f.column_dir;
        let y = f.row_dir;
        let z = stack.normal;
        let close = |a: [f64; 3], b: [f64; 3]| (0..3).all(|i| (a[i] - b[i]).abs() <= 1e-13);
        let parallel = |a: [f64; 3], b: [f64; 3]| close(a, b) || close(a, b.map(|v| -v));
        if !parallel(spec.row_dir, z)
            || dot(x, y).abs() > 1e-13
            || dot(x, z).abs() > 1e-13
            || dot(y, z).abs() > 1e-13
            || [x, y, z].iter().any(|&v| (dot(v, v) - 1.0).abs() > 1e-13)
        {
            return None;
        }
        let (along, across, length, width, step, pitch, ray, stride) =
            if parallel(spec.column_dir, x) {
                (
                    y,
                    x,
                    f.rows,
                    f.columns,
                    f.row_spacing_mm(),
                    f.column_spacing_mm(),
                    f.columns,
                    1,
                )
            } else if parallel(spec.column_dir, y) {
                (
                    x,
                    y,
                    f.columns,
                    f.rows,
                    f.column_spacing_mm(),
                    f.row_spacing_mm(),
                    1,
                    f.columns,
                )
            } else {
                return None;
            };
        let reverse = dot(spec.column_dir, across) < 0.0;
        let first = if reverse { (width - 1) as f64 } else { 0.0 };
        let center = dot(sub(spec.origin, f.position), along) / step;
        let max = (length - 1) as f64;
        if spec.columns != width
            || spec.column_step_mm != pitch
            || length < 2
            || !center.is_finite()
            || center < -1e-10
            || center > max + 1e-10
            || stack.frames.iter().any(|frame| {
                let d = sub(spec.origin, frame.position);
                frame.column_dir != x
                    || frame.row_dir != y
                    || frame.pixel_spacing != f.pixel_spacing
                    || (dot(d, across) / pitch - first).abs() > 1e-10
                    || (dot(d, along) / step - center).abs() > 1e-10
            })
        {
            return None;
        }
        let lo = (center - half / step).max(0.0);
        let hi = (center + half / step).min(max);
        (hi > lo).then_some(Self {
            ray,
            across: stride,
            reverse,
            lo,
            hi,
        })
    }

    // Use fractional endpoints as well as every voxel knot. Interpolate
    // between physical depths BEFORE taking maxima, not after projection.
    fn reduce(&self, out: &mut [f64], mip: bool, read: impl Fn(usize) -> f64) {
        let start = self.lo.floor() as usize;
        let end = self.hi.ceil() as usize;
        let a = self.lo - start as f64;
        let b = end as f64 - self.hi;
        for (i, dst) in out.iter_mut().enumerate() {
            let at = |j: usize| read(i * self.across + j * self.ray);
            let first = at(start) * (1.0 - a) + at(start + 1) * a;
            let last = at(end) * (1.0 - b) + at(end - 1) * b;
            if mip {
                let mut peak = first.max(last);
                for j in start + 1..end {
                    peak = peak.max(at(j));
                }
                *dst = peak;
            } else if end == start + 1 {
                *dst = (first + last) * 0.5;
            } else {
                // Trapezoidal integral, including partial first/last cells.
                let mut sum =
                    ((first + at(start + 1)) * (1.0 - a) + (at(end - 1) + last) * (1.0 - b)) * 0.5;
                for j in start + 1..end - 1 {
                    sum += (at(j) + at(j + 1)) * 0.5;
                }
                *dst = sum / (self.hi - self.lo);
            }
        }
        if self.reverse {
            out.reverse();
        }
    }
}

pub(super) fn project(
    stack: &SliceStack,
    store: &HuStore,
    spec: &PlaneSampleSpec,
    slab: SlabSpec,
    out: &mut [f64],
    cancel: &CancelFlag,
) -> Result<bool, SlabError> {
    let Some(strip) = Strip::plan(stack, spec, slab.thickness_mm * 0.5) else {
        return Ok(false);
    };
    let mip = slab.projection == SlabProjection::Mip;
    let origin = dot(sub(spec.origin, stack.origin), stack.normal);
    let step = dot(spec.row_dir, stack.normal) * spec.row_step_mm;
    let frame = |index| {
        store
            .frame_values(index)
            .ok_or(SlabError::UnsupportedGeometry)
    };
    // Never scan the whole volume just to check the rare F64 representation.
    let finite = |data: FrameValues<'_>| {
        let FrameValues::F64(v) = data else {
            return true;
        };
        (0..spec.columns).all(|i| {
            (strip.lo.floor() as usize..=strip.hi.ceil() as usize)
                .all(|j| v[i * strip.across + j * strip.ray].is_finite())
        })
    };
    for (row, dst) in out.chunks_exact_mut(spec.columns).enumerate() {
        if cancel.is_cancelled() {
            return Err(SlabError::Cancelled);
        }
        let depth = origin + row as f64 * step;
        match bracket_at_depth(stack, depth) {
            Some(DepthBracket::Exact(z)) => {
                let data = frame(z)?;
                if !finite(data) {
                    return Ok(false);
                }
                match data {
                    FrameValues::I16(v) => strip.reduce(dst, mip, |i| f64::from(v[i])),
                    FrameValues::F32(v) => strip.reduce(dst, mip, |i| f64::from(v[i])),
                    FrameValues::F64(v) => strip.reduce(dst, mip, |i| v[i]),
                }
            }
            Some(DepthBracket::Between { lower, upper }) => {
                let lo = stack.frames[lower].depth_mm;
                let t = (depth - lo) / (stack.frames[upper].depth_mm - lo);
                let a = frame(lower)?;
                let b = frame(upper)?;
                if !finite(a) || !finite(b) {
                    return Ok(false);
                }
                let get = |data: FrameValues<'_>, i: usize| match data {
                    FrameValues::I16(v) => f64::from(v[i]),
                    FrameValues::F32(v) => f64::from(v[i]),
                    FrameValues::F64(v) => v[i],
                };
                strip.reduce(dst, mip, |i| get(a, i) * (1.0 - t) + get(b, i) * t);
            }
            None => return Ok(false),
        }
    }
    Ok(true)
}
