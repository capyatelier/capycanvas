use layer_core::{
    Attachment, EffectValue, Point, Selection,
    authored::{RecordChange, SourceTarget},
    color::{RgbColor, RgbSpace, SampleDepth},
};

fn sketch_session() -> UiSession<Recorder> {
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(WorkspaceState {
            layout: WorkspacePreset::Painter.layout(Platform::Gtk),
            ..WorkspaceState::default()
        }),
    })
    .unwrap();
    s.set_viewport([1280., 800.], [1280, 800]).unwrap();
    s.frame(1, 1).unwrap();
    s
}

fn try_filter(s: &mut UiSession<Recorder>, id: &str) -> UiChange {
    s.dispatch(UiAction::Effect {
        action: EffectAction::TryFilter { effect: id.into() },
    })
    .unwrap()
}

fn trial_serial(s: &UiSession<Recorder>) -> u64 {
    s.filter_trial.as_ref().expect("active filter trial").serial
}

fn trial_layer(s: &UiSession<Recorder>) -> u64 {
    occurrence_token(s.filter_trial.as_ref().expect("active filter trial").plan.occurrence)
}

fn set_trial_scope(s: &mut UiSession<Recorder>, scope: FilterScope) -> Result<UiChange, String> {
    let serial = trial_serial(s);
    s.dispatch(UiAction::Effect {
        action: EffectAction::TrialScope { serial, scope },
    })
}

fn set_trial_value(
    s: &mut UiSession<Recorder>,
    key: &str,
    value: EffectValue,
) -> Result<UiChange, String> {
    let layer = trial_layer(s);
    s.dispatch(UiAction::Effect {
        action: EffectAction::Set {
            layer,
            key: key.into(),
            value,
        },
    })
}

fn apply_trial(s: &mut UiSession<Recorder>, serial: u64) -> Result<UiChange, String> {
    s.dispatch(UiAction::Effect {
        action: EffectAction::ApplyTrial { serial },
    })
}

fn rect_selection(bounds: [f32; 4], inverted: bool) -> Selection {
    let [x0, y0, x1, y1] = bounds;
    let mut selection = Selection::polygon(vec![
        Point { x: x0, y: y0 },
        Point { x: x1, y: y0 },
        Point { x: x1, y: y1 },
        Point { x: x0, y: y1 },
    ])
    .unwrap();
    selection.inverted = inverted;
    selection
}

#[test]
fn a_saved_drawing_stays_saved_while_its_picture_settles_the_view_moves_or_a_filter_is_cancelled() {
    let doc = sketch_session().engine.document().clone();
    let mut s = UiSession::from_project(Recorder::default(), doc, crate::BeginSource::Bound { place: crate::Place::Outside(DocumentLocation { uri: "file:///saved.capy".into(), name: "saved.capy".into() }), fingerprint: crate::DestinationFingerprint::read(&b"saved"[..]).unwrap() }, [256, 256], Platform::Gtk).unwrap();
    let stays_saved = |s: &mut UiSession<Recorder>, step: &str| {
        s.renderer_mut().settling = true;
        s.refresh_file_state();
        assert!(s.engine.raster_backing_pending() && !s.state.document_file.modified, "{step}");
        s.renderer_mut().settling = false;
        s.frame(2, 2).unwrap();
    };
    stays_saved(&mut s, "opened");
    for command in [CommandId::ZoomIn, CommandId::RotateRight, CommandId::FlipHorizontal, CommandId::FitCanvas] {
        s.dispatch(UiAction::Invoke { command }).unwrap();
        stays_saved(&mut s, &format!("{command:?}"));
    }
    try_filter(&mut s, "gaussian_blur");
    assert!(s.has_filter_trial());
    stays_saved(&mut s, "a filter is tried");
    s.discard_trial();
    assert!(!s.has_filter_trial());
    stays_saved(&mut s, "the filter is cancelled");
}

fn install_selection(s: &mut UiSession<Recorder>, selection: Selection) {
    let mut working = s.engine.document().working.clone();
    working.selection = Some(selection);
    s.layer_edit(layer_core::Edit::Working(working)).unwrap();
    s.refresh_document();
}

#[test]
fn m41_planner_scopes_generators_groups_locks_and_paper() {
    let mut s = sketch_session();
    let paint = s.engine.document().working.occurrence.unwrap();
    let paper = s.engine.document().bottom_paper().unwrap();

    try_filter(&mut s, "gaussian_blur");
    let trial = s.filter_trial.as_ref().unwrap();
    assert_eq!(trial.plan.scope, Some(FilterScope::Layer));
    assert!(trial.plan.availability.layer_enabled());
    assert!(trial.plan.availability.whole_enabled());
    assert_eq!(
        trial.candidate.scene().effect_owner(trial.plan.occurrence),
        Some(paint),
    );
    let default_blur = layer_core::EffectInstance::new(
        s.effect_catalog.get("gaussian_blur").unwrap().program(),
    );
    assert_eq!(trial.draft().values, default_blur.values);

    set_trial_scope(&mut s, FilterScope::WholeImage).unwrap();
    let trial = s.filter_trial.as_ref().unwrap();
    assert_eq!(trial.plan.scope, Some(FilterScope::WholeImage));
    assert_eq!(trial.candidate.scene().parent(trial.plan.occurrence), None);
    assert_eq!(
        trial.candidate.scene().children(None).first().copied(),
        Some(trial.plan.occurrence),
    );
    assert_eq!(
        trial.candidate.scene().attachment_target(trial.plan.occurrence),
        None,
    );

    set_trial_scope(&mut s, FilterScope::Layer).unwrap();
    let serial = trial_serial(&s);
    apply_trial(&mut s, serial).unwrap();
    let first_blur = s.engine.document().working.occurrence.unwrap();
    assert_eq!(s.engine.document().scene().effect_owner(first_blur), Some(paint));

    layer(&mut s, LayerAction::Select { id: occurrence_token(paint), mask: false });
    try_filter(&mut s, "unsharp_mask");
    let trial = s.filter_trial.as_ref().unwrap();
    assert_eq!(trial.plan.scope, Some(FilterScope::Layer));
    let attached = trial.candidate.scene().attached_effects(paint);
    assert_eq!(attached.len(), 2);
    assert_eq!(attached[1], trial.plan.occurrence);
    let _ = s.discard_trial();

    s.dispatch(UiAction::Color {
        action: ColorAction::Definition {
            color: RgbColor::new(RgbSpace::Srgb, [0.25, 0.5, 0.75, 1.0]).unwrap(),
        },
    })
    .unwrap();
    try_filter(&mut s, "solid_color");
    let trial = s.filter_trial.as_ref().unwrap();
    assert_eq!(trial.plan.scope, Some(FilterScope::Layer));
    assert_eq!(
        trial.candidate.scene().clipping_base(trial.plan.occurrence),
        Some(paint),
    );
    assert_eq!(
        trial.candidate.scene().effect_owner(first_blur),
        Some(paint),
    );
    let expected_color = s.state.colors.definition();
    assert!(trial
        .draft()
        .values
        .iter()
        .any(|v| *v == EffectValue::Color(expected_color)));
    let _ = s.discard_trial();

    layer(&mut s, LayerAction::New { group: false, clipped: true });
    let clipped_layer = s.engine.document().working.occurrence.unwrap();
    assert_eq!(
        s.engine.document().scene().occurrence(clipped_layer).unwrap().attachment,
        Attachment::Clip,
    );
    try_filter(&mut s, "solid_color");
    let trial = s.filter_trial.as_ref().unwrap();
    assert_eq!(trial.plan.scope, Some(FilterScope::WholeImage));
    assert!(!trial.plan.availability.layer_enabled());
    assert!(trial.plan.availability.layer_reason.is_some());
    assert!(set_trial_scope(&mut s, FilterScope::Layer).is_err());
    let _ = s.discard_trial();

    layer(&mut s, LayerAction::New { group: true, clipped: false });
    let group = s.engine.document().working.occurrence.unwrap();
    assert!(s.engine.document().scene().eligible_target(group));
    try_filter(&mut s, "gaussian_blur");
    let trial = s.filter_trial.as_ref().unwrap();
    assert_eq!(trial.plan.scope, Some(FilterScope::WholeImage));
    assert!(!trial.plan.availability.layer_enabled());
    assert!(trial.plan.availability.layer_reason.is_some());
    let _ = s.discard_trial();

    layer(&mut s, LayerAction::TogglePassThrough { id: occurrence_token(group) });
    assert!(!s.engine.document().scene().eligible_target(group));
    try_filter(&mut s, "gaussian_blur");
    let trial = s.filter_trial.as_ref().unwrap();
    assert_eq!(trial.plan.scope, Some(FilterScope::WholeImage));
    assert!(!trial.plan.availability.layer_enabled());
    assert!(trial.plan.availability.layer_reason.is_some());
    let _ = s.discard_trial();

    layer(&mut s, LayerAction::Select { id: occurrence_token(paint), mask: false });
    layer(&mut s, LayerAction::Lock { id: occurrence_token(paint), value: true });
    try_filter(&mut s, "gaussian_blur");
    let trial = s.filter_trial.as_ref().unwrap();
    assert_eq!(trial.plan.scope, Some(FilterScope::WholeImage));
    assert!(!trial.plan.availability.layer_enabled());
    let _ = s.discard_trial();
    layer(&mut s, LayerAction::Lock { id: occurrence_token(paint), value: false });

    install_selection(&mut s, rect_selection([10., 10., 80., 80.], false));
    try_filter(&mut s, "paper");
    let trial = s.filter_trial.as_ref().unwrap();
    assert_eq!(trial.edited, Some(paper));
    assert_eq!(trial.plan.scope, None);
    assert!(trial.plan.availability.fixed);
    assert!(trial.plan.operations.is_empty());
    assert!(s.engine.backend().fill_preview.is_none());
    let before_spatial = trial.draft().spatial;
    set_trial_value(&mut s, "scale", EffectValue::Number(2.0)).unwrap();
    let scaled_spatial = s.filter_trial.as_ref().unwrap().draft().spatial;
    assert_ne!(scaled_spatial, before_spatial);
    let serial = trial_serial(&s);
    apply_trial(&mut s, serial).unwrap();
    assert_eq!(s.engine.document().bottom_paper(), Some(paper));
    assert_eq!(
        s.engine.document().scene().effect_application(paper).unwrap().spatial,
        scaled_spatial,
    );

    let mut float_doc = layer_core::Document::new(
        layer_core::PortableId::random(),
        128,
        128,
        layer_core::DocumentNames {
            paint: "Layer 1".into(),
            paper: "Paper".into(),
        },
    );
    float_doc.artwork.compositions.get_mut(float_doc.artwork.root).unwrap().color.depth =
        SampleDepth::F16;
    let mut float_session = launched(
        UiSession::new(
            Recorder { color: float_doc.composition().color, ..Default::default() },
            float_doc,
            [1280, 800],
            Platform::Gtk,
        )
        .unwrap(),
    );
    float_session
        .dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(WorkspaceState {
                layout: WorkspacePreset::Painter.layout(Platform::Gtk),
                ..WorkspaceState::default()
            }),
        })
        .unwrap();
    try_filter(&mut float_session, "curves");
    let domain_idx = float_session
        .filter_trial
        .as_ref()
        .unwrap()
        .draft()
        .program
        .parameters
        .iter()
        .position(|p| p.key.as_ref() == "domain")
        .unwrap();
    assert_eq!(
        float_session.filter_trial.as_ref().unwrap().draft().values[domain_idx],
        EffectValue::Choice(1),
    );

    let mut paint_workspace = session(Platform::Gtk);
    paint_workspace
        .dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(WorkspaceState {
                layout: WorkspacePreset::Illustrator.layout(Platform::Gtk),
                ..WorkspaceState::default()
            }),
        })
        .unwrap();
    paint_workspace
        .dispatch(UiAction::Effect {
            action: EffectAction::TryFilter { effect: "gaussian_blur".into() },
        })
        .unwrap();
    assert!(paint_workspace.has_filter_trial());
    let _ = paint_workspace.discard_trial();
    insert_effect(&mut paint_workspace, "gaussian_blur");
    assert!(!paint_workspace.has_filter_trial());
    assert!(paint_workspace
        .engine
        .document()
        .scene()
        .effect(paint_workspace.engine.document().working.occurrence.unwrap())
        .is_some());
}

#[test]
fn m41_reopened_row_identity_moves_and_intentional_taps() {
    let mut s = sketch_session();
    let paint = s.engine.document().working.occurrence.unwrap();

    try_filter(&mut s, "gaussian_blur");
    set_trial_value(&mut s, "sigma", EffectValue::Number(4.0)).unwrap();
    let serial = trial_serial(&s);
    apply_trial(&mut s, serial).unwrap();
    let blur = s.engine.document().working.occurrence.unwrap();
    let blur_id = occurrence_token(blur);

    layer(&mut s, LayerAction::Rename { id: blur_id, name: "Soft glow".into() });
    s.dispatch(UiAction::Effect {
        action: EffectAction::LayerOpacity { layer: blur_id, opacity: 0.65 },
    })
    .unwrap();
    layer(&mut s, LayerAction::AddMask { id: blur_id, replace: false });

    let blur_row = s.state.layers.iter().find(|r| r.id == blur_id).unwrap().clone();
    assert_eq!(
        LayerRowControl::Content.action(&blur_row),
        Some(UiAction::Layer { action: LayerAction::SelectContent { id: blur_id } }),
    );

    layer(&mut s, LayerAction::Select { id: blur_id, mask: false });
    assert!(!s.has_filter_trial());
    layer(&mut s, LayerAction::Select { id: blur_id, mask: true });
    assert!(!s.has_filter_trial());
    layer(&mut s, LayerAction::SelectRow { id: blur_id, extend: false, toggle: true });
    assert!(!s.has_filter_trial());
    layer(&mut s, LayerAction::SelectRow { id: blur_id, extend: true, toggle: false });
    assert!(!s.has_filter_trial());

    layer(&mut s, LayerAction::Select { id: occurrence_token(paint), mask: false });
    layer(&mut s, LayerAction::SelectRow { id: blur_id, extend: false, toggle: false });
    assert!(s.has_filter_trial());
    assert_eq!(s.filter_trial.as_ref().unwrap().edited, Some(blur));
    assert_eq!(s.filter_trial.as_ref().unwrap().plan.scope, Some(FilterScope::Layer));
    assert_eq!(s.engine.document().working.occurrence, Some(blur));

    layer(&mut s, LayerAction::SelectRow { id: occurrence_token(paint), extend: false, toggle: false });
    assert!(!s.has_filter_trial());
    assert_eq!(s.engine.document().working.occurrence, Some(paint));

    layer(&mut s, LayerAction::SelectContent { id: blur_id });
    assert!(s.has_filter_trial());
    assert_eq!(s.filter_trial.as_ref().unwrap().edited, Some(blur));
    assert_eq!(s.engine.document().working.occurrence, Some(blur));
    let rev_after_select = s.engine.document().revision;

    assert_eq!(s.engine.document().scene().children(None).first().copied(), Some(blur));
    set_trial_scope(&mut s, FilterScope::WholeImage).unwrap();
    let cand = &s.filter_trial.as_ref().unwrap().candidate;
    assert_eq!(cand.scene().occurrence(blur).unwrap().attachment, Attachment::None);
    assert_eq!(cand.scene().effect_owner(blur), None);
    assert_eq!(cand.scene().children(None).first().copied(), Some(blur));
    assert_eq!(cand.scene().occurrence(blur).unwrap().name.as_ref(), "Soft glow");
    assert_eq!(cand.scene().occurrence(blur).unwrap().opacity, 0.65);
    assert!(cand.scene().occurrence(blur).unwrap().mask.is_some());

    set_trial_scope(&mut s, FilterScope::Layer).unwrap();
    let serial = trial_serial(&s);
    apply_trial(&mut s, serial).unwrap();
    assert!(!s.has_filter_trial());
    assert_eq!(s.engine.document().revision, rev_after_select);

    layer(&mut s, LayerAction::SelectRow { id: blur_id, extend: false, toggle: false });
    assert!(s.has_filter_trial());
    assert_eq!(s.engine.document().working.occurrence, Some(blur));
    let before_delete_count = s.engine.document().scene().order().len();
    invoke(&mut s, CommandId::DeleteLayer);
    assert!(!s.has_filter_trial());
    assert_eq!(s.engine.document().scene().order().len(), before_delete_count - 1);
    assert!(s.engine.document().scene().occurrence(blur).is_none());
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().scene().order().len(), before_delete_count);
    assert!(s.engine.document().scene().occurrence(blur).is_some());

    layer(&mut s, LayerAction::SelectRow { id: blur_id, extend: false, toggle: false });
    set_trial_scope(&mut s, FilterScope::WholeImage).unwrap();
    set_trial_value(&mut s, "sigma", EffectValue::Number(9.0)).unwrap();
    let serial = trial_serial(&s);
    apply_trial(&mut s, serial).unwrap();
    assert_eq!(s.engine.document().scene().occurrence(blur).unwrap().attachment, Attachment::None);
    assert_eq!(s.engine.document().scene().effect_owner(blur), None);
    assert_eq!(s.engine.document().scene().occurrence(blur).unwrap().name.as_ref(), "Soft glow");
    assert_eq!(s.engine.document().scene().occurrence(blur).unwrap().opacity, 0.65);
    assert!(s.engine.document().scene().occurrence(blur).unwrap().mask.is_some());

    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().scene().effect_owner(blur), Some(paint));
    assert_eq!(
        s.engine.document().scene().effect(blur).unwrap().value("sigma"),
        Some(&EffectValue::Number(4.0)),
    );

    layer(&mut s, LayerAction::Lock { id: blur_id, value: true });
    layer(&mut s, LayerAction::SelectRow { id: blur_id, extend: false, toggle: false });
    assert!(!s.has_filter_trial());
    assert_eq!(s.engine.document().working.occurrence, Some(blur));
    layer(&mut s, LayerAction::Lock { id: blur_id, value: false });

    layer(&mut s, LayerAction::SelectRow { id: blur_id, extend: false, toggle: false });
    assert!(s.has_filter_trial());
    assert_eq!(s.filter_trial.as_ref().unwrap().edited, Some(blur));
    let _ = s.discard_trial();

    layer(&mut s, LayerAction::New { group: false, clipped: false });
    let top_paint = s.engine.document().working.occurrence.unwrap();
    layer(&mut s, LayerAction::Select { id: occurrence_token(paint), mask: false });
    insert_effect(&mut s, "unsharp_mask");
    let middle_effect = s.engine.document().working.occurrence.unwrap();
    assert_ne!(s.engine.document().scene().children(None).first().copied(), Some(middle_effect));
    assert_eq!(s.engine.document().scene().children(None).first().copied(), Some(top_paint));
    layer(&mut s, LayerAction::SelectRow { id: occurrence_token(middle_effect), extend: false, toggle: false });
    assert_eq!(s.filter_trial.as_ref().unwrap().plan.scope, None);
    assert!(s.filter_trial.as_ref().unwrap().plan.availability.layer_enabled());
    assert!(s.filter_trial.as_ref().unwrap().plan.availability.whole_enabled());
}

fn history_fixture() -> UiSession<Recorder> {
    let mut s = sketch_session();
    layer(&mut s, LayerAction::New { group: false, clipped: false });
    install_selection(&mut s, rect_selection([20., 20., 100., 100.], false));
    layer(&mut s, LayerAction::New { group: false, clipped: false });
    invoke(&mut s, CommandId::Undo);
    assert!(s.engine.can_undo() && s.engine.can_redo());
    assert!(s.engine.document().working.selection.is_some());
    s.frame(10, 10).unwrap();
    s
}

fn start_tuned_blur_trial(s: &mut UiSession<Recorder>) {
    try_filter(s, "gaussian_blur");
    set_trial_value(s, "sigma", EffectValue::Number(7.5)).unwrap();
    s.frame(11, 11).unwrap();
    assert!(s.has_filter_trial());
    assert!(s.engine.has_scene_preview());
    assert!(s.engine.backend().scene_preview_active);
    assert!(s.engine.backend().fill_preview.is_some());
}

#[derive(Debug, PartialEq)]
struct LayerSummary {
    name: String,
    kind: layer_core::LayerKind,
    visible: bool,
    opacity_bits: u32,
    blend: layer_core::LayerBlend,
    locked: bool,
    attachment: Attachment,
    masked: bool,
    effect: Option<(String, Vec<EffectValue>)>,
}

fn scene_signature(s: &UiSession<Recorder>) -> Vec<LayerSummary> {
    let scene = s.engine.document().scene();
    scene.order().iter().copied().map(|h| {
        let o = scene.occurrence(h).unwrap();
        let effect = scene.effect_application(h).map(|a| (a.program.id.to_string(), a.values.clone()));
        LayerSummary {
            name: o.name.to_string(),
            kind: o.kind(),
            visible: o.visible,
            opacity_bits: o.opacity.to_bits(),
            blend: o.blend,
            locked: o.locked,
            attachment: o.attachment,
            masked: o.mask.is_some(),
            effect,
        }
    }).collect()
}

fn assert_matches_control(trial: &UiSession<Recorder>, control: &UiSession<Recorder>, before_artwork: Option<&layer_core::authored::Artwork>, label: &str) {
    assert!(!trial.has_filter_trial(), "{label}: trial stayed open");
    assert!(!trial.engine.has_scene_preview(), "{label}: scene preview leaked");
    assert!(trial.engine.backend().fill_preview.is_none(), "{label}: fill preview leaked");
    if let Some(artwork) = before_artwork {
        assert_eq!(
            &trial.engine.document().artwork,
            artwork,
            "{label}: artwork changed unexpectedly",
        );
    }
    assert_eq!(
        scene_signature(trial),
        scene_signature(control),
        "{label}: scene structure diverged",
    );
    assert_eq!(
        trial.engine.document().output().sdr,
        control.engine.document().output().sdr,
        "{label}: output sdr diverged",
    );
    assert_eq!(
        trial.engine.document().working.selection,
        control.engine.document().working.selection,
        "{label}: selection diverged",
    );
    assert_eq!(
        trial.engine.document().working.occurrence,
        control.engine.document().working.occurrence,
        "{label}: working occurrence diverged",
    );
    assert_eq!(
        trial.engine.document().revision,
        control.engine.document().revision,
        "{label}: revision diverged",
    );
    assert_eq!(
        trial.state.document_file.modified,
        control.state.document_file.modified,
        "{label}: modified diverged",
    );
    assert_eq!(
        trial.state.document_file.close_ready,
        control.state.document_file.close_ready,
        "{label}: close_ready diverged",
    );
    assert_eq!(
        (trial.layer_interaction.tool, trial.state.brush.tool),
        (control.layer_interaction.tool, control.state.brush.tool),
        "{label}: active tool diverged",
    );
    assert_eq!(
        trial.state.requests.len(),
        control.state.requests.len(),
        "{label}: pending requests diverged",
    );
    assert_eq!(trial.engine.can_undo(), control.engine.can_undo(), "{label}: can_undo diverged");
    assert_eq!(trial.engine.can_redo(), control.engine.can_redo(), "{label}: can_redo diverged");
}

#[test]
fn m42_trial_exit_table_matches_baseline_without_trial() {
    type TrialExitStep = (&'static str, fn(&mut UiSession<Recorder>));
    let cases: &[TrialExitStep] = &[
        ("tool_eraser", |s| { invoke(s, CommandId::Eraser); }),
        ("tool_lasso", |s| { invoke(s, CommandId::Lasso); }),
        ("tool_fill", |s| { invoke(s, CommandId::Fill); }),
        ("switch_brush_preset", |s| {
            let other = if s.state.brush.preset == layer_core::DefaultBrushPreset::GPen as u32 {
                layer_core::DefaultBrushPreset::Pencil as u32
            } else {
                layer_core::DefaultBrushPreset::GPen as u32
            };
            s.dispatch(UiAction::SelectBrush { id: other }).unwrap();
        }),
        ("switch_layer", |s| {
            let other = s.engine.document().scene().order().iter().copied().find(|&h| {
                Some(h) != s.engine.document().working.occurrence
                    && s.engine.document().scene().occurrence(h).is_some_and(|o| o.kind() == layer_core::LayerKind::Paint)
            }).unwrap();
            layer(s, LayerAction::SelectRow { id: occurrence_token(other), extend: false, toggle: false });
        }),
        ("new_layer", |s| { layer(s, LayerAction::New { group: false, clipped: false }); }),
        ("deselect", |s| { invoke(s, CommandId::Deselect); }),
        ("invert_selection", |s| { invoke(s, CommandId::InvertSelection); }),
        ("delete_layer", |s| { invoke(s, CommandId::DeleteLayer); }),
        ("legacy_insert_effect", |s| { insert_effect(s, "invert"); }),
        ("workspace_switch_to_paint", |s| {
            s.dispatch(UiAction::RestoreWorkspace {
                workspace: Box::new(WorkspaceState {
                    layout: WorkspacePreset::Illustrator.layout(Platform::Gtk),
                    ..WorkspaceState::default()
                }),
            }).unwrap();
        }),
        ("workspace_read_only", |s| { let _ = s.set_workspace_access(crate::WorkspaceAccess::OwnerLost); }),
        ("proof_recipe_edit", |s| {
            let recipe = layer_core::color::ProofRecipe::new(
                "Print".into(),
                layer_core::color::ColorProfile::Builtin(RgbSpace::Srgb),
            );
            s.set_proof_recipe(Some(recipe)).unwrap();
        }),
        ("save_request", |s| { invoke(s, CommandId::SaveDocument); }),
        ("export_request", |s| { invoke(s, CommandId::ExportDocument); }),
        ("close_request", |s| { s.request_document_close().unwrap(); s.poll_document_close(); }),
        ("session_close", |s| { s.request_session_close().unwrap(); }),
        ("discard_closed_document", |s| {
            let fresh = layer_core::Document::new(
                layer_core::PortableId::random(),
                64,
                64,
                layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
            );
            s.discard_closed_document(fresh, crate::BeginSource::Clean, false);
        }),
        ("hold_document_switch", |s| { let _ = s.hold_document_switch().unwrap(); }),
        ("park_document", |s| { let _ = s.park_document().unwrap(); }),
        ("suspend_renderer", |s| { s.suspend_renderer().unwrap(); }),
        ("replace_renderer", |s| { let _ = s.replace_renderer(Recorder::default()).unwrap(); }),
    ];

    for (name, step) in cases {
        let mut control = history_fixture();
        let control_before = control.engine.document().artwork.clone();
        step(&mut control);
        let unchanged = control.engine.document().artwork == control_before;
        let mut trial = history_fixture();
        let trial_before = trial.engine.document().artwork.clone();
        start_tuned_blur_trial(&mut trial);
        step(&mut trial);
        assert_matches_control(&trial, &control, unchanged.then_some(&trial_before), name);
    }

    for (name, undo_cmd) in [("undo_with_history", CommandId::Undo), ("redo_with_history", CommandId::Redo)] {
        let control = history_fixture();
        let mut trial = history_fixture();
        let trial_before = trial.engine.document().artwork.clone();
        start_tuned_blur_trial(&mut trial);
        assert!(trial.command(CommandId::Undo).enabled);
        assert!(trial.command(CommandId::Redo).enabled);
        invoke(&mut trial, undo_cmd);
        assert_matches_control(&trial, &control, Some(&trial_before), name);
    }

    for (name, undo_cmd) in [("undo_empty_history", CommandId::Undo), ("redo_empty_history", CommandId::Redo)] {
        let control = sketch_session();
        let mut trial = sketch_session();
        let trial_before = trial.engine.document().artwork.clone();
        assert!(!trial.command(CommandId::Undo).enabled);
        assert!(!trial.command(CommandId::Redo).enabled);
        try_filter(&mut trial, "gaussian_blur");
        assert!(trial.command(CommandId::Undo).enabled);
        assert!(trial.command(CommandId::Redo).enabled);
        invoke(&mut trial, undo_cmd);
        assert_matches_control(&trial, &control, Some(&trial_before), name);
    }

    let mut clean_close = sketch_session();
    assert!(!clean_close.state.document_file.modified);
    try_filter(&mut clean_close, "gaussian_blur");
    clean_close.request_document_close().unwrap(); clean_close.poll_document_close();
    assert!(!clean_close.has_filter_trial());
    assert!(clean_close.state.document_file.close_ready);

    let mut same_filter = history_fixture();
    let baseline = history_fixture();
    let before_same = same_filter.engine.document().artwork.clone();
    start_tuned_blur_trial(&mut same_filter);
    try_filter(&mut same_filter, "gaussian_blur");
    assert_matches_control(&same_filter, &baseline, Some(&before_same), "same_filter_again");

    let mut esc = history_fixture();
    let before_esc = esc.engine.document().artwork.clone();
    start_tuned_blur_trial(&mut esc);
    let layers_id = esc.state.workspace.layout.header.entries().find(|e| matches!(
        e.item,
        HeaderItem::Tool { control: ToolbarControl::Panel { panel: Panel::Layers } }
    )).unwrap().id;
    let brush_id = esc.state.workspace.layout.header.entries().find(|e| matches!(
        e.item,
        HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } }
    )).unwrap().id;
    esc.dispatch(UiAction::MeasureHeader {
        height: 60.,
        items: vec![
            HeaderItemBounds { id: brush_id, bounds: Bounds { x: 40., y: 0., width: 40., height: 60. } },
            HeaderItemBounds { id: layers_id, bounds: Bounds { x: 80., y: 0., width: 40., height: 60. } },
        ], menu: None,
    })
    .unwrap();
    esc.dispatch(UiAction::ActivateHeaderItem { id: brush_id }).unwrap();
    assert!(esc.has_filter_trial());
    esc.dispatch(UiAction::ActivateHeaderItem { id: layers_id }).unwrap();
    assert!(esc.has_filter_trial());
    assert!(esc.state.customization.has_drawer());
    esc.input(UiInput::Key {
        key: "Escape".into(),
        latin: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
        editing: false,
        divider: None,
    })
    .unwrap();
    assert!(!esc.state.customization.has_drawer());
    assert!(esc.has_filter_trial());
    esc.input(UiInput::Key {
        key: "Escape".into(),
        latin: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
        editing: false,
        divider: None,
    })
    .unwrap();
    assert_matches_control(&esc, &baseline, Some(&before_esc), "second_escape");

    let mut hdr_doc = layer_core::Document::new(
        layer_core::PortableId::random(),
        128,
        128,
        layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
    );
    hdr_doc.artwork.compositions.get_mut(hdr_doc.artwork.root).unwrap().color.depth = SampleDepth::F16;
    let mut hdr = launched(
        UiSession::new(
            Recorder { color: hdr_doc.composition().color, ..Default::default() },
            hdr_doc,
            [1280, 800],
            Platform::Gtk,
        )
        .unwrap(),
    );
    hdr.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(WorkspaceState {
            layout: WorkspacePreset::Painter.layout(Platform::Gtk),
            ..WorkspaceState::default()
        }),
    })
    .unwrap();
    try_filter(&mut hdr, "gaussian_blur");
    let mut sdr = hdr.engine.document().output().sdr;
    sdr.exposure = 0.5;
    hdr.set_sdr_rendition(sdr).unwrap();
    assert!(!hdr.has_filter_trial());

    let mut stay = history_fixture();
    start_tuned_blur_trial(&mut stay);
    let rev = stay.engine.document().revision;
    invoke(&mut stay, CommandId::ZoomIn);
    assert!(stay.has_filter_trial());
    assert!(!stay.pointer_contact_paints(PointerKind::Pen, PointerButton::Primary, [400., 400.]));
    pen_at(&mut stay, 1, PenPhase::Down, [400., 400.]);
    pen_at(&mut stay, 2, PenPhase::Move, [420., 420.]);
    pen_at(&mut stay, 3, PenPhase::Up, [420., 420.]);
    stay.frame(20, 20).unwrap();
    assert!(stay.has_filter_trial());
    assert_eq!(stay.engine.document().revision, rev);
    assert_eq!(stay.engine.backend().dabs, 0);

    let mut sep = sketch_session();
    invoke(&mut sep, CommandId::BlendPerceptual);
    try_filter(&mut sep, "gaussian_blur");
    assert!(sep.has_filter_trial());
    invoke(&mut sep, CommandId::FrequencySeparation);
    assert!(!sep.has_filter_trial());
    assert!(sep.frequency_separation.is_some());
    assert!(sep.engine.has_scene_preview());
}

#[test]
fn m42_preview_masks_reselect_stale_apply_animation_and_scrub_cost() {
    let mut s = sketch_session();
    let paint = s.engine.document().working.occurrence.unwrap();
    layer(&mut s, LayerAction::GroupSelected);
    let group = s.engine.document().working.occurrence.unwrap();
    let mut occ = s.engine.document().scene().occurrence(group).unwrap().clone();
    occ.offset = [40, 24];
    s.layer_edit(layer_core::Edit::Occurrence(
        RecordChange::replace(&s.engine.document().artwork.occurrences, group, Some(occ)).unwrap(),
    ))
    .unwrap();
    layer(&mut s, LayerAction::Select { id: occurrence_token(paint), mask: false });

    let inverted = rect_selection([60., 44., 140., 124.], true);
    install_selection(&mut s, inverted.clone());
    let base_rev = s.engine.document().revision;

    try_filter(&mut s, "gaussian_blur");
    let first_serial = trial_serial(&s);
    let first_tx = s.engine.backend().fill_preview.as_ref().unwrap().transaction;
    let first_op = s.engine.backend().fill_preview.as_ref().unwrap().operations[0].clone();
    assert!(matches!(
        s.engine.backend().fill_preview.as_ref().unwrap().target,
        SourceTarget::Coverage(_)
    ));
    assert_eq!(first_op.coverage.source.default_coverage, 1.0);
    assert_eq!(
        first_op.coverage.selection,
        Some(inverted.translated(Point { x: -40., y: -24. })),
    );

    let plan_gen_before = s.filter_trial.as_ref().unwrap().plan_generation;
    let first_layer = trial_layer(&s);
    let gesture = |phase, sigma| UiAction::Effect {
        action: EffectAction::Gesture {
            phase,
            action: Box::new(EffectAction::Set {
                layer: first_layer,
                key: "sigma".into(),
                value: EffectValue::Number(sigma),
            }),
        },
    };
    s.dispatch(gesture(ContactPhase::Down, 3.0)).unwrap();
    for sigma in [4.0_f32, 5.0, 6.0, 8.5] {
        let change = s.dispatch(gesture(ContactPhase::Move, sigma)).unwrap();
        assert_eq!(change.regions & regions::DOCUMENT, 0);
    }
    assert_eq!(s.filter_trial.as_ref().unwrap().plan_generation, plan_gen_before);
    assert_eq!(s.engine.backend().fill_preview.as_ref().unwrap().transaction, first_tx);
    assert_eq!(s.engine.document().revision, base_rev);

    s.frame(50, 50).unwrap();
    let shown_sigma = s
        .filter_trial
        .as_ref()
        .unwrap()
        .candidate
        .scene()
        .effect(s.filter_trial.as_ref().unwrap().plan.occurrence)
        .unwrap()
        .value("sigma")
        .cloned();
    assert_eq!(shown_sigma, Some(EffectValue::Number(8.5)));
    assert_eq!(s.filter_trial.as_ref().unwrap().plan_generation, plan_gen_before);
    assert_eq!(s.engine.document().revision, base_rev);

    let cancel_regions = s.dispatch(gesture(ContactPhase::Cancel, 8.5)).unwrap().regions;
    assert_ne!(cancel_regions & regions::SETTINGS_BAR, 0);
    assert!(s.has_filter_trial());
    let default_sigma = layer_core::EffectInstance::new(
        s.effect_catalog.get("gaussian_blur").unwrap().program(),
    )
    .value("sigma")
    .cloned();
    assert_eq!(
        s.filter_trial
            .as_ref()
            .unwrap()
            .candidate
            .scene()
            .effect(s.filter_trial.as_ref().unwrap().plan.occurrence)
            .unwrap()
            .value("sigma")
            .cloned(),
        default_sigma,
    );

    s.dispatch(gesture(ContactPhase::Down, 5.0)).unwrap();
    s.dispatch(gesture(ContactPhase::Move, 9.0)).unwrap();
    s.dispatch(gesture(ContactPhase::Cancel, 9.0)).unwrap();
    assert!(s.has_filter_trial());
    assert_eq!(
        s.filter_trial
            .as_ref()
            .unwrap()
            .candidate
            .scene()
            .effect(s.filter_trial.as_ref().unwrap().plan.occurrence)
            .unwrap()
            .value("sigma")
            .cloned(),
        default_sigma,
    );

    s.dispatch(gesture(ContactPhase::Down, 5.0)).unwrap();
    s.dispatch(gesture(ContactPhase::Up, 6.5)).unwrap();
    assert_eq!(
        s.filter_trial
            .as_ref()
            .unwrap()
            .candidate
            .scene()
            .effect(s.filter_trial.as_ref().unwrap().plan.occurrence)
            .unwrap()
            .value("sigma")
            .cloned(),
        Some(EffectValue::Number(6.5)),
    );
    assert_eq!(s.engine.document().revision, base_rev);

    try_filter(&mut s, "unsharp_mask");
    let second_serial = trial_serial(&s);
    assert_ne!(second_serial, first_serial);
    apply_trial(&mut s, first_serial).unwrap();
    assert!(s.has_filter_trial());
    assert_eq!(trial_serial(&s), second_serial);
    assert_eq!(s.engine.document().revision, base_rev);

    apply_trial(&mut s, second_serial).unwrap();
    assert!(!s.has_filter_trial());
    assert!(!s.engine.has_scene_preview());
    assert!(s.engine.backend().fill_preview.is_none());
    assert!(s.engine.document().working.selection.is_none());
    assert_eq!(s.selection_masks.reselect, Some(inverted.clone()));
    s.frame(60, 60).unwrap();
    assert!(!s.engine.backend().scene_preview_active);

    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().working.selection, Some(inverted));
    assert!(s.engine.document().scene().attached_effects(paint).is_empty());

    let mut anim = sketch_session();
    assert_eq!(anim.engine.frame_demand(), layer_render::FrameDemand::Wait);
    try_filter(&mut anim, "ripple");
    anim.frame(100, 100).unwrap();
    assert_eq!(anim.engine.frame_demand(), layer_render::FrameDemand::Animate);
    assert!(!anim.engine.document().has_animated_effects());
    set_trial_value(&mut anim, "animate", EffectValue::Toggle(false)).unwrap();
    anim.frame(101, 101).unwrap();
    assert_eq!(anim.engine.frame_demand(), layer_render::FrameDemand::Wait);
    set_trial_value(&mut anim, "animate", EffectValue::Toggle(true)).unwrap();
    anim.frame(102, 102).unwrap();
    assert_eq!(anim.engine.frame_demand(), layer_render::FrameDemand::Animate);
    let _ = anim.discard_trial();
    anim.frame(103, 103).unwrap();
    assert_eq!(anim.engine.frame_demand(), layer_render::FrameDemand::Wait);

    try_filter(&mut anim, "ripple");
    let serial = trial_serial(&anim);
    apply_trial(&mut anim, serial).unwrap();
    let ripple_row = anim.engine.document().working.occurrence.unwrap();
    anim.frame(104, 104).unwrap();
    assert_eq!(anim.engine.frame_demand(), layer_render::FrameDemand::Animate);
    layer(&mut anim, LayerAction::SelectRow { id: occurrence_token(ripple_row), extend: false, toggle: false });
    set_trial_value(&mut anim, "animate", EffectValue::Toggle(false)).unwrap();
    anim.frame(105, 105).unwrap();
    assert_eq!(anim.engine.frame_demand(), layer_render::FrameDemand::Wait);
    let _ = anim.discard_trial();
    anim.frame(106, 106).unwrap();
    assert_eq!(anim.engine.frame_demand(), layer_render::FrameDemand::Animate);
}

#[test]
fn all_58_bundled_filters_project_every_applicable_parameter_and_branch() {
    use std::collections::BTreeSet;
    let mut s = sketch_session();
    let catalog = s.effect_catalog.clone();
    assert_eq!(catalog.filters().len(), 58, "expected all 58 bundled filters");
    let six_upper = ["hue_saturation", "color_balance", "selective_color", "channel_mixer", "levels", "curves"];
    let sole_sliders = ["gaussian_blur", "clarity", "dehaze", "denoise", "pixel_mosaic", "posterize", "kaleidoscope", "swirl"];
    let zero_settings = ["invert", "desaturate", "brightness_to_opacity"];
    let animated = ["film_grain", "ripple", "rainy_glass", "vhs", "crt", "heat_haze", "iridescence", "domain_warp"];

    let check_entries = |bar: &CanvasBarView, pid: &str| {
        for entry in &bar.entries {
            let Some(item) = &entry.item else { continue };
            assert!(item.icon.is_some_and(|i| !i.is_empty()), "{pid}/{}: missing icon", entry.id);
            let label = match &item.option {
                ToolOption::Property { control, .. } => control.label.as_str(),
                ToolOption::Levels { .. } => item.label.as_ref(),
                ToolOption::Gradient(c) => c.label.as_str(),
                ToolOption::Choice { label, .. } | ToolOption::Checklist { label, .. } => label.as_ref(),
                ToolOption::Button { item, .. } => item.label.as_ref(),
                ToolOption::Numeric(f) => f.label.as_ref(),
                ToolOption::Range { label, .. } => label.as_ref(),
                ToolOption::Action { state, .. } => state.label.as_ref(),
            };
            assert!(!label.is_empty() && label != entry.id, "{pid}/{}: raw or empty label {label:?}", entry.id);
        }
    };

    for entry in catalog.filters() {
        let program = entry.program();
        let pid = program.id.as_ref();
        try_filter(&mut s, pid);
        let bar = s.state.settings_bar.clone().unwrap_or_else(|| panic!("{pid}: missing settings bar"));
        assert_eq!(bar.key.as_deref(), Some(format!("filter/{pid}").as_str()));
        assert_eq!(bar.completion.len(), 2, "{pid}: expected cancel and apply completion buttons");
        assert_eq!(bar.completion[0].setting_id(), Some("filter-cancel"));
        assert!(bar.completion[0].separated && !bar.completion[0].accent && bar.completion[0].icon == Some("close"));
        assert_eq!(bar.completion[1].setting_id(), Some("filter-apply"));
        assert!(!bar.completion[1].separated && bar.completion[1].accent && bar.completion[1].icon == Some("check"));
        let has_scope = bar.items.iter().any(|i| i.setting_id() == Some("filter-scope"));
        assert_eq!(has_scope, pid != "paper", "{pid}: scope visibility");
        let has_upper = bar.items.iter().any(|i| i.setting.as_ref().is_some_and(|st| st.row == CanvasBarRow::Upper));
        assert_eq!(has_upper, six_upper.contains(&pid), "{pid}: upper row policy");
        check_entries(&bar, pid);

        if zero_settings.contains(&pid) {
            assert!(bar.items.iter().any(|i| i.setting.as_ref().is_some_and(|st| st.face == CanvasBarFace::Caption)), "{pid}: caption face");
        }
        if sole_sliders.contains(&pid) {
            let non_scope: Vec<_> = bar.items.iter().filter(|i| i.setting_id() != Some("filter-scope")).collect();
            assert_eq!(non_scope.len(), 1, "{pid}: sole visible slider");
            assert_eq!(non_scope[0].setting.as_ref().map(|st| st.face), Some(CanvasBarFace::ScalarName), "{pid}: sole slider face");
            assert_eq!(non_scope[0].label.as_ref(), bar.label.as_deref().unwrap(), "{pid}: sole slider shows filter name");
        }
        if animated.contains(&pid) {
            let anim_item = bar.items.iter().find(|i| i.setting_id() == Some("animate")).unwrap_or_else(|| panic!("{pid}: visible animate"));
            assert_eq!(anim_item.setting.as_ref().map(|st| st.face), Some(CanvasBarFace::Toggle));
            assert_eq!(anim_item.icon, Some("animation"));
            for hidden in ["speed", "time"] {
                assert!(!bar.items.iter().any(|i| i.setting_id() == Some(hidden)), "{pid}: {hidden} must start in ⋮");
            }
        }
        if pid == "halftone" {
            assert!(bar.items.iter().any(|i| i.setting_id() == Some("angle")), "halftone keeps angle on bar");
        }
        if matches!(pid, "vignette" | "ripple" | "swirl" | "kaleidoscope" | "gradient_fill") {
            for hidden in ["center_x", "center_y"] {
                assert!(!bar.items.iter().any(|i| i.setting_id() == Some(hidden)), "{pid}: {hidden} hidden for M5 handles");
            }
        }
        if pid == "swirl" { assert!(!bar.items.iter().any(|i| i.setting_id() == Some("turn"))); }
        if pid == "kaleidoscope" { assert!(!bar.items.iter().any(|i| i.setting_id() == Some("angle"))); }
        if pid == "gradient_fill" {
            assert!(bar.items.iter().any(|i| i.setting_id() == Some("gradient")));
            assert!(bar.items.iter().any(|i| i.setting_id() == Some("style")));
            assert!(!bar.items.iter().any(|i| matches!(i.setting_id(), Some("angle" | "scale"))));
        }
        if pid == "color_balance" {
            assert_eq!(s.filter_trial.as_ref().unwrap().properties.page.as_deref(), Some("midtones"));
        }
        if pid == "white_balance" {
            let faces: Vec<_> = bar.items.iter().filter(|i| i.setting_id() != Some("filter-scope"))
                .filter_map(|i| i.setting.as_ref().map(|st| (st.id.as_str(), st.face, st.row))).collect();
            assert_eq!(faces, [
                ("temperature", CanvasBarFace::ColorTrack(ColorTrackKind::Temperature), CanvasBarRow::Bottom),
                ("tint", CanvasBarFace::ColorTrack(ColorTrackKind::Tint), CanvasBarRow::Bottom),
            ]);
        }
        if pid == "paper" {
            let ids: Vec<_> = bar.items.iter().filter_map(|i| i.setting_id()).collect();
            assert_eq!(ids, ["color", "texture", "relief"]);
            assert!(bar.entries.iter().any(|e| e.id == "scale" && !e.visible && e.item.is_some()));
        }
        if pid == "color_lookup" {
            let ids: Vec<_> = bar.items.iter().filter(|i| i.setting_id() != Some("filter-scope")).filter_map(|i| i.setting_id()).collect();
            assert_eq!(ids, ["filter-resource", "intensity"]);
            assert!(bar.entries.iter().any(|e| e.id == "filter-action-import-lookup" && !e.visible && e.item.is_some()));
        }

        let mut bound = BTreeSet::new();
        let record_bound = |session: &UiSession<Recorder>, bound: &mut BTreeSet<String>| {
            let bar = session.state.settings_bar.as_ref().unwrap();
            check_entries(bar, pid);
            for e in &bar.entries {
                if let Some(item) = &e.item {
                    match &item.option {
                        ToolOption::Property { control, .. } => { bound.insert(control.key.clone()); }
                        ToolOption::Gradient(control) => { bound.insert(control.key.clone()); }
                        ToolOption::Choice { id: "style", .. } if pid == "gradient_fill" => { bound.insert("style".into()); }
                        _ => {}
                    }
                }
            }
        };
        record_bound(&s, &mut bound);
        let layer = s.filter_trial.as_ref().unwrap().properties.layer.unwrap();
        let pages: Vec<String> = s.filter_trial.as_ref().unwrap().properties.pages.iter().map(|p| p.id.clone()).collect();
        for page in &pages {
            s.dispatch(UiAction::Effect { action: EffectAction::SelectPage { layer, page: page.clone() } }).unwrap();
            record_bound(&s, &mut bound);
        }
        if pid == "black_white" {
            for ch in super::filter_trial::BW_CHANNEL_KEYS {
                s.dispatch(UiAction::Effect { action: EffectAction::SelectPage { layer, page: ch.into() } }).unwrap();
                record_bound(&s, &mut bound);
                let visible_bw: Vec<_> = s.state.settings_bar.as_ref().unwrap().items.iter()
                    .filter_map(|i| i.setting.as_ref().filter(|st| matches!(st.face, CanvasBarFace::ColorTrack(_))).map(|st| st.id.as_str()))
                    .collect();
                assert_eq!(visible_bw, [ch], "black_white shows only active channel track");
            }
        }
        if pid == "hue_saturation" {
            set_trial_value(&mut s, "colorize", EffectValue::Toggle(true)).unwrap();
            record_bound(&s, &mut bound);
        }
        if pid == "channel_mixer" {
            set_trial_value(&mut s, "monochrome", EffectValue::Toggle(true)).unwrap();
            record_bound(&s, &mut bound);
            let dots = s.state.settings_bar.as_ref().unwrap().items.iter()
                .find(|i| i.setting_id() == Some("filter-page"))
                .expect("monochrome channel mixer keeps gray dot");
            assert!(matches!(&dots.option, ToolOption::Choice { items, .. } if items.len() == 1));
        }
        if pid == "threshold" {
            set_trial_value(&mut s, "transparency", EffectValue::Choice(1)).unwrap();
            record_bound(&s, &mut bound);
        }

        for param in program.parameters.iter() {
            if matches!(param.kind, layer_core::EffectParameterKind::Lut3d) { continue; }
            if pid == "curves" && matches!(param.key.as_ref(), "domain" | "hdr_stops") { continue; }
            if pid == "color_lookup" && param.key.as_ref() == "color_space" { continue; }
            assert!(bound.contains(param.key.as_ref()), "{pid}: parameter {} never bound across pages/branches (bound={bound:?})", param.key);
        }
        let _ = s.discard_trial();
    }

    let mut float_doc = Document::new(
        layer_core::PortableId::random(),
        64,
        64,
        layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
    );
    float_doc.artwork.compositions.get_mut(float_doc.artwork.root).unwrap().color.depth = layer_core::color::SampleDepth::F16;
    let mut fs = launched(UiSession::new(
        Recorder { color: float_doc.composition().color, ..Default::default() },
        float_doc,
        [1280, 800],
        Platform::Gtk,
    ).unwrap());
    fs.mutate_session(|m| m.workspace.layout = WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap();
    fs.set_viewport([1280., 800.], [1280, 800]).unwrap();
    try_filter(&mut fs, "curves");
    let fbar = fs.state.settings_bar.as_ref().unwrap();
    assert!(fbar.entries.iter().any(|e| e.id == "domain" && e.item.is_some()));
    assert!(fbar.entries.iter().any(|e| e.id == "hdr_stops" && e.item.is_some()));
}

#[test]
fn filters_picker_clearance_outside_contact_and_phone_orientations() {
    let mut s = sketch_session();
    let adj_id = s.state.workspace.layout.header.entries()
        .find(|t| t.item == HeaderItem::Tool { control: ToolbarControl::Panel { panel: Panel::Adjustments } })
        .expect("Filters header button").id;
    s.dispatch(UiAction::MeasureHeader {
        height: 60.,
        items: vec![HeaderItemBounds { id: adj_id, bounds: Bounds { x: 80., y: 0., width: 40., height: 60. } }], menu: None,
    }).unwrap();
    s.dispatch(UiAction::ActivateHeaderItem { id: adj_id }).unwrap();
    assert_eq!(s.state.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Filters));
    let view = s.state.brush_settings.as_ref().and_then(|b| b.drawer_picker.as_ref()).expect("Filters picker view");
    assert_eq!(view.sets.len(), 8);
    assert!(!view.rows.is_empty());

    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SetSearch { query: "gaussian".into() } }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().drawer_picker.as_ref().unwrap().rows.iter().any(|r| {
        matches!(&r.key, DrawerPickerRowKey::Filter { id } if id.as_ref() == "gaussian_blur")
    }));
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SetSearch { query: String::new() } }).unwrap();

    try_filter(&mut s, "gaussian_blur");
    assert_eq!(s.state.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Filters), "picking leaves list open");

    for vp in [[1366., 1024.], [1280., 800.]] {
        let resolved = s.layout(vp);
        let drawer = s.state.customization.drawer.as_ref().unwrap().clone();
        let input = LayoutResolveInput::from(s.state.workspace.layout.clone()).with_phone(s.state.phone.clone());
        let d_blur = drawer.placement_in(&input, vp, &[900.], None).unwrap();
        for effect in ["levels", "curves", "selective_color"] {
            try_filter(&mut s, effect);
            let d = s.state.customization.drawer.as_ref().unwrap()
                .placement_in(&input, vp, &[900.], None).unwrap();
            assert_eq!(d.bounds, d_blur.bounds, "vp={vp:?} {effect}: drawer does not jump");
            let bar = s.state.settings_bar.as_ref().unwrap().clone();
            let measure = CanvasBarMeasure {
                context: bar.context, label: 0.,
                items: vec![120.; bar.items.len()], completion: vec![36.; bar.completion.len()],
                more: 36., height: 36., gap: 2., padding: 0.,
            };
            let (bar_layout, _) = place_settings_bar(&bar, &measure, &resolved);
            assert!(
                d.bounds.y + d.bounds.height + WORKSPACE_SPACING <= bar_layout.bounds.y + 0.5,
                "vp={vp:?} {effect}: Filters drawer {:?} overlaps upper row bar {:?}",
                d.bounds, bar_layout.bounds
            );
        }
    }
    try_filter(&mut s, "gaussian_blur");

    let before_rev = s.engine.document().revision;
    let closing = crate::session::surfaces::decide_canvas_mouse(s.open_surfaces());
    assert!(!closing.blocks_target, "filters drawer dismissal does not swallow canvas gestures");
    s.close_surfaces(&closing.surface_down).unwrap();
    assert!(s.state.customization.drawer.is_none(), "outside contact closes only list");
    assert!(s.has_filter_trial(), "outside contact does not discard trial");
    let reply = s.input(UiInput::Pointer {
        id: 1, kind: PointerKind::Mouse, phase: ContactPhase::Down, position: [640., 400.],
        button: PointerButton::Primary, time_ns: 1,
    }).unwrap();
    assert!(s.has_filter_trial(), "canvas contact does not discard trial");
    assert_eq!(s.engine.document().revision, before_rev, "canvas contact does not paint during trial");
    let _ = reply;
    let _ = s.input(UiInput::Pointer {
        id: 1, kind: PointerKind::Mouse, phase: ContactPhase::Up, position: [640., 400.],
        button: PointerButton::Primary, time_ns: 2,
    }).unwrap();
    assert!(s.has_filter_trial());
    assert_eq!(s.engine.document().revision, before_rev);

    s.dispatch(UiAction::ActivateHeaderItem { id: adj_id }).unwrap();
    assert_eq!(s.state.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Filters));
    s.dispatch(UiAction::ActivateHeaderItem { id: adj_id }).unwrap();
    assert!(s.state.customization.drawer.is_none(), "second tap closes Filters drawer");
    assert!(s.has_filter_trial(), "toggling drawer keeps trial");

    for vp in [[412., 891.], [891., 412.]] {
        let mut p = sketch_session();
        p.set_viewport(vp, [vp[0] as u32, vp[1] as u32]).unwrap();
        let menu = p.phone_menu().expect("phone menu");
        assert!(menu.list.sections[1].iter().any(|i| i.action == Some(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } })));
        assert!(menu.list.sections[1].iter().any(|i| i.action == Some(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Select } })));
        p.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }).unwrap();
        let phone_input = |s: &UiSession<Recorder>| LayoutResolveInput::from(s.state.workspace.layout.clone()).with_phone(s.state.phone.clone());
        let d0 = p.state.customization.drawer.as_ref().unwrap()
            .placement_in(&phone_input(&p), vp, &[600.], None).unwrap();
        try_filter(&mut p, "gaussian_blur");
        assert!(p.state.customization.drawer.is_none(), "vp={vp:?}: 1-row pick closes phone Filters drawer");
        p.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }).unwrap();
        let d1 = p.state.customization.drawer.as_ref().unwrap()
            .placement_in(&phone_input(&p), vp, &[600.], None).unwrap();
        assert_eq!(d0.bounds, d1.bounds, "vp={vp:?}: drawer does not jump after 1-row pick");
        for effect in ["hue_saturation", "levels", "curves"] {
            try_filter(&mut p, effect);
            assert!(p.state.customization.drawer.is_none(), "vp={vp:?} {effect}: 2-row pick closes phone Filters drawer");
            p.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }).unwrap();
            let d2 = p.state.customization.drawer.as_ref().unwrap()
                .placement_in(&phone_input(&p), vp, &[600.], None).unwrap();
            assert_eq!(d0.bounds, d2.bounds, "vp={vp:?} {effect}: drawer does not jump after 2-row pick");
            let bar = p.state.settings_bar.as_ref().unwrap().clone();
            let measure = CanvasBarMeasure {
                context: bar.context, label: 0.,
                items: vec![120.; bar.items.len()], completion: vec![36.; bar.completion.len()],
                more: 36., height: 36., gap: 2., padding: 0.,
            };
            let (bar_layout, _) = place_settings_bar(&bar, &measure, &p.layout(vp));
            assert!(d2.bounds.y + d2.bounds.height <= bar_layout.bounds.y + 0.5,
                "vp={vp:?} {effect}: drawer {:?} overlaps 2-row bar {:?}", d2.bounds, bar_layout.bounds);
        }
    }
}

#[test]
fn filter_trial_bar_edits_callbacks_histogram_and_narrow_fit() {
    let mut s = sketch_session();
    try_filter(&mut s, "gaussian_blur");
    let bar = s.state.settings_bar.clone().unwrap();
    let layer = s.filter_trial.as_ref().unwrap().properties.layer.unwrap();
    let num = |val: f64| UiAction::Effect {
        action: EffectAction::Number {
            layer, key: "sigma".into(), operation: NumericOperation::Value { value: val },
        },
    };
    let sigma_ref = s.test_controls().find_action(ControlSurface::SettingsBar, &num(0.0)).unwrap();
    let cid1 = UiSession::<Recorder>::test_contact_id(1);
    s.dispatch(ControlInput::down(sigma_ref, cid1, 0, num(4.0))).unwrap();
    s.dispatch(ControlInput::moved(cid1, num(14.0))).unwrap();
    s.frame(10, 10).unwrap();
    assert_eq!(s.filter_trial.as_ref().unwrap().draft().values[0], EffectValue::Number(14.0));
    assert_eq!(s.state.settings_bar.as_ref().unwrap().context, bar.context, "value move preserves bar generation");
    s.dispatch(ControlInput::cancel(cid1)).unwrap();
    assert_ne!(s.filter_trial.as_ref().unwrap().draft().values[0], EffectValue::Number(14.0));

    let cid2 = UiSession::<Recorder>::test_contact_id(2);
    s.dispatch(ControlInput::down(sigma_ref, cid2, 0, num(9.0))).unwrap();
    s.dispatch(ControlInput::up(cid2, num(9.0))).unwrap();
    assert_eq!(s.filter_trial.as_ref().unwrap().draft().values[0], EffectValue::Number(9.0));
    let serial = trial_serial(&s);
    let scope_action = s.test_wrap_control(
        ControlSurface::SettingsBar,
        UiAction::Effect { action: EffectAction::TrialScope { serial, scope: FilterScope::WholeImage } },
    ).unwrap();
    s.dispatch(scope_action).unwrap();
    assert_eq!(s.filter_trial.as_ref().unwrap().plan.scope, Some(FilterScope::WholeImage));
    let apply_action = s.test_wrap_control(
        ControlSurface::SettingsBar,
        UiAction::Effect { action: EffectAction::ApplyTrial { serial } },
    ).unwrap();
    s.dispatch(apply_action).unwrap();
    assert!(!s.has_filter_trial());
    assert!(s.engine.document().scene().order().iter().any(|&h| {
        s.engine.document().scene().effect(h).is_some_and(|e| e.program.id.as_ref() == "gaussian_blur")
    }));
    invoke(&mut s, CommandId::Undo);
    assert!(!s.engine.document().scene().order().iter().any(|&h| {
        s.engine.document().scene().effect(h).is_some_and(|e| e.program.id.as_ref() == "gaussian_blur")
    }));

    try_filter(&mut s, "solid_color");
    let color_target = PropertyColorTarget {
        document_epoch: s.state.document_file.epoch,
        property_epoch: s.filter_trial.as_ref().unwrap().properties.epoch,
        layer: s.filter_trial.as_ref().unwrap().properties.layer.unwrap(),
        key: "color".into(),
        trial_serial: Some(trial_serial(&s)),
    };
    let green = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.1, 0.8, 0.2, 1.0]).unwrap();
    s.dispatch(UiAction::PropertyColorValue { target: color_target.clone(), color: green }).unwrap();
    assert_eq!(s.filter_trial.as_ref().unwrap().draft().values[0], EffectValue::Color(green));
    let mut stale_color = color_target;
    stale_color.trial_serial = Some(999_999);
    let red = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.9, 0.1, 0.1, 1.0]).unwrap();
    s.dispatch(UiAction::PropertyColorValue { target: stale_color, color: red }).unwrap();
    assert_eq!(s.filter_trial.as_ref().unwrap().draft().values[0], EffectValue::Color(green), "stale serial ignored");
    let _ = s.discard_trial();

    try_filter(&mut s, "levels");
    s.frame(20, 20).unwrap();
    assert!(s.tonal_histogram.demand, "levels bar demands candidate tonal histogram");
    assert_eq!(s.tonal_histogram.trial_serial, Some(trial_serial(&s)));
    let levels_layer = s.filter_trial.as_ref().unwrap().properties.layer.unwrap();
    s.dispatch(UiAction::Effect { action: EffectAction::SelectPage { layer: levels_layer, page: "red".into() } }).unwrap();
    s.frame(21, 21).unwrap();
    assert_eq!(s.state.tonal_histogram.channel, 1);
    let _ = s.discard_trial();
    s.frame(22, 22).unwrap();
    assert!(!s.tonal_histogram.demand);

    try_filter(&mut s, "selective_color");
    let sc_bar = s.state.settings_bar.as_ref().unwrap().clone();
    let sc_measure = CanvasBarMeasure {
        context: sc_bar.context, label: 0.,
        items: sc_bar.items.iter().map(|i| match i.setting.as_ref().map(|st| st.face) {
            Some(CanvasBarFace::ColorDots) => 340.,
            Some(CanvasBarFace::ColorTrack(_)) => 160.,
            _ => 74.,
        }).collect(),
        completion: vec![36.; sc_bar.completion.len()], more: 36., height: 36., gap: 2., padding: 0.,
    };
    let wide = fit_settings_bar_in(&sc_bar, &sc_measure, 900., false);
    let track_count = |fit: &SettingsBarFit| fit.items.iter().filter(|r| r.id.ends_with("_cyan") || r.id.ends_with("_magenta") || r.id.ends_with("_yellow") || r.id.ends_with("_black")).count();
    assert_eq!(track_count(&wide), 4, "wide desktop lays out 2x2 selective color tracks");
    let narrow = fit_settings_bar_in(&sc_bar, &sc_measure, 300., true);
    assert_eq!(track_count(&narrow), 2, "phone leaves non-fitting selective color tracks out: {:?}", narrow.items);
    assert!(narrow.more.width > 0., "phone selective color bar keeps More");
    assert!(narrow.items.iter().any(|r| r.id == "filter-page" && r.compact), "phone collapses 9 color dots to 1 menu");
    let last_narrow = narrow.completion.last().unwrap();
    assert!(last_narrow.bounds.x + last_narrow.bounds.width <= 300.5);
    let tight = fit_settings_bar_in(&sc_bar, &sc_measure, 220., true);
    assert_eq!(track_count(&tight), 1, "tight width keeps one track and leaves the rest out");
    assert!(tight.more.width > 0., "tight selective color bar keeps More");
    assert!(tight.items.iter().any(|r| r.id == "filter-scope" && r.compact), "tight width collapses scope to 1 menu");
    let last_tight = tight.completion.last().unwrap();
    assert!(last_tight.bounds.x + last_tight.bounds.width <= 220.5);
    let _ = s.discard_trial();

    let paper_before = s.state.settings.new_document.paper.clone();
    try_filter(&mut s, "paper");
    let paper_layer = s.filter_trial.as_ref().unwrap().properties.layer.unwrap();
    let paper_val = EffectValue::Choice(0);
    s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: paper_layer, key: "texture".into(), value: paper_val.clone() } }).unwrap();
    assert_eq!(s.state.settings.new_document.paper, paper_before, "paper edit during trial does not save new_document.paper");
    let _ = s.discard_trial();
    assert_eq!(s.state.settings.new_document.paper, paper_before, "discarding paper trial keeps new_document.paper unchanged");
    try_filter(&mut s, "paper");
    let paper_layer = s.filter_trial.as_ref().unwrap().properties.layer.unwrap();
    s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: paper_layer, key: "texture".into(), value: paper_val } }).unwrap();
    let pserial = trial_serial(&s);
    s.dispatch(UiAction::Effect { action: EffectAction::ApplyTrial { serial: pserial } }).unwrap();
    assert_eq!(s.state.settings.new_document.paper.as_deref(), Some(layer_core::paper::NO_TEXTURE), "✓ saves new_document.paper");

    try_filter(&mut s, "color_lookup");
    let lut_layer = s.filter_trial.as_ref().unwrap().properties.layer.unwrap();
    let lut_epoch = s.filter_trial.as_ref().unwrap().properties.epoch;
    s.dispatch(UiAction::Effect { action: EffectAction::ImportLookup { layer: lut_layer, epoch: lut_epoch } }).unwrap();
    let lut_req = s.state.requests.iter().rev()
        .find_map(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::ImportLookup { .. } }).then_some(r.id))
        .expect("import lookup request");
    let _ = s.discard_trial();
    let lut = Arc::new(layer_core::Lut3d::parse_cube_named(b"LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n", "Test").unwrap());
    assert!(!s.apply_lookup(lut_req, lut).unwrap(), "stale lookup import after trial discard is ignored");
    s.complete_document_request(lut_req, Ok(false)).unwrap();

    try_filter(&mut s, "levels");
    let lv_layer = s.filter_trial.as_ref().unwrap().properties.layer.unwrap();
    let lv_epoch = s.filter_trial.as_ref().unwrap().properties.epoch;
    s.dispatch(UiAction::Effect { action: EffectAction::Calibrate { layer: lv_layer, epoch: lv_epoch, role: layer_core::levels::CalibrationRole::White } }).unwrap();
    assert_eq!(s.eyedropper.calibration.as_ref().and_then(|c| c.trial_serial), Some(trial_serial(&s)));
    let _ = s.discard_trial();
    assert!(s.eyedropper.calibration.is_none(), "discard cancels trial calibration");

    try_filter(&mut s, "curves");
    let cv_layer = s.filter_trial.as_ref().unwrap().properties.layer.unwrap();
    let cv_epoch = s.filter_trial.as_ref().unwrap().properties.epoch;
    s.dispatch(UiAction::Effect { action: EffectAction::TargetCurve { layer: cv_layer, epoch: cv_epoch } }).unwrap();
    assert_eq!(s.targeted_curve.as_ref().and_then(|t| t.trial_serial), Some(trial_serial(&s)));
    let _ = s.discard_trial();
    assert!(s.targeted_curve.is_none(), "discard cancels trial targeted curve");

    try_filter(&mut s, "hue_saturation");
    let hs_entries: Vec<BarEntry> = s.state.settings_bar.as_ref().unwrap().entries.iter()
        .map(|e| BarEntry { id: e.id.clone(), visible: if e.id == "hue" { false } else { e.visible } })
        .collect();
    s.dispatch(UiAction::Customize { action: CustomizationAction::SetBarSettings { key: "filter/hue_saturation".into(), entries: hs_entries } }).unwrap();
    let hs_layer = s.filter_trial.as_ref().unwrap().properties.layer.unwrap();
    s.dispatch(UiAction::Effect { action: EffectAction::SelectPage { layer: hs_layer, page: "reds".into() } }).unwrap();
    assert!(s.state.workspace.layout.bar_settings.get("filter/hue_saturation").is_some_and(|e| e.iter().any(|x| x.id == "hue" && !x.visible)),
        "bar_settings eye override survives page switch");
    let _ = s.discard_trial();

    s.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "brightness_contrast".into() } }).unwrap();
    let custom_handle = s.engine.document().working.occurrence.unwrap();
    let custom_effect = s.engine.document().scene().effect_handle(custom_handle).unwrap();
    let custom_app = s.engine.document().artwork.effects.get(custom_effect).unwrap().clone();
    let mut custom_program = (*custom_app.program).clone();
    custom_program.id = Arc::from("custom_unknown_demo");
    let custom_app = layer_core::authored::EffectApplication::in_composition(
        Arc::new(custom_program),
        custom_app.values,
        s.engine.document().composition(),
    );
    let custom_edit = layer_core::Edit::Batch(
        s.engine.document().effect_edits(vec![
            layer_core::RecordChange::replace(&s.engine.document().artwork.effects, custom_effect, Some(custom_app)).unwrap(),
        ]).unwrap(),
    );
    s.layer_edit(custom_edit).unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::SelectRow { id: occurrence_token(custom_handle), extend: false, toggle: false } }).unwrap();
    assert!(s.has_filter_trial(), "unknown custom EffectProgram opens trial on row tap");
    let cbar = s.state.settings_bar.as_ref().expect("unknown custom program projects settings bar");
    assert!(!cbar.items.iter().any(|i| i.setting.as_ref().is_some_and(|st| st.row == CanvasBarRow::Upper)), "unknown program stays 1-row");
    assert!(cbar.entries.iter().any(|e| e.id == "brightness" && e.item.is_some()));
    let _ = s.discard_trial();

    for preset in [WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        let mut other = session(Platform::Gtk);
        other.mutate_session(|m| m.workspace.layout = preset.layout(Platform::Gtk)).unwrap();
        assert!(!other.state.workspace.layout.fixed_settings());
        assert_eq!(ToolbarControl::Panel { panel: Panel::Adjustments }.drawer_picker_in(false), Some(DrawerPicker::Filters));
        let before = other.engine.document().scene().order().len();
        other.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "gaussian_blur".into() } }).unwrap();
        assert!(!other.has_filter_trial());
        assert_eq!(other.engine.document().scene().order().len(), before + 1);
    }
}

#[test]
fn fresh_trial_curves_contact_key_levels_drag_and_select_page_route_to_trial_editor() {
    let mut s = sketch_session();
    try_filter(&mut s, "curves");
    let _bar = s.state.settings_bar.clone().unwrap();
    let (layer, epoch, occ, curve_key) = {
        let t = s.filter_trial.as_ref().unwrap();
        let key = t.properties.controls.iter().find(|c| matches!(c.kind, PropertyKind::Curve)).unwrap().key.clone();
        (t.properties.layer.unwrap(), t.properties.epoch, t.plan.occurrence, key)
    };
    let curve_points = |s: &UiSession<Recorder>| -> Vec<[f32; 2]> {
        let t = s.filter_trial.as_ref().unwrap();
        match t.candidate.scene().effect(occ).unwrap().value(&curve_key).unwrap() {
            EffectValue::Curve(pts) => pts.clone(),
            other => panic!("expected curve points, got {other:?}"),
        }
    };
    assert_eq!(curve_points(&s).len(), 2);
    let curve_target = crate::CurveEditorTarget::Effect { layer, key: curve_key.clone() };
    let curve_action = |action| UiAction::CurveEditor { target: curve_target.clone(), action };
    let curve_ref = s.test_controls().find_action(ControlSurface::SettingsBar, &curve_action(crate::CurveEditorAction::Reset)).unwrap();
    let cid = UiSession::<Recorder>::test_contact_id(1);
    let down = s.dispatch(ControlInput::down(
        curve_ref,
        cid,
        0,
        curve_action(crate::CurveEditorAction::Contact {
            epoch, phase: ContactPhase::Down, point: [100., 50.], extent: [200., 200.], pick_radius: None, contact: None,
        }),
    )).unwrap();
    assert_eq!(down.regions & (regions::DOCUMENT | regions::LAYOUT), 0);
    let up = s.dispatch(ControlInput::up(
        cid,
        curve_action(crate::CurveEditorAction::Contact {
            epoch, phase: ContactPhase::Up, point: [100., 50.], extent: [200., 200.], pick_radius: None, contact: None,
        }),
    )).unwrap();
    assert_eq!(up.regions & (regions::DOCUMENT | regions::LAYOUT), 0);
    let pts = curve_points(&s);
    assert_eq!(pts.len(), 3, "fresh Curves trial gains a knot before ✓: {pts:?}");
    let mid_y = pts[1][1];
    assert!((mid_y - 0.75).abs() < 0.05, "knot placed off diagonal: {pts:?}");

    let epoch_after = s.filter_trial.as_ref().unwrap().properties.epoch;
    let curve_ref_after = s.test_controls().find_action(ControlSurface::SettingsBar, &curve_action(crate::CurveEditorAction::Reset)).unwrap();
    let key_down = s.dispatch(ControlInput::activate(
        curve_ref_after,
        curve_action(crate::CurveEditorAction::Key {
            epoch: epoch_after, key_event: "ArrowUp".into(), pressed: true, repeat: false, modifiers: Modifiers::default(),
        }),
    )).unwrap();
    let key_up = s.dispatch(ControlInput::activate(
        curve_ref_after,
        curve_action(crate::CurveEditorAction::Key {
            epoch: epoch_after, key_event: "ArrowUp".into(), pressed: false, repeat: false, modifiers: Modifiers::default(),
        }),
    )).unwrap();
    assert_eq!((key_down.regions | key_up.regions) & (regions::DOCUMENT | regions::LAYOUT), 0);
    assert!(curve_points(&s)[1][1] > mid_y, "ArrowUp moves selected knot on fresh trial");

    let page_action = s.test_wrap_control(
        ControlSurface::SettingsBar,
        UiAction::Effect { action: EffectAction::SelectPage { layer, page: "red".into() } },
    ).unwrap();
    let page_change = s.dispatch(page_action).unwrap();
    assert_eq!(page_change.regions & (regions::DOCUMENT | regions::LAYOUT), 0);
    assert_eq!(s.filter_trial.as_ref().unwrap().properties.page.as_deref(), Some("red"));
    let _ = s.discard_trial();

    try_filter(&mut s, "levels");
    let (llayer, locc) = {
        let t = s.filter_trial.as_ref().unwrap();
        (t.properties.layer.unwrap(), t.plan.occurrence)
    };
    let gamma_action = |value: f32| UiAction::Effect {
        action: EffectAction::Set { layer: llayer, key: "gamma".into(), value: EffectValue::Number(value) },
    };
    let gamma_ref = s.test_controls().find_action(ControlSurface::SettingsBar, &gamma_action(1.0)).unwrap();
    let lcid = UiSession::<Recorder>::test_contact_id(2);
    s.dispatch(ControlInput::down(gamma_ref, lcid, 0, gamma_action(1.0))).unwrap();
    s.dispatch(ControlInput::moved(lcid, gamma_action(1.8))).unwrap();
    let lup = s.dispatch(ControlInput::up(lcid, gamma_action(1.8))).unwrap();
    assert_eq!(lup.regions & (regions::DOCUMENT | regions::LAYOUT), 0);
    assert_eq!(s.filter_trial.as_ref().unwrap().candidate.scene().effect(locc).unwrap().value("gamma"), Some(&EffectValue::Number(1.8)));
    let lpage_action = s.test_wrap_control(
        ControlSurface::SettingsBar,
        UiAction::Effect { action: EffectAction::SelectPage { layer: llayer, page: "blue".into() } },
    ).unwrap();
    let lpage = s.dispatch(lpage_action).unwrap();
    assert_eq!(lpage.regions & (regions::DOCUMENT | regions::LAYOUT), 0);
    assert_eq!(s.filter_trial.as_ref().unwrap().properties.page.as_deref(), Some("blue"));
}

#[test]
fn idle_trial_frames_canvas_motion_and_slider_samples_avoid_bar_rebuilds_and_unneeded_histograms() {
    let mut s = sketch_session();
    try_filter(&mut s, "gaussian_blur");
    let layer = s.filter_trial.as_ref().unwrap().properties.layer.unwrap();
    let _context = s.state.settings_bar.as_ref().unwrap().context;
    s.frame(10, 10).unwrap();

    crate::session::test_support::FILTER_BAR_SOURCE_BUILDS.with(|c| c.set(0));
    for tick in 11..31u64 {
        s.frame(tick, tick).unwrap();
    }
    let idle_builds = crate::session::test_support::FILTER_BAR_SOURCE_BUILDS.with(|c| c.get());
    assert_eq!(idle_builds, 0, "trial sitting still for 20 frames builds filter bar 0 times");

    for step in 0..8 {
        let phase = if step == 0 { ContactPhase::Down } else if step == 7 { ContactPhase::Up } else { ContactPhase::Move };
        let _ = s.input(UiInput::Pointer {
            id: 2, kind: PointerKind::Pen, phase, position: [200. + step as f32 * 8., 200.],
            button: PointerButton::Primary, time_ns: 40 + step,
        }).unwrap();
    }
    let pen_builds = crate::session::test_support::FILTER_BAR_SOURCE_BUILDS.with(|c| c.get());
    assert_eq!(pen_builds, 0, "moving pen on canvas during a trial builds filter bar 0 times");

    let num = |value: f64| UiAction::Effect {
        action: EffectAction::Number {
            layer, key: "sigma".into(), operation: NumericOperation::Value { value },
        },
    };
    let sigma_ref = s.test_controls().find_action(ControlSurface::SettingsBar, &num(0.0)).unwrap();
    let scid = UiSession::<Recorder>::test_contact_id(1);
    s.dispatch(ControlInput::down(sigma_ref, scid, 0, num(4.0))).unwrap();
    s.frame(60, 60).unwrap();
    crate::session::test_support::FILTER_BAR_SOURCE_BUILDS.with(|c| c.set(0));
    s.dispatch(ControlInput::moved(scid, num(11.0))).unwrap();
    s.frame(61, 61).unwrap();
    let sample_builds = crate::session::test_support::FILTER_BAR_SOURCE_BUILDS.with(|c| c.get());
    assert!(sample_builds <= 1, "one slider sample builds bar at most once (got {sample_builds})");
    let sigma_val = s.state.settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
        ToolOption::Property { control, .. } if control.key == "sigma" => Some(control.value.clone()),
        _ => None,
    });
    assert_eq!(sigma_val, Some(EffectValue::Number(11.0)), "patched bar carries live slider value");
    s.dispatch(ControlInput::up(scid, num(11.0))).unwrap();
    let _ = s.discard_trial();

    try_filter(&mut s, "curves");
    s.frame(70, 70).unwrap();
    assert!(!s.tonal_histogram.demand, "Curves trial bar does not demand tonal histogram");
    let _ = s.discard_trial();

    try_filter(&mut s, "levels");
    s.frame(71, 71).unwrap();
    assert!(s.tonal_histogram.demand, "visible Levels plot demands tonal histogram");
    let hidden_levels: Vec<BarEntry> = s.state.settings_bar.as_ref().unwrap().entries.iter()
        .map(|e| BarEntry { id: e.id.clone(), visible: if e.id == "filter-levels" { false } else { e.visible } })
        .collect();
    s.dispatch(UiAction::Customize { action: CustomizationAction::SetBarSettings { key: "filter/levels".into(), entries: hidden_levels } }).unwrap();
    s.frame(72, 72).unwrap();
    assert!(!s.tonal_histogram.demand, "hiding Levels plot stops histogram demand");
}

#[test]
fn levels_bar_model_round_trips_midpoint_at_limits_and_respects_marker_enable() {
    use crate::{ColorDotRole, LevelsBarModel, LevelsMarker, LevelsMarkerRole};
    let make = |black, gamma, white| LevelsBarModel {
        layer: 7,
        epoch: 1,
        trial_serial: Some(2),
        black: LevelsMarker { key: "black".into(), label: "Black".into(), value: black, min: 0.0, max: 1.0, enabled: true },
        gamma: LevelsMarker { key: "gamma".into(), label: "Midtones".into(), value: gamma, min: 0.1, max: 10.0, enabled: true },
        white: LevelsMarker { key: "white".into(), label: "White".into(), value: white, min: 0.0, max: 1.0, enabled: true },
    };
    for (black, white) in [(0.0, 1.0), (0.2, 0.8)] {
        for gamma in [0.1_f32, 0.5, 1.0, 2.5, 10.0] {
            let model = make(black, gamma, white);
            let pos = model.marker_positions();
            assert!((pos[0] - black).abs() < 1e-6);
            assert!((pos[2] - white).abs() < 1e-6);
            let round = model.value_for_position(LevelsMarkerRole::Gamma, pos[1]);
            assert!((round - gamma).abs() < 1e-3, "black={black} white={white} gamma={gamma} -> {round}");
        }
    }
    let mid = make(0.2, 1.0, 0.8);
    assert!((mid.value_for_position(LevelsMarkerRole::Black, 0.95) - 0.79).abs() < 1e-5, "black keeps 0.01 gap");
    assert!((mid.value_for_position(LevelsMarkerRole::White, 0.05) - 0.21).abs() < 1e-5, "white keeps 0.01 gap");
    assert_eq!(mid.summary(), "0.20 · 1.00 · 0.80");

    let mut partial = make(0.0, 1.0, 1.0);
    partial.gamma.enabled = false;
    assert_ne!(partial.pick_marker(0.5), Some(LevelsMarkerRole::Gamma), "disabled gamma marker is skipped");
    partial.black.enabled = false;
    assert_eq!(partial.pick_marker(0.0), Some(LevelsMarkerRole::White), "only enabled marker is picked");
    partial.white.enabled = false;
    assert!(!partial.enabled());
    assert_eq!(partial.pick_marker(0.5), None);

    let mut s = sketch_session();
    try_filter(&mut s, "hue_saturation");
    let hs_dots = s.state.settings_bar.as_ref().unwrap().items.iter()
        .find(|i| i.setting_id() == Some("filter-page"))
        .unwrap();
    assert_eq!(hs_dots.color_dot_role(0), ColorDotRole::Spectrum);
    assert_eq!(hs_dots.color_dot_role(1), ColorDotRole::Red);
    let _ = s.discard_trial();

    try_filter(&mut s, "levels");
    let lv_dots = s.state.settings_bar.as_ref().unwrap().items.iter()
        .find(|i| i.setting_id() == Some("filter-page"))
        .unwrap();
    assert_eq!(lv_dots.color_dot_role(0), ColorDotRole::Tone);
    assert_eq!(lv_dots.color_dot_role(1), ColorDotRole::Red);
}

#[test]
fn filter_bar_cancel_button_discards_closes_list_and_checks_serial() {
    let mut s = sketch_session();
    let adj_id = s.state.workspace.layout.header.entries()
        .find(|t| t.item == HeaderItem::Tool { control: ToolbarControl::Panel { panel: Panel::Adjustments } })
        .expect("Filters header button").id;
    s.dispatch(UiAction::MeasureHeader {
        height: 60.,
        items: vec![HeaderItemBounds { id: adj_id, bounds: Bounds { x: 80., y: 0., width: 40., height: 60. } }], menu: None,
    }).unwrap();
    s.dispatch(UiAction::ActivateHeaderItem { id: adj_id }).unwrap();
    assert_eq!(s.state.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Filters));

    let before_layers = s.state.layers.len();
    let before_can_undo = s.command(CommandId::Undo).enabled;
    let before_rev = s.engine.document().revision;
    try_filter(&mut s, "gaussian_blur");
    let serial = trial_serial(&s);
    let trial_layer = s.filter_trial.as_ref().unwrap().properties.layer.unwrap();
    s.dispatch(UiAction::Effect {
        action: EffectAction::Set { layer: trial_layer, key: "sigma".into(), value: EffectValue::Number(12.0) },
    }).unwrap();

    let bar = s.state.settings_bar.as_ref().unwrap().clone();
    assert_eq!(
        bar.completion.iter().filter_map(|i| i.setting_id()).collect::<Vec<_>>(),
        vec!["filter-cancel", "filter-apply"]
    );
    assert!(bar.completion[0].separated && !bar.completion[1].separated);
    let measure = CanvasBarMeasure {
        context: bar.context, label: 0.,
        items: vec![120.; bar.items.len()],
        completion: vec![36.; bar.completion.len()],
        more: 36., height: 36., gap: 2., padding: 0.,
    };
    let fit = fit_settings_bar_in(&bar, &measure, 800., false);
    assert_eq!(fit.completion.len(), 2);
    let cancel_gap = fit.completion[0].bounds.x - (fit.more.x + fit.more.width);
    let apply_gap = fit.completion[1].bounds.x - (fit.completion[0].bounds.x + fit.completion[0].bounds.width);
    assert!((cancel_gap - (2. + TOOLBAR_DIVIDER_SIZE + 2.)).abs() < 1e-3, "divider gap left of ✕: {cancel_gap}");
    assert!((apply_gap - 2.).abs() < 1e-3, "no divider between ✕ and ✓: {apply_gap}");

    s.dispatch(UiAction::Effect { action: EffectAction::DiscardTrial { serial: serial + 99 } }).unwrap();
    assert!(s.has_filter_trial(), "stale serial leaves trial active");
    assert_eq!(s.state.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Filters), "stale serial leaves Filters list open");

    s.dispatch(UiAction::Effect { action: EffectAction::DiscardTrial { serial } }).unwrap();
    assert!(!s.has_filter_trial(), "✕ ends filter trial");
    assert!(s.state.customization.drawer.is_none(), "✕ closes Filters list");
    assert!(s.state.brush_settings.is_none(), "✕ closes anchored picker state");
    assert_eq!(s.state.layers.len(), before_layers, "✕ adds no Layers row");
    assert_eq!(s.command(CommandId::Undo).enabled, before_can_undo, "✕ leaves undo history unchanged");
    assert_eq!(s.engine.document().revision, before_rev, "✕ restores drawing revision");

    let mut phone = sketch_session();
    phone.set_viewport([390., 844.], [390, 844]).unwrap();
    phone.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }).unwrap();
    assert_eq!(phone.state.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Filters));
    try_filter(&mut phone, "gaussian_blur");
    let pserial = trial_serial(&phone);
    phone.dispatch(UiAction::Effect { action: EffectAction::DiscardTrial { serial: pserial } }).unwrap();
    assert!(!phone.has_filter_trial());
    assert!(phone.state.customization.drawer.is_none(), "✕ closes phone Filters list");
}

#[test]
fn paint_and_photo_filters_panel_tries_on_drawing_on_desktop_and_phone() {
    for preset in [WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        for is_phone in [false, true] {
            let mut s = session(Platform::Gtk);
            s.mutate_session(|m| m.workspace.layout = preset.layout(Platform::Gtk)).unwrap();
            s.state.phone.preset = preset;
            let vp = if is_phone { [390., 844.] } else { [1366., 1024.] };
            s.set_viewport(vp, [vp[0] as u32, vp[1] as u32]).unwrap();
            assert!(!s.state.workspace.layout.fixed_settings());
            assert_eq!(s.phone_layout().is_some(), is_phone);

            let before_doc = s.engine.document().clone();
            let before_layers = s.state.layers.len();
            let before_undo = s.engine.undo_len();
            let paint_handle = s.engine.document().working.occurrence.unwrap();

            let choice_action = if is_phone {
                s.dispatch(UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }).unwrap();
                assert_eq!(s.state.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Filters));
                s.dispatch(UiAction::BrushLibrary {
                    action: BrushLibraryAction::SetSearch { query: "Gaussian Blur".into() },
                }).unwrap();
                let view = s.build_drawer_picker_view(DrawerPicker::Filters, DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Sheet });
                view.rows.iter().find(|r| r.key == DrawerPickerRowKey::Filter { id: "gaussian_blur".into() })
                    .expect("phone Filters picker Gaussian Blur row")
                    .item.action.clone()
            } else {
                s.state.adjustments.iter().find(|c| c.id.as_ref() == "gaussian_blur")
                    .expect("desktop Filters panel Gaussian Blur choice")
                    .action.clone()
            };
            assert!(matches!(choice_action, UiAction::Effect { action: EffectAction::TryFilter { .. } }));
            s.dispatch(choice_action).unwrap();

            assert!(s.has_filter_trial(), "{preset:?} phone={is_phone}: starts try");
            assert_eq!(s.state.layers.len(), before_layers, "{preset:?} phone={is_phone}: adds no layer");
            assert_eq!(s.state.filter_picker.selected.as_deref(), Some("gaussian_blur"));
            let bar = s.state.settings_bar.as_ref().expect("filter settings bar shown");
            assert_eq!(bar.key.as_deref(), Some("filter/gaussian_blur"));
            assert_eq!(bar.completion.iter().filter_map(|i| i.setting_id()).collect::<Vec<_>>(), vec!["filter-cancel", "filter-apply"]);

            let rev_before_slide = s.filter_trial.as_ref().unwrap().candidate.revision;
            let trial_layer = s.filter_trial.as_ref().unwrap().properties.layer.unwrap();
            let sigma_edit = s.test_wrap_control(
                ControlSurface::SettingsBar,
                UiAction::Effect { action: EffectAction::Set { layer: trial_layer, key: "sigma".into(), value: EffectValue::Number(14.0) } },
            ).unwrap();
            s.dispatch(sigma_edit).unwrap();
            assert!(s.filter_trial.as_ref().unwrap().candidate.revision > rev_before_slide, "slider changes preview picture");
            assert_eq!(s.engine.document().revision, before_doc.revision, "live doc stays untouched while trying");

            invoke(&mut s, CommandId::ZenMode);
            assert!(s.state.workspace.zen_mode || s.state.phone.hidden);
            assert!(s.state.settings_bar.is_none(), "{preset:?} phone={is_phone}: zen hides filter bar");
            invoke(&mut s, CommandId::ZenMode);
            assert!(!s.state.workspace.zen_mode && !s.state.phone.hidden);
            assert!(s.state.settings_bar.is_some(), "exiting zen restores filter bar");

            let serial = trial_serial(&s);
            s.dispatch(UiAction::Effect { action: EffectAction::DiscardTrial { serial } }).unwrap();
            assert!(!s.has_filter_trial());
            assert_live_artwork_eq(s.engine.document(), &before_doc);
            assert_eq!(s.state.layers.len(), before_layers);
            assert_eq!(s.engine.undo_len(), before_undo);

            s.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }).unwrap();
            assert!(s.has_filter_trial());
            let esc = s.input(UiInput::Key {
                latin: None, key: "Escape".into(), pressed: true, repeat: false,
                modifiers: Modifiers::default(), editing: false, divider: None,
            }).unwrap();
            assert!(esc.handled);
            assert!(!s.has_filter_trial(), "Escape discards try");
            assert_live_artwork_eq(s.engine.document(), &before_doc);
            assert_eq!(s.state.layers.len(), before_layers);
            assert_eq!(s.engine.undo_len(), before_undo);

            s.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }).unwrap();
            let trial_layer = s.filter_trial.as_ref().unwrap().properties.layer.unwrap();
            s.dispatch(UiAction::Effect {
                action: EffectAction::Set { layer: trial_layer, key: "sigma".into(), value: EffectValue::Number(10.0) },
            }).unwrap();
            let serial = trial_serial(&s);
            apply_trial(&mut s, serial).unwrap();
            assert!(!s.has_filter_trial());
            assert_eq!(s.engine.undo_len(), before_undo + 1, "Apply records one undo step");
            let applied = s.engine.document().working.occurrence.unwrap();
            assert_eq!(s.engine.document().scene().effect_owner(applied), Some(paint_handle));
            assert_eq!(s.engine.document().scene().effect(applied).unwrap().value("sigma"), Some(&EffectValue::Number(10.0)));
            invoke(&mut s, CommandId::Undo);
            assert_live_artwork_eq(s.engine.document(), &before_doc);

            if !is_phone {
                let menu_layers_before = s.state.layers.len();
                s.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "curves".into() } }).unwrap();
                assert!(!s.has_filter_trial());
                assert_eq!(s.state.layers.len(), menu_layers_before + 1, "Filter menu Insert still adds a filter layer");
                let fx = s.engine.document().working.occurrence.unwrap();
                layer(&mut s, LayerAction::SelectRow { id: occurrence_token(fx), extend: false, toggle: false });
                assert!(!s.has_filter_trial(), "selecting an existing filter layer in {preset:?} keeps Properties unchanged");
                assert_eq!(s.state.layer_properties.layer, Some(occurrence_token(fx)));
            }
        }
    }
}

#[test]
fn posterize_slider_puts_ten_levels_at_the_middle_of_its_track() {
    let mut s = sketch_session();
    try_filter(&mut s, "posterize");
    let numeric = s.state.settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
        ToolOption::Property { control, .. } if control.key == "levels" => match &control.kind {
            crate::PropertyKind::Number { numeric } => Some(numeric.clone()),
            _ => None,
        },
        _ => None,
    }).unwrap();
    assert_eq!(numeric.kind, crate::NumericKind::Slider);
    let at = |position: f64| numeric.resolve(6., crate::NumericOperation::Position { position }).unwrap().value;
    let fill = |levels: f64| numeric.resolve(levels, crate::NumericOperation::Format).unwrap().fill;
    assert_eq!([0., 0.5, 1.].map(at), [2., 10., 256.]);
    assert!((fill(10.) - 0.5).abs() < 1e-9);
    assert!(fill(3.) > 0.2 && fill(6.) > 0.35, "small counts get room: 3 at {}, 6 at {}", fill(3.), fill(6.));
    let _ = s.discard_trial();
}

#[test]
fn enter_accepts_every_open_try_as_its_check_mark_does() {
    let text_try = |command| {
        let mut s = finished_text("Sea house", TextFlow::Horizontal);
        invoke(&mut s, command);
        pull_handle(&mut s, 0, [6., -14.]);
        s
    };
    let simplify_try = || {
        let (mut s, _) = shaky_line_session();
        invoke(&mut s, CommandId::SimplifyPaths);
        set_simplify(&mut s, 0.6);
        s
    };
    let filter_try = || {
        let mut s = finished_text("Sea house", TextFlow::Horizontal);
        try_filter(&mut s, "gaussian_blur");
        s
    };
    let kept = |s: &UiSession<Recorder>| {
        let scene = s.engine.document().scene();
        scene.order().iter().map(|&layer| (scene.occurrence(layer).unwrap().kind(), scene.vector_layer(layer).map(|object| {
            object.records().map(|(_, record)| (record.path().map(|path| path.geometry.anchor_count()), format!("{:?}", record.text().map(|text| &text.steps)))).collect::<Vec<_>>()
        }))).collect::<Vec<_>>()
    };
    let check_mark = |s: &UiSession<Recorder>| match (&s.filter_trial, &s.vector_simplify, &s.text_shape) {
        (Some(trial), ..) => UiAction::Effect { action: EffectAction::ApplyTrial { serial: trial.serial } },
        (_, Some(draft), _) => UiAction::SimplifyPaths { id: draft.id, action: SimplifyPathsAction::Apply },
        (.., draft) => UiAction::TextShape { id: draft.as_ref().unwrap().id, action: TextShapeAction::Apply },
    };
    let tries: [(&str, &dyn Fn() -> UiSession<Recorder>); 4] =
        [("Bend", &|| text_try(CommandId::BendText)), ("Distort", &|| text_try(CommandId::DistortText)), ("Simplify", &simplify_try), ("a filter", &filter_try)];
    for (what, start) in tries {
        let (mut by_key, mut by_check) = (start(), start());
        let (steps, before) = (by_key.engine.undo_len(), kept(&by_key));
        assert!(by_key.published_command(CommandId::ApplyTransform).enabled, "{what}: menus and the shortcut list offer it");
        key(&mut by_key, "Enter", true, false, true);
        key(&mut by_key, "Enter", false, false, true);
        assert!(by_key.trying() && by_key.engine.undo_len() == steps, "{what}: a text field keeps its own Enter");
        assert!(key(&mut by_key, "Enter", true, false, false).handled);
        key(&mut by_key, "Enter", false, false, false);
        let done = check_mark(&by_check);
        by_check.dispatch(done).unwrap();
        assert!(!by_key.trying() && !by_key.typing.open(), "{what}: Enter closes the try and starts nothing else");
        assert_eq!((by_key.engine.undo_len(), by_check.engine.undo_len()), (steps + 1, steps + 1), "{what}");
        assert_ne!(kept(&by_key), before, "{what}");
        assert_eq!(kept(&by_key), kept(&by_check), "{what}: Enter keeps what the check mark keeps");
        assert!(!by_key.published_command(CommandId::ApplyTransform).enabled, "{what}: nothing is left to accept");
    }
}

#[test]
fn trying_a_filter_with_selected_vector_paths_shows_the_filter_action_bar() {
    for (what, mut s) in [
        ("path", shaky_line_session().0),
        ("text", finished_text("Sea house", TextFlow::Horizontal)),
    ] {
        assert_eq!(
            s.state.canvas_bar.as_ref().map(|b| b.context.kind),
            Some(CanvasBarKind::VectorPaths),
            "{what}: VectorPaths bar is open before trying a filter"
        );
        try_filter(&mut s, "gaussian_blur");
        assert!(s.has_filter_trial(), "{what}: filter trial starts");
        assert!(
            s.state.canvas_bar.is_none(),
            "{what}: VectorPaths bar hides while trying a filter"
        );
        let bar = s
            .state
            .settings_bar
            .as_ref()
            .unwrap_or_else(|| panic!("{what}: filter action bar shown"));
        assert_eq!(bar.key.as_deref(), Some("filter/gaussian_blur"), "{what}");
        assert_eq!(
            bar.completion.iter().filter_map(|i| i.setting_id()).collect::<Vec<_>>(),
            vec!["filter-cancel", "filter-apply"],
            "{what}"
        );
        let serial = trial_serial(&s);
        s.dispatch(UiAction::Effect { action: EffectAction::DiscardTrial { serial } }).unwrap();
        assert!(!s.has_filter_trial(), "{what}: trial discarded");
        assert_eq!(
            s.state.canvas_bar.as_ref().map(|b| b.context.kind),
            Some(CanvasBarKind::VectorPaths),
            "{what}: VectorPaths bar returns after discarding filter trial"
        );
    }
}

#[test]
fn clock_owner_3_trial_new_effect_scope_change_and_apply_keep_phase() {
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(WorkspaceState {
            layout: WorkspacePreset::Painter.layout(Platform::Gtk),
            ..WorkspaceState::default()
        }),
    })
    .unwrap();
    s.set_viewport([1280., 800.], [1280, 800]).unwrap();
    try_filter(&mut s, "domain_warp");
    set_trial_value(&mut s, "animate", EffectValue::Toggle(true)).unwrap();
    set_trial_value(&mut s, "speed", EffectValue::Number(1.)).unwrap();
    let serial = trial_serial(&s);
    let trial_id = {
        let trial = s.filter_trial.as_ref().unwrap();
        trial.candidate.artwork.effects.id(trial.plan.effect).unwrap()
    };
    s.frame(1_000_000_000, 1_000_000_000).unwrap();
    s.frame(3_000_000_000, 3_000_000_000).unwrap();
    set_trial_value(&mut s, "speed", EffectValue::Number(2.)).unwrap();
    s.frame(3_000_000_000, 3_000_000_000).unwrap();
    s.frame(4_000_000_000, 4_000_000_000).unwrap();

    set_trial_scope(&mut s, FilterScope::WholeImage).unwrap();
    let scope_id = {
        let trial = s.filter_trial.as_ref().unwrap();
        trial.candidate.artwork.effects.id(trial.plan.effect).unwrap()
    };
    assert_eq!(scope_id, trial_id, "scope change must keep the trial effect's PortableId");
    s.frame(5_000_000_000, 5_000_000_000).unwrap();

    apply_trial(&mut s, serial).unwrap();
    let committed_occ = s.engine.document().working.occurrence.unwrap();
    let committed_h = s.engine.document().scene().effect_handle(committed_occ).unwrap();
    assert_eq!(s.engine.document().artwork.effects.id(committed_h), Some(trial_id), "Apply must keep the trial effect's PortableId");

    let before_next = s.capture_artwork().unwrap();
    let phase_before = before_next.output().context.phases.iter().find(|(h, _)| *h == committed_h).map(|(_, p)| *p);
    assert_eq!(phase_before, Some(6.), "capture right after Apply keeps phase 6.0 without jumping to elapsed*speed=8.0");
    s.frame(6_000_000_000, 6_000_000_000).unwrap();
    let after_next = s.capture_artwork().unwrap();
    let phase_after = after_next.output().context.phases.iter().find(|(h, _)| *h == committed_h).map(|(_, p)| *p);
    assert_eq!(phase_after, Some(8.));
}

#[test]
fn clock_owner_4_duplicate_at_phase_4_stopped_and_moving() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280., 800.], [1280, 800]).unwrap();
    insert_effect(&mut s, "domain_warp");
    let moving_occ = s.engine.document().working.occurrence.unwrap();
    s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: occurrence_token(moving_occ), key: "animate".into(), value: EffectValue::Toggle(true) } }).unwrap();
    s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: occurrence_token(moving_occ), key: "speed".into(), value: EffectValue::Number(1.) } }).unwrap();
    s.frame(1_000_000_000, 1_000_000_000).unwrap();
    s.frame(3_000_000_000, 3_000_000_000).unwrap();
    s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: occurrence_token(moving_occ), key: "speed".into(), value: EffectValue::Number(2.) } }).unwrap();
    s.frame(3_000_000_000, 3_000_000_000).unwrap();
    s.frame(4_000_000_000, 4_000_000_000).unwrap();

    layer(&mut s, LayerAction::DuplicateSelected);
    let dup_moving_occ = s.engine.document().working.occurrence.unwrap();
    let dup_moving_h = s.engine.document().scene().effect_handle(dup_moving_occ).unwrap();
    let before = s.capture_artwork().unwrap();
    assert_eq!(before.output().context.phases.iter().find(|(h, _)| *h == dup_moving_h).map(|(_, p)| *p), Some(4.));
    s.frame(5_000_000_000, 5_000_000_000).unwrap();
    let after = s.capture_artwork().unwrap();
    assert_eq!(after.output().context.phases.iter().find(|(h, _)| *h == dup_moving_h).map(|(_, p)| *p), Some(6.));

    s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: occurrence_token(moving_occ), key: "speed".into(), value: EffectValue::Number(0.) } }).unwrap();
    s.frame(5_000_000_000, 5_000_000_000).unwrap();
    layer(&mut s, LayerAction::SelectRow { id: occurrence_token(moving_occ), extend: false, toggle: false });
    layer(&mut s, LayerAction::DuplicateSelected);
    let dup_stopped_occ = s.engine.document().working.occurrence.unwrap();
    let dup_stopped_h = s.engine.document().scene().effect_handle(dup_stopped_occ).unwrap();
    assert_eq!(s.capture_artwork().unwrap().output().context.phases.iter().find(|(h, _)| *h == dup_stopped_h).map(|(_, p)| *p), Some(6.));
    s.frame(8_000_000_000, 8_000_000_000).unwrap();
    assert_eq!(s.capture_artwork().unwrap().output().context.phases.iter().find(|(h, _)| *h == dup_stopped_h).map(|(_, p)| *p), Some(6.));
}
