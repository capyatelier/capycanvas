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

    fn look_for(req: &layer_render::LookRequest, inside: impl Fn([f32; 2]) -> bool) -> layer_render::Look {
        let valid = layer_render::small_shape(req.region[2], req.region[3], req.side / 4);
        let (vw, vh) = (valid[0] as usize, valid[1] as usize);
        let cw = req.region[2] as f32 / vw as f32;
        let ch = req.region[3] as f32 / vh as f32;
        let mut guesses = Vec::with_capacity(4 * vw * vh);
        for _ in 0..4 {
            for y in 0..vh {
                for x in 0..vw {
                    let pt = [req.region[0] as f32 + (x as f32 + 0.5) * cw, req.region[1] as f32 + (y as f32 + 0.5) * ch];
                    guesses.push(if inside(pt) { 6.0 } else { -6.0 });
                }
            }
        }
        let previous = req.previous.as_ref().map(|sel| {
            let mut prev = Vec::with_capacity(vw * vh);
            for y in 0..vh {
                for x in 0..vw {
                    let pt = Point { x: req.region[0] as f32 + (x as f32 + 0.5) * cw, y: req.region[1] as f32 + (y as f32 + 0.5) * ch };
                    prev.push(sel.coverage_at(pt));
                }
            }
            std::sync::Arc::from(prev)
        });
        layer_render::Look {
            id: req.id,
            region: req.region,
            side: req.side,
            valid,
            guesses: Some(std::sync::Arc::from(guesses)),
            ratings: [0.9; 4],
            previous,
        }
    }

    fn snap_paint_reply(s: &mut UiSession<Recorder>, mask_byte: u8, x0: u32, y0: u32) {
        let update = s.engine.backend().selection_updates.last().unwrap().clone();
        let extent = s.engine.document().composition().size;
        let stride = extent[0].div_ceil(4);
        let mut words = vec![0u32; (stride * extent[1]) as usize];
        let bounds = if mask_byte == 0 {
            [0; 4]
        } else {
            for y in y0..(y0 + 16).min(extent[1]) {
                for x in x0..(x0 + 16).min(extent[0]) {
                    words[(y * stride + x / 4) as usize] |= u32::from(mask_byte) << ((x % 4) * 8);
                }
            }
            [x0, y0, (x0 + 16).min(extent[0]), (y0 + 16).min(extent[1])]
        };
        s.engine.backend_mut().selection_reply = Some(layer_render::SelectionPaintResult {
            changed: mask_byte != 0,
            request_id: update.id,
            pixels: std::sync::Arc::new(layer_core::SelectionPixels::bytes(extent, bounds, words).unwrap()),
        });
    }

    fn answer_looks(s: &mut UiSession<Recorder>, inside: impl Fn([f32; 2]) -> bool, tick: &mut u64) -> usize {
        let mut answered = 0;
        let mut last_id = None;
        for _ in 0..24 {
            let Some(req) = s.engine.backend().look_wish.clone() else { break; };
            if last_id == Some(req.id) { break; }
            last_id = Some(req.id);
            let reply = look_for(&req, &inside);
            s.engine.backend_mut().look_replies.push_back(reply);
            answered += 1;
            *tick += 1;
            s.frame(*tick, *tick).unwrap();
        }
        answered
    }

    fn settle_snap_stroke(s: &mut UiSession<Recorder>, inside: impl Fn([f32; 2]) -> bool, mask_byte: u8, tick: &mut u64) {
        for _ in 0..24 {
            let _ = answer_looks(s, &inside, tick);
            if s.engine.backend().selection_updates.last().is_some_and(|u| u.finish) {
                break;
            }
            *tick += 1;
            s.frame(*tick, *tick).unwrap();
        }
        assert!(s.engine.backend().selection_updates.last().is_some_and(|u| u.finish), "snap stroke never finished");
        snap_paint_reply(s, mask_byte, 96, 96);
        for _ in 0..4 {
            *tick += 1;
            s.frame(*tick, *tick).unwrap();
        }
    }

    fn disc_at(cx: f32, cy: f32, r: f32) -> impl Fn([f32; 2]) -> bool {
        move |[x, y]| (x - cx).hypot(y - cy) < r
    }

    fn has_tool_extra(s: &UiSession<Recorder>, target: &str) -> bool {
        s.state.tool_extra.iter().any(|o| match o {
            ToolOption::Choice { id, .. } | ToolOption::Checklist { id, .. } => *id == target,
            _ => false,
        })
    }

    #[test]
    fn snap_live_area_arrives_while_painting_settles_on_lift_with_one_undo_and_skips_loop_fill_and_symmetry() {
        let mut s = session(Platform::Gtk);
        s.frame(0, 0).unwrap();
        assert!(s.engine.backend().look_wish.is_none());

        invoke(&mut s, CommandId::SelectionBrush);
        s.frame(1, 1).unwrap();
        assert!(s.engine.backend().look_wish.is_none());

        invoke(&mut s, CommandId::SelectionSnap);
        s.frame(2, 2).unwrap();
        assert!(s.selection_tools.options.brush.snap);
        assert!(s.engine.backend().look_wish.as_ref().is_some_and(|w| w.stroke == 0 && w.points.is_empty() && w.marks.is_empty()), "turning Snap on pre-reads whole page");

        s.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 40. }).unwrap();
        let before_undo = s.engine.undo_len();

        let pts = [(100., 100.), (140., 100.), (140., 140.), (100., 140.), (100., 100.)];
        for (idx, (x, y)) in pts[..4].iter().enumerate() {
            let phase = if idx == 0 { PenPhase::Down } else { PenPhase::Move };
            let mut e = event(&s, 1, phase, 0.8);
            e.surface_position = Point { x: *x, y: *y };
            s.pen(e);
        }
        let mut tick = 3;
        s.frame(tick, tick).unwrap();
        assert!(s.painted_selections.has_contact(), "pen is still down");
        let first_paint = s.engine.backend().selection_updates.last().unwrap().clone();
        assert_eq!(*first_paint.before, layer_core::Selection::empty());
        assert!(first_paint.enclosed.is_none());
        assert!(first_paint.area.is_none(), "before first look answer only painted footprint shows");
        assert!(!first_paint.finish);
        assert_eq!(first_paint.mode, layer_render::SelectionPaintMode::Add);
        assert!((first_paint.dabs[0].radii[0] - 16.0).abs() < 0.25);

        let req = s.engine.backend().look_wish.clone().expect("look asked while pen is down");
        assert_eq!(req.side, 640);
        assert!(req.previous.is_none());
        assert!(!req.points.is_empty());

        let subject = disc_at(120., 120., 60.);
        assert!(answer_looks(&mut s, &subject, &mut tick) >= 1);
        assert!(s.painted_selections.has_contact(), "live area arrived while pen is still down");
        let live_paint = s.engine.backend().selection_updates.last().unwrap().clone();
        assert!(!live_paint.finish);
        let live_area = live_paint.area.as_ref().expect("live area passed to SelectionPainter while pen is down");
        assert!(live_area.settle.is_none(), "live update must not settle before lift");
        assert!(live_area.cells.iter().any(|&v| v > 0.0), "live area selects inside subject");

        let mut up = event(&s, 1, PenPhase::Up, 0.8);
        up.surface_position = Point { x: pts[4].0, y: pts[4].1 };
        s.pen(up);
        tick += 1;
        s.frame(tick, tick).unwrap();
        settle_snap_stroke(&mut s, &subject, 255, &mut tick);

        let settle_paint = s.engine.backend().selection_updates.iter().rev().find(|u| u.finish).unwrap();
        assert!(settle_paint.enclosed.is_none(), "Snap skips loop fill");
        assert!(settle_paint.area.as_ref().is_some_and(|a| a.settle.is_some()), "final update carries settle");
        assert!(s.engine.document().working.selection.is_some());
        assert_eq!(s.engine.undo_len(), before_undo + 1);
        assert!(s.engine.backend().look_wish.is_some(), "last look stays retained after stroke finishes");

        let cleared_before = s.engine.backend().look_cleared;
        invoke(&mut s, CommandId::Brush);
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert!(s.engine.backend().look_wish.is_none());
        assert!(s.engine.backend().look_cleared > cleared_before, "leaving Snap clears kept look readings");

        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.document().working.selection.is_none());
        assert_eq!(s.engine.undo_len(), before_undo);
    }

    #[test]
    fn snap_orders_second_stroke_ignores_undo_late_answer_document_switch_and_renderer_replace() {
        let mut s = snapping_session();
        let subject = disc_at(120., 300., 50.);
        let mut tick = 2;

        let pre_reads = s.engine.backend().look_requests.len();
        lift_snap_stroke(&mut s, 100., tick);
        assert_eq!(s.engine.backend().look_requests.len(), pre_reads + 1);

        tick += 1;
        lift_snap_stroke(&mut s, 140., tick);
        assert_eq!(s.engine.backend().look_requests.len(), pre_reads + 1, "second stroke waits for first");

        settle_snap_stroke(&mut s, &subject, 255, &mut tick);
        let after_first = s.engine.document().working.selection.clone().expect("first selection");
        assert!(s.engine.backend().look_requests.len() >= pre_reads + 2, "second stroke starts after first commits");
        let second_req = s.engine.backend().look_requests.last().unwrap();
        assert!(second_req.previous.is_some());
        assert!(second_req.points.len() >= 2, "second stroke sees earlier stroke points");

        invoke(&mut s, CommandId::Undo);
        settle_snap_stroke(&mut s, &subject, 200, &mut tick);
        assert_eq!(s.engine.document().working.selection.as_ref(), Some(&after_first));

        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.document().working.selection.is_none());
        tick += 1;
        lift_snap_stroke(&mut s, 100., tick);
        invoke(&mut s, CommandId::Undo);
        settle_snap_stroke(&mut s, &subject, 220, &mut tick);
        assert!(s.engine.document().working.selection.is_none());

        tick += 1;
        lift_snap_stroke(&mut s, 100., tick);
        s.replace_renderer(Recorder::default()).unwrap();
        assert!(!s.region_tools.busy());
        assert!(!s.painted_selections.busy());

        tick += 1;
        lift_snap_stroke(&mut s, 100., tick);
        assert_eq!(s.engine.backend().look_requests.iter().filter(|r| r.stroke > 0).count(), 1);
        let new_doc = Document::new(
            layer_core::PortableId::random(),
            128,
            128,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        s.discard_closed_document(new_doc, crate::BeginSource::Clean, false);
        assert!(!s.region_tools.busy());
        assert!(!s.painted_selections.busy());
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
        let mut t = tick;
        settle_snap_stroke(s, disc_at(120., 300., 60.), value, &mut t);
    }

    #[test]
    fn snap_taking_off_a_part_and_correcting_over_a_spill() {
        let mut s = snapping_session();
        let mut tick = 2;
        let body = disc_at(200., 300., 60.);
        let spill = |p: [f32; 2]| body(p) || disc_at(280., 300., 40.)(p);

        pen_at(&mut s, 1, PenPhase::Down, [190., 300.]);
        pen_at(&mut s, 2, PenPhase::Move, [280., 300.]);
        pen_at(&mut s, 3, PenPhase::Up, [280., 300.]);
        tick += 1;
        s.frame(tick, tick).unwrap();
        settle_snap_stroke(&mut s, spill, 255, &mut tick);
        let first_sel = s.engine.document().working.selection.clone().expect("first selection with spill");

        invoke(&mut s, CommandId::SelectionSubtract);
        pen_at(&mut s, 4, PenPhase::Down, [280., 300.]);
        pen_at(&mut s, 5, PenPhase::Up, [285., 300.]);
        tick += 1;
        s.frame(tick, tick).unwrap();

        let paint = s.engine.backend().selection_updates.last().unwrap().clone();
        assert_eq!(paint.mode, layer_render::SelectionPaintMode::Subtract);
        assert_eq!(*paint.before, first_sel);
        let req = s.engine.backend().look_wish.clone().expect("correction asks look");
        assert!(req.previous.is_some());
        assert!(req.points.iter().any(|p| !p.adding && p.x > 270.), "correction sends subtract point");
        assert!(req.points.iter().filter(|p| p.adding).all(|p| p.x < 268.), "overpainted add points are dropped");
        assert!(req.marks.iter().any(|&[add, _]| add > 0.5), "earlier add marks remain away from spill");
        assert!(req.marks.iter().any(|&[_, sub]| sub > 0.5), "new subtract marks are sent");

        settle_snap_stroke(&mut s, body, 200, &mut tick);
        assert_eq!(s.engine.undo_len(), 2);
    }

    #[test]
    fn a_pinch_keeps_the_snap_stroke_before_it() {
        for landed in [true, false] {
            let mut s = snapping_session();
            edit_preference(&mut s, PreferenceId::FingerDrawing, PreferenceValue::Choice(1));
            lift_snap_stroke(&mut s, 100., 2);
            let mut tick = 4;
            let land = |s: &mut UiSession<Recorder>, tick: &mut u64| {
                settle_snap_stroke(s, disc_at(110., 300., 50.), 255, tick);
            };
            finger_sample(&mut s, 1, ContactPhase::Down, [400., 300.], 100);
            if landed { land(&mut s, &mut tick); }
            finger_sample(&mut s, 2, ContactPhase::Down, [550., 300.], 130);
            for step in 1..5 { finger_sample(&mut s, 2, ContactPhase::Move, [550. + 20. * step as f32, 300.], 130 + step * 10); }
            for (id, x) in [(1, 400.), (2, 630.)] { finger_sample(&mut s, id, ContactPhase::Up, [x, 300.], 190 + id); }
            finger_frames(&mut s, 200);
            if !landed { land(&mut s, &mut tick); }
            assert!(s.engine.document().working.selection.is_some(), "landed {landed}");
            assert_eq!(s.engine.undo_len(), 1, "landed {landed}");
        }
    }

    #[test]
    fn commands_after_a_lifted_snap_stroke_wait_for_it_or_leave_it_alone() {
        for settling in [false, true] {
            for command in [CommandId::SelectionSubtract, CommandId::SelectionSnap, CommandId::Undo, CommandId::Brush, CommandId::Deselect] {
                let case = format!("{command:?}, settling {settling}");
                let mut s = snapping_session();
                let mut tick = 2;
                lift_snap_stroke(&mut s, 100., tick);
                settle_snap_stroke(&mut s, disc_at(110., 300., 50.), 255, &mut tick);
                let first = s.engine.document().working.selection.clone().expect("first selection");
                let depth = s.engine.undo_len();

                tick += 1;
                lift_snap_stroke(&mut s, 140., tick);
                if settling {
                    answer_looks(&mut s, disc_at(150., 300., 50.), &mut tick);
                }
                invoke(&mut s, command);
                let brush = &s.selection_tools.options.brush;
                match command {
                    CommandId::SelectionSubtract => assert!(brush.subtract, "{case}: the next stroke's mode shows at once"),
                    CommandId::SelectionSnap => assert!(!brush.snap, "{case}: the switch shows at once"),
                    _ => {}
                }
                settle_snap_stroke(&mut s, disc_at(150., 300., 50.), 200, &mut tick);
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
        let mut tick = 2;
        lift_snap_stroke(&mut s, 100., tick);
        invoke(&mut s, CommandId::SelectionSnap);
        let painted = s.engine.backend().selection_updates.len();
        tick += 1;
        lift_snap_stroke(&mut s, 140., tick);
        assert_eq!(s.engine.backend().selection_updates.len(), painted, "it waits for the answer");
        settle_snap_stroke(&mut s, disc_at(110., 300., 50.), 255, &mut tick);
        let snapped = s.engine.document().working.selection.clone().expect("snapped selection");
        assert_eq!(*s.engine.backend().selection_updates.last().unwrap().before, snapped);
    }

    #[test]
    fn escape_cancels_during_stroke_and_withdraws_newest_lifted_stroke_keeping_earlier() {
        let mut s = snapping_session();
        let mut tick = 2;

        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Move, 120.);
        s.frame(tick, tick).unwrap();
        assert!(s.painted_selections.has_contact());
        assert!(s.engine.backend().look_wish.is_some());
        let cancels_before = s.engine.backend().selection_cancels;
        let clears_before = s.engine.backend().look_cleared;
        escape(&mut s);
        assert!(!s.painted_selections.busy());
        assert!(s.engine.backend().look_cleared > clears_before);
        assert!(s.engine.backend().look_wish.as_ref().is_none_or(|w| w.stroke == 0));
        assert_eq!(s.engine.backend().selection_cancels, cancels_before + 1);
        send(&mut s, PenPhase::Up, 120.);
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert!(s.engine.document().working.selection.is_none());

        tick += 1;
        lift_snap_stroke(&mut s, 100., tick);
        tick += 1;
        lift_snap_stroke(&mut s, 140., tick);
        escape(&mut s);
        assert!(s.painted_selections.busy(), "first lifted stroke stays");
        settle_snap_stroke(&mut s, disc_at(110., 300., 50.), 255, &mut tick);
        assert!(s.engine.document().working.selection.is_some());
        assert!(!s.painting_selection());

        let look_count = s.engine.backend().look_requests.len();
        let clears_before = s.engine.backend().look_cleared;
        tick += 1;
        lift_snap_stroke(&mut s, 180., tick);
        escape(&mut s);
        assert!(!s.painting_selection());
        assert!(s.engine.backend().look_cleared > clears_before);
        assert!(s.engine.backend().look_wish.as_ref().is_none_or(|w| w.stroke == 0));
        assert_eq!(s.engine.backend().look_requests.iter().skip(look_count).filter(|r| r.stroke > 0).count(), 1);
    }

    #[test]
    fn escape_withdraws_a_plain_stroke_that_waits_for_a_snapped_one() {
        let mut s = snapping_session();
        let mut tick = 2;
        lift_snap_stroke(&mut s, 100., tick);
        invoke(&mut s, CommandId::SelectionSnap);
        tick += 1;
        lift_snap_stroke(&mut s, 140., tick);
        escape(&mut s);
        settle_snap_stroke(&mut s, disc_at(110., 300., 50.), 255, &mut tick);
        assert!(s.engine.document().working.selection.is_some());
        assert!(!s.painting_selection(), "only the plain stroke is withdrawn");
    }

    #[test]
    fn escape_withdraws_a_stroke_that_waits_behind_a_setting() {
        let mut s = snapping_session();
        let mut tick = 2;
        lift_snap_stroke(&mut s, 100., tick);
        invoke(&mut s, CommandId::SelectionEditing);
        tick += 1;
        lift_snap_stroke(&mut s, 140., tick);
        escape(&mut s);
        assert!(s.painted_selections.has_snap());
        settle_snap_stroke(&mut s, disc_at(110., 300., 50.), 255, &mut tick);
        assert!(s.engine.document().working.selection.is_some());
        assert!(!s.painting_selection());
        assert!(s.command(CommandId::SelectionEditing).selected);
    }

    #[test]
    fn escape_leaves_the_undo_meant_for_an_earlier_stroke() {
        for undo_after in [false, true] {
            let mut s = snapping_session();
            let depth = s.engine.undo_len();
            let mut tick = 2;
            lift_snap_stroke(&mut s, 100., tick);
            invoke(&mut s, CommandId::Undo);
            tick += 1;
            lift_snap_stroke(&mut s, 140., tick);
            if undo_after { invoke(&mut s, CommandId::Undo); }
            escape(&mut s);
            assert!(s.painted_selections.has_snap());
            settle_snap_stroke(&mut s, disc_at(110., 300., 50.), 255, &mut tick);
            assert!(!s.painting_selection());
            assert!(s.engine.document().working.selection.is_none());
            assert_eq!(s.engine.undo_len(), depth);
            assert!(s.engine.can_redo());
        }
    }

    #[test]
    fn two_undos_take_back_two_strokes_even_when_the_first_left_nothing() {
        for refusal in ["look", "paint", "capture"] {
            let mut s = snapping_session();
            invoke(&mut s, CommandId::SelectAll);
            invoke(&mut s, CommandId::Deselect);
            let depth = s.engine.undo_len();
            let mut tick = 2;
            lift_snap_stroke(&mut s, 100., tick);
            tick += 1;
            lift_snap_stroke(&mut s, 140., tick);
            invoke(&mut s, CommandId::Undo);
            invoke(&mut s, CommandId::Undo);
            let req = s.engine.backend().look_wish.clone().expect("first stroke asks look");
            match refusal {
                "look" => {
                    s.engine.backend_mut().look_replies.push_back(layer_render::Look::refused(&req));
                    tick += 1;
                    s.frame(tick, tick).unwrap();
                }
                "paint" => {
                    s.engine.backend_mut().look_replies.push_back(look_for(&req, disc_at(110., 300., 50.)));
                    s.engine.backend_mut().selection_paint_refusal = true;
                    tick += 1;
                    s.frame(tick, tick).unwrap();
                }
                "capture" => {
                    s.engine.backend_mut().look_replies.push_back(look_for(&req, disc_at(110., 300., 50.)));
                    tick += 1;
                    s.frame(tick, tick).unwrap();
                    s.engine.backend_mut().selection_refusal = true;
                    tick += 1;
                    s.frame(tick, tick).unwrap();
                }
                _ => unreachable!(),
            }
            assert!(s.painted_selections.busy(), "{refusal}: second stroke must remain queued after first stroke refusal");
            settle_snap_stroke(&mut s, disc_at(150., 300., 50.), 255, &mut tick);
            assert!(s.engine.document().working.selection.is_none(), "{refusal}: Deselect must not be undone");
            assert_eq!(s.engine.undo_len(), depth, "{refusal}: undo depth must stay at Deselect");
        }
        for refusal in ["paint", "capture"] {
            let mut s = session(Platform::Gtk);
            invoke(&mut s, CommandId::SelectionBrush);
            send(&mut s, PenPhase::Down, 100.);
            send(&mut s, PenPhase::Up, 120.);
            send(&mut s, PenPhase::Down, 140.);
            send(&mut s, PenPhase::Up, 160.);
            if refusal == "paint" {
                s.engine.backend_mut().selection_paint_refusal = true;
                s.frame(1, 1).unwrap();
            } else {
                s.frame(1, 1).unwrap();
                s.engine.backend_mut().selection_refusal = true;
                s.frame(2, 2).unwrap();
            }
            s.frame(3, 3).unwrap();
            reply(&mut s, 0xff00_00ff);
            s.frame(4, 4).unwrap();
            assert!(s.engine.document().working.selection.is_some(), "{refusal}: plain second stroke must survive first stroke refusal");
            assert_eq!(s.engine.undo_len(), 1, "{refusal}: plain second stroke must commit one undo step");
        }
    }

    #[test]
    fn leaving_the_window_keeps_a_lifted_snap_stroke() {
        let mut s = snapping_session();
        let mut tick = 2;
        lift_snap_stroke(&mut s, 100., tick);
        s.input(UiInput::Blur).unwrap();
        settle_snap_stroke(&mut s, disc_at(110., 300., 50.), 255, &mut tick);
        assert!(s.engine.document().working.selection.is_some());
    }

    #[test]
    fn a_stroke_behind_waiting_commands_keeps_the_keys_it_was_drawn_with() {
        let mut s = snapping_session();
        lift_snap_stroke(&mut s, 100., 2);
        answer_snap_stroke(&mut s, 255, 3);
        lift_snap_stroke(&mut s, 140., 20);
        invoke(&mut s, CommandId::Undo);
        invoke(&mut s, CommandId::SelectionSnap);
        s.interaction.modifiers.alt = true;
        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Up, 120.);
        s.interaction.modifiers.alt = false;
        answer_snap_stroke(&mut s, 200, 21);
        s.frame(40, 40).unwrap();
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
    fn a_waiting_snap_stroke_asks_for_no_frames_and_holds_back_speculative_shaders() {
        let mut s = snapping_session();
        let mut tick = 1;
        let mut settle = |s: &mut UiSession<Recorder>| for _ in 0..4 { tick += 1; s.frame(tick, tick).unwrap(); };
        let answer = |s: &mut UiSession<Recorder>| {
            let wish = s.engine.backend().look_wish.clone().unwrap();
            s.engine.backend_mut().look_replies.push_back(look_for(&wish, disc_at(110., 300., 50.)));
            wish.id
        };
        let waits = |s: &UiSession<Recorder>, state: &str| {
            assert_eq!(s.frame_demand(), layer_render::FrameDemand::Wait, "{state}");
            assert_eq!(s.engine.backend().shader_idle.get(), (true, false), "{state}");
        };
        pen_at(&mut s, 1, PenPhase::Down, [100., 300.]);
        assert_eq!(s.frame_demand(), layer_render::FrameDemand::Work);
        settle(&mut s);
        waits(&s, "the first look is out");
        let mut answered = None;
        for _ in 0..8 {
            if answered == Some(s.engine.backend().look_wish.as_ref().unwrap().id) { break; }
            answered = Some(answer(&mut s));
            settle(&mut s);
            waits(&s, "the pen is held still");
        }
        s.engine.backend_mut().selection_wait = true;
        pen_at(&mut s, 2, PenPhase::Move, [130., 300.]);
        assert_eq!(s.frame_demand(), layer_render::FrameDemand::Work);
        settle(&mut s);
        waits(&s, "the renderer has the last change");
        s.engine.backend_mut().selection_wait = false;
        settle(&mut s);
        answer(&mut s);
        settle(&mut s);
        pen_at(&mut s, 3, PenPhase::Up, [130., 300.]);
        assert_eq!(s.frame_demand(), layer_render::FrameDemand::Work);
        settle(&mut s);
        for _ in 0..8 {
            waits(&s, "the pen is up");
            if s.engine.backend().selection_updates.last().unwrap().finish { break; }
            answer(&mut s);
            settle(&mut s);
        }
        snap_paint_reply(&mut s, 255, 96, 260);
        settle(&mut s);
        assert!(s.engine.document().working.selection.is_some());
        assert_eq!(s.frame_demand(), layer_render::FrameDemand::Wait);
        assert_eq!(s.engine.backend().shader_idle.get(), (true, true));
    }

    #[test]
    fn an_answer_that_arrives_with_the_renderers_reply_shows_under_a_pen_held_still() {
        let mut s = snapping_session();
        s.engine.backend_mut().selection_wait = true;
        pen_at(&mut s, 1, PenPhase::Down, [100., 300.]);
        for tick in 2..6 { s.frame(tick, tick).unwrap(); }
        let wish = s.engine.backend().look_wish.clone().unwrap();
        s.engine.backend_mut().look_replies.push_back(look_for(&wish, disc_at(110., 300., 50.)));
        s.engine.backend_mut().selection_wait = false;
        s.frame(6, 6).unwrap();
        for tick in 7..12 {
            if s.frame_demand() == layer_render::FrameDemand::Wait { break; }
            s.frame(tick, tick).unwrap();
        }
        assert!(s.engine.backend().selection_updates.last().unwrap().area.is_some());
    }

    #[test]
    fn refused_look_without_earlier_answer_ends_with_notice_and_after_earlier_answer_keeps_it() {
        let mut s = snapping_session();
        invoke(&mut s, CommandId::SelectAll);
        invoke(&mut s, CommandId::Deselect);
        let depth = s.engine.undo_len();
        let mut tick = 2;

        lift_snap_stroke(&mut s, 100., tick);
        let req = s.engine.backend().look_wish.clone().expect("first look");
        s.engine.backend_mut().look_replies.push_back(layer_render::Look::refused(&req));
        invoke(&mut s, CommandId::Undo);
        tick += 1;
        s.frame(tick, tick).unwrap();
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert!(s.engine.document().working.selection.is_none());
        assert_eq!(s.engine.undo_len(), depth, "deferred Undo was spent by refused stroke");
        assert_eq!(
            s.state.notice.as_ref().unwrap().text,
            s.localization().text(MessageId::DOCUMENTS_TOO_LARGE_MEMORY).as_ref()
        );

        s.state.notice = None;
        pen_at(&mut s, 1, PenPhase::Down, [120., 300.]);
        tick += 1;
        s.frame(tick, tick).unwrap();
        let req1 = s.engine.backend().look_wish.clone().expect("first look while pen down");
        s.engine.backend_mut().look_replies.push_back(look_for(&req1, disc_at(120., 300., 50.)));
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert!(s.engine.backend().selection_updates.last().unwrap().area.is_some());

        pen_at(&mut s, 2, PenPhase::Move, [160., 300.]);
        pen_at(&mut s, 3, PenPhase::Up, [160., 300.]);
        tick += 1;
        s.frame(tick, tick).unwrap();
        let req2 = s.engine.backend().look_wish.clone().expect("second look after move");
        assert_ne!(req2.id, req1.id);
        s.engine.backend_mut().look_replies.push_back(layer_render::Look::refused(&req2));
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert!(s.state.notice.is_none(), "refusal after an earlier answer keeps that answer without notice");
        let settle_update = s.engine.backend().selection_updates.last().unwrap().clone();
        assert!(settle_update.finish && settle_update.area.as_ref().is_some_and(|a| a.settle.is_some()));
        snap_paint_reply(&mut s, 255, 96, 260);
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert!(s.engine.document().working.selection.is_some());

        s.engine.backend_mut().selection_refusal = true;
        tick += 1;
        lift_snap_stroke(&mut s, 200., tick);
        settle_snap_stroke(&mut s, disc_at(210., 300., 50.), 255, &mut tick);
        assert_eq!(
            s.state.notice.as_ref().unwrap().text,
            s.localization().text(MessageId::DOCUMENTS_TOO_LARGE_MEMORY).as_ref()
        );
    }

    #[test]
    fn selection_or_sampled_layer_changing_under_a_snap_stroke_ends_it_cleanly() {
        let mut s = snapping_session();
        let mut tick = 2;
        lift_snap_stroke(&mut s, 100., tick);
        let req = s.engine.backend().look_wish.clone().expect("look in flight");

        let mut working = s.engine.document().working.clone();
        working.selection = Some(rectangle([10., 10., 40., 40.]));
        s.engine.apply_edit(layer_core::Edit::Working(working)).unwrap();
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert!(!s.painted_selections.busy(), "selection change under stroke ends it");
        assert!(s.engine.backend().look_wish.is_none());
        s.engine.backend_mut().look_replies.push_back(look_for(&req, disc_at(110., 300., 50.)));
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert_eq!(s.engine.document().working.selection, Some(rectangle([10., 10., 40., 40.])));

        invoke(&mut s, CommandId::Deselect);
        tick += 1;
        lift_snap_stroke(&mut s, 100., tick);
        let owner = s.engine.document().working.occurrence.unwrap();
        let move_edit = s.engine.document().move_layers_edit(&[(owner, [16, 0])]).unwrap();
        s.engine.apply_edit(move_edit).unwrap();
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert!(!s.painted_selections.busy(), "sampled layer change under stroke ends it");
        assert!(s.engine.document().working.selection.is_none());
    }

    #[test]
    fn snap_marks_survive_undo_and_redo_and_reset_on_clear_or_other_tool() {
        let mut s = snapping_session();
        let subject = disc_at(140., 300., 90.);
        let mut tick = 2;

        pen_at(&mut s, 1, PenPhase::Down, [100., 300.]);
        pen_at(&mut s, 2, PenPhase::Up, [120., 300.]);
        s.frame(tick, tick).unwrap();
        let req1 = s.engine.backend().look_wish.clone().unwrap();
        assert!(req1.points.iter().all(|p| p.x <= 130.));
        settle_snap_stroke(&mut s, &subject, 255, &mut tick);

        pen_at(&mut s, 3, PenPhase::Down, [140., 300.]);
        pen_at(&mut s, 4, PenPhase::Up, [160., 300.]);
        tick += 1;
        s.frame(tick, tick).unwrap();
        let req2 = s.engine.backend().look_wish.clone().unwrap();
        assert!(req2.points.iter().any(|p| p.x < 125.), "second stroke keeps first stroke's marks");
        assert!(req2.points.iter().any(|p| p.x > 135.));
        settle_snap_stroke(&mut s, &subject, 200, &mut tick);

        invoke(&mut s, CommandId::Undo);
        invoke(&mut s, CommandId::Redo);
        pen_at(&mut s, 5, PenPhase::Down, [180., 300.]);
        pen_at(&mut s, 6, PenPhase::Up, [200., 300.]);
        tick += 1;
        s.frame(tick, tick).unwrap();
        let req3 = s.engine.backend().look_wish.clone().unwrap();
        assert!(req3.points.iter().any(|p| p.x < 125.), "Redo brings back first stroke's marks");
        assert!(req3.points.iter().any(|p| (135.0..165.0).contains(&p.x)), "Redo brings back second stroke's marks");
        settle_snap_stroke(&mut s, &subject, 180, &mut tick);

        invoke(&mut s, CommandId::Undo);
        pen_at(&mut s, 7, PenPhase::Down, [180., 300.]);
        pen_at(&mut s, 8, PenPhase::Up, [200., 300.]);
        tick += 1;
        s.frame(tick, tick).unwrap();
        let req4 = s.engine.backend().look_wish.clone().unwrap();
        assert!(req4.points.iter().any(|p| p.x < 125.), "Undo restores prior version's marks");
        assert!(req4.points.iter().any(|p| (135.0..165.0).contains(&p.x)));
        settle_snap_stroke(&mut s, &subject, 170, &mut tick);

        invoke(&mut s, CommandId::SelectAll);
        pen_at(&mut s, 9, PenPhase::Down, [100., 300.]);
        pen_at(&mut s, 10, PenPhase::Up, [120., 300.]);
        tick += 1;
        s.frame(tick, tick).unwrap();
        let req5 = s.engine.backend().look_wish.clone().unwrap();
        assert!(req5.previous.is_some());
        assert!(req5.points.iter().all(|p| p.x < 130.), "SelectAll resets earlier marks");
        settle_snap_stroke(&mut s, &subject, 160, &mut tick);

        invoke(&mut s, CommandId::Deselect);
        pen_at(&mut s, 11, PenPhase::Down, [100., 300.]);
        pen_at(&mut s, 12, PenPhase::Up, [120., 300.]);
        tick += 1;
        s.frame(tick, tick).unwrap();
        let req6 = s.engine.backend().look_wish.clone().unwrap();
        assert!(req6.previous.is_none());
        assert!(req6.points.iter().all(|p| p.x < 130.), "Deselect resets earlier marks");
        settle_snap_stroke(&mut s, &subject, 150, &mut tick);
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
        let mut tick = 4;
        lift_snap_stroke(&mut s, 100., tick);
        let retry_req = s.state.requests.iter().find_map(|r| matches!(r.kind, HostRequestKind::LoadSelectionModel).then_some(r.id)).expect("stroke retries model load");
        assert_eq!(s.engine.backend().selection_cancels, cancels_before);
        assert!(s.painted_selections.snap_lifted());
        assert!(s.engine.backend().look_wish.is_none(), "no look asked before weights arrive");

        s.complete_selection_model_load(retry_req, None).unwrap();
        assert!(!s.painted_selections.busy());
        assert_eq!(s.engine.backend().selection_cancels, cancels_before + 1);
        assert_eq!(
            s.state.notice.as_ref().unwrap().text,
            s.localization().text(MessageId::COMMANDS_SELECTION_SNAP_LOAD_FAILED).as_ref()
        );

        s.state.notice = None;
        tick += 1;
        lift_snap_stroke(&mut s, 100., tick);
        let ok_req = s.state.requests.iter().find_map(|r| matches!(r.kind, HostRequestKind::LoadSelectionModel).then_some(r.id)).expect("next stroke tries again");
        assert!(s.engine.backend().look_wish.is_none(), "waits for late weights");
        s.complete_selection_model_load(ok_req, Some(std::sync::Arc::from(&b"weights"[..]))).unwrap();
        assert!(s.state.notice.is_none());
        assert_eq!(s.engine.backend().loaded_object_weights.len(), 1);
        assert!(s.engine.backend().object_weights_loaded());
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert!(s.engine.backend().look_wish.is_some(), "late weights let waiting stroke ask its look");
        settle_snap_stroke(&mut s, disc_at(110., 300., 50.), 255, &mut tick);
        assert!(s.engine.document().working.selection.is_some());
    }

    #[test]
    fn a_stroke_the_device_cannot_snap_ends_with_the_reason_and_the_next_one_selects_what_it_paints() {
        let mut s = snapping_session();
        let mut tick = 2;
        lift_snap_stroke(&mut s, 100., tick);
        let req = s.engine.backend().look_wish.clone().expect("look asked");

        s.engine.backend_mut().snap_unavailable = true;
        s.engine.backend_mut().look_replies.push_back(layer_render::Look::refused(&req));
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert!(!s.painting_selection() && s.canvas_idle(), "nothing keeps the app waiting");
        let reason = s.localization().text(MessageId::COMMANDS_SELECTION_SNAP_UNAVAILABLE).to_string();
        assert_eq!(s.state.notice.as_ref().unwrap().text, reason);
        assert_eq!(s.command_disabled_reason(CommandId::SelectionSnap), Some(reason));

        let requests = s.engine.backend().look_requests.len();
        tick += 1;
        lift_snap_stroke(&mut s, 140., tick);
        snap_paint_reply(&mut s, 255, 136, 96);
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert!(s.engine.document().working.selection.is_some());
        assert_eq!(s.engine.backend().look_requests.len(), requests);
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
        assert_eq!(s.brush_loading(), loading(Some(0.25)));

        s.engine.backend_mut().snap_loading = None;
        s.frame(3, 3).unwrap();
        assert_eq!(s.brush_loading(), loading(None), "notice stays while weights are still unloaded");
        s.complete_selection_model_load(load, Some(std::sync::Arc::from(&b"valid"[..]))).unwrap();
        s.engine.backend_mut().snap_loading = Some((1, 4));
        assert_eq!(s.brush_loading(), loading(Some(0.25)), "notice shows shader progress");
        s.engine.backend_mut().snap_loading = None;
        assert!(s.painted_selections.snap_lifted());
        assert_eq!(s.brush_loading(), None, "a loaded Snap works without the notice");

        s.engine.backend_mut().snap_loading = Some((2, 4));
        invoke(&mut s, CommandId::Brush);
        assert_eq!(s.brush_loading(), loading(Some(0.5)), "the next tool waits for the stroke");
        escape(&mut s);
        assert_eq!(s.brush_loading(), None);
    }

    #[test]
    fn ordinary_brush_strokes_never_ask_for_a_look_and_switching_away_clears_it() {
        let mut s = snapping_session();
        let mut tick = 2;
        lift_snap_stroke(&mut s, 100., tick);
        settle_snap_stroke(&mut s, disc_at(110., 300., 50.), 255, &mut tick);
        assert!(s.engine.backend().look_wish.is_some());

        invoke(&mut s, CommandId::Brush);
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert!(s.engine.backend().look_wish.is_none());

        for stroke in 0..3u64 {
            let x = 60. + stroke as f32 * 24.;
            send(&mut s, PenPhase::Down, x);
            send(&mut s, PenPhase::Move, x + 10.);
            send(&mut s, PenPhase::Up, x + 16.);
            tick += 1;
            s.frame(tick, tick).unwrap();
            assert!(
                s.engine.backend().look_wish.is_none(),
                "ordinary brush stroke {stroke} must not ask for a look"
            );
        }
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
        let mut tick = 2;
        lift_snap_stroke(&mut s, 100., tick);
        assert!(s.painted_selections.snap_lifted());

        s.complete_selection_model_load(req1, Some(std::sync::Arc::from(&b"not a network"[..]))).unwrap();
        assert!(s.painted_selections.snap_lifted());
        assert!(s.engine.backend().object_weights_loaded());

        s.engine.backend_mut().object_weights_failed = true;
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert!(!s.painted_selections.busy());
        assert!(!s.engine.backend().object_weights_loaded());
        assert_eq!(s.engine.backend().selection_cancels, cancels_before + 1);
        assert_eq!(
            s.state.notice.as_ref().unwrap().text,
            s.localization().text(MessageId::COMMANDS_SELECTION_SNAP_LOAD_FAILED).as_ref()
        );

        s.state.notice = None;
        tick += 1;
        lift_snap_stroke(&mut s, 100., tick);
        let req2 = s.state.requests.iter().find_map(|r| matches!(r.kind, HostRequestKind::LoadSelectionModel).then_some(r.id)).expect("next stroke retries after render-thread rejection");
        s.complete_selection_model_load(req2, Some(std::sync::Arc::from(&b"valid"[..]))).unwrap();
        assert!(s.engine.backend().object_weights_loaded());
        tick += 1;
        s.frame(tick, tick).unwrap();
        settle_snap_stroke(&mut s, disc_at(110., 300., 50.), 255, &mut tick);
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
        let before = s.snap_reading_source().unwrap();

        s.dispatch(UiAction::Layer { action: LayerAction::Clear { id: crate::session::occurrence_token(layer) } }).unwrap();
        assert_eq!(s.engine.document().scene().vector_handle(layer), Some(handle));
        s.frame(2, 2).unwrap();
        let after = s.snap_reading_source().unwrap();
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
        let before = s.snap_reading_source().unwrap();
        assert!(matches!(before, layer_render::RegionSource::Scene { scope: layer_core::SceneScope::RawObjects(id), .. } if id == photo));

        s.dispatch(UiAction::Layer { action: LayerAction::Select { id: crate::session::occurrence_token(group), mask: false } }).unwrap();
        let move_edit = s.engine.document().move_layers_edit(&[(group, [24, 0])]).unwrap();
        s.engine.apply_edit(move_edit).unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::Select { id: crate::session::occurrence_token(photo), mask: false } }).unwrap();
        s.frame(2, 2).unwrap();
        let after = s.snap_reading_source().unwrap();
        assert_ne!(before, after);
        assert!(!before.same_content(&after), "moving the parent group must invalidate Editing reading for an image object child");
    }

    fn large_snapping_session() -> UiSession<Recorder> {
        let mut s = snapping_session();
        let doc = layer_core::Document::new(
            layer_core::authored::PortableId::random(),
            1600,
            1200,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        s.discard_closed_document(doc, crate::BeginSource::Clean, false);
        s.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 48. }).unwrap();
        s.frame(1, 1).unwrap();
        s
    }

    fn pen_doc(s: &mut UiSession<Recorder>, phase: PenPhase, x: f32, y: f32) {
        let mut e = event(s, 1, phase, 0.8);
        let [sx, sy] = s.state.camera.document_to_surface64([f64::from(x), f64::from(y)]);
        e.surface_position = Point { x: sx as f32, y: sy as f32 };
        s.pen(e);
    }

    #[test]
    fn snap_large_subject_asks_once_at_768_after_lift_and_commits_one_undo_step() {
        let mut s = large_snapping_session();
        let large = disc_at(800., 600., 360.);
        let undo_before = s.engine.undo_len();
        let mut tick = 2;

        pen_doc(&mut s, PenPhase::Down, 760., 600.);
        pen_doc(&mut s, PenPhase::Move, 840., 600.);
        s.frame(tick, tick).unwrap();

        let mut down_sides = Vec::new();
        for _ in 0..16 {
            let Some(req) = s.engine.backend().look_wish.clone() else { break; };
            if down_sides.last().is_some_and(|&(id, _)| id == req.id) { break; }
            assert!(req.side < 768, "768 look must not run before pen lifts, got side={}", req.side);
            down_sides.push((req.id, req.side));
            s.engine.backend_mut().look_replies.push_back(look_for(&req, &large));
            tick += 1;
            s.frame(tick, tick).unwrap();
        }
        assert!(down_sides.iter().any(|&(_, side)| side == 640));
        assert!(s.engine.backend().selection_updates.last().and_then(|u| u.area.as_ref()).is_some_and(|a| a.side == 640 && a.settle.is_none()));
        assert_eq!(s.engine.undo_len(), undo_before);

        let updates_before_lift = s.engine.backend().selection_updates.len();
        pen_doc(&mut s, PenPhase::Up, 840., 600.);
        tick += 1;
        s.frame(tick, tick).unwrap();

        let last_req = loop {
            let req = s.engine.backend().look_wish.clone().expect("look asked after lift");
            if req.side > 640 { break req; }
            assert!(!s.engine.backend().selection_updates.last().unwrap().finish);
            s.engine.backend_mut().look_replies.push_back(look_for(&req, &large));
            tick += 1;
            s.frame(tick, tick).unwrap();
        };
        assert!(last_req.side > 640 && last_req.side <= 768 && last_req.side.is_multiple_of(16));
        let [lw4, lh4] = layer_render::look_cells(last_req.region[2], last_req.region[3], last_req.side);
        assert_eq!(last_req.marks.len(), (lw4 * lh4) as usize);
        assert!(s.painted_selections.snap_lifted());
        assert!(
            s.engine.backend().selection_updates[updates_before_lift..].iter().all(|u| !u.finish && u.area.is_some()),
            "live area stays visible without finishing or flickering during last look"
        );

        s.engine.backend_mut().look_replies.push_back(look_for(&last_req, &large));
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert_eq!(s.engine.backend().look_wish.as_ref().map(|r| r.id), Some(last_req.id), "no second last look asked");
        let final_update = s.engine.backend().selection_updates.last().unwrap().clone();
        assert!(final_update.finish);
        let final_area = final_update.area.as_ref().expect("final settle area");
        assert_eq!((final_area.region, final_area.side), (last_req.region, last_req.side));
        assert_eq!(final_area.cells.len(), final_area.grid()[0] as usize * final_area.grid()[1] as usize);
        assert_eq!(final_area.settle.as_ref().unwrap().marks.len(), final_area.cells.len());

        snap_paint_reply(&mut s, 255, 600, 500);
        for _ in 0..4 {
            tick += 1;
            s.frame(tick, tick).unwrap();
        }
        assert!(!s.painted_selections.busy());
        assert_eq!(s.engine.undo_len(), undo_before + 1);
    }

    #[test]
    fn snap_second_stroke_or_waiting_command_skips_last_look_and_commits_with_shown_answer() {
        let mut s = large_snapping_session();
        let large = disc_at(800., 600., 360.);
        let mut tick = 2;

        pen_doc(&mut s, PenPhase::Down, 760., 600.);
        pen_doc(&mut s, PenPhase::Up, 840., 600.);
        tick += 1;
        s.frame(tick, tick).unwrap();
        let req_last = loop {
            let req = s.engine.backend().look_wish.clone().expect("look asked");
            if req.side > 640 { break req; }
            s.engine.backend_mut().look_replies.push_back(look_for(&req, &large));
            tick += 1;
            s.frame(tick, tick).unwrap();
        };
        assert!(!s.engine.backend().selection_updates.last().unwrap().finish);
        assert_eq!(s.frame_demand(), layer_render::FrameDemand::Wait);

        pen_doc(&mut s, PenPhase::Down, 300., 300.);
        pen_doc(&mut s, PenPhase::Up, 320., 300.);
        assert_eq!(s.frame_demand(), layer_render::FrameDemand::Work);
        tick += 1;
        s.frame(tick, tick).unwrap();
        let first_finish = s.engine.backend().selection_updates.last().unwrap().clone();
        assert!(first_finish.finish, "first stroke settles immediately when second stroke queues");
        assert_eq!(first_finish.area.as_ref().unwrap().side, 640, "commits with shown 640 answer");
        snap_paint_reply(&mut s, 255, 600, 500);
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert_eq!(s.engine.undo_len(), 1);

        let second_req = s.engine.backend().look_wish.clone().expect("second stroke asks its own look");
        assert_ne!(second_req.id, req_last.id);
        s.engine.backend_mut().look_replies.push_back(look_for(&req_last, &large));
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert_eq!(s.engine.backend().look_wish.as_ref().map(|r| r.id), Some(second_req.id), "stale skipped last reply must not reach second stroke");

        settle_snap_stroke(&mut s, disc_at(310., 300., 40.), 255, &mut tick);
        assert_eq!(s.engine.undo_len(), 2);

        pen_doc(&mut s, PenPhase::Down, 760., 600.);
        pen_doc(&mut s, PenPhase::Up, 840., 600.);
        tick += 1;
        s.frame(tick, tick).unwrap();
        loop {
            let req = s.engine.backend().look_wish.clone().expect("look asked");
            if req.side > 640 { break; }
            s.engine.backend_mut().look_replies.push_back(look_for(&req, &large));
            tick += 1;
            s.frame(tick, tick).unwrap();
        }
        let shown_side = s.engine.backend().selection_updates.last().unwrap().area.as_ref().unwrap().side;
        assert_eq!(shown_side, 384);
        invoke(&mut s, CommandId::Lasso);
        assert_eq!(s.frame_demand(), layer_render::FrameDemand::Work);
        tick += 1;
        s.frame(tick, tick).unwrap();
        let cmd_finish = s.engine.backend().selection_updates.last().unwrap().clone();
        assert!(cmd_finish.finish && cmd_finish.area.as_ref().unwrap().side == shown_side, "waiting tool change skips last look");
        snap_paint_reply(&mut s, 255, 600, 500);
        for _ in 0..4 {
            tick += 1;
            s.frame(tick, tick).unwrap();
        }
        assert_eq!(s.engine.undo_len(), 3);
        assert_eq!(s.layer_interaction.tool.selection_tool(), Some(SelectionTool::Lasso));
    }

    #[test]
    fn snap_waiting_second_stroke_drops_last_look_in_either_delivery_order() {
        let sample_area = |area: &layer_render::PaintArea, x: f32, y: f32| -> f32 {
            let [gw, gh] = area.grid();
            let cw = area.region[2] as f32 / gw as f32;
            let ch = area.region[3] as f32 / gh as f32;
            let cx = ((x - area.region[0] as f32) / cw).floor() as usize;
            let cy = ((y - area.region[1] as f32) / ch).floor() as usize;
            area.cells[cy * gw as usize + cx]
        };
        let capture_area = |s: &mut UiSession<Recorder>, area: &layer_render::PaintArea| {
            let update = s.engine.backend().selection_updates.last().unwrap().clone();
            let extent = s.engine.document().composition().size;
            let stride = extent[0].div_ceil(4);
            let mut words = vec![0u32; (stride * extent[1]) as usize];
            let [gw, gh] = area.grid();
            let cw = area.region[2] as f32 / gw as f32;
            let ch = area.region[3] as f32 / gh as f32;
            for py in area.region[1]..(area.region[1] + area.region[3]).min(extent[1]) {
                let cy = (((py as f32 + 0.5 - area.region[1] as f32) / ch).floor() as usize).min(gh as usize - 1);
                for px in area.region[0]..(area.region[0] + area.region[2]).min(extent[0]) {
                    let cx = (((px as f32 + 0.5 - area.region[0] as f32) / cw).floor() as usize).min(gw as usize - 1);
                    if area.cells[cy * gw as usize + cx] > 0.0 {
                        words[(py * stride + px / 4) as usize] |= 255u32 << ((px % 4) * 8);
                    }
                }
            }
            s.engine.backend_mut().selection_reply = Some(layer_render::SelectionPaintResult {
                changed: true,
                request_id: update.id,
                pixels: std::sync::Arc::new(layer_core::SelectionPixels::bytes(extent, [0, 0, extent[0], extent[1]], words).unwrap()),
            });
        };
        let run = |reply_before_poll: bool| {
            let mut s = large_snapping_session();
            let large = disc_at(800., 600., 360.);
            let smaller = disc_at(800., 600., 280.);
            let mut tick = 2;

            pen_doc(&mut s, PenPhase::Down, 760., 600.);
            pen_doc(&mut s, PenPhase::Up, 840., 600.);
            tick += 1;
            s.frame(tick, tick).unwrap();
            let req_last = loop {
                let req = s.engine.backend().look_wish.clone().expect("look asked");
                if req.side > 640 { break req; }
                s.engine.backend_mut().look_replies.push_back(look_for(&req, &large));
                tick += 1;
                s.frame(tick, tick).unwrap();
            };

            pen_doc(&mut s, PenPhase::Down, 300., 300.);
            pen_doc(&mut s, PenPhase::Up, 320., 300.);
            if reply_before_poll {
                s.engine.backend_mut().look_replies.push_back(look_for(&req_last, &smaller));
            }
            tick += 1;
            s.frame(tick, tick).unwrap();
            let first_finish = s.engine.backend().selection_updates.last().unwrap().clone();
            assert!(first_finish.finish, "reply_before_poll={reply_before_poll}");
            let area = first_finish.area.as_ref().unwrap().clone();
            assert!(sample_area(&area, 1120., 600.) > 0.0, "reply_before_poll={reply_before_poll}: detail reply must not shrink A from r=360 to r=280");
            capture_area(&mut s, &area);
            if !reply_before_poll {
                s.engine.backend_mut().look_replies.push_back(look_for(&req_last, &smaller));
            }
            tick += 1;
            s.frame(tick, tick).unwrap();

            settle_snap_stroke(&mut s, disc_at(310., 300., 40.), 255, &mut tick);
            assert_eq!(s.engine.undo_len(), 2);
            invoke(&mut s, CommandId::Undo);
            let restored = s.engine.document().working.selection.as_ref().unwrap();
            assert!(restored.coverage_at(Point { x: 1120., y: 600. }) > 0.5, "reply_before_poll={reply_before_poll}");
            (area.region, area.side, area.cells.clone(), area.settle.as_ref().map(|s| (s.marks.clone(), s.antialias)))
        };
        assert_eq!(run(true), run(false));
    }

    #[test]
    fn snap_first_refusal_with_queued_move_and_lift_asks_again_instead_of_abandoning() {
        let mut s = large_snapping_session();
        let mut tick = 2;
        pen_doc(&mut s, PenPhase::Down, 500., 500.);
        s.frame(tick, tick).unwrap();
        let first = s.engine.backend().look_wish.clone().expect("first page look");

        pen_doc(&mut s, PenPhase::Move, 900., 500.);
        pen_doc(&mut s, PenPhase::Up, 900., 500.);
        s.engine.backend_mut().look_replies.push_back(layer_render::Look::refused(&first));
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert!(s.state.notice.is_none(), "queued Move+Up with first refusal must not abandon with notice");
        assert!(s.painted_selections.busy(), "stroke must stay active to re-ask");
        let second = s.engine.backend().look_wish.clone().expect("fresh look must be asked");
        assert_ne!(second.id, first.id, "must request a new look after queued Move+Up");

        settle_snap_stroke(&mut s, disc_at(700., 500., 240.), 255, &mut tick);
        assert!(!s.painted_selections.busy());
        assert!(s.state.notice.is_none());
        assert_eq!(s.engine.undo_len(), 1);
    }

    #[test]
    fn snap_pre_reads_whole_page_once_when_ready_refreshes_on_picture_change_and_skips_while_stroke_is_down() {
        let mut s = session(Platform::Gtk);
        s.engine.backend_mut().object_weights_loaded = Some(false);
        invoke(&mut s, CommandId::SelectionBrush);
        invoke(&mut s, CommandId::SelectionSnap);
        s.frame(1, 1).unwrap();
        assert!(s.engine.backend().look_requests.is_empty(), "must not pre-read before weights are loaded");

        let load_id = s.state.requests.iter().find_map(|r| matches!(r.kind, HostRequestKind::LoadSelectionModel).then_some(r.id)).expect("model load requested");
        s.complete_selection_model_load(load_id, Some(std::sync::Arc::from(&b"weights"[..]))).unwrap();
        assert_eq!(s.engine.backend().look_requests.len(), 1, "turning Snap on with loaded network sends one pre-read");
        let first = s.engine.backend().look_requests[0].clone();
        assert_eq!((first.stroke, first.region, first.side), (0, [0, 0, 1000, 1000], 640));
        assert!(first.points.is_empty() && first.marks.is_empty() && first.previous.is_none());

        s.engine.backend_mut().look_replies.push_back(look_for(&first, disc_at(500., 500., 100.)));
        for tick in 2..=4 {
            s.frame(tick, tick).unwrap();
        }
        assert!(s.engine.backend().look_replies.is_empty(), "pre-read reply with no gesture is drained and ignored");
        assert!(s.engine.document().working.selection.is_none());
        assert_eq!(s.engine.backend().look_requests.len(), 1, "following frames must not resend pre-read");

        let owner = s.engine.document().working.occurrence.unwrap();
        let move_edit = s.engine.document().move_layers_edit(&[(owner, [16, 0])]).unwrap();
        s.engine.apply_edit(move_edit).unwrap();
        s.prepare_region_tools();
        assert_eq!(s.engine.backend().look_requests.len(), 2, "picture change must trigger one new pre-read");
        let second = s.engine.backend().look_requests[1].clone();
        assert_eq!((second.stroke, second.region, second.side), (0, [0, 0, 1000, 1000], 640));
        assert!(second.points.is_empty() && second.marks.is_empty() && second.id != first.id);
        s.frame(5, 5).unwrap();
        assert_eq!(s.engine.backend().look_requests.len(), 2);

        send(&mut s, PenPhase::Down, 100.);
        send(&mut s, PenPhase::Move, 120.);
        s.frame(6, 6).unwrap();
        let while_down = s.engine.backend().look_requests.len();
        let stroke_first = s.engine.backend().look_requests.last().expect("first stroke look");
        assert!(stroke_first.stroke > 0 && !stroke_first.points.is_empty());
        assert_eq!((stroke_first.region, stroke_first.side), (second.region, second.side));
        s.prepare_region_tools();
        s.frame(7, 7).unwrap();
        assert_eq!(s.engine.backend().look_requests.len(), while_down, "must not send pre-read while a stroke is down");

        let mut moving = session(Platform::Gtk);
        moving.state.camera.zoom_to(2.0).unwrap();
        let _ = moving.quick_pinch_from(moving.state.camera.clone(), false, 10);
        assert!(moving.animating_view());
        invoke(&mut moving, CommandId::SelectionBrush);
        invoke(&mut moving, CommandId::SelectionSnap);
        moving.frame(1, 1).unwrap();
        assert!(moving.engine.backend().look_requests.is_empty(), "must not pre-read while view is moving");
    }

    #[test]
    fn snap_idle_read_ahead_prepares_committed_selection_once_and_skips_while_down() {
        let mut s = snapping_session();
        let mut tick = 2;
        let cleared_before = s.engine.backend().look_cleared;

        lift_snap_stroke(&mut s, 100., tick);
        settle_snap_stroke(&mut s, disc_at(110., 300., 50.), 255, &mut tick);
        assert_eq!(s.engine.backend().look_cleared, cleared_before, "committing a selection must keep the picture reading");
        let after_commit = s.engine.backend().look_requests.len();
        let idle_first = s.engine.backend().look_requests.last().expect("idle selection read-ahead").clone();
        assert_eq!((idle_first.stroke, idle_first.region, idle_first.side), (0, [0, 0, 1000, 1000], 640));
        assert!(idle_first.points.is_empty() && idle_first.marks.is_empty());
        let idle_stamp = idle_first.previous.as_ref().expect("idle read-ahead must carry committed selection").content_version().identity();

        for _ in 0..4 {
            tick += 1;
            s.prepare_region_tools();
            s.frame(tick, tick).unwrap();
        }
        assert_eq!(s.engine.backend().look_requests.len(), after_commit, "idle moment must not re-ask for the same selection");

        send(&mut s, PenPhase::Down, 140.);
        send(&mut s, PenPhase::Move, 160.);
        tick += 1;
        s.frame(tick, tick).unwrap();
        let while_down = s.engine.backend().look_requests.len();
        let q1 = s.engine.backend().look_requests.last().expect("first correction look").clone();
        assert!(q1.stroke > 0 && !q1.points.is_empty());
        let q1_stamp = q1.previous.as_ref().expect("correction look carries previous selection").content_version().identity();
        assert_eq!(idle_stamp, q1_stamp, "first correction question must carry the same selection version prepared while idle");
        s.prepare_region_tools();
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert_eq!(s.engine.backend().look_requests.len(), while_down, "must not send idle read-ahead while a stroke is down");

        send(&mut s, PenPhase::Up, 160.);
        tick += 1;
        s.frame(tick, tick).unwrap();
        settle_snap_stroke(&mut s, disc_at(150., 300., 50.), 200, &mut tick);
        assert_eq!(s.engine.backend().look_cleared, cleared_before, "second committed selection must keep the picture reading");
        let after_second = s.engine.backend().look_requests.len();
        let idle_second = s.engine.backend().look_requests.last().expect("idle read-ahead for second selection").clone();
        assert_eq!((idle_second.stroke, idle_second.region, idle_second.side), (0, [0, 0, 1000, 1000], 640));
        assert!(idle_second.points.is_empty() && idle_second.marks.is_empty());
        let idle_stamp2 = idle_second.previous.as_ref().expect("second idle read-ahead must carry new selection").content_version().identity();
        assert_ne!(idle_stamp, idle_stamp2, "new selection must have a new content version");
        for _ in 0..4 {
            tick += 1;
            s.prepare_region_tools();
            s.frame(tick, tick).unwrap();
        }
        assert_eq!(s.engine.backend().look_requests.len(), after_second, "must not ask again for the second selection");
    }

    #[test]
    fn snap_memory_refusal_on_last_look_commits_with_shown_answer_and_no_notice() {
        let mut s = large_snapping_session();
        let large = disc_at(800., 600., 360.);
        let mut tick = 2;

        pen_doc(&mut s, PenPhase::Down, 760., 600.);
        pen_doc(&mut s, PenPhase::Up, 840., 600.);
        tick += 1;
        s.frame(tick, tick).unwrap();
        let req_last = loop {
            let req = s.engine.backend().look_wish.clone().expect("look asked");
            if req.side > 640 { break req; }
            s.engine.backend_mut().look_replies.push_back(look_for(&req, &large));
            tick += 1;
            s.frame(tick, tick).unwrap();
        };

        s.engine.backend_mut().look_replies.push_back(layer_render::Look::refused(&req_last));
        tick += 1;
        s.frame(tick, tick).unwrap();
        assert!(s.state.notice.is_none(), "refusal on last look must raise no notice");
        assert_eq!(s.engine.backend().look_wish.as_ref().map(|r| r.id), Some(req_last.id), "must not ask a second time");
        let final_update = s.engine.backend().selection_updates.last().unwrap().clone();
        assert!(final_update.finish);
        assert_eq!(final_update.area.as_ref().unwrap().side, 640);

        snap_paint_reply(&mut s, 255, 600, 500);
        for _ in 0..4 {
            tick += 1;
            s.frame(tick, tick).unwrap();
        }
        assert!(!s.painted_selections.busy());
        assert!(s.state.notice.is_none());
        assert_eq!(s.engine.undo_len(), 1);
    }

    #[test]
    fn snap_outside_tap_makes_no_edit_and_exiting_reentering_stroke_clips_cleanly() {
        let mut s = snapping_session();
        invoke(&mut s, CommandId::SelectAll);
        invoke(&mut s, CommandId::Deselect);
        let depth = s.engine.undo_len();
        s.engine.backend_mut().selection_updates.clear();
        s.engine.backend_mut().look_wish = None;

        pen_doc(&mut s, PenPhase::Down, -100., 200.);
        pen_doc(&mut s, PenPhase::Up, -100., 200.);
        invoke(&mut s, CommandId::Undo);
        s.frame(2, 2).unwrap();
        s.frame(3, 3).unwrap();
        assert!(s.engine.backend().look_wish.is_none(), "wholly outside tap must not ask look");
        assert!(s.engine.backend().selection_updates.is_empty(), "wholly outside tap must not paint selection");
        assert!(!s.painted_selections.busy());
        assert!(s.engine.document().working.selection.is_none(), "Deselect must not be undone");
        assert_eq!(s.engine.undo_len(), depth);

        let mut tick = 4;
        pen_doc(&mut s, PenPhase::Down, -100., 200.);
        s.frame(tick, tick).unwrap();
        assert!(s.engine.backend().look_wish.is_none(), "pen down outside page must not ask look yet");
        pen_doc(&mut s, PenPhase::Move, 40., 200.);
        pen_doc(&mut s, PenPhase::Up, 40., 200.);
        tick += 1;
        s.frame(tick, tick).unwrap();
        let entered = s.engine.backend().look_wish.clone().expect("entering page asks look");
        assert!(entered.points.iter().any(|p| p.x > 0. && p.x < 40. && (p.y - 200.).abs() < 2.));
        settle_snap_stroke(&mut s, disc_at(30., 200., 35.), 255, &mut tick);
        assert!(s.engine.document().working.selection.is_some());

        invoke(&mut s, CommandId::Deselect);
        s.engine.backend_mut().look_wish = None;
        tick += 1;
        pen_doc(&mut s, PenPhase::Down, 40., 200.);
        pen_doc(&mut s, PenPhase::Move, -120., 200.);
        pen_doc(&mut s, PenPhase::Move, -120., 320.);
        pen_doc(&mut s, PenPhase::Move, 40., 320.);
        pen_doc(&mut s, PenPhase::Up, 40., 320.);
        s.frame(tick, tick).unwrap();
        let req = s.engine.backend().look_wish.clone().expect("exiting/reentering stroke asks look");
        let [rx, ry, rw, rh] = req.region;
        let [gw, gh] = layer_render::small_shape(rw, rh, req.side / 4);
        let [w4, _] = layer_render::look_cells(rw, rh, req.side).map(|n| n as usize);
        let mark_at = |x: f32, y: f32| {
            let cx = (((x - rx as f32) / (rw as f32 / gw as f32)).floor() as usize).min(gw as usize - 1);
            let cy = (((y - ry as f32) / (rh as f32 / gh as f32)).floor() as usize).min(gh as usize - 1);
            req.marks[cy * w4 + cx][0]
        };
        assert!(mark_at(20., 200.) > 0.5, "first on-page crossing must be marked");
        assert!(mark_at(20., 320.) > 0.5, "second on-page crossing must be marked");
        assert_eq!(mark_at(1., 260.), 0.0, "off-page segment must not mark the left border");
        assert!(req.points.iter().any(|p| (p.y - 200.).abs() < 2.), "points={:?}", req.points);
        assert!(req.points.iter().any(|p| (p.y - 320.).abs() < 2.), "points={:?}", req.points);
        assert!(req.points.iter().all(|p| !(p.x < 1. && (220.0..300.0).contains(&p.y))), "no border prompts between crossings: {:?}", req.points);
    }

    #[test]
    fn snap_marks_share_immutable_strokes_and_cap_retained_bytes() {
        let mut s = snapping_session();
        let subject = disc_at(140., 300., 90.);
        let mut tick = 2;

        pen_at(&mut s, 1, PenPhase::Down, [100., 300.]);
        pen_at(&mut s, 2, PenPhase::Up, [120., 300.]);
        s.frame(tick, tick).unwrap();
        settle_snap_stroke(&mut s, &subject, 255, &mut tick);
        let v1 = s.engine.document().working.selection.as_ref().unwrap().content_version();
        let s1 = s.painted_selections.marks_for(v1).unwrap();
        assert_eq!(s1.len(), 1);

        pen_at(&mut s, 3, PenPhase::Down, [140., 300.]);
        pen_at(&mut s, 4, PenPhase::Up, [160., 300.]);
        tick += 1;
        s.frame(tick, tick).unwrap();
        settle_snap_stroke(&mut s, &subject, 200, &mut tick);
        let v2 = s.engine.document().working.selection.as_ref().unwrap().content_version();
        let s2 = s.painted_selections.marks_for(v2).unwrap();
        assert_eq!(s2.len(), 2);
        assert!(std::sync::Arc::ptr_eq(&s1[0], &s2[0]), "subsequent snap strokes must share immutable earlier strokes");

        let mut store = painted_selections::PaintedSelections::default();
        let mut accumulated = Vec::new();
        for i in 0..80u32 {
            let mut stroke = painted_looks::PaintedStroke::new([4000, 3000], true, [100.0, 100.0, 16.0]);
            let path: Vec<_> = (1..=5_000).map(|step| [100.0 + (step as f32) * 0.5, 100.0 + (i % 50) as f32]).collect();
            stroke.follow(&path);
            for p in &path {
                stroke.cover([p[0], p[1], 16.0]);
            }
            accumulated.push(std::sync::Arc::new(stroke));
            if accumulated.len() > 32 {
                accumulated.remove(0);
            }
            let ver = layer_core::Selection::pixels(
                std::sync::Arc::new(layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![i + 1]).unwrap()),
            )
            .content_version();
            store.remember_marks(ver, accumulated.clone());
            assert!(
                store.retained_mark_bytes() <= 8 << 20,
                "retained mark bytes {} exceeded 8 MiB cap at stroke {i}",
                store.retained_mark_bytes()
            );
        }
    }

    #[test]
    fn snap_strokes_remember_whether_their_selection_began_empty() {
        let mut s = snapping_session();
        let mut tick = 2;
        let add = |s: &mut UiSession<Recorder>, x: f32, mask_byte: u8, tick: &mut u64| {
            lift_snap_stroke(s, x, *tick);
            settle_snap_stroke(s, disc_at(140., 300., 90.), mask_byte, tick);
        };
        let began_empty = |s: &UiSession<Recorder>| {
            let version = s.engine.document().working.selection.as_ref().unwrap().content_version();
            s.painted_selections.marks_for(version).map(|strokes| strokes.iter().map(|stroke| stroke.starts_empty).collect::<Vec<_>>())
        };
        add(&mut s, 100., 255, &mut tick);
        assert_eq!(began_empty(&s), Some(vec![true]));
        add(&mut s, 140., 200, &mut tick);
        assert_eq!(began_empty(&s), Some(vec![true, false]));
        invoke(&mut s, CommandId::Undo);
        assert_eq!(began_empty(&s), Some(vec![true]));

        invoke(&mut s, CommandId::SelectAll);
        assert_eq!(began_empty(&s), None);
        tick += 1;
        add(&mut s, 100., 150, &mut tick);
        assert_eq!(began_empty(&s), Some(vec![false]));
    }

    #[test]
    fn queued_snap_stroke_tags_its_looks_with_its_own_stroke_id() {
        let mut s = snapping_session();
        let subject = disc_at(140., 300., 90.);
        let mut tick = 2;

        pen_at(&mut s, 1, PenPhase::Down, [100., 300.]);
        pen_at(&mut s, 2, PenPhase::Up, [120., 300.]);
        s.frame(tick, tick).unwrap();
        let stroke_a = s.engine.backend().look_requests.last().expect("stroke A look").stroke;

        pen_at(&mut s, 3, PenPhase::Down, [130., 300.]);
        pen_at(&mut s, 4, PenPhase::Up, [150., 300.]);

        settle_snap_stroke(&mut s, &subject, 255, &mut tick);
        assert!(s.painted_selections.busy(), "stroke B must stay queued behind stroke A");
        let paint_a = s.engine.backend().selection_updates.iter().find(|u| u.finish).expect("stroke A finish").id;
        assert_eq!(stroke_a, paint_a);

        tick += 1;
        s.frame(tick, tick).unwrap();
        let stroke_b = s.engine.backend().look_requests.last().expect("stroke B look").stroke;
        assert_ne!(stroke_b, stroke_a, "queued stroke B must tag its looks with a fresh stroke ID");

        settle_snap_stroke(&mut s, &subject, 200, &mut tick);
        let paint_b = s.engine.backend().selection_updates.iter().rev().find(|u| u.finish).expect("stroke B finish").id;
        assert_eq!(stroke_b, paint_b);
    }

    #[test]
    fn escape_cancels_first_held_snap_stroke_while_down_and_after_lift() {
        use crate::{BrushLibraryAction, LibraryKey};
        for lifted in [false, true] {
            let mut s = snapping_session();
            let mut tick = 2;
            s.configure_workspace_manager(ManagedWorkspace {
                id: "test".into(), name: "Painting".into(), baseline: durable_layout(&s.state.workspace.layout),
                switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: Vec::new(),
            }).unwrap();
            invoke(&mut s, CommandId::Brush);
            s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Desk".into() } }).unwrap();
            invoke(&mut s, CommandId::SelectionBrush);
            send(&mut s, PenPhase::Down, 100.);
            send(&mut s, PenPhase::Move, 120.);
            if lifted {
                send(&mut s, PenPhase::Up, 120.);
            }
            assert!(s.holding_input(), "lifted={lifted}: first Snap contact must be held behind queued rename and tool switch");
            escape(&mut s);
            if !lifted {
                send(&mut s, PenPhase::Up, 120.);
            }
            let op = s.state.requests.iter().rev().find_map(|r| match &r.kind {
                HostRequestKind::Workspace { command: crate::WorkspaceCommand::BrushLibraryOp { op } } => Some(op.clone()),
                _ => None,
            }).unwrap();
            let loc = s.localization().clone();
            let receipt = op.apply(&mut s.tools.snapshot(), &mut s.state.tool_slots.clone(), &loc).unwrap();
            s.apply_accepted_brush_op(None, None, receipt).unwrap();
            for _ in 0..4 {
                tick += 1;
                s.frame(tick, tick).unwrap();
            }
            assert!(!s.holding_input(), "lifted={lifted}: Escape must clear the waiting Snap contact");
            assert!(!s.painted_selections.busy(), "lifted={lifted}: cancelled held Snap contact must not enter painted_selections");
            assert!(s.engine.backend().look_requests.iter().all(|r| r.stroke == 0), "lifted={lifted}: cancelled held Snap contact must not ask for a Look");
            assert!(s.engine.backend().selection_updates.is_empty(), "lifted={lifted}: cancelled held Snap contact must not paint");
        }
    }
    #[test]
    fn undo_and_redo_for_refused_or_empty_selection_stroke_leave_older_redo_untouched() {
        for case in ["refused", "unchanged"] {
            let mut s = snapping_session();
            invoke(&mut s, CommandId::SelectAll);
            invoke(&mut s, CommandId::Deselect);
            invoke(&mut s, CommandId::Undo);
            assert!(s.engine.document().working.selection.is_some());
            assert!(s.engine.can_redo());
            let depth = s.engine.undo_len();
            let mut tick = 2;
            invoke(&mut s, CommandId::SelectionSubtract);
            lift_snap_stroke(&mut s, 100., tick);
            invoke(&mut s, CommandId::Undo);
            invoke(&mut s, CommandId::Redo);
            let req = s.engine.backend().look_wish.clone().expect("snap look");
            match case {
                "refused" => {
                    s.engine.backend_mut().look_replies.push_back(layer_render::Look::refused(&req));
                    tick += 1;
                    s.frame(tick, tick).unwrap();
                }
                "unchanged" => {
                    answer_looks(&mut s, disc_at(110., 300., 50.), &mut tick);
                    let last = s.engine.backend().selection_updates.last().expect("finish update");
                    assert!(last.finish, "{case}: snap stroke must reach finish");
                    let id = last.id;
                    s.engine.backend_mut().selection_reply = Some(layer_render::SelectionPaintResult {
                        changed: false,
                        request_id: id,
                        pixels: Arc::new(layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![0]).unwrap()),
                    });
                    tick += 1;
                    s.frame(tick, tick).unwrap();
                }
                _ => unreachable!(),
            }
            for _ in 0..4 {
                tick += 1;
                s.frame(tick, tick).unwrap();
            }
            assert!(!s.painted_selections.busy(), "{case}: stroke B must finish");
            assert!(
                s.engine.document().working.selection.is_some(),
                "{case}: Undo+Redo for a vanished stroke must not apply the older Deselect redo"
            );
            assert_eq!(s.engine.undo_len(), depth, "{case}: undo depth must stay at SelectAll");
            assert!(s.engine.can_redo(), "{case}: older Deselect redo entry must survive");
        }
    }

    #[test]
    fn undo_undo_and_undo_redo_undo_over_vanished_snap_stroke_never_apply_stale_redo() {
        for sequence in ["undo_undo", "undo_redo_undo"] {
            for case in ["refused", "unchanged"] {
                let mut s = snapping_session();
                invoke(&mut s, CommandId::SelectAll);
                invoke(&mut s, CommandId::Deselect);
                invoke(&mut s, CommandId::Undo);
                assert!(s.engine.document().working.selection.is_some());
                assert!(s.engine.can_redo());
                let mut tick = 2;
                invoke(&mut s, CommandId::SelectionSubtract);
                lift_snap_stroke(&mut s, 100., tick);
                assert!(!s.command(CommandId::Redo).enabled, "{sequence}/{case}: Redo must stay off while B waits");

                invoke(&mut s, CommandId::Undo);
                assert!(!s.command(CommandId::Redo).enabled, "{sequence}/{case}: Redo must stay off even after Undo over waiting B");
                if sequence == "undo_redo_undo" {
                    invoke(&mut s, CommandId::Redo);
                }
                invoke(&mut s, CommandId::Undo);

                let req = s.engine.backend().look_wish.clone().expect("snap look");
                match case {
                    "refused" => {
                        s.engine.backend_mut().look_replies.push_back(layer_render::Look::refused(&req));
                        tick += 1;
                        s.frame(tick, tick).unwrap();
                    }
                    "unchanged" => {
                        answer_looks(&mut s, disc_at(110., 300., 50.), &mut tick);
                        let last = s.engine.backend().selection_updates.last().expect("finish update");
                        assert!(last.finish, "{sequence}/{case}: snap stroke must reach finish");
                        let id = last.id;
                        s.engine.backend_mut().selection_reply = Some(layer_render::SelectionPaintResult {
                            changed: false,
                            request_id: id,
                            pixels: Arc::new(layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![0]).unwrap()),
                        });
                        tick += 1;
                        s.frame(tick, tick).unwrap();
                    }
                    _ => unreachable!(),
                }
                for _ in 0..4 {
                    tick += 1;
                    s.frame(tick, tick).unwrap();
                }
                assert!(!s.painted_selections.busy(), "{sequence}/{case}: stroke B must finish");
                assert!(
                    s.engine.document().working.selection.is_none(),
                    "{sequence}/{case}: second Undo must undo SelectAll (never applying stale Deselect)"
                );
                assert_eq!(s.engine.undo_len(), 0, "{sequence}/{case}: SelectAll undone");
                assert!(s.engine.can_redo(), "{sequence}/{case}: SelectAll stays in redo");
                invoke(&mut s, CommandId::Redo);
                assert!(
                    s.engine.document().working.selection.is_some(),
                    "{sequence}/{case}: Redo must restore SelectAll"
                );
            }
        }
    }

    #[test]
    fn discard_closed_document_clears_snap_marks_even_when_idle() {
        let mut s = snapping_session();
        let mut tick = 2;
        lift_snap_stroke(&mut s, 100., tick);
        settle_snap_stroke(&mut s, disc_at(110., 300., 50.), 255, &mut tick);
        assert!(!s.painted_selections.busy());
        assert!(s.painted_selections.retained_mark_bytes() > 0);

        let replacement = layer_core::Document::new(
            layer_core::PortableId::random(),
            64,
            64,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        s.discard_closed_document(replacement, crate::BeginSource::Clean, false);
        assert_eq!(
            s.painted_selections.retained_mark_bytes(),
            0,
            "discarding a closed document must clear retained Snap marks even when no stroke is active"
        );
    }

    #[test]
    fn non_memory_selection_paint_error_retires_only_failing_stroke_notifying_once_and_letting_next_finish() {
        for phase in ["paint", "capture"] {
            let mut s = snapping_session();
            let mut tick = 2;
            lift_snap_stroke(&mut s, 100., tick);
            tick += 1;
            lift_snap_stroke(&mut s, 140., tick);
            assert!(s.painted_selections.busy());
            match phase {
                "paint" => {
                    s.engine.backend_mut().selection_paint_error = Some("Selection painting failed");
                    answer_looks(&mut s, disc_at(110., 300., 50.), &mut tick);
                }
                "capture" => {
                    answer_looks(&mut s, disc_at(110., 300., 50.), &mut tick);
                    assert!(s.engine.backend().selection_updates.last().is_some_and(|u| u.finish));
                    s.engine.backend_mut().selection_capture_error = Some("Selection capture failed");
                    tick += 1;
                    s.frame(tick, tick).unwrap();
                }
                _ => unreachable!(),
            }
            assert!(
                notice_text(&s).is_some_and(|t| t.contains("Selection")),
                "{phase}: non-memory error must surface its notice once"
            );
            assert!(s.painted_selections.busy(), "{phase}: stroke B must stay queued after stroke A retires");
            let notice_before = s.state.notice.as_ref().map(|n| n.text.clone());
            s.engine.backend_mut().selection_updates.clear();
            settle_snap_stroke(&mut s, disc_at(150., 300., 50.), 255, &mut tick);
            assert!(!s.painted_selections.busy(), "{phase}: stroke B must finish cleanly");
            assert!(s.engine.document().working.selection.is_some(), "{phase}: stroke B selection must commit");
            assert_eq!(s.engine.undo_len(), 1, "{phase}: only stroke B commits one undo step");
            assert_eq!(s.state.notice.as_ref().map(|n| n.text.clone()), notice_before);
        }

        let mut s = snapping_session();
        let mut tick = 2;
        lift_snap_stroke(&mut s, 100., tick);
        s.engine.backend_mut().selection_paint_error = Some("Selection worker unavailable");
        let err = (0..8).find_map(|_| {
            let req = s.engine.backend().look_wish.clone()?;
            s.engine.backend_mut().look_replies.push_back(look_for(&req, disc_at(110., 300., 50.)));
            tick += 1;
            s.frame(tick, tick).err()
        });
        assert!(err.is_some(), "worker-unavailable error must propagate instead of silently retiring the stroke");
        assert!(s.painted_selections.busy(), "worker-unavailable error must keep stroke A for replay after recovery");
    }

    #[test]
    fn finger_tool_after_waiting_snap_selection_keeps_pen_tool_and_cancels_cleanly() {
        const FLASH: u32 = regions::BRUSH | regions::SETTINGS_BAR | regions::CUSTOMIZATION | regions::SETTINGS;
        for mode in [FingerDrawing::Eraser, FingerDrawing::Lasso, FingerDrawing::Blend] {
            let mut s = snapping_session();
            s.set_device_class(DeviceClass::Tablet);
            s.state.settings.finger_drawing = mode;
            let base = s.current_tool_choice();
            let prev_tools = s.interaction.tools;
            let mut tick = 2;

            lift_snap_stroke(&mut s, 100., tick);
            assert!(s.painted_selections.busy(), "{mode:?}: snap stroke waiting");

            let mut flash = 0;
            flash |= finger_sample(&mut s, 1, ContactPhase::Down, [300., 300.], 10).change.regions;
            flash |= finger_sample(&mut s, 1, ContactPhase::Move, [380., 310.], 30).change.regions;
            flash |= finger_sample(&mut s, 1, ContactPhase::Move, [340., 370.], 50).change.regions;
            flash |= finger_sample(&mut s, 1, ContactPhase::Up, [340., 370.], 70).change.regions;

            settle_snap_stroke(&mut s, disc_at(110., 300., 50.), 255, &mut tick);
            for step in 0..16 {
                let t = 1_000_000_000 + (90 + step * 20) * 1_000_000;
                flash |= s.frame(t, t).unwrap().regions;
                if !s.holding_input() && !s.engine.has_active_stroke() && !s.engine.has_pending_input() && s.interaction.held_tool.is_none() {
                    break;
                }
            }
            assert_eq!(flash & FLASH, 0, "{mode:?}: no toolbar/settings flash ({flash:#x})");
            assert_eq!(s.current_tool_choice(), base, "{mode:?}: pen keeps Paint selection after finger stroke");
            assert!(s.snap_selection_active(), "{mode:?}: Snap stays on");
            assert_eq!(s.interaction.tools, prev_tools, "{mode:?}: PreviousTool unchanged");
            assert_eq!(s.engine.undo_len(), 2, "{mode:?}: Snap selection + finger stroke = 2 undo steps");
            invoke(&mut s, CommandId::Undo);
            assert!(s.engine.document().working.selection.is_some(), "{mode:?}: first Undo reverses finger stroke only");
            invoke(&mut s, CommandId::Undo);
            assert!(s.engine.document().working.selection.is_none(), "{mode:?}: second Undo reverses Snap selection");

            let mut q = snapping_session();
            q.set_device_class(DeviceClass::Tablet);
            q.state.settings.finger_drawing = mode;
            let q_base = q.current_tool_choice();
            let mut q_tick = 2;
            lift_snap_stroke(&mut q, 100., q_tick);
            finger_sample(&mut q, 3, ContactPhase::Down, [300., 300.], 10);
            finger_sample(&mut q, 3, ContactPhase::Move, [380., 310.], 30);
            finger_sample(&mut q, 3, ContactPhase::Move, [340., 370.], 50);
            finger_sample(&mut q, 3, ContactPhase::Up, [340., 370.], 70);
            pen_at(&mut q, 20, PenPhase::Down, [160., 300.]);
            pen_at(&mut q, 21, PenPhase::Up, [180., 300.]);
            settle_snap_stroke(&mut q, disc_at(110., 300., 50.), 255, &mut q_tick);
            for step in 0..24 {
                q_tick = 1_000_000_000 + (90 + step * 20) * 1_000_000;
                q.frame(q_tick, q_tick).unwrap();
                if q.painted_selections.busy() {
                    break;
                }
            }
            assert!(q.painted_selections.busy(), "{mode:?}: queued pen stroke runs as Paint selection with Snap");
            settle_snap_stroke(&mut q, disc_at(170., 300., 50.), 200, &mut q_tick);
            assert_eq!(q.current_tool_choice(), q_base, "{mode:?}: queued pen after queued finger keeps Paint selection");
            assert!(q.snap_selection_active(), "{mode:?}: Snap stays on after queued pen");
            assert_eq!(q.engine.undo_len(), 3, "{mode:?}: Snap + finger + queued pen Snap = 3 undo steps");
            if mode != FingerDrawing::Lasso {
                assert_eq!(q.engine.metrics().committed_strokes, 1, "{mode:?}: only finger stroke drew raster ink");
            }

            for cancel_kind in ["cancel", "escape"] {
                let mut c = snapping_session();
                c.set_device_class(DeviceClass::Tablet);
                c.state.settings.finger_drawing = mode;
                let c_base = c.current_tool_choice();
                let c_prev = c.interaction.tools;
                let mut c_tick = 2;

                lift_snap_stroke(&mut c, 100., c_tick);
                let mut c_flash = 0;
                c_flash |= finger_sample(&mut c, 2, ContactPhase::Down, [300., 300.], 10).change.regions;
                c_flash |= finger_sample(&mut c, 2, ContactPhase::Move, [360., 320.], 30).change.regions;
                if cancel_kind == "cancel" {
                    c_flash |= finger_sample(&mut c, 2, ContactPhase::Cancel, [360., 320.], 50).change.regions;
                } else {
                    escape(&mut c);
                    c_flash |= finger_sample(&mut c, 2, ContactPhase::Up, [360., 320.], 50).change.regions;
                }
                settle_snap_stroke(&mut c, disc_at(110., 300., 50.), 255, &mut c_tick);
                for step in 0..16 {
                    let t = 1_000_000_000 + (70 + step * 20) * 1_000_000;
                    c_flash |= c.frame(t, t).unwrap().regions;
                }
                assert_eq!(c_flash & FLASH, 0, "{mode:?}/{cancel_kind}: cancelled finger stroke must not flash ({c_flash:#x})");
                assert_eq!(c.current_tool_choice(), c_base, "{mode:?}/{cancel_kind}: pen keeps Paint selection");
                assert_eq!(c.interaction.tools, c_prev, "{mode:?}/{cancel_kind}: PreviousTool unchanged");
                assert_eq!(c.engine.undo_len(), 1, "{mode:?}/{cancel_kind}: only Snap selection commits");
            }
        }
    }

    #[test]
    fn snapped_finger_lasso_and_finger_tools_restore_pen_tool_without_flashing_or_hijacking_pen() {
        const FLASH: u32 = regions::BRUSH | regions::SETTINGS_BAR | regions::CUSTOMIZATION | regions::SETTINGS;
        let answer_strips = |s: &mut UiSession<Recorder>, ms: &mut u64| -> u32 {
            let mut reg = 0;
            for _ in 0..32 {
                if let Some(req) = std::mem::take(&mut s.engine.backend_mut().strip_requests).pop() {
                    let count = req.strip.rows.len() * (req.strip.side as usize * 2 + 1);
                    s.engine.backend_mut().region_output = Some(layer_render::RegionOutput::EdgeStrip {
                        request_id: req.request_id,
                        colors: vec![[50., 0., 0., 100.]; count],
                    });
                }
                *ms += 16;
                let t = 1_000_000_000 + *ms * 1_000_000;
                reg |= s.frame(t, t).unwrap().regions;
                if !s.region_tools.lines.waiting() && !s.region_tools.busy() && s.interaction.held_tool.is_none() {
                    break;
                }
            }
            reg
        };

        let mut s = snapping_session();
        s.set_device_class(DeviceClass::Tablet);
        s.state.settings.finger_drawing = FingerDrawing::Lasso;
        s.selection_tools.options.lasso.snap = true;
        let base = s.current_tool_choice();
        let prev_tools = s.interaction.tools;
        let mut ms = 10;

        let mut flash = 0;
        flash |= finger_sample(&mut s, 1, ContactPhase::Down, [260., 260.], ms).change.regions;
        ms += 16;
        flash |= finger_sample(&mut s, 1, ContactPhase::Move, [380., 260.], ms).change.regions;
        ms += 16;
        flash |= finger_sample(&mut s, 1, ContactPhase::Move, [380., 380.], ms).change.regions;
        ms += 16;
        flash |= finger_sample(&mut s, 1, ContactPhase::Move, [260., 380.], ms).change.regions;
        ms += 16;
        flash |= finger_sample(&mut s, 1, ContactPhase::Up, [260., 380.], ms).change.regions;
        assert!(s.region_tools.lines.waiting(), "snapped finger lasso awaits edge reads");
        flash |= answer_strips(&mut s, &mut ms);
        assert_eq!(flash & FLASH, 0, "snapped finger lasso must not flash toolbar/settings ({flash:#x})");
        assert_eq!(s.current_tool_choice(), base, "pen tool restored after snapped finger lasso");
        assert_eq!(s.interaction.tools, prev_tools, "PreviousTool not corrupted with Lasso");
        assert!(s.has_selection(), "snapped finger lasso commits selection");

        for mode in [FingerDrawing::Eraser, FingerDrawing::Blend, FingerDrawing::Lasso] {
            let mut p = snapping_session();
            p.set_device_class(DeviceClass::Tablet);
            p.state.settings.finger_drawing = mode;
            if mode == FingerDrawing::Lasso {
                p.selection_tools.options.lasso.snap = true;
            }
            let p_base = p.current_tool_choice();
            let mut ms = 10;

            finger_sample(&mut p, 1, ContactPhase::Down, [260., 260.], ms);
            ms += 16;
            finger_sample(&mut p, 1, ContactPhase::Move, [380., 260.], ms);
            ms += 16;
            finger_sample(&mut p, 1, ContactPhase::Move, [380., 380.], ms);
            ms += 16;
            finger_sample(&mut p, 1, ContactPhase::Up, [380., 380.], ms);

            pen_at(&mut p, 10, PenPhase::Down, [100., 300.]);
            pen_at(&mut p, 11, PenPhase::Move, [120., 300.]);
            pen_at(&mut p, 12, PenPhase::Up, [120., 300.]);

            for _ in 0..32 {
                if let Some(req) = std::mem::take(&mut p.engine.backend_mut().strip_requests).pop() {
                    let count = req.strip.rows.len() * (req.strip.side as usize * 2 + 1);
                    p.engine.backend_mut().region_output = Some(layer_render::RegionOutput::EdgeStrip {
                        request_id: req.request_id,
                        colors: vec![[50., 0., 0., 100.]; count],
                    });
                }
                ms += 16;
                let t = 1_000_000_000 + ms * 1_000_000;
                p.frame(t, t).unwrap();
                if p.engine.backend().look_wish.is_some() {
                    break;
                }
            }
            assert!(
                p.engine.backend().look_wish.is_some(),
                "{mode:?}: immediate pen stroke after finger lift must run as Paint selection with Snap"
            );
            let mut tick = 1_000_000_000 + (ms + 16) * 1_000_000;
            settle_snap_stroke(&mut p, disc_at(110., 300., 50.), 255, &mut tick);
            assert_eq!(p.current_tool_choice(), p_base, "{mode:?}: pen keeps Paint selection");
            assert_eq!(p.engine.undo_len(), 2, "{mode:?}: finger edit + pen Snap selection = 2 undo steps");
            if mode != FingerDrawing::Lasso {
                assert_eq!(p.engine.metrics().committed_strokes, 1, "{mode:?}: pen stroke did not draw ink/erase");
            }
        }
    }

    #[test]
    fn held_modifier_while_snap_selection_waits_restores_pen_tool_cleanly() {
        for release_before in [true, false] {
            let mut s = snapping_session();
            let mut holds = s.state.settings.hold_keys(Platform::Gtk);
            let alt_hold = holds.iter_mut().find(|h| h.key.key == "alt").unwrap();
            alt_hold.actions.insert(ToolCategory::Selection, CommandId::Eraser.shortcut_id());
            s.state.settings.hold_keys = Some(holds);
            let base = s.current_tool_choice();
            let prev = s.interaction.tools;
            let mut tick = 2;

            lift_snap_stroke(&mut s, 100., tick);
            assert!(s.painted_selections.busy());

            held_key(&mut s, "Alt_L", true, Modifiers::default());
            if release_before {
                held_key(&mut s, "Alt_L", false, Modifiers::default());
            }
            settle_snap_stroke(&mut s, disc_at(110., 300., 50.), 255, &mut tick);
            for _ in 0..4 {
                tick += 1;
                s.frame(tick, tick).unwrap();
            }
            if release_before {
                assert_eq!(s.current_tool_choice(), base, "released hold while waiting must not leave pen on Eraser");
                assert!(s.snap_selection_active());
                assert_eq!(s.interaction.tools, prev);
            } else {
                assert!(s.command(CommandId::Eraser).selected, "still-held modifier activates once Snap commits");
                held_key(&mut s, "Alt_L", false, Modifiers::default());
                tick += 1;
                s.frame(tick, tick).unwrap();
                assert_eq!(s.current_tool_choice(), base, "releasing modifier restores Paint selection");
                assert!(s.snap_selection_active());
                assert_eq!(s.interaction.tools, prev);
            }
        }
    }

    #[test]
    fn snap_selection_keeps_dabs_and_path_aligned_when_view_moves_during_stroke() {
        use crate::{BrushLibraryAction, LibraryKey};
        let pen_surface = |s: &mut UiSession<Recorder>, sequence: u64, phase: PenPhase, p: [f32; 2]| {
            let mut e = event(s, sequence, phase, 1.);
            e.surface_position = Point { x: p[0], y: p[1] };
            s.pen(e);
        };
        let hold_snap = |s: &mut UiSession<Recorder>| {
            s.configure_workspace_manager(ManagedWorkspace {
                id: "test".into(), name: "Painting".into(), baseline: durable_layout(&s.state.workspace.layout),
                switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: Vec::new(),
            }).unwrap();
            invoke(s, CommandId::Brush);
            s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Desk".into() } }).unwrap();
            invoke(s, CommandId::SelectionBrush);
        };
        let release_snap = |s: &mut UiSession<Recorder>| {
            let op = s.state.requests.iter().rev().find_map(|r| match &r.kind {
                HostRequestKind::Workspace { command: crate::WorkspaceCommand::BrushLibraryOp { op } } => Some(op.clone()),
                _ => None,
            }).unwrap();
            let loc = s.localization().clone();
            let receipt = op.apply(&mut s.tools.snapshot(), &mut s.state.tool_slots.clone(), &loc).unwrap();
            s.apply_accepted_brush_op(None, None, receipt).unwrap();
        };
        for held in [false, true] {
            let mut s = snapping_session();
            s.set_viewport([1000., 1000.], [1000, 1000]).unwrap();
            invoke(&mut s, CommandId::ActualPixels);
            s.frame(1, 1).unwrap();
            if held {
                hold_snap(&mut s);
            }
            let down_pos = [300., 300.];
            pen_surface(&mut s, 1, PenPhase::Down, down_pos);
            assert_eq!(s.holding_input(), held, "held={held}: Snap Down holds only behind real prior work");
            let down_doc = s.state.camera.input_transform().map(Point { x: down_pos[0], y: down_pos[1] });

            s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
            s.frame(2, 2).unwrap();
            let up_pos = [500., 340.];
            let up_doc = s.state.camera.input_transform().map(Point { x: up_pos[0], y: up_pos[1] });
            let stale_doc = Camera::new(s.engine.document().composition().size, [1000, 1000]).input_transform().map(Point { x: up_pos[0], y: up_pos[1] });
            assert!((up_doc.x - stale_doc.x).hypot(up_doc.y - stale_doc.y) > 50.);

            pen_surface(&mut s, 2, PenPhase::Move, [420., 320.]);
            pen_surface(&mut s, 3, PenPhase::Up, up_pos);

            if held {
                release_snap(&mut s);
            }
            s.frame(3, 3).unwrap();
            let last_dab = s.engine.backend().selection_updates.last()
                .and_then(|u| u.dabs.last())
                .expect("dabs recorded")
                .center;
            assert!(
                (last_dab.x - up_doc.x).hypot(last_dab.y - up_doc.y) < 4.0,
                "held={held}: last dab {last_dab:?} must match Up doc {up_doc:?} (down was {down_doc:?})"
            );
            if !held {
                let first = s.engine.backend().look_wish.clone().expect("first look asked");
                s.engine.backend_mut().look_replies.push_back(look_for(&first, disc_at(250., 300., 90.)));
                s.frame(4, 4).unwrap();
            }
            let req = s.engine.backend().look_wish.clone().expect("look asked");
            assert!(
                req.points.iter().any(|p| (p.x - up_doc.x).hypot(p.y - up_doc.y) < 32.0)
                    && req.points.iter().all(|p| (p.x - stale_doc.x).hypot(p.y - stale_doc.y) > 150.0),
                "held={held}: look prompts must follow resized Up doc {up_doc:?}, not stale {stale_doc:?}: {:?}",
                req.points
            );
        }

        let mut panned = snapping_session();
        panned.set_device_class(DeviceClass::Tablet);
        panned.state.settings.finger_drawing = FingerDrawing::MoveCanvas;
        panned.set_viewport([1000., 1000.], [1000, 1000]).unwrap();
        invoke(&mut panned, CommandId::ActualPixels);
        panned.frame(1, 1).unwrap();
        hold_snap(&mut panned);
        let drawn_camera = panned.state.camera.clone();
        pen_surface(&mut panned, 1, PenPhase::Down, [300., 300.]);
        pen_surface(&mut panned, 2, PenPhase::Move, [360., 320.]);
        pen_surface(&mut panned, 3, PenPhase::Up, [360., 320.]);
        assert!(panned.holding_input());

        finger_sample(&mut panned, 5, ContactPhase::Down, [400., 400.], 10);
        finger_sample(&mut panned, 5, ContactPhase::Move, [580., 490.], 30);
        finger_sample(&mut panned, 5, ContactPhase::Up, [580., 490.], 50);
        assert_ne!(panned.state.camera.view(), drawn_camera.view(), "Hand finger pans while lifted Snap stroke waits");

        let expected_start = drawn_camera.input_transform().map(Point { x: 300., y: 300. });
        let expected_end = drawn_camera.input_transform().map(Point { x: 360., y: 320. });
        let shifted_end = panned.state.camera.input_transform().map(Point { x: 360., y: 320. });
        assert!((shifted_end.x - expected_end.x).hypot(shifted_end.y - expected_end.y) > 100.0);
        release_snap(&mut panned);
        let mut tick = 2;
        panned.frame(tick, tick).unwrap();
        let dabs = &panned.engine.backend().selection_updates.last().expect("selection update").dabs;
        let first_dab = dabs.first().expect("first dab").center;
        let last_dab = dabs.last().expect("last dab").center;
        assert!((first_dab.x - expected_start.x).hypot(first_dab.y - expected_start.y) < 4.0);
        assert!((last_dab.x - expected_end.x).hypot(last_dab.y - expected_end.y) < 4.0);
        let req = panned.engine.backend().look_wish.clone().expect("held Snap stroke asks look");
        assert!(!req.points.is_empty());
        assert!(
            req.points.iter().all(|p| p.x >= expected_start.x - 4.0 && p.x <= expected_end.x + 4.0
                && p.y >= expected_start.y - 4.0 && p.y <= expected_end.y + 4.0),
            "held Snap prompts must stay in drawn coords {expected_start:?}..{expected_end:?}: {:?}",
            req.points
        );
        settle_snap_stroke(&mut panned, disc_at(expected_end.x, expected_end.y, 50.), 255, &mut tick);
        assert!(panned.engine.document().working.selection.is_some());
    }

    #[test]
    fn held_e_key_while_snap_selection_waits_erases_and_restores_pen_tool() {
        let mut s = snapping_session();
        let base = s.current_tool_choice();
        let mut tick = 2;

        lift_snap_stroke(&mut s, 100., tick);
        assert!(s.painted_selections.busy());

        held_key(&mut s, "e", true, Modifiers::default());
        for (seq, phase, at) in [(10, PenPhase::Down, [300., 300.]), (11, PenPhase::Move, [360., 320.]), (12, PenPhase::Up, [360., 320.])] {
            let contact_phase = match phase { PenPhase::Down => ContactPhase::Down, PenPhase::Up => ContactPhase::Up, _ => ContactPhase::Move };
            let r = s.input(pointer_input(1, contact_phase, PointerKind::Pen, PointerButton::Primary, at, seq * 10_000_000)).unwrap();
            assert!(r.paint);
            pen_at(&mut s, seq, phase, at);
        }
        held_key(&mut s, "e", false, Modifiers::default());

        settle_snap_stroke(&mut s, disc_at(110., 300., 50.), 255, &mut tick);
        for step in 0..16 {
            let t = 1_000_000_000 + (step * 16) * 1_000_000;
            s.frame(t, t).unwrap();
        }
        assert!(s.deferred_edits.is_empty());
        assert_eq!(s.engine.metrics().committed_strokes, 1, "queued stroke after E must draw");
        assert_eq!(s.renderer_mut().last_style.as_ref().unwrap().mode, layer_render::DabMode::Erase, "queued stroke must erase");
        assert_eq!(s.current_tool_choice(), base, "releasing E must restore Paint selection after the queued eraser stroke");
        assert!(s.snap_selection_active());
    }

    #[test]
    fn selection_brush_and_snap_live_size_hold_vary_search_and_ack_order() {
        let size_contact = |phase: ContactPhase, value: Option<f32>, gid: u64| UiAction::ToolSettingContact {
            id: "selection_brush_size".into(),
            phase,
            value,
            gesture_id: gid,
        };
        for snap in [false, true] {
            let mut s = if snap { snapping_session() } else {
                let mut s = session(Platform::Gtk);
                invoke(&mut s, CommandId::SelectionBrush);
                s
            };
            s.selection_tools.options.brush.pressure_size = false;
            s.dispatch(size_contact(ContactPhase::Down, Some(20.), 7)).unwrap();
            assert!((s.selection_tools.options.brush.size - 20.).abs() < 1e-3);

            let want_lo = if snap { 8.0_f32 } else { 10.0 };
            let want_hi = if snap { 24.0_f32 } else { 30.0 };

            let mut tick = 2u64;
            pen_at(&mut s, 1, PenPhase::Down, [100., 300.]);
            pen_at(&mut s, 2, PenPhase::Move, [160., 300.]);
            let c1 = s.selection_brush_cursor(PenEvent {
                surface_position: surface_at(&s, [170., 300.]),
                ..crate::session::test_support::event(&s, 90, PenPhase::Move, 0.7)
            });
            assert!((c1[0].radii[0] - want_lo).abs() < 1e-3, "snap={snap} initial cursor {:?}", c1[0].radii);

            s.dispatch(size_contact(ContactPhase::Move, Some(60.), 7)).unwrap();
            pen_at(&mut s, 3, PenPhase::Move, [240., 300.]);
            pen_at(&mut s, 4, PenPhase::Move, [320., 300.]);
            let c2 = s.selection_brush_cursor(PenEvent {
                surface_position: surface_at(&s, [330., 300.]),
                ..crate::session::test_support::event(&s, 91, PenPhase::Move, 0.7)
            });
            assert!((c2[0].radii[0] - want_hi).abs() < 1e-3, "snap={snap} wide cursor {:?}", c2[0].radii);

            s.dispatch(size_contact(ContactPhase::Move, Some(20.), 7)).unwrap();
            pen_at(&mut s, 5, PenPhase::Move, [400., 300.]);
            pen_at(&mut s, 6, PenPhase::Move, [480., 300.]);
            let c3 = s.selection_brush_cursor(PenEvent {
                surface_position: surface_at(&s, [490., 300.]),
                ..crate::session::test_support::event(&s, 92, PenPhase::Move, 0.7)
            });
            assert!((c3[0].radii[0] - want_lo).abs() < 1e-3, "snap={snap} narrowed cursor {:?}", c3[0].radii);

            pen_at(&mut s, 7, PenPhase::Up, [520., 300.]);
            s.dispatch(size_contact(ContactPhase::Up, None, 7)).unwrap();
            tick += 1;
            s.frame(tick, tick).unwrap();

            let dabs: Vec<layer_render::Dab> = s.engine.backend().selection_updates.iter().flat_map(|u| u.dabs.iter().copied()).collect();
            let lo_start = dabs.iter().filter(|d| d.center.x <= 155.).map(|d| d.radii[0]).collect::<Vec<_>>();
            let hi_mid = dabs.iter().filter(|d| d.center.x >= 250. && d.center.x <= 315.).map(|d| d.radii[0]).collect::<Vec<_>>();
            let lo_end = dabs.iter().filter(|d| d.center.x >= 410. && d.center.x <= 475.).map(|d| d.radii[0]).collect::<Vec<_>>();
            assert!(!lo_start.is_empty() && lo_start.iter().all(|&r| (r - want_lo).abs() < 1e-3), "snap={snap} start {lo_start:?}");
            assert!(!hi_mid.is_empty() && hi_mid.iter().all(|&r| (r - want_hi).abs() < 1e-3), "snap={snap} mid {hi_mid:?}");
            assert!(!lo_end.is_empty() && lo_end.iter().all(|&r| (r - want_lo).abs() < 1e-3), "snap={snap} end {lo_end:?}");

            if snap {
                assert!(lo_start.iter().all(|&r| (r / super::painted_looks::PAINTED_SHARE - 10.).abs() < 1e-3));
                assert!(hi_mid.iter().all(|&r| (r / super::painted_looks::PAINTED_SHARE - 30.).abs() < 1e-3));
                assert!(lo_end.iter().all(|&r| (r / super::painted_looks::PAINTED_SHARE - 10.).abs() < 1e-3));
                let mut looks_lo = super::painted_looks::PaintedLooks::begin([512, 512], Vec::new(), true, [256., 200., want_lo]);
                let mut looks_hi = super::painted_looks::PaintedLooks::begin([512, 512], Vec::new(), true, [256., 200., want_lo]);
                looks_lo.paint(&[[256., 330.], [256., 175.], [256., 250.]], &[[256., 330., want_lo], [256., 175., want_lo], [256., 250., want_lo]]);
                looks_hi.paint(&[[256., 330.], [256., 175.], [256., 250.]], &[[256., 330., want_hi], [256., 175., want_hi], [256., 250., want_lo]]);
                let q_lo = looks_lo.next_question().unwrap();
                let q_hi = looks_hi.next_question().unwrap();
                let empty_source = s.snap_reading_source().unwrap();
                let r_lo = q_lo.into_request(1, 1, empty_source.clone(), None);
                let r_hi = q_hi.into_request(2, 2, empty_source, None);
                looks_lo.answer(super::painted_looks::Answer::from_look(&look_for(&r_lo, disc_at(256., 250., 60.))).unwrap());
                looks_hi.answer(super::painted_looks::Answer::from_look(&look_for(&r_hi, disc_at(256., 250., 60.))).unwrap());
                let next_lo = looks_lo.next_question();
                let next_hi = looks_hi.next_question();
                assert!(next_lo.is_some_and(|q| q.square.region[2] < 512), "10px search zooms to narrower square");
                assert!(next_hi.is_none_or(|q| q.square.region[2] == 512), "30px cover keeps full search area even after narrowing");

                let req_before = s.engine.backend().look_wish.clone().expect("first snap look pending");
                assert!(req_before.stroke > 0);
                pen_at(&mut s, 10, PenPhase::Down, [600., 300.]);
                pen_at(&mut s, 11, PenPhase::Up, [640., 300.]);
                tick += 1;
                s.frame(tick, tick).unwrap();

                let undo_before = s.engine.undo_len();
                let subject = disc_at(300., 300., 80.);
                settle_snap_stroke(&mut s, &subject, 255, &mut tick);
                assert_eq!(s.engine.undo_len(), undo_before + 1);
                let after_first = s.engine.document().working.selection.clone().unwrap();
                invoke(&mut s, CommandId::Undo);
                settle_snap_stroke(&mut s, disc_at(620., 300., 40.), 200, &mut tick);
                assert_eq!(s.engine.document().working.selection.as_ref(), Some(&after_first));
                assert_eq!(s.engine.undo_len(), undo_before + 1);

                let late = look_for(&req_before, &subject);
                s.engine.backend_mut().look_replies.push_back(late);
                tick += 1;
                s.frame(tick, tick).unwrap();
                assert_eq!(s.engine.document().working.selection.as_ref(), Some(&after_first));
                assert_eq!(s.engine.undo_len(), undo_before + 1);
            } else {
                let first_id = s.engine.backend().selection_updates.last().unwrap().id;
                let undo_before = s.engine.undo_len();
                pen_at(&mut s, 10, PenPhase::Down, [200., 420.]);
                pen_at(&mut s, 11, PenPhase::Up, [240., 420.]);
                tick += 1;
                s.frame(tick, tick).unwrap();
                invoke(&mut s, CommandId::Undo);

                reply(&mut s, 0x0000_00ff);
                tick += 1;
                s.frame(tick, tick).unwrap();
                assert_eq!(s.engine.undo_len(), undo_before + 1);

                let second_id = s.engine.backend().selection_updates.last().unwrap().id;
                assert_ne!(second_id, first_id);
                reply(&mut s, 0x0000_ff00);
                tick += 1;
                s.frame(tick, tick).unwrap();
                assert_eq!(s.engine.undo_len(), undo_before + 1, "deferred Undo removes second gesture cleanly");
            }
        }

        let mut cross = snapping_session();
        cross.selection_tools.options.brush.pressure_size = false;
        cross.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 20. }).unwrap();
        pen_at(&mut cross, 1, PenPhase::Down, [-40., 300.]);
        cross.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 60. }).unwrap();
        pen_at(&mut cross, 2, PenPhase::Move, [30., 300.]);
        cross.frame(2, 2).unwrap();
        let req1 = cross.engine.backend().look_wish.clone().expect("crossing page asks look");
        cross.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 20. }).unwrap();
        pen_at(&mut cross, 3, PenPhase::Move, [90., 300.]);
        pen_at(&mut cross, 4, PenPhase::Up, [120., 300.]);
        cross.frame(3, 3).unwrap();
        let mut tick = 4;
        settle_snap_stroke(&mut cross, disc_at(60., 300., 50.), 255, &mut tick);
        assert!(req1.region[2] > 0 && cross.engine.document().working.selection.is_some());
    }

    #[test]
    fn deferred_selection_size_behind_rename_and_tool_choice_matches_immediate() {
        use crate::{BrushLibraryAction, LibraryKey};
        let answer_rename = |s: &mut UiSession<Recorder>| {
            let op = s.state.requests.iter().rev().find_map(|r| match &r.kind {
                HostRequestKind::Workspace { command: crate::WorkspaceCommand::BrushLibraryOp { op } } => Some(op.clone()),
                _ => None,
            }).unwrap();
            let loc = s.localization().clone();
            let receipt = op.apply(&mut s.tools.snapshot(), &mut s.state.tool_slots.clone(), &loc).unwrap();
            s.apply_accepted_brush_op(None, None, receipt).unwrap();
        };
        let run = |deferred: bool, use_cancel: bool| -> Vec<(u32, u32, u32, u32)> {
            let mut s = session(Platform::Gtk);
            s.selection_tools.options.brush.pressure_size = false;
            s.selection_tools.options.brush.size = 20.;
            s.selection_tools.options.brush.hardness = 1.0;
            if deferred {
                s.configure_workspace_manager(ManagedWorkspace {
                    id: "test".into(), name: "Painting".into(), baseline: durable_layout(&s.state.workspace.layout),
                    switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: Vec::new(),
                }).unwrap();
                invoke(&mut s, CommandId::SelectionBrush);
                pen_at(&mut s, 1, PenPhase::Down, [40., 40.]);
                pen_at(&mut s, 2, PenPhase::Up, [50., 40.]);
                s.frame(1, 1).unwrap();
                let old_id = s.engine.backend().selection_updates.last().unwrap().id;
                invoke(&mut s, CommandId::Brush);
                s.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::WatercolorWash as u32 }).unwrap();
                s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Desk".into() } }).unwrap();
                invoke(&mut s, CommandId::SelectionBrush);

                pen_at(&mut s, 10, PenPhase::Down, [120., 220.]);
                if use_cancel {
                    s.dispatch(UiAction::ToolSettingContact { id: "selection_brush_hardness".into(), phase: ContactPhase::Down, value: Some(0.25), gesture_id: 8 }).unwrap();
                    s.dispatch(UiAction::ToolSettingContact { id: "selection_brush_size".into(), phase: ContactPhase::Down, value: Some(60.), gesture_id: 9 }).unwrap();
                } else {
                    s.dispatch(UiAction::SetToolSetting { id: "selection_brush_hardness".into(), value: 0.25 }).unwrap();
                    s.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 60. }).unwrap();
                }
                pen_at(&mut s, 11, PenPhase::Move, [200., 220.]);
                pen_at(&mut s, 12, PenPhase::Move, [240., 220.]);
                if use_cancel {
                    s.dispatch(UiAction::ToolSettingContact { id: "selection_brush_hardness".into(), phase: ContactPhase::Cancel, value: None, gesture_id: 8 }).unwrap();
                    s.dispatch(UiAction::ToolSettingContact { id: "selection_brush_size".into(), phase: ContactPhase::Cancel, value: None, gesture_id: 9 }).unwrap();
                } else {
                    s.dispatch(UiAction::SetToolSetting { id: "selection_brush_hardness".into(), value: 1.0 }).unwrap();
                    s.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 20. }).unwrap();
                }
                pen_at(&mut s, 13, PenPhase::Move, [280., 220.]);
                pen_at(&mut s, 14, PenPhase::Up, [320., 220.]);

                pen_at(&mut s, 20, PenPhase::Down, [120., 360.]);
                pen_at(&mut s, 21, PenPhase::Up, [160., 360.]);

                reply(&mut s, 0x0000_00ff);
                s.frame(2, 2).unwrap();
                answer_rename(&mut s);
                let mut t = 3u64;
                for _ in 0..8 {
                    t += 1;
                    s.frame(t, t).unwrap();
                    if s.engine.backend().selection_updates.last().is_some_and(|u| u.finish && u.id != old_id) {
                        reply(&mut s, 0x0000_00ff);
                    }
                }
                let mut by_id: std::collections::BTreeMap<u64, Vec<layer_render::Dab>> = Default::default();
                for u in &s.engine.backend().selection_updates {
                    if u.id != old_id { by_id.entry(u.id).or_default().extend_from_slice(&u.dabs); }
                }
                assert_eq!(by_id.len(), 2, "reused device starts clean second gesture");
                let second_dabs = by_id.values().nth(1).unwrap();
                assert!(second_dabs.iter().all(|d| (d.radii[0] - 10.).abs() < 1e-3 && (d.hardness - 1.0).abs() < 1e-3), "second gesture keeps 20px size and 1.0 hardness");
                by_id.into_values().next().unwrap().into_iter().map(|d| (d.center.x.to_bits(), d.center.y.to_bits(), d.radii[0].to_bits(), d.hardness.to_bits())).collect()
            } else {
                invoke(&mut s, CommandId::SelectionBrush);
                pen_at(&mut s, 10, PenPhase::Down, [120., 220.]);
                if use_cancel {
                    s.dispatch(UiAction::ToolSettingContact { id: "selection_brush_hardness".into(), phase: ContactPhase::Down, value: Some(0.25), gesture_id: 8 }).unwrap();
                    s.dispatch(UiAction::ToolSettingContact { id: "selection_brush_size".into(), phase: ContactPhase::Down, value: Some(60.), gesture_id: 9 }).unwrap();
                } else {
                    s.dispatch(UiAction::SetToolSetting { id: "selection_brush_hardness".into(), value: 0.25 }).unwrap();
                    s.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 60. }).unwrap();
                }
                pen_at(&mut s, 11, PenPhase::Move, [200., 220.]);
                pen_at(&mut s, 12, PenPhase::Move, [240., 220.]);
                if use_cancel {
                    s.dispatch(UiAction::ToolSettingContact { id: "selection_brush_hardness".into(), phase: ContactPhase::Cancel, value: None, gesture_id: 8 }).unwrap();
                    s.dispatch(UiAction::ToolSettingContact { id: "selection_brush_size".into(), phase: ContactPhase::Cancel, value: None, gesture_id: 9 }).unwrap();
                } else {
                    s.dispatch(UiAction::SetToolSetting { id: "selection_brush_hardness".into(), value: 1.0 }).unwrap();
                    s.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 20. }).unwrap();
                }
                pen_at(&mut s, 13, PenPhase::Move, [280., 220.]);
                pen_at(&mut s, 14, PenPhase::Up, [320., 220.]);
                s.frame(2, 2).unwrap();
                s.engine.backend().selection_updates.iter().flat_map(|u| u.dabs.iter())
                    .map(|d| (d.center.x.to_bits(), d.center.y.to_bits(), d.radii[0].to_bits(), d.hardness.to_bits())).collect()
            }
        };
        for use_cancel in [false, true] {
            let imm = run(false, use_cancel);
            let def = run(true, use_cancel);
            assert!(!imm.is_empty());
            assert!(imm.iter().any(|&(_, _, _, h)| (f32::from_bits(h) - 0.25).abs() < 1e-3), "use_cancel={use_cancel}: mid-stroke hardness 0.25 emitted");
            assert!(imm.iter().any(|&(_, _, _, h)| (f32::from_bits(h) - 1.0).abs() < 1e-3), "use_cancel={use_cancel}: returned hardness 1.0 emitted");
            assert_eq!(def, imm, "use_cancel={use_cancel}: deferred matches immediate geometry and rims");
        }

        let mut s = session(Platform::Gtk);
        s.selection_tools.options.brush.pressure_size = false;
        s.selection_tools.options.brush.hardness = 1.0;
        invoke(&mut s, CommandId::SelectionBrush);
        s.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 20. }).unwrap();
        let eraser_down = PenEvent { tool: ToolKind::Eraser, ..crate::session::test_support::event(&s, 1, PenPhase::Down, 1.) };
        s.pen(eraser_down);
        assert!(s.live_stroke.is_none(), "refused empty subtraction does not confirm live_stroke");
        s.pen(PenEvent { phase: PenPhase::Up, sequence: 2, ..eraser_down });

        pen_at(&mut s, 10, PenPhase::Down, [120., 220.]);
        assert!(s.live_stroke.is_some());
        assert!(s.dispatch(UiAction::SetToolSetting { id: "unfilled_size".into(), value: 80. }).is_err());
        assert!(s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 80. }).is_err());
        s.dispatch(UiAction::SetToolSetting { id: "selection_brush_hardness".into(), value: 0.4 }).unwrap();
        pen_at(&mut s, 11, PenPhase::Move, [180., 220.]);
        pen_at(&mut s, 12, PenPhase::Move, [220., 220.]);
        s.frame(3, 3).unwrap();
        let before_blur: Vec<_> = s.engine.backend().selection_updates.iter().flat_map(|u| u.dabs.iter().copied()).collect();
        assert!(before_blur.iter().any(|d| (d.hardness - 1.0).abs() < 1e-3) && before_blur.iter().any(|d| (d.hardness - 0.4).abs() < 1e-3), "selection rims soften before Blur");
        s.input(UiInput::Blur).unwrap();
        assert!(s.live_stroke.is_none(), "Lost/Blur clears selection live_stroke");

        pen_at(&mut s, 20, PenPhase::Down, [200., 300.]);
        pen_at(&mut s, 21, PenPhase::Move, [260., 300.]);
        pen_at(&mut s, 22, PenPhase::Up, [280., 300.]);
        s.frame(5, 5).unwrap();
        let next_dabs = &s.engine.backend().selection_updates.last().unwrap().dabs;
        assert!(next_dabs.iter().all(|d| (d.radii[0] - 10.).abs() < 1e-3 && (d.hardness - 0.4).abs() < 1e-3), "no stale marker on next contact");

        let mut snap = session(Platform::Gtk);
        snap.selection_tools.options.brush.pressure_size = false;
        invoke(&mut snap, CommandId::SelectionBrush);
        invoke(&mut snap, CommandId::SelectionSnap);
        snap.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 20. }).unwrap();
        pen_at(&mut snap, 30, PenPhase::Down, [120., 220.]);
        let _ = snap.dispatch(UiAction::SetToolSetting { id: "selection_brush_hardness".into(), value: 0.2 });
        snap.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 50. }).unwrap();
        pen_at(&mut snap, 31, PenPhase::Move, [220., 220.]);
        pen_at(&mut snap, 32, PenPhase::Up, [260., 220.]);
        snap.frame(6, 6).unwrap();
        let snap_dabs: Vec<_> = snap.engine.backend().selection_updates.iter().flat_map(|u| u.dabs.iter().copied()).collect();
        assert!(snap_dabs.iter().all(|d| (d.hardness - 1.0).abs() < 1e-3) && snap_dabs.iter().any(|d| d.radii[0] > 10.0), "Snap stays hard with Size scaling only");

        let mut fr = session(Platform::Gtk);
        fr.selection_tools.options.brush.pressure_size = false;
        fr.selection_tools.options.brush.size = 20.;
        fr.selection_tools.options.brush.hardness = 0.35;
        invoke(&mut fr, CommandId::SelectionBrush);
        pen_at(&mut fr, 35, PenPhase::Down, [40., 40.]);
        pen_at(&mut fr, 36, PenPhase::Up, [50., 40.]);
        fr.frame(1, 1).unwrap();
        let hold_id = fr.engine.backend().selection_updates.last().unwrap().id;
        fr.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 50. }).unwrap();
        pen_at(&mut fr, 40, PenPhase::Down, [120., 220.]);
        fr.dispatch(UiAction::SetToolSetting { id: "selection_brush_hardness".into(), value: 0.9 }).unwrap();
        pen_at(&mut fr, 41, PenPhase::Move, [220., 220.]);
        pen_at(&mut fr, 42, PenPhase::Move, [260., 220.]);
        pen_at(&mut fr, 43, PenPhase::Up, [300., 220.]);
        reply(&mut fr, 0x0000_00ff);
        for t in 2..8u64 { fr.frame(t, t).unwrap(); }
        let fr_dabs: Vec<_> = fr.engine.backend().selection_updates.iter().filter(|u| u.id != hold_id).flat_map(|u| u.dabs.iter().copied()).collect();
        assert!(!fr_dabs.is_empty());
        assert!((fr_dabs[0].radii[0] - 25.0).abs() < 0.5 && (fr_dabs[0].hardness - 0.35).abs() < 1e-3, "frozen Hardness kept with waiting Size at Down");
        assert!(fr_dabs.iter().any(|d| (d.hardness - 0.9).abs() < 1e-3), "post-Down Hardness applies on Move");

        let mut both = session(Platform::Gtk);
        both.selection_tools.options.brush.pressure_size = false;
        both.selection_tools.options.brush.size = 20.;
        both.selection_tools.options.brush.hardness = 1.0;
        invoke(&mut both, CommandId::SelectionBrush);
        let act = |id: &str, phase: ContactPhase, value: Option<f32>| UiAction::ToolSettingContact { id: id.into(), phase, value, gesture_id: 0 };
        let controls = both.test_controls();
        let sz_ref = controls.find_action(crate::ControlSurface::Toolbar, &act("selection_brush_size", ContactPhase::Down, Some(20.))).unwrap();
        let h_ref = controls.find_action(crate::ControlSurface::Toolbar, &act("selection_brush_hardness", ContactPhase::Down, Some(1.))).unwrap();
        let cid_s = UiSession::<Recorder>::test_contact_id(950);
        let cid_h = UiSession::<Recorder>::test_contact_id(951);
        pen_at(&mut both, 50, PenPhase::Down, [120., 220.]);
        assert!(both.dispatch(crate::ControlInput::down(sz_ref, cid_s, both.state.phone.turn_generation, act("selection_brush_size", ContactPhase::Down, Some(48.)))).unwrap().control_admitted);
        assert!(both.dispatch(crate::ControlInput::down(h_ref, cid_h, both.state.phone.turn_generation, act("selection_brush_hardness", ContactPhase::Down, Some(0.25)))).unwrap().control_admitted);
        pen_at(&mut both, 51, PenPhase::Move, [200., 220.]);
        assert!(both.dispatch(crate::ControlInput::up(cid_h, act("selection_brush_hardness", ContactPhase::Up, Some(0.25)))).unwrap().control_admitted);
        assert!(both.dispatch(crate::ControlInput::up(cid_s, act("selection_brush_size", ContactPhase::Up, Some(48.)))).unwrap().control_admitted);
        pen_at(&mut both, 52, PenPhase::Up, [260., 220.]);
        both.frame(10, 10).unwrap();
        let bd: Vec<_> = both.engine.backend().selection_updates.iter().flat_map(|u| u.dabs.iter().copied()).collect();
        assert!(bd.iter().any(|d| d.radii[0] > 20.0) && bd.iter().any(|d| (d.hardness - 0.25).abs() < 1e-3));
        assert!((both.selection_tools.options.brush.size - 48.0).abs() < 1e-3 && (both.selection_tools.options.brush.hardness - 0.25).abs() < 1e-3);
    }

    #[test]
    fn selection_brush_held_size_with_wet_engine_brush_finishes_without_blocking_pen() {
        use crate::{BrushLibraryAction, LibraryKey};
        let answer_rename = |s: &mut UiSession<Recorder>| {
            let op = s.state.requests.iter().rev().find_map(|r| match &r.kind {
                HostRequestKind::Workspace { command: crate::WorkspaceCommand::BrushLibraryOp { op } } => Some(op.clone()),
                _ => None,
            }).unwrap();
            let loc = s.localization().clone();
            let receipt = op.apply(&mut s.tools.snapshot(), &mut s.state.tool_slots.clone(), &loc).unwrap();
            s.apply_accepted_brush_op(None, None, receipt).unwrap();
        };
        for (with_size, behind_rename) in [(false, false), (true, false), (true, true)] {
            for fail_wash in [false, true] {
                let tag = format!("with_size={with_size} behind_rename={behind_rename} fail_wash={fail_wash}");
                let mut s = session(Platform::Gtk);
                s.selection_tools.options.brush.pressure_size = false;
                s.selection_tools.options.brush.size = 32.;
                s.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::WatercolorWash as u32 }).unwrap();
                s.engine.backend_mut().painting_unready = true;
                if behind_rename {
                    s.configure_workspace_manager(ManagedWorkspace {
                        id: "test".into(), name: "Painting".into(), baseline: durable_layout(&s.state.workspace.layout),
                        switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: Vec::new(),
                    }).unwrap();
                    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Desk".into() } }).unwrap();
                }
                invoke(&mut s, CommandId::SelectionBrush);
                if with_size && !behind_rename {
                    s.dispatch(UiAction::ToolSettingContact {
                        id: "selection_brush_size".into(),
                        phase: ContactPhase::Down,
                        value: Some(32.),
                        gesture_id: 7,
                    }).unwrap();
                }
                pen_at(&mut s, 1, PenPhase::Down, [120., 220.]);
                pen_at(&mut s, 2, PenPhase::Move, [180., 220.]);
                assert_eq!(s.holding_input(), behind_rename, "{tag}: direct selection starts while Wash is cold");
                s.frame(10_000_000, 10_000_000).unwrap();
                if fail_wash {
                    s.engine.backend_mut().brush_unavailable = true;
                    s.frame(20_000_000, 20_000_000).unwrap();
                }
                assert!(s.state.notice.is_none(), "{tag}: cold/failed Wash must not raise notice");
                assert!(s.brush_asset_hold_deadline().is_none(), "{tag}: no brush asset deadline");
                if with_size {
                    s.dispatch(UiAction::ToolSettingContact {
                        id: "selection_brush_size".into(),
                        phase: if behind_rename { ContactPhase::Down } else { ContactPhase::Move },
                        value: Some(116.),
                        gesture_id: 7,
                    }).unwrap();
                }
                pen_at(&mut s, 3, PenPhase::Move, [240., 220.]);
                pen_at(&mut s, 4, PenPhase::Up, [280., 220.]);
                if with_size {
                    s.dispatch(UiAction::ToolSettingContact {
                        id: "selection_brush_size".into(),
                        phase: ContactPhase::Up,
                        value: Some(116.),
                        gesture_id: 7,
                    }).unwrap();
                }
                if behind_rename {
                    answer_rename(&mut s);
                }
                s.frame(30_000_000, 30_000_000).unwrap();
                s.frame(40_000_000, 40_000_000).unwrap();
                assert!(s.deferred_edits.is_empty(), "{tag}: pen must not remain blocked in queue");
                assert!(s.state.notice.is_none(), "{tag}: no brush refusal notice");
                assert!(s.engine.backend().recorded_dabs.is_empty(), "{tag}: no artwork dabs");
                let finishes: Vec<_> = s.engine.backend().selection_updates.iter().filter(|u| u.finish).collect();
                assert_eq!(finishes.len(), 1, "{tag}: exactly one finish update");
                let dabs: Vec<_> = s.engine.backend().selection_updates.iter().flat_map(|u| u.dabs.iter().copied()).collect();
                assert!(dabs.iter().any(|d| (d.radii[0] - 16.).abs() < 0.5), "{tag}: opening width 32");
                if with_size {
                    assert!(dabs.iter().any(|d| (d.radii[0] - 58.).abs() < 0.5), "{tag}: live width 116");
                } else {
                    assert!(dabs.iter().all(|d| (d.radii[0] - 16.).abs() < 0.5), "{tag}: constant width 32");
                }
                reply(&mut s, 0x0000_00ff);
                s.frame(50_000_000, 50_000_000).unwrap();
                assert!(s.engine.document().working.selection.is_some(), "{tag}: selection committed");
                if behind_rename && s.library_step(false).is_some() {
                    invoke(&mut s, CommandId::Undo);
                    answer_rename(&mut s);
                }
                invoke(&mut s, CommandId::Undo);
                assert!(s.engine.document().working.selection.is_none(), "{tag}: Undo clears selection");
                invoke(&mut s, CommandId::Redo);
                assert!(s.engine.document().working.selection.is_some(), "{tag}: Redo restores selection");
                assert!(s.engine.backend().recorded_dabs.is_empty(), "{tag}: Undo/Redo leave no artwork dabs");
            }
        }
    }

    #[test]
    fn queued_pressure_and_snap_switches_before_selection_stroke_apply_when_answer_arrives() {
        let light_stroke = |s: &mut UiSession<Recorder>, seq: u64, pressure: f32| {
            for (i, (phase, x)) in [(PenPhase::Down, 120.), (PenPhase::Move, 200.), (PenPhase::Up, 240.)].into_iter().enumerate() {
                let mut e = event(s, seq + i as u64, phase, pressure);
                e.surface_position = surface_at(s, [x, 220.]);
                s.pen(e);
            }
        };

        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::SelectionBrush);
        s.selection_tools.options.brush.pressure_size = false;
        s.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 40. }).unwrap();
        pen_at(&mut s, 1, PenPhase::Down, [40., 40.]);
        pen_at(&mut s, 2, PenPhase::Up, [50., 40.]);
        s.frame(1, 1).unwrap();
        let first_id = s.engine.backend().selection_updates.last().unwrap().id;

        invoke(&mut s, CommandId::Undo);
        invoke(&mut s, CommandId::SelectionBrushPressure);
        light_stroke(&mut s, 10, 0.25);

        reply(&mut s, 0x0000_00ff);
        s.frame(2, 2).unwrap();
        s.frame(3, 3).unwrap();
        let light_dabs: Vec<layer_render::Dab> = s.engine.backend().selection_updates.iter()
            .filter(|u| u.id != first_id)
            .flat_map(|u| u.dabs.iter().copied())
            .collect();
        assert!(!light_dabs.is_empty());
        assert!(light_dabs.iter().all(|d| d.radii[0] < 18.0), "light stroke must be narrower than 20px full pressure: {:?}", light_dabs.iter().map(|d| d.radii[0]).collect::<Vec<_>>());

        let mut snap = session(Platform::Gtk);
        invoke(&mut snap, CommandId::SelectionBrush);
        snap.selection_tools.options.brush.pressure_size = false;
        snap.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 40. }).unwrap();
        pen_at(&mut snap, 1, PenPhase::Down, [40., 40.]);
        pen_at(&mut snap, 2, PenPhase::Up, [50., 40.]);
        snap.frame(1, 1).unwrap();
        let first_snap_id = snap.engine.backend().selection_updates.last().unwrap().id;

        invoke(&mut snap, CommandId::Undo);
        invoke(&mut snap, CommandId::SelectionSnap);
        light_stroke(&mut snap, 10, 1.0);

        reply(&mut snap, 0x0000_00ff);
        snap.frame(2, 2).unwrap();
        snap.frame(3, 3).unwrap();
        let snap_dabs: Vec<layer_render::Dab> = snap.engine.backend().selection_updates.iter()
            .filter(|u| u.id != first_snap_id)
            .flat_map(|u| u.dabs.iter().copied())
            .collect();
        assert!(!snap_dabs.is_empty() && snap.painted_selections.has_snap());
        assert!(snap_dabs.iter().all(|d| (d.radii[0] - 16.0).abs() < 0.25), "queued Snap switch must apply Snap factor: {:?}", snap_dabs.iter().map(|d| d.radii[0]).collect::<Vec<_>>());
    }

    #[test]
    fn full_selection_queue_tracks_live_size_behind_undo_and_limit_refusal_clears_binding() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::SelectionBrush);
        s.selection_tools.options.brush.pressure_size = false;
        s.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 20. }).unwrap();
        for i in 0..32u64 {
            let y = 40. + (i as f32) * 4.;
            pen_at(&mut s, i * 2 + 1, PenPhase::Down, [40., y]);
            pen_at(&mut s, i * 2 + 2, PenPhase::Up, [50., y]);
        }
        s.frame(1, 1).unwrap();
        assert!(s.painted_selections.busy());

        invoke(&mut s, CommandId::Undo);
        pen_at(&mut s, 200, PenPhase::Down, [120., 300.]);
        pen_at(&mut s, 201, PenPhase::Move, [160., 300.]);
        s.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 60. }).unwrap();
        pen_at(&mut s, 202, PenPhase::Move, [260., 300.]);
        pen_at(&mut s, 203, PenPhase::Up, [320., 300.]);

        let mut tick = 2u64;
        for _ in 0..64 {
            if s.engine.backend().selection_updates.last().is_some_and(|u| u.finish) {
                reply(&mut s, 0x0000_00ff);
            }
            tick += 1;
            s.frame(tick, tick).unwrap();
            if s.deferred_edits.is_empty() && !s.painted_selections.busy() { break; }
        }
        assert!(s.deferred_edits.is_empty() && !s.painted_selections.busy());
        let last_id = s.engine.backend().selection_updates.last().unwrap().id;
        let last_dabs: Vec<layer_render::Dab> = s.engine.backend().selection_updates.iter()
            .filter(|u| u.id == last_id)
            .flat_map(|u| u.dabs.iter().copied())
            .collect();
        let end_dabs: Vec<f32> = last_dabs.iter().filter(|d| d.center.x >= 260.).map(|d| d.radii[0]).collect();
        assert!(!end_dabs.is_empty() && end_dabs.iter().all(|&r| (r - 30.).abs() < 1e-3), "last samples must be 60 wide: {end_dabs:?}");

        let mut lim = session(Platform::Gtk);
        invoke(&mut lim, CommandId::SelectionBrush);
        lim.selection_tools.options.brush.pressure_size = false;
        lim.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 20. }).unwrap();
        for i in 0..32u64 {
            let y = 40. + (i as f32) * 4.;
            pen_at(&mut lim, i * 2 + 1, PenPhase::Down, [40., y]);
            pen_at(&mut lim, i * 2 + 2, PenPhase::Up, [50., y]);
        }
        lim.frame(1, 1).unwrap();

        pen_at(&mut lim, 200, PenPhase::Down, [120., 300.]);
        assert!(lim.live_stroke.is_none(), "refused Down at real limit leaves no live binding");
        lim.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 60. }).unwrap();
        pen_at(&mut lim, 201, PenPhase::Up, [140., 300.]);
        assert!(lim.live_stroke.is_none());

        reply(&mut lim, 0x0000_00ff);
        lim.frame(2, 2).unwrap();
        lim.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 20. }).unwrap();
        pen_at(&mut lim, 210, PenPhase::Down, [120., 360.]);
        pen_at(&mut lim, 211, PenPhase::Move, [180., 360.]);
        lim.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 50. }).unwrap();
        pen_at(&mut lim, 212, PenPhase::Move, [260., 360.]);
        pen_at(&mut lim, 213, PenPhase::Up, [300., 360.]);
        let mut t = 3u64;
        for _ in 0..64 {
            if lim.engine.backend().selection_updates.last().is_some_and(|u| u.finish) {
                reply(&mut lim, 0x0000_00ff);
            }
            t += 1;
            lim.frame(t, t).unwrap();
            if !lim.painted_selections.busy() { break; }
        }
        let next_id = lim.engine.backend().selection_updates.last().unwrap().id;
        let next_dabs: Vec<layer_render::Dab> = lim.engine.backend().selection_updates.iter()
            .filter(|u| u.id == next_id)
            .flat_map(|u| u.dabs.iter().copied())
            .collect();
        assert!(next_dabs.iter().any(|d| d.center.x <= 170. && (d.radii[0] - 10.).abs() < 1e-3));
        assert!(next_dabs.iter().any(|d| d.center.x >= 260. && (d.radii[0] - 25.).abs() < 1e-3));
    }

    fn drain_mask_gestures(s: &mut UiSession<Recorder>, tick: &mut u64, mask_value: u32) {
        for _ in 0..64 {
            if s.engine.backend().selection_updates.last().is_some_and(|u| u.finish)
                && s.painted_selections.busy()
            {
                reply(s, mask_value);
            }
            *tick += 1;
            s.frame(*tick * 10_000_000, *tick * 10_000_000).unwrap();
            if s.deferred_edits.is_empty() && !s.painted_selections.busy() && !s.has_queued_brush_input() {
                break;
            }
        }
    }

    fn mask_dabs_for(s: &UiSession<Recorder>, id: u64) -> Vec<layer_render::Dab> {
        let mut out = Vec::new();
        for u in s.engine.backend().selection_updates.iter().filter(|u| u.id == id) {
            if u.restart { out.clear(); }
            out.extend_from_slice(&u.dabs);
        }
        out
    }

    fn slider_action(id: &str, phase: ContactPhase, value: Option<f32>) -> UiAction {
        UiAction::ToolSettingContact { id: id.into(), phase, value, gesture_id: 0 }
    }

    fn toolbar_slider_ref(s: &mut UiSession<Recorder>, binding: ToolbarNumericBinding) -> crate::ControlRef {
        s.test_controls().resolve_toolbar_slider(binding).unwrap().edit
    }

    fn enter_mask(s: &mut UiSession<Recorder>, saved: bool) -> Option<layer_core::OccurrenceHandle> {
        if saved {
            invoke(s, CommandId::NewSelectionLayer);
            s.engine.document().working.occurrence
        } else {
            invoke(s, CommandId::QuickMask);
            None
        }
    }

    fn prepare_flat_dry_brush(s: &mut UiSession<Recorder>, preset: layer_core::DefaultBrushPreset, size: f32, flow: f32) {
        s.select_brush(preset as u32).unwrap();
        let _ = s.dispatch(UiAction::SetToolSetting { id: "size@pressure".into(), value: 0.0 });
        let _ = s.dispatch(UiAction::SetToolSetting { id: "flow@pressure".into(), value: 0.0 });
        let _ = s.dispatch(UiAction::SetToolSetting { id: "opacity@pressure".into(), value: 0.0 });
        let _ = s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 });
        s.dispatch(UiAction::SetBrushSize { value: size }).unwrap();
        s.dispatch(UiAction::SetBrushStrength { value: flow }).unwrap();
    }

    #[test]
    fn mask_live_size_and_strength_prefix_silence_taper_and_cutoff() {
        for saved in [false, true] {
            let run_unchanged = |hold_motionless: bool| {
                let mut s = session(Platform::Gtk);
                prepare_flat_dry_brush(&mut s, layer_core::DefaultBrushPreset::Airbrush, 12.0, 0.25);
                let occ = enter_mask(&mut s, saved);
                let sz = toolbar_slider_ref(&mut s, ToolbarNumericBinding::BrushSize);
                let cid = UiSession::<Recorder>::test_contact_id(10);
                if hold_motionless {
                    assert!(s.dispatch(ControlInput::down(sz, cid, s.state.phone.turn_generation, slider_action("size", ContactPhase::Down, None))).unwrap().control_admitted);
                }
                pen_at(&mut s, 1, PenPhase::Down, [60., 160.]);
                pen_at(&mut s, 2, PenPhase::Move, [160., 160.]);
                pen_at(&mut s, 3, PenPhase::Move, [260., 160.]);
                pen_at(&mut s, 4, PenPhase::Up, [320., 160.]);
                if hold_motionless {
                    assert!(s.dispatch(ControlInput::up(cid, slider_action("size", ContactPhase::Up, None))).unwrap().control_admitted);
                }
                let mut tick = 1;
                s.frame(10_000_000, 10_000_000).unwrap();
                let u = s.engine.backend().selection_updates.last().unwrap().clone();
                let dabs = mask_dabs_for(&s, u.id);
                drain_mask_gestures(&mut s, &mut tick, 0x0000_00ff);
                let coverage = match occ {
                    Some(id) => Some(s.engine.document().saved_selection(id).unwrap()),
                    None => s.engine.document().working.selection.clone(),
                };
                (dabs, u.mode, u.opacity.to_bits(), u.gray.to_bits(), u.finish, u.restart, coverage, s.engine.undo_len(), s.engine.redo_len(), s.engine.checkpoint())
            };
            assert_eq!(run_unchanged(true), run_unchanged(false), "saved={saved}: motionless control matches baseline");

            let run_moving = |delayed: bool| {
                let mut s = session(Platform::Gtk);
                prepare_flat_dry_brush(&mut s, layer_core::DefaultBrushPreset::Airbrush, 12.0, 0.25);
                enter_mask(&mut s, saved);
                let mut tick = 1;
                let mut prev_id = 0;
                if delayed {
                    pen_at(&mut s, 1, PenPhase::Down, [40., 40.]);
                    pen_at(&mut s, 2, PenPhase::Up, [50., 40.]);
                    s.frame(10_000_000, 10_000_000).unwrap();
                    prev_id = s.engine.backend().selection_updates.last().unwrap().id;
                    invoke(&mut s, CommandId::Undo);
                }
                let sz = toolbar_slider_ref(&mut s, ToolbarNumericBinding::BrushSize);
                let fl = toolbar_slider_ref(&mut s, ToolbarNumericBinding::BrushStrength);
                let c_sz = UiSession::<Recorder>::test_contact_id(21);
                let c_fl = UiSession::<Recorder>::test_contact_id(22);
                pen_at(&mut s, 10, PenPhase::Down, [40., 220.]);
                pen_at(&mut s, 11, PenPhase::Move, [120., 220.]);
                assert!(s.dispatch(ControlInput::down(sz, c_sz, s.state.phone.turn_generation, slider_action("size", ContactPhase::Down, Some(12.0)))).unwrap().control_admitted);
                assert!(s.dispatch(ControlInput::moved(c_sz, slider_action("size", ContactPhase::Move, Some(64.0)))).unwrap().control_admitted);
                assert!(s.dispatch(ControlInput::up(c_sz, slider_action("size", ContactPhase::Up, Some(64.0)))).unwrap().control_admitted);
                pen_at(&mut s, 12, PenPhase::Move, [180., 220.]);
                pen_at(&mut s, 13, PenPhase::Move, [260., 220.]);
                assert!(s.dispatch(ControlInput::down(fl, c_fl, s.state.phone.turn_generation, slider_action("flow", ContactPhase::Down, Some(0.25)))).unwrap().control_admitted);
                assert!(s.dispatch(ControlInput::moved(c_fl, slider_action("flow", ContactPhase::Move, Some(1.0)))).unwrap().control_admitted);
                pen_at(&mut s, 14, PenPhase::Move, [320., 220.]);
                pen_at(&mut s, 15, PenPhase::Move, [400., 220.]);
                assert!(s.dispatch(ControlInput::moved(c_fl, slider_action("flow", ContactPhase::Move, Some(0.0)))).unwrap().control_admitted);
                pen_at(&mut s, 16, PenPhase::Move, [460., 220.]);
                pen_at(&mut s, 17, PenPhase::Move, [540., 220.]);
                assert!(s.dispatch(ControlInput::moved(c_fl, slider_action("flow", ContactPhase::Move, Some(0.25)))).unwrap().control_admitted);
                assert!(s.dispatch(ControlInput::up(c_fl, slider_action("flow", ContactPhase::Up, Some(0.25)))).unwrap().control_admitted);
                pen_at(&mut s, 18, PenPhase::Move, [600., 220.]);
                pen_at(&mut s, 19, PenPhase::Up, [680., 220.]);
                drain_mask_gestures(&mut s, &mut tick, 0x0000_00ff);
                let id = s.engine.backend().selection_updates.iter().rev().find(|u| u.id != prev_id).unwrap().id;
                mask_dabs_for(&s, id)
            };
            let imm = run_moving(false);
            let del = run_moving(true);
            let sig = |v: &[layer_render::Dab]| v.iter().map(|d| (d.center.x.to_bits(), d.center.y.to_bits(), d.radii[0].to_bits(), d.flow.to_bits())).collect::<Vec<_>>();
            assert_eq!(sig(&del), sig(&imm), "saved={saved}: delayed matches immediate");
            let prefix: Vec<_> = imm.iter().filter(|d| d.center.x <= 115.).collect();
            let grown: Vec<_> = imm.iter().filter(|d| d.center.x >= 185. && d.center.x <= 255.).collect();
            let loud: Vec<_> = imm.iter().filter(|d| d.center.x >= 325. && d.center.x <= 395.).collect();
            let silent: Vec<_> = imm.iter().filter(|d| d.center.x >= 465. && d.center.x <= 535.).collect();
            let resumed: Vec<_> = imm.iter().filter(|d| d.center.x >= 605. && d.center.x <= 675.).collect();
            assert!(!prefix.is_empty() && prefix.iter().all(|d| (d.radii[0] - 6.0).abs() < 0.2 && (d.flow - 0.25).abs() < 0.02), "saved={saved} prefix");
            assert!(!grown.is_empty() && grown.iter().all(|d| (d.radii[0] - 32.0).abs() < 0.5 && (d.flow - 0.25).abs() < 0.02), "saved={saved} grown");
            assert!(!loud.is_empty() && loud.iter().all(|d| (d.radii[0] - 32.0).abs() < 0.5 && (d.flow - 1.0).abs() < 0.02), "saved={saved} loud");
            assert!(silent.is_empty() || silent.iter().all(|d| d.flow <= 1e-4), "saved={saved} silent: {silent:?}");
            assert!(!resumed.is_empty() && resumed.iter().all(|d| (d.radii[0] - 32.0).abs() < 0.5 && (d.flow - 0.25).abs() < 0.02), "saved={saved} resumed");

            let run_taper = |delayed: bool| {
                let mut s = session(Platform::Gtk);
                s.select_brush(layer_core::DefaultBrushPreset::GPen as u32).unwrap();
                assert!(s.command(CommandId::TaperFixed).enabled);
                invoke(&mut s, CommandId::TaperFixed);
                s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
                s.dispatch(UiAction::SetBrushSize { value: 12.0 }).unwrap();
                enter_mask(&mut s, saved);
                let mut tick = 1;
                let mut prev_id = 0;
                if delayed {
                    pen_at(&mut s, 1, PenPhase::Down, [40., 40.]);
                    pen_at(&mut s, 2, PenPhase::Up, [50., 40.]);
                    s.frame(10_000_000, 10_000_000).unwrap();
                    prev_id = s.engine.backend().selection_updates.last().unwrap().id;
                    invoke(&mut s, CommandId::Undo);
                }
                let sz = toolbar_slider_ref(&mut s, ToolbarNumericBinding::BrushSize);
                let cid = UiSession::<Recorder>::test_contact_id(25);
                pen_at(&mut s, 10, PenPhase::Down, [60., 220.]);
                pen_at(&mut s, 11, PenPhase::Move, [160., 220.]);
                assert!(s.dispatch(ControlInput::down(sz, cid, s.state.phone.turn_generation, slider_action("size", ContactPhase::Down, Some(12.0)))).unwrap().control_admitted);
                assert!(s.dispatch(ControlInput::moved(cid, slider_action("size", ContactPhase::Move, Some(64.0)))).unwrap().control_admitted);
                pen_at(&mut s, 12, PenPhase::Move, [280., 220.]);
                pen_at(&mut s, 13, PenPhase::Up, [380., 220.]);
                assert!(s.dispatch(ControlInput::up(cid, slider_action("size", ContactPhase::Up, Some(64.0)))).unwrap().control_admitted);
                drain_mask_gestures(&mut s, &mut tick, 0x0000_00ff);
                let updates: Vec<_> = s.engine.backend().selection_updates.iter().filter(|u| u.id != prev_id).collect();
                assert!(updates.iter().any(|u| u.restart && u.finish), "saved={saved} delayed={delayed} tapered replay");
                let id = updates.last().unwrap().id;
                mask_dabs_for(&s, id)
            };
            let t_imm = run_taper(false);
            let t_del = run_taper(true);
            assert_eq!(sig(&t_del), sig(&t_imm), "saved={saved}: tapered delayed matches immediate");
            assert!(t_imm.iter().any(|d| d.center.x >= 240. && d.radii[0] > 20.0));
        }

        let mut cutoff = session(Platform::Gtk);
        prepare_flat_dry_brush(&mut cutoff, layer_core::DefaultBrushPreset::DryScumble, 12.0, 0.25);
        assert!(cutoff.engine.configured_brush().has_strength_scaled_cutoff());
        invoke(&mut cutoff, CommandId::QuickMask);
        let c_sz = toolbar_slider_ref(&mut cutoff, ToolbarNumericBinding::BrushSize);
        let c_fl = toolbar_slider_ref(&mut cutoff, ToolbarNumericBinding::BrushStrength);
        let id_sz = UiSession::<Recorder>::test_contact_id(31);
        let id_fl = UiSession::<Recorder>::test_contact_id(32);
        pen_at(&mut cutoff, 1, PenPhase::Down, [60., 200.]);
        pen_at(&mut cutoff, 2, PenPhase::Move, [140., 200.]);
        assert!(cutoff.dispatch(ControlInput::down(c_sz, id_sz, cutoff.state.phone.turn_generation, slider_action("size", ContactPhase::Down, Some(12.0)))).unwrap().control_admitted);
        assert!(cutoff.dispatch(ControlInput::moved(id_sz, slider_action("size", ContactPhase::Move, Some(64.0)))).unwrap().control_admitted);
        assert!(cutoff.dispatch(ControlInput::down(c_fl, id_fl, cutoff.state.phone.turn_generation, slider_action("flow", ContactPhase::Down, Some(0.25)))).unwrap().control_admitted);
        assert!(cutoff.dispatch(ControlInput::moved(id_fl, slider_action("flow", ContactPhase::Move, Some(1.0)))).unwrap().control_admitted);
        pen_at(&mut cutoff, 3, PenPhase::Move, [280., 200.]);
        pen_at(&mut cutoff, 4, PenPhase::Up, [340., 200.]);
        assert!(cutoff.dispatch(ControlInput::up(id_sz, slider_action("size", ContactPhase::Up, Some(64.0)))).unwrap().control_admitted);
        assert!(cutoff.dispatch(ControlInput::up(id_fl, slider_action("flow", ContactPhase::Up, Some(1.0)))).unwrap().control_admitted);
        let mut tick = 1;
        drain_mask_gestures(&mut cutoff, &mut tick, 0x0000_00ff);
        let cutoff_dabs = mask_dabs_for(&cutoff, cutoff.engine.backend().selection_updates.last().unwrap().id);
        let c_start: Vec<_> = cutoff_dabs.iter().filter(|d| d.center.x <= 130.).collect();
        let c_end: Vec<_> = cutoff_dabs.iter().filter(|d| d.center.x >= 260.).collect();
        assert!(!c_start.is_empty() && !c_end.is_empty());
        assert!(c_end.iter().all(|d| d.radii[0] > 20.0), "cutoff parent still grows size");
        assert!(c_end.iter().all(|d| (d.flow - c_start[0].flow).abs() < 0.02), "cutoff parent holds strength fixed");

        let mut child = session(Platform::Gtk);
        prepare_flat_dry_brush(&mut child, layer_core::DefaultBrushPreset::Airbrush, 12.0, 0.25);
        child.dispatch(UiAction::SetToolSetting { id: "second_mode".into(), value: 1.0 }).unwrap();
        let mut with_child = child.engine.configured_brush().clone();
        assert!(!with_child.has_strength_scaled_cutoff());
        let sec = with_child.second_brush.as_mut().unwrap();
        sec.brush.rendering.accumulation = layer_core::BrushAccumulation::Uniform;
        sec.brush.shape.amplitude_law = layer_core::AmplitudeLaw::Symmetric;
        sec.brush.rendering.alpha_threshold = 0.5;
        assert!(sec.brush.has_strength_scaled_cutoff());
        child.engine.set_brush(with_child).unwrap();
        invoke(&mut child, CommandId::QuickMask);
        let fl_ref = toolbar_slider_ref(&mut child, ToolbarNumericBinding::BrushStrength);
        let id_cfl = UiSession::<Recorder>::test_contact_id(33);
        pen_at(&mut child, 1, PenPhase::Down, [60., 200.]);
        pen_at(&mut child, 2, PenPhase::Move, [140., 200.]);
        assert!(child.dispatch(ControlInput::down(fl_ref, id_cfl, child.state.phone.turn_generation, slider_action("flow", ContactPhase::Down, Some(0.25)))).unwrap().control_admitted);
        assert!(child.dispatch(ControlInput::moved(id_cfl, slider_action("flow", ContactPhase::Move, Some(1.0)))).unwrap().control_admitted);
        pen_at(&mut child, 3, PenPhase::Move, [260., 200.]);
        pen_at(&mut child, 4, PenPhase::Up, [320., 200.]);
        assert!(child.dispatch(ControlInput::up(id_cfl, slider_action("flow", ContactPhase::Up, Some(1.0)))).unwrap().control_admitted);
        let mut tick = 1;
        drain_mask_gestures(&mut child, &mut tick, 0x0000_00ff);
        let child_dabs = mask_dabs_for(&child, child.engine.backend().selection_updates.last().unwrap().id);
        assert!(child_dabs.iter().any(|d| d.center.x <= 130. && (d.flow - 0.25).abs() < 0.02));
        assert!(child_dabs.iter().any(|d| d.center.x >= 240. && (d.flow - 1.0).abs() < 0.02), "discarded cutoff child allows parent strength live edit");
    }

    #[test]
    fn mask_live_controls_finger_pen_orders_cancel_duplicate_edit_last_stroke() {
        for finger_first in [false, true] {
            for finger_lifts_first in [false, true] {
                let mut s = session(Platform::Gtk);
                prepare_flat_dry_brush(&mut s, layer_core::DefaultBrushPreset::Airbrush, 12.0, 0.5);
                invoke(&mut s, CommandId::QuickMask);
                let sz = toolbar_slider_ref(&mut s, ToolbarNumericBinding::BrushSize);
                let cid = UiSession::<Recorder>::test_contact_id(40);
                if finger_first {
                    assert!(s.dispatch(ControlInput::down(sz, cid, s.state.phone.turn_generation, slider_action("size", ContactPhase::Down, Some(12.0)))).unwrap().control_admitted);
                    pen_at(&mut s, 1, PenPhase::Down, [60., 200.]);
                } else {
                    pen_at(&mut s, 1, PenPhase::Down, [60., 200.]);
                    assert!(s.dispatch(ControlInput::down(sz, cid, s.state.phone.turn_generation, slider_action("size", ContactPhase::Down, Some(12.0)))).unwrap().control_admitted);
                }
                pen_at(&mut s, 2, PenPhase::Move, [140., 200.]);
                assert!(s.dispatch(ControlInput::moved(cid, slider_action("size", ContactPhase::Move, Some(56.0)))).unwrap().control_admitted);
                pen_at(&mut s, 3, PenPhase::Move, [260., 200.]);
                if finger_lifts_first {
                    assert!(s.dispatch(ControlInput::up(cid, slider_action("size", ContactPhase::Up, Some(56.0)))).unwrap().control_admitted);
                    pen_at(&mut s, 4, PenPhase::Up, [320., 200.]);
                } else {
                    pen_at(&mut s, 4, PenPhase::Up, [320., 200.]);
                    assert!(s.dispatch(ControlInput::moved(cid, slider_action("size", ContactPhase::Move, Some(80.0)))).unwrap().control_admitted);
                    assert!(s.dispatch(ControlInput::up(cid, slider_action("size", ContactPhase::Up, Some(80.0)))).unwrap().control_admitted);
                }
                let mut tick = 1;
                drain_mask_gestures(&mut s, &mut tick, 0x0000_00ff);
                let dabs = mask_dabs_for(&s, s.engine.backend().selection_updates.last().unwrap().id);
                assert!(dabs.iter().any(|d| d.center.x <= 130. && (d.radii[0] - 6.0).abs() < 0.2), "ff={finger_first} flf={finger_lifts_first} start");
                assert!(dabs.iter().any(|d| d.center.x >= 240. && (d.radii[0] - 28.0).abs() < 0.5), "ff={finger_first} flf={finger_lifts_first} moved");
                assert!(dabs.iter().all(|d| d.radii[0] < 35.0), "ff={finger_first} flf={finger_lifts_first}: move after pen Up stays out");
            }
        }

        for delayed in [false, true] {
            let mut s = session(Platform::Gtk);
            prepare_flat_dry_brush(&mut s, layer_core::DefaultBrushPreset::Airbrush, 12.0, 0.25);
            invoke(&mut s, CommandId::NewSelectionLayer);
            let mut tick = 1;
            let mut prev_id = 0;
            if delayed {
                pen_at(&mut s, 1, PenPhase::Down, [40., 40.]);
                pen_at(&mut s, 2, PenPhase::Up, [50., 40.]);
                s.frame(10_000_000, 10_000_000).unwrap();
                prev_id = s.engine.backend().selection_updates.last().unwrap().id;
                invoke(&mut s, CommandId::Undo);
            }
            let sz = toolbar_slider_ref(&mut s, ToolbarNumericBinding::BrushSize);
            let fl = toolbar_slider_ref(&mut s, ToolbarNumericBinding::BrushStrength);
            let c_sz = UiSession::<Recorder>::test_contact_id(51);
            let c_dup = UiSession::<Recorder>::test_contact_id(52);
            let c_fl = UiSession::<Recorder>::test_contact_id(53);
            pen_at(&mut s, 10, PenPhase::Down, [60., 220.]);
            pen_at(&mut s, 11, PenPhase::Move, [140., 220.]);
            assert!(s.dispatch(ControlInput::down(sz, c_sz, s.state.phone.turn_generation, slider_action("size", ContactPhase::Down, Some(12.0)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::down(fl, c_fl, s.state.phone.turn_generation, slider_action("flow", ContactPhase::Down, Some(0.25)))).unwrap().control_admitted);
            assert!(!s.dispatch(ControlInput::down(sz, c_dup, s.state.phone.turn_generation, slider_action("size", ContactPhase::Down, Some(90.0)))).unwrap().control_admitted, "delayed={delayed}: duplicate Size owner rejected");
            assert!(s.dispatch(ControlInput::moved(c_sz, slider_action("size", ContactPhase::Move, Some(60.0)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::moved(c_fl, slider_action("flow", ContactPhase::Move, Some(0.8)))).unwrap().control_admitted);
            pen_at(&mut s, 12, PenPhase::Move, [260., 220.]);
            assert!(s.dispatch(ControlInput::cancel(c_sz)).unwrap().control_admitted);
            pen_at(&mut s, 13, PenPhase::Move, [380., 220.]);
            assert!(s.dispatch(ControlInput::lost(c_fl)).unwrap().control_admitted);
            pen_at(&mut s, 14, PenPhase::Up, [440., 220.]);
            drain_mask_gestures(&mut s, &mut tick, 0x0000_00ff);
            let id = s.engine.backend().selection_updates.iter().rev().find(|u| u.id != prev_id).unwrap().id;
            let dabs = mask_dabs_for(&s, id);
            assert!(dabs.iter().any(|d| d.center.x >= 210. && d.center.x <= 265. && (d.radii[0] - 30.0).abs() < 0.5 && (d.flow - 0.8).abs() < 0.03), "delayed={delayed}: both held");
            assert!(dabs.iter().any(|d| d.center.x >= 340. && d.center.x <= 390. && (d.radii[0] - 6.0).abs() < 0.3 && (d.flow - 0.8).abs() < 0.03), "delayed={delayed}: size canceled while strength stayed");
            assert!(!s.has_held_edit(), "delayed={delayed}: lost ended remaining preview");
        }

        let gpen = layer_core::DefaultBrushPreset::GPen as u32;
        for (finger_first, queue_flow_first) in [(false, false), (true, false), (true, true)] {
            let mut s = session(Platform::Gtk);
            prepare_flat_dry_brush(&mut s, layer_core::DefaultBrushPreset::GPen, 12.0, 0.5);
            s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
            invoke(&mut s, CommandId::EditLastStroke);
            let sz_art = toolbar_slider_ref(&mut s, ToolbarNumericBinding::BrushSize);
            let c_art = UiSession::<Recorder>::test_contact_id(60);
            assert!(s.dispatch(ControlInput::down(sz_art, c_art, s.state.phone.turn_generation, slider_action("size", ContactPhase::Down, Some(12.0)))).unwrap().control_admitted);
            pen_at(&mut s, 1, PenPhase::Down, [60., 360.]);
            pen_at(&mut s, 2, PenPhase::Move, [140., 360.]);
            assert!(s.dispatch(ControlInput::moved(c_art, slider_action("size", ContactPhase::Move, Some(50.0)))).unwrap().control_admitted);
            pen_at(&mut s, 3, PenPhase::Move, [220., 360.]);
            assert!(s.dispatch(ControlInput::moved(c_art, slider_action("size", ContactPhase::Move, Some(12.0)))).unwrap().control_admitted);
            pen_at(&mut s, 4, PenPhase::Up, [280., 360.]);
            assert!(s.dispatch(ControlInput::up(c_art, slider_action("size", ContactPhase::Up, Some(12.0)))).unwrap().control_admitted);
            for t in 1u64..10 { s.frame(t * 10_000_000, t * 10_000_000).unwrap(); }
            assert_eq!(s.engine.live_edit_preset_id(), Some(gpen));
            assert!((s.shown_setting_value("size").unwrap() - 12.0).abs() < 0.5);
            assert!(s.engine.backend().recorded_dabs.iter().any(|d| d.radii[0] >= 24.5));
            let art_doc = s.engine.document().clone();
            let art_checkpoint = s.engine.checkpoint();
            let art_undo = s.engine.undo_len();
            s.engine.backend_mut().recorded_dabs.clear();

            invoke(&mut s, CommandId::QuickMask);
            let mut tick = 20;
            let mut prev_id = 0;
            if queue_flow_first {
                pen_at(&mut s, 20, PenPhase::Down, [40., 40.]);
                pen_at(&mut s, 21, PenPhase::Up, [50., 40.]);
                s.frame(tick * 10_000_000, tick * 10_000_000).unwrap();
                prev_id = s.engine.backend().selection_updates.last().unwrap().id;
                invoke(&mut s, CommandId::Undo);
                let fl_m = toolbar_slider_ref(&mut s, ToolbarNumericBinding::BrushStrength);
                let c_fl = UiSession::<Recorder>::test_contact_id(601);
                assert!(s.dispatch(ControlInput::down(fl_m, c_fl, s.state.phone.turn_generation, slider_action("flow", ContactPhase::Down, Some(0.5)))).unwrap().control_admitted);
                assert!(s.dispatch(ControlInput::moved(c_fl, slider_action("flow", ContactPhase::Move, Some(0.9)))).unwrap().control_admitted);
                assert!(s.dispatch(ControlInput::up(c_fl, slider_action("flow", ContactPhase::Up, Some(0.9)))).unwrap().control_admitted);
            }
            let sz_m = toolbar_slider_ref(&mut s, ToolbarNumericBinding::BrushSize);
            let c_m = UiSession::<Recorder>::test_contact_id(610);
            if finger_first {
                assert!(s.dispatch(ControlInput::down(sz_m, c_m, s.state.phone.turn_generation, slider_action("size", ContactPhase::Down, None))).unwrap().control_admitted);
                pen_at(&mut s, 30, PenPhase::Down, [80., 180.]);
            } else {
                pen_at(&mut s, 30, PenPhase::Down, [80., 180.]);
                assert!(s.dispatch(ControlInput::down(sz_m, c_m, s.state.phone.turn_generation, slider_action("size", ContactPhase::Down, None))).unwrap().control_admitted);
            }
            pen_at(&mut s, 31, PenPhase::Move, [160., 180.]);
            assert!(s.dispatch(ControlInput::moved(c_m, slider_action("size", ContactPhase::Move, Some(44.0)))).unwrap().control_admitted);
            pen_at(&mut s, 32, PenPhase::Move, [260., 180.]);
            pen_at(&mut s, 33, PenPhase::Up, [320., 180.]);
            assert!(s.dispatch(ControlInput::up(c_m, slider_action("size", ContactPhase::Up, Some(44.0)))).unwrap().control_admitted);
            drain_mask_gestures(&mut s, &mut tick, 0x0000_00ff);

            let id = s.engine.backend().selection_updates.iter().rev().find(|u| u.id != prev_id).unwrap().id;
            let dabs = mask_dabs_for(&s, id);
            assert!(dabs.iter().any(|d| d.center.x <= 130. && (d.radii[0] - 6.0).abs() < 0.3), "ff={finger_first} qf={queue_flow_first}: first dab must not use artwork peak 50");
            assert!(dabs.iter().any(|d| d.center.x >= 240. && (d.radii[0] - 22.0).abs() < 0.5), "ff={finger_first} qf={queue_flow_first}: moved to 44");
            if queue_flow_first {
                assert!(dabs.iter().all(|d| (d.flow - 0.9).abs() < 0.05), "queued Strength applies to first dab too");
            }
            assert!(s.engine.backend().recorded_dabs.is_empty(), "no artwork dabs while painting mask");
            assert_live_artwork_eq(s.engine.document(), &art_doc);
            assert_eq!(s.engine.checkpoint(), art_checkpoint);
            assert_eq!(s.engine.undo_len(), art_undo + 1);

            pen_at(&mut s, 40, PenPhase::Down, [80., 260.]);
            pen_at(&mut s, 41, PenPhase::Up, [140., 260.]);
            drain_mask_gestures(&mut s, &mut tick, 0x0000_00ff);
            let next_id = s.engine.backend().selection_updates.last().unwrap().id;
            let next_dabs = mask_dabs_for(&s, next_id);
            assert!(next_dabs.iter().all(|d| (d.radii[0] - 22.0).abs() < 0.5), "next stroke keeps committed 44px size");
        }
    }

    #[test]
    fn mask_live_controls_rename_delay_lock_cancel_and_command_order() {
        use crate::{BrushLibraryAction, BubbleAction, BubbleGrab, LibraryKey, ManagedWorkspace, ToolbarControl};

        for (kept, cancel_instead) in [(true, false), (false, false), (true, true)] {
            let mut s = session(Platform::Gtk);
            prepare_flat_dry_brush(&mut s, layer_core::DefaultBrushPreset::Airbrush, 12.0, 0.5);
            s.configure_workspace_manager(ManagedWorkspace {
                id: "test".into(), name: "Painting".into(), baseline: durable_layout(&s.state.workspace.layout),
                switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: Vec::new(),
            }).unwrap();
            invoke(&mut s, CommandId::QuickMask);
            s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Desk".into() } }).unwrap();
            let sz = toolbar_slider_ref(&mut s, ToolbarNumericBinding::BrushSize);
            let cid = UiSession::<Recorder>::test_contact_id(70);
            pen_at(&mut s, 1, PenPhase::Down, [60., 180.]);
            pen_at(&mut s, 2, PenPhase::Move, [140., 180.]);
            assert!(s.dispatch(ControlInput::down(sz, cid, s.state.phone.turn_generation, slider_action("size", ContactPhase::Down, Some(12.0)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::moved(cid, slider_action("size", ContactPhase::Move, Some(40.0)))).unwrap().control_admitted);
            pen_at(&mut s, 3, PenPhase::Move, [240., 180.]);
            if cancel_instead {
                assert!(s.dispatch(ControlInput::cancel(cid)).unwrap().control_admitted);
            } else {
                assert!(s.dispatch(ControlInput::up(cid, slider_action("size", ContactPhase::Up, Some(64.0)))).unwrap().control_admitted);
            }
            pen_at(&mut s, 4, PenPhase::Move, [360., 180.]);
            s.frame(20_000_000, 20_000_000).unwrap();
            let op = s.state.requests.iter().rev().find_map(|r| match &r.kind {
                HostRequestKind::Workspace { command: crate::WorkspaceCommand::BrushLibraryOp { op } } => Some(op.clone()),
                _ => None,
            }).unwrap();
            if kept {
                let loc = s.localization().clone();
                let receipt = op.apply(&mut s.tools.snapshot(), &mut s.state.tool_slots.clone(), &loc).unwrap();
                s.apply_accepted_brush_op(None, None, receipt).unwrap();
            } else {
                s.finish_rejected_brush_op(op.history_step_id());
            }
            pen_at(&mut s, 5, PenPhase::Move, [460., 180.]);
            pen_at(&mut s, 6, PenPhase::Up, [520., 180.]);
            let mut tick = 4;
            drain_mask_gestures(&mut s, &mut tick, 0x0000_00ff);
            let dabs = mask_dabs_for(&s, s.engine.backend().selection_updates.last().unwrap().id);
            let after_end: Vec<_> = dabs.iter().filter(|d| d.center.x >= 365. && d.center.x <= 500.).collect();
            let expected_r = if cancel_instead { 6.0 } else { 32.0 };
            assert!(!after_end.is_empty() && after_end.iter().all(|d| (d.radii[0] - expected_r).abs() < 0.5), "kept={kept} cancel={cancel_instead}: {after_end:?}");
        }

        for size_first in [true, false] {
            let mut s = session(Platform::Gtk);
            prepare_flat_dry_brush(&mut s, layer_core::DefaultBrushPreset::Airbrush, 12.0, 0.25);
            let panel = s.layout([960., 720.]).groups.iter().flat_map(|g| g.panels.clone()).find(|p| p.kind() == crate::PanelKind::Tiles).unwrap();
            let tile_id = s.try_mutate_session(|m| {
                m.workspace.layout.insert_tools(panel, None, &[ToolbarControl::ColorPicker])?;
                Ok(m.workspace.layout.panels.iter().find_map(|cfg| {
                    let crate::PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
                    (cfg.id == panel).then(|| tiles.last().map(|t| t.id)).flatten()
                }).unwrap())
            }).unwrap();
            for (phase, position) in [(ContactPhase::Down, [40., 40.]), (ContactPhase::Move, [520., 360.]), (ContactPhase::Up, [520., 360.])] {
                s.dispatch(UiAction::Bubble { action: BubbleAction::Drag {
                    grab: BubbleGrab::Tile { panel, tile: tile_id }, phase, position, viewport: [960., 720.], velocity: None, drop_under: crate::DropSurface::Canvas,
                } }).unwrap();
            }
            invoke(&mut s, CommandId::QuickMask);
            let b = s.bubbles().into_iter().find(|b| b.kind == crate::BubbleKind::Controls).unwrap();
            let size_arc = b.rings.iter().find(|r| r.setting == "size" && r.enabled).unwrap().arc;
            let flow_arc = b.rings.iter().find(|r| r.setting == "flow" && r.enabled).unwrap().arc;
            let frac = |id: &str, target: f64| {
                let n = &s.state.tool_settings.iter().find(|f| f.id == id).unwrap().numeric;
                n.resolve(target, crate::NumericOperation::Format).unwrap().fill as f32
            };
            let p_sz = size_arc.point(frac("size", 52.0));
            let p_fl = flow_arc.point(frac("flow", 0.9));

            pen_at(&mut s, 1, PenPhase::Down, [40., 40.]);
            pen_at(&mut s, 2, PenPhase::Up, [50., 40.]);
            s.frame(10_000_000, 10_000_000).unwrap();
            let first_id = s.engine.backend().selection_updates.last().unwrap().id;
            invoke(&mut s, CommandId::Undo);
            pen_at(&mut s, 10, PenPhase::Down, [60., 220.]);
            pen_at(&mut s, 11, PenPhase::Move, [140., 220.]);
            let c1 = UiSession::<Recorder>::test_contact_id(81);
            let c2 = UiSession::<Recorder>::test_contact_id(82);
            let send_ring = |s: &mut UiSession<Recorder>, cid, p| {
                s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id: b.id, phase: ContactPhase::Down, position: p, contact: Some(cid) } }).unwrap();
                s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id: b.id, phase: ContactPhase::Up, position: p, contact: Some(cid) } }).unwrap();
            };
            if size_first {
                send_ring(&mut s, c1, p_sz);
                pen_at(&mut s, 12, PenPhase::Move, [260., 220.]);
                send_ring(&mut s, c2, p_fl);
            } else {
                send_ring(&mut s, c1, p_fl);
                pen_at(&mut s, 12, PenPhase::Move, [260., 220.]);
                send_ring(&mut s, c2, p_sz);
            }
            pen_at(&mut s, 13, PenPhase::Move, [380., 220.]);
            pen_at(&mut s, 14, PenPhase::Up, [440., 220.]);
            let mut tick = 2;
            drain_mask_gestures(&mut s, &mut tick, 0x0000_00ff);
            let id = s.engine.backend().selection_updates.iter().rev().find(|u| u.id != first_id).unwrap().id;
            let dabs = mask_dabs_for(&s, id);
            assert!(dabs.iter().any(|d| d.center.x <= 130. && (d.radii[0] - 6.0).abs() < 0.3 && (d.flow - 0.25).abs() < 0.03), "size_first={size_first} prefix");
            assert!(dabs.iter().any(|d| d.center.x >= 350. && (d.radii[0] - 26.0).abs() < 1.5 && (d.flow - 0.9).abs() < 0.05), "size_first={size_first} end");
        }

        let mut locked_s = session(Platform::Gtk);
        prepare_flat_dry_brush(&mut locked_s, layer_core::DefaultBrushPreset::Airbrush, 12.0, 0.5);
        let saved_occ = enter_mask(&mut locked_s, true).unwrap();
        let tok = crate::session::occurrence_token(saved_occ);
        pen_at(&mut locked_s, 1, PenPhase::Down, [40., 40.]);
        pen_at(&mut locked_s, 2, PenPhase::Up, [50., 40.]);
        locked_s.frame(10_000_000, 10_000_000).unwrap();
        let g1 = locked_s.engine.backend().selection_updates.last().unwrap().id;
        let sz_ref = toolbar_slider_ref(&mut locked_s, ToolbarNumericBinding::BrushSize);
        let c_lock = UiSession::<Recorder>::test_contact_id(90);
        locked_s.dispatch(UiAction::Layer { action: LayerAction::Lock { id: tok, value: true } }).unwrap();
        pen_at(&mut locked_s, 10, PenPhase::Down, [80., 180.]);
        pen_at(&mut locked_s, 11, PenPhase::Move, [160., 180.]);
        assert!(locked_s.dispatch(ControlInput::down(sz_ref, c_lock, locked_s.state.phone.turn_generation, slider_action("size", ContactPhase::Down, Some(12.0)))).unwrap().control_admitted);
        assert!(locked_s.dispatch(ControlInput::up(c_lock, slider_action("size", ContactPhase::Up, Some(48.0)))).unwrap().control_admitted);
        pen_at(&mut locked_s, 12, PenPhase::Up, [220., 180.]);
        let mut tick = 2;
        drain_mask_gestures(&mut locked_s, &mut tick, 0x0000_00ff);
        assert_eq!(locked_s.engine.backend().selection_updates.last().unwrap().id, g1, "locked layer refuses queued stroke");
        assert!(locked_s.live_stroke.is_none());
        assert!((locked_s.state.brush.diameter - 48.0).abs() < 0.5, "stale tail updates setting only");

        locked_s.dispatch(UiAction::SetBrushSize { value: 12.0 }).unwrap();
        assert!(locked_s.engine.document().is_locked(saved_occ));
        let other_saved = enter_mask(&mut locked_s, true).unwrap();
        assert_ne!(other_saved, saved_occ);
        pen_at(&mut locked_s, 20, PenPhase::Down, [40., 40.]);
        pen_at(&mut locked_s, 21, PenPhase::Up, [50., 40.]);
        locked_s.frame(tick * 10_000_000, tick * 10_000_000).unwrap();
        let g2 = locked_s.engine.backend().selection_updates.last().unwrap().id;
        locked_s.dispatch(UiAction::Layer { action: LayerAction::Select { id: tok, mask: false } }).unwrap();
        locked_s.dispatch(UiAction::Layer { action: LayerAction::Lock { id: tok, value: false } }).unwrap();
        pen_at(&mut locked_s, 30, PenPhase::Down, [80., 220.]);
        pen_at(&mut locked_s, 31, PenPhase::Move, [160., 220.]);
        locked_s.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(12.0), gesture_id: 91 }).unwrap();
        locked_s.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Up, value: Some(60.0), gesture_id: 91 }).unwrap();
        pen_at(&mut locked_s, 32, PenPhase::Move, [280., 220.]);
        pen_at(&mut locked_s, 33, PenPhase::Up, [340., 220.]);
        drain_mask_gestures(&mut locked_s, &mut tick, 0x0000_00ff);
        let g3 = locked_s.engine.backend().selection_updates.last().unwrap().id;
        assert_ne!(g3, g2, "queued unlock before Down admits stroke");
        assert_eq!(locked_s.selection_masks.target(), Some(layer_core::SelectionTarget::Saved(saved_occ)));
        assert!(!locked_s.engine.document().is_locked(saved_occ));
        let g3_dabs = mask_dabs_for(&locked_s, g3);
        assert!(g3_dabs.iter().any(|d| d.center.x <= 150. && (d.radii[0] - 6.0).abs() < 0.3));
        assert!(g3_dabs.iter().any(|d| d.center.x >= 260. && (d.radii[0] - 30.0).abs() < 0.5));

        locked_s.dispatch(UiAction::SetBrushSize { value: 12.0 }).unwrap();
        locked_s.renderer_mut().painting_unready = true;
        let held_down = PenEvent { surface_position: surface_at(&locked_s, [80., 250.]), ..event(&locked_s, 35, PenPhase::Down, 1.0) };
        locked_s.admit_pen(held_down);
        assert!(locked_s.holding_input());
        locked_s.admit_pen(PenEvent { phase: PenPhase::Cancel, sequence: 36, ..held_down });
        assert!(!locked_s.holding_input());
        assert!(locked_s.live_stroke.is_none());
        locked_s.renderer_mut().painting_unready = false;

        locked_s.dispatch(UiAction::SetBrushSize { value: 12.0 }).unwrap();
        let down_cancel = PenEvent { surface_position: surface_at(&locked_s, [80., 260.]), ..event(&locked_s, 40, PenPhase::Down, 1.0) };
        locked_s.pen(down_cancel);
        assert!(locked_s.live_stroke.is_some());
        locked_s.selection_brush_pen(PenEvent { phase: PenPhase::Cancel, sequence: 41, ..down_cancel }).unwrap();
        assert!(locked_s.live_stroke.is_none());
        pen_at(&mut locked_s, 50, PenPhase::Down, [80., 280.]);
        pen_at(&mut locked_s, 51, PenPhase::Move, [160., 280.]);
        locked_s.dispatch(UiAction::SetBrushSize { value: 40.0 }).unwrap();
        pen_at(&mut locked_s, 52, PenPhase::Move, [260., 280.]);
        pen_at(&mut locked_s, 53, PenPhase::Up, [300., 280.]);
        drain_mask_gestures(&mut locked_s, &mut tick, 0x0000_00ff);
        let g4_dabs = mask_dabs_for(&locked_s, locked_s.engine.backend().selection_updates.last().unwrap().id);
        assert!(g4_dabs.iter().any(|d| d.center.x >= 240. && (d.radii[0] - 20.0).abs() < 0.5));

        let mut eraser_s = session(Platform::Gtk);
        let gpen = layer_core::DefaultBrushPreset::GPen as u32;
        prepare_flat_dry_brush(&mut eraser_s, layer_core::DefaultBrushPreset::GPen, 16.0, 0.5);
        invoke(&mut eraser_s, CommandId::Eraser);
        eraser_s.dispatch(UiAction::SetToolSetting { id: "size@pressure".into(), value: 0.0 }).unwrap();
        eraser_s.dispatch(UiAction::SetBrushSize { value: 90.0 }).unwrap();
        eraser_s.select_brush(gpen).unwrap();
        eraser_s.state.settings.eraser_end = crate::EraserEnd { tool: Some(CommandId::Eraser), erase: true };
        invoke(&mut eraser_s, CommandId::QuickMask);
        let e_down = PenEvent { tool: ToolKind::Eraser, surface_position: surface_at(&eraser_s, [80., 160.]), ..event(&eraser_s, 1, PenPhase::Down, 1.0) };
        eraser_s.pen(e_down);
        eraser_s.pen(PenEvent { phase: PenPhase::Up, sequence: 2, surface_position: surface_at(&eraser_s, [120., 160.]), ..e_down });
        let mut tick = 1;
        drain_mask_gestures(&mut eraser_s, &mut tick, 0x0000_00ff);
        pen_at(&mut eraser_s, 10, PenPhase::Down, [80., 240.]);
        assert_eq!(eraser_s.state.brush.preset, gpen);
        assert!(!eraser_s.is_erasing());
        pen_at(&mut eraser_s, 11, PenPhase::Move, [160., 240.]);
        eraser_s.dispatch(UiAction::SetBrushSize { value: 52.0 }).unwrap();
        pen_at(&mut eraser_s, 12, PenPhase::Move, [260., 240.]);
        pen_at(&mut eraser_s, 13, PenPhase::Up, [320., 240.]);
        invoke(&mut eraser_s, CommandId::ReturnToArtwork);
        assert!(eraser_s.selection_masks.target().is_some(), "ReturnToArtwork waits for capture");
        drain_mask_gestures(&mut eraser_s, &mut tick, 0x0000_00ff);
        assert!(eraser_s.selection_masks.target().is_none(), "ReturnToArtwork runs after capture");
        let tip_dabs = mask_dabs_for(&eraser_s, eraser_s.engine.backend().selection_updates.last().unwrap().id);
        assert!(tip_dabs.iter().any(|d| d.center.x <= 150. && (d.radii[0] - 8.0).abs() < 0.3));
        assert!(tip_dabs.iter().any(|d| d.center.x >= 250. && (d.radii[0] - 26.0).abs() < 0.5));

        let mut layer_ord = session(Platform::Gtk);
        prepare_flat_dry_brush(&mut layer_ord, layer_core::DefaultBrushPreset::Airbrush, 14.0, 0.5);
        let saved_id = enter_mask(&mut layer_ord, true).unwrap();
        pen_at(&mut layer_ord, 1, PenPhase::Down, [60., 180.]);
        pen_at(&mut layer_ord, 2, PenPhase::Up, [120., 180.]);
        layer_ord.frame(10_000_000, 10_000_000).unwrap();
        invoke(&mut layer_ord, CommandId::Undo);
        invoke(&mut layer_ord, CommandId::Undo);
        let mut tick = 2;
        drain_mask_gestures(&mut layer_ord, &mut tick, 0x0000_00ff);
        assert!(layer_ord.engine.document().scene().occurrence(saved_id).is_none());
        assert!(layer_ord.selection_masks.target().is_none());
        invoke(&mut layer_ord, CommandId::Redo);
        assert!(layer_ord.engine.document().scene().occurrence(saved_id).is_some());
    }

    #[test]
    fn mask_live_controls_exclusions_saved_history_and_reopen() {
        use layer_core::{EffectValue, color::{RgbColor, RgbSpace}};
        let mut s = session(Platform::Gtk);
        prepare_flat_dry_brush(&mut s, layer_core::DefaultBrushPreset::Airbrush, 16.0, 0.5);
        let art_layer = s.engine.document().working.occurrence.unwrap();
        let art_palette = s.state.colors.clone();
        let saved = enter_mask(&mut s, true).unwrap();
        let layers_before = s.state.layers.len();
        s.engine.backend_mut().recorded_dabs.clear();

        let start_gray = s.mask_paint_value(false);
        pen_at(&mut s, 1, PenPhase::Down, [60., 200.]);
        pen_at(&mut s, 2, PenPhase::Move, [140., 200.]);
        let mid_gray = RgbColor::new(RgbSpace::Srgb, [0.5, 0.5, 0.5, 1.0]).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::SetSlot { slot: ColorSlot::Foreground, color: mid_gray } }).unwrap();
        s.dispatch(UiAction::SetBrushOpacity { value: 0.2 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.9 }).unwrap();
        pen_at(&mut s, 3, PenPhase::Move, [240., 200.]);
        pen_at(&mut s, 4, PenPhase::Up, [300., 200.]);
        s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: crate::session::occurrence_token(saved), key: "mask_mode".into(), value: EffectValue::Choice(1) } }).unwrap();
        invoke(&mut s, CommandId::SwapMaskColors);
        invoke(&mut s, CommandId::ResetMaskColors);
        let mut tick = 1;
        drain_mask_gestures(&mut s, &mut tick, 0x0000_00c0);
        let u1 = s.engine.backend().selection_updates.last().unwrap().clone();
        let u1_dabs = mask_dabs_for(&s, u1.id);
        assert!(u1_dabs.iter().any(|d| d.hardness < 0.2) && u1_dabs.iter().any(|d| (d.hardness - 0.9).abs() < 1e-3), "mask rims sharpen mid-stroke with frozen gray and opacity");
        assert_eq!(u1.gray, start_gray, "mask gray stays constant after admission");
        assert_eq!(u1.opacity, 1.0, "mask gesture opacity stays 1.0");
        assert!(s.engine.backend().recorded_dabs.is_empty(), "no artwork dabs");
        assert_eq!(s.state.colors, art_palette, "artwork palette unchanged");
        assert_eq!(s.state.layers.len(), layers_before, "no extra layer");

        s.dispatch(UiAction::SetToolSetting { id: "roundness".into(), value: 1.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "angle".into(), value: 0.0 }).unwrap();
        pen_at(&mut s, 5, PenPhase::Down, [60., 230.]);
        s.dispatch(UiAction::SetToolSetting { id: "roundness".into(), value: 0.4 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "angle".into(), value: 0.6 }).unwrap();
        pen_at(&mut s, 6, PenPhase::Move, [180., 230.]);
        pen_at(&mut s, 7, PenPhase::Up, [260., 230.]);
        drain_mask_gestures(&mut s, &mut tick, 0x0000_00c0);
        let u_shape = s.engine.backend().selection_updates.last().unwrap().id;
        let shape_dabs = mask_dabs_for(&s, u_shape);
        assert!(shape_dabs.iter().any(|d| d.radii[1] < d.radii[0] * 0.6 && d.rotation[1].atan2(d.rotation[0]).abs() > 0.3), "saved selection paint follows live roundness and angle");

        let before_changed = s.engine.document().saved_selection(saved).unwrap();
        let erase_gray = s.mask_paint_value(true);
        let phys_erase = PenEvent { tool: ToolKind::Eraser, surface_position: surface_at(&s, [80., 260.]), ..event(&s, 10, PenPhase::Down, 1.0) };
        s.pen(phys_erase);
        s.dispatch(UiAction::SetBrushSize { value: 44.0 }).unwrap();
        s.pen(PenEvent { phase: PenPhase::Move, sequence: 11, surface_position: surface_at(&s, [180., 260.]), ..phys_erase });
        s.pen(PenEvent { phase: PenPhase::Up, sequence: 12, surface_position: surface_at(&s, [240., 260.]), ..phys_erase });
        drain_mask_gestures(&mut s, &mut tick, 0x0000_0040);
        let erase_u = s.engine.backend().selection_updates.last().unwrap();
        assert_eq!(erase_u.gray, erase_gray);
        assert!(mask_dabs_for(&s, erase_u.id).iter().any(|d| d.center.x >= 170. && (d.radii[0] - 22.0).abs() < 0.5));
        let after_changed = s.engine.document().saved_selection(saved).unwrap();
        assert_ne!(after_changed, before_changed);

        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.document().saved_selection(saved).unwrap(), before_changed);
        invoke(&mut s, CommandId::Redo);
        assert_eq!(s.engine.document().saved_selection(saved).unwrap(), after_changed);
        let saved_id = s.engine.document().artwork.occurrences.id(saved).unwrap();
        let reopened = package_roundtrip(s.engine.document());
        assert_eq!(reopened.saved_selection(reopened.artwork.occurrences.resolve(saved_id).unwrap()).unwrap(), after_changed);
        s.layer_action(LayerAction::Select { id: crate::session::occurrence_token(art_layer), mask: false }).unwrap();
        assert!(s.selection_masks.target().is_none());
        s.layer_action(LayerAction::Select { id: crate::session::occurrence_token(saved), mask: false }).unwrap();
        assert_eq!(s.engine.document().saved_selection(saved).unwrap(), after_changed);

        invoke(&mut s, CommandId::FillSelectionMask);
        assert!(s.live_stroke.is_none(), "Gray fill has no live stroke binding");
        drain_mask_gestures(&mut s, &mut tick, 0x0000_00ff);
        assert_ne!(s.engine.document().saved_selection(saved).unwrap(), after_changed);

        invoke(&mut s, CommandId::ReturnToArtwork);
        invoke(&mut s, CommandId::SelectionBrush);
        s.selection_tools.options.brush.pressure_size = false;
        s.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 20.0 }).unwrap();
        pen_at(&mut s, 30, PenPhase::Down, [60., 160.]);
        s.dispatch(UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 50.0 }).unwrap();
        pen_at(&mut s, 31, PenPhase::Move, [160., 160.]);
        pen_at(&mut s, 32, PenPhase::Up, [220., 160.]);
        drain_mask_gestures(&mut s, &mut tick, 0x0000_00ff);
        let sel_dabs = mask_dabs_for(&s, s.engine.backend().selection_updates.last().unwrap().id);
        assert!(sel_dabs.iter().any(|d| d.center.x >= 150. && (d.radii[0] - 25.0).abs() < 0.3));

        invoke(&mut s, CommandId::RefineEdge);
        s.dispatch(UiAction::SetToolSetting { id: refine_edge::EDGE_SIZE.into(), value: 20.0 }).unwrap();
        pen_at(&mut s, 40, PenPhase::Down, [60., 220.]);
        s.dispatch(UiAction::SetToolSetting { id: refine_edge::EDGE_SIZE.into(), value: 48.0 }).unwrap();
        pen_at(&mut s, 41, PenPhase::Move, [160., 220.]);
        pen_at(&mut s, 42, PenPhase::Up, [220., 220.]);
        s.frame(tick * 10_000_000, tick * 10_000_000).unwrap();
        let edge_dabs = mask_dabs_for(&s, s.engine.backend().selection_updates.last().unwrap().id);
        assert!(edge_dabs.iter().any(|d| d.center.x >= 155. && (d.radii[0] - 24.0).abs() < 0.5));
    }

    #[test]
    fn independent_routes_act_without_brush_refusal_or_deadline_while_wash_is_cold_and_failed() {
        let cold_failed_wash = |s: &mut UiSession<Recorder>| {
            s.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::WatercolorWash as u32 }).unwrap();
            s.renderer_mut().painting_unready = true;
            s.renderer_mut().brush_unavailable = true;
        };

        let mut picker = session(Platform::Gtk);
        let fg0 = picker.state.colors.foreground;
        cold_failed_wash(&mut picker);
        invoke(&mut picker, CommandId::Eyedropper);
        let reqs0 = picker.renderer_mut().sample_requests.len();
        picker.input(pointer_input(7, ContactPhase::Down, PointerKind::Pen, PointerButton::Primary, [300., 300.], 1)).unwrap();
        picker.input(pointer_input(7, ContactPhase::Up, PointerKind::Pen, PointerButton::Primary, [300., 300.], 2)).unwrap();
        picker.frame(3, 3).unwrap();
        assert!(!picker.holding_input() && picker.state.notice.is_none() && picker.brush_asset_hold_deadline().is_none());
        assert_eq!(picker.renderer_mut().sample_requests.len(), reqs0 + 1, "picker sampled under cold/failed Wash");
        let rid = picker.renderer_mut().sample_requests.last().unwrap().request_id;
        picker.renderer_mut().sample_reply = Some(layer_render::ColorSample { request_id: rid, rgba: [0.1, 0.8, 0.2, 1.0], layer: None });
        picker.frame(10_000_000, 10_000_000).unwrap();
        assert_ne!(picker.state.colors.foreground, fg0);
        assert!(picker.state.colors.foreground.linear_in(layer_core::color::RgbSpace::Srgb).unwrap()[1] > 0.5);

        let mut pen_picker = session(Platform::Gtk);
        cold_failed_wash(&mut pen_picker);
        invoke(&mut pen_picker, CommandId::Eyedropper);
        let reqs_p = pen_picker.renderer_mut().sample_requests.len();
        pen_picker.input(pointer_input(8, ContactPhase::Down, PointerKind::Pen, PointerButton::Primary, [300., 300.], 1)).unwrap();
        pen_at(&mut pen_picker, 1, PenPhase::Move, [320., 300.]);
        pen_picker.frame(2, 2).unwrap();
        pen_at(&mut pen_picker, 2, PenPhase::Up, [320., 300.]);
        assert!(!pen_picker.holding_input() && pen_picker.state.notice.is_none() && pen_picker.brush_asset_hold_deadline().is_none());
        assert!(pen_picker.renderer_mut().sample_requests.len() > reqs_p);

        let mut obj = session(Platform::Gtk);
        obj.frame(1, 1).unwrap();
        let img = layer_core::color::source::rgba8_source([120, 120], |_, _| [200, 40, 40, 255]);
        let mut image_obj = layer_core::authored::ImageObject::new(img.into());
        image_obj.affine = layer_core::Affine64([1., 0., 0., 1., 100., 100.]);
        let (occ, edit) = obj.engine.document().create_object_layer_edit("Photo", image_obj, None, 0).unwrap();
        obj.engine.apply_edit(edit).unwrap();
        let handle = obj.engine.document().scene().object_handle(occ).unwrap();
        obj.layer_action(LayerAction::Select { id: crate::session::occurrence_token(occ), mask: false }).unwrap();
        cold_failed_wash(&mut obj);
        obj.state.settings.finger_drawing = FingerDrawing::Object;
        let grab = surface_at(&obj, [150., 150.]);
        let drop = surface_at(&obj, [210., 190.]);
        finger_sample(&mut obj, 8, ContactPhase::Down, [grab.x, grab.y], 1);
        finger_sample(&mut obj, 8, ContactPhase::Up, [grab.x, grab.y], 5);
        obj.frame(8_000_000, 8_000_000).unwrap();
        assert!(obj.finger.object.is_some(), "tap picked object finger while Wash is cold/failed");
        finger_sample(&mut obj, 9, ContactPhase::Down, [grab.x, grab.y], 10);
        finger_sample(&mut obj, 9, ContactPhase::Move, [drop.x, drop.y], 20);
        finger_sample(&mut obj, 9, ContactPhase::Up, [drop.x, drop.y], 30);
        obj.frame(40_000_000, 40_000_000).unwrap();
        assert!(!obj.holding_input() && obj.state.notice.is_none() && obj.brush_asset_hold_deadline().is_none());
        let moved = obj.engine.document().scene().object(handle).unwrap().affine.0;
        assert!((moved[4] - 160.).abs() < 2.0 && (moved[5] - 140.).abs() < 2.0, "object finger moved photo: {moved:?}");

        let mut vec_s = session(Platform::Gtk);
        vec_s.frame(1, 1).unwrap();
        vec_s.layer_action(LayerAction::NewVector).unwrap();
        let vlayer = vec_s.engine.document().working.occurrence.unwrap();
        vec_s.select_brush(layer_core::DefaultBrushPreset::Monoline as u32).unwrap();
        vec_s.renderer_mut().painting_unready = true;
        vec_s.renderer_mut().brush_unavailable = true;
        pen_at(&mut vec_s, 1, PenPhase::Down, [120., 220.]);
        pen_at(&mut vec_s, 2, PenPhase::Move, [300., 220.]);
        pen_at(&mut vec_s, 3, PenPhase::Up, [300., 220.]);
        vec_s.frame(10_000_000, 10_000_000).unwrap();
        assert!(!vec_s.holding_input() && vec_s.state.notice.is_none() && vec_s.brush_asset_hold_deadline().is_none());
        assert_eq!(vec_s.engine.document().scene().vector_layer(vlayer).unwrap().path_count(), 1, "vector line drew under cold/failed shaders");
        cold_failed_wash(&mut vec_s);
        vec_s.dispatch(UiAction::Color { action: ColorAction::ToggleTransparent }).unwrap();
        invoke(&mut vec_s, CommandId::EraseWholePaths);
        pen_at(&mut vec_s, 10, PenPhase::Down, [200., 220.]);
        pen_at(&mut vec_s, 11, PenPhase::Move, [220., 220.]);
        pen_at(&mut vec_s, 12, PenPhase::Up, [220., 220.]);
        vec_s.frame(20_000_000, 20_000_000).unwrap();
        assert!(!vec_s.holding_input() && vec_s.state.notice.is_none() && vec_s.brush_asset_hold_deadline().is_none());
        assert_eq!(vec_s.engine.document().scene().vector_layer(vlayer).unwrap().path_count(), 0, "vector erase under Paint erased under cold/failed Wash");

        let mut nav = session(Platform::Gtk);
        cold_failed_wash(&mut nav);
        invoke(&mut nav, CommandId::Hand);
        let cam0 = nav.state.camera.view();
        nav.input(pointer_input(1, ContactPhase::Down, PointerKind::Pen, PointerButton::Primary, [200., 200.], 1)).unwrap();
        nav.input(pointer_input(1, ContactPhase::Move, PointerKind::Pen, PointerButton::Primary, [320., 260.], 2)).unwrap();
        nav.input(pointer_input(1, ContactPhase::Up, PointerKind::Pen, PointerButton::Primary, [320., 260.], 3)).unwrap();
        pen_at(&mut nav, 2, PenPhase::Down, [200., 200.]);
        pen_at(&mut nav, 3, PenPhase::Up, [200., 200.]);
        assert!(!nav.holding_input() && nav.state.notice.is_none() && nav.brush_asset_hold_deadline().is_none());
        assert_ne!(nav.state.camera.view(), cam0, "Hand panned under cold/failed Wash");

        let mut reg = session(Platform::Gtk);
        cold_failed_wash(&mut reg);
        reg.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: false, source: RegionSource::Visible } }).unwrap();
        pen_at(&mut reg, 1, PenPhase::Down, [200., 200.]);
        pen_at(&mut reg, 2, PenPhase::Up, [200., 200.]);
        reg.frame(10_000_000, 10_000_000).unwrap();
        assert!(!reg.holding_input() && reg.state.notice.is_none() && reg.brush_asset_hold_deadline().is_none());
        assert_eq!(reg.renderer_mut().region_requests.len(), 1, "Wand issued region request under cold/failed Wash");
        let rid = reg.renderer_mut().region_requests[0].request_id;
        reg.renderer_mut().region_reply = Some(layer_render::RegionResult {
            next: None, translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None, tonal_sample: None,
            placement: layer_core::Affine::IDENTITY, request_id: rid,
            pixels: std::sync::Arc::new(layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![0xff00_00ff]).unwrap()),
        });
        reg.frame(20_000_000, 20_000_000).unwrap();
        assert!(reg.engine.document().working.selection.is_some());

        let mut xform = session(Platform::Gtk);
        xform.frame(1, 1).unwrap();
        invoke(&mut xform, CommandId::SelectAll);
        invoke(&mut xform, CommandId::FillSelection);
        xform.frame(10_000_000, 10_000_000).unwrap();
        cold_failed_wash(&mut xform);
        xform.renderer_mut().bounds_reply = Some(Ok(layer_core::Rect { min: Point { x: 100., y: 100. }, max: Point { x: 400., y: 400. } }));
        invoke(&mut xform, CommandId::ScaleRotate);
        xform.frame(20_000_000, 20_000_000).unwrap();
        assert!(xform.operation.active());
        let quad0 = xform.operation.quad();
        pen_at(&mut xform, 1, PenPhase::Down, [250., 250.]);
        pen_at(&mut xform, 2, PenPhase::Move, [310., 280.]);
        pen_at(&mut xform, 3, PenPhase::Up, [310., 280.]);
        xform.frame(30_000_000, 30_000_000).unwrap();
        assert!(!xform.holding_input() && xform.state.notice.is_none() && xform.brush_asset_hold_deadline().is_none());
        assert_ne!(xform.operation.quad(), quad0, "Transform dragged under cold/failed Wash");
    }

    #[test]
    fn mask_paint_waits_for_admitted_brush_and_refuses_immediately_on_reason() {
        let p_tip_px: std::sync::Arc<[u8]> = vec![210u8; 16 * 16].into();
        let p_tip_id = layer_core::tip_masks::tip_identity(16, 16, &p_tip_px);
        let p_tip_asset = layer_core::tip_masks::tip_asset_id(&p_tip_id);
        let p_tex_px: std::sync::Arc<[u8]> = vec![160u8; 16 * 16].into();
        let p_tex_id = layer_core::tip_masks::tip_identity(16, 16, &p_tex_px);
        let p_tex_asset = layer_core::paper::paper_asset_id(&p_tex_id);
        let airbrush = layer_core::DefaultBrushPreset::Airbrush as u32;

        for saved in [false, true] {
            let tag = if saved { "saved" } else { "quick" };
            let mut s = session(Platform::Gtk);
            prepare_flat_dry_brush(&mut s, layer_core::DefaultBrushPreset::Airbrush, 24.0, 0.7);
            let _ = enter_mask(&mut s, saved);
            s.renderer_mut().painting_unready = true;
            pen_at(&mut s, 1, PenPhase::Down, [100., 200.]);
            pen_at(&mut s, 2, PenPhase::Move, [180., 200.]);
            pen_at(&mut s, 3, PenPhase::Up, [220., 200.]);
            assert!(s.holding_input(), "{tag}: admitted dry brush waits for readiness");
            s.renderer_mut().painting_unready = false;
            let mut tick = 2;
            drain_mask_gestures(&mut s, &mut tick, 0x0000_00ff);
            assert!(!s.holding_input() && s.state.notice.is_none());

            if saved {
                let mut lock_s = session(Platform::Gtk);
                prepare_flat_dry_brush(&mut lock_s, layer_core::DefaultBrushPreset::Airbrush, 24.0, 0.7);
                lock_s.try_mutate_session(|m| {
                    m.tools.set_tip(airbrush, crate::TipTarget::Primary, crate::brush_settings::SavedBrushTip::image(p_tip_asset.clone()))
                }).unwrap();
                lock_s.dispatch(UiAction::SelectBrush { id: airbrush }).unwrap();
                let occ = enter_mask(&mut lock_s, true).unwrap();
                lock_s.dispatch(UiAction::Layer { action: LayerAction::Lock { id: crate::session::occurrence_token(occ), value: true } }).unwrap();
                lock_s.renderer_mut().painting_unready = true;
                pen_at(&mut lock_s, 1, PenPhase::Down, [100., 200.]);
                pen_at(&mut lock_s, 2, PenPhase::Up, [140., 200.]);
                assert!(!lock_s.holding_input(), "locked saved selection refuses immediately");
                assert!(lock_s.state.notice.as_ref().is_some_and(|n| n.text.contains("locked")));
            }

            let mut wet_s = session(Platform::Gtk);
            let wet = layer_core::DefaultBrushPreset::WatercolorWash as u32;
            wet_s.dispatch(UiAction::SelectBrush { id: wet }).unwrap();
            let _ = enter_mask(&mut wet_s, saved);
            wet_s.renderer_mut().painting_unready = true;
            wet_s.renderer_mut().brush_unavailable = true;
            pen_at(&mut wet_s, 1, PenPhase::Down, [100., 200.]);
            pen_at(&mut wet_s, 2, PenPhase::Up, [140., 200.]);
            assert!(!wet_s.holding_input(), "{tag}: wash refuses immediately instead of waiting");
            assert!(wet_s.state.notice.as_ref().is_some_and(|n| n.text.contains("dry brushes")));

            let wet_tex = layer_core::DefaultBrushPreset::ALL.into_iter()
                .find(|p| crate::tools::defaults(*p).execution != layer_core::BrushExecution::Dry && *p != layer_core::DefaultBrushPreset::WatercolorWash);
            if let Some(preset) = wet_tex {
                let id = preset as u32;
                let _ = wet_s.try_mutate_session(|m| {
                    m.tools.set_texture(id, crate::TipTarget::Primary, crate::brush_settings::SavedBrushTexture::image(p_tex_asset.clone()))
                });
                wet_s.state.notice = None;
                wet_s.dispatch(UiAction::SelectBrush { id }).unwrap();
                pen_at(&mut wet_s, 3, PenPhase::Down, [100., 200.]);
                pen_at(&mut wet_s, 4, PenPhase::Up, [140., 200.]);
                assert!(!wet_s.holding_input(), "{tag}: wet brush refuses immediately instead of waiting");
                assert!(wet_s.state.notice.as_ref().is_some_and(|n| n.text.contains("dry brushes")));
            }
        }
    }

    #[test]
    fn mask_live_placement_quick_mask_saved_selection_and_asset_wait() {
        let tip_px: std::sync::Arc<[u8]> = vec![210u8; 16 * 16].into();
        let tip_id = layer_core::tip_masks::tip_identity(16, 16, &tip_px);
        let tip_asset = layer_core::tip_masks::tip_asset_id(&tip_id);
        let airbrush = layer_core::DefaultBrushPreset::Airbrush as u32;

        for saved in [false, true] {
            let tag = if saved { "saved" } else { "quick" };
            let mut s = session(Platform::Gtk);
            prepare_flat_dry_brush(&mut s, layer_core::DefaultBrushPreset::Airbrush, 40.0, 1.0);
            s.dispatch(UiAction::SetToolSetting { id: "shift_across".into(), value: 0.0 }).unwrap();
            s.dispatch(UiAction::SetToolSetting { id: "scatter_across".into(), value: 0.0 }).unwrap();
            let _ = enter_mask(&mut s, saved);
            let start_gray = s.mask_paint_value(false);
            pen_at(&mut s, 1, PenPhase::Down, [60., 220.]);
            s.dispatch(UiAction::SetToolSetting { id: "shift_across".into(), value: 0.75 }).unwrap();
            s.dispatch(UiAction::SetToolSetting { id: "scatter_across".into(), value: 0.4 }).unwrap();
            pen_at(&mut s, 2, PenPhase::Move, [180., 220.]);
            pen_at(&mut s, 3, PenPhase::Up, [260., 220.]);
            let mut tick = 1;
            drain_mask_gestures(&mut s, &mut tick, 0x0000_00c0);
            let u = s.engine.backend().selection_updates.last().unwrap().clone();
            let dabs = mask_dabs_for(&s, u.id);
            assert_eq!(u.gray, start_gray, "{tag}: gray unchanged");
            assert_eq!(u.opacity, 1.0, "{tag}: opacity unchanged");
            assert!(dabs.first().unwrap().center.y < 225.0 && dabs.iter().any(|d| d.center.y > 240.0), "{tag}: live shift/scatter applied");

            let mut wait_s = session(Platform::Gtk);
            prepare_flat_dry_brush(&mut wait_s, layer_core::DefaultBrushPreset::Airbrush, 40.0, 1.0);
            wait_s.dispatch(UiAction::SetToolSetting { id: "shift_across".into(), value: 0.75 }).unwrap();
            wait_s.try_mutate_session(|m| {
                m.tools.set_tip(airbrush, crate::TipTarget::Primary, crate::brush_settings::SavedBrushTip::image(tip_asset.clone()))
            }).unwrap();
            wait_s.dispatch(UiAction::SelectBrush { id: airbrush }).unwrap();
            let _ = enter_mask(&mut wait_s, saved);
            let wait_gray = wait_s.mask_paint_value(false);
            pen_at(&mut wait_s, 10, PenPhase::Down, [80., 220.]);
            wait_s.dispatch(UiAction::SetToolSetting { id: "shift_across".into(), value: 0.0 }).unwrap();
            pen_at(&mut wait_s, 11, PenPhase::Move, [180., 220.]);
            pen_at(&mut wait_s, 12, PenPhase::Up, [240., 220.]);
            assert!(wait_s.holding_input(), "{tag}: waits for missing custom tip asset");
            wait_s.tip_loaded(&tip_id, 16, 16, tip_px.clone()).unwrap();
            let mut wt = 10;
            drain_mask_gestures(&mut wait_s, &mut wt, 0x0000_00c0);
            let wu = wait_s.engine.backend().selection_updates.last().unwrap().clone();
            let wd = mask_dabs_for(&wait_s, wu.id);
            assert_eq!(wu.gray, wait_gray, "{tag}: captured white parent keeps gray");
            assert_eq!(wu.opacity, 1.0, "{tag}: captured white parent keeps opacity");
            assert!(wd.first().unwrap().center.y > 240.0, "{tag}: captured Down shift (+0.75) preserved on white parent");
            assert!((wd.last().unwrap().center.y - 220.0).abs() < 1e-2, "{tag}: post-Down return to 0.0 applied after release");

            let run_unchanged_jitter = |delay_asset: bool| -> Vec<layer_render::Dab> {
                let mut u_s = session(Platform::Gtk);
                prepare_flat_dry_brush(&mut u_s, layer_core::DefaultBrushPreset::Airbrush, 40.0, 1.0);
                u_s.try_mutate_session(|m| {
                    m.tools.set_tip(airbrush, crate::TipTarget::Primary, crate::brush_settings::SavedBrushTip::image(tip_asset.clone()))
                }).unwrap();
                if !delay_asset { u_s.tip_loaded(&tip_id, 16, 16, tip_px.clone()).unwrap(); }
                u_s.dispatch(UiAction::SelectBrush { id: airbrush }).unwrap();
                let mut custom = u_s.engine.configured_brush().clone();
                custom.path.jitter_across = 0.4;
                custom.mappings = std::sync::Arc::from([layer_core::BrushMapping::constant(
                    layer_core::BrushTarget::ScatterAcross, layer_core::BrushCombine::Multiply, 0.5,
                )]);
                assert!((custom.path.jitter_across - 0.4).abs() < 1e-4 && custom.scatter_by_rule(layer_core::BrushTarget::ScatterAcross) && custom.starting_value(layer_core::BrushTarget::ScatterAcross).is_none());
                u_s.engine.set_brush(custom.clone()).unwrap();
                let _ = enter_mask(&mut u_s, saved);
                pen_at(&mut u_s, 20, PenPhase::Down, [80., 220.]);
                pen_at(&mut u_s, 21, PenPhase::Move, [180., 220.]);
                pen_at(&mut u_s, 22, PenPhase::Up, [260., 220.]);
                if delay_asset {
                    assert!(u_s.holding_input(), "{tag}: waits for missing tip image");
                    u_s.tip_loaded(&tip_id, 16, 16, tip_px.clone()).unwrap();
                    u_s.engine.set_brush(custom).unwrap();
                }
                let mut ut = 20;
                drain_mask_gestures(&mut u_s, &mut ut, 0x0000_00c0);
                let id = u_s.engine.backend().selection_updates.last().unwrap().id;
                mask_dabs_for(&u_s, id)
            };
            let imm_dabs = run_unchanged_jitter(false);
            let del_dabs = run_unchanged_jitter(true);
            assert!(!imm_dabs.is_empty() && imm_dabs.len() == del_dabs.len());
            assert!(imm_dabs.iter().any(|d| (d.center.y - 220.0).abs() > 8.5), "{tag}: jitter 0.4 keeps full 16px reach instead of halved 8px");
            for (a, b) in imm_dabs.iter().zip(del_dabs.iter()) {
                assert_eq!(a.center, b.center, "{tag}: delayed mask stroke matches immediate centers bitwise");
            }
        }
    }
}
