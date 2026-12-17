//! Info-related binary tests.

use super::common::*;
use crate::*;

#[test]
fn n09d_info_prefix_formats_im_for_directory_and_single_file_without_synthetic() {
    assert_eq!(
        directory_info_prefix(1, 1, 1, 64, Some(1)),
        "Серия 1/1 · Срез 1/64 · Im 1"
    );
    assert_eq!(
        directory_info_prefix(1, 1, 64, 64, Some(64)),
        "Серия 1/1 · Срез 64/64 · Im 64"
    );
    assert_eq!(
        directory_info_prefix(1, 1, 1, 64, Some(64)),
        "Серия 1/1 · Срез 1/64 · Im 64"
    );
    assert_eq!(
        directory_info_prefix(1, 1, 64, 64, Some(1)),
        "Серия 1/1 · Срез 64/64 · Im 1"
    );
    assert_eq!(
        directory_info_prefix(3, 7, 137, 341, Some(205)),
        "Серия 3/7 · Срез 137/341 · Im 205"
    );
    assert_eq!(
        directory_info_prefix(1, 1, 1, 1, None),
        "Серия 1/1 · Срез 1/1 · Im —"
    );
    let file = frame::Image::new(2, 2, [1.0, 1.0], vec![0.0; 4])
        .unwrap()
        .with_instance_number(Some(205));
    assert_eq!(single_file_info_prefix(&file), "Im 205");
    let missing = frame::Image::new(2, 2, [1.0, 1.0], vec![0.0; 4]).unwrap();
    assert_eq!(single_file_info_prefix(&missing), "Im —");
    assert_eq!(frame::synthetic_image().instance_number(), None);
    assert_eq!(im_label(Some(-3)), "Im -3");
    assert_eq!(im_label(Some(0)), "Im 0");
}

#[test]
fn n09d_im_updates_with_shown_image_and_ignores_stale_or_failed_frames() {
    let ctx = egui::Context::default();
    let mut app = directory_app_with_series(&[2]);
    let image0 = frame::Image::new(32, 32, [1.0, 1.0], vec![0.0; 1024])
        .unwrap()
        .with_instance_number(Some(10));
    let image1 = frame::Image::new(32, 32, [1.0, 1.0], vec![0.0; 1024])
        .unwrap()
        .with_instance_number(Some(20));
    let (id0, outcome0) = {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        let request = directory.session_mut().sync().expect("initial request");
        let generation = directory.session().generation();
        let outcome = directory.session_mut().handle_response(
            DecodeResponse {
                generation,
                id: request.id,
                result: Ok(image0.clone()),
            },
            8192,
        );
        (request.id, outcome)
    };
    assert!(matches!(outcome0, ResponseOutcome::Shown { .. }));
    let frame_state = FrameState::from_image(image0);
    let texture = ctx.load_texture(
        "im-frame-0",
        gray_image(&frame_state),
        egui::TextureOptions::LINEAR,
    );
    if let ViewState::Directory(directory) = &mut app.state {
        directory.shown = Some(LoadedView {
            frame: frame_state,
            texture,
        });
    }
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
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 1/2 · Im 10")
    );

    // A pending request for slice 2 exists; an old response must not change
    // the visible image or its Im label.
    let id1 = {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        assert!(directory.session_mut().navigate_slice(1));
        directory.session_mut().sync().expect("slice 2 request").id
    };
    {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        let generation = directory.session().generation();
        assert!(matches!(
            directory.session_mut().handle_response(
                DecodeResponse {
                    generation,
                    id: id0,
                    result: Ok(frame::Image::new(32, 32, [1.0, 1.0], vec![0.0; 1024])
                        .unwrap()
                        .with_instance_number(Some(99))),
                },
                8192,
            ),
            ResponseOutcome::Stale
        ));
    }
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 1/2 · Im 10")
    );

    // The matching response updates image and Im together.
    let outcome1 = {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        let generation = directory.session().generation();
        directory.session_mut().handle_response(
            DecodeResponse {
                generation,
                id: id1,
                result: Ok(image1),
            },
            8192,
        )
    };
    app.apply_decode_outcome(
        &ctx,
        id1,
        outcome1,
        WindowSlot::One,
        default_window_values(WindowSlot::One),
        ms(1),
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 2/2 · Im 20")
    );

    // Failure clears the old pixels and therefore the old Im label too.
    let id2 = {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        assert!(directory.session_mut().navigate_slice(-1));
        directory.session_mut().sync().expect("slice 1 request").id
    };
    let failed = {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        let generation = directory.session().generation();
        directory.session_mut().handle_response(
            DecodeResponse {
                generation,
                id: id2,
                result: Err(LoadError::Corrupt),
            },
            8192,
        )
    };
    app.apply_decode_outcome(
        &ctx,
        id2,
        failed,
        WindowSlot::One,
        default_window_values(WindowSlot::One),
        ms(2),
    );
    assert_eq!(app.current_info_prefix(), None);
    if let ViewState::Directory(directory) = &app.state {
        assert!(directory.shown.is_none());
        assert!(directory.session().shown().is_none());
    }
}
