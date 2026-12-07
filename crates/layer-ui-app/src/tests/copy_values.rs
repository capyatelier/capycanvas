use super::*;
use crate::dialogs::DialogItem as D;
use layer_ui::{PreferenceId, PreferenceKind, SettingsPage};
use layer_ui_kit::components::form::FormTarget as T;

fn clipboard_writes(out: crate::UiEventOutcome) -> Vec<String> {
    out.ops.into_iter().filter_map(|op| match op {
        AppOutputOp::Effect(ctk::Effect::WriteClipboardText(text)) => Some(text),
        _ => None,
    }).collect()
}

fn refresh(h: &mut A11yHarness) { h.with_snapshot(h.snap.clone()); }

fn confirm_then_revert(h: &mut A11yHarness, author_id: &str, rest: &str, done: &str, press: impl Fn(&mut A11yHarness, accesskit::NodeId) -> crate::UiEventOutcome, expected: &str) {
    let id = h.tree().invocable(author_id).0;
    assert_eq!(h.tree().req(author_id).1.label(), Some(rest));
    assert_eq!(clipboard_writes(press(h, id)), [expected], "{author_id}");
    refresh(h);
    assert_eq!(h.tree().req(author_id).1.label(), Some(done), "{author_id} confirms");
    let due = h.host.next_timer_ns().expect("the confirmation ends on a timer");
    h.host.tick_timers(due);
    refresh(h);
    assert_eq!(h.tree().req(author_id).1.label(), Some(rest), "{author_id} reverts");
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
        let tree = h.tree();
        let button = tree.0.nodes.iter().find(|(candidate, _)| *candidate == node).unwrap_or_else(|| panic!("{id:?} has no copy button")).1.clone();
        assert_eq!(button.label(), Some("Copy"), "{id:?}");
        let at = rect_center(non_empty_bounds(&button));
        h.pointer(ContactPhase::Down, at);
        assert_eq!(clipboard_writes(h.pointer(ContactPhase::Up, at)), std::slice::from_ref(&value), "{id:?} pressed with a pointer");
        refresh(&mut h);
        let tree = h.tree();
        assert_eq!(tree.0.nodes.iter().find(|(candidate, _)| *candidate == node).unwrap().1.label(), Some("Copied"), "{id:?} confirms");
        let due = h.host.next_timer_ns().expect("the confirmation ends on a timer");
        h.host.tick_timers(due);
        refresh(&mut h);
        let tree = h.tree();
        assert_eq!(tree.0.nodes.iter().find(|(candidate, _)| *candidate == node).unwrap().1.label(), Some("Copy"), "{id:?} reverts");
        assert_eq!(clipboard_writes(h.click(node)), [value], "{id:?} pressed through accessibility");
        let due = h.host.next_timer_ns().unwrap();
        h.host.tick_timers(due);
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
    confirm_then_revert(&mut h, "copy-details", "Copy details", "Copied", |h, id| h.click(id), &report);
}

#[test]
fn a_host_error_banner_copies_its_detail_text_and_confirms_briefly() {
    let mut h = A11yHarness::windows();
    h.session.set_host_error(Some("Graphics context lost: device removed".into()));
    h.sync(vec![]);
    confirm_then_revert(&mut h, "copy-error", "Copy", "Copied", |h, id| h.click(id), "Graphics context lost: device removed");
    assert!(h.tree().invocable("restart-canvas").1.label().is_some());
}
