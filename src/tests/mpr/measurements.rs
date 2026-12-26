use super::*;

#[test]
fn n10a_measurements_are_per_projection_frame_and_transitions_cancel_draft() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([5, 5, 4]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n10a-measure", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    enter_mpr(&mut app, &ctx);
    // Sagittal shown: physical steps are row=1.25 mm, column=0.8 mm.
    let meta = app.current_image_meta().unwrap();
    assert_eq!(meta.1, [1.25, 0.8]);
    let sagittal_geometry = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(MprProjection::Sagittal)
        .expect("sagittal plane")
        .identity();
    let sagittal_key = app.current_frame_key().unwrap();
    assert_eq!(
        sagittal_key,
        FrameKey::Mpr {
            generation: 0,
            series: 0,
            geometry: sagittal_geometry,
        }
    );
    // Start an ellipse and check HU/statistics come from this plane.
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(1), &ctx);
    let ellipse = active_ellipse(&app);
    let image = app.current_image_ref().unwrap().clone();
    let expected_stats = measure::ellipse_stats(&image, &ellipse);
    let overlay = app.prepare_tool_overlay();
    assert_eq!(
        overlay.draft.as_ref().unwrap().ellipse_stats,
        Some(expected_stats)
    );
    // Transition cancels the draft/input capture but keeps fixed data.
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(2),
        &ctx,
    );
    assert_eq!(app.measurements.get(sagittal_key).len(), 1);
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(3), &ctx);
    assert!(app.active_tool.is_some());
    press_tab(&mut app, &ctx, 4);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    assert!(app.active_tool.is_none());
    assert!(app.pointer_gesture.is_none());
    assert_eq!(app.measurements.get(sagittal_key).len(), 1);
    let coronal_key = app.current_frame_key().unwrap();
    assert_ne!(coronal_key, sagittal_key);
    assert!(matches!(
        coronal_key,
        FrameKey::Mpr { geometry, .. } if geometry.kind() == PlaneKind::Coronal
    ));
    assert!(app.measurements.get(coronal_key).is_empty());
    assert!(app.prepare_tool_overlay().fixed.is_empty());
    // Axial and back to sagittal: the fixed measurement is visible on its
    // own plane/frame again.
    press_tab(&mut app, &ctx, 5);
    press_tab(&mut app, &ctx, 6);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert_eq!(app.current_frame_key(), Some(sagittal_key));
    let overlay = app.prepare_tool_overlay();
    assert_eq!(overlay.fixed.len(), 1);
    assert_eq!(app.measurements.get(sagittal_key).len(), 1);
    assert!(app.measurements.get(coronal_key).is_empty());
    // Another projection has a distinct quantized plane geometry key.
    let coronal_geometry = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(MprProjection::Coronal)
        .expect("coronal plane")
        .identity();
    let key_coronal = FrameKey::Mpr {
        generation: 0,
        series: 0,
        geometry: coronal_geometry,
    };
    assert_eq!(coronal_key, key_coronal);
    assert_ne!(sagittal_key, key_coronal);
}

#[test]
fn n10b_overlays_are_not_copied_between_panels() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([5, 5, 4]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n10b-overlay", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(0), &ctx);
    assert!(wait_for_mpr(&mut app, &ctx));
    render_triptych(&ctx, &mut app, egui::vec2(900.0, 720.0));
    // Activate sagittal with L and fix a ruler there.
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(2), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    let sagittal_key = app.current_frame_key().unwrap();
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d], ms(3), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(4), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(5), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(6),
        &ctx,
    );
    assert_eq!(app.measurements.get(sagittal_key).len(), 1);
    let overlays = app.prepare_mpr_triptych_overlays();
    assert_eq!(overlays[MprProjection::Axial.index()].fixed.len(), 0);
    assert_eq!(overlays[MprProjection::Sagittal.index()].fixed.len(), 1);
    assert_eq!(overlays[MprProjection::Coronal.index()].fixed.len(), 0);
    // An active ellipse draft exists only on the active panel's overlay.
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(7), &ctx);
    let overlays = app.prepare_mpr_triptych_overlays();
    assert!(overlays[MprProjection::Axial.index()].draft.is_none());
    assert!(overlays[MprProjection::Sagittal.index()].draft.is_some());
    assert!(overlays[MprProjection::Coronal.index()].draft.is_none());
    // Fixed measurement remains stored when switching active panel via click.
    let (geometries, _, _) = render_triptych(&ctx, &mut app, egui::vec2(900.0, 720.0));
    app.process_pointer_events(
        &[
            pointer_button(
                geometries[2].unwrap().area.center(),
                egui::PointerButton::Primary,
                true,
            ),
            pointer_button(
                geometries[2].unwrap().area.center(),
                egui::PointerButton::Primary,
                false,
            ),
        ],
        ms(8),
    );
    assert!(app.active_tool.is_none());
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    assert_eq!(app.measurements.get(sagittal_key).len(), 1);
}

#[test]
fn n11l_measurements_remain_on_unchanged_active_plane_and_d_tool_keeps_priority() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([8, 6, 6]);
    let mut app = mpr_app(&ctx, "kddv-test-n11k-measure", &synthetic, 2, false);
    let active = app.mpr.as_ref().unwrap().view.active_projection();
    let before_image = app
        .mpr
        .as_ref()
        .unwrap()
        .active_pane()
        .unwrap()
        .frame
        .image()
        .clone();
    let before_source = source_info(&app.current_info_prefix().unwrap());
    let lines_before = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .intersection_pixel_lines(active)
        .expect("base lines");
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d], ms(0), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(2), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(3),
        &ctx,
    );
    let key = app.current_frame_key().expect("mpr key");
    assert_eq!(app.measurements.get(key).len(), 1);
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);

    reset_mpr_counts(&mut app);
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(10),
        &ctx,
    );
    assert!(app.mpr.as_ref().unwrap().view.is_oblique());
    assert_eq!(app.mpr.as_ref().unwrap().plane_builds, [0, 0, 0]);
    assert_eq!(app.mpr.as_ref().unwrap().view.active_projection(), active);
    let lines_after = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .intersection_pixel_lines(active)
        .expect("rotated lines");
    assert_ne!(lines_before, lines_after);
    let rotated_image = app
        .mpr
        .as_ref()
        .unwrap()
        .active_pane()
        .unwrap()
        .frame
        .image()
        .clone();
    assert_image_bits_equal(&rotated_image, &before_image);
    assert_eq!(
        source_info(&app.current_info_prefix().unwrap()),
        before_source
    );
    // The active plane is bit-identical, so its annotation remains visible
    // and a new tool can start on it; only the other two planes tilted.
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);
    app.process_early_input(
        &[key_event(
            egui::Key::D,
            Some(egui::Key::D),
            true,
            egui::Modifiers::SHIFT,
        )],
        ms(11),
        &ctx,
    );
    let tool = app.active_tool.expect("ruler armed on unchanged plane");
    assert_eq!(tool.key, key);
    assert_eq!(tool.kind, ToolKind::Ruler);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(12),
        &ctx,
    );
    assert!(app.active_tool.is_none());
    assert_eq!(app.measurements.get(key).len(), 1);
    app.process_early_input(
        &[release_key(egui::Key::L), release_key(egui::Key::R)],
        ms(13),
        &ctx,
    );

    // Reset restores the exact base plane and shows the fixed measurement.
    app.process_early_input(
        &[key_event(
            egui::Key::R,
            Some(egui::Key::R),
            true,
            egui::Modifiers::SHIFT,
        )],
        ms(14),
        &ctx,
    );
    assert!(!app.mpr.as_ref().unwrap().view.is_oblique());
    assert_eq!(app.measurements.get(key).len(), 1);
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);
    let restored_image = app
        .mpr
        .as_ref()
        .unwrap()
        .active_pane()
        .unwrap()
        .frame
        .image()
        .clone();
    assert_image_bits_equal(&restored_image, &before_image);
    assert_eq!(
        source_info(&app.current_info_prefix().unwrap()),
        before_source
    );

    // The D ruler owns R+H/L without rotating the MPR planes.
    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(20), &ctx);
    let cross_before = active_cross(&app);
    let point_before = app.mpr.as_ref().unwrap().view.point_patient();
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::H, Some(egui::Key::H)),
        ],
        ms(21),
        &ctx,
    );
    assert!(!app.mpr.as_ref().unwrap().view.is_oblique());
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point_before);
    assert!(active_cross(&app).angle_deg != cross_before.angle_deg);
    app.process_early_input(&[release_key(egui::Key::H)], ms(22), &ctx);
    app.process_early_input(&[release_key(egui::Key::R)], ms(23), &ctx);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(24),
        &ctx,
    );
    assert!(app.active_tool.is_none());
    assert_eq!(app.measurements.get(key).len(), 1);
}

fn n11l_analytic_hu(point: [f64; 3], spacing: [f64; 3]) -> f64 {
    1000.5 + point[0] / spacing[0] + 10.0 * point[1] / spacing[1] + 100.0 * point[2] / spacing[2]
}

#[test]
fn n11l_oblique_measurements_physical_geometry_stats_and_mask() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([8, 6, 6]);
    let mut app = mpr_app(&ctx, "kddv-test-n11l-oblique", &synthetic, 2, true);
    let active = app.mpr.as_ref().unwrap().view.active_projection();
    assert_eq!(active, MprProjection::Sagittal);
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(0),
        &ctx,
    );
    app.process_early_input(
        &[release_key(egui::Key::L), release_key(egui::Key::R)],
        ms(1),
        &ctx,
    );
    app.flush_mpr_target();
    assert!(app.mpr.as_ref().unwrap().view.is_oblique());
    let (_, active_geometry, _) = render_triptych(&ctx, &mut app, egui::vec2(900.0, 720.0));
    app.view_geometry = Some(active_geometry.expect("sagittal geometry"));

    // Sagittal -> Coronal -> Axial; axial is now an oblique sampled plane.
    press_tab(&mut app, &ctx, 2);
    press_tab(&mut app, &ctx, 3);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    let plane = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(MprProjection::Axial)
        .expect("oblique axial plane");
    assert!(plane.interpolated);
    assert!(
        plane.tilt_from_base_deg > 0.9,
        "{}",
        plane.tilt_from_base_deg
    );
    assert_eq!(plane.kind, PlaneKind::Axial);
    let image = app
        .mpr
        .as_ref()
        .unwrap()
        .active_pane()
        .unwrap()
        .frame
        .image()
        .clone();
    assert_eq!(
        image.pixel_spacing(),
        [plane.row_spacing_mm, plane.column_spacing_mm]
    );
    assert!(image.coverage().is_some());
    assert!(app.current_frame_key().unwrap().is_interpolated());

    // Ellipse tool starts and shows interpolated density statistics.
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(4), &ctx);
    assert_eq!(app.active_tool.expect("ellipse").kind, ToolKind::Ellipse);
    let draft_overlay = app.prepare_tool_overlay();
    assert!(draft_overlay.interpolated);
    let draft_stats = draft_overlay
        .draft
        .expect("ellipse draft")
        .ellipse_stats
        .expect("draft stats");
    assert!(draft_stats.covered_pixels > 0, "{draft_stats:?}");
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(5),
        &ctx,
    );
    assert!(app.active_tool.is_none());

    // Ruler length is one physical column step of this oblique plane.
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d], ms(6), &ctx);
    assert!(matches!(
        app.active_tool.expect("ruler").draft,
        ToolDraft::RulerPending
    ));
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(7), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(8), &ctx);
    let draft = active_ruler(&app);
    assert_eq!(draft.line.a[1], draft.line.b[1]);
    assert!((draft.line.b[0] - draft.line.a[0] - 1.0).abs() < 1e-9);
    let expected_length = plane.column_spacing_mm;
    assert!((draft.line.length_mm(image.pixel_spacing()) - expected_length).abs() < 1e-9);
    let pa = plane.pixel_patient_position(draft.line.a[0], draft.line.a[1]);
    let pb = plane.pixel_patient_position(draft.line.b[0], draft.line.b[1]);
    let patient_length =
        ((pb[0] - pa[0]).powi(2) + (pb[1] - pa[1]).powi(2) + (pb[2] - pa[2]).powi(2)).sqrt();
    assert!((patient_length - expected_length).abs() < 1e-9);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(9),
        &ctx,
    );
    let key = app.current_frame_key().expect("oblique key");
    assert_eq!(app.measurements.get(key).len(), 1);
    match app.measurements.get(key)[0] {
        Measurement::Line(line) => {
            assert!((line.length_mm(image.pixel_spacing()) - expected_length).abs() < 1e-9);
        }
        _ => panic!("expected line"),
    }

    // Cross ruler scales ticks in physical millimetres of this plane.
    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(10), &ctx);
    assert_eq!(
        app.active_tool.expect("cross ruler").kind,
        ToolKind::CrossRuler
    );
    let ruler = active_cross(&app);
    let geometry = app.view_geometry.expect("geometry");
    let scale = app
        .camera()
        .scale(
            f64::from(geometry.area.width()),
            f64::from(geometry.area.height()),
            geometry.image_width,
            geometry.image_height,
        )
        .expect("plane scale");
    let screen0 = app
        .camera()
        .viewport_point_of(
            measure::pixel_to_physical(ruler.center, image.pixel_spacing()),
            f64::from(geometry.area.width()),
            f64::from(geometry.area.height()),
            geometry.image_width,
            geometry.image_height,
        )
        .expect("screen p0");
    let screen1 = app
        .camera()
        .viewport_point_of(
            measure::pixel_to_physical(
                [ruler.center[0] + 1.0, ruler.center[1]],
                image.pixel_spacing(),
            ),
            f64::from(geometry.area.width()),
            f64::from(geometry.area.height()),
            geometry.image_width,
            geometry.image_height,
        )
        .expect("screen p1");
    assert!((screen1[0] - screen0[0] - image.pixel_spacing()[1] * scale).abs() < 1e-6);
    let label_step = cross_label_step_mm(1.0 / scale, CROSS_MIN_LABEL_GAP_POINTS);
    assert!(label_step > 0.0 && label_step.is_finite());
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(11),
        &ctx,
    );
    assert!(app.active_tool.is_none());

    // Fully covered symmetric ellipse: mean equals the analytic HU at its
    // center and the geometric area is pi * rx * ry in millimetres.
    let spacing = image.pixel_spacing();
    let radii = [1.25 * spacing[1], 1.25 * spacing[0]];
    let mut full: Option<(EllipseMeasurement, EllipseStats)> = None;
    'full: for row in 1..image.rows().saturating_sub(1) {
        for column in 1..image.columns().saturating_sub(1) {
            let ellipse =
                EllipseMeasurement::new([column as f64, row as f64], radii).expect("ellipse");
            let stats = measure::ellipse_stats(&image, &ellipse);
            if stats.inside_pixels > 0 && stats.covered_pixels == stats.inside_pixels {
                full = Some((ellipse, stats));
                break 'full;
            }
        }
    }
    let (ellipse, stats) = full.expect("fully covered interior ellipse");
    let center_hu = n11l_analytic_hu(
        plane.pixel_patient_position(ellipse.center[0], ellipse.center[1]),
        synthetic.spacing,
    );
    let mean = stats.mean.expect("analytic mean");
    assert!((mean - center_hu).abs() < 1e-8, "{mean} vs {center_hu}");
    assert!((stats.area_mm2 - ellipse.area_mm2()).abs() < 1e-12);
    assert!((stats.area_mm2 - std::f64::consts::PI * radii[0] * radii[1]).abs() < 1e-12);
    assert_eq!(stats.count, stats.inside_pixels);
    assert!(app.measurements.push(key, Measurement::Ellipse(ellipse)));
    let overlay = app.prepare_tool_overlay();
    assert_eq!(overlay.fixed.len(), 2);
    assert!(overlay.interpolated);
    let overlay_stats = overlay
        .fixed
        .iter()
        .find_map(|fixed| match fixed.measurement {
            Measurement::Ellipse(value) if value == ellipse => fixed.ellipse_stats,
            _ => None,
        })
        .expect("oblique ellipse overlay");
    assert_eq!(overlay_stats, stats);
    let label = ellipse_label_parts_for(
        Some(overlay_stats),
        app.viewer_settings.density,
        overlay.interpolated,
    )
    .join(" · ");
    assert!(label.contains(INTERPOLATED_DENSITY_NOTE), "{label}");

    // Partial coverage on the oblique plane keeps the geometric area and
    // reports covered/inside counts without treating uncovered slots as HU.
    let mut partial: Option<(EllipseMeasurement, EllipseStats)> = None;
    'partial: for mult in [1.5_f64, 3.0, 6.0, 12.0] {
        let partial_radii = [mult * spacing[1], mult * spacing[0]];
        for row in 0..image.rows() {
            for column in 0..image.columns() {
                if !image.is_pixel_covered(column, row) {
                    continue;
                }
                let ellipse = EllipseMeasurement::new([column as f64, row as f64], partial_radii)
                    .expect("partial ellipse");
                let stats = measure::ellipse_stats(&image, &ellipse);
                if stats.is_partial_coverage() {
                    partial = Some((ellipse, stats));
                    break 'partial;
                }
            }
        }
    }
    let (partial_ellipse, partial_stats) = partial.expect("partial coverage on oblique plane");
    assert!(partial_stats.covered_pixels > 0);
    assert!(partial_stats.covered_pixels < partial_stats.inside_pixels);
    assert_eq!(
        partial_stats.area_mm2.to_bits(),
        partial_ellipse.area_mm2().to_bits()
    );
    assert!(app
        .measurements
        .push(key, Measurement::Ellipse(partial_ellipse)));
    let overlay = app.prepare_tool_overlay();
    let partial_overlay_stats = overlay
        .fixed
        .iter()
        .find_map(|fixed| match fixed.measurement {
            Measurement::Ellipse(value) if value == partial_ellipse => fixed.ellipse_stats,
            _ => None,
        })
        .expect("partial overlay stats");
    assert_eq!(partial_overlay_stats, partial_stats);
    let partial_label = ellipse_label_parts_for(
        Some(partial_overlay_stats),
        app.viewer_settings.density,
        overlay.interpolated,
    )
    .join(" · ");
    assert!(
        partial_label.contains("частичное покрытие"),
        "{partial_label}"
    );
    assert!(
        partial_label.contains(INTERPOLATED_DENSITY_NOTE),
        "{partial_label}"
    );
}

#[test]
fn n11l_plane_identity_rotation_return_reset_delete_and_cache() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([10, 8, 7]);
    let mut app = mpr_app(&ctx, "kddv-test-n11l-identity", &synthetic, 3, true);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(0), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(1),
        &ctx,
    );
    let sagittal_key = app.current_frame_key().expect("sagittal key");
    assert_eq!(app.measurements.get(sagittal_key).len(), 1);

    press_tab(&mut app, &ctx, 2);
    press_tab(&mut app, &ctx, 3);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    let axial_index = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .plane_index(MprProjection::Axial);
    let axial_key = app.current_frame_key().expect("axial key");
    assert_ne!(axial_key, sagittal_key);
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(4), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(5),
        &ctx,
    );
    assert_eq!(app.measurements.get(axial_key).len(), 1);
    press_tab(&mut app, &ctx, 6);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    let sagittal_slot = MprProjection::Sagittal.index();
    let axial_slot = MprProjection::Axial.index();
    let coronal_slot = MprProjection::Coronal.index();
    let overlays = app.prepare_mpr_triptych_overlays();
    assert_eq!(overlays[sagittal_slot].fixed.len(), 1);
    assert_eq!(overlays[axial_slot].fixed.len(), 1);
    assert_eq!(overlays[coronal_slot].fixed.len(), 0);

    // Rotation around the active sagittal normal keeps the sagittal plane
    // and its annotation; the neighboring axial plane changes geometry.
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(7),
        &ctx,
    );
    app.flush_mpr_target();
    assert!(app.mpr.as_ref().unwrap().view.is_oblique());
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert_eq!(app.current_frame_key(), Some(sagittal_key));
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);
    assert_eq!(
        app.mpr
            .as_ref()
            .unwrap()
            .view
            .plane_index(MprProjection::Axial),
        axial_index
    );
    let rotated_axial_plane = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(MprProjection::Axial)
        .expect("rotated axial plane");
    assert!(rotated_axial_plane.interpolated);
    let rotated_axial_key = app
        .mpr
        .as_ref()
        .unwrap()
        .frame_key_for(MprProjection::Axial)
        .expect("rotated axial key");
    assert_ne!(rotated_axial_key, axial_key);
    assert_eq!(app.measurements.get(axial_key).len(), 1);
    let overlays = app.prepare_mpr_triptych_overlays();
    assert_eq!(overlays[sagittal_slot].fixed.len(), 1);
    assert_eq!(overlays[axial_slot].fixed.len(), 0);
    assert_eq!(overlays[coronal_slot].fixed.len(), 0);
    assert!(app.ellipse_cache.len() <= 1, "{}", app.ellipse_cache.len());
    assert!(app
        .ellipse_cache
        .iter()
        .all(|(cache_key, _)| cache_key.frame == sagittal_key));

    // Exact reverse rotation returns the same quantized plane keys and only
    // the corresponding base annotation reappears.
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(8), &ctx);
    app.flush_mpr_target();
    assert!(!app.mpr.as_ref().unwrap().view.is_oblique());
    assert_eq!(app.current_frame_key(), Some(sagittal_key));
    assert_eq!(
        app.mpr
            .as_ref()
            .unwrap()
            .frame_key_for(MprProjection::Axial),
        Some(axial_key)
    );
    let overlays = app.prepare_mpr_triptych_overlays();
    assert_eq!(overlays[sagittal_slot].fixed.len(), 1);
    assert_eq!(overlays[axial_slot].fixed.len(), 1);
    app.process_early_input(
        &[
            release_key(egui::Key::H),
            release_key(egui::Key::L),
            release_key(egui::Key::R),
        ],
        ms(9),
        &ctx,
    );

    // Additional rotation steps never accumulate per-angle statistics or
    // create annotations under foreign plane keys.
    for step in 0..4u64 {
        let at = 10 + step * 3;
        app.process_early_input(
            &[
                press(egui::Key::R, Some(egui::Key::R)),
                press(egui::Key::L, Some(egui::Key::L)),
            ],
            ms(at),
            &ctx,
        );
        app.flush_mpr_target();
        app.process_early_input(
            &[release_key(egui::Key::L), release_key(egui::Key::R)],
            ms(at + 1),
            &ctx,
        );
        app.flush_mpr_target();
        let overlays = app.prepare_mpr_triptych_overlays();
        assert_eq!(overlays[sagittal_slot].fixed.len(), 1);
        assert_eq!(overlays[axial_slot].fixed.len(), 0);
        assert!(
            app.ellipse_cache.len() <= 1,
            "step {step}: {}",
            app.ellipse_cache.len()
        );
        assert!(app
            .ellipse_cache
            .iter()
            .all(|(cache_key, _)| cache_key.frame == sagittal_key));
        let current_axial_key = app
            .mpr
            .as_ref()
            .unwrap()
            .frame_key_for(MprProjection::Axial)
            .expect("current axial key");
        assert_ne!(current_axial_key, axial_key);
        assert!(app.measurements.get(current_axial_key).is_empty());
    }

    // A new measurement on the oblique axial plane is accepted; saved
    // annotations stay keyed by their actual plane geometry.
    press_tab(&mut app, &ctx, 30);
    press_tab(&mut app, &ctx, 31);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    let (_, active_geometry, _) = render_triptych(&ctx, &mut app, egui::vec2(900.0, 720.0));
    app.view_geometry = Some(active_geometry.expect("oblique axial geometry"));
    let oblique_axial_key = app.current_frame_key().expect("oblique axial key");
    assert_ne!(oblique_axial_key, axial_key);
    assert!(oblique_axial_key.is_interpolated());
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(32), &ctx);
    assert_eq!(
        app.active_tool.expect("oblique ellipse").kind,
        ToolKind::Ellipse
    );
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(33),
        &ctx,
    );
    assert_eq!(app.measurements.get(oblique_axial_key).len(), 1);
    assert_eq!(app.measurements.get(axial_key).len(), 1);

    // Shift+R reset restores the exact base basis and base annotations only.
    press_tab(&mut app, &ctx, 35);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    let reset_r = key_event(
        egui::Key::R,
        Some(egui::Key::R),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[reset_r], ms(36), &ctx);
    app.flush_mpr_target();
    assert!(!app.mpr.as_ref().unwrap().view.is_oblique());
    assert_eq!(app.current_frame_key(), Some(sagittal_key));
    assert_eq!(
        app.mpr
            .as_ref()
            .unwrap()
            .frame_key_for(MprProjection::Axial),
        Some(axial_key)
    );
    let overlays = app.prepare_mpr_triptych_overlays();
    assert_eq!(overlays[sagittal_slot].fixed.len(), 1);
    assert_eq!(overlays[axial_slot].fixed.len(), 1);
    assert_eq!(app.measurements.get(axial_key).len(), 1);
    assert_eq!(app.measurements.get(oblique_axial_key).len(), 1);
    assert_eq!(app.ellipse_cache.len(), 2);

    // Delete clears every saved annotation on every plane without confirmation.
    app.process_early_input(
        &[press(egui::Key::Delete, Some(egui::Key::Delete))],
        ms(37),
        &ctx,
    );
    assert!(app.measurements.is_empty());
    assert!(app.ellipse_cache.is_empty());
    assert!(app
        .prepare_mpr_triptych_overlays()
        .iter()
        .all(|overlay| overlay.fixed.is_empty()));
    assert_eq!(app.current_frame_key(), Some(sagittal_key));

    // Leaving MPR clears all stored annotations and cached statistics.
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(38), &ctx);
    assert!(app.mpr.is_none());
    assert!(app.measurements.is_empty());
    assert!(app.ellipse_cache.is_empty());
}

fn n17b_render_single_mpr(ctx: &egui::Context, app: &mut KddvApp) {
    app.ensure_mpr_textures(ctx);
    let overlay = app.prepare_tool_overlay();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(900.0, 720.0),
        )),
        ..Default::default()
    };
    let mut drawn = None;
    let mut output = ctx.run_ui(input, |ui| {
        let mpr = app.mpr.as_ref().expect("mpr");
        drawn = Some(draw_mpr_pane(ui, mpr, &app.camera(), false, &overlay));
    });
    output.textures_delta.clear();
    let drawn = drawn.expect("single pane drawn");
    assert!(drawn.showed);
    app.view_geometry = drawn.geometry;
}

fn n17b_cobb_keys(app: &mut KddvApp, ctx: &egui::Context, at: &mut u64) {
    for key in [
        egui::Key::B,
        egui::Key::H,
        egui::Key::Space,
        egui::Key::J,
        egui::Key::Enter,
    ] {
        app.process_early_input(&[press(key, Some(key)), release_key(key)], ms(*at), ctx);
        *at += 1;
    }
}

#[test]
fn n17b_cobb_single_oblique_and_2d_return() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([6, 6, 5]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n17b-cobb-mpr", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 2, loader);
    let mut at = 0u64;
    let key_2d = app.current_frame_key().expect("2d key");
    n17b_cobb_keys(&mut app, &ctx, &mut at);
    assert_eq!(app.measurements.get(key_2d).len(), 1);
    let measurement_2d = match app.measurements.get(key_2d)[0] {
        Measurement::CobbAngle(cobb) => cobb,
        _ => panic!("expected 2d cobb"),
    };
    assert!(app.active_tool.is_none());

    enter_mpr(&mut app, &ctx);
    let sagittal_key = app.current_frame_key().expect("sagittal key");
    assert!(matches!(sagittal_key, FrameKey::Mpr { .. }));
    assert_ne!(sagittal_key, key_2d);
    assert!(app.measurements.get(sagittal_key).is_empty());
    assert!(app.prepare_tool_overlay().fixed.is_empty());
    n17b_render_single_mpr(&ctx, &mut app);
    n17b_cobb_keys(&mut app, &ctx, &mut at);
    assert_eq!(app.measurements.get(sagittal_key).len(), 1);
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);
    let sagittal_measurement = match app.measurements.get(sagittal_key)[0] {
        Measurement::CobbAngle(cobb) => cobb,
        _ => panic!("expected sagittal cobb"),
    };

    // Rotate around the sagittal normal: axial becomes an oblique sampled
    // plane, where a Cobb angle uses that plane's physical spacing and mask.
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(at),
        &ctx,
    );
    app.process_early_input(
        &[release_key(egui::Key::L), release_key(egui::Key::R)],
        ms(at + 1),
        &ctx,
    );
    app.flush_mpr_target();
    assert!(app.mpr.as_ref().unwrap().view.is_oblique());

    // Leaving the active projection cancels a Cobb draft without changing
    // the fixed measurements of the plane that was left.
    app.process_early_input(&[press(egui::Key::B, Some(egui::Key::B))], ms(at + 2), &ctx);
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(at + 3), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(at + 4), &ctx);
    assert!(app.active_tool.is_some());
    press_tab(&mut app, &ctx, at + 5);
    assert!(app.active_tool.is_none());
    press_tab(&mut app, &ctx, at + 6);
    at += 7;
    assert_eq!(app.measurements.get(sagittal_key).len(), 1);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    app.flush_mpr_target();
    let oblique_key = app.current_frame_key().expect("oblique key");
    assert_ne!(oblique_key, sagittal_key);
    assert!(oblique_key.is_interpolated());
    assert!(app.prepare_tool_overlay().fixed.is_empty());
    n17b_render_single_mpr(&ctx, &mut app);
    n17b_cobb_keys(&mut app, &ctx, &mut at);
    assert_eq!(app.measurements.get(oblique_key).len(), 1);
    assert_eq!(app.measurements.get(sagittal_key).len(), 1);
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);
    let oblique_measurement = match app.measurements.get(oblique_key)[0] {
        Measurement::CobbAngle(cobb) => cobb,
        _ => panic!("expected oblique cobb"),
    };
    let spacing = app.current_image_meta().expect("meta").1;
    assert!(oblique_measurement.angle_deg(spacing).is_some());
    assert!(
        cobb_angle_label(&oblique_measurement, spacing).is_some_and(|label| label.ends_with('°'))
    );

    // Returning to the base sagittal plane restores its own measurement.
    press_tab(&mut app, &ctx, at);
    at += 1;
    assert_eq!(app.current_frame_key(), Some(sagittal_key));
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);
    assert_eq!(
        app.measurements.get(sagittal_key)[0],
        Measurement::CobbAngle(sagittal_measurement)
    );

    // V -> 1 returns to 2D with the original 2D Cobb visible and isolated
    // from the MPR-plane annotations.
    app.process_early_input(&[press(egui::Key::V, Some(egui::Key::V))], ms(at), &ctx);
    assert!(app.view_route.chooser_open());
    app.process_early_input(
        &[press(egui::Key::Num1, Some(egui::Key::Num1))],
        ms(at + 1),
        &ctx,
    );
    assert!(app.mpr.is_none());
    assert_eq!(app.current_frame_key(), Some(key_2d));
    assert_eq!(
        app.measurements.get(key_2d)[0],
        Measurement::CobbAngle(measurement_2d)
    );
    let overlay = app.prepare_tool_overlay();
    assert_eq!(overlay.fixed.len(), 1);
    assert_eq!(
        overlay.fixed[0].measurement,
        Measurement::CobbAngle(measurement_2d)
    );
    assert_eq!(app.measurements.get(sagittal_key).len(), 1);
    assert_eq!(app.measurements.get(oblique_key).len(), 1);
}

fn save_mpr_ellipse(app: &mut KddvApp, ctx: &egui::Context, at: &mut u64) -> FrameKey {
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(*at), ctx);
    *at += 1;
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(*at),
        ctx,
    );
    *at += 1;
    app.current_frame_key().expect("mpr measurement key")
}

#[test]
fn mpr_navigation_steps_planes_panel_and_returns_to_series_slice() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([8, 8, 6]);
    let mut app = mpr_app(&ctx, "kddv-test-mpr-measure-nav", &synthetic, 2, false);
    let mut at = 0u64;
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    let mut saved = Vec::new();
    saved.push(save_mpr_ellipse(&mut app, &ctx, &mut at));
    press_tab(&mut app, &ctx, at);
    at += 1;
    saved.push(save_mpr_ellipse(&mut app, &ctx, &mut at));
    press_tab(&mut app, &ctx, at);
    at += 1;
    saved.push(save_mpr_ellipse(&mut app, &ctx, &mut at));
    assert!(app.mpr_scroll(1, 1));
    app.flush_mpr_target();
    saved.push(save_mpr_ellipse(&mut app, &ctx, &mut at));
    assert!(app.mpr_scroll(1, 1));
    app.flush_mpr_target();
    assert!(saved
        .iter()
        .all(|key| *key != app.current_frame_key().unwrap()));
    assert!(app.prepare_tool_overlay().fixed.is_empty());

    app.process_early_input(&[press(egui::Key::N, Some(egui::Key::N))], ms(at), &ctx);
    at += 1;
    let first = app.current_frame_key().expect("first measurement plane");
    assert!(saved.contains(&first));
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);
    let mut cycle = vec![first];
    for _ in 1..saved.len() {
        app.process_early_input(&[press(egui::Key::N, Some(egui::Key::N))], ms(at), &ctx);
        at += 1;
        let next = app.current_frame_key().expect("next measurement plane");
        assert!(saved.contains(&next));
        assert!(!cycle.contains(&next));
        assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);
        cycle.push(next);
    }
    app.process_early_input(&[press(egui::Key::N, Some(egui::Key::N))], ms(at), &ctx);
    at += 1;
    assert_eq!(app.current_frame_key(), Some(first));
    app.process_early_input(&[press(egui::Key::P, Some(egui::Key::P))], ms(at), &ctx);
    at += 1;
    assert_eq!(app.current_frame_key(), Some(cycle[cycle.len() - 1]));

    let target = saved
        .iter()
        .copied()
        .find(|key| Some(*key) != app.current_frame_key())
        .expect("other plane");
    app.process_early_input(&[press(egui::Key::F3, Some(egui::Key::F3))], ms(at), &ctx);
    at += 1;
    assert!(app.measurements_panel);
    app.select_measurement_entry(MeasurementNav {
        key: target,
        index: 0,
    });
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(at),
        &ctx,
    );
    at += 1;
    assert_eq!(app.current_frame_key(), Some(target));
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);
    let other = saved
        .iter()
        .copied()
        .find(|key| *key != target)
        .expect("second plane");
    assert!(app.open_measurement(
        MeasurementNav {
            key: other,
            index: 0,
        },
        ms(at),
    ));
    at += 1;
    assert_eq!(app.current_frame_key(), Some(other));
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);

    let series_key = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 1,
    };
    let line = Measurement::Line(LineMeasurement {
        a: [1.0, 1.0],
        b: [4.0, 1.0],
    });
    assert!(app.measurements.push(series_key, line));
    app.select_measurement_entry(MeasurementNav {
        key: series_key,
        index: 0,
    });
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(at),
        &ctx,
    );
    assert!(app.mpr.is_none());
    assert_eq!(app.current_frame_key(), Some(series_key));
    assert_eq!(requested_position(&app).series, 0);
    assert_eq!(requested_position(&app).slice, 1);
    for key in &saved {
        assert_eq!(app.measurements.get(*key).len(), 1);
    }
}

#[test]
fn mpr_navigation_restores_saved_oblique_plane() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([8, 6, 6]);
    let mut app = mpr_app(&ctx, "kddv-test-mpr-oblique-nav", &synthetic, 2, false);
    let mut at = 0u64;
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(at),
        &ctx,
    );
    at += 1;
    app.process_early_input(
        &[release_key(egui::Key::L), release_key(egui::Key::R)],
        ms(at),
        &ctx,
    );
    at += 1;
    app.flush_mpr_target();
    assert!(app.mpr.as_ref().unwrap().view.is_oblique());
    press_tab(&mut app, &ctx, at);
    at += 1;
    press_tab(&mut app, &ctx, at);
    at += 1;
    app.flush_mpr_target();
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    n17b_render_single_mpr(&ctx, &mut app);
    let oblique_key = save_mpr_ellipse(&mut app, &ctx, &mut at);
    assert!(oblique_key.is_interpolated());
    assert_eq!(app.measurements.get(oblique_key).len(), 1);

    let reset = [key_event(
        egui::Key::R,
        Some(egui::Key::R),
        true,
        egui::Modifiers::SHIFT,
    )];
    app.process_early_input(&reset, ms(at), &ctx);
    at += 1;
    app.flush_mpr_target();
    assert!(!app.mpr.as_ref().unwrap().view.is_oblique());
    assert_ne!(app.current_frame_key(), Some(oblique_key));
    assert!(app.prepare_tool_overlay().fixed.is_empty());

    app.process_early_input(&[press(egui::Key::N, Some(egui::Key::N))], ms(at), &ctx);
    assert_eq!(app.current_frame_key(), Some(oblique_key));
    assert!(app.mpr.as_ref().unwrap().view.is_oblique());
    assert_eq!(app.measurements.get(oblique_key).len(), 1);
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);
}
