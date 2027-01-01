use super::*;
use crate::session::test_support::*;

const VIEW: [f32; 2] = [1600., 1000.];

fn paint() -> UiSession<Recorder> {
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(crate::WorkspaceState {
        layout: WorkspacePreset::Illustrator.layout(Platform::Gtk), ..Default::default()
    }) }).unwrap();
    s
}

fn edge(s: &mut UiSession<Recorder>, id: u64, phase: ContactPhase, kind: PointerKind, position: [f32; 2], ms: u64) -> InputReply {
    s.input(UiInput::EdgeContact { id, phase, kind, contact: EdgeContact::Free, position, viewport: VIEW, time_ns: ms * 1_000_000 }).unwrap()
}

fn column_edge(s: &UiSession<Recorder>) -> Divider {
    let r = s.layout(VIEW);
    let column = r.groups.iter().find(|g| g.panels.contains(&Panel::Brushes)).unwrap().bounds;
    r.dividers.into_iter().find(|d| (d.bounds.x - column.x - column.width).abs() < 0.5).unwrap()
}

#[test]
fn a_claimed_contact_drives_its_edge_and_catches_up_on_frames() {
    let mut s = paint();
    let d = column_edge(&s);
    let start = [d.bounds.x + d.bounds.width + 20., 500.];
    let down = edge(&mut s, 1, ContactPhase::Down, PointerKind::Touch, start, 0);
    assert!(!down.handled && down.edge_cursor.is_none() && !down.edge_select_on_release && down.edge_pending);
    let pending = edge(&mut s, 1, ContactPhase::Move, PointerKind::Touch, [start[0] + 6., start[1]], 10);
    assert!(pending.edge_cursor.is_none() && !pending.handled && !pending.edge_hold && pending.edge_pending, "sideways reach never holds motion back");
    let claim = edge(&mut s, 1, ContactPhase::Move, PointerKind::Touch, [start[0] + 13., start[1]], 20);
    assert_eq!(claim.edge_cursor, Some("col-resize"));
    assert!(!claim.edge_pending);
    assert!(claim.handled && claim.change.canvas_wake && s.frame_demand() != layer_render::FrameDemand::Wait);
    let line = |s: &UiSession<Recorder>| column_edge(s).bounds.x;
    assert_eq!(line(&s), d.bounds.x, "the edge starts where it was");
    let target = start[0] + 13. - d.bounds.width * 0.5;
    s.frame(20_000_000 + 75_000_000, 0).unwrap();
    let easing = line(&s);
    assert!(easing > d.bounds.x && easing < target, "the edge eases toward the contact: {easing}");
    s.frame(20_000_000 + 160_000_000, 0).unwrap();
    assert!((line(&s) - target).abs() < 0.5, "and reaches it");
    assert!(s.frame_demand() == layer_render::FrameDemand::Wait);
    let moved = edge(&mut s, 1, ContactPhase::Move, PointerKind::Touch, [start[0] + 40., start[1]], 300);
    assert_eq!(moved.edge_cursor, Some("col-resize"));
    assert!((line(&s) - (start[0] + 40. - d.bounds.width * 0.5)).abs() < 0.5);
    edge(&mut s, 1, ContactPhase::Up, PointerKind::Touch, [start[0] + 40., start[1]], 310);
    assert!(s.command(CommandId::UndoWorkspace).enabled, "one workspace step");
    assert!(!edge(&mut s, 1, ContactPhase::Move, PointerKind::Touch, start, 320).handled);
    assert!(!edge(&mut s, 4, ContactPhase::Down, PointerKind::Pen, start, 400).edge_pending, "the canvas keeps the pen");
}

#[test]
fn a_gap_contact_holds_motion_back_and_selects_tabs_on_release_until_it_decides() {
    let mut s = paint();
    let r = s.layout(VIEW);
    let column = r.groups.iter().find(|g| g.panels.contains(&Panel::Brushes)).unwrap().bounds;
    let gap = r.dividers.iter().find(|d| d.axis == Axis::Vertical && !d.band && (d.bounds.y - column.y - column.height).abs() < 0.5).unwrap().clone();
    let start = [gap.bounds.x + gap.bounds.width * 0.5, gap.bounds.y + gap.bounds.height + 3.];
    assert!(edge(&mut s, 2, ContactPhase::Down, PointerKind::Touch, start, 0).edge_select_on_release);
    assert!(edge(&mut s, 2, ContactPhase::Move, PointerKind::Touch, [start[0], start[1] + 5.], 10).edge_hold);
    let abandoned = edge(&mut s, 2, ContactPhase::Move, PointerKind::Touch, [start[0] + 13., start[1] + 5.], 20);
    assert!(!abandoned.edge_hold && abandoned.edge_cursor.is_none() && !abandoned.edge_pending, "a sideways first movement leaves the contact to the tabs");
    edge(&mut s, 2, ContactPhase::Up, PointerKind::Touch, [start[0] + 13., start[1] + 5.], 30);
    edge(&mut s, 3, ContactPhase::Down, PointerKind::Touch, start, 40);
    assert_eq!(edge(&mut s, 3, ContactPhase::Move, PointerKind::Touch, [start[0], start[1] + 13.], 50).edge_cursor, Some("row-resize"));
}

#[test]
fn a_second_finger_or_blur_retires_the_edge() {
    let mut s = paint();
    let d = column_edge(&s);
    let start = [d.bounds.x - 20., 500.];
    edge(&mut s, 1, ContactPhase::Down, PointerKind::Touch, start, 0);
    edge(&mut s, 2, ContactPhase::Down, PointerKind::Touch, [start[0], start[1] + 100.], 5);
    assert!(edge(&mut s, 1, ContactPhase::Move, PointerKind::Touch, [start[0] - 20., start[1]], 10).edge_cursor.is_none(), "two fingers are not an edge swipe");
    let before = crate::durable_layout(&s.state.workspace.layout);
    edge(&mut s, 3, ContactPhase::Down, PointerKind::Pen, start, 100);
    edge(&mut s, 3, ContactPhase::Move, PointerKind::Pen, [start[0] - 30., start[1]], 110);
    s.frame(400_000_000, 0).unwrap();
    assert_ne!(crate::durable_layout(&s.state.workspace.layout), before);
    s.input(UiInput::Blur).unwrap();
    assert_eq!(crate::durable_layout(&s.state.workspace.layout), before, "blur cancels the resize");
    assert!(!edge(&mut s, 3, ContactPhase::Move, PointerKind::Pen, [start[0] - 60., start[1]], 120).handled);
}

#[test]
fn a_double_press_in_a_column_reach_resets_it_except_on_controls() {
    let mut s = paint();
    let d = column_edge(&s);
    let width = |s: &UiSession<Recorder>| s.layout(VIEW).groups.iter().find(|g| g.panels.contains(&Panel::Brushes)).unwrap().bounds.width;
    let initial = width(&s);
    s.dispatch(UiAction::DragDivider { id: d.id, phase: ContactPhase::Down, position: [d.bounds.x + 3., 500.], viewport: VIEW }).unwrap();
    s.dispatch(UiAction::DragDivider { id: d.id, phase: ContactPhase::Up, position: [d.bounds.x + 63., 500.], viewport: VIEW }).unwrap();
    assert!(width(&s) > initial + 30.);
    let d = column_edge(&s);
    let press = |contact, previous_position| UiInput::EdgeDoublePress { kind: PointerKind::Mouse, contact, previous_position, position: [d.bounds.x - 20., 500.], viewport: VIEW };
    assert!(!s.input(press(EdgeContact::Pickup, None)).unwrap().handled);
    assert!(!s.input(press(EdgeContact::Free, Some([800., 500.]))).unwrap().handled);
    assert!(width(&s) > initial + 30.);
    assert!(s.input(press(EdgeContact::Free, Some([d.bounds.x + d.bounds.width * 0.5, 400.]))).unwrap().handled);
    assert!((width(&s) - initial).abs() < 0.5);
}

#[test]
fn a_repeated_pending_down_uses_the_new_origin_and_kind() {
    let mut s = paint();
    let d = column_edge(&s);
    let start = [d.bounds.x - 20., 500.];
    assert!(edge(&mut s, 7, ContactPhase::Down, PointerKind::Touch, start, 0).edge_pending);
    let replacement = [start[0], start[1] + 80.];
    assert!(edge(&mut s, 7, ContactPhase::Down, PointerKind::Pen, replacement, 10).edge_pending);
    let reply = edge(&mut s, 7, ContactPhase::Move, PointerKind::Touch, start, 20);
    assert!(!reply.handled && !reply.edge_pending);
    let reply = edge(&mut s, 7, ContactPhase::Move, PointerKind::Pen, [replacement[0] - 6., replacement[1]], 30);
    assert!(reply.edge_pending && !reply.handled);
    assert!(edge(&mut s, 7, ContactPhase::Move, PointerKind::Pen, [replacement[0] - 20., replacement[1]], 40).handled);
}

#[test]
fn a_reused_active_id_cancels_the_lost_contact_before_starting_again() {
    for kind in [PointerKind::Mouse, PointerKind::Pen, PointerKind::Touch] {
        for on_edge in [false, true] {
            let mut s = paint();
            let d = column_edge(&s);
            let start = [d.bounds.x - 20., 500.];
            let before = crate::durable_layout(&s.state.workspace.layout);
            edge(&mut s, 7, ContactPhase::Down, kind, start, 0);
            assert!(edge(&mut s, 7, ContactPhase::Move, kind, [start[0] - 40., start[1]], 10).handled);
            s.frame(200_000_000, 0).unwrap();
            assert_ne!(crate::durable_layout(&s.state.workspace.layout), before);
            let replacement = if on_edge { start } else { [800., 500.] };
            let reply = edge(&mut s, 7, ContactPhase::Down, kind, replacement, 300);
            assert!(!reply.handled && reply.edge_cursor.is_none());
            assert_eq!(reply.edge_pending, on_edge, "{kind:?}");
            assert_eq!(crate::durable_layout(&s.state.workspace.layout), before);
            assert!(!s.command(CommandId::UndoWorkspace).enabled);
            if on_edge {
                assert!(edge(&mut s, 7, ContactPhase::Move, kind, [start[0] - 6., start[1]], 310).edge_pending);
                assert!(edge(&mut s, 7, ContactPhase::Move, kind, [start[0] - 20., start[1]], 320).handled);
                edge(&mut s, 7, ContactPhase::Cancel, kind, start, 330);
                assert_eq!(crate::durable_layout(&s.state.workspace.layout), before);
            }
        }
    }
}

#[test]
fn only_another_touch_retires_a_pending_contact() {
    for kind in [PointerKind::Mouse, PointerKind::Pen, PointerKind::Touch] {
        for second in [PointerKind::Mouse, PointerKind::Pen, PointerKind::Touch] {
            let mut s = paint();
            let d = column_edge(&s);
            let start = [d.bounds.x - 20., 500.];
            assert!(edge(&mut s, 7, ContactPhase::Down, kind, start, 0).edge_pending);
            let reply = edge(&mut s, 8, ContactPhase::Down, second, start, 10);
            assert!(!reply.handled && !reply.edge_pending);
            assert_eq!(reply.edge_retired, second == PointerKind::Touch);
            assert!(!edge(&mut s, 8, ContactPhase::Move, second, [start[0] - 20., start[1]], 20).handled);
            edge(&mut s, 8, ContactPhase::Cancel, second, start, 30);
            assert_eq!(edge(&mut s, 7, ContactPhase::Move, kind, [start[0] - 20., start[1]], 40).handled,
                second != PointerKind::Touch, "{kind:?} then {second:?}");
        }
    }
}

#[test]
fn blocked_workspace_samples_cancel_pending_and_active_edges() {
    for transition in [false, true] {
        for claimed in [false, true] {
            let mut s = paint();
            let d = column_edge(&s);
            let start = [d.bounds.x - 20., 500.];
            let before = crate::durable_layout(&s.state.workspace.layout);
            assert!(edge(&mut s, 7, ContactPhase::Down, PointerKind::Touch, start, 0).edge_pending);
            if claimed {
                assert!(edge(&mut s, 7, ContactPhase::Move, PointerKind::Touch, [start[0] - 40., start[1]], 10).handled);
                s.frame(200_000_000, 0).unwrap();
                assert_ne!(crate::durable_layout(&s.state.workspace.layout), before);
            }
            if transition { s.workspace_transition = true; } else { s.set_workspace_access(crate::WorkspaceAccess::OwnerLost); }
            let reply = edge(&mut s, 7, ContactPhase::Move, PointerKind::Touch, [start[0] - 80., start[1]], 300);
            assert!(!reply.handled && !reply.edge_pending && reply.edge_cursor.is_none());
            assert!(s.edge_contacts.active.is_none() && s.edge_contacts.pending.is_none());
            assert_eq!(crate::durable_layout(&s.state.workspace.layout), before);
            assert!(!edge(&mut s, 7, ContactPhase::Down, PointerKind::Touch, start, 310).edge_pending);
            s.workspace_transition = false;
            s.set_workspace_access(crate::WorkspaceAccess::Writable);
            assert!(!edge(&mut s, 7, ContactPhase::Move, PointerKind::Touch, [start[0] - 20., start[1]], 320).handled);
            assert!(edge(&mut s, 7, ContactPhase::Down, PointerKind::Touch, start, 330).edge_pending);
        }
    }
}

#[test]
fn a_pending_contact_cannot_resume_after_a_workspace_transition() {
    let mut s = paint();
    let d = column_edge(&s);
    let start = [d.bounds.x - 20., 500.];
    assert!(edge(&mut s, 7, ContactPhase::Down, PointerKind::Touch, start, 0).edge_pending);
    s.begin_workspace_transition().unwrap();
    s.end_workspace_transition();
    assert!(!edge(&mut s, 7, ContactPhase::Move, PointerKind::Touch, [start[0] - 20., start[1]], 10).handled);
    assert!(edge(&mut s, 7, ContactPhase::Down, PointerKind::Touch, start, 20).edge_pending);
}

#[test]
fn a_touch_on_a_warp_node_inside_the_work_area_never_holds_for_an_edge() {
    for scale in [1., 2.] {
        let mut s = paint();
        s.set_viewport(VIEW, VIEW.map(|v| (v * scale) as u32)).unwrap();
        let initial = s.layout(VIEW);
        s.dispatch(UiAction::MovePanel {
            panel: Panel::Navigator,
            target: DockTarget::Float {
                position: [initial.work_area.x + initial.work_area.width * 0.5 - 120., initial.work_area.y + 20.],
            },
            viewport: VIEW,
        }).unwrap();
        let layout = s.layout(VIEW);
        let float = layout.groups.iter().find(|g| g.floating && g.panels.contains(&Panel::Navigator)).unwrap().bounds;
        let point = [float.x + float.width * 0.5, float.y + float.height + 10.];
        assert!(layout.work_area.contains(point[0], point[1]));
        assert!(layout.edge_grab_at(point, PointerKind::Touch, EdgeContact::Free, s.finger_drawing()).is_some_and(|grab| grab.resizes(Axis::Vertical)));
        assert!(!s.object_touch_hit(point.map(|v| v * scale)));
        assert!(edge(&mut s, 1, ContactPhase::Down, PointerKind::Touch, point, 0).edge_pending);
        edge(&mut s, 1, ContactPhase::Cancel, PointerKind::Touch, point, 1);
        invoke(&mut s, CommandId::SelectAll);
        invoke(&mut s, CommandId::FillSelection);
        s.frame(1, 1).unwrap();
        invoke(&mut s, CommandId::ScaleRotate);
        invoke(&mut s, CommandId::TransformWarp);
        let node = s.transform_handle_points()[1];
        for axis in 0..2 {
            s.state.camera.translation[axis] += (point[axis] - node[axis]) * scale;
        }
        s.sync_camera();
        assert!(s.object_touch_hit(point.map(|v| v * scale)));
        let down = edge(&mut s, 2, ContactPhase::Down, PointerKind::Touch, point, 10);
        assert!(!down.edge_pending && !down.edge_select_on_release);
        let moved = edge(&mut s, 2, ContactPhase::Move, PointerKind::Touch, [point[0], point[1] - 24.], 20);
        assert!(!moved.edge_hold && !moved.handled);
        let physical = point.map(|v| v * scale);
        s.canvas_touch(3, ContactPhase::Down, physical, VIEW, true, 30_000_000, TouchCancelReason::Rollback).unwrap();
        let moved = s.canvas_touch(3, ContactPhase::Move, [physical[0], physical[1] - 24. * scale], VIEW, true, 40_000_000, TouchCancelReason::Rollback).unwrap();
        assert!(moved.edge_cursor.is_none(), "the canvas retains its warp node during real touch routing");
        s.canvas_touch(3, ContactPhase::Cancel, physical, VIEW, true, 50_000_000, TouchCancelReason::Rollback).unwrap();
    }
}

#[test]
fn a_routed_canvas_touch_drags_the_border_only_after_single_contact_normal_motion() {
    for scale in [1., 2.] {
        let mut session = paint();
        session.set_viewport(VIEW, VIEW.map(|v| (v * scale) as u32)).unwrap();
        let divider = column_edge(&session);
        let start = [divider.bounds.x + divider.bounds.width + 16., 500.];
        assert!(session.layout(VIEW).work_area.contains(start[0], start[1]));
        let sample = |s: &mut UiSession<Recorder>, phase, point: [f32; 2], solo, ms| {
            s.canvas_touch(3, phase, point.map(|v| v * scale), VIEW, solo, ms * 1_000_000_u64, TouchCancelReason::Rollback).unwrap()
        };
        for (dx, dy, eligible, claimed) in [(2., 48., true, false), (48., 0., false, false), (48., 0., true, true)] {
            let before = column_edge(&session).bounds.x;
            sample(&mut session, ContactPhase::Down, start, true, 1);
            let end = [start[0] + dx, start[1] + dy];
            let movement = sample(&mut session, ContactPhase::Move, end, eligible, 10);
            assert_eq!(movement.edge_cursor.is_some(), claimed, "scale={scale}, motion={dx},{dy}, solo={eligible}");
            sample(&mut session, ContactPhase::Up, end, eligible, 200);
            assert_eq!(column_edge(&session).bounds.x != before, claimed);
        }
    }
}

#[test]
fn pending_edge_follows_its_original_dock_across_unrelated_edits_and_retires_on_replacement() {
    let mut s = paint();
    let d = column_edge(&s);
    let origin = [d.bounds.x + d.bounds.width + 16., 500.];
    let end = [origin[0] + 40., origin[1]];
    let revision = s.edge_workspace_revision();
    assert!(edge(&mut s, 6, ContactPhase::Down, PointerKind::Touch, origin, 1).edge_pending);
    let previous = s.workspace_model_revision();
    s.dispatch(UiAction::SetBrushSize { value: 37. }).unwrap();
    s.dispatch(UiAction::SetColor { rgba: [0.2, 0.6, 0.1, 1.] }).unwrap();
    assert_ne!(s.workspace_model_revision(), previous);
    assert_eq!(s.edge_workspace_revision(), revision);
    assert_eq!(edge(&mut s, 6, ContactPhase::Move, PointerKind::Touch, end, 20).edge_cursor, Some("col-resize"));
    edge(&mut s, 6, ContactPhase::Cancel, PointerKind::Touch, end, 21);
    assert!(edge(&mut s, 7, ContactPhase::Down, PointerKind::Touch, origin, 22).edge_pending);
    s.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group: s.state().workspace.layout.panel_group(Panel::Brushes).unwrap(), collapsed: true } }).unwrap();
    assert_ne!(s.edge_workspace_revision(), revision);
    assert!(!edge(&mut s, 7, ContactPhase::Move, PointerKind::Touch, end, 30).handled);
}

const TABLET_VIEW: [f32; 2] = [1280., 800.];

fn tablet_paint() -> UiSession<Recorder> {
    let mut s = session(Platform::Ios);
    s.set_device_class(DeviceClass::Tablet);
    let mut layout = WorkspacePreset::Illustrator.layout(Platform::Ios);
    layout.open_default_columns(Platform::Ios);
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(crate::WorkspaceState {
        layout, ..Default::default()
    }) }).unwrap();
    s.set_viewport(TABLET_VIEW, [1280, 800]).unwrap();
    s
}

fn top_toolbar_divider(s: &UiSession<Recorder>, viewport: [f32; 2]) -> Divider {
    s.layout(viewport)
        .dividers
        .into_iter()
        .find(|d| d.band && d.axis == Axis::Vertical)
        .unwrap()
}

fn layers_column_divider(s: &UiSession<Recorder>, viewport: [f32; 2]) -> Divider {
    let r = s.layout(viewport);
    let layers = r.groups.iter().find(|g| g.panels.contains(&Panel::Layers)).unwrap().bounds;
    r.dividers
        .into_iter()
        .find(|d| d.axis == Axis::Horizontal && (d.bounds.x + d.bounds.width - layers.x).abs() < 0.5)
        .unwrap()
}

#[test]
fn tablet_paint_finger_draw_at_top_canvas_starts_lasso_not_edge_grab() {
    for (mode, pen_seen) in [(FingerDrawing::On, false), (FingerDrawing::Auto, false)] {
        let mut s = tablet_paint();
        s.state.settings.finger_drawing = mode;
        s.state.settings.pen_seen = pen_seen;
        assert!(s.finger_drawing());
        invoke(&mut s, CommandId::Lasso);

        let before = s.layout(TABLET_VIEW);
        let top = before.groups.iter().find(|g| g.panels.contains(&Panel::Commands)).unwrap().bounds;
        assert!(before.work_area.contains(772., 90.));

        let down = finger(&mut s, 1, ContactPhase::Down, [772., 90.], 10);
        assert!(down.paint && s.edge_contacts.pending.is_none() && !down.edge_hold, "{mode:?}: finger Down at (772, 90) must start Lasso, not edge grab");
        let mv1 = finger(&mut s, 1, ContactPhase::Move, [772., 180.], 20);
        assert!(mv1.paint && mv1.edge_cursor.is_none() && !mv1.edge_hold, "{mode:?}: downward drag must not grab top band");
        let mv2 = finger(&mut s, 1, ContactPhase::Move, [830., 180.], 30);
        assert!(mv2.paint && mv2.edge_cursor.is_none());
        finger(&mut s, 1, ContactPhase::Up, [830., 180.], 40);
        s.frame(50_000_000, 50_000_000).unwrap();

        let after = s.layout(TABLET_VIEW);
        let after_top = after.groups.iter().find(|g| g.panels.contains(&Panel::Commands)).unwrap().bounds;
        assert_eq!(after_top.height, top.height, "{mode:?}: top toolbar height must not change");
        assert!(s.engine.document().working.selection.is_some(), "{mode:?}: finger drag at (772, 90) must commit Lasso");
    }
}

fn finger(s: &mut UiSession<Recorder>, id: u64, phase: ContactPhase, pos: [f32; 2], ms: u64) -> InputReply {
    let time_ns = ms * 1_000_000;
    let reply = s.canvas_touch(id, phase, pos, TABLET_VIEW, true, time_ns, TouchCancelReason::Rollback).unwrap();
    if reply.paint {
        s.pen(PenEvent {
            device_id: 1000 + id,
            sequence: ms,
            timestamp_ns: time_ns,
            surface_position: layer_core::Point { x: pos[0], y: pos[1] },
            tool: layer_engine::ToolKind::Finger,
            phase: pen_phase(phase),
            ..event(s, ms, pen_phase(phase), 1.)
        });
    }
    reply
}

fn finger_path(s: &mut UiSession<Recorder>, points: &[[f32; 2]], ms: u64) -> Vec<InputReply> {
    let last = points.len();
    let mut replies: Vec<_> = points.iter().enumerate().map(|(i, point)| {
        finger(s, 1, if i == 0 { ContactPhase::Down } else { ContactPhase::Move }, *point, ms + i as u64 * 16)
    }).collect();
    let up = ms + last as u64 * 16;
    replies.push(finger(s, 1, ContactPhase::Up, points[last - 1], up));
    for tick in 1..=16 { s.frame((up + tick * 16) * 1_000_000, (up + tick * 16) * 1_000_000).unwrap(); }
    replies
}

fn drawing_tablet() -> UiSession<Recorder> {
    let mut s = tablet_paint();
    assert!(s.finger_drawing());
    invoke(&mut s, CommandId::Pen);
    s
}

fn layers_width(s: &UiSession<Recorder>) -> f32 {
    s.layout(TABLET_VIEW).groups.iter().find(|g| g.panels.contains(&Panel::Layers)).unwrap().bounds.width
}

fn center_x(divider: &Divider) -> f32 { divider.bounds.x + divider.bounds.width * 0.5 }

fn collapsed(s: &UiSession<Recorder>, panel: Panel) -> bool {
    !s.layout(TABLET_VIEW).groups.iter().any(|g| g.panels.contains(&panel))
}

#[test]
fn a_drawing_finger_closes_a_column_by_crossing_its_edge_and_leaves_no_ink() {
    for reach in [1., 20., 35.] {
        let mut s = drawing_tablet();
        let checkpoint = s.engine.checkpoint();
        let line = center_x(&layers_column_divider(&s, TABLET_VIEW));
        let start = [line - WORKSPACE_SPACING * 0.5 - reach, 400.];
        assert!(s.layout(TABLET_VIEW).work_area.contains(start[0], start[1]));
        let short = start[0] + (line - start[0]) * 0.8;
        let replies = finger_path(&mut s, &[start, [short, 401.], [line + 13., 402.], [line + 120., 402.], [line + 260., 402.]], 1000);
        assert!(replies[0].paint && replies[1].paint && replies[1].edge_cursor.is_none(), "{reach}: ink flows until the finger crosses the edge");
        assert!(replies[2].cancel_paint && replies[2].edge_cursor == Some("col-resize"), "{reach}: crossing hands the finger to the edge");
        assert!(replies[2..].iter().all(|reply| !reply.paint), "{reach}");
        assert!(collapsed(&s, Panel::Layers), "{reach}: the swipe closes the column");
        assert_eq!((s.engine.metrics().committed_strokes, s.engine.checkpoint()), (0, checkpoint), "{reach}: no ink or undo step remains");
    }
}

#[test]
fn a_drawing_finger_beside_a_column_keeps_every_stroke_that_stays_on_the_canvas() {
    let line = center_x(&layers_column_divider(&drawing_tablet(), TABLET_VIEW));
    let x = line - 23.;
    for (name, path) in [
        ("short toward the edge", vec![[x, 400.], [x + 14., 400.]]),
        ("away", vec![[x, 400.], [x - 14., 400.], [x - 200., 400.]]),
        ("toward, then back", vec![[x, 400.], [x + 14., 400.], [x - 60., 400.], [line + 40., 400.]]),
        ("along the edge", vec![[x, 400.], [x, 440.], [x, 600.]]),
        ("diagonal across the edge", vec![[x, 400.], [x + 14., 414.], [line + 40., 463.]]),
        ("from beyond the reach", vec![[line - WORKSPACE_SPACING * 0.5 - 37., 400.], [line - 10., 400.], [line + 60., 400.]]),
    ] {
        let mut s = drawing_tablet();
        let width = layers_width(&s);
        let replies = finger_path(&mut s, &path, 1000);
        assert!(replies.iter().all(|reply| reply.paint && !reply.edge_hold && reply.edge_cursor.is_none()), "{name}: every sample reaches the brush");
        assert_eq!((s.engine.metrics().committed_strokes, layers_width(&s)), (1, width), "{name}");
    }
}

#[test]
fn a_drawing_finger_paints_into_edges_that_cannot_close() {
    let mut s = drawing_tablet();
    s.dispatch(UiAction::MovePanel { panel: Panel::Toolbar, target: DockTarget::Edge { edge: Edge::Left, outer: false }, viewport: TABLET_VIEW }).unwrap();
    let r = s.layout(TABLET_VIEW);
    let tools = r.groups.iter().find(|g| g.panels.contains(&Panel::Toolbar)).unwrap().bounds;
    let tools_line = center_x(r.dividers.iter().find(|d| d.band && d.axis == Axis::Horizontal && (d.bounds.x - tools.x - tools.width).abs() < 0.5).unwrap());
    let line = center_x(&layers_column_divider(&s, TABLET_VIEW));
    finger_path(&mut s, &[[line - 23., 400.], [line + 40., 400.], [line + 260., 400.]], 100);
    assert!(collapsed(&s, Panel::Layers));
    let r = s.layout(TABLET_VIEW);
    let strip = r.collapsed.iter().find(|c| c.open.is_none() && c.bounds.x > r.work_area.x).unwrap().bounds;
    let before = crate::durable_layout(&s.state.workspace.layout);
    for (strokes, from, to) in [(1, strip.x - 24., strip.x + 60.), (2, tools_line + 23., tools_line - 40.)] {
        assert!(r.work_area.contains(from, 400.), "{from}");
        let replies = finger_path(&mut s, &[[from, 400.], [(from + to) * 0.5, 400.], [to, 400.]], strokes * 1000);
        assert!(replies.iter().all(|reply| reply.paint && reply.edge_cursor.is_none()), "stroke {strokes}");
        assert_eq!(s.engine.metrics().committed_strokes, strokes);
    }
    assert_eq!(crate::durable_layout(&s.state.workspace.layout), before);
}

#[test]
fn a_drawing_finger_paints_under_a_floating_panel_it_approaches() {
    let mut s = drawing_tablet();
    let area = s.layout(TABLET_VIEW).work_area;
    s.dispatch(UiAction::MovePanel {
        panel: Panel::Layers, target: DockTarget::Float { position: [area.x + 300., area.y + 80.] }, viewport: TABLET_VIEW,
    }).unwrap();
    let floating = |s: &UiSession<Recorder>| s.layout(TABLET_VIEW).groups.into_iter().find(|g| g.floating).unwrap().bounds;
    let b = floating(&s);
    let (middle, bottom) = ([b.x + b.width * 0.5, b.y + b.height * 0.5], b.y + b.height);
    for (strokes, [x, y], [dx, dy]) in [(1, [b.x - 20., middle[1]], [1., 0.]), (2, [middle[0], bottom + 20.], [0., -1.]), (3, [b.x - 20., bottom + 20.], [1., -1.])] {
        let replies = finger_path(&mut s, &[0., 14., 30., 50.].map(|d| [x + dx * d, y + dy * d]), strokes * 1000);
        assert!(replies.iter().all(|reply| reply.paint && !reply.edge_hold), "stroke {strokes}");
        assert_eq!((s.engine.metrics().committed_strokes, floating(&s)), (strokes, b));
    }
}

#[test]
fn a_held_eyedropper_beside_a_column_keeps_the_finger() {
    for (mode, timer) in [(FingerDrawing::On, true), (FingerDrawing::On, false), (FingerDrawing::Off, true), (FingerDrawing::Off, false)] {
        let mut s = drawing_tablet();
        s.state.settings.finger_drawing = mode;
        let width = layers_width(&s);
        let line = center_x(&layers_column_divider(&s, TABLET_VIEW));
        finger(&mut s, 1, ContactPhase::Down, [line - 23., 400.], 1000);
        if timer { for ms in (1016..2200).step_by(16) { s.frame(ms * 1_000_000, ms * 1_000_000).unwrap(); } }
        let moved = finger(&mut s, 1, ContactPhase::Move, [line + 40., 400.], 2216);
        assert!(moved.edge_cursor.is_none() && s.eyedropper.picking.touch == Some(1),
            "{mode:?}, timer frame {timer}: the edge never takes a finger that is picking a color");
        finger(&mut s, 1, ContactPhase::Up, [line + 40., 400.], 2232);
        assert_eq!(layers_width(&s), width, "{mode:?}, timer frame {timer}");
    }
}

#[test]
fn a_drawing_finger_moving_the_crop_across_a_column_edge_keeps_the_crop() {
    for steps in [&[14., 40., 80.][..], &[60., 80.]] {
        let mut s = drawing_tablet();
        invoke(&mut s, CommandId::Crop);
        let area = s.layout(TABLET_VIEW).work_area;
        s.multi_touch_gesture([area.x + area.width * 0.5, 400.], [0., 0.], 6., 0.).unwrap();
        let (width, line) = (layers_width(&s), center_x(&layers_column_divider(&s, TABLET_VIEW)));
        let frame = s.operation.crop.as_ref().unwrap().frame();
        finger(&mut s, 1, ContactPhase::Down, [line - 23., 400.], 1000);
        for (i, step) in steps.iter().enumerate() {
            let moved = finger(&mut s, 1, ContactPhase::Move, [line - 23. + step, 400.], 1016 + i as u64 * 16);
            assert!(moved.edge_cursor.is_none() && s.operation.dragging(), "{steps:?} at {step}");
        }
        finger(&mut s, 1, ContactPhase::Up, [line - 23. + 80., 400.], 1100);
        assert_eq!(layers_width(&s), width);
        assert_ne!(s.operation.crop.as_ref().unwrap().frame(), frame);
    }
}

#[test]
fn top_and_bottom_toolbar_only_bands_are_fixed_and_ignore_drag_or_nudge() {
    let mut s = tablet_paint();
    let d = top_toolbar_divider(&s, TABLET_VIEW);
    assert!(d.fixed, "top toolbar band divider must be fixed");
    let group = s.layout(TABLET_VIEW).groups.into_iter().find(|g| g.panels.contains(&Panel::Commands)).unwrap();
    assert_eq!(group.bounds.height, TILE_SIZE, "one tile row plus zero standalone chrome");

    let start = [d.bounds.x + d.bounds.width * 0.5, d.bounds.y + d.bounds.height * 0.5];
    let dragged = [start[0], start[1] + 120.];
    let before = crate::durable_layout(&s.state.workspace.layout);
    s.dispatch(UiAction::DragDivider { id: d.id, phase: ContactPhase::Down, position: start, viewport: TABLET_VIEW }).unwrap();
    s.dispatch(UiAction::DragDivider { id: d.id, phase: ContactPhase::Move, position: dragged, viewport: TABLET_VIEW }).unwrap();
    s.dispatch(UiAction::DragDivider { id: d.id, phase: ContactPhase::Up, position: dragged, viewport: TABLET_VIEW }).unwrap();
    assert_eq!(crate::durable_layout(&s.state.workspace.layout), before, "dragging top toolbar divider must do nothing");
    assert!(!s.command(CommandId::UndoWorkspace).enabled);
    s.dispatch(UiAction::NudgeDivider { id: d.id, forward: true, viewport: TABLET_VIEW }).unwrap();
    assert_eq!(crate::durable_layout(&s.state.workspace.layout), before, "nudging top toolbar divider must do nothing");
    let after = s.layout(TABLET_VIEW).groups.into_iter().find(|g| g.panels.contains(&Panel::Commands)).unwrap();
    assert_eq!(after.bounds.height, TILE_SIZE);

    s.dispatch(UiAction::MovePanel {
        panel: Panel::Commands,
        target: DockTarget::Edge { edge: Edge::Bottom, outer: true },
        viewport: TABLET_VIEW,
    }).unwrap();
    let bottom_d = top_toolbar_divider(&s, TABLET_VIEW);
    assert!(bottom_d.fixed, "bottom toolbar band divider must also be fixed");
    let bottom_group = s.layout(TABLET_VIEW).groups.into_iter().find(|g| g.panels.contains(&Panel::Commands)).unwrap();
    assert_eq!(bottom_group.bounds.height, TILE_SIZE);
}

#[test]
fn narrow_window_wraps_top_toolbar_band_to_two_rows_and_height_follows() {
    let mut s = tablet_paint();
    let wide = s.layout(TABLET_VIEW).groups.into_iter().find(|g| g.panels.contains(&Panel::Commands)).unwrap();
    assert_eq!(wide.bounds.height, TILE_SIZE);

    let narrow_vp = [900., 800.];
    s.set_viewport(narrow_vp, [900, 800]).unwrap();
    let narrow = s.layout(narrow_vp).groups.into_iter().find(|g| g.panels.contains(&Panel::Commands)).unwrap();
    let two_rows = 2.0 * TILE_SIZE + TileStyle::Small.gap();
    assert_eq!(narrow.bounds.height, two_rows, "two wrapped tile rows at narrow width");
    let tiles = narrow.tiles.as_ref().unwrap();
    let min_y = tiles.tiles.iter().map(|t| t.y).fold(f32::INFINITY, f32::min);
    let max_y = tiles.tiles.iter().map(|t| t.y).fold(f32::NEG_INFINITY, f32::max);
    assert!(max_y > min_y + TILE_SIZE * 0.5, "tiles actually wrapped onto a second row");
    assert!(top_toolbar_divider(&s, narrow_vp).fixed);

    s.set_viewport(TABLET_VIEW, [1280, 800]).unwrap();
    let restored = s.layout(TABLET_VIEW).groups.into_iter().find(|g| g.panels.contains(&Panel::Commands)).unwrap();
    assert_eq!(restored.bounds.height, TILE_SIZE, "height returns to one row when widened");
}

#[test]
fn layers_column_resizes_by_mouse_and_panel_side_finger_and_side_toolbar_keeps_width_drag() {
    let mut s = tablet_paint();
    s.state.settings.finger_drawing = FingerDrawing::On;
    assert!(s.finger_drawing());

    let d = layers_column_divider(&s, TABLET_VIEW);
    assert!(!d.fixed);
    let before = layers_width(&s);
    let mid = [d.bounds.x + d.bounds.width * 0.5, 400.];
    s.dispatch(UiAction::DragDivider { id: d.id, phase: ContactPhase::Down, position: mid, viewport: TABLET_VIEW }).unwrap();
    s.dispatch(UiAction::DragDivider { id: d.id, phase: ContactPhase::Move, position: [mid[0] - 50., 400.], viewport: TABLET_VIEW }).unwrap();
    s.dispatch(UiAction::DragDivider { id: d.id, phase: ContactPhase::Up, position: [mid[0] - 50., 400.], viewport: TABLET_VIEW }).unwrap();
    let after_mouse = layers_width(&s);
    assert!(after_mouse > before + 20., "Layers column resizes by mouse: {before} -> {after_mouse}");

    let d = layers_column_divider(&s, TABLET_VIEW);
    let panel_side = [d.bounds.x + d.bounds.width + 20., 400.];
    assert!(!s.layout(TABLET_VIEW).work_area.contains(panel_side[0], panel_side[1]));
    let down = s.input(UiInput::EdgeContact {
        id: 5, phase: ContactPhase::Down, kind: PointerKind::Touch, contact: EdgeContact::Free,
        position: panel_side, viewport: TABLET_VIEW, time_ns: 0,
    }).unwrap();
    assert!(down.edge_pending, "panel-side touch grabs Layers edge even with finger drawing on");
    let mv = s.input(UiInput::EdgeContact {
        id: 5, phase: ContactPhase::Move, kind: PointerKind::Touch, contact: EdgeContact::Free,
        position: [panel_side[0] - 40., 400.], viewport: TABLET_VIEW, time_ns: 20_000_000,
    }).unwrap();
    assert_eq!(mv.edge_cursor, Some("col-resize"));
    s.frame(250_000_000, 0).unwrap();
    s.input(UiInput::EdgeContact {
        id: 5, phase: ContactPhase::Up, kind: PointerKind::Touch, contact: EdgeContact::Free,
        position: [panel_side[0] - 40., 400.], viewport: TABLET_VIEW, time_ns: 260_000_000,
    }).unwrap();
    assert!(layers_width(&s) > after_mouse + 10., "panel-side finger drag resizes Layers column");

    let r = s.layout(TABLET_VIEW);
    let side_tools = r.groups.iter().find(|g| g.panels.contains(&Panel::Toolbar)).unwrap().bounds;
    let side_d = r.dividers.iter().find(|d| d.band && d.axis == Axis::Horizontal && (d.bounds.x - side_tools.x - side_tools.width).abs() < 0.5).unwrap().clone();
    assert!(!side_d.fixed, "side toolbar column keeps its width drag");
    let side_start = [side_d.bounds.x + side_d.bounds.width * 0.5, side_tools.y + 40.];
    s.dispatch(UiAction::DragDivider { id: side_d.id, phase: ContactPhase::Down, position: side_start, viewport: TABLET_VIEW }).unwrap();
    s.dispatch(UiAction::DragDivider { id: side_d.id, phase: ContactPhase::Move, position: [side_start[0] + TILE_SIZE + 8., side_start[1]], viewport: TABLET_VIEW }).unwrap();
    s.dispatch(UiAction::DragDivider { id: side_d.id, phase: ContactPhase::Up, position: [side_start[0] + TILE_SIZE + 8., side_start[1]], viewport: TABLET_VIEW }).unwrap();
    let wider = s.layout(TABLET_VIEW).groups.into_iter().find(|g| g.panels.contains(&Panel::Toolbar)).unwrap().bounds;
    assert!(wider.width > side_tools.width + 20., "side toolbar column width still drags wider");
}

#[test]
fn non_drawing_finger_twenty_dp_inside_canvas_still_grabs_layers_edge() {
    for (mode, pen_seen) in [
        (FingerDrawing::Off, false),
        (FingerDrawing::MoveCanvas, false),
        (FingerDrawing::Auto, true),
    ] {
        let mut s = tablet_paint();
        s.state.settings.finger_drawing = mode;
        s.state.settings.pen_seen = pen_seen;
        assert!(!s.finger_drawing());

        let d = layers_column_divider(&s, TABLET_VIEW);
        let start = [d.bounds.x - 20., 400.];
        assert!(s.layout(TABLET_VIEW).work_area.contains(start[0], start[1]));
        let before = s.layout(TABLET_VIEW).groups.into_iter().find(|g| g.panels.contains(&Panel::Layers)).unwrap().bounds.width;
        s.canvas_touch(9, ContactPhase::Down, start, TABLET_VIEW, true, 10_000_000, TouchCancelReason::Rollback).unwrap();
        assert!(s.edge_contacts.pending.is_some(), "{mode:?} pen_seen={pen_seen}: finger 20 dp inside canvas grabs Layers edge");
        let mv = s.canvas_touch(9, ContactPhase::Move, [start[0] - 40., 400.], TABLET_VIEW, true, 20_000_000, TouchCancelReason::Rollback).unwrap();
        assert_eq!(mv.edge_cursor, Some("col-resize"), "{mode:?} pen_seen={pen_seen}");
        s.frame(250_000_000, 0).unwrap();
        s.canvas_touch(9, ContactPhase::Up, [start[0] - 40., 400.], TABLET_VIEW, true, 260_000_000, TouchCancelReason::Rollback).unwrap();
        let after = s.layout(TABLET_VIEW).groups.into_iter().find(|g| g.panels.contains(&Panel::Layers)).unwrap().bounds.width;
        assert!(after > before + 10., "{mode:?} pen_seen={pen_seen}: Layers resized {before} -> {after}");
    }
}

#[test]
fn saved_workspace_with_tall_top_toolbar_band_loads_at_fitted_height() {
    let mut legacy_ws = crate::WorkspaceState {
        layout: WorkspacePreset::Illustrator.layout(Platform::Ios),
        ..Default::default()
    };
    let top_band = legacy_ws
        .layout
        .bands
        .iter_mut()
        .find(|b| b.edge == Edge::Top && b.alignment.is_none())
        .unwrap();
    top_band.extent = 240.0;
    let json = serde_json::to_string(&legacy_ws).unwrap();
    let loaded: crate::WorkspaceState = serde_json::from_str(&json).unwrap();
    loaded.layout.validate().unwrap();

    let mut s = tablet_paint();
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(loaded) }).unwrap();
    let group = s.layout(TABLET_VIEW).groups.into_iter().find(|g| g.panels.contains(&Panel::Commands)).unwrap();
    assert_eq!(group.bounds.height, TILE_SIZE, "saved tall band extent is ignored for top toolbar-only band");
    assert!(top_toolbar_divider(&s, TABLET_VIEW).fixed);
}

#[test]
fn fill_tools_from_search_under_the_eyedropper_moves_on_from_the_saved_fill_tool() {
    let mut s = tablet_paint();
    s.dispatch(UiAction::Invoke { command: CommandId::QuickMask }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::Fill }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::Eyedropper }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
    let initial_top = s.state().command_search.as_ref().unwrap().results.first().map(|d| d.id.clone());
    s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Query { text: "Fill Tools".into() } }).unwrap();
    let cycle = s.state().command_search.as_ref().unwrap().results.iter()
        .find(|d| d.id.contains("cycle_tool") && d.id.contains("fill"))
        .expect("Cycle Fill in Command Search")
        .clone();
    assert!(cycle.enabled, "Fill Tools result must be enabled while Eyedropper is idle");
    assert_ne!(initial_top.as_deref(), Some(cycle.id.as_str()));
    assert!(s.state().layer_tools.tool.picks_color(), "Eyedropper must be active before Execute");
    assert!(matches!(s.eyedropper.picking.previous, Some(LayerCanvasTool::Region { fill: true, .. })),
        "Eyedropper must hold Fill as its saved tool before Execute");

    s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Execute { id: cycle.id.clone(), value: None } }).unwrap();
    assert!(s.state().command_search.is_none(), "Fill Tools must close Command Search");
    assert!(s.eyedropper.picking.previous.is_none(), "Fill Tools must cancel Eyedropper");
    assert_eq!(s.state().layer_tools.tool, LayerCanvasTool::LassoFill,
        "Fill Tools after Eyedropper with saved Fill must advance to LassoFill");
    assert!(s.state().layer_tools.mask_editing.is_none(),
        "Fill Tools advancing to LassoFill must exit Quick Mask");
    s.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
    assert_eq!(
        s.state().command_search.as_ref().unwrap().results.first().map(|d| d.id.as_str()),
        Some(cycle.id.as_str()),
        "Fill Tools must record search recent",
    );
    s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Close }).unwrap();

    s.dispatch(UiAction::Invoke { command: CommandId::QuickMask }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::Brush }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::Eyedropper }).unwrap();
    s.dispatch(UiAction::CycleTool { family: crate::ToolFamily::Fill }).unwrap();
    assert!(s.eyedropper.picking.previous.is_none());
    assert!(matches!(s.state().layer_tools.tool, LayerCanvasTool::Region { fill: true, .. }),
        "with Brush saved under Eyedropper, Fill Tools goes to ordinary Fill");
    assert!(s.state().layer_tools.mask_editing.is_some());
}

#[test]
fn a_claimed_back_handoff_pinches_without_painting() {
    let ms = 1_000_000u64;
    let vp = [390.0, 844.0];
    let mut s = session(Platform::Ios);
    s.set_viewport(vp, [390, 844]).unwrap();
    s.state.settings.finger_drawing = FingerDrawing::On;
    let cam0 = s.state.camera.clone();
    let seq = [
        (1u64, ContactPhase::Down, [4.0, 400.0], 50 * ms),
        (1, ContactPhase::Move, [12.0, 400.0], 80 * ms),
        (2, ContactPhase::Down, [240.0, 400.0], 90 * ms),
        (1, ContactPhase::Move, [22.0, 400.0], 110 * ms),
        (2, ContactPhase::Move, [340.0, 400.0], 114 * ms),
        (1, ContactPhase::Up, [22.0, 400.0], 130 * ms),
        (2, ContactPhase::Up, [340.0, 400.0], 134 * ms),
    ];
    for (id, phase, pos, t) in seq {
        s.canvas_touch(id, phase, pos, vp, false, t, TouchCancelReason::Rollback).unwrap();
    }
    assert_eq!(s.engine.metrics().committed_strokes, 0, "handoff pinch must not paint a stroke");
    assert!((s.state.camera.zoom - cam0.zoom).abs() > 0.05,
        "handoff pinch must zoom camera: before={} after={}", cam0.zoom, s.state.camera.zoom);
}

#[test]
fn fill_with_drawing_off_navigation_only_chord_starts_no_region_request() {
    let ms = 1_000_000u64;
    let vp = [390.0, 844.0];
    let mut s = session(Platform::Android);
    s.set_viewport(vp, [390, 844]).unwrap();
    s.state.settings.finger_drawing = FingerDrawing::MoveCanvas;
    s.dispatch(UiAction::Invoke { command: CommandId::Fill }).unwrap();
    assert!(matches!(s.state().layer_tools.tool, LayerCanvasTool::Region { fill: true, .. }));
    let cam0 = s.state.camera.clone();
    let seq = [
        (1u64, ContactPhase::Down, [120.0, 260.0], 10 * ms),
        (2, ContactPhase::Down, [200.0, 260.0], 40 * ms),
        (1, ContactPhase::Move, [80.0, 260.0], 60 * ms),
        (2, ContactPhase::Move, [260.0, 260.0], 60 * ms),
        (1, ContactPhase::Up, [80.0, 260.0], 80 * ms),
        (2, ContactPhase::Up, [260.0, 260.0], 80 * ms),
    ];
    for (id, phase, pos, t) in seq {
        let reply = s.canvas_touch_nav(id, phase, pos, vp, false, true, t, TouchCancelReason::Rollback, &[]).unwrap();
        assert!(!reply.paint);
    }
    assert!(s.renderer_mut().region_requests.is_empty());
    assert!((s.state.camera.zoom - cam0.zoom).abs() > 0.05);
}

#[test]
fn r3_item5_exclusions_match_exact_hit_geometry_and_skip_without_phone_edge() {
    use layer_core::authored::vector::{Anchor, Cap, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Stroke, Style, Subpath, VectorObject};
    use std::sync::Arc;

    let vp = [390.0, 844.0];
    let mut s = session(Platform::Android);
    s.set_viewport(vp, [390, 844]).unwrap();

    s.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "vignette".into() } }).unwrap();
    let center = s.filter_handle_overlay().expect("vignette handle").handles[0].logical;
    let diag = [center[0] + 16.0, center[1] + 16.0];
    let inside = [center[0] + 20.0, center[1]];
    assert!(!s.object_touch_hit(diag));
    assert!(s.object_touch_hit(inside));
    let filter_hits = s.canvas_object_hits().expect("vignette hit snapshot");
    assert!(!filter_hits.contains(diag), "22.6pt diagonal point outside the 22pt finger zone must not hit");
    assert!(filter_hits.contains(inside), "20pt point inside the 22pt finger zone must hit");

    let snap = UiSnapshot::from_state(s.state(), UiChange::default(), 0);
    let published = snap.publish_session(&mut s, UiChange::default(), 0);
    assert!(published.phone_sheet_edge_revision.is_none());
    assert!(published.canvas_object_hits.is_none(), "snapshot must skip hits when no phone sheet edge is open");

    let _ = s.discard_trial();
    s.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
    s.state.camera.zoom = 1.0;
    s.state.camera.rotation = 0.0;
    s.state.camera.translation = [0.0, 0.0];
    s.sync_camera();

    s.dispatch(UiAction::Invoke { command: CommandId::NewVectorLayer }).unwrap();
    let vlayer = s.engine.document().working.occurrence.expect("vector layer");
    for (label, cap, pt, expected_hit) in [
        ("square_cap_(218,417)", Cap::Square, [218.0, 417.0], true),
        ("butt_cap_(217,432)", Cap::Butt, [217.0, 432.0], false),
        ("round_cap_(217,432)", Cap::Round, [217.0, 432.0], true),
    ] {
        let geometry = PathGeometry::new(vec![Subpath::new(&[
            Anchor::corner([100.0, 432.0]),
            Anchor::corner([200.0, 432.0]),
        ], false)]).unwrap();
        let stroke = Stroke { cap, ..Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 20.0) };
        let path = Record::Path(PathItem::new(
            ItemId(1),
            Arc::new(geometry),
            Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])),
        ));
        let edit = s.engine.document().vector_object_edit(vlayer, VectorObject::from_records(vec![path])).unwrap();
        s.layer_edit(edit).unwrap();
        let mut working = s.engine.document().working.clone();
        working.vector_items = None;
        s.layer_edit(layer_core::Edit::Working(working)).unwrap();
        let hits = s.canvas_object_hits().expect("vector hit snapshot");
        assert_eq!(s.object_touch_hit(pt), expected_hit, "{label}: object_touch_hit");
        assert_eq!(hits.contains(pt), expected_hit, "{label}: SharedHitTest::contains");
    }

    s.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
    let sel = rectangle([100.0, 400.0, 200.0, 480.0]);
    for (label, inverted, pt, expected_hit) in [
        ("ordinary_sel_(200,432)", false, [200.0, 432.0], false),
        ("inverted_sel_(200,432)", true, [200.0, 432.0], true),
        ("ordinary_sel_(199,432)", false, [199.0, 432.0], true),
        ("inverted_sel_(199,432)", true, [199.0, 432.0], false),
    ] {
        let mut working = s.engine.document().working.clone();
        working.selection = Some(layer_core::Selection { inverted, ..sel.clone() });
        s.layer_edit(layer_core::Edit::Working(working)).unwrap();
        let hits = s.canvas_object_hits().expect("selection hit snapshot");
        assert_eq!(s.object_touch_hit(pt), expected_hit, "{label}: object_touch_hit");
        assert_eq!(hits.contains(pt), expected_hit, "{label}: SharedHitTest::contains");
    }

    let mut working = s.engine.document().working.clone();
    working.selection = Some(layer_core::Selection { inverted: true, ..sel.clone() });
    s.layer_edit(layer_core::Edit::Working(working)).unwrap();
    let map = s.document_to_logical();
    let hole_center = map(layer_core::Point { x: 150.0, y: 440.0 });
    let outside_sel = map(layer_core::Point { x: 50.0, y: 100.0 });
    assert!(!s.object_touch_hit(hole_center));
    assert!(s.object_touch_hit(outside_sel));
    let inv_hits = s.canvas_object_hits().expect("inverted selection hit snapshot");
    assert!(!inv_hits.contains(hole_center), "center of inverted selection hole must not hit");
    assert!(inv_hits.contains(outside_sel), "outside of inverted selection must hit");

    let mut working = s.engine.document().working.clone();
    working.selection = Some(sel);
    s.layer_edit(layer_core::Edit::Working(working)).unwrap();
    s.state.camera.rotation = std::f32::consts::FRAC_PI_4;
    let map = s.document_to_logical();
    let corners = [[100.0, 400.0], [200.0, 400.0], [200.0, 480.0], [100.0, 480.0]].map(|[x, y]| map(layer_core::Point { x, y }));
    let min_x = corners.iter().map(|c| c[0]).fold(f32::INFINITY, f32::min);
    let min_y = corners.iter().map(|c| c[1]).fold(f32::INFINITY, f32::min);
    let aabb_corner = [min_x + 2.0, min_y + 2.0];
    assert!(!s.object_touch_hit(aabb_corner), "aabb corner outside rotated selection must miss object_touch_hit");
    let rot_hits = s.canvas_object_hits().expect("rotated selection hit snapshot");
    assert!(!rot_hits.contains(aabb_corner), "aabb corner outside rotated selection must not hit");

    s.set_device_class(DeviceClass::Phone);
    s.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } }).unwrap();
    let base_snap = UiSnapshot::from_state(s.state(), UiChange::default(), 0);
    let open_snap = base_snap.publish_session(&mut s, UiChange::default(), 1);
    assert!(open_snap.phone_sheet_edge_revision.is_some());
    let first_hits = open_snap.canvas_object_hits.clone().expect("open phone sheet publishes hit snapshot");
    let theme_change = s.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    let reused_snap = open_snap.publish_session(&mut s, theme_change, 2);
    let second_hits = reused_snap.canvas_object_hits.clone().expect("sheet still open");
    assert_eq!(first_hits, second_hits, "unrelated UI change must reuse SharedHitTest Arc without rebuilding");
    let close_change = s.dispatch(UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }).unwrap();
    let closed_snap = reused_snap.publish_session(&mut s, close_change, 3);
    assert!(closed_snap.phone_sheet_edge_revision.is_none());
    assert!(closed_snap.canvas_object_hits.is_none(), "closing phone sheet must clear canvas_object_hits to None");
}

#[test]
fn r5_item4_vector_picking_bounds_candidates_by_chunks_reaching() {
    use layer_core::authored::vector::{Anchor, Cap, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Stroke, Style, Subpath, VectorObject};
    use std::sync::Arc;

    let mut s = session(Platform::Android);
    s.set_viewport([390.0, 844.0], [390, 844]).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
    s.state.camera.zoom = 1.0;
    s.state.camera.rotation = 0.0;
    s.state.camera.translation = [0.0, 0.0];
    s.sync_camera();
    s.dispatch(UiAction::Invoke { command: CommandId::NewVectorLayer }).unwrap();
    let vlayer = s.engine.document().working.occurrence.expect("vector layer");

    let stroke = Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke {
        cap: Cap::Butt,
        ..Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 20.0)
    })]));
    let far_geom = Arc::new(PathGeometry::new(vec![Subpath::new(&[
        Anchor::corner([100.0, 432.0]),
        Anchor::corner([200.0, 432.0]),
    ], false)]).unwrap());
    let records: Vec<Record> = (1..=4096u64)
        .map(|id| Record::Path(PathItem::new(ItemId(id), Arc::clone(&far_geom), Arc::clone(&stroke))))
        .collect();
    let obj = VectorObject::from_records(records);
    assert_eq!(obj.chunks().len(), 64);

    let edit = s.engine.document().vector_object_edit(vlayer, obj).unwrap();
    s.layer_edit(edit).unwrap();
    let mut working = s.engine.document().working.clone();
    working.vector_items = None;
    s.layer_edit(layer_core::Edit::Working(working)).unwrap();

    let vhit = s.vector_hit_snapshot().expect("vector hit snapshot");
    let (obj0, off0) = &vhit.layers[0];
    let local_far = [350.0 - off0[0], 432.0 - off0[1]];
    assert_eq!(super::canvas_hits::vector_candidate_paths(obj0, local_far, vhit.reach).count(), 0);
    assert!(!s.canvas_object_hits().unwrap().contains([350.0, 432.0]));

    let chunk_max_x = obj0.chunks()[0].summary().bounds.unwrap()[2];
    let exact_edge = [chunk_max_x + vhit.reach, 432.0 - off0[1]];
    assert_eq!(super::canvas_hits::vector_candidate_paths(obj0, exact_edge, vhit.reach).count(), 4096);

    let near_geom = Arc::new(PathGeometry::new(vec![Subpath::new(&[
        Anchor::corner([330.0, 432.0]),
        Anchor::corner([340.0, 432.0]),
    ], false)]).unwrap());
    let mixed_records: Vec<Record> = (1..=4096u64)
        .map(|id| {
            let geom = if id > 4032 { Arc::clone(&near_geom) } else { Arc::clone(&far_geom) };
            Record::Path(PathItem::new(ItemId(id), geom, Arc::clone(&stroke)))
        })
        .collect();
    let mixed_obj = VectorObject::from_records(mixed_records);
    assert_eq!(mixed_obj.chunks().len(), 64);

    let edit = s.engine.document().vector_object_edit(vlayer, mixed_obj).unwrap();
    s.layer_edit(edit).unwrap();
    let vhit_mixed = s.vector_hit_snapshot().expect("mixed vector hit snapshot");
    let (obj_m, off_m) = &vhit_mixed.layers[0];
    let local_near = [350.0 - off_m[0], 432.0 - off_m[1]];
    let visited: Vec<u64> = super::canvas_hits::vector_candidate_paths(obj_m, local_near, vhit_mixed.reach)
        .map(|p| p.id.0)
        .collect();
    assert_eq!(visited.len(), 64);
    assert!(visited.iter().all(|&id| id > 4032));
    assert!(s.canvas_object_hits().unwrap().contains([350.0, 432.0]));

    let local_butt_miss = [357.0 - off_m[0], 432.0 - off_m[1]];
    assert_eq!(super::canvas_hits::vector_candidate_paths(obj_m, local_butt_miss, vhit_mixed.reach).count(), 64);
    assert!(!s.canvas_object_hits().unwrap().contains([357.0, 432.0]));
}
