//! Directory indexing and deterministic CT series ordering, independent of GUI.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::cancel::CancelFlag;
use crate::dicom::{self, HeaderMeta, LoadError};
use crate::source::FrameSource;

/// Tolerance for unit length and orthogonality of ImageOrientationPatient.
pub const ORIENTATION_TOLERANCE: f64 = 1e-4;
/// Absolute tolerance for PixelSpacing [mm] and orientation compatibility.
pub const PIXEL_SPACING_TOLERANCE_MM: f64 = 1e-4;

/// Short user-facing error when a directory has no usable CT series.
pub const NO_SERIES_MESSAGE: &str = "Нет доступных серий";

/// One frame reference stored in the index; pixel data is never kept here.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameRef {
    pub path: PathBuf,
    pub source: FrameSource,
    pub sop_instance_uid: String,
    /// DICOM InstanceNumber (0020,0013) for display only. Never used for
    /// ordering, duplicate resolution or measurement identity.
    pub instance_number: Option<i64>,
    /// Projection used for deterministic 2D sorting only; slice geometry
    /// recomputes depth from the actual `position` along the frame normal.
    pub projection_mm: f64,
    /// Actual `ImagePositionPatient` in patient LPS. The slice model uses it
    /// for depth/lateral offsets and plane origin instead of `Im` or
    /// `SliceThickness`.
    pub position: [f64; 3],
    /// Actual `ImageOrientationPatient` (column then row direction cosines).
    pub orientation: [f64; 6],
    /// Actual DICOM `[row_spacing, column_spacing]` in millimetres.
    pub pixel_spacing: [f64; 2],
    pub rows: usize,
    pub columns: usize,
}

impl FrameRef {
    pub fn file(
        path: impl Into<PathBuf>,
        sop_instance_uid: impl Into<String>,
        projection_mm: f64,
    ) -> Self {
        let path = path.into();
        Self {
            source: FrameSource::File(path.clone()),
            path,
            sop_instance_uid: sop_instance_uid.into(),
            instance_number: None,
            projection_mm,
            position: [0.0, 0.0, projection_mm],
            orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            pixel_spacing: [1.0, 1.0],
            rows: 0,
            columns: 0,
        }
    }
}

/// StudyDate (0008,0020) summary across the final series frames.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum StudyDate {
    /// No final frame declared a valid date.
    #[default]
    Missing,
    /// Valid frame dates agree on this YYYYMMDD value.
    Date(String),
    /// Frames declared different valid dates; no date is guessed.
    Conflicting,
}

/// SliceThickness (0018,0050) summary across the final series frames.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SliceThickness {
    /// No final frame declared a valid positive thickness.
    #[default]
    Missing,
    /// Every final frame declared the same positive thickness in millimetres.
    Uniform(f64),
    /// Frames disagree or only some frames declared a thickness.
    Varying,
}

/// One compatible series with frames ordered along its slice normal.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Series {
    pub study_instance_uid: String,
    pub series_instance_uid: String,
    pub series_number: Option<i64>,
    /// StudyDate summary; a display hint and never part of the series identity.
    pub study_date: StudyDate,
    pub series_stamp: Option<String>,
    /// SeriesDescription or explicitly labelled ProtocolName fallback.
    pub series_description: Option<String>,
    /// SliceThickness summary for display only. Never used for geometry,
    /// slice ordering or MPR.
    pub slice_thickness: SliceThickness,
    pub frames: Vec<FrameRef>,
}

impl Series {
    /// Append only metadata from the series whose pixels are displayed.
    pub fn with_info(&self, mut prefix: String) -> String {
        for text in [&self.series_stamp, &self.series_description]
            .into_iter()
            .flatten()
        {
            prefix.push_str(" · ");
            prefix.push_str(text);
        }
        prefix
    }

    /// Number of images in the final series after duplicate and geometry filtering.
    pub fn image_count(&self) -> usize {
        self.frames.len()
    }
}

/// Result of indexing a directory. `skipped` counts files not represented by
/// any shown frame (unreadable, non-DICOM, DICOMDIR, unsupported, corrupt,
/// duplicate SOP, or a geometry outlier rejected from its series).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Catalog {
    pub series: Vec<Series>,
    pub skipped: usize,
    /// Number of distinct sources requested for this catalog. Single-path
    /// opens report one; direct unit-test builders may leave it zero.
    pub sources_total: usize,
    /// Sources that could not be opened at all. Partial failures keep all
    /// usable series and expose the failed source count separately.
    pub sources_failed: usize,
}

impl Catalog {
    pub fn is_empty(&self) -> bool {
        self.series.is_empty()
    }

    pub fn frame_count(&self) -> usize {
        self.series.iter().map(|series| series.frames.len()).sum()
    }

    pub fn has_partial_failure(&self) -> bool {
        self.sources_failed > 0 && self.sources_failed < self.sources_total
    }
}

/// Unit normal of the image plane: normalize(IOP[0..3] x IOP[3..6]).
pub fn normal_from_orientation(orientation: [f64; 6]) -> Option<[f64; 3]> {
    if !orientation.iter().all(|value| value.is_finite()) {
        return None;
    }
    let row = [orientation[0], orientation[1], orientation[2]];
    let column = [orientation[3], orientation[4], orientation[5]];
    let row_norm = dot(row, row).sqrt();
    let column_norm = dot(column, column).sqrt();
    if !row_norm.is_finite()
        || !column_norm.is_finite()
        || (row_norm - 1.0).abs() > ORIENTATION_TOLERANCE
        || (column_norm - 1.0).abs() > ORIENTATION_TOLERANCE
        || dot(row, column).abs() > ORIENTATION_TOLERANCE
    {
        return None;
    }

    let cross = [
        row[1] * column[2] - row[2] * column[1],
        row[2] * column[0] - row[0] * column[2],
        row[0] * column[1] - row[1] * column[0],
    ];
    let norm = dot(cross, cross).sqrt();
    if !norm.is_finite() || norm <= ORIENTATION_TOLERANCE {
        return None;
    }
    Some([cross[0] / norm, cross[1] / norm, cross[2] / norm])
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit(vector: [f64; 3]) -> Option<[f64; 3]> {
    let length = dot(vector, vector).sqrt();
    if !length.is_finite() || !(length > 0.0) {
        return None;
    }
    Some([vector[0] / length, vector[1] / length, vector[2] / length])
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Orthonormal image-plane axes from DICOM IOP: unit column direction
/// (increasing column index), row direction orthogonalized against it, and
/// normal `column x row`. IOP is validated by `normal_from_orientation`;
/// Gram-Schmidt only resolves rounding-level non-orthogonality allowed by
/// `ORIENTATION_TOLERANCE`, so MPR, slice positions and sampling share one
/// exact right-handed triad instead of slightly non-orthogonal raw cosines.
pub fn frame_axes(orientation: [f64; 6]) -> Option<([f64; 3], [f64; 3], [f64; 3])> {
    normal_from_orientation(orientation)?;
    let column = unit([orientation[0], orientation[1], orientation[2]])?;
    let raw_row = unit([orientation[3], orientation[4], orientation[5]])?;
    let along = dot(raw_row, column);
    let row = unit([
        raw_row[0] - column[0] * along,
        raw_row[1] - column[1] * along,
        raw_row[2] - column[2] * along,
    ])?;
    let normal = unit(cross(column, row))?;
    Some((column, row, normal))
}

fn orientations_compatible(a: [f64; 6], b: [f64; 6]) -> bool {
    a.iter()
        .zip(b.iter())
        .all(|(x, y)| (x - y).abs() <= ORIENTATION_TOLERANCE)
}

fn spacing_compatible(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() <= PIXEL_SPACING_TOLERANCE_MM
        && (a[1] - b[1]).abs() <= PIXEL_SPACING_TOLERANCE_MM
}

fn geometry_compatible(first: &HeaderMeta, other: &HeaderMeta) -> bool {
    first.frame_of_reference_uid == other.frame_of_reference_uid
        && first.rows == other.rows
        && first.columns == other.columns
        && spacing_compatible(first.pixel_spacing, other.pixel_spacing)
        && orientations_compatible(first.orientation, other.orientation)
}

/// Build a deterministic catalog from parsed headers. Input order does not
/// matter: paths are sorted before duplicate resolution and geometry checks.
#[cfg(test)]
fn build_catalog(candidates: Vec<(PathBuf, HeaderMeta)>, skipped: usize) -> Catalog {
    let candidates = candidates
        .into_iter()
        .map(|(path, header)| (path.clone(), FrameSource::File(path), header))
        .collect();
    build_catalog_with_sources(candidates, skipped)
}

/// Build a deterministic catalog when each frame keeps its original source
/// (an ordinary file or a ZIP entry).
pub(crate) fn build_catalog_with_sources(
    mut candidates: Vec<(PathBuf, FrameSource, HeaderMeta)>,
    mut skipped: usize,
) -> Catalog {
    // Source key first keeps duplicate resolution and frame order stable
    // across folders and archives regardless of discovery order, while the
    // path tie-breaker preserves the historical single-source ordering.
    candidates.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

    let mut groups: BTreeMap<(String, String), Vec<(PathBuf, FrameSource, HeaderMeta)>> =
        BTreeMap::new();
    for (path, source, header) in candidates {
        groups
            .entry((
                header.study_instance_uid.clone(),
                header.series_instance_uid.clone(),
            ))
            .or_default()
            .push((path, source, header));
    }

    let mut series_list = Vec::new();
    for ((study_uid, series_uid), group) in groups {
        // Duplicate SOPInstanceUID in one series keeps the lexicographically
        // first path and does not add a second frame. Incompatible geometry
        // splits a series into clusters: the largest compatible subset stays
        // visible and only outlier frames are counted as skipped.
        let mut seen_sop = BTreeSet::new();
        let mut frames: Vec<(PathBuf, FrameSource, HeaderMeta)> = Vec::new();
        for (path, source, header) in group {
            if seen_sop.insert(header.sop_instance_uid.clone()) {
                frames.push((path, source, header));
            } else {
                skipped += 1;
            }
        }
        if frames.is_empty() {
            continue;
        }

        let mut clusters: Vec<Vec<(PathBuf, FrameSource, HeaderMeta)>> = Vec::new();
        for frame in frames {
            if normal_from_orientation(frame.2.orientation).is_none() {
                skipped += 1;
                continue;
            }
            match clusters
                .iter_mut()
                .find(|cluster| geometry_compatible(&cluster[0].2, &frame.2))
            {
                Some(cluster) => cluster.push(frame),
                None => clusters.push(vec![frame]),
            }
        }
        if clusters.is_empty() {
            continue;
        }
        let mut selected = 0usize;
        for index in 1..clusters.len() {
            if clusters[index].len() > clusters[selected].len() {
                selected = index;
            }
        }
        for (index, cluster) in clusters.iter().enumerate() {
            if index != selected {
                skipped += cluster.len();
            }
        }
        let frames = std::mem::take(&mut clusters[selected]);

        let first = &frames[0].2;
        let Some(normal) = normal_from_orientation(first.orientation) else {
            skipped += frames.len();
            continue;
        };
        if !normal.iter().all(|value| value.is_finite()) {
            skipped += frames.len();
            continue;
        }

        let mut projected = Vec::with_capacity(frames.len());
        for (path, source, header) in frames {
            let projection = dot(header.position, normal);
            if !projection.is_finite() {
                skipped += 1;
                continue;
            }
            projected.push((projection, path, source, header));
        }
        if projected.is_empty() {
            continue;
        }

        let series_number = projected
            .iter()
            .filter_map(|(_, _, _, header)| header.series_number)
            .min();

        projected.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then_with(|| a.3.sop_instance_uid.cmp(&b.3.sop_instance_uid))
        });

        let total_frames = projected.len();
        let mut date: Option<&str> = None;
        let mut conflicting_date = false;
        let mut stamp = None;
        let mut conflicting_stamp = false;
        let mut thickness_first: Option<f64> = None;
        let mut thickness_equal = true;
        let mut thickness_count = 0usize;
        let mut descriptions: BTreeMap<&str, usize> = BTreeMap::new();
        let mut protocol = None;
        let mut conflicting_protocol = false;
        for (_, _, _, header) in &projected {
            if let Some(value) = header.study_date.as_deref() {
                match date {
                    None => date = Some(value),
                    Some(existing) if existing != value => conflicting_date = true,
                    Some(_) => {}
                }
            }
            if let Some(value) = header.series_stamp.as_deref() {
                conflicting_stamp |= stamp.is_some_and(|previous| previous != value);
                stamp = Some(value);
            }
            if let Some(value) = header.slice_thickness_mm {
                thickness_count += 1;
                match thickness_first {
                    None => thickness_first = Some(value),
                    Some(first) if first != value => thickness_equal = false,
                    Some(_) => {}
                }
            }
            if let Some(value) = header.series_description.as_deref() {
                *descriptions.entry(value).or_insert(0) += 1;
            }
            if let Some(name) = header.protocol_name.as_deref() {
                conflicting_protocol |= protocol.is_some_and(|previous| previous != name);
                protocol = Some(name);
            }
        }
        let series_stamp = stamp.filter(|_| !conflicting_stamp).map(str::to_owned);
        let study_date = if conflicting_date {
            StudyDate::Conflicting
        } else {
            match date {
                Some(value) => StudyDate::Date(value.to_string()),
                None => StudyDate::Missing,
            }
        };
        let slice_thickness = match thickness_first {
            None => SliceThickness::Missing,
            Some(first) if thickness_count == total_frames && thickness_equal => {
                SliceThickness::Uniform(first)
            }
            Some(_) => SliceThickness::Varying,
        };
        let mut best_description: Option<(&str, usize)> = None;
        for (value, count) in descriptions {
            if best_description.map_or(true, |(_, best_count)| count > best_count) {
                best_description = Some((value, count));
            }
        }
        let series_description = best_description
            .map(|(value, _)| value.to_string())
            .or_else(|| {
                protocol
                    .filter(|_| !conflicting_protocol)
                    .map(|name| format!("Протокол: {name}"))
            });

        let frames = projected
            .into_iter()
            .map(|(projection, path, source, header)| FrameRef {
                path,
                source,
                sop_instance_uid: header.sop_instance_uid,
                instance_number: header.instance_number,
                projection_mm: projection,
                position: header.position,
                orientation: header.orientation,
                pixel_spacing: header.pixel_spacing,
                rows: header.rows,
                columns: header.columns,
            })
            .collect();

        series_list.push(Series {
            study_instance_uid: study_uid,
            series_instance_uid: series_uid,
            series_number,
            study_date,
            series_stamp,
            series_description,
            slice_thickness,
            frames,
        });
    }

    series_list.sort_by(|a, b| {
        a.study_instance_uid
            .cmp(&b.study_instance_uid)
            .then_with(|| match (a.series_number, b.series_number) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            .then_with(|| a.series_instance_uid.cmp(&b.series_instance_uid))
    });

    Catalog {
        series: series_list,
        skipped,
        sources_total: 0,
        sources_failed: 0,
    }
}

fn walk_entries_cancellable(
    entries: std::fs::ReadDir,
    out: &mut Vec<PathBuf>,
    cancelled: &dyn Fn() -> bool,
) -> bool {
    if cancelled() {
        return false;
    }
    let mut paths = Vec::new();
    for entry in entries {
        if cancelled() {
            return false;
        }
        if let Ok(entry) = entry {
            paths.push(entry.path());
        }
    }
    paths.sort();
    for path in paths {
        if cancelled() {
            return false;
        }
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            if cancelled() {
                return false;
            }
            if let Ok(entries) = std::fs::read_dir(&path) {
                if !walk_entries_cancellable(entries, out, cancelled) {
                    return false;
                }
            }
        } else if file_type.is_file() {
            out.push(path);
        }
    }
    true
}

pub(crate) fn collect_files_with(
    root: &Path,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<Vec<PathBuf>>, LoadError> {
    if cancelled() {
        return Ok(None);
    }
    let metadata = std::fs::metadata(root).map_err(|_| LoadError::Io)?;
    if !metadata.is_dir() {
        return Err(LoadError::Io);
    }
    let entries = std::fs::read_dir(root).map_err(|_| LoadError::Io)?;
    let mut files = Vec::new();
    if !walk_entries_cancellable(entries, &mut files, cancelled) {
        return Ok(None);
    }
    if cancelled() {
        return Ok(None);
    }
    files.sort();
    if cancelled() {
        return Ok(None);
    }
    Ok(Some(files))
}

#[cfg(test)]
fn collect_files(root: &Path) -> Result<Vec<PathBuf>, LoadError> {
    collect_files_with(root, &|| false)?.ok_or(LoadError::Io)
}

/// Index arbitrary candidates using the supplied reader. Kept generic so
/// folders and ZIP archives share grouping, geometry and skip policy.
pub(crate) fn index_candidates_with_cancellable<T, F>(
    items: &[T],
    mut read: F,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<Catalog>, LoadError>
where
    F: FnMut(&T) -> Result<(PathBuf, FrameSource, HeaderMeta), LoadError>,
{
    let mut candidates = Vec::with_capacity(items.len());
    let mut skipped = 0usize;
    for item in items {
        if cancelled() {
            return Ok(None);
        }
        match read(item) {
            Ok(candidate) => {
                if cancelled() {
                    return Ok(None);
                }
                candidates.push(candidate);
            }
            Err(_) => skipped += 1,
        }
    }
    if cancelled() {
        return Ok(None);
    }
    Ok(Some(build_catalog_with_sources(candidates, skipped)))
}

/// Index files using the supplied header reader. Kept separate so tests can
/// count header calls and prove no frame decoding is performed.
#[cfg(test)]
fn index_files_with_cancellable<F>(
    files: &[PathBuf],
    mut read_header: F,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<Catalog>, LoadError>
where
    F: FnMut(&Path) -> Result<HeaderMeta, LoadError>,
{
    index_candidates_with_cancellable(
        files,
        |path| {
            read_header(path).map(|header| (path.clone(), FrameSource::File(path.clone()), header))
        },
        cancelled,
    )
}

#[cfg(test)]
fn index_files_with<F>(files: &[PathBuf], read_header: F) -> Catalog
where
    F: FnMut(&Path) -> Result<HeaderMeta, LoadError>,
{
    index_files_with_cancellable(files, read_header, &|| false)
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// Recursively index regular files in a directory without following symlinks,
/// reporting the number of files once discovered and one callback per file
/// after its header was processed (including skipped files). Files are read
/// only up to (excluding) PixelData. Returns `Ok(None)` when cancelled before
/// publication.
pub fn index_directory_with_progress<F, G>(
    root: &Path,
    cancel: &CancelFlag,
    on_total: F,
    mut on_file: G,
) -> Result<Option<Catalog>, LoadError>
where
    F: FnOnce(usize),
    G: FnMut(),
{
    let cancelled = || cancel.is_cancelled();
    let Some(files) = collect_files_with(root, &cancelled)? else {
        return Ok(None);
    };
    on_total(files.len());
    let catalog = index_candidates_with_cancellable(
        &files,
        |path| {
            let header = dicom::load_header(path);
            on_file();
            header.map(|header| (path.clone(), FrameSource::File(path.clone()), header))
        },
        &cancelled,
    )?;
    Ok(catalog.map(|mut catalog| {
        catalog.sources_total = 1;
        catalog
    }))
}

/// Recursively index regular files in a directory without following symlinks.
/// Files are read only up to (excluding) PixelData. Returns `Ok(None)` when
/// cancelled before publication.
pub fn index_directory_with(
    root: &Path,
    cancel: &CancelFlag,
) -> Result<Option<Catalog>, LoadError> {
    index_directory_with_progress(root, cancel, |_| {}, || {})
}

/// Non-cancellable wrapper kept for existing callers and tests.
pub fn index_directory(root: &Path) -> Result<Catalog, LoadError> {
    let cancel = CancelFlag::new();
    index_directory_with(root, &cancel)?.ok_or(LoadError::Io)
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
                std::env::temp_dir().join(format!("kddv-native-{tag}-{}-{id}", std::process::id()));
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

    fn header(sop: &str, position: [f64; 3]) -> HeaderMeta {
        HeaderMeta {
            sop_instance_uid: sop.to_string(),
            study_instance_uid: "study.1".to_string(),
            series_instance_uid: "series.1".to_string(),
            frame_of_reference_uid: Some("for.1".to_string()),
            series_number: Some(1),
            study_date: None,
            series_stamp: None,
            series_description: None,
            protocol_name: None,
            slice_thickness_mm: None,
            instance_number: None,
            rows: 2,
            columns: 2,
            pixel_spacing: [1.0, 1.0],
            orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            position,
        }
    }

    fn candidate(sop: &str, position: [f64; 3]) -> (PathBuf, HeaderMeta) {
        (PathBuf::from(format!("{sop}.dcm")), header(sop, position))
    }

    fn order(catalog: &Catalog, series_index: usize) -> Vec<&str> {
        catalog.series[series_index]
            .frames
            .iter()
            .map(|frame| frame.sop_instance_uid.as_str())
            .collect()
    }

    #[test]
    fn normal_is_unit_and_matches_both_fixture_orientations() {
        let superior = normal_from_orientation([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]).unwrap();
        assert!((superior[0]).abs() < 1e-12);
        assert!((superior[1]).abs() < 1e-12);
        assert!((superior[2] - 1.0).abs() < 1e-12);

        let inferior = normal_from_orientation([0.0, 1.0, 0.0, 0.8, 0.0, 0.6]).unwrap();
        assert!((inferior[0] - 0.6).abs() < 1e-12);
        assert!(inferior[1].abs() < 1e-12);
        assert!((inferior[2] + 0.8).abs() < 1e-12);
    }

    #[test]
    fn frame_axes_orthonormalizes_accepted_iop_rounding() {
        let orientation = [0.999391, -0.034369, 0.00606, 0.034899, 0.984208, -0.173542];
        let raw_column = [orientation[0], orientation[1], orientation[2]];
        let raw_row = [orientation[3], orientation[4], orientation[5]];
        assert!(dot(raw_column, raw_row).abs() > 1e-7);
        let expected_normal = normal_from_orientation(orientation).expect("valid IOP");
        let (column, row, normal) = frame_axes(orientation).expect("axes");
        for axis in [column, row, normal] {
            assert!((dot(axis, axis).sqrt() - 1.0).abs() < 1e-15);
        }
        assert!(dot(column, row).abs() < 1e-15);
        assert!(dot(column, normal).abs() < 1e-15);
        assert!(dot(row, normal).abs() < 1e-15);
        assert!(dot(cross(column, row), normal) > 1.0 - 1e-15);
        for axis in 0..3 {
            assert!((normal[axis] - expected_normal[axis]).abs() < 1e-12);
        }
    }

    #[test]
    fn rejects_non_unit_non_orthogonal_and_non_finite_orientation() {
        assert!(normal_from_orientation([2.0, 0.0, 0.0, 0.0, 1.0, 0.0]).is_none());
        assert!(normal_from_orientation([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]).is_none());
        assert!(normal_from_orientation([1.0, 0.0, 0.0, 0.0, 0.0, 0.0]).is_none());
        assert!(normal_from_orientation([f64::NAN, 0.0, 0.0, 0.0, 1.0, 0.0]).is_none());
    }

    #[test]
    fn sorts_along_normal_not_z_and_shuffled_paths() {
        let candidates = vec![
            candidate("frame.03", [0.0, 0.0, 3.0]),
            candidate("frame.01", [0.0, 0.0, 1.0]),
            candidate("frame.02", [0.0, 0.0, 2.0]),
        ];
        let catalog = build_catalog(candidates, 0);
        assert_eq!(catalog.series.len(), 1);
        assert_eq!(order(&catalog, 0), vec!["frame.01", "frame.02", "frame.03"]);
        let projections: Vec<f64> = catalog.series[0]
            .frames
            .iter()
            .map(|frame| frame.projection_mm)
            .collect();
        assert_eq!(projections, vec![1.0, 2.0, 3.0]);
    }

    #[test]
    fn inferior_orientation_reverses_slice_order() {
        let mut parts = Vec::new();
        for instance in (1..=4).rev() {
            let mut h = header(
                &format!("sop.{instance}"),
                [5.0 - 0.75 * f64::from(instance), -11.0, f64::from(instance)],
            );
            h.orientation = [0.0, 1.0, 0.0, 0.8, 0.0, 0.6];
            parts.push((PathBuf::from(format!("ct-{instance:03}.dcm")), h));
        }
        let catalog = build_catalog(parts, 0);
        assert_eq!(order(&catalog, 0), vec!["sop.4", "sop.3", "sop.2", "sop.1"]);
    }

    #[test]
    fn oblique_series_orders_by_projection_not_z() {
        let mut a = header("sop.a", [0.0, 0.0, 10.0]);
        let mut b = header("sop.b", [2.0, 0.0, 0.0]);
        let mut c = header("sop.c", [0.0, -3.0, 5.0]);
        let iop = [0.6, 0.8, 0.0, 0.0, 0.0, 1.0];
        a.orientation = iop;
        b.orientation = iop;
        c.orientation = iop;
        let catalog = build_catalog(
            vec![
                (PathBuf::from("c.dcm"), c),
                (PathBuf::from("a.dcm"), a),
                (PathBuf::from("b.dcm"), b),
            ],
            0,
        );
        assert_eq!(order(&catalog, 0), vec!["sop.a", "sop.b", "sop.c"]);
        let projections: Vec<f64> = catalog.series[0]
            .frames
            .iter()
            .map(|frame| frame.projection_mm)
            .collect();
        assert!((projections[0] - 0.0).abs() < 1e-12);
        assert!((projections[1] - 1.6).abs() < 1e-12);
        assert!((projections[2] - 1.8).abs() < 1e-12);
    }

    #[test]
    fn groups_by_study_and_series_uid_not_names_or_numbers() {
        let mut a = header("sop.a", [0.0, 0.0, 0.0]);
        a.study_instance_uid = "study.2".to_string();
        a.series_instance_uid = "series.a".to_string();
        a.series_number = Some(7);
        let mut b = header("sop.b", [0.0, 0.0, 1.0]);
        b.study_instance_uid = "study.1".to_string();
        b.series_instance_uid = "series.b".to_string();
        b.series_number = Some(7);
        let mut c = header("sop.c", [0.0, 0.0, 0.5]);
        c.study_instance_uid = "study.1".to_string();
        c.series_instance_uid = "series.a".to_string();
        c.series_number = Some(7);
        let catalog = build_catalog(
            vec![
                (PathBuf::from("z.dcm"), a),
                (PathBuf::from("x.dcm"), b),
                (PathBuf::from("y.dcm"), c),
            ],
            0,
        );
        assert_eq!(catalog.series.len(), 3);
        let keys: Vec<(&str, &str)> = catalog
            .series
            .iter()
            .map(|s| {
                (
                    s.study_instance_uid.as_str(),
                    s.series_instance_uid.as_str(),
                )
            })
            .collect();
        assert_eq!(
            keys,
            vec![
                ("study.1", "series.a"),
                ("study.1", "series.b"),
                ("study.2", "series.a"),
            ]
        );
    }

    #[test]
    fn series_order_is_study_then_numeric_number_missing_last_then_uid() {
        let make = |sop: &str, study: &str, series: &str, number: Option<i64>| {
            let mut h = header(sop, [0.0, 0.0, 0.0]);
            h.study_instance_uid = study.to_string();
            h.series_instance_uid = series.to_string();
            h.series_number = number;
            (PathBuf::from(format!("{sop}.dcm")), h)
        };
        let catalog = build_catalog(
            vec![
                make("1", "study.b", "series.1", Some(1)),
                make("2", "study.a", "series.none", None),
                make("3", "study.a", "series.20", Some(20)),
                make("4", "study.a", "series.2b", Some(2)),
                make("5", "study.a", "series.2a", Some(2)),
                make("6", "study.a", "series.1", Some(1)),
            ],
            0,
        );
        let ids: Vec<(&str, &str)> = catalog
            .series
            .iter()
            .map(|s| {
                (
                    s.study_instance_uid.as_str(),
                    s.series_instance_uid.as_str(),
                )
            })
            .collect();
        assert_eq!(
            ids,
            vec![
                ("study.a", "series.1"),
                ("study.a", "series.2a"),
                ("study.a", "series.2b"),
                ("study.a", "series.20"),
                ("study.a", "series.none"),
                ("study.b", "series.1"),
            ]
        );
    }

    #[test]
    fn duplicate_sop_in_series_keeps_one_deterministic_frame() {
        let mut first = header("dup", [0.0, 0.0, 2.0]);
        first.study_instance_uid = "study.1".to_string();
        let mut second = header("dup", [0.0, 0.0, 1.0]);
        second.study_instance_uid = "study.1".to_string();
        let catalog = build_catalog(
            vec![
                (PathBuf::from("b.dcm"), first),
                (PathBuf::from("a.dcm"), second),
            ],
            0,
        );
        assert_eq!(catalog.series.len(), 1);
        assert_eq!(catalog.series[0].frames.len(), 1);
        assert_eq!(catalog.series[0].frames[0].path, PathBuf::from("a.dcm"));
        assert_eq!(catalog.skipped, 1);
    }

    #[test]
    fn duplicate_sop_across_different_series_is_not_removed() {
        let mut a = header("same-sop", [0.0, 0.0, 0.0]);
        a.series_instance_uid = "series.1".to_string();
        a.series_number = Some(1);
        let mut b = header("same-sop", [0.0, 0.0, 0.0]);
        b.series_instance_uid = "series.2".to_string();
        b.series_number = Some(2);
        let catalog = build_catalog(
            vec![(PathBuf::from("a.dcm"), a), (PathBuf::from("b.dcm"), b)],
            0,
        );
        assert_eq!(catalog.series.len(), 2);
        assert_eq!(catalog.frame_count(), 2);
        assert_eq!(catalog.skipped, 0);
    }

    #[test]
    fn equal_positions_are_kept_and_tie_broken_by_sop_uid() {
        let catalog = build_catalog(
            vec![
                candidate("sop.b", [0.0, 0.0, 1.0]),
                candidate("sop.a", [0.0, 0.0, 1.0]),
            ],
            0,
        );
        assert_eq!(order(&catalog, 0), vec!["sop.a", "sop.b"]);
    }

    #[test]
    fn incompatible_geometry_keeps_compatible_frames_instead_of_whole_group() {
        let mut valid = header("ok", [0.0, 0.0, 0.0]);
        valid.series_instance_uid = "series.ok".to_string();
        let make_pair = |alter: &dyn Fn(&mut HeaderMeta)| {
            let mut a = header("bad.a", [0.0, 0.0, 0.0]);
            a.series_instance_uid = "series.bad".to_string();
            let mut b = header("bad.b", [0.0, 0.0, 1.0]);
            b.series_instance_uid = "series.bad".to_string();
            alter(&mut b);
            vec![
                (PathBuf::from("bad-a.dcm"), a),
                (PathBuf::from("bad-b.dcm"), b),
                (PathBuf::from("ok.dcm"), valid.clone()),
            ]
        };

        for (tag, alter) in [
            (
                "frame of reference",
                Box::new(|h: &mut HeaderMeta| h.frame_of_reference_uid = Some("for.other".into()))
                    as Box<dyn Fn(&mut HeaderMeta)>,
            ),
            (
                "rows",
                Box::new(|h: &mut HeaderMeta| h.rows = 3) as Box<dyn Fn(&mut HeaderMeta)>,
            ),
            (
                "columns",
                Box::new(|h: &mut HeaderMeta| h.columns = 3) as Box<dyn Fn(&mut HeaderMeta)>,
            ),
            (
                "pixel spacing",
                Box::new(|h: &mut HeaderMeta| h.pixel_spacing = [1.0, 1.01])
                    as Box<dyn Fn(&mut HeaderMeta)>,
            ),
            (
                "orientation",
                Box::new(|h: &mut HeaderMeta| h.orientation = [0.0, 1.0, 0.0, -1.0, 0.0, 0.0])
                    as Box<dyn Fn(&mut HeaderMeta)>,
            ),
            (
                "missing frame of reference",
                Box::new(|h: &mut HeaderMeta| h.frame_of_reference_uid = None)
                    as Box<dyn Fn(&mut HeaderMeta)>,
            ),
        ] {
            let catalog = build_catalog(make_pair(&*alter), 0);
            assert_eq!(catalog.series.len(), 2, "case: {tag}");
            let bad = catalog
                .series
                .iter()
                .find(|series| series.series_instance_uid == "series.bad")
                .expect("incompatible series should keep its compatible frame");
            assert_eq!(bad.frames.len(), 1, "case: {tag}");
            assert_eq!(
                bad.frames[0].path,
                PathBuf::from("bad-a.dcm"),
                "case: {tag}"
            );
            let ok = catalog
                .series
                .iter()
                .find(|series| series.series_instance_uid == "series.ok");
            assert!(ok.is_some(), "case: {tag}");
            assert_eq!(catalog.skipped, 1, "case: {tag}");
        }
    }

    #[test]
    fn incompatible_geometry_keeps_the_largest_compatible_subset() {
        let mut bad = header("bad", [0.0, 0.0, 2.0]);
        bad.series_instance_uid = "series.mixed".to_string();
        bad.pixel_spacing = [1.0, 1.01];
        let mut a = header("sop.a", [0.0, 0.0, 0.0]);
        a.series_instance_uid = "series.mixed".to_string();
        let mut b = header("sop.b", [0.0, 0.0, 1.0]);
        b.series_instance_uid = "series.mixed".to_string();
        let catalog = build_catalog(
            vec![
                (PathBuf::from("0-bad.dcm"), bad),
                (PathBuf::from("a.dcm"), a),
                (PathBuf::from("b.dcm"), b),
            ],
            0,
        );
        assert_eq!(catalog.series.len(), 1);
        assert_eq!(order(&catalog, 0), vec!["sop.a", "sop.b"]);
        assert_eq!(catalog.skipped, 1);
    }

    #[test]
    fn geometry_within_tolerance_is_accepted_but_invalid_orientation_is_skipped() {
        let a = header("sop.a", [0.0, 0.0, 0.0]);
        let mut b = header("sop.b", [0.0, 0.0, 1.0]);
        b.pixel_spacing = [1.0 + 5e-5, 1.0 - 5e-5];
        b.orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 5e-5];
        let catalog = build_catalog(
            vec![(PathBuf::from("a.dcm"), a), (PathBuf::from("b.dcm"), b)],
            0,
        );
        assert_eq!(catalog.frame_count(), 2);
        assert_eq!(catalog.skipped, 0);

        let mut bad = header("sop.bad", [0.0, 0.0, 1.0]);
        bad.series_instance_uid = "series.bad".to_string();
        bad.orientation = [2.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let catalog = build_catalog(vec![(PathBuf::from("bad.dcm"), bad)], 0);
        assert!(catalog.series.is_empty());
        assert_eq!(catalog.skipped, 1);
    }

    #[test]
    fn n11g_catalog_keeps_shifted_and_variable_series_for_2d_order() {
        let mut a = header("shift.a", [0.0, 0.0, 0.0]);
        let mut b = header("shift.b", [0.7, 0.0, 2.5]);
        let mut c = header("shift.c", [1.1, 0.2, 7.0]);
        for frame in [&mut a, &mut b, &mut c] {
            frame.series_instance_uid = "series.shift".to_string();
        }
        let catalog = build_catalog(
            vec![
                (PathBuf::from("c.dcm"), c),
                (PathBuf::from("a.dcm"), a),
                (PathBuf::from("b.dcm"), b),
            ],
            0,
        );
        assert_eq!(catalog.skipped, 0);
        assert_eq!(catalog.series.len(), 1);
        assert_eq!(order(&catalog, 0), vec!["shift.a", "shift.b", "shift.c"]);
        let stack = crate::slice_geometry::SliceStack::from_series(&catalog.series[0]).unwrap();
        assert_eq!(
            stack.class,
            crate::slice_geometry::SliceStackClass::ParallelVariable
        );
    }

    #[test]
    fn missing_or_invalid_optional_number_does_not_break_group() {
        let mut a = header("sop.a", [0.0, 0.0, 0.0]);
        a.series_number = Some(5);
        let mut b = header("sop.b", [0.0, 0.0, 1.0]);
        b.series_number = None;
        let catalog = build_catalog(
            vec![(PathBuf::from("a.dcm"), a), (PathBuf::from("b.dcm"), b)],
            0,
        );
        assert_eq!(catalog.frame_count(), 2);
        assert_eq!(catalog.series[0].series_number, Some(5));
    }

    #[test]
    fn empty_catalog_is_explicit_and_preserves_skipped_count() {
        let catalog = build_catalog(Vec::new(), 3);
        assert!(catalog.is_empty());
        assert_eq!(catalog.frame_count(), 0);
        assert_eq!(catalog.skipped, 3);
        assert_eq!(NO_SERIES_MESSAGE, "Нет доступных серий");
    }

    #[test]
    fn walk_is_recursive_sorted_and_skips_symlinks() {
        let temp = TempDir::new("walk");
        let sub = temp.0.join("nested");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(temp.0.join("b.dcm"), b"x").unwrap();
        std::fs::write(temp.0.join("a.txt"), b"x").unwrap();
        std::fs::write(sub.join("c.dcm"), b"x").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(sub.join("c.dcm"), temp.0.join("link.dcm")).unwrap();
            std::os::unix::fs::symlink(&sub, temp.0.join("linkdir")).unwrap();
        }

        let files = collect_files(&temp.0).unwrap();
        let names: Vec<String> = files
            .iter()
            .map(|path| {
                path.strip_prefix(&temp.0)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(names, vec!["a.txt", "b.dcm", "nested/c.dcm"]);
    }

    #[test]
    fn index_reads_one_header_per_file_without_decoding_frames() {
        let temp = TempDir::new("stub");
        std::fs::create_dir_all(temp.0.join("sub")).unwrap();
        let paths = vec![
            temp.0.join("a.dcm"),
            temp.0.join("b.dcm"),
            temp.0.join("sub/c.dcm"),
        ];
        for path in &paths {
            std::fs::write(path, b"not decoded by the stub").unwrap();
        }
        let files = collect_files(&temp.0).unwrap();
        assert_eq!(files.len(), 3);

        let calls = AtomicUsize::new(0);
        let catalog = index_files_with(&files, |path| {
            let index = calls.fetch_add(1, Ordering::Relaxed);
            let mut h = header(&format!("sop.{index}"), [0.0, 0.0, index as f64]);
            // Make each file a different frame of the same series.
            h.sop_instance_uid = path.file_stem().unwrap().to_string_lossy().into_owned();
            Ok(h)
        });
        // The closure is the only file reader: the index never invokes the
        // full N03 decoder and never holds HU data.
        assert_eq!(calls.load(Ordering::Relaxed), 3);
        assert_eq!(catalog.series.len(), 1);
        assert_eq!(catalog.series[0].frames.len(), 3);
        assert_eq!(catalog.skipped, 0);
    }

    #[test]
    fn empty_directory_has_no_series() {
        let temp = TempDir::new("empty");
        let catalog = index_directory(&temp.0).unwrap();
        assert!(catalog.is_empty());
        assert_eq!(catalog.skipped, 0);
    }

    fn copy_reversed_names(source: &Path, dest: &Path) {
        std::fs::create_dir_all(dest).unwrap();
        let mut files: Vec<PathBuf> = std::fs::read_dir(source)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_file())
            .collect();
        files.sort();
        files.reverse();
        for (index, path) in files.iter().enumerate() {
            let target = dest.join(format!("shuffled-{index:03}.blob"));
            std::fs::copy(path, target).unwrap();
        }
    }

    #[test]
    #[ignore = "needs synthetic fixtures: set KDDV_N04_FIXTURES to the fixture root"]
    fn external_synthetic_fixtures_with_shuffled_names_keep_order() {
        let root = std::env::var_os("KDDV_N04_FIXTURES").expect("KDDV_N04_FIXTURES is not set");
        let root = PathBuf::from(root);
        let temp = TempDir::new("shuffled");
        for name in ["mpr-superior", "mpr-inferior", "two-series"] {
            let original = index_directory(&root.join(name)).expect("index original fixture");
            let shuffled_dir = temp.0.join(name);
            copy_reversed_names(&root.join(name), &shuffled_dir);
            let shuffled = index_directory(&shuffled_dir).expect("index shuffled fixture");
            assert_eq!(shuffled.skipped, 0, "fixture {name}");
            assert_eq!(
                shuffled.series.len(),
                original.series.len(),
                "fixture {name}"
            );
            for (a, b) in original.series.iter().zip(shuffled.series.iter()) {
                assert_eq!(a.series_instance_uid, b.series_instance_uid);
                assert_eq!(a.series_number, b.series_number);
                assert_eq!(a.frames.len(), b.frames.len());
                let a_sop: Vec<&str> = a
                    .frames
                    .iter()
                    .map(|frame| frame.sop_instance_uid.as_str())
                    .collect();
                let b_sop: Vec<&str> = b
                    .frames
                    .iter()
                    .map(|frame| frame.sop_instance_uid.as_str())
                    .collect();
                assert_eq!(a_sop, b_sop, "fixture {name}");
                let first = crate::dicom::load_path(&b.frames[0].path).unwrap();
                let original_first = crate::dicom::load_path(&a.frames[0].path).unwrap();
                assert_eq!(first.hu(), original_first.hu(), "fixture {name}");
                let last = crate::dicom::load_path(&b.frames[b.frames.len() - 1].path).unwrap();
                let original_last =
                    crate::dicom::load_path(&a.frames[a.frames.len() - 1].path).unwrap();
                assert_eq!(last.hu(), original_last.hu(), "fixture {name}");
            }
        }
    }

    #[test]
    #[ignore = "needs synthetic fixtures: set KDDV_N04_FIXTURES to the fixture root"]
    fn external_synthetic_fixtures_order_and_pixels() {
        use crate::dicom::load_path;
        use crate::session::Session;

        let root = std::env::var_os("KDDV_N04_FIXTURES").expect("KDDV_N04_FIXTURES is not set");
        let root = PathBuf::from(root);

        // Superior orientation: InstanceNumber 1 -> 64, HU -99 -> 216.
        let superior = index_directory(&root.join("mpr-superior")).expect("index mpr-superior");
        assert_eq!(superior.skipped, 0);
        assert_eq!(superior.series.len(), 1);
        let frames = &superior.series[0].frames;
        assert_eq!(frames.len(), 64);
        let mut superior_hu = Vec::new();
        for (index, frame) in frames.iter().enumerate() {
            let instance = index + 1;
            assert!(
                frame.sop_instance_uid.ends_with(&format!(".{instance}")),
                "unexpected SOP order at index {index}"
            );
            let image = load_path(&frame.path).expect("decode superior frame");
            assert_eq!(frame.instance_number, Some(instance as i64));
            assert_eq!(image.instance_number(), Some(instance as i64));
            superior_hu.push(image.hu()[0]);
            let expected = 5.0 * instance as f64 - 104.0;
            assert!((image.hu()[0] - expected).abs() < 1e-9);
        }
        assert_eq!(superior_hu.first(), Some(&-99.0));
        assert_eq!(superior_hu.last(), Some(&216.0));

        // Reverse orientation: InstanceNumber 64 -> 1, HU 216 -> -99.
        let inferior = index_directory(&root.join("mpr-inferior")).expect("index mpr-inferior");
        assert_eq!(inferior.skipped, 0);
        assert_eq!(inferior.series.len(), 1);
        let frames = &inferior.series[0].frames;
        assert_eq!(frames.len(), 64);
        let mut inferior_hu = Vec::new();
        for (index, frame) in frames.iter().enumerate() {
            let instance = 64 - index;
            assert!(
                frame.sop_instance_uid.ends_with(&format!(".{instance}")),
                "unexpected reverse SOP order at index {index}"
            );
            let image = load_path(&frame.path).expect("decode inferior frame");
            assert_eq!(frame.instance_number, Some(instance as i64));
            assert_eq!(image.instance_number(), Some(instance as i64));
            inferior_hu.push(image.hu()[0]);
            let expected = 5.0 * instance as f64 - 104.0;
            assert!((image.hu()[0] - expected).abs() < 1e-9);
        }
        assert_eq!(inferior_hu.first(), Some(&216.0));
        assert_eq!(inferior_hu.last(), Some(&-99.0));

        // Two series: 2 x 64, switching series changes frame identity even
        // though the synthetic pictures are identical.
        let two = index_directory(&root.join("two-series")).expect("index two-series");
        assert_eq!(two.skipped, 0);
        assert_eq!(two.series.len(), 2);
        assert_eq!(two.series[0].frames.len(), 64);
        assert_eq!(two.series[1].frames.len(), 64);
        assert_ne!(
            two.series[0].series_instance_uid,
            two.series[1].series_instance_uid
        );
        assert_ne!(
            two.series[0].frames[0].sop_instance_uid,
            two.series[1].frames[0].sop_instance_uid
        );
        assert_ne!(two.series[0].frames[0].path, two.series[1].frames[0].path);
        let first_pixels =
            load_path(&two.series[0].frames[0].path).expect("decode first series frame");
        let second_pixels =
            load_path(&two.series[1].frames[0].path).expect("decode second series frame");
        assert_eq!(first_pixels.hu(), second_pixels.hu());
        assert_eq!(first_pixels.hu()[0], -1000.0);

        let mut session = Session::new(two.clone());
        let first_request = session.sync().expect("initial request");
        assert_eq!(
            first_request.sop_instance_uid,
            two.series[0].frames[0].sop_instance_uid
        );
        assert!(session.navigate_series(1));
        let second_request = session.sync().expect("next series request");
        assert_eq!(
            second_request.sop_instance_uid,
            two.series[1].frames[0].sop_instance_uid
        );
        assert_ne!(
            first_request.sop_instance_uid,
            second_request.sop_instance_uid
        );

        // Mixed: readable CT is available, invalid file counted as skipped.
        let mixed = index_directory(&root.join("mixed")).expect("index mixed");
        assert_eq!(mixed.skipped, 1);
        assert_eq!(mixed.series.len(), 1);
        assert_eq!(mixed.series[0].frames.len(), 1);
        let mixed_image = load_path(&mixed.series[0].frames[0].path).expect("decode mixed frame");
        assert_eq!(mixed_image.hu()[0], -1000.0);

        // Invalid directory: explicit no-series catalog with skipped counter.
        let invalid = index_directory(&root.join("invalid")).expect("index invalid");
        assert!(invalid.is_empty());
        assert_eq!(invalid.skipped, 1);
        assert_eq!(NO_SERIES_MESSAGE, "Нет доступных серий");
    }

    #[test]
    fn progress_reports_total_and_counts_skipped_files() {
        let temp = TempDir::new("progress-skipped");
        for index in 0..3 {
            std::fs::write(temp.0.join(format!("bad-{index}.dcm")), b"not dicom").unwrap();
        }
        let cancel = CancelFlag::new();
        let mut total = None;
        let mut done = 0usize;
        let catalog = index_directory_with_progress(
            &temp.0,
            &cancel,
            |count| total = Some(count),
            || done += 1,
        )
        .unwrap()
        .unwrap();
        assert_eq!(total, Some(3));
        assert_eq!(done, 3, "skipped headers still count as processed");
        assert!(catalog.is_empty());
        assert_eq!(catalog.skipped, 3);
    }

    #[test]
    fn progress_empty_directory_sets_zero_total_and_no_file_callbacks() {
        let temp = TempDir::new("progress-empty");
        let cancel = CancelFlag::new();
        let mut total = None;
        let mut done = 0usize;
        let catalog = index_directory_with_progress(
            &temp.0,
            &cancel,
            |count| total = Some(count),
            || done += 1,
        )
        .unwrap()
        .unwrap();
        assert_eq!(total, Some(0));
        assert_eq!(done, 0);
        assert!(catalog.is_empty());
    }

    #[test]
    fn pre_cancelled_index_returns_none_without_touching_disk() {
        let cancel = CancelFlag::new();
        cancel.cancel();
        let result = index_directory_with(Path::new("/definitely/not/here"), &cancel);
        assert!(matches!(result, Ok(None)));
    }

    #[test]
    fn walk_stops_after_cancellation_check_count() {
        let temp = TempDir::new("walk-cancel");
        for index in 0..20 {
            std::fs::write(temp.0.join(format!("frame-{index:02}.dcm")), b"x").unwrap();
        }
        let checks = AtomicUsize::new(0);
        let result = collect_files_with(&temp.0, &|| checks.fetch_add(1, Ordering::Relaxed) >= 3);
        assert!(matches!(result, Ok(None)));
        assert_eq!(checks.load(Ordering::Relaxed), 4);
    }

    #[test]
    fn header_loop_stops_between_headers_when_cancelled() {
        let files: Vec<PathBuf> = (0..10)
            .map(|index| PathBuf::from(format!("frame-{index}.dcm")))
            .collect();
        let header_calls = AtomicUsize::new(0);
        let checks = AtomicUsize::new(0);
        let result = index_files_with_cancellable(
            &files,
            |path| {
                header_calls.fetch_add(1, Ordering::Relaxed);
                let index = header_calls.load(Ordering::Relaxed);
                let mut h = header(&format!("sop.{index}"), [0.0, 0.0, index as f64]);
                h.sop_instance_uid = path.to_string_lossy().into_owned();
                Ok(h)
            },
            &|| checks.fetch_add(1, Ordering::Relaxed) >= 3,
        );
        assert!(matches!(result, Ok(None)));
        let calls = header_calls.load(Ordering::Relaxed);
        assert_eq!(calls, 2, "must stop before reading the remaining headers");
        assert!(calls < files.len());
    }

    #[test]
    fn cancellation_before_publication_discards_completed_headers() {
        let files: Vec<PathBuf> = (0..4)
            .map(|index| PathBuf::from(format!("frame-{index}.dcm")))
            .collect();
        let cancel = CancelFlag::new();
        let flag = cancel.clone();
        let calls = AtomicUsize::new(0);
        let result = index_files_with_cancellable(
            &files,
            |path| {
                calls.fetch_add(1, Ordering::Relaxed);
                if calls.load(Ordering::Relaxed) == files.len() {
                    flag.cancel();
                }
                let index = calls.load(Ordering::Relaxed);
                let mut h = header(&format!("sop.{index}"), [0.0, 0.0, index as f64]);
                h.sop_instance_uid = path.to_string_lossy().into_owned();
                Ok(h)
            },
            &|| cancel.is_cancelled(),
        );
        assert!(matches!(result, Ok(None)));
        assert_eq!(calls.load(Ordering::Relaxed), files.len());
    }

    #[test]
    fn duplicate_and_missing_instance_numbers_do_not_affect_catalog_order_or_dedup() {
        let mut first = header("sop.a", [0.0, 0.0, 1.0]);
        first.instance_number = Some(7);
        let mut second = header("sop.b", [0.0, 0.0, 2.0]);
        second.instance_number = Some(7);
        let mut third = header("sop.c", [0.0, 0.0, 3.0]);
        third.instance_number = None;
        let catalog = build_catalog(
            vec![
                (PathBuf::from("c.dcm"), third),
                (PathBuf::from("b.dcm"), second),
                (PathBuf::from("a.dcm"), first),
            ],
            0,
        );
        assert_eq!(catalog.series[0].frames.len(), 3);
        assert_eq!(
            catalog.series[0]
                .frames
                .iter()
                .map(|frame| frame.sop_instance_uid.as_str())
                .collect::<Vec<_>>(),
            vec!["sop.a", "sop.b", "sop.c"]
        );
        assert_eq!(
            catalog.series[0]
                .frames
                .iter()
                .map(|frame| frame.instance_number)
                .collect::<Vec<_>>(),
            vec![Some(7), Some(7), None]
        );
    }

    #[test]
    fn protocol_is_only_a_fallback_for_the_whole_series() {
        let mut a = header("sop.a", [0.0, 0.0, 0.0]);
        let mut b = header("sop.b", [0.0, 0.0, 1.0]);
        a.protocol_name = Some("CT".into());
        let title = |a, b| {
            let catalog = build_catalog(vec![(PathBuf::from("a"), a), (PathBuf::from("b"), b)], 0);
            catalog.series[0].series_description.clone()
        };
        assert_eq!(title(a.clone(), b.clone()).as_deref(), Some("Протокол: CT"));
        b.protocol_name = Some("Other".into());
        assert_eq!(title(a.clone(), b.clone()), None);
        b.series_description = Some("Venous".into());
        assert_eq!(title(a, b).as_deref(), Some("Venous"));
    }

    #[test]
    fn series_stamp_must_agree_across_final_frames() {
        let mut a = header("sop.a", [0.0, 0.0, 0.0]);
        let mut b = header("sop.b", [0.0, 0.0, 1.0]);
        a.series_stamp = Some("09:12:07".into());
        a.series_description = Some("Venous".into());
        let title = |a, b| {
            build_catalog(vec![("a".into(), a), ("b".into(), b)], 0).series[0].with_info("1".into())
        };
        assert_eq!(title(a.clone(), b.clone()), "1 · 09:12:07 · Venous");
        b.series_stamp = Some("09:13:07".into());
        assert_eq!(title(a, b), "1 · Venous");
    }

    #[test]
    fn series_metadata_summarizes_uniform_fields_once_per_series() {
        let mut first = header("sop.a", [0.0, 0.0, 0.0]);
        first.study_date = Some("20240115".to_string());
        first.series_description = Some("Arterial".to_string());
        first.slice_thickness_mm = Some(1.0);
        let mut second = header("sop.b", [0.0, 0.0, 1.0]);
        second.study_date = Some("20240115".to_string());
        second.series_description = Some("Arterial".to_string());
        second.slice_thickness_mm = Some(1.0);
        let catalog = build_catalog(
            vec![
                (PathBuf::from("b.dcm"), second),
                (PathBuf::from("a.dcm"), first),
            ],
            0,
        );
        assert_eq!(catalog.skipped, 0);
        let series = &catalog.series[0];
        assert_eq!(series.study_date, StudyDate::Date("20240115".to_string()));
        assert_eq!(series.series_description.as_deref(), Some("Arterial"));
        assert_eq!(series.slice_thickness, SliceThickness::Uniform(1.0));
        assert_eq!(series.image_count(), 2);
        assert_eq!(catalog.frame_count(), 2);
    }

    #[test]
    fn series_metadata_distinguishes_missing_varying_and_conflicting() {
        let catalog = build_catalog(
            vec![
                candidate("sop.a", [0.0, 0.0, 0.0]),
                candidate("sop.b", [0.0, 0.0, 1.0]),
            ],
            0,
        );
        let series = &catalog.series[0];
        assert_eq!(series.study_date, StudyDate::Missing);
        assert_eq!(series.series_description, None);
        assert_eq!(series.slice_thickness, SliceThickness::Missing);

        let mut partial_a = header("sop.a", [0.0, 0.0, 0.0]);
        partial_a.slice_thickness_mm = Some(1.0);
        let catalog = build_catalog(
            vec![
                (PathBuf::from("a.dcm"), partial_a),
                (PathBuf::from("b.dcm"), header("sop.b", [0.0, 0.0, 1.0])),
            ],
            0,
        );
        assert_eq!(catalog.series[0].slice_thickness, SliceThickness::Varying);

        let mut thick_a = header("sop.a", [0.0, 0.0, 0.0]);
        thick_a.slice_thickness_mm = Some(1.0);
        thick_a.study_date = Some("20240115".to_string());
        let mut thick_b = header("sop.b", [0.0, 0.0, 1.0]);
        thick_b.slice_thickness_mm = Some(2.0);
        let catalog = build_catalog(
            vec![
                (PathBuf::from("a.dcm"), thick_a),
                (PathBuf::from("b.dcm"), thick_b),
            ],
            0,
        );
        assert_eq!(catalog.series[0].slice_thickness, SliceThickness::Varying);
        assert_eq!(
            catalog.series[0].study_date,
            StudyDate::Date("20240115".to_string())
        );

        let mut conflicting_a = header("sop.a", [0.0, 0.0, 0.0]);
        conflicting_a.study_date = Some("20240115".to_string());
        let mut conflicting_b = header("sop.b", [0.0, 0.0, 1.0]);
        conflicting_b.study_date = Some("20240116".to_string());
        let catalog = build_catalog(
            vec![
                (PathBuf::from("a.dcm"), conflicting_a),
                (PathBuf::from("b.dcm"), conflicting_b),
            ],
            0,
        );
        assert_eq!(catalog.series[0].study_date, StudyDate::Conflicting);
    }

    #[test]
    fn series_metadata_uses_final_frames_and_image_count_after_filtering() {
        let mut kept = header("dup", [0.0, 0.0, 0.0]);
        kept.study_date = Some("20240115".to_string());
        kept.series_description = Some("Keep".to_string());
        kept.slice_thickness_mm = Some(1.0);
        let mut duplicate = header("dup", [0.0, 0.0, 0.0]);
        duplicate.study_date = Some("20240202".to_string());
        duplicate.series_description = Some("Drop".to_string());
        duplicate.slice_thickness_mm = Some(2.0);
        let mut other = header("other", [0.0, 0.0, 1.0]);
        other.study_date = Some("20240115".to_string());
        other.series_description = Some("Keep".to_string());
        other.slice_thickness_mm = Some(1.0);
        let catalog = build_catalog(
            vec![
                (PathBuf::from("b.dcm"), duplicate),
                (PathBuf::from("a.dcm"), kept),
                (PathBuf::from("c.dcm"), other),
            ],
            0,
        );
        assert_eq!(catalog.skipped, 1);
        let series = &catalog.series[0];
        assert_eq!(series.frames.len(), 2);
        assert_eq!(series.image_count(), 2);
        assert_eq!(series.study_date, StudyDate::Date("20240115".to_string()));
        assert_eq!(series.series_description.as_deref(), Some("Keep"));
        assert_eq!(series.slice_thickness, SliceThickness::Uniform(1.0));
    }

    #[test]
    fn series_description_chooses_deterministic_hint_independent_of_order() {
        let make = |sop: &str, z: f64, description: &str| {
            let mut h = header(sop, [0.0, 0.0, z]);
            h.series_description = Some(description.to_string());
            (PathBuf::from(format!("{sop}.dcm")), h)
        };
        let majority = build_catalog(
            vec![
                make("c", 2.0, "Venous"),
                make("a", 0.0, "Arterial"),
                make("b", 1.0, "Venous"),
            ],
            0,
        );
        assert_eq!(
            majority.series[0].series_description.as_deref(),
            Some("Venous")
        );
        let tie = build_catalog(vec![make("a", 0.0, "Alpha"), make("b", 1.0, "Zeta")], 0);
        assert_eq!(tie.series[0].series_description.as_deref(), Some("Alpha"));
    }

    #[test]
    fn slice_thickness_does_not_define_slice_order_or_geometry() {
        let mut thin = header("thin", [0.0, 0.0, 5.0]);
        thin.slice_thickness_mm = Some(0.5);
        let mut thick = header("thick", [0.0, 0.0, 2.0]);
        thick.slice_thickness_mm = Some(10.0);
        let mut middle = header("middle", [0.0, 0.0, 3.0]);
        middle.slice_thickness_mm = Some(5.0);
        let catalog = build_catalog(
            vec![
                (PathBuf::from("a.dcm"), thin),
                (PathBuf::from("b.dcm"), thick),
                (PathBuf::from("c.dcm"), middle),
            ],
            0,
        );
        assert_eq!(order(&catalog, 0), vec!["thick", "middle", "thin"]);
        assert_eq!(catalog.series[0].slice_thickness, SliceThickness::Varying);
    }
}
