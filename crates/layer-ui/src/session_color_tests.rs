// Included in session::tests, using the protocol recorder (no simulated pixels).
#[test]
fn fresh_sessions_use_gray_paint_and_restore_remembered_colors() {
    use layer_core::color::{RgbColor, RgbSpace};
    let default = RgbColor::new(RgbSpace::Srgb, [46. / 255., 46. / 255., 46. / 255., 1.]).unwrap();
    let remembered = RgbColor::new(RgbSpace::DisplayP3, [0.8, 0.2, 0.4, 1.]).unwrap();
    for platform in Platform::ALL {
        let mut s = session(platform);
        for theme in [Theme::Light, Theme::Dark] {
            s.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
            assert_eq!(s.state.colors.definition(), default, "{platform:?} {theme:?}");
            assert_eq!(s.state.colors.view().definition, default);
            assert_eq!(s.state.brush.color, default.rgba);
            assert_eq!(s.state.colors.readout_text()[0], "30%");
        }
        let hue = s.state.colors.components()[0];
        s.dispatch(UiAction::Color { action: ColorAction::QuickColor { white: false } }).unwrap();
        assert_eq!(s.state.colors.components()[0], hue);
        s.dispatch(UiAction::Color { action: ColorAction::Definition { color: remembered } }).unwrap();
        let saved = serde_json::to_string(&s.editing_state()).unwrap();
        let mut restored = session(platform);
        restored.restore_editing(serde_json::from_str(&saved).unwrap()).unwrap();
        assert_eq!(restored.state.colors.definition(), remembered);
        assert_eq!(restored.state.colors.view().definition, remembered);
        assert_eq!(restored.engine.configured_brush().color_rgba_linear, remembered.linear_in(RgbSpace::Srgb).unwrap());
    }
}

#[test]
fn current_color_context_keeps_hdr_motion_and_restore_on_the_same_base() {
    use layer_core::color::SampleDepth;
    let mut document = Document::new(layer_core::PortableId::random(), 32, 32, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = SampleDepth::F32;
    let mut s = UiSession::new(Recorder { color: document.composition().color, ..Default::default() }, document, [32, 32], Platform::Gtk).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::HdrIntensity { stops: 1. } }).unwrap();
    let context = s.color_edit_context();
    let original = s.state.colors.definition();
    let base = s.state.colors.picker_base();
    let background = s.state.colors.background;
    let checkpoint = s.engine.checkpoint();
    s.dispatch(UiAction::ColorEdit { context, action: ColorAction::HdrIntensity { stops: 3. } }).unwrap();
    assert_ne!(s.state.colors.definition(), original);
    assert_eq!(s.state.colors.hdr_intensity(), 3.);
    assert_eq!(s.state.colors.picker_base(), base);
    assert!(s.color_edit_context() == context);
    s.dispatch(UiAction::ColorEdit { context, action: ColorAction::HdrIntensity { stops: 1. } }).unwrap();
    assert_eq!(s.state.colors.definition(), original);
    assert_eq!(s.state.colors.hdr_intensity(), 1.);
    assert_eq!(s.state.colors.picker_base(), base);
    assert_eq!(s.state.colors.background, background);
    assert_eq!(s.engine.checkpoint(), checkpoint);
}

#[test]
fn a_wheel_contact_from_transparent_keeps_editing_the_remembered_paint_slot() {
    for slot in [ColorSlot::Foreground, ColorSlot::Background] {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::Color { action: ColorAction::Select { slot } }).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Transparent } }).unwrap();
        let context = s.color_wheel_context();
        let other = if slot == ColorSlot::Foreground { s.state.colors.background } else { s.state.colors.foreground };
        let checkpoint = s.engine.checkpoint();
        for point in [[92., 62.], [58., 88.]] {
            let before = s.state.colors.definition();
            s.dispatch(UiAction::ColorEdit { context, action: ColorAction::PickWheel { part: ColorWheelPart::Field, point, size: 160. } }).unwrap();
            assert_eq!(s.state.colors.slot, slot);
            assert_ne!(s.state.colors.definition(), before, "{slot:?} {point:?}");
            assert!(s.color_wheel_context() == context);
            assert_eq!(if slot == ColorSlot::Foreground { s.state.colors.background } else { s.state.colors.foreground }, other);
        }
        assert_eq!(s.engine.checkpoint(), checkpoint);
    }
}

#[test]
fn old_color_contacts_cannot_retarget_a_wheel_edit() {
    let action = ColorAction::PickWheel { part: ColorWheelPart::Field, point: [92., 62.], size: 160. };
    for target in ["shape", "slot", "document", "activation", "quick_mask", "saved_mask"] {
        let mut s = session(Platform::Gtk);
        if target == "saved_mask" { invoke(&mut s, CommandId::QuickMask); }
        let context = s.color_edit_context();
        match target {
            "shape" => { s.dispatch(UiAction::Color { action: ColorAction::Shape { shape: ColorShape::Square } }).unwrap(); }
            "slot" => { s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap(); }
            "document" => { s = session(Platform::Gtk); }
            "activation" => {
                let mut next = session(Platform::Gtk);
                next.inherit_window_state(&s).unwrap();
                s = next;
            }
            "quick_mask" => { invoke(&mut s, CommandId::QuickMask); }
            "saved_mask" => { invoke(&mut s, CommandId::SaveSelectionLayer); }
            _ => unreachable!(),
        }
        assert!(s.color_edit_context() != context, "{target}");
        let mut changed = s.state.display_colors().clone();
        changed.apply(action.clone()).unwrap();
        assert_ne!(&changed, s.state.display_colors(), "{target} must exercise a changing wheel action");
        let artwork_colors = s.state.colors.clone();
        let mask_colors = s.selection_masks.colors.clone();
        let checkpoint = s.engine.checkpoint();
        let change = s.dispatch(UiAction::ColorEdit { context, action: action.clone() }).unwrap();
        assert_eq!(change.regions, 0, "{target}");
        assert!(!change.canvas_wake, "{target}");
        assert_eq!(s.state.colors, artwork_colors, "{target}");
        assert_eq!(s.selection_masks.colors, mask_colors, "{target}");
        assert_eq!(s.engine.checkpoint(), checkpoint, "{target}");
    }
}

#[test]
fn tone_preview_survives_edits_but_not_document_replacement() {
    use crate::proof_workflow::ToneKey;
    use layer_core::color::{SampleDepth,hdr::SdrRendition};
    let mut document=Document::new(layer_core::PortableId::random(),32,32, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }); document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth=SampleDepth::F32;
    let make = || UiSession::new(Recorder {color:document.composition().color,..Default::default()},document.clone(),[32,32], Platform::Gtk).unwrap();
    let mut s=make();
    let original=ToneKey::current(&s).unwrap();
    s.dispatch(UiAction::Invoke {command:CommandId::AddLayer}).unwrap();
    let edited=ToneKey::current(&s).unwrap();
    assert!(edited != original && original.can_preview(&edited));
    s.edit_sdr_rendition(ContactPhase::Down,SdrRendition {exposure:2.,..Default::default()}).unwrap();
    assert!(ToneKey::current(&s).unwrap() == edited,"appearance changes reuse exact analysis");
    s.edit_sdr_rendition(ContactPhase::Cancel, SdrRendition::default()).unwrap();
    let mut replacement=make();
    replacement.inherit_window_state(&s).unwrap();
    let replacement=ToneKey::current(&replacement).unwrap();
    assert!(!original.can_preview(&replacement),"same-size replacement must reject old illumination");
}

#[test]
fn print_panel_first_use_has_no_target_and_off_rejects_late_publication() {
    use crate::proof_workflow::{proof_form,ProofPreparation};
    use layer_core::color::{ColorProfile,ProofRecipe,RgbSpace};
    let mut s=session(Platform::Gtk);
    let before=s.engine.checkpoint();
    let form=proof_form(&s);
    assert!(form["print_settings"]["profile"].is_null());
    assert_eq!(form["print_settings"]["simulation"],"black_ink");
    assert_eq!(form["print_controls"].as_array().unwrap().iter().map(|v|v["label"].as_str().unwrap()).collect::<Vec<_>>(),["Profile","Simulate","Intent","Black point compensation","Gamut warning"]);
    s.select_proof_mode(ProofMode::Print).unwrap();
    let job=ProofPreparation::panel(&s,ProofRecipe::new("sRGB".into(),ColorProfile::Builtin(RgbSpace::Srgb))).unwrap();
    job.validate(&s).unwrap();
    s.select_proof_mode(ProofMode::Off).unwrap();
    assert!(job.apply(&mut s,true).is_err());
    assert_eq!(s.engine.checkpoint(),before);
    assert!(s.engine.document().output().proof.is_none());
}

#[test]
fn portable_proof_workflow_preserves_original_before_history_and_rejects_stale_jobs() {
    use crate::proof_workflow::{ProofPreparation, ProofView};
    use layer_core::color::{ColorProfile, ProofRecipe, RgbSpace};
    for platform in [Platform::Web, Platform::Android, Platform::Mac, Platform::Ios, Platform::Windows] {
        let mut s = session(platform);
        let bytes = layer_color::profile_bytes(&ColorProfile::Builtin(RgbSpace::DisplayP3)).unwrap();
        let original = ProofRecipe::new("Embedded P3".into(), ColorProfile::Icc(bytes.clone().into()));
        s.set_proof_recipe(Some(original.clone())).unwrap();
        let work = s.saving_work();
        s.files.saving = crate::session::saving::Saving::begin(&work, crate::BeginSource::Clean, false);
        s.refresh_file_state();
        s.dispatch(UiAction::Invoke { command: CommandId::SoftProofSetup }).unwrap();
        let id = s.state.requests.last().unwrap().id;
        let replacement = ProofRecipe::new("sRGB".into(), ColorProfile::Builtin(RgbSpace::Srgb));
        let job = ProofPreparation::begin(&s, Some(id), Some(replacement.clone())).unwrap();
        assert_eq!(job.preservation(), Some(bytes.as_slice()));
        let checkpoint = s.engine.checkpoint();
        assert!(job.apply(&mut s, false).is_err());
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert_eq!(s.engine.document().output().proof, Some(original.clone()));
        let form = crate::proof_workflow::proof_form(&s);
        assert_eq!(form["document_profile"]["name"], "Embedded P3");
        // Cancel rejects a late result and has not mutated the original.
        s.dispatch(UiAction::CompleteRequest { id, error: None }).unwrap();
        assert!(job.apply(&mut s, true).is_err());
        assert_eq!(s.engine.checkpoint(), checkpoint);
        s.dispatch(UiAction::Invoke { command: CommandId::SoftProofSetup }).unwrap();
        let id = s.state.requests.last().unwrap().id;
        let job = ProofPreparation::begin(&s, Some(id), Some(replacement.clone())).unwrap();
        job.apply(&mut s, true).unwrap();
        assert_eq!(s.engine.document().output().proof, Some(replacement));
        assert!(s.state.soft_proof && s.state.document_file.modified);
        assert!(job.validate(&s).is_err());
        let mut view = ProofView::default();
        assert!(view.observe(&s).needed);
        let prepare = ProofPreparation::begin(&s, None, None).unwrap();
        view.fail(&s, &prepare, "Unavailable profile".into());
        assert!(!view.observe(&s).needed);
        assert_eq!(view.observe(&s).text, "Proof unavailable");
        s.dispatch(UiAction::Invoke { command: CommandId::SoftProof }).unwrap();
        assert_eq!(view.observe(&s).text, "");
        s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        assert_eq!(s.engine.document().output().proof, Some(original));
        assert!(!s.state.document_file.modified);
        assert!(prepare.validate(&s).is_err());
        // First use is enabled on these ports and leaves toggles off until Apply.
        s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        assert!(s.engine.document().output().proof.is_none());
        s.dispatch(UiAction::Invoke { command: CommandId::SoftProof }).unwrap();
        assert!(!s.state.soft_proof);
        if platform == Platform::Windows {
            assert!(s.state.requests.is_empty());
            assert_eq!(s.proof_panel_mode(), crate::ProofMode::Print);
        } else {
            assert!(matches!(s.state.requests.last().unwrap().kind, HostRequestKind::SoftProofSetup));
        }
    }
}

#[test]
fn proof_colors_first_use_opens_setup_without_enabling_or_editing() {
    let mut s = session(Platform::Gtk);
    let original = s.engine.document().clone();
    let checkpoint = s.engine.checkpoint();
    assert!(s.command(CommandId::SoftProof).enabled);
    assert!(!s.command(CommandId::GamutWarning).enabled);

    // Opening another document blocks first-use setup just like explicit setup.
    s.dispatch(UiAction::Invoke { command: CommandId::OpenDocument }).unwrap();
    assert!(!s.command(CommandId::SoftProof).enabled);
    assert!(s.dispatch(UiAction::Invoke { command: CommandId::SoftProof }).is_err());
    let id = s.state.requests.first().unwrap().id;
    s.complete_document_request(id, Ok(false)).unwrap();

    // Leaving the setup page with Off allows trying again; completing the
    // reveal request alone must not dismiss a nonmodal panel's selection.
    for _ in 0..2 {
        s.dispatch(UiAction::Invoke { command: CommandId::SoftProof }).unwrap();
        assert_eq!(s.state.requests.len(), 1);
        let request = s.state.requests.first().unwrap();
        assert!(matches!(request.kind, HostRequestKind::SoftProofSetup));
        let id = request.id;
        assert!(!s.state.soft_proof && !s.state.gamut_warning);
        assert!(!s.command(CommandId::SoftProof).selected);
        s.dispatch(UiAction::CompleteRequest { id, error: None }).unwrap();
        assert_eq!(s.proof_panel_mode(), ProofMode::Print);
        s.select_proof_mode(ProofMode::Off).unwrap();
        assert_eq!(s.engine.document(), &original);
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert!(s.command(CommandId::SoftProof).enabled);
    }
}

#[test]
fn proof_recipe_history_is_separate_from_comparison_and_delivery() {
    use layer_core::color::{ColorProfile, ProofRecipe};
    let mut s = session(Platform::Gtk);
    let original = s.engine.document().clone();
    assert!(s.command(CommandId::SoftProof).enabled);
    let recipe = ProofRecipe::new("Lab paper".into(), ColorProfile::default());
    s.set_proof_recipe(Some(recipe.clone())).unwrap();
    assert!(s.state.soft_proof);
    assert!(s.state.document_file.modified);
    let mut expected = original.clone(); expected.artwork.outputs = s.engine.document().artwork.outputs.clone();
    assert_live_artwork_eq(s.engine.document(), &expected);
    let work = s.saving_work();
    s.files.saving = crate::session::saving::Saving::begin(&work, crate::BeginSource::Clean, false);
    s.refresh_file_state();
    let saved = s.engine.document().clone();
    for command in [CommandId::SoftProof, CommandId::GamutWarning, CommandId::SoftProof, CommandId::GamutWarning] {
        s.dispatch(UiAction::Invoke { command }).unwrap();
        assert_eq!(s.engine.document(), &saved);
        assert!(!s.state.document_file.modified);
    }
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    assert!(s.engine.document().output().proof.is_none());
    assert!(!s.state.soft_proof && !s.state.gamut_warning);
    let mut expected = original.clone(); expected.artwork.outputs = s.engine.document().artwork.outputs.clone();
    assert_live_artwork_eq(s.engine.document(), &expected);
    s.dispatch(UiAction::Invoke { command: CommandId::Redo }).unwrap();
    assert_eq!(s.engine.document().output().proof, Some(recipe.clone()));
    assert!(!s.state.document_file.modified);
    assert!(!s.state.soft_proof, "restoring a recipe does not enable a temporary view");
    s.set_platform(Platform::Windows);
    assert!(s.command(CommandId::SoftProofSetup).enabled);
    assert!(s.set_proof_recipe(Some(recipe)).is_ok());
}

#[test]
fn color_transitions_update_picker_coordinates_and_route_exact_history_through_the_host() {
    use layer_core::{ColorTransition, color::{DocumentColor, SampleDepth, RgbColor, RgbSpace}};
    let mut s = session(Platform::Gtk);
    let definition = RgbColor::new(RgbSpace::DisplayP3, [0.8, 0.3, 0.1, 1.]).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Definition { color: definition } }).unwrap();
    s.frame(1, 1).unwrap();
    let before = s.engine.document().clone();
    let color = DocumentColor { space: RgbSpace::ProPhoto, depth: SampleDepth::U16 };
    let prepare = |s: &UiSession<Recorder>| {
        let document = s.engine.document();
        let paint = document.artwork.paint.iter().map(|(handle, _, source)| layer_core::RecordChange::replace(&document.artwork.paint, handle, Some(source.clone())).unwrap()).collect();
        let coverage = document.artwork.coverage.iter().map(|(handle, _, source)| layer_core::RecordChange::replace(&document.artwork.coverage, handle, Some(source.clone())).unwrap()).collect();
        let edit = document.color_edit(color, paint, coverage).unwrap();
        s.prepare_document_color_transition(ColorTransition::Apply { edit: Box::new(edit) }).unwrap().0
    };
    let prepared = prepare(&s);
    assert!(s.commit_document_color_transition(prepared).unwrap_err().contains("not ready"));
    assert_eq!(s.engine.document(), &before);
    assert_eq!(s.state.colors.rgb_space(), before.composition().color.space);
    s.renderer_mut().prepared_color = Some(color);
    s.commit_document_color_transition(prepare(&s)).unwrap();
    assert_eq!(s.state.colors.rgb_space(), color.space);
    assert_eq!(s.state.colors.definition(), definition);
    for (a, b) in s.engine.configured_brush().color_rgba_linear.into_iter().zip(definition.linear_in(color.space).unwrap()) {
        assert!((a - b).abs() < 2e-7);
    }
    let after = s.engine.document().clone();
    for (redo, expected) in [(false, &before), (true, &after)] {
        s.dispatch(UiAction::Invoke { command: if redo { CommandId::Redo } else { CommandId::Undo } }).unwrap();
        let request = s.state.requests.first().unwrap();
        let id = request.id;
        assert!(matches!(request.kind, HostRequestKind::Document { request: DocumentRequest::ColorHistory { redo: value } } if value == redo));
        let (prepared, project) = s.prepare_document_color_transition(if redo { ColorTransition::Redo } else { ColorTransition::Undo }).unwrap();
        assert_eq!(project.composition().color, expected.composition().color);
        s.renderer_mut().prepared_color = Some(expected.composition().color);
        s.commit_document_color_transition(prepared).unwrap();
        s.complete_document_request(id, Ok(true)).unwrap();
        assert_live_artwork_eq(s.engine.document(), expected);
        assert_eq!(s.engine.document().composition().color, expected.composition().color);
        assert_eq!(s.state.colors.rgb_space(), expected.composition().color.space);
        assert_eq!(s.state.colors.definition(), definition);
        assert!(!s.state.document_file.busy);
    }
}

#[test]
fn portable_colors_follow_documents_workspaces_brushes_and_samples() {
    use layer_core::color::{DocumentColor, SampleDepth, RgbColor, RgbSpace};
    use layer_render::{ColorSample, ColorSampleSource};
    let definition = RgbColor::new(RgbSpace::DisplayP3, [1., 0., 0., 0.37]).unwrap();
    let make = |space| {
        let color = DocumentColor {
            space,
            depth: SampleDepth::U16,
        };
        let mut document = Document::new(layer_core::PortableId::random(), 1000, 1000, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        document.artwork.compositions.get_mut(document.artwork.root).unwrap().color = color;
        UiSession::new(
            Recorder {
                color,
                ..Default::default()
            },
            document,
            [1000; 2],
            Platform::Gtk,
        )
        .unwrap()
    };
    let mut s = make(RgbSpace::DisplayP3);
    s.dispatch(UiAction::Color {
        action: ColorAction::Definition { color: definition },
    })
    .unwrap();
    s.dispatch(UiAction::SetBrushOpacity { value: 0.23 })
        .unwrap();
    let capture = s.capture_workspace().unwrap();
    let encoded = serde_json::to_vec(&capture).unwrap();
    for space in RgbSpace::ALL {
        let mut c = make(space);
        c.inherit_window_and_tools(&s).unwrap();
        let revision = c.engine.document().revision;
        assert_eq!(c.state.colors.definition(), definition);
        assert_eq!(c.state.colors.rgb_space(), space);
        assert_eq!(
            c.engine.configured_brush().color_rgba_linear,
            definition.linear_in(space).unwrap()
        );
        assert_eq!(c.state.brush.opacity, 0.23);
        let prepared = PreparedWorkspace::new(serde_json::from_slice(&encoded).unwrap()).unwrap();
        c.adopt_workspace(prepared).unwrap();
        assert_eq!(c.state.colors.rgb_space(), space);
        assert_eq!(c.state.colors.definition(), definition);
        assert_eq!(
            c.engine.configured_brush().color_rgba_linear,
            definition.linear_in(space).unwrap()
        );
        for preset in [
            DefaultBrushPreset::GPen,
            DefaultBrushPreset::WetRound,
            DefaultBrushPreset::GPen,
        ] {
            c.select_brush(preset as u32).unwrap();
            assert_eq!(
                c.engine.configured_brush().color_rgba_linear,
                definition.linear_in(space).unwrap()
            );
            let secondary = default_brush(preset)
                .color_dynamics
                .secondary_color_rgba_linear;
            let expected = RgbColor::from_linear(RgbSpace::Srgb, secondary)
                .unwrap()
                .linear_in(space)
                .unwrap();
            for (a, b) in c
                .engine
                .configured_brush()
                .color_dynamics
                .secondary_color_rgba_linear
                .into_iter()
                .zip(expected)
            {
                assert!((a - b).abs() < 1e-7);
            }
        }
        // Sampling preserves extended straight document RGB; alpha controls
        // whether a sample exists, while paint opacity remains independent.
        let opacity = c.state.brush.opacity;
        c.eyedropper.queue(ColorSampleSource::Composite, [32, 32]);
        c.frame(1, 1).unwrap();
        let request = *c.renderer_mut().sample_requests.last().unwrap();
        c.renderer_mut().sample_reply = Some(ColorSample {
            request_id: request.request_id,
            rgba: [-0.1, 1.2, 0.4, 0.00001],
            layer: None,
        });
        c.frame(2, 2).unwrap();
        assert_eq!(c.state.colors.definition().space, space);
        for (a, b) in c
            .engine
            .configured_brush()
            .color_rgba_linear
            .into_iter()
            .zip([-0.1, 1.2, 0.4, 1.])
        {
            assert!((a - b).abs() < 2e-7, "{space:?}: {a} != {b}");
        }
        assert_eq!(c.state.brush.opacity, opacity);
        assert_eq!(c.engine.document().revision, revision);
    }
}

#[test]
fn figures_and_gradients_convert_both_portable_paints() {
    use layer_core::color::{DocumentColor, SampleDepth, RgbColor, RgbSpace};
    let color = DocumentColor {
        space: RgbSpace::ProPhoto,
        depth: SampleDepth::U16,
    };
    let mut document = Document::new(layer_core::PortableId::random(), 1000, 1000, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color = color;
    let mut s = UiSession::new(
        Recorder {
            color,
            ..Default::default()
        },
        document,
        [1000; 2],
        Platform::Gtk,
    )
    .unwrap();
    let foreground = RgbColor::new(RgbSpace::DisplayP3, [1., 0.1, 0.3, 0.37]).unwrap();
    let background = RgbColor::new(RgbSpace::AdobeRgb, [0.1, 1., 0.3, 0.73]).unwrap();
    s.state.colors.foreground = foreground;
    s.state.colors.background = background;
    s.state.brush.opacity = 0.23;
    s.layer_interaction.tool = LayerCanvasTool::Figure {
        shape: FigureShape::Rectangle,
        paint: FigurePaint::Both,
    };
    s.layer_interaction.path = vec![Point { x: 10., y: 10. }, Point { x: 60., y: 60. }];
    let figure = s.current_figure().unwrap();
    let expected = [foreground, background].map(|c| {
        let mut rgba = c.linear_in(color.space).unwrap();
        rgba[3] *= 0.23;
        rgba
    });
    assert_eq!(figure.colors, expected);
    // Exercise the gradient through its public canvas-tool and contact path.
    s.cancel_layer_gesture().unwrap();
    layer(&mut s, LayerAction::Tool { tool: LayerCanvasTool::Gradient {shape:layer_core::GradientShape::Linear}, });
    let mut down = event(&s, 1, PenPhase::Down, 1.);
    down.surface_position = Point { x: 50., y: 50. };
    s.pen(down);
    let mut up = event(&s, 2, PenPhase::Up, 1.);
    up.surface_position = Point { x: 250., y: 250. };
    s.pen(up);
    s.frame(10, 10).unwrap();
    let color_space_for_gradient=s.engine.document().composition().color.space;
    let operations = &s.renderer_mut().pending_operations;
    let actual = operations
        .iter()
        .find_map(|(_, operation)| {
            if let layer_core::RasterOperationKind::Gradient { gradient, opacity, .. } = &operation.kind {
                Some([gradient.stops[0].color,gradient.stops[1].color].map(|color|{let mut rgba=color.linear_in(color_space_for_gradient).unwrap();rgba[3]*=*opacity;rgba}))
            } else {
                None
            }
        })
        .expect("gradient operation");
    assert_eq!(actual, expected);
}

#[test]
fn color_workflow_validates_choices_comparison_identity_and_rolls_back_renderer() {
    use crate::{ColorWorkflow, ColorPreparation};
    use layer_color::DocumentColorChange as C;
    use layer_core::color::{RgbSpace, SampleDepth};
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    invoke(&mut s, CommandId::AssignProfile);
    let id = s.state.requests.first().unwrap().id;
    let mut workflow = ColorWorkflow::begin(&s, id).unwrap();
    assert!(workflow.select(Some(C::Depth { depth: SampleDepth::U16, dither: layer_core::color::OutputDither::None }), false).is_err());
    assert!(workflow.select(Some(C::Assign(RgbSpace::DisplayP3)), true).is_err());
    let ColorPreparation::Edit(change) = workflow.select(Some(C::Assign(RgbSpace::DisplayP3)), false).unwrap() else { panic!() };
    workflow.candidate = Some(layer_color::prepare_document_color(&workflow.original, change, 1024 * 1024, || false).unwrap().document);
    assert!(workflow.prepare_commit(&s, false, true).err().unwrap().contains("Preview"));
    workflow.comparison_completed().unwrap();
    assert!(workflow.prepare_commit(&s, true, true).is_err());
    assert!(workflow.prepare_commit(&s, false, false).is_err());
    let revision = s.engine.document().revision;
    let before = s.engine.document().clone();
    let prepared = workflow.prepare_commit(&s, false, true).unwrap();
    let mut swaps = 0;
    assert!(s.commit_document_color_candidate(prepared, |_| swaps += 1).is_err());
    assert_eq!(swaps, 2, "failed history must restore the original renderer");
    assert_eq!(s.engine.document(), &before);
    assert_eq!(s.engine.document().revision, revision);
    let prepared = workflow.prepare_commit(&s, false, true).unwrap();
    s.renderer_mut().prepared_color = Some(workflow.candidate.as_ref().unwrap().composition().color);
    s.commit_document_color_candidate(prepared, |_| {}).unwrap();
    assert!(workflow.identity.validate(&s, false, true).is_err(), "revision advanced");
    s.complete_document_request(id, Ok(true)).unwrap();
    assert!(workflow.identity.validate(&s, false, true).is_err());
    let after = s.engine.document().clone();
    for (command, expected) in [(CommandId::Undo, &before), (CommandId::Redo, &after)] {
        invoke(&mut s, command);
        let id = s.state.requests.first().unwrap().id;
        let mut history = ColorWorkflow::begin(&s, id).unwrap();
        assert!(history.select(Some(C::Assign(RgbSpace::Srgb)), false).is_err());
        assert!(history.select(None, true).is_err());
        history.select(None, false).unwrap();
        s.renderer_mut().prepared_color = Some(expected.composition().color);
        let prepared = history.prepare_commit(&s, false, true).unwrap();
        assert!(history.prepare_commit(&s, false, true).is_err(), "a consumed Undo/Redo candidate cannot become a new edit");
        s.commit_document_color_candidate(prepared, |_| {}).unwrap();
        s.complete_document_request(id, Ok(true)).unwrap();
        assert_live_artwork_eq(s.engine.document(), expected);
        assert_eq!(s.engine.document().composition().color, expected.composition().color);
    }
    invoke(&mut s, CommandId::ConvertColorSpace);
    let id = s.state.requests.first().unwrap().id;
    let mut copy = ColorWorkflow::begin(&s, id).unwrap();
    copy.select(Some(C::Convert { space: RgbSpace::ProPhoto, options: Default::default() }), true).unwrap();
    copy.candidate = Some(copy.original.clone());
    assert!(copy.copy_project(false).is_err());
    copy.comparison_completed().unwrap();
    assert!(copy.copy_project(true).is_err());
    assert!(copy.copy_project(false).is_ok());
    assert!(copy.prepare_commit(&s, false, true).is_err());
    s.complete_document_request(id, Ok(false)).unwrap();
    assert!(copy.identity.validate(&s, false, true).is_err(), "closed request must stay closed");
}

#[test]
fn sdr_preview_follows_display_capability_and_rendition_edits_undo() {
    use layer_core::color::{SampleDepth, hdr::SdrRendition};
    let mut document = Document::new(layer_core::PortableId::random(), 32, 32, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = SampleDepth::F16;
    let renderer = Recorder { color: document.composition().color, ..Default::default() };
    let mut s = UiSession::new(renderer, document, [32, 32], Platform::Gtk).unwrap();
    let original = s.engine.document().clone();
    assert!(s.command(CommandId::PreviewSdr).enabled, "Preview SDR is enabled on float drawings even at 1x");
    let published = s.workspace_update().model_revision;
    s.set_display_headroom(4.);
    assert!(s.command(CommandId::PreviewSdr).enabled);
    assert!(s.workspace_update().model_revision > published, "Display capability republishes command availability");
    let recipe = SdrRendition { exposure: -2., ..Default::default() };
    s.set_sdr_rendition(recipe).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    assert_eq!(s.engine.document().output().sdr, original.output().sdr);
    s.dispatch(UiAction::Invoke { command: CommandId::Redo }).unwrap();
    assert_eq!(s.engine.document().output().sdr, recipe);
    s.state.soft_proof = true; s.refresh_commands();
    assert!(!s.command(CommandId::PreviewSdr).enabled);
    s.state.soft_proof = false; s.set_display_headroom(1.);
    assert!(s.command(CommandId::PreviewSdr).enabled, "Preview SDR stays enabled when headroom returns to 1x");
}

#[test]
fn live_sdr_panel_gesture_commits_once_and_cancels_without_losing_redo() {
    use layer_core::color::{SampleDepth,hdr::SdrRendition};
    let mut document=Document::new(layer_core::PortableId::random(),32,32, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth=SampleDepth::F16;
    let renderer=Recorder{color:document.composition().color,..Default::default()};
    let mut s=UiSession::new(renderer,document,[32,32], Platform::Gtk).unwrap();
    let original=s.engine.document().output().sdr;
    let changed=SdrRendition{exposure:1.5,highlight_color:0.65,..original};
    s.set_proof_mode(ProofMode::Sdr).unwrap();
    let checkpoint=s.engine.checkpoint();
    s.edit_sdr_rendition(ContactPhase::Down,original).unwrap();
    for exposure in [0.2,0.8,1.5]{s.edit_sdr_rendition(ContactPhase::Move,SdrRendition{exposure,..changed}).unwrap();}
    assert_eq!(s.engine.document().output().sdr,changed);
    assert_eq!(s.engine.checkpoint(),checkpoint);
    assert!(s.capture_artwork().is_err(),"Recovery must not capture an unfinished contact");
    assert!(!s.command(CommandId::ExportDocument).enabled);
    s.edit_sdr_rendition(ContactPhase::Up,changed).unwrap();
    assert!(s.state.document_file.modified);
    assert_eq!(s.capture_artwork().unwrap().output().sdr,changed);
    s.dispatch(UiAction::Invoke{command:CommandId::Undo}).unwrap();
    assert_eq!(s.engine.document().output().sdr,original);
    s.edit_sdr_rendition(ContactPhase::Down,original).unwrap();
    s.edit_sdr_rendition(ContactPhase::Move,changed).unwrap();
    s.edit_sdr_rendition(ContactPhase::Cancel,changed).unwrap();
    assert_eq!(s.engine.document().output().sdr,original);
    assert_eq!(s.engine.checkpoint(),checkpoint);
    s.dispatch(UiAction::Invoke{command:CommandId::Redo}).unwrap();
    assert_eq!(s.engine.document().output().sdr,changed);
    let checkpoint=s.engine.checkpoint();
    s.set_proof_mode(ProofMode::Off).unwrap();
    assert_eq!(s.engine.checkpoint(),checkpoint);
    assert_eq!(s.engine.document().output().sdr,changed);
    assert!(!s.state.preview_sdr && !s.state.soft_proof);
}

#[test]
fn proof_modes_share_view_state_and_preserve_both_saved_recipes() {
    use layer_core::color::{SampleDepth,ProofRecipe,ColorProfile,RgbSpace};
    let mut document=Document::new(layer_core::PortableId::random(),32,32, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth=SampleDepth::F16;
    let renderer=Recorder{color:document.composition().color,..Default::default()};
    let mut s=UiSession::new(renderer,document,[32,32], Platform::Gtk).unwrap();
    assert!(s.set_proof_mode(ProofMode::Print).is_err());
    s.set_proof_recipe(Some(ProofRecipe::new("Printer".into(),ColorProfile::Builtin(RgbSpace::Srgb)))).unwrap();
    let original=s.engine.document().clone();let checkpoint=s.engine.checkpoint();
    for mode in [ProofMode::Sdr,ProofMode::Print,ProofMode::Off]{
        s.set_proof_mode(mode).unwrap();assert_eq!(s.proof_mode(),mode);
        assert_eq!(s.engine.document(),&original);assert_eq!(s.engine.checkpoint(),checkpoint);
    }
    let menu=s.application_menu(ApplicationMenu::View);
    let labels=menu.sections.iter().flatten().map(|i|i.label.as_str()).collect::<Vec<_>>();
    assert!(labels.contains(&"Proof"));
    assert!(!labels.contains(&"Proof…"));
    assert!(!labels.contains(&"Preview SDR"));assert!(!labels.contains(&"Soft Proof"));
}

#[test]
fn proof_toggle_remembers_mode_and_keeps_pending_setup_separate_from_rendering() {
    use layer_core::color::{SampleDepth, ProofRecipe, ColorProfile};
    let mut document = Document::new(layer_core::PortableId::random(), 32, 32, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = SampleDepth::F16;
    let renderer = Recorder { color: document.composition().color, ..Default::default() };
    let mut s = UiSession::new(renderer, document, [32, 32], Platform::Gtk).unwrap();
    let toggle = |s: &mut UiSession<Recorder>| {
        s.dispatch(UiAction::Invoke { command: CommandId::SoftProof }).unwrap();
        // Only enabling asks the host to reveal the panel, including setup.
        let reveals = s.state.requests.iter().filter(|r| matches!(r.kind, HostRequestKind::SoftProofSetup)).count();
        assert_eq!(reveals, usize::from(s.proof_panel_mode() != ProofMode::Off));
        for request in s.state.requests.clone() {
            s.dispatch(UiAction::CompleteRequest { id: request.id, error: None }).unwrap();
        }
        let menu = s.application_menu(ApplicationMenu::View);
        let item = menu.sections.iter().flatten().find(|i| i.label == "Proof").unwrap();
        assert_eq!(item.selected, Some(s.proof_mode() != ProofMode::Off));
        assert!(!item.hint.is_empty());
    };
    let checkpoint = s.engine.checkpoint();
    s.set_display_headroom(4.);
    for expected in [ProofMode::Sdr, ProofMode::Off, ProofMode::Sdr] {
        toggle(&mut s);
        assert_eq!(s.proof_mode(), expected);
        assert_eq!(s.interface_headroom(), if expected == ProofMode::Off { 4. } else { 1. }, "color controls follow {expected:?}");
        assert_eq!(s.engine.checkpoint(), checkpoint);
    }
    s.select_proof_mode(ProofMode::Print).unwrap();
    assert_eq!(s.proof_panel_mode(), ProofMode::Print);
    assert_eq!(s.proof_mode(), ProofMode::Off, "no profile means no rendered print proof");
    assert!(!s.hdr_presentation_allowed(), "a pending Print page shows SDR");
    assert_eq!(s.interface_headroom(), 1.);
    toggle(&mut s);
    assert_eq!(s.proof_panel_mode(), ProofMode::Off, "Off cancels first-profile setup too");
    assert!(s.hdr_presentation_allowed());
    toggle(&mut s);
    assert_eq!(s.proof_panel_mode(), ProofMode::Print);
    assert_eq!(s.engine.checkpoint(), checkpoint);
    s.set_proof_recipe(Some(ProofRecipe::new("Printer".into(), ColorProfile::default()))).unwrap();
    let saved = s.engine.document().clone();
    let checkpoint = s.engine.checkpoint();
    for expected in [ProofMode::Off, ProofMode::Print, ProofMode::Off] {
        toggle(&mut s);
        assert_eq!(s.proof_mode(), expected);
    }
    // Selection in the panel becomes the next menu toggle's remembered mode.
    s.select_proof_mode(ProofMode::Sdr).unwrap();
    s.select_proof_mode(ProofMode::Off).unwrap();
    toggle(&mut s);
    assert_eq!(s.proof_mode(), ProofMode::Sdr);
    assert_eq!(s.engine.document(), &saved);
    assert_eq!(s.engine.checkpoint(), checkpoint);

    let mut s = session(Platform::Gtk);
    toggle(&mut s);
    assert_eq!(s.proof_panel_mode(), ProofMode::Print, "SDR artwork opens Print setup");
    assert_eq!(s.proof_mode(), ProofMode::Off);
}

#[test]
fn proof_transitions_keep_controls_on_unity_shoulder_at_one_and_four() {
    use layer_core::color::{ColorProfile, ProofRecipe, RgbColor, RgbSpace, SampleDepth, hdr::{SdrRendition, map_display_premultiplied, preview_srgb}};
    let base = RgbColor::new(RgbSpace::Srgb, [1., 84. / 255., 63. / 255., 1.]).unwrap().linear_in(RgbSpace::Srgb).unwrap();
    let red_plus_2 = RgbColor::from_linear(RgbSpace::Srgb, [base[0] * 4., base[1] * 4., base[2] * 4., 1.]).unwrap();
    let to_u8 = |rgba: [f32; 4]| [rgba[0], rgba[1], rgba[2]].map(|v| (v * 255.).round() as u8);

    for headroom in [1.0f32, 4.0] {
        let mut doc = Document::new(layer_core::PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color = layer_core::color::DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F16 };
        let mut s = UiSession::new(Recorder { color: doc.composition().color, ..Default::default() }, doc, [64, 64], Platform::Gtk).unwrap();
        s.set_display_headroom(headroom);
        s.dispatch(UiAction::Color { action: ColorAction::Definition { color: red_plus_2 } }).unwrap();
        s.set_sdr_rendition(SdrRendition { exposure: -2., ..Default::default() }).unwrap();

        let off = s.sync_hdr_view(headroom);
        assert!(!off.preview_sdr);
        assert_eq!(s.interface_headroom(), headroom);
        assert!(s.command(CommandId::PreviewSdr).enabled);
        assert_eq!(s.screen_chip().unwrap().label.as_ref(), if headroom > 1. { "HDR" } else { "Showing SDR" });
        if headroom == 1. {
            assert_eq!(s.screen_details().unwrap().headline.as_ref(), "Showing SDR");
        }
        for (name, got) in [
            ("preview_srgb", to_u8(preview_srgb(red_plus_2, RgbSpace::Srgb, true).unwrap())),
            ("mapped_swatch", to_u8(s.state.colors.mapped_swatch(red_plus_2))),
            ("paint_pair", to_u8(s.state.colors.paint_pair(RgbSpace::Srgb).rgba)),
        ] {
            for c in 0..3 {
                assert!(got[c].abs_diff([253, 83, 62][c]) <= 1, "H={headroom} {name}={got:?}");
            }
        }

        s.select_proof_mode(ProofMode::Sdr).unwrap();
        assert!(s.sync_hdr_view(headroom).preview_sdr);
        assert_eq!(s.interface_headroom(), 1.);
        assert_eq!(s.screen_chip().unwrap().label.as_ref(), "SDR preview");
        assert_eq!(s.screen_details().unwrap().headline.as_ref(), "Showing the SDR version");
        assert_eq!(s.state.colors.mapped_swatch(red_plus_2), preview_srgb(red_plus_2, RgbSpace::Srgb, true).unwrap());

        s.select_proof_mode(ProofMode::Print).unwrap();
        assert_eq!(s.proof_panel_mode(), ProofMode::Print);
        assert!(s.sync_hdr_view(headroom).preview_sdr, "pending Print requests SDR rendition");
        assert_eq!(s.interface_headroom(), 1.);

        s.set_proof_recipe(Some(ProofRecipe::new("Printer".into(), ColorProfile::default()))).unwrap();
        assert_eq!(s.proof_mode(), ProofMode::Print);
        assert!(s.sync_hdr_view(headroom).preview_sdr);
        assert_eq!(s.interface_headroom(), 1.);
        assert!(!s.command(CommandId::PreviewSdr).enabled);

        s.select_proof_mode(ProofMode::Off).unwrap();
        assert!(!s.sync_hdr_view(headroom).preview_sdr);
        assert_eq!(s.interface_headroom(), headroom);
        assert!(s.command(CommandId::PreviewSdr).enabled);

        s.dispatch(UiAction::Invoke { command: CommandId::Eyedropper }).unwrap();
        picker_pointer(&mut s, 1, ContactPhase::Down, PointerKind::Mouse, [16., 16.]);
        let _ = s.frame(2, 2);
        let p = red_plus_2.linear_in(RgbSpace::Srgb).unwrap();
        let expected_ring = map_display_premultiplied([p[0], p[1], p[2], 1.], headroom);
        assert_eq!(s.color_picker_overlay().unwrap().original, [expected_ring[0], expected_ring[1], expected_ring[2], p[3]]);
    }

    for (depth, space, raw) in [
        (SampleDepth::F16, RgbSpace::ProPhoto, [4., 1., 0., 1.]),
        (SampleDepth::U8, RgbSpace::DisplayP3, [0.9, 0.2, 0.1, 1.]),
    ] {
        let mut doc = Document::new(layer_core::PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color = layer_core::color::DocumentColor { space, depth };
        let mut s = UiSession::new(Recorder { color: doc.composition().color, ..Default::default() }, doc, [64, 64], Platform::Gtk).unwrap();
        s.set_display_headroom(4.);
        let color = RgbColor::from_linear(space, raw).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::Definition { color } }).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::Eyedropper }).unwrap();
        picker_pointer(&mut s, 1, ContactPhase::Down, PointerKind::Mouse, [16., 16.]);
        let _ = s.frame(2, 2);
        let p = color.linear_in(space).unwrap();
        let expected = if depth.is_float() {
            let m = map_display_premultiplied([p[0], p[1], p[2], 1.], 4.);
            [m[0], m[1], m[2], p[3]]
        } else {
            p
        };
        assert_eq!(s.color_picker_overlay().unwrap().original, expected, "loupe ring stays in document space {space:?} {depth:?}");
    }
}

#[test]
fn hdr_presentation_view_turns_off_for_sdr_print_pending_print_gamut_warning_and_integer_drawings() {
    use layer_core::color::{ColorProfile, ProofRecipe, SampleDepth};
    let mut doc = Document::new(layer_core::PortableId::random(), 32, 32, layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
    doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color.depth = SampleDepth::F16;
    let mut s = UiSession::new(Recorder { color: doc.composition().color, ..Default::default() }, doc, [64, 64], Platform::Android).unwrap();
    let wants = |s: &mut UiSession<Recorder>| {
        let v = s.sync_hdr_view(4.);
        v.rendition.is_some() && !v.preview_sdr
    };
    assert!(wants(&mut s), "float + Proof Off");
    s.select_proof_mode(ProofMode::Sdr).unwrap();
    assert!(!wants(&mut s), "Proof SDR");
    s.select_proof_mode(ProofMode::Off).unwrap();
    assert!(wants(&mut s), "back to Proof Off");
    s.select_proof_mode(ProofMode::Print).unwrap();
    assert!(!wants(&mut s), "pending Print");
    s.set_proof_recipe(Some(ProofRecipe::new("Printer".into(), ColorProfile::default()))).unwrap();
    assert!(!wants(&mut s), "active Print");
    s.select_proof_mode(ProofMode::Off).unwrap();
    assert!(wants(&mut s), "Off after Print");
    s.dispatch(UiAction::Invoke { command: CommandId::GamutWarning }).unwrap();
    assert!(!wants(&mut s), "gamut warning");
    s.dispatch(UiAction::Invoke { command: CommandId::GamutWarning }).unwrap();
    assert!(wants(&mut s), "gamut warning off");

    let int_doc = Document::new(layer_core::PortableId::random(), 32, 32, layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
    let mut int_s = UiSession::new(Recorder { color: int_doc.composition().color, ..Default::default() }, int_doc, [64, 64], Platform::Android).unwrap();
    assert!(!wants(&mut int_s), "integer drawing");
}

#[test]
fn float32_bundled_effect_ranges_preserve_history_and_embedded_programs() {
    use layer_core::{EffectInstance, EffectValue};
    use layer_core::color::SampleDepth;
    for (name, key, value) in [("exposure", "exposure", 30.), ("curves", "hdr_stops", 40.)] {
        // An older embedded program keeps its original range when promoted.
        let mut document = Document::new(layer_core::PortableId::random(), 32, 32, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = SampleDepth::F32;
        let (id, edit) = effect_insertion(&document, EffectInstance::new(layer_core::bundled_effect_catalog().get(name).unwrap().program()), name);
        document.apply(edit).unwrap();
        let mut working = document.working.clone(); working.occurrence = Some(id); working.target = None;
        document.apply(layer_core::Edit::Working(working)).unwrap();
        let renderer = Recorder { color: document.composition().color, ..Default::default() };
        let mut s = UiSession::new(renderer, document, [32,32], Platform::Gtk).unwrap();
        let before = s.engine.document().clone();
        let set = |value| UiAction::Effect { action: EffectAction::Set { layer: occurrence_token(id), key: key.into(), value: EffectValue::Number(value) } };
        s.dispatch(set(value)).unwrap();
        assert_eq!(s.engine.document().scene().effect(id).unwrap().value(key), Some(&EffectValue::Number(value)));
        let edited = s.engine.document().clone();
        assert!(s.dispatch(set(200.)).is_err());
        assert_live_artwork_eq(s.engine.document(), &edited);
        invoke(&mut s, CommandId::Undo);
        assert_live_artwork_eq(s.engine.document(), &before);
        invoke(&mut s, CommandId::Redo);
        assert_live_artwork_eq(s.engine.document(), &edited);
        Document::from_artwork((*s.capture_artwork().unwrap().artwork).clone()).unwrap().validate(Default::default()).unwrap();
    }
}

#[test]
fn proof_reveal_preserves_placement_and_opens_a_collapsed_drawer_idempotently() {
    for platform in [Platform::Gtk,Platform::Web,Platform::Android,Platform::Windows] {
        let mut s = session(platform);
        s.dispatch(UiAction::Customize {action:CustomizationAction::SetPanelVisible {panel:Panel::Color,visible:true}}).unwrap();
        let before=s.engine.document().clone();
        crate::proof_panel::reveal(&mut s).unwrap();
        let layout=&s.state.workspace.layout;
        let group=layout.panel_group(Panel::Proof).unwrap();
        assert_eq!(layout.panel_group(Panel::Color),Some(group));
        assert_eq!(layout.active_panel(Panel::Proof),Some(Panel::Proof));
        crate::proof_panel::reveal(&mut s).unwrap();
        s.dispatch(UiAction::Customize {action:CustomizationAction::SetColumnCollapsed {group,collapsed:true}}).unwrap();
        let column=s.state.workspace.layout.collapsed_column_for_group(group).unwrap();
        s.dispatch(UiAction::Customize {action:CustomizationAction::SetColumnDrawers {column,drawers:true}}).unwrap();
        crate::proof_panel::reveal(&mut s).unwrap();
        assert_eq!(s.state.customization.column_drawers.len(),1);
        let layout=s.state.workspace.layout.clone();
        crate::proof_panel::reveal(&mut s).unwrap();
        assert_eq!(s.state.customization.column_drawers.len(),1);
        assert_eq!(s.state.workspace.layout,layout);
        assert_eq!(s.engine.document(),&before);
    }
}

#[test]
fn proof_dial_and_queued_numeric_edits_share_cancellation_and_one_step_history() {
    use crate::proof_panel::{apply, ProofAction};
    let mut document=Document::new(layer_core::PortableId::random(),32,32, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth=layer_core::color::SampleDepth::F32;
    let mut s=UiSession::new(Recorder{color:document.composition().color,..Default::default()},document,[32,32], Platform::Windows).unwrap();
    let original=s.engine.document().output().sdr;
    let checkpoint=s.engine.checkpoint();
    // No full-recipe snapshots: queued fields resolve against the current recipe.
    apply(&mut s,ProofAction::Number{key:"exposure".into(),value:-0.4,phase:None,document_epoch:None,contact:None}).unwrap();
    apply(&mut s,ProofAction::Number{key:"highlight_color".into(),value:0.73,phase:None,document_epoch:None,contact:None}).unwrap();
    let numbers=s.engine.document().output().sdr;
    assert!((numbers.exposure+0.4).abs()<1e-6 && (numbers.highlight_color-0.73).abs()<1e-6);
    s.dispatch(UiAction::Invoke{command:CommandId::Undo}).unwrap();
    assert!((s.engine.document().output().sdr.exposure+0.4).abs()<1e-6);
    s.dispatch(UiAction::Invoke{command:CommandId::Undo}).unwrap();assert_eq!(s.engine.checkpoint(),checkpoint);
    let g=crate::parameter_pad::ParameterDialGeometry::new(256.).unwrap();let origin=g.arcs[0].point(0.5);let point=g.arcs[0].point(0.25);
    let action=|phase,point|ProofAction::Dial{phase,size:256.,origin,point,document_epoch:None,contact:None};
    apply(&mut s,action(ContactPhase::Down,origin)).unwrap();apply(&mut s,action(ContactPhase::Move,point)).unwrap();
    assert!(s.capture_artwork().is_err());
    apply(&mut s,action(ContactPhase::Cancel,point)).unwrap();assert_eq!(s.engine.checkpoint(),checkpoint);assert_eq!(s.engine.document().output().sdr,original);
    apply(&mut s,action(ContactPhase::Down,origin)).unwrap();apply(&mut s,action(ContactPhase::Move,point)).unwrap();apply(&mut s,action(ContactPhase::Up,point)).unwrap();
    let dial=s.engine.document().output().sdr;assert!((dial.exposure+1.).abs()<1e-6);assert_eq!(dial.headroom,original.headroom);
    s.dispatch(UiAction::Invoke{command:CommandId::Undo}).unwrap();assert_eq!(s.engine.checkpoint(),checkpoint);
    s.dispatch(UiAction::Invoke{command:CommandId::Redo}).unwrap();assert_eq!(s.engine.document().output().sdr,dial);
    s.dispatch(UiAction::Invoke{command:CommandId::SoftProof}).unwrap();assert_eq!(s.proof_panel_mode(),ProofMode::Sdr);assert!(s.state.requests.is_empty());
    s.dispatch(UiAction::Invoke{command:CommandId::SdrRendition}).unwrap();assert!(s.state.requests.is_empty());assert_eq!(s.engine.document().output().sdr,dial);
}

#[test]
fn hdr_curves_default_to_log_domain_with_reference_white_on_the_axis() {
    use layer_core::EffectValue;
    use layer_core::color::SampleDepth;
    let mut document = Document::new(layer_core::PortableId::random(), 32, 32, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = SampleDepth::F16;
    let renderer = Recorder { color: document.composition().color, ..Default::default() };
    let mut s = UiSession::new(renderer, document, [32, 32], Platform::Gtk).unwrap();
    s.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "curves".into() } }).unwrap();
    let id = s.state.layer_properties.layer.unwrap();
    let effect = s.engine.document().scene().effect(occurrence_handle(id).unwrap()).unwrap();
    assert_eq!(effect.choice("domain"), Some("log_hdr"));
    assert_eq!(s.state.layer_properties.curve_max, Some(16.));
    assert_eq!(s.state.layer_properties.curve_white, Some(8. / 12.));
    let set = |key: &str, value| UiAction::Effect { action: EffectAction::Set { layer: id, key: key.into(), value } };
    assert!(s.dispatch(set("domain", EffectValue::Choice(2))).is_err());
    s.dispatch(set("domain", EffectValue::Choice(0))).unwrap();
    assert_eq!(s.state.layer_properties.curve_max, None);
    assert_eq!(s.state.layer_properties.curve_white, None);
}

#[test]
fn phased_proof_controls_commit_once() {
    use crate::proof_panel::{apply, ProofAction, SdrControlEdit};
    let mut document=Document::new(layer_core::PortableId::random(),32,32, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth=layer_core::color::SampleDepth::F32;
    let mut s=UiSession::new(Recorder{color:document.composition().color,..Default::default()},document,[32,32], Platform::Gtk).unwrap();
    let checkpoint=s.engine.checkpoint();
    for (phase,steps) in [(ContactPhase::Down,1.),(ContactPhase::Move,1.),(ContactPhase::Up,0.)] {
        apply(&mut s,ProofAction::Control{part:1,edit:SdrControlEdit::Step{axis:0,steps},phase:Some(phase),document_epoch:None}).unwrap();
    }
    assert!((s.engine.document().output().sdr.exposure-0.08).abs()<1e-6);
    s.dispatch(UiAction::Invoke{command:CommandId::Undo}).unwrap();
    assert_eq!(s.engine.checkpoint(),checkpoint);
    apply(&mut s,ProofAction::Number{key:"exposure".into(),value:1.,phase:Some(ContactPhase::Down),document_epoch:None,contact:None}).unwrap();
    apply(&mut s,ProofAction::Number{key:"exposure".into(),value:1.,phase:Some(ContactPhase::Cancel),document_epoch:None,contact:None}).unwrap();
    assert_eq!(s.engine.checkpoint(),checkpoint);
    assert_eq!(s.engine.document().output().sdr.exposure,0.);
}

#[test]
fn stale_document_epoch_proof_actions_drop_silently_while_current_epoch_applies() {
    use crate::proof_panel::{ProofAction, SdrControlEdit, apply};
    let mut document = Document::new(
        layer_core::PortableId::random(),
        32,
        32,
        layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() },
    );
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = layer_core::color::SampleDepth::F32;
    let mut s = UiSession::new(
        Recorder { color: document.composition().color, ..Default::default() },
        document,
        [32, 32],
        Platform::Gtk,
    ).unwrap();
    let current = s.state.document_file.epoch;
    let stale = current + 1;
    let mut initial = s.engine.document().output().sdr;
    initial.exposure = 0.45;
    apply(&mut s, ProofAction::Rendition { phase: ContactPhase::Down, recipe: initial, document_epoch: Some(current) }).unwrap();
    apply(&mut s, ProofAction::Rendition { phase: ContactPhase::Up, recipe: initial, document_epoch: Some(current) }).unwrap();
    apply(&mut s, ProofAction::Mode { mode: ProofMode::Sdr, document_epoch: Some(current) }).unwrap();
    let saved_sdr = s.engine.document().output().sdr;
    let saved_checkpoint = s.engine.checkpoint();

    let g = crate::parameter_pad::ParameterDialGeometry::new(256.).unwrap();
    let origin = g.arcs[0].point(0.5);
    let point = g.arcs[0].point(0.2);
    let mut other = saved_sdr;
    other.exposure = -1.2;
    for action in [
        ProofAction::Mode { mode: ProofMode::Print, document_epoch: Some(stale) },
        ProofAction::Number { key: "exposure".into(), value: -0.9, phase: None, document_epoch: Some(stale), contact: None },
        ProofAction::Control { part: 3, edit: SdrControlEdit::Reset, phase: None, document_epoch: Some(stale) },
        ProofAction::Dial { phase: ContactPhase::Down, size: 256., origin, point, document_epoch: Some(stale), contact: None },
        ProofAction::Dial { phase: ContactPhase::Move, size: 256., origin, point, document_epoch: Some(stale), contact: None },
        ProofAction::Dial { phase: ContactPhase::Up, size: 256., origin, point, document_epoch: Some(stale), contact: None },
        ProofAction::Rendition { phase: ContactPhase::Down, recipe: other, document_epoch: Some(stale) },
        ProofAction::Rendition { phase: ContactPhase::Up, recipe: other, document_epoch: Some(stale) },
    ] {
        let change = apply(&mut s, action).unwrap();
        assert_eq!(change.regions, 0);
        assert!(!change.needs_present());
    }
    assert_eq!(s.proof_panel_mode(), ProofMode::Sdr);
    assert_eq!(s.engine.document().output().sdr, saved_sdr);
    assert_eq!(s.engine.checkpoint(), saved_checkpoint);

    apply(&mut s, ProofAction::Number { key: "exposure".into(), value: -0.5, phase: None, document_epoch: Some(current), contact: None }).unwrap();
    assert!((s.engine.document().output().sdr.exposure + 0.5).abs() < 1e-6);
    assert_ne!(s.engine.checkpoint(), saved_checkpoint);
}

#[test]
fn two_color_brushes_use_panel_foreground_and_background_regardless_of_selected_swatch() {
    use layer_core::color::{RgbColor, RgbSpace};
    let mut s = session(Platform::Gtk);
    let olive = RgbColor::new(RgbSpace::Srgb, [0.5, 0.5, 0.1, 1.]).unwrap();
    let red = RgbColor::new(RgbSpace::Srgb, [0.7, 0.1, 0.1, 1.]).unwrap();
    let cyan = RgbColor::new(RgbSpace::Srgb, [0.1, 0.7, 0.8, 1.]).unwrap();
    let gold = RgbColor::new(RgbSpace::Srgb, [0.9, 0.75, 0.1, 1.]).unwrap();
    let space = s.engine.document().composition().color.space;
    let lin = |c: RgbColor| c.linear_in(space).unwrap();

    for (slot, color) in [(ColorSlot::Foreground, olive), (ColorSlot::Background, red)] {
        s.dispatch(UiAction::Color { action: ColorAction::SetSlot { slot, color } }).unwrap();
    }

    s.select_brush(DefaultBrushPreset::DoubleLoadedAcrylicFlat as u32).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Foreground } }).unwrap();
    assert_eq!(s.engine.configured_brush().color_rgba_linear, lin(olive));
    assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_rgba_linear, lin(red));

    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
    assert_eq!(s.engine.configured_brush().color_rgba_linear, lin(olive));
    assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_rgba_linear, lin(red));

    s.dispatch(UiAction::Color { action: ColorAction::SetSlot { slot: ColorSlot::Foreground, color: gold } }).unwrap();
    assert_eq!(s.engine.configured_brush().color_rgba_linear, lin(gold));
    assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_rgba_linear, lin(red));

    s.dispatch(UiAction::Color { action: ColorAction::SetSlot { slot: ColorSlot::Background, color: cyan } }).unwrap();
    assert_eq!(s.engine.configured_brush().color_rgba_linear, lin(gold));
    assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_rgba_linear, lin(cyan));

    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Temporary } }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Definition { color: olive } }).unwrap();
    assert_eq!(s.engine.configured_brush().color_rgba_linear, lin(olive));
    assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_rgba_linear, lin(cyan));

    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
    assert_eq!(s.engine.configured_brush().color_rgba_linear, lin(gold));
    assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_rgba_linear, lin(cyan));

    s.dispatch(UiAction::Color { action: ColorAction::Swap }).unwrap();
    assert_eq!(s.engine.configured_brush().color_rgba_linear, lin(cyan));
    assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_rgba_linear, lin(gold));

    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
    assert_eq!(s.engine.configured_brush().color_rgba_linear, lin(gold));
    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Foreground } }).unwrap();
    assert_eq!(s.engine.configured_brush().color_rgba_linear, lin(cyan));

    s.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
    assert_eq!(s.engine.configured_brush().color_rgba_linear, lin(gold));
    s.dispatch(UiAction::SetToolSetting { id: "stamp_secondary_jitter".into(), value: 0.5 }).unwrap();
    assert_eq!(s.engine.configured_brush().color_rgba_linear, lin(cyan));
    assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_rgba_linear, lin(gold));

    s.dispatch(UiAction::SetToolSetting { id: "stamp_secondary_jitter".into(), value: 0.0 }).unwrap();
    assert_eq!(s.engine.configured_brush().color_rgba_linear, lin(gold));
    s.dispatch(UiAction::SetToolSetting { id: "stamp_secondary_jitter@pressure".into(), value: 0.6 }).unwrap();
    assert_eq!(s.engine.configured_brush().color_rgba_linear, lin(cyan));
    assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_rgba_linear, lin(gold));
}

#[test]
fn this_brush_uses_stored_second_color_and_ignores_swatch_changes() {
    use crate::{BrushSettingsAction, BrushSettingsSection};
    use layer_core::color::{RgbColor, RgbSpace};
    let mut s = session(Platform::Gtk);
    let space = s.engine.document().composition().color.space;
    let lin = |c: RgbColor| c.linear_in(space).unwrap();
    let teal = RgbColor::new(RgbSpace::Srgb, [0.1, 0.7, 0.65, 1.]).unwrap();
    let red = RgbColor::new(RgbSpace::Srgb, [0.8, 0.1, 0.1, 1.]).unwrap();
    let blue = RgbColor::new(RgbSpace::Srgb, [0.1, 0.2, 0.85, 1.]).unwrap();
    let yellow = RgbColor::new(RgbSpace::Srgb, [0.95, 0.85, 0.1, 1.]).unwrap();

    for (slot, color) in [(ColorSlot::Foreground, red), (ColorSlot::Background, blue)] {
        s.dispatch(UiAction::Color { action: ColorAction::SetSlot { slot, color } }).unwrap();
    }

    for preset in [
        DefaultBrushPreset::DoubleLoadedAcrylicFlat,
        DefaultBrushPreset::Paintbrush,
    ] {
        s.select_brush(preset as u32).unwrap();
        if preset == DefaultBrushPreset::Paintbrush {
            s.dispatch(UiAction::SetToolSetting { id: "stamp_secondary_jitter".into(), value: 0.5 }).unwrap();
        }
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();

        let view = s.state.brush_settings.as_ref().unwrap();
        let color_group = view.group(BrushSettingsSection::Color).unwrap();
        let choice = color_group.choices.iter().find(|c| c.id() == Some("secondary_color_source")).unwrap();
        assert_eq!(choice.in_tool_panel, None);
        assert!(color_group.colors.is_empty());
        assert!(!s.state.tool_panel_settings().any(|t| t.id == "secondary_color_source"));

        s.dispatch(UiAction::SetToolSetting { id: "secondary_color_source".into(), value: 1.0 }).unwrap();
        let view = s.state.brush_settings.as_ref().unwrap();
        assert_eq!(view.group(BrushSettingsSection::Color).unwrap().colors.len(), 1);

        s.dispatch(UiAction::BrushSettings {
            action: BrushSettingsAction::SetColor { id: "secondary_color".into(), color: teal },
        }).unwrap();
        assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_rgba_linear, lin(teal));

        s.dispatch(UiAction::Color { action: ColorAction::SetSlot { slot: ColorSlot::Background, color: yellow } }).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::Swap }).unwrap();
        assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_rgba_linear, lin(teal));

        s.dispatch(UiAction::SetToolSetting { id: "secondary_color_source".into(), value: 0.0 }).unwrap();
        assert!(s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Color).unwrap().colors.is_empty());
        assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_rgba_linear, lin(red));

        s.dispatch(UiAction::SetToolSetting { id: "secondary_color_source".into(), value: 1.0 }).unwrap();
        assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_rgba_linear, lin(teal));
        s.dispatch(UiAction::Color { action: ColorAction::SetSlot { slot: ColorSlot::Foreground, color: red } }).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::SetSlot { slot: ColorSlot::Background, color: blue } }).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Foreground } }).unwrap();
    }
}

#[test]
fn color_panel_paint_keeps_held_second_color_across_strokes_and_reload() {
    use crate::{BrushSettingsAction, BrushSettingsSection};
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_core::SecondColorSource;
    let english = Localizer::shared(UiLanguage::English);
    let mut s = session(Platform::Gtk);
    let space = s.engine.document().composition().color.space;
    let lin = |c: RgbColor| c.linear_in(space).unwrap();
    let white = RgbColor::new(RgbSpace::Srgb, [1., 1., 1., 1.]).unwrap();
    let navy = RgbColor::new(RgbSpace::Srgb, [0.1, 0.2, 0.7, 1.]).unwrap();
    let dlaf = DefaultBrushPreset::DoubleLoadedAcrylicFlat as u32;
    let held_orange = crate::tools::defaults(DefaultBrushPreset::DoubleLoadedAcrylicFlat)
        .color_dynamics
        .secondary_color_rgba_linear;

    for (slot, color) in [(ColorSlot::Foreground, navy), (ColorSlot::Background, white)] {
        s.dispatch(UiAction::Color { action: ColorAction::SetSlot { slot, color } }).unwrap();
    }
    s.select_brush(dlaf).unwrap();
    assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_source, SecondColorSource::ColorPanel);
    assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_rgba_linear, lin(white));

    let stroke = |session: &mut UiSession<Recorder>, seq: u64| {
        let mut down = event(session, seq, PenPhase::Down, 0.8);
        down.surface_position = Point { x: 120., y: 120. };
        session.pen(down);
        let mut mov = event(session, seq + 1, PenPhase::Move, 0.8);
        mov.surface_position = Point { x: 240., y: 120. };
        session.pen(mov);
        let mut up = event(session, seq + 2, PenPhase::Up, 0.0);
        up.surface_position = Point { x: 240., y: 120. };
        session.pen(up);
        session.frame(seq + 3, seq + 10).unwrap();
    };
    stroke(&mut s, 10);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "secondary_color_source".into(), value: 1.0 }).unwrap();
    assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_rgba_linear, held_orange);
    let swatch = s.state.brush_settings.as_ref().unwrap()
        .group(BrushSettingsSection::Color).unwrap()
        .colors.iter().find(|c| c.id == "secondary_color").unwrap();
    let swatch_lin = swatch.color.linear_in(space).unwrap();
    for (a, b) in swatch_lin.into_iter().zip(held_orange) {
        assert!((a - b).abs() < 1e-4, "swatch={swatch_lin:?} held={held_orange:?}");
    }

    s.dispatch(UiAction::SetToolSetting { id: "secondary_color_source".into(), value: 0.0 }).unwrap();
    stroke(&mut s, 40);
    let saved = serde_json::to_string(&s.editing_state()).unwrap();
    let restored = crate::EditingState::restore(&saved, &english);
    let mut reloaded = session(Platform::Gtk);
    reloaded.restore_editing(restored).unwrap();
    assert_eq!(reloaded.engine.configured_brush().color_dynamics.secondary_color_source, SecondColorSource::ColorPanel);
    assert_eq!(reloaded.engine.configured_brush().color_dynamics.secondary_color_rgba_linear, lin(white));

    stroke(&mut reloaded, 70);
    reloaded.dispatch(UiAction::SetToolSetting { id: "secondary_color_source".into(), value: 1.0 }).unwrap();
    assert_eq!(reloaded.engine.configured_brush().color_dynamics.secondary_color_rgba_linear, held_orange);
}

#[test]
fn old_saved_brush_and_pack_without_secondary_color_source_open_as_color_panel_keeping_color() {
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_core::SecondColorSource;
    let english = Localizer::shared(UiLanguage::English);
    let teal = RgbColor::new(RgbSpace::Srgb, [0.1, 0.7, 0.65, 1.]).unwrap();
    let red = RgbColor::new(RgbSpace::Srgb, [0.8, 0.1, 0.1, 1.]).unwrap();
    let blue = RgbColor::new(RgbSpace::Srgb, [0.1, 0.2, 0.85, 1.]).unwrap();
    let own = crate::tools::OWN_BRUSH_FIRST;
    let dlaf = DefaultBrushPreset::DoubleLoadedAcrylicFlat as u32;

    let saved_json = serde_json::json!({
        "version": 1,
        "tools": {
            "colors": {
                dlaf.to_string(): { "secondary_color": teal }
            },
            "brushes": {
                own.to_string(): {
                    "base": dlaf,
                    "name": "Saved Double",
                    "settings": {},
                    "colors": { "secondary_color": teal }
                }
            }
        }
    });
    let restored = crate::EditingState::restore(&saved_json.to_string(), &english);
    let mut s = session(Platform::Gtk);
    s.restore_editing(restored).unwrap();
    let space = s.engine.document().composition().color.space;
    for (slot, color) in [(ColorSlot::Foreground, red), (ColorSlot::Background, blue)] {
        s.dispatch(UiAction::Color { action: ColorAction::SetSlot { slot, color } }).unwrap();
    }

    for id in [dlaf, own] {
        s.select_brush(id).unwrap();
        assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_source, SecondColorSource::ColorPanel);
        assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_rgba_linear, blue.linear_in(space).unwrap());
        s.dispatch(UiAction::SetToolSetting { id: "secondary_color_source".into(), value: 1.0 }).unwrap();
        assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_source, SecondColorSource::Brush);
        assert_eq!(s.engine.configured_brush().color_dynamics.secondary_color_rgba_linear == teal.linear_in(space).unwrap(), id == dlaf);
    }

    let uid = layer_core::PortableId::random();
    let old_pack = serde_json::json!({
        "format": crate::brush_pack::BRUSH_ARCHIVE_FORMAT,
        "version": crate::brush_pack::BRUSH_ARCHIVE_VERSION,
        "kind": "pack",
        "brushes": [{
            "uid": uid,
            "base": "builtin:DoubleLoadedAcrylicFlat",
            "name": "Pack Double",
            "settings": {},
            "colors": { "secondary_color": teal }
        }]
    });
    let parsed = crate::brush_pack::parse_manifest_strict(&serde_json::to_vec(&old_pack).unwrap()).unwrap();
    let snap = parsed.brushes[0].to_snapshot().unwrap();
    assert_eq!(snap.color_dynamics.secondary_color_source, SecondColorSource::ColorPanel);
    assert_eq!(snap.color_dynamics.secondary_color_rgba_linear, teal.linear_in(RgbSpace::Srgb).unwrap());

    let new_pack = serde_json::json!({
        "format": crate::brush_pack::BRUSH_ARCHIVE_FORMAT,
        "version": crate::brush_pack::BRUSH_ARCHIVE_VERSION,
        "kind": "pack",
        "brushes": [{
            "uid": uid,
            "base": "builtin:DoubleLoadedAcrylicFlat",
            "name": "Pack Own Color",
            "settings": { "secondary_color_source": 1.0 },
            "colors": { "secondary_color": teal }
        }]
    });
    let parsed_new = crate::brush_pack::parse_manifest_strict(&serde_json::to_vec(&new_pack).unwrap()).unwrap();
    let snap_new = parsed_new.brushes[0].to_snapshot().unwrap();
    assert_eq!(snap_new.color_dynamics.secondary_color_source, SecondColorSource::Brush);
    assert_eq!(snap_new.color_dynamics.secondary_color_rgba_linear, teal.linear_in(RgbSpace::Srgb).unwrap());
}

#[test]
fn unreadable_secondary_color_source_falls_back_to_color_panel_without_error() {
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_core::SecondColorSource;
    let english = Localizer::shared(UiLanguage::English);
    let teal = RgbColor::new(RgbSpace::Srgb, [0.1, 0.7, 0.65, 1.]).unwrap();
    let own = crate::tools::OWN_BRUSH_FIRST;
    let dlaf = DefaultBrushPreset::DoubleLoadedAcrylicFlat as u32;
    let uid = layer_core::PortableId::random();

    for bad in [
        serde_json::json!("bogus"),
        serde_json::json!(99.0),
        serde_json::json!(-1.0),
        serde_json::json!(0.5),
        serde_json::json!(null),
    ] {
        let editing_json = serde_json::json!({
            "version": 1,
            "tools": {
                "overrides": { dlaf.to_string(): { "secondary_color_source": bad } },
                "colors": { dlaf.to_string(): { "secondary_color": teal } },
                "brushes": {
                    own.to_string(): {
                        "base": dlaf,
                        "name": "Bad Value",
                        "settings": { "secondary_color_source": bad },
                        "colors": { "secondary_color": teal }
                    }
                }
            }
        });
        let restored = crate::EditingState::restore(&editing_json.to_string(), &english);
        restored.validate().unwrap();
        for id in [dlaf, own] {
            let brush = restored.tools.brush(id).unwrap();
            assert_eq!(brush.color_dynamics.secondary_color_source, SecondColorSource::ColorPanel, "bad={bad}");
            assert_eq!(brush.color_dynamics.secondary_color_rgba_linear == teal.linear_in(RgbSpace::Srgb).unwrap(), id == dlaf, "bad={bad}");
        }

        let pack_json = serde_json::json!({
            "format": crate::brush_pack::BRUSH_ARCHIVE_FORMAT,
            "version": crate::brush_pack::BRUSH_ARCHIVE_VERSION,
            "kind": "pack",
            "brushes": [{
                "uid": uid,
                "base": "builtin:DoubleLoadedAcrylicFlat",
                "name": "Pack Bad Value",
                "settings": { "secondary_color_source": bad },
                "colors": { "secondary_color": teal }
            }]
        });
        let manifest = crate::brush_pack::parse_manifest_strict(&serde_json::to_vec(&pack_json).unwrap()).unwrap();
        let snap = manifest.brushes[0].to_snapshot().unwrap();
        assert_eq!(snap.color_dynamics.secondary_color_source, SecondColorSource::ColorPanel, "pack bad={bad}");
        assert_eq!(snap.color_dynamics.secondary_color_rgba_linear, teal.linear_in(RgbSpace::Srgb).unwrap(), "pack bad={bad}");

        let mut dyn_val = serde_json::to_value(layer_core::BrushColorDynamics::default()).unwrap();
        dyn_val["secondary_color_source"] = bad.clone();
        let decoded: layer_core::BrushColorDynamics = serde_json::from_value(dyn_val).unwrap();
        assert_eq!(decoded.secondary_color_source, SecondColorSource::ColorPanel, "core bad={bad}");
    }
}

fn p28_gradient_session(tool:bool)->UiSession<Recorder>{
    let mut app=session(Platform::Gtk);
    if tool{invoke(&mut app,CommandId::Gradient);}else{app.dispatch(UiAction::Effect{action:EffectAction::Insert{effect:"gradient_map".into()}}).unwrap();}
    app.reveal_panel(Panel::Properties).unwrap();app.frame(1,1).unwrap();app
}
fn p28_destination(app:&UiSession<Recorder>,tool:bool)->crate::GradientDestination{
    if tool{crate::GradientDestination::Tool{epoch:app.state.document_file.epoch}}
    else{crate::GradientDestination::Effect{layer:app.state.layer_properties.layer.unwrap(),key:"gradient".into(),epoch:app.state.layer_properties.epoch}}
}
fn p28_control(app:&UiSession<Recorder>)->&crate::PropertyControl{
    app.state.tool_extra.iter().find_map(|option|match option {crate::ToolOption::Gradient(control)=>Some(control.as_ref()),_=>None})
        .unwrap_or_else(||app.state.layer_properties.controls.iter().find(|c|c.key=="gradient").unwrap())
}
fn p28_definition(app:&UiSession<Recorder>)->layer_core::GradientDefinition{
    let control=p28_control(app);
    let layer_core::EffectValue::Gradient(value)=&control.value else{panic!("gradient control")};value.clone()
}
fn p28_gradient_edit(app:&mut UiSession<Recorder>,target:crate::GradientDestination,edit:crate::GradientEdit){
    app.dispatch(UiAction::Effect{action:EffectAction::Gradient{target,edit}}).unwrap();
}
#[test]
fn shared_gradient_destinations_bound_stops_and_preserve_exact_close_neighbors(){
    use crate::GradientEdit as G;
    for tool in [false,true]{
        let mut app=p28_gradient_session(tool);
        for position in [0.5,f32::from_bits(0.5_f32.to_bits()+1)]{
            let target=p28_destination(&app,tool);p28_gradient_edit(&mut app,target,G::Stop{index:None,position,color:None,remove:false});
        }
        let close=p28_definition(&app);assert_eq!(close.stops.len(),4);assert_eq!(close.stops[2].position.to_bits(),0.5_f32.to_bits()+1);
        let target=p28_destination(&app,tool);p28_gradient_edit(&mut app,target,G::Stop{index:Some(1),position:0.6,color:None,remove:false});
        assert_eq!(p28_definition(&app).stops[1].position,0.5);
        for i in 1..40{let target=p28_destination(&app,tool);p28_gradient_edit(&mut app,target,G::Stop{index:None,position:i as f32/41.,color:None,remove:false});}
        assert_eq!(p28_definition(&app).stops.len(),32);
        let original=p28_definition(&app);
        let target=p28_destination(&app,tool);p28_gradient_edit(&mut app,target,G::Stop{index:Some(0),position:0.4,color:None,remove:true});assert_eq!(p28_definition(&app),original);
        while p28_definition(&app).stops.len()>2{let target=p28_destination(&app,tool);p28_gradient_edit(&mut app,target,G::Stop{index:Some(1),position:0.,color:None,remove:true});}
        let target=p28_destination(&app,tool);p28_gradient_edit(&mut app,target,G::Stop{index:Some(1),position:0.4,color:None,remove:true});assert_eq!(p28_definition(&app).stops.len(),2);
    }
}
#[test]
fn shared_gradient_gestures_cancel_and_commit_one_destination_appropriate_history(){
    use crate::GradientEdit as G;
    for tool in [false,true]{for cancel in [false,true]{
        let mut app=p28_gradient_session(tool);let original=p28_definition(&app);let checkpoint=app.engine.checkpoint();let target=p28_destination(&app,tool);
        for (phase,position) in [(ContactPhase::Down,0.25),(ContactPhase::Move,0.4),(if cancel{ContactPhase::Cancel}else{ContactPhase::Up},0.6)]{
            app.dispatch(UiAction::Effect{action:EffectAction::Gesture{phase,action:Box::new(EffectAction::Gradient{target:target.clone(),edit:G::Stop{index:if phase==ContactPhase::Down{None}else{Some(1)},position,color:None,remove:false}})}}).unwrap();
        }
        if cancel{assert_eq!(p28_definition(&app),original);assert_eq!(app.engine.checkpoint(),checkpoint);}
        else{assert_eq!(p28_definition(&app).stops.len(),3);assert_eq!(p28_definition(&app).stops[1].position,0.6);
            if tool{assert_eq!(app.engine.checkpoint(),checkpoint);}else{invoke(&mut app,CommandId::Undo);assert_eq!(p28_definition(&app),original);assert_eq!(app.engine.checkpoint(),checkpoint);invoke(&mut app,CommandId::Redo);assert_eq!(p28_definition(&app).stops[1].position,0.6);}}
    }}
}
#[test]
fn shared_gradient_tool_retains_settings_and_stale_destinations_do_not_edit(){
    use crate::{GradientEdit as G,GradientDestination as D};
    let mut app=p28_gradient_session(true);let checkpoint=app.engine.checkpoint();
    for edit in [G::Interpolation{value:layer_core::ColorMixSpace::LinearRgb},G::Reverse]{let target=p28_destination(&app,true);p28_gradient_edit(&mut app,target,edit);}
    let expected=p28_definition(&app);invoke(&mut app,CommandId::Hand);
    assert!(!app.state.tool_extra.iter().any(|option|matches!(option,crate::ToolOption::Gradient(_))),"leaving Gradient retires its tool option");
    invoke(&mut app,CommandId::Gradient);
    assert_eq!(p28_definition(&app),expected);
    let target=D::Tool{epoch:app.state.document_file.epoch.wrapping_sub(1)};p28_gradient_edit(&mut app,target,G::Reset);assert_eq!(p28_definition(&app),expected);assert_eq!(app.engine.checkpoint(),checkpoint);
    let mut app=p28_gradient_session(false);let original=p28_definition(&app);let checkpoint=app.engine.checkpoint();let target=D::Effect{layer:app.state.layer_properties.layer.unwrap(),key:"gradient".into(),epoch:app.state.layer_properties.epoch.wrapping_sub(1)};
    p28_gradient_edit(&mut app,target,G::Interpolation{value:layer_core::ColorMixSpace::Classic});assert_eq!(p28_definition(&app),original);assert_eq!(app.engine.checkpoint(),checkpoint);
}

#[test]
fn shared_gradient_stale_gesture_down_cannot_acquire_tool_or_effect_owner(){
    use crate::{GradientDestination as D,GradientEdit as G};
    for tool in [false,true]{
        let mut app=p28_gradient_session(tool);let original=p28_definition(&app);let checkpoint=app.engine.checkpoint();
        let target=if tool{D::Tool{epoch:app.state.document_file.epoch.wrapping_sub(1)}}else{D::Effect{layer:app.state.layer_properties.layer.unwrap(),key:"gradient".into(),epoch:app.state.layer_properties.epoch.wrapping_sub(1)}};
        app.dispatch(UiAction::Effect{action:EffectAction::Gesture{phase:ContactPhase::Down,action:Box::new(EffectAction::Gradient{target,edit:G::Stop{index:None,position:0.5,color:None,remove:false}})}}).unwrap();
        assert_eq!(p28_definition(&app),original);assert_eq!(app.engine.checkpoint(),checkpoint);
        assert!(app.effect_gesture.is_none(),"stale effect destination owns gesture");
        assert!(app.layer_interaction.gradient_before.is_none(),"stale tool destination owns gesture");
    }
}

#[test]
fn shared_gradient_tool_option_preserves_layer_properties_and_panel_placement(){
    let mut app=p28_gradient_session(false);
    let properties=serde_json::to_value(&app.state.layer_properties).unwrap();
    let layout=serde_json::to_value(&app.state.workspace.layout).unwrap();
    invoke(&mut app,CommandId::Gradient);
    assert_eq!(serde_json::to_value(&app.state.layer_properties).unwrap(),properties);
    assert_eq!(serde_json::to_value(&app.state.workspace.layout).unwrap(),layout);
    assert!(matches!(p28_control(&app).gradient.as_ref().unwrap().destination,crate::GradientDestination::Tool{..}));
    let editor=app.state.tool_extra.iter().position(|option|matches!(option,crate::ToolOption::Gradient(_))).unwrap();
    assert!(editor>0);
    let crate::ToolOption::Choice{id,segmented,items,..}=&app.state.tool_extra[editor-1] else{panic!("shape must precede editor")};
    assert_eq!(*id,"gradient-shape");assert!(*segmented);assert!(!items.is_empty());
    let serialized=serde_json::to_value(p28_control(&app).gradient.as_ref().unwrap()).unwrap();
    for removed in ["shape","shapes","dither_label"]{assert!(serialized.get(removed).is_none());}

    let target=p28_destination(&app,true);p28_gradient_edit(&mut app,target,crate::GradientEdit::Interpolation{value:layer_core::ColorMixSpace::Classic});
    assert_eq!(serde_json::to_value(&app.state.layer_properties).unwrap(),properties);
}

#[test]
fn shared_gradient_shapes_are_independent_of_workspace_tool_groups(){
    for platform in [Platform::Gtk,Platform::Web,Platform::Android] {
        let mut app=session(platform);
        for preset in [WorkspacePreset::Painter,WorkspacePreset::Illustrator,WorkspacePreset::Photographer] {
            app.dispatch(UiAction::RestoreWorkspace {workspace:Box::new(WorkspaceState {
                layout:preset.layout(platform),..WorkspaceState::default()
            })}).unwrap();
            invoke(&mut app,CommandId::Gradient);
            let shapes=app.state.tool_extra.iter().find_map(|option|match option {
                crate::ToolOption::Choice {id:"gradient-shape",items,..}=>Some(items.clone()),_=>None
            }).unwrap();
            assert_eq!(shapes.len(),3,"{platform:?} {preset:?}");
            for (item,shape) in shapes.into_iter().zip(layer_core::GradientShape::ALL) {
                let wrapped = app.test_wrap_control(ControlSurface::ToolPanel, item.action).unwrap();
                app.dispatch(wrapped).unwrap();
                assert_eq!(app.state.layer_tools.tool,LayerCanvasTool::Gradient {shape});
                let crate::ToolOption::Choice {items,..}=&app.state.tool_extra[0] else {panic!("shape first")};
                assert_eq!(items.iter().filter(|item|item.selected).count(),1);
            }
        }
    }
}

#[test]
fn shared_gradient_tool_edits_work_in_quick_and_saved_selection_masks() {
    use crate::GradientEdit as G;
    for saved in [false,true] {
        let mut app=p28_gradient_session(true);
        invoke(&mut app,CommandId::QuickMask);
        if saved {invoke(&mut app,CommandId::SaveSelectionLayer);}
        invoke(&mut app,CommandId::Gradient);
        assert!(app.selection_masks.target().is_some());
        let checkpoint=app.engine.checkpoint();let document=app.engine.document().clone();
        for edit in [G::Interpolation{value:layer_core::ColorMixSpace::LinearRgb},G::Stop{index:None,position:0.4,color:None,remove:false}] {
            let target=p28_destination(&app,true);p28_gradient_edit(&mut app,target,edit);
        }
        let expected=p28_definition(&app);assert_eq!(expected.interpolation,layer_core::ColorMixSpace::LinearRgb);assert_eq!(expected.stops.len(),3);
        let target=p28_destination(&app,true);
        for (phase,position) in [(ContactPhase::Down,0.5),(ContactPhase::Move,0.6),(ContactPhase::Cancel,0.6)] {
            app.dispatch(UiAction::Effect{action:EffectAction::Gesture{phase,action:Box::new(EffectAction::Gradient{target:target.clone(),edit:G::Stop{index:Some(1),position,color:None,remove:false}})}}).unwrap();
        }
        assert_eq!(p28_definition(&app),expected);assert!(app.layer_interaction.gradient_before.is_none());
        assert_eq!(app.engine.checkpoint(),checkpoint);assert_eq!(app.engine.document(),&document);
        let effect=crate::GradientDestination::Effect{layer:occurrence_token(document.working.occurrence.unwrap()),key:"gradient".into(),epoch:app.state.layer_properties.epoch};
        assert!(app.effect_action(EffectAction::Gradient{target:effect,edit:G::Reset}).is_err());
        assert_eq!(p28_definition(&app),expected);assert_eq!(app.engine.document(),&document);
    }
}

#[test]
fn shared_gradient_reverse_reorders_colors_and_keeps_uneven_adjacent_knots_valid(){
    use crate::GradientEdit as G;
    for tool in [false,true]{
        let mut app=p28_gradient_session(tool);
        for (i,position) in [0.2,0.5,f32::from_bits(0.5_f32.to_bits()+1)].into_iter().enumerate(){
            let color=layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb,[i as f32/3.,0.2,0.7,0.4]).unwrap();
            let target=p28_destination(&app,tool);p28_gradient_edit(&mut app,target,G::Stop{index:None,position,color:Some(color),remove:false});
        }
        let before=p28_definition(&app);let checkpoint=app.engine.checkpoint();
        let target=p28_destination(&app,tool);p28_gradient_edit(&mut app,target,G::Reverse);
        let reversed=p28_definition(&app);reversed.validate().unwrap();
        assert_eq!(reversed.stops.iter().map(|s|s.color).collect::<Vec<_>>(),before.stops.iter().rev().map(|s|s.color).collect::<Vec<_>>());
        assert_eq!(reversed.stops[3].position,0.8);
        assert!(reversed.stops[1].position<reversed.stops[2].position);
        assert_eq!(reversed.interpolation,before.interpolation);
        if tool{assert_eq!(app.engine.checkpoint(),checkpoint);}else{invoke(&mut app,CommandId::Undo);assert_eq!(p28_definition(&app),before);}
    }
}

#[test]
fn shared_gradient_selected_stop_follows_edits_and_receives_numeric_position(){
    use crate::{GradientEdit as G,NumericOperation};
    let selected=|app:&UiSession<Recorder>|serde_json::to_value(p28_control(app)).unwrap()["gradient"]["selected"].as_u64();
    for tool in [false,true]{
        let mut app=p28_gradient_session(tool);
        for position in [0.3,0.6]{let target=p28_destination(&app,tool);p28_gradient_edit(&mut app,target,G::Stop{index:None,position,color:None,remove:false});}
        assert_eq!(selected(&app),Some(2),"an added stop becomes selected");
        let target=p28_destination(&app,tool);let before=p28_definition(&app);
        for (phase,edit) in [(ContactPhase::Down,G::Stop{index:Some(1),position:0.3,color:None,remove:false}),(ContactPhase::Up,G::Position{index:1,operation:NumericOperation::Step{steps:0.}})]{
            app.dispatch(UiAction::Effect{action:EffectAction::Gesture{phase,action:Box::new(EffectAction::Gradient{target:target.clone(),edit})}}).unwrap();
        }
        assert_eq!(p28_definition(&app),before,"selecting a stop keeps the gradient");
        assert_eq!(selected(&app),Some(1),"pressing a stop selects it");
        let index=selected(&app).unwrap() as usize;let target=p28_destination(&app,tool);
        p28_gradient_edit(&mut app,target,G::Position{index,operation:NumericOperation::Value{value:0.35}});
        let after=p28_definition(&app);assert_eq!(after.stops[1].position,0.35);assert_eq!(after.stops[2],before.stops[2]);
        let target=p28_destination(&app,tool);p28_gradient_edit(&mut app,target,G::Reverse);assert_eq!(selected(&app),Some(2),"reverse keeps the same stop selected");
        let target=p28_destination(&app,tool);p28_gradient_edit(&mut app,target,G::Stop{index:Some(2),position:0.,color:None,remove:true});
        assert_eq!(selected(&app),Some(1),"removing a stop selects its lower neighbor");
    }
}

#[test]
fn shared_gradient_bucket_uses_selected_paint_in_artwork_and_masks(){
    use crate::GradientEdit as G;
    for mask in [false,true]{
        let mut app=p28_gradient_session(true);
        if mask{invoke(&mut app,CommandId::QuickMask);invoke(&mut app,CommandId::Gradient);}
        let selected=layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb,[0.1,0.7,0.3,0.6]).unwrap();
        if mask{app.selection_masks.colors.background=selected;}else{app.state.colors.background=selected;}
        app.dispatch(UiAction::Color{action:ColorAction::Select{slot:ColorSlot::Background}}).unwrap();
        let checkpoint=app.engine.checkpoint();let target=p28_destination(&app,true);
        p28_gradient_edit(&mut app,target,G::UseCurrentColor{index:1});
        assert_eq!(p28_definition(&app).stops[1].color,selected,"mask={mask}");
        assert_eq!(app.engine.checkpoint(),checkpoint);
    }
}

#[test]
fn shared_gradient_toolbar_admits_only_its_published_tool_destination(){
    use crate::{GradientDestination as D,GradientEdit as G};
    let mut app=p28_gradient_session(false);
    let effect=p28_destination(&app,false);
    let stale_controls = app.test_controls();
    invoke(&mut app,CommandId::Gradient);
    let target=p28_destination(&app,true);
    let controls = app.test_controls();
    let _original=p28_definition(&app);let checkpoint=app.engine.checkpoint();
    let grad = |dest: D| UiAction::Effect { action: EffectAction::Gradient { target: dest, edit: G::Reset } };
    assert!(stale_controls.find_action(ControlSurface::ToolPanel, &grad(target.clone())).is_none());
    assert!(controls.find_action(ControlSurface::ToolPanel, &grad(effect)).is_none());
    let stale_epoch=app.state.document_file.epoch.wrapping_sub(1);
    assert!(controls.find_action(ControlSurface::ToolPanel, &grad(D::Tool{epoch:stale_epoch})).is_none());
    let edit = controls.wrap_action(ControlSurface::ToolPanel, UiAction::Effect { action: EffectAction::Gradient { target, edit: G::Interpolation { value: layer_core::ColorMixSpace::Classic } } }).unwrap();
    app.dispatch(edit).unwrap();
    assert_eq!(p28_definition(&app).interpolation,layer_core::ColorMixSpace::Classic);
    assert_eq!(app.engine.checkpoint(),checkpoint);
}

#[test]
fn shared_gradient_keyboard_release_preserves_precise_position_and_one_history_edit() {
    use crate::{GradientEdit as G, NumericOperation};
    for tool in [false, true] {
        for narrow in [false, true] {
            let mut app = p28_gradient_session(tool);
            let position = f32::from_bits(0.405_f32.to_bits() + 7);
            let neighbor = f32::from_bits(position.to_bits() + 2);
            for value in [position, if narrow { neighbor } else { 0.8 }] {
                let target = p28_destination(&app, tool);
                p28_gradient_edit(&mut app, target, G::Stop { index: None, position: value, color: None, remove: false });
            }
            let original = p28_definition(&app);
            let checkpoint = app.engine.checkpoint();
            let target = p28_destination(&app, tool);
            for phase in [ContactPhase::Down, ContactPhase::Move] {
                app.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action: Box::new(
                    EffectAction::Gradient { target: target.clone(), edit: G::Position { index: 1, operation: NumericOperation::Step { steps: 1. } } }
                ) } }).unwrap();
            }
            let before_release = p28_definition(&app);
            assert_ne!(before_release, original);
            if narrow { assert_eq!(before_release.stops[1].position.to_bits(), neighbor.to_bits() - 1); }
            app.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase: ContactPhase::Up, action: Box::new(
                EffectAction::Gradient { target: target.clone(), edit: G::Position { index: 1, operation: NumericOperation::Step { steps: 0. } } }
            ) } }).unwrap();
            assert_eq!(p28_definition(&app), before_release, "release must preserve the full f32 knot position");
            if tool { assert_eq!(app.engine.checkpoint(), checkpoint); }
            else {
                invoke(&mut app, CommandId::Undo);
                assert_eq!(p28_definition(&app), original);
                assert_eq!(app.engine.checkpoint(), checkpoint);
                invoke(&mut app, CommandId::Redo);
                assert_eq!(p28_definition(&app), before_release);
            }
        }
    }
}

#[test]
fn color_slot_context_keeps_slot_identity_and_opens_shared_palettes() {
    for platform in Platform::ALL {
        let mut s = session(platform);
        let checkpoint = s.engine.checkpoint();
        for slot in [ColorSlot::Foreground, ColorSlot::Background] {
            let menu = s.context_menu(ContextTarget::ColorSlot { slot }).unwrap();
            assert_eq!(menu.sections[0][2].icon.as_deref(), Some("layer-color-swap-symbolic"));
            let actions: Vec<_> = menu.sections.into_iter().flatten().map(|entry| entry.action.unwrap()).collect();
            assert_eq!(actions.len(), 3);
            assert_eq!(actions[0], UiAction::ColorSlotMenu { slot, library: false });
            assert_eq!(actions[1], UiAction::ColorSlotMenu { slot, library: true });
            assert_eq!(actions[2], UiAction::Color { action: ColorAction::Swap });
            s.dispatch(actions[0].clone()).unwrap();
            assert!(s.state.requests.iter().any(|request| matches!(request.kind,
                HostRequestKind::ColorSlot { slot: requested, library: false } if requested == slot)));
            s.state.requests.clear();
            let change = s.dispatch(actions[1].clone()).unwrap();
            assert_ne!(change.regions & regions::BRUSH, 0);
            assert_eq!(s.state.display_colors().slot, slot);
            assert!(s.state.workspace.layout.panel_group(Panel::Palettes).is_some());
            assert_eq!(s.state.workspace.layout.active_panel(Panel::Palettes), Some(Panel::Palettes));
            assert!(s.state.requests.is_empty());
            assert_eq!(s.engine.checkpoint(), checkpoint);
        }
        for slot in [ColorSlot::Transparent, ColorSlot::Temporary] {
            assert!(s.context_menu(ContextTarget::ColorSlot { slot }).is_err());
            assert!(s.dispatch(UiAction::ColorSlotMenu { slot, library: false }).is_err());
        }
    }
}

#[test]
fn published_color_menu_reuses_its_inputs_and_updates_after_a_completed_wheel_contact() {
    let mut s = session(Platform::Gtk);
    let initial = UiSnapshot::from_state(s.state(), UiChange::default(), 0);
    let mut published = initial.publish_session(&mut s, UiChange::default(), 0);
    let slot = ContextTarget::ColorSlot { slot: ColorSlot::Foreground };
    let wheel = ContextTarget::ColorWheel;
    for target in [slot, ContextTarget::ColorSlot { slot: ColorSlot::Background }, wheel] {
        assert_eq!(published.context_menu(target).unwrap(), s.context_menu(target).unwrap());
    }
    let theme = s.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    let restyled = published.publish_session(&mut s, theme, 1);
    assert!(!restyled.color_menu_changed(&published));
    let camera = restyled.publish_session(&mut s, UiChange { regions: regions::CAMERA, ..Default::default() }, 2);
    assert!(!camera.color_menu_changed(&restyled));
    let key = KeyChord { key: "k".into(), command: true, shift: true, alt: true };
    s.state.settings.shortcuts.insert("color.swap".into(), vec![key.clone()]);
    published = camera.publish_session(&mut s, UiChange { regions: regions::SETTINGS, ..Default::default() }, 3);
    assert!(published.color_menu_changed(&camera));
    let updated = published.context_menu(slot).unwrap();
    assert_eq!(updated, s.context_menu(slot).unwrap());
    assert_eq!(updated.sections[0][2].bindings, vec![key.native_binding(Platform::Gtk)]);

    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Down }).unwrap();
    let move_change = s.dispatch(UiAction::Color { action: ColorAction::PickWheel {
        part: ColorWheelPart::Field, point: [140., 70.], size: 200.,
    } }).unwrap();
    let moved = published.publish_session(&mut s, move_change, 4);
    assert!(!moved.context_menu(wheel).unwrap().sections[0][0].enabled);
    let released = s.dispatch(UiAction::ColorContact { phase: ContactPhase::Up }).unwrap();
    assert_ne!(released.regions & regions::BRUSH, 0);
    let up = moved.publish_session(&mut s, released, 5);
    assert!(up.color_menu_changed(&moved));
    let history = up.context_menu(wheel).unwrap();
    assert_eq!(history, s.context_menu(wheel).unwrap());
    assert!(history.sections[0][0].enabled && !history.sections[0][1].enabled);
}

fn wheel_drag(s: &mut UiSession<Recorder>, points: &[[f32; 2]]) {
    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Down }).unwrap();
    for &point in points {
        s.dispatch(UiAction::Color { action: ColorAction::PickWheel { part: ColorWheelPart::Field, point, size: 200. } }).unwrap();
    }
    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Up }).unwrap();
}

fn color_touch(s: &mut UiSession<Recorder>, id: u64, phase: ContactPhase, position: [f32; 2], ms: u64) -> InputReply {
    s.input(UiInput::ColorTouch { surface: 7, id, phase, position, time_ns: ms * 1_000_000 }).unwrap()
}

fn color_tap(s: &mut UiSession<Recorder>, fingers: u64, travel: f32) -> bool {
    let handled = (0..fingers).map(|id| color_touch(s, id, ContactPhase::Down, [40. * id as f32, 0.], 1 + id).handled).last().unwrap();
    for id in 0..fingers {
        color_touch(s, id, ContactPhase::Up, [40. * id as f32 + travel, 0.], 60 + id);
    }
    handled
}

#[test]
fn each_paint_undoes_whole_wheel_contacts_and_swaps_carry_their_history() {
    let mut s = session(Platform::Gtk);
    let original = s.state.colors.clone();
    wheel_drag(&mut s, &[[140., 70.], [150., 80.], [160., 90.]]);
    let dragged = s.state.colors.foreground;
    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
    wheel_drag(&mut s, &[[60., 120.]]);
    let secondary = s.state.colors.background;
    s.dispatch(UiAction::Color { action: ColorAction::Swap }).unwrap();
    assert_eq!((s.state.colors.foreground, s.state.colors.background), (secondary, dragged));

    s.dispatch(UiAction::Color { action: ColorAction::Undo }).unwrap();
    assert_eq!((s.state.colors.foreground, s.state.colors.background), (secondary, original.foreground));
    assert_eq!(s.state.brush.color, s.state.colors.preview(original.foreground));
    s.dispatch(UiAction::Color { action: ColorAction::Undo }).unwrap();
    assert_eq!(s.state.colors.background, original.foreground);

    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Foreground } }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Undo }).unwrap();
    assert_eq!(s.state.colors.foreground, original.background);
    s.dispatch(UiAction::Color { action: ColorAction::Redo }).unwrap();
    assert_eq!(s.state.colors.foreground, secondary);
    assert_eq!(s.state.colors.background, original.foreground);
}

#[test]
fn cancelled_wheel_contacts_restore_the_paint_without_a_step() {
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Transparent } }).unwrap();
    let original = s.state.colors.clone();
    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Down }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::PickWheel { part: ColorWheelPart::Field, point: [140., 70.], size: 200. } }).unwrap();
    assert_ne!(s.state.colors, original);
    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Cancel }).unwrap();
    assert_eq!(s.state.colors, original);
    assert_eq!(s.state.brush.color, s.state.colors.preview(original.definition()));
    s.dispatch(UiAction::Color { action: ColorAction::Undo }).unwrap();
    assert_eq!(s.state.colors, original);
    let menu = s.context_menu(ContextTarget::ColorWheel).unwrap();
    assert!(menu.sections.iter().flatten().all(|item| !item.enabled));
}

#[test]
fn retargeted_color_contacts_keep_the_new_context_and_one_history_step() {
    use layer_core::color::{RgbColor, RgbSpace, SampleDepth};
    for platform in Platform::ALL {
        for terminal in [ContactPhase::Up, ContactPhase::Cancel] {
            for target in ["background", "transparent", "toggle", "shape", "slot", "slot_intensity"] {
                let mut document = Document::new(layer_core::PortableId::random(), 32, 32, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
                document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = SampleDepth::F32;
                let mut s = UiSession::new(Recorder { color: document.composition().color, ..Default::default() }, document, [32, 32], platform).unwrap();
                let original = s.state.colors.clone();
                let context = s.color_edit_context();
                s.dispatch(UiAction::ColorContact { phase: ContactPhase::Down }).unwrap();
                for stops in [2., 3.] {
                    s.dispatch(UiAction::ColorEdit { context, action: ColorAction::HdrIntensity { stops } }).unwrap();
                }
                let edited = s.state.colors.foreground;
                let color = RgbColor::new(RgbSpace::Srgb, [0.2, 0.4, 0.6, 1.]).unwrap();
                let action = match target {
                    "background" => ColorAction::Select { slot: ColorSlot::Background },
                    "transparent" => ColorAction::Select { slot: ColorSlot::Transparent },
                    "toggle" => ColorAction::ToggleTransparent,
                    "shape" => ColorAction::Shape { shape: s.state.colors.other_shapes()[0] },
                    "slot" => ColorAction::SetSlot { slot: ColorSlot::Background, color },
                    _ => ColorAction::SetSlotIntensity { slot: ColorSlot::Background, color, stops: 1. },
                };
                s.dispatch(UiAction::Color { action }).unwrap();
                let selected = s.state.colors.clone();
                s.dispatch(UiAction::ColorEdit { context, action: ColorAction::HdrIntensity { stops: 5. } }).unwrap();
                assert_eq!(s.state.colors, selected, "{platform:?} {target}: stale motion");
                s.dispatch(UiAction::ColorContact { phase: terminal }).unwrap();
                assert_eq!(s.state.colors, selected, "{platform:?} {target} {terminal:?}: stale terminal");
                if selected.background != original.background {
                    for _ in 0..2 { s.dispatch(UiAction::Color { action: ColorAction::Undo }).unwrap(); }
                    assert_eq!(s.state.colors.background, original.background);
                    s.dispatch(UiAction::Color { action: ColorAction::Redo }).unwrap();
                    assert_eq!(s.state.colors.background, selected.background);
                }
                s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Foreground } }).unwrap();
                for _ in 0..2 { s.dispatch(UiAction::Color { action: ColorAction::Undo }).unwrap(); }
                assert_eq!(s.state.colors.foreground, original.foreground);
                s.dispatch(UiAction::Color { action: ColorAction::Redo }).unwrap();
                assert_eq!(s.state.colors.foreground, edited);
            }
        }
    }
}

#[test]
fn two_and_three_finger_taps_on_a_wheel_follow_the_canvas_undo_bindings() {
    let mut s = session(Platform::Gtk);
    let original = s.state.colors.foreground;
    wheel_drag(&mut s, &[[140., 70.]]);
    let picked = s.state.colors.foreground;
    assert!(color_tap(&mut s, 2, 0.));
    assert_eq!(s.state.colors.foreground, original);
    assert!(color_tap(&mut s, 3, 0.));
    assert_eq!(s.state.colors.foreground, picked);
    assert!(!color_tap(&mut s, 1, 0.));
    color_tap(&mut s, 2, 40.);
    assert_eq!(s.state.colors.foreground, picked, "moving fingers are not a tap");

    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Down }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::PickWheel { part: ColorWheelPart::Field, point: [60., 120.], size: 200. } }).unwrap();
    assert!(!color_touch(&mut s, 0, ContactPhase::Down, [0., 0.], 1).handled);
    assert!(color_touch(&mut s, 1, ContactPhase::Down, [40., 0.], 2).handled);
    assert_eq!(s.state.colors.foreground, picked, "a second finger retires the pick");
    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Up }).unwrap();
    color_touch(&mut s, 0, ContactPhase::Up, [0., 0.], 50);
    color_touch(&mut s, 1, ContactPhase::Up, [40., 0.], 51);
    assert_eq!(s.state.colors.foreground, original);

    s.state.settings.gestures.insert("touch.tap.2".into(), "command.ZenMode".into());
    color_tap(&mut s, 2, 0.);
    assert_eq!(s.state.colors.foreground, original);
    assert!(!s.state.workspace.zen_mode);
}

#[test]
fn mask_paints_keep_a_separate_history_that_restarts_with_each_mask_edit() {
    let mut s = session(Platform::Gtk);
    let gray = s.state.colors.foreground;
    wheel_drag(&mut s, &[[140., 70.]]);
    let artwork = s.state.colors.clone();
    invoke(&mut s, CommandId::QuickMask);
    let mask = s.selection_masks.colors.clone();
    let menu = |s: &UiSession<Recorder>| s.context_menu(ContextTarget::ColorWheel).unwrap().sections.concat();
    assert!(menu(&s).iter().all(|item| !item.enabled));
    invoke(&mut s, CommandId::ResetMaskColors);
    assert!(menu(&s)[0].enabled);
    let undo = menu(&s)[0].action.clone().unwrap();
    s.dispatch(undo.clone()).unwrap();
    assert_eq!(s.selection_masks.colors.foreground, mask.foreground);
    assert_eq!(s.state.colors, artwork);
    s.dispatch(UiAction::Color { action: ColorAction::Redo }).unwrap();
    invoke(&mut s, CommandId::SwapMaskColors);
    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
    let swapped = s.selection_masks.colors.clone();
    assert_eq!(s.dispatch(undo).unwrap().regions, 0, "a menu built for another paint does nothing");
    assert_eq!(s.selection_masks.colors, swapped);
    s.dispatch(UiAction::Color { action: ColorAction::Undo }).unwrap();
    assert_eq!(s.selection_masks.colors.background, mask.foreground);
    invoke(&mut s, CommandId::QuickMask);
    assert!(s.selection_masks.target().is_none());
    s.dispatch(UiAction::Color { action: ColorAction::Undo }).unwrap();
    assert_eq!(s.state.colors.foreground, gray);
    invoke(&mut s, CommandId::QuickMask);
    assert!(menu(&s).iter().all(|item| !item.enabled));
}

#[test]
fn a_swap_during_a_wheel_contact_keeps_each_step_with_its_paint() {
    let mut s = session(Platform::Gtk);
    let original = s.state.colors.clone();
    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Down }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::PickWheel { part: ColorWheelPart::Field, point: [140., 70.], size: 200. } }).unwrap();
    let picked = s.state.colors.foreground;
    s.dispatch(UiAction::Color { action: ColorAction::Swap }).unwrap();
    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Up }).unwrap();
    assert_eq!((s.state.colors.foreground, s.state.colors.background), (original.background, picked));
    s.dispatch(UiAction::Color { action: ColorAction::Undo }).unwrap();
    assert_eq!(s.state.colors.foreground, original.background, "the white paint never changed");
    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Undo }).unwrap();
    assert_eq!(s.state.colors.background, original.foreground);
}

#[test]
fn palette_context_rename_selects_the_exact_active_swatch_and_external_commands_are_requests() {
    use layer_core::color::{RgbColor, RgbSpace};
    let mut s = session(Platform::Gtk);
    let action = |action| UiAction::Color { action: ColorAction::Library { action } };
    s.dispatch(action(ColorLibraryAction::CreatePalette { name: "Context test".into() })).unwrap();
    let palette = s.state.color_library.active;
    let color = RgbColor::new(RgbSpace::Srgb, [0.23, 0.34, 0.45, 1.0]).unwrap();
    for name in ["First", "Second"] { s.dispatch(action(ColorLibraryAction::Store { palette, name: name.into(), color })).unwrap(); }
    let ids: Vec<_> = s.state.color_library.active_palette().swatches.iter().map(|swatch| swatch.id).collect();
    s.dispatch(action(ColorLibraryAction::Use { id: ids[0] })).unwrap();
    let model = s.state.color_library.context_menu(PaletteMenuTarget::Color { id: ids[1] }, 42, s.localization()).unwrap();
    let rename = model.sections.iter().flatten().find_map(|item| match &item.action {
        Some(a @ UiAction::PaletteCommand { request: 42, command: PaletteCommand::RenameColor { id } }) if *id == ids[1] => Some(a.clone()),
        _ => None,
    }).unwrap();
    s.dispatch(rename.clone()).unwrap();
    assert_eq!(s.state.color_library.selected, Some(ids[1]));
    assert_eq!(s.state.color_library.selected_color_name(color, s.localization()), "Second");
    s.dispatch(action(ColorLibraryAction::CreatePalette { name: "Another".into() })).unwrap();
    assert_eq!(s.dispatch(rename).unwrap().regions, 0, "a stale swatch context cannot rename another palette");
    let count = s.state.color_library.palettes.len();
    s.dispatch(UiAction::PaletteCommand { request: 0, command: PaletteCommand::NewPalette }).unwrap();
    assert_eq!(s.state.color_library.palettes.len(), count);
    assert!(s.state.requests.iter().any(|r| matches!(r.kind, HostRequestKind::PaletteCommand { command: PaletteCommand::NewPalette })));
}

#[test]
fn scoped_color_contact_replacement_cannot_be_cancelled_by_an_old_terminal() {
    for platform in Platform::ALL {
        let mut s = session(platform);
        s.dispatch(UiAction::Color { action: ColorAction::Shape { shape: ColorShape::Circle } }).unwrap();
        let original = s.state.display_colors().clone();
        let action = |point| Some(ColorAction::PickWheel { part: ColorWheelPart::Field, point, size: 160. });
        let first = ColorContactScope::new(1, s.color_edit_context(), ColorContactKind::Wheel).with_contact(Some(UiSession::<Recorder>::test_contact_id(1)));
        let second = ColorContactScope::new(2, s.color_edit_context(), ColorContactKind::Wheel).with_contact(Some(UiSession::<Recorder>::test_contact_id(2)));
        s.dispatch(UiAction::ScopedColorContact { scope: first, phase: ContactPhase::Down, action: action([92., 62.]) }).unwrap();
        let first_pick = s.state.display_colors().clone();
        assert_ne!(first_pick, original);
        assert_eq!(s.dispatch(UiAction::ScopedColorContact { scope: second, phase: ContactPhase::Down, action: action([58., 88.]) }).unwrap().regions, 0);
        assert_eq!(s.state.display_colors(), &first_pick, "{platform:?}");
        for (phase, action) in [(ContactPhase::Move, action([140., 70.])), (ContactPhase::Cancel, None), (ContactPhase::Up, None)] {
            let change = s.dispatch(UiAction::ScopedColorContact { scope: second, phase, action }).unwrap();
            assert_eq!(change.regions, 0);
            assert_eq!(s.state.display_colors(), &first_pick, "{platform:?}");
        }
        s.dispatch(UiAction::ColorContact { phase: ContactPhase::Cancel }).unwrap();
        assert_eq!(s.state.display_colors(), &first_pick);
        s.dispatch(UiAction::ScopedColorContact { scope: first, phase: ContactPhase::Cancel, action: None }).unwrap();
        assert_eq!(s.state.display_colors(), &original);
        assert_eq!(s.dispatch(UiAction::ScopedColorContact { scope: second, phase: ContactPhase::Down, action: action([58., 88.]) }).unwrap().regions, 0);
        let third = ColorContactScope::new(3, s.color_edit_context(), ColorContactKind::Wheel).with_contact(Some(UiSession::<Recorder>::test_contact_id(3)));
        s.dispatch(UiAction::ScopedColorContact { scope: third, phase: ContactPhase::Down, action: action([58., 88.]) }).unwrap();
        assert_ne!(s.state.display_colors(), &original);
        s.dispatch(UiAction::ScopedColorContact { scope: third, phase: ContactPhase::Up, action: None }).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::Undo }).unwrap();
        assert_eq!(s.state.display_colors().foreground, original.foreground);
    }
}

#[test]
fn scoped_color_contact_retires_when_mask_document_or_slot_changes_even_if_context_returns() {
    let pick = |point| Some(ColorAction::PickWheel { part: ColorWheelPart::Field, point, size: 160. });
    for target in ["slot", "shape", "document", "activation", "quick_mask", "saved_mask", "mask_roundtrip"] {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::Color { action: ColorAction::Shape { shape: ColorShape::Circle } }).unwrap();
        if target == "saved_mask" { invoke(&mut s, CommandId::QuickMask); }
        let original = s.state.display_colors().clone();
        let stale = ColorContactScope::new(1, s.color_edit_context(), ColorContactKind::Wheel);
        s.dispatch(UiAction::ScopedColorContact { scope: stale, phase: ContactPhase::Down, action: pick([92., 62.]) }).unwrap();
        let held = s.state.display_colors().clone();
        match target {
            "slot" => { s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap(); }
            "shape" => { s.dispatch(UiAction::Color { action: ColorAction::Shape { shape: ColorShape::Square } }).unwrap(); }
            "document" => { s = session(Platform::Gtk); }
            "activation" => { let mut next = session(Platform::Gtk); next.inherit_window_state(&s).unwrap(); s = next; }
            "quick_mask" => { invoke(&mut s, CommandId::QuickMask); }
            "saved_mask" => { invoke(&mut s, CommandId::SaveSelectionLayer); }
            "mask_roundtrip" => { invoke(&mut s, CommandId::QuickMask); invoke(&mut s, CommandId::QuickMask); }
            _ => unreachable!(),
        }
        if matches!(target, "slot" | "shape") {
            assert_eq!(s.state.display_colors(), &held, "{target} refused while wheel held");
            s.dispatch(UiAction::ScopedColorContact { scope: stale, phase: ContactPhase::Cancel, action: None }).unwrap();
            assert_eq!(s.state.display_colors(), &original, "{target} cancel restores original");
            continue;
        }
        let current = s.state.display_colors().clone();
        let change = s.dispatch(UiAction::ScopedColorContact { scope: stale, phase: ContactPhase::Move, action: pick([58., 88.]) }).unwrap();
        assert_eq!(change.regions, 0, "{target}");
        assert_eq!(s.state.display_colors(), &current, "{target}");
        let replacement = ColorContactScope::new(2, s.color_edit_context(), ColorContactKind::Wheel);
        s.dispatch(UiAction::ScopedColorContact { scope: replacement, phase: ContactPhase::Down, action: pick([58., 88.]) }).unwrap();
        let edited = s.state.display_colors().clone();
        assert_ne!(edited, current, "{target} must edit live color");
        s.dispatch(UiAction::ScopedColorContact { scope: stale, phase: ContactPhase::Cancel, action: None }).unwrap();
        assert_eq!(s.state.display_colors(), &edited, "{target}");
        s.dispatch(UiAction::ScopedColorContact { scope: replacement, phase: ContactPhase::Cancel, action: None }).unwrap();
        assert_eq!(s.state.display_colors(), &current, "{target}");
        if target == "mask_roundtrip" {
            s.dispatch(UiAction::Color { action: ColorAction::Undo }).unwrap();
            assert_eq!(s.state.display_colors().foreground, original.foreground, "interrupted artwork contact retains its history");
        }
    }
}

#[test]
fn scoped_transparent_wheel_keeps_remembered_paint_and_rolls_back_its_own_contact() {
    for slot in [ColorSlot::Foreground, ColorSlot::Background] {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::Color { action: ColorAction::Select { slot } }).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Transparent } }).unwrap();
        let original = s.state.display_colors().clone();
        let scope = ColorContactScope::new(1, s.color_edit_context(), ColorContactKind::Wheel);
        for (phase, point) in [(ContactPhase::Down, [92., 62.]), (ContactPhase::Move, [58., 88.])] {
            s.dispatch(UiAction::ScopedColorContact { scope, phase,
                action: Some(ColorAction::PickWheel { part: ColorWheelPart::Field, point, size: 160. }) }).unwrap();
            assert_eq!(s.state.display_colors().slot, slot);
        }
        s.dispatch(UiAction::ScopedColorContact { scope, phase: ContactPhase::Cancel, action: None }).unwrap();
        assert_eq!(s.state.display_colors(), &original);
    }
}

#[test]
fn history_chords_stay_on_the_pressed_color_surface() {
    let mut s = session(Platform::Gtk);
    let original = s.state.colors.foreground;
    wheel_drag(&mut s, &[[150., 90.]]);
    let edited = s.state.colors.foreground;
    assert_ne!(edited, original);
    for (phase, surface, id) in [(ContactPhase::Down, 7, 1), (ContactPhase::Down, 8, 2),
        (ContactPhase::Up, 7, 1), (ContactPhase::Up, 8, 2)] {
        s.input(UiInput::ColorTouch { surface, id, phase, position: [40. * id as f32, 20.], time_ns: 10_000_000 + id }).unwrap();
    }
    assert_eq!(s.state.colors.foreground, edited);
    assert!(color_tap(&mut s, 2, 0.));
    assert_eq!(s.state.colors.foreground, original);
    assert!(!color_touch(&mut s, 1, ContactPhase::Up, [40., 0.], 90).handled);
}

#[test]
fn a_held_wheel_contact_publishes_the_paint_at_press_and_what_it_holds_until_it_ends() {
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::Color { action: ColorAction::Shape { shape: ColorShape::Circle } }).unwrap();
    let pick = |part, point| Some(ColorAction::PickWheel { part, point, size: 160. });
    for (pointer, field) in [(Some(PointerKind::Mouse), ColorHeld::Field), (Some(PointerKind::Pen), ColorHeld::Field), (Some(PointerKind::Touch), ColorHeld::FingerField)] {
        for (part, held, at) in [(ColorWheelPart::Field, field, [92., 62.]), (ColorWheelPart::Hue, ColorHeld::HueRing, [80., 6.])] {
            for end in [ContactPhase::Up, ContactPhase::Cancel] {
                let before = s.state.colors.definition();
                let scope = ColorContactScope::new(1, s.color_edit_context(), ColorContactKind::Wheel).by(pointer);
                s.dispatch(UiAction::ScopedColorContact { scope, phase: ContactPhase::Down, action: pick(part, at) }).unwrap();
                s.dispatch(UiAction::ScopedColorContact { scope, phase: ContactPhase::Move, action: pick(part, [at[0] - 6., at[1] + 3.]) }).unwrap();
                assert_eq!(s.scoped_color_hold(), Some((scope, ColorHold { before, held })), "{pointer:?} {part:?}");
                s.dispatch(UiAction::ScopedColorContact { scope, phase: end, action: None }).unwrap();
                assert_eq!(s.scoped_color_hold(), None, "{end:?} ends the hold");
            }
        }
    }
    let pick = |point| pick(ColorWheelPart::Field, point);
    let scope = ColorContactScope::new(2, s.color_edit_context(), ColorContactKind::Wheel);
    s.dispatch(UiAction::ScopedColorContact { scope, phase: ContactPhase::Down, action: pick([92., 62.]) }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
    assert!(s.scoped_color_hold().is_some(), "slot change is refused while wheel contact is held");
    s.dispatch(UiAction::ScopedColorContact { scope, phase: ContactPhase::Up, action: None }).unwrap();
    assert_eq!(s.scoped_color_hold(), None, "up ends the hold");
}

#[test]
fn published_snapshots_show_the_paint_a_wheel_contact_edits() {
    let pick = |point| Some(ColorAction::PickWheel { part: ColorWheelPart::Field, point, size: 160. });
    for mask in [false, true] {
        let mut s = session(Platform::Gtk);
        if mask { invoke(&mut s, CommandId::QuickMask); }
        let all = UiChange { revision: s.state().revision, regions: regions::ALL, ..Default::default() };
        let mut snap = UiSnapshot::from_state(s.state(), all, 0).publish_session(&mut s, all, 0);
        let (artwork, before) = (s.state.colors.definition(), snap.brush.colors.definition());
        assert_eq!(before, s.state.display_colors().definition(), "mask {mask}");
        let scope = ColorContactScope::new(1, s.color_edit_context(), ColorContactKind::Wheel).by(Some(PointerKind::Pen));
        for (seq, (phase, action)) in [(ContactPhase::Down, pick([92., 62.])), (ContactPhase::Move, pick([58., 88.])), (ContactPhase::Up, None)].into_iter().enumerate() {
            let change = s.dispatch(UiAction::ScopedColorContact { scope, phase, action }).unwrap();
            snap = snap.publish_session(&mut s, change, seq as u64 + 1);
            assert_eq!(snap.brush.colors.definition(), s.state.display_colors().definition(), "mask {mask} {phase:?}");
            assert_eq!(snap.color_hold.map(|(held, hold)| (held, hold.before)), (phase != ContactPhase::Up).then_some((scope, before)), "mask {mask} {phase:?}");
        }
        assert_ne!(snap.brush.colors.definition(), before, "mask {mask}");
        assert_eq!(s.state.colors.definition() == artwork, mask, "a mask pick leaves the artwork paint alone");
    }
}

#[test]
fn a_refused_export_shows_its_reason_in_a_notice_without_offering_to_restart_the_canvas() {
    let localizer=Localizer::new(crate::UiLanguage::English);
    let refusal=crate::ColorFeatureError::from(crate::DRAWING_MEMORY_EXCEEDED).message(&localizer);
    for platform in Platform::ALL {
        let mut s=session(platform);
        s.dispatch(UiAction::Invoke{command:CommandId::ExportDocument}).unwrap();
        let id=s.state.requests.iter().map(|r| r.id).find(|id| matches!(s.document_request(*id),Ok(crate::DocumentRequest::Export{..}))).unwrap();
        s.complete_document_request(id,Err(refusal.clone())).unwrap();
        assert!(s.state.host_error.is_none(),"{platform:?}");
        assert_eq!(s.state.notice.as_ref().map(|n| n.text.as_str()),Some(refusal.as_str()),"{platform:?}");
        assert!(s.state.requests.is_empty());
    }
}
