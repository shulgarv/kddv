//! Temporary single-date correction triptych of a linked MPR pair (N16f).
//!
//! The temporary view reuses `MprUi`/`MprView`/`MprOrientation` for the active
//! date only: three planes around its exact current point, its own basis and
//! rotation/reset. The second date stays untouched in the pair view and is
//! never duplicated into three panes. Publication is transactional and shares
//! the pair session budget through `MprUi`'s reserved bytes.

use super::*;
use kddv_native::mpr::PlaneKind;
use kddv_native::mpr_orientation::PlaneAxes;
use kddv_native::mpr_view::{MprLayout, MprProjection, MprView};
use kddv_native::workspace::PlaceId;

pub(super) struct PairCorrection {
    pub(super) active_place: PlaceId,
    pub(super) comparison_projection: MprProjection,
    pub(super) ui: MprUi,
}

impl PairCorrection {
    pub(super) fn new(
        active_place: PlaceId,
        comparison_projection: MprProjection,
        view: MprView,
        budget_bytes: usize,
    ) -> Self {
        let ui = MprUi::from_view(view, MprLayout::Triptych, budget_bytes);
        Self {
            active_place,
            comparison_projection,
            ui,
        }
    }

    pub(super) fn point_patient(&self) -> [f64; 3] {
        self.ui.view.point_patient()
    }

    pub(super) fn active_projection(&self) -> MprProjection {
        self.ui.view.active_projection()
    }

    pub(super) fn frames(&self) -> Option<[PlaneAxes; 3]> {
        let orientation = self.ui.view.orientation()?;
        Some([
            orientation.frame(PlaneKind::Axial),
            orientation.frame(PlaneKind::Sagittal),
            orientation.frame(PlaneKind::Coronal),
        ])
    }

    pub(super) fn plane_key(&self, projection: MprProjection) -> Option<FrameKey> {
        self.ui.frame_key_for(projection)
    }

    pub(super) fn plane_keys(&self) -> [Option<FrameKey>; 3] {
        MprProjection::ALL.map(|projection| self.ui.frame_key_for(projection))
    }

    pub(super) fn pane_bytes(&self) -> Option<usize> {
        self.ui.pane_bytes()
    }
}
