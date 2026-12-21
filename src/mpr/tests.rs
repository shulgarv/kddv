use super::*;
use crate::series::{FrameRef, Series};
use crate::source::FrameSource;
use std::path::PathBuf;

fn frame_with_geometry(
    sop: &str,
    position: [f64; 3],
    orientation: [f64; 6],
    pixel_spacing: [f64; 2],
    rows: usize,
    columns: usize,
    instance_number: Option<i64>,
    projection: f64,
) -> FrameRef {
    FrameRef {
        path: PathBuf::from(format!("{sop}.dcm")),
        source: FrameSource::File(PathBuf::from(format!("{sop}.dcm"))),
        sop_instance_uid: sop.to_string(),
        instance_number,
        projection_mm: projection,
        position,
        orientation,
        pixel_spacing,
        rows,
        columns,
    }
}

fn series_with(frames: Vec<FrameRef>) -> Series {
    Series {
        study_instance_uid: "study".to_string(),
        series_instance_uid: "series".to_string(),
        series_number: Some(1),
        frames,
        ..Series::default()
    }
}

fn synthetic_series(
    dimensions: [usize; 3],
    spacing_mm: [f64; 3],
    origin: [f64; 3],
    orientation: [f64; 6],
) -> Series {
    let [columns, rows, slices] = dimensions;
    let (axis_x, axis_y, axis_z) = orientation_vectors(orientation).unwrap();
    let pixel_spacing = [spacing_mm[1], spacing_mm[0]];
    let frames = (0..slices)
        .map(|z| {
            let position = [
                origin[0] + axis_z[0] * z as f64 * spacing_mm[2],
                origin[1] + axis_z[1] * z as f64 * spacing_mm[2],
                origin[2] + axis_z[2] * z as f64 * spacing_mm[2],
            ];
            frame_with_geometry(
                &format!("s{z}"),
                position,
                orientation,
                pixel_spacing,
                rows,
                columns,
                Some(100 - z as i64),
                dot(position, axis_z),
            )
        })
        .collect();
    // Reference unused axes to catch accidental transposition in helpers.
    assert_eq!(axis_vectors(orientation), (axis_x, axis_y, axis_z));
    series_with(frames)
}

fn axis_vectors(o: [f64; 6]) -> ([f64; 3], [f64; 3], [f64; 3]) {
    orientation_vectors(o).unwrap()
}

fn synthetic_volume(
    dimensions: [usize; 3],
    spacing_mm: [f64; 3],
    origin: [f64; 3],
    orientation: [f64; 6],
) -> (MprVolume, impl Fn([usize; 3]) -> f64) {
    let series = synthetic_series(dimensions, spacing_mm, origin, orientation);
    let geometry = VolumeGeometry::from_series(&series).unwrap();
    let [columns, rows, slices] = dimensions;
    let mut hu = Vec::with_capacity(columns * rows * slices);
    let value = |index: [usize; 3]| -> f64 {
        1000.0 + 100.0 * index[0] as f64 + 10.0 * index[1] as f64 + index[2] as f64 + 0.25
    };
    for z in 0..slices {
        for y in 0..rows {
            for x in 0..columns {
                hu.push(value([x, y, z]));
            }
        }
    }
    (MprVolume::new(geometry, hu).unwrap(), value)
}

fn reference_plane_pixels(volume: &MprVolume, kind: PlaneKind, index: usize) -> Vec<f64> {
    let plane = volume.plane_geometry(kind, index).expect("plane geometry");
    let mut pixels = Vec::with_capacity(plane.columns * plane.rows);
    for row in 0..plane.rows {
        for column in 0..plane.columns {
            let patient = plane.pixel_patient_position(column as f64, row as f64);
            let voxel = volume.geometry.patient_to_voxel(patient);
            let rounded = [voxel[0].round(), voxel[1].round(), voxel[2].round()];
            for axis in 0..3 {
                assert!(
                    (voxel[axis] - rounded[axis]).abs() < 1e-6,
                    "{kind:?} {index} pixel {column},{row} axis {axis}: {voxel:?}"
                );
            }
            let voxel = [
                rounded[0] as usize,
                rounded[1] as usize,
                rounded[2] as usize,
            ];
            pixels.push(volume.hu_at_index(voxel).expect("reference voxel"));
        }
    }
    pixels
}

#[test]
fn plane_pixels_match_independent_reference_bitwise() {
    let dimensions = [7usize, 4, 5];
    let spacing = [0.6_f64, 0.8, 1.25];
    let origin = [10.0_f64, 20.0, 30.0];
    let angle = 17.0_f64.to_radians();
    let (sin, cos) = angle.sin_cos();
    let orientations = [
        [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        [-1.0, 0.0, 0.0, 0.0, -1.0, 0.0],
        [0.0, 1.0, 0.0, 1.0, 0.0, 0.0],
        [0.0, -1.0, 0.0, 1.0, 0.0, 0.0],
        [cos, sin, 0.0, -sin, cos, 0.0],
        [1.0, 0.0, 0.0, 0.0, cos, sin],
    ];
    for orientation in orientations {
        let series = synthetic_series(dimensions, spacing, origin, orientation);
        let geometry = VolumeGeometry::from_series(&series).unwrap();
        let total = dimensions[0] * dimensions[1] * dimensions[2];
        let mut hu = Vec::with_capacity(total);
        for index in 0..total {
            let value = match index % 13 {
                0 => -0.0,
                1 => 0.0,
                _ => ((index as f64) * 0.3125 - 41.7) / 7.0 + ((index % 7) as f64) * 0.125,
            };
            hu.push(value);
        }
        let volume = MprVolume::new(geometry, hu).unwrap();
        for kind in PlaneKind::ALL {
            for index in 0..volume.plane_dimension(kind) {
                let actual = volume.plane_pixels(kind, index).unwrap();
                let expected = reference_plane_pixels(&volume, kind, index);
                assert_eq!(
                    actual.len(),
                    expected.len(),
                    "{orientation:?} {kind:?} {index}"
                );
                for (pixel, (got, want)) in actual.iter().zip(expected.iter()).enumerate() {
                    assert_eq!(
                        got.to_bits(),
                        want.to_bits(),
                        "{orientation:?} {kind:?} {index} pixel {pixel}: {got} vs {want}"
                    );
                }
                let plane = volume.plane_geometry(kind, index).unwrap();
                let spacing = [plane.row_spacing_mm, plane.column_spacing_mm];
                let actual_image =
                    crate::frame::Image::new(plane.columns, plane.rows, spacing, actual).unwrap();
                let expected_image =
                    crate::frame::Image::new(plane.columns, plane.rows, spacing, expected).unwrap();
                for (width, center) in [(12.0, -1.0), (80.0, 0.0)] {
                    let window = crate::LinearWindow::new(width, center).unwrap();
                    assert_eq!(
                        actual_image.render(window),
                        expected_image.render(window),
                        "{orientation:?} {kind:?} {index} W/C {width}/{center}"
                    );
                }
            }
        }
        // Индекс за пределами проекции даёт None. Границу берём по самой
        // проекции: при переставленном IOP сагиттальная и коронарная
        // плоскости меняются осями, и dimensions[] для них не годится.
        for kind in PlaneKind::ALL {
            let past_end = volume.plane_dimension(kind);
            assert!(
                volume.plane_pixels(kind, past_end).is_none(),
                "{orientation:?} {kind:?}"
            );
        }
    }
}

#[test]
fn n11e_compact_mixed_storage_matches_f64_reference_all_planes_wc_and_ellipse_stats() {
    let dimensions = [5usize, 4, 5];
    let spacing = [0.6_f64, 0.8, 1.25];
    let origin = [3.0_f64, -7.0, 11.0];
    let orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let series = synthetic_series(dimensions, spacing, origin, orientation);
    let geometry = VolumeGeometry::from_series(&series).unwrap();
    let [columns, rows, slices] = dimensions;
    let frame_pixels = columns * rows;
    let formats = [
        HuFormat::I16,
        HuFormat::F32,
        HuFormat::F64,
        HuFormat::I16,
        HuFormat::F64,
    ];
    let mut reference = Vec::with_capacity(columns * rows * slices);
    for z in 0..slices {
        for y in 0..rows {
            for x in 0..columns {
                let local = y * columns + x;
                let value = match formats[z] {
                    HuFormat::I16 => match (x, y, z) {
                        (0, 0, 0) => -32768.0,
                        (1, 0, 0) => 32767.0,
                        _ => (local as f64 - 7.0) * 100.0 + z as f64,
                    },
                    HuFormat::F32 => match (x + y + z) % 4 {
                        0 => -0.0,
                        1 => 0.5,
                        2 => -999.5,
                        _ => 32768.0,
                    },
                    HuFormat::F64 => match (x + y + z) % 3 {
                        0 => 0.1,
                        1 => f64::from_bits(1.0_f64.to_bits() + 1),
                        _ => 16777217.0,
                    },
                };
                reference.push(value);
            }
        }
    }
    let volume = MprVolume::new(geometry.clone(), reference.clone()).unwrap();
    for z in 0..slices {
        assert_eq!(volume.frame_format(z), Some(formats[z]), "z={z}");
    }
    for z in 0..slices {
        for y in 0..rows {
            for x in 0..columns {
                let expected = reference[z * frame_pixels + y * columns + x];
                let actual = volume.hu_at_index([x, y, z]).unwrap();
                assert_eq!(
                    actual.to_bits(),
                    expected.to_bits(),
                    "HU {x}/{y}/{z}: {actual} vs {expected}"
                );
            }
        }
    }
    let expected_data: usize = formats
        .iter()
        .map(|format| format.encoded_bytes(frame_pixels).unwrap())
        .sum();
    assert_eq!(volume.data_bytes(), expected_data);
    let metadata = crate::hu_store::metadata_bytes(slices).unwrap();
    assert_eq!(volume.metadata_bytes(), metadata);
    assert_eq!(volume.bytes_used(), expected_data + metadata);

    let reference_plane = |kind: PlaneKind, index: usize| -> Vec<f64> {
        let plane = geometry.plane_geometry(kind, index).unwrap();
        let mut pixels = Vec::with_capacity(plane.columns * plane.rows);
        for row in 0..plane.rows {
            for column in 0..plane.columns {
                let patient = plane.pixel_patient_position(column as f64, row as f64);
                let voxel = geometry.patient_to_voxel(patient);
                let rounded = [voxel[0].round(), voxel[1].round(), voxel[2].round()];
                for axis in 0..3 {
                    assert!(
                        (voxel[axis] - rounded[axis]).abs() < 1e-6,
                        "{kind:?} {index} pixel {column},{row} axis {axis}: {voxel:?}"
                    );
                }
                let x = rounded[0] as usize;
                let y = rounded[1] as usize;
                let z = rounded[2] as usize;
                pixels.push(reference[z * frame_pixels + y * columns + x]);
            }
        }
        pixels
    };
    for kind in PlaneKind::ALL {
        for index in 0..volume.plane_dimension(kind) {
            let actual = volume.plane_pixels(kind, index).unwrap();
            let expected = reference_plane(kind, index);
            assert_eq!(actual.len(), expected.len(), "{kind:?} {index}");
            for (pixel, (got, want)) in actual.iter().zip(&expected).enumerate() {
                assert_eq!(
                    got.to_bits(),
                    want.to_bits(),
                    "{kind:?} {index} pixel {pixel}: {got} vs {want}"
                );
            }
            let plane = volume.plane_geometry(kind, index).unwrap();
            let plane_spacing = [plane.row_spacing_mm, plane.column_spacing_mm];
            let actual_image =
                crate::frame::Image::new(plane.columns, plane.rows, plane_spacing, actual).unwrap();
            let expected_image =
                crate::frame::Image::new(plane.columns, plane.rows, plane_spacing, expected)
                    .unwrap();
            for (width, center) in [(12.0, -1.0), (80.0, 0.0), (400.0, 40.0)] {
                let window = crate::LinearWindow::new(width, center).unwrap();
                assert_eq!(
                    actual_image.render(window),
                    expected_image.render(window),
                    "{kind:?} {index} W/C {width}/{center}"
                );
            }
            let ellipse = crate::measure::EllipseMeasurement::centered(
                [
                    plane.columns as f64 * 0.5 - 0.5,
                    plane.rows as f64 * 0.5 - 0.5,
                ],
                plane_spacing,
                plane.columns,
                plane.rows,
            )
            .unwrap();
            let actual_stats = crate::measure::ellipse_stats(&actual_image, &ellipse);
            let expected_stats = crate::measure::ellipse_stats(&expected_image, &ellipse);
            assert_eq!(actual_stats.count, expected_stats.count);
            assert_eq!(
                actual_stats.area_mm2.to_bits(),
                expected_stats.area_mm2.to_bits()
            );
            for (name, got, want) in [
                ("mean", actual_stats.mean, expected_stats.mean),
                ("min", actual_stats.min, expected_stats.min),
                ("max", actual_stats.max, expected_stats.max),
                ("sd", actual_stats.sd, expected_stats.sd),
            ] {
                match (got, want) {
                    (Some(got), Some(want)) => assert_eq!(
                        got.to_bits(),
                        want.to_bits(),
                        "{kind:?} {index} ellipse {name}: {got} vs {want}"
                    ),
                    (None, None) => {}
                    _ => panic!("{kind:?} {index} ellipse {name}: {got:?} vs {want:?}"),
                }
            }
        }
    }
}

#[test]
fn rejects_bad_frame_count_orientation_and_non_finite_values() {
    let base_orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let single = series_with(vec![frame_with_geometry(
        "a",
        [0.0, 0.0, 0.0],
        base_orientation,
        [1.0, 1.0],
        2,
        2,
        None,
        0.0,
    )]);
    assert_eq!(
        VolumeGeometry::from_series(&single),
        Err(MprError::TooFewFrames)
    );

    let two = |second_pos: [f64; 3], second_orientation: [f64; 6], second_spacing: [f64; 2]| {
        series_with(vec![
            frame_with_geometry(
                "a",
                [0.0, 0.0, 0.0],
                base_orientation,
                [1.0, 1.0],
                2,
                2,
                None,
                0.0,
            ),
            frame_with_geometry(
                "b",
                second_pos,
                second_orientation,
                second_spacing,
                2,
                2,
                None,
                1.0,
            ),
        ])
    };
    // Non-finite position / orientation.
    assert_eq!(
        VolumeGeometry::from_series(&two([f64::NAN, 0.0, 1.0], base_orientation, [1.0, 1.0])),
        Err(MprError::NonFinite)
    );
    assert_eq!(
        VolumeGeometry::from_series(&two(
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0, 0.0, f64::INFINITY, 0.0],
            [1.0, 1.0]
        )),
        Err(MprError::NonFinite)
    );
    // Parallel or non-orthogonal axes are ambiguous; both frames carry
    // the same invalid orientation so compatibility checks do not mask it.
    for bad_orientation in [
        [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        [0.6, 0.8, 0.0, 0.8, 0.0, 0.6],
    ] {
        let frames = vec![
            frame_with_geometry(
                "a",
                [0.0, 0.0, 0.0],
                bad_orientation,
                [1.0, 1.0],
                2,
                2,
                None,
                0.0,
            ),
            frame_with_geometry(
                "b",
                [0.0, 0.0, 1.0],
                bad_orientation,
                [1.0, 1.0],
                2,
                2,
                None,
                1.0,
            ),
        ];
        assert_eq!(
            VolumeGeometry::from_series(&series_with(frames)),
            Err(MprError::AmbiguousOrientation)
        );
    }
    // Non-positive spacing or size mismatch.
    assert_eq!(
        VolumeGeometry::from_series(&two([0.0, 0.0, 1.0], base_orientation, [0.0, 1.0])),
        Err(MprError::IncompatibleGeometry)
    );
    let different_size = {
        let mut series = two([0.0, 0.0, 1.0], base_orientation, [1.0, 1.0]);
        series.frames[1].rows = 3;
        series
    };
    assert_eq!(
        VolumeGeometry::from_series(&different_size),
        Err(MprError::IncompatibleGeometry)
    );
}

#[test]
fn tolerances_accept_just_inside_and_reject_just_outside() {
    let base_orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let make = |spacing: [f64; 2], orientation: [f64; 6]| {
        series_with(vec![
            frame_with_geometry(
                "a",
                [0.0, 0.0, 0.0],
                base_orientation,
                [1.0, 1.0],
                2,
                2,
                None,
                0.0,
            ),
            frame_with_geometry("b", [0.0, 0.0, 1.0], orientation, spacing, 2, 2, None, 1.0),
        ])
    };
    let inside_spacing = [1.0 + PIXEL_SPACING_TOLERANCE_MM * 0.5, 1.0];
    let outside_spacing = [1.0 + PIXEL_SPACING_TOLERANCE_MM * 2.0, 1.0];
    assert!(VolumeGeometry::from_series(&make(inside_spacing, base_orientation)).is_ok());
    assert_eq!(
        VolumeGeometry::from_series(&make(outside_spacing, base_orientation)),
        Err(MprError::IncompatibleGeometry)
    );
    let inside_orientation = [
        1.0,
        ORIENTATION_TOLERANCE * 0.5,
        0.0,
        -ORIENTATION_TOLERANCE * 0.5,
        1.0,
        0.0,
    ];
    let outside_orientation = [
        1.0,
        ORIENTATION_TOLERANCE * 2.0,
        0.0,
        -ORIENTATION_TOLERANCE * 2.0,
        1.0,
        0.0,
    ];
    assert!(VolumeGeometry::from_series(&make([1.0, 1.0], inside_orientation)).is_ok());
    assert_eq!(
        VolumeGeometry::from_series(&make([1.0, 1.0], outside_orientation)),
        Err(MprError::IncompatibleGeometry)
    );

    let positions = |second: [f64; 3], third: [f64; 3]| {
        series_with(vec![
            frame_with_geometry(
                "a",
                [0.0, 0.0, 0.0],
                base_orientation,
                [1.0, 1.0],
                2,
                2,
                None,
                0.0,
            ),
            frame_with_geometry("b", second, base_orientation, [1.0, 1.0], 2, 2, None, 1.0),
            frame_with_geometry("c", third, base_orientation, [1.0, 1.0], 2, 2, None, 2.0),
        ])
    };
    // Duplicate positions at and below the tolerance.
    assert_eq!(
        VolumeGeometry::from_series(&positions(
            [0.0, 0.0, POSITION_TOLERANCE_MM * 0.5],
            [0.0, 0.0, 2.0]
        )),
        Err(MprError::DuplicatePosition)
    );
    assert!(VolumeGeometry::from_series(&positions(
        [0.0, 0.0, POSITION_TOLERANCE_MM * 2.0],
        [0.0, 0.0, POSITION_TOLERANCE_MM * 4.0]
    ))
    .is_ok());
    // Lateral shift inside/outside tolerance.
    assert!(VolumeGeometry::from_series(&positions(
        [POSITION_TOLERANCE_MM * 0.5, 0.0, 1.0],
        [POSITION_TOLERANCE_MM * 0.5, 0.0, 2.0]
    ))
    .is_ok());
    assert_eq!(
        VolumeGeometry::from_series(&positions(
            [POSITION_TOLERANCE_MM * 2.0, 0.0, 1.0],
            [POSITION_TOLERANCE_MM * 2.0, 0.0, 2.0]
        )),
        Err(MprError::LateralShift)
    );
    // Reversed order.
    assert_eq!(
        VolumeGeometry::from_series(&positions([0.0, 0.0, -1.0], [0.0, 0.0, -2.0])),
        Err(MprError::WrongOrder)
    );
    // Irregular step: compare against mean step tolerance.
    let step = 1.0;
    let tolerance = SLICE_STEP_ABS_TOLERANCE_MM + SLICE_STEP_REL_TOLERANCE * step;
    assert!(VolumeGeometry::from_series(&positions(
        [0.0, 0.0, step],
        [0.0, 0.0, 2.0 * step + tolerance * 0.5]
    ))
    .is_ok());
    assert_eq!(
        VolumeGeometry::from_series(&positions(
            [0.0, 0.0, step],
            [0.0, 0.0, 2.0 * step + tolerance * 3.0]
        )),
        Err(MprError::IrregularStep)
    );
}

#[test]
fn transforms_roundtrip_corners_center_and_reversed_or_permuted_axes() {
    let orientations = [
        [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        [-1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        [0.0, 1.0, 0.0, 1.0, 0.0, 0.0],
        [0.0, -1.0, 0.0, -1.0, 0.0, 0.0],
    ];
    let dimensions = [5usize, 4, 3];
    let spacing = [0.6_f64, 0.8, 1.5];
    let origin = [10.0_f64, 20.0, 30.0];
    for orientation in orientations {
        let series = synthetic_series(dimensions, spacing, origin, orientation);
        let geometry = VolumeGeometry::from_series(&series).unwrap();
        assert_eq!(geometry.dimensions, dimensions);
        assert_eq!(geometry.origin, origin);
        assert_eq!(geometry.spacing_mm, spacing);

        // Origin, far corner and center follow the actual IOP axes.
        assert_eq!(geometry.voxel_to_patient([0.0, 0.0, 0.0]), origin);
        let corner = geometry.voxel_to_patient([
            (dimensions[0] - 1) as f64,
            (dimensions[1] - 1) as f64,
            (dimensions[2] - 1) as f64,
        ]);
        let expected_corner = [
            origin[0]
                + geometry.axis_x[0] * 4.0 * spacing[0]
                + geometry.axis_y[0] * 3.0 * spacing[1]
                + geometry.axis_z[0] * 2.0 * spacing[2],
            origin[1]
                + geometry.axis_x[1] * 4.0 * spacing[0]
                + geometry.axis_y[1] * 3.0 * spacing[1]
                + geometry.axis_z[1] * 2.0 * spacing[2],
            origin[2]
                + geometry.axis_x[2] * 4.0 * spacing[0]
                + geometry.axis_y[2] * 3.0 * spacing[1]
                + geometry.axis_z[2] * 2.0 * spacing[2],
        ];
        for axis in 0..3 {
            assert!((corner[axis] - expected_corner[axis]).abs() < 1e-9);
        }
        for voxel in [
            [0.0, 0.0, 0.0],
            [2.25, 1.5, 0.75],
            [4.0, 3.0, 2.0],
            [1.0, 2.0, 1.0],
        ] {
            let patient = geometry.voxel_to_patient(voxel);
            let back = geometry.patient_to_voxel(patient);
            for axis in 0..3 {
                assert!((back[axis] - voxel[axis]).abs() < 1e-9);
            }
        }
        assert_eq!(geometry.nearest_voxel_index(origin), Some([0, 0, 0]));
        assert_eq!(
            geometry.nearest_voxel_index(geometry.voxel_to_patient([2.4, 1.6, 0.9])),
            Some([2, 2, 1])
        );

        // Plane axes and spacing adapt to swapped/reversed IOP.
        let sagittal = geometry.plane_geometry(PlaneKind::Sagittal, 0).unwrap();
        let coronal = geometry.plane_geometry(PlaneKind::Coronal, 0).unwrap();
        let axial = geometry.plane_geometry(PlaneKind::Axial, 0).unwrap();
        assert!((sagittal.column_dir()[2]).abs() < 1e-9);
        assert!(sagittal.row_dir()[2] < -0.99);
        assert!(coronal.row_dir()[2] < -0.99);
        assert_eq!(axial.columns, dimensions[0]);
        assert_eq!(axial.rows, dimensions[1]);
        assert_eq!(axial.row_spacing_mm, spacing[1]);
        assert_eq!(axial.column_spacing_mm, spacing[0]);
        assert_eq!(sagittal.rows, dimensions[2]);
        assert_eq!(sagittal.row_spacing_mm, spacing[2]);
        assert_eq!(coronal.rows, dimensions[2]);
        assert_eq!(coronal.row_spacing_mm, spacing[2]);
        // Columns of a grid section follow whichever in-plane volume axis
        // it was given; spacing comes from that same axis.
        let spacing_for_direction = |dir: [f64; 3]| -> f64 {
            if dot(dir, geometry.axis_x).abs() > dot(dir, geometry.axis_y).abs() {
                spacing[0]
            } else {
                spacing[1]
            }
        };
        assert!(
            (sagittal.column_spacing_mm - spacing_for_direction(sagittal.column_dir())).abs()
                < 1e-12
        );
        assert!(
            (coronal.column_spacing_mm - spacing_for_direction(coronal.column_dir())).abs() < 1e-12
        );
        assert_eq!(sagittal.oblique, false);
        assert_eq!(coronal.oblique, false);
        assert_eq!(axial.orientation, orientation);
    }
}

#[test]
fn anatomical_axes_swap_only_for_permuted_axial_stacks() {
    let x = [-1.0, 0.0, 0.0];
    let y = [0.0, 1.0, 0.0];
    let z = [0.0, 0.0, 1.0];
    assert_eq!(anatomical_plane_axes(&[y, x, z]), ((1, 0), (0, 1)));
    assert_eq!(anatomical_plane_axes(&[x, y, z]), ((0, 1), (1, 0)));
    assert_eq!(anatomical_plane_axes(&[y, z, x]), ((0, 1), (1, 0)));
}

#[test]
fn swapped_axes_map_sagittal_to_patient_x_and_coronal_to_patient_y() {
    // Grid x = patient +Y, grid y = patient +X, grid z = patient -Z.
    let orientation = [0.0, 1.0, 0.0, 1.0, 0.0, 0.0];
    let series = synthetic_series([4, 5, 3], [0.6, 0.8, 1.5], [10.0, 20.0, 30.0], orientation);
    let geometry = VolumeGeometry::from_series(&series).unwrap();
    assert!(!geometry.oblique);
    // Sagittal normal is patient X (grid y), columns along patient Y.
    let sagittal = geometry.plane_geometry(PlaneKind::Sagittal, 0).unwrap();
    assert_eq!(geometry.plane_dimension(PlaneKind::Sagittal), 5);
    assert!((sagittal.column_dir()[1] - 1.0).abs() < 1e-9);
    assert!(sagittal.row_dir()[2] < -0.99);
    assert!((sagittal.normal[0].abs() - 1.0).abs() < 1e-9);
    assert_eq!(sagittal.columns, 4);
    assert_eq!(sagittal.rows, 3);
    // Coronal normal is patient Y (grid x), columns along patient X.
    let coronal = geometry.plane_geometry(PlaneKind::Coronal, 0).unwrap();
    assert_eq!(geometry.plane_dimension(PlaneKind::Coronal), 4);
    assert!((coronal.column_dir()[0] - 1.0).abs() < 1e-9);
    assert_eq!(coronal.columns, 5);
    assert_eq!(coronal.rows, 3);
    // Voxel→patient uses the swapped IOP, not the grid index order.
    let origin = geometry.voxel_to_patient([0.0, 0.0, 0.0]);
    let x_step = geometry.voxel_to_patient([1.0, 0.0, 0.0]);
    let y_step = geometry.voxel_to_patient([0.0, 1.0, 0.0]);
    assert!((x_step[1] - origin[1] - 0.6).abs() < 1e-9);
    assert!((y_step[0] - origin[0] - 0.8).abs() < 1e-9);
}

#[test]
fn oblique_grid_is_flagged_and_tilt_tolerance_has_two_sides() {
    let rotate_z = |deg: f64| -> [f64; 6] {
        let angle = deg.to_radians();
        let (s, c) = angle.sin_cos();
        [c, s, 0.0, -s, c, 0.0]
    };
    let build =
        |deg: f64| synthetic_series([3, 3, 2], [1.0, 1.0, 1.0], [0.0, 0.0, 0.0], rotate_z(deg));
    let inside = VolumeGeometry::from_series(&build(GRID_ALIGNMENT_TOLERANCE_DEG * 0.5)).unwrap();
    assert!(!inside.oblique);
    assert!((inside.tilt_deg - GRID_ALIGNMENT_TOLERANCE_DEG * 0.5).abs() < 1e-6);
    let outside = VolumeGeometry::from_series(&build(GRID_ALIGNMENT_TOLERANCE_DEG * 2.0)).unwrap();
    assert!(outside.oblique);
    assert!((outside.tilt_deg - GRID_ALIGNMENT_TOLERANCE_DEG * 2.0).abs() < 1e-6);
    let plane = outside.plane_geometry(PlaneKind::Sagittal, 0).unwrap();
    assert!(plane.oblique);
    assert_eq!(plane.tilt_deg, outside.tilt_deg);
}

#[test]
fn planes_sample_integer_hu_and_intersect_in_one_voxel() {
    let dimensions = [5usize, 4, 3];
    let spacing = [0.6_f64, 0.8, 1.5];
    let origin = [10.0_f64, 20.0, 30.0];
    let orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let (volume, value) = synthetic_volume(dimensions, spacing, origin, orientation);
    for z in 0..dimensions[2] {
        let pixels = volume.plane_pixels(PlaneKind::Axial, z).unwrap();
        assert_eq!(pixels.len(), dimensions[0] * dimensions[1]);
        for y in 0..dimensions[1] {
            for x in 0..dimensions[0] {
                let expected = value([x, y, z]);
                assert_eq!(pixels[y * dimensions[0] + x], expected);
                assert_eq!(volume.hu_at_index([x, y, z]), Some(expected));
            }
        }
    }
    for kind in [PlaneKind::Sagittal, PlaneKind::Coronal] {
        for index in 0..volume.plane_dimension(kind) {
            let plane = volume.plane_geometry(kind, index).unwrap();
            let pixels = volume.plane_pixels(kind, index).unwrap();
            assert_eq!(pixels.len(), plane.columns * plane.rows);
            for row in 0..plane.rows {
                for column in 0..plane.columns {
                    let patient = plane.pixel_patient_position(column as f64, row as f64);
                    let voxel = volume.geometry.patient_to_voxel(patient);
                    let rounded = [
                        voxel[0].round() as usize,
                        voxel[1].round() as usize,
                        voxel[2].round() as usize,
                    ];
                    for axis in 0..3 {
                        assert!((voxel[axis] - rounded[axis] as f64).abs() < 1e-9);
                    }
                    assert_eq!(pixels[row * plane.columns + column], value(rounded));
                    assert_eq!(
                        volume.plane_pixel_hu(kind, index, column, row),
                        Some(value(rounded))
                    );
                }
            }
        }
    }
    // Three orthogonal planes intersect in one voxel with the same HU.
    for voxel in [[0, 0, 0], [2, 1, 1], [4, 3, 2], [1, 2, 0]] {
        let world =
            volume
                .geometry
                .voxel_to_patient([voxel[0] as f64, voxel[1] as f64, voxel[2] as f64]);
        let expected = value(voxel);
        for kind in PlaneKind::ALL {
            let index = volume.geometry.plane_index_for_voxel(kind, voxel).unwrap();
            let plane = volume.plane_geometry(kind, index).unwrap();
            let pixel = plane.patient_to_pixel(world);
            let column = pixel[0].round() as usize;
            let row = pixel[1].round() as usize;
            assert!((pixel[0] - column as f64).abs() < 1e-9);
            assert!((pixel[1] - row as f64).abs() < 1e-9);
            let at_pixel = plane.pixel_patient_position(column as f64, row as f64);
            for axis in 0..3 {
                assert!((at_pixel[axis] - world[axis]).abs() < 1e-9);
            }
            assert_eq!(
                volume.plane_pixel_hu(kind, index, column, row),
                Some(expected)
            );
        }
    }
    assert!(volume.plane_geometry(PlaneKind::Axial, 3).is_none());
    assert!(volume.plane_geometry(PlaneKind::Sagittal, 5).is_none());
    assert!(volume.plane_geometry(PlaneKind::Coronal, 4).is_none());
    assert_eq!(volume.geometry.plane_geometry(PlaneKind::Axial, 99), None);
}

#[test]
fn nearest_source_frame_uses_actual_projection_and_smaller_index_on_tie() {
    let orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    // Slightly irregular within tolerance moves projections off the grid.
    let frames = vec![
        frame_with_geometry(
            "a",
            [0.0, 0.0, 0.0],
            orientation,
            [1.0, 1.0],
            2,
            2,
            Some(10),
            0.0,
        ),
        frame_with_geometry(
            "b",
            [0.0002, 0.0, 1.0],
            orientation,
            [1.0, 1.0],
            2,
            2,
            Some(20),
            1.0,
        ),
        frame_with_geometry(
            "c",
            [0.0004, 0.0, 2.0],
            orientation,
            [1.0, 1.0],
            2,
            2,
            Some(30),
            2.0,
        ),
    ];
    let geometry = VolumeGeometry::from_series(&series_with(frames)).unwrap();
    // Raw z=0.4 is closer to actual projection 0.0002 than 1.0002.
    assert_eq!(
        geometry.nearest_source_frame_index([0.0, 0.0, 0.4]),
        Some(0)
    );
    assert_eq!(
        geometry.nearest_source_frame_index([0.0, 0.0, 0.8]),
        Some(1)
    );
    // Exact tie between frames 0 and 1 chooses the smaller index.
    let p0 = geometry.source_projection(0).unwrap();
    let p1 = geometry.source_projection(1).unwrap();
    assert_eq!(
        geometry.nearest_source_frame_index([0.0, 0.0, (p0 + p1) * 0.5]),
        Some(0)
    );
    assert_eq!(
        geometry.nearest_source_frame_index([f64::NAN, 0.0, 0.0]),
        None
    );
    assert_eq!(geometry.source_positions.len(), 3);
}

#[test]
#[ignore = "release timing probe for the 512x512x341 synthetic volume"]
fn n11b_large_plane_sampling_timing() {
    let dimensions = [512usize, 512, 341];
    let spacing = [0.6_f64, 0.8, 1.25];
    let origin = [0.0_f64; 3];
    let orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let series = synthetic_series(dimensions, spacing, origin, orientation);
    let geometry = VolumeGeometry::from_series(&series).unwrap();
    let [columns, rows, slices] = dimensions;
    let mut hu = Vec::with_capacity(columns * rows * slices);
    for z in 0..slices {
        for y in 0..rows {
            for x in 0..columns {
                hu.push(1000.0 + 100.0 * x as f64 + 10.0 * y as f64 + z as f64 + 0.25);
            }
        }
    }
    let volume = MprVolume::new(geometry, hu).unwrap();
    for (kind, index) in [
        (PlaneKind::Axial, 170),
        (PlaneKind::Sagittal, 256),
        (PlaneKind::Coronal, 256),
    ] {
        let plane = volume.plane_geometry(kind, index).unwrap();
        let mut times = Vec::new();
        for _ in 0..crate::timing::RUNS {
            let started = std::time::Instant::now();
            let pixels = volume.plane_pixels(kind, index).unwrap();
            times.push(started.elapsed().as_micros());
            assert_eq!(pixels.len(), plane.columns * plane.rows);
        }
        println!(
            "N11B_LARGE kind={kind:?} index={index} pixels={} {}",
            plane.columns * plane.rows,
            crate::timing::summary(&times)
        );
    }
}

#[test]
#[ignore = "release timing and storage probe for the 512x512x341 synthetic volume"]
fn n11e_large_storage_and_plane_sampling_timing() {
    let dimensions = [512usize, 512, 341];
    let spacing = [0.6_f64, 0.8, 1.25];
    let origin = [0.0_f64; 3];
    let orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let series = synthetic_series(dimensions, spacing, origin, orientation);
    let geometry = VolumeGeometry::from_series(&series).unwrap();
    let [columns, rows, slices] = dimensions;
    let mut builder = HuStoreBuilder::new(dimensions).unwrap();
    for z in 0..slices {
        let mut frame = Vec::with_capacity(columns * rows);
        for y in 0..rows {
            for x in 0..columns {
                frame.push(1000.0 + 100.0 * x as f64 + 10.0 * y as f64 + z as f64 + 0.25);
            }
        }
        builder.push_frame(&frame).unwrap();
    }
    let volume = MprVolume::from_store(geometry, builder.finish()).unwrap();
    println!(
        "N11E_STORAGE voxels={} data_bytes={} metadata_bytes={} total_bytes={} format0={:?}",
        volume.voxel_count().unwrap(),
        volume.data_bytes(),
        volume.metadata_bytes(),
        volume.bytes_used(),
        volume.frame_format(0)
    );
    for (kind, index) in [
        (PlaneKind::Axial, 170),
        (PlaneKind::Sagittal, 256),
        (PlaneKind::Coronal, 256),
    ] {
        let plane = volume.plane_geometry(kind, index).unwrap();
        let mut times = Vec::new();
        for _ in 0..crate::timing::RUNS {
            let started = std::time::Instant::now();
            let pixels = volume.plane_pixels(kind, index).unwrap();
            times.push(started.elapsed().as_micros());
            assert_eq!(pixels.len(), plane.columns * plane.rows);
        }
        println!(
            "N11E_LARGE kind={kind:?} index={index} pixels={} {}",
            plane.columns * plane.rows,
            crate::timing::summary(&times)
        );
    }
}

#[test]
#[ignore = "needs synthetic fixtures: set KDDV_N04_FIXTURES to the fixture root"]
fn external_synthetic_mpr_geometry_direction_step_im_and_hu() {
    use crate::dicom::load_path;
    use crate::series::index_directory;
    let root = std::env::var_os("KDDV_N04_FIXTURES").expect("KDDV_N04_FIXTURES is not set");
    let root = PathBuf::from(root);
    for (name, reversed) in [("mpr-superior", false), ("mpr-inferior", true)] {
        let catalog = index_directory(&root.join(name)).expect("index fixture");
        assert_eq!(catalog.skipped, 0);
        assert_eq!(catalog.series.len(), 1);
        let series = &catalog.series[0];
        let geometry = VolumeGeometry::from_series(series).expect("mpr geometry");
        assert_eq!(geometry.dimensions, [64, 64, 64]);
        assert!((geometry.spacing_mm[2] - 1.25).abs() < 1e-9);
        assert_eq!(
            geometry.oblique, reversed,
            "{name} orientation={:?} tilt={}",
            geometry.source_orientation, geometry.tilt_deg
        );
        if reversed {
            assert!(geometry.tilt_deg > 30.0);
        } else {
            assert_eq!(geometry.tilt_deg, 0.0);
        }
        let mut hu = Vec::with_capacity(64 * 64 * 64);
        for frame in &series.frames {
            let image = load_path(&frame.path).expect("decode frame");
            assert_eq!(image.columns(), frame.columns);
            assert_eq!(image.rows(), frame.rows);
            assert_eq!(image.pixel_spacing(), frame.pixel_spacing);
            hu.extend_from_slice(image.hu());
        }
        let volume = MprVolume::new(geometry, hu).expect("volume length");
        let geometry = &volume.geometry;

        // Generator formula: HU = 920 + 5*instance + x/8 + y/8 - 1024.
        for frame_index in [0usize, 1, 31, 62, 63] {
            let frame = &series.frames[frame_index];
            let instance = frame.instance_number.expect("generator Im");
            assert_eq!(
                instance,
                if reversed {
                    64 - frame_index
                } else {
                    frame_index + 1
                } as i64
            );
            for (x, y) in [(0usize, 0usize), (7, 0), (8, 15), (63, 63)] {
                let expected =
                    920.0 + 5.0 * instance as f64 + (x / 8) as f64 + (y / 8) as f64 - 1024.0;
                let got = volume.hu_at_index([x, y, frame_index]).expect("voxel");
                assert!(
                    (got - expected).abs() < 1e-9,
                    "{name} {x}/{y}/{frame_index}"
                );
            }
        }

        // Source plane exactly preserves frame order, orientation and IPP.
        for z in [0usize, 1, 63] {
            let plane = volume.plane_geometry(PlaneKind::Axial, z).unwrap();
            assert_eq!(plane.position, series.frames[z].position);
            assert_eq!(plane.orientation, series.frames[z].orientation);
            assert_eq!(plane.column_spacing_mm, series.frames[z].pixel_spacing[1]);
            assert_eq!(plane.row_spacing_mm, series.frames[z].pixel_spacing[0]);
            let instance = series.frames[z].instance_number.unwrap();
            let pixels = volume.plane_pixels(PlaneKind::Axial, z).unwrap();
            assert_eq!(pixels[0], 920.0 + 5.0 * instance as f64 - 1024.0);
        }

        // Orthogonal planes: 1.25 mm slice spacing, head at top, no
        // mirroring, and nearest source frame gives Im from FrameRef.
        for kind in [PlaneKind::Sagittal, PlaneKind::Coronal] {
            let plane = volume.plane_geometry(kind, 0).unwrap();
            assert!((plane.row_spacing_mm - 1.25).abs() < 1e-9);
            assert_eq!(plane.rows, 64);
            assert_eq!(plane.columns, 64);
            // Row direction points downward toward the feet (patient -Z).
            assert!(plane.row_dir()[2] < -0.1, "{name} {kind:?}");
            let pixels = volume.plane_pixels(kind, 0).unwrap();
            let top = pixels[0];
            let bottom = pixels[63 * plane.columns];
            assert!(top > bottom + 200.0, "{name} {kind:?}: {top} vs {bottom}");
            let top_point = plane.pixel_patient_position(0.0, 0.0);
            let bottom_point = plane.pixel_patient_position(0.0, 63.0);
            let top_frame = geometry
                .nearest_source_frame_index(top_point)
                .expect("top frame");
            let bottom_frame = geometry
                .nearest_source_frame_index(bottom_point)
                .expect("bottom frame");
            assert_eq!(series.frames[top_frame].instance_number, Some(64));
            assert_eq!(series.frames[bottom_frame].instance_number, Some(1));
            // The top row is the brightest (instance 64), the bottom is
            // instance 1: HU matches the generator formula at the center.
            let top_expected = 920.0 + 5.0 * 64.0 - 1024.0;
            assert!((top - top_expected).abs() < 1e-9, "{name} {kind:?}");
            let bottom_expected = 920.0 + 5.0 * 1.0 - 1024.0;
            assert!((bottom - bottom_expected).abs() < 1e-9, "{name} {kind:?}");
        }
    }
}

fn affine_hu(patient: [f64; 3], coeff: [f64; 3], base: f64) -> f64 {
    base + coeff[0] * patient[0] + coeff[1] * patient[1] + coeff[2] * patient[2]
}

fn variable_shifted_frames(orientation: [f64; 6]) -> Vec<FrameRef> {
    let columns = 4usize;
    let rows = 3usize;
    let pixel_spacing = [0.7_f64, 0.9];
    let origin = [10.0_f64, 20.0, 30.0];
    let column = [orientation[0], orientation[1], orientation[2]];
    let row = [orientation[3], orientation[4], orientation[5]];
    let normal = orientation_vectors(orientation).expect("orientation").2;
    let depths = [0.0_f64, 1.25, 3.75, 5.0];
    let laterals = [[0.0_f64, 0.0], [0.35, -0.15], [0.7, -0.3], [1.05, -0.45]];
    let mut frames = Vec::new();
    for (index, (&depth, lateral)) in depths.iter().zip(laterals.iter()).enumerate() {
        let lateral = *lateral;
        let mut position = origin;
        for axis in 0..3 {
            position[axis] +=
                normal[axis] * depth + column[axis] * lateral[0] + row[axis] * lateral[1];
        }
        frames.push(frame_with_geometry(
            &format!("shift-{index}"),
            position,
            orientation,
            pixel_spacing,
            rows,
            columns,
            Some(100 + index as i64),
            depth,
        ));
    }
    frames
}

fn stack_with_linear_store(
    frames: Vec<FrameRef>,
    coeff: [f64; 3],
    base: f64,
) -> (SliceStack, HuStore) {
    let stack = SliceStack::from_series(&series_with(frames)).expect("stack");
    let columns = stack.frames[0].columns;
    let rows = stack.frames[0].rows;
    let mut builder = HuStoreBuilder::new([columns, rows, stack.len()]).unwrap();
    for frame in &stack.frames {
        let mut values = Vec::with_capacity(columns * rows);
        for row in 0..rows {
            for column in 0..columns {
                let patient = frame
                    .pixel_to_patient(column as f64, row as f64)
                    .expect("pixel patient");
                values.push(affine_hu(patient, coeff, base));
            }
        }
        builder.push_frame(&values).unwrap();
    }
    (stack, builder.finish())
}

fn plane_point(spec: &PlaneSampleSpec, column: usize, row: usize) -> [f64; 3] {
    let mut point = spec.origin;
    for axis in 0..3 {
        point[axis] += spec.column_dir[axis] * column as f64 * spec.column_step_mm
            + spec.row_dir[axis] * row as f64 * spec.row_step_mm;
    }
    point
}

#[test]
fn n11h_patient_sampling_matches_linear_constant_and_bright_voxel_phantoms() {
    let coeff = [0.75_f64, -0.5, 0.125];
    let base = 17.25_f64;
    for orientation in [
        [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        [1.0, 0.0, 0.0, 0.0, -1.0, 0.0],
    ] {
        let frames = variable_shifted_frames(orientation);
        let (stack, store) = stack_with_linear_store(frames, coeff, base);
        let sampler = StackSampler::new(&stack, &store).expect("sampler");
        let columns = stack.frames[0].columns;
        let rows = stack.frames[0].rows;

        for z in 0..stack.len() {
            for y in 0..rows {
                for x in 0..columns {
                    let patient = stack.pixel_to_patient(z, x as f64, y as f64).unwrap();
                    let expected = store.hu_at_index([x, y, z]).unwrap();
                    let actual = sampler.sample_patient(patient).expect("exact node");
                    assert_eq!(
                        actual.to_bits(),
                        expected.to_bits(),
                        "{orientation:?} node {x}/{y}/{z}"
                    );
                }
            }
        }

        let frame0 = &stack.frames[0];
        let depth = 1.25 + 0.6;
        let column = 1.2;
        let row = 1.2;
        let mut patient = stack.origin;
        for axis in 0..3 {
            patient[axis] += stack.normal[axis] * depth
                + frame0.column_dir[axis] * column * frame0.column_spacing_mm()
                + frame0.row_dir[axis] * row * frame0.row_spacing_mm();
        }
        let actual = sampler.sample_patient(patient).expect("interpolated point");
        let expected = affine_hu(patient, coeff, base);
        assert!(
            (actual - expected).abs() <= 1e-9,
            "{orientation:?} linear interpolation: {actual} vs {expected}"
        );
        let mut midpoint_patient = patient;
        for axis in 0..3 {
            midpoint_patient[axis] += stack.normal[axis] * (2.5 - depth);
        }
        let equal_weight_value = affine_hu(midpoint_patient, coeff, base);
        assert!(
            (actual - equal_weight_value).abs() > 0.01,
            "{orientation:?} equal weights must not be used for unequal steps"
        );

        let first_corner = stack.pixel_to_patient(0, 0.0, 0.0).unwrap();
        assert_eq!(
            sampler
                .sample_patient(first_corner)
                .expect("first corner")
                .to_bits(),
            store.hu_at_index([0, 0, 0]).unwrap().to_bits()
        );
        let last = stack.len() - 1;
        let last_corner = stack
            .pixel_to_patient(last, (columns - 1) as f64, (rows - 1) as f64)
            .unwrap();
        assert_eq!(
            sampler
                .sample_patient(last_corner)
                .expect("last corner")
                .to_bits(),
            store
                .hu_at_index([columns - 1, rows - 1, last])
                .unwrap()
                .to_bits()
        );

        let local_column = columns as f64 - 1.0;
        let mut edge_patient = frame0.pixel_to_patient(local_column, 0.0).unwrap();
        for axis in 0..3 {
            edge_patient[axis] += stack.normal[axis] * 0.5;
        }
        let edge_actual = sampler
            .sample_patient(edge_patient)
            .expect("edge between frames");
        let edge_expected = affine_hu(edge_patient, coeff, base);
        assert!(
            (edge_actual - edge_expected).abs() <= 1e-9,
            "{orientation:?} edge interpolation: {edge_actual} vs {edge_expected}"
        );
        let frame_edge = frame0.pixel_to_patient(local_column, 0.5).unwrap();
        let frame_edge_actual = sampler
            .sample_patient(frame_edge)
            .expect("fractional row on max column edge");
        let frame_edge_expected = affine_hu(frame_edge, coeff, base);
        assert!(
            (frame_edge_actual - frame_edge_expected).abs() <= 1e-9,
            "{orientation:?} frame edge: {frame_edge_actual} vs {frame_edge_expected}"
        );

        let outside_column = frame0.pixel_to_patient(-0.01, 1.0).unwrap();
        assert_eq!(sampler.sample_patient(outside_column), None);
        let outside_row = frame0.pixel_to_patient(1.0, rows as f64 + 0.01).unwrap();
        assert_eq!(sampler.sample_patient(outside_row), None);
        let mut before_depth = first_corner;
        let mut after_depth = last_corner;
        for axis in 0..3 {
            before_depth[axis] -= stack.normal[axis] * 0.01;
            after_depth[axis] += stack.normal[axis] * 0.01;
        }
        assert_eq!(sampler.sample_patient(before_depth), None);
        assert_eq!(sampler.sample_patient(after_depth), None);
        assert_eq!(sampler.sample_patient([f64::NAN, 0.0, 0.0]), None);

        let node_patient = stack.pixel_to_patient(1, 1.0, 1.0).unwrap();
        let frame1 = &stack.frames[1];
        let mut near_patient = node_patient;
        for axis in 0..3 {
            near_patient[axis] += frame1.column_dir[axis] * 0.02 * frame1.column_spacing_mm();
        }
        let near_actual = sampler.sample_patient(near_patient).expect("near node");
        let near_expected = affine_hu(near_patient, coeff, base);
        let node_actual = sampler.sample_patient(node_patient).expect("node");
        assert!((near_actual - near_expected).abs() <= 1e-9);
        assert!(
            (near_actual - node_actual).abs() > 1e-6,
            "{orientation:?} arbitrary point must not be rounded to a node"
        );
    }

    for value in [-1023.5_f64, 0.0_f64] {
        let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let (stack, store) = stack_with_linear_store(frames, [0.0; 3], value);
        let sampler = StackSampler::new(&stack, &store).expect("constant sampler");
        let patient = stack.pixel_to_patient(1, 1.2, 1.2).unwrap();
        let actual = sampler.sample_patient(patient).expect("constant point");
        assert!((actual - value).abs() <= 1e-9, "constant {value}: {actual}");
        let node = stack.pixel_to_patient(2, 2.0, 1.0).unwrap();
        assert_eq!(
            sampler
                .sample_patient(node)
                .expect("constant node")
                .to_bits(),
            store.hu_at_index([2, 1, 2]).unwrap().to_bits()
        );
    }

    let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let stack = SliceStack::from_series(&series_with(frames)).expect("bright stack");
    let columns = stack.frames[0].columns;
    let rows = stack.frames[0].rows;
    let mut frame_values = vec![vec![-1000.0_f64; columns * rows]; stack.len()];
    frame_values[1][columns + 2] = 23_456.5;
    let mut builder = HuStoreBuilder::new([columns, rows, stack.len()]).unwrap();
    for values in &frame_values {
        builder.push_frame(values).unwrap();
    }
    let store = builder.finish();
    let sampler = StackSampler::new(&stack, &store).expect("bright sampler");
    let bright_patient = stack.pixel_to_patient(1, 2.0, 1.0).unwrap();
    assert_eq!(
        sampler
            .sample_patient(bright_patient)
            .expect("bright node")
            .to_bits(),
        23_456.5_f64.to_bits()
    );
    let baseline_patient = stack.pixel_to_patient(1, 3.0, 1.0).unwrap();
    assert_eq!(
        sampler
            .sample_patient(baseline_patient)
            .expect("baseline node")
            .to_bits(),
        (-1000.0_f64).to_bits()
    );
    let mut midpoint = [0.0_f64; 3];
    for axis in 0..3 {
        midpoint[axis] = (bright_patient[axis] + baseline_patient[axis]) * 0.5;
    }
    let midpoint_actual = sampler.sample_patient(midpoint).expect("bright midpoint");
    let midpoint_expected = -1000.0 + (23_456.5 + 1000.0) * 0.5;
    assert!(
        (midpoint_actual - midpoint_expected).abs() <= 1e-9,
        "bright midpoint: {midpoint_actual} vs {midpoint_expected}"
    );
}

#[test]
fn n11h_shifted_stack_exact_frame_and_missing_neighbor_are_not_zero_mixed() {
    let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let (stack, store) = stack_with_linear_store(frames, [0.0; 3], -500.0);
    let sampler = StackSampler::new(&stack, &store).expect("sampler");
    assert_eq!(sampler.frame_count(), 4);

    let first_edge = stack.pixel_to_patient(0, 0.0, 1.0).unwrap();
    assert_eq!(
        sampler
            .sample_patient(first_edge)
            .expect("exact first frame without neighbor")
            .to_bits(),
        (-500.0_f64).to_bits()
    );
    let mut halfway = first_edge;
    for axis in 0..3 {
        halfway[axis] += stack.normal[axis] * 0.625;
    }
    assert_eq!(sampler.sample_patient(halfway), None);

    let last_edge = stack.pixel_to_patient(3, 0.0, 1.0).unwrap();
    assert_eq!(
        sampler
            .sample_patient(last_edge)
            .expect("exact last frame")
            .to_bits(),
        (-500.0_f64).to_bits()
    );
    let mut uncovered_last = last_edge;
    for axis in 0..3 {
        uncovered_last[axis] = stack.origin[axis]
            + stack.normal[axis] * 5.0
            + stack.frames[0].column_dir[axis] * 1.0
            + stack.frames[0].row_dir[axis] * 0.5;
    }
    assert_eq!(sampler.sample_patient(uncovered_last), None);
    let mut between = uncovered_last;
    for axis in 0..3 {
        between[axis] -= stack.normal[axis] * 0.75;
    }
    assert_eq!(sampler.sample_patient(between), None);
    let mut outside = last_edge;
    for axis in 0..3 {
        outside[axis] += stack.normal[axis] * 0.01;
    }
    assert_eq!(sampler.sample_patient(outside), None);
}

#[test]
fn n11h_plane_sampling_analytic_mask_partial_full_empty_and_wc_independent() {
    let coeff = [0.75_f64, -0.5, 0.125];
    let base = 17.25_f64;
    let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let (stack, store) = stack_with_linear_store(frames, coeff, base);
    let store_bytes = store.bytes_used();
    let sampler = StackSampler::new(&stack, &store).expect("sampler");
    let cancel = CancelFlag::new();
    let spec = PlaneSampleSpec {
        origin: [11.0, 20.0, 29.5],
        column_dir: [0.0, 0.0, 1.0],
        row_dir: [0.0, 1.0, 0.0],
        column_step_mm: 0.5,
        row_step_mm: 0.35,
        columns: 12,
        rows: 6,
    };
    let plane = sampler.sample_plane(&spec, &cancel).expect("partial plane");
    assert_eq!(plane.len(), 12 * 6);
    assert_eq!(plane.mask.len(), 72);
    assert_eq!(plane.mask.valid_count() + plane.mask.invalid_count(), 72);
    assert!(plane.mask.valid_count() > 0);
    assert!(plane.mask.invalid_count() > 0);
    assert!(!plane.is_valid(0, 0));
    assert_eq!(plane.hu_at(0, 0), None);
    assert_eq!(plane.hu_at(11, 0), None);
    assert!(!plane.mask.is_valid(72));
    assert_eq!(plane.hu_at(12, 0), None);
    assert_eq!(plane.hu_at(0, 6), None);
    for row in 0..spec.rows {
        for column in 0..spec.columns {
            let index = row * spec.columns + column;
            let patient = plane_point(&spec, column, row);
            let point = sampler.sample_patient(patient);
            assert_eq!(
                plane.mask.is_valid(index),
                point.is_some(),
                "mask mismatch at {column}/{row}"
            );
            match point {
                Some(point_value) => {
                    let value = plane.hu_at(column, row).expect("valid HU");
                    let analytic = affine_hu(patient, coeff, base);
                    assert!(
                        (value - analytic).abs() <= 1e-8,
                        "plane HU at {column}/{row}: {value} vs {analytic}"
                    );
                    assert!(
                        (point_value - analytic).abs() <= 1e-8,
                        "point HU at {column}/{row}: {point_value} vs {analytic}"
                    );
                }
                None => assert_eq!(plane.hu_at(column, row), None),
            }
        }
    }

    let full_spec = PlaneSampleSpec {
        origin: [11.5, 20.5, 30.2],
        column_dir: [0.0, 0.0, 1.0],
        row_dir: [0.0, 1.0, 0.0],
        column_step_mm: 0.5,
        row_step_mm: 0.1,
        columns: 9,
        rows: 1,
    };
    let full = sampler
        .sample_plane(&full_spec, &cancel)
        .expect("full plane");
    assert!(full.mask.all_valid());
    assert_eq!(full.mask.invalid_count(), 0);
    for column in 0..full_spec.columns {
        let patient = plane_point(&full_spec, column, 0);
        let value = full.hu_at(column, 0).expect("full HU");
        let analytic = affine_hu(patient, coeff, base);
        assert!((value - analytic).abs() <= 1e-8);
    }

    let empty_spec = PlaneSampleSpec {
        origin: [100.0, 100.0, 100.0],
        column_dir: [0.0, 0.0, 1.0],
        row_dir: [0.0, 1.0, 0.0],
        column_step_mm: 0.5,
        row_step_mm: 0.35,
        columns: 4,
        rows: 2,
    };
    let empty = sampler
        .sample_plane(&empty_spec, &cancel)
        .expect("empty plane");
    assert_eq!(empty.mask.valid_count(), 0);
    assert_eq!(empty.mask.invalid_count(), 8);
    for row in 0..empty_spec.rows {
        for column in 0..empty_spec.columns {
            assert_eq!(empty.hu_at(column, row), None);
        }
    }

    let before_values = plane.values.clone();
    let before_mask = plane.mask.clone();
    let window_a = crate::LinearWindow::new(400.0, 40.0).unwrap();
    let window_b = crate::LinearWindow::new(1.0, -1000.0).unwrap();
    let mut gray_a = Vec::new();
    let mut gray_b = Vec::new();
    for index in 0..plane.len() {
        if plane.mask.is_valid(index) {
            let value = plane.values[index];
            gray_a.push(window_a.gray(value));
            gray_b.push(window_b.gray(value));
        } else {
            gray_a.push(0);
            gray_b.push(0);
        }
    }
    assert_eq!(gray_a.len(), plane.len());
    assert_eq!(gray_b.len(), plane.len());
    assert_ne!(gray_a, gray_b);
    assert_eq!(plane.mask, before_mask);
    for (after, before) in plane.values.iter().zip(&before_values) {
        assert_eq!(after.to_bits(), before.to_bits());
    }
    let repeat = sampler.sample_plane(&spec, &cancel).expect("repeat plane");
    assert_eq!(repeat.mask, plane.mask);
    for (after, before) in repeat.values.iter().zip(&plane.values) {
        assert_eq!(after.to_bits(), before.to_bits());
    }
    assert_eq!(store.bytes_used(), store_bytes);

    let zero_frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let (zero_stack, zero_store) = stack_with_linear_store(zero_frames, [0.0; 3], 0.0);
    let zero_sampler = StackSampler::new(&zero_stack, &zero_store).expect("zero sampler");
    let zero_plane = zero_sampler
        .sample_plane(&spec, &cancel)
        .expect("zero plane");
    assert_eq!(zero_plane.mask, plane.mask);
    assert!(zero_plane.mask.valid_count() > 0);
    for row in 0..spec.rows {
        for column in 0..spec.columns {
            match zero_plane.hu_at(column, row) {
                Some(value) => assert_eq!(value.to_bits(), 0.0_f64.to_bits()),
                None => assert!(!zero_plane.mask.is_valid(row * spec.columns + column)),
            }
        }
    }
}

#[test]
fn n11h_mixed_store_all_nodes_bitwise_and_source_planes() {
    let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let stack = SliceStack::from_frames(&frames).expect("stack");
    let columns = stack.frames[0].columns;
    let rows = stack.frames[0].rows;
    let slices = stack.len();
    let values_by_frame = [
        vec![
            -32768.0, 32767.0, -1000.0, 0.0, 40.0, -1.0, 100.0, -20.0, 3.0, 0.0, 32767.0, -32768.0,
        ],
        vec![
            -0.0, 0.5, 32768.0, -1.5, 1024.25, 0.0, -999.5, 0.25, 1.0, -0.0, 0.5, 32767.0,
        ],
        vec![
            0.1,
            1.0,
            f64::from_bits(1.0_f64.to_bits() + 1),
            16777217.0,
            -999.5,
            40.0,
            -0.0,
            0.3,
            2.0e-7,
            123456.789,
            -0.1,
            1.0,
        ],
        vec![
            f64::from_bits(0x7ff8_0000_0000_0001),
            f64::INFINITY,
            f64::NEG_INFINITY,
            0.1,
            16777217.0,
            -32768.0,
            0.5,
            -0.0,
            1.0,
            2.0,
            -3.0,
            4.0,
        ],
    ];
    let formats = [HuFormat::I16, HuFormat::F32, HuFormat::F64, HuFormat::F64];
    let mut builder = HuStoreBuilder::new([columns, rows, slices]).unwrap();
    for (values, expected) in values_by_frame.iter().zip(formats) {
        assert_eq!(values.len(), columns * rows);
        assert_eq!(builder.push_frame(values).unwrap(), expected);
    }
    let store = builder.finish();
    let sampler = StackSampler::new(&stack, &store).expect("mixed sampler");
    let mut nodes = 0usize;
    for z in 0..slices {
        for y in 0..rows {
            for x in 0..columns {
                let patient = stack.pixel_to_patient(z, x as f64, y as f64).unwrap();
                let expected = store.hu_at_index([x, y, z]).unwrap();
                let actual = sampler.sample_patient(patient).expect("mixed node");
                assert_eq!(
                    actual.to_bits(),
                    expected.to_bits(),
                    "mixed point node {x}/{y}/{z}"
                );
                nodes += 1;
            }
        }
    }
    assert_eq!(nodes, columns * rows * slices);
    let cancel = CancelFlag::new();
    for z in 0..slices {
        let frame = &stack.frames[z];
        let spec = PlaneSampleSpec {
            origin: frame.position,
            column_dir: frame.column_dir,
            row_dir: frame.row_dir,
            column_step_mm: frame.column_spacing_mm(),
            row_step_mm: frame.row_spacing_mm(),
            columns,
            rows,
        };
        let plane = sampler
            .sample_plane(&spec, &cancel)
            .expect("source frame plane");
        assert!(plane.mask.all_valid(), "source plane {z} mask");
        for y in 0..rows {
            for x in 0..columns {
                let expected = store.hu_at_index([x, y, z]).unwrap();
                let actual = plane.hu_at(x, y).expect("source plane HU");
                assert_eq!(
                    actual.to_bits(),
                    expected.to_bits(),
                    "mixed plane node {x}/{y}/{z}"
                );
            }
        }
    }
}

#[test]
fn n11h_plane_limits_validation_cancel_and_mask_budget() {
    let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let stack = SliceStack::from_frames(&frames).expect("stack");
    let columns = stack.frames[0].columns;
    let rows = stack.frames[0].rows;
    let slices = stack.len();
    let mut builder = HuStoreBuilder::new([columns, rows, slices]).unwrap();
    for _ in 0..slices {
        builder.push_frame(&vec![0.0; columns * rows]).unwrap();
    }
    let store = builder.finish();
    let sampler = StackSampler::new(&stack, &store).expect("sampler");
    let valid_spec = PlaneSampleSpec {
        origin: stack.frames[0].position,
        column_dir: stack.frames[0].column_dir,
        row_dir: stack.frames[0].row_dir,
        column_step_mm: stack.frames[0].column_spacing_mm(),
        row_step_mm: stack.frames[0].row_spacing_mm(),
        columns,
        rows,
    };
    let cancel = CancelFlag::new();
    let plane = sampler
        .sample_plane(&valid_spec, &cancel)
        .expect("valid plane");
    assert!(plane.mask.all_valid());
    assert_eq!(plane.len(), columns * rows);
    let planned = plane_sample_bytes(columns, rows).expect("budget size");
    assert_eq!(
        planned,
        (columns * rows) * std::mem::size_of::<f64>() + std::mem::size_of::<u64>()
    );
    assert!(plane.bytes_used() >= planned);
    assert!(plane.mask.bytes_used() >= std::mem::size_of::<u64>());
    assert_eq!(plane_sample_bytes(usize::MAX, 2), None);

    let mut bad = valid_spec;
    bad.column_dir = [2.0, 0.0, 0.0];
    assert_eq!(
        sampler.sample_plane(&bad, &cancel).unwrap_err(),
        SampleError::InvalidPlane
    );
    bad = valid_spec;
    bad.row_dir = [1.0, 0.0, 0.0];
    assert_eq!(
        sampler.sample_plane(&bad, &cancel).unwrap_err(),
        SampleError::InvalidPlane
    );
    bad = valid_spec;
    bad.column_step_mm = 0.0;
    assert_eq!(
        sampler.sample_plane(&bad, &cancel).unwrap_err(),
        SampleError::InvalidPlane
    );
    bad = valid_spec;
    bad.row_step_mm = -1.0;
    assert_eq!(
        sampler.sample_plane(&bad, &cancel).unwrap_err(),
        SampleError::InvalidPlane
    );
    bad = valid_spec;
    bad.columns = 0;
    assert_eq!(
        sampler.sample_plane(&bad, &cancel).unwrap_err(),
        SampleError::InvalidPlane
    );
    bad = valid_spec;
    bad.origin = [f64::NAN, 0.0, 0.0];
    assert_eq!(
        sampler.sample_plane(&bad, &cancel).unwrap_err(),
        SampleError::InvalidPlane
    );

    let mut too_large = valid_spec;
    too_large.columns = MPR_MAX_PLANE_PIXELS + 1;
    too_large.rows = 1;
    assert_eq!(
        sampler.sample_plane(&too_large, &cancel).unwrap_err(),
        SampleError::PlaneTooLarge
    );
    let mut overflow = valid_spec;
    overflow.columns = usize::MAX;
    overflow.rows = 2;
    assert_eq!(
        sampler.sample_plane(&overflow, &cancel).unwrap_err(),
        SampleError::Overflow
    );
    let cancelled = CancelFlag::new();
    cancelled.cancel();
    assert_eq!(
        sampler.sample_plane(&valid_spec, &cancelled).unwrap_err(),
        SampleError::Cancelled
    );

    let mut wrong_builder = HuStoreBuilder::new([columns, rows, slices - 1]).unwrap();
    for _ in 0..(slices - 1) {
        wrong_builder
            .push_frame(&vec![0.0; columns * rows])
            .unwrap();
    }
    let wrong_store = wrong_builder.finish();
    assert_eq!(
        StackSampler::new(&stack, &wrong_store).err(),
        Some(SampleError::Geometry)
    );
}

#[test]
fn n11i0_sampled_plane_into_image_preserves_mask_spacing_and_bytes() {
    let coeff = [0.75_f64, -0.5, 0.125];
    let base = 17.25_f64;
    let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let (stack, store) = stack_with_linear_store(frames, coeff, base);
    let sampler = StackSampler::new(&stack, &store).expect("sampler");
    let cancel = CancelFlag::new();
    let spec = PlaneSampleSpec {
        origin: [11.0, 20.0, 29.5],
        column_dir: [0.0, 0.0, 1.0],
        row_dir: [0.0, 1.0, 0.0],
        column_step_mm: 0.5,
        row_step_mm: 0.35,
        columns: 12,
        rows: 6,
    };
    let plane = sampler.sample_plane(&spec, &cancel).expect("partial plane");
    assert!(plane.mask.valid_count() > 0);
    assert!(plane.mask.invalid_count() > 0);
    let expected: Vec<Option<u64>> = (0..plane.len())
        .map(|index| {
            plane
                .hu_at(index % spec.columns, index / spec.columns)
                .map(f64::to_bits)
        })
        .collect();
    let bytes = plane.bytes_used();
    let image = plane.into_image().expect("image");
    assert_eq!(image.columns(), spec.columns);
    assert_eq!(image.rows(), spec.rows);
    assert_eq!(
        image.pixel_spacing(),
        [spec.row_step_mm, spec.column_step_mm]
    );
    assert!(image.coverage().is_some());
    assert_eq!(image.bytes_used(), bytes);
    for row in 0..spec.rows {
        for column in 0..spec.columns {
            let index = row * spec.columns + column;
            assert_eq!(
                image.hu_at(column, row).map(f64::to_bits),
                expected[index],
                "HU mismatch at {column}/{row}"
            );
        }
    }

    // A fully covered sampled plane drops the mask entirely.
    let full_spec = PlaneSampleSpec {
        origin: stack.frames[0].position,
        column_dir: stack.frames[0].column_dir,
        row_dir: stack.frames[0].row_dir,
        column_step_mm: stack.frames[0].column_spacing_mm(),
        row_step_mm: stack.frames[0].row_spacing_mm(),
        columns: stack.frames[0].columns,
        rows: stack.frames[0].rows,
    };
    let full = sampler
        .sample_plane(&full_spec, &cancel)
        .expect("full plane");
    assert!(full.mask.all_valid());
    let full_image = full.into_image().expect("full image");
    assert!(full_image.coverage().is_none());
    for row in 0..full_spec.rows {
        for column in 0..full_spec.columns {
            let patient = plane_point(&full_spec, column, row);
            let expected = affine_hu(patient, coeff, base);
            let actual = full_image.hu_at(column, row).expect("covered HU");
            assert!((actual - expected).abs() <= 1e-8);
        }
    }

    // Invalid mask/value lengths and spacing are rejected by conversion.
    let bad_spec = PlaneSampleSpec {
        origin: [0.0; 3],
        column_dir: [1.0, 0.0, 0.0],
        row_dir: [0.0, 1.0, 0.0],
        column_step_mm: 1.0,
        row_step_mm: 1.0,
        columns: 2,
        rows: 2,
    };
    let bad_mask = PlaneMask::empty(3).expect("mask");
    let bad_plane = SampledPlane {
        spec: bad_spec,
        values: vec![0.0; 4],
        mask: bad_mask,
    };
    assert!(bad_plane.into_image().is_none());
    let wrong_values = SampledPlane {
        spec: bad_spec,
        values: vec![0.0; 3],
        mask: PlaneMask::empty(4).expect("mask"),
    };
    assert!(wrong_values.into_image().is_none());
    let zero_spacing = SampledPlane {
        spec: PlaneSampleSpec {
            row_step_mm: 0.0,
            ..bad_spec
        },
        values: vec![0.0; 4],
        mask: PlaneMask::empty(4).expect("mask"),
    };
    assert!(zero_spacing.into_image().is_none());
}

#[test]
fn n11i_sampled_volume_keeps_source_frames_and_masks_interpolated_sections() {
    let coeff = [0.75_f64, -0.5, 0.125];
    let base = 17.25_f64;
    let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let (stack, store) = stack_with_linear_store(frames, coeff, base);
    let expected_mean = stack.mean_step_mm;
    let expected_depths: Vec<f64> = stack.frames.iter().map(|frame| frame.depth_mm).collect();
    let sampled = SampledGeometry::from_stack(stack.clone()).expect("sampled geometry");
    assert_eq!(sampled.source_dimensions(), [4, 3, 4]);
    let volume = MprVolume::from_sampled_store(sampled, store).expect("sampled volume");
    assert!(volume.is_sampled());
    assert_eq!(volume.plane_dimension(PlaneKind::Axial), 4);

    let cancel = CancelFlag::new();
    for z in 0..4 {
        let plane = volume.plane_geometry(PlaneKind::Axial, z).unwrap();
        assert_eq!(plane.position, stack.frames[z].position);
        assert_eq!(plane.orientation, stack.frames[z].orientation);
        assert_eq!(plane.column_spacing_mm, stack.frames[z].column_spacing_mm());
        assert_eq!(plane.row_spacing_mm, stack.frames[z].row_spacing_mm());
        assert!(!plane.interpolated);
        assert_eq!(plane.index, z);
        let image = volume
            .plane_image(PlaneKind::Axial, z, &cancel)
            .expect("source image")
            .expect("source plane");
        assert!(image.coverage().is_none());
        for row in 0..plane.rows {
            for column in 0..plane.columns {
                let expected = volume.hu_at_index([column, row, z]).unwrap();
                assert_eq!(
                    image.hu_at(column, row).expect("source pixel").to_bits(),
                    expected.to_bits(),
                    "source frame {z} pixel {column}/{row}"
                );
            }
        }
    }

    for kind in [PlaneKind::Sagittal, PlaneKind::Coronal] {
        let dimension = volume.plane_dimension(kind);
        assert!(dimension > 0);
        for index in [0, dimension / 2] {
            let plane = volume.plane_geometry(kind, index).unwrap();
            assert!(plane.interpolated, "{kind:?} must be marked interpolated");
            assert_eq!(plane.rows, 4);
            assert!((plane.row_spacing_mm - expected_mean).abs() < 1e-12);
            let image = volume
                .plane_image(kind, index, &cancel)
                .expect("sampled image")
                .expect("sampled plane");
            assert_eq!(image.columns(), plane.columns);
            assert_eq!(image.rows(), plane.rows);
            assert_eq!(
                image.pixel_spacing(),
                [plane.row_spacing_mm, plane.column_spacing_mm]
            );
            let mut covered = 0usize;
            let mut uncovered = 0usize;
            for row in 0..plane.rows {
                for column in 0..plane.columns {
                    let patient = plane.pixel_patient_position(column as f64, row as f64);
                    let expected = affine_hu(patient, coeff, base);
                    match image.hu_at(column, row) {
                        Some(actual) => {
                            covered += 1;
                            assert!(
                                (actual - expected).abs() <= 1e-7,
                                "{kind:?} {index} {column}/{row}: {actual} vs {expected}"
                            );
                        }
                        None => uncovered += 1,
                    }
                }
            }
            assert!(covered > 0, "{kind:?} {index} has no covered pixels");
            if kind == PlaneKind::Sagittal && index == 0 {
                assert!(
                    uncovered > 0,
                    "shifted edge must be masked instead of zero-filled"
                );
            }
        }
        // Row positions follow the physical depth bounds with the mean
        // step, not a stretched frame index.
        let edge = volume.plane_geometry(kind, 0).unwrap();
        let top = edge.pixel_patient_position(0.0, 0.0);
        let bottom = edge.pixel_patient_position(0.0, (edge.rows - 1) as f64);
        let top_depth = dot(sub(top, stack.origin), stack.normal);
        let bottom_depth = dot(sub(bottom, stack.origin), stack.normal);
        let first = expected_depths[0];
        let last = expected_depths[expected_depths.len() - 1];
        assert!((top_depth.min(bottom_depth) - first).abs() < 1e-9);
        assert!((top_depth.max(bottom_depth) - last).abs() < 1e-9);
    }
    // Sampled planes expose their explicit coverage mask.
    let first = volume
        .sample_plane(PlaneKind::Sagittal, 0, &cancel)
        .expect("sampled mask");
    assert_eq!(
        first.len(),
        volume
            .plane_geometry(PlaneKind::Sagittal, 0)
            .unwrap()
            .columns
            * volume.plane_geometry(PlaneKind::Sagittal, 0).unwrap().rows
    );
    assert!(first.mask.invalid_count() > 0);
    assert!(volume.plane_pixels(PlaneKind::Sagittal, 0).is_none());
}

fn n12b_add3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn n12b_sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn n12b_rotated_basis(
    axes: ([f64; 3], [f64; 3], [f64; 3]),
    first_deg: f64,
    second_deg: f64,
) -> ([f64; 3], [f64; 3], [f64; 3]) {
    let (column, row, normal) = axes;
    let (sin_a, cos_a) = first_deg.to_radians().sin_cos();
    let row_tilted = n12b_add3(scale3(row, cos_a), scale3(normal, sin_a));
    let normal_tilted = n12b_add3(scale3(row, -sin_a), scale3(normal, cos_a));
    let (sin_b, cos_b) = second_deg.to_radians().sin_cos();
    let column_tilted = n12b_add3(scale3(column, cos_b), scale3(normal_tilted, -sin_b));
    let normal_double = n12b_add3(scale3(column, sin_b), scale3(normal_tilted, cos_b));
    (
        normalize3(column_tilted).expect("tilted column"),
        normalize3(row_tilted).expect("tilted row"),
        normalize3(normal_double).expect("tilted normal"),
    )
}

fn n12b_check_plane(
    store: &HuStore,
    sampler: &StackSampler,
    spec: &PlaneSampleSpec,
    coeff: [f64; 3],
    base: f64,
    exact_frame: Option<usize>,
) {
    let cancel = CancelFlag::new();
    let plane = sampler
        .sample_plane(spec, &cancel)
        .unwrap_or_else(|error| panic!("plane failed: {error:?}"));
    assert_eq!(plane.len(), spec.columns * spec.rows);
    let window = crate::LinearWindow::new(400.0, 40.0).unwrap();
    let image = plane.clone().into_image().expect("plane image");
    let rendered = image.render(window);
    assert_eq!(rendered.len(), plane.len());
    let mut valid = 0usize;
    let mut invalid = 0usize;
    for row in 0..spec.rows {
        for column in 0..spec.columns {
            let index = row * spec.columns + column;
            let patient = plane_point(spec, column, row);
            let reference = sampler.sample_patient(patient);
            assert_eq!(
                plane.mask.is_valid(index),
                reference.is_some(),
                "coverage mismatch at {column}/{row}"
            );
            let analytic = affine_hu(patient, coeff, base);
            match reference {
                Some(reference_value) => {
                    valid += 1;
                    let actual = plane.hu_at(column, row).expect("valid HU");
                    assert!(
                        (actual - analytic).abs() <= 1e-7,
                        "analytic HU mismatch at {column}/{row}: {actual} vs {analytic}"
                    );
                    assert!(
                        (actual - reference_value).abs() <= 1e-7,
                        "point/plane HU mismatch at {column}/{row}: {actual} vs {reference_value}"
                    );
                    if let Some(frame_index) = exact_frame {
                        let stored = store
                            .hu_at_index([column, row, frame_index])
                            .expect("stored node");
                        assert_eq!(
                            actual.to_bits(),
                            stored.to_bits(),
                            "exact node bits at {column}/{row}/{frame_index}"
                        );
                    }
                    assert_eq!(
                        image.hu_at(column, row).map(f64::to_bits),
                        Some(actual.to_bits())
                    );
                    assert_eq!(rendered[index], window.gray(actual));
                }
                None => {
                    invalid += 1;
                    assert_eq!(plane.hu_at(column, row), None);
                    assert_eq!(image.hu_at(column, row), None);
                    assert_eq!(rendered[index], 0);
                }
            }
        }
    }
    assert_eq!(plane.mask.valid_count(), valid);
    assert_eq!(plane.mask.invalid_count(), invalid);
    if invalid == 0 {
        assert!(image.coverage().is_none());
    } else {
        assert!(image.coverage().is_some());
    }
}

#[test]
fn n12b_plane_sampling_zero_orthogonal_double_tilt_and_reversed_match_reference() {
    let coeff = [0.75_f64, -0.5, 0.125];
    let base = 17.25_f64;
    for orientation in [
        [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        [1.0, 0.0, 0.0, 0.0, -1.0, 0.0],
    ] {
        let frames = variable_shifted_frames(orientation);
        let (stack, store) = stack_with_linear_store(frames, coeff, base);
        let sampler = StackSampler::new(&stack, &store).expect("sampler");
        let column = stack.axis_column;
        let row = stack.axis_row;
        let normal = stack.normal;

        let frame = &stack.frames[0];
        let zero_spec = PlaneSampleSpec {
            origin: frame.position,
            column_dir: frame.column_dir,
            row_dir: frame.row_dir,
            column_step_mm: frame.column_spacing_mm(),
            row_step_mm: frame.row_spacing_mm(),
            columns: frame.columns,
            rows: frame.rows,
        };
        n12b_check_plane(&store, &sampler, &zero_spec, coeff, base, Some(0));

        let plus_origin = stack.origin;
        let plus_spec = PlaneSampleSpec {
            origin: plus_origin,
            column_dir: normal,
            row_dir: row,
            column_step_mm: 0.8,
            row_step_mm: 0.7,
            columns: 8,
            rows: 4,
        };
        n12b_check_plane(&store, &sampler, &plus_spec, coeff, base, None);

        let minus_origin = n12b_add3(
            n12b_add3(stack.origin, scale3(normal, 4.8)),
            scale3(row, 0.7),
        );
        let minus_spec = PlaneSampleSpec {
            origin: minus_origin,
            column_dir: scale3(normal, -1.0),
            row_dir: row,
            column_step_mm: 0.8,
            row_step_mm: 0.7,
            columns: 8,
            rows: 4,
        };
        n12b_check_plane(&store, &sampler, &minus_spec, coeff, base, None);

        let (tilt_column, tilt_row, _tilt_normal) =
            n12b_rotated_basis((column, row, normal), 23.0, -31.0);
        let center = n12b_add3(
            n12b_add3(
                n12b_add3(stack.origin, scale3(normal, 2.5)),
                scale3(column, 1.35),
            ),
            scale3(row, 0.7),
        );
        let tilt_origin = n12b_sub3(
            n12b_sub3(center, scale3(tilt_column, 2.4)),
            scale3(tilt_row, 1.5),
        );
        let tilt_spec = PlaneSampleSpec {
            origin: tilt_origin,
            column_dir: tilt_column,
            row_dir: tilt_row,
            column_step_mm: 0.6,
            row_step_mm: 0.5,
            columns: 9,
            rows: 7,
        };
        n12b_check_plane(&store, &sampler, &tilt_spec, coeff, base, None);
    }
}

#[test]
fn n12b_plane_sampling_preserves_negative_zero_nodes_cancel_and_budget() {
    let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let stack = SliceStack::from_frames(&frames).expect("stack");
    let columns = stack.frames[0].columns;
    let rows = stack.frames[0].rows;
    let mut builder = HuStoreBuilder::new([columns, rows, stack.len()]).unwrap();
    for z in 0..stack.len() {
        let mut values = Vec::with_capacity(columns * rows);
        for y in 0..rows {
            for x in 0..columns {
                values.push((z * 100 + y * 10 + x) as f64 + 0.5);
            }
        }
        if z == 1 {
            values[columns + 1] = -0.0;
        }
        builder.push_frame(&values).unwrap();
    }
    let store = builder.finish();
    let sampler = StackSampler::new(&stack, &store).expect("sampler");
    let frame = &stack.frames[1];
    let spec = PlaneSampleSpec {
        origin: frame.position,
        column_dir: frame.column_dir,
        row_dir: frame.row_dir,
        column_step_mm: frame.column_spacing_mm(),
        row_step_mm: frame.row_spacing_mm(),
        columns,
        rows,
    };
    let cancel = CancelFlag::new();
    let plane = sampler.sample_plane(&spec, &cancel).expect("source plane");
    assert!(plane.mask.all_valid());
    for y in 0..rows {
        for x in 0..columns {
            let expected = store.hu_at_index([x, y, 1]).expect("stored node");
            let actual = plane.hu_at(x, y).expect("plane node");
            assert_eq!(
                actual.to_bits(),
                expected.to_bits(),
                "node bit mismatch at {x}/{y}"
            );
        }
    }
    assert_eq!(
        plane.hu_at(1, 1).expect("negative zero node").to_bits(),
        (-0.0_f64).to_bits()
    );

    // A plane shifted within the exact-node tolerance still snaps to the
    // same coincident source nodes without changing any bits.
    let pixel_tolerance = (SAMPLE_EXACT_TOLERANCE_MM / frame.column_spacing_mm()).min(1e-3);
    let offset_mm = 0.25 * pixel_tolerance * frame.column_spacing_mm();
    let mut near_spec = spec;
    for axis in 0..3 {
        near_spec.origin[axis] += frame.column_dir[axis] * offset_mm;
    }
    let near = sampler
        .sample_plane(&near_spec, &cancel)
        .expect("near plane");
    assert!(near.mask.all_valid());
    for y in 0..rows {
        for x in 0..columns {
            assert_eq!(
                near.hu_at(x, y).map(f64::to_bits),
                plane.hu_at(x, y).map(f64::to_bits),
                "near node changed at {x}/{y}"
            );
        }
    }

    let cancelled = CancelFlag::new();
    cancelled.cancel();
    assert_eq!(
        sampler.sample_plane(&spec, &cancelled).unwrap_err(),
        SampleError::Cancelled
    );
    assert_eq!(plane_sample_bytes(usize::MAX, 2), None);
    let mut too_large = spec;
    too_large.columns = MPR_MAX_PLANE_PIXELS + 1;
    too_large.rows = 1;
    assert_eq!(
        sampler.sample_plane(&too_large, &cancel).unwrap_err(),
        SampleError::PlaneTooLarge
    );
}

#[test]
fn n12b_parallel_plane_sampling_matches_sequential_bits_and_mask() {
    let coeff = [0.75_f64, -0.5, 0.125];
    let base = 17.25_f64;
    let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let (stack, store) = stack_with_linear_store(frames, coeff, base);
    let sampler = StackSampler::new(&stack, &store).expect("sampler");
    let origin = n12b_add3(stack.origin, scale3(stack.axis_column, 0.5));
    let spec = PlaneSampleSpec {
        origin,
        column_dir: stack.normal,
        row_dir: stack.axis_row,
        column_step_mm: 0.01,
        row_step_mm: 0.005,
        columns: 512,
        rows: 300,
    };
    assert!(spec.columns * spec.rows >= PARALLEL_MIN_PIXELS);
    let cancel = CancelFlag::new();
    let sequential = sampler
        .sample_plane_with_threads(&spec, &cancel, 1)
        .expect("sequential plane");
    let parallel = sampler
        .sample_plane_with_threads(&spec, &cancel, 4)
        .expect("parallel plane");
    let default = sampler.sample_plane(&spec, &cancel).expect("default plane");
    assert!(sequential.mask.valid_count() > 0);
    assert!(sequential.mask.invalid_count() > 0);
    for other in [&parallel, &default] {
        assert_eq!(other.mask, sequential.mask);
        for (expected, actual) in sequential.values.iter().zip(&other.values) {
            assert_eq!(expected.to_bits(), actual.to_bits());
        }
    }
    let cancelled = CancelFlag::new();
    cancelled.cancel();
    assert_eq!(
        sampler
            .sample_plane_with_threads(&spec, &cancelled, 4)
            .unwrap_err(),
        SampleError::Cancelled
    );
}

#[test]
fn n12b_reset_restores_base_plane_direct_bits() {
    use crate::mpr_load::MprSeriesKey;
    use crate::mpr_view::{MprProjection, MprView};
    use std::sync::Arc;
    let (volume, _value) = synthetic_volume(
        [6, 5, 4],
        [0.6_f64, 0.8, 1.25],
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
    );
    let volume = Arc::new(volume);
    let key = MprSeriesKey {
        generation: 1,
        series: 0,
    };
    let mut view = MprView::from_voxel(Arc::clone(&volume), key, [2, 2, 2]);
    let cancel = CancelFlag::new();
    for projection in MprProjection::ALL {
        view.set_active_projection(projection);
        assert!(view.rotate_active(27.0));
        let plane = view.oblique_plane(projection).expect("oblique plane");
        let image = view
            .sample_oblique_plane(&plane, &cancel)
            .expect("oblique image");
        assert!(!image.hu().is_empty());
        assert!(view.reset_orientation());
        assert!(!view.is_oblique());
        for check in MprProjection::ALL {
            let base_plane = view.oblique_plane(check).expect("base plane");
            let image = view
                .sample_oblique_plane(&base_plane, &cancel)
                .expect("base image");
            let index = view.plane_index(check);
            let expected = volume
                .plane_pixels(check.kind(), index)
                .expect("direct pixels");
            assert_eq!(image.hu().len(), expected.len());
            for (actual, expected) in image.hu().iter().zip(expected.iter()) {
                assert_eq!(
                    actual.to_bits(),
                    expected.to_bits(),
                    "{projection:?} reset {check:?}"
                );
            }
        }
    }
}
