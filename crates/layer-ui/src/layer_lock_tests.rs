#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LockCase {
    None,
    EditSelf,
    EditFolder,
    PositionSelf,
    PositionFolder,
    PixelsSelf,
    AlphaSelf,
}

impl LockCase {
    const ALL: [Self; 7] = [
        Self::None,
        Self::EditSelf,
        Self::EditFolder,
        Self::PositionSelf,
        Self::PositionFolder,
        Self::PixelsSelf,
        Self::AlphaSelf,
    ];
    fn blocks_position(self) -> bool {
        matches!(self, Self::EditSelf | Self::EditFolder | Self::PositionSelf | Self::PositionFolder)
    }
    fn blocks_pixels(self) -> bool {
        matches!(self, Self::EditSelf | Self::EditFolder | Self::PixelsSelf)
    }
    fn blocks_edit(self) -> bool {
        matches!(self, Self::EditSelf | Self::EditFolder)
    }
    fn position_notice(self, layer_name: &str, folder_name: &str) -> Option<String> {
        match self {
            Self::EditSelf | Self::EditFolder => Some("The active layer is locked".into()),
            Self::PositionSelf => Some(format!("The position of {layer_name} is locked")),
            Self::PositionFolder => Some(format!("The position of {folder_name} is locked")),
            _ => None,
        }
    }
    fn pixels_notice(self, layer_name: &str) -> Option<String> {
        match self {
            Self::EditSelf | Self::EditFolder => Some("The active layer is locked".into()),
            Self::PixelsSelf => Some(format!("The pixels of {layer_name} are locked")),
            _ => None,
        }
    }
    fn transform_notice(self, layer_name: &str, folder_name: &str) -> Option<String> {
        self.pixels_notice(layer_name).or_else(|| self.position_notice(layer_name, folder_name))
    }
}

fn find_layer_by_name(doc: &Document, name: &str) -> OccurrenceHandle {
    doc.scene().order().iter().copied().find(|&h| doc.scene().occurrence(h).is_some_and(|o| o.name.as_ref() == name)).unwrap()
}

fn lock_paint_doc() -> (UiSession<Recorder>, OccurrenceHandle, OccurrenceHandle, OccurrenceHandle, OccurrenceHandle) {
    let doc = Document::new(
        layer_core::authored::PortableId::random(),
        256,
        256,
        layer_core::DocumentNames { paint: "Below".into(), paper: "Paper".into() },
    );
    let below = doc.working.occurrence.unwrap();
    let mut s = launched(UiSession::new(Recorder { tiled_sources: true, ..Default::default() }, doc, [1600, 1000], Platform::Gtk).unwrap());
    layer(&mut s, LayerAction::New { group: false, clipped: false });
    let sibling = s.engine.document().working.occurrence.unwrap();
    layer(&mut s, LayerAction::Rename { id: occurrence_token(sibling), name: "Sibling".into() });
    layer(&mut s, LayerAction::New { group: false, clipped: false });
    let ink = s.engine.document().working.occurrence.unwrap();
    layer(&mut s, LayerAction::Rename { id: occurrence_token(ink), name: "Ink".into() });
    layer(&mut s, LayerAction::New { group: false, clipped: true });
    let clipped = s.engine.document().working.occurrence.unwrap();
    layer(&mut s, LayerAction::Rename { id: occurrence_token(clipped), name: "Clipped".into() });

    let group_edit = s.engine.document().group_layers_edit(&[clipped, ink, sibling], layer_core::LayerBlend::Normal, "Folder").unwrap();
    s.layer_edit(group_edit).unwrap();
    let folder = find_layer_by_name(s.engine.document(), "Folder");
    layer(&mut s, LayerAction::Select { id: occurrence_token(ink), mask: false });

    select(&mut s, rectangle([20., 20., 100., 100.]));
    invoke(&mut s, CommandId::FillSelection);
    s.frame(1, 1).unwrap();
    layer(&mut s, LayerAction::Deselect);
    s.dismiss_notice();
    (s, folder, ink, clipped, below)
}

fn apply_lock_case(s: &mut UiSession<Recorder>, folder: OccurrenceHandle, target: OccurrenceHandle, case: LockCase) {
    match case {
        LockCase::None => {}
        LockCase::EditSelf => layer(s, LayerAction::Lock { id: occurrence_token(target), value: true }),
        LockCase::EditFolder => layer(s, LayerAction::Lock { id: occurrence_token(folder), value: true }),
        LockCase::PositionSelf => layer(s, LayerAction::PositionLock { id: occurrence_token(target), value: true }),
        LockCase::PositionFolder => layer(s, LayerAction::PositionLock { id: occurrence_token(folder), value: true }),
        LockCase::PixelsSelf => layer(s, LayerAction::PixelsLock { id: occurrence_token(target), value: true }),
        LockCase::AlphaSelf => layer(s, LayerAction::AlphaLock { id: occurrence_token(target), value: true }),
    }
    s.dismiss_notice();
}

fn drag_doc(s: &mut UiSession<Recorder>, from: [f32; 2], to: [f32; 2], seq: u64) {
    let mid = [0.5 * (from[0] + to[0]), 0.5 * (from[1] + to[1])];
    pen_at(s, seq, PenPhase::Down, from);
    pen_at(s, seq + 1, PenPhase::Move, mid);
    pen_at(s, seq + 2, PenPhase::Move, to);
    pen_at(s, seq + 3, PenPhase::Up, to);
    s.frame((seq + 4) * 100, (seq + 4) * 100).unwrap();
}

fn arrow_nudge(s: &mut UiSession<Recorder>, name: &str) {
    let _ = key(s, name, true, false, false);
    let _ = key(s, name, false, false, false);
}

#[test]
fn paint_layer_lock_matrix_direct_and_through_folder() {
    for case in LockCase::ALL {
        let (mut s, folder, ink, clipped, _below) = lock_paint_doc();
        apply_lock_case(&mut s, folder, ink, case);

        let before = s.engine.document().artwork.clone();
        let before_rev = s.engine.document().revision;
        let before_notice = s.last_notice_id();
        invoke(&mut s, CommandId::Move);
        drag_doc(&mut s, [60., 60.], [90., 60.], 10);
        if let Some(expected) = case.position_notice("Ink", "Folder") {
            assert_eq!(notice_text(&s), Some(expected.as_str()), "Move {case:?}");
            assert_eq!(s.last_notice_id(), before_notice + 1, "Move one notice {case:?}");
            assert_eq!(s.engine.document().artwork, before, "Move unchanged {case:?}");
            assert_eq!(s.engine.document().revision, before_rev, "Move no undo {case:?}");
        } else {
            assert_eq!(notice_text(&s), None, "Move allowed {case:?}");
            assert_ne!(s.engine.document().scene().occurrence(ink).unwrap().offset, [0, 0], "Move shifted {case:?}");
            invoke(&mut s, CommandId::Undo);
        }

        s.dismiss_notice();
        let before_rev = s.engine.document().revision;
        let before_notice = s.last_notice_id();
        invoke(&mut s, CommandId::Move);
        arrow_nudge(&mut s, "ArrowRight");
        if let Some(expected) = case.position_notice("Ink", "Folder") {
            assert_eq!(notice_text(&s), Some(expected.as_str()), "Nudge {case:?}");
            assert_eq!(s.last_notice_id(), before_notice + 1, "Nudge one notice {case:?}");
            assert_eq!(s.engine.document().revision, before_rev, "Nudge no undo {case:?}");
        } else {
            assert_eq!(notice_text(&s), None, "Nudge allowed {case:?}");
            assert_ne!(s.engine.document().revision, before_rev, "Nudge committed {case:?}");
            assert_eq!(s.engine.document().scene().occurrence(ink).unwrap().offset[0].rem_euclid(256), 1, "Nudge shifted +1px {case:?}");
            invoke(&mut s, CommandId::Undo);
        }

        s.dismiss_notice();
        let align_reason = s.command_disabled_reason(CommandId::AlignLeft);
        if let Some(expected) = case.position_notice("Ink", "Folder") {
            assert_eq!(align_reason.as_deref(), Some(expected.as_str()), "Align reason {case:?}");
            assert_eq!(s.dispatch(UiAction::Invoke { command: CommandId::AlignLeft }).unwrap_err(), expected, "Align err {case:?}");
        } else {
            assert_eq!(align_reason, None, "Align enabled {case:?}");
        }

        let transform_reason = s.transform_refusal();
        if let Some(expected) = case.transform_notice("Ink", "Folder") {
            assert_eq!(transform_reason.as_deref(), Some(expected.as_str()), "Transform reason {case:?}");
            assert!(!s.command(CommandId::ScaleRotate).enabled, "Transform disabled {case:?}");
            let target = s.engine.document().scene().source_target(ink).unwrap();
            assert_eq!(s.engine.document().layer_transform_refusal(target), Some(layer_core::TransformPixelsRefusal::Locked), "Flip/Turn refused {case:?}");
        } else {
            assert_eq!(transform_reason, None, "Transform enabled {case:?}");
            assert!(s.command(CommandId::ScaleRotate).enabled, "ScaleRotate enabled {case:?}");
            let target = s.engine.document().scene().source_target(ink).unwrap();
            assert_eq!(s.engine.document().layer_transform_refusal(target), None, "Flip/Turn allowed {case:?}");
        }

        s.dismiss_notice();
        let before_rev = s.engine.document().revision;
        let before_notice = s.last_notice_id();
        invoke(&mut s, CommandId::Pen);
        stroke(&mut s, 30);
        if let Some(expected) = case.pixels_notice("Ink") {
            assert_eq!(notice_text(&s), Some(expected.as_str()), "Brush {case:?}");
            assert_eq!(s.last_notice_id(), before_notice + 1, "Brush one notice {case:?}");
            assert_eq!(s.engine.document().revision, before_rev, "Brush no undo {case:?}");
        } else {
            assert_eq!(notice_text(&s), None, "Brush allowed {case:?}");
            assert_ne!(s.engine.document().revision, before_rev, "Brush painted {case:?}");
            invoke(&mut s, CommandId::Undo);
        }

        s.dismiss_notice();
        let before_rev = s.engine.document().revision;
        let before_notice = s.last_notice_id();
        invoke(&mut s, CommandId::Eraser);
        stroke(&mut s, 40);
        let expected_eraser = if case == LockCase::AlphaSelf {
            Some("Alpha lock keeps this layer's transparency, so erasing has no effect".to_string())
        } else {
            case.pixels_notice("Ink")
        };
        if let Some(expected) = expected_eraser {
            assert_eq!(notice_text(&s), Some(expected.as_str()), "Eraser {case:?}");
            assert_eq!(s.last_notice_id(), before_notice + 1, "Eraser one notice {case:?}");
            assert_eq!(s.engine.document().revision, before_rev, "Eraser no undo {case:?}");
        } else {
            assert_eq!(notice_text(&s), None, "Eraser allowed {case:?}");
            assert_ne!(s.engine.document().revision, before_rev, "Eraser erased {case:?}");
            invoke(&mut s, CommandId::Undo);
        }

        s.dismiss_notice();
        let before_rev = s.engine.document().revision;
        let before_notice = s.last_notice_id();
        invoke(&mut s, CommandId::Gradient);
        drag_doc(&mut s, [30., 30.], [90., 90.], 50);
        if let Some(expected) = case.pixels_notice("Ink") {
            assert_eq!(notice_text(&s), Some(expected.as_str()), "Gradient {case:?}");
            assert_eq!(s.last_notice_id(), before_notice + 1, "Gradient one notice {case:?}");
            assert_eq!(s.engine.document().revision, before_rev, "Gradient no undo {case:?}");
        } else {
            assert_eq!(notice_text(&s), None, "Gradient allowed {case:?}");
            assert_ne!(s.engine.document().revision, before_rev, "Gradient painted {case:?}");
            invoke(&mut s, CommandId::Undo);
        }

        s.dismiss_notice();
        let before_rev = s.engine.document().revision;
        let before_notice = s.last_notice_id();
        invoke(&mut s, CommandId::Figure);
        drag_doc(&mut s, [30., 30.], [90., 90.], 60);
        if let Some(expected) = case.pixels_notice("Ink") {
            assert_eq!(notice_text(&s), Some(expected.as_str()), "Figure {case:?}");
            assert_eq!(s.last_notice_id(), before_notice + 1, "Figure one notice {case:?}");
            assert_eq!(s.engine.document().revision, before_rev, "Figure no undo {case:?}");
        } else {
            assert_eq!(notice_text(&s), None, "Figure allowed {case:?}");
            assert_ne!(s.engine.document().revision, before_rev, "Figure painted {case:?}");
            invoke(&mut s, CommandId::Undo);
        }

        s.dismiss_notice();
        let before_rev = s.engine.document().revision;
        let before_notice = s.last_notice_id();
        let before_regions = s.engine.backend().region_requests.len();
        invoke(&mut s, CommandId::Fill);
        pen_at(&mut s, 65, PenPhase::Down, [50., 50.]);
        pen_at(&mut s, 66, PenPhase::Up, [50., 50.]);
        s.frame(67, 67).unwrap();
        if let Some(expected) = case.pixels_notice("Ink") {
            assert_eq!(notice_text(&s), Some(expected.as_str()), "Bucket fill {case:?}");
            assert_eq!(s.last_notice_id(), before_notice + 1, "Bucket fill one notice {case:?}");
            assert_eq!(s.engine.backend().region_requests.len(), before_regions, "Bucket fill no request {case:?}");
            assert_eq!(s.engine.document().revision, before_rev, "Bucket fill no undo {case:?}");
        } else {
            assert_eq!(notice_text(&s), None, "Bucket fill allowed {case:?}");
            assert!(s.engine.backend().region_requests.len() > before_regions, "Bucket fill requested {case:?}");
            s.cancel_layer_gesture().unwrap();
        }

        s.dismiss_notice();
        let before_rev = s.engine.document().revision;
        let before_notice = s.last_notice_id();
        invoke(&mut s, CommandId::Liquify);
        stroke(&mut s, 70);
        if let Some(expected) = case.pixels_notice("Ink") {
            assert_eq!(notice_text(&s), Some(expected.as_str()), "Liquify {case:?}");
            assert_eq!(s.last_notice_id(), before_notice + 1, "Liquify one notice {case:?}");
            assert_eq!(s.engine.document().revision, before_rev, "Liquify no undo {case:?}");
        } else {
            assert_eq!(notice_text(&s), None, "Liquify allowed {case:?}");
        }

        s.dismiss_notice();
        let sel = layer_core::Selection::polygon(vec![
            Point { x: 20., y: 20. }, Point { x: 80., y: 20. }, Point { x: 80., y: 80. }, Point { x: 20., y: 80. },
        ]).unwrap();
        let mut working = s.engine.document().working.clone();
        working.selection = Some(sel);
        s.layer_edit(layer_core::Edit::Working(working)).unwrap();

        let fill_reason = s.command_disabled_reason(CommandId::FillSelection);
        if let Some(expected) = case.pixels_notice("Ink") {
            assert_eq!(fill_reason.as_deref(), Some(expected.as_str()), "FillSelection reason {case:?}");
            assert_eq!(s.dispatch(UiAction::Invoke { command: CommandId::FillSelection }).unwrap_err(), expected, "FillSelection err {case:?}");
        } else {
            assert_eq!(fill_reason, None, "FillSelection enabled {case:?}");
        }

        let clear_reason = s.clear_layer_refusal();
        let cut_reason = s.copy_refusal(CommandId::Cut);
        let expected_clear = if case == LockCase::AlphaSelf {
            Some("Alpha lock keeps transparency; unlock the layer first".to_string())
        } else {
            case.pixels_notice("Ink")
        };
        assert_eq!(clear_reason.as_deref(), expected_clear.as_deref(), "Clear {case:?}");
        assert_eq!(cut_reason.as_deref(), expected_clear.as_deref(), "Cut {case:?}");
        if expected_clear.is_some() {
            let before_rev = s.engine.document().revision;
            let before_requests = s.state.requests.len();
            assert!(s.dispatch(UiAction::Invoke { command: CommandId::Cut }).is_err(), "Cut refused {case:?}");
            assert_eq!(s.engine.document().revision, before_rev, "Cut no undo {case:?}");
            assert_eq!(s.state.requests.len(), before_requests, "Cut left clipboard untouched {case:?}");
            assert!(!s.state.requests.iter().any(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Copy { .. } })), "Cut never requests clipboard {case:?}");
        }
        assert_eq!(s.copy_refusal(CommandId::Copy), None, "Copy always allowed {case:?}");
        layer(&mut s, LayerAction::Deselect);

        let merge_down = s.merge_refusal(layer_core::MergeKind::Down);
        if case == LockCase::PixelsSelf {
            assert_eq!(merge_down.as_deref(), Some("The pixels of Ink are locked"), "MergeDown {case:?}");
        } else if case.blocks_edit() {
            assert_eq!(merge_down.as_deref(), Some("Unlock the layers to merge first"), "MergeDown edit {case:?}");
        } else {
            assert_eq!(merge_down, None, "MergeDown allowed {case:?}");
        }
        let merge_vis = s.merge_refusal(layer_core::MergeKind::Visible);
        if case == LockCase::PixelsSelf {
            assert_eq!(merge_vis.as_deref(), Some("The pixels of Ink are locked"), "MergeVisible {case:?}");
        } else if case.blocks_edit() {
            assert_eq!(merge_vis.as_deref(), Some("Unlock the layers to merge first"), "MergeVisible edit {case:?}");
        } else {
            assert_eq!(merge_vis, None, "MergeVisible allowed {case:?}");
        }
        assert_eq!(s.merge_refusal(layer_core::MergeKind::Stamp), None, "StampVisible always allowed {case:?}");

        let convert_reason = s.conversion_refusal(CommandId::ConvertToObject);
        assert_eq!(convert_reason.as_deref(), case.pixels_notice("Ink").as_deref(), "ConvertToObject {case:?}");

        assert_eq!(s.engine.document().validate_duplicate_layers(&[ink]).is_ok(), case != LockCase::EditFolder, "Duplicate {case:?}");

        let can_reorder = s.command(CommandId::LowerLayer).enabled || s.command(CommandId::RaiseLayer).enabled;
        assert_eq!(can_reorder, !case.blocks_edit(), "Reorder stack {case:?}");

        layer(&mut s, LayerAction::Select { id: occurrence_token(clipped), mask: false });
        s.dismiss_notice();
        invoke(&mut s, CommandId::Pen);
        let clip_rev = s.engine.document().revision;
        stroke(&mut s, 80);
        if case == LockCase::EditFolder {
            assert_eq!(s.engine.document().revision, clip_rev, "Clipped blocked by edit-locked folder");
        } else {
            assert_ne!(s.engine.document().revision, clip_rev, "Clipped paint allowed {case:?}");
            invoke(&mut s, CommandId::Undo);
        }

        layer(&mut s, LayerAction::Select { id: occurrence_token(ink), mask: false });
        assert_eq!(
            s.dispatch(UiAction::SetLayerOpacity { id: Some(occurrence_token(ink)), opacity: 0.5 }).is_ok(),
            !case.blocks_edit(),
            "Opacity {case:?}"
        );
        assert_eq!(
            s.dispatch(UiAction::Layer { action: LayerAction::Blend { id: occurrence_token(ink), value: layer_core::LayerBlend::Multiply.code() } }).is_ok(),
            !case.blocks_edit(),
            "Blend {case:?}"
        );
        assert_eq!(
            s.dispatch(UiAction::Layer { action: LayerAction::Rename { id: occurrence_token(ink), name: "Ink2".into() } }).is_ok(),
            !case.blocks_edit(),
            "Rename {case:?}"
        );
        assert!(s.dispatch(UiAction::Layer { action: LayerAction::Visibility { id: occurrence_token(ink), value: false } }).is_ok(), "Visibility {case:?}");
        layer(&mut s, LayerAction::Visibility { id: occurrence_token(ink), value: true });
        assert_eq!(
            s.dispatch(UiAction::Layer { action: LayerAction::Clip { id: occurrence_token(ink), value: true } }).is_ok(),
            !case.blocks_edit(),
            "Clipping {case:?}"
        );
        if !case.blocks_edit() {
            layer(&mut s, LayerAction::Clip { id: occurrence_token(ink), value: false });
        }

        let (mut sm, m_folder, m_ink, _, _) = lock_paint_doc();
        layer(&mut sm, LayerAction::AddMask { id: occurrence_token(m_ink), replace: false });
        layer(&mut sm, LayerAction::Select { id: occurrence_token(m_ink), mask: true });
        apply_lock_case(&mut sm, m_folder, m_ink, case);
        let mask_rev = sm.engine.document().revision;
        invoke(&mut sm, CommandId::Pen);
        stroke(&mut sm, 90);
        assert_eq!(sm.engine.document().revision != mask_rev, !case.blocks_edit(), "Paint on mask {case:?}");

        sm.dismiss_notice();
        invoke(&mut sm, CommandId::Move);
        let linked_rev = sm.engine.document().revision;
        drag_doc(&mut sm, [60., 60.], [80., 60.], 95);
        if let Some(expected) = case.position_notice("Ink", "Folder") {
            assert_eq!(notice_text(&sm), Some(expected.as_str()), "Move linked mask {case:?}");
            assert_eq!(sm.engine.document().revision, linked_rev, "Move linked mask unchanged {case:?}");
        } else {
            assert_ne!(sm.engine.document().revision, linked_rev, "Move linked mask allowed {case:?}");
        }

        if !case.blocks_edit() {
            layer(&mut sm, LayerAction::LinkMask { id: occurrence_token(m_ink), value: false });
            sm.dismiss_notice();
            let unlinked_rev = sm.engine.document().revision;
            drag_doc(&mut sm, [60., 60.], [80., 60.], 100);
            assert_eq!(notice_text(&sm), None, "Move unlinked mask allowed {case:?}");
            assert_ne!(sm.engine.document().revision, unlinked_rev, "Move unlinked mask shifted {case:?}");

            layer(&mut sm, LayerAction::Select { id: occurrence_token(m_ink), mask: false });
            let fx = sm.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "invert".into() } });
            assert!(fx.is_ok(), "Attach effect on top allowed {case:?}");
            invoke(&mut sm, CommandId::Undo);

            let apply_mask = sm.command(CommandId::ApplyLayerMask).enabled;
            assert_eq!(apply_mask, !case.blocks_pixels(), "ApplyMask (rasterize mask) {case:?}");
        }

        let (mut sd, d_folder, d_ink, _, _) = lock_paint_doc();
        apply_lock_case(&mut sd, d_folder, d_ink, case);
        assert_eq!(
            sd.dispatch(UiAction::Layer { action: LayerAction::Delete { id: occurrence_token(d_ink) } }).is_ok(),
            !case.blocks_edit(),
            "Delete {case:?}"
        );
    }
}

#[test]
fn folder_image_vector_locks_and_canvas_drag_never_pick_layer_underneath() {
    let (mut s, folder, ink, clipped, below) = lock_paint_doc();
    let sibling = find_layer_by_name(s.engine.document(), "Sibling");
    layer(&mut s, LayerAction::PositionLock { id: occurrence_token(ink), value: true });
    layer(&mut s, LayerAction::Select { id: occurrence_token(folder), mask: false });
    s.dismiss_notice();
    let before_rev = s.engine.document().revision;
    invoke(&mut s, CommandId::Move);
    drag_doc(&mut s, [60., 60.], [90., 60.], 10);
    assert_eq!(notice_text(&s), Some("The position of Ink is locked"));
    assert_eq!(s.engine.document().revision, before_rev);
    assert_eq!(s.command_disabled_reason(CommandId::AlignLeft).as_deref(), Some("The position of Ink is locked"));

    s.set_selected_layers([below, ink].into()).unwrap();
    s.dismiss_notice();
    let before_rev = s.engine.document().revision;
    let before_notice = s.last_notice_id();
    drag_doc(&mut s, [60., 60.], [90., 60.], 15);
    assert_eq!(notice_text(&s), Some("The position of Ink is locked"));
    assert_eq!(s.last_notice_id(), before_notice + 1);
    assert_eq!(s.engine.document().revision, before_rev);
    assert_eq!(s.engine.document().scene().occurrence(below).unwrap().offset, [0, 0]);

    layer(&mut s, LayerAction::PositionLock { id: occurrence_token(ink), value: false });
    layer(&mut s, LayerAction::PixelsLock { id: occurrence_token(ink), value: true });
    layer(&mut s, LayerAction::Select { id: occurrence_token(clipped), mask: false });
    assert_eq!(s.merge_refusal(layer_core::MergeKind::Down).as_deref(), Some("The pixels of Ink are locked"));
    s.set_selected_layers([sibling, ink].into()).unwrap();
    select(&mut s, rectangle([20., 20., 80., 80.]));
    let before_rev = s.engine.document().revision;
    let before_requests = s.state.requests.len();
    assert_eq!(s.dispatch(UiAction::Invoke { command: CommandId::Cut }).unwrap_err(), "The pixels of Ink are locked");
    assert_eq!(s.engine.document().revision, before_rev);
    assert_eq!(s.state.requests.len(), before_requests);

    let image = |r: u8, size: u32| {
        let mut obj = layer_core::ImageObject::new(layer_core::Image::new(
            layer_core::color::source::rgba8_source([size, size], move |_, _| [r, 40, 40, 255]),
        ));
        obj.affine = layer_core::Affine64([1., 0., 0., 1., 20., 20.]);
        obj
    };
    let click_doc = |s: &mut UiSession<Recorder>, pt: [f32; 2], seq: u64| {
        pen_at(s, seq, PenPhase::Down, pt);
        pen_at(s, seq + 1, PenPhase::Up, pt);
        s.frame((seq + 2) * 100, (seq + 2) * 100).unwrap();
    };
    for case in [LockCase::None, LockCase::EditSelf, LockCase::EditFolder, LockCase::PositionSelf, LockCase::PositionFolder] {
        let mut doc = Document::new(
            layer_core::authored::PortableId::random(),
            200,
            200,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        let (below_img, e1) = doc.create_object_layer_edit("PhotoBelow", image(20, 50), None, 0).unwrap();
        doc.apply(e1).unwrap();
        let (top_img, e2) = doc.create_object_layer_edit("PhotoTop", image(200, 80), None, 0).unwrap();
        doc.apply(e2).unwrap();
        let ge = doc.group_layers_edit(&[top_img], layer_core::LayerBlend::Normal, "ImgFolder").unwrap();
        doc.apply(ge).unwrap();
        let folder = find_layer_by_name(&doc, "ImgFolder");
        let sel = doc.select_occurrence_edit(top_img).unwrap();
        doc.apply(sel).unwrap();
        let mut s = launched(UiSession::new(Recorder { tiled_sources: true, ..Default::default() }, doc, [1600, 1000], Platform::Gtk).unwrap());
        apply_lock_case(&mut s, folder, top_img, case);
        invoke(&mut s, CommandId::Move);

        let before_rev = s.engine.document().revision;
        let before_notice = s.last_notice_id();
        let below_affine_before = s.engine.document().scene().object(s.engine.document().scene().object_handle(below_img).unwrap()).unwrap().affine;
        let top_affine_before = s.engine.document().scene().object(s.engine.document().scene().object_handle(top_img).unwrap()).unwrap().affine;
        drag_doc(&mut s, [40., 40.], [70., 40.], 20);
        if let Some(expected) = case.position_notice("PhotoTop", "ImgFolder") {
            assert_eq!(notice_text(&s), Some(expected.as_str()), "Image drag {case:?}");
            assert_eq!(s.last_notice_id(), before_notice + 1, "Image drag one notice {case:?}");
            assert_eq!(s.engine.document().revision, before_rev, "Image drag no undo {case:?}");
            assert_eq!(s.engine.document().working.occurrence, Some(top_img), "Refused drag never picks layer underneath {case:?}");
            assert_eq!(s.engine.document().scene().object(s.engine.document().scene().object_handle(top_img).unwrap()).unwrap().affine, top_affine_before);
            assert_eq!(s.engine.document().scene().object(s.engine.document().scene().object_handle(below_img).unwrap()).unwrap().affine, below_affine_before);
            assert!(!s.command(CommandId::TransformFlipHorizontal).enabled, "Image flip disabled {case:?}");
            assert_eq!(s.command_disabled_reason(CommandId::TransformFlipHorizontal).as_deref(), Some(expected.as_str()));
            assert!(!s.command(CommandId::ScaleRotate).enabled, "Image transform disabled {case:?}");
        } else {
            assert_eq!(notice_text(&s), None, "Image drag allowed {case:?}");
            assert_ne!(s.engine.document().revision, before_rev, "Image moved {case:?}");
            assert!(s.command(CommandId::TransformFlipHorizontal).enabled);
        }

        if case.blocks_edit() {
            let mut working = s.engine.document().working.clone();
            working.occurrence = None;
            working.layer_selection.clear();
            s.layer_edit(layer_core::Edit::Working(working)).unwrap();
            s.dismiss_notice();
            let only_top_surface = on_surface(&s, Point { x: 85., y: 85. });
            assert!(!s.object_touch_target([only_top_surface.x, only_top_surface.y]), "Lock editing image is click-through in hit snapshot {case:?}");
            click_doc(&mut s, [40., 40.], 25);
            assert_eq!(notice_text(&s), None, "Click through Lock editing image raises no notice {case:?}");
            assert_eq!(s.engine.document().working.occurrence, Some(below_img), "Click through Lock editing picks image underneath {case:?}");
            click_doc(&mut s, [85., 85.], 28);
            assert_eq!(notice_text(&s), None, "Click on Lock editing over empty raises no notice {case:?}");
            assert_eq!(s.engine.document().working.occurrence, None, "Click on Lock editing with nothing underneath clears selection {case:?}");
        } else if case.blocks_position() {
            let expected = case.position_notice("PhotoTop", "ImgFolder").unwrap();
            s.dismiss_notice();
            let before_cp = s.engine.checkpoint();
            let before_notice = s.last_notice_id();
            drag_doc(&mut s, [100., 100.], [130., 130.], 22);
            assert_eq!(notice_text(&s), Some(expected.as_str()), "Scale handle drag refused {case:?}");
            assert_eq!(s.last_notice_id(), before_notice + 1, "Scale handle one notice {case:?}");
            assert_eq!(s.engine.checkpoint(), before_cp, "Scale handle no undo {case:?}");

            s.dismiss_notice();
            let rotate_y = 20. - s.ruler_reach() * 2.5;
            let before_cp = s.engine.checkpoint();
            let before_notice = s.last_notice_id();
            drag_doc(&mut s, [60., rotate_y], [95., rotate_y + 10.], 23);
            assert_eq!(notice_text(&s), Some(expected.as_str()), "Rotate handle drag refused {case:?}");
            assert_eq!(s.last_notice_id(), before_notice + 1, "Rotate handle one notice {case:?}");
            assert_eq!(s.engine.checkpoint(), before_cp, "Rotate handle no undo {case:?}");

            let mut working = s.engine.document().working.clone();
            working.occurrence = None;
            working.layer_selection.clear();
            s.layer_edit(layer_core::Edit::Working(working)).unwrap();
            s.dismiss_notice();
            let only_top_surface = on_surface(&s, Point { x: 85., y: 85. });
            assert!(s.object_touch_target([only_top_surface.x, only_top_surface.y]), "Pinned image remains selectable in hit snapshot {case:?}");

            let before_cp = s.engine.checkpoint();
            let before_artwork = s.engine.document().artwork.clone();
            let before_notice = s.last_notice_id();
            drag_doc(&mut s, [40., 40.], [70., 40.], 25);
            assert_eq!(notice_text(&s), Some(expected.as_str()), "Unselected drag on pinned image refuses {case:?}");
            assert_eq!(s.last_notice_id(), before_notice + 1, "Unselected drag one notice {case:?}");
            assert_eq!(s.engine.document().working.occurrence, None, "Never picked PhotoBelow underneath {case:?}");
            assert_eq!(s.engine.checkpoint(), before_cp, "Unselected drag no undo {case:?}");
            assert_eq!(s.engine.document().artwork, before_artwork, "Unselected drag no artwork change {case:?}");
            assert_eq!(s.engine.document().scene().object(s.engine.document().scene().object_handle(below_img).unwrap()).unwrap().affine, below_affine_before);

            s.dismiss_notice();
            click_doc(&mut s, [40., 40.], 30);
            assert_eq!(notice_text(&s), None, "Plain click on pinned image raises no notice {case:?}");
            assert_eq!(s.engine.document().working.occurrence, Some(top_img), "Plain click selects pinned image {case:?}");

            s.interaction.modifiers.shift = true;
            click_doc(&mut s, [40., 40.], 33);
            assert_eq!(notice_text(&s), None, "Shift+click removes pinned image without notice {case:?}");
            assert!(s.engine.document().selected_objects().is_empty());
            click_doc(&mut s, [40., 40.], 36);
            s.interaction.modifiers.shift = false;
            assert_eq!(notice_text(&s), None, "Shift+click adds pinned image without notice {case:?}");
            assert_eq!(s.engine.document().working.occurrence, Some(top_img));
        }
    }

    for case in [LockCase::None, LockCase::EditSelf, LockCase::EditFolder, LockCase::PositionSelf, LockCase::PositionFolder] {
        let (mut s, vec_layer) = align_vector_session(
            [200, 200],
            vec![align_rect_path(1, 30., 30., 90., 90., 4.)],
        );
        let ge = s.engine.document().group_layers_edit(&[vec_layer], layer_core::LayerBlend::Normal, "VecFolder").unwrap();
        s.layer_edit(ge).unwrap();
        let vfolder = find_layer_by_name(s.engine.document(), "VecFolder");
        layer(&mut s, LayerAction::Select { id: occurrence_token(vec_layer), mask: false });
        s.select_vector_items(vec_layer, [layer_core::authored::vector::ItemId(1)].into()).unwrap();
        apply_lock_case(&mut s, vfolder, vec_layer, case);
        invoke(&mut s, CommandId::Move);

        let before_rev = s.engine.document().revision;
        let before_notice = s.last_notice_id();
        drag_doc(&mut s, [45., 45.], [80., 45.], 30);
        if let Some(expected) = case.position_notice("Shapes", "VecFolder") {
            assert_eq!(notice_text(&s), Some(expected.as_str()), "Vector drag {case:?}");
            assert_eq!(s.last_notice_id(), before_notice + 1, "Vector drag one notice {case:?}");
            assert_eq!(s.engine.document().revision, before_rev, "Vector drag no undo {case:?}");
            assert_eq!(s.command_disabled_reason(CommandId::TransformFlipHorizontal).as_deref(), Some(expected.as_str()));
            assert_eq!(s.command_disabled_reason(CommandId::AlignLeft).as_deref(), Some(expected.as_str()));
            assert_eq!(s.command_disabled_reason(CommandId::ScaleRotate).as_deref(), Some(expected.as_str()));
        } else {
            assert_eq!(notice_text(&s), None, "Vector drag allowed {case:?}");
            assert_ne!(s.engine.document().revision, before_rev, "Vector shape moved {case:?}");
            invoke(&mut s, CommandId::Undo);
        }

        s.dismiss_notice();
        let before_rev = s.engine.document().revision;
        arrow_nudge(&mut s, "ArrowRight");
        if let Some(expected) = case.position_notice("Shapes", "VecFolder") {
            if !case.blocks_edit() {
                assert_eq!(notice_text(&s), Some(expected.as_str()), "Vector nudge {case:?}");
            }
            assert_eq!(s.engine.document().revision, before_rev, "Vector nudge no undo {case:?}");
        } else {
            assert_ne!(s.engine.document().revision, before_rev, "Vector nudge moved {case:?}");
            invoke(&mut s, CommandId::Undo);
        }

        if matches!(case, LockCase::PositionSelf | LockCase::PositionFolder) {
            s.dismiss_notice();
            let before_count = s.engine.document().scene().vector_layer(vec_layer).unwrap().paths().count();
            invoke(&mut s, CommandId::Figure);
            drag_doc(&mut s, [110., 110.], [160., 160.], 40);
            assert_eq!(notice_text(&s), None, "Drawing new shape allowed under position lock {case:?}");
            assert_eq!(s.engine.document().scene().vector_layer(vec_layer).unwrap().paths().count(), before_count + 1);

            let before_rev = s.engine.document().revision;
            s.object_tool(LayerCanvasTool::EditPoints).unwrap();
            let anchor = [30., 30.];
            drag_doc(&mut s, anchor, [36., 36.], 45);
            assert_eq!(notice_text(&s), None, "Editing points allowed under position lock {case:?}");
            assert_ne!(s.engine.document().revision, before_rev, "Point edited under position lock {case:?}");
        }
    }
}

#[test]
fn lock_independence_bulk_menu_commands_shortcuts_and_rules_6_and_7() {
    let (mut s, folder, ink, clipped, _below) = lock_paint_doc();
    layer(&mut s, LayerAction::AlphaLock { id: occurrence_token(ink), value: true });
    layer(&mut s, LayerAction::PositionLock { id: occurrence_token(ink), value: true });
    layer(&mut s, LayerAction::PixelsLock { id: occurrence_token(ink), value: true });
    layer(&mut s, LayerAction::Lock { id: occurrence_token(ink), value: true });
    layer(&mut s, LayerAction::Lock { id: occurrence_token(ink), value: false });
    let o = s.engine.document().scene().occurrence(ink).unwrap();
    assert!((!o.locked, o.position_locked, o.pixels_locked, o.alpha_locked) == (true, true, true, true));

    let settings_labels = |menu: &ContextMenu| -> Vec<String> {
        menu.sections.iter().flatten()
            .find(|i| i.label == "Layer Settings")
            .unwrap()
            .sections.iter().flatten().map(|i| i.label.to_string()).collect()
    };
    let menu = s.layer_menu(occurrence_token(ink), false).unwrap();
    let labels = settings_labels(&menu);
    let alpha_pos = labels.iter().position(|l| l == "Alpha lock").unwrap();
    assert_eq!(&labels[alpha_pos..alpha_pos + 4], ["Alpha lock", "Lock position", "Lock pixels", "Lock editing"]);
    let group_menu = s.layer_menu(occurrence_token(folder), false).unwrap();
    let group_labels = settings_labels(&group_menu);
    assert!(group_labels.iter().any(|l| l == "Lock position"));
    assert!(!group_labels.iter().any(|l| l == "Lock pixels"));

    let catalog = s.command_catalog();
    assert!(catalog.iter().any(|c| c.label == "Lock position"));
    assert!(catalog.iter().any(|c| c.label == "Lock pixels"));
    let defs = crate::shortcuts::definitions(Platform::Gtk);
    assert!(defs.iter().any(|(d, _)| d.id == "layer.position_lock"));
    assert!(defs.iter().any(|(d, _)| d.id == "layer.pixels_lock"));
    assert!(s.state.settings.keys("layer.position_lock").is_empty());
    assert!(s.state.settings.keys("layer.pixels_lock").is_empty());

    let row_ink = s.state.layers.iter().find(|r| r.id == occurrence_token(ink)).unwrap();
    assert!((row_ink.position_locked, row_ink.pixels_locked, row_ink.alpha_locked, row_ink.locked) == (true, true, true, false));
    layer(&mut s, LayerAction::PositionLock { id: occurrence_token(folder), value: true });
    let row_clip = s.state.layers.iter().find(|r| r.id == occurrence_token(clipped)).unwrap();
    assert!(row_clip.position_locked && !row_clip.locked);

    s.set_selected_layers([folder, ink, clipped].into()).unwrap();
    let before_rev = s.engine.document().revision;
    layer(&mut s, LayerAction::PixelsLock { id: occurrence_token(ink), value: false });
    assert_eq!(s.engine.document().revision, before_rev + 1);
    assert!(!s.engine.document().scene().occurrence(ink).unwrap().pixels_locked);
    assert!(!s.engine.document().scene().occurrence(clipped).unwrap().pixels_locked);
    assert!(!s.engine.document().scene().occurrence(folder).unwrap().pixels_locked);
    invoke(&mut s, CommandId::Undo);
    assert!(s.engine.document().scene().occurrence(ink).unwrap().pixels_locked);

    s.set_selected_layers([ink].into()).unwrap();
    assert!(s.command(CommandId::FlipImageHorizontal).enabled);
    assert!(s.command(CommandId::RotateImageLeft).enabled);
    assert!(s.command(CommandId::CanvasSize).enabled);
    assert!(s.command(CommandId::ImageSize).enabled);
    assert!(s.command(CommandId::Crop).enabled);
    let before_flip = s.engine.checkpoint();
    invoke(&mut s, CommandId::FlipImageHorizontal);
    s.frame(20, 20).unwrap();
    let flipped = s.engine.checkpoint();
    assert_ne!(flipped, before_flip);
    invoke(&mut s, CommandId::Undo);
    s.frame(30, 30).unwrap();
    assert_eq!(s.engine.checkpoint(), before_flip);
    invoke(&mut s, CommandId::Redo);
    s.frame(40, 40).unwrap();
    assert_eq!(s.engine.checkpoint(), flipped);

    let (mut sw, _, wink, _, _) = lock_paint_doc();
    sw.select_brush(DefaultBrushPreset::WatercolorWash as u32).unwrap();
    stroke(&mut sw, 1);
    assert!(sw.engine.is_wet());
    layer(&mut sw, LayerAction::PixelsLock { id: occurrence_token(wink), value: true });
    assert!(sw.engine.is_wet());
    sw.dismiss_notice();
    let wet_rev = sw.engine.document().revision;
    stroke(&mut sw, 10);
    assert_eq!(notice_text(&sw), Some("The pixels of Ink are locked"));
    assert_eq!(sw.engine.document().revision, wet_rev);
}
