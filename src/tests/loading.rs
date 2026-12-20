//! Loading-related binary tests.

use super::common::*;
use crate::*;

#[test]
fn loading_mark_only_appears_while_waiting_for_first_frame() {
    use kddv_native::series::{Catalog, FrameRef, Series};

    let mut visual = Some(LoadingVisual::new(0.0));
    assert!(active_loader(&ViewState::Loading, &mut visual).is_some());
    assert!(active_loader(&ViewState::Picker, &mut visual).is_none());
    assert!(visual.is_none());
    let mut visual = Some(LoadingVisual::new(0.0));
    let error = ViewState::Error {
        message: LoadError::Io.message(),
        skipped: None,
        sources_total: 0,
        sources_failed: 0,
    };
    assert!(active_loader(&error, &mut visual).is_none());

    let catalog = Catalog {
        series: vec![Series {
            study_instance_uid: "study.1".into(),
            series_instance_uid: "series.1".into(),
            series_number: None,
            frames: (0..2)
                .map(|i| FrameRef::file(format!("frame-{i}.dcm"), format!("sop.{i}"), f64::from(i)))
                .collect(),
            ..Series::default()
        }],
        skipped: 0,
        sources_total: 1,
        sources_failed: 0,
    };
    let image = kddv_native::frame::Image::new(1, 1, [1.0, 1.0], vec![0.0]).unwrap();
    for result in [Ok(image), Err(LoadError::Corrupt)] {
        let mut visual = Some(LoadingVisual::new(0.0));
        let mut state = ViewState::Directory(DirectoryView {
            workspace: Workspace::from_session(Session::new(catalog.clone())),
            shown: None,
            other_views: [None, None, None],
            skipped: 0,
            sources_total: 1,
            sources_failed: 0,
        });
        assert!(active_loader(&state, &mut visual).is_some());
        let ViewState::Directory(directory) = &mut state else {
            unreachable!()
        };
        let request = directory
            .session_mut()
            .sync()
            .expect("initial decode request");
        let outcome = directory.session_mut().handle_response(
            DecodeResponse {
                generation: request.generation,
                id: request.id,
                result,
            },
            8192,
        );
        assert!(!matches!(outcome, ResponseOutcome::Stale));
        assert!(active_loader(&state, &mut visual).is_none());

        // J clears a decode error before the next response. Neither path
        // should restart the study loader or its repaint timer.
        let ViewState::Directory(directory) = &mut state else {
            unreachable!()
        };
        assert!(directory.session_mut().navigate_slice(1));
        assert!(directory.session_mut().sync().is_some());
        assert!(directory.session().error_message().is_none());
        assert!(active_loader(&state, &mut visual).is_none());
    }
}

#[test]
fn slice_drag_threshold_and_remainder_match_ohif_example() {
    assert_eq!(slice_drag_threshold(640.0, 64), 10.0);
    assert_eq!(slice_drag_threshold(640.0, 4), 80.0);
    assert_eq!(slice_drag_threshold(10.0, 4), 2.0);
    assert_eq!(slice_drag_threshold(0.0, 4), 2.0);
    assert_eq!(slice_drag_threshold(f64::NAN, 4), 2.0);
    assert_eq!(accumulate_slice_drag(0.0, 12.0, 10.0), (1, 2.0));
    assert_eq!(accumulate_slice_drag(-8.0, -3.0, 10.0), (-1, -1.0));
    assert_eq!(accumulate_slice_drag(0.0, -12.0, 10.0), (-1, -2.0));

    let mut app = directory_app(64);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    set_view_area_height(&mut app, 640.0);
    let start = drag_start(&app);
    let camera_before = app.camera();
    app.process_pointer_events(
        &[pointer_button(start, egui::PointerButton::Primary, true)],
        ms(0),
    );
    assert!(matches!(
        app.pointer_gesture,
        Some(PointerGesture::Scroll { .. })
    ));
    // +6, +6: one step and remainder 2; +18 adds two steps.
    app.process_pointer_events(&[pointer_moved(egui::pos2(start.x, start.y - 6.0))], ms(1));
    assert_eq!(requested_position(&app).slice, 0);
    assert!(matches!(
        app.pointer_gesture,
        Some(PointerGesture::Scroll { remainder, .. }) if close(remainder, 6.0)
    ));
    app.process_pointer_events(&[pointer_moved(egui::pos2(start.x, start.y - 12.0))], ms(2));
    assert_eq!(requested_position(&app).slice, 1);
    assert!(matches!(
        app.pointer_gesture,
        Some(PointerGesture::Scroll { remainder, .. }) if close(remainder, 2.0)
    ));
    app.process_pointer_events(&[pointer_moved(egui::pos2(start.x, start.y - 30.0))], ms(3));
    assert_eq!(requested_position(&app).slice, 3);
    assert!(matches!(
        app.pointer_gesture,
        Some(PointerGesture::Scroll { remainder, .. }) if close(remainder, 0.0)
    ));
    app.process_pointer_events(
        &[
            pointer_moved(egui::pos2(start.x, start.y - 30.0)),
            pointer_button(
                egui::pos2(start.x, start.y - 30.0),
                egui::PointerButton::Primary,
                false,
            ),
        ],
        ms(4),
    );
    assert!(app.pointer_gesture.is_none());
    assert_eq!(app.camera(), camera_before);
    // Dragging is not a keyboard hold and is not reported by scroll trace.
    assert!(!app.gestures.is_active());
    app.reset_scroll_abort(ms(5));
    assert!(app.scroll_trace.flush().is_empty());
}

#[test]
fn slice_drag_path_splitting_and_reversal_use_one_request_per_frame() {
    let mut app = directory_app(64);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    set_view_area_height(&mut app, 640.0);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(10));
    }
    let start = drag_start(&app);
    let mut events = vec![pointer_button(start, egui::PointerButton::Primary, true)];
    // The same 100-point path split into many small events (threshold 10).
    for step in 1..=40 {
        events.push(pointer_moved(egui::pos2(
            start.x,
            start.y - f32::from(step as u16) * 2.5,
        )));
    }
    events.push(pointer_button(
        egui::pos2(start.x, start.y - 100.0),
        egui::PointerButton::Primary,
        false,
    ));
    app.process_pointer_events(&events, ms(0));
    assert_eq!(requested_position(&app).slice, 20);
    assert!(app.pointer_gesture.is_none());
    let first_id = match &app.state {
        ViewState::Directory(directory) => directory
            .session()
            .outstanding_id()
            .expect("one final request submitted"),
        _ => panic!("not in directory"),
    };
    assert_eq!(first_id, 1, "all drag events coalesce into one request");

    // Reversing within one drag subtracts the unused remainder first.
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(-5));
    }
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(start.x, start.y - 6.0)),
            pointer_button(
                egui::pos2(start.x, start.y - 6.0),
                egui::PointerButton::Primary,
                false,
            ),
        ],
        ms(1),
    );
    assert_eq!(requested_position(&app).slice, 15);
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(start.x, start.y + 6.0)),
            pointer_moved(egui::pos2(start.x, start.y + 12.0)),
            pointer_button(
                egui::pos2(start.x, start.y + 12.0),
                egui::PointerButton::Primary,
                false,
            ),
        ],
        ms(2),
    );
    // The +6 remainder from the previous frame does not leak across a
    // new press; -12 gives one backward step and remainder -2.
    assert_eq!(requested_position(&app).slice, 14);
}

#[test]
fn slice_drag_bounds_keep_no_debt_and_reverse_after_one_threshold() {
    let mut app = directory_app(10);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    // 10 slices, height 200 -> max(2, 200/10) = 20 points per slice.
    set_view_area_height(&mut app, 200.0);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(100));
    }
    assert_eq!(requested_position(&app).slice, 9);
    let start = drag_start(&app);

    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(start.x, start.y - 6.0)),
            pointer_moved(egui::pos2(start.x, start.y - 12.0)),
            pointer_moved(egui::pos2(start.x, start.y - 27.0)),
        ],
        ms(0),
    );
    assert_eq!(requested_position(&app).slice, 9);
    assert!(matches!(
        app.pointer_gesture,
        Some(PointerGesture::Scroll { remainder, .. }) if close(remainder, 0.0)
    ));
    // Reversing after dragging beyond the last slice takes one threshold.
    app.process_pointer_events(&[pointer_moved(egui::pos2(start.x, start.y - 7.0))], ms(1));
    assert_eq!(requested_position(&app).slice, 8);
    app.process_pointer_events(
        &[
            pointer_moved(egui::pos2(start.x, start.y - 7.0)),
            pointer_button(
                egui::pos2(start.x, start.y - 7.0),
                egui::PointerButton::Primary,
                false,
            ),
        ],
        ms(2),
    );

    // At the first slice outward movement also accumulates no debt.
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(-100));
    }
    assert_eq!(requested_position(&app).slice, 0);
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(start.x, start.y + 6.0)),
            pointer_moved(egui::pos2(start.x, start.y + 27.0)),
            pointer_moved(egui::pos2(start.x, start.y + 7.0)),
        ],
        ms(3),
    );
    assert_eq!(requested_position(&app).slice, 1);
    let _ = start;
}

#[test]
fn slice_drag_minimum_step_single_slice_and_single_file() {
    let mut app = directory_app_with_series(&[4, 1]);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    // Height 4 with 4 slices -> raw 0.5, clamped to the 2-point minimum.
    set_view_area_height(&mut app, 4.0);
    let start = drag_start(&app);
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(start.x, start.y - 1.5)),
        ],
        ms(0),
    );
    assert_eq!(requested_position(&app).slice, 0);
    app.process_pointer_events(
        &[
            pointer_moved(egui::pos2(start.x, start.y - 2.0)),
            pointer_button(
                egui::pos2(start.x, start.y - 2.0),
                egui::PointerButton::Primary,
                false,
            ),
        ],
        ms(1),
    );
    assert_eq!(requested_position(&app).slice, 1);

    // A one-slice series never moves and submits no request.
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_series(1));
    }
    assert_eq!(requested_position(&app).slice, 0);
    let mut one_slice = directory_app_with_series(&[1]);
    install_viewer_geometry(&mut one_slice, 300.0, 400.0);
    set_view_area_height(&mut one_slice, 640.0);
    let start = drag_start(&one_slice);
    one_slice.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(start.x, start.y - 200.0)),
            pointer_button(
                egui::pos2(start.x, start.y - 200.0),
                egui::PointerButton::Primary,
                false,
            ),
        ],
        ms(0),
    );
    assert_eq!(requested_position(&one_slice).slice, 0);
    let outstanding = match &one_slice.state {
        ViewState::Directory(directory) => directory.session().outstanding_id(),
        _ => panic!("not in directory"),
    };
    assert!(outstanding.is_none());

    // A single CT file uses the existing single-image view: no capture.
    let ctx = egui::Context::default();
    let mut single = directory_app(4);
    let image = kddv_native::frame::Image::new(40, 30, [1.0, 1.0], vec![0.0; 1200]).unwrap();
    single.apply_loaded_target(&ctx, LoadedTarget::File(Ok(image)));
    single.view_geometry = Some(ViewGeometry {
        area: egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0)),
        image_width: 40.0,
        image_height: 30.0,
    });
    let start = drag_start(&single);
    single.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(start.x, start.y - 500.0)),
            pointer_button(
                egui::pos2(start.x, start.y - 500.0),
                egui::PointerButton::Primary,
                false,
            ),
        ],
        ms(0),
    );
    assert!(single.pointer_gesture.is_none());
}

#[test]
fn fast_drag_shows_progress_without_chasing_every_pointer_event() {
    let mut app = directory_app(64);
    let ctx = egui::Context::default();
    let response = |id| DecodeResponse {
        generation: 0,
        id,
        result: Ok(kddv_native::frame::Image::new(1, 1, [1.0, 1.0], vec![0.0]).unwrap()),
    };
    let state = |app: &KddvApp| {
        let ViewState::Directory(d) = &app.state else {
            unreachable!()
        };
        (
            d.session().shown().unwrap().position.slice,
            d.session().outstanding_id(),
            d.session().requested_position().slice,
        )
    };
    app.sync_directory_now(ms(0), None);
    app.finish_decode(&ctx, ms(1), response(1));
    install_viewer_geometry(&mut app, 300.0, 400.0);
    set_view_area_height(&mut app, 640.0);
    let start = drag_start(&app);
    let pos = |slice: u32| start - egui::vec2(0.0, slice as f32 * 10.0);
    app.process_pointer_events(
        &[pointer_button(start, egui::PointerButton::Primary, true)],
        ms(2),
    );
    // Ten separate UI frames arrive before a single decode completes.
    for slice in 1..=10 {
        app.process_pointer_events(&[pointer_moved(pos(slice))], ms(2 + u64::from(slice)));
        assert_eq!(state(&app), (0, Some(2), slice as usize));
    }
    app.finish_decode(&ctx, ms(13), response(2));
    assert_eq!(state(&app), (1, Some(3), 10));
    app.process_pointer_events(&[pointer_moved(pos(20))], ms(14));
    app.finish_decode(&ctx, ms(15), response(3));
    assert_eq!(state(&app), (10, Some(4), 20));
    // Reverse past the pending frame: it is no longer useful.
    app.process_pointer_events(&[pointer_moved(pos(6))], ms(16));
    app.finish_decode(&ctx, ms(17), response(4));
    assert_eq!(state(&app), (10, Some(5), 6));
    app.process_pointer_events(&[pointer_moved(pos(4))], ms(18));
    app.finish_decode(&ctx, ms(19), response(5));
    assert_eq!(state(&app), (6, Some(6), 4));
    // Release without further motion must commit the exact final target.
    app.process_pointer_events(&[pointer_moved(pos(2))], ms(20));
    app.process_pointer_events(
        &[pointer_button(pos(2), egui::PointerButton::Primary, false)],
        ms(21),
    );
    app.finish_decode(&ctx, ms(22), response(6));
    assert_eq!(state(&app), (6, Some(7), 2));
    app.finish_decode(&ctx, ms(23), response(7));
    assert_eq!(state(&app), (2, None, 2));
}

#[test]
fn slice_drag_starts_from_requested_frame_and_replaces_pending_request() {
    let mut app = directory_app(64);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    set_view_area_height(&mut app, 640.0);
    if let ViewState::Directory(directory) = &mut app.state {
        // Shown is absent and requested is already ahead of slice 0.
        assert!(directory.session_mut().navigate_slice(5));
    }
    let start = drag_start(&app);
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(start.x, start.y - 12.0)),
            pointer_moved(egui::pos2(start.x, start.y - 40.0)),
            pointer_button(
                egui::pos2(start.x, start.y - 40.0),
                egui::PointerButton::Primary,
                false,
            ),
        ],
        ms(0),
    );
    assert_eq!(requested_position(&app).slice, 9);
    let first_id = match &app.state {
        ViewState::Directory(directory) => {
            let id = directory
                .session()
                .outstanding_id()
                .expect("pending request");
            assert_eq!(id, 1);
            id
        }
        _ => panic!("not in directory"),
    };

    // Another drag frame replaces the waiting target instead of queuing.
    let start = drag_start(&app);
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(start.x, start.y - 10.0)),
            pointer_moved(egui::pos2(start.x, start.y - 10.0)),
            pointer_button(
                egui::pos2(start.x, start.y - 10.0),
                egui::PointerButton::Primary,
                false,
            ),
        ],
        ms(1),
    );
    assert_eq!(requested_position(&app).slice, 10);
    let second_id = match &mut app.state {
        ViewState::Directory(directory) => directory
            .session()
            .outstanding_id()
            .expect("replacement request"),
        _ => panic!("not in directory"),
    };
    assert!(second_id > first_id);
    // The displaced response is stale and cannot move the shown frame.
    let image = kddv_native::frame::Image::new(1, 1, [1.0, 1.0], vec![0.0]).unwrap();
    if let ViewState::Directory(directory) = &mut app.state {
        let generation = directory.session().generation();
        let outcome = directory.session_mut().handle_response(
            DecodeResponse {
                generation,
                id: first_id,
                result: Ok(image),
            },
            8192,
        );
        assert!(matches!(outcome, ResponseOutcome::Stale));
    }
}

#[test]
fn slice_drag_rejects_modifiers_panels_and_resets_capture() {
    let ctx = egui::Context::default();
    let mut app = directory_app(64);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    set_view_area_height(&mut app, 640.0);
    let start = drag_start(&app);
    let slice_before = requested_position(&app).slice;

    // Any modifier at press rejects capture; horizontal motion and clicks
    // never scroll.
    for modifiers in [
        egui::Modifiers::SHIFT,
        egui::Modifiers::CTRL,
        egui::Modifiers::ALT,
    ] {
        app.process_pointer_events(
            &[
                pointer_button_with_modifiers(start, egui::PointerButton::Primary, true, modifiers),
                pointer_moved(egui::pos2(start.x, start.y - 100.0)),
                pointer_button_with_modifiers(
                    egui::pos2(start.x, start.y - 100.0),
                    egui::PointerButton::Primary,
                    false,
                    modifiers,
                ),
            ],
            ms(0),
        );
        assert!(app.pointer_gesture.is_none());
        assert_eq!(requested_position(&app).slice, slice_before);
    }
    let outside = egui::pos2(2.0, 2.0);
    app.process_pointer_events(
        &[
            pointer_button(outside, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(outside.x, outside.y + 200.0)),
        ],
        ms(1),
    );
    assert!(app.pointer_gesture.is_none());
    assert_eq!(requested_position(&app).slice, slice_before);

    // Release outside the image still finishes the drag; later moves do
    // nothing without a new press.
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(start.x, start.y - 10.0)),
        ],
        ms(2),
    );
    assert_eq!(requested_position(&app).slice, slice_before + 1);
    assert!(app.pointer_gesture.is_some());
    app.process_pointer_events(
        &[pointer_button(
            egui::pos2(start.x, start.y - 400.0),
            egui::PointerButton::Primary,
            false,
        )],
        ms(3),
    );
    assert!(app.pointer_gesture.is_none());
    app.process_pointer_events(
        &[pointer_moved(egui::pos2(start.x, start.y - 500.0))],
        ms(4),
    );
    assert_eq!(requested_position(&app).slice, slice_before + 1);

    // Pointer leaving the window and focus loss both end capture.
    for (at, reset_event) in [
        (5, egui::Event::PointerGone),
        (6, egui::Event::WindowFocused(false)),
    ] {
        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(start.x, start.y - 10.0)),
            ],
            ms(at),
        );
        assert!(app.pointer_gesture.is_some());
        let len_before = requested_position(&app).slice;
        app.process_pointer_events(&[reset_event], ms(at));
        assert!(app.pointer_gesture.is_none());
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(start.x, start.y - 100.0))],
            ms(at),
        );
        assert_eq!(requested_position(&app).slice, len_before);
    }

    // F12, F1 and F5 also drop a left-drag capture.
    for (at, key) in [
        (10, egui::Key::F12),
        (11, egui::Key::F1),
        (12, egui::Key::F5),
    ] {
        if matches!(app.state, ViewState::Picker) {
            break;
        }
        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(start.x, start.y - 10.0)),
            ],
            ms(at),
        );
        assert!(app.pointer_gesture.is_some());
        let slice_before_key = requested_position(&app).slice;
        let key_events = [press(key, Some(key))];
        let early = app.process_early_input(&key_events, ms(at), &ctx);
        assert_eq!(early.blocking, key != egui::Key::F5);
        assert!(app.pointer_gesture.is_none());
        if key != egui::Key::F5 {
            let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];
            app.process_early_input(&esc, ms(at), &ctx);
            assert_eq!(requested_position(&app).slice, slice_before_key);
        } else {
            assert!(matches!(app.state, ViewState::Picker));
        }
    }
}

#[test]
fn slice_drag_does_not_touch_camera_and_left_drag_resets_on_series_change() {
    let mut app = directory_app_with_series(&[64, 8]);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    set_view_area_height(&mut app, 640.0);
    let start = drag_start(&app);
    let camera_before = app.camera();

    // Left drag scrolls without changing the camera.
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(start.x, start.y - 10.0)),
            pointer_button(
                egui::pos2(start.x, start.y - 10.0),
                egui::PointerButton::Primary,
                false,
            ),
        ],
        ms(0),
    );
    assert_eq!(requested_position(&app).slice, 1);
    assert_eq!(app.camera(), camera_before);

    // Right-button zoom and middle-button pan still work and keep slices.
    let slice_before = requested_position(&app).slice;
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Secondary, true),
            pointer_moved(egui::pos2(start.x, start.y - 100.0)),
            pointer_button(
                egui::pos2(start.x, start.y - 100.0),
                egui::PointerButton::Secondary,
                false,
            ),
        ],
        ms(1),
    );
    assert_ne!(app.camera().zoom(), camera_before.zoom());
    assert_eq!(requested_position(&app).slice, slice_before);
    let zoomed = app.camera();
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Middle, true),
            pointer_moved(egui::pos2(start.x + 24.0, start.y)),
            pointer_button(
                egui::pos2(start.x + 24.0, start.y),
                egui::PointerButton::Middle,
                false,
            ),
        ],
        ms(2),
    );
    assert_ne!(app.camera().center(), zoomed.center());
    assert_eq!(requested_position(&app).slice, slice_before);

    // A series-change key ends an active left drag.
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(start.x, start.y - 10.0)),
        ],
        ms(3),
    );
    assert!(app.pointer_gesture.is_some());
    let series_events = parsed_viewer_events(&[key_event(
        egui::Key::Period,
        Some(egui::Key::Period),
        true,
        egui::Modifiers::SHIFT,
    )]);
    let (changed, _) = app.process_viewer_events(&series_events, ms(4));
    assert!(changed);
    assert!(app.pointer_gesture.is_none());
    assert_eq!(requested_position(&app).slice, 0);
    assert_eq!(requested_position(&app).series, 1);

    // An unfinished series switch (old frame still shown) cannot start a
    // drag on the old series.
    let mut pending = directory_app_with_series(&[64, 8]);
    install_viewer_geometry(&mut pending, 300.0, 400.0);
    set_view_area_height(&mut pending, 640.0);
    if let ViewState::Directory(directory) = &mut pending.state {
        let request = directory.session_mut().sync().expect("initial request");
        let image = kddv_native::frame::Image::new(4, 4, [1.0, 1.0], vec![0.0; 16]).unwrap();
        let outcome = directory.session_mut().handle_response(
            DecodeResponse {
                generation: request.generation,
                id: request.id,
                result: Ok(image),
            },
            8192,
        );
        assert!(matches!(outcome, ResponseOutcome::Shown { .. }));
        assert!(directory.session_mut().navigate_series(1));
    }
    let start = drag_start(&pending);
    pending.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(start.x, start.y - 100.0)),
            pointer_button(
                egui::pos2(start.x, start.y - 100.0),
                egui::PointerButton::Primary,
                false,
            ),
        ],
        ms(10),
    );
    assert!(pending.pointer_gesture.is_none());
    assert_eq!(requested_position(&pending).series, 1);
    assert_eq!(requested_position(&pending).slice, 0);
}

#[test]
fn batch_catalog_partial_failure_notice_and_multi_series_navigation() {
    use kddv_native::series::{Catalog, FrameRef, Series};

    let ctx = egui::Context::default();
    let mut app = directory_app(1);
    let wake_ctx = ctx.clone();
    app.decode_worker = DecodeWorker::spawn(move || wake_ctx.request_repaint());
    let catalog = Catalog {
        series: vec![
            Series {
                study_instance_uid: "study.1".into(),
                series_instance_uid: "series.1".into(),
                series_number: Some(1),
                frames: vec![
                    FrameRef::file("s1-0.dcm", "sop.s1.0", 0.0),
                    FrameRef::file("s1-1.dcm", "sop.s1.1", 1.0),
                ],
                ..Series::default()
            },
            Series {
                study_instance_uid: "study.2".into(),
                series_instance_uid: "series.2".into(),
                series_number: Some(2),
                frames: vec![FrameRef::file("s2-0.dcm", "sop.s2.0", 0.0)],
                ..Series::default()
            },
        ],
        skipped: 3,
        sources_total: 4,
        sources_failed: 1,
    };
    app.apply_loaded_target(&ctx, LoadedTarget::Directory(Ok(catalog)));
    match &app.state {
        ViewState::Directory(directory) => {
            assert_eq!(directory.sources_total, 4);
            assert_eq!(directory.sources_failed, 1);
            assert_eq!(directory.skipped, 3);
            assert_eq!(directory.session().series_count(), 2);
        }
        _ => panic!("batch catalog must keep usable series in directory view"),
    }
    assert!(app.mpr.is_none(), "batch open must not start MPR");
    assert!(
        app.series_list_modal.is_some(),
        "multiple studies offer the temporary series list right after indexing"
    );
    assert_eq!(
        source_failure_notice(1, 4).as_deref(),
        Some("Не удалось открыть источников: 1 из 4")
    );
    assert_eq!(source_failure_notice(0, 4), None);
    // Cancel the automatic choice before exercising the normal viewer keys.
    let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];
    let early = app.process_early_input(&esc, ms(0), &ctx);
    assert!(early.blocking);
    assert!(app.series_list_modal.is_none());

    let shift_period = [key_event(
        egui::Key::Period,
        Some(egui::Key::Period),
        true,
        egui::Modifiers::SHIFT,
    )];
    let early = app.process_early_input(&shift_period, ms(1), &ctx);
    assert!(!early.blocking);
    assert_eq!(requested_position(&app).series, 1);

    let empty = Catalog {
        series: Vec::new(),
        skipped: 2,
        sources_total: 3,
        sources_failed: 1,
    };
    app.apply_loaded_target(&ctx, LoadedTarget::Directory(Ok(empty)));
    match &app.state {
        ViewState::Error {
            message,
            skipped,
            sources_total,
            sources_failed,
        } => {
            assert_eq!(*message, NO_SERIES_MESSAGE);
            assert_eq!(*skipped, Some(2));
            assert_eq!(*sources_total, 3);
            assert_eq!(*sources_failed, 1);
        }
        _ => panic!("empty batch with partial failure must keep source counters"),
    }
}
