//! N14g end-to-end grid acceptance on synthetic two-date folder/ZIP data.

use super::common::*;
use crate::*;
use kddv_native::series::{Catalog, Series, SliceThickness, StudyDate};
use kddv_native::series_list::{compact_series_label, SeriesKey};
use kddv_native::workspace::Layout;
use std::path::Path;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AcceptanceRoute {
    Keyboard,
    Mouse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FixtureSource {
    Folder,
    Zip,
}

impl FixtureSource {
    fn index(self) -> usize {
        match self {
            Self::Folder => 0,
            Self::Zip => 1,
        }
    }

    fn path(self, root: &Path) -> PathBuf {
        match self {
            Self::Folder => root.join("two-dates-grid"),
            Self::Zip => root.join("two-dates-grid.zip"),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Folder => "two-dates-grid",
            Self::Zip => "two-dates-grid.zip",
        }
    }
}

#[derive(Debug)]
struct ExpectedGridSeries {
    date: &'static str,
    number: i64,
    description: Option<&'static str>,
    thickness: Option<f64>,
    frames: usize,
    hu: f64,
}

fn fixture_expectations() -> [ExpectedGridSeries; 4] {
    [
        ExpectedGridSeries {
            date: "20240115",
            number: 1,
            description: Some("Synthetic grid older one"),
            thickness: Some(2.0),
            frames: 2,
            hu: 186.0,
        },
        ExpectedGridSeries {
            date: "20240115",
            number: 2,
            description: None,
            thickness: Some(1.5),
            frames: 3,
            hu: 286.0,
        },
        ExpectedGridSeries {
            date: "20240220",
            number: 1,
            description: Some("Synthetic grid newer one"),
            thickness: Some(3.0),
            frames: 2,
            hu: 1186.0,
        },
        ExpectedGridSeries {
            date: "20240220",
            number: 2,
            description: Some("Synthetic grid newer two"),
            thickness: None,
            frames: 3,
            hu: 1286.0,
        },
    ]
}

fn series_date(series: &Series) -> Option<&str> {
    match &series.study_date {
        StudyDate::Date(value) => Some(value.as_str()),
        _ => None,
    }
}

fn fixture_hu(series: &Series) -> f64 {
    let date = series_date(series).expect("fixture date");
    let number = series.series_number.expect("fixture number");
    let description = series.series_description.as_deref();
    fixture_expectations()
        .into_iter()
        .find(|expected| {
            expected.date == date
                && expected.number == number
                && expected.description == description
        })
        .unwrap_or_else(|| panic!("unexpected fixture series {series:?}"))
        .hu
}

fn assert_fixture_catalog(catalog: &Catalog) {
    assert_eq!(catalog.series.len(), 4);
    assert_eq!(catalog.frame_count(), 10);
    assert_eq!(catalog.skipped, 0);
    assert_eq!(catalog.sources_total, 1);
    assert_eq!(catalog.sources_failed, 0);
    let expected = fixture_expectations();
    for item in &expected {
        let matches: Vec<&Series> = catalog
            .series
            .iter()
            .filter(|series| {
                series_date(series) == Some(item.date)
                    && series.series_number == Some(item.number)
                    && series.series_description.as_deref() == item.description
            })
            .collect();
        assert_eq!(matches.len(), 1, "fixture series {item:?}");
        let series = matches[0];
        assert_eq!(series.frames.len(), item.frames);
        match (item.thickness, series.slice_thickness) {
            (Some(value), SliceThickness::Uniform(actual)) => {
                assert!((actual - value).abs() < 1e-9, "{item:?} thickness {actual}");
            }
            (None, SliceThickness::Missing) => {}
            other => panic!("unexpected thickness {other:?} for {item:?}"),
        }
    }
    let numbered: Vec<Option<i64>> = catalog.series.iter().map(|s| s.series_number).collect();
    assert_eq!(
        numbered.iter().filter(|number| **number == Some(1)).count(),
        2
    );
    assert_eq!(
        numbered.iter().filter(|number| **number == Some(2)).count(),
        2
    );
    assert_eq!(
        catalog
            .series
            .iter()
            .filter(|s| s.series_description.is_none())
            .count(),
        1
    );
    assert_eq!(
        catalog
            .series
            .iter()
            .filter(|s| s.slice_thickness == SliceThickness::Missing)
            .count(),
        1
    );
    let mut labels: Vec<String> = (0..catalog.series.len())
        .map(|index| compact_series_label(catalog, index).expect("compact label"))
        .collect();
    labels.sort();
    labels.dedup();
    assert_eq!(labels.len(), 4, "four distinct compact labels");
}

fn active_place(app: &KddvApp) -> PlaceId {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    directory.workspace.active()
}

fn place_layout(app: &KddvApp) -> Layout {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    directory.workspace.layout()
}

fn place_expanded(app: &KddvApp) -> bool {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    directory.workspace.expanded()
}

fn place_hu(app: &KddvApp, place: PlaceId) -> f64 {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    directory
        .view(place)
        .expect("place view")
        .frame
        .image()
        .hu_at(0, 0)
        .expect("fixture HU")
}

fn view_count(app: &KddvApp) -> usize {
    match &app.state {
        ViewState::Directory(directory) => PlaceId::ALL
            .iter()
            .filter(|&&place| directory.view(place).is_some())
            .count(),
        _ => 0,
    }
}

fn screen_vec() -> egui::Vec2 {
    egui::vec2(900.0, 720.0)
}

fn screen_rect() -> egui::Rect {
    egui::Rect::from_min_size(egui::Pos2::ZERO, screen_vec())
}

fn render_places_events(
    ctx: &egui::Context,
    app: &mut KddvApp,
    events: Vec<egui::Event>,
) -> (PlacesDrawOutcome, egui::FullOutput) {
    let input = egui::RawInput {
        screen_rect: Some(screen_rect()),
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
            show_info: false,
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
    (outcome, output)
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

fn chooser_click(
    ctx: &egui::Context,
    screen: egui::Rect,
    target: egui::Pos2,
) -> LayoutChooserModalAction {
    let mut action = LayoutChooserModalAction::None;
    let frames = [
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

fn tap_key(app: &mut KddvApp, ctx: &egui::Context, key: egui::Key, now: &mut u64) {
    app.process_early_input(&[press(key, Some(key)), release_key(key)], ms(*now), ctx);
    *now += 1;
}

fn click_pos(app: &mut KddvApp, ctx: &egui::Context, pos: egui::Pos2, now: &mut u64) {
    app.process_early_input(
        &[
            pointer_moved(pos),
            pointer_button(pos, egui::PointerButton::Primary, true),
        ],
        ms(*now),
        ctx,
    );
    *now += 1;
    app.process_early_input(
        &[pointer_button(pos, egui::PointerButton::Primary, false)],
        ms(*now),
        ctx,
    );
    *now += 1;
}

fn wait_for_open(app: &mut KddvApp, ctx: &egui::Context, now: &mut u64) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        app.poll_open(ctx);
        match &app.state {
            ViewState::Directory(_) => return,
            ViewState::Error { message, .. } => panic!("fixture open failed: {message}"),
            _ => {}
        }
        *now += 1;
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("fixture open timeout");
}

fn open_fixture_source(
    app: &mut KddvApp,
    ctx: &egui::Context,
    route: AcceptanceRoute,
    source: FixtureSource,
    now: &mut u64,
) {
    let index = source.index();
    match route {
        AcceptanceRoute::Keyboard => {
            for _ in 0..8 {
                if app.picker.selected() == Some(index) {
                    break;
                }
                let selected = app.picker.selected().unwrap_or(0);
                let key = if selected < index {
                    egui::Key::J
                } else {
                    egui::Key::K
                };
                tap_key(app, ctx, key, now);
            }
            assert_eq!(app.picker.selected(), Some(index));
            tap_key(app, ctx, egui::Key::Space, now);
            assert_eq!(app.picker.marked_paths().len(), 1);
            tap_key(app, ctx, egui::Key::Enter, now);
        }
        AcceptanceRoute::Mouse => {
            app.apply_ui_action(UiAction::PickerToggleMark(index), ctx);
            assert_eq!(app.picker.marked_paths().len(), 1);
            app.apply_ui_action(UiAction::PickerInput(PickerInput::Activate), ctx);
        }
    }
    assert!(matches!(app.state, ViewState::Loading));
    wait_for_open(app, ctx, now);
}

fn cancel_series_list(
    app: &mut KddvApp,
    ctx: &egui::Context,
    route: AcceptanceRoute,
    now: &mut u64,
) {
    assert!(app.series_list_modal.is_some(), "two studies open the list");
    match route {
        AcceptanceRoute::Keyboard => tap_key(app, ctx, egui::Key::Escape, now),
        AcceptanceRoute::Mouse => {
            app.apply_series_list_action(SeriesListModalAction::Cancel, ms(*now));
            *now += 1;
        }
    }
    assert!(app.series_list_modal.is_none());
}

fn focus_place(
    app: &mut KddvApp,
    ctx: &egui::Context,
    route: AcceptanceRoute,
    place: PlaceId,
    now: &mut u64,
) {
    if active_place(app) == place {
        return;
    }
    match route {
        AcceptanceRoute::Keyboard => {
            for _ in 0..12 {
                tap_key(app, ctx, egui::Key::L, now);
                if active_place(app) == place {
                    return;
                }
            }
            panic!("keyboard focus did not reach {place:?}");
        }
        AcceptanceRoute::Mouse => {
            render_places_events(ctx, app, Vec::new());
            let center = grid_center(app, place);
            click_pos(app, ctx, center, now);
            assert_eq!(active_place(app), place);
        }
    }
}

fn mouse_choose_layout(app: &mut KddvApp, ctx: &egui::Context, target: Layout, now: &mut u64) {
    render_places_events(ctx, app, Vec::new());
    let icon = action_center(app, PointerAction::OpenLayoutChooser);
    click_pos(app, ctx, icon, now);
    assert!(app.view_route.chooser_open());
    let screen = screen_rect();
    let geometry = layout_chooser_geometry(screen);
    let pos = geometry
        .buttons
        .iter()
        .find(|(layout, _)| *layout == target)
        .expect("layout chooser button")
        .1
        .center();
    let action = chooser_click(ctx, screen, pos);
    assert_eq!(action, LayoutChooserModalAction::Choose(target));
    app.apply_layout_chooser_action(action, ms(*now));
    *now += 1;
    assert_eq!(place_layout(app), target);
    assert!(!app.view_route.chooser_open());
}

fn open_grid_layout(app: &mut KddvApp, ctx: &egui::Context, route: AcceptanceRoute, now: &mut u64) {
    match route {
        AcceptanceRoute::Keyboard => {
            tap_key(app, ctx, egui::Key::V, now);
            assert!(app.view_route.chooser_open());
            tap_key(app, ctx, egui::Key::Num4, now);
            assert!(!app.view_route.chooser_open());
            assert_eq!(place_layout(app), Layout::Grid);
        }
        AcceptanceRoute::Mouse => mouse_choose_layout(app, ctx, Layout::Grid, now),
    }
}

fn assign_series(
    app: &mut KddvApp,
    ctx: &egui::Context,
    route: AcceptanceRoute,
    place: PlaceId,
    series_index: usize,
    catalog: &Catalog,
    now: &mut u64,
) {
    let target = SeriesKey::new(&catalog.series[series_index]);
    focus_place(app, ctx, route, place, now);
    assert_eq!(active_place(app), place);
    match route {
        AcceptanceRoute::Keyboard => {
            tap_key(app, ctx, egui::Key::S, now);
            assert!(app.series_list_modal.is_some());
            for _ in 0..catalog.series.len() {
                if app
                    .series_list_modal
                    .as_ref()
                    .and_then(|dialog| dialog.focused_key())
                    .as_ref()
                    == Some(&target)
                {
                    break;
                }
                tap_key(app, ctx, egui::Key::J, now);
            }
            assert_eq!(
                app.series_list_modal
                    .as_ref()
                    .and_then(|dialog| dialog.focused_key()),
                Some(target.clone())
            );
            tap_key(app, ctx, egui::Key::Enter, now);
        }
        AcceptanceRoute::Mouse => {
            app.apply_ui_action(UiAction::OpenSeriesListAt(place), ctx);
            assert!(app.series_list_modal.is_some());
            app.apply_series_list_action(SeriesListModalAction::Commit(target.clone()), ms(*now));
            *now += 1;
        }
    }
    assert!(app.series_list_modal.is_none());
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    assert_eq!(
        directory.workspace.place(place).session().assigned_series(),
        Some(series_index)
    );
}

fn wait_all_shown(app: &mut KddvApp, ctx: &egui::Context, expected: [usize; 4], now: &mut u64) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        app.poll_decode(ctx, ms(*now));
        *now += 1;
        let ready = match &app.state {
            ViewState::Directory(directory) => {
                let places_ready = PlaceId::ALL.iter().enumerate().all(|(index, &place)| {
                    let place_ref = directory.workspace.place(place);
                    place_ref.session().shown().is_some_and(|shown| {
                        shown.position.series == expected[index] && shown.position.slice == 0
                    }) && directory.view(place).is_some()
                });
                places_ready
                    && app.decode_worker.as_ref().is_some_and(|worker| {
                        worker.pending_len() == 0
                            && worker.result_len() == 0
                            && worker.stats().in_flight_cpu_bytes == 0
                    })
            }
            _ => false,
        };
        if ready {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("grid decode timeout");
}

fn wait_single_shown(app: &mut KddvApp, ctx: &egui::Context, now: &mut u64) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        app.poll_decode(ctx, ms(*now));
        *now += 1;
        let ready = match &app.state {
            ViewState::Directory(directory) => {
                directory
                    .workspace
                    .place(PlaceId::ONE)
                    .session()
                    .shown()
                    .is_some_and(|shown| shown.position.series == 0 && shown.position.slice == 0)
                    && directory.view(PlaceId::ONE).is_some()
                    && app.decode_worker.as_ref().is_some_and(|worker| {
                        worker.pending_len() == 0
                            && worker.result_len() == 0
                            && worker.stats().in_flight_cpu_bytes == 0
                    })
            }
            _ => false,
        };
        if ready {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("single decode timeout");
}

fn assert_labels_and_textures(app: &mut KddvApp, ctx: &egui::Context) {
    let catalog = {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        directory.workspace.catalog().clone()
    };
    let ids: [egui::TextureId; 4] = {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        PlaceId::ALL.map(|place| directory.view(place).expect("grid view").texture.id())
    };
    let (outcome, output) = render_places_events(ctx, app, Vec::new());
    let mut texts = Vec::new();
    let mut image_clips = Vec::new();
    for clipped in &output.shapes {
        match &clipped.shape {
            egui::Shape::Text(text) => texts.push(text.galley.text().to_string()),
            egui::Shape::Mesh(mesh) if ids.contains(&mesh.texture_id) => {
                image_clips.push((mesh.texture_id, clipped.clip_rect));
            }
            _ => {}
        }
    }
    let joined = texts.join(" | ");
    for index in 0..4 {
        let label = compact_series_label(&catalog, index).expect("label");
        assert!(
            joined.contains(label.as_str()),
            "missing label {label}: {joined}"
        );
        assert_eq!(
            joined.matches(label.as_str()).count(),
            1,
            "duplicate label {label}: {joined}"
        );
    }
    for forbidden in [
        "1.2.826",
        "study.",
        "series.",
        "SYNTHETIC",
        "Synthetic grid",
    ] {
        assert!(
            !joined.contains(forbidden),
            "foreign label {forbidden}: {joined}"
        );
    }
    assert_eq!(image_clips.len(), 4);
    for (texture, clip) in image_clips {
        let place = PlaceId::ALL
            .into_iter()
            .find(|place| ids[place.index()] == texture)
            .expect("own texture");
        let cell = outcome.geometries[place.index()]
            .expect("place geometry")
            .area;
        assert!(clip.min.x >= cell.min.x - 0.01 && clip.max.x <= cell.max.x + 0.01);
        assert!(clip.min.y >= cell.min.y - 0.01 && clip.max.y <= cell.max.y + 0.01);
    }
}

fn assert_target_presets_and_manual_window(
    app: &mut KddvApp,
    ctx: &egui::Context,
    route: AcceptanceRoute,
    now: &mut u64,
) {
    focus_place(app, ctx, route, PlaceId::ONE, now);
    tap_key(app, ctx, egui::Key::Num2, now);
    assert_eq!(app.window_slot(), WindowSlot::Two);
    {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        assert_eq!(
            directory
                .workspace
                .place(PlaceId::ONE)
                .window_choice()
                .preset(),
            WindowSlot::Two
        );
        assert_eq!(
            directory
                .workspace
                .place(PlaceId::TWO)
                .window_choice()
                .preset(),
            WindowSlot::One
        );
    }
    focus_place(app, ctx, route, PlaceId::TWO, now);
    tap_key(app, ctx, egui::Key::Num4, now);
    assert_eq!(app.window_slot(), WindowSlot::Four);
    {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        assert_eq!(
            directory
                .workspace
                .place(PlaceId::ONE)
                .window_choice()
                .preset(),
            WindowSlot::Two
        );
        assert_eq!(
            directory
                .workspace
                .place(PlaceId::TWO)
                .window_choice()
                .preset(),
            WindowSlot::Four
        );
    }

    render_places_events(ctx, app, Vec::new());
    let geometry = app.active_view_geometry().expect("target geometry");
    let start = geometry.area.center();
    let moved = start + egui::vec2(24.0, 12.0);
    app.process_pointer_events(
        &[
            pointer_moved(start),
            w_press_on_physical_key(),
            pointer_moved(moved),
            w_release_on_physical_key(),
        ],
        ms(*now),
    );
    *now += 1;
    let manual = {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        let two = directory.workspace.place(PlaceId::TWO).window_choice();
        assert!(two.manual().is_some(), "W drag must set manual W/C");
        assert!(directory
            .workspace
            .place(PlaceId::ONE)
            .window_choice()
            .manual()
            .is_none());
        assert!(directory
            .workspace
            .place(PlaceId::THREE)
            .window_choice()
            .manual()
            .is_none());
        assert!(directory
            .workspace
            .place(PlaceId::FOUR)
            .window_choice()
            .manual()
            .is_none());
        two.manual().expect("manual values")
    };
    assert_eq!(app.current_window_values(), manual);
}

fn assert_target_zoom_space_and_measurement(
    app: &mut KddvApp,
    ctx: &egui::Context,
    route: AcceptanceRoute,
    now: &mut u64,
) {
    focus_place(app, ctx, route, PlaceId::ONE, now);
    let one_camera = {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        directory.workspace.place(PlaceId::ONE).camera()
    };
    focus_place(app, ctx, route, PlaceId::TWO, now);
    render_places_events(ctx, app, Vec::new());
    let two_camera_before = {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        directory.workspace.place(PlaceId::TWO).camera()
    };
    assert!(app.zoom_camera(1, 1), "zoom on target place");
    {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        assert_ne!(
            directory.workspace.place(PlaceId::TWO).camera(),
            two_camera_before
        );
        assert_eq!(directory.workspace.place(PlaceId::ONE).camera(), one_camera);
    }
    tap_key(app, ctx, egui::Key::Space, now);
    {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        let image = directory
            .view(PlaceId::TWO)
            .expect("two view")
            .frame
            .image();
        assert_eq!(
            directory.workspace.place(PlaceId::TWO).camera(),
            Camera::fit(image.display_width(), image.display_height())
        );
        assert_eq!(directory.workspace.place(PlaceId::ONE).camera(), one_camera);
    }

    let geometry = app.active_view_geometry().expect("measure geometry");
    let a = geometry.area.center() + egui::vec2(-32.0, -16.0);
    let b = geometry.area.center() + egui::vec2(32.0, 16.0);
    assert!(app.start_tool(ToolKind::Ruler, ms(*now)));
    *now += 1;
    app.process_early_input(
        &[
            pointer_moved(a),
            pointer_button(a, egui::PointerButton::Primary, true),
        ],
        ms(*now),
        ctx,
    );
    *now += 1;
    app.process_early_input(
        &[
            pointer_moved(b),
            pointer_button(b, egui::PointerButton::Primary, false),
        ],
        ms(*now),
        ctx,
    );
    *now += 1;
    tap_key(app, ctx, egui::Key::Enter, now);
    assert!(app.active_tool.is_none(), "ruler committed");
    let two_key = app.current_frame_key().expect("two frame key");
    assert_eq!(app.measurements.get(two_key).len(), 1);
    focus_place(app, ctx, route, PlaceId::ONE, now);
    let overlays = app.prepare_directory_overlays();
    assert_eq!(overlays[PlaceId::TWO.index()].fixed.len(), 1);
    assert!(overlays[PlaceId::ONE.index()].fixed.is_empty());
}

fn mouse_click_compact(
    app: &mut KddvApp,
    ctx: &egui::Context,
    place: PlaceId,
    action: PointerAction,
    now: &mut u64,
) {
    render_places_events(ctx, app, Vec::new());
    let center = grid_center(app, place);
    render_places_events(ctx, app, vec![pointer_moved(center)]);
    let target = action_center(app, action);
    click_pos(app, ctx, target, now);
}

fn mouse_return_from_mpr(app: &mut KddvApp, ctx: &egui::Context, now: &mut u64) {
    let mut map = PointerMap::default();
    let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(area),
            ..Default::default()
        },
        |ui| {
            assert!(draw_return_to_2d_action(ui, area, &mut map).is_some());
        },
    );
    output.textures_delta.clear();
    let button = map
        .regions()
        .iter()
        .find(|region| {
            matches!(
                region.kind,
                PointerRegionKind::Action(PointerAction::ReturnTo2D)
            )
        })
        .expect("2D action region")
        .rect;
    app.pointer_map = map;
    app.view_geometry_layout = Some(place_layout(app));
    app.view_geometry_expanded = place_expanded(app);
    let center = egui::pos2(
        ((button.min_x + button.max_x) * 0.5) as f32,
        ((button.min_y + button.max_y) * 0.5) as f32,
    );
    app.process_early_input(
        &[
            pointer_moved(center),
            pointer_button(center, egui::PointerButton::Primary, true),
        ],
        ms(*now),
        ctx,
    );
    *now += 1;
    app.process_early_input(
        &[pointer_button(center, egui::PointerButton::Primary, false)],
        ms(*now),
        ctx,
    );
    *now += 1;
}

fn wait_for_mpr(app: &mut KddvApp, ctx: &egui::Context, now: &mut u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        app.poll_mpr(ctx, ms(*now));
        *now += 1;
        if app.mpr.is_some() {
            return true;
        }
        if app.mpr_pending.is_none() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    false
}

fn assert_expand_mpr_and_collapse(
    app: &mut KddvApp,
    ctx: &egui::Context,
    route: AcceptanceRoute,
    now: &mut u64,
) {
    focus_place(app, ctx, route, PlaceId::TWO, now);
    match route {
        AcceptanceRoute::Keyboard => tap_key(app, ctx, egui::Key::Enter, now),
        AcceptanceRoute::Mouse => mouse_click_compact(
            app,
            ctx,
            PlaceId::TWO,
            PointerAction::ExpandPlace(PlaceId::TWO),
            now,
        ),
    }
    assert!(place_expanded(app));
    assert_eq!(active_place(app), PlaceId::TWO);

    tap_key(app, ctx, egui::Key::Tab, now);
    assert!(wait_for_mpr(app, ctx, now), "grid MPR preparation");
    assert_eq!(
        app.mpr_origin,
        Some(MprOrigin {
            place: PlaceId::TWO,
            layout: Layout::Grid,
            expanded: true,
        })
    );
    match route {
        AcceptanceRoute::Keyboard => tap_key(app, ctx, egui::Key::V, now),
        AcceptanceRoute::Mouse => mouse_return_from_mpr(app, ctx, now),
    }
    assert!(app.mpr.is_none());
    assert!(app.mpr_origin.is_none());
    assert_eq!(active_place(app), PlaceId::TWO);
    assert_eq!(place_layout(app), Layout::Grid);
    assert!(place_expanded(app));
    assert_eq!(view_count(app), 4);

    match route {
        AcceptanceRoute::Keyboard => tap_key(app, ctx, egui::Key::Enter, now),
        AcceptanceRoute::Mouse => {
            mouse_click_compact(app, ctx, PlaceId::TWO, PointerAction::ToggleExpand, now)
        }
    }
    assert!(!place_expanded(app));
    assert_eq!(active_place(app), PlaceId::TWO);
}

fn assert_layout_shrink_and_restore(
    app: &mut KddvApp,
    ctx: &egui::Context,
    route: AcceptanceRoute,
    now: &mut u64,
) {
    match route {
        AcceptanceRoute::Keyboard => {
            tap_key(app, ctx, egui::Key::V, now);
            tap_key(app, ctx, egui::Key::Num2, now);
            assert_eq!(place_layout(app), Layout::Pair);
            assert_eq!(view_count(app), 4);
            tap_key(app, ctx, egui::Key::V, now);
            tap_key(app, ctx, egui::Key::Num4, now);
            assert_eq!(place_layout(app), Layout::Grid);
        }
        AcceptanceRoute::Mouse => {
            mouse_choose_layout(app, ctx, Layout::Pair, now);
            assert_eq!(place_layout(app), Layout::Pair);
            assert_eq!(view_count(app), 4);
            mouse_choose_layout(app, ctx, Layout::Grid, now);
            assert_eq!(place_layout(app), Layout::Grid);
        }
    }
    assert_eq!(view_count(app), 4);
}

fn assert_reopen_during_decode(
    app: &mut KddvApp,
    ctx: &egui::Context,
    route: AcceptanceRoute,
    source: FixtureSource,
    now: &mut u64,
) {
    focus_place(app, ctx, route, PlaceId::THREE, now);
    tap_key(app, ctx, egui::Key::K, now);
    {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        assert!(
            directory
                .workspace
                .place(PlaceId::THREE)
                .session()
                .is_loading(),
            "scroll request must be pending before F5"
        );
    }
    let generation_before = app.generation;
    tap_key(app, ctx, egui::Key::F5, now);
    assert!(matches!(app.state, ViewState::Picker));
    assert_eq!(app.generation, generation_before + 1);
    for _ in 0..1000 {
        app.poll_decode(ctx, ms(*now));
        *now += 1;
        let worker = app.decode_worker.as_ref().expect("worker");
        if worker.pending_len() == 0
            && worker.result_len() == 0
            && worker.stats().in_flight_cpu_bytes == 0
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let stats = app.decode_worker.as_ref().expect("worker").stats();
    assert_eq!(stats.in_flight_cpu_bytes, 0);
    assert_eq!(stats.displayed_cpu_bytes, 0);
    let worker = app.decode_worker.as_ref().expect("worker");
    assert_eq!(worker.pending_len(), 0);
    assert_eq!(worker.result_len(), 0);
    assert!(app.thumbnail_textures.is_empty());
    assert_eq!(app.thumbnails.cache_len(), 0);
    assert!(app.measurements.is_empty());
    assert!(app.ellipse_cache.is_empty());
    assert!(app.mpr.is_none());

    open_fixture_source(app, ctx, route, source, now);
    assert!(app.series_list_modal.is_some(), "two studies open the list");
    let catalog = {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        assert_eq!(directory.workspace.layout(), Layout::Single);
        assert_eq!(directory.workspace.active(), PlaceId::ONE);
        directory.workspace.catalog().clone()
    };
    assert_fixture_catalog(&catalog);
    cancel_series_list(app, ctx, route, now);
    wait_single_shown(app, ctx, now);
    assert_eq!(view_count(app), 1);
    assert_eq!(view_count_for(app, PlaceId::ONE), 1);
    assert_eq!(place_hu(app, PlaceId::ONE), fixture_hu(&catalog.series[0]));
    assert_eq!(app.generation, generation_before + 2);
    assert!(app.measurements.is_empty());
    assert!(app.thumbnail_textures.is_empty());
    assert!(app.ellipse_cache.is_empty());
    assert!(app.mpr.is_none());
    assert_eq!(place_layout(app), Layout::Single);
    assert_eq!(active_place(app), PlaceId::ONE);
}

fn view_count_for(app: &KddvApp, place: PlaceId) -> usize {
    match &app.state {
        ViewState::Directory(directory) => usize::from(directory.view(place).is_some()),
        _ => 0,
    }
}

#[test]
#[ignore = "needs synthetic fixtures: set KDDV_N07_FIXTURES to the fixture root"]
fn n14g_two_date_grid_folder_zip_keyboard_mouse_end_to_end() {
    let root = std::env::var_os("KDDV_N07_FIXTURES")
        .map(PathBuf::from)
        .expect("KDDV_N07_FIXTURES is not set");
    for (route_index, route) in [AcceptanceRoute::Keyboard, AcceptanceRoute::Mouse]
        .into_iter()
        .enumerate()
    {
        for source in [FixtureSource::Folder, FixtureSource::Zip] {
            let ctx = egui::Context::default();
            let dir = TestDir::new(&format!(
                "n14g-{}-{}",
                if route == AcceptanceRoute::Keyboard {
                    "keyboard"
                } else {
                    "mouse"
                },
                if source == FixtureSource::Folder {
                    "folder"
                } else {
                    "zip"
                }
            ));
            let path = source.path(&root);
            assert!(path.exists(), "missing fixture {path:?}");
            let entries = vec![
                kddv_native::picker::Entry {
                    name: "two-dates-grid".into(),
                    path: root.join("two-dates-grid"),
                    kind: kddv_native::picker::EntryKind::Directory,
                },
                kddv_native::picker::Entry {
                    name: "two-dates-grid.zip".into(),
                    path: root.join("two-dates-grid.zip"),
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
            let mut now = route_index as u64 * 1000 + source.index() as u64 * 200;

            open_fixture_source(&mut app, &ctx, route, source, &mut now);
            let catalog = {
                let ViewState::Directory(directory) = &app.state else {
                    panic!("not directory");
                };
                assert_eq!(directory.sources_total, 1);
                assert_eq!(directory.sources_failed, 0);
                directory.workspace.catalog().clone()
            };
            assert_fixture_catalog(&catalog);
            cancel_series_list(&mut app, &ctx, route, &mut now);
            open_grid_layout(&mut app, &ctx, route, &mut now);
            for (offset, place) in [PlaceId::TWO, PlaceId::THREE, PlaceId::FOUR]
                .into_iter()
                .enumerate()
            {
                assign_series(
                    &mut app,
                    &ctx,
                    route,
                    place,
                    place.index(),
                    &catalog,
                    &mut now,
                );
                assert_eq!(place.index(), offset + 1);
            }
            wait_all_shown(&mut app, &ctx, [0, 1, 2, 3], &mut now);
            for place in PlaceId::ALL {
                let expected = fixture_hu(&catalog.series[place.index()]);
                assert_eq!(place_hu(&app, place), expected, "{place:?}");
            }
            let mut values: Vec<f64> = PlaceId::ALL
                .into_iter()
                .map(|place| place_hu(&app, place))
                .collect();
            values.sort_by(|a, b| a.total_cmp(b));
            values.dedup();
            assert_eq!(values.len(), 4, "independent HU values");

            assert_labels_and_textures(&mut app, &ctx);
            assert_target_presets_and_manual_window(&mut app, &ctx, route, &mut now);
            assert_target_zoom_space_and_measurement(&mut app, &ctx, route, &mut now);
            assert_expand_mpr_and_collapse(&mut app, &ctx, route, &mut now);
            assert_layout_shrink_and_restore(&mut app, &ctx, route, &mut now);
            assert_reopen_during_decode(&mut app, &ctx, route, source, &mut now);
        }
    }
}
