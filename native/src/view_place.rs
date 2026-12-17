//! Active-place routing for the per-place camera and window selection.
//! The workspace model owns those fields; single-file/synthetic views keep
//! the same behavior through the app fallback fields.

use super::*;

impl KddvApp {
    pub(super) fn camera(&self) -> Camera {
        match &self.state {
            ViewState::Directory(directory) => directory.workspace.active_place().camera(),
            _ => self.single_camera,
        }
    }

    pub(super) fn camera_mut(&mut self) -> &mut Camera {
        match &mut self.state {
            ViewState::Directory(directory) => directory.workspace.active_place_mut().camera_mut(),
            _ => &mut self.single_camera,
        }
    }

    pub(super) fn set_camera(&mut self, camera: Camera) {
        *self.camera_mut() = camera;
    }

    pub(super) fn camera_key(&self) -> Option<CameraKey> {
        match &self.state {
            ViewState::Directory(directory) => directory.workspace.active_place().camera_key(),
            _ => self.single_camera_key,
        }
    }

    pub(super) fn set_camera_key(&mut self, key: Option<CameraKey>) {
        match &mut self.state {
            ViewState::Directory(directory) => {
                directory.workspace.active_place_mut().set_camera_key(key)
            }
            _ => self.single_camera_key = key,
        }
    }

    pub(super) fn window_choice(&self) -> WindowChoice {
        match &self.state {
            ViewState::Directory(directory) => directory.workspace.active_place().window_choice(),
            _ => self.single_window,
        }
    }

    pub(super) fn window_choice_mut(&mut self) -> &mut WindowChoice {
        match &mut self.state {
            ViewState::Directory(directory) => {
                directory.workspace.active_place_mut().window_choice_mut()
            }
            _ => &mut self.single_window,
        }
    }

    pub(super) fn window_slot(&self) -> WindowSlot {
        self.window_choice().preset()
    }

    pub(super) fn manual_window(&self) -> Option<WindowValues> {
        self.window_choice().manual()
    }

    pub(super) fn clear_manual_window(&mut self) {
        self.window_choice_mut().clear_manual();
    }

    /// Geometry used for input. A rectangle drawn for a previous layout is
    /// never reused after the grid changed or the generation reset.
    pub(super) fn active_view_geometry(&self) -> Option<ViewGeometry> {
        if self.mpr.is_some() {
            return self.view_geometry;
        }
        if let ViewState::Directory(directory) = &self.state {
            let layout = directory.workspace.layout();
            match self.view_geometry_layout {
                Some(tag) if tag != layout => return None,
                Some(_) => {
                    let active = directory.workspace.active();
                    return self.view_geometries[active.index()];
                }
                None if layout != Layout::Single => return None,
                None => {}
            }
        }
        self.view_geometry
    }

    pub(super) fn is_active_place(&self, place: PlaceId) -> bool {
        matches!(&self.state, ViewState::Directory(directory) if directory.workspace.active() == place)
    }

    pub(super) fn reset_view_geometry(&mut self) {
        self.view_geometry = None;
        self.view_geometries = [None; 4];
        self.view_geometry_layout = None;
    }
}
