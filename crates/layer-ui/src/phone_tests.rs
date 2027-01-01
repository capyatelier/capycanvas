fn phone_session(viewport: [u32; 2]) -> UiSession<Recorder> {
    let mut s = session(Platform::Gtk);
    s.mutate_session(|m| m.workspace.layout = WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap();
    s.set_viewport(viewport.map(|v| v as f32), viewport).unwrap();
    s
}

fn phone_session_for(platform: Platform, preset: WorkspacePreset, viewport: [u32; 2]) -> UiSession<Recorder> {
    let mut s = session(platform);
    if crate::phone_window(viewport.map(|v| v as f32)) && platform.native_phone_system_bars() {
        s.set_device_class(DeviceClass::Phone);
    }
    s.mutate_session(|m| m.workspace.layout = preset.layout(platform)).unwrap();
    s.state.phone.preset = preset;
    s.set_viewport(viewport.map(|v| v as f32), viewport).unwrap();
    s
}

fn phone_metrics(
    viewport: [u32; 2],
    insets: [f32; 4],
    safe_area: [f32; 4],
    corners: [f32; 4],
    gesture_insets: [f32; 4],
    bars_visible: bool,
    keyboard: f32,
) -> UiAction {
    UiAction::Phone {
        action: PhoneAction::Metrics {
            native: viewport.map(|v| v as f32),
            native_counts: [0, 0],
            insets,
            corners,
            safe_area,
            gesture_insets,
            bars_visible,
            status_bar_top: 0.,
            movable: false,
            keyboard,
        },
    }
}

#[test]
fn phone_grid_shapes_match_spec_across_counts_and_widths() {
    let expected_c7 = [
        (0, (0, 0)), (1, (1, 1)), (2, (2, 1)), (3, (3, 1)), (4, (4, 1)),
        (5, (5, 1)), (6, (6, 1)), (7, (7, 1)), (8, (4, 2)), (9, (3, 3)),
        (10, (5, 2)), (11, (6, 2)), (12, (6, 2)), (13, (7, 2)), (14, (7, 2)),
        (15, (5, 3)), (16, (4, 4)), (17, (6, 3)), (18, (6, 3)), (19, (7, 3)),
        (20, (5, 4)), (21, (7, 3)),
    ];
    for (n, want) in expected_c7 {
        assert_eq!(crate::phone_grid_shape(n, 7), want, "n={n} c_max=7");
    }
    for max_cols in 5..=7 {
        for n in 1..=PhoneLayout::MAX_TILES {
            let (cols, rows) = crate::phone_grid_shape(n, max_cols);
            assert!((1..=max_cols).contains(&cols), "n={n} max_cols={max_cols} -> ({cols},{rows})");
            assert!(rows >= 1 && cols * rows >= n, "n={n} max_cols={max_cols} -> ({cols},{rows})");
            if cols * rows == n {
                assert!(cols >= rows, "complete rectangle prefers wider: n={n} -> ({cols},{rows})");
            } else {
                assert_eq!(rows, n.div_ceil(max_cols), "n={n} max_cols={max_cols}");
                assert_eq!(cols, n.div_ceil(rows), "n={n} max_cols={max_cols}");
            }
        }
    }
}

#[test]
fn phone_grid_geometry_handles_portrait_landscape_swap_and_desktop_window_pill() {
    let mut s = phone_session_for(Platform::Android, WorkspacePreset::Photographer, [390, 844]);
    s.dispatch(phone_metrics([390, 844], [0., 32., 0., 0.], [0., 32., 0., 24.], [44.; 4], [0.; 4], false, 0.)).unwrap();
    let p = s.phone_layout().unwrap();
    assert!(!p.landscape && !p.swapped);
    assert_eq!((p.cols, p.rows), (6, 2));
    assert_eq!(p.window_pills, [None, None]);
    assert!(p.window_pill().is_none());
    assert_eq!(p.title, Bounds::default());
    assert_eq!(p.controls, [Bounds::default(); 2]);
    assert_eq!(p.grid, Bounds { x: 12., y: 40., width: 298., height: 98. });
    assert_eq!(p.tiles.len(), 12);
    assert!(p.empty_cells.is_empty());
    assert_eq!(p.tiles[0], Bounds { x: 12., y: 40., width: 48., height: 48. });
    assert_eq!(p.tiles[6], Bounds { x: 12., y: 90., width: 48., height: 48. });
    assert_eq!(p.slider_edge, Edge::Right);
    assert!(p.sliders_peek);
    assert_eq!(p.size.x, 370.);
    assert_eq!(p.size_active.x, 342.);
    assert_eq!(p.strength.x, 370.);
    assert_eq!(p.strength_active.x, 342.);
    assert_eq!(p.strength.y - (p.size.y + p.size.height), 12.);

    s.dispatch(UiAction::Phone { action: PhoneAction::SwapSides }).unwrap();
    let p_swapped = s.phone_layout().unwrap();
    assert!(!p_swapped.landscape && p_swapped.swapped);
    assert_eq!(p_swapped.grid, Bounds { x: 12., y: 40., width: 298., height: 98. });
    assert_eq!(p_swapped.slider_edge, Edge::Left);
    assert!(p_swapped.sliders_peek);
    assert_eq!(p_swapped.size.x, -20.);
    assert_eq!(p_swapped.size_active.x, 8.);
    assert_eq!(p_swapped.strength.x, -20.);
    assert_eq!(p_swapped.strength_active.x, 8.);
    s.dispatch(UiAction::Phone { action: PhoneAction::SwapSides }).unwrap();

    s.set_viewport([844., 390.], [844, 390]).unwrap();
    s.dispatch(phone_metrics([844, 390], [32., 0., 0., 0.], [32., 0., 0., 0.], [44.; 4], [0.; 4], false, 0.)).unwrap();
    let land = s.phone_layout().unwrap();
    assert!(land.landscape && !land.swapped);
    assert_eq!(land.grid, Bounds { x: 40., y: 12., width: 98., height: 298. });
    assert_eq!(land.tiles[0], Bounds { x: 40., y: 12., width: 48., height: 48. });
    assert_eq!(land.tiles[1], Bounds { x: 40., y: 62., width: 48., height: 48. });
    assert_eq!(land.tiles[6], Bounds { x: 90., y: 12., width: 48., height: 48. });
    assert_eq!(land.slider_edge, Edge::Right);
    assert!(!land.sliders_peek);
    assert_eq!(land.strength.x, 796.);
    assert_eq!(land.size.x, land.strength.x - PhoneLayout::SLIDER_WIDTH - PhoneLayout::SLIDER_GAP);
    assert_eq!(land.size_active.x, land.size.x);
    assert_eq!(land.size.height, PhoneLayout::SLIDER_MAX_LENGTH);

    s.dispatch(UiAction::Phone { action: PhoneAction::SwapSides }).unwrap();
    let swapped = s.phone_layout().unwrap();
    assert!(swapped.landscape && swapped.swapped);
    assert_eq!(swapped.grid.x + swapped.grid.width, 844. - 8.);
    assert_eq!(swapped.tiles[0].x + swapped.tiles[0].width, swapped.grid.x + swapped.grid.width);
    assert_eq!(swapped.tiles[0].y, swapped.grid.y);
    assert_eq!(swapped.slider_edge, Edge::Left);
    assert_eq!(swapped.size.x, 40.);

    let mut desktop = phone_session_for(Platform::Gtk, WorkspacePreset::Painter, [390, 844]);
    desktop.dispatch(UiAction::Phone {
        action: PhoneAction::Metrics {
            native: [0., 108.],
            native_counts: [0, 3],
            insets: [0.; 4],
            corners: [0.; 4],
            safe_area: [0.; 4],
            gesture_insets: [0.; 4],
            bars_visible: false,
            status_bar_top: 0.,
            movable: true,
            keyboard: 0.,
        },
    }).unwrap();
    let dp = desktop.phone_layout().unwrap();
    let pill = dp.window_pills[1].expect("desktop narrow window has glass pill");
    assert!(dp.window_pills[0].is_none());
    assert_eq!(dp.window_pill(), Some(pill));
    assert_eq!(dp.title, pill);
    assert_eq!(dp.controls[1].height, PhoneLayout::WINDOW_PILL_HEIGHT);
    assert_eq!(dp.controls[1].width, 108.);
    assert!(pill.width > dp.controls[1].width);
    assert!(((pill.y + pill.height * 0.5) - (dp.grid.y + PhoneLayout::TILE_SIZE * 0.5)).abs() < 0.01);
    assert_eq!(dp.grid.y, PhoneLayout::CAMERA_MARGIN);
    assert!(dp.grid.x + dp.grid.width + PhoneLayout::WINDOW_PILL_GAP <= pill.x + 0.01);
    assert_eq!((dp.cols, dp.rows), (3, 2));
}

#[test]
fn phone_sheet_stops_match_design_and_merge_or_fall_back_to_full_page() {
    let mut s = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, [390, 844]);
    s.dispatch(phone_metrics([390, 844], [0., 32., 0., 0.], [0., 32., 0., 24.], [44.; 4], [0.; 4], false, 0.)).unwrap();
    let p = s.phone_layout().unwrap();
    let normal = p.sheet_layout(false);
    assert_eq!(normal.edge, Edge::Bottom);
    assert!(!normal.full_page && !normal.merged);
    assert_eq!(normal.open, Bounds { x: 8., y: 844. - 8. - 390., width: 374., height: 390. });
    assert_eq!(normal.expanded, Bounds { x: 8., y: 844. - 8. - 626., width: 374., height: 626. });
    assert_eq!(normal.stops, vec![0., 390., 626.]);
    assert_eq!(normal.content_padding, [0., 0., 0., 5.]);
    assert_eq!(normal.corner_radii, [35., 35., 36., 36.]);

    let tall = p.sheet_layout(true);
    assert_eq!(tall.open.height, 448.);
    assert_eq!(tall.expanded.height, 626.);
    assert_eq!(tall.stops, vec![0., 448., 626.]);

    s.set_viewport([844., 390.], [844, 390]).unwrap();
    s.dispatch(phone_metrics([844, 390], [32., 0., 0., 0.], [32., 0., 16., 0.], [44.; 4], [0.; 4], false, 0.)).unwrap();
    let land = s.phone_layout().unwrap();
    let ls = land.sheet_layout(false);
    assert_eq!(ls.edge, Edge::Right);
    assert_eq!(ls.open.width, 390.);
    assert_eq!(ls.expanded.width, 626.);
    assert_eq!(ls.content_padding[2], 0.);
    assert_eq!(land.sheet_layout(true).open.width, 448.);

    s.dispatch(UiAction::Phone { action: PhoneAction::SwapSides }).unwrap();
    assert_eq!(s.phone_layout().unwrap().sheet_layout(false).edge, Edge::Left);

    let mut kb = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, [390, 844]);
    kb.dispatch(phone_metrics([390, 844], [0., 32., 0., 0.], [0., 32., 0., 0.], [44.; 4], [0.; 4], true, 0.)).unwrap();
    let without = kb.phone_layout().unwrap().sheet_layout(false);
    let tallest_keyboard = 844. - without.expanded.y - PhoneLayout::SHEET_MIN_EXPANDED;
    let with_keyboard = |kb: &mut UiSession<Recorder>, keyboard: f32| {
        kb.dispatch(phone_metrics([390, 844], [0., 32., 0., 0.], [0., 32., 0., 0.], [44.; 4], [0.; 4], true, keyboard)).unwrap();
        kb.phone_layout().unwrap().sheet_layout(false)
    };
    let with = with_keyboard(&mut kb, tallest_keyboard);
    assert_eq!(with.keyboard_top, 844. - tallest_keyboard);
    assert_eq!(with.expanded.y + PhoneLayout::SHEET_MIN_EXPANDED, with.keyboard_top, "the expanded sheet shows the least it may above the keyboard");
    assert_eq!(PhoneSheetLayout { keyboard_top: without.keyboard_top, ..with }, without, "a keyboard that leaves enough of the sheet never moves or reshapes it");
    let covered = with_keyboard(&mut kb, tallest_keyboard + 1.);
    assert!(covered.full_page, "a keyboard that leaves too little of the expanded sheet makes it a full page");
    assert_eq!((covered.full_bounds, covered.open), (without.full_bounds, without.full_bounds), "the full page covers the whole window behind the keyboard");
    assert_eq!(PhoneSheetLayout { keyboard_top: without.keyboard_top, ..with_keyboard(&mut kb, 0.) }, without, "the sheet comes back when the keyboard goes");

    let mut short = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, [390, 300]);
    short.dispatch(phone_metrics([390, 300], [0., 32., 0., 0.], [0., 32., 0., 0.], [0.; 4], [0.; 4], false, 0.)).unwrap();
    let full = short.phone_layout().unwrap().sheet_layout(false);
    assert!(full.full_page);
    assert_eq!(full.stops, vec![0., full.full_bounds.width]);
    assert_eq!(full.open, full.full_bounds);

    let mut close_stops = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, [390, 448]);
    close_stops.dispatch(phone_metrics([390, 448], [0., 32., 0., 0.], [0., 32., 0., 0.], [0.; 4], [0.; 4], false, 0.)).unwrap();
    let merged = close_stops.phone_layout().unwrap().sheet_layout(false);
    assert!(merged.merged && !merged.full_page);
    assert_eq!(merged.stops, vec![0., merged.expanded.height]);
    assert_eq!(merged.open, merged.expanded);
}

#[test]
fn android_exclusion_rects_follow_selective_claims_and_budget_table() {
    let contains_point = |rects: &[Bounds], pt: [f32; 2]| {
        rects.iter().any(|r| r.contains(pt[0], pt[1]))
    };
    let side_height = |rects: &[Bounds], w: f32, right: bool| -> f32 {
        rects.iter()
            .filter(|r| if right { r.x + r.width >= w - 0.5 } else { r.x <= 0.5 })
            .map(|r| r.height)
            .sum()
    };

    let cases = [
        ("portrait_hidden_unswapped", [390, 844], [0., 32., 0., 0.], false, false, 0., false),
        ("portrait_hidden_swapped", [390, 844], [0., 32., 0., 0.], true, false, 0., false),
        ("portrait_bars_unswapped", [390, 844], [0., 32., 0., 0.], false, true, 0., false),
        ("portrait_bars_swapped", [390, 844], [0., 32., 0., 0.], true, true, 0., false),
        ("portrait_keyboard_unswapped", [390, 844], [0., 32., 0., 0.], false, false, 280., false),
        ("landscape_hidden_unswapped", [844, 390], [32., 0., 0., 0.], false, false, 0., false),
        ("landscape_hidden_swapped", [844, 390], [0., 0., 32., 0.], true, false, 0., false),
        ("landscape_bars_unswapped", [844, 390], [32., 0., 0., 0.], false, true, 0., false),
        ("landscape_bars_swapped", [844, 390], [0., 0., 32., 0.], true, true, 0., false),
        ("portrait_blocked", [390, 844], [0., 32., 0., 0.], false, false, 0., true),
    ];

    for (name, vp, safe, swap, bars, kb, blocked) in cases {
        let mut s = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, vp);
        if swap {
            s.dispatch(UiAction::Phone { action: PhoneAction::SwapSides }).unwrap();
        }
        s.dispatch(phone_metrics(vp, safe, safe, [0.; 4], [30., 0., 28., 0.], bars, kb)).unwrap();
        let p = s.phone_layout().unwrap();
        let thumbs = [p.size.y + p.size.height * 0.5, p.strength.y + p.strength.height * 0.5];
        let rects = p.android_exclusion_rects(blocked, true, thumbs, 1.0);
        let [w, h] = vp.map(|v| v as f32);

        if blocked {
            assert!(rects.is_empty(), "{name}: blocked must claim nothing");
            continue;
        }
        let left_h = side_height(&rects, w, false);
        let right_h = side_height(&rects, w, true);
        assert!(left_h < h - 1.0 && right_h < h - 1.0, "{name}: never claim the whole edge");

        let slider_x = if p.slider_edge == Edge::Left { 10. } else { w - 10. };
        let free_slider_edge_y = h - 4.;
        let grid_edge = if p.landscape && p.swapped { Edge::Right } else { Edge::Left };
        let grid_x = if grid_edge == Edge::Left { 10. } else { w - 10. };
        let grid_mid_y = p.grid.y + p.grid.height * 0.5;

        assert!(contains_point(&rects, [slider_x, thumbs[0]]), "{name}: thumb 0 claimed");
        assert!(contains_point(&rects, [slider_x, thumbs[1]]), "{name}: thumb 1 claimed");
        assert!(!contains_point(&rects, [slider_x, free_slider_edge_y]), "{name}: below rails stays unclaimed for Back");

        if !bars && kb <= 0. {
            assert!(contains_point(&rects, [slider_x, p.size.y + 4.]), "{name}: top of size rail claimed when uncapped");
            assert!(contains_point(&rects, [slider_x, p.strength.y + p.strength.height - 4.]), "{name}: bottom of strength rail claimed when uncapped");
            assert!(contains_point(&rects, [grid_x, grid_mid_y]), "{name}: grid leading edge claimed when uncapped");
            if p.slider_edge != grid_edge {
                assert!(!contains_point(&rects, [grid_x, h - 4.]), "{name}: below grid stays unclaimed for Back");
            } else {
                let other_x = if p.slider_edge == Edge::Left { w - 10. } else { 10. };
                assert!(!contains_point(&rects, [other_x, h * 0.5]), "{name}: opposite edge stays completely unclaimed");
            }
        } else {
            assert!(left_h <= 200. + 0.5 && right_h <= 200. + 0.5, "{name}: capped to 200 dp per side (L={left_h}, R={right_h})");
            let slider_side_h = if p.slider_edge == Edge::Left { left_h } else { right_h };
            let full_rails = p.size.height + p.strength.height;
            assert!((slider_side_h - full_rails.min(200.)).abs() < 1.0, "{name}: slider edge uses thumbs + rest of rails up to 200 (got {slider_side_h})");
            if p.slider_edge != grid_edge {
                let grid_side_h = if grid_edge == Edge::Left { left_h } else { right_h };
                assert!((grid_side_h - p.grid.height.min(200.)).abs() < 1.0, "{name}: separate grid side gets its own 200 dp budget");
                assert!(contains_point(&rects, [grid_x, p.grid.y + 4.]), "{name}: separate grid leading edge claimed");
            }
        }
    }

    let mut short = phone_session_for(Platform::Android, WorkspacePreset::Painter, [240, 300]);
    short.dispatch(phone_metrics([240, 300], [0.; 4], [0.; 4], [0.; 4], [24., 0., 24., 0.], true, 0.)).unwrap();
    let sp_default = short.phone_layout().unwrap();
    assert!(!sp_default.landscape && sp_default.slider_edge == Edge::Right);
    short.dispatch(UiAction::Phone { action: PhoneAction::SwapSides }).unwrap();
    let sp = short.phone_layout().unwrap();
    assert!(!sp.landscape && sp.slider_edge == Edge::Left);
    assert!(sp.size.height > 0. && sp.size.height + sp.strength.height < 200.);
    let short_thumbs = [sp.size.y + sp.size.height * 0.5, sp.strength.y + sp.strength.height * 0.5];
    let short_rects = sp.android_exclusion_rects(false, true, short_thumbs, 1.0);
    let left_h = side_height(&short_rects, 240., false);
    assert!(left_h <= 200. + 0.5);
    assert!(contains_point(&short_rects, [10., sp.grid.y + 4.]), "short portrait rails leave remaining 200 dp budget for grid on shared left edge");

    let mut uncapped_thumb = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, [390, 844]);
    uncapped_thumb.dispatch(phone_metrics([390, 844], [0., 32., 0., 0.], [0., 32., 0., 0.], [0.; 4], [24., 0., 24., 0.], false, 0.)).unwrap();
    let up = uncapped_thumb.phone_layout().unwrap();
    assert_eq!(up.slider_edge, Edge::Right);
    let near_top = up.size.y + 8.;
    let near_bot = up.strength.y + up.strength.height - 8.;
    let uncapped_rects = up.android_exclusion_rects(false, true, [near_top, near_bot], 1.0);
    assert!(contains_point(&uncapped_rects, [380., up.size.y - 10.]), "uncapped claims 48 dp thumb band extending above rail start");
    assert!(contains_point(&uncapped_rects, [380., up.strength.y + up.strength.height + 10.]), "uncapped claims 48 dp thumb band extending below rail end");
    assert!(!contains_point(&uncapped_rects, [10., up.size.y + 20.]), "opposite left edge stays free for Back below grid");

    for scale in [2.0_f32, 2.625, 3.0] {
        let mut frac = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, [390, 844]);
        frac.dispatch(phone_metrics([390, 844], [0., 32., 0., 0.], [0., 32., 0., 0.], [0.; 4], [24., 0., 24., 0.], true, 0.)).unwrap();
        let fp = frac.phone_layout().unwrap();
        let thumbs = [300.25_f32, 500.25_f32];
        let cap_px = (200.0_f64 * f64::from(scale)).floor() as i32;
        let px_rects = fp.android_exclusion_pixels(false, true, thumbs, scale);
        let px_left: i32 = px_rects.iter().filter(|r| r[0] == 0).map(|r| r[3] - r[1]).sum();
        assert!(px_left <= cap_px, "scale={scale}: pixel budget {px_left} <= {cap_px}");
        let logical_rects = fp.android_exclusion_rects(false, true, thumbs, scale);
        let outward_px_left: i32 = logical_rects
            .iter()
            .filter(|r| r.x <= 0.5)
            .map(|r| {
                let top = (f64::from(r.y) * f64::from(scale)).floor() as i32;
                let bot = (f64::from(r.y + r.height) * f64::from(scale)).ceil() as i32;
                bot - top
            })
            .sum();
        assert!(outward_px_left <= cap_px, "scale={scale}: outward rounded logical rects {outward_px_left} <= {cap_px}");
    }

    let mut zen = phone_session_for(Platform::Android, WorkspacePreset::Painter, [390, 844]);
    zen.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
    assert!(zen.phone_layout().unwrap().android_exclusion_rects(false, true, [300., 500.], 1.0).is_empty());
}

#[test]
fn zen_corner_uses_capy_or_menu_fallback_and_toggles_cleanly() {
    let mut s = phone_session_for(Platform::Android, WorkspacePreset::Painter, [390, 844]);
    let capy_id = s.state.effective_phone_grid().tiles.iter()
        .find(|t| t.kind == crate::PhoneTileKind::Capy).unwrap().id;
    let menu_id = s.state.effective_phone_grid().tiles.iter()
        .find(|t| t.kind == crate::PhoneTileKind::Menu).unwrap().id;
    s.dispatch(UiAction::Phone { action: PhoneAction::MoveTool { tile: capy_id, before: None, adoption_serial: None } }).unwrap();
    s.dispatch(UiAction::Phone { action: PhoneAction::Menu }).unwrap();
    assert!(s.state.phone.menu);
    s.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
    assert!(s.state.phone.hidden && !s.state.phone.menu);
    let zen = s.phone_layout().unwrap();
    let zen_idx = zen.zen_tile.expect("zen tile index");
    assert_eq!(s.state.effective_phone_grid().tiles[zen_idx].id, capy_id);
    assert_eq!(zen.zen_corner.x, zen.grid.x);
    assert_eq!(zen.zen_corner.y, zen.grid.y);

    s.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
    assert!(!s.state.phone.hidden);
    s.dispatch(UiAction::Phone { action: PhoneAction::RemoveTool { tile: capy_id, adoption_serial: None } }).unwrap();
    invoke(&mut s, CommandId::ZenMode);
    assert!(s.state.phone.hidden);
    let fallback_idx = s.phone_layout().unwrap().zen_tile.expect("menu fallback tile index");
    assert_eq!(s.state.effective_phone_grid().tiles[fallback_idx].id, menu_id);
    s.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile: menu_id } }).unwrap();
    assert!(s.state.phone.menu);

    s.set_viewport([844., 390.], [844, 390]).unwrap();
    s.dispatch(UiAction::Phone { action: PhoneAction::SwapSides }).unwrap();
    let land_zen = s.phone_layout().unwrap();
    assert_eq!(land_zen.zen_corner.x + land_zen.zen_corner.width, land_zen.grid.x + land_zen.grid.width);
    assert_eq!(land_zen.zen_corner.y, land_zen.grid.y);
}

#[test]
fn menu_is_non_removable_capy_is_removable_and_picker_enforces_rules_and_21_tile_limit() {
    let mut s = phone_session_for(Platform::Gtk, WorkspacePreset::Painter, [390, 844]);
    let grid = s.state.effective_phone_grid();
    let capy_id = grid.tiles.iter().find(|t| t.kind == crate::PhoneTileKind::Capy).unwrap().id;
    let menu_id = grid.tiles.iter().find(|t| t.kind == crate::PhoneTileKind::Menu).unwrap().id;
    assert!(s.dispatch(UiAction::Phone { action: PhoneAction::RemoveTool { tile: menu_id, adoption_serial: None } }).is_err());

    let menu_ctx = s.context_menu(ContextTarget::PhoneTile { tile: menu_id }).unwrap();
    let menu_actions: Vec<_> = menu_ctx.sections.iter().flatten().filter_map(|i| i.action.as_ref()).collect();
    assert_eq!(menu_actions.len(), 1);
    assert!(matches!(menu_actions[0], UiAction::Phone { action: PhoneAction::InsertTools { .. } }));

    let capy_ctx = s.context_menu(ContextTarget::PhoneTile { tile: capy_id }).unwrap();
    let capy_actions: Vec<_> = capy_ctx.sections.iter().flatten().filter_map(|i| i.action.as_ref()).collect();
    assert!(capy_actions.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::RemoveTool { tile, .. } } if *tile == capy_id)));
    assert!(capy_actions.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::InsertTools { .. } })));

    let empty_ctx = s.context_menu(ContextTarget::PhoneToolbar).unwrap();
    let empty_actions: Vec<_> = empty_ctx.sections.iter().flatten().filter_map(|i| i.action.as_ref()).collect();
    assert_eq!(empty_actions.len(), 1);
    assert!(matches!(empty_actions[0], UiAction::Phone { action: PhoneAction::InsertTools { before: None, .. } }));

    s.dispatch(UiAction::Phone { action: PhoneAction::InsertTools { before: None, adoption_serial: None } }).unwrap();
    let with_capy = s.tool_picker().unwrap();
    assert!(!with_capy.choices.iter()
        .any(|i| i.control == ToolbarControl::Command { command: CommandId::ZenMode }));
    assert!(!with_capy.choices.iter()
        .any(|i| matches!(i.control, ToolbarControl::Divider | ToolbarControl::BrushSizeSlider | ToolbarControl::BrushStrengthSlider)));
    let cancel_id = with_capy.id;
    s.dispatch(UiAction::Customize { action: CustomizationAction::CancelTools { id: cancel_id } }).unwrap();

    s.dispatch(UiAction::Phone { action: PhoneAction::RemoveTool { tile: capy_id, adoption_serial: None } }).unwrap();
    assert!(s.state.effective_phone_grid().tiles.iter().all(|t| t.kind != crate::PhoneTileKind::Capy));
    s.dispatch(UiAction::Phone { action: PhoneAction::InsertTools { before: Some(menu_id), adoption_serial: None } }).unwrap();
    let picker_id = s.tool_picker().unwrap().id;
    assert!(s.tool_picker().unwrap().choices.iter()
        .any(|i| i.control == ToolbarControl::Command { command: CommandId::ZenMode }));
    s.dispatch(UiAction::Customize {
        action: CustomizationAction::PickerSelect {
            id: picker_id,
            control: ToolbarControl::Command { command: CommandId::ZenMode },
            selected: true,
        },
    }).unwrap();
    s.dispatch(UiAction::Customize { action: CustomizationAction::ConfirmTools { id: picker_id } }).unwrap();
    assert!(s.state.effective_phone_grid().tiles.iter().any(|t| t.kind == crate::PhoneTileKind::Capy));

    let extra: Vec<ToolbarControl> = (0..(PhoneLayout::MAX_TILES - s.state.effective_phone_grid().tiles.len()))
        .map(|_| ToolbarControl::Command { command: CommandId::Undo })
        .collect();
    s.try_mutate_session(|m| m.workspace.layout.insert_phone_tools(WorkspacePreset::Painter, None, &extra)).unwrap();
    assert_eq!(s.state.effective_phone_grid().tiles.len(), PhoneLayout::MAX_TILES);
    assert!(s.try_mutate_session(|m| {
        m.workspace.layout.insert_phone_tools(WorkspacePreset::Painter, None, &[ToolbarControl::Color])
    }).is_err());

    s.dispatch(UiAction::Phone { action: PhoneAction::InsertTools { before: None, adoption_serial: None } }).unwrap();
    let full_picker = s.tool_picker().unwrap();
    assert_eq!(full_picker.selected_label, "The phone toolbar holds up to 21 tools.");
}

#[test]
fn phone_presets_and_tool_settings_bar_stay_independent_from_desktop() {
    let sketch = WorkspacePreset::Painter.phone_grid_tiles();
    assert_eq!(sketch, &[
        crate::PhoneTileKind::Capy,
        crate::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Gallery }),
        crate::PhoneTileKind::Menu,
        crate::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::DrawingBrush }),
        crate::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Eraser }),
        crate::PhoneTileKind::Control(ToolbarControl::Color),
    ]);
    assert!(!WorkspacePreset::Painter.phone_tool_settings_bar());

    let paint = WorkspacePreset::Illustrator.phone_grid_tiles();
    assert_eq!(paint.len(), 10);
    assert_eq!(paint[4], crate::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::ScaleRotate }));
    assert_eq!(paint[6], crate::PhoneTileKind::Control(ToolbarControl::ToolSlot { slot: ToolSlotId::Blend }));
    assert!(WorkspacePreset::Illustrator.phone_tool_settings_bar());
    assert!(WorkspacePreset::Photographer.phone_tool_settings_bar());

    let mut s = phone_session_for(Platform::Android, WorkspacePreset::Painter, [390, 844]);
    let desktop_before = s.state.workspace.layout.tool_settings_bar;
    assert!(s.state.workspace.layout.phone_grid.is_none());
    invoke(&mut s, CommandId::Select);
    assert!(s.state.settings_bar.is_none());

    s.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }).unwrap();
    assert!(s.state.settings_bar.is_some());
    let serial = s.filter_trial.as_ref().unwrap().serial;
    s.dispatch(UiAction::Effect { action: EffectAction::DiscardTrial { serial } }).unwrap();
    assert!(s.state.settings_bar.is_none());

    invoke(&mut s, CommandId::ShowToolSettingsBar);
    assert_eq!(s.state.workspace.layout.tool_settings_bar, desktop_before);
    assert_eq!(s.state.workspace.layout.phone_grid.as_ref().map(|g| g.tool_settings_bar), Some(true));
    assert!(s.state.settings_bar.is_some());

    let mut p = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, [390, 844]);
    invoke(&mut p, CommandId::Select);
    assert!(p.state.settings_bar.is_some());
}

#[test]
fn phone_photo_grid_is_paint_plus_filters_and_fill_and_saved_paint_grids_stay() {
    let filters = crate::PhoneTileKind::Control(ToolbarControl::Panel { panel: Panel::Adjustments });
    let fill = crate::PhoneTileKind::Control(ToolbarControl::ToolSlot { slot: ToolSlotId::Fill });
    let paint = WorkspacePreset::Illustrator.phone_grid_tiles();
    let photo = WorkspacePreset::Photographer.phone_grid_tiles();
    assert!(!paint.contains(&filters) && !paint.contains(&fill));
    assert_eq!(photo.len(), paint.len() + 2);
    assert_eq!((photo[3], photo[9]), (filters, fill));
    let photo_without_both: Vec<_> = photo.iter().copied().filter(|kind| ![filters, fill].contains(kind)).collect();
    assert_eq!(photo_without_both, paint);

    let mut layout = WorkspacePreset::Illustrator.layout(Platform::Android);
    layout.insert_phone_tools(
        WorkspacePreset::Illustrator,
        None,
        &[ToolbarControl::Panel { panel: Panel::Adjustments }, ToolbarControl::ToolSlot { slot: ToolSlotId::Fill }],
    ).unwrap();
    let saved = layout.phone_grid.clone().unwrap();
    let restored: DockLayout = serde_json::from_str(&serde_json::to_string(&layout).unwrap()).unwrap();
    assert_eq!(restored.effective_phone_grid(WorkspacePreset::Illustrator).as_ref(), &saved);
    let mut s = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, [390, 844]);
    s.mutate_session(|m| m.workspace.layout = restored).unwrap();
    assert_eq!(s.state.effective_phone_grid().as_ref(), &saved);
    assert!(saved.tiles.iter().any(|tile| tile.kind == filters) && saved.tiles.iter().any(|tile| tile.kind == fill));
}

#[test]
fn saved_phone_field_round_trips_untouched_and_phone_grid_validates_strictly() {
    let mut layout = WorkspacePreset::Painter.layout(Platform::Gtk);
    assert!(layout.phone.is_none() && layout.phone_grid.is_none());
    let legacy = serde_json::json!([
        {"id": 999, "control": {"kind": "unknown_legacy"}, "extra": {"a": 1}},
        "unrecognized"
    ]);
    layout.phone = Some(legacy.clone());
    layout.validate().unwrap();
    let json = serde_json::to_string(&layout).unwrap();
    let raw: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(raw.get("phone"), Some(&legacy));
    assert!(raw.get("phone_grid").is_none());
    let reread: DockLayout = serde_json::from_str(&json).unwrap();
    assert_eq!(reread.phone, Some(legacy));
    assert!(reread.phone_grid.is_none());
    assert_eq!(reread.effective_phone_grid(WorkspacePreset::Painter).tiles.len(), 6);

    let bad_grids = [
        crate::PhoneGridLayout { tiles: vec![], tool_settings_bar: false },
        crate::PhoneGridLayout {
            tiles: vec![
                crate::PhoneGridTile { id: 901, kind: crate::PhoneTileKind::Menu },
                crate::PhoneGridTile { id: 902, kind: crate::PhoneTileKind::Menu },
            ],
            tool_settings_bar: false,
        },
        crate::PhoneGridLayout {
            tiles: vec![
                crate::PhoneGridTile { id: 901, kind: crate::PhoneTileKind::Menu },
                crate::PhoneGridTile { id: 902, kind: crate::PhoneTileKind::Capy },
                crate::PhoneGridTile { id: 903, kind: crate::PhoneTileKind::Capy },
            ],
            tool_settings_bar: false,
        },
        crate::PhoneGridLayout {
            tiles: vec![
                crate::PhoneGridTile { id: 0, kind: crate::PhoneTileKind::Menu },
            ],
            tool_settings_bar: false,
        },
        crate::PhoneGridLayout {
            tiles: vec![
                crate::PhoneGridTile { id: 901, kind: crate::PhoneTileKind::Menu },
                crate::PhoneGridTile { id: 901, kind: crate::PhoneTileKind::Capy },
            ],
            tool_settings_bar: false,
        },
        crate::PhoneGridLayout {
            tiles: vec![
                crate::PhoneGridTile { id: 901, kind: crate::PhoneTileKind::Menu },
                crate::PhoneGridTile { id: 902, kind: crate::PhoneTileKind::Control(ToolbarControl::Divider) },
            ],
            tool_settings_bar: false,
        },
        crate::PhoneGridLayout {
            tiles: vec![
                crate::PhoneGridTile { id: 901, kind: crate::PhoneTileKind::Menu },
                crate::PhoneGridTile { id: 902, kind: crate::PhoneTileKind::Control(ToolbarControl::BrushSizeSlider) },
            ],
            tool_settings_bar: false,
        },
        crate::PhoneGridLayout {
            tiles: std::iter::once(crate::PhoneGridTile { id: 900, kind: crate::PhoneTileKind::Menu })
                .chain((901..922).map(|id| crate::PhoneGridTile {
                    id,
                    kind: crate::PhoneTileKind::Control(ToolbarControl::Color),
                }))
                .collect(),
            tool_settings_bar: false,
        },
    ];
    for (idx, grid) in bad_grids.into_iter().enumerate() {
        let mut candidate = WorkspacePreset::Painter.layout(Platform::Gtk);
        candidate.phone_grid = Some(grid);
        assert!(candidate.validate().is_err(), "invalid grid case {idx} must fail validation");
    }
}

#[test]
fn phone_sheets_are_mutually_exclusive_and_brush_settings_stays_two_column() {
    for viewport in [[390, 844], [844, 390]] {
        let mut s = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, viewport);
        s.dispatch(UiAction::Phone { action: PhoneAction::Menu }).unwrap();
        assert!(s.state.phone.menu);

        s.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }).unwrap();
        assert!(!s.state.phone.menu && s.state.customization.drawer.is_some());

        s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Open }).unwrap();
        assert!(s.state.customization.drawer.is_none() && !s.state.phone.menu);
        let bs = s.state.brush_settings.as_ref().unwrap();
        assert!(bs.phone && !bs.narrow && !bs.anchored, "{viewport:?}: {bs:?}");

        s.dispatch(UiAction::Phone { action: PhoneAction::Menu }).unwrap();
        assert!(s.state.phone.menu && s.state.brush_settings.is_none());

        let brush_tile = s.state.effective_phone_grid().tiles.iter()
            .find(|t| t.kind == crate::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::DrawingBrush }))
            .unwrap().id;
        s.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile: brush_tile } }).unwrap();
        if s.state.customization.drawer.is_none() {
            s.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile: brush_tile } }).unwrap();
        }
        assert!(!s.state.phone.menu && s.state.customization.drawer.is_some());
        let anchored = s.state.brush_settings.as_ref().unwrap();
        assert!(anchored.phone && !anchored.narrow && anchored.anchored);
    }
}

#[test]
fn phone_snapshot_projects_workspace_pager_and_notices_fit_clear_area() {
    let mut s = phone_session_for(Platform::Android, WorkspacePreset::Painter, [390, 844]);
    let sketch = WorkspacePreset::Painter.layout(Platform::Android);
    let mut custom_grid = WorkspacePreset::Illustrator.phone_grid_preset();
    custom_grid.tiles.push(crate::PhoneGridTile::new(950, crate::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Undo })));
    custom_grid.tiles.push(crate::PhoneGridTile::new(951, crate::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Redo })));
    let mut switcher_phone_grids = std::collections::BTreeMap::new();
    switcher_phone_grids.insert("custom:wide".into(), custom_grid.clone());
    let choices = vec![
        WorkspaceChoice { id: "builtin:workspace:painter".into(), name: "Sketch".into() },
        WorkspaceChoice { id: "builtin:workspace:illustrator".into(), name: "Paint".into() },
        WorkspaceChoice { id: "custom:wide".into(), name: "Custom".into() },
    ];
    s.configure_workspace_manager(ManagedWorkspace {
        id: "builtin:workspace:painter".into(),
        name: "Sketch".into(),
        baseline: sketch,
        switcher: choices.clone(),
        switcher_phone_grids,
        choices,
    }).unwrap();
    let base = crate::UiSnapshot::from_state(&s.state, UiChange::default(), 0);
    let snap = base.publish_session(&mut s, UiChange { regions: regions::ALL, ..Default::default() }, 0);
    assert_eq!(snap.phone_workspace_pages.len(), 3);
    assert_eq!(snap.phone_workspace_index(), Some(0));
    assert_eq!(snap.phone_workspace_pages[0].tiles.len(), 6);
    assert_eq!(snap.phone_workspace_pages[1].tiles.len(), 10);
    assert_eq!(snap.phone_workspace_pages[2].tiles.len(), custom_grid.tiles.len());
    assert_eq!(snap.phone_neighbor_workspace(1).map(|p| p.id.as_str()), Some("builtin:workspace:illustrator"));
    assert!(snap.phone_neighbor_workspace(-1).is_none());

    s.set_viewport([1280., 800.], [1280, 800]).unwrap();
    let desktop_snap = snap.publish_session(&mut s, UiChange { regions: regions::COMMANDS, ..Default::default() }, 0);
    assert!(desktop_snap.phone_workspace_pages.is_empty());

    s.set_viewport([390., 844.], [390, 844]).unwrap();
    let p = s.phone_layout().unwrap();
    let placed = crate::NoticePlacement::within(p.clear_area, &[]);
    assert!(placed.x >= p.clear_area.x - 0.5);
    assert!(placed.max_width <= p.clear_area.width + 0.5);
    assert!(placed.y >= p.grid.y + p.grid.height);
}

#[test]
fn phone_sliders_stack_to_the_length_cap_in_portrait_and_sit_side_by_side_in_landscape() {
    let step = PhoneLayout::SLIDER_WIDTH + PhoneLayout::SLIDER_GAP;
    let mut portrait = phone_session_for(Platform::Android, WorkspacePreset::Painter, [390, 844]);
    portrait.dispatch(phone_metrics([390, 844], [0., 32., 0., 0.], [0., 32., 0., 24.], [44.; 4], [0.; 4], false, 0.)).unwrap();
    let p = portrait.phone_layout().unwrap();
    assert_eq!(p.size.height, PhoneLayout::SLIDER_MAX_LENGTH);
    assert_eq!(p.strength.height, PhoneLayout::SLIDER_MAX_LENGTH);
    assert_eq!(p.strength.x, p.size.x);
    assert_eq!(p.strength.y, p.size.y + p.size.height + PhoneLayout::SLIDER_GAP);

    let mut land = phone_session_for(Platform::Android, WorkspacePreset::Painter, [844, 390]);
    land.dispatch(phone_metrics([844, 390], [32., 0., 0., 0.], [32., 0., 0., 0.], [44.; 4], [0.; 4], false, 0.)).unwrap();
    let viewport = [844., 390.];
    let right = land.state.phone_presentation(viewport).unwrap();
    assert_eq!(right.slider_edge, Edge::Right);
    assert_eq!(right.strength.x, 844. - PhoneLayout::SLIDER_EDGE_GAP - PhoneLayout::SLIDER_WIDTH);
    assert_eq!(right.size.x, right.strength.x - step);
    assert_eq!((right.size.y, right.size.height), (right.strength.y, right.strength.height));
    assert_eq!(right.size.height, PhoneLayout::SLIDER_MAX_LENGTH);
    assert_eq!(right.size.y * 2. + right.size.height, 390.);
    assert_eq!((right.size_active, right.strength_active), (right.size, right.strength));
    assert_eq!(right.work_area.x + right.work_area.width, right.size.x);
    assert_eq!(right.clear_area.x + right.clear_area.width, right.size.x);

    land.dispatch(UiAction::Phone { action: PhoneAction::SwapSides }).unwrap();
    let left = land.state.phone_presentation(viewport).unwrap();
    assert_eq!(left.slider_edge, Edge::Left);
    assert_eq!(left.size.x, 32. + PhoneLayout::SLIDER_EDGE_GAP);
    assert_eq!(left.strength.x, left.size.x + step);
    assert_eq!((left.size.y, left.size.height), (left.strength.y, left.strength.height));
    assert_eq!(left.work_area.x, left.strength.x + left.strength.width);
    assert_eq!(left.clear_area.x, left.strength.x + left.strength.width);
    assert!(left.work_area.x + left.work_area.width <= left.grid.x);

    for bound in [[true, false], [false, true]] {
        land.state.phone.bound_sliders = Some(bound);
        let single = land.state.phone_presentation(viewport).unwrap();
        let rail = if bound[0] { single.size } else { single.strength };
        let other = if bound[0] { single.strength } else { single.size };
        assert_eq!(rail.x, left.size.x);
        assert_eq!(rail.height, PhoneLayout::SLIDER_MAX_LENGTH);
        assert_eq!(other, Bounds::default());
        assert_eq!(single.work_area.x, rail.x + rail.width);
    }

    land.dispatch(UiAction::Phone { action: PhoneAction::SwapSides }).unwrap();
    for bound in [[true, false], [false, true]] {
        land.state.phone.bound_sliders = Some(bound);
        let single = land.state.phone_presentation(viewport).unwrap();
        let rail = if bound[0] { single.size } else { single.strength };
        assert_eq!(rail.x, right.strength.x);
        assert_eq!(single.work_area.x + single.work_area.width, rail.x);
    }
}

#[test]
fn phone_grid_deserializes_leniently_and_drops_illegal_or_unreadable_grids() {
    let base = WorkspacePreset::Painter.layout(Platform::Gtk);
    let mut future_tiles = serde_json::to_value(&base).unwrap();
    future_tiles["phone_grid"] = serde_json::json!({ "tiles": "future" });
    let loaded: DockLayout = serde_json::from_value(future_tiles).unwrap();
    assert!(loaded.phone_grid.is_none());
    loaded.validate().unwrap();

    let mut missing_menu = serde_json::to_value(&base).unwrap();
    missing_menu["phone_grid"] = serde_json::json!({ "tiles": [{ "id": 901, "kind": "capy" }] });
    let loaded: DockLayout = serde_json::from_value(missing_menu).unwrap();
    assert!(loaded.phone_grid.is_none());
    loaded.validate().unwrap();

    let mut mixed = serde_json::to_value(&base).unwrap();
    let base_id = mixed["next_tile_id"].as_u64().unwrap();
    mixed["next_tile_id"] = (base_id + 3).into();
    mixed["phone_grid"] = serde_json::json!({
        "tiles": [
            { "id": base_id, "kind": "menu" },
            { "id": base_id + 1, "kind": "future_widget" },
            { "id": base_id + 2, "kind": "control", "control": { "kind": "divider" } }
        ],
        "tool_settings_bar": true
    });
    let loaded: DockLayout = serde_json::from_value(mixed).unwrap();
    let grid = loaded.phone_grid.as_ref().expect("legal surviving grid kept");
    assert_eq!(grid.tiles.len(), 1);
    assert_eq!(grid.tiles[0].kind, crate::PhoneTileKind::Menu);
    assert!(grid.tool_settings_bar);
    loaded.validate().unwrap();
}

#[test]
fn phone_safe_area_and_short_windows_prevent_unsafe_or_overlapping_rails() {
    let mut web = phone_session_for(Platform::Web, WorkspacePreset::Illustrator, [390, 844]);
    web.dispatch(phone_metrics([390, 844], [0.; 4], [0., 32., 0., 24.], [0.; 4], [0.; 4], false, 0.)).unwrap();
    let wp = web.phone_layout().unwrap();
    assert_eq!(wp.grid.y, 40.);
    assert_eq!(wp.zen_corner.y, 40.);

    let mut square = phone_session_for(Platform::Android, WorkspacePreset::Painter, [320, 320]);
    let extra: Vec<ToolbarControl> = (0..(PhoneLayout::MAX_TILES - 6))
        .map(|_| ToolbarControl::Command { command: CommandId::Undo })
        .collect();
    square.try_mutate_session(|m| m.workspace.layout.insert_phone_tools(WorkspacePreset::Painter, None, &extra)).unwrap();
    let p = square.phone_layout().unwrap();
    assert_eq!(p.tiles.len(), PhoneLayout::MAX_TILES);
    assert_eq!(p.slider_edge, Edge::Right);
    assert!(p.size.height >= 64. && p.strength.height >= 64.);
    assert!(p.size_active.x >= p.grid.x + p.grid.width + PhoneLayout::CAMERA_MARGIN - 0.5);
    assert!(p.strength.y + p.strength.height <= 320. - PhoneLayout::SIDE_MARGIN + 0.5);

    let short_land = phone_session_for(Platform::Android, WorkspacePreset::Painter, [800, 80]);
    let lp = short_land.phone_layout().unwrap();
    assert_eq!(lp.size, Bounds::default());
    assert_eq!(lp.strength, Bounds::default());

    let mut swapped_sq = phone_session_for(Platform::Android, WorkspacePreset::Painter, [320, 320]);
    swapped_sq.try_mutate_session(|m| m.workspace.layout.insert_phone_tools(WorkspacePreset::Painter, None, &extra)).unwrap();
    swapped_sq.dispatch(UiAction::Phone { action: PhoneAction::SwapSides }).unwrap();
    let sp = swapped_sq.phone_layout().unwrap();
    assert_eq!(sp.slider_edge, Edge::Left);
    assert_eq!(sp.size, Bounds::default());
    assert_eq!(sp.strength, Bounds::default());
    assert!(sp.android_exclusion_rects(false, true, [160., 240.], 1.0).iter().all(|r| r.y >= sp.grid.y - 0.5 && r.y + r.height <= sp.grid.y + sp.grid.height + 0.5));
}

#[test]
fn set_viewport_rotated_handles_delivery_sequence_same_size_flips_and_duplicates() {
    let mut s = phone_session_for(Platform::Android, WorkspacePreset::Painter, [844, 390]);
    let angle_delta = |a: f32, b: f32| {
        let mut d = (a - b) % std::f32::consts::TAU;
        if d > std::f32::consts::PI {
            d -= std::f32::consts::TAU;
        }
        if d < -std::f32::consts::PI {
            d += std::f32::consts::TAU;
        }
        d
    };

    let (c0, v0) = s.set_viewport_rotated([844., 390.], [844, 390], 0).unwrap();
    assert_eq!((c0.regions, v0), (0, 0));
    assert!(!c0.canvas_wake);
    let r90_angle = s.state.camera.rotation;

    let (c1, v1) = s.set_viewport_rotated([844., 390.], [844, 390], 0).unwrap();
    assert_eq!((c1.regions, v1), (0, 0));
    assert!(!c1.canvas_wake);
    assert_eq!(s.state.camera.rotation, r90_angle);

    let (c2, v2) = s.set_viewport_rotated([844., 390.], [844, 390], 2).unwrap();
    assert_eq!(v2, 2);
    assert_ne!(c2.regions & regions::CAMERA, 0);
    assert!(c2.canvas_wake);
    let r270_angle = s.state.camera.rotation;
    assert!((angle_delta(r270_angle, r90_angle).abs() - std::f32::consts::PI).abs() < 1e-4);

    let (c3, v3) = s.set_viewport_rotated([844., 390.], [844, 390], 0).unwrap();
    assert_eq!((c3.regions, v3), (0, 0));
    assert!(!c3.canvas_wake);
    assert_eq!(s.state.camera.rotation, r270_angle);

    let (c4, v4) = s.set_viewport_rotated([844., 390.], [844, 390], 2).unwrap();
    assert_eq!(v4, 2);
    assert_ne!(c4.regions & regions::CAMERA, 0);
    assert!(c4.canvas_wake);
    assert!(angle_delta(s.state.camera.rotation, r90_angle).abs() < 1e-4);

    let (c5, v5) = s.set_viewport_rotated([390., 844.], [390, 844], 1).unwrap();
    assert_eq!(v5, 1);
    assert_ne!(c5.regions & regions::CAMERA, 0);
    assert!(c5.canvas_wake);
    assert!((angle_delta(s.state.camera.rotation, r90_angle) + std::f32::consts::FRAC_PI_2).abs() < 1e-4);
}

#[test]
fn zen_modes_stay_isolated_across_phone_and_desktop_breakpoints() {
    let mut s = phone_session_for(Platform::Gtk, WorkspacePreset::Illustrator, [390, 844]);
    invoke(&mut s, CommandId::DrawingBrush);
    assert!(s.state.settings_bar.is_some());
    s.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
    assert!(s.state.phone.hidden && !s.state.workspace.zen_mode);
    assert!(s.state.settings_bar.is_none());

    s.set_viewport([1400., 900.], [1400, 900]).unwrap();
    assert!(s.phone_layout().is_none());
    assert!(s.state.phone.hidden && !s.state.workspace.zen_mode);
    assert!(!s.interaction.hidden);
    customize(&mut s, CustomizationAction::SetPanelVisible { panel: Panel::ToolSettings, visible: false });
    assert!(s.state.settings_bar.is_some(), "widening a Zen phone keeps desktop Paint settings bar visible");

    invoke(&mut s, CommandId::ZenMode);
    assert!(s.state.workspace.zen_mode);
    s.set_viewport([390., 844.], [390, 844]).unwrap();
    assert!(s.phone_layout().is_some());
    assert!(s.state.workspace.zen_mode && s.state.phone.hidden);
    s.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
    assert!(!s.state.phone.hidden && s.state.workspace.zen_mode);
    assert!(!s.interaction.hidden);
    assert!(s.state.settings_bar.is_some(), "desktop Zen does not suppress visible phone chrome");
    s.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }).unwrap();
    assert!(s.panel_visible(Panel::Layers));
}

#[test]
fn saved_phone_grid_with_desktop_id_or_allocator_conflict_discards_grid_only() {
    let base = WorkspacePreset::Illustrator.layout(Platform::Gtk);
    let desktop_tile_id = base
        .panels
        .iter()
        .flat_map(|p| p.tiles())
        .next()
        .unwrap()
        .id;
    let base_val = serde_json::to_value(&base).unwrap();
    let next_tile_id = base_val["next_tile_id"].as_u64().unwrap();

    for conflict_id in [u64::from(desktop_tile_id), next_tile_id, next_tile_id + 10] {
        let mut raw = base_val.clone();
        raw["phone_grid"] = serde_json::json!({
            "tiles": [{ "id": conflict_id, "kind": "menu" }],
            "tool_settings_bar": true
        });
        let loaded: DockLayout = serde_json::from_value(raw).unwrap();
        assert!(loaded.phone_grid.is_none(), "conflict_id={conflict_id} discards phone_grid");
        assert_eq!(serde_json::to_value(&loaded).unwrap()["next_tile_id"].as_u64(), Some(next_tile_id));
        assert_eq!(loaded.panels, base.panels);
        loaded.validate().unwrap();
    }
}

#[test]
fn rotation_turns_cancel_phone_chrome_and_brush_settings_without_disturbing_stroke() {
    for (start_vp, end_vp, delta) in [
        ([390u32, 844], [844u32, 390], 1u32),
        ([844, 390], [844, 390], 2),
    ] {
        let mut s = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, start_vp);
        s.dispatch(UiAction::Phone { action: PhoneAction::Menu }).unwrap();
        assert!(s.state.phone.menu);
        s.set_viewport_rotated(end_vp.map(|v| v as f32), end_vp, delta).unwrap();
        assert!(!s.state.phone.menu, "delta={delta}: menu closes on turn");

        s.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }).unwrap();
        assert!(s.state.customization.drawer.is_some());
        s.set_viewport_rotated(start_vp.map(|v| v as f32), start_vp, delta).unwrap();
        assert!(s.state.customization.drawer.is_none(), "delta={delta}: drawer closes on turn");

        s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Open }).unwrap();
        assert!(s.state.brush_settings.is_some());
        s.set_viewport_rotated(end_vp.map(|v| v as f32), end_vp, delta).unwrap();
        assert!(s.state.brush_settings.is_none(), "delta={delta}: standalone Brush Settings closes on turn");

        let size_ref = s.test_controls().resolve_phone_slider(0).unwrap().edit;
        let cid = UiSession::<Recorder>::test_contact_id(7);
        s.dispatch(ControlInput::down(
            size_ref,
            cid,
            s.state.phone.turn_generation,
            UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: None, gesture_id: 0 },
        )).unwrap();
        assert!(s.state.phone.slider.is_some());
        s.set_viewport_rotated(start_vp.map(|v| v as f32), start_vp, delta).unwrap();
        assert!(s.state.phone.slider.is_some(), "delta={delta}: host owns phone slider end on turn");
        assert!(s.dispatch(ControlInput::cancel(cid)).unwrap().control_admitted);
        assert!(s.state.phone.slider.is_none());

        invoke(&mut s, CommandId::SearchCommands);
        assert!(s.state.command_search.is_some());
        s.set_viewport_rotated(end_vp.map(|v| v as f32), end_vp, delta).unwrap();
        assert!(s.state.command_search.is_none(), "delta={delta}: command search closes on turn");

        s.frame(0, 0).unwrap();
        pen_at(&mut s, 1, PenPhase::Down, [100., 100.]);
        s.frame(10_000_000, 18_000_000).unwrap();
        assert!(s.engine.has_active_stroke());
        s.set_viewport_rotated(start_vp.map(|v| v as f32), start_vp, delta).unwrap();
        assert!(s.engine.has_active_stroke(), "delta={delta}: active stroke survives rotation");
        pen_at(&mut s, 2, PenPhase::Up, [120., 120.]);
        s.frame(20_000_000, 28_000_000).unwrap();
        assert!(!s.engine.has_active_stroke());
    }
}

#[test]
fn phone_sheet_policy_atomic_exclusivity_edge_mask_and_filter_coverage() {
    let mut s = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, [390, 844]);
    s.dispatch(phone_metrics([390, 844], [0., 32., 0., 0.], [0., 32., 0., 24.], [44.; 4], [24., 0., 24., 0.], false, 0.)).unwrap();

    s.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }).unwrap();
    assert_eq!(s.state.active_phone_sheet(), Some(crate::PhoneSheetKind::Drawer(PhoneDrawerAnchor::Sheet)));
    invoke(&mut s, CommandId::SearchCommands);
    assert_eq!(s.state.active_phone_sheet(), Some(crate::PhoneSheetKind::CommandSearch));
    assert!(s.state.customization.drawer.is_none(), "CommandSearch atomically closes Layers drawer");
    assert!(s.state.command_search.is_some());

    s.dispatch(UiAction::Phone { action: PhoneAction::Menu }).unwrap();
    assert_eq!(s.state.active_phone_sheet(), Some(crate::PhoneSheetKind::Menu));
    assert!(s.state.command_search.is_none(), "Menu atomically closes CommandSearch");

    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Open }).unwrap();
    assert_eq!(s.state.active_phone_sheet(), Some(crate::PhoneSheetKind::BrushSettings));
    assert!(!s.state.phone.menu && s.state.command_search.is_none());

    let p = s.phone_layout().unwrap();
    let menu_pol = p.sheet_policy(crate::PhoneSheetKind::Menu, None, false);
    assert!(!menu_pol.tall && !menu_pol.two_stop && !menu_pol.starts_expanded && menu_pol.show_grip);
    assert_eq!(menu_pol.overshoot, PhoneLayout::SHEET_OVERSHOOT);
    assert_eq!(menu_pol.closed_travel, menu_pol.layout.open_extent() + PhoneLayout::SHEET_EDGE_GAP);
    assert_eq!(menu_pol.initial_stop, 1);
    assert_eq!(menu_pol.target_stop_for_keyboard(1, true, 260.), 2);

    let bs_pol = p.sheet_policy(crate::PhoneSheetKind::BrushSettings, None, false);
    assert!(bs_pol.tall && bs_pol.show_grip);
    assert_eq!(bs_pol.layout.open_extent(), 448.);

    let search_pol = p.sheet_policy(crate::PhoneSheetKind::CommandSearch, None, false);
    assert!(search_pol.starts_expanded && search_pol.initial_stop == 2);

    let panel_pol = p.sheet_policy(
        crate::PhoneSheetKind::CanvasPanel(crate::PhoneCanvasPanel::Refine),
        Some(crate::SheetFit::natural(260.)),
        false,
    );
    assert!(panel_pol.two_stop && panel_pol.show_grip && panel_pol.stops == vec![0., 260.]);
    assert_eq!(panel_pol.layout.open.height, 260.);

    let cal_pol = p.sheet_policy(crate::PhoneSheetKind::Calibration, Some(crate::SheetFit::natural(280.)), false);
    assert!(cal_pol.two_stop && cal_pol.show_grip && cal_pol.stops == vec![0., 280.]);

    let alert_pol = p.sheet_policy(crate::PhoneSheetKind::Alert, None, false);
    assert!(alert_pol.two_stop && !alert_pol.show_grip);

    assert!(PhoneLayout::sliders_suppressed(Some(CanvasBarKind::Crop), false));
    assert!(PhoneLayout::sliders_suppressed(Some(CanvasBarKind::Transform), false));
    assert!(PhoneLayout::sliders_suppressed(Some(CanvasBarKind::Placement), false));
    assert!(PhoneLayout::sliders_suppressed(None, true));
    assert!(!PhoneLayout::sliders_suppressed(Some(CanvasBarKind::Selection), false));
    assert!(!PhoneLayout::sliders_suppressed(Some(CanvasBarKind::Polygon), false));
    assert!(!PhoneLayout::sliders_suppressed(Some(CanvasBarKind::Guide), false));

    let thumbs = [p.size.y + 40., p.strength.y + 40.];
    let slider_x = if p.slider_edge == Edge::Left { 10. } else { p.viewport[0] - 10. };
    let other_x = if p.slider_edge == Edge::Left { p.viewport[0] - 10. } else { 10. };
    let visible_mask = p.edge_mask(true, thumbs);
    assert!(visible_mask.blocks_point([slider_x, thumbs[0]]));
    assert!(!visible_mask.blocks_point([other_x, thumbs[0]]));
    assert!(visible_mask.blocks_point([p.grid.x + 10., p.grid.y + 10.]));
    let hidden_mask = p.edge_mask(false, thumbs);
    assert_eq!(hidden_mask.rails, [Bounds::default(); 2]);
    assert_eq!(hidden_mask.thumbs, [Bounds::default(); 2]);
    assert!(!hidden_mask.blocks_point([slider_x, thumbs[0]]));
    assert!(hidden_mask.blocks_point([p.grid.x + 10., p.grid.y + 10.]));
    let hidden_excl = p.android_exclusion_rects(false, false, thumbs, 2.0);
    assert!(hidden_excl.iter().all(|r| !r.contains(slider_x, thumbs[0])));

    let filter_bar = Bounds { x: 20., y: 800., width: 350., height: 36. };
    assert!(p.filter_try_covered_by_sheet(menu_pol.layout.open, filter_bar));
    let side_bar = Bounds { x: 20., y: 800., width: 100., height: 36. };
    let right_sheet = Bounds { x: 450., y: 8., width: 386., height: 374. };
    assert!(!p.filter_try_covered_by_sheet(right_sheet, side_bar));

    for platform in Platform::ALL {
        assert_eq!(platform.presents_editor_edge_back(), platform == Platform::Ios);
        assert_eq!(platform.reports_system_gesture_exclusions(), platform == Platform::Android);
    }
}

#[test]
fn phone_tool_picker_preview_and_snapshot_pager_cache() {
    let mut s = phone_session_for(Platform::Android, WorkspacePreset::Painter, [390, 844]);
    let sketch = WorkspacePreset::Painter.layout(Platform::Android);
    let choices = vec![
        WorkspaceChoice { id: "builtin:workspace:painter".into(), name: "Sketch".into() },
        WorkspaceChoice { id: "builtin:workspace:illustrator".into(), name: "Paint".into() },
        WorkspaceChoice { id: "builtin:workspace:photographer".into(), name: "Photo".into() },
    ];
    s.configure_workspace_manager(ManagedWorkspace {
        id: "builtin:workspace:painter".into(),
        name: "Sketch".into(),
        baseline: sketch,
        switcher: choices.clone(),
        switcher_phone_grids: Default::default(),
        choices,
    }).unwrap();

    let base = crate::UiSnapshot::from_state(&s.state, UiChange::default(), 0);
    let snap1 = base.publish_session(&mut s, UiChange { regions: regions::ALL, ..Default::default() }, 0);
    assert_eq!(snap1.phone_workspace_pages.len(), 3);
    let snap2 = snap1.publish_session(&mut s, UiChange { regions: regions::BRUSH, ..Default::default() }, 0);
    assert!(std::sync::Arc::ptr_eq(&snap1.phone_workspace_pages, &snap2.phone_workspace_pages));

    assert!(crate::phone_pager_eligible(false, false, false, false, false, false));
    assert!(!crate::phone_pager_eligible(true, false, false, false, false, false));
    assert!(!crate::phone_pager_eligible(false, true, false, false, false, false));
    assert!(!crate::phone_pager_eligible(false, false, false, true, false, false));
    assert!(!crate::phone_pager_eligible(false, false, false, false, false, true));
    assert_eq!(
        crate::phone_pager_neighbors(3, Some(1)),
        Some(crate::PhonePagerNeighbors { active: 1, previous: Some(0), next: Some(2) })
    );

    let last_tile = s.state.effective_phone_grid().tiles[5].id;
    s.dispatch(UiAction::Phone { action: PhoneAction::InsertTools { before: Some(last_tile), adoption_serial: None } }).unwrap();
    let picker_id = s.tool_picker().unwrap().id;
    let before_pick = s.tool_picker().unwrap().phone_preview.expect("phone preview");
    assert_eq!((before_pick.cols, before_pick.rows, before_pick.insert_index, before_pick.inserted_count), (6, 1, 5, 0));
    s.dispatch(UiAction::Customize {
        action: CustomizationAction::PickerSelect {
            id: picker_id,
            control: ToolbarControl::Command { command: CommandId::Select },
            selected: true,
        },
    }).unwrap();
    s.dispatch(UiAction::Customize {
        action: CustomizationAction::PickerSelect {
            id: picker_id,
            control: ToolbarControl::Command { command: CommandId::Crop },
            selected: true,
        },
    }).unwrap();
    let after_pick = s.tool_picker().unwrap().phone_preview.expect("updated phone preview");
    assert_eq!(after_pick.tiles.len(), 8);
    assert_eq!((after_pick.cols, after_pick.rows), (4, 2));
    assert_eq!(after_pick.insert_index, 5);
    assert_eq!(after_pick.inserted_count, 2);
    assert_eq!(after_pick.tiles[5].kind, crate::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Select }));
    assert_eq!(after_pick.tiles[6].kind, crate::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Crop }));
    let grid: Vec<_> = s.state.phone_bar().unwrap().tiles.iter().map(|t| (t.kind, t.icon)).collect();
    let preview: Vec<_> = after_pick.tiles.iter().map(|t| (t.kind, t.icon)).collect();
    assert_eq!([&preview[..5], &preview[7..]].concat(), grid);
}

#[test]
fn phone_tool_picker_moves_where_new_tools_go_before_and_after_picking() {
    for viewport in [[390, 844], [844, 390]] {
        let mut s = phone_session_for(Platform::Android, WorkspacePreset::Painter, viewport);
        let grid: Vec<u32> = s.state.effective_phone_grid().tiles.iter().map(|t| t.id).collect();
        s.dispatch(UiAction::Phone { action: PhoneAction::InsertTools { before: None, adoption_serial: None } }).unwrap();
        let id = s.tool_picker().unwrap().id;
        let customize = |action| UiAction::Customize { action };
        s.dispatch(customize(CustomizationAction::PickerInsertBefore { id, before: Some(grid[2]) })).unwrap();
        assert_eq!(s.tool_picker().unwrap().phone_preview.unwrap().insert_index, 2);
        assert!(s.dispatch(customize(CustomizationAction::PickerInsertBefore { id, before: Some(u32::MAX) })).is_err());
        for command in [CommandId::Select, CommandId::Crop] {
            s.dispatch(customize(CustomizationAction::PickerSelect { id, control: ToolbarControl::Command { command }, selected: true })).unwrap();
        }
        let preview = s.tool_picker().unwrap().phone_preview.unwrap();
        assert_eq!((preview.insert_index, preview.inserted_count), (2, 2));
        assert_eq!([0, 2, 3, 4, 5, 8].map(|gap| preview.gap_insert_index(gap)), [0, 2, 2, 2, 3, 6]);
        assert_eq!([(2, 0), (3, 0), (3, 6), (2, 7), (3, 3)].map(|(grabbed, cell)| preview.dragged_insert_index(grabbed, cell)), [0, 0, 5, 6, 2]);
        assert_eq!([0, 3, 6].map(|index| preview.insert_before(index)), [Some(grid[0]), Some(grid[3]), None]);
        s.dispatch(customize(CustomizationAction::PickerInsertBefore { id, before: preview.insert_before(5) })).unwrap();
        s.dispatch(customize(CustomizationAction::ConfirmTools { id })).unwrap();
        let tiles = &s.state.effective_phone_grid().tiles;
        assert_eq!(tiles.iter().filter(|t| grid.contains(&t.id)).map(|t| t.id).collect::<Vec<_>>(), grid);
        assert_eq!(tiles[5..7].iter().map(|t| t.kind).collect::<Vec<_>>(),
            [CommandId::Select, CommandId::Crop].map(|command| crate::PhoneTileKind::Control(ToolbarControl::Command { command })));
    }
}

#[test]
fn full_bleed_phone_chrome_clears_all_cutout_and_safe_area_insets() {
    let cases = [
        ("portrait_top_cutout_bottom_gesture", [390u32, 844], [0., 36., 0., 0.], [0., 36., 0., 24.], false),
        ("portrait_swapped", [390, 844], [0., 36., 0., 0.], [0., 36., 0., 24.], true),
        ("landscape_left_cutout", [844, 390], [36., 0., 0., 0.], [36., 0., 0., 16.], false),
        ("landscape_left_cutout_swapped", [844, 390], [36., 0., 0., 0.], [36., 0., 0., 16.], true),
        ("landscape_right_cutout", [844, 390], [0., 0., 36., 0.], [0., 0., 36., 16.], false),
        ("landscape_right_cutout_swapped", [844, 390], [0., 0., 36., 0.], [0., 0., 36., 16.], true),
    ];

    for (name, vp, cutout, safe, swap) in cases {
        let mut s = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, vp);
        if swap {
            s.dispatch(UiAction::Phone { action: PhoneAction::SwapSides }).unwrap();
        }
        s.dispatch(phone_metrics(vp, cutout, safe, [44.; 4], [24., 0., 24., 0.], true, 0.)).unwrap();
        let p = s.phone_layout().unwrap();
        let [w, h] = vp.map(|v| v as f32);
        let eff = std::array::from_fn::<f32, 4, _>(|i| cutout[i].max(safe[i]).max([24., 0., 24., 0.][i]));
        assert_eq!(
            p.safe_content_rect,
            Bounds { x: eff[0], y: eff[1], width: w - eff[0] - eff[2], height: h - eff[1] - eff[3] }
        );
        let assert_safe = |label: &str, b: Bounds| {
            assert!(b.x >= eff[0] - 0.01, "{name} {label} x={} < left={}", b.x, eff[0]);
            assert!(b.y >= eff[1] - 0.01, "{name} {label} y={} < top={}", b.y, eff[1]);
            assert!(b.x + b.width <= w - eff[2] + 0.01, "{name} {label} right={} > {}", b.x + b.width, w - eff[2]);
            assert!(b.y + b.height <= h - eff[3] + 0.01, "{name} {label} bottom={} > {}", b.y + b.height, h - eff[3]);
        };

        for (i, &tile) in p.tiles.iter().enumerate() {
            assert_safe(&format!("tile[{i}]"), tile);
        }
        assert_safe("zen_corner", p.zen_corner);
        assert_safe("size_active", p.size_active);
        assert_safe("strength_active", p.strength_active);
        assert_safe("bar_area", p.bar_area());
        assert_safe("clear_area", p.clear_area);
        let pad = PhoneLayout::drawer_scale().padding();
        for tall in [false, true] {
            let sheet = p.sheet_layout(tall);
            for (label, rect) in [("sheet_open_content", sheet.open), ("sheet_expanded_content", sheet.expanded)] {
                let inner = sheet.content_bounds(rect);
                assert_safe(label, Bounds {
                    x: inner.x + pad,
                    y: inner.y + pad,
                    width: (inner.width - 2.0 * pad).max(0.0),
                    height: (inner.height - 2.0 * pad).max(0.0),
                });
            }
        }
        if let crate::DialogPresentation::Page(page) = s.state.dialog_presentation(crate::DialogRole::Editor, [w, h]) {
            assert_safe("editor_dialog_page", page);
        } else {
            panic!("{name}: expected page presentation on phone");
        }
        let thumbs = [p.size.y + p.size.height * 0.5, p.strength.y + p.strength.height * 0.5];
        let excl = p.android_exclusion_rects(false, true, thumbs, 2.0);
        assert!(excl.iter().any(|r| r.x <= 0.5 || r.x + r.width >= w - 0.5), "{name}: exclusions stay on physical edge");
    }
}

#[test]
fn phone_toolbar_edit_allows_sliders_and_grid_tiles_and_retires_stale_mid_drag() {
    for preset in [WorkspacePreset::Painter, WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        let mut s = phone_session_for(Platform::Gtk, preset, [390, 844]);
        let controls = s.test_controls();
        let size_ref = controls.resolve_phone_slider(0).unwrap().edit;
        let cid_size = UiSession::<Recorder>::test_contact_id(1);
        let sz = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };
        s.dispatch(ControlInput::down(size_ref, cid_size, s.state.phone.turn_generation, sz(ContactPhase::Down, None))).unwrap();
        s.dispatch(ControlInput::moved(cid_size, sz(ContactPhase::Move, Some(42.0)))).unwrap();
        s.dispatch(ControlInput::up(cid_size, sz(ContactPhase::Up, Some(42.0)))).unwrap();
        assert!((s.state.brush.diameter - 42.0).abs() < 0.01, "{preset:?}: size slider updates brush");

        let strength_binding = controls.resolve_phone_slider(1).unwrap();
        let strength_id = strength_binding.field.id;
        let cid_strength = UiSession::<Recorder>::test_contact_id(2);
        s.dispatch(ControlInput::down(strength_binding.edit, cid_strength, s.state.phone.turn_generation, UiAction::ToolSettingContact { id: strength_id.into(), phase: ContactPhase::Down, value: None, gesture_id: 0 })).unwrap();
        s.dispatch(ControlInput::up(cid_strength, UiAction::ToolSettingContact { id: strength_id.into(), phase: ContactPhase::Up, value: Some(0.55), gesture_id: 0 })).unwrap();
        if let Some(op_edit) = s.test_wrap_control(ControlSurface::ToolPanel, UiAction::SetToolSetting { id: "opacity".into(), value: 0.65 }) {
            s.dispatch(op_edit).unwrap();
            assert!((s.state.brush.opacity - 0.65).abs() < 0.01, "{preset:?}: opacity edit succeeds");
        }

        let eraser_tile = s.state.effective_phone_grid().tiles.iter()
            .find(|t| t.kind == crate::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Eraser }))
            .unwrap()
            .id;
        let eraser_edit = s.test_wrap_control(ControlSurface::PhoneGrid, UiAction::Phone { action: PhoneAction::ActivateTile { id: eraser_tile } }).unwrap();
        s.dispatch(eraser_edit).unwrap();
        assert!(s.state.notice.is_none(), "{preset:?}: grid tile edit succeeds without error notice");

        let snap0 = crate::UiSnapshot::from_state(&s.state, UiChange::default(), 0);
        let snap1 = snap0.publish_session(&mut s, UiChange { regions: regions::ALL, ..Default::default() }, 0);
        invoke(&mut s, CommandId::AddLayer);
        let snap2 = snap1.publish_session(&mut s, UiChange { regions: regions::DOCUMENT, ..Default::default() }, 0);
        assert_eq!(snap2.brush.toolbar_context, s.state.toolbar_context(), "{preset:?}: snapshot refreshes toolbar_context on layer change");

        invoke(&mut s, CommandId::DrawingBrush);
        let drag_ref = s.test_controls().resolve_phone_slider(0).unwrap().edit;
        let cid_stale = UiSession::<Recorder>::test_contact_id(3);
        s.dispatch(ControlInput::down(drag_ref, cid_stale, s.state.phone.turn_generation, sz(ContactPhase::Down, None))).unwrap();
        invoke(&mut s, CommandId::Eraser);
        let eraser_size = s.state.brush.diameter;
        s.dispatch(ControlInput::moved(cid_stale, sz(ContactPhase::Move, Some(99.0)))).unwrap();
        s.dispatch(ControlInput::up(cid_stale, sz(ContactPhase::Up, Some(99.0)))).unwrap();
        assert!(s.state.notice.is_none(), "{preset:?}: stale mid-drag slider ends quietly with no error notice");
        assert!((s.state.brush.diameter - eraser_size).abs() < 0.01, "{preset:?}: stale drag must not mutate new tool");
    }
}

#[test]
fn phone_desktop_window_pill_clears_grid_and_zen_in_all_orders_and_orientations() {
    let overlaps = |a: Bounds, b: Bounds| {
        a.width > 0. && a.height > 0. && b.width > 0. && b.height > 0.
            && a.x < b.x + b.width - 0.01
            && a.x + a.width > b.x + 0.01
            && a.y < b.y + b.height - 0.01
            && a.y + a.height > b.y + 0.01
    };
    for (vp, native, counts, swap) in [
        ([390u32, 844], [0., 108.], [0u32, 3], false),
        ([390, 844], [108., 0.], [3, 0], false),
        ([390, 844], [0., 108.], [0, 3], true),
        ([390, 844], [108., 0.], [3, 0], true),
        ([390, 844], [36., 76.], [1, 2], false),
        ([390, 844], [36., 76.], [1, 2], true),
        ([240, 500], [36., 76.], [1, 2], false),
        ([844, 390], [0., 108.], [0, 3], false),
        ([844, 390], [108., 0.], [3, 0], false),
        ([844, 390], [0., 108.], [0, 3], true),
        ([844, 390], [108., 0.], [3, 0], true),
        ([844, 390], [36., 76.], [1, 2], false),
        ([844, 390], [36., 76.], [1, 2], true),
    ] {
        let mut s = phone_session_for(Platform::Gtk, WorkspacePreset::Illustrator, vp);
        if swap {
            s.dispatch(UiAction::Phone { action: PhoneAction::SwapSides }).unwrap();
        }
        s.dispatch(UiAction::Phone {
            action: PhoneAction::Metrics {
                native,
                native_counts: counts,
                insets: [0.; 4],
                corners: [0.; 4],
                safe_area: [0.; 4],
                gesture_insets: [0.; 4],
                bars_visible: false,
                status_bar_top: 0.,
                movable: true,
                keyboard: 0.,
            },
        }).unwrap();
        let p = s.phone_layout().unwrap();
        for side in 0..2 {
            if counts[side] > 0 {
                let pill = p.window_pills[side].expect("desktop window pill on control side");
                assert_eq!(p.controls[side].height, PhoneLayout::WINDOW_PILL_HEIGHT);
                assert!((p.controls[side].width - native[side]).abs() < 0.01);
                assert!(p.controls[side].x >= pill.x && p.controls[side].x + p.controls[side].width <= pill.x + pill.width);
                assert!(!overlaps(pill, p.grid), "vp={vp:?} counts={counts:?} swap={swap} side={side}: pill must not overlap grid");
                assert!(!overlaps(pill, p.zen_corner), "vp={vp:?} counts={counts:?} swap={swap} side={side}: pill must not overlap Zen corner");
                assert!(!overlaps(pill, p.size_active), "vp={vp:?} counts={counts:?} swap={swap} side={side}: pill must not overlap size slider");
                assert!(!overlaps(pill, p.strength_active), "vp={vp:?} counts={counts:?} swap={swap} side={side}: pill must not overlap strength slider");
                for (i, &tile) in p.tiles.iter().enumerate() {
                    assert!(!overlaps(pill, tile), "vp={vp:?} counts={counts:?} swap={swap} side={side}: pill overlaps tile {i}");
                }
            } else {
                assert!(p.window_pills[side].is_none());
                assert_eq!(p.controls[side], Bounds::default());
            }
        }
        if let [Some(l), Some(r)] = p.window_pills {
            assert!(!overlaps(l, r), "split pills must not overlap");
            assert!(l.x + l.width <= r.x + 0.01);
        }
    }
}

#[test]
fn phone_sheet_owner_turn_generation_pager_pending_and_grid_cell_mapping() {
    let mut s = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, [390, 844]);
    let paint = WorkspacePreset::Illustrator.layout(Platform::Android);
    let choices = vec![
        WorkspaceChoice { id: "builtin:workspace:painter".into(), name: "Sketch".into() },
        WorkspaceChoice { id: "builtin:workspace:illustrator".into(), name: "Paint".into() },
    ];
    s.configure_workspace_manager(ManagedWorkspace {
        id: "builtin:workspace:illustrator".into(),
        name: "Paint".into(),
        baseline: paint,
        switcher: choices.clone(),
        switcher_phone_grids: Default::default(),
        choices,
    }).unwrap();

    invoke(&mut s, CommandId::BlendPerceptual);
    s.frame(1, 1).unwrap();
    invoke(&mut s, CommandId::PenPressure);
    assert_eq!(s.state.active_phone_sheet(), Some(crate::PhoneSheetKind::Calibration));
    s.dispatch(UiAction::Phone { action: PhoneAction::Menu }).unwrap();
    assert_eq!(s.state.active_phone_sheet(), Some(crate::PhoneSheetKind::Menu));
    assert!(s.state.pressure_calibration.is_none(), "opening Menu cancels Pen Pressure calibration");

    select(&mut s, rectangle([10., 10., 80., 80.]));
    invoke(&mut s, CommandId::GrowSelection);
    assert_eq!(
        s.state.active_phone_sheet(),
        Some(crate::PhoneSheetKind::CanvasPanel(crate::PhoneCanvasPanel::Refine))
    );
    assert!(!s.state.phone.menu, "opening Refine closes Menu");

    invoke(&mut s, CommandId::FrequencySeparation);
    assert_eq!(
        s.state.active_phone_sheet(),
        Some(crate::PhoneSheetKind::CanvasPanel(crate::PhoneCanvasPanel::Separation))
    );
    assert!(s.state.layer_tools.selection_resize.is_none(), "opening Frequency Separation closes Refine");

    s.dispatch(UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }).unwrap();
    assert_eq!(s.state.active_phone_sheet(), None);
    assert!(s.state.layer_tools.frequency_separation.is_none());

    assert!(s.state.phone_pager_eligible(false, false, false));
    s.dispatch(UiAction::Phone {
        action: PhoneAction::BeginWorkspaceSwitch { target: "builtin:workspace:painter".into(), adoption_serial: None },
    }).unwrap();
    assert!(!s.state.phone_pager_eligible(false, false, false));
    s.dispatch(UiAction::Phone { action: PhoneAction::ClearPendingWorkspaceSwitch }).unwrap();
    assert!(s.state.phone_pager_eligible(false, false, false));

    let gen_before = s.state.phone.turn_generation;
    s.set_viewport_rotated([390., 844.], [390, 844], 2).unwrap();
    assert_eq!(s.state.phone.turn_generation, gen_before + 1);
    let snap = crate::UiSnapshot::from_state(&s.state, UiChange::default(), 0)
        .publish_session(&mut s, UiChange { regions: regions::ALL, ..Default::default() }, 0);
    assert_eq!(snap.phone_turn_generation, gen_before + 1);
    assert!(snap.phone_exclusions_enabled && !snap.phone_editor_edge_back_enabled);
    assert!(snap.phone_bar.is_some());

    s.dispatch(phone_metrics([390, 844], [0., 32., 0., 0.], [0., 32., 0., 24.], [44.; 4], [0.; 4], true, 260.)).unwrap();
    let kb_pol = s.phone_layout().unwrap().sheet_policy(crate::PhoneSheetKind::Menu, None, true);
    assert!(kb_pol.layout.corner_radii[2] > 0.0 && kb_pol.layout.corner_radii[3] > 0.0, "the keyboard leaves the sheet's corners as they are");

    s.set_viewport([844., 390.], [844, 390]).unwrap();
    s.dispatch(UiAction::Phone { action: PhoneAction::SwapSides }).unwrap();
    let land_swap = s.phone_layout().unwrap();
    assert_eq!(crate::phone_grid_cell_position(0, 6, 2, true, true), (1, 0));
    assert_eq!(crate::phone_grid_cell_position(1, 6, 2, true, true), (1, 1));
    assert_eq!(crate::phone_grid_cell_position(6, 6, 2, true, true), (0, 0));
    let cells = land_swap.grid_cells_for(12);
    assert_eq!(cells.len(), 12);
    assert_eq!(land_swap.grid_cell_rect(1, 12), Some(cells[1]));
    assert_eq!(land_swap.drop_target_index([cells[1].x + 10., cells[1].y + 10.], 12), Some(1));

    let mut gtk_wide = session(Platform::Gtk);
    gtk_wide.set_viewport([1400., 900.], [1400, 900]).unwrap();
    let wide_snap = crate::UiSnapshot::from_state(&gtk_wide.state, UiChange::default(), 0)
        .publish_session(&mut gtk_wide, UiChange { regions: regions::ALL, ..Default::default() }, 0);
    assert!(wide_snap.phone_bar.is_none(), "wide desktop GTK window skips phone_bar projection");

    s.try_mutate_session(|m| {
        m.workspace.layout.insert_phone_tools(
            WorkspacePreset::Illustrator,
            None,
            &[ToolbarControl::Command { command: CommandId::OneFingerDrag }],
        )
    }).unwrap();
    let finger_id = s.state.effective_phone_grid().tiles.last().unwrap().id;
    s.dispatch(UiAction::Phone { action: PhoneAction::ActivateTile { id: finger_id } }).unwrap();
    assert!(s.state.phone.menu);
    assert_eq!(s.state.phone.menu_navigation.current().page, Some(crate::MenuPageId::OneFingerDrag));
    let bar = s.state.phone_bar().unwrap();
    let finger_tile = bar.tiles.iter().find(|t| t.id == finger_id).unwrap();
    assert!(finger_tile.sheet_open);
    assert!(!finger_tile.tile.as_ref().unwrap().menu);
    s.dispatch(UiAction::Phone { action: PhoneAction::ActivateTile { id: finger_id } }).unwrap();
    assert!(!s.state.phone.menu);
}

#[test]
fn tablet_header_and_layout_carry_top_safe_inset() {
    let mut s = session(Platform::Android);
    s.set_viewport([1200., 800.], [1200, 800]).unwrap();
    assert!(s.phone_layout().is_none());
    let base_layout = s.layout([1200., 800.]);
    s.dispatch(phone_metrics([1200, 800], [0., 0., 0., 0.], [0., 28., 0., 0.], [0.; 4], [0.; 4], true, 0.)).unwrap();
    let inset_layout = s.layout([1200., 800.]);
    assert!((inset_layout.work_area.y - (base_layout.work_area.y + 28.)).abs() < 0.01);

    let header = s.state.workspace.layout.header.clone();
    let base_geo = header.resolve_documents(1200., [0., 0.], &[], false, 1);
    let shifted_geo = header.resolve_documents_with_top_inset(1200., [0., 0.], 28., &[], false, 1);
    assert!((shifted_geo.top_inset - 28.).abs() < 0.01);
    assert!((shifted_geo.total_height() - (base_geo.size.height() + 28.)).abs() < 0.01);
    assert!((shifted_geo.zen_button.y - (base_geo.zen_button.y + 28.)).abs() < 0.01);
    for (a, b) in base_geo.items.iter().zip(&shifted_geo.items) {
        assert!((b.bounds.y - (a.bounds.y + 28.)).abs() < 0.01);
    }
    let first = shifted_geo.items[0].bounds;
    assert!(shifted_geo.role_at([first.x + 4., first.y + 4.]).is_some());

    let items: Vec<_> = shifted_geo.measured_items(&header).collect();
    let max_item_bottom = items.iter().map(|i| i.bounds.y + i.bounds.height).fold(0.0_f32, f32::max);
    s.dispatch(UiAction::MeasureHeader {
        height: base_geo.size.height(),
        items: items.clone(),
        menu: None,
    }).unwrap();
    let after_bar_measure = s.layout([1200., 800.]);
    assert!((after_bar_measure.work_area.y - inset_layout.work_area.y).abs() < 0.01);
    assert!(after_bar_measure.work_area.y >= shifted_geo.total_height() - 0.01);
    assert!(after_bar_measure.work_area.y >= max_item_bottom);
    for group in &after_bar_measure.groups {
        assert!(group.bounds.y >= shifted_geo.total_height() - 0.01);
        assert!(group.bounds.y >= max_item_bottom);
    }

    s.dispatch(UiAction::MeasureHeader {
        height: shifted_geo.total_height(),
        items,
        menu: None,
    }).unwrap();
    let after_total_measure = s.layout([1200., 800.]);
    assert!((after_total_measure.work_area.y - inset_layout.work_area.y).abs() < 0.01);
    for group in &after_total_measure.groups {
        assert!(group.bounds.y >= shifted_geo.total_height() - 0.01);
    }
}

#[test]
fn phone_resting_sliders_stay_usable_under_side_gesture_insets_and_snapshot_projects_exclusions() {
    let rect_covered_by_mask = |mask: &crate::PhoneEdgeMask, r: Bounds| -> bool {
        let eps = 0.01;
        let pts = [
            [r.x + eps, r.y + eps],
            [r.x + r.width - eps, r.y + eps],
            [r.x + eps, r.y + r.height - eps],
            [r.x + r.width - eps, r.y + r.height - eps],
            [r.x + r.width * 0.5, r.y + r.height * 0.5],
        ];
        pts.into_iter().all(|pt| mask.blocks_point(pt))
    };
    let rect_covered_by_exclusions = |excl: &[Bounds], r: Bounds| -> bool {
        let eps = 0.01;
        let pts = [
            [r.x + eps, r.y + eps],
            [r.x + r.width - eps, r.y + eps],
            [r.x + eps, r.y + r.height - eps],
            [r.x + r.width - eps, r.y + r.height - eps],
            [r.x + r.width * 0.5, r.y + r.height * 0.5],
        ];
        pts.into_iter().all(|pt| excl.iter().any(|e| e.contains(pt[0], pt[1])))
    };

    let mut s = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, [412, 891]);
    s.set_viewport([412., 891.], [824, 1782]).unwrap();
    let mut snap = crate::UiSnapshot::from_state(&s.state, UiChange::default(), 0);

    for (swapped, expected_rail_x, expected_thumb_x) in [
        (false, 412.0 - PhoneLayout::SLIDER_PEEK, 412.0 - crate::PHONE_SLIDER_TOUCH_HIT),
        (true, 0.0_f32, 0.0_f32),
    ] {
        if s.state.phone.swapped != swapped {
            let ch = s.dispatch(UiAction::Phone { action: PhoneAction::SwapSides }).unwrap();
            snap = snap.publish_session(&mut s, ch, 1);
        }
        for bars_visible in [false, true] {
            let ch = s
                .dispatch(phone_metrics([412, 891], [0.; 4], [0.; 4], [44.; 4], [24., 0., 24., 0.], bars_visible, 0.))
                .unwrap();
            snap = snap.publish_session(&mut s, ch.merged(UiChange { regions: regions::ALL, ..Default::default() }), 2);
            let p = s.phone_layout().unwrap();
            assert_eq!(p.safe_content_rect, Bounds { x: 24., y: 0., width: 364., height: 891. });
            assert_eq!(p.slider_interaction_rect, Bounds { x: 0., y: 0., width: 412., height: 891. });

            let fills = [0, 1].map(|i| {
                snap.controls.resolve_phone_slider(i).map_or(f32::NAN, |b| {
                    b.field.numeric.resolve(f64::from(b.field.value), NumericOperation::Format)
                        .map_or(f32::NAN, |v| v.fill as f32)
                })
            });
            let hits = [0, 1].map(|i| p.slider_hit_geometry(i, fills[i]));
            for (i, hit) in hits.iter().enumerate() {
                assert_eq!(hit.track_hit.x, expected_rail_x, "swapped={swapped} slider={i}");
                assert_eq!(hit.track_hit.width, PhoneLayout::SLIDER_PEEK);
                assert_eq!(hit.touch_thumb_hit.x, expected_thumb_x, "swapped={swapped} slider={i}");
                assert_eq!(hit.touch_thumb_hit.width, crate::PHONE_SLIDER_TOUCH_HIT);
                assert_eq!(hit.touch_thumb_hit.height, crate::PHONE_SLIDER_TOUCH_HIT);
                assert!(rect_covered_by_mask(&snap.phone_edge_mask, hit.touch_thumb_hit));
                assert!(rect_covered_by_mask(&snap.phone_edge_mask, hit.track_hit));
                assert!(rect_covered_by_exclusions(&snap.phone_android_exclusions, hit.touch_thumb_hit));
                if !bars_visible {
                    assert!(rect_covered_by_exclusions(&snap.phone_android_exclusions, hit.track_hit));
                }
            }
            assert_eq!(snap.phone_edge_mask, p.edge_mask_for_fills(true, fills));
            assert_eq!(
                snap.phone_android_exclusions,
                p.android_exclusion_rects_for_fills(false, true, fills, 2.0)
            );
            assert!(!snap.phone_android_exclusions.is_empty());
        }
    }

    let open = s.dispatch(UiAction::Phone { action: PhoneAction::Menu }).unwrap();
    let open_snap = snap.publish_session(&mut s, open, 3);
    assert!(open_snap.phone_android_exclusions.is_empty());
}

#[test]
fn phone_workspace_switch_reconciliation_commits_and_refuses_in_layer_ui() {
    use crate::{PhoneWorkspaceSwitchEvent, PhoneWorkspaceSwitchOutcome};

    let mut s = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, [390, 844]);
    let choices = vec![
        WorkspaceChoice { id: "builtin:workspace:painter".into(), name: "Sketch".into() },
        WorkspaceChoice { id: "builtin:workspace:illustrator".into(), name: "Paint".into() },
        WorkspaceChoice { id: "builtin:workspace:photographer".into(), name: "Photo".into() },
    ];
    let make_ws = |id: &str, name: &str, preset: WorkspacePreset| ManagedWorkspace {
        id: id.into(),
        name: name.into(),
        baseline: preset.layout(Platform::Android),
        switcher: choices.clone(),
        switcher_phone_grids: Default::default(),
        choices: choices.clone(),
    };
    s.configure_workspace_manager(make_ws("builtin:workspace:illustrator", "Paint", WorkspacePreset::Illustrator)).unwrap();

    let change = s.dispatch(UiAction::Phone {
        action: PhoneAction::BeginWorkspaceSwitch { target: "builtin:workspace:painter".into(), adoption_serial: None },
    }).unwrap();
    assert!(change.regions & (regions::LAYOUT | regions::HOST) == (regions::LAYOUT | regions::HOST));
    let pending = s.state.phone.pending_workspace_switch.clone().expect("pending switch");
    assert_eq!(pending.from, "builtin:workspace:illustrator");
    assert_eq!(pending.target, "builtin:workspace:painter");
    assert_eq!((pending.from_index, pending.target_index), (1, 0));
    let switch_req = s.state.requests.iter().find_map(|r| match &r.kind {
        HostRequestKind::Workspace { command: WorkspaceCommand::Switch { id } }
            if id == "builtin:workspace:painter" => Some(r.id),
        _ => None,
    }).expect("queued switch host request");

    let second = s.dispatch(UiAction::Phone {
        action: PhoneAction::BeginWorkspaceSwitch { target: "builtin:workspace:photographer".into(), adoption_serial: None },
    }).unwrap();
    assert_eq!(second.regions, 0);
    assert_eq!(s.state.phone.pending_workspace_switch.as_ref(), Some(&pending));

    s.dispatch(UiAction::CompleteRequest { id: switch_req, error: None }).unwrap();
    s.configure_workspace_manager(make_ws("builtin:workspace:painter", "Sketch", WorkspacePreset::Painter)).unwrap();
    assert!(s.state.phone.pending_workspace_switch.is_none());
    assert_eq!(
        s.state.phone.last_workspace_switch,
        Some(PhoneWorkspaceSwitchEvent {
            seq: pending.seq,
            from_index: 1,
            target_index: 0,
            outcome: PhoneWorkspaceSwitchOutcome::Committed,
        })
    );

    s.state.document_file.busy = true;
    s.dispatch(UiAction::Phone {
        action: PhoneAction::BeginWorkspaceSwitch { target: "builtin:workspace:illustrator".into(), adoption_serial: None },
    }).unwrap();
    assert!(s.state.phone.pending_workspace_switch.is_none());
    let busy_evt = s.state.phone.last_workspace_switch.expect("busy refusal event");
    assert_eq!(busy_evt.outcome, PhoneWorkspaceSwitchOutcome::Refused);
    assert_eq!((busy_evt.from_index, busy_evt.target_index), (0, 1));
    assert!(busy_evt.seq > pending.seq);
    s.state.document_file.busy = false;

    s.dispatch(UiAction::Phone {
        action: PhoneAction::BeginWorkspaceSwitch { target: "builtin:workspace:illustrator".into(), adoption_serial: None },
    }).unwrap();
    let seq_refuse = s.state.phone.pending_workspace_switch.as_ref().unwrap().seq;
    let refused_change = s.refuse_phone_workspace_switch();
    assert!(refused_change.regions & regions::LAYOUT != 0);
    assert!(s.state.phone.pending_workspace_switch.is_none());
    assert_eq!(
        s.state.phone.last_workspace_switch,
        Some(PhoneWorkspaceSwitchEvent {
            seq: seq_refuse,
            from_index: 0,
            target_index: 1,
            outcome: PhoneWorkspaceSwitchOutcome::Refused,
        })
    );
    for id in s.state.requests.iter().map(|r| r.id).collect::<Vec<_>>() {
        s.dispatch(UiAction::CompleteRequest { id, error: None }).unwrap();
    }

    s.dispatch(UiAction::Phone {
        action: PhoneAction::BeginWorkspaceSwitch { target: "builtin:workspace:photographer".into(), adoption_serial: None },
    }).unwrap();
    let seq_end = s.state.phone.pending_workspace_switch.as_ref().unwrap().seq;
    s.begin_workspace_transition().unwrap();
    s.end_workspace_transition();
    assert!(s.state.phone.pending_workspace_switch.is_none());
    assert_eq!(
        s.state.phone.last_workspace_switch,
        Some(PhoneWorkspaceSwitchEvent {
            seq: seq_end,
            from_index: 0,
            target_index: 2,
            outcome: PhoneWorkspaceSwitchOutcome::Refused,
        })
    );
    for id in s.state.requests.iter().map(|r| r.id).collect::<Vec<_>>() {
        s.dispatch(UiAction::CompleteRequest { id, error: None }).unwrap();
    }

    s.dispatch(UiAction::Phone {
        action: PhoneAction::BeginWorkspaceSwitch { target: "builtin:workspace:illustrator".into(), adoption_serial: None },
    }).unwrap();
    let seq_err = s.state.phone.pending_workspace_switch.as_ref().unwrap().seq;
    let err_req = s.state.requests.iter().find_map(|r| match &r.kind {
        HostRequestKind::Workspace { command: WorkspaceCommand::Switch { id } }
            if id == "builtin:workspace:illustrator" => Some(r.id),
        _ => None,
    }).unwrap();
    s.dispatch(UiAction::CompleteRequest { id: err_req, error: Some("failed".into()) }).unwrap();
    assert!(s.state.phone.pending_workspace_switch.is_none());
    assert_eq!(
        s.state.phone.last_workspace_switch,
        Some(PhoneWorkspaceSwitchEvent {
            seq: seq_err,
            from_index: 0,
            target_index: 1,
            outcome: PhoneWorkspaceSwitchOutcome::Refused,
        })
    );
}

#[test]
fn web_phone_menu_footer_includes_fullscreen_with_view_menu_parity_and_native_hosts_omit_it() {
    let find_fullscreen = |items: &[crate::ContextMenuItem]| {
        items
            .iter()
            .find(|item| item.action == Some(UiAction::Invoke { command: CommandId::Fullscreen }))
            .cloned()
    };

    for platform in [Platform::Web, Platform::WebApple] {
        let mut s = phone_session_for(platform, WorkspacePreset::Painter, [390, 844]);
        let view_menu = s.application_menu(ApplicationMenu::View);
        let view_items: Vec<_> = view_menu.sections.into_iter().flatten().collect();
        let view_fs = find_fullscreen(&view_items).expect("View menu contains Full Screen on web");

        let strip = s.phone_menu().expect("phone menu").strip;
        let strip_fs = find_fullscreen(&strip).expect("web phone menu footer contains Full Screen");
        assert_eq!(strip_fs.action, view_fs.action);
        assert_eq!(strip_fs.label, view_fs.label);
        assert_eq!(strip_fs.enabled, view_fs.enabled);
        assert_eq!(strip_fs.selected, Some(false));
        assert_eq!(strip_fs.selected, view_fs.selected);
        assert_eq!(strip_fs.icon.as_deref(), Some("layer-fullscreen-enter-symbolic"));
        assert_eq!(strip_fs.tooltip.as_deref(), Some(view_fs.label.as_str()));

        s.dispatch(strip_fs.action.clone().unwrap()).unwrap();
        let req_id = s
            .state
            .requests
            .iter()
            .find_map(|req| matches!(req.kind, HostRequestKind::SetFullscreen { fullscreen: true }).then_some(req.id))
            .expect("activating footer Full Screen requests fullscreen entry");
        s.dispatch(UiAction::CompleteRequest { id: req_id, error: None }).unwrap();
        s.dispatch(UiAction::WindowFullscreen { fullscreen: true }).unwrap();

        let view_fs_on = find_fullscreen(
            &s.application_menu(ApplicationMenu::View).sections.into_iter().flatten().collect::<Vec<_>>(),
        )
        .expect("View Full Screen active");
        let strip_fs_on = find_fullscreen(&s.phone_menu().expect("phone menu").strip)
            .expect("footer Full Screen active");
        assert_eq!(strip_fs_on.selected, Some(true));
        assert_eq!(strip_fs_on.selected, view_fs_on.selected);
        assert_eq!(strip_fs_on.icon.as_deref(), Some("layer-fullscreen-exit-symbolic"));
        assert_eq!(strip_fs_on.label, view_fs_on.label);

        s.dispatch(strip_fs_on.action.clone().unwrap()).unwrap();
        assert!(
            s.state
                .requests
                .iter()
                .any(|req| matches!(req.kind, HostRequestKind::SetFullscreen { fullscreen: false })),
            "activating checked footer Full Screen requests fullscreen exit",
        );
    }

    for platform in [Platform::Android, Platform::Ios, Platform::Gtk] {
        let s = phone_session_for(platform, WorkspacePreset::Painter, [390, 844]);
        let strip = s.phone_menu().expect("phone menu").strip;
        assert!(
            find_fullscreen(&strip).is_none(),
            "{platform:?} phone menu footer must not contain Full Screen",
        );
    }
    for platform in [Platform::Mac, Platform::Windows] {
        assert!(!crate::phone::phone_menu_footer_commands(platform).contains(&CommandId::Fullscreen));
    }
}

#[test]
fn phone_menu_footer_places_capy_first_fullscreen_last_and_search_left_of_settings() {
    let one_finger = UiAction::Phone {
        action: PhoneAction::MenuOpen { page: crate::MenuPageId::OneFingerDrag, menu: None },
    };
    let swap = UiAction::Phone { action: PhoneAction::SwapSides };
    let cmd = |command| UiAction::Invoke { command };

    for platform in [Platform::Web, Platform::WebApple] {
        let mut s = phone_session_for(platform, WorkspacePreset::Painter, [390, 844]);
        let actions: Vec<_> = s
            .phone_menu()
            .expect("phone menu")
            .strip
            .into_iter()
            .filter_map(|item| item.action)
            .collect();
        assert_eq!(
            actions,
            vec![
                cmd(CommandId::ZenMode),
                cmd(CommandId::Gallery),
                cmd(CommandId::SearchCommands),
                cmd(CommandId::Settings),
                one_finger.clone(),
                swap.clone(),
                cmd(CommandId::Fullscreen),
            ],
            "{platform:?} with gallery"
        );

        s.set_gallery_available(false);
        let actions_no_gallery: Vec<_> = s
            .phone_menu()
            .expect("phone menu")
            .strip
            .into_iter()
            .filter_map(|item| item.action)
            .collect();
        assert_eq!(
            actions_no_gallery,
            vec![
                cmd(CommandId::ZenMode),
                cmd(CommandId::SearchCommands),
                cmd(CommandId::Settings),
                one_finger.clone(),
                swap.clone(),
                cmd(CommandId::Fullscreen),
            ],
            "{platform:?} without gallery"
        );
    }

    for platform in [Platform::Android, Platform::Ios, Platform::Gtk] {
        let s = phone_session_for(platform, WorkspacePreset::Painter, [390, 844]);
        let actions: Vec<_> = s
            .phone_menu()
            .expect("phone menu")
            .strip
            .into_iter()
            .filter_map(|item| item.action)
            .collect();
        assert_eq!(
            actions,
            vec![
                cmd(CommandId::ZenMode),
                cmd(CommandId::Gallery),
                cmd(CommandId::SearchCommands),
                cmd(CommandId::Settings),
                one_finger.clone(),
                swap.clone(),
            ],
            "{platform:?} without fullscreen"
        );
    }
}

#[test]
fn system_bars_policy_covers_phone_orientations_zen_gallery_themes_and_non_phone_hosts() {
    use crate::SystemBars;

    let snap_bars = |s: &mut UiSession<Recorder>| {
        let base = crate::UiSnapshot::from_state(&s.state, UiChange::default(), 0);
        base.publish_session(s, UiChange { regions: regions::ALL, ..Default::default() }, 1).system_bars
    };

    for platform in [Platform::Android, Platform::Ios] {
        for vp in [[390, 844], [412, 891], [360, 800]] {
            let mut s = phone_session_for(platform, WorkspacePreset::Painter, vp);
            s.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
            assert_eq!(snap_bars(&mut s), SystemBars { status_visible: true, light_icons: true }, "{platform:?} {vp:?} dark portrait");

            s.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
            assert_eq!(snap_bars(&mut s), SystemBars { status_visible: true, light_icons: false }, "{platform:?} {vp:?} light portrait");

            s.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
            assert!(s.state.phone.hidden);
            assert_eq!(snap_bars(&mut s), SystemBars { status_visible: false, light_icons: false }, "{platform:?} {vp:?} zen light portrait");

            s.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
            assert_eq!(snap_bars(&mut s), SystemBars { status_visible: false, light_icons: true }, "{platform:?} {vp:?} zen dark portrait");

            s.set_gallery_shown(true);
            assert_eq!(snap_bars(&mut s), SystemBars { status_visible: true, light_icons: true }, "{platform:?} {vp:?} gallery dark portrait");

            s.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
            assert_eq!(snap_bars(&mut s), SystemBars { status_visible: true, light_icons: false }, "{platform:?} {vp:?} gallery light portrait");

            let land = [vp[1], vp[0]];
            s.set_viewport(land.map(|v| v as f32), land).unwrap();
            assert_eq!(snap_bars(&mut s), SystemBars { status_visible: false, light_icons: false }, "{platform:?} {land:?} gallery landscape");

            s.set_gallery_shown(false);
            s.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
            assert!(!s.state.phone.hidden);
            assert_eq!(snap_bars(&mut s), SystemBars { status_visible: false, light_icons: false }, "{platform:?} {land:?} editor landscape");
        }

        for tablet_vp in [[1024, 768], [768, 1024], [375, 1024], [768, 1024]] {
            let mut s = session(platform);
            s.set_device_class(DeviceClass::Tablet);
            s.set_viewport(tablet_vp.map(|v| v as f32), tablet_vp).unwrap();
            s.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
            assert_eq!(snap_bars(&mut s), SystemBars { status_visible: false, light_icons: true }, "{platform:?} tablet {tablet_vp:?}");
            s.set_gallery_shown(true);
            assert_eq!(snap_bars(&mut s), SystemBars { status_visible: false, light_icons: true }, "{platform:?} tablet gallery {tablet_vp:?}");
        }
    }

    for platform in [Platform::Web, Platform::WebApple, Platform::Gtk, Platform::Mac, Platform::Windows] {
        for vp in [[390, 844], [1280, 800]] {
            let mut s = phone_session_for(platform, WorkspacePreset::Painter, vp);
            s.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
            assert_eq!(snap_bars(&mut s), SystemBars { status_visible: false, light_icons: true }, "{platform:?} {vp:?} dark");
            s.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
            assert_eq!(snap_bars(&mut s), SystemBars { status_visible: false, light_icons: false }, "{platform:?} {vp:?} light");
            s.set_gallery_shown(true);
            assert_eq!(snap_bars(&mut s), SystemBars { status_visible: false, light_icons: false }, "{platform:?} {vp:?} gallery");
        }
    }
}

#[test]
fn portrait_status_bar_clears_all_phone_chrome_and_stays_stable_across_zen_and_rotation() {
    let overlaps = |a: Bounds, b: Bounds| -> bool {
        a.width > 0.0
            && a.height > 0.0
            && b.width > 0.0
            && b.height > 0.0
            && a.x < b.x + b.width - 0.01
            && b.x < a.x + a.width - 0.01
            && a.y < b.y + b.height - 0.01
            && b.y < a.y + a.height - 0.01
    };
    let send_metrics = |s: &mut UiSession<Recorder>,
                        vp: [u32; 2],
                        insets: [f32; 4],
                        safe_area: [f32; 4],
                        corners: [f32; 4],
                        gesture_insets: [f32; 4],
                        bars_visible: bool,
                        status_bar_top: f32| {
        s.dispatch(UiAction::Phone {
            action: PhoneAction::Metrics {
                native: [0., 0.],
                native_counts: [0, 0],
                insets,
                corners,
                safe_area,
                gesture_insets,
                bars_visible,
                status_bar_top,
                movable: false,
                keyboard: 0.,
            },
        })
        .unwrap();
        let _ = vp;
    };

    let cases = [
        (Platform::Ios, [390u32, 844], [0., 54., 0., 0.], [0., 54., 0., 34.], [47.; 4], [0.; 4], 54.0_f32),
        (Platform::Android, [412, 891], [0., 32., 0., 0.], [0., 36., 0., 24.], [38.; 4], [24., 0., 24., 0.], 36.0),
        (Platform::Android, [360, 800], [0., 0., 0., 0.], [0., 28., 0., 16.], [24.; 4], [24., 0., 24., 0.], 28.0),
    ];

    for (platform, vp, cutout, safe, corners, gestures, bar_h) in cases {
        let mut s = phone_session_for(platform, WorkspacePreset::Illustrator, vp);
        send_metrics(&mut s, vp, cutout, safe, corners, gestures, true, bar_h);
        let p = s.phone_layout().unwrap();
        let status_band = Bounds { x: 0.0, y: 0.0, width: vp[0] as f32, height: bar_h };
        assert_eq!(p.status_bar_top, bar_h);
        assert!(p.grid.y >= bar_h + PhoneLayout::CAMERA_MARGIN - 0.01, "{platform:?} {vp:?}: grid overlaps status bar");
        assert!(!overlaps(status_band, p.grid));
        assert!(!overlaps(status_band, p.zen_corner));
        assert!(!overlaps(status_band, p.size));
        assert!(!overlaps(status_band, p.strength));
        assert!(!overlaps(status_band, p.size_active));
        assert!(!overlaps(status_band, p.strength_active));
        assert!(!overlaps(status_band, p.bar_area()));
        for (i, &tile) in p.tiles.iter().enumerate() {
            assert!(!overlaps(status_band, tile), "{platform:?} {vp:?}: tile {i} overlaps status bar");
        }
        for tall in [false, true] {
            let sheet = p.sheet_layout(tall);
            assert!(!overlaps(status_band, sheet.open));
            assert!(!overlaps(status_band, sheet.expanded));
            assert!(!overlaps(status_band, sheet.full_bounds));
        }
        let fills = s.state.phone_slider_fills();
        for rect in p.android_exclusion_rects_for_fills(false, true, fills, 2.0) {
            assert!(rect.y >= bar_h - 0.01, "{platform:?} {vp:?}: exclusion rect {rect:?} intrudes into status bar {bar_h}");
        }

        let zen_before = p.zen_corner;
        let grid_before = p.grid;
        let safe_before = p.safe_content_rect;

        s.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
        let hidden_safe = [safe[0], cutout[1], safe[2], safe[3]];
        let hidden_bar_report = if platform == Platform::Android { bar_h } else { 0.0 };
        send_metrics(&mut s, vp, cutout, hidden_safe, corners, gestures, false, hidden_bar_report);
        let p_zen = s.phone_layout().unwrap();
        assert_eq!(p_zen.status_bar_top, bar_h, "{platform:?} {vp:?}: portrait Zen keeps status bar reservation");
        assert_eq!(p_zen.zen_corner, zen_before, "{platform:?} {vp:?}: Zen corner must not jolt when status bar hides");
        assert_eq!((p_zen.grid.x, p_zen.grid.y), (grid_before.x, grid_before.y));
        assert_eq!(p_zen.safe_content_rect, safe_before, "{platform:?} {vp:?}: safe rect must not jolt when status bar hides");
        assert!(!overlaps(status_band, p_zen.zen_corner));

        s.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
        send_metrics(&mut s, vp, cutout, safe, corners, gestures, true, bar_h);
        assert_eq!(s.phone_layout().unwrap().grid, grid_before);
        assert_eq!(s.phone_layout().unwrap().status_bar_top, bar_h);

        let land_vp = [vp[1], vp[0]];
        s.set_viewport(land_vp.map(|v| v as f32), land_vp).unwrap();
        send_metrics(&mut s, land_vp, [cutout[1], 0., 0., 0.], [cutout[1], 0., 0., 0.], corners, gestures, false, 24.0);
        let land = s.phone_layout().unwrap();
        assert!(land.landscape);
        assert_eq!(land.status_bar_top, 0.0);
        assert_eq!(land.grid.y, PhoneLayout::SIDE_MARGIN);

        s.set_viewport(vp.map(|v| v as f32), vp).unwrap();
        let back_before_metrics = s.phone_layout().unwrap();
        assert_eq!(back_before_metrics.status_bar_top, bar_h);
        assert_eq!(back_before_metrics.grid.y, grid_before.y);
    }

    for (platform, vp) in [
        (Platform::Gtk, [1400u32, 900]),
        (Platform::Gtk, [390, 844]),
        (Platform::Android, [1024, 768]),
        (Platform::Android, [768, 1024]),
        (Platform::Web, [390, 844]),
        (Platform::WebApple, [390, 844]),
    ] {
        let mut a = phone_session_for(platform, WorkspacePreset::Painter, vp);
        let mut b = phone_session_for(platform, WorkspacePreset::Painter, vp);
        send_metrics(&mut a, vp, [0.; 4], [0.; 4], [0.; 4], [0.; 4], false, 0.0);
        send_metrics(&mut b, vp, [0.; 4], [0.; 4], [0.; 4], [0.; 4], false, 48.0);
        let la = a.layout(vp.map(|v| v as f32));
        let lb = b.layout(vp.map(|v| v as f32));
        assert_eq!(la.work_area, lb.work_area, "{platform:?} {vp:?} work_area must be unaffected by status_bar_top");
        assert_eq!(la.groups, lb.groups, "{platform:?} {vp:?} groups must be unaffected by status_bar_top");
        assert_eq!(la.phone, lb.phone, "{platform:?} {vp:?} phone must be unaffected by status_bar_top");
        assert_eq!(a.phone_layout(), b.phone_layout(), "{platform:?} {vp:?} phone_layout must be unaffected by status_bar_top");
    }
}

#[test]
fn portrait_status_bar_shown_keeps_full_rail_back_swipe_exclusions() {
    let mut s = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, [390, 844]);
    s.set_device_class(DeviceClass::Phone);
    s.set_viewport([390., 844.], [780, 1688]).unwrap();
    let send = |s: &mut UiSession<Recorder>, safe_top: f32| {
        s.dispatch(UiAction::Phone {
            action: PhoneAction::Metrics {
                native: [0., 0.],
                native_counts: [0, 0],
                insets: [0., 32., 0., 0.],
                corners: [44.; 4],
                safe_area: [0., safe_top, 0., 24.],
                gesture_insets: [24., 0., 24., 0.],
                bars_visible: false,
                status_bar_top: 36.0,
                movable: false,
                keyboard: 0.,
            },
        })
        .unwrap();
    };
    let fills = s.state.phone_slider_fills();
    send(&mut s, 36.0);
    let shown = s.phone_layout().unwrap();
    let shown_rects = shown.android_exclusion_rects_for_fills(false, true, fills, 2.0);
    send(&mut s, 32.0);
    let hidden = s.phone_layout().unwrap();
    let hidden_rects = hidden.android_exclusion_rects_for_fills(false, true, fills, 2.0);
    assert_eq!(shown_rects, hidden_rects);
    let right_span: f32 = shown_rects
        .iter()
        .filter(|r| r.x + r.width >= 389.0)
        .map(|r| r.height)
        .sum();
    assert!(right_span >= 380.0, "right rail exclusion must stay uncapped (~384 dp), got {right_span}");
    assert!(
        shown_rects.iter().any(|r| r.contains(384.0, 250.0)),
        "(384, 250) on Size rail must be excluded: {shown_rects:?}"
    );
    for rect in &shown_rects {
        assert!(rect.y >= 36.0 - 0.01, "exclusion {rect:?} must stay below 36 dp status band");
    }
}

#[test]
fn landscape_and_zen_ignore_lingering_status_bar_inset_while_keeping_cutout_and_portrait_stability() {
    let send_metrics = |s: &mut UiSession<Recorder>,
                        insets: [f32; 4],
                        safe_area: [f32; 4],
                        gesture_insets: [f32; 4],
                        bars_visible: bool,
                        status_bar_top: f32| {
        s.dispatch(UiAction::Phone {
            action: PhoneAction::Metrics {
                native: [0., 0.],
                native_counts: [0, 0],
                insets,
                corners: [32.; 4],
                safe_area,
                gesture_insets,
                bars_visible,
                status_bar_top,
                movable: false,
                keyboard: 0.,
            },
        })
        .unwrap();
    };

    for (platform, portrait, cutout_top, bar_h) in [
        (Platform::Android, [412u32, 869], 32.0_f32, 36.0_f32),
        (Platform::Ios, [390u32, 844], 54.0_f32, 54.0_f32),
    ] {
        let mut s = phone_session_for(platform, WorkspacePreset::Illustrator, portrait);
        send_metrics(&mut s, [0., cutout_top, 0., 0.], [0., bar_h, 0., 24.], [24., bar_h, 24., 24.], false, bar_h);
        let portrait_before = s.phone_layout().unwrap();
        assert_eq!(portrait_before.status_bar_top, bar_h);

        let landscape = [portrait[1], portrait[0]];
        s.set_viewport(landscape.map(|v| v as f32), landscape).unwrap();
        send_metrics(&mut s, [cutout_top, 0., 0., 0.], [cutout_top, 24., 0., 0.], [24., 24., 24., 0.], false, 24.0);
        let land_lingering = s.phone_layout().unwrap();

        let settled_bar = if platform == Platform::Android { 24.0 } else { 0.0 };
        send_metrics(&mut s, [cutout_top, 0., 0., 0.], [cutout_top, 0., 0., 0.], [24., 24., 24., 0.], false, settled_bar);
        let land_clean = s.phone_layout().unwrap();

        assert_eq!(land_lingering, land_clean, "{platform:?}: lingering status inset in landscape must match clean landscape");
        assert_eq!(land_lingering.status_bar_top, 0.0);
        assert_eq!(land_lingering.safe_area[1], 0.0);
        assert_eq!(land_lingering.grid.y, 24.0);

        send_metrics(&mut s, [0., 28., 0., 0.], [0., 36., 0., 0.], [24., 24., 24., 0.], false, 36.0);
        let land_cutout_lingering = s.phone_layout().unwrap();
        send_metrics(&mut s, [0., 28., 0., 0.], [0., 28., 0., 0.], [24., 24., 24., 0.], false, settled_bar);
        let land_cutout_clean = s.phone_layout().unwrap();
        assert_eq!(land_cutout_lingering, land_cutout_clean, "{platform:?}: landscape top cutout stays while lingering bar is stripped");
        assert_eq!(land_cutout_lingering.safe_area[1], 28.0);

        s.set_viewport(portrait.map(|v| v as f32), portrait).unwrap();
        send_metrics(&mut s, [0., cutout_top, 0., 0.], [0., bar_h, 0., 24.], [24., bar_h, 24., 24.], false, bar_h);
        assert_eq!(s.phone_layout().unwrap(), portrait_before, "{platform:?}: landscape to portrait stays identical");

        s.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
        let zen_lingering = s.phone_layout().unwrap();
        let hidden_portrait_bar = if platform == Platform::Android { bar_h } else { 0.0 };
        send_metrics(&mut s, [0., cutout_top, 0., 0.], [0., cutout_top, 0., 24.], [24., 0., 24., 24.], false, hidden_portrait_bar);
        let zen_clean = s.phone_layout().unwrap();
        assert_eq!(zen_lingering.zen_corner, portrait_before.zen_corner, "{platform:?}: Zen corner keeps portrait band");
        assert_eq!(zen_clean.zen_corner, portrait_before.zen_corner, "{platform:?}: cleared Zen corner stays fixed");
    }

    let mut web = phone_session_for(Platform::Web, WorkspacePreset::Painter, [844, 390]);
    send_metrics(&mut web, [0.; 4], [0., 24., 0., 0.], [0.; 4], false, 0.0);
    assert_eq!(web.phone_layout().unwrap().safe_area[1], 24.0);
}

#[test]
fn note10_landscape_matches_control_and_ignores_lingering_status_bar_inset() {
    let cutout_side = 90.0_f32 / 2.625;
    let send_metrics = |s: &mut UiSession<Recorder>, safe_top: f32, status_bar_top: f32| {
        s.dispatch(UiAction::Phone {
            action: PhoneAction::Metrics {
                native: [0., 0.],
                native_counts: [0, 0],
                insets: [cutout_side, 0., 0., 0.],
                corners: [32.; 4],
                safe_area: [cutout_side, safe_top, 0., 0.],
                gesture_insets: [24., 24., 24., 0.],
                bars_visible: false,
                status_bar_top,
                movable: false,
                keyboard: 0.,
            },
        })
        .unwrap();
    };

    let mut s = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, [869, 412]);
    send_metrics(&mut s, 24.0, 24.0);
    let lingering = s.phone_layout().unwrap();
    send_metrics(&mut s, 0.0, 24.0);
    let clean = s.phone_layout().unwrap();

    let mut control = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, [869, 412]);
    control.set_device_class(DeviceClass::Tablet);
    send_metrics(&mut control, 0.0, 0.0);
    let expected = control.phone_layout().unwrap();

    assert_eq!(lingering, expected, "Note 10 landscape with lingering status bar must match 4b70cc4a67 control");
    assert_eq!(clean, expected, "Note 10 clean landscape must match 4b70cc4a67 control");
    assert_eq!(lingering.grid.y, 24.0, "Note 10 landscape grid must preserve 24 dp top gesture margin (not 12 or 36)");
}

#[test]
fn phone_chrome_keyboard_does_not_shrink_camera_work_area_or_shift_command_search_pivot() {
    let vp = [440u32, 956];
    let safe = [0., 62., 0., 34.];
    let cutout = [0., 62., 0., 0.];
    let setup = |keyboard: f32, hidden: bool, size: [u32; 2], safe_edges: [f32; 4], cutout_edges: [f32; 4]| {
        let mut s = phone_session_for(Platform::Ios, WorkspacePreset::Painter, size);
        s.set_device_class(DeviceClass::Phone);
        if hidden {
            s.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
        }
        s.dispatch(phone_metrics(size, cutout_edges, safe_edges, [0.; 4], [0.; 4], false, keyboard)).unwrap();
        s
    };

    let unobstructed = setup(0.0, true, vp, safe, cutout);
    let base_layout = unobstructed.phone_layout().unwrap();
    assert_eq!(base_layout.work_area, Bounds { x: 0.0, y: 62.0, width: 440.0, height: 860.0 });
    assert_eq!(unobstructed.state().camera.work_area, [0.0, 62.0, 440.0, 860.0]);
    assert_eq!(unobstructed.state().camera.view_center(), [220.0, 478.0]);

    let run_via_search = |s: &mut UiSession<Recorder>, query: &str| {
        s.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
        s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Commit { text: query.into() } }).unwrap();
    };
    let mut base_zoom_in = setup(0.0, true, vp, safe, cutout);
    run_via_search(&mut base_zoom_in, "Zoom in");
    let mut base_zoom_out = setup(0.0, true, vp, safe, cutout);
    run_via_search(&mut base_zoom_out, "Zoom out");
    let mut base_fit = setup(0.0, true, vp, safe, cutout);
    base_fit.dispatch(UiAction::Invoke { command: CommandId::ZoomIn }).unwrap();
    run_via_search(&mut base_fit, "Fit canvas");

    let mut with_kb = setup(318.0, true, vp, safe, cutout);
    with_kb.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
    let kb_layout = with_kb.phone_layout().unwrap();
    assert_eq!(kb_layout.clear_area, Bounds { x: 0.0, y: 62.0, width: 440.0, height: 576.0 });
    assert_eq!(kb_layout.work_area, Bounds { x: 0.0, y: 62.0, width: 440.0, height: 860.0 });
    assert_eq!(with_kb.state().camera.work_area, [0.0, 62.0, 440.0, 860.0]);
    assert_eq!(with_kb.state().camera.view_center(), [220.0, 478.0]);

    with_kb.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Commit { text: "Zoom in".into() } }).unwrap();
    assert!(with_kb.state().command_search.is_none());
    assert_eq!(with_kb.state().camera.zoom, base_zoom_in.state().camera.zoom);
    assert_eq!(with_kb.state().camera.translation, base_zoom_in.state().camera.translation);
    assert_eq!(with_kb.state().camera.work_area, base_zoom_in.state().camera.work_area);

    let mut with_kb_out = setup(318.0, true, vp, safe, cutout);
    run_via_search(&mut with_kb_out, "Zoom out");
    assert_eq!(with_kb_out.state().camera.zoom, base_zoom_out.state().camera.zoom);
    assert_eq!(with_kb_out.state().camera.translation, base_zoom_out.state().camera.translation);

    let mut with_kb_fit = setup(318.0, true, vp, safe, cutout);
    with_kb_fit.dispatch(UiAction::Invoke { command: CommandId::ZoomIn }).unwrap();
    run_via_search(&mut with_kb_fit, "Fit canvas");
    assert_eq!(with_kb_fit.state().camera.zoom, base_fit.state().camera.zoom);
    assert_eq!(with_kb_fit.state().camera.translation, base_fit.state().camera.translation);

    for (size, safe_edges, cutout_edges) in [
        ([440u32, 956], [0., 62., 0., 34.], [0., 62., 0., 0.]),
        ([956u32, 440], [62., 0., 0., 21.], [62., 0., 0., 0.]),
    ] {
        let base = setup(0.0, false, size, safe_edges, cutout_edges);
        let kb = setup(318.0, false, size, safe_edges, cutout_edges);
        let base_p = base.phone_layout().unwrap();
        let kb_p = kb.phone_layout().unwrap();
        assert!(kb_p.clear_area.height < base_p.clear_area.height, "{size:?}: clear_area must avoid soft keyboard");
        assert_eq!(kb_p.work_area, base_p.work_area, "{size:?}: chrome keyboard must not shrink phone.work_area");
        assert_eq!(kb.state().camera.work_area, base.state().camera.work_area, "{size:?}: chrome keyboard must not shrink camera.work_area");
    }
}

fn document_center_on_surface(s: &UiSession<Recorder>) -> [f32; 2] {
    let [w, h] = s.engine.document().composition().size;
    let [a, b, c, d, tx, ty] = s.state.camera.document_to_surface();
    let [x, y] = [w as f32 * 0.5, h as f32 * 0.5];
    [a * x + c * y + tx, b * x + d * y + ty]
}

fn assert_center_near(s: &UiSession<Recorder>, expected: [f32; 2], label: &str) {
    let actual = document_center_on_surface(s);
    assert!(
        (actual[0] - expected[0]).abs() <= 1.0 && (actual[1] - expected[1]).abs() <= 1.0,
        "{label}: document center {actual:?} drifted from {expected:?}"
    );
}

fn assert_view_commands_keep_center(s: &mut UiSession<Recorder>, expected: [f32; 2], label: &str) {
    invoke(s, CommandId::FitCanvas);
    assert_center_near(s, expected, &format!("{label} after FitCanvas"));
    for step in 1..=4 {
        invoke(s, CommandId::ZoomIn);
        assert_center_near(s, expected, &format!("{label} after ZoomIn #{step}"));
    }

    invoke(s, CommandId::FitCanvas);
    assert_center_near(s, expected, &format!("{label} before ZoomOut"));
    for step in 1..=4 {
        invoke(s, CommandId::ZoomOut);
        assert_center_near(s, expected, &format!("{label} after ZoomOut #{step}"));
    }

    invoke(s, CommandId::FitCanvas);
    invoke(s, CommandId::RotateRight);
    assert_center_near(s, expected, &format!("{label} after RotateRight"));
    invoke(s, CommandId::RotateLeft);
    assert_center_near(s, expected, &format!("{label} after RotateLeft"));
    s.dispatch(UiAction::SetRotation { rotation: 0.45 }).unwrap();
    assert_center_near(s, expected, &format!("{label} after SetRotation"));
    invoke(s, CommandId::ResetRotation);
    assert_center_near(s, expected, &format!("{label} after ResetRotation"));

    invoke(s, CommandId::FitCanvas);
    for (name, command) in [
        ("FlipHorizontal #1", CommandId::FlipHorizontal),
        ("FlipVertical #1", CommandId::FlipVertical),
        ("FlipHorizontal #2", CommandId::FlipHorizontal),
        ("FlipVertical #2", CommandId::FlipVertical),
    ] {
        invoke(s, command);
        assert_center_near(s, expected, &format!("{label} after {name}"));
    }

    invoke(s, CommandId::FitCanvas);
    s.dispatch(UiAction::SetZoom { zoom: 1.5 }).unwrap();
    assert_center_near(s, expected, &format!("{label} after SetZoom"));
    invoke(s, CommandId::ActualPixels);
    assert_center_near(s, expected, &format!("{label} after ActualPixels"));
}

fn setup_iphone_17_pro_max(hidden: bool, keyboard: f32, scale: u32) -> UiSession<Recorder> {
    let logical_u32 = [440u32, 956];
    let logical = logical_u32.map(|v| v as f32);
    let physical = logical_u32.map(|v| v * scale);
    let safe = [0., 62., 0., 34.];
    let cutout = [0., 62., 0., 0.];
    let mut s = phone_session_for(Platform::Ios, WorkspacePreset::Painter, logical_u32);
    s.set_device_class(DeviceClass::Phone);
    s.set_viewport(logical, physical).unwrap();
    if hidden {
        s.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
    }
    s.dispatch(phone_metrics(logical_u32, cutout, safe, [0.; 4], [0.; 4], false, keyboard)).unwrap();
    s
}

#[test]
fn phone_portrait_view_commands_anchor_on_screen_center() {
    for scale in [1u32, 3] {
        let mut s = setup_iphone_17_pro_max(false, 0.0, scale);
        let layout = s.phone_layout().unwrap();
        assert!(!layout.hidden);
        assert!(layout.size.width > 0.0 && layout.strength.width > 0.0);
        let screen_center = [220.0 * scale as f32, 478.0 * scale as f32];
        let [wx, wy, ww, wh] = s.state.camera.work_area;
        let work_center = [wx + ww * 0.5, wy + wh * 0.5];
        assert!((work_center[0] - screen_center[0]).abs() > 1.0);
        assert!((work_center[1] - screen_center[1]).abs() > 1.0);
        assert_view_commands_keep_center(&mut s, screen_center, &format!("phone portrait @{scale}x"));
    }
}

#[test]
fn phone_zen_view_commands_anchor_on_screen_center() {
    for scale in [1u32, 3] {
        let mut s = setup_iphone_17_pro_max(true, 0.0, scale);
        let layout = s.phone_layout().unwrap();
        assert!(layout.hidden);
        let screen_center = [220.0 * scale as f32, 478.0 * scale as f32];
        let [wx, wy, ww, wh] = s.state.camera.work_area;
        let work_center = [wx + ww * 0.5, wy + wh * 0.5];
        assert!((work_center[1] - screen_center[1]).abs() > 1.0);
        assert_view_commands_keep_center(&mut s, screen_center, &format!("phone zen @{scale}x"));
    }
}

#[test]
fn phone_keyboard_up_view_commands_match_unobstructed_screen_center() {
    let screen_center = [220.0, 478.0];
    for hidden in [false, true] {
        let mut base = setup_iphone_17_pro_max(hidden, 0.0, 1);
        let mut kb = setup_iphone_17_pro_max(hidden, 318.0, 1);
        let base_layout = base.phone_layout().unwrap();
        let kb_layout = kb.phone_layout().unwrap();
        assert!(kb_layout.clear_area.height < base_layout.clear_area.height);
        assert_eq!(kb_layout.work_area, base_layout.work_area);

        let actions = [
            UiAction::Invoke { command: CommandId::FitCanvas },
            UiAction::Invoke { command: CommandId::ZoomIn },
            UiAction::Invoke { command: CommandId::ZoomIn },
            UiAction::Invoke { command: CommandId::ZoomIn },
            UiAction::Invoke { command: CommandId::ZoomIn },
            UiAction::Invoke { command: CommandId::FitCanvas },
            UiAction::Invoke { command: CommandId::ZoomOut },
            UiAction::Invoke { command: CommandId::ZoomOut },
            UiAction::Invoke { command: CommandId::ZoomOut },
            UiAction::Invoke { command: CommandId::ZoomOut },
            UiAction::Invoke { command: CommandId::FitCanvas },
            UiAction::Invoke { command: CommandId::RotateRight },
            UiAction::SetRotation { rotation: 0.45 },
            UiAction::Invoke { command: CommandId::ResetRotation },
            UiAction::Invoke { command: CommandId::FlipHorizontal },
            UiAction::Invoke { command: CommandId::FlipVertical },
        ];
        for (index, action) in actions.into_iter().enumerate() {
            base.dispatch(action.clone()).unwrap();
            kb.dispatch(action).unwrap();
            assert_eq!(kb.state.camera.zoom, base.state.camera.zoom, "hidden={hidden} step={index}");
            assert_eq!(kb.state.camera.rotation, base.state.camera.rotation, "hidden={hidden} step={index}");
            assert_eq!(kb.state.camera.flipped, base.state.camera.flipped, "hidden={hidden} step={index}");
            assert_eq!(kb.state.camera.translation, base.state.camera.translation, "hidden={hidden} step={index}");
            assert_eq!(kb.state.camera.work_area, base.state.camera.work_area, "hidden={hidden} step={index}");
            assert_center_near(&kb, screen_center, &format!("phone keyboard hidden={hidden} step={index}"));
        }
    }
}

#[test]
fn desktop_docked_view_commands_anchor_on_work_area_center() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1440.0, 900.0], [1440, 900]).unwrap();
    assert_eq!(s.canvas_fit(), crate::Fit::WorkArea);
    let [wx, wy, ww, wh] = s.state.camera.work_area;
    let work_center = [wx + ww * 0.5, wy + wh * 0.5];
    assert!((work_center[0] - 720.0).abs() > 1.0 || (work_center[1] - 450.0).abs() > 1.0);
    assert_view_commands_keep_center(&mut s, work_center, "desktop docked 1440x900");
}

#[test]
fn phone_and_floating_view_center_covers_center_on_zoom_click_and_geometry_recentering() {
    let mut phone = setup_iphone_17_pro_max(false, 0.0, 1);
    let mut floating = session(Platform::Gtk);
    let painter = crate::PreparedWorkspace::new(
        crate::WorkspaceCapture::from_template(&WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap(),
    ).unwrap();
    floating.adopt_workspace(painter).unwrap();
    floating.set_viewport([1440.0, 900.0], [1440, 900]).unwrap();
    floating.dispatch(UiAction::MeasureHeader { height: 48.0, items: Vec::new(), menu: None }).unwrap();

    for (label, s, screen_center) in [
        ("phone portrait", &mut phone, [220.0f32, 478.0]),
        ("desktop floating", &mut floating, [720.0f32, 450.0]),
    ] {
        assert_eq!(s.canvas_fit(), crate::Fit::Screen, "{label}");
        let [wx, wy, ww, wh] = s.state.camera.work_area;
        let work_center = [wx + ww * 0.5, wy + wh * 0.5];
        assert!(
            (work_center[0] - screen_center[0]).abs() > 1.0 || (work_center[1] - screen_center[1]).abs() > 1.0,
            "{label}: work_center {work_center:?} should differ from screen_center {screen_center:?}"
        );

        invoke(s, CommandId::FitCanvas);
        s.state.camera.center_on([250.0, 350.0]);
        let mapped = layer_core::Affine(s.state.camera.document_to_surface()).map(layer_core::Point { x: 250.0, y: 350.0 });
        assert!(
            (mapped.x - screen_center[0]).abs() <= 0.01 && (mapped.y - screen_center[1]).abs() <= 0.01,
            "{label} center_on: {mapped:?} vs {screen_center:?}"
        );

        invoke(s, CommandId::FitCanvas);
        invoke(s, CommandId::Zoom);
        invoke(s, CommandId::CenterZoomClicks);
        let click = [screen_center[0] - 40.0, screen_center[1] - 60.0];
        let clicked_doc = s.state.camera.input_transform().map(layer_core::Point { x: click[0], y: click[1] });
        s.input(pointer_input(1, ContactPhase::Down, PointerKind::Mouse, PointerButton::Primary, click, 0)).unwrap();
        s.input(pointer_input(1, ContactPhase::Up, PointerKind::Mouse, PointerButton::Primary, click, 0)).unwrap();
        let after_click = layer_core::Affine(s.state.camera.document_to_surface()).map(clicked_doc);
        assert!(
            (after_click.x - screen_center[0]).abs() <= 0.5 && (after_click.y - screen_center[1]).abs() <= 0.5,
            "{label} center-on-click: {after_click:?} vs {screen_center:?}"
        );

        invoke(s, CommandId::FitCanvas);
        invoke(s, CommandId::SaveView);
        let saved_view = s.state.camera.view();
        invoke(s, CommandId::ZoomIn);
        invoke(s, CommandId::PreviousView);
        assert_eq!(s.state.camera.view(), saved_view, "{label} PreviousView");
        invoke(s, CommandId::ZoomIn);
        invoke(s, CommandId::RestoreView);
        assert_eq!(s.state.camera.view(), saved_view, "{label} RestoreView");

        let captured = super::session_recovery::SessionCamera::capture(&s.state.camera);
        let restored = captured.restore(&s.state.camera).unwrap();
        let diff = (restored.translation[0] - s.state.camera.translation[0]).hypot(restored.translation[1] - s.state.camera.translation[1]);
        assert!(diff <= 0.01, "{label} SessionCamera roundtrip shifted by {diff}");

        invoke(s, CommandId::FitCanvas);
        invoke(s, CommandId::FlipImageHorizontal);
        assert_center_near(s, screen_center, &format!("{label} FlipImageHorizontal"));

        invoke(s, CommandId::FitCanvas);
        let nav_vp = [264.0, 200.0];
        let geometry = crate::NavigatorGeometry::new(&s.state.camera, s.engine.document().composition().size, nav_vp).unwrap();
        let inside = [
            geometry.work_area.iter().map(|p| p[0]).sum::<f32>() * 0.25,
            geometry.work_area.iter().map(|p| p[1]).sum::<f32>() * 0.25,
        ];
        let before_nav = s.state.camera.translation;
        s.dispatch(UiAction::Navigator { phase: ContactPhase::Down, position: inside, viewport: nav_vp }).unwrap();
        let nav_shift = (s.state.camera.translation[0] - before_nav[0]).hypot(s.state.camera.translation[1] - before_nav[1]);
        assert!(nav_shift <= 0.01, "{label} Navigator grab jumped by {nav_shift}");
        s.dispatch(UiAction::Navigator { phase: ContactPhase::Up, position: inside, viewport: nav_vp }).unwrap();
    }
}

#[test]
fn phone_recovery_restore_syncs_screen_fit_before_first_view_command() {
    let screen_center = [220.0f32, 478.0];
    for hidden in [false, true] {
        let mut source = setup_iphone_17_pro_max(hidden, 0.0, 1);
        source.frame(0, 0).unwrap();
        invoke(&mut source, CommandId::FitCanvas);
        invoke(&mut source, CommandId::ZoomIn);
        assert_center_near(&source, screen_center, &format!("recovery source hidden={hidden}"));
        let capture = source.capture_session().unwrap();
        let metadata = capture.metadata().unwrap();
        assert!(metadata.value["camera"].get("fit").is_none());
        let saved = super::session_recovery::tests::checkpoint(&source);

        let window = setup_iphone_17_pro_max(hidden, 0.0, 1);
        let loaded = saved.load();
        let mut restored = UiSession::from_project(
            Recorder::default(),
            loaded.document().clone(),
            None,
            [440, 956],
            Platform::Ios,
        ).unwrap();
        restored.frame(0, 0).unwrap();
        let observed = loaded.state.destination.clone();
        restored.restore_session(loaded, false, observed).unwrap();
        restored.inherit_restored_window_state(&window).unwrap();

        assert_eq!(restored.state.camera.fit, crate::Fit::Screen, "hidden={hidden}: fit before first view command");
        assert_eq!(restored.state.camera.view_center(), screen_center, "hidden={hidden}: view_center before first view command");
        assert_center_near(&restored, screen_center, &format!("recovery restored hidden={hidden} before commands"));

        for step in 1..=4 {
            invoke(&mut restored, CommandId::ZoomIn);
            assert_center_near(&restored, screen_center, &format!("recovery hidden={hidden} ZoomIn #{step}"));
        }
        invoke(&mut restored, CommandId::RotateRight);
        assert_center_near(&restored, screen_center, &format!("recovery hidden={hidden} RotateRight"));
        invoke(&mut restored, CommandId::FlipHorizontal);
        assert_center_near(&restored, screen_center, &format!("recovery hidden={hidden} FlipHorizontal"));
    }
}


#[test]
fn phone_settings_bar_sheet_uses_single_sheet_state_and_skips_serde() {
    let mut s = session(Platform::Android);
    s.set_viewport([390., 844.], [390, 844]).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::ShowToolSettingsBar }).unwrap();
    assert!(s.state.settings_bar.is_some());
    assert_eq!(s.state.active_phone_sheet(), None);

    s.dispatch(UiAction::Phone { action: PhoneAction::SettingsBar { context: None, sheet: None } }).unwrap();
    assert_eq!(s.state.phone.sheet, Some(crate::PhoneSheetKind::Bar { slot: crate::CanvasBarSlot::Settings }));
    assert_eq!(s.state.active_phone_sheet(), Some(crate::PhoneSheetKind::Bar { slot: crate::CanvasBarSlot::Settings }));
    assert!(s.state.phone.sheet_serial > 0);

    let serialized = serde_json::to_value(&s.state.phone).unwrap();
    assert!(serialized.get("sheet").is_none(), "PhoneState::sheet must be #[serde(skip)]");
    assert!(serialized.get("sheet_serial").is_none(), "PhoneState::sheet_serial must be #[serde(skip)]");
    assert!(serialized.get("menu_serial").is_none(), "PhoneState::menu_serial must be #[serde(skip)]");
    let deserialized: crate::PhoneState = serde_json::from_value(serialized).unwrap();
    assert_eq!(deserialized.sheet, None);
    assert_eq!(deserialized.sheet_serial, 0);
    assert_eq!(deserialized.menu_serial, 0);
    assert_eq!(
        serde_json::from_value::<PhoneAction>(serde_json::json!({"kind": "dismiss_sheet"})).unwrap(),
        PhoneAction::DismissSheet { sheet: None },
    );
    assert_eq!(
        serde_json::from_value::<PhoneAction>(serde_json::json!({"kind": "settings_bar"})).unwrap(),
        PhoneAction::SettingsBar { context: None, sheet: None },
    );

    s.dispatch(UiAction::Phone { action: PhoneAction::Menu }).unwrap();
    assert_eq!(s.state.phone.sheet, None);
    assert_eq!(s.state.active_phone_sheet(), Some(crate::PhoneSheetKind::Menu));

    s.dispatch(UiAction::Phone { action: PhoneAction::SettingsBar { context: None, sheet: None } }).unwrap();
    assert!(!s.state.phone.menu);
    assert_eq!(s.state.active_phone_sheet(), Some(crate::PhoneSheetKind::Bar { slot: crate::CanvasBarSlot::Settings }));

    s.dispatch(UiAction::Phone { action: PhoneAction::SettingsBar { context: None, sheet: None } }).unwrap();
    assert_eq!(s.state.active_phone_sheet(), None);

    s.dispatch(UiAction::Phone { action: PhoneAction::SettingsBar { context: None, sheet: None } }).unwrap();
    assert_eq!(s.state.active_phone_sheet(), Some(crate::PhoneSheetKind::Bar { slot: crate::CanvasBarSlot::Settings }));
    s.dispatch(UiAction::Invoke { command: CommandId::ShowToolSettingsBar }).unwrap();
    assert_eq!(s.state.phone.sheet, None);
    assert_eq!(s.state.active_phone_sheet(), None);

    s.dispatch(UiAction::Phone { action: PhoneAction::SettingsBar { context: None, sheet: None } }).unwrap();
    assert_eq!(s.state.active_phone_sheet(), None, "opening SettingsBar without a bar is a no-op");

    s.dispatch(UiAction::Effect { action: crate::EffectAction::TryFilter { effect: "gaussian_blur".into() } }).unwrap();
    s.dispatch(UiAction::Phone { action: PhoneAction::SettingsBar { context: None, sheet: None } }).unwrap();
    assert_eq!(s.state.active_phone_sheet(), Some(crate::PhoneSheetKind::Bar { slot: crate::CanvasBarSlot::Settings }));
    s.dispatch(UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }).unwrap();
    assert_eq!(s.state.phone.sheet, None);
    assert_eq!(s.state.active_phone_sheet(), None);
}

#[test]
fn phone_insert_effect_opens_properties_sheet_requests_tonal_histogram_and_clears_zen() {
    let mut s = phone_session_for(Platform::Android, WorkspacePreset::Photographer, [412, 915]);
    s.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
    assert!(s.state.phone.hidden);

    s.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
    s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Query { text: "Curves".into() } }).unwrap();
    let id = s.state.command_search.as_ref()
        .and_then(|v| v.results.iter().find(|r| r.id.contains("\"insert\"") && r.id.contains("\"effect\":\"curves\"")).map(|r| r.id.clone()))
        .expect("Curves search result");
    let change = s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Execute { id, value: None } }).unwrap();

    assert_ne!(change.regions & regions::CUSTOMIZATION, 0);
    assert!(change.canvas_wake);
    assert!(!s.state.phone.hidden);
    assert_eq!(
        s.state.active_phone_sheet(),
        Some(PhoneSheetKind::Drawer(crate::PhoneDrawerAnchor::Sheet)),
    );
    let drawer = s.state.customization.drawer.as_ref().expect("phone Properties drawer");
    assert_eq!(drawer.anchor, DrawerAnchor::Phone { anchor: crate::PhoneDrawerAnchor::Sheet });
    assert_eq!(drawer.columns, vec![vec![Panel::Properties]]);
    assert!(s.panel_is_presented(Panel::Properties));
    assert_eq!(s.state.layer_properties.title, "Curves");
    s.frame(100_000_000, 100_000_000).unwrap();
    assert!(s.tonal_histogram.demand, "Curves in phone Properties sheet must request tonal histogram");

    let before_layout = s.state.workspace.layout.clone();
    for effect in ["levels", "hue_saturation", "color_balance", "selective_color"] {
        let ch = s.dispatch(UiAction::Effect { action: crate::EffectAction::Insert { effect: effect.into() } }).unwrap();
        assert_ne!(ch.regions & regions::CUSTOMIZATION, 0, "{effect}: publishes customization region");
        assert_eq!(
            s.state.active_phone_sheet(),
            Some(PhoneSheetKind::Drawer(crate::PhoneDrawerAnchor::Sheet)),
            "{effect}: opens phone Properties sheet",
        );
        assert_eq!(
            s.state.customization.drawer.as_ref().map(|d| &d.columns),
            Some(&vec![vec![Panel::Properties]]),
        );
    }
    assert_eq!(s.state.workspace.layout, before_layout, "phone effect insertion must not mutate docked layout");
}

#[test]
fn phone_sheet_policy_sizes_portrait_drawer_to_natural_extent_without_changing_landscape() {
    let mut s = phone_session_for(Platform::Android, WorkspacePreset::Photographer, [390, 844]);
    let layout = s.phone_layout().unwrap();
    let kind = PhoneSheetKind::Drawer(crate::PhoneDrawerAnchor::Sheet);
    let base = layout.sheet_policy(kind, None, false);
    assert_eq!(base.stops.len(), 3);
    let normal_open = base.stops[1];
    let normal_expanded = base.stops[2];

    let snug = layout.sheet_policy(kind, Some(crate::SheetFit::natural(260.0)), false);
    assert_eq!(snug.stops, vec![0.0, 260.0]);
    assert!(snug.layout.merged);
    assert!(!snug.keyboard_retargets_expanded);
    assert_eq!(snug.layout.open.height, 260.0);
    assert_eq!(snug.layout.expanded.height, 260.0);

    let very_short = layout.sheet_policy(kind, Some(crate::SheetFit::natural(48.0)), false);
    let min_ext = (2.0 * PhoneLayout::drawer_scale().corner_radius()).round();
    assert_eq!(very_short.stops, vec![0.0, min_ext]);
    assert!(very_short.layout.merged);

    let mid_tall = normal_open + PhoneLayout::SHEET_STOP_MERGE + 40.0;
    assert!(mid_tall < normal_expanded);
    let kept = layout.sheet_policy(kind, Some(crate::SheetFit::natural(mid_tall)), false);
    assert_eq!(kept.stops, base.stops);
    assert_eq!(kept.layout.open, base.layout.open);
    assert_eq!(kept.layout.expanded, base.layout.expanded);
    assert!(!kept.layout.merged);

    s.set_viewport([844.0, 390.0], [1688, 780]).unwrap();
    let land = s.phone_layout().unwrap();
    let land_base = land.sheet_policy(kind, None, false);
    let land_natural = land.sheet_policy(kind, Some(crate::SheetFit::natural(260.0)), false);
    assert_eq!(land_natural.stops, land_base.stops);
    assert_eq!(land_natural.layout.open, land_base.layout.open);
}

#[test]
fn phone_sheet_policy_opens_a_drawer_to_its_declared_open_extent_below_the_full_stop() {
    let mut s = phone_session_for(Platform::Android, WorkspacePreset::Photographer, [390, 844]);
    let layout = s.phone_layout().unwrap();
    let kind = PhoneSheetKind::Drawer(crate::PhoneDrawerAnchor::Sheet);
    let base = layout.sheet_policy(kind, None, false);
    let [normal_open, full] = [base.stops[1], base.stops[2]];
    let fit = |natural, open| Some(crate::SheetFit { natural, open: Some(open) });

    for open in [normal_open - 30.0, normal_open + 40.0] {
        let policy = layout.sheet_policy(kind, fit(full + 200.0, open), false);
        assert_eq!(policy.stops, vec![0.0, open, full]);
        assert_eq!(policy.layout.open.height, open);
        assert_eq!(policy.layout.open.y + open, base.layout.open.y + normal_open);
        assert_eq!(policy.layout.expanded, base.layout.expanded);
        assert_eq!(policy.closed_travel, open + PhoneLayout::SHEET_EDGE_GAP);
    }
    for open in [full - PhoneLayout::SHEET_STOP_MERGE + 1.0, full + 60.0] {
        let policy = layout.sheet_policy(kind, fit(full + 200.0, open), false);
        assert_eq!(policy.stops, vec![0.0, full]);
        assert!(policy.layout.merged);
    }
    assert_eq!(layout.sheet_policy(kind, fit(260.0, 300.0), false).stops, vec![0.0, 260.0]);
    let full_fit = layout.sheet_policy(kind, Some(crate::SheetFit::open_to_full(normal_open + 40.0)), false);
    assert_eq!(full_fit.stops, vec![0.0, normal_open + 40.0]);
    assert!(full_fit.layout.merged);
    let capped_fit = layout.sheet_policy(kind, Some(crate::SheetFit::open_to_full(full + 60.0)), false);
    assert_eq!(capped_fit.stops, vec![0.0, full]);
    assert!(capped_fit.layout.merged);

    s.set_viewport([844.0, 390.0], [1688, 780]).unwrap();
    let land = s.phone_layout().unwrap();
    assert_eq!(land.sheet_policy(kind, fit(900.0, 200.0), false).stops, land.sheet_policy(kind, None, false).stops);
}

#[test]
fn phone_brush_family_tiles_open_library_picker_across_all_workspaces() {
    use crate::{BrushSetFamily, DrawerPicker, ToolSlotId};

    for preset in [WorkspacePreset::Painter, WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        let mut s = phone_session_for(Platform::Android, preset, [411, 891]);
        let grid = s.state.effective_phone_grid().into_owned();
        let expected: Vec<(ToolbarControl, BrushSetFamily, &str)> = match preset {
            WorkspacePreset::Painter => vec![
                (ToolbarControl::Command { command: CommandId::DrawingBrush }, BrushSetFamily::Drawing, "Brushes"),
                (ToolbarControl::Command { command: CommandId::Eraser }, BrushSetFamily::Eraser, "Erasers"),
            ],
            WorkspacePreset::Illustrator | WorkspacePreset::Photographer => vec![
                (ToolbarControl::Command { command: CommandId::DrawingBrush }, BrushSetFamily::Drawing, "Brushes"),
                (ToolbarControl::ToolSlot { slot: ToolSlotId::Blend }, BrushSetFamily::Sculpt, "Blenders"),
                (ToolbarControl::Command { command: CommandId::Eraser }, BrushSetFamily::Eraser, "Erasers"),
            ],
        };
        for (control, family, title) in expected {
            let tile = grid.tiles.iter()
                .find(|t| t.kind == crate::PhoneTileKind::Control(control))
                .unwrap_or_else(|| panic!("{preset:?} missing {control:?}"))
                .id;
            s.dispatch(UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }).unwrap();
            s.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile } }).unwrap();
            if s.state.customization.drawer.is_none() {
                s.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile } }).unwrap();
            }
            let drawer = s.state.customization.drawer.as_ref().expect("brush drawer open");
            assert_eq!(drawer.picker, Some(DrawerPicker::Brush { family }), "{preset:?}/{control:?}");
            assert!(drawer.columns.is_empty(), "{preset:?}/{control:?}: no legacy panel columns");
            let view = s.state.brush_settings.as_ref().expect("brush_settings view");
            assert!(view.drawer_picker.is_none(), "{preset:?}/{control:?}: uses brush library, not tool picker");
            let lib = view.library.as_ref().expect("library view");
            assert_eq!(lib.eyebrow.as_ref(), title, "{preset:?}/{control:?}: library title");
            assert_eq!(lib.family, Some(family), "{preset:?}/{control:?}: library family");
        }
    }
}

#[test]
fn phone_brush_eraser_blender_and_tool_pickers_stay_open_on_selection() {
    use crate::{BrushSetFamily, DrawerPicker, ToolSlotId};

    let open_tile_drawer = |s: &mut UiSession<Recorder>, control: ToolbarControl| -> u32 {
        let tile = s
            .state
            .effective_phone_grid()
            .tiles
            .iter()
            .find(|t| t.kind == crate::PhoneTileKind::Control(control))
            .unwrap_or_else(|| panic!("missing tile for {control:?}"))
            .id;
        s.dispatch(UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }).unwrap();
        s.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile } }).unwrap();
        if s.state.customization.drawer.is_none() {
            s.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile } }).unwrap();
        }
        tile
    };

    for preset in [WorkspacePreset::Painter, WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        let mut s = phone_session_for(Platform::Android, preset, [411, 891]);

        let brush_families: Vec<(ToolbarControl, BrushSetFamily, bool)> = match preset {
            WorkspacePreset::Painter => vec![
                (ToolbarControl::Command { command: CommandId::DrawingBrush }, BrushSetFamily::Drawing, false),
                (ToolbarControl::Command { command: CommandId::Eraser }, BrushSetFamily::Eraser, true),
            ],
            WorkspacePreset::Illustrator | WorkspacePreset::Photographer => vec![
                (ToolbarControl::Command { command: CommandId::DrawingBrush }, BrushSetFamily::Drawing, false),
                (ToolbarControl::ToolSlot { slot: ToolSlotId::Blend }, BrushSetFamily::Sculpt, false),
                (ToolbarControl::Command { command: CommandId::Eraser }, BrushSetFamily::Eraser, true),
            ],
        };
        for (control, family, erasing) in brush_families {
            let tile = open_tile_drawer(&mut s, control);
            let expected_anchor = DrawerAnchor::Phone { anchor: crate::PhoneDrawerAnchor::Tool(tile) };
            let target_id = s
                .state
                .brush_settings
                .as_ref()
                .and_then(|v| v.library.as_ref())
                .and_then(|lib| lib.brushes.iter().find(|b| !b.active).map(|b| b.id))
                .unwrap_or_else(|| panic!("{preset:?}/{family:?}: expected an inactive brush in active set"));
            let pick = if erasing {
                UiAction::SelectEraserBrush { id: target_id }
            } else {
                UiAction::SelectBrush { id: target_id }
            };
            s.dispatch(pick).unwrap();
            assert_eq!(s.state.brush.preset, target_id, "{preset:?}/{family:?}: brush selected");
            let drawer = s
                .state
                .customization
                .drawer
                .as_ref()
                .unwrap_or_else(|| panic!("{preset:?}/{family:?}: picking a brush must leave the phone drawer open"));
            assert_eq!(drawer.anchor, expected_anchor, "{preset:?}/{family:?}: anchor unchanged");
            assert_eq!(drawer.picker, Some(DrawerPicker::Brush { family }), "{preset:?}/{family:?}: picker unchanged");
            let lib = s
                .state
                .brush_settings
                .as_ref()
                .and_then(|v| v.library.as_ref())
                .expect("anchored brush library stays open");
            assert!(
                lib.brushes.iter().any(|b| b.id == target_id && b.active),
                "{preset:?}/{family:?}: newly picked brush is active in open library"
            );
        }

        for (control, picker) in [
            (ToolbarControl::ToolSlot { slot: ToolSlotId::Bucket }, DrawerPicker::FillAndShape),
            (ToolbarControl::Command { command: CommandId::Select }, DrawerPicker::Select),
        ] {
            if !s.state.effective_phone_grid().tiles.iter().any(|t| t.kind == crate::PhoneTileKind::Control(control)) {
                s.try_mutate_session(|m| m.workspace.layout.insert_phone_tools(preset, None, &[control])).unwrap();
            }
            let tile = open_tile_drawer(&mut s, control);
            let action = s
                .state
                .brush_settings
                .as_ref()
                .and_then(|v| v.drawer_picker.as_ref())
                .and_then(|p| p.rows.iter().find(|r| r.item.enabled && !r.item.selected).map(|r| r.item.action.clone()))
                .unwrap_or_else(|| panic!("{preset:?}/{picker:?}: inactive row"));
            s.dispatch(action).unwrap();
            let drawer = s.state.customization.drawer.as_ref().unwrap_or_else(|| panic!("{preset:?}/{picker:?}: drawer stays open"));
            assert_eq!(drawer.anchor, DrawerAnchor::Phone { anchor: crate::PhoneDrawerAnchor::Tool(tile) }, "{preset:?}/{picker:?}");
            assert_eq!(drawer.picker, Some(picker), "{preset:?}: picker stays open on tool pick");
        }
    }

    let mut vec_s = phone_session_for(Platform::Android, WorkspacePreset::Painter, [411, 891]);
    vec_s.dispatch(UiAction::Invoke { command: CommandId::NewVectorLayer }).unwrap();
    let eraser_tile = open_tile_drawer(&mut vec_s, ToolbarControl::Command { command: CommandId::Eraser });
    vec_s.dispatch(UiAction::Invoke { command: CommandId::EraseWholePaths }).unwrap();
    let drawer = vec_s.state.customization.drawer.as_ref().expect("vector eraser drawer stays open");
    assert_eq!(drawer.anchor, DrawerAnchor::Phone { anchor: crate::PhoneDrawerAnchor::Tool(eraser_tile) });
    assert_eq!(drawer.picker, Some(DrawerPicker::Brush { family: BrushSetFamily::Eraser }));

    let mut bar_s = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, [411, 891]);
    bar_s.dispatch(UiAction::Phone { action: PhoneAction::SettingsBar { context: None, sheet: None } }).unwrap();
    assert_eq!(bar_s.state.active_phone_sheet(), Some(PhoneSheetKind::Bar { slot: crate::CanvasBarSlot::Settings }));
    let other_brush = tools::brush_ids()
        .find(|&id| id != bar_s.state.brush.preset)
        .expect("another brush");
    bar_s.dispatch(UiAction::SelectBrush { id: other_brush }).unwrap();
    assert_eq!(bar_s.state.active_phone_sheet(), None, "SettingsBar sheet still closes on brush switch");

    for (platform, viewport) in [(Platform::Gtk, [1280, 800]), (Platform::Ios, [1024, 768])] {
        let mut s = session(platform);
        adopt_preset(&mut s, WorkspacePreset::Painter);
        s.set_viewport(viewport.map(|v| v as f32), viewport).unwrap();
        let brush_header_id = s
            .state
            .workspace
            .layout
            .header
            .entries()
            .find(|e| e.item == crate::HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } })
            .expect("header brush tool")
            .id;
        s.dispatch(UiAction::MeasureHeader {
            height: 60.0,
            items: vec![crate::HeaderItemBounds {
                id: brush_header_id,
                bounds: crate::Bounds { x: 800.0, y: 0.0, width: 40.0, height: 60.0 },
            }],
            menu: None,
        }).unwrap();
        s.dispatch(UiAction::ActivateHeaderItem { id: brush_header_id }).unwrap();
        if s.state.customization.drawer.is_none() {
            s.dispatch(UiAction::ActivateHeaderItem { id: brush_header_id }).unwrap();
        }
        let target_id = s
            .state
            .brush_settings
            .as_ref()
            .and_then(|v| v.library.as_ref())
            .and_then(|lib| lib.brushes.iter().find(|b| !b.active).map(|b| b.id))
            .expect("inactive desktop/tablet brush");
        s.dispatch(UiAction::SelectBrush { id: target_id }).unwrap();
        assert_eq!(s.state.brush.preset, target_id);
        assert_eq!(
            s.state.customization.drawer.as_ref().and_then(|d| d.picker),
            Some(DrawerPicker::Brush { family: BrushSetFamily::Drawing }),
            "{platform:?}: desktop/tablet brush drawer unchanged"
        );
    }
}

#[test]
fn phone_filter_selection_closes_filters_drawer_and_keeps_trial_while_pickers_and_desktop_stay_open() {
    let phone_sheet = DrawerAnchor::Phone { anchor: crate::PhoneDrawerAnchor::Sheet };
    let phone_tool = DrawerAnchor::Phone { anchor: crate::PhoneDrawerAnchor::Tool(1) };
    assert!(ContentDrawer::for_picker(DrawerPicker::Filters, phone_sheet).closes_on_selection());
    assert!(ContentDrawer::for_picker(DrawerPicker::Filters, phone_tool).closes_on_selection());
    assert!(ContentDrawer::for_control_in(ToolbarControl::Panel { panel: Panel::Adjustments }, phone_sheet, false).unwrap().closes_on_selection());
    for picker in [
        DrawerPicker::Brush { family: BrushSetFamily::Drawing },
        DrawerPicker::Brush { family: BrushSetFamily::Eraser },
        DrawerPicker::Brush { family: BrushSetFamily::Sculpt },
        DrawerPicker::FillAndShape,
        DrawerPicker::Select,
    ] {
        assert!(!ContentDrawer::for_picker(picker, phone_sheet).closes_on_selection(), "{picker:?} stays open on selection");
        assert!(!ContentDrawer::for_picker(picker, phone_tool).closes_on_selection(), "{picker:?} stays open on selection");
    }
    assert!(!ContentDrawer::for_picker(DrawerPicker::Filters, DrawerAnchor::Header { id: 1 }).closes_on_selection());
    assert!(!ContentDrawer::for_control_in(ToolbarControl::Panel { panel: Panel::Layers }, phone_sheet, false).unwrap().closes_on_selection());

    for platform in [Platform::Android, Platform::Web] {
        for (label, preset, open) in [
            ("sketch-picker", WorkspacePreset::Painter, UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }),
            ("paint-panel", WorkspacePreset::Illustrator, UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Adjustments } }),
        ] {
            let mut s = phone_session_for(platform, preset, [411, 891]);
            s.dispatch(open.clone()).unwrap();
            assert_eq!(s.state.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Filters), "{platform:?} {label}: drawer opened");
            assert_eq!(s.state.active_phone_sheet(), Some(PhoneSheetKind::Drawer(crate::PhoneDrawerAnchor::Sheet)));

            let before_layers = s.engine.document().scene().order().len();
            s.dispatch(UiAction::Effect { action: crate::EffectAction::TryFilter { effect: "vignette".into() } }).unwrap();
            assert!(s.state.customization.drawer.is_none(), "{platform:?} {label}: picking filter closes phone Filters drawer");
            assert_eq!(s.state.active_phone_sheet(), None, "{platform:?} {label}: no phone sheet left open");
            assert!(s.state.brush_settings.is_none(), "{platform:?} {label}: anchored picker view cleared");
            assert!(s.has_filter_trial(), "{platform:?} {label}: filter trial stays active");
            assert!(s.state.settings_bar.is_some(), "{platform:?} {label}: filter settings bar shows on canvas");
            assert!(s.filter_handle_overlay().is_some(), "{platform:?} {label}: vignette on-canvas handle visible");

            s.dispatch(open.clone()).unwrap();
            assert_eq!(s.state.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Filters));
            s.dispatch(UiAction::Effect { action: crate::EffectAction::TryFilter { effect: "gaussian_blur".into() } }).unwrap();
            assert!(s.state.customization.drawer.is_none(), "{platform:?} {label}: switching filter closes phone Filters drawer again");
            assert!(s.has_filter_trial());

            let serial = s.filter_trial.as_ref().unwrap().serial;
            s.dispatch(UiAction::Effect { action: crate::EffectAction::ApplyTrial { serial } }).unwrap();
            assert!(!s.has_filter_trial());
            assert_eq!(s.engine.document().scene().order().len(), before_layers + 1);
        }

        let mut photo = phone_session_for(platform, WorkspacePreset::Photographer, [411, 891]);
        let filters_tile = photo
            .state
            .effective_phone_grid()
            .tiles
            .iter()
            .find(|t| t.kind == crate::PhoneTileKind::Control(ToolbarControl::Panel { panel: Panel::Adjustments }))
            .expect("Photo grid Adjustments tile")
            .id;
        photo.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile: filters_tile } }).unwrap();
        assert_eq!(photo.state.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Filters));
        photo.dispatch(UiAction::Effect { action: crate::EffectAction::TryFilter { effect: "gaussian_blur".into() } }).unwrap();
        assert!(photo.state.customization.drawer.is_none(), "{platform:?} photo tile: picking filter closes Filters drawer");
        assert!(photo.has_filter_trial() && photo.state.settings_bar.is_some());
    }

    let mut desktop = session(Platform::Gtk);
    adopt_preset(&mut desktop, WorkspacePreset::Painter);
    desktop.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    let adj_header_id = desktop
        .state
        .workspace
        .layout
        .header
        .entries()
        .find(|e| e.item == crate::HeaderItem::Tool { control: ToolbarControl::Panel { panel: Panel::Adjustments } })
        .expect("desktop header Adjustments item")
        .id;
    desktop.dispatch(UiAction::MeasureHeader {
        height: 60.0,
        items: vec![crate::HeaderItemBounds {
            id: adj_header_id,
            bounds: crate::Bounds { x: 80.0, y: 0.0, width: 40.0, height: 60.0 },
        }],
        menu: None,
    }).unwrap();
    desktop.dispatch(UiAction::ActivateHeaderItem { id: adj_header_id }).unwrap();
    assert_eq!(desktop.state.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Filters));
    desktop.dispatch(UiAction::Effect { action: crate::EffectAction::TryFilter { effect: "vignette".into() } }).unwrap();
    assert_eq!(
        desktop.state.customization.drawer.as_ref().and_then(|d| d.picker),
        Some(DrawerPicker::Filters),
        "desktop Sketch Filters drawer must stay open on filter selection",
    );
    assert!(desktop.has_filter_trial());
}

#[test]
fn phone_filters_reopen_remembers_last_category_and_search_in_session_while_desktop_is_unchanged() {
    let active_picker = |s: &UiSession<Recorder>| {
        let view = s.state.brush_settings.as_ref().and_then(|v| v.drawer_picker.as_deref()).expect("Filters picker view");
        (view.source.clone(), view.search_query.clone())
    };

    for platform in [Platform::Android, Platform::Web] {
        let mut s = phone_session_for(platform, WorkspacePreset::Painter, [411, 891]);
        s.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }).unwrap();
        let categories: Vec<std::sync::Arc<str>> = s
            .state
            .brush_settings
            .as_ref()
            .and_then(|v| v.drawer_picker.as_deref())
            .expect("Filters picker")
            .sets
            .iter()
            .filter_map(|set| match &set.key {
                crate::DrawerPickerSetKey::FilterCategory { category } => Some(category.clone()),
                _ => None,
            })
            .collect();
        assert!(categories.len() >= 3, "expected multiple filter categories: {categories:?}");
        let default_cat = categories[0].clone();
        let target_cat = categories[categories.len() - 1].clone();
        let browse_cat = categories[1].clone();

        s.dispatch(UiAction::BrushLibrary {
            action: crate::BrushLibraryAction::SelectDrawerPickerSet {
                key: crate::DrawerPickerSetKey::FilterCategory { category: target_cat.clone() },
            },
        }).unwrap();
        assert_eq!(
            active_picker(&s),
            (crate::DrawerPickerSource::Set { key: crate::DrawerPickerSetKey::FilterCategory { category: target_cat.clone() } }, String::new()),
        );
        let picked_filter = match &s.state.brush_settings.as_ref().unwrap().drawer_picker.as_deref().unwrap().rows[0].key {
            crate::DrawerPickerRowKey::Filter { id } => id.clone(),
            _ => panic!("expected filter row"),
        };

        s.dispatch(UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }).unwrap();
        assert!(s.state.customization.drawer.is_none());
        s.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }).unwrap();
        assert_eq!(
            active_picker(&s).0,
            crate::DrawerPickerSource::Set { key: crate::DrawerPickerSetKey::FilterCategory { category: target_cat.clone() } },
            "{platform:?}: reopening Filters after dismiss returns to last category",
        );

        let save_count_before = s.state.requests.iter().filter(|r| matches!(r.kind, crate::HostRequestKind::SaveSettings { .. })).count();
        s.dispatch(UiAction::Effect { action: crate::EffectAction::TryFilter { effect: picked_filter } }).unwrap();
        assert!(s.state.customization.drawer.is_none(), "{platform:?}: pick closes Filters drawer");
        assert!(s.has_filter_trial());

        s.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }).unwrap();
        s.dispatch(UiAction::BrushLibrary {
            action: crate::BrushLibraryAction::SelectDrawerPickerSet {
                key: crate::DrawerPickerSetKey::FilterCategory { category: browse_cat.clone() },
            },
        }).unwrap();
        s.dispatch(UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }).unwrap();
        s.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }).unwrap();
        assert_eq!(
            active_picker(&s).0,
            crate::DrawerPickerSource::Set { key: crate::DrawerPickerSetKey::FilterCategory { category: browse_cat.clone() } },
            "{platform:?}: reopening Filters while another filter trial is active keeps last browsed category",
        );

        let serial = s.filter_trial.as_ref().unwrap().serial;
        s.dispatch(UiAction::Effect { action: crate::EffectAction::ApplyTrial { serial } }).unwrap();
        s.dispatch(UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }).unwrap();
        s.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }).unwrap();
        assert_eq!(
            active_picker(&s).0,
            crate::DrawerPickerSource::Set { key: crate::DrawerPickerSetKey::FilterCategory { category: browse_cat.clone() } },
            "{platform:?}: reopening Filters after applying trial returns to last category",
        );

        s.dispatch(UiAction::BrushLibrary { action: crate::BrushLibraryAction::SetSearch { query: "blur".into() } }).unwrap();
        s.dispatch(UiAction::Effect { action: crate::EffectAction::TryFilter { effect: "gaussian_blur".into() } }).unwrap();
        assert!(s.state.customization.drawer.is_none());
        let serial = s.filter_trial.as_ref().unwrap().serial;
        s.dispatch(UiAction::Effect { action: crate::EffectAction::DiscardTrial { serial } }).unwrap();
        s.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }).unwrap();
        assert_eq!(
            active_picker(&s),
            (crate::DrawerPickerSource::Search, "blur".to_string()),
            "{platform:?}: reopening Filters after search pick and cancel restores search view",
        );
        let save_count_after = s.state.requests.iter().filter(|r| matches!(r.kind, crate::HostRequestKind::SaveSettings { .. })).count();
        assert_eq!(save_count_before, save_count_after, "{platform:?}: filter location is session memory only");

        let mut fresh = phone_session_for(platform, WorkspacePreset::Painter, [411, 891]);
        fresh.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }).unwrap();
        assert_eq!(
            active_picker(&fresh),
            (crate::DrawerPickerSource::Set { key: crate::DrawerPickerSetKey::FilterCategory { category: default_cat } }, String::new()),
            "{platform:?}: fresh session starts at default filter category",
        );
    }

    let mut desktop = session(Platform::Gtk);
    adopt_preset(&mut desktop, WorkspacePreset::Painter);
    desktop.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
    let adj_header_id = desktop
        .state
        .workspace
        .layout
        .header
        .entries()
        .find(|e| e.item == crate::HeaderItem::Tool { control: ToolbarControl::Panel { panel: Panel::Adjustments } })
        .expect("desktop header Adjustments item")
        .id;
    desktop.dispatch(UiAction::MeasureHeader {
        height: 60.0,
        items: vec![crate::HeaderItemBounds {
            id: adj_header_id,
            bounds: crate::Bounds { x: 80.0, y: 0.0, width: 40.0, height: 60.0 },
        }],
        menu: None,
    }).unwrap();
    desktop.dispatch(UiAction::ActivateHeaderItem { id: adj_header_id }).unwrap();
    desktop.dispatch(UiAction::Effect { action: crate::EffectAction::TryFilter { effect: "gaussian_blur".into() } }).unwrap();
    desktop.dispatch(UiAction::BrushLibrary {
        action: crate::BrushLibraryAction::SelectDrawerPickerSet {
            key: crate::DrawerPickerSetKey::FilterCategory { category: "color".into() },
        },
    }).unwrap();
    desktop.dispatch(UiAction::ActivateHeaderItem { id: adj_header_id }).unwrap();
    assert!(desktop.state.customization.drawer.is_none());
    desktop.dispatch(UiAction::ActivateHeaderItem { id: adj_header_id }).unwrap();
    assert_eq!(
        active_picker(&desktop).0,
        crate::DrawerPickerSource::Set { key: crate::DrawerPickerSetKey::FilterCategory { category: "blur".into() } },
        "desktop Sketch Filters drawer keeps snapping back to active trial category on reopen",
    );
}

#[test]
fn phone_sheet_policy_fits_portrait_menu_and_settings_bar_between_open_and_expanded_without_changing_landscape() {
    for kind in [PhoneSheetKind::Menu, PhoneSheetKind::Bar { slot: crate::CanvasBarSlot::Settings }] {
        for viewport in [[411, 891], [360, 640]] {
            let mut s = phone_session_for(Platform::Android, WorkspacePreset::Painter, viewport);
            let layout = s.phone_layout().unwrap();
            let base = layout.sheet_policy(kind, None, false);
            assert_eq!(base.stops.len(), 3, "{kind:?} {viewport:?}: base sheet has 3 stops");
            let normal_open = base.stops[1];
            let expanded = base.stops[2];

            let short = layout.sheet_policy(kind, Some(crate::SheetFit::natural(normal_open - 80.0)), false);
            assert_eq!(short.stops, vec![0.0, normal_open, expanded], "{kind:?} {viewport:?}: never shrinks below default open");
            assert_eq!(short.layout.open.height, normal_open);
            assert!(!short.layout.merged);

            let mid = (normal_open + (expanded - PhoneLayout::SHEET_STOP_MERGE - 24.0)) * 0.5;
            if mid > normal_open + 1.0 && expanded - mid > PhoneLayout::SHEET_STOP_MERGE {
                let fitted = layout.sheet_policy(kind, Some(crate::SheetFit::natural(mid)), false);
                assert_eq!(fitted.stops, vec![0.0, mid, expanded], "{kind:?} {viewport:?}: expands to fit mid content");
                assert_eq!(fitted.layout.open.height, mid);
                assert_eq!(fitted.layout.expanded.height, expanded);
                assert!(!fitted.layout.merged);
            }

            let near_full = expanded - PhoneLayout::SHEET_STOP_MERGE * 0.5;
            let merged_near = layout.sheet_policy(kind, Some(crate::SheetFit::natural(near_full)), false);
            assert_eq!(merged_near.stops, vec![0.0, expanded], "{kind:?} {viewport:?}: merges open stop when within merge band");
            assert_eq!(merged_near.layout.open.height, expanded);
            assert!(merged_near.layout.merged);

            let overflowing = layout.sheet_policy(kind, Some(crate::SheetFit::natural(expanded + 200.0)), false);
            assert_eq!(overflowing.stops, vec![0.0, expanded], "{kind:?} {viewport:?}: overflowing content clamps to expanded");
            assert_eq!(overflowing.layout.open.height, expanded);
            assert!(overflowing.layout.merged);

            let drawer_kind = PhoneSheetKind::Drawer(crate::PhoneDrawerAnchor::Sheet);
            let drawer_base = layout.sheet_policy(drawer_kind, None, false);
            let drawer_tall = layout.sheet_policy(drawer_kind, Some(crate::SheetFit::natural(normal_open + 100.0)), false);
            assert_eq!(drawer_tall.stops, drawer_base.stops, "{viewport:?}: ordinary drawer does not expand past default");

            s.set_viewport([viewport[1] as f32, viewport[0] as f32], [viewport[1] * 2, viewport[0] * 2]).unwrap();
            let land = s.phone_layout().unwrap();
            let land_base = land.sheet_policy(kind, None, false);
            let land_fit = land.sheet_policy(kind, Some(crate::SheetFit::natural(520.0)), false);
            assert_eq!(land_fit.stops, land_base.stops, "{kind:?} {viewport:?}: landscape stops unchanged");
            assert_eq!(land_fit.layout.open, land_base.layout.open);
        }
    }
}

#[test]
fn two_phone_rail_edits_project_last_surviving_tuple_across_finish_cancel_defer_revalidate_and_retire() {
    use crate::{BrushLibraryAction, LibraryKey};
    use layer_core::DefaultBrushPreset;

    let setup = || {
        let mut s = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, [390, 844]);
        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 8.0 }).unwrap();
        s.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
        s
    };
    let rail_down = |s: &mut UiSession<Recorder>, idx: usize, cid_num: u64, value: Option<f32>| {
        let controls = s.test_controls();
        let bound = controls.resolve_phone_slider(idx).unwrap();
        let cid = UiSession::<Recorder>::test_contact_id(cid_num);
        let id = bound.field.id.to_string();
        let edit = bound.edit;
        drop(controls);
        let res = s.dispatch(ControlInput::down(
            edit,
            cid,
            s.state.phone.turn_generation,
            UiAction::ToolSettingContact { id: id.clone(), phase: ContactPhase::Down, value, gesture_id: 0 },
        )).unwrap();
        (cid, id, res)
    };
    let rail_move = |s: &mut UiSession<Recorder>, cid: ContactId, id: &str, value: f32| {
        s.dispatch(ControlInput::moved(
            cid,
            UiAction::ToolSettingContact { id: id.into(), phase: ContactPhase::Move, value: Some(value), gesture_id: 0 },
        )).unwrap()
    };
    let rail_up = |s: &mut UiSession<Recorder>, cid: ContactId, id: &str, value: Option<f32>| {
        s.dispatch(ControlInput::up(
            cid,
            UiAction::ToolSettingContact { id: id.into(), phase: ContactPhase::Up, value, gesture_id: 0 },
        )).unwrap()
    };

    {
        let mut s = setup();
        let ctx0 = s.state.toolbar_context();
        let (c_sz, id_sz, r1) = rail_down(&mut s, 0, 1, None);
        assert!(r1.control_admitted);
        assert_eq!(s.state.phone.slider, Some((ToolbarControl::BrushSizeSlider, 8.0, ctx0)));
        assert!(rail_move(&mut s, c_sz, &id_sz, 40.0).control_admitted);
        assert_eq!(s.state.phone.slider, Some((ToolbarControl::BrushSizeSlider, 8.0, ctx0)));

        let (c_st, id_st, r2) = rail_down(&mut s, 1, 2, None);
        assert!(r2.control_admitted);
        assert_eq!(s.state.phone.slider, Some((ToolbarControl::BrushStrengthSlider, 1.0, ctx0)));
        assert!(rail_move(&mut s, c_st, &id_st, 0.4).control_admitted);

        let (_, _, dup_sz) = rail_down(&mut s, 0, 3, Some(20.0));
        assert!(!dup_sz.control_admitted);
        assert_eq!(s.controls.active_settings.len(), 2);
        assert_eq!(s.state.phone.slider, Some((ToolbarControl::BrushStrengthSlider, 1.0, ctx0)));

        let up_st = rail_up(&mut s, c_st, &id_st, Some(0.4));
        assert!(up_st.control_admitted);
        assert_ne!(up_st.regions & regions::BRUSH, 0);
        assert_eq!(s.state.phone.slider, Some((ToolbarControl::BrushSizeSlider, 8.0, ctx0)));

        let up_sz = rail_up(&mut s, c_sz, &id_sz, Some(40.0));
        assert!(up_sz.control_admitted);
        assert_eq!(s.state.phone.slider, None);
    }

    {
        let mut s = setup();
        let ctx0 = s.state.toolbar_context();
        let (c_sz, id_sz, _) = rail_down(&mut s, 0, 10, None);
        let (c_st, id_st, _) = rail_down(&mut s, 1, 11, None);
        assert_eq!(s.state.phone.slider, Some((ToolbarControl::BrushStrengthSlider, 1.0, ctx0)));
        assert!(rail_up(&mut s, c_sz, &id_sz, Some(32.0)).control_admitted);
        assert_eq!(s.state.phone.slider, Some((ToolbarControl::BrushStrengthSlider, 1.0, ctx0)));
        assert!(rail_up(&mut s, c_st, &id_st, Some(0.5)).control_admitted);
        assert_eq!(s.state.phone.slider, None);
    }

    {
        let mut s = setup();
        let ctx0 = s.state.toolbar_context();
        let (c_sz, id_sz, _) = rail_down(&mut s, 0, 20, None);
        let (c_st, _, _) = rail_down(&mut s, 1, 21, None);
        assert!(s.dispatch(ControlInput::cancel(c_st)).unwrap().control_admitted);
        assert_eq!(s.state.phone.slider, Some((ToolbarControl::BrushSizeSlider, 8.0, ctx0)));
        assert!(rail_up(&mut s, c_sz, &id_sz, None).control_admitted);
        assert_eq!(s.state.phone.slider, None);

        let (c_sz2, _, _) = rail_down(&mut s, 0, 22, None);
        let (c_st2, _, _) = rail_down(&mut s, 1, 23, None);
        assert!(s.dispatch(ControlInput::cancel(c_sz2)).unwrap().control_admitted);
        assert_eq!(s.state.phone.slider, Some((ToolbarControl::BrushStrengthSlider, 1.0, ctx0)));
        assert!(s.dispatch(ControlInput::cancel(c_st2)).unwrap().control_admitted);
        assert_eq!(s.state.phone.slider, None);
    }

    {
        let mut s = setup();
        let ctx0 = s.state.toolbar_context();
        s.configure_workspace_manager(ManagedWorkspace {
            id: "test".into(),
            name: "Painting".into(),
            baseline: durable_layout(&s.state.workspace.layout),
            switcher: Vec::new(),
            switcher_phone_grids: Default::default(),
            choices: Vec::new(),
        }).unwrap();
        let (c_sz, id_sz, _) = rail_down(&mut s, 0, 30, None);
        assert!(rail_move(&mut s, c_sz, &id_sz, 30.0).control_admitted);
        let (c_st, id_st, _) = rail_down(&mut s, 1, 31, None);
        assert!(rail_move(&mut s, c_st, &id_st, 0.5).control_admitted);
        s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Desk".into() } }).unwrap();
        assert!(s.has_pending_brush_op());

        let deferred_up = rail_up(&mut s, c_st, &id_st, Some(0.5));
        assert!(deferred_up.control_admitted);
        assert_eq!(s.state.phone.slider, Some((ToolbarControl::BrushStrengthSlider, 1.0, ctx0)));

        let op = s.state.requests.iter().rev().find_map(|r| match &r.kind {
            HostRequestKind::Workspace { command: crate::WorkspaceCommand::BrushLibraryOp { op } } => Some(op.clone()),
            _ => None,
        }).expect("pending brush op");
        let loc = s.localization().clone();
        let receipt = op.apply(&mut s.tools.snapshot(), &mut s.state.tool_slots.clone(), &loc).unwrap();
        s.apply_accepted_brush_op(None, None, receipt).unwrap();
        assert_eq!(s.state.phone.slider, Some((ToolbarControl::BrushSizeSlider, 8.0, ctx0)));
        assert!(rail_up(&mut s, c_sz, &id_sz, Some(30.0)).control_admitted);
        assert_eq!(s.state.phone.slider, None);
    }

    {
        let mut s = setup();
        let ctx0 = s.state.toolbar_context();
        let (c_sz, _, _) = rail_down(&mut s, 0, 40, None);
        let (c_st, _, _) = rail_down(&mut s, 1, 41, None);
        s.set_viewport_rotated([844.0, 390.0], [844, 390], 1).unwrap();
        assert_eq!(s.state.phone.slider, Some((ToolbarControl::BrushStrengthSlider, 1.0, ctx0)));
        assert!(s.dispatch(ControlInput::cancel(c_st)).unwrap().control_admitted);
        assert_eq!(s.state.phone.slider, Some((ToolbarControl::BrushSizeSlider, 8.0, ctx0)));
        assert!(!s.dispatch(ControlInput::cancel(c_st)).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::cancel(c_sz)).unwrap().control_admitted);
        assert_eq!(s.state.phone.slider, None);
        assert!(!s.dispatch(ControlInput::cancel(c_sz)).unwrap().control_admitted);

        let (c_sz2, _, _) = rail_down(&mut s, 0, 42, None);
        let (c_st2, _, _) = rail_down(&mut s, 1, 43, None);
        assert_eq!(s.controls.active_settings.len(), 2);
        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::MaruPen as u32 }).unwrap();
        assert!(s.controls.active_settings.is_empty());
        assert_eq!(s.state.phone.slider, None);
        assert!(!s.dispatch(ControlInput::cancel(c_sz2)).unwrap().control_admitted);
        assert!(!s.dispatch(ControlInput::cancel(c_st2)).unwrap().control_admitted);
    }
}


include!("phone_restore_tests.rs");
