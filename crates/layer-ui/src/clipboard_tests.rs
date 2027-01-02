mod clipboard_checks {
    use super::*;
    use layer_core::{
        Edit, LayerBlend, RasterOperationKind,
        color::{
            DocumentColor, RgbSpace, SampleDepth,
            source::rgba8_source,
        },
    };
    use std::sync::Arc;

    fn clip_session() -> UiSession<Recorder> {
        let mut s = launched(UiSession::new(
            Recorder { tiled_sources: true, ..Default::default() },
            Document::new(PortableId::random(), 400, 300, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }),
            [800, 600],
            Platform::Gtk,
        ).unwrap());
        s.frame(1, 1).unwrap();
        s
    }

    fn pending(s: &UiSession<Recorder>) -> (u32, DocumentRequest) {
        s.state
            .requests
            .iter()
            .find_map(|r| match &r.kind {
                HostRequestKind::Document { request } => Some((r.id, request.clone())),
                _ => None,
            })
            .expect("a document request")
    }

    fn clip(extent: [u32; 2], origin: [i64; 2], color: DocumentColor) -> PixelClip {
        let source = Arc::unwrap_or_clone(rgba8_source(extent, |_, _| [90, 120, 200, 255]));
        PixelClip {
            nonce: "clip".into(),
            name: "Ink".into(),
            source: Arc::new(source),
            policy: layer_core::PaintBasePolicy::WorkingPixels,
            origin,
            color,
            blend: layer_core::BlendSpace::Linear.for_depth(color.depth),
            png: Arc::from(&b"png"[..]),
            layers: None,
        }
    }

    fn retain_image_layers(clip: &mut PixelClip, images: Vec<(Arc<str>, layer_core::ImageObject)>) {
        let mut artwork = layer_core::Artwork::new(clip.source.extent).unwrap();
        let composition = artwork.compositions.get_mut(artwork.root).unwrap();
        composition.color = clip.color;
        composition.blend = clip.blend;
        let mut document = Document::from_artwork(artwork).unwrap();
        let (roots, edit) = document.import_object_layers_edit(images, None, 0).unwrap();
        document.apply(edit).unwrap();
        clip.layers = Some(Arc::new(clipboard::LayerClip { scene: document.snapshot(), roots, paths: false }));
    }

    fn translation(s: &UiSession<Recorder>) -> [f32; 2] {
        let doc = s.engine.document();
        let offset = doc.scene().occurrence(doc.working.occurrence.unwrap()).unwrap().offset;
        [offset[0] as f32, offset[1] as f32]
    }

    fn selected_pair(s: &mut UiSession<Recorder>) -> [OccurrenceHandle; 2] {
        let first = s.engine.document().working.occurrence.unwrap();
        invoke(s, CommandId::AddLayer);
        let second = s.engine.document().working.occurrence.unwrap();
        let mut working = s.engine.document().working.clone();
        working.layer_selection = [first, second].into();
        s.layer_edit(Edit::Working(working)).unwrap();
        [first, second]
    }

    fn focused_mask(s: &mut UiSession<Recorder>) -> SourceTarget {
        let id = occurrence_token(s.engine.document().working.occurrence.unwrap());
        layer(s, LayerAction::AddMask { id, replace: false });
        layer(s, LayerAction::Select { id, mask: true });
        s.engine.document().working.target.unwrap()
    }

    fn undo_while_raster_backing_is_pending(mask: bool) {
        let mut s = clip_session();
        if mask { focused_mask(&mut s); }
        select(&mut s, Some(rectangle([10., 20., 30., 40.])));
        let before = s.engine.document().clone();
        let checkpoint = s.engine.checkpoint();
        if mask {
            let copied = clip([20, 20], [10, 20], before.composition().color);
            s.paste_clip(&copied, PasteMode::Paste).unwrap();
        } else {
            layer(&mut s, LayerAction::FillSelection);
        }
        s.frame(2, 2).unwrap();
        let edited = s.engine.checkpoint();
        assert_ne!(edited, checkpoint);
        s.renderer_mut().settling = true;
        assert!(s.canvas_idle());
        assert!(key(&mut s, "z", true, true, false).handled);
        key(&mut s, "z", false, true, false);
        assert_eq!(s.engine.checkpoint(), edited, "history waits for the pending raster backing");
        s.renderer_mut().settling = false;
        s.frame(3, 3).unwrap();
        assert_eq!(s.engine.checkpoint(), checkpoint, "the accepted Undo runs after raster backing is ready");
        assert_live_artwork_eq(s.engine.document(), &before);
        s.frame(4, 4).unwrap();
        assert_eq!(s.engine.checkpoint(), checkpoint, "the shortcut runs once");
    }

    #[test]
    fn mask_paste_undo_waits_for_raster_backing() {
        undo_while_raster_backing_is_pending(true);
    }

    #[test]
    fn paint_undo_waits_for_raster_backing() {
        undo_while_raster_backing_is_pending(false);
    }

    fn shortcut(s: &mut UiSession<Recorder>, name: &str) {
        assert!(key(s, name, true, true, false).handled);
        key(s, name, false, true, false);
    }

    fn has_document_request(s: &UiSession<Recorder>) -> bool {
        s.state.requests.iter().any(|request| matches!(request.kind, HostRequestKind::Document { .. }))
    }

    #[test]
    fn queued_undo_undo_redo_preserves_history_order() {
        let mut s = clip_session();
        select(&mut s, Some(rectangle([10., 20., 30., 40.])));
        layer(&mut s, LayerAction::FillSelection);
        s.frame(2, 2).unwrap();
        let first = s.engine.document().clone();
        let first_checkpoint = s.engine.checkpoint();
        layer(&mut s, LayerAction::FillSelection);
        s.frame(3, 3).unwrap();
        let second_checkpoint = s.engine.checkpoint();
        assert_ne!(first_checkpoint, second_checkpoint);
        assert!(!s.engine.can_redo());
        s.renderer_mut().settling = true;
        for name in ["z", "z", "y"] { shortcut(&mut s, name); }
        assert_eq!(s.engine.checkpoint(), second_checkpoint);
        s.renderer_mut().settling = false;
        for tick in 4..8 { s.frame(tick, tick).unwrap(); }
        assert_eq!(s.engine.checkpoint(), first_checkpoint);
        assert_live_artwork_eq(s.engine.document(), &first);
        shortcut(&mut s, "y");
        s.frame(8, 8).unwrap();
        assert_eq!(s.engine.checkpoint(), second_checkpoint, "the remaining Redo is the second fill");
    }

    #[test]
    fn queued_paste_request_waits_for_the_preceding_undo() {
        let mut s = clip_session();
        let original = s.engine.document().clone();
        let checkpoint = s.engine.checkpoint();
        invoke(&mut s, CommandId::AddLayer);
        s.frame(2, 2).unwrap();
        let edited = s.engine.checkpoint();
        s.renderer_mut().settling = true;
        shortcut(&mut s, "z");
        shortcut(&mut s, "v");
        assert!(!has_document_request(&s), "Paste must not capture the pre-Undo document");
        assert_eq!(s.engine.checkpoint(), edited);
        s.renderer_mut().settling = false;
        for tick in 3..7 { s.frame(tick, tick).unwrap(); }
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert_live_artwork_eq(s.engine.document(), &original);
        assert!(matches!(pending(&s).1, DocumentRequest::Paste { mode: PasteMode::Paste }));
        assert_eq!(s.state.requests.iter().filter(|request| matches!(request.kind, HostRequestKind::Document { .. })).count(), 1);
    }

    #[test]
    fn queued_clipboard_actions_do_not_cross_renderer_or_document_activation() {
        for replace_renderer in [false, true] {
            let mut s = clip_session();
            invoke(&mut s, CommandId::AddLayer);
            s.frame(2, 2).unwrap();
            let edited = s.engine.document().clone();
            let checkpoint = s.engine.checkpoint();
            s.renderer_mut().settling = true;
            shortcut(&mut s, "z");
            shortcut(&mut s, "v");
            assert!(!has_document_request(&s));
            if replace_renderer {
                s.replace_renderer(Recorder { tiled_sources: true, ..Default::default() }).unwrap();
            } else {
                s.inherit_window_state(&clip_session()).unwrap();
                s.renderer_mut().settling = false;
            }
            for tick in 3..7 { s.frame(tick, tick).unwrap(); }
            assert_eq!(s.engine.checkpoint(), checkpoint);
            assert_live_artwork_eq(s.engine.document(), &edited);
            assert!(!has_document_request(&s), "retired clipboard work cannot request Paste for a new owner");
        }
    }

    fn pen_contact_after_queued_undo(undo_during_contact: bool) {
        let mut s = clip_session();
        let original = s.engine.document().clone();
        let checkpoint = s.engine.checkpoint();
        let target = original.working.target;
        invoke(&mut s, CommandId::AddLayer);
        let removed = s.engine.document().working.occurrence.unwrap();
        s.frame(2, 2).unwrap();
        s.renderer_mut().settling = true;
        shortcut(&mut s, "z");
        pen_at(&mut s, 10, PenPhase::Down, [100., 100.]);
        if undo_during_contact { shortcut(&mut s, "z"); }
        pen_at(&mut s, 11, PenPhase::Up, [110., 100.]);
        s.renderer_mut().settling = false;
        for tick in 3..9 { s.frame(tick, tick).unwrap(); }
        assert!(s.engine.document().scene().occurrence(removed).is_none());
        assert_eq!(s.engine.document().working.target, target);
        assert_eq!(s.engine.metrics().committed_strokes, 1);
        shortcut(&mut s, "z");
        s.frame(9, 9).unwrap();
        assert_eq!(s.engine.checkpoint(), checkpoint, "Undoing the new stroke returns to the original layer");
        assert_live_artwork_eq(s.engine.document(), &original);
    }

    #[test]
    fn queued_pen_contact_starts_after_the_preceding_undo() {
        pen_contact_after_queued_undo(false);
    }

    #[test]
    fn undo_during_a_delayed_pen_contact_does_not_split_or_stall_it() {
        pen_contact_after_queued_undo(true);
    }

    #[test]
    fn closing_drawing_discards_deferred_commands_and_contacts() {
        let mut s = clip_session();
        invoke(&mut s, CommandId::AddLayer);
        s.frame(2, 2).unwrap();
        let checkpoint = s.engine.checkpoint();
        s.renderer_mut().settling = true;
        shortcut(&mut s, "z");
        pen_at(&mut s, 10, PenPhase::Down, [100., 100.]);
        pen_at(&mut s, 11, PenPhase::Up, [110., 100.]);
        s.request_session_close().unwrap();
        s.renderer_mut().settling = false;
        for tick in 3..7 { s.frame(tick, tick).unwrap(); }
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert_eq!(s.engine.metrics().committed_strokes, 0);
        assert!(s.frame_demand() == layer_render::FrameDemand::Wait);
    }

    #[test]
    fn undo_after_pen_lift_waits_for_the_first_stroke_frame() {
        let mut s = clip_session();
        let original = s.engine.document().clone();
        let checkpoint = s.engine.checkpoint();
        pen_at(&mut s, 10, PenPhase::Down, [100., 100.]);
        pen_at(&mut s, 11, PenPhase::Up, [110., 100.]);
        shortcut(&mut s, "z");
        for tick in 2..8 { s.frame(tick, tick).unwrap(); }
        assert_eq!(s.engine.metrics().committed_strokes, 1);
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert_live_artwork_eq(s.engine.document(), &original);
    }

    #[test]
    fn paste_after_pen_lift_waits_for_the_stroke() {
        let mut s = clip_session();
        pen_at(&mut s, 10, PenPhase::Down, [100., 100.]);
        pen_at(&mut s, 11, PenPhase::Up, [110., 100.]);
        shortcut(&mut s, "v");
        assert!(!has_document_request(&s), "Paste must not capture the document before the stroke");
        for tick in 2..8 { s.frame(tick, tick).unwrap(); }
        assert_eq!(s.engine.metrics().committed_strokes, 1);
        assert!(matches!(pending(&s).1, DocumentRequest::Paste { mode: PasteMode::Paste }));
    }

    #[test]
    fn deferrable_shortcuts_after_pen_lift_queue_while_active_stroke_commits() {
        for settle_before_shortcut in [false, true] {
            let mut s = clip_session();
            let original = s.engine.document().clone();
            let checkpoint = s.engine.checkpoint();
            pen_at(&mut s, 10, PenPhase::Down, [100., 100.]);
            pen_at(&mut s, 11, PenPhase::Move, [120., 100.]);
            s.frame(20_000_000, 20_000_000).unwrap();
            assert!(s.engine.has_active_stroke());
            pen_at(&mut s, 12, PenPhase::Up, [140., 100.]);
            if settle_before_shortcut {
                s.renderer_mut().settling = true;
                s.frame(30_000_000, 30_000_000).unwrap();
            }
            assert!(!s.pen_contact && s.engine.has_active_stroke());
            shortcut(&mut s, "z");
            s.renderer_mut().settling = false;
            for tick in 4..14 { s.frame(tick * 10_000_000, tick * 10_000_000).unwrap(); }
            assert_eq!(s.engine.metrics().committed_strokes, 1);
            assert_eq!(s.engine.checkpoint(), checkpoint, "settle_before_shortcut={settle_before_shortcut}");
            assert_eq!(s.engine.undo_len(), 0);
            assert_eq!(s.engine.redo_len(), 1);
            assert!(s.command(CommandId::Redo).enabled);
            assert!(!s.command(CommandId::Undo).enabled);
            assert_live_artwork_eq(s.engine.document(), &original);
        }

        let mut paste = clip_session();
        pen_at(&mut paste, 10, PenPhase::Down, [100., 100.]);
        pen_at(&mut paste, 11, PenPhase::Move, [120., 100.]);
        paste.frame(20_000_000, 20_000_000).unwrap();
        assert!(paste.engine.has_active_stroke());
        pen_at(&mut paste, 12, PenPhase::Up, [140., 100.]);
        assert!(!paste.pen_contact && paste.engine.has_active_stroke());
        shortcut(&mut paste, "v");
        assert!(!has_document_request(&paste));
        for tick in 4..14 { paste.frame(tick * 10_000_000, tick * 10_000_000).unwrap(); }
        assert_eq!(paste.engine.metrics().committed_strokes, 1);
        assert!(matches!(pending(&paste).1, DocumentRequest::Paste { mode: PasteMode::Paste }));

        let mut button = clip_session();
        let checkpoint = button.engine.checkpoint();
        bind(&mut button, "pen.button.secondary", "command.Undo");
        pen_at(&mut button, 10, PenPhase::Down, [100., 100.]);
        pen_at(&mut button, 11, PenPhase::Move, [120., 100.]);
        button.frame(20_000_000, 20_000_000).unwrap();
        assert!(button.engine.has_active_stroke());
        pen_at(&mut button, 12, PenPhase::Up, [140., 100.]);
        button.input(UiInput::PenButton { button: PenButton::Secondary, pressed: true , position: None }).unwrap();
        button.input(UiInput::PenButton { button: PenButton::Secondary, pressed: false , position: None }).unwrap();
        for tick in 4..14 { button.frame(tick * 10_000_000, tick * 10_000_000).unwrap(); }
        assert_eq!(button.engine.metrics().committed_strokes, 1);
        assert_eq!(button.engine.checkpoint(), checkpoint);
        assert_eq!(button.engine.redo_len(), 1);
    }

    #[test]
    fn tool_and_size_shortcuts_run_after_pen_lift_while_active_stroke_commits() {
        for settle_before_shortcut in [false, true] {
            let mut s = clip_session();
            let (preset, diameter) = (s.state.brush.preset, s.state.brush.diameter);
            pen_at(&mut s, 10, PenPhase::Down, [100., 100.]);
            pen_at(&mut s, 11, PenPhase::Move, [120., 100.]);
            s.frame(20_000_000, 20_000_000).unwrap();
            pen_at(&mut s, 12, PenPhase::Up, [140., 100.]);
            if settle_before_shortcut {
                s.renderer_mut().settling = true;
                s.frame(30_000_000, 30_000_000).unwrap();
            }
            assert!(!s.pen_contact && s.engine.has_active_stroke());
            assert!(key(&mut s, "]", true, false, false).handled);
            key(&mut s, "]", false, false, false);
            assert!(s.state.brush.preset == preset && s.state.brush.diameter > diameter);
            assert!(key(&mut s, "j", true, false, false).handled);
            key(&mut s, "j", false, false, false);
            assert_eq!(s.state.brush.tool, Tool::Blend, "settle_before_shortcut={settle_before_shortcut}");
            s.renderer_mut().settling = false;
            for tick in 4..14 { s.frame(tick * 10_000_000, tick * 10_000_000).unwrap(); }
            assert_eq!(s.engine.metrics().committed_strokes, 1);
            assert_eq!(s.engine.undo_len(), 1);
            assert_eq!(s.state.brush.tool, Tool::Blend);
        }
    }

    #[test]
    fn shortcuts_during_held_contact_stay_blocked_and_leave_stroke_intact() {
        for held_unready in [false, true] {
            let mut s = clip_session();
            let before = s.engine.checkpoint();
            let preset = s.state.brush.preset;
            if held_unready {
                s.renderer_mut().painting_unready = true;
            }
            pen_at(&mut s, 10, PenPhase::Down, [100., 100.]);
            pen_at(&mut s, 11, PenPhase::Move, [120., 100.]);
            s.frame(20_000_000, 20_000_000).unwrap();
            shortcut(&mut s, "z");
            shortcut(&mut s, "v");
            key(&mut s, "e", true, false, false);
            key(&mut s, "e", false, false, false);
            pen_at(&mut s, 12, PenPhase::Up, [140., 100.]);
            s.renderer_mut().painting_unready = false;
            for tick in 4..14 { s.frame(tick * 10_000_000, tick * 10_000_000).unwrap(); }
            assert_eq!(s.engine.metrics().committed_strokes, 1, "held_unready={held_unready}");
            assert_ne!(s.engine.checkpoint(), before, "held_unready={held_unready}");
            assert_eq!(s.engine.undo_len(), 1);
            assert_eq!(s.engine.redo_len(), 0);
            assert!(!has_document_request(&s));
            assert!(painting_with(&s, preset));
        }
    }

    type RecordedLeg = (f32, Vec<(u32, f32)>);

    fn recorded_legs(s: &UiSession<Recorder>) -> Vec<RecordedLeg> {
        let recs = layer_engine::recording::read(s.engine.recording.lock().unwrap().bytes().unwrap().as_slice()).unwrap();
        let mut contacts = Vec::new();
        for r in &recs {
            if let layer_engine::recording::Record::Contact(json) = r {
                let c: layer_engine::recording::Contact = serde_json::from_str(json).unwrap();
                contacts.push((c.brush.diameter, Vec::new()));
            }
        }
        for r in &recs {
            if let layer_engine::recording::Record::Ink { contact, ordinal, ink } = *r {
                contacts[(contact - 1) as usize].1.push((ordinal, ink.diameter));
            }
        }
        contacts
    }

    fn contact_sizes_across_brush_change(preset: Option<u32>, deferred: bool, during_contact: bool, toolbar: bool) -> (Vec<Vec<[f32; 2]>>, Vec<RecordedLeg>) {
        let mut s = clip_session();
        if let Some(id) = preset { s.select_brush(id).unwrap(); }
        let resize = |s: &mut UiSession<Recorder>, value: f32| {
            let action = if toolbar {
                s.test_wrap_control(ControlSurface::ToolPanel, UiAction::SetToolSetting { id: "size".into(), value }).unwrap()
            } else { UiAction::SetBrushSize { value } };
            s.dispatch(action).unwrap();
        };
        resize(&mut s, 19.);
        if deferred {
            if toolbar { s.dispatch(UiAction::SetLayerOpacity { id: None, opacity: 0.5 }).unwrap(); }
            else { invoke(&mut s, CommandId::AddLayer); }
            s.frame(2, 2).unwrap();
            s.renderer_mut().settling = true;
            shortcut(&mut s, "z");
            assert!(s.deferred_edits.iter().any(|edit| matches!(edit.input,
                crate::session::deferred_edits::EditInput::Action(UiAction::Invoke { command: CommandId::Undo }))));
        }
        let context = s.state().toolbar_context();
        s.engine.recording.lock().unwrap().start("test").unwrap();
        pen_at(&mut s, 10, PenPhase::Down, [100., 100.]);
        if during_contact { resize(&mut s, 43.); }
        pen_at(&mut s, 11, PenPhase::Up, [110., 100.]);
        if !during_contact { resize(&mut s, 43.); }
        pen_at(&mut s, 20, PenPhase::Down, [150., 100.]);
        pen_at(&mut s, 21, PenPhase::Up, [160., 100.]);
        s.renderer_mut().settling = false;
        let mut contacts = Vec::new();
        for tick in 3..13 {
            let before = s.engine.metrics().committed_strokes;
            let dabs = s.renderer_mut().recorded_dabs.len();
            s.frame(tick, tick).unwrap();
            if s.engine.metrics().committed_strokes != before {
                contacts.push(s.renderer_mut().recorded_dabs[dabs..].iter().map(|dab| dab.radii).collect());
            }
        }
        s.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        assert_eq!(contacts.len(), 2, "both contacts commit without stalling");
        assert_eq!(s.engine.configured_brush().diameter, 43.);
        assert_eq!(s.state.brush.diameter, 43.);
        if toolbar {
            assert_eq!(s.state().toolbar_context(), context);
            let document = s.engine.document();
            assert_eq!(document.scene().occurrence(document.working.occurrence.unwrap()).unwrap().opacity, 1.);
        }
        (contacts, recorded_legs(&s))
    }

    #[test]
    fn queued_contact_keeps_the_brush_size_from_down_when_size_changes_during_contact() {
        let (immediate, _) = contact_sizes_across_brush_change(None, false, true, false);
        assert_ne!(immediate[0][0], immediate[1][0]);
        for toolbar in [false, true] {
            assert_eq!(contact_sizes_across_brush_change(None, false, true, toolbar).0, immediate);
            assert_eq!(contact_sizes_across_brush_change(None, true, true, toolbar).0, immediate);
        }
        let gpen = Some(layer_core::DefaultBrushPreset::GPen as u32);
        for deferred in [false, true] {
            for toolbar in [false, true] {
                let (_, legs) = contact_sizes_across_brush_change(gpen, deferred, true, toolbar);
                assert_eq!(legs, vec![(19.0, vec![(1, 43.0)]), (43.0, vec![])], "deferred={deferred} toolbar={toolbar}");
            }
        }
    }

    #[test]
    fn queued_contact_brush_size_changes_after_up_apply_to_the_next_contact() {
        let (immediate, _) = contact_sizes_across_brush_change(None, false, false, false);
        assert_ne!(immediate[0][0], immediate[1][0]);
        for toolbar in [false, true] {
            assert_eq!(contact_sizes_across_brush_change(None, false, false, toolbar).0, immediate);
            assert_eq!(contact_sizes_across_brush_change(None, true, false, toolbar).0, immediate);
        }
        let gpen = Some(layer_core::DefaultBrushPreset::GPen as u32);
        for deferred in [false, true] {
            for toolbar in [false, true] {
                let (_, legs) = contact_sizes_across_brush_change(gpen, deferred, false, toolbar);
                assert_eq!(legs, vec![(19.0, vec![]), (43.0, vec![])], "deferred={deferred} toolbar={toolbar}");
            }
        }
    }

    #[test]
    fn waiting_working_setters_stay_between_pen_samples_and_stop_at_boundaries() {
        use crate::session::deferred_edits::EditInput;
        let kind_of = |edit: &crate::session::deferred_edits::DeferredEdit| -> &'static str {
            match &edit.input {
                EditInput::Pen { event, .. } => match event.phase {
                    PenPhase::Down => "down",
                    PenPhase::Move => "move",
                    PenPhase::Up => "up",
                    PenPhase::Cancel => "cancel",
                    PenPhase::Hover => "hover",
                },
                EditInput::Action(UiAction::Invoke { command: CommandId::Undo }) => "undo",
                EditInput::Action(UiAction::SetBrushSize { .. }) => "size",
                EditInput::Action(UiAction::SelectBrush { .. }) => "brush",
                EditInput::Action(UiAction::Control { input }) => match input {
                    ControlInput::Activate { action, .. } if matches!(action.as_ref(), UiAction::SetToolSetting { id, .. } if id == "size") => "wrap_size",
                    ControlInput::Down { .. } => "ctl_down",
                    ControlInput::Move { .. } => "ctl_move",
                    ControlInput::Lost { .. } => "ctl_lost",
                    ControlInput::Cancel { .. } => "ctl_cancel",
                    _ => "ctl_other",
                },
                EditInput::Action(UiAction::SetToolSetting { id, .. }) if id == "hardness" => "hardness",
                EditInput::Action(UiAction::SetColor { .. }) => "color",
                _ => "other",
            }
        };
        let queue_kinds = |s: &UiSession<Recorder>| -> Vec<&'static str> {
            s.deferred_edits.iter().map(kind_of).collect()
        };
        let queued_undo_session = |toolbar: bool| {
            let mut s = clip_session();
            s.dispatch(UiAction::SetBrushSize { value: 19. }).unwrap();
            if toolbar { s.dispatch(UiAction::SetLayerOpacity { id: None, opacity: 0.5 }).unwrap(); }
            else { invoke(&mut s, CommandId::AddLayer); }
            s.frame(2, 2).unwrap();
            s.renderer_mut().settling = true;
            shortcut(&mut s, "z");
            s
        };

        for toolbar in [false, true] {
            let mut s = queued_undo_session(toolbar);
            pen_at(&mut s, 10, PenPhase::Down, [100., 100.]);
            let act = if toolbar {
                s.test_wrap_control(ControlSurface::ToolPanel, UiAction::SetToolSetting { id: "size".into(), value: 43. }).unwrap()
            } else { UiAction::SetBrushSize { value: 43. } };
            s.dispatch(act).unwrap();
            pen_at(&mut s, 11, PenPhase::Up, [110., 100.]);
            assert_eq!(queue_kinds(&s), vec!["undo", "down", if toolbar { "wrap_size" } else { "size" }, "up"], "toolbar={toolbar}");
        }

        let mut after_up = queued_undo_session(false);
        pen_at(&mut after_up, 10, PenPhase::Down, [100., 100.]);
        pen_at(&mut after_up, 11, PenPhase::Up, [110., 100.]);
        after_up.dispatch(UiAction::SetBrushSize { value: 43. }).unwrap();
        assert_eq!(queue_kinds(&after_up), vec!["undo", "down", "up", "size"]);

        let mut boundary = queued_undo_session(false);
        pen_at(&mut boundary, 10, PenPhase::Down, [100., 100.]);
        boundary.dispatch(UiAction::SetBrushSize { value: 43. }).unwrap();
        boundary.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Pencil as u32 }).unwrap();
        pen_at(&mut boundary, 11, PenPhase::Up, [110., 100.]);
        assert_eq!(queue_kinds(&boundary), vec!["undo", "down", "size", "up", "brush"]);

        let mut non_working = queued_undo_session(false);
        pen_at(&mut non_working, 10, PenPhase::Down, [100., 100.]);
        non_working.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.3 }).unwrap();
        pen_at(&mut non_working, 11, PenPhase::Up, [110., 100.]);
        assert_eq!(queue_kinds(&non_working), vec!["undo", "down", "up", "hardness"]);

        for tail in ["lost", "cancel"] {
            let mut s = queued_undo_session(true);
            let size_ref = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
            let cid = UiSession::<Recorder>::test_contact_id(91);
            pen_at(&mut s, 10, PenPhase::Down, [100., 100.]);
            let down = UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(25.), gesture_id: 0 };
            let mv = UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Move, value: Some(43.), gesture_id: 0 };
            assert!(s.dispatch(ControlInput::down(size_ref, cid, s.state.phone.turn_generation, down)).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::moved(cid, mv)).unwrap().control_admitted);
            let end = if tail == "lost" { ControlInput::lost(cid) } else { ControlInput::cancel(cid) };
            assert!(s.dispatch(end).unwrap().control_admitted);
            pen_at(&mut s, 11, PenPhase::Up, [110., 100.]);
            let expected_end = if tail == "lost" { "ctl_lost" } else { "ctl_cancel" };
            assert_eq!(queue_kinds(&s), vec!["undo", "down", "ctl_down", "ctl_move", expected_end, "up"]);
        }

        let mut mask = clip_session();
        invoke(&mut mask, CommandId::QuickMask);
        mask.frame(2, 2).unwrap();
        mask.renderer_mut().settling = true;
        shortcut(&mut mask, "z");
        pen_at(&mut mask, 10, PenPhase::Down, [100., 100.]);
        mask.dispatch(UiAction::SetColor { rgba: [0.2, 0.4, 0.8, 1.0] }).unwrap();
        pen_at(&mut mask, 11, PenPhase::Up, [110., 100.]);
        let kinds = queue_kinds(&mask);
        let up_pos = kinds.iter().position(|k| *k == "up").unwrap();
        if let Some(color_pos) = kinds.iter().position(|k| *k == "color") {
            assert!(up_pos < color_pos, "mask color must not move before Up: {kinds:?}");
        }

        let mut overflow = queued_undo_session(false);
        pen_at(&mut overflow, 1, PenPhase::Down, [100., 100.]);
        for i in 2..=layer_engine::MAX_CONTACT_POINTS {
            pen_at(&mut overflow, i as u64, PenPhase::Move, [100. + i as f32 * 0.2, 100.]);
        }
        overflow.dispatch(UiAction::SetBrushSize { value: 43. }).unwrap();
        pen_at(&mut overflow, (layer_engine::MAX_CONTACT_POINTS + 1) as u64, PenPhase::Move, [160., 100.]);
        let kinds = queue_kinds(&overflow);
        let size_pos = kinds.iter().position(|k| *k == "size").unwrap();
        let up_pos = kinds.iter().rposition(|k| *k == "up").unwrap();
        assert!(size_pos < up_pos, "overflow must keep tagged setter before promoted Up: size={size_pos} up={up_pos}");

        let mut retired = queued_undo_session(false);
        pen_at(&mut retired, 10, PenPhase::Down, [100., 100.]);
        retired.dispatch(UiAction::SetBrushSize { value: 43. }).unwrap();
        let cancel = {
            let mut e = event(&retired, 11, PenPhase::Cancel, 1.);
            e.surface_position = on_surface(&retired, Point { x: 100., y: 100. });
            e
        };
        retired.admit_pen(cancel);
        pen_at(&mut retired, 20, PenPhase::Down, [140., 100.]);
        pen_at(&mut retired, 21, PenPhase::Up, [150., 100.]);
        assert_eq!(queue_kinds(&retired), vec!["undo", "size", "down", "up"]);
        retired.renderer_mut().settling = false;
        for tick in 3..15 { retired.frame(tick, tick).unwrap(); }
        assert_eq!(retired.state.brush.diameter, 43.);
        assert_eq!(retired.engine.metrics().committed_strokes, 1);

        let mut stray = queued_undo_session(false);
        let preset = stray.state.brush.preset;
        pen_at(&mut stray, 10, PenPhase::Move, [100., 100.]);
        assert_eq!(stray.working_write(None, preset, false, None), crate::session::deferred_edits::WorkingWrite::Ordinary);
        stray.dispatch(UiAction::SetBrushSize { value: 43. }).unwrap();
        pen_at(&mut stray, 11, PenPhase::Up, [110., 100.]);
        assert_eq!(queue_kinds(&stray), vec!["undo", "move", "up", "size"]);
    }

    #[test]
    fn queued_contact_keeps_its_capture_coordinates_after_many_navigation_changes() {
        let draw = |deferred| {
            let mut s = clip_session();
            if deferred {
                invoke(&mut s, CommandId::AddLayer);
                s.frame(2, 2).unwrap();
            }
            s.renderer_mut().settling = true;
            if deferred { shortcut(&mut s, "z"); }
            pen_at(&mut s, 10, PenPhase::Down, [100., 100.]);
            pen_at(&mut s, 11, PenPhase::Up, [110., 100.]);
            let captured_camera = s.state.camera.clone();
            for _ in 0..128 { s.gesture([200., 200.], [201., 200.], 1., 0.).unwrap(); }
            let navigated_camera = s.state.camera.clone();
            assert_ne!(captured_camera, navigated_camera, "navigation stays responsive while the contact waits");
            s.renderer_mut().settling = false;
            for tick in 3..9 { s.frame(tick, tick).unwrap(); }
            assert_eq!(s.engine.metrics().committed_strokes, 1);
            assert_eq!(s.state.camera, navigated_camera, "replaying an old contact preserves the current view");
            s.renderer_mut().recorded_dabs.iter().map(|dab| dab.center).collect::<Vec<_>>()
        };
        let immediate = draw(false);
        assert!(!immediate.is_empty());
        assert_eq!(draw(true), immediate);
    }

    fn mixed_region_selection(s: &mut UiSession<Recorder>) -> [OccurrenceHandle; 3] {
        let paint = s.engine.document().working.occurrence.unwrap();
        let images = ["First photo", "Second photo"].map(|name| {
            let image = layer_core::ImageObject::new(rgba8_source([40, 30], |_, _| [255; 4]).into());
            let (layer, edit) = s.engine.document().create_object_layer_edit(name, image, None, 0).unwrap();
            s.layer_edit(edit).unwrap();
            layer
        });
        s.layer_edit(s.engine.document().select_occurrence_edit(images[1]).unwrap()).unwrap();
        let layers = [paint, images[0], images[1]];
        let mut working = s.engine.document().working.clone();
        working.layer_selection = layers.into();
        s.layer_edit(Edit::Working(working)).unwrap();
        select(s, Some(rectangle([10., 10., 20., 20.])));
        layers
    }

    #[test]
    fn copy_captures_the_active_layer_alone_before_its_properties() {
        let mut s = clip_session();
        let paint = s.engine.document().working.occurrence.unwrap();
        invoke(&mut s, CommandId::AddLayer);
        let doc = s.engine.document();
        let stack = RecordChange::insert(&doc.artwork.stacks, Stack { entries: vec![paint] });
        let mut group = Occurrence::new(OccurrenceContent::Stack(stack.handle), "Group");
        group.offset = [10, 20];
        let group = RecordChange::insert(&doc.artwork.occurrences, group);
        let root = doc.composition().result;
        let mut containing = doc.artwork.stacks.get(root).unwrap().clone();
        containing.entries.retain(|h| *h != paint);
        containing.entries.insert(0, group.handle);
        let mut occurrence = doc.scene().occurrence(paint).unwrap().clone();
        occurrence.offset = [7, 3];
        occurrence.blend = LayerBlend::Multiply;
        occurrence.attachment = layer_core::Attachment::None;
        occurrence.opacity = 0.4;
        occurrence.visible = false;
        let edit = Edit::Batch(vec![Edit::Stack(stack), Edit::Occurrence(group), Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, paint, Some(occurrence)).unwrap()), Edit::Stack(RecordChange::replace(&doc.artwork.stacks, root, Some(containing)).unwrap())]);
        s.layer_edit(edit).unwrap();
        s.layer_edit(s.engine.document().select_occurrence_edit(paint).unwrap()).unwrap();
        select(&mut s, Some(rectangle([30.2, 40., 130., 90.5])));
        assert!(s.command(CommandId::Copy).enabled, "{:?}", s.command_disabled_reason(CommandId::Copy));
        invoke(&mut s, CommandId::Copy);
        let (id, request) = pending(&s);
        assert!(matches!(request, DocumentRequest::Copy { merged: false, cut: false, pixels: false }));
        assert_eq!(s.command_disabled_reason(CommandId::Copy).as_deref(), Some("Wait for the current file operation"));
        let capture = s.capture_clipboard(id).unwrap();
        assert_eq!(capture.crop, [30, 40, 100, 51]);
        assert!(capture.coverage.is_some());
        assert!(capture.original.is_none());
        assert_eq!((capture.name.as_str(), capture.large), ("Current ink", false));
        let scene = capture.scene.view();
        let target = scene.source_target(paint).unwrap();
        assert_eq!(capture.scope, SceneScope::Raw(target), "only the active source, before occurrence properties");
        assert_eq!(scene.target_offset(target), [17, 23], "the group's offset is kept");
        let occurrence = scene.occurrence(paint).unwrap();
        assert!(!occurrence.visible && occurrence.opacity == 0.4 && occurrence.mask.is_none());
        assert!(scene.parent(paint).is_some());
        assert_eq!(occurrence.blend, LayerBlend::Multiply, "raw capture keeps authored properties untouched");
        s.complete_document_request(id, Ok(true)).unwrap();
        assert!(s.command(CommandId::Copy).enabled);

        invoke(&mut s, CommandId::CopyMerged);
        let (id, request) = pending(&s);
        assert!(matches!(request, DocumentRequest::Copy { merged: true, cut: false, pixels: false }));
        let merged = s.capture_clipboard(id).unwrap();
        assert_eq!(merged.scene.view().order().len(), s.engine.document().scene().order().len());
        assert_eq!(merged.scope, SceneScope::All);
        assert_eq!(merged.name, "Merged copy");
        s.complete_document_request(id, Ok(true)).unwrap();

        select(&mut s, None);
        invoke(&mut s, CommandId::Copy);
        let (id, _) = pending(&s);
        let whole = s.capture_clipboard(id).unwrap();
        assert_eq!(whole.crop, [0, 0, 400, 300], "without a selection the whole layer within the canvas");
        assert!(whole.coverage.is_none());
        s.complete_document_request(id, Ok(false)).unwrap();
    }

    #[test]
    fn select_all_on_an_untouched_photo_keeps_its_original_samples() {
        let mut s = clip_session();
        let photo = rgba8_source([400, 300], |x, y| [x as u8, y as u8, 9, 255]);
        s.import_layer_source("Photo", Arc::unwrap_or_clone(photo.clone())).unwrap();
        invoke(&mut s, CommandId::SelectAll);
        invoke(&mut s, CommandId::Copy);
        let (id, _) = pending(&s);
        let capture = s.capture_clipboard(id).unwrap();
        assert!(capture.coverage.is_none(), "Select All needs no coverage");
        assert!(capture.large == (400 * 300 > LARGE_CLIP_PIXELS));
        let original = capture.original.expect("the photo's own source");
        assert_eq!(*original, *s.engine.document().scene().paint_source(s.engine.document().working.occurrence.unwrap()).unwrap().base.as_ref().unwrap().image.storage().clone());
        s.complete_document_request(id, Ok(true)).unwrap();

        select(&mut s, Some(rectangle([10., 10., 50., 50.])));
        invoke(&mut s, CommandId::Copy);
        let (id, _) = pending(&s);
        assert!(s.capture_clipboard(id).unwrap().original.is_none(), "a selection composes the copy");
        s.complete_document_request(id, Ok(true)).unwrap();
    }

    #[test]
    fn copy_commands_explain_why_they_are_unavailable() {
        let mut s = clip_session();
        let reason = |s: &UiSession<Recorder>, command| s.command_disabled_reason(command);
        assert!(s.command(CommandId::Cut).enabled, "Cut removes whole layers without a pixel selection");
        assert_eq!(reason(&s, CommandId::PasteInto).as_deref(), Some("Make a selection to paste into"));
        assert!(s.command(CommandId::Copy).enabled && s.command(CommandId::CopyMerged).enabled);
        assert!(s.command(CommandId::PasteInPlace).enabled && s.command(CommandId::PasteImage).enabled);
        select(&mut s, Some(rectangle([500., 400., 600., 500.])));
        assert_eq!(reason(&s, CommandId::Copy).as_deref(), Some("The selection doesn't cover any of the canvas"));
        assert!(s.dispatch(UiAction::Invoke { command: CommandId::Copy }).is_err());
        assert!(s.state.requests.is_empty());
        select(&mut s, Some(rectangle([10., 10., 60., 60.])));
        assert!(s.command(CommandId::Cut).enabled && s.command(CommandId::PasteInto).enabled);
        let paint = s.engine.document().working.occurrence.unwrap();
        let paper = occurrence_handle(2).unwrap();
        s.layer_edit(s.engine.document().select_occurrence_edit(paper).unwrap()).unwrap();
        assert!(s.command(CommandId::Copy).enabled, "a fill layer supplies its own pixels");
        select(&mut s, None);
        insert_effect(&mut s, "gaussian_blur");
        select(&mut s, Some(rectangle([10., 10., 60., 60.])));
        assert_eq!(reason(&s, CommandId::Copy).as_deref(), Some("An effect layer has no pixels of its own"));
        assert!(s.command(CommandId::CopyMerged).enabled, "Copy Merged ignores the active layer");
        s.layer_edit(s.engine.document().select_occurrence_edit(paint).unwrap()).unwrap();
        let mut layer = s.engine.document().scene().occurrence(paint).unwrap().clone();
        layer.alpha_locked = true;
        s.layer_edit(Edit::Occurrence(RecordChange::replace(&s.engine.document().artwork.occurrences, paint, Some(layer)).unwrap())).unwrap();
        assert!(s.command(CommandId::Copy).enabled);
        assert_eq!(reason(&s, CommandId::Cut).as_deref(), Some("Alpha lock keeps transparency; unlock the layer first"));
        invoke(&mut s, CommandId::QuickMask);
        for command in [CommandId::Copy, CommandId::Cut, CommandId::CopyMerged] {
            assert_eq!(reason(&s, command).as_deref(), Some("Quick Mask edits the selection; leave it to copy artwork"));
        }
        for platform in Platform::ALL {
            for command in [CommandId::Copy, CommandId::Cut, CommandId::CopyMerged, CommandId::PasteInPlace, CommandId::PasteInto] {
                assert!(command.available_on(platform), "{command:?} on {platform:?}");
            }
            assert!(CommandId::PasteImage.available_on(platform));
        }
    }

    #[test]
    fn a_clip_is_document_pixels_only_where_the_colour_settings_match() {
        let color = DocumentColor { space: RgbSpace::DisplayP3, depth: SampleDepth::U16 };
        let clip = clip([4, 4], [0, 0], color);
        assert_eq!(clip.source_for(color).policy, layer_core::PaintBasePolicy::WorkingPixels);
        for other in [
            DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U16 },
            DocumentColor { space: RgbSpace::DisplayP3, depth: SampleDepth::U8 },
        ] {
            let source = clip.source_for(other);
            assert_eq!(source.policy, layer_core::PaintBasePolicy::SourceProfile);
            assert_eq!(source.image.interpretation, clip.source.interpretation, "an explicit profile");
        }
        let mut original = clip.clone();
        original.policy = layer_core::PaintBasePolicy::SourceProfile;
        assert_eq!(original.source_for(color).policy, layer_core::PaintBasePolicy::SourceProfile, "a copied photo keeps its original");
    }

    #[test]
    fn paste_preserves_position_and_shown_position_centres_in_one_step() {
        let mut s = clip_session();
        let before = s.engine.document().scene().order().len();
        let visible = clip([20, 10], [100, 50], s.engine.document().composition().color);
        s.paste_clip(&visible, PasteMode::Paste).unwrap();
        assert_eq!(s.engine.document().scene().order().len(), before + 1);
        assert_eq!(translation(&s), [100., 50.]);
        assert!(!s.operation.placing(), "no handles");
        let doc = s.engine.document();
        let layer = doc.scene().occurrence(doc.working.occurrence.unwrap()).unwrap();
        assert_eq!(layer.name.as_ref(), "Ink");
        assert_eq!(doc.target_extent(doc.working.target.unwrap()), [400, 300]);
        assert_eq!(doc.scene().paint_source(doc.working.occurrence.unwrap()).unwrap().base.as_ref().unwrap().image.extent, [20, 10]);
        assert_eq!(doc.scene().paint_source(doc.working.occurrence.unwrap()).unwrap().base.as_ref().unwrap().policy, layer_core::PaintBasePolicy::WorkingPixels);
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.document().scene().order().len(), before, "one undo step");

        s.state.camera.zoom = 8.;
        s.state.camera.center_on([30., 30.]);
        let hidden = clip([20, 10], [300, 250], s.engine.document().composition().color);
        s.paste_clip(&hidden, PasteMode::Paste).unwrap();
        assert_eq!(translation(&s), [300., 250.], "CSP Paste keeps even an off-screen position");
        invoke(&mut s, CommandId::Undo);
        s.paste_clip(&hidden, PasteMode::AtView).unwrap();
        assert_eq!(translation(&s), [20., 25.], "centred in the view");
        invoke(&mut s, CommandId::Undo);
        for (rotation, expected) in [(0., Some([21., 26.])), (0.3, None)] {
            s.state.camera.rotation = rotation;
            s.state.camera.center_on([30.5, 30.5]);
            s.paste_clip(&hidden, PasteMode::AtView).unwrap();
            let view = s.state.camera.surface_to_document64(s.state.camera.view_center().map(f64::from));
            let rounded = [(view[0] - 10.).round() as f32, (view[1] - 5.).round() as f32];
            assert_eq!(translation(&s), expected.unwrap_or(rounded), "paint rounds the F64 view centre, halves away from zero");
            assert_eq!(translation(&s), rounded);
            invoke(&mut s, CommandId::Undo);
        }
        s.state.camera.rotation = 0.;
        s.paste_clip(&hidden, PasteMode::InPlace).unwrap();
        assert_eq!(translation(&s), [300., 250.], "Paste in Place keeps the position");
        invoke(&mut s, CommandId::Undo);
        let wide = clip([600, 10], [0, 0], s.engine.document().composition().color);
        s.paste_clip(&wide, PasteMode::InPlace).unwrap();
        let doc = s.engine.document();
        assert_eq!(doc.target_extent(doc.working.target.unwrap()), [600, 300]);
        assert_eq!(doc.scene().paint_source(doc.working.occurrence.unwrap()).unwrap().base.as_ref().unwrap().image.extent, [600, 10]);
        invoke(&mut s, CommandId::Undo);
        s.state.settings.keymap = Some(crate::keymaps::KeymapRef { id: "photoshop".into(), revision: 11 });
        s.paste_clip(&hidden, PasteMode::Paste).unwrap();
        assert_eq!(translation(&s), [190., 145.], "Photoshop Paste centres in the document even when the view is panned");
    }

    #[test]
    fn paste_into_masks_a_new_image_layer_with_the_selection_in_one_step() {
        let mut s = clip_session();
        let selection = rectangle([110., 55., 115., 58.]);
        select(&mut s, Some(selection.clone()));
        let before = s.engine.document().clone();
        let clip = clip([20, 10], [100, 50], DocumentColor { space: RgbSpace::ProPhoto, depth: SampleDepth::U8 });
        s.paste_clip(&clip, PasteMode::Into).unwrap();
        let doc = s.engine.document();
        let handle = doc.working.occurrence.unwrap();
        let layer = doc.scene().occurrence(handle).unwrap();
        let object = doc.scene().object_handle(handle).expect("Paste Into makes an image layer");
        assert_eq!(doc.selected_objects(), [object].into());
        let pasted = doc.scene().object(object).unwrap();
        assert_eq!(pasted.affine, layer_core::Affine64([1., 0., 0., 1., 103., 52.]), "the clip is centred on the selection");
        assert_eq!(pasted.image.interpretation, clip.source.interpretation, "the image keeps its own colour interpretation");
        let mask = layer.mask.as_ref().expect("a mask from the selection");
        let (source, default_coverage, consumed) = (mask.source, doc.artwork.coverage.get(mask.source).unwrap().default_coverage, doc.working.selection.is_none());
        assert_eq!(crate::session::test_support::stored_selection(&mut s, source).unwrap().shape, selection.shape);
        assert_eq!(default_coverage, 0.);
        assert!(consumed, "the selection became the mask");
        invoke(&mut s, CommandId::Undo);
        assert_live_artwork_eq(s.engine.document(), &before);
        assert_eq!(s.engine.document().working.selection, before.working.selection, "one undo step restores the selection");
        select(&mut s, None);
        assert!(s.paste_clip(&clip, PasteMode::Into).is_err());
    }

    #[test]
    fn placed_and_pasted_names_keep_to_the_shared_name_limit() {
        let mut s = clip_session();
        let long = format!("  {}\u{7}photo.png", "a".repeat(300));
        let source = || Arc::unwrap_or_clone(rgba8_source([8, 8], |_, _| [1, 2, 3, 255]));
        let bounded = |name: &str| name.chars().count() == layer_core::MAX_NAME_CHARS && name.chars().all(|c| c == 'a');
        let layer_name = |s: &UiSession<Recorder>| {
            let doc = s.engine.document();
            doc.scene().occurrence(doc.working.occurrence.unwrap()).unwrap().name.clone()
        };
        s.place_layer_source(&long, source(), None).unwrap();
        assert!(bounded(&layer_name(&s)), "place");
        invoke(&mut s, CommandId::CancelTransform);
        let context = s.image_placement_context(None, None).unwrap();
        s.paste_layer_sources(vec![(long.clone(), source())], PasteMode::InPlace, &context).unwrap();
        assert!(bounded(&layer_name(&s)), "paste in place");
        let mut copied = clip([8, 8], [4, 4], DocumentColor::default());
        copied.name = long.clone();
        s.paste_clip(&copied, PasteMode::Paste).unwrap();
        assert!(bounded(&layer_name(&s)), "paste");
        select(&mut s, Some(rectangle([10., 10., 50., 50.])));
        s.paste_clip(&copied, PasteMode::Into).unwrap();
        assert!(bounded(&layer_name(&s)), "paste into");
        let kept = "é".repeat(layer_core::MAX_NAME_BYTES / 2);
        let mut object = layer_core::ImageObject::new(layer_core::Image::new(Arc::new(source())));
        object.affine = layer_core::Affine64([1., 0., 0., 1., 4., 4.]);
        retain_image_layers(&mut copied, vec![(kept.clone().into(), object)]);
        s.paste_clip(&copied, PasteMode::Paste).unwrap();
        assert_eq!(layer_name(&s).as_ref(), kept, "a copied image keeps the name the drawing admitted");
        assert!(s.place_layer_source("\u{7} ", source(), None).is_err(), "a name of only spaces and controls is refused");
        assert!(s.import_layer_source(&long, source()).is_err(), "import keeps names literally and refuses ones past the limit");
    }

    #[test]
    fn external_paste_keeps_full_size_and_in_place_uses_the_canvas_origin() {
        let mut s = clip_session();
        let image = || vec![("Clipboard image".to_string(), Arc::unwrap_or_clone(rgba8_source([40, 20], |_, _| [1; 4])))];
        let context = s.image_placement_context(None, None).unwrap();
        s.paste_layer_sources(image(), PasteMode::InPlace, &context).unwrap();
        assert!(!s.objects.placing());
        let doc = s.engine.document();
        let object = doc.scene().object_handle(doc.working.occurrence.unwrap()).unwrap();
        assert_eq!(doc.scene().object(object).unwrap().affine, layer_core::Affine64([1., 0., 0., 1., 0., 0.]));
        let context = s.image_placement_context(None, None).unwrap();
        s.paste_layer_sources(image(), PasteMode::Paste, &context).unwrap();
        assert!(s.objects.placing(), "an image from another app opens the placement handles");
        invoke(&mut s, CommandId::CancelTransform);
        let context = s.image_placement_context(None, None).unwrap();
        invoke(&mut s, CommandId::AddLayer);
        assert!(s.paste_layer_sources(image(), PasteMode::InPlace, &context).is_err(), "a stale context is refused");
    }

    #[test]
    fn external_images_paste_as_named_siblings_and_select_all_selects_canvas_pixels() {
        let mut s = clip_session();
        let image = |name: &str, extent| (name.to_string(), Arc::unwrap_or_clone(rgba8_source(extent, |_, _| [90, 120, 200, 255])));
        let context = s.image_placement_context(None, None).unwrap();
        s.paste_layer_sources(vec![image("First", [8, 6])], PasteMode::InPlace, &context).unwrap();
        let before = s.engine.document().clone();
        let first = before.working.occurrence.unwrap();
        let context = s.image_placement_context(None, None).unwrap();
        s.paste_layer_sources(vec![image("Wide", [9, 3]), image("Tall", [2, 11])], PasteMode::InPlace, &context).unwrap();
        let document = s.engine.document();
        let selected = document.working.layer_selection.clone();
        assert_eq!(selected.len(), 2);
        assert!(!selected.contains(&first));
        assert_eq!(document.selected_objects().len(), 2);
        assert_eq!(document.scene().occurrence(first), before.scene().occurrence(first));
        assert_eq!(document.scene().object_layer(first), before.scene().object_layer(first));
        let images = document.scene().children(None).iter().filter_map(|&id| {
            let object = document.scene().object_layer(id)?;
            assert_eq!(document.scene().parent(id), None);
            Some((document.scene().occurrence(id).unwrap().name.as_ref(), object.image.extent))
        }).collect::<Vec<_>>();
        assert_eq!(images, [("Wide", [9, 3]), ("Tall", [2, 11]), ("First", [8, 6])]);
        invoke(&mut s, CommandId::SelectAll);
        let document = s.engine.document();
        assert_eq!(document.working.layer_selection, selected);
        assert_eq!(document.working.selection.as_ref().unwrap().shape, rectangle([0., 0., 400., 300.]).shape);
        invoke(&mut s, CommandId::Copy);
        let (id, _) = pending(&s);
        let capture = s.capture_clipboard(id).unwrap();
        assert_eq!(capture.layers.as_ref().unwrap().roots.len(), 2);
        assert_eq!(capture.layer_captures().len(), 2);
        s.complete_document_request(id, Ok(false)).unwrap();
        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.document().working.selection.is_none(), "Select All is its own undo step");
        invoke(&mut s, CommandId::Undo);
        assert_live_artwork_eq(s.engine.document(), &before);
    }

    #[test]
    fn object_layer_cut_uses_retained_layers_and_undo_restores_named_siblings() {
        let mut s = clip_session();
        let context = s.image_placement_context(None, None).unwrap();
        let images = ["First", "Second"].map(|name| (name.into(), Arc::unwrap_or_clone(rgba8_source([8, 6], |_, _| [255; 4])))).to_vec();
        s.paste_layer_sources(images, PasteMode::InPlace, &context).unwrap();
        let before = s.engine.document().clone();
        let selected = before.working.layer_selection.clone();
        invoke(&mut s, CommandId::Cut);
        let (id, _) = pending(&s);
        let capture = s.capture_clipboard(id).unwrap();
        assert_eq!(capture.layers.as_ref().unwrap().roots.len(), 2);
        assert!(capture.layer_captures().is_empty(), "whole object layers retain their original images");
        let extent = [capture.crop[2], capture.crop[3]];
        let copied = capture.finish("object-layers".into(), rgba8_source(extent, |_, _| [0; 4]), vec![]).unwrap();
        assert_live_artwork_eq(s.engine.document(), &before);
        s.complete_document_request(id, Ok(true)).unwrap();
        assert!(selected.iter().all(|&layer| s.engine.document().scene().occurrence(layer).is_none()));
        invoke(&mut s, CommandId::Undo);
        assert_live_artwork_eq(s.engine.document(), &before);
        s.paste_clip(&copied, PasteMode::InPlace).unwrap();
        let document = s.engine.document();
        assert_eq!(document.working.layer_selection.len(), 2);
        assert!(document.working.layer_selection.is_disjoint(&selected));
        let names = document.scene().order().iter().filter(|id| document.working.layer_selection.contains(id))
            .map(|id| document.scene().occurrence(*id).unwrap().name.as_ref()).collect::<Vec<_>>();
        assert_eq!(names, ["First", "Second"]);
        for id in &document.working.layer_selection { assert_eq!(document.scene().object_layer(*id).unwrap().image.extent, [8, 6]); }
        invoke(&mut s, CommandId::Undo);
        assert_live_artwork_eq(s.engine.document(), &before);
    }

    #[test]
    fn focused_object_layer_mask_takes_precedence_over_derived_object_selection() {
        let mut s = clip_session();
        let context = s.image_placement_context(None, None).unwrap();
        s.paste_layer_sources(vec![("Photo".into(), Arc::unwrap_or_clone(rgba8_source([20, 10], |_, _| [255; 4])))], PasteMode::InPlace, &context).unwrap();
        let mask = focused_mask(&mut s);
        assert_eq!(s.engine.document().selected_objects().len(), 1);
        invoke(&mut s, CommandId::Copy);
        let (id, _) = pending(&s);
        let capture = s.capture_clipboard(id).unwrap();
        assert_eq!(capture.scope, SceneScope::Raw(mask));
        assert!(capture.layers.is_none());
        s.complete_document_request(id, Ok(true)).unwrap();
        for external in [false, true] {
            let before = s.engine.document().clone();
            let copied = clip([4, 4], [0, 0], before.composition().color);
            if external {
                let context = s.image_placement_context(None, None).unwrap();
                s.paste_layer_sources(vec![("Mask pixels".into(), (*copied.source).clone())], PasteMode::InPlace, &context).unwrap();
            } else {
                s.paste_clip(&copied, PasteMode::InPlace).unwrap();
            }
            s.frame(2, 2).unwrap();
            assert_eq!(s.engine.document().scene().order(), before.scene().order());
            assert_eq!(s.engine.document().artwork.objects.iter().collect::<Vec<_>>(), before.artwork.objects.iter().collect::<Vec<_>>());
            let operations = &s.renderer_mut().pending_operations;
            assert_eq!(operations.len(), 1);
            assert!(operations.iter().all(|(target, operation)| *target == mask && matches!(operation.kind, RasterOperationKind::Bake { .. })));
            invoke(&mut s, CommandId::Undo);
            assert_live_artwork_eq(s.engine.document(), &before);
        }
    }

    #[test]
    fn converted_layer_clips_keep_hierarchy_masks_originals_and_atomic_paste() {
        let mut source_session = clip_session();
        let first = source_session.engine.document().working.occurrence.unwrap();
        let original_pixels = rgba8_source([2, 1], |x, _| [31 + x as u8, 73, 127, 255]);
        source_session.import_layer_source("Original", Arc::unwrap_or_clone(original_pixels)).unwrap();
        let second = source_session.engine.document().working.occurrence.unwrap();
        let document = source_session.engine.document();
        let original = document.scene().paint_source(second).unwrap().base.as_ref().unwrap().image.storage().clone();
        let OccurrenceContent::Paint(handle) = document.scene().occurrence(first).unwrap().content else { unreachable!() };
        let mut paint = document.artwork.paint.get(handle).unwrap().clone();
        paint.base = Some(layer_core::PaintBase { image: rgba8_source([2, 1], |_, _| [64, 128, 192, 128]).into(), offset: [0; 2], policy: layer_core::PaintBasePolicy::WorkingPixels });
        source_session.layer_edit(Edit::Paint(RecordChange::replace(&document.artwork.paint, handle, Some(paint)).unwrap())).unwrap();
        layer(&mut source_session, LayerAction::AddMask { id: occurrence_token(second), replace: false });
        let document = source_session.engine.document();
        let mut masked = document.scene().occurrence(second).unwrap().clone();
        masked.opacity = 0.375;
        masked.blend = LayerBlend::Multiply;
        let mask = masked.mask.as_mut().unwrap();
        mask.offset = [7, 11]; mask.linked = false; mask.enabled = false; mask.inverted = true;
        source_session.layer_edit(Edit::Occurrence(RecordChange::replace(&document.artwork.occurrences, second, Some(masked)).unwrap())).unwrap();
        invoke(&mut source_session, CommandId::EditLayerContent);
        let edit = source_session.engine.document().group_layers_edit(&[first, second], LayerBlend::Normal, "Clipboard group").unwrap();
        source_session.layer_edit(edit).unwrap();
        let group = *source_session.engine.document().scene().order().iter().find(|h| source_session.engine.document().scene().occurrence(**h).unwrap().name.as_ref() == "Clipboard group").unwrap();
        let edit = source_session.engine.document().select_occurrence_edit(group).unwrap();
        source_session.layer_edit(edit).unwrap();
        let document = source_session.engine.document();
        let mut occurrence = document.scene().occurrence(group).unwrap().clone();
        occurrence.offset = [20, 30]; occurrence.opacity = 0.625;
        source_session.layer_edit(Edit::Occurrence(RecordChange::replace(&document.artwork.occurrences, group, Some(occurrence)).unwrap())).unwrap();
        invoke(&mut source_session, CommandId::Copy);
        let (id, _) = pending(&source_session);
        let capture = source_session.capture_clipboard(id).unwrap();
        let extent = [capture.crop[2], capture.crop[3]];
        let copied = capture.finish("convert-layers".into(), rgba8_source(extent, |_, _| [0; 4]), vec![]).unwrap();
        source_session.complete_document_request(id, Ok(true)).unwrap();
        let retained = copied.layers.as_ref().unwrap().clone();
        let source_artwork = retained.scene.artwork.clone();
        let colors = [DocumentColor { space: RgbSpace::DisplayP3, depth: SampleDepth::U16 }, DocumentColor { space: RgbSpace::ProPhoto, depth: SampleDepth::F32 }];
        for color in colors {
            let mut converted = copied.clone();
            converted.convert_layers(color, 16 * 1024 * 1024, || false).unwrap();
            assert_eq!(converted.layers.as_ref().unwrap().scene.view().composition().color, color);
            assert!(Arc::ptr_eq(&converted.source, &copied.source));
            let mut document = Document::new(PortableId::random(), 400, 300, layer_core::DocumentNames { paint: "Destination".into(), paper: "Paper".into() });
            document.artwork.compositions.get_mut(document.artwork.root).unwrap().color = color;
            let mut destination = launched(UiSession::new(Recorder { color, tiled_sources: true, ..Default::default() }, document, [800, 600], Platform::Gtk).unwrap());
            let before = destination.engine.document().clone();
            destination.paste_clip(&converted, PasteMode::InPlace).unwrap();
            let document = destination.engine.document();
            assert_eq!(document.composition().color, color);
            let group = document.working.occurrence.unwrap();
            assert_eq!(document.scene().occurrence(group).unwrap().name.as_ref(), "Clipboard group");
            assert_eq!(document.scene().occurrence(group).unwrap().opacity, 0.625);
            assert_eq!(document.layer_offset(group), [20, 30]);
            let children = document.scene().children(Some(group));
            assert_eq!(children.len(), 2);
            let masked = document.scene().occurrence(children[0]).unwrap();
            assert_eq!((masked.name.as_ref(), masked.opacity, masked.blend), ("Original", 0.375, LayerBlend::Multiply));
            let mask = masked.mask.as_ref().unwrap();
            assert_eq!((mask.offset, mask.linked, mask.enabled, mask.inverted), ([7, 11], false, false, true));
            assert_eq!(document.artwork.coverage.get(mask.source).unwrap().default_coverage, 1.);
            assert!(Arc::ptr_eq(document.scene().paint_source(children[0]).unwrap().base.as_ref().unwrap().image.storage(), &original));
            let working = document.scene().paint_source(children[1]).unwrap().base.as_ref().unwrap();
            assert_eq!((working.policy, working.image.interpretation.depth, &working.image.interpretation.profile), (layer_core::PaintBasePolicy::WorkingPixels, color.depth, &layer_core::color::ColorProfile::Builtin(color.space)));
            let mut row = vec![0; working.image.row_bytes()];
            working.image.rows().read(0, &mut row).unwrap();
            match color.depth {
                SampleDepth::U16 => assert_eq!(u16::from_le_bytes(row[6..8].try_into().unwrap()), 128 * 257),
                SampleDepth::F32 => assert!((f32::from_le_bytes(row[12..16].try_into().unwrap()) - 128. / 255.).abs() < 1e-6),
                _ => unreachable!(),
            }
            document.validate(Default::default()).unwrap();
            layer_color::validate_document_color(document).unwrap();
            invoke(&mut destination, CommandId::Undo);
            crate::session::test_support::assert_live_artwork_eq(destination.engine.document(), &before);

            let converted_layers = converted.layers.as_ref().unwrap().clone();
            if color.depth.is_float() {
                assert!(converted.convert_layers(DocumentColor::default(), 16 * 1024 * 1024, || false).is_err());
                assert!(Arc::ptr_eq(converted.layers.as_ref().unwrap(), &converted_layers));
            } else {
                converted.convert_layers(DocumentColor::default(), 16 * 1024 * 1024, || false).unwrap();
                assert_eq!(converted.layers.as_ref().unwrap().scene.view().composition().color, DocumentColor::default());
            }
        }
        for cancel_after in [0, 3] {
            let mut cancelled = copied.clone();
            let mut checks = 0;
            assert!(cancelled.convert_layers(colors[0], 16 * 1024 * 1024, || { checks += 1; checks > cancel_after }).is_err());
            assert!(Arc::ptr_eq(cancelled.layers.as_ref().unwrap(), &retained));
        }
        assert_eq!(copied.layers.as_ref().unwrap().scene.artwork, source_artwork);
    }

    #[test]
    fn whole_layer_clipboard_preserves_multiple_layers_and_cuts_only_after_publication() {
        let mut s = clip_session();
        let first = s.engine.document().working.occurrence.unwrap();
        invoke(&mut s, CommandId::AddLayer);
        let second = s.engine.document().working.occurrence.unwrap();
        let mut working = s.engine.document().working.clone(); working.layer_selection = [first, second].into();
        s.layer_edit(Edit::Working(working)).unwrap();
        invoke(&mut s, CommandId::Cut);
        let (id, _) = pending(&s); let capture = s.capture_clipboard(id).unwrap();
        assert_eq!(capture.layers.as_ref().unwrap().roots, [second, first]);
        assert!(s.engine.document().scene().occurrence(first).is_some());
        s.complete_document_request(id, Ok(false)).unwrap();
        assert!(s.engine.document().scene().occurrence(first).is_some(), "failed publication preserves layers");
        invoke(&mut s, CommandId::Cut);
        let (id, _) = pending(&s); let capture = s.capture_clipboard(id).unwrap();
        let copied = capture.finish("whole".into(), rgba8_source([400, 300], |_, _| [0; 4]), vec![]).unwrap();
        assert_eq!(copied.layers.as_ref().unwrap().scene.view().order().len(), 2, "the clip does not retain unselected layers or paper");
        s.complete_document_request(id, Ok(true)).unwrap();
        assert!(s.engine.document().scene().occurrence(first).is_none());
        assert!(s.engine.document().scene().occurrence(second).is_none());
        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.document().scene().occurrence(first).is_some());
        let count = s.engine.document().scene().order().len();
        s.paste_clip(&copied, PasteMode::Paste).unwrap();
        assert_eq!(s.engine.document().scene().order().len(), count + 2);
        assert_eq!(s.engine.document().working.layer_selection.len(), 2);
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.document().scene().order().len(), count);
        let opened = copied.document(s.localization()).unwrap();
        assert_eq!(opened.composition().size, [400, 300]);
        assert_eq!(opened.scene().order().len(), 2, "copied layers without paper");
        assert_eq!(opened.bottom_paper(), None);
        assert!(opened.artwork.paint.iter().all(|(_, _, paint)| paint.base.is_none()));
        for platform in Platform::ALL {
            let mut pasted = UiSession::from_project(Recorder::default(), opened.clone(), crate::BeginSource::Unowned, [800, 600], platform).unwrap();
            assert!(pasted.state.document_file.modified, "copied authored layers need their own save on {platform:?}");
            assert!(!pasted.engine.can_undo());
            pasted.request_document_close().unwrap(); pasted.poll_document_close();
            let (id, request) = pending(&pasted);
            assert!(matches!(request, DocumentRequest::ConfirmClose { .. }));
            pasted.respond_document_close(id, CloseDecision::Cancel).unwrap();
            let bound = UiSession::from_project(Recorder::default(), opened.clone(), crate::BeginSource::Bound { place: crate::Place::Outside(DocumentLocation { uri: "private:copied-layers".into(), name: "Copied.capy".into() }), fingerprint: crate::DestinationFingerprint::read(&b"copied"[..]).unwrap() }, [800, 600], platform).unwrap();
            assert!(!bound.state.document_file.modified);
        }
    }

    #[test]
    fn selected_regions_keep_group_structure_offsets_and_masks_when_pasted() {
        let mut s = clip_session();
        let [first, second] = selected_pair(&mut s);
        layer(&mut s, LayerAction::AddMask { id: occurrence_token(second), replace: false });
        invoke(&mut s, CommandId::EditLayerContent);
        let edit = s.engine.document().group_layers_edit(&[first, second], LayerBlend::Normal, "Region group").unwrap();
        s.layer_edit(edit).unwrap();
        let group = s.engine.document().scene().parent(first).unwrap();
        let doc = s.engine.document();
        let mut occurrence = doc.scene().occurrence(group).unwrap().clone();
        occurrence.offset = [20, -10]; occurrence.opacity = 0.625;
        s.layer_edit(Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, group, Some(occurrence)).unwrap())).unwrap();
        let doc = s.engine.document();
        let mut occurrence = doc.scene().occurrence(second).unwrap().clone();
        occurrence.offset = [-3, 7]; occurrence.blend = LayerBlend::Multiply; occurrence.opacity = 0.4;
        occurrence.mask.as_mut().unwrap().offset = [8, -2];
        s.layer_edit(Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, second, Some(occurrence)).unwrap())).unwrap();
        let mask = s.engine.document().scene().occurrence(second).unwrap().mask.as_ref().unwrap().source;
        let mask_origin = s.engine.document().target_offset(SourceTarget::Coverage(mask));
        s.layer_edit(s.engine.document().select_occurrence_edit(group).unwrap()).unwrap();
        let mut working = s.engine.document().working.clone();
        working.layer_selection.insert(first);
        s.layer_edit(Edit::Working(working)).unwrap();
        let selection = rectangle([30., 40., 90., 80.]);
        select(&mut s, Some(selection.clone()));
        invoke(&mut s, CommandId::Copy);
        let (id, _) = pending(&s);
        let mut capture = s.capture_clipboard(id).unwrap();
        assert_eq!(capture.layers.as_ref().unwrap().roots, [group], "selected descendants are copied once");
        assert_eq!(capture.crop, [30, 40, 60, 40]);
        assert_eq!(capture.origin, [30, 40]);
        let captures = capture.layer_captures();
        assert_eq!(captures.len(), 2);
        for (layer, part) in captures {
            assert!([first, second].contains(&layer));
            assert_eq!(part.scope, SceneScope::Raw(s.engine.document().scene().source_target(layer).unwrap()));
            assert_eq!(part.coverage.as_deref(), Some(&selection));
            assert_eq!(part.crop, capture.crop);
            assert!(part.layers.is_none() && part.layer_captures().is_empty());
            capture.set_layer_source(layer, rgba8_source([60, 40], |_, _| [90, 120, 200, 128])).unwrap();
        }
        capture.finish_layer_sources().unwrap();
        assert!(capture.coverage.is_none(), "each layer's pixels already contain the selected coverage");
        assert!(capture.layer_captures().is_empty());
        let scene = capture.scene.view();
        for layer in [first, second] {
            let paint = scene.paint_source(layer).unwrap();
            assert_eq!(paint.domain, [60, 40]);
            assert_eq!(scene.layer_origin(Some(layer)), [30, 40]);
            assert_eq!(paint.base.as_ref().unwrap().image.extent, [60, 40]);
        }
        assert_eq!(scene.target_offset(SourceTarget::Coverage(mask)), mask_origin);
        let copied = capture.finish("regions".into(), rgba8_source([60, 40], |_, _| [0; 4]), vec![]).unwrap();
        s.complete_document_request(id, Ok(true)).unwrap();
        let mut destination = clip_session();
        let before = destination.engine.document().clone();
        destination.paste_clip(&copied, PasteMode::InPlace).unwrap();
        let doc = destination.engine.document();
        let pasted = doc.working.occurrence.unwrap();
        assert_eq!(doc.scene().occurrence(pasted).unwrap().name.as_ref(), "Region group");
        assert_eq!(doc.layer_offset(pasted), [20, -10]);
        let children = doc.scene().children(Some(pasted));
        assert_eq!(children.len(), 2);
        for &layer in children { assert_eq!(doc.layer_offset(layer), [30, 40]); }
        let masked = doc.scene().occurrence(children[0]).unwrap();
        assert_eq!((masked.blend, masked.opacity), (LayerBlend::Multiply, 0.4));
        assert_eq!(doc.target_offset(SourceTarget::Coverage(masked.mask.as_ref().unwrap().source)), mask_origin);
        doc.validate(Default::default()).unwrap();
        invoke(&mut destination, CommandId::Undo);
        assert_live_artwork_eq(destination.engine.document(), &before);
    }

    #[test]
    fn multi_layer_region_cut_waits_for_publication_and_undoes_in_one_step() {
        let mut s = clip_session();
        let layers = selected_pair(&mut s);
        select(&mut s, Some(rectangle([30., 40., 90., 80.])));
        let before = s.engine.document().clone();
        for published in [false, true] {
            invoke(&mut s, CommandId::Cut);
            let (id, _) = pending(&s);
            let capture = s.capture_clipboard(id).unwrap();
            assert_eq!(capture.layer_captures().len(), 2);
            assert_live_artwork_eq(s.engine.document(), &before);
            s.complete_document_request(id, Ok(published)).unwrap();
            s.frame(2, 2).unwrap();
            if !published {
                assert_live_artwork_eq(s.engine.document(), &before);
                assert!(s.renderer_mut().pending_operations.is_empty());
                continue;
            }
            assert_eq!(s.engine.document().scene().order().len(), before.scene().order().len());
            assert_eq!(s.engine.document().working, before.working);
            let operations = s.renderer_mut().pending_operations.clone();
            assert_eq!(operations.len(), 2);
            for layer in layers {
                let target = before.scene().source_target(layer).unwrap();
                assert!(operations.iter().any(|(actual, op)| *actual == target && matches!(op.kind, RasterOperationKind::Erase { alpha_locked: false })));
            }
            invoke(&mut s, CommandId::Undo);
            assert_live_artwork_eq(s.engine.document(), &before);
            assert_eq!(s.engine.document().working, before.working);
        }
    }

    #[test]
    fn region_copy_keeps_own_pixels_while_whole_layer_copy_keeps_adjustments() {
        let mut s = clip_session();
        let [first, second] = selected_pair(&mut s);
        s.dispatch(UiAction::Effect { action: EffectAction::InsertAttached {
            effect: "gaussian_blur".into(), owner: occurrence_token(first), epoch: s.state.document_file.epoch,
        } }).unwrap();
        let blur = s.engine.document().working.occurrence.unwrap();
        s.layer_edit(s.engine.document().select_occurrence_edit(second).unwrap()).unwrap();
        let mut working = s.engine.document().working.clone(); working.layer_selection = [first, second].into();
        s.layer_edit(Edit::Working(working)).unwrap();
        for regional in [false, true] {
            select(&mut s, regional.then(|| rectangle([30., 40., 90., 80.])));
            invoke(&mut s, CommandId::Copy);
            let (id, _) = pending(&s);
            let mut capture = s.capture_clipboard(id).unwrap();
            let extent = [capture.crop[2], capture.crop[3]];
            for (layer, part) in capture.layer_captures() {
                assert!([first, second].contains(&layer));
                assert!(matches!(part.scope, SceneScope::Raw(_)));
                capture.set_layer_source(layer, rgba8_source(extent, |_, _| [255; 4])).unwrap();
            }
            capture.finish_layer_sources().unwrap();
            let copied = capture.finish("effects".into(), rgba8_source(extent, |_, _| [255; 4]), vec![]).unwrap();
            let layers = copied.layers.as_ref().unwrap();
            let has_blur = layers.scene.artwork.effects.iter().any(|(_, _, effect)| effect.program.id.as_ref() == "gaussian_blur");
            assert_eq!(has_blur, !regional);
            assert_eq!(layers.roots.len(), if regional { 2 } else { 3 });
            Document::from_artwork(layers.scene.artwork.clone()).unwrap().validate(Default::default()).unwrap();
            assert!(s.engine.document().scene().effect(blur).is_some(), "copy never changes the source effects");
            s.complete_document_request(id, Ok(true)).unwrap();
        }
    }

    #[test]
    fn generators_and_their_groups_copy_regions_and_cut_atomically_after_capture() {
        for select_group in [false, true] {
            let mut s = clip_session();
            insert_effect(&mut s, "gradient_fill");
            let fill = s.engine.document().working.occurrence.unwrap();
            s.layer_edit(s.engine.document().group_layers_edit(&[fill], LayerBlend::Normal, "Fill group").unwrap()).unwrap();
            let group = s.engine.document().scene().parent(fill).unwrap();
            s.layer_edit(s.engine.document().select_occurrence_edit(if select_group { group } else { fill }).unwrap()).unwrap();
            select(&mut s, Some(rectangle([30., 40., 90., 80.])));
            let before = s.engine.document().clone();
            for command in [CommandId::Copy, CommandId::Cut] {
                assert!(s.command(command).enabled, "{command:?}: {:?}", s.command_disabled_reason(command));
                invoke(&mut s, command);
                let (id, _) = pending(&s);
                let mut capture = s.capture_clipboard(id).unwrap();
                let parts = capture.layer_captures();
                assert_eq!(parts.len(), 1);
                assert_eq!(parts[0].0, fill);
                assert!(matches!(&parts[0].1.scope, SceneScope::Members(ids) if ids.contains(&fill) && ids.contains(&group)));
                assert_eq!(capture.crop, [30, 40, 60, 40]);
                capture.set_layer_source(fill, rgba8_source([60, 40], |_, _| [128, 64, 32, 255])).unwrap();
                capture.finish_layer_sources().unwrap();
                let copied = capture.finish("fill-region".into(), rgba8_source([60, 40], |_, _| [0; 4]), vec![]).unwrap();
                let layers = copied.layers.as_ref().unwrap();
                assert!(layers.scene.artwork.effects.is_empty());
                assert_eq!(layers.scene.artwork.paint.len(), 1);
                Document::from_artwork(layers.scene.artwork.clone()).unwrap().validate(Default::default()).unwrap();
                s.complete_document_request(id, Ok(true)).unwrap();
                assert_live_artwork_eq(s.engine.document(), &before);
                if command == CommandId::Copy { continue; }
                assert!(s.conversion_busy());
                s.engine.backend_mut().snapshot_reply = Some(Ok(layer_render::SnapshotResult::Image(Some((rgba8_source([60, 40], |_, _| [128, 64, 32, 255]), [30, 40])))));
                s.frame(2, 2).unwrap();
                assert!(!s.conversion_busy());
                assert_eq!(s.engine.document().scene().occurrence(fill).unwrap().kind(), LayerKind::Paint);
                assert_eq!(s.engine.document().scene().parent(fill), Some(group));
                assert_eq!(s.engine.document().working.selection, before.working.selection);
                let operations = s.renderer_mut().pending_operations.clone();
                assert!(matches!(operations.as_slice(), [(_, layer_core::RasterOperation { kind: RasterOperationKind::Erase { alpha_locked: false }, .. })]));
                invoke(&mut s, CommandId::Undo);
                assert_live_artwork_eq(s.engine.document(), &before);
            }
        }
    }

    #[test]
    fn region_cut_of_image_and_paint_layers_restores_objects_on_undo() {
        let mut s = clip_session();
        let [_, first, second] = mixed_region_selection(&mut s);
        let before = s.engine.document().clone();
        invoke(&mut s, CommandId::Cut);
        let (id, _) = pending(&s);
        let capture = s.capture_clipboard(id).unwrap();
        for images in [first, second] { assert!(capture.layer_captures().iter().any(|(id, part)| *id == images && part.scope == SceneScope::RawObjects(images))); }
        s.complete_document_request(id, Ok(true)).unwrap();
        for (index, images) in [first, second].into_iter().enumerate() {
            assert!(s.conversion_busy());
            assert_live_artwork_eq(s.engine.document(), &before);
            let Some(layer_render::SnapshotRequest::Image(capture)) = s.engine.backend().snapshot_requests.last() else { panic!("an image layer capture"); };
            assert_eq!(capture.scope, SceneScope::RawObjects(images));
            s.engine.backend_mut().snapshot_reply = Some(Ok(layer_render::SnapshotResult::Image(Some((rgba8_source([40, 30], |_, _| [255; 4]), [0, 0])))));
            s.frame(2 + index as u64, 2 + index as u64).unwrap();
        }
        assert!(!s.conversion_busy());
        for images in [first, second] {
            assert!(s.engine.document().scene().object_layer(images).is_none());
            assert!(s.engine.document().scene().paint_source(images).is_some());
        }
        assert_eq!(s.engine.document().scene().order().len(), before.scene().order().len());
        let operations = s.renderer_mut().pending_operations.clone();
        assert_eq!(operations.len(), 3);
        assert!(operations.iter().all(|(_, op)| matches!(op.kind, RasterOperationKind::Erase { .. })), "image snapshots finish before live raster work");
        invoke(&mut s, CommandId::Undo);
        assert_live_artwork_eq(s.engine.document(), &before);
        assert_eq!(layer_core::WorkingState { generation: before.working.generation, ..s.engine.document().working.clone() }, before.working);
    }

    #[test]
    fn region_cut_never_publishes_partial_image_conversions() {
        for interruption in 0..3 {
            let mut s = clip_session();
            mixed_region_selection(&mut s);
            invoke(&mut s, CommandId::Cut);
            let (id, _) = pending(&s);
            s.capture_clipboard(id).unwrap();
            s.complete_document_request(id, Ok(true)).unwrap();
            s.engine.backend_mut().snapshot_reply = Some(Ok(layer_render::SnapshotResult::Image(Some((rgba8_source([40, 30], |_, _| [255; 4]), [0, 0])))));
            s.frame(2, 2).unwrap();
            assert!(s.conversion_busy());
            match interruption {
                0 => s.engine.backend_mut().snapshot_reply = Some(Err(layer_render::BackendError("capture failed"))),
                1 => {
                    let mut working = s.engine.document().working.clone();
                    working.selection = Some(rectangle([100., 120., 130., 140.]));
                    s.engine.apply_edit(Edit::Working(working)).unwrap();
                }
                _ => { assert!(s.cancel_conversion()); }
            }
            let before = s.engine.document().clone();
            let checkpoint = s.engine.checkpoint();
            s.frame(3, 3).unwrap();
            assert!(!s.conversion_busy());
            assert_live_artwork_eq(s.engine.document(), &before);
            assert_eq!(s.engine.checkpoint(), checkpoint);
            assert!(s.renderer_mut().pending_operations.is_empty());
        }
    }

    #[test]
    fn group_region_cut_refuses_any_locked_or_alpha_locked_descendant() {
        for alpha in [false, true] {
            let mut s = clip_session();
            let layers = selected_pair(&mut s);
            s.layer_edit(s.engine.document().group_layers_edit(&layers, LayerBlend::Normal, "Group").unwrap()).unwrap();
            let group = s.engine.document().scene().parent(layers[0]).unwrap();
            let doc = s.engine.document();
            let mut occurrence = doc.scene().occurrence(layers[0]).unwrap().clone();
            occurrence.alpha_locked = alpha; occurrence.locked = !alpha;
            s.layer_edit(Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, layers[0], Some(occurrence)).unwrap())).unwrap();
            s.layer_edit(s.engine.document().select_occurrence_edit(group).unwrap()).unwrap();
            select(&mut s, Some(rectangle([30., 40., 90., 80.])));
            assert!(s.command(CommandId::Copy).enabled);
            assert!(!s.command(CommandId::Cut).enabled);
            let before = s.engine.document().clone();
            assert!(s.dispatch(UiAction::Invoke { command: CommandId::Cut }).is_err());
            assert!(s.state.requests.is_empty());
            assert_live_artwork_eq(s.engine.document(), &before);
        }
    }

    #[test]
    fn pending_region_cuts_never_erase_a_changed_selection_or_layer_set() {
        for change_layers in [false, true] {
            let mut s = clip_session();
            let [first, second] = selected_pair(&mut s);
            select(&mut s, Some(rectangle([30., 40., 90., 80.])));
            invoke(&mut s, CommandId::Cut);
            let (id, _) = pending(&s);
            s.capture_clipboard(id).unwrap();
            let mut working = s.engine.document().working.clone();
            if change_layers { working.layer_selection = [second].into(); }
            else { working.selection = Some(rectangle([100., 120., 130., 140.])); }
            s.engine.apply_edit(Edit::Working(working)).unwrap();
            let before = s.engine.document().clone();
            s.complete_document_request(id, Ok(true)).unwrap();
            s.frame(2, 2).unwrap();
            assert_live_artwork_eq(s.engine.document(), &before);
            assert!(s.renderer_mut().pending_operations.is_empty());
            assert!(s.engine.document().scene().occurrence(first).is_some());
            assert!(s.state.notice.as_ref().is_some_and(|n| n.text.contains("copied but not erased")));
        }
    }

    #[test]
    fn full_size_external_paste_and_cursor_position_survive_delivery_delay() {
        let mut s = clip_session();
        let image = Arc::unwrap_or_clone(rgba8_source([800, 600], |_, _| [255; 4]));
        let context = s.image_placement_context(None, None).unwrap();
        s.paste_layer_sources(vec![("Large".into(), image)], PasteMode::Paste, &context).unwrap();
        let doc = s.engine.document(); let object = doc.scene().object_layer(doc.working.occurrence.unwrap()).unwrap();
        assert_eq!(&object.affine.0[..4], &[1., 0., 0., 1.], "paste never shrinks to fit");
        invoke(&mut s, CommandId::CancelTransform);
        s.set_viewport([400., 300.], [800, 600]).unwrap();
        let mut hover = event(&s, 2, PenPhase::Hover, 0.);
        hover.surface_position = Point { x: 200., y: 250. }; s.cursor_input(Some(hover));
        let expected = s.pointer64([200., 250.]);
        invoke(&mut s, CommandId::PasteAtCursor);
        hover.surface_position = Point { x: 600., y: 500. }; s.cursor_input(Some(hover));
        s.state.camera.center_on([350., 250.]);
        let copied = clip([20, 10], [0; 2], s.engine.document().composition().color);
        let actual = s.clip_position(&copied, PasteMode::AtCursor);
        assert_eq!([actual.x, actual.y], [(expected[0] - 10.).round() as f32, (expected[1] - 5.).round() as f32]);
    }

    #[test]
    fn clipboard_gates_share_busy_locked_and_native_context_rules() {
        let mut s = clip_session();
        let mut working = s.engine.document().working.clone(); working.occurrence = None; working.target = None; working.layer_selection.clear();
        s.layer_edit(Edit::Working(working)).unwrap();
        assert!(!s.command(CommandId::Copy).enabled);
        assert!(s.command(CommandId::CopyMerged).enabled);
        s.state.settings_open = true;
        assert_eq!(s.native_paste_input().unwrap().regions, 0); assert!(s.state.requests.is_empty());
        s.state.settings_open = false; s.interaction.facts.popup_open = true;
        assert_eq!(s.native_paste_input().unwrap().regions, 0); assert!(s.state.requests.is_empty());
        s.interaction.facts.popup_open = false;
        assert_ne!(s.native_paste_input().unwrap().regions, 0);
        let (id, _) = pending(&s); s.complete_document_request(id, Ok(false)).unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::New { group: true, clipped: false } }).unwrap();
        let doc = s.engine.document(); let group = doc.working.occurrence.unwrap(); let mut layer = doc.scene().occurrence(group).unwrap().clone(); layer.locked = true;
        s.layer_edit(Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, group, Some(layer)).unwrap())).unwrap();
        assert!(!s.command(CommandId::PasteImage).enabled);
        assert!(s.command(CommandId::PasteAsNewImage).enabled);
    }

    #[test]
    fn paste_into_uses_the_active_group_and_restores_selection_on_undo() {
        let mut s = clip_session();
        s.dispatch(UiAction::Layer { action: LayerAction::New { group: true, clipped: false } }).unwrap();
        let parent = s.engine.document().working.occurrence.unwrap();
        select(&mut s, Some(rectangle([50., 60., 150., 160.])));
        let copied = clip([20, 10], [0; 2], s.engine.document().composition().color);
        s.paste_clip(&copied, PasteMode::Into).unwrap();
        let doc = s.engine.document(); let pasted = doc.working.occurrence.unwrap();
        assert_eq!(doc.scene().parent(pasted), Some(parent));
        assert!(doc.scene().mask(pasted).is_some()); assert!(doc.working.selection.is_none());
        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.document().working.selection.is_some());
        assert!(s.engine.document().scene().occurrence(pasted).is_none());
        s.dispatch(UiAction::Layer { action: LayerAction::New { group: true, clipped: false } }).unwrap();
        let destination = s.engine.document().working.occurrence.unwrap();
        let edit = s.engine.document().select_occurrence_edit(parent).unwrap(); s.layer_edit(edit).unwrap();
        let context = s.image_placement_context(None, Some(ImageLayerDestination { target: destination, position: LayerDropPosition::Into })).unwrap();
        let source = Arc::unwrap_or_clone(rgba8_source([20, 10], |_, _| [255; 4]));
        s.paste_layer_sources(vec![("Explicit destination".into(), source)], PasteMode::Into, &context).unwrap();
        let doc = s.engine.document();
        assert_eq!(doc.scene().parent(doc.working.occurrence.unwrap()), Some(destination));
    }

    #[test]
    fn cut_erases_only_when_the_drawing_is_unchanged() {
        let mut s = clip_session();
        let paint = s.engine.document().working.occurrence.unwrap();
        select(&mut s, Some(rectangle([10., 10., 60., 60.])));
        invoke(&mut s, CommandId::Cut);
        let (id, request) = pending(&s);
        assert!(matches!(request, DocumentRequest::Copy { merged: false, cut: true, pixels: false }));
        s.capture_clipboard(id).unwrap();
        s.complete_document_request(id, Ok(true)).unwrap();
        s.frame(2, 2).unwrap();
        let erased = s.renderer_mut().pending_operations.clone();
        assert!(matches!(erased.as_slice(), [(layer, op)] if Some(*layer) == s.engine.document().scene().source_target(paint) && matches!(op.kind, RasterOperationKind::Erase { .. })));
        assert!(s.engine.document().working.selection.is_some(), "the selection stays");

        s.renderer_mut().pending_operations.clear();
        invoke(&mut s, CommandId::Cut);
        let (id, _) = pending(&s);
        s.capture_clipboard(id).unwrap();
        let mut occurrence = s.engine.document().scene().occurrence(paint).unwrap().clone(); occurrence.opacity = 0.5;
        s.layer_edit(Edit::Occurrence(RecordChange::replace(&s.engine.document().artwork.occurrences, paint, Some(occurrence)).unwrap())).unwrap();
        s.complete_document_request(id, Ok(true)).unwrap();
        s.frame(3, 3).unwrap();
        assert!(s.renderer_mut().pending_operations.is_empty(), "the drawing changed while cutting");
        assert!(s.state.notice.as_ref().is_some_and(|n| n.text.contains("copied but not erased")));

        invoke(&mut s, CommandId::Cut);
        let (id, _) = pending(&s);
        s.capture_clipboard(id).unwrap();
        s.complete_document_request(id, Ok(false)).unwrap();
        s.frame(4, 4).unwrap();
        assert!(s.renderer_mut().pending_operations.is_empty(), "a cancelled cut erases nothing");
    }

    #[test]
    fn mask_copy_captures_raw_coverage_and_cut_keeps_the_mask_record() {
        let mut s = clip_session();
        let target = focused_mask(&mut s);
        let owner = s.engine.document().working.occurrence.unwrap();
        let doc = s.engine.document();
        let mut occurrence = doc.scene().occurrence(owner).unwrap().clone();
        occurrence.offset = [20, 30];
        let mask = occurrence.mask.as_mut().unwrap();
        mask.offset = [7, -2]; mask.linked = false; mask.inverted = true; mask.enabled = false;
        s.layer_edit(Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, owner, Some(occurrence)).unwrap())).unwrap();
        let selection = rectangle([10., 20., 30., 40.]);
        select(&mut s, Some(selection.clone()));
        for command in [CommandId::Copy, CommandId::CopyPixels, CommandId::Cut, CommandId::PasteImage] {
            assert!(s.command(command).enabled, "{command:?}: {:?}", s.command_disabled_reason(command));
        }
        invoke(&mut s, CommandId::Copy);
        let (id, _) = pending(&s);
        let capture = s.capture_clipboard(id).unwrap();
        assert_eq!(capture.scope, SceneScope::Raw(target));
        assert_eq!(capture.crop, [10, 20, 20, 20]);
        assert_eq!(capture.coverage.as_deref(), Some(&selection));
        assert!(capture.layers.is_none() && capture.original.is_none());
        assert_eq!(capture.scene.view().target_offset(target), [7, -2]);
        s.complete_document_request(id, Ok(true)).unwrap();
        let before = s.engine.document().clone();
        for published in [false, true] {
            invoke(&mut s, CommandId::Cut);
            let (id, _) = pending(&s);
            s.capture_clipboard(id).unwrap();
            s.complete_document_request(id, Ok(published)).unwrap();
            s.frame(2, 2).unwrap();
            if !published {
                assert_live_artwork_eq(s.engine.document(), &before);
                assert!(s.renderer_mut().pending_operations.is_empty());
                continue;
            }
            assert_eq!(s.engine.document().scene().occurrence(owner), before.scene().occurrence(owner));
            assert_eq!(s.engine.document().working.target, Some(target));
            let operations = s.renderer_mut().pending_operations.clone();
            assert_eq!(operations.len(), 1);
            assert_eq!(operations[0].0, target);
            assert!(matches!(operations[0].1.kind, RasterOperationKind::Erase { alpha_locked: false }));
            assert_eq!(operations[0].1.coverage.selection.as_ref(), Some(&selection.translated(Point { x: -7., y: 2. })));
            invoke(&mut s, CommandId::Undo);
            assert_live_artwork_eq(s.engine.document(), &before);
        }
    }

    #[test]
    fn mask_paste_preserves_focus_selection_offsets_and_layer_count_with_one_undo() {
        for linked in [false, true] {
            let mut s = clip_session();
            let target = focused_mask(&mut s);
            let owner = s.engine.document().working.occurrence.unwrap();
            let doc = s.engine.document();
            let mut occurrence = doc.scene().occurrence(owner).unwrap().clone();
            occurrence.offset = [20, 30]; occurrence.alpha_locked = true;
            let mask = occurrence.mask.as_mut().unwrap();
            mask.offset = [7, -2]; mask.linked = linked; mask.inverted = true; mask.enabled = false;
            s.layer_edit(Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, owner, Some(occurrence)).unwrap())).unwrap();
            let selection = rectangle([110., 55., 115., 58.]);
            select(&mut s, Some(selection.clone()));
            let before = s.engine.document().clone();
            let mut copied = clip([20, 10], [100, 50], before.composition().color);
            if linked { copied.layers = Some(Arc::new(crate::session::clipboard::LayerClip { scene: before.snapshot(), roots: vec![owner], paths: false })); }
            assert!(s.command(CommandId::Cut).enabled, "alpha lock applies to paint, not mask coverage");
            s.paste_clip(&copied, PasteMode::Paste).unwrap();
            s.frame(2, 2).unwrap();
            let doc = s.engine.document();
            assert_eq!(doc.scene().order(), before.scene().order());
            assert_eq!(doc.working, before.working);
            assert_eq!(doc.scene().occurrence(owner), before.scene().occurrence(owner));
            assert!(!s.operation.active(), "mask paste does not enter image placement");
            let origin = before.target_offset(target);
            let operations = s.renderer_mut().pending_operations.clone();
            assert_eq!(operations.len(), 1);
            assert_eq!(operations[0].0, target);
            let operation = &operations[0].1;
            assert_eq!(operation.coverage.selection.as_ref(), Some(&selection.translated(Point { x: -origin[0] as f32, y: -origin[1] as f32 })));
            let RasterOperationKind::Bake { scene, scope, offset } = &operation.kind else { panic!("mask paste needs an image operation"); };
            assert_eq!(*scope, SceneScope::All);
            assert_eq!(*offset, Point { x: 100. - origin[0] as f32, y: 50. - origin[1] as f32 });
            assert_eq!(scene.view().composition().size, [20, 10]);
            s.engine.document().validate(Default::default()).unwrap();
            invoke(&mut s, CommandId::Undo);
            assert_live_artwork_eq(s.engine.document(), &before);
            assert_eq!(s.engine.document().working, before.working);
        }
    }

    #[test]
    fn external_mask_paste_centres_in_selection_and_rejects_changed_targets() {
        let mut s = clip_session();
        let target = focused_mask(&mut s);
        select(&mut s, Some(rectangle([100., 60., 160., 100.])));
        let before = s.engine.document().clone();
        let sources = || vec![("External".into(), Arc::unwrap_or_clone(rgba8_source([20, 10], |_, _| [60, 120, 180, 128])))];
        let context = s.image_placement_context(None, None).unwrap();
        s.state.camera.center_on([300., 250.]);
        s.paste_layer_sources(sources(), PasteMode::Paste, &context).unwrap();
        s.frame(2, 2).unwrap();
        assert_eq!(s.engine.document().scene().order(), before.scene().order());
        assert_eq!(s.engine.document().working, before.working);
        assert!(!s.operation.active());
        let operations = s.renderer_mut().pending_operations.clone();
        assert!(matches!(operations.as_slice(), [(actual, layer_core::RasterOperation { kind: RasterOperationKind::Bake { offset: Point { x: 120., y: 75. }, .. }, .. })] if *actual == target));
        invoke(&mut s, CommandId::Undo);
        assert_live_artwork_eq(s.engine.document(), &before);
        let context = s.image_placement_context(None, None).unwrap();
        invoke(&mut s, CommandId::EditLayerContent);
        let content = s.engine.document().clone();
        assert!(s.paste_layer_sources(sources(), PasteMode::Paste, &context).is_err());
        assert_live_artwork_eq(s.engine.document(), &content);
        let context = s.image_placement_context(None, None).unwrap();
        invoke(&mut s, CommandId::EditLayerMask);
        assert!(s.paste_layer_sources(sources(), PasteMode::Paste, &context).is_err());
        assert_live_artwork_eq(s.engine.document(), &content);
    }

    #[test]
    fn mask_clipboard_edits_reopen_with_exact_tiles_and_session_history() {
        let signature = |document: &Document| {
            let (_, _, source) = document.artwork.coverage.iter().next().unwrap();
            assert!(source.operations.is_empty());
            let pixels = source.raster.wait_data().unwrap().tiles.iter().map(|(key, tile)|
                (*key, tile.wait_backing().unwrap().decode_on_worker().unwrap())).collect::<Vec<_>>();
            (source.domain, source.default_coverage, pixels)
        };
        let mut s = clip_session();
        let target = focused_mask(&mut s);
        let owner = s.engine.document().working.occurrence.unwrap();
        let doc = s.engine.document();
        let mut occurrence = doc.scene().occurrence(owner).unwrap().clone();
        let mask = occurrence.mask.as_mut().unwrap();
        mask.offset = [7, -2]; mask.linked = false; mask.inverted = true; mask.enabled = false;
        s.layer_edit(Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, owner, Some(occurrence)).unwrap())).unwrap();
        select(&mut s, Some(rectangle([10., 20., 30., 40.])));
        let before = signature(s.engine.document());
        let before_checkpoint = s.engine.checkpoint();
        let copied = clip([20, 20], [10, 20], s.engine.document().composition().color);
        s.paste_clip(&copied, PasteMode::Paste).unwrap();
        assert!(s.engine.capture_artwork(0).is_err());
        assert!(s.capture_session().is_err());
        s.frame(2, 2).unwrap();
        let pasted = signature(s.engine.document());
        let pasted_checkpoint = s.engine.checkpoint();
        invoke(&mut s, CommandId::Cut);
        let (id, _) = pending(&s); s.capture_clipboard(id).unwrap();
        s.complete_document_request(id, Ok(true)).unwrap();
        assert!(s.engine.capture_artwork(0).is_err());
        assert!(s.capture_session().is_err());
        s.frame(3, 3).unwrap();
        let cut = signature(s.engine.document());
        let cut_checkpoint = s.engine.checkpoint();
        let capture = s.engine.capture_artwork(0).unwrap();
        let reopened = reopen_capture(&capture);
        assert_eq!(signature(&reopened), cut);
        let mask = reopened.artwork.occurrences.iter().find_map(|(_, _, layer)| layer.mask.as_ref()).unwrap();
        assert_eq!((mask.offset, mask.linked, mask.inverted, mask.enabled), ([7, -2], false, true, false));
        let saved = crate::session_recovery::tests::checkpoint(&s);
        let mut restored = saved.load().editor;
        assert_eq!(restored.document().working, s.engine.document().working);
        assert_eq!(restored.document().working.target, Some(target));
        assert_eq!(signature(restored.document()), cut);
        assert_eq!(restored.checkpoint(), cut_checkpoint);
        for (expected, checkpoint) in [(&pasted, pasted_checkpoint), (&before, before_checkpoint)] {
            assert!(restored.undo().unwrap());
            assert_eq!(&signature(restored.document()), expected);
            assert_eq!(restored.checkpoint(), checkpoint);
        }
        for (expected, checkpoint) in [(&pasted, pasted_checkpoint), (&cut, cut_checkpoint)] {
            assert!(restored.redo().unwrap());
            assert_eq!(&signature(restored.document()), expected);
            assert_eq!(restored.checkpoint(), checkpoint);
        }
    }

    #[test]
    fn locked_masks_allow_copy_but_refuse_cut_and_paste_without_changing_artwork() {
        let mut s = clip_session();
        focused_mask(&mut s);
        let owner = s.engine.document().working.occurrence.unwrap();
        let doc = s.engine.document();
        let mut occurrence = doc.scene().occurrence(owner).unwrap().clone(); occurrence.locked = true;
        s.layer_edit(Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, owner, Some(occurrence)).unwrap())).unwrap();
        let before = s.engine.document().clone();
        let copied = clip([20, 10], [0; 2], before.composition().color);
        for command in [CommandId::Copy, CommandId::CopyPixels, CommandId::CopyMerged] { assert!(s.command(command).enabled, "{command:?}"); }
        for command in [CommandId::Cut, CommandId::PasteImage, CommandId::PasteInPlace, CommandId::PasteAtView] {
            assert!(!s.command(command).enabled, "{command:?}");
            assert!(s.dispatch(UiAction::Invoke { command }).is_err());
        }
        assert!(s.paste_clip(&copied, PasteMode::Paste).is_err());
        assert!(s.state.requests.is_empty());
        assert_live_artwork_eq(s.engine.document(), &before);
        assert!(s.command(CommandId::PasteAsNewImage).enabled);
    }

    #[test]
    fn clipboard_stays_unavailable_while_editing_quick_or_saved_selections() {
        for saved in [false, true] {
            let mut s = clip_session();
            invoke(&mut s, if saved { CommandId::NewSelectionLayer } else { CommandId::QuickMask });
            let before = s.engine.document().clone();
            for command in [CommandId::Copy, CommandId::Cut, CommandId::CopyMerged, CommandId::PasteImage, CommandId::PasteInPlace] {
                assert!(!s.command(command).enabled, "{command:?}, saved={saved}");
                assert!(s.dispatch(UiAction::Invoke { command }).is_err());
            }
            let copied = clip([20, 10], [0; 2], before.composition().color);
            assert!(s.paste_clip(&copied, PasteMode::Paste).is_err());
            assert!(s.state.requests.is_empty());
            assert_live_artwork_eq(s.engine.document(), &before);
        }
    }

    #[test]
    fn insert_clipboard_keys_use_the_same_requests_and_respect_text_focus() {
        for preset in crate::keymaps::KEYMAP_PRESETS {
            for (name, command, shift, cut) in [
                ("Insert", true, false, Some(false)),
                ("Delete", false, true, Some(true)),
                ("Insert", false, true, None),
            ] {
                let mut s = clip_session();
                let mut settings = Settings::default();
                crate::keymaps::select(&mut settings, preset.id).unwrap();
                s.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
                let before = s.engine.document().clone();
                let input = |pressed, editing| UiInput::Key { latin: None, key: name.into(), pressed, repeat: false,
                    modifiers: Modifiers { command, shift, alt: false }, editing, divider: None };
                assert!(!s.input(input(true, true)).unwrap().handled, "{}: text owns {name}", preset.id);
                s.input(input(false, true)).unwrap();
                assert!(s.state.requests.is_empty());
                assert!(s.input(input(true, false)).unwrap().handled, "{}: canvas handles {name}", preset.id);
                s.input(input(false, false)).unwrap();
                let request = pending(&s).1;
                assert!(match cut {
                    Some(cut) => matches!(request, DocumentRequest::Copy { merged: false, cut: actual, pixels: false } if actual == cut),
                    None => matches!(request, DocumentRequest::Paste { mode: PasteMode::Paste }),
                }, "{}: {name}: {request:?}", preset.id);
                assert_live_artwork_eq(s.engine.document(), &before);
            }
        }
    }

    #[test]
    fn clipboard_chords_and_menus() {
        let mut s = clip_session();
        for (command, chord) in [
            (CommandId::Copy, "Ctrl+C / Ctrl+Insert"),
            (CommandId::Cut, "Ctrl+X / Shift+Delete"),
            (CommandId::CopyMerged, "Shift+Ctrl+C"),
            (CommandId::PasteImage, "Ctrl+V / Shift+Insert"),
            (CommandId::PasteAtView, "Shift+Ctrl+V"),
            (CommandId::PasteAtCursor, "Ctrl+Alt+V"),
            (CommandId::PasteInto, "Shift+Ctrl+Alt+V"),
        ] {
            assert_eq!(s.command(command).shortcut, chord, "{command:?}");
        }
        assert_eq!(CommandId::PasteImage.label().as_ref(), "Paste");
        assert_eq!(serde_json::to_value(CommandId::PasteImage).unwrap(), "paste_image", "the persisted id is kept");
        assert!(KeyChord::new("c", Modifiers { command: true, shift: true, alt: false }).available(Platform::Web));
        let edit = s.application_menu(ApplicationMenu::Edit);
        let labels: Vec<_> = edit.sections[1].iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, ["Cut", "Copy", "Copy Merged", "Copy Pixels", "Paste", "Paste Special"]);
        let special = &edit.sections[1].last().unwrap().sections;
        let labels: Vec<_> = special.iter().flatten().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, ["Paste in Place", "Paste to Shown Position", "Paste at Cursor", "Paste Into", "Paste as New Image"]);

        assert!(!key(&mut s, "c", true, true, true).handled, "a focused text field keeps Ctrl+C");
        assert!(s.state.requests.is_empty());
        key(&mut s, "c", false, true, true);
        assert!(!key(&mut s, "v", true, true, true).handled, "a focused text field keeps Ctrl+V");
        assert!(s.state.requests.is_empty());
        key(&mut s, "v", false, true, true);
        assert!(key(&mut s, "c", true, true, false).handled);
        assert!(matches!(pending(&s).1, DocumentRequest::Copy { merged: false, cut: false, pixels: false }));

        for platform in [Platform::Mac, Platform::Windows] {
            let mut host = session(platform);
            let edit = host.application_menu(ApplicationMenu::Edit);
            assert!(edit.sections.iter().flatten().any(|item| item.label == "Paste"));
            assert!(edit.sections.iter().flatten().any(|item| item.label == "Copy"), "{platform:?}");
            host.frame(1, 1).unwrap();
        }
    }

    #[test]
    fn preset_paste_chords() {
        for (preset, id, chord) in [
            ("photoshop", "command.PasteInto", ("v", true, true)),
            ("photoshop", "command.PasteInPlace", ("v", false, true)),
            ("krita", "command.PasteAtCursor", ("v", true, false)),
            ("gimp", "command.PasteInPlace", ("v", true, false)),
            ("gimp", "command.PasteAsNewImage", ("v", false, true)),
            ("krita", "command.PasteAsNewImage", ("n", false, true)),
        ] {
            let keys = crate::keymaps::preset(preset).unwrap().keys_for(id).unwrap();
            assert_eq!(keys.len(), 1);
            assert_eq!((keys[0].key.as_str(), keys[0].command, keys[0].alt, keys[0].shift), (chord.0, true, chord.1, chord.2), "{preset}");
        }
    }

    #[test]
    fn new_image_retains_depth_samples_transparency_and_object_geometry() {
        use layer_core::color::{ColorProfile, source::{SourceBuilder, SourceChannels, SourceInterpretation}};
        let localization = Localizer::shared(UiLanguage::English);
        let color = DocumentColor { space: RgbSpace::ProPhoto, depth: SampleDepth::U16 };
        let mut builder = SourceBuilder::new([2, 1], SourceInterpretation { channels: SourceChannels::Rgba,
            depth: color.depth, profile: ColorProfile::Builtin(color.space), profile_assumed: false }, 1024 * 1024).unwrap();
        builder.push_row(&[1, 0, 2, 0, 3, 0, 0, 0, 4, 0, 5, 0, 6, 0, 255, 255]).unwrap();
        let mut copied = clip([2, 1], [-10, 23], color);
        copied.source = Arc::new(builder.finish().unwrap());
        let document = copied.document(&localization).unwrap();
        assert_eq!(document.composition().size, [2, 1]);
        assert_eq!(document.composition().color, color);
        assert_eq!(document.composition().blend, copied.blend);
        let base = document.scene().paint_source(document.working.occurrence.unwrap()).unwrap().base.as_ref().unwrap();
        assert!(Arc::ptr_eq(base.image.storage(), &copied.source));
        assert_eq!(base.policy, copied.policy);
        assert_eq!(base.offset, [0, 0]);
        assert_eq!(document.scene().order().len(), 1);
        assert_eq!(document.bottom_paper(), None);
        let mut object = layer_core::ImageObject::new(copied.source.clone().into());
        object.affine = layer_core::Affine64([1., 0., 0., 1., -10., 23.]);
        retain_image_layers(&mut copied, vec![("Original".into(), object.clone())]);
        let objects = copied.document(&localization).unwrap();
        let (handle, _, kept) = objects.artwork.objects.iter().next().unwrap();
        assert_eq!(objects.object_document_affine(handle).unwrap(), layer_core::Affine64([1., 0., 0., 1., 0., 0.]));
        assert_eq!(kept.image.extent, object.image.extent);
        assert_eq!(kept.image.interpretation, object.image.interpretation);
        assert_eq!(kept.image.tiles.values().next().unwrap().owner_identity(), object.image.tiles.values().next().unwrap().owner_identity());
        assert_eq!(objects.selected_objects().len(), 1);
        assert_eq!(objects.scene().order().len(), 1);
        assert_eq!(objects.bottom_paper(), None);
        assert!(objects.artwork.paint.is_empty());
        objects.validate(Default::default()).unwrap();
    }

    #[test]
    fn new_image_includes_every_external_image_without_scaling() {
        let sources = vec![("Wide".into(), Arc::unwrap_or_clone(rgba8_source([9, 3], |_, _| [9; 4]))),
            ("Tall".into(), Arc::unwrap_or_clone(rgba8_source([2, 11], |_, _| [7; 4])))];
        let document = clipboard_document(sources, Default::default(), &Localizer::shared(UiLanguage::English)).unwrap();
        assert_eq!(document.composition().size, [9, 11]);
        let objects: Vec<_> = document.scene().order().iter().filter_map(|&id| {
            let object = document.scene().object_layer(id)?;
            Some((document.scene().occurrence(id).unwrap().name.as_ref(), object.affine.0))
        }).collect();
        assert_eq!(objects, [("Wide", [1., 0., 0., 1., 0., 4.]), ("Tall", [1., 0., 0., 1., 3., 0.])]);
        assert!(clipboard_document(Vec::new(), Default::default(), &Localizer::shared(UiLanguage::English)).is_err());
    }

    #[test]
    fn paste_sizes_only_the_untouched_startup_drawing_automatically() {
        let mut startup = clip_session();
        startup.mark_startup_drawing();
        invoke(&mut startup, CommandId::PasteImage);
        assert!(matches!(pending(&startup).1, DocumentRequest::Paste { mode: PasteMode::NewImage }));
        let mut working = clip_session();
        working.mark_startup_drawing();
        invoke(&mut working, CommandId::AddLayer);
        invoke(&mut working, CommandId::PasteImage);
        assert!(matches!(pending(&working).1, DocumentRequest::Paste { mode: PasteMode::Paste }));
        let mut explicit = clip_session();
        invoke(&mut explicit, CommandId::PasteImage);
        assert!(matches!(pending(&explicit).1, DocumentRequest::Paste { mode: PasteMode::Paste }));
        for platform in Platform::ALL { assert!(CommandId::PasteAsNewImage.available_on(platform)); }
    }

    #[test]
    fn new_image_does_not_need_an_editable_destination() {
        let mut s = clip_session();
        let target = s.engine.document().working.occurrence.unwrap();
        let mut layer = s.engine.document().scene().occurrence(target).unwrap().clone();
        layer.locked = true;
        s.layer_edit(Edit::Occurrence(RecordChange::replace(&s.engine.document().artwork.occurrences, target, Some(layer)).unwrap())).unwrap();
        let before = s.engine.document().clone();
        invoke(&mut s, CommandId::PasteAsNewImage);
        let context = s.image_placement_context(None, None).unwrap();
        s.validate_image_placement(&context).unwrap();
        assert_eq!(*s.engine.document(), before);
    }

    #[test]
    fn the_selection_bar_offers_copy_on_every_host() {
        for platform in Platform::ALL {
            let mut s = launched(UiSession::new(Recorder::default(), Document::new(PortableId::random(), 400, 300, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }), [800, 600], platform).unwrap());
            invoke(&mut s, CommandId::SelectAll);
            invoke(&mut s, CommandId::Move);
            let offered = s.state.canvas_bar.unwrap().items.iter().any(|i| i.menu == Some(CanvasBarMenu::Copy));
            assert!(offered, "{platform:?}");
        }
    }

    fn open_package_session(bytes: &[u8]) -> UiSession<Recorder> {
        use layer_core::package::{ImmutableBacking, codec::{OpenOutcome, open}};
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
        let OpenOutcome::Candidate { artwork, .. } = open(backing, Default::default(), &cancelled).unwrap() else { panic!("editable artwork"); };
        let document = Document::from_artwork(artwork).unwrap();
        let mut s = launched(UiSession::from_project(
            Recorder { tiled_sources: true, ..Default::default() },
            document,
            crate::BeginSource::Clean,
            [800, 600],
            Platform::Gtk,
        ).unwrap());
        s.frame(1, 1).unwrap();
        s
    }

    fn copy_selected_layer(s: &mut UiSession<Recorder>, nonce: &str) -> PixelClip {
        invoke(s, CommandId::Copy);
        let (id, _) = pending(s);
        let capture = s.capture_clipboard(id).unwrap();
        let extent = [capture.crop[2].max(1), capture.crop[3].max(1)];
        let clip = capture.finish(nonce.into(), rgba8_source(extent, |_, _| [0; 4]), vec![]).unwrap();
        s.complete_document_request(id, Ok(true)).unwrap();
        clip
    }

    fn find_layer(doc: &Document, name: &str) -> OccurrenceHandle {
        doc.scene().order().iter().copied().find(|&h| doc.scene().occurrence(h).is_some_and(|o| o.name.as_ref() == name)).unwrap()
    }

    fn same_lineage_master_session() -> UiSession<Recorder> {
        use layer_core::{
            EffectInstance, EffectValue, Lut3d, Selection, SelectionPixels,
            authored::{MaskUse, Occurrence, OccurrenceContent, RecordChange, SavedSelection},
            color::{ColorProfile, source::{SourceBuilder, SourceChannels, SourceInterpretation}},
            raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey},
        };
        let mut doc = Document::new(PortableId::random(), 512, 256, layer_core::DocumentNames { paint: "Painted".into(), paper: "Paper".into() });
        let color = doc.composition().color;
        let paint_layer = doc.working.occurrence.unwrap();
        let paint_target = doc.working.target.unwrap();
        let paint_blob = TileBlob::encode(RasterPlane::Color.descriptor(color), &vec![90; 256 * 256 * 4]).unwrap();
        doc.apply(Edit::SetRaster {
            target: paint_target,
            revision: RasterRevision::backed(RasterData {
                tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, RasterTile::backed(paint_blob))].into(),
                watercolor: None,
            }),
        }).unwrap();

        let mask_cov = RecordChange::insert(&doc.artwork.coverage, layer_core::authored::CoverageSource {
            domain: [512, 256],
            default_coverage: 1.,
            raster: RasterRevision::backed(RasterData {
                tiles: [(
                    TileKey { plane: RasterPlane::Mask, coordinate: [0, 0] },
                    RasterTile::backed(TileBlob::encode(RasterPlane::Mask.descriptor(color), &vec![180; 256 * 256]).unwrap()),
                )].into(),
                watercolor: None,
            }),
            operations: Arc::default(),
        });
        let mask_paint = RecordChange::insert(&doc.artwork.paint, layer_core::authored::PaintSource {
            domain: [512, 256], raster: Default::default(), base: None, operations: Arc::default(),
        });
        let mut masked_occ = Occurrence::new(OccurrenceContent::Paint(mask_paint.handle), "Masked");
        masked_occ.mask = Some(MaskUse { source: mask_cov.handle, enabled: true, linked: true, inverted: false, offset: [0, 0] });
        let masked_occ = RecordChange::insert(&doc.artwork.occurrences, masked_occ);
        let stack = doc.composition().result;
        let mut entries = doc.artwork.stacks.get(stack).unwrap().clone();
        entries.entries.insert(0, masked_occ.handle);
        doc.apply(Edit::Batch(vec![
            Edit::Coverage(mask_cov),
            Edit::Paint(mask_paint),
            Edit::Occurrence(masked_occ),
            Edit::Stack(RecordChange::replace(&doc.artwork.stacks, stack, Some(entries)).unwrap()),
        ])).unwrap();

        let words = vec![0x4444_4444u32; (512u32.div_ceil(8) * 256) as usize];
        let selection = Selection::pixels(Arc::new(SelectionPixels::new([512, 256], [0, 0, 512, 256], words).unwrap()));
        let saved_sel = RecordChange::insert(&doc.artwork.selections, SavedSelection { selection });
        let sel_occ = RecordChange::insert(&doc.artwork.occurrences, Occurrence::new(OccurrenceContent::Selection(saved_sel.handle), "SavedMask"));
        let mut entries = doc.artwork.stacks.get(stack).unwrap().clone();
        entries.entries.insert(0, sel_occ.handle);
        doc.apply(Edit::Batch(vec![
            Edit::SavedSelection(saved_sel),
            Edit::Occurrence(sel_occ),
            Edit::Stack(RecordChange::replace(&doc.artwork.stacks, stack, Some(entries)).unwrap()),
        ])).unwrap();

        let lut = Arc::new(Lut3d::from_samples(2, [[0.; 3], [1.; 3]], "Warm".into(), vec![[0.25, 0.5, 0.75]; 8].into()).unwrap());
        let mut lookup = EffectInstance::new(layer_core::bundled_effect_catalog().get("color_lookup").unwrap().program());
        lookup.set("resource", EffectValue::Lut3d(Some(lut))).unwrap();
        let (_, lut_edit) = effect_insertion(&doc, lookup, "Lookup");
        doc.apply(lut_edit).unwrap();

        let icc = layer_core::authored::Resource::<[u8]>::from(vec![0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]);
        let mut builder = SourceBuilder::new([4, 4], SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: SampleDepth::U8,
            profile: ColorProfile::Icc(icc),
            profile_assumed: false,
        }, 1024 * 1024).unwrap();
        for _ in 0..4 { builder.push_row(&[40, 80, 120, 255].repeat(4)).unwrap(); }
        let photo_source = Arc::new(builder.finish().unwrap());
        let (_, photo_edit) = doc.create_object_layer_edit("Photo", layer_core::ImageObject::new(photo_source.into()), None, 0).unwrap();
        doc.apply(photo_edit).unwrap();

        let mut working = doc.working.clone();
        working.occurrence = Some(paint_layer);
        working.target = Some(paint_target);
        working.layer_selection = [paint_layer].into();
        working.layer_anchor = Some(paint_layer);
        doc.apply(Edit::Working(working)).unwrap();

        let mut s = launched(UiSession::from_project(
            Recorder { tiled_sources: true, ..Default::default() },
            doc,
            crate::BeginSource::Clean,
            [800, 600],
            Platform::Gtk,
        ).unwrap());
        s.frame(1, 1).unwrap();
        s
    }

    fn select_for_layer_copy(s: &mut UiSession<Recorder>, handle: OccurrenceHandle) {
        if s.engine.document().scene().occurrence(handle).is_some_and(|o| o.kind() == LayerKind::Selection) {
            let previous = s.engine.document().working.layer_selection.clone();
            layer(s, LayerAction::SelectRow { id: occurrence_token(handle), extend: false, toggle: true });
            for old in previous {
                if old != handle {
                    layer(s, LayerAction::SelectRow { id: occurrence_token(old), extend: false, toggle: true });
                }
            }
        } else {
            layer(s, LayerAction::Select { id: occurrence_token(handle), mask: false });
        }
    }

    #[test]
    fn paste_layers_between_two_copies_of_one_drawing() {
        use layer_core::raster::{RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};
        let mut master = same_lineage_master_session();
        let master_bytes = package_bytes(&master.engine.capture_artwork(0).unwrap());

        let mut copy_a = open_package_session(&master_bytes);
        let mut copy_b = open_package_session(&master_bytes);

        let store_dir = std::env::temp_dir().join(format!("capy-paste-lineage-{}", PortableId::random()));
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut store = pollster::block_on(layer_core::package::session_store::SessionStore::open(&store_dir)).unwrap();
        pollster::block_on(copy_b.capture_session().unwrap().checkpoint(&mut store, &cancel)).unwrap();

        let painted_a = find_layer(copy_a.engine.document(), "Painted");
        let target_a = copy_a.engine.document().scene().source_target(painted_a).unwrap();
        let mut painted_data = (*copy_a.engine.document().target_raster(target_a).unwrap().wait_data().unwrap()).clone();
        let color = copy_a.engine.document().composition().color;
        painted_data.tiles.insert(
            TileKey { plane: RasterPlane::Color, coordinate: [1, 0] },
            RasterTile::backed(TileBlob::encode(RasterPlane::Color.descriptor(color), &vec![200; 256 * 256 * 4]).unwrap()),
        );
        copy_a.layer_edit(Edit::SetRaster { target: target_a, revision: RasterRevision::backed(painted_data) }).unwrap();
        let masked_a = find_layer(copy_a.engine.document(), "Masked");
        let mask_target_a = SourceTarget::Coverage(copy_a.engine.document().scene().occurrence(masked_a).unwrap().mask.as_ref().unwrap().source);
        let mut mask_data = (*copy_a.engine.document().target_raster(mask_target_a).unwrap().wait_data().unwrap()).clone();
        mask_data.tiles.insert(
            TileKey { plane: RasterPlane::Mask, coordinate: [1, 0] },
            RasterTile::backed(TileBlob::encode(RasterPlane::Mask.descriptor(color), &vec![64; 256 * 256]).unwrap()),
        );
        copy_a.layer_edit(Edit::SetRaster { target: mask_target_a, revision: RasterRevision::backed(mask_data) }).unwrap();
        copy_a.frame(2, 2).unwrap();

        let before_b = copy_b.engine.document().clone();
        let before_checkpoint = copy_b.engine.checkpoint();

        for name in ["Painted", "Masked", "SavedMask", "Lookup", "Photo"] {
            let handle = find_layer(copy_a.engine.document(), name);
            select_for_layer_copy(&mut copy_a, handle);
            let clip = copy_selected_layer(&mut copy_a, name);
            copy_b.paste_clip(&clip, PasteMode::Paste).unwrap_or_else(|error| panic!("paste {name}: {error}"));
            copy_b.frame(3, 3).unwrap();
            if copy_b.selection_masks.target().is_some() {
                invoke(&mut copy_b, CommandId::ReturnToArtwork);
                copy_b.frame(3, 3).unwrap();
            }
        }

        let pasted_order = copy_b.engine.document().scene().order().len();
        assert_eq!(pasted_order, before_b.scene().order().len() + 5);

        let pasted_capture = copy_b.engine.capture_artwork(0).unwrap();
        let reopened = reopen_capture(&pasted_capture);
        assert_eq!(reopened.scene().order().len(), pasted_order);
        let painted_count = reopened.scene().order().iter().filter(|&&h| reopened.scene().occurrence(h).is_some_and(|o| o.name.as_ref() == "Painted")).count();
        assert_eq!(painted_count, 2);
        let pasted_painted = reopened.scene().order().iter().copied().find(|&h| reopened.scene().occurrence(h).is_some_and(|o| o.name.as_ref() == "Painted")).unwrap();
        let pasted_tiles = reopened.target_raster(reopened.scene().source_target(pasted_painted).unwrap()).unwrap().wait_data().unwrap();
        assert_eq!(pasted_tiles.tiles.len(), 2);

        pollster::block_on(copy_b.capture_session().unwrap().checkpoint(&mut store, &cancel)).unwrap();
        pollster::block_on(store.make_durable(&copy_b.engine.retained_tiles(), &cancel)).unwrap();
        let restored = SessionRestore::from_core(pollster::block_on(store.load(layer_core::ProjectLimits::default(), &cancel)).unwrap().unwrap()).unwrap();
        assert_eq!(restored.document().scene().order().len(), pasted_order);

        for _ in 0..5 {
            invoke(&mut copy_b, CommandId::Undo);
            copy_b.frame(4, 4).unwrap();
        }
        assert_eq!(copy_b.engine.checkpoint(), before_checkpoint);
        assert_live_artwork_eq(copy_b.engine.document(), &before_b);
        pollster::block_on(copy_b.capture_session().unwrap().checkpoint(&mut store, &cancel)).unwrap();
        let mut restored_undone = SessionRestore::from_core(pollster::block_on(store.load(layer_core::ProjectLimits::default(), &cancel)).unwrap().unwrap()).unwrap().editor;
        assert_eq!(restored_undone.document().scene().order().len(), before_b.scene().order().len());
        for _ in 0..5 { assert!(restored_undone.redo().unwrap()); }
        assert_eq!(restored_undone.document().scene().order().len(), pasted_order);

        let mut copy_c = open_package_session(&master_bytes);
        for name in ["Painted", "Photo"] {
            let handle = find_layer(master.engine.document(), name);
            select_for_layer_copy(&mut master, handle);
            let clip = copy_selected_layer(&mut master, name);
            copy_c.paste_clip(&clip, PasteMode::Paste).unwrap_or_else(|error| panic!("memory-to-package paste {name}: {error}"));
            copy_c.frame(5, 5).unwrap();
            let handle = find_layer(copy_c.engine.document(), name);
            select_for_layer_copy(&mut copy_c, handle);
            let reverse_clip = copy_selected_layer(&mut copy_c, name);
            master.paste_clip(&reverse_clip, PasteMode::Paste).unwrap_or_else(|error| panic!("package-to-memory paste {name}: {error}"));
            master.frame(5, 5).unwrap();
        }
        drop(store);
        let _ = std::fs::remove_dir_all(&store_dir);
    }

    fn rewrite_package_manifest(bytes: &[u8], mut mutate: impl FnMut(&mut serde_json::Value)) -> Vec<u8> {
        use layer_core::package::archive::{Directory, InputMember, crc32, write_archive};
        let mut cursor = std::io::Cursor::new(bytes);
        let dir = Directory::read(&mut cursor, 64, 64 * 1024 * 1024).unwrap();
        let parts: Vec<(String, Vec<u8>)> = dir.members.iter().map(|member| {
            let mut data = dir.read_member(&mut cursor, member, 64 * 1024 * 1024).unwrap();
            if member.name == "manifest.json" {
                let mut value: serde_json::Value = serde_json::from_slice(&data).unwrap();
                mutate(&mut value);
                data = serde_json::to_vec(&value).unwrap();
            }
            (member.name.clone(), data)
        }).collect();
        let mut cursors: Vec<std::io::Cursor<&[u8]>> = parts.iter().map(|(_, data)| std::io::Cursor::new(data.as_slice())).collect();
        let mut members: Vec<InputMember<'_>> = parts.iter().zip(&mut cursors).map(|((name, data), cursor)| InputMember {
            name: name.as_str(),
            length: data.len() as u64,
            crc32: crc32(data),
            input: cursor,
        }).collect();
        let mut out = Vec::new();
        write_archive(&mut out, &mut members, 64 * 1024 * 1024).unwrap();
        out
    }

    fn replace_json_string(value: &mut serde_json::Value, from: &str, to: &str) {
        match value {
            serde_json::Value::String(text) if text == from => *text = to.to_owned(),
            serde_json::Value::Array(items) => for item in items { replace_json_string(item, from, to); },
            serde_json::Value::Object(map) => for item in map.values_mut() { replace_json_string(item, from, to); },
            _ => {}
        }
    }

    #[test]
    fn paste_remaps_conflicting_resource_ids_and_preserves_save_and_undo() {
        use layer_core::{
            EffectInstance, EffectValue, Lut3d, Selection, SelectionPixels,
            authored::{MaskUse, Occurrence, OccurrenceContent, RecordChange, Resource, SavedSelection},
            color::{ColorProfile, source::{SourceBuilder, SourceChannels, SourceInterpretation}},
            package::{ImmutableBacking, archive::Directory, codec::open},
            raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey},
        };
        let master = same_lineage_master_session();
        let master_bytes = package_bytes(&master.engine.capture_artwork(0).unwrap());
        let mut target = open_package_session(&master_bytes);

        let master_manifest: serde_json::Value = {
            let mut cursor = std::io::Cursor::new(master_bytes.as_slice());
            let dir = Directory::read(&mut cursor, 64, 64 * 1024 * 1024).unwrap();
            serde_json::from_slice(&dir.read_member(&mut cursor, dir.member("manifest.json").unwrap(), 64 * 1024 * 1024).unwrap()).unwrap()
        };
        let master_sel_chunk_id = master_manifest["resources"].as_array().unwrap().iter()
            .find(|r| r["type"] == "capy.selection-coverage/1").unwrap()["id"].as_str().unwrap().to_owned();

        let duplicate_id_file = rewrite_package_manifest(&master_bytes, |manifest| {
            let mut duplicate = manifest["resources"][0].clone();
            duplicate["crc32"] = serde_json::json!("00000000");
            manifest["resources"].as_array_mut().unwrap().push(duplicate);
        });
        let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(duplicate_id_file))).unwrap();
        assert!(matches!(
            open(backing, Default::default(), &std::sync::atomic::AtomicBool::new(false)),
            Ok(layer_core::package::codec::OpenOutcome::Failure { .. }) | Err(_)
        ));

        let target_doc = target.engine.document();
        let color = target_doc.composition().color;
        let paint_id = target_doc.target_raster(target_doc.scene().source_target(find_layer(target_doc, "Painted")).unwrap()).unwrap()
            .wait_data().unwrap().tiles[&TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }].wait_backing().unwrap().resource_id();
        let mask_cov_handle = target_doc.scene().occurrence(find_layer(target_doc, "Masked")).unwrap().mask.as_ref().unwrap().source;
        let mask_id = target_doc.target_raster(SourceTarget::Coverage(mask_cov_handle)).unwrap()
            .wait_data().unwrap().tiles[&TileKey { plane: RasterPlane::Mask, coordinate: [0, 0] }].wait_backing().unwrap().resource_id();
        let lut_id = target_doc.scene().effect(find_layer(target_doc, "Lookup")).unwrap().lut3d().unwrap().resource().unwrap().id();
        let orig_photo = &target_doc.scene().object_layer(find_layer(target_doc, "Photo")).unwrap().image;
        let photo_id = orig_photo.id();
        let photo_tile_id = orig_photo.tiles[&[0, 0]].resource_id();
        let ColorProfile::Icc(orig_icc) = &orig_photo.interpretation.profile else { panic!() };
        let icc_id = orig_icc.id();

        let mut forged = Document::new(PortableId::random(), 512, 256, layer_core::DocumentNames { paint: "Painted".into(), paper: "Paper".into() });
        let forged_paint = TileBlob::encode(RasterPlane::Color.descriptor(color), &vec![12; 256 * 256 * 4]).unwrap();
        let forged_paint = TileBlob::from_package(paint_id, forged_paint.descriptor, forged_paint.memory_compressed().unwrap().unwrap()).unwrap();
        let forged_paint_target = forged.working.target.unwrap();
        forged.apply(Edit::SetRaster {
            target: forged_paint_target,
            revision: RasterRevision::backed(RasterData {
                tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, RasterTile::backed(forged_paint))].into(),
                watercolor: None,
            }),
        }).unwrap();

        let forged_mask_blob = TileBlob::encode(RasterPlane::Mask.descriptor(color), &vec![33; 256 * 256]).unwrap();
        let forged_mask_blob = TileBlob::from_package(mask_id, forged_mask_blob.descriptor, forged_mask_blob.memory_compressed().unwrap().unwrap()).unwrap();
        let mask_cov = RecordChange::insert(&forged.artwork.coverage, layer_core::authored::CoverageSource {
            domain: [512, 256], default_coverage: 1.,
            raster: RasterRevision::backed(RasterData {
                tiles: [(TileKey { plane: RasterPlane::Mask, coordinate: [0, 0] }, RasterTile::backed(forged_mask_blob))].into(),
                watercolor: None,
            }),
            operations: Arc::default(),
        });
        let mask_paint = RecordChange::insert(&forged.artwork.paint, layer_core::authored::PaintSource {
            domain: [512, 256], raster: Default::default(), base: None, operations: Arc::default(),
        });
        let mut masked_occ = Occurrence::new(OccurrenceContent::Paint(mask_paint.handle), "Masked");
        masked_occ.mask = Some(MaskUse { source: mask_cov.handle, enabled: true, linked: true, inverted: false, offset: [0, 0] });
        let masked_occ = RecordChange::insert(&forged.artwork.occurrences, masked_occ);
        let stack = forged.composition().result;
        let mut entries = forged.artwork.stacks.get(stack).unwrap().clone();
        entries.entries.insert(0, masked_occ.handle);
        forged.apply(Edit::Batch(vec![
            Edit::Coverage(mask_cov), Edit::Paint(mask_paint), Edit::Occurrence(masked_occ),
            Edit::Stack(RecordChange::replace(&forged.artwork.stacks, stack, Some(entries)).unwrap()),
        ])).unwrap();

        let forged_words = vec![0x1111_1111u32; (512u32.div_ceil(8) * 256) as usize];
        let forged_sel_pixels = SelectionPixels::new([512, 256], [0, 0, 512, 256], forged_words).unwrap();
        let saved_sel = RecordChange::insert(&forged.artwork.selections, SavedSelection { selection: Selection::pixels(Arc::new(forged_sel_pixels)) });
        let sel_occ = RecordChange::insert(&forged.artwork.occurrences, Occurrence::new(OccurrenceContent::Selection(saved_sel.handle), "SavedMask"));
        let mut entries = forged.artwork.stacks.get(stack).unwrap().clone();
        entries.entries.insert(0, sel_occ.handle);
        forged.apply(Edit::Batch(vec![
            Edit::SavedSelection(saved_sel), Edit::Occurrence(sel_occ),
            Edit::Stack(RecordChange::replace(&forged.artwork.stacks, stack, Some(entries)).unwrap()),
        ])).unwrap();

        let raw_lut = Lut3d::from_samples(2, [[0.; 3], [1.; 3]], "Forged".into(), vec![[0.9, 0.1, 0.2]; 8].into()).unwrap();
        let forged_lut = Arc::new(Lut3d::from_resource(2, [[0.; 3], [1.; 3]], "Forged".into(), Resource::with_id(lut_id, raw_lut.storage().unwrap().clone())).unwrap());
        let mut lookup = EffectInstance::new(layer_core::bundled_effect_catalog().get("color_lookup").unwrap().program());
        lookup.set("resource", EffectValue::Lut3d(Some(forged_lut))).unwrap();
        let (_, lut_edit) = effect_insertion(&forged, lookup, "Lookup");
        forged.apply(lut_edit).unwrap();

        let forged_icc = Resource::<[u8]>::with_id(icc_id, Arc::from([0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x00, 0x11]));
        let mut builder = SourceBuilder::new([4, 4], SourceInterpretation {
            channels: SourceChannels::Rgba, depth: SampleDepth::U8, profile: ColorProfile::Icc(forged_icc), profile_assumed: false,
        }, 1024 * 1024).unwrap();
        for _ in 0..4 { builder.push_row(&[40, 80, 120, 255].repeat(4)).unwrap(); }
        let mut bad_icc_source = builder.finish().unwrap();
        let t = bad_icc_source.tiles.remove(&[0, 0]).unwrap();
        bad_icc_source.tiles.insert([0, 0], Arc::new(TileBlob::from_package(photo_tile_id, t.descriptor, t.memory_compressed().unwrap().unwrap()).unwrap()));
        let (_, photo_edit) = forged.create_object_layer_edit("PhotoBadIcc", layer_core::ImageObject::new(layer_core::Image::with_id(photo_id, Arc::new(bad_icc_source))), None, 0).unwrap();
        forged.apply(photo_edit).unwrap();

        let forged_bytes = package_bytes(&layer_core::Editor::new(forged).capture(0, Default::default()).unwrap());
        let forged_bytes = rewrite_package_manifest(&forged_bytes, |manifest| {
            let old_sel_id = manifest["resources"].as_array().unwrap().iter()
                .find(|r| r["type"] == "capy.selection-coverage/1").unwrap()["id"].as_str().unwrap().to_owned();
            replace_json_string(manifest, &old_sel_id, &master_sel_chunk_id);
        });
        let mut forged_session = open_package_session(&forged_bytes);

        let mut forged_tile_doc = Document::new(PortableId::random(), 512, 256, layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
        let mut builder = SourceBuilder::new([4, 4], SourceInterpretation {
            channels: SourceChannels::Rgba, depth: SampleDepth::U8, profile: ColorProfile::Builtin(RgbSpace::Srgb), profile_assumed: false,
        }, 1024 * 1024).unwrap();
        for _ in 0..4 { builder.push_row(&[1, 2, 3, 255].repeat(4)).unwrap(); }
        let mut bad_tile_source = builder.finish().unwrap();
        let t = bad_tile_source.tiles.remove(&[0, 0]).unwrap();
        bad_tile_source.tiles.insert([0, 0], Arc::new(TileBlob::from_package(photo_tile_id, t.descriptor, t.memory_compressed().unwrap().unwrap()).unwrap()));
        let (_, photo_edit) = forged_tile_doc.create_object_layer_edit("PhotoBadTile", layer_core::ImageObject::new(layer_core::Image::new(Arc::new(bad_tile_source))), None, 0).unwrap();
        forged_tile_doc.apply(photo_edit).unwrap();
        let forged_tile_bytes = package_bytes(&layer_core::Editor::new(forged_tile_doc).capture(0, Default::default()).unwrap());
        let mut forged_tile_session = open_package_session(&forged_tile_bytes);

        let before_target = target.engine.document().clone();
        let before_layers = before_target.scene().order().len();
        for name in ["Painted", "Masked", "SavedMask", "Lookup", "PhotoBadIcc"] {
            let handle = find_layer(forged_session.engine.document(), name);
            select_for_layer_copy(&mut forged_session, handle);
            let clip = copy_selected_layer(&mut forged_session, name);
            target.paste_clip(&clip, PasteMode::Paste).unwrap_or_else(|e| panic!("conflicting {name} must remap and paste: {e:?}"));
            assert_eq!(target.engine.document().scene().order().len(), before_layers + 1);
            let saved = package_bytes(&target.engine.capture_artwork(0).unwrap());
            let reopened = open_package_session(&saved);
            assert_eq!(reopened.engine.document().scene().order().len(), before_layers + 1);
            invoke(&mut target, CommandId::Undo);
            assert_live_artwork_eq(target.engine.document(), &before_target);
        }
        let handle = find_layer(forged_tile_session.engine.document(), "PhotoBadTile");
        select_for_layer_copy(&mut forged_tile_session, handle);
        let clip = copy_selected_layer(&mut forged_tile_session, "PhotoBadTile");
        target.paste_clip(&clip, PasteMode::Paste).expect("conflicting PhotoBadTile must remap and paste");
        let saved = package_bytes(&target.engine.capture_artwork(0).unwrap());
        let reopened = open_package_session(&saved);
        assert_eq!(reopened.engine.document().scene().order().len(), before_layers + 1);
        invoke(&mut target, CommandId::Undo);
        assert_live_artwork_eq(target.engine.document(), &before_target);
    }

    #[test]
    fn pasting_multiple_svgs_and_mixed_images_keeps_order_in_one_undo_step() {
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let svg_a = br##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80"><title>AlphaSvg</title><rect x="5" y="5" width="80" height="40" fill="#336699"/></svg>"##;
        let svg_b = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="60"><title>BetaSvg</title><circle cx="50" cy="30" r="20" fill="#cc3344"/></svg>"##;
        let doc_a = layer_svg::import_svg_bytes(svg_a, "a.svg", &layer_svg::SvgImportLimits::default(), &cancel).unwrap().document;
        let doc_b = layer_svg::import_svg_bytes(svg_b, "b.svg", &layer_svg::SvgImportLimits::default(), &cancel).unwrap().document;

        let mut s = clip_session();
        let before = s.engine.document().scene().order().len();
        let undo_before = s.engine.undo_len();
        let ctx = s.image_placement_context(None, None).unwrap();
        s.paste_placed_items(
            vec![
                PlacedItem::Svg(Box::new(doc_a.clone())),
                PlacedItem::Svg(Box::new(doc_b.clone())),
            ],
            PasteMode::Paste,
            &ctx,
            false,
        )
        .unwrap();
        assert_eq!(s.engine.document().scene().order().len(), before + 2);
        assert_eq!(s.engine.undo_len(), undo_before + 1);
        let names: Vec<String> = s
            .engine
            .document()
            .scene()
            .order()
            .iter()
            .take(2)
            .map(|&h| s.engine.document().scene().occurrence(h).unwrap().name.to_string())
            .collect();
        assert_eq!(names, vec!["AlphaSvg", "BetaSvg"]);
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.document().scene().order().len(), before);

        let pic_1 = Arc::unwrap_or_clone(rgba8_source([20, 20], |_, _| [10, 200, 30, 255]));
        let pic_2 = Arc::unwrap_or_clone(rgba8_source([24, 16], |_, _| [200, 30, 10, 255]));
        let ctx2 = s.image_placement_context(None, None).unwrap();
        s.paste_placed_items(
            vec![
                PlacedItem::Image("FirstPhoto".into(), pic_1),
                PlacedItem::Svg(Box::new(doc_a)),
                PlacedItem::Image("SecondPhoto".into(), pic_2),
            ],
            PasteMode::Paste,
            &ctx2,
            true,
        )
        .unwrap();
        assert_eq!(s.engine.document().scene().order().len(), before + 3);
        assert_eq!(s.engine.undo_len(), undo_before + 1);
        let mixed_names: Vec<String> = s
            .engine
            .document()
            .scene()
            .order()
            .iter()
            .take(3)
            .map(|&h| s.engine.document().scene().occurrence(h).unwrap().name.to_string())
            .collect();
        assert_eq!(mixed_names, vec!["FirstPhoto", "AlphaSvg", "SecondPhoto"]);
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.document().scene().order().len(), before);

        let loc = Localizer::shared(UiLanguage::English);
        let new_svgs = clipboard_placed_document(
            vec![
                PlacedItem::Svg(Box::new(doc_b.clone())),
                PlacedItem::Svg(Box::new(
                    layer_svg::import_svg_bytes(svg_a, "a.svg", &layer_svg::SvgImportLimits::default(), &cancel)
                        .unwrap()
                        .document,
                )),
            ],
            PhotoOpenPolicy::default(),
            &loc,
        )
        .unwrap();
        assert_eq!(new_svgs.composition().size, [120, 80]);
        let new_names: Vec<String> = new_svgs
            .scene()
            .order()
            .iter()
            .map(|&h| new_svgs.scene().occurrence(h).unwrap().name.to_string())
            .collect();
        assert_eq!(new_names, vec!["BetaSvg", "AlphaSvg"]);

        let pic = Arc::unwrap_or_clone(rgba8_source([20, 90], |_, _| [10, 200, 30, 255]));
        let new_mixed = clipboard_placed_document(
            vec![
                PlacedItem::Image("PhotoOne".into(), pic),
                PlacedItem::Svg(Box::new(doc_b)),
            ],
            PhotoOpenPolicy::default(),
            &loc,
        )
        .unwrap();
        assert_eq!(new_mixed.composition().size, [100, 90]);
        let mixed_doc_names: Vec<String> = new_mixed
            .scene()
            .order()
            .iter()
            .map(|&h| new_mixed.scene().occurrence(h).unwrap().name.to_string())
            .collect();
        assert_eq!(mixed_doc_names, vec!["PhotoOne", "BetaSvg"]);
    }
}
