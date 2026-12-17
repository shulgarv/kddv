//! Binary integration of the CPU MPR: projection cycling, per-projection
//! cameras, lazy plane textures and synchronization with the 2D session.
//! Pure geometry, loading and navigation live in the library modules.

use super::*;
use kddv_native::mpr::PlaneKind;
use kddv_native::mpr_view::{adjacent_projection, MprLayout};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MprPending {
    pub(super) key: MprSeriesKey,
    pub(super) request_id: u64,
    pub(super) initial_projection: MprProjection,
    pub(super) initial_layout: MprLayout,
}

pub(super) struct MprPane {
    pub(super) projection: MprProjection,
    pub(super) index: usize,
    #[allow(dead_code)]
    pub(super) geometry: kddv_native::mpr::PlaneGeometry,
    pub(super) frame: FrameState,
    pub(super) texture: Option<egui::TextureHandle>,
    pub(super) texture_dirty: bool,
}

pub(super) struct MprUi {
    pub(super) view: MprView,
    pub(super) panes: [Option<MprPane>; 3],
    pub(super) cameras: [Camera; 3],
    pub(super) layout: MprLayout,
    pub(super) panel_geometries: [Option<ViewGeometry>; 3],
    pub(super) pointer_panel: Option<MprProjection>,
    pub(super) crosshair_visible: bool,
    #[cfg(test)]
    pub(super) plane_builds: [u64; 3],
    #[cfg(test)]
    pub(super) texture_loads: [u64; 3],
}

fn plane_display_size(geometry: &kddv_native::mpr::PlaneGeometry) -> (f64, f64) {
    (
        geometry.columns as f64 * geometry.column_spacing_mm,
        geometry.rows as f64 * geometry.row_spacing_mm,
    )
}

impl MprPane {
    /// Build one display pane from an image with optional coverage mask.
    /// Reused for direct N10/N11b planes and sampled N11h/N11i planes; an
    /// existing texture handle is kept when dimensions match and marked dirty
    /// so masked background pixels are uploaded before display.
    pub(super) fn from_image(
        projection: MprProjection,
        index: usize,
        geometry: kddv_native::mpr::PlaneGeometry,
        image: frame::Image,
        slot: WindowSlot,
        values: WindowValues,
        previous_texture: Option<egui::TextureHandle>,
    ) -> Self {
        Self {
            projection,
            index,
            geometry,
            frame: FrameState::from_image_with_window(image, slot, values),
            texture: previous_texture,
            texture_dirty: true,
        }
    }
}

impl MprUi {
    pub(super) fn new(
        volume: std::sync::Arc<kddv_native::mpr::MprVolume>,
        key: MprSeriesKey,
        source_slice: usize,
        center_pixel: [f64; 2],
        initial_projection: MprProjection,
        initial_layout: MprLayout,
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
            layout: initial_layout,
            panel_geometries: [None, None, None],
            pointer_panel: None,
            crosshair_visible: false,
            #[cfg(test)]
            plane_builds: [0; 3],
            #[cfg(test)]
            texture_loads: [0; 3],
        }
    }

    pub(super) fn visible_projections(&self) -> Vec<MprProjection> {
        match self.layout {
            MprLayout::Single => vec![self.active_projection()],
            MprLayout::Triptych => MprProjection::ALL.to_vec(),
        }
    }

    pub(super) fn pane_for(&self, projection: MprProjection) -> Option<&MprPane> {
        let pane = self.panes[projection.index()].as_ref()?;
        (pane.projection == projection && pane.index == self.view.plane_index(projection))
            .then_some(pane)
    }

    pub(super) fn active_projection(&self) -> MprProjection {
        self.view.active_projection()
    }

    pub(super) fn active_pane(&self) -> Option<&MprPane> {
        self.pane_for(self.active_projection())
    }

    pub(super) fn sync_frames(
        &mut self,
        slot: WindowSlot,
        values: WindowValues,
    ) -> Result<(), String> {
        for projection in self.visible_projections() {
            let index = self.view.plane_index(projection);
            let needs = match &self.panes[projection.index()] {
                Some(pane) => pane.projection != projection || pane.index != index,
                None => true,
            };
            if !needs {
                continue;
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
            let previous_texture = self.panes[projection.index()].as_ref().and_then(|old| {
                if old.projection == projection
                    && old.frame.image().columns() == geometry.columns
                    && old.frame.image().rows() == geometry.rows
                {
                    old.texture.clone()
                } else {
                    None
                }
            });
            let frame = MprPane::from_image(
                projection,
                index,
                geometry,
                image,
                slot,
                values,
                previous_texture,
            );
            #[cfg(test)]
            {
                self.plane_builds[projection.index()] += 1;
            }
            self.panes[projection.index()] = Some(frame);
        }
        Ok(())
    }

    pub(super) fn ensure_textures(
        &mut self,
        ctx: &egui::Context,
        max_texture_side: usize,
    ) -> Result<(), &'static str> {
        for projection in self.visible_projections() {
            let index = self.view.plane_index(projection);
            let mut uploaded = false;
            {
                let Some(pane) = self.panes[projection.index()].as_mut() else {
                    return Err("Плоскость MPR не подготовлена");
                };
                if pane.projection != projection || pane.index != index {
                    return Err("Плоскость MPR не соответствует точке");
                }
                if pane.texture.is_none() || pane.texture_dirty {
                    let (columns, rows) = {
                        let image = pane.frame.image();
                        (image.columns(), image.rows())
                    };
                    if !fits_texture(columns, rows, max_texture_side) {
                        return Err("Размер плоскости MPR превышает лимит GPU");
                    }
                    let gray = gray_image(&pane.frame);
                    if let Some(texture) = &mut pane.texture {
                        texture.set(gray, egui::TextureOptions::LINEAR);
                    } else {
                        pane.texture = Some(ctx.load_texture(
                            format!("mpr-{}-{}x{}", projection.index(), columns, rows),
                            gray,
                            egui::TextureOptions::LINEAR,
                        ));
                    }
                    pane.texture_dirty = false;
                    uploaded = true;
                }
            }
            #[cfg(test)]
            if uploaded {
                self.texture_loads[projection.index()] += 1;
            }
        }
        Ok(())
    }

    pub(super) fn apply_window(&mut self, slot: WindowSlot, values: WindowValues) -> bool {
        let mut changed = false;
        for pane in self.panes.iter_mut().flatten() {
            if pane.frame.set_preset(slot, values) {
                pane.texture_dirty = true;
                changed = true;
            }
        }
        changed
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
    /// Persist the active panel camera after a direct camera change (Space
    /// fit) so switching focus restores the fitted camera, while the other
    /// panels keep their own cameras untouched.
    pub(super) fn mpr_store_active_camera(&mut self) {
        if let Some(mpr) = self.mpr.as_mut() {
            let index = mpr.active_projection().index();
            mpr.cameras[index] = self.camera;
        }
    }

    pub(super) fn reset_mpr(&mut self) {
        if let Some(loader) = &self.mpr_loader {
            loader.cancel();
            loader.clear_cache();
        }
        self.mpr_pending = None;
        // A deferred target lives only in `mpr.view`; dropping the MPR state
        // cancels it together with the series/generation it belongs to.
        self.mpr = None;
        self.mpr_notice = None;
        self.gestures.set_mpr_plane_mode(false);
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

    fn clear_2d_after_mpr_fallback(&mut self) {
        if let ViewState::Directory(directory) = &mut self.state {
            directory.shown = None;
            directory.session.invalidate_shown_frame();
        }
    }

    /// Atomically replace the cached 2D frame with the exact source slice of
    /// the MPR volume for the session's logical shown position. Returns false
    /// after dropping any stale 2D frame when that slice cannot be restored.
    pub(super) fn restore_2d_from_mpr(&mut self) -> bool {
        let Some(mpr) = self.mpr.as_ref() else {
            return false;
        };
        let key = mpr.view.key;
        let slot = self.window_slot;
        let values = self.current_window_values();
        let restored = if let ViewState::Directory(directory) = &mut self.state {
            if directory.session.generation() != key.generation {
                None
            } else if let Some(shown) = directory.session.shown().map(|shown| shown.position) {
                if shown.series != key.series {
                    None
                } else {
                    let instance_number = directory
                        .session
                        .catalog()
                        .series
                        .get(shown.series)
                        .and_then(|series| series.frames.get(shown.slice))
                        .map(|frame| frame.instance_number);
                    let geometry = &mpr.view.volume.geometry;
                    let image = instance_number.and_then(|instance_number| {
                        let pixels = mpr
                            .view
                            .volume
                            .plane_pixels(PlaneKind::Axial, shown.slice)?;
                        let image = frame::Image::new(
                            geometry.columns(),
                            geometry.rows(),
                            [geometry.spacing_mm[1], geometry.spacing_mm[0]],
                            pixels,
                        )?
                        .with_instance_number(instance_number);
                        Some(image)
                    });
                    image.and_then(|image| {
                        let frame = FrameState::from_image_with_window(image, slot, values);
                        let colors = gray_image(&frame);
                        let view = directory.shown.as_mut()?;
                        view.frame = frame;
                        view.texture.set(colors, egui::TextureOptions::LINEAR);
                        let image = view.frame.image();
                        Some((image.display_width(), image.display_height()))
                    })
                }
            } else {
                None
            }
        } else {
            None
        };
        let Some((width, height)) = restored else {
            self.clear_2d_after_mpr_fallback();
            return false;
        };
        self.camera.reset_fit(width, height);
        self.camera_key = Some(CameraKey::Series {
            generation: key.generation,
            series: key.series,
        });
        true
    }

    /// Leave MPR after a plane or texture failure: restore a consistent 2D
    /// frame (or drop stale pixels and request decoding), cancel captures and
    /// MPR input mode, and keep the failure notice.
    pub(super) fn fail_mpr_to_2d(&mut self, message: String) {
        self.mpr_notice = Some(message);
        let restored = self.restore_2d_from_mpr();
        self.mpr = None;
        self.view_geometry = None;
        self.reset_gestures();
        if !restored {
            let now = self.animation_clock.elapsed();
            self.sync_directory_now(now, None);
        }
    }

    pub(super) fn sync_mpr_frames(&mut self) {
        let slot = self.window_slot;
        let values = self.current_window_values();
        let mut result = None;
        if let Some(mpr) = self.mpr.as_mut() {
            let active = mpr.active_projection();
            mpr.cameras[active.index()] = self.camera;
            result = Some(mpr.sync_frames(slot, values));
        }
        if let Some(Err(message)) = result {
            self.fail_mpr_to_2d(message);
        }
    }

    pub(super) fn ensure_mpr_textures(&mut self, ctx: &egui::Context) {
        let max_side = ctx.input(|input| input.max_texture_side);
        let result = self
            .mpr
            .as_mut()
            .map(|mpr| mpr.ensure_textures(ctx, max_side));
        if let Some(Err(message)) = result {
            self.fail_mpr_to_2d(message.to_string());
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

    /// Finish deferred MPR target changes: rebuild only the panes whose
    /// plane index differs from the shown one and align the 2D session once.
    /// Movement handlers update `MprView` only; commands that need shown
    /// pixels and the draw path call this explicitly.
    pub(super) fn flush_mpr_target(&mut self) {
        if self.mpr.is_none() {
            return;
        }
        self.sync_mpr_frames();
        self.sync_mpr_session();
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
        if plain_key_pressed_once(events, egui::Key::M) {
            self.handle_mpr_layout_key();
        }
        if plain_key_pressed_once(events, egui::Key::C) {
            self.handle_mpr_crosshair_key();
        }
    }

    pub(super) fn handle_mpr_crosshair_key(&mut self) {
        // Only visibility of prepared MPR lines changes; C never starts a
        // volume load from ordinary 2D and does not touch point, cameras or W/C.
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.crosshair_visible = !mpr.crosshair_visible;
        }
    }

    fn start_mpr_request(&mut self, initial_projection: MprProjection, initial_layout: MprLayout) {
        match &self.state {
            ViewState::Synthetic(_) | ViewState::Image(_) => {
                self.mpr_notice = Some(
                    "MPR недоступна: одиночный файл и градиент не являются объёмом.".to_string(),
                );
            }
            ViewState::Directory(directory) => {
                let Some(shown) = directory.session.shown() else {
                    self.mpr_notice = Some("MPR недоступна: серия ещё не показана.".to_string());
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
                    initial_projection,
                    initial_layout,
                });
                self.mpr_notice = None;
                self.reset_gestures();
            }
            ViewState::Picker | ViewState::Loading | ViewState::Error { .. } => {
                self.mpr_notice = Some("MPR недоступна: нет открытой серии.".to_string());
            }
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
        self.start_mpr_request(MprProjection::Sagittal, MprLayout::Single);
    }

    pub(super) fn handle_mpr_layout_key(&mut self) {
        if self.mpr.is_some() {
            self.toggle_mpr_layout();
            return;
        }
        if let Some(pending) = &mut self.mpr_pending {
            // One loading request stays in place; only its first view changes.
            if pending.initial_layout == MprLayout::Single {
                pending.initial_layout = MprLayout::Triptych;
                pending.initial_projection = MprProjection::Axial;
            }
            return;
        }
        self.start_mpr_request(MprProjection::Axial, MprLayout::Triptych);
    }

    pub(super) fn toggle_mpr_layout(&mut self) {
        if self.mpr.is_none() {
            return;
        }
        // Finish a deferred point change before the visible panel set changes.
        self.flush_mpr_target();
        let Some(mpr) = self.mpr.as_mut() else {
            return;
        };
        mpr.layout = mpr.layout.toggle();
        let active = mpr.view.active_projection();
        if let Some(geometry) = mpr.panel_geometries[active.index()] {
            self.view_geometry = Some(geometry);
        }
        self.reset_gestures();
        // Expanding to three columns prepares the newly visible planes once.
        self.flush_mpr_target();
    }

    pub(super) fn mpr_select_neighbor(&mut self, delta: i32) -> bool {
        let Some(mpr) = self.mpr.as_ref() else {
            return false;
        };
        if !mpr.layout.is_triptych() {
            return false;
        }
        let current = mpr.view.active_projection();
        let Some(target) = adjacent_projection(current, delta) else {
            return false;
        };
        self.mpr_activate_panel(target);
        true
    }

    pub(super) fn mpr_activate_panel(&mut self, projection: MprProjection) {
        let Some(mpr) = self.mpr.as_ref() else {
            return;
        };
        if !mpr.layout.is_triptych() || mpr.view.active_projection() == projection {
            return;
        }
        // A panel change is a command boundary: finish the pending point and
        // prepare all three panes at that point before switching focus.
        self.flush_mpr_target();
        let Some(mpr) = self.mpr.as_ref() else {
            return;
        };
        let old = mpr.view.active_projection();
        let new_camera = mpr.cameras[projection.index()];
        let new_geometry = mpr.panel_geometries[projection.index()];
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.cameras[old.index()] = self.camera;
            mpr.view.set_active_projection(projection);
            mpr.pointer_panel = Some(projection);
        }
        self.camera = new_camera;
        if new_geometry.is_some() {
            self.view_geometry = new_geometry;
        }
        self.reset_gestures();
    }

    pub(super) fn mpr_common_info_prefix(&self) -> Option<String> {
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
        Some(format!("MPR · {}", mpr.view.source_slice_label(frames)))
    }

    pub(super) fn mpr_panel_geometries_for_input(&self) -> [Option<ViewGeometry>; 3] {
        let mut result = [None; 3];
        let Some(mpr) = self.mpr.as_ref() else {
            return result;
        };
        if !mpr.layout.is_triptych() {
            result[mpr.active_projection().index()] = self.view_geometry;
            return result;
        }
        if mpr
            .visible_projections()
            .iter()
            .all(|projection| mpr.panel_geometries[projection.index()].is_some())
        {
            return mpr.panel_geometries;
        }
        let Some(fallback) = self.view_geometry else {
            return mpr.panel_geometries;
        };
        let full = fallback.area;
        let x1 = full.min.x + full.width() / 3.0;
        let x2 = full.min.x + full.width() * 2.0 / 3.0;
        let rects = [
            egui::Rect::from_min_max(full.min, egui::pos2(x1, full.max.y)),
            egui::Rect::from_min_max(egui::pos2(x1, full.min.y), egui::pos2(x2, full.max.y)),
            egui::Rect::from_min_max(egui::pos2(x2, full.min.y), full.max),
        ];
        for projection in MprProjection::ALL {
            let index = projection.index();
            result[index] = mpr.panel_geometries[index].or_else(|| {
                let pane = mpr.pane_for(projection)?;
                let image = pane.frame.image();
                Some(ViewGeometry {
                    area: rects[index],
                    image_width: image.display_width(),
                    image_height: image.display_height(),
                })
            });
        }
        result
    }

    pub(super) fn mpr_panel_at_pos(&self, pos: egui::Pos2) -> Option<MprProjection> {
        let mpr = self.mpr.as_ref()?;
        if !mpr.layout.is_triptych() {
            return None;
        }
        let geometries = self.mpr_panel_geometries_for_input();
        MprProjection::ALL.into_iter().find(|projection| {
            geometries[projection.index()]
                .map(|geometry| geometry.area.contains(pos))
                .unwrap_or(false)
        })
    }

    pub(super) fn mpr_activate_panel_at(&mut self, pos: egui::Pos2) -> Option<MprProjection> {
        let projection = self.mpr_panel_at_pos(pos)?;
        if self.mpr.as_ref().is_some_and(|mpr| {
            mpr.layout.is_triptych() && mpr.view.active_projection() != projection
        }) {
            self.mpr_activate_panel(projection);
        }
        let geometry = self.mpr_panel_geometries_for_input()[projection.index()];
        if self
            .mpr
            .as_ref()
            .is_some_and(|mpr| mpr.layout.is_triptych())
            && geometry.is_some()
        {
            self.view_geometry = geometry;
        }
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.pointer_panel = Some(projection);
        }
        Some(projection)
    }

    pub(super) fn mpr_restore_gesture_panel(&mut self, projection: MprProjection) {
        let Some(mpr) = self.mpr.as_ref() else {
            return;
        };
        if !mpr.layout.is_triptych() || mpr.view.active_projection() == projection {
            return;
        }
        // Keep the gesture on its original panel: finish what was already
        // requested there, then switch focus without touching the drag state.
        self.flush_mpr_target();
        let Some(mpr) = self.mpr.as_ref() else {
            return;
        };
        let old = mpr.view.active_projection();
        let new_camera = mpr.cameras[projection.index()];
        let new_geometry = mpr.panel_geometries[projection.index()];
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.cameras[old.index()] = self.camera;
            mpr.view.set_active_projection(projection);
        }
        self.camera = new_camera;
        if new_geometry.is_some() {
            self.view_geometry = new_geometry;
        }
    }

    pub(super) fn mpr_clear_pointer_panel(&mut self) {
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.pointer_panel = None;
        }
    }

    pub(super) fn set_mpr_panel_geometries(&mut self, geometries: [Option<ViewGeometry>; 3]) {
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.panel_geometries = geometries;
        }
    }

    pub(super) fn prepare_mpr_triptych_overlays(&mut self) -> [ToolOverlay; 3] {
        let KddvApp {
            mpr,
            measurements,
            active_tool,
            ellipse_cache,
            viewer_settings,
            ..
        } = self;
        let mut result = [
            ToolOverlay::default(),
            ToolOverlay::default(),
            ToolOverlay::default(),
        ];
        let Some(mpr) = mpr.as_ref() else {
            return result;
        };
        let mut visible_keys = Vec::new();
        let mut required_all = Vec::new();
        for projection in MprProjection::ALL {
            let Some(pane) = mpr.pane_for(projection) else {
                continue;
            };
            let key = FrameKey::Mpr {
                generation: mpr.view.key.generation,
                series: mpr.view.key.series,
                plane: projection.kind(),
                index: pane.index,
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

    pub(super) fn cycle_mpr_projection(&mut self) {
        if self.mpr.is_none() {
            return;
        }
        // Finish a deferred point change for the old projection before Tab
        // switches which plane is shown; the new projection is prepared below.
        self.flush_mpr_target();
        let Some(mpr) = self.mpr.as_ref() else {
            return;
        };
        let old = mpr.view.active_projection();
        let mut new_camera = self.camera;
        let mut new_geometry = None;
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.cameras[old.index()] = self.camera;
            mpr.view.cycle_projection();
            let new = mpr.view.active_projection();
            new_camera = mpr.cameras[new.index()];
            new_geometry = mpr.panel_geometries[new.index()];
        }
        self.camera = new_camera;
        if new_geometry.is_some() {
            self.view_geometry = new_geometry;
        }
        self.reset_gestures();
        self.mpr_notice = None;
        self.flush_mpr_target();
    }

    pub(super) fn mpr_move_plane(&mut self, column_delta: i32, row_delta: i32, steps: u32) -> bool {
        let Some(mpr) = self.mpr.as_mut() else {
            return false;
        };
        let steps_i = steps.min(i32::MAX as u32) as i32;
        let dc = column_delta.saturating_mul(steps_i);
        let dr = row_delta.saturating_mul(steps_i);
        if !mpr.view.move_in_plane_pixels(dc, dr) {
            return false;
        }
        true
    }

    pub(super) fn mpr_scroll(&mut self, delta: i32, steps: u32) -> bool {
        let Some(mpr) = self.mpr.as_mut() else {
            return false;
        };
        if !mpr.view.scroll_active(delta, steps) {
            return false;
        }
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
            pending.initial_layout,
        );
        let slot = self.window_slot;
        let values = self.current_window_values();
        if let Err(message) = mpr.sync_frames(slot, values) {
            self.mpr_notice = Some(message);
            return;
        }
        self.camera = mpr.cameras[mpr.active_projection().index()];
        self.mpr = Some(mpr);
        self.reset_gestures();
        self.mpr_notice = None;
        self.flush_mpr_target();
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
    let available = ui.available_size();
    let (area, _) = ui.allocate_exact_size(available, egui::Sense::hover());
    let crosshair = mpr
        .crosshair_visible
        .then(|| pane.geometry.patient_to_pixel(mpr.view.point_patient()));
    let texture = pane
        .texture
        .as_ref()
        .filter(|_| !pane.texture_dirty)
        .map(|texture| texture.id());
    draw_frame_image_in_area(
        ui,
        &pane.frame,
        texture,
        camera,
        show_zoom_frame,
        overlay,
        area,
        crosshair,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_mpr_panel(
    ui: &mut egui::Ui,
    pane: &MprPane,
    label: &str,
    camera: &Camera,
    show_zoom_frame: bool,
    overlay: &ToolOverlay,
    area: egui::Rect,
    active: bool,
    crosshair_pixel: Option<[f64; 2]>,
) -> ImageDraw {
    let texture = pane
        .texture
        .as_ref()
        .filter(|_| !pane.texture_dirty)
        .map(|texture| texture.id());
    let drawn = draw_frame_image_in_area(
        ui,
        &pane.frame,
        texture,
        camera,
        show_zoom_frame,
        overlay,
        area,
        crosshair_pixel,
    );
    let panel_painter = ui.painter().with_clip_rect(area);
    let border = if active {
        egui::Stroke::new(2.0, LOADER_PRIMARY)
    } else {
        egui::Stroke::new(1.0, egui::Color32::from_white_alpha(28))
    };
    panel_painter.rect_stroke(area, 0.0, border, egui::StrokeKind::Inside);
    let font = egui::FontId::proportional(11.0);
    let galley = panel_painter.layout_no_wrap(
        label.to_owned(),
        font,
        egui::Color32::from_rgb(232, 240, 236),
    );
    let pad = egui::vec2(4.0, 2.0);
    let label_rect =
        egui::Rect::from_min_size(area.min + egui::vec2(6.0, 6.0), galley.size() + pad * 2.0);
    if area.width() > 0.0 && area.height() > 0.0 && label_rect.intersects(area) {
        panel_painter.rect_filled(
            label_rect,
            2.0,
            egui::Color32::from_rgba_premultiplied(8, 8, 10, 190),
        );
        panel_painter.galley(
            label_rect.min + pad,
            galley,
            egui::Color32::from_rgb(232, 240, 236),
        );
    }
    drawn
}

/// Draw the three equal vertical columns. Returns the active panel geometry,
/// all panel geometries and whether any image was shown.
pub(super) fn draw_mpr_triptych(
    ui: &mut egui::Ui,
    mpr: &MprUi,
    overlays: &[ToolOverlay; 3],
    show_zoom_frame: bool,
) -> (bool, [Option<ViewGeometry>; 3], Option<ViewGeometry>) {
    let full = ui.available_rect_before_wrap();
    let _ = ui.allocate_rect(full, egui::Sense::hover());
    let width = full.width();
    let x1 = full.min.x + width / 3.0;
    let x2 = full.min.x + width * 2.0 / 3.0;
    let y_max = full.max.y;
    let rects = [
        egui::Rect::from_min_max(full.min, egui::pos2(x1, y_max)),
        egui::Rect::from_min_max(egui::pos2(x1, full.min.y), egui::pos2(x2, y_max)),
        egui::Rect::from_min_max(egui::pos2(x2, full.min.y), egui::pos2(full.max.x, y_max)),
    ];
    let mut geometries = [None; 3];
    let mut active_geometry = None;
    let mut showed = false;
    let active = mpr.active_projection();
    for projection in MprProjection::ALL {
        let index = projection.index();
        let Some(pane) = mpr.pane_for(projection) else {
            continue;
        };
        let label = mpr.view.projection_label(projection);
        let crosshair = mpr
            .crosshair_visible
            .then(|| pane.geometry.patient_to_pixel(mpr.view.point_patient()));
        let drawn = draw_mpr_panel(
            ui,
            pane,
            &label,
            &mpr.cameras[index],
            show_zoom_frame,
            &overlays[index],
            rects[index],
            projection == active,
            crosshair,
        );
        geometries[index] = drawn.geometry;
        if projection == active {
            active_geometry = drawn.geometry;
        }
        showed |= drawn.showed;
    }
    (showed, geometries, active_geometry)
}

/// Screen segments for the MPR crosshair: two thin orthogonal lines through
/// `center` with a small gap around it, clipped to `clip`. Returns `None` when
/// the common point is outside the visible image/panel (no fake edge center).
pub(super) fn crosshair_segments(
    clip: egui::Rect,
    center: egui::Pos2,
    gap: f32,
) -> Option<Vec<[egui::Pos2; 2]>> {
    if !center.x.is_finite()
        || !center.y.is_finite()
        || !gap.is_finite()
        || gap < 0.0
        || clip.width() <= 0.0
        || clip.height() <= 0.0
        || !clip.contains(center)
    {
        return None;
    }
    let mut segments = Vec::with_capacity(4);
    if center.y - gap > clip.min.y {
        segments.push([
            egui::pos2(center.x, clip.min.y),
            egui::pos2(center.x, center.y - gap),
        ]);
    }
    if center.y + gap < clip.max.y {
        segments.push([
            egui::pos2(center.x, center.y + gap),
            egui::pos2(center.x, clip.max.y),
        ]);
    }
    if center.x - gap > clip.min.x {
        segments.push([
            egui::pos2(clip.min.x, center.y),
            egui::pos2(center.x - gap, center.y),
        ]);
    }
    if center.x + gap < clip.max.x {
        segments.push([
            egui::pos2(center.x + gap, center.y),
            egui::pos2(clip.max.x, center.y),
        ]);
    }
    Some(segments)
}
