//! Grid rendering tests for N14c.

use super::common::*;
use crate::*;
use kddv_native::series::{Catalog, FrameRef, Series, StudyDate};
use kddv_native::series_list::compact_series_label;
use kddv_native::view_grid::{GridRect, PlaceDisplay, PlaceRects};
use kddv_native::workspace::Layout;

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
