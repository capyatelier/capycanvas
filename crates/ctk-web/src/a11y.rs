use accesskit::{Action, ActionRequest, Affine, HasPopup, Invalid, Live, Node, NodeId, Orientation, Rect, Role, Toggled, TreeId, TreeUpdate};
use std::collections::{HashMap, HashSet};
#[cfg(target_arch = "wasm32")]
pub(crate) use platform::WebAccessibility;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AriaElement {
    pub(crate) role: Option<&'static str>,
    pub(crate) attributes: Vec<(&'static str, String)>,
    pub(crate) text: Option<String>,
    pub(crate) focusable: bool,
    pub(crate) place: Option<[f64; 4]>,
    pub(crate) children: Vec<NodeId>,
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct AriaChanges {
    pub(crate) root: Option<NodeId>,
    pub(crate) changed: Vec<(NodeId, AriaElement)>,
    pub(crate) removed: Vec<NodeId>,
    pub(crate) focus: Option<NodeId>,
}

#[derive(Default)]
pub(crate) struct AriaMirror {
    nodes: HashMap<NodeId, Node>,
    root: Option<NodeId>,
    focus: Option<NodeId>,
    shown: HashMap<NodeId, AriaElement>,
}

impl AriaMirror {
    pub(crate) fn apply(&mut self, update: TreeUpdate) -> AriaChanges {
        if let Some(tree) = &update.tree {
            self.root = Some(tree.root);
        }
        self.nodes.extend(update.nodes);
        let mut next = HashMap::new();
        let mut order = Vec::new();
        if let Some(root) = self.root {
            self.walk(root, (None, [0.0, 0.0]), Affine::IDENTITY, &mut next, &mut order);
        }
        let reachable = self.reachable();
        self.nodes.retain(|id, _| reachable.contains(id));
        let removed = self.shown.keys().filter(|id| !next.contains_key(id)).copied().collect();
        let changed = order.into_iter().filter(|id| self.shown.get(id) != next.get(id)).map(|id| (id, next[&id].clone())).collect();
        let focus = (self.focus != Some(update.focus) && next.contains_key(&update.focus)).then_some(update.focus);
        self.focus = Some(update.focus);
        self.shown = next;
        AriaChanges { root: self.root, changed, removed, focus }
    }

    fn reachable(&self) -> HashSet<NodeId> {
        let mut seen = HashSet::new();
        let mut pending: Vec<NodeId> = self.root.into_iter().collect();
        while let Some(id) = pending.pop() {
            if seen.insert(id) && let Some(node) = self.nodes.get(&id) {
                pending.extend(node.children());
            }
        }
        seen
    }

    fn shown(&self, id: &NodeId) -> bool {
        self.nodes.get(id).is_some_and(|node| !node.is_hidden() && node.role() != Role::TextRun)
    }

    fn walk(&self, id: NodeId, parent: (Option<usize>, [f64; 2]), transform: Affine, next: &mut HashMap<NodeId, AriaElement>, order: &mut Vec<NodeId>) {
        let (set_size, parent_origin) = parent;
        if !self.shown(&id) {
            return;
        }
        let node = &self.nodes[&id];
        let transform = transform * node.transform().copied().unwrap_or(Affine::IDENTITY);
        let bounds = node.bounds().map(|bounds| transform.transform_rect_bbox(bounds));
        let origin = bounds.map_or(parent_origin, |bounds| [bounds.x0, bounds.y0]);
        let mut element = aria_element(node, bounds.map(|bounds| placed(bounds, parent_origin)), set_size);
        element.children.retain(|child| self.shown(child));
        let children = element.children.clone();
        order.push(id);
        next.insert(id, element);
        for child in children {
            self.walk(child, (node.size_of_set(), origin), transform, next, order);
        }
    }

    pub(crate) fn root_label(update: &TreeUpdate) -> Option<String> {
        let root = update.tree.as_ref()?.root;
        update.nodes.iter().find(|(id, _)| *id == root)?.1.label().map(str::to_owned)
    }
}

fn placed(bounds: Rect, parent_origin: [f64; 2]) -> [f64; 4] {
    [bounds.x0 - parent_origin[0], bounds.y0 - parent_origin[1], bounds.width(), bounds.height()]
}

fn aria_role(role: Role) -> Option<&'static str> {
    Some(match role {
        Role::Button | Role::DefaultButton => "button",
        Role::CheckBox => "checkbox",
        Role::Switch => "switch",
        Role::RadioButton => "radio",
        Role::RadioGroup => "radiogroup",
        Role::Slider => "slider",
        Role::SpinButton => "spinbutton",
        Role::TextInput | Role::MultilineTextInput | Role::SearchInput | Role::EmailInput | Role::NumberInput | Role::PasswordInput | Role::PhoneNumberInput | Role::UrlInput => "textbox",
        Role::ComboBox | Role::EditableComboBox => "combobox",
        Role::List => "list",
        Role::ListItem => "listitem",
        Role::ListBox => "listbox",
        Role::ListBoxOption => "option",
        Role::Menu => "menu",
        Role::MenuBar => "menubar",
        Role::MenuItem => "menuitem",
        Role::MenuItemCheckBox => "menuitemcheckbox",
        Role::MenuItemRadio => "menuitemradio",
        Role::Tab => "tab",
        Role::TabList => "tablist",
        Role::TabPanel => "tabpanel",
        Role::Dialog => "dialog",
        Role::AlertDialog => "alertdialog",
        Role::Alert => "alert",
        Role::Status => "status",
        Role::Tooltip => "tooltip",
        Role::Group | Role::Pane | Role::Window => "group",
        Role::Toolbar => "toolbar",
        Role::ProgressIndicator => "progressbar",
        Role::Meter => "meter",
        Role::ScrollBar => "scrollbar",
        Role::Splitter => "separator",
        Role::Heading => "heading",
        Role::Image | Role::Canvas => "img",
        Role::Link => "link",
        Role::Tree => "tree",
        Role::TreeItem => "treeitem",
        Role::Grid | Role::Table => "grid",
        Role::Row => "row",
        Role::Cell | Role::GridCell => "gridcell",
        Role::Region => "region",
        _ => return None,
    })
}

fn has_text_value(role: Role) -> bool {
    matches!(aria_role(role), Some("textbox" | "combobox"))
}

fn has_range_value(role: Role) -> bool {
    matches!(aria_role(role), Some("slider" | "spinbutton" | "progressbar" | "meter" | "scrollbar"))
}

fn aria_element(node: &Node, place: Option<[f64; 4]>, set_size: Option<usize>) -> AriaElement {
    let role = node.role();
    let mut attributes: Vec<(&'static str, String)> = Vec::new();
    let mut text = None;
    if role == Role::Label {
        text = node.label().or(node.value()).map(str::to_owned);
    } else if let Some(label) = node.label() {
        attributes.push(("aria-label", label.to_owned()));
    }
    if let Some(value) = node.value() {
        if has_text_value(role) {
            text = Some(value.to_owned());
        } else if has_range_value(role) {
            attributes.push(("aria-valuetext", value.to_owned()));
        }
    }
    let description = [node.description(), node.state_description()].into_iter().flatten().collect::<Vec<_>>().join(", ");
    if !description.is_empty() {
        attributes.push(("aria-description", description));
    }
    for (name, value) in [("aria-valuenow", node.numeric_value()), ("aria-valuemin", node.min_numeric_value()), ("aria-valuemax", node.max_numeric_value())] {
        if let Some(value) = value {
            attributes.push((name, value.to_string()));
        }
    }
    for (name, set) in [("aria-disabled", node.is_disabled()), ("aria-modal", node.is_modal()), ("aria-readonly", node.is_read_only()), ("aria-required", node.is_required()), ("aria-busy", node.is_busy())] {
        if set {
            attributes.push((name, "true".into()));
        }
    }
    if let Some(toggled) = node.toggled() {
        let name = if aria_role(role) == Some("button") { "aria-pressed" } else { "aria-checked" };
        attributes.push((name, match toggled { Toggled::True => "true", Toggled::False => "false", Toggled::Mixed => "mixed" }.into()));
    }
    for (name, state) in [("aria-selected", node.is_selected()), ("aria-expanded", node.is_expanded())] {
        if let Some(state) = state {
            attributes.push((name, state.to_string()));
        }
    }
    if let Some(popup) = node.has_popup() {
        attributes.push(("aria-haspopup", match popup { HasPopup::Menu => "menu", HasPopup::Listbox => "listbox", HasPopup::Tree => "tree", HasPopup::Grid => "grid", HasPopup::Dialog => "dialog" }.into()));
    }
    if let Some(invalid) = node.invalid() {
        attributes.push(("aria-invalid", match invalid { Invalid::True => "true", Invalid::Grammar => "grammar", Invalid::Spelling => "spelling" }.into()));
    }
    if let Some(live) = node.live() {
        attributes.push(("aria-live", match live { Live::Off => "off", Live::Polite => "polite", Live::Assertive => "assertive" }.into()));
    }
    if let Some(orientation) = node.orientation() {
        attributes.push(("aria-orientation", match orientation { Orientation::Horizontal => "horizontal", Orientation::Vertical => "vertical" }.into()));
    }
    let position = node.position_in_set();
    for (name, value) in [("aria-level", node.level()), ("aria-posinset", position.map(|position| position + 1)), ("aria-setsize", position.and(set_size))] {
        if let Some(value) = value {
            attributes.push((name, value.to_string()));
        }
    }
    for (name, value) in [("aria-keyshortcuts", node.keyboard_shortcut()), ("aria-placeholder", node.placeholder()), ("aria-roledescription", node.role_description())] {
        if let Some(value) = value {
            attributes.push((name, value.to_owned()));
        }
    }
    AriaElement {
        role: aria_role(role),
        attributes,
        text,
        focusable: node.supports_action(Action::Focus),
        place,
        children: node.children().to_vec(),
    }
}

fn request(action: Action, target: NodeId) -> ActionRequest {
    ActionRequest { action, target_tree: TreeId::ROOT, target_node: target, data: None }
}

#[cfg(target_arch = "wasm32")]
mod platform {
    use super::{AriaMirror, dom};
    use accesskit::TreeUpdate;
    use ctk_runtime::platform::{AccessibilityAction, AccessibilityActivated, AccessibilityPlatform};
    use ctk_runtime::shell::AccessibilitySource;
    use std::rc::Rc;

    pub(crate) struct WebAccessibility {
        mirror: AriaMirror,
        source: AccessibilitySource,
    }

    impl WebAccessibility {
        pub(crate) fn new(initial: TreeUpdate, action: AccessibilityAction, activated: AccessibilityActivated) -> Self {
            let source = AccessibilitySource::new(initial.clone(), activated);
            dom::mount(AriaMirror::root_label(&initial), Rc::new(action), source.clone());
            Self { mirror: AriaMirror::default(), source }
        }
    }

    impl AccessibilityPlatform for WebAccessibility {
        fn is_active(&self) -> bool {
            self.source.is_active()
        }

        fn update_tree(&mut self, update: TreeUpdate) {
            let changes = self.mirror.apply(update);
            dom::apply(&changes);
        }

        fn set_root_bounds(&mut self, _width: f64, _height: f64) {}

        fn set_focused(&mut self, _focused: bool) {}
    }

    impl Drop for WebAccessibility {
        fn drop(&mut self) {
            dom::unmount();
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod dom {
    use super::{AriaChanges, AriaElement, request};
    use accesskit::{Action, ActivationHandler, NodeId};
    use ctk_runtime::platform::AccessibilityAction;
    use ctk_runtime::shell::AccessibilitySource;
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::rc::Rc;
    use wasm_bindgen::JsCast;
    use wasm_bindgen::prelude::Closure;

    const NODE: &str = "data-ctk-node";
    const KEPT: [&str; 2] = [NODE, "style"];

    struct Mirror {
        container: web_sys::HtmlElement,
        placeholder: Option<web_sys::HtmlElement>,
        elements: HashMap<NodeId, web_sys::HtmlElement>,
        texts: HashMap<NodeId, Option<String>>,
        programmatic_focus: Rc<Cell<bool>>,
        _listeners: Vec<crate::shell::Listener>,
    }

    thread_local! {
        static MIRROR: RefCell<Option<Mirror>> = const { RefCell::new(None) };
    }

    fn node_of(event: &web_sys::Event) -> Option<NodeId> {
        let target: web_sys::Element = event.target()?.dyn_into().ok()?;
        target.closest(&format!("[{NODE}]")).ok()??.get_attribute(NODE)?.parse().ok().map(NodeId)
    }

    fn listener(target: &web_sys::EventTarget, name: &'static str, handler: impl FnMut(web_sys::Event) + 'static) -> crate::shell::Listener {
        let closure = Closure::<dyn FnMut(web_sys::Event)>::new(handler);
        let _ = target.add_event_listener_with_callback(name, closure.as_ref().unchecked_ref());
        crate::shell::Listener { target: target.clone(), name, closure }
    }

    fn style(element: &web_sys::HtmlElement, properties: &[(&str, &str)]) {
        let style = element.style();
        for (name, value) in properties {
            let _ = style.set_property(name, value);
        }
    }

    pub(super) fn mount(label: Option<String>, action: Rc<AccessibilityAction>, source: AccessibilitySource) {
        let Some(root) = crate::shell::root_element() else { return };
        let Some(document) = root.owner_document() else { return };
        let Ok(container) = document.create_element("div").map(JsCast::unchecked_into::<web_sys::HtmlElement>) else { return };
        container.set_class_name("ctk-a11y");
        style(&container, &[("position", "absolute"), ("left", "0"), ("top", "0"), ("width", "100%"), ("height", "100%"), ("pointer-events", "none"), ("filter", "opacity(0%)"), ("color", "transparent")]);
        crate::surface_policy::apply_non_text_surface(&container.style());
        let Ok(placeholder) = document.create_element("div").map(JsCast::unchecked_into::<web_sys::HtmlElement>) else { return };
        crate::surface_policy::apply_non_text_surface(&placeholder.style());
        let _ = placeholder.set_attribute("role", "button");
        let _ = placeholder.set_attribute("tabindex", "0");
        if let Some(label) = &label {
            let _ = placeholder.set_attribute("aria-label", label);
        }
        let _ = container.append_child(&placeholder);
        let _ = root.append_child(&container);
        let programmatic_focus = Rc::new(Cell::new(false));
        let mut listeners = Vec::new();
        for name in ["click", "focus"] {
            let mut source = source.clone();
            listeners.push(listener(&placeholder, name, move |_| {
                if !source.is_active() {
                    let _ = source.request_initial_tree();
                }
            }));
        }
        let clicked = Rc::clone(&action);
        listeners.push(listener(&container, "click", move |event| {
            if let Some(node) = node_of(&event) {
                event.prevent_default();
                clicked(request(Action::Click, node));
            }
        }));
        let focused = Rc::clone(&programmatic_focus);
        listeners.push(listener(&container, "focusin", move |event| {
            if !focused.get() && let Some(node) = node_of(&event) {
                action(request(Action::Focus, node));
            }
        }));
        MIRROR.with(|mirror| *mirror.borrow_mut() = Some(Mirror {
            container,
            placeholder: Some(placeholder),
            elements: HashMap::new(),
            texts: HashMap::new(),
            programmatic_focus,
            _listeners: listeners,
        }));
    }

    pub(super) fn unmount() {
        if let Some(mirror) = MIRROR.with(|mirror| mirror.borrow_mut().take()) {
            mirror.container.remove();
        }
    }

    pub(super) fn apply(changes: &AriaChanges) {
        MIRROR.with(|mirror| {
            if let Some(mirror) = mirror.borrow_mut().as_mut() {
                mirror.apply(changes);
            }
        });
    }

    impl Mirror {
        fn element(&mut self, id: NodeId) -> Option<web_sys::HtmlElement> {
            if let Some(element) = self.elements.get(&id) {
                return Some(element.clone());
            }
            let element: web_sys::HtmlElement = self.container.owner_document()?.create_element("div").ok()?.unchecked_into();
            let _ = element.set_attribute(NODE, &id.0.to_string());
            style(&element, &[("position", "absolute"), ("box-sizing", "border-box"), ("margin", "0"), ("padding", "0")]);
            crate::surface_policy::apply_non_text_surface(&element.style());
            self.elements.insert(id, element.clone());
            Some(element)
        }

        fn write(&mut self, id: NodeId, aria: &AriaElement) {
            let Some(element) = self.element(id) else { return };
            for name in element.get_attribute_names().iter().filter_map(|name| name.as_string()) {
                if !KEPT.contains(&name.as_str()) {
                    let _ = element.remove_attribute(&name);
                }
            }
            if let Some(role) = aria.role {
                let _ = element.set_attribute("role", role);
            }
            for (name, value) in &aria.attributes {
                let _ = element.set_attribute(name, value);
            }
            if aria.focusable {
                let _ = element.set_attribute("tabindex", "-1");
            }
            let [left, top, width, height] = aria.place.unwrap_or_default();
            style(&element, &[("left", &format!("{left}px")), ("top", &format!("{top}px")), ("width", &format!("{width}px")), ("height", &format!("{height}px"))]);
            if self.texts.get(&id) != Some(&aria.text) {
                element.set_text_content(aria.text.as_deref());
                self.texts.insert(id, aria.text.clone());
            }
            let mut current = element.first_element_child();
            for child in &aria.children {
                let Some(wanted) = self.element(*child) else { continue };
                let wanted: &web_sys::Element = wanted.as_ref();
                if current.as_ref() == Some(wanted) {
                    current = wanted.next_element_sibling();
                } else {
                    let _ = element.insert_before(wanted, current.as_ref().map(AsRef::as_ref));
                }
            }
            while let Some(extra) = current {
                current = extra.next_element_sibling();
                extra.remove();
            }
        }

        fn apply(&mut self, changes: &AriaChanges) {
            if let Some(placeholder) = self.placeholder.take() {
                placeholder.remove();
            }
            for id in &changes.removed {
                self.texts.remove(id);
                if let Some(element) = self.elements.remove(id) {
                    element.remove();
                }
            }
            for (id, aria) in &changes.changed {
                self.write(*id, aria);
            }
            if let Some(root) = changes.root.and_then(|root| self.element(root)) && root.parent_element().as_ref() != Some(self.container.as_ref()) {
                let _ = self.container.append_child(&root);
            }
            if let Some(element) = changes.focus.and_then(|focus| self.elements.get(&focus)).filter(|element| element.has_attribute("tabindex")) && self.holds_page_focus() {
                let options = web_sys::FocusOptions::new();
                options.set_prevent_scroll(true);
                self.programmatic_focus.set(true);
                let _ = element.focus_with_options(&options);
                self.programmatic_focus.set(false);
            }
        }

        fn holds_page_focus(&self) -> bool {
            let active = self.container.owner_document().and_then(|document| document.active_element());
            active.is_none_or(|active| active.tag_name() == "BODY" || self.container.contains(Some(active.as_ref())))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AriaElement, AriaMirror};
    use accesskit::{Action, Node, NodeId, Rect, Role, Toggled, TreeId, TreeInfo, TreeUpdate};

    fn node(role: Role, label: &str, bounds: Rect, children: &[u64]) -> Node {
        let mut node = Node::new(role);
        node.set_label(label);
        node.set_bounds(bounds);
        node.set_children(children.iter().copied().map(NodeId).collect::<Vec<_>>());
        node
    }

    fn update(nodes: Vec<(u64, Node)>, full: bool, focus: u64) -> TreeUpdate {
        TreeUpdate {
            nodes: nodes.into_iter().map(|(id, node)| (NodeId(id), node)).collect(),
            tree: full.then(|| TreeInfo::new(NodeId(1))),
            tree_id: TreeId::ROOT,
            focus: NodeId(focus),
        }
    }

    fn brush(label: &str) -> Node {
        let mut brush = node(Role::Button, label, Rect::new(20.0, 10.0, 60.0, 40.0), &[]);
        brush.set_toggled(Toggled::True);
        brush.add_action(Action::Click);
        brush.add_action(Action::Focus);
        brush
    }

    fn toolbar(children: &[u64]) -> Node {
        node(Role::Toolbar, "Tools", Rect::new(10.0, 0.0, 300.0, 50.0), children)
    }

    fn ids(changed: &[(NodeId, AriaElement)]) -> Vec<u64> {
        changed.iter().map(|(id, _)| id.0).collect()
    }

    #[test]
    fn a15_a_tree_update_becomes_the_aria_mirror_node_set() {
        let mut size = node(Role::Slider, "Size", Rect::new(70.0, 10.0, 200.0, 40.0), &[]);
        size.set_numeric_value(12.0);
        size.set_min_numeric_value(1.0);
        size.set_max_numeric_value(100.0);
        size.set_value("12 px");
        size.add_action(Action::Focus);
        let mut hidden = node(Role::Button, "Hidden", Rect::new(0.0, 0.0, 1.0, 1.0), &[]);
        hidden.set_hidden();
        let mut name = node(Role::TextInput, "Name", Rect::new(10.0, 60.0, 200.0, 90.0), &[8]);
        name.set_value("Layer 1");
        let label = node(Role::Label, "Opacity", Rect::new(10.0, 100.0, 80.0, 120.0), &[]);
        let run = node(Role::TextRun, "", Rect::new(10.0, 60.0, 200.0, 90.0), &[]);
        let window = node(Role::Window, "Capy Canvas", Rect::new(0.0, 0.0, 400.0, 300.0), &[2, 6, 7, 9]);
        let mut layers = node(Role::List, "Layers", Rect::new(0.0, 200.0, 400.0, 300.0), &[10]);
        layers.set_size_of_set(2);
        let mut layer = node(Role::ListItem, "Ink", Rect::new(0.0, 250.0, 400.0, 300.0), &[]);
        layer.set_position_in_set(1);

        let mut mirror = AriaMirror::default();
        let changes = mirror.apply(update(vec![(1, window), (2, toolbar(&[3, 4, 5])), (3, brush("Brush")), (4, size), (5, hidden), (6, label), (7, name), (8, run), (9, layers), (10, layer)], true, 1));
        assert_eq!(changes.root, Some(NodeId(1)));
        assert_eq!(ids(&changes.changed), [1, 2, 3, 4, 6, 7, 9, 10], "hidden nodes and text runs stay out of the mirror");
        let element = |id: u64| changes.changed.iter().find(|(node, _)| node.0 == id).unwrap().1.clone();
        assert_eq!(element(2).children, [NodeId(3), NodeId(4)]);
        let brush_element = element(3);
        assert_eq!(brush_element.role, Some("button"));
        assert!(brush_element.attributes.contains(&("aria-pressed", "true".into())));
        assert!(brush_element.attributes.contains(&("aria-label", "Brush".into())));
        assert!(brush_element.focusable);
        assert_eq!(brush_element.place, Some([10.0, 10.0, 40.0, 30.0]), "children are placed inside their parent element");
        let size_element = element(4);
        assert_eq!(size_element.role, Some("slider"));
        for attribute in [("aria-valuenow", "12"), ("aria-valuemin", "1"), ("aria-valuemax", "100"), ("aria-valuetext", "12 px")] {
            assert!(size_element.attributes.contains(&(attribute.0, attribute.1.into())), "{attribute:?}");
        }
        assert_eq!(element(6).text.as_deref(), Some("Opacity"));
        assert_eq!(element(6).role, None);
        assert_eq!((element(7).role, element(7).text.as_deref()), (Some("textbox"), Some("Layer 1")));
        assert!(element(10).attributes.contains(&("aria-posinset", "2".into())) && element(10).attributes.contains(&("aria-setsize", "2".into())), "zero-based AccessKit positions become one-based ARIA");
        assert!(!element(9).attributes.iter().any(|(name, _)| *name == "aria-setsize"));
        assert_eq!(changes.focus, Some(NodeId(1)));

        let renamed = mirror.apply(update(vec![(3, brush("Pen"))], false, 4));
        assert_eq!(ids(&renamed.changed), [3], "a delta rewrites only the nodes it changes");
        assert_eq!(renamed.focus, Some(NodeId(4)));
        assert!(renamed.removed.is_empty());

        let pruned = mirror.apply(update(vec![(2, toolbar(&[3]))], false, 4));
        assert_eq!(ids(&pruned.changed), [2]);
        assert_eq!(pruned.removed, [NodeId(4)]);
        assert_eq!(pruned.focus, None);
    }
}
