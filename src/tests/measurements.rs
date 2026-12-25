//! Measurements-related binary tests.

use super::common::*;
use crate::*;

#[test]
fn n09a_ruler_keyboard_moves_switches_and_commits_on_shown_frame() {
    let ctx = egui::Context::default();
    let mut app = measurement_app(64, 64, [1.0, 1.0]);
    let key = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    assert_eq!(app.current_frame_key(), Some(key));
    let slice_before = requested_position(&app).slice;

    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d.clone()], ms(0), &ctx);
    let tool = app.active_tool.expect("ruler armed");
    assert_eq!(tool.kind, ToolKind::Ruler);
    assert_eq!(tool.key, key);
    assert!(matches!(tool.draft, ToolDraft::RulerPending));
    let geometry = app.view_geometry.unwrap();
    let center = app
        .visible_image_center_pixel([1.0, 1.0], geometry)
        .expect("visible centre");
    let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
    app.process_early_input(&enter, ms(1), &ctx);
    assert!(matches!(
        app.active_tool.expect("still armed").draft,
        ToolDraft::RulerPending
    ));
    assert!(app.measurements.get(key).is_empty());

    let h = [press(egui::Key::H, Some(egui::Key::H))];
    app.process_early_input(&h, ms(2), &ctx);
    let draft = active_ruler(&app);
    assert_eq!(draft.active_end, 1);
    assert_eq!(draft.line.a, center);
    assert_eq!(draft.line.b, [center[0] - 1.0, center[1]]);
    assert!(draft.line.is_non_degenerate());
    let before = draft.line;
    app.process_early_input(&[release_key(egui::Key::H)], ms(3), &ctx);

    let space = [press(egui::Key::Space, Some(egui::Key::Space))];
    app.process_early_input(&space, ms(3), &ctx);
    assert_eq!(active_ruler(&app).active_end, 0);
    let j = [press(egui::Key::J, Some(egui::Key::J))];
    app.process_early_input(&j, ms(4), &ctx);
    assert_eq!(active_ruler(&app).line.a, [before.a[0], before.a[1] + 1.0]);
    app.process_early_input(&[release_key(egui::Key::J)], ms(5), &ctx);
    assert_eq!(requested_position(&app).slice, slice_before);

    let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
    app.process_early_input(&enter, ms(6), &ctx);
    assert!(app.active_tool.is_none());
    assert!(!app.gestures.tool_mode());
    let fixed = app.measurements.get(key);
    assert_eq!(fixed.len(), 1);
    assert_eq!(
        fixed[0],
        Measurement::Line(LineMeasurement {
            a: [before.a[0], before.a[1] + 1.0],
            b: before.b,
        })
    );
    assert_eq!(requested_position(&app).slice, slice_before);
}

#[test]
fn n09a_repeat_and_esc_cancel_without_closing_or_double_action() {
    let ctx = egui::Context::default();
    let mut app = measurement_app(32, 32, [1.0, 1.0]);
    let key = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d.clone()], ms(0), &ctx);
    assert!(app.active_tool.is_some());
    app.process_early_input(&[shift_d], ms(1), &ctx);
    assert!(app.active_tool.is_none());
    assert!(app.measurements.get(key).is_empty());
    assert!(matches!(app.state, ViewState::Directory(_)));

    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d], ms(2), &ctx);
    assert!(app.active_tool.is_some());
    let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];
    let early = app.process_early_input(&esc, ms(3), &ctx);
    assert!(early.blocking);
    assert!(!early.close_window);
    assert!(app.active_tool.is_none());
    assert!(app.measurements.get(key).is_empty());
    assert!(matches!(app.state, ViewState::Directory(_)));
    assert!(!app.gestures.tool_mode());
}

#[test]
fn n09a_two_commits_and_delete_clears_all_without_confirmation() {
    let ctx = egui::Context::default();
    let mut app = measurement_app(64, 64, [0.8, 0.6]);
    let key = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    let shift_d = || {
        key_event(
            egui::Key::D,
            Some(egui::Key::D),
            true,
            egui::Modifiers::SHIFT,
        )
    };
    let enter = || press(egui::Key::Enter, Some(egui::Key::Enter));
    app.process_early_input(&[shift_d()], ms(0), &ctx);
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(2), &ctx);
    app.process_early_input(&[enter()], ms(3), &ctx);
    app.process_early_input(&[shift_d()], ms(4), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(5), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(6), &ctx);
    app.process_early_input(&[enter()], ms(7), &ctx);
    assert_eq!(app.measurements.get(key).len(), 2);
    assert!(app.active_tool.is_none());

    let delete = [press(egui::Key::Delete, Some(egui::Key::Delete))];
    app.process_early_input(&delete, ms(8), &ctx);
    assert!(app.measurements.is_empty());
    app.process_early_input(&delete, ms(9), &ctx);
    assert!(app.measurements.is_empty());
}

#[test]
fn measurement_navigation_steps_across_frames_and_wraps() {
    let ctx = egui::Context::default();
    let mut app = measurement_app_series(&[3, 3], 64, 64, [1.0, 1.0]);
    let key0_0 = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    let key0_1 = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 1,
    };
    let key1_2 = FrameKey::Series {
        generation: 0,
        series: 1,
        slice: 2,
    };
    let line = Measurement::Line(LineMeasurement {
        a: [1.0, 1.0],
        b: [4.0, 1.0],
    });
    assert!(app.measurements.push(key0_0, line));
    assert!(app.measurements.push(key0_1, line));
    assert!(app.measurements.push(key0_1, line));
    assert!(app.measurements.push(key1_2, line));

    let next = [press(egui::Key::N, Some(egui::Key::N))];
    let previous = [press(egui::Key::P, Some(egui::Key::P))];
    app.process_early_input(&next, ms(0), &ctx);
    assert_eq!(requested_position(&app).series, 0);
    assert_eq!(requested_position(&app).slice, 1);
    assert_eq!(
        app.measurement_nav,
        Some(MeasurementNav {
            key: key0_1,
            index: 0,
        })
    );
    app.process_early_input(&next, ms(1), &ctx);
    assert_eq!(
        app.measurement_nav,
        Some(MeasurementNav {
            key: key0_1,
            index: 1,
        })
    );
    assert_eq!(requested_position(&app).slice, 1);
    app.process_early_input(&next, ms(2), &ctx);
    assert_eq!(requested_position(&app).series, 1);
    assert_eq!(requested_position(&app).slice, 2);
    assert_eq!(
        app.measurement_nav,
        Some(MeasurementNav {
            key: key1_2,
            index: 0,
        })
    );
    app.process_early_input(&next, ms(3), &ctx);
    assert_eq!(
        app.measurement_nav,
        Some(MeasurementNav {
            key: key0_0,
            index: 0,
        })
    );
    assert_eq!(requested_position(&app).series, 0);
    assert_eq!(requested_position(&app).slice, 0);
    app.process_early_input(&previous, ms(4), &ctx);
    assert_eq!(
        app.measurement_nav,
        Some(MeasurementNav {
            key: key1_2,
            index: 0,
        })
    );
    assert_eq!(requested_position(&app).series, 1);
    assert_eq!(requested_position(&app).slice, 2);
}

#[test]
fn measurement_panel_lists_series_and_im_and_delete_clears_all() {
    let ctx = egui::Context::default();
    let mut app = measurement_app_series(&[2, 2], 64, 64, [0.8, 0.6]);
    let key0 = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    let key1 = FrameKey::Series {
        generation: 0,
        series: 1,
        slice: 1,
    };
    assert!(app.measurements.push(
        key0,
        Measurement::Line(LineMeasurement {
            a: [0.0, 0.0],
            b: [10.0, 0.0],
        })
    ));
    assert!(app.measurements.push(
        key1,
        Measurement::Ellipse(EllipseMeasurement::new([10.0, 10.0], [2.0, 3.0]).unwrap())
    ));
    let rows = app.measurement_panel_rows();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].current_frame);
    assert!(!rows[0].selected);
    assert_eq!(rows[0].location, "Серия 1 · Im —");
    assert!(rows[0].title.starts_with("Отрезок"));
    assert!(rows[0].title.ends_with("мм"));
    assert_eq!(rows[1].location, "Серия 2 · Im —");
    assert!(rows[1].title.starts_with("Эллипс"));
    assert!(rows[1].title.ends_with("мм²"));

    assert!(!app.measurements_panel);
    let f3 = [press(egui::Key::F3, Some(egui::Key::F3))];
    app.process_early_input(&f3, ms(0), &ctx);
    assert!(app.measurements_panel);
    assert_eq!(
        app.measurement_nav,
        Some(MeasurementNav {
            key: key0,
            index: 0,
        })
    );
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(1),
        &ctx,
    );
    assert!(!app.measurements_panel);
    assert!(app.measurement_nav.is_none());
    app.process_early_input(&f3, ms(2), &ctx);
    assert!(app.measurements_panel);
    app.process_early_input(&f3, ms(3), &ctx);
    assert!(!app.measurements_panel);
    assert!(app.measurement_nav.is_none());

    app.process_early_input(&[press(egui::Key::N, Some(egui::Key::N))], ms(4), &ctx);
    let rows = app.measurement_panel_rows();
    assert!(rows[1].selected);
    assert_eq!(requested_position(&app).series, 1);
    assert_eq!(requested_position(&app).slice, 1);

    app.process_early_input(
        &[press(egui::Key::Delete, Some(egui::Key::Delete))],
        ms(5),
        &ctx,
    );
    assert!(app.measurements.is_empty());
    assert!(app.measurement_nav.is_none());
    assert!(app.measurement_panel_rows().is_empty());
}

#[test]
fn measurement_panel_jk_selects_and_enter_opens_measurement_slice() {
    let ctx = egui::Context::default();
    let mut app = measurement_app_series(&[3, 3], 64, 64, [1.0, 1.0]);
    let key0_0 = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    let key0_1 = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 1,
    };
    let key1_2 = FrameKey::Series {
        generation: 0,
        series: 1,
        slice: 2,
    };
    let line = Measurement::Line(LineMeasurement {
        a: [1.0, 1.0],
        b: [4.0, 1.0],
    });
    assert!(app.measurements.push(key0_0, line));
    assert!(app.measurements.push(key0_1, line));
    assert!(app.measurements.push(key1_2, line));

    app.process_early_input(&[press(egui::Key::F3, Some(egui::Key::F3))], ms(0), &ctx);
    assert!(app.measurements_panel);
    assert_eq!(
        app.measurement_nav,
        Some(MeasurementNav {
            key: key0_0,
            index: 0,
        })
    );
    let requested_before = requested_position(&app);
    app.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(1), &ctx);
    assert_eq!(
        app.measurement_nav,
        Some(MeasurementNav {
            key: key0_1,
            index: 0,
        })
    );
    assert_eq!(requested_position(&app).series, requested_before.series);
    assert_eq!(requested_position(&app).slice, requested_before.slice);
    app.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(2), &ctx);
    assert_eq!(
        app.measurement_nav,
        Some(MeasurementNav {
            key: key1_2,
            index: 0,
        })
    );
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(3), &ctx);
    assert_eq!(
        app.measurement_nav,
        Some(MeasurementNav {
            key: key0_1,
            index: 0,
        })
    );
    assert_eq!(requested_position(&app).slice, requested_before.slice);

    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(4),
        &ctx,
    );
    assert!(app.measurements_panel);
    assert_eq!(requested_position(&app).series, 0);
    assert_eq!(requested_position(&app).slice, 1);
    assert_eq!(
        app.measurement_nav,
        Some(MeasurementNav {
            key: key0_1,
            index: 0,
        })
    );
}

#[test]
fn measurement_panel_overlays_without_shifting_and_double_click_opens_row() {
    let ctx = egui::Context::default();
    let mut app = measurement_app_series(&[3, 3], 64, 64, [1.0, 1.0]);
    let key0 = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    let key1 = FrameKey::Series {
        generation: 0,
        series: 1,
        slice: 2,
    };
    let line = Measurement::Line(LineMeasurement {
        a: [1.0, 1.0],
        b: [4.0, 1.0],
    });
    assert!(app.measurements.push(key0, line));
    assert!(app.measurements.push(key1, line));
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 700.0));
    let central_size = |ctx: &egui::Context, rows: &[MeasurementPanelRow], draw_panel: bool| {
        let mut size = None;
        let mut panel_output = None;
        let mut frame = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                if draw_panel {
                    panel_output = Some(draw_measurement_panel(ui.ctx(), rows, false));
                }
                egui::CentralPanel::default().show(ui, |ui| {
                    size = Some(ui.available_size());
                });
            },
        );
        frame.textures_delta.clear();
        (size.expect("central size"), panel_output)
    };
    let rows = app.measurement_panel_rows();
    let (closed_size, _) = central_size(&ctx, &rows, false);
    let (open_size, panel_output) = central_size(&ctx, &rows, true);
    assert_eq!(open_size, closed_size);
    let panel_output = panel_output.expect("panel output");
    let panel = panel_output.rect.expect("panel rect");
    let content = ctx.content_rect();
    assert!(
        panel.right() <= content.right(),
        "panel={panel:?} content={content:?}"
    );
    assert!(
        panel.right() > content.right() - 30.0,
        "panel={panel:?} content={content:?}"
    );
    assert!(panel.bottom() <= content.bottom(), "{panel:?}");
    assert!(panel.height() >= content.height() - 22.0, "{panel:?}");

    let click_nav = MeasurementNav {
        key: key1,
        index: 0,
    };
    let click_pos = panel_output
        .row_rects
        .iter()
        .find(|(nav, _)| *nav == click_nav)
        .map(|(_, rect)| rect.center())
        .expect("second row rect");
    let run_frame = |time: f64, events: Vec<egui::Event>| {
        let mut action = MeasurementPanelAction::default();
        let mut frame = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| {
                action = draw_measurement_panel(ui.ctx(), &rows, false).action;
            },
        );
        frame.textures_delta.clear();
        action
    };
    let click = |time: f64| {
        let _ = run_frame(time, vec![]);
        let _ = run_frame(time + 0.01, vec![pointer_moved(click_pos)]);
        let _ = run_frame(
            time + 0.02,
            vec![
                pointer_moved(click_pos),
                pointer_button(click_pos, egui::PointerButton::Primary, true),
            ],
        );
        run_frame(
            time + 0.03,
            vec![
                pointer_moved(click_pos),
                pointer_button(click_pos, egui::PointerButton::Primary, false),
            ],
        )
    };
    let first = click(1.0);
    assert_eq!(
        first.select,
        Some(MeasurementNav {
            key: key1,
            index: 0,
        }),
        "click={click_pos:?} panel={panel:?} rows={:?}",
        panel_output.row_rects
    );
    assert!(first.open.is_none());
    let second = click(1.1);
    assert_eq!(
        second.open,
        Some(MeasurementNav {
            key: key1,
            index: 0,
        })
    );
    assert!(app.open_measurement(second.open.unwrap(), ms(10)));
    assert_eq!(requested_position(&app).series, 1);
    assert_eq!(requested_position(&app).slice, 2);
}

#[test]
fn n09a_hold_and_accelerator_move_without_slicing_and_mouse_drag_does_not_commit() {
    let ctx = egui::Context::default();
    let mut app = measurement_app(64, 64, [1.0, 1.0]);
    let slice_before = requested_position(&app).slice;
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d.clone()], ms(0), &ctx);
    assert!(matches!(
        app.active_tool.expect("ruler armed").draft,
        ToolDraft::RulerPending
    ));
    app.process_early_input(
        &[
            press(egui::Key::A, Some(egui::Key::A)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(1),
        &ctx,
    );
    let initial = active_ruler(&app).line;
    assert_eq!(initial.a[1], initial.b[1]);
    assert_eq!(initial.b[0] - initial.a[0], 1.0);
    assert!(app.gestures.accelerated());
    let due = app.auto_scroll_step(ms(2)).expect("tool repeat scheduled");
    assert!(due > Duration::ZERO);
    app.auto_scroll_step(ms(2) + due);
    assert_eq!(active_ruler(&app).line.b[0], initial.b[0] + 1.0);
    app.process_early_input(
        &[release_key(egui::Key::L), release_key(egui::Key::A)],
        ms(3),
        &ctx,
    );
    assert!(!app.gestures.is_active());
    assert_eq!(requested_position(&app).slice, slice_before);

    let geometry = app.view_geometry.unwrap();
    let draft = active_ruler(&app);
    let endpoint = app
        .pixel_screen_pos(draft.line.b, geometry)
        .expect("screen endpoint");
    app.process_pointer_events(
        &[
            pointer_button(endpoint, egui::PointerButton::Primary, true),
            pointer_moved(endpoint + egui::vec2(10.0, 5.0)),
        ],
        ms(4),
    );
    assert!(matches!(
        app.pointer_gesture,
        Some(PointerGesture::ToolDrag)
    ));
    assert!(active_ruler(&app).line.b != draft.line.b);
    app.process_pointer_events(
        &[pointer_button(
            endpoint + egui::vec2(10.0, 5.0),
            egui::PointerButton::Primary,
            false,
        )],
        ms(5),
    );
    assert!(app.pointer_gesture.is_none());
    assert!(app.active_tool.is_some());
    assert!(app
        .measurements
        .get(FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 0
        })
        .is_empty());
    assert_eq!(requested_position(&app).slice, slice_before);

    // A drag from free image space replaces only the draft.
    let free = geometry.area.min + egui::vec2(300.0, 200.0);
    app.process_pointer_events(
        &[
            pointer_button(free, egui::PointerButton::Primary, true),
            pointer_moved(free + egui::vec2(25.0, 0.0)),
            pointer_button(
                free + egui::vec2(25.0, 0.0),
                egui::PointerButton::Primary,
                false,
            ),
        ],
        ms(6),
    );
    assert_eq!(app.active_tool.unwrap().kind, ToolKind::Ruler);
    assert_eq!(
        app.measurements
            .get(FrameKey::Series {
                generation: 0,
                series: 0,
                slice: 0
            })
            .len(),
        0
    );
}

#[test]
fn n09a_measurements_stay_with_their_frame_and_draft_cancels_on_change() {
    let mut app = directory_app_with_series(&[2, 2]);
    let ViewState::Directory(directory) = &mut app.state else {
        panic!("not directory");
    };
    // Show series 0, slice 0.
    let request = directory.session_mut().sync().expect("initial request");
    let image = kddv_native::frame::Image::new(32, 32, [1.0, 1.0], vec![0.0; 32 * 32]).unwrap();
    let generation = directory.session().generation();
    let outcome = directory.session_mut().handle_response(
        DecodeResponse {
            generation,
            id: request.id,
            result: Ok(image.clone()),
        },
        8192,
    );
    assert!(matches!(outcome, ResponseOutcome::Shown { .. }));
    let ctx = egui::Context::default();
    let frame = FrameState::from_image(image);
    let texture = ctx.load_texture(
        "n09a-frame",
        gray_image(&frame),
        egui::TextureOptions::LINEAR,
    );
    directory.shown = Some(LoadedView { frame, texture });
    app.view_geometry = Some(ViewGeometry {
        area: egui::Rect::from_min_size(egui::pos2(10.0, 40.0), egui::vec2(800.0, 600.0)),
        image_width: 32.0,
        image_height: 32.0,
    });
    app.camera_mut().reset_fit(32.0, 32.0);
    app.set_camera_key(Some(CameraKey::Series {
        generation: 0,
        series: 0,
    }));
    let key0 = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    assert_eq!(app.current_frame_key(), Some(key0));

    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d.clone()], ms(0), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(1), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(1),
        &ctx,
    );
    assert_eq!(app.measurements.get(key0).len(), 1);

    // Start a draft, then switch to the next slice: shown change cancels it.
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d], ms(2), &ctx);
    assert!(app.active_tool.is_some());
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(1));
        let request = directory.session_mut().sync().expect("next request");
        let generation = directory.session().generation();
        let outcome = directory.session_mut().handle_response(
            DecodeResponse {
                generation,
                id: request.id,
                result: Ok(
                    kddv_native::frame::Image::new(32, 32, [1.0, 1.0], vec![0.0; 32 * 32]).unwrap(),
                ),
            },
            8192,
        );
        app.apply_decode_outcome(
            &ctx,
            request.id,
            outcome,
            WindowSlot::One,
            default_window_values(WindowSlot::One),
            ms(3),
        );
    }
    assert_eq!(
        app.current_frame_key(),
        Some(FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 1
        })
    );
    assert!(app.active_tool.is_none());
    assert!(app
        .measurements
        .get(app.current_frame_key().unwrap())
        .is_empty());

    // Return to slice 0: the fixed measurement is visible again.
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(-1));
        let request = directory.session_mut().sync().expect("return request");
        let generation = directory.session().generation();
        let outcome = directory.session_mut().handle_response(
            DecodeResponse {
                generation,
                id: request.id,
                result: Ok(
                    kddv_native::frame::Image::new(32, 32, [1.0, 1.0], vec![0.0; 32 * 32]).unwrap(),
                ),
            },
            8192,
        );
        app.apply_decode_outcome(
            &ctx,
            request.id,
            outcome,
            WindowSlot::One,
            default_window_values(WindowSlot::One),
            ms(4),
        );
    }
    assert_eq!(app.current_frame_key(), Some(key0));
    assert_eq!(app.measurements.get(key0).len(), 1);

    // Focus loss and a modal cancel the draft without committing.
    let mut app = measurement_app(32, 32, [1.0, 1.0]);
    app.process_early_input(
        &[key_event(
            egui::Key::D,
            Some(egui::Key::D),
            true,
            egui::Modifiers::SHIFT,
        )],
        ms(0),
        &ctx,
    );
    let focus_loss = parsed_viewer_events(&[egui::Event::WindowFocused(false)]);
    app.process_viewer_events(&focus_loss, ms(1));
    assert!(app.active_tool.is_none());
    assert!(!app.gestures.tool_mode());

    app.process_early_input(
        &[key_event(
            egui::Key::D,
            Some(egui::Key::D),
            true,
            egui::Modifiers::SHIFT,
        )],
        ms(2),
        &ctx,
    );
    app.open_scroll_settings(ms(3));
    assert!(app.active_tool.is_none());
    assert!(app.measurements.get(key0).is_empty());

    // F5 clears fixed measurements from the previous study.
    app.settings_modal = None;
    if let ViewState::Directory(directory) = &mut app.state {
        let _ = directory.session_mut().navigate_slice(-1);
    }
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(4), &ctx);
    assert!(app.measurements.is_empty());
    assert!(matches!(app.state, ViewState::Picker));
}

#[test]
fn n09a_zoom_and_pan_keep_tool_anchor_and_inverse_mapping() {
    let mut app = measurement_app(300, 400, [0.8, 0.6]);
    let ctx = egui::Context::default();
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d.clone()], ms(0), &ctx);
    assert!(matches!(
        app.active_tool.expect("ruler armed").draft,
        ToolDraft::RulerPending
    ));
    // First L starts at the visible centre and moves one pixel, so the
    // midpoint is not the viewport centre.
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(2), &ctx);
    let before = active_ruler(&app).line;
    let draft = active_ruler(&app);
    let geometry = app.view_geometry.unwrap();
    let midpoint_screen = app
        .pixel_screen_pos(draft.line.midpoint(), geometry)
        .unwrap();

    // Zoom around the tool anchor: the midpoint stays on the same screen point.
    assert!(app.zoom_camera(1, 3));
    let after_zoom = app
        .pixel_screen_pos(
            active_ruler(&app).line.midpoint(),
            app.view_geometry.unwrap(),
        )
        .unwrap();
    assert!(close(f64::from(after_zoom.x), f64::from(midpoint_screen.x)));
    assert!(close(f64::from(after_zoom.y), f64::from(midpoint_screen.y)));

    // Pan and map the point back through the same camera: same pixel, new screen point.
    let moved_px = active_ruler(&app).line.b;
    assert!(app.pan_camera(1, 1, 2));
    let geometry = app.view_geometry.unwrap();
    let moved_screen = app.pixel_screen_pos(moved_px, geometry).unwrap();
    let local = [
        f64::from(moved_screen.x - geometry.area.min.x),
        f64::from(moved_screen.y - geometry.area.min.y),
    ];
    let physical = app
        .camera()
        .image_point_at(
            local,
            geometry.viewport_width(),
            geometry.viewport_height(),
            geometry.image_width,
            geometry.image_height,
        )
        .unwrap();
    let back = measure::physical_to_pixel(physical, [0.8, 0.6]);
    assert!((back[0] - moved_px[0]).abs() < 1e-3);
    assert!((back[1] - moved_px[1]).abs() < 1e-3);
    assert_eq!(active_ruler(&app).line.midpoint(), draft.line.midpoint());
    assert_eq!(active_ruler(&app).line.b, draft.line.b);
    assert_eq!(before.a, active_ruler(&app).line.a);
}

#[test]
fn n09b_ellipse_starts_keyboard_moves_resizes_scales_and_commits() {
    let ctx = egui::Context::default();
    let mut app = measurement_app(64, 64, [1.0, 2.0]);
    let key = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    let slice_before = requested_position(&app).slice;
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(0), &ctx);
    let tool = app.active_tool.expect("ellipse started");
    assert_eq!(tool.kind, ToolKind::Ellipse);
    let initial = active_ellipse(&app);
    assert!((initial.radii_mm[0] - initial.radii_mm[1]).abs() < 1e-12);
    assert!(initial.radii_mm[0] * 2.0 <= 10.0 + 1e-9);
    assert_eq!(requested_position(&app).slice, slice_before);

    let center0 = initial.center;
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(2), &ctx);
    let moved = active_ellipse(&app);
    assert!((moved.center[0] - (center0[0] - 1.0)).abs() < 1e-9);
    assert_eq!(moved.center[1], center0[1]);
    assert_eq!(moved.radii_mm, initial.radii_mm);

    let shift_h = key_event(
        egui::Key::H,
        Some(egui::Key::H),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_h], ms(3), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(4), &ctx);
    let narrower = active_ellipse(&app);
    assert!(narrower.radii_mm[0] < moved.radii_mm[0]);
    assert_eq!(narrower.radii_mm[1], moved.radii_mm[1]);

    let shift_l = key_event(
        egui::Key::L,
        Some(egui::Key::L),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_l], ms(5), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(6), &ctx);
    let wider = active_ellipse(&app);
    assert!(wider.radii_mm[0] > narrower.radii_mm[0]);
    assert_eq!(wider.radii_mm[1], narrower.radii_mm[1]);

    let shift_j = key_event(
        egui::Key::J,
        Some(egui::Key::J),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_j], ms(7), &ctx);
    app.process_early_input(&[release_key(egui::Key::J)], ms(8), &ctx);
    let taller = active_ellipse(&app);
    assert!(taller.radii_mm[1] > wider.radii_mm[1]);
    assert_eq!(taller.radii_mm[0], wider.radii_mm[0]);

    let shift_k = key_event(
        egui::Key::K,
        Some(egui::Key::K),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_k], ms(9), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(10), &ctx);
    let shorter = active_ellipse(&app);
    assert!(shorter.radii_mm[1] < taller.radii_mm[1]);
    assert_eq!(shorter.radii_mm[0], taller.radii_mm[0]);

    // Plain +/- scale the ellipse, not the camera; Z+J zooms around its center.
    let camera_before = app.camera();
    app.process_early_input(
        &[press(egui::Key::Equals, Some(egui::Key::Equals))],
        ms(11),
        &ctx,
    );
    app.process_early_input(&[release_key(egui::Key::Equals)], ms(12), &ctx);
    let plus = active_ellipse(&app);
    assert!(
        (plus.radii_mm[0] / plus.radii_mm[1] - shorter.radii_mm[0] / shorter.radii_mm[1]).abs()
            < 1e-9
    );
    assert!(plus.radii_mm[0] > shorter.radii_mm[0]);
    assert_eq!(app.camera(), camera_before);

    app.process_early_input(
        &[press(egui::Key::Minus, Some(egui::Key::Minus))],
        ms(13),
        &ctx,
    );
    app.process_early_input(&[release_key(egui::Key::Minus)], ms(14), &ctx);
    let minus = active_ellipse(&app);
    assert!(minus.radii_mm[0] < plus.radii_mm[0]);
    assert_eq!(app.camera(), camera_before);

    let geometry = app.view_geometry.unwrap();
    let center_screen = app.pixel_screen_pos(minus.center, geometry).unwrap();
    app.process_early_input(
        &[
            press(egui::Key::Z, Some(egui::Key::Z)),
            press(egui::Key::J, Some(egui::Key::J)),
        ],
        ms(15),
        &ctx,
    );
    assert!(app.camera().zoom() > camera_before.zoom());
    let after_zoom_screen = app
        .pixel_screen_pos(active_ellipse(&app).center, app.view_geometry.unwrap())
        .unwrap();
    assert!(close(
        f64::from(after_zoom_screen.x),
        f64::from(center_screen.x)
    ));
    assert!(close(
        f64::from(after_zoom_screen.y),
        f64::from(center_screen.y)
    ));
    app.process_early_input(
        &[release_key(egui::Key::J), release_key(egui::Key::Z)],
        ms(16),
        &ctx,
    );
    assert_eq!(active_ellipse(&app), minus);

    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(17),
        &ctx,
    );
    assert!(app.active_tool.is_none());
    let fixed = app.measurements.get(key);
    assert_eq!(fixed.len(), 1);
    assert_eq!(fixed[0], Measurement::Ellipse(minus));
    let zoom_after_commit = app.camera().zoom();
    app.process_early_input(
        &[press(egui::Key::Equals, Some(egui::Key::Equals))],
        ms(18),
        &ctx,
    );
    assert!(app.camera().zoom() > zoom_after_commit);
    assert!(close(
        f64::from(app.camera().zoom()),
        zoom_after_commit / 0.98
    ));
}

#[test]
fn n09b_empty_ellipse_is_shown_as_dash_and_not_committed() {
    let ctx = egui::Context::default();
    let mut app = measurement_app(64, 64, [1.0, 1.0]);
    let key = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(0), &ctx);
    if let Some(tool) = app.active_tool.as_mut() {
        tool.draft = ToolDraft::Ellipse(EllipseMeasurement::new([10.5, 10.5], [0.1, 0.1]).unwrap());
    }
    let overlay = app.prepare_tool_overlay();
    let draft = overlay.draft.expect("draft overlay");
    let stats = draft.ellipse_stats.expect("draft stats");
    assert_eq!(stats.count, 0);
    assert_eq!(stats.mean, None);
    assert!(stats.area_mm2 > 0.0);
    assert_eq!(
        ellipse_label(draft.ellipse_stats, DensityMetrics::default()),
        "—"
    );
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(1),
        &ctx,
    );
    assert!(app.active_tool.is_some());
    assert!(app.measurements.get(key).is_empty());

    if let Some(tool) = app.active_tool.as_mut() {
        tool.draft = ToolDraft::Ellipse(EllipseMeasurement::new([10.0, 10.0], [1.0, 1.0]).unwrap());
    }
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(2),
        &ctx,
    );
    assert!(app.active_tool.is_none());
    assert_eq!(app.measurements.get(key).len(), 1);
}

#[test]
fn n09b_mouse_moves_inside_resizes_markers_and_never_commits_or_slices() {
    let ctx = egui::Context::default();
    let mut app = measurement_app(64, 64, [1.0, 1.0]);
    let slice_before = requested_position(&app).slice;
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(0), &ctx);
    let geometry = app.view_geometry.unwrap();
    let initial = active_ellipse(&app);
    let center_screen = app.pixel_screen_pos(initial.center, geometry).unwrap();
    let target_pixel = [initial.center[0] + 4.0, initial.center[1] + 3.0];
    let target_screen = app.pixel_screen_pos(target_pixel, geometry).unwrap();
    app.process_pointer_events(
        &[
            pointer_button(center_screen, egui::PointerButton::Primary, true),
            pointer_moved(target_screen),
            pointer_button(target_screen, egui::PointerButton::Primary, false),
        ],
        ms(1),
    );
    let moved = active_ellipse(&app);
    assert!((moved.center[0] - target_pixel[0]).abs() < 0.01);
    assert!((moved.center[1] - target_pixel[1]).abs() < 0.01);
    assert_eq!(moved.radii_mm, initial.radii_mm);
    assert!(app.tool_drag.is_none());
    assert_eq!(requested_position(&app).slice, slice_before);
    assert!(app
        .measurements
        .get(FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 0
        })
        .is_empty());

    // Drag the right-axis marker: width grows, height stays.
    let right_pixel = [moved.center[0] + moved.radii_mm[0], moved.center[1]];
    let right_screen = app.pixel_screen_pos(right_pixel, geometry).unwrap();
    let wider_pixel = [right_pixel[0] + 3.0, right_pixel[1]];
    let wider_screen = app.pixel_screen_pos(wider_pixel, geometry).unwrap();
    app.process_pointer_events(
        &[
            pointer_button(right_screen, egui::PointerButton::Primary, true),
            pointer_moved(wider_screen),
            pointer_button(wider_screen, egui::PointerButton::Primary, false),
        ],
        ms(2),
    );
    let wider = active_ellipse(&app);
    assert!(wider.radii_mm[0] > moved.radii_mm[0] + 2.0);
    assert!((wider.radii_mm[1] - moved.radii_mm[1]).abs() < 1e-9);
    assert!(app
        .measurements
        .get(FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 0
        })
        .is_empty());

    // Drag the top-axis marker: height grows, width stays.
    let top_pixel = [wider.center[0], wider.center[1] - wider.radii_mm[1]];
    let top_screen = app.pixel_screen_pos(top_pixel, geometry).unwrap();
    let taller_pixel = [top_pixel[0], top_pixel[1] - 2.0];
    let taller_screen = app.pixel_screen_pos(taller_pixel, geometry).unwrap();
    app.process_pointer_events(
        &[
            pointer_button(top_screen, egui::PointerButton::Primary, true),
            pointer_moved(taller_screen),
            pointer_button(taller_screen, egui::PointerButton::Primary, false),
        ],
        ms(3),
    );
    let taller = active_ellipse(&app);
    assert!(taller.radii_mm[1] > wider.radii_mm[1] + 1.0);
    assert!((taller.radii_mm[0] - wider.radii_mm[0]).abs() < 1e-9);

    // LMB outside the ellipse in tool mode neither moves it nor starts scrolling.
    let corner = geometry.area.min + egui::vec2(2.0, 2.0);
    app.process_pointer_events(
        &[pointer_button(corner, egui::PointerButton::Primary, true)],
        ms(4),
    );
    assert!(app.pointer_gesture.is_none());
    assert_eq!(requested_position(&app).slice, slice_before);
    assert_eq!(active_ellipse(&app), taller);
}

#[test]
fn n09b_stats_cache_is_stable_across_repaints_and_wc_and_updates_on_geometry() {
    let ctx = egui::Context::default();
    let mut app = measurement_app(64, 64, [1.0, 1.0]);
    let key = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(0), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(1),
        &ctx,
    );
    let overlay1 = app.prepare_tool_overlay();
    assert_eq!(overlay1.fixed.len(), 1);
    let stats1 = overlay1.fixed[0]
        .ellipse_stats
        .expect("fixed ellipse stats");
    assert!(stats1.count > 0);
    let cache_len = app.ellipse_cache.len();
    let overlay2 = app.prepare_tool_overlay();
    assert_eq!(overlay2.fixed[0].ellipse_stats, Some(stats1));
    assert_eq!(app.ellipse_cache.len(), cache_len);

    app.set_window_slot(WindowSlot::Two);
    let overlay3 = app.prepare_tool_overlay();
    assert_eq!(overlay3.fixed[0].ellipse_stats, Some(stats1));
    assert_eq!(app.ellipse_cache.len(), cache_len);

    // Start an ellipse next to the fixed one; changing its geometry adds a
    // new cache entry, and a repeated prepare reuses it.
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(2), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(3), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(4), &ctx);
    let overlay4 = app.prepare_tool_overlay();
    assert!(overlay4.draft.is_some());
    let after_move_len = app.ellipse_cache.len();
    assert_eq!(after_move_len, 2);
    let draft_stats = overlay4.draft.as_ref().unwrap().ellipse_stats;
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(5), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(6), &ctx);
    let before_new = app.ellipse_cache.len();
    let overlay5 = app.prepare_tool_overlay();
    assert_eq!(app.ellipse_cache.len(), before_new);
    assert_eq!(overlay5.draft.as_ref().unwrap().ellipse_stats, draft_stats);
    // Mixed measurements are stored in one list; Delete clears every saved
    // measurement on every frame without confirmation.
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(7),
        &ctx,
    );
    assert_eq!(app.measurements.get(key).len(), 2);
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d], ms(8), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(8), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(8), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(9),
        &ctx,
    );
    assert_eq!(app.measurements.get(key).len(), 3);
    let delete = [press(egui::Key::Delete, Some(egui::Key::Delete))];
    app.process_early_input(&delete, ms(10), &ctx);
    assert!(app.measurements.is_empty());
}

#[test]
fn n09b1_ellipse_label_formats_single_and_multiple_metrics() {
    let stats = EllipseStats {
        count: 5,
        mean: Some(4.0),
        min: Some(1.0),
        max: Some(7.0),
        sd: Some(2.0),
        area_mm2: 6.0 * std::f64::consts::PI,
        inside_pixels: 5,
        covered_pixels: 5,
    };
    assert_eq!(
        ellipse_label(Some(stats), DensityMetrics::default()),
        "4.0 HU"
    );
    assert_eq!(
        ellipse_label(
            Some(stats),
            DensityMetrics {
                mean: false,
                min: true,
                max: false,
                sd: false,
                area: false,
            }
        ),
        "мин 1.0 HU"
    );
    assert_eq!(
        ellipse_label(
            Some(stats),
            DensityMetrics {
                mean: true,
                min: true,
                max: true,
                sd: true,
                area: true,
            }
        ),
        "ср 4.0 HU · мин 1.0 HU · макс 7.0 HU · SD 2.0 HU · площадь 18.8 мм²"
    );
    let empty = EllipseStats {
        count: 0,
        mean: None,
        min: None,
        max: None,
        sd: None,
        area_mm2: 6.0 * std::f64::consts::PI,
        inside_pixels: 0,
        covered_pixels: 0,
    };
    assert_eq!(ellipse_label(Some(empty), DensityMetrics::default()), "—");
    assert_eq!(
        ellipse_label(
            Some(empty),
            DensityMetrics {
                mean: true,
                min: true,
                max: false,
                sd: false,
                area: true,
            }
        ),
        "ср — · мин — · площадь 18.8 мм²"
    );
    let negative = EllipseStats {
        count: 1,
        mean: Some(-12.5),
        min: Some(-12.5),
        max: Some(-12.5),
        sd: Some(0.0),
        area_mm2: 0.0,
        inside_pixels: 1,
        covered_pixels: 1,
    };
    assert_eq!(
        ellipse_label(Some(negative), DensityMetrics::default()),
        "-12.5 HU"
    );
}

#[test]
fn n09b1_f12_density_draft_validation_apply_cancel_reset_and_write_failure() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("n09b1-f12");
    let settings_file = dir.path().join("scroll.conf");
    let mut app = measurement_app(64, 64, [1.0, 1.0]);
    app.settings_path = Some(settings_file.clone());
    let key = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(0), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(1),
        &ctx,
    );
    let geometry_before = match app.measurements.get(key) {
        [Measurement::Ellipse(ellipse)] => *ellipse,
        _ => panic!("committed ellipse"),
    };
    let stats_before = app
        .prepare_tool_overlay()
        .fixed
        .first()
        .and_then(|entry| entry.ellipse_stats)
        .expect("top-level ellipse stats");

    let f12 = [press(egui::Key::F12, Some(egui::Key::F12))];
    let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
    let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];

    // All checkboxes off: clear validation error, nothing applied or saved.
    app.process_early_input(&f12, ms(2), &ctx);
    {
        let dialog = app.settings_modal.as_mut().expect("F12 open");
        dialog.density_mean = false;
        dialog.density_min = false;
        dialog.density_max = false;
        dialog.density_sd = false;
        dialog.density_area = false;
        assert_eq!(dialog.parsed(), Err(SETTINGS_DENSITY_ERROR));
    }
    let early = app.process_early_input(&enter, ms(3), &ctx);
    assert!(early.blocking);
    assert!(early.apply_settings);
    assert!(!app.try_apply_scroll_settings(ms(3)));
    assert_eq!(
        app.settings_modal.as_ref().unwrap().error,
        Some(SETTINGS_DENSITY_ERROR)
    );
    assert_eq!(app.viewer_settings, ViewerSettings::default());
    assert!(!settings_file.exists());

    // A non-default mixed set applies, persists and relabels the fixed
    // ellipse without touching its geometry or cached statistics.
    {
        let dialog = app.settings_modal.as_mut().expect("still open");
        dialog.density_mean = false;
        dialog.density_min = true;
        dialog.density_max = true;
        dialog.density_sd = true;
        dialog.density_area = true;
    }
    let early = app.process_early_input(&enter, ms(4), &ctx);
    assert!(early.apply_settings);
    assert!(app.try_apply_scroll_settings(ms(4)));
    assert!(app.settings_modal.is_none());
    let expected_density = DensityMetrics {
        mean: false,
        min: true,
        max: true,
        sd: true,
        area: true,
    };
    assert_eq!(app.viewer_settings.density, expected_density);
    assert_eq!(app.gestures.timing(), ScrollTiming::default());
    assert_eq!(
        settings::load_from(&settings_file).density,
        expected_density
    );
    let reopened = ScrollSettingsDialog::new(settings::load_from(&settings_file));
    assert!(!reopened.density_mean);
    assert!(
        reopened.density_min
            && reopened.density_max
            && reopened.density_sd
            && reopened.density_area
    );
    assert_eq!(
        std::fs::read_to_string(&settings_file)
            .expect("saved config")
            .lines()
            .filter(|line| line.starts_with("density_"))
            .collect::<Vec<_>>(),
        vec![
            "density_mean=0",
            "density_min=1",
            "density_max=1",
            "density_sd=1",
            "density_area=1"
        ]
    );
    assert_eq!(
        app.measurements.get(key),
        &[Measurement::Ellipse(geometry_before)]
    );
    let overlay = app.prepare_tool_overlay();
    assert_eq!(
        overlay.fixed.first().and_then(|entry| entry.ellipse_stats),
        Some(stats_before)
    );
    let label = ellipse_label(
        overlay.fixed.first().and_then(|entry| entry.ellipse_stats),
        overlay.density,
    );
    assert!(label.contains("мин 0.0 HU"));
    assert!(label.contains("макс 0.0 HU"));
    assert!(label.contains("SD 0.0 HU"));
    assert!(label.contains("площадь 78.5 мм²"));
    assert!(!label.contains("ср"));

    // Single non-standard metric still carries its name.
    app.process_early_input(&f12, ms(5), &ctx);
    {
        let dialog = app.settings_modal.as_mut().expect("F12 reopen");
        dialog.density_mean = false;
        dialog.density_min = true;
        dialog.density_max = false;
        dialog.density_sd = false;
        dialog.density_area = false;
    }
    let early = app.process_early_input(&enter, ms(6), &ctx);
    assert!(early.apply_settings);
    assert!(app.try_apply_scroll_settings(ms(6)));
    let overlay = app.prepare_tool_overlay();
    assert_eq!(
        ellipse_label(
            overlay.fixed.first().and_then(|entry| entry.ellipse_stats),
            overlay.density
        ),
        "мин 0.0 HU"
    );

    // Draft changes and cancel do not apply or write.
    let saved_file = std::fs::read_to_string(&settings_file).expect("read saved");
    app.process_early_input(&f12, ms(7), &ctx);
    {
        let dialog = app.settings_modal.as_mut().expect("F12 open for cancel");
        dialog.density_min = false;
        dialog.density_area = true;
    }
    app.process_early_input(&esc, ms(8), &ctx);
    assert!(app.settings_modal.is_none());
    assert_eq!(
        app.viewer_settings.density,
        DensityMetrics {
            mean: false,
            min: true,
            max: false,
            sd: false,
            area: false,
        }
    );
    assert_eq!(
        std::fs::read_to_string(&settings_file).expect("unchanged saved"),
        saved_file
    );

    // Reset restores only mean + the old numeric defaults.
    app.process_early_input(&f12, ms(9), &ctx);
    {
        let dialog = app.settings_modal.as_mut().expect("F12 open for reset");
        dialog.density_area = true;
        dialog.density_min = false;
        dialog.density_sd = true;
        dialog.reset_defaults();
        assert_eq!(dialog.parsed(), Ok(ViewerSettings::default()));
    }
    let early = app.process_early_input(&enter, ms(10), &ctx);
    assert!(early.apply_settings);
    assert!(app.try_apply_scroll_settings(ms(10)));
    assert_eq!(app.viewer_settings, ViewerSettings::default());
    assert_eq!(
        settings::load_from(&settings_file),
        ViewerSettings::default()
    );

    // Save failure leaves the active set and file/geometry untouched.
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, b"x").expect("write blocker");
    app.settings_path = Some(blocker.join("scroll.conf"));
    app.process_early_input(&f12, ms(11), &ctx);
    {
        let dialog = app.settings_modal.as_mut().expect("F12 open for failure");
        dialog.density_mean = false;
        dialog.density_max = true;
    }
    let early = app.process_early_input(&enter, ms(12), &ctx);
    assert!(early.apply_settings);
    assert!(!app.try_apply_scroll_settings(ms(12)));
    assert_eq!(
        app.settings_modal.as_ref().unwrap().error,
        Some(SETTINGS_SAVE_ERROR)
    );
    assert_eq!(app.viewer_settings, ViewerSettings::default());
    assert_eq!(
        app.measurements.get(key),
        &[Measurement::Ellipse(geometry_before)]
    );
    assert_eq!(
        settings::load_from(&settings_file),
        ViewerSettings::default()
    );
}

#[test]
fn n09c_d_shift_d_start_distinct_tools_and_cancel_without_double_esc() {
    let ctx = egui::Context::default();
    let mut app = measurement_app(64, 64, [1.0, 1.0]);
    let key = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(0), &ctx);
    assert_eq!(
        app.active_tool.expect("cross started").kind,
        ToolKind::CrossRuler
    );
    let cross = active_cross(&app);
    assert_eq!(cross.angle_deg, 0.0);
    assert!(app.gestures.tool_mode());
    assert!(app.measurements.get(key).is_empty());

    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d], ms(1), &ctx);
    assert_eq!(
        app.active_tool.expect("ruler replaced").kind,
        ToolKind::Ruler
    );
    assert!(app.measurements.get(key).is_empty());

    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(2), &ctx);
    assert_eq!(
        app.active_tool.expect("cross replaced").kind,
        ToolKind::CrossRuler
    );
    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(3), &ctx);
    assert!(app.active_tool.is_none());
    assert!(app.prepare_tool_overlay().draft.is_none());

    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(4), &ctx);
    let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];
    let early = app.process_early_input(&esc, ms(5), &ctx);
    assert!(early.blocking);
    assert!(!early.close_window);
    assert!(app.active_tool.is_none());
    assert!(matches!(app.state, ViewState::Directory(_)));
    assert!(app.measurements.get(key).is_empty());
}

#[test]
fn mouse_zoom_and_cross_drag_do_not_scroll() {
    let ctx = egui::Context::default();
    let mut app = measurement_app(64, 64, [0.8, 0.6]);
    let geometry = app.view_geometry.unwrap();
    let pos = geometry.area.center();
    let slice = requested_position(&app).slice;
    let zoom = app.camera().zoom();
    app.process_early_input(
        &[pointer_moved(pos), press(egui::Key::Z, Some(egui::Key::Z))],
        ms(0),
        &ctx,
    );
    app.process_early_input(&[pointer_moved(pos - egui::vec2(0.0, 40.0))], ms(1), &ctx);
    let enlarged = app.camera().zoom();
    assert!(enlarged > zoom);
    app.process_early_input(
        &[release_key(egui::Key::Z), pointer_moved(pos)],
        ms(2),
        &ctx,
    );
    assert_eq!(app.camera().zoom(), enlarged);

    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(3), &ctx);
    let before = active_cross(&app);
    let start = app.pixel_screen_pos(before.center, geometry).unwrap() + egui::vec2(2.0, 0.0);
    let end = start + egui::vec2(4.0, 3.0);
    let primary = egui::PointerButton::Primary;
    app.process_early_input(
        &[
            pointer_button(start, primary, true),
            pointer_moved(end),
            pointer_button(end, primary, false),
        ],
        ms(4),
        &ctx,
    );
    let after = active_cross(&app);
    let center = app.pixel_screen_pos(after.center, geometry).unwrap();
    assert!(center.distance(end - egui::vec2(2.0, 0.0)) < 0.1);
    assert_eq!(after.angle_deg, before.angle_deg);
    assert!(app.tool_drag.is_none());
    assert_eq!(requested_position(&app).slice, slice);
}

#[test]
fn n09c_keyboard_moves_rotates_holds_zooms_and_commits_about_center() {
    let ctx = egui::Context::default();
    let mut app = measurement_app(64, 64, [0.8, 0.6]);
    let key = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    let slice_before = requested_position(&app).slice;
    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(0), &ctx);
    let initial = active_cross(&app);
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(2), &ctx);
    let moved = active_cross(&app);
    assert!((moved.center[0] - (initial.center[0] - 1.0)).abs() < 1e-9);
    assert_eq!(moved.center[1], initial.center[1]);
    assert_eq!(moved.angle_deg, 0.0);

    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(3),
        &ctx,
    );
    app.process_early_input(&[release_key(egui::Key::L)], ms(4), &ctx);
    assert_eq!(active_cross(&app).angle_deg, 1.0);
    assert_eq!(active_cross(&app).center, moved.center);

    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(5), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(6), &ctx);
    assert_eq!(active_cross(&app).angle_deg, 0.0);

    // Hold with A repeats rotation without touching slices.
    app.process_early_input(
        &[
            press(egui::Key::A, Some(egui::Key::A)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(7),
        &ctx,
    );
    assert_eq!(active_cross(&app).angle_deg, 1.0);
    let due = app
        .auto_scroll_step(ms(8))
        .expect("rotation repeat scheduled");
    app.auto_scroll_step(ms(8) + due);
    assert_eq!(active_cross(&app).angle_deg, 2.0);
    app.process_early_input(
        &[
            release_key(egui::Key::L),
            release_key(egui::Key::A),
            release_key(egui::Key::R),
        ],
        ms(9),
        &ctx,
    );
    assert_eq!(requested_position(&app).slice, slice_before);

    let geometry = app.view_geometry.unwrap();
    let center_before = app
        .pixel_screen_pos(active_cross(&app).center, geometry)
        .unwrap();
    let camera_before = app.camera();
    app.process_early_input(
        &[
            press(egui::Key::Z, Some(egui::Key::Z)),
            press(egui::Key::J, Some(egui::Key::J)),
        ],
        ms(10),
        &ctx,
    );
    assert!(app.camera().zoom() > camera_before.zoom());
    let center_after = app
        .pixel_screen_pos(active_cross(&app).center, app.view_geometry.unwrap())
        .unwrap();
    assert!(close(f64::from(center_after.x), f64::from(center_before.x)));
    assert!(close(f64::from(center_after.y), f64::from(center_before.y)));
    app.process_early_input(
        &[release_key(egui::Key::J), release_key(egui::Key::Z)],
        ms(11),
        &ctx,
    );

    // Plain +/- also zoom about the cross center.
    let zoom_before = app.camera().zoom();
    let center_before = app
        .pixel_screen_pos(active_cross(&app).center, app.view_geometry.unwrap())
        .unwrap();
    app.process_early_input(
        &[press(egui::Key::Equals, Some(egui::Key::Equals))],
        ms(12),
        &ctx,
    );
    app.process_early_input(&[release_key(egui::Key::Equals)], ms(13), &ctx);
    assert!(app.camera().zoom() > zoom_before);
    let center_after = app
        .pixel_screen_pos(active_cross(&app).center, app.view_geometry.unwrap())
        .unwrap();
    assert!(close(f64::from(center_after.x), f64::from(center_before.x)));
    assert!(close(f64::from(center_after.y), f64::from(center_before.y)));

    // RMB drag zoom keeps the same image point under the cross center.
    let geometry = app.view_geometry.unwrap();
    let center_before = app
        .pixel_screen_pos(active_cross(&app).center, geometry)
        .unwrap();
    let pointer = geometry.area.min + egui::vec2(120.0, 140.0);
    let camera_before = app.camera();
    app.process_pointer_events(
        &[
            pointer_button(pointer, egui::PointerButton::Secondary, true),
            pointer_moved(pointer - egui::vec2(0.0, 90.0)),
            pointer_button(
                pointer - egui::vec2(0.0, 90.0),
                egui::PointerButton::Secondary,
                false,
            ),
        ],
        ms(14),
    );
    assert!(app.camera().zoom() > camera_before.zoom());
    let center_after = app
        .pixel_screen_pos(active_cross(&app).center, app.view_geometry.unwrap())
        .unwrap();
    assert!((f64::from(center_after.x) - f64::from(center_before.x)).abs() < 0.1);
    assert!((f64::from(center_after.y) - f64::from(center_before.y)).abs() < 0.1);

    let committed = active_cross(&app);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(15),
        &ctx,
    );
    assert!(app.active_tool.is_none());
    assert_eq!(
        app.measurements.get(key),
        &[Measurement::CrossRuler(committed)]
    );
    // Delete removes the fixed cross ruler.
    app.process_early_input(
        &[press(egui::Key::Delete, Some(egui::Key::Delete))],
        ms(16),
        &ctx,
    );
    assert!(app.measurements.get(key).is_empty());
}

#[test]
fn cross_frame_moves_rotates_resets_and_commits_signed_tenths() {
    let ctx = egui::Context::default();
    let mut app = measurement_app_series(&[3, 2], 32, 32, [0.5, 1.0]);
    use egui::Key::*;
    let mut time = 0;
    let mut tap = |app: &mut KddvApp, key, modifiers| {
        time += 1;
        app.process_early_input(
            &[
                key_event(key, Some(key), true, modifiers),
                key_event(key, Some(key), false, modifiers),
            ],
            ms(time),
            &ctx,
        );
    };
    let plain = egui::Modifiers::NONE;
    let shift = egui::Modifiers::SHIFT;
    tap(&mut app, D, plain);
    let initial = active_cross(&app);
    for (key, expected) in [
        (H, [-1, 0]),
        (J, [-1, 1]),
        (K, [-1, 0]),
        (K, [-1, -1]),
        (L, [0, -1]),
        (L, [1, -1]),
    ] {
        tap(&mut app, key, shift);
        assert_eq!(active_cross(&app).frame_tenths, expected);
    }
    assert_eq!(requested_position(&app).slice, 0);
    tap(&mut app, L, plain);
    assert_ne!(active_cross(&app).center, initial.center);
    app.process_early_input(
        &[
            press(R, Some(R)),
            press(L, Some(L)),
            release_key(L),
            release_key(R),
        ],
        ms(9),
        &ctx,
    );
    let moved = active_cross(&app);
    assert_eq!(moved.frame_tenths, [1, -1]);
    assert_eq!(moved.angle_deg, 1.0);
    tap(&mut app, Backspace, plain);
    assert_eq!(
        active_cross(&app),
        CrossRulerMeasurement {
            frame_tenths: [0; 2],
            ..moved
        }
    );
    tap(&mut app, J, shift);
    tap(&mut app, L, shift);
    let fixed = active_cross(&app);
    assert_eq!(fixed.frame_tenths, [1, 1]);
    tap(&mut app, Enter, plain);
    assert_eq!(
        app.measurements.get(app.current_frame_key().unwrap()),
        &[Measurement::CrossRuler(fixed)]
    );
}

#[test]
fn n09c_arrows_scroll_preserves_temp_scale_and_fixed_stays_on_own_frame() {
    let ctx = egui::Context::default();
    let mut app = measurement_app_series(&[3, 2], 32, 32, [1.0, 1.0]);
    let key0 = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    let key1 = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 1,
    };
    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(0), &ctx);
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
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(3),
        &ctx,
    );
    let fixed = match app.measurements.get(key0) {
        [Measurement::CrossRuler(ruler)] => *ruler,
        _ => panic!("fixed cross ruler on slice 0"),
    };
    assert_eq!(fixed.angle_deg, 1.0);

    // Temporary scale that will follow arrow scrolling in one series.
    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(4), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(5), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(6), &ctx);
    let temp = active_cross(&app);

    app.process_early_input(
        &[press(egui::Key::ArrowDown, Some(egui::Key::ArrowDown))],
        ms(7),
        &ctx,
    );
    app.process_early_input(&[release_key(egui::Key::ArrowDown)], ms(8), &ctx);
    assert_eq!(requested_position(&app).slice, 1);
    assert_eq!(app.active_tool.expect("temp still active").key, key0);
    complete_pending_directory_frame(&mut app, &ctx, ms(9));
    assert_eq!(app.current_frame_key(), Some(key1));
    let preserved = app.active_tool.expect("temp preserved after scroll");
    assert_eq!(preserved.key, key1);
    assert_eq!(preserved.kind, ToolKind::CrossRuler);
    let preserved_ruler = active_cross(&app);
    assert_eq!(preserved_ruler.center, temp.center);
    assert_eq!(preserved_ruler.angle_deg, temp.angle_deg);
    assert!(app.measurements.get(key1).is_empty());
    let overlay = app.prepare_tool_overlay();
    assert!(overlay.fixed.is_empty());
    assert!(overlay.draft.is_some());
    assert!(!app.preserve_cross_scroll);

    app.process_early_input(
        &[press(egui::Key::ArrowUp, Some(egui::Key::ArrowUp))],
        ms(10),
        &ctx,
    );
    app.process_early_input(&[release_key(egui::Key::ArrowUp)], ms(11), &ctx);
    assert_eq!(requested_position(&app).slice, 0);
    complete_pending_directory_frame(&mut app, &ctx, ms(12));
    assert_eq!(app.current_frame_key(), Some(key0));
    assert_eq!(active_cross(&app), temp);
    assert_eq!(
        app.measurements.get(key0),
        &[Measurement::CrossRuler(fixed)]
    );
    let overlay = app.prepare_tool_overlay();
    assert_eq!(overlay.fixed.len(), 1);
    assert!(matches!(
        overlay.fixed[0].measurement,
        Measurement::CrossRuler(ruler) if ruler == fixed
    ));
    assert!(overlay.draft.is_some());

    // Switching series cancels the temporary scale and never copies fixed
    // measurements to the new series frame.
    let shift_period = key_event(
        egui::Key::Period,
        Some(egui::Key::Period),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_period], ms(13), &ctx);
    assert!(app.active_tool.is_none());
    assert_eq!(requested_position(&app).series, 1);
    complete_pending_directory_frame(&mut app, &ctx, ms(14));
    assert_eq!(
        app.current_frame_key(),
        Some(FrameKey::Series {
            generation: 0,
            series: 1,
            slice: 0,
        })
    );
    assert!(app.prepare_tool_overlay().fixed.is_empty());
    assert!(app
        .measurements
        .get(app.current_frame_key().unwrap())
        .is_empty());
}

#[test]
fn n10r1_shift_d_waits_without_center_line_and_cancels_by_repeat_or_esc() {
    let ctx = egui::Context::default();
    let mut app = measurement_app(64, 64, [1.0, 1.0]);
    let key = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    let geometry = app.view_geometry.unwrap();
    let center = app
        .visible_image_center_pixel([1.0, 1.0], geometry)
        .expect("visible centre");
    let shift_d = || {
        key_event(
            egui::Key::D,
            Some(egui::Key::D),
            true,
            egui::Modifiers::SHIFT,
        )
    };
    app.process_early_input(&[shift_d()], ms(0), &ctx);
    assert!(matches!(
        app.active_tool.expect("armed").draft,
        ToolDraft::RulerPending
    ));
    let overlay = app.prepare_tool_overlay();
    assert!(overlay.fixed.is_empty());
    assert!(overlay.draft.is_some());
    assert!(app.tool_anchor_viewport().is_none());
    // No invisible centre hit zone around the old 10 mm start segment.
    for delta in [-5.0_f32, 0.0, 5.0] {
        let old_end = app.pixel_screen_pos([center[0] + f64::from(delta), center[1]], geometry);
        if let Some(pos) = old_end {
            assert!(app.draft_endpoint_at(pos, geometry).is_none());
        }
    }
    // Enter before any point does not commit and leaves the tool armed.
    let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
    app.process_early_input(&enter, ms(1), &ctx);
    assert!(matches!(
        app.active_tool.expect("still armed").draft,
        ToolDraft::RulerPending
    ));
    assert!(app.measurements.get(key).is_empty());

    // Repeating Shift+D cancels waiting without closing the window.
    app.process_early_input(&[shift_d()], ms(2), &ctx);
    assert!(app.active_tool.is_none());
    assert!(matches!(app.state, ViewState::Directory(_)));

    // Esc cancels waiting as well, leaving no measurement behind.
    app.process_early_input(&[shift_d()], ms(3), &ctx);
    let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];
    let early = app.process_early_input(&esc, ms(4), &ctx);
    assert!(early.blocking);
    assert!(!early.close_window);
    assert!(app.active_tool.is_none());
    assert!(app.measurements.get(key).is_empty());
    assert!(matches!(app.state, ViewState::Directory(_)));
}

#[test]
fn n10r1_first_point_starts_without_jump_and_keyboard_starts_from_visible_center() {
    let ctx = egui::Context::default();
    // Non-square spacing: one vertical pixel is 0.8 mm, one horizontal 0.6 mm.
    let mut app = measurement_app(64, 64, [0.8, 0.6]);
    let geometry = app.view_geometry.unwrap();
    let center = app
        .visible_image_center_pixel([0.8, 0.6], geometry)
        .expect("visible centre");
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    // Old held zoom key when arming must not move the fresh ruler.
    app.process_early_input(
        &[
            press(egui::Key::Z, Some(egui::Key::Z)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(0),
        &ctx,
    );
    app.process_early_input(&[shift_d.clone()], ms(1), &ctx);
    assert!(matches!(
        app.active_tool.expect("armed").draft,
        ToolDraft::RulerPending
    ));
    app.process_early_input(
        &[release_key(egui::Key::Z), release_key(egui::Key::L)],
        ms(2),
        &ctx,
    );
    assert!(matches!(
        app.active_tool.expect("still armed").draft,
        ToolDraft::RulerPending
    ));
    // First H creates the line at the visible centre and moves only 1 px,
    // not the old 10 mm start segment.
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(3), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(4), &ctx);
    let draft = active_ruler(&app);
    assert_eq!(draft.line.a, center);
    assert_eq!(draft.line.b, [center[0] - 1.0, center[1]]);
    let expected_mm = draft.line.length_mm([0.8, 0.6]);
    assert!((expected_mm - 0.6).abs() < 1e-9, "{expected_mm}");
    // Space switches the selected end; movement applies to that end only.
    app.process_early_input(
        &[press(egui::Key::Space, Some(egui::Key::Space))],
        ms(5),
        &ctx,
    );
    app.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(6), &ctx);
    app.process_early_input(&[release_key(egui::Key::J)], ms(7), &ctx);
    let draft = active_ruler(&app);
    assert_eq!(draft.active_end, 0);
    assert_eq!(draft.line.a, [center[0], center[1] + 1.0]);
    assert_eq!(draft.line.b, [center[0] - 1.0, center[1]]);
    let length = draft.line.length_mm([0.8, 0.6]);
    let expected = (0.6_f64).hypot(0.8);
    assert!((length - expected).abs() < 1e-9, "{length} vs {expected}");
    let geometry = app.view_geometry.unwrap();
    let midpoint = draft.line.midpoint();
    let midpoint_screen = app.pixel_screen_pos(midpoint, geometry).unwrap();
    assert!(app.zoom_camera(1, 2));
    let after_zoom = app
        .pixel_screen_pos(midpoint, app.view_geometry.unwrap())
        .unwrap();
    assert!(close(f64::from(after_zoom.x), f64::from(midpoint_screen.x)));
    assert!(close(f64::from(after_zoom.y), f64::from(midpoint_screen.y)));
}

#[test]
fn n10r1_pointer_draws_from_first_point_leaves_draft_and_ignores_zero_or_outside() {
    let ctx = egui::Context::default();
    let mut app = measurement_app(64, 64, [1.0, 1.0]);
    let key = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    let geometry = app.view_geometry.unwrap();
    let center = app
        .visible_image_center_pixel([1.0, 1.0], geometry)
        .expect("visible centre");
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d.clone()], ms(0), &ctx);

    // Zero-length click does not create a measurement; stays waiting.
    let start_pixel = [center[0] + 5.0, center[1]];
    let start_screen = app.pixel_screen_pos(start_pixel, geometry).unwrap();
    app.process_pointer_events(
        &[
            pointer_button(start_screen, egui::PointerButton::Primary, true),
            pointer_button(start_screen, egui::PointerButton::Primary, false),
        ],
        ms(1),
    );
    assert!(app.measurements.get(key).is_empty());
    assert!(matches!(
        app.active_tool.expect("still armed").draft,
        ToolDraft::RulerPending
    ));

    // Click outside the image but inside the viewport area does nothing.
    let outside = geometry.area.min + egui::vec2(2.0, 2.0);
    app.process_pointer_events(
        &[
            pointer_button(outside, egui::PointerButton::Primary, true),
            pointer_moved(outside + egui::vec2(30.0, 0.0)),
            pointer_button(
                outside + egui::vec2(30.0, 0.0),
                egui::PointerButton::Primary,
                false,
            ),
        ],
        ms(2),
    );
    assert!(matches!(
        app.active_tool.expect("still armed").draft,
        ToolDraft::RulerPending
    ));
    assert!(app.measurements.get(key).is_empty());

    // A press at the former center segment starts there (no hidden hit zone)
    // and dragging draws to the pointer; release leaves the draft.
    let end_screen = app
        .pixel_screen_pos([center[0] + 20.0, center[1]], geometry)
        .unwrap();
    app.process_pointer_events(
        &[
            pointer_button(start_screen, egui::PointerButton::Primary, true),
            pointer_moved(end_screen),
            pointer_button(end_screen, egui::PointerButton::Primary, false),
        ],
        ms(3),
    );
    let draft = active_ruler(&app);
    assert_eq!(draft.line.a, start_pixel);
    assert_eq!(draft.line.b, [center[0] + 20.0, center[1]]);
    assert!(draft.line.is_non_degenerate());
    assert!(app.measurements.get(key).is_empty());
    assert!(matches!(app.pointer_gesture, None));
    assert!(app.active_tool.is_some());

    // The draft still commits with Enter on the shown frame.
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(4),
        &ctx,
    );
    assert_eq!(app.measurements.get(key).len(), 1);
    assert!(app.active_tool.is_none());
    assert_eq!(requested_position(&app).slice, 0);

    // Shift still held from arming: primary press draws and never starts a
    // slice-drag scroll gesture.
    app.process_early_input(&[shift_d], ms(5), &ctx);
    let press_with_shift = pointer_button_with_modifiers(
        start_screen,
        egui::PointerButton::Primary,
        true,
        egui::Modifiers::SHIFT,
    );
    let move_with_shift = pointer_moved(end_screen);
    let release_with_shift = pointer_button_with_modifiers(
        end_screen,
        egui::PointerButton::Primary,
        false,
        egui::Modifiers::SHIFT,
    );
    app.process_pointer_events(&[press_with_shift, move_with_shift], ms(6));
    assert!(matches!(
        app.pointer_gesture,
        Some(PointerGesture::ToolDrag)
    ));
    assert!(!matches!(
        app.pointer_gesture,
        Some(PointerGesture::Scroll { .. })
    ));
    app.process_pointer_events(&[release_with_shift], ms(7));
    assert!(app.pointer_gesture.is_none());
    let draft = active_ruler(&app);
    assert_eq!(draft.line.a, start_pixel);
    assert_eq!(draft.line.b, [center[0] + 20.0, center[1]]);
    assert_eq!(requested_position(&app).slice, 0);
}

#[test]
fn n10r1_start_is_not_carried_to_another_frame_and_d_e_unchanged() {
    let ctx = egui::Context::default();
    let mut app = measurement_app_series(&[2], 32, 32, [1.0, 1.0]);
    let key0 = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d.clone()], ms(0), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(2), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(3),
        &ctx,
    );
    assert_eq!(app.measurements.get(key0).len(), 1);
    // Start waiting on frame 0, then change the frame with the wheel:
    // waiting cancels and the next slice does not inherit the start point.
    app.process_early_input(&[shift_d], ms(4), &ctx);
    assert!(matches!(
        app.active_tool.expect("armed").draft,
        ToolDraft::RulerPending
    ));
    app.process_early_input(&[wheel(1.0, egui::Modifiers::NONE)], ms(5), &ctx);
    assert!(app.active_tool.is_none());
    complete_pending_directory_frame(&mut app, &ctx, ms(6));
    assert_eq!(
        app.current_frame_key(),
        Some(FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 1
        })
    );
    assert!(app.active_tool.is_none());
    assert!(app.measurements.get(key0).len() == 1);
    assert!(app
        .measurements
        .get(app.current_frame_key().unwrap())
        .is_empty());

    // D and E still create their centered tools immediately.
    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(9), &ctx);
    assert_eq!(app.active_tool.expect("cross").kind, ToolKind::CrossRuler);
    let _ = active_cross(&app);
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(10), &ctx);
    assert_eq!(app.active_tool.expect("ellipse").kind, ToolKind::Ellipse);
    let _ = active_ellipse(&app);
}
#[test]
fn n10r2_ellipse_label_parts_one_and_five_metrics() {
    let stats = EllipseStats {
        count: 5,
        mean: Some(4.0),
        min: Some(1.0),
        max: Some(7.0),
        sd: Some(2.0),
        area_mm2: 6.0 * std::f64::consts::PI,
        inside_pixels: 5,
        covered_pixels: 5,
    };
    let one = ellipse_label_parts(Some(stats), DensityMetrics::default());
    assert_eq!(one, vec!["4.0 HU".to_string()]);
    let all = DensityMetrics {
        mean: true,
        min: true,
        max: true,
        sd: true,
        area: true,
    };
    let five = ellipse_label_parts(Some(stats), all);
    assert_eq!(five.len(), 5);
    assert_eq!(ellipse_label(Some(stats), all), five.join(" · "));
    // Wrapping at metric boundaries keeps every metric intact.
    let measure = |text: &str| text.chars().count() as f64 * 7.0;
    let lines = kddv_native::label::wrap_label_parts(&five, 150.0, &measure);
    assert!(lines.len() >= 2);
    for line in &lines {
        for part in line.split(" · ") {
            assert!(five.iter().any(|metric| metric == part));
        }
    }
}

#[test]
fn n10r2_color_change_applies_to_draft_and_fixed_without_recomputing_stats() {
    let ctx = egui::Context::default();
    let mut app = measurement_app(64, 64, [1.0, 1.0]);
    let key = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(0), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(1),
        &ctx,
    );
    assert_eq!(app.measurements.get(key).len(), 1);
    let overlay_before = app.prepare_tool_overlay();
    let stats_before = overlay_before.fixed[0].ellipse_stats;
    let cache_before: Vec<_> = app.ellipse_cache.iter().map(|(k, v)| (*k, *v)).collect();
    assert_eq!(
        overlay_before.colors,
        settings::MeasurementColors::default()
    );
    assert_eq!(
        measurement_color(ToolKind::Ellipse, true, overlay_before.colors),
        MEASURE_LINE_COLOR
    );
    assert_eq!(
        measurement_color(ToolKind::Ellipse, false, overlay_before.colors),
        MEASURE_FIXED_COLOR
    );

    let black = settings::RgbColor::new(0, 0, 0);
    let white = settings::RgbColor::new(255, 255, 255);
    app.viewer_settings.colors = settings::MeasurementColors {
        line: Some(settings::RgbColor::new(255, 0, 0)),
        ruler: Some(settings::RgbColor::new(0, 255, 0)),
        ellipse: Some(black),
    };
    let overlay_black = app.prepare_tool_overlay();
    assert_eq!(overlay_black.fixed[0].ellipse_stats, stats_before);
    let cache_black: Vec<_> = app.ellipse_cache.iter().map(|(k, v)| (*k, *v)).collect();
    assert_eq!(cache_black, cache_before);
    for draft in [true, false] {
        assert_eq!(
            measurement_color(ToolKind::Ellipse, draft, overlay_black.colors),
            egui::Color32::from_rgb(0, 0, 0)
        );
        assert_eq!(
            measurement_color(ToolKind::Ruler, draft, overlay_black.colors),
            egui::Color32::from_rgb(255, 0, 0)
        );
        assert_eq!(
            measurement_color(ToolKind::CrossRuler, draft, overlay_black.colors),
            egui::Color32::from_rgb(0, 255, 0)
        );
    }
    app.viewer_settings.colors.ellipse = Some(white);
    let overlay_white = app.prepare_tool_overlay();
    assert_eq!(overlay_white.fixed[0].ellipse_stats, stats_before);
    for draft in [true, false] {
        assert_eq!(
            measurement_color(ToolKind::Ellipse, draft, overlay_white.colors),
            egui::Color32::from_rgb(255, 255, 255)
        );
    }
    // Reset returns the N09 two-tone palette without touching geometry.
    app.viewer_settings.colors = settings::MeasurementColors::default();
    let overlay_reset = app.prepare_tool_overlay();
    assert_eq!(overlay_reset.fixed[0].ellipse_stats, stats_before);
    assert_eq!(
        measurement_color(ToolKind::Ellipse, true, overlay_reset.colors),
        MEASURE_LINE_COLOR
    );
    assert_eq!(
        measurement_color(ToolKind::Ellipse, false, overlay_reset.colors),
        MEASURE_FIXED_COLOR
    );
}

#[test]
fn n10r2_f12_color_fields_validation_apply_reset_cancel_and_restart() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("n10r2-f12-colors");
    let settings_file = dir.path().join("scroll.conf");
    let mut app = measurement_app(64, 64, [1.0, 1.0]);
    app.settings_path = Some(settings_file.clone());
    let key = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(0), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(1),
        &ctx,
    );
    let stats_before = app
        .prepare_tool_overlay()
        .fixed
        .first()
        .and_then(|entry| entry.ellipse_stats)
        .expect("ellipse stats");

    let f12 = [press(egui::Key::F12, Some(egui::Key::F12))];
    let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
    let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];

    app.process_early_input(&f12, ms(2), &ctx);
    {
        let dialog = app.settings_modal.as_mut().expect("F12 open");
        assert_eq!(dialog.line_color_text, "#FFB84D");
        assert_eq!(dialog.ruler_color_text, "#FFB84D");
        assert_eq!(dialog.ellipse_color_text, "#FFB84D");
        dialog.line_color_text = "#ff0000".into();
        dialog.ruler_color_text = " 0, 255, 0 ".into();
        dialog.ellipse_color_text = "0000FF".into();
    }
    let early = app.process_early_input(&enter, ms(3), &ctx);
    assert!(early.apply_settings);
    assert!(app.try_apply_scroll_settings(ms(3)));
    assert!(app.settings_modal.is_none());
    let saved = settings::load_from(&settings_file);
    assert_eq!(
        saved.colors,
        settings::MeasurementColors {
            line: Some(settings::RgbColor::new(255, 0, 0)),
            ruler: Some(settings::RgbColor::new(0, 255, 0)),
            ellipse: Some(settings::RgbColor::new(0, 0, 255)),
        }
    );
    assert_eq!(app.viewer_settings, saved);
    let overlay = app.prepare_tool_overlay();
    assert_eq!(overlay.fixed[0].ellipse_stats, Some(stats_before));
    assert_eq!(
        measurement_color(ToolKind::Ellipse, false, overlay.colors),
        egui::Color32::from_rgb(0, 0, 255)
    );
    // A fresh dialog after restart shows normalized colors.
    let reopened = ScrollSettingsDialog::new(settings::load_from(&settings_file));
    assert_eq!(reopened.line_color_text, "#FF0000");
    assert_eq!(reopened.ruler_color_text, "#00FF00");
    assert_eq!(reopened.ellipse_color_text, "#0000FF");

    // Invalid field: the error names the field, keeps the draft editable and
    // does not apply or write anything.
    let saved_bytes = std::fs::read(&settings_file).expect("saved file");
    app.process_early_input(&f12, ms(4), &ctx);
    {
        let dialog = app.settings_modal.as_mut().expect("F12 reopen");
        dialog.ellipse_color_text = "#0000FF80".into();
        assert_eq!(dialog.parsed(), Err(ELLIPSE_COLOR_ERROR));
        assert!(dialog.parsed().unwrap_err().contains("Эллипс (E)"));
    }
    let early = app.process_early_input(&enter, ms(5), &ctx);
    assert!(early.apply_settings);
    assert!(!app.try_apply_scroll_settings(ms(5)));
    assert!(app.settings_modal.is_some());
    assert_eq!(
        app.settings_modal.as_ref().unwrap().error,
        Some(ELLIPSE_COLOR_ERROR)
    );
    assert_eq!(
        app.settings_modal.as_ref().unwrap().ellipse_color_text,
        "#0000FF80"
    );
    assert_eq!(app.viewer_settings.colors, saved.colors);
    assert_eq!(std::fs::read(&settings_file).unwrap(), saved_bytes);

    // Other fields report their own names and reject overflow / alpha / extra.
    for (field, value, expected) in [
        (ColorField::Line, "127,215,171,1", LINE_COLOR_ERROR),
        (ColorField::Ruler, "256,0,0", RULER_COLOR_ERROR),
        (ColorField::Ellipse, "#FFF", ELLIPSE_COLOR_ERROR),
    ] {
        let dialog = app.settings_modal.as_mut().unwrap();
        dialog.line_color_text = "#FF0000".into();
        dialog.ruler_color_text = "#00FF00".into();
        dialog.ellipse_color_text = "#0000FF".into();
        match field {
            ColorField::Line => dialog.line_color_text = value.into(),
            ColorField::Ruler => dialog.ruler_color_text = value.into(),
            ColorField::Ellipse => dialog.ellipse_color_text = value.into(),
        }
        assert_eq!(dialog.parsed(), Err(expected));
        let early = app.process_early_input(&enter, ms(6), &ctx);
        assert!(early.apply_settings);
        assert!(!app.try_apply_scroll_settings(ms(6)));
        assert!(app.settings_modal.is_some());
        assert_eq!(app.settings_modal.as_ref().unwrap().error, Some(expected));
    }
    // Esc cancels without changing the applied colors or file.
    let early = app.process_early_input(&esc, ms(7), &ctx);
    assert!(early.blocking);
    assert!(app.settings_modal.is_none());
    assert_eq!(app.viewer_settings.colors, saved.colors);
    assert_eq!(std::fs::read(&settings_file).unwrap(), saved_bytes);

    // Reset restores the N09 palette and empty custom colors.
    app.process_early_input(&f12, ms(8), &ctx);
    {
        let dialog = app.settings_modal.as_mut().expect("F12 reopen");
        dialog.line_color_text = "#123456".into();
        dialog.reset_defaults();
        assert_eq!(dialog.line_color_text, "#FFB84D");
        assert_eq!(dialog.ruler_color_text, "#FFB84D");
        assert_eq!(dialog.ellipse_color_text, "#FFB84D");
        assert_eq!(dialog.parsed(), Ok(ViewerSettings::default()));
    }
    let early = app.process_early_input(&enter, ms(9), &ctx);
    assert!(early.apply_settings);
    assert!(app.try_apply_scroll_settings(ms(9)));
    assert_eq!(
        settings::load_from(&settings_file).colors,
        settings::MeasurementColors::default()
    );
    let overlay = app.prepare_tool_overlay();
    assert_eq!(overlay.colors, settings::MeasurementColors::default());
    assert_eq!(
        overlay.fixed.first().and_then(|entry| entry.ellipse_stats),
        Some(stats_before)
    );
    assert_eq!(app.measurements.get(key).len(), 1);
}
#[test]
fn n10r3_f12_ellipse_speed_validation_apply_reset_cancel_and_restart() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("n10r3-f12-speed");
    let settings_file = dir.path().join("scroll.conf");
    let mut app = measurement_app(64, 64, [1.0, 1.0]);
    app.settings_path = Some(settings_file.clone());
    let f12 = [press(egui::Key::F12, Some(egui::Key::F12))];
    let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
    let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];

    app.process_early_input(&f12, ms(0), &ctx);
    {
        let dialog = app.settings_modal.as_mut().expect("F12 open");
        assert_eq!(dialog.ellipse_move_text, "1");
        assert_eq!(dialog.ellipse_resize_text, "1");
        assert_eq!(dialog.ellipse_scale_text, "10");
        dialog.ellipse_move_text = "0,5".into();
        dialog.ellipse_resize_text = "2.5".into();
        dialog.ellipse_scale_text = "25".into();
    }
    // Draft edits do not affect the viewer before confirmation.
    assert_eq!(
        app.viewer_settings.ellipse_speed,
        settings::EllipseSpeed::default()
    );
    assert!(!settings_file.exists());
    let early = app.process_early_input(&enter, ms(1), &ctx);
    assert!(early.apply_settings);
    assert!(app.try_apply_scroll_settings(ms(1)));
    assert!(app.settings_modal.is_none());
    let expected = settings::EllipseSpeed {
        move_px: 0.5,
        resize_mm: 2.5,
        scale_percent: 25.0,
    };
    assert_eq!(app.viewer_settings.ellipse_speed, expected);
    assert_eq!(settings::load_from(&settings_file).ellipse_speed, expected);
    let saved_bytes = std::fs::read(&settings_file).expect("saved config");
    let saved_text = String::from_utf8(saved_bytes.clone()).unwrap();
    assert!(saved_text.contains("ellipse_move_px=0.5\n"));
    assert!(saved_text.contains("ellipse_resize_mm=2.5\n"));
    assert!(saved_text.contains("ellipse_scale_percent=25\n"));
    // Reopened dialog after restart shows the stored values.
    let reopened = ScrollSettingsDialog::new(settings::load_from(&settings_file));
    assert_eq!(reopened.ellipse_move_text, "0.5");
    assert_eq!(reopened.ellipse_resize_text, "2.5");
    assert_eq!(reopened.ellipse_scale_text, "25");

    // Esc cancels draft edits without changing settings or the file.
    app.process_early_input(&f12, ms(2), &ctx);
    {
        let dialog = app.settings_modal.as_mut().unwrap();
        dialog.ellipse_move_text = "4".into();
        dialog.ellipse_resize_text = "3".into();
        dialog.ellipse_scale_text = "40".into();
    }
    let early = app.process_early_input(&esc, ms(3), &ctx);
    assert!(early.blocking);
    assert!(app.settings_modal.is_none());
    assert_eq!(app.viewer_settings.ellipse_speed, expected);
    assert_eq!(std::fs::read(&settings_file).unwrap(), saved_bytes);

    // Invalid values (zero, overflow, NaN, infinity, bad fraction) name the
    // field, keep the draft editable and never write the file.
    app.process_early_input(&f12, ms(4), &ctx);
    for (field, value, expected_error) in [
        (0, "0", ELLIPSE_MOVE_ERROR),
        (0, "5.1", ELLIPSE_MOVE_ERROR),
        (0, "NaN", ELLIPSE_MOVE_ERROR),
        (0, "1,2,3", ELLIPSE_MOVE_ERROR),
        (1, "0,05", ELLIPSE_RESIZE_ERROR),
        (1, "5,1", ELLIPSE_RESIZE_ERROR),
        (1, "inf", ELLIPSE_RESIZE_ERROR),
        (2, "0", ELLIPSE_SCALE_ERROR),
        (2, "51", ELLIPSE_SCALE_ERROR),
        (2, "-10", ELLIPSE_SCALE_ERROR),
    ] {
        {
            let dialog = app.settings_modal.as_mut().unwrap();
            dialog.ellipse_move_text = "0.5".into();
            dialog.ellipse_resize_text = "2.5".into();
            dialog.ellipse_scale_text = "25".into();
            match field {
                0 => dialog.ellipse_move_text = value.into(),
                1 => dialog.ellipse_resize_text = value.into(),
                _ => dialog.ellipse_scale_text = value.into(),
            }
            assert_eq!(dialog.parsed(), Err(expected_error), "{value}");
        }
        let early = app.process_early_input(&enter, ms(5), &ctx);
        assert!(early.apply_settings);
        assert!(!app.try_apply_scroll_settings(ms(5)), "{value}");
        assert!(app.settings_modal.is_some());
        assert_eq!(
            app.settings_modal.as_ref().unwrap().error,
            Some(expected_error)
        );
        assert_eq!(app.viewer_settings.ellipse_speed, expected);
        assert_eq!(std::fs::read(&settings_file).unwrap(), saved_bytes);
    }
    // Correcting the draft keeps it editable and accepts comma/dot forms.
    {
        let dialog = app.settings_modal.as_mut().unwrap();
        dialog.ellipse_move_text = "0.2".into();
        dialog.ellipse_resize_text = "3,5".into();
        dialog.ellipse_scale_text = "12".into();
        assert_eq!(
            dialog.parsed().map(|s| s.ellipse_speed),
            Ok(settings::EllipseSpeed {
                move_px: 0.2,
                resize_mm: 3.5,
                scale_percent: 12.0,
            })
        );
    }
    let early = app.process_early_input(&enter, ms(6), &ctx);
    assert!(early.apply_settings);
    assert!(app.try_apply_scroll_settings(ms(6)));
    assert_eq!(
        settings::load_from(&settings_file).ellipse_speed,
        settings::EllipseSpeed {
            move_px: 0.2,
            resize_mm: 3.5,
            scale_percent: 12.0,
        }
    );

    // Reset returns all three defaults and saves them.
    app.process_early_input(&f12, ms(7), &ctx);
    {
        let dialog = app.settings_modal.as_mut().unwrap();
        dialog.ellipse_move_text = "4,4".into();
        dialog.ellipse_resize_text = "1,1".into();
        dialog.ellipse_scale_text = "2".into();
        dialog.reset_defaults();
        assert_eq!(dialog.ellipse_move_text, "1");
        assert_eq!(dialog.ellipse_resize_text, "1");
        assert_eq!(dialog.ellipse_scale_text, "10");
        assert_eq!(dialog.parsed(), Ok(ViewerSettings::default()));
    }
    let early = app.process_early_input(&enter, ms(8), &ctx);
    assert!(early.apply_settings);
    assert!(app.try_apply_scroll_settings(ms(8)));
    assert_eq!(
        settings::load_from(&settings_file).ellipse_speed,
        settings::EllipseSpeed::default()
    );
    assert_eq!(
        app.viewer_settings.ellipse_speed,
        settings::EllipseSpeed::default()
    );
}

#[test]
fn n10r3_ellipse_speed_controls_are_independent_and_preserve_n09_defaults() {
    let ctx = egui::Context::default();
    let mut app = measurement_app(64, 64, [1.0, 2.0]);
    assert_eq!(
        app.viewer_settings.ellipse_speed,
        settings::EllipseSpeed::default()
    );
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(0), &ctx);
    let initial = active_ellipse(&app);
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(2), &ctx);
    let moved = active_ellipse(&app);
    assert!((moved.center[0] - (initial.center[0] - 1.0)).abs() < 1e-9);
    assert_eq!(moved.radii_mm, initial.radii_mm);
    let shift_l = key_event(
        egui::Key::L,
        Some(egui::Key::L),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_l.clone()], ms(3), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(4), &ctx);
    let resized = active_ellipse(&app);
    assert!((resized.radii_mm[0] - (moved.radii_mm[0] + 1.0)).abs() < 1e-9);
    assert_eq!(resized.radii_mm[1], moved.radii_mm[1]);
    assert_eq!(resized.center, moved.center);
    app.process_early_input(
        &[press(egui::Key::Equals, Some(egui::Key::Equals))],
        ms(5),
        &ctx,
    );
    app.process_early_input(&[release_key(egui::Key::Equals)], ms(6), &ctx);
    let scaled = active_ellipse(&app);
    assert!((scaled.radii_mm[0] - resized.radii_mm[0] * 1.1).abs() < 1e-9);
    assert!((scaled.radii_mm[1] - resized.radii_mm[1] * 1.1).abs() < 1e-9);

    // Independent custom speeds: center movement, one semi-axis, and
    // proportional scaling do not affect each other.
    let mut app = measurement_app(64, 64, [1.0, 2.0]);
    app.viewer_settings.ellipse_speed = settings::EllipseSpeed {
        move_px: 0.5,
        resize_mm: 0.3,
        scale_percent: 25.0,
    };
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(10), &ctx);
    let start = active_ellipse(&app);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(11), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(12), &ctx);
    let moved = active_ellipse(&app);
    assert!((moved.center[0] - (start.center[0] + 0.5)).abs() < 1e-9);
    assert_eq!(moved.radii_mm, start.radii_mm);
    app.process_early_input(&[shift_l], ms(13), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(14), &ctx);
    let resized = active_ellipse(&app);
    assert!((resized.radii_mm[0] - (moved.radii_mm[0] + 0.3)).abs() < 1e-9);
    assert_eq!(resized.radii_mm[1], moved.radii_mm[1]);
    assert_eq!(resized.center, moved.center);
    // Only the selected semi-axis changes with Shift+J/K as well.
    let shift_j = key_event(
        egui::Key::J,
        Some(egui::Key::J),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_j], ms(15), &ctx);
    app.process_early_input(&[release_key(egui::Key::J)], ms(16), &ctx);
    let taller = active_ellipse(&app);
    assert!((taller.radii_mm[1] - (resized.radii_mm[1] + 0.3)).abs() < 1e-9);
    assert_eq!(taller.radii_mm[0], resized.radii_mm[0]);
    // +/- with 25% multiplies both semi-axes by 1.25 and reverses away from
    // bounds, preserving proportions.
    let ratio = taller.radii_mm[0] / taller.radii_mm[1];
    app.process_early_input(
        &[press(egui::Key::Equals, Some(egui::Key::Equals))],
        ms(17),
        &ctx,
    );
    app.process_early_input(&[release_key(egui::Key::Equals)], ms(18), &ctx);
    let plus = active_ellipse(&app);
    assert!((plus.radii_mm[0] - taller.radii_mm[0] * 1.25).abs() < 1e-9);
    assert!((plus.radii_mm[1] - taller.radii_mm[1] * 1.25).abs() < 1e-9);
    assert!((plus.radii_mm[0] / plus.radii_mm[1] - ratio).abs() < 1e-9);
    app.process_early_input(
        &[press(egui::Key::Minus, Some(egui::Key::Minus))],
        ms(19),
        &ctx,
    );
    app.process_early_input(&[release_key(egui::Key::Minus)], ms(20), &ctx);
    let minus = active_ellipse(&app);
    assert!((minus.radii_mm[0] - taller.radii_mm[0]).abs() < 1e-9);
    assert!((minus.radii_mm[1] - taller.radii_mm[1]).abs() < 1e-9);
    assert_eq!(minus.center, taller.center);
}

#[test]
fn n10r3_ten_fractional_steps_hold_with_a_limits_and_restart_values() {
    let ctx = egui::Context::default();
    let mut app = measurement_app(64, 64, [1.0, 2.0]);
    app.viewer_settings.ellipse_speed = settings::EllipseSpeed {
        move_px: 0.1,
        resize_mm: 0.1,
        scale_percent: 10.0,
    };
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(0), &ctx);
    let start = active_ellipse(&app);
    for step in 0..10 {
        let press_at = ms(1 + step * 2);
        let release_at = ms(2 + step * 2);
        app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], press_at, &ctx);
        app.process_early_input(&[release_key(egui::Key::H)], release_at, &ctx);
        if step == 0 {
            let after_one = active_ellipse(&app);
            assert!((after_one.center[0] - (start.center[0] - 0.1)).abs() < 1e-9);
            assert!(after_one.center[0].fract() != 0.0);
        }
    }
    let moved = active_ellipse(&app);
    assert!((moved.center[0] - (start.center[0] - 1.0)).abs() < 1e-9);

    // Hold with A repeats the configured fractional step without rounding.
    let before_hold = moved.center[0];
    app.process_early_input(
        &[
            press(egui::Key::A, Some(egui::Key::A)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(30),
        &ctx,
    );
    assert!((active_ellipse(&app).center[0] - (before_hold + 0.1)).abs() < 1e-9);
    assert!(app.gestures.accelerated());
    let due = app
        .auto_scroll_step(ms(31))
        .expect("ellipse repeat scheduled");
    assert!(due > Duration::ZERO);
    app.auto_scroll_step(ms(31) + due);
    assert!((active_ellipse(&app).center[0] - (before_hold + 0.2)).abs() < 1e-9);
    app.process_early_input(
        &[release_key(egui::Key::L), release_key(egui::Key::A)],
        ms(32),
        &ctx,
    );
    assert!(!app.gestures.is_active());

    // Moving to the edge clamps the center without leaving the image.
    for step in 0..200 {
        let at = ms(40 + step * 2);
        app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], at, &ctx);
        app.process_early_input(&[release_key(egui::Key::L)], ms(41 + step * 2), &ctx);
    }
    let edge = active_ellipse(&app);
    let rx_px = edge.radii_mm[0] / 2.0;
    assert!(edge.center[0] <= 64.0 - 0.5 - rx_px + 1e-9);
    assert!(edge.center[0] + rx_px <= 64.0 - 0.5 + 1e-9);

    // Shrinking reaches the minimum semi-axis instead of collapsing.
    app.viewer_settings.ellipse_speed.scale_percent = 50.0;
    for step in 0..20 {
        let at = ms(500 + step * 2);
        app.process_early_input(&[press(egui::Key::Minus, Some(egui::Key::Minus))], at, &ctx);
        app.process_early_input(&[release_key(egui::Key::Minus)], ms(501 + step * 2), &ctx);
    }
    let smallest = active_ellipse(&app);
    assert!(
        smallest.radii_mm[0] >= measure::ELLIPSE_MIN_RADIUS_MM - 1e-9,
        "{:?}",
        smallest.radii_mm
    );
    assert!(smallest.radii_mm[0] > 0.0 && smallest.radii_mm[1] > 0.0);
}

#[test]
fn n11d_space_keeps_shift_d_priority_in_waiting_and_started_ruler() {
    let ctx = egui::Context::default();
    let mut app = measurement_app(64, 64, [1.0, 1.0]);
    let fit = Camera::fit(64.0, 64.0);
    assert!(app.zoom_camera(1, 3));
    assert!(app.pan_camera(1, 1, 2));
    let moved = app.camera();
    assert_ne!(moved, fit);

    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d], ms(0), &ctx);
    assert!(matches!(
        app.active_tool.expect("armed").draft,
        ToolDraft::RulerPending
    ));
    let space = [press(egui::Key::Space, Some(egui::Key::Space))];
    app.process_early_input(&space, ms(1), &ctx);
    assert!(
        matches!(
            app.active_tool.expect("still armed").draft,
            ToolDraft::RulerPending
        ),
        "Space while waiting for the first point must not create a line"
    );
    assert_eq!(app.camera(), moved);
    assert!(app.measurements.is_empty());

    // Once the line exists Space switches its active end, not the camera.
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(2), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(3), &ctx);
    let draft_before = active_ruler(&app);
    assert_eq!(draft_before.active_end, 1);
    assert_eq!(app.camera(), moved);
    app.process_early_input(&space, ms(4), &ctx);
    let draft_after = active_ruler(&app);
    assert_eq!(draft_after.active_end, 0);
    assert_eq!(draft_after.line, draft_before.line);
    assert_eq!(app.camera(), moved);
    assert!(app.measurements.is_empty());
}

fn masked_test_image(
    columns: usize,
    rows: usize,
    spacing: [f64; 2],
    invalid: impl Fn(usize, usize) -> bool,
) -> kddv_native::frame::Image {
    let mut hu = Vec::with_capacity(columns * rows);
    let mut valid = Vec::with_capacity(columns * rows);
    for row in 0..rows {
        for column in 0..columns {
            if invalid(column, row) {
                hu.push(0.0);
                valid.push(false);
            } else {
                hu.push(if (column + row) % 2 == 0 {
                    0.0
                } else {
                    -1000.0
                });
                valid.push(true);
            }
        }
    }
    let mask =
        kddv_native::frame::CoverageMask::from_validity(columns * rows, |index| valid[index])
            .expect("mask");
    kddv_native::frame::Image::new(columns, rows, spacing, hu)
        .expect("image")
        .with_coverage(mask)
        .expect("valid mask")
}

fn replace_shown_test_image(
    app: &mut KddvApp,
    ctx: &egui::Context,
    image: kddv_native::frame::Image,
) {
    let frame = FrameState::from_image(image);
    let texture = ctx.load_texture(
        "masked-test-frame",
        gray_image(&frame),
        egui::TextureOptions::LINEAR,
    );
    let ViewState::Directory(directory) = &mut app.state else {
        panic!("directory expected");
    };
    directory.shown = Some(LoadedView { frame, texture });
}

#[test]
fn n11i0_ellipse_label_marks_partial_and_empty_masked_coverage() {
    let partial = EllipseStats {
        count: 3,
        mean: Some(-333.3333333333333),
        min: Some(-1000.0),
        max: Some(0.0),
        sd: Some(471.4045207910317),
        area_mm2: std::f64::consts::PI,
        inside_pixels: 5,
        covered_pixels: 3,
    };
    let metrics = DensityMetrics {
        mean: true,
        min: true,
        max: true,
        sd: true,
        area: true,
    };
    let parts = ellipse_label_parts(Some(partial), metrics);
    assert!(parts
        .iter()
        .any(|part| part.contains("частичное покрытие 3/5")));
    let label = ellipse_label(Some(partial), metrics);
    assert!(label.contains("площадь 3.1 мм²"), "{label}");
    assert_eq!(
        ellipse_label_parts(Some(partial), DensityMetrics::default()),
        vec![
            "-333.3 HU".to_string(),
            "частичное покрытие 3/5".to_string()
        ]
    );
    let empty = EllipseStats {
        count: 0,
        mean: None,
        min: None,
        max: None,
        sd: None,
        area_mm2: std::f64::consts::PI * 0.16,
        inside_pixels: 1,
        covered_pixels: 0,
    };
    let default_label = ellipse_label(Some(empty), DensityMetrics::default());
    assert_eq!(default_label, "— · нет покрытия");
    assert!(!default_label.contains("HU"));
    let area_label = ellipse_label(Some(empty), metrics);
    assert!(area_label.contains("нет покрытия"), "{area_label}");
    assert!(area_label.contains("площадь 0.5 мм²"), "{area_label}");
    assert!(!area_label.contains("HU"), "{area_label}");
}

#[test]
fn n11i0_empty_coverage_blocks_starting_measurements() {
    let ctx = egui::Context::default();
    let mut app = measurement_app(32, 32, [1.0, 1.0]);
    let empty = masked_test_image(32, 32, [1.0, 1.0], |_, _| true);
    replace_shown_test_image(&mut app, &ctx, empty);
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(0), &ctx);
    assert!(app.active_tool.is_none());
    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(1), &ctx);
    assert!(app.active_tool.is_none());
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d], ms(2), &ctx);
    assert!(matches!(
        app.active_tool.expect("armed").draft,
        ToolDraft::RulerPending
    ));
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(3), &ctx);
    assert!(matches!(
        app.active_tool.expect("still armed").draft,
        ToolDraft::RulerPending
    ));
    assert!(app.measurements.is_empty());
    let geometry = app.view_geometry.expect("geometry");
    let center = app
        .visible_image_center_pixel([1.0, 1.0], geometry)
        .expect("center");
    assert!(!app.start_ruler_pointer(center));
    assert!(matches!(
        app.active_tool.expect("still armed").draft,
        ToolDraft::RulerPending
    ));

    let partial_image = masked_test_image(32, 32, [1.0, 1.0], |column, row| {
        (17..=19).contains(&column) && row == 15
    });
    replace_shown_test_image(&mut app, &ctx, partial_image);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(4),
        &ctx,
    );
    assert!(app.active_tool.is_none());
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(5), &ctx);
    assert_eq!(app.active_tool.expect("ellipse").kind, ToolKind::Ellipse);
    let ellipse = active_ellipse(&app);
    let overlay = app.prepare_tool_overlay();
    let stats = overlay.draft.expect("draft").ellipse_stats.expect("stats");
    assert!(stats.covered_pixels > 0, "{stats:?}");
    assert!(stats.is_partial_coverage(), "{stats:?}");
    assert_eq!(stats.area_mm2.to_bits(), ellipse.area_mm2().to_bits());
    let label = ellipse_label(Some(stats), app.viewer_settings.density);
    assert!(label.contains("частичное покрытие"), "{label}");
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(6),
        &ctx,
    );
    assert!(app.active_tool.is_none());
    let key = app.current_frame_key().expect("frame key");
    assert_eq!(app.measurements.get(key).len(), 1);
}

#[test]
fn n11i0_ellipse_stats_cache_updates_when_frame_changes_to_masked() {
    let ctx = egui::Context::default();
    let mut app = measurement_app_series(&[2], 32, 32, [1.0, 1.0]);
    let key0 = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    let key1 = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 1,
    };
    let ellipse = EllipseMeasurement::new([10.0, 10.0], [2.0, 2.0]).expect("ellipse");
    assert!(app.measurements.push(key0, Measurement::Ellipse(ellipse)));
    assert!(app.measurements.push(key1, Measurement::Ellipse(ellipse)));
    let stats0 = app.prepare_tool_overlay().fixed[0]
        .ellipse_stats
        .expect("stats0");
    assert!(stats0.count > 0);
    assert!(!stats0.is_partial_coverage());
    assert_eq!(stats0.covered_pixels, stats0.inside_pixels);

    app.process_early_input(&[wheel(1.0, egui::Modifiers::NONE)], ms(1), &ctx);
    let masked = masked_test_image(32, 32, [1.0, 1.0], |column, row| {
        (9..=12).contains(&column) && (8..=11).contains(&row) && (column + row) % 2 == 0
    });
    complete_pending_directory_frame_with(&mut app, &ctx, ms(2), masked);
    assert_eq!(app.current_frame_key(), Some(key1));
    let stats1 = app.prepare_tool_overlay().fixed[0]
        .ellipse_stats
        .expect("stats1");
    assert_ne!(stats1, stats0);
    assert!(stats1.is_partial_coverage());
    assert!(stats1.covered_pixels < stats1.inside_pixels);
    assert!(stats1.count < stats0.count);

    app.process_early_input(&[wheel(-1.0, egui::Modifiers::NONE)], ms(3), &ctx);
    complete_pending_directory_frame(&mut app, &ctx, ms(4));
    assert_eq!(app.current_frame_key(), Some(key0));
    let stats0_again = app.prepare_tool_overlay().fixed[0]
        .ellipse_stats
        .expect("stats0 again");
    assert_eq!(stats0_again, stats0);
}

#[test]
fn n17b_cobb_mouse_two_drags_edits_commits_deletes_and_exits() {
    let ctx = egui::Context::default();
    let mut app = measurement_app(64, 64, [0.8, 0.6]);
    let key = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    let slice_before = requested_position(&app).slice;
    app.process_early_input(&[press(egui::Key::B, Some(egui::Key::B))], ms(0), &ctx);
    assert_eq!(
        app.active_tool.as_ref().map(|tool| (tool.kind, tool.key)),
        Some((ToolKind::CobbAngle, key))
    );
    assert!(active_cobb(&app).is_empty());

    let drag = |app: &mut KddvApp, from: [f64; 2], to: [f64; 2], at: u64| {
        let geometry = app.view_geometry.expect("geometry");
        let from = app.pixel_screen_pos(from, geometry).expect("from screen");
        let to = app.pixel_screen_pos(to, geometry).expect("to screen");
        app.process_pointer_events(
            &[
                pointer_moved(from),
                pointer_button(from, egui::PointerButton::Primary, true),
                pointer_moved(to),
                pointer_button(to, egui::PointerButton::Primary, false),
            ],
            ms(at),
        );
    };
    drag(&mut app, [8.0, 10.0], [48.0, 10.0], 1);
    let draft = active_cobb(&app);
    assert!(draft.lines[0].is_some());
    assert!(draft.lines[1].is_none());
    let line0 = draft.lines[0].expect("first line");
    assert!((line0.a[0] - 8.0).abs() < 1e-3, "{:?}", line0.a);
    assert!((line0.a[1] - 10.0).abs() < 1e-3, "{:?}", line0.a);
    assert!((line0.b[0] - 48.0).abs() < 1e-3, "{:?}", line0.b);
    assert!((line0.b[1] - 10.0).abs() < 1e-3, "{:?}", line0.b);

    // The second line is drawn in the opposite direction on another plate.
    drag(&mut app, [40.0, 50.0], [40.0, 22.0], 2);
    let draft = active_cobb(&app);
    assert!(draft.both_lines());
    let spacing = [0.8, 0.6];
    let measurement = draft.measurement().expect("two lines");
    let angle = measurement.angle_deg(spacing).expect("angle");
    assert!((angle - 90.0).abs() < 1e-3, "angle {angle}");
    let label = cobb_angle_label(&measurement, spacing).expect("label");
    assert_eq!(label, format!("{:.1}°", angle));
    let overlay = app.prepare_tool_overlay();
    let overlay_draft = overlay.draft.expect("draft overlay");
    assert_eq!(overlay_draft.kind, ToolKind::CobbAngle);
    assert!(overlay_draft.ellipse_stats.is_none());

    // Drag an existing endpoint of either line; all four ends are selectable.
    let geometry = app.view_geometry.expect("geometry");
    let current_a = draft.lines[0].expect("line 0").a;
    let endpoint = app
        .pixel_screen_pos(current_a, geometry)
        .expect("endpoint screen");
    let target = app
        .pixel_screen_pos([4.0, 20.0], geometry)
        .expect("target screen");
    app.process_pointer_events(
        &[
            pointer_moved(endpoint),
            pointer_button(endpoint, egui::PointerButton::Primary, true),
            pointer_moved(target),
            pointer_button(target, egui::PointerButton::Primary, false),
        ],
        ms(3),
    );
    let draft = active_cobb(&app);
    let edited = draft.lines[0].expect("line 0").a;
    assert!((edited[0] - 4.0).abs() < 1e-3, "{edited:?}");
    assert!((edited[1] - 20.0).abs() < 1e-3, "{edited:?}");

    app.process_early_input(
        &[press(egui::Key::Space, Some(egui::Key::Space))],
        ms(4),
        &ctx,
    );
    let draft = active_cobb(&app);
    assert_eq!((draft.active_line, draft.active_end), (0, 1));
    let before_b = draft.lines[0].expect("line 0").b;
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(5), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(6), &ctx);
    let moved_b = active_cobb(&app).lines[0].expect("line 0").b;
    assert!((moved_b[0] - before_b[0]).abs() < 1e-9);
    assert!((moved_b[1] - (before_b[1] - 1.0)).abs() < 1e-9);

    app.process_early_input(
        &[press(egui::Key::Space, Some(egui::Key::Space))],
        ms(7),
        &ctx,
    );
    let draft = active_cobb(&app);
    assert_eq!((draft.active_line, draft.active_end), (1, 0));
    let before_a1 = draft.lines[1].expect("line 1").a;
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(8), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(9), &ctx);
    let moved_a1 = active_cobb(&app).lines[1].expect("line 1").a;
    assert!((moved_a1[0] - (before_a1[0] - 1.0)).abs() < 1e-9);
    assert!((moved_a1[1] - before_a1[1]).abs() < 1e-9);

    let latest = active_cobb(&app).measurement().expect("latest angle");
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(10),
        &ctx,
    );
    assert!(app.active_tool.is_none());
    assert_eq!(app.measurements.get(key).len(), 1);
    assert_eq!(app.measurements.get(key)[0], Measurement::CobbAngle(latest));
    let overlay = app.prepare_tool_overlay();
    assert!(overlay.draft.is_none());
    assert_eq!(overlay.fixed.len(), 1);
    assert_eq!(overlay.fixed[0].measurement, Measurement::CobbAngle(latest));
    assert_eq!(requested_position(&app).slice, slice_before);

    app.process_early_input(
        &[press(egui::Key::Delete, Some(egui::Key::Delete))],
        ms(11),
        &ctx,
    );
    assert!(app.measurements.get(key).is_empty());

    // Repeating B and Esc both leave the mode without creating a measurement.
    app.process_early_input(&[press(egui::Key::B, Some(egui::Key::B))], ms(12), &ctx);
    assert_eq!(
        app.active_tool.as_ref().map(|tool| tool.kind),
        Some(ToolKind::CobbAngle)
    );
    app.process_early_input(&[press(egui::Key::B, Some(egui::Key::B))], ms(13), &ctx);
    assert!(app.active_tool.is_none());
    app.process_early_input(&[press(egui::Key::B, Some(egui::Key::B))], ms(14), &ctx);
    assert!(app.active_tool.is_some());
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(15),
        &ctx,
    );
    assert!(app.active_tool.is_none());
    assert!(app.measurements.is_empty());
    assert!(matches!(app.state, ViewState::Directory(_)));
}

#[test]
fn n17b_cobb_keyboard_blocks_uncovered_and_isolates_frame_and_series() {
    let ctx = egui::Context::default();
    let mut app = measurement_app_series(&[2], 64, 64, [0.8, 0.6]);
    let key0 = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    let geometry = app.view_geometry.expect("geometry");
    let spacing = [0.8, 0.6];
    let center = app
        .visible_image_center_pixel(spacing, geometry)
        .expect("visible centre");
    app.process_early_input(&[press(egui::Key::B, Some(egui::Key::B))], ms(0), &ctx);
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(2), &ctx);
    let draft = active_cobb(&app);
    let line0 = draft.lines[0].expect("first line");
    assert_eq!(line0.a, center);
    assert_eq!(line0.b, [center[0] - 1.0, center[1]]);
    assert!(draft.lines[1].is_none());

    // Space reaches the missing second line; J starts and moves its active end.
    app.process_early_input(
        &[press(egui::Key::Space, Some(egui::Key::Space))],
        ms(3),
        &ctx,
    );
    let draft = active_cobb(&app);
    assert_eq!((draft.active_line, draft.active_end), (1, 0));
    app.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(4), &ctx);
    app.process_early_input(&[release_key(egui::Key::J)], ms(5), &ctx);
    let draft = active_cobb(&app);
    let line1 = draft.lines[1].expect("second line");
    assert_eq!(line1.a, [center[0], center[1] + 1.0]);
    assert_eq!(line1.b, center);
    let measurement = draft.measurement().expect("two lines");
    assert!((measurement.angle_deg(spacing).expect("angle") - 90.0).abs() < 1e-9);
    assert_eq!(
        cobb_angle_label(&measurement, spacing).as_deref(),
        Some("90.0°")
    );
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(6),
        &ctx,
    );
    assert!(app.active_tool.is_none());
    assert_eq!(
        app.measurements.get(key0),
        &[Measurement::CobbAngle(measurement)]
    );

    // Switching the shown slice cancels a draft and keeps the fixed Cobb only
    // on its own frame; returning restores the fixed overlay.
    app.process_early_input(&[press(egui::Key::B, Some(egui::Key::B))], ms(7), &ctx);
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(8), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(9), &ctx);
    assert!(app.active_tool.is_some());
    app.process_early_input(&[wheel(1.0, egui::Modifiers::NONE)], ms(10), &ctx);
    complete_pending_directory_frame(&mut app, &ctx, ms(11));
    let key1 = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 1,
    };
    assert_eq!(app.current_frame_key(), Some(key1));
    assert!(app.active_tool.is_none());
    assert!(app.measurements.get(key1).is_empty());
    assert!(app.prepare_tool_overlay().fixed.is_empty());
    app.process_early_input(&[wheel(-1.0, egui::Modifiers::NONE)], ms(12), &ctx);
    complete_pending_directory_frame(&mut app, &ctx, ms(13));
    assert_eq!(app.current_frame_key(), Some(key0));
    assert_eq!(app.measurements.get(key0).len(), 1);
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);

    // Series switch never copies a Cobb measurement to another series.
    let mut multi = measurement_app_series(&[2, 2], 32, 32, [1.0, 1.0]);
    let series0 = multi.current_frame_key().expect("series 0 key");
    let series_measurement =
        CobbAngleMeasurement::from_points([4.0, 4.0], [14.0, 4.0], [4.0, 8.0], [14.0, 18.0])
            .expect("cobb");
    assert!(multi
        .measurements
        .push(series0, Measurement::CobbAngle(series_measurement)));
    let shift_period = key_event(
        egui::Key::Period,
        Some(egui::Key::Period),
        true,
        egui::Modifiers::SHIFT,
    );
    multi.process_early_input(&[shift_period], ms(14), &ctx);
    complete_pending_directory_frame(&mut multi, &ctx, ms(15));
    let series1 = FrameKey::Series {
        generation: 0,
        series: 1,
        slice: 0,
    };
    assert_eq!(multi.current_frame_key(), Some(series1));
    assert!(multi.measurements.get(series1).is_empty());
    assert!(multi.prepare_tool_overlay().fixed.is_empty());

    // Empty and partial coverage block points outside the valid mask.
    let mut masked = measurement_app(32, 32, [1.0, 1.0]);
    let empty = masked_test_image(32, 32, [1.0, 1.0], |_, _| true);
    replace_shown_test_image(&mut masked, &ctx, empty);
    masked.process_early_input(&[press(egui::Key::B, Some(egui::Key::B))], ms(16), &ctx);
    let geometry = masked.view_geometry.expect("geometry");
    let center = masked
        .visible_image_center_pixel([1.0, 1.0], geometry)
        .expect("centre");
    masked.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(17), &ctx);
    masked.process_early_input(&[release_key(egui::Key::H)], ms(18), &ctx);
    assert!(active_cobb(&masked).is_empty());
    assert!(!masked.start_cobb_pointer(center));
    assert!(active_cobb(&masked).is_empty());

    let partial = masked_test_image(32, 32, [1.0, 1.0], |column, row| {
        !((15..=17).contains(&column) && row == 15)
    });
    replace_shown_test_image(&mut masked, &ctx, partial);
    let geometry = masked.view_geometry.expect("geometry");
    let covered = [16.0, 15.0];
    let uncovered = [10.0, 10.0];
    assert!(!masked.start_cobb_pointer(uncovered));
    assert!(active_cobb(&masked).is_empty());
    let covered_screen = masked.pixel_screen_pos(covered, geometry).expect("covered");
    let uncovered_screen = masked
        .pixel_screen_pos(uncovered, geometry)
        .expect("uncovered");
    masked.process_pointer_events(
        &[
            pointer_button(covered_screen, egui::PointerButton::Primary, true),
            pointer_moved(uncovered_screen),
            pointer_button(uncovered_screen, egui::PointerButton::Primary, false),
        ],
        ms(19),
    );
    assert!(active_cobb(&masked).is_empty());
}

#[test]
fn n17b_cobb_label_stays_inside_edge_without_covering_endpoints() {
    let panel = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0));
    for bounds in [
        egui::Rect::from_min_max(egui::pos2(360.0, 10.0), egui::pos2(395.0, 25.0)),
        egui::Rect::from_min_max(egui::pos2(360.0, 270.0), egui::pos2(395.0, 290.0)),
        egui::Rect::from_min_max(egui::pos2(5.0, 10.0), egui::pos2(40.0, 25.0)),
        egui::Rect::from_min_max(egui::pos2(5.0, 270.0), egui::pos2(40.0, 290.0)),
    ] {
        let rect = cobb_label_rect(bounds, panel, 70.0, 24.0).expect("label rect");
        assert!(rect.min.x >= panel.min.x && rect.max.x <= panel.max.x);
        assert!(rect.min.y >= panel.min.y && rect.max.y <= panel.max.y);
        assert!(!rect.intersects(bounds), "{rect:?} overlaps {bounds:?}");
    }
}
