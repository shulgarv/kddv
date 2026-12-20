//! Picker filtering, damaged archives and keyboard-opening tests (N17d).

use super::common::*;
use crate::*;
use kddv_native::cancel::CancelFlag;
use kddv_native::picker::{list_directory, Entry};
use kddv_native::series::StudyDate;
use std::path::Path;
use std::time::{Duration, Instant};

fn elem_short(group: u16, element: u16, vr: &[u8; 2], value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&group.to_le_bytes());
    out.extend_from_slice(&element.to_le_bytes());
    out.extend_from_slice(vr);
    out.extend_from_slice(&(value.len() as u16).to_le_bytes());
    out.extend_from_slice(value);
    out
}

fn elem_long(group: u16, element: u16, vr: &[u8; 2], value: &[u8]) -> Vec<u8> {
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

fn text_elem(group: u16, element: u16, vr: &[u8; 2], text: &str, pad: u8) -> Vec<u8> {
    elem_short(group, element, vr, &text_bytes(text, pad))
}

fn us_elem(group: u16, element: u16, value: u16) -> Vec<u8> {
    elem_short(group, element, b"US", &value.to_le_bytes())
}

fn synthetic_dicom(
    study_uid: &str,
    series_uid: &str,
    date: &str,
    z: f64,
    pixel_value: u16,
) -> Vec<u8> {
    const CT_IMAGE_STORAGE: &str = "1.2.840.10008.5.1.4.1.1.2";
    const EXPLICIT_LE: &str = "1.2.840.10008.1.2.1";
    let sop = format!("{series_uid}.{}", z as i64 + 1);
    let mut meta_body = Vec::new();
    meta_body.extend(text_elem(0x0002, 0x0002, b"UI", CT_IMAGE_STORAGE, 0));
    meta_body.extend(text_elem(0x0002, 0x0003, b"UI", &sop, 0));
    meta_body.extend(text_elem(0x0002, 0x0010, b"UI", EXPLICIT_LE, 0));
    let mut meta = elem_short(
        0x0002,
        0x0000,
        b"UL",
        &(meta_body.len() as u32).to_le_bytes(),
    );
    meta.extend(meta_body);

    let mut dataset = Vec::new();
    dataset.extend(text_elem(0x0008, 0x0016, b"UI", CT_IMAGE_STORAGE, 0));
    dataset.extend(text_elem(0x0008, 0x0018, b"UI", &sop, 0));
    dataset.extend(text_elem(0x0008, 0x0020, b"DA", date, b' '));
    dataset.extend(text_elem(0x0008, 0x0060, b"CS", "CT", b' '));
    dataset.extend(text_elem(0x0020, 0x000D, b"UI", study_uid, 0));
    dataset.extend(text_elem(0x0020, 0x000E, b"UI", series_uid, 0));
    dataset.extend(text_elem(
        0x0020,
        0x0032,
        b"DS",
        &format!("0\\0\\{z}"),
        b' ',
    ));
    dataset.extend(text_elem(0x0020, 0x0037, b"DS", "1\\0\\0\\0\\1\\0", b' '));
    dataset.extend(us_elem(0x0028, 0x0002, 1));
    dataset.extend(text_elem(0x0028, 0x0004, b"CS", "MONOCHROME2", b' '));
    dataset.extend(us_elem(0x0028, 0x0010, 2));
    dataset.extend(us_elem(0x0028, 0x0011, 2));
    dataset.extend(text_elem(0x0028, 0x0030, b"DS", "1\\1", b' '));
    dataset.extend(us_elem(0x0028, 0x0100, 16));
    dataset.extend(us_elem(0x0028, 0x0101, 16));
    dataset.extend(us_elem(0x0028, 0x0102, 15));
    dataset.extend(us_elem(0x0028, 0x0103, 0));
    dataset.extend(text_elem(0x0028, 0x1052, b"DS", "-1024", b' '));
    dataset.extend(text_elem(0x0028, 0x1053, b"DS", "1", b' '));
    let mut pixel_bytes = Vec::with_capacity(8);
    for _ in 0..4 {
        pixel_bytes.extend_from_slice(&pixel_value.to_le_bytes());
    }
    dataset.extend(elem_long(0x7FE0, 0x0010, b"OW", &pixel_bytes));

    let mut file = vec![0u8; 128];
    file.extend_from_slice(b"DICM");
    file.extend_from_slice(&meta);
    file.extend_from_slice(&dataset);
    file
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

fn stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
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

fn visible_names(picker: &PickerModel) -> Vec<String> {
    picker.entries().iter().map(Entry::display_name).collect()
}

fn set_modified(path: &Path, time: std::time::SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

fn load_picker_listing(app: &mut KddvApp, root: &Path) {
    app.state = ViewState::Picker;
    app.picker = PickerModel::new(root.to_path_buf());
    let id = app.picker.request(root.to_path_buf());
    let entries = list_directory(root, &CancelFlag::new())
        .expect("listing completed")
        .expect("listing succeeded");
    assert!(app.picker.apply_result(id, Ok(entries)));
}

fn wait_past_loading(app: &mut KddvApp, ctx: &egui::Context) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.poll_open(ctx);
        if !matches!(app.state, ViewState::Loading) {
            return;
        }
        assert!(Instant::now() < deadline, "open timeout");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn wait_picker_listing(app: &mut KddvApp) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.poll_list();
        if app.picker.is_listed() && !app.picker.is_loading() {
            return;
        }
        assert!(Instant::now() < deadline, "listing timeout");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn sample_dicom(study: &str, date: &str, pixel: u16) -> Vec<u8> {
    let series = format!("{study}.1");
    synthetic_dicom(study, &series, date, 0.0, pixel)
}

#[test]
fn picker_keyboard_route_opens_two_dates_from_marked_folder_and_zip_and_f5_returns() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("n17d-two-dates");
    let root = dir.path();
    let folder = root.join("dates-a");
    std::fs::create_dir_all(&folder).unwrap();
    let first = synthetic_dicom(
        "1.2.826.0.1.3680043.10.543.10.1",
        "1.2.826.0.1.3680043.10.543.10.1.1",
        "20240115",
        0.0,
        1024,
    );
    std::fs::write(folder.join("first.dcm"), first).unwrap();
    let second = synthetic_dicom(
        "1.2.826.0.1.3680043.10.543.10.2",
        "1.2.826.0.1.3680043.10.543.10.2.1",
        "20240220",
        0.0,
        1174,
    );
    let archive = root.join("second.ZIP");
    std::fs::write(&archive, stored_zip(&[("second.dcm", second.as_slice())])).unwrap();
    let folder_time = folder.metadata().unwrap().modified().unwrap();
    set_modified(&archive, folder_time - Duration::from_secs(60));
    std::fs::write(root.join("image.dcm"), b"ignored").unwrap();
    std::fs::write(root.join("notes.txt"), b"ignored").unwrap();

    let mut app = directory_app(1);
    load_picker_listing(&mut app, root);
    app.open_pool = OpenPool::spawn(|| {});
    let wake_ctx = ctx.clone();
    app.decode_worker = DecodeWorker::spawn(move || wake_ctx.request_repaint());
    assert_eq!(visible_names(&app.picker), vec!["dates-a", "second.ZIP"]);
    assert_eq!(app.picker.selected(), Some(0));

    app.process_early_input(
        &[press(egui::Key::Space, Some(egui::Key::Space))],
        ms(0),
        &ctx,
    );
    assert_eq!(app.picker.marked_paths(), vec![folder.clone()]);
    app.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(1), &ctx);
    assert_eq!(app.picker.selected(), Some(1));
    app.process_early_input(
        &[press(egui::Key::Space, Some(egui::Key::Space))],
        ms(2),
        &ctx,
    );
    assert_eq!(
        app.picker.marked_paths(),
        vec![folder.clone(), archive.clone()]
    );
    assert_eq!(app.picker.selected(), Some(1));
    app.process_early_input(
        &[press(egui::Key::Space, Some(egui::Key::Space))],
        ms(3),
        &ctx,
    );
    assert_eq!(app.picker.marked_paths(), vec![folder.clone()]);
    app.process_early_input(
        &[press(egui::Key::Space, Some(egui::Key::Space))],
        ms(4),
        &ctx,
    );
    assert_eq!(
        app.picker.marked_paths(),
        vec![folder.clone(), archive.clone()]
    );
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(5),
        &ctx,
    );
    assert!(matches!(app.state, ViewState::Loading));
    assert!(!app.picker.has_marks());
    wait_past_loading(&mut app, &ctx);

    let catalog = match &app.state {
        ViewState::Directory(directory) => directory.workspace.catalog().clone(),
        _ => panic!("opened sources did not produce a directory"),
    };
    assert_eq!(catalog.series.len(), 2);
    assert_eq!(study_count(&catalog), 2);
    assert_eq!(catalog.sources_total, 2);
    assert_eq!(catalog.sources_failed, 0);
    let mut dates: Vec<String> = catalog
        .series
        .iter()
        .filter_map(|series| match &series.study_date {
            StudyDate::Date(date) => Some(date.clone()),
            _ => None,
        })
        .collect();
    dates.sort();
    assert_eq!(dates, vec!["20240115".to_string(), "20240220".to_string()]);
    assert!(app.series_list_modal.is_some());
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(6),
        &ctx,
    );
    assert!(app.series_list_modal.is_none());
    assert!(matches!(app.state, ViewState::Directory(_)));

    // A download finishes while the viewer is open, shifting the selected row.
    std::fs::copy(&archive, root.join("new.zip")).unwrap();
    set_modified(&root.join("new.zip"), folder_time + Duration::from_secs(60));
    app.list_pool = ListPool::spawn(|| {});
    let generation = app.generation;
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(7), &ctx);
    assert!(matches!(app.state, ViewState::Picker));
    assert_eq!(app.generation, generation + 1);
    wait_picker_listing(&mut app);
    assert_eq!(
        visible_names(&app.picker),
        vec!["new.zip", "dates-a", "second.ZIP"]
    );
    assert_eq!(app.picker.selected(), Some(2));
    assert_eq!(app.picker.selected_file(), Some(archive));
    assert!(!app.picker.has_marks());
    app.apply_ui_action(UiAction::PickerToggleMark(1), &ctx);
    assert_eq!(app.picker.marked_paths(), vec![folder.clone()]);
    app.apply_picker_input(PickerInput::ClearMarks);
    assert!(!app.picker.has_marks());
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(8), &ctx);
    assert_eq!(app.picker.selected_directory(), Some(folder));
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(9), &ctx);
    assert_eq!(app.picker.selected(), Some(0));
    assert_eq!(app.picker.selected_file(), Some(root.join("new.zip")));
}

#[test]
fn picker_opens_damaged_zip_as_error_and_f5_returns_to_filtered_list() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("n17d-damaged");
    let root = dir.path();
    std::fs::create_dir_all(root.join("folder")).unwrap();
    let broken = root.join("broken.ZIP");
    std::fs::write(&broken, b"not a ZIP").unwrap();
    set_modified(
        &broken,
        std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000),
    );
    std::fs::write(root.join("ignored.txt"), b"ignored").unwrap();

    let mut app = directory_app(1);
    load_picker_listing(&mut app, root);
    app.open_pool = OpenPool::spawn(|| {});
    assert_eq!(visible_names(&app.picker), vec!["folder", "broken.ZIP"]);
    app.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(0), &ctx);
    assert_eq!(app.picker.selected_file(), Some(broken.clone()));
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(1),
        &ctx,
    );
    assert!(matches!(app.state, ViewState::Loading));
    wait_past_loading(&mut app, &ctx);
    match &app.state {
        ViewState::Error { message, .. } => {
            assert_eq!(*message, LoadError::Corrupt.message());
        }
        _ => panic!("damaged archive must show an error"),
    }
    assert_eq!(app.picker_history.preferred(), None);

    let generation = app.generation;
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(2), &ctx);
    assert!(matches!(app.state, ViewState::Picker));
    assert_eq!(app.generation, generation + 1);
    assert_eq!(visible_names(&app.picker), vec!["folder", "broken.ZIP"]);
    assert_eq!(app.picker.selected_file(), Some(broken));
}

#[test]
fn picker_help_action_opens_opening_topic_and_keeps_focus_and_marks() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("n17d-help");
    std::fs::write(dir.path().join("study.ZIP"), b"broken but listed").unwrap();
    let mut app = directory_app(1);
    load_picker_listing(&mut app, dir.path());
    assert_eq!(visible_names(&app.picker), vec!["study.ZIP"]);
    assert!(app.picker.toggle_mark_selected());
    let marked = app.picker.marked_paths();
    let selected = app.picker.selected();

    app.process_early_input(&[press(egui::Key::F1, Some(egui::Key::F1))], ms(0), &ctx);
    let dialog = app.help_modal.as_ref().expect("help opened from picker");
    assert_eq!(dialog.topic, help::HelpTopic::Opening);
    assert!(dialog.query.is_empty());
    assert!(matches!(app.state, ViewState::Picker));
    assert_eq!(app.picker.selected(), selected);
    assert_eq!(app.picker.marked_paths(), marked);

    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(0),
        &ctx,
    );
    assert!(app.help_modal.is_none());
    assert!(matches!(app.state, ViewState::Picker));
}

#[test]
fn picker_ctrl_backspace_returns_from_a_listing_error() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("picker-back");
    let mut app = directory_app(1);
    load_picker_listing(&mut app, dir.path());
    let id = app.picker.request(dir.path().join("missing"));
    assert!(app.picker.apply_result(id, Err(LoadError::Io)));
    app.list_pool = ListPool::spawn(|| {});
    let back = key_event(egui::Key::Backspace, None, true, egui::Modifiers::CTRL);
    app.process_early_input(&[back], ms(0), &ctx);
    wait_picker_listing(&mut app);
    assert_eq!(app.picker.current_path(), dir.path());
    assert!(app.picker.error_message().is_none());
}

#[test]
fn picker_workdir_shortcuts_save_and_clear_without_touching_settings() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("n17e-workdir-ui");
    let work = dir.path().join("work");
    let state = dir.path().join("state");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(work.join("a.ZIP"), b"listed only").unwrap();
    let workdir_file = state.join("kddv-native-workdir");
    let settings_file = dir.path().join("scroll.conf");
    let windows_file = dir.path().join("windows.conf");
    std::fs::write(&settings_file, "settings-unchanged").unwrap();
    std::fs::write(&windows_file, "windows-unchanged").unwrap();

    let mut app = directory_app(1);
    load_picker_listing(&mut app, &work);
    app.workdir = PickerWorkdir::load(Some(workdir_file.clone()));
    app.settings_path = Some(settings_file.clone());
    app.windows_path = Some(windows_file.clone());
    assert!(app.picker.toggle_mark_selected());
    let selected = app.picker.selected();
    let marked = app.picker.marked_paths();

    let ctrl = egui::Modifiers::CTRL;
    let shortcut = |modifiers| key_event(egui::Key::D, Some(egui::Key::D), true, modifiers);
    for modifiers in [egui::Modifiers::NONE, ctrl | egui::Modifiers::ALT] {
        app.process_early_input(&[shortcut(modifiers)], ms(0), &ctx);
        assert!(app.workdir.directory().is_none());
        assert!(!workdir_file.exists());
    }
    app.process_early_input(&[shortcut(ctrl)], ms(1), &ctx);
    assert_eq!(app.workdir.directory(), Some(work.as_path()));
    assert_eq!(app.workdir.notice(), Some("Рабочая папка сохранена"));
    assert_eq!(
        std::fs::read_to_string(&workdir_file).unwrap(),
        format!("{}\n", work.display())
    );
    assert_eq!(
        std::fs::read_to_string(&settings_file).unwrap(),
        "settings-unchanged"
    );
    assert_eq!(
        std::fs::read_to_string(&windows_file).unwrap(),
        "windows-unchanged"
    );
    assert_eq!(app.picker.selected(), selected);
    assert_eq!(app.picker.marked_paths(), marked);

    // A fresh process sees only the one explicitly saved path.
    let fresh = PickerWorkdir::load(Some(workdir_file.clone()));
    assert_eq!(fresh.directory(), Some(work.as_path()));
    assert_eq!(fresh.notice(), None);

    app.process_early_input(&[shortcut(ctrl | egui::Modifiers::SHIFT)], ms(2), &ctx);
    assert_eq!(app.workdir.directory(), None);
    assert_eq!(app.workdir.notice(), Some("Рабочая папка сброшена"));
    assert!(!workdir_file.exists());
    assert_eq!(
        std::fs::read_to_string(&settings_file).unwrap(),
        "settings-unchanged"
    );
    assert_eq!(
        std::fs::read_to_string(&windows_file).unwrap(),
        "windows-unchanged"
    );
}

#[test]
fn picker_session_history_prefers_frequent_folder_for_f5_not_navigation() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("n17e-history");
    let root = dir.path();
    let dir_a = root.join("dir_a");
    let dir_b = root.join("dir_b");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();
    std::fs::write(
        dir_a.join("a.dcm"),
        sample_dicom("1.2.826.0.1.3680043.10.543.20.1", "20240115", 1024),
    )
    .unwrap();
    std::fs::write(
        dir_b.join("b.dcm"),
        sample_dicom("1.2.826.0.1.3680043.10.543.20.2", "20240220", 1174),
    )
    .unwrap();

    let mut app = directory_app(1);
    load_picker_listing(&mut app, &dir_a);
    app.list_pool = ListPool::spawn(|| {});
    app.open_pool = OpenPool::spawn(|| {});
    let wake_ctx = ctx.clone();
    app.decode_worker = DecodeWorker::spawn(move || wake_ctx.request_repaint());

    for step in 0u64..2 {
        app.process_early_input(
            &[press(egui::Key::Num2, Some(egui::Key::Num2))],
            ms(step * 10),
            &ctx,
        );
        assert!(matches!(app.state, ViewState::Loading));
        wait_past_loading(&mut app, &ctx);
        assert!(matches!(app.state, ViewState::Directory(_)));
        app.process_early_input(
            &[press(egui::Key::F5, Some(egui::Key::F5))],
            ms(step * 10 + 1),
            &ctx,
        );
        assert!(matches!(app.state, ViewState::Picker));
        assert_eq!(app.picker.current_path(), dir_a.as_path());
    }
    assert_eq!(app.picker_history.preferred(), Some(dir_a.as_path()));

    // Moving through the tree is not an open: only the open action counts.
    app.process_early_input(
        &[press(egui::Key::Backspace, Some(egui::Key::Backspace))],
        ms(30),
        &ctx,
    );
    wait_picker_listing(&mut app);
    assert_eq!(app.picker.current_path(), root);
    if app.picker.selected_directory().as_ref() == Some(&dir_a) {
        app.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(31), &ctx);
    }
    assert_eq!(app.picker.selected_directory(), Some(dir_b.clone()));
    let ctrl_enter = key_event(
        egui::Key::Enter,
        Some(egui::Key::Enter),
        true,
        egui::Modifiers::CTRL,
    );
    app.process_early_input(&[ctrl_enter], ms(32), &ctx);
    wait_picker_listing(&mut app);
    assert_eq!(app.picker.current_path(), dir_b.as_path());
    app.process_early_input(
        &[press(egui::Key::Num2, Some(egui::Key::Num2))],
        ms(33),
        &ctx,
    );
    assert!(matches!(app.state, ViewState::Loading));
    wait_past_loading(&mut app, &ctx);
    assert!(matches!(app.state, ViewState::Directory(_)));

    // dir_a was opened twice, dir_b once: F5 prefers dir_a even though dir_b is newer.
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(34), &ctx);
    assert!(matches!(app.state, ViewState::Picker));
    wait_picker_listing(&mut app);
    assert_eq!(app.picker.current_path(), dir_a.as_path());
}

#[test]
fn picker_cancelled_open_is_not_counted_and_missing_folder_falls_back() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("n17e-cancel-missing");
    let root = dir.path();
    let dir_a = root.join("dir_a");
    let dir_b = root.join("dir_b");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();
    std::fs::write(
        dir_a.join("a.dcm"),
        sample_dicom("1.2.826.0.1.3680043.10.543.20.3", "20240115", 1024),
    )
    .unwrap();

    let mut cancelled = directory_app(1);
    load_picker_listing(&mut cancelled, &dir_a);
    cancelled.open_pool = OpenPool::spawn(|| {});
    let wake_ctx = ctx.clone();
    cancelled.decode_worker = DecodeWorker::spawn(move || wake_ctx.request_repaint());
    cancelled.process_early_input(
        &[press(egui::Key::Num2, Some(egui::Key::Num2))],
        ms(0),
        &ctx,
    );
    assert!(matches!(cancelled.state, ViewState::Loading));
    cancelled.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(1), &ctx);
    assert!(matches!(cancelled.state, ViewState::Picker));
    std::thread::sleep(Duration::from_millis(30));
    cancelled.poll_open(&ctx);
    assert!(matches!(cancelled.state, ViewState::Picker));
    assert_eq!(cancelled.picker_history.preferred(), None);

    // A successful open disappears before F5; the saved workdir is the fallback.
    let mut app = directory_app(1);
    load_picker_listing(&mut app, &dir_a);
    app.list_pool = ListPool::spawn(|| {});
    app.open_pool = OpenPool::spawn(|| {});
    let wake_ctx = ctx.clone();
    app.decode_worker = DecodeWorker::spawn(move || wake_ctx.request_repaint());
    let workdir_file = root.join("state").join("kddv-native-workdir");
    let mut workdir = PickerWorkdir::load(Some(workdir_file));
    assert!(workdir.set_current(&dir_b));
    app.workdir = workdir;
    app.process_early_input(
        &[press(egui::Key::Num2, Some(egui::Key::Num2))],
        ms(2),
        &ctx,
    );
    wait_past_loading(&mut app, &ctx);
    assert!(matches!(app.state, ViewState::Directory(_)));
    assert_eq!(app.picker_history.preferred(), Some(dir_a.as_path()));
    std::fs::remove_dir_all(&dir_a).unwrap();
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(3), &ctx);
    assert!(matches!(app.state, ViewState::Picker));
    wait_picker_listing(&mut app);
    assert_eq!(app.picker.current_path(), dir_b.as_path());
}

#[test]
fn picker_explicit_cli_open_is_not_counted_and_f5_uses_saved_workdir() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("n17e-cli-workdir");
    let root = dir.path();
    let work = root.join("work");
    let cli_folder = root.join("cli");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&cli_folder).unwrap();
    let cli_file = cli_folder.join("cli.dcm");
    std::fs::write(
        &cli_file,
        sample_dicom("1.2.826.0.1.3680043.10.543.20.4", "20240115", 1024),
    )
    .unwrap();
    let workdir_file = root.join("state").join("kddv-native-workdir");
    let mut workdir = PickerWorkdir::load(Some(workdir_file));
    assert!(workdir.set_current(&work));

    let mut app = directory_app(1);
    app.workdir = workdir;
    app.list_pool = ListPool::spawn(|| {});
    app.open_pool = OpenPool::spawn(|| {});
    let wake_ctx = ctx.clone();
    app.decode_worker = DecodeWorker::spawn(move || wake_ctx.request_repaint());
    app.open_study(cli_file);
    assert!(matches!(app.state, ViewState::Loading));
    wait_past_loading(&mut app, &ctx);
    assert!(matches!(app.state, ViewState::Image(_)));
    assert_eq!(app.picker_history.preferred(), None);

    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(1), &ctx);
    assert!(matches!(app.state, ViewState::Picker));
    wait_picker_listing(&mut app);
    assert_eq!(app.picker.current_path(), work.as_path());
    assert_eq!(app.picker.error_message(), None);
}
