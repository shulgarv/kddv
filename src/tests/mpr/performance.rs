use super::*;
use kddv_native::mpr_load::MprSeriesKey;
use kddv_native::mpr_orientation::{MprOrientation, ObliquePlane, PlaneGeometryKey};
use kddv_native::mpr_view::MprLayout;

static N12_PROBE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
#[ignore]
fn n11a_large_synthetic_batch_builds_and_timing() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::large();
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n11a-large-probe", || {}, synthetic.reader())
            .unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 170, loader);
    enter_mpr(&mut app, &ctx);
    app.ensure_mpr_textures(&ctx);
    // Sagittal active, single panel. Threshold is 2 logical points.
    let geometry = app.view_geometry.expect("geometry");
    let start = geometry.area.center();
    let mut times = Vec::new();
    for sample in 0..crate::timing::RUNS as u64 {
        let direction = if sample % 2 == 0 { 1.0 } else { -1.0 };
        let mut events = vec![
            pointer_moved(start),
            pointer_button(start, egui::PointerButton::Primary, true),
        ];
        let mut y = start.y;
        // 20 moves × 4 points = 80 points, 40 steps.
        for _ in 0..20 {
            y -= 4.0 * direction;
            events.push(pointer_moved(egui::pos2(start.x, y)));
        }
        reset_mpr_counts(&mut app);
        let started = std::time::Instant::now();
        app.process_early_input(&events, ms(2 + sample), &ctx);
        app.ensure_mpr_textures(&ctx);
        let elapsed = started.elapsed();
        let mpr = app.mpr.as_ref().unwrap();
        times.push(elapsed.as_micros());
        assert_eq!(mpr.plane_builds, [0, 1, 0], "sample {sample}");
        assert_eq!(mpr.texture_loads, [0, 1, 0], "sample {sample}");
        let end = egui::pos2(start.x, y);
        app.process_early_input(
            &[pointer_button(end, egui::PointerButton::Primary, false)],
            ms(2 + sample),
            &ctx,
        );
    }
    println!(
        "N11A_LARGE moves=20 builds_per_batch=1 loads_per_batch=1 {}",
        crate::timing::summary(&times)
    );
}

#[test]
#[ignore]
fn n11k_large_rotation_hold_timing() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::large();
    let mut app = mpr_app(&ctx, "kddv-test-n11k-large-hold", &synthetic, 170, true);
    let active = app.mpr.as_ref().unwrap().view.active_projection();
    let active_texture = mpr_texture_ids(&app)[active.index()];
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(0),
        &ctx,
    );
    app.flush_mpr_target();
    app.ensure_mpr_textures(&ctx);
    let mut samples = Vec::new();
    let mut builds = [0u64; 3];
    for sample in 1..=crate::timing::RUNS as u64 {
        reset_mpr_counts(&mut app);
        let now = ms(15 * sample);
        let started = std::time::Instant::now();
        let due = app.auto_scroll_step(now);
        assert!(due.is_some(), "rotation hold stopped at sample {sample}");
        app.flush_mpr_target();
        app.ensure_mpr_textures(&ctx);
        samples.push(started.elapsed().as_micros());
        let mpr = app.mpr.as_ref().unwrap();
        assert_eq!(
            mpr.plane_builds[active.index()],
            0,
            "active pane must stay cached at sample {sample}"
        );
        assert!(MprProjection::ALL
            .iter()
            .any(|projection| *projection != active && mpr.plane_builds[projection.index()] > 0));
        assert_eq!(mpr_texture_ids(&app)[active.index()], active_texture);
        for (total, count) in builds.iter_mut().zip(mpr.plane_builds) {
            *total += count;
        }
    }
    app.process_early_input(
        &[release_key(egui::Key::L), release_key(egui::Key::R)],
        ms(15 * (crate::timing::RUNS as u64 + 1)),
        &ctx,
    );
    println!(
        "N11K_LARGE active={active:?} builds_including_warmup={builds:?} {}",
        crate::timing::summary(&samples)
    );
}

#[test]
#[ignore = "release N12a rotation stage probe for 512x512x341"]
fn n12a_large_rotation_stage_probe_341() {
    let _guard = N12_PROBE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    run_n12a_probe(341);
}

#[test]
#[ignore = "release N12a rotation stage probe for 512x512x554"]
fn n12a_large_rotation_stage_probe_554() {
    let _guard = N12_PROBE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    run_n12a_probe(554);
}

#[test]
#[ignore = "release N12d long-series scroll probe for 512x512x341"]
fn n12d_large_scroll_probe_341() {
    let _guard = N12_PROBE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    run_n12d_scroll_probe(341);
}

#[test]
#[ignore = "release N12d long-series scroll probe for 512x512x554"]
fn n12d_large_scroll_probe_554() {
    let _guard = N12_PROBE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    run_n12d_scroll_probe(554);
}

#[derive(Clone, Debug, PartialEq)]
struct N12aState {
    active: MprProjection,
    point: [f64; 3],
    orientation: Option<MprOrientation>,
    cameras: [Camera; 3],
    camera: Camera,
}

fn n12a_state(app: &KddvApp) -> N12aState {
    let mpr = app.mpr.as_ref().expect("mpr");
    N12aState {
        active: mpr.view.active_projection(),
        point: mpr.view.point_patient(),
        orientation: mpr.view.orientation().cloned(),
        cameras: mpr.cameras,
        camera: app.camera(),
    }
}

fn n12a_active_texture_id(app: &KddvApp, active: MprProjection) -> egui::TextureId {
    app.mpr
        .as_ref()
        .and_then(|mpr| mpr.pane_for(active))
        .and_then(|pane| pane.texture.as_ref())
        .expect("active pane texture")
        .id()
}

fn n12a_active_pane_size(app: &KddvApp, active: MprProjection) -> (usize, usize) {
    let mpr = app.mpr.as_ref().expect("mpr");
    let pane = mpr.pane_for(active).expect("active pane");
    let image = pane.frame.image();
    // `pane.geometry` is the base orthogonal plane; the actual image grid of
    // an oblique plane lives in `pane.plane`, which is also what N11 uses.
    let plane = pane.plane.as_ref().expect("pane plane");
    assert_eq!(image.columns(), plane.columns);
    assert_eq!(image.rows(), plane.rows);
    (image.columns(), image.rows())
}

fn n12a_expected_builds(layout: MprLayout, active: MprProjection) -> [u64; 3] {
    if !layout.is_triptych() {
        return [0; 3];
    }
    let mut builds = [1; 3];
    builds[active.index()] = 0;
    builds
}

fn n12a_visible_mask(layout: MprLayout, active: MprProjection) -> [bool; 3] {
    if layout.is_triptych() {
        return [true; 3];
    }
    let mut visible = [false; 3];
    visible[active.index()] = true;
    visible
}

fn n12a_install_mpr(
    ctx: &egui::Context,
    app: &mut KddvApp,
    volume: &Arc<MprVolume>,
    key: MprSeriesKey,
    voxel: [usize; 3],
    budget: usize,
    layout: MprLayout,
    lines: bool,
) {
    // Drop the old panes before preparing the next configuration: the dense
    // volume is one shared `Arc<MprVolume>`, there is never a second copy.
    app.mpr = None;
    app.reset_gestures();
    let mut mpr = crate::mpr_ui::MprUi::new(
        Arc::clone(volume),
        key,
        voxel[2],
        [voxel[0] as f64, voxel[1] as f64],
        MprProjection::Sagittal,
        layout,
        budget,
    );
    let slot = app.window_slot();
    let values = app.current_window_values();
    if let Err(failure) = mpr.sync_frames(slot, values) {
        panic!("N12a base sync: {}", failure.message);
    }
    mpr.crosshair_visible = lines;
    app.mpr = Some(mpr);
    app.set_camera(app.mpr.as_ref().expect("mpr").cameras[MprProjection::Sagittal.index()]);
    app.mpr_notice = None;
    app.reset_gestures();
    app.ensure_mpr_textures(ctx);
    reset_mpr_counts(app);
}

fn n12a_overlay_and_draw(
    ctx: &egui::Context,
    app: &mut KddvApp,
    layout: MprLayout,
) -> (u128, u128) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(900.0, 720.0),
        )),
        ..Default::default()
    };
    if layout.is_triptych() {
        let overlay_started = std::time::Instant::now();
        let overlays = app.prepare_mpr_triptych_overlays();
        let overlay = overlay_started.elapsed().as_micros();
        let draw_started = std::time::Instant::now();
        let mut output = ctx.run_ui(input, |ui| {
            let mpr = app.mpr.as_ref().expect("mpr");
            let _ = draw_mpr_triptych(ui, mpr, &overlays, false);
        });
        output.textures_delta.clear();
        (overlay, draw_started.elapsed().as_micros())
    } else {
        let overlay_started = std::time::Instant::now();
        let overlay = app.prepare_tool_overlay();
        let overlay_us = overlay_started.elapsed().as_micros();
        let draw_started = std::time::Instant::now();
        let mut output = ctx.run_ui(input, |ui| {
            let mpr = app.mpr.as_ref().expect("mpr");
            let _ = draw_mpr_pane(ui, mpr, &app.camera(), false, &overlay);
        });
        output.textures_delta.clear();
        (overlay_us, draw_started.elapsed().as_micros())
    }
}

fn n12a_print_stage(
    volume: &str,
    layout: MprLayout,
    active: MprProjection,
    lines: &str,
    phase: &str,
    stage: &str,
    times: &[u128],
) {
    println!(
        "N12A_LARGE_STAGE volume={volume} layout={} active={active:?} lines={lines} phase={phase} stage={stage} gpu=not_measured {}",
        if layout.is_triptych() { "triptych" } else { "single" },
        crate::timing::summary(times)
    );
}

fn n12a_collect_stage(
    view: &mut MprView,
    layout: MprLayout,
    pane_keys: &mut [Option<PlaneGeometryKey>; 3],
    slot: WindowSlot,
    values: WindowValues,
    times: &mut [Vec<u128>; 3],
) {
    let visible = n12a_visible_mask(layout, view.active_projection());
    let cancel = CancelFlag::new();
    // The immediate press step is outside the measured warmup/100 loop, the
    // same as in the real event hold probe above.
    assert!(view.rotate_active(1.0), "N12a initial rotation");
    for _ in 0..crate::timing::RUNS {
        assert!(view.rotate_active(1.0), "N12a rotation step");
        let mut planes: [Option<ObliquePlane>; 3] = [None, None, None];
        let mut geometry_ns = 0u128;
        for projection in MprProjection::ALL {
            if !visible[projection.index()] {
                continue;
            }
            let started = std::time::Instant::now();
            let plane = view.oblique_plane(projection).expect("N12a oblique plane");
            geometry_ns += started.elapsed().as_nanos();
            planes[projection.index()] = Some(plane);
        }
        let mut keys: [Option<PlaneGeometryKey>; 3] = [None; 3];
        for (index, key) in keys.iter_mut().enumerate() {
            *key = planes[index].as_ref().map(|plane| plane.identity());
        }
        let mut images: [Option<frame::Image>; 3] = [None, None, None];
        let mut sample_ns = 0u128;
        for index in 0..3 {
            let Some(plane) = planes[index].as_ref() else {
                continue;
            };
            let key = keys[index].expect("plane key");
            if pane_keys[index] == Some(key) {
                continue;
            }
            let started = std::time::Instant::now();
            let image = view
                .sample_oblique_plane(plane, &cancel)
                .expect("N12a oblique sample");
            sample_ns += started.elapsed().as_nanos();
            images[index] = Some(image);
        }
        let mut wc_ns = 0u128;
        for image in images {
            let Some(image) = image else {
                continue;
            };
            let started = std::time::Instant::now();
            let frame = FrameState::from_image_with_window(image, slot, values);
            wc_ns += started.elapsed().as_nanos();
            assert!(!frame.pixels().is_empty());
        }
        for index in 0..3 {
            if let Some(key) = keys[index] {
                if visible[index] {
                    pane_keys[index] = Some(key);
                }
            }
        }
        times[0].push(geometry_ns / 1_000);
        times[1].push(sample_ns / 1_000);
        times[2].push(wc_ns / 1_000);
    }
}

fn run_n12a_probe(slices: usize) {
    let ctx = egui::Context::default();
    let synthetic = match slices {
        341 => Synthetic::large(),
        554 => Synthetic::large_554(),
        _ => Synthetic::large_with_slices(slices),
    };
    let volume_label = format!("512x512x{slices}");
    let spacing_label = format!(
        "{}/{}/{}",
        synthetic.spacing[0], synthetic.spacing[1], synthetic.spacing[2]
    );
    let shown_slice = slices / 2;
    let mut app = mpr_app(
        &ctx,
        &format!("kddv-test-n12a-large-{slices}"),
        &synthetic,
        shown_slice,
        false,
    );
    let base_mpr = app.mpr.as_ref().expect("mpr");
    let volume: Arc<MprVolume> = Arc::clone(&base_mpr.view.volume);
    let key = base_mpr.view.key;
    let budget = base_mpr.budget_bytes;
    let voxel = base_mpr.view.nearest_voxel();
    let base_state = n12a_state(&app);
    let base_view = base_mpr.view.clone();
    let slot = app.window_slot();
    let values = app.current_window_values();
    assert_eq!(base_state.active, MprProjection::Sagittal);
    println!(
        "N12A_LARGE_VOLUME volume={volume_label} spacing={spacing_label} voxels={} data_bytes={} metadata_bytes={} total_bytes={}",
        volume.voxel_count().expect("voxels"),
        volume.data_bytes(),
        volume.metadata_bytes(),
        volume.bytes_used()
    );

    // Geometry / HU+mask / W/C are measured without app panes on a cloned
    // MprView (shared volume Arc, no second dense copy). Rotation configs use
    // the real input -> flush -> ensure -> egui overlay/draw path below.
    let mut phase_states: [Option<N12aState>; 2] = [None, None];
    let phase_projections = [MprProjection::Sagittal, MprProjection::Coronal];
    for layout in [MprLayout::Single, MprLayout::Triptych] {
        for lines in [false, true] {
            n12a_install_mpr(&ctx, &mut app, &volume, key, voxel, budget, layout, lines);
            assert_eq!(n12a_state(&app), base_state, "base point/camera match");
            let lines_label = if lines { "on" } else { "off" };
            let mut clock = 0u64;
            for (phase_index, expected_active) in phase_projections.iter().enumerate() {
                let phase_label = format!("{}", phase_index + 1);
                if phase_index == 1 {
                    clock += 10;
                    app.process_early_input(
                        &[press(egui::Key::Tab, Some(egui::Key::Tab))],
                        ms(clock),
                        &ctx,
                    );
                    assert_eq!(
                        app.mpr.as_ref().expect("mpr").view.active_projection(),
                        *expected_active,
                        "Tab reaches the second panel"
                    );
                    app.ensure_mpr_textures(&ctx);
                    reset_mpr_counts(&mut app);
                }
                let active = *expected_active;
                assert_eq!(
                    app.mpr.as_ref().expect("mpr").view.active_projection(),
                    active
                );
                clock += 10;
                app.process_early_input(
                    &[
                        press(egui::Key::R, Some(egui::Key::R)),
                        press(egui::Key::L, Some(egui::Key::L)),
                    ],
                    ms(clock),
                    &ctx,
                );
                app.flush_mpr_target();
                app.ensure_mpr_textures(&ctx);
                reset_mpr_counts(&mut app);
                assert_eq!(
                    app.mpr.as_ref().expect("mpr").view.active_projection(),
                    active
                );
                let active_texture = n12a_active_texture_id(&app, active);
                let active_size = n12a_active_pane_size(&app, active);
                let expected_builds = n12a_expected_builds(layout, active);
                let mut full_no_render = Vec::with_capacity(crate::timing::RUNS);
                let mut texture_egui = Vec::with_capacity(crate::timing::RUNS);
                let mut overlay_egui = Vec::with_capacity(crate::timing::RUNS);
                let mut draw_egui_cpu = Vec::with_capacity(crate::timing::RUNS);
                let mut full_with_draw = Vec::with_capacity(crate::timing::RUNS);
                let mut builds_total = [0u64; 3];
                let mut loads_total = [0u64; 3];
                let mut dim_min = [[usize::MAX; 2]; 3];
                let mut dim_max = [[0usize; 2]; 3];
                for sample in 1..=crate::timing::RUNS {
                    reset_mpr_counts(&mut app);
                    let now = ms(clock + 15 * sample as u64);
                    let started = std::time::Instant::now();
                    let due = app.auto_scroll_step(now);
                    assert!(due.is_some(), "rotation hold stopped at sample {sample}");
                    app.flush_mpr_target();
                    let flush_done = std::time::Instant::now();
                    app.ensure_mpr_textures(&ctx);
                    let texture_done = std::time::Instant::now();
                    let (overlay_us, draw_us) = n12a_overlay_and_draw(&ctx, &mut app, layout);
                    let draw_done = std::time::Instant::now();
                    full_no_render.push(texture_done.duration_since(started).as_micros());
                    texture_egui.push(texture_done.duration_since(flush_done).as_micros());
                    overlay_egui.push(overlay_us);
                    draw_egui_cpu.push(draw_us);
                    full_with_draw.push(draw_done.duration_since(started).as_micros());
                    let mpr = app.mpr.as_ref().expect("mpr");
                    assert_eq!(mpr.plane_builds, expected_builds, "builds sample {sample}");
                    assert_eq!(mpr.texture_loads, expected_builds, "loads sample {sample}");
                    assert_eq!(
                        mpr.plane_builds[active.index()],
                        0,
                        "active pane must stay cached at sample {sample}"
                    );
                    assert_eq!(
                        n12a_active_texture_id(&app, active),
                        active_texture,
                        "active texture replaced at sample {sample}"
                    );
                    let active_pane = mpr.pane_for(active).expect("active pane");
                    assert_eq!(
                        (
                            active_pane.frame.image().columns(),
                            active_pane.frame.image().rows()
                        ),
                        active_size,
                        "active pane size changed at sample {sample}"
                    );
                    assert!(
                        active_pane
                            .texture
                            .as_ref()
                            .is_some_and(|_| !active_pane.texture_dirty),
                        "active texture dirty at sample {sample}"
                    );
                    for projection in MprProjection::ALL {
                        let index = projection.index();
                        if expected_builds[index] == 0 {
                            continue;
                        }
                        let pane = mpr.pane_for(projection).expect("rebuilt pane");
                        let image = pane.frame.image();
                        let plane = pane.plane.as_ref().expect("rebuilt pane plane");
                        assert_eq!(image.columns(), plane.columns);
                        assert_eq!(image.rows(), plane.rows);
                        let dims = [image.columns(), image.rows()];
                        for axis in 0..2 {
                            dim_min[index][axis] = dim_min[index][axis].min(dims[axis]);
                            dim_max[index][axis] = dim_max[index][axis].max(dims[axis]);
                        }
                    }
                    for index in 0..3 {
                        builds_total[index] += mpr.plane_builds[index];
                        loads_total[index] += mpr.texture_loads[index];
                    }
                }
                let expected_total =
                    expected_builds.map(|count| count * crate::timing::RUNS as u64);
                assert_eq!(builds_total, expected_total);
                assert_eq!(loads_total, expected_total);
                let state = n12a_state(&app);
                if let Some(expected) = phase_states[phase_index].clone() {
                    assert_eq!(state, expected, "point/camera/angle sequence match");
                } else {
                    phase_states[phase_index] = Some(state);
                }
                let mut rebuilt_dims = String::new();
                for projection in MprProjection::ALL {
                    let index = projection.index();
                    if dim_max[index][0] == 0 {
                        continue;
                    }
                    if !rebuilt_dims.is_empty() {
                        rebuilt_dims.push(',');
                    }
                    rebuilt_dims.push_str(&format!(
                        "{projection:?}:{}x{}..{}x{}",
                        dim_min[index][0], dim_min[index][1], dim_max[index][0], dim_max[index][1]
                    ));
                }
                if rebuilt_dims.is_empty() {
                    rebuilt_dims.push_str("none");
                }
                println!(
                    "N12A_LARGE_META volume={volume_label} spacing={spacing_label} layout={} active={active:?} lines={lines_label} phase={phase_label} plane_builds_total={builds_total:?} texture_loads_total={loads_total:?} active_builds=0 active_texture_same=true active_size={}x{} rebuilt_dims={rebuilt_dims}",
                    if layout.is_triptych() { "triptych" } else { "single" },
                    active_size.0,
                    active_size.1,
                );
                n12a_print_stage(
                    &volume_label,
                    layout,
                    active,
                    lines_label,
                    &phase_label,
                    "full_no_render",
                    &full_no_render,
                );
                n12a_print_stage(
                    &volume_label,
                    layout,
                    active,
                    lines_label,
                    &phase_label,
                    "texture_egui",
                    &texture_egui,
                );
                n12a_print_stage(
                    &volume_label,
                    layout,
                    active,
                    lines_label,
                    &phase_label,
                    "overlay_egui",
                    &overlay_egui,
                );
                n12a_print_stage(
                    &volume_label,
                    layout,
                    active,
                    lines_label,
                    &phase_label,
                    "draw_egui_cpu",
                    &draw_egui_cpu,
                );
                n12a_print_stage(
                    &volume_label,
                    layout,
                    active,
                    lines_label,
                    &phase_label,
                    "full_with_draw",
                    &full_with_draw,
                );
                clock += 15 * crate::timing::RUNS as u64 + 1;
                app.process_early_input(
                    &[release_key(egui::Key::L), release_key(egui::Key::R)],
                    ms(clock),
                    &ctx,
                );
                clock += 10;
            }
        }
    }

    // Stage breakdown on the same angle sequence (fixed 1° per step, initial
    // press step outside the warmup/100 loop). It does not create panes,
    // textures or a second volume.
    for layout in [MprLayout::Single, MprLayout::Triptych] {
        let mut view = base_view.clone();
        view.set_active_projection(MprProjection::Sagittal);
        let mut pane_keys: [Option<PlaneGeometryKey>; 3] = [None; 3];
        for projection in MprProjection::ALL {
            pane_keys[projection.index()] = Some(
                view.oblique_plane(projection)
                    .expect("base plane")
                    .identity(),
            );
        }
        for (phase_index, expected_active) in phase_projections.iter().enumerate() {
            let active = *expected_active;
            if phase_index == 1 {
                view.set_active_projection(active);
                for projection in MprProjection::ALL {
                    let visible = layout.is_triptych() || projection == active;
                    if visible {
                        pane_keys[projection.index()] = Some(
                            view.oblique_plane(projection)
                                .expect("phase plane")
                                .identity(),
                        );
                    }
                }
            }
            assert_eq!(view.active_projection(), active);
            let mut stage_times: [Vec<u128>; 3] =
                std::array::from_fn(|_| Vec::with_capacity(crate::timing::RUNS));
            n12a_collect_stage(
                &mut view,
                layout,
                &mut pane_keys,
                slot,
                values,
                &mut stage_times,
            );
            let expected = phase_states[phase_index]
                .as_ref()
                .expect("canonical phase state");
            assert_eq!(view.point_patient(), expected.point);
            assert_eq!(
                view.orientation().cloned(),
                expected.orientation,
                "stage probe rotation sequence differs from the event probe"
            );
            let phase_label = format!("{}", phase_index + 1);
            for (index, stage) in ["geometry", "hu_mask", "wc"].into_iter().enumerate() {
                n12a_print_stage(
                    &volume_label,
                    layout,
                    active,
                    "n/a",
                    &phase_label,
                    stage,
                    &stage_times[index],
                );
            }
        }
    }

    // Separate control: C toggles crosshair visibility without rotation.
    // Every sample alternates lines on/off and must build/upload nothing.
    for layout in [MprLayout::Single, MprLayout::Triptych] {
        n12a_install_mpr(&ctx, &mut app, &volume, key, voxel, budget, layout, false);
        let baseline = n12a_state(&app);
        let active = MprProjection::Sagittal;
        let active_texture = n12a_active_texture_id(&app, active);
        let active_size = n12a_active_pane_size(&app, active);
        let mut full_no_render = Vec::with_capacity(crate::timing::RUNS);
        let mut texture_egui = Vec::with_capacity(crate::timing::RUNS);
        let mut overlay_egui = Vec::with_capacity(crate::timing::RUNS);
        let mut draw_egui_cpu = Vec::with_capacity(crate::timing::RUNS);
        let mut full_with_draw = Vec::with_capacity(crate::timing::RUNS);
        for sample in 1..=crate::timing::RUNS {
            reset_mpr_counts(&mut app);
            let now = ms(10_000 + 50 * sample as u64);
            let started = std::time::Instant::now();
            app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], now, &ctx);
            let press_done = std::time::Instant::now();
            app.ensure_mpr_textures(&ctx);
            let texture_done = std::time::Instant::now();
            let (overlay_us, draw_us) = n12a_overlay_and_draw(&ctx, &mut app, layout);
            let draw_done = std::time::Instant::now();
            full_no_render.push(texture_done.duration_since(started).as_micros());
            texture_egui.push(texture_done.duration_since(press_done).as_micros());
            overlay_egui.push(overlay_us);
            draw_egui_cpu.push(draw_us);
            full_with_draw.push(draw_done.duration_since(started).as_micros());
            let mpr = app.mpr.as_ref().expect("mpr");
            assert_eq!(mpr.plane_builds, [0; 3], "C must not build sample {sample}");
            assert_eq!(
                mpr.texture_loads, [0; 3],
                "C must not upload sample {sample}"
            );
            assert_eq!(
                n12a_active_texture_id(&app, active),
                active_texture,
                "C replaced active texture at sample {sample}"
            );
            assert_eq!(n12a_active_pane_size(&app, active), active_size);
            assert_eq!(
                n12a_state(&app),
                baseline,
                "C changed view at sample {sample}"
            );
            assert_eq!(
                mpr.crosshair_visible,
                sample % 2 == 1,
                "C toggles lines at sample {sample}"
            );
        }
        println!(
            "N12A_LARGE_META volume={volume_label} spacing={spacing_label} layout={} active={active:?} lines=toggle phase=none plane_builds_total=[0, 0, 0] texture_loads_total=[0, 0, 0] active_builds=0 active_texture_same=true active_size={}x{} rebuilt_dims=none",
            if layout.is_triptych() { "triptych" } else { "single" },
            active_size.0,
            active_size.1,
        );
        n12a_print_stage(
            &volume_label,
            layout,
            active,
            "toggle",
            "none",
            "full_no_render",
            &full_no_render,
        );
        n12a_print_stage(
            &volume_label,
            layout,
            active,
            "toggle",
            "none",
            "texture_egui",
            &texture_egui,
        );
        n12a_print_stage(
            &volume_label,
            layout,
            active,
            "toggle",
            "none",
            "overlay_egui",
            &overlay_egui,
        );
        n12a_print_stage(
            &volume_label,
            layout,
            active,
            "toggle",
            "none",
            "draw_egui_cpu",
            &draw_egui_cpu,
        );
        n12a_print_stage(
            &volume_label,
            layout,
            active,
            "toggle",
            "none",
            "full_with_draw",
            &full_with_draw,
        );
    }
}

fn n12d_route_steps() -> Vec<i32> {
    let mut steps = Vec::with_capacity(crate::timing::RUNS);
    steps.extend(std::iter::repeat(1).take(55));
    steps.extend(std::iter::repeat(-1).take(25));
    steps.extend(std::iter::repeat(1).take(25));
    assert_eq!(steps.len(), crate::timing::RUNS);
    steps
}

fn n12d_print_stage(
    volume: &str,
    mode: &str,
    layout: &str,
    plane: &str,
    input: &str,
    stage: &str,
    times: &[u128],
) {
    println!(
        "N12D_LARGE_STAGE volume={volume} mode={mode} layout={layout} plane={plane} input={input} stage={stage} gpu=not_measured {}",
        crate::timing::summary(times)
    );
}

struct N12d2dTimings {
    input: Vec<u128>,
    decode: Vec<u128>,
    apply: Vec<u128>,
    overlay: Vec<u128>,
    draw: Vec<u128>,
    no_render: Vec<u128>,
    with_draw: Vec<u128>,
}

struct N12d2dOutcome {
    final_slice: usize,
    final_info: String,
    final_pixels: Vec<u8>,
    events: u64,
    nav_events: u64,
    updates: u64,
    route_us: u128,
    timings: N12d2dTimings,
}

fn run_n12d_2d_route(
    ctx: &egui::Context,
    synthetic: &Synthetic,
    slices: usize,
    input: &str,
) -> N12d2dOutcome {
    let shown_slice = slices / 2;
    let name = format!("kddv-test-n12d-2d-{slices}-{input}");
    let loader = MprLoader::spawn_with_reader(&name, || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(ctx, synthetic, false, shown_slice, loader);
    let geometry = app.view_geometry.expect("2D geometry");
    let threshold = slice_drag_threshold(f64::from(geometry.area.height()), slices);
    assert!(
        (threshold - 2.0).abs() < 1e-9,
        "N12d 2D threshold {threshold}"
    );
    let start = geometry.area.center();
    let steps = n12d_route_steps();
    let mut input_times = Vec::with_capacity(crate::timing::RUNS);
    let mut decode_times = Vec::with_capacity(crate::timing::RUNS);
    let mut apply_times = Vec::with_capacity(crate::timing::RUNS);
    let mut overlay_times = Vec::with_capacity(crate::timing::RUNS);
    let mut draw_times = Vec::with_capacity(crate::timing::RUNS);
    let mut no_render_times = Vec::with_capacity(crate::timing::RUNS);
    let mut with_draw_times = Vec::with_capacity(crate::timing::RUNS);
    let mut events_total = 0u64;
    let mut nav_total = 0u64;
    let mut updates = 0u64;
    let mut y = start.y;
    let route_started = std::time::Instant::now();
    if input == "drag" {
        app.process_early_input(
            &[
                pointer_moved(start),
                pointer_button(start, egui::PointerButton::Primary, true),
            ],
            ms(0),
            ctx,
        );
        events_total += 2;
    }
    for (index, direction) in steps.iter().copied().enumerate() {
        let now = ms(100 + index as u64 * 20);
        let before = requested_position(&app).slice;
        let events: Vec<egui::Event> = if input == "drag" {
            let mut batch = Vec::with_capacity(4);
            for _ in 0..4 {
                y -= direction as f32 * (threshold as f32 / 4.0);
                batch.push(pointer_moved(egui::pos2(start.x, y)));
            }
            batch
        } else {
            let key = if direction > 0 {
                egui::Key::K
            } else {
                egui::Key::J
            };
            vec![press(key, Some(key))]
        };
        let started = std::time::Instant::now();
        app.process_early_input(&events, now, ctx);
        let input_done = std::time::Instant::now();
        let after = requested_position(&app).slice;
        assert_eq!(
            after as i64,
            before as i64 + i64::from(direction),
            "N12d 2D route step {index}"
        );
        let id = match &app.state {
            ViewState::Directory(directory) => directory
                .session()
                .outstanding_id()
                .expect("N12d 2D request"),
            _ => panic!("N12d 2D directory expected"),
        };
        let decode_started = std::time::Instant::now();
        let image = synthetic.image_with_instance(after, Some(after as i64 + 1));
        let decode_done = std::time::Instant::now();
        let response = DecodeResponse {
            generation: app.generation,
            id,
            result: Ok(image),
        };
        let apply_started = std::time::Instant::now();
        app.finish_decode(ctx, now, response);
        let apply_done = std::time::Instant::now();
        match &app.state {
            ViewState::Directory(directory) => assert_eq!(
                directory
                    .session()
                    .shown()
                    .expect("shown 2D frame")
                    .position
                    .slice,
                after
            ),
            _ => panic!("N12d 2D directory expected"),
        }
        let overlay_started = std::time::Instant::now();
        let overlay = app.prepare_tool_overlay();
        let overlay_done = std::time::Instant::now();
        let draw_started = std::time::Instant::now();
        let screen = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 720.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(screen, |ui| {
            let ViewState::Directory(directory) = &app.state else {
                panic!("N12d 2D directory expected");
            };
            let view = directory.shown.as_ref().expect("N12d 2D shown");
            let _ = draw_image(ui, view, &app.camera(), false, &overlay);
        });
        output.textures_delta.clear();
        let draw_done = std::time::Instant::now();
        input_times.push(input_done.duration_since(started).as_micros());
        decode_times.push(decode_done.duration_since(decode_started).as_micros());
        apply_times.push(apply_done.duration_since(apply_started).as_micros());
        overlay_times.push(overlay_done.duration_since(overlay_started).as_micros());
        draw_times.push(draw_done.duration_since(draw_started).as_micros());
        no_render_times.push(apply_done.duration_since(started).as_micros());
        with_draw_times.push(draw_done.duration_since(started).as_micros());
        updates += 1;
        if input == "drag" {
            events_total += events.len() as u64;
            nav_total += events.len() as u64;
        } else {
            events_total += 1;
            nav_total += 1;
            let key = if direction > 0 {
                egui::Key::K
            } else {
                egui::Key::J
            };
            app.process_early_input(&[release_key(key)], now + ms(1), ctx);
            events_total += 1;
            assert_eq!(requested_position(&app).slice, after);
        }
    }
    if input == "drag" {
        let release = pointer_button(egui::pos2(start.x, y), egui::PointerButton::Primary, false);
        app.process_early_input(&[release], ms(100 + steps.len() as u64 * 20), ctx);
        events_total += 1;
        assert!(app.pointer_gesture.is_none());
    }
    let route_us = route_started.elapsed().as_micros();
    let final_slice = requested_position(&app).slice;
    match &app.state {
        ViewState::Directory(directory) => assert_eq!(
            directory
                .session()
                .shown()
                .expect("final shown")
                .position
                .slice,
            final_slice
        ),
        _ => panic!("N12d 2D directory expected"),
    }
    let final_info = app.current_info_prefix().expect("final info");
    let final_pixels = shown_pixels(&app);
    N12d2dOutcome {
        final_slice,
        final_info,
        final_pixels,
        events: events_total,
        nav_events: nav_total,
        updates,
        route_us,
        timings: N12d2dTimings {
            input: input_times,
            decode: decode_times,
            apply: apply_times,
            overlay: overlay_times,
            draw: draw_times,
            no_render: no_render_times,
            with_draw: with_draw_times,
        },
    }
}

fn n12d_print_2d(volume: &str, spacing: &str, input: &str, outcome: &N12d2dOutcome) {
    println!(
        "N12D_LARGE_META volume={volume} spacing={spacing} mode=2d layout=single plane=straight input={input} events={} nav_events={} updates={} final_slice={} route_us={} builds=not_applicable texture_loads=not_applicable",
        outcome.events,
        outcome.nav_events,
        outcome.updates,
        outcome.final_slice,
        outcome.route_us,
    );
    for (stage, times) in [
        ("input_sync", &outcome.timings.input),
        ("decode_frame", &outcome.timings.decode),
        ("apply_frame", &outcome.timings.apply),
        ("overlay_egui", &outcome.timings.overlay),
        ("draw_egui_cpu", &outcome.timings.draw),
        ("full_no_render", &outcome.timings.no_render),
        ("full_with_draw", &outcome.timings.with_draw),
    ] {
        n12d_print_stage(volume, "2d", "single", "straight", input, stage, times);
    }
}

fn n12d_render_single(ctx: &egui::Context, app: &mut KddvApp) {
    let overlay = app.prepare_tool_overlay();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(900.0, 720.0),
        )),
        ..Default::default()
    };
    let mut drawn = None;
    let mut output = ctx.run_ui(input, |ui| {
        let mpr = app.mpr.as_ref().expect("mpr");
        drawn = Some(draw_mpr_pane(ui, mpr, &app.camera(), false, &overlay));
    });
    output.textures_delta.clear();
    let drawn = drawn.expect("N12d single pane drawn");
    assert!(drawn.showed, "N12d single pane drew no image");
    app.view_geometry = drawn.geometry;
}

fn n12d_install_mpr_config(
    ctx: &egui::Context,
    app: &mut KddvApp,
    volume: &Arc<MprVolume>,
    key: MprSeriesKey,
    voxel: [usize; 3],
    budget: usize,
    layout: MprLayout,
    oblique: bool,
) {
    n12a_install_mpr(ctx, app, volume, key, voxel, budget, layout, false);
    if oblique {
        let mpr = app.mpr.as_mut().expect("mpr");
        assert!(mpr.view.rotate_active(30.0), "N12d oblique rotation");
    }
    app.process_early_input(&[press(egui::Key::Tab, Some(egui::Key::Tab))], ms(0), ctx);
    app.ensure_mpr_textures(ctx);
    assert_eq!(
        app.mpr.as_ref().expect("mpr").view.active_projection(),
        MprProjection::Coronal
    );
    if layout.is_triptych() {
        let (geometries, active, showed) = render_triptych(ctx, app, egui::vec2(900.0, 720.0));
        assert!(geometries.iter().all(Option::is_some));
        assert!(showed, "N12d triptych drew no image");
        app.view_geometry = Some(active.expect("N12d active panel geometry"));
    } else {
        n12d_render_single(ctx, app);
    }
    app.ensure_mpr_textures(ctx);
    reset_mpr_counts(app);
}

#[derive(Clone, Debug, PartialEq)]
struct N12dMprFinal {
    active: MprProjection,
    point: [f64; 3],
    voxel: [usize; 3],
    orientation: Option<MprOrientation>,
    cameras: [Camera; 3],
    camera: Camera,
    plane_keys: [Option<PlaneGeometryKey>; 3],
    source_slice: Option<usize>,
}

struct N12dMprTimings {
    input_flush: Vec<u128>,
    texture: Vec<u128>,
    overlay: Vec<u128>,
    draw: Vec<u128>,
    no_render: Vec<u128>,
    with_draw: Vec<u128>,
}

struct N12dMprOutcome {
    final_state: N12dMprFinal,
    events: u64,
    nav_events: u64,
    updates: u64,
    builds_total: [u64; 3],
    loads_total: [u64; 3],
    route_us: u128,
    timings: N12dMprTimings,
}

fn run_n12d_mpr_route(
    ctx: &egui::Context,
    app: &mut KddvApp,
    layout: MprLayout,
    input: &str,
) -> N12dMprOutcome {
    let active = app.mpr.as_ref().expect("mpr").view.active_projection();
    assert_eq!(active, MprProjection::Coronal);
    let geometry = app.view_geometry.expect("MPR geometry");
    let dimension = app.mpr.as_ref().expect("mpr").view.plane_dimension(active);
    let threshold = slice_drag_threshold(f64::from(geometry.area.height()), dimension);
    assert!(
        (threshold - 2.0).abs() < 1e-9,
        "N12d MPR threshold {threshold}"
    );
    let start = geometry.area.center();
    let steps = n12d_route_steps();
    let mut input_times = Vec::with_capacity(crate::timing::RUNS);
    let mut texture_times = Vec::with_capacity(crate::timing::RUNS);
    let mut overlay_times = Vec::with_capacity(crate::timing::RUNS);
    let mut draw_times = Vec::with_capacity(crate::timing::RUNS);
    let mut no_render_times = Vec::with_capacity(crate::timing::RUNS);
    let mut with_draw_times = Vec::with_capacity(crate::timing::RUNS);
    let mut events_total = 0u64;
    let mut nav_total = 0u64;
    let mut updates = 0u64;
    let mut builds_total = [0u64; 3];
    let mut loads_total = [0u64; 3];
    let mut y = start.y;
    let route_started = std::time::Instant::now();
    if input == "drag" {
        app.process_early_input(
            &[
                pointer_moved(start),
                pointer_button(start, egui::PointerButton::Primary, true),
            ],
            ms(0),
            ctx,
        );
        events_total += 2;
    }
    for (index, direction) in steps.iter().copied().enumerate() {
        let now = ms(1000 + index as u64 * 20);
        let before_point = app.mpr.as_ref().expect("mpr").view.point_patient();
        let events: Vec<egui::Event> = if input == "drag" {
            let mut batch = Vec::with_capacity(4);
            for _ in 0..4 {
                y -= direction as f32 * (threshold as f32 / 4.0);
                batch.push(pointer_moved(egui::pos2(start.x, y)));
            }
            batch
        } else {
            let key = if direction > 0 {
                egui::Key::K
            } else {
                egui::Key::J
            };
            vec![press(key, Some(key))]
        };
        reset_mpr_counts(app);
        let started = std::time::Instant::now();
        app.process_early_input(&events, now, ctx);
        let input_done = std::time::Instant::now();
        let after_point = app.mpr.as_ref().expect("mpr").view.point_patient();
        assert_ne!(after_point, before_point, "N12d MPR route step {index}");
        let mpr = app.mpr.as_ref().expect("mpr");
        assert_eq!(
            mpr.plane_builds,
            [0, 0, 1],
            "N12d MPR builds at step {index}"
        );
        let builds = mpr.plane_builds;
        app.ensure_mpr_textures(ctx);
        let texture_done = std::time::Instant::now();
        let loads = app.mpr.as_ref().expect("mpr").texture_loads;
        assert_eq!(loads, [0, 0, 1], "N12d MPR loads at step {index}");
        let (overlay_us, draw_us) = n12a_overlay_and_draw(ctx, app, layout);
        let draw_done = std::time::Instant::now();
        input_times.push(input_done.duration_since(started).as_micros());
        texture_times.push(texture_done.duration_since(input_done).as_micros());
        overlay_times.push(overlay_us);
        draw_times.push(draw_us);
        no_render_times.push(texture_done.duration_since(started).as_micros());
        with_draw_times.push(draw_done.duration_since(started).as_micros());
        for axis in 0..3 {
            builds_total[axis] += builds[axis];
            loads_total[axis] += loads[axis];
        }
        updates += 1;
        if input == "drag" {
            events_total += events.len() as u64;
            nav_total += events.len() as u64;
        } else {
            events_total += 1;
            nav_total += 1;
            let key = if direction > 0 {
                egui::Key::K
            } else {
                egui::Key::J
            };
            reset_mpr_counts(app);
            app.process_early_input(&[release_key(key)], now + ms(1), ctx);
            events_total += 1;
            let mpr = app.mpr.as_ref().expect("mpr");
            assert_eq!(mpr.plane_builds, [0; 3], "N12d release builds");
            assert_eq!(mpr.texture_loads, [0; 3], "N12d release loads");
            assert_eq!(mpr.view.point_patient(), after_point);
        }
    }
    if input == "drag" {
        let release = pointer_button(egui::pos2(start.x, y), egui::PointerButton::Primary, false);
        reset_mpr_counts(app);
        app.process_early_input(&[release], ms(1000 + steps.len() as u64 * 20), ctx);
        events_total += 1;
        assert!(app.pointer_gesture.is_none());
        let mpr = app.mpr.as_ref().expect("mpr");
        assert_eq!(mpr.plane_builds, [0; 3], "N12d final release builds");
    }
    let route_us = route_started.elapsed().as_micros();
    let mpr = app.mpr.as_ref().expect("mpr");
    let final_state = N12dMprFinal {
        active: mpr.view.active_projection(),
        point: mpr.view.point_patient(),
        voxel: mpr.view.nearest_voxel(),
        orientation: mpr.view.orientation().cloned(),
        cameras: mpr.cameras,
        camera: app.camera(),
        plane_keys: MprProjection::ALL.map(|projection| {
            Some(
                mpr.view
                    .oblique_plane(projection)
                    .expect("N12d final oblique plane")
                    .identity(),
            )
        }),
        source_slice: match &app.state {
            ViewState::Directory(directory) => directory
                .session()
                .shown()
                .map(|shown| shown.position.slice),
            _ => None,
        },
    };
    N12dMprOutcome {
        final_state,
        events: events_total,
        nav_events: nav_total,
        updates,
        builds_total,
        loads_total,
        route_us,
        timings: N12dMprTimings {
            input_flush: input_times,
            texture: texture_times,
            overlay: overlay_times,
            draw: draw_times,
            no_render: no_render_times,
            with_draw: with_draw_times,
        },
    }
}

fn n12d_print_mpr(
    volume: &str,
    spacing: &str,
    layout: MprLayout,
    oblique: bool,
    input: &str,
    outcome: &N12dMprOutcome,
) {
    let layout_label = if layout.is_triptych() {
        "triptych"
    } else {
        "single"
    };
    let plane_label = if oblique { "oblique30" } else { "straight" };
    println!(
        "N12D_LARGE_META volume={volume} spacing={spacing} mode=mpr layout={layout_label} plane={plane_label} input={input} events={} nav_events={} updates={} builds_total={:?} texture_loads_total={:?} final_voxel={:?} final_point={:?} route_us={} active=Coronal",
        outcome.events,
        outcome.nav_events,
        outcome.updates,
        outcome.builds_total,
        outcome.loads_total,
        outcome.final_state.voxel,
        outcome.final_state.point,
        outcome.route_us,
    );
    for (stage, times) in [
        ("input_flush", &outcome.timings.input_flush),
        ("texture_egui", &outcome.timings.texture),
        ("overlay_egui", &outcome.timings.overlay),
        ("draw_egui_cpu", &outcome.timings.draw),
        ("full_no_render", &outcome.timings.no_render),
        ("full_with_draw", &outcome.timings.with_draw),
    ] {
        n12d_print_stage(
            volume,
            "mpr",
            layout_label,
            plane_label,
            input,
            stage,
            times,
        );
    }
}

fn run_n12d_scroll_probe(slices: usize) {
    let ctx = egui::Context::default();
    let synthetic = match slices {
        341 => Synthetic::large(),
        554 => Synthetic::large_554(),
        _ => Synthetic::large_with_slices(slices),
    };
    let volume_label = format!("512x512x{slices}");
    let spacing_label = format!(
        "{}/{}/{}",
        synthetic.spacing[0], synthetic.spacing[1], synthetic.spacing[2]
    );

    {
        let drag = run_n12d_2d_route(&ctx, &synthetic, slices, "drag");
        let keys = run_n12d_2d_route(&ctx, &synthetic, slices, "keys");
        assert_eq!(drag.final_slice, keys.final_slice, "N12d 2D final slice");
        assert_eq!(drag.final_info, keys.final_info, "N12d 2D final info");
        assert_eq!(drag.final_pixels, keys.final_pixels, "N12d 2D final pixels");
        assert_eq!(drag.updates, keys.updates, "N12d 2D update count");
        assert_eq!(drag.updates as usize, crate::timing::RUNS);
        assert!(drag.nav_events > keys.nav_events);
        n12d_print_2d(&volume_label, &spacing_label, "drag", &drag);
        n12d_print_2d(&volume_label, &spacing_label, "keys", &keys);
    }

    let shown_slice = slices / 2;
    let mut app = mpr_app(
        &ctx,
        &format!("kddv-test-n12d-large-{slices}"),
        &synthetic,
        shown_slice,
        false,
    );
    let base_mpr = app.mpr.as_ref().expect("mpr");
    let volume: Arc<MprVolume> = Arc::clone(&base_mpr.view.volume);
    let key = base_mpr.view.key;
    let budget = base_mpr.budget_bytes;
    let voxel = base_mpr.view.nearest_voxel();
    for layout in [MprLayout::Single, MprLayout::Triptych] {
        for oblique in [false, true] {
            let mut pair = Vec::new();
            for input in ["drag", "keys"] {
                n12d_install_mpr_config(
                    &ctx, &mut app, &volume, key, voxel, budget, layout, oblique,
                );
                let outcome = run_n12d_mpr_route(&ctx, &mut app, layout, input);
                assert_eq!(outcome.updates as usize, crate::timing::RUNS);
                assert_eq!(
                    outcome.builds_total,
                    [0, 0, crate::timing::RUNS as u64],
                    "N12d MPR builds total"
                );
                assert_eq!(
                    outcome.loads_total,
                    [0, 0, crate::timing::RUNS as u64],
                    "N12d MPR loads total"
                );
                n12d_print_mpr(
                    &volume_label,
                    &spacing_label,
                    layout,
                    oblique,
                    input,
                    &outcome,
                );
                pair.push(outcome);
            }
            assert_eq!(pair[0].final_state, pair[1].final_state);
            assert_eq!(pair[0].updates, pair[1].updates);
            assert!(pair[0].nav_events > pair[1].nav_events);
        }
    }
}
