use std::cell::Cell;
use std::rc::Rc;

use crate::{
    ClipNode, ClipTree, Color, Constraints, DamageTracker, DisplayList, DrawCmd, Edges, EffectId,
    EffectTree, HitRegion, HitTestRegions, LayoutCtx, MAX_DAMAGE_HISTORY, NodeId,
    OptimisticContact, PaintCtx, PixelRect, Point, Radii, Rect, SceneTree, ScrollId, ScrollNode,
    ScrollTree, ShapeKind, Size, SyncedScrollOffset, TransformId, TransformTree, Widget,
};

struct FixedContainer {
    child_origin: Point,
    child_constraints: Constraints,
    measures: Rc<Cell<u32>>,
    paints: Rc<Cell<u32>>,
    repaint_boundary: bool,
}

impl Widget for FixedContainer {
    fn measure(&mut self, ctx: &mut LayoutCtx<'_>, node: NodeId, constraints: Constraints) -> Size {
        self.measures.set(self.measures.get() + 1);
        let children: Vec<NodeId> = ctx.children(node).to_vec();
        for child in children {
            ctx.measure_child(child, self.child_constraints);
        }
        constraints.constrain(Size::new(200.0, 200.0))
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, node: NodeId, _size: Size) {
        let children: Vec<NodeId> = ctx.children(node).to_vec();
        for child in children {
            ctx.set_child_origin(child, self.child_origin);
        }
    }

    fn paint(&self, ctx: &mut PaintCtx<'_>, node: NodeId, bounds: Rect) {
        self.paints.set(self.paints.get() + 1);
        ctx.push(DrawCmd::QuadSdf {
            rect: bounds,
            radii: Radii::uniform(18.0),
            shape: ShapeKind::Squircle,
            fill: Color::WHITE.to_array(),
            border_color: Color::TRANSPARENT.to_array(),
            border_width: 0.0,
            transform: ctx.node_transform(node),
            clip: ctx.node_clip(node),
            effect: ctx.node_effect(node),
        });
        ctx.paint_children(node);
    }

    fn is_repaint_boundary(&self) -> bool {
        self.repaint_boundary
    }
}

struct LeafWidget {
    desired: Size,
    measures: Rc<Cell<u32>>,
    paints: Rc<Cell<u32>>,
    repaint_boundary: bool,
}

impl Widget for LeafWidget {
    fn measure(&mut self, _ctx: &mut LayoutCtx<'_>, _node: NodeId, constraints: Constraints) -> Size {
        self.measures.set(self.measures.get() + 1);
        constraints.constrain(self.desired)
    }

    fn layout(&mut self, _ctx: &mut LayoutCtx<'_>, _node: NodeId, _size: Size) {}

    fn paint(&self, ctx: &mut PaintCtx<'_>, node: NodeId, bounds: Rect) {
        self.paints.set(self.paints.get() + 1);
        ctx.push(DrawCmd::QuadSdf {
            rect: bounds,
            radii: Radii::uniform(8.0),
            shape: ShapeKind::Squircle,
            fill: [0.2, 0.5, 0.9, 1.0],
            border_color: Color::TRANSPARENT.to_array(),
            border_width: 0.0,
            transform: ctx.node_transform(node),
            clip: ctx.node_clip(node),
            effect: ctx.node_effect(node),
        });
    }

    fn is_repaint_boundary(&self) -> bool {
        self.repaint_boundary
    }
}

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
    tracker.push_frame(&[frame1], viewport);

    let frame2 = PixelRect::new(200, 200, 30, 30);
    let (rects, full) = tracker.redraw_damage(&[frame2], 2, viewport);
    assert!(!full);
    assert_eq!(rects.len(), 2);
    assert!(rects.contains(&PixelRect::new(0, 0, 32, 32)));
    assert!(rects.contains(&PixelRect::new(192, 192, 48, 48)));
    tracker.push_frame(&[frame2], viewport);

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
        tracker.push_frame(&[PixelRect::new(i as u32 * 16, 0, 16, 16)], viewport);
    }
    assert_eq!(tracker.history_len(), MAX_DAMAGE_HISTORY);
    let (_, full) = tracker.redraw_damage(&[], (MAX_DAMAGE_HISTORY + 2) as u32, viewport);
    assert!(full);
}

#[test]
fn relayout_boundary_stops_root_cascade() {
    let root_measures = Rc::new(Cell::new(0));
    let panel_measures = Rc::new(Cell::new(0));
    let leaf_measures = Rc::new(Cell::new(0));
    let root_paints = Rc::new(Cell::new(0));
    let panel_paints = Rc::new(Cell::new(0));
    let leaf_paints = Rc::new(Cell::new(0));

    let mut tree = SceneTree::new();
    let root = tree.add_root(Box::new(FixedContainer {
        child_origin: Point::new(16.0, 24.0),
        child_constraints: Constraints::tight(Size::new(240.0, 320.0)),
        measures: root_measures.clone(),
        paints: root_paints.clone(),
        repaint_boundary: true,
    }));
    let panel = tree.add_child(
        root,
        Box::new(FixedContainer {
            child_origin: Point::new(8.0, 8.0),
            child_constraints: Constraints::loose(Size::new(224.0, 304.0)),
            measures: panel_measures.clone(),
            paints: panel_paints.clone(),
            repaint_boundary: true,
        }),
    );
    let leaf = tree.add_child(
        panel,
        Box::new(LeafWidget {
            desired: Size::new(100.0, 40.0),
            measures: leaf_measures.clone(),
            paints: leaf_paints.clone(),
            repaint_boundary: false,
        }),
    );

    let root_constraints = Constraints::tight(Size::new(1280.0, 800.0));
    tree.flush_layout(root_constraints);
    let (dl, dirty) = tree.flush_paint(Size::new(1280.0, 800.0), 1.0);
    assert_eq!(dl.commands.len(), 3);
    assert!(!dirty.is_empty());
    assert_eq!(root_measures.get(), 1);
    assert_eq!(panel_measures.get(), 1);
    assert_eq!(leaf_measures.get(), 1);
    assert!(tree.is_relayout_boundary(panel));
    assert!(!tree.is_relayout_boundary(leaf));
    assert_eq!(tree.world_rect(leaf), Rect::new(24.0, 32.0, 100.0, 40.0));

    tree.mark_needs_layout(leaf);
    tree.flush_layout(root_constraints);
    assert_eq!(root_measures.get(), 1);
    assert_eq!(panel_measures.get(), 2);
    assert_eq!(leaf_measures.get(), 2);
}

#[test]
fn property_trees_update_without_rebuilding_display_list() {
    let mut transforms = TransformTree::new();
    let panel_tx = transforms.push(Some(TransformId(0)), [100.0, 50.0], [1.0, 1.0]);
    let content_tx = transforms.push(Some(panel_tx), [0.0, 0.0], [1.0, 1.0]);
    transforms.resolve();

    let mut effects = EffectTree::new();
    let group_fx = effects.push(Some(EffectId(0)), 0.8);
    let child_fx = effects.push(Some(group_fx), 0.5);
    effects.resolve();
    assert!((effects.effective_opacity(child_fx) - 0.4).abs() < 1e-6);

    let mut clips = ClipTree::new();
    let clip_id = clips.push(ClipNode {
        parent: None,
        rect: Rect::new(0.0, 0.0, 200.0, 300.0),
        radii: Radii::uniform(18.0),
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
    let max_scroll = [0.0, 500.0];

    assert_eq!(offset.apply_compositor_delta([0.0, 60.0], max_scroll), [0.0, 60.0]);
    let sent = offset.pull_delta_for_main();
    assert_eq!(sent, [0.0, 60.0]);
    assert_eq!(offset.pending_delta, [0.0, 60.0]);
    assert_eq!(offset.active_delta, [0.0, 0.0]);

    assert_eq!(offset.apply_compositor_delta([0.0, 25.0], max_scroll), [0.0, 85.0]);
    assert_eq!(offset.active_delta, [0.0, 25.0]);

    offset.reconcile_main_ack([0.0, 60.0]);
    assert_eq!(offset.base, [0.0, 60.0]);
    assert_eq!(offset.pending_delta, [0.0, 0.0]);
    assert_eq!(offset.active_delta, [0.0, 25.0]);
    assert_eq!(offset.current(), [0.0, 85.0]);

    assert_eq!(offset.apply_compositor_delta([0.0, 999.0], max_scroll), [0.0, 500.0]);
    assert_eq!(offset.apply_compositor_delta([0.0, -999.0], max_scroll), [0.0, 0.0]);
}

#[test]
fn optimistic_contact_holds_until_release_seq_acked() {
    let mut contact = OptimisticContact::begin(NodeId(7), 1, [12.0, 34.0], 0.25);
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
fn hit_test_regions_returns_topmost_and_canvas_blocking() {
    let regions = HitTestRegions::from_vec(vec![
        HitRegion {
            id: NodeId(1),
            rect: Rect::new(0.0, 0.0, 300.0, 400.0),
            blocks_canvas: true,
            scroll_id: Some(ScrollId(0)),
        },
        HitRegion {
            id: NodeId(2),
            rect: Rect::new(20.0, 20.0, 100.0, 40.0),
            blocks_canvas: true,
            scroll_id: None,
        },
        HitRegion {
            id: NodeId(3),
            rect: Rect::new(500.0, 500.0, 80.0, 80.0),
            blocks_canvas: false,
            scroll_id: None,
        },
    ]);

    assert_eq!(regions.hit_test([50.0, 30.0]).map(|r| r.id), Some(NodeId(2)));
    assert_eq!(
        regions.hit_test([250.0, 300.0]).map(|r| r.id),
        Some(NodeId(1))
    );
    assert_eq!(regions.hit_test([400.0, 400.0]), None);
    assert!(regions.blocks_canvas([50.0, 30.0]));
    assert!(!regions.blocks_canvas([400.0, 400.0]));
    assert!(!regions.blocks_canvas([520.0, 520.0]));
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
