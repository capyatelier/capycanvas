use ctk_runtime::lifecycle::Lifecycle;
use ctk_runtime::services::FileFilter;

pub(crate) fn accept_list(filters: &[FileFilter]) -> String {
    filters.iter().flat_map(|filter| filter.extensions.iter()).map(|extension| format!(".{extension}")).collect::<Vec<_>>().join(",")
}

pub(crate) fn page_lifecycle(event: &str, visible: bool) -> Lifecycle {
    match event {
        "freeze" => Lifecycle::Suspended,
        "pagehide" => Lifecycle::Hidden,
        _ if visible => Lifecycle::Active,
        _ => Lifecycle::Hidden,
    }
}

pub(crate) fn pen_contact(pointer_id: i32) -> u64 {
    u64::from(pointer_id.unsigned_abs()).max(1)
}

pub(crate) fn pen_cursor_device(pointer_id: i32) -> ctk::CursorDevice {
    ctk::CursorDevice::Pen(pen_contact(pointer_id))
}

pub(crate) fn css_px(value: &str) -> f32 {
    value.trim().strip_suffix("px").and_then(|number| number.trim().parse::<f32>().ok()).filter(|px| px.is_finite() && *px >= 0.0).unwrap_or(0.0)
}

pub(crate) fn safari_rotation_step(previous_degrees: f32, degrees: f32) -> f32 {
    (degrees - previous_degrees).to_radians()
}

pub(crate) fn clipboard_format(media_type: &str) -> String {
    format!("web {media_type}")
}

pub(crate) fn app_media_type(format: &str, known: &[&'static str]) -> Option<&'static str> {
    known.iter().copied().find(|media_type| clipboard_format(media_type) == format)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn the_pen_cursor_is_keyed_by_the_contact_the_router_hovers_with() {
        use ctk::{CursorDecision, CursorDevice, PointerSource};
        use ctk_scene::CursorIcon;
        for pointer_id in [0, 1, 2, 7, -3] {
            let source = PointerSource::Pen { tool_id: pen_contact(pointer_id) };
            let decision = CursorDecision { idle: CursorIcon::Hidden, devices: [Some((CursorDevice::of(source).unwrap(), CursorIcon::Default)), None, None, None] };
            assert_eq!(decision.for_device(pen_cursor_device(pointer_id)), CursorIcon::Default, "pointer {pointer_id}");
        }
    }

    #[test]
    fn web8_safe_area_insets_read_from_css_pixels_and_safari_rotation_arrives_as_steps() {
        assert_eq!(css_px("47px"), 47.0);
        assert_eq!(css_px(" 0.5px "), 0.5);
        assert_eq!(css_px(""), 0.0);
        assert_eq!(css_px("auto"), 0.0);
        assert_eq!(css_px("-3px"), 0.0);
        assert!((safari_rotation_step(10.0, 25.0) - 15f32.to_radians()).abs() < 1e-6);
        assert_eq!(safari_rotation_step(25.0, 25.0), 0.0);
    }

    #[test]
    fn web6_page_hide_and_freeze_reach_the_owner_as_hidden_and_suspended_whatever_the_visibility() {
        assert_eq!(page_lifecycle("pagehide", true), Lifecycle::Hidden, "a page leaving the history hides even while it still reports visible");
        assert_eq!(page_lifecycle("freeze", true), Lifecycle::Suspended);
        assert_eq!(page_lifecycle("pageshow", true), Lifecycle::Active);
        assert_eq!(page_lifecycle("visibilitychange", false), Lifecycle::Hidden);
        assert_eq!(page_lifecycle("resume", true), Lifecycle::Active);
    }

    #[test]
    fn web5_file_filters_become_an_input_accept_list_and_app_clipboard_data_keeps_its_media_type() {
        let filters = [
            FileFilter { name: Arc::from("Drawings"), extensions: vec!["capy"] },
            FileFilter { name: Arc::from("Images"), extensions: vec!["png", "jpg"] },
        ];
        assert_eq!(accept_list(&filters), ".capy,.png,.jpg");
        assert_eq!(accept_list(&[]), "");
        assert_eq!(clipboard_format("application/x-capy-clip"), "web application/x-capy-clip");
        let known = ["application/x-capy-clip"];
        assert_eq!(app_media_type("web application/x-capy-clip", &known), Some("application/x-capy-clip"));
        assert_eq!(app_media_type("image/png", &known), None);
        assert_eq!(app_media_type("web application/x-other", &known), None);
    }
}
