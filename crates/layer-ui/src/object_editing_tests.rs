use super::*;
use crate::session::test_support::{Recorder, assert_live_artwork_eq, launched, event, invoke, key, pen_at, select, rectangle};
use layer_core::{Document, DocumentNames, ImageObject, PortableId, SceneScope, color::source::rgba8_source};

fn translate(x: f64, y: f64) -> Affine64 { Affine64([1., 0., 0., 1., x, y]) }
fn session() -> UiSession<Recorder> {
    session_for(Platform::Gtk)
}
fn session_for(platform: Platform) -> UiSession<Recorder> {
    launched(UiSession::new(Recorder { tiled_sources: true, ..Default::default() },
        Document::new(PortableId::random(), 1000, 1000, DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }), [1000, 1000], platform).unwrap())
}

#[test]
fn image_transform_tiles_stay_active_and_toggle_their_drawer_only_where_settings_are_in_panels() {
    let control=ToolbarControl::Command {command:CommandId::ScaleRotate};
    for platform in [Platform::Gtk,Platform::Web] {
        for viewport in [[412,891],[891,412],[1024,900]] {
            let mut s=session_for(platform);
            let (layer,_)=add(&mut s,"Photo",None,translate(100.,100.),0);
            activate(&mut s,layer);
            let mut layout=WorkspacePreset::Illustrator.layout(platform);
            let (action,anchor)=if viewport[0].min(viewport[1])<480 {
                let tile=layout.effective_phone_grid(WorkspacePreset::Illustrator).tiles.iter()
                    .find(|tile|tile.kind==crate::PhoneTileKind::Control(control)).unwrap().id;
                (UiAction::Phone {action:PhoneAction::Tool {tile}},DrawerAnchor::Phone {anchor:PhoneDrawerAnchor::Tool(tile)})
            } else {
                let panel=layout.add_toolbar(None,"Transform",&[control]).unwrap();
                let tile=layout.panel(panel).unwrap().tiles()[0].id;
                (UiAction::ActivateTile {panel,tile},DrawerAnchor::Tile {panel,tile})
            };
            let mut workspace=s.state.workspace.clone();workspace.layout=layout;
            s.dispatch(UiAction::RestoreWorkspace {workspace:Box::new(workspace)}).unwrap();
            s.state.phone.preset=WorkspacePreset::Illustrator;
            s.set_viewport(viewport.map(|v|v as f32),viewport).unwrap();
            s.dispatch(action.clone()).unwrap();
            assert_eq!(s.state.layer_tools.tool,LayerCanvasTool::Transform);
            assert!(s.command(CommandId::ScaleRotate).selected);
            let tile=match anchor {
                DrawerAnchor::Phone {anchor:PhoneDrawerAnchor::Tool(tile)}=>s.state.phone_tools().into_iter().find(|view|view.id==Some(tile)).unwrap(),
                DrawerAnchor::Tile {panel,tile}=>s.panel_view(panel).unwrap().tiles.into_iter().find(|view|view.id==Some(tile)).unwrap(),
                _=>unreachable!(),
            };
            assert!(tile.choice.selected);
            assert!(s.state.customization.drawer.is_none());
            s.dispatch(action.clone()).unwrap();
            if matches!(anchor,DrawerAnchor::Phone {..}) {
                assert_eq!(s.state.layer_tools.tool,LayerCanvasTool::Transform);
                assert!(s.state.customization.drawer.is_none(),"phone tiles keep settings on the bar like desktop Sketch");
                continue;
            }
            assert_eq!(s.state.customization.drawer.as_ref().unwrap().anchor,anchor);
            s.dispatch(action).unwrap();
            assert!(s.state.customization.drawer.is_none());
        }
    }
}

#[test]
fn imported_placement_keeps_its_reservation_until_apply_or_cancel() {
    for apply in [false,true] {
        let budget=layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {
            override_bytes:Some(2<<30),..Default::default()
        });
        let document=Document::new(PortableId::random(),1000,1000,DocumentNames {paint:"Ink".into(),paper:"Paper".into()})
            .with_memory(layer_core::DocumentMemory::new(budget.clone(),None));
        let mut s=launched(UiSession::new(Recorder {tiled_sources:true,..Default::default()},document,[1000,1000],Platform::Gtk).unwrap());
        let reservation=budget.admit_import(1024*1024).unwrap();
        let source=std::sync::Arc::unwrap_or_clone(rgba8_source([32;2],|x,y|[x as u8,y as u8,7,255]));
        let prepared=crate::PreparedImages::from_parts(vec![("Photo".into(),source)],Some(reservation.clone()),budget.clone(),None);
        s.place_image_objects(prepared,None,None,true,false).unwrap();
        assert!(reservation.active());assert!(budget.snapshot().reserved_bytes>0);
        invoke(&mut s,if apply {CommandId::ApplyTransform}else{CommandId::CancelTransform});
        assert!(!s.objects.placing());
        assert!(!reservation.active());assert_eq!(budget.snapshot().reserved_bytes,0);
        assert_eq!(s.engine.document().artwork.objects.len(),usize::from(apply));
        assert_eq!(s.engine.can_undo(),apply);
    }
}

#[test]
fn placement_apply_restores_the_tool_and_import_applies_an_open_placement() {
    for tool in [LayerCanvasTool::Paint, LayerCanvasTool::Move] {
        let mut s = session();
        s.layer_action(LayerAction::Tool { tool }).unwrap();
        let checkpoint = s.engine.checkpoint();
        s.place_layer_source("Photo", std::sync::Arc::unwrap_or_clone(rgba8_source([20, 10], |_, _| [255; 4])), None).unwrap();
        let selected = s.selected_objects();
        let active = s.engine.document().working.occurrence;
        invoke(&mut s, CommandId::ApplyTransform);
        assert_eq!(s.layer_interaction.tool, tool);
        assert_eq!(s.selected_objects(), selected);
        assert_eq!(s.engine.document().working.occurrence, active);
        s.frame(1, 1).unwrap();
        assert_eq!(s.state.canvas_bar.is_some(), tool == LayerCanvasTool::Move);
        assert_ne!(s.engine.checkpoint(), checkpoint);
        s.place_layer_source("Next", std::sync::Arc::unwrap_or_clone(rgba8_source([20, 10], |_, _| [255; 4])), None).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::ImportImage }).unwrap();
        assert!(!s.objects.placing());
        assert_eq!(s.layer_interaction.tool, tool);
        assert!(s.state.requests.iter().any(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Place })));
    }
}
fn image(extent: [u32; 2]) -> layer_core::Image { rgba8_source(extent, |x, y| [x as u8, y as u8, 7, 255]).into() }
fn add(s: &mut UiSession<Recorder>, name: &str, parent: Option<OccurrenceHandle>, affine: Affine64, at: usize) -> (OccurrenceHandle, ImageObjectHandle) {
    let mut object = ImageObject::new(image([100, 100]));
    object.affine = affine;
    let (layer, edit) = s.engine.document().create_object_layer_edit(name, object, parent, at).unwrap();
    s.engine.apply_edit(edit).unwrap();
    (layer, s.engine.document().scene().object_handle(layer).unwrap())
}
fn owner(s: &UiSession<Recorder>, object: ImageObjectHandle) -> OccurrenceHandle {
    s.engine.document().scene().object_owner(object).unwrap()
}
fn activate(s: &mut UiSession<Recorder>, layer: OccurrenceHandle) {
    s.layer_action(LayerAction::Select { id: occurrence_token(layer), mask: false }).unwrap();
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Move }).unwrap();
    s.refresh_document();
}
fn fixture() -> (UiSession<Recorder>, OccurrenceHandle, [ImageObjectHandle; 2]) {
    let mut s = session();
    let (_, back) = add(&mut s, "Back", None, translate(100., 100.), 0);
    let (layer, front) = add(&mut s, "Front", None, translate(160., 100.), 0);
    activate(&mut s, layer);
    (s, layer, [front, back])
}
fn affine(s: &UiSession<Recorder>, object: ImageObjectHandle) -> Affine64 { s.engine.document().scene().object(object).unwrap().affine }
fn live(artwork: &layer_core::Artwork) -> String {
    format!("{:?}", (artwork.stacks.iter().collect::<Vec<_>>(), artwork.occurrences.iter().collect::<Vec<_>>(),
        artwork.objects.iter().map(|(h, id, o)| (h, id, o.affine)).collect::<Vec<_>>(), artwork.coverage.iter().count()))
}
fn near(actual: Affine64, expected: Affine64) { assert!(actual.0.iter().zip(expected.0).all(|(a, b)| (a - b).abs() < 1e-3), "{actual:?} != {expected:?}"); }
fn selected(s: &UiSession<Recorder>) -> BTreeSet<ImageObjectHandle> { s.engine.document().selected_objects() }
fn pen(s: &mut UiSession<Recorder>, phase: PenPhase, at: [f32; 2]) {
    pen_at(s, 1, phase, at);
    s.frame(1, 1).unwrap();
}
fn click(s: &mut UiSession<Recorder>, at: [f32; 2]) {
    pen(s, PenPhase::Down, at);
    pen(s, PenPhase::Up, at);
}
fn drag(s: &mut UiSession<Recorder>, from: [f32; 2], to: [f32; 2]) {
    pen(s, PenPhase::Down, from);
    pen(s, PenPhase::Move, [(from[0] + to[0]) * 0.5, (from[1] + to[1]) * 0.5]);
    pen(s, PenPhase::Move, to);
    pen(s, PenPhase::Up, to);
}

#[test]
fn move_picks_front_to_back_across_layers_and_a_miss_clears_layer_selection() {
    let (mut s, layer, [front, back]) = fixture();
    let (other, far) = add(&mut s, "Far", None, translate(600., 600.), 0);
    activate(&mut s, layer);
    click(&mut s, [230., 180.]);
    assert_eq!(selected(&s), [front].into());
    click(&mut s, [120., 180.]);
    assert_eq!(selected(&s), [back].into());
    click(&mut s, [650., 650.]);
    assert_eq!(s.engine.document().working.occurrence, Some(other));
    assert_eq!(selected(&s), [far].into());
    click(&mut s, [900., 50.]);
    assert!(selected(&s).is_empty());
    assert_eq!(s.engine.document().working.occurrence, None);
    assert_eq!(affine(&s, far), translate(600., 600.));
}

#[test]
fn clearing_layer_selection_still_allows_frontmost_picking_and_shift_selection() {
    for tool in [LayerCanvasTool::Move, LayerCanvasTool::Transform] {
        let (mut s, layer, [front, back]) = fixture();
        s.layer_action(LayerAction::Tool { tool }).unwrap();
        key(&mut s, "Escape", true, false, false);
        key(&mut s, "Escape", false, false, false);
        let cleared = s.engine.document().working.clone();
        let checkpoint = s.engine.checkpoint();
        assert_eq!(cleared.occurrence, None);
        assert!(cleared.layer_selection.is_empty());
        click(&mut s, [180., 140.]);
        assert_eq!(selected(&s), [front].into());
        assert_eq!(s.engine.document().working.occurrence, Some(layer));
        s.interaction.modifiers = Modifiers { shift: true, ..Default::default() };
        click(&mut s, [120., 160.]);
        assert_eq!(selected(&s), [front, back].into());
        assert_eq!(s.engine.document().working.occurrence, Some(owner(&s, back)));
        assert_eq!(affine(&s, front), translate(160., 100.));
        assert_eq!(affine(&s, back), translate(100., 100.));
        assert_eq!(s.engine.checkpoint(), checkpoint);
    }
}

#[test]
fn cancelling_a_pick_and_drag_restores_cleared_layer_selection() {
    let (mut s, _, [front, back]) = fixture();
    click(&mut s, [900., 50.]);
    let cleared = s.engine.document().working.clone();
    let checkpoint = s.engine.checkpoint();
    assert_eq!(cleared.occurrence, None);
    assert!(cleared.layer_selection.is_empty());
    pen(&mut s, PenPhase::Down, [180., 140.]);
    assert_eq!(selected(&s), [front].into());
    pen(&mut s, PenPhase::Move, [200., 150.]);
    near(affine(&s, front), translate(180., 110.));
    pen(&mut s, PenPhase::Cancel, [200., 150.]);
    assert_eq!(s.engine.document().working.occurrence, cleared.occurrence);
    assert_eq!(s.engine.document().working.layer_selection, cleared.layer_selection);
    assert_eq!(s.engine.document().working.layer_anchor, cleared.layer_anchor);
    assert_eq!(affine(&s, front), translate(160., 100.));
    assert_eq!(affine(&s, back), translate(100., 100.));
    assert_eq!(s.engine.checkpoint(), checkpoint);
}

#[test]
fn touch_can_pick_without_layer_selection_but_empty_canvas_and_pixel_mask_contexts_cannot() {
    use crate::session::test_support::{on_surface, pointer_input};
    let (mut s, layer, _) = fixture();
    key(&mut s, "Escape", true, false, false);
    key(&mut s, "Escape", false, false, false);
    assert_eq!(s.engine.document().working.occurrence, None);
    let surface = |s: &UiSession<Recorder>, p: [f32; 2]| {
        let q = on_surface(s, Point { x: p[0], y: p[1] }); [q.x, q.y]
    };
    let touch = |id, phase, position| pointer_input(id, phase, PointerKind::Touch, PointerButton::Primary, position, 0);
    let inside = surface(&s, [180., 140.]);
    assert!(s.object_touch_target(inside));
    assert!(s.input(touch(7, ContactPhase::Down, inside)).unwrap().paint);
    s.input(touch(7, ContactPhase::Cancel, inside)).unwrap();
    let cleared = s.engine.document().working.clone();
    let checkpoint = s.engine.checkpoint();
    let camera = s.state.camera.document_to_surface();
    let outside = surface(&s, [900., 50.]);
    let moved = [outside[0] + 30., outside[1] + 20.];
    let second = [outside[0], outside[1] + 100.];
    let second_moved = [moved[0], moved[1] + 100.];
    assert!(!s.object_touch_target(outside));
    for (id, phase, position) in [(7, ContactPhase::Down, outside), (8, ContactPhase::Down, second),
        (7, ContactPhase::Move, moved), (8, ContactPhase::Move, second_moved),
        (7, ContactPhase::Up, moved), (8, ContactPhase::Up, second_moved)] {
        assert!(!s.input(touch(id, phase, position)).unwrap().paint);
    }
    assert_ne!(s.state.camera.document_to_surface(), camera);
    assert_eq!(s.engine.document().working, cleared);
    assert_eq!(s.engine.checkpoint(), checkpoint);
    select(&mut s, rectangle([120., 120., 180., 180.]));
    assert!(!s.object_touch_target(surface(&s, [180., 140.])));
    assert!(!s.object_picking_enabled());
    invoke(&mut s, CommandId::Deselect);
    activate(&mut s, layer);
    let id = occurrence_token(layer);
    s.layer_action(LayerAction::AddMask { id, replace: false }).unwrap();
    s.layer_action(LayerAction::Select { id, mask: true }).unwrap();
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Move }).unwrap();
    assert!(matches!(s.engine.document().working.target, Some(SourceTarget::Coverage(_))));
    assert!(!s.object_touch_target(surface(&s, [180., 140.])));
    assert!(!s.object_picking_enabled());
}

#[test]
fn object_transform_target_respects_pixel_and_mixed_layer_selections() {
    let (mut s, layer, [front, back]) = fixture();
    s.select_objects(layer, [front, back].into()).unwrap();
    assert_eq!(s.object_target(), Some(layer));
    select(&mut s, rectangle([120., 120., 180., 180.]));
    assert!(s.object_target().is_none(), "pixel selection must not transform whole images");
    assert_eq!(selected(&s), [front, back].into());
    invoke(&mut s, CommandId::Deselect);
    assert_eq!(s.object_target(), Some(layer));
    let paint = *s.engine.document().scene().order().iter().find(|h| s.engine.document().scene().paint_source(**h).is_some()).unwrap();
    s.set_selected_layers([layer, paint].into()).unwrap();
    assert!(s.object_target().is_none(), "an object-only transform cannot ignore selected paint");
}

#[test]
fn a_drag_whose_first_moves_arrive_before_a_frame_moves_the_image() {
    let (mut s, _, [front, _]) = fixture();
    let checkpoint = s.engine.checkpoint();
    pen_at(&mut s, 1, PenPhase::Down, [230., 180.]);
    pen_at(&mut s, 1, PenPhase::Move, [240., 185.]);
    pen_at(&mut s, 1, PenPhase::Move, [250., 190.]);
    s.frame(1, 1).unwrap();
    pen(&mut s, PenPhase::Up, [250., 190.]);
    near(affine(&s, front), translate(180., 110.));
    assert_ne!(s.engine.checkpoint(), checkpoint);
}

#[test]
fn shift_click_adds_and_removes_object_layers() {
    let (mut s, layer, [front, back]) = fixture();
    let (other, far) = add(&mut s, "Far", None, translate(600., 600.), 0);
    activate(&mut s, layer);
    for (index, (at, expected)) in [([230., 180.], BTreeSet::from([front])), ([120., 180.], BTreeSet::from([front, back])), ([230., 180.], BTreeSet::from([back]))].into_iter().enumerate() {
        s.interaction.modifiers = Modifiers { shift: index != 0, ..Default::default() };
        click(&mut s, at);
        assert_eq!(selected(&s), expected);
    }
    s.interaction.modifiers = Modifiers { shift: true, ..Default::default() };
    click(&mut s, [650., 650.]);
    assert_eq!((s.engine.document().working.occurrence, selected(&s)), (Some(other), BTreeSet::from([back, far])));
    assert_eq!(affine(&s, far), translate(600., 600.));
}

#[test]
fn a_drag_previews_from_binary64_starts_and_commits_one_undo_step() {
    let (mut s, _, [front, back]) = fixture();
    s.layer_edit(Edit::Batch(vec![s.engine.document().set_image_object_affines_edit(&[(front, translate(160.25, 100.125))]).unwrap()])).unwrap();
    let checkpoint = s.engine.checkpoint();
    drag(&mut s, [230., 180.], [240., 205.]);
    near(affine(&s, front), translate(170.25, 125.125));
    assert_eq!(affine(&s, back), translate(100., 100.));
    assert_eq!(s.engine.backend().moving_layer, None);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(affine(&s, front), translate(160.25, 100.125));
    assert_eq!(s.engine.checkpoint(), checkpoint);
    invoke(&mut s, CommandId::Redo);
    near(affine(&s, front), translate(170.25, 125.125));
}

#[test]
fn a_cancelled_drag_and_cancelled_alt_copy_leave_no_records_or_history() {
    let (mut s, _, [front, _]) = fixture();
    click(&mut s, [230., 180.]);
    let artwork = s.engine.document().artwork.clone();
    let checkpoint = s.engine.checkpoint();
    pen(&mut s, PenPhase::Down, [230., 180.]);
    pen(&mut s, PenPhase::Move, [250., 180.]);
    assert_eq!(s.engine.backend().moving_layer, s.engine.document().working.occurrence);
    pen(&mut s, PenPhase::Cancel, [250., 180.]);
    assert_eq!(live(&s.engine.document().artwork), live(&artwork));
    assert_eq!(s.engine.checkpoint(), checkpoint);
    s.interaction.modifiers = Modifiers { alt: true, ..Default::default() };
    pen(&mut s, PenPhase::Down, [230., 180.]);
    pen(&mut s, PenPhase::Move, [270., 180.]);
    assert_eq!(s.engine.document().artwork.objects.iter().count(), 3);
    pen(&mut s, PenPhase::Cancel, [270., 180.]);
    assert_eq!(live(&s.engine.document().artwork), live(&artwork));
    assert_eq!(s.engine.checkpoint(), checkpoint);
    pen(&mut s, PenPhase::Down, [230., 180.]);
    pen(&mut s, PenPhase::Move, [270., 180.]);
    pen(&mut s, PenPhase::Up, [270., 180.]);
    let copy = *selected(&s).iter().next().unwrap();
    assert_ne!(copy, front);
    assert_eq!(affine(&s, front), translate(160., 100.));
    near(affine(&s, copy), translate(200., 100.));
    assert!(s.engine.document().scene().object(copy).unwrap().image.same_owner(&s.engine.document().scene().object(front).unwrap().image));
    invoke(&mut s, CommandId::Undo);
    assert_eq!(live(&s.engine.document().artwork), live(&artwork));
}

#[test]
fn held_arrow_nudges_coalesce_into_one_step_and_escape_cancels() {
    let (mut s, layer, [front, _]) = fixture();
    s.select_objects(layer, [front].into()).unwrap();
    let checkpoint = s.engine.checkpoint();
    for (shift, repeat) in [(false, false), (false, true), (true, true)] {
        s.input(UiInput::Key { latin: None, key: "ArrowRight".into(), pressed: true, repeat, modifiers: Modifiers { shift, ..Default::default() }, editing: false, divider: None }).unwrap();
    }
    assert_eq!(affine(&s, front), translate(172., 100.));
    assert_eq!(s.engine.checkpoint(), checkpoint);
    key(&mut s, "ArrowRight", false, false, false);
    assert_ne!(s.engine.checkpoint(), checkpoint);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(affine(&s, front), translate(160., 100.));
    key(&mut s, "ArrowDown", true, false, false);
    assert_eq!(affine(&s, front), translate(160., 101.));
    key(&mut s, "Escape", true, false, false);
    assert_eq!(affine(&s, front), translate(160., 100.));
    assert_eq!(selected(&s), [front].into(), "Escape cancels the live nudge before clearing the selection");
    key(&mut s, "ArrowDown", false, false, false);
    key(&mut s, "Escape", false, false, false);
    key(&mut s, "Escape", true, false, false);
    assert!(selected(&s).is_empty());
}

#[test]
fn selection_shortcuts_edit_pixels_while_layer_actions_duplicate_and_delete_images() {
    let (mut s, layer, [front, back]) = fixture();
    select(&mut s, rectangle([0., 0., 50., 50.]));
    let pixels = s.engine.document().working.selection.clone();
    let selected_layers = s.engine.document().working.layer_selection.clone();
    assert_eq!(s.command(CommandId::SelectAll).label, CommandId::SelectAll.localized_label(s.localization()));
    invoke(&mut s, CommandId::SelectAll);
    assert_ne!(s.engine.document().working.selection, pixels);
    assert_eq!(s.engine.document().working.layer_selection, selected_layers);
    invoke(&mut s, CommandId::Deselect);
    assert!(s.engine.document().working.selection.is_none());
    assert_eq!(selected(&s), [front].into());
    s.layer_action(LayerAction::DuplicateSelected).unwrap();
    let copy = *selected(&s).iter().next().unwrap();
    let copy_layer = owner(&s, copy);
    assert_ne!(copy_layer, layer);
    assert!(s.engine.document().scene().object(copy).unwrap().image.same_owner(&s.engine.document().scene().object(front).unwrap().image));
    s.layer_action(LayerAction::DeleteSelected).unwrap();
    assert!(s.engine.document().scene().occurrence(copy_layer).is_none());
    assert!(s.engine.document().scene().object(front).is_some());
    assert!(s.engine.document().scene().object(back).is_some());
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().scene().object_handle(copy_layer), Some(copy));
}

#[test]
fn transform_commands_apply_exact_document_space_maps_about_the_pivot() {
    let (mut s, layer, [front, back]) = fixture();
    s.select_objects(layer, [front, back].into()).unwrap();
    invoke(&mut s, CommandId::TransformFlipHorizontal);
    assert_eq!(affine(&s, front), Affine64([-1., 0., 0., 1., 200., 100.]));
    assert_eq!(affine(&s, back), Affine64([-1., 0., 0., 1., 260., 100.]));
    invoke(&mut s, CommandId::TransformFlipHorizontal);
    invoke(&mut s, CommandId::TransformRotateRight);
    assert_eq!(affine(&s, front), Affine64([0., 1., -1., 0., 230., 130.]));
    invoke(&mut s, CommandId::Undo);
    assert_eq!(affine(&s, front), translate(160., 100.));
    s.select_objects(layer, [front].into()).unwrap();
    drag(&mut s, [230., 180.], [250., 180.]);
    s.select_objects(layer, [back].into()).unwrap();
    invoke(&mut s, CommandId::TransformAgain);
    near(affine(&s, back), translate(120., 100.));
    s.layer_edit(s.engine.document().set_image_object_affines_edit(&[(back, Affine64([0., -3., 2., 0., 10., 20.]))]).unwrap()).unwrap();
    invoke(&mut s, CommandId::PlacementOriginalSize);
    let restored = affine(&s, back);
    let centre = |a: Affine64| a.map([50., 50.]);
    assert_eq!(centre(restored), centre(Affine64([0., -3., 2., 0., 10., 20.])));
    assert!((restored.0[0] - 0.).abs() < 1e-12 && (restored.0[1] + 1.).abs() < 1e-12 && (restored.0[2] - 1.).abs() < 1e-12 && restored.0[3].abs() < 1e-12);
    invoke(&mut s, CommandId::TransformNearest);
    assert_eq!(s.engine.document().scene().object(back).unwrap().interpolation, ImageInterpolation::Nearest);
    assert!(s.command(CommandId::TransformNearest).selected);
    assert!(!s.command(CommandId::TransformBicubic).enabled);
    assert!(!s.command(CommandId::TransformDistort).enabled);
}

#[test]
fn original_size_uses_the_orthogonal_polar_factor_and_keeps_mirrors() {
    for affine in [Affine64([2., 0., 0., 3., 5., 7.]), Affine64([0.5, 1., -2., 0.25, -3., 4.]), Affine64([-2., 0.5, 0.5, 3., 1., 1.])] {
        let result = original_size(affine, [10, 6]);
        let [a, b, c, d, _, _] = result.0;
        assert!((a * a + b * b - 1.).abs() < 1e-12 && (c * c + d * d - 1.).abs() < 1e-12 && (a * c + b * d).abs() < 1e-12);
        let original_det = affine.0[0] * affine.0[3] - affine.0[1] * affine.0[2];
        assert_eq!((a * d - b * c).signum(), original_det.signum());
        let [x, y] = result.map([5., 3.]);
        let [u, v] = affine.map([5., 3.]);
        assert!((x - u).abs() < 1e-12 && (y - v).abs() < 1e-12);
    }
}

#[test]
fn the_object_canvas_bar_names_image_commands() {
    let (mut s, layer, [front, _]) = fixture();
    s.select_objects(layer, [front].into()).unwrap();
    s.frame(1, 1).unwrap();
    let bar = s.state.canvas_bar.clone().expect("an image canvas bar");
    let l = s.localization();
    let original = bar.items.iter().find_map(|item| match &item.option {
        ToolOption::Action { state, .. } if state.id == CommandId::PlacementOriginalSize => Some((item.icon_only, state.label.clone())),
        _ => None,
    });
    assert_eq!(original, Some((true, l.text(MessageId::OBJECTS_ORIGINAL_SIZE))), "an icon named in its tooltip");
    let more = s.canvas_bar_menu(bar.context, bar.items.len()).unwrap();
    let interpolation = more.sections.iter().flatten().find(|item| !item.sections.is_empty()).expect("Interpolation in More");
    let labels: Vec<&str> = interpolation.sections.iter().flatten().map(|item| item.label.as_str()).collect();
    assert!(labels.contains(&l.text(MessageId::OBJECTS_INTERPOLATION_LINEAR).as_ref()), "{labels:?}");
}

#[test]
fn object_rows_use_ordinary_layer_selection_order_visibility_and_menus() {
    let (mut s, front_layer, [front, back]) = fixture();
    let back_layer = owner(&s, back);
    let (far_layer, far) = add(&mut s, "Far", None, translate(600., 600.), 0);
    s.refresh_document();
    let row = |s: &UiSession<Recorder>, layer| s.state.layers.iter().find(|row| row.id == occurrence_token(layer)).unwrap().clone();
    for (layer, label) in [(front_layer, "Front"), (back_layer, "Back"), (far_layer, "Far")] {
        let row = row(&s, layer);
        assert_eq!(row.label, label);
        assert!(row.object && row.has_thumbnail);
        assert_eq!(layer_render::ThumbnailTarget::from_wire_id(row.id), Some(layer_render::ThumbnailTarget::Occurrence(layer)));
    }
    assert!(object_handle(occurrence_token(front_layer)).is_err());
    assert!(occurrence_handle(object_token(front)).is_err());
    s.layer_action(LayerAction::Select { id: occurrence_token(back_layer), mask: false }).unwrap();
    assert_eq!(selected(&s), [back].into());
    invoke(&mut s, CommandId::RaiseLayer);
    let order = s.engine.document().scene().order();
    assert!(order.iter().position(|h| *h == back_layer).unwrap() < order.iter().position(|h| *h == front_layer).unwrap());
    s.layer_action(LayerAction::Reparent { id: occurrence_token(back_layer), parent: None, index: 2 }).unwrap();
    assert_eq!(s.engine.document().scene().order()[2], back_layer);
    s.layer_action(LayerAction::Visibility { id: occurrence_token(front_layer), value: false }).unwrap();
    s.refresh_document();
    assert!(!row(&s, front_layer).visible);
    s.layer_action(LayerAction::SelectRow { id: occurrence_token(far_layer), extend: false, toggle: true }).unwrap();
    assert_eq!(selected(&s), [back, far].into());
    let menu = s.layer_menu_with(occurrence_token(far_layer), false, true).unwrap();
    assert!(menu.sections.iter().flatten().any(|item| item.action.as_ref().map(UiAction::unscoped) == Some(&UiAction::Layer { action: LayerAction::DeleteSelected }) && item.enabled));
}

#[test]
fn placement_inserts_objects_with_one_commit_and_cancel_leaves_no_records() {
    let mut s = session();
    let source = || rgba8_source([200, 100], |x, _| [x as u8, 0, 0, 255]);
    let artwork = s.engine.document().artwork.clone();
    let checkpoint = s.engine.checkpoint();
    s.place_layer_sources(vec![("Photo".into(), std::sync::Arc::unwrap_or_clone(source()))], Some(Point { x: 300., y: 300. }), None).unwrap();
    assert!(s.objects.placing());
    let layer = s.engine.document().working.occurrence.unwrap();
    let object = *selected(&s).iter().next().unwrap();
    assert_eq!(affine(&s, object), translate(200., 250.));
    drag(&mut s, [250., 320.], [260., 320.]);
    near(affine(&s, object), translate(210., 250.));
    assert_eq!(s.engine.checkpoint(), checkpoint);
    invoke(&mut s, CommandId::CancelTransform);
    assert!(!s.objects.placing());
    assert_eq!(live(&s.engine.document().artwork), live(&artwork));
    assert_eq!(s.engine.checkpoint(), checkpoint);
    s.place_layer_sources(vec![("Photo".into(), std::sync::Arc::unwrap_or_clone(source()))], Some(Point { x: 300., y: 300. }), None).unwrap();
    drag(&mut s, [250., 320.], [260., 320.]);
    invoke(&mut s, CommandId::ApplyTransform);
    let layer = s.engine.document().working.occurrence.unwrap_or(layer);
    let first = *selected(&s).iter().next().unwrap();
    near(affine(&s, first), translate(210., 250.));
    assert_eq!(s.engine.document().scene().object_handle(layer), Some(first));
    s.place_layer_sources(vec![("Second".into(), std::sync::Arc::unwrap_or_clone(source()))], None, None).unwrap();
    invoke(&mut s, CommandId::ApplyTransform);
    let second_layer = s.engine.document().working.occurrence.unwrap();
    assert_ne!(second_layer, layer, "a second paste creates its own sibling layer");
    assert_eq!(s.engine.document().artwork.objects.len(), 2);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().scene().object_handle(layer), Some(first));
    assert!(s.engine.document().scene().occurrence(second_layer).is_none());
    s.place_layer_sources(vec![("Third".into(), std::sync::Arc::unwrap_or_clone(source()))], None, None).unwrap();
    assert!(!s.command(CommandId::Undo).enabled && !s.command(CommandId::Redo).enabled);
    assert_eq!(s.command_disabled_reason(CommandId::Undo).as_deref(), Some("Nothing to undo"));
    assert_eq!(s.command_disabled_reason(CommandId::Redo).as_deref(), Some("Nothing to redo"));
    assert!(s.dispatch(UiAction::Invoke { command: CommandId::Undo }).is_err());
    assert!(s.objects.placing());
    invoke(&mut s, CommandId::CancelTransform);
    assert!(!s.objects.placing());
    assert_eq!(s.engine.document().scene().object_handle(layer), Some(first));
    assert_eq!(s.engine.document().artwork.objects.len(), 1);
}

#[test]
fn placement_picking_keeps_existing_images_out_of_the_provisional_edit() {
    for finish in [CommandId::CancelTransform, CommandId::ApplyTransform] {
        let (mut s, _, [front, back]) = fixture();
        let original = s.engine.document().clone();
        let checkpoint = s.engine.checkpoint();
        let sources: Vec<(String, layer_core::color::source::SourceImage)> = [([200, 100], "First"), ([100, 80], "Second")].into_iter()
            .map(|(extent, name)| (name.into(), std::sync::Arc::unwrap_or_clone(rgba8_source(extent, |_, _| [255; 4])))).collect();
        s.place_layer_sources(sources, Some(Point { x: 600., y: 600. }), None).unwrap();
        let provisional = selected(&s);
        let layers = s.engine.document().working.layer_selection.clone();
        let active = s.engine.document().working.occurrence;
        let starts: Vec<_> = provisional.iter().map(|h| (*h, affine(&s, *h))).collect();
        assert_eq!(provisional.len(), 2);
        for shift in [false, true] {
            s.interaction.modifiers = Modifiers { shift, ..Default::default() };
            for point in [[180., 140.], [120., 160.], [900., 50.]] {
                drag(&mut s, point, [point[0] + 20., point[1] + 10.]);
                assert_eq!(selected(&s), provisional);
                assert_eq!(s.engine.document().working.layer_selection, layers);
                assert_eq!(s.engine.document().working.occurrence, active);
                for (object, start) in &starts { assert_eq!(affine(&s, *object), *start); }
                assert_eq!(affine(&s, front), translate(160., 100.));
                assert_eq!(affine(&s, back), translate(100., 100.));
            }
        }
        drag(&mut s, [535., 620.], [555., 620.]);
        assert_eq!(selected(&s), provisional);
        for (object, start) in &starts { near(affine(&s, *object), translate(20., 0.).compose(*start)); }
        assert_eq!(affine(&s, front), translate(160., 100.));
        assert_eq!(affine(&s, back), translate(100., 100.));
        assert_eq!(s.engine.checkpoint(), checkpoint);
        s.interaction.modifiers = Modifiers::default();
        invoke(&mut s, finish);
        assert!(!s.objects.placing());
        if finish == CommandId::ApplyTransform {
            assert_eq!(s.engine.document().artwork.objects.len(), original.artwork.objects.len() + 2);
            assert_eq!(affine(&s, front), translate(160., 100.));
            assert_eq!(affine(&s, back), translate(100., 100.));
            let accepted = s.engine.document().clone();
            invoke(&mut s, CommandId::Undo);
            assert_live_artwork_eq(s.engine.document(), &original);
            assert_eq!(s.engine.checkpoint(), checkpoint);
            invoke(&mut s, CommandId::Redo);
            assert_live_artwork_eq(s.engine.document(), &accepted);
        } else {
            assert_live_artwork_eq(s.engine.document(), &original);
            assert_eq!(s.engine.checkpoint(), checkpoint);
            assert_eq!(selected(&s), original.selected_objects());
        }
    }
}

#[test]
fn placement_hint_survives_transforms_and_cancelled_drags_until_completion() {
    for finish in [CommandId::CancelTransform, CommandId::ApplyTransform] {
        let mut s = session();
        let source = std::sync::Arc::unwrap_or_clone(rgba8_source([200, 100], |_, _| [255; 4]));
        s.place_layer_sources(vec![("First".into(), source.clone()), ("Second".into(), source)],
            Some(Point { x: 300., y: 300. }), None).unwrap();
        let selected = selected(&s);
        let hint = s.engine.document().working.occurrence;
        assert!(hint.is_some());
        for command in [CommandId::TransformFlipHorizontal, CommandId::TransformRotateRight, CommandId::ResetTransform] {
            invoke(&mut s, command);
            assert_eq!(s.engine.backend().moving_layer, hint);
        }
        s.transform_selected(translate(17.25, -3.5)).unwrap();
        assert_eq!(s.engine.backend().moving_layer, hint);
        let before: Vec<_> = selected.iter().map(|h| (*h, affine(&s, *h))).collect();
        let point = s.session_frame().unwrap().unit.map([0.25, 0.75]).map(|v| v as f32);
        let moved = [point[0] + 20., point[1] + 10.];
        pen(&mut s, PenPhase::Down, point);
        pen(&mut s, PenPhase::Move, moved);
        assert_eq!(s.engine.backend().moving_layer, hint);
        assert!(before.iter().all(|(h, start)| affine(&s, *h) != *start));
        pen(&mut s, PenPhase::Cancel, moved);
        assert_eq!(s.engine.backend().moving_layer, hint);
        for (h, start) in &before { assert_eq!(affine(&s, *h), *start); }
        invoke(&mut s, finish);
        assert_eq!(s.engine.backend().moving_layer, None);
        assert!(!s.objects.placing());
    }
}

#[test]
fn placement_applies_before_row_and_property_actions_but_filter_search_keeps_it_open() {
    for property in [false, true] {
        let (mut s, layer, _) = fixture();
        let id = occurrence_token(layer);
        s.place_layer_source("Photo", std::sync::Arc::unwrap_or_clone(rgba8_source([200, 100], |_, _| [255; 4])), None).unwrap();
        s.dispatch(UiAction::FilterPicker { action: FilterPickerAction::Search { query: "blur".into() } }).unwrap();
        assert!(s.objects.placing());
        let action = if property { UiAction::SetLayerOpacity { id: Some(id), opacity: 0.25 } } else { UiAction::SelectLayer { id } };
        s.dispatch(action).unwrap();
        assert!(!s.objects.placing());
        if property { assert_eq!(s.engine.document().scene().occurrence(layer).unwrap().opacity, 0.25); }
        else { assert_eq!(s.engine.document().working.occurrence, Some(layer)); }
    }
}

#[test]
fn tool_switch_accepts_placed_object_batch_in_one_history_step() {
    for command in [CommandId::Pencil, CommandId::Hand] {
        let mut s = session();
        let before = live(&s.engine.document().artwork);
        let checkpoint = s.engine.checkpoint();
        let source = rgba8_source([200, 100], |x, _| [x as u8, 0, 0, 255]);
        s.place_layer_sources(vec![("First".into(), std::sync::Arc::unwrap_or_clone(source.clone())),
            ("Second".into(), std::sync::Arc::unwrap_or_clone(source))], Some(Point { x: 300., y: 300. }), None).unwrap();
        assert!(s.objects.placing());
        assert_eq!(selected(&s).len(), 2);
        drag(&mut s, [250., 320.], [260., 320.]);
        let placed: Vec<_> = selected(&s).into_iter().map(|object| (object, affine(&s, object))).collect();
        assert_eq!(s.engine.checkpoint(), checkpoint);
        s.dispatch(UiAction::Invoke { command }).unwrap();
        assert!(!s.objects.placing());
        assert!(s.command(command).selected);
        assert_eq!(s.engine.document().artwork.objects.iter().count(), 2);
        for (object, expected) in placed { near(affine(&s, object), expected); }
        invoke(&mut s, CommandId::Undo);
        assert_eq!(live(&s.engine.document().artwork), before);
        assert!(!s.engine.can_undo());
    }
}

#[test]
fn touch_lands_on_unselected_images_and_object_layers_join_snap_candidates() {
    let (mut s, layer, [front, _]) = fixture();
    let surface = |s: &UiSession<Recorder>, p: [f32; 2]| { let q = crate::session::test_support::on_surface(s, Point { x: p[0], y: p[1] }); [q.x, q.y] };
    assert!(s.object_touch_hit(surface(&s, [230., 180.])));
    assert!(!s.object_touch_hit(surface(&s, [900., 900.])));
    let (other, _) = add(&mut s, "Far", None, translate(600., 600.), 0);
    activate(&mut s, layer);
    s.select_objects(layer, [front].into()).unwrap();
    let candidates = s.measured_snap_bounds();
    assert!(candidates.iter().any(|(id, bounds)| *id == other && bounds.min == Point { x: 600., y: 600. } && bounds.max == Point { x: 700., y: 700. }));
    assert!(candidates.iter().all(|(id, _)| *id != layer));
}

fn pending_copy(s: &UiSession<Recorder>) -> u32 {
    s.state.requests.iter().find_map(|r| match &r.kind {
        HostRequestKind::Document { request: DocumentRequest::Copy { .. } } => Some(r.id),
        _ => None,
    }).expect("a copy request")
}

#[test]
fn copying_an_integer_positioned_object_uses_its_exact_image_extent() {
    let mut s = session();
    let mut object = ImageObject::new(image([8, 6]));
    object.affine = translate(11., -5.);
    let (layer, edit) = s.engine.document().create_object_layer_edit("Small photo", object, None, 0).unwrap();
    s.engine.apply_edit(edit).unwrap();
    activate(&mut s, layer);
    invoke(&mut s, CommandId::Copy);
    let capture = s.capture_clipboard(pending_copy(&s)).unwrap();
    assert_eq!(capture.origin, [11, -5]);
    assert_eq!(capture.crop, [0, 0, 8, 6]);
    assert_eq!(capture.window, Some(([11, -5], [8, 6])));
}

#[test]
fn painting_on_an_image_layer_offers_mask_paint_and_rasterize_actions_that_revalidate() {
    let (mut s, layer, _) = fixture();
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Paint }).unwrap();
    assert_eq!(s.engine.document().drawing_refusal(), Some(layer_core::DrawingRefusal::Object));
    pen(&mut s, PenPhase::Down, [600., 600.]);
    pen(&mut s, PenPhase::Up, [600., 600.]);
    let notice = s.state.notice.clone().expect("a refusal notice");
    let mut args = FluentArgs::new(); args.set("layer", "Front");
    assert_eq!(notice.text, s.localization().format(MessageId::OBJECTS_REFUSAL_PAINT, &args));
    assert_eq!(notice.actions.iter().map(|a| (a.id, a.enabled)).collect::<Vec<_>>(),
        vec![(NoticeActionId::AddMask, true), (NoticeActionId::NewPaintLayer, true), (NoticeActionId::RasterizeLayer, true)]);
    assert_eq!(s.engine.document().artwork.objects.len(), 2, "no stroke reached the images");
    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::RasterizeLayer) }).unwrap();
    assert!(matches!(s.engine.backend().snapshot_requests.last(), Some(layer_render::SnapshotRequest::Image(capture)) if capture.scope == SceneScope::RawObjects(layer)));
    assert!(s.engine.document().scene().object_layer(layer).is_some(), "rasterizing waits for its capture");
    assert!(s.cancel_conversion());
    s.notify_drawing_refusal();
    let notice = s.state.notice.clone().unwrap();
    s.set_localization(Localizer::shared(UiLanguage::Japanese));
    let localized = s.state.notice.clone().unwrap();
    assert_eq!((localized.id, localized.actions.len()), (notice.id, 3));
    assert_ne!(localized.actions[0].label, notice.actions[0].label);
    s.set_localization(Localizer::shared(UiLanguage::English));
    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::AddMask) }).unwrap();
    let doc = s.engine.document();
    let mask = doc.scene().occurrence(layer).unwrap().mask.clone().expect("a reveal-all mask");
    assert_eq!(doc.working.target, Some(SourceTarget::Coverage(mask.source)));
    assert_eq!(doc.artwork.coverage.get(mask.source).unwrap().default_coverage, 1.);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Paint);
    s.layer_action(LayerAction::Select { id: occurrence_token(layer), mask: false }).unwrap();
    s.notify_drawing_refusal();
    let notice = s.state.notice.clone().unwrap();
    assert_eq!(notice.actions[0].id, NoticeActionId::EditMask);
    let paint = *s.engine.document().scene().order().iter().find(|h| s.engine.document().scene().paint_source(**h).is_some()).unwrap();
    s.layer_action(LayerAction::Select { id: occurrence_token(paint), mask: false }).unwrap();
    let layers = s.engine.document().scene().order().len();
    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::NewPaintLayer) }).unwrap();
    assert_eq!(s.engine.document().scene().order().len(), layers, "the target changed");
    assert_eq!(s.state.notice.as_ref().map(|n| n.text.clone()), Some(s.localization().text(MessageId::OBJECTS_NOTICE_STALE).to_string()));
    s.layer_action(LayerAction::Select { id: occurrence_token(layer), mask: false }).unwrap();
    s.notify_drawing_refusal();
    let notice = s.state.notice.clone().unwrap();
    let before = s.engine.document().scene().order().len();
    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::NewPaintLayer) }).unwrap();
    let doc = s.engine.document();
    assert_eq!(doc.scene().order().len(), before + 1);
    let created = doc.working.occurrence.unwrap();
    assert!(doc.scene().paint_source(created).is_some());
    assert_eq!(doc.scene().position(created).unwrap() + 1, doc.scene().position(layer).unwrap());
}

#[test]
fn copying_images_keeps_sibling_layers_and_cut_removes_them_only_after_success() {
    let (mut s, layer, [front, back]) = fixture();
    let back_layer = owner(&s, back);
    s.layer_edit(s.engine.document().set_image_object_affines_edit(&[(front, Affine64([0., 2., -2., 0., -50.5, 30.25]))]).unwrap()).unwrap();
    s.select_objects(layer, [front, back].into()).unwrap();
    assert!(s.command(CommandId::Copy).enabled);
    invoke(&mut s, CommandId::Copy);
    let id = pending_copy(&s);
    let capture = s.capture_clipboard(id).unwrap();
    assert_eq!(capture.origin, [-254, 27]);
    assert_eq!(capture.crop, [0, 0, 454, 207]);
    assert!(matches!(&capture.scope, SceneScope::Members(members) if members.contains(&layer) && members.contains(&back_layer)));
    assert_eq!(capture.window, Some(([-254, 27], [454, 207])));
    assert_eq!(capture.scene.view().composition().size, [1000, 1000]);
    let layers = capture.layers.as_ref().unwrap();
    assert_eq!(layers.roots, [layer, back_layer]);
    assert_eq!(layers.roots.iter().map(|h| layers.scene.view().object_layer(*h).unwrap().affine).collect::<Vec<_>>(),
        vec![Affine64([0., 2., -2., 0., -50.5, 30.25]), translate(100., 100.)]);
    let clip = capture.finish("nonce".into(), rgba8_source([454, 207], |_, _| [0; 4]), vec![1, 2, 3]).unwrap();
    s.complete_document_request(id, Ok(true)).unwrap();
    s.paste_clip(&clip, PasteMode::InPlace).unwrap();
    let doc = s.engine.document();
    let pasted: Vec<_> = doc.scene().order().iter().copied().filter(|h| doc.working.layer_selection.contains(h))
        .map(|h| doc.scene().object_handle(h).unwrap()).collect();
    assert_eq!(doc.artwork.objects.len(), 4);
    assert_eq!(pasted.len(), 2);
    assert!(pasted.iter().all(|h| ![front, back].contains(h)));
    assert_eq!(doc.scene().object(pasted[0]).unwrap().affine, Affine64([0., 2., -2., 0., -50.5, 30.25]));
    assert!(doc.scene().object(pasted[0]).unwrap().image.same_owner(&doc.scene().object(front).unwrap().image));
    invoke(&mut s, CommandId::Undo);
    s.select_objects(back_layer, [back].into()).unwrap();
    invoke(&mut s, CommandId::Cut);
    let id = pending_copy(&s);
    s.capture_clipboard(id).unwrap();
    s.complete_document_request(id, Ok(false)).unwrap();
    assert!(s.engine.document().scene().object_handle(back_layer).is_some(), "a failed Cut keeps the layer");
    invoke(&mut s, CommandId::Cut);
    let id = pending_copy(&s);
    s.capture_clipboard(id).unwrap();
    s.complete_document_request(id, Ok(true)).unwrap();
    assert!(s.engine.document().scene().occurrence(back_layer).is_none());
    assert_eq!(s.engine.document().scene().object_handle(layer), Some(front));
}

#[test]
fn pasting_a_clip_from_another_drawing_remaps_images_into_the_destination_layer_frame() {
    let (mut source, layer, [front, _]) = fixture();
    source.select_objects(layer, [front].into()).unwrap();
    invoke(&mut source, CommandId::Copy);
    let id = pending_copy(&source);
    let clip = source.capture_clipboard(id).unwrap().finish("nonce".into(), rgba8_source([100, 100], |_, _| [0; 4]), vec![]).unwrap();
    let mut s = session();
    let edit = s.engine.document().group_layers_edit(&[s.engine.document().scene().order()[0]], layer_core::LayerBlend::Normal, "Group").unwrap();
    s.engine.apply_edit(edit).unwrap();
    let group = s.engine.document().scene().order()[0];
    let mut occurrence = s.engine.document().scene().occurrence(group).unwrap().clone();
    occurrence.offset = [40, -10];
    s.engine.apply_edit(Edit::Occurrence(layer_core::RecordChange::replace(&s.engine.document().artwork.occurrences, group, Some(occurrence)).unwrap())).unwrap();
    let (destination, _) = add(&mut s, "Destination", Some(group), Affine64::default(), 0);
    activate(&mut s, destination);
    s.paste_clip(&clip, PasteMode::InPlace).unwrap();
    let doc = s.engine.document();
    let pasted = *doc.selected_objects().iter().next().unwrap();
    let pasted_layer = doc.scene().object_owner(pasted).unwrap();
    assert_ne!(pasted_layer, destination);
    assert_eq!(doc.scene().parent(pasted_layer), Some(group));
    assert_eq!(doc.scene().object(pasted).unwrap().affine, translate(160., 100.));
    assert_eq!(doc.object_document_affine(pasted).unwrap(), translate(160., 100.));
    assert!(doc.scene().object(pasted).unwrap().image.same_owner(&source.engine.document().scene().object(front).unwrap().image));
}

#[test]
fn paste_into_a_selection_makes_a_masked_object_layer_and_moving_the_image_keeps_the_mask() {
    let mut s = session();
    select(&mut s, rectangle([100., 100., 300., 300.]));
    let context = s.image_placement_context(None, None).unwrap();
    s.paste_layer_sources(vec![("Photo".into(), std::sync::Arc::unwrap_or_clone(rgba8_source([160, 120], |_, _| [9; 4])))], PasteMode::Into, &context).unwrap();
    let doc = s.engine.document();
    let layer = doc.working.occurrence.unwrap();
    let object = *doc.selected_objects().iter().next().unwrap();
    assert!(doc.scene().object_layer(layer).is_some());
    let mask = doc.scene().occurrence(layer).unwrap().mask.clone().expect("a mask from the selection");
    assert!(doc.working.selection.is_none());
    let start = affine(&s, object);
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Move }).unwrap();
    let inside = start.map([30., 30.]);
    drag(&mut s, [inside[0] as f32, inside[1] as f32], [inside[0] as f32 + 20., inside[1] as f32]);
    near(affine(&s, object), Affine64([1., 0., 0., 1., start.0[4] + 20., start.0[5]]));
    assert_eq!(s.engine.document().scene().occurrence(layer).unwrap().mask, Some(mask));
}

#[test]
fn paste_into_centres_pixel_external_and_image_clips_on_the_selection() {
    let (mut s, layer, [front, back]) = fixture();
    s.select_objects(layer, [front, back].into()).unwrap();
    invoke(&mut s, CommandId::Copy);
    let id = pending_copy(&s);
    let images = s.capture_clipboard(id).unwrap().finish("images".into(), rgba8_source([160, 100], |_, _| [0; 4]), vec![]).unwrap();
    s.complete_document_request(id, Ok(true)).unwrap();
    let pixels = PixelClip { layers: None, origin: [10, 10], ..images.clone() };
    let paste_into = |s: &mut UiSession<Recorder>, paste: &dyn Fn(&mut UiSession<Recorder>) -> Result<(), String>| {
        select(s, rectangle([600., 500., 700., 560.]));
        paste(s).unwrap();
        let doc = s.engine.document();
        let layer = doc.working.occurrence.unwrap();
        assert!(doc.scene().occurrence(layer).unwrap().mask.is_some(), "Paste Into masks a new image layer");
        doc.selected_objects().iter().map(|h| doc.object_document_affine(*h).unwrap()).collect::<Vec<_>>()
    };
    assert_eq!(paste_into(&mut s, &|s| s.paste_clip(&images, PasteMode::Into)), vec![translate(570., 480.)]);
    assert_eq!(paste_into(&mut s, &|s| s.paste_clip(&pixels, PasteMode::Into)), vec![translate(570., 480.)]);
    let photo = || vec![("Photo".to_string(), std::sync::Arc::unwrap_or_clone(rgba8_source([40, 20], |_, _| [9; 4])))];
    assert_eq!(paste_into(&mut s, &|s| s.image_placement_context(None, None).and_then(|context| s.paste_layer_sources(photo(), PasteMode::Into, &context))),
        vec![translate(630., 520.)]);
}

#[test]
fn pixel_clear_and_cut_on_image_content_raise_the_image_refusal() {
    let (mut s, layer, _) = fixture();
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Selection { kind: SelectionTool::Rectangle } }).unwrap();
    select(&mut s, rectangle([120., 120., 180., 180.]));
    assert!(s.object_target().is_none());
    let before = live(&s.engine.document().artwork);
    let checkpoint = s.engine.checkpoint();
    let refused = |s: &mut UiSession<Recorder>, command: CommandId| {
        s.dismiss_notice();
        assert!(s.command(command).enabled, "{command:?} refuses with the image actions");
        if command == CommandId::ClearSelected {
            key(s, "delete", true, false, false);
            key(s, "delete", false, false, false);
        } else {
            invoke(s, command);
        }
        let notice = s.state.notice.clone().unwrap_or_else(|| panic!("{command:?} raises a notice"));
        assert_eq!(notice.actions.iter().map(|a| a.id).collect::<Vec<_>>(),
            vec![NoticeActionId::AddMask, NoticeActionId::NewPaintLayer, NoticeActionId::RasterizeLayer], "{command:?}");
    };
    for command in [CommandId::ClearSelected, CommandId::ClearOutside, CommandId::Cut, CommandId::CutSelectionToLayer] {
        refused(&mut s, command);
    }
    assert_eq!(live(&s.engine.document().artwork), before);
    assert_eq!(s.engine.checkpoint(), checkpoint);
    assert!(!s.state.requests.iter().any(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Copy { .. } })), "a refused Cut publishes nothing");
    invoke(&mut s, CommandId::Copy);
    let capture = s.capture_clipboard(pending_copy(&s)).unwrap();
    assert_eq!((capture.scope, capture.layers.is_none()), (SceneScope::RawObjects(layer), true), "pixel Copy reads the images");
}

#[test]
fn choosing_a_brush_on_an_image_layer_explains_at_once() {
    let (mut s, _, _) = fixture();
    invoke(&mut s, CommandId::Pencil);
    assert_eq!(s.state.notice.as_ref().map(|n| n.actions.iter().map(|a| a.id).collect::<Vec<_>>()),
        Some(vec![NoticeActionId::AddMask, NoticeActionId::NewPaintLayer, NoticeActionId::RasterizeLayer]));
    invoke(&mut s, CommandId::Move);
    assert_eq!(s.state.notice, None, "a tool that works on images clears it");
}

#[test]
fn tapping_a_brush_key_on_an_image_layer_explains_on_release() {
    let (mut s, _, _) = fixture();
    key(&mut s, "b", true, false, false);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Paint);
    assert!(s.state.notice.is_none());
    let reply = key(&mut s, "b", false, false, false);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Paint);
    assert_ne!(reply.change.regions & regions::HOST, 0);
    assert_eq!(s.state.notice.as_ref().map(|n| n.actions.iter().map(|a| a.id).collect::<Vec<_>>()),
        Some(vec![NoticeActionId::AddMask, NoticeActionId::NewPaintLayer, NoticeActionId::RasterizeLayer]));
}

#[test]
fn fill_clear_layer_and_frequency_separation_on_images_raise_the_image_refusal() {
    let (mut s, _, _) = fixture();
    invoke(&mut s, CommandId::BlendPerceptual);
    select(&mut s, rectangle([120., 120., 180., 180.]));
    let before = live(&s.engine.document().artwork);
    let checkpoint = s.engine.checkpoint();
    for tool in [LayerCanvasTool::Move, LayerCanvasTool::Selection { kind: SelectionTool::Rectangle }] {
        s.layer_action(LayerAction::Tool { tool }).unwrap();
        for command in [CommandId::FillSelection, CommandId::ClearLayer, CommandId::ClearOutside, CommandId::FrequencySeparation] {
            s.dismiss_notice();
            assert!(s.command(command).enabled, "{tool:?} {command:?} refuses with the image actions");
            invoke(&mut s, command);
            assert_eq!(s.state.notice.as_ref().map(|n| n.actions.iter().map(|a| a.id).collect::<Vec<_>>()),
                Some(vec![NoticeActionId::AddMask, NoticeActionId::NewPaintLayer, NoticeActionId::RasterizeLayer]), "{tool:?} {command:?}");
        }
    }
    assert!(s.frequency_separation_view().is_none());
    assert_eq!(live(&s.engine.document().artwork), before);
    assert_eq!(s.engine.checkpoint(), checkpoint);
}

#[test]
fn choosing_an_image_while_its_layer_mask_is_edited_moves_the_image_behind_the_mask() {
    let (mut s, layer, [front, back]) = fixture();
    let id = occurrence_token(layer);
    s.select_objects(layer, [front].into()).unwrap();
    s.layer_action(LayerAction::AddMask { id, replace: false }).unwrap();
    s.layer_action(LayerAction::LinkMask { id, value: false }).unwrap();
    let mask = s.engine.document().scene().occurrence(layer).unwrap().mask.clone().unwrap();
    for (image, start) in [(front, translate(160., 100.)), (back, translate(100., 100.))] {
        s.layer_action(LayerAction::Select { id, mask: true }).unwrap();
        assert_eq!(s.engine.document().working.target, Some(SourceTarget::Coverage(mask.source)));
        let image_layer = owner(&s, image);
        s.layer_action(LayerAction::Select { id: occurrence_token(image_layer), mask: false }).unwrap();
        assert_eq!((s.engine.document().working.target, s.object_target()), (None, Some(image_layer)), "choosing a layer edits its image");
        s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Move }).unwrap();
        let grab = start.map([30., 70.]);
        drag(&mut s, [grab[0] as f32, grab[1] as f32], [grab[0] as f32 + 30., grab[1] as f32 + 20.]);
        near(affine(&s, image), Affine64([1., 0., 0., 1., start.0[4] + 30., start.0[5] + 20.]));
        assert_eq!(s.engine.document().scene().occurrence(layer).unwrap().mask, Some(mask.clone()), "the mask stays in place");
    }
}

#[test]
fn input_held_for_painting_readiness_keeps_saving_waiting() {
    let (mut s, layer, [front, _]) = fixture();
    s.select_objects(layer, [front].into()).unwrap();
    invoke(&mut s, CommandId::TransformFlipHorizontal);
    s.renderer_mut().painting_unready = true;
    s.pen(event(&s, 1, PenPhase::Down, 0.5));
    s.pen(event(&s, 2, PenPhase::Up, 0.5));
    for command in [CommandId::SaveDocument, CommandId::SaveDocumentAs] { assert!(!s.command(command).enabled, "{command:?} waits for the held input"); }
    for command in [CommandId::Undo, CommandId::TransformFlipVertical] { assert!(s.command(command).enabled, "{command:?} is not a document snapshot"); }
    s.renderer_mut().painting_unready = false;
    for frame in 1..20 { s.frame(frame * 10_000_000, frame * 10_000_000).unwrap(); }
    assert!(s.command(CommandId::SaveDocumentAs).enabled);
}

#[test]
fn dragging_the_pivot_moves_the_turn_centre_without_history() {
    let (mut s, layer, [front, _]) = fixture();
    s.select_objects(layer, [front].into()).unwrap();
    let checkpoint = s.engine.checkpoint();
    drag(&mut s, [210., 150.], [160., 100.]);
    assert_eq!(affine(&s, front), translate(160., 100.));
    assert_eq!(s.engine.checkpoint(), checkpoint);
    invoke(&mut s, CommandId::TransformRotateRight);
    near(affine(&s, front), Affine64([0., 1., -1., 0., 160., 100.]));
}

#[test]
fn rotating_and_scaling_handles_edit_the_selection_about_its_frame() {
    let (mut s, layer, [front, _]) = fixture();
    s.select_objects(layer, [front].into()).unwrap();
    drag(&mut s, [260., 200.], [310., 250.]);
    near(affine(&s, front), Affine64([1.5, 0., 0., 1.5, 160., 100.]));
    invoke(&mut s, CommandId::Undo);
    s.interaction.modifiers = Modifiers { alt: true, ..Default::default() };
    drag(&mut s, [260., 150.], [310., 150.]);
    near(affine(&s, front), Affine64([2., 0., 0., 1., 110., 100.]));
    s.interaction.modifiers = Modifiers::default();
    invoke(&mut s, CommandId::Undo);
    let reach = f64::from(s.ruler_reach());
    let rotate = [210., 100. - reach * 2.5];
    drag(&mut s, [rotate[0] as f32, rotate[1] as f32], [260., 150.]);
    near(affine(&s, front), Affine64([0., 1., -1., 0., 260., 100.]));
}

#[test]
fn reset_restores_inserted_affines_and_move_layer_keeps_an_explicit_integer_target() {
    let mut s = session();
    s.place_layer_sources(vec![("Photo".into(), std::sync::Arc::unwrap_or_clone(rgba8_source([200, 100], |_, _| [1; 4])))], Some(Point { x: 300., y: 300. }), None).unwrap();
    let object = *selected(&s).iter().next().unwrap();
    drag(&mut s, [250., 320.], [280., 340.]);
    assert_ne!(affine(&s, object), translate(200., 250.));
    invoke(&mut s, CommandId::ResetTransform);
    assert_eq!(affine(&s, object), translate(200., 250.));
    invoke(&mut s, CommandId::ApplyTransform);
    let layer = s.engine.document().scene().object_owner(object).unwrap();
    s.layer_action(LayerAction::MoveLayer { id: occurrence_token(layer) }).unwrap();
    assert!(s.object_target().is_none(), "Move Layer is a layer target, not object picking");
    drag(&mut s, [250., 320.], [262.4, 331.6]);
    assert_eq!(affine(&s, object), translate(200., 250.), "a layer move never edits an object affine");
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Move }).unwrap();
    assert_eq!(s.object_target(), Some(layer));
}

fn layer_drag(s: &mut UiSession<Recorder>, sequence: u64, from: [f32; 2], to: [f32; 2]) {
    for (i, (phase, at)) in [(PenPhase::Down, from), (PenPhase::Move, to), (PenPhase::Up, to)].into_iter().enumerate() {
        pen_at(s, sequence + i as u64, phase, at);
        s.frame(sequence + i as u64, sequence + i as u64).unwrap();
    }
}

#[test]
fn move_layer_moves_image_layers_and_their_groups_by_whole_pixels_with_mask_linkage() {
    let mut s = session();
    let (layer, object) = add(&mut s, "Photo", None, translate(100., 100.), 0);
    s.layer_action(LayerAction::AddMask { id: occurrence_token(layer), replace: false }).unwrap();
    let mask = SourceTarget::Coverage(s.engine.document().scene().occurrence(layer).unwrap().mask.as_ref().unwrap().source);
    let origin = |s: &UiSession<Recorder>| s.engine.document().scene().target_origin(mask);
    let offset = |s: &UiSession<Recorder>, h: OccurrenceHandle| s.engine.document().scene().occurrence(h).unwrap().offset;
    let linked = origin(&s);
    s.layer_action(LayerAction::MoveLayer { id: occurrence_token(layer) }).unwrap();
    layer_drag(&mut s, 1, [150., 150.], [137.6, 141.6]);
    assert_eq!(offset(&s, layer), [-12, -8]);
    assert_eq!(affine(&s, object), translate(100., 100.), "the layer moves, not its image");
    assert_eq!(origin(&s), [linked[0] - 12, linked[1] - 8], "a linked mask follows its image layer");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(offset(&s, layer), [0, 0]);

    let mut occurrence = s.engine.document().scene().occurrence(layer).unwrap().clone();
    let owner = occurrence.clone();
    occurrence.mask.as_mut().unwrap().set_linked(false, &owner).unwrap();
    s.engine.apply_edit(Edit::Occurrence(layer_core::RecordChange::replace(&s.engine.document().artwork.occurrences, layer, Some(occurrence)).unwrap())).unwrap();
    let unlinked = origin(&s);
    s.layer_action(LayerAction::MoveLayer { id: occurrence_token(layer) }).unwrap();
    layer_drag(&mut s, 10, [150., 150.], [145., 157.]);
    assert_eq!(offset(&s, layer), [-5, 7]);
    assert_eq!(origin(&s), unlinked, "an unlinked mask stays");

    let edit = s.engine.document().group_layers_edit(&[layer], layer_core::LayerBlend::Normal, "Group").unwrap();
    s.engine.apply_edit(edit).unwrap();
    let group = s.engine.document().scene().parent(layer).unwrap();
    s.layer_action(LayerAction::MoveLayer { id: occurrence_token(group) }).unwrap();
    layer_drag(&mut s, 20, [150., 150.], [130., 120.]);
    assert_eq!(offset(&s, group), [-20, -30]);
    assert_eq!(offset(&s, layer), [-5, 7]);
    assert_eq!(origin(&s), [unlinked[0] - 20, unlinked[1] - 30], "an unlinked mask follows its containing group");
    assert_eq!(affine(&s, object), translate(100., 100.));
}

fn surface_pen(s: &mut UiSession<Recorder>, sequence: u64, phase: PenPhase, at: [f32; 2]) {
    let mut e = event(s, sequence, phase, 1.);
    e.surface_position = Point { x: at[0], y: at[1] };
    s.pen(e);
    s.frame(sequence, sequence).unwrap();
}

#[test]
fn far_drags_and_snaps_use_camera_relative_binary64_input() {
    let mut s = session();
    let (layer, moving) = add(&mut s, "Moving", None, translate(1e7, 1e7), 0);
    add(&mut s, "Edge", None, translate(1e7 + 200.5, 1e7), 0);
    activate(&mut s, layer);
    s.select_objects(layer, [moving].into()).unwrap();
    let camera = &mut s.state.camera;
    (camera.zoom, camera.rotation, camera.flipped, camera.translation) = (1., 0., [false; 2], [-9_999_500.; 2]);
    camera.revision += 1;
    s.sync_camera();
    surface_pen(&mut s, 1, PenPhase::Down, [520.25, 540.5]);
    surface_pen(&mut s, 2, PenPhase::Move, [530.75, 540.5]);
    surface_pen(&mut s, 3, PenPhase::Up, [530.75, 540.5]);
    assert!((affine(&s, moving).0[4] - (1e7 + 10.5)).abs() < 1e-3, "{:?}", affine(&s, moving));
    s.operation.snapping = true;
    surface_pen(&mut s, 4, PenPhase::Down, [540.25, 540.5]);
    surface_pen(&mut s, 5, PenPhase::Move, [628.25, 540.5]);
    surface_pen(&mut s, 6, PenPhase::Up, [628.25, 540.5]);
    let snapped = affine(&s, moving);
    assert!((snapped.0[4] - (1e7 + 100.5)).abs() < 1e-3 && (snapped.0[5] - 1e7).abs() < 1e-3, "the right edge meets the far edge exactly: {snapped:?}");
}

#[test]
fn scaling_through_a_flip_never_publishes_a_singular_pose() {
    let (mut s, layer, [front, _]) = fixture();
    s.select_objects(layer, [front].into()).unwrap();
    pen(&mut s, PenPhase::Down, [260., 150.]);
    for x in [210., 160., 160.000_01, 159.999_99, 110.] {
        pen(&mut s, PenPhase::Move, [x, 150.]);
        let [a, b, c, d, ..] = affine(&s, front).0;
        assert!((a * d - b * c).abs() >= 0.01 - 1e-12, "{x}: {:?}", affine(&s, front));
    }
    pen(&mut s, PenPhase::Move, [60., 150.]);
    pen(&mut s, PenPhase::Up, [60., 150.]);
    near(affine(&s, front), Affine64([-1., 0., 0., 1., 160., 100.]));
}

#[test]
fn reset_restores_the_starting_affines_of_an_ordinary_object_session() {
    let (mut s, layer, [front, back]) = fixture();
    s.select_objects(layer, [front].into()).unwrap();
    s.refresh_document();
    assert!(!s.command(CommandId::ResetTransform).enabled);
    drag(&mut s, [230., 180.], [250., 180.]);
    drag(&mut s, [250., 180.], [260., 190.]);
    assert!(s.command(CommandId::ResetTransform).enabled);
    invoke(&mut s, CommandId::ResetTransform);
    assert_eq!(affine(&s, front), translate(160., 100.));
    assert!(!s.command(CommandId::ResetTransform).enabled);
    invoke(&mut s, CommandId::Undo);
    near(affine(&s, front), translate(190., 110.));
    s.select_objects(layer, [back].into()).unwrap();
    s.refresh_document();
    assert!(!s.command(CommandId::ResetTransform).enabled, "a new selection starts a new session");
}

#[test]
fn shift_scales_from_a_handle_and_adds_visible_layers_front_to_back() {
    let (mut s, layer, [front, _]) = fixture();
    s.select_objects(layer, [front].into()).unwrap();
    s.interaction.modifiers = Modifiers { shift: true, ..Default::default() };
    drag(&mut s, [260., 200.], [310., 220.]);
    near(affine(&s, front), Affine64([1.5, 0., 0., 1.5, 160., 100.]));
    assert_eq!(selected(&s), [front].into(), "a handle wins over additive selection");
    invoke(&mut s, CommandId::Undo);
    let (cover, cover_image) = add(&mut s, "Cover", None, translate(100., 100.), 0);
    activate(&mut s, layer);
    s.select_objects(layer, [front].into()).unwrap();
    s.interaction.modifiers = Modifiers { shift: true, ..Default::default() };
    click(&mut s, [120., 180.]);
    assert_eq!((s.engine.document().working.occurrence, selected(&s)), (Some(cover), BTreeSet::from([front, cover_image])), "Shift picks the frontmost visible object layer");
    click(&mut s, [600., 600.]);
    assert_eq!(selected(&s), [front, cover_image].into(), "a Shift miss keeps the selection");
    let (elsewhere, far) = add(&mut s, "Elsewhere", None, translate(600., 600.), 0);
    activate(&mut s, layer);
    s.select_objects(layer, [front].into()).unwrap();
    s.interaction.modifiers = Modifiers { shift: true, ..Default::default() };
    click(&mut s, [650., 650.]);
    assert_eq!((s.engine.document().working.occurrence, selected(&s)), (Some(elsewhere), BTreeSet::from([front, far])));
    assert!(s.state.notice.is_none());
}

#[test]
fn transform_again_follows_the_history_of_its_own_drawing() {
    let (mut s, layer, [front, back]) = fixture();
    s.select_objects(layer, [front].into()).unwrap();
    drag(&mut s, [230., 180.], [250., 180.]);
    s.select_objects(layer, [back].into()).unwrap();
    assert!(s.command(CommandId::TransformAgain).enabled, "selecting other images keeps the last transform");
    invoke(&mut s, CommandId::Undo);
    invoke(&mut s, CommandId::Undo);
    s.select_objects(layer, [back].into()).unwrap();
    assert!(!s.command(CommandId::TransformAgain).enabled, "an undone transform cannot be repeated");
    assert!(s.dispatch(UiAction::Invoke { command: CommandId::TransformAgain }).is_err());
    let (_, checkpoint, delta) = s.objects.last.unwrap();
    s.objects.last = Some((s.engine.document().owner.wrapping_add(1), checkpoint, delta));
    assert!(s.last_transform().is_none(), "another drawing's transform is never reapplied");
}

#[test]
fn object_layer_copy_pixels_is_flattened_and_normal_copy_keeps_the_layer() {
    let (mut s, layer, [front, _]) = fixture();
    let before = s.engine.document().clone();
    let checkpoint = s.engine.checkpoint();
    select(&mut s, rectangle([0., 0., 20., 20.]));
    invoke(&mut s, CommandId::Deselect);
    assert_eq!(selected(&s), [front].into(), "Deselect only affects pixel selection");
    assert_eq!(s.engine.checkpoint(), checkpoint);
    assert!(s.command(CommandId::CopyPixels).enabled);
    assert_eq!(s.command(CommandId::CopyPixels).label.as_ref(), "Copy Pixels");
    invoke(&mut s, CommandId::CopyPixels);
    let id = pending_copy(&s);
    let capture = s.capture_clipboard(id).unwrap();
    assert_eq!((capture.scope, capture.crop, capture.window, capture.layers.is_none()), (SceneScope::RawObjects(layer), [0, 0, 1000, 1000], None, true));
    s.complete_document_request(id, Ok(true)).unwrap();
    invoke(&mut s, CommandId::Copy);
    let capture = s.capture_clipboard(pending_copy(&s)).unwrap();
    assert_eq!(capture.layers.as_ref().unwrap().roots, [layer]);
    assert_eq!(live(&s.engine.document().artwork), live(&before.artwork));
}

#[test]
fn object_snapping_excludes_the_moving_layer_and_its_groups() {
    let mut s = session();
    let (layer, moving) = add(&mut s, "Moving", None, translate(10., 10.), 0);
    let edit = s.engine.document().group_layers_edit(&[layer], layer_core::LayerBlend::Normal, "Group").unwrap();
    s.engine.apply_edit(edit).unwrap();
    let group = s.engine.document().scene().parent(layer).unwrap();
    let (sibling, _) = add(&mut s, "Sibling", None, translate(300., 300.), 0);
    let (reference, _) = add(&mut s, "Reference", None, translate(600., 600.), 0);
    let paint = *s.engine.document().scene().order().iter().find(|h| s.engine.document().scene().paint_source(**h).is_some()).unwrap();
    s.layer_action(LayerAction::Select { id: occurrence_token(paint), mask: false }).unwrap();
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Move }).unwrap();
    s.operation.snapping = true;
    for tick in 1..10 {
        s.prepare_transform_snapping().unwrap();
        if !s.content_bounds.busy() { break; }
        s.engine.backend_mut().bounds_reply = Some(Ok(Rect::from_extent([200, 200])));
        s.frame(tick, tick).unwrap();
    }
    assert!(s.measured_snap_bounds().iter().any(|(h, _)| *h == group), "the group is a candidate while its images are not moving");
    activate(&mut s, layer);
    s.select_objects(layer, [moving].into()).unwrap();
    let mut working = s.engine.document().working.clone();
    working.layer_selection = [layer, sibling].into();
    s.layer_edit(Edit::Working(working)).unwrap();
    let targets: Vec<_> = s.object_snap_targets().into_iter().map(|(h, _)| h).collect();
    assert!(!targets.contains(&Some(group)) && !targets.contains(&Some(layer)), "{targets:?}");
    assert!(!targets.contains(&Some(sibling)), "every selected object layer moves");
    assert!(targets.contains(&Some(reference)));
}

#[test]
fn image_help_describes_pasting_and_copying_images() {
    let l = Localizer::shared(UiLanguage::English);
    assert!(l.text(MessageId::COMMANDS_HELP_PASTE_INTO).contains("object layer"));
    assert!(l.text(MessageId::COMMANDS_HELP_PASTE_IN_PLACE).contains("original size"));
    assert!(l.text(MessageId::COMMANDS_HELP_COPY).contains("layer"));
    assert!(l.text(MessageId::COMMANDS_HELP_CUT).contains("layer"));
    assert!(l.text(MessageId::WORKSPACE_TOOL_DESCRIPTION_IMPORT_IMAGE).contains("move, scale and rotate"));
    assert!(!l.text(MessageId::WORKSPACE_TOOL_DESCRIPTION_PASTE_INTO).contains("new layer"));
}

#[test]
fn palm_guarded_object_refusal_notice_blocks_reveal_mask_before_dismissal() {
    let (mut s, layer, _) = fixture();
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Paint }).unwrap();
    pen(&mut s, PenPhase::Down, [600., 600.]);
    pen(&mut s, PenPhase::Up, [600., 600.]);
    let notice = s.state.notice.clone().expect("object paint refusal notice");
    s.dispatch_user_action_with_guard(
        UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::AddMask) },
        1,
        true,
    ).unwrap();
    assert!(s.state.notice.is_some(), "guarded Add Mask refusal notice must stay open");
    assert!(s.engine.document().scene().occurrence(layer).unwrap().mask.is_none(), "guarded Add Mask must not add mask or switch target");
}

#[test]
fn placement_steps_batch_drag_nudge_turn_flip_original_size_reset_and_refusal() {
    let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { override_bytes: Some(2 << 30), ..Default::default() });
    let document = Document::new(PortableId::random(), 1000, 1000, DocumentNames { paint: "Ink".into(), paper: "Paper".into() })
        .with_memory(layer_core::DocumentMemory::new(budget.clone(), None));
    let mut s = launched(UiSession::new(Recorder { tiled_sources: true, ..Default::default() }, document, [1000, 1000], Platform::Gtk).unwrap());
    invoke(&mut s, CommandId::AddLayer);
    invoke(&mut s, CommandId::AddLayer);
    invoke(&mut s, CommandId::Undo);
    let draw_undo = s.engine.undo_len();
    let before_doc = s.engine.document().clone();
    assert!(s.engine.can_undo() && s.engine.can_redo());

    let reservation = budget.admit_import(1024 * 1024).unwrap();
    let s1 = std::sync::Arc::unwrap_or_clone(rgba8_source([200, 100], |x, _| [x as u8, 0, 0, 255]));
    let s2 = std::sync::Arc::unwrap_or_clone(rgba8_source([100, 80], |_, y| [0, y as u8, 0, 255]));
    let prepared = crate::PreparedImages::from_parts(vec![("A".into(), s1), ("B".into(), s2)], Some(reservation.clone()), budget.clone(), None);
    s.place_image_objects(prepared, Some(Point { x: 400., y: 400. }), None, true, false).unwrap();
    assert!(s.objects.placing() && reservation.active());
    assert!(!s.command(CommandId::Undo).enabled && !s.command(CommandId::Redo).enabled);

    let objs: Vec<_> = s.objects.placement.as_ref().unwrap().objects.clone();
    assert_eq!(objs.len(), 2);
    let snap = |s: &UiSession<Recorder>| objs.iter().map(|&h| affine(s, h)).collect::<Vec<_>>();
    let a0 = snap(&s);

    drag(&mut s, [350., 400.], [390., 420.]);
    let a1 = snap(&s);
    assert_ne!(a1, a0);
    assert!(s.command(CommandId::Undo).enabled && !s.command(CommandId::Redo).enabled);

    for _ in 0..3 { key(&mut s, "ArrowRight", true, false, false); }
    assert!(!s.command(CommandId::Undo).enabled);
    key(&mut s, "ArrowRight", false, false, false);
    assert!(s.command(CommandId::Undo).enabled);
    let a2 = snap(&s);
    assert_ne!(a2, a1);

    key(&mut s, "ArrowDown", true, false, false);
    assert!(!s.command(CommandId::Undo).enabled);
    s.input(UiInput::Blur).unwrap();
    assert!(s.command(CommandId::Undo).enabled);
    let a3 = snap(&s);
    assert_ne!(a3, a2);

    invoke(&mut s, CommandId::TransformRotateRight);
    let a4 = snap(&s);
    invoke(&mut s, CommandId::TransformFlipHorizontal);
    let a5 = snap(&s);
    let corner = s.session_frame().unwrap().unit.map([1., 1.]);
    drag(&mut s, [corner[0] as f32, corner[1] as f32], [(corner[0] + 60.) as f32, (corner[1] + 40.) as f32]);
    let a6 = snap(&s);
    invoke(&mut s, CommandId::PlacementOriginalSize);
    let a7 = snap(&s);
    assert_ne!(a7, a6);
    invoke(&mut s, CommandId::ResetTransform);
    let a8 = snap(&s);
    for (x, y) in a8.iter().zip(&a0) { near(*x, *y); }

    s.engine.backend_mut().image_affine_error = Some(layer_render::BackendError("preflight refused"));
    assert!(s.dispatch(UiAction::Invoke { command: CommandId::Undo }).is_err());
    for (x, y) in snap(&s).iter().zip(&a8) { near(*x, *y); }
    assert!(s.command(CommandId::Undo).enabled && !s.command(CommandId::Redo).enabled);
    s.engine.backend_mut().image_affine_error = None;

    for expected in [&a7, &a6, &a5, &a4, &a3, &a2, &a1, &a0] {
        invoke(&mut s, CommandId::Undo);
        assert!(s.objects.placing() && reservation.active());
        for (x, y) in snap(&s).iter().zip(expected) { near(*x, *y); }
    }
    assert!(!s.command(CommandId::Undo).enabled && s.command(CommandId::Redo).enabled);

    drag(&mut s, [350., 400.], [350., 400.]);
    assert!(!s.command(CommandId::Undo).enabled && s.command(CommandId::Redo).enabled);
    pen_at(&mut s, 60, PenPhase::Down, [350., 400.]);
    pen_at(&mut s, 61, PenPhase::Move, [380., 400.]);
    pen_at(&mut s, 62, PenPhase::Cancel, [380., 400.]);
    assert!(!s.command(CommandId::Undo).enabled && s.command(CommandId::Redo).enabled);

    invoke(&mut s, CommandId::Redo);
    invoke(&mut s, CommandId::Redo);
    for (x, y) in snap(&s).iter().zip(&a2) { near(*x, *y); }
    invoke(&mut s, CommandId::CancelTransform);
    assert!(!s.objects.placing() && !reservation.active());
    assert_eq!(budget.snapshot().reserved_bytes, 0);
    assert_eq!(s.engine.undo_len(), draw_undo);
    assert!(s.engine.can_undo() && s.engine.can_redo());
    assert_live_artwork_eq(s.engine.document(), &before_doc);

    let res2 = budget.admit_import(1024 * 1024).unwrap();
    let s1b = std::sync::Arc::unwrap_or_clone(rgba8_source([200, 100], |x, _| [x as u8, 0, 0, 255]));
    let s2b = std::sync::Arc::unwrap_or_clone(rgba8_source([100, 80], |_, y| [0, y as u8, 0, 255]));
    let prep2 = crate::PreparedImages::from_parts(vec![("A".into(), s1b), ("B".into(), s2b)], Some(res2.clone()), budget.clone(), None);
    s.place_image_objects(prep2, Some(Point { x: 400., y: 400. }), None, true, false).unwrap();
    let objs2 = s.objects.placement.as_ref().unwrap().objects.clone();
    drag(&mut s, [350., 400.], [390., 420.]);
    let after_drag: Vec<_> = objs2.iter().map(|&h| affine(&s, h)).collect();
    invoke(&mut s, CommandId::TransformRotateRight);
    invoke(&mut s, CommandId::Undo);
    invoke(&mut s, CommandId::ApplyTransform);
    assert!(!s.objects.placing() && !res2.active());
    assert_eq!(s.engine.undo_len(), draw_undo + 1);
    for (&h, &expected) in objs2.iter().zip(&after_drag) { near(affine(&s, h), expected); }
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.undo_len(), draw_undo);
    assert_live_artwork_eq(s.engine.document(), &before_doc);
}
