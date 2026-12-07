use super::*;
use crate::dialogs::DialogItem as D;
use layer_ui::{ColorEditorDialogAction, ColorSlot, HostRequestKind, PreferenceId, PreferenceKind, SettingsPage};
use layer_ui_kit::components::form::FormTarget as T;

fn clipboard_writes(out: crate::UiEventOutcome) -> Vec<String> {
    out.ops.into_iter().filter_map(|op| match op {
        AppOutputOp::Effect(ctk::Effect::WriteClipboardText(text)) => Some(text),
        _ => None,
    }).collect()
}

fn refresh(h: &mut A11yHarness) { h.with_snapshot(h.snap.clone()); }

fn label_of(h: &A11yHarness, node: accesskit::NodeId) -> Option<String> {
    h.tree().0.nodes.iter().find(|(id, _)| *id == node).and_then(|(_, node)| node.label().map(str::to_owned))
}

fn center_of(h: &A11yHarness, node: accesskit::NodeId) -> [f32; 2] {
    let tree = h.tree();
    let (_, found) = tree.0.nodes.iter().find(|(id, _)| *id == node).unwrap_or_else(|| panic!("{node:?} is not mounted"));
    rect_center(non_empty_bounds(found))
}

fn end_confirmation(h: &mut A11yHarness) {
    let due = h.host.next_timer_ns().expect("the confirmation ends on a timer");
    h.host.tick_timers(due);
    refresh(h);
}

fn copies_and_confirms(h: &mut A11yHarness, node: accesskit::NodeId, expected: &str) {
    assert_eq!(label_of(h, node).as_deref(), Some("Copy"), "{node:?}");
    assert_eq!(clipboard_writes(h.click(node)), [expected], "{node:?}");
    refresh(h);
    assert_eq!(label_of(h, node).as_deref(), Some("Copied"), "{node:?} confirms");
    end_confirmation(h);
    assert_eq!(label_of(h, node).as_deref(), Some("Copy"), "{node:?} reverts");
}

fn open_color_editor(h: &mut A11yHarness) {
    h.session.dispatch(UiAction::ColorSlotMenu { slot: ColorSlot::Foreground, library: false }).unwrap();
    let request = h.session.state().requests.iter().find(|r| matches!(r.kind, HostRequestKind::ColorSlot { .. })).unwrap().id;
    h.sync([UiAction::ColorEditor { action: ColorEditorDialogAction::Open { request } }]);
}

#[test]
fn every_about_value_has_a_copy_button_that_writes_exactly_that_value_and_confirms_briefly() {
    let mut h = A11yHarness::windows();
    h.sync([UiAction::OpenSettings { page: SettingsPage::About }]);
    let values: Vec<(PreferenceId, String)> = h.snap.preferences.as_ref().as_ref().unwrap().pages.iter().flat_map(|page| &page.groups).flat_map(|group| &group.rows)
        .filter_map(|row| match &row.kind { PreferenceKind::Info { value } => Some((row.id, value.clone())), _ => None }).collect();
    assert_eq!(values.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [PreferenceId::Version, PreferenceId::License, PreferenceId::Renderer, PreferenceId::Dedication]);
    for (id, value) in values {
        let node = dialog_node(D::Preference(id), T::Activate);
        let at = center_of(&h, node);
        h.pointer(ContactPhase::Down, at);
        assert_eq!(clipboard_writes(h.pointer(ContactPhase::Up, at)), std::slice::from_ref(&value), "{id:?} pressed with a pointer");
        refresh(&mut h);
        assert_eq!(label_of(&h, node).as_deref(), Some("Copied"), "{id:?} confirms");
        end_confirmation(&mut h);
        copies_and_confirms(&mut h, node, &value);
    }
}

#[test]
fn diagnostics_copy_details_writes_the_report_and_confirms_briefly() {
    let mut h = A11yHarness::windows();
    p6_show_panel(&mut h.session, Panel::Stats);
    h.sync(vec![]);
    let stats = h.session.renderer_stats();
    let report = stats.report.clone();
    assert!(report.starts_with("Version: "), "{report}");
    let mut next = (*h.snap).clone();
    next.stats = Arc::new(Some(stats));
    h.with_snapshot(Arc::new(next));
    let node = h.tree().invocable("copy-details").0;
    assert_eq!(label_of(&h, node).as_deref(), Some("Copy details"));
    assert_eq!(clipboard_writes(h.click(node)), [report]);
    refresh(&mut h);
    assert_eq!(label_of(&h, node).as_deref(), Some("Copied"));
    end_confirmation(&mut h);
    assert_eq!(label_of(&h, node).as_deref(), Some("Copy details"));
}

#[test]
fn a_host_error_banner_copies_its_detail_text_and_confirms_briefly() {
    let mut h = A11yHarness::windows();
    h.session.set_host_error(Some("Graphics context lost: device removed".into()));
    h.sync(vec![]);
    let node = h.tree().invocable("copy-error").0;
    copies_and_confirms(&mut h, node, "Graphics context lost: device removed");
    assert!(h.tree().invocable("restart-canvas").1.label().is_some());
}

#[test]
fn the_color_editor_hex_and_value_copy_buttons_write_their_text_and_confirm_briefly() {
    let mut h = A11yHarness::windows();
    open_color_editor(&mut h);
    let editor = &h.snap.color_editor.as_ref().unwrap().form.editor;
    let (hex, row) = (editor.hex.clone(), editor.rows[0].copy.clone());
    copies_and_confirms(&mut h, dialog_node(D::ColorHex, T::Activate), &hex);
    copies_and_confirms(&mut h, dialog_node(D::ColorValues(0), T::Activate), &row);
}

#[test]
fn a_tooltip_over_a_copy_button_switches_to_copied_while_the_pointer_stays_on_it() {
    let mut h = A11yHarness::windows();
    h.sync([UiAction::OpenSettings { page: SettingsPage::About }]);
    let node = dialog_node(D::Preference(PreferenceId::Version), T::Activate);
    let at = center_of(&h, node);
    let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let mut seq = 0;
    let mut present = |h: &mut A11yHarness, now: u64| {
        seq += 1;
        h.host.record_submitted_scene(seq);
        h.host.ack_scene_presented(seq);
        h.host.presented_hover(Some((at, mouse, Default::default())), now);
        h.host.tick_timers(now + ctk::TOOLTIP_DELAY_NS);
    };
    let tooltip = |h: &A11yHarness| match &h.host.active_tooltip_popup().expect("a tooltip is showing").kind {
        ctk::PopupKind::Tooltip(content) => content.text.to_string(),
        _ => panic!("expected a tooltip"),
    };
    present(&mut h, 1_000_000);
    assert_eq!(tooltip(&h), "Copy");
    h.pointer(ContactPhase::Down, at);
    h.pointer(ContactPhase::Up, at);
    h.host.presented_hover(Some((at, mouse, Default::default())), 500_000_000);
    refresh(&mut h);
    present(&mut h, 600_000_000);
    assert_eq!(tooltip(&h), "Copied");
    end_confirmation(&mut h);
    present(&mut h, 1_300_000_000);
    assert_eq!(tooltip(&h), "Copy");
}
