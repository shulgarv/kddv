//! Shared UI driver for synthetic linked views.
use super::common::{close, directory_app_with_series, ms, press, release_key};
use crate::{egui, Camera, KddvApp, ViewState};
use kddv_native::decode::{DecodeFailure, RequestAddress, WorkerResponse};
use kddv_native::dicom::LoadError;
use kddv_native::series::Catalog;
use kddv_native::workspace::{Layout, PlaceId, Workspace};

pub(super) fn setup_app(
    catalog: &Catalog,
    places: &[PlaceId],
    layout: Layout,
    active: PlaceId,
    initial_slices: impl AsRef<[usize]>,
) -> KddvApp {
    let mut app = directory_app_with_series(&[1]);
    let mut workspace = Workspace::new(app.generation, catalog.clone());
    if layout != Layout::Single {
        assert!(workspace.set_layout(layout));
    }
    for &place in places {
        let series_index = place.index();
        assert!(workspace.assign_series(place, series_index));
        let slice = initial_slices.as_ref()[place.index()];
        if slice != 0 {
            assert!(workspace
                .place_mut(place)
                .session_mut()
                .restore_navigation_state(
                    Some(kddv_native::session::Position {
                        series: series_index,
                        slice,
                    }),
                    false,
                ));
        }
    }
    if workspace.active() != active {
        assert!(workspace.focus_place(active));
    }
    if let ViewState::Directory(directory) = &mut app.state {
        directory.workspace = workspace;
        directory.shown = None;
        directory.other_views = [None, None, None];
    }
    app.sync_directory_now(ms(0), None);
    app
}

pub(super) fn workspace_of(app: &KddvApp) -> &Workspace {
    match &app.state {
        ViewState::Directory(directory) => &directory.workspace,
        _ => panic!("not directory"),
    }
}

pub(super) fn pending_address(app: &KddvApp, place: PlaceId) -> RequestAddress {
    let session = workspace_of(app).place(place).session();
    // The requested target may already be ahead of the decoder.
    RequestAddress {
        generation: session.generation(),
        place,
        assignment_revision: session.assignment_revision(),
        request_id: session.outstanding_id().expect("outstanding request"),
        position: session.outstanding_position().expect("submitted position"),
    }
}

pub(super) fn tap(app: &mut KddvApp, ctx: &egui::Context, key: egui::Key, now: &mut u64) {
    app.process_early_input(&[press(key, Some(key)), release_key(key)], ms(*now), ctx);
    *now += 1;
}

pub(super) fn active_place(app: &KddvApp) -> PlaceId {
    match &app.state {
        ViewState::Directory(directory) => directory.workspace.active(),
        _ => panic!("not directory"),
    }
}

pub(super) fn shown_slice(app: &KddvApp, place: PlaceId) -> Option<usize> {
    workspace_of(app)
        .place(place)
        .session()
        .shown()
        .map(|shown| shown.position.slice)
}

pub(super) fn camera_of(app: &KddvApp, place: PlaceId) -> Camera {
    workspace_of(app).place(place).camera()
}

pub(super) fn is_out_of_coverage(app: &KddvApp, place: PlaceId) -> bool {
    workspace_of(app)
        .place(place)
        .session()
        .is_out_of_coverage()
}

pub(super) fn set_place_camera_to_pixel(app: &mut KddvApp, place: PlaceId, pixel: [f64; 2]) {
    let geometry = app.view_geometries[place.index()].expect("place view geometry");
    let (spacing, display_width, display_height) = {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        let session = directory.workspace.place(place).session();
        let series_index = session.assigned_series().expect("series");
        let position = session.requested().expect("requested");
        let frame = &directory.workspace.catalog().series[series_index].frames[position.slice];
        (
            frame.pixel_spacing,
            frame.columns as f64 * frame.pixel_spacing[1],
            frame.rows as f64 * frame.pixel_spacing[0],
        )
    };
    assert!(close(geometry.image_width, display_width));
    assert!(close(geometry.image_height, display_height));
    let viewport_width = geometry.viewport_width();
    let viewport_height = geometry.viewport_height();
    let mut camera = camera_of(app, place);
    let scale = camera
        .scale(
            viewport_width,
            viewport_height,
            geometry.image_width,
            geometry.image_height,
        )
        .expect("camera scale");
    let desired = kddv_native::measure::pixel_to_physical(pixel, spacing);
    let center = camera.center();
    camera.pan_by_points(
        (center[0] - desired[0]) * scale,
        (center[1] - desired[1]) * scale,
        geometry.image_width,
        geometry.image_height,
        viewport_width,
        viewport_height,
    );
    assert!(close(camera.center()[0], desired[0]));
    assert!(close(camera.center()[1], desired[1]));
    let ViewState::Directory(directory) = &mut app.state else {
        panic!("not directory");
    };
    *directory.workspace.place_mut(place).camera_mut() = camera;
}

pub(super) fn respond_error(app: &mut KddvApp, ctx: &egui::Context, place: PlaceId, now: &mut u64) {
    let address = pending_address(app, place);
    app.finish_worker_response(
        ctx,
        ms(*now),
        WorkerResponse {
            address,
            result: Err(DecodeFailure::Load(LoadError::Corrupt)),
        },
    );
    *now += 1;
}
