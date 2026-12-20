use super::*;

impl KddvApp {
    /// Submit every assigned place's current target if needed, updating trace
    /// counters for the active place's replaced or cancelled in-flight request.
    /// Linked hidden places keep their required target but wait for display;
    /// out-of-coverage places release pixels, work and budget immediately.
    pub(super) fn sync_directory_now(&mut self, now: Duration, owner: Option<u64>) {
        self.sync_directory_targets(now, owner, false);
    }

    pub(super) fn sync_directory_targets(
        &mut self,
        now: Duration,
        owner: Option<u64>,
        continuous: bool,
    ) {
        let active_place = match &self.state {
            ViewState::Directory(directory) => directory.workspace.active(),
            _ => return,
        };
        let (expanded, sync_active) = match &self.state {
            ViewState::Directory(directory) => (
                directory.workspace.expanded(),
                directory.workspace.has_sync(),
            ),
            _ => return,
        };
        let out_of_coverage: Vec<PlaceId> = match &self.state {
            ViewState::Directory(directory) => PlaceId::ALL
                .iter()
                .copied()
                .filter(|&place| {
                    directory
                        .workspace
                        .place(place)
                        .session()
                        .is_out_of_coverage()
                })
                .collect(),
            _ => Vec::new(),
        };
        let mut active_ooc = false;
        for place_id in out_of_coverage {
            if place_id == active_place {
                active_ooc = true;
            }
            if let Some(worker) = &self.decode_worker {
                let _ = worker.cancel_place(place_id);
                let _ = worker.clear_displayed(place_id);
            }
            if let ViewState::Directory(directory) = &mut self.state {
                *directory.view_mut(place_id) = None;
            }
        }
        if active_ooc {
            self.active_tool = None;
            self.tool_drag = None;
        }
        let decode_places: Vec<PlaceId> = if sync_active && expanded {
            vec![active_place]
        } else {
            PlaceId::ALL.to_vec()
        };
        let mut active_old = None;
        let mut active_new_request = None;
        let mut active_outstanding_after = None;
        let mut requests = Vec::new();
        if let ViewState::Directory(directory) = &mut self.state {
            active_old = directory
                .workspace
                .place(active_place)
                .session()
                .outstanding_id();
            for place_id in decode_places {
                if directory
                    .workspace
                    .place(place_id)
                    .session()
                    .is_out_of_coverage()
                {
                    if place_id == active_place {
                        active_outstanding_after = None;
                    }
                    continue;
                }
                // Wheel and drag input can outrun the shared decoder. Keep one
                // useful intermediate per member, never a request past a reversal.
                let keep = continuous
                    && directory.workspace.sync_is_member(place_id)
                    && directory
                        .workspace
                        .place(place_id)
                        .session()
                        .pending_on_drag_path();
                let request = if keep {
                    None
                } else {
                    directory.workspace.place_mut(place_id).session_mut().sync()
                };
                if place_id == active_place {
                    active_new_request = request.as_ref().map(|request| request.id);
                    active_outstanding_after = directory
                        .workspace
                        .place(place_id)
                        .session()
                        .outstanding_id();
                }
                if let Some(request) = request {
                    requests.push((place_id, request));
                }
            }
        }
        if let Some(old_id) = active_old {
            let replaced = active_new_request.is_some_and(|id| id != old_id);
            if replaced {
                self.scroll_trace.request_replaced(old_id, owner);
            } else if active_new_request.is_none() && active_outstanding_after.is_none() {
                self.scroll_trace.request_cancelled(old_id);
            }
        }
        for (place_id, request) in requests {
            let id = request.id;
            let address = RequestAddress {
                generation: request.generation,
                place: place_id,
                assignment_revision: request.assignment_revision,
                request_id: request.id,
                position: request.position,
            };
            let outcome = self
                .decode_worker
                .as_ref()
                .map(|worker| worker.submit(place_id, request));
            match outcome {
                None | Some(SubmitOutcome::Queued(_)) => {
                    if place_id == active_place {
                        self.scroll_trace.request_issued(owner, id, now);
                    }
                }
                Some(SubmitOutcome::BudgetExceeded {
                    address: refused, ..
                }) => {
                    if let ViewState::Directory(directory) = &mut self.state {
                        let _ = directory
                            .workspace
                            .handle_address_budget_refusal(&refused, DECODE_BUDGET_MESSAGE);
                    }
                    self.resolve_sync_after_outcome(place_id, now);
                }
                Some(SubmitOutcome::Stopped) => {
                    if let ViewState::Directory(directory) = &mut self.state {
                        let _ = directory
                            .workspace
                            .handle_address_budget_refusal(&address, LoadError::Io.message());
                    }
                    self.resolve_sync_after_outcome(place_id, now);
                }
                Some(SubmitOutcome::StaleGeneration) => {}
            }
        }
    }

    pub(super) fn poll_decode(&mut self, ctx: &egui::Context, now: Duration) {
        loop {
            let response = self
                .decode_worker
                .as_ref()
                .and_then(|worker| worker.take_result());
            let Some(response) = response else {
                break;
            };
            self.finish_worker_response(ctx, now, response);
        }
    }

    pub(super) fn finish_worker_response(
        &mut self,
        ctx: &egui::Context,
        now: Duration,
        response: WorkerResponse,
    ) {
        let WorkerResponse { address, result } = response;
        if address.generation != self.generation {
            return;
        }
        let place = address.place;
        let response_id = address.request_id;
        let max_side = ctx.input(|input| input.max_texture_side);
        let (slot, values, deferred, allow_intermediate) = match &self.state {
            ViewState::Directory(directory) => {
                let target = directory.workspace.place(place);
                let choice = target.window_choice();
                (
                    choice.preset(),
                    choice.values(&self.window_levels),
                    target.session().pending_on_drag_path(),
                    directory.workspace.sync_is_member(place)
                        || matches!(self.pointer_gesture, Some(PointerGesture::Scroll { .. })),
                )
            }
            _ => return,
        };
        let outcome =
            match result {
                Ok(image) => {
                    if let Some(pixels) = checked_frame_pixels(image.columns(), image.rows()) {
                        if fits_texture(image.columns(), image.rows(), max_side) {
                            let fits = self
                                .decode_worker
                                .as_ref()
                                .is_none_or(|worker| worker.can_replace_displayed(place, pixels));
                            if !fits {
                                if let ViewState::Directory(directory) = &mut self.state {
                                    let _ = directory.workspace.handle_address_budget_refusal(
                                        &address,
                                        DECODE_BUDGET_MESSAGE,
                                    );
                                }
                                if self.is_active_place(place) {
                                    self.scroll_trace.response(response_id, false, now);
                                }
                                self.resolve_sync_after_outcome(place, now);
                                if deferred {
                                    self.sync_directory_targets(now, None, true);
                                }
                                return;
                            }
                        }
                    }
                    let intermediate = deferred && allow_intermediate;
                    match &mut self.state {
                        ViewState::Directory(directory) => directory
                            .workspace
                            .handle_address_response(&address, Ok(image), max_side, intermediate),
                        _ => return,
                    }
                }
                Err(DecodeFailure::Load(error)) => {
                    match &mut self.state {
                        ViewState::Directory(directory) => directory
                            .workspace
                            .handle_address_response(&address, Err(error), max_side, false),
                        _ => return,
                    }
                }
                Err(DecodeFailure::Budget { .. }) => {
                    if let ViewState::Directory(directory) = &mut self.state {
                        let _ = directory
                            .workspace
                            .handle_address_budget_refusal(&address, DECODE_BUDGET_MESSAGE);
                    }
                    if self.is_active_place(place) {
                        self.scroll_trace.response(response_id, false, now);
                    }
                    self.resolve_sync_after_outcome(place, now);
                    if deferred {
                        self.sync_directory_targets(now, None, true);
                    }
                    return;
                }
            };
        self.resolve_sync_after_outcome(place, now);
        self.apply_decode_outcome_for_place(ctx, place, response_id, outcome, slot, values, now);
        if deferred {
            self.sync_directory_targets(now, None, true);
        }
    }

    pub(super) fn finish_decode(
        &mut self,
        ctx: &egui::Context,
        now: Duration,
        response: DecodeResponse,
    ) {
        if response.generation != self.generation {
            return;
        }
        let response_id = response.id;
        let max_side = ctx.input(|input| input.max_texture_side);
        let slot = self.window_slot();
        let values = self.current_window_values();

        let ViewState::Directory(directory) = &mut self.state else {
            return;
        };
        let deferred = directory.session().pending_on_drag_path();
        let outcome =
            if deferred && matches!(self.pointer_gesture, Some(PointerGesture::Scroll { .. })) {
                directory
                    .session_mut()
                    .handle_drag_response(response, max_side)
            } else {
                directory.session_mut().handle_response(response, max_side)
            };
        self.apply_decode_outcome(ctx, response_id, outcome, slot, values, now);
        if deferred {
            // Also advance past a failed intermediate frame or lost capture.
            self.sync_directory_now(now, None);
        }
    }

    pub(super) fn apply_decode_outcome(
        &mut self,
        ctx: &egui::Context,
        response_id: u64,
        outcome: ResponseOutcome,
        slot: WindowSlot,
        values: WindowValues,
        now: Duration,
    ) {
        self.apply_decode_outcome_for_place(
            ctx,
            PlaceId::ONE,
            response_id,
            outcome,
            slot,
            values,
            now,
        );
    }

    pub(super) fn apply_decode_outcome_for_place(
        &mut self,
        ctx: &egui::Context,
        place: PlaceId,
        response_id: u64,
        outcome: ResponseOutcome,
        slot: WindowSlot,
        values: WindowValues,
        now: Duration,
    ) {
        let active_place = self.is_active_place(place);
        let shown = matches!(outcome, ResponseOutcome::Shown { .. });
        if active_place {
            self.scroll_trace.response(response_id, shown, now);
        }
        if active_place && !matches!(&outcome, ResponseOutcome::Stale) {
            let preserve_cross = self.preserve_cross_scroll
                && self.active_tool.as_ref().is_some_and(|tool| {
                    tool.kind == ToolKind::CrossRuler
                        && match (tool.key, &outcome) {
                            (
                                FrameKey::Series {
                                    generation, series, ..
                                },
                                ResponseOutcome::Shown { position, .. },
                            ) => generation == self.generation && series == position.series,
                            _ => false,
                        }
                });
            if preserve_cross {
                if let (Some(tool), ResponseOutcome::Shown { position, .. }) =
                    (&mut self.active_tool, &outcome)
                {
                    tool.key = FrameKey::Series {
                        generation: self.generation,
                        series: position.series,
                        slice: position.slice,
                    };
                }
                self.preserve_cross_scroll = false;
            } else {
                self.preserve_cross_scroll = false;
                if self
                    .active_tool
                    .as_ref()
                    .is_some_and(|tool| Some(tool.key) != self.current_frame_key())
                {
                    self.reset_gestures();
                }
            }
        }
        match outcome {
            ResponseOutcome::Stale => {}
            ResponseOutcome::Shown {
                image, position, ..
            } => {
                let pixels = image.columns().saturating_mul(image.rows());
                if let Some(worker) = &self.decode_worker {
                    let _ = worker.replace_displayed(place, pixels);
                }
                let key = CameraKey::Series {
                    generation: self.generation,
                    series: position.series,
                };
                let mpr_owner = self.mpr_origin().map(|origin| origin.place);
                if self.mpr.is_none() || mpr_owner != Some(place) {
                    self.begin_camera_for_place(
                        place,
                        key,
                        image.display_width(),
                        image.display_height(),
                    );
                }
                let frame = FrameState::from_image_with_window(image, slot, values);
                let colors = gray_image(&frame);
                if let ViewState::Directory(directory) = &mut self.state {
                    if directory.view(place).is_some() {
                        if let Some(view) = directory.view_mut(place).as_mut() {
                            view.frame = frame;
                            view.texture.set(colors, egui::TextureOptions::LINEAR);
                        }
                    } else {
                        let name = if place == PlaceId::ONE {
                            "frame".to_string()
                        } else {
                            format!("frame-place-{}", place.number())
                        };
                        let texture = ctx.load_texture(name, colors, egui::TextureOptions::LINEAR);
                        *directory.view_mut(place) = Some(LoadedView { frame, texture });
                    }
                }
            }
            ResponseOutcome::Failed { .. } => {
                // A failed grid series assignment has rolled back to the
                // previous frame; keep its pixels, camera, W/C and budget
                // reservation together for retry. A failed slice still drops
                // old pixels so they are not shown as the new slice.
                let rolled_back = match &self.state {
                    ViewState::Directory(directory) => directory
                        .workspace
                        .place(place)
                        .session()
                        .assignment_error_message()
                        .is_some(),
                    _ => false,
                };
                if rolled_back {
                    // Resume the restored previous navigation if it still
                    // needs a frame; the old shown frame simply stays put.
                    self.sync_directory_now(now, None);
                } else {
                    if active_place {
                        self.pointer_gesture = None;
                        self.last_middle_click = None;
                        self.reset_w_gesture();
                    }
                    if let Some(worker) = &self.decode_worker {
                        let _ = worker.clear_displayed(place);
                    }
                    if let ViewState::Directory(directory) = &mut self.state {
                        *directory.view_mut(place) = None;
                    }
                }
            }
        }
    }
}
