use super::*;
use crate::session::test_support::{session, invoke, event, layer, Recorder};

#[derive(Debug)]
struct Field;
impl layer_core::liquify::Field for Field {
    fn content_version(&self)->layer_core::raster::ContentVersion {layer_core::raster::ContentVersion::derive(0,&[])}
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn resources(&self, visit: &mut dyn FnMut(u64, usize)) { visit(987, 4096); }
    fn tiles(&self) -> Vec<[u32; 2]> { vec![[0, 0]] }
}

fn deformed_with_alpha_lock(alpha_locked: bool) -> UiSession<Recorder> {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::Liquify);
    if alpha_locked { set_alpha_locked(&mut s, true); }
    let target = s.engine.document().working.target.unwrap();
    let SourceTarget::Paint(handle) = target else { panic!() };
    let source = s.engine.document().scene().paint(handle).unwrap().clone();
    let revision = RasterRevision::backed(Default::default());
    revision.set_liquify(Arc::new(layer_core::liquify::State::new(
        Context::for_source(&source, alpha_locked).original, Arc::new(Field), &source, alpha_locked)));
    s.engine.apply_edit(Edit::SetRaster { target, revision }).unwrap();
    s.refresh_tools();
    s
}

fn deformed() -> UiSession<Recorder> { deformed_with_alpha_lock(false) }

fn set_alpha_locked(s: &mut UiSession<Recorder>, locked: bool) {
    let target = s.engine.document().working.target.unwrap();
    let owner = s.engine.document().scene().source_owner(target).unwrap();
    let mut occurrence = s.engine.document().scene().occurrence(owner).unwrap().clone();
    occurrence.alpha_locked = locked;
    let change = RecordChange::replace(&s.engine.document().artwork.occurrences, owner, Some(occurrence)).unwrap();
    s.engine.apply_edit(Edit::Occurrence(change)).unwrap();
}

#[test]
fn liquify_adjust_unchanged_amount_keeps_history_and_pending_adjustment_stays_open() {
    let mut s = deformed();
    let checkpoint = s.engine.checkpoint();
    assert!(s.state.tool_actions.iter().any(|action| action.command == CommandId::LiquifyAdjust));
    assert!(!s.state.tool_settings.iter().any(|setting| setting.id == "liquify_amount"));
    invoke(&mut s, CommandId::LiquifyAdjust);
    assert_eq!(s.state.tool_settings.iter().find(|setting| setting.id == "liquify_amount").unwrap().value, 1.);
    s.adjust_liquify(1.).unwrap();
    assert_eq!(s.engine.checkpoint(), checkpoint);
    s.adjust_liquify(0.5).unwrap();
    assert!(s.operation.liquify.is_some());
    let checkpoint = s.engine.checkpoint();
    s.adjust_liquify(0.5).unwrap();
    assert_eq!(s.engine.checkpoint(), checkpoint);
    invoke(&mut s, CommandId::LiquifyAdjust);
    assert_eq!(s.deferred_edits.len(), 1);
    assert!(s.operation.liquify.is_some());
    for frame in 1..=3 {
        s.frame(frame, frame).unwrap();
        if s.deferred_edits.is_empty() { break; }
    }
    assert!(s.deferred_edits.is_empty());
    assert!(s.operation.liquify.is_none());
    assert!(!s.state.tool_settings.iter().any(|setting| setting.id == "liquify_amount"));
    assert_eq!(s.engine.checkpoint(), checkpoint);
}

#[test]
fn liquify_adjust_shows_amount_in_the_tool_panel_without_a_saved_panel_choice() {
    let mut s = deformed();
    let panel = |s: &UiSession<Recorder>| s.state.tool_panel_settings().map(|setting| setting.id).collect::<Vec<_>>();
    assert!(s.state.key_settings.is_some());
    assert!(!panel(&s).contains(&"liquify_amount"));
    invoke(&mut s, CommandId::LiquifyAdjust);
    assert!(panel(&s).contains(&"liquify_amount"));
    assert!(!s.tools.panel.contains_key(&s.state.brush.preset));
    invoke(&mut s, CommandId::LiquifyAdjust);
    for frame in 1..=3 { s.frame(frame, frame).unwrap(); }
    assert!(!panel(&s).contains(&"liquify_amount"));
}

#[test]
fn liquify_adjust_zero_keeps_controls_until_reset_and_undo_restores_deformation() {
    let mut s = deformed();
    let before = s.engine.document().clone();
    s.liquify_action(false).unwrap();
    s.adjust_liquify(0.).unwrap();
    assert!(s.operation.liquify.is_some());
    s.engine.render_frame().unwrap();
    s.refresh_tools();
    assert!(s.operation.liquify.is_some());
    s.engine.undo().unwrap();
    assert_eq!(s.engine.document().artwork, before.artwork);
    s.refresh_tools();
    assert!(s.operation.liquify.is_none());
}

#[test]
fn liquify_reset_is_one_undoable_edit_and_requires_a_session() {
    let mut s = deformed();
    let before = s.engine.document().clone();
    s.liquify_action(true).unwrap();
    assert!(s.engine.liquify_contexts().is_empty());
    assert!(s.liquify_action(true).is_err());
    s.engine.undo().unwrap();
    assert_eq!(s.engine.document().artwork, before.artwork);
    assert!(!s.engine.liquify_contexts().is_empty());
}

#[test]
fn liquify_adjust_repeated_slider_changes_are_one_undo_step() {
    let mut s = deformed();
    let original = s.engine.document().artwork.clone();
    s.liquify_action(false).unwrap();
    for amount in [0.8, 0.3, 0.6] {
        s.dispatch(UiAction::SetToolSetting { id: "liquify_amount".into(), value: amount }).unwrap();
    }
    s.engine.render_frame().unwrap();
    assert_eq!(s.engine.backend().liquify_amount_batches, vec![0.6]);
    let adjusted = s.engine.document().artwork.clone();
    assert_ne!(adjusted, original);
    assert!(s.engine.undo().unwrap());
    assert_eq!(s.engine.document().artwork, original);
    assert!(s.engine.redo().unwrap());
    assert_eq!(s.engine.document().artwork, adjusted);
}

#[test]
fn liquify_reset_immediately_after_amount_drains_it_and_undo_restores_adjustment() {
    let mut s=deformed();
    let target=s.engine.document().working.target.unwrap();
    invoke(&mut s,CommandId::LiquifyAdjust);
    s.dispatch(UiAction::SetToolSetting{id:"liquify_amount".into(),value:0.5}).unwrap();
    let adjusted=s.engine.document().target_raster(target).unwrap().clone();
    assert!(adjusted.try_data().is_none());
    let pending=s.engine.raster_backing_pending();
    let reset=s.dispatch(UiAction::Invoke{command:CommandId::LiquifyReset});
    assert!(reset.is_ok(),"Reset while Amount is pending: {:?}, backing_pending={pending}",reset.err());
    assert!(pending,"Amount needs its raster backing before a later edit");
    assert_eq!(s.deferred_edits.len(),1,"Reset waits for the Amount raster");
    for frame in 1..=3 {
        s.frame(frame,frame).unwrap();
        if s.deferred_edits.is_empty() { break; }
    }
    assert!(s.deferred_edits.is_empty());
    assert!(adjusted.try_data().is_some(),"Reset submits Amount before replacing its raster");
    assert_ne!(s.engine.document().target_raster(target).unwrap().identity(),adjusted.identity());
    s.engine.render_frame().unwrap();
    invoke(&mut s,CommandId::Undo);
    s.engine.render_frame().unwrap();
    let restored=s.engine.document().target_raster(target).unwrap();
    assert_eq!(restored.identity(),adjusted.identity());
    assert!(restored.liquify().is_some(),"Undo restores the adjusted deformation");
}

#[test]
fn liquify_slider_amends_latest_amount_while_previous_submission_is_pending() {
    let mut s=deformed();
    let original=s.engine.document().artwork.clone();
    invoke(&mut s,CommandId::LiquifyAdjust);
    s.dispatch(UiAction::SetToolSetting{id:"liquify_amount".into(),value:0.8}).unwrap();
    s.engine.render_frame().unwrap();
    s.renderer_mut().settling=true;
    let next=s.dispatch(UiAction::SetToolSetting{id:"liquify_amount".into(),value:0.6});
    assert!(next.is_ok(),"a later slider value must supersede pending capture: {:?}",next.err());
    s.renderer_mut().settling=false;
    s.engine.render_frame().unwrap();
    assert_eq!(s.engine.backend().liquify_amount_batches,vec![0.6]);
    assert!(s.engine.undo().unwrap());
    assert_eq!(s.engine.document().artwork,original);
}

#[test]
fn liquify_adjust_after_intervening_edit_has_its_own_undo_step() {
    let mut s = deformed();
    s.liquify_action(false).unwrap();
    s.adjust_liquify(0.8).unwrap();
    let target = s.engine.document().working.target.unwrap();
    let owner = s.engine.document().scene().source_owner(target).unwrap();
    let mut occurrence = s.engine.document().scene().occurrence(owner).unwrap().clone();
    occurrence.opacity = 0.5;
    let change = RecordChange::replace(&s.engine.document().artwork.occurrences, owner, Some(occurrence)).unwrap();
    s.engine.apply_edit(Edit::Occurrence(change)).unwrap();
    let intervening = s.engine.document().artwork.clone();
    s.adjust_liquify(0.4).unwrap();
    assert_ne!(s.engine.document().artwork, intervening);
    assert!(s.engine.undo().unwrap());
    assert_eq!(s.engine.document().artwork, intervening);
}

#[test]
fn liquify_adjust_rejects_alpha_lock_transitions() {
    for initial in [false, true] {
        let mut s = deformed_with_alpha_lock(initial);
        s.liquify_action(false).unwrap();
        set_alpha_locked(&mut s, !initial);
        let before = s.engine.document().artwork.clone();
        let checkpoint = s.engine.checkpoint();
        assert_eq!(s.adjust_liquify(0.5), Err("Liquify target changed".into()));
        assert_eq!(s.engine.document().artwork, before);
        assert_eq!(s.engine.checkpoint(), checkpoint);
        s.refresh_tools();
        assert!(s.operation.liquify.is_none());
    }
}

#[test]
fn liquify_adjust_rejects_stale_expected_raster_revision() {
    let mut s = deformed();
    s.liquify_action(false).unwrap();
    let target = s.engine.document().working.target.unwrap();
    s.engine.apply_edit(Edit::SetRaster { target, revision: RasterRevision::pending() }).unwrap();
    let before = s.engine.document().artwork.clone();
    let checkpoint = s.engine.checkpoint();
    assert_eq!(s.adjust_liquify(0.5), Err("Liquify target changed".into()));
    assert_eq!(s.engine.document().artwork, before);
    assert_eq!(s.engine.checkpoint(), checkpoint);
    s.refresh_tools();
    assert!(s.operation.liquify.is_none());
}

#[test]
fn liquify_busy_command_reports_canvas_interaction_with_live_session() {
    let mut s = deformed();
    let target = s.engine.document().working.target.unwrap();
    let revision = s.engine.document().target_raster(target).unwrap().identity();
    assert!(!s.engine.liquify_contexts().is_empty());
    assert!(s.command_flags(CommandId::LiquifyAdjust).0);
    let hover = event(&s, 1, PenPhase::Hover, 0.);
    s.cursor_input(Some(hover));
    assert!(s.command_flags(CommandId::LiquifyAdjust).0);

    s.pen(event(&s, 2, PenPhase::Down, 1.));
    assert!(!s.engine.liquify_contexts().is_empty());
    assert!(!s.command_flags(CommandId::LiquifyAdjust).0);
    assert_eq!(
        s.dispatch(UiAction::Invoke { command: CommandId::LiquifyAdjust }).unwrap_err(),
        "Finish the canvas interaction first",
    );
    assert_eq!(s.engine.document().target_raster(target).unwrap().identity(), revision);
    assert!(s.operation.liquify.is_none());

    s.pen(event(&s, 3, PenPhase::Cancel, 0.));
    s.frame(40_000_000, 40_000_000).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::LiquifyAdjust }).unwrap();
    assert!(s.operation.liquify.is_some());
}

#[test]
fn liquify_amount_zero_keeps_adjust_and_reset_available() {
    let mut s = deformed();
    s.dispatch(UiAction::Invoke { command: CommandId::LiquifyAdjust }).unwrap();
    for (frame, amount) in [(1, 0.), (2, 0.5), (3, 1.)] {
        s.dispatch(UiAction::SetToolSetting { id: "liquify_amount".into(), value: amount }).unwrap();
        s.frame(frame, frame).unwrap();
        assert!(s.operation.liquify.is_some());
        assert!(s.command_flags(CommandId::LiquifyAdjust).0);
        assert!(s.command_flags(CommandId::LiquifyReset).0);
        if amount > 0. {
            assert!(!s.engine.liquify_contexts().is_empty());
        }
    }
}

#[test]
fn liquify_reset_at_zero_restores_original_in_one_undo_step() {
    let mut s = deformed();
    let target = s.engine.document().working.target.unwrap();
    let original = s.engine.liquify_contexts()[0].context.original.clone();
    s.dispatch(UiAction::Invoke { command: CommandId::LiquifyAdjust }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "liquify_amount".into(), value: 0. }).unwrap();
    s.frame(1, 1).unwrap();
    let zero = s.engine.document().target_raster(target).unwrap().identity();
    assert!(s.engine.liquify_contexts().is_empty());
    assert!(s.command_flags(CommandId::LiquifyReset).0);

    s.dispatch(UiAction::Invoke { command: CommandId::LiquifyReset }).unwrap();
    let SourceTarget::Paint(handle) = target else { panic!() };
    assert_eq!(s.engine.document().scene().paint(handle).unwrap(), original.as_ref());
    assert!(s.operation.liquify.is_none());
    assert!(s.engine.undo().unwrap());
    assert_eq!(s.engine.document().target_raster(target).unwrap().identity(), zero);
}

#[test]
fn liquify_reset_rejects_a_stale_zero_amount_adjustment() {
    let mut s = deformed();
    let target = s.engine.document().working.target.unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::LiquifyAdjust }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "liquify_amount".into(), value: 0. }).unwrap();
    s.frame(1, 1).unwrap();
    s.engine.apply_edit(Edit::SetRaster { target, revision: RasterRevision::backed(Default::default()) }).unwrap();
    let before = s.engine.document().artwork.clone();
    assert!(s.liquify_action(true).is_err());
    assert_eq!(s.engine.document().artwork, before);
    s.refresh_tools();
    assert!(s.operation.liquify.is_none());
    assert!(!s.command_flags(CommandId::LiquifyReset).0);
}

fn amount_contact(s: &mut UiSession<Recorder>, phase: ContactPhase, value: Option<f32>) {
    s.dispatch(UiAction::ToolSettingContact { id: "liquify_amount".into(), phase, value, gesture_id: 0 }).unwrap();
}

fn published_revisions(s: &UiSession<Recorder>, target: SourceTarget) -> (u64, u64) {
    let owner = s.engine.document().scene().source_owner(target).unwrap();
    let paint = s.state.layers.iter().find(|layer| layer.id == occurrence_token(owner)).unwrap().paint_revision;
    (s.state.document_file.revision, paint)
}

#[test]
fn liquify_amount_motion_previews_across_frames_without_editing_artwork() {
    let mut s = deformed();
    s.refresh_document();
    invoke(&mut s, CommandId::LiquifyAdjust);
    assert!(s.state.tool_settings.iter().find(|setting| setting.id == "liquify_amount").unwrap().preview);
    let target = s.engine.document().working.target.unwrap();
    let revision = s.engine.document().target_raster(target).unwrap().identity();
    let artwork = s.engine.document().artwork.clone();
    let checkpoint = s.engine.checkpoint();
    let published = published_revisions(&s, target);
    assert_eq!(published.0, s.engine.document().revision);

    amount_contact(&mut s, ContactPhase::Down, None);
    amount_contact(&mut s, ContactPhase::Move, Some(0.4));
    for frame in 1..=2 {
        s.frame(frame, frame).unwrap();
        assert_eq!(s.engine.backend().liquify_amount_batches, vec![0.4]);
        assert_eq!(s.engine.document().artwork, artwork);
        assert_eq!(s.engine.document().target_raster(target).unwrap().identity(), revision);
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert_eq!(published_revisions(&s, target), published);
    }
    amount_contact(&mut s, ContactPhase::Up, None);
    let committed = s.engine.document().target_raster(target).unwrap().identity();
    assert_ne!(committed, revision);
    let after = published_revisions(&s, target);
    assert_eq!(after.0, s.engine.document().revision);
    assert_ne!(after.1, published.1);
    assert_ne!(s.engine.checkpoint(), checkpoint);
    assert!(s.engine.undo().unwrap());
    assert_eq!(s.engine.document().artwork, artwork);
}

#[test]
fn liquify_discrete_amount_publishes_document_and_paint_revisions() {
    let mut s = deformed();
    s.refresh_document();
    invoke(&mut s, CommandId::LiquifyAdjust);
    let target = s.engine.document().working.target.unwrap();
    let before = published_revisions(&s, target);

    s.dispatch(UiAction::SetToolSetting { id: "liquify_amount".into(), value: 0.5 }).unwrap();
    assert_ne!(published_revisions(&s, target), before);
    let after = published_revisions(&s, target);
    assert_eq!(after.0, s.engine.document().revision);
    assert_ne!(after.1, before.1);
}

#[test]
fn liquify_amount_cancel_and_return_to_start_leave_no_edit() {
    for finish in [ContactPhase::Cancel, ContactPhase::Up] {
        let mut s = deformed();
        invoke(&mut s, CommandId::LiquifyAdjust);
        let artwork = s.engine.document().artwork.clone();
        let checkpoint = s.engine.checkpoint();
        amount_contact(&mut s, ContactPhase::Down, None);
        amount_contact(&mut s, ContactPhase::Move, Some(0.3));
        s.frame(1, 1).unwrap();
        if finish == ContactPhase::Up { amount_contact(&mut s, ContactPhase::Move, Some(1.)); }
        amount_contact(&mut s, finish, None);
        s.frame(2, 2).unwrap();
        assert_eq!(s.engine.document().artwork, artwork);
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert!(s.operation.liquify.is_some());
        assert_eq!(s.operation.liquify.as_ref().unwrap().amount, 1.);
    }
}

#[test]
fn liquify_amount_successive_contacts_share_one_undo_step() {
    let mut s = deformed();
    invoke(&mut s, CommandId::LiquifyAdjust);
    let original = s.engine.document().artwork.clone();
    for (frame, amount) in [(1, 0.7), (2, 0.25), (3, 0.9)] {
        amount_contact(&mut s, ContactPhase::Down, None);
        amount_contact(&mut s, ContactPhase::Move, Some(amount));
        amount_contact(&mut s, ContactPhase::Up, None);
        s.frame(frame, frame).unwrap();
    }
    let final_artwork = s.engine.document().artwork.clone();
    assert_ne!(final_artwork, original);
    assert!(s.engine.undo().unwrap());
    assert_eq!(s.engine.document().artwork, original);
    assert!(s.engine.redo().unwrap());
    assert_eq!(s.engine.document().artwork, final_artwork);
}

#[test]
fn liquify_amount_contact_finishes_before_tool_change() {
    let mut s = deformed();
    invoke(&mut s, CommandId::LiquifyAdjust);
    let original = s.engine.document().artwork.clone();
    amount_contact(&mut s, ContactPhase::Down, None);
    amount_contact(&mut s, ContactPhase::Move, Some(0.4));
    s.dispatch(UiAction::Invoke { command: CommandId::Brush }).unwrap();
    assert_ne!(s.engine.document().artwork, original);
    assert!(s.engine.undo().unwrap());
    assert_eq!(s.engine.document().artwork, original);
}

#[test]
fn liquify_stale_contact_events_do_not_edit_without_a_down() {
    let mut s = deformed();
    invoke(&mut s, CommandId::LiquifyAdjust);
    let artwork = s.engine.document().artwork.clone();
    let checkpoint = s.engine.checkpoint();
    for phase in [ContactPhase::Move, ContactPhase::Up] {
        s.dispatch(UiAction::ToolSettingContact { id: "liquify_amount".into(), phase, value: Some(0.4), gesture_id: 0 }).unwrap();
    }
    assert_eq!(s.engine.document().artwork, artwork);
    assert_eq!(s.engine.checkpoint(), checkpoint);
}

#[test]
fn a_held_liquify_amount_is_kept_when_the_renderer_is_replaced() {
    let mut s = deformed();
    invoke(&mut s, CommandId::LiquifyAdjust);
    let target = s.engine.document().working.target.unwrap();
    let before_drag = s.engine.document().target_raster(target).unwrap().identity();
    amount_contact(&mut s, ContactPhase::Down, None);
    amount_contact(&mut s, ContactPhase::Move, Some(0.4));
    s.frame(1, 1).unwrap();
    assert_eq!(s.engine.backend().liquify_amount_batches, vec![0.4]);

    s.replace_renderer(Recorder::default()).unwrap();
    assert!(s.operation.liquify.is_none());
    s.frame(2, 2).unwrap();
    assert_eq!(s.engine.backend().liquify_amount_batches, vec![0.4]);
    assert_ne!(s.engine.document().target_raster(target).unwrap().identity(), before_drag);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().target_raster(target).unwrap().identity(), before_drag);
}

#[test]
fn liquify_contact_rejects_changed_target_or_alpha_lock() {
    for alpha_lock in [false, true] {
        let mut s = deformed();
        invoke(&mut s, CommandId::LiquifyAdjust);
        amount_contact(&mut s, ContactPhase::Down, None);
        amount_contact(&mut s, ContactPhase::Move, Some(0.4));
        if alpha_lock {
            set_alpha_locked(&mut s, true);
        } else {
            let target = s.engine.document().working.target.unwrap();
            s.engine.apply_edit(Edit::SetRaster { target, revision: RasterRevision::backed(Default::default()) }).unwrap();
        }
        let target = s.engine.document().working.target.unwrap();
        let raster = s.engine.document().target_raster(target).unwrap().identity();
        let checkpoint = s.engine.checkpoint();
        let _ = s.dispatch(UiAction::ToolSettingContact { id: "liquify_amount".into(), phase: ContactPhase::Up, value: None, gesture_id: 0 });
        assert_eq!(s.engine.document().target_raster(target).unwrap().identity(), raster);
        assert_eq!(s.engine.checkpoint(), checkpoint);
        s.refresh_tools();
        assert!(s.operation.liquify.is_none());
    }
}

#[test]
fn liquify_amount_contact_commits_before_a_new_pen_down() {
    let cid = |stream, serial| ContactId::new(stream, std::num::NonZeroU64::new(serial).unwrap());
    let amt = |phase, value| UiAction::ToolSettingContact { id: "liquify_amount".into(), phase, value, gesture_id: 0 };
    let sz = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };
    let current_amount = |s: &UiSession<Recorder>| s.state.tool_settings.iter().find(|f| f.id == "liquify_amount").unwrap().value;

    let mut s = deformed();
    invoke(&mut s, CommandId::LiquifyAdjust);
    let target = s.engine.document().working.target.unwrap();
    let original = s.engine.document().target_raster(target).unwrap().identity();
    let controls = s.test_controls();
    let amount_ref = controls.find_action(ControlSurface::ToolPanel, &amt(ContactPhase::Down, None))
        .or_else(|| controls.find_action(ControlSurface::Toolbar, &amt(ContactPhase::Down, None))).unwrap();
    let size_ref = controls.find_action(ControlSurface::Toolbar, &sz(ContactPhase::Down, None))
        .or_else(|| controls.find_action(ControlSurface::ToolPanel, &sz(ContactPhase::Down, None))).unwrap();
    let (aid, sid) = (cid(1, 1), cid(2, 1));
    assert!(s.dispatch(ControlInput::down(amount_ref, aid, 0, amt(ContactPhase::Down, None))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::moved(aid, amt(ContactPhase::Move, Some(0.6)))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::down(size_ref, sid, 0, sz(ContactPhase::Down, Some(42.0)))).unwrap().control_admitted);

    s.pen(event(&s, 2, PenPhase::Down, 0.5));
    s.pen(event(&s, 3, PenPhase::Cancel, 0.0));
    assert!(!s.liquify_preview_active());
    assert_ne!(s.engine.document().target_raster(target).unwrap().identity(), original);
    assert!(!s.has_active_contact(aid));
    assert!(s.has_active_contact(sid));
    assert!(!s.dispatch(ControlInput::moved(aid, amt(ContactPhase::Move, Some(0.25)))).unwrap().control_admitted);
    assert!((current_amount(&s) - 0.6).abs() < 1e-4);

    assert!(s.dispatch(ControlInput::moved(sid, sz(ContactPhase::Move, Some(56.0)))).unwrap().control_admitted);
    assert!((s.state.brush.diameter - 56.0).abs() < 1e-3);

    for frame in 1..=3 { s.frame(frame, frame).unwrap(); }
    let amount_ref2 = s.test_controls().find_action(ControlSurface::ToolPanel, &amt(ContactPhase::Down, None))
        .or_else(|| s.test_controls().find_action(ControlSurface::Toolbar, &amt(ContactPhase::Down, None))).unwrap();
    let aid2 = cid(1, 2);
    assert!(s.dispatch(ControlInput::down(amount_ref2, aid2, 0, amt(ContactPhase::Down, None))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::moved(aid2, amt(ContactPhase::Move, Some(0.3)))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::up(aid2, amt(ContactPhase::Up, None))).unwrap().control_admitted);
    assert!((current_amount(&s) - 0.3).abs() < 1e-4);
    assert!(s.dispatch(ControlInput::up(sid, sz(ContactPhase::Up, Some(60.0)))).unwrap().control_admitted);
    assert!((s.state.brush.diameter - 60.0).abs() < 1e-3);
}

#[test]
fn liquify_cancel_drops_a_preview_held_in_a_pending_frame() {
    let mut s = deformed();
    invoke(&mut s, CommandId::LiquifyAdjust);
    let artwork = s.engine.document().artwork.clone();
    let checkpoint = s.engine.checkpoint();
    amount_contact(&mut s, ContactPhase::Down, None);
    amount_contact(&mut s, ContactPhase::Move, Some(0.4));
    s.renderer_mut().raster_dependencies_blocked = true;
    s.frame(1, 1).unwrap();
    assert!(s.engine.backend().liquify_amount_batches.is_empty());

    amount_contact(&mut s, ContactPhase::Cancel, None);
    s.renderer_mut().raster_dependencies_blocked = false;
    s.frame(2, 2).unwrap();
    assert!(s.engine.backend().liquify_amount_batches.is_empty());
    assert_eq!(s.engine.document().artwork, artwork);
    assert_eq!(s.engine.checkpoint(), checkpoint);
}

#[test]
fn liquify_up_replaces_a_preview_held_in_a_pending_frame() {
    let mut s = deformed();
    invoke(&mut s, CommandId::LiquifyAdjust);
    let artwork = s.engine.document().artwork.clone();
    amount_contact(&mut s, ContactPhase::Down, None);
    amount_contact(&mut s, ContactPhase::Move, Some(0.4));
    s.renderer_mut().raster_dependencies_blocked = true;
    s.frame(1, 1).unwrap();
    assert!(s.engine.backend().liquify_amount_batches.is_empty());

    amount_contact(&mut s, ContactPhase::Up, None);
    assert_ne!(s.engine.document().artwork, artwork);
    s.renderer_mut().raster_dependencies_blocked = false;
    s.frame(2, 2).unwrap();
    assert_eq!(s.engine.backend().liquify_amount_batches, vec![0.4]);
    assert!(s.engine.undo().unwrap());
    assert_eq!(s.engine.document().artwork, artwork);
}

#[test]
fn stale_toolbar_cancel_preserves_a_new_liquify_contact() {
    let mut s = deformed();
    let original = s.engine.document().artwork.clone();
    invoke(&mut s, CommandId::LiquifyAdjust);
    let liq = |phase, value| UiAction::ToolSettingContact { id: "liquify_amount".into(), phase, value, gesture_id: 0 };
    let old_source = s.test_controls().find_action(ControlSurface::ToolPanel, &liq(ContactPhase::Down, None)).unwrap();
    let old_cid = UiSession::<Recorder>::test_contact_id(1);
    s.dispatch(ControlInput::down(old_source, old_cid, 0, liq(ContactPhase::Down, None))).unwrap();
    s.dispatch(ControlInput::moved(old_cid, liq(ContactPhase::Move, Some(0.4)))).unwrap();
    invoke(&mut s, CommandId::Brush);
    assert!(!s.liquify_preview_active());
    s.frame(1, 1).unwrap();
    invoke(&mut s, CommandId::Liquify);
    if !s.state.tool_settings.iter().any(|setting| setting.id == "liquify_amount") {
        invoke(&mut s, CommandId::LiquifyAdjust);
    }
    let current_source = s.test_controls().find_action(ControlSurface::ToolPanel, &liq(ContactPhase::Down, None)).unwrap();
    assert_ne!(old_source, current_source);
    let before = s.engine.document().artwork.clone();
    let checkpoint = s.engine.checkpoint();
    let current_cid = UiSession::<Recorder>::test_contact_id(2);
    s.dispatch(ControlInput::down(current_source, current_cid, 0, liq(ContactPhase::Down, None))).unwrap();
    s.dispatch(ControlInput::moved(current_cid, liq(ContactPhase::Move, Some(0.7)))).unwrap();
    let adjustment = s.operation.liquify.as_ref().unwrap();
    let contact = (adjustment.amount, adjustment.gesture);
    assert!(contact.1.is_some());
    assert!(s.dispatch(ControlInput::cancel(old_cid)).is_ok());
    let adjustment = s.operation.liquify.as_ref().unwrap();
    assert_eq!((adjustment.amount, adjustment.gesture), contact);
    assert_eq!(s.engine.document().artwork, before);
    assert_eq!(s.engine.checkpoint(), checkpoint);
    s.dispatch(ControlInput::up(current_cid, liq(ContactPhase::Up, None))).unwrap();
    assert!(!s.liquify_preview_active());
    assert_ne!(s.engine.document().artwork, before);
    assert!(s.engine.undo().unwrap());
    assert_eq!(s.engine.document().artwork, original);
}

fn select_rows(s: &mut UiSession<Recorder>, rows: &[layer_core::OccurrenceHandle]) {
    layer(s, LayerAction::Select { id: occurrence_token(rows[0]), mask: false });
    for &row in &rows[1..] {
        layer(s, LayerAction::SelectRow { id: occurrence_token(row), extend: false, toggle: true });
    }
}

fn set_layer_offset(s: &mut UiSession<Recorder>, owner: layer_core::OccurrenceHandle, offset: [i64; 2]) {
    let mut occ = s.engine.document().scene().occurrence(owner).unwrap().clone();
    occ.offset = offset;
    let change = RecordChange::replace(&s.engine.document().artwork.occurrences, owner, Some(occ)).unwrap();
    s.engine.apply_edit(Edit::Occurrence(change)).unwrap();
    s.refresh_document();
}

fn set_layer_alpha_locked(s: &mut UiSession<Recorder>, owner: layer_core::OccurrenceHandle, locked: bool) {
    let mut occ = s.engine.document().scene().occurrence(owner).unwrap().clone();
    occ.alpha_locked = locked;
    let change = RecordChange::replace(&s.engine.document().artwork.occurrences, owner, Some(occ)).unwrap();
    s.engine.apply_edit(Edit::Occurrence(change)).unwrap();
    s.refresh_document();
}

fn liquify_stroke(s: &mut UiSession<Recorder>, start_ns: u64, points: &[[f32; 2]]) -> u64 {
    let mut t = start_ns;
    for (index, &[x, y]) in points.iter().enumerate() {
        t += 8_000_000;
        let phase = if index == 0 {
            PenPhase::Down
        } else if index + 1 == points.len() {
            PenPhase::Up
        } else {
            PenPhase::Move
        };
        let mut e = event(s, t, phase, 0.8);
        e.surface_position = layer_core::Point { x, y };
        s.pen(e);
        s.frame(t, t).unwrap();
    }
    for _ in 0..8 {
        t += 8_000_000;
        s.frame(t, t).unwrap();
        if !s.engine.has_pending_input() && !s.engine.has_pending_document_edits() { break; }
    }
    t
}

#[test]
fn multi_layer_and_group_liquify_stroke_commits_in_one_undo_step_skipping_adjustments() {
    let mut s = session(Platform::Gtk);
    let untouched = s.engine.document().working.occurrence.unwrap();
    let untouched_target = s.engine.document().scene().source_target(untouched).unwrap();

    invoke(&mut s, CommandId::AddLayer);
    let layer_a = s.engine.document().working.occurrence.unwrap();
    let target_a = s.engine.document().scene().source_target(layer_a).unwrap();

    s.layer_action(LayerAction::New { group: true, clipped: false }).unwrap();
    let group = s.engine.document().working.occurrence.unwrap();

    invoke(&mut s, CommandId::AddLayer);
    let layer_b = s.engine.document().working.occurrence.unwrap();
    let target_b = s.engine.document().scene().source_target(layer_b).unwrap();
    s.layer_action(LayerAction::Reparent { id: occurrence_token(layer_b), parent: Some(occurrence_token(group)), index: 0 }).unwrap();
    set_layer_offset(&mut s, layer_b, [16, -8]);

    s.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "curves".into() } }).unwrap();
    let curves = s.engine.document().working.occurrence.unwrap();
    s.layer_action(LayerAction::Reparent { id: occurrence_token(curves), parent: Some(occurrence_token(group)), index: 0 }).unwrap();

    select_rows(&mut s, &[layer_a, group]);
    invoke(&mut s, CommandId::Liquify);
    assert_eq!(s.engine.backend().prepared_liquify, vec![target_b, target_a]);

    let hover = event(&s, 1, PenPhase::Hover, 0.);
    s.cursor_input(Some(hover));
    let mut cursor = CanvasCursor::default();
    assert!(s.update_canvas_cursor(&mut cursor));
    assert_ne!(cursor.mode, CursorShape::Cross);

    let before_artwork = s.engine.document().artwork.clone();
    let before_a = s.engine.document().target_raster(target_a).unwrap().identity();
    let before_b = s.engine.document().target_raster(target_b).unwrap().identity();
    let before_untouched = s.engine.document().target_raster(untouched_target).unwrap().identity();
    let before_curves = s.engine.document().scene().occurrence(curves).unwrap().clone();

    s.engine.backend_mut().recorded_liquify_batches.clear();
    s.engine.backend_mut().recorded_dabs.clear();
    liquify_stroke(&mut s, 10_000_000, &[[120., 120.], [160., 130.], [200., 140.]]);

    assert_ne!(s.engine.document().target_raster(target_a).unwrap().identity(), before_a);
    assert_ne!(s.engine.document().target_raster(target_b).unwrap().identity(), before_b);
    assert_eq!(s.engine.document().target_raster(untouched_target).unwrap().identity(), before_untouched);
    assert_eq!(s.engine.document().scene().occurrence(curves).unwrap(), &before_curves);
    assert!(s.engine.document().target_raster(target_a).unwrap().liquify().is_some());
    assert!(s.engine.document().target_raster(target_b).unwrap().liquify().is_some());
    assert!(s.engine.document().target_raster(untouched_target).unwrap().liquify().is_none());

    let persistent: Vec<_> = s.engine.backend().recorded_liquify_batches.iter()
        .filter(|b| b.kind == layer_render::DabBatchKind::Persistent)
        .collect();
    assert!(persistent.iter().any(|b| b.target == target_a && b.stroke_end));
    assert!(persistent.iter().any(|b| b.target == target_b && b.stroke_end));
    assert!(persistent.iter().all(|b| b.target != untouched_target));

    let after_artwork = s.engine.document().artwork.clone();
    assert!(s.engine.undo().unwrap());
    assert_eq!(s.engine.document().artwork, before_artwork);
    assert!(s.engine.liquify_contexts().is_empty());
    assert!(s.engine.redo().unwrap());
    assert_eq!(s.engine.document().artwork, after_artwork);
    assert_eq!(s.engine.liquify_contexts().len(), 2);
}

#[test]
fn multi_layer_liquify_refuses_locked_non_paint_empty_group_and_effect_roots() {
    let mut s = session(Platform::Gtk);
    let layer_a = s.engine.document().working.occurrence.unwrap();
    invoke(&mut s, CommandId::AddLayer);
    let layer_b = s.engine.document().working.occurrence.unwrap();
    invoke(&mut s, CommandId::Liquify);

    let check_refused = |s: &mut UiSession<Recorder>, time: u64| {
        let hover = event(s, time, PenPhase::Hover, 0.);
        assert!(s.engine.stroke_refusal(&hover).is_some());
        s.cursor_input(Some(hover));
        let mut cursor = CanvasCursor::default();
        assert!(s.update_canvas_cursor(&mut cursor));
        assert_eq!(cursor.mode, CursorShape::Cross);
        assert!(!s.command_flags(CommandId::LiquifyAdjust).0);
        assert!(!s.command_flags(CommandId::LiquifyReset).0);
        let before = s.engine.document().artwork.clone();
        liquify_stroke(s, time + 10_000_000, &[[100., 100.], [140., 120.]]);
        assert_eq!(s.engine.document().artwork, before);
    };

    s.layer_action(LayerAction::Lock { id: occurrence_token(layer_b), value: true }).unwrap();
    select_rows(&mut s, &[layer_a, layer_b]);
    s.frame(1, 1).unwrap();
    assert!(s.engine.backend().prepared_liquify.is_empty());
    s.dismiss_notice();
    check_refused(&mut s, 100_000_000);
    assert_eq!(s.state.notice.as_ref().map(|n| n.text.as_str()), Some("A selected layer is locked"));
    assert_eq!(s.transform_refusal().as_deref(), Some("A selected layer is locked"));
    s.layer_action(LayerAction::Lock { id: occurrence_token(layer_a), value: true }).unwrap();
    s.dismiss_notice();
    check_refused(&mut s, 150_000_000);
    assert_eq!(s.state.notice.as_ref().map(|n| n.text.as_str()), Some("The active layer is locked"));
    s.layer_action(LayerAction::Lock { id: occurrence_token(layer_a), value: false }).unwrap();
    s.layer_action(LayerAction::Lock { id: occurrence_token(layer_b), value: false }).unwrap();

    s.layer_action(LayerAction::NewVector).unwrap();
    let vector = s.engine.document().working.occurrence.unwrap();
    select_rows(&mut s, &[layer_a, vector]);
    check_refused(&mut s, 200_000_000);

    s.layer_action(LayerAction::New { group: true, clipped: false }).unwrap();
    let empty_group = s.engine.document().working.occurrence.unwrap();
    select_rows(&mut s, &[empty_group]);
    check_refused(&mut s, 300_000_000);

    s.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "curves".into() } }).unwrap();
    let curves = s.engine.document().working.occurrence.unwrap();
    select_rows(&mut s, &[layer_a, curves]);
    check_refused(&mut s, 400_000_000);

    select_rows(&mut s, &[layer_a]);
    layer(&mut s, LayerAction::AddMask { id: occurrence_token(layer_a), replace: false });
    let hover = event(&s, 500_000_000, PenPhase::Hover, 0.);
    assert_eq!(s.engine.stroke_refusal(&hover), Some(layer_engine::StrokeRefusal::DryMask));
    assert!(s.engine.liquify_targets().is_empty());
}

#[test]
fn multi_layer_liquify_preserves_per_member_alpha_lock_adjust_and_reset() {
    let mut s = session(Platform::Gtk);
    let layer_a = s.engine.document().working.occurrence.unwrap();
    let target_a = s.engine.document().scene().source_target(layer_a).unwrap();
    invoke(&mut s, CommandId::AddLayer);
    let layer_b = s.engine.document().working.occurrence.unwrap();
    let target_b = s.engine.document().scene().source_target(layer_b).unwrap();
    set_layer_alpha_locked(&mut s, layer_b, true);

    select_rows(&mut s, &[layer_a, layer_b]);
    invoke(&mut s, CommandId::Liquify);
    let SourceTarget::Paint(ha) = target_a else { panic!() };
    let SourceTarget::Paint(hb) = target_b else { panic!() };
    let original_a = s.engine.document().scene().paint(ha).unwrap().clone();
    let original_b = s.engine.document().scene().paint(hb).unwrap().clone();

    s.engine.backend_mut().recorded_liquify_batches.clear();
    let t = liquify_stroke(&mut s, 10_000_000, &[[100., 100.], [140., 110.], [180., 120.]]);
    let batch_a = s.engine.backend().recorded_liquify_batches.iter().rev()
        .find(|b| b.target == target_a && b.kind == layer_render::DabBatchKind::Persistent).unwrap();
    let batch_b = s.engine.backend().recorded_liquify_batches.iter().rev()
        .find(|b| b.target == target_b && b.kind == layer_render::DabBatchKind::Persistent).unwrap();
    assert!(!batch_a.style.alpha_locked);
    assert!(batch_b.style.alpha_locked);

    let after_stroke = s.engine.document().artwork.clone();
    let checkpoint = s.engine.checkpoint();
    invoke(&mut s, CommandId::LiquifyAdjust);

    s.engine.backend_mut().recorded_liquify_batches.clear();
    amount_contact(&mut s, ContactPhase::Down, None);
    amount_contact(&mut s, ContactPhase::Move, Some(0.4));
    s.frame(t + 10_000_000, t + 10_000_000).unwrap();
    assert_eq!(s.engine.backend().liquify_amount_batches, vec![0.4, 0.4]);
    let preview_a = s.engine.backend().recorded_liquify_batches.iter().find(|b| b.target == target_a).unwrap();
    let preview_b = s.engine.backend().recorded_liquify_batches.iter().find(|b| b.target == target_b).unwrap();
    assert!(!preview_a.style.alpha_locked && preview_b.style.alpha_locked);
    assert_eq!(s.engine.document().artwork, after_stroke);
    assert_eq!(s.engine.checkpoint(), checkpoint);

    amount_contact(&mut s, ContactPhase::Up, None);
    s.frame(t + 20_000_000, t + 20_000_000).unwrap();
    for amount in [0.7, 0.3] {
        s.dispatch(UiAction::SetToolSetting { id: "liquify_amount".into(), value: amount }).unwrap();
        s.frame(t + 30_000_000, t + 30_000_000).unwrap();
    }
    let adjusted = s.engine.document().artwork.clone();
    assert_ne!(adjusted, after_stroke);
    assert!(s.engine.undo().unwrap());
    assert_eq!(s.engine.document().artwork, after_stroke);
    assert!(s.engine.redo().unwrap());
    assert_eq!(s.engine.document().artwork, adjusted);

    s.refresh_tools();
    assert!(s.operation.liquify.is_some());
    let mut occ = s.engine.document().scene().occurrence(layer_b).unwrap().clone();
    occ.alpha_locked = false;
    let change = RecordChange::replace(&s.engine.document().artwork.occurrences, layer_b, Some(occ)).unwrap();
    s.engine.apply_edit(Edit::Occurrence(change)).unwrap();
    assert_eq!(s.adjust_liquify(0.5), Err("Liquify target changed".into()));
    s.refresh_tools();
    assert!(s.operation.liquify.is_none());
    set_layer_alpha_locked(&mut s, layer_b, true);
    s.refresh_tools();

    let before_reset = s.engine.document().artwork.clone();
    invoke(&mut s, CommandId::LiquifyReset);
    assert!(s.engine.liquify_contexts().is_empty());
    assert_eq!(s.engine.document().scene().paint(ha).unwrap(), &original_a);
    assert_eq!(s.engine.document().scene().paint(hb).unwrap(), &original_b);
    assert!(s.engine.undo().unwrap());
    assert_eq!(s.engine.document().artwork, before_reset);
    assert_eq!(s.engine.liquify_contexts().len(), 2);
}

#[test]
fn multi_layer_liquify_joins_member_with_earlier_own_field_and_reconstructs_selectively() {
    let mut s = session(Platform::Gtk);
    let layer_a = s.engine.document().working.occurrence.unwrap();
    let target_a = s.engine.document().scene().source_target(layer_a).unwrap();
    invoke(&mut s, CommandId::AddLayer);
    let layer_b = s.engine.document().working.occurrence.unwrap();
    let target_b = s.engine.document().scene().source_target(layer_b).unwrap();
    set_layer_offset(&mut s, layer_b, [24, -12]);

    let SourceTarget::Paint(ha) = target_a else { panic!() };
    let SourceTarget::Paint(hb) = target_b else { panic!() };
    let original_a = s.engine.document().scene().paint(ha).unwrap().clone();
    let original_b = s.engine.document().scene().paint(hb).unwrap().clone();

    select_rows(&mut s, &[layer_a]);
    invoke(&mut s, CommandId::Liquify);
    let t = liquify_stroke(&mut s, 10_000_000, &[[100., 100.], [140., 110.], [180., 120.]]);
    assert!(s.engine.document().target_raster(target_a).unwrap().liquify().is_some());
    assert!(s.engine.document().target_raster(target_b).unwrap().liquify().is_none());
    let rev_b_before = s.engine.document().target_raster(target_b).unwrap().identity();

    select_rows(&mut s, &[layer_b, layer_a]);
    let contexts = s.engine.liquify_contexts();
    assert_eq!(contexts.len(), 1);
    assert_eq!(contexts[0].target, target_a);

    s.engine.set_brush(layer_core::default_brush(layer_core::DefaultBrushPreset::LiquifyReconstruct)).unwrap();
    s.engine.backend_mut().recorded_liquify_batches.clear();
    let t = liquify_stroke(&mut s, t + 20_000_000, &[[100., 100.], [140., 110.], [180., 120.]]);
    assert_eq!(s.engine.document().target_raster(target_b).unwrap().identity(), rev_b_before);
    let recon_targets: Vec<_> = s.engine.backend().recorded_liquify_batches.iter()
        .filter(|b| b.kind == layer_render::DabBatchKind::Persistent)
        .map(|b| b.target)
        .collect();
    assert!(!recon_targets.is_empty() && recon_targets.iter().all(|&target| target == target_a));

    s.engine.set_brush(layer_core::default_brush(layer_core::DefaultBrushPreset::LiquifyPush)).unwrap();
    s.engine.backend_mut().recorded_liquify_batches.clear();
    liquify_stroke(&mut s, t + 20_000_000, &[[110., 110.], [150., 120.], [190., 130.]]);

    let first_a = s.engine.backend().recorded_liquify_batches.iter()
        .find(|b| b.target == target_a && b.kind == layer_render::DabBatchKind::Persistent)
        .unwrap().style.liquify.as_ref().unwrap();
    let first_b = s.engine.backend().recorded_liquify_batches.iter()
        .find(|b| b.target == target_b && b.kind == layer_render::DabBatchKind::Persistent)
        .unwrap().style.liquify.as_ref().unwrap();
    assert!(first_a.field.is_some());
    assert!(first_b.field.is_none());
    assert_eq!(first_a.original.as_ref(), &original_a);
    assert_eq!(first_b.original.as_ref(), &original_b);
    assert_eq!(s.engine.liquify_contexts().len(), 2);

    invoke(&mut s, CommandId::LiquifyReset);
    assert_eq!(s.engine.document().scene().paint(ha).unwrap(), &original_a);
    assert_eq!(s.engine.document().scene().paint(hb).unwrap(), &original_b);
}

#[test]
fn repeat_surface_and_stale_opacity_closes_do_not_cut_liquify_amount_drag() {
    let mut s = deformed();
    s.set_viewport([1600.0, 1000.0], [1600, 1000]).unwrap();
    let layers_group = s.state.workspace.layout.panel_group(Panel::Layers).unwrap();
    let col = s.state.workspace.layout.collapsible_column_for_group(layers_group).unwrap();
    s.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group: layers_group, collapsed: true } }).unwrap();
    s.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnAutoHide { column: col, auto_hide: true } }).unwrap();
    s.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column: col, drawers: false } }).unwrap();
    s.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group: layers_group, panel: Panel::Layers } }).unwrap();
    let col_id = s.open_surfaces().iter()
        .find(|o| matches!(o.kind, SurfaceKind::ColumnStack { open_column, .. } if open_column == col))
        .expect("open auto-hide column")
        .id();

    invoke(&mut s, CommandId::LiquifyAdjust);
    let liq = |phase, value| UiAction::ToolSettingContact { id: "liquify_amount".into(), phase, value, gesture_id: 0 };
    let slider = s.test_controls()
        .find_action(ControlSurface::ToolPanel, &liq(ContactPhase::Down, None))
        .expect("liquify_amount control offer");
    let current_amount = |s: &UiSession<Recorder>| {
        s.state.tool_settings.iter().find(|t| t.id == "liquify_amount").unwrap().value
    };
    let open_opacity = |s: &mut UiSession<Recorder>, layer_id: u64| {
        let epoch = s.state.document_file.epoch;
        s.dispatch(UiAction::LayerGesture {
            document_epoch: epoch,
            document_revision: None,
            surface: 1,
            gesture: LayerGesture::Opacity(layer_id),
        }).unwrap();
    };

    let cp0 = s.engine.checkpoint();
    s.dispatch(UiAction::CloseSurfaces { ids: vec![col_id] }).unwrap();
    assert!(s.open_surfaces().iter().all(|o| o.id() != col_id));
    let cid1 = UiSession::<Recorder>::test_contact_id(101);
    s.dispatch(ControlInput::down(slider, cid1, 0, liq(ContactPhase::Down, None))).unwrap();
    s.dispatch(ControlInput::moved(cid1, liq(ContactPhase::Move, Some(0.55)))).unwrap();
    assert!(s.liquify_preview_active());
    assert_eq!(s.engine.checkpoint(), cp0);

    s.dispatch(UiAction::CloseSurfaces { ids: vec![col_id] }).unwrap();
    assert!(s.liquify_preview_active(), "repeat CloseSurfaces for already-closed surface must not end drag");
    assert_eq!(s.engine.checkpoint(), cp0, "repeat CloseSurfaces must not commit intermediate amount");

    s.dispatch(ControlInput::moved(cid1, liq(ContactPhase::Move, Some(0.25)))).unwrap();
    s.dispatch(ControlInput::up(cid1, liq(ContactPhase::Up, None))).unwrap();
    for frame in 1..=3 { s.frame(frame, frame).unwrap(); }
    assert_eq!(s.engine.checkpoint(), cp0 + 1, "one undo step for the whole drag");
    assert!((current_amount(&s) - 0.25).abs() < 1e-4, "final amount matches last dragged value");

    let layer_id = s.state.layers[0].id;
    open_opacity(&mut s, layer_id);
    let gen1 = s.state.layer_tools.opacity_generation;
    s.dispatch(UiAction::Layer { action: LayerAction::CloseOpacity { generation: Some(gen1) } }).unwrap();
    assert_eq!(s.state.layer_tools.opacity_popup, None);

    let cp1 = s.engine.checkpoint();
    let slider2 = s.test_controls()
        .find_action(ControlSurface::ToolPanel, &liq(ContactPhase::Down, None))
        .expect("liquify_amount offer");
    let cid2 = UiSession::<Recorder>::test_contact_id(102);
    s.dispatch(ControlInput::down(slider2, cid2, 0, liq(ContactPhase::Down, None))).unwrap();
    s.dispatch(ControlInput::moved(cid2, liq(ContactPhase::Move, Some(0.6)))).unwrap();
    assert!(s.liquify_preview_active());
    assert_eq!(s.engine.checkpoint(), cp1);

    s.dispatch(UiAction::Layer { action: LayerAction::CloseOpacity { generation: Some(gen1) } }).unwrap();
    assert!(s.liquify_preview_active(), "repeat CloseOpacity when already closed must not end drag");
    assert_eq!(s.engine.checkpoint(), cp1);

    s.dispatch(ControlInput::moved(cid2, liq(ContactPhase::Move, Some(0.85)))).unwrap();
    s.dispatch(ControlInput::up(cid2, liq(ContactPhase::Up, None))).unwrap();
    for frame in 4..=6 { s.frame(frame, frame).unwrap(); }
    assert_eq!(s.engine.checkpoint(), cp1 + 1, "one undo step after repeat CloseOpacity");
    assert!((current_amount(&s) - 0.85).abs() < 1e-4);

    open_opacity(&mut s, layer_id);
    let gen2 = s.state.layer_tools.opacity_generation;
    assert_ne!(gen2, gen1);
    let cp2 = s.engine.checkpoint();
    let slider3 = s.test_controls()
        .find_action(ControlSurface::ToolPanel, &liq(ContactPhase::Down, None))
        .expect("liquify_amount offer");
    let cid3 = UiSession::<Recorder>::test_contact_id(103);
    s.dispatch(ControlInput::down(slider3, cid3, 0, liq(ContactPhase::Down, None))).unwrap();
    s.dispatch(ControlInput::moved(cid3, liq(ContactPhase::Move, Some(0.45)))).unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::CloseOpacity { generation: Some(gen1) } }).unwrap();
    assert_eq!(s.state.layer_tools.opacity_popup, Some(layer_id), "old generation CloseOpacity leaves new Opacity open");
    assert!(s.liquify_preview_active(), "old generation CloseOpacity keeps Liquify Amount drag running");
    assert_eq!(s.engine.checkpoint(), cp2);
    s.dispatch(ControlInput::moved(cid3, liq(ContactPhase::Move, Some(0.15)))).unwrap();
    s.dispatch(ControlInput::up(cid3, liq(ContactPhase::Up, None))).unwrap();
    for frame in 7..=9 { s.frame(frame, frame).unwrap(); }
    assert_eq!(s.engine.checkpoint(), cp2 + 1);
    assert!((current_amount(&s) - 0.15).abs() < 1e-4);
}

#[test]
fn liquify_amount_and_size_run_together_in_either_order_and_undo_keeps_size() {
    let cid = |stream, serial| ContactId::new(stream, std::num::NonZeroU64::new(serial).unwrap());
    let amt = |phase, value| UiAction::ToolSettingContact { id: "liquify_amount".into(), phase, value, gesture_id: 0 };
    let sz = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };
    let strn = |phase, value| UiAction::ToolSettingContact { id: "strength".into(), phase, value, gesture_id: 0 };
    let current_amount = |s: &UiSession<Recorder>| s.state.tool_settings.iter().find(|f| f.id == "liquify_amount").unwrap().value;
    let current_strength = |s: &UiSession<Recorder>| s.state.tool_settings.iter().find(|f| f.id == "strength").unwrap().value;

    for amount_first in [true, false] {
        let mut s = deformed();
        s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 420.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "strength".into(), value: 0.4 }).unwrap();
        invoke(&mut s, CommandId::LiquifyAdjust);
        let target = s.engine.document().working.target.unwrap();
        let original_raster = s.engine.document().target_raster(target).unwrap().identity();
        let controls = s.test_controls();
        let amount_ref = controls.find_action(ControlSurface::Toolbar, &amt(ContactPhase::Down, None))
            .or_else(|| controls.find_action(ControlSurface::ToolPanel, &amt(ContactPhase::Down, None))).unwrap();
        let size_ref = controls.find_action(ControlSurface::Toolbar, &sz(ContactPhase::Down, None))
            .or_else(|| controls.find_action(ControlSurface::ToolPanel, &sz(ContactPhase::Down, None))).unwrap();
        let strength_ref = controls.find_action(ControlSurface::Toolbar, &strn(ContactPhase::Down, None))
            .or_else(|| controls.find_action(ControlSurface::ToolPanel, &strn(ContactPhase::Down, None))).unwrap();
        let (aid, sid, fid) = (cid(1, 1), cid(2, 1), cid(3, 1));

        if amount_first {
            assert!(s.dispatch(ControlInput::down(amount_ref, aid, 0, amt(ContactPhase::Down, Some(1.0)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::moved(aid, amt(ContactPhase::Move, Some(0.6)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::down(size_ref, sid, 0, sz(ContactPhase::Down, Some(420.0)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::moved(sid, sz(ContactPhase::Move, Some(42.0)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::down(strength_ref, fid, 0, strn(ContactPhase::Down, Some(0.4)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::moved(fid, strn(ContactPhase::Move, Some(0.8)))).unwrap().control_admitted);
        } else {
            assert!(s.dispatch(ControlInput::down(size_ref, sid, 0, sz(ContactPhase::Down, Some(420.0)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::moved(sid, sz(ContactPhase::Move, Some(42.0)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::down(strength_ref, fid, 0, strn(ContactPhase::Down, Some(0.4)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::moved(fid, strn(ContactPhase::Move, Some(0.8)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::down(amount_ref, aid, 0, amt(ContactPhase::Down, Some(1.0)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::moved(aid, amt(ContactPhase::Move, Some(0.6)))).unwrap().control_admitted);
        }

        assert!(s.dispatch(ControlInput::lost(aid)).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(sid, sz(ContactPhase::Up, Some(64.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(fid, strn(ContactPhase::Up, Some(0.85)))).unwrap().control_admitted);
        assert!((current_amount(&s) - 0.6).abs() < 1e-4, "amount_first={amount_first}");
        assert!((s.state.brush.diameter - 64.0).abs() < 1e-3, "amount_first={amount_first}");
        assert!((current_strength(&s) - 0.85).abs() < 1e-4, "amount_first={amount_first}");

        for frame in 1..=3 { s.frame(frame, frame).unwrap(); }
        assert_ne!(s.engine.document().target_raster(target).unwrap().identity(), original_raster);
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.document().target_raster(target).unwrap().identity(), original_raster);
        assert!((s.state.brush.diameter - 64.0).abs() < 1e-3, "undo restores deformation and keeps size 64");
        assert!((current_strength(&s) - 0.85).abs() < 1e-4, "undo restores deformation and keeps strength 0.85");
    }
}

#[test]
fn liquify_amount_and_size_cancel_one_without_disturbing_the_other() {
    let cid = |stream, serial| ContactId::new(stream, std::num::NonZeroU64::new(serial).unwrap());
    let amt = |phase, value| UiAction::ToolSettingContact { id: "liquify_amount".into(), phase, value, gesture_id: 0 };
    let sz = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };
    let current_amount = |s: &UiSession<Recorder>| s.state.tool_settings.iter().find(|f| f.id == "liquify_amount").unwrap().value;

    let setup = || {
        let mut s = deformed();
        s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 420.0 }).unwrap();
        invoke(&mut s, CommandId::LiquifyAdjust);
        let controls = s.test_controls();
        let amount_ref = controls.find_action(ControlSurface::Toolbar, &amt(ContactPhase::Down, None))
            .or_else(|| controls.find_action(ControlSurface::ToolPanel, &amt(ContactPhase::Down, None))).unwrap();
        let size_ref = controls.find_action(ControlSurface::Toolbar, &sz(ContactPhase::Down, None))
            .or_else(|| controls.find_action(ControlSurface::ToolPanel, &sz(ContactPhase::Down, None))).unwrap();
        let (aid, sid) = (cid(1, 1), cid(2, 1));
        assert!(s.dispatch(ControlInput::down(amount_ref, aid, 0, amt(ContactPhase::Down, Some(1.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(aid, amt(ContactPhase::Move, Some(0.6)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::down(size_ref, sid, 0, sz(ContactPhase::Down, Some(420.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(sid, sz(ContactPhase::Move, Some(42.0)))).unwrap().control_admitted);
        (s, aid, sid)
    };

    let (mut s, aid, sid) = setup();
    assert!(s.dispatch(ControlInput::cancel(sid)).unwrap().control_admitted);
    assert!((s.state.brush.diameter - 420.0).abs() < 1e-3);
    assert!((current_amount(&s) - 0.6).abs() < 1e-4);
    assert!(s.dispatch(ControlInput::moved(aid, amt(ContactPhase::Move, Some(0.3)))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::up(aid, amt(ContactPhase::Up, Some(0.3)))).unwrap().control_admitted);
    assert!(!s.dispatch(ControlInput::up(sid, sz(ContactPhase::Up, Some(64.0)))).unwrap().control_admitted);
    assert!((s.state.brush.diameter - 420.0).abs() < 1e-3);
    assert!((current_amount(&s) - 0.3).abs() < 1e-4);

    let (mut s, aid, sid) = setup();
    assert!(s.dispatch(ControlInput::cancel(aid)).unwrap().control_admitted);
    assert!((current_amount(&s) - 1.0).abs() < 1e-4);
    assert!((s.state.brush.diameter - 42.0).abs() < 1e-3);
    assert!(s.dispatch(ControlInput::up(sid, sz(ContactPhase::Up, Some(42.0)))).unwrap().control_admitted);
    assert!((current_amount(&s) - 1.0).abs() < 1e-4);
    assert!((s.state.brush.diameter - 42.0).abs() < 1e-3);
}

#[test]
fn liquify_amount_and_size_zero_gestures_run_together_and_refuse_competing_size() {
    let cid = |stream, serial| ContactId::new(stream, std::num::NonZeroU64::new(serial).unwrap());
    let amt = |phase, value| UiAction::ToolSettingContact { id: "liquify_amount".into(), phase, value, gesture_id: 0 };
    let sz = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };
    let current_amount = |s: &UiSession<Recorder>| s.state.tool_settings.iter().find(|f| f.id == "liquify_amount").unwrap().value;

    let mut s = deformed();
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 420.0 }).unwrap();
    invoke(&mut s, CommandId::LiquifyAdjust);
    let controls = s.test_controls();
    let amount_ref = controls.find_action(ControlSurface::Toolbar, &amt(ContactPhase::Down, None))
        .or_else(|| controls.find_action(ControlSurface::ToolPanel, &amt(ContactPhase::Down, None))).unwrap();
    let size_ref = controls.find_action(ControlSurface::Toolbar, &sz(ContactPhase::Down, None))
        .or_else(|| controls.find_action(ControlSurface::ToolPanel, &sz(ContactPhase::Down, None))).unwrap();

    s.dispatch(amt(ContactPhase::Down, Some(1.0))).unwrap();
    s.dispatch(amt(ContactPhase::Move, Some(0.6))).unwrap();
    s.dispatch(sz(ContactPhase::Down, Some(420.0))).unwrap();
    s.dispatch(sz(ContactPhase::Move, Some(42.0))).unwrap();
    assert!((current_amount(&s) - 0.6).abs() < 1e-4);
    assert!((s.state.brush.diameter - 42.0).abs() < 1e-3);

    let refused = cid(3, 1);
    assert!(!s.dispatch(ControlInput::down(size_ref, refused, 0, sz(ContactPhase::Down, Some(90.0)))).unwrap().control_admitted);
    assert!(!s.dispatch(ControlInput::up(refused, sz(ContactPhase::Up, Some(90.0)))).unwrap().control_admitted);
    assert!((current_amount(&s) - 0.6).abs() < 1e-4);
    assert!((s.state.brush.diameter - 42.0).abs() < 1e-3);

    s.dispatch(amt(ContactPhase::Up, Some(0.6))).unwrap();
    s.dispatch(sz(ContactPhase::Up, Some(64.0))).unwrap();
    assert!((current_amount(&s) - 0.6).abs() < 1e-4);
    assert!((s.state.brush.diameter - 64.0).abs() < 1e-3);
    s.frame(1, 1).unwrap();

    let (aid2, sid2) = (cid(4, 1), cid(5, 1));
    assert!(s.dispatch(ControlInput::down(amount_ref, aid2, 0, amt(ContactPhase::Down, Some(0.6)))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::up(aid2, amt(ContactPhase::Up, Some(0.4)))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::down(size_ref, sid2, 0, sz(ContactPhase::Down, Some(64.0)))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::up(sid2, sz(ContactPhase::Up, Some(80.0)))).unwrap().control_admitted);
    assert!((current_amount(&s) - 0.4).abs() < 1e-4);
    assert!((s.state.brush.diameter - 80.0).abs() < 1e-3);
}

#[test]
fn closing_liquify_adjust_commits_held_amount_once_retires_its_contact_and_keeps_size() {
    let cid = |stream, serial| ContactId::new(stream, std::num::NonZeroU64::new(serial).unwrap());
    let amt = |phase, value| UiAction::ToolSettingContact { id: "liquify_amount".into(), phase, value, gesture_id: 0 };
    let sz = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };
    let strn = |phase, value| UiAction::ToolSettingContact { id: "strength".into(), phase, value, gesture_id: 0 };
    let current_amount = |s: &UiSession<Recorder>| s.state.tool_settings.iter().find(|f| f.id == "liquify_amount").unwrap().value;
    let current_strength = |s: &UiSession<Recorder>| s.state.tool_settings.iter().find(|f| f.id == "strength").unwrap().value;

    let mut s = deformed();
    let before = s.engine.document().artwork.clone();
    let before_checkpoint = s.engine.checkpoint();
    invoke(&mut s, CommandId::LiquifyAdjust);
    let controls = s.test_controls();
    let amount_ref = controls.find_action(ControlSurface::ToolPanel, &amt(ContactPhase::Down, None))
        .or_else(|| controls.find_action(ControlSurface::Toolbar, &amt(ContactPhase::Down, None))).unwrap();
    let size_ref = controls.find_action(ControlSurface::Toolbar, &sz(ContactPhase::Down, None))
        .or_else(|| controls.find_action(ControlSurface::ToolPanel, &sz(ContactPhase::Down, None))).unwrap();
    let strength_ref = controls.find_action(ControlSurface::Toolbar, &strn(ContactPhase::Down, None))
        .or_else(|| controls.find_action(ControlSurface::ToolPanel, &strn(ContactPhase::Down, None))).unwrap();
    let (aid, sid, fid) = (cid(1, 1), cid(2, 1), cid(3, 1));
    assert!(s.dispatch(ControlInput::down(amount_ref, aid, 0, amt(ContactPhase::Down, None))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::moved(aid, amt(ContactPhase::Move, Some(0.6)))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::down(size_ref, sid, 0, sz(ContactPhase::Down, Some(42.0)))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::down(strength_ref, fid, 0, strn(ContactPhase::Down, Some(0.5)))).unwrap().control_admitted);
    assert!(s.liquify_preview_active());
    assert_eq!(s.engine.checkpoint(), before_checkpoint);

    invoke(&mut s, CommandId::LiquifyAdjust);
    assert!(!s.liquify_preview_active());
    assert!(s.operation.liquify.is_none());
    assert!(!s.has_active_contact(aid));
    assert!(s.has_active_contact(sid));
    assert!(s.has_active_contact(fid));
    assert!(!s.dispatch(ControlInput::moved(aid, amt(ContactPhase::Move, Some(0.2)))).unwrap().control_admitted);
    assert_eq!(s.engine.checkpoint(), before_checkpoint + 1);
    s.frame(1, 1).unwrap();
    assert_eq!(s.engine.backend().liquify_amount_batches, vec![0.6]);
    s.frame(2, 2).unwrap();
    assert!(s.engine.backend().liquify_amount_batches.is_empty());

    invoke(&mut s, CommandId::LiquifyAdjust);
    s.frame(3, 3).unwrap();
    assert!(s.operation.liquify.is_some());
    assert!(!s.liquify_preview_active());
    assert!((current_amount(&s) - 1.0).abs() < 1e-4);
    assert!(s.engine.backend().liquify_amount_batches.is_empty());

    assert!(s.dispatch(ControlInput::moved(sid, sz(ContactPhase::Move, Some(56.0)))).unwrap().control_admitted);
    assert!((s.state.brush.diameter - 56.0).abs() < 1e-3);
    assert!(s.dispatch(ControlInput::up(sid, sz(ContactPhase::Up, Some(60.0)))).unwrap().control_admitted);
    assert!((s.state.brush.diameter - 60.0).abs() < 1e-3);
    assert!(s.dispatch(ControlInput::moved(fid, strn(ContactPhase::Move, Some(0.75)))).unwrap().control_admitted);
    assert!((current_strength(&s) - 0.75).abs() < 1e-4);
    assert!(s.dispatch(ControlInput::up(fid, strn(ContactPhase::Up, Some(0.8)))).unwrap().control_admitted);
    assert!((current_strength(&s) - 0.8).abs() < 1e-4);

    let amount_ref2 = s.test_controls().find_action(ControlSurface::ToolPanel, &amt(ContactPhase::Down, None))
        .or_else(|| s.test_controls().find_action(ControlSurface::Toolbar, &amt(ContactPhase::Down, None))).unwrap();
    let aid2 = cid(1, 2);
    assert!(s.dispatch(ControlInput::down(amount_ref2, aid2, 0, amt(ContactPhase::Down, None))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::moved(aid2, amt(ContactPhase::Move, Some(0.3)))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::up(aid2, amt(ContactPhase::Up, None))).unwrap().control_admitted);
    assert!((current_amount(&s) - 0.3).abs() < 1e-4);

    assert!(s.engine.undo().unwrap());
    assert!(s.engine.undo().unwrap());
    assert_eq!(s.engine.document().artwork, before);
}

#[test]
fn held_liquify_amount_refuses_undo_and_reset_while_keeping_size_movable() {
    let cid = |stream, serial| ContactId::new(stream, std::num::NonZeroU64::new(serial).unwrap());
    let amt = |phase, value| UiAction::ToolSettingContact { id: "liquify_amount".into(), phase, value, gesture_id: 0 };
    let sz = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };
    let strn = |phase, value| UiAction::ToolSettingContact { id: "strength".into(), phase, value, gesture_id: 0 };
    let current_amount = |s: &UiSession<Recorder>| s.state.tool_settings.iter().find(|f| f.id == "liquify_amount").unwrap().value;
    let current_strength = |s: &UiSession<Recorder>| s.state.tool_settings.iter().find(|f| f.id == "strength").unwrap().value;

    let setup = || {
        let mut s = deformed();
        invoke(&mut s, CommandId::LiquifyAdjust);
        let controls = s.test_controls();
        let amount_ref = controls.find_action(ControlSurface::ToolPanel, &amt(ContactPhase::Down, None))
            .or_else(|| controls.find_action(ControlSurface::Toolbar, &amt(ContactPhase::Down, None))).unwrap();
        let size_ref = controls.find_action(ControlSurface::Toolbar, &sz(ContactPhase::Down, None))
            .or_else(|| controls.find_action(ControlSurface::ToolPanel, &sz(ContactPhase::Down, None))).unwrap();
        let strength_ref = controls.find_action(ControlSurface::Toolbar, &strn(ContactPhase::Down, None))
            .or_else(|| controls.find_action(ControlSurface::ToolPanel, &strn(ContactPhase::Down, None))).unwrap();
        let (aid, sid, fid) = (cid(1, 1), cid(2, 1), cid(3, 1));
        assert!(s.dispatch(ControlInput::down(amount_ref, aid, 0, amt(ContactPhase::Down, None))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(aid, amt(ContactPhase::Move, Some(0.6)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::down(size_ref, sid, 0, sz(ContactPhase::Down, Some(42.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::down(strength_ref, fid, 0, strn(ContactPhase::Down, Some(0.45)))).unwrap().control_admitted);
        (s, aid, sid, fid)
    };

    let (mut s, aid, sid, fid) = setup();
    let cp = s.engine.checkpoint();
    let artwork = s.engine.document().artwork.clone();
    assert!(!s.command_flags(CommandId::Undo).0);
    assert!(!s.command_flags(CommandId::LiquifyReset).0);
    assert!(s.command_flags(CommandId::LiquifyAdjust).0);

    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.checkpoint(), cp);
    assert_eq!(s.engine.document().artwork, artwork);
    assert!(s.has_active_contact(aid) && s.has_active_contact(sid) && s.has_active_contact(fid));
    assert!((current_amount(&s) - 0.6).abs() < 1e-4);
    assert!((s.state.brush.diameter - 42.0).abs() < 1e-3);
    assert!((current_strength(&s) - 0.45).abs() < 1e-4);

    assert!(s.dispatch(ControlInput::up(aid, amt(ContactPhase::Up, None))).unwrap().control_admitted);
    s.frame(1, 1).unwrap();
    assert!(s.command_flags(CommandId::Undo).0);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.checkpoint(), cp);
    assert_eq!(s.engine.document().artwork, artwork);
    assert!(s.has_active_contact(sid) && s.has_active_contact(fid));
    assert!(s.dispatch(ControlInput::moved(sid, sz(ContactPhase::Move, Some(56.0)))).unwrap().control_admitted);
    assert!((s.state.brush.diameter - 56.0).abs() < 1e-3);
    assert!(s.dispatch(ControlInput::up(sid, sz(ContactPhase::Up, Some(60.0)))).unwrap().control_admitted);
    assert!((s.state.brush.diameter - 60.0).abs() < 1e-3);
    assert!(s.dispatch(ControlInput::moved(fid, strn(ContactPhase::Move, Some(0.7)))).unwrap().control_admitted);
    assert!((current_strength(&s) - 0.7).abs() < 1e-4);
    assert!(s.dispatch(ControlInput::up(fid, strn(ContactPhase::Up, Some(0.75)))).unwrap().control_admitted);
    assert!((current_strength(&s) - 0.75).abs() < 1e-4);

    let (mut s, aid, sid, fid) = setup();
    let cp = s.engine.checkpoint();
    let undo_len = s.engine.undo_len();
    assert!(!s.command_flags(CommandId::LiquifyReset).0);
    invoke(&mut s, CommandId::LiquifyReset);
    assert_eq!(s.engine.checkpoint(), cp);
    assert_eq!(s.engine.undo_len(), undo_len);
    assert!(s.operation.liquify.is_some());
    assert!((current_amount(&s) - 0.6).abs() < 1e-4);
    assert!(s.has_active_contact(aid) && s.has_active_contact(sid) && s.has_active_contact(fid));

    assert!(s.dispatch(ControlInput::up(aid, amt(ContactPhase::Up, None))).unwrap().control_admitted);
    s.frame(1, 1).unwrap();
    assert!(s.command_flags(CommandId::LiquifyReset).0);
    invoke(&mut s, CommandId::LiquifyReset);
    assert!(s.operation.liquify.is_none());
    assert!(s.has_active_contact(sid) && s.has_active_contact(fid));
    assert!(s.dispatch(ControlInput::moved(sid, sz(ContactPhase::Move, Some(52.0)))).unwrap().control_admitted);
    assert!((s.state.brush.diameter - 52.0).abs() < 1e-3);
    assert!(s.dispatch(ControlInput::moved(fid, strn(ContactPhase::Move, Some(0.65)))).unwrap().control_admitted);
    assert!((current_strength(&s) - 0.65).abs() < 1e-4);
}
