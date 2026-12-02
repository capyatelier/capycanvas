use ctk_scene::{
    ClipId, ClipNode, ClipTree, DisplayList, DrawCmd, EffectId, EffectTree, GlassMode,
    HitTestRegions, Radii, Rect, SceneTransaction, ScrollId, ScrollNode, ScrollTree, ShapeKind,
    Size, SyncedScrollOffset, TextAlign, TransformId, TransformTree,
};

use crate::{
    CaptureAction, CompositorMotionState, EventResponse, HitEntry, HitShape, InputDispatcher,
    MouseButton, OwnedHits, PointerEvent, PointerPhase, PointerSource, ResolvedColors,
    RetainedSubtree, RoutedHit, ScrollController, ScrollHitOffset, ScrollKey, ScrollView,
    SliderController, SliderGroup, SliderHit, SpliceOffsets, SubtreeBuilder, SubtreeCache,
    SubtreeSpliceTarget, SubtreeTransform, ThemeMetrics, rect_bits, slider_thumb_offset,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owner {
    PanelA,
    PanelB,
}

#[test]
fn input_dispatcher_releases_capture_on_cancel_leave_and_popup_open() {
    let mut disp: InputDispatcher<Owner> = InputDispatcher::new();
    let mut cancelled = Vec::new();

    let down_a = PointerEvent {
        source: PointerSource::Touch { id: 1 },
        phase: PointerPhase::Down,
        pos: [20.0, 20.0],
        viewport: [800.0, 600.0],
        now_ns: 1_000_000,
    };
    let r1 = disp.dispatch_pointer::<&str, _, _>(
        down_a,
        |_| Some(Owner::PanelA),
        |owner, ev| {
            assert_eq!(owner, Owner::PanelA);
            assert_eq!(ev.phase, PointerPhase::Down);
            EventResponse {
                consumed: true,
                capture: CaptureAction::Request,
                ..Default::default()
            }
        },
    );
    assert!(r1.consumed);
    assert!(disp.has_capture());
    assert_eq!(disp.captured_owner(), Some(Owner::PanelA));

    let second_touch = PointerEvent {
        source: PointerSource::Touch { id: 2 },
        phase: PointerPhase::Down,
        pos: [200.0, 20.0],
        viewport: [800.0, 600.0],
        now_ns: 2_000_000,
    };
    let r_ignored = disp.dispatch_pointer::<&str, _, _>(
        second_touch,
        |_| Some(Owner::PanelB),
        |_, _| panic!("secondary touch must not steal active touch capture"),
    );
    assert!(!r_ignored.consumed);
    assert_eq!(disp.captured_owner(), Some(Owner::PanelA));

    let cancel_a = PointerEvent {
        source: PointerSource::Touch { id: 1 },
        phase: PointerPhase::Cancel,
        pos: [30.0, 20.0],
        viewport: [800.0, 600.0],
        now_ns: 3_000_000,
    };
    let _ = disp.dispatch_pointer::<&str, _, _>(
        cancel_a,
        |_| None,
        |owner, ev| {
            cancelled.push((owner, ev.phase));
            EventResponse {
                consumed: true,
                ..Default::default()
            }
        },
    );
    assert!(!disp.has_capture());
    assert_eq!(cancelled, vec![(Owner::PanelA, PointerPhase::Cancel)]);

    let down_b = PointerEvent {
        source: PointerSource::Touch { id: 3 },
        phase: PointerPhase::Down,
        pos: [200.0, 20.0],
        viewport: [800.0, 600.0],
        now_ns: 4_000_000,
    };
    let r_b = disp.dispatch_pointer::<&str, _, _>(
        down_b,
        |_| Some(Owner::PanelB),
        |owner, _| {
            assert_eq!(owner, Owner::PanelB);
            EventResponse {
                consumed: true,
                capture: CaptureAction::Request,
                ..Default::default()
            }
        },
    );
    assert!(r_b.consumed);
    assert_eq!(disp.captured_owner(), Some(Owner::PanelB));

    let leave = PointerEvent {
        source: PointerSource::Mouse {
            button: MouseButton::Primary,
        },
        phase: PointerPhase::Leave,
        pos: [0.0, 0.0],
        viewport: [800.0, 600.0],
        now_ns: 5_000_000,
    };
    let _ = disp.dispatch_pointer::<&str, _, _>(
        leave,
        |_| None,
        |owner, ev| {
            cancelled.push((owner, ev.phase));
            EventResponse::default()
        },
    );
    assert!(!disp.has_capture());
    assert_eq!(cancelled.last(), Some(&(Owner::PanelB, PointerPhase::Leave)));

    let down_mouse = PointerEvent {
        source: PointerSource::Mouse {
            button: MouseButton::Primary,
        },
        phase: PointerPhase::Down,
        pos: [20.0, 20.0],
        viewport: [800.0, 600.0],
        now_ns: 6_000_000,
    };
    let _ = disp.dispatch_pointer::<&str, _, _>(
        down_mouse,
        |_| Some(Owner::PanelA),
        |_, _| EventResponse {
            consumed: true,
            capture: CaptureAction::Request,
            ..Default::default()
        },
    );
    assert!(disp.has_capture());
    let _ = disp.on_popup_opened::<&str>(|owner| {
        cancelled.push((owner, PointerPhase::Cancel));
        EventResponse::default()
    });
    assert!(!disp.has_capture());
    assert_eq!(cancelled.last(), Some(&(Owner::PanelA, PointerPhase::Cancel)));
}

#[test]
fn slider_controller_tracks_optimistic_value_and_reconciles_by_seq() {
    let mut ctrl: SliderController<u32> = SliderController::new();
    let track = Rect::new(10.0, 20.0, 200.0, 6.0);
    let tx = TransformId(7);

    let (v0, off0) = ctrl.begin_drag(1, tx, track, false, 0.5, [110.0, 23.0], |f| (f, f));
    assert!((v0 - 0.5).abs() < 1e-4);
    assert!((off0[0] - 100.0).abs() < 1e-3);
    assert!(ctrl.has_active());

    let mv = ctrl
        .move_drag([160.0, 23.0], |_, _, f| (f, f))
        .expect("move updates value");
    assert!((mv.1 - 0.75).abs() < 1e-4);
    assert!((mv.3[0] - 150.0).abs() < 1e-3);

    let up = ctrl
        .end_drag([160.0, 23.0], 5, |_, _, f| (f, f))
        .expect("end drag");
    assert_eq!(up.2, tx);
    assert!(ctrl.has_active());
    assert!(!ctrl.is_dragging());
    assert!(!ctrl.reconcile(4));
    assert!(ctrl.has_active());
    assert!(ctrl.reconcile(5));
    assert!(!ctrl.has_active());

    let _ = ctrl.begin_drag(2, tx, track, false, 0.25, [110.0, 23.0], |f| (f, f));
    let cancelled = ctrl.cancel_drag().expect("cancel drag");
    assert_eq!(cancelled.0, 2);
    assert!((cancelled.1 - 0.25).abs() < 1e-4);
    assert!(!ctrl.has_active());
}

#[test]
fn scroll_controller_arbitrates_tap_vs_drag_and_launches_fling() {
    let mut scroll: ScrollController<&str> = ScrollController::new(ScrollKey(42));
    let tx = TransformId(9);

    let down = scroll.begin_drag(ScrollId(0), Some(tx), 400.0, [50.0, 100.0], 1_000_000, Some("tap"));
    assert!(down.consumed);
    let small = scroll.move_drag([50.0, 98.0], 5_000_000);
    assert!(small.compositor_override.is_none());
    let up = scroll.end_drag(10_000_000);
    assert_eq!(up.messages, vec!["tap"]);
    assert!(up.start_scroll_fling.is_none());

    let _ = scroll.begin_drag(ScrollId(0), Some(tx), 400.0, [50.0, 200.0], 20_000_000, Some("tap"));
    let mv = scroll.move_drag([50.0, 140.0], 36_000_000);
    assert_eq!(mv.compositor_override, Some((tx, [0.0, -60.0])));
    let up_fling = scroll.end_drag(40_000_000);
    assert!(up_fling.messages.is_empty());
    assert!(up_fling.start_scroll_fling.is_some());

    let _ = scroll.begin_drag(ScrollId(0), Some(tx), 400.0, [50.0, 200.0], 50_000_000, None);
    let cancel = scroll.cancel_drag();
    assert_eq!(cancel.clear_compositor_override, Some(tx));
    assert!(!scroll.has_active_drag());
}

#[test]
fn motion_bounds_include_descendant_transforms_for_nested_sliders_and_scrolls() {
    let mut transforms = TransformTree::new();
    let group_tx = transforms.push(Some(TransformId(0)), [0.0, 0.0], [1.0, 1.0]);
    let scroll_tx = transforms.push(Some(group_tx), [0.0, -10.0], [1.0, 1.0]);
    let track = Rect::new(100.0, 100.0, 120.0, 6.0);
    let thumb_tx = transforms.push(
        Some(scroll_tx),
        slider_thumb_offset(track, false, 0.5),
        [1.0, 1.0],
    );
    transforms.resolve();

    let mut list = DisplayList::new(Size::new(800.0, 600.0), 1.0);
    let thumb_r = Rect::new(track.x - 7.0, track.y - 4.0, 14.0, 14.0);
    list.push(DrawCmd::QuadSdf {
        rect: thumb_r,
        radii: Radii::uniform(7.0),
        shape: ShapeKind::Circle,
        fill: [1.0, 1.0, 1.0, 1.0],
        border_color: [0.0, 0.0, 0.0, 1.0],
        border_width: 1.0,
        transform: thumb_tx,
        clip: None,
        effect: EffectId(0),
    });
    let before = list.commands[0].world_bounds(&transforms);

    let mut scene = SceneTransaction {
        display_list: list,
        transforms,
        clips: ClipTree::new(),
        effects: EffectTree::new(),
        scrolls: ScrollTree::new(),
        hit_regions: HitTestRegions::default(),
        dirty_rects: Vec::new(),
        full_redraw: false,
    };

    let mut motion = CompositorMotionState::new();
    motion.set_local_offset(group_tx, [45.0, 25.0]);
    let step = motion.apply_and_step(1_000_000, &mut scene);
    assert!(step.changed);
    let after = scene.display_list.commands[0].world_bounds(&scene.transforms);
    assert!((after.x - (before.x + 45.0)).abs() < 0.01);
    assert!((after.y - (before.y + 25.0)).abs() < 0.01);
    let union_dirty = step
        .dirty_rects
        .iter()
        .copied()
        .fold(Rect::ZERO, Rect::union);
    assert!(union_dirty.contains([before.x + 1.0, before.y + 1.0]));
    assert!(union_dirty.contains([after.x + 1.0, after.y + 1.0]));

    let theme = ThemeMetrics::DEFAULT;
    assert!(theme.shadow_bounds(track, true).width > theme.shadow_bounds(track, false).width);
}

#[test]
fn slider_group_and_scroll_view_handle_pointer_and_cancel_cleanly() {
    let mut group: SliderGroup<u32, (f32, f32)> = SliderGroup::with_filter(|id| *id < 10);
    assert!(group.accepts(&1));
    assert!(!group.accepts(&10));
    let track = Rect::new(20.0, 20.0, 200.0, 8.0);
    let tx = TransformId(7);
    let meta = (0.0_f32, 100.0_f32);
    let mut seq = 1u64;
    let down_ev = PointerEvent {
        source: PointerSource::Mouse { button: MouseButton::Primary },
        phase: PointerPhase::Down,
        pos: [120.0, 24.0],
        viewport: [400.0, 400.0],
        now_ns: 1_000_000,
    };
    let resp = group
        .handle_pointer(
            &down_ev,
            Some(SliderHit { id: &1, transform_id: tx, track, vertical: false, value: 20.0, meta: &meta }),
            || { let s = seq; seq += 1; s },
            |(lo, hi), _, frac| (lo + (hi - lo) * frac, frac),
            |id, phase, v| (*id, phase, v),
        )
        .expect("slider down");
    assert_eq!(resp.capture, CaptureAction::Request);
    assert_eq!(resp.messages, vec![(1, PointerPhase::Down, 50.0)]);
    assert!(group.is_dragging());

    let cancel_ev = PointerEvent { phase: PointerPhase::Cancel, ..down_ev };
    let cancel = group
        .handle_pointer(
            &cancel_ev,
            None,
            || 0,
            |_, v, f| (v, f),
            |id, phase, v| (*id, phase, v),
        )
        .expect("slider cancel");
    assert_eq!(cancel.capture, CaptureAction::Release);
    assert_eq!(cancel.clear_compositor_override, Some(tx));
    assert_eq!(cancel.messages, vec![(1, PointerPhase::Cancel, 20.0)]);
    assert!(!group.has_active());

    let mut scroll: ScrollView<u32> = ScrollView::new(ScrollKey(9));
    let tap_down = scroll.handle_pointer(&down_ev, Some((ScrollId(2), TransformId(8), 200.0)), Some(42));
    assert_eq!(tap_down.capture, CaptureAction::Request);
    let tap_up = scroll.handle_pointer(&PointerEvent { phase: PointerPhase::Up, ..down_ev }, None, None);
    assert_eq!(tap_up.capture, CaptureAction::Release);
    assert_eq!(tap_up.messages, vec![42]);
}

#[derive(Clone, Debug, PartialEq)]
enum ToyHit {
    Button(u32),
    Row { id: u32, rect: Rect },
    ScrollViewport { scroll_id: ScrollId },
}

#[test]
fn owned_hits_push_splice_and_scrolled_queries_route_owners_and_rebase_geometry() {
    let mut hits: OwnedHits<ToyHit, Owner> = OwnedHits::new();
    assert!(hits.is_empty());

    let vp_rect = Rect::new(10.0, 20.0, 120.0, 100.0);
    hits.push(vp_rect, true, None, Owner::PanelA, ToyHit::Button(1));
    hits.push_shaped(
        Rect::new(20.0, 30.0, 40.0, 40.0),
        HitShape::Circle,
        true,
        None,
        Owner::PanelB,
        ToyHit::Button(2),
    );
    assert_eq!(hits.len(), 2);

    let (_, owner, target, _) = hits.hit_test_owned([40.0, 50.0]).expect("circle center");
    assert_eq!(owner, Owner::PanelB);
    assert_eq!(*target, ToyHit::Button(2));

    let (_, corner_owner, corner_target, _) = hits.hit_test_owned([21.0, 31.0]).expect("outside circle hits background");
    assert_eq!(corner_owner, Owner::PanelA);
    assert_eq!(*corner_target, ToyHit::Button(1));

    let entries = vec![
        HitEntry {
            rect: Rect::new(0.0, 0.0, 100.0, 80.0),
            shape: HitShape::Rect,
            blocks_canvas: true,
            scroll_id: None,
            target: ToyHit::ScrollViewport { scroll_id: ScrollId(1) },
        },
        HitEntry {
            rect: Rect::new(5.0, 50.0, 90.0, 20.0),
            shape: HitShape::Rect,
            blocks_canvas: true,
            scroll_id: Some(ScrollId(1)),
            target: ToyHit::Row { id: 9, rect: Rect::new(5.0, 50.0, 90.0, 20.0) },
        },
    ];
    hits.splice_entries(
        &entries,
        &[Owner::PanelA],
        [200.0, 100.0],
        3,
        |t, dx, dy, scroll_base| match t {
            ToyHit::ScrollViewport { scroll_id } => ToyHit::ScrollViewport {
                scroll_id: ScrollId(scroll_id.0 + scroll_base),
            },
            ToyHit::Row { id, rect } => ToyHit::Row {
                id: *id,
                rect: rect.translate(dx, dy),
            },
            ToyHit::Button(id) => ToyHit::Button(*id),
        },
        |_| Owner::PanelB,
    );

    let scroll_offsets = [ScrollHitOffset {
        scroll_id: ScrollId(4),
        viewport_rect: Rect::new(200.0, 100.0, 100.0, 80.0),
        delta_y: -30.0,
    }];
    let (_, row_owner, row_target, row_rect) = hits
        .hit_test_owned_scrolled(
            [220.0, 125.0],
            &scroll_offsets,
            |t| matches!(t, ToyHit::ScrollViewport { .. }),
            |t, dy| match t {
                ToyHit::Row { id, rect } => ToyHit::Row {
                    id: *id,
                    rect: rect.translate(0.0, dy),
                },
                other => other.clone(),
            },
        )
        .expect("scrolled row hit");
    assert_eq!(row_owner, Owner::PanelB);
    assert_eq!(row_rect, Rect::new(205.0, 120.0, 90.0, 20.0));
    assert_eq!(
        row_target,
        ToyHit::Row {
            id: 9,
            rect: Rect::new(205.0, 120.0, 90.0, 20.0),
        }
    );

    let (_, vp_target, vp_hit_rect) = hits
        .hit_test_scrolled(
            [220.0, 155.0],
            &scroll_offsets,
            |t| matches!(t, ToyHit::ScrollViewport { .. }),
            |t, _| t.clone(),
        )
        .expect("scroll viewport stays unshifted");
    assert_eq!(vp_target, ToyHit::ScrollViewport { scroll_id: ScrollId(4) });
    assert_eq!(vp_hit_rect, Rect::new(200.0, 100.0, 100.0, 80.0));

    let matched = hits.hit_test_matching([40.0, 50.0], |_rect, owner, target| match target {
        ToyHit::Button(id) => Some((*owner, *id)),
        _ => None,
    });
    assert_eq!(matched, Some((Owner::PanelB, 2)));

    assert_eq!(
        hits.find_rect(|t| matches!(t, ToyHit::Button(1))),
        Some(vp_rect)
    );
    assert_eq!(
        hits.find_map(|t| match t {
            ToyHit::Row { id, .. } => Some(*id),
            _ => None,
        }),
        Some(9)
    );
    assert_eq!(hits.iter().count(), 4);
    assert_eq!(hits.iter_owned().count(), 4);

    let clipped = hits.to_hit_test_regions_clipped(|t| match t {
        ToyHit::ScrollViewport { scroll_id } => Some(*scroll_id),
        _ => None,
    });
    assert_eq!(clipped.0.len(), 4);

    let routed = RoutedHit {
        owner: Owner::PanelA,
        target: ToyHit::Button(7),
    };
    assert_eq!(routed.owner, Owner::PanelA);

    hits.clear();
    assert!(hits.is_empty());
}

#[test]
fn retained_subtree_cache_stamps_owners_and_splices_with_rebased_clips_scrolls_and_transforms() {
    let mut cache: SubtreeCache<u32, ToyHit, Owner> = SubtreeCache::default();
    let mut build_count = 0usize;
    let root_tx = TransformId(2);
    let child_tx = TransformId(3);
    let base_rect = Rect::new(10.0, 20.0, 120.0, 80.0);
    assert_ne!(rect_bits(base_rect), rect_bits(base_rect.translate(1.0, 0.0)));

    let colors = ResolvedColors {
        dark: true,
        panel_glass: [0.2, 0.2, 0.2, 0.8],
        strip_glass: [0.2, 0.2, 0.2, 0.8],
        source_glass: [0.2, 0.2, 0.2, 0.8],
        chip_glass: [0.2, 0.2, 0.2, 0.8],
        switcher_glass: [0.2, 0.2, 0.2, 0.8],
        selection_glass: [0.3, 0.3, 0.4, 0.8],
        header_selection_glass: [0.3, 0.3, 0.4, 0.8],
        document_tab_glass: [0.2, 0.2, 0.2, 0.8],
        text: [1.0; 4],
        secondary_text: [0.7, 0.7, 0.7, 1.0],
        accent: [0.3, 0.6, 1.0, 1.0],
        accent_fg: [1.0; 4],
        dialog_scrim: [0.0, 0.0, 0.0, 0.5],
        destructive: [0.9, 0.2, 0.2, 1.0],
        destructive_fill: [0.9, 0.2, 0.2, 0.15],
        error: [0.9, 0.2, 0.2, 1.0],
        control_fill: [0.25, 0.25, 0.25, 1.0],
        control_hover: [0.3, 0.3, 0.3, 1.0],
        border: [1.0, 1.0, 1.0, 0.1],
        divider_line: [1.0, 1.0, 1.0, 0.14],
        shadow: [0.0, 0.0, 0.0, 0.24],
        expanded_shadow: [0.0, 0.0, 0.0, 0.34],
        drop_hint_body: [0.3, 0.6, 1.0, 0.16],
        drop_hint_border: [0.3, 0.6, 1.0, 0.72],
    };

    let make_subtree = |rev: u64| -> RetainedSubtree<ToyHit, Owner> {
        let mut builder: SubtreeBuilder<ToyHit, Owner> = SubtreeBuilder::new([800.0, 600.0], 1.0);
        builder.push_root_transform(root_tx);
        builder.transforms.push(SubtreeTransform {
            id: child_tx,
            parent: Some(root_tx),
            translation: [4.0, 6.0],
            scale: [1.0, 1.0],
        });
        builder.push_glass_surface(
            base_rect,
            Radii::uniform(8.0),
            ShapeKind::Squircle,
            [0.2, 0.2, 0.2, 0.8],
            [1.0, 1.0, 1.0, 0.1],
            1.0,
            false,
            GlassMode::StillCanvasBlur,
            true,
            &colors,
            &ThemeMetrics::DEFAULT,
            root_tx,
            EffectId(0),
        );
        let clip0 = builder.clips.push(ClipNode {
            parent: None,
            rect: base_rect,
            radii: Radii::ZERO,
            transform: root_tx,
        });
        let clip1 = builder.clips.push(ClipNode {
            parent: Some(clip0),
            rect: Rect::new(14.0, 24.0, 100.0, 60.0),
            radii: Radii::ZERO,
            transform: child_tx,
        });
        let scroll0 = builder.scrolls.push(ScrollNode {
            offset: SyncedScrollOffset::default(),
            content_size: Size::new(120.0, 300.0),
            viewport_size: Size::new(120.0, 80.0),
            transform: child_tx,
        });
        builder.push_quad(
            Rect::new(15.0, 25.0, 40.0, 20.0),
            Radii::uniform(4.0),
            ShapeKind::Squircle,
            [1.0, 0.0, 0.0, 1.0],
            [0.0; 4],
            0.0,
            child_tx,
            Some(clip1),
            EffectId(0),
        );
        builder.push_icon(
            Rect::new(60.0, 25.0, 16.0, 16.0),
            "brush",
            [1.0; 4],
            child_tx,
            Some(clip0),
            EffectId(0),
        );
        builder.push_text(
            "demo",
            Rect::new(15.0, 50.0, 80.0, 16.0),
            12.0,
            [1.0; 4],
            400.0,
            TextAlign::Start,
            child_tx,
            Some(clip1),
            EffectId(0),
        );
        builder.hits.push(
            Rect::new(15.0, 25.0, 40.0, 20.0),
            true,
            None,
            ToyHit::Button(1),
        );
        builder.stamp_hit_owners(|_| Owner::PanelA);
        builder.hits.push(
            Rect::new(15.0, 50.0, 80.0, 20.0),
            true,
            Some(scroll0),
            ToyHit::Row {
                id: 5,
                rect: Rect::new(15.0, 50.0, 80.0, 20.0),
            },
        );
        builder.finish(rev, Some(root_tx), base_rect, false, |_| Owner::PanelB)
    };

    let rev1 = cache
        .ensure_built(10, false, |rev| {
            build_count += 1;
            make_subtree(rev)
        })
        .revision;
    assert_eq!(rev1, 1);
    assert_eq!(build_count, 1);

    let rev_cached = cache
        .ensure_built(10, false, |rev| {
            build_count += 1;
            make_subtree(rev)
        })
        .revision;
    assert_eq!(rev_cached, 1);
    assert_eq!(build_count, 1);

    cache.subtree.mark_dirty();
    let rev_dirty = cache
        .ensure_built(10, false, |rev| {
            build_count += 1;
            make_subtree(rev)
        })
        .revision;
    assert_eq!(rev_dirty, 2);
    assert_eq!(build_count, 2);

    let subtree = cache.ensure_built(11, false, |rev| {
        build_count += 1;
        make_subtree(rev)
    });
    assert_eq!(subtree.revision, 3);
    assert_eq!(build_count, 3);

    let mut transforms = TransformTree::new();
    let mut clips = ClipTree::new();
    let _pre_clip = clips.push(ClipNode {
        parent: None,
        rect: Rect::new(0.0, 0.0, 800.0, 600.0),
        radii: Radii::ZERO,
        transform: TransformId(0),
    });
    let mut scrolls = ScrollTree::new();
    let _pre_scroll = scrolls.push(ScrollNode {
        offset: SyncedScrollOffset::default(),
        content_size: Size::new(100.0, 200.0),
        viewport_size: Size::new(100.0, 100.0),
        transform: TransformId(0),
    });
    let mut list = DisplayList::new(Size::new(800.0, 600.0), 1.0);
    let mut hits: OwnedHits<ToyHit, Owner> = OwnedHits::new();
    let mut still_backdrops = Vec::new();

    let mut target = SubtreeSpliceTarget {
        transforms: &mut transforms,
        clips: &mut clips,
        scrolls: &mut scrolls,
        list: &mut list,
        hits: &mut hits,
        still_backdrops: &mut still_backdrops,
    };
    let offsets = subtree.splice_into(
        [100.0, 50.0],
        &mut target,
        |t, dx, dy, scroll_base| match t {
            ToyHit::Row { id, rect } => ToyHit::Row {
                id: *id,
                rect: rect.translate(dx, dy),
            },
            ToyHit::ScrollViewport { scroll_id } => ToyHit::ScrollViewport {
                scroll_id: ScrollId(scroll_id.0 + scroll_base),
            },
            ToyHit::Button(id) => ToyHit::Button(*id),
        },
        |_| Owner::PanelB,
    );
    assert_eq!(
        offsets,
        SpliceOffsets {
            clip_base: 1,
            scroll_base: 1,
        }
    );

    assert_eq!(transforms.get(root_tx).unwrap().translation, [100.0, 50.0]);
    assert_eq!(transforms.get(child_tx).unwrap().translation, [4.0, 6.0]);
    assert_eq!(clips.get(ClipId(2)).unwrap().parent, Some(ClipId(1)));
    assert_eq!(scrolls.len(), 2);
    assert_eq!(still_backdrops.len(), 1);
    assert_eq!(still_backdrops[0].rect, base_rect.translate(100.0, 50.0));

    let rebased_clips: Vec<Option<ClipId>> = list
        .commands
        .iter()
        .map(|cmd| match cmd {
            DrawCmd::QuadSdf { clip, .. }
            | DrawCmd::ShadowSdf { clip, .. }
            | DrawCmd::GlassPanel { clip, .. }
            | DrawCmd::Icon { clip, .. } => *clip,
            DrawCmd::TextRun(run) => run.clip,
            _ => None,
        })
        .collect();
    assert_eq!(
        rebased_clips,
        vec![None, None, Some(ClipId(2)), Some(ClipId(1)), Some(ClipId(2))]
    );

    let (_, btn_owner, btn_target, btn_rect) = hits
        .hit_test_owned([125.0, 80.0])
        .expect("translated button hit");
    assert_eq!(btn_owner, Owner::PanelA);
    assert_eq!(*btn_target, ToyHit::Button(1));
    assert_eq!(btn_rect, Rect::new(115.0, 75.0, 40.0, 20.0));

    let scroll_offsets = [ScrollHitOffset {
        scroll_id: ScrollId(1),
        viewport_rect: Rect::new(100.0, 50.0, 160.0, 120.0),
        delta_y: -15.0,
    }];
    let (_, row_owner, row_target, row_rect) = hits
        .hit_test_owned_scrolled(
            [130.0, 90.0],
            &scroll_offsets,
            |_| false,
            |t, dy| match t {
                ToyHit::Row { id, rect } => ToyHit::Row {
                    id: *id,
                    rect: rect.translate(0.0, dy),
                },
                other => other.clone(),
            },
        )
        .expect("rebased scroll hit");
    assert_eq!(row_owner, Owner::PanelB);
    assert_eq!(row_rect, Rect::new(115.0, 85.0, 80.0, 20.0));
    assert_eq!(
        row_target,
        ToyHit::Row {
            id: 5,
            rect: Rect::new(115.0, 85.0, 80.0, 20.0),
        }
    );
}

struct ToyRegion {
    parent: accesskit::NodeId,
    node_id: accesskit::NodeId,
    label: &'static str,
    focus_priority: Option<crate::FocusPriority>,
    calls: usize,
}

impl crate::Region<Rect, usize, &'static str> for ToyRegion {
    fn emit(&self, bounds: &Rect, tree: &mut crate::TreeBuilder) {
        tree.push_child(self.parent, self.node_id, crate::a11y::labeled_button(self.label, self.label, *bounds));
        if let Some(p) = self.focus_priority {
            tree.request_focus(p, self.node_id);
        }
    }

    fn action(&mut self, counter: &mut usize, req: &accesskit::ActionRequest) -> Option<&'static str> {
        self.calls += 1;
        if req.action == accesskit::Action::Click && req.target_node == self.node_id {
            *counter += 1;
            Some(self.label)
        } else {
            None
        }
    }
}

#[test]
fn a11y_tree_builder_assembles_parents_focus_and_routes_by_owner() {
    let (root_id, container_id, fallback_id) = (accesskit::NodeId(1), accesskit::NodeId(2), accesskit::NodeId(3));
    let (id0, id1, id2) = (accesskit::NodeId(10), accesskit::NodeId(20), accesskit::NodeId(30));
    let mut r0 = ToyRegion { parent: container_id, node_id: id0, label: "first", focus_priority: Some(crate::FocusPriority::SEARCH), calls: 0 };
    let mut r1 = ToyRegion { parent: container_id, node_id: id1, label: "second", focus_priority: Some(crate::FocusPriority::MODAL), calls: 0 };
    let mut r2 = ToyRegion { parent: root_id, node_id: id2, label: "third", focus_priority: Some(crate::FocusPriority::MODAL), calls: 0 };

    let bounds = Rect::new(10.0, 20.0, 100.0, 30.0);
    let mut builder = crate::TreeBuilder::new(root_id, fallback_id)
        .with_toolkit("ToyApp", "1.0")
        .with_requested_focus(Some(id0));
    let mut container = accesskit::Node::new(accesskit::Role::Group);
    container.set_children(vec![fallback_id]);
    builder.push_node(fallback_id, accesskit::Node::new(accesskit::Role::Pane));
    builder.push_child(root_id, container_id, container);
    {
        let regions: [&mut dyn crate::Region<Rect, usize, &'static str>; 3] = [&mut r0, &mut r1, &mut r2];
        builder.emit_regions(&regions, &bounds);
    }
    assert!(!builder.push_node(id0, accesskit::Node::new(accesskit::Role::Button)));
    assert_eq!(builder.node(id0).and_then(|n| n.label()), Some("first"));

    let built = builder.finish(accesskit::Node::new(accesskit::Role::Window));
    assert_eq!(built.update.focus, id2);
    assert_eq!((built.owners.owner_of(id0), built.owners.owner_of(id1), built.owners.owner_of(id2), built.owners.owner_of(root_id)), (Some(0), Some(1), Some(2), None));
    let nodes: std::collections::HashMap<_, _> = built.update.nodes.into_iter().collect();
    assert_eq!(nodes[&root_id].children(), &[container_id, id2]);
    assert_eq!(nodes[&container_id].children(), &[fallback_id, id0, id1]);

    let mut handled = 0usize;
    let click = accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: id1, data: None };
    let inc = accesskit::ActionRequest { action: accesskit::Action::Increment, ..click.clone() };
    let mut regions: [&mut dyn crate::Region<Rect, usize, &'static str>; 3] = [&mut r0, &mut r1, &mut r2];
    assert_eq!(built.owners.route_action(&mut regions, &mut handled, &click), Some("second"));
    assert_eq!(built.owners.route_action(&mut regions, &mut handled, &inc), None);
    drop(regions);
    assert_eq!((handled, r0.calls, r1.calls, r2.calls), (1, 0, 2, 0));

    let mut regions: [&mut dyn crate::Region<Rect, usize, &'static str>; 3] = [&mut r0, &mut r1, &mut r2];
    assert_eq!(crate::NodeOwners::default().route_action(&mut regions, &mut handled, &click), Some("second"));
    drop(regions);
    assert_eq!((handled, r0.calls, r1.calls, r2.calls), (2, 1, 3, 0));

    let mut b_present = crate::TreeBuilder::new(root_id, fallback_id).with_requested_focus(Some(id0));
    b_present.push_child(root_id, id0, accesskit::Node::new(accesskit::Role::Button));
    assert_eq!(b_present.finish(accesskit::Node::new(accesskit::Role::Window)).update.focus, id0);

    let mut b_missing = crate::TreeBuilder::new(root_id, fallback_id).with_requested_focus(Some(accesskit::NodeId(99)));
    b_missing.push_child(root_id, fallback_id, accesskit::Node::new(accesskit::Role::Pane));
    assert_eq!(b_missing.finish(accesskit::Node::new(accesskit::Role::Window)).update.focus, fallback_id);
}

#[test]
fn placement_places_flips_aligns_and_clamps_within_viewport() {
    let vp = Rect::new(0.0, 0.0, 1600.0, 1000.0);
    let below = crate::place_anchored(crate::PlacementRequest::new(
        Rect::new(100.0, 40.0, 80.0, 28.0),
        Size::new(200.0, 150.0),
        vp,
    ));
    assert_eq!(below.side, crate::PlacementSide::Bottom);
    assert!(!below.flipped);
    assert_eq!(below.rect, Rect::new(100.0, 68.0, 200.0, 150.0));

    let flipped_up = crate::place_anchored(crate::PlacementRequest::new(
        Rect::new(1500.0, 920.0, 80.0, 28.0),
        Size::new(200.0, 150.0),
        vp,
    ));
    assert_eq!(flipped_up.side, crate::PlacementSide::Top);
    assert!(flipped_up.flipped);
    assert_eq!(flipped_up.rect, Rect::new(1400.0, 770.0, 200.0, 150.0));

    let flipped_left = crate::place_anchored(
        crate::PlacementRequest::new(
            Rect::new(1450.0, 200.0, 40.0, 60.0),
            Size::new(200.0, 100.0),
            vp,
        )
        .with_side(crate::PlacementSide::Right)
        .with_align(crate::PlacementAlign::Center)
        .with_gap(8.0),
    );
    assert_eq!(flipped_left.side, crate::PlacementSide::Left);
    assert!(flipped_left.flipped);
    assert_eq!(flipped_left.rect, Rect::new(1242.0, 180.0, 200.0, 100.0));

    let clamped_no_flip = crate::place_anchored(
        crate::PlacementRequest::new(
            Rect::new(50.0, 50.0, 40.0, 40.0),
            Size::new(120.0, 200.0),
            Rect::new(0.0, 0.0, 220.0, 180.0),
        )
        .with_align(crate::PlacementAlign::End),
    );
    assert_eq!(clamped_no_flip.side, crate::PlacementSide::Bottom);
    assert!(!clamped_no_flip.flipped);
    assert_eq!(clamped_no_flip.rect, Rect::new(0.0, 0.0, 120.0, 200.0));

    let unclamped = crate::place_anchored(
        crate::PlacementRequest::new(
            Rect::new(1550.0, 40.0, 40.0, 20.0),
            Size::new(200.0, 100.0),
            vp,
        )
        .with_flip(false)
        .with_clamp(false),
    );
    assert_eq!(unclamped.rect, Rect::new(1550.0, 60.0, 200.0, 100.0));

    let popup: crate::PopupModel<&str, ()> = crate::PopupModel::tooltip(
        1,
        "Brush Tip".into(),
        Rect::new(1580.0, 985.0, 0.0, 0.0),
        &crate::PopupStyle::default(),
        0,
    );
    assert_eq!(popup.anchor_rect, Rect::new(1580.0, 985.0, 1.0, 1.0));
    let placed = popup.placement(vp);
    assert_eq!(placed.side, crate::PlacementSide::Top);
    assert!(placed.flipped);
    assert!(placed.rect.max_x() <= vp.max_x() && placed.rect.y >= 0.0);
    assert_eq!(popup.placed_rect(vp), placed.rect);
}
