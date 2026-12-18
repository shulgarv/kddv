//! Gestures-related binary tests.

use super::common::*;
use crate::*;

#[test]
fn press_and_release_in_one_frame_give_one_step_and_no_repeat() {
    let mut app = directory_app(4);
    let parsed = parsed_viewer_events(&[
        key_event(
            egui::Key::K,
            Some(egui::Key::K),
            true,
            egui::Modifiers::NONE,
        ),
        key_event(
            egui::Key::K,
            Some(egui::Key::K),
            false,
            egui::Modifiers::NONE,
        ),
    ]);
    let (changed, owner) = app.process_viewer_events(&parsed, Duration::ZERO);
    assert!(changed);
    assert!(owner.is_some());
    assert!(!app.gestures.is_active());
    assert_eq!(requested_position(&app).slice, 1);
    assert!(app.auto_scroll_step(Duration::ZERO).is_none());

    app.sync_directory_now(Duration::ZERO, owner);
    assert!(app.scroll_trace.flush().is_empty());
    app.reset_scroll_abort(Duration::from_millis(5));
    let summaries = app.scroll_trace.flush();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].steps, 1);
}

#[test]
fn releasing_at_boundary_resumes_the_still_held_key() {
    let mut app = directory_app(2);
    let events = parsed_viewer_events(&[
        press(egui::Key::J, Some(egui::Key::J)),
        press(egui::Key::K, Some(egui::Key::K)),
    ]);
    app.process_viewer_events(&events, Duration::ZERO);
    assert_eq!(requested_position(&app).slice, 1);
    app.auto_scroll_step(Duration::from_millis(15));
    assert!(!app.gestures.is_active());
    app.process_viewer_events(
        &[ViewerEvent::Release(ViewerKey::K)],
        Duration::from_millis(50),
    );
    assert_eq!(app.gestures.active_key(), Some(ViewerKey::J));
    app.auto_scroll_step(Duration::from_millis(65));
    assert_eq!(requested_position(&app).slice, 0);
}

#[test]
fn boundary_hold_stops_without_repaint_timer() {
    let mut app = directory_app(3);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(10));
    }
    assert_eq!(requested_position(&app).slice, 2);
    let parsed = parsed_viewer_events(&[press(egui::Key::K, Some(egui::Key::K))]);
    let (changed, owner) = app.process_viewer_events(&parsed, Duration::ZERO);
    assert!(!changed);
    assert!(owner.is_none());
    assert!(!app.gestures.is_active());
    assert!(app.gestures.next_due().is_none());
    assert!(app.auto_scroll_step(Duration::from_millis(100)).is_none());
    assert_eq!(requested_position(&app).slice, 2);
}

#[test]
fn zoom_and_pan_key_parsing_uses_physical_positions() {
    assert_eq!(
        parsed_viewer_events(&[key_event(
            egui::Key::A,
            Some(egui::Key::H),
            true,
            egui::Modifiers::CTRL
        )]),
        vec![ViewerEvent::Press {
            key: ViewerKey::H,
            shift: false,
            ctrl: true,
            blocked: false
        }]
    );
    assert_eq!(
        parsed_viewer_events(&[press(egui::Key::A, Some(egui::Key::J))]),
        vec![ViewerEvent::Press {
            key: ViewerKey::J,
            shift: false,
            ctrl: false,
            blocked: false
        }]
    );
    assert_eq!(
        parsed_viewer_events(&[press(egui::Key::A, Some(egui::Key::Z))]),
        vec![ViewerEvent::Press {
            key: ViewerKey::Z,
            shift: false,
            ctrl: false,
            blocked: false
        }]
    );
    assert_eq!(
        parsed_viewer_events(&[press(egui::Key::Plus, Some(egui::Key::Equals))]),
        vec![ViewerEvent::Press {
            key: ViewerKey::ZoomIn,
            shift: false,
            ctrl: false,
            blocked: false
        }]
    );
    assert_eq!(
        parsed_viewer_events(&[press(egui::Key::Minus, Some(egui::Key::Minus))]),
        vec![ViewerEvent::Press {
            key: ViewerKey::ZoomOut,
            shift: false,
            ctrl: false,
            blocked: false
        }]
    );
    // System repeat never starts or resumes a zoom/pan hold.
    assert!(parsed_viewer_events(&[repeat_key_event(egui::Key::Z, Some(egui::Key::Z))]).is_empty());
    assert!(parsed_viewer_events(&[repeat_key_event(egui::Key::J, Some(egui::Key::J))]).is_empty());
}

#[test]
fn held_q_pans_until_release_or_focus_loss_without_scrolling() {
    let mut app = directory_app(8);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let before = app.camera();
    let q = egui::Key::Q;
    let j = egui::Key::J;
    dispatch_viewer_events(&mut app, &[press(q, Some(q))], ms(0));
    dispatch_viewer_events(&mut app, &[press(j, Some(j))], ms(1));
    assert_ne!(app.camera(), before);
    assert_eq!(requested_position(&app).slice, 0);
    dispatch_viewer_events(
        &mut app,
        &[key_event(q, Some(q), false, egui::Modifiers::NONE)],
        ms(2),
    );
    assert!(!app.gestures.q_held());
    assert!(!app.gestures.is_slice_active());
    dispatch_viewer_events(
        &mut app,
        &[press(q, Some(q)), egui::Event::WindowFocused(false)],
        ms(3),
    );
    assert!(!app.gestures.q_held());
}

#[test]
fn z_and_ctrl_gestures_change_camera_but_never_slices_or_trace() {
    let mut app = directory_app(8);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let slice_before = requested_position(&app).slice;
    let fit = Camera::fit_scale(800.0, 600.0, 300.0, 400.0).unwrap();
    assert!(close(fit, 1.5));

    // Z + J zooms in immediately around the viewport centre.
    let events = parsed_viewer_events(&[
        press(egui::Key::Z, Some(egui::Key::Z)),
        press(egui::Key::J, Some(egui::Key::J)),
    ]);
    let (changed, owner) = app.process_viewer_events(&events, ms(0));
    assert!(!changed);
    assert!(owner.is_none());
    assert_eq!(requested_position(&app).slice, slice_before);
    assert!(app.gestures.z_held());
    assert_eq!(app.gestures.active_key(), Some(ViewerKey::J));
    assert!(matches!(
        app.gestures.active_action(),
        Some(GestureAction::Zoom(1))
    ));
    assert!(close(app.camera().zoom(), 1.0 / 0.98));
    assert_eq!(app.camera().center(), [150.0, 200.0]);

    // Automatic repeat zooms further, still without touching slices.
    let due = app.auto_scroll_step(ms(15)).expect("repeat scheduled");
    assert!(due > Duration::ZERO);
    assert!(close(app.camera().zoom(), (1.0_f64 / 0.98).powi(2)));
    assert_eq!(requested_position(&app).slice, slice_before);

    // Releasing keys leaves no hold and no slice step.
    let events = parsed_viewer_events(&[
        key_event(
            egui::Key::J,
            Some(egui::Key::J),
            false,
            egui::Modifiers::NONE,
        ),
        key_event(
            egui::Key::Z,
            Some(egui::Key::Z),
            false,
            egui::Modifiers::NONE,
        ),
    ]);
    app.process_viewer_events(&events, ms(20));
    assert!(!app.gestures.is_active());
    assert!(!app.gestures.z_held());
    assert_eq!(requested_position(&app).slice, slice_before);

    // Ctrl + J pans the image down by 24 logical points, not slices.
    let camera_before = app.camera();
    let events = parsed_viewer_events(&[
        key_event(
            egui::Key::J,
            Some(egui::Key::J),
            true,
            egui::Modifiers::CTRL,
        ),
        key_event(
            egui::Key::J,
            Some(egui::Key::J),
            false,
            egui::Modifiers::CTRL,
        ),
    ]);
    let (changed, owner) = app.process_viewer_events(&events, ms(30));
    assert!(!changed);
    assert!(owner.is_none());
    assert_eq!(requested_position(&app).slice, slice_before);
    let scale = fit * camera_before.zoom();
    assert!(close(
        app.camera().center()[1],
        camera_before.center()[1] - 24.0 / scale
    ));
    assert_eq!(app.camera().center()[0], camera_before.center()[0]);

    // Plain +/- zoom without Z and without changing slices.
    let zoom_before = app.camera().zoom();
    let events = parsed_viewer_events(&[press(egui::Key::Equals, Some(egui::Key::Equals))]);
    app.process_viewer_events(&events, ms(40));
    assert!(close(app.camera().zoom(), zoom_before / 0.98));
    let events = parsed_viewer_events(&[key_event(
        egui::Key::Equals,
        Some(egui::Key::Equals),
        false,
        egui::Modifiers::NONE,
    )]);
    app.process_viewer_events(&events, ms(41));
    let events = parsed_viewer_events(&[press(egui::Key::Minus, Some(egui::Key::Minus))]);
    app.process_viewer_events(&events, ms(42));
    assert!(close(app.camera().zoom(), zoom_before));
    assert_eq!(requested_position(&app).slice, slice_before);
    assert!(app.scroll_trace.flush().is_empty());
}

#[test]
fn mode_switch_resets_slice_hold_without_stray_step() {
    let mut app = directory_app(8);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let events = parsed_viewer_events(&[press(egui::Key::K, Some(egui::Key::K))]);
    app.process_viewer_events(&events, ms(0));
    assert_eq!(requested_position(&app).slice, 1);
    assert!(app.gestures.is_slice_active());

    // Z changes the mode: old slice gesture is cancelled immediately.
    let events = parsed_viewer_events(&[press(egui::Key::Z, Some(egui::Key::Z))]);
    app.process_viewer_events(&events, ms(2));
    assert!(!app.gestures.is_active());
    let events = parsed_viewer_events(&[
        key_event(
            egui::Key::K,
            Some(egui::Key::K),
            false,
            egui::Modifiers::NONE,
        ),
        key_event(
            egui::Key::Z,
            Some(egui::Key::Z),
            false,
            egui::Modifiers::NONE,
        ),
    ]);
    app.process_viewer_events(&events, ms(4));
    assert!(app.auto_scroll_step(ms(100)).is_none());
    assert_eq!(requested_position(&app).slice, 1);

    // Same when Ctrl arrives during a zoom hold.
    let events = parsed_viewer_events(&[
        press(egui::Key::Z, Some(egui::Key::Z)),
        press(egui::Key::J, Some(egui::Key::J)),
    ]);
    app.process_viewer_events(&events, ms(10));
    assert!(app.gestures.is_active());
    let events = parsed_viewer_events(&[egui::Event::ModifiersChanged(egui::Modifiers::CTRL)]);
    app.process_viewer_events(&events, ms(12));
    assert!(!app.gestures.is_active());
    let events = parsed_viewer_events(&[
        key_event(
            egui::Key::J,
            Some(egui::Key::J),
            false,
            egui::Modifiers::CTRL,
        ),
        key_event(
            egui::Key::Z,
            Some(egui::Key::Z),
            false,
            egui::Modifiers::CTRL,
        ),
        egui::Event::ModifiersChanged(egui::Modifiers::NONE),
    ]);
    app.process_viewer_events(&events, ms(14));
    assert!(!app.gestures.is_active());
    assert!(app.auto_scroll_step(ms(200)).is_none());
    assert_eq!(requested_position(&app).slice, 1);
}

#[test]
fn right_drag_zooms_about_start_anchor_and_middle_drag_pans_from_start() {
    let mut app = directory_app(8);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let area_min = app.view_geometry.unwrap().area.min;
    let centre = egui::pos2(area_min.x + 400.0, area_min.y + 300.0);
    let start_camera = app.camera();
    let slice_before = requested_position(&app).slice;

    app.process_pointer_events(
        &[pointer_button(centre, egui::PointerButton::Secondary, true)],
        ms(0),
    );
    assert!(matches!(
        app.pointer_gesture,
        Some(PointerGesture::Zoom { .. })
    ));
    // Drag 100 points up: one keyboard step, anchor at the centre.
    app.process_pointer_events(
        &[pointer_moved(egui::pos2(centre.x, centre.y - 100.0))],
        ms(1),
    );
    assert!(close(app.camera().zoom(), 1.0 / 0.9));
    assert_eq!(app.camera().center(), start_camera.center());
    assert_eq!(requested_position(&app).slice, slice_before);

    // Dragging back to the start restores the start camera, not a sum.
    app.process_pointer_events(&[pointer_moved(centre)], ms(2));
    assert_eq!(app.camera(), start_camera);

    // Downward drag zooms out from the original gesture anchor.
    app.process_pointer_events(
        &[pointer_moved(egui::pos2(centre.x, centre.y + 100.0))],
        ms(3),
    );
    assert!(close(app.camera().zoom(), 0.9));
    assert_eq!(app.camera().center(), start_camera.center());
    app.process_pointer_events(
        &[
            pointer_moved(centre),
            pointer_button(centre, egui::PointerButton::Secondary, false),
        ],
        ms(4),
    );
    assert!(app.pointer_gesture.is_none());
    assert_eq!(requested_position(&app).slice, slice_before);

    // Middle drag moves the image with the cursor by exactly 24 points.
    app.camera_mut().reset_fit(300.0, 400.0);
    let pan_start = app.camera();
    let pan_rect = pan_start.screen_rect(800.0, 600.0, 300.0, 400.0).unwrap();
    app.process_pointer_events(
        &[pointer_button(centre, egui::PointerButton::Middle, true)],
        ms(10),
    );
    app.process_pointer_events(
        &[pointer_moved(egui::pos2(centre.x + 24.0, centre.y))],
        ms(11),
    );
    let once = app.camera();
    let once_rect = once.screen_rect(800.0, 600.0, 300.0, 400.0).unwrap();
    assert!(close(once_rect.min[0], pan_rect.min[0] + 24.0));
    assert!(close(once_rect.min[1], pan_rect.min[1]));

    // Move further and back to +24: recomputed from start, same camera.
    app.process_pointer_events(
        &[pointer_moved(egui::pos2(centre.x + 48.0, centre.y))],
        ms(12),
    );
    app.process_pointer_events(
        &[pointer_moved(egui::pos2(centre.x + 24.0, centre.y))],
        ms(13),
    );
    assert_eq!(app.camera(), once);
    app.process_pointer_events(
        &[
            pointer_moved(egui::pos2(centre.x + 24.0, centre.y)),
            pointer_button(
                egui::pos2(centre.x + 24.0, centre.y),
                egui::PointerButton::Middle,
                false,
            ),
        ],
        ms(14),
    );
    assert!(app.pointer_gesture.is_none());
    assert_eq!(requested_position(&app).slice, slice_before);

    // Left click and horizontal drag neither scroll nor move the camera.
    let before_left = app.camera();
    let before_left_slice = requested_position(&app).slice;
    app.process_pointer_events(
        &[
            pointer_button(centre, egui::PointerButton::Primary, true),
            pointer_button(centre, egui::PointerButton::Primary, false),
            pointer_button(centre, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(centre.x + 40.0, centre.y + 10.0)),
            pointer_button(
                egui::pos2(centre.x + 40.0, centre.y + 10.0),
                egui::PointerButton::Primary,
                false,
            ),
        ],
        ms(15),
    );
    assert_eq!(app.camera(), before_left);
    assert_eq!(requested_position(&app).slice, before_left_slice);
    assert!(app.pointer_gesture.is_none());

    // Gestures started above the image (on controls) are not captured.
    app.process_pointer_events(
        &[
            pointer_button(egui::pos2(20.0, 10.0), egui::PointerButton::Secondary, true),
            pointer_moved(egui::pos2(20.0, -50.0)),
        ],
        ms(16),
    );
    assert_eq!(app.camera(), before_left);
    assert!(app.pointer_gesture.is_none());
}

#[test]
fn middle_double_click_resets_fit_and_centre() {
    let mut app = directory_app(8);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let area_min = app.view_geometry.unwrap().area.min;
    let centre = egui::pos2(area_min.x + 400.0, area_min.y + 300.0);
    assert!(app.zoom_camera(1, 3));
    assert!(app.pan_camera(1, 1, 2));
    assert_ne!(app.camera().zoom(), 1.0);

    // First middle click (press+release without movement) prepares double.
    app.process_pointer_events(
        &[
            pointer_button(centre, egui::PointerButton::Middle, true),
            pointer_button(centre, egui::PointerButton::Middle, false),
        ],
        ms(100),
    );
    assert_ne!(app.camera().zoom(), 1.0);
    assert!(app.last_middle_click.is_some());

    // Second press within the double-click window resets fit and centre.
    app.process_pointer_events(
        &[pointer_button(centre, egui::PointerButton::Middle, true)],
        ms(200),
    );
    assert!(close(app.camera().zoom(), 1.0));
    assert_eq!(app.camera().center(), [150.0, 200.0]);
    assert!(app.pointer_gesture.is_none());
    app.process_pointer_events(
        &[pointer_button(centre, egui::PointerButton::Middle, false)],
        ms(201),
    );
    assert!(app.last_middle_click.is_none());

    // A double click on a control outside the image does nothing.
    assert!(app.zoom_camera(1, 2));
    let outside = egui::pos2(20.0, 10.0);
    for at in [300, 350] {
        app.process_pointer_events(
            &[
                pointer_button(outside, egui::PointerButton::Middle, true),
                pointer_button(outside, egui::PointerButton::Middle, false),
            ],
            ms(at),
        );
    }
    assert_ne!(app.camera().zoom(), 1.0);
}

#[test]
fn pointer_capture_resets_on_focus_loss_f12_and_f5() {
    let mut app = directory_app(8);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let area_min = app.view_geometry.unwrap().area.min;
    let centre = egui::pos2(area_min.x + 400.0, area_min.y + 300.0);
    let ctx = egui::Context::default();

    // Focus loss clears a drag started on the image.
    app.process_pointer_events(
        &[pointer_button(centre, egui::PointerButton::Secondary, true)],
        ms(0),
    );
    assert!(app.pointer_gesture.is_some());
    let focus_lost = parsed_viewer_events(&[egui::Event::WindowFocused(false)]);
    app.process_viewer_events(&focus_lost, ms(1));
    assert!(app.pointer_gesture.is_none());
    let camera_after_loss = app.camera();
    app.process_pointer_events(
        &[pointer_moved(egui::pos2(centre.x, centre.y - 100.0))],
        ms(2),
    );
    assert_eq!(app.camera(), camera_after_loss);

    // Opening F12 drops both pointer capture and held keyboard gestures.
    let events = parsed_viewer_events(&[
        pointer_button(centre, egui::PointerButton::Middle, true),
        press(egui::Key::Z, Some(egui::Key::Z)),
        press(egui::Key::J, Some(egui::Key::J)),
    ]);
    app.process_viewer_events(&events, ms(3));
    app.process_pointer_events(
        &[pointer_button(centre, egui::PointerButton::Middle, true)],
        ms(3),
    );
    assert!(app.pointer_gesture.is_some());
    let camera_before_modal = app.camera();
    app.open_scroll_settings(ms(4));
    assert!(app.pointer_gesture.is_none());
    assert!(!app.gestures.is_active());
    assert!(!app.gestures.z_held());
    // While F12 is open, keyboard and mouse events cannot move the camera.
    let blocked = [
        pointer_button(centre, egui::PointerButton::Secondary, true),
        pointer_moved(egui::pos2(centre.x, centre.y - 200.0)),
        press(egui::Key::Z, Some(egui::Key::Z)),
        press(egui::Key::J, Some(egui::Key::J)),
    ];
    let early = app.process_early_input(&blocked, ms(5), &ctx);
    assert!(early.blocking);
    assert_eq!(app.camera(), camera_before_modal);
    assert!(app.pointer_gesture.is_none());
    let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];
    app.process_early_input(&esc, ms(6), &ctx);

    // F5 drops capture, camera identity and returns to the picker.
    app.process_pointer_events(
        &[pointer_button(centre, egui::PointerButton::Middle, true)],
        ms(7),
    );
    assert!(app.pointer_gesture.is_some());
    let f5 = [press(egui::Key::F5, Some(egui::Key::F5))];
    app.process_early_input(&f5, ms(8), &ctx);
    assert!(matches!(app.state, ViewState::Picker));
    assert!(app.pointer_gesture.is_none());
    assert!(app.camera_key().is_none());
    assert!(app.view_geometry.is_none());
}

#[test]
fn synthetic_and_single_file_support_zoom_and_pan_without_slices() {
    let ctx = egui::Context::default();
    let mut synthetic = directory_app(4);
    let frame = FrameState::new();
    let width = frame.image().display_width();
    let height = frame.image().display_height();
    let texture = ctx.load_texture(
        "synthetic-camera-test",
        gray_image(&frame),
        egui::TextureOptions::LINEAR,
    );
    synthetic.state = ViewState::Synthetic(LoadedView { frame, texture });
    synthetic.camera_mut().reset_fit(width, height);
    synthetic.set_camera_key(Some(CameraKey::Synthetic));
    synthetic.view_geometry = Some(ViewGeometry {
        area: egui::Rect::from_min_size(egui::pos2(0.0, 40.0), egui::vec2(800.0, 600.0)),
        image_width: width,
        image_height: height,
    });

    // Plain slice key does nothing in a synthetic view and leaves no hold.
    let events = parsed_viewer_events(&[press(egui::Key::J, Some(egui::Key::J))]);
    let (changed, _) = synthetic.process_viewer_events(&events, ms(0));
    assert!(!changed);
    assert!(!synthetic.gestures.is_active());
    let events = parsed_viewer_events(&[key_event(
        egui::Key::J,
        Some(egui::Key::J),
        false,
        egui::Modifiers::NONE,
    )]);
    synthetic.process_viewer_events(&events, ms(1));

    // Z+J and Ctrl+K work on the synthetic camera.
    let zoom_before = synthetic.camera().zoom();
    let events = parsed_viewer_events(&[
        press(egui::Key::Z, Some(egui::Key::Z)),
        press(egui::Key::J, Some(egui::Key::J)),
    ]);
    synthetic.process_viewer_events(&events, ms(2));
    assert!(close(synthetic.camera().zoom(), zoom_before / 0.98));
    let events = parsed_viewer_events(&[
        key_event(
            egui::Key::J,
            Some(egui::Key::J),
            false,
            egui::Modifiers::NONE,
        ),
        key_event(
            egui::Key::Z,
            Some(egui::Key::Z),
            false,
            egui::Modifiers::NONE,
        ),
    ]);
    synthetic.process_viewer_events(&events, ms(3));
    let center_before = synthetic.camera().center();
    let events = parsed_viewer_events(&[key_event(
        egui::Key::K,
        Some(egui::Key::K),
        true,
        egui::Modifiers::CTRL,
    )]);
    synthetic.process_viewer_events(&events, ms(4));
    assert_ne!(synthetic.camera().center(), center_before);

    // Single file: apply_loaded_target fits the camera, keys still move it.
    let mut single = directory_app(4);
    let image = kddv_native::frame::Image::new(40, 30, [1.0, 1.0], vec![0.0; 1200]).unwrap();
    single.apply_loaded_target(&ctx, LoadedTarget::File(Ok(image)));
    assert!(matches!(single.state, ViewState::Image(_)));
    assert!(close(single.camera().zoom(), 1.0));
    assert_eq!(single.camera().center(), [20.0, 15.0]);
    assert_eq!(
        single.camera_key(),
        Some(CameraKey::File(single.generation))
    );
}

#[test]
fn camera_survives_slices_and_wc_but_resets_on_new_shown_series_only() {
    let ctx = egui::Context::default();
    let mut app = directory_app(4);
    install_viewer_geometry(&mut app, 30.0, 40.0);

    let outcome = |series: usize, slice: usize, width: usize, height: usize| {
        let image =
            kddv_native::frame::Image::new(width, height, [1.0, 1.0], vec![0.0; width * height])
                .unwrap();
        ResponseOutcome::Shown {
            image,
            position: kddv_native::session::Position { series, slice },
            sop_instance_uid: format!("sop-{series}-{slice}"),
        }
    };

    // First actually shown frame: fit, camera key tied to this series.
    app.apply_decode_outcome(
        &ctx,
        1,
        outcome(0, 0, 30, 40),
        WindowSlot::One,
        default_window_values(WindowSlot::One),
        ms(0),
    );
    assert!(close(app.camera().zoom(), 1.0));
    assert_eq!(app.camera().center(), [15.0, 20.0]);
    assert_eq!(
        app.camera_key(),
        Some(CameraKey::Series {
            generation: 0,
            series: 0
        })
    );

    // Zoom + pan, then a later slice of the same series preserves both.
    assert!(app.zoom_camera(1, 2));
    assert!(app.pan_camera(1, 0, 2));
    let moved = app.camera();
    assert_ne!(moved.zoom(), 1.0);
    app.apply_decode_outcome(
        &ctx,
        2,
        outcome(0, 1, 30, 40),
        WindowSlot::Two,
        default_window_values(WindowSlot::Two),
        ms(1),
    );
    assert_eq!(app.camera(), moved);

    // An error and a stale response leave the old frame camera untouched.
    app.apply_decode_outcome(
        &ctx,
        3,
        ResponseOutcome::Failed {
            position: kddv_native::session::Position {
                series: 0,
                slice: 2,
            },
            message: LoadError::Corrupt.message(),
        },
        WindowSlot::One,
        default_window_values(WindowSlot::One),
        ms(2),
    );
    assert_eq!(app.camera(), moved);
    app.apply_decode_outcome(
        &ctx,
        4,
        ResponseOutcome::Stale,
        WindowSlot::One,
        default_window_values(WindowSlot::One),
        ms(3),
    );
    assert_eq!(app.camera(), moved);

    // A frame of another series that is actually shown fits anew.
    app.apply_decode_outcome(
        &ctx,
        5,
        outcome(1, 0, 60, 30),
        WindowSlot::One,
        default_window_values(WindowSlot::One),
        ms(4),
    );
    assert!(close(app.camera().zoom(), 1.0));
    assert_eq!(app.camera().center(), [30.0, 15.0]);
    assert_eq!(
        app.camera_key(),
        Some(CameraKey::Series {
            generation: 0,
            series: 1
        })
    );
}

#[test]
fn gg_and_shift_g_jump_boundaries_in_one_request_and_keep_view_state() {
    let mut app = directory_app(5);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(3));
    }
    app.sync_directory_now(ms(0), None);
    let initial_id = outstanding_id(&app).expect("initial in-flight request");
    assert!(app.zoom_camera(1, 2));
    assert!(app.pan_camera(1, 0, 1));
    let camera = app.camera();
    app.set_window_slot(WindowSlot::Two);
    app.show_info = false;

    // One G does nothing and creates no request.
    let (changed, owner) = dispatch_viewer_events(
        &mut app,
        &[press(egui::Key::G, Some(egui::Key::G))],
        ms(100),
    );
    assert!(!changed);
    assert!(owner.is_none());
    assert_eq!(requested_position(&app).slice, 3);
    assert_eq!(outstanding_id(&app), Some(initial_id));
    assert!(app.scroll_trace.flush().is_empty());

    // A second G exactly 700 ms later jumps to the last slice in one
    // Session request, without stepping through the interim slices.
    let (changed, owner) = dispatch_viewer_events(
        &mut app,
        &[press(egui::Key::G, Some(egui::Key::G))],
        ms(800),
    );
    assert!(changed);
    assert!(owner.is_none());
    assert_eq!(requested_position(&app).slice, 4);
    assert_eq!(outstanding_id(&app), Some(initial_id + 1));
    assert_eq!(app.camera(), camera);
    assert_eq!(app.window_slot(), WindowSlot::Two);
    assert!(!app.show_info);
    assert!(!app.gestures.is_active());

    // Shift+G jumps to the first slice immediately and replaces the one
    // in-flight request with one more.
    let (changed, _) = dispatch_viewer_events(
        &mut app,
        &[key_event(
            egui::Key::G,
            Some(egui::Key::G),
            true,
            egui::Modifiers::SHIFT,
        )],
        ms(900),
    );
    assert!(changed);
    assert_eq!(requested_position(&app).slice, 0);
    assert_eq!(outstanding_id(&app), Some(initial_id + 2));
    complete_directory_decode(&mut app);
    assert_eq!(outstanding_id(&app), None);
    // Already on the boundary: another Shift+G does not request anything.
    let (changed, _) = dispatch_viewer_events(
        &mut app,
        &[key_event(
            egui::Key::G,
            Some(egui::Key::G),
            true,
            egui::Modifiers::SHIFT,
        )],
        ms(1000),
    );
    assert!(!changed);
    assert_eq!(outstanding_id(&app), None);
    assert_eq!(requested_position(&app).slice, 0);
    assert_eq!(app.camera(), camera);
    assert_eq!(app.window_slot(), WindowSlot::Two);
    assert!(!app.show_info);
}

#[test]
fn gg_expires_after_window_ignores_repeat_and_physical_layout() {
    let mut app = directory_app(6);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(3));
    }
    dispatch_viewer_events(
        &mut app,
        &[key_event(
            egui::Key::J,
            Some(egui::Key::G),
            true,
            egui::Modifiers::NONE,
        )],
        ms(0),
    );
    // Physical G with another logical key, then a system repeat, then G at
    // 701 ms: expired pair starts anew instead of jumping.
    assert!(
        !dispatch_viewer_events(
            &mut app,
            &[repeat_key_event(egui::Key::G, Some(egui::Key::G))],
            ms(100)
        )
        .0
    );
    let (changed, _) = dispatch_viewer_events(
        &mut app,
        &[press(egui::Key::J, Some(egui::Key::G))],
        ms(701),
    );
    assert!(!changed);
    assert_eq!(requested_position(&app).slice, 3);
    let (changed, _) = dispatch_viewer_events(
        &mut app,
        &[key_event(
            egui::Key::G,
            Some(egui::Key::G),
            true,
            egui::Modifiers::NONE,
        )],
        ms(800),
    );
    assert!(changed);
    assert_eq!(requested_position(&app).slice, 5);

    // A repeat never counts as the second press.
    let mut app = directory_app(6);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(3));
    }
    dispatch_viewer_events(&mut app, &[press(egui::Key::G, Some(egui::Key::G))], ms(0));
    dispatch_viewer_events(
        &mut app,
        &[repeat_key_event(egui::Key::G, Some(egui::Key::G))],
        ms(100),
    );
    let (changed, _) = dispatch_viewer_events(
        &mut app,
        &[press(egui::Key::G, Some(egui::Key::G))],
        ms(200),
    );
    assert!(changed);
    assert_eq!(requested_position(&app).slice, 5);

    // A standalone repeat does not start a pair either.
    let mut app = directory_app(6);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(3));
    }
    dispatch_viewer_events(
        &mut app,
        &[repeat_key_event(egui::Key::G, Some(egui::Key::G))],
        ms(0),
    );
    let (changed, _) = dispatch_viewer_events(
        &mut app,
        &[press(egui::Key::G, Some(egui::Key::G))],
        ms(100),
    );
    assert!(!changed);
    assert_eq!(requested_position(&app).slice, 3);
}

#[test]
fn gg_respects_pointer_order_within_one_frame() {
    for event in [
        wheel(1.0, egui::Modifiers::NONE),
        pointer_button(egui::Pos2::ZERO, egui::PointerButton::Primary, true),
    ] {
        let mut app = directory_app(8);
        let g = press(egui::Key::G, Some(egui::Key::G));
        let events = [g.clone(), event, g.clone()];
        dispatch_viewer_events(&mut app, &events, ms(10));
        app.process_pointer_events(&events, ms(10));
        // The pointer interrupts the old pair, not the new one.
        assert_eq!(app.gg_prefix, Some(ms(10)));
        dispatch_viewer_events(&mut app, &[g], ms(50));
        assert_eq!(app.gg_prefix, None);
        assert_eq!(requested_position(&app).slice, 7);
    }
}

#[test]
fn gg_prefix_breaks_on_other_key_wheel_click_focus_series_and_modal() {
    let g = press(egui::Key::G, Some(egui::Key::G));

    // Other key press.
    let mut app = directory_app(6);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(3));
    }
    dispatch_viewer_events(&mut app, &[g.clone()], ms(0));
    dispatch_viewer_events(&mut app, &[press(egui::Key::K, Some(egui::Key::K))], ms(10));
    assert_eq!(requested_position(&app).slice, 4);
    let (changed, _) = dispatch_viewer_events(&mut app, &[g.clone()], ms(20));
    assert!(!changed);
    assert_eq!(requested_position(&app).slice, 4);
    dispatch_viewer_events(&mut app, &[g.clone()], ms(30));
    assert_eq!(requested_position(&app).slice, 5);

    // Wheel.
    let mut app = directory_app(6);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(3));
    }
    dispatch_viewer_events(&mut app, &[g.clone()], ms(0));
    dispatch_viewer_events(&mut app, &[wheel(1.0, egui::Modifiers::NONE)], ms(10));
    assert_eq!(requested_position(&app).slice, 4);
    let (changed, _) = dispatch_viewer_events(&mut app, &[g.clone()], ms(20));
    assert!(!changed);
    assert_eq!(requested_position(&app).slice, 4);
    dispatch_viewer_events(&mut app, &[g.clone()], ms(30));
    assert_eq!(requested_position(&app).slice, 5);

    // Click.
    let mut app = directory_app(6);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(3));
    }
    dispatch_viewer_events(&mut app, &[g.clone()], ms(0));
    dispatch_viewer_events(
        &mut app,
        &[pointer_button(
            egui::pos2(20.0, 20.0),
            egui::PointerButton::Primary,
            true,
        )],
        ms(10),
    );
    let (changed, _) = dispatch_viewer_events(&mut app, &[g.clone()], ms(20));
    assert!(!changed);
    assert_eq!(requested_position(&app).slice, 3);
    dispatch_viewer_events(&mut app, &[g.clone()], ms(30));
    assert_eq!(requested_position(&app).slice, 5);

    // Focus loss.
    let mut app = directory_app(6);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(3));
    }
    dispatch_viewer_events(&mut app, &[g.clone()], ms(0));
    dispatch_viewer_events(&mut app, &[egui::Event::WindowFocused(false)], ms(10));
    let (changed, _) = dispatch_viewer_events(&mut app, &[g.clone()], ms(20));
    assert!(!changed);
    assert_eq!(requested_position(&app).slice, 3);
    dispatch_viewer_events(&mut app, &[g.clone()], ms(30));
    assert_eq!(requested_position(&app).slice, 5);

    // Series switch resets the prefix; a later pair works in the new series.
    let mut app = directory_app_with_series(&[5, 4]);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(3));
    }
    dispatch_viewer_events(&mut app, &[g.clone()], ms(0));
    dispatch_viewer_events(
        &mut app,
        &[key_event(
            egui::Key::Period,
            Some(egui::Key::Period),
            true,
            egui::Modifiers::SHIFT,
        )],
        ms(10),
    );
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(1));
    }
    let (changed, _) = dispatch_viewer_events(&mut app, &[g.clone()], ms(20));
    assert!(!changed);
    assert_eq!(requested_position(&app).series, 1);
    assert_eq!(requested_position(&app).slice, 1);
    let (changed, _) = dispatch_viewer_events(&mut app, &[g.clone()], ms(30));
    assert!(changed);
    assert_eq!(requested_position(&app).series, 1);
    assert_eq!(requested_position(&app).slice, 3);

    // Modal opening resets the prefix and blocks g/G while open.
    let ctx = egui::Context::default();
    for (open_key, close_key) in [
        (egui::Key::F12, egui::Key::Escape),
        (egui::Key::F1, egui::Key::F1),
    ] {
        let mut app = directory_app(6);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session_mut().navigate_slice(3));
        }
        let early = app.process_early_input(&[g.clone()], ms(0), &ctx);
        assert!(!early.blocking);
        assert_eq!(app.gg_prefix, Some(ms(0)));
        let open = [press(open_key, Some(open_key))];
        let early = app.process_early_input(&open, ms(10), &ctx);
        assert!(early.blocking);
        assert!(app.gg_prefix.is_none());
        let g_with_shift = [key_event(
            egui::Key::G,
            Some(egui::Key::G),
            true,
            egui::Modifiers::NONE,
        )];
        let early = app.process_early_input(&[g_with_shift[0].clone()], ms(20), &ctx);
        assert!(early.blocking);
        assert_eq!(app.gg_prefix, None);
        let close = [press(close_key, Some(close_key))];
        app.process_early_input(&close, ms(30), &ctx);
        assert!(app.help_modal.is_none());
        assert!(app.settings_modal.is_none());
        app.process_early_input(&[g.clone()], ms(40), &ctx);
        assert_eq!(requested_position(&app).slice, 3);
        app.process_early_input(&[g.clone()], ms(50), &ctx);
        app.sync_directory_now(ms(50), None);
        assert_eq!(requested_position(&app).slice, 5);
    }
}

#[test]
fn gg_on_single_slice_single_file_and_unfinished_request_does_not_flood() {
    // One-slice series: the boundary is already requested, so no new id.
    let mut app = directory_app(1);
    app.sync_directory_now(ms(0), None);
    let id = outstanding_id(&app).expect("initial request");
    let (changed, _) =
        dispatch_viewer_events(&mut app, &[press(egui::Key::G, Some(egui::Key::G))], ms(0));
    assert!(!changed);
    let (changed, _) =
        dispatch_viewer_events(&mut app, &[press(egui::Key::G, Some(egui::Key::G))], ms(10));
    assert!(!changed);
    assert_eq!(requested_position(&app).slice, 0);
    assert_eq!(outstanding_id(&app), Some(id));

    // Single file and synthetic views never track gg at all.
    let ctx = egui::Context::default();
    let frame = FrameState::new();
    let texture = ctx.load_texture(
        "gg-single-test",
        gray_image(&frame),
        egui::TextureOptions::LINEAR,
    );
    app.state = ViewState::Image(LoadedView { frame, texture });
    let parsed = parsed_viewer_events(&[press(egui::Key::G, Some(egui::Key::G))]);
    app.process_viewer_events(&parsed, ms(20));
    assert!(app.gg_prefix.is_none());
    app.process_viewer_events(&parsed, ms(30));
    assert!(app.gg_prefix.is_none());

    // An in-flight request is replaced by exactly one boundary request.
    let mut app = directory_app(6);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(2));
    }
    app.sync_directory_now(ms(0), None);
    let old_id = outstanding_id(&app).expect("old request");
    let (changed, _) =
        dispatch_viewer_events(&mut app, &[press(egui::Key::G, Some(egui::Key::G))], ms(0));
    assert!(!changed);
    let (changed, _) =
        dispatch_viewer_events(&mut app, &[press(egui::Key::G, Some(egui::Key::G))], ms(10));
    assert!(changed);
    let new_id = outstanding_id(&app).expect("boundary request");
    assert_eq!(new_id, old_id + 1);
    assert_eq!(requested_position(&app).slice, 5);
    let image = kddv_native::frame::Image::new(2, 2, [1.0, 1.0], vec![1.0; 4]).unwrap();
    if let ViewState::Directory(directory) = &mut app.state {
        let stale = directory.session_mut().handle_response(
            DecodeResponse {
                generation: 0,
                id: old_id,
                result: Ok(image.clone()),
            },
            8192,
        );
        assert!(matches!(stale, ResponseOutcome::Stale));
        let shown = directory.session_mut().handle_response(
            DecodeResponse {
                generation: 0,
                id: new_id,
                result: Ok(image.clone()),
            },
            8192,
        );
        assert!(matches!(
            shown,
            ResponseOutcome::Shown { position, .. } if position == kddv_native::session::Position { series: 0, slice: 5 }
        ));
        // A late old frame cannot replace the shown target.
        let stale = directory.session_mut().handle_response(
            DecodeResponse {
                generation: 0,
                id: old_id,
                result: Ok(image.clone()),
            },
            8192,
        );
        assert!(matches!(stale, ResponseOutcome::Stale));
        assert_eq!(
            directory
                .session()
                .shown()
                .map(|shown| shown.position.slice),
            Some(5)
        );
    }

    // A late old success also cannot overwrite a target error.
    let mut app = directory_app(6);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(2));
    }
    app.sync_directory_now(ms(0), None);
    let old_id = outstanding_id(&app).expect("old request");
    dispatch_viewer_events(&mut app, &[press(egui::Key::G, Some(egui::Key::G))], ms(0));
    dispatch_viewer_events(&mut app, &[press(egui::Key::G, Some(egui::Key::G))], ms(10));
    let new_id = outstanding_id(&app).expect("boundary request");
    if let ViewState::Directory(directory) = &mut app.state {
        let failed = directory.session_mut().handle_response(
            DecodeResponse {
                generation: 0,
                id: new_id,
                result: Err(LoadError::Corrupt),
            },
            8192,
        );
        assert!(matches!(failed, ResponseOutcome::Failed { .. }));
        let stale = directory.session_mut().handle_response(
            DecodeResponse {
                generation: 0,
                id: old_id,
                result: Ok(image),
            },
            8192,
        );
        assert!(matches!(stale, ResponseOutcome::Stale));
        assert_eq!(directory.session().requested_position().slice, 5);
        assert!(directory.session().error_message().is_some());
    }
}

#[test]
fn gg_jump_cancels_autoscroll_and_pointer_capture_and_finishes_trace() {
    let mut app = directory_app(8);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(3));
    }
    app.sync_directory_now(ms(0), None);
    let parsed = parsed_viewer_events(&[press(egui::Key::J, Some(egui::Key::J))]);
    let (changed, owner) = app.process_viewer_events(&parsed, ms(0));
    assert!(changed);
    app.sync_directory_now(ms(0), owner);
    assert!(app.gestures.is_slice_active());
    let start = drag_start(&app);
    app.process_pointer_events(
        &[pointer_button(start, egui::PointerButton::Primary, true)],
        ms(1),
    );
    assert!(app.pointer_gesture.is_some());
    assert!(app.zoom_camera(1, 2));
    assert!(app.pan_camera(1, 0, 1));
    let camera = app.camera();
    app.set_window_slot(WindowSlot::Two);
    app.show_info = false;
    let slice_before_first_g = requested_position(&app).slice;

    dispatch_viewer_events(&mut app, &[press(egui::Key::G, Some(egui::Key::G))], ms(10));
    // A single g changes nothing: hold, capture, camera and slice stay.
    assert!(app.gestures.is_active());
    assert!(app.pointer_gesture.is_some());
    assert_eq!(requested_position(&app).slice, slice_before_first_g);
    assert!(app.scroll_trace.flush().is_empty());

    let (changed, _) =
        dispatch_viewer_events(&mut app, &[press(egui::Key::G, Some(egui::Key::G))], ms(20));
    assert!(changed);
    assert_eq!(requested_position(&app).slice, 7);
    assert!(!app.gestures.is_active());
    assert!(app.gestures.next_due().is_none());
    assert!(app.pointer_gesture.is_none());
    assert_eq!(app.camera(), camera);
    assert_eq!(app.window_slot(), WindowSlot::Two);
    assert!(!app.show_info);
    let summaries = app.scroll_trace.flush();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].steps, 1);
}

#[test]
fn a_accelerates_slice_hold_in_both_orders_and_releases_to_normal_speed() {
    // A pressed before the direction key.
    let mut app = directory_app(10);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(5));
    }
    let parsed = parsed_viewer_events(&[
        press(egui::Key::A, Some(egui::Key::A)),
        press(egui::Key::J, Some(egui::Key::J)),
    ]);
    let (changed, _) = app.process_viewer_events(&parsed, ms(0));
    assert!(changed);
    assert!(app.gestures.accelerated());
    assert_eq!(requested_position(&app).slice, 4);
    assert_eq!(app.auto_scroll_step(ms(7)), Some(ms(1)));
    assert!(app.auto_scroll_step(ms(8)).is_none());
    assert_eq!(requested_position(&app).slice, 3);
    complete_directory_decode(&mut app);
    let release_a = parsed_viewer_events(&[key_event(
        egui::Key::A,
        Some(egui::Key::A),
        false,
        egui::Modifiers::NONE,
    )]);
    app.process_viewer_events(&release_a, ms(10));
    assert!(!app.gestures.accelerated());
    assert_eq!(app.auto_scroll_step(ms(23)), Some(ms(2)));
    assert_eq!(requested_position(&app).slice, 3);
    assert!(app.auto_scroll_step(ms(25)).is_none());
    assert_eq!(requested_position(&app).slice, 2);

    // A pressed while the direction hold is already running.
    let mut app = directory_app(10);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(5));
    }
    let parsed = parsed_viewer_events(&[press(egui::Key::K, Some(egui::Key::K))]);
    let (changed, _) = app.process_viewer_events(&parsed, ms(0));
    assert!(changed);
    assert_eq!(requested_position(&app).slice, 6);
    let parsed = parsed_viewer_events(&[press(egui::Key::A, Some(egui::Key::A))]);
    app.process_viewer_events(&parsed, ms(5));
    assert!(app.gestures.accelerated());
    assert_eq!(app.auto_scroll_step(ms(12)), Some(ms(1)));
    assert_eq!(requested_position(&app).slice, 6);
    assert!(app.auto_scroll_step(ms(13)).is_none());
    assert_eq!(requested_position(&app).slice, 7);
}

#[test]
fn a_works_in_zoom_and_pan_with_ctrl_and_z_and_alone_does_nothing() {
    // Z + A + J zooms and A speeds up the hold; slice never changes.
    let mut app = directory_app(4);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    // Physical A on another layout still selects the accelerator.
    let parsed = parsed_viewer_events(&[
        key_event(
            egui::Key::J,
            Some(egui::Key::A),
            true,
            egui::Modifiers::NONE,
        ),
        key_event(
            egui::Key::Z,
            Some(egui::Key::Z),
            true,
            egui::Modifiers::NONE,
        ),
        key_event(
            egui::Key::J,
            Some(egui::Key::J),
            true,
            egui::Modifiers::NONE,
        ),
    ]);
    let (changed, _) = app.process_viewer_events(&parsed, ms(0));
    assert!(!changed);
    assert_eq!(requested_position(&app).slice, 0);
    assert!(app.camera().zoom() > 1.0);
    let after_press = app.camera();
    assert_eq!(app.auto_scroll_step(ms(7)), Some(ms(1)));
    assert_eq!(app.camera(), after_press);
    assert!(app.auto_scroll_step(ms(8)).is_some());
    assert_ne!(app.camera(), after_press);
    assert_eq!(requested_position(&app).slice, 0);

    // Ctrl + A + H pans and A accelerates; Ctrl+A alone does nothing.
    let mut ctrl = directory_app(4);
    install_viewer_geometry(&mut ctrl, 300.0, 400.0);
    let before = ctrl.camera();
    let parsed = parsed_viewer_events(&[key_event(
        egui::Key::A,
        Some(egui::Key::A),
        true,
        egui::Modifiers::CTRL,
    )]);
    let (changed, _) = ctrl.process_viewer_events(&parsed, ms(0));
    assert!(!changed);
    assert!(ctrl.gestures.accelerated());
    assert!(!ctrl.gestures.is_active());
    assert_eq!(ctrl.camera(), before);
    assert_eq!(requested_position(&ctrl).slice, 0);
    let parsed = parsed_viewer_events(&[key_event(
        egui::Key::H,
        Some(egui::Key::H),
        true,
        egui::Modifiers::CTRL,
    )]);
    let (changed, _) = ctrl.process_viewer_events(&parsed, ms(1));
    assert!(!changed);
    assert_ne!(ctrl.camera().center(), before.center());
    assert_eq!(requested_position(&ctrl).slice, 0);
    assert_eq!(ctrl.auto_scroll_step(ms(8)), Some(ms(1)));

    // Z + A alone does not zoom or slice, and A survives Ctrl mode change.
    let mut z = directory_app(4);
    install_viewer_geometry(&mut z, 300.0, 400.0);
    let before = z.camera();
    let parsed = parsed_viewer_events(&[
        key_event(
            egui::Key::Z,
            Some(egui::Key::Z),
            true,
            egui::Modifiers::NONE,
        ),
        key_event(
            egui::Key::A,
            Some(egui::Key::A),
            true,
            egui::Modifiers::NONE,
        ),
    ]);
    let (changed, _) = z.process_viewer_events(&parsed, ms(0));
    assert!(!changed);
    assert!(z.gestures.z_held());
    assert!(z.gestures.accelerated());
    assert!(!z.gestures.is_active());
    assert_eq!(z.camera(), before);
    let parsed = parsed_viewer_events(&[egui::Event::ModifiersChanged(egui::Modifiers::CTRL)]);
    z.process_viewer_events(&parsed, ms(1));
    assert!(z.gestures.accelerated());
    assert!(z.gestures.z_held(), "Z stays physically held across Ctrl");
}

#[test]
fn shift_h_j_k_l_are_free_and_shift_no_longer_accelerates_others() {
    let mut app = directory_app(8);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.session_mut().navigate_slice(4));
    }
    let fit = app.camera();
    for (at, key) in [
        (0, egui::Key::H),
        (1, egui::Key::J),
        (2, egui::Key::K),
        (3, egui::Key::L),
    ] {
        let events = [
            key_event(key, Some(key), true, egui::Modifiers::SHIFT),
            key_event(key, Some(key), false, egui::Modifiers::SHIFT),
        ];
        let (changed, _) = app.process_viewer_events(&parsed_viewer_events(&events), ms(at));
        assert!(!changed, "{key:?}");
        assert_eq!(requested_position(&app).slice, 4, "{key:?}");
        assert_eq!(app.camera(), fit, "{key:?}");
        assert!(!app.gestures.is_active(), "{key:?}");
    }

    // Shift+ArrowDown still slices, but at the normal 15 ms interval.
    let parsed = parsed_viewer_events(&[key_event(
        egui::Key::ArrowDown,
        Some(egui::Key::ArrowDown),
        true,
        egui::Modifiers::SHIFT,
    )]);
    let (changed, _) = app.process_viewer_events(&parsed, ms(10));
    assert!(changed);
    assert_eq!(requested_position(&app).slice, 5);
    assert_eq!(app.auto_scroll_step(ms(17)), Some(ms(8)));
    assert_eq!(requested_position(&app).slice, 5);
    assert!(app.auto_scroll_step(ms(25)).is_none());
    assert_eq!(requested_position(&app).slice, 6);

    // Shift+= (producing `+`) still zooms; a held + uses the normal rate
    // until A is also held.
    let mut zoom = directory_app(4);
    install_viewer_geometry(&mut zoom, 300.0, 400.0);
    let parsed = parsed_viewer_events(&[key_event(
        egui::Key::Plus,
        Some(egui::Key::Equals),
        true,
        egui::Modifiers::SHIFT,
    )]);
    let (changed, _) = zoom.process_viewer_events(&parsed, ms(0));
    assert!(!changed);
    assert!(zoom.camera().zoom() > 1.0);
    assert_eq!(zoom.auto_scroll_step(ms(8)), Some(ms(7)));
    assert_eq!(requested_position(&zoom).slice, 0);

    // Shift+. / Shift+, still switch series with one request.
    let mut series = directory_app_with_series(&[5, 4]);
    if let ViewState::Directory(directory) = &mut series.state {
        assert!(directory.session_mut().navigate_slice(3));
    }
    let events = [key_event(
        egui::Key::Period,
        Some(egui::Key::Period),
        true,
        egui::Modifiers::SHIFT,
    )];
    let (changed, _) = dispatch_viewer_events(&mut series, &events, ms(0));
    assert!(changed);
    assert_eq!(requested_position(&series).series, 1);
    assert_eq!(requested_position(&series).slice, 0);
    let events = [key_event(
        egui::Key::Comma,
        Some(egui::Key::Comma),
        true,
        egui::Modifiers::SHIFT,
    )];
    let (changed, _) = dispatch_viewer_events(&mut series, &events, ms(10));
    assert!(changed);
    assert_eq!(requested_position(&series).series, 0);
    assert_eq!(requested_position(&series).slice, 0);
}

#[test]
fn a_resets_on_focus_loss_modals_series_and_study_change_but_release_always_clears() {
    let ctx = egui::Context::default();
    let mut app = directory_app_with_series(&[6, 6]);
    install_viewer_geometry(&mut app, 300.0, 400.0);

    let press_a = [press(egui::Key::A, Some(egui::Key::A))];
    let release_a = [key_event(
        egui::Key::A,
        Some(egui::Key::A),
        false,
        egui::Modifiers::NONE,
    )];
    app.process_viewer_events(&parsed_viewer_events(&press_a), ms(0));
    assert!(app.gestures.accelerated());

    // Opening F12 resets A; input while it is open does not set it.
    let f12 = [press(egui::Key::F12, Some(egui::Key::F12))];
    app.process_early_input(&f12, ms(1), &ctx);
    assert!(app.settings_modal.is_some());
    assert!(!app.gestures.accelerated());
    app.process_early_input(&press_a, ms(2), &ctx);
    assert!(!app.gestures.accelerated());
    let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];
    app.process_early_input(&esc, ms(3), &ctx);
    assert!(app.settings_modal.is_none());

    // F1 behaves the same.
    app.process_viewer_events(&parsed_viewer_events(&press_a), ms(4));
    assert!(app.gestures.accelerated());
    let f1 = [press(egui::Key::F1, Some(egui::Key::F1))];
    app.process_early_input(&f1, ms(5), &ctx);
    assert!(app.help_modal.is_some());
    assert!(!app.gestures.accelerated());
    app.process_early_input(&f1, ms(6), &ctx);
    assert!(app.help_modal.is_none());

    // Focus loss resets A, and later releases cannot stick.
    app.process_viewer_events(&parsed_viewer_events(&press_a), ms(7));
    assert!(app.gestures.accelerated());
    app.process_viewer_events(
        &parsed_viewer_events(&[egui::Event::WindowFocused(false)]),
        ms(8),
    );
    assert!(!app.gestures.accelerated());
    app.process_viewer_events(&parsed_viewer_events(&release_a), ms(9));
    assert!(!app.gestures.accelerated());

    // Series switch and returning to picker reset A too.
    app.process_viewer_events(&parsed_viewer_events(&press_a), ms(10));
    assert!(app.gestures.accelerated());
    let next = [key_event(
        egui::Key::Period,
        Some(egui::Key::Period),
        true,
        egui::Modifiers::SHIFT,
    )];
    dispatch_viewer_events(&mut app, &next, ms(11));
    assert!(!app.gestures.accelerated());
    app.process_viewer_events(&parsed_viewer_events(&press_a), ms(12));
    assert!(app.gestures.accelerated());
    app.return_to_picker(&ctx);
    assert!(!app.gestures.accelerated());
}

#[test]
fn n11d_space_fits_2d_after_zoom_pan_and_repeat_keeps_state() {
    let ctx = egui::Context::default();
    let mut app = directory_app(8);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let fit = Camera::fit(300.0, 400.0);
    let slice_before = requested_position(&app).slice;
    let slot_before = app.window_slot();
    assert!(app.zoom_camera(1, 4));
    assert!(app.pan_camera(1, -1, 3));
    assert_ne!(app.camera(), fit);

    // A system key-repeat of Space is ignored by the input parser.
    let repeat = [repeat_key_event(egui::Key::Space, Some(egui::Key::Space))];
    app.process_early_input(&repeat, ms(0), &ctx);
    assert_ne!(app.camera(), fit);

    let space = [press(egui::Key::Space, Some(egui::Key::Space))];
    let early = app.process_early_input(&space, ms(1), &ctx);
    assert!(!early.blocking);
    assert_eq!(app.camera(), fit);
    assert_eq!(requested_position(&app).slice, slice_before);
    assert_eq!(app.window_slot(), slot_before);
    let outstanding = current_outstanding(&app);

    // A second identical Space is a no-op: same fit, no new request/gesture.
    let early = app.process_early_input(&space, ms(2), &ctx);
    assert!(!early.blocking);
    assert_eq!(app.camera(), fit);
    assert_eq!(requested_position(&app).slice, slice_before);
    assert_eq!(app.window_slot(), slot_before);
    assert_eq!(current_outstanding(&app), outstanding);
    assert!(!app.gestures.is_active());
}

#[test]
fn n11d_space_cancels_old_camera_hold_and_pointer_drag() {
    let ctx = egui::Context::default();
    let mut app = directory_app(8);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let fit = Camera::fit(300.0, 400.0);
    let ctrl_l = key_event(
        egui::Key::L,
        Some(egui::Key::L),
        true,
        egui::Modifiers::CTRL,
    );
    app.process_early_input(&[ctrl_l], ms(0), &ctx);
    assert!(app.gestures.is_active());
    assert_ne!(app.camera(), fit);

    let space = [press(egui::Key::Space, Some(egui::Key::Space))];
    app.process_early_input(&space, ms(1), &ctx);
    assert_eq!(app.camera(), fit);
    assert!(!app.gestures.is_active());
    assert!(app.auto_scroll_step(ms(100)).is_none());
    // Releasing the old held key cannot restore or resume its movement.
    app.process_early_input(&[release_key(egui::Key::L)], ms(2), &ctx);
    assert_eq!(app.camera(), fit);
    assert!(!app.gestures.is_active());

    // An in-progress right-button zoom is cancelled before the reset too.
    let centre = app.view_geometry.unwrap().area.center();
    app.process_pointer_events(
        &[pointer_button(centre, egui::PointerButton::Secondary, true)],
        ms(3),
    );
    app.process_pointer_events(
        &[pointer_moved(egui::pos2(centre.x, centre.y - 100.0))],
        ms(4),
    );
    assert_ne!(app.camera(), fit);
    assert!(app.pointer_gesture.is_some());
    app.process_early_input(&space, ms(5), &ctx);
    assert_eq!(app.camera(), fit);
    assert!(app.pointer_gesture.is_none());
    app.process_pointer_events(
        &[pointer_moved(egui::pos2(centre.x, centre.y - 200.0))],
        ms(6),
    );
    assert_eq!(app.camera(), fit);
    app.process_pointer_events(
        &[pointer_button(
            centre,
            egui::PointerButton::Secondary,
            false,
        )],
        ms(7),
    );
    assert_eq!(app.camera(), fit);
}

#[test]
fn n11d_space_is_blocked_in_modals_and_picker() {
    let ctx = egui::Context::default();
    let mut app = directory_app(4);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let fit = Camera::fit(300.0, 400.0);
    assert!(app.zoom_camera(1, 3));
    assert!(app.pan_camera(1, 0, 2));
    let moved = app.camera();
    assert_ne!(moved, fit);
    let space = [press(egui::Key::Space, Some(egui::Key::Space))];

    // F12 modal: Space is swallowed and never fits the viewer below.
    app.open_scroll_settings(ms(0));
    assert!(app.settings_modal.is_some());
    let early = app.process_early_input(&space, ms(1), &ctx);
    assert!(early.blocking);
    assert_eq!(app.camera(), moved);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(2),
        &ctx,
    );
    assert!(app.settings_modal.is_none());

    // F1 help also owns Space.
    app.process_early_input(&[press(egui::Key::F1, Some(egui::Key::F1))], ms(3), &ctx);
    assert!(app.help_modal.is_some());
    let early = app.process_early_input(&space, ms(4), &ctx);
    assert!(early.blocking);
    assert_eq!(app.camera(), moved);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(5),
        &ctx,
    );
    assert!(app.help_modal.is_none());

    // Picker navigation owns its own keys; Space does not reach the viewer.
    app.state = ViewState::Picker;
    app.set_camera(moved);
    let early = app.process_early_input(&space, ms(6), &ctx);
    assert!(!early.blocking);
    assert_eq!(app.camera(), moved);
}
