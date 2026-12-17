//! Temporary series-list behavior tests (N13d).

use super::common::*;
use crate::*;
use kddv_native::series::{Catalog, FrameRef, Series, SliceThickness, StudyDate};
use kddv_native::series_list::SeriesKey;

fn frame_ref(study: &str, uid: &str, index: usize) -> FrameRef {
    FrameRef::file(
        format!("{study}-{uid}-{index}.dcm"),
        format!("sop.{study}.{uid}.{index}"),
        index as f64,
    )
}

fn series(study: &str, uid: &str, number: Option<i64>, frames: usize) -> Series {
    Series {
        study_instance_uid: study.to_string(),
        series_instance_uid: uid.to_string(),
        series_number: number,
        frames: (0..frames).map(|i| frame_ref(study, uid, i)).collect(),
        ..Series::default()
    }
}

fn key(study: &str, uid: &str) -> SeriesKey {
    SeriesKey {
        study_instance_uid: study.to_string(),
        series_instance_uid: uid.to_string(),
    }
}

fn catalog(series: Vec<Series>) -> Catalog {
    Catalog {
        series,
        skipped: 0,
        sources_total: 1,
        sources_failed: 0,
    }
}

fn single_study_catalog() -> Catalog {
    let mut a = series("study.1", "s0", Some(1), 2);
    a.study_date = StudyDate::Date("20240115".into());
    a.series_description = Some("Грудь".into());
    a.slice_thickness = SliceThickness::Uniform(5.0);
    let mut b = series("study.1", "s1", Some(2), 2);
    b.study_date = StudyDate::Date("20240115".into());
    let mut c = series("study.1", "s2", Some(3), 2);
    c.study_date = StudyDate::Date("20240115".into());
    catalog(vec![a, b, c])
}

fn multi_study_catalog() -> Catalog {
    let mut a = series("study.a", "series.1", Some(1), 2);
    a.study_date = StudyDate::Date("20240115".into());
    a.series_description = Some("Артериальная".into());
    a.slice_thickness = SliceThickness::Uniform(1.0);
    let mut a2 = series("study.a", "series.2", Some(2), 1);
    a2.study_date = StudyDate::Date("20240115".into());
    a2.slice_thickness = SliceThickness::Varying;
    let mut b = series("study.b", "series.1", Some(1), 2);
    b.study_date = StudyDate::Date("20240116".into());
    let mut c = series("study.c", "series.1", Some(1), 1);
    c.study_date = StudyDate::Date("20240115".into());
    c.series_description = Some("Венозная".into());
    let mut d = series("study.d", "series.1", Some(1), 4);
    d.study_date = StudyDate::Missing;
    catalog(vec![a, a2, b, c, d])
}

fn load_catalog(ctx: &egui::Context, catalog: Catalog) -> KddvApp {
    let mut app = directory_app(1);
    app.decode_worker = DecodeWorker::spawn(ctx.clone());
    app.apply_loaded_target(ctx, LoadedTarget::Directory(Ok(catalog)));
    app
}

fn install_geometry(app: &mut KddvApp) {
    app.view_geometry = Some(ViewGeometry {
        area: egui::Rect::from_min_size(egui::pos2(10.0, 40.0), egui::vec2(800.0, 600.0)),
        image_width: 32.0,
        image_height: 32.0,
    });
}

#[test]
fn multi_study_catalog_offers_list_grouped_by_study_and_single_study_does_not() {
    let ctx = egui::Context::default();
    let mut single = load_catalog(&ctx, single_study_catalog());
    assert!(single.series_list_modal.is_none());
    let early = single.process_early_input(&[press(egui::Key::S, Some(egui::Key::S))], ms(0), &ctx);
    assert!(early.blocking);
    let dialog = single.series_list_modal.as_ref().expect("S opens list");
    assert_eq!(dialog.model.groups().len(), 1);
    assert_eq!(dialog.model.len(), 3);
    assert_eq!(dialog.model.focused_key(), Some(key("study.1", "s0")));

    let mut multi = load_catalog(&ctx, multi_study_catalog());
    let dialog = multi
        .series_list_modal
        .as_ref()
        .expect("multiple studies offer list right after indexing");
    let groups = dialog.model.groups();
    assert_eq!(
        groups
            .iter()
            .map(|group| group.label.as_str())
            .collect::<Vec<_>>(),
        vec![
            "2024-01-16",
            "2024-01-15 · сеанс 2",
            "2024-01-15 · сеанс 3",
            "Дата не указана · сеанс 4",
        ]
    );
    assert_eq!(groups[0].study_instance_uid, "study.b");
    assert_eq!(groups[1].study_instance_uid, "study.a");
    assert_eq!(groups[2].study_instance_uid, "study.c");
    assert_eq!(groups[3].study_instance_uid, "study.d");
    // Current series is catalog[0], even though newer study rows precede it.
    assert_eq!(dialog.model.focused_key(), Some(key("study.a", "series.1")));
    let rows = dialog.model.rows();
    assert_eq!(rows[0].number_label(), "Серия 1");
    assert_eq!(rows[0].description, None);
    assert_eq!(rows[0].thickness_label(), "толщина —");
    assert_eq!(rows[0].frame_count_label(), "кадров: 2");
    let arterial = rows
        .iter()
        .find(|row| row.key == key("study.a", "series.1"))
        .expect("arterial row");
    assert_eq!(arterial.description.as_deref(), Some("Артериальная"));
    assert_eq!(arterial.thickness_label(), "толщина 1 мм");
    let varying = rows
        .iter()
        .find(|row| row.key == key("study.a", "series.2"))
        .expect("varying row");
    assert_eq!(varying.thickness_label(), "толщина разная");

    // Esc cancels without touching the requested position or the catalog.
    multi.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(1),
        &ctx,
    );
    assert!(multi.series_list_modal.is_none());
    assert_eq!(requested_position(&multi).series, 0);
    assert_eq!(requested_position(&multi).slice, 0);

    // The info-line mouse path opens the same model in 2D.
    multi.apply_ui_action(UiAction::OpenSeriesList, &ctx);
    assert!(multi.series_list_modal.is_some());
    assert_eq!(
        multi
            .series_list_modal
            .as_ref()
            .unwrap()
            .model
            .focused_key(),
        Some(key("study.a", "series.1"))
    );
    multi.apply_series_list_action(SeriesListModalAction::Cancel, ms(2));
    assert!(multi.series_list_modal.is_none());

    // F5 drops an open list and a fresh catalog starts with a clean one.
    multi.apply_ui_action(UiAction::OpenSeriesList, &ctx);
    assert!(multi.series_list_modal.is_some());
    multi.return_to_picker(&ctx);
    assert!(multi.series_list_modal.is_none());
    assert!(matches!(multi.state, ViewState::Picker));
    multi.apply_loaded_target(&ctx, LoadedTarget::Directory(Ok(multi_study_catalog())));
    let dialog = multi
        .series_list_modal
        .as_ref()
        .expect("fresh list after F5");
    assert_eq!(dialog.model.len(), 5);
    assert_eq!(dialog.model.focused_key(), Some(key("study.a", "series.1")));
}

#[test]
fn keyboard_focus_boundaries_cancel_keep_camera_tool_and_measurements() {
    let ctx = egui::Context::default();
    let mut app = load_catalog(&ctx, single_study_catalog());
    complete_pending_directory_frame(&mut app, &ctx, ms(0));
    install_geometry(&mut app);
    assert!(app.zoom_camera(1, 2));
    let camera_before = app.camera;
    let frame_key = app.current_frame_key().expect("shown frame key");
    let line = LineMeasurement::new([0.0, 0.0], [5.0, 5.0]).expect("line");
    assert!(app.measurements.push(frame_key, Measurement::Line(line)));
    assert!(app.toggle_tool(ToolKind::Ruler, ms(1)));
    assert!(app.active_tool.is_some());

    let early = app.process_early_input(&[press(egui::Key::S, Some(egui::Key::S))], ms(2), &ctx);
    assert!(early.blocking);
    assert!(app.series_list_modal.is_some());
    assert!(app.active_tool.is_some());
    assert_eq!(app.measurements.get(frame_key).len(), 1);
    assert_eq!(app.camera, camera_before);

    let key_down = [press(egui::Key::K, Some(egui::Key::K))];
    app.process_early_input(&key_down, ms(3), &ctx);
    assert_eq!(app.series_list_modal.as_ref().unwrap().model.focus(), 0);
    let key_up = [press(egui::Key::J, Some(egui::Key::J))];
    app.process_early_input(&key_up, ms(4), &ctx);
    assert_eq!(app.series_list_modal.as_ref().unwrap().model.focus(), 1);
    assert_eq!(requested_position(&app).series, 0);
    assert_eq!(requested_position(&app).slice, 0);
    app.process_early_input(&key_up, ms(5), &ctx);
    assert_eq!(app.series_list_modal.as_ref().unwrap().model.focus(), 2);
    app.process_early_input(&key_up, ms(6), &ctx);
    assert_eq!(app.series_list_modal.as_ref().unwrap().model.focus(), 2);
    app.process_early_input(&key_down, ms(7), &ctx);
    assert_eq!(app.series_list_modal.as_ref().unwrap().model.focus(), 1);
    assert!(app.active_tool.is_some());
    assert_eq!(app.measurements.get(frame_key).len(), 1);
    assert_eq!(app.camera, camera_before);

    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(8),
        &ctx,
    );
    assert!(app.series_list_modal.is_none());
    assert_eq!(requested_position(&app).series, 0);
    assert_eq!(requested_position(&app).slice, 0);
    assert!(app.active_tool.is_some());
    assert_eq!(app.measurements.get(frame_key).len(), 1);
    assert_eq!(app.camera, camera_before);
    assert!(app.auto_scroll_step(ms(100)).is_none());

    // Keyboard commit selects the focused stable key and starts at slice 0.
    app.process_early_input(&[press(egui::Key::S, Some(egui::Key::S))], ms(9), &ctx);
    app.process_early_input(&key_up, ms(10), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(11),
        &ctx,
    );
    assert!(app.series_list_modal.is_none());
    assert_eq!(requested_position(&app).series, 1);
    assert_eq!(requested_position(&app).slice, 0);
    assert!(app.active_tool.is_none());
    // Committed measurements are kept by key, not cleared by the switch.
    assert_eq!(app.measurements.get(frame_key).len(), 1);

    // Mouse/click path commits the same stable key, independent of row index.
    let mut mouse = load_catalog(&ctx, single_study_catalog());
    complete_pending_directory_frame(&mut mouse, &ctx, ms(0));
    mouse.apply_ui_action(UiAction::OpenSeriesList, &ctx);
    let dialog = mouse
        .series_list_modal
        .as_mut()
        .expect("list opened from info line");
    assert!(!dialog.model.focus_key(&key("study.1", "s0")));
    let target = key("study.1", "s2");
    assert!(dialog.model.focus_key(&target));
    mouse.apply_series_list_action(SeriesListModalAction::Commit(target), ms(1));
    assert!(mouse.series_list_modal.is_none());
    assert_eq!(requested_position(&mouse).series, 2);
    assert_eq!(requested_position(&mouse).slice, 0);
}

#[test]
fn list_switch_keeps_old_labels_until_frame_and_ignores_late_response() {
    let ctx = egui::Context::default();
    let mut app = load_catalog(&ctx, single_study_catalog());
    complete_pending_directory_frame(&mut app, &ctx, ms(0));
    assert!(app
        .current_info_prefix()
        .as_deref()
        .unwrap()
        .starts_with("Серия 1/3"));

    // Pending slice request in series 0 becomes stale after choosing series 1.
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(1), &ctx);
    let stale_id = current_outstanding(&app).expect("pending slice request");
    assert_eq!(requested_position(&app).series, 0);
    assert_eq!(requested_position(&app).slice, 1);

    app.process_early_input(&[press(egui::Key::S, Some(egui::Key::S))], ms(2), &ctx);
    app.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(3), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(4),
        &ctx,
    );
    assert_eq!(requested_position(&app).series, 1);
    assert_eq!(requested_position(&app).slice, 0);
    // Shown pixels and labels stay on series 0 until its request decodes.
    assert!(app
        .current_info_prefix()
        .as_deref()
        .unwrap()
        .starts_with("Серия 1/3"));
    if let ViewState::Directory(directory) = &app.state {
        assert_eq!(directory.session.shown().unwrap().position.series, 0);
        assert_eq!(directory.session.shown().unwrap().position.slice, 0);
    }
    let current_id = current_outstanding(&app).expect("series 1 request");
    assert!(current_id > stale_id);

    let image = kddv_native::frame::Image::new(2, 2, [1.0, 1.0], vec![0.0; 4]).unwrap();
    app.finish_decode(
        &ctx,
        ms(5),
        DecodeResponse {
            generation: app.generation,
            id: stale_id,
            result: Ok(image.clone()),
        },
    );
    assert!(app
        .current_info_prefix()
        .as_deref()
        .unwrap()
        .starts_with("Серия 1/3"));
    if let ViewState::Directory(directory) = &app.state {
        assert_eq!(directory.session.shown().unwrap().position.series, 0);
    }

    app.finish_decode(
        &ctx,
        ms(6),
        DecodeResponse {
            generation: app.generation,
            id: current_id,
            result: Ok(image),
        },
    );
    assert!(app
        .current_info_prefix()
        .as_deref()
        .unwrap()
        .starts_with("Серия 2/3"));
    if let ViewState::Directory(directory) = &app.state {
        assert_eq!(directory.session.shown().unwrap().position.series, 1);
        assert_eq!(directory.session.shown().unwrap().position.slice, 0);
    }
}

#[test]
fn decode_error_keeps_list_usable_and_switching_ignores_late_results() {
    let ctx = egui::Context::default();
    let mut app = load_catalog(&ctx, single_study_catalog());
    complete_pending_directory_frame(&mut app, &ctx, ms(0));
    app.process_early_input(&[press(egui::Key::S, Some(egui::Key::S))], ms(1), &ctx);
    app.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(2), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(3),
        &ctx,
    );
    assert_eq!(requested_position(&app).series, 1);
    let failed_id = current_outstanding(&app).expect("series 1 request");
    app.finish_decode(
        &ctx,
        ms(4),
        DecodeResponse {
            generation: app.generation,
            id: failed_id,
            result: Err(LoadError::Corrupt),
        },
    );
    assert_eq!(app.current_info_prefix(), None);
    if let ViewState::Directory(directory) = &app.state {
        assert!(directory.shown.is_none());
        assert_eq!(
            directory.session.error_message(),
            Some(LoadError::Corrupt.message())
        );
    }

    // The list still opens on a decode error and focuses the requested series.
    app.process_early_input(&[press(egui::Key::S, Some(egui::Key::S))], ms(5), &ctx);
    let dialog = app.series_list_modal.as_ref().expect("list after error");
    assert_eq!(dialog.model.focused_key(), Some(key("study.1", "s1")));
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(6), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(7),
        &ctx,
    );
    assert_eq!(requested_position(&app).series, 0);
    assert_eq!(requested_position(&app).slice, 0);
    let recovered_id = current_outstanding(&app).expect("series 0 retry");
    assert!(recovered_id > failed_id);

    let image = kddv_native::frame::Image::new(2, 2, [1.0, 1.0], vec![0.0; 4]).unwrap();
    // Late error/success from the failed request cannot clear or replace the
    // recovered series after navigation already moved on.
    app.finish_decode(
        &ctx,
        ms(8),
        DecodeResponse {
            generation: app.generation,
            id: failed_id,
            result: Err(LoadError::Io),
        },
    );
    assert_eq!(app.current_info_prefix(), None);
    app.finish_decode(
        &ctx,
        ms(9),
        DecodeResponse {
            generation: app.generation,
            id: recovered_id,
            result: Ok(image),
        },
    );
    assert!(app
        .current_info_prefix()
        .as_deref()
        .unwrap()
        .starts_with("Серия 1/3"));
    if let ViewState::Directory(directory) = &app.state {
        assert!(directory.session.error_message().is_none());
        assert_eq!(directory.session.shown().unwrap().position.series, 0);
    }
}

#[test]
fn series_list_input_parser_only_accepts_unmodified_navigation_keys() {
    let events = [
        press(egui::Key::J, Some(egui::Key::J)),
        press(egui::Key::ArrowDown, Some(egui::Key::ArrowDown)),
        press(egui::Key::K, Some(egui::Key::K)),
        press(egui::Key::ArrowUp, Some(egui::Key::ArrowUp)),
        press(egui::Key::Enter, Some(egui::Key::Enter)),
        key_event(
            egui::Key::J,
            Some(egui::Key::J),
            true,
            egui::Modifiers::SHIFT,
        ),
        repeat_key_event(egui::Key::J, Some(egui::Key::J)),
        release_key(egui::Key::J),
    ];
    assert_eq!(
        series_list_inputs_from_events(&events),
        vec![
            SeriesListInput::Move(1),
            SeriesListInput::Move(1),
            SeriesListInput::Move(-1),
            SeriesListInput::Move(-1),
            SeriesListInput::Commit,
        ]
    );
    // Physical key position wins, like the picker and viewer parsers.
    assert_eq!(
        series_list_inputs_from_events(&[press(egui::Key::K, Some(egui::Key::J))]),
        vec![SeriesListInput::Move(1)]
    );
}
