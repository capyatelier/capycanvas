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
