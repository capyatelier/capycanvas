mod tonal_checks {
    use super::*;
    use layer_core::{Selection, SelectionTarget};
    use layer_render::{RegionResult, RegionSource, TonalSample};
    use std::sync::Arc;
    fn start() -> UiSession<Recorder> {
        session(Platform::Gtk)
    }
    fn choose(s: &mut UiSession<Recorder>, index: usize) {
        s.dispatch(UiAction::Tonal {
            action: TonalAction::Preset { index },
        })
        .unwrap();
    }
    fn reply(s: &mut UiSession<Recorder>, sample: Option<TonalSample>, word: u32) {
        s.frame(1, 1).unwrap();
        let id = s.renderer_mut().region_requests.last().unwrap().request_id;
        s.renderer_mut().region_reply = Some(RegionResult { next: None, translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None,
            request_id: id,
            tonal_sample: sample,
            placement: layer_core::Affine::IDENTITY,
            pixels: Arc::new(
                layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![word]).unwrap(),
            ),
        });
        s.frame(2, 2).unwrap();
    }
    fn setting(s: &mut UiSession<Recorder>, id: &str, value: f32) {
        s.dispatch(UiAction::SetToolSetting {
            id: id.into(),
            value,
        })
        .unwrap();
    }
    #[test]
    fn tonal_controls_and_masks_are_available_on_native_hosts() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            invoke(&mut s, CommandId::TonalSelect);
            assert!(s.state.tool_set.subtools.iter().any(|item| item.icon == "tonal-select"));
            choose(&mut s, 7); reply(&mut s, None, 0xff804020);
            assert!(s.state.tool_options().iter().any(|o| matches!(o, ToolOption::Range { .. })));
            invoke(&mut s, CommandId::QuickMask);
            setting(&mut s, "tonal_upper", 2.); reply(&mut s, None, 0xff806020);
            assert!(s.selection_masks.quick());
            assert!(s.renderer_mut().overlay.unwrap().active);
            assert!(s.engine.document().working.selection.is_some());
        }
    }
    #[test]
    fn tonal_direct_selection_refines_one_history_entry_with_fixed_baseline() {
        let mut s = start();
        invoke(&mut s, CommandId::SelectAll);
        let baseline = s.engine.document().working.selection.clone();
        invoke(&mut s, CommandId::TonalSelect);
        assert!(
            s.tonal_tools.draft.is_none(),
            "opening a tool must not change the selection"
        );
        assert_eq!(s.engine.document().working.selection, baseline);
        invoke(&mut s, CommandId::SelectionIntersect);
        assert!(s.tonal_tools.draft.is_none());
        choose(&mut s, 0);
        reply(&mut s, None, 0xff804020);
        assert_ne!(s.engine.document().working.selection, baseline, "no Apply required");
        assert!(!s.renderer_mut().overlay.unwrap().active);
        setting(&mut s, "tonal_softness", 0.5);
        reply(&mut s, None, 0xff806010);
        setting(&mut s, "selection_feather", 4.);
        reply(&mut s, None, 0xff906010);
        let request = s.renderer_mut().region_requests.last().unwrap();
        assert_eq!(
            request.selection.as_ref().unwrap().previous.as_deref(),
            baseline.as_ref()
        );
        assert_eq!(
            request.selection.as_ref().unwrap().mode,
            SelectionMode::Intersect
        );
        assert_eq!(request.selection.as_ref().unwrap().feather, 4.);
        let result = s.engine.document().working.selection.clone();
        assert_eq!(s.engine.display_selection().as_deref(), result.as_ref());
        invoke(&mut s, CommandId::Brush);
        assert_eq!(s.engine.document().working.selection, result);
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.document().working.selection, baseline);
        invoke(&mut s, CommandId::Redo);
        assert_eq!(s.engine.document().working.selection, result);
    }
    #[test]
    fn tonal_new_choice_adds_to_existing_selection_and_has_own_undo() {
        let mut s = start();
        invoke(&mut s, CommandId::TonalSelect);
        choose(&mut s, 0);
        reply(&mut s, None, 0xff000000);
        let first = s.engine.document().working.selection.clone();
        invoke(&mut s, CommandId::SelectionAdd);
        choose(&mut s, 4);
        reply(&mut s, None, 0xff0000ff);
        assert_eq!(
            s.renderer_mut()
                .region_requests
                .last()
                .unwrap()
                .selection
                .as_ref()
                .unwrap()
                .previous
                .as_deref(),
            first.as_ref()
        );
        setting(&mut s, "tonal_softness", 0.25);
        reply(&mut s, None, 0xff000080);
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.document().working.selection, first);
        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.document().working.selection.is_none());
    }
    #[test]
    fn tonal_quick_mask_preserves_result_and_always_samples_visible_artwork() {
        let mut s = start();
        invoke(&mut s, CommandId::TonalSelect);
        choose(&mut s, 4);
        reply(&mut s, None, 0xff804020);
        let selected = s.engine.document().working.selection.clone();
        for quick in [true, false, true] {
            invoke(&mut s, CommandId::QuickMask);
            s.frame(2, 2).unwrap();
            assert!(s.tonal_active());
            assert_eq!(s.selection_masks.quick(), quick);
            assert_eq!(s.engine.document().working.selection, selected);
            assert_eq!(s.renderer_mut().overlay.unwrap().active, quick);
        }
        setting(&mut s, "tonal_softness", 0.2);
        reply(&mut s, None, 0xff806010);
        let RegionSource::Tonal(t) = &s.engine.backend().region_requests.last().unwrap().source
        else {
            panic!("tone")
        };
        let RegionSource::Scene { snapshot, scope } = &t.source else { panic!("visible artwork snapshot") };
        assert_eq!(scope, &layer_core::SceneScope::All);
        assert_eq!(snapshot.owner, s.engine.document().owner);
        assert_eq!(snapshot.artwork, s.engine.document().artwork);
        assert!(!t.invert);
        assert_eq!(t.bands[0].falloff, [0.1; 2]);
        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.document().working.selection.is_none());
    }
    #[test]
    fn tonal_saved_destination_is_immediate_and_preserves_current_selection() {
        let mut s = start();
        invoke(&mut s, CommandId::SelectAll);
        let current = s.engine.document().working.selection.clone();
        invoke(&mut s, CommandId::TonalSelect);
        invoke(&mut s, CommandId::NewSelectionLayer);
        assert!(s.tonal_active());
        assert!(s.tonal_tools.draft.is_none());
        let target = s.selection_masks.target().unwrap();
        let before = s.mask_coverage(target).unwrap();
        let SelectionTarget::Saved(id) = target else {
            panic!("saved")
        };
        choose(&mut s, 0);
        reply(&mut s, None, 0xff804020);
        assert_ne!(s.mask_coverage(target).unwrap(), before);
        assert_eq!(s.renderer_mut().overlay.unwrap().editing, Some(id));
        setting(&mut s, "tonal_softness", 0.);
        reply(&mut s, None, 0xffff0000);
        let mask = s.mask_coverage(target).unwrap();
        assert_eq!(s.engine.document().working.selection, current);
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.mask_coverage(target).unwrap(), before);
        invoke(&mut s, CommandId::Redo);
        assert_eq!(s.mask_coverage(target).unwrap(), mask);
        invoke(&mut s, CommandId::ReturnToArtwork);
        assert_eq!(s.engine.document().working.selection, current);
        assert!(s.tonal_tools.draft.is_none());
    }
    #[test]
    fn tonal_custom_sampling_and_toolbar_choices_share_simple_controls() {
        let mut s = start();
        invoke(&mut s, CommandId::TonalSelect);
        assert_eq!(
            s.state
                .tool_settings
                .iter()
                .map(|f| f.id)
                .collect::<Vec<_>>(),
            ["tonal_softness", "selection_feather"]
        );
        assert!(s.state.tool_settings.iter().all(|f| f.group.is_empty()));
        assert_eq!(s.state.tool_actions.len(), 4);
        assert!(
            matches!(s.state.tool_extra.as_slice(),[ToolOption::Choice {id:"tonal-tones",segmented:true,labeled:true,items,..}] if items.len()==6 && items.iter().all(|i|!i.selected && i.label.contains("stop")))
        );
        let ToolOption::Choice {items,..}=&s.state.tool_extra[0] else {unreachable!()};
        let icons:std::collections::BTreeSet<_>=items.iter().map(|i|i.icon).collect();
        assert_eq!(icons.len(),6,"each tonal range has its own icon");
        assert!(icons.iter().all(|icon| crate::icon_ships(icon)));
        let custom_action = s.test_wrap_control(ControlSurface::ToolPanel, UiAction::Tonal {
            action: TonalAction::Preset { index: 7 },
        }).unwrap();
        s.dispatch(custom_action).unwrap();
        reply(&mut s, None, 0xff804020);
        assert_eq!(s.state.tool_settings.len(), 4);
        let options = s.state.tool_options();
        let range = options.iter().find(|o| matches!(o, ToolOption::Range { .. })).unwrap().clone();
        let ToolOption::Range { bounds, .. } = &range else { unreachable!() };
        assert_eq!(bounds.as_slice(), &s.state.tool_settings[..2]);
        assert!(!options.iter().any(|o| matches!(o, ToolOption::Numeric(f) if f.id == "tonal_lower" || f.id == "tonal_upper")));
        for field in &s.state.tool_settings[..2] {
            assert!(field.numeric.unit.is_empty());
            assert_eq!(field.numeric.digits, 1);
            assert!(field.tooltip().contains("stops relative to reference white"));
        }
        setting(&mut s, "tonal_lower", -4.);
        reply(&mut s, None, 0xff804020);
        assert!(s.state.tool_options().iter().any(|next| range.same_schema(next)), "endpoint edits retain the interval editor");
        assert!(
            s.state
                .tool_extra
                .iter()
                .all(|e| s.state.tool_options().contains(e))
        );
        let before = s.engine.document().working.selection.clone();
        s.interaction.modifiers.shift = true;
        let mut e = event(&s, 1, PenPhase::Down, 1.);
        e.surface_position = on_surface(&s, Point { x: 80., y: 80. });
        s.pen(e);
        s.interaction.modifiers = Default::default();
        e.phase = PenPhase::Up;
        s.pen(e);
        reply(
            &mut s,
            Some(TonalSample {
                stops: [2.; 2],
                count: 25,
            }),
            0,
        );
        assert_eq!(s.selection_tools.options.tonal.custom, [0.75, 3.25]);
        reply(&mut s, None, 0xff800080);
        assert_eq!(
            s.renderer_mut()
                .region_requests
                .last()
                .unwrap()
                .selection
                .as_ref()
                .unwrap()
                .mode,
            SelectionMode::Add
        );
        assert_eq!(
            s.effective_selection_mode(),
            SelectionMode::New,
            "sample modifiers do not become the next operation's mode"
        );
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.document().working.selection, before);
        let capture = s.capture_workspace().unwrap();
        PreparedWorkspace::new(
            serde_json::from_str(&serde_json::to_string(&capture).unwrap()).unwrap())
        .unwrap();
    }
    #[test]
    fn tonal_late_results_do_not_overwrite_other_edits_or_tool_changes() {
        let mut s = start();
        invoke(&mut s, CommandId::TonalSelect);
        choose(&mut s, 4);
        s.frame(1, 1).unwrap();
        let stale = s.test_wrap_control(ControlSurface::ToolPanel, UiAction::Tonal {
            action: TonalAction::Preset { index: 0 },
        }).unwrap();
        invoke(&mut s, CommandId::Brush);
        reply(&mut s, None, 0xffffffff);
        assert!(s.engine.document().working.selection.is_none());
        let before_tonal = s.selection_tools.options.tonal.clone();
        s.dispatch(stale).unwrap();
        assert_eq!(s.selection_tools.options.tonal, before_tonal);
        invoke(&mut s, CommandId::TonalSelect);
        choose(&mut s, 0);
        reply(&mut s, None, 0xff000000);
        setting(&mut s, "tonal_softness", 0.2);
        s.frame(1, 1).unwrap();
        s.engine
            .apply_edit({ let mut working = s.engine.document().working.clone(); working.selection = Some(Selection::empty()); layer_core::Edit::Working(working) })
            .unwrap();
        let all = s.engine.document().working.selection.clone();
        reply(&mut s, None, 0);
        assert_eq!(s.engine.document().working.selection, all);
    }
    #[test]
    fn tonal_choices_follow_document_depth_and_keep_custom_last() {
        use layer_core::color::{RgbSpace, SampleDepth};
        for depth in [SampleDepth::U8, SampleDepth::U16, SampleDepth::F16, SampleDepth::F32] {
            for space in [RgbSpace::Srgb, RgbSpace::ProPhoto] {
                let mut document = Document::new(layer_core::PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
                document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = depth;
                document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.space = space;
                let mut s = UiSession::new(Recorder { color: document.composition().color, ..Default::default() }, document, [64; 2], Platform::Gtk).unwrap();
                invoke(&mut s, CommandId::TonalSelect);
                let ToolOption::Choice { items, .. } = &s.state.tool_extra[0] else { panic!("tones") };
                let ids: Vec<_> = items.iter().map(|item| match item.action {
                    UiAction::Tonal { action: TonalAction::Preset { index } } => index,
                    _ => panic!("preset"),
                }).collect();
                assert_eq!(ids, if depth.is_float() { vec![0,1,2,3,4,6,7] } else { vec![0,1,2,3,4,7] });
                assert_eq!(items[2].icon, "tonal-midtones");
                assert_eq!(items.last().unwrap().icon, "tonal-custom");
                assert_eq!(s.dispatch(UiAction::Tonal {action:TonalAction::Preset {index:6}}).is_ok(), depth.is_float());
            }
        }
        let mut hdr = TonalOptions { tone: 6, ..Default::default() };
        hdr.adapt_to_document(false);
        assert_eq!(hdr.tone, 7);
        assert_eq!(hdr.custom, [1., layer_core::tonal::MAX_STOP]);
    }
    #[test]
    fn tonal_controls_reject_invalid_values() {
        let mut options = TonalOptions::default();
        assert!(options.edit("tonal_lower", 0., &Localizer::shared(UiLanguage::English)).is_err());
        for value in [f32::NAN, -1., 3.] {
            assert!(options.edit("tonal_softness", value, &Localizer::shared(UiLanguage::English)).is_err());
        }
        options.tone = 7;
        options.edit("tonal_lower", 2., &Localizer::shared(UiLanguage::English)).unwrap();
        assert_eq!(options.custom, [-1.5, -1.5]);
        options.edit("tonal_upper", -2., &Localizer::shared(UiLanguage::English)).unwrap();
        assert_eq!(options.custom, [-1.5, -1.5]);
        options.edit("tonal_lower", -6., &Localizer::shared(UiLanguage::English)).unwrap();
        options.edit("tonal_upper", 2., &Localizer::shared(UiLanguage::English)).unwrap();
        assert_eq!(options.custom, [-6., 2.]);
        for id in ["tonal_lower", "tonal_upper"] {
            for value in [f32::NAN, f32::INFINITY, -150., 129.] {
                assert!(options.edit(id, value, &Localizer::shared(UiLanguage::English)).is_err());
                assert_eq!(options.custom, [-6., 2.]);
            }
        }
    }

    #[test]
    fn a_stroke_drops_the_tool_setting_a_finger_is_dragging() {
        let mut s = start();
        s.dispatch(UiAction::Invoke { command: CommandId::TonalSelect }).unwrap();
        choose(&mut s, 7);
        let lower = |s: &UiSession<Recorder>| s.state.tool_settings.iter().find(|f| f.id == "tonal_lower").unwrap().value;
        let contact = |s: &mut UiSession<Recorder>, serial: u64, phase, value| {
            s.dispatch(UiAction::ToolSettingContact { id: "tonal_lower".into(), phase, value: Some(value), gesture_id: 2 << 56 | serial }).unwrap();
        };
        let before = lower(&s);

        contact(&mut s, 1, ContactPhase::Down, before);
        s.pen(event(&s, 1, PenPhase::Down, 0.5));
        assert_ne!(s.changed(0, false).regions & regions::BRUSH, 0, "the control is redrawn at rest");
        s.pen(event(&s, 2, PenPhase::Cancel, 0.5));
        assert_eq!(lower(&s), before, "a resting finger changes nothing");

        contact(&mut s, 2, ContactPhase::Down, before);
        contact(&mut s, 2, ContactPhase::Move, before - 2.0);
        s.pen(event(&s, 3, PenPhase::Down, 0.5));
        assert_ne!(s.changed(0, false).regions & regions::BRUSH, 0, "the control is redrawn where the finger left it");
        assert_eq!(lower(&s), before - 2.0);
        contact(&mut s, 2, ContactPhase::Up, before - 3.0);
        assert_eq!(lower(&s), before - 2.0, "the late release belongs to a dropped drag");
    }
}
