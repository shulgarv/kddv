//! Shared fixtures for binary-level tests.
#![allow(dead_code)]

use crate::*;

pub(super) fn elem_short(group: u16, element: u16, vr: &[u8; 2], value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&group.to_le_bytes());
    out.extend_from_slice(&element.to_le_bytes());
    out.extend_from_slice(vr);
    out.extend_from_slice(&(value.len() as u16).to_le_bytes());
    out.extend_from_slice(value);
    out
}

pub(super) fn elem_long(group: u16, element: u16, vr: &[u8; 2], value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&group.to_le_bytes());
    out.extend_from_slice(&element.to_le_bytes());
    out.extend_from_slice(vr);
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&(value.len() as u32).to_le_bytes());
    out.extend_from_slice(value);
    out
}

fn text_bytes(text: &str, pad: u8) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    if bytes.len() % 2 != 0 {
        bytes.push(pad);
    }
    bytes
}

pub(super) fn text_elem(group: u16, element: u16, vr: &[u8; 2], text: &str, pad: u8) -> Vec<u8> {
    elem_short(group, element, vr, &text_bytes(text, pad))
}

pub(super) fn us_elem(group: u16, element: u16, value: u16) -> Vec<u8> {
    elem_short(group, element, b"US", &value.to_le_bytes())
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

pub(super) fn stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let offset = out.len() as u32;
        let crc = crc32(data);
        let size = data.len() as u32;
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let central_offset = out.len() as u32;
    let central_size = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&central_size.to_le_bytes());
    out.extend_from_slice(&central_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

pub(super) fn key_event(
    key: egui::Key,
    physical_key: Option<egui::Key>,
    pressed: bool,
    modifiers: egui::Modifiers,
) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key,
        pressed,
        repeat: false,
        modifiers,
    }
}

pub(super) fn repeat_key_event(key: egui::Key, physical_key: Option<egui::Key>) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key,
        pressed: true,
        repeat: true,
        modifiers: egui::Modifiers::NONE,
    }
}

pub(super) fn press(key: egui::Key, physical_key: Option<egui::Key>) -> egui::Event {
    key_event(key, physical_key, true, egui::Modifiers::NONE)
}

pub(super) fn wheel(delta_y: f32, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, delta_y),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers,
    }
}

pub(super) fn args(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

pub(super) fn directory_app_with_series(series_frames: &[usize]) -> KddvApp {
    use kddv_native::series::{Catalog, FrameRef, Series};

    let catalog = Catalog {
        series: series_frames
            .iter()
            .enumerate()
            .map(|(series_index, &frames)| Series {
                study_instance_uid: "study.1".into(),
                series_instance_uid: format!("series.{}", series_index + 1),
                series_number: Some((series_index + 1) as i64),
                frames: (0..frames)
                    .map(|index| {
                        FrameRef::file(
                            format!("series-{series_index}-frame-{index}.dcm"),
                            format!("sop.{series_index}.{index}"),
                            index as f64,
                        )
                    })
                    .collect(),
                ..Series::default()
            })
            .collect(),
        skipped: 0,
        sources_total: 1,
        sources_failed: 0,
    };
    KddvApp {
        state: ViewState::Directory(DirectoryView {
            workspace: Workspace::from_session(Session::new(catalog)),
            shown: None,
            other_views: [None, None, None],
            skipped: 0,
            sources_total: 1,
            sources_failed: 0,
        }),
        picker: PickerModel::new(PathBuf::from("/tmp")),
        picker_fallback: None,
        picker_refresh_at: None,
        workdir: PickerWorkdir::default(),
        workdir_notice_until: Duration::ZERO,
        picker_history: PickerHistory::default(),
        pending_picker_folder: None,
        open_pool: None,
        list_pool: None,
        decode_worker: None,
        generation: 0,
        single_window: WindowChoice::default(),
        window_levels: WindowLevels::default(),
        w_held: false,
        z_mouse_held: false,
        zoom_y: None,
        w_anchor: None,
        last_pointer_pos: None,
        trace_start: None,
        show_info: true,
        first_frame_logged: false,
        scroll_to_selection: false,
        animation_clock: Instant::now(),
        loader_visual: None,
        gestures: GestureController::default(),
        single_camera: Camera::default(),
        single_camera_key: None,
        view_geometry: None,
        view_geometries: [None; 4],
        view_geometry_layout: None,
        view_geometry_expanded: false,
        view_place_rects: None,
        pointer_map: PointerMap::default(),
        view_route: ViewRoute::default(),
        measurements: MeasurementStore::default(),
        measurement_nav: None,
        measurement_panel_scroll: false,
        measurements_panel: false,
        measurements_panel_rect: None,
        active_tool: None,
        tool_drag: None,
        preserve_cross_scroll: false,
        ellipse_cache: HashMap::new(),
        pointer_gesture: None,
        last_middle_click: None,
        grid_click: Default::default(),
        gg_prefix: None,
        scroll_trace: ScrollTrace::new(true),
        viewer_settings: ViewerSettings::default(),
        cursor_auto_hide: CursorAutoHide::default(),
        help_modal: None,
        series_list_modal: None,
        thumbnails: Thumbnails::disabled(0),
        thumbnail_textures: HashMap::new(),
        settings_modal: None,
        settings_path: None,
        windows_modal: None,
        windows_path: None,
        mpr_loader: kddv_native::mpr_load::MprLoader::spawn(|| {}),
        mpr_pending: None,
        mpr_warmup: None,
        mpr: None,
        max_texture_side: usize::MAX,
        mpr_notice: None,
        slab_entry_dialog: None,
        slab_hold: None,
        mpr_prepared_ui: None,
        pair: None,
        pair_pending: None,
        pair_session: kddv_native::session::PairMprSession::new(),
        pair_notice: None,
        sync_setup: None,
        sync_route: SyncRoute::new(),
        sync_alt_held: false,
        sync_alt_active: false,
    }
}

pub(super) fn directory_app(frames: usize) -> KddvApp {
    directory_app_with_series(&[frames])
}

pub(super) fn default_window_values(slot: WindowSlot) -> WindowValues {
    WindowLevels::default().level(slot).values()
}

pub(super) fn requested_position(app: &KddvApp) -> kddv_native::session::Position {
    match &app.state {
        ViewState::Directory(directory) => directory.session().requested_position(),
        _ => panic!("not in a directory view"),
    }
}

pub(super) fn install_viewer_geometry(app: &mut KddvApp, image_width: f64, image_height: f64) {
    let ctx = egui::Context::default();
    let frame = FrameState::new();
    let texture = ctx.load_texture(
        "viewer-geometry-test",
        gray_image(&frame),
        egui::TextureOptions::LINEAR,
    );
    if let ViewState::Directory(directory) = &mut app.state {
        directory.shown = Some(LoadedView { frame, texture });
    }
    app.view_geometry = Some(ViewGeometry {
        area: egui::Rect::from_min_size(egui::pos2(10.0, 40.0), egui::vec2(800.0, 600.0)),
        image_width,
        image_height,
    });
    app.camera_mut().reset_fit(image_width, image_height);
    app.set_camera_key(Some(CameraKey::Series {
        generation: app.generation,
        series: 0,
    }));
}

pub(super) fn pointer_button(
    pos: egui::Pos2,
    button: egui::PointerButton,
    pressed: bool,
) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

pub(super) fn pointer_moved(pos: egui::Pos2) -> egui::Event {
    egui::Event::PointerMoved(pos)
}

pub(super) fn pointer_button_with_modifiers(
    pos: egui::Pos2,
    button: egui::PointerButton,
    pressed: bool,
    modifiers: egui::Modifiers,
) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers,
    }
}

pub(super) fn set_view_area_height(app: &mut KddvApp, height: f32) {
    let mut geometry = app.view_geometry.expect("view geometry");
    geometry.area =
        egui::Rect::from_min_size(geometry.area.min, egui::vec2(geometry.area.width(), height));
    app.view_geometry = Some(geometry);
}

pub(super) fn drag_start(app: &KddvApp) -> egui::Pos2 {
    app.view_geometry.expect("view geometry").area.center()
}

pub(super) fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

pub(super) fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

pub(super) fn dispatch_viewer_events(
    app: &mut KddvApp,
    events: &[egui::Event],
    now: Duration,
) -> (bool, Option<u64>) {
    let parsed = parsed_viewer_events(events);
    let (changed, owner) = app.process_viewer_events(&parsed, now);
    if changed && matches!(app.state, ViewState::Directory(_)) {
        app.sync_directory_now(now, owner);
    }
    (changed, owner)
}

pub(super) fn complete_directory_decode(app: &mut KddvApp) {
    let ViewState::Directory(directory) = &mut app.state else {
        panic!("not a directory view");
    };
    let id = directory
        .session()
        .outstanding_id()
        .expect("an outstanding request");
    let image = kddv_native::frame::Image::new(2, 2, [1.0, 1.0], vec![0.0; 4]).unwrap();
    let generation = directory.session().generation();
    let outcome = directory.session_mut().handle_response(
        DecodeResponse {
            generation,
            id,
            result: Ok(image),
        },
        8192,
    );
    assert!(matches!(outcome, ResponseOutcome::Shown { .. }));
}

pub(super) fn outstanding_id(app: &KddvApp) -> Option<u64> {
    match &app.state {
        ViewState::Directory(directory) => directory.session().outstanding_id(),
        _ => None,
    }
}

pub(super) fn save_scroll_only(path: &std::path::Path) {
    settings::save_to(path, ViewerSettings::default()).expect("save scroll");
}

pub(super) fn w_press_on_physical_key() -> egui::Event {
    // Logical key from another layout, physical position is W.
    key_event(
        egui::Key::Z,
        Some(egui::Key::W),
        true,
        egui::Modifiers::NONE,
    )
}

pub(super) fn w_release_on_physical_key() -> egui::Event {
    key_event(
        egui::Key::Z,
        Some(egui::Key::W),
        false,
        egui::Modifiers::NONE,
    )
}

pub(super) fn w_repeat_on_physical_key() -> egui::Event {
    repeat_key_event(egui::Key::W, Some(egui::Key::W))
}

pub(super) fn shown_frame(app: &KddvApp) -> &FrameState {
    match &app.state {
        ViewState::Directory(directory) => &directory.shown.as_ref().expect("shown frame").frame,
        ViewState::Synthetic(view) | ViewState::Image(view) => &view.frame,
        _ => panic!("no shown frame"),
    }
}

pub(super) fn shown_pixels(app: &KddvApp) -> Vec<u8> {
    shown_frame(app).pixels().to_vec()
}

pub(super) fn current_outstanding(app: &KddvApp) -> Option<u64> {
    match &app.state {
        ViewState::Directory(directory) => directory.session().outstanding_id(),
        _ => None,
    }
}

pub(super) fn sync_current_request(app: &mut KddvApp, now: Duration) {
    app.sync_directory_now(now, None);
}

pub(super) fn measurement_app(columns: usize, rows: usize, spacing: [f64; 2]) -> KddvApp {
    let mut app = directory_app(1);
    let image = kddv_native::frame::Image::new(columns, rows, spacing, vec![0.0; columns * rows])
        .expect("valid synthetic image");
    let (width, height) = (image.display_width(), image.display_height());
    let ctx = egui::Context::default();
    let frame = FrameState::from_image(image.clone());
    let texture = ctx.load_texture(
        "measurement-test-frame",
        gray_image(&frame),
        egui::TextureOptions::LINEAR,
    );
    let ViewState::Directory(directory) = &mut app.state else {
        panic!("not a directory");
    };
    let request = directory.session_mut().sync().expect("initial request");
    let generation = directory.session().generation();
    let outcome = directory.session_mut().handle_response(
        DecodeResponse {
            generation,
            id: request.id,
            result: Ok(image),
        },
        8192,
    );
    assert!(matches!(outcome, ResponseOutcome::Shown { .. }));
    directory.shown = Some(LoadedView { frame, texture });
    app.view_geometry = Some(ViewGeometry {
        area: egui::Rect::from_min_size(egui::pos2(10.0, 40.0), egui::vec2(800.0, 600.0)),
        image_width: width,
        image_height: height,
    });
    app.camera_mut().reset_fit(width, height);
    app.set_camera_key(Some(CameraKey::Series {
        generation: app.generation,
        series: 0,
    }));
    app
}

pub(super) fn active_ruler(app: &KddvApp) -> LineDraft {
    let tool = app.active_tool.expect("active tool");
    match tool.draft {
        ToolDraft::Ruler(draft) => draft,
        ToolDraft::RulerPending
        | ToolDraft::Ellipse(_)
        | ToolDraft::CrossRuler(_)
        | ToolDraft::CobbAngle(_) => {
            panic!("expected started ruler")
        }
    }
}

pub(super) fn active_ellipse(app: &KddvApp) -> EllipseMeasurement {
    let tool = app.active_tool.expect("active tool");
    match tool.draft {
        ToolDraft::Ellipse(ellipse) => ellipse,
        ToolDraft::RulerPending
        | ToolDraft::Ruler(_)
        | ToolDraft::CrossRuler(_)
        | ToolDraft::CobbAngle(_) => {
            panic!("expected ellipse")
        }
    }
}

pub(super) fn active_cobb(app: &KddvApp) -> CobbAngleDraft {
    let tool = app.active_tool.expect("active tool");
    match tool.draft {
        ToolDraft::CobbAngle(draft) => draft,
        _ => panic!("expected cobb angle draft"),
    }
}

pub(super) fn release_key(key: egui::Key) -> egui::Event {
    key_event(key, Some(key), false, egui::Modifiers::NONE)
}

pub(super) fn measurement_app_series(
    series_frames: &[usize],
    columns: usize,
    rows: usize,
    spacing: [f64; 2],
) -> KddvApp {
    let mut app = directory_app_with_series(series_frames);
    let image = kddv_native::frame::Image::new(columns, rows, spacing, vec![0.0; columns * rows])
        .expect("valid synthetic image");
    let (width, height) = (image.display_width(), image.display_height());
    let ctx = egui::Context::default();
    let frame = FrameState::from_image(image.clone());
    let texture = ctx.load_texture(
        "measurement-series-test-frame",
        gray_image(&frame),
        egui::TextureOptions::LINEAR,
    );
    let ViewState::Directory(directory) = &mut app.state else {
        panic!("not a directory");
    };
    let request = directory.session_mut().sync().expect("initial request");
    let generation = directory.session().generation();
    let outcome = directory.session_mut().handle_response(
        DecodeResponse {
            generation,
            id: request.id,
            result: Ok(image),
        },
        8192,
    );
    assert!(matches!(outcome, ResponseOutcome::Shown { .. }));
    directory.shown = Some(LoadedView { frame, texture });
    app.view_geometry = Some(ViewGeometry {
        area: egui::Rect::from_min_size(egui::pos2(10.0, 40.0), egui::vec2(800.0, 600.0)),
        image_width: width,
        image_height: height,
    });
    app.camera_mut().reset_fit(width, height);
    app.set_camera_key(Some(CameraKey::Series {
        generation: app.generation,
        series: 0,
    }));
    app
}

pub(super) fn complete_pending_directory_frame(
    app: &mut KddvApp,
    ctx: &egui::Context,
    now: Duration,
) {
    let image =
        kddv_native::frame::Image::new(32, 32, [1.0, 1.0], vec![0.0; 1024]).expect("frame image");
    complete_pending_directory_frame_with(app, ctx, now, image);
}

pub(super) fn complete_pending_directory_frame_with(
    app: &mut KddvApp,
    ctx: &egui::Context,
    now: Duration,
    image: kddv_native::frame::Image,
) {
    let (id, generation) = match &app.state {
        ViewState::Directory(directory) => (
            directory
                .session()
                .outstanding_id()
                .expect("pending directory request"),
            directory.session().generation(),
        ),
        _ => panic!("not a directory"),
    };
    let outcome = {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not a directory");
        };
        directory.session_mut().handle_response(
            DecodeResponse {
                generation,
                id,
                result: Ok(image),
            },
            8192,
        )
    };
    app.apply_decode_outcome(
        ctx,
        id,
        outcome,
        WindowSlot::One,
        default_window_values(WindowSlot::One),
        now,
    );
}

pub(super) fn active_cross(app: &KddvApp) -> CrossRulerMeasurement {
    let tool = app.active_tool.expect("active tool");
    match tool.draft {
        ToolDraft::CrossRuler(ruler) => ruler,
        _ => panic!("expected cross ruler"),
    }
}

static TEST_TEMP_COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub(super) struct TestDir(PathBuf);

impl TestDir {
    pub(super) fn new(tag: &str) -> Self {
        let id = TEST_TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("kddv-main-{tag}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create test directory");
        Self(path)
    }

    pub(super) fn path(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
