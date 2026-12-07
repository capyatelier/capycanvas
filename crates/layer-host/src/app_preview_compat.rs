use crate::tests::{frame_step, gpu_host};
use layer_core::package::codec::PreparedPackage;
use layer_ui::{CommandId, DocumentLocation, DocumentRequest, HostRequestKind, Platform, UiAction};
use std::sync::atomic::AtomicBool;

#[test]
#[ignore = "hardware GPU and CAPY_COMPAT_OUT"]
fn write_app_preview_fixture() {
    let directory = std::path::PathBuf::from(std::env::var_os("CAPY_COMPAT_OUT").expect("CAPY_COMPAT_OUT"));
    let (_reference, mut host) = gpu_host(Platform::Gtk, [768, 512]);
    host.session.renderer_mut().0.as_mut().unwrap().finish_startup_catalog();
    let clock = std::cell::Cell::new(0);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let settle = |host: &mut crate::NativeHost| {
        while !host.startup.complete || host.session.frame_demand() != layer_render::FrameDemand::Wait {
            frame_step(host, &clock, deadline);
        }
    };
    settle(&mut host);
    host.session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    settle(&mut host);
    host.session.dispatch(UiAction::Invoke { command: CommandId::SaveDocument }).unwrap();
    let request = host.session.state().requests.iter().find_map(|request| match &request.kind {
        HostRequestKind::Document { request: DocumentRequest::Save { .. } } => Some(request.id),
        _ => None,
    }).unwrap();
    let location = DocumentLocation { uri: "app-preview.capy".into(), name: "app-preview.capy".into() };
    let capture = host.session.capture_project_save(request, location).unwrap();
    let cancelled = AtomicBool::new(false);
    let preview = crate::tasks::gpu(&host.session).unwrap().snapshot_gpu().package_preview(&capture, &cancelled);
    let package = PreparedPackage::prepare(&capture, preview, &cancelled).unwrap();
    std::fs::create_dir_all(&directory).unwrap();
    package.write(&mut std::fs::File::create(directory.join("app-preview.capy")).unwrap(), &cancelled).unwrap();
}
