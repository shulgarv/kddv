//! N15g: only the picker listing and the display are synthetic. Drive the real
//! picker, series list, workspace, draft, loader and decoder with egui events.
use super::{ExpectedSeries, CROSS_HU, EXPECTED_SERIES, LANDMARK_MM};
use crate::tests::common::*;
use crate::tests::grid_acceptance::{
    click_pos, grid_center, mouse_choose_layout, render_grid_actions, screen_rect, screen_vec,
    wait_for_open,
};
use crate::tests::sync_common::{camera_of, shown_slice, tap, workspace_of};
use crate::tests::sync_controls::menu_click_action;
use crate::tests::sync_linked::wait_idle;
use crate::tests::sync_setup::{action_rect, render_grid};
use crate::*;
use eframe::egui::{Key, PointerButton};
use kddv_native::picker::{Entry, EntryKind};
use kddv_native::sync_route::SyncMenuAction;
use kddv_native::view_route::PointerAction;

mod workspace;

// Newer and older dates first, followed by their second phases.
fn reference(place: PlaceId) -> ExpectedSeries {
    let mut series = EXPECTED_SERIES.into_iter();
    series.nth([2, 0, 3, 1][place.index()]).expect("reference")
}

fn click_frames(pos: egui::Pos2) -> [Vec<egui::Event>; 3] {
    [
        vec![pointer_moved(pos)],
        vec![
            pointer_moved(pos),
            pointer_button(pos, PointerButton::Primary, true),
        ],
        vec![
            pointer_moved(pos),
            pointer_button(pos, PointerButton::Primary, false),
        ],
    ]
}

struct Run {
    app: KddvApp,
    ctx: egui::Context,
    now: u64,
    mouse: bool,
}

impl Run {
    fn key(&mut self, key: Key) {
        tap(&mut self.app, &self.ctx, key, &mut self.now);
    }

    fn send(&mut self, events: &[egui::Event]) {
        self.app
            .process_early_input(events, ms(self.now), &self.ctx);
        self.now += 1;
    }

    fn settle(&mut self) {
        assert!(wait_idle(&mut self.app, &self.ctx, &mut self.now));
        render_grid(&self.ctx, &mut self.app, screen_vec());
    }

    fn list_frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        let mut actions = Vec::new();
        let mut modal = SeriesListModalAction::None;
        let picker = matches!(self.app.state, ViewState::Picker);
        let output = self.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen_rect()),
                events,
                ..Default::default()
            },
            |ui| {
                if picker {
                    draw_picker(
                        ui,
                        &self.app.picker,
                        self.app.workdir.directory(),
                        self.app.workdir.notice(),
                        false,
                        &mut actions,
                    );
                } else {
                    modal = self.app.draw_series_list(ui.ctx());
                }
            },
        );
        for action in actions {
            self.app.apply_ui_action(action, &self.ctx);
        }
        if !matches!(modal, SeriesListModalAction::None) {
            self.app.apply_series_list_action(modal, ms(self.now));
        }
        self.now += 1;
        output
    }

    fn click_label(&mut self, label: &str, checkbox: bool) {
        // Sizing pass, then hit-test against the actual painted row, not a row ID.
        let _ = self.list_frame(Vec::new());
        let output = self.list_frame(Vec::new());
        let pos = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    let mut pos = t.pos + t.galley.size() * 0.5;
                    if checkbox {
                        pos.x = t.pos.x - 27.0;
                    }
                    Some(pos)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing synthetic UI label: {label}"));
        for frame in click_frames(pos) {
            let _ = self.list_frame(frame);
        }
    }

    fn open(&mut self, name: &str, kind: EntryKind) {
        let root = PathBuf::from(std::env::var_os("KDDV_N07_FIXTURES").expect("fixture root"));
        self.app.state = ViewState::Picker;
        self.app.picker = PickerModel::new(root.clone());
        let id = self.app.picker.request(root.clone());
        assert!(self.app.picker.apply_result(
            id,
            Ok(vec![Entry {
                name: name.into(),
                path: root.join(name),
                kind
            }])
        ));
        self.app.open_pool = OpenPool::spawn(|| {});
        let wake = self.ctx.clone();
        self.app.decode_worker = DecodeWorker::spawn(move || wake.request_repaint());
        if self.mouse {
            self.click_label(name, true);
            assert_eq!(self.app.picker.marked_count(), 1);
            self.click_label("Открыть выбранные (1) (Enter)", false);
        } else {
            self.key(Key::Space);
            self.key(Key::Enter);
        }
        wait_for_open(&mut self.app, &self.ctx, &mut self.now);
        assert!(self.app.series_list_modal.is_some());
        self.assign(PlaceId::ONE);
    }

    fn assign(&mut self, place: PlaceId) {
        if place != PlaceId::ONE {
            if self.mouse {
                let center = grid_center(&self.app, place);
                for events in click_frames(center) {
                    let mut actions = Vec::new();
                    let _ = render_grid_actions(&self.ctx, &mut self.app, events, &mut actions);
                    for action in actions {
                        self.app.apply_ui_action(action, &self.ctx);
                    }
                }
            } else {
                for _ in 0..4 {
                    if workspace_of(&self.app).active() == place {
                        break;
                    }
                    self.key(Key::L);
                }
                self.key(Key::S);
            }
        }
        let label = reference(place).description;
        let dialog = self.app.series_list_modal.as_ref().expect("series picker");
        assert_eq!(dialog.target.place, place);
        let row = dialog
            .model
            .rows()
            .iter()
            .position(|row| row.description.as_deref() == Some(label))
            .expect("synthetic series");
        let index = dialog.model.rows()[row].series_index;
        if self.mouse {
            self.click_label(label, false);
        } else {
            let focus = dialog.model.focus();
            for _ in 0..focus.abs_diff(row) {
                self.key(if row > focus { Key::J } else { Key::K });
            }
            self.key(Key::Enter);
        }
        assert!(self.app.series_list_modal.is_none());
        self.settle();
        assert_eq!(
            workspace_of(&self.app)
                .place(place)
                .session()
                .shown()
                .expect("assigned frame")
                .position
                .series,
            index
        );
    }

    fn action(&mut self, action: PointerAction) {
        let pos = action_rect(&self.app, action)
            .expect("visible action")
            .center();
        click_pos(&mut self.app, &self.ctx, pos, &mut self.now);
    }

    fn step(&mut self, place: PlaceId, next: bool) {
        if self.mouse {
            let pos = grid_center(&self.app, place);
            self.send(&[
                pointer_moved(pos),
                wheel(if next { 1.0 } else { -1.0 }, egui::Modifiers::NONE),
            ]);
        } else {
            self.key(if next { Key::K } else { Key::J });
        }
        self.settle();
    }

    fn place_anchor(&mut self, place: PlaceId) {
        let spec = reference(place);
        let target = spec.landmark_frame - 1;
        let initial = shown_slice(&self.app, place).expect("initial image");
        for _ in 0..initial.abs_diff(target) {
            self.step(place, target > initial);
        }
        assert_eq!(shown_slice(&self.app, place), Some(target));
        let g = self.app.view_geometries[place.index()].expect("cell");
        let camera = camera_of(&self.app, place);
        let scale = camera
            .scale(
                g.viewport_width(),
                g.viewport_height(),
                g.image_width,
                g.image_height,
            )
            .expect("scale");
        let (x, y) = spec.landmark_pixel;
        let desired = [
            (x as f64 + 0.5) * spec.pixel_spacing[1],
            (y as f64 + 0.5) * spec.pixel_spacing[0],
        ];
        let delta = |axis: usize| (camera.center()[axis] - desired[axis]) * scale;
        if self.mouse {
            let start = g.area.center();
            let end = start + egui::vec2(delta(0) as f32, delta(1) as f32);
            self.send(&[
                pointer_button(start, PointerButton::Middle, true),
                pointer_moved(end),
                pointer_button(end, PointerButton::Middle, false),
            ]);
        } else {
            for (axis, negative, positive) in [(0, Key::H, Key::L), (1, Key::K, Key::J)] {
                let d = delta(axis);
                let key = if d < 0.0 { negative } else { positive };
                for _ in 0..(d.abs() / 6.0).round() as usize {
                    self.send(&[
                        press(Key::Q, Some(Key::Q)),
                        press(key, Some(key)),
                        release_key(key),
                        release_key(Key::Q),
                    ]);
                }
            }
        }
        let center = camera_of(&self.app, place).center();
        for axis in 0..2 {
            let error_points = (center[axis] - desired[axis]).abs() * scale;
            assert!(
                error_points <= if self.mouse { 0.001 } else { 3.001 },
                "{place:?} anchor error {error_points}"
            );
        }
        self.settle();
        if self.mouse {
            self.action(PointerAction::AcceptAnchorSetup);
        } else {
            self.key(Key::Enter);
        }
        self.settle();
    }

    fn check(&self, places: &[PlaceId], offset: f64) {
        let ViewState::Directory(dir) = &self.app.state else {
            unreachable!()
        };
        let controller = dir.workspace.sync_controller().expect("installed link");
        let plan = controller.plan().expect("physical plan");
        assert_eq!(controller.common_offset_mm()[2], offset);
        for &place in places {
            let spec = reference(place);
            let session = dir.workspace.place(place).session();
            let anchor = controller.member(place).expect("member").anchor();
            assert_eq!(anchor.frame_index + 1, spec.landmark_frame);
            for (actual, expected) in anchor.patient_mm.into_iter().zip(LANDMARK_MM) {
                assert!((actual - expected).abs() < if self.mouse { 0.001 } else { 0.4 });
            }
            let depth = spec.step_mm * (spec.landmark_frame - 1) as f64 + offset;
            let target = plan.target(place).expect("target");
            assert_eq!(target.target_depth_mm(), depth);
            let last = (spec.frames - 1) as f64 * spec.step_mm;
            if !(0.0..=last).contains(&depth) {
                assert!(matches!(
                    target.slice,
                    kddv_native::sync::SyncSliceTarget::OutOfCoverage { .. }
                ));
                assert!(session.is_out_of_coverage());
                assert!(session.requested().is_none() && session.shown().is_none());
                assert!(dir.view(place).is_none());
                continue;
            }
            // Uniform N15a reference; at exact half steps take the lower index.
            let slice = (depth / spec.step_mm - 0.5).ceil() as usize;
            assert!(
                matches!(target.slice, kddv_native::sync::SyncSliceTarget::Frame { index, .. } if index == slice)
            );
            assert!(!session.is_out_of_coverage());
            let shown = session.shown().expect("shown").position;
            assert_eq!(session.requested(), Some(shown));
            assert_eq!(shown.slice, slice);
            let image = dir.view(place).expect("published image").frame.image();
            assert_eq!(
                image.hu_at(0, 0),
                Some(1000.0 * spec.series_id as f64 + slice as f64)
            );
            let (x, y) = spec.landmark_pixel;
            if offset == 0.0 {
                assert_eq!(image.hu_at(x, y), Some(CROSS_HU));
            }
            let center = camera_of(&self.app, place).center();
            for axis in 0..2 {
                let spacing = spec.pixel_spacing[1 - axis];
                let lps = spec.first_position[axis] + center[axis] - spacing * 0.5;
                assert!((lps - anchor.patient_mm[axis]).abs() < 1e-6);
            }
        }
    }

    fn compare(&mut self, layout: Layout) {
        if self.mouse {
            mouse_choose_layout(&mut self.app, &self.ctx, layout, &mut self.now);
        } else {
            self.key(Key::V);
            self.key(if layout == Layout::Pair {
                Key::Num2
            } else {
                Key::Num4
            });
        }
        self.settle();
        let places = &PlaceId::ALL[..layout.visible_count()];
        for &place in &places[1..] {
            self.assign(place);
        }
        if self.mouse {
            self.action(PointerAction::OpenSyncMenu);
            let action = menu_click_action(&self.ctx, &self.app, SyncMenuAction::SetAnchors)
                .expect("anchor menu item");
            self.app.apply_sync_menu_action(action, ms(self.now));
            self.now += 1;
        } else {
            self.key(Key::C);
            self.key(Key::Enter);
        }
        self.settle();
        for _ in places {
            let place = self
                .app
                .sync_setup
                .as_ref()
                .expect("anchor draft")
                .current_place();
            self.place_anchor(place);
        }
        assert!(self.app.sync_setup.is_none());
        self.check(places, 0.0);
        if !self.mouse {
            for _ in places {
                if workspace_of(&self.app).active() == PlaceId::ONE {
                    break;
                }
                self.key(Key::L);
            }
        }
        let mut level = 0;
        for end in [-5, 5, 0] {
            while level != end {
                let next = end > level;
                self.step(PlaceId::ONE, next);
                level += if next { 1 } else { -1 };
                self.check(places, level as f64 * 1.5);
            }
        }
        if !self.mouse {
            self.key(Key::L);
        }
        self.step(PlaceId::TWO, true);
        self.check(places, 1.25);
        self.step(PlaceId::TWO, false);
        self.check(places, 0.0);
    }
}

#[test]
#[ignore = "needs synthetic sync-two-dates folder and ZIP"]
fn n15g_linked_folder_zip_keyboard_mouse() {
    for mouse in [false, true] {
        for layout in [Layout::Pair, Layout::Grid] {
            for (name, kind) in [
                ("sync-two-dates", EntryKind::Directory),
                ("sync-two-dates.zip", EntryKind::File),
            ] {
                eprintln!("N15g: {name}, {layout:?}, mouse={mouse}");
                let mut run = Run {
                    app: directory_app(1),
                    ctx: egui::Context::default(),
                    now: 1,
                    mouse,
                };
                run.open(name, kind);
                run.compare(layout);
            }
        }
    }
}
