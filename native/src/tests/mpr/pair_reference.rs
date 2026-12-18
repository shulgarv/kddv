//! N16a analytic reference pair for point and HU correspondence.
//! The fixture below is built only from the constants in this file; expected
//! landmarks, local sides, source levels, HU values and nearest frames are
//! hardcoded from those constants rather than calculated with MPR code.

use super::*;
use kddv_native::cancel::CancelFlag;
use kddv_native::dicom::LoadError;
use kddv_native::frame::Image;
use kddv_native::mpr::{MprError, MprVolume, PlaneKind, PlaneSampleSpec};
use kddv_native::mpr_load::{FrameReader, MprLoadError, MprLoader, MprSeriesKey};
use kddv_native::series::{FrameRef, Series, SliceThickness, StudyDate};
use kddv_native::slice_geometry::{SliceStack, SliceStackClass};
use kddv_native::source::FrameSource;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const HU_OFFSET: f64 = 100.5;
const HU_GRADIENT: [f64; 3] = [2.0, -3.0, 4.0];

pub(super) fn linear_hu(point: [f64; 3]) -> f64 {
    HU_OFFSET + HU_GRADIENT[0] * point[0] + HU_GRADIENT[1] * point[1] + HU_GRADIENT[2] * point[2]
}

fn ref_dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn ref_cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ReferenceDate {
    pub(super) prefix: &'static str,
    pub(super) sop_prefix: &'static str,
    pub(super) study_uid: &'static str,
    pub(super) series_uid: &'static str,
    pub(super) description: &'static str,
    pub(super) study_date: &'static str,
    pub(super) origin: [f64; 3],
    pub(super) orientation: [f64; 6],
    pub(super) columns: usize,
    pub(super) rows: usize,
    pub(super) column_spacing_mm: f64,
    pub(super) row_spacing_mm: f64,
    pub(super) slices: usize,
    pub(super) slice_step_mm: f64,
    pub(super) lateral_shift_per_slice_mm: [f64; 2],
    pub(super) class: SliceStackClass,
}

impl ReferenceDate {
    pub(super) fn column_dir(&self) -> [f64; 3] {
        [
            self.orientation[0],
            self.orientation[1],
            self.orientation[2],
        ]
    }

    pub(super) fn row_dir(&self) -> [f64; 3] {
        [
            self.orientation[3],
            self.orientation[4],
            self.orientation[5],
        ]
    }

    pub(super) fn normal(&self) -> [f64; 3] {
        ref_cross(self.column_dir(), self.row_dir())
    }

    pub(super) fn frame_position(&self, index: usize) -> [f64; 3] {
        let depth = index as f64 * self.slice_step_mm;
        let lateral = [
            index as f64 * self.lateral_shift_per_slice_mm[0],
            index as f64 * self.lateral_shift_per_slice_mm[1],
        ];
        let normal = self.normal();
        let column = self.column_dir();
        let row = self.row_dir();
        let mut point = self.origin;
        for axis in 0..3 {
            point[axis] +=
                normal[axis] * depth + column[axis] * lateral[0] + row[axis] * lateral[1];
        }
        point
    }

    pub(super) fn pixel_patient(&self, frame_index: usize, column: f64, row: f64) -> [f64; 3] {
        let mut point = self.frame_position(frame_index);
        let column_dir = self.column_dir();
        let row_dir = self.row_dir();
        for axis in 0..3 {
            point[axis] += column_dir[axis] * column * self.column_spacing_mm
                + row_dir[axis] * row * self.row_spacing_mm;
        }
        point
    }

    fn image(&self, frame_index: usize) -> Image {
        let mut hu = Vec::with_capacity(self.columns * self.rows);
        for row in 0..self.rows {
            for column in 0..self.columns {
                hu.push(linear_hu(self.pixel_patient(
                    frame_index,
                    column as f64,
                    row as f64,
                )));
            }
        }
        Image::new(
            self.columns,
            self.rows,
            [self.row_spacing_mm, self.column_spacing_mm],
            hu,
        )
        .expect("reference image")
    }

    pub(super) fn series(&self) -> Series {
        let frames = (0..self.slices)
            .map(|index| {
                let filename = format!("{}-{index:02}.dcm", self.prefix);
                FrameRef {
                    path: PathBuf::from(&filename),
                    source: FrameSource::File(PathBuf::from(filename)),
                    sop_instance_uid: format!("{}.{index}", self.sop_prefix),
                    instance_number: Some(index as i64 + 1),
                    projection_mm: index as f64 * self.slice_step_mm,
                    position: self.frame_position(index),
                    orientation: self.orientation,
                    pixel_spacing: [self.row_spacing_mm, self.column_spacing_mm],
                    rows: self.rows,
                    columns: self.columns,
                }
            })
            .collect();
        Series {
            study_instance_uid: self.study_uid.to_string(),
            series_instance_uid: self.series_uid.to_string(),
            series_number: Some(1),
            study_date: StudyDate::Date(self.study_date.to_string()),
            series_description: Some(self.description.to_string()),
            slice_thickness: SliceThickness::Uniform(self.slice_step_mm),
            frames,
            ..Series::default()
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ReferencePair {
    pub(super) older: ReferenceDate,
    pub(super) newer: ReferenceDate,
}

pub(super) fn reference_pair() -> ReferencePair {
    ReferencePair {
        older: ReferenceDate {
            prefix: "older",
            sop_prefix: "pair.older",
            study_uid: "study.pair.older",
            series_uid: "series.pair.older",
            description: "Synthetic pair older axial",
            study_date: "20240115",
            origin: [10.0, -8.0, -4.0],
            orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            columns: 10,
            rows: 8,
            column_spacing_mm: 0.8,
            row_spacing_mm: 1.0,
            slices: 8,
            slice_step_mm: 1.25,
            lateral_shift_per_slice_mm: [0.0, 0.0],
            class: SliceStackClass::OrthogonalGrid,
        },
        newer: ReferenceDate {
            prefix: "newer",
            sop_prefix: "pair.newer",
            study_uid: "study.pair.newer",
            series_uid: "series.pair.newer",
            description: "Synthetic pair newer rotated shifted",
            study_date: "20240220",
            origin: [12.0, -10.0, -2.0],
            orientation: [0.8, 0.6, 0.0, -0.6, 0.8, 0.0],
            columns: 12,
            rows: 10,
            column_spacing_mm: 0.6,
            row_spacing_mm: 0.9,
            slices: 5,
            slice_step_mm: 2.0,
            lateral_shift_per_slice_mm: [0.25, -0.1],
            class: SliceStackClass::RegularLateralShift,
        },
    }
}

impl ReferencePair {
    pub(super) fn reader(&self) -> FrameReader {
        let older = self.older;
        let newer = self.newer;
        Arc::new(move |frame: &FrameRef, _cancel: &CancelFlag| {
            let date = if frame.sop_instance_uid.starts_with("pair.older.") {
                older
            } else {
                newer
            };
            let index = frame
                .path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| stem.rsplit('-').next())
                .and_then(|value| value.parse::<usize>().ok())
                .filter(|index| *index < date.slices)
                .ok_or(LoadError::Corrupt)?;
            Ok(date.image(index))
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct DateExpectation {
    /// Local coordinates relative to the first frame IPP: [column, row, depth].
    pub(super) local_mm: [f64; 3],
    /// Continuous (column, row) on the nearest source frame.
    pub(super) nearest_pixel: [f64; 2],
    /// Zero-based frame index in N04 depth order; ties choose the lower index.
    pub(super) nearest_frame: usize,
    pub(super) covered: bool,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Landmark {
    pub(super) name: &'static str,
    pub(super) patient_mm: [f64; 3],
    pub(super) hu: f64,
    pub(super) older: DateExpectation,
    pub(super) newer: DateExpectation,
}

pub(super) const LANDMARKS: [Landmark; 11] = [
    Landmark {
        name: "anchor",
        patient_mm: [13.0, -4.0, 1.0],
        hu: 142.5,
        older: DateExpectation {
            local_mm: [3.0, 4.0, 5.0],
            nearest_pixel: [3.75, 4.0],
            nearest_frame: 4,
            covered: true,
        },
        newer: DateExpectation {
            local_mm: [4.4, 4.2, 3.0],
            nearest_pixel: [6.916666666667, 4.777777777778],
            nearest_frame: 1,
            covered: true,
        },
    },
    Landmark {
        name: "node_older",
        patient_mm: [13.2, -5.0, -0.25],
        hu: 140.9,
        older: DateExpectation {
            local_mm: [3.2, 3.0, 3.75],
            nearest_pixel: [4.0, 3.0],
            nearest_frame: 3,
            covered: true,
        },
        newer: DateExpectation {
            local_mm: [3.96, 3.28, 1.75],
            nearest_pixel: [6.183333333333, 3.755555555556],
            nearest_frame: 1,
            covered: true,
        },
    },
    Landmark {
        name: "side_pos",
        patient_mm: [14.6, -2.8, 1.0],
        hu: 142.1,
        older: DateExpectation {
            local_mm: [4.6, 5.2, 5.0],
            nearest_pixel: [5.75, 5.2],
            nearest_frame: 4,
            covered: true,
        },
        newer: DateExpectation {
            local_mm: [6.4, 4.2, 3.0],
            nearest_pixel: [10.25, 4.777777777778],
            nearest_frame: 1,
            covered: true,
        },
    },
    Landmark {
        name: "side_neg",
        patient_mm: [11.4, -5.2, 1.0],
        hu: 142.9,
        older: DateExpectation {
            local_mm: [1.4, 2.8, 5.0],
            nearest_pixel: [1.75, 2.8],
            nearest_frame: 4,
            covered: true,
        },
        newer: DateExpectation {
            local_mm: [2.4, 4.2, 3.0],
            nearest_pixel: [3.583333333333, 4.777777777778],
            nearest_frame: 1,
            covered: true,
        },
    },
    Landmark {
        name: "row_pos",
        patient_mm: [11.8, -2.4, 1.0],
        hu: 135.3,
        older: DateExpectation {
            local_mm: [1.8, 5.6, 5.0],
            nearest_pixel: [2.25, 5.6],
            nearest_frame: 4,
            covered: true,
        },
        newer: DateExpectation {
            local_mm: [4.4, 6.2, 3.0],
            nearest_pixel: [6.916666666667, 7.0],
            nearest_frame: 1,
            covered: true,
        },
    },
    Landmark {
        name: "row_neg",
        patient_mm: [14.2, -5.6, 1.0],
        hu: 149.7,
        older: DateExpectation {
            local_mm: [4.2, 2.4, 5.0],
            nearest_pixel: [5.25, 2.4],
            nearest_frame: 4,
            covered: true,
        },
        newer: DateExpectation {
            local_mm: [4.4, 2.2, 3.0],
            nearest_pixel: [6.916666666667, 2.555555555556],
            nearest_frame: 1,
            covered: true,
        },
    },
    Landmark {
        name: "level_low",
        patient_mm: [13.0, -4.0, -1.0],
        hu: 134.5,
        older: DateExpectation {
            local_mm: [3.0, 4.0, 3.0],
            nearest_pixel: [3.75, 4.0],
            nearest_frame: 2,
            covered: true,
        },
        newer: DateExpectation {
            local_mm: [4.4, 4.2, 1.0],
            nearest_pixel: [7.333333333333, 4.666666666667],
            nearest_frame: 0,
            covered: true,
        },
    },
    Landmark {
        name: "level_high",
        patient_mm: [13.0, -4.0, 3.0],
        hu: 150.5,
        older: DateExpectation {
            local_mm: [3.0, 4.0, 7.0],
            nearest_pixel: [3.75, 4.0],
            nearest_frame: 6,
            covered: true,
        },
        newer: DateExpectation {
            local_mm: [4.4, 4.2, 5.0],
            nearest_pixel: [6.5, 4.888888888889],
            nearest_frame: 2,
            covered: true,
        },
    },
    Landmark {
        name: "out_low",
        patient_mm: [13.0, -4.0, -3.0],
        hu: 126.5,
        older: DateExpectation {
            local_mm: [3.0, 4.0, 1.0],
            nearest_pixel: [3.75, 4.0],
            nearest_frame: 1,
            covered: true,
        },
        newer: DateExpectation {
            local_mm: [4.4, 4.2, -1.0],
            nearest_pixel: [7.333333333333, 4.666666666667],
            nearest_frame: 0,
            covered: false,
        },
    },
    Landmark {
        name: "out_high",
        patient_mm: [13.0, -4.0, 5.5],
        hu: 160.5,
        older: DateExpectation {
            local_mm: [3.0, 4.0, 9.5],
            nearest_pixel: [3.75, 4.0],
            nearest_frame: 7,
            covered: false,
        },
        newer: DateExpectation {
            local_mm: [4.4, 4.2, 7.5],
            nearest_pixel: [5.666666666667, 5.111111111111],
            nearest_frame: 4,
            covered: true,
        },
    },
    Landmark {
        name: "lateral_edge",
        patient_mm: [10.5, -7.5, 1.0],
        hu: 148.0,
        older: DateExpectation {
            local_mm: [0.5, 0.5, 5.0],
            nearest_pixel: [0.625, 0.5],
            nearest_frame: 4,
            covered: true,
        },
        newer: DateExpectation {
            local_mm: [0.3, 2.9, 3.0],
            nearest_pixel: [0.083333333333, 3.333333333333],
            nearest_frame: 1,
            covered: false,
        },
    },
];

fn assert_close(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= 1e-9,
        "{what}: expected {expected}, got {actual}"
    );
}

fn newer_with_gap(pair: &ReferencePair) -> Series {
    let mut series = pair.newer.series();
    let date = pair.newer;
    let normal = date.normal();
    let column = date.column_dir();
    let row = date.row_dir();
    let lateral = [
        4.0 * date.lateral_shift_per_slice_mm[0],
        4.0 * date.lateral_shift_per_slice_mm[1],
    ];
    let last = series.frames.last_mut().expect("newer last frame");
    for axis in 0..3 {
        last.position[axis] = date.origin[axis]
            + normal[axis] * 20.0
            + column[axis] * lateral[0]
            + row[axis] * lateral[1];
    }
    series
}

const BUDGET_BYTES: usize = 128 * 1024 * 1024;

fn load_single_series(
    name: &str,
    series: Series,
    reader: FrameReader,
) -> Result<Arc<MprVolume>, MprLoadError> {
    let loader = MprLoader::spawn_with_reader(name, || {}, reader).expect("reference MPR loader");
    let key = MprSeriesKey {
        generation: 1,
        series: 0,
    };
    loader.submit_with_budget(key, series, BUDGET_BYTES);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(outcome) = loader.take_result() {
            assert_eq!(outcome.key, key);
            assert_eq!(outcome.budget_bytes, BUDGET_BYTES);
            return outcome.result;
        }
        assert!(Instant::now() < deadline, "{name}: no MPR outcome in time");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn check_stack(date: &ReferenceDate, series: &Series) {
    let stack = SliceStack::from_series(series).expect("reference stack geometry");
    assert_eq!(stack.class, date.class);
    assert_eq!(stack.frames.len(), date.slices);
    for axis in 0..3 {
        assert_close(
            stack.axis_column[axis],
            date.column_dir()[axis],
            "stack column axis",
        );
        assert_close(stack.axis_row[axis], date.row_dir()[axis], "stack row axis");
        assert_close(stack.normal[axis], date.normal()[axis], "stack normal");
    }
    for (index, frame) in stack.frames.iter().enumerate() {
        let position = date.frame_position(index);
        for axis in 0..3 {
            assert_close(
                frame.position[axis],
                position[axis],
                "reference frame position",
            );
        }
        assert_eq!(frame.orientation, date.orientation);
        assert_close(
            frame.pixel_spacing[0],
            date.row_spacing_mm,
            "reference row spacing",
        );
        assert_close(
            frame.pixel_spacing[1],
            date.column_spacing_mm,
            "reference column spacing",
        );
        assert_eq!((frame.columns, frame.rows), (date.columns, date.rows));
        assert_close(
            frame.depth_mm,
            index as f64 * date.slice_step_mm,
            "reference frame depth",
        );
        assert_close(
            frame.lateral_mm[0],
            index as f64 * date.lateral_shift_per_slice_mm[0],
            "reference lateral u",
        );
        assert_close(
            frame.lateral_mm[1],
            index as f64 * date.lateral_shift_per_slice_mm[1],
            "reference lateral v",
        );
    }
}

fn check_source_pixels(date: &ReferenceDate, volume: &MprVolume) {
    for frame_index in 0..date.slices {
        let pixels = volume
            .plane_pixels(PlaneKind::Axial, frame_index)
            .expect("source frame pixels");
        assert_eq!(pixels.len(), date.columns * date.rows);
        for row in 0..date.rows {
            for column in 0..date.columns {
                let point = date.pixel_patient(frame_index, column as f64, row as f64);
                let expected = linear_hu(point);
                let actual = pixels[row * date.columns + column];
                assert_close(
                    actual,
                    expected,
                    &format!("{date:?}: source frame {frame_index} column {column} row {row}"),
                );
            }
        }
    }
}

fn check_projection_images(date: &ReferenceDate, volume: &MprVolume) {
    let cancel = CancelFlag::new();
    let mut sampled_covered = 0usize;
    for kind in PlaneKind::ALL {
        let count = volume.plane_dimension(kind);
        assert!(count > 0, "{date:?}: {kind:?} has no planes");
        let mut indexes = vec![0, count / 2];
        if count > 1 {
            indexes.push(count - 1);
        }
        for index in indexes {
            let geometry = volume
                .plane_geometry(kind, index)
                .expect("reference plane geometry");
            let image = volume
                .plane_image(kind, index, &cancel)
                .expect("reference plane image")
                .expect("reference plane exists");
            assert_eq!(image.columns(), geometry.columns);
            assert_eq!(image.rows(), geometry.rows);
            if kind != PlaneKind::Axial {
                for row in 0..image.rows() {
                    for column in 0..image.columns() {
                        let Some(actual) = image.hu_at(column, row) else {
                            continue;
                        };
                        let point = geometry.pixel_patient_position(column as f64, row as f64);
                        assert_close(
                            actual,
                            linear_hu(point),
                            &format!("{date:?}: {kind:?} plane {index} pixel {column},{row}"),
                        );
                        sampled_covered += 1;
                    }
                }
            }
        }
    }
    if date.class != SliceStackClass::OrthogonalGrid {
        assert!(
            sampled_covered > 0,
            "{date:?}: reconstructed planes must contain covered HU samples"
        );
    }
}

fn check_landmarks(pair: &ReferencePair, older: &MprVolume, newer: &MprVolume) {
    let older_stack = SliceStack::from_series(&pair.older.series()).expect("older stack");
    let newer_stack = SliceStack::from_series(&pair.newer.series()).expect("newer stack");
    let cancel = CancelFlag::new();
    for landmark in &LANDMARKS {
        assert_close(linear_hu(landmark.patient_mm), landmark.hu, landmark.name);
        for (tag, volume, stack, expected) in [
            ("older", older, &older_stack, &landmark.older),
            ("newer", newer, &newer_stack, &landmark.newer),
        ] {
            let point = landmark.patient_mm;
            let delta = [
                point[0] - stack.origin[0],
                point[1] - stack.origin[1],
                point[2] - stack.origin[2],
            ];
            let local = [
                ref_dot(delta, stack.axis_column),
                ref_dot(delta, stack.axis_row),
                ref_dot(delta, stack.normal),
            ];
            for axis in 0..3 {
                assert_close(
                    local[axis],
                    expected.local_mm[axis],
                    &format!("{tag} {} local axis {axis}", landmark.name),
                );
            }
            assert_eq!(
                stack.nearest_frame_index_for_patient(point),
                Some(expected.nearest_frame),
                "{tag} {} nearest stack frame",
                landmark.name
            );
            assert_eq!(
                volume.nearest_source_frame_index(point),
                Some(expected.nearest_frame),
                "{tag} {} nearest volume frame",
                landmark.name
            );
            let pixel = stack.frames[expected.nearest_frame]
                .patient_to_pixel(point)
                .expect("nearest frame pixel mapping");
            assert_close(
                pixel[0],
                expected.nearest_pixel[0],
                &format!("{tag} {} nearest pixel column", landmark.name),
            );
            assert_close(
                pixel[1],
                expected.nearest_pixel[1],
                &format!("{tag} {} nearest pixel row", landmark.name),
            );
            let spec = PlaneSampleSpec {
                origin: point,
                column_dir: [1.0, 0.0, 0.0],
                row_dir: [0.0, 1.0, 0.0],
                column_step_mm: 1.0,
                row_step_mm: 1.0,
                columns: 1,
                rows: 1,
            };
            let sampled = volume
                .sample_plane_spec(&spec, &cancel)
                .expect("single point sample");
            if expected.covered {
                let actual = sampled
                    .hu_at(0, 0)
                    .unwrap_or_else(|| panic!("{tag} {} should be covered", landmark.name));
                assert_close(actual, landmark.hu, &format!("{tag} {} HU", landmark.name));
            } else {
                assert_eq!(
                    sampled.hu_at(0, 0),
                    None,
                    "{tag} {} must be outside coverage",
                    landmark.name
                );
                assert!(!sampled.mask.is_valid(0));
            }
        }
    }
}

#[test]
fn n16a_reference_pair_both_series_are_suitable_in_single_mpr() {
    let pair = reference_pair();
    let reader = pair.reader();

    let older_series = pair.older.series();
    check_stack(&pair.older, &older_series);
    let older = load_single_series("kddv-test-n16a-older", older_series, Arc::clone(&reader))
        .expect("older series must be suitable in single MPR");
    assert!(!older.is_sampled());

    let newer_series = pair.newer.series();
    check_stack(&pair.newer, &newer_series);
    let newer = load_single_series("kddv-test-n16a-newer", newer_series, reader)
        .expect("newer series must be suitable in single MPR");
    assert!(newer.is_sampled());

    assert_eq!(older.geometry.dimensions, [10, 8, 8]);
    assert_eq!(newer.geometry.dimensions, [12, 10, 5]);
    assert_eq!(
        newer
            .sampled_geometry()
            .expect("newer sampled geometry")
            .stack()
            .class,
        SliceStackClass::RegularLateralShift
    );
    assert!(newer.geometry.oblique);
    assert!(newer
        .sampled_geometry()
        .expect("newer sampled geometry")
        .oblique());

    // "anchor" is deliberately between nodes of the newer grid: fractional
    // pixel coordinates on both bracketing frames and depth 3 mm between the
    // frame depths 2 and 4 mm.
    let anchor = LANDMARKS
        .iter()
        .find(|landmark| landmark.name == "anchor")
        .expect("anchor landmark");
    assert_eq!(anchor.newer.local_mm, [4.4, 4.2, 3.0]);
    assert_ne!(anchor.newer.nearest_pixel[0].fract(), 0.0);
    assert_ne!(anchor.newer.nearest_pixel[1].fract(), 0.0);
    assert_eq!(anchor.newer.nearest_frame, 1);

    check_source_pixels(&pair.older, &older);
    check_source_pixels(&pair.newer, &newer);
    check_projection_images(&pair.older, &older);
    check_projection_images(&pair.newer, &newer);
    check_landmarks(&pair, &older, &newer);
}

#[test]
fn n16a_invalid_second_series_is_rejected_by_geometry() {
    let pair = reference_pair();
    let broken = newer_with_gap(&pair);
    assert_eq!(SliceStack::from_series(&broken), Err(MprError::GapTooLarge));
    let reads = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&reads);
    let base_reader = pair.reader();
    let reader: FrameReader = Arc::new(move |frame, cancel| {
        counter.fetch_add(1, Ordering::SeqCst);
        base_reader(frame, cancel)
    });
    let error = load_single_series("kddv-test-n16a-invalid", broken, reader)
        .expect_err("broken second series must be rejected by geometry");
    assert_eq!(error, MprLoadError::Geometry(MprError::GapTooLarge));
    assert_eq!(error.message(), MprError::GapTooLarge.message());
    assert_eq!(
        reads.load(Ordering::SeqCst),
        0,
        "geometry rejection must happen before reading frames"
    );
}
