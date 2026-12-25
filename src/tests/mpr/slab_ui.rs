//! N17i: single-MPR slab mode, thickness, async requests, labels and
//! measurement hiding/return.

use super::*;
use kddv_native::mpr_slab::{SlabProjection, SlabSpec};
use kddv_native::mpr_view::{MprSlabMode, SLAB_THICKNESS_PRESETS_MM};

fn slab_app(ctx: &egui::Context, name: &str, dimensions: [usize; 3]) -> KddvApp {
    let synthetic = Synthetic::anisotropic(dimensions);
    let loader = MprLoader::spawn_with_reader(name, || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(ctx, &synthetic, false, 1, loader);
    enter_mpr(&mut app, ctx);
    app.ensure_mpr_textures(ctx);
    app
}

fn wait_for_slab(app: &mut KddvApp, ctx: &egui::Context) {
    for step in 0..800 {
        app.poll_mpr(ctx, ms(1000 + step));
        if !app.mpr.as_ref().is_some_and(|mpr| mpr.slab_pending()) {
            app.flush_mpr_target();
            app.poll_mpr(ctx, ms(2000 + step));
            app.ensure_mpr_textures(ctx);
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("slab request did not finish");
}

fn press_key(app: &mut KddvApp, ctx: &egui::Context, key: egui::Key, at: u64) {
    app.process_early_input(&[press(key, Some(key))], ms(at), ctx);
    if key == egui::Key::X {
        app.process_early_input(&[release_key(key)], ms(at), ctx);
    }
}

fn press_shift_key(app: &mut KddvApp, ctx: &egui::Context, key: egui::Key, at: u64) {
    app.process_early_input(
        &[key_event(key, Some(key), true, egui::Modifiers::SHIFT)],
        ms(at),
        ctx,
    );
}

fn open_slab_mode(app: &mut KddvApp, ctx: &egui::Context, at: &mut u64, mode: egui::Key) {
    assert!(app.open_layer_menu(ms(*at)));
    *at += 1;
    assert!(app
        .mpr
        .as_ref()
        .and_then(|mpr| mpr.slab_dialog.as_ref())
        .is_some());
    press_key(app, ctx, mode, *at);
    *at += 1;
    press_key(app, ctx, egui::Key::Enter, *at);
    *at += 1;
}

#[test]
fn slab_probe_distinguishes_flushes_from_jobs() {
    let ctx = egui::Context::default();
    let mut app = slab_app(&ctx, "slab-probe", [7, 6, 9]);
    app.mpr.as_mut().unwrap().stats = Some(Default::default());
    let mut at = 10;
    open_slab_mode(&mut app, &ctx, &mut at, egui::Key::Num3);
    wait_for_slab(&mut app, &ctx);
    let s = app.mpr.as_ref().unwrap().stats.as_ref().unwrap();
    assert_eq!((s.submitted, s.taken, s.published, s.uploads), (1, 1, 1, 1));
    let before = s.flushes;
    app.flush_mpr_target();
    app.ensure_mpr_textures(&ctx);
    let s = app.mpr.as_ref().unwrap().stats.as_ref().unwrap();
    assert_eq!(s.flushes, before + 1);
    assert_eq!((s.submitted, s.revoked, s.uploads), (1, 0, 1));
    assert!(s.summary().contains("start 1  stop 0  done 1"));
    for (mpr, marker) in [(None, "SLAB STATS ON"), (app.mpr.as_ref(), "SLAB CPU")] {
        let mut output = ctx.run_ui(Default::default(), |ui| {
            egui::CentralPanel::default().show(ui, |_| {});
            crate::slab_stats::Probe::draw(ui, mpr);
        });
        output.textures_delta.clear();
        assert!(output.shapes.iter().any(|item| matches!(
            &item.shape, egui::Shape::Text(t) if t.galley.text().contains(marker)
        )));
    }
}

#[test]
fn n17i_three_modes_labels_measurements_return_and_scroll_step() {
    let ctx = egui::Context::default();
    let mut app = slab_app(&ctx, "kddv-test-n17i-modes", [7, 6, 9]);
    let ordinary_key = app.current_frame_key().expect("ordinary key");
    let ordinary_info = app.current_info_prefix().expect("ordinary info");
    let camera_before = app.camera();
    let window_before = app.current_window_values();
    let slice_before = app.mpr.as_ref().unwrap().view.point_patient();
    let cobb = Measurement::CobbAngle(
        CobbAngleMeasurement::from_points([1.0, 1.0], [3.0, 1.0], [1.0, 2.0], [3.0, 3.0]).unwrap(),
    );
    assert!(app.measurements.push(ordinary_key, cobb));
    let line = Measurement::Line(LineMeasurement {
        a: [1.0, 1.0],
        b: [3.0, 1.0],
    });
    assert!(app.measurements.push(ordinary_key, line));
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 2);

    let mut at = 10u64;
    // Average applies asynchronously; before publication the visible label
    // still describes the ordinary shown result.
    open_slab_mode(&mut app, &ctx, &mut at, egui::Key::Num2);
    assert!(app.mpr.as_ref().unwrap().slab_pending());
    assert_eq!(app.current_frame_key(), Some(ordinary_key));
    assert_eq!(app.current_info_prefix(), Some(ordinary_info.clone()));
    wait_for_slab(&mut app, &ctx);
    assert!(app
        .current_info_prefix()
        .as_deref()
        .is_some_and(|info| info.contains("Среднее · 10 мм")));
    let average_key = app.current_frame_key().expect("average key");
    assert!(average_key.is_slab());
    assert_eq!(app.camera(), camera_before);
    assert_eq!(app.current_window_values(), window_before);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), slice_before);
    assert_same_hu(app.current_image_ref().unwrap(), &expected_slab_image(&app));
    let average_hu = app.current_image_ref().unwrap().hu().to_vec();
    assert!(app.prepare_tool_overlay().fixed.is_empty());
    assert_eq!(app.measurements.get(ordinary_key), &[cobb, line]);

    // A new measurement is refused with an explicit explanation.
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d], ms(at), &ctx);
    at += 1;
    assert!(app.active_tool.is_none());
    assert!(app.mpr_notice.as_deref().is_some_and(|notice| notice
        .contains("Измерения недоступны")
        && notice.contains("среднее по лучу")));
    // MIP is another projection result and a new identity.
    open_slab_mode(&mut app, &ctx, &mut at, egui::Key::Num3);
    wait_for_slab(&mut app, &ctx);
    assert!(app
        .current_info_prefix()
        .as_deref()
        .is_some_and(|info| info.contains("MIP · 10 мм")));
    let mip_key = app.current_frame_key().expect("mip key");
    assert!(mip_key.is_slab());
    assert_ne!(mip_key, average_key);
    assert!(app.prepare_tool_overlay().fixed.is_empty());
    let mip_hu = app.current_image_ref().unwrap().hu().to_vec();
    assert_same_hu(app.current_image_ref().unwrap(), &expected_slab_image(&app));
    assert_ne!(mip_hu, average_hu);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), slice_before);
    assert_eq!(app.camera(), camera_before);

    // Quick preset step changes thickness during the pending stage and the
    // label changes only when the new result is actually shown.
    press_key(&mut app, &ctx, egui::Key::Period, at);
    at += 1;
    assert_eq!(
        SLAB_THICKNESS_PRESETS_MM,
        [3.0, 5.0, 10.0, 20.0, 30.0, 50.0, 100.0]
    );
    assert_eq!(app.mpr.as_ref().unwrap().view.slab_thickness_mm(), 20.0);
    wait_for_slab(&mut app, &ctx);
    assert!(app
        .current_info_prefix()
        .as_deref()
        .is_some_and(|info| info.contains("MIP · 20 мм")));
    assert_same_hu(app.current_image_ref().unwrap(), &expected_slab_image(&app));

    // N navigates measurements, not slab mode; Shift+R returns to the
    // ordinary slice and restores only its own stored measurement without
    // touching the camera/W/C/center.
    press_key(&mut app, &ctx, egui::Key::N, at);
    at += 1;
    assert_eq!(app.mpr.as_ref().unwrap().view.slab_mode(), MprSlabMode::Mip);
    press_shift_key(&mut app, &ctx, egui::Key::R, at);
    at += 1;
    app.ensure_mpr_textures(&ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.slab_mode(),
        MprSlabMode::Normal
    );
    assert_eq!(app.current_frame_key(), Some(ordinary_key));
    assert_eq!(app.current_info_prefix(), Some(ordinary_info));
    let restored = app.prepare_tool_overlay();
    assert_eq!(restored.fixed.len(), 2);
    assert!(restored.fixed.iter().any(|item| item.measurement == cobb));
    assert_eq!(app.measurements.get(ordinary_key), &[cobb, line]);
    assert_eq!(app.camera(), camera_before);
    assert_eq!(app.current_window_values(), window_before);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), slice_before);

    // F5 clears the MPR session as before.
    press_key(&mut app, &ctx, egui::Key::F5, at + 1);
    assert!(app.mpr.is_none());
}

#[test]
fn n17i_oblique_geometry_uses_new_normal_and_preserves_orientation() {
    let ctx = egui::Context::default();
    let mut app = slab_app(&ctx, "kddv-test-n17i-oblique", [7, 6, 9]);
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(1),
        &ctx,
    );
    app.process_early_input(
        &[release_key(egui::Key::L), release_key(egui::Key::R)],
        ms(2),
        &ctx,
    );
    app.process_early_input(&[press(egui::Key::Tab, Some(egui::Key::Tab))], ms(3), &ctx);
    app.flush_mpr_target();
    app.ensure_mpr_textures(&ctx);
    let view = app.mpr.as_ref().unwrap();
    assert!(view.view.is_oblique());
    assert_ne!(view.view.active_projection(), MprProjection::Sagittal);
    let point_before = view.view.point_patient();
    let camera_before = app.camera();
    let mut at = 10u64;
    open_slab_mode(&mut app, &ctx, &mut at, egui::Key::Num3);
    wait_for_slab(&mut app, &ctx);
    let mpr = app.mpr.as_ref().unwrap();
    assert!(mpr.view.is_oblique());
    assert_eq!(mpr.view.point_patient(), point_before);
    assert_eq!(app.camera(), camera_before);
    assert!(app
        .current_info_prefix()
        .as_deref()
        .is_some_and(|info| info.contains("MIP · 10 мм") && info.contains("косая")));
    assert_same_hu(app.current_image_ref().unwrap(), &expected_slab_image(&app));

    // Changing the active projection recalculates along the new plane normal.
    press_key(&mut app, &ctx, egui::Key::Tab, at);
    wait_for_slab(&mut app, &ctx);
    let mpr = app.mpr.as_ref().unwrap();
    assert_ne!(mpr.view.active_projection(), MprProjection::Coronal);
    assert_eq!(mpr.view.point_patient(), point_before);
    assert_eq!(
        mpr.shown_slab_spec().map(|spec| spec.projection),
        Some(SlabProjection::Mip)
    );
    assert!(app
        .current_info_prefix()
        .as_deref()
        .is_some_and(|info| info.contains("MIP · 10 мм") && info.contains("косая")));
    assert_same_hu(app.current_image_ref().unwrap(), &expected_slab_image(&app));
}

#[test]
fn n17i_thickness_scroll_reverse_and_late_response_keep_latest_result() {
    let ctx = egui::Context::default();
    let mut app = slab_app(&ctx, "kddv-test-n17i-late", [7, 6, 9]);
    let mut at = 10u64;

    // The first delayed request becomes stale; the newer MIP result wins.
    app.mpr.as_mut().unwrap().slab_delay_ms = 80;
    open_slab_mode(&mut app, &ctx, &mut at, egui::Key::Num2);
    app.mpr.as_mut().unwrap().slab_delay_ms = 0;
    open_slab_mode(&mut app, &ctx, &mut at, egui::Key::Num3);
    wait_for_slab(&mut app, &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().shown_slab_spec(),
        Some(SlabSpec {
            projection: SlabProjection::Mip,
            thickness_mm: 10.0,
        })
    );
    std::thread::sleep(Duration::from_millis(120));
    app.poll_mpr(&ctx, ms(500));
    app.ensure_mpr_textures(&ctx);
    assert_eq!(
        app.mpr
            .as_ref()
            .unwrap()
            .shown_slab_spec()
            .map(|spec| spec.projection),
        Some(SlabProjection::Mip)
    );

    // Thickness change while scrolling, then reverse before the result lands.
    app.mpr.as_mut().unwrap().slab_delay_ms = 40;
    press_key(&mut app, &ctx, egui::Key::Period, at);
    assert!(app.mpr_scroll(1, 1));
    app.flush_mpr_target();
    assert!(app.mpr_scroll(-1, 1));
    app.flush_mpr_target();
    let final_point = app.mpr.as_ref().unwrap().view.point_patient();
    wait_for_slab(&mut app, &ctx);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), final_point);
    assert!(app
        .current_info_prefix()
        .as_deref()
        .is_some_and(|info| info.contains("MIP · 20 мм")));
    assert_eq!(
        app.mpr.as_ref().unwrap().shown_slab_spec(),
        Some(SlabSpec {
            projection: SlabProjection::Mip,
            thickness_mm: 20.0,
        })
    );
    assert_same_hu(app.current_image_ref().unwrap(), &expected_slab_image(&app));
    assert!(app.mpr.as_ref().unwrap().slab_jobs_submitted >= 4);
}

#[test]
fn axial_mip_due_repeat_joins_deferred_target_before_poll() {
    let ctx = egui::Context::default();
    let mut app = slab_app(&ctx, "slab-repeat", [7, 6, 21]);
    let mut at = 10;
    open_slab_mode(&mut app, &ctx, &mut at, egui::Key::Num3);
    wait_for_slab(&mut app, &ctx);
    let ui = app.mpr.as_ref().unwrap();
    let start = ui.view.active_plane_index();
    let submitted = ui.slab_jobs_submitted;
    let cancelled = ui.slab_jobs_cancelled;
    press_key(&mut app, &ctx, egui::Key::K, 100);
    app.flush_mpr_target();
    // Do not collect the first result until two repeat deadlines have passed.
    let _ = app.auto_scroll_step(ms(115));
    app.flush_mpr_target();
    assert!(app.mpr.as_ref().unwrap().has_deferred_slab_step());
    assert!(app.poll_mpr_with_repeat(&ctx, ms(130)).is_some());
    app.flush_mpr_target();
    app.process_early_input(&[release_key(egui::Key::K)], ms(131), &ctx);
    wait_for_slab(&mut app, &ctx);
    let ui = app.mpr.as_ref().unwrap();
    assert_eq!(ui.view.active_plane_index(), start + 3);
    assert_eq!(ui.slab_jobs_submitted, submitted + 2);
    assert_eq!(ui.slab_jobs_cancelled, cancelled);
    assert_same_hu(app.current_image_ref().unwrap(), &expected_slab_image(&app));
}

#[test]
fn n17i_triptych_slab_scroll_publishes_intermediate_and_final_steps() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([7, 6, 9]);
    let mut app = mpr_app(&ctx, "kddv-test-n17i-triptych-scroll", &synthetic, 1, true);
    let mut at = 10u64;
    open_slab_mode(&mut app, &ctx, &mut at, egui::Key::Num3);
    wait_for_slab(&mut app, &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().shown_slab_spec(),
        Some(SlabSpec {
            projection: SlabProjection::Mip,
            thickness_mm: 10.0,
        })
    );
    let point_before = app.mpr.as_ref().unwrap().view.point_patient();
    let mut expected_builds = app.mpr.as_ref().unwrap().plane_builds;
    expected_builds[app.mpr.as_ref().unwrap().active_projection().index()] += 2;
    let submitted_before = app.mpr.as_ref().unwrap().slab_jobs_submitted;
    let cancelled_before = app.mpr.as_ref().unwrap().slab_jobs_cancelled;
    app.mpr.as_mut().unwrap().slab_delay_ms = 40;

    assert!(app.mpr_scroll(1, 1));
    app.flush_mpr_target();
    assert!(app.mpr.as_ref().unwrap().slab_pending());
    assert_eq!(
        app.mpr.as_ref().unwrap().slab_jobs_submitted,
        submitted_before + 1
    );
    assert!(app.mpr_scroll(1, 1));
    app.flush_mpr_target();
    // While the first result is in flight, the second step is folded into
    // the pending target instead of revoking it.
    assert_eq!(
        app.mpr.as_ref().unwrap().slab_jobs_submitted,
        submitted_before + 1
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().slab_jobs_cancelled,
        cancelled_before
    );
    let expected_point = app.mpr.as_ref().unwrap().view.point_patient();
    assert_ne!(expected_point, point_before);

    wait_for_slab(&mut app, &ctx);
    let mpr = app.mpr.as_ref().unwrap();
    assert_eq!(mpr.view.point_patient(), expected_point);
    assert_eq!(mpr.slab_jobs_cancelled, cancelled_before);
    assert_eq!(mpr.slab_jobs_submitted, submitted_before + 2);
    assert_eq!(mpr.plane_builds, expected_builds);
    assert_eq!(
        mpr.shown_slab_spec(),
        Some(SlabSpec {
            projection: SlabProjection::Mip,
            thickness_mm: 10.0,
        })
    );
    assert_same_hu(app.current_image_ref().unwrap(), &expected_slab_image(&app));
}

#[test]
fn n17i_triptych_scroll_before_first_slab_publish_coalesces() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([7, 6, 9]);
    let mut app = mpr_app(&ctx, "kddv-test-n17i-triptych-pending", &synthetic, 1, true);
    app.mpr.as_mut().unwrap().slab_delay_ms = 40;
    let mut at = 10u64;
    open_slab_mode(&mut app, &ctx, &mut at, egui::Key::Num3);
    assert!(app.mpr.as_ref().unwrap().slab_pending());
    let submitted = app.mpr.as_ref().unwrap().slab_jobs_submitted;
    let cancelled = app.mpr.as_ref().unwrap().slab_jobs_cancelled;

    assert!(app.mpr_scroll(1, 1));
    app.flush_mpr_target();
    let submitted_after_first = app.mpr.as_ref().unwrap().slab_jobs_submitted;
    assert_eq!(submitted_after_first, submitted + 1);
    let cancelled_after_first = app.mpr.as_ref().unwrap().slab_jobs_cancelled;
    assert_eq!(cancelled_after_first, cancelled + 1);

    assert!(app.mpr_scroll(1, 1));
    app.flush_mpr_target();
    assert_eq!(
        app.mpr.as_ref().unwrap().slab_jobs_submitted,
        submitted_after_first
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().slab_jobs_cancelled,
        cancelled_after_first
    );
    wait_for_slab(&mut app, &ctx);
    assert!(app
        .current_info_prefix()
        .as_deref()
        .is_some_and(|info| info.contains("MIP · 10 мм")));
    assert_same_hu(app.current_image_ref().unwrap(), &expected_slab_image(&app));
}

#[test]
fn n17i_refusal_keeps_last_accepted_view_and_recovers() {
    let ctx = egui::Context::default();
    let mut app = slab_app(&ctx, "kddv-test-n17i-refusal", [7, 6, 9]);
    let ordinary_key = app.current_frame_key().expect("ordinary key");
    let ordinary_info = app.current_info_prefix().expect("ordinary info");
    let ordinary_hu = app.current_image_ref().unwrap().hu().to_vec();
    let camera = app.camera();
    let budget = app.mpr.as_ref().unwrap().budget_bytes;
    let mut at = 10u64;

    app.mpr.as_mut().unwrap().budget_bytes = 1;
    open_slab_mode(&mut app, &ctx, &mut at, egui::Key::Num2);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.slab_mode(),
        MprSlabMode::Normal
    );
    assert_eq!(app.current_frame_key(), Some(ordinary_key));
    assert_eq!(app.current_info_prefix(), Some(ordinary_info.clone()));
    assert_eq!(
        app.current_image_ref().unwrap().hu(),
        ordinary_hu.as_slice()
    );
    assert_eq!(app.camera(), camera);
    assert!(app
        .mpr_notice
        .as_deref()
        .is_some_and(|notice| notice.contains("Бюджет MPR")));
    app.mpr.as_mut().unwrap().budget_bytes = budget;

    app.mpr.as_mut().unwrap().slab_fail_next = true;
    open_slab_mode(&mut app, &ctx, &mut at, egui::Key::Num2);
    wait_for_slab(&mut app, &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.slab_mode(),
        MprSlabMode::Normal
    );
    assert_eq!(app.current_frame_key(), Some(ordinary_key));
    assert_eq!(app.current_info_prefix(), Some(ordinary_info));
    assert_eq!(
        app.current_image_ref().unwrap().hu(),
        ordinary_hu.as_slice()
    );
    assert!(app
        .mpr_notice
        .as_deref()
        .is_some_and(|notice| notice.contains("Толстый слой")));

    open_slab_mode(&mut app, &ctx, &mut at, egui::Key::Num2);
    wait_for_slab(&mut app, &ctx);
    assert!(app
        .current_info_prefix()
        .as_deref()
        .is_some_and(|info| info.contains("Среднее · 10 мм")));
    assert_same_hu(app.current_image_ref().unwrap(), &expected_slab_image(&app));
}

#[test]
fn n17i_keyboard_mouse_dialog_and_esc_cancel() {
    let ctx = egui::Context::default();
    let mut app = slab_app(&ctx, "kddv-test-n17i-input", [7, 6, 9]);
    let mut at = 10u64;

    press_key(&mut app, &ctx, egui::Key::X, at);
    assert!(app.mpr.as_ref().unwrap().slab_dialog.is_none());
    assert!(app.open_layer_menu(ms(at)));
    at += 1;
    assert!(app.mpr.as_ref().unwrap().slab_dialog.is_some());
    press_key(&mut app, &ctx, egui::Key::Num3, at);
    at += 1;
    assert_eq!(
        app.mpr.as_ref().unwrap().slab_dialog.as_ref().unwrap().mode,
        MprSlabMode::Mip
    );
    press_key(&mut app, &ctx, egui::Key::Escape, at);
    at += 1;
    assert!(app.mpr.as_ref().unwrap().slab_dialog.is_none());
    assert_eq!(
        app.mpr.as_ref().unwrap().view.slab_mode(),
        MprSlabMode::Normal
    );

    // The published header opens the selector even in a narrow window.
    open_slab_mode(&mut app, &ctx, &mut at, egui::Key::Num3);
    wait_for_slab(&mut app, &ctx);
    let shown = app.mpr.as_ref().unwrap().shown_slab_spec().unwrap();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(180.0, 720.0),
        )),
        ..Default::default()
    };
    let mut map = PointerMap::default();
    let mut output = ctx.run_ui(input, |ui| {
        draw_slab_header(ui, shown, &mut map);
    });
    output.textures_delta.clear();
    let action_pos = |map: &PointerMap, wanted: PointerAction| -> egui::Pos2 {
        let region = map
            .regions()
            .iter()
            .find(|region| matches!(region.kind, PointerRegionKind::Action(kind) if kind == wanted))
            .expect("toolbar action");
        egui::pos2(
            ((region.rect.min_x + region.rect.max_x) * 0.5) as f32,
            ((region.rect.min_y + region.rect.max_y) * 0.5) as f32,
        )
    };
    let open = action_pos(&map, PointerAction::OpenMprSlabMenu);
    assert_eq!(map.regions().len(), 1);
    app.pointer_map = map;
    app.view_geometry_layout = Some(Layout::Single);
    app.view_geometry_expanded = false;
    app.process_early_input(
        &[
            pointer_moved(open),
            pointer_button(open, egui::PointerButton::Primary, true),
        ],
        ms(at),
        &ctx,
    );
    at += 1;
    assert!(app.mpr.as_ref().unwrap().slab_dialog.is_some());
    press_key(&mut app, &ctx, egui::Key::Escape, at);
    at += 1;

    // Exact text entry in the same menu accepts fractional millimetres.
    assert!(app.open_layer_menu(ms(at + 1)));
    app.mpr
        .as_mut()
        .unwrap()
        .slab_dialog
        .as_mut()
        .unwrap()
        .thickness_text = "7.25".to_string();
    press_key(&mut app, &ctx, egui::Key::Enter, at + 2);
    assert_eq!(app.mpr.as_ref().unwrap().view.slab_thickness_mm(), 7.25);
    assert!(app.mpr.as_ref().unwrap().slab_dialog.is_none());
}
