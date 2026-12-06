//! Cold UI actions may carry the document epoch of the widget or draft.
//! The render owner checks it after earlier queued document work has completed.
use layer_host::NativeHost;
use layer_ui::{Bounds, ContactPhase, DockItem, TabHit, UiAction};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum Action {
    Failure {
        windows_failure: Failure,
    },
    Proof {
        windows_proof_action: layer_ui::proof_panel::ProofAction,
        windows_epoch: String,
    },
    TabDrag {
        windows_tab_drag: TabCapture,
        action: UiAction,
    },
    Document {
        windows_epoch: String,
        action: UiAction,
    },
    Ordinary(UiAction),
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Failure {
    ActionFailed,
}
#[derive(Deserialize)]
pub(crate) struct TabCapture {
    tabs: Vec<TabHit>,
    clip: Bounds,
}
impl TabCapture {
    fn valid(&self) -> bool {
        let valid = |b: Bounds| {
            [b.x, b.y, b.width, b.height]
                .into_iter()
                .all(|v| v.is_finite() && v.abs() < 1_000_000.)
                && b.width > 0.
                && b.height > 0.
        };
        !self.tabs.is_empty()
            && self.tabs.len() <= 1024
            && valid(self.clip)
            && self.tabs.iter().all(|tab| valid(tab.bounds))
    }
}
impl Action {
    pub(crate) fn allowed_while_workspace_blocked(&self) -> bool {
        let action = match self {
            Self::Ordinary(action) | Self::Document { action, .. } => action,
            Self::TabDrag { .. } | Self::Proof { .. } | Self::Failure { .. } => return false,
        };
        matches!(
            action,
            UiAction::CompleteRequest { .. }
                | UiAction::CompleteRequestFailure { .. }
                | UiAction::CloseSettings
                | UiAction::MeasureColumnDrawers { .. }
                | UiAction::MeasureDrawerTiles { .. }
                | UiAction::MeasureColumnScroll { .. }
                | UiAction::MeasurePanels { .. }
                | UiAction::MeasureTitlebar { .. }
                | UiAction::SystemThemeChanged { .. }
                | UiAction::WindowFullscreen { .. }
                | UiAction::DragWorkspace {
                    phase: ContactPhase::Up | ContactPhase::Cancel,
                    ..
                }
                | UiAction::DragDivider {
                    phase: ContactPhase::Up | ContactPhase::Cancel,
                    ..
                }
                | UiAction::ResizeFloating {
                    phase: ContactPhase::Up | ContactPhase::Cancel,
                    ..
                }
        )
    }
    pub(crate) fn dispatch(self, host: &mut NativeHost) -> Result<(), String> {
        let action = match self {
            Self::Failure { windows_failure: Failure::ActionFailed } => {
                host.session.raise_message_notice(layer_ui::MessageId::COMMON_ACTION_FAILED);
                host.invalidate_snapshot();
                return Ok(());
            }
            Self::Proof {
                windows_proof_action,
                windows_epoch,
            } => {
                if windows_epoch
                    .parse::<u64>()
                    .map_err(|_| "Invalid document epoch")?
                    != host.session.state().document_file.epoch
                {
                    return Ok(());
                }
                let previous = host.session.state().revision;
                let change = match layer_ui::proof_panel::apply(&mut host.session, windows_proof_action) {
                    Ok(change)=>change,
                    Err(reason)=>{
                        host.session.set_host_error_copy(Some(layer_ui::DocumentHostErrorCopy::Proof(reason)));
                        host.invalidate_snapshot();
                        return Ok(());
                    }
                };
                host.session.set_host_error_copy(None);
                host.apply_change(previous, change);
                return Ok(());
            }
            Self::TabDrag {
                windows_tab_drag,
                action,
            } => {
                if !matches!(
                    action,
                    UiAction::DragWorkspace {
                        phase: ContactPhase::Down,
                        item: DockItem::Panel { .. },
                        ..
                    }
                ) || !windows_tab_drag.valid()
                {
                    return Err("Invalid tab drag capture".into());
                }
                // Capture must follow Down and precede every queued Move/Up.
                // The optional query queue must never start a delayed gesture.
                host.dispatch(action)?;
                host.dispatch(UiAction::BeginTabDrag {
                    tabs: windows_tab_drag.tabs.into(),
                    clip: windows_tab_drag.clip,
                })?;
                return Ok(());
            }
            Self::Document {
                windows_epoch,
                action,
            } => {
                let expected = windows_epoch
                    .parse::<u64>()
                    .map_err(|_| "Invalid document epoch")?;
                if expected != host.session.state().document_file.epoch {
                    return Ok(()); // An obsolete widget has no authority over a new drawing.
                }
                action
            }
            Self::Ordinary(action) => action,
        };
        host.dispatch_user_action(action)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_host_failure_passes_blocked_workspace_gate_and_retires_native_request() {
        use layer_ui::{HostRequestFailure, Localizer, Platform, PreferenceAction, SettingsPage, UiLanguage};
        let mut host = NativeHost::new(Platform::Windows).unwrap();
        host.dispatch(UiAction::OpenSettings { page: SettingsPage::Shortcuts }).unwrap();
        let document = host.session.engine().document().clone();
        let checkpoint = host.session.engine().checkpoint();
        let workspace = host.session.state().workspace.clone();
        let editing: Action = serde_json::from_value(serde_json::json!({"type":"set_layer_opacity","opacity":0.2})).unwrap();
        assert!(!editing.allowed_while_workspace_blocked());
        for reason in [HostRequestFailure::ActionFailed, HostRequestFailure::KeymapTooLarge] {
            host.dispatch(UiAction::Preferences { action: PreferenceAction::ChooseKeymapFile }).unwrap();
            let id = host.session.state().requests.last().unwrap().id;
            let queued: Action = serde_json::from_value(serde_json::json!({"type":"complete_request_failure","id":id,"reason":reason})).unwrap();
            assert!(queued.allowed_while_workspace_blocked());
            queued.dispatch(&mut host).unwrap();
            assert!(!host.session.state().requests.iter().any(|request| request.id == id));
            let requests = serde_json::to_value(&host.session.state().requests).unwrap();
            for language in UiLanguage::ALL {
                host.set_localization(Localizer::shared(language));
                assert_eq!(host.session.state().notice.as_ref().map(|notice| notice.text.clone()), Some(reason.message(host.session.localization())));
                assert_eq!(host.session.state().host_error, None);
                assert_eq!(host.session.engine().document(), &document);
                assert_eq!(host.session.engine().checkpoint(), checkpoint);
                assert_eq!(host.session.state().workspace, workspace);
                assert_eq!(serde_json::to_value(&host.session.state().requests).unwrap(), requests);
            }
        }
    }
    #[test]
    fn invalid_tab_capture_cannot_start_or_mutate_a_workspace_gesture() {
        use serde_json::json;
        let mut host = NativeHost::new(layer_ui::Platform::Windows).unwrap();
        host.resize(986, 658, 1.).unwrap();
        let before = host.session.state().workspace.clone();
        let revision = host.session.engine().document().revision;
        let bounds = json!({"x":86.,"y":320.,"width":80.,"height":36.});
        let tab = json!({"group":7,"index":0,"bounds":bounds});
        let capture = json!({"tabs":[tab],"clip":bounds});
        let action = json!({"type":"drag_workspace","item":{"kind":"panel","panel":"tool_settings"},
            "phase":"down","position":[90.,338.],"viewport":[986.,658.],"tabs":[]});
        let mut cases = Vec::new();
        let mut empty = capture.clone();
        empty["tabs"] = json!([]);
        cases.push((empty, action.clone()));
        let mut zero = capture.clone();
        zero["clip"]["width"] = json!(0.);
        cases.push((zero, action.clone()));
        let mut invalid = capture.clone();
        invalid["tabs"][0]["bounds"]["x"] = json!(1_000_000.);
        cases.push((invalid, action.clone()));
        let mut other = action.clone();
        other["phase"] = json!("move");
        cases.push((capture.clone(), other));
        cases.push((capture, json!({"type":"set_brush_opacity","value":0.2})));
        let opacity = host.session.state().brush.opacity;
        for (capture, action) in cases {
            let queued: Action = serde_json::from_value(json!({
                "windows_tab_drag":capture,"action":action
            }))
            .unwrap();
            assert!(queued.dispatch(&mut host).is_err());
            assert_eq!(host.session.state().workspace, before);
            assert_eq!(host.session.state().brush.opacity, opacity);
            assert!(host.session.tab_drag_preview([180., 338.]).is_none());
            assert_eq!(host.session.engine().document().revision, revision);
        }
    }
    #[test]
    fn queued_widget_actions_cannot_edit_a_replacement_document() {
        let mut host = NativeHost::new(layer_ui::Platform::Windows).unwrap();
        let epoch = host.session.state().document_file.epoch;
        let action = |epoch: u64| {
            serde_json::from_value::<Action>(serde_json::json!({
            "windows_epoch":epoch.to_string(),"action":{"type":"set_layer_opacity","opacity":0.4}
        })).unwrap()
        };
        action(epoch + 1).dispatch(&mut host).unwrap();
        assert_eq!(
            host.session
                .state()
                .layer_tools
                .editing_layer
                .as_ref()
                .unwrap()
                .opacity,
            1.
        );
        action(epoch).dispatch(&mut host).unwrap();
        assert_eq!(
            host.session
                .state()
                .layer_tools
                .editing_layer
                .as_ref()
                .unwrap()
                .opacity,
            0.4
        );
        let ordinary: Action =
            serde_json::from_str(r#"{"type":"set_layer_opacity","opacity":0.7}"#).unwrap();
        ordinary.dispatch(&mut host).unwrap();
        assert_eq!(
            host.session
                .state()
                .layer_tools
                .editing_layer
                .as_ref()
                .unwrap()
                .opacity,
            0.7
        );
        let malformed: Action = serde_json::from_str(
            r#"{"windows_epoch":"-1","action":{"type":"set_layer_opacity","opacity":0.2}}"#,
        )
        .unwrap();
        assert!(malformed.dispatch(&mut host).is_err());
    }
    #[test]
    fn refused_widget_results_raise_the_shared_failure_notice() {
        let mut host = NativeHost::new(layer_ui::Platform::Windows).unwrap();
        host.set_launch_interaction(true);
        let document = host.session.engine().document().clone();
        let failure: Action = serde_json::from_value(serde_json::json!({"windows_failure":"action_failed"})).unwrap();
        assert!(!failure.allowed_while_workspace_blocked());
        failure.dispatch(&mut host).unwrap();
        let text = host.session.localization().text(layer_ui::MessageId::COMMON_ACTION_FAILED);
        assert_eq!(host.session.state().notice.as_ref().map(|notice| notice.text.as_str()), Some(&*text));
        assert_eq!(host.session.engine().document(), &document);
        assert!(serde_json::from_value::<Action>(serde_json::json!({"windows_failure":"other"})).is_err());
    }
    fn notice_answer(accept: bool) -> Action {
        serde_json::from_value(serde_json::json!({"type":"notice","id":u64::MAX,"accept":accept})).unwrap()
    }
    #[test]
    fn stale_notice_timeouts_leave_an_empty_notice_unchanged() {
        let mut host = NativeHost::new(layer_ui::Platform::Windows).unwrap();
        notice_answer(false).dispatch(&mut host).unwrap();
        assert!(host.session.state().notice.is_none());
    }
    #[test]
    fn stale_notice_timeouts_preserve_the_current_notice() {
        let mut host = NativeHost::new(layer_ui::Platform::Windows).unwrap();
        host.set_launch_interaction(true);
        host.session.raise_message_notice(layer_ui::MessageId::COMMON_ACTION_FAILED);
        let before = host.session.state().notice.clone();
        notice_answer(false).dispatch(&mut host).unwrap();
        assert_eq!(host.session.state().notice, before);
    }
    #[test]
    fn stale_notice_accepts_raise_the_shared_refusal_notice() {
        let mut host = NativeHost::new(layer_ui::Platform::Windows).unwrap();
        host.set_launch_interaction(true);
        let error = host.dispatch(UiAction::Notice { id: u64::MAX, accept: true, action: None }).unwrap_err();
        notice_answer(true).dispatch(&mut host).unwrap();
        assert_eq!(host.session.state().notice.as_ref().unwrap().text, error);
    }
    #[test]
    fn proof_panel_rejects_obsolete_controls_and_preserves_view_history() {
        use layer_ui::{Panel, Platform, ProofMode};
        let mut host = NativeHost::new(Platform::Windows).unwrap();
        let epoch = host.session.state().document_file.epoch;
        let original = host.session.engine().document().clone();
        let layout = host.session.state().workspace.clone();
        let action = |epoch: u64, control: serde_json::Value| {
            serde_json::from_value::<Action>(serde_json::json!({
                "windows_epoch": epoch.to_string(), "windows_proof_action": control
            }))
            .unwrap()
        };
        action(epoch + 1, serde_json::json!({"type":"reveal"}))
            .dispatch(&mut host)
            .unwrap();
        assert_eq!(host.session.state().workspace, layout);
        action(epoch, serde_json::json!({"type":"mode","mode":"print"}))
            .dispatch(&mut host)
            .unwrap();
        assert_eq!(host.session.proof_panel_mode(), ProofMode::Print);
        action(epoch, serde_json::json!({"type":"mode","mode":"off"}))
            .dispatch(&mut host)
            .unwrap();
        assert_eq!(host.session.proof_panel_mode(), ProofMode::Off);
        let checkpoint=host.session.engine().checkpoint();
        let workspace=host.session.state().workspace.clone();
        let flags=(host.session.state().preview_sdr,host.session.state().soft_proof,host.session.state().gamut_warning);
        assert_eq!(layer_ui::proof_panel::apply(&mut host.session,layer_ui::proof_panel::ProofAction::Mode {mode:ProofMode::Sdr}).unwrap_err(),layer_ui::ColorFeatureError::ProofAlreadySdr);
        action(epoch, serde_json::json!({"type":"mode","mode":"sdr"})).dispatch(&mut host).unwrap();
        let reason=layer_ui::DocumentHostErrorCopy::Proof(layer_ui::ColorFeatureError::ProofAlreadySdr);
        for language in layer_ui::UiLanguage::ALL {
            let localizer=layer_ui::Localizer::shared(language);
            host.set_localization(localizer.clone());
            assert_eq!(host.session.state().host_error,Some(reason.message(&localizer)));
            assert_eq!(host.session.proof_panel_mode(),ProofMode::Off);
            assert_eq!((host.session.state().preview_sdr,host.session.state().soft_proof,host.session.state().gamut_warning),flags);
            assert_eq!(host.session.engine().document(),&original);
            assert_eq!(host.session.engine().checkpoint(),checkpoint);
            assert_eq!(host.session.state().workspace,workspace);
            action(epoch+1,serde_json::json!({"type":"reveal"})).dispatch(&mut host).unwrap();
            assert_eq!(host.session.state().host_error,Some(reason.message(&localizer)));
        }
        action(epoch,serde_json::json!({"type":"number","key":"unknown","value":0})).dispatch(&mut host).unwrap();
        for language in layer_ui::UiLanguage::ALL {
            host.set_localization(layer_ui::Localizer::shared(language));
            assert_eq!(host.session.state().host_error.as_deref(),Some("Unknown Proof value"));
            assert_eq!(host.session.engine().checkpoint(),checkpoint);
            assert_eq!(host.session.engine().document(),&original);
        }
        action(epoch, serde_json::json!({"type":"reveal"}))
            .dispatch(&mut host)
            .unwrap();
        assert!(host.session.state().host_error.is_none());
        assert!(
            host.session
                .state()
                .workspace
                .layout
                .panel_group(Panel::Proof)
                .is_some()
        );
        assert_eq!(host.session.engine().document(), &original);
    }
}
