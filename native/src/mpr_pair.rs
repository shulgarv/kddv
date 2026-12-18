//! Pure physical model of a linked pair of MPR dates (N16b).
//!
//! The model owns only the two physical targets, their local bases/supports
//! and the shared projection and millimetre movement. It never subtracts
//! patient coordinates of different dates: each target stays in its own stack
//! geometry and a common step is decomposed in the source basis and applied in
//! each date's own basis. Camera panning/zoom is deliberately outside this
//! module and must never be routed through the point step.

use crate::mpr::GRID_ALIGNMENT_TOLERANCE_DEG;
use crate::mpr_orientation::PlaneAxes;
use crate::mpr_view::{next_projection, MprProjection};
use crate::slice_geometry::SliceStack;
use crate::sync::{SyncController, SyncError};
use crate::workspace::PlaceId;

const AXIS_TOLERANCE: f64 = 1e-6;

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(a: [f64; 3], factor: f64) -> [f64; 3] {
    [a[0] * factor, a[1] * factor, a[2] * factor]
}

fn norm(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

fn finite3(value: [f64; 3]) -> bool {
    value.iter().all(|component| component.is_finite())
}

fn axis_tilt_deg(axis: [f64; 3]) -> f64 {
    let largest = axis
        .iter()
        .map(|component| component.abs())
        .fold(0.0_f64, f64::max)
        .clamp(0.0, 1.0);
    largest.acos().to_degrees()
}

fn dominant_patient_axis(axis: [f64; 3]) -> Option<usize> {
    let mut index = 0usize;
    for candidate in 1..3 {
        if axis[candidate].abs() > axis[index].abs() {
            index = candidate;
        }
    }
    (axis_tilt_deg(axis) <= GRID_ALIGNMENT_TOLERANCE_DEG).then_some(index)
}

fn anatomical_plane_axes(axes: &[[f64; 3]; 3]) -> ((usize, usize), (usize, usize)) {
    let px = dominant_patient_axis(axes[0]);
    let py = dominant_patient_axis(axes[1]);
    let pz = dominant_patient_axis(axes[2]);
    if pz == Some(2) {
        match (px, py) {
            (Some(0), Some(1)) => ((0, 1), (1, 0)),
            (Some(1), Some(0)) => ((1, 0), (0, 1)),
            _ => ((0, 1), (1, 0)),
        }
    } else {
        ((0, 1), (1, 0))
    }
}

fn sign_toward(axis: [f64; 3], desired: [f64; 3]) -> f64 {
    if dot(axis, desired) >= 0.0 {
        1.0
    } else {
        -1.0
    }
}

fn make_base_frame(axes: &[[f64; 3]; 3], column_axis: usize, column_target: [f64; 3]) -> PlaneAxes {
    let column = scale(
        axes[column_axis],
        sign_toward(axes[column_axis], column_target),
    );
    let row = scale(axes[2], sign_toward(axes[2], [0.0, 0.0, -1.0]));
    let normal = cross(column, row);
    PlaneAxes {
        column,
        row,
        normal,
    }
}

fn frame_is_orthonormal(frame: &PlaneAxes) -> bool {
    let unit = |axis: [f64; 3]| (norm(axis) - 1.0).abs() <= AXIS_TOLERANCE;
    let orthogonal = dot(frame.column, frame.row).abs() <= AXIS_TOLERANCE
        && dot(frame.column, frame.normal).abs() <= AXIS_TOLERANCE
        && dot(frame.row, frame.normal).abs() <= AXIS_TOLERANCE;
    let expected = cross(frame.column, frame.row);
    let right_handed =
        (0..3).all(|axis| (expected[axis] - frame.normal[axis]).abs() <= AXIS_TOLERANCE);
    unit(frame.column) && unit(frame.row) && unit(frame.normal) && orthogonal && right_handed
}

fn frames_valid(frames: &[PlaneAxes; 3]) -> bool {
    if !frames.iter().all(frame_is_orthonormal) {
        return false;
    }
    for first in 0..3 {
        for second in (first + 1)..3 {
            if dot(frames[first].normal, frames[second].normal).abs() > AXIS_TOLERANCE {
                return false;
            }
        }
    }
    true
}

fn validate_stack(stack: &SliceStack) -> bool {
    if stack.frames.len() < 2
        || !finite3(stack.origin)
        || !finite3(stack.axis_column)
        || !finite3(stack.axis_row)
        || !finite3(stack.normal)
    {
        return false;
    }
    let axes = [stack.axis_column, stack.axis_row, stack.normal];
    if axes
        .iter()
        .any(|axis| (norm(*axis) - 1.0).abs() > AXIS_TOLERANCE)
    {
        return false;
    }
    if dot(axes[0], axes[1]).abs() > AXIS_TOLERANCE
        || dot(axes[0], axes[2]).abs() > AXIS_TOLERANCE
        || dot(axes[1], axes[2]).abs() > AXIS_TOLERANCE
    {
        return false;
    }
    let expected = cross(axes[0], axes[1]);
    (0..3).all(|axis| (expected[axis] - axes[2][axis]).abs() <= AXIS_TOLERANCE)
}

/// Base plane frames of a stack for Axial, Sagittal and Coronal, matching the
/// MPR volume layout and the sampled reconstruction layout from stack axes.
fn base_frames(stack: &SliceStack) -> Option<[PlaneAxes; 3]> {
    let axes = [stack.axis_column, stack.axis_row, stack.normal];
    if !validate_stack(stack) {
        return None;
    }
    let axial = PlaneAxes {
        column: stack.axis_column,
        row: stack.axis_row,
        normal: stack.normal,
    };
    let ((_, sagittal_column), (_, coronal_column)) = anatomical_plane_axes(&axes);
    let frames = [
        axial,
        make_base_frame(&axes, sagittal_column, [0.0, 1.0, 0.0]),
        make_base_frame(&axes, coronal_column, [1.0, 0.0, 0.0]),
    ];
    frames_valid(&frames).then_some(frames)
}

fn local_to_patient(stack: &SliceStack, local_mm: [f64; 3]) -> [f64; 3] {
    let mut point = stack.origin;
    for axis in 0..3 {
        point[axis] += stack.axis_column[axis] * local_mm[0]
            + stack.axis_row[axis] * local_mm[1]
            + stack.normal[axis] * local_mm[2];
    }
    point
}

fn patient_to_local(stack: &SliceStack, patient_mm: [f64; 3]) -> [f64; 3] {
    let delta = add(patient_mm, scale(stack.origin, -1.0));
    [
        dot(delta, stack.axis_column),
        dot(delta, stack.axis_row),
        dot(delta, stack.normal),
    ]
}

/// Why a pair model cannot be built or updated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairError {
    /// The linked group must contain exactly two filled places.
    GroupSize,
    DuplicatePlace,
    UnknownPlace,
    NonFinite,
    InvalidGeometry,
    InvalidBasis,
    Sync(SyncError),
}

impl PairError {
    pub fn message(self) -> &'static str {
        match self {
            Self::GroupSize => "Для парного MPR нужны ровно два связанных места.",
            Self::DuplicatePlace => "Место указано в паре больше одного раза.",
            Self::UnknownPlace => "Место не входит в пару.",
            Self::NonFinite => "Нечисловые координаты, шаг или базис пары.",
            Self::InvalidGeometry => "Серия пары не подходит для геометрии MPR.",
            Self::InvalidBasis => "Базис пары не ортонормирован.",
            Self::Sync(error) => error.message(),
        }
    }
}

/// One place of the pair: the exact N15 physical target with corrections in
/// that date's stack-local `[u, v, depth]` millimetres (never a rounded frame
/// or voxel centre).
#[derive(Clone, Debug, PartialEq)]
pub struct PairPlaceInput {
    pub place: PlaceId,
    pub stack: SliceStack,
    /// Exact target relative to the stack origin along `[column, row, normal]`.
    pub target_local_mm: [f64; 3],
}

impl PairPlaceInput {
    pub fn new(place: PlaceId, stack: SliceStack, target_local_mm: [f64; 3]) -> Self {
        Self {
            place,
            stack,
            target_local_mm,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct PairMember {
    place: PlaceId,
    stack: SliceStack,
    point_patient_mm: [f64; 3],
    support_patient_mm: [f64; 3],
    frames: [PlaneAxes; 3],
}

impl PairMember {
    fn from_input(input: PairPlaceInput) -> Result<Self, PairError> {
        if !finite3(input.target_local_mm) {
            return Err(PairError::NonFinite);
        }
        let frames = base_frames(&input.stack).ok_or(PairError::InvalidGeometry)?;
        let point = local_to_patient(&input.stack, input.target_local_mm);
        if !finite3(point) {
            return Err(PairError::NonFinite);
        }
        Ok(Self {
            place: input.place,
            stack: input.stack,
            point_patient_mm: point,
            support_patient_mm: point,
            frames,
        })
    }

    fn point_local(&self) -> [f64; 3] {
        patient_to_local(&self.stack, self.point_patient_mm)
    }

    fn support_local(&self) -> [f64; 3] {
        patient_to_local(&self.stack, self.support_patient_mm)
    }

    fn basis(&self, projection: MprProjection) -> PlaneAxes {
        self.frames[projection.index()]
    }
}

/// Library-only physical model of a pair of MPR dates. Shared state is the
/// projection and the accumulated local movement in millimetres; every place
/// keeps its exact point, basis and support. No camera state is stored here.
#[derive(Clone, Debug, PartialEq)]
pub struct PairMpr {
    projection: MprProjection,
    leader: PlaceId,
    places: [PairMember; 2],
    movement_mm: [f64; 3],
}

impl PairMpr {
    /// Build a pair from exactly two physical N15 targets with corrections.
    /// Targets are stack-local millimetres; no rounded frame centres are used.
    pub fn new(
        leader: PlaceId,
        mut inputs: [PairPlaceInput; 2],
        projection: MprProjection,
    ) -> Result<Self, PairError> {
        if inputs[0].place == inputs[1].place {
            return Err(PairError::DuplicatePlace);
        }
        if inputs[0].place > inputs[1].place {
            inputs.swap(0, 1);
        }
        if leader != inputs[0].place && leader != inputs[1].place {
            return Err(PairError::UnknownPlace);
        }
        let [first, second] = inputs;
        Ok(Self {
            projection,
            leader,
            places: [
                PairMember::from_input(first)?,
                PairMember::from_input(second)?,
            ],
            movement_mm: [0.0; 3],
        })
    }

    /// Build a pair from an N15 linked group of exactly two places, taking the
    /// exact `SyncController::plan()` targets with the group offset and every
    /// per-place correction already applied.
    pub fn from_sync(sync: &SyncController, projection: MprProjection) -> Result<Self, PairError> {
        let members: Vec<_> = sync.members().collect();
        if members.len() != 2 {
            return Err(PairError::GroupSize);
        }
        let plan = sync.plan().map_err(PairError::Sync)?;
        let first = members[0];
        let second = members[1];
        let first_target = plan
            .target(first.place())
            .ok_or(PairError::UnknownPlace)?
            .target_mm;
        let second_target = plan
            .target(second.place())
            .ok_or(PairError::UnknownPlace)?
            .target_mm;
        let inputs = [
            PairPlaceInput::new(first.place(), first.stack().clone(), first_target),
            PairPlaceInput::new(second.place(), second.stack().clone(), second_target),
        ];
        Self::new(sync.leader(), inputs, projection)
    }

    pub fn projection(&self) -> MprProjection {
        self.projection
    }

    pub fn leader(&self) -> PlaceId {
        self.leader
    }

    pub fn places(&self) -> [PlaceId; 2] {
        [self.places[0].place, self.places[1].place]
    }

    fn index_of(&self, place: PlaceId) -> Result<usize, PairError> {
        self.places
            .iter()
            .position(|member| member.place == place)
            .ok_or(PairError::UnknownPlace)
    }

    fn member(&self, place: PlaceId) -> Result<&PairMember, PairError> {
        self.index_of(place).map(|index| &self.places[index])
    }

    /// Exact current physical target in patient LPS. Dates are kept separate;
    /// this value is never subtracted from the other date's point.
    pub fn point_patient(&self, place: PlaceId) -> Option<[f64; 3]> {
        self.member(place)
            .ok()
            .map(|member| member.point_patient_mm)
    }

    /// Exact current target in the place's own stack coordinates `[u, v, depth]`.
    pub fn point_local(&self, place: PlaceId) -> Option<[f64; 3]> {
        self.member(place).ok().map(PairMember::point_local)
    }

    /// Reference point ("опора") in patient LPS from which the current shared
    /// movement is applied. It is materialised on every correction and on
    /// projection/leader changes so the traversed path is never replayed.
    pub fn support_patient(&self, place: PlaceId) -> Option<[f64; 3]> {
        self.member(place)
            .ok()
            .map(|member| member.support_patient_mm)
    }

    pub fn support_local(&self, place: PlaceId) -> Option<[f64; 3]> {
        self.member(place).ok().map(PairMember::support_local)
    }

    /// Current plane basis of the place for the shared projection.
    pub fn basis(&self, place: PlaceId) -> Option<PlaneAxes> {
        self.member(place)
            .ok()
            .map(|member| member.basis(self.projection))
    }

    /// Full Axial/Sagittal/Coronal frame triad of the place.
    pub fn frames(&self, place: PlaceId) -> Option<[PlaneAxes; 3]> {
        self.member(place).ok().map(|member| member.frames)
    }

    /// Shared accumulated movement in millimetres, as local components along
    /// the current projection basis from each place's support.
    pub fn movement_mm(&self) -> [f64; 3] {
        self.movement_mm
    }

    fn rebase(&mut self) {
        for member in &mut self.places {
            member.support_patient_mm = member.point_patient_mm;
        }
        self.movement_mm = [0.0; 3];
    }

    /// Change the shared projection without moving or rounding either target.
    /// The accumulated path is folded into each support first, so the new
    /// bases apply only to subsequent steps.
    pub fn set_projection(&mut self, projection: MprProjection) -> bool {
        if self.projection == projection {
            return false;
        }
        self.rebase();
        self.projection = projection;
        true
    }

    /// Cycle the shared projection in `Tab` order.
    pub fn cycle_projection(&mut self) -> MprProjection {
        let next = next_projection(self.projection);
        self.set_projection(next);
        next
    }

    /// Change the leader without moving or rounding either target.
    pub fn set_leader(&mut self, place: PlaceId) -> Result<bool, PairError> {
        if self.leader == place {
            return if self.index_of(place).is_ok() {
                Ok(false)
            } else {
                Err(PairError::UnknownPlace)
            };
        }
        self.index_of(place)?;
        self.rebase();
        self.leader = place;
        Ok(true)
    }

    /// Apply a physical step in patient millimetres originating from `place`
    /// (normally the leader or active covering place). The step is decomposed
    /// into local components along that place's current basis and re-applied
    /// in each date's own basis. Other dates' patient coordinates are never
    /// subtracted.
    pub fn step_from(
        &mut self,
        place: PlaceId,
        step_patient_mm: [f64; 3],
    ) -> Result<(), PairError> {
        if !finite3(step_patient_mm) {
            return Err(PairError::NonFinite);
        }
        let source = self.index_of(place)?;
        let source_basis = self.places[source].basis(self.projection);
        let local = [
            dot(step_patient_mm, source_basis.column),
            dot(step_patient_mm, source_basis.row),
            dot(step_patient_mm, source_basis.normal),
        ];
        let next_movement = add(self.movement_mm, local);
        if !finite3(next_movement) {
            return Err(PairError::NonFinite);
        }
        let mut updated = [[0.0; 3]; 2];
        for (index, member) in self.places.iter().enumerate() {
            let basis = member.basis(self.projection);
            let delta = [
                basis.column[0] * next_movement[0]
                    + basis.row[0] * next_movement[1]
                    + basis.normal[0] * next_movement[2],
                basis.column[1] * next_movement[0]
                    + basis.row[1] * next_movement[1]
                    + basis.normal[1] * next_movement[2],
                basis.column[2] * next_movement[0]
                    + basis.row[2] * next_movement[1]
                    + basis.normal[2] * next_movement[2],
            ];
            let point = add(member.support_patient_mm, delta);
            if !finite3(point) {
                return Err(PairError::NonFinite);
            }
            updated[index] = point;
        }
        for (index, member) in self.places.iter_mut().enumerate() {
            member.point_patient_mm = updated[index];
        }
        self.movement_mm = next_movement;
        Ok(())
    }

    /// Correct one place by a displacement in its own stack-local
    /// `[u, v, depth]` millimetres, like the N15 correction. The current points
    /// of both places are first materialised into their supports; the
    /// correction becomes the corrected place's new support, and the other
    /// date stays in place. The traversed path is not re-applied afterwards.
    pub fn correct_local(
        &mut self,
        place: PlaceId,
        delta_local_mm: [f64; 3],
    ) -> Result<(), PairError> {
        if !finite3(delta_local_mm) {
            return Err(PairError::NonFinite);
        }
        let index = self.index_of(place)?;
        self.rebase();
        let delta = {
            let stack = &self.places[index].stack;
            [
                stack.axis_column[0] * delta_local_mm[0]
                    + stack.axis_row[0] * delta_local_mm[1]
                    + stack.normal[0] * delta_local_mm[2],
                stack.axis_column[1] * delta_local_mm[0]
                    + stack.axis_row[1] * delta_local_mm[1]
                    + stack.normal[1] * delta_local_mm[2],
                stack.axis_column[2] * delta_local_mm[0]
                    + stack.axis_row[2] * delta_local_mm[1]
                    + stack.normal[2] * delta_local_mm[2],
            ]
        };
        let next = add(self.places[index].point_patient_mm, delta);
        if !finite3(next) {
            return Err(PairError::NonFinite);
        }
        self.places[index].point_patient_mm = next;
        self.places[index].support_patient_mm = next;
        Ok(())
    }

    /// Correct one place by a displacement along its current projection
    /// basis axes `[column, row, normal]` in millimetres. The correction is
    /// converted through the place's own stack axes, so only this date moves
    /// and the other date stays exactly in place.
    pub fn correct_basis(
        &mut self,
        place: PlaceId,
        delta_basis_mm: [f64; 3],
    ) -> Result<(), PairError> {
        if !finite3(delta_basis_mm) {
            return Err(PairError::NonFinite);
        }
        let index = self.index_of(place)?;
        let basis = self.places[index].basis(self.projection);
        let source = &self.places[index].stack;
        let delta_patient = [
            basis.column[0] * delta_basis_mm[0]
                + basis.row[0] * delta_basis_mm[1]
                + basis.normal[0] * delta_basis_mm[2],
            basis.column[1] * delta_basis_mm[0]
                + basis.row[1] * delta_basis_mm[1]
                + basis.normal[1] * delta_basis_mm[2],
            basis.column[2] * delta_basis_mm[0]
                + basis.row[2] * delta_basis_mm[1]
                + basis.normal[2] * delta_basis_mm[2],
        ];
        if !finite3(delta_patient) {
            return Err(PairError::NonFinite);
        }
        let delta_local = [
            dot(delta_patient, source.axis_column),
            dot(delta_patient, source.axis_row),
            dot(delta_patient, source.normal),
        ];
        self.correct_local(place, delta_local)
    }

    /// Set one place's exact physical target without moving the other date.
    /// The support is redefined at the accepted point and the passed path is
    /// not re-applied.
    pub fn set_point_patient(
        &mut self,
        place: PlaceId,
        point_patient_mm: [f64; 3],
    ) -> Result<(), PairError> {
        if !finite3(point_patient_mm) {
            return Err(PairError::NonFinite);
        }
        let index = self.index_of(place)?;
        self.rebase();
        self.places[index].point_patient_mm = point_patient_mm;
        self.places[index].support_patient_mm = point_patient_mm;
        Ok(())
    }

    /// Accept another Axial/Sagittal/Coronal frame triad for one place (for
    /// example after correcting its orientation). Points stay exactly where
    /// they are and the old path is not replayed in the new basis.
    pub fn set_frames(&mut self, place: PlaceId, frames: [PlaneAxes; 3]) -> Result<(), PairError> {
        if !frames_valid(&frames) {
            return Err(PairError::InvalidBasis);
        }
        let index = self.index_of(place)?;
        self.rebase();
        self.places[index].frames = frames;
        Ok(())
    }
}
