use super::*;
use layer_ui::{
    ColorAction, ColorEditorDialogAction, ColorLibraryAction, ColorSlot, HostRequestKind,
    PaletteCommand, PalettePromptAction, PressureCalibrationAction, TiltCalibrationAction,
};
use layer_ui_kit::components::header::ids::PAGE_DIALOG_NODE_ID;

fn open_palette_prompt(session: &mut UiSession<DummyRenderer>, command: PaletteCommand) {
    session.dispatch(UiAction::PaletteCommand { request: 1, command }).unwrap();
    let request = session
        .state()
        .requests
        .iter()
        .rev()
        .find(|r| matches!(r.kind, HostRequestKind::PaletteCommand { .. }))
        .unwrap()
        .id;
    session
        .dispatch(UiAction::PalettePrompt { action: PalettePromptAction::Open { request } })
        .unwrap();
}

fn open_color_editor(session: &mut UiSession<DummyRenderer>, slot: ColorSlot) {
    session.dispatch(UiAction::ColorSlotMenu { slot, library: false }).unwrap();
    let request = session
        .state()
        .requests
        .iter()
        .rev()
        .find(|r| matches!(r.kind, HostRequestKind::ColorSlot { .. }))
        .unwrap()
        .id;
    session
        .dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Open { request } })
        .unwrap();
}

fn button_center(host: &mut WorkspaceHost, label: &str) -> [f32; 2] {
    let tree = host.build_accessibility_tree();
    let (_, node) = tree
        .nodes
        .iter()
        .find(|(_, n)| n.role() == accesskit::Role::Button && n.label() == Some(label))
        .unwrap_or_else(|| panic!("missing button {label:?}"));
    let b = node.bounds().expect("button bounds");
    [(b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5]
}

#[test]
fn host_stale_palette_prompt_click_on_presented_rename_cannot_delete_unpresented_remove() {
    let vp = [1400.0, 900.0];
    let mut session = test_session_for_viewport(Platform::Gtk, [1400, 900]);
    for name in ["Palette A", "Palette B"] {
        session
            .dispatch(UiAction::Color {
                action: ColorAction::Library {
                    action: ColorLibraryAction::CreatePalette { name: name.into() },
                },
            })
            .unwrap();
    }
    let id_a = session.state().color_library.palettes.iter().find(|p| p.name == "Palette A").unwrap().id;
    let id_b = session.state().color_library.palettes.iter().find(|p| p.name == "Palette B").unwrap().id;

    open_palette_prompt(&mut session, PaletteCommand::RenamePalette { id: id_a });
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(Arc::new(snapshot_of(&mut session)), 1);
    let _ = host.build_scene(vp, 1.0, Some(true), 1);
    let save_pt = button_center(&mut host, "Save");

    open_palette_prompt(&mut session, PaletteCommand::RemovePalette { id: id_b });
    host.update_snapshot(Arc::new(snapshot_of(&mut session)), 2);

    let out = host.pointer_click(save_pt, vp, 3);
    for action in out.into_ui_actions() {
        session.dispatch_user_action(action).unwrap();
    }
    assert!(
        session.state().color_library.palettes.iter().any(|p| p.id == id_b),
        "clicking presented Rename Save after unpresented Remove opened must not delete Palette B"
    );
    assert!(session.palette_prompt_view().is_some());
}

#[test]
fn host_stale_calibration_click_on_presented_pressure_cannot_dispatch_unpresented_tilt() {
    let vp = [1400.0, 900.0];
    let mut session = test_session_for_viewport(Platform::Gtk, [1400, 900]);
    session.dispatch(UiAction::Invoke { command: CommandId::PenPressure }).unwrap();

    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(Arc::new(snapshot_of(&mut session)), 1);
    let first = host.build_scene(vp, 1.0, Some(true), 1);
    for action in first.actions {
        if matches!(action, UiAction::PressureCalibration { .. }) {
            session.dispatch(action).unwrap();
        }
    }
    host.update_snapshot(Arc::new(snapshot_of(&mut session)), 2);
    let _ = host.build_scene(vp, 1.0, Some(true), 2);
    let apply_pt = button_center(&mut host, "Apply");

    session.dispatch(UiAction::Invoke { command: CommandId::PenTilt }).unwrap();
    host.update_snapshot(Arc::new(snapshot_of(&mut session)), 3);

    let out = host.pointer_click(apply_pt, vp, 4);
    let actions: Vec<UiAction> = out.into_ui_actions().collect();
    assert!(
        actions.iter().all(|a| !matches!(
            a,
            UiAction::TiltCalibration {
                action: TiltCalibrationAction::Panel { action: PressureCalibrationAction::Apply },
                ..
            }
        )),
        "clicking presented Pressure Apply must not emit Tilt Apply: {actions:?}"
    );
}

#[test]
fn host_stale_color_editor_paste_on_presented_foreground_cannot_edit_unpresented_background() {
    let vp = [1400.0, 900.0];
    let mut session = test_session_for_viewport(Platform::Gtk, [1400, 900]);
    open_color_editor(&mut session, ColorSlot::Foreground);

    let mut host = WorkspaceHost::new();
    host.update_snapshot(Arc::new(snapshot_of(&mut session)), 1);
    let _ = host.build_scene(vp, 1.0, Some(true), 1);

    open_color_editor(&mut session, ColorSlot::Background);
    let bg_hex_before = session.color_editor_view().unwrap().form.editor.hex;
    host.update_snapshot(Arc::new(snapshot_of(&mut session)), 2);

    let out = host.paste_text(PAGE_DIALOG_NODE_ID, "#ff0000".into(), 3);
    for action in out.into_ui_actions() {
        session.dispatch_user_action(action).unwrap();
    }
    assert_eq!(
        session.color_editor_view().unwrap().form.editor.hex,
        bg_hex_before,
        "pasting into presented Foreground editor after unpresented Background opened must not overwrite Background draft"
    );
}
