use super::*;
use ctk_runtime::router::{InputRouter, InputTimestamp, RouterAction, RouterInput, TouchInput};
use ctk_runtime::state::{CompMsg, CompSender, Delivery, ShellLayout, ShellUiSender};
use ctk_runtime::ui::start_ui_loop;
use layer_ui::{CustomizationAction, Panel, WorkspacePreset};
use std::time::Duration;

mod receipt { include!("../../../ctk-win32/tests/fixtures/surface_pro_taps.rs"); }

#[test]
fn recorded_surface_pro_contacts_activate_select_and_reveal_the_stored_rail_mode() {
    let viewport = [1440., 912.];
    let scale = 2.;
    for (index, contact) in receipt::CONTACTS.iter().enumerate() {
        let rail = index >= 2;
        let individual = index == 3;
        let preset = if rail { WorkspacePreset::Photographer } else { WorkspacePreset::initial(Platform::Windows, false) };
        let (mut session, mut snap, mut seq) = measured_preset(viewport, Platform::Windows, preset, scale);
        let panel = Panel::Stats;
        let mut dispatch = |session: &mut layer_ui::UiSession<TestDummyRenderer>, a: UiAction| {
            let change = session.dispatch(a).unwrap();
            seq += 1;
            snap = snap.publish_session(session, change, seq);
        };
        dispatch(&mut session, UiAction::SystemMotionChanged { reduced: true });
        if rail {
            let layout = &session.state().workspace.layout;
            let group = layout.panel_group(panel).unwrap();
            let column = layout.collapsed_column_for_group(group).or_else(|| layout.column_for_group(group)).unwrap();
            for action in [CustomizationAction::SetColumnDrawers { column, drawers: individual },
                CustomizationAction::SetColumnCollapsed { group: column, collapsed: true }] {
                dispatch(&mut session, UiAction::Customize { action });
            }
            assert_eq!(session.state().workspace.layout.column_stack(column).drawers, individual);
        }

        let shared = Arc::new(SharedState::<UiSnapshot>::default());
        shared.shell.layout.store(Arc::new(ShellLayout { geometry_epoch: 1, size: SurfaceSize::Logical([1440, 912]),
            scale: f64::from(scale), configured: true, maximized: true, ..Default::default() }));
        let (ui_tx, ui_rx) = crate::capy_app::test_ui_channel();
        let (comp_tx, comp_rx) = mpsc::channel();
        let (action_tx, action_rx) = mpsc::channel();
        let (owner, _owner_rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        app.host = WorkspaceHost::with_platform(Platform::Windows);
        let handle = start_ui_loop(&ctk_runtime::platform::ThreadLoopHost, app, shared.clone(), ui_tx.clone(), ui_rx,
            CompSender::new(comp_tx, Arc::new(TestNoopWaker)), Box::new(|_, _, _| Box::new(TestNoopA11y)),
            Arc::new(TestActionSink(action_tx)), Arc::new(TestNoopShell),
            Arc::new(ctk_runtime::services::UnsupportedServices::default()),
        ).unwrap();
        let mut router = InputRouter::new(shared.runtime_core(), CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)),
            ShellUiSender::from_ui_tx(ui_tx.clone()));
        let present = || loop {
            let (tx, rx) = mpsc::channel();
            ui_tx.send(UiMsg::App(CapyUiEvent::Sync(tx), Delivery::AfterRender)).unwrap();
            rx.recv_timeout(Duration::from_secs(3)).unwrap();
            let latest = comp_rx.try_iter().filter_map(|m| match m { CompMsg::Scene { frame, .. } => Some(frame), _ => None }).last();
            let Some(frame) = latest else { break };
            shared.ui.present_frame(&frame);
            ui_tx.send(UiMsg::ScenePresented { scene_seq: frame.scene_seq }).unwrap();
        };
        let target = |q| {
            let (tx, rx) = mpsc::channel();
            ui_tx.send(UiMsg::App(CapyUiEvent::QueryTarget(q, tx), Delivery::Inline)).unwrap();
            rx.recv_timeout(Duration::from_secs(3)).unwrap()
        };
        ui_tx.send(UiMsg::Viewport(ctk_runtime::state::SurfaceConfigure::from_layout(&shared.shell.layout.load(), 1, false, 0))).unwrap();
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        present();
        let canvas_width = || {
            let (tx, rx) = mpsc::channel();
            ui_tx.send(UiMsg::App(CapyUiEvent::QueryInventory(tx), Delivery::Inline)).unwrap();
            rx.recv_timeout(Duration::from_secs(3)).unwrap().work_area[2]
        };
        let width_before = canvas_width();
        let mounted = match index {
            1 => target(TargetQuery::Tab(Panel::Proof)).unwrap(),
            2 | 3 => target(TargetQuery::Collapsed(panel)).unwrap(),
            _ => { let [x,y,w,h] = contact.bounds_px.map(|p| p as f32 / scale); Rect::new(x,y,w,h) }
        };
        let [sx,sy,w,h] = contact.bounds_px.map(|v| v as f32 / scale);
        let origin = [mounted.x + mounted.width * 0.5 - (sx + w * 0.5), mounted.y + mounted.height * 0.5 - (sy + h * 0.5)];
        let mut activations = Vec::new();
        let mut checked_held = false;
        let mut checked_release = false;
        for &(_, wparam, _, pixel, ticks, received_ns, decoded) in contact.messages {
            let Some(phase) = decoded else { continue };
            let point = [pixel[0] as f32 / scale + origin[0], pixel[1] as f32 / scale + origin[1]];
            router.handle(RouterInput::Touch { scale, contacts: vec![TouchInput { slot: (wparam & 0xffff) as i32, surface: None, phase, position_logical: Some(point), press_grant: None, time: InputTimestamp::new(ticks * 100, received_ns) }] },
                |a| assert!(!matches!(a, RouterAction::ContentTouch(_)), "mounted contact escaped to canvas: {a:?}"));
            present();
            let actions: Vec<_> = action_rx.try_iter().filter_map(|a| match a {
                CapyAction(OwnerMsg::DispatchAsync { action, .. }) => Some(action),
                _ => None,
            }).collect();
            for action in actions {
                if matches!(action, UiAction::ActivateTile { .. } | UiAction::SelectPanelTab { .. }) { activations.push(action.clone()); }
                let change = session.dispatch(action).unwrap();
                seq += 1;
                snap = snap.publish_session(&mut session, change, seq);
                ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
            }
            present();
            if rail && pixel[0] == contact.messages.last().unwrap().3[0] &&
                (phase == PointerPhase::Up || (phase == PointerPhase::Move && !checked_held)) {
                checked_held |= phase == PointerPhase::Move;
                checked_release |= phase == PointerPhase::Up;
                assert_eq!(target(TargetQuery::DrawerGrip(panel)).is_some(), individual, "case {index}, {phase:?}, drawer");
                assert_eq!(target(TargetQuery::Collapsed(panel)).is_some(), individual, "case {index}, {phase:?}, rail");
                assert!(target(TargetQuery::Tab(panel)).is_some(), "case {index}, {phase:?}, Stats tab");
                let narrower = canvas_width() < width_before;
                assert_eq!(narrower, !individual, "case {index}, {phase:?}, canvas");
            }
        }
        if rail { assert!(checked_held && checked_release); } else {
            let expected = if index == 0 { UiAction::ActivateTile { panel: Panel::Toolbar, tile: 34 } } else {
                UiAction::SelectPanelTab { group: session.state().workspace.layout.panel_group(Panel::Proof).unwrap(), panel: Panel::Proof }
            };
            assert_eq!(activations, [expected]);
        }
        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }
}
