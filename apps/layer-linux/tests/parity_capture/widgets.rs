#[path = "paint_bounds.rs"]
mod paint_bounds;

use super::{Value, active_in_process_window, json};
use gtk::prelude::*;
use std::collections::HashMap;

fn panel_stack(widget: &gtk::Widget) -> Option<gtk::Stack> {
    if widget.has_css_class("panel-body")
        && let Some(stack) = widget.downcast_ref::<gtk::Stack>()
    {
        return Some(stack.clone());
    }
    let mut child = widget.first_child();
    while let Some(node) = child {
        if let Some(stack) = panel_stack(&node) {
            return Some(stack);
        }
        child = node.next_sibling();
    }
    None
}

pub(super) fn capture(details: bool) -> Option<Value> {
    let window = active_in_process_window()?;
    let clip = gtk::graphene::Rect::new(0., 0., window.width() as f32, window.height() as f32);
    let mut inventory = json!({"viewport":[window.width(),window.height()],"scale":window.scale_factor(),
        "work_area":null,"header":{},"workspace_id":null,"workspace_buttons":{},"tabs":{},"rails":{},"panels":{},"native_widgets":[]});
    let mut walk = Walk {
        window: &window,
        inventory: &mut inventory,
        details,
        path: vec![],
        drawers: Vec::new(),
        font_hashes: HashMap::new(),
    };
    walk.visit(window.upcast_ref(), clip, None, None, None);
    for drawer in walk.drawers {
        drawer.publish(&mut inventory);
    }
    if inventory["workspace_id"].is_null() {
        inventory["workspace_id"] = json!(active_workspace_switch(window.upcast_ref()));
    }
    Some(inventory)
}

fn active_workspace_switch(widget: &gtk::Widget) -> Option<String> {
    if let Some(suffix) = widget.widget_name().strip_prefix("workspace-switch-")
        && widget.downcast_ref::<gtk::ToggleButton>().is_some_and(gtk::ToggleButton::is_active)
    {
        return Some(format!("builtin:workspace:{suffix}"));
    }
    let mut child = widget.first_child();
    while let Some(node) = child {
        if let Some(id) = active_workspace_switch(&node) { return Some(id); }
        child = node.next_sibling();
    }
    None
}

fn painted_bounds(widget: &gtk::Widget) -> Option<gtk::graphene::Rect> {
    use gtk::gsk;
    fn largest(node: &gsk::RenderNode) -> Option<gtk::graphene::Rect> {
        if let Some(t) = node.downcast_ref::<gsk::TransformNode>() {
            return largest(&t.child()).map(|r| t.transform().transform_bounds(&r));
        }
        if matches!(
            node.node_type(),
            gsk::RenderNodeType::TextureNode | gsk::RenderNodeType::TextureScaleNode
        ) {
            let r = node.bounds();
            return (r.width() == r.height()).then_some(r);
        }
        node.children()
            .iter()
            .filter_map(largest)
            .max_by(|a, b| a.width().total_cmp(&b.width()))
    }
    if widget.is::<gtk::Image>() {
        let content = gtk::Snapshot::new();
        gtk::WidgetPaintable::new(Some(widget)).snapshot(&content, widget.width().into(), widget.height().into());
        return content.to_node().map(|node| node.bounds());
    }
    let node = paint_bounds::snapshot(widget)?;
    largest(&node).filter(|r| r.width() > widget.width().min(widget.height()) as f32 * 0.5)
}

struct DrawerBody {
    content: [f32; 4],
    viewport: Option<[f32; 4]>,
}

#[derive(Default)]
struct DrawerObservation {
    tabs: std::collections::BTreeMap<String, (bool, [f32; 4])>,
    bodies: std::collections::BTreeMap<String, DrawerBody>,
}

impl DrawerObservation {
    fn observe(&mut self, name: &str, selected: bool, bounds: [f32; 4], viewport: Option<[f32; 4]>) {
        if let Some(panel) = name.strip_prefix("column-drawer-tab-") {
            self.tabs.insert(panel.into(), (selected, bounds));
        }
        if let Some(panel) = name.strip_prefix("drawer-panel-") {
            self.bodies.insert(panel.into(), DrawerBody { content: bounds, viewport });
        }
    }

    fn publish(self, inventory: &mut Value) {
        for (panel, (_, rect)) in &self.tabs {
            inventory["tabs"][panel] = json!(rect);
        }
        for (panel, body) in self.bodies {
            let rect = if self.tabs.is_empty() {
                body.content
            } else if self.tabs.get(&panel).is_some_and(|(selected, _)| *selected) {
                let Some(viewport) = body.viewport else { continue };
                viewport
            } else {
                continue;
            };
            inventory["panels"][&panel] = json!({
                "panel":panel,"rect":rect,"body_rect":rect,"content_rect":body.content,"elements":[]
            });
        }
    }
}

#[test]
fn drawer_inventory_pairs_a_selected_native_tab_with_its_mapped_body() {
    let content = [905., 92., 226., 745.];
    let viewport = [897., 84., 242., 761.];
    let tab = [897., 48., 97., 36.];
    let mut drawer = DrawerObservation::default();
    drawer.observe("column-drawer-tab-Brushes", true, tab, None);
    drawer.observe("column-drawer-tab-Stats", false, [994., 48., 123., 36.], None);
    drawer.observe("drawer-panel-Brushes", false, content, Some(viewport));
    drawer.observe("drawer-panel-Stats", false, content, Some(viewport));
    let mut inventory = json!({"panels":{},"tabs":{}});
    drawer.publish(&mut inventory);
    assert_eq!(inventory["tabs"]["Brushes"], json!(tab));
    assert_eq!(inventory["panels"]["Brushes"]["rect"], json!(viewport));
    assert_eq!(inventory["panels"]["Brushes"]["content_rect"], json!(content));
    assert!(inventory["panels"].get("Stats").is_none());
}

struct Walk<'a> {
    window: &'a gtk::Window,
    inventory: &'a mut Value,
    details: bool,
    path: Vec<u32>,
    drawers: Vec<DrawerObservation>,
    font_hashes: HashMap<gtk::pango::Font, Option<String>>,
}

fn rect(r: &gtk::graphene::Rect) -> [f32; 4] {
    [r.x(), r.y(), r.width(), r.height()]
}

impl Walk<'_> {
    fn visit(
        &mut self,
        widget: &gtk::Widget,
        clip: gtk::graphene::Rect,
        owner: Option<&str>,
        group_stack: Option<&gtk::Stack>,
        drawer: Option<usize>,
    ) {
        if !widget.is_mapped() || widget.opacity() <= 0. {
            return;
        }
        let native_popup = widget.native().and_then(|native| native.surface()).is_some_and(|surface| surface.is::<gtk::gdk::Popup>());
        let allocation = if native_popup {
            super::window_rect(widget.clone(), self.window, true)
                .map(|[x, y, w, h]| gtk::graphene::Rect::new(x as f32, y as f32, w as f32, h as f32))
        } else { widget.compute_bounds(self.window) };
        let Some(allocation) = allocation else { return };
        let clip = if native_popup && widget.is::<gtk::Native>() {
            gtk::graphene::Rect::new(0., 0., self.window.width() as f32, self.window.height() as f32)
        } else { clip };
        let Some(visible) = allocation.intersection(&clip) else {
            return;
        };
        if visible.width() <= 0. || visible.height() <= 0. {
            return;
        }
        let classes = widget.css_classes();
        let group = classes
            .iter()
            .any(|c| c.starts_with("column-group-"))
            .then(|| panel_stack(widget))
            .flatten();
        let group_stack = group.as_ref().or(group_stack);
        let group_panel = group.as_ref().and_then(|s| s.visible_child_name());
        let active = widget
            .downcast_ref::<gtk::Stack>()
            .filter(|stack| stack.has_css_class("panel-body"))
            .and_then(|s| s.visible_child_name());
        let owner = active.as_deref().or(group_panel.as_deref()).or(owner);
        if let Some(area) = layer_linux::drawing_work_area(widget)
            && let Some(transform) = widget.compute_transform(self.window)
        {
            let local = gtk::graphene::Rect::new(area.x, area.y, area.width, area.height);
            self.inventory["work_area"] = json!(rect(&transform.transform_bounds(&local)));
        }
        let name = widget.widget_name();
        let kind = widget.type_().name();
        let drawer = if kind == "CapyContentDrawer" {
            self.drawers.push(DrawerObservation::default());
            Some(self.drawers.len() - 1)
        } else {
            drawer
        };
        if let Some(id) = drawer {
            let viewport = if name.starts_with("drawer-panel-") {
                widget.ancestor(gtk::ScrolledWindow::static_type())
                    .filter(|scroller| scroller.has_css_class("panel-body"))
                    .and_then(|scroller| scroller.compute_bounds(self.window))
                    .map(|bounds| rect(&bounds))
            } else { None };
            self.drawers[id].observe(
                name.as_str(), widget.has_css_class("selected-tool"), rect(&visible), viewport,
            );
        }
        let owner = drawer
            .and_then(|_| name.strip_prefix("drawer-panel-"))
            .or(owner);
        let r = json!(rect(&allocation));
        if let Some(p) = group_panel.as_deref() {
            self.inventory["panels"][p] = json!({"panel":p,"rect":rect(&visible),"elements":[]});
        }
        if let Some(p) = active.as_deref() {
            self.inventory["panels"][p]["body_rect"] = json!(rect(&visible));
        }
        if let Some(p) = name.strip_prefix("column-icon-") {
            self.inventory["rails"][p] = json!(rect(&visible));
        }
        if let Some(suffix) = name.strip_prefix("workspace-switch-")
            && let Some(button) = widget.downcast_ref::<gtk::ToggleButton>()
        {
            let id = format!("builtin:workspace:{suffix}");
            self.inventory["workspace_buttons"][&id] = r.clone();
            if button.is_active() {
                self.inventory["workspace_id"] = json!(id);
            }
        }
        if name.as_str() == "workspace-switcher" {
            self.inventory["header"]["workspace_switcher"] = r.clone();
        }
        if name.as_str() == "workspace-window-bar" {
            self.inventory["header"]["rect"] = r.clone();
        }
        if widget.is::<gtk::Button>()
            && widget
                .parent()
                .is_some_and(|p| p.type_().name() == "LayerPanelTabs")
            && let Some(stack) = group_stack
        {
            let mut i = 0;
            let mut sibling = widget.prev_sibling();
            while let Some(node) = sibling {
                i += u32::from(node.is::<gtk::Button>());
                sibling = node.prev_sibling();
            }
            if let Some(page) = stack.pages().item(i).and_downcast::<gtk::StackPage>()
                && let Some(panel) = page.name()
            {
                self.inventory["tabs"][panel.as_str()] = json!(rect(&visible));
            }
        }
        if self.details {
            let label = widget.downcast_ref::<gtk::Label>();
            let mut entry = json!({"kind":kind,"id":(name.as_str()!=kind).then_some(name.as_str()),
                "classes":classes.iter().map(|v|v.as_str()).collect::<Vec<_>>(),"label":label.map(|l|l.text().to_string()),
                "css_name":widget.css_name().as_str(),"tooltip":widget.tooltip_text().map(|v|v.to_string()),"icon":widget.downcast_ref::<gtk::Image>().and_then(|v|v.icon_name()).map(|s|s.to_string()),
                "rect":r,"visible_rect":rect(&visible),"panel":owner,"path":self.path});
            if (kind == "CapyColorWheel" || kind == "CapyFillGesture" || widget.is::<gtk::Image>())
                && let Some(native) = widget.native().and_then(|n| n.dynamic_cast::<gtk::Widget>().ok())
                && let Some(to_native) = widget.compute_transform(&native)
                && let Some(border) = widget.compute_bounds(&native)
            {
                let paint = if kind == "CapyFillGesture" { paint_bounds::bounds(widget) } else { painted_bounds(widget) };
                if paint.is_some() || kind == "CapyFillGesture" {
                    entry["paint_rect"] = json!(paint.map(|local| {
                        let r = to_native.transform_bounds(&local);
                        [r.x() + allocation.x() - border.x(), r.y() + allocation.y() - border.y(), r.width(), r.height()]
                    }));
                }
            }
            if let Some(label) = label {
                let layout = label.layout();
                let (x, y) = label.layout_offsets();
                let ink = layout.pixel_extents().0;
                entry["text_bounds"] = json!([
                    allocation.x() + (x + ink.x()) as f32,
                    allocation.y() + (y + ink.y()) as f32,
                    ink.width(),
                    ink.height()
                ]);
                entry["baseline"] = json!(
                    allocation.y() + y as f32 + layout.baseline() as f32 / gtk::pango::SCALE as f32
                );
                let mut faces = layout
                    .lines_readonly()
                    .into_iter()
                    .flat_map(|line| line.runs())
                    .map(|run| run.item().analysis().font());
                if let Some(first) = faces.next() {
                    let desc = first.describe_with_absolute_size();
                    entry["font_family"] = json!(desc.family().map(|name| name.to_string()));
                    entry["font_size"] = json!(desc.size() as f32 / gtk::pango::SCALE as f32);
                    entry["font_weight"] =
                        json!(gtk::glib::translate::IntoGlib::into_glib(desc.weight()));
                    if faces.all(|font| font == first) {
                        let hash = self.font_hashes.entry(first).or_insert_with_key(|font| {
                            let data: Value = serde_json::from_slice(&font.serialize()).ok()?;
                            let digest = data["checksum"].as_str()?;
                            (digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()))
                                .then(|| digest.to_owned())
                        });
                        entry["font_sha256"] = json!(hash);
                    }
                }
            }
            self.inventory["native_widgets"]
                .as_array_mut()
                .unwrap()
                .push(entry);
        }
        let child_clip = if widget.overflow() == gtk::Overflow::Hidden {
            visible
        } else {
            clip
        };
        let mut child = widget.first_child();
        let mut i = 0;
        while let Some(node) = child {
            self.path.push(i);
            self.visit(&node, child_clip, owner, group_stack, drawer);
            self.path.pop();
            child = node.next_sibling();
            i += 1;
        }
    }
}
