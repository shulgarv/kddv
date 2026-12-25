//! MPR panes, slab selector and crosshair layout.

use super::*;

pub(super) fn mpr_crosshair_overlay(
    mpr: &MprUi,
    pane: &MprPane,
    projection: MprProjection,
) -> Option<CrosshairOverlay> {
    if !mpr.crosshair_visible {
        return None;
    }
    if let Some(lines) = mpr.view.intersection_pixel_lines(projection) {
        return Some(CrosshairOverlay {
            center: lines[0].1.point,
            directions: [lines[0].1.direction, lines[1].1.direction],
        });
    }
    let center = match &pane.plane {
        Some(plane) => plane.patient_to_pixel(mpr.view.point_patient()),
        None => pane.geometry.patient_to_pixel(mpr.view.point_patient()),
    };
    Some(CrosshairOverlay {
        center,
        directions: [[1.0, 0.0], [0.0, 1.0]],
    })
}

pub(crate) fn mpr_slab_thickness_id() -> egui::Id {
    egui::Id::unique("kddv-mpr-slab-thickness")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MprSlabModalAction {
    None,
    Cancel,
    Apply,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MprSlabModalGeometry {
    pub(crate) panel: egui::Rect,
    pub(crate) mode_buttons: [(MprSlabMode, egui::Rect); 3],
    pub(crate) thickness_field: egui::Rect,
    pub(crate) thickness_down: egui::Rect,
    pub(crate) thickness_up: egui::Rect,
    pub(crate) preset_buttons: [(f64, egui::Rect); 7],
    pub(crate) apply_button: egui::Rect,
    pub(crate) cancel_button: egui::Rect,
}

/// Deterministic geometry so keyboard choices, mouse clicks and tests share
/// the same selector rectangles.
pub(crate) fn mpr_slab_modal_geometry(screen: egui::Rect) -> MprSlabModalGeometry {
    let width = (screen.width() - 32.0).clamp(300.0, 380.0);
    let height = 300.0_f32.min(screen.height().max(0.0));
    let panel = egui::Rect::from_center_size(screen.center(), egui::vec2(width, height));
    let pad = 14.0;
    let inner_x = panel.min.x + pad;
    let inner_w = (panel.width() - pad * 2.0).max(1.0);
    let gap = 6.0;
    let mode_w = (inner_w - gap * 2.0).max(1.0) / 3.0;
    let mode_top = panel.min.y + 54.0;
    let mode_buttons = [
        (MprSlabMode::Normal, 0usize),
        (MprSlabMode::Average, 1),
        (MprSlabMode::Mip, 2),
    ]
    .map(|(mode, index)| {
        (
            mode,
            egui::Rect::from_min_size(
                egui::pos2(inner_x + index as f32 * (mode_w + gap), mode_top),
                egui::vec2(mode_w, 34.0),
            ),
        )
    });
    let thickness_top = panel.min.y + 132.0;
    let step_w = 28.0;
    let field_w = (inner_w - 92.0 - 2.0 * step_w - 2.0 * 4.0).max(60.0);
    let thickness_field = egui::Rect::from_min_size(
        egui::pos2(inner_x + 92.0, thickness_top),
        egui::vec2(field_w, 30.0),
    );
    let thickness_down = egui::Rect::from_min_size(
        egui::pos2(thickness_field.max.x + 4.0, thickness_top),
        egui::vec2(step_w, 30.0),
    );
    let thickness_up = egui::Rect::from_min_size(
        egui::pos2(thickness_down.max.x + 4.0, thickness_top),
        egui::vec2(step_w, 30.0),
    );
    let preset_top = panel.min.y + 184.0;
    let preset_gap = 4.0;
    let preset_w = (inner_w - preset_gap * 6.0).max(1.0) / 7.0;
    let preset_buttons: [(f64, egui::Rect); 7] = kddv_native::mpr_view::SLAB_THICKNESS_PRESETS_MM
        .into_iter()
        .enumerate()
        .map(|(index, preset)| {
            (
                preset,
                egui::Rect::from_min_size(
                    egui::pos2(inner_x + index as f32 * (preset_w + preset_gap), preset_top),
                    egui::vec2(preset_w, 28.0),
                ),
            )
        })
        .collect::<Vec<_>>()
        .try_into()
        .unwrap_or_else(|_| unreachable!());
    let button_gap = 8.0;
    let button_w = (inner_w - button_gap).max(1.0) / 2.0;
    let button_top = panel.max.y - 44.0;
    let cancel_button =
        egui::Rect::from_min_size(egui::pos2(inner_x, button_top), egui::vec2(button_w, 34.0));
    let apply_button = egui::Rect::from_min_size(
        egui::pos2(inner_x + button_w + button_gap, button_top),
        egui::vec2(button_w, 34.0),
    );
    MprSlabModalGeometry {
        panel,
        mode_buttons,
        thickness_field,
        thickness_down,
        thickness_up,
        preset_buttons,
        apply_button,
        cancel_button,
    }
}

pub(crate) fn draw_mpr_slab_modal(
    ctx: &egui::Context,
    dialog: &mut MprSlabDialog,
) -> MprSlabModalAction {
    let screen = ctx.content_rect();
    let geometry = mpr_slab_modal_geometry(screen);
    let pointer = ctx.input(|input| input.pointer.hover_pos());
    let mut action = MprSlabModalAction::None;
    egui::Area::new(egui::Id::unique("kddv-mpr-slab-modal"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.set_min_size(screen.size());
            let (backdrop, backdrop_response) =
                ui.allocate_exact_size(screen.size(), egui::Sense::click_and_drag());
            let painter = ui.painter().with_clip_rect(backdrop);
            painter.rect_filled(
                backdrop,
                egui::CornerRadius::same(0),
                egui::Color32::from_black_alpha(110),
            );
            painter.rect_filled(geometry.panel, 8.0, LOADER_BACKGROUND);
            painter.rect_stroke(
                geometry.panel,
                8.0,
                egui::Stroke::new(1.0, primary_with_alpha(0.55)),
                egui::StrokeKind::Inside,
            );
            painter.text(
                egui::pos2(geometry.panel.center().x, geometry.panel.min.y + 20.0),
                egui::Align2::CENTER_CENTER,
                "Толстый слой MPR",
                egui::FontId::proportional(15.0),
                egui::Color32::from_gray(235),
            );
            painter.text(
                egui::pos2(geometry.panel.center().x, geometry.panel.min.y + 38.0),
                egui::Align2::CENTER_CENTER,
                "Подпись панели показывает готовый результат",
                egui::FontId::proportional(10.5),
                egui::Color32::from_gray(180),
            );
            for (index, (mode, rect)) in geometry.mode_buttons.into_iter().enumerate() {
                let response = ui.interact(
                    rect,
                    egui::Id::unique(("kddv-mpr-slab-mode", index)),
                    egui::Sense::click(),
                );
                let hovered = response.hovered();
                painter.rect_filled(
                    rect,
                    4.0,
                    if hovered {
                        egui::Color32::from_rgb(57, 71, 66)
                    } else {
                        PICKER_BUTTON_BG
                    },
                );
                if mode == dialog.mode {
                    painter.rect_stroke(
                        rect,
                        4.0,
                        egui::Stroke::new(1.0, LOADER_PRIMARY),
                        egui::StrokeKind::Inside,
                    );
                }
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("{} — {}", index + 1, mode.title()),
                    egui::FontId::proportional(13.0),
                    egui::Color32::from_gray(235),
                );
                if response.clicked() {
                    dialog.mode = mode;
                    dialog.error = None;
                }
            }
            painter.text(
                egui::pos2(
                    geometry.panel.min.x + 14.0,
                    geometry.thickness_field.center().y,
                ),
                egui::Align2::LEFT_CENTER,
                "Толщина, мм",
                egui::FontId::proportional(12.0),
                egui::Color32::from_gray(220),
            );
            let field = ui.put(
                geometry.thickness_field,
                egui::TextEdit::singleline(&mut dialog.thickness_text)
                    .id(mpr_slab_thickness_id())
                    .desired_width(geometry.thickness_field.width()),
            );
            if field.changed() {
                dialog.error = None;
            }
            let step_button =
                |ui: &egui::Ui, rect: egui::Rect, id: (&str, u8), label: &str| -> bool {
                    let response = ui.interact(rect, egui::Id::unique(id), egui::Sense::click());
                    paint_compact_action(ui, rect, label, response.hovered());
                    response.clicked()
                };
            let current_thickness = dialog
                .thickness_mm()
                .unwrap_or(kddv_native::mpr_view::DEFAULT_SLAB_THICKNESS_MM);
            if step_button(ui, geometry.thickness_down, ("kddv-mpr-slab-step", 0), "−") {
                dialog.set_thickness(adjusted_slab_thickness(current_thickness, -1, 1));
            }
            if step_button(ui, geometry.thickness_up, ("kddv-mpr-slab-step", 1), "+") {
                dialog.set_thickness(adjusted_slab_thickness(current_thickness, 1, 1));
            }
            for (index, (preset, rect)) in geometry.preset_buttons.into_iter().enumerate() {
                let response = ui.interact(
                    rect,
                    egui::Id::unique(("kddv-mpr-slab-preset", index)),
                    egui::Sense::click(),
                );
                let selected = dialog
                    .thickness_mm()
                    .is_some_and(|value| (value - preset).abs() < 1e-9);
                painter.rect_filled(
                    rect,
                    4.0,
                    if response.hovered() {
                        egui::Color32::from_rgb(57, 71, 66)
                    } else {
                        PICKER_BUTTON_BG
                    },
                );
                if selected {
                    painter.rect_stroke(
                        rect,
                        4.0,
                        egui::Stroke::new(1.0, LOADER_PRIMARY),
                        egui::StrokeKind::Inside,
                    );
                }
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    format_slab_input(preset),
                    egui::FontId::proportional(12.0),
                    egui::Color32::from_gray(235),
                );
                if response.clicked() {
                    dialog.set_thickness(preset);
                }
            }
            if let Some(error) = dialog.error {
                painter.text(
                    egui::pos2(geometry.panel.min.x + 14.0, geometry.panel.min.y + 220.0),
                    egui::Align2::LEFT_TOP,
                    error,
                    egui::FontId::proportional(11.5),
                    SETTINGS_ERROR_COLOR,
                );
            }
            for (rect, id, label, chosen) in [
                (
                    geometry.cancel_button,
                    ("kddv-mpr-slab-button", 0u8),
                    "Отмена (Esc)",
                    MprSlabModalAction::Cancel,
                ),
                (
                    geometry.apply_button,
                    ("kddv-mpr-slab-button", 1u8),
                    "Применить (Enter)",
                    MprSlabModalAction::Apply,
                ),
            ] {
                let response = ui.interact(rect, egui::Id::unique(id), egui::Sense::click());
                paint_compact_action(ui, rect, label, response.hovered());
                if response.clicked() {
                    action = chosen;
                }
            }
            if action == MprSlabModalAction::None && backdrop_response.clicked() {
                let outside = pointer.is_some_and(|pos| !geometry.panel.contains(pos));
                if outside {
                    action = MprSlabModalAction::Cancel;
                }
            }
        });
    action
}

/// Register only the displayed result, never a requested thickness.
pub(crate) fn draw_slab_header(ui: &mut egui::Ui, slab: SlabSpec, map: &mut PointerMap) {
    let text = egui::RichText::new(slab_spec_label(slab))
        .strong()
        .color(egui::Color32::from_rgb(125, 210, 235));
    let rect = ui
        .add(egui::Label::new(text).truncate())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Режим и толщина")
        .rect
        .intersect(ui.clip_rect());
    if rect.is_positive() {
        map.push_action(
            kddv_native::view_grid::GridRect::new(
                f64::from(rect.min.x),
                f64::from(rect.min.y),
                f64::from(rect.max.x),
                f64::from(rect.max.y),
            ),
            PointerAction::OpenMprSlabMenu,
        );
    }
}

pub(crate) fn draw_mpr_pane(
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
    let crosshair = mpr_crosshair_overlay(mpr, pane, mpr.active_projection());
    let texture = pane.texture_id();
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
    crosshair: Option<CrosshairOverlay>,
) -> ImageDraw {
    let texture = pane.texture_id();
    let drawn = draw_frame_image_in_area(
        ui,
        &pane.frame,
        texture,
        camera,
        show_zoom_frame,
        overlay,
        area,
        crosshair,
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
pub(crate) fn draw_mpr_triptych(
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
        let crosshair = mpr_crosshair_overlay(mpr, pane, projection);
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

/// Clip one infinite straight crosshair line through `center` to `clip`
/// with a symmetric gap around the common point. `direction` is in screen
/// points; rows point down, so rotated oblique intersections keep their true
/// screen angle. Returns `None` when the center or direction is invalid or
/// outside the visible panel.
pub(crate) fn crosshair_line_segments(
    clip: egui::Rect,
    center: egui::Pos2,
    direction: egui::Vec2,
    gap: f32,
) -> Option<Vec<[egui::Pos2; 2]>> {
    if !center.x.is_finite()
        || !center.y.is_finite()
        || !direction.x.is_finite()
        || !direction.y.is_finite()
        || !gap.is_finite()
        || gap < 0.0
        || clip.width() <= 0.0
        || clip.height() <= 0.0
        || !clip.contains(center)
    {
        return None;
    }
    let length = direction.x.hypot(direction.y);
    if !length.is_finite() || length <= 0.0 {
        return None;
    }
    let dir = egui::vec2(direction.x / length, direction.y / length);
    let mut t_min = f32::NEG_INFINITY;
    let mut t_max = f32::INFINITY;
    for (component, origin, low, high) in [
        (dir.x, center.x, clip.min.x, clip.max.x),
        (dir.y, center.y, clip.min.y, clip.max.y),
    ] {
        if component.abs() <= f32::EPSILON {
            if origin < low || origin > high {
                return None;
            }
            continue;
        }
        let first = (low - origin) / component;
        let second = (high - origin) / component;
        let (near, far) = if first <= second {
            (first, second)
        } else {
            (second, first)
        };
        t_min = t_min.max(near);
        t_max = t_max.min(far);
    }
    if !t_min.is_finite() || !t_max.is_finite() || t_max <= t_min {
        return None;
    }
    let clamp = |point: egui::Pos2| {
        egui::pos2(
            point.x.clamp(clip.min.x, clip.max.x),
            point.y.clamp(clip.min.y, clip.max.y),
        )
    };
    let mut segments = Vec::with_capacity(2);
    if t_min < -gap {
        let end = (-gap).min(t_max);
        if end > t_min {
            segments.push([
                clamp(egui::pos2(
                    center.x + t_min * dir.x,
                    center.y + t_min * dir.y,
                )),
                clamp(egui::pos2(center.x + end * dir.x, center.y + end * dir.y)),
            ]);
        }
    }
    if t_max > gap {
        let start = gap.max(t_min);
        if t_max > start {
            segments.push([
                clamp(egui::pos2(
                    center.x + start * dir.x,
                    center.y + start * dir.y,
                )),
                clamp(egui::pos2(
                    center.x + t_max * dir.x,
                    center.y + t_max * dir.y,
                )),
            ]);
        }
    }
    Some(segments)
}

pub(crate) const MPR_CROSSHAIR_CENTER_HIT_RADIUS: f32 = 8.0;
pub(crate) const MPR_CROSSHAIR_EDGE_HIT_TOLERANCE: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MprCrosshairHit {
    Center,
    Edge,
}

/// Screen-space crosshair geometry for mouse hit testing: the drawn common
/// point and the clipped line segments, matching `draw_frame_image_in_area`.
pub(crate) struct MprCrosshairScreen {
    pub(crate) center: egui::Pos2,
    pub(crate) segments: Vec<[egui::Pos2; 2]>,
}

pub(crate) fn mpr_crosshair_screen(
    mpr: &MprUi,
    projection: MprProjection,
    camera: &Camera,
    geometry: ViewGeometry,
) -> Option<MprCrosshairScreen> {
    if !mpr.crosshair_visible {
        return None;
    }
    let pane = mpr.pane_for(projection)?;
    let overlay = mpr_crosshair_overlay(mpr, pane, projection)?;
    let image = pane.frame.image();
    let spacing = image.pixel_spacing();
    let width = image.display_width();
    let height = image.display_height();
    let area = geometry.area;
    let viewport_width = f64::from(area.width());
    let viewport_height = f64::from(area.height());
    let scale = camera.scale(viewport_width, viewport_height, width, height)?;
    let screen = camera.screen_rect(viewport_width, viewport_height, width, height)?;
    let draw_rect = egui::Rect::from_min_max(
        egui::pos2(
            area.min.x + screen.min[0] as f32,
            area.min.y + screen.min[1] as f32,
        ),
        egui::pos2(
            area.min.x + screen.max[0] as f32,
            area.min.y + screen.max[1] as f32,
        ),
    );
    let clip = area.intersect(draw_rect);
    if !clip.is_positive() {
        return None;
    }
    let physical = measure::pixel_to_physical(overlay.center, spacing);
    let local =
        camera.viewport_point_of(physical, viewport_width, viewport_height, width, height)?;
    let center = egui::pos2(area.min.x + local[0] as f32, area.min.y + local[1] as f32);
    if !clip.contains(center) {
        return None;
    }
    let mut segments = Vec::new();
    for direction in overlay.directions {
        let screen_direction = egui::vec2(
            (direction[0] * spacing[1] * scale) as f32,
            (direction[1] * spacing[0] * scale) as f32,
        );
        if let Some(parts) = crosshair_line_segments(clip, center, screen_direction, 6.0) {
            segments.extend(parts);
        }
    }
    Some(MprCrosshairScreen { center, segments })
}

pub(crate) fn crosshair_pointer_hit(
    screen: &MprCrosshairScreen,
    pos: egui::Pos2,
) -> Option<MprCrosshairHit> {
    if !pos.x.is_finite() || !pos.y.is_finite() {
        return None;
    }
    if pos.distance(screen.center) <= MPR_CROSSHAIR_CENTER_HIT_RADIUS {
        return Some(MprCrosshairHit::Center);
    }
    let edge = screen
        .segments
        .iter()
        .any(|[a, b]| distance_to_segment(pos, *a, *b) <= MPR_CROSSHAIR_EDGE_HIT_TOLERANCE);
    edge.then_some(MprCrosshairHit::Edge)
}

fn distance_to_segment(point: egui::Pos2, a: egui::Pos2, b: egui::Pos2) -> f32 {
    let ab = b - a;
    let length_sq = ab.x * ab.x + ab.y * ab.y;
    if !length_sq.is_finite() || length_sq <= f32::EPSILON {
        return point.distance(a);
    }
    let ap = point - a;
    let t = ((ap.x * ab.x + ap.y * ab.y) / length_sq).clamp(0.0, 1.0);
    point.distance(a + ab * t)
}

/// Signed angle change in degrees from `from_deg` to `to_deg`, wrapped to
/// (-180, 180]. Screen angles grow clockwise because screen Y points down,
/// matching positive `MprView::rotate_active`.
pub(crate) fn crosshair_angle_delta_degrees(from_deg: f64, to_deg: f64) -> f64 {
    if !from_deg.is_finite() || !to_deg.is_finite() {
        return 0.0;
    }
    let mut delta = (to_deg - from_deg) % 360.0;
    if delta > 180.0 {
        delta -= 360.0;
    }
    if delta <= -180.0 {
        delta += 360.0;
    }
    delta
}

/// Screen segments for the orthogonal MPR crosshair: two thin axis-aligned
/// lines through `center` with a small gap around it, clipped to `clip`.
/// Returns `None` when the common point is outside the visible panel.
pub(crate) fn crosshair_segments(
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
