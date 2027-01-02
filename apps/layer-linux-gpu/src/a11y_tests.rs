use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use accesskit::{Action, ActionData, ActionRequest, Role};
use atspi::proxy::accessible::AccessibleProxy;
use atspi::proxy::action::ActionProxy;
use atspi::proxy::bus::StatusProxy;
use atspi::proxy::text::TextProxy;
use atspi::proxy::value::ValueProxy;
use layer_core::AssetId;
use layer_core::color::{DocumentColor, SampleDepth};
use layer_render::{CanvasRenderer, FramePacket, HostImage};
use layer_ui::{
    ApplicationMenu, LayerAction, Localizer, NewDocumentOptions, Panel, Platform, UiAction,
    UiChange, UiLanguage, UiSession, UiSnapshot, regions,
};
use layer_ui_app::{AppOutputOp, SessionCommand, SliderId, WorkspaceHost};
use layer_ui_app::{
    HEADER_MENU_BASE, LAYER_RENAME_NODE_ID, LAYERS_LIST_NODE_ID, ROOT_NODE_ID,
    ZEN_NODE_ID, slider_node_id,
};
use ctk::ImeEvent;

use ctk_wayland::AccessibilityBridge;

#[derive(Default)]
struct DummyRenderer {
    color: DocumentColor,
}

impl CanvasRenderer for DummyRenderer {
    type Error = std::convert::Infallible;
    fn wet_status(&mut self) -> layer_render::WetStatus {
        Default::default()
    }
    fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
    fn set_display_rate(&mut self, _: u32) {}
    fn document_color(&self) -> DocumentColor {
        self.color
    }
    fn adopt_prepared_color(&mut self, color: DocumentColor) -> Result<bool, Self::Error> {
        self.color = color;
        Ok(true)
    }
    fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> {
        Ok(())
    }
    fn prepare_asset(&mut self, _: &AssetId, _: HostImage<'_>) -> Result<(), Self::Error> {
        Ok(())
    }
    fn release_asset(&mut self, _: &AssetId) {}
    fn submit(&mut self, _: FramePacket<'_>) -> Result<(), Self::Error> {
        Ok(())
    }
}

fn build_l1_host() -> (WorkspaceHost, u64) {
    let loc = Localizer::shared(UiLanguage::English);
    let doc_color = DocumentColor {
        depth: SampleDepth::F16,
        ..DocumentColor::default()
    };
    let project = NewDocumentOptions {
        extent: [1200, 900],
        color: doc_color,
        ..NewDocumentOptions::default()
    }
    .project(&loc)
    .unwrap();
    let mut session = UiSession::from_project_localized(
        DummyRenderer { color: doc_color },
        project,
        layer_ui::BeginSource::Clean,
        [1600, 1000],
        Platform::Gtk,
        loc,
    )
    .unwrap();
    let _ = session.set_viewport([1600.0, 1000.0], [1600, 1000]);
    let layer_id = session.state().layers[0].id;
    let _ = session.dispatch(UiAction::Layer {
        action: LayerAction::BeginRename { id: layer_id },
    });
    let rev = session.state().revision;
    let init = UiSnapshot::from_state(
        session.state(),
        UiChange {
            revision: rev,
            regions: regions::ALL,
            ..Default::default()
        },
        0,
    );
    let snap = Arc::new(init.publish_session(
        &mut session,
        UiChange {
            revision: rev,
            regions: regions::ALL,
            ..Default::default()
        },
        1,
    ));

    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap, 1_000_000);
    let _ = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 1_000_000);
    let _ = host.ime_event(
        &ImeEvent {
            commit: Some("日本語レイヤー".to_owned()),
            ..Default::default()
        },
        2_000_000,
    );
    let _ = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 2_000_000);
    if let Some(anchor) = host.target_rect(layer_ui_app::TargetQuery::MainMenu) {
        host.open_menu_popup(ApplicationMenu::File, anchor, 3_000_000);
    }
    (host, layer_id)
}

#[test]
fn accesskit_tree_covers_l1_widgets_and_actions() {
    let (mut host, layer_id) = build_l1_host();
    let opacity_slider = slider_node_id(Panel::Layers, &SliderId::LayerOpacity(layer_id));
    let tree = host.build_accessibility_tree();
    assert_eq!(tree.tree.as_ref().unwrap().root, ROOT_NODE_ID);
    let by_id: std::collections::HashMap<_, _> = tree.nodes.iter().cloned().collect();

    assert_eq!(by_id[&ROOT_NODE_ID].role(), Role::Window);
    assert_eq!(by_id[&ROOT_NODE_ID].label(), Some("Untitled — Capy Canvas"));
    assert_eq!(by_id[&ZEN_NODE_ID].role(), Role::Button);
    assert_eq!(by_id[&ZEN_NODE_ID].toggled(), Some(accesskit::Toggled::False));
    assert!(by_id.contains_key(&accesskit::NodeId(HEADER_MENU_BASE)));
    assert!(by_id.contains_key(&LAYERS_LIST_NODE_ID));
    assert_eq!(by_id[&LAYER_RENAME_NODE_ID].role(), Role::TextInput);
    assert_eq!(by_id[&LAYER_RENAME_NODE_ID].value(), Some("日本語レイヤー"));
    assert!(by_id.values().any(|n| n.role() == Role::Menu && n.label() == Some("File")), "open File menu");
    assert_eq!(by_id[&opacity_slider].role(), Role::Slider);
    assert_eq!(by_id[&opacity_slider].author_id(), Some("layer-opacity-slider"));

    assert!(host.close_menu_popup().needs_rebuild);
    let zen_out = host.apply_accessibility_action(
        ActionRequest {
            action: Action::Click,
            target_tree: accesskit::TreeId::ROOT,
            target_node: ZEN_NODE_ID,
            data: None,
        },
        4_000_000,
    );
    assert!(zen_out.ops.iter().any(|op| matches!(op,
        AppOutputOp::Action(SessionCommand::Ui { action: UiAction::Invoke { command: layer_ui::CommandId::ZenMode }, .. })
    )));

    let slider_out = host.apply_accessibility_action(
        ActionRequest {
            action: Action::SetValue,
            target_tree: accesskit::TreeId::ROOT,
            target_node: opacity_slider,
            data: Some(ActionData::NumericValue(0.5)),
        },
        5_000_000,
    );
    assert!(slider_out.consumed);
    assert!(slider_out.ops.iter().any(|op| matches!(op, AppOutputOp::Action(SessionCommand::Ui { .. }))));
}

#[derive(Debug)]
struct AtspiSnapshot {
    name: String,
    role: atspi::Role,
    states: atspi::StateSet,
    value: Option<f64>,
    text: Option<String>,
    dest: String,
    path: String,
}

async fn walk_atspi_tree(
    conn: &zbus::Connection,
    dest: String,
    path: String,
    depth: usize,
    out: &mut Vec<AtspiSnapshot>,
) {
    if depth > 8 || out.len() > 256 {
        return;
    }
    let Ok(proxy) = AccessibleProxy::builder(conn)
        .destination(dest.clone())
        .and_then(|b| b.path(path.clone()))
        .map(|b| b.build())
    else {
        return;
    };
    let Ok(proxy) = proxy.await else {
        return;
    };
    let name = proxy.name().await.unwrap_or_default();
    let role = proxy.get_role().await.unwrap_or(atspi::Role::Invalid);
    let states = proxy.get_state().await.unwrap_or_default();
    let ifaces = proxy.get_interfaces().await.unwrap_or_default();
    let value = if ifaces.contains(atspi::Interface::Value) {
        if let Ok(vp) = ValueProxy::builder(conn)
            .destination(dest.clone())
            .and_then(|b| b.path(path.clone()))
            .unwrap()
            .build()
            .await
        {
            vp.current_value().await.ok()
        } else {
            None
        }
    } else {
        None
    };
    let text = if ifaces.contains(atspi::Interface::Text) {
        if let Ok(tp) = TextProxy::builder(conn)
            .destination(dest.clone())
            .and_then(|b| b.path(path.clone()))
            .unwrap()
            .build()
            .await
        {
            tp.get_text(0, -1).await.ok()
        } else {
            None
        }
    } else {
        None
    };
    out.push(AtspiSnapshot {
        name,
        role,
        states,
        value,
        text,
        dest: dest.clone(),
        path: path.clone(),
    });
    if let Ok(children) = proxy.get_children().await {
        for child in children {
            let Some(name) = child.name() else {
                continue;
            };
            let cdest = name.to_string();
            let cpath = child.path().to_string();
            Box::pin(walk_atspi_tree(conn, cdest, cpath, depth + 1, out)).await;
        }
    }
}

async fn wait_for_bus_name(
    conn: &zbus::Connection,
    name: &'static str,
    child: &mut std::process::Child,
    timeout: Duration,
) {
    let dbus = zbus::fdo::DBusProxy::new(conn)
        .await
        .expect("connect org.freedesktop.DBus");
    let bus_name = zbus::names::BusName::from_static_str(name).expect("valid D-Bus name");
    let start = Instant::now();
    loop {
        if dbus.name_has_owner(bus_name.clone()).await == Ok(true) {
            return;
        }
        if let Some(status) = child.try_wait().expect("poll D-Bus service child") {
            panic!("private {name} daemon exited early with {status}");
        }
        assert!(
            start.elapsed() < timeout,
            "timed out waiting for private {name} daemon"
        );
        async_io::Timer::after(Duration::from_millis(20)).await;
    }
}

fn on_private_atspi_bus(test: &str, scenario: impl AsyncFnOnce(zbus::Connection)) {
    if std::env::var("CAPY_PRIVATE_ATSPI_BUS").as_deref() != Ok("1") {
        use std::os::unix::fs::PermissionsExt;

        struct TempDirGuard(std::path::PathBuf);
        impl Drop for TempDirGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "capy-atspi-test-{}-{unique}",
            std::process::id()
        ));
        let runtime_dir = root.join("runtime");
        let config_dir = root.join("config");
        let cache_dir = root.join("cache");
        for dir in [&runtime_dir, &config_dir, &cache_dir] {
            std::fs::create_dir_all(dir).expect("create private AT-SPI dir");
        }
        std::fs::set_permissions(&runtime_dir, std::fs::Permissions::from_mode(0o700))
            .expect("chmod private XDG_RUNTIME_DIR");
        let _temp_guard = TempDirGuard(root);

        let exe = std::env::current_exe().expect("current_exe");
        let output = std::process::Command::new("dbus-run-session")
            .arg("--")
            .arg(exe)
            .arg("--exact")
            .arg(test)
            .arg("--nocapture")
            .env("CAPY_PRIVATE_ATSPI_BUS", "1")
            .env("XDG_RUNTIME_DIR", &runtime_dir)
            .env("XDG_CONFIG_HOME", &config_dir)
            .env("XDG_CACHE_HOME", &cache_dir)
            .env("GSETTINGS_BACKEND", "memory")
            .env("ATSPI_DBUS_IMPLEMENTATION", "dbus-daemon")
            .env_remove("AT_SPI_BUS_ADDRESS")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .output()
            .expect("spawn dbus-run-session");
        assert!(
            output.status.success(),
            "private dbus-run-session AT-SPI test failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    struct ChildGuard(Vec<std::process::Child>);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            for child in self.0.iter_mut().rev() {
                let _ = std::process::Command::new("kill")
                    .args(["-TERM", &child.id().to_string()])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status();
                let deadline = Instant::now() + Duration::from_secs(2);
                while Instant::now() < deadline {
                    if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                if matches!(child.try_wait(), Ok(None)) {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
    }
    let mut daemons = ChildGuard(Vec::new());
    let launcher = std::process::Command::new("/usr/libexec/at-spi-bus-launcher")
        .arg("--launch-immediately")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::inherit())
        .spawn()
        .expect("spawn /usr/libexec/at-spi-bus-launcher");
    daemons.0.push(launcher);

    pollster::block_on(async {
        let session = zbus::Connection::session()
            .await
            .expect("connect to private session bus");
        wait_for_bus_name(
            &session,
            "org.a11y.Bus",
            &mut daemons.0[0],
            Duration::from_secs(5),
        )
        .await;

        let status = StatusProxy::new(&session)
            .await
            .expect("connect org.a11y.Status");
        status
            .set_is_enabled(true)
            .await
            .expect("enable org.a11y.Status.IsEnabled");
        status
            .set_screen_reader_enabled(true)
            .await
            .expect("enable org.a11y.Status.ScreenReaderEnabled");

        let bus_proxy = atspi::proxy::bus::BusProxy::new(&session)
            .await
            .expect("connect org.a11y.Bus");
        let a11y_addr = bus_proxy
            .get_address()
            .await
            .expect("query private AT-SPI bus address");
        let registryd = std::process::Command::new("/usr/libexec/at-spi2-registryd")
            .env("AT_SPI_BUS_ADDRESS", &a11y_addr)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::inherit())
            .spawn()
            .expect("spawn /usr/libexec/at-spi2-registryd");
        daemons.0.push(registryd);

        let a11y_probe = zbus::connection::Builder::address(a11y_addr.as_str())
            .expect("parse private AT-SPI bus address")
            .build()
            .await
            .expect("connect to private AT-SPI bus");
        wait_for_bus_name(
            &a11y_probe,
            "org.a11y.atspi.Registry",
            &mut daemons.0[1],
            Duration::from_secs(5),
        )
        .await;
        drop(a11y_probe);

        let a11y_conn = atspi::AccessibilityConnection::new()
            .await
            .expect("connect private AT-SPI2 bus");
        scenario(a11y_conn.connection().clone()).await;
    });
}

#[test]
fn windowless_atspi_dbus_exposes_l1_widgets_and_handles_actions() {
    on_private_atspi_bus("a11y_tests::windowless_atspi_dbus_exposes_l1_widgets_and_handles_actions", async |bus_conn| {
        let (mut host, _layer_id) = build_l1_host();
        let (action_tx, action_rx) = mpsc::channel::<ActionRequest>();
        let mut bridge = AccessibilityBridge::new(host.build_accessibility_tree(), move |req| {
            let _ = action_tx.send(req);
        });
        bridge.set_root_bounds(1600.0, 1000.0);
        bridge.set_focused(true);
        bridge.update_tree(host.build_accessibility_tree());

        let rename_label = Localizer::shared(UiLanguage::English)
            .text(layer_ui::MessageId::RESOURCES_LAYER_MENU_RENAME_LAYER);
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut nodes = Vec::new();
        while Instant::now() < deadline {
            nodes.clear();
            walk_atspi_tree(
                &bus_conn,
                "org.a11y.atspi.Registry".to_owned(),
                "/org/a11y/atspi/accessible/root".to_owned(),
                0,
                &mut nodes,
            )
            .await;
            if nodes.iter().any(|n| n.name == "Untitled — Capy Canvas")
                && nodes.iter().any(|n| n.name == "Zen mode")
                && nodes.iter().any(|n| n.name == rename_label.as_ref())
                && nodes.iter().any(|n| n.role == atspi::Role::Menu)
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        let zen = nodes
            .iter()
            .find(|n| n.name == "Zen mode")
            .unwrap_or_else(|| panic!("missing Zen Mode node in AT-SPI tree: {nodes:#?}"));
        assert!(
            matches!(zen.role, atspi::Role::ToggleButton | atspi::Role::Button),
            "unexpected Zen Mode role: {:?}",
            zen.role
        );
        assert!(!zen.states.contains(atspi::State::Checked));

        let slider = nodes
            .iter()
            .find(|n| n.role == atspi::Role::Slider)
            .unwrap_or_else(|| panic!("missing Slider node in AT-SPI tree: {nodes:#?}"));
        assert!(slider.value.is_some(), "slider missing AT-SPI Value interface");

        let rename = nodes
            .iter()
            .find(|n| n.name == rename_label.as_ref())
            .unwrap_or_else(|| panic!("missing Rename layer node in AT-SPI tree: {nodes:#?}"));
        assert_eq!(rename.role, atspi::Role::Entry);
        assert_eq!(rename.text.as_deref(), Some("日本語レイヤー"));

        let menu = nodes
            .iter()
            .find(|n| n.role == atspi::Role::Menu)
            .unwrap_or_else(|| panic!("missing Menu node in AT-SPI tree: {nodes:#?}"));
        assert!(
            menu.states.contains(atspi::State::Expanded)
                || nodes.iter().any(|n| n.role == atspi::Role::MenuItem),
            "expected menu items under AT-SPI menu"
        );
        assert!(nodes.iter().any(|n| n.role == atspi::Role::List && n.name == "Layers"));
        assert!(nodes.iter().any(|n| n.role == atspi::Role::ListItem));
        assert!(nodes.iter().any(|n| n.role == atspi::Role::PageTab));

        assert!(host.close_menu_popup().needs_rebuild);
        bridge.update_tree(host.build_accessibility_tree());
        let zen_action = ActionProxy::builder(&bus_conn)
            .destination(zen.dest.clone())
            .unwrap()
            .path(zen.path.clone())
            .unwrap()
            .build()
            .await
            .expect("build Zen ActionProxy");
        let _ = zen_action.do_action(0).await.expect("invoke Zen action via AT-SPI");
        let received = action_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("ActionHandler received AT-SPI action");
        assert_eq!(received.target_node, ZEN_NODE_ID);
        let outcome = host.apply_accessibility_action(received, 9_000_000);
        assert!(outcome.ops.iter().any(|op| matches!(op,
            AppOutputOp::Action(SessionCommand::Ui { action: UiAction::Invoke { command: layer_ui::CommandId::ZenMode }, .. })
        )));
    });
}

async fn atspi_nodes_until(bus: &zbus::Connection, ready: impl Fn(&[AtspiSnapshot]) -> bool) -> Vec<AtspiSnapshot> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut nodes = Vec::new();
    while Instant::now() < deadline {
        nodes.clear();
        walk_atspi_tree(bus, "org.a11y.atspi.Registry".to_owned(), "/org/a11y/atspi/accessible/root".to_owned(), 0, &mut nodes).await;
        if ready(&nodes) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    nodes
}

#[test]
fn a12_a_screen_reader_reads_a_tab_and_its_place_then_follows_focus_to_it() {
    on_private_atspi_bus("a11y_tests::a12_a_screen_reader_reads_a_tab_and_its_place_then_follows_focus_to_it", async |bus| {
        let (mut host, _layer_id) = build_l1_host();
        assert!(host.close_menu_popup().needs_rebuild);
        let (action_tx, action_rx) = mpsc::channel::<ActionRequest>();
        let mut bridge = AccessibilityBridge::new(host.build_accessibility_tree(), move |req| {
            let _ = action_tx.send(req);
        });
        bridge.set_root_bounds(1600.0, 1000.0);
        bridge.set_focused(true);
        bridge.update_tree(host.build_accessibility_tree());

        let nodes = atspi_nodes_until(&bus, |nodes| nodes.iter().filter(|n| n.role == atspi::Role::PageTab).count() > 1).await;
        let tabs: Vec<_> = nodes.iter().filter(|n| n.role == atspi::Role::PageTab && !n.states.contains(atspi::State::Focused)).collect();
        let mut placed = Vec::new();
        for tab in tabs {
            let accessible = AccessibleProxy::builder(&bus).destination(tab.dest.clone()).unwrap().path(tab.path.clone()).unwrap().build().await.unwrap();
            let attributes = accessible.get_attributes().await.expect("tab attributes");
            let place = |key: &str| attributes.get(key).and_then(|value| value.parse::<usize>().ok());
            placed.push((tab, place("posinset").expect("every tab has posinset"), place("setsize").expect("every tab has setsize")));
        }
        let &(tab, position, size) = placed.iter().find(|(_, _, size)| *size > 1).unwrap_or_else(|| panic!("no tab strip with several tabs: {nodes:#?}"));
        assert!(!tab.name.is_empty() && (1..=size).contains(&position), "{} reads as {position} of {size}", tab.name);

        let component = atspi::proxy::component::ComponentProxy::builder(&bus).destination(tab.dest.clone()).unwrap().path(tab.path.clone()).unwrap().build().await.unwrap();
        let _ = component.grab_focus().await.expect("grab focus through AT-SPI");
        let request = action_rx.recv_timeout(Duration::from_secs(5)).expect("the focus request reaches ctk");
        assert_eq!(request.action, Action::Focus);
        let _ = host.apply_accessibility_action(request, 10_000_000);
        let _ = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 10_000_000);
        bridge.update_tree(host.build_accessibility_tree());
        let focused = atspi_nodes_until(&bus, |nodes| nodes.iter().any(|n| n.path == tab.path && n.states.contains(atspi::State::Focused))).await;
        assert!(focused.iter().any(|n| n.path == tab.path && n.states.contains(atspi::State::Focused)), "focus follows to {}: {focused:#?}", tab.name);
    });
}
