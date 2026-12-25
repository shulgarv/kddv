//! N17l: keep the actual picker, decoder and linked session across both MPR modes.
use super::*;
use crate::tests::grid_acceptance::wait_for_mpr;
use crate::tests::sync_controls::{render_pair, wait_for_pair};
use kddv_native::mpr_view::MprSlabMode;
use std::time::{Duration, Instant};

#[test]
#[ignore = "requires generated sync-two-dates folder and ZIP"]
fn n17l_workspace() {
    for (name, kind) in [
        ("sync-two-dates", EntryKind::Directory),
        ("sync-two-dates.zip", EntryKind::File),
    ] {
        let profile = TestDir::new("workspace");
        let settings = profile.path().join("scroll.conf");
        save_scroll_only(&settings);
        let initial = std::fs::read(&settings).unwrap();
        let mut run = Run {
            app: directory_app(1),
            ctx: egui::Context::default(),
            now: 1,
            mouse: false,
        };
        run.app.settings_path = Some(settings.clone());
        run.open(name, kind);
        run.key(Key::Tab);
        assert!(wait_for_mpr(&mut run.app, &run.ctx, &mut run.now));
        run.app.ensure_mpr_textures(&run.ctx);
        run.key(Key::V);
        run.key(Key::Escape);
        assert!(run.app.mpr.is_some() && !run.app.view_route.chooser_open());
        run.compare(Layout::Pair);
        assert!(run.app.mpr.is_none());
        if workspace_of(&run.app).active() != PlaceId::ONE {
            run.key(Key::H);
        }
        run.key(Key::Tab);
        assert!(wait_for_pair(&mut run.app, &run.ctx));
        run.key(Key::F1);
        assert!(run.app.help_modal.is_some());
        run.key(Key::Escape);
        assert!(run.app.help_modal.is_none());
        run.key(Key::Tab);
        assert_eq!(
            run.app.pair.as_ref().unwrap().projection(),
            MprProjection::Axial
        );
        run.app.ensure_pair_textures(&run.ctx);
        render_pair(&run.ctx, &mut run.app, screen_vec());
        let key = run.app.current_frame_key().unwrap();
        for k in [Key::B, Key::H, Key::Space, Key::J, Key::Enter] {
            run.key(k);
        }
        let angle = run.app.measurements.get(key)[0];
        assert!(matches!(angle, Measurement::CobbAngle(_)));
        if name == "sync-two-dates" {
            for (mode, choice) in [
                (MprSlabMode::Normal, None),
                (MprSlabMode::Average, Some(Key::Num2)),
                (MprSlabMode::Mip, Some(Key::Num3)),
            ] {
                if let Some(choice) = choice {
                    assert!(run.app.open_layer_menu(ms(run.now)));
                    for k in [choice, Key::Enter] {
                        run.key(k);
                    }
                    run.ready_pair();
                    assert!(run
                        .app
                        .prepare_pair_pane_overlays()
                        .iter()
                        .all(|p| p.fixed.is_empty()));
                }
                for input in ["keys", "wheel", "drag"] {
                    run.scroll_pair(mode, input);
                }
            }
            run.send(&[
                key_event(Key::R, Some(Key::R), true, egui::Modifiers::SHIFT),
                release_key(Key::R),
            ]);
            run.ready_pair();
            assert_eq!(run.app.current_frame_key(), Some(key));
            assert_eq!(
                run.app.prepare_pair_pane_overlays()[0].fixed[0].measurement,
                angle
            );
        }
        run.key(Key::V);
        run.settle();
        assert!(run.app.pair.is_none() && workspace_of(&run.app).has_sync());
        assert!(run
            .app
            .measurements
            .get(run.app.current_frame_key().unwrap())
            .is_empty());
        run.key(Key::F5);
        assert!(matches!(run.app.state, ViewState::Picker));
        assert!(run.app.measurements.is_empty());
        assert_eq!(std::fs::read_dir(profile.path()).unwrap().count(), 1);
        assert!(std::fs::read(settings).unwrap() == initial);
        println!("N17L_ROUTE source={name} profile=unchanged");
    }
}

impl Run {
    fn ready_pair(&mut self) {
        self.app.flush_pair_target();
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.app.pair.as_ref().unwrap().slab_pending() {
            assert!(Instant::now() < deadline);
            self.app.poll_pair_slab();
            std::thread::yield_now();
        }
        self.app.ensure_pair_textures(&self.ctx);
    }

    fn scroll_pair(&mut self, mode: MprSlabMode, input: &str) {
        let pair = self.app.pair.as_ref().unwrap();
        assert_eq!(pair.active_place(), PlaceId::ONE);
        let view = &pair.ui.view;
        let mm = if mode == MprSlabMode::Normal {
            0.0
        } else {
            10.0
        };
        let mut prep_samples = Vec::new();
        let mut tails = Vec::new();
        let mut peak = view.current_peak_bytes().unwrap();
        for sample in 0..105 {
            let view = &self.app.pair.as_ref().unwrap().ui.view;
            let jobs = view.slab_jobs_submitted;
            let before = if mm == 0.0 {
                view.sample_builds
            } else {
                view.slab_builds
            };
            let mut prep = Duration::ZERO;
            let mut tail = Duration::ZERO;
            let mut events = 0;
            for (i, level) in [1, 2, 3, 4, 5, 4, 3, 2, 1, 0].into_iter().enumerate() {
                let forward = i < 5;
                let area = render_pair(&self.ctx, &mut self.app, screen_vec()).0[0]
                    .unwrap()
                    .area;
                let delta = if forward { 1.0 } else { -1.0 };
                let key = if forward { Key::K } else { Key::J };
                let start = area.center();
                let end = start - egui::vec2(0.0, delta * 1.25 * area.height() / 11.0);
                let batch = match input {
                    "keys" => vec![press(key, Some(key)), release_key(key)],
                    "wheel" => vec![wheel(delta, egui::Modifiers::NONE)],
                    _ => vec![
                        pointer_moved(start),
                        pointer_button(start, PointerButton::Primary, true),
                        pointer_moved(end),
                        pointer_button(end, PointerButton::Primary, false),
                    ],
                };
                events += batch.len();
                let at = Instant::now();
                self.send(&batch);
                self.ready_pair();
                tail = at.elapsed();
                prep += tail;
                let pair = self.app.pair.as_ref().unwrap();
                assert_eq!(pair.slab_mode(), mode);
                if mm > 0.0 {
                    assert_eq!(pair.shown_slab_spec().unwrap().thickness_mm, mm);
                }
                let view = &pair.ui.view;
                peak = peak.max(view.transition_peak_bytes);
                for place in [PlaceId::ONE, PlaceId::TWO] {
                    let z = pair.committed_model().point_local(place).unwrap()[2];
                    let base = if place == PlaceId::ONE { 7.5 } else { 5.0 };
                    assert!(((z - base).abs() - 1.5 * f64::from(level)).abs() < 1e-6);
                    assert_eq!(
                        view.shown_plane_key(place).is_some(),
                        place == PlaceId::ONE || level <= 3
                    );
                }
            }
            let view = &self.app.pair.as_ref().unwrap().ui.view;
            let after = if mm == 0.0 {
                view.sample_builds
            } else {
                view.slab_builds
            };
            let builds = [after[0] - before[0], after[1] - before[1]];
            assert_eq!(builds, [10, 7]);
            let jobs = view.slab_jobs_submitted - jobs;
            assert_eq!(jobs, if mm == 0.0 { 0 } else { 10 });
            if sample >= 5 {
                prep_samples.push(prep.as_secs_f64() * 1e6);
                tails.push(tail.as_secs_f64() * 1e6);
            }
            if sample == 104 {
                prep_samples.sort_by(f64::total_cmp);
                tails.sort_by(f64::total_cmp);
                println!("N17L_PAIR dims=20x20x11+16x16x9 axis=Axial mode={mode:?} mm={mm} input={input} warmup=5 samples=100 events={events} steps=10 jobs={jobs} builds={builds:?} prep_us={:.1} prep_p95_us={:.1} tail_us={:.1} tail_p95_us={:.1} peak_bytes={peak} gpu=no",(prep_samples[49]+prep_samples[50])/2.0,prep_samples[94],(tails[49]+tails[50])/2.0,tails[94]);
            }
        }
    }
}
