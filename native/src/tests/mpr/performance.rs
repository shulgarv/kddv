use super::*;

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
            y += 4.0 * direction;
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
