//! Validate geometry and build single or paired volumes within the memory budget.

use super::*;

/// Synchronously validate that a series can be built into an MPR volume
/// (geometry and lower-bound plan) without reading frames or allocating a
/// volume. Used by the 2D slab entry to refuse unsupported source geometry
/// before the view changes.
pub fn validate_mpr_series(series: &Series) -> Result<(), MprLoadError> {
    prepare_build(series).map(|_| ())
}

/// Build one dense volume without publishing anything. `None` means
/// cancellation between frames or before publication.
enum BuildGeometry {
    Regular(VolumeGeometry),
    Sampled(SampledGeometry),
}

struct PreparedBuild {
    geometry: BuildGeometry,
    dimensions: [usize; 3],
    plan: VolumePlan,
}

/// Validate geometry and calculate the lower-bound plan without comparing it
/// with a budget yet; the pair planner checks both dates together.
fn prepare_build(series: &Series) -> Result<PreparedBuild, MprLoadError> {
    let stack = SliceStack::from_series(series)?;
    let geometry = match stack.class {
        SliceStackClass::OrthogonalGrid => {
            BuildGeometry::Regular(VolumeGeometry::from_series(series)?)
        }
        SliceStackClass::RegularLateralShift | SliceStackClass::ParallelVariable => {
            BuildGeometry::Sampled(SampledGeometry::from_stack(stack)?)
        }
    };
    let (dimensions, plan) = match &geometry {
        BuildGeometry::Regular(geometry) => {
            (geometry.dimensions, plan_volume(geometry, usize::MAX)?)
        }
        BuildGeometry::Sampled(sampled) => (
            sampled.source_dimensions(),
            plan_sampled_volume(sampled, usize::MAX)?,
        ),
    };
    Ok(PreparedBuild {
        geometry,
        dimensions,
        plan,
    })
}

pub(super) fn build_volume(
    request: &MprRequest,
    reader: &(dyn Fn(&FrameRef, &CancelFlag) -> Result<Image, LoadError> + Send + Sync),
    progress: &MprProgress,
    wake: &(dyn Fn() + Send + Sync),
    cancel: &CancelFlag,
) -> Option<Result<Arc<MprVolume>, MprLoadError>> {
    let prepared = match prepare_build(&request.series) {
        Ok(prepared) => prepared,
        Err(error) => return Some(Err(error)),
    };
    if prepared.plan.min_peak_bytes > request.budget_bytes {
        return Some(Err(MprLoadError::BudgetExceeded {
            stage: BudgetStage::Planning,
            required_bytes: prepared.plan.min_peak_bytes,
            budget_bytes: request.budget_bytes,
        }));
    }
    if cancel.is_cancelled() {
        return None;
    }
    let working_peak_bytes = prepared
        .plan
        .temporary_bytes
        .max(prepared.plan.plane_peak_bytes);
    let mut on_slice = |done: usize| {
        while !cancel.is_cancelled() {
            let until = *request.defer_until.lock().expect("warmup deadline");
            if !until.is_some_and(|deadline| deadline > std::time::Instant::now()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        if progress.advance(request.key, request.request_id, done) {
            wake();
        }
    };
    build_prepared_volume(
        prepared,
        &request.series,
        request.budget_bytes,
        0,
        working_peak_bytes,
        &mut on_slice,
        reader,
        cancel,
    )
}

/// Build both linked volumes sequentially in one worker. The first finished
/// volume is held only while the second is built; geometry, planning and
/// budget failures publish no half-pair and name the failing place.
pub(super) fn build_pair(
    request: &PairMprRequest,
    reader: &(dyn Fn(&FrameRef, &CancelFlag) -> Result<Image, LoadError> + Send + Sync),
    progress: &MprProgress,
    wake: &(dyn Fn() + Send + Sync),
    cancel: &CancelFlag,
) -> Option<Result<[Arc<MprVolume>; 2], PairMprError>> {
    let place = |side: usize| request.places[side].place;
    let prepared0 = match prepare_build(&request.places[0].series) {
        Ok(prepared) => prepared,
        Err(error) => {
            return Some(Err(PairMprError {
                place: place(0),
                error,
            }))
        }
    };
    let prepared1 = match prepare_build(&request.places[1].series) {
        Ok(prepared) => prepared,
        Err(error) => {
            return Some(Err(PairMprError {
                place: place(1),
                error,
            }))
        }
    };
    let inputs = PairBudgetInputs {
        budget_bytes: request.budget_bytes,
        occupied_bytes: request.occupied_bytes,
        volume_bytes: [
            prepared0.plan.min_volume_bytes,
            prepared1.plan.min_volume_bytes,
        ],
        temporary_bytes: [
            prepared0.plan.temporary_bytes,
            prepared1.plan.temporary_bytes,
        ],
        plane_pixels: [prepared0.plan.plane_pixels, prepared1.plan.plane_pixels],
        retained_panel_bytes: request.retained_panel_bytes,
    };
    let plan = match evaluate_pair_budget(&inputs) {
        Ok(plan) => plan,
        Err(failure) => {
            return Some(Err(PairMprError {
                place: place(failure.side()),
                error: failure.error(),
            }))
        }
    };
    if cancel.is_cancelled() {
        return None;
    }
    let available = plan.available_bytes;
    let working_peak_bytes = plan.working_peak_bytes;
    let second_minimum = prepared1.plan.min_volume_bytes;
    let mut done = [0usize; 2];
    let first = {
        let mut on_slice = |done_side: usize| {
            done[0] = done_side;
            if progress.advance_pair(&request.address, done) {
                wake();
            }
        };
        build_prepared_volume(
            prepared0,
            &request.places[0].series,
            available,
            second_minimum,
            working_peak_bytes,
            &mut on_slice,
            reader,
            cancel,
        )
    };
    let first = match first {
        None => return None,
        Some(Err(error)) => {
            return Some(Err(PairMprError {
                place: place(0),
                error,
            }))
        }
        Some(Ok(volume)) => volume,
    };
    if cancel.is_cancelled() {
        return None;
    }
    let external_reserve = first.bytes_used();
    let second = {
        let mut on_slice = |done_side: usize| {
            done[1] = done_side;
            if progress.advance_pair(&request.address, done) {
                wake();
            }
        };
        build_prepared_volume(
            prepared1,
            &request.places[1].series,
            available,
            external_reserve,
            working_peak_bytes,
            &mut on_slice,
            reader,
            cancel,
        )
    };
    let second = match second {
        None => return None,
        Some(Err(error)) => {
            return Some(Err(PairMprError {
                place: place(1),
                error,
            }))
        }
        Some(Ok(volume)) => volume,
    };
    if cancel.is_cancelled() {
        return None;
    }
    Some(Ok([first, second]))
}

#[allow(clippy::too_many_arguments)]
fn build_prepared_volume(
    prepared: PreparedBuild,
    series: &Series,
    budget_bytes: usize,
    external_reserve_bytes: usize,
    working_peak_bytes: usize,
    on_slice: &mut dyn FnMut(usize),
    reader: &(dyn Fn(&FrameRef, &CancelFlag) -> Result<Image, LoadError> + Send + Sync),
    cancel: &CancelFlag,
) -> Option<Result<Arc<MprVolume>, MprLoadError>> {
    let PreparedBuild {
        geometry,
        dimensions,
        plan,
    } = prepared;
    if cancel.is_cancelled() {
        return None;
    }
    let mut store = match HuStoreBuilder::new(dimensions) {
        Ok(store) => store,
        Err(HuStoreError::AllocationFailed) => return Some(Err(MprLoadError::AllocationFailed)),
        Err(HuStoreError::Geometry) => return Some(Err(MprLoadError::FrameGeometry)),
    };
    if cancel.is_cancelled() {
        return None;
    }
    let [columns, rows, slices] = dimensions;
    let temporary_bytes = plan.temporary_bytes;
    // Reserve the worst-case (all f64) store before allowing read-ahead.
    // Each rendezvous lane holds at most one frame, in addition to the
    // consumer's workspace. Tight budgets retain the streaming path.
    let lanes = decode_lanes(
        plan,
        budget_bytes,
        external_reserve_bytes,
        working_peak_bytes,
    );
    let decode = |frame: &FrameRef| {
        let image = reader(frame, cancel)?;
        let format = classify_frame(image.hu());
        Ok::<_, LoadError>((image, format))
    };
    std::thread::scope(|scope| {
        let mut streams = Vec::new();
        for lane in 0..lanes {
            let (tx, rx) = std::sync::mpsc::sync_channel(0);
            let decode = &decode;
            let spawned = std::thread::Builder::new().spawn_scoped(scope, move || {
                for frame in series.frames.iter().skip(lane).step_by(lanes) {
                    if cancel.is_cancelled() || tx.send(decode(frame)).is_err() {
                        break;
                    }
                }
            });
            streams.push(spawned.ok().map(|_| rx));
        }
        // Receivers are dropped before the scope joins, even on early return.
        for (index, frame) in series.frames.iter().enumerate() {
            if cancel.is_cancelled() {
                return None;
            }
            let pre_read = match store
                .bytes_used()
                .checked_add(external_reserve_bytes)
                .and_then(|bytes| bytes.checked_add(temporary_bytes))
            {
                Some(bytes) => bytes,
                None => return Some(Err(MprLoadError::Overflow)),
            };
            if pre_read > budget_bytes {
                return Some(Err(MprLoadError::BudgetExceeded {
                    stage: BudgetStage::BeforeRead {
                        slice: index + 1,
                        slices,
                    },
                    required_bytes: pre_read,
                    budget_bytes,
                }));
            }
            let decoded = match streams.get(index % lanes.max(1)).and_then(Option::as_ref) {
                Some(rx) => rx.recv().ok()?,
                None => decode(frame),
            };
            let (image, format) = match decoded {
                Ok(image) => image,
                Err(error) => return Some(Err(MprLoadError::Frame(error))),
            };
            if cancel.is_cancelled() {
                return None;
            }
            if image.columns() != columns
                || image.rows() != rows
                || image.hu().len() != plan.frame_pixels
                || (image.pixel_spacing()[0] - frame.pixel_spacing[0]).abs() > 1e-4
                || (image.pixel_spacing()[1] - frame.pixel_spacing[1]).abs() > 1e-4
            {
                return Some(Err(MprLoadError::FrameGeometry));
            }
            let frame_storage_bytes = match format.encoded_bytes(image.hu().len()) {
                Some(bytes) => bytes,
                None => return Some(Err(MprLoadError::Overflow)),
            };
            let allocation_peak = match store
                .bytes_used()
                .checked_add(frame_storage_bytes)
                .and_then(|bytes| bytes.checked_add(external_reserve_bytes))
                .and_then(|bytes| bytes.checked_add(working_peak_bytes))
            {
                Some(bytes) => bytes,
                None => return Some(Err(MprLoadError::Overflow)),
            };
            if allocation_peak > budget_bytes {
                return Some(Err(MprLoadError::BudgetExceeded {
                    stage: BudgetStage::Allocation {
                        slice: index + 1,
                        slices,
                    },
                    required_bytes: allocation_peak,
                    budget_bytes,
                }));
            }
            match store.push_classified(image.hu(), format) {
                Ok(pushed) => debug_assert_eq!(pushed, format),
                Err(HuStoreError::AllocationFailed) => {
                    return Some(Err(MprLoadError::AllocationFailed))
                }
                Err(HuStoreError::Geometry) => return Some(Err(MprLoadError::FrameGeometry)),
            }
            on_slice(index + 1);
        }
        if cancel.is_cancelled() {
            return None;
        }
        if store.frame_count() != slices {
            return Some(Err(MprLoadError::FrameGeometry));
        }
        let finished = store.finish();
        let volume = match geometry {
            BuildGeometry::Regular(geometry) => MprVolume::from_store(geometry, finished),
            BuildGeometry::Sampled(sampled) => MprVolume::from_sampled_store(sampled, finished),
        };
        let Some(volume) = volume else {
            return Some(Err(MprLoadError::FrameGeometry));
        };
        Some(Ok(Arc::new(volume)))
    })
}

pub(super) fn decode_lanes(
    plan: VolumePlan,
    budget: usize,
    reserve: usize,
    working: usize,
) -> usize {
    if plan.voxels < 1024 * 1024 {
        return 0;
    }
    let base = plan
        .voxels
        .saturating_mul(8)
        .saturating_add(plan.metadata_bytes)
        .saturating_add(reserve)
        .saturating_add(working);
    let affordable = budget.saturating_sub(base) / plan.temporary_bytes;
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    match affordable.min(cores.saturating_sub(1)).min(4) {
        0 | 1 => 0,
        n => n,
    }
}
