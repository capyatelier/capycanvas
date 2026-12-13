use crate::protocol::wait_owner_idle_stepping;
use crate::wait::wait_until;
use layer_ui_owner::app::GpuApp;
use std::time::Duration;

pub fn assert_maximize_reaches_quiet(app: &GpuApp, step: &dyn Fn(), advance: &dyn Fn(Duration)) {
    let deadline = Duration::from_secs(15);
    assert!(wait_until(deadline, step, || app.layout().configured && app.ui_presents() > 0), "initial configure");
    assert!(wait_until(deadline, step, || app.target_rect(layer_ui_app::TargetQuery::LaunchCover).is_none()),
        "the launch cover never revealed the workspace");
    assert!(!app.layout().maximized, "the window must start unmaximized");
    let before = app.ui_presents();
    let scene = app.shared.ui.presented_scene_seq();
    app.maximize();
    assert!(wait_until(deadline, step, || app.layout().maximized && app.shared.ui.presented_scene_seq() > scene),
        "maximized workspace frame was never presented");
    let settled = || wait_owner_idle_stepping(app, deadline, |query| !query.workspace_images_pending && app.ui_settled(),
        "maximized workspace never settled its images and scene", step).unwrap();
    let owner = settled();
    let publications = || (app.ui_presents(), owner.stats.lock().unwrap().camera_publications.len());
    let at_rest = publications();
    assert!(at_rest.0 > before, "maximize did not present");
    assert!(at_rest.0 - before <= 16, "maximize exceeded 16 UI presents");
    advance(Duration::from_nanos(owner.frame_period_ns.max(1) * 16));
    let later = settled();
    assert_eq!(publications(), at_rest, "workspace or canvas presented again without input");
    assert_eq!(later.frames_rendered, owner.frames_rendered, "canvas rendered again without input");
}
