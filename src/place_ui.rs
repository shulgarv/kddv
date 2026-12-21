//! Drawing of one 2D place and of the visible place grid.
//!
//! Image geometry, clipping and overlay painting live here so the single 1×1
//! path and the grid use the same components. Pure rectangle and
//! hit-test calculations are in `kddv_native::view_grid`.

use super::*;
use kddv_native::series_list::compact_series_label;
use kddv_native::sync_route::LinkStatus;
use kddv_native::view_grid::{GridRect, PlaceDisplay, PlaceRects};

/// Last drawn image viewport; input uses it before the next draw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ViewGeometry {
    pub(super) area: egui::Rect,
    pub(super) image_width: f64,
    pub(super) image_height: f64,
}

impl ViewGeometry {
    pub(super) fn viewport_width(&self) -> f64 {
        f64::from(self.area.width())
    }

    pub(super) fn viewport_height(&self) -> f64 {
        f64::from(self.area.height())
    }

    pub(super) fn center_anchor(&self) -> [f64; 2] {
        [self.viewport_width() * 0.5, self.viewport_height() * 0.5]
    }
}

pub(super) struct ImageDraw {
    pub(super) showed: bool,
    pub(super) geometry: Option<ViewGeometry>,
}

/// Crosshair lines in continuous image pixel coordinates: the common point and
/// the two actual plane-intersection directions (not necessarily axis-aligned).
#[derive(Clone, Copy, Debug)]
pub(super) struct CrosshairOverlay {
    pub(super) center: [f64; 2],
    pub(super) directions: [[f64; 2]; 2],
}

pub(super) fn draw_image(
    ui: &mut egui::Ui,
    view: &LoadedView,
    camera: &Camera,
    show_zoom_frame: bool,
    overlay: &ToolOverlay,
) -> ImageDraw {
    draw_frame_image(
        ui,
        &view.frame,
        Some(view.texture.id()),
        camera,
        show_zoom_frame,
        overlay,
    )
}

pub(super) fn draw_frame_image(
    ui: &mut egui::Ui,
    frame_state: &FrameState,
    texture: Option<egui::TextureId>,
    camera: &Camera,
    show_zoom_frame: bool,
    overlay: &ToolOverlay,
) -> ImageDraw {
    let available = ui.available_size();
    let (area, _) = ui.allocate_exact_size(available, egui::Sense::hover());
    draw_frame_image_in_area(
        ui,
        frame_state,
        texture,
        camera,
        show_zoom_frame,
        overlay,
        area,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_frame_image_in_area(
    ui: &mut egui::Ui,
    frame_state: &FrameState,
    texture: Option<egui::TextureId>,
    camera: &Camera,
    show_zoom_frame: bool,
    overlay: &ToolOverlay,
    area: egui::Rect,
    crosshair: Option<CrosshairOverlay>,
) -> ImageDraw {
    let image = frame_state.image();
    let width = image.display_width();
    let height = image.display_height();
    if !width.is_finite()
        || !height.is_finite()
        || width <= 0.0
        || height <= 0.0
        || !area.width().is_finite()
        || !area.height().is_finite()
        || area.width() <= 0.0
        || area.height() <= 0.0
    {
        return ImageDraw {
            showed: false,
            geometry: None,
        };
    }
    let geometry = ViewGeometry {
        area,
        image_width: width,
        image_height: height,
    };
    let Some(screen) = camera.screen_rect(
        f64::from(area.width()),
        f64::from(area.height()),
        width,
        height,
    ) else {
        return ImageDraw {
            showed: false,
            geometry: Some(geometry),
        };
    };
    let min = egui::pos2(
        area.min.x + screen.min[0] as f32,
        area.min.y + screen.min[1] as f32,
    );
    let max = egui::pos2(
        area.min.x + screen.max[0] as f32,
        area.min.y + screen.max[1] as f32,
    );
    if !min.x.is_finite() || !min.y.is_finite() || !max.x.is_finite() || !max.y.is_finite() {
        return ImageDraw {
            showed: false,
            geometry: Some(geometry),
        };
    }
    let draw_rect = egui::Rect::from_min_max(min, max);
    let clip = area.intersect(ui.clip_rect());
    if let Some(texture) = texture {
        if clip.width() > 0.0 && clip.height() > 0.0 {
            ui.painter().with_clip_rect(clip).image(
                texture,
                draw_rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
    }
    let image_clip = area.intersect(ui.clip_rect()).intersect(draw_rect);
    if image_clip.width() > 0.0 && image_clip.height() > 0.0 {
        let painter = ui.painter().with_clip_rect(image_clip);
        let panel_clip = area.intersect(ui.clip_rect());
        let label_painter = ui.painter().with_clip_rect(panel_clip);
        let spacing = image.pixel_spacing();
        if let Some(crosshair) = crosshair {
            let physical = measure::pixel_to_physical(crosshair.center, spacing);
            if let Some(local) = camera.viewport_point_of(
                physical,
                f64::from(area.width()),
                f64::from(area.height()),
                width,
                height,
            ) {
                let center = egui::pos2(area.min.x + local[0] as f32, area.min.y + local[1] as f32);
                if image_clip.contains(center) {
                    if let Some(scale) = camera.scale(
                        f64::from(area.width()),
                        f64::from(area.height()),
                        width,
                        height,
                    ) {
                        let stroke = egui::Stroke::new(
                            1.0,
                            egui::Color32::from_rgba_unmultiplied(235, 245, 255, 155),
                        );
                        for direction in crosshair.directions {
                            let screen = egui::vec2(
                                (direction[0] * spacing[1] * scale) as f32,
                                (direction[1] * spacing[0] * scale) as f32,
                            );
                            if let Some(segments) =
                                crosshair_line_segments(image_clip, center, screen, 6.0)
                            {
                                for [a, b] in segments {
                                    painter.line_segment([a, b], stroke);
                                }
                            }
                        }
                    }
                }
            }
        }
        let to_screen = |pixel: [f64; 2]| -> Option<egui::Pos2> {
            let physical = measure::pixel_to_physical(pixel, spacing);
            let local = camera.viewport_point_of(
                physical,
                f64::from(area.width()),
                f64::from(area.height()),
                width,
                height,
            )?;
            Some(egui::pos2(
                area.min.x + local[0] as f32,
                area.min.y + local[1] as f32,
            ))
        };
        for overlay_measurement in &overlay.fixed {
            match overlay_measurement.measurement {
                Measurement::Line(line) => {
                    let color = measurement_color(ToolKind::Ruler, false, overlay.colors);
                    draw_measure_line(&painter, &line, spacing, &to_screen, None, false, color);
                }
                Measurement::Ellipse(ellipse) => {
                    let color = measurement_color(ToolKind::Ellipse, false, overlay.colors);
                    draw_measure_ellipse(
                        &painter,
                        &label_painter,
                        panel_clip,
                        &ellipse,
                        spacing,
                        &to_screen,
                        overlay_measurement.ellipse_stats,
                        overlay.density,
                        overlay.interpolated,
                        false,
                        color,
                    );
                }
                Measurement::CrossRuler(ruler) => {
                    if let Some(scale) = camera.scale(
                        f64::from(area.width()),
                        f64::from(area.height()),
                        width,
                        height,
                    ) {
                        let color = measurement_color(ToolKind::CrossRuler, false, overlay.colors);
                        draw_measure_cross(
                            &painter, &ruler, &to_screen, scale, image_clip, false, color,
                        );
                    }
                }
                Measurement::CobbAngle(cobb) => {
                    let color = measurement_color(ToolKind::CobbAngle, false, overlay.colors);
                    draw_cobb_measurement(
                        &painter,
                        &label_painter,
                        panel_clip,
                        &cobb,
                        spacing,
                        &to_screen,
                        false,
                        color,
                    );
                }
            }
        }
        if let Some(overlay_draft) = &overlay.draft {
            match (overlay_draft.kind, overlay_draft.draft) {
                (ToolKind::Ruler, ToolDraft::Ruler(draft)) => {
                    let color = measurement_color(ToolKind::Ruler, true, overlay.colors);
                    draw_measure_line(
                        &painter,
                        &draft.line,
                        spacing,
                        &to_screen,
                        Some(draft.active_end),
                        true,
                        color,
                    );
                }
                (ToolKind::Ellipse, ToolDraft::Ellipse(ellipse)) => {
                    let color = measurement_color(ToolKind::Ellipse, true, overlay.colors);
                    draw_measure_ellipse(
                        &painter,
                        &label_painter,
                        panel_clip,
                        &ellipse,
                        spacing,
                        &to_screen,
                        overlay_draft.ellipse_stats,
                        overlay.density,
                        overlay.interpolated,
                        true,
                        color,
                    );
                }
                (ToolKind::CrossRuler, ToolDraft::CrossRuler(ruler)) => {
                    if let Some(scale) = camera.scale(
                        f64::from(area.width()),
                        f64::from(area.height()),
                        width,
                        height,
                    ) {
                        let color = measurement_color(ToolKind::CrossRuler, true, overlay.colors);
                        draw_measure_cross(
                            &painter, &ruler, &to_screen, scale, image_clip, true, color,
                        );
                    }
                }
                (ToolKind::CobbAngle, ToolDraft::CobbAngle(draft)) => {
                    let color = measurement_color(ToolKind::CobbAngle, true, overlay.colors);
                    draw_cobb_draft(
                        &painter,
                        &label_painter,
                        panel_clip,
                        &draft,
                        spacing,
                        &to_screen,
                        color,
                    );
                }
                _ => {}
            }
        }
    }
    let tool_frame = overlay.draft.is_some();
    if tool_frame {
        ui.painter().rect_stroke(
            area,
            0.0,
            egui::Stroke::new(2.0, TOOL_FRAME_COLOR),
            egui::StrokeKind::Inside,
        );
    } else if show_zoom_frame {
        ui.painter().rect_stroke(
            area,
            0.0,
            egui::Stroke::new(2.0, ZOOM_FRAME_COLOR),
            egui::StrokeKind::Inside,
        );
    }
    ImageDraw {
        showed: true,
        geometry: Some(geometry),
    }
}

/// Temporary anchor placement overlay drawn over the current grid step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct AnchorSetupOverlay<'a> {
    pub(super) place: PlaceId,
    pub(super) step: usize,
    pub(super) total: usize,
    pub(super) error: Option<&'a str>,
}

pub(super) struct PlaceDrawOptions<'a> {
    pub(super) show_info: bool,
    pub(super) compact_labels: bool,
    pub(super) show_zoom_frame: bool,
    pub(super) overlay: &'a ToolOverlay,
    pub(super) anchor_setup: Option<AnchorSetupOverlay<'a>>,
    /// Optional per-place overlays prepared for the visible grid. When absent
    /// (test fixtures drawing one active overlay) only the active place uses
    /// `overlay` and neighbours stay empty as before.
    pub(super) overlays: Option<&'a [ToolOverlay; 4]>,
    pub(super) info_prefix: Option<&'a str>,
    pub(super) window_display: &'a str,
    pub(super) actions: Option<&'a mut Vec<UiAction>>,
}

pub(super) struct PlacesDrawOutcome {
    pub(super) showed: bool,
    pub(super) active_geometry: Option<ViewGeometry>,
    pub(super) geometries: [Option<ViewGeometry>; 4],
    pub(super) rects: Option<PlaceRects>,
    pub(super) pointer_map: PointerMap,
}

fn grid_rect_of(rect: egui::Rect) -> GridRect {
    GridRect::new(
        f64::from(rect.min.x),
        f64::from(rect.min.y),
        f64::from(rect.max.x),
        f64::from(rect.max.y),
    )
}

pub(super) fn paint_compact_action(ui: &egui::Ui, rect: egui::Rect, label: &str, hovered: bool) {
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(
        rect,
        3.0,
        if hovered {
            egui::Color32::from_rgb(57, 71, 66)
        } else {
            egui::Color32::from_black_alpha(170)
        },
    );
    painter.rect_stroke(
        rect,
        3.0,
        egui::Stroke::new(1.0, egui::Color32::from_gray(210)),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(13.0),
        egui::Color32::from_gray(235),
    );
}

fn draw_compact_label(ui: &egui::Ui, area: egui::Rect, label: &str) -> egui::Rect {
    let painter = ui.painter().with_clip_rect(area);
    let color = egui::Color32::from_gray(235);
    let font = egui::FontId::proportional(12.0);
    let wrap = (area.width() - 12.0).max(1.0);
    let galley = painter.layout(label.to_owned(), font, color, wrap);
    let pad = 4.0;
    let origin = area.min + egui::vec2(6.0, 6.0);
    let bg = egui::Rect::from_min_size(origin, galley.size() + egui::vec2(pad * 2.0, pad * 2.0));
    painter.rect_filled(bg, 2.0, egui::Color32::from_black_alpha(170));
    painter.galley(origin + egui::vec2(pad, pad), galley, color);
    bg
}

fn draw_compact_link_badge(
    ui: &egui::Ui,
    cell: egui::Rect,
    origin: egui::Pos2,
    linked: bool,
    approximate: bool,
    corrected: bool,
) -> egui::Rect {
    let painter = ui.painter().with_clip_rect(cell);
    let rect = egui::Rect::from_min_size(
        origin,
        egui::vec2(if approximate { 42.0 } else { 28.0 }, 22.0),
    );
    painter.rect_filled(rect, 4.0, egui::Color32::from_black_alpha(180));
    let color = if linked {
        LOADER_PRIMARY
    } else {
        egui::Color32::from_gray(180)
    };
    let stroke = egui::Stroke::new(1.7, color);
    let center = origin + egui::vec2(14.0, 11.0);
    for sign in [-1.0, 1.0] {
        let offset = if linked { 5.0 } else { 6.5 };
        let ring = egui::Rect::from_center_size(
            center + egui::vec2(sign * offset, 0.0),
            egui::vec2(10.0, 8.0),
        );
        painter.rect_stroke(ring, 4.0, stroke, egui::StrokeKind::Inside);
    }
    if linked {
        let d = egui::vec2(5.0, 0.0);
        painter.line_segment([center - d, center + d], stroke);
    } else {
        let d = egui::vec2(3.0, -8.0);
        painter.line_segment([center - d, center + d], stroke);
    }
    if approximate {
        painter.text(
            center + egui::vec2(20.0, 0.0),
            egui::Align2::CENTER_CENTER,
            "≈",
            egui::FontId::proportional(17.0),
            egui::Color32::YELLOW,
        );
    }
    if corrected {
        painter.circle_filled(origin + egui::vec2(24.0, 4.0), 2.0, egui::Color32::WHITE);
    }
    rect.intersect(cell)
}

fn click_opens_series_list(ui: &egui::Ui, rect: egui::Rect, place_id: PlaceId) -> bool {
    if !rect.width().is_finite()
        || !rect.height().is_finite()
        || rect.width() <= 0.0
        || rect.height() <= 0.0
    {
        return false;
    }
    let response = ui.interact(
        rect,
        egui::Id::unique(("kddv-place-open-series", place_id)),
        egui::Sense::click(),
    );
    series_list_clicked(&response)
}

fn draw_place_placeholder(ui: &egui::Ui, area: egui::Rect, text: &str, error: bool) {
    let painter = ui.painter().with_clip_rect(area);
    let color = if error {
        SETTINGS_ERROR_COLOR
    } else {
        egui::Color32::from_gray(190)
    };
    let font = egui::FontId::proportional(13.0);
    let galley = painter.layout(text.to_owned(), font, color, (area.width() - 12.0).max(1.0));
    let pos = area.center() - galley.size() * 0.5;
    painter.galley(pos, galley, color);
}

fn draw_loading_placeholder(ui: &egui::Ui, area: egui::Rect) {
    let painter = ui.painter().with_clip_rect(area);
    let center = area.center();
    painter.circle_stroke(
        center - egui::vec2(0.0, 12.0),
        6.0,
        egui::Stroke::new(1.5, egui::Color32::from_gray(200)),
    );
    let color = egui::Color32::from_gray(200);
    let galley = painter.layout(
        "Загрузка…".to_owned(),
        egui::FontId::proportional(13.0),
        color,
        (area.width() - 12.0).max(1.0),
    );
    painter.galley(
        center + egui::vec2(-galley.size().x * 0.5, 0.0),
        galley,
        color,
    );
}

fn draw_active_place_marker(ui: &egui::Ui, area: egui::Rect) {
    let painter = ui.painter().with_clip_rect(area);
    painter.rect_stroke(
        area,
        0.0,
        egui::Stroke::new(1.5, egui::Color32::from_gray(235)),
        egui::StrokeKind::Inside,
    );
}

fn draw_anchor_setup_overlay(
    ui: &egui::Ui,
    cell: egui::Rect,
    setup: AnchorSetupOverlay<'_>,
    pointer_map: &mut PointerMap,
) {
    let clip = cell.intersect(ui.clip_rect());
    if clip.width() <= 0.0 || clip.height() <= 0.0 {
        return;
    }
    let painter = ui.painter().with_clip_rect(clip);
    let center = cell.center();
    let stroke = egui::Stroke::new(
        1.5,
        egui::Color32::from_rgba_unmultiplied(127, 215, 171, 220),
    );
    let gap = 6.0;
    painter.line_segment(
        [
            egui::pos2(clip.min.x, center.y),
            egui::pos2((center.x - gap).max(clip.min.x), center.y),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2((center.x + gap).min(clip.max.x), center.y),
            egui::pos2(clip.max.x, center.y),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(center.x, clip.min.y),
            egui::pos2(center.x, (center.y - gap).max(clip.min.y)),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(center.x, (center.y + gap).min(clip.max.y)),
            egui::pos2(center.x, clip.max.y),
        ],
        stroke,
    );
    painter.circle_stroke(center, gap, egui::Stroke::new(1.0, stroke.color));

    let wrap = (clip.width() - 12.0).max(1.0);
    let label = format!(
        "Ориентир {}/{}: место {}",
        setup.step + 1,
        setup.total,
        setup.place.number()
    );
    let font = egui::FontId::proportional(13.0);
    let color = egui::Color32::from_gray(240);
    let galley = painter.layout(label, font.clone(), color, wrap);
    let pad = 4.0;
    let origin = clip.min + egui::vec2(6.0, 6.0);
    let label_rect =
        egui::Rect::from_min_size(origin, galley.size() + egui::vec2(pad * 2.0, pad * 2.0));
    painter.rect_filled(label_rect, 2.0, egui::Color32::from_black_alpha(180));
    painter.galley(origin + egui::vec2(pad, pad), galley, color);
    pointer_map.push_blocked(grid_rect_of(label_rect));

    let mut bottom = label_rect.max.y;
    if let Some(error) = setup.error {
        let galley = painter.layout(
            error.to_owned(),
            egui::FontId::proportional(12.0),
            SETTINGS_ERROR_COLOR,
            wrap,
        );
        let origin = egui::pos2(clip.min.x + 6.0, bottom + 4.0);
        let rect =
            egui::Rect::from_min_size(origin, galley.size() + egui::vec2(pad * 2.0, pad * 2.0));
        painter.rect_filled(rect, 2.0, egui::Color32::from_black_alpha(180));
        painter.galley(origin + egui::vec2(pad, pad), galley, SETTINGS_ERROR_COLOR);
        pointer_map.push_blocked(grid_rect_of(rect));
        bottom = rect.max.y;
    }

    let button_h = 28.0;
    let button_gap = 8.0;
    let available = (clip.width() - 12.0).max(1.0);
    let button_w = ((available - button_gap) * 0.5).clamp(1.0, 104.0);
    let left = center.x - (button_w * 2.0 + button_gap) * 0.5;
    let top = (clip.max.y - button_h - 10.0).max((bottom + 4.0).min(clip.max.y - button_h));
    let accept_rect =
        egui::Rect::from_min_size(egui::pos2(left, top), egui::vec2(button_w, button_h));
    let cancel_rect = egui::Rect::from_min_size(
        egui::pos2(left + button_w + button_gap, top),
        egui::vec2(button_w, button_h),
    );
    let hover = ui.ctx().pointer_hover_pos();
    paint_compact_action(
        ui,
        accept_rect,
        "Принять",
        hover.is_some_and(|pos| accept_rect.contains(pos)),
    );
    paint_compact_action(
        ui,
        cancel_rect,
        "Отмена",
        hover.is_some_and(|pos| cancel_rect.contains(pos)),
    );
    pointer_map.push_action(grid_rect_of(accept_rect), PointerAction::AcceptAnchorSetup);
    pointer_map.push_action(grid_rect_of(cancel_rect), PointerAction::CancelAnchorSetup);
}

/// Draw every visible place in the current layout. In 1×1 it keeps the
/// previous single-place layout (optional detailed info line above the image,
/// no compact overlay); in a grid or expanded view it draws each place inside
/// its own rectangle with independently clipped image, labels and overlays.
pub(super) fn draw_directory_places(
    ui: &mut egui::Ui,
    directory: &DirectoryView,
    options: &mut PlaceDrawOptions<'_>,
) -> PlacesDrawOutcome {
    let layout = directory.workspace.layout();
    let expanded = directory.workspace.expanded();
    let grid_mode = layout != Layout::Single || expanded;
    let active = directory.workspace.active();
    let active_session = directory.workspace.active_place().session();
    let active_view = directory.view(active);
    let empty_overlay = ToolOverlay::default();
    let overlay_for = |place_id: PlaceId| -> &ToolOverlay {
        if let Some(overlays) = options.overlays {
            &overlays[place_id.index()]
        } else if place_id == active {
            options.overlay
        } else {
            &empty_overlay
        }
    };
    let mut outcome = PlacesDrawOutcome {
        showed: false,
        active_geometry: None,
        geometries: [None; 4],
        rects: None,
        pointer_map: PointerMap::default(),
    };
    let link_status = LinkStatus::from_workspace(&directory.workspace);

    // Keep the header row in place when focus moves to an empty or loading cell.
    if options.show_info {
        let shown = active_view.filter(|_| active_session.shown().is_some());
        if grid_mode {
            ui.horizontal(|ui| {
                if active_session.is_out_of_coverage() {
                    let prefix = options.info_prefix.map(str::to_owned).or_else(|| {
                        active_session.assigned_series().and_then(|series| {
                            compact_series_label(directory.workspace.catalog(), series)
                        })
                    });
                    if let Some(prefix) = prefix {
                        let response = ui.add(
                            egui::Label::new(prefix)
                                .truncate()
                                .sense(egui::Sense::click()),
                        );
                        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
                        if series_list_clicked(&response) {
                            if let Some(actions) = options.actions.as_mut() {
                                actions.push(UiAction::OpenSeriesList);
                            }
                        }
                    }
                    return;
                }
                let Some(view) = shown else {
                    ui.label("—");
                    return;
                };
                if let Some(prefix) = options.info_prefix {
                    let response = ui.add(
                        egui::Label::new(prefix)
                            .truncate()
                            .sense(egui::Sense::click()),
                    );
                    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
                    if series_list_clicked(&response) {
                        if let Some(actions) = options.actions.as_mut() {
                            actions.push(UiAction::OpenSeriesList);
                        }
                    }
                }
                let image = view.frame.image();
                ui.add(
                    egui::Label::new(format!(
                        "W/C {}   {}×{}",
                        options.window_display,
                        image.columns(),
                        image.rows()
                    ))
                    .truncate(),
                );
            });
            ui.add_space(6.0);
        } else if let Some(view) = shown {
            draw_info_frame(
                ui,
                &view.frame,
                options.info_prefix,
                options.window_display,
                options.actions.as_deref_mut(),
            );
        } else if active_session.is_out_of_coverage() {
            if let Some(prefix) = options.info_prefix {
                ui.label(prefix);
                ui.add_space(6.0);
            }
        }
    }

    if !grid_mode {
        if active_session.is_out_of_coverage() {
            let available = ui.available_size();
            let _ = ui.allocate_exact_size(available, egui::Sense::hover());
            return outcome;
        }
        if let Some(message) = active_session.error_message() {
            ui.label(message);
        }
        let available = ui.available_size();
        let (area, _) = ui.allocate_exact_size(available, egui::Sense::hover());
        if let Some(view) = active_view {
            if active_session.shown().is_some() {
                let camera = directory.workspace.active_place().camera();
                let drawn = draw_frame_image_in_area(
                    ui,
                    &view.frame,
                    Some(view.texture.id()),
                    &camera,
                    options.show_zoom_frame,
                    overlay_for(active),
                    area,
                    None,
                );
                outcome.showed = drawn.showed;
                outcome.active_geometry = drawn.geometry;
                outcome.geometries[active.index()] = drawn.geometry;
            }
        }
        return outcome;
    }

    let available = ui.available_size();
    let (content_rect, _) = ui.allocate_exact_size(available, egui::Sense::hover());
    if !content_rect.width().is_finite()
        || !content_rect.height().is_finite()
        || content_rect.width() <= 0.0
        || content_rect.height() <= 0.0
    {
        return outcome;
    }
    let content = GridRect::new(
        f64::from(content_rect.min.x),
        f64::from(content_rect.min.y),
        f64::from(content_rect.max.x),
        f64::from(content_rect.max.y),
    );
    let rects = PlaceRects::new(
        content,
        layout,
        directory.workspace.order(),
        active,
        expanded,
        ui.ctx().pixels_per_point(),
    );
    outcome.rects = Some(rects);
    let places: Vec<PlaceId> = if expanded {
        vec![active]
    } else {
        directory.workspace.visible().to_vec()
    };
    let catalog = directory.workspace.catalog();
    for place_id in places {
        let Some(rect) = rects.rect(place_id) else {
            continue;
        };
        let cell = egui::Rect::from_min_max(
            egui::pos2(rect.min_x as f32, rect.min_y as f32),
            egui::pos2(rect.max_x as f32, rect.max_y as f32),
        );
        if !cell.width().is_finite()
            || !cell.height().is_finite()
            || cell.width() <= 0.0
            || cell.height() <= 0.0
        {
            continue;
        }
        let place = directory.workspace.place(place_id);
        let session = place.session();
        let display = PlaceDisplay::from_session(session);
        let view = directory.view(place_id);
        let painter = ui.painter().with_clip_rect(cell);
        painter.rect_filled(cell, 0.0, BACKGROUND);
        let mut link_origin = egui::pos2(cell.min.x + 6.0, cell.min.y + 6.0);
        let placeholder_click = matches!(display, PlaceDisplay::Empty | PlaceDisplay::Failed);
        if placeholder_click {
            outcome.pointer_map.push_blocked(grid_rect_of(cell));
        }

        if display.shows_frame() {
            if let (Some(view), Some(shown)) = (view, session.shown()) {
                let overlay = overlay_for(place_id);
                let camera = place.camera();
                let drawn = draw_frame_image_in_area(
                    ui,
                    &view.frame,
                    Some(view.texture.id()),
                    &camera,
                    options.show_zoom_frame && place_id == active,
                    overlay,
                    cell,
                    None,
                );
                outcome.showed |= drawn.showed;
                if let Some(geometry) = drawn.geometry {
                    outcome.geometries[place_id.index()] = Some(geometry);
                    if place_id == active {
                        outcome.active_geometry = Some(geometry);
                    }
                }
                if options.compact_labels {
                    if let Some(label) = compact_series_label(catalog, shown.position.series) {
                        let label_rect = draw_compact_label(ui, cell, &label);
                        outcome.pointer_map.push_blocked(grid_rect_of(label_rect));
                        link_origin = egui::pos2(cell.min.x + 6.0, label_rect.max.y + 4.0);
                        if click_opens_series_list(ui, label_rect, place_id) {
                            if let Some(actions) = options.actions.as_mut() {
                                actions.push(UiAction::OpenSeriesListAt(place_id));
                            }
                        }
                    }
                }
                if display == PlaceDisplay::Replacing {
                    let painter = ui.painter().with_clip_rect(cell);
                    if let Some(message) = session.error_message() {
                        painter.text(
                            cell.max - egui::vec2(8.0, 8.0),
                            egui::Align2::RIGHT_BOTTOM,
                            format!("Ошибка: {message}"),
                            egui::FontId::proportional(12.0),
                            SETTINGS_ERROR_COLOR,
                        );
                    }
                }
            } else {
                draw_loading_placeholder(ui, cell);
            }
        } else {
            match display {
                PlaceDisplay::Empty => {
                    draw_place_placeholder(ui, cell, "Пусто", false);
                }
                PlaceDisplay::Loading => {
                    draw_loading_placeholder(ui, cell);
                }
                PlaceDisplay::Failed => {
                    let message = session
                        .error_message()
                        .map(|message| format!("Ошибка: {message}"))
                        .unwrap_or_else(|| "Ошибка".to_string());
                    draw_place_placeholder(ui, cell, &message, true);
                }
                PlaceDisplay::OutOfCoverage => {
                    if let Some(label) = session
                        .assigned_series()
                        .and_then(|series| compact_series_label(catalog, series))
                    {
                        let label_rect = draw_compact_label(ui, cell, &label);
                        outcome.pointer_map.push_blocked(grid_rect_of(label_rect));
                        link_origin = egui::pos2(cell.min.x + 6.0, label_rect.max.y + 4.0);
                        if click_opens_series_list(ui, label_rect, place_id) {
                            if let Some(actions) = options.actions.as_mut() {
                                actions.push(UiAction::OpenSeriesListAt(place_id));
                            }
                        }
                    }
                }
                PlaceDisplay::Shown | PlaceDisplay::Replacing => {
                    draw_loading_placeholder(ui, cell);
                }
            }
        }
        if placeholder_click && click_opens_series_list(ui, cell, place_id) {
            if let Some(actions) = options.actions.as_mut() {
                actions.push(UiAction::OpenSeriesListAt(place_id));
            }
        }
        if options.compact_labels {
            let linked = link_status.members.iter().any(|m| m.place == place_id);
            let badge = draw_compact_link_badge(
                ui,
                cell,
                link_origin,
                linked,
                linked && link_status.approximate,
                link_status.is_corrected(place_id),
            );
            outcome
                .pointer_map
                .push_action(grid_rect_of(badge), PointerAction::OpenSyncMenu);
        }
        if let Some(setup) = options.anchor_setup {
            if setup.place == place_id {
                draw_anchor_setup_overlay(ui, cell, setup, &mut outcome.pointer_map);
            }
        }
    }
    if let Some(rect) = rects.rect(active) {
        let cell = egui::Rect::from_min_max(
            egui::pos2(rect.min_x as f32, rect.min_y as f32),
            egui::pos2(rect.max_x as f32, rect.max_y as f32),
        );
        draw_active_place_marker(ui, cell);
    }
    outcome
}
