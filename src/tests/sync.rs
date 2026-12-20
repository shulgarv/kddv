//! N15a synthetic synchronization reference through folder and ZIP import.

use kddv_native::dicom;
use kddv_native::series::{index_directory, Catalog, Series, SliceThickness, StudyDate};
use kddv_native::slice_geometry::SliceStack;
use kddv_native::zip::index_archive;
use std::path::PathBuf;

mod acceptance;

const LANDMARK_MM: [f64; 3] = [12.0, -8.0, 0.0];
const CROSS_HU: f64 = 5000.0;

struct ExpectedSeries {
    date: &'static str,
    number: i64,
    description: &'static str,
    series_id: i64,
    frames: usize,
    step_mm: f64,
    pixel_spacing: [f64; 2],
    rows: usize,
    columns: usize,
    first_position: [f64; 3],
    /// 1-based frame number containing the cross.
    landmark_frame: usize,
    /// Zero-based (column, row) pixel of the cross centre.
    landmark_pixel: (usize, usize),
}

const EXPECTED_SERIES: [ExpectedSeries; 4] = [
    ExpectedSeries {
        date: "20240115",
        number: 1,
        description: "Synthetic sync older one",
        series_id: 1,
        frames: 9,
        step_mm: 1.25,
        pixel_spacing: [1.0, 1.0],
        rows: 16,
        columns: 16,
        first_position: [2.0, -13.0, -5.0],
        landmark_frame: 5,
        landmark_pixel: (10, 5),
    },
    ExpectedSeries {
        date: "20240115",
        number: 2,
        description: "Synthetic sync older two",
        series_id: 2,
        frames: 7,
        step_mm: 2.0,
        pixel_spacing: [1.5, 1.25],
        rows: 16,
        columns: 24,
        first_position: [4.5, -24.5, -6.0],
        landmark_frame: 4,
        landmark_pixel: (6, 11),
    },
    ExpectedSeries {
        date: "20240220",
        number: 1,
        description: "Synthetic sync newer one",
        series_id: 3,
        frames: 11,
        step_mm: 1.5,
        pixel_spacing: [0.8, 1.2],
        rows: 20,
        columns: 20,
        first_position: [-3.6, -13.6, -7.5],
        landmark_frame: 6,
        landmark_pixel: (13, 7),
    },
    ExpectedSeries {
        date: "20240220",
        number: 2,
        description: "Synthetic sync newer two",
        series_id: 4,
        frames: 3,
        step_mm: 2.5,
        pixel_spacing: [1.25, 0.75],
        rows: 20,
        columns: 16,
        first_position: [9.0, -25.5, -2.5],
        landmark_frame: 2,
        landmark_pixel: (4, 14),
    },
];

/// Expected 1-based frame numbers from the documented N15a table, in
/// EXPECTED_SERIES order; None means outside the series depth coverage.
const EXPECTED_FRAMES: [(f64, [Option<usize>; 4]); 15] = [
    (-7.6, [None, None, None, None]),
    (-7.5, [None, None, Some(1), None]),
    (-6.0, [None, Some(1), Some(2), None]),
    (-5.0, [Some(1), Some(1), Some(3), None]),
    (-2.6, [Some(3), Some(3), Some(4), None]),
    (-2.5, [Some(3), Some(3), Some(4), Some(1)]),
    (-1.25, [Some(4), Some(3), Some(5), Some(1)]),
    (0.0, [Some(5), Some(4), Some(6), Some(2)]),
    (1.25, [Some(6), Some(5), Some(7), Some(2)]),
    (2.5, [Some(7), Some(5), Some(8), Some(3)]),
    (2.6, [Some(7), Some(5), Some(8), None]),
    (5.0, [Some(9), Some(6), Some(9), None]),
    (6.0, [None, Some(7), Some(10), None]),
    (7.5, [None, None, Some(11), None]),
    (7.6, [None, None, None, None]),
];

fn close(actual: f64, expected: f64, what: &str, source: &str) {
    assert!(
        (actual - expected).abs() <= 1e-9,
        "{source}: {what}: expected {expected}, got {actual}"
    );
}

fn series_date(series: &Series) -> Option<&str> {
    match &series.study_date {
        StudyDate::Date(value) => Some(value.as_str()),
        _ => None,
    }
}

fn find_series<'a>(catalog: &'a Catalog, expected: &ExpectedSeries, source: &str) -> &'a Series {
    let matches: Vec<&Series> = catalog
        .series
        .iter()
        .filter(|series| {
            series_date(series) == Some(expected.date)
                && series.series_number == Some(expected.number)
                && series.series_description.as_deref() == Some(expected.description)
        })
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "{source}: expected one series {}",
        expected.description
    );
    matches[0]
}

fn check_series(series: &Series, expected: &ExpectedSeries, column: usize, source: &str) {
    assert_eq!(
        series.frames.len(),
        expected.frames,
        "{source}: frame count"
    );
    match series.slice_thickness {
        SliceThickness::Uniform(thickness) => {
            close(thickness, expected.step_mm, "slice thickness", source);
        }
        other => panic!("{source}: unexpected slice thickness {other:?}"),
    }
    let stack = SliceStack::from_series(series).expect("sync reference stack geometry");
    assert_eq!(stack.len(), expected.frames, "{source}: stack length");
    for (index, plane) in stack.frames.iter().enumerate() {
        close(
            plane.depth_mm,
            index as f64 * expected.step_mm,
            "frame depth",
            source,
        );
    }
    let landmark_index = expected.landmark_frame - 1;
    let (landmark_column, landmark_row) = expected.landmark_pixel;
    let patient = stack
        .pixel_to_patient(landmark_index, landmark_column as f64, landmark_row as f64)
        .expect("landmark pixel to patient");
    for (axis, value) in patient.into_iter().enumerate() {
        close(value, LANDMARK_MM[axis], "landmark patient axis", source);
    }
    let pixel = stack
        .patient_to_pixel(landmark_index, LANDMARK_MM)
        .expect("landmark patient to pixel");
    close(pixel[0], landmark_column as f64, "landmark column", source);
    close(pixel[1], landmark_row as f64, "landmark row", source);
    let landmark_depth = stack.projection(LANDMARK_MM).expect("landmark projection");
    close(
        landmark_depth,
        landmark_index as f64 * expected.step_mm,
        "landmark depth",
        source,
    );

    let first_depth = stack.frame_depth(0).expect("first frame depth");
    let last_depth = stack
        .frame_depth(expected.frames - 1)
        .expect("last frame depth");
    for &(offset, frames) in &EXPECTED_FRAMES {
        let target = landmark_depth + offset;
        let actual = if target < first_depth || target > last_depth {
            None
        } else {
            Some(
                stack
                    .nearest_frame_index_for_depth(target)
                    .expect("nearest frame")
                    + 1,
            )
        };
        assert_eq!(
            actual, frames[column],
            "{source}: offset {offset} for {}",
            expected.description
        );
    }

    for (index, frame) in series.frames.iter().enumerate() {
        assert_eq!(frame.rows, expected.rows, "{source}: rows");
        assert_eq!(frame.columns, expected.columns, "{source}: columns");
        assert_eq!(
            frame.orientation,
            [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            "{source}: orientation"
        );
        close(
            frame.pixel_spacing[0],
            expected.pixel_spacing[0],
            "row spacing",
            source,
        );
        close(
            frame.pixel_spacing[1],
            expected.pixel_spacing[1],
            "column spacing",
            source,
        );
        let expected_position = [
            expected.first_position[0],
            expected.first_position[1],
            expected.first_position[2] + index as f64 * expected.step_mm,
        ];
        for (axis, (actual, wanted)) in frame
            .position
            .iter()
            .zip(expected_position.iter())
            .enumerate()
        {
            close(
                *actual,
                *wanted,
                &format!("frame {index} position axis {axis}"),
                source,
            );
        }
        let image = dicom::load_source(&frame.source).expect("decode sync reference frame");
        assert_eq!(image.columns(), expected.columns, "{source}: image columns");
        assert_eq!(image.rows(), expected.rows, "{source}: image rows");
        close(
            image.pixel_spacing()[0],
            expected.pixel_spacing[0],
            "image row spacing",
            source,
        );
        close(
            image.pixel_spacing()[1],
            expected.pixel_spacing[1],
            "image column spacing",
            source,
        );
        let background = 1000.0 * expected.series_id as f64 + index as f64;
        for row in 0..expected.rows {
            for column in 0..expected.columns {
                let on_cross = index == landmark_index
                    && ((column == landmark_column && row.abs_diff(landmark_row) <= 2)
                        || (row == landmark_row && column.abs_diff(landmark_column) <= 2));
                let wanted = if on_cross { CROSS_HU } else { background };
                let actual = image
                    .hu_at(column, row)
                    .expect("sync reference pixel is covered");
                assert_eq!(
                    actual, wanted,
                    "{source}: HU at frame {index}, column {column}, row {row} for {}",
                    expected.description
                );
            }
        }
    }
}

fn verify_catalog(catalog: &Catalog, source: &str) {
    assert_eq!(catalog.series.len(), 4, "{source}: series count");
    assert_eq!(catalog.skipped, 0, "{source}: skipped files");
    for (column, expected) in EXPECTED_SERIES.iter().enumerate() {
        let series = find_series(catalog, expected, source);
        check_series(series, expected, column, source);
    }
}

fn assert_same_series(folder: &Catalog, archive: &Catalog) {
    for expected in &EXPECTED_SERIES {
        let folder_series = find_series(folder, expected, "folder");
        let zip_series = find_series(archive, expected, "zip");
        assert_eq!(
            folder_series.study_instance_uid, zip_series.study_instance_uid,
            "folder/ZIP study UID"
        );
        assert_eq!(
            folder_series.series_instance_uid, zip_series.series_instance_uid,
            "folder/ZIP series UID"
        );
        assert_eq!(folder_series.frames.len(), zip_series.frames.len());
        for (folder_frame, zip_frame) in folder_series.frames.iter().zip(zip_series.frames.iter()) {
            assert_eq!(folder_frame.sop_instance_uid, zip_frame.sop_instance_uid);
            assert_eq!(folder_frame.position, zip_frame.position);
            assert_eq!(folder_frame.orientation, zip_frame.orientation);
            assert_eq!(folder_frame.pixel_spacing, zip_frame.pixel_spacing);
            assert_eq!(
                (folder_frame.rows, folder_frame.columns),
                (zip_frame.rows, zip_frame.columns)
            );
        }
    }
}

#[test]
#[ignore = "needs synthetic fixtures: set KDDV_N07_FIXTURES to the fixture root"]
fn external_synthetic_sync_reference_folder_and_zip() {
    let root = std::env::var_os("KDDV_N07_FIXTURES")
        .map(PathBuf::from)
        .expect("KDDV_N07_FIXTURES is not set");
    let folder_path = root.join("sync-two-dates");
    let zip_path = root.join("sync-two-dates.zip");
    assert!(folder_path.is_dir(), "missing fixture {folder_path:?}");
    assert!(zip_path.is_file(), "missing fixture {zip_path:?}");
    let folder = index_directory(&folder_path).expect("sync folder import");
    let archive = index_archive(&zip_path).expect("sync ZIP import");
    verify_catalog(&folder, "folder");
    verify_catalog(&archive, "zip");
    assert_same_series(&folder, &archive);
}
