use crate::damage::MAX_DAMAGE_HISTORY;
use crate::{
    ClipNode, ClipTree, Color, CornerCurve, CustomNodeId, DamageTracker, DisplayList, DrawCmd, Edges, EffectId,
    EffectTree, HitRegionBuilder, NodeId, OptimisticContact, PixelRect, Radii, Rect, ScrollNode,
    ScrollTree, ShapeKind, Size, SyncedScrollOffset, TransformId, TransformTree,
};

#[test]
fn damage_ring_ages_alignment_disjoint_merge_and_bailout() {
    let viewport = [1000, 1000];
    let mut tracker = DamageTracker::new();

    let (rects, full) = tracker.redraw_damage(&[PixelRect::new(5, 5, 10, 10)], 0, viewport);
    assert!(full);
    assert_eq!(rects, vec![PixelRect::full(viewport)]);

    let frame1 = PixelRect::new(10, 12, 20, 20);
    let (rects, full) = tracker.redraw_damage(&[frame1], 1, viewport);
    assert!(!full);
    assert_eq!(rects, vec![PixelRect::new(0, 0, 32, 32)]);
    tracker.push_frame(&[frame1], 1, viewport);

    let frame2 = PixelRect::new(200, 200, 30, 30);
    let (rects, full) = tracker.redraw_damage(&[frame2], 2, viewport);
    assert!(!full);
    assert_eq!(rects.len(), 2);
    assert!(rects.contains(&PixelRect::new(0, 0, 32, 32)));
    assert!(rects.contains(&PixelRect::new(192, 192, 48, 48)));
    tracker.push_frame(&[frame2], 2, viewport);

    let frame3 = PixelRect::new(215, 215, 30, 30);
    let (rects, full) = tracker.redraw_damage(&[frame3], 3, viewport);
    assert!(!full);
    assert_eq!(rects.len(), 2);
    assert!(rects.contains(&PixelRect::new(0, 0, 32, 32)));
    assert!(rects.contains(&PixelRect::new(192, 192, 64, 64)));

    let (rects, full) = tracker.redraw_damage(&[frame3], 4, viewport);
    assert!(full);
    assert_eq!(rects, vec![PixelRect::full(viewport)]);

    let huge = PixelRect::new(0, 0, 850, 850);
    let (rects, full) = tracker.redraw_damage(&[huge], 1, viewport);
    assert!(full);
    assert_eq!(rects, vec![PixelRect::full(viewport)]);

    for i in 0..(MAX_DAMAGE_HISTORY + 4) {
        tracker.push_frame(&[PixelRect::new(i as u32 * 16, 0, 16, 16)], 1, viewport);
    }
    assert_eq!(tracker.history_len(), MAX_DAMAGE_HISTORY);
    let (_, full) = tracker.redraw_damage(&[], (MAX_DAMAGE_HISTORY + 2) as u32, viewport);
    assert!(full);
}

#[test]
fn a_frame_drawn_into_a_buffer_of_unknown_content_is_full_damage_for_the_older_buffers() {
    let viewport = [1080, 2190];
    let mut tracker = DamageTracker::new();
    let menu = PixelRect::new(16, 1000, 400, 200);
    tracker.clear();
    tracker.push_frame(&[menu], 0, viewport);
    tracker.push_frame(&[menu], 4, viewport);
    tracker.push_frame(&[menu], 4, viewport);
    let (rects, full) = tracker.redraw_damage(&[menu], 4, viewport);
    assert!(full, "the fourth swapchain buffer still holds a frame from before the window was hidden: {rects:?}");
}

#[test]
fn property_trees_update_without_rebuilding_display_list() {
    let mut transforms = TransformTree::new();
    let panel_tx = transforms.push(Some(TransformId::ROOT), [100.0, 50.0], [1.0, 1.0]);
    let content_tx = transforms.push(Some(panel_tx), [0.0, 0.0], [1.0, 1.0]);
    transforms.resolve();

    let mut effects = EffectTree::new();
    let group_fx = effects.push(Some(EffectId::ROOT), 0.8);
    let child_fx = effects.push(Some(group_fx), 0.5);
    effects.resolve();
    assert!((effects.effective_opacity(child_fx) - 0.4).abs() < 1e-6);

    let mut clips = ClipTree::new();
    let clip_id = clips.push(ClipNode {
        parent: None,
        rect: Rect::new(0.0, 0.0, 200.0, 300.0),
        radii: Radii::uniform(18.0),
        shape: ShapeKind::Squircle,
        transform: panel_tx,
    });

    let mut scrolls = ScrollTree::new();
    let scroll_id = scrolls.push(ScrollNode {
        offset: SyncedScrollOffset::default(),
        content_size: Size::new(200.0, 1000.0),
        viewport_size: Size::new(200.0, 300.0),
        transform: content_tx,
    });

    let mut list = DisplayList::new(Size::new(1280.0, 800.0), 1.0);
    list.push(DrawCmd::QuadSdf {
        rect: Rect::new(10.0, 20.0, 180.0, 40.0),
        radii: Radii::uniform(12.0),
        shape: ShapeKind::Squircle,
        fill: Color::WHITE.to_array(),
        border_color: Color::TRANSPARENT.to_array(),
        border_width: 0.0,
        transform: content_tx,
        clip: Some(clip_id),
        effect: child_fx,
    });
    let snapshot = list.clone();

    transforms.set_translation(panel_tx, [240.0, 80.0]);
    scrolls.scroll_by(scroll_id, [0.0, 120.0], &mut transforms);
    effects.set_opacity(group_fx, 0.5);
    effects.resolve();

    assert_eq!(list, snapshot);
    assert_eq!(
        list.commands[0].world_bounds(&transforms),
        Rect::new(250.0, -20.0, 180.0, 40.0)
    );
    let (clip_rect, _) = clips.resolved(clip_id, &transforms).unwrap();
    assert_eq!(clip_rect, Rect::new(240.0, 80.0, 200.0, 300.0));
    assert!((effects.effective_opacity(child_fx) - 0.25).abs() < 1e-6);
}

#[test]
fn synced_scroll_offset_reconciles_without_snapback() {
    let mut offset = SyncedScrollOffset::new([0.0, 0.0]);

    assert_eq!(offset.apply_compositor_delta([0.0, 60.0]), [0.0, 60.0]);
    let sent = offset.pull_delta_for_main();
    assert_eq!(sent, [0.0, 60.0]);
    assert_eq!(offset.pending_delta, [0.0, 60.0]);
    assert_eq!(offset.active_delta, [0.0, 0.0]);

    assert_eq!(offset.apply_compositor_delta([0.0, 25.0]), [0.0, 85.0]);
    assert_eq!(offset.active_delta, [0.0, 25.0]);

    offset.reconcile_main_ack([0.0, 60.0]);
    assert_eq!(offset.base, [0.0, 60.0]);
    assert_eq!(offset.pending_delta, [0.0, 0.0]);
    assert_eq!(offset.active_delta, [0.0, 25.0]);
    assert_eq!(offset.current(), [0.0, 85.0]);

    assert_eq!(offset.apply_compositor_delta([0.0, -125.0]), [0.0, -40.0], "the scroll view owns the range, so an overdrag shows as given");
}

#[test]
fn optimistic_contact_holds_until_release_seq_acked() {
    let mut hits = HitRegionBuilder::new(CornerCurve::SQUIRCLE);
    let widget_id = hits.push(Rect::new(0.0, 0.0, 80.0, 30.0), true, None);
    let mut contact = OptimisticContact::begin(widget_id, 1, [12.0, 34.0], 0.25);
    contact.update(0.75);
    assert!(!contact.reconcile(0));
    assert!(!contact.reconcile(100));

    contact.release(42);
    assert!(!contact.reconcile(41));
    assert_eq!(contact.optimistic_value, 0.75);
    assert!(contact.reconcile(42));
    assert!(contact.reconcile(43));
}

#[test]
fn hit_test_regions_returns_topmost_and_opaque_regions() {
    let mut scrolls = ScrollTree::new();
    let scroll_id = scrolls.push(ScrollNode {
        offset: SyncedScrollOffset::default(),
        content_size: Size::new(300.0, 800.0),
        viewport_size: Size::new(300.0, 400.0),
        transform: TransformId::ROOT,
    });
    let mut builder = HitRegionBuilder::new(CornerCurve::SQUIRCLE);
    let id1 = builder.push(Rect::new(0.0, 0.0, 300.0, 400.0), true, Some(scroll_id));
    let id2 = builder.push(Rect::new(20.0, 20.0, 100.0, 40.0), true, None);
    let id3 = builder.push(Rect::new(500.0, 500.0, 80.0, 80.0), false, None);
    assert_eq!(builder.index_of(id1), Some(0));
    assert_eq!(builder.index_of(id2), Some(1));
    assert_eq!(builder.index_of(id3), Some(2));
    assert_eq!(builder.index_of(NodeId::ROOT), None);
    let regions = builder.build();

    assert_eq!(regions.hit_test([50.0, 30.0]).map(|r| r.id), Some(id2));
    assert_eq!(regions.hit_test([250.0, 300.0]).map(|r| r.id), Some(id1));
    assert_eq!(regions.hit_test([400.0, 400.0]), None);
    assert!(regions.opaque_at([50.0, 30.0]));
    assert!(!regions.opaque_at([400.0, 400.0]));
    assert!(!regions.opaque_at([520.0, 520.0]));
}

#[test]
fn tree_issued_ids_roots_splicing_and_custom_node_allocation() {
    let mut transforms = TransformTree::new();
    let child_tx = transforms.push(Some(TransformId::ROOT), [10.0, 20.0], [1.0, 1.0]);
    assert_ne!(child_tx, TransformId::ROOT);
    transforms.set_node(child_tx, Some(TransformId::ROOT), [30.0, 40.0], [2.0, 2.0]);
    transforms.resolve();
    assert_eq!(transforms.world_offset(child_tx), [30.0, 40.0]);
    assert_eq!(transforms.world_scale(child_tx), [2.0, 2.0]);

    let mut effects = EffectTree::new();
    let child_fx = effects.push(Some(EffectId::ROOT), 0.5);
    assert_ne!(child_fx, EffectId::ROOT);

    let mut sub_clips = ClipTree::new();
    let c0 = sub_clips.push(ClipNode {
        parent: None,
        rect: Rect::new(0.0, 0.0, 100.0, 100.0),
        radii: Radii::ZERO,
        shape: ShapeKind::Squircle,
        transform: TransformId::ROOT,
    });
    let c1 = sub_clips.push(ClipNode {
        parent: Some(c0),
        rect: Rect::new(10.0, 10.0, 50.0, 50.0),
        radii: Radii::ZERO,
        shape: ShapeKind::Squircle,
        transform: TransformId::ROOT,
    });
    let mut dst_clips = ClipTree::new();
    let base_clip = dst_clips.push(ClipNode {
        parent: None,
        rect: Rect::new(0.0, 0.0, 200.0, 200.0),
        radii: Radii::ZERO,
        shape: ShapeKind::Squircle,
        transform: TransformId::ROOT,
    });
    let clip_offset = dst_clips.splice(sub_clips.nodes());
    assert!(!clip_offset.is_zero());
    let rebased_c0 = clip_offset.rebase(c0);
    let rebased_c1 = clip_offset.rebase(c1);
    assert_ne!(rebased_c0, base_clip);
    assert_eq!(dst_clips.get(rebased_c1).unwrap().parent, Some(rebased_c0));
    assert_eq!(dst_clips.ids().collect::<Vec<_>>(), vec![base_clip, rebased_c0, rebased_c1]);

    let mut sub_scrolls = ScrollTree::new();
    let s0 = sub_scrolls.push(ScrollNode {
        offset: SyncedScrollOffset::default(),
        content_size: Size::new(100.0, 400.0),
        viewport_size: Size::new(100.0, 100.0),
        transform: child_tx,
    });
    let mut dst_scrolls = ScrollTree::new();
    let base_scroll = dst_scrolls.push(ScrollNode {
        offset: SyncedScrollOffset::default(),
        content_size: Size::new(100.0, 200.0),
        viewport_size: Size::new(100.0, 100.0),
        transform: TransformId::ROOT,
    });
    let scroll_offset = dst_scrolls.splice(sub_scrolls.nodes());
    assert!(!scroll_offset.is_zero());
    let rebased_s0 = scroll_offset.rebase(s0);
    assert_ne!(rebased_s0, base_scroll);
    assert_eq!(dst_scrolls.get(rebased_s0).unwrap().transform, child_tx);

    let a = CustomNodeId::allocate();
    let b = CustomNodeId::allocate();
    assert_ne!(a, b);
}

#[test]
fn geometry_ops_and_radii_clamping() {
    let a = Rect::new(10.0, 20.0, 100.0, 50.0);
    let b = Rect::new(50.0, 40.0, 100.0, 50.0);
    assert_eq!(a.intersect(b), Rect::new(50.0, 40.0, 60.0, 30.0));
    assert_eq!(a.union(b), Rect::new(10.0, 20.0, 140.0, 70.0));
    assert_eq!(a.inset(Edges::all(5.0)), Rect::new(15.0, 25.0, 90.0, 40.0));
    assert_eq!(a.scale(2.0), Rect::new(20.0, 40.0, 200.0, 100.0));

    let r = Radii::uniform(40.0).clamped(50.0, 40.0);
    assert_eq!(r, Radii::uniform(20.0));

    let p = PixelRect::new(1, 17, 16, 16).align_16([100, 100]);
    assert_eq!(p, PixelRect::new(0, 16, 32, 32));
}

#[test]
fn scene_copy_shares_immutable_display_list_and_resolves_out_of_order_trees() {
    use std::sync::Arc;
    use crate::SceneTransaction;

    let mut base = SceneTransaction::empty(Size::new(800.0, 600.0), 1.0);
    let child_tx = base.transforms.push(None, [10.0, 20.0], [2.0, 2.0]);
    let parent_tx = base.transforms.push(Some(TransformId::ROOT), [100.0, 50.0], [0.5, 0.5]);
    base.transforms.set_node(child_tx, Some(parent_tx), [10.0, 20.0], [2.0, 2.0]);
    base.transforms.resolve();
    assert_eq!(base.transforms.world_offset(child_tx), [105.0, 60.0]);
    assert_eq!(base.transforms.world_scale(child_tx), [1.0, 1.0]);

    let child_fx = base.effects.push(None, 0.5);
    let parent_fx = base.effects.push(Some(EffectId::ROOT), 0.4);
    base.effects.set_opacity(parent_fx, 0.4);
    base.effects.resolve();
    assert!((base.effects.effective_opacity(child_fx) - 0.5).abs() < 1e-6);

    Arc::make_mut(&mut base.display_list).push(DrawCmd::QuadSdf {
        rect: Rect::new(0.0, 0.0, 50.0, 20.0),
        radii: Radii::ZERO,
        shape: ShapeKind::Squircle,
        fill: Color::WHITE.to_array(),
        border_color: Color::TRANSPARENT.to_array(),
        border_width: 0.0,
        transform: child_tx,
        clip: None,
        effect: child_fx,
    });

    let mut working = base.clone();
    assert!(Arc::ptr_eq(&base.display_list, &working.display_list));
    working.transforms.set_translation(parent_tx, [200.0, 100.0]);
    working.transforms.resolve();
    assert_eq!(working.transforms.world_offset(child_tx), [205.0, 110.0]);
    assert_eq!(base.transforms.world_offset(child_tx), [105.0, 60.0]);

    working.copy_from(&base);
    assert!(Arc::ptr_eq(&base.display_list, &working.display_list));
    assert_eq!(working.transforms.world_offset(child_tx), [105.0, 60.0]);
}

#[test]
fn clip_tree_mutations_allocator_and_damage_diff() {
    use crate::ClipIdAllocator;

    let mut alloc = ClipIdAllocator::new();
    let c0 = alloc.alloc();
    let c1 = alloc.alloc();
    assert_eq!(alloc.slot_count(), 2);

    let mut clips = ClipTree::new();
    alloc.seed_tree(&mut clips);
    assert_eq!(clips.len(), 2);

    clips.set_node(
        c0,
        ClipNode {
            parent: None,
            rect: Rect::new(10.0, 20.0, 100.0, 80.0),
            radii: Radii::uniform(8.0),
            shape: ShapeKind::Squircle,
            transform: TransformId::ROOT,
        },
    );
    clips.set_bounds(c1, Rect::new(200.0, 40.0, 60.0, 60.0), Radii::uniform(4.0));

    let transforms = TransformTree::new();
    let viewport = [400, 400];
    let mut tracker = DamageTracker::new();
    let mut dirty = Vec::new();

    assert!(!tracker.diff_clips(&clips, &transforms, 1.0, viewport, &mut dirty));
    assert!(dirty.is_empty());

    assert!(!tracker.diff_clips(&clips, &transforms, 1.0, viewport, &mut dirty));
    assert!(dirty.is_empty());

    clips.set_bounds(c0, Rect::new(10.0, 20.0, 140.0, 120.0), Radii::uniform(12.0));
    assert!(tracker.diff_clips(&clips, &transforms, 1.0, viewport, &mut dirty));
    assert_eq!(dirty.len(), 1);
    assert!(dirty[0].x <= 8 && dirty[0].max_x() >= 152 && dirty[0].max_y() >= 142);

    dirty.clear();
    clips.set_radii(c1, Radii::uniform(16.0));
    assert!(tracker.diff_clips(&clips, &transforms, 1.0, viewport, &mut dirty));
    assert_eq!(dirty.len(), 1);
    assert!(dirty[0].x <= 198 && dirty[0].max_x() >= 262);

    let mut cloned = ClipTree::new();
    cloned.copy_from(&clips);
    assert_eq!(cloned, clips);

    dirty.clear();
    assert!(!tracker.diff_clips(&cloned, &transforms, 1.0, viewport, &mut dirty));
    assert!(dirty.is_empty());
}

#[test]
fn custom_params_round_trip_type_safety_and_equality() {
    use crate::{CustomParamData, CustomParams, ParamReader, ParamWriter};

    #[derive(Clone, Copy, Debug, PartialEq)]
    struct KnobParams {
        angle: f32,
        segments: u32,
        mode: u8,
    }

    impl CustomParamData for KnobParams {
        fn encode_params(&self, dst: &mut [u8]) -> usize {
            let mut w = ParamWriter::new(dst);
            w.write_f32(self.angle);
            w.write_u32(self.segments);
            w.write_u8(self.mode);
            w.finish()
        }

        fn decode_params(src: &[u8]) -> Option<Self> {
            let mut r = ParamReader::new(src);
            Some(Self {
                angle: r.read_f32()?,
                segments: r.read_u32()?,
                mode: r.read_u8()?,
            })
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    struct OtherParams(f32);

    impl CustomParamData for OtherParams {
        fn encode_params(&self, dst: &mut [u8]) -> usize {
            let mut w = ParamWriter::new(dst);
            w.write_f32(self.0);
            w.finish()
        }

        fn decode_params(src: &[u8]) -> Option<Self> {
            Some(Self(ParamReader::new(src).read_f32()?))
        }
    }

    assert!(CustomParams::EMPTY.is_empty());
    assert_eq!(CustomParams::EMPTY.decode::<KnobParams>(), None);

    let val = KnobParams {
        angle: 1.75,
        segments: 12,
        mode: 3,
    };
    let a = CustomParams::encode(&val);
    let b = CustomParams::encode(&val);
    assert_eq!(a, b);
    assert_eq!(a.len(), 9);
    assert_eq!(a.decode::<KnobParams>(), Some(val));
    assert_eq!(a.decode::<OtherParams>(), None);
    assert_eq!(a.content_hash(), b.content_hash());
}

#[test]
fn icon_id_interns_and_matches_static_ids() {
    use std::collections::HashSet;
    use crate::IconId;

    let static_id = IconId::from_static("window-minimize");
    let dynamic_name = format!("{}-{}", "window", "minimize");
    let interned_a = IconId::intern(&dynamic_name);
    let interned_b = IconId::intern(&dynamic_name);

    assert_eq!(static_id, interned_a);
    assert_eq!(interned_a, interned_b);
    assert!(std::ptr::eq(
        interned_a.as_str().as_ptr(),
        interned_b.as_str().as_ptr()
    ));

    let mut set = HashSet::new();
    set.insert(static_id);
    assert!(set.contains(&interned_a));

    let unique = IconId::intern("custom-dynamic-brush-42");
    assert_eq!(unique.as_str(), "custom-dynamic-brush-42");
    assert_ne!(unique, static_id);
}

#[test]
fn text_runs_in_view_keep_logical_bounds_and_exclude_hidden_text() {
    use crate::{SceneTransaction, TextRun};
    let mut frame = SceneTransaction::empty(Size::new(100., 100.), 2.);
    let offset = frame.transforms.push(Some(TransformId::ROOT), [10., 20.], [1., 1.]);
    frame.transforms.resolve();
    let clip = frame.clips.push(ClipNode { parent: None, rect: Rect::new(0., 0., 50., 50.),
        radii: Radii::ZERO, shape: ShapeKind::Squircle, transform: TransformId::ROOT });
    let hidden = frame.effects.push(Some(EffectId::ROOT), 0.);
    frame.effects.resolve();
    let list = std::sync::Arc::make_mut(&mut frame.display_list);
    for (name, x, clip, effect) in [
        ("partially clipped", 35., Some(clip), EffectId::ROOT),
        ("fully clipped", 50., Some(clip), EffectId::ROOT),
        ("outside", 100., None, EffectId::ROOT),
        ("transparent", 0., None, hidden),
    ] {
        list.push(DrawCmd::TextRun(TextRun::new(name, Rect::new(x, 0., 20., 16.), 12., [1.; 4], offset, clip, effect)));
    }
    let runs: Vec<_> = frame.text_runs_in_view().map(|(run, rect)| (run.text.as_ref(), rect)).collect();
    assert_eq!(runs, [("partially clipped", Rect::new(45., 20., 20., 16.))]);
}

#[test]
fn text_measure_cache_deduplicates_by_full_style_and_bounds() {
    use crate::{FontFamilyKind, TextMeasureCache, TextMeasureRequest, TextMeasurer, TextStyle};

    struct CountingMeasurer {
        calls: usize,
    }

    impl TextMeasurer for CountingMeasurer {
        fn measure(&mut self, text: &str, font_size: f32, _font_weight: f32, _max_width: Option<f32>) -> Size {
            self.calls += 1;
            Size::new(text.len() as f32 * font_size * 0.5, font_size * 1.2)
        }

        fn measure_styled(&mut self, req: TextMeasureRequest<'_>) -> Size {
            self.calls += 1;
            let fam_scale = match req.style.family {
                FontFamilyKind::SansSerif | FontFamilyKind::Named(_) => 0.5,
                FontFamilyKind::Monospace => 0.6,
                FontFamilyKind::Serif => 0.55,
            };
            let lh = req.style.line_height.unwrap_or(1.2);
            Size::new(
                req.text.len() as f32 * req.style.font_size * fam_scale,
                req.style.font_size * lh,
            )
        }
    }

    let mut measurer = CountingMeasurer { calls: 0 };
    let mut cache = TextMeasureCache::with_capacity(8);

    let sans = TextStyle::new(14.0);
    let req1 = TextMeasureRequest::new("1234", sans);
    let s1 = cache.measure(&mut measurer, req1);
    let s1_again = cache.measure(&mut measurer, req1);
    assert_eq!(s1, s1_again);
    assert_eq!(measurer.calls, 1);

    let mono = sans.with_family(FontFamilyKind::Monospace).with_tabular_nums(true);
    let s2 = cache.measure(&mut measurer, TextMeasureRequest::new("1234", mono));
    assert_ne!(s1, s2);
    assert_eq!(measurer.calls, 2);

    let tall = sans.with_line_height(Some(2.0));
    let s3 = cache.measure(&mut measurer, TextMeasureRequest::new("1234", tall));
    assert!(s3.height > s1.height);
    assert_eq!(measurer.calls, 3);
}

#[test]
fn new_draw_cmd_world_bounds_and_gradient_helpers() {
    use std::sync::Arc;
    use crate::{FillQuad, FillStyle, GradientStop, GradientStops, PolylineVertex, ShadowCutout, StrokeAlign};

    let transforms = TransformTree::new();

    let stops = GradientStops::from_slice(&[
        GradientStop::new(1.0, [0.0, 0.0, 1.0, 1.0]),
        GradientStop::new(0.0, [1.0, 0.0, 0.0, 1.0]),
        GradientStop::new(0.5, [0.0, 1.0, 0.0, 1.0]),
    ]);
    assert_eq!(stops.len(), 3);
    assert_eq!(stops.as_slice()[0].offset, 0.0);
    assert_eq!(stops.as_slice()[1].offset, 0.5);
    assert_eq!(stops.as_slice()[2].offset, 1.0);

    let fill_cmd = DrawCmd::FillQuad(Box::new(FillQuad {
        rect: Rect::new(10.0, 20.0, 100.0, 40.0),
        radii: Radii::uniform(6.0),
        shape: ShapeKind::Squircle,
        fill: FillStyle::linear_angle(0.0, stops),
        border_color: [0.0; 4],
        border_width: 0.0,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    }));
    assert_eq!(fill_cmd.world_bounds(&transforms), Rect::new(10.0, 20.0, 100.0, 40.0));

    let stroke_out = DrawCmd::StrokeQuad {
        rect: Rect::new(20.0, 20.0, 40.0, 40.0),
        radii: Radii::uniform(4.0),
        shape: ShapeKind::Squircle,
        color: [1.0; 4],
        width: 3.0,
        offset: 2.0,
        align: StrokeAlign::Outside,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    };
    assert_eq!(stroke_out.world_bounds(&transforms), Rect::new(15.0, 15.0, 50.0, 50.0));

    let ring = DrawCmd::RingArc {
        center: [50.0, 50.0],
        radius: 20.0,
        thickness: 4.0,
        start_angle: 0.0,
        sweep_angle: std::f32::consts::PI,
        round_caps: true,
        align: StrokeAlign::Outside,
        color: [1.0; 4],
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    };
    assert_eq!(ring.world_bounds(&transforms), Rect::new(26.0, 26.0, 48.0, 48.0));

    let poly = DrawCmd::Polyline {
        vertices: Arc::from([
            PolylineVertex::new([10.0, 20.0], 4.0, [1.0; 4]),
            PolylineVertex::new([110.0, 60.0], 12.0, [1.0; 4]),
        ]),
        closed: false,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    };
    assert_eq!(poly.world_bounds(&transforms), Rect::new(8.0, 18.0, 108.0, 48.0));

    let shadow = DrawCmd::ShadowSdf {
        rect: Rect::new(40.0, 40.0, 50.0, 50.0),
        radii: Radii::uniform(8.0),
        shape: ShapeKind::Squircle,
        color: [0.0, 0.0, 0.0, 0.3],
        offset: [0.0, 0.0],
        blur_radius: 4.0,
        spread: 6.0,
        cutout: Some(ShadowCutout {
            rect: Rect::new(30.0, 40.0, 20.0, 50.0),
            radii: Radii::ZERO,
            shape: ShapeKind::Squircle,
        }),
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    };
    let sb = shadow.world_bounds(&transforms);
    assert_eq!(sb, Rect::new(22.0, 22.0, 86.0, 86.0));
}

#[test]
fn masked_hit_region_excludes_the_circle_at_its_translated_rect() {
    let rect = Rect::new(20., 30., 100., 100.);
    let mut builder = HitRegionBuilder::new(CornerCurve::SQUIRCLE);
    let id = builder.push(rect, true, None);
    builder.set_mask(id, crate::HitMask::OutsideCircle { center: [100., 100.], radius: 80. });
    let regions = builder.build();
    assert_eq!(regions.hit_test([24., 34.]).map(|r| r.id), Some(id));
    assert_eq!(regions.hit_test([116., 126.]), None);
    assert_eq!(regions.hit_test([19., 34.]), None);
    let region = regions.hit_test([24., 34.]).unwrap();
    assert!(region.contains_at(rect.translate(50., -20.), [74., 14.], crate::CornerCurve::SQUIRCLE));
    assert!(!region.contains_at(rect.translate(50., -20.), [166., 106.], crate::CornerCurve::SQUIRCLE));
}

#[test]
fn hit_regions_respect_circle_and_squircle_shapes_and_signed_radii() {
    use crate::{CursorIcon, GlassMode};

    let mut builder = HitRegionBuilder::new(CornerCurve::SQUIRCLE);
    let circle_id = builder.push_shaped(
        Rect::new(0.0, 0.0, 100.0, 100.0),
        ShapeKind::Circle,
        Radii::ZERO,
        true,
        None,
    );
    let rounded_id = builder.push_shaped(
        Rect::new(200.0, 0.0, 100.0, 100.0),
        ShapeKind::Squircle,
        Radii::uniform(40.0),
        true,
        None,
    );
    let regions = builder.build();

    assert_eq!(regions.hit_test([50.0, 50.0]).map(|r| r.id), Some(circle_id));
    assert!(regions.opaque_at([50.0, 50.0]));
    assert_eq!(regions.hit_test([2.0, 2.0]), None);
    assert!(!regions.opaque_at([2.0, 2.0]));

    assert_eq!(regions.hit_test([250.0, 50.0]).map(|r| r.id), Some(rounded_id));
    assert!(regions.opaque_at([250.0, 50.0]));
    assert_eq!(regions.hit_test([201.0, 1.0]), None);
    assert!(!regions.opaque_at([201.0, 1.0]));

    let signed = Radii::new(-24.0, 24.0, 24.0, -24.0);
    assert!(signed.has_negative());
    assert_eq!(signed.clamped_signed(24.0, 24.0), Radii::new(-12.0, 12.0, 12.0, -12.0));

    let glass_arc = DrawCmd::GlassArc {
        center: [60.0, 60.0],
        radius: 24.0,
        thickness: 6.0,
        start_angle: 0.0,
        sweep_angle: std::f32::consts::PI,
        round_caps: true,
        align: crate::StrokeAlign::Outside,
        tint: [1.0; 4],
        contrast: None,
        mode: GlassMode::CanvasBlur,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    };
    assert_eq!(glass_arc.world_bounds(&TransformTree::new()), Rect::new(30.0, 30.0, 60.0, 60.0));
    assert_eq!(CursorIcon::Hidden.css_name(), "none");
    assert_eq!(CursorIcon::ZoomIn.css_name(), "zoom-in");
}

#[test]
fn hit_regions_filter_touch_and_non_touch_sources() {
    use crate::HitPointerFilter;

    let mut builder = HitRegionBuilder::new(CornerCurve::SQUIRCLE);
    let halo_id = builder.push(Rect::new(0.0, 100.0, 48.0, 48.0), true, None);
    builder.set_pointer_filter(halo_id, HitPointerFilter::TouchOnly);
    let thumb_id = builder.push(Rect::new(0.0, 114.0, 20.0, 20.0), true, None);
    builder.set_pointer_filter(thumb_id, HitPointerFilter::NonTouch);
    let regions = builder.build();

    assert!(HitPointerFilter::All.matches_touch(true) && HitPointerFilter::All.matches_touch(false));
    assert!(HitPointerFilter::TouchOnly.matches_touch(true) && !HitPointerFilter::TouchOnly.matches_touch(false));
    assert!(!HitPointerFilter::NonTouch.matches_touch(true) && HitPointerFilter::NonTouch.matches_touch(false));

    let halo_only = [36.0, 124.0];
    let inside_thumb = [10.0, 124.0];
    assert!(regions.opaque_at_for(halo_only, true));
    assert!(!regions.opaque_at_for(halo_only, false));
    assert_eq!(regions.hit_test_for(halo_only, true).map(|r| r.id), Some(halo_id));
    assert_eq!(regions.hit_test_for(halo_only, false), None);

    assert!(regions.opaque_at_for(inside_thumb, true));
    assert!(regions.opaque_at_for(inside_thumb, false));
    assert_eq!(regions.hit_test_for(inside_thumb, true).map(|r| r.id), Some(halo_id));
    assert_eq!(regions.hit_test_for(inside_thumb, false).map(|r| r.id), Some(thumb_id));

    let mut excl = HitRegionBuilder::new(CornerCurve::SQUIRCLE);
    let rail = excl.push(Rect::new(0.0, 0.0, 48.0, 200.0), true, None);
    excl.set_exclusive_touch(rail);
    let _sheet = excl.push(Rect::new(0.0, 120.0, 100.0, 100.0), true, None);
    let built = excl.build();
    assert!(built.exclusive_touch_at([24.0, 40.0]));
    assert!(!built.exclusive_touch_at([24.0, 160.0]), "ordinary opaque region above exclusive region wins");
    assert!(!built.exclusive_touch_at([80.0, 160.0]));

    let mut mouse_only = HitRegionBuilder::new(CornerCurve::SQUIRCLE);
    let bar = mouse_only.push(Rect::new(0.0, 0.0, 14.0, 200.0), true, None);
    mouse_only.set_pointer_filter(bar, HitPointerFilter::MouseOnly);
    let built = mouse_only.build();
    assert!(built.opaque_hit_sampled_for([7.0, 40.0], crate::HitPointerKind::Mouse, &[], &[]).is_some());
    assert!(built.opaque_hit_sampled_for([7.0, 40.0], crate::HitPointerKind::Pen, &[], &[]).is_none());
    assert!(built.opaque_hit_sampled_for([7.0, 40.0], crate::HitPointerKind::Touch, &[], &[]).is_none());

    let mut non_pen = HitRegionBuilder::new(CornerCurve::SQUIRCLE);
    let under = non_pen.push(Rect::new(0.0, 0.0, 40.0, 40.0), true, None);
    let card = non_pen.push(Rect::new(0.0, 0.0, 80.0, 80.0), true, None);
    non_pen.set_pointer_filter(card, HitPointerFilter::NonPen);
    let built = non_pen.build();
    assert_eq!(built.opaque_hit_for([20.0, 20.0], crate::HitPointerKind::Mouse).map(|r| r.id), Some(card));
    assert_eq!(built.opaque_hit_for([20.0, 20.0], crate::HitPointerKind::Touch).map(|r| r.id), Some(card));
    assert_eq!(built.opaque_hit_for([20.0, 20.0], crate::HitPointerKind::Pen).map(|r| r.id), Some(under));
    assert!(built.opaque_hit_for([60.0, 60.0], crate::HitPointerKind::Pen).is_none());
}

#[test]
fn path_mask_hits_filled_curve_and_excludes_subtracted_notch_and_scales() {
    use crate::{HitMask, PathMask, PathSegment::*};
    let path = std::sync::Arc::new(PathMask {
        fill: vec![
            Move([0.0, 0.0]), Line([18.0, 0.0]), Line([18.0, 6.0]),
            Cubic([[8.0, 6.0], [3.0, 5.0], [3.0, 10.0]]),
            Cubic([[3.0, 15.0], [8.0, 14.0], [18.0, 14.0]]),
            Line([18.0, 20.0]), Line([0.0, 20.0]), Close,
        ],
        subtract: vec![
            Move([14.0, 0.0]), Line([18.0, 0.0]), Line([18.0, 20.0]), Line([14.0, 20.0]), Close,
        ],
    });
    let mut builder = HitRegionBuilder::new(CornerCurve::SQUIRCLE);
    let id = builder.push(Rect::new(4.0, 4.0, 18.0, 20.0), true, None);
    builder.set_mask(id, HitMask::Path { origin: [0.0, 0.0], scale: 1.0, path: path.clone() });
    let built = builder.clone().build();
    for p in [[5.0, 14.0], [14.0, 8.0], [14.0, 20.0]] {
        assert!(built.opaque_at(p), "inside bridge curve at {p:?}");
    }
    for p in [[14.0, 14.0], [20.0, 8.0], [3.0, 8.0]] {
        assert!(!built.opaque_at(p), "outside bridge curve or subtracted body at {p:?}");
    }
    builder.transform_range(0..1, [10.0, 20.0], 2.0);
    let scaled = builder.build();
    assert!(scaled.opaque_at([10.0 + 5.0 * 2.0, 20.0 + 14.0 * 2.0]));
    assert!(!scaled.opaque_at([10.0 + 14.0 * 2.0, 20.0 + 14.0 * 2.0]));
}

#[test]
fn fixed_press_slots_sit_below_allocator_and_resolve_with_parent_and_child() {
    let mut alloc = crate::TransformIdAllocator::new();
    let parent = alloc.alloc();
    let child = alloc.alloc();
    assert_eq!(alloc.slot_count(), 1 + crate::PRESS_TRANSFORM_SLOTS + 2);
    for slot in 0..crate::PRESS_TRANSFORM_SLOTS {
        assert_ne!(parent, TransformId::press_slot(slot));
        assert_ne!(child, TransformId::press_slot(slot));
    }

    let mut transforms = TransformTree::new();
    assert_eq!(transforms.len(), 1 + crate::PRESS_TRANSFORM_SLOTS);
    alloc.seed_tree(&mut transforms);
    let press_tx = TransformId::press_slot(0);
    let pivot = [100.0, 150.0];
    let scale = 0.95;
    let tr = [pivot[0] * (1.0 - scale), pivot[1] * (1.0 - scale)];
    transforms.set_node(parent, Some(TransformId::ROOT), [100.0, -40.0], [1.0, 1.0]);
    transforms.set_node(press_tx, Some(parent), tr, [scale, scale]);
    transforms.set_node(child, Some(press_tx), [10.0, 0.0], [1.0, 1.0]);
    transforms.resolve();

    let mut clips = ClipTree::new();
    let parent_clip = clips.push(ClipNode {
        parent: None,
        rect: Rect::new(0.0, 0.0, 200.0, 300.0),
        radii: Radii::uniform(12.0),
        shape: ShapeKind::Squircle,
        transform: parent,
    });
    let child_clip = clips.push(ClipNode {
        parent: Some(parent_clip),
        rect: Rect::new(50.0, 100.0, 100.0, 100.0),
        radii: Radii::uniform(10.0),
        shape: ShapeKind::Squircle,
        transform: press_tx,
    });

    let (parent_rect, parent_radii) = clips.resolved(parent_clip, &transforms).unwrap();
    assert_eq!(parent_rect, Rect::new(100.0, -40.0, 200.0, 300.0));
    assert_eq!(parent_radii, Radii::uniform(12.0));

    let (child_rect, child_radii) = clips.resolved(child_clip, &transforms).unwrap();
    assert!((child_rect.width - 95.0).abs() < 1e-4 && (child_rect.height - 95.0).abs() < 1e-4);
    assert!((child_rect.x - 152.5).abs() < 1e-4 && (child_rect.y - 62.5).abs() < 1e-4);
    assert!((child_radii.0[0] - 9.5).abs() < 1e-4);

    let nested = transforms.transform_rect(child, Rect::new(0.0, 0.0, 20.0, 20.0));
    assert!((nested.width - 19.0).abs() < 1e-4);
    assert!((nested.x - (100.0 + pivot[0] * (1.0 - scale) + 10.0 * scale)).abs() < 1e-4);
}

#[test]
fn world_bounds_uses_effective_scale_and_matches_main_on_uniform_scale() {
    let mut transforms = TransformTree::new();
    let tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 3.0]);
    let reflected = transforms.push(Some(TransformId::ROOT), [352.0, 0.0], [-1.0, 1.0]);
    transforms.resolve();

    let stroke = DrawCmd::StrokeQuad {
        rect: Rect::new(100.0, 20.0, 16.0, 16.0),
        radii: Radii::ZERO,
        shape: ShapeKind::Squircle,
        color: [1.0; 4],
        width: 20.0,
        offset: 0.0,
        align: crate::StrokeAlign::Outside,
        transform: tx,
        clip: None,
        effect: EffectId::ROOT,
    };
    let sb = stroke.paint_world_bounds(&transforms);
    assert!(sb.x <= 60.0 && sb.max_x() >= 156.0, "(1,3)-scaled stroke paint_world_bounds reaches x=60..156, got {sb:?}");
    assert_eq!(sb, Rect::new(60.0, 0.0, 96.0, 168.0));
    assert_eq!(stroke.world_bounds(&transforms), Rect::new(80.0, 0.0, 56.0, 168.0));

    let distant_poly = DrawCmd::Polyline {
        vertices: std::sync::Arc::from([crate::PolylineVertex::new([64.0, 85.0], 80.0, [1.0; 4])]),
        closed: false,
        transform: tx,
        clip: None,
        effect: EffectId::ROOT,
    };
    let pb = distant_poly.paint_world_bounds(&transforms);
    assert_eq!(pb, Rect::new(-16.0, 135.0, 160.0, 240.0), "(1,3)-scaled polyline paint_world_bounds ends at x=144: {pb:?}");
    assert_eq!(distant_poly.world_bounds(&transforms), Rect::new(24.0, 135.0, 80.0, 240.0));

    let ring = DrawCmd::RingArc {
        center: [100.0, 20.0],
        radius: 10.0,
        thickness: 20.0,
        start_angle: 0.0,
        sweep_angle: std::f32::consts::TAU,
        round_caps: false,
        align: crate::StrokeAlign::Outside,
        color: [1.0; 4],
        transform: tx,
        clip: None,
        effect: EffectId::ROOT,
    };
    let rb = ring.paint_world_bounds(&transforms);
    assert_eq!(rb, Rect::new(40.0, -30.0, 120.0, 180.0));

    let glass_arc = DrawCmd::GlassArc {
        center: [100.0, 20.0],
        radius: 10.0,
        thickness: 20.0,
        start_angle: 0.0,
        sweep_angle: std::f32::consts::PI,
        round_caps: true,
        align: crate::StrokeAlign::Outside,
        tint: [1.0; 4],
        contrast: None,
        mode: crate::GlassMode::CanvasBlur,
        transform: tx,
        clip: None,
        effect: EffectId::ROOT,
    };
    assert_eq!(glass_arc.paint_world_bounds(&transforms), rb);

    let reflected_ring = DrawCmd::RingArc {
        center: [176.0, 256.0],
        radius: 8.0,
        thickness: 2.0,
        start_angle: 0.0,
        sweep_angle: std::f32::consts::TAU,
        round_caps: false,
        align: crate::StrokeAlign::Center,
        color: [1.0; 4],
        transform: reflected,
        clip: None,
        effect: EffectId::ROOT,
    };
    assert!(reflected_ring.world_bounds(&transforms).is_empty() && reflected_ring.paint_world_bounds(&transforms).is_empty());

    let reflected_glass = DrawCmd::GlassArc {
        center: [176.0, 256.0],
        radius: 8.0,
        thickness: 2.0,
        start_angle: 0.0,
        sweep_angle: std::f32::consts::TAU,
        round_caps: false,
        align: crate::StrokeAlign::Center,
        tint: [1.0; 4],
        contrast: None,
        mode: crate::GlassMode::ElevatedBlur,
        transform: reflected,
        clip: None,
        effect: EffectId::ROOT,
    };
    assert!(reflected_glass.world_bounds(&transforms).is_empty() && reflected_glass.paint_world_bounds(&transforms).is_empty());

    let shadow_nonuniform = DrawCmd::ShadowSdf {
        rect: Rect::new(200.0, 20.0, 40.0, 40.0),
        radii: Radii::ZERO,
        shape: ShapeKind::Squircle,
        color: [0.0, 0.0, 0.0, 1.0],
        offset: [4.0, 10.0],
        blur_radius: 20.0,
        spread: 10.0,
        cutout: None,
        transform: tx,
        clip: None,
        effect: EffectId::ROOT,
    };
    let shb = shadow_nonuniform.paint_world_bounds(&transforms);
    assert!(shb.x <= 82.0 && shb.max_x() >= 366.0, "(1,3)-scaled shadow paint_world_bounds expands past x=82..366, got {shb:?}");

    let panel_rect = Rect::new(120.0, 118.0, 176.0, 176.0);
    let pivot = [208.0, 206.0];
    for s in [0.96_f32, 0.97, 0.98, 1.0, 2.0] {
        let mut uniform = TransformTree::new();
        let utx = uniform.push(Some(TransformId::ROOT), [pivot[0] * (1.0 - s), pivot[1] * (1.0 - s)], [s, s]);
        uniform.resolve();
        let shadow = DrawCmd::ShadowSdf {
            rect: panel_rect,
            radii: Radii::uniform(12.0),
            shape: ShapeKind::Squircle,
            color: [0.0, 0.0, 0.0, 0.3],
            offset: [0.0, 2.0],
            blur_radius: 8.0,
            spread: 0.0,
            cutout: None,
            transform: utx,
            clip: None,
            effect: EffectId::ROOT,
        };
        let got = shadow.paint_world_bounds(&uniform);
        let main_expected = uniform.transform_rect(utx, panel_rect.shadow_bounds([0.0, 2.0], 8.0, 0.0));
        assert_eq!(
            [got.x.to_bits(), got.y.to_bits(), got.width.to_bits(), got.height.to_bits()],
            [main_expected.x.to_bits(), main_expected.y.to_bits(), main_expected.width.to_bits(), main_expected.height.to_bits()],
            "uniform scale {s} shadow paint_world_bounds must be byte-identical to main: got {got:?}, expected {main_expected:?}"
        );
    }
}

#[test]
fn glass_rail_bounds_and_transform_remap() {
    let mut transforms = TransformTree::new();
    let parent = transforms.push(None, [12.0, 4.0], [1.0, 1.0]);
    let thumb = transforms.push(Some(parent), [0.0, -40.0], [1.0, 1.0]);
    transforms.resolve();
    let sc = 40.0 / 36.0;
    let mut cmd = DrawCmd::GlassRail {
        rect: Rect::new(-20.0, 100.0, 40.0, 192.0),
        center_x: 0.0,
        travel_y: [100.0 + 6.0 * sc, 292.0 - 6.0 * sc],
        thumb_half_extents: [14.0, 6.0],
        scale: sc,
        tapered: true,
        thumb_transform: thumb,
        transform: parent,
        clip: None,
        effect: EffectId::ROOT,
    };
    let bounds = cmd.world_bounds(&transforms);
    assert!((bounds.x - (-20.0 + 12.0 - 21.0)).abs() < 1e-3);
    assert!((bounds.max_x() - (20.0 + 12.0 + 21.0)).abs() < 1e-3);
    assert!((bounds.y - (100.0 + 4.0 - 21.0)).abs() < 1e-3);
    assert!((bounds.max_y() - (292.0 + 4.0 + 21.0)).abs() < 1e-3);

    let wider = DrawCmd::GlassRail {
        rect: Rect::new(-8.0, 100.0, 16.0, 192.0),
        center_x: 0.0,
        travel_y: [110.0, 282.0],
        thumb_half_extents: [22.0, 9.0],
        scale: 1.0,
        tapered: true,
        thumb_transform: thumb,
        transform: parent,
        clip: None,
        effect: EffectId::ROOT,
    };
    let wider_bounds = wider.world_bounds(&transforms);
    assert!((wider_bounds.x - (-22.0 + 12.0 - 21.0)).abs() < 1e-3);
    assert!((wider_bounds.max_x() - (22.0 + 12.0 + 21.0)).abs() < 1e-3);
    assert!((wider_bounds.y - (100.0 + 4.0 - 21.0)).abs() < 1e-3);
    assert!((wider_bounds.max_y() - (292.0 + 4.0 + 21.0)).abs() < 1e-3);

    let mut scene = crate::SceneTransaction::empty(Size::new(390.0, 844.0), 2.0);
    scene.transforms = transforms;
    let mut extract = crate::SceneExtract::new(&scene, [10.0, 20.0], Size::new(100.0, 300.0));
    extract.push(cmd.clone());
    let extracted = extract.finish();
    let DrawCmd::GlassRail { transform: et, thumb_transform: ett, .. } = &extracted.display_list.commands[0] else {
        panic!("expected GlassRail");
    };
    assert_eq!(extracted.transforms.world_offset(*et), [2.0, -16.0]);
    assert_eq!(extracted.transforms.world_offset(*ett), [2.0, -56.0]);

    cmd.remap_transforms(|id| if id == thumb { TransformId::ROOT } else { id });
    assert!(matches!(cmd, DrawCmd::GlassRail { thumb_transform, .. } if thumb_transform == TransformId::ROOT));
}

#[test]
fn superellipse_shape_matches_fourth_power_profile() {
    let rect = Rect::new(-14.0, -6.0, 28.0, 12.0);
    let curve = crate::CornerCurve::SQUIRCLE;
    assert!(crate::rect_contains_shape(rect, ShapeKind::Superellipse, Radii::ZERO, [13.0, 3.75], curve));
    assert!(!crate::rect_contains_shape(rect, ShapeKind::Superellipse, Radii::ZERO, [12.0, 5.5], curve));
    assert!(!crate::rect_contains_shape(rect, ShapeKind::Superellipse, Radii::ZERO, [13.0, 4.5], curve));
    assert!(!crate::rect_contains_shape(rect, ShapeKind::Circle, Radii::uniform(6.0), [13.0, 3.75], curve));
}

#[test]
fn corner_curve_exact_math_holds_at_circle_2_75_and_squircle() {
    use crate::{CornerCurve, PopupOutline};

    let circle = CornerCurve::CIRCLE;
    let mid = CornerCurve::new(2.75);
    let squircle = CornerCurve::SQUIRCLE;

    assert!((circle.safe_interior_inset() - (1.0 - std::f32::consts::FRAC_1_SQRT_2)).abs() < 1e-6);
    assert!((circle.circle_fit() - 1.0).abs() < 1e-6);
    assert!((squircle.safe_interior_inset() - (1.0 - 2.0_f32.powf(-0.25))).abs() < 1e-6);
    assert!((squircle.circle_fit() - 0.5432136).abs() < 1e-5);
    assert!((mid.safe_interior_inset() - (1.0 - 2.0_f32.powf(-1.0 / 2.75))).abs() < 1e-6);
    assert!(circle.safe_interior_inset() > mid.safe_interior_inset());
    assert!(mid.safe_interior_inset() > squircle.safe_interior_inset());

    let corner_rect = Rect::new(0.0, 0.0, 100.0, 100.0);
    let radii = Radii::uniform(40.0);
    for curve in [circle, mid, squircle] {
        let diag = 40.0 * curve.safe_interior_inset();
        assert!(crate::rect_contains_shape(corner_rect, ShapeKind::Squircle, radii, [diag + 0.05, diag + 0.05], curve));
        assert!(!crate::rect_contains_shape(corner_rect, ShapeKind::Squircle, radii, [diag - 0.05, diag - 0.05], curve));

        let outline = PopupOutline { rect: corner_rect, radius: 40.0, shape: ShapeKind::Squircle, pointer: None };
        assert!(outline.contains([diag + 0.05, diag + 0.05], curve));
        assert!(!outline.contains([diag - 0.05, diag - 0.05], curve));

        let [px, py] = curve.point_on_quadrant(std::f32::consts::FRAC_PI_4);
        assert!((curve.norm(px, py) - 1.0).abs() < 1e-6);
        assert!((curve.superellipse_sdf([px * 14.0, py * 6.0], [14.0, 6.0])).abs() < 1e-5);
    }

    let between_275_and_4 = [40.0 * 0.19, 40.0 * 0.19];
    assert!(crate::rect_contains_shape(corner_rect, ShapeKind::Squircle, radii, between_275_and_4, squircle));
    assert!(!crate::rect_contains_shape(corner_rect, ShapeKind::Squircle, radii, between_275_and_4, mid));
    assert!(!crate::rect_contains_shape(corner_rect, ShapeKind::Squircle, radii, between_275_and_4, circle));
}

#[test]
fn radii_capsule_and_inset_helpers_handle_pills_nested_and_squared_corners() {
    assert_eq!(Radii::capsule(Rect::new(0.0, 0.0, 120.0, 36.0)), Radii::uniform(18.0));
    assert_eq!(Radii::capsule(Rect::new(0.0, 0.0, 24.0, 60.0)), Radii::uniform(12.0));
    assert_eq!(Radii::capsule(Rect::new(0.0, 0.0, -4.0, 10.0)), Radii::ZERO);
    assert_eq!(Radii::new(18.0, 4.0, 0.0, -6.0).inset(5.0), Radii::new(13.0, 0.0, 0.0, -6.0));
    let outline = crate::PopupOutline { rect: Rect::new(0.0, 0.0, 100.0, 80.0), radius: 14.0, shape: ShapeKind::Superellipse, pointer: None };
    assert_eq!(outline.radii(), Radii::uniform(14.0));
}

#[test]
fn clip_tree_and_damage_tracker_preserve_and_diff_clip_shape() {
    let mut transforms = TransformTree::new();
    transforms.resolve();
    let mut clips = ClipTree::new();
    let cid = clips.push(ClipNode {
        parent: None,
        rect: Rect::new(10.0, 20.0, 180.0, 180.0),
        radii: Radii::ZERO,
        shape: ShapeKind::Squircle,
        transform: TransformId::ROOT,
    });
    assert_eq!(
        clips.resolved_shaped(cid, &transforms),
        Some((Rect::new(10.0, 20.0, 180.0, 180.0), Radii::ZERO, ShapeKind::Squircle)),
    );
    let mut damage = DamageTracker::new();
    let mut dirty = Vec::new();
    assert!(!damage.diff_clips(&clips, &transforms, 2.0, [800, 800], &mut dirty));
    assert!(!damage.clips_changed(&clips, &transforms));
    clips.get_mut(cid).unwrap().shape = ShapeKind::Superellipse;
    assert_eq!(
        clips.resolved_shaped(cid, &transforms),
        Some((Rect::new(10.0, 20.0, 180.0, 180.0), Radii::ZERO, ShapeKind::Superellipse)),
    );
    assert!(damage.clips_changed(&clips, &transforms));
    assert!(damage.diff_clips(&clips, &transforms, 2.0, [800, 800], &mut dirty));
    assert!(!dirty.is_empty());
    dirty.clear();
    assert!(!damage.diff_clips(&clips, &transforms, 2.0, [800, 800], &mut dirty));
    assert!(dirty.is_empty());
}

#[test]
fn superellipse_popup_outline_excludes_corner_crescents_and_matches_input_rects() {
    let curve = crate::CornerCurve::SQUIRCLE;
    let origin = [10.0_f32, 20.0];
    let rect = Rect::new(origin[0], origin[1], 258.0, 258.0);
    for radius in [18.0_f32, 0.0] {
        let outline = crate::PopupOutline {
            rect,
            radius,
            shape: ShapeKind::Superellipse,
            pointer: None,
        };
        let mut rects = Vec::new();
        outline.input_rects(curve, |r| rects.push(r));
        let covered = |pt: [f32; 2]| rects.iter().any(|r| r.contains(pt));

        let outside = [origin[0] + 5.0, origin[1] + 20.0];
        let center = [origin[0] + 129.0, origin[1] + 129.0];
        let top_mid = [origin[0] + 129.0, origin[1] + 5.0];
        assert!(!outline.contains(outside, curve), "r={radius}: corner crescent must be outside");
        assert!(!covered(outside), "r={radius}: input_rects must not cover corner crescent");
        assert!(outline.contains(center, curve) && covered(center), "r={radius}: center must be inside");
        assert!(outline.contains(top_mid, curve) && covered(top_mid), "r={radius}: top midpoint must be inside");

        for py in 0..258 {
            for px in 0..258 {
                let pt = [origin[0] + px as f32 + 0.5, origin[1] + py as f32 + 0.5];
                assert_eq!(
                    covered(pt),
                    outline.contains(pt, curve),
                    "r={radius}: input_rects diverged from contains at {pt:?}",
                );
            }
        }
    }

    let odd = crate::PopupOutline {
        rect: Rect::new(5.0, 7.0, 257.0, 257.0),
        radius: 18.0,
        shape: ShapeKind::Superellipse,
        pointer: None,
    };
    let mut odd_rects = Vec::new();
    odd.input_rects(curve, |r| odd_rects.push(r));
    for py in 0..257 {
        for px in 0..257 {
            let pt = [5.0 + px as f32 + 0.5, 7.0 + py as f32 + 0.5];
            assert_eq!(
                odd_rects.iter().any(|r| r.contains(pt)),
                odd.contains(pt, curve),
                "odd superellipse input_rects diverged at {pt:?}",
            );
        }
    }

    for (shape, corner_5_inside) in [(ShapeKind::Circle, false), (ShapeKind::Squircle, true)] {
        let outline = crate::PopupOutline {
            rect,
            radius: 18.0,
            shape,
            pointer: None,
        };
        let mut rects = Vec::new();
        outline.input_rects(curve, |r| rects.push(r));
        assert!(
            rects.contains(&Rect::new(origin[0], origin[1] + 18.0, 258.0, 222.0)),
            "{shape:?}: middle full-width rect must stay unchanged",
        );
        assert!(outline.contains([origin[0] + 5.0, origin[1] + 20.0], curve));
        assert!(!outline.contains([origin[0] + 1.0, origin[1] + 1.0], curve));
        assert_eq!(outline.contains([origin[0] + 5.0, origin[1] + 5.0], curve), corner_5_inside);
        for py in 0..258 {
            for px in 0..258 {
                let pt = [origin[0] + px as f32 + 0.5, origin[1] + py as f32 + 0.5];
                assert_eq!(
                    rects.iter().any(|r| r.contains(pt)),
                    outline.contains(pt, curve),
                    "{shape:?}: input_rects diverged from contains at {pt:?}",
                );
            }
        }
    }
}

#[test]
fn rect_contains_shape_excludes_concave_negative_radii() {
    let curve = CornerCurve::SQUIRCLE;
    let rect = Rect::new(10.0, 20.0, 20.0, 60.0);
    let radii = Radii::new(-10.0, 0.0, 0.0, -10.0);
    assert!(!crate::rect_contains_shape(rect, ShapeKind::Squircle, radii, [11.0, 21.0], curve));
    assert!(!crate::rect_contains_shape(rect, ShapeKind::Squircle, radii, [11.0, 79.0], curve));
    assert!(crate::rect_contains_shape(rect, ShapeKind::Squircle, radii, [19.0, 29.0], curve));
    assert!(crate::rect_contains_shape(rect, ShapeKind::Squircle, radii, [25.0, 21.0], curve));
    assert!(crate::rect_contains_shape(rect, ShapeKind::Squircle, radii, [25.0, 50.0], curve));
}

#[test]
fn live_adjustment_bounds_track_scroll_nested_transforms_point_only_clip_and_filters() {
    let mut scrolls = ScrollTree::new();
    let scroll_id = scrolls.push(ScrollNode {
        offset: SyncedScrollOffset::new([0.0, 0.0]),
        content_size: Size::new(200.0, 200.0),
        viewport_size: Size::new(80.0, 90.0),
        transform: TransformId::ROOT,
    });
    let mut transforms = TransformTree::new();
    let tx_inner = transforms.push(Some(TransformId::ROOT), [10.0, 20.0], [1.5, 1.25]);
    let tx_outer = transforms.push(Some(tx_inner), [0.0, 0.0], [1.0, 1.0]);

    let mut builder = HitRegionBuilder::new(CornerCurve::SQUIRCLE);
    builder.push(Rect::new(0.0, 0.0, 100.0, 100.0), true, None);
    let round = builder.push_shaped(Rect::new(20.0, 40.0, 30.0, 40.0), ShapeKind::Circle, Radii::uniform(15.0), true, Some(scroll_id));
    builder.set_mask(round, crate::HitMask::OutsideCircle { center: [15.0, 20.0], radius: 6.0 });
    builder.push(Rect::new(10.0, 10.0, 0.0, 20.0), true, None);
    let mouse_only = builder.push(Rect::new(10.0, 10.0, 30.0, 30.0), true, None);
    builder.set_pointer_filter(mouse_only, crate::HitPointerFilter::MouseOnly);
    builder.push(Rect::new(10.0, 10.0, 30.0, 30.0), false, None);
    let exclusive = builder.push(Rect::new(10.0, 10.0, 30.0, 30.0), true, None);
    builder.set_exclusive_touch(exclusive);
    builder.push(Rect::new(10.0, 10.0, 30.0, 30.0), true, None);

    let mut regions = builder.build()
        .with_scroll_viewports(vec![(scroll_id, Rect::new(0.0, 0.0, 80.0, 90.0), [0.0, 0.0])])
        .with_transform_bands(vec![
            (
                crate::TransformClipBand {
                    start: 1,
                    end: 2,
                    transform: tx_inner,
                    clip: Some(crate::ClipShape::rect(Rect::new(0.0, 0.0, 200.0, 200.0))),
                    scale: [1.5, 1.25],
                    point_only: false,
                },
                [10.0, 20.0],
            ),
            (
                crate::TransformClipBand {
                    start: 1,
                    end: 2,
                    transform: tx_outer,
                    clip: Some(crate::ClipShape::rect(Rect::new(40.0, 30.0, 35.0, 70.0))),
                    scale: [1.0, 1.0],
                    point_only: true,
                },
                [0.0, 0.0],
            ),
        ]);
    for i in 1..=5 {
        std::sync::Arc::make_mut(&mut regions.0)[i].live_adjustment = true;
    }

    assert_eq!(regions.visible_part(1), Rect::new(40.0, 70.0, 35.0, 30.0));
    assert_eq!(
        regions.live_adjustment_bounds(
            Size::new(72.0, 85.0),
            &[
                (scroll_id, Rect::new(0.0, 0.0, 10.0, 10.0), [99.0, 99.0]),
                (scroll_id, Rect::new(10.0, 20.0, 40.0, 50.0), [5.0, -10.0]),
            ],
            &[(tx_inner, [4.0, 6.0]), (tx_outer, [2.0, -3.0])],
        ),
        vec![Rect::new(43.5, 40.5, 28.5, 44.5)],
    );
    assert_eq!(
        regions.live_adjustment_bounds(Size::new(200.0, 200.0), &[], &[]),
        vec![Rect::new(40.0, 70.0, 35.0, 30.0)],
    );
}
