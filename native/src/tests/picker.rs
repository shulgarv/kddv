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

    let generation = app.generation;
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(7), &ctx);
    assert!(matches!(app.state, ViewState::Picker));
    assert_eq!(app.generation, generation + 1);
    assert_eq!(visible_names(&app.picker), vec!["dates-a", "second.ZIP"]);
    assert_eq!(app.picker.selected(), Some(1));
    assert_eq!(app.picker.selected_file(), Some(archive));
    assert!(!app.picker.has_marks());
    app.apply_ui_action(UiAction::PickerToggleMark(0), &ctx);
    assert_eq!(app.picker.marked_paths(), vec![folder.clone()]);
    app.apply_ui_action(UiAction::PickerInput(PickerInput::ClearMarks), &ctx);
    assert!(!app.picker.has_marks());
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(8), &ctx);
    assert_eq!(app.picker.selected(), Some(0));
    assert_eq!(app.picker.selected_directory(), Some(folder));
}

#[test]
fn picker_opens_damaged_zip_as_error_and_f5_returns_to_filtered_list() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("n17d-damaged");
    let root = dir.path();
    std::fs::create_dir_all(root.join("folder")).unwrap();
    let broken = root.join("broken.ZIP");
    std::fs::write(&broken, b"not a ZIP").unwrap();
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

    app.apply_ui_action(UiAction::OpenHelp, &ctx);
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
