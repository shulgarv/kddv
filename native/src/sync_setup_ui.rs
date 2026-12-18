//! Binary-side temporary anchor placement: test entry, input routing and
//! transactional application of `kddv_native::sync_setup::SyncSetupDraft`.

use super::*;
use kddv_native::sync_setup::{AnchorAccept, SetupError, SyncSetupDraft};

fn setup_pixel_matches(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() <= 1e-9 && (a[1] - b[1]).abs() <= 1e-9
}

impl KddvApp {
    /// Entry for the temporary anchor setup from the link menu or tests.
    pub(super) fn start_sync_anchor_setup(&mut self, now: Duration) -> Result<(), SetupError> {
        self.start_anchor_draft(now, false)
    }

    pub(super) fn start_anchor_draft(
        &mut self,
        now: Duration,
        confirmed: bool,
    ) -> Result<(), SetupError> {
        if self.mpr.is_some()
            || self.mpr_pending.is_some()
            || self.active_tool.is_some()
            || self.help_modal.is_some()
            || self.series_list_modal.is_some()
            || self.settings_modal.is_some()
            || self.windows_modal.is_some()
            || self.sync_setup.is_some()
        {
            return Err(SetupError::Unavailable);
        }
        let draft = {
            let ViewState::Directory(directory) = &mut self.state else {
                return Err(SetupError::Unavailable);
            };
            if directory.workspace.generation() != self.generation {
                return Err(SetupError::GenerationChanged);
            }
            if directory.workspace.has_suspended_sync() {
                return Err(SetupError::Unavailable);
            }
            SyncSetupDraft::begin_with_confirmation(&mut directory.workspace, confirmed)?
        };
        self.sync_setup = Some(draft);
        self.sync_route.close_menu();
        self.sync_route.clear_correction();
        self.interrupt_holds_and_anchors(now);
        self.sync_directory_now(now, None);
        Ok(())
    }

    pub(super) fn discard_stale_sync_setup(&mut self) {
        let Some(setup) = self.sync_setup.as_ref() else {
            return;
        };
        let stale = match &self.state {
            ViewState::Directory(directory) => {
                setup.generation() != self.generation
                    || setup.generation() != directory.workspace.generation()
            }
            _ => true,
        };
        if stale {
            self.sync_setup = None;
        }
    }

    pub(super) fn cancel_sync_anchor_setup(&mut self, now: Duration) -> bool {
        let Some(draft) = self.sync_setup.take() else {
            return false;
        };
        let restored = match &mut self.state {
            ViewState::Directory(directory) => draft.cancel(&mut directory.workspace),
            _ => false,
        };
        if restored {
            self.interrupt_holds_and_anchors(now);
            self.sync_directory_now(now, None);
        }
        restored
    }

    fn sync_setup_pixel(&self) -> Result<[f64; 2], SetupError> {
        let ViewState::Directory(directory) = &self.state else {
            return Err(SetupError::Unavailable);
        };
        let Some(setup) = self.sync_setup.as_ref() else {
            return Err(SetupError::Unavailable);
        };
        if setup.generation() != directory.workspace.generation() {
            return Err(SetupError::GenerationChanged);
        }
        let place = setup.current_place();
        if directory.workspace.active() != place {
            return Err(SetupError::FrameNotCurrent);
        }
        let session = directory.workspace.place(place).session();
        let series_index = session.assigned_series().ok_or(SetupError::Unassigned)?;
        let position = session.requested().ok_or(SetupError::FrameNotShown)?;
        let shown = session.shown().ok_or(SetupError::FrameNotShown)?;
        if shown.position != position || position.series != series_index {
            return Err(SetupError::FrameNotCurrent);
        }
        let series = directory
            .workspace
            .catalog()
            .series
            .get(series_index)
            .ok_or(SetupError::Unassigned)?;
        let frame = series
            .frames
            .get(position.slice)
            .ok_or(SetupError::FrameNotCurrent)?;
        if shown.sop_instance_uid != frame.sop_instance_uid {
            return Err(SetupError::FrameNotCurrent);
        }
        let view = directory.view(place).ok_or(SetupError::FrameNotShown)?;
        let image = view.frame.image();
        if image.columns() != frame.columns
            || image.rows() != frame.rows
            || !setup_pixel_matches(image.pixel_spacing(), frame.pixel_spacing)
        {
            return Err(SetupError::FrameNotCurrent);
        }
        let geometry = self.active_view_geometry().ok_or(SetupError::NoGeometry)?;
        if !geometry.area.width().is_finite()
            || !geometry.area.height().is_finite()
            || geometry.area.width() <= 0.0
            || geometry.area.height() <= 0.0
        {
            return Err(SetupError::NoGeometry);
        }
        let expected_width = frame.columns as f64 * frame.pixel_spacing[1];
        let expected_height = frame.rows as f64 * frame.pixel_spacing[0];
        if (geometry.image_width - expected_width).abs() > 1e-9
            || (geometry.image_height - expected_height).abs() > 1e-9
        {
            return Err(SetupError::NoGeometry);
        }
        let pixel =
            kddv_native::measure::physical_to_pixel(self.camera().center(), frame.pixel_spacing);
        if !pixel[0].is_finite() || !pixel[1].is_finite() {
            return Err(SetupError::NonFinite);
        }
        Ok(pixel)
    }

    pub(super) fn accept_sync_anchor_point(&mut self, now: Duration) -> bool {
        self.discard_stale_sync_setup();
        if self.sync_setup.is_none() {
            return false;
        }
        let pixel = match self.sync_setup_pixel() {
            Ok(pixel) => pixel,
            Err(error) => {
                if let Some(setup) = self.sync_setup.as_mut() {
                    setup.set_error(Some(error));
                }
                return false;
            }
        };
        let outcome = {
            let ViewState::Directory(directory) = &mut self.state else {
                return false;
            };
            let Some(setup) = self.sync_setup.as_mut() else {
                return false;
            };
            match setup.accept_current(&mut directory.workspace, pixel) {
                Ok(outcome) => outcome,
                Err(_) => return false,
            }
        };
        match outcome {
            AnchorAccept::Next => {
                self.interrupt_holds_and_anchors(now);
                self.sync_directory_now(now, None);
                true
            }
            AnchorAccept::Complete => self.finish_sync_anchor_setup(now),
        }
    }

    fn finish_sync_anchor_setup(&mut self, now: Duration) -> bool {
        let (controller, leader, current_place) = {
            let ViewState::Directory(directory) = &self.state else {
                return false;
            };
            let Some(setup) = self.sync_setup.as_ref() else {
                return false;
            };
            let controller = match setup.build_controller(&directory.workspace) {
                Ok(controller) => controller,
                Err(error) => {
                    let leader = setup.leader();
                    let current_place = setup.current_place();
                    let _ = (leader, current_place);
                    if let Some(setup) = self.sync_setup.as_mut() {
                        setup.set_error(Some(error));
                    }
                    return false;
                }
            };
            (controller, setup.leader(), setup.current_place())
        };
        let leader_scale = self.sync_leader_physical_scale(leader);
        let install = {
            let ViewState::Directory(directory) = &mut self.state else {
                return false;
            };
            directory.workspace.activate_for_sync_setup(leader);
            let result = directory
                .workspace
                .install_sync_with_scale(controller, leader_scale);
            if result.is_err() {
                directory.workspace.activate_for_sync_setup(current_place);
            }
            result
        };
        if let Err(error) = install {
            if let Some(setup) = self.sync_setup.as_mut() {
                setup.set_error(Some(SetupError::Sync(error)));
            }
            return false;
        }
        self.sync_setup = None;
        let slot = self.window_slot();
        let values = self.current_window_values();
        self.apply_window_to_views(slot, values);
        self.interrupt_holds_and_anchors(now);
        self.sync_directory_now(now, None);
        true
    }

    pub(super) fn handle_sync_anchor_setup_input(
        &mut self,
        events: &[egui::Event],
        f5: bool,
        escape: bool,
        enter: bool,
        now: Duration,
        ctx: &egui::Context,
    ) -> EarlyInput {
        let blocked = EarlyInput {
            blocking: true,
            close_window: false,
            apply_settings: false,
            apply_windows: false,
        };
        if f5 {
            self.return_to_picker(ctx);
            return blocked;
        }
        if escape {
            let _ = self.cancel_sync_anchor_setup(now);
            return blocked;
        }
        if enter {
            let _ = self.accept_sync_anchor_point(now);
            return blocked;
        }
        self.process_pointer_events(events, now);
        if self.sync_setup.is_none() {
            return blocked;
        }
        let mut viewer_events = parsed_viewer_events(events);
        viewer_events.retain(|event| {
            matches!(
                event,
                ViewerEvent::PanModifier(_)
                    | ViewerEvent::Modifiers { .. }
                    | ViewerEvent::Press { .. }
                    | ViewerEvent::Release(_)
                    | ViewerEvent::GKey { .. }
                    | ViewerEvent::BreakGg
                    | ViewerEvent::WheelSlice(_)
                    | ViewerEvent::FocusLost
            )
        });
        let (changed, owner) = self.process_viewer_events(&viewer_events, now);
        if changed && self.sync_setup.is_some() {
            self.sync_directory_now(now, owner);
        }
        blocked
    }
}
