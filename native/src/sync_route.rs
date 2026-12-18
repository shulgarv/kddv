//! Transient routing state for linked 2D places and the compact link status.
//!
//! The workspace owns the link group and its per-place correction. This module
//! keeps only the temporary menu, its keyboard focus, the optional correction
//! latch for the mouse path and the caption built from the visible group. It
//! has no egui dependency so real-event tests and pure unit tests share it.

use crate::workspace::{PlaceId, Workspace};

/// Actions offered by the temporary link menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncMenuAction {
    SetAnchors,
    ConfirmTilt,
    Disconnect,
    Correction,
    Cancel,
}

impl SyncMenuAction {
    pub fn label(self, replace: bool) -> &'static str {
        match self {
            Self::ConfirmTilt => "Связать приблизительно",
            Self::SetAnchors if replace => "Заменить ориентиры",
            Self::SetAnchors => "Задать ориентиры",
            Self::Disconnect => "Разъединить",
            Self::Correction => "Поправка активного места",
            Self::Cancel => "Отмена",
        }
    }
}

/// What the temporary link menu knows while open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncMenuState {
    open: bool,
    linked: bool,
    actions: Vec<SyncMenuAction>,
    focus: usize,
    error: Option<&'static str>,
    warning: Option<String>,
}

impl Default for SyncMenuState {
    fn default() -> Self {
        Self {
            open: false,
            linked: false,
            actions: Vec::new(),
            warning: None,
            focus: 0,
            error: None,
        }
    }
}

impl SyncMenuState {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn linked(&self) -> bool {
        self.linked
    }

    pub fn actions(&self) -> &[SyncMenuAction] {
        &self.actions
    }

    pub fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }

    pub fn focus_index(&self) -> usize {
        self.focus
    }

    pub fn focus(&self) -> Option<SyncMenuAction> {
        self.actions.get(self.focus).copied()
    }

    pub fn error(&self) -> Option<&'static str> {
        self.error
    }

    pub fn set_error(&mut self, error: Option<&'static str>) {
        self.error = error;
    }

    pub fn clear_error(&mut self) {
        self.error = None;
    }

    fn move_focus(&mut self, delta: i32) {
        if self.actions.is_empty() {
            return;
        }
        let len = self.actions.len() as i64;
        self.focus = (self.focus as i64 + i64::from(delta)).rem_euclid(len) as usize;
    }

    fn close(&mut self) {
        self.open = false;
        self.actions.clear();
        self.warning = None;
        self.focus = 0;
        self.error = None;
    }
}

/// One member of the valid link group with its correction vector.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinkMemberStatus {
    pub place: PlaceId,
    pub correction_mm: [f64; 3],
    pub is_leader: bool,
}

/// Compact description of who is linked and which places carry a correction.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkStatus {
    pub approximate: bool,
    pub linked: bool,
    pub members: Vec<LinkMemberStatus>,
}

fn corrected(correction: [f64; 3]) -> bool {
    correction.iter().any(|value| value.abs() > 1e-9)
}

impl LinkStatus {
    pub fn from_workspace(workspace: &Workspace) -> Self {
        if !workspace.has_sync() {
            return Self {
                approximate: false,
                linked: false,
                members: Vec::new(),
            };
        }
        let Some(controller) = workspace.sync_controller() else {
            return Self {
                approximate: false,
                linked: false,
                members: Vec::new(),
            };
        };
        let leader = controller.leader();
        let mut members: Vec<LinkMemberStatus> = controller
            .members()
            .map(|member| LinkMemberStatus {
                place: member.place(),
                correction_mm: controller.correction_mm(member.place()).unwrap_or([0.0; 3]),
                is_leader: member.place() == leader,
            })
            .collect();
        members.sort_by_key(|member| member.place);
        Self {
            approximate: controller.is_approximate(),
            linked: !members.is_empty(),
            members,
        }
    }

    pub fn caption(&self) -> String {
        if !self.linked {
            return "Связь: нет".to_string();
        }
        let places: Vec<String> = self
            .members
            .iter()
            .map(|member| member.place.number().to_string())
            .collect();
        let corrections: Vec<String> = self
            .members
            .iter()
            .filter(|member| corrected(member.correction_mm))
            .map(|member| member.place.number().to_string())
            .collect();
        let label = if self.approximate {
            "Приблизительная связь"
        } else {
            "Связь"
        };
        let mut text = format!("{label}: {}", places.join(","));
        if !corrections.is_empty() {
            text.push_str(&format!(" · поправка: {}", corrections.join(",")));
        }
        text
    }

    pub fn is_corrected(&self, place: PlaceId) -> bool {
        self.members
            .iter()
            .any(|member| member.place == place && corrected(member.correction_mm))
    }

    pub fn correction_detail(&self, place: PlaceId) -> Option<String> {
        let member = self
            .members
            .iter()
            .find(|member| member.place == place && corrected(member.correction_mm))?;
        let depth = member.correction_mm[2];
        let shift = member.correction_mm[0].hypot(member.correction_mm[1]);
        Some(format!("Δглубина {:+.2} мм · сдвиг {:.2} мм", depth, shift))
    }
}

/// Transient route state beside the workspace: link menu and the menu-driven
/// correction latch (the Alt path stays stateless by comparison).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncRoute {
    menu: SyncMenuState,
    correction_latched: Option<PlaceId>,
}

impl SyncRoute {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.menu.close();
        self.correction_latched = None;
    }

    pub fn menu(&self) -> &SyncMenuState {
        &self.menu
    }

    pub fn menu_is_open(&self) -> bool {
        self.menu.open
    }

    /// Open the temporary menu with actions valid for the current workspace.
    pub fn open_menu(&mut self, workspace: &Workspace) -> bool {
        if self.menu.open || workspace.layout() == crate::workspace::Layout::Single {
            return false;
        }
        let active = workspace.active();
        let linked = workspace.has_sync();
        let warning = crate::sync_setup::SyncSetupDraft::preview_tilt(workspace)
            .ok().flatten().map(|angle| format!("Макс. угол между осями: {angle:.3}°.\nВдали от ориентира уровни могут расходиться."));
        let mut actions = vec![if warning.is_some() {
            SyncMenuAction::ConfirmTilt
        } else {
            SyncMenuAction::SetAnchors
        }];
        if linked {
            actions.push(SyncMenuAction::Disconnect);
            if workspace.sync_is_member(active) {
                actions.push(SyncMenuAction::Correction);
            }
        }
        actions.push(SyncMenuAction::Cancel);
        self.menu = SyncMenuState {
            open: true,
            warning,
            linked,
            actions,
            focus: 0,
            error: None,
        };
        true
    }

    pub fn close_menu(&mut self) {
        self.menu.close();
    }

    pub fn menu_move(&mut self, delta: i32) -> bool {
        if !self.menu.open || delta == 0 {
            return false;
        }
        self.menu.move_focus(delta);
        true
    }

    /// Activate the focused menu row. The caller closes the menu on success
    /// and keeps it open with an error when starting anchor setup fails.
    pub fn menu_confirm(&self) -> Option<SyncMenuAction> {
        if !self.menu.open {
            return None;
        }
        self.menu.focus()
    }

    pub fn menu_set_error(&mut self, message: &'static str) {
        self.menu.set_error(Some(message));
    }

    pub fn menu_clear_error(&mut self) {
        self.menu.clear_error();
    }

    /// Enter the mouse correction mode for one linked active place.
    pub fn latch_correction(&mut self, place: PlaceId) {
        self.correction_latched = Some(place);
    }

    pub fn clear_correction(&mut self) {
        self.correction_latched = None;
    }

    pub fn correction_latched(&self) -> Option<PlaceId> {
        self.correction_latched
    }

    pub fn correction_active(&self, active: PlaceId, alt_held: bool) -> bool {
        alt_held || self.correction_latched == Some(active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::series::{Catalog, FrameRef, Series};
    use crate::workspace::Layout;
    use std::path::PathBuf;

    fn catalog() -> Catalog {
        Catalog {
            series: vec![Series {
                study_instance_uid: "study.1".into(),
                series_instance_uid: "series.1".into(),
                frames: vec![FrameRef::file(PathBuf::from("a.dcm"), "a", 0.0)],
                ..Series::default()
            }],
            skipped: 0,
            sources_total: 1,
            sources_failed: 0,
        }
    }

    #[test]
    fn n15f_menu_actions_focus_and_latch_reset_are_pure() {
        let mut workspace = Workspace::new(1, catalog());
        let mut route = SyncRoute::new();
        assert!(!route.open_menu(&workspace));
        assert!(workspace.set_layout(Layout::Pair));
        assert!(route.open_menu(&workspace));
        assert!(!route.open_menu(&workspace));
        assert_eq!(
            route.menu().actions(),
            &[SyncMenuAction::SetAnchors, SyncMenuAction::Cancel]
        );
        assert_eq!(route.menu_confirm(), Some(SyncMenuAction::SetAnchors));
        assert!(route.menu_move(1));
        assert_eq!(route.menu_confirm(), Some(SyncMenuAction::Cancel));
        assert!(route.menu_move(1));
        assert_eq!(route.menu_confirm(), Some(SyncMenuAction::SetAnchors));
        route.menu_set_error("ошибка");
        assert_eq!(route.menu().error(), Some("ошибка"));
        route.latch_correction(PlaceId::TWO);
        assert!(route.correction_active(PlaceId::TWO, false));
        assert!(!route.correction_active(PlaceId::ONE, false));
        route.reset();
        assert!(!route.menu_is_open());
        assert!(!route.correction_active(PlaceId::TWO, false));
        assert_eq!(
            LinkStatus::from_workspace(&workspace).caption(),
            "Связь: нет"
        );
    }
}
