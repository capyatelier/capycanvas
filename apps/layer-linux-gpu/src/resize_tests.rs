#[test]
#[ignore = "private 120 Hz Mutter; workspace-motion.sh gpu-wayland --native-test=native_window_resize_presentations"]
fn native_window_resize_presentations() {
    layer_ui_driver::resize::run_native_window_resize_presentations(crate::launch_app);
}

#[test]
#[ignore = "private Mutter; workspace-motion.sh gpu-wayland --native-test=native_maximize_without_input_reaches_quiet"]
fn native_maximize_without_input_reaches_quiet() {
    let app = crate::launch_app("art.capycanvas.MaximizeQuiet", [1440, 900]).unwrap();
    layer_ui_driver::resize::assert_maximize_reaches_quiet(&app, &std::thread::sleep);
    app.close();
}
