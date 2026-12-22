//! Paced navigation from a 2D source. Never wait for each individual slice.
use super::*;
use kddv_native::mpr_view::MprSlabMode;
use std::time::Instant;

#[test]
#[ignore = "release N17k1 source slab scroll with reversal"]
fn n17k1_large_source_slab_scroll() {
    for mode in [MprSlabMode::Average, MprSlabMode::Mip] {
        for thickness in [10, 100] {
            scroll_route(mode, thickness, false);
            if mode == MprSlabMode::Mip {
                scroll_route(mode, thickness, true);
            }
        }
    }
}

fn pump(app: &mut KddvApp, ctx: &egui::Context, clock: Instant) {
    app.poll_mpr(ctx, clock.elapsed());
    if app.mpr.is_some() {
        app.flush_mpr_target();
        app.ensure_mpr_textures(ctx);
    }
}

fn settle(app: &mut KddvApp, ctx: &egui::Context, clock: Instant) {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        pump(app, ctx, clock);
        if app.mpr_pending.is_none() {
            let ui = app.mpr.as_ref().expect("slab entry failed");
            if !ui.slab_pending() && ui.active_pane().is_some() {
                return;
            }
        }
        assert!(Instant::now() < deadline, "slab did not settle");
        std::thread::sleep(ms(2));
    }
}

// Same targets and cadence as K/J, with eight pointer updates per frame.
// Build the input outside the timed section.
fn drag_packets(area: egui::Rect, count: usize) -> Vec<Vec<egui::Event>> {
    let threshold = slice_drag_threshold(f64::from(area.height()), count);
    let pos = |n: i32| area.center() - egui::vec2(0.0, (f64::from(n) * threshold / 8.0) as f32);
    let button = |n, down| pointer_button(pos(n), egui::PointerButton::Primary, down);
    let mut eighths = 0;
    let mut packets = Vec::new();
    for step in 0..18 {
        let mut events = Vec::new();
        if step == 0 {
            events.push(button(0, true));
        }
        for _ in 0..8 {
            eighths += if step < 12 { 1 } else { -1 };
            events.push(pointer_moved(pos(eighths)));
        }
        if step == 17 {
            events.push(button(eighths, false));
        }
        packets.push(events);
    }
    packets
}

fn scroll_route(mode: MprSlabMode, thickness: usize, drag: bool) {
    let ctx = egui::Context::default();
    let phantom = Synthetic::large_with_slices(128);
    let loader = MprLoader::spawn_with_reader("n17k1", || {}, phantom.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &phantom, false, 64, loader);
    let clock = Instant::now();
    assert!(app.open_slab_entry_dialog(clock.elapsed()));
    let dialog = app.slab_entry_dialog.as_mut().unwrap();
    dialog.mode = mode;
    dialog.set_thickness(thickness as f64);
    assert!(app.commit_slab_entry_dialog());
    settle(&mut app, &ctx, clock);

    let builds = |app: &KddvApp| app.mpr.as_ref().unwrap().plane_builds.iter().sum::<u64>();
    for axis in MprProjection::ALL {
        if axis != MprProjection::Axial {
            app.handle_mpr_tab();
            settle(&mut app, &ctx, clock);
        }
        let view = &app.mpr.as_ref().unwrap().view;
        assert_eq!(view.active_projection(), axis);
        let start_index = view.active_plane_index();
        let initial = builds(&app);
        let ui = app.mpr.as_ref().unwrap();
        let submitted = ui.slab_jobs_submitted;
        let cancelled = ui.slab_jobs_cancelled;
        let packets = drag.then(|| {
            let area = app.view_geometry.expect("drag viewport").area;
            drag_packets(area, view.plane_dimension(axis))
        });
        let mut work = Duration::ZERO;
        let start = Instant::now();
        let mut last = start;
        let mut during = 0;
        for step in 0..18 {
            if step != 0 {
                while last.elapsed() < ms(25) {
                    std::thread::sleep(ms(2));
                    pump(&mut app, &ctx, clock);
                }
            }
            during = builds(&app) - initial;
            last = Instant::now();
            if let Some(packets) = &packets {
                app.process_early_input(&packets[step], clock.elapsed(), &ctx);
            } else {
                let key = if step < 12 {
                    egui::Key::K
                } else {
                    egui::Key::J
                };
                app.process_early_input(&[press(key, Some(key))], clock.elapsed(), &ctx);
                app.process_early_input(&[release_key(key)], clock.elapsed(), &ctx);
            }
            work += last.elapsed();
            pump(&mut app, &ctx, clock);
        }
        settle(&mut app, &ctx, clock);
        let tail_us = last.elapsed().as_micros();
        let input_us = last.duration_since(start).as_micros();
        let ui = app.mpr.as_ref().unwrap();
        let submitted = ui.slab_jobs_submitted - submitted;
        let cancelled = ui.slab_jobs_cancelled - cancelled;
        let published = builds(&app) - initial;
        assert_eq!(ui.view.slab_mode(), mode);
        assert_eq!(ui.view.slab_thickness_mm(), thickness as f64);
        assert_eq!(ui.shown_slab_spec(), ui.view.slab_spec());
        assert!(published > 0);
        assert_eq!(ui.view.active_plane_index(), start_index + 6);
        if axis == MprProjection::Axial {
            let ViewState::Directory(directory) = &app.state else {
                panic!("lost source session");
            };
            assert_eq!(directory.session().shown().unwrap().position.slice, 70);
            // Linear phantom, fully covered interval: mean at centre, max at upper end.
            let z = if mode == MprSlabMode::Mip {
                70 + thickness * 2 / 5
            } else {
                70
            };
            let image = app.current_image_ref().unwrap();
            assert_eq!((image.columns(), image.rows()), (512, 512));
            for (i, &hu) in image.hu().iter().enumerate() {
                assert!((hu - phantom.hu([i % 512, i / 512, z])).abs() < 1e-5);
            }
        } else {
            let image = app.current_image_ref().unwrap();
            assert_eq!((image.columns(), image.rows()), (512, 128));
            let sagittal = axis == MprProjection::Sagittal;
            let slope = if sagittal { 1.0 / 0.6 } else { 10.0 / 0.8 };
            let gain = if mode == MprSlabMode::Mip {
                slope * thickness as f64 * 0.5
            } else {
                0.0
            };
            for (i, &hu) in image.hu().iter().enumerate() {
                let (mut x, mut y) = (i % 512, start_index + 6);
                if sagittal {
                    std::mem::swap(&mut x, &mut y);
                }
                let expected = phantom.hu([x, y, 127 - i / 512]) + gain;
                assert!((hu - expected).abs() < 1e-5);
            }
        }
        let input = if drag {
            "drag=18 events=146"
        } else {
            "keys=18 events=36"
        };
        let work_us = work.as_micros();
        println!(
        "N17K1_SCROLL dims=512x512x128 spacing=0.6/0.8/1.25 axis={axis:?} mode={mode:?} mm={thickness} \
         {input} interval_ms=25 poll_ms=2 input_us={input_us} work_us={work_us} submitted={submitted} \
         cancelled={cancelled} during={during} published={published} tail_us={tail_us} gpu=no"
    );
    }
}
