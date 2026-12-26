//! Binary integration of linked pair MPR entry, input, return to 2D and
//! pointer controls (N16g). Pure physics and display live in mpr_pair.rs,
//! mpr_pair_ui.rs and mpr_pair_nav.rs.

use super::*;
use kddv_native::mpr_load::{PairMprReservation, PairMprSeries};
use kddv_native::mpr_pair::PairMpr;
use kddv_native::mpr_view::{slab_spec_label, MprSlabMode};
use kddv_native::series::StudyDate;
use kddv_native::session::{PairMprAcceptance, PairMprAddress, PairMprPlace};
use kddv_native::sync_view::SyncView;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PairMprStart {
    Pair,
    Correction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PairOrigin {
    /// Active place and grid context restored on return to 2D.
    pub(super) place: PlaceId,
    pub(super) layout: Layout,
    pub(super) expanded: bool,
}

pub(super) struct PairMprPending {
    pub(super) address: PairMprAddress,
    pub(super) start: PairMprStart,
    pub(super) origin: PairOrigin,
    pub(super) model: PairMpr,
    pub(super) approximate: bool,
}

enum PairEntryDecision {
    NotLinked,
    Refused(String),
    Started(PairMprAddress, PairMprPending),
}

impl KddvApp {
    fn plan_pair_entry(&self, start: PairMprStart) -> PairEntryDecision {
        let ViewState::Directory(directory) = &self.state else {
            return PairEntryDecision::NotLinked;
        };
        let workspace = &directory.workspace;
        if workspace.generation() != self.generation {
            return PairEntryDecision::NotLinked;
        }
        if workspace.has_suspended_sync() {
            return PairEntryDecision::Refused(
                "MPR недоступна: завершите или отмените замену серии.".to_string(),
            );
        }
        if workspace.layout() != Layout::Pair && !workspace.has_sync() {
            return PairEntryDecision::NotLinked;
        }
        if workspace.layout() != Layout::Pair && workspace.has_sync() {
            return PairEntryDecision::Refused(
                "Парный MPR доступен только для связанной раскладки 1×2; измените раскладку и сохраните привязку."
                    .to_string(),
            );
        }
        if !workspace.has_sync() {
            return PairEntryDecision::NotLinked;
        }
        let Some(sync) = workspace.sync_controller().cloned() else {
            return PairEntryDecision::Refused(
                "Парный MPR недоступен: связь недействительна.".to_string(),
            );
        };
        let members: Vec<_> = sync.members().collect();
        if members.len() != 2 {
            return PairEntryDecision::Refused(
                "Парный MPR: нужны ровно два связанных места.".to_string(),
            );
        }
        let active = workspace.active();
        if !members.iter().any(|member| member.place() == active) {
            return PairEntryDecision::Refused(
                "Парный MPR: активное место не входит в связанную пару.".to_string(),
            );
        }
        let model = match PairMpr::from_sync(&sync, MprProjection::Coronal) {
            Ok(model) => model,
            Err(error) => {
                return PairEntryDecision::Refused(format!(
                    "Парный MPR недоступен: {}",
                    error.message()
                ))
            }
        };
        let places = model.places();
        if places
            .iter()
            .any(|place| !workspace.visible().contains(place))
        {
            return PairEntryDecision::Refused(
                "Парный MPR доступен только для двух связанных мест раскладки 1×2.".to_string(),
            );
        }
        let mut inputs = Vec::with_capacity(2);
        for place in places {
            let session = workspace.place(place).session();
            let Some(series_index) = session.assigned_series() else {
                return PairEntryDecision::Refused(
                    "Парный MPR: серия одного из мест не назначена.".to_string(),
                );
            };
            let Some(series) = workspace.catalog().series.get(series_index).cloned() else {
                return PairEntryDecision::Refused(
                    "Парный MPR: серия одного из мест не найдена.".to_string(),
                );
            };
            inputs.push(PairMprSeries {
                place,
                key: MprSeriesKey {
                    generation: workspace.generation(),
                    series: series_index,
                },
                series,
            });
        }
        let [first, second]: [PairMprSeries; 2] = match inputs.try_into() {
            Ok(inputs) => inputs,
            Err(_) => {
                return PairEntryDecision::Refused(
                    "Парный MPR: нужны ровно два связанных места.".to_string(),
                )
            }
        };
        let Some(loader) = self.mpr_loader.as_ref() else {
            return PairEntryDecision::Refused(
                "Парный MPR недоступен: нет загрузчика.".to_string(),
            );
        };
        let occupied_bytes = self.decode_worker.as_ref().map_or(0, |worker| {
            let stats = worker.stats();
            stats.used_cpu_bytes.saturating_sub(stats.mpr_reserve_bytes)
        });
        let reservation = PairMprReservation {
            occupied_bytes,
            retained_panel_bytes: 0,
        };
        let address = match loader.submit_pair_with_reservation([first, second], reservation) {
            Ok(address) => address,
            Err(error) => {
                return PairEntryDecision::Refused(format!(
                    "Парный MPR недоступен: {}",
                    error.message()
                ))
            }
        };
        let approximate = sync.is_approximate();
        let pending = PairMprPending {
            address,
            start,
            origin: PairOrigin {
                place: active,
                layout: workspace.layout(),
                expanded: workspace.expanded(),
            },
            model,
            approximate,
        };
        PairEntryDecision::Started(address, pending)
    }

    /// Try to start the linked-pair MPR. Returns false only when the grid has
    /// no active link, so the ordinary single-series MPR path stays intact.
    pub(super) fn try_start_pair_mpr(&mut self, start: PairMprStart) -> bool {
        if self.pair.is_some() || self.pair_pending.is_some() {
            return true;
        }
        if self.mpr.is_some() || self.mpr_pending.is_some() {
            self.pair_notice = Some("Парный MPR недоступен: активен одиночный MPR.".to_string());
            return true;
        }
        match self.plan_pair_entry(start) {
            PairEntryDecision::NotLinked => false,
            PairEntryDecision::Refused(message) => {
                self.pair_notice = Some(message);
                true
            }
            PairEntryDecision::Started(address, pending) => {
                self.pair_session.begin(address);
                self.pair_pending = Some(pending);
                self.pair_notice = None;
                self.mpr_notice = None;
                self.sync_route.reset();
                self.sync_alt_held = false;
                self.sync_alt_active = false;
                self.reset_gestures();
                true
            }
        }
    }

    fn live_pair_places(&self, address: &PairMprAddress) -> Option<[PairMprPlace; 2]> {
        let ViewState::Directory(directory) = &self.state else {
            return None;
        };
        let workspace = &directory.workspace;
        if workspace.generation() != self.generation {
            return None;
        }
        let mut live = [address.places[0], address.places[1]];
        for (index, entry) in address.places.iter().enumerate() {
            let session = workspace.place(entry.place).session();
            let series = session.assigned_series()?;
            live[index] = PairMprPlace {
                place: entry.place,
                generation: workspace.generation(),
                series,
            };
        }
        Some(live)
    }

    fn clear_mpr_loader_cache(&self) {
        if let Some(loader) = &self.mpr_loader {
            loader.clear_cache();
        }
    }

    /// Context restored after leaving the active pair or its pending opening.
    pub(super) fn pair_origin(&self) -> Option<PairOrigin> {
        self.pair
            .as_ref()
            .and_then(|pair| pair.origin)
            .or_else(|| self.pair_pending.as_ref().map(|pending| pending.origin))
    }

    /// Drop the active pair and its pending request without touching single MPR.
    pub(super) fn reset_pair_mode(&mut self) {
        self.pair = None;
        self.pair_pending = None;
        self.pair_notice = None;
        self.pair_session.cancel();
    }

    /// Cancel only an in-flight pair preparation, keeping the 2D grid and link.
    pub(super) fn cancel_pair_preparation(&mut self) {
        if let Some(loader) = &self.mpr_loader {
            loader.cancel();
            loader.clear_cache();
        }
        self.pair_pending = None;
        self.pair_notice = None;
        self.pair_session.cancel();
    }

    /// Pair common zoom when no correction triptych owns the app camera.
    pub(super) fn pair_zoom_camera(&mut self, factor: f64) -> Option<bool> {
        if self.pair.is_none() || self.pair_correction_active() {
            return None;
        }
        let result = self.pair.as_mut().map(|pair| pair.zoom_by_factor(factor));
        let changed = match result {
            Some(Ok(changed)) => {
                if changed {
                    self.pair_notice = None;
                }
                changed
            }
            Some(Err(error)) => {
                self.pair_notice = Some(error.message());
                false
            }
            None => false,
        };
        if changed {
            self.sync_pair_active_camera();
        }
        Some(changed)
    }

    /// Pair common pan or per-date Alt shift. Returns None when the pair
    /// correction triptych uses the ordinary single-panel camera path.
    pub(super) fn pair_pan_camera(&mut self, dx_points: f64, dy_points: f64) -> Option<bool> {
        if self.pair.is_none() || self.pair_correction_active() {
            return None;
        }
        if let Some(place) = self
            .sync_alt_held
            .then(|| self.pair_alt_correction_place())
            .flatten()
        {
            return Some(self.pair_correct_shift_by_points(place, dx_points, dy_points));
        }
        let result = self
            .pair
            .as_mut()
            .map(|pair| pair.pan_by_points(dx_points, dy_points));
        let changed = match result {
            Some(Ok(changed)) => {
                if changed {
                    self.pair_notice = None;
                }
                changed
            }
            Some(Err(error)) => {
                self.pair_notice = Some(error.message());
                false
            }
            None => false,
        };
        if changed {
            self.sync_pair_active_camera();
        }
        Some(changed)
    }

    /// Reset the pair view or the active correction panel camera.
    pub(super) fn pair_reset_camera(&mut self, geometry: ViewGeometry) -> Option<bool> {
        self.pair.as_ref()?;
        if self.pair_correction_active() {
            let before = self.camera();
            let mut camera = before;
            camera.reset_fit(geometry.image_width, geometry.image_height);
            self.set_camera(camera);
            self.sync_pair_from_app_camera();
            return Some(camera != before);
        }
        let viewport = [geometry.viewport_width(), geometry.viewport_height()];
        let changed = self
            .pair
            .as_mut()
            .is_some_and(|pair| pair.reset_view(viewport[0], viewport[1]));
        if changed {
            self.sync_pair_active_camera();
        }
        Some(changed)
    }

    /// Mouse slice drag in pair mode: queue steps until the next draw.
    pub(super) fn pair_slice_drag_move(
        &mut self,
        pointer_y: f64,
        geometry: ViewGeometry,
        dy: f64,
        remainder: f64,
    ) -> Option<bool> {
        if self.pair.is_none() {
            return None;
        }
        let slice_count = match &self.state {
            ViewState::Directory(directory) => directory
                .workspace
                .catalog()
                .series
                .get(
                    directory
                        .workspace
                        .place(directory.workspace.active())
                        .session()
                        .assigned_series()
                        .unwrap_or(usize::MAX),
                )
                .map_or(0, |series| series.frames.len()),
            _ => 0,
        };
        let mut new_remainder = 0.0;
        let mut changed = false;
        if dy.is_finite() && slice_count > 1 {
            let threshold = slice_drag_threshold(f64::from(geometry.area.height()), slice_count);
            let (steps, rest) = accumulate_slice_drag(remainder, dy, threshold);
            new_remainder = rest;
            if steps != 0 {
                changed = self.queue_pair_mouse_scroll(steps);
            }
        }
        self.pointer_gesture = Some(PointerGesture::Scroll {
            last_y: pointer_y,
            remainder: new_remainder,
        });
        Some(changed)
    }

    /// Apply W/C to the pair and its correction triptych.
    pub(super) fn pair_apply_window(&mut self, slot: WindowSlot, values: WindowValues) -> bool {
        self.pair.as_mut().is_some_and(|pair| {
            pair.apply_window(slot, values)
                .into_iter()
                .any(|changed| changed)
        })
    }

    pub(super) fn poll_pair_mpr(&mut self, ctx: &egui::Context, now: Duration) {
        let max_texture_side = ctx.input(|input| input.max_texture_side);
        self.sync_mpr_texture_limits(max_texture_side);
        self.poll_pair_slab();
        let Some(outcome) = self
            .mpr_loader
            .as_ref()
            .and_then(|loader| loader.take_pair_result())
        else {
            return;
        };
        if !self
            .pair_pending
            .as_ref()
            .is_some_and(|pending| pending.address == outcome.address)
        {
            return;
        }
        let Some(pending) = self.pair_pending.take() else {
            return;
        };
        let Some(live) = self.live_pair_places(&pending.address) else {
            self.pair_session.cancel();
            self.pair_notice = Some("Парный MPR отменён: изменился контекст.".to_string());
            self.clear_mpr_loader_cache();
            return;
        };
        let context_ok = match &self.state {
            ViewState::Directory(directory) => {
                let workspace = &directory.workspace;
                workspace.generation() == self.generation
                    && workspace.layout() == pending.origin.layout
                    && workspace.expanded() == pending.origin.expanded
                    && workspace.active() == pending.origin.place
                    && workspace.has_sync()
                    && !workspace.has_suspended_sync()
            }
            _ => false,
        };
        if !context_ok {
            self.pair_session.cancel();
            self.clear_mpr_loader_cache();
            return;
        }
        let session_result = match &outcome.result {
            Ok(_) => Ok(()),
            Err(error) => Err((error.place, error.message())),
        };
        if self
            .pair_session
            .accept(&pending.address, live, session_result)
            != PairMprAcceptance::Applied
        {
            self.pair_session.cancel();
            self.clear_mpr_loader_cache();
            return;
        }
        let volumes = match outcome.result {
            Ok(volumes) => volumes,
            Err(error) => {
                self.pair_notice = Some(error.message());
                self.clear_mpr_loader_cache();
                return;
            }
        };
        match self.publish_pair_mpr(&pending, outcome.budget_bytes, volumes, max_texture_side) {
            Ok(()) => {
                self.pair_notice = None;
                self.mpr_notice = None;
                self.sync_route.reset();
                self.sync_alt_held = false;
                self.sync_alt_active = false;
                self.reset_view_geometry();
                self.reset_gestures();
                self.sync_pair_active_camera();
                ctx.request_repaint();
                let _ = now;
            }
            Err(message) => {
                self.pair_session.cancel();
                self.pair_notice = Some(message);
                self.clear_mpr_loader_cache();
            }
        }
    }

    fn publish_pair_mpr(
        &mut self,
        pending: &PairMprPending,
        budget_bytes: usize,
        volumes: [std::sync::Arc<kddv_native::mpr::MprVolume>; 2],
        max_texture_side: usize,
    ) -> Result<(), String> {
        let (dates, scale, slot, values) = {
            let ViewState::Directory(directory) = &self.state else {
                return Err("Парный MPR отменён: нет открытого каталога.".to_string());
            };
            let workspace = &directory.workspace;
            if workspace.generation() != self.generation
                || !workspace.has_sync()
                || workspace.layout() != pending.origin.layout
                || workspace.expanded() != pending.origin.expanded
                || workspace.active() != pending.origin.place
            {
                return Err("Парный MPR отменён: изменился контекст.".to_string());
            }
            let model_places = pending.model.places();
            if model_places
                != [
                    pending.address.places[0].place,
                    pending.address.places[1].place,
                ]
            {
                return Err("Парный MPR: места дат не совпадают с заявкой.".to_string());
            }
            let mut dates = Vec::with_capacity(2);
            for (volume_index, entry) in pending.address.places.iter().enumerate() {
                let series = workspace
                    .catalog()
                    .series
                    .get(entry.series)
                    .ok_or_else(|| "Парный MPR: серия одного из мест не найдена.".to_string())?;
                let date = match &series.study_date {
                    StudyDate::Date(value) => value.clone(),
                    StudyDate::Missing => "дата не указана".to_string(),
                    StudyDate::Conflicting => "даты расходятся".to_string(),
                };
                let series_label =
                    series.series_description.clone().unwrap_or_else(|| {
                        match series.series_number {
                            Some(number) => format!("серия {number}"),
                            None => "серия".to_string(),
                        }
                    });
                dates.push(PairViewDate {
                    place: entry.place,
                    key: MprSeriesKey {
                        generation: entry.generation,
                        series: entry.series,
                    },
                    volume: std::sync::Arc::clone(&volumes[volume_index]),
                    date,
                    series: series_label,
                });
            }
            let dates: [PairViewDate; 2] = dates
                .try_into()
                .map_err(|_| "Парный MPR: нужны ровно две даты.".to_string())?;
            let scale = workspace.sync_view().or_else(|| {
                workspace
                    .place(pending.origin.place)
                    .camera()
                    .physical_scale()
                    .and_then(|value| SyncView::new(value).ok())
            });
            let choice = workspace.place(pending.origin.place).window_choice();
            let slot = choice.preset();
            let values = choice.values(&self.window_levels);
            (dates, scale, slot, values)
        };
        let mut controller = PairMprController::new_with_limit(
            pending.model.clone(),
            dates,
            pending.origin.place,
            pending.approximate,
            budget_bytes,
            max_texture_side,
        )
        .map_err(|error| error.message())?;
        controller.origin = Some(pending.origin);
        if let Some(scale) = scale {
            let _ = controller.set_view_scale(scale);
        }
        let _ = controller.apply_window(slot, values);
        if pending.start == PairMprStart::Correction {
            controller
                .open_correction()
                .map_err(|error| error.message())?;
        }
        self.pair = Some(controller);
        self.sync_pair_active_camera();
        Ok(())
    }

    pub(super) fn pair_progress_label(&self) -> Option<String> {
        let pending = self.pair_pending.as_ref()?;
        let progress = self.mpr_loader.as_ref()?.progress();
        if progress.request_id == pending.address.request_id {
            Some(format!(
                "Подготовка пары MPR: {}/{}",
                progress.done, progress.total
            ))
        } else {
            Some("Подготовка пары MPR…".to_string())
        }
    }

    pub(super) fn flush_pair_target(&mut self) {
        let result = self.pair.as_mut().map(|pair| pair.flush());
        match result {
            Some(Ok(changed)) => {
                if changed {
                    self.pair_notice = None;
                }
            }
            Some(Err(error)) => {
                self.pair_notice = Some(error.message());
                self.gestures.cancel_holds();
            }
            None => {}
        }
        if self.pair.is_some() {
            self.sync_pair_active_camera();
            self.poll_pair_slab();
        }
    }

    /// Apply a ready coordinated pair slab result. A refusal leaves the
    /// previous pair, labels, cameras and points untouched.
    pub(super) fn poll_pair_slab(&mut self) -> bool {
        let result = match self.pair.as_mut() {
            Some(pair) => pair.poll_slab(),
            None => return false,
        };
        match result {
            Some(Ok(changed)) => {
                if changed {
                    self.pair_notice = None;
                }
                self.sync_pair_active_camera();
                true
            }
            Some(Err(error)) => {
                self.pair_notice = Some(error.message());
                self.gestures.cancel_holds();
                self.sync_pair_active_camera();
                self.restore_pair_view_controls();
                false
            }
            None => false,
        }
    }

    pub(super) fn open_pair_slab_dialog(&mut self, now: Duration) -> bool {
        let Some(pair) = self.pair.as_ref() else {
            return false;
        };
        if pair.correction_active() {
            return false;
        }
        self.flush_pair_target();
        self.stop_gestures_for_modal(now);
        let Some(pair) = self.pair.as_mut() else {
            return false;
        };
        let dialog = MprSlabDialog {
            mode: pair.slab_mode(),
            thickness_text: format_slab_input(pair.slab_thickness_mm()),
            error: None,
        };
        pair.slab_dialog = Some(dialog);
        true
    }

    pub(super) fn cancel_pair_slab_dialog(&mut self, ctx: &egui::Context) {
        if let Some(pair) = self.pair.as_mut() {
            pair.slab_dialog = None;
        }
        ctx.memory_mut(|memory| memory.surrender_focus(mpr_slab_thickness_id()));
    }

    pub(super) fn draw_and_apply_pair_slab_dialog(&mut self, ctx: &egui::Context) {
        let action = {
            let Some(dialog) = self
                .pair
                .as_mut()
                .and_then(|pair| pair.slab_dialog.as_mut())
            else {
                return;
            };
            draw_mpr_slab_modal(ctx, dialog)
        };
        match action {
            MprSlabModalAction::None => {}
            MprSlabModalAction::Cancel => self.cancel_pair_slab_dialog(ctx),
            MprSlabModalAction::Apply => {
                let _ = self.commit_pair_slab_dialog();
            }
        }
    }

    fn pair_slab_failure(&mut self, error: PairViewError) {
        self.pair_notice = Some(error.message());
        self.gestures.cancel_holds();
        self.sync_pair_active_camera();
        self.restore_pair_view_controls();
    }

    pub(super) fn commit_pair_slab_dialog(&mut self) -> bool {
        let Some(dialog) = self.pair.as_ref().and_then(|pair| pair.slab_dialog.clone()) else {
            return false;
        };
        let Some(thickness) = dialog.thickness_mm() else {
            if let Some(pair) = self.pair.as_mut() {
                if let Some(draft) = pair.slab_dialog.as_mut() {
                    draft.error = Some("Толщина слоя: число больше 0 и не больше 100 мм.");
                }
            }
            return false;
        };
        let result = self
            .pair
            .as_mut()
            .map(|pair| pair.set_slab_choice(dialog.mode, thickness));
        if let Some(pair) = self.pair.as_mut() {
            pair.slab_dialog = None;
        }
        match result {
            Some(Ok(changed)) => {
                if changed {
                    self.reset_gestures();
                    self.pair_notice = None;
                }
                self.flush_pair_target();
            }
            Some(Err(error)) => self.pair_slab_failure(error),
            None => {}
        }
        true
    }

    pub(super) fn handle_pair_slab_dialog_early_input(
        &mut self,
        events: &[egui::Event],
        f5: bool,
        escape: bool,
        enter: bool,
        ctx: &egui::Context,
    ) -> Option<EarlyInput> {
        self.pair
            .as_ref()
            .and_then(|pair| pair.slab_dialog.as_ref())?;
        if f5 {
            self.cancel_pair_slab_dialog(ctx);
            return None;
        }
        let blocking = EarlyInput {
            blocking: true,
            close_window: false,
            apply_settings: false,
            apply_windows: false,
        };
        if escape {
            self.cancel_pair_slab_dialog(ctx);
            return Some(blocking);
        }
        let text_focused = ctx.memory(|memory| memory.focused().is_some());
        if !text_focused {
            if let Some(dialog) = self
                .pair
                .as_mut()
                .and_then(|pair| pair.slab_dialog.as_mut())
            {
                crate::viewer_input::apply_slab_dialog_keys(events, dialog);
            }
        }
        if enter {
            let _ = self.commit_pair_slab_dialog();
            return Some(blocking);
        }
        Some(blocking)
    }

    pub(super) fn set_pair_slab_mode(&mut self, mode: MprSlabMode) -> bool {
        let result = self.pair.as_mut().map(|pair| pair.set_slab_mode(mode));
        match result {
            Some(Ok(changed)) => {
                if changed {
                    self.reset_gestures();
                    self.pair_notice = None;
                    self.flush_pair_target();
                }
                changed
            }
            Some(Err(error)) => {
                self.pair_slab_failure(error);
                false
            }
            None => false,
        }
    }

    pub(super) fn step_pair_slab_thickness_preset(&mut self, direction: i32) -> bool {
        let result = self
            .pair
            .as_mut()
            .map(|pair| pair.step_slab_thickness_preset(direction));
        match result {
            Some(Ok(changed)) => {
                if changed {
                    self.pair_notice = None;
                    self.flush_pair_target();
                }
                changed
            }
            Some(Err(error)) => {
                self.pair_slab_failure(error);
                false
            }
            None => false,
        }
    }

    pub(super) fn pair_slab_measurement_refusal(&self) -> Option<String> {
        let pair = self.pair.as_ref()?;
        if pair.correction_active() {
            return None;
        }
        let slab = pair.ui.view.shown_slab_spec()?;
        let mode = match slab.projection {
            kddv_native::mpr_slab::SlabProjection::Average => MprSlabMode::Average,
            kddv_native::mpr_slab::SlabProjection::Mip => MprSlabMode::Mip,
        };
        Some(format!(
            "Измерения недоступны на слое {} ({}); вернитесь к обычному срезу (Shift+R).",
            slab_spec_label(slab),
            mode.ray_value_name()
        ))
    }

    pub(super) fn ensure_pair_textures(&mut self, ctx: &egui::Context) {
        let max_side = ctx.input(|input| input.max_texture_side);
        self.sync_mpr_texture_limits(max_side);
        let result = match self.pair.as_mut() {
            Some(pair) => {
                if let Some(correction) = pair.correction.as_mut() {
                    correction.ui.ensure_textures(ctx, max_side)
                } else {
                    pair.ui.ensure_textures(ctx, max_side)
                }
            }
            None => Ok(()),
        };
        if let Err(message) = result {
            let mut drop_correction = false;
            if let Some(pair) = self.pair.as_mut() {
                if let Some(correction) = pair.correction.as_ref() {
                    drop_correction = !correction.ui.valid_state();
                } else {
                    pair.rollback_textures();
                }
            }
            if drop_correction {
                if let Some(pair) = self.pair.as_mut() {
                    pair.correction = None;
                }
            }
            self.pair_notice = Some(message.to_string());
            self.gestures.cancel_holds();
            self.restore_pair_view_controls();
        } else if let Some(pair) = self.pair.as_mut() {
            pair.commit_textures();
        }
    }

    fn restore_pair_view_controls(&mut self) {
        let mut camera = None;
        let mut geometry = None;
        if let Some(pair) = self.pair.as_ref() {
            if let Some(correction) = pair.correction.as_ref() {
                let active = correction.ui.active_projection();
                camera = Some(correction.ui.cameras[active.index()]);
                geometry = correction.ui.panel_geometries[active.index()];
            } else {
                camera = pair.active_camera();
                let active = pair.active_place();
                if let Some(index) = pair.ui.view.place_index(active) {
                    geometry = pair.ui.panel_geometries[index];
                }
            }
        }
        if let Some(camera) = camera {
            self.set_camera(camera);
        }
        if let Some(geometry) = geometry {
            self.view_geometry = Some(geometry);
        }
        self.sync_pair_active_camera();
    }

    pub(super) fn sync_pair_active_camera(&mut self) {
        let Some(pair) = self.pair.as_ref() else {
            return;
        };
        let Some(camera) = pair.active_camera() else {
            return;
        };
        let place = pair.active_place();
        let ViewState::Directory(directory) = &mut self.state else {
            return;
        };
        if directory.workspace.active() != place && !directory.workspace.focus_place(place) {
            return;
        }
        *directory.workspace.place_mut(place).camera_mut() = camera;
    }

    pub(super) fn active_pair_frame_key(&self) -> Option<FrameKey> {
        if let Some(pair) = &self.pair {
            return pair.active_frame_key();
        }
        if self.pair_pending.is_some() {
            return None;
        }
        None
    }

    pub(super) fn active_pair_image(&self) -> Option<&frame::Image> {
        self.pair.as_ref()?.active_image()
    }

    pub(super) fn active_pair_image_meta(&self) -> Option<(FrameKey, [f64; 2], usize, usize)> {
        let pair = self.pair.as_ref()?;
        let key = pair.active_frame_key()?;
        let image = pair.active_image()?;
        Some((key, image.pixel_spacing(), image.columns(), image.rows()))
    }

    pub(super) fn handle_pair_shortcuts(&mut self, events: &[egui::Event]) {
        if self.pair.is_none() {
            if let Some(pending) = self.pair_pending.as_mut() {
                if plain_key_pressed_once(events, egui::Key::M) {
                    pending.start = PairMprStart::Correction;
                }
                if plain_key_pressed_once(events, egui::Key::Tab) {
                    pending.start = PairMprStart::Pair;
                }
            }
            return;
        }
        if plain_key_pressed_once(events, egui::Key::V) {
            let _ = self.return_from_pair_to_grid();
            return;
        }
        if plain_key_pressed_once(events, egui::Key::Tab) {
            self.toggle_pair_projection();
        }
        if plain_key_pressed_once(events, egui::Key::M) {
            self.toggle_pair_correction();
        }
        if plain_key_pressed_once(events, egui::Key::C) {
            self.toggle_pair_crosshair();
        }
    }

    fn refresh_pair_active_geometry(&mut self) {
        let geometry = match self.pair.as_ref() {
            Some(pair) => {
                if let Some(correction) = pair.correction.as_ref() {
                    let active = correction.ui.active_projection();
                    correction
                        .ui
                        .panel_geometries
                        .get(active.index())
                        .copied()
                        .flatten()
                } else {
                    let place = pair.active_place();
                    pair.ui
                        .view
                        .place_index(place)
                        .and_then(|index| pair.ui.panel_geometries[index])
                }
            }
            None => None,
        };
        if geometry.is_some() {
            self.view_geometry = geometry;
        }
    }

    pub(super) fn toggle_pair_projection(&mut self) {
        let result = self.pair.as_mut().map(|pair| pair.cycle_projection());
        match result {
            Some(Ok(_)) => {
                self.pair_notice = None;
                self.sync_pair_active_camera();
                self.refresh_pair_active_geometry();
                self.reset_gestures();
            }
            Some(Err(error)) => {
                self.pair_notice = Some(error.message());
                self.sync_pair_active_camera();
            }
            None => {}
        }
    }

    /// Called after toolbar routing and focus changes. An expanded date may
    /// be outside coverage, with no image geometry to start a scroll gesture.
    pub(super) fn pair_panel_click(
        &mut self,
        pos: egui::Pos2,
        pressed: bool,
        now: Duration,
    ) -> bool {
        let Some(pair) = &self.pair else {
            return false;
        };
        if pair.correction.is_some() || self.active_tool.is_some() {
            return false;
        }
        if !pressed {
            return self.grid_click.release(pos, now) && self.toggle_pair_expand();
        }
        let active = pair.active_place();
        if self.pointer_gesture.is_none()
            && (pair.ui.expanded || self.pair_date_at(pos) == Some(active))
        {
            self.grid_click.begin(active, pos, now);
        }
        false
    }

    pub(super) fn toggle_pair_expand(&mut self) -> bool {
        let Some(pair) = self.pair.as_mut() else {
            return false;
        };
        if pair.correction.is_some() || pair.slab_dialog.is_some() || self.active_tool.is_some() {
            return false;
        }
        pair.ui.expanded = !pair.ui.expanded;
        pair.ui.panel_geometries = [None; 2];
        self.reset_view_geometry();
        self.reset_gestures();
        true
    }

    pub(super) fn toggle_pair_correction(&mut self) {
        let result = self.pair.as_mut().map(|pair| pair.toggle_correction());
        match result {
            Some(Ok(changed)) => {
                self.pair_notice = None;
                if changed {
                    if let Some(pair) = self.pair.as_mut() {
                        pair.ui.panel_geometries = [None, None];
                        if let Some(correction) = pair.correction.as_mut() {
                            correction.ui.panel_geometries = [None; 3];
                        }
                    }
                    self.sync_pair_active_camera();
                    self.refresh_pair_active_geometry();
                    self.reset_gestures();
                }
            }
            Some(Err(error)) => {
                self.pair_notice = Some(error.message());
                self.sync_pair_active_camera();
            }
            None => {}
        }
    }

    pub(super) fn toggle_pair_crosshair(&mut self) {
        if let Some(pair) = self.pair.as_ref() {
            let visible = !pair.crosshair_visible();
            if let Some(pair) = self.pair.as_mut() {
                let _ = pair.set_crosshair_visible(visible);
            }
        }
    }

    pub(super) fn rotate_pair_correction(&mut self, direction: i32) -> bool {
        let result = self
            .pair
            .as_mut()
            .map(|pair| pair.rotate_correction(direction, 1));
        match result {
            Some(Ok(changed)) => {
                self.pair_notice = None;
                self.sync_pair_active_camera();
                changed
            }
            Some(Err(error)) => {
                self.pair_notice = Some(error.message());
                self.sync_pair_active_camera();
                false
            }
            None => false,
        }
    }

    pub(super) fn reset_pair_correction_rotation(&mut self) -> bool {
        let result = self
            .pair
            .as_mut()
            .map(|pair| pair.reset_correction_orientation());
        match result {
            Some(Ok(changed)) => {
                self.pair_notice = None;
                self.sync_pair_active_camera();
                changed
            }
            Some(Err(error)) => {
                self.pair_notice = Some(error.message());
                self.sync_pair_active_camera();
                false
            }
            None => false,
        }
    }

    pub(super) fn apply_pair_pointer_action(
        &mut self,
        action: PointerAction,
        now: Duration,
    ) -> bool {
        match action {
            PointerAction::ReturnTo2D => self.return_from_pair_to_grid(),
            PointerAction::PairCycleProjection => {
                self.toggle_pair_projection();
                true
            }
            PointerAction::PairToggleCorrection => {
                self.toggle_pair_correction();
                true
            }
            PointerAction::PairToggleCrosshair => {
                self.toggle_pair_crosshair();
                true
            }
            PointerAction::PairRotateLeft => {
                self.rotate_pair_correction(-1);
                true
            }
            PointerAction::PairRotateRight => {
                self.rotate_pair_correction(1);
                true
            }
            PointerAction::PairResetRotation => {
                self.reset_pair_correction_rotation();
                true
            }
            PointerAction::OpenMprSlabMenu => self.open_pair_slab_dialog(now),
            PointerAction::AcceptAnchorSetup
            | PointerAction::CancelAnchorSetup
            | PointerAction::OpenSyncMenu => {
                let _ = now;
                false
            }
        }
    }

    pub(super) fn pair_date_at(&self, pos: egui::Pos2) -> Option<PlaceId> {
        let pair = self.pair.as_ref()?;
        if pair.correction.is_some() {
            return None;
        }
        for (index, geometry) in pair.ui.panel_geometries.iter().enumerate() {
            if geometry.is_some_and(|geometry| geometry.area.contains(pos)) {
                return pair.ui.view.places().get(index).copied();
            }
        }
        None
    }

    pub(super) fn pair_correction_panel_at(&self, pos: egui::Pos2) -> Option<MprProjection> {
        let pair = self.pair.as_ref()?;
        let correction = pair.correction.as_ref()?;
        MprProjection::ALL.into_iter().find(|projection| {
            correction
                .ui
                .panel_geometries
                .get(projection.index())
                .and_then(|geometry| *geometry)
                .is_some_and(|geometry| geometry.area.contains(pos))
        })
    }

    pub(super) fn activate_pair_place(&mut self, place: PlaceId) -> bool {
        let result = self.pair.as_mut().map(|pair| pair.set_active_place(place));
        match result {
            Some(Ok(changed)) => {
                if changed {
                    self.pair_notice = None;
                    if let ViewState::Directory(directory) = &mut self.state {
                        let _ = directory.workspace.focus_place(place);
                    }
                    self.sync_pair_active_camera();
                    if let Some(pair) = self.pair.as_mut() {
                        if pair.ui.expanded {
                            // H/L replaces the sole visible date. The old full-size
                            // hit area must not focus it again before the next draw.
                            pair.ui.panel_geometries = [None; 2];
                        }
                        self.view_geometry = pair
                            .ui
                            .view
                            .place_index(place)
                            .and_then(|index| pair.ui.panel_geometries[index]);
                    }
                    self.reset_gestures();
                }
                changed
            }
            Some(Err(error)) => {
                self.pair_notice = Some(error.message());
                false
            }
            None => false,
        }
    }

    pub(super) fn step_pair_focus(&mut self, delta: i32) -> bool {
        let Some(pair) = self.pair.as_ref() else {
            return false;
        };
        if pair.correction.is_some() || delta == 0 {
            return false;
        }
        let places = pair.ui.view.places();
        let target = if delta < 0 { places[0] } else { places[1] };
        self.activate_pair_place(target)
    }

    pub(super) fn activate_pair_correction_panel(&mut self, projection: MprProjection) -> bool {
        let result = self
            .pair
            .as_mut()
            .map(|pair| pair.activate_correction_panel(projection));
        match result {
            Some(Ok(changed)) => {
                if changed {
                    self.pair_notice = None;
                    self.sync_pair_active_camera();
                    if let Some(pair) = self.pair.as_ref() {
                        if let Some(correction) = pair.correction.as_ref() {
                            if let Some(geometry) =
                                correction.ui.panel_geometries[projection.index()]
                            {
                                self.view_geometry = Some(geometry);
                            }
                        }
                    }
                    self.reset_gestures();
                }
                changed
            }
            Some(Err(error)) => {
                self.pair_notice = Some(error.message());
                false
            }
            None => false,
        }
    }

    pub(super) fn select_pair_correction_panel(&mut self, delta: i32) -> bool {
        let result = self
            .pair
            .as_mut()
            .map(|pair| pair.select_correction_panel(delta));
        match result {
            Some(Ok(changed)) => {
                if changed {
                    self.pair_notice = None;
                    self.sync_pair_active_camera();
                    if let Some(pair) = self.pair.as_ref() {
                        if let Some(correction) = pair.correction.as_ref() {
                            let active = correction.ui.active_projection();
                            if let Some(geometry) = correction
                                .ui
                                .panel_geometries
                                .get(active.index())
                                .copied()
                                .flatten()
                            {
                                self.view_geometry = Some(geometry);
                            }
                        }
                    }
                    self.reset_gestures();
                }
                changed
            }
            Some(Err(error)) => {
                self.pair_notice = Some(error.message());
                false
            }
            None => false,
        }
    }

    pub(super) fn route_pair_pointer_press(
        &mut self,
        pos: egui::Pos2,
        button: egui::PointerButton,
        now: Duration,
    ) -> Option<bool> {
        if self.pair.is_none() && self.pair_pending.is_none() {
            return None;
        }
        if let Some(region) = self.pointer_region_at([f64::from(pos.x), f64::from(pos.y)]) {
            match region.kind {
                PointerRegionKind::Action(action)
                    if matches!(
                        action,
                        PointerAction::ReturnTo2D
                            | PointerAction::PairCycleProjection
                            | PointerAction::PairToggleCorrection
                            | PointerAction::PairToggleCrosshair
                            | PointerAction::PairRotateLeft
                            | PointerAction::PairRotateRight
                            | PointerAction::PairResetRotation
                            | PointerAction::OpenMprSlabMenu
                    ) =>
                {
                    if button == egui::PointerButton::Primary {
                        self.apply_pair_pointer_action(action, now);
                    } else if button == egui::PointerButton::Secondary
                        && action == PointerAction::PairCycleProjection
                    {
                        self.open_pair_slab_dialog(now);
                    }
                    return Some(true);
                }
                PointerRegionKind::Action(_) | PointerRegionKind::Blocked => {
                    return Some(true);
                }
            }
        }
        if self.pair_pending.is_some() {
            return Some(true);
        }
        Some(false)
    }

    pub(super) fn return_from_pair_to_grid(&mut self) -> bool {
        let Some(pair) = self.pair.as_mut() else {
            return false;
        };
        if let Err(error) = pair.flush() {
            self.pair_notice = Some(error.message());
            return false;
        }
        let Ok((places, targets)) = pair.accepted_points_local() else {
            return false;
        };
        let active = pair.active_place();
        let scale = pair.view_scale();
        let slot = pair.window_slot();
        let values = pair.window_values();
        let mut choice = WindowChoice::new(slot);
        if values != self.window_levels.level(slot).values() {
            choice.set_manual(values);
        }
        let origin = pair.origin.unwrap_or(PairOrigin {
            place: active,
            layout: Layout::Pair,
            expanded: false,
        });
        let target_list = [(places[0], targets[0]), (places[1], targets[1])];
        let rebased = match &mut self.state {
            ViewState::Directory(directory) => {
                directory
                    .workspace
                    .restore_context(active, origin.layout, origin.expanded);
                directory.workspace.rebase_sync_targets(
                    active,
                    &target_list,
                    Some(scale),
                    Some(choice),
                )
            }
            _ => Err(kddv_native::sync::SyncError::UnknownPlace),
        };
        if let Err(error) = rebased {
            self.pair_notice = Some(format!("Пара MPR: {}", error.message()));
            return false;
        }
        self.pair = None;
        self.pair_pending = None;
        self.pair_notice = None;
        self.pair_session.cancel();
        if let Some(loader) = &self.mpr_loader {
            loader.clear_cache();
        }
        self.reset_view_geometry();
        self.reset_gestures();
        let now = self.animation_clock.elapsed();
        self.apply_window_to_views(slot, values);
        self.sync_directory_now(now, None);
        true
    }

    // Keep same-direction mouse steps together until the next command or draw.
    // A reversal must start at the actual endpoint: coverage can change the
    // leading date and step length, and correction panels clamp at the edge.
    pub(super) fn queue_pair_mouse_scroll(&mut self, delta: i32) -> bool {
        if let Some(pair) = &self.pair {
            let pending = pair.pending_steps();
            if pending != 0 && pending.signum() != i64::from(delta.signum()) {
                self.flush_pair_target();
            }
        }
        self.pair.as_mut().is_some_and(|pair| pair.scroll(delta, 1))
    }

    pub(super) fn pair_scroll(&mut self, delta: i32, steps: u32) -> bool {
        let result: Option<Result<bool, PairViewError>> = self.pair.as_mut().map(|pair| {
            if !pair.scroll(delta, steps) {
                return Ok(false);
            }
            pair.flush()
        });
        match result {
            Some(Ok(changed)) => {
                if changed {
                    self.pair_notice = None;
                }
                self.sync_pair_active_camera();
                changed
            }
            Some(Err(error)) => {
                self.pair_notice = Some(error.message());
                self.sync_pair_active_camera();
                false
            }
            None => false,
        }
    }

    pub(super) fn pair_correct_depth(&mut self, place: PlaceId, delta: i32) -> bool {
        let result = self
            .pair
            .as_mut()
            .map(|pair| pair.correct_depth(place, delta));
        match result {
            Some(Ok(changed)) => {
                if changed {
                    self.pair_notice = None;
                }
                self.sync_pair_active_camera();
                changed
            }
            Some(Err(error)) => {
                self.pair_notice = Some(error.message());
                self.sync_pair_active_camera();
                false
            }
            None => false,
        }
    }

    pub(super) fn pair_correct_shift_by_points(
        &mut self,
        place: PlaceId,
        dx_points: f64,
        dy_points: f64,
    ) -> bool {
        let result = self
            .pair
            .as_mut()
            .map(|pair| pair.correct_shift_by_points(place, dx_points, dy_points));
        match result {
            Some(Ok(changed)) => {
                if changed {
                    self.pair_notice = None;
                }
                self.sync_pair_active_camera();
                changed
            }
            Some(Err(error)) => {
                self.pair_notice = Some(error.message());
                self.sync_pair_active_camera();
                false
            }
            None => false,
        }
    }

    pub(super) fn pair_move_plane(&mut self, dx: i32, dy: i32, steps: u32) -> bool {
        let result = self.pair.as_mut().map(|pair| {
            if pair.correction_active() {
                pair.move_correction_point(dx, dy, steps)
            } else {
                pair.move_point_in_plane(dx, dy, steps)
            }
        });
        match result {
            Some(Ok(changed)) => {
                if changed {
                    self.pair_notice = None;
                }
                self.sync_pair_active_camera();
                changed
            }
            Some(Err(error)) => {
                self.pair_notice = Some(error.message());
                self.sync_pair_active_camera();
                false
            }
            None => false,
        }
    }

    pub(super) fn pair_jump_to_measurement(&mut self, key: FrameKey) -> bool {
        let exact = self.measurements.mpr_plane_frames(key);
        let result = self
            .pair
            .as_mut()
            .map(|pair| pair.jump_to_measurement(key, exact));
        match result {
            Some(Ok(changed)) => {
                if changed {
                    self.pair_notice = None;
                    self.sync_pair_active_camera();
                    if let Some(pair) = self.pair.as_ref() {
                        if let Some(correction) = pair.correction.as_ref() {
                            let active = correction.ui.active_projection();
                            if let Some(geometry) = correction
                                .ui
                                .panel_geometries
                                .get(active.index())
                                .copied()
                                .flatten()
                            {
                                self.view_geometry = Some(geometry);
                            }
                        }
                    }
                    self.reset_gestures();
                }
                changed
            }
            Some(Err(error)) => {
                self.pair_notice = Some(error.message());
                false
            }
            None => false,
        }
    }

    pub(super) fn pair_rotate(&mut self, direction: i32, steps: u32) -> bool {
        let result = self
            .pair
            .as_mut()
            .map(|pair| pair.rotate_correction(direction, steps));
        match result {
            Some(Ok(changed)) => {
                if changed {
                    self.pair_notice = None;
                }
                self.sync_pair_active_camera();
                changed
            }
            Some(Err(error)) => {
                self.pair_notice = Some(error.message());
                self.sync_pair_active_camera();
                false
            }
            None => false,
        }
    }

    pub(super) fn pair_jump_boundary(&mut self, last: bool) -> bool {
        let result = self.pair.as_mut().map(|pair| pair.jump_boundary(last));
        match result {
            Some(Ok(changed)) => {
                if changed {
                    self.pair_notice = None;
                }
                self.sync_pair_active_camera();
                changed
            }
            Some(Err(error)) => {
                self.pair_notice = Some(error.message());
                self.sync_pair_active_camera();
                false
            }
            None => false,
        }
    }

    pub(super) fn sync_pair_from_app_camera(&mut self) {
        let camera = self.camera();
        if let Some(pair) = self.pair.as_mut() {
            if let Some(correction) = pair.correction.as_mut() {
                let index = correction.ui.active_projection().index();
                correction.ui.cameras[index] = camera;
            }
        }
    }

    pub(super) fn restore_pair_gesture_panel(&mut self, projection: MprProjection) {
        let result = self
            .pair
            .as_mut()
            .map(|pair| pair.activate_correction_panel(projection));
        if matches!(result, Some(Ok(true))) {
            self.sync_pair_active_camera();
            if let Some(pair) = self.pair.as_ref() {
                if let Some(correction) = pair.correction.as_ref() {
                    if let Some(geometry) = correction
                        .ui
                        .panel_geometries
                        .get(projection.index())
                        .copied()
                        .flatten()
                    {
                        self.view_geometry = Some(geometry);
                    }
                }
            }
        }
    }

    pub(super) fn clear_pair_pointer_panel(&mut self) {
        if let Some(pair) = self.pair.as_mut() {
            if let Some(correction) = pair.correction.as_mut() {
                correction.ui.pointer_panel = None;
            }
        }
    }

    pub(super) fn pair_alt_correction_place(&self) -> Option<PlaceId> {
        if self.active_tool.is_some() {
            return None;
        }
        let pair = self.pair.as_ref()?;
        if pair.correction_active() {
            None
        } else {
            Some(pair.active_place())
        }
    }

    pub(super) fn pair_correction_active(&self) -> bool {
        self.pair
            .as_ref()
            .is_some_and(|pair| pair.correction_active())
    }

    pub(super) fn prepare_pair_pane_overlays(&mut self) -> [ToolOverlay; 2] {
        let KddvApp {
            pair,
            measurements,
            active_tool,
            ellipse_cache,
            viewer_settings,
            ..
        } = self;
        let Some(pair) = pair.as_ref() else {
            return std::array::from_fn(|_| ToolOverlay::default());
        };
        Self::prepare_pair_overlays(
            &pair.ui.view,
            measurements,
            active_tool.as_ref(),
            ellipse_cache,
            viewer_settings.density,
            viewer_settings.colors,
        )
    }

    pub(super) fn prepare_pair_correction_overlays(&mut self) -> [ToolOverlay; 3] {
        let KddvApp {
            pair,
            measurements,
            active_tool,
            ellipse_cache,
            viewer_settings,
            ..
        } = self;
        let mut result = std::array::from_fn(|_| ToolOverlay::default());
        let Some(pair) = pair.as_ref() else {
            return result;
        };
        let Some(correction) = pair.correction.as_ref() else {
            return result;
        };
        let mut visible_keys = Vec::new();
        let mut required_all = Vec::new();
        for projection in MprProjection::ALL {
            let Some(pane) = correction.ui.pane_for(projection) else {
                continue;
            };
            let Some(key) = correction.ui.frame_key_for(projection) else {
                continue;
            };
            let fixed = measurements.get(key).to_vec();
            let active = active_tool
                .as_ref()
                .filter(|tool| tool.key == key)
                .map(|tool| (tool.kind, tool.draft));
            let (overlay, required) = build_tool_overlay(
                key,
                pane.frame.image(),
                &fixed,
                active,
                ellipse_cache,
                viewer_settings.density,
                viewer_settings.colors,
            );
            visible_keys.push(key);
            required_all.extend(required);
            result[projection.index()] = overlay;
        }
        ellipse_cache.retain(|cache_key, _| {
            visible_keys.contains(&cache_key.frame) && required_all.contains(cache_key)
        });
        result
    }
}
