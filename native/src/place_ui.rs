//! Drawing of one 2D place and of the visible place grid.
//!
//! Image geometry, clipping and overlay painting live here so the single 1×1
//! path and the test-only grid use the same components. Pure rectangle and
//! hit-test calculations are in `kddv_native::view_grid`.

use super::*;
use kddv_native::series_list::compact_series_label;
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

pub(super) struct PlaceDrawOptions<'a> {
    pub(super) show_info: bool,
    pub(super) compact_labels: bool,
    pub(super) show_zoom_frame: bool,
    pub(super) overlay: &'a ToolOverlay,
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

/// Compact frame-edge actions shown while the pointer is over a place cell.
/// They are recorded in the pointer map and routed by the same focus/expand
/// commands as the keyboard.
#[allow(clippy::too_many_arguments)]
fn draw_place_edge_actions(
    ui: &egui::Ui,
    cell: egui::Rect,
    place_id: PlaceId,
    filled: bool,
    expanded: bool,
    hover: Option<egui::Pos2>,
    pointer_map: &mut PointerMap,
) -> bool {
    let Some(hover) = hover else {
        return false;
    };
    if !cell.contains(hover) {
        return false;
    }
    let mut entries: Vec<(PointerAction, &'static str)> = vec![
        (PointerAction::FocusStep(-1), "<"),
        (PointerAction::FocusStep(1), ">"),
    ];
    if expanded {
        entries.push((PointerAction::ToggleExpand, "-"));
    } else if filled {
        entries.push((PointerAction::ExpandPlace(place_id), "+"));
    }
    let size = 20.0_f32;
    let gap = 4.0_f32;
    let total = entries.len() as f32 * size + (entries.len().saturating_sub(1)) as f32 * gap;
    if cell.width() < size + 8.0 || cell.height() < total + 8.0 {
        return false;
    }
    let x = cell.max.x - size - 4.0;
    let top = (cell.center().y - total * 0.5)
        .max(cell.min.y + 4.0)
        .min(cell.max.y - total - 4.0);
    let mut over_action = false;
    for (index, (action, label)) in entries.into_iter().enumerate() {
        let y = top + index as f32 * (size + gap);
        let rect = egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(size, size));
        let hovered = rect.contains(hover);
        over_action |= hovered;
        paint_compact_action(ui, rect, label, hovered);
        pointer_map.push_action(grid_rect_of(rect), action);
    }
    over_action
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

fn click_opens_series_list(ui: &egui::Ui, rect: egui::Rect, place_id: PlaceId) -> bool {
    if !rect.width().is_finite()
        || !rect.height().is_finite()
        || rect.width() <= 0.0
        || rect.height() <= 0.0
    {
        return false;
    }
    ui.interact(
        rect,
        egui::Id::unique(("kddv-place-open-series", place_id)),
        egui::Sense::click(),
    )
    .clicked()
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
    let corner = area.shrink(4.0);
    let len = 10.0_f32
        .min(corner.width() * 0.25)
        .min(corner.height() * 0.25);
    if len > 1.0 {
        let thick = egui::Stroke::new(2.5, egui::Color32::from_gray(250));
        let top_left = corner.left_top();
        painter.line_segment([top_left, top_left + egui::vec2(len, 0.0)], thick);
        painter.line_segment([top_left, top_left + egui::vec2(0.0, len)], thick);
        let bottom_right = corner.right_bottom();
        painter.line_segment([bottom_right, bottom_right - egui::vec2(len, 0.0)], thick);
        painter.line_segment([bottom_right, bottom_right - egui::vec2(0.0, len)], thick);
    }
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

    if !grid_mode {
        // Single 1×1 path: identical ordering and allocation to the previous
        // main.rs path, using the same rectangle and image component.
        let mut grid_icon_rect = None;
        if options.show_info {
            if let Some(view) = active_view {
                if active_session.shown().is_some() {
                    let info_prefix = options.info_prefix;
                    let window_display = options.window_display;
                    grid_icon_rect = if let Some(actions) = options.actions.as_mut() {
                        draw_info_frame(
                            ui,
                            &view.frame,
                            info_prefix,
                            window_display,
                            Some(&mut **actions),
                            true,
                        )
                    } else {
                        draw_info_frame(ui, &view.frame, info_prefix, window_display, None, true)
                    };
                }
            }
        }
        if let Some(message) = active_session.error_message() {
            ui.label(message);
        }
        let available = ui.available_size();
        let (area, _) = ui.allocate_exact_size(available, egui::Sense::hover());
        let grid_icon_rect = match grid_icon_rect {
            Some(rect) => Some(rect),
            None => draw_grid_icon_at(
                ui,
                egui::Rect::from_min_size(
                    egui::pos2(area.max.x - 28.0, area.min.y + 6.0),
                    egui::vec2(22.0, 18.0),
                ),
            ),
        };
        if let Some(rect) = grid_icon_rect {
            outcome
                .pointer_map
                .push_action(grid_rect_of(rect), PointerAction::OpenLayoutChooser);
        }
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

    // Grid / expanded: optional details for the active place, then the place
    // rectangles partition the remaining content area.
    let mut grid_icon_rect = None;
    if options.show_info {
        if let Some(view) = active_view {
            if active_session.shown().is_some() {
                let info_prefix = options.info_prefix;
                let window_display = options.window_display;
                grid_icon_rect = if let Some(actions) = options.actions.as_mut() {
                    draw_info_frame(
                        ui,
                        &view.frame,
                        info_prefix,
                        window_display,
                        Some(&mut **actions),
                        true,
                    )
                } else {
                    draw_info_frame(ui, &view.frame, info_prefix, window_display, None, true)
                };
            }
        }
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
    let grid_icon_rect = match grid_icon_rect {
        Some(rect) => Some(rect),
        None => draw_grid_icon_at(
            ui,
            egui::Rect::from_min_size(
                egui::pos2(content_rect.max.x - 28.0, content_rect.min.y + 6.0),
                egui::vec2(22.0, 18.0),
            ),
        ),
    };
    if let Some(rect) = grid_icon_rect {
        outcome
            .pointer_map
            .push_action(grid_rect_of(rect), PointerAction::OpenLayoutChooser);
    }
    let places: Vec<PlaceId> = if expanded {
        vec![active]
    } else {
        directory.workspace.visible().to_vec()
    };
    let catalog = directory.workspace.catalog();
    let hover = ui.input(|input| input.pointer.hover_pos());
    let over_grid_icon = |hover: Option<egui::Pos2>| {
        hover.is_some_and(|pos| grid_icon_rect.is_some_and(|rect| rect.contains(pos)))
    };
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
        let filled = place.is_filled();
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
                    } else {
                        painter.text(
                            cell.max - egui::vec2(8.0, 8.0),
                            egui::Align2::RIGHT_BOTTOM,
                            "Загрузка…",
                            egui::FontId::proportional(12.0),
                            egui::Color32::from_gray(210),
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
                PlaceDisplay::Shown | PlaceDisplay::Replacing => {
                    draw_loading_placeholder(ui, cell);
                }
            }
        }
        let over_edge_action = draw_place_edge_actions(
            ui,
            cell,
            place_id,
            filled,
            expanded,
            hover,
            &mut outcome.pointer_map,
        );
        if placeholder_click
            && !over_edge_action
            && !over_grid_icon(hover)
            && click_opens_series_list(ui, cell, place_id)
        {
            if let Some(actions) = options.actions.as_mut() {
                actions.push(UiAction::OpenSeriesListAt(place_id));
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
