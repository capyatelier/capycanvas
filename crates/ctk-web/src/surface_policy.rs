#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SurfacePointerKind {
    Mouse,
    Pen,
    Touch,
}

impl SurfacePointerKind {
    pub(crate) fn from_dom(pointer_type: &str) -> Self {
        match pointer_type {
            "mouse" => Self::Mouse,
            "pen" => Self::Pen,
            _ => Self::Touch,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SurfaceEvent {
    PointerDown(SurfacePointerKind),
    TouchStart,
    TouchMove,
    SelectStart,
    ContextMenu,
    MouseDown,
}

impl SurfaceEvent {
    pub(crate) fn from_dom(event_type: &str) -> Option<Self> {
        match event_type {
            "touchstart" => Some(Self::TouchStart),
            "touchmove" => Some(Self::TouchMove),
            "selectstart" => Some(Self::SelectStart),
            "contextmenu" => Some(Self::ContextMenu),
            "mousedown" => Some(Self::MouseDown),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SurfaceTarget {
    NonTextSurface,
    EditableText,
    External,
}

pub(crate) const NON_TEXT_SURFACE_STYLES: &[(&str, &str)] = &[
    ("user-select", "none"),
    ("-webkit-user-select", "none"),
    ("-webkit-touch-callout", "none"),
    ("touch-action", "none"),
];

pub(crate) const EDITABLE_TEXT_STYLES: &[(&str, &str)] = &[
    ("user-select", "text"),
    ("-webkit-user-select", "text"),
    ("-webkit-touch-callout", "default"),
];

pub(crate) fn should_prevent_default(event: SurfaceEvent, target: SurfaceTarget) -> bool {
    match (event, target) {
        (_, SurfaceTarget::EditableText | SurfaceTarget::External) => false,
        (
            SurfaceEvent::PointerDown(SurfacePointerKind::Pen | SurfacePointerKind::Touch)
            | SurfaceEvent::TouchStart
            | SurfaceEvent::TouchMove
            | SurfaceEvent::SelectStart
            | SurfaceEvent::ContextMenu
            | SurfaceEvent::MouseDown,
            SurfaceTarget::NonTextSurface,
        ) => true,
        (SurfaceEvent::PointerDown(SurfacePointerKind::Mouse), SurfaceTarget::NonTextSurface) => false,
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn apply_non_text_surface(style: &web_sys::CssStyleDeclaration) {
    apply_styles(style, NON_TEXT_SURFACE_STYLES);
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn apply_editable_text_surface(style: &web_sys::CssStyleDeclaration) {
    apply_styles(style, EDITABLE_TEXT_STYLES);
}

#[cfg(target_arch = "wasm32")]
fn apply_styles(style: &web_sys::CssStyleDeclaration, properties: &[(&str, &str)]) {
    for (name, value) in properties {
        let _ = style.set_property(name, value);
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn classify_event_target(
    event: &web_sys::Event,
    root: &web_sys::HtmlElement,
    ime_target: &web_sys::HtmlTextAreaElement,
    ime_enabled: bool,
) -> SurfaceTarget {
    use wasm_bindgen::JsCast;

    let Some(target) = event.target() else {
        return SurfaceTarget::NonTextSurface;
    };
    let node = target.dyn_ref::<web_sys::Node>();
    let element = target
        .dyn_ref::<web_sys::Element>()
        .cloned()
        .or_else(|| node.and_then(web_sys::Node::parent_element));

    if let Some(element) = &element {
        let ime_element: &web_sys::Element = ime_target.as_ref();
        if element == ime_element {
            return if ime_enabled { SurfaceTarget::EditableText } else { SurfaceTarget::NonTextSurface };
        }
        if element.is_instance_of::<web_sys::HtmlInputElement>()
            || element.is_instance_of::<web_sys::HtmlTextAreaElement>()
            || element.dyn_ref::<web_sys::HtmlElement>().is_some_and(web_sys::HtmlElement::is_content_editable)
        {
            return SurfaceTarget::EditableText;
        }
    }

    let root_node: &web_sys::Node = root.as_ref();
    let belongs_to_surface = node.is_none_or(|target_node| {
        root_node.contains(Some(target_node)) || target_node.contains(Some(root_node))
    });
    if belongs_to_surface {
        SurfaceTarget::NonTextSurface
    } else {
        SurfaceTarget::External
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_text_surface_styles_disable_webkit_selection_callout_and_touch_gestures() {
        for required in [
            ("user-select", "none"),
            ("-webkit-user-select", "none"),
            ("-webkit-touch-callout", "none"),
            ("touch-action", "none"),
        ] {
            assert!(NON_TEXT_SURFACE_STYLES.contains(&required), "missing {required:?}");
        }
    }

    #[test]
    fn editable_text_styles_preserve_selection_on_text_inputs() {
        for required in [("user-select", "text"), ("-webkit-user-select", "text")] {
            assert!(EDITABLE_TEXT_STYLES.contains(&required), "missing {required:?}");
        }
    }

    #[test]
    fn pen_touch_and_selectstart_prevent_default_on_non_text_surfaces() {
        for event in [
            SurfaceEvent::PointerDown(SurfacePointerKind::Pen),
            SurfaceEvent::PointerDown(SurfacePointerKind::Touch),
            SurfaceEvent::TouchStart,
            SurfaceEvent::TouchMove,
            SurfaceEvent::SelectStart,
            SurfaceEvent::ContextMenu,
            SurfaceEvent::MouseDown,
        ] {
            assert!(
                should_prevent_default(event, SurfaceTarget::NonTextSurface),
                "{event:?} must prevent default on non-text surfaces"
            );
        }
        assert!(!should_prevent_default(
            SurfaceEvent::PointerDown(SurfacePointerKind::Mouse),
            SurfaceTarget::NonTextSurface
        ));
    }

    #[test]
    fn editable_text_and_external_targets_never_prevent_default() {
        let all_events = [
            SurfaceEvent::PointerDown(SurfacePointerKind::Mouse),
            SurfaceEvent::PointerDown(SurfacePointerKind::Pen),
            SurfaceEvent::PointerDown(SurfacePointerKind::Touch),
            SurfaceEvent::TouchStart,
            SurfaceEvent::TouchMove,
            SurfaceEvent::SelectStart,
            SurfaceEvent::ContextMenu,
            SurfaceEvent::MouseDown,
        ];
        for target in [SurfaceTarget::EditableText, SurfaceTarget::External] {
            for event in all_events {
                assert!(
                    !should_prevent_default(event, target),
                    "{event:?} must not prevent default for {target:?}"
                );
            }
        }
    }

    #[test]
    fn dom_pointer_and_event_names_map_to_surface_policy_variants() {
        assert_eq!(SurfacePointerKind::from_dom("mouse"), SurfacePointerKind::Mouse);
        assert_eq!(SurfacePointerKind::from_dom("pen"), SurfacePointerKind::Pen);
        assert_eq!(SurfacePointerKind::from_dom("touch"), SurfacePointerKind::Touch);
        assert_eq!(SurfacePointerKind::from_dom(""), SurfacePointerKind::Touch);

        assert_eq!(SurfaceEvent::from_dom("touchstart"), Some(SurfaceEvent::TouchStart));
        assert_eq!(SurfaceEvent::from_dom("touchmove"), Some(SurfaceEvent::TouchMove));
        assert_eq!(SurfaceEvent::from_dom("selectstart"), Some(SurfaceEvent::SelectStart));
        assert_eq!(SurfaceEvent::from_dom("contextmenu"), Some(SurfaceEvent::ContextMenu));
        assert_eq!(SurfaceEvent::from_dom("mousedown"), Some(SurfaceEvent::MouseDown));
        assert_eq!(SurfaceEvent::from_dom("click"), None);
    }
}
