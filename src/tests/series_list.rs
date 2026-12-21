//! Temporary series-list behavior tests (N13d).

use super::common::*;
use crate::*;
use kddv_native::mpr_load::MprLoader;
use kddv_native::series::{Catalog, FrameRef, Series, SliceThickness, StudyDate};
use kddv_native::series_list::SeriesKey;
use std::sync::Arc;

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
    let wake_ctx = ctx.clone();
    app.decode_worker = DecodeWorker::spawn(move || wake_ctx.request_repaint());
    app.apply_loaded_target(ctx, LoadedTarget::Directory(Ok(catalog)));
    app
}

fn catalog_with_manual_responses(ctx: &egui::Context) -> KddvApp {
    let mut app = load_catalog(ctx, single_study_catalog());
    // Don't let a real decode race the responses injected by these tests.
    app.decode_worker = None;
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
    assert_eq!(dialog.target.place, PlaceId::ONE);
    assert_eq!(dialog.target.generation, multi.generation);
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
    let camera_before = app.camera();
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
    assert_eq!(app.camera(), camera_before);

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
    assert_eq!(app.camera(), camera_before);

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
    assert_eq!(app.camera(), camera_before);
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
    let mut app = catalog_with_manual_responses(&ctx);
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
    assert!(app.current_info_prefix().unwrap().contains("Грудь"));
    assert!(app
        .current_info_prefix()
        .as_deref()
        .unwrap()
        .starts_with("Серия 1/3"));
    if let ViewState::Directory(directory) = &app.state {
        assert_eq!(directory.session().shown().unwrap().position.series, 0);
        assert_eq!(directory.session().shown().unwrap().position.slice, 0);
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
        assert_eq!(directory.session().shown().unwrap().position.series, 0);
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
        assert_eq!(directory.session().shown().unwrap().position.series, 1);
        assert_eq!(directory.session().shown().unwrap().position.slice, 0);
    }
}

#[test]
fn decode_error_keeps_list_usable_and_switching_ignores_late_results() {
    let ctx = egui::Context::default();
    let mut app = catalog_with_manual_responses(&ctx);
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
            directory.session().error_message(),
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
        assert!(directory.session().error_message().is_none());
        assert_eq!(directory.session().shown().unwrap().position.series, 0);
    }
}

#[test]
fn focused_series_prefix_ignores_space_and_enter_but_accepts_pointer_clicks() {
    let ctx = egui::Context::default();
    let draw = |events| {
        let mut actions = Vec::new();
        let mut response = None;
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            actions.clear();
            let id = ui.next_auto_id();
            draw_series_prefix(ui, "Серия 1/2", &mut actions);
            response = ctx.read_response(id);
        });
        output.textures_delta.clear();
        (response.unwrap(), actions)
    };
    for key in [egui::Key::Space, egui::Key::Enter] {
        let (label, _) = draw(vec![]);
        label.request_focus();
        let (label, actions) = draw(vec![press(key, Some(key))]);
        assert!(label.clicked(), "egui must synthesize a click for {key:?}");
        assert!(actions.is_empty(), "focused label opened list on {key:?}");
    }

    let (label, _) = draw(vec![]);
    let pos = label.rect.center();
    for button in [egui::PointerButton::Primary, egui::PointerButton::Secondary] {
        draw(vec![pointer_moved(pos), pointer_button(pos, button, true)]);
        let (_, actions) = draw(vec![pointer_button(pos, button, false)]);
        if button == egui::PointerButton::Primary {
            assert!(matches!(actions.as_slice(), [UiAction::OpenSeriesList]));
        } else {
            assert!(matches!(actions.as_slice(), [UiAction::OpenLayer]));
        }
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum AcceptanceRoute {
    Keyboard,
    Mouse,
}

fn two_date_series(study: &str, uid: &str, date: &str, description: &str) -> Series {
    let frames = (0..4)
        .map(|z| {
            let name = format!("{study}-{uid}-{z}.dcm");
            FrameRef {
                path: PathBuf::from(&name),
                source: kddv_native::source::FrameSource::File(PathBuf::from(&name)),
                sop_instance_uid: format!("sop.{study}.{uid}.{z}"),
                instance_number: Some(z as i64 + 1),
                projection_mm: z as f64 * 1.25,
                position: [0.0, 0.0, z as f64 * 1.25],
                orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                pixel_spacing: [0.8, 0.6],
                rows: 4,
                columns: 4,
            }
        })
        .collect();
    let mut series = Series {
        study_instance_uid: study.to_string(),
        series_instance_uid: uid.to_string(),
        series_number: Some(1),
        frames,
        ..Series::default()
    };
    series.study_date = StudyDate::Date(date.to_string());
    series.series_description = Some(description.to_string());
    series.slice_thickness = SliceThickness::Uniform(1.25);
    series
}

fn dated_two_study_catalog() -> Catalog {
    catalog(vec![
        two_date_series("study.1", "old", "20240115", "Older date"),
        two_date_series("study.2", "new", "20240220", "Newer date"),
    ])
}

#[test]
fn empty_place_has_no_slice_and_focuses_first_displayed_row() {
    let mut app = directory_app(1);
    let ViewState::Directory(directory) = &mut app.state else {
        panic!("expected directory");
    };
    directory.workspace = Workspace::new(app.generation, dated_two_study_catalog());
    assert_eq!(app.navigate_slice_requested(1), 0);
    assert!(!app.requested_slice_at_boundary(4));
    assert_eq!(app.slice_drag_context(), None);
    assert_eq!(app.current_shown_series_key(), None);
    app.open_series_list(Duration::ZERO);
    let dialog = app.series_list_modal.as_ref().unwrap();
    assert_eq!(dialog.model.focused_key(), Some(key("study.2", "new")));
    assert_eq!(app.current_shown_series_key(), None);
}

fn four_by_four_image(value: f64, instance: i64) -> kddv_native::frame::Image {
    kddv_native::frame::Image::new(4, 4, [0.8, 0.6], vec![value; 16])
        .expect("synthetic volume frame")
        .with_instance_number(Some(instance))
}

fn two_date_mpr_loader() -> MprLoader {
    let reader: kddv_native::mpr_load::FrameReader = Arc::new(|frame, _cancel| {
        let base = if frame.sop_instance_uid.contains("study.1") {
            100.0
        } else {
            1000.0
        };
        let z = frame.projection_mm / 1.25;
        kddv_native::frame::Image::new(
            4,
            4,
            [0.8, 0.6],
            (0..16)
                .map(|index| base + z * 100.0 + index as f64 * 0.01)
                .collect(),
        )
        .map(|image| image.with_instance_number(frame.instance_number))
        .ok_or(LoadError::Corrupt)
    });
    MprLoader::spawn_with_reader("kddv-test-n13f-mpr", || {}, reader).expect("spawn mpr loader")
}

fn wait_for_n13f_mpr(app: &mut KddvApp, ctx: &egui::Context) -> bool {
    for step in 0..600 {
        app.poll_mpr(ctx, ms(1000 + step));
        if app.mpr.is_some() || app.mpr_pending.is_none() {
            return app.mpr.is_some();
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    false
}

#[test]
fn n13f_keyboard_and_mouse_two_date_flow_keeps_isolation_and_cancels() {
    for (route_index, route) in [AcceptanceRoute::Keyboard, AcceptanceRoute::Mouse]
        .into_iter()
        .enumerate()
    {
        let ctx = egui::Context::default();
        let dir = TestDir::new(if route == AcceptanceRoute::Keyboard {
            "n13f-keyboard"
        } else {
            "n13f-mouse"
        });
        let first = dir.path().join("first");
        let second = dir.path().join("second.zip");
        let entries = vec![
            kddv_native::picker::Entry {
                name: "first".into(),
                path: first.clone(),
                kind: kddv_native::picker::EntryKind::Directory,
            },
            kddv_native::picker::Entry {
                name: "second.zip".into(),
                path: second.clone(),
                kind: kddv_native::picker::EntryKind::File,
            },
        ];
        let mut app = directory_app(1);
        app.state = ViewState::Picker;
        app.picker = PickerModel::new(dir.path().clone());
        let list_id = app.picker.request(dir.path().clone());
        assert!(app.picker.apply_result(list_id, Ok(entries)));
        app.open_pool = OpenPool::spawn(|| {});
        let wake_ctx = ctx.clone();
        app.decode_worker = DecodeWorker::spawn(move || wake_ctx.request_repaint());
        app.mpr_loader = Some(two_date_mpr_loader());
        let base = route_index as u64 * 100;
        let at = |step: u64| ms(base + step);

        match route {
            AcceptanceRoute::Keyboard => {
                app.process_early_input(
                    &[press(egui::Key::Space, Some(egui::Key::Space))],
                    at(0),
                    &ctx,
                );
                app.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], at(1), &ctx);
                app.process_early_input(
                    &[press(egui::Key::Space, Some(egui::Key::Space))],
                    at(2),
                    &ctx,
                );
            }
            AcceptanceRoute::Mouse => {
                app.apply_ui_action(UiAction::PickerToggleMark(0), &ctx);
                app.apply_ui_action(UiAction::PickerToggleMark(1), &ctx);
            }
        }
        assert_eq!(
            app.picker.marked_paths(),
            vec![first.clone(), second.clone()]
        );
        let generation_before = app.generation;
        app.process_early_input(
            &[press(egui::Key::Enter, Some(egui::Key::Enter))],
            at(3),
            &ctx,
        );
        assert!(matches!(app.state, ViewState::Loading));
        assert_eq!(app.generation, generation_before + 1);
        assert!(!app.picker.has_marks());

        // F5 during loading cancels the marked set and leaves no hidden marks.
        match route {
            AcceptanceRoute::Keyboard => {
                app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], at(4), &ctx);
            }
            AcceptanceRoute::Mouse => {
                app.apply_ui_action(UiAction::ResetToPicker, &ctx);
            }
        }
        assert!(matches!(app.state, ViewState::Picker));
        assert_eq!(app.generation, generation_before + 2);
        assert!(!app.picker.has_marks());

        // Open a different marked set after cancellation.
        match route {
            AcceptanceRoute::Keyboard => {
                app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], at(5), &ctx);
                app.process_early_input(
                    &[press(egui::Key::Space, Some(egui::Key::Space))],
                    at(6),
                    &ctx,
                );
                assert_eq!(app.picker.marked_paths(), vec![first.clone()]);
            }
            AcceptanceRoute::Mouse => {
                app.apply_ui_action(UiAction::PickerToggleMark(0), &ctx);
                assert_eq!(app.picker.marked_paths(), vec![first.clone()]);
            }
        }
        app.process_early_input(
            &[press(egui::Key::Enter, Some(egui::Key::Enter))],
            at(7),
            &ctx,
        );
        assert!(matches!(app.state, ViewState::Loading));
        assert_eq!(app.generation, generation_before + 3);
        assert!(!app.picker.has_marks());

        app.apply_loaded_target(&ctx, LoadedTarget::Directory(Ok(dated_two_study_catalog())));
        assert!(app.series_list_modal.is_some(), "two studies open the list");
        let groups = app
            .series_list_modal
            .as_ref()
            .unwrap()
            .model
            .groups()
            .iter()
            .map(|group| group.label.as_str())
            .collect::<Vec<_>>();
        assert_eq!(groups, vec!["2024-02-20", "2024-01-15"]);
        assert_eq!(
            app.series_list_modal.as_ref().unwrap().model.focused_key(),
            Some(key("study.1", "old"))
        );
        match route {
            AcceptanceRoute::Keyboard => {
                app.process_early_input(
                    &[press(egui::Key::Escape, Some(egui::Key::Escape))],
                    at(8),
                    &ctx,
                );
            }
            AcceptanceRoute::Mouse => {
                app.apply_series_list_action(SeriesListModalAction::Cancel, at(8));
            }
        }
        assert!(app.series_list_modal.is_none());
        complete_pending_directory_frame_with(&mut app, &ctx, at(9), four_by_four_image(100.0, 1));
        let a_key = app.current_frame_key().expect("older date frame");
        let line_a = LineMeasurement::new([0.0, 0.0], [1.0, 0.0]).expect("line A");
        assert!(app.measurements.push(a_key, Measurement::Line(line_a)));

        // Find the series of the second (newer) date in the list.
        match route {
            AcceptanceRoute::Keyboard => {
                app.process_early_input(&[press(egui::Key::S, Some(egui::Key::S))], at(10), &ctx);
                assert!(app.series_list_modal.is_some());
                app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], at(11), &ctx);
                assert_eq!(
                    app.series_list_modal.as_ref().unwrap().model.focused_key(),
                    Some(key("study.2", "new"))
                );
                app.process_early_input(
                    &[press(egui::Key::Enter, Some(egui::Key::Enter))],
                    at(12),
                    &ctx,
                );
            }
            AcceptanceRoute::Mouse => {
                app.apply_ui_action(UiAction::OpenSeriesList, &ctx);
                assert!(app.series_list_modal.is_some());
                app.apply_series_list_action(
                    SeriesListModalAction::Commit(key("study.2", "new")),
                    at(11),
                );
            }
        }
        assert!(app.series_list_modal.is_none());
        assert_eq!(requested_position(&app).series, 1);
        assert_eq!(requested_position(&app).slice, 0);
        complete_pending_directory_frame_with(
            &mut app,
            &ctx,
            at(13),
            four_by_four_image(1000.0, 1),
        );
        let b_key = app.current_frame_key().expect("newer date frame");
        assert_ne!(a_key, b_key);
        assert_eq!(app.measurements.get(a_key).len(), 1);
        assert!(app.measurements.get(b_key).is_empty());
        let overlay = app.prepare_tool_overlay();
        assert!(
            overlay.fixed.is_empty(),
            "older measurement must not appear on newer frame"
        );
        let line_b = LineMeasurement::new([0.0, 0.0], [3.0, 0.0]).expect("line B");
        assert!(app.measurements.push(b_key, Measurement::Line(line_b)));

        // Return to the first date.
        match route {
            AcceptanceRoute::Keyboard => {
                app.process_early_input(&[press(egui::Key::S, Some(egui::Key::S))], at(14), &ctx);
                app.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], at(15), &ctx);
                assert_eq!(
                    app.series_list_modal.as_ref().unwrap().model.focused_key(),
                    Some(key("study.1", "old"))
                );
                app.process_early_input(
                    &[press(egui::Key::Enter, Some(egui::Key::Enter))],
                    at(16),
                    &ctx,
                );
            }
            AcceptanceRoute::Mouse => {
                app.apply_ui_action(UiAction::OpenSeriesList, &ctx);
                app.apply_series_list_action(
                    SeriesListModalAction::Commit(key("study.1", "old")),
                    at(15),
                );
            }
        }
        assert_eq!(requested_position(&app).series, 0);
        complete_pending_directory_frame_with(&mut app, &ctx, at(17), four_by_four_image(100.0, 1));
        assert_eq!(app.current_frame_key(), Some(a_key));
        let overlay_a = app.prepare_tool_overlay();
        assert_eq!(overlay_a.fixed.len(), 1);
        match &overlay_a.fixed[0].measurement {
            Measurement::Line(line) => assert_eq!(line.b[0], 1.0),
            _ => panic!("older frame must show its own line"),
        }

        // Cancelling a focused change restores the exact previous view.
        let camera_before = app.camera();
        let info_before = app.current_info_prefix();
        let position_before = requested_position(&app);
        match route {
            AcceptanceRoute::Keyboard => {
                app.process_early_input(&[press(egui::Key::S, Some(egui::Key::S))], at(18), &ctx);
                app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], at(19), &ctx);
                assert_eq!(
                    app.series_list_modal.as_ref().unwrap().model.focused_key(),
                    Some(key("study.2", "new"))
                );
                app.process_early_input(
                    &[press(egui::Key::Escape, Some(egui::Key::Escape))],
                    at(20),
                    &ctx,
                );
            }
            AcceptanceRoute::Mouse => {
                app.apply_ui_action(UiAction::OpenSeriesList, &ctx);
                if let Some(dialog) = app.series_list_modal.as_mut() {
                    assert!(dialog.model.focus_key(&key("study.2", "new")));
                }
                app.apply_series_list_action(SeriesListModalAction::Cancel, at(20));
            }
        }
        assert!(app.series_list_modal.is_none());
        assert_eq!(requested_position(&app), position_before);
        assert_eq!(app.current_info_prefix(), info_before);
        assert_eq!(app.camera(), camera_before);
        assert!(app.mpr.is_none());

        if route == AcceptanceRoute::Keyboard {
            app.process_early_input(&[press(egui::Key::F1, Some(egui::Key::F1))], at(21), &ctx);
            assert!(app.help_modal.is_some());
            app.process_early_input(
                &[press(egui::Key::Escape, Some(egui::Key::Escape))],
                at(22),
                &ctx,
            );
            assert!(app.help_modal.is_none());
            assert_eq!(requested_position(&app), position_before);
        }

        // Open MPR and switch series through the same list rules.
        app.process_early_input(&[press(egui::Key::Tab, Some(egui::Key::Tab))], at(23), &ctx);
        assert!(wait_for_n13f_mpr(&mut app, &ctx), "MPR should become ready");
        assert!(app.mpr.is_some());
        match route {
            AcceptanceRoute::Keyboard => {
                app.process_early_input(&[press(egui::Key::S, Some(egui::Key::S))], at(24), &ctx);
                assert!(app.series_list_modal.is_some());
                app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], at(25), &ctx);
                app.process_early_input(
                    &[press(egui::Key::Enter, Some(egui::Key::Enter))],
                    at(26),
                    &ctx,
                );
            }
            AcceptanceRoute::Mouse => {
                app.apply_ui_action(UiAction::OpenSeriesList, &ctx);
                assert!(app.series_list_modal.is_some());
                app.apply_series_list_action(
                    SeriesListModalAction::Commit(key("study.2", "new")),
                    at(25),
                );
            }
        }
        assert!(app.series_list_modal.is_none());
        assert!(
            app.mpr.is_none(),
            "series switch leaves MPR by existing rules"
        );
        assert_eq!(requested_position(&app).series, 1);
        complete_pending_directory_frame_with(
            &mut app,
            &ctx,
            at(27),
            four_by_four_image(1000.0, 1),
        );
        assert_eq!(app.current_frame_key(), Some(b_key));
        let overlay_b = app.prepare_tool_overlay();
        assert_eq!(overlay_b.fixed.len(), 1);
        match &overlay_b.fixed[0].measurement {
            Measurement::Line(line) => assert_eq!(line.b[0], 3.0),
            _ => panic!("newer frame must keep its own line"),
        }

        // Single open without marks and F5 keep the ordinary path intact.
        match route {
            AcceptanceRoute::Keyboard => {
                app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], at(28), &ctx);
            }
            AcceptanceRoute::Mouse => {
                app.apply_ui_action(UiAction::ResetToPicker, &ctx);
            }
        }
        assert!(matches!(app.state, ViewState::Picker));
        assert!(!app.picker.has_marks());
        assert!(app.mpr.is_none());
        let generation_single = app.generation;
        app.process_early_input(
            &[press(egui::Key::Num2, Some(egui::Key::Num2))],
            at(29),
            &ctx,
        );
        assert!(matches!(app.state, ViewState::Loading));
        assert_eq!(app.generation, generation_single + 1);
        assert!(!app.picker.has_marks());
    }
}
