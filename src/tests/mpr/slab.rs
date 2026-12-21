//! N17h: independent analytical checks for thick-slab average/MIP calculation.

use kddv_native::cancel::CancelFlag;
use kddv_native::hu_store::{HuStore, HuStoreBuilder};
use kddv_native::mpr::{MprVolume, PlaneSampleSpec, VolumeGeometry, MPR_MAX_PLANE_PIXELS};
use kddv_native::mpr_slab::{
    sample_slab_plane, slab_plane_bytes, SlabError, SlabProjection, SlabSpec, MAX_SLAB_THICKNESS_MM,
};
use kddv_native::series::{FrameRef, Series};
use kddv_native::slice_geometry::SliceStack;
use kddv_native::source::FrameSource;
use std::path::PathBuf;

fn frame_at(position: [f64; 3], columns: usize, rows: usize, spacing: [f64; 2]) -> FrameRef {
    FrameRef {
        path: PathBuf::from("f.dcm"),
        source: FrameSource::File(PathBuf::from("f.dcm")),
        sop_instance_uid: format!("sop.{}", position[2]),
        instance_number: Some(position[2] as i64 + 1),
        projection_mm: position[2],
        position,
        orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        pixel_spacing: spacing,
        rows,
        columns,
    }
}

/// Parallel frames along patient +z with exact positions for `depths`.
fn series_with_depths(dimensions: [usize; 3], spacing: [f64; 3], depths: &[f64]) -> Series {
    let [columns, rows, _] = dimensions;
    let frames = depths
        .iter()
        .map(|&depth| frame_at([0.0, 0.0, depth], columns, rows, [spacing[1], spacing[0]]))
        .collect();
    Series {
        study_instance_uid: "study".into(),
        series_instance_uid: "series".into(),
        series_number: Some(1),
        frames,
        ..Series::default()
    }
}

fn regular_volume(
    dimensions: [usize; 3],
    spacing: [f64; 3],
    value: impl Fn(usize, usize, usize) -> f64,
) -> MprVolume {
    let [columns, rows, slices] = dimensions;
    let depths: Vec<f64> = (0..slices).map(|slice| slice as f64 * spacing[2]).collect();
    let series = series_with_depths(dimensions, spacing, &depths);
    let geometry = VolumeGeometry::from_series(&series).expect("valid regular geometry");
    let mut hu = Vec::with_capacity(columns * rows * slices);
    for z in 0..slices {
        for y in 0..rows {
            for x in 0..columns {
                hu.push(value(x, y, z));
            }
        }
    }
    MprVolume::new(geometry, hu).expect("valid regular volume")
}

fn stack_and_store(
    dimensions: [usize; 3],
    spacing: [f64; 3],
    depths: &[f64],
    value: impl Fn(usize, usize, usize) -> f64,
) -> (SliceStack, HuStore) {
    let [columns, rows, slices] = dimensions;
    let series = series_with_depths(dimensions, spacing, depths);
    let stack = SliceStack::from_frames(&series.frames).expect("supported stack");
    let mut builder = HuStoreBuilder::new(dimensions).expect("store dimensions");
    for z in 0..slices {
        let mut slice = Vec::with_capacity(columns * rows);
        for y in 0..rows {
            for x in 0..columns {
                slice.push(value(x, y, z));
            }
        }
        builder.push_frame(&slice).expect("push frame");
    }
    (stack, builder.finish())
}

fn axial_spec(origin: [f64; 3], columns: usize, rows: usize) -> PlaneSampleSpec {
    PlaneSampleSpec {
        origin,
        column_dir: [1.0, 0.0, 0.0],
        row_dir: [0.0, 1.0, 0.0],
        column_step_mm: 1.0,
        row_step_mm: 1.0,
        columns,
        rows,
    }
}

fn slab(projection: SlabProjection, thickness_mm: f64) -> SlabSpec {
    SlabSpec {
        projection,
        thickness_mm,
    }
}

fn assert_close(actual: f64, expected: f64, tolerance: f64, label: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{label}: actual {actual}, expected {expected}, tolerance {tolerance}"
    );
}

#[test]
#[ignore = "release GPU parity on a Vulkan adapter with shader-f64"]
fn n17_gpu_slab_matches_cpu_without_fallback() {
    use eframe::wgpu as w;
    use kddv_native::mpr_slab::gpu::GpuSlab;
    use std::sync::Arc;
    let instance = w::Instance::default();
    let adapters = pollster::block_on(instance.enumerate_adapters(w::Backends::VULKAN));
    if adapters.is_empty() {
        println!("N17_GPU skipped=no-vulkan-adapter");
        return;
    }
    let Some(adapter) = adapters
        .into_iter()
        .filter(|a| a.features().contains(w::Features::SHADER_F64))
        .min_by_key(|a| a.get_info().device_type == w::DeviceType::Cpu)
    else {
        println!("N17_GPU skipped=no-f64");
        return;
    };
    println!("N17_GPU adapter={:?}", adapter.get_info().device_type);
    let (device, queue) = pollster::block_on(adapter.request_device(&w::DeviceDescriptor {
        required_features: w::Features::SHADER_F64,
        ..Default::default()
    }))
    .unwrap();
    let mut gpu = GpuSlab::new(device.clone(), queue.clone());
    let cancel = CancelFlag::new();
    let volume = Arc::new(regular_volume([11, 9, 7], [1.0; 3], |x, y, z| {
        if x == 3 && y == 5 && z == 4 {
            512.5
        } else {
            -900.0 + ((3 * x + 11 * y + 7 * z) % 83) as f64
        }
    }));
    let axial = axial_spec([-1.0, 0.0, 3.25], 13, 9);
    let coronal = PlaneSampleSpec {
        origin: [0.0, 4.5, 6.0],
        row_dir: [0.0, 0.0, -1.0],
        rows: 13,
        row_step_mm: 0.5,
        columns: 11,
        ..axial
    };
    let sagittal = PlaneSampleSpec {
        origin: [3.25, 8.0, 6.0],
        column_dir: [0.0, -1.0, 0.0],
        columns: 9,
        ..coronal
    };
    // Rotation about one axis, then a second tilt with negative depth slope.
    let diagonal = PlaneSampleSpec {
        origin: [0.31, 0.27, 0.13],
        column_dir: [0.6, 0.8, 0.0],
        row_dir: [0.0, 0.0, 1.0],
        ..axial
    };
    let tilted = PlaneSampleSpec {
        origin: [-1.23, 1.71, 0.13],
        row_dir: [0.64, -0.48, 0.6],
        ..diagonal
    };
    for (plane, oblique) in [
        (axial, false),
        (coronal, false),
        (sagittal, false),
        (diagonal, true),
        (tilted, true),
    ] {
        for mode in [SlabProjection::Average, SlabProjection::Mip] {
            if oblique && mode == SlabProjection::Average {
                continue;
            }
            for mm in [0.5, 3.75, 100.0] {
                let spec = slab(mode, mm);
                let cpu = volume
                    .sample_slab_plane_spec(&plane, spec, usize::MAX, &cancel)
                    .unwrap();
                let result = gpu
                    .sample(&volume, &plane, spec, usize::MAX, &cancel)
                    .expect("GPU path required");
                use kddv_native::frame::{FrameState, WindowSlot, WindowValues};
                let mut frame = FrameState::from_image(result.into_image());
                for (width, center) in [(2048, -256), (1, -850)] {
                    let wc = WindowValues::new(width, center).unwrap();
                    let _ = frame.set_preset(WindowSlot::default(), wc);
                    let gpu_plane = frame.image().gpu_plane().unwrap();
                    let background = [20, 20, 22];
                    let texture = gpu_plane.render(wc, background).unwrap();
                    assert!(!gpu_plane.has_readback());
                    // Test only: verify the actual RGBA texture, including uncovered pixels.
                    let stride = w::COPY_BYTES_PER_ROW_ALIGNMENT;
                    assert!(4 * texture.width() <= stride);
                    let staging = device.create_buffer(&w::BufferDescriptor {
                        label: None,
                        size: u64::from(stride * texture.height()),
                        usage: w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ,
                        mapped_at_creation: false,
                    });
                    let mut encoder = device.create_command_encoder(&Default::default());
                    encoder.copy_texture_to_buffer(
                        texture.as_image_copy(),
                        w::TexelCopyBufferInfo {
                            buffer: &staging,
                            layout: w::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(stride),
                                rows_per_image: None,
                            },
                        },
                        texture.size(),
                    );
                    let id = queue.submit([encoder.finish()]);
                    staging.map_async(w::MapMode::Read, .., |r| r.unwrap());
                    device
                        .poll(w::PollType::Wait {
                            submission_index: Some(id),
                            timeout: Some(std::time::Duration::from_secs(5)),
                        })
                        .unwrap();
                    let bytes = staging.get_mapped_range(..).unwrap();
                    for i in 0..cpu.len() {
                        let offset = i / plane.columns * stride as usize + i % plane.columns * 4;
                        let rgb = if cpu.mask.is_valid(i) {
                            [wc.window().gray(cpu.values[i]); 3]
                        } else {
                            background
                        };
                        assert_eq!(&bytes[offset..offset + 3], &rgb);
                        assert_eq!(bytes[offset + 3], 255);
                    }
                }
                for i in 0..cpu.len() {
                    let hu = frame.image().hu_at(i % plane.columns, i / plane.columns);
                    assert_eq!(cpu.mask.is_valid(i), hu.is_some());
                    if let Some(value) = hu {
                        assert_close(value, cpu.values[i], 1e-9, "GPU HU");
                    }
                }
                assert!(frame.image().gpu_plane().unwrap().has_readback());
            }
        }
    }
    println!("N17_GPU parity=ok planes=24 textures=48");
}

#[test]
fn n17l_edge_peak_in_all_axes() {
    let volume = regular_volume([5; 3], [1.0; 3], |x, y, z| {
        if [x, y, z] == [1; 3] {
            300.0
        } else {
            -900.0
        }
    });
    let axial = axial_spec([0.0; 3], 5, 5);
    let coronal = PlaneSampleSpec {
        row_dir: [0.0, 0.0, 1.0],
        ..axial
    };
    let sagittal = PlaneSampleSpec {
        column_dir: [0.0, 1.0, 0.0],
        ..coronal
    };
    // Clipped ray from 0 to min(mm/2,4): the unit triangle has
    // area 1/8 at 0.5, 1/2 at 1, and 1 from 2 onwards.
    for plane in [axial, coronal, sagittal] {
        for (mm, mean, max) in [
            (1.0, -600.0, -300.0),
            (2.0, -300.0, 300.0),
            (4.0, -300.0, 300.0),
            (100.0, -600.0, 300.0),
        ] {
            for (mode, target) in [(SlabProjection::Average, mean), (SlabProjection::Mip, max)] {
                let result = volume
                    .sample_slab_plane_spec(&plane, slab(mode, mm), usize::MAX, &CancelFlag::new())
                    .unwrap();
                for i in 0..25 {
                    let expected = if i == 6 { target } else { -900.0 };
                    assert_close(
                        result.hu_at(i % 5, i / 5).unwrap(),
                        expected,
                        1e-8,
                        "edge peak",
                    );
                }
            }
        }
    }
}

#[test]
fn n17h_constant_and_negative_hu_average_and_mip_with_regular_volume() {
    let volume = regular_volume([4, 4, 8], [0.5, 0.6, 1.0], |_, _, _| -1000.0);
    let mut spec = axial_spec([0.0, 0.0, 3.0], 4, 4);
    spec.column_step_mm = 0.5;
    spec.row_step_mm = 0.6;
    let cancel = CancelFlag::new();
    for projection in [SlabProjection::Average, SlabProjection::Mip] {
        let plane = volume
            .sample_slab_plane_spec(&spec, slab(projection, 2.5), usize::MAX, &cancel)
            .expect("slab plane");
        assert_eq!(plane.mask.valid_count(), 16);
        for row in 0..4 {
            for column in 0..4 {
                assert_close(
                    plane.hu_at(column, row).expect("covered HU"),
                    -1000.0,
                    1e-12,
                    "constant negative HU",
                );
            }
        }
    }
}

#[test]
fn n17h_linear_gradient_and_fractional_slab_bounds_are_exact() {
    let volume = regular_volume([2, 2, 6], [1.0, 1.0, 1.0], |x, _, z| {
        100.0 * x as f64 - 50.0 * z as f64 - 300.0
    });
    // Center plane z=2.25 and thickness 3.5 place both slab ends fractions
    // of a slice inside fully covered volume.
    let spec = axial_spec([0.0, 0.0, 2.25], 2, 2);
    let cancel = CancelFlag::new();
    let average = volume
        .sample_slab_plane_spec(
            &spec,
            slab(SlabProjection::Average, 3.5),
            usize::MAX,
            &cancel,
        )
        .expect("average");
    let mip = volume
        .sample_slab_plane_spec(&spec, slab(SlabProjection::Mip, 3.5), usize::MAX, &cancel)
        .expect("mip");
    // Patient position of pixel (1,0) is [1,0,2.25].
    assert_close(
        average.hu_at(1, 0).expect("average HU"),
        -312.5,
        1e-9,
        "gradient average",
    );
    // HU decreases along +z; MIP takes the z=0.5 slab end.
    assert_close(
        mip.hu_at(1, 0).expect("MIP HU"),
        -225.0,
        1e-9,
        "gradient MIP",
    );
}

#[test]
fn n17h_accepts_100_mm_and_rejects_larger_or_nonpositive_thickness() {
    let volume = regular_volume([2, 2, 2], [1.0, 1.0, 1.0], |_, _, _| 42.0);
    let spec = axial_spec([0.0, 0.0, 0.5], 2, 2);
    let cancel = CancelFlag::new();
    let accepted = volume
        .sample_slab_plane_spec(
            &spec,
            slab(SlabProjection::Average, MAX_SLAB_THICKNESS_MM),
            usize::MAX,
            &cancel,
        )
        .expect("100 mm inclusive");
    assert_eq!(accepted.mask.valid_count(), 4);
    assert_close(accepted.hu_at(0, 0).unwrap(), 42.0, 1e-12, "100 mm value");

    let too_large = volume
        .sample_slab_plane_spec(
            &spec,
            slab(SlabProjection::Mip, MAX_SLAB_THICKNESS_MM + 1e-6),
            usize::MAX,
            &cancel,
        )
        .unwrap_err();
    assert_eq!(too_large, SlabError::ThicknessTooLarge);

    for thickness in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let error = volume
            .sample_slab_plane_spec(
                &spec,
                slab(SlabProjection::Average, thickness),
                usize::MAX,
                &cancel,
            )
            .unwrap_err();
        assert_eq!(error, SlabError::InvalidThickness, "thickness {thickness}");
    }
}

#[test]
fn n17h_single_peak_is_not_missed_and_average_does_not_mix_zero() {
    let volume = regular_volume([3, 3, 5], [1.0, 1.0, 1.0], |x, y, z| {
        if (x, y, z) == (1, 1, 2) {
            1500.0
        } else {
            -1000.0
        }
    });
    let spec = axial_spec([0.0, 0.0, 2.0], 3, 3);
    let cancel = CancelFlag::new();
    let mip = volume
        .sample_slab_plane_spec(&spec, slab(SlabProjection::Mip, 2.0), usize::MAX, &cancel)
        .expect("MIP");
    assert_close(
        mip.hu_at(1, 1).expect("peak ray"),
        1500.0,
        1e-9,
        "single peak MIP",
    );
    assert_close(
        mip.hu_at(0, 0).expect("background ray"),
        -1000.0,
        1e-9,
        "background MIP",
    );

    let average = volume
        .sample_slab_plane_spec(
            &spec,
            slab(SlabProjection::Average, 2.0),
            usize::MAX,
            &cancel,
        )
        .expect("average");
    // The slab covers z in [1,3]. The peak frame is z=2 with linear ramps
    // to -1000 at z=1 and z=3: (-1000+1500)/2 = 250 over both segments.
    assert_close(
        average.hu_at(1, 1).expect("peak average"),
        250.0,
        1e-9,
        "peak average",
    );
    assert_close(
        average.hu_at(0, 0).expect("background average"),
        -1000.0,
        1e-9,
        "background average",
    );
}

#[test]
fn oblique_mip_clamps_the_clipped_endpoint_instead_of_extrapolating() {
    let volume = regular_volume([3, 3, 2], [1.0; 3], |x, y, z| {
        -900.0 + (3 * x + 11 * y + 7 * z) as f64
    });
    let plane = PlaneSampleSpec {
        column_dir: [0.6, 0.8, 0.0],
        row_dir: [0.0, 0.0, 1.0],
        ..axial_spec([0.31, 0.27, 0.13], 1, 1)
    };
    let mip = volume
        .sample_slab_plane_spec(
            &plane,
            slab(SlabProjection::Mip, 3.75),
            usize::MAX,
            &CancelFlag::new(),
        )
        .unwrap();
    // Along (0.8, -0.6, 0) the maximum is at the left endpoint.
    // x snaps to zero, while y retains the full clipped displacement.
    let y = 0.27 + (0.31 + 1e-7) * 0.6 / 0.8;
    let expected = -900.0 + 11.0 * y + 7.0 * 0.13;
    assert_close(mip.hu_at(0, 0).unwrap(), expected, 1e-9, "clipped MIP");
}

#[test]
fn n17h_oblique_mip_finds_interior_peak_of_bilinear_cell() {
    let volume = regular_volume([3, 3, 2], [1.0, 1.0, 1.0], |x, y, z| {
        if (x, y, z) == (1, 1, 0) {
            1000.0
        } else {
            0.0
        }
    });
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let spec = PlaneSampleSpec {
        origin: [0.5, 0.5, 0.0],
        column_dir: [half, half, 0.0],
        row_dir: [0.0, 0.0, 1.0],
        column_step_mm: 1.0,
        row_step_mm: 1.0,
        columns: 1,
        rows: 1,
    };
    let cancel = CancelFlag::new();
    // The ray runs diagonally through cell [0,1]^2 along x+y=1. Only node
    // (1,1) is bright, so f(s)=1000*(0.25 - s^2/2) peaks at the interior
    // s=0 with 250, while both slab ends are near 5.
    let thickness = 1.4;
    let average = volume
        .sample_slab_plane_spec(
            &spec,
            slab(SlabProjection::Average, thickness),
            usize::MAX,
            &cancel,
        )
        .expect("average");
    let mip = volume
        .sample_slab_plane_spec(
            &spec,
            slab(SlabProjection::Mip, thickness),
            usize::MAX,
            &cancel,
        )
        .expect("MIP");
    let mean_expected = 1000.0 * (0.25 - 0.7 * 0.7 / 6.0);
    assert_close(
        average.hu_at(0, 0).unwrap(),
        mean_expected,
        1e-7,
        "interior peak average",
    );
    assert_close(mip.hu_at(0, 0).unwrap(), 250.0, 1e-7, "interior peak MIP");
}

#[test]
fn axial_mip_parallel_tiles_keep_fractional_peaks_and_partial_last_tile() {
    let depths: Vec<_> = (0..66).map(f64::from).collect();
    let (stack, store) = stack_and_store([257, 257, 66], [1.0; 3], &depths, |x, y, z| {
        let peak = if (x + y) % 2 == 0 { 65 } else { 42 };
        if z == peak {
            -0.25
        } else {
            -100.25
        }
    });
    let plane = sample_slab_plane(
        &stack,
        &store,
        &axial_spec([0., 0., 32.5], 257, 257),
        slab(SlabProjection::Mip, 64.0),
        usize::MAX,
        &CancelFlag::new(),
    )
    .unwrap();
    assert_eq!(plane.mask.valid_count(), 257 * 257);
    for (i, &value) in plane.values.iter().enumerate() {
        assert_eq!(value, if i % 2 == 0 { -50.25 } else { -0.25 });
    }
}

#[test]
fn axial_mip_uses_frame_positions_and_preserves_partial_coverage() {
    let (mut stack, store) = stack_and_store([6, 3, 4], [1.0; 3], &[0., 1., 3., 5.], |x, _, z| {
        x as f64 * 2.0 + [0., 10., 30., 50.][z]
    });
    for f in &mut stack.frames {
        f.position[0] = f.depth_mm * 0.25;
        f.lateral_mm[0] = f.position[0];
    }
    let spec = axial_spec([0., 0., 1.], 6, 3);
    let sample = |width| {
        sample_slab_plane(
            &stack,
            &store,
            &spec,
            slab(SlabProjection::Mip, width),
            usize::MAX,
            &CancelFlag::new(),
        )
        .unwrap()
    };
    let plane = sample(6.0);
    // z=4 lies halfway between frames at 3 and 5, with a 1 mm lateral shift.
    assert_eq!(plane.hu_at(3, 1), Some(44.0));
    assert_eq!(plane.hu_at(0, 1), None);
    // At x=1 the last interval lacks coverage, so z=3 is the last valid knot.
    assert_eq!(plane.hu_at(1, 1), Some(30.5));
    assert_eq!(sample(0.5).hu_at(3, 1), Some(17.875));
}

#[test]
fn mip_integer_tiles_match_parallel_rays_across_mask_and_tile_boundaries() {
    let (w, h) = (129, 129);
    let (stack, store) = stack_and_store([w, h, 5], [1.0; 3], &[0., 1., 2., 3., 4.], |x, y, z| {
        let peak = (x + y) % 5;
        if z == peak {
            -10.0
        } else {
            -1000.0
        }
    });
    let sample = |columns| {
        sample_slab_plane(
            &stack,
            &store,
            &axial_spec([0., 0., 2.], columns, h),
            slab(SlabProjection::Mip, 3.0),
            usize::MAX,
            &CancelFlag::new(),
        )
        .unwrap()
    };
    let tiled = sample(w);
    let general = sample(w + 1);
    assert_eq!(general.mask.valid_count(), w * h);
    for y in 0..h {
        assert!(!general.is_valid(w, y));
        for x in 0..w {
            let expected = if matches!((x + y) % 5, 0 | 4) {
                -505.0
            } else {
                -10.0
            };
            assert_eq!(tiled.hu_at(x, y), Some(expected));
            assert_close(general.hu_at(x, y).unwrap(), expected, 1e-8, "band");
        }
    }
}

#[test]
fn n17k2_aligned_matches_cropped_general_rays_and_negative_reference() {
    let (stack, store) = stack_and_store([3, 2, 4], [1.0; 3], &[0.0, 1.0, 4.0, 5.5], |x, y, z| {
        [-100.0, -40.0, -70.0, -10.0][z] - (x + y) as f64
    });
    for projection in [SlabProjection::Average, SlabProjection::Mip] {
        for (center, width) in [(0.0, 1.0), (1.75, 2.5), (5.5, 100.0), (-1.0, 5.0)] {
            let sample = |columns| {
                sample_slab_plane(
                    &stack,
                    &store,
                    &axial_spec([0.0, 0.0, center], columns, 2),
                    slab(projection, width),
                    usize::MAX,
                    &CancelFlag::new(),
                )
                .unwrap()
            };
            let full = sample(3);
            let cropped = sample(2);
            for y in 0..2 {
                for x in 0..2 {
                    if center < 0.0 {
                        assert!(full.hu_at(x, y).is_none());
                        continue;
                    }
                    let hu = full.hu_at(x, y).unwrap();
                    assert_close(hu, cropped.hu_at(x, y).unwrap(), 1e-8, "general ray");
                    if center == 0.0 {
                        let expected = if projection == SlabProjection::Mip {
                            -70.0
                        } else {
                            -85.0
                        };
                        assert_close(hu, expected - (x + y) as f64, 1e-9, "edge");
                    }
                }
            }
        }
    }
}

#[test]
fn transverse_slabs_match_general_rays_and_keep_negative_edge_peaks() {
    let volume = regular_volume([7, 7, 5], [1.0; 3], |x, y, z| {
        let peak = if x == 6 || y == 6 { 400.0 } else { 0.0 };
        -900.0 + peak + ((x * 3 + y * 5 + z * 7) % 11) as f64 + z as f64 * 0.25
    });
    let cancel = CancelFlag::new();
    for sagittal in [false, true] {
        let mut spec = PlaneSampleSpec {
            origin: if sagittal {
                [3.25, 6.0, 4.0]
            } else {
                [6.0, 3.25, 4.0]
            },
            column_dir: if sagittal {
                [0.0, -1.0, 0.0]
            } else {
                [-1.0, 0.0, 0.0]
            },
            row_dir: [0.0, 0.0, -1.0],
            column_step_mm: 1.0,
            row_step_mm: 0.5,
            columns: 7,
            rows: 9,
        };
        for mode in [SlabProjection::Mip, SlabProjection::Average] {
            for mm in [0.5, 3.75, 100.0] {
                let mut fast = false;
                let image = volume
                    .sample_slab_observed(&spec, slab(mode, mm), usize::MAX, &cancel, |used| {
                        fast = used
                    })
                    .unwrap();
                assert!(fast);
                let mut cropped = spec;
                cropped.columns -= 1;
                let reference = volume
                    .sample_slab_plane_spec(&cropped, slab(mode, mm), usize::MAX, &cancel)
                    .unwrap();
                for y in 0..spec.rows {
                    for x in 0..cropped.columns {
                        let value = image.hu_at(x, y).unwrap();
                        assert!(value < 0.0);
                        // The generic clip admits the N11h tolerance band at the outer knot.
                        assert_close(
                            value,
                            reference.hu_at(x, y).unwrap(),
                            if mm == 100.0 { 1e-4 } else { 1e-8 },
                            "transverse",
                        );
                    }
                }
            }
        }
        spec.origin[if sagittal { 0 } else { 1 }] = -1.0;
        let outside = volume
            .sample_slab_plane_spec(&spec, slab(SlabProjection::Mip, 100.0), usize::MAX, &cancel)
            .unwrap();
        assert!(outside.hu_at(2, 2).is_none());
    }
}

#[test]
fn n17h_variable_frame_distances_weight_by_physical_length() {
    let depths = [0.0, 1.0, 4.0, 5.5];
    let frame_values = [0.0, 30.0, 120.0, 165.0];
    let (stack, store) = stack_and_store([2, 2, 4], [1.0, 1.0, 1.0], &depths, |_, _, z| {
        frame_values[z]
    });
    let spec = axial_spec([0.0, 0.0, 1.75], 2, 2);
    let cancel = CancelFlag::new();
    let budget = slab_plane_bytes(2, 2).unwrap();
    let average = sample_slab_plane(
        &stack,
        &store,
        &spec,
        slab(SlabProjection::Average, 2.5),
        budget,
        &cancel,
    )
    .expect("average");
    let mip = sample_slab_plane(
        &stack,
        &store,
        &spec,
        slab(SlabProjection::Mip, 2.5),
        budget,
        &cancel,
    )
    .expect("MIP");
    // Slab depth is [0.5, 3.0] in physical millimetres; the linear field
    // 30*mm has mean at 1.75 mm and maximum at 3.0 mm.
    assert_close(average.hu_at(0, 0).unwrap(), 52.5, 1e-9, "variable average");
    assert_close(mip.hu_at(0, 0).unwrap(), 90.0, 1e-9, "variable MIP");
}

#[test]
fn n17h_oblique_ray_gradient_matches_analytic_center_and_endpoints() {
    let volume = regular_volume([12, 12, 12], [1.0, 1.0, 1.0], |x, y, z| {
        2.0 * x as f64 - 3.0 * y as f64 + 5.0 * z as f64 + 100.0
    });
    let angle = 30.0_f64.to_radians();
    let (sin, cos) = angle.sin_cos();
    let column_dir = [cos, 0.0, -sin];
    let row_dir = [0.0, 1.0, 0.0];
    let normal = [sin, 0.0, cos];
    let spec = PlaneSampleSpec {
        origin: [4.0, 4.0, 4.0],
        column_dir,
        row_dir,
        column_step_mm: 1.0,
        row_step_mm: 1.0,
        columns: 3,
        rows: 3,
    };
    let cancel = CancelFlag::new();
    let average = volume
        .sample_slab_plane_spec(
            &spec,
            slab(SlabProjection::Average, 4.0),
            usize::MAX,
            &cancel,
        )
        .expect("average");
    let mip = volume
        .sample_slab_plane_spec(&spec, slab(SlabProjection::Mip, 4.0), usize::MAX, &cancel)
        .expect("MIP");
    let gradient_dot_normal = 2.0 * normal[0] - 3.0 * normal[1] + 5.0 * normal[2];
    for row in 0..3 {
        for column in 0..3 {
            let point = [
                spec.origin[0]
                    + column as f64 * spec.column_step_mm * column_dir[0]
                    + row as f64 * spec.row_step_mm * row_dir[0],
                spec.origin[1]
                    + column as f64 * spec.column_step_mm * column_dir[1]
                    + row as f64 * spec.row_step_mm * row_dir[1],
                spec.origin[2]
                    + column as f64 * spec.column_step_mm * column_dir[2]
                    + row as f64 * spec.row_step_mm * row_dir[2],
            ];
            let center = 2.0 * point[0] - 3.0 * point[1] + 5.0 * point[2] + 100.0;
            assert_close(
                average.hu_at(column, row).expect("average"),
                center,
                1e-8,
                "oblique average",
            );
            assert_close(
                mip.hu_at(column, row).expect("MIP"),
                center + 2.0 * gradient_dot_normal,
                1e-8,
                "oblique MIP",
            );
        }
    }
}

#[test]
fn n17h_partial_slab_is_clipped_to_volume_and_empty_center_is_masked() {
    let volume = regular_volume([4, 4, 4], [1.0, 1.0, 1.0], |_, _, z| 10.0 * z as f64);
    let cancel = CancelFlag::new();
    let mut spec = axial_spec([0.0, 0.0, 0.25], 4, 4);
    spec.column_step_mm = 1.0;
    spec.row_step_mm = 1.0;
    let average = volume
        .sample_slab_plane_spec(
            &spec,
            slab(SlabProjection::Average, 2.5),
            usize::MAX,
            &cancel,
        )
        .expect("partial average");
    let mip = volume
        .sample_slab_plane_spec(&spec, slab(SlabProjection::Mip, 2.5), usize::MAX, &cancel)
        .expect("partial MIP");
    // Slab z in [-1.0, 1.5], clipped to volume z in [0, 1.5].
    assert_close(average.hu_at(0, 0).unwrap(), 7.5, 1e-9, "partial average");
    assert_close(mip.hu_at(0, 0).unwrap(), 15.0, 1e-9, "partial MIP");

    // A lateral slab ray whose center is 1 mm outside the volume must stay
    // masked even though the slab edge reaches the volume.
    let outside_spec = PlaneSampleSpec {
        origin: [-1.0, 1.0, 1.0],
        column_dir: [0.0, 1.0, 0.0],
        row_dir: [0.0, 0.0, 1.0],
        column_step_mm: 1.0,
        row_step_mm: 1.0,
        columns: 1,
        rows: 1,
    };
    let outside = volume
        .sample_slab_plane_spec(
            &outside_spec,
            slab(SlabProjection::Average, 4.0),
            usize::MAX,
            &cancel,
        )
        .expect("masked result");
    assert!(!outside.is_valid(0, 0));
    assert!(outside.hu_at(0, 0).is_none());

    // The same ray centered at the volume edge is covered only inside the
    // volume, and the constant field remains exact over the clipped length.
    let constant = regular_volume([4, 4, 4], [1.0, 1.0, 1.0], |_, _, _| 100.0);
    let edge_spec = PlaneSampleSpec {
        origin: [0.0, 1.0, 1.0],
        ..outside_spec
    };
    let edge = constant
        .sample_slab_plane_spec(
            &edge_spec,
            slab(SlabProjection::Average, 4.0),
            usize::MAX,
            &cancel,
        )
        .expect("edge result");
    assert!(edge.is_valid(0, 0));
    assert_close(edge.hu_at(0, 0).unwrap(), 100.0, 1e-12, "edge average");
}

#[test]
fn n17h_rejects_unsupported_geometry_bad_plane_budget_and_cancellation() {
    let (stack, store) = stack_and_store([2, 2, 2], [1.0, 1.0, 1.0], &[0.0, 1.0], |_, _, z| {
        10.0 * z as f64
    });
    let spec = axial_spec([0.0, 0.0, 0.5], 2, 2);
    let cancel = CancelFlag::new();
    let required = slab_plane_bytes(2, 2).unwrap();
    assert_eq!(
        sample_slab_plane(
            &stack,
            &store,
            &spec,
            slab(SlabProjection::Average, 2.0),
            required,
            &cancel,
        )
        .unwrap()
        .mask
        .valid_count(),
        4
    );

    let budget_error = sample_slab_plane(
        &stack,
        &store,
        &spec,
        slab(SlabProjection::Average, 2.0),
        required - 1,
        &cancel,
    )
    .unwrap_err();
    assert_eq!(
        budget_error,
        SlabError::BudgetExceeded {
            required_bytes: required,
            budget_bytes: required - 1,
        }
    );

    // Store and stack dimensions disagree: explicit unsupported geometry.
    let mut other = HuStoreBuilder::new([2, 2, 3]).unwrap();
    for _ in 0..3 {
        other.push_frame(&[1.0, 2.0, 3.0, 4.0]).unwrap();
    }
    let other = other.finish();
    assert_eq!(
        sample_slab_plane(
            &stack,
            &other,
            &spec,
            slab(SlabProjection::Average, 2.0),
            usize::MAX,
            &cancel,
        )
        .unwrap_err(),
        SlabError::UnsupportedGeometry
    );

    // A stack whose recorded depth contradicts its actual frame position.
    let mut bad_stack = stack.clone();
    bad_stack.frames[1].depth_mm = 2.0;
    assert_eq!(
        sample_slab_plane(
            &bad_stack,
            &store,
            &spec,
            slab(SlabProjection::Average, 2.0),
            usize::MAX,
            &cancel,
        )
        .unwrap_err(),
        SlabError::UnsupportedGeometry
    );

    let mut bad_spec = spec;
    bad_spec.origin[0] = f64::NAN;
    assert_eq!(
        sample_slab_plane(
            &stack,
            &store,
            &bad_spec,
            slab(SlabProjection::Average, 2.0),
            usize::MAX,
            &cancel,
        )
        .unwrap_err(),
        SlabError::InvalidPlane
    );

    let mut huge_spec = spec;
    huge_spec.columns = MPR_MAX_PLANE_PIXELS + 1;
    huge_spec.rows = 1;
    assert_eq!(
        sample_slab_plane(
            &stack,
            &store,
            &huge_spec,
            slab(SlabProjection::Average, 2.0),
            usize::MAX,
            &cancel,
        )
        .unwrap_err(),
        SlabError::PlaneTooLarge
    );

    let mut overflow_spec = spec;
    overflow_spec.columns = usize::MAX;
    overflow_spec.rows = 2;
    assert_eq!(
        sample_slab_plane(
            &stack,
            &store,
            &overflow_spec,
            slab(SlabProjection::Average, 2.0),
            usize::MAX,
            &cancel,
        )
        .unwrap_err(),
        SlabError::Overflow
    );

    let cancelled = CancelFlag::new();
    cancelled.cancel();
    assert_eq!(
        sample_slab_plane(
            &stack,
            &store,
            &spec,
            slab(SlabProjection::Mip, 2.0),
            usize::MAX,
            &cancelled,
        )
        .unwrap_err(),
        SlabError::Cancelled
    );
}
