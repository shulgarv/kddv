//! Grid rendering tests for N14c.

use super::common::*;
use crate::*;
use kddv_native::measure::{EllipseMeasurement, LineMeasurement, Measurement};
use kddv_native::series::{Catalog, FrameRef, Series, StudyDate};
use kddv_native::series_list::{compact_series_label, SeriesKey};
use kddv_native::view_grid::{GridRect, PlaceDisplay, PlaceRects};
use kddv_native::workspace::{Layout, Workspace};

fn image(
    columns: usize,
    rows: usize,
    spacing: [f64; 2],
    value: f64,
    instance: i64,
) -> frame::Image {
    frame::Image::new(columns, rows, spacing, vec![value; columns * rows])
        .expect("valid image")
        .with_instance_number(Some(instance))
}

fn show_place(
    app: &mut KddvApp,
    ctx: &egui::Context,
    place: PlaceId,
    image: frame::Image,
    now: Duration,
) {
    let levels = app.window_levels.clone();
    let (id, slot, values, outcome) = {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        let session = directory.workspace.place_mut(place).session_mut();
        let request = session.sync().expect("decode request");
        let outcome = session.handle_response(
            DecodeResponse {
                generation: request.generation,
                id: request.id,
                result: Ok(image),
            },
            8192,
        );
        assert!(matches!(&outcome, ResponseOutcome::Shown { .. }));
        let choice = directory.workspace.place(place).window_choice();
        (request.id, choice.preset(), choice.values(&levels), outcome)
    };
    app.apply_decode_outcome_for_place(ctx, place, id, outcome, slot, values, now);
}

fn render_places(
    ctx: &egui::Context,
    app: &mut KddvApp,
    screen: egui::Vec2,
    show_info: bool,
) -> PlacesDrawOutcome {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
        ..Default::default()
    };
    let overlay = ToolOverlay::default();
    let window_display = "тест".to_string();
    let mut outcome = None;
    let mut output = ctx.run_ui(input, |ui| {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        let mut options = PlaceDrawOptions {
            show_info,
            compact_labels: true,
            show_zoom_frame: false,
            overlay: &overlay,
            overlays: None,
            info_prefix: None,
            window_display: &window_display,
            actions: None,
        };
        outcome = Some(draw_directory_places(ui, directory, &mut options));
    });
    output.textures_delta.clear();
    outcome.expect("places drawn")
}

fn grid_app(series_frames: &[usize]) -> KddvApp {
    let mut app = directory_app_with_series(series_frames);
    let ViewState::Directory(directory) = &mut app.state else {
        panic!("not directory");
    };
    assert!(directory.workspace.set_layout(Layout::Grid));
    app
}

fn empty_grid_app(series_frames: &[usize]) -> KddvApp {
    let mut app = directory_app_with_series(series_frames);
    let ViewState::Directory(directory) = &mut app.state else {
        panic!("not directory");
    };
    let catalog = directory.workspace.catalog().clone();
    let mut workspace = Workspace::new(app.generation, catalog);
    assert!(workspace.set_layout(Layout::Grid));
    directory.workspace = workspace;
    directory.shown = None;
    directory.other_views = [None, None, None];
    app
}

fn series_key(app: &KddvApp, series_index: usize) -> SeriesKey {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    SeriesKey::new(&directory.workspace.catalog().series[series_index])
}

fn commit_series_key(app: &mut KddvApp, key: &SeriesKey, now: Duration) {
    app.apply_series_list_action(SeriesListModalAction::Commit(key.clone()), now);
}

fn finish_pending_place(
    app: &mut KddvApp,
    ctx: &egui::Context,
    place: PlaceId,
    result: Result<frame::Image, kddv_native::dicom::LoadError>,
    now: Duration,
) {
    let levels = app.window_levels.clone();
    let (id, slot, values, outcome) = {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        let choice = directory.workspace.place(place).window_choice();
        let session = directory.workspace.place_mut(place).session_mut();
        let id = session.outstanding_id().expect("pending request");
        let generation = session.generation();
        let outcome = session.handle_response(
            DecodeResponse {
                generation,
                id,
                result,
            },
            8192,
        );
        (id, choice.preset(), choice.values(&levels), outcome)
    };
    app.apply_decode_outcome_for_place(ctx, place, id, outcome, slot, values, now);
}

fn place_outstanding(app: &KddvApp, place: PlaceId) -> Option<u64> {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    directory.workspace.place(place).session().outstanding_id()
}

#[test]
fn n14c_grid_geometry_seams_and_zero_area_hit_are_stable() {
    let area = GridRect::new(0.0, 0.0, 900.0, 700.0);
    let order = [PlaceId::ONE, PlaceId::TWO, PlaceId::THREE, PlaceId::FOUR];
    for ppp in [1.0_f32, 1.25, 1.5, 2.0] {
        let rects = PlaceRects::new(area, Layout::Grid, order, PlaceId::ONE, false, ppp);
        let one = rects.rect(PlaceId::ONE).unwrap();
        let two = rects.rect(PlaceId::TWO).unwrap();
        let three = rects.rect(PlaceId::THREE).unwrap();
        let four = rects.rect(PlaceId::FOUR).unwrap();
        assert_eq!(one.min_x, 0.0);
        assert_eq!(four.max_x, 900.0);
        assert_eq!(one.min_y, 0.0);
        assert_eq!(four.max_y, 700.0);
        assert_eq!(one.max_x, two.min_x);
        assert_eq!(one.max_y, three.min_y);
        assert_eq!(three.max_x, four.min_x);
        assert_eq!(two.max_y, four.min_y);
        assert_eq!(rects.hit([one.max_x, 10.0]), Some(PlaceId::TWO));
        assert_eq!(rects.hit([10.0, one.max_y]), Some(PlaceId::THREE));
        assert_eq!(rects.hit([one.max_x, one.max_y]), Some(PlaceId::FOUR));
        assert_eq!(rects.hit([899.0, 699.0]), Some(PlaceId::FOUR));
        assert_eq!(rects.hit([-0.01, 0.0]), None);
        assert_eq!(rects.hit([900.01, 0.0]), None);
    }
    let zero = PlaceRects::new(
        GridRect::new(10.0, 10.0, 10.0, 100.0),
        Layout::Pair,
        order,
        PlaceId::ONE,
        false,
        1.0,
    );
    assert_eq!(zero.hit([10.0, 50.0]), None);
    assert_eq!(zero.rect(PlaceId::ONE), None);
    assert_eq!(zero.rect(PlaceId::TWO), None);
}

#[test]
fn n14c_grid_renders_independent_places_without_foreign_pixels() {
    let ctx = egui::Context::default();
    let mut app = grid_app(&[2, 2, 1]);
    let ViewState::Directory(directory) = &mut app.state else {
        panic!("not directory");
    };
    assert!(directory.workspace.assign_series(PlaceId::TWO, 1));
    assert!(directory.workspace.assign_series(PlaceId::FOUR, 2));
    // Place four is assigned and loading; place three stays empty.
    let _pending = directory
        .workspace
        .place_mut(PlaceId::FOUR)
        .session_mut()
        .sync();
    assert_eq!(
        PlaceDisplay::from_session(directory.workspace.place(PlaceId::THREE).session()),
        PlaceDisplay::Empty
    );
    assert_eq!(
        PlaceDisplay::from_session(directory.workspace.place(PlaceId::FOUR).session()),
        PlaceDisplay::Loading
    );

    let image_one = image(64, 32, [1.0, 2.0], -500.0, 11);
    let image_two = image(40, 80, [1.0, 1.0], 700.0, 22);
    show_place(&mut app, &ctx, PlaceId::ONE, image_one, ms(1));
    show_place(&mut app, &ctx, PlaceId::TWO, image_two, ms(2));

    let ids = {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        [
            directory.view(PlaceId::ONE).expect("one").texture.id(),
            directory.view(PlaceId::TWO).expect("two").texture.id(),
        ]
    };
    assert_ne!(ids[0], ids[1]);
    let pixels_two = {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        directory
            .view(PlaceId::TWO)
            .expect("two")
            .frame
            .pixels()
            .to_vec()
    };

    let screen = egui::vec2(1000.0, 700.0);
    let outcome = render_places(&ctx, &mut app, screen, false);
    let one = outcome.geometries[PlaceId::ONE.index()].expect("one geometry");
    let two = outcome.geometries[PlaceId::TWO.index()].expect("two geometry");
    assert_eq!(outcome.geometries[PlaceId::THREE.index()], None);
    assert_eq!(outcome.geometries[PlaceId::FOUR.index()], None);
    assert_eq!(outcome.active_geometry, Some(one));
    assert_eq!(one.area.min, egui::pos2(0.0, 0.0));
    assert!((one.area.width() - 500.0).abs() < 1.0);
    assert!((one.area.height() - 350.0).abs() < 1.0);
    assert_eq!(one.area.max.x, two.area.min.x);
    assert_eq!(one.area.min.y, two.area.min.y);
    assert_eq!(one.area.max.y, two.area.max.y);
    assert!((two.area.max.x - 1000.0).abs() < 1.0);
    assert!((two.area.max.y - 350.0).abs() < 1.0);

    // Each place fits its own physical proportions into its own rectangle;
    // the two different aspect ratios are not shared between neighbors.
    let aspect_one = one.image_width / one.image_height;
    let aspect_two = two.image_width / two.image_height;
    assert!((aspect_one - 4.0).abs() < 1e-9);
    assert!((aspect_two - 0.5).abs() < 1e-9);
    for (geometry, aspect) in [(one, aspect_one), (two, aspect_two)] {
        let camera = {
            let ViewState::Directory(directory) = &app.state else {
                panic!("not directory");
            };
            let place = if geometry == one {
                PlaceId::ONE
            } else {
                PlaceId::TWO
            };
            directory.workspace.place(place).camera()
        };
        let screen_rect = camera
            .screen_rect(
                geometry.viewport_width(),
                geometry.viewport_height(),
                geometry.image_width,
                geometry.image_height,
            )
            .expect("screen rect");
        assert!(screen_rect.width() > 0.0 && screen_rect.height() > 0.0);
        assert!((screen_rect.width() / screen_rect.height() - aspect).abs() < 1e-6);
        assert!(screen_rect.min[0] >= -1e-6 && screen_rect.min[1] >= -1e-6);
        assert!(screen_rect.max[0] <= geometry.viewport_width() + 1e-6);
        assert!(screen_rect.max[1] <= geometry.viewport_height() + 1e-6);
    }

    // Updating place one does not recreate or repaint place two's texture.
    let image_one_next = image(32, 16, [1.0, 2.0], 900.0, 12);
    {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        assert!(directory
            .workspace
            .place_mut(PlaceId::ONE)
            .session_mut()
            .navigate_slice(1));
    }
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
        ..Default::default()
    };
    let mut updates = Vec::new();
    let levels = app.window_levels.clone();
    let (request_id, slot, values, outcome) = {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        let session = directory.workspace.place_mut(PlaceId::ONE).session_mut();
        let request = session.sync().expect("slice request");
        let outcome = session.handle_response(
            DecodeResponse {
                generation: request.generation,
                id: request.id,
                result: Ok(image_one_next),
            },
            8192,
        );
        let choice = directory.workspace.place(PlaceId::ONE).window_choice();
        (request.id, choice.preset(), choice.values(&levels), outcome)
    };
    app.apply_decode_outcome_for_place(
        &ctx,
        PlaceId::ONE,
        request_id,
        outcome,
        slot,
        values,
        ms(3),
    );
    let mut output = ctx.run_ui(input, |ui| {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        let overlay = ToolOverlay::default();
        let mut options = PlaceDrawOptions {
            show_info: false,
            compact_labels: true,
            show_zoom_frame: false,
            overlay: &overlay,
            overlays: None,
            info_prefix: None,
            window_display: "тест",
            actions: None,
        };
        let _ = draw_directory_places(ui, directory, &mut options);
    });
    for (id, deltas) in output.textures_delta.set.iter() {
        if ids.contains(id) {
            updates.push((*id, deltas.len()));
        }
    }
    output.textures_delta.clear();
    assert!(updates
        .iter()
        .any(|(id, count)| *id == ids[0] && *count > 0));
    assert!(!updates.iter().any(|(id, _)| *id == ids[1]));
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    assert_eq!(directory.view(PlaceId::ONE).unwrap().texture.id(), ids[0]);
    assert_eq!(directory.view(PlaceId::TWO).unwrap().texture.id(), ids[1]);
    assert_eq!(
        directory.view(PlaceId::TWO).unwrap().frame.pixels(),
        pixels_two.as_slice()
    );

    // Awaiting a replacement keeps the previous shown frame and texture;
    // the grid still draws it rather than a placeholder or another place.
    {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        assert!(directory
            .workspace
            .place_mut(PlaceId::TWO)
            .session_mut()
            .navigate_slice(1));
        assert_eq!(
            PlaceDisplay::from_session(directory.workspace.place(PlaceId::TWO).session()),
            PlaceDisplay::Replacing
        );
    }
    let awaiting = render_places(&ctx, &mut app, screen, false);
    assert!(awaiting.geometries[PlaceId::TWO.index()].is_some());
    assert!(awaiting.geometries[PlaceId::ONE.index()].is_some());
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    assert_eq!(directory.view(PlaceId::TWO).unwrap().texture.id(), ids[1]);
    assert_eq!(
        directory.view(PlaceId::TWO).unwrap().frame.pixels(),
        pixels_two.as_slice()
    );
}

#[test]
fn n14c_expanded_and_narrow_grid_keep_active_and_clipping_bounds() {
    let ctx = egui::Context::default();
    let mut app = grid_app(&[1, 1]);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.workspace.assign_series(PlaceId::TWO, 1));
    }
    show_place(
        &mut app,
        &ctx,
        PlaceId::ONE,
        image(20, 10, [1.0, 1.0], 0.0, 1),
        ms(1),
    );
    show_place(
        &mut app,
        &ctx,
        PlaceId::TWO,
        image(10, 20, [1.0, 1.0], 100.0, 2),
        ms(2),
    );

    let narrow = render_places(&ctx, &mut app, egui::vec2(320.0, 260.0), false);
    let one = narrow.geometries[PlaceId::ONE.index()].expect("narrow one");
    let two = narrow.geometries[PlaceId::TWO.index()].expect("narrow two");
    assert!(one.area.width() > 0.0 && one.area.height() > 0.0);
    assert!(two.area.width() > 0.0 && two.area.height() > 0.0);
    assert_eq!(one.area.max.x, two.area.min.x);
    assert!(one.area.min.x >= 0.0 && two.area.max.x <= 320.0 + 0.01);
    assert!(one.area.max.y <= 260.0 + 0.01);

    {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        assert!(directory.workspace.expand());
    }
    let expanded = render_places(&ctx, &mut app, egui::vec2(900.0, 700.0), false);
    let active = expanded.geometries[PlaceId::ONE.index()].expect("expanded active");
    assert_eq!(active.area.min, egui::pos2(0.0, 0.0));
    assert!((active.area.width() - 900.0).abs() < 1.0);
    assert!((active.area.height() - 700.0).abs() < 1.0);
    assert_eq!(expanded.geometries[PlaceId::TWO.index()], None);
    assert_eq!(expanded.active_geometry, Some(active));
}

#[test]
fn n14c_single_path_keeps_geometry_and_stale_layout_geometry_is_rejected() {
    let ctx = egui::Context::default();
    let mut app = directory_app(1);
    show_place(
        &mut app,
        &ctx,
        PlaceId::ONE,
        image(64, 32, [1.0, 2.0], 0.0, 5),
        ms(1),
    );
    let single = render_places(&ctx, &mut app, egui::vec2(900.0, 720.0), false);
    let geometry = single.geometries[PlaceId::ONE.index()].expect("single geometry");
    assert_eq!(single.active_geometry, Some(geometry));
    assert_eq!(single.geometries[PlaceId::TWO.index()], None);
    assert_eq!(geometry.area.min, egui::pos2(0.0, 0.0));
    assert!((geometry.area.width() - 900.0).abs() < 1.0);
    assert!((geometry.area.height() - 720.0).abs() < 1.0);
    assert!((geometry.image_width / geometry.image_height - 4.0).abs() < 1e-9);

    // Simulate the post-draw geometry state then change the layout: input
    // must not keep using the rectangle from the old 1×1 layout.
    app.view_geometry = Some(geometry);
    app.view_geometries[PlaceId::ONE.index()] = Some(geometry);
    app.view_geometry_layout = Some(Layout::Single);
    assert!(app.active_view_geometry().is_some());
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.workspace.set_layout(Layout::Pair));
    }
    assert_eq!(app.active_view_geometry(), None);

    // A zero-area viewport is not interactive.
    let mut zero = directory_app(1);
    show_place(
        &mut zero,
        &ctx,
        PlaceId::ONE,
        image(4, 4, [1.0, 1.0], 0.0, 1),
        ms(2),
    );
    zero.view_geometry = Some(ViewGeometry {
        area: egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(0.0, 0.0)),
        image_width: 4.0,
        image_height: 4.0,
    });
    assert_eq!(
        zero.pointer_image_pixel(egui::pos2(0.0, 0.0), zero.view_geometry.unwrap()),
        None
    );
}

#[test]
fn n14c_grid_draws_compact_labels_clips_each_image_and_marks_active_place() {
    let ctx = egui::Context::default();
    let mut app = grid_app(&[1, 1]);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.workspace.assign_series(PlaceId::TWO, 1));
    }
    show_place(
        &mut app,
        &ctx,
        PlaceId::ONE,
        image(20, 10, [1.0, 1.0], 0.0, 1),
        ms(1),
    );
    show_place(
        &mut app,
        &ctx,
        PlaceId::TWO,
        image(10, 20, [1.0, 1.0], 100.0, 2),
        ms(2),
    );
    let ids = {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        [
            directory.view(PlaceId::ONE).expect("one").texture.id(),
            directory.view(PlaceId::TWO).expect("two").texture.id(),
        ]
    };
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(900.0, 700.0),
        )),
        ..Default::default()
    };
    let overlay = ToolOverlay::default();
    let window_display = "тест".to_string();
    let mut outcome = None;
    let output = ctx.run_ui(input, |ui| {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        let mut options = PlaceDrawOptions {
            show_info: false,
            compact_labels: true,
            show_zoom_frame: false,
            overlay: &overlay,
            overlays: None,
            info_prefix: None,
            window_display: &window_display,
            actions: None,
        };
        outcome = Some(draw_directory_places(ui, directory, &mut options));
    });
    let outcome = outcome.expect("drawn");
    let one = outcome.geometries[PlaceId::ONE.index()].expect("one geometry");
    let two = outcome.geometries[PlaceId::TWO.index()].expect("two geometry");
    let mut texts = Vec::new();
    let mut image_clips = Vec::new();
    let mut active_frame = false;
    for clipped in &output.shapes {
        match &clipped.shape {
            egui::Shape::Text(text) => texts.push(text.galley.text().to_string()),
            egui::Shape::Mesh(mesh) if ids.contains(&mesh.texture_id) => {
                image_clips.push((mesh.texture_id, clipped.clip_rect));
            }
            egui::Shape::Rect(rect) if (rect.stroke.width - 1.5).abs() < 1e-6 => {
                active_frame = true;
            }
            _ => {}
        }
    }
    let joined = texts.join(" | ");
    assert!(joined.contains("Дата не указана"), "{joined}");
    assert!(joined.contains("Серия 1"), "{joined}");
    assert!(joined.contains("Серия 2"), "{joined}");
    assert!(!joined.contains("study."), "{joined}");
    assert!(!joined.contains("series."), "{joined}");
    assert!(active_frame, "active place frame is drawn");
    assert_eq!(image_clips.len(), 2);
    for (texture, clip) in image_clips {
        let cell = if texture == ids[0] {
            one.area
        } else {
            two.area
        };
        assert!(clip.min.x >= cell.min.x - 0.01 && clip.max.x <= cell.max.x + 0.01);
        assert!(clip.min.y >= cell.min.y - 0.01 && clip.max.y <= cell.max.y + 0.01);
    }
}

#[test]
fn n14c_compact_label_keeps_date_series_and_session_without_uids() {
    let frame =
        |index: usize| FrameRef::file(format!("f{index}.dcm"), format!("sop{index}"), index as f64);
    let series = |study: &str, uid: &str, number: i64, date: Option<&str>| Series {
        study_instance_uid: study.to_string(),
        series_instance_uid: uid.to_string(),
        series_number: Some(number),
        study_date: date
            .map(|date| StudyDate::Date(date.to_string()))
            .unwrap_or(StudyDate::Missing),
        frames: vec![frame(0)],
        ..Series::default()
    };
    let catalog = Catalog {
        series: vec![
            series("study.A", "secret-series-A", 3, Some("20240115")),
            series("study.B", "secret-series-B", 3, Some("20240115")),
            series("study.C", "secret-series-C", 1, None),
        ],
        skipped: 0,
        sources_total: 1,
        sources_failed: 0,
    };
    let first = compact_series_label(&catalog, 0).expect("first");
    let second = compact_series_label(&catalog, 1).expect("second");
    let undated = compact_series_label(&catalog, 2).expect("undated");
    assert!(first.contains("2024-01-15"));
    assert!(first.contains("Серия 3"));
    assert!(first.contains("сеанс 1"));
    assert!(second.contains("2024-01-15"));
    assert!(second.contains("Серия 3"));
    assert!(second.contains("сеанс 2"));
    assert_ne!(first, second);
    assert!(undated.contains("Дата не указана"));
    assert!(undated.contains("сеанс 3"));
    for label in [&first, &second, &undated] {
        assert!(!label.contains("study."));
        assert!(!label.contains("secret-series"));
    }
    assert_eq!(compact_series_label(&catalog, 99), None);
}

#[test]
fn n14d_keyboard_fills_four_places_before_responses_and_moves_focus() {
    let ctx = egui::Context::default();
    let mut app = empty_grid_app(&[2, 2, 2, 2]);
    let s_key = [press(egui::Key::S, Some(egui::Key::S))];
    let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
    let mut step = 0u64;
    for (place, expected_after) in [
        (PlaceId::ONE, PlaceId::TWO),
        (PlaceId::TWO, PlaceId::THREE),
        (PlaceId::THREE, PlaceId::FOUR),
        (PlaceId::FOUR, PlaceId::FOUR),
    ] {
        let before = match &app.state {
            ViewState::Directory(directory) => directory.workspace.active(),
            _ => panic!("not directory"),
        };
        assert_eq!(before, place);
        app.process_early_input(&s_key, ms(step), &ctx);
        step += 1;
        assert!(app.series_list_modal.is_some());
        app.process_early_input(&enter, ms(step), &ctx);
        step += 1;
        assert!(app.series_list_modal.is_none());
        let after = match &app.state {
            ViewState::Directory(directory) => directory.workspace.active(),
            _ => panic!("not directory"),
        };
        assert_eq!(after, expected_after);
    }

    {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        for place in PlaceId::ALL {
            let place_ref = directory.workspace.place(place);
            assert_eq!(place_ref.session().assigned_series(), Some(0));
            assert!(place_ref.session().is_loading());
            assert!(place_ref.session().shown().is_none());
            assert!(place_ref.session().outstanding_id().is_some());
            assert_eq!(
                PlaceDisplay::from_session(place_ref.session()),
                PlaceDisplay::Loading
            );
        }
    }

    // Re-selecting the current series closes the list without another request.
    let outstanding_before = place_outstanding(&app, PlaceId::FOUR).expect("four pending");
    let revision_before = match &app.state {
        ViewState::Directory(directory) => directory
            .workspace
            .place(PlaceId::FOUR)
            .assignment_revision(),
        _ => panic!("not directory"),
    };
    app.process_early_input(&s_key, ms(step), &ctx);
    step += 1;
    app.process_early_input(&enter, ms(step), &ctx);
    step += 1;
    assert!(app.series_list_modal.is_none());
    assert_eq!(
        place_outstanding(&app, PlaceId::FOUR),
        Some(outstanding_before)
    );
    let revision_after = match &app.state {
        ViewState::Directory(directory) => directory
            .workspace
            .place(PlaceId::FOUR)
            .assignment_revision(),
        _ => panic!("not directory"),
    };
    assert_eq!(revision_after, revision_before);

    // Out-of-order success responses do not move focus away from place four.
    for (offset, place) in [PlaceId::FOUR, PlaceId::ONE, PlaceId::THREE, PlaceId::TWO]
        .into_iter()
        .enumerate()
    {
        finish_pending_place(
            &mut app,
            &ctx,
            place,
            Ok(image(
                8,
                8,
                [1.0, 1.0],
                100.0 + offset as f64,
                place.index() as i64 + 1,
            )),
            ms(step),
        );
        step += 1;
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        assert_eq!(directory.workspace.active(), PlaceId::FOUR);
        assert_eq!(
            directory
                .workspace
                .place(place)
                .session()
                .shown()
                .expect("shown")
                .position
                .series,
            0
        );
        assert!(directory.view(place).is_some());
    }
}

#[test]
fn n14d_replacement_keeps_old_view_rolls_back_and_retries() {
    let ctx = egui::Context::default();
    let mut app = grid_app(&[2, 2, 1]);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.workspace.assign_series(PlaceId::TWO, 1));
    }
    show_place(
        &mut app,
        &ctx,
        PlaceId::ONE,
        image(64, 32, [1.0, 2.0], -500.0, 11),
        ms(1),
    );
    show_place(
        &mut app,
        &ctx,
        PlaceId::TWO,
        image(40, 40, [1.0, 1.0], 700.0, 22),
        ms(2),
    );
    let key0 = series_key(&app, 0);
    let key1 = series_key(&app, 1);
    let (camera_before, window_before) = {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        let place = directory.workspace.place_mut(PlaceId::ONE);
        place
            .camera_mut()
            .zoom_by_factor(2.0, 100.0, 100.0, 100.0, 100.0, [50.0, 50.0]);
        assert!(place.set_manual_window(WindowValues::new(800, 100).unwrap()));
        (place.camera(), place.window_choice())
    };
    let pixels_before = {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        directory
            .view(PlaceId::ONE)
            .expect("one view")
            .frame
            .pixels()
            .to_vec()
    };
    let info_before = app.current_info_prefix();
    assert_eq!(app.shown_series_key_for(PlaceId::ONE), Some(key0.clone()));
    assert_eq!(app.shown_series_key_for(PlaceId::TWO), Some(key1.clone()));
    assert_eq!(app.shown_series_key_for(PlaceId::THREE), None);

    app.apply_ui_action(UiAction::OpenSeriesListAt(PlaceId::ONE), &ctx);
    let dialog = app.series_list_modal.as_ref().expect("list");
    assert_eq!(dialog.target.place, PlaceId::ONE);
    assert_eq!(dialog.target.generation, app.generation);
    assert_eq!(dialog.model.focused_key(), Some(key0.clone()));
    commit_series_key(&mut app, &key1, ms(10));

    let pending = place_outstanding(&app, PlaceId::ONE).expect("pending replacement");
    {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        let place = directory.workspace.place(PlaceId::ONE);
        assert_eq!(place.session().requested().expect("requested").series, 1);
        assert_eq!(place.session().shown().expect("shown").position.series, 0);
        assert_eq!(place.session().assigned_series(), Some(1));
        assert_eq!(place.camera(), camera_before);
        assert_eq!(place.window_choice(), window_before);
        assert_eq!(
            PlaceDisplay::from_session(place.session()),
            PlaceDisplay::Replacing
        );
        assert_eq!(
            directory
                .view(PlaceId::ONE)
                .expect("old view")
                .frame
                .pixels(),
            pixels_before.as_slice()
        );
    }
    assert_eq!(app.current_info_prefix(), info_before);
    assert_eq!(app.shown_series_key_for(PlaceId::ONE), Some(key0.clone()));

    // Selecting the committed series again cancels the pending replacement.
    let revision_before_cancel = match &app.state {
        ViewState::Directory(directory) => directory
            .workspace
            .place(PlaceId::ONE)
            .assignment_revision(),
        _ => panic!("not directory"),
    };
    app.apply_ui_action(UiAction::OpenSeriesListAt(PlaceId::ONE), &ctx);
    commit_series_key(&mut app, &key0, ms(11));
    let revision_after_cancel = match &app.state {
        ViewState::Directory(directory) => directory
            .workspace
            .place(PlaceId::ONE)
            .assignment_revision(),
        _ => panic!("not directory"),
    };
    assert!(revision_after_cancel > revision_before_cancel);
    assert!(place_outstanding(&app, PlaceId::ONE).is_none());
    {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        let place = directory.workspace.place(PlaceId::ONE);
        assert_eq!(place.session().requested().expect("requested").series, 0);
        assert_eq!(place.session().shown().expect("shown").position.series, 0);
        assert_eq!(place.session().assigned_series(), Some(0));
        assert_eq!(place.session().error_message(), None);
        assert_eq!(place.camera(), camera_before);
        assert_eq!(place.window_choice(), window_before);
    }
    let stale = {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        let session = directory.workspace.place_mut(PlaceId::ONE).session_mut();
        let generation = session.generation();
        session.handle_response(
            DecodeResponse {
                generation,
                id: pending,
                result: Ok(image(8, 8, [1.0, 1.0], 1.0, 1)),
            },
            8192,
        )
    };
    assert!(matches!(stale, ResponseOutcome::Stale));

    // Failure rolls back to the old series while keeping its shown frame.
    app.apply_ui_action(UiAction::OpenSeriesListAt(PlaceId::ONE), &ctx);
    commit_series_key(&mut app, &key1, ms(12));
    let failed_id = place_outstanding(&app, PlaceId::ONE).expect("replacement pending");
    assert!(failed_id > pending);
    finish_pending_place(
        &mut app,
        &ctx,
        PlaceId::ONE,
        Err(LoadError::Corrupt),
        ms(13),
    );
    {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        let place = directory.workspace.place(PlaceId::ONE);
        assert_eq!(place.session().requested().expect("requested").series, 0);
        assert_eq!(place.session().shown().expect("shown").position.series, 0);
        assert_eq!(place.session().assigned_series(), Some(0));
        assert_eq!(
            place.session().error_message(),
            Some(LoadError::Corrupt.message())
        );
        assert_eq!(place.camera(), camera_before);
        assert_eq!(place.window_choice(), window_before);
        assert_eq!(
            PlaceDisplay::from_session(place.session()),
            PlaceDisplay::Replacing
        );
        assert_eq!(
            directory
                .view(PlaceId::ONE)
                .expect("old view kept")
                .frame
                .pixels(),
            pixels_before.as_slice()
        );
    }
    assert_eq!(app.current_info_prefix(), info_before);
    assert_eq!(app.shown_series_key_for(PlaceId::ONE), Some(key0.clone()));

    // Retry the same series and succeed.
    app.apply_ui_action(UiAction::OpenSeriesListAt(PlaceId::ONE), &ctx);
    commit_series_key(&mut app, &key1, ms(14));
    let retry_id = place_outstanding(&app, PlaceId::ONE).expect("retry pending");
    assert!(retry_id > failed_id);
    {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        let place = directory.workspace.place(PlaceId::ONE);
        assert_eq!(place.session().requested().expect("requested").series, 1);
        assert_eq!(place.session().shown().expect("shown").position.series, 0);
        assert_eq!(place.session().error_message(), None);
    }
    finish_pending_place(
        &mut app,
        &ctx,
        PlaceId::ONE,
        Ok(image(32, 32, [1.0, 1.0], 300.0, 33)),
        ms(15),
    );
    {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        let place = directory.workspace.place(PlaceId::ONE);
        assert_eq!(place.session().requested().expect("requested").series, 1);
        assert_eq!(place.session().shown().expect("shown").position.series, 1);
        assert_eq!(place.session().assigned_series(), Some(1));
        assert_eq!(place.session().error_message(), None);
        assert_eq!(
            PlaceDisplay::from_session(place.session()),
            PlaceDisplay::Shown
        );
        assert_eq!(place.window_choice(), window_before);
        assert_ne!(place.camera(), camera_before);
        assert_ne!(
            directory
                .view(PlaceId::ONE)
                .expect("new view")
                .frame
                .pixels(),
            pixels_before.as_slice()
        );
    }
    assert_ne!(app.current_info_prefix(), info_before);
}

#[test]
fn n14d_empty_assignment_failure_rolls_back_with_error_and_retry() {
    let ctx = egui::Context::default();
    let mut app = grid_app(&[2, 2, 2]);
    let key1 = series_key(&app, 1);
    app.apply_ui_action(UiAction::OpenSeriesListAt(PlaceId::TWO), &ctx);
    let dialog = app.series_list_modal.as_ref().expect("list");
    assert_eq!(dialog.target.place, PlaceId::TWO);
    commit_series_key(&mut app, &key1, ms(1));
    let failed_id = place_outstanding(&app, PlaceId::TWO).expect("empty pending");
    {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        assert_eq!(directory.workspace.active(), PlaceId::THREE);
        let place = directory.workspace.place(PlaceId::TWO);
        assert_eq!(place.session().requested().expect("requested").series, 1);
        assert_eq!(place.session().shown(), None);
        assert_eq!(
            PlaceDisplay::from_session(place.session()),
            PlaceDisplay::Loading
        );
    }
    finish_pending_place(&mut app, &ctx, PlaceId::TWO, Err(LoadError::Corrupt), ms(2));
    {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        assert_eq!(directory.workspace.active(), PlaceId::THREE);
        let place = directory.workspace.place(PlaceId::TWO);
        assert_eq!(place.session().requested(), None);
        assert_eq!(place.session().assigned_series(), None);
        assert_eq!(place.session().shown(), None);
        assert_eq!(
            place.session().error_message(),
            Some(LoadError::Corrupt.message())
        );
        assert_eq!(
            PlaceDisplay::from_session(place.session()),
            PlaceDisplay::Failed
        );
        assert!(directory.view(PlaceId::TWO).is_none());
    }

    app.apply_ui_action(UiAction::OpenSeriesListAt(PlaceId::TWO), &ctx);
    commit_series_key(&mut app, &key1, ms(3));
    let retry_id = place_outstanding(&app, PlaceId::TWO).expect("retry pending");
    assert!(retry_id > failed_id);
    finish_pending_place(
        &mut app,
        &ctx,
        PlaceId::TWO,
        Ok(image(16, 16, [1.0, 1.0], 200.0, 7)),
        ms(4),
    );
    {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        assert_eq!(directory.workspace.active(), PlaceId::THREE);
        let place = directory.workspace.place(PlaceId::TWO);
        assert_eq!(place.session().shown().expect("shown").position.series, 1);
        assert_eq!(place.session().error_message(), None);
        assert_eq!(
            PlaceDisplay::from_session(place.session()),
            PlaceDisplay::Shown
        );
        assert!(directory.view(PlaceId::TWO).is_some());
    }

    // F5 with the list still open cancels the generation and closes it.
    app.apply_ui_action(UiAction::OpenSeriesListAt(PlaceId::TWO), &ctx);
    assert!(app.series_list_modal.is_some());
    let generation_before = app.generation;
    let early = app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(5), &ctx);
    assert!(early.blocking);
    assert!(matches!(app.state, ViewState::Picker));
    assert!(app.series_list_modal.is_none());
    assert_eq!(app.generation, generation_before + 1);
    assert_eq!(app.thumbnails.generation(), app.generation);
}

#[test]
fn n14d_series_list_target_generation_place_and_revision_are_fixed_at_open() {
    let mut app = empty_grid_app(&[2, 2]);
    let key1 = series_key(&app, 1);
    app.open_series_list_for(PlaceId::ONE, ms(0));
    let dialog = app.series_list_modal.as_ref().expect("list");
    assert_eq!(dialog.target.place, PlaceId::ONE);
    assert_eq!(dialog.target.generation, app.generation);
    assert_eq!(dialog.target.assignment_revision, 0);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.workspace.assign_series(PlaceId::ONE, 0));
    }
    commit_series_key(&mut app, &key1, ms(1));
    assert!(app.series_list_modal.is_none());
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    let place = directory.workspace.place(PlaceId::ONE);
    assert_eq!(place.session().assigned_series(), Some(0));
    assert_eq!(place.session().requested().expect("requested").series, 0);
    assert!(place.session().outstanding_id().is_none());
}

fn render_places_events(
    ctx: &egui::Context,
    app: &mut KddvApp,
    screen: egui::Vec2,
    show_info: bool,
    events: Vec<egui::Event>,
) -> (PlacesDrawOutcome, Vec<UiAction>) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
        events,
        ..Default::default()
    };
    let overlay = ToolOverlay::default();
    let window_display = "тест".to_string();
    let mut outcome = None;
    let mut actions = Vec::new();
    let mut output = ctx.run_ui(input, |ui| {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        let mut options = PlaceDrawOptions {
            show_info,
            compact_labels: true,
            show_zoom_frame: false,
            overlay: &overlay,
            overlays: None,
            info_prefix: None,
            window_display: &window_display,
            actions: Some(&mut actions),
        };
        outcome = Some(draw_directory_places(ui, directory, &mut options));
    });
    output.textures_delta.clear();
    let outcome = outcome.expect("places drawn");
    install_rendered_places(app, &outcome);
    (outcome, actions)
}

fn install_rendered_places(app: &mut KddvApp, outcome: &PlacesDrawOutcome) {
    let (layout, expanded) = match &app.state {
        ViewState::Directory(directory) => {
            (directory.workspace.layout(), directory.workspace.expanded())
        }
        _ => (Layout::Single, false),
    };
    app.view_geometry = outcome.active_geometry;
    app.view_geometries = outcome.geometries;
    app.view_geometry_layout = Some(layout);
    app.view_geometry_expanded = expanded;
    app.view_place_rects = outcome.rects;
    app.pointer_map = outcome.pointer_map.clone();
}

fn grid_center(app: &KddvApp, place: PlaceId) -> egui::Pos2 {
    let rect = app
        .view_place_rects
        .as_ref()
        .and_then(|rects| rects.rect(place))
        .expect("place rect");
    egui::pos2(
        ((rect.min_x + rect.max_x) * 0.5) as f32,
        ((rect.min_y + rect.max_y) * 0.5) as f32,
    )
}

fn action_center(app: &KddvApp, action: PointerAction) -> egui::Pos2 {
    let region = app
        .pointer_map
        .regions()
        .iter()
        .find(|region| matches!(region.kind, PointerRegionKind::Action(found) if found == action))
        .expect("action region");
    egui::pos2(
        ((region.rect.min_x + region.rect.max_x) * 0.5) as f32,
        ((region.rect.min_y + region.rect.max_y) * 0.5) as f32,
    )
}

fn active_place(app: &KddvApp) -> PlaceId {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    directory.workspace.active()
}

fn place_expanded(app: &KddvApp) -> bool {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    directory.workspace.expanded()
}

fn place_layout(app: &KddvApp) -> Layout {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    directory.workspace.layout()
}

fn place_requested(app: &KddvApp, place: PlaceId) -> Option<(usize, usize)> {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    directory
        .workspace
        .place(place)
        .session()
        .requested()
        .map(|position| (position.series, position.slice))
}

fn chooser_click(
    ctx: &egui::Context,
    screen: egui::Rect,
    target: egui::Pos2,
) -> LayoutChooserModalAction {
    let mut action = LayoutChooserModalAction::None;
    let frames = [
        // The first Area pass is a sizing pass; give it one frame before the
        // hover/press/release sequence so the buttons are hit-testable.
        Vec::new(),
        vec![pointer_moved(target)],
        vec![
            pointer_moved(target),
            pointer_button(target, egui::PointerButton::Primary, true),
        ],
        vec![
            pointer_moved(target),
            pointer_button(target, egui::PointerButton::Primary, false),
        ],
    ];
    for events in frames {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ui| {
                let step = draw_layout_chooser(ui.ctx(), Layout::Grid);
                if step != LayoutChooserModalAction::None {
                    action = step;
                }
            },
        );
        output.textures_delta.clear();
    }
    action
}

#[test]
fn n14e_layout_chooser_keys_presets_and_mouse_share_one_route() {
    let ctx = egui::Context::default();
    let mut app = grid_app(&[1, 1]);
    let v = [press(egui::Key::V, Some(egui::Key::V))];
    let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
    let early = app.process_early_input(&v, ms(0), &ctx);
    assert!(early.blocking);
    assert!(app.view_route.chooser_open());

    // While chooser owns input, H/L and Enter stay blocked behind it.
    let before = active_place(&app);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(1), &ctx);
    assert_eq!(active_place(&app), before);
    app.process_early_input(&enter, ms(2), &ctx);
    assert!(!place_expanded(&app));
    assert!(app.view_route.chooser_open());

    // 3 is not a layout choice and keeps the chooser open.
    app.process_early_input(
        &[press(egui::Key::Num3, Some(egui::Key::Num3))],
        ms(3),
        &ctx,
    );
    assert!(app.view_route.chooser_open());
    assert_eq!(place_layout(&app), Layout::Grid);
    app.process_early_input(
        &[press(egui::Key::Num2, Some(egui::Key::Num2))],
        ms(4),
        &ctx,
    );
    assert!(!app.view_route.chooser_open());
    assert_eq!(place_layout(&app), Layout::Pair);

    // Without V the digits remain W/C presets.
    app.process_early_input(
        &[press(egui::Key::Num3, Some(egui::Key::Num3))],
        ms(5),
        &ctx,
    );
    assert_eq!(app.window_slot(), WindowSlot::Three);
    assert_eq!(place_layout(&app), Layout::Pair);

    // Esc and background cancel without changing layout or closing the app.
    app.process_early_input(&v, ms(6), &ctx);
    let early = app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(7),
        &ctx,
    );
    assert!(early.blocking);
    assert!(!early.close_window);
    assert!(!app.view_route.chooser_open());
    assert_eq!(place_layout(&app), Layout::Pair);

    // Explicit same-layout choice from expansion finishes the expansion.
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.workspace.set_layout(Layout::Grid));
        assert!(directory.workspace.expand());
    }
    app.process_early_input(&v, ms(8), &ctx);
    app.process_early_input(
        &[press(egui::Key::Num4, Some(egui::Key::Num4))],
        ms(9),
        &ctx,
    );
    assert_eq!(place_layout(&app), Layout::Grid);
    assert!(!place_expanded(&app));

    // Mouse click in the real egui chooser reaches the same layout action.
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 720.0));
    let geometry = layout_chooser_geometry(screen);
    let target = geometry
        .buttons
        .iter()
        .find(|(layout, _)| *layout == Layout::Single)
        .expect("single button")
        .1
        .center();
    assert_eq!(
        chooser_click(&ctx, screen, target),
        LayoutChooserModalAction::Choose(Layout::Single)
    );
    assert_eq!(
        chooser_click(&ctx, screen, egui::pos2(8.0, 8.0)),
        LayoutChooserModalAction::Cancel
    );
    // After choosing Single, layouts stay available for the catalog.
    app.choose_layout(Layout::Single, ms(10));
    assert!(app.layout_commands_available());
    let early = app.process_early_input(&v, ms(11), &ctx);
    assert!(early.blocking);
    assert!(app.view_route.chooser_open());
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(12),
        &ctx,
    );
    assert!(!app.view_route.chooser_open());
    assert_eq!(place_layout(&app), Layout::Single);

    // A fresh 1×1 catalog reaches the same layout chooser from the start.
    let mut single = directory_app(1);
    let early = single.process_early_input(&v, ms(13), &ctx);
    assert!(early.blocking);
    assert!(single.view_route.chooser_open());
    assert_eq!(place_layout(&single), Layout::Single);
}

#[test]
fn n14e_focus_expand_and_mouse_compact_actions_match_keyboard() {
    let ctx = egui::Context::default();
    let mut app = grid_app(&[2, 2]);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.workspace.assign_series(PlaceId::TWO, 1));
    }
    show_place(
        &mut app,
        &ctx,
        PlaceId::ONE,
        image(16, 16, [1.0, 1.0], 0.0, 1),
        ms(0),
    );
    show_place(
        &mut app,
        &ctx,
        PlaceId::TWO,
        image(16, 16, [1.0, 1.0], 100.0, 2),
        ms(1),
    );
    let l = [press(egui::Key::L, Some(egui::Key::L))];
    let h = [press(egui::Key::H, Some(egui::Key::H))];
    let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];

    // H/L visits visible places including empty ones.
    assert_eq!(active_place(&app), PlaceId::ONE);
    app.process_early_input(&l, ms(2), &ctx);
    assert_eq!(active_place(&app), PlaceId::TWO);
    app.process_early_input(&l, ms(3), &ctx);
    assert_eq!(active_place(&app), PlaceId::THREE);
    app.process_early_input(&h, ms(4), &ctx);
    assert_eq!(active_place(&app), PlaceId::TWO);

    // Enter expands an active filled place and returns from expansion.
    app.process_early_input(&enter, ms(5), &ctx);
    assert!(place_expanded(&app));
    assert_eq!(active_place(&app), PlaceId::TWO);
    let order = match &app.state {
        ViewState::Directory(directory) => directory.workspace.order(),
        _ => panic!("not directory"),
    };
    // Expanded H/L visits only filled places of this grid and never reorders.
    app.process_early_input(&l, ms(6), &ctx);
    assert_eq!(active_place(&app), PlaceId::ONE);
    app.process_early_input(&l, ms(7), &ctx);
    assert_eq!(active_place(&app), PlaceId::TWO);
    match &app.state {
        ViewState::Directory(directory) => assert_eq!(directory.workspace.order(), order),
        _ => panic!("not directory"),
    }
    app.process_early_input(&enter, ms(8), &ctx);
    assert!(!place_expanded(&app));
    assert_eq!(active_place(&app), PlaceId::TWO);

    // Empty active cannot expand.
    app.process_early_input(&l, ms(9), &ctx);
    assert_eq!(active_place(&app), PlaceId::THREE);
    app.process_early_input(&enter, ms(10), &ctx);
    assert!(!place_expanded(&app));

    // Mouse click focuses and compact frame actions use the same route.
    let screen = egui::vec2(900.0, 700.0);
    render_places_events(&ctx, &mut app, screen, false, Vec::new());
    let two_center = grid_center(&app, PlaceId::TWO);
    app.process_early_input(
        &[
            pointer_moved(two_center),
            pointer_button(two_center, egui::PointerButton::Primary, true),
        ],
        ms(11),
        &ctx,
    );
    app.process_early_input(
        &[pointer_button(
            two_center,
            egui::PointerButton::Primary,
            false,
        )],
        ms(12),
        &ctx,
    );
    assert_eq!(active_place(&app), PlaceId::TWO);

    // Hover alone never changes focus, even over a compact frame control.
    let one_center = grid_center(&app, PlaceId::ONE);
    render_places_events(
        &ctx,
        &mut app,
        screen,
        false,
        vec![pointer_moved(one_center)],
    );
    assert_eq!(active_place(&app), PlaceId::TWO);

    app.process_early_input(&h, ms(13), &ctx);
    assert_eq!(active_place(&app), PlaceId::ONE);
    let one_center = grid_center(&app, PlaceId::ONE);
    render_places_events(
        &ctx,
        &mut app,
        screen,
        false,
        vec![pointer_moved(one_center)],
    );
    let expand = action_center(&app, PointerAction::ExpandPlace(PlaceId::ONE));
    app.process_early_input(
        &[
            pointer_moved(expand),
            pointer_button(expand, egui::PointerButton::Primary, true),
        ],
        ms(14),
        &ctx,
    );
    assert_eq!(active_place(&app), PlaceId::ONE);
    assert!(place_expanded(&app));
    // One event is one action: the release does not repeat or scroll.
    app.process_early_input(
        &[pointer_button(expand, egui::PointerButton::Primary, false)],
        ms(15),
        &ctx,
    );
    assert!(place_expanded(&app));
    assert_eq!(place_requested(&app, PlaceId::ONE), Some((0, 0)));

    // Expanded return action collapses keeping focus.
    let active_center = grid_center(&app, PlaceId::ONE);
    render_places_events(
        &ctx,
        &mut app,
        screen,
        false,
        vec![pointer_moved(active_center)],
    );
    let collapse = action_center(&app, PointerAction::ToggleExpand);
    app.process_early_input(
        &[
            pointer_moved(collapse),
            pointer_button(collapse, egui::PointerButton::Primary, true),
        ],
        ms(16),
        &ctx,
    );
    app.process_early_input(
        &[pointer_button(
            collapse,
            egui::PointerButton::Primary,
            false,
        )],
        ms(17),
        &ctx,
    );
    assert!(!place_expanded(&app));
    assert_eq!(active_place(&app), PlaceId::ONE);

    // Mouse transition action and keyboard H/L produce the same focus cycle.
    render_places_events(&ctx, &mut app, screen, false, Vec::new());
    let one_center = grid_center(&app, PlaceId::ONE);
    render_places_events(
        &ctx,
        &mut app,
        screen,
        false,
        vec![pointer_moved(one_center)],
    );
    let next = action_center(&app, PointerAction::FocusStep(1));
    app.process_early_input(
        &[
            pointer_moved(next),
            pointer_button(next, egui::PointerButton::Primary, true),
        ],
        ms(18),
        &ctx,
    );
    assert_eq!(active_place(&app), PlaceId::TWO);
    app.process_early_input(&h, ms(19), &ctx);
    assert_eq!(active_place(&app), PlaceId::ONE);

    // 1×1 never switches hidden windows.
    let mut single = directory_app(1);
    if let ViewState::Directory(directory) = &mut single.state {
        assert!(directory.workspace.assign_series(PlaceId::TWO, 0));
    }
    single.process_early_input(&l, ms(20), &ctx);
    single.process_early_input(&h, ms(21), &ctx);
    assert_eq!(active_place(&single), PlaceId::ONE);
}

#[test]
fn n14e_priority_modals_tool_and_modifiers_stay_above_grid() {
    let ctx = egui::Context::default();
    let mut app = grid_app(&[2, 2]);
    show_place(
        &mut app,
        &ctx,
        PlaceId::ONE,
        image(16, 16, [1.0, 1.0], 0.0, 1),
        ms(0),
    );
    let screen = egui::vec2(900.0, 700.0);
    render_places_events(&ctx, &mut app, screen, false, Vec::new());
    assert_eq!(active_place(&app), PlaceId::ONE);

    // Ctrl+H/L pans instead of moving grid focus.
    let camera_before = app.camera();
    app.process_early_input(
        &[key_event(
            egui::Key::L,
            Some(egui::Key::L),
            true,
            egui::Modifiers::CTRL,
        )],
        ms(1),
        &ctx,
    );
    assert_eq!(active_place(&app), PlaceId::ONE);
    assert_ne!(app.camera(), camera_before);
    app.process_early_input(
        &[key_event(
            egui::Key::H,
            Some(egui::Key::H),
            true,
            egui::Modifiers::CTRL,
        )],
        ms(2),
        &ctx,
    );
    assert_eq!(active_place(&app), PlaceId::ONE);

    // Shift+H/L is also higher priority than grid focus.
    app.process_early_input(
        &[key_event(
            egui::Key::L,
            Some(egui::Key::L),
            true,
            egui::Modifiers::SHIFT,
        )],
        ms(3),
        &ctx,
    );
    assert_eq!(active_place(&app), PlaceId::ONE);

    // Active tool owns H/L and Enter; grid focus/expansion stay untouched.
    assert!(app.start_tool(ToolKind::Ruler, ms(4)));
    assert!(app.active_tool.is_some());
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(5), &ctx);
    assert_eq!(active_place(&app), PlaceId::ONE);
    assert!(app.active_tool.is_some());
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(6),
        &ctx,
    );
    assert!(!place_expanded(&app));
    app.reset_gestures();

    // Modals and the chooser block Enter/H/L behind them.
    let f1 = [press(egui::Key::F1, Some(egui::Key::F1))];
    app.process_early_input(&f1, ms(7), &ctx);
    assert!(app.help_modal.is_some());
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(8),
        &ctx,
    );
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(9), &ctx);
    assert!(!place_expanded(&app));
    assert_eq!(active_place(&app), PlaceId::ONE);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(10),
        &ctx,
    );
    assert!(app.help_modal.is_none());

    let v = [press(egui::Key::V, Some(egui::Key::V))];
    app.process_early_input(&v, ms(11), &ctx);
    assert!(app.view_route.chooser_open());
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(12),
        &ctx,
    );
    assert!(!place_expanded(&app));
    assert_eq!(active_place(&app), PlaceId::ONE);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(13),
        &ctx,
    );
    assert!(!app.view_route.chooser_open());
}

#[test]
fn n14e_wheel_gesture_capture_label_click_and_focus_loss() {
    let ctx = egui::Context::default();
    let mut app = grid_app(&[2, 2]);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.workspace.assign_series(PlaceId::TWO, 1));
    }
    show_place(
        &mut app,
        &ctx,
        PlaceId::ONE,
        image(24, 24, [1.0, 1.0], 0.0, 1),
        ms(0),
    );
    show_place(
        &mut app,
        &ctx,
        PlaceId::TWO,
        image(24, 24, [1.0, 1.0], 100.0, 2),
        ms(1),
    );
    let screen = egui::vec2(900.0, 700.0);
    render_places_events(&ctx, &mut app, screen, false, Vec::new());
    let one_center = grid_center(&app, PlaceId::ONE);
    let two_center = grid_center(&app, PlaceId::TWO);

    // Wheel over an inactive place activates it and scrolls only that place.
    app.process_early_input(
        &[
            pointer_moved(two_center),
            wheel(-1.0, egui::Modifiers::NONE),
        ],
        ms(2),
        &ctx,
    );
    assert_eq!(active_place(&app), PlaceId::TWO);
    assert_eq!(place_requested(&app, PlaceId::TWO), Some((1, 1)));
    assert_eq!(place_requested(&app, PlaceId::ONE), Some((0, 0)));

    // Clicking a label is blocked from scrolling or moving focus.
    let label_pos = {
        let rect = app
            .view_place_rects
            .as_ref()
            .and_then(|rects| rects.rect(PlaceId::ONE))
            .expect("one rect");
        egui::pos2(rect.min_x as f32 + 12.0, rect.min_y as f32 + 12.0)
    };
    app.process_early_input(
        &[
            pointer_moved(label_pos),
            pointer_button(label_pos, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(label_pos.x, label_pos.y + 160.0)),
        ],
        ms(3),
        &ctx,
    );
    assert_eq!(place_requested(&app, PlaceId::ONE), Some((0, 0)));
    assert_eq!(active_place(&app), PlaceId::TWO);
    app.process_early_input(
        &[pointer_button(
            label_pos,
            egui::PointerButton::Primary,
            false,
        )],
        ms(4),
        &ctx,
    );

    // Gesture started on place one captures it until release even across the
    // boundary; wheel during capture addresses the captured place.
    app.process_early_input(
        &[
            pointer_moved(one_center),
            pointer_button(one_center, egui::PointerButton::Primary, true),
        ],
        ms(5),
        &ctx,
    );
    assert_eq!(active_place(&app), PlaceId::ONE);
    assert_eq!(app.view_route.captured(), Some(PlaceId::ONE));
    app.process_early_input(
        &[pointer_moved(egui::pos2(two_center.x, two_center.y + 80.0))],
        ms(6),
        &ctx,
    );
    assert_eq!(active_place(&app), PlaceId::ONE);
    assert_eq!(place_requested(&app, PlaceId::ONE), Some((0, 1)));
    assert_eq!(place_requested(&app, PlaceId::TWO), Some((1, 1)));
    app.process_early_input(
        &[
            pointer_moved(two_center),
            wheel(-1.0, egui::Modifiers::NONE),
        ],
        ms(7),
        &ctx,
    );
    assert_eq!(active_place(&app), PlaceId::ONE);
    assert_eq!(place_requested(&app, PlaceId::TWO), Some((1, 1)));
    app.process_early_input(
        &[pointer_button(
            two_center,
            egui::PointerButton::Primary,
            false,
        )],
        ms(8),
        &ctx,
    );
    assert_eq!(app.view_route.captured(), None);
    assert_eq!(active_place(&app), PlaceId::ONE);

    // Focus loss interrupts held gestures and W/C anchors.
    app.process_early_input(
        &[pointer_moved(one_center), w_press_on_physical_key()],
        ms(9),
        &ctx,
    );
    assert!(app.w_held);
    assert!(app.w_anchor.is_some());
    assert_eq!(app.view_route.captured(), Some(PlaceId::ONE));
    app.process_early_input(&[egui::Event::WindowFocused(false)], ms(10), &ctx);
    assert!(!app.w_held);
    assert!(app.w_anchor.is_none());
    assert_eq!(app.view_route.captured(), None);
    assert!(!app.gestures.is_active());

    // Changing the target also interrupts holds and anchors.
    app.process_early_input(
        &[pointer_moved(one_center), w_press_on_physical_key()],
        ms(11),
        &ctx,
    );
    assert!(app.w_held);
    assert!(app.w_anchor.is_some());
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(12), &ctx);
    assert_eq!(active_place(&app), PlaceId::TWO);
    assert!(!app.w_held);
    assert!(app.w_anchor.is_none());
    assert_eq!(app.view_route.captured(), None);
}

fn two_date_catalog() -> Catalog {
    let series = |study: &str, uid: &str, number: i64, date: &str, prefix: &str| Series {
        study_instance_uid: study.into(),
        series_instance_uid: uid.into(),
        series_number: Some(number),
        study_date: StudyDate::Date(date.into()),
        frames: vec![
            FrameRef::file(format!("{prefix}0.dcm"), format!("{prefix}.0"), 0.0),
            FrameRef::file(format!("{prefix}1.dcm"), format!("{prefix}.1"), 1.0),
        ],
        ..Series::default()
    };
    Catalog {
        series: vec![
            series("study.old", "series.old", 10, "20240115", "old"),
            series("study.new", "series.new", 10, "20240220", "new"),
        ],
        skipped: 0,
        sources_total: 2,
        sources_failed: 0,
    }
}

fn two_date_grid_app() -> KddvApp {
    let mut app = directory_app(1);
    let ViewState::Directory(directory) = &mut app.state else {
        panic!("not directory");
    };
    let mut workspace = Workspace::new(app.generation, two_date_catalog());
    assert!(workspace.assign_series(PlaceId::ONE, 0));
    assert!(workspace.assign_series(PlaceId::TWO, 1));
    assert!(workspace.set_layout(Layout::Grid));
    directory.workspace = workspace;
    directory.shown = None;
    directory.other_views = [None, None, None];
    app
}

#[test]
fn n14f_two_dates_same_geometry_keep_separate_hu_measurements_and_stats() {
    let ctx = egui::Context::default();
    let mut app = two_date_grid_app();
    let image_old = image(24, 24, [1.0, 1.0], 100.0, 1);
    let image_new = image(24, 24, [1.0, 1.0], 200.0, 2);
    show_place(&mut app, &ctx, PlaceId::ONE, image_old, ms(1));
    show_place(&mut app, &ctx, PlaceId::TWO, image_new, ms(2));

    let key_old = app.frame_key_for_place(PlaceId::ONE).expect("old key");
    let key_new = app.frame_key_for_place(PlaceId::TWO).expect("new key");
    assert_eq!(
        key_old,
        FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 0,
        }
    );
    assert_eq!(
        key_new,
        FrameKey::Series {
            generation: 0,
            series: 1,
            slice: 0,
        }
    );
    assert_ne!(key_old, key_new);

    // Same geometry in two studies must never share HU or measurements.
    let old_hu = {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        directory
            .view(PlaceId::ONE)
            .unwrap()
            .frame
            .image()
            .hu_at(3, 3)
    };
    let new_hu = {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        directory
            .view(PlaceId::TWO)
            .unwrap()
            .frame
            .image()
            .hu_at(3, 3)
    };
    assert_eq!(old_hu, Some(100.0));
    assert_eq!(new_hu, Some(200.0));

    assert!(app.measurements.push(
        key_old,
        Measurement::Line(LineMeasurement::new([1.0, 1.0], [5.0, 1.0]).unwrap())
    ));
    assert!(app.measurements.push(
        key_new,
        Measurement::Line(LineMeasurement::new([2.0, 2.0], [8.0, 2.0]).unwrap())
    ));
    let ellipse = EllipseMeasurement::new([12.0, 12.0], [4.0, 4.0]).unwrap();
    assert!(app
        .measurements
        .push(key_old, Measurement::Ellipse(ellipse)));
    assert!(app
        .measurements
        .push(key_new, Measurement::Ellipse(ellipse)));

    let overlays = app.prepare_directory_overlays();
    assert_eq!(overlays[PlaceId::ONE.index()].fixed.len(), 2);
    assert_eq!(overlays[PlaceId::TWO.index()].fixed.len(), 2);
    assert_eq!(app.ellipse_cache.len(), 2);
    let means: Vec<f64> = app
        .ellipse_cache
        .values()
        .filter_map(|stats| stats.mean)
        .collect();
    assert!(means.iter().any(|mean| (*mean - 100.0).abs() < 1e-9));
    assert!(means.iter().any(|mean| (*mean - 200.0).abs() < 1e-9));

    // Deleting or cancelling in one series/place leaves the other untouched.
    assert!(app.measurements.pop(key_old).is_some());
    let overlays = app.prepare_directory_overlays();
    assert_eq!(overlays[PlaceId::ONE.index()].fixed.len(), 1);
    assert_eq!(overlays[PlaceId::TWO.index()].fixed.len(), 2);
    assert_eq!(app.measurements.get(key_old).len(), 1);
    assert_eq!(app.measurements.get(key_new).len(), 2);
}

#[test]
fn n14f_same_series_two_views_share_measurements_but_not_camera_wc_or_scroll() {
    let ctx = egui::Context::default();
    let mut app = grid_app(&[2]);
    {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        assert!(directory.workspace.assign_series(PlaceId::TWO, 0));
    }
    show_place(
        &mut app,
        &ctx,
        PlaceId::ONE,
        image(32, 32, [1.0, 1.0], 50.0, 1),
        ms(1),
    );
    show_place(
        &mut app,
        &ctx,
        PlaceId::TWO,
        image(32, 32, [1.0, 1.0], 50.0, 1),
        ms(2),
    );
    let key0 = app.frame_key_for_place(PlaceId::ONE).unwrap();
    assert_eq!(Some(key0), app.frame_key_for_place(PlaceId::TWO));
    assert!(app.measurements.push(
        key0,
        Measurement::Line(LineMeasurement::new([1.0, 1.0], [6.0, 1.0]).unwrap())
    ));
    let overlays = app.prepare_directory_overlays();
    assert_eq!(overlays[PlaceId::ONE.index()].fixed.len(), 1);
    assert_eq!(overlays[PlaceId::TWO.index()].fixed.len(), 1);

    // Camera, preset and manual W/C stay independent per place.
    {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        let one = directory.workspace.place_mut(PlaceId::ONE);
        one.camera_mut()
            .zoom_by_factor(2.0, 32.0, 32.0, 32.0, 32.0, [16.0, 16.0]);
        assert!(one.set_preset(WindowSlot::Two));
        assert!(one.set_manual_window(WindowValues::new(800, 100).unwrap()));
    }
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    assert_ne!(
        directory.workspace.place(PlaceId::ONE).camera(),
        directory.workspace.place(PlaceId::TWO).camera()
    );
    assert_eq!(
        directory.workspace.place(PlaceId::TWO).window_choice(),
        WindowChoice::default()
    );
    assert_ne!(
        directory.workspace.place(PlaceId::ONE).window_choice(),
        WindowChoice::default()
    );

    // Scrolling one view changes only its slice and its key.
    {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        assert!(directory
            .workspace
            .place_mut(PlaceId::TWO)
            .session_mut()
            .navigate_slice(1));
    }
    let req = match &mut app.state {
        ViewState::Directory(directory) => directory
            .workspace
            .place_mut(PlaceId::TWO)
            .session_mut()
            .sync()
            .expect("slice 1 request"),
        _ => panic!("not directory"),
    };
    let outcome = {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        directory
            .workspace
            .place_mut(PlaceId::TWO)
            .session_mut()
            .handle_response(
                DecodeResponse {
                    generation: req.generation,
                    id: req.id,
                    result: Ok(image(32, 32, [1.0, 1.0], 50.0, 2)),
                },
                8192,
            )
    };
    let choice = match &app.state {
        ViewState::Directory(directory) => directory.workspace.place(PlaceId::TWO).window_choice(),
        _ => panic!("not directory"),
    };
    app.apply_decode_outcome_for_place(
        &ctx,
        PlaceId::TWO,
        req.id,
        outcome,
        choice.preset(),
        choice.values(&app.window_levels),
        ms(3),
    );
    assert_eq!(place_requested(&app, PlaceId::ONE), Some((0, 0)));
    assert_eq!(place_requested(&app, PlaceId::TWO), Some((0, 1)));
    let key1 = app.frame_key_for_place(PlaceId::TWO).unwrap();
    assert_ne!(key0, key1);
    let overlays = app.prepare_directory_overlays();
    assert_eq!(overlays[PlaceId::ONE.index()].fixed.len(), 1);
    assert_eq!(overlays[PlaceId::TWO.index()].fixed.len(), 0);

    // Returning to the same series/plane reuses the pinned measurement.
    {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        assert!(directory
            .workspace
            .place_mut(PlaceId::TWO)
            .session_mut()
            .navigate_slice(-1));
    }
    let back = match &mut app.state {
        ViewState::Directory(directory) => directory
            .workspace
            .place_mut(PlaceId::TWO)
            .session_mut()
            .sync()
            .expect("return request"),
        _ => panic!("not directory"),
    };
    let back_outcome = {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        directory
            .workspace
            .place_mut(PlaceId::TWO)
            .session_mut()
            .handle_response(
                DecodeResponse {
                    generation: back.generation,
                    id: back.id,
                    result: Ok(image(32, 32, [1.0, 1.0], 50.0, 1)),
                },
                8192,
            )
    };
    let back_choice = match &app.state {
        ViewState::Directory(directory) => directory.workspace.place(PlaceId::TWO).window_choice(),
        _ => panic!("not directory"),
    };
    app.apply_decode_outcome_for_place(
        &ctx,
        PlaceId::TWO,
        back.id,
        back_outcome,
        back_choice.preset(),
        back_choice.values(&app.window_levels),
        ms(4),
    );
    assert_eq!(Some(key0), app.frame_key_for_place(PlaceId::TWO));
    assert_eq!(app.measurements.get(key0).len(), 1);
    assert!(matches!(
        &app.state,
        ViewState::Directory(directory)
            if directory.workspace.place(PlaceId::ONE).session().shown()
                .is_some_and(|shown| shown.position.slice == 0)
    ));
}

#[test]
fn n14f_f2_f12_settings_keep_neighbor_selected_mode_and_manual_window() {
    let dir = TestDir::new("f2-neighbor-mode");
    let ctx = egui::Context::default();
    let mut app = grid_app(&[1, 1]);
    {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        assert!(directory.workspace.assign_series(PlaceId::TWO, 1));
    }
    show_place(
        &mut app,
        &ctx,
        PlaceId::ONE,
        image(16, 16, [1.0, 1.0], 0.0, 1),
        ms(0),
    );
    show_place(
        &mut app,
        &ctx,
        PlaceId::TWO,
        image(16, 16, [1.0, 1.0], 100.0, 2),
        ms(1),
    );
    let neighbor_manual = WindowValues::new(800, 100).unwrap();
    {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        let neighbor = directory.workspace.place_mut(PlaceId::TWO);
        assert!(neighbor.set_preset(WindowSlot::Three));
        assert!(neighbor.set_manual_window(neighbor_manual));
    }

    // F2 changes shared preset definitions and the active place only; the
    // neighbor keeps its selected preset and manual correction.
    let mut dialog = WindowsDialog::new(&app.window_levels);
    dialog.rows[WindowSlot::One.index()].width = "1200".into();
    dialog.rows[WindowSlot::One.index()].center = "200".into();
    app.windows_modal = Some(dialog);
    app.windows_path = Some(dir.path().join("windows.conf"));
    assert!(app.try_apply_windows());
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    assert_eq!(
        directory.workspace.place(PlaceId::ONE).window_choice(),
        WindowChoice::new(WindowSlot::One)
    );
    let neighbor = directory.workspace.place(PlaceId::TWO).window_choice();
    assert_eq!(neighbor.preset(), WindowSlot::Three);
    assert_eq!(neighbor.manual(), Some(neighbor_manual));

    // F12 global display settings also never migrate a neighbor's selected
    // window mode or manual W/C.
    app.viewer_settings.density = DensityMetrics {
        mean: false,
        min: true,
        max: true,
        sd: true,
        area: true,
    };
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    assert_eq!(
        directory
            .workspace
            .place(PlaceId::TWO)
            .window_choice()
            .preset(),
        WindowSlot::Three
    );
    assert_eq!(
        directory
            .workspace
            .place(PlaceId::TWO)
            .window_choice()
            .manual(),
        Some(neighbor_manual)
    );
    assert_eq!(
        directory
            .workspace
            .place(PlaceId::ONE)
            .window_choice()
            .preset(),
        WindowSlot::One
    );
}

#[test]
fn n14f_1x1_grid_icon_and_layout_command_reach_the_chooser() {
    let ctx = egui::Context::default();
    let mut app = directory_app(1);
    show_place(
        &mut app,
        &ctx,
        PlaceId::ONE,
        image(16, 16, [1.0, 1.0], 0.0, 1),
        ms(0),
    );
    let screen = egui::vec2(600.0, 480.0);
    render_places_events(&ctx, &mut app, screen, false, Vec::new());
    assert!(app.pointer_map.regions().iter().any(|region| matches!(
        region.kind,
        PointerRegionKind::Action(PointerAction::OpenLayoutChooser)
    )));
    let icon = action_center(&app, PointerAction::OpenLayoutChooser);
    app.process_early_input(
        &[
            pointer_moved(icon),
            pointer_button(icon, egui::PointerButton::Primary, true),
        ],
        ms(1),
        &ctx,
    );
    assert!(app.view_route.chooser_open());
    assert_eq!(place_layout(&app), Layout::Single);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(2),
        &ctx,
    );
    assert!(!app.view_route.chooser_open());
    let v = [press(egui::Key::V, Some(egui::Key::V))];
    let early = app.process_early_input(&v, ms(3), &ctx);
    assert!(early.blocking);
    assert!(app.view_route.chooser_open());
}

#[test]
fn n14f_target_place_owns_camera_space_wc_tool_and_pointer_hu() {
    let ctx = egui::Context::default();
    let mut app = grid_app(&[2, 2]);
    {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        assert!(directory.workspace.assign_series(PlaceId::TWO, 1));
    }
    show_place(
        &mut app,
        &ctx,
        PlaceId::ONE,
        image(24, 24, [1.0, 1.0], 10.0, 1),
        ms(0),
    );
    show_place(
        &mut app,
        &ctx,
        PlaceId::TWO,
        image(24, 24, [1.0, 1.0], 90.0, 2),
        ms(1),
    );
    let screen = egui::vec2(900.0, 700.0);
    render_places_events(&ctx, &mut app, screen, false, Vec::new());
    let two_center = grid_center(&app, PlaceId::TWO);
    // Wheel/click retargets the place before camera, Space, presets or tools.
    app.process_early_input(
        &[
            pointer_moved(two_center),
            pointer_button(two_center, egui::PointerButton::Primary, true),
        ],
        ms(2),
        &ctx,
    );
    assert_eq!(active_place(&app), PlaceId::TWO);
    app.process_early_input(
        &[pointer_button(
            two_center,
            egui::PointerButton::Primary,
            false,
        )],
        ms(3),
        &ctx,
    );
    let one_camera = {
        let ViewState::Directory(d) = &app.state else {
            panic!("not directory");
        };
        d.workspace.place(PlaceId::ONE).camera()
    };
    app.zoom_camera(1, 1);
    assert_ne!(app.camera(), {
        let ViewState::Directory(d) = &app.state else {
            panic!("not directory");
        };
        d.workspace.place(PlaceId::ONE).camera()
    });
    assert_eq!(
        {
            let ViewState::Directory(d) = &app.state else {
                panic!("not directory");
            };
            d.workspace.place(PlaceId::ONE).camera()
        },
        one_camera
    );
    app.process_early_input(
        &[press(egui::Key::Space, Some(egui::Key::Space))],
        ms(4),
        &ctx,
    );
    assert_eq!(
        app.camera(),
        Camera::fit(
            app.current_image_ref().unwrap().display_width(),
            app.current_image_ref().unwrap().display_height()
        )
    );
    app.process_early_input(
        &[press(egui::Key::Num2, Some(egui::Key::Num2))],
        ms(5),
        &ctx,
    );
    assert_eq!(app.window_slot(), WindowSlot::Two);
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    assert_eq!(
        directory
            .workspace
            .place(PlaceId::ONE)
            .window_choice()
            .preset(),
        WindowSlot::One
    );
    assert_eq!(
        directory
            .workspace
            .place(PlaceId::TWO)
            .window_choice()
            .preset(),
        WindowSlot::Two
    );

    // Active tool draft and measurement belong to the target place/frame.
    assert!(app.start_tool(ToolKind::Ruler, ms(6)));
    let overlays = app.prepare_directory_overlays();
    assert!(overlays[PlaceId::TWO.index()].draft.is_some());
    assert!(overlays[PlaceId::ONE.index()].draft.is_none());
    let two_key = app.current_frame_key().unwrap();
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(7),
        &ctx,
    );
    assert!(app.active_tool.is_none());
    assert!(app.measurements.get(two_key).is_empty());

    // HU under the pointer is read from the targeted place's shown frame.
    let geometry = app.active_view_geometry().expect("target geometry");
    let pixel = app
        .pointer_image_pixel(two_center, geometry)
        .expect("pixel under pointer");
    let columns = app.current_image_ref().unwrap().columns();
    let rows = app.current_image_ref().unwrap().rows();
    let point = measure::clamp_pixel(pixel, columns, rows);
    assert_eq!(
        app.current_image_ref()
            .unwrap()
            .hu_at(point[0] as usize, point[1] as usize),
        Some(90.0)
    );
}
