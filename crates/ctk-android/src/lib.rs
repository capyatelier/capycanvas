#![cfg_attr(not(target_os = "android"), allow(dead_code))]

mod a11y;
mod display;
mod documents;
mod drag;
mod ime;
mod insets;
mod lifecycle;
mod motion;
mod pacing;
mod placement;
mod services;

#[cfg(target_os = "android")]
mod host;
#[cfg(target_os = "android")]
mod looper;
#[cfg(target_os = "android")]
mod shell;

pub use display::{
    DisplayColor, current_display_color, desired_hdr_headroom, effective_headroom,
    hdr_host_eligible, set_display_wake,
};
pub use lifecycle::DrawableTarget;
#[cfg(feature = "test-support")]
pub use motion::finger_router_inputs;
#[cfg(target_os = "android")]
pub use host::{
    NativeWindow, OpenedFilesSink, forward_opened_files, gallery_has_saf_tree,
    gallery_list, gallery_mkdir, gallery_open_read, gallery_remove,
    gallery_rename, gallery_write_from_file, set_desired_hdr_headroom,
    set_starting_window_dark, watch_gallery,
};
#[cfg(target_os = "android")]
pub use pacing::FrameTimeline;
#[cfg(target_os = "android")]
pub use shell::{AndroidEmbeddedSurface, AndroidRuntimePlatform};

pub(crate) fn locale_tags(list: &str) -> Vec<String> {
    list.split(',').map(str::trim).filter(|tag| !tag.is_empty()).map(str::to_owned).collect()
}

pub(crate) fn back_gesture_phase(
    phase: i32,
    progress: f32,
) -> Option<ctk_runtime::router::BackGesturePhase> {
    use ctk_runtime::router::BackGesturePhase;
    match phase {
        0 => Some(BackGesturePhase::Started),
        1 => Some(BackGesturePhase::Progress(progress.clamp(0.0, 1.0))),
        2 => Some(BackGesturePhase::Committed),
        3 => Some(BackGesturePhase::Cancelled),
        _ => None,
    }
}

pub fn jni_entry<T>(fallback: T, body: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)).unwrap_or(fallback)
}

#[cfg(test)]
mod jni_tests {
    #[test]
    fn a_locale_list_gives_its_language_tags_in_order() {
        assert_eq!(super::locale_tags("ja-JP,zh-Hant-TW,en-US"), ["ja-JP", "zh-Hant-TW", "en-US"]);
        assert!(super::locale_tags("").is_empty());
    }

    #[test]
    fn a_panicking_jni_call_returns_its_fallback_instead_of_unwinding_into_java() {
        assert_eq!(super::jni_entry(-1, || -> i32 { std::panic::resume_unwind(Box::new("load failed")) }), -1);
        assert_eq!(super::jni_entry(-1, || 3), 3);
    }

    #[test]
    fn back_gesture_codes_decode_predictive_back_phases() {
        use ctk_runtime::router::BackGesturePhase;
        assert_eq!(super::back_gesture_phase(0, 0.0), Some(BackGesturePhase::Started));
        assert_eq!(super::back_gesture_phase(1, 0.4), Some(BackGesturePhase::Progress(0.4)));
        assert_eq!(super::back_gesture_phase(1, 1.8), Some(BackGesturePhase::Progress(1.0)));
        assert_eq!(super::back_gesture_phase(2, 1.0), Some(BackGesturePhase::Committed));
        assert_eq!(super::back_gesture_phase(3, 0.0), Some(BackGesturePhase::Cancelled));
        assert_eq!(super::back_gesture_phase(9, 0.0), None);
    }

    #[test]
    fn every_jni_function_of_the_ctk_android_shell_and_app_runs_inside_jni_entry() {
        let mut pending = ["src", "../../apps/layer-android-gpu/src"].map(|dir| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(dir)).to_vec();
        let (mut functions, mut unguarded) = (0, Vec::new());
        while let Some(path) = pending.pop() {
            if path.is_dir() {
                pending.extend(std::fs::read_dir(path).unwrap().map(|entry| entry.unwrap().path()));
                continue;
            }
            if path.extension().is_none_or(|extension| extension != "rs") { continue; }
            let source = std::fs::read_to_string(&path).unwrap();
            for function in source.split("extern \"system\" fn ").skip(1) {
                functions += 1;
                let (signature, body) = function.split_once('{').unwrap();
                if !["crate::jni_entry(", "ctk_android::jni_entry("].iter().any(|guard| body.trim_start().starts_with(guard)) {
                    unguarded.push(signature.split('(').next().unwrap().to_owned());
                }
            }
        }
        assert!(functions >= 6, "{functions}");
        assert!(unguarded.is_empty(), "{unguarded:?}");
    }
}
