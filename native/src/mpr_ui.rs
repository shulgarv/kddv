//! Binary integration of the CPU MPR: projection cycling, per-projection
//! cameras, lazy plane textures and synchronization with the 2D session.
//! Pure geometry, loading and navigation live in the library modules.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MprPending {
    pub(super) key: MprSeriesKey,
    pub(super) request_id: u64,
    pub(super) initial_projection: MprProjection,
}

pub(super) struct MprPane {
    pub(super) projection: MprProjection,
    pub(super) index: usize,
    #[allow(dead_code)]
    pub(super) geometry: kddv_native::mpr::PlaneGeometry,
    pub(super) frame: FrameState,
    pub(super) texture: Option<egui::TextureHandle>,
}

pub(super) struct MprUi {
    pub(super) view: MprView,
    pub(super) panes: [Option<MprPane>; 3],
    pub(super) cameras: [Camera; 3],
}

fn plane_display_size(geometry: &kddv_native::mpr::PlaneGeometry) -> (f64, f64) {
    (
        geometry.columns as f64 * geometry.column_spacing_mm,
        geometry.rows as f64 * geometry.row_spacing_mm,
    )
}

impl MprUi {
    pub(super) fn new(
        volume: std::sync::Arc<kddv_native::mpr::MprVolume>,
        key: MprSeriesKey,
        source_slice: usize,
        center_pixel: [f64; 2],
        initial_projection: MprProjection,
    ) -> Self {
        let mut view = MprView::from_source_pixel(volume, key, source_slice, center_pixel);
        view.set_active_projection(initial_projection);
        let mut cameras = [Camera::default(); 3];
        for projection in MprProjection::ALL {
            if let Some(geometry) = view.plane_geometry(projection) {
                let (width, height) = plane_display_size(&geometry);
                cameras[projection.index()] = Camera::fit(width, height);
            }
        }
        Self {
            view,
            panes: [None, None, None],
            cameras,
        }
    }

    pub(super) fn active_projection(&self) -> MprProjection {
        self.view.active_projection()
    }

    pub(super) fn active_pane(&self) -> Option<&MprPane> {
        let projection = self.active_projection();
        let pane = self.panes[projection.index()].as_ref()?;
        (pane.projection == projection && pane.index == self.view.active_plane_index())
            .then_some(pane)
    }

    pub(super) fn sync_active_frame(
        &mut self,
        slot: WindowSlot,
        values: WindowValues,
    ) -> Result<(), String> {
        let projection = self.active_projection();
        let index = self.view.active_plane_index();
        let needs = match &self.panes[projection.index()] {
            Some(pane) => pane.projection != projection || pane.index != index,
            None => true,
        };
        if !needs {
            return Ok(());
        }
        let geometry = self
            .view
            .plane_geometry(projection)
            .ok_or_else(|| "Плоскость MPR вне объёма".to_string())?;
        let pixels = self
            .view
            .volume
            .plane_pixels(projection.kind(), index)
            .ok_or_else(|| "Не удалось получить плоскость MPR".to_string())?;
        let image = frame::Image::new(
            geometry.columns,
            geometry.rows,
            [geometry.row_spacing_mm, geometry.column_spacing_mm],
            pixels,
        )
        .ok_or_else(|| "Неверные размеры плоскости MPR".to_string())?;
        let frame = FrameState::from_image_with_window(image, slot, values);
        self.panes[projection.index()] = Some(MprPane {
            projection,
            index,
            geometry,
            frame,
            texture: None,
        });
        Ok(())
    }

    pub(super) fn ensure_active_texture(
        &mut self,
        ctx: &egui::Context,
        max_texture_side: usize,
    ) -> Result<(), &'static str> {
        let projection = self.active_projection();
        let index = self.active_plane_index();
        let Some(pane) = self.panes[projection.index()].as_mut() else {
            return Err("Плоскость MPR не подготовлена");
        };
        if pane.projection != projection || pane.index != index {
            return Err("Плоскость MPR не соответствует точке");
        }
        if pane.texture.is_none() {
            let image = pane.frame.image();
            if !fits_texture(image.columns(), image.rows(), max_texture_side) {
                return Err("Размер плоскости MPR превышает лимит GPU");
            }
            let name = format!("mpr-{}-{}", projection.index(), index);
            pane.texture =
                Some(ctx.load_texture(name, gray_image(&pane.frame), egui::TextureOptions::LINEAR));
        }
        Ok(())
    }

    pub(super) fn apply_window(&mut self, slot: WindowSlot, values: WindowValues) -> bool {
        let mut changed = false;
        for pane in self.panes.iter_mut().flatten() {
            if pane.frame.set_preset(slot, values) {
                if let Some(texture) = &mut pane.texture {
                    texture.set(gray_image(&pane.frame), egui::TextureOptions::LINEAR);
                }
                changed = true;
            }
        }
        changed
    }
}

impl MprUi {
    pub(super) fn active_plane_index(&self) -> usize {
        self.view.active_plane_index()
    }
}

fn plain_key_pressed_once(events: &[egui::Event], wanted: egui::Key) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } if modifiers.is_none() && physical_key.unwrap_or(*key) == wanted
        )
    })
}

impl KddvApp {
    pub(super) fn reset_mpr(&mut self) {
        if let Some(loader) = &self.mpr_loader {
            loader.cancel();
            loader.clear_cache();
        }
        self.mpr_pending = None;
        self.mpr = None;
        self.mpr_notice = None;
    }

    pub(super) fn mpr_frame_key(&self) -> Option<FrameKey> {
        let mpr = self.mpr.as_ref()?;
        let projection = mpr.view.active_projection();
        Some(FrameKey::Mpr {
            generation: mpr.view.key.generation,
            series: mpr.view.key.series,
            plane: projection.kind(),
            index: mpr.view.active_plane_index(),
        })
    }

    pub(super) fn mpr_image_meta(&self) -> Option<(FrameKey, [f64; 2], usize, usize)> {
        let key = self.mpr_frame_key()?;
        let image = self.mpr.as_ref()?.active_pane()?.frame.image();
        Some((key, image.pixel_spacing(), image.columns(), image.rows()))
    }

    pub(super) fn mpr_image_ref(&self) -> Option<&frame::Image> {
        Some(self.mpr.as_ref()?.active_pane()?.frame.image())
    }

    pub(super) fn mpr_info_prefix(&self) -> Option<String> {
        let mpr = self.mpr.as_ref()?;
        let ViewState::Directory(directory) = &self.state else {
            return None;
        };
        let frames = &directory
            .session
            .catalog()
            .series
            .get(mpr.view.key.series)?
            .frames;
        Some(mpr.view.info_prefix(frames))
    }

    pub(super) fn sync_mpr_frames(&mut self) {
        let slot = self.window_slot;
        let values = self.current_window_values();
        let result = self
            .mpr
            .as_mut()
            .map(|mpr| mpr.sync_active_frame(slot, values));
        if let Some(Err(message)) = result {
            self.mpr_notice = Some(message);
            self.mpr = None;
        }
    }

    pub(super) fn ensure_mpr_textures(&mut self, ctx: &egui::Context) {
        let max_side = ctx.input(|input| input.max_texture_side);
        let result = self
            .mpr
            .as_mut()
            .map(|mpr| mpr.ensure_active_texture(ctx, max_side));
        if let Some(Err(message)) = result {
            self.mpr_notice = Some(message.to_string());
            self.mpr = None;
        }
    }

    pub(super) fn sync_mpr_session(&mut self) {
        let Some(mpr) = &self.mpr else {
            return;
        };
        let key = mpr.view.key;
        let source_index = match &self.state {
            ViewState::Directory(directory) => directory
                .session
                .catalog()
                .series
                .get(key.series)
                .and_then(|series| mpr.view.source_frame_index(&series.frames)),
            _ => None,
        };
        let Some(source_index) = source_index else {
            return;
        };
        if let ViewState::Directory(directory) = &mut self.state {
            if directory.session.generation() == key.generation
                && directory.session.requested_position().series == key.series
                && directory.session.shown().is_some()
            {
                directory.session.align_shown_source_slice(source_index);
            }
        }
    }

    pub(super) fn mpr_progress_label(&self) -> Option<String> {
        let pending = self.mpr_pending.as_ref()?;
        let progress = self.mpr_loader.as_ref()?.progress();
        if progress.generation == pending.key.generation
            && progress.series == pending.key.series
            && progress.request_id == pending.request_id
        {
            Some(format!(
                "Подготовка MPR: {}/{}",
                progress.done, progress.total
            ))
        } else {
            Some("Подготовка MPR…".to_string())
        }
    }

    pub(super) fn handle_mpr_shortcuts(&mut self, events: &[egui::Event]) {
        if plain_key_pressed_once(events, egui::Key::Tab) {
            self.handle_mpr_tab();
        }
    }

    pub(super) fn handle_mpr_tab(&mut self) {
        if self.mpr.is_some() {
            self.cycle_mpr_projection();
            return;
        }
        if self.mpr_pending.is_some() {
            return;
        }
        match &self.state {
            ViewState::Synthetic(_) | ViewState::Image(_) => {
                self.mpr_notice = Some(
                    "MPR недоступна: одиночный файл и градиент не являются объёмом.".to_string(),
                );
            }
            ViewState::Directory(directory) => {
                let Some(shown) = directory.session.shown() else {
                    if directory.session.shown().is_none() {
                        self.mpr_notice =
                            Some("MPR недоступна: серия ещё не показана.".to_string());
                    }
                    return;
                };
                if directory.shown.is_none() {
                    self.mpr_notice = Some("MPR недоступна: нет показанного кадра.".to_string());
                    return;
                }
                let position = shown.position;
                let Some(series) = directory
                    .session
                    .catalog()
                    .series
                    .get(position.series)
                    .cloned()
                else {
                    self.mpr_notice = Some("MPR недоступна: серия не найдена.".to_string());
                    return;
                };
                let Some(loader) = self.mpr_loader.as_ref() else {
                    self.mpr_notice = Some("MPR недоступна: нет фонового загрузчика.".to_string());
                    return;
                };
                let key = MprSeriesKey {
                    generation: self.generation,
                    series: position.series,
                };
                let request_id = loader.submit(key, series);
                self.mpr_pending = Some(MprPending {
                    key,
                    request_id,
                    initial_projection: MprProjection::Sagittal,
                });
                self.mpr_notice = None;
                self.reset_gestures();
            }
            ViewState::Picker | ViewState::Loading | ViewState::Error { .. } => {
                self.mpr_notice = Some("MPR недоступна: нет открытой серии.".to_string());
            }
        }
    }

    pub(super) fn cycle_mpr_projection(&mut self) {
        let Some(mpr) = self.mpr.as_mut() else {
            return;
        };
        let old = mpr.view.active_projection();
        mpr.cameras[old.index()] = self.camera;
        mpr.view.cycle_projection();
        let new = mpr.view.active_projection();
        self.camera = mpr.cameras[new.index()];
        self.reset_gestures();
        self.mpr_notice = None;
        self.sync_mpr_frames();
        self.sync_mpr_session();
    }

    pub(super) fn mpr_scroll(&mut self, delta: i32, steps: u32) -> bool {
        let Some(mpr) = self.mpr.as_mut() else {
            return false;
        };
        if !mpr.view.scroll_active(delta, steps) {
            return false;
        }
        self.sync_mpr_frames();
        self.sync_mpr_session();
        if self.active_tool.is_some() {
            self.reset_gestures();
        }
        true
    }

    pub(super) fn mpr_jump_boundary(&mut self, last: bool) -> bool {
        let Some(mpr) = self.mpr.as_mut() else {
            return false;
        };
        if !mpr.view.jump_active_boundary(last) {
            return false;
        }
        self.sync_mpr_frames();
        self.sync_mpr_session();
        if self.active_tool.is_some() {
            self.reset_gestures();
        }
        true
    }

    pub(super) fn poll_mpr(&mut self, ctx: &egui::Context, _now: Duration) {
        let Some(outcome) = self
            .mpr_loader
            .as_ref()
            .and_then(|loader| loader.take_result())
        else {
            return;
        };
        let Some(pending) = self.mpr_pending else {
            return;
        };
        if pending.key != outcome.key || pending.request_id != outcome.request_id {
            return;
        }
        self.mpr_pending = None;
        let volume = match outcome.result {
            Ok(volume) => volume,
            Err(error) => {
                self.mpr_notice = Some(format!("MPR недоступна: {}", error.message()));
                return;
            }
        };
        let prepared = match &self.state {
            ViewState::Directory(directory)
                if self.generation == outcome.key.generation
                    && directory.session.generation() == outcome.key.generation =>
            {
                let shown = directory.session.shown().cloned();
                let frame = directory.shown.as_ref().map(|view| view.frame.image());
                match (shown, frame) {
                    (Some(shown), Some(image)) if shown.position.series == outcome.key.series => {
                        let geometry = self.view_geometry;
                        let center = geometry
                            .and_then(|geometry| {
                                self.visible_image_center_pixel(image.pixel_spacing(), geometry)
                            })
                            .unwrap_or([
                                image.columns() as f64 * 0.5 - 0.5,
                                image.rows() as f64 * 0.5 - 0.5,
                            ]);
                        Some((shown.position.slice, center))
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        let Some((source_slice, center)) = prepared else {
            return;
        };
        let mut mpr = MprUi::new(
            volume,
            outcome.key,
            source_slice,
            center,
            pending.initial_projection,
        );
        let slot = self.window_slot;
        let values = self.current_window_values();
        if let Err(message) = mpr.sync_active_frame(slot, values) {
            self.mpr_notice = Some(message);
            return;
        }
        self.camera = mpr.cameras[mpr.active_projection().index()];
        self.mpr = Some(mpr);
        self.reset_gestures();
        self.mpr_notice = None;
        self.sync_mpr_frames();
        self.sync_mpr_session();
        ctx.request_repaint();
    }

    pub(super) fn cancel_mpr_preparation(&mut self) -> bool {
        if self.mpr_pending.is_none() {
            return false;
        }
        if let Some(loader) = &self.mpr_loader {
            loader.cancel();
        }
        self.mpr_pending = None;
        self.mpr_notice = None;
        true
    }
}

pub(super) fn draw_mpr_pane(
    ui: &mut egui::Ui,
    mpr: &MprUi,
    camera: &Camera,
    show_zoom_frame: bool,
    overlay: &ToolOverlay,
) -> ImageDraw {
    let Some(pane) = mpr.active_pane() else {
        return ImageDraw {
            showed: false,
            geometry: None,
        };
    };
    draw_frame_image(
        ui,
        &pane.frame,
        pane.texture.as_ref().map(|texture| texture.id()),
        camera,
        show_zoom_frame,
        overlay,
    )
}
