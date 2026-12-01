#[test]
#[ignore = "private 120 Hz Mutter; workspace-motion.sh gpu-wayland --native-test=native_window_resize_presentations"]
fn native_window_resize_presentations() {
    layer_ui_driver::resize::run_native_window_resize_presentations(crate::launch_app);
}
