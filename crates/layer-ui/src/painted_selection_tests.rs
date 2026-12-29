mod painted_selection_checks {
    use super::*;
    #[test]
    fn saving_quick_mask_activates_saved_layer_and_navigation_hides_only_previous_mask() {
        use layer_core::SelectionTarget;
        let mut s = session(Platform::Gtk);
        let art = s.engine.document().working.occurrence.unwrap();
        let saved_menus = |s: &UiSession<Recorder>| {
            s.application_menu(ApplicationMenu::Select).sections.into_iter().flatten()
                .filter(|i| matches!(i.label.as_str(), "Load Selection" | "Replace Selection Layer from Current Selection"))
                .collect::<Vec<_>>()
        };
        assert_eq!(saved_menus(&s).len(), 2);
        assert!(saved_menus(&s).iter().all(|i| !i.enabled && i.sections.is_empty()));
        invoke(&mut s, CommandId::SelectAll);
        let coverage = s.engine.document().working.selection.clone().unwrap();
        invoke(&mut s, CommandId::QuickMask);
        invoke(&mut s, CommandId::SaveSelectionLayer);
        let first = s.engine.document().working.occurrence.unwrap();
        assert_ne!(first, art);
        assert_eq!(s.selection_masks.target(), Some(SelectionTarget::Saved(first)));
        assert!(!s.state.layer_tools.quick_mask);
        assert!(!s.state.layers.iter().any(|l| l.quick_mask));
        assert_eq!(s.engine.document().saved_selection(first).unwrap(), coverage);
        assert!(saved_menus(&s).iter().all(|i| i.enabled && i.sections[0].len() == 1));
        invoke(&mut s, CommandId::NewSelectionLayer);
        let second = s.engine.document().working.occurrence.unwrap();
        assert!(!s.engine.document().effective_visibility(first));
        assert!(s.engine.document().effective_visibility(second));
        let authored = s.engine.document().clone();
        let checkpoint = s.engine.checkpoint();
        let redo = s.engine.can_redo();
        s.layer_action(LayerAction::Select { id: crate::session::occurrence_token(art), mask: false }).unwrap();
        assert_live_artwork_eq(s.engine.document(), &authored);
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert_eq!(s.engine.can_redo(), redo);
        assert!(!s.engine.document().effective_visibility(second));
        s.layer_action(LayerAction::Select { id: crate::session::occurrence_token(first), mask: false }).unwrap();
        assert!(s.engine.document().effective_visibility(first));
        assert_live_artwork_eq(s.engine.document(), &authored);
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert_eq!(s.engine.can_redo(), redo);
        assert!(s.engine.document().scene().occurrence(first).unwrap().visible);
        assert!(s.engine.document().scene().occurrence(second).unwrap().visible);
        assert!(s.state.layers.iter().find(|layer| layer.id == crate::session::occurrence_token(first)).unwrap().visible);
        assert!(!s.state.layers.iter().find(|layer| layer.id == crate::session::occurrence_token(second)).unwrap().visible);
        assert!(!s.engine.document().effective_visibility(second));
        // Navigation neither adds undo steps nor destroys redo.
        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.document().scene().occurrence(second).is_none());
        s.layer_action(LayerAction::Select { id: crate::session::occurrence_token(art), mask: false }).unwrap();
        assert!(s.command(CommandId::Redo).enabled);
        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.document().scene().occurrence(first).is_none());
        assert_eq!(s.engine.document().working.selection, Some(coverage));
    }
    #[test]
    fn explicit_saved_selection_visibility_keeps_artwork_checkpoint_and_redo() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::NewSelectionLayer);
        let first = s.engine.document().working.occurrence.unwrap();
        invoke(&mut s, CommandId::NewSelectionLayer);
        let second = s.engine.document().working.occurrence.unwrap();
        assert_eq!(s.engine.document().working.selection_overlays.visibility.get(&first), Some(&false));
        assert!(!s.engine.document().effective_visibility(first));
        let authored = s.engine.document().clone();
        let checkpoint = s.engine.checkpoint();
        s.layer_action(LayerAction::Visibility { id: crate::session::occurrence_token(first), value: true }).unwrap();
        assert!(s.engine.document().effective_visibility(first));
        assert!(s.engine.document().effective_visibility(second));
        assert_eq!(s.engine.document().working.selection_overlays.visibility.get(&first), Some(&true));
        assert_live_artwork_eq(s.engine.document(), &authored);
        assert_eq!(s.engine.checkpoint(), checkpoint);
        s.layer_action(LayerAction::Visibility { id: crate::session::occurrence_token(first), value: false }).unwrap();
        assert!(s.engine.document().scene().occurrence(first).unwrap().visible);
        assert!(!s.engine.document().effective_visibility(first));
        assert_eq!(s.engine.document().working.selection_overlays.visibility.get(&first), Some(&false));
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert_live_artwork_eq(s.engine.document(), &authored);
        invoke(&mut s, CommandId::Undo);
        assert!(s.command(CommandId::Redo).enabled);
        let mut working=s.engine.document().working.clone();working.solo_visibility=Some([(first,true)].into());
        s.engine.preview_edit(layer_core::Edit::Working(working)).unwrap();
        let solo=s.engine.document().working.solo_visibility.clone();
        let artwork=s.engine.document().artwork.clone();let checkpoint=s.engine.checkpoint();
        for value in [true,false] {
            s.layer_action(LayerAction::Visibility {id:crate::session::occurrence_token(first),value}).unwrap();
            assert_eq!(s.engine.document().artwork,artwork);assert_eq!(s.engine.checkpoint(),checkpoint);
            assert_eq!(s.engine.document().working.solo_visibility,solo);
            assert!(s.command(CommandId::Redo).enabled);
        }
    }
    #[test]
    fn mask_mode_couples_overlay_and_painting_and_bucket_uses_displayed_color() {
        use layer_core::{EffectValue, color::{RgbColor, RgbSpace}};
        let mut s = session(Platform::Gtk);
        let artwork = s.state.colors.clone();
        invoke(&mut s, CommandId::QuickMask);
        let color = RgbColor::new(RgbSpace::Srgb, [0.,0.5,1.,1.]).unwrap();
        s.mask_color_action(ColorAction::SetSlot { slot: ColorSlot::Foreground, color }).unwrap();
        s.effect_action(EffectAction::UseCurrentColor { layer: 0, key: "mask_color".into() }).unwrap();
        assert_eq!(s.mask_properties().color, color);
        assert_eq!(s.state.colors, artwork);
        assert!(!s.grayscale_masks());
        assert_eq!((s.mask_paint_value(false),s.mask_paint_value(true)),(1.,0.));
        s.effect_action(EffectAction::Set { layer: 0, key: "mask_mode".into(), value: EffectValue::Choice(1) }).unwrap();
        assert!(s.grayscale_masks());
        assert_eq!(s.mask_paint_value(true),1.);
        invoke(&mut s, CommandId::ResetMaskColors);
        assert_eq!(s.mask_paint_value(false),0.);
        invoke(&mut s, CommandId::SwapMaskColors);
        assert_eq!(s.mask_paint_value(false),1.);
        assert_eq!(s.state.layer_properties.controls.iter().map(|c|c.key.as_str()).collect::<Vec<_>>(),["mask_mode","mask_color","mask_opacity"]);
        let menu = s.application_menu(ApplicationMenu::Select);
        assert!(!menu.sections.iter().flatten().any(|i| matches!(i.action, Some(UiAction::Invoke { command: CommandId::RectangleSelect | CommandId::SelectionBrush | CommandId::Lasso }))));
        assert_eq!(CommandId::SelectionBrush.label().as_ref(), "Paint selection");
    }
    #[test]
    fn mask_mode_is_global_persisted_and_preserves_colors_and_layer_properties() {
        use layer_core::{EffectValue, color::{RgbColor, RgbSpace}};
        let mut s = session(Platform::Gtk);
        let set = |layer, key: &str, value| UiAction::Effect { action: EffectAction::Set { layer, key: key.into(), value } };
        invoke(&mut s, CommandId::QuickMask);
        let cyan = RgbColor::new(RgbSpace::Srgb, [0., 0.5, 1., 1.]).unwrap();
        s.mask_color_action(ColorAction::SetSlot { slot: ColorSlot::Foreground, color: cyan }).unwrap();
        s.dispatch(set(0, "mask_mode", EffectValue::Choice(1))).unwrap();
        assert_eq!(s.selection_masks.colors.definition(), cyan);
        assert!((s.mask_paint_value(false) - 0.4298).abs() < 1e-5);
        assert!(s.state.requests.iter().any(|r| matches!(&r.kind, HostRequestKind::SaveSettings { settings } if settings.selection_painting == layer_core::SelectionPaintBehavior::BlackWhite)));
        assert!(!s.engine.can_undo());
        s.dispatch(set(0, "mask_opacity", EffectValue::Number(0.3))).unwrap();
        invoke(&mut s, CommandId::SaveSelectionLayer);
        let first = s.engine.document().working.occurrence.unwrap();
        invoke(&mut s, CommandId::NewSelectionLayer);
        let second = s.engine.document().working.occurrence.unwrap();
        s.dispatch(set(crate::session::occurrence_token(second), "mask_color", EffectValue::Color(cyan))).unwrap();
        let before = s.engine.document().clone();
        s.dispatch(set(crate::session::occurrence_token(second), "mask_mode", EffectValue::Choice(0))).unwrap();
        assert_eq!(*s.engine.document(), before, "mode changes do not edit any layer or history");
        s.layer_action(LayerAction::Select { id: crate::session::occurrence_token(first), mask: false }).unwrap();
        assert_eq!(s.state.layer_properties.controls[0].value, EffectValue::Choice(0));
        assert_eq!(s.mask_properties().opacity, 0.3);
        assert_ne!(s.mask_properties().color, cyan);
        s.layer_action(LayerAction::Select { id: crate::session::occurrence_token(second), mask: false }).unwrap();
        assert_eq!(s.mask_properties().color, cyan);
        assert_eq!(s.mask_properties().opacity, 0.5);
        s.dispatch(set(crate::session::occurrence_token(second), "mask_mode", EffectValue::Choice(1))).unwrap();
        let saved = serde_json::to_string(&s.state.settings).unwrap();
        let mut restored = session(Platform::Gtk);
        restored.dispatch(UiAction::RestoreSettings { settings: Box::new(serde_json::from_str(&saved).unwrap()) }).unwrap();
        invoke(&mut restored, CommandId::QuickMask);
        assert_eq!(restored.state.layer_properties.controls[0].value, EffectValue::Choice(1));
    }

    fn send(s: &mut UiSession<Recorder>, phase: PenPhase, x: f32) {
        let mut e = event(s, 1, phase, 1.);
        e.surface_position = Point { x, y: 100. };
        s.pen(e);
    }
    fn reply(s: &mut UiSession<Recorder>, value: u32) {
        let id = s.engine.backend().selection_updates.last().unwrap().id;
        s.engine.backend_mut().selection_reply = Some(layer_render::SelectionPaintResult {
            changed: true,
            request_id: id,
            pixels: std::sync::Arc::new(
                layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![value]).unwrap(),
            ),
        });
    }
    #[test]
    fn a_selection_capture_refused_for_memory_keeps_the_selection_and_explains() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::SelectionBrush);
        let before = s.engine.document().working.selection.clone();
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 100.);
        s.frame(1, 1).unwrap();
        s.engine.backend_mut().selection_refusal = true;
        s.frame(2, 2).unwrap();
        assert_eq!(s.engine.document().working.selection, before);
        assert_eq!(s.state.notice.as_ref().unwrap().text, s.localization().text(MessageId::DOCUMENTS_TOO_LARGE_MEMORY).as_ref());
        assert!(!s.painted_selections.busy());
        s.frame(3, 3).unwrap();
    }
    #[test]
    fn color_transition_waits_for_selection_capture_and_discards_gpu_requests() {
        use layer_core::{ColorTransition, color::{DocumentColor, RgbSpace, SampleDepth}};
        let mut s = session(Platform::Gtk);
        let color = DocumentColor { space: RgbSpace::DisplayP3, depth: SampleDepth::U16 };
        let prepare = |s: &UiSession<Recorder>| s.prepare_document_color_transition(ColorTransition::Apply {
            edit: Box::new({let doc=s.engine.document();let mut composition=doc.composition().clone();composition.color=color;layer_core::Edit::Composition(layer_core::authored::RecordChange::replace(&doc.artwork.compositions,doc.artwork.root,Some(composition)).unwrap())}),
        });
        invoke(&mut s, CommandId::SelectionBrush);
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 100.);
        s.frame(1, 1).unwrap();
        assert_eq!(prepare(&s).err().unwrap(), "Wait for selection capture to finish");
        reply(&mut s, 0x80808080);
        s.frame(2, 2).unwrap();
        let (prepared, _) = prepare(&s).unwrap();
        s.eyedropper.queue(layer_render::ColorSampleSource::Composite, [10, 10]);
        s.eyedropper.poll(s.engine.backend_mut(), RgbSpace::Srgb).unwrap();
        assert!(s.request_filter_previews(1, vec!["curves".into()]).unwrap());
        assert!(s.eyedropper.busy() && s.renderer_mut().filter_preview.is_some());
        s.renderer_mut().prepared_color = Some(color);
        s.commit_document_color_transition(prepared).unwrap();
        assert!(!s.eyedropper.busy() && !s.painted_selections.busy());
        assert!(s.renderer_mut().filter_preview.is_none());
    }
    #[test]
    fn mask_final_replay_waits_for_the_existing_submission_acknowledgement() {
        let mut s = session(Platform::Gtk);
        s.select_brush(layer_core::DefaultBrushPreset::GPen as u32).unwrap();
        let mut brush = s.engine.configured_brush().clone();
        brush.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [0., 2.], ..Default::default() };
        s.engine.set_brush(brush).unwrap();
        invoke(&mut s, CommandId::QuickMask);
        s.engine.backend_mut().selection_wait = true;
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Move, 200.);
        s.frame(1, 1).unwrap();
        let original = s.engine.backend().selection_updates[0].dabs.clone();
        send(&mut s, PenPhase::Up, 250.);
        s.frame(2, 2).unwrap();
        let pending = s.engine.backend().selection_updates.last().unwrap();
        assert_eq!(pending.dabs, original);
        assert!(!pending.finish && !pending.restart);
        s.engine.backend_mut().selection_wait = false;
        s.frame(3, 3).unwrap();
        s.frame(4, 4).unwrap();
        let replay = s.engine.backend().selection_updates.last().unwrap();
        assert!(replay.restart && replay.finish);
    }
    #[test]
    fn quick_mask_final_taper_replaces_preview() {
        let mut s = session(Platform::Gtk);
        s.select_brush(layer_core::DefaultBrushPreset::GPen as u32).unwrap();
        let mut brush = s.engine.configured_brush().clone();
        brush.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [0., 2.], ..Default::default() };
        s.engine.set_brush(brush).unwrap();
        invoke(&mut s, CommandId::QuickMask);
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Move, 200.);
        s.frame(1, 1).unwrap();
        assert!(!s.engine.backend().selection_updates.last().unwrap().restart);
        send(&mut s, PenPhase::Up, 250.);
        s.frame(2, 2).unwrap();
        let update = s.engine.backend().selection_updates.last().unwrap();
        assert!(update.restart && update.finish);
        reply(&mut s, 0x80808080);
        s.frame(3, 3).unwrap();
        assert!(s.state.layer_tools.quick_mask);
        assert_eq!(s.state.layer_properties.controls.len(), 3);
        assert!(!s.state.layer_tools.controls.opacity);
        assert!(s.dispatch(UiAction::SetLayerOpacity { id: None, opacity: 0.5 }).is_err());
    }
    #[test]
    fn mask_editing_blocks_artwork_filters_and_destructive_commands() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::QuickMask);
        let id = crate::session::occurrence_token(s.engine.document().working.occurrence.unwrap());
        let layers = s.engine.document().artwork.clone();
        for action in [
            LayerAction::Clear { id },
            LayerAction::Delete { id },
            LayerAction::AddMask { id, replace: false },
            LayerAction::FillSelection,
        ] {
            assert!(s.dispatch(UiAction::Layer { action }).is_err());
        }
        assert!(
            s.dispatch(UiAction::Effect {
                action: EffectAction::Insert {
                    effect: "missing".into()
                }
            })
            .unwrap_err()
            .contains("Return to artwork")
        );
        assert_eq!(s.engine.document().artwork, layers);
    }
    #[test]
    fn quick_mask_colors_remain_unrestricted_and_swap_the_paint_slot() {
        let mut s = session(Platform::Gtk);
        let artwork = s.state.colors.clone();
        invoke(&mut s, CommandId::QuickMask);
        s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: 0, key: "mask_mode".into(), value: layer_core::EffectValue::Choice(1) } }).unwrap();
        s.mask_color_action(ColorAction::SetSlot {
            slot: ColorSlot::Foreground,
            color: layer_core::color::RgbColor::new(
                layer_core::color::RgbSpace::Srgb,
                [1., 0., 0., 1.],
            )
            .unwrap(),
        })
        .unwrap();
        let color = s.state.display_colors().definition().rgba;
        assert_eq!(color, [1., 0., 0., 1.]);
        assert!((s.selection_masks.gray() - 0.2126).abs() < 0.0001);
        invoke(&mut s, CommandId::SwapMaskColors);
        assert_eq!(s.selection_masks.gray(), 1.);
        invoke(&mut s, CommandId::ResetMaskColors);
        assert_eq!(s.selection_masks.gray(), 0.);
        assert_eq!(s.state.colors, artwork);
        invoke(&mut s, CommandId::ReturnToArtwork);
        assert_eq!(s.state.display_colors(), &artwork);
    }
    #[test]
    fn selection_brush_keeps_completed_contacts_ordered_and_defers_undo() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::SelectionBrush);
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 100.);
        s.frame(1, 1).unwrap();
        send(&mut s, PenPhase::Down, 200.);
        send(&mut s, PenPhase::Up, 200.);
        assert_eq!(s.engine.backend().selection_updates.len(), 1);
        reply(&mut s, 0x80808080);
        s.frame(2, 2).unwrap();
        let first = s.engine.document().working.selection.clone().unwrap();
        assert_eq!(
            *s.engine.backend().selection_updates.last().unwrap().before,
            first
        );
        invoke(&mut s, CommandId::Undo); // Must wait for the second completed contact.
        assert_eq!(s.engine.document().working.selection, Some(first.clone()));
        reply(&mut s, 0xc0c0c0c0);
        s.frame(3, 3).unwrap();
        assert_eq!(s.engine.document().working.selection, Some(first));
        assert!(!s.painted_selections.busy());
        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.document().working.selection.is_none());
    }
    #[test]
    fn quick_mask_entry_preserves_none_and_empty_without_history() {
        let mut s = session(Platform::Gtk);
        let colors = s.state.colors.clone();
        invoke(&mut s, CommandId::QuickMask);
        assert!(s.state.layer_tools.quick_mask);
        assert!(s.engine.document().working.selection.is_none());
        assert_eq!(s.current_selection(), Some(layer_core::Selection::empty()));
        assert!(!s.engine.can_undo());
        invoke(&mut s, CommandId::QuickMask);
        assert!(!s.state.layer_tools.quick_mask);
        assert!(s.engine.document().working.selection.is_none());
        assert!(!s.engine.can_undo());
        assert_eq!(s.state.colors, colors);
        s.set_mask_coverage(layer_core::SelectionTarget::Current,layer_core::Selection::empty())
        .unwrap();
        invoke(&mut s, CommandId::QuickMask);
        assert_eq!(s.current_selection(), Some(layer_core::Selection::empty()));
        invoke(&mut s, CommandId::QuickMask);
        assert_eq!(
            s.engine.document().working.selection,
            Some(layer_core::Selection::empty())
        );
    }
    #[test]
    fn quick_mask_captures_before_exit_and_keeps_artwork_untouched() {
        let mut s = session(Platform::Gtk);
        let layers = s.engine.document().artwork.clone();
        invoke(&mut s, CommandId::QuickMask);
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 120.);
        s.frame(1, 1).unwrap();
        let update = s.engine.backend().selection_updates.last().unwrap();
        assert_eq!(update.mode, layer_render::SelectionPaintMode::Gray);
        assert_eq!(*update.before, layer_core::Selection::empty());
        assert_eq!(update.gray, 1.);
        invoke(&mut s, CommandId::ReturnToArtwork);
        assert!(
            s.state.layer_tools.quick_mask,
            "exit waits for committed coverage"
        );
        reply(&mut s, 0x80808080);
        s.frame(2, 2).unwrap();
        assert!(!s.state.layer_tools.quick_mask);
        assert_eq!(s.engine.document().artwork, layers);
        assert!(s.engine.document().working.selection.is_some());
        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.document().working.selection.is_none());
    }
    #[test]
    fn saved_selection_edit_load_and_replace_are_independent() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::SelectAll);
        let original = s.engine.document().working.selection.clone().unwrap();
        invoke(&mut s, CommandId::SaveSelectionLayer);
        let id=s.engine.document().scene().order().iter().copied().find(|h|matches!(s.engine.document().scene().source_target(*h),Some(layer_core::authored::SourceTarget::Selection(_)))).unwrap();
        assert_eq!(s.selection_masks.target(), Some(layer_core::SelectionTarget::Saved(id)));
        s.dispatch(UiAction::SelectLayer { id: crate::session::occurrence_token(id) }).unwrap();
        assert_eq!(s.selection_masks.target(), Some(layer_core::SelectionTarget::Saved(id)));
        invoke(&mut s, CommandId::ClearSelectionMask);
        assert_eq!(
            s.engine.document().saved_selection(id).unwrap(),
            layer_core::Selection::empty()
        );
        assert_eq!(s.engine.document().working.selection.as_ref(), Some(&original));
        s.dispatch(UiAction::Selection {
            action: SelectionAction::ReplaceLayer { id: crate::session::occurrence_token(id) },
        })
        .unwrap();
        assert_eq!(s.engine.document().saved_selection(id).unwrap(), original);
        invoke(&mut s, CommandId::ClearSelectionMask);
        s.dispatch(UiAction::Selection {
            action: SelectionAction::LoadLayer {
                id: crate::session::occurrence_token(id),
                mode: SelectionMode::New,
                inverted: false,
            },
        })
        .unwrap();
        assert!(s.selection_masks.target().is_none());
        assert_eq!(
            s.engine.document().working.selection,
            Some(layer_core::Selection::empty())
        );
        invoke(&mut s, CommandId::SelectAll);
        assert_eq!(
            s.engine.document().saved_selection(id).unwrap(),
            layer_core::Selection::empty()
        );
        invoke(&mut s, CommandId::Deselect);
        assert!(s.command(CommandId::Reselect).enabled);
        invoke(&mut s, CommandId::Reselect);
        assert_eq!(s.engine.document().working.selection, Some(original));
    }
    #[test]
    fn saved_selection_locked_destination_and_non_dry_brush_do_not_paint_artwork() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::NewSelectionLayer);
        let id = s.engine.document().working.occurrence.unwrap();
        assert!(
            !s.state.layer_tools.controls.opacity
                && !s.state.layer_tools.controls.blend
                && !s.state.layer_tools.controls.mask
        );
        s.layer_action(LayerAction::Lock {
            id: crate::session::occurrence_token(id),
            value: true,
        })
        .unwrap();
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 120.);
        s.frame(1, 1).unwrap();
        assert!(s.engine.backend().selection_updates.is_empty());
        assert!(s.mask_brush_reason().unwrap().contains("locked"));
        s.layer_action(LayerAction::Lock {
            id: crate::session::occurrence_token(id),
            value: false,
        })
        .unwrap();
        let mut brush = s.engine.configured_brush().clone();
        brush.execution = layer_core::BrushExecution::Smudge;
        s.engine.set_brush(brush).unwrap();
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 120.);
        s.frame(2, 2).unwrap();
        assert!(s.engine.backend().selection_updates.is_empty());
        assert!(s.mask_brush_reason().unwrap().contains("dry brushes"));
    }
    #[test]
    fn selection_submission_stays_frozen_until_ack_while_new_contacts_accumulate() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::SelectionBrush);
        s.engine.backend_mut().selection_wait = true;
        send(&mut s, PenPhase::Down, 100.);
        s.frame(1, 1).unwrap();
        let first = s.engine.backend().selection_updates[0].dabs.clone();
        send(&mut s, PenPhase::Move, 200.);
        send(&mut s, PenPhase::Up, 200.);
        s.frame(2, 2).unwrap();
        assert_eq!(s.engine.backend().selection_updates[1].dabs, first);
        assert!(!s.engine.backend().selection_updates[1].finish);
        s.engine.backend_mut().selection_wait = false;
        s.frame(3, 3).unwrap();
        s.frame(4, 4).unwrap();
        let last = s.engine.backend().selection_updates.last().unwrap();
        assert!(last.finish && !last.dabs.is_empty());
        assert_ne!(last.dabs, first);
    }
    #[test]
    fn unchanged_selection_contact_preserves_none_and_undo() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::SelectionBrush);
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 100.);
        s.frame(1, 1).unwrap();
        reply(&mut s, 0);
        s.engine
            .backend_mut()
            .selection_reply
            .as_mut()
            .unwrap()
            .changed = false;
        s.frame(2, 2).unwrap();
        assert!(s.engine.document().working.selection.is_none());
        assert!(!s.engine.can_undo());
        assert!(!s.painted_selections.busy());
    }
    #[test]
    fn escape_cancelling_mouse_alt_selection_stroke_ends_opposite_mode() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::SelectAll);
        invoke(&mut s, CommandId::SelectionBrush);
        invoke(&mut s, CommandId::SelectionAdd);
        s.frame(1, 1).unwrap();

        s.input(UiInput::Key {
            key: "Alt".into(),
            latin: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers { alt: true, ..Modifiers::default() },
            editing: false,
            divider: None,
        }).unwrap();
        let down = s.input(UiInput::Pointer {
            id: 1,
            phase: ContactPhase::Down,
            kind: PointerKind::Mouse,
            button: PointerButton::Primary,
            position: [120., 300.],
            time_ns: 2,
        }).unwrap();
        assert!(down.paint);
        send(&mut s, PenPhase::Down, 120.);
        send(&mut s, PenPhase::Move, 140.);
        s.frame(3, 3).unwrap();
        assert_eq!(s.engine.backend().selection_updates.last().unwrap().mode, layer_render::SelectionPaintMode::Subtract);

        escape(&mut s);
        let up = s.input(UiInput::Pointer {
            id: 1,
            phase: ContactPhase::Up,
            kind: PointerKind::Mouse,
            button: PointerButton::Primary,
            position: [140., 300.],
            time_ns: 4,
        }).unwrap();
        assert!(!up.paint, "Escape ended pointer paint ownership so mouse Up sends no pen event");
        s.input(UiInput::Key {
            key: "Alt".into(),
            latin: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::default(),
            editing: false,
            divider: None,
        }).unwrap();

        let next_down = s.input(UiInput::Pointer {
            id: 1,
            phase: ContactPhase::Down,
            kind: PointerKind::Mouse,
            button: PointerButton::Primary,
            position: [200., 300.],
            time_ns: 5,
        }).unwrap();
        assert!(next_down.paint);
        send(&mut s, PenPhase::Down, 200.);
        send(&mut s, PenPhase::Up, 220.);
        s.frame(6, 6).unwrap();
        assert_eq!(
            s.engine.backend().selection_updates.last().unwrap().mode,
            layer_render::SelectionPaintMode::Add,
            "next stroke without Alt must use Add, not the cancelled Alt Subtract mode"
        );
    }

    #[test]
    fn selection_brush_latches_alt_preserves_empty_and_keeps_its_settings() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::SelectionBrush);
        s.interaction.modifiers.alt = true;
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 100.);
        s.frame(1, 1).unwrap();
        assert!(s.engine.backend().selection_updates.is_empty());
        s.interaction.modifiers.alt = false;
        invoke(&mut s, CommandId::SelectionSubtract);
        s.interaction.modifiers.alt = true;
        send(&mut s, PenPhase::Down, 100.);
        s.interaction.modifiers.alt = false;
        send(&mut s, PenPhase::Up, 100.);
        s.frame(2, 2).unwrap();
        assert_eq!(
            s.engine.backend().selection_updates[0].mode,
            layer_render::SelectionPaintMode::Add
        );
        reply(&mut s, 0);
        s.frame(3, 3).unwrap();
        assert!(
            s.engine.document().working.selection.is_some(),
            "empty remains a selection"
        );
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Cancel, 100.);
        assert!(s.painted_selections.busy());
        s.frame(4,4).unwrap();
        assert!(s.engine.backend().selection_updates.last().unwrap().finish);
        reply(&mut s,0);
        s.frame(5,5).unwrap();
        assert!(!s.painted_selections.busy());
        s.dispatch(UiAction::SetToolSetting {
            id: "selection_brush_size".into(),
            value: 75.,
        })
        .unwrap();
        let saved = serde_json::to_string(&s.editing_state()).unwrap();
        let mut restored = session(Platform::Gtk);
        restored.restore_editing(serde_json::from_str(&saved).unwrap()).unwrap();
        assert_eq!(
            restored.selection_tools.options.brush,
            s.selection_tools.options.brush
        );
        assert_eq!(restored.state.tool_settings[0].value, 75.);
        assert_eq!(restored.state.tool_actions.len(), 4);
        assert!(restored.state.tool_actions.iter().all(|a| !matches!(
            a.command,
            CommandId::SelectionNew | CommandId::SelectionIntersect
        )));
    }
    #[test]
    fn mask_properties_share_paint_semantics_and_saved_history() {
        use layer_core::{EffectValue, SelectionPaintBehavior};
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::QuickMask);
        let row = &s.state.layers[0];
        assert!(row.quick_mask && row.selection_layer && row.drawing && row.selected);
        assert_eq!(row.selection_icon, "layer-brush-symbolic");
        assert!(!row.can_rename);
        assert_eq!(s.state.layer_properties.layer, Some(0));
        let revision = row.paint_revision;
        s.refresh_document();
        assert_eq!(s.state.layers[0].paint_revision, revision, "temporary thumbnails stay cached across UI refreshes");
        assert_eq!(s.mask_paint_value(false), 1.);
        assert_eq!(s.mask_paint_value(true), 0.);
        for (phase, value) in [(ContactPhase::Down, 0.2), (ContactPhase::Cancel, 0.2), (ContactPhase::Up, 0.2)] {
            s.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action: Box::new(EffectAction::Set { layer: 0, key: "mask_opacity".into(), value: EffectValue::Number(value) }) } }).unwrap();
        }
        assert_eq!(s.mask_properties().opacity, 0.5);
        assert!(s.require_idle().is_ok());
        let set = |layer, key: &str, value| UiAction::Effect { action: EffectAction::Set { layer, key: key.into(), value } };
        s.dispatch(set(0, "mask_mode", EffectValue::Choice(1))).unwrap();
        assert_eq!(s.state.settings.selection_painting, SelectionPaintBehavior::BlackWhite);
        assert_eq!(s.mask_paint_value(false), s.selection_masks.gray());
        s.dispatch(set(0, "mask_opacity", EffectValue::Number(0.3))).unwrap();
        assert!(!s.engine.can_undo(), "temporary properties are not artwork history");
        invoke(&mut s, CommandId::SaveSelectionLayer);
        let id=s.engine.document().scene().order().iter().copied().find(|h|matches!(s.engine.document().scene().source_target(*h),Some(layer_core::authored::SourceTarget::Selection(_)))).unwrap();
        assert_eq!(s.mask_properties().opacity, 0.3);
        invoke(&mut s, CommandId::ReturnToArtwork);
        s.dispatch(UiAction::SelectLayer { id: crate::session::occurrence_token(id) }).unwrap();
        assert_eq!(s.selection_masks.target(), Some(layer_core::SelectionTarget::Saved(id)));
        let artwork=s.engine.document().artwork.clone();let checkpoint=s.engine.checkpoint();
        s.dispatch(set(crate::session::occurrence_token(id), "mask_opacity", EffectValue::Number(0.7))).unwrap();
        assert_eq!(s.engine.document().artwork,artwork);
        assert_eq!(s.engine.checkpoint(),checkpoint);
        assert_eq!(s.mask_properties().opacity, 0.7);
        assert!(s.dispatch(set(crate::session::occurrence_token(id), "mask_opacity", EffectValue::Number(2.))).is_err());
        let original = s.mask_properties();
        for (phase, value) in [(ContactPhase::Down, 0.5), (ContactPhase::Move, 0.1), (ContactPhase::Cancel, 0.1)] {
            s.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action: Box::new(EffectAction::Set { layer: crate::session::occurrence_token(id), key: "mask_opacity".into(), value: EffectValue::Number(value) }) } }).unwrap();
        }
        assert_eq!(s.mask_properties(), original);
        for phase in [ContactPhase::Down,ContactPhase::Move,ContactPhase::Up] {
            s.dispatch(UiAction::Effect {action:EffectAction::Gesture {phase,action:Box::new(EffectAction::Set {
                layer:crate::session::occurrence_token(id),key:"mask_opacity".into(),value:EffectValue::Number(0.4)})}}).unwrap();
        }
        assert_eq!(s.mask_properties().opacity,0.4);
        assert_eq!(s.engine.document().artwork,artwork);
        assert_eq!(s.engine.checkpoint(),checkpoint);
    }

    fn snap_reply(s: &mut UiSession<Recorder>, mask_byte: u8) {
        let req = s.engine.backend().snap_requests.last().unwrap().clone();
        let extent = s.engine.document().composition().size;
        let stride = extent[0].div_ceil(4);
        let mut words = vec![0u32; (stride * extent[1]) as usize];
        let val = u32::from(mask_byte);
        let word = val | (val << 8) | (val << 16) | (val << 24);
        for y in 0..8u32 {
            words[(y * stride) as usize] = word;
        }
        s.engine.backend_mut().region_reply = Some(layer_render::RegionResult {
            request_id: req.request_id,
            pixels: std::sync::Arc::new(
                layer_core::SelectionPixels::bytes(extent, [0, 0, 4, 8], words).unwrap(),
            ),
            placement: layer_core::Affine::IDENTITY,
            underfill: None,
            gaps: None,
            tonal_sample: None,
            next: None,
            colour_on_solid: false,
            translucent_seed: false,
        });
    }

    fn snap_footprint_reply(s: &mut UiSession<Recorder>, x0: u32, y0: u32) {
        let id = s.engine.backend().selection_updates.last().unwrap().id;
        let extent = s.engine.document().composition().size;
        let stride = extent[0].div_ceil(4);
        let mut words = vec![0u32; (stride * extent[1]) as usize];
        for y in y0..(y0 + 16).min(extent[1]) {
            for x in x0..(x0 + 16).min(extent[0]) {
                words[(y * stride + x / 4) as usize] |= 255u32 << ((x % 4) * 8);
            }
        }
        s.engine.backend_mut().selection_reply = Some(layer_render::SelectionPaintResult {
            changed: true,
            request_id: id,
            pixels: std::sync::Arc::new(
                layer_core::SelectionPixels::bytes(extent, [x0, y0, (x0 + 16).min(extent[0]), (y0 + 16).min(extent[1])], words).unwrap(),
            ),
        });
    }

    fn has_tool_extra(s: &UiSession<Recorder>, target: &str) -> bool {
        s.state.tool_extra.iter().any(|o| match o {
            ToolOption::Choice { id, .. } | ToolOption::Checklist { id, .. } => *id == target,
            _ => false,
        })
    }

    #[test]
    fn snap_footprint_queues_region_commits_one_undo_step_and_skips_loop_fill() {
        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        assert!(s.engine.backend().object_reading_preparation.is_none());

        invoke(&mut s, CommandId::SelectionBrush);
        s.frame(1, 1).unwrap();
        assert!(s.engine.backend().object_reading_preparation.is_none());

        invoke(&mut s, CommandId::SelectionSnap);
        s.frame(2, 2).unwrap();
        assert!(s.selection_tools.options.brush.snap);
        assert!(s.engine.backend().object_reading_preparation.is_some());

        s.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 40. }).unwrap();
        let before_undo = s.engine.undo_len();

        let pts = [(100., 100.), (140., 100.), (140., 140.), (100., 140.), (100., 100.)];
        for (idx, (x, y)) in pts.iter().enumerate() {
            let phase = if idx == 0 { PenPhase::Down } else if idx + 1 == pts.len() { PenPhase::Up } else { PenPhase::Move };
            let mut e = event(&s, 1, phase, 0.8);
            e.surface_position = Point { x: *x, y: *y };
            s.pen(e);
        }
        s.frame(3, 3).unwrap();
        let paint = s.engine.backend().selection_updates.last().unwrap().clone();
        assert_eq!(*paint.before, layer_core::Selection::empty());
        assert!(paint.enclosed.is_none());
        assert_eq!(paint.mode, layer_render::SelectionPaintMode::Add);
        assert!(!paint.dabs.is_empty());
        assert!((paint.dabs[0].radii[0] - 16.0).abs() < 0.25);

        snap_footprint_reply(&mut s, 96, 96);
        s.frame(4, 4).unwrap();
        assert_eq!(s.engine.backend().snap_requests.len(), 1);
        let req = &s.engine.backend().snap_requests[0];
        assert!(req.strokes[0].adding);
        assert!(req.previous.is_none());
        assert!(!req.points.is_empty());
        assert_eq!(req.strokes.len(), 1);

        snap_reply(&mut s, 255);
        s.frame(5, 5).unwrap();
        assert!(s.engine.document().working.selection.is_some());
        assert_eq!(s.engine.undo_len(), before_undo + 1);
        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.document().working.selection.is_none());
        assert_eq!(s.engine.undo_len(), before_undo);
    }

    #[test]
    fn snap_orders_second_stroke_ignores_undo_late_answer_document_switch_and_renderer_replace() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::SelectionBrush);
        invoke(&mut s, CommandId::SelectionSnap);
        s.frame(1, 1).unwrap();

        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 120.);
        s.frame(2, 2).unwrap();
        snap_footprint_reply(&mut s, 96, 96);
        s.frame(3, 3).unwrap();
        assert_eq!(s.engine.backend().snap_requests.len(), 1);

        send(&mut s, PenPhase::Down, 140.);
        send(&mut s, PenPhase::Up, 160.);
        s.frame(4, 4).unwrap();
        snap_footprint_reply(&mut s, 136, 96);
        s.frame(5, 5).unwrap();
        assert_eq!(s.engine.backend().snap_requests.len(), 1);

        snap_reply(&mut s, 255);
        s.frame(6, 6).unwrap();
        let after_first = s.engine.document().working.selection.clone().expect("first selection");
        s.frame(7, 7).unwrap();
        assert_eq!(s.engine.backend().snap_requests.len(), 2);
        assert!(s.engine.backend().snap_requests[1].previous.is_some());
        assert_eq!(s.engine.backend().snap_requests[1].strokes.len(), 2);

        invoke(&mut s, CommandId::Undo);
        snap_reply(&mut s, 200);
        s.frame(8, 8).unwrap();
        s.frame(9, 9).unwrap();
        assert_eq!(s.engine.document().working.selection.as_ref(), Some(&after_first));

        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.document().working.selection.is_none());
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 120.);
        s.frame(10, 10).unwrap();
        snap_footprint_reply(&mut s, 96, 96);
        s.frame(11, 11).unwrap();
        assert_eq!(s.engine.backend().snap_requests.len(), 3);
        invoke(&mut s, CommandId::Undo);
        snap_reply(&mut s, 220);
        s.frame(12, 12).unwrap();
        s.frame(13, 13).unwrap();
        assert!(s.engine.document().working.selection.is_none());

        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 120.);
        s.frame(14, 14).unwrap();
        snap_footprint_reply(&mut s, 96, 96);
        s.frame(15, 15).unwrap();
        assert_eq!(s.engine.backend().snap_requests.len(), 4);
        s.replace_renderer(Recorder::default()).unwrap();
        assert!(!s.region_tools.busy());
        assert!(!s.painted_selections.busy());

        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 120.);
        s.frame(16, 16).unwrap();
        snap_footprint_reply(&mut s, 96, 96);
        s.frame(17, 17).unwrap();
        assert_eq!(s.engine.backend().snap_requests.len(), 1);
        let new_doc = Document::new(
            layer_core::PortableId::random(),
            128,
            128,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        s.discard_closed_document(new_doc);
        assert!(!s.region_tools.busy());
        assert!(s.engine.document().working.selection.is_none());
    }

    fn snapping_session() -> UiSession<Recorder> {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::SelectionBrush);
        invoke(&mut s, CommandId::SelectionSnap);
        s.frame(1, 1).unwrap();
        s
    }
    fn escape(s: &mut UiSession<Recorder>) {
        for pressed in [true, false] {
            s.input(UiInput::Key { latin: None, key: "Escape".into(), pressed, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
        }
    }
    fn lift_snap_stroke(s: &mut UiSession<Recorder>, x: f32, tick: u64) {
        send(s, PenPhase::Down, x);
        send(s, PenPhase::Up, x + 20.);
        s.frame(tick, tick).unwrap();
    }
    fn answer_snap_stroke(s: &mut UiSession<Recorder>, value: u8, tick: u64) {
        if s.painted_selections.busy() {
            snap_footprint_reply(s, 96, 96);
            s.frame(tick, tick).unwrap();
        }
        snap_reply(s, value);
        for tick in tick + 1..tick + 4 { s.frame(tick, tick).unwrap(); }
    }

    #[test]
    fn a_pinch_keeps_the_snap_stroke_before_it() {
        for landed in [true, false] {
            let mut s = snapping_session();
            edit_preference(&mut s, PreferenceId::FingerDrawing, PreferenceValue::Choice(1));
            lift_snap_stroke(&mut s, 100., 2);
            snap_footprint_reply(&mut s, 96, 96);
            s.frame(3, 3).unwrap();
            let land = |s: &mut UiSession<Recorder>| {
                snap_reply(s, 255);
                for tick in 4..8 { s.frame(tick, tick).unwrap(); }
            };
            finger_sample(&mut s, 1, ContactPhase::Down, [400., 300.], 100);
            if landed { land(&mut s); }
            finger_sample(&mut s, 2, ContactPhase::Down, [550., 300.], 130);
            for step in 1..5 { finger_sample(&mut s, 2, ContactPhase::Move, [550. + 20. * step as f32, 300.], 130 + step * 10); }
            for (id, x) in [(1, 400.), (2, 630.)] { finger_sample(&mut s, id, ContactPhase::Up, [x, 300.], 190 + id); }
            finger_frames(&mut s, 200);
            if !landed { land(&mut s); }
            assert!(s.engine.document().working.selection.is_some(), "landed {landed}");
            assert_eq!(s.engine.undo_len(), 1, "landed {landed}");
        }
    }

    #[test]
    fn commands_after_a_lifted_snap_stroke_wait_for_it_or_leave_it_alone() {
        for solving in [false, true] {
            for command in [CommandId::SelectionSubtract, CommandId::SelectionSnap, CommandId::Undo, CommandId::Brush, CommandId::Deselect] {
                let case = format!("{command:?}, solving {solving}");
                let mut s = snapping_session();
                lift_snap_stroke(&mut s, 100., 2);
                answer_snap_stroke(&mut s, 255, 3);
                let first = s.engine.document().working.selection.clone().expect("first selection");
                let depth = s.engine.undo_len();

                lift_snap_stroke(&mut s, 140., 10);
                if solving {
                    snap_footprint_reply(&mut s, 136, 96);
                    s.frame(11, 11).unwrap();
                }
                invoke(&mut s, command);
                let brush = &s.selection_tools.options.brush;
                match command {
                    CommandId::SelectionSubtract => assert!(brush.subtract, "{case}: the next stroke's mode shows at once"),
                    CommandId::SelectionSnap => assert!(!brush.snap, "{case}: the switch shows at once"),
                    _ => {}
                }
                answer_snap_stroke(&mut s, 200, 12);
                let now = s.engine.document().working.selection.clone();
                match command {
                    CommandId::Undo => {
                        assert_eq!(now, Some(first), "{case}: only the last stroke is undone");
                        assert_eq!(s.engine.undo_len(), depth, "{case}");
                    }
                    CommandId::Deselect => {
                        assert_eq!(now, None, "{case}");
                        invoke(&mut s, CommandId::Undo);
                        assert!(s.engine.document().working.selection.as_ref().is_some_and(|s| *s != first), "{case}: the stroke came first");
                    }
                    _ => {
                        assert!(now.is_some_and(|now| now != first), "{case}: the stroke is kept");
                        assert_eq!(s.engine.undo_len(), depth + 1, "{case}");
                    }
                }
                if command == CommandId::Brush { assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Paint, "{case}"); }
            }
        }
    }

    #[test]
    fn a_plain_stroke_after_turning_snap_off_builds_on_the_snapped_result() {
        let mut s = snapping_session();
        lift_snap_stroke(&mut s, 100., 2);
        snap_footprint_reply(&mut s, 96, 96);
        s.frame(3, 3).unwrap();
        invoke(&mut s, CommandId::SelectionSnap);
        let painted = s.engine.backend().selection_updates.len();
        lift_snap_stroke(&mut s, 140., 4);
        assert_eq!(s.engine.backend().selection_updates.len(), painted, "it waits for the answer");
        snap_reply(&mut s, 255);
        s.frame(5, 5).unwrap();
        s.frame(6, 6).unwrap();
        let snapped = s.engine.document().working.selection.clone().expect("snapped selection");
        assert_eq!(*s.engine.backend().selection_updates.last().unwrap().before, snapped);
    }

    #[test]
    fn escape_withdraws_the_newest_lifted_snap_stroke_and_keeps_the_one_before() {
        let mut s = snapping_session();
        lift_snap_stroke(&mut s, 100., 2);
        snap_footprint_reply(&mut s, 96, 96);
        s.frame(3, 3).unwrap();
        lift_snap_stroke(&mut s, 140., 4);
        escape(&mut s);
        assert!(!s.painted_selections.busy());
        assert!(s.region_tools.snapping());
        snap_reply(&mut s, 255);
        s.frame(5, 5).unwrap();
        assert!(s.engine.document().working.selection.is_some());
        lift_snap_stroke(&mut s, 180., 6);
        escape(&mut s);
        assert!(!s.painting_selection());
        assert_eq!(s.engine.backend().snap_requests.len(), 1);
    }

    #[test]
    fn escape_withdraws_a_plain_stroke_that_waits_for_a_snapped_one() {
        let mut s = snapping_session();
        lift_snap_stroke(&mut s, 100., 2);
        snap_footprint_reply(&mut s, 96, 96);
        s.frame(3, 3).unwrap();
        invoke(&mut s, CommandId::SelectionSnap);
        lift_snap_stroke(&mut s, 140., 4);
        escape(&mut s);
        assert!(!s.painted_selections.busy());
        snap_reply(&mut s, 255);
        s.frame(5, 5).unwrap();
        assert!(s.engine.document().working.selection.is_some());
    }

    #[test]
    fn escape_withdraws_a_plain_stroke_before_the_snapped_one_is_read() {
        let mut s = snapping_session();
        lift_snap_stroke(&mut s, 100., 2);
        invoke(&mut s, CommandId::SelectionSnap);
        lift_snap_stroke(&mut s, 140., 3);
        escape(&mut s);
        answer_snap_stroke(&mut s, 255, 4);
        assert!(s.engine.document().working.selection.is_some());
        for tick in 9..12 { s.frame(tick, tick).unwrap(); }
        assert!(!s.painting_selection(), "only the plain stroke is withdrawn");
    }

    #[test]
    fn escape_withdraws_a_stroke_that_waits_behind_a_setting() {
        let mut s = snapping_session();
        lift_snap_stroke(&mut s, 100., 2);
        snap_footprint_reply(&mut s, 96, 96);
        s.frame(3, 3).unwrap();
        invoke(&mut s, CommandId::SelectionEditing);
        lift_snap_stroke(&mut s, 140., 4);
        escape(&mut s);
        assert!(s.region_tools.snapping());
        answer_snap_stroke(&mut s, 255, 5);
        s.frame(9, 9).unwrap();
        assert!(s.engine.document().working.selection.is_some());
        assert!(!s.painting_selection());
        assert_eq!(s.engine.backend().snap_requests.len(), 1);
        assert!(s.command(CommandId::SelectionEditing).selected);
    }

    #[test]
    fn escape_leaves_the_undo_meant_for_an_earlier_stroke() {
        for undo_after in [false, true] {
            let mut s = snapping_session();
            let depth = s.engine.undo_len();
            lift_snap_stroke(&mut s, 100., 2);
            snap_footprint_reply(&mut s, 96, 96);
            s.frame(3, 3).unwrap();
            invoke(&mut s, CommandId::Undo);
            lift_snap_stroke(&mut s, 140., 4);
            if undo_after { invoke(&mut s, CommandId::Undo); }
            escape(&mut s);
            assert!(s.region_tools.snapping());
            answer_snap_stroke(&mut s, 255, 5);
            for tick in 9..12 { s.frame(tick, tick).unwrap(); }
            assert!(!s.painting_selection());
            assert!(s.engine.document().working.selection.is_none());
            assert_eq!(s.engine.undo_len(), depth);
            assert!(s.engine.can_redo());
        }
    }

    #[test]
    fn two_undos_take_back_two_strokes_even_when_the_first_found_nothing() {
        let mut s = snapping_session();
        invoke(&mut s, CommandId::SelectAll);
        invoke(&mut s, CommandId::Deselect);
        let depth = s.engine.undo_len();
        lift_snap_stroke(&mut s, 100., 2);
        lift_snap_stroke(&mut s, 140., 3);
        invoke(&mut s, CommandId::Undo);
        invoke(&mut s, CommandId::Undo);
        snap_footprint_reply(&mut s, 96, 96);
        s.frame(4, 4).unwrap();
        let extent = s.engine.document().composition().size;
        snap_reply(&mut s, 0);
        let empty = layer_core::SelectionPixels::bytes(extent, [0; 4], vec![0; (extent[0].div_ceil(4) * extent[1]) as usize]).unwrap();
        s.engine.backend_mut().region_reply.as_mut().unwrap().pixels = std::sync::Arc::new(empty);
        s.frame(5, 5).unwrap();
        s.frame(6, 6).unwrap();
        answer_snap_stroke(&mut s, 255, 7);
        for tick in 11..14 { s.frame(tick, tick).unwrap(); }
        assert!(s.engine.document().working.selection.is_none());
        assert_eq!(s.engine.undo_len(), depth);
    }

    #[test]
    fn leaving_the_window_keeps_a_lifted_snap_stroke() {
        let mut s = snapping_session();
        lift_snap_stroke(&mut s, 100., 2);
        snap_footprint_reply(&mut s, 96, 96);
        s.frame(3, 3).unwrap();
        s.input(UiInput::Blur).unwrap();
        snap_reply(&mut s, 255);
        s.frame(4, 4).unwrap();
        assert!(s.engine.document().working.selection.is_some());
    }

    #[test]
    fn a_stroke_behind_waiting_commands_keeps_the_keys_it_was_drawn_with() {
        let mut s = snapping_session();
        lift_snap_stroke(&mut s, 100., 2);
        answer_snap_stroke(&mut s, 255, 3);
        lift_snap_stroke(&mut s, 140., 10);
        invoke(&mut s, CommandId::Undo);
        invoke(&mut s, CommandId::SelectionSnap);
        s.interaction.modifiers.alt = true;
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 120.);
        s.interaction.modifiers.alt = false;
        answer_snap_stroke(&mut s, 200, 11);
        s.frame(20, 20).unwrap();
        assert_eq!(s.engine.backend().selection_updates.last().unwrap().mode, layer_render::SelectionPaintMode::Subtract);
    }

    #[test]
    fn searching_for_snap_to_edges_offers_the_tool_while_a_brush_is_in_hand() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::SearchCommands);
        s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Query { text: "snap to edges".into() } }).unwrap();
        let first = s.state.command_search.as_ref().unwrap().results[0].clone();
        assert!(first.enabled, "{first:?}");
        assert_eq!(first.label, "Paint selection › Snap to edges");
    }

    #[test]
    fn subtract_starts_over_in_add_when_nothing_is_selected() {
        for snap in [false, true] {
            let mut s = session(Platform::Gtk);
            invoke(&mut s, CommandId::SelectionBrush);
            if snap { invoke(&mut s, CommandId::SelectionSnap); }
            invoke(&mut s, CommandId::SelectionSubtract);
            assert!(s.command(CommandId::SelectionSubtract).selected);
            lift_snap_stroke(&mut s, 100., 1);
            assert!(s.command(CommandId::SelectionAdd).selected);
            assert_eq!(s.engine.backend().selection_updates.last().unwrap().mode, layer_render::SelectionPaintMode::Add);
        }
    }

    #[test]
    fn a_snap_stroke_that_finds_nothing_says_so_and_adds_no_undo_step() {
        let mut s = snapping_session();
        invoke(&mut s, CommandId::SelectAll);
        invoke(&mut s, CommandId::Deselect);
        let depth = s.engine.undo_len();
        assert!(depth > 0);
        lift_snap_stroke(&mut s, 100., 2);
        snap_footprint_reply(&mut s, 96, 96);
        s.frame(3, 3).unwrap();
        snap_reply(&mut s, 0);
        let extent = s.engine.document().composition().size;
        let empty = layer_core::SelectionPixels::bytes(extent, [0; 4], vec![0; (extent[0].div_ceil(4) * extent[1]) as usize]).unwrap();
        s.engine.backend_mut().region_reply.as_mut().unwrap().pixels = std::sync::Arc::new(empty);
        invoke(&mut s, CommandId::SelectionEditing);
        invoke(&mut s, CommandId::Undo);
        s.frame(4, 4).unwrap();
        s.frame(5, 5).unwrap();
        assert!(s.engine.document().working.selection.is_none());
        assert_eq!(s.engine.undo_len(), depth, "Undo was meant for the stroke that found nothing");
        assert_eq!(s.state.notice.as_ref().unwrap().text, s.localization().text(MessageId::COMMANDS_SELECTION_SNAP_NOTHING_FOUND).as_ref());
    }

    #[test]
    fn snap_marks_survive_undo_and_redo_and_reset_on_clear_or_other_tool() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::SelectionBrush);
        invoke(&mut s, CommandId::SelectionSnap);
        s.frame(1, 1).unwrap();

        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 120.);
        s.frame(2, 2).unwrap();
        snap_footprint_reply(&mut s, 96, 96);
        s.frame(3, 3).unwrap();
        snap_reply(&mut s, 255);
        s.frame(4, 4).unwrap();
        assert_eq!(s.engine.backend().snap_requests[0].strokes.len(), 1);

        send(&mut s, PenPhase::Down, 140.);
        send(&mut s, PenPhase::Up, 160.);
        s.frame(5, 5).unwrap();
        snap_footprint_reply(&mut s, 136, 96);
        s.frame(6, 6).unwrap();
        assert_eq!(s.engine.backend().snap_requests[1].strokes.len(), 2);
        snap_reply(&mut s, 200);
        s.frame(7, 7).unwrap();

        invoke(&mut s, CommandId::Undo);
        invoke(&mut s, CommandId::Redo);
        send(&mut s, PenPhase::Down, 180.);
        send(&mut s, PenPhase::Up, 200.);
        s.frame(8, 8).unwrap();
        snap_footprint_reply(&mut s, 176, 96);
        s.frame(9, 9).unwrap();
        assert_eq!(s.engine.backend().snap_requests[2].strokes.len(), 3);
        snap_reply(&mut s, 180);
        s.frame(10, 10).unwrap();

        invoke(&mut s, CommandId::Undo);
        send(&mut s, PenPhase::Down, 180.);
        send(&mut s, PenPhase::Up, 200.);
        s.frame(11, 11).unwrap();
        snap_footprint_reply(&mut s, 176, 96);
        s.frame(12, 12).unwrap();
        assert_eq!(s.engine.backend().snap_requests[3].strokes.len(), 3);
        snap_reply(&mut s, 170);
        s.frame(13, 13).unwrap();

        invoke(&mut s, CommandId::SelectAll);
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 120.);
        s.frame(14, 14).unwrap();
        snap_footprint_reply(&mut s, 96, 96);
        s.frame(15, 15).unwrap();
        assert_eq!(s.engine.backend().snap_requests[4].strokes.len(), 1);
        assert!(s.engine.backend().snap_requests[4].previous.is_some());
        snap_reply(&mut s, 160);
        s.frame(16, 16).unwrap();

        invoke(&mut s, CommandId::Deselect);
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 120.);
        s.frame(17, 17).unwrap();
        snap_footprint_reply(&mut s, 96, 96);
        s.frame(18, 18).unwrap();
        assert_eq!(s.engine.backend().snap_requests[5].strokes.len(), 1);
        assert!(s.engine.backend().snap_requests[5].previous.is_none());
    }

    #[test]
    fn snap_controls_dimming_lines_from_quick_selection_search_and_phone_chevron() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::SelectionBrush);
        assert!(!s.selection_tools.options.brush.snap);
        assert!(s.state.tool_settings.iter().all(|c| !c.details.disabled));
        assert!(!has_tool_extra(&s, "selection-source"));

        invoke(&mut s, CommandId::SelectionSnap);
        assert!(s.selection_tools.options.brush.snap);
        let disabled: Vec<_> = s.state.tool_settings.iter().filter(|c| c.details.disabled).map(|c| c.id).collect();
        assert_eq!(disabled, vec!["selection_brush_hardness", "selection_brush_opacity"]);
        assert!(has_tool_extra(&s, "selection-source"));

        invoke(&mut s, CommandId::SelectionReference);
        assert_eq!(s.region_tools.source[0], RegionSource::Reference);
        assert!(has_tool_extra(&s, "reference-layers"));
        invoke(&mut s, CommandId::AutoSelect);
        assert_eq!(s.region_tools.source[0], RegionSource::Reference);
        invoke(&mut s, CommandId::SelectionVisible);
        invoke(&mut s, CommandId::SelectionBrush);
        assert_eq!(s.region_tools.source[0], RegionSource::Visible);

        invoke(&mut s, CommandId::QuickMask);
        assert!(!s.command(CommandId::SelectionSnap).enabled);
        invoke(&mut s, CommandId::QuickMask);

        invoke(&mut s, CommandId::NewSelectionLayer);
        assert!(!s.command(CommandId::SelectionSnap).enabled);
        invoke(&mut s, CommandId::ReturnToArtwork);

        s.engine.backend_mut().snap_unavailable = true;
        s.refresh_commands();
        assert!(!s.command(CommandId::SelectionSnap).enabled);
        s.engine.backend_mut().snap_unavailable = false;
        s.refresh_commands();
        assert!(s.command(CommandId::SelectionSnap).enabled);

        invoke(&mut s, CommandId::Brush);
        s.selection_tools.options.brush.snap = false;
        invoke(&mut s, CommandId::SearchCommands);
        s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Query { text: "quick selection".into() } }).unwrap();
        let search = s.state.command_search.as_ref().unwrap();
        assert!(search.results.iter().any(|item| item.label.contains("Snap to edges")));
        s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Commit { text: "quick selection".into() } }).unwrap();
        assert_eq!(s.layer_interaction.tool.selection_tool(), Some(SelectionTool::Brush));
        assert!(s.selection_tools.options.brush.snap);

        let mut phone = session(Platform::Gtk);
        phone.set_viewport([360., 780.], [360, 780]).unwrap();
        phone.adopt_workspace(
            PreparedWorkspace::new(
                WorkspaceCapture::from_template(&WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap(),
            ).unwrap(),
        ).unwrap();
        invoke(&mut phone, CommandId::SelectionBrush);
        phone.frame(1, 1).unwrap();
        assert!(phone.state.settings_bar.is_none());
        phone.dispatch(UiAction::Phone { action: PhoneAction::SelectionToolBar }).unwrap();
        phone.frame(2, 2).unwrap();
        let bar = phone.state.settings_bar.as_ref().expect("phone selection settings bar");
        assert_eq!(bar.key.as_deref(), Some("select/brush"));
        invoke(&mut phone, CommandId::DrawingBrush);
        phone.frame(3, 3).unwrap();
        assert!(phone.state.settings_bar.as_ref().is_none_or(|b| b.key.as_deref() != Some("select/brush")));
    }

    #[test]
    fn snap_saved_workspace_round_trips_on_and_defaults_off_without_key() {
        let english = Localizer::shared(UiLanguage::English);
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::SelectionBrush);
        let off_json = serde_json::to_string(&s.editing_state()).unwrap();
        let off_val: serde_json::Value = serde_json::from_str(&off_json).unwrap();
        assert!(off_val["selection"]["brush"].get("snap").is_none());
        let restored_off = EditingState::restore(&off_json, &english);
        assert!(!restored_off.selection.brush.snap);

        invoke(&mut s, CommandId::SelectionSnap);
        let on_json = serde_json::to_string(&s.editing_state()).unwrap();
        let on_val: serde_json::Value = serde_json::from_str(&on_json).unwrap();
        assert_eq!(on_val["selection"]["brush"]["snap"], serde_json::json!(true));
        let restored_on = EditingState::restore(&on_json, &english);
        assert!(restored_on.selection.brush.snap);
    }

    #[test]
    fn snap_keep_points_drops_covered_opposite_points_and_keeps_same_side() {
        let extent = [64u32, 64];
        let stride = extent[0].div_ceil(4);
        let mut words = vec![0u32; (stride * extent[1]) as usize];
        for y in 10..20u32 {
            for x in 10..20u32 {
                words[(y * stride + x / 4) as usize] |= 255u32 << ((x % 4) * 8);
            }
        }
        let area = layer_core::Selection::pixels(std::sync::Arc::new(
            layer_core::SelectionPixels::bytes(extent, [10, 10, 20, 20], words).unwrap(),
        ));
        let existing = vec![
            layer_render::SnapPoint { x: 14.2, y: 14.8, adding: true },
            layer_render::SnapPoint { x: 40.0, y: 40.0, adding: true },
            layer_render::SnapPoint { x: 12.0, y: 12.0, adding: false },
        ];
        let kept = painted_selections::snap_keep_points(&existing, false, &area, &[[15.0, 15.0]]);
        assert_eq!(kept.len(), 3);
        assert!(kept.iter().any(|p| p.x == 40.0 && p.adding));
        assert!(kept.iter().any(|p| p.x == 12.0 && !p.adding));
        assert!(kept.iter().any(|p| p.x == 15.0 && !p.adding));
        assert!(!kept.iter().any(|p| p.x == 14.2));
    }

    #[test]
    fn snap_loads_selection_model_lazily_handles_failure_clears_tint_and_retries_on_next_stroke() {
        let mut s = session(Platform::Gtk);
        s.engine.backend_mut().object_weights_loaded = Some(false);
        invoke(&mut s, CommandId::SelectionBrush);
        s.frame(1, 1).unwrap();
        assert!(!s.state.requests.iter().any(|r| matches!(r.kind, HostRequestKind::LoadSelectionModel)));

        invoke(&mut s, CommandId::SelectionSnap);
        assert!(s.command(CommandId::SelectionSnap).enabled);
        let first_req = s.state.requests.iter().find_map(|r| matches!(r.kind, HostRequestKind::LoadSelectionModel).then_some(r.id)).expect("first model load request");
        s.frame(2, 2).unwrap();
        assert_eq!(s.state.requests.iter().filter(|r| matches!(r.kind, HostRequestKind::LoadSelectionModel)).count(), 1);

        s.complete_selection_model_load(first_req, None).unwrap();
        assert!(s.state.notice.is_none());
        s.frame(3, 3).unwrap();
        assert!(!s.state.requests.iter().any(|r| matches!(r.kind, HostRequestKind::LoadSelectionModel)));

        let cancels_before = s.engine.backend().selection_cancels;
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 120.);
        s.frame(4, 4).unwrap();
        snap_footprint_reply(&mut s, 96, 96);
        s.frame(5, 5).unwrap();
        let retry_req = s.state.requests.iter().find_map(|r| matches!(r.kind, HostRequestKind::LoadSelectionModel).then_some(r.id)).expect("stroke retries model load");
        assert_eq!(s.engine.backend().selection_cancels, cancels_before);
        assert!(s.region_tools.snapping());

        s.complete_selection_model_load(retry_req, None).unwrap();
        assert!(!s.region_tools.snapping());
        assert_eq!(s.engine.backend().selection_cancels, cancels_before + 1);
        assert_eq!(
            s.state.notice.as_ref().unwrap().text,
            s.localization().text(MessageId::COMMANDS_SELECTION_SNAP_LOAD_FAILED).as_ref()
        );

        s.state.notice = None;
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 120.);
        s.frame(6, 6).unwrap();
        snap_footprint_reply(&mut s, 96, 96);
        s.frame(7, 7).unwrap();
        let ok_req = s.state.requests.iter().find_map(|r| matches!(r.kind, HostRequestKind::LoadSelectionModel).then_some(r.id)).expect("next stroke tries again");
        s.complete_selection_model_load(ok_req, Some(std::sync::Arc::from(&b"weights"[..]))).unwrap();
        assert!(s.state.notice.is_none());
        assert_eq!(s.engine.backend().loaded_object_weights.len(), 1);
        assert!(s.engine.backend().object_weights_loaded());
        snap_reply(&mut s, 255);
        s.frame(8, 8).unwrap();
        assert!(s.engine.document().working.selection.is_some());
        assert_eq!(s.engine.backend().selection_cancels, cancels_before + 2);

        s.engine.backend_mut().region_request_refusal = true;
        send(&mut s, PenPhase::Down, 140.);
        send(&mut s, PenPhase::Up, 160.);
        s.frame(9, 9).unwrap();
        snap_footprint_reply(&mut s, 136, 96);
        s.frame(10, 10).unwrap();
        assert!(!s.region_tools.snapping());
        assert_eq!(s.engine.backend().selection_cancels, cancels_before + 3);
        assert_eq!(
            s.state.notice.as_ref().unwrap().text,
            s.localization().text(MessageId::DOCUMENTS_TOO_LARGE_MEMORY).as_ref()
        );
    }

    #[test]
    fn a_stroke_the_device_cannot_snap_ends_with_the_reason_and_the_next_one_selects_what_it_paints() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::SelectionBrush);
        invoke(&mut s, CommandId::SelectionSnap);
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 120.);
        s.frame(1, 1).unwrap();
        snap_footprint_reply(&mut s, 96, 96);
        s.frame(2, 2).unwrap();
        assert!(s.region_tools.snapping());

        snap_reply(&mut s, 255);
        s.engine.backend_mut().region_fails = true;
        s.engine.backend_mut().snap_unavailable = true;
        s.frame(3, 3).unwrap();
        assert!(!s.painting_selection() && s.canvas_idle(), "nothing keeps the app waiting");
        let reason = s.localization().text(MessageId::COMMANDS_SELECTION_SNAP_UNAVAILABLE).to_string();
        assert_eq!(s.state.notice.as_ref().unwrap().text, reason);
        assert_eq!(s.command_disabled_reason(CommandId::SelectionSnap), Some(reason));

        let requests = s.engine.backend().snap_requests.len();
        send(&mut s, PenPhase::Down, 140.);
        send(&mut s, PenPhase::Up, 160.);
        s.frame(4, 4).unwrap();
        snap_footprint_reply(&mut s, 136, 96);
        s.frame(5, 5).unwrap();
        assert!(s.engine.document().working.selection.is_some());
        assert_eq!(s.engine.backend().snap_requests.len(), requests);
    }

    #[test]
    fn a_waiting_snap_stroke_shows_that_snap_is_loading_and_a_loaded_one_does_not() {
        let mut s = session(Platform::Gtk);
        s.engine.backend_mut().object_weights_loaded = Some(false);
        invoke(&mut s, CommandId::SelectionBrush);
        invoke(&mut s, CommandId::SelectionSnap);
        let load = s.state.requests.iter().find_map(|r| matches!(r.kind, HostRequestKind::LoadSelectionModel).then_some(r.id)).unwrap();
        s.engine.backend_mut().snap_loading = Some((1, 4));
        s.frame(1, 1).unwrap();
        assert_eq!(s.brush_loading(), None, "preparing without a stroke is silent");
        send(&mut s, PenPhase::Down, 100.);
        assert_eq!(s.brush_loading(), None);
        send(&mut s, PenPhase::Up, 120.);
        s.frame(2, 2).unwrap();
        let loading = |progress| Some(crate::BrushLoadingView { label: MessageId::COMMON_LOADING_SNAP, progress });
        assert!(!s.region_tools.snapping());
        assert_eq!(s.brush_loading(), loading(Some(0.25)), "the notice does not wait for the stroke's marks");
        snap_footprint_reply(&mut s, 96, 96);

        s.engine.backend_mut().snap_loading = None;
        s.frame(3, 3).unwrap();
        assert_eq!(s.brush_loading(), loading(None));
        s.complete_selection_model_load(load, Some(std::sync::Arc::from(&b"valid"[..]))).unwrap();
        s.engine.backend_mut().snap_loading = Some((1, 4));
        assert_eq!(s.brush_loading(), loading(Some(0.25)));
        s.engine.backend_mut().snap_loading = None;
        assert!(s.region_tools.snapping());
        assert_eq!(s.brush_loading(), None, "a loaded Snap works without the notice");

        s.engine.backend_mut().snap_loading = Some((2, 4));
        invoke(&mut s, CommandId::Brush);
        assert_eq!(s.brush_loading(), loading(Some(0.5)), "the next tool waits for the stroke");
        escape(&mut s);
        assert_eq!(s.brush_loading(), None);
    }

    #[test]
    fn snap_reads_only_while_paint_selection_with_snap_is_active() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::SelectionBrush);
        invoke(&mut s, CommandId::SelectionSnap);
        s.frame(1, 1).unwrap();
        assert!(s.engine.backend().object_reading_preparation.is_some());

        invoke(&mut s, CommandId::Brush);
        s.frame(2, 2).unwrap();
        assert!(s.engine.backend().object_reading_preparation.is_none());

        for stroke in 0..3u64 {
            let x = 60. + stroke as f32 * 24.;
            send(&mut s, PenPhase::Down, x);
            send(&mut s, PenPhase::Move, x + 10.);
            send(&mut s, PenPhase::Up, x + 16.);
            s.frame(3 + stroke, 3 + stroke).unwrap();
            assert!(
                s.engine.backend().object_reading_preparation.is_none(),
                "ordinary brush stroke {stroke} must not request an object reading"
            );
        }

        invoke(&mut s, CommandId::SelectionBrush);
        s.frame(10, 10).unwrap();
        assert!(s.engine.backend().object_reading_preparation.is_some());
    }

    #[test]
    fn snap_render_thread_weight_failure_ends_stroke_clears_tint_and_retries() {
        let mut s = session(Platform::Gtk);
        s.engine.backend_mut().object_weights_loaded = Some(false);
        invoke(&mut s, CommandId::SelectionBrush);
        invoke(&mut s, CommandId::SelectionSnap);
        let req1 = s.state.requests.iter().find_map(|r| matches!(r.kind, HostRequestKind::LoadSelectionModel).then_some(r.id)).expect("initial load request");
        s.frame(1, 1).unwrap();

        let cancels_before = s.engine.backend().selection_cancels;
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 120.);
        s.frame(2, 2).unwrap();
        snap_footprint_reply(&mut s, 96, 96);
        s.frame(3, 3).unwrap();
        assert!(s.region_tools.snapping());

        s.complete_selection_model_load(req1, Some(std::sync::Arc::from(&b"not a network"[..]))).unwrap();
        assert!(s.region_tools.snapping());
        assert!(s.engine.backend().object_weights_loaded());

        s.engine.backend_mut().object_weights_failed = true;
        s.frame(4, 4).unwrap();
        assert!(!s.region_tools.snapping());
        assert!(!s.engine.backend().object_weights_loaded());
        assert_eq!(s.engine.backend().selection_cancels, cancels_before + 1);
        assert_eq!(
            s.state.notice.as_ref().unwrap().text,
            s.localization().text(MessageId::COMMANDS_SELECTION_SNAP_LOAD_FAILED).as_ref()
        );

        s.state.notice = None;
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 120.);
        s.frame(5, 5).unwrap();
        snap_footprint_reply(&mut s, 96, 96);
        s.frame(6, 6).unwrap();
        let req2 = s.state.requests.iter().find_map(|r| matches!(r.kind, HostRequestKind::LoadSelectionModel).then_some(r.id)).expect("next stroke retries after render-thread rejection");
        s.complete_selection_model_load(req2, Some(std::sync::Arc::from(&b"valid"[..]))).unwrap();
        assert!(s.engine.backend().object_weights_loaded());
        snap_reply(&mut s, 255);
        s.frame(7, 7).unwrap();
        assert!(s.engine.document().working.selection.is_some());
    }

    #[test]
    fn editing_a_vector_shape_changes_paint_selection_reading_content() {
        use layer_core::authored::vector::{Anchor, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Stroke, Style, Subpath, VectorObject};
        let shape = {
            let geometry = PathGeometry::new(vec![Subpath::new(&[Anchor::corner([10., 10.]), Anchor::corner([50., 80.])], false)]).unwrap();
            let paint = Paint::color(layer_core::color::RgbColor::BLACK);
            VectorObject::from_records(vec![Record::Path(PathItem::new(
                ItemId(1), std::sync::Arc::new(geometry), std::sync::Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(paint, 2.))])),
            ))])
        };
        let mut s = session(Platform::Gtk);
        let (layer, edit) = s.engine.document().create_vector_layer_edit("Shapes", shape, None, 0).unwrap();
        s.engine.apply_edit(edit).unwrap();
        let handle = s.engine.document().scene().vector_handle(layer).unwrap();

        invoke(&mut s, CommandId::SelectionBrush);
        invoke(&mut s, CommandId::SelectionSnap);
        s.frame(1, 1).unwrap();
        let before = s.engine.backend().object_reading_preparation.clone().unwrap();

        s.dispatch(UiAction::Layer { action: LayerAction::Clear { id: crate::session::occurrence_token(layer) } }).unwrap();
        assert_eq!(s.engine.document().scene().vector_handle(layer), Some(handle));
        s.frame(2, 2).unwrap();
        let after = s.engine.backend().object_reading_preparation.clone().unwrap();
        assert_ne!(before, after);
        assert!(!before.same_content(&after), "same-handle vector shape edit must invalidate Paint selection reading");
    }

    #[test]
    fn moving_a_parent_group_invalidates_editing_paint_selection_reading_for_an_image_object() {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::Layer { action: LayerAction::New { group: true, clipped: false } }).unwrap();
        let group = s.engine.document().working.occurrence.unwrap();
        let image = layer_core::authored::ImageObject::new(
            layer_core::color::source::rgba8_source([16, 16], |_, _| [200, 60, 40, 255]).into(),
        );
        let (photo, edit) = s.engine.document().create_object_layer_edit("Photo", image, Some(group), 0).unwrap();
        s.engine.apply_edit(edit).unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::Select { id: crate::session::occurrence_token(photo), mask: false } }).unwrap();

        invoke(&mut s, CommandId::SelectionBrush);
        invoke(&mut s, CommandId::SelectionSnap);
        invoke(&mut s, CommandId::SelectionEditing);
        s.frame(1, 1).unwrap();
        let before = s.engine.backend().object_reading_preparation.clone().unwrap();
        assert!(matches!(before, layer_render::RegionSource::Scene { scope: layer_core::SceneScope::RawObjects(id), .. } if id == photo));

        s.dispatch(UiAction::Layer { action: LayerAction::Select { id: crate::session::occurrence_token(group), mask: false } }).unwrap();
        let move_edit = s.engine.document().move_layers_edit(&[(group, [24, 0])]).unwrap();
        s.engine.apply_edit(move_edit).unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::Select { id: crate::session::occurrence_token(photo), mask: false } }).unwrap();
        s.frame(2, 2).unwrap();
        let after = s.engine.backend().object_reading_preparation.clone().unwrap();
        assert_ne!(before, after);
        assert!(!before.same_content(&after), "moving the parent group must invalidate Editing reading for an image object child");
    }
}
