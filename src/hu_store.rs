//! Exact per-slice storage of MPR HU values.
//!
//! Every source slice is stored independently in the smallest of `i16`, `f32`
//! or `f64` that restores each value bit-identically (`f64::to_bits`). The
//! format is chosen from the actual values, never from the first frame, the
//! HU range or DICOM `BitsStored`. Values are expanded back to `f64` only for
//! access; there is no second dense cache. Non-finite values stay in `f64`
//! with their exact bits and are never converted.

use std::mem::size_of;

/// Smallest exact representation selected for one source slice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HuFormat {
    I16,
    F32,
    F64,
}

impl HuFormat {
    pub fn bytes_per_value(self) -> usize {
        match self {
            Self::I16 => size_of::<i16>(),
            Self::F32 => size_of::<f32>(),
            Self::F64 => size_of::<f64>(),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::I16 => "i16",
            Self::F32 => "f32",
            Self::F64 => "f64",
        }
    }

    pub fn encoded_bytes(self, values: usize) -> Option<usize> {
        values.checked_mul(self.bytes_per_value())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HuStoreError {
    Geometry,
    AllocationFailed,
}

/// Exact metadata allocation for `frames` per-slice entries.
pub fn metadata_bytes(frames: usize) -> Option<usize> {
    frames.checked_mul(size_of::<FrameData>())
}

fn i16_roundtrips(value: f64) -> bool {
    if !value.is_finite() || value < f64::from(i16::MIN) || value > f64::from(i16::MAX) {
        return false;
    }
    let candidate = value as i16;
    f64::from(candidate).to_bits() == value.to_bits()
}

fn f32_roundtrips(value: f64) -> bool {
    if !value.is_finite() {
        return false;
    }
    let narrow = value as f32;
    narrow.is_finite() && f64::from(narrow).to_bits() == value.to_bits()
}

/// Select the smallest exact format for one frame from its actual values.
pub fn classify_frame(values: &[f64]) -> HuFormat {
    if values.iter().all(|&value| i16_roundtrips(value)) {
        HuFormat::I16
    } else if values.iter().all(|&value| f32_roundtrips(value)) {
        HuFormat::F32
    } else {
        HuFormat::F64
    }
}

fn allocation_bytes<T>(capacity: usize) -> usize {
    capacity.checked_mul(size_of::<T>()).unwrap_or(usize::MAX)
}

#[derive(Clone, Debug, PartialEq)]
enum FrameData {
    I16(Vec<i16>),
    F32(Vec<f32>),
    F64(Vec<f64>),
}

impl FrameData {
    fn encoded(values: &[f64], format: HuFormat) -> Result<Self, HuStoreError> {
        match format {
            HuFormat::I16 => {
                let mut data: Vec<i16> = Vec::new();
                data.try_reserve_exact(values.len())
                    .map_err(|_| HuStoreError::AllocationFailed)?;
                for &value in values {
                    debug_assert!(i16_roundtrips(value));
                    data.push(value as i16);
                }
                Ok(Self::I16(data))
            }
            HuFormat::F32 => {
                let mut data: Vec<f32> = Vec::new();
                data.try_reserve_exact(values.len())
                    .map_err(|_| HuStoreError::AllocationFailed)?;
                for &value in values {
                    debug_assert!(f32_roundtrips(value));
                    data.push(value as f32);
                }
                Ok(Self::F32(data))
            }
            HuFormat::F64 => {
                let mut data: Vec<f64> = Vec::new();
                data.try_reserve_exact(values.len())
                    .map_err(|_| HuStoreError::AllocationFailed)?;
                data.extend_from_slice(values);
                Ok(Self::F64(data))
            }
        }
    }

    fn format(&self) -> HuFormat {
        match self {
            Self::I16(_) => HuFormat::I16,
            Self::F32(_) => HuFormat::F32,
            Self::F64(_) => HuFormat::F64,
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::I16(values) => values.len(),
            Self::F32(values) => values.len(),
            Self::F64(values) => values.len(),
        }
    }

    fn get(&self, index: usize) -> Option<f64> {
        match self {
            Self::I16(values) => values.get(index).map(|&value| f64::from(value)),
            Self::F32(values) => values.get(index).map(|&value| f64::from(value)),
            Self::F64(values) => values.get(index).copied(),
        }
    }

    fn bytes_used(&self) -> usize {
        match self {
            Self::I16(values) => allocation_bytes::<i16>(values.capacity()),
            Self::F32(values) => allocation_bytes::<f32>(values.capacity()),
            Self::F64(values) => allocation_bytes::<f64>(values.capacity()),
        }
    }

    fn extend_to_f64(&self, start: usize, len: usize, reverse: bool, out: &mut Vec<f64>) -> bool {
        let Some(end) = start.checked_add(len) else {
            return false;
        };
        if end > self.len() {
            return false;
        }
        match self {
            Self::I16(values) => {
                let slice = &values[start..end];
                if reverse {
                    out.extend(slice.iter().rev().map(|&value| f64::from(value)));
                } else {
                    out.extend(slice.iter().map(|&value| f64::from(value)));
                }
            }
            Self::F32(values) => {
                let slice = &values[start..end];
                if reverse {
                    out.extend(slice.iter().rev().map(|&value| f64::from(value)));
                } else {
                    out.extend(slice.iter().map(|&value| f64::from(value)));
                }
            }
            Self::F64(values) => {
                let slice = &values[start..end];
                if reverse {
                    out.extend(slice.iter().rev().copied());
                } else {
                    out.extend_from_slice(slice);
                }
            }
        }
        true
    }
}

/// Borrowed view of one stored frame's exact values for hot sampling loops.
/// Matching once and indexing the typed slice avoids per-neighbour format
/// dispatch and slice-index arithmetic.
#[derive(Clone, Copy)]
pub(crate) enum FrameValues<'a> {
    I16(&'a [i16]),
    F32(&'a [f32]),
    F64(&'a [f64]),
}

/// Streaming builder: one source frame is compressed at a time, so a full
/// `f64` volume is never allocated before compaction.
pub struct HuStoreBuilder {
    dimensions: [usize; 3],
    frame_pixels: usize,
    frames: Vec<FrameData>,
}

impl HuStoreBuilder {
    pub fn new(dimensions: [usize; 3]) -> Result<Self, HuStoreError> {
        let [columns, rows, slices] = dimensions;
        if columns == 0 || rows == 0 || slices == 0 {
            return Err(HuStoreError::Geometry);
        }
        let frame_pixels = columns.checked_mul(rows).ok_or(HuStoreError::Geometry)?;
        frame_pixels
            .checked_mul(slices)
            .ok_or(HuStoreError::Geometry)?;
        let mut frames = Vec::new();
        frames
            .try_reserve_exact(slices)
            .map_err(|_| HuStoreError::AllocationFailed)?;
        Ok(Self {
            dimensions,
            frame_pixels,
            frames,
        })
    }

    pub fn dimensions(&self) -> [usize; 3] {
        self.dimensions
    }

    pub fn frame_pixels(&self) -> usize {
        self.frame_pixels
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub fn metadata_bytes(&self) -> usize {
        allocation_bytes::<FrameData>(self.frames.capacity())
    }

    pub fn data_bytes(&self) -> usize {
        self.frames
            .iter()
            .map(FrameData::bytes_used)
            .fold(0usize, usize::saturating_add)
    }

    pub fn bytes_used(&self) -> usize {
        self.metadata_bytes().saturating_add(self.data_bytes())
    }

    /// Compress and append one source slice. A rejected frame leaves all
    /// previously stored frames untouched.
    pub fn push_frame(&mut self, values: &[f64]) -> Result<HuFormat, HuStoreError> {
        if values.len() != self.frame_pixels || self.frames.len() >= self.dimensions[2] {
            return Err(HuStoreError::Geometry);
        }
        self.push_classified(values, classify_frame(values))
    }

    /// The loader already classified this immutable slice for its budget check.
    pub(crate) fn push_classified(
        &mut self,
        values: &[f64],
        format: HuFormat,
    ) -> Result<HuFormat, HuStoreError> {
        if values.len() != self.frame_pixels || self.frames.len() >= self.dimensions[2] {
            return Err(HuStoreError::Geometry);
        }
        let data = FrameData::encoded(values, format)?;
        self.frames.push(data);
        Ok(format)
    }

    pub fn finish(self) -> HuStore {
        HuStore {
            dimensions: self.dimensions,
            frames: self.frames,
        }
    }
}

/// Compact HU storage with exact `f64` expansion on access.
#[derive(Clone, Debug, PartialEq)]
pub struct HuStore {
    dimensions: [usize; 3],
    frames: Vec<FrameData>,
}

impl HuStore {
    pub fn dimensions(&self) -> [usize; 3] {
        self.dimensions
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub fn frame_pixels(&self) -> Option<usize> {
        self.dimensions[0].checked_mul(self.dimensions[1])
    }

    pub fn voxel_count(&self) -> Option<usize> {
        let frame_pixels = self.frame_pixels()?;
        if self.frames.len() != self.dimensions[2] || frame_pixels == 0 {
            return None;
        }
        let mut total = 0usize;
        for frame in &self.frames {
            if frame.len() != frame_pixels {
                return None;
            }
            total = total.checked_add(frame_pixels)?;
        }
        Some(total)
    }

    pub fn frame_format(&self, slice: usize) -> Option<HuFormat> {
        self.frames.get(slice).map(FrameData::format)
    }

    pub fn frame_data_bytes(&self, slice: usize) -> Option<usize> {
        self.frames.get(slice).map(FrameData::bytes_used)
    }

    pub fn metadata_bytes(&self) -> usize {
        allocation_bytes::<FrameData>(self.frames.capacity())
    }

    pub fn data_bytes(&self) -> usize {
        self.frames
            .iter()
            .map(FrameData::bytes_used)
            .fold(0usize, usize::saturating_add)
    }

    pub fn bytes_used(&self) -> usize {
        self.metadata_bytes().saturating_add(self.data_bytes())
    }

    pub fn hu_at_linear(&self, linear: usize) -> Option<f64> {
        let slice_size = self.frame_pixels()?;
        if slice_size == 0 {
            return None;
        }
        let slice = linear / slice_size;
        let local = linear % slice_size;
        self.frames.get(slice)?.get(local)
    }

    pub fn hu_at_index(&self, index: [usize; 3]) -> Option<f64> {
        let [x, y, z] = index;
        let [columns, rows, slices] = self.dimensions;
        if x >= columns || y >= rows || z >= slices {
            return None;
        }
        let local = y.checked_mul(columns)?.checked_add(x)?;
        self.frames.get(z)?.get(local)
    }

    /// Borrow one stored frame in its exact encoding. The caller expands each
    /// value through the typed slice without repeated frame dispatch.
    pub(crate) fn frame_values(&self, slice: usize) -> Option<FrameValues<'_>> {
        self.frames.get(slice).map(|frame| match frame {
            FrameData::I16(values) => FrameValues::I16(values),
            FrameData::F32(values) => FrameValues::F32(values),
            FrameData::F64(values) => FrameValues::F64(values),
        })
    }

    /// Copy one whole frame expanded to `f64`.
    pub fn copy_frame_into(&self, slice: usize, out: &mut Vec<f64>) -> bool {
        let Some(frame) = self.frames.get(slice) else {
            return false;
        };
        frame.extend_to_f64(0, frame.len(), false, out)
    }

    /// Copy a contiguous row of one frame, optionally reversed. Conversion
    /// from the stored format happens in one pass for the whole row.
    pub fn copy_frame_range_into(
        &self,
        slice: usize,
        start: usize,
        len: usize,
        reverse: bool,
        out: &mut Vec<f64>,
    ) -> bool {
        let Some(frame) = self.frames.get(slice) else {
            return false;
        };
        frame.extend_to_f64(start, len, reverse, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_bits(actual: f64, expected: f64, context: &str) {
        assert_eq!(
            actual.to_bits(),
            expected.to_bits(),
            "{context}: {actual} vs {expected}"
        );
    }

    #[test]
    fn n11e_classify_selects_smallest_exact_format() {
        assert_eq!(
            classify_frame(&[-32768.0, 32767.0, -1000.0, 0.0, 40.0]),
            HuFormat::I16
        );
        assert_eq!(classify_frame(&[32768.0, -32769.0]), HuFormat::F32);
        assert_eq!(classify_frame(&[16777217.0]), HuFormat::F64);
        assert_eq!(classify_frame(&[-0.0]), HuFormat::F32);
        assert_eq!(classify_frame(&[0.0, -0.0]), HuFormat::F32);
        assert_eq!(classify_frame(&[0.0]), HuFormat::I16);
        assert_eq!(classify_frame(&[0.5, -1.5]), HuFormat::F32);
        assert_eq!(classify_frame(&[0.1]), HuFormat::F64);
        assert_eq!(classify_frame(&[-999.5, -1024.25]), HuFormat::F32);
        let low = 1.0_f64;
        let high = f64::from_bits(low.to_bits() + 1);
        assert_eq!(low as f32, high as f32);
        assert_eq!(classify_frame(&[low, high]), HuFormat::F64);
        assert_eq!(
            classify_frame(&[f64::NAN, f64::INFINITY, f64::NEG_INFINITY]),
            HuFormat::F64
        );
    }

    #[test]
    fn n11e_non_finite_values_keep_exact_f64_bits() {
        let nan = f64::from_bits(0x7ff8_0000_0000_0001);
        let values = [nan, f64::INFINITY, f64::NEG_INFINITY];
        assert_eq!(classify_frame(&values), HuFormat::F64);
        let mut builder = HuStoreBuilder::new([3, 1, 1]).unwrap();
        assert_eq!(builder.push_frame(&values).unwrap(), HuFormat::F64);
        let store = builder.finish();
        for (x, expected) in values.iter().enumerate() {
            assert_bits(
                store.hu_at_index([x, 0, 0]).unwrap(),
                *expected,
                "non-finite value",
            );
        }
    }

    #[test]
    fn n11e_mixed_frames_stay_independent_and_reads_expand_exactly() {
        let frames = [
            vec![-32768.0, 32767.0, -1000.0, 0.0, 40.0, -1.0],
            vec![-0.0, 0.5, 32768.0, -1.5, 1024.25, 0.0],
            vec![
                0.1,
                1.0,
                f64::from_bits(1.0_f64.to_bits() + 1),
                16777217.0,
                -999.5,
                40.0,
            ],
        ];
        let formats = [HuFormat::I16, HuFormat::F32, HuFormat::F64];
        let mut builder = HuStoreBuilder::new([3, 2, 3]).unwrap();
        assert_eq!(builder.push_frame(&frames[0]).unwrap(), HuFormat::I16);
        assert_eq!(builder.push_frame(&frames[1]).unwrap(), HuFormat::F32);
        let data_before = builder.data_bytes();
        assert_eq!(builder.push_frame(&[0.0; 5]), Err(HuStoreError::Geometry));
        assert_eq!(builder.frame_count(), 2);
        assert_eq!(builder.data_bytes(), data_before);
        assert_eq!(builder.push_frame(&frames[2]).unwrap(), HuFormat::F64);
        let store = builder.finish();

        assert_eq!(store.dimensions(), [3, 2, 3]);
        assert_eq!(store.voxel_count(), Some(18));
        let expected_data = 6 * 2 + 6 * 4 + 6 * 8;
        assert_eq!(store.data_bytes(), expected_data);
        assert_eq!(store.metadata_bytes(), metadata_bytes(3).unwrap());
        assert_eq!(
            store.bytes_used(),
            expected_data + metadata_bytes(3).unwrap()
        );
        for (z, (frame, format)) in frames.iter().zip(formats).enumerate() {
            assert_eq!(store.frame_format(z), Some(format));
            assert_eq!(
                store.frame_data_bytes(z),
                Some(frame.len() * format.bytes_per_value())
            );
            for (local, expected) in frame.iter().enumerate() {
                let x = local % 3;
                let y = local / 3;
                assert_bits(
                    store.hu_at_index([x, y, z]).unwrap(),
                    *expected,
                    "indexed HU",
                );
                assert_bits(
                    store.hu_at_linear(z * 6 + local).unwrap(),
                    *expected,
                    "linear HU",
                );
            }
            let mut full = Vec::new();
            assert!(store.copy_frame_into(z, &mut full));
            assert_eq!(full.len(), frame.len());
            for (actual, expected) in full.iter().zip(frame) {
                assert_bits(*actual, *expected, "frame copy");
            }
            let mut part = Vec::new();
            assert!(store.copy_frame_range_into(z, 1, 4, true, &mut part));
            let expected_part: Vec<f64> = frame[1..5].iter().rev().copied().collect();
            assert_eq!(part.len(), expected_part.len());
            for (actual, expected) in part.iter().zip(&expected_part) {
                assert_bits(*actual, *expected, "reversed row copy");
            }
        }
        assert!(!store.copy_frame_range_into(0, 4, 3, false, &mut Vec::new()));
        assert!(!store.copy_frame_into(3, &mut Vec::new()));
        assert!(store.hu_at_linear(18).is_none());
    }
}
