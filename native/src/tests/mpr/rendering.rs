use super::*;

#[test]
fn n11b_texture_reuse_dirty_updates_and_invisible_pane_headless() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([12, 8, 6]);
    let mut app = mpr_app(&ctx, "kddv-test-n11b-texture", &synthetic, 2, true);
    let ids = mpr_texture_ids(&app);
    let sagittal = MprProjection::Sagittal;
    let axial = MprProjection::Axial;
    let coronal = MprProjection::Coronal;

    // A window that keeps neighboring planes distinguishable in gray bytes.
    // Ставим её через штатный вход (manual_window): прямой
    // apply_window_to_views не обновляет текущее окно, и пересобранная
    // после прокрутки панель получила бы прежние значения.
    assert!(app.apply_manual_window(WindowValues::new(400, 1400).unwrap()));
    let window_updates = capture_mpr_texture_updates(&ctx, &mut app, &ids);
    assert_eq!(window_updates.len(), 3);
    for (id, delta) in &window_updates {
        assert!(ids.contains(id));
        assert!(delta.pos.is_none());
    }
    assert_eq!(mpr_texture_ids(&app), ids);
    reset_mpr_counts(&mut app);

    let old_gray = gray_image(
        &app.mpr.as_ref().unwrap().panes[sagittal.index()]
            .as_ref()
            .unwrap()
            .frame,
    );
    {
        let mpr = app.mpr.as_mut().unwrap();
        let current = mpr.view.plane_index(sagittal);
        let dimension = mpr.view.plane_dimension(sagittal);
        let (direction, steps) = if current + 4 < dimension {
            (1, 4u32)
        } else if current >= 4 {
            (-1, 4u32)
        } else {
            (1, (dimension - 1 - current) as u32)
        };
        assert!(steps > 0);
        assert!(mpr.view.scroll_active(direction, steps));
    }
    app.flush_mpr_target();
    {
        let mpr = app.mpr.as_ref().unwrap();
        assert_eq!(mpr.plane_builds, [0, 1, 0]);
        let pane = mpr.panes[sagittal.index()].as_ref().unwrap();
        assert_eq!(pane.texture.as_ref().unwrap().id(), ids[sagittal.index()]);
        assert!(pane.texture_dirty);
        assert_eq!(
            mpr.panes[axial.index()]
                .as_ref()
                .unwrap()
                .texture
                .as_ref()
                .unwrap()
                .id(),
            ids[axial.index()]
        );
        assert_eq!(
            mpr.panes[coronal.index()]
                .as_ref()
                .unwrap()
                .texture
                .as_ref()
                .unwrap()
                .id(),
            ids[coronal.index()]
        );
    }
    let updates = capture_mpr_texture_updates(&ctx, &mut app, &ids);
    assert_eq!(
        updates.len(),
        1,
        "only the changed visible panel is uploaded"
    );
    assert_eq!(updates[0].0, ids[sagittal.index()]);
    assert!(updates[0].1.pos.is_none());
    let pane = app.mpr.as_ref().unwrap().panes[sagittal.index()]
        .as_ref()
        .unwrap();
    let new_gray = gray_image(&pane.frame);
    assert_ne!(old_gray, new_gray);
    assert!(updates[0].1.image == egui::ImageData::from(new_gray));
    assert!(!pane.texture_dirty);
    assert_eq!(app.mpr.as_ref().unwrap().texture_loads, [0, 1, 0]);
    assert_eq!(mpr_texture_ids(&app), ids);

    let no_updates = capture_mpr_texture_updates(&ctx, &mut app, &ids);
    assert!(no_updates.is_empty());
    assert_eq!(app.mpr.as_ref().unwrap().texture_loads, [0, 1, 0]);
    assert!(!app.apply_window_to_views(WindowSlot::One, WindowValues::new(400, 1400).unwrap(),));
    assert!(capture_mpr_texture_updates(&ctx, &mut app, &ids).is_empty());
    assert_eq!(app.mpr.as_ref().unwrap().plane_builds, [0, 1, 0]);

    // Collapse to the active sagittal pane; axial and coronal are hidden.
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(5), &ctx);
    assert!(!app.mpr.as_ref().unwrap().layout.is_triptych());
    assert!(app.apply_window_to_views(WindowSlot::One, WindowValues::new(500, 1400).unwrap(),));
    reset_mpr_counts(&mut app);
    let hidden_updates = capture_mpr_texture_updates(&ctx, &mut app, &ids);
    assert_eq!(hidden_updates.len(), 1);
    assert_eq!(hidden_updates[0].0, ids[sagittal.index()]);
    {
        let mpr = app.mpr.as_ref().unwrap();
        assert_eq!(mpr.texture_loads, [0, 1, 0]);
        assert!(!mpr.panes[sagittal.index()].as_ref().unwrap().texture_dirty);
        assert!(mpr.panes[axial.index()].as_ref().unwrap().texture_dirty);
        assert!(mpr.panes[coronal.index()].as_ref().unwrap().texture_dirty);
    }
    assert_eq!(mpr_texture_ids(&app), ids);

    reset_mpr_counts(&mut app);
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(6), &ctx);
    assert!(app.mpr.as_ref().unwrap().layout.is_triptych());
    let expanded_updates = capture_mpr_texture_updates(&ctx, &mut app, &ids);
    assert_eq!(expanded_updates.len(), 2);
    assert!(expanded_updates
        .iter()
        .any(|(id, _)| *id == ids[axial.index()]));
    assert!(expanded_updates
        .iter()
        .any(|(id, _)| *id == ids[coronal.index()]));
    assert!(!expanded_updates
        .iter()
        .any(|(id, _)| *id == ids[sagittal.index()]));
    let mpr = app.mpr.as_ref().unwrap();
    assert_eq!(mpr.texture_loads, [1, 0, 1]);
    for (id, delta) in expanded_updates {
        let projection = MprProjection::ALL
            .into_iter()
            .find(|projection| ids[projection.index()] == id)
            .unwrap();
        let pane = mpr.panes[projection.index()].as_ref().unwrap();
        let expected: egui::ImageData = gray_image(&pane.frame).into();
        assert!(delta.image == expected, "{projection:?}");
        assert!(!pane.texture_dirty);
    }
    assert_eq!(mpr_texture_ids(&app), ids);
}

#[test]
fn n11i0_masked_mpr_pane_texture_uses_background_and_window_cache() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([12, 8, 6]);
    let mut app = mpr_app(&ctx, "kddv-test-n11i0-mask", &synthetic, 2, true);
    let sagittal = MprProjection::Sagittal;
    let ids = mpr_texture_ids(&app);
    let (projection, index, geometry, texture, columns, rows, spacing) = {
        let mpr = app.mpr.as_ref().expect("mpr");
        let pane = mpr.panes[sagittal.index()].as_ref().expect("pane");
        let image = pane.frame.image();
        (
            pane.projection,
            pane.index,
            pane.geometry,
            pane.texture.clone(),
            image.columns(),
            image.rows(),
            image.pixel_spacing(),
        )
    };
    let invalid = |column: usize, row: usize| (column + row) % 3 == 0;
    let mut hu = Vec::with_capacity(columns * rows);
    let mut valid = Vec::with_capacity(columns * rows);
    for row in 0..rows {
        for column in 0..columns {
            if invalid(column, row) {
                hu.push(f64::NAN);
                valid.push(false);
            } else {
                hu.push(if (column + row) % 2 == 0 {
                    0.0
                } else {
                    -1000.0
                });
                valid.push(true);
            }
        }
    }
    let mask = kddv_native::frame::CoverageMask::from_validity(columns * rows, |idx| valid[idx])
        .expect("mask");
    let image = kddv_native::frame::Image::new(columns, rows, spacing, hu)
        .expect("image")
        .with_coverage(mask)
        .expect("mask");
    let slot = WindowSlot::One;
    let values = WindowValues::new(400, 40).expect("window");
    app.mpr.as_mut().unwrap().panes[sagittal.index()] = Some(MprPane::from_image(
        projection, index, geometry, image, slot, values, texture,
    ));
    reset_mpr_counts(&mut app);
    let updates = capture_mpr_texture_updates(&ctx, &mut app, &ids);
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].0, ids[sagittal.index()]);
    assert_eq!(mpr_texture_ids(&app), ids);
    let pane_image = {
        let pane = app.mpr.as_ref().unwrap().panes[sagittal.index()]
            .as_ref()
            .unwrap();
        assert!(!pane.texture_dirty);
        assert!(pane.frame.image().coverage().is_some());
        gray_image(&pane.frame)
    };
    assert!(updates[0].1.image == egui::ImageData::from(pane_image.clone()));
    let background = [BACKGROUND.r(), BACKGROUND.g(), BACKGROUND.b()];
    let check_background = |image: &egui::ColorImage| {
        let pixels = image.pixels();
        assert_eq!(pixels.len(), columns * rows);
        for row in 0..rows {
            for column in 0..columns {
                let pixel = pixels[row * columns + column];
                if invalid(column, row) {
                    assert_eq!(
                        [pixel.r(), pixel.g(), pixel.b()],
                        background,
                        "uncovered pixel {column}/{row}"
                    );
                } else {
                    assert_eq!(pixel.r(), pixel.g());
                    assert_eq!(pixel.g(), pixel.b());
                }
            }
        }
    };
    check_background(&pane_image);

    let next_values = WindowValues::new(1200, -500).expect("window 2");
    assert!(app.apply_window_to_views(slot, next_values));
    let updates2 = capture_mpr_texture_updates(&ctx, &mut app, &ids);
    let sagittal_update = updates2
        .iter()
        .find(|(id, _)| *id == ids[sagittal.index()])
        .expect("sagittal texture update");
    let pane_image2 = {
        let pane = app.mpr.as_ref().unwrap().panes[sagittal.index()]
            .as_ref()
            .unwrap();
        assert!(!pane.texture_dirty);
        gray_image(&pane.frame)
    };
    assert!(sagittal_update.1.image == egui::ImageData::from(pane_image2.clone()));
    assert_ne!(pane_image, pane_image2);
    check_background(&pane_image2);
    assert_eq!(mpr_texture_ids(&app), ids);
}

#[test]
fn n11i_ui_sampled_shifted_variable_series_tab_m_mask_im_and_restore() {
    let ctx = egui::Context::default();
    let depths = [0.0_f64, 1.0, 3.0, 5.0];
    let shifts_x = [0.0_f64, 0.15, 0.3, 0.45];
    let shifts_y = [0.0_f64, -0.15, -0.3, -0.45];
    let instances = [40_i64, 30, 20, 10];
    let frames: Vec<FrameRef> = (0..4)
        .map(|z| FrameRef {
            path: PathBuf::from(format!("s{z}.dcm")),
            source: FrameSource::File(PathBuf::from(format!("s{z}.dcm"))),
            sop_instance_uid: format!("sop.{z}"),
            instance_number: Some(instances[z]),
            projection_mm: depths[z],
            position: [10.0 + shifts_x[z], 20.0 + shifts_y[z], 30.0 + depths[z]],
            orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            pixel_spacing: [1.0, 1.0],
            rows: 3,
            columns: 4,
        })
        .collect();
    let series = Series {
        study_instance_uid: "study".into(),
        series_instance_uid: "series".into(),
        series_number: Some(1),
        frames: frames.clone(),
        ..Series::default()
    };
    let reader: FrameReader = Arc::new(move |frame: &FrameRef, _cancel: &CancelFlag| {
        let z = frame
            .sop_instance_uid
            .trim_start_matches("sop.")
            .parse::<usize>()
            .expect("frame index");
        Ok(sampled_image(z, frame.instance_number))
    });
    let loader = MprLoader::spawn_with_reader("kddv-test-n11i-ui", || {}, reader).expect("loader");
    let mut app = directory_app_with_series(&[0]);
    app.mpr_loader = Some(loader);
    let catalog = Catalog {
        series: vec![series],
        skipped: 0,
        sources_total: 1,
        sources_failed: 0,
    };
    let mut session = kddv_native::session::Session::new(catalog);
    let req = session.sync().expect("initial request");
    assert!(matches!(
        session.handle_response(
            DecodeResponse {
                generation: 0,
                id: req.id,
                result: Ok(sampled_image(0, Some(instances[0]))),
            },
            8192,
        ),
        ResponseOutcome::Shown { .. }
    ));
    assert!(session.navigate_slice(1));
    let req = session.sync().expect("next request");
    let shown_image = sampled_image(1, Some(instances[1]));
    assert!(matches!(
        session.handle_response(
            DecodeResponse {
                generation: 0,
                id: req.id,
                result: Ok(shown_image.clone()),
            },
            8192,
        ),
        ResponseOutcome::Shown { .. }
    ));
    let frame = FrameState::from_image_with_window(
        shown_image,
        WindowSlot::default(),
        default_window_values(WindowSlot::default()),
    );
    let width = frame.image().display_width();
    let height = frame.image().display_height();
    let texture = ctx.load_texture(
        "n11i-shown",
        gray_image(&frame),
        egui::TextureOptions::LINEAR,
    );
    app.state = ViewState::Directory(DirectoryView {
        workspace: Workspace::from_session(session),
        shown: Some(LoadedView { frame, texture }),
        other_views: [None, None, None],
        skipped: 0,
        sources_total: 1,
        sources_failed: 0,
    });
    app.view_geometry = Some(ViewGeometry {
        area: egui::Rect::from_min_size(egui::pos2(10.0, 40.0), egui::vec2(800.0, 600.0)),
        image_width: width,
        image_height: height,
    });
    app.camera_mut().reset_fit(width, height);
    app.set_camera_key(Some(CameraKey::Series {
        generation: 0,
        series: 0,
    }));

    enter_mpr(&mut app, &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    let point = app.mpr.as_ref().unwrap().view.point_patient();
    let info = app.current_info_prefix().unwrap();
    assert!(info.contains("интерп."), "{info}");
    assert!(info.contains("Исх. срез 2/4 · Im 30"), "{info}");
    let (sagittal_image, sagittal_spacing, sagittal_point) = {
        let pane = app.mpr.as_ref().unwrap().active_pane().unwrap();
        (
            pane.frame.image().clone(),
            pane.frame.image().pixel_spacing(),
            app.mpr.as_ref().unwrap().view.point_patient(),
        )
    };
    let _ = sagittal_spacing;
    assert!(sagittal_image.coverage().is_some());
    assert_eq!(sagittal_point, point);
    let mut saw_uncovered = false;
    for row in 0..sagittal_image.rows() {
        for column in 0..sagittal_image.columns() {
            if !sagittal_image.is_pixel_covered(column, row) {
                saw_uncovered = true;
                assert!(sagittal_image.hu_at(column, row).is_none());
            }
        }
    }
    assert!(saw_uncovered);

    // Tab cycles through interpolated sections and the exact source frame,
    // keeping the patient point and the Im of the nearest actual source frame.
    for expected in [
        MprProjection::Coronal,
        MprProjection::Axial,
        MprProjection::Sagittal,
    ] {
        press_tab(&mut app, &ctx, 1);
        assert_eq!(app.mpr.as_ref().unwrap().view.active_projection(), expected);
        assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
        let info = app.current_info_prefix().unwrap();
        assert!(info.contains("Исх. срез 2/4 · Im 30"), "{info}");
        if expected == MprProjection::Axial {
            assert!(!info.contains("интерп."), "{info}");
        } else {
            assert!(info.contains("интерп."), "{info}");
        }
    }

    // M opens all three panels; the unshifted source frame has no mask while
    // reconstructed panels carry one.
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(5), &ctx);
    assert!(app.mpr.as_ref().unwrap().layout.is_triptych());
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    let expected_depth_step = (depths[3] - depths[0]) / (depths.len() - 1) as f64;
    for projection in MprProjection::ALL {
        let pane = app
            .mpr
            .as_ref()
            .unwrap()
            .pane_for(projection)
            .unwrap_or_else(|| panic!("missing {projection:?} pane"));
        let spacing = pane.frame.image().pixel_spacing();
        if projection == MprProjection::Axial {
            assert_eq!(spacing, [1.0, 1.0], "{projection:?}");
            assert!(pane.frame.image().coverage().is_none());
        } else {
            assert!(
                (spacing[0] - expected_depth_step).abs() < 1e-12,
                "{projection:?}: {spacing:?}"
            );
            assert_eq!(spacing[1], 1.0, "{projection:?}");
            assert!(pane.frame.image().coverage().is_some(), "{projection:?}");
        }
    }
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(6), &ctx);
    assert!(!app.mpr.as_ref().unwrap().layout.is_triptych());
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);

    // Crosshair visibility and measurement remain available on sampled panes.
    app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], ms(7), &ctx);
    assert!(app.mpr.as_ref().unwrap().crosshair_visible);
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d], ms(8), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(9), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(10), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(11),
        &ctx,
    );
    let key = app.current_frame_key().unwrap();
    assert!(matches!(key, FrameKey::Mpr { .. }));
    assert_eq!(app.measurements.get(key).len(), 1);

    // Restoring 2D after MPR uses the exact current source frame from the
    // compact store with its original spacing and pixels.
    app.mpr_scroll(1, 1);
    app.flush_mpr_target();
    assert!(app.restore_2d_from_mpr());
    assert_eq!(
        app.mpr.as_ref().unwrap().view.source_frame_index(&frames),
        Some(1)
    );
    let restored = shown_frame(&app).image();
    assert_eq!(restored.pixel_spacing(), [1.0, 1.0]);
    let expected = sampled_image(1, Some(instances[1]));
    assert_eq!(restored.columns(), expected.columns());
    assert_eq!(restored.rows(), expected.rows());
    for row in 0..restored.rows() {
        for column in 0..restored.columns() {
            assert_eq!(
                restored.hu_at(column, row).unwrap().to_bits(),
                expected.hu_at(column, row).unwrap().to_bits()
            );
        }
    }
}
