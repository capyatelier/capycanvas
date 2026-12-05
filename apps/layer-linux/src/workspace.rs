//! Native controls around one shared session. This file translates state into
//! GTK widgets; document, command and docking decisions stay in layer-ui.

use crate::{
    canvas::GpuCanvas,
    squircle::concave_foot,
    tiles::{self, TileStrip},
};
use adw::prelude::*;
use gtk::{gdk, glib, subclass::prelude::*};
use layer_ui::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
type ChromeContact = (Option<gdk::Device>, Option<gdk::EventSequence>, u32);

#[path = "workspace_bubbles.rs"]
mod bubbles;
#[path = "workspace_columns.rs"]
mod columns;
#[path = "workspace_customization.rs"]
mod customization;
pub(crate) use customization::tool_group_overlay;
#[path = "toolbar_components.rs"]
pub(crate) mod toolbar_components;
#[path = "workspace_drawer.rs"]
mod drawers;
#[path = "workspace_edge_grab.rs"]
mod edge_grab;
#[path = "workspace_header.rs"]
mod header;
#[path = "workspace_phone.rs"]
mod phone;
#[path = "workspace_phone_menu.rs"]
mod phone_menu;
#[path = "workspace_manager.rs"]
mod manager;
#[path = "workspace_tab_drag.rs"]
mod tab_drag;
#[path = "tool_catalog.rs"]
mod tool_catalog;
#[path = "workspace_update.rs"]
mod workspace_update;
pub(crate) use tab_drag::{NativeTabSlide, SlidingTab};

mod allocation {
    use super::*;

    #[derive(Default)]
    pub struct PanelColumns {
        pub preview: RefCell<Option<gtk::Widget>>,
        pub configuration: RefCell<Option<gtk::Widget>>,
        pub expansion: Cell<Option<PanelExpansion>>,
        pub join: RefCell<Option<gtk::DrawingArea>>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for PanelColumns {
        const NAME: &'static str = "CapyPanelColumns";
        type Type = super::PanelColumns;
        type ParentType = gtk::Widget;
    }
    impl ObjectImpl for PanelColumns {
        fn dispose(&self) {
            if let Some(join) = self.join.take() {
                join.unparent();
            }
            for child in [self.preview.take(), self.configuration.take()]
                .into_iter()
                .flatten()
            {
                child.unparent();
            }
        }
    }
    impl WidgetImpl for PanelColumns {
        fn contains(&self, x: f64, y: f64) -> bool {
            self.expansion.get().map_or_else(
                || self.parent_contains(x, y),
                |e| e.contains([e.bounds.x + x as f32, e.bounds.y + y as f32]),
            )
        }
        fn measure(&self, _: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            (0, 0, -1, -1)
        }
        fn size_allocate(&self, width: i32, height: i32, _: i32) {
            let normal = Bounds {
                x: 0.0,
                y: 0.0,
                width: width as f32,
                height: height as f32,
            };
            for (child, bounds) in [
                (
                    self.preview.borrow().clone(),
                    self.expansion.get().map_or(normal, |e| e.preview),
                ),
                (
                    self.configuration.borrow().clone(),
                    self.expansion.get().map_or(normal, |e| e.configuration),
                ),
            ] {
                if let Some(child) = child {
                    allocate_at(&child, bounds);
                }
            }
            if let Some(join) = self.join.borrow().as_ref() {
                let expanded = self.expansion.get();
                join.set_visible(expanded.is_some_and(|e| e.concave_join));
                if let Some(e) = expanded {
                    let left = e.configuration.x < e.preview.x;
                    let class = if left {
                        "configuration-left"
                    } else {
                        "configuration-right"
                    };
                    let other = if left {
                        "configuration-right"
                    } else {
                        "configuration-left"
                    };
                    self.obj().remove_css_class(other);
                    self.obj().add_css_class(class);
                    if e.configuration.y == 0.0 {
                        self.obj().add_css_class("configuration-flush");
                    } else {
                        self.obj().remove_css_class("configuration-flush");
                    }
                    let x = if left {
                        e.preview.x - 8.0
                    } else {
                        e.preview.x + e.preview.width
                    };
                    if join.is_visible() {
                        allocate_at(
                            join.upcast_ref(),
                            Bounds {
                                x,
                                y: e.configuration.y - 8.0,
                                width: 8.0,
                                height: 8.0,
                            },
                        );
                        join.queue_draw();
                    }
                }
            }
        }
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            for child in [
                self.preview.borrow().clone(),
                self.configuration.borrow().clone(),
            ]
            .into_iter()
            .flatten()
            {
                self.obj().snapshot_child(&child, snapshot);
            }
            if let Some(join) = self.join.borrow().as_ref()
                && join.is_visible()
            {
                self.obj().snapshot_child(join, snapshot);
            }
        }
    }

    #[derive(Default)]
    pub struct DockSurface {
        pub(super) layout: RefCell<LayoutResolveInput<'static>>,
        pub(super) children: RefCell<Vec<(Slot, gtk::Widget)>>,
        pub(super) owner: RefCell<std::rc::Weak<Workspace>>,
        pub(super) transition: Cell<Option<(u32, Bounds, f32)>>,
        pub(super) animation: RefCell<Option<adw::TimedAnimation>>,
        pub(super) drag_overlay: RefCell<Option<(gtk::gsk::RenderNode, gtk::graphene::Point)>>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for DockSurface {
        const NAME: &'static str = "LayerDockSurface";
        type Type = super::DockSurface;
        type ParentType = gtk::Widget;
    }
    impl ObjectImpl for DockSurface {
        fn dispose(&self) {
            for (_, child) in self.children.take() {
                child.unparent();
            }
        }
    }
    impl WidgetImpl for DockSurface {
        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            // Dock allocation can shrink below an individual panel's natural
            // size. Content panels scroll; tool ribbons clip their overflow.
            if orientation == gtk::Orientation::Horizontal {
                (280, 1200, -1, -1)
            } else {
                (280, 900, -1, -1)
            }
        }
        fn size_allocate(&self, width: i32, height: i32, _: i32) {
            if let Some(owner) = self.owner.borrow().upgrade() {
                owner.present_toolbars();
                owner.pressure_calibration.measure(&owner);
                owner.brush_settings.measure(&owner);
                owner.bubbles.measure_cards(&owner);
            }
            let mut resolved = self.layout.borrow().resolve([width as f32, height as f32]).with_panel_bridges();
            if let Some(owner) = self.owner.borrow().upgrade() { owner.command_bar.allocate(width, height, resolved.work_area, resolved.phone.is_some()); }
            if let Some(owner)=self.owner.borrow().upgrade() {
                if let Some(phone) = &resolved.phone {
                    owner.phone.allocate(&owner, phone);
                }
                owner.present_tab_presentations(&resolved);
            }
            if let Some((id, from, progress)) = self.transition.get()
                && let Some(group) = resolved.groups.iter_mut().find(|g| g.id == id)
            {
                group.interpolate_from(from, progress);
            }
            if let Some(owner) = self.owner.borrow().upgrade() {
                owner.constrain_group_bodies(&resolved);
            }
            let expansion = self
                .owner
                .borrow()
                .upgrade()
                .and_then(|w| w.customization.geometry(&w));
            let drawers = self
                .owner
                .borrow()
                .upgrade()
                .map(|w| {
                    w.drawers()
                        .into_iter()
                        .filter(|d| d.id != 0)
                        .filter_map(|d| d.allocate(&w).map(|p| (d.id, p)))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            for (slot, child) in self.children.borrow().iter() {
                if matches!(
                    slot,
                    Slot::Drawer(0) | Slot::DrawerConnection(0) | Slot::DrawerShadow(0) | Slot::CanvasBar | Slot::PressureCalibration | Slot::BrushSettings | Slot::ZenCapy
                ) {
                    continue; // Allocate parents before measuring child origins.
                }
                let bounds = match slot {
                    // Native surface, input and cursor share full-window coordinates.
                    Slot::Phone => resolved.phone.as_ref().map(|_| Bounds { x: 0., y: 0., width: width as f32, height: height as f32 }),
                    Slot::Bubbles if resolved.phone.is_some() => None,
                    Slot::Header | Slot::Status if resolved.phone.is_some() => None,
                    Slot::Canvas | Slot::Bubbles | Slot::CommandSearch => Some(Bounds {
                        x: 0.0,
                        y: 0.0,
                        width: width as f32,
                        height: height as f32,
                    }),
                    Slot::Header => Some(Bounds {
                        x: 0.0,
                        y: 0.0,
                        width: width as f32,
                        height: self
                            .owner
                            .borrow()
                            .upgrade()
                            .map_or(HEADER_HEIGHT, |w| w.header.height()),
                    }),
                    Slot::Status => {
                        // HDR/proof status remains operable when the optional
                        // zoom/rotation HUD is hidden. Measure native buttons.
                        let mut bounds = resolved.status;
                        let minimum_width = child.measure(gtk::Orientation::Horizontal, -1).0;
                        let height = child.measure(gtk::Orientation::Vertical, (bounds.width as i32).max(minimum_width)).1 as f32;
                        let extra = (height - bounds.height).max(0.);
                        bounds.y -= extra;
                        bounds.height += extra;
                        Some(bounds)
                    },
                    Slot::Drawer(id) | Slot::DrawerShadow(id) => {
                        drawers.iter().find(|(i, _)| i == id).map(|(_, d)| d.bounds)
                    }
                    Slot::DrawerConnection(id) => drawers
                        .iter()
                        .find(|(i, _)| i == id)
                        .and_then(|(_, d)| d.connection().map(|c| c.bounds)),
                    Slot::Column(id) => resolved
                        .collapsed
                        .iter()
                        .find(|c| c.id == *id)
                        .map(|c| c.bounds),
                    Slot::Group(id) => {
                        let expanded = expansion.filter(|e| e.group == *id);
                        child
                            .downcast_ref::<super::PanelColumns>()
                            .unwrap()
                            .imp()
                            .expansion
                            .set(expanded);
                        expanded.map(|e| e.bounds).or_else(|| {
                            resolved
                                .groups
                                .iter()
                                .find(|g| g.id == *id)
                                .map(|g| g.bounds)
                        })
                    }
                    Slot::Divider(id) => resolved
                        .dividers
                        .iter()
                        .find(|d| d.id == *id)
                        .map(|d| d.bounds),
                    Slot::FloatingResize(group, edge) => resolved
                        .groups
                        .iter()
                        .find(|g| g.id == *group && expansion.is_none_or(|e| e.group != *group))
                        .and_then(|g| g.resize_handles.iter().find(|h| h.edge == *edge))
                        .map(|h| h.bounds),
                    Slot::CanvasBar | Slot::PressureCalibration | Slot::BrushSettings | Slot::ZenCapy => unreachable!("allocated after its owner"),
                };
                child.set_child_visible(bounds.is_some());
                if let Some(b) = bounds {
                    allocate_at(child, b);
                }
            }
            if let Some(owner) = self.owner.borrow().upgrade() {
                owner.update_backdrop();
                owner.allocate_workspace_motion();
                owner.measure_drawer_tiles();
                let placement = owner.drawer.allocate(&owner);
                for (slot, child) in self.children.borrow().iter() {
                    let bounds = match slot {
                        Slot::Drawer(0) | Slot::DrawerShadow(0) => {
                            placement.as_ref().map(|p| p.bounds)
                        }
                        Slot::DrawerConnection(0) => placement
                            .as_ref()
                            .and_then(|p| p.connection().map(|c| c.bounds)),
                        Slot::CanvasBar => owner.canvas_bar.bounds(),
                        Slot::PressureCalibration => owner.pressure_calibration.bounds(),
                        Slot::BrushSettings => owner.brush_settings.bounds(),
                        Slot::ZenCapy => Some(resolved.phone.as_ref().map_or_else(|| owner.header.zen_button_bounds(), |p| p.capy_target)),
                        _ => continue,
                    };
                    child.set_child_visible(bounds.is_some());
                    if let Some(b) = bounds {
                        allocate_at(child, b);
                    }
                }
                owner.columns.present_connections(&owner, &resolved);
                owner.queue_panel_measurements();
                if owner.notice.root.is_visible() { owner.place_notice(); }
                owner.present_popovers();
                let scale = owner.area.scale_factor() as u32;
                let extent = [
                    owner.area.width().max(1) as u32 * scale,
                    owner.area.height().max(1) as u32 * scale,
                ];
                if owner
                    .gpu
                    .borrow()
                    .as_ref()
                    .is_some_and(|g| g.session.state().camera.viewport != extent)
                {
                    owner.wake();
                }
            }
        }
        fn snapshot(&self, target: &gtk::Snapshot) {
            #[cfg(test)]
            let _snapshot = crate::workspace::tests::snapshot_audit::SnapshotScope::enter();
            let composed = gtk::Snapshot::new();
            let snapshot = &composed;
            let owner = self.owner.borrow().upgrade();
            let mut nodes = Vec::new();
            let mut holes = Vec::new();
            let mut projections = Vec::new();
            for (order, (slot, child)) in self.children.borrow().iter().enumerate() {
                let native = gtk::Snapshot::new();
                if child.has_css_class("expanded-panel") && !child.has_css_class("gpu-panel-surface") {
                    native.push_shadow(&[gtk::gsk::Shadow::new(
                        gdk::RGBA::new(0., 0., 0., 0.4),
                        0.,
                        8.,
                        24.,
                    )]);
                }
                self.obj().snapshot_child(child, &native);
                if child.has_css_class("expanded-panel") && !child.has_css_class("gpu-panel-surface") {
                    native.pop();
                }
                let node = native.to_node().map(|node| match child.compute_bounds(&*self.obj()) {
                    Some(bounds) => crate::squircle::outline(node, &bounds),
                    None => node,
                });
                if let Some(owner) = &owner {
                    holes.extend(
                        owner
                            .navigator_overviews
                            .project_child(self.obj().upcast_ref(), child, order, node.as_ref(), &mut projections)
                            .into_iter()
                            .map(|hole| (order, hole)),
                    );
                }
                nodes.push((*slot, node));
            }
            let column_surfaces = owner.as_ref().map(|w| w.columns.snapshot(w, &nodes)).unwrap_or_default();
            let mut connectors = Vec::new();
            let mut chrome_changed = false;
            if let Some(owner) = &owner {
                owner.chrome_fading.set(nodes.iter().any(|(slot, node)| {
                    matches!(slot, Slot::Status | Slot::Group(_) | Slot::Column(_))
                        && node.as_ref().is_some_and(|node| {
                            let opacity = crate::glass::opacity(node);
                            opacity > 0. && opacity < 1.
                        })
                }));
                let palette=owner.palette.get();
                let style=palette.map(|p|(p.surround_linear,layer_render_wgpu::BackdropBlurStyle {
                    levels:p.glass.blur.levels,offset:p.glass.blur.offset,
                }));
                chrome_changed|=owner.chrome_style.replace(style)!=style;
                let panels_changed=*owner.panel_surfaces.borrow()!=column_surfaces;
                chrome_changed|=panels_changed;
                let mut regions = Vec::new();
                if let Some(glass) = palette.map(|p| p.glass).filter(|g| g.transparency.enabled()) {
                    let surfaces = glass.surfaces();
                    for (slot, node) in &nodes {
                        if let (false, Some(node)) = (matches!(slot, Slot::Canvas), node) {
                            crate::glass::collect(node, &surfaces, &mut regions);
                        }
                    }
                    for drawer in owner.drawers() { drawer.glass_connectors(&mut connectors); }
                    regions.extend_from_slice(&connectors);
                    regions.extend(column_surfaces.iter().map(|surface|layer_render_wgpu::BackdropRegion::rounded(
                        surface.bounds(),[0.;4],layer_render_wgpu::BackdropRegion::SQUIRCLE).with_strength(0.)));
                }
                if *owner.glass.borrow() != regions {
                    *owner.glass.borrow_mut() = regions;
                    chrome_changed = true;
                }
                if panels_changed { *owner.panel_surfaces.borrow_mut()=column_surfaces; }
                if owner.navigator_overviews.commit(projections) {
                    chrome_changed = true;
                }
            }
            for (order, (slot, node)) in nodes.iter().enumerate() {
                let Some(node) = node else {
                    continue;
                };
                if matches!(slot, Slot::CommandSearch) { continue; }
                if matches!(slot, Slot::Canvas | Slot::PressureCalibration | Slot::BrushSettings) {
                    snapshot.append_node(node);
                } else {
                    let bridge = matches!(slot, Slot::DrawerConnection(_));
                    crate::navigator::Overviews::append_clipped(
                        snapshot,
                        node,
                        holes
                            .iter()
                            .filter(|(above, _)| *above >= order)
                            .map(|(_, r)| *r)
                            .chain(connectors.iter().filter(|_| !bridge).map(|c| {
                                let [x, y, w, h] = c.bounds;
                                gtk::graphene::Rect::new(x, y, w, h)
                            })),
                    );
                }
            }
            if let Some(owner) = self.owner.borrow().upgrade()
                && let Some(hint) = owner.drop_hint.borrow().as_ref()
                && let Some(palette) = owner.palette.get()
            {
                let b = hint.bounds;
                let body = matches!(hint.target, DockTarget::Tab { .. })
                    && b.width > 3. && b.height > 3.;
                let rect = gtk::graphene::Rect::new(b.x, b.y, b.width, b.height);
                let [r,g,b]=palette.accent.0.map(|v|v as f32/255.);
                let metrics=layer_ui::PANEL_CONTROL_METRICS;
                let edge=gdk::RGBA::new(r,g,b,metrics.drop_hint_alpha);
                snapshot.append_color(
                    &gdk::RGBA::new(r,g,b,if body {metrics.drop_hint_body_alpha}else{metrics.drop_hint_alpha}),
                    &rect,
                );
                if body {
                    snapshot.append_border(
                        &gtk::gsk::RoundedRect::from_rect(rect, metrics.drop_hint_radius),
                        &[metrics.drop_hint_border; 4],
                        &[edge; 4],
                    );
                }
            }
            if let Some(owner) = &owner
                && let Some(drag) = owner.workspace_drag.borrow().as_ref()
                && let Some(tab) = &drag.tab
            {
                tab.snapshot(
                    snapshot,
                    self.obj()
                        .frame_clock()
                        .map_or(0, |clock| clock.frame_time()),
                    crate::squircle::device_scale(&*self.obj()) as f32,
                );
            }
            if let Some(owner) = &owner {
                let now = self
                    .obj()
                    .frame_clock()
                    .map_or(0, |clock| clock.frame_time());
                let scale = crate::squircle::device_scale(&*self.obj()) as f32;
                owner.documents.snapshot_drag(snapshot, now, scale);
                owner.header.snapshot_drag(snapshot, now, scale);
            }
            if let Some((node, point)) = self.drag_overlay.borrow().as_ref() {
                snapshot.push_clip(&gtk::graphene::Rect::new(
                    0., 0., self.obj().width() as f32, self.obj().height() as f32,
                ));
                snapshot.save();
                snapshot.translate(point);
                snapshot.append_node(node);
                snapshot.restore();
                snapshot.pop();
            }
            if let Some((_, Some(node))) = nodes.iter().find(|(slot, _)| *slot == Slot::CommandSearch) { snapshot.append_node(node); }
            let composed = composed.to_node();
            match &owner {
                Some(owner) => owner.present_chrome(target, composed, chrome_changed),
                None => if let Some(node) = composed { target.append_node(&node); },
            }
        }
    }
}

pub(crate) fn allocate_at(child: &gtk::Widget, b: Bounds) {
    let b=native_allocation(b);
    child.allocate(
        b.width as i32,
        b.height as i32,
        -1,
        Some(gtk::gsk::Transform::new().translate(&gtk::graphene::Point::new(b.x,b.y))),
    );
}

pub(crate) fn hovered(widget: &impl IsA<gtk::Widget>) -> bool {
    let widget = widget.as_ref();
    widget.state_flags().contains(gtk::StateFlags::PRELIGHT)
        && widget.ancestor(DockSurface::static_type()).and_downcast::<DockSurface>()
            .and_then(|surface| surface.imp().owner.borrow().upgrade())
            .and_then(|w| w.pointer_position.get()
                .and_then(|position| w.window.compute_point(widget, &position)))
            .is_some_and(|point| widget.contains(point.x() as f64, point.y() as f64))
}

fn pointer_leave_clears<T: PartialEq>(owner: Option<T>, leaving: Option<T>) -> bool {
    owner.zip(leaving).is_none_or(|(owner, leaving)| owner == leaving)
}

pub(crate) fn update_hover(widget: &impl IsA<gtk::Widget>) {
    let hovered = hovered(widget);
    if hovered { widget.add_css_class("hovered"); } else { widget.remove_css_class("hovered"); }
}

fn native_allocation(b: Bounds) -> Bounds {
    let (x,y)=(b.x.round(),b.y.round());
    Bounds {x,y,width:((b.x+b.width).round()-x).max(1.),height:((b.y+b.height).round()-y).max(1.)}
}

glib::wrapper! {
    pub struct PanelColumns(ObjectSubclass<allocation::PanelColumns>)
        @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}
impl PanelColumns {
    pub(crate) fn new(preview: &gtk::Box) -> Self {
        let this: Self = glib::Object::new();
        this.add_css_class("dock-panel");
        this.set_overflow(gtk::Overflow::Hidden);
        preview.set_parent(&this);
        preview.add_css_class("panel-preview");
        preview.set_overflow(gtk::Overflow::Hidden);
        *this.imp().preview.borrow_mut() = Some(preview.clone().upcast());
        // The same concave foot as the tabs, joining the two content surfaces
        // without rounding their shared seam into two separate bubbles.
        let join = gtk::DrawingArea::new();
        join.add_css_class("panel-column-join");
        join.set_can_target(false);
        join.set_visible(false);
        join.set_draw_func(|area, cr, width, height| {
            let color = area.color();
            cr.set_source_rgba(
                color.red().into(),
                color.green().into(),
                color.blue().into(),
                color.alpha().into(),
            );
            let left = area
                .parent()
                .is_some_and(|p| p.has_css_class("configuration-left"));
            let x = if left { width as f64 } else { 0.0 };
            let direction = if left { -1.0 } else { 1.0 };
            concave_foot(cr, x, height as f64, width as f64, direction);
            let _ = cr.fill();
        });
        join.set_parent(&this);
        *this.imp().join.borrow_mut() = Some(join);
        this
    }
    fn set_configuration(&self, widget: Option<&gtk::Widget>) {
        if let Some(old) = self.imp().configuration.take() {
            old.unparent();
        }
        if let Some(widget) = widget {
            widget.set_parent(self);
        }
        *self.imp().configuration.borrow_mut() = widget.cloned();
        self.queue_allocate();
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Slot {
    Phone,
    Canvas,
    Header,
    ZenCapy,
    Status,
    Group(u32),
    Divider(u32),
    FloatingResize(u32, ResizeEdge),
    Drawer(u32),
    DrawerShadow(u32),
    DrawerConnection(u32),
    Column(u32),
    CanvasBar,
    PressureCalibration,
    BrushSettings,
    CommandSearch,
    Bubbles,
}
glib::wrapper! {
    pub struct DockSurface(ObjectSubclass<allocation::DockSurface>)
        @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}
impl DockSurface {
    /// A retained, input-transparent drag image above docked and drawer content.
    fn set_drag_overlay(&self, overlay: Option<(gtk::gsk::RenderNode, gtk::graphene::Point)>) {
        *self.imp().drag_overlay.borrow_mut() = overlay;
        self.queue_draw();
    }

    #[cfg(test)]
    pub fn drag_overlay_position(&self) -> Option<gtk::graphene::Point> {
        self.imp().drag_overlay.borrow().as_ref().map(|(_, point)| *point)
    }

    fn raise_drawer(&self, id: u32) {
        let source = self.imp().owner.borrow().upgrade().and_then(|w| {
            w.drawers()
                .into_iter()
                .find(|d| d.id == id)
                .and_then(|d| d.source_container(&w))
        });
        let mut children = self.imp().children.borrow_mut();
        // Paint each shadow beneath its source container. A translucent active
        // tile then composites once on clean chrome, including nested drawers.
        if let Some(source) = source
            && let Some(index) = children
                .iter()
                .position(|(s, _)| *s == Slot::DrawerShadow(id))
            && children.get(index + 1).is_none_or(|(_, w)| *w != source)
        {
            let shadow = children.remove(index);
            if let Some(index) = children.iter().position(|(_, w)| *w == source) {
                shadow.1.insert_before(self, Some(&source));
                children.insert(index, shadow);
            } else {
                children.insert(index, shadow);
            }
        }
        if children
            .iter()
            .rev()
            .filter(|(slot,_)|!matches!(slot, Slot::PressureCalibration | Slot::BrushSettings | Slot::CommandSearch))
            .take(2)
            .map(|(slot, _)| *slot)
            .eq([Slot::DrawerConnection(id), Slot::Drawer(id)])
        {
            return;
        }
        for slot in [Slot::Drawer(id), Slot::DrawerConnection(id)] {
            if let Some(index) = children.iter().position(|(s, _)| *s == slot)
                && index + 1 != children.len()
            {
                let item = children.remove(index);
                item.1.insert_after(self, children.last().map(|(_, w)| w));
                children.push(item);
            }
        }
        drop(children);
        self.raise_canvas_overlays();
    }
    fn raise_group(&self, id: u32) {
        let mut children = self.imp().children.borrow_mut();
        let slots: Vec<_> = children
            .iter()
            .filter_map(|(slot, _)| {
                matches!(*slot, Slot::Group(group) | Slot::FloatingResize(group, _) if group == id)
                    .then_some(*slot)
            })
            .collect();
        for slot in slots {
            let index = children.iter().position(|(s, _)| *s == slot).unwrap();
            let item = children.remove(index);
            item.1.insert_after(self, children.last().map(|(_, w)| w));
            children.push(item);
        }
        drop(children);
        self.raise_canvas_overlays();
    }
    fn add(&self, slot: Slot, child: &impl IsA<gtk::Widget>) {
        child.set_parent(self);
        self.imp()
            .children
            .borrow_mut()
            .push((slot, child.clone().upcast()));
        self.raise_canvas_overlays();
    }
    fn raise_canvas_overlays(&self) {
        let mut children = self.imp().children.borrow_mut();
        for slot in [Slot::Bubbles, Slot::CanvasBar, Slot::ZenCapy] {
            let Some(index) = children.iter().position(|(s, _)| *s == slot) else { continue; };
            let overlay = children.remove(index);
            let drawer = children.iter().position(|(s, w)| {
                matches!(s, Slot::Drawer(_) | Slot::DrawerShadow(_) | Slot::DrawerConnection(_)) && w.is_child_visible()
            });
            match drawer {
                Some(i) => { overlay.1.insert_before(self, Some(&children[i].1)); children.insert(i, overlay); }
                None => { overlay.1.insert_after(self, children.last().map(|(_, w)| w)); children.push(overlay); }
            }
        }
        for slot in [Slot::PressureCalibration, Slot::BrushSettings, Slot::CommandSearch] {
            if let Some(index)=children.iter().position(|(s,_)|*s==slot) && index+1!=children.len() {
                let utility=children.remove(index);
                utility.1.insert_after(self,children.last().map(|(_,w)|w));children.push(utility);
            }
        }
    }
    fn remove_slots(&self, remove: impl Fn(Slot) -> bool) {
        if !self
            .imp()
            .children
            .borrow()
            .iter()
            .any(|(slot, _)| remove(*slot))
        {
            return;
        }
        let (retained, removed): (Vec<_>, Vec<_>) = self
            .imp()
            .children
            .take()
            .into_iter()
            .partition(|(slot, _)| !remove(*slot));
        *self.imp().children.borrow_mut() = retained;
        // Unparenting can synchronously deliver gesture/popover cancellation.
        // Never retain a mutable collection borrow across GTK callbacks.
        for (_, widget) in removed {
            widget.unparent();
        }
    }
    fn animate_size(&self, group: u32, from: Bounds) {
        if let Some(animation) = self.imp().animation.take() {
            animation.pause();
        }
        self.imp().transition.set(Some((group, from, 0.0)));
        let target = adw::CallbackAnimationTarget::new(glib::clone!(
            #[weak(rename_to = surface)]
            self,
            move |progress| {
                surface
                    .imp()
                    .transition
                    .set(Some((group, from, progress as f32)));
                surface.queue_allocate();
            }
        ));
        let animation = adw::TimedAnimation::new(self, 0.0, 1.0, PANEL_EXPANSION_MS, target);
        animation.set_easing(adw::Easing::EaseOutCubic);
        animation.connect_done(glib::clone!(
            #[weak(rename_to = surface)]
            self,
            move |_| {
                surface.imp().transition.set(None);
                surface.queue_allocate();
            }
        ));
        *self.imp().animation.borrow_mut() = Some(animation.clone());
        animation.play();
    }
}

#[derive(Clone, glib::Boxed)]
#[boxed_type(name = "LayerDockItem")]
struct NativeDockItem(DockItem);

#[derive(Clone, Copy, PartialEq)]
enum DragTarget {
    Header(HeaderDragSource),
    Dock(DockItem),
    Divider(u32),
    Resize(u32, ResizeEdge),
    Tear(BubbleGrab),
    Edge(u64, &'static str),
    DocumentTab(u64),
    Window,
}
impl DragTarget {
    fn action(
        self,
        phase: ContactPhase,
        position: [f32; 2],
        viewport: [f32; 2],
        tabs: std::sync::Arc<[TabHit]>,
    ) -> Option<UiAction> {
        Some(match self {
            Self::Header(_) | Self::Tear(_) | Self::Edge(..) | Self::DocumentTab(_) | Self::Window => return None,
            Self::Dock(item) => UiAction::DragWorkspace {
                item,
                phase,
                position,
                viewport,
                tabs,
            },
            Self::Divider(id) => UiAction::DragDivider {
                id,
                phase,
                position,
                viewport,
            },
            Self::Resize(group, edge) => UiAction::ResizeFloating {
                group,
                edge,
                phase,
                position,
                viewport,
            },
        })
    }
}

#[derive(Clone)]
struct NativeWorkspaceDrag {
    target: DragTarget,
    origin: [f32; 2],
    point: [f32; 2],
    started: bool,
    held: bool,
    context: bool,
    source: gtk::Widget,
    parent: Option<gtk::Widget>,
    wait_for_hold: bool,
    tear: Option<BubbleGrab>,
    pull: bool,
    tearing: bool,
    sequence: Option<gdk::EventSequence>,
    device: Option<gdk::Device>,
    press: Option<gdk::Event>,
    cursor: Option<(gtk::Widget, Option<gdk::Cursor>)>,
    tab: Option<NativeTabSlide>,
    tab_grab: Option<NativeTabSlide>,
}

struct GroupView {
    id: u32,
    root: PanelColumns,
    panels: Vec<Panel>,
    floating: bool,
    tabs_visible: bool,
    stack: gtk::Stack,
    tabs: Vec<(Panel, gtk::Button)>,
    tab_strip: crate::panel_tabs::PanelTabs,
}
pub(crate) fn native_accelerator(chord: &KeyChord) -> String {
    let name = match chord.key.as_str() {
        " " | "space" => "space",
        "arrowleft" => "Left",
        "arrowright" => "Right",
        "arrowup" => "Up",
        "arrowdown" => "Down",
        "enter" => "Return",
        "backspace" => "BackSpace",
        "delete" => "Delete",
        "insert" => "Insert",
        "home" => "Home",
        "end" => "End",
        "escape" => "Escape",
        "tab" => "Tab",
        "pageup" => "Page_Up",
        "pagedown" => "Page_Down",
        other => other,
    };
    let key = if name.chars().count() == 1 {
        // GDK returns a valid keyval for a Unicode scalar.
        unsafe {
            glib::translate::from_glib(gdk::unicode_to_keyval(name.chars().next().unwrap().into()))
        }
    } else {
        gdk::Key::from_name(name)
            .or_else(|| gdk::Key::from_name(name.to_uppercase()))
            .unwrap_or(gdk::Key::VoidSymbol)
    };
    let mut modifiers = gdk::ModifierType::empty();
    if chord.command {
        modifiers |= gdk::ModifierType::CONTROL_MASK;
    }
    if chord.alt {
        modifiers |= gdk::ModifierType::ALT_MASK;
    }
    if chord.shift {
        modifiers |= gdk::ModifierType::SHIFT_MASK;
    }
    gtk::accelerator_name(key, modifiers).into()
}

pub(crate) fn system_appearance() -> (Theme, Option<HexColor>) {
    let style = adw::StyleManager::default();
    let accent = style.accent_color_rgba();
    (
        if style.is_dark() { Theme::Dark } else { Theme::Light },
        style
            .is_system_supports_accent_colors()
            .then(|| HexColor([accent.red(), accent.green(), accent.blue()].map(|v| (v * 255.0).round() as u8))),
    )
}

#[derive(Default)]
struct ChromeWindowMotion {
    size: Cell<Option<[i32; 2]>>,
    changed: Cell<bool>,
}
impl ChromeWindowMotion {
    fn update(&self, size: [i32; 2]) -> bool {
        let changed = self.size.replace(Some(size)).is_some_and(|previous| previous != size);
        self.changed.replace(changed) && changed
    }
}

#[cfg(test)]
mod chrome_window_motion_tests {
    use super::ChromeWindowMotion;
    #[test]
    fn chrome_resizing_requires_two_consecutive_size_changes() {
        let motion = ChromeWindowMotion::default();
        assert!(!motion.update([800, 600]));
        assert!(!motion.update([801, 600]));
        assert!(motion.update([800, 600]));
        assert!(!motion.update([800, 600]));
        assert!(!motion.update([800, 601]));
        assert!(!motion.update([800, 601]));
    }

    #[test]
    fn chrome_maximize_and_fullscreen_are_discrete_until_resizing_continues() {
        let motion = ChromeWindowMotion::default();
        assert!(!motion.update([800, 600]));
        assert!(!motion.update([1600, 1000]));
        assert!(!motion.update([1600, 1000]));
        assert!(!motion.update([1920, 1080]));
        assert!(motion.update([1919, 1080]));
        assert!(!motion.update([1919, 1080]));
    }
}

pub struct Workspace {
    pub(crate) pages: crate::page_dialog::Pages,
    localization: RefCell<std::sync::Arc<layer_ui::Localizer>>,
    language_transition: RefCell<layer_ui::LanguageTransition>,
    localization_callbacks: RefCell<Vec<crate::LocalizationCallback>>,
    pub window: crate::window::Window,
    pub area: gtk::Picture,
    pub gpu: RefCell<Option<GpuCanvas>>,
    backdrop: RefCell<Option<crate::wayland::backdrop::Backdrop>>,
    pub(crate) proof: Rc<crate::proof_view::ProofView>,
    pub(crate) local_tone: Rc<crate::local_tone_view::LocalToneView>,
    pub(crate) proof_panel: Rc<crate::files::proof::ProofPanel>,
    pub(crate) screen: Rc<crate::screen_view::ScreenView>,
    pub(crate) recovery: RefCell<Rc<crate::recovery::Recovery>>,
    pub(crate) restart: crate::recovery::Restart,
    pub(crate) saved_fingerprint: RefCell<Option<(layer_ui::DocumentLocation,layer_ui::session_recovery::DestinationFingerprint)>>,
    pub(crate) documents: crate::documents::Documents,
    pub input: Rc<crate::input::Input>,
    pub(crate) tooltips: Rc<crate::tooltips::PenTooltips>,
    pub(crate) surface: DockSurface,
    palette_css: gtk::CssProvider,
    column_corner_css: gtk::CssProvider,
    column_corner_styles: RefCell<Vec<(String, [f32; 4])>>,
    palette: Cell<Option<ThemePalette>>,
    fill_gesture:crate::fill_gesture::Overlay,
    header: header::Header,
    zen_capy: gtk::Button,
    phone: phone::Phone,
    system_status: Rc<crate::system_status::SystemStatus>,
    popovers: RefCell<Vec<glib::WeakRef<gtk::Popover>>>,
    chrome_contacts: RefCell<std::collections::HashMap<ChromeContact, gdk::Event>>,
    pointer_position: Cell<Option<gtk::graphene::Point>>,
    pointer_device: RefCell<Option<gdk::Device>>,
    dragging: Cell<bool>,
    drag_targets: RefCell<Vec<(glib::WeakRef<gtk::Widget>, DragTarget)>>,
    workspace_drag: RefCell<Option<NativeWorkspaceDrag>>,
    edge_grabs: edge_grab::EdgeGrabs,
    publication: workspace_update::Publication,
    measuring_panels: Cell<bool>,
    panel_metric_context: RefCell<Option<layer_ui::PanelMetricContext>>,
    panel_measurement_report: RefCell<Option<layer_ui::PanelMeasurementBatch>>,
    drop_hint: RefCell<Option<DropHint>>,
    toolbar: TileStrip,
    panels: Vec<(Panel, gtk::Widget)>,
    groups: RefCell<Vec<GroupView>>,
    tool_set: crate::tool_panels::ToolSet,
    brush_sets: crate::tool_panels::ToolSet,
    sculpt_sets: crate::tool_panels::ToolSet,
    subtools: crate::tool_panels::ToolSet,
    size_buttons: RefCell<Vec<(f32, gtk::Button)>>,
    size_number: crate::number_control::NumberControl,
    opacity: crate::number_control::NumberControl,
    color: Rc<crate::color_editor::ColorButton>,
    pub(crate) color_editors: RefCell<Vec<Rc<crate::color_editor::Editor>>>,
    pub(crate) texture_dialog: RefCell<Option<Rc<crate::paper_picker::TextureDialog>>>,
    pub(crate) color_strip: crate::color_editor::Strip,
    tool_settings: crate::tool_panels::ToolSettings,
    pub(crate) canvas_bar: crate::canvas_bar::CanvasBar,
    pub(crate) bubbles: bubbles::Bubbles,
    pub(crate) pressure_calibration: Rc<crate::pressure_calibration::PressurePanel>,
    selection_refine: crate::preview_dialog::PreviewDialog,
    frequency_separation: crate::preview_dialog::PreviewDialog,
    pub(crate) canvas_size: Rc<crate::canvas_size::CanvasSizeDialog>,
    pub(crate) brush_settings: Rc<crate::brush_settings::BrushSettingsPanel>,
    pub(crate) image_size: Rc<crate::image_size::ImageSizeDialog>,
    color_panel: crate::tool_panels::ColorPanel,
    palette_panel: Rc<crate::color_library::PalettePanel>,
    navigator: crate::navigator::Navigator,
    navigator_overviews: Rc<crate::navigator::Overviews>,
    glass: RefCell<Vec<layer_render_wgpu::BackdropRegion>>,
    panel_surfaces: RefCell<Vec<layer_render_wgpu::PanelSurface>>,
    chrome_style: Cell<Option<([f32;4],layer_render_wgpu::BackdropBlurStyle)>>,
    chrome_window_motion: ChromeWindowMotion,
    chrome_hold: Cell<bool>,
    chrome_navigation_input: Cell<u64>,
    chrome_fading: Cell<bool>,
    chrome: crate::glass::Chrome,
    chrome_released: Cell<u64>,
    chrome_presented: Cell<bool>,
    pub(crate) layer_panel: crate::layers::LayerPanel,
    pub(crate) effects: Rc<crate::effects::EffectPanels>,
    pub(crate) view_info: Rc<crate::zoom_readout::ZoomReadout>,
    notice: Rc<crate::notice::NoticeBubble>,
    status: gtk::Label,
    pub(crate) launch: crate::launch::LaunchSplash,
    restart_canvas: gtk::Button,
    pub(crate) preferences: crate::preferences::Preferences,
    pub(crate) command_bar: crate::command_bar::CommandBar,
    pub(crate) workspaces: manager::NativeWorkspaces,
    pub(crate) servicing: Cell<bool>,
    pub(crate) histogram: Rc<crate::histogram::Inspector>,
    pub(crate) waveform: Rc<crate::histogram::Inspector>,
    pub(crate) open_document: RefCell<Option<crate::files::OpenDocument>>,
    pub(crate) new_drawing: RefCell<std::rc::Weak<crate::new_drawing::NewDrawing>>,
    pub(crate) image_drop: RefCell<Option<crate::files::drop::Incoming>>,
    pub(crate) image_drop_label: gtk::Label,
    initial_project: RefCell<Option<(layer_core::Document, Option<DocumentLocation>)>>,
    initial_settings: RefCell<Option<Settings>>,
    customization: customization::Customization,
    pub(crate) drawer: Rc<drawers::Drawer>,
    columns: columns::Columns,
    refreshing: Cell<bool>,
    frame_timer: RefCell<Option<crate::canvas::FrameTimer>>,
    frame_deadline: Cell<u64>,
    frame_wait: RefCell<Option<glib::SourceId>>,
    navigation_input: Cell<u64>,
}
impl Drop for Workspace {
    fn drop(&mut self) {
        self.notice.cancel_timeout();
        self.local_tone.suspend();
        self.gpu.get_mut().take();
        self.backdrop.get_mut().take();
        self.customization.dispose();
        // Retained drawer bodies can outlive the native surface. Retire their
        // surface-owned component popups before GTK finalizes that surface.
        for popover in self.popovers.get_mut().drain(..).filter_map(|p| p.upgrade()) {
            if popover.parent().as_ref() == Some(self.surface.upcast_ref()) { popover.unparent(); }
        }
        gtk::style_context_remove_provider_for_display(&self.area.display(), &self.palette_css);
        gtk::style_context_remove_provider_for_display(&self.area.display(), &self.column_corner_css);
    }
}

impl Workspace {
    pub(crate) fn palette_command(self: &Rc<Self>, command: layer_ui::PaletteCommand) {
        self.palette_panel.menu_command(command);
    }

    pub(crate) fn recovery(&self) -> Rc<crate::recovery::Recovery> { self.recovery.borrow().clone() }
    pub(crate) fn localization(&self) -> std::sync::Arc<layer_ui::Localizer> { self.localization.borrow().clone() }

    pub(crate) fn on_localization(&self, callback: impl Fn(&std::sync::Arc<layer_ui::Localizer>) -> bool + 'static) {
        if callback(&self.localization()) { self.localization_callbacks.borrow_mut().push(Box::new(callback)); }
    }

    fn request_language(self: &Rc<Self>) {
        let Some(preference) = self.gpu.borrow().as_ref().map(|g| g.session.state().settings.language) else { return; };
        let languages = glib::language_names_with_category("LC_MESSAGES");
        let tags = languages.iter().map(|tag| tag.as_str()).collect::<Vec<_>>();
        let Some(request) = self.language_transition.borrow_mut().request(preference, &tags) else { return; };
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || { let _ = sender.send(layer_ui::Localizer::shared(request.language)); });
        let mut prepared = false;
        glib::timeout_add_local(std::time::Duration::from_millis(10), glib::clone!(#[weak(rename_to=this)] self, #[upgrade_or] glib::ControlFlow::Break, move || {
            if !prepared {
                match receiver.try_recv() {
                    Ok(localization) => {
                        if !this.language_transition.borrow_mut().prepared(request, localization) { return glib::ControlFlow::Break; }
                        prepared = true;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
                }
            }
            let busy = crate::input::localization_input_busy(&this.window)
                || this.command_bar.composition_busy()
                || this.gpu.borrow().as_ref().is_some_and(|g| g.session.localization_input_busy() || g.session.holding_input());
            let localization = this.language_transition.borrow_mut().publish(busy);
            if let Some(localization) = localization {
                this.adopt_language(localization);
                glib::ControlFlow::Break
            } else if this.language_transition.borrow().pending() { glib::ControlFlow::Continue }
            else { glib::ControlFlow::Break }
        }));
    }

    fn adopt_language(self: &Rc<Self>, localization: std::sync::Arc<layer_ui::Localizer>) {
        if let Some(g) = self.gpu.borrow_mut().as_mut() { g.session.set_localization(localization.clone()); }
        *self.localization.borrow_mut() = localization.clone();
        self.proof.sync(self);
        self.layer_panel.set_localization(localization.clone());
        self.color_panel.set_localization(localization.clone());
        self.command_bar.set_localization(localization.clone());
        self.tool_settings.set_localization(localization.clone());
        self.view_info.set_localization(localization.clone());
        self.size_number.set_caption(&localization.text(layer_ui::MessageId::WORKSPACE_CONTROL_BRUSH_SIZE), "", localization.clone());
        self.opacity.set_caption(&localization.text(layer_ui::MessageId::TOOL_SETTING_OPACITY), "", localization.clone());
        for window in crate::text_language::owned_windows(&self.window) {
            crate::text_language::visit(window.upcast_ref(), &mut |widget| {
                if let Some(control) = widget.downcast_ref::<crate::number_control::NumberControl>() { control.update_localization(localization.clone()); }
            });
        }
        self.workspaces.set_localization(self, localization.clone());
        self.documents.set_localization(&localization);
        let mut callbacks = self.localization_callbacks.take();
        callbacks.retain(|callback| callback(&localization));
        callbacks.append(&mut self.localization_callbacks.borrow_mut());
        self.localization_callbacks.replace(callbacks);
        self.reset_workspace_publication();
        self.refresh(regions::ALL);
        crate::text_language::update(&self.window, &localization);
        self.wake();
    }

    pub(crate) fn refresh_document_view(self: &Rc<Self>) { self.refresh(regions::ALL); }
    pub(crate) fn document_canvas_error(self: &Rc<Self>, error: &str) {
        self.gpu_error(error);
        self.status.set_text(&layer_ui::bootstrap_view(&self.localization()).canvas_init_failed); self.status.set_visible(true);
        self.restart_canvas.set_visible(true);
    }
    #[cfg(test)]
    pub fn new(app: &adw::Application) -> Rc<Self> {
        Self::new_localized(app, layer_ui::Localizer::shared(layer_ui::UiLanguage::English))
    }
    pub(crate) fn new_localized(
        app: &adw::Application,
        localization: std::sync::Arc<layer_ui::Localizer>,
    ) -> Rc<Self> {
        Self::with_project_localized(app, None, localization)
    }
    #[cfg(test)]
    pub(crate) fn with_project(
        app: &adw::Application,
        project: Option<(layer_core::Document, Option<DocumentLocation>)>,
    ) -> Rc<Self> {
        Self::with_project_localized(app, project, layer_ui::Localizer::shared(layer_ui::UiLanguage::English))
    }
    pub(crate) fn with_project_localized(
        app: &adw::Application,
        project: Option<(layer_core::Document, Option<DocumentLocation>)>,
        localization: std::sync::Arc<layer_ui::Localizer>,
    ) -> Rc<Self> {
        static ICONS: std::sync::Once = std::sync::Once::new();
        ICONS.call_once(|| {
            crate::icons::register();
            gtk::IconTheme::for_display(&gdk::Display::default().unwrap())
                .add_resource_path("/dev/layer/icons");
        });
        let window = glib::Object::builder::<crate::window::Window>()
            .property("application", app)
            .property("title", localization.language().app_name())
            .property("default-width", 1200)
            .property("default-height", 900)
            .property("width-request", 280)
            .property("height-request", 280)
            .build();
        if let Some(size) = unsafe { app.data::<(i32, i32)>("capy-window-size") } {
            let (width, height) = unsafe { *size.as_ref() };
            window.set_default_size(width, height);
        }
        window.set_icon_name(Some("art.capycanvas.CapyCanvas"));
        static NEXT_WINDOW: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        window.add_css_class("capy-workspace");
        window.set_widget_name(&format!(
            "capy-{}",
            NEXT_WINDOW.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let palette_css = gtk::CssProvider::new();
        let column_corner_css = gtk::CssProvider::new();
        gtk::style_context_add_provider_for_display(
            &gtk::prelude::WidgetExt::display(&window),
            &column_corner_css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
        );
        gtk::style_context_add_provider_for_display(
            &gtk::prelude::WidgetExt::display(&window),
            &palette_css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
        );
        if !adw::StyleManager::default().is_dark() {
            window.add_css_class("light-theme");
        }
        let area = gtk::Picture::builder()
            .can_shrink(true)
            .content_fit(gtk::ContentFit::Fill)
            .hexpand(true)
            .vexpand(true)
            .focusable(true)
            .build();
        area.set_widget_name("drawing-canvas");
        area.set_cursor_from_name(Some("none"));
        let surface: DockSurface = glib::Object::new();
        surface.set_hexpand(true);
        surface.set_vexpand(true);
        // Dragged panels retain their size and may extend beyond any edge.
        // Clip at the application surface even in a decorated, windowed app.
        surface.set_overflow(gtk::Overflow::Hidden);
        surface.set_opacity(0.0);
        let header = header::Header::new();
        let phone = phone::Phone::new();
        let system_status = crate::system_status::SystemStatus::new();
        let view_info = crate::zoom_readout::ZoomReadout::new(localization.clone());
        let status_bar = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let proof = crate::proof_view::ProofView::new();
        let local_tone=crate::local_tone_view::LocalToneView::new();
        let proof_panel = crate::files::proof::ProofPanel::new();
        let histogram = crate::histogram::Inspector::new();
        let waveform = crate::histogram::Inspector::waveform();
        for panel in [&histogram, &waveform] { margins(&panel.root, PANEL_CONTENT_INSET as i32); }
        status_bar.append(&proof.label);
        status_bar.append(&local_tone.label);
        let screen = crate::screen_view::ScreenView::new();
        status_bar.append(&screen.button);
        status_bar.add_css_class("workspace-status");
        view_info.root.set_hexpand(true);
        view_info.root.set_halign(gtk::Align::End);
        view_info.root.set_valign(gtk::Align::End);
        status_bar.append(&view_info.root);
        surface.add(Slot::Canvas, &area);
        surface.add(Slot::Header, &header.root);
        surface.add(Slot::Phone, &phone.root);
        surface.add(Slot::Status, &status_bar);
        let canvas_bar = crate::canvas_bar::CanvasBar::new();
        surface.add(Slot::CanvasBar, &canvas_bar.root);
        let bubbles = bubbles::Bubbles::new();
        surface.add(Slot::Bubbles, &bubbles.layer);
        let pressure_calibration = crate::pressure_calibration::PressurePanel::new();
        surface.add(Slot::PressureCalibration, &pressure_calibration.root);
        let brush_settings = Rc::new(crate::brush_settings::BrushSettingsPanel::new());
        surface.add(Slot::BrushSettings, &brush_settings.root);
        let toolbar = TileStrip::new();
        toolbar.add_css_class("toolbar-controls");
        let brushes = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let tool_set = crate::tool_panels::ToolSet::new();
        let brush_sets = crate::tool_panels::ToolSet::for_panel(Panel::BrushSets);
        let sculpt_sets = crate::tool_panels::ToolSet::for_panel(Panel::SculptSets);
        let subtools = crate::tool_panels::ToolSet::for_panel(Panel::Tools);
        margins(&brush_sets.root, layer_ui::PANEL_CONTENT_INSET as i32);
        margins(&sculpt_sets.root, layer_ui::PANEL_CONTENT_INSET as i32);
        margins(&subtools.root, layer_ui::PANEL_CONTENT_INSET as i32);
        let tool_settings = crate::tool_panels::ToolSettings::new();
        let color_panel = crate::tool_panels::ColorPanel::new();
        let palette_panel = crate::color_library::PalettePanel::new();
        let navigator_overviews = Rc::new(crate::navigator::Overviews::default());
        let navigator = crate::navigator::Navigator::new(&navigator_overviews);
        let sizes = gtk::Box::new(gtk::Orientation::Vertical, 12);
        let layer_panel = crate::layers::LayerPanel::new(localization.clone());
        let effects = Rc::new(crate::effects::EffectPanels::new());
        let size_number = crate::number_control::NumberControl::panel(
            NumericControl::brush_size(),
            &localization.text(layer_ui::MessageId::WORKSPACE_CONTROL_BRUSH_SIZE),
         localization.clone());
        size_number.set_widget_name("brush-size");
        let opacity =
            crate::number_control::NumberControl::panel(NumericControl::percent(), &localization.text(layer_ui::MessageId::TOOL_SETTING_OPACITY), localization.clone());
        opacity.set_width_request(100);
        let color = crate::color_editor::ColorButton::new();
        let status = gtk::Label::new(None);
        status.set_visible(false);
        status.add_css_class("error");
        status.add_css_class("workspace-notice");
        status.set_wrap(true);
        let restart_canvas = gtk::Button::with_label(&layer_ui::bootstrap_view(&localization).restart_canvas);
        restart_canvas.set_widget_name("restart-canvas");
        restart_canvas.set_halign(gtk::Align::Center);
        restart_canvas.set_visible(false);
        let content = gtk::Overlay::new();
        let launch = crate::launch::LaunchSplash::new(&localization, crate::launch_capy(app));
        let workspaces = manager::NativeWorkspaces::new();
        workspaces.root.add_css_class("workspace-notice");
        content.set_child(Some(&surface));
        let fill_gesture=crate::fill_gesture::Overlay::new();content.add_overlay(&fill_gesture);
        let zen_capy = gtk::Button::builder()
            .visible(false)
            .build();
        zen_capy.set_widget_name("zen-capy");
        zen_capy.add_css_class("flat");
        zen_capy.add_css_class("zen-capy");
        let capy_icon = crate::icons::image("layer-zen-looking-up-symbolic");
        zen_capy.set_child(Some(&capy_icon));
        let capy_hit = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        capy_hit.append(&zen_capy);
        zen_capy.bind_property("visible", &capy_hit, "visible").sync_create().build();
        surface.add(Slot::ZenCapy, &capy_hit);
        // Notices must not resize the full-window canvas, change its viewport,
        // or recreate the GPU swapchain while opening/saving a workspace.
        let notices = gtk::Box::new(gtk::Orientation::Vertical, 0);
        notices.set_valign(gtk::Align::End);
        notices.append(&status);
        notices.append(&restart_canvas);
        notices.append(&workspaces.root);
        content.add_overlay(&notices);
        let notice = crate::notice::NoticeBubble::new();
        content.add_overlay(&notice.root);
        content.connect_get_child_position(glib::clone!(#[weak(rename_to = root)] notice.root, #[strong] notice, #[upgrade_or] None, move |_, child| {
            (child == root.upcast_ref::<gtk::Widget>()).then(|| notice.allocation())
        }));
        let image_drop_label = gtk::Label::new(None);
        image_drop_label.set_halign(gtk::Align::Center);
        image_drop_label.set_valign(gtk::Align::Center);
        image_drop_label.add_css_class("card");
        image_drop_label.set_can_target(false);
        image_drop_label.set_visible(false);
        content.add_overlay(&image_drop_label);
        let color_strip = crate::color_editor::Strip::new();
        content.add_overlay(&color_strip.root);
        let pages = crate::page_dialog::Pages::new();
        content.add_overlay(&pages.root);
        content.add_overlay(&launch.root);
        window.set_content(Some(&crate::squircle::Squircles::new(&content)));
        let this = Rc::new(Self {
            pages,
            localization: RefCell::new(localization.clone()),
            language_transition: RefCell::new(layer_ui::LanguageTransition::new(localization.clone())),
            localization_callbacks: RefCell::new(Vec::new()),
            window,
            area,
            gpu: RefCell::new(None),
            backdrop: RefCell::new(None),
            image_drop: RefCell::new(None),
            image_drop_label,
            proof,
            local_tone,
            screen,
            recovery: RefCell::new(Rc::new(crate::recovery::Recovery::default())),
            restart: Default::default(),
            saved_fingerprint: Default::default(),
            documents: crate::documents::Documents::new_localized(&localization),
            surface,
            palette_css,
            column_corner_css,
            column_corner_styles: RefCell::default(),
            palette: Cell::new(None),
            fill_gesture,
            header,
            zen_capy,
            phone,
            system_status,
            popovers: RefCell::new(Vec::new()),
            chrome_contacts: RefCell::default(),
            pointer_position: Cell::new(None),
            pointer_device: RefCell::new(None),
            dragging: Cell::new(false),
            drag_targets: RefCell::new(Vec::new()),
            workspace_drag: RefCell::new(None),
            edge_grabs: Default::default(),
            publication: workspace_update::Publication::default(),
            drop_hint: RefCell::new(None),
            measuring_panels: Cell::new(false),
            panel_metric_context: RefCell::new(None),
            panel_measurement_report: RefCell::new(None),
            toolbar: toolbar.clone(),
            groups: RefCell::new(Vec::new()),
            panels: vec![
                (Panel::Toolbar, toolbar.clone().upcast()),
                (Panel::Brushes, scroll(&brushes)),
                (Panel::BrushSets, scroll(&brush_sets.root)),
                (Panel::SculptSets, scroll(&sculpt_sets.root)),
                (Panel::Tools, scroll(&subtools.root)),
                (Panel::ToolSettings, scroll(&tool_settings.root)),
                (Panel::Color, scroll(&color_panel.root)),
                (Panel::Palettes, scroll(&palette_panel.root)),
                (Panel::Sizes, scroll(&sizes)),
                (Panel::Layers, layer_panel.root.clone().upcast()),
                (Panel::Adjustments, effects.adjustments.clone().upcast()),
                (Panel::FilterTypes, effects.filter_types.clone().upcast()),
                (Panel::Properties, scroll(&effects.properties)),
                (Panel::Stats, scroll(&effects.stats)),
                (Panel::Navigator, navigator.root.clone().upcast()),
                (Panel::Proof, proof_panel.root.clone().upcast()),
                (Panel::Histogram, scroll(&histogram.root)),
                (Panel::Waveform, scroll(&waveform.root)),
            ],
            tool_set,
            brush_sets,
            sculpt_sets,
            subtools,
            size_buttons: RefCell::new(Vec::new()),
            size_number,
            opacity,
            color,
            color_editors: RefCell::default(),
            texture_dialog: RefCell::default(),
            color_strip,
            tool_settings,
            pressure_calibration,
            canvas_bar,
            bubbles,
            selection_refine: crate::preview_dialog::PreviewDialog::new("selection-refine-dialog", "selection-refine-value", |radius| {
                UiAction::Selection { action: layer_ui::SelectionAction::ResizeRadius { radius: radius as f32 } }
            }),
            frequency_separation: crate::preview_dialog::PreviewDialog::new(
                "frequency-separation-dialog",
                "frequency-separation-radius",
                |radius| UiAction::FrequencySeparation { action: layer_ui::FrequencySeparationAction::Radius { radius: radius as f32 } },
            ),
            canvas_size: Rc::new(crate::canvas_size::CanvasSizeDialog::new()),
            brush_settings,
            image_size: Rc::new(crate::image_size::ImageSizeDialog::new()),
            color_panel,
            palette_panel,
            proof_panel,
            navigator,
            navigator_overviews,
            glass: RefCell::new(Vec::new()),
            panel_surfaces: RefCell::new(Vec::new()),
            chrome_style: Cell::new(None),
            chrome_window_motion: Default::default(),
            chrome_hold: Cell::new(true),
            chrome_navigation_input: Cell::new(0),
            chrome_fading: Cell::new(false),
            chrome: Default::default(),
            chrome_released: Cell::new(0),
            chrome_presented: Cell::new(false),
            layer_panel,
            effects,
            view_info,
            notice,
            status,
            launch,
            restart_canvas,
            preferences: crate::preferences::Preferences::new(),
            command_bar: crate::command_bar::CommandBar::new(),
            workspaces,
            servicing: Cell::new(false),
            histogram, waveform,
            open_document: RefCell::new(None),
            new_drawing: RefCell::default(),
            initial_project: RefCell::new(project),
            initial_settings: RefCell::new(None),
            customization: customization::Customization::new(),
            drawer: drawers::Drawer::new(0),
            columns: columns::Columns::default(),
            refreshing: Cell::new(false),
            frame_timer: RefCell::new(None),
            frame_deadline: Cell::new(0),
            frame_wait: RefCell::new(None),
            navigation_input: Cell::new(0),
            input: Rc::default(),
            tooltips: Rc::default(),
        });
        this.screen.bind(&this);
        this.pages.bind(&this);
        content.connect_get_child_position(glib::clone!(#[weak] this, #[weak] notices, #[upgrade_or] None, move |_, child| {
            if child == notices.upcast_ref::<gtk::Widget>() {
                let resolved = this.resolved();
                if resolved.phone.is_some() {
                    let notice = resolved.notice;
                    let start = this.workspaces.root.margin_start();
                    let end = this.workspaces.root.margin_end();
                    let width = notice.max_width.round() as i32 + start + end;
                    let height = child.measure(gtk::Orientation::Vertical, width).1;
                    return Some(gtk::gdk::Rectangle::new((notice.x - notice.max_width * 0.5).round() as i32 - start,
                        notice.y.round() as i32 - height, width, height));
                }
            }
            (child == this.pages.root.upcast_ref::<gtk::Widget>()).then(|| this.pages.allocation(&this))
        }));
        let (theme, accent) = system_appearance();
        this.apply_palette(Settings::default().palette(theme, Platform::Gtk, accent));
        *this.surface.imp().owner.borrow_mut() = Rc::downgrade(&this);
        this.build_controls(&brushes, &sizes);
        this.canvas_bar.bind(&this);
        this.view_info.bind(&this);
        this.selection_refine.bind(&this, |apply| UiAction::Selection {
            action: if apply { layer_ui::SelectionAction::ApplyResize } else { layer_ui::SelectionAction::CancelResize },
        });
        this.frequency_separation.bind(&this, |apply| UiAction::FrequencySeparation {
            action: if apply { layer_ui::FrequencySeparationAction::Apply } else { layer_ui::FrequencySeparationAction::Cancel },
        });
        this.canvas_size.bind(&this);
        this.brush_settings.bind(&this);
        this.image_size.bind(&this);
        this.color_panel.bind(&this);
        this.palette_panel.bind(&this);
        this.color_strip.bind(&this);
        this.navigator.bind(&this);
        this.customization.bind(&this);
        this.preferences.bind(&this);
        this.surface.add(Slot::CommandSearch, &this.command_bar.root);
        this.command_bar.bind(&this);
        this.command_bar.root.connect_visible_notify(glib::clone!(#[weak] this, move |_| this.update_zen()));
        this.workspaces.bind(&this);
        this.zen_capy.connect_clicked(glib::clone!(
            #[weak]
            this,
            move |_| {
                let action = this.gpu.borrow().as_ref().map(|g| g.session.capy_action());
                if let Some(action) = action { this.dispatch(action); }
            }
        ));
        this.phone.bind(&this);
        this.install_context(&this.zen_capy, ContextTarget::ZenMode);
        this.install_chrome();
        this.tooltips.install(&this.window);
        crate::input::install(&this);
        crate::display_color::bind_monitor_updates(&this);
        this.install_gpu();
        this.restart_canvas.connect_clicked(glib::clone!(
            #[weak]
            this,
            move |_| this.restart_gpu()
        ));
        this.layer_panel.set_localization(localization.clone());
        this.color_panel.set_localization(localization.clone());
        this.command_bar.set_localization(localization.clone());
        this.tool_settings.set_localization(localization.clone());
        crate::text_language::update(&this.window, &localization);
        this.documents.bind(&this);
        this.install_document_close();
        crate::recovery::install(&this);
        this.reconcile_layout(&DockLayout::default());
        this.install_drop_target();
        this.install_pointer_motion();
        this
    }

    fn build_controls(self: &Rc<Self>, brushes: &gtk::Box, sizes: &gtk::Box) {
        self.customization.track(
            Panel::Navigator,
            PanelControl::Navigator,
            &self.navigator.root,
        );
        margins(brushes, layer_ui::PANEL_CONTENT_INSET as i32);
        let brush_list = &self.tool_set.root;
        brushes.append(brush_list);
        self.customization
            .track(Panel::Brushes, PanelControl::Brushes, brush_list);
        self.customization.track(Panel::FilterTypes, PanelControl::FilterTypes, &self.effects.filter_types);
        self.customization.track(Panel::BrushSets, PanelControl::BrushSets, &self.brush_sets.root);
        self.customization.track(Panel::SculptSets, PanelControl::SculptSets, &self.sculpt_sets.root);
        self.customization.track(Panel::Tools, PanelControl::Tools, &self.subtools.root);
        self.customization.track(
            Panel::ToolSettings,
            PanelControl::ToolSettings,
            &self.tool_settings.root,
        );
        self.customization.track(
            Panel::Color,
            PanelControl::ColorWheel,
            &self.color_panel.root,
        );
        self.append_panel_fields(Panel::Brushes, brushes);
        margins(sizes, 8);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        self.size_number.set_hexpand(true);
        row.append(&self.size_number);
        sizes.append(&row);
        self.customization
            .track(Panel::Sizes, PanelControl::BrushSize, &row);
        let (grid, buttons) = crate::tool_panels::size_grid(self);
        *self.size_buttons.borrow_mut() = buttons;
        sizes.append(&grid);
        self.customization
            .track(Panel::Sizes, PanelControl::SizePresets, &grid);
        self.append_panel_fields(Panel::Sizes, sizes);
        self.layer_panel.bind(self);
        self.customization.track(
            Panel::Adjustments,
            PanelControl::Adjustments,
            &self.effects.adjustments,
        );
        self.customization.track(
            Panel::Properties,
            PanelControl::Properties,
            &self.effects.properties,
        );
        self.customization
            .track(Panel::Stats, PanelControl::Stats, &self.effects.stats);
        self.customization.track(Panel::Histogram, PanelControl::Histogram, &self.histogram.root);
        self.customization.track(Panel::Waveform, PanelControl::Waveform, &self.waveform.root);
        self.customization.track(
            Panel::Layers,
            PanelControl::LayerActions,
            &self.layer_panel.footer,
        );
        self.customization
            .track(Panel::Layers, PanelControl::Layers, &self.layer_panel.list);
        self.customization.track(
            Panel::Layers,
            PanelControl::LayerOpacity,
            &self.layer_panel.header,
        );
        self.size_number.connect_value_changed(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |v| this.dispatch(UiAction::SetBrushSize {
                value: v.value() as f32
            })
        ));
        for (input, id) in [(&self.size_number, "size"), (&self.opacity, "opacity")] {
            input.connect_reset_requested(glib::clone!(#[weak(rename_to=this)] self, move || {
                this.dispatch(UiAction::ResetToolSetting { id: id.into() });
            }));
        }
        self.opacity.connect_value_changed(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |v| this.dispatch(UiAction::SetBrushOpacity {
                value: v.value() as f32
            })
        ));
        self.color.bind(self, |workspace, color| workspace.dispatch(UiAction::Color {
            action: layer_ui::ColorAction::Definition { color },
        }));
        let keyboard_focus = crate::input::keyboard_focus(self.window.upcast_ref());
        let keys = gtk::EventControllerKey::new();
        keys.set_name(Some("workspace-shortcuts"));
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[strong]
            keyboard_focus,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |controller, key, keycode, modifiers| {
                keyboard_focus.key_pressed(controller);
                this.update_zen();
                if this.preferences.recording() {
                    this.interact(crate::input::key_input(key, keycode, true, modifiers, false, None));
                    return glib::Propagation::Stop;
                }
                // Native sheets own their keys. The main Preferences dialog
                // retains the shared type-to-search behavior; its focused text
                // inputs and nested sheets still own ordinary typing.
                if this.visible_dialog().is_some_and(|d| d != this.preferences.dialog)
                    || this.header.is_editing()
                {
                    return glib::Propagation::Proceed;
                }
                if this.command_bar.owns_input() { return glib::Propagation::Proceed; }
                if this.documents.key(&this, key, modifiers) { return glib::Propagation::Stop; }
                if gtk::prelude::GtkWindowExt::focus(&this.window)
                    .is_some_and(|focus| crate::number_control::NumberControl::owns_native_key(&focus, key)
                        || crate::color_library::owns_native_key(&focus, key) || crate::effects::owns_native_key(&focus, key, modifiers))
                {
                    return glib::Propagation::Proceed;
                }
                if gtk::prelude::GtkWindowExt::focus(&this.window).is_some_and(|w| {
                        w.is::<gtk::Button>() || w.is::<gtk::Switch>() || w.is::<gtk::CheckButton>()
                            || w.is::<gtk::ListView>() || w.parent().is_some_and(|parent| parent.is::<gtk::ListView>())
                    })
                    && crate::input::control_takes_key(&crate::input::key_input(key, keycode, true, modifiers, false, None), keyboard_focus.focused())
                {
                    return glib::Propagation::Proceed;
                }
                let editing = crate::input::editing_focus(&this.window);
                if this
                    .interact(crate::input::key_input(key, keycode, true, modifiers, editing, None))
                    .handled
                {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        ));
        keys.connect_key_released(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_, key, keycode, modifiers| {
                if this.command_bar.owns_input() { return; }
                if this.visible_dialog().is_some_and(|d| d != this.preferences.dialog)
                    && !this.preferences.editing_shortcut()
                {
                    return;
                }
                // Release the shortcut that opened the editor, even though its
                // key presses now belong to native controls. Otherwise reopening
                // with the same shortcut is mistaken for an already-held key.
                this.interact(crate::input::key_input(key, keycode, false, modifiers, false, None));
            }
        ));
        self.window.add_controller(keys);
        self.window.add_controller(crate::input::pad_buttons(self));
        self.window.connect_visible_dialog_notify(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |window| {
                // A dialog takes the keyboard, so the canvas never sees the
                // release of a shortcut that opened it, such as a large copy's progress.
                if window.visible_dialog().is_some_and(|d| d != this.preferences.dialog) {
                    this.interact(UiInput::Blur);
                }
                this.refresh_launch();
            }
        ));
        self.pages.root.connect_visible_child_notify(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.refresh_launch()
        ));
    }

    pub fn action_button(self: &Rc<Self>, label: &str, action: UiAction) -> gtk::Button {
        let button = gtk::Button::with_label(label);
        self.bind_action_tooltip(&button, action.clone());
        button.connect_clicked(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.dispatch(action.clone())
        ));
        button
    }
    fn panel_tab_button(self: &Rc<Self>, label: &str, group: u32, panel: Panel) -> gtk::Button {
        let action = UiAction::SelectPanelTab { group, panel };
        let button = self.action_button(label, action.clone());
        let press = gtk::GestureClick::new();
        press.set_button(1);
        press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let deferred = Rc::new(Cell::new(false));
        press.connect_pressed(glib::clone!(#[weak(rename_to = w)] self, #[strong] action, #[strong] deferred, move |_, _, _, _| {
            deferred.set(w.edge_select_on_release());
            if !deferred.get() {
                w.dispatch(action.clone());
            }
        }));
        press.connect_released(glib::clone!(#[weak(rename_to = w)] self, move |_, _, _, _| {
            if deferred.replace(false) {
                w.dispatch(action.clone());
            }
        }));
        button.add_controller(press);
        button
    }
    pub fn bind_action_tooltip(self: &Rc<Self>, button: &gtk::Button, action: UiAction) {
        self.bind_dynamic_action_tooltip(button, move |_| Some(action.clone()));
    }
    pub fn bind_dynamic_action_tooltip(
        self: &Rc<Self>,
        button: &impl IsA<gtk::Button>,
        action: impl Fn(&layer_ui::UiState) -> Option<UiAction> + 'static,
    ) {
        let button = button.as_ref();
        let caption = button.label().unwrap_or_default();
        self.tooltips.bind(
            button,
            glib::clone!(
                #[weak(rename_to = this)]
                self,
                #[upgrade_or]
                None,
                move |widget| {
                    let button = widget.downcast_ref::<gtk::Button>()?;
                    let label = button
                        .tooltip_text()
                        .or_else(|| button.label())
                        .unwrap_or_else(|| caption.clone());
                    let gpu = this.gpu.borrow();
                    let g = gpu.as_ref()?;
                    let state = g.session.state();
                    let action = action(state)?;
                    Some(
                        state
                            .settings
                            .action_tooltip_localized(&label, &action, state.platform, g.session.localization()),
                    )
                }
            ),
        );
    }
    fn install_chrome(self: &Rc<Self>) {
        self.window.connect_local("outline-changed", false, glib::clone!(
            #[weak(rename_to = this)] self,
            #[upgrade_or] None,
            move |_| {
                if this.area.is_realized() {
                    this.update_backdrop();
                    let geometry = crate::wayland::geometry_of(&this.area);
                    if this.gpu.borrow().as_ref().is_some_and(|g| g.session.engine().backend().geometry != Some(geometry)) {
                        this.wake();
                    }
                }
                None
            }
        ));
        self.window.connect_fullscreened_notify(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |window| {
                this.fullscreen_changed(window.is_fullscreen());
            }
        ));
        // Leave the default manager following the system; apply explicit
        // overrides only to the display manager, so system changes stay observable.
        for property in ["dark", "accent-color-rgba", "system-supports-accent-colors"] {
            adw::StyleManager::default().connect_notify_local(
                Some(property),
                glib::clone!(
                    #[weak(rename_to = this)]
                    self,
                    move |_, _| {
                        let (theme, accent) = system_appearance();
                        this.dispatch(UiAction::SystemThemeChanged { theme, accent })
                    }
                ),
            );
        }
        let motion=gtk::Settings::for_display(&self.area.display());
        self.dispatch(UiAction::SystemMotionChanged {reduced:!motion.is_gtk_enable_animations()});
        motion.connect_gtk_enable_animations_notify(glib::clone!(#[weak(rename_to=this)] self,move |settings| {
            this.dispatch(UiAction::SystemMotionChanged {reduced:!settings.is_gtk_enable_animations()});
        }));
        self.header.bind(self);
        let hold = gtk::EventControllerLegacy::new();
        hold.set_propagation_phase(gtk::PropagationPhase::Capture);
        hold.connect_event(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |controller, event| {
                if this.command_bar.owns_input() {
                    return if this.command_bar.capture(&this, event, this.event_point(controller)) {
                        glib::Propagation::Stop
                    } else { glib::Propagation::Proceed };
                }
                if this.dismiss_held_context(event) {
                    return glib::Propagation::Stop;
                }
                let point = this.event_point(controller);
                let kind = event.event_type();
                let down = matches!(kind, gdk::EventType::ButtonPress | gdk::EventType::TouchBegin);
                let picked = down.then(|| point.and_then(|[x, y]| this.surface.pick(x as f64, y as f64, gtk::PickFlags::DEFAULT))).flatten();
                let touch = matches!(kind, gdk::EventType::TouchBegin | gdk::EventType::TouchUpdate | gdk::EventType::TouchEnd | gdk::EventType::TouchCancel);
                let key = (event.device(), touch.then(|| event.event_sequence()), event.downcast_ref::<gdk::ButtonEvent>().map_or(0, |e| e.button()));
                let was_held = !this.chrome_contacts.borrow().is_empty();
                if down && this.visible_dialog().is_none() && this.header.root.can_target() && picked.as_ref().is_some_and(|widget|
                    widget == &this.header.root || widget.is_ancestor(&this.header.root) || widget == &this.zen_capy || widget.is_ancestor(&this.zen_capy)) {
                    this.chrome_contacts.borrow_mut().insert(key.clone(), event.clone());
                } else if matches!(kind, gdk::EventType::ButtonRelease | gdk::EventType::TouchEnd) {
                    if let Some(owner) = this.chrome_contacts.borrow().get(&key).cloned() {
                        let key = key.clone();
                        glib::idle_add_local_once(glib::clone!(#[weak] this, move || {
                            if this.chrome_contacts.borrow().get(&key).is_some_and(|current| current.as_ptr() == owner.as_ptr()) {
                                this.chrome_contacts.borrow_mut().remove(&key);this.update_zen();
                            }
                        }));
                    }
                } else if kind == gdk::EventType::TouchCancel {
                    this.chrome_contacts.borrow_mut().remove(&key);
                } else if matches!(kind, gdk::EventType::MotionNotify | gdk::EventType::EnterNotify)
                    && !event.modifier_state().intersects(gdk::ModifierType::BUTTON1_MASK | gdk::ModifierType::BUTTON2_MASK
                        | gdk::ModifierType::BUTTON3_MASK | gdk::ModifierType::BUTTON4_MASK | gdk::ModifierType::BUTTON5_MASK) {
                    this.chrome_contacts.borrow_mut().retain(|(device, sequence, _), _| device != &key.0 || sequence.is_some());
                }
                if down && this.visible_dialog().is_none()
                    && let Some(position) = point
                    && picked.is_none_or(|widget| widget != this.area)
                    && this
                        .chrome_event(ChromeEvent::Contact {
                            position,
                            canvas: false,
                        })
                        .handled
                {
                    this.chrome_contacts.borrow_mut().remove(&key);
                    this.update_zen();
                    return glib::Propagation::Stop;
                }
                if was_held != !this.chrome_contacts.borrow().is_empty() {
                    this.update_zen();
                }
                glib::Propagation::Proceed
            }
        ));
        self.window.add_controller(hold);
    }

    fn install_pointer_motion(self: &Rc<Self>) {
        let motion = gtk::EventControllerMotion::new();
        motion.set_propagation_phase(gtk::PropagationPhase::Capture);
        motion.connect_enter(glib::clone!(#[weak(rename_to = this)] self, move |motion, x, y| {
            this.pointer_device.replace(motion.current_event_device());
            this.pointer_position.set(Some(gtk::graphene::Point::new(x as f32, y as f32)));
        }));
        motion.connect_motion(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |motion, x, y| {
                this.pointer_device.replace(motion.current_event_device());
                this.pointer_position.set(Some(gtk::graphene::Point::new(x as f32, y as f32)));
                this.chrome_event(ChromeEvent::Motion);
            }
        ));
        motion.connect_leave(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |motion| {
                let leaving = motion.current_event_device();
                if pointer_leave_clears(this.pointer_device.borrow().as_ref(), leaving.as_ref()) {
                    this.pointer_position.set(None);
                }
                this.chrome_event(ChromeEvent::Refresh);
            }
        ));
        self.window.add_controller(motion);
    }

    pub(crate) fn queue_header_allocate(&self) {
        self.header.root.queue_allocate();
    }

    fn chrome_menu(self: &Rc<Self>, id: ApplicationMenu) -> gtk::MenuButton {
        let label = id.localized_label(&self.localization());
        let menu = gtk::MenuButton::builder()
            .label(label.as_ref())
            .tooltip_text(label.as_ref())
            .build();
        menu.add_css_class("flat");
        menu.set_widget_name(&format!("application-menu-{id:?}"));
        menu.add_css_class("chrome-control");
        menu.set_direction(gtk::ArrowType::None);
        let root = gtk::gio::Menu::new();
        let popover = gtk::PopoverMenu::from_model(Some(&root));
        crate::menu_presentation::configure(&popover,layer_ui::MenuTarget::Button,None);
        if id == ApplicationMenu::Window {
            popover.set_widget_name("workspace-menu");
        }
        popover.connect_show(glib::clone!(
            #[weak(rename_to = w)]
            self,
            move |popup| {
                let model = w
                    .gpu
                    .borrow()
                    .as_ref()
                    .map(|g| g.session.application_menu(id));
                if let Some(model) = model {
                    w.populate_workspace_menu(popup, model);
                    if id == ApplicationMenu::Primary { w.phone.main_menu(&w, popup); }
                }
            }
        ));
        if id == ApplicationMenu::Primary {
            popover.connect_closed(glib::clone!(#[weak(rename_to = w)] self, move |_| w.phone.restore_loans()));
        }
        self.watch_popover(popover.upcast_ref());
        menu.set_popover(Some(&popover));
        self.on_localization(glib::clone!(#[weak] menu, #[upgrade_or] false, move |localization| {
            let label = id.localized_label(localization);
            if id != ApplicationMenu::Primary { menu.set_label(&label); }
            menu.set_tooltip_text(Some(&label));
            menu.update_property(&[gtk::accessible::Property::Label(&label)]);
            true
        }));
        menu
    }

    pub(crate) fn queue_surface_allocate(&self) {
        self.surface.queue_allocate();
    }

    pub(crate) fn populate_canvas_bar_menu(self: &Rc<Self>) {
        let Some((context, shown)) = self.canvas_bar.context_menu_request() else {
            return;
        };
        let menu = self
            .gpu
            .borrow()
            .as_ref()
            .and_then(|g| g.session.canvas_bar_menu(context, shown));
        if let Some(menu) = menu {
            self.canvas_bar.fill_menu(self, menu);
        }
    }

    pub(crate) fn populate_canvas_bar_choice(
        self: &Rc<Self>,
        popover: &gtk::PopoverMenu,
        context: layer_ui::CanvasBarContext,
        id: &str,
    ) {
        let menu = self
            .gpu
            .borrow()
            .as_ref()
            .and_then(|g| g.session.canvas_bar_choice_menu(context, id));
        if let Some(menu) = menu {
            self.populate_workspace_menu(popover, menu);
        }
    }

    pub(crate) fn watch_popover(self: &Rc<Self>, popover: &gtk::Popover) {
        self.popovers.borrow_mut().retain(|p| p.upgrade().is_some());
        self.popovers.borrow_mut().push(popover.downgrade());
        popover.connect_visible_notify(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.update_zen()
        ));
    }

    // Surface-owned popups, including retained toolbar editors, need the
    // allocation hook that GtkMenuButton normally supplies for its popover.
    pub(crate) fn present_popovers(&self) {
        let popovers: Vec<_> = self.popovers.borrow().iter().filter_map(|p| p.upgrade()).collect();
        for popover in popovers {
            if popover.is_visible() && popover.parent().as_ref() == Some(self.surface.upcast_ref()) {
                popover.present();
            }
        }
    }

    pub(crate) fn popup_at(
        self: &Rc<Self>,
        popover: &gtk::Popover,
        widget: &impl IsA<gtk::Widget>,
        point: [f32; 2],
        target: layer_ui::MenuTarget,
    ) {
        let Some(point) = widget.compute_point(
            &self.surface,
            &gtk::graphene::Point::new(point[0], point[1]),
        ) else {
            return;
        };
        if popover.parent().is_none() {
            popover.set_parent(&self.surface);
            self.watch_popover(popover);
        }
        crate::menu_presentation::configure(popover,target,Some(gtk::gdk::Rectangle::new(
            point.x() as i32,
            point.y() as i32,
            1,
            1,
        )));
        popover.popup();
        popover.present();
    }

    pub(crate) fn drag_overlay_at(
        &self,
        node: Option<&gtk::gsk::RenderNode>,
        widget: &impl IsA<gtk::Widget>,
        point: gtk::graphene::Point,
    ) {
        self.surface.set_drag_overlay(node.and_then(|node| {
            widget.compute_point(&self.surface, &point).map(|point| (node.clone(), point))
        }));
    }

    fn update_zen(&self) {
        self.chrome_event(ChromeEvent::Refresh);
    }

    fn chrome_event(&self, event: ChromeEvent) -> InputReply {
        let contact_tab = if let ChromeEvent::Contact { position, .. } = event {
            let picked = self.surface.pick(
                position[0] as f64,
                position[1] as f64,
                gtk::PickFlags::DEFAULT,
            );
            self.groups
                .borrow()
                .iter()
                .flat_map(|g| &g.tabs)
                .find_map(|(panel, tab)| {
                    let picked = picked.as_ref()?;
                    (picked == tab.upcast_ref::<gtk::Widget>() || picked.is_ancestor(tab))
                        .then_some(*panel)
                })
        } else {
            None
        };
        let facts = ChromeFacts {
            contact_tab,
            expanded_panel: self.customization.placement(),
            content_drawer: self.drawer.placement().map(|p| p.bounds),
            drawer_connection: self
                .drawer
                .placement()
                .and_then(|p| p.connection().map(|c| c.bounds)),
            held: !self.chrome_contacts.borrow().is_empty(),
            dragging: self.dragging.get(),
            popup_open: self.command_bar.owns_input() || self
                .popovers
                .borrow()
                .iter()
                .filter_map(|p| p.upgrade())
                .any(|p| p.is_visible() && !self.floats_with_bubbles(&p)),
        };
        let reply = self
            .gpu
            .borrow_mut()
            .as_mut()
            .and_then(|g| {
                g.session
                    .input(UiInput::Chrome {
                        event,
                        facts,
                        viewport: [
                            self.surface.width().max(1) as f32,
                            self.surface.height().max(1) as f32,
                        ],
                    })
                    .ok()
            })
            .unwrap_or_default();
        self.present_interaction(reply);
        if reply.change.regions != 0
            && let Some(owner) = self.surface.imp().owner.borrow().upgrade()
        {
            owner.changed(Ok(reply.change));
        }
        reply
    }

    pub(crate) fn visible_dialog(&self) -> Option<adw::Dialog> { self.window.visible_dialog().or_else(|| self.pages.visible()) }

    pub fn interact(self: &Rc<Self>, input: UiInput) -> InputReply {
        if let Some(dialog) = self.visible_dialog()
            && (matches!(input, UiInput::Pointer { phase: ContactPhase::Down | ContactPhase::Move, .. } | UiInput::ColorPickerHold { .. })
                || (dialog != self.preferences.dialog && !self.preferences.recording() && matches!(input, UiInput::Key { pressed: true, .. }))) {
            return InputReply { handled: true, ..Default::default() };
        }
        let navigation = matches!(input, UiInput::Pointer { phase: ContactPhase::Move, .. });
        if matches!(input, UiInput::Key { pressed: true, .. } | UiInput::Pointer { phase: ContactPhase::Down, .. }) { self.remember_command_focus(); }
        if matches!(input, UiInput::Pointer { phase: ContactPhase::Down, .. }) { self.notice.hide(); }
        let finishing = matches!(
            &input,
            UiInput::Blur
                | UiInput::Pointer {
                    phase: ContactPhase::Up | ContactPhase::Cancel,
                    ..
                }
        ) || matches!(&input,UiInput::Key {key,..} if key == "Escape" || key == "Enter");
        if !finishing && (self.documents.changing.get() || !self.workspaces.accepts_input(self)) {
            return InputReply {
                handled: true,
                ..Default::default()
            };
        }
        if matches!(&input, UiInput::Key { key, pressed: true, .. } if key == "Escape") {
            let drag = self.workspace_drag.borrow().clone();
            if let Some(drag) = drag {
                self.workspace_drag_input(ContactPhase::Cancel, drag.point, drag.sequence);
            }
        }
        if matches!(input, UiInput::Blur) {
            self.chrome_contacts.borrow_mut().clear();
            self.color_panel.set_resizing(false);
            if let Some(mut drag) = self.workspace_drag.take() {
                self.reset_drag_recognizers(&drag);
                if drag.context {
                    self.dismiss_context();
                }
                if matches!(
                    drag.target,
                    DragTarget::Dock(DockItem::Tile { .. }) | DragTarget::Header(_)
                ) {
                    self.dragging.set(false);
                }
                self.header.clear_drop();
                self.clear_tab_slide(&mut drag);
                self.header.cancel_drag(self);
                self.restore_drag_cursor(&drag);
            }
            self.documents.cancel_drag();
            self.clear_drop();
        }
        #[cfg(test)]
        let input_start = std::time::Instant::now();
        let result = self
            .gpu
            .borrow_mut()
            .as_mut()
            .map(|g| g.session.input(input));
        let reply = match result {
            Some(Ok(reply)) => {
                self.present_interaction(reply);
                if navigation { self.navigation_changed(Ok(reply.change)); }
                else { self.changed(Ok(reply.change)); }
                reply
            }
            Some(Err(error)) => {
                self.changed(Err(error));
                InputReply::default()
            }
            None => InputReply::default(),
        };
        #[cfg(test)]
        if let Some(gpu) = self.gpu.borrow().as_ref() {
            gpu.session
                .engine()
                .backend()
                .stats
                .lock()
                .unwrap()
                .input_handler_cpu
                .push(input_start.elapsed().as_secs_f64() * 1000.0);
        }
        reply
    }

    fn present_interaction(&self, reply: InputReply) {
        self.set_chrome_hidden(reply.chrome_hidden);
        let phone = self.gpu.borrow().as_ref().is_some_and(|g| g.session.phone_layout().is_some());
        self.zen_capy.set_visible(reply.keep_zen_button || phone || (!reply.chrome_hidden && self.header.capy_visible()));
        let cursor = Some(match reply.navigation_cursor {
            Some(layer_ui::NavigationMode::Pan) => "grab",
            Some(layer_ui::NavigationMode::Zoom) => "zoom-in",
            Some(layer_ui::NavigationMode::ZoomOut) => "zoom-out",
            Some(layer_ui::NavigationMode::Rotate) => "crosshair",
            None if self.fill_gesture.resize_cursor()=>"ew-resize",
            None => "none",
        });
        if self.area.cursor().and_then(|c| c.name()).as_deref() != cursor {
            self.area.set_cursor_from_name(cursor);
        }
        if reply.dismiss_popups {
            let popovers: Vec<_> = self
                .popovers
                .borrow()
                .iter()
                .filter_map(|p| p.upgrade())
                .collect();
            for popover in popovers {
                popover.popdown();
            }
        }
        self.refresh_cursor();
    }

    pub fn set_touch_policy(&self, policy: layer_ui::TouchPolicy) {
        if let Some(gpu) = self.gpu.borrow_mut().as_mut()
            && let Err(error) = gpu.session.set_touch_policy(policy)
        {
            eprintln!("{error}");
        }
    }

    pub fn cursor_input(&self, event: Option<layer_engine::PenEvent>) {
        let had_preview = self.gpu.borrow().as_ref().is_some_and(|g| g.session.state().color_picker.preview.is_some());
        if let Some(gpu) = self.gpu.borrow_mut().as_mut() {
            gpu.session.cursor_input(event);
        }
        self.refresh_cursor();
        if self.gpu.borrow().as_ref().is_some_and(|g| g.session.state().layer_tools.tool.picks_color())
            && let Some(owner) = self.surface.imp().owner.borrow().upgrade() {
            if had_preview && event.is_none() { owner.refresh(regions::COLOR_PREVIEW); }
            owner.wake();
        }
    }

    pub fn calibration_input(&self,event:layer_engine::PenEvent) {
        let bound=self.gpu.borrow_mut().as_mut().is_some_and(|g| {
            let ready=g.session.state().tilt_calibration.as_ref().is_some_and(|v|v.ready);
            g.session.calibration_input(event);
            ready!=g.session.state().tilt_calibration.as_ref().is_some_and(|v|v.ready)
        });
        self.refresh_cursor();
        if bound && let Some(owner)=self.surface.imp().owner.borrow().upgrade() {
            owner.refresh(regions::PRESSURE_CALIBRATION|regions::TILT_CALIBRATION);
        }
    }

    pub fn refresh_cursor(&self) {
        let changed = self
            .gpu
            .borrow_mut()
            .as_mut()
            .is_some_and(|g| g.update_cursor() || g.session.input_ui_pending());
        if changed && let Some(owner) = self.surface.imp().owner.borrow().upgrade() {
            owner.wake();
        }
    }

    pub fn chrome_contact_at(&self, x: f32, y: f32) -> bool {
        self.chrome_event(ChromeEvent::Contact {
            position: [x, y],
            canvas: true,
        })
        .handled
    }

    fn set_chrome_hidden(&self, hidden: bool) {
        let gpu = self.gpu.borrow();
        let keeps = |group: u32| gpu.as_ref().is_some_and(|g| g.session.zen_keeps(group));
        for (slot, widget) in self.surface.imp().children.borrow().iter() {
            if !matches!(slot, Slot::Canvas | Slot::CanvasBar | Slot::ZenCapy | Slot::Bubbles | Slot::CommandSearch | Slot::Phone) {
                let hidden = hidden
                    && !widget.has_css_class("floating-panel")
                    && !matches!(slot, Slot::Group(id) if keeps(*id));
                let can_target = !hidden && !widget.has_css_class("fixed-stack-divider")
                    && !matches!(slot, Slot::DrawerShadow(_));
                if widget.has_css_class("zen-hidden") == hidden && widget.can_target() == can_target
                {
                    continue;
                }
                if hidden {
                    widget.add_css_class("zen-hidden");
                } else {
                    widget.remove_css_class("zen-hidden");
                }
                widget.set_can_target(can_target);
            }
        }
    }
    fn fullscreen_changed(self: &Rc<Self>, fullscreen: bool) {
        self.system_status.set_visibility(fullscreen);
        self.dispatch(UiAction::WindowFullscreen { fullscreen });
    }
    pub(crate) fn view_color(&self) -> crate::display_color::ViewColor {
        self.gpu.borrow().as_ref().map_or(Default::default(), |g| {
            let document = g.session.engine().document();
            g.session.engine().backend().view_color.with_rendition(document.composition().color, g.session.effective_sdr_rendition())
        })
    }
    pub(crate) fn capture_canvas(&self, view: crate::display_color::ViewColor) -> Result<layer_render::ReadbackImage, String> {
        let readback = self.gpu.borrow().as_ref().ok_or("The canvas has not started")?
            .session.engine().backend().request_capture(view)?;
        gtk::glib::MainContext::default().block_on(readback.received())
    }
    pub(crate) fn paint_view_color(&self) -> crate::display_color::ViewColor {
        self.gpu.borrow().as_ref().map_or(Default::default(), |g| {
            let colors = g.session.state().display_colors();
            let color = layer_core::color::DocumentColor { space: colors.rgb_space(), depth: colors.hdr_depth() };
            g.session.engine().backend().view_color.with_rendition(color, g.session.effective_sdr_rendition())
        })
    }
    pub(crate) fn snapshot_gpu(&self) -> Result<layer_render_wgpu::snapshot::SnapshotGpu, String> {
        self.gpu.borrow().as_ref().ok_or("Canvas unavailable")?.session.engine().backend().snapshot_gpu()
    }
    pub(crate) fn picker_headroom(&self) -> f32 {
        if !self.window.renderer().is_some_and(|r| r.type_().name() == "GskVulkanRenderer") { return 1.; }
        self.gpu.borrow().as_ref().map_or(1., |g| g.session.engine().backend().display_headroom)
    }
    fn remember_command_focus(&self) {
        if self.command_bar.owns_input() || self.visible_dialog().is_some() { return; }
        let Some(focus) = gtk::prelude::GtkWindowExt::focus(&self.window) else { return; };
        if focus.native().is_some_and(|n| n.is::<gtk::Popover>()) { return; }
        let mut ancestor = Some(focus.clone());
        while let Some(widget) = ancestor {
            if widget.has_css_class("window-bar") { return; }
            ancestor = widget.parent();
        }
        let scope = if focus.is::<gtk::Text>() || focus.is::<gtk::Entry>() || focus.is::<gtk::TextView>() {
            CommandFocus::Text
        } else if focus == self.palette_panel.root || focus.is_ancestor(&self.palette_panel.root) {
            CommandFocus::Palette
        } else { CommandFocus::Canvas };
        if let Some(g) = self.gpu.borrow_mut().as_mut() { g.session.set_command_focus(scope); }
    }

    pub(crate) fn close_command_search(self: &Rc<Self>) {
        let result = self.gpu.borrow_mut().as_mut().map(|g| g.session.dispatch(UiAction::CommandSearch {
            action: CommandSearchAction::Close,
        }));
        if let Some(result) = result { self.changed(result); } else { self.command_bar.refresh(self, None); }
    }

    pub fn dispatch(self: &Rc<Self>, action: UiAction) {
        if self.documents.changing.get() && !matches!(&action,
            UiAction::CompleteRequest { .. } | UiAction::RestoreSettings { .. }
            | UiAction::SystemThemeChanged { .. } | UiAction::SystemMotionChanged { .. } | UiAction::SystemContrastChanged { .. } | UiAction::WindowFullscreen { .. }) { return; }
        if self.refreshing.get() {
            return;
        }
        if self.gpu.borrow().is_none()
            && let UiAction::RestoreSettings { settings } = &action {
                *self.initial_settings.borrow_mut() = Some((**settings).clone());
                return;
            }
        self.remember_command_focus();
        // Display-wide settings arrive from the host, including while another
        // window owns this workspace or its layout is still loading.
        if !matches!(
            &action,
            UiAction::WorkspaceManager { .. }
                | UiAction::MeasureColumnDrawers { .. }
                | UiAction::MeasureDrawerTiles { .. }
                | UiAction::Invoke {
                    command: CommandId::ApplyTransform | CommandId::CancelTransform
                }
                | UiAction::DragWorkspace {
                    phase: ContactPhase::Up | ContactPhase::Cancel,
                    ..
                }
                | UiAction::DragDivider {
                    phase: ContactPhase::Up | ContactPhase::Cancel,
                    ..
                }
                | UiAction::ResizeFloating {
                    phase: ContactPhase::Up | ContactPhase::Cancel,
                    ..
                }
                | UiAction::MeasureColumnScroll { .. }
                | UiAction::MeasurePanels { .. }
                | UiAction::MeasureTitlebar { .. }
                | UiAction::MeasureHeader { .. }
                | UiAction::SystemThemeChanged { .. } | UiAction::SystemMotionChanged { .. } | UiAction::SystemContrastChanged { .. }
                | UiAction::RestoreSettings { .. }
                | UiAction::WindowFullscreen { .. }
        ) && !self.workspaces.accepts_input(self)
        {
            return;
        }
        if self.workspaces.starting()
            && !matches!(
                &action,
                UiAction::MeasureColumnDrawers { .. }
                    | UiAction::MeasureDrawerTiles { .. }
                    | UiAction::MeasureColumnScroll { .. }
                    | UiAction::MeasurePanels { .. }
                    | UiAction::MeasureTitlebar { .. }
                    | UiAction::SystemThemeChanged { .. } | UiAction::SystemMotionChanged { .. } | UiAction::SystemContrastChanged { .. }
                    | UiAction::RestoreSettings { .. }
                    | UiAction::WindowFullscreen { .. }
            )
        {
            return;
        }
        let animate = if let UiAction::DoubleClickPanelHandle { group, .. } = action {
            self.groups
                .borrow()
                .iter()
                .find(|g| g.id == group)
                .and_then(|g| {
                    g.root.compute_bounds(&self.surface).map(|b| {
                        (
                            group,
                            Bounds {
                                x: b.x(),
                                y: b.y(),
                                width: b.width(),
                                height: b.height(),
                            },
                        )
                    })
                })
        } else {
            None
        };
        let navigation = matches!(action, UiAction::Navigator { phase: ContactPhase::Move, .. });
        let result = self
            .gpu
            .borrow_mut()
            .as_mut()
            .map(|g| g.session.dispatch_user_action(action));
        if let Some(result) = result {
            let succeeded = result.is_ok();
            if navigation { self.navigation_changed(result); }
            else { self.changed(result); }
            if let Some((group, from)) = animate.filter(|_| succeeded) {
                self.surface.animate_size(group, from);
            }
        }
    }
    pub(crate) fn restart_busy(&self)->bool {
        self.gpu.borrow().as_ref().is_none_or(|gpu| gpu.session.recovery_document().busy)
    }
    pub(crate) fn navigation_changed(self: &Rc<Self>, result: Result<UiChange, String>) {
        if result.as_ref().is_ok_and(|change| change.canvas_wake && change.regions & regions::CAMERA != 0) {
            self.chrome_navigation_input.set(glib::monotonic_time().max(0) as u64 * 1000);
        }
        self.changed(result);
    }
    fn refresh_launch(self: &Rc<Self>) {
        let interaction = self.visible_dialog().is_some();
        let view = self.gpu.borrow_mut().as_mut().map(|gpu| (gpu.launch_view(interaction), gpu.needs_present));
        match view {
            Some((Ok(view), wake)) => {
                self.launch.update(view, &self.localization());
                if wake { self.wake(); }
            }
            Some((Err(_), _)) => self.launch.bypass(),
            None if interaction || self.status.is_visible() => self.launch.bypass(),
            None => (),
        }
    }
    pub fn changed(self: &Rc<Self>, result: Result<UiChange, String>) {
        self.refresh_launch();
        if result.is_err() { self.launch.bypass(); }
        match result {
            Ok(mut change) => {
                if change.presentation_wake { self.surface.queue_draw(); }
                if change.regions & regions::SETTINGS != 0 { self.request_language(); }
                if let Some(g) = self.gpu.borrow_mut().as_mut() {
                    let hdr = g.session.engine().document().composition().color.depth.is_float();
                    let rendition = hdr.then(|| g.session.effective_sdr_rendition());
                    let preview = g.session.state().preview_sdr;
                    let headroom = g.session.renderer_mut().display_headroom;
                    if g.session.set_hdr_display_available(headroom > 1.) { change.regions |= regions::COMMANDS | regions::BRUSH; }
                    self.screen.sync(self, g);
                    if let Err(e) = g.session.renderer_mut().set_hdr_view(rendition, preview) { eprintln!("HDR viewing: {e}"); }

                }
                if self.color_panel.headroom() != self.picker_headroom() { change.regions |= regions::BRUSH; }
                self.proof.sync(self);
                self.local_tone.sync(self);
                let canvas_bar = self.gpu.borrow().as_ref().and_then(|g| g.session.canvas_bar_presentation().cloned());
                self.canvas_bar.apply(self, canvas_bar.as_ref());
                if change.regions == regions::CANVAS_BAR_GEOMETRY {
                    if change.canvas_wake { self.wake(); }
                    return;
                }
                change.regions &= !regions::CANVAS_BAR_GEOMETRY;
                let publication = self
                    .gpu
                    .borrow()
                    .as_ref()
                    .map(|g| g.session.workspace_update());
                if let Some(update) = &publication
                    && self.publication.model_revision.get() == Some(update.model_revision)
                    && change.regions == (regions::LAYOUT | regions::CUSTOMIZATION)
                {
                    self.publish_workspace(update.clone());
                    if change.canvas_wake {
                        self.wake();
                    }
                    return;
                }
                if let Some(update) = &publication
                    && self.publication.content_revision.get() == Some(update.content_revision)
                    && change.regions == (regions::LAYOUT | regions::CUSTOMIZATION)
                {
                    self.publish_workspace_layout(update.clone());
                    if change.canvas_wake {
                        self.wake();
                    }
                    return;
                }
                self.refresh_cursor();
                if self.status.is_visible()
                    && self.gpu.borrow().as_ref().is_none_or(|g| {
                        !g.session.rendering_suspended() && g.session.state().host_error.is_none()
                    })
                {
                    self.status.set_visible(false);
                }
                if change.regions != 0 {
                    let pending_layout = self.reset_workspace_publication();
                    let moving = publication.as_ref().is_some_and(|u| u.drag.is_some());
                    let refreshed = change.regions
                        | if moving || pending_layout {
                            regions::LAYOUT
                        } else {
                            0
                        };
                    self.refresh(refreshed);
                    self.workspaces.observe(self, change.regions);
                }
                if let Some(update) = publication.filter(|update| {
                    change.regions != 0
                        && (change.regions != regions::CAMERA || update.drag.is_some())
                }) {
                    self.publish_workspace(update);
                }
                if change.canvas_wake {
                    let navigation = change.regions == regions::CAMERA;
                    if navigation {
                        self.navigation_input.set(glib::monotonic_time().max(0) as u64 * 1000);
                    }
                    self.wake_frame(false, navigation);
                }
                if change.regions & regions::HOST != 0 {
                    if !self
                        .gpu
                        .borrow()
                        .as_ref()
                        .is_some_and(|g| g.session.rendering_suspended())
                    {
                        self.status.set_visible(false);
                    }
                    if let Some(error) = self
                        .gpu
                        .borrow()
                        .as_ref()
                        .and_then(|g| g.session.state().host_error.as_ref())
                        .cloned()
                    {
                        self.status.set_text(&error);
                        self.status.set_visible(true);
                    }
                    self.service_requests();
                }
            }
            Err(error) => {
                self.status.set_text(&error);
                self.status.set_visible(true);
                eprintln!("{error}");
            }
        }
    }
    pub fn wake(self: &Rc<Self>) {
        self.wake_frame(false, false);
    }
    /// The notice timed out; an answer to a notice already replaced is ignored.
    pub(crate) fn decline_notice(self: &Rc<Self>, id: u64) {
        let result = self
            .gpu
            .borrow_mut()
            .as_mut()
            .map(|g| g.session.dispatch(UiAction::Notice { id, accept: false, action: None }));
        if let Some(Ok(change)) = result {
            self.changed(Ok(change));
        }
    }
    /// Keep a shown notice in its shared placement after the canvas bar or
    /// the window changes.
    pub(crate) fn place_notice(&self) {
        self.notice.place(self.notice_placement());
    }
    fn notice_placement(&self) -> layer_ui::NoticePlacement {
        let viewport = [self.surface.width().max(1) as f32, self.surface.height().max(1) as f32];
        let layout = self.gpu.borrow().as_ref().map(|g| g.session.layout(viewport).notice).unwrap_or_default();
        layout.above(self.canvas_bar.visible_bounds())
    }
    pub(crate) fn wake_stroke_end(self: &Rc<Self>) {
        self.wake_frame(true, false);
    }
    fn wake_frame_at(self: &Rc<Self>, deadline: std::time::Instant) {
        if let Some(source) = self.frame_wait.take() { source.remove(); }
        let delay = deadline.saturating_duration_since(std::time::Instant::now()).as_micros().div_ceil(1000) as u64;
        let this = Rc::downgrade(self);
        self.frame_wait.replace(Some(glib::timeout_add_local_once(std::time::Duration::from_millis(delay), move || {
            if let Some(this) = this.upgrade() { this.frame_wait.take(); this.wake(); }
        })));
    }
    fn wake_frame(self: &Rc<Self>, immediate: bool, navigation: bool) {
        self.wake_frame_after(immediate, navigation, 0);
    }
    fn wake_frame_after(self: &Rc<Self>, immediate: bool, navigation: bool, not_before: u64) {
        if self.documents.paused.get() { return; }
        if self
            .gpu
            .borrow()
            .as_ref()
            .is_some_and(|g| g.session.rendering_suspended())
        {
            return;
        }
        let now = glib::monotonic_time().max(0) as u64 * 1000;
        let (navigation, period, deadline, stroke_lead) = self.gpu.borrow().as_ref().map(|g| {
            let engine = g.session.engine();
            let clock = &engine.backend().clock;
            let navigation = navigation && engine.backend().startup.complete
                && !engine.has_active_stroke() && !engine.has_pending_document_edits()
                && engine.transform_preview().is_none();
            let plan = crate::wayland::plan_canvas_deadline(
                clock,
                now,
                navigation,
                self.navigation_input.get(),
                g.stroke_pacing(),
                self.frame_deadline.get(),
                not_before,
            );
            (navigation, plan.period, plan.deadline, plan.stroke_lead)
        }).unwrap_or_else(|| (
            false,
            crate::canvas::FRAME_NS,
            crate::wayland::clamp_deadline_not_before(
                self.frame_deadline.get(),
                not_before,
                crate::canvas::FRAME_NS,
            ),
            None,
        ));
        // Keep one timer through the input burst. Rearming for corrected display
        // feedback must retain the real input anchor, not invent another input.
        if !navigation {
            self.navigation_input.set(0);
        }
        if let Some(timer) = self.frame_timer.borrow().as_ref() {
            if immediate {
                self.frame_deadline.set(timer.expedite());
            }
            return;
        }
        let (first, timer) = crate::canvas::schedule(
            deadline,
            period,
            immediate,
            glib::clone!(
                #[weak(rename_to = this)]
                self,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    #[cfg(test)]
                    let frame_start = std::time::Instant::now();
                    let area = &this.area;
                    let hidden = this.window.surface().and_downcast::<gdk::Toplevel>()
                        .is_some_and(|toplevel| toplevel.state().contains(gdk::ToplevelState::SUSPENDED));
                    if let Some(g) = this.gpu.borrow_mut().as_mut() { g.set_hidden(hidden || !area.is_mapped()); }
                    if this.documents.paused.get() || !area.is_mapped() || hidden {
                        this.frame_timer.borrow_mut().take();
                        return glib::ControlFlow::Break;
                    }
                    // The first wake can precede initial allocation.
                    // Fit the document only once the real canvas extent exists.
                    if area.width() <= 1 || area.height() <= 1 {
                        return glib::ControlFlow::Continue;
                    }
                    let now = glib::monotonic_time().max(0) as u64 * 1000;
                    let expedited = this.frame_timer.borrow().as_ref()
                        .is_some_and(|timer| timer.take_expedited());
                    // Retain pacing across short pan/hover bursts as well as ink.
                    let previous = this.frame_deadline.get();
                    #[cfg(test)]
                    if previous != 0
                        && let Some(gpu) = this.gpu.borrow().as_ref()
                    {
                        gpu.session
                            .engine()
                            .backend()
                            .stats
                            .lock()
                            .unwrap()
                            .wake_lateness
                            .push(now.saturating_sub(previous) as f64 / 1_000_000.0);
                    }
                    let next = if previous == 0 {
                        now + period
                    } else {
                        previous + ((now.saturating_sub(previous) / period) + 1) * period
                    };
                    let scheduled = (!expedited && previous != 0 && now >= previous).then(|| next - period);
                    this.frame_deadline.set(next);
                    let interaction = this.visible_dialog().is_some();
                    #[cfg(all(target_os = "linux", target_env = "gnu"))]
                    crate::heap::active();
                    let result = this.gpu.borrow_mut().as_mut().map(|g| {
                        this.update_canvas_chrome(g);
                        g.render(area, now, scheduled, interaction)
                    });
                    match result {
                        Some(Ok(change)) => this.changed(Ok(change)),
                        Some(Err(error)) => {
                            this.gpu_error(&error);
                            this.frame_timer.borrow_mut().take();
                            return glib::ControlFlow::Break;
                        }
                        None => {}
                    }
                    let last_navigation = this.navigation_input.get();
                    let navigating = last_navigation != 0
                        && now.saturating_sub(last_navigation) < period * 2;
                    let demand = if navigating { layer_render::FrameDemand::Animate }
                        else { this.gpu.borrow().as_ref().map_or(layer_render::FrameDemand::Wait, crate::canvas::GpuCanvas::frame_demand) };
                    let active = matches!(demand, layer_render::FrameDemand::Animate | layer_render::FrameDemand::Work);
                    #[cfg(test)]
                    if let Some(gpu) = this.gpu.borrow().as_ref() {
                        gpu.session
                            .engine()
                            .backend()
                            .stats
                            .lock()
                            .unwrap()
                            .frame_handler_cpu
                            .push(frame_start.elapsed().as_secs_f64() * 1000.0);
                    }
                    if active {
                        // An expedited wake deliberately changes timer phase.
                        // Restore it even when the change is inside the normal
                        // feedback-jitter tolerance; otherwise each pen-up can
                        // leave subsequent movement slightly early or late.
                        if expedited || this.gpu.borrow().as_ref().is_some_and(|g| {
                            !crate::wayland::canvas_deadline_aligned(
                                &g.session.engine().backend().clock,
                                next,
                                period,
                                navigating,
                                g.stroke_pacing(),
                                stroke_lead,
                            )
                        }) {
                            let stroke_guard = stroke_lead.is_some()
                                || this.gpu.borrow().as_ref().is_some_and(|g| g.stroke_pacing());
                            let not_before = crate::wayland::stroke_rearm_not_before(
                                now,
                                period,
                                expedited,
                                stroke_guard,
                                0,
                            );
                            this.frame_timer.borrow_mut().take();
                            this.wake_frame_after(false, navigating && !expedited, not_before);
                            return glib::ControlFlow::Break;
                        }
                        glib::ControlFlow::Continue
                    } else {
                        this.frame_timer.borrow_mut().take();
                        match demand {
                            layer_render::FrameDemand::WaitUntil(deadline) => this.wake_frame_at(deadline),
                            #[cfg(all(target_os = "linux", target_env = "gnu"))]
                            layer_render::FrameDemand::Wait => crate::heap::schedule_release(),
                            _ => {}
                        }
                        glib::ControlFlow::Break
                    }
                }
            ),
        );
        // schedule may advance an expired deadline after a genuinely idle gap.
        // Keep our next deadline aligned with the actual kernel timer phase.
        self.frame_deadline.set(first);
        *self.frame_timer.borrow_mut() = Some(timer);
    }
    fn install_gpu(self: &Rc<Self>) {
        let has_monitor = Rc::new(Cell::new(false));
        self.window.connect_realize(glib::clone!(#[weak(rename_to = this)] self, #[strong] has_monitor, move |window| {
            has_monitor.set(false);
            if let Some(surface) = window.surface() {
                surface.connect_enter_monitor(glib::clone!(#[weak] this, #[strong] has_monitor, move |_, _| {
                    has_monitor.set(true);
                    if this.area.is_realized() { this.initialize_canvas(&this.area); }
                }));
                surface.connect_notify_local(Some("state"), glib::clone!(#[weak] this, move |_, _| this.wake()));
            }
        }));
        let actions = gtk::gio::SimpleActionGroup::new();
        let wake = gtk::gio::SimpleAction::new("wake", None);
        wake.connect_activate(glib::clone!(#[weak(rename_to = this)] self, move |_, _| this.wake()));
        actions.add_action(&wake);
        let storage=gtk::gio::SimpleAction::new("storage",None);
        storage.connect_activate(glib::clone!(#[weak(rename_to=this)] self,move |_,_| {
            this.documents.refresh(&this);
            let error=this.documents.model.borrow().storage_error();
            if let Some(error)=error {this.changed(Err(error));}
            this.wake();
        }));
        actions.add_action(&storage);
        for name in ["chrome", "brush-stamp"] {
            let action = gtk::gio::SimpleAction::new(name, Some(glib::VariantTy::UINT64));
            action.connect_activate(glib::clone!(#[weak(rename_to = this)] self, move |_, parameter| {
                let owner = parameter.and_then(|parameter| parameter.get::<u64>());
                let current = this.gpu.borrow().as_ref().and_then(|g| {
                    let renderer = g.session.engine().backend();
                    (owner == Some(renderer.proof_owner)).then(|| renderer.chrome_status().clone())
                });
                if let Some(status) = current {
                    if name == "brush-stamp" { this.refresh(regions::BRUSH); }
                    else {
                        this.chrome.attach(&status);
                        this.chrome_presented.set(true);
                        this.surface.queue_draw();
                        this.refresh_launch();
                    }
                }
            }));
            actions.add_action(&action);
        }
        self.area.insert_action_group("canvas", Some(&actions));
        self.area.connect_realize(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[strong] has_monitor,
            move |area| {
                let background = crate::wayland::backdrop::Backdrop::new(area).and_then(|mut background| {
                    background.update(area, this.palette.get().unwrap().bg.0)?;
                    Ok(background)
                });
                match background {
                    Ok(background) => {
                        *this.backdrop.borrow_mut() = Some(background);
                        this.window.add_css_class("native-canvas-background");
                    }
                    Err(error) => { this.gpu_error(&error); return; }
                }
                if this.gpu.borrow().is_some() {
                    this.restart_gpu();
                    return;
                }
                if this.initial_project.borrow().is_some() || has_monitor.get() {
                    this.initialize_canvas(area);
                }
            }
        ));
        self.area.connect_map(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_| { this.local_tone.resume(); this.wake(); }
        ));
        self.area.connect_scale_factor_notify(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.wake()
        ));
        self.window.connect_local("retire-renderers", false, glib::clone!(
            #[weak(rename_to = this)] self,
            #[upgrade_or] None,
            move |_| {
                this.documents.closing_window.set(true);
                this.documents.cancel_open.set(true);
                this.documents.paused.set(true);
                this.local_tone.suspend();
                this.frame_timer.borrow_mut().take();
                if let Some(gpu) = this.gpu.borrow_mut().as_mut() { gpu.session.renderer_mut().stop(); }
                None
            }
        ));
        self.area.connect_unrealize(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |area| {
                this.local_tone.suspend();
                area.set_paintable(None::<&gdk::Texture>);
                if let Some(gpu) = this.gpu.borrow_mut().as_mut() {
                    gpu.session.renderer_mut().stop();
                }
                this.window.remove_css_class("native-canvas-background");
                this.backdrop.borrow_mut().take();
            }
        ));
    }
    fn initialize_canvas(self: &Rc<Self>, area: &gtk::Picture) {
        if self.gpu.borrow().is_some() { return; }
        match GpuCanvas::with_project_localized(area, self.initial_project.borrow_mut().take(), self.localization(), self.initial_settings.borrow_mut().take()) {
            Ok(mut gpu) => {
                let settings=gtk::Settings::for_display(&area.display());
                let _=gpu.session.set_touch_policy(layer_ui::TouchPolicy {tap_ms:settings.gtk_long_press_time().max(1),slop:settings.gtk_dnd_drag_threshold().max(1) as f32*area.scale_factor() as f32});
                let reduced=!settings.is_gtk_enable_animations();
                let _=gpu.session.dispatch(UiAction::SystemMotionChanged {reduced});
                *self.gpu.borrow_mut() = Some(gpu);
                crate::files::paper::load_library(self);
                self.fullscreen_changed(self.window.is_fullscreen());
                self.refresh(regions::ALL);
                self.workspaces.start(self);
                self.wake();
            }
            Err(error) => self.gpu_error(&error),
        }
    }
    fn gpu_error(self: &Rc<Self>, error: &str) {
        self.launch.bypass();
        if self
            .gpu
            .borrow()
            .as_ref()
            .is_some_and(|g| g.session.rendering_suspended())
        {
            return;
        }
        eprintln!("Canvas failed: {error}");
        self.input.discard();
        let change = self.gpu.borrow_mut().as_mut().map(|g| {
            g.needs_present = false;
            g.session.suspend_renderer()
        });
        if let Some(change) = change {
            match change {
                Ok(change) => {
                    self.changed(Ok(change));
                    self.restart_canvas.set_visible(true);
                }
                Err(error) => {
                    eprintln!("Canvas recovery failed: {error}");
                    self.refresh(regions::ALL);
                    self.status.set_text(&layer_ui::bootstrap_view(&self.localization()).canvas_recovery_failed);
                    self.status.set_visible(true);
                    return;
                }
            }
        }
        let copy = layer_ui::bootstrap_view(&self.localization());
        if self.gpu.borrow().as_ref().is_some_and(|g| g.session.engine().backend().started()) {
            self.status.set_text(&copy.canvas_stopped);
        } else {
            self.status.set_text(&format!("{}\n\n{error}", copy.canvas_init_failed));
        }
        self.status.set_visible(true);
    }
    fn restart_gpu(self: &Rc<Self>) {
        let retiring = self.gpu.borrow_mut().as_mut().map(|g| {
            let owner = g.session.engine().backend().proof_owner;
            (owner, g.session.renderer_mut().stop())
        });
        let Some((owner, retirement)) = retiring else { return; };
        glib::spawn_future_local(glib::clone!(#[weak(rename_to = this)] self, async move {
            retirement.await;
            if !this.window.is_visible() || !this.area.is_realized()
                || !this.gpu.borrow().as_ref().is_some_and(|g| g.session.engine().backend().proof_owner == owner) {
                return;
            }
            this.update_backdrop();
            let result = this.gpu.borrow_mut().as_mut().map(|g| g.reattach(&this.area));
            match result {
                Some(Ok(())) => {
                    this.restart_canvas.set_visible(false);
                    this.status.set_visible(false);
                    this.refresh(regions::ALL);
                    this.wake();
                }
                Some(Err(error)) => {
                    eprintln!("Canvas restart failed: {error}");
                    this.status.set_text(&layer_ui::bootstrap_view(&this.localization()).canvas_restart_failed);
                }
                None => (),
            }
        }));
    }
    fn refresh_color_preview(&self) {
        let resize=self.fill_gesture.resize_cursor();
        let view=self.gpu.borrow().as_ref().and_then(|g|g.session.state().fill_gesture.clone());
        if self.fill_gesture.update(view.as_ref(),self.palette.get()) {self.update_backdrop();}
        if resize!=self.fill_gesture.resize_cursor(){self.area.set_cursor_from_name(Some(if self.fill_gesture.resize_cursor(){"ew-resize"}else{"none"}));}
        let colors = self.gpu.borrow().as_ref().map(|g| {
            let state = g.session.state();
            (state.preview_colors().into_owned(), state.color_picker.preview.is_some())
        });
        if let Some((colors, preview)) = colors {
            let view = self.paint_view_color();
            let headroom = self.picker_headroom();
            if self.color_panel.root.is_mapped() {
                if preview { self.color_panel.refresh_preview(&colors, view, headroom); }
                else { self.color_panel.refresh(&colors, view, headroom); }
            }
            self.drawer.refresh_color_preview(&colors, view, headroom, preview);
            for drawer in self.columns.drawers.borrow().iter() {
                drawer.refresh_color_preview(&colors, view, headroom, preview);
            }
            self.bubbles.refresh_wheels(self, &colors, view, headroom, preview);
            crate::color_editor::refresh_display(self);
        }
    }
    fn refresh(self: &Rc<Self>, regions: u32) {
        if regions != 0 && regions & !(regions::PRESSURE_CALIBRATION | regions::TILT_CALIBRATION) == 0 {
            let views = self.gpu.borrow().as_ref().map(|g|(g.session.state().pressure_calibration.clone(),g.session.state().tilt_calibration.clone()));
            if let Some((pressure,tilt))=views {self.pressure_calibration.refresh(self, pressure.as_ref(),tilt.as_deref());} return;
        }
        if regions == regions::COMMAND_SEARCH {
            let view = self.gpu.borrow().as_ref().and_then(|g| g.session.state().command_search.clone());
            self.command_bar.refresh(self, view);
            return;
        }
        if regions == regions::COLOR_PREVIEW {
            self.refresh_color_preview();
            return;
        }
        self.publication.content_revision.set(
            self.gpu
                .borrow()
                .as_ref()
                .map(|g| g.session.workspace_content_revision()),
        );
        self.publication.model_revision.set(
            self.gpu
                .borrow()
                .as_ref()
                .map(|g| g.session.workspace_model_revision()),
        );
        #[cfg(test)]
        self.publication
            .refreshes
            .set(self.publication.refreshes.get() + 1);
        let Some(state) = self
            .gpu
            .borrow()
            .as_ref()
            .map(|g| g.session.state().clone())
        else {
            return;
        };
        self.refreshing.set(true);
        self.surface.set_opacity(if state.workspace_ready { 1.0 } else { 0.0 });
        self.command_bar.refresh(self, state.command_search.clone());
        if regions & (regions::BUBBLES | regions::LAYOUT | regions::BRUSH | regions::CUSTOMIZATION | regions::DOCUMENT | regions::COMMANDS | regions::SETTINGS) != 0 {
            self.bubbles.refresh(self, &state);
        }
        if regions & (regions::PRESSURE_CALIBRATION | regions::TILT_CALIBRATION | regions::SETTINGS | regions::LAYOUT | regions::CAMERA) != 0 {
            self.pressure_calibration.refresh(self, state.pressure_calibration.as_ref(),state.tilt_calibration.as_deref());
        }
        if regions & (regions::DOCUMENT | regions::COMMANDS | regions::LAYOUT) != 0 {
            self.proof_panel.refresh(self, &state);
        }
        if regions & (regions::HISTOGRAM | regions::SETTINGS | regions::LAYOUT | regions::DOCUMENT) != 0 {
            self.histogram.refresh(self, &state);self.waveform.refresh(self, &state);self.effects.refresh_histograms(self,&state);
        }
        self.documents.refresh(self);
        let phone = regions != regions::CAMERA
            && state.phone_presentation([self.surface.width() as f32, self.surface.height() as f32]).is_some();
        let structural = regions & !(regions::BRUSH | regions::CAMERA) != 0;
        if regions != regions::CAMERA && !self.workspaces.loading()
            && (structural || !phone) {
            self.header.refresh(self, &state);
        }
        if regions != regions::CAMERA {
            if structural && phone {
                let caption = self.gpu.borrow().as_ref().unwrap().session.capy_caption([self.surface.width() as f32, self.surface.height() as f32]);
                self.zen_capy.set_tooltip_text(Some(&caption));
                self.zen_capy.update_property(&[gtk::accessible::Property::Label(&caption)]);
            }
            self.phone.refresh(self, &state, structural);
        }
        self.view_info
            .root
            .set_visible(state.workspace.layout.canvas_info.visible);
        self.view_info.root.set_halign(gtk::Align::End);
        if regions & (regions::CAMERA | regions::LAYOUT | regions::DOCUMENT | regions::COMMANDS)
            != 0
        {
            self.navigator.refresh(&state);
        }
        if regions & (regions::BRUSH | regions::SETTINGS | regions::DOCUMENT) != 0 {
            self.tool_set.refresh(self, &state.tool_set, state.theme, false);
            self.brush_sets.refresh_state(self, &state);
            self.sculpt_sets.refresh_state(self, &state);
            self.subtools.refresh_state(self, &state);
        }
        if regions & (regions::BRUSH | regions::DOCUMENT | regions::COMMANDS) != 0 {
            self.tool_settings.refresh(self, &state);
            use crate::preview_dialog::PreviewValue;
            let tools = &state.layer_tools;
            self.selection_refine.refresh(self, tools.selection_resize.as_ref().map(|v| {
                PreviewValue { dialog: v.dialog, title: v.title, label: v.label, value: v.radius.into(), numeric: &v.numeric }
            }));
            self.frequency_separation.refresh(self, tools.frequency_separation.as_ref().map(|v| {
                PreviewValue { dialog: v.dialog, title: v.title, label: v.label, value: v.radius.into(), numeric: &v.numeric }
            }));
            self.canvas_size.refresh(self, &state);
            self.brush_settings.refresh(self, &state);
            self.image_size.refresh(self, &state);
        }
        if regions & (regions::COLOR_PREVIEW | regions::BRUSH | regions::DOCUMENT | regions::SETTINGS | regions::COMMANDS) != 0 {
            self.fill_gesture.update(state.fill_gesture.as_ref(),self.palette.get());
            self.color_panel.refresh(&state.preview_colors(), self.paint_view_color(), self.picker_headroom());
            self.palette_panel
                .refresh(&state, self.paint_view_color(), self.picker_headroom());
            crate::color_editor::refresh_display(self);
        }
        if regions & (regions::BRUSH | regions::DOCUMENT) != 0 {
            self.size_number.set_value(state.brush.diameter as f64);
            self.opacity.set_value(state.brush.opacity as f64);
            self.color.set_display_color(state.display_colors().definition(), self.paint_view_color(), self.picker_headroom());
            self.toolbar.queue_draw();
            for (value, button) in self.size_buttons.borrow().iter() {
                selected(button, *value == state.brush.diameter);
            }
        }
        if regions & regions::DOCUMENT != 0 {
            self.layer_panel.refresh(&state);
            self.effects.refresh(self, &state);self.effects.refresh_histograms(self,&state);
            crate::paper_picker::refresh(self, &state);
            if let Some(tab) = state.tabs.first() {
                let modified = if state.document_file.modified {
                    "• "
                } else {
                    ""
                };
                self.window
                    .set_title(Some(&format!("{modified}{} — {}", tab.title, self.localization().language().app_name())));
            }
        }
        if regions & regions::SETTINGS != 0 {
            self.system_status.set_visibility(self.window.is_fullscreen());
            self.apply_palette(state.palette);
            if state.theme == Theme::Light {
                self.window.add_css_class("light-theme");
            } else {
                self.window.remove_css_class("light-theme");
            }
            adw::StyleManager::for_display(&self.area.display()).set_color_scheme(
                match state.settings.theme {
                    None => adw::ColorScheme::Default,
                    Some(Theme::Light) => adw::ColorScheme::ForceLight,
                    Some(Theme::Dark) => adw::ColorScheme::ForceDark,
                },
            );
            let view = self
                .gpu
                .borrow()
                .as_ref()
                .and_then(|g| g.session.preferences());
            self.preferences.refresh(self, view);
        }
        if regions & regions::CAMERA != 0 {
            self.view_info.refresh(&state.camera, &state.commands);
        }
        if regions & (regions::CANVAS_BAR | regions::COMMANDS | regions::LAYOUT) != 0 {
            self.canvas_bar.refresh(self, state.canvas_bar.as_ref());
        }
        if regions & regions::HOST != 0 {
            self.notice.publish(self, state.notice.as_ref(), self.notice_placement());
            if let Some(dialog) = self.new_drawing.borrow().upgrade() { glib::idle_add_local_once(move || dialog.render()); }
        }
        if regions & regions::LAYOUT != 0 && !self.workspaces.loading() {
            self.reconcile_layout(&state.workspace.layout);
        }
        if regions
            & (regions::CUSTOMIZATION
                | regions::LAYOUT
                | regions::BRUSH
                | regions::COMMANDS
                | regions::DOCUMENT
                | regions::HISTOGRAM)
            != 0
        {
            if structural || !phone || state.customization.is_open() { self.customization.refresh(self); }
            self.columns.refresh_drawers(self, &state, regions);
            self.drawer
                .refresh(self, &state, regions, state.customization.drawer.as_ref());
            if state.customization.drawer.is_some() || state.phone.menu {
                self.surface.raise_drawer(0);
            }
        }
        self.refreshing.set(false);
        if regions & (regions::LAYOUT | regions::SETTINGS) != 0 {
            self.update_zen();
        }
    }

    pub(crate) fn palette(&self) -> Option<ThemePalette> { self.palette.get() }

    fn apply_palette(&self, palette: ThemePalette) {
        self.launch.set_palette(&palette);
        if self.palette.replace(Some(palette)) == Some(palette) {
            return;
        }
        let view=self.gpu.borrow().as_ref().and_then(|g|g.session.state().fill_gesture.clone());self.fill_gesture.update(view.as_ref(),Some(palette));
        let roles = [
            ("bg", palette.bg),
            ("panel", palette.panel),
            ("tabbar", palette.tabbar),
            ("input", palette.input),
            ("view", palette.view),
            ("settings", palette.settings),
            ("sidebar", palette.sidebar),
            ("sidebar-backdrop", palette.sidebar_backdrop),
            ("thumb", palette.thumb),
            ("text", palette.text),
            ("accent", palette.accent),
            ("accent-foreground", palette.accent_foreground),
            ("error", palette.error),
            ("relationship", palette.relationship),
            ("selection", palette.selection),
            ("header-selection", palette.header_selection),
            ("header-selection-hover", palette.header_selection_hover),
        ];
        let mut css = format!("window#{} {{", self.window.widget_name());
        let [r, g, b, a] = palette.surround_linear;
        let surround = gdk::RGBA::new(layer_core::color::srgb_encode(r), layer_core::color::srgb_encode(g), layer_core::color::srgb_encode(b), a);
        css.push_str(&format!("--capy-launch-surround: {surround};"));
        for (name, color) in roles {
            use std::fmt::Write;
            write!(css, "--capy-{name}: {color};").unwrap();
        }
        {
            use std::fmt::Write;
            write!(css, "--capy-preference-trough: {};", palette.controls.preference_trough).unwrap();
        }
        let glass = palette.glass;
        if let Some(squircles) = self.window.content().and_downcast::<crate::squircle::Squircles>() {
            squircles.set_surfaces(&glass.surfaces());
        }
        for (name, color) in [
            ("panel", glass.panel),
            ("strip", glass.strip),
            ("source", glass.source),
            ("open-tile", glass.open_tile),
            ("chip", glass.chip),
            ("switcher", glass.switcher),
            ("selection", glass.selection),
            ("header-selection", glass.header_selection),
            ("switcher-selection", glass.switcher_selection),
            ("document-tab", glass.document_tab),
        ] {
            use std::fmt::Write;
            write!(css, "--glass-{name}: {color};").unwrap();
        }
        let lines = palette.lines;
        for (scope, set) in [
            ("settings", lines.settings),
            ("surround", lines.surround),
            ("panel", lines.panel),
        ] {
            use std::fmt::Write;
            for (role, color) in [
                ("card-shade", set.card_shade),
                ("card-ring", set.card_ring),
                ("card-shadow", set.card_shadow),
                ("card-far-shadow", set.card_far_shadow),
                ("shade", set.shade),
                ("highlight", set.highlight),
            ] {
                write!(css, "--line-{scope}-{role}: {color};").unwrap();
            }
            write!(css, "--line-{scope}-border-opacity: {:.2}%;", set.border.0[3] * 100.).unwrap();
        }
        for (role, color) in [
            ("sidebar-border", lines.sidebar_border),
            ("sidebar-shade", lines.sidebar_shade),
            ("popover-border", lines.popover_border),
        ] {
            use std::fmt::Write;
            write!(css, "--line-{role}: {color};").unwrap();
        }
        css.push('}');
        self.palette_css.load_from_string(&css);
        self.layer_panel.refresh_theme();
        if glass.transparency.enabled() {
            self.window.add_css_class("glass");
        } else {
            self.window.remove_css_class("glass");
        }
        for group in self.groups.borrow().iter() {
            group.tab_strip.queue_draw();
        }
        for drawer in self.drawers() {
            drawer.refresh_theme();
        }
        self.update_backdrop();
    }

    fn hold_chrome(&self, g: &GpuCanvas) -> bool {
        let animation = self.chrome_fading.get() || self.surface.imp().transition.get().is_some()
            || self.customization.animation_active() || self.bubbles.animation_active()
            || self.documents.drag_active() || self.palette_panel.drag_active() || self.header.drag_active() || self.dragging.get()
            || self.drawers().iter().any(|drawer| drawer.animation_active() || drawer.palette_drag_active())
            || self.groups.borrow().iter().any(|group| group.stack.is_transition_running());
        let resized = self.chrome_window_motion.update([self.window.width(), self.window.height()]);
        let input = self.chrome_navigation_input.get();
        let now = glib::monotonic_time().max(0) as u64 * 1000;
        let navigated = input != 0 && now.saturating_sub(input) < g.session.engine().backend().clock.period() * 2;
        !matches!(g.session.engine().backend().chrome_status().state(), crate::glass::ChromeState::Visible(..))
            || !(g.session.chrome_in_motion(animation) || resized || navigated)
    }

    fn update_canvas_chrome(&self, g: &mut GpuCanvas) {
        self.chrome.attach(g.session.engine().backend().chrome_status());
        let overviews = self
            .navigator_overviews
            .placements(g.session.state(), self.area.scale_factor() as f32);
        g.session.renderer_mut().overviews = overviews;
        g.session.renderer_mut().chrome = self.chrome.revision();
        g.session.renderer_mut().chrome_hold = self.chrome_hold.get();
        let scale = self.area.scale_factor() as f32;
        g.session.renderer_mut().panel_surfaces=self.panel_surfaces.borrow().iter().cloned()
            .map(|surface|surface.scaled(scale)).collect();
        let (surround, style)=self.chrome_style.get().unwrap_or_else(|| {
            let p=&g.session.state().palette;
            (p.surround_linear,layer_render_wgpu::BackdropBlurStyle {levels:p.glass.blur.levels,offset:p.glass.blur.offset})
        });
        g.session.renderer_mut().surround=surround;
        g.session.renderer_mut().backdrop_style=style;
        g.session.renderer_mut().backdrop_hold = g.session.hold_canvas_backdrop();
        g.session.renderer_mut().backdrops = self.glass.borrow().iter()
            .map(|r| layer_render_wgpu::BackdropRegion {
                bounds: r.bounds.map(|v| v * scale),
                radii: r.radii.map(|v| v * scale),
                shape: r.shape,
            })
            .collect();
    }

    fn present_chrome(self: &Rc<Self>, snapshot: &gtk::Snapshot, node: Option<gtk::gsk::RenderNode>, changed: bool) {
        let node = node.unwrap_or_else(|| gtk::gsk::ColorNode::new(&gdk::RGBA::TRANSPARENT,
            &gtk::graphene::Rect::new(0., 0., self.surface.width() as f32, self.surface.height() as f32)).upcast());
        let hold = self.gpu.borrow().as_ref().is_none_or(|g| {
            self.chrome.attach(g.session.engine().backend().chrome_status());
            self.hold_chrome(g)
        });
        let hold_changed = self.chrome_hold.replace(hold) != hold;
        let (node, revision, initial) = self.chrome.compose(node, changed, hold, self.chrome.state());
        self.command_bar.selected(self, self.chrome.revision(), revision);
        snapshot.append_node(&node);
        if changed || initial || hold_changed {
            let result = self.gpu.borrow_mut().as_mut().map(|g| {
                self.update_canvas_chrome(g);
                if initial { g.session.renderer_mut().start_chrome(revision) }
                else { g.session.renderer_mut().present_chrome().map_err(|error| error.to_string()) }
            });
            if let Some(Err(error)) = result { self.gpu_error(&error); }
        }
        let shown = self.chrome_released.replace(revision) != revision;
        let presented = self.chrome_presented.replace(false);
        if self.chrome.held() && (presented || shown)
            && let Some(g) = self.gpu.borrow().as_ref()
        {
            let mut release = Some(g.session.engine().backend().release_chrome(revision));
            glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
                release.take().unwrap()();
                glib::ControlFlow::Break
            });
        }
    }
    fn update_backdrop(&self) {
        if let Some(background) = self.backdrop.borrow_mut().as_mut()
            && let Some(palette) = self.palette.get()
        {
            match background.update(&self.area, palette.bg.0) {
                Ok(()) => self.window.add_css_class("native-canvas-background"),
                Err(error) => {
                    // Keep the window opaque on failure, then reveal the GPU
                    // again after a successful resize, palette change or restart.
                    self.window.remove_css_class("native-canvas-background");
                    eprintln!("Canvas background unavailable: {error}");
                    self.status.set_text(&layer_ui::bootstrap_view(&self.localization()).canvas_init_failed);
                    self.status.set_visible(true);
                }
            }
        }
    }

    fn resolved(&self) -> ResolvedLayout {
        self.surface.imp().layout.borrow().resolve([
            self.surface.width().max(1) as f32, self.surface.height().max(1) as f32,
        ]).with_panel_bridges()
    }
    fn queue_panel_measurements(self: &Rc<Self>) {
        if self.measuring_panels.replace(true) {
            return;
        }
        glib::idle_add_local_once(glib::clone!(
            #[weak(rename_to = w)]
            self,
            move || {
                w.measuring_panels.set(false);
                w.measure_panels();
            }
        ));
    }
    // Also run synchronously at release: an idle measurement from before a
    // tear-off may describe a different width or an older layer count.
    fn measure_panels(self: &Rc<Self>) {
        let Some(layout) = self
            .gpu
            .borrow()
            .as_ref()
            .map(|g| g.session.state().workspace.layout.clone())
        else {
            return;
        };
        let measurements=self.panel_measurements(&layout,[self.surface.width().max(1) as f32,self.surface.height().max(1) as f32]);
        if self.panel_measurement_report.borrow().as_ref()==Some(&measurements){return;}
        *self.panel_measurement_report.borrow_mut()=Some(measurements.clone());
        self.dispatch(UiAction::MeasurePanels { measurements });
    }
    pub(crate) fn measure(self: &Rc<Self>, action: UiAction) {
        let result = self.gpu.borrow_mut().as_mut().map(|gpu| gpu.measure(action));
        match result {
            Some(Ok(change)) if change.regions != 0 || change.canvas_wake => self.wake(),
            Some(Err(error)) => eprintln!("Native measurement: {error}"),
            _ => {}
        }
    }
    fn panel_metrics(&self)->layer_ui::PanelMetricContext {
        let scale=self.area.scale_factor().max(1) as f32;
        let font=self.surface.pango_context().font_description().map(|font|font.to_string().to_string()).unwrap_or_default();
        let theme=adw::StyleManager::default().is_dark();
        let style=format!("gtk:{font}:{theme}");
        let mut current=self.panel_metric_context.borrow_mut();
        if current.as_ref().is_none_or(|context|context.scale!=scale||context.style!=style) {
            let generation=current.as_ref().map_or(1,|context|context.generation+1);
            *current=Some(layer_ui::PanelMetricContext {layout_grid:1.,generation,scale,text_scale:1.,style});
        }
        current.as_ref().unwrap().clone()
    }
    fn panel_measurements(&self,layout:&DockLayout,viewport:[f32;2])->layer_ui::PanelMeasurementBatch {
        let context=self.panel_metrics();
        let requests=self.gpu.borrow().as_ref().map(|gpu|gpu.session.layout_resolve_input()
            .with_panel_measurements(layer_ui::PanelMeasurementBatch {context:context.clone(),reports:Vec::new()})
            .expect("Current GTK panel metrics").resolve(viewport).measurement_requests).unwrap_or_default();
        let groups = self.groups.borrow();
        let reports=layout
            .panels
            .iter()
            .filter_map(|config| {
                let request=requests.iter().find(|request|request.identity.panel==config.id)?.clone();
                let widget=self.panel_view(config.id)?;
                let tab_widths=groups.iter().flat_map(|group|&group.tabs).find(|(id,_)|*id==config.id)
                    .map(|(_,tab)|crate::panel_tabs::tab_widths(tab))
                    .or_else(||self.drawers().iter().find_map(|drawer|drawer.tab_widths(config.id)));
                let width=request.width;
                let content = widget
                    .downcast_ref::<gtk::ScrolledWindow>()
                    .and_then(|s| s.child())
                    .unwrap_or(widget);
                // Manual shrink can clip a panel below its natural
                // minimum. GTK still requires a valid measure request.
                let width = (width.round() as i32).max(content.measure(gtk::Orientation::Horizontal, -1).0);
                let (content_height, scroll) = match config.id {
                    Panel::Navigator => {
                        let (height, scroll) = self.navigator.content_measurement(width);
                        (height, Some(scroll))
                    }
                    Panel::Palettes => {
                        let (height, scroll) = self.palette_panel.content_measurement(width);
                        (height, Some(scroll))
                    }
                    Panel::Layers => {
                        let (height, scroll) = self.layer_panel.content_measurement(width);
                        (height, Some(scroll))
                    }
                    Panel::Adjustments => {
                        let (height, scroll) = self.effects.picker_content_measurement(width);
                        (height, Some(scroll))
                    }
                    _ => (
                        content.measure(gtk::Orientation::Vertical, width).1 as f32,
                        (!matches!(config.id, Panel::Color | Panel::Histogram | Panel::Waveform)
                            && self.panel_widget(config.id).is::<gtk::ScrolledWindow>())
                        .then_some(layer_ui::PanelScrollMeasurement {
                            fixed_height: 0.0,
                            unit_height: 0.0,
                        }),
                    ),
                };
                Some(layer_ui::PanelMeasurementReport {request,context:context.clone(),tab_widths,
                    body:Some(layer_ui::PanelBodyMeasurement {actual_width:width as f32,content_height,scroll})})
            })
            .collect();
        layer_ui::PanelMeasurementBatch {context,reports}
    }
    fn present_toolbars(self: &Rc<Self>) {
        let resolved = self.resolved();
        if resolved.phone.is_some() != self.zen_capy.has_css_class("phone-capy") {
            self.refresh(regions::LAYOUT | regions::BRUSH);
            return;
        }
        if !self.customization.presentation_stale(&resolved) {
            return;
        }
        let Some(layout) = self.gpu.borrow().as_ref().map(|g| g.session.state().workspace.layout.clone()) else {
            return;
        };
        self.refreshing.set(true);
        self.reconcile_layout(&layout);
        self.customization.refresh(self);
        self.refreshing.set(false);
    }
    fn reconcile_layout(self: &Rc<Self>, layout: &DockLayout) {
        let input = self.gpu.borrow().as_ref().map_or_else(|| layout.clone().into(), |g| g.session.layout_presentation_input().into_owned());
        let size = layout.header.size;
        if input.phone_presentation([self.surface.width() as f32, self.surface.height() as f32]).is_none() {
            phone::Phone::button_in_hit(&self.zen_capy, Bounds::default(), Bounds::default());
        }
        self.zen_capy.set_size_request(size.tile() as i32, size.tile() as i32);
        for variant in HeaderSize::ALL {
            let class = format!("header-{}", variant.id());
            if variant == size { self.zen_capy.add_css_class(&class); }
            else { self.zen_capy.remove_css_class(&class); }
        }
        if let Some(image) = self.zen_capy.child().and_downcast::<gtk::Image>() {
            image.set_pixel_size(size.capy_icon());
        }

        *self.surface.imp().layout.borrow_mut() = input;
        let resolved = self.resolved();
        if !self.customization.reconcile_toolbars(self, layout, &resolved) { return; }
        let stale: Vec<GroupView> = {
            let mut groups = self.groups.borrow_mut();
            let (current, stale) = std::mem::take(&mut *groups).into_iter().partition(|view: &GroupView| {
                resolved.groups.iter().any(|g| {
                    view.id == g.id
                        && (view.panels == g.panels || view.panels.len() == g.panels.len()
                            && view.panels.iter().all(|panel| g.panels.contains(panel)))
                        && view.tabs_visible == g.tabs_visible
                })
            });
            *groups = current;
            stale
        };
        let rebuilt = !stale.is_empty() || self.groups.borrow().len() != resolved.groups.len();
        let same_dividers = self
            .surface
            .imp()
            .children
            .borrow()
            .iter()
            .filter_map(|(slot, _)| {
                if let Slot::Divider(id) = slot {
                    Some(*id)
                } else {
                    None
                }
            })
            .eq(resolved.dividers.iter().map(|d| d.id));
        if stale.iter().any(|view| self.customization.expands(&view.root)) {
            self.customization.collapse_panel();
        }
        for view in &stale {
            for widget in view.panels.iter().filter_map(|panel| self.panel_view(*panel)) {
                if widget.parent().as_ref() == Some(view.stack.upcast_ref()) {
                    view.stack.remove(&widget);
                }
            }
        }
        self.surface.remove_slots(|slot| {
            matches!(slot, Slot::Group(id) if stale.iter().any(|view| view.id == id))
        });
        if rebuilt {
            let built: Vec<u32> = self.groups.borrow().iter().map(|view| view.id).collect();
            for group in resolved.groups.iter().filter(|g| !built.contains(&g.id)) {
                let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
                let root = PanelColumns::new(&column);
                root.add_css_class(&format!("column-group-{}", group.id));
                if group.floating {
                    root.add_css_class("floating-panel");
                }
                if !group.tabs_visible && group.active.kind() == PanelKind::Tiles {
                    root.add_css_class("tool-strip");
                }
                if group.tabs_visible {
                    root.add_css_class("tabbed");
                }
                root.set_overflow(gtk::Overflow::Hidden);
                let header = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                header.add_css_class("dock-tabs");
                header.set_height_request(layer_ui::TAB_BAR_HEIGHT as i32);
                let labels =
                    crate::panel_tabs::PanelTabs::new();
                let mut tabs = Vec::new();
                if group.tabs_visible {
                    for &panel in &group.panels {
                        let title = layout.panel(panel).expect("validated panel")
                            .title_localized(&self.localization());
                        let tab = self.panel_tab_button(&title, group.id, panel);
                        tab.add_css_class("flat");
                        tab.set_valign(gtk::Align::Center);
                        let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                        content.set_halign(gtk::Align::Center);
                        content.set_valign(gtk::Align::Center);
                        content.append(&gtk::Image::new());
                        let title = gtk::Label::new(None);
                        content.append(&title);
                        tab.set_child(Some(&content));
                        self.install_panel_drag(&tab, DockItem::Panel { panel });
                        self.install_context(&tab, ContextTarget::Panel { panel });
                        labels.append(&tab);
                        tabs.push((panel, tab));
                    }
                    let scroll = crate::input::pen_scroller(gtk::ScrolledWindow::builder()
                        .hscrollbar_policy(gtk::PolicyType::External)
                        .vscrollbar_policy(gtk::PolicyType::Never)
                        .hexpand(true)
                        .child(&labels)
                        .build());
                    header.append(&scroll);
                    let grip = tiles::grip(&self.localization().text(layer_ui::MessageId::DOCUMENTS_DELIVERY_DRAG_PANEL));
                    self.install_panel_drag(&header, DockItem::Group { group: group.id });
                    header.append(&crate::panel_tabs::strip_end(&grip));
                    self.install_context(&header, ContextTarget::Group { group: group.id });
                    column.append(&crate::panel_tabs::bar(&header));
                }
                let stack = gtk::Stack::new();
                stack.add_css_class("panel-body");
                stack.set_hexpand(true);
                stack.set_vexpand(true);
                stack.set_hhomogeneous(false);
                stack.set_vhomogeneous(false);
                for &panel in &group.panels {
                    let widget = self.panel_widget(panel);
                    if let Some(previous) = widget.parent().and_downcast::<gtk::Stack>() {
                        previous.remove(&widget);
                    }
                    stack.add_named(&widget, Some(&format!("{panel:?}")));
                }
                if group.panels.iter().any(|panel| panel.kind() == PanelKind::Content) {
                    let body_scroll = crate::input::pen_scroller(gtk::ScrolledWindow::builder()
                        .hscrollbar_policy(gtk::PolicyType::Never)
                        .vscrollbar_policy(gtk::PolicyType::Automatic)
                        .hexpand(true)
                        .vexpand(true)
                        .child(&stack)
                        .build());
                    column.append(&body_scroll);
                } else {
                    column.append(&stack);
                }
                if let Some(bounds) = group.footer_grip {
                    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                    footer.add_css_class("panel-footer");
                    footer.set_widget_name(&format!("panel-footer-grip-{}", group.id));
                    footer.set_height_request(bounds.height as i32);
                    let grip = tiles::grip(&self.localization().text(layer_ui::MessageId::DOCUMENTS_DELIVERY_DRAG_PANEL));
                    grip.set_hexpand(true);
                    grip.set_halign(gtk::Align::Center);
                    grip.set_valign(gtk::Align::Center);
                    footer.append(&grip);
                    self.install_panel_drag(&footer, DockItem::Group { group: group.id });
                    self.install_context(&footer, ContextTarget::Group { group: group.id });
                    column.append(&footer);
                }
                self.surface.add(Slot::Group(group.id), &root);
                self.groups.borrow_mut().push(GroupView {
                    id: group.id,
                    root,
                    panels: group.panels.clone(),
                    floating: group.floating,
                    tabs_visible: group.tabs_visible,
                    stack,
                    tabs,
                    tab_strip: labels,
                });
            }
        }
        if rebuilt || !same_dividers {
            // The pressed divider owns GTK's implicit pointer grab and resize
            // cursor. Keep it parented when collapse/expansion rebuilds panels.
            self.surface.remove_slots(|slot| {
                matches!(slot, Slot::Divider(id) if !resolved.dividers.iter().any(|d| d.id == id))
            });
            for divider in &resolved.dividers {
                let existing = self
                    .surface
                    .imp()
                    .children
                    .borrow()
                    .iter()
                    .find(|(slot, _)| *slot == Slot::Divider(divider.id))
                    .map(|(_, widget)| widget.clone());
                if let Some(handle) = existing {
                    handle.set_cursor_from_name(Some(if divider.axis == Axis::Horizontal {
                        "col-resize"
                    } else {
                        "row-resize"
                    }));
                    // Raise retained handles above newly built groups without
                    // unparenting them or breaking the ongoing pointer grab.
                    let mut children = self.surface.imp().children.borrow_mut();
                    let index = children
                        .iter()
                        .position(|(slot, _)| *slot == Slot::Divider(divider.id))
                        .unwrap();
                    let item = children.remove(index);
                    handle.insert_after(&self.surface, children.last().map(|(_, widget)| widget));
                    children.push(item);
                } else {
                    self.add_divider(divider.clone());
                }
            }
        }
        for (slot, handle) in self.surface.imp().children.borrow().iter() {
            let Slot::Divider(id) = slot else { continue };
            let Some(divider) = resolved.dividers.iter().find(|d| d.id == *id) else { continue };
            let fixed = divider.fixed;
            if fixed {
                handle.add_css_class("fixed-stack-divider");
            } else {
                handle.remove_css_class("fixed-stack-divider");
            }
            handle.set_can_target(!fixed && !handle.has_css_class("zen-hidden"));
            handle.set_focusable(!fixed);
            handle.set_tooltip_text((!fixed).then_some("Resize dock"));
            handle.set_cursor_from_name(Some(if fixed {
                "default"
            } else if divider.axis == Axis::Horizontal {
                "col-resize"
            } else {
                "row-resize"
            }));
        }
        self.surface.remove_slots(|slot| {
            matches!(slot, Slot::FloatingResize(id, _)
            if !resolved.groups.iter().any(|g| g.id == id && g.floating))
        });
        for group in resolved.groups.iter().filter(|g| g.floating) {
            for resize in &group.resize_handles {
                let slot = Slot::FloatingResize(group.id, resize.edge);
                if self
                    .surface
                    .imp()
                    .children
                    .borrow()
                    .iter()
                    .any(|(s, _)| *s == slot)
                {
                    continue;
                }
                let handle = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                handle.add_css_class("floating-panel");
                handle.set_cursor_from_name(Some(resize.edge.cursor()));
                handle.set_widget_name(&format!("floating-resize-{}-{:?}", group.id, resize.edge));
                self.register_drag(&handle, DragTarget::Resize(group.id, resize.edge));
                self.surface.add(slot, &handle);
            }
        }
        // Z-order changes retain widgets and the native pointer grab.
        self.groups
            .borrow_mut()
            .sort_by_key(|g| resolved.groups.iter().position(|r| r.id == g.id));
        for group in resolved.groups.iter().filter(|g| g.floating) {
            self.surface.raise_group(group.id);
        }
        if let Some(expansion) = self.customization.placement() {
            self.surface.raise_group(expansion.group);
        }
        for (view, group) in self.groups.borrow_mut().iter_mut().zip(&resolved.groups) {
            if view.panels != group.panels {
                view.panels.clone_from(&group.panels);
                view.tabs.sort_unstable_by_key(|(panel, _)| group.panels.iter().position(|p| p == panel));
                view.tab_strip.reorder(view.tabs.iter().map(|(_, button)| button));
            }
            view.floating = group.floating;
            if group.floating {
                view.root.add_css_class("floating-panel");
            } else {
                view.root.remove_css_class("floating-panel");
            }
            tiles::set_size_class(
                &view.root,
                group.tiles.as_ref().map_or_else(
                    || {
                        layout
                            .panel(group.active)
                            .expect("validated panel")
                            .tile_style
                    },
                    |t| t.presentation.tile_style,
                ),
                "tiles",
            );
            let name = format!("{:?}", group.active);
            if view.stack.child_by_name(&name).is_some() {
                view.stack.set_visible_child_name(&name);
            }
            for toolbar in self
                .customization
                .toolbars
                .borrow()
                .iter()
                .filter(|t| group.panels.contains(&t.id))
            {
                toolbar.strip.configure(group.axis, !group.tabs_visible);
            }
            for (panel, button) in &view.tabs {
                let config = layout.panel(*panel).expect("validated panel");
                let title = config.title_localized(&self.localization());
                let content = button.child().and_downcast::<gtk::Box>().unwrap();
                self.customization.replace_icon(self, &content, config.icon(), 16);
                let label = content.last_child().and_downcast::<gtk::Label>().unwrap();
                label.set_label(&title);
                button.set_tooltip_text(Some(&title));
                button.update_property(&[gtk::accessible::Property::Label(&title)]);
                selected(button, *panel == group.active);
            }
            view.tab_strip.set_presentations(&group.tab_presentations);
            view.tab_strip.queue_resize();
            view.tab_strip.queue_draw();
        }
        self.columns.reconcile(self, layout, &resolved, rebuilt);
        self.surface.queue_allocate();
    }
    fn present_tab_presentations(&self,resolved:&ResolvedLayout) {
        for view in self.groups.borrow().iter() {
            if let Some(group)=resolved.groups.iter().find(|group|group.id==view.id) {
                view.tab_strip.set_presentations(&group.tab_presentations);
            }
        }
    }
    fn present_column_corners(&self, resolved: &ResolvedLayout) {
        let styles: Vec<_> = resolved.groups.iter()
            .map(|group| (format!("column-group-{}", group.id), group.corner_radii))
            .chain(resolved.collapsed.iter().map(|column| (format!("column-strip-{}", column.id), column.corner_radii)))
            .chain(resolved.collapsed.iter().flat_map(|column| column.groups.iter().flat_map(|group| &group.icons)
                .enumerate().map(move |(i, icon)| (format!("column-tile-{}-{i}", column.id), icon.corner_radii))))
            .collect();
        if *self.column_corner_styles.borrow() == styles { return; }
        use std::fmt::Write;
        let mut css = String::new();
        for (class, radii) in &styles {
            write!(css, "#{} .{class} {{", self.window.widget_name()).unwrap();
            for (corner, radius) in ["nw", "ne", "se", "sw"].into_iter().zip(radii) {
                write!(css, "--panel-radius-{corner}:{}px;", radius * crate::squircle::CORNER_FIT).unwrap();
            }
            css.push('}');
        }
        self.column_corner_css.load_from_string(&css);
        *self.column_corner_styles.borrow_mut() = styles;
    }
    fn constrain_group_bodies(&self, resolved: &ResolvedLayout) {
        for view in self.groups.borrow().iter() {
            let Some(group) = resolved.groups.iter().find(|group| group.id == view.id) else { continue; };
            let minimum = if group.tiles.is_none() {
                group.min_body_height.ceil() as i32
            } else {
                -1
            };
            if view.stack.height_request() != minimum {
                view.stack.set_height_request(minimum);
            }
        }
    }
    pub(crate) fn drawers(&self) -> Vec<Rc<drawers::Drawer>> {
        std::iter::once(self.drawer.clone())
            .chain(self.columns.drawers.borrow().iter().cloned())
            .collect()
    }
    fn measure_drawer_tiles(&self) {
        self.publication.hits.borrow_mut().take();
        let mut measurements = Vec::new();
        let mut columns = Vec::new();
        for drawer in self.columns.drawers.borrow().iter() {
            drawer.tile_measurements(self, &mut measurements);
            columns.extend(drawer.measurement());
        }
        if let Some(g) = self.gpu.borrow_mut().as_mut() {
            // Measurement-only dispatch: no widget refresh during allocation.
            if let Err(error) = g
                .session
                .dispatch(UiAction::MeasureDrawerTiles { measurements })
            {
                eprintln!("Drawer measurement: {error}");
            }
            if let Err(error) = g.session.dispatch(UiAction::MeasureColumnDrawers {
                measurements: columns,
            }) {
                eprintln!("Column drawer measurement: {error}");
            }
        }
    }
    fn install_panel_drag(self: &Rc<Self>, widget: &impl IsA<gtk::Widget>, item: DockItem) {
        if matches!(item, DockItem::Tile { .. }) {
            widget.add_css_class("drag-hold");
        }
        self.register_drag(widget, DragTarget::Dock(item));
    }
    fn clear_drop(&self) {
        self.drop_hint.borrow_mut().take();
        self.surface.queue_draw();
    }
    fn tab_hits(&self) -> Vec<TabHit> {
        let mut hits: Vec<_> = self
            .groups
            .borrow()
            .iter()
            .flat_map(|g| {
                g.tabs.iter().enumerate().filter_map(|(index, (_, tab))| {
                    let b = tab.compute_bounds(&self.surface)?;
                    let clip = tab_drag::tab_clip(tab.upcast_ref(), &self.surface)?;
                    Some(TabHit {
                        group: g.id,
                        index,
                        bounds: Bounds {
                            x: b.x(),
                            y: b.y(),
                            width: b.width(),
                            height: b.height(),
                        }
                        .intersection(clip)?,
                    })
                })
            })
            .collect();
        for drawer in self.columns.drawers.borrow().iter() {
            hits.extend(drawer.tab_hits(self));
        }
        hits
    }
    fn drop_at(&self, x: f32, y: f32, item: DockItem) -> Option<DropHint> {
        self.gpu.borrow().as_ref()?.session.drop_hint(
            [self.surface.width() as f32, self.surface.height() as f32],
            [x, y],
            &self.tab_hits(),
            item,
            self.customization.placement(),
        )
    }
    fn install_drop_target(self: &Rc<Self>) {
        crate::files::drop::install(self);
        self.install_workspace_drag();
        let drop = gtk::DropTarget::new(NativeDockItem::static_type(), gdk::DragAction::MOVE);
        drop.set_preload(true);
        drop.connect_motion(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[upgrade_or]
            gdk::DragAction::empty(),
            move |drop, x, y| {
                let hint = drop
                    .value()
                    .and_then(|v| v.get::<NativeDockItem>().ok())
                    .and_then(|p| this.drop_at(x as f32, y as f32, p.0));
                let valid = hint.is_some();
                *this.drop_hint.borrow_mut() = hint;
                this.surface.queue_draw();
                if valid {
                    gdk::DragAction::MOVE
                } else {
                    gdk::DragAction::empty()
                }
            }
        ));
        drop.connect_leave(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.clear_drop()
        ));
        drop.connect_drop(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[upgrade_or]
            false,
            move |_, value, x, y| {
                this.clear_drop();
                let Ok(NativeDockItem(item)) = value.get::<NativeDockItem>() else {
                    return false;
                };
                let Some(hint) = this.drop_at(x as f32, y as f32, item) else {
                    return false;
                };
                this.dispatch(item.move_action(
                    hint.target,
                    [this.surface.width() as f32, this.surface.height() as f32],
                ));
                true
            }
        ));
        self.surface.add_controller(drop);
    }
    fn event_point(&self, controller: &impl IsA<gtk::EventController>) -> Option<[f32; 2]> {
        let (x, y) = controller.current_event()?.position()?;
        let p = crate::input::widget_point(&self.surface, x, y)?;
        Some([p.x(), p.y()])
    }
    fn add_divider(self: &Rc<Self>, divider: Divider) {
        let handle = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        handle.set_cursor_from_name(Some(if divider.axis == Axis::Horizontal {
            "col-resize"
        } else {
            "row-resize"
        }));
        handle.set_focusable(true);
        handle.set_tooltip_text(Some("Resize dock"));
        self.register_drag(&handle, DragTarget::Divider(divider.id));
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, keycode, modifiers| {
                if this
                    .interact(crate::input::key_input(
                        key,
                        keycode,
                        true,
                        modifiers,
                        false,
                        Some(divider.id),
                    ))
                    .handled
                {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        ));
        handle.add_controller(keys);
        self.surface.add(Slot::Divider(divider.id), &handle);
    }

    fn register_drag(&self, widget: &impl IsA<gtk::Widget>, target: DragTarget) {
        if !widget.has_css_class("drag-hold") && !widget.has_css_class("drag-row") { widget.add_css_class("drag-immediate"); }
        if matches!(target, DragTarget::Dock(_) | DragTarget::Header(_)) {
            widget.set_cursor_from_name(Some(if widget.has_css_class("drag-hold") || widget.has_css_class("dock-tabs") {
                "default"
            } else {
                "grab"
            }));
        }
        let mut targets = self.drag_targets.borrow_mut();
        targets.retain(|(widget, _)| widget.upgrade().is_some());
        targets.push((widget.as_ref().downgrade(), target));
    }

    pub(crate) fn register_tear(&self, widget: &impl IsA<gtk::Widget>, grab: BubbleGrab) {
        self.register_drag(widget, DragTarget::Tear(grab));
    }

    pub(crate) fn register_document_tab(&self, widget: &impl IsA<gtk::Widget>, id: u64) {
        self.register_drag(widget, DragTarget::DocumentTab(id));
    }

    pub(crate) fn begin_window_move(&self, press: &gdk::Event) {
        if let (Some(surface), Some(device), Some((x, y))) =
            (self.window.surface().and_downcast::<gdk::Toplevel>(), press.device(), press.position()) {
            self.chrome_contacts.borrow_mut().retain(|_, event| event.as_ptr() != press.as_ptr());
            self.update_zen();
            surface.begin_move(&device, 1, x, y, press.time());
        }
    }

    fn window_drag_source(&self, point: [f32; 2]) -> Option<(gtk::Widget, DragTarget)> {
        if self.header.editing.get() || self.window.is_fullscreen() || !self.header.root.can_target()
            || self.gpu.borrow().as_ref().is_none_or(|g| g.session.phone_layout().is_some()) {
            return None;
        }
        let picked = self.surface.pick(point[0] as f64, point[1] as f64, gtk::PickFlags::DEFAULT)?;
        let within = |widget: &gtk::Widget| picked == *widget || picked.is_ancestor(widget);
        let capy: &gtk::Widget = self.zen_capy.upcast_ref();
        let header: &gtk::Widget = self.header.root.upcast_ref();
        if within(capy) {
            return Some((capy.clone(), DragTarget::Window));
        }
        let local = self.surface.compute_point(header, &gtk::graphene::Point::new(point[0], point[1]))?;
        (within(header) && self.header.moves_window(&picked, [local.x(), local.y()]))
            .then(|| (header.clone(), DragTarget::Window))
    }

    fn tear_grab(&self, target: DragTarget) -> Option<(BubbleGrab, bool)> {
        match target {
            DragTarget::Tear(grab) => Some((grab, true)),
            DragTarget::Dock(DockItem::Tile { panel, tile }) => {
                let layout = self.surface.imp().layout.borrow();
                let control = layout.panel(panel).ok()?.tiles().iter().find(|t| t.id == tile)?.control;
                BubbleSource::for_control(control)
                    .map(|_| (BubbleGrab::Tile { panel, tile }, BubbleSource::tears_without_hold(control)))
            }
            _ => None,
        }
    }

    fn within_source(&self, source: &gtk::Widget, point: [f32; 2]) -> bool {
        let surface: gtk::Widget = self.surface.clone().upcast();
        let mut slot = source.clone();
        while let Some(parent) = slot.parent().filter(|p| *p != surface) {
            slot = parent;
        }
        slot.compute_bounds(&self.surface)
            .is_some_and(|b| b.contains_point(&gtk::graphene::Point::new(point[0], point[1])))
    }

    fn drag_target_at(&self, point: [f32; 2]) -> Option<DragTarget> {
        self.drag_source_at(point).map(|(_, target)| target)
    }

    fn drag_source_at(&self, point: [f32; 2]) -> Option<(gtk::Widget, DragTarget)> {
        let mut picked =
            self.surface
                .pick(point[0] as f64, point[1] as f64, gtk::PickFlags::DEFAULT);
        while let Some(widget) = picked {
            if widget.has_css_class("catalog-add") {
                return None;
            }
            if let Some(target) = self
                .drag_targets
                .borrow()
                .iter()
                .rev()
                .find_map(|(w, target)| (w.upgrade().as_ref() == Some(&widget)).then_some(*target))
            {
                if matches!(target, DragTarget::Header(_)) && !self.header.editing.get() {
                    return None;
                }
                if self.header.editing.get() && !matches!(target, DragTarget::Header(_)) {
                    return None;
                }
                if matches!(target, DragTarget::DocumentTab(_)) && !self.documents.accepts_drag(self) {
                    return None;
                }
                return Some((widget, target));
            }
            picked = widget.parent();
        }
        self.window_drag_source(point)
    }

    // Every input reaches Rust. workspace_update retains models by revision and
    // replaces only pending presentation on GTK's frame clock (see module).
    fn dispatch_drag(self: &Rc<Self>, target: DragTarget, phase: ContactPhase, position: [f32; 2]) {
        #[cfg(test)]
        let start = std::time::Instant::now();
        if matches!(target, DragTarget::Divider(_) | DragTarget::Resize(_, _) | DragTarget::Edge(..)) {
            self.color_panel.set_resizing(matches!(phase, ContactPhase::Down | ContactPhase::Move));
        }
        if let DragTarget::Edge(id, _) = target {
            self.edge_input(id, phase, PointerKind::Mouse, EdgeContact::Free, position);
            return;
        }
        let tabs = if matches!(target, DragTarget::Dock(_)) {
            if phase != ContactPhase::Move || self.publication.hits.borrow().is_none() {
                *self.publication.hits.borrow_mut() = Some(self.tab_hits().into());
            }
            self.publication.hits.borrow().clone().unwrap_or_default()
        } else {
            Default::default()
        };
        if phase == ContactPhase::Up && matches!(target, DragTarget::Dock(_)) {
            self.measure_panels();
        }
        if let Some(action) = target.action(
            phase,
            position,
            [self.surface.width() as f32, self.surface.height() as f32],
            tabs,
        ) {
            self.dispatch(action);
        }
        #[cfg(test)]
        if phase == ContactPhase::Move {
            self.publication
                .inputs
                .borrow_mut()
                .push(start.elapsed().as_secs_f64() * 1000.);
        }
    }

    fn set_drag_cursor(&self, drag: &mut NativeWorkspaceDrag, name: &str) {
        let Some(device) = &drag.device else {
            return;
        };
        // Remember the original cursor once, across armed and dragging states.
        if drag.cursor.is_none() {
            let widget = self
                .surface
                .pick(
                    drag.origin[0] as f64,
                    drag.origin[1] as f64,
                    gtk::PickFlags::DEFAULT,
                )
                .unwrap_or_else(|| drag.source.clone());
            drag.cursor = Some((widget.clone(), widget.cursor()));
        }
        if let Some((widget, _)) = &drag.cursor
            && widget.cursor().and_then(|cursor| cursor.name()).as_deref() != Some(name)
        {
            widget.set_cursor_from_name(Some(name));
        }
        if let Some(surface) = self.window.surface()
            && surface
                .device_cursor(device)
                .and_then(|cursor| cursor.name())
                .as_deref()
                != Some(name)
            && let Some(cursor) = gdk::Cursor::from_name(name, None)
        {
            // The pressed widget may be unparented by a tab tear-off. Keep
            // feedback on the originating mouse/pen throughout that gesture.
            surface.set_device_cursor(device, &cursor);
        }
    }

    fn restore_drag_cursor(&self, drag: &NativeWorkspaceDrag) {
        if drag.cursor.is_none() {
            return;
        }
        if let Some((widget, cursor)) = &drag.cursor {
            widget.set_cursor(cursor.as_ref());
        }
        if let Some(device) = &drag.device {
            self.resolve_device_cursor(device, gtk::graphene::Point::new(drag.point[0], drag.point[1]));
        }
    }

    pub(super) fn resolve_device_cursor(&self, device: &gdk::Device, point: gtk::graphene::Point) {
        let mut picked = self.surface.pick(
            point.x() as f64,
            point.y() as f64,
            gtk::PickFlags::DEFAULT,
        );
        let mut cursor = None;
        while let Some(widget) = picked {
            cursor = widget.cursor();
            if cursor.is_some() {
                break;
            }
            picked = widget.parent();
        }
        if let Some(surface) = self.window.surface()
            && let Some(cursor) = cursor.or_else(|| gdk::Cursor::from_name("default", None))
        {
            surface.set_device_cursor(device, &cursor);
        }
    }

    fn reset_drag_recognizers(&self, drag: &NativeWorkspaceDrag) {
        // The stable controller consumes release. Reset native click/hold
        // recognizers so cancellation cannot leave a timer or a stale click.
        let mut picked = self
            .surface
            .pick(
                drag.origin[0] as f64,
                drag.origin[1] as f64,
                gtk::PickFlags::DEFAULT,
            )
            .or_else(|| Some(drag.source.clone()));
        while let Some(widget) = picked {
            let controllers = widget.observe_controllers();
            for i in 0..controllers.n_items() {
                if let Some(gesture) = controllers.item(i).and_downcast::<gtk::Gesture>() {
                    gesture.reset();
                }
            }
            if &widget == self.surface.upcast_ref::<gtk::Widget>() {
                break;
            }
            picked = widget.parent();
        }
    }

    fn workspace_drag_input(
        self: &Rc<Self>,
        phase: ContactPhase,
        point: [f32; 2],
        sequence: Option<gdk::EventSequence>,
    ) -> bool {
        if phase!=ContactPhase::Cancel {
            let invalidated=self.workspace_drag.borrow().as_ref().filter(|drag|
                matches!(drag.target,DragTarget::Header(_) | DragTarget::Divider(_) | DragTarget::Resize(..) | DragTarget::DocumentTab(_))
                    && (!drag.source.is_ancestor(&self.surface) || drag.source.parent()!=drag.parent
                        || matches!(drag.target,DragTarget::DocumentTab(_)) && !self.documents.slide_current())).cloned();
            if let Some(drag)=invalidated {
                let handled=self.workspace_drag_input(ContactPhase::Cancel,drag.point,drag.sequence);
                if phase!=ContactPhase::Down {return handled;}
            }
        }
        if phase == ContactPhase::Down {
            if self.workspace_drag.borrow().is_none()
                && let Some((source, target)) = self.drag_source_at(point)
            {
                let tear = self.tear_grab(target);
                let drag = NativeWorkspaceDrag {
                    target,
                    origin: point,
                    point,
                    started: false,
                    held: false,
                    context: false,
                    wait_for_hold: source.has_css_class("drag-hold") || matches!(target, DragTarget::Tear(_)),
                    tear: tear.map(|(grab, _)| grab),
                    pull: tear.is_some_and(|(_, pull)| pull),
                    tearing: false,
                    parent: source.parent(),
                    source,
                    sequence,
                    device: self
                        .surface
                        .display()
                        .default_seat()
                        .and_then(|seat| seat.pointer()),
                    press: None,
                    cursor: None,
                    tab: None,
                    tab_grab: None,
                };
                *self.workspace_drag.borrow_mut() = Some(drag);
            }
            return false;
        }
        let Some(mut drag) = self
            .workspace_drag
            .borrow()
            .clone()
            .filter(|d| d.sequence == sequence)
        else {
            return false;
        };
        if matches!(phase, ContactPhase::Up | ContactPhase::Cancel) {
            self.workspace_drag.borrow_mut().take();
            if phase == ContactPhase::Cancel || drag.held {
                self.reset_drag_recognizers(&drag);
            }
            self.clear_tab_slide(&mut drag);
            if drag.started {
                if let Some(grab) = drag.tear.filter(|_| drag.tearing) {
                    self.bubbles.drag(self, grab, phase, point);
                } else if matches!(drag.target, DragTarget::Header(_)) {
                    self.dragging.set(false);
                    self.header
                        .finish_drag(self, point, phase == ContactPhase::Cancel);
                    self.header.clear_drop();
                } else if let DragTarget::DocumentTab(id) = drag.target {
                    let before = (phase == ContactPhase::Up).then(|| self.documents.drop_at(point)).flatten();
                    self.documents.cancel_drag();
                    if let Some(before) = before {
                        self.documents.model.borrow_mut().reorder(id, before);
                    }
                    self.documents.refresh(self);
                } else if let DragTarget::Dock(item @ DockItem::Tile { .. }) = drag.target {
                    self.dragging.set(false);
                    if phase == ContactPhase::Up
                        && let Some(hint) = self.drop_at(point[0], point[1], item)
                    {
                        self.dispatch(item.move_action(
                            hint.target,
                            [self.surface.width() as f32, self.surface.height() as f32],
                        ));
                    } else if phase == ContactPhase::Up
                        && let Some(grab) = drag.tear
                        && !self.within_source(&drag.source, point)
                        && self.bubbles.drag(self, grab, ContactPhase::Down, point)
                    {
                        self.bubbles.drag(self, grab, ContactPhase::Up, point);
                    }
                } else {
                    self.dispatch_drag(drag.target, phase, point);
                }
            } else if drag.context {
                if phase == ContactPhase::Cancel {
                    self.dismiss_context();
                } else {
                    self.finish_context_hold();
                }
            }
            drag.point = point;
            self.restore_drag_cursor(&drag);
            self.clear_drop();
            self.update_zen();
            return drag.started || drag.held || drag.context;
        }
        if !drag.started {
            if !drag.source.is_ancestor(&self.surface) || drag.source.parent() != drag.parent {
                self.workspace_drag.borrow_mut().take();
                drag.point = point;
                self.restore_drag_cursor(&drag);
                self.dismiss_context();
                return false;
            }
            let recognized = self.surface.drag_check_threshold(
                drag.origin[0] as i32,
                drag.origin[1] as i32,
                point[0] as i32,
                point[1] as i32,
            );
            if !recognized {
                return false;
            }
            let delta = [point[0] - drag.origin[0], point[1] - drag.origin[1]];
            if !drag.held && (drag.target == DragTarget::Window
                || matches!(drag.target, DragTarget::DocumentTab(_)) && layer_ui::tab_drag_moves_window(delta))
            {
                self.workspace_drag.borrow_mut().take();
                self.dismiss_context();
                self.reset_drag_recognizers(&drag);
                self.restore_drag_cursor(&drag);
                if let Some(press) = &drag.press {
                    self.begin_window_move(press);
                }
                return true;
            }
            if drag.target == DragTarget::Window {
                return false;
            }
            if drag.wait_for_hold && !drag.held {
                let Some(grab) = drag.tear.filter(|_| drag.pull) else {
                    self.workspace_drag.borrow_mut().take();
                    return false;
                };
                if self.within_source(&drag.source, point) {
                    return false;
                }
                self.dismiss_context();
                self.reset_drag_recognizers(&drag);
                drag.started = true;
                drag.tearing = true;
                drag.point = point;
                *self.workspace_drag.borrow_mut() = Some(drag.clone());
                if !self.bubbles.drag(self, grab, ContactPhase::Down, point) {
                    self.workspace_drag.borrow_mut().take();
                }
                return true;
            }
            self.dismiss_context();
            self.reset_drag_recognizers(&drag);
            drag.started = true;
            if matches!(
                drag.target,
                DragTarget::Dock(DockItem::Tile { .. }) | DragTarget::Header(_)
            ) {
                self.dragging.set(true);
            }
            if let DragTarget::Header(source) = drag.target
                && !self
                    .header
                    .start_drag(self, source, drag.origin, &drag.source)
            {
                self.workspace_drag.borrow_mut().take();
                self.dragging.set(false);
                self.restore_drag_cursor(&drag);
                return false;
            }
            self.grab_tab_slide(&mut drag);
            self.start_tab_slide(&mut drag);
            if matches!(drag.target, DragTarget::Dock(_) | DragTarget::Header(_)) {
                self.set_drag_cursor(&mut drag, "grabbing");
            }
            *self.workspace_drag.borrow_mut() = Some(drag.clone());
            if let DragTarget::DocumentTab(id) = drag.target {
                self.documents.begin_slide(self, id, drag.origin);
            } else if !matches!(
                drag.target,
                DragTarget::Dock(DockItem::Tile { .. }) | DragTarget::Header(_)
            ) {
                self.dispatch_drag(drag.target, ContactPhase::Down, drag.origin);
            }
            if let Some(tab) = &drag.tab
                && let Some(gpu) = self.gpu.borrow_mut().as_mut()
            {
                gpu.session.begin_tab_drag(&tab.hits, tab.clip);
            }
        }
        drag.point = point;
        *self.workspace_drag.borrow_mut() = Some(drag.clone());
        if let Some(grab) = drag.tear.filter(|_| drag.tearing) {
            self.bubbles.drag(self, grab, ContactPhase::Move, point);
            return true;
        }
        if let DragTarget::DocumentTab(_) = drag.target {
            self.documents.slide_to(point);
        } else if !matches!(
            drag.target,
            DragTarget::Dock(DockItem::Tile { .. }) | DragTarget::Header(_)
        ) {
            self.dispatch_drag(drag.target, ContactPhase::Move, point);
            if let DragTarget::Edge(_, cursor) = drag.target {
                self.set_drag_cursor(&mut drag, cursor);
            }
        }
        if let DragTarget::Dock(item) = drag.target {
            if matches!(item, DockItem::Tile { .. }) {
                *self.drop_hint.borrow_mut() = self.drop_at(point[0], point[1], item);
                self.surface.queue_draw();
            }
            self.set_drag_cursor(&mut drag, "grabbing");
        }
        if matches!(drag.target, DragTarget::Header(_)) {
            self.header.drag_motion(self, point);
            self.set_drag_cursor(&mut drag, "grabbing");
        }
        true
    }

    fn handle_double_press_action(&self, point: [f32; 2], kind: PointerKind) -> Option<(DragTarget, UiAction)> {
        let viewport = [self.surface.width() as f32, self.surface.height() as f32];
        if let Some(column) = self.columns.background_at(self, point) {
            return self
                .resolved()
                .collapsed
                .iter()
                .find(|c| c.id == column)
                .map(|c| (DragTarget::Dock(DockItem::Column { column }), c.expand_action()));
        }
        match self.drag_target_at(point) {
            Some(DragTarget::Divider(id))
                if self
                    .resolved()
                    .dividers
                    .iter()
                    .any(|d| d.id == id && d.owner_side.is_some() && d.axis == layer_ui::Axis::Horizontal) =>
            {
                Some((DragTarget::Divider(id), UiAction::ResetColumnWidth { id, viewport }))
            }
            Some(DragTarget::Dock(item)) => self
                .surface
                .imp()
                .layout
                .borrow()
                .panel_handle_target(item)
                .map(|group| (DragTarget::Dock(DockItem::Group { group }), UiAction::DoubleClickPanelHandle { group, viewport })),
            None if self.edge_reset_contact(point) == Some(EdgeContact::Free) => {
                let id = self.resolved().edge_reset_at(point, kind)?;
                Some((DragTarget::Divider(id), UiAction::ResetColumnWidth { id, viewport }))
            }
            _ => None,
        }
    }

    fn install_workspace_drag(self: &Rc<Self>) {
        let column_click = Rc::new(Cell::new(None::<(DragTarget, i32)>));
        let click = gtk::GestureClick::new();
        click.set_name(Some("panel-handle-double-click"));
        click.set_button(1);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        click.connect_stopped(glib::clone!(#[strong] column_click, move |_| column_click.set(None)));
        click.connect_pressed(glib::clone!(
            #[weak(rename_to = w)]
            self,
            #[strong]
            column_click,
            move |gesture, count, x, y| {
                let point = [x as f32, y as f32];
                let Some(event) = gesture.current_event() else { return };
                let kind = crate::input::pointer_kind(&event);
                let Some((target, action)) = w.handle_double_press_action(point, kind) else {
                    column_click.set(None);
                    return;
                };
                let previous = column_click.replace(Some((target, count)));
                if matches!(target, DragTarget::Dock(_)) || w.drag_target_at(point) == Some(target) {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                }
                if !previous.is_some_and(|(last, presses)| last == target && count > 1 && count == presses + 1) { return; }
                gesture.set_state(gtk::EventSequenceState::Claimed);
                column_click.set(None);
                w.workspace_drag.borrow_mut().take();
                let sequence = (event.event_type() == gdk::EventType::TouchBegin).then(|| event.event_sequence());
                w.edge_grab_release(ContactPhase::Cancel, point, &sequence);
                w.dispatch(action);
            }
        ));
        self.surface.add_controller(click);
        // A window-surface event stream survives unparenting the pressed tab.
        // GtkGestureDrag cancels that sequence when tear-off rebuilds its group.
        // Native widgets keep clicks until pickup is eligible and crosses slop.
        let pointer = gtk::EventControllerLegacy::new();
        pointer.set_name(Some("workspace-drag"));
        pointer.set_propagation_phase(gtk::PropagationPhase::Capture);
        pointer.connect_event(glib::clone!(
            #[weak(rename_to = w)]
            self,
            #[strong]
            column_click,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |controller, event| {
                if matches!(event.event_type(), gdk::EventType::MotionNotify | gdk::EventType::ButtonPress
                    | gdk::EventType::ButtonRelease | gdk::EventType::TouchBegin | gdk::EventType::TouchUpdate
                    | gdk::EventType::TouchEnd | gdk::EventType::TouchCancel | gdk::EventType::Scroll
                    | gdk::EventType::KeyPress | gdk::EventType::KeyRelease)
                    && let Some(gpu) = w.gpu.borrow_mut().as_mut() {
                    layer_render::CanvasRenderer::shader_input(gpu.session.renderer_mut());
                }
                let (phase, touch) = match event.event_type() {
                    gdk::EventType::ButtonPress | gdk::EventType::ButtonRelease => {
                        if event
                            .downcast_ref::<gdk::ButtonEvent>()
                            .is_none_or(|e| e.button() != 1)
                        {
                            return glib::Propagation::Proceed;
                        }
                        (
                            if event.event_type() == gdk::EventType::ButtonPress {
                                ContactPhase::Down
                            } else {
                                ContactPhase::Up
                            },
                            false,
                        )
                    }
                    gdk::EventType::MotionNotify => (ContactPhase::Move, false),
                    gdk::EventType::TouchBegin => (ContactPhase::Down, true),
                    gdk::EventType::TouchUpdate => (ContactPhase::Move, true),
                    gdk::EventType::TouchEnd => (ContactPhase::Up, true),
                    gdk::EventType::TouchCancel => (ContactPhase::Cancel, true),
                    _ => return glib::Propagation::Proceed,
                };
                let sequence = touch.then(|| event.event_sequence());
                let point = w
                    .event_point(controller)
                    .or_else(|| w.workspace_drag.borrow().as_ref().map(|d| d.point));
                if phase == ContactPhase::Down
                    && let Some(point) = point
                    && let Some(focus) = gtk::prelude::GtkWindowExt::focus(&w.window)
                    && let Some(number) = focus.ancestor(crate::number_control::NumberControl::static_type())
                        .and_downcast::<crate::number_control::NumberControl>()
                    && !w.surface.pick(point[0] as f64, point[1] as f64, gtk::PickFlags::DEFAULT)
                        .is_some_and(|picked| picked == focus || picked.is_ancestor(&focus)
                            || focus.parent().is_some_and(|entry| picked == entry || picked.is_ancestor(&entry)))
                    && number.dismiss_toolbar_edit()
                {
                    gtk::prelude::GtkWindowExt::set_focus(&w.window, None::<&gtk::Widget>);
                }
                let starting = phase == ContactPhase::Down && w.workspace_drag.borrow().is_none();
                let handled = phase == ContactPhase::Move && point.is_some_and(|point| w.edge_grab_motion(event, point, sequence.clone()))
                    || point.is_some_and(|point| w.workspace_drag_input(phase, point, sequence.clone()));
                if starting && let Some(drag) = w.workspace_drag.borrow_mut().as_mut() {
                    // A tablet has its own GDK device; touch has no cursor.
                    drag.device = if touch { None } else { event.device() };
                    drag.press = Some(event.clone());
                    if drag.source.has_css_class("drag-row") {
                        drag.wait_for_hold = touch
                            || event.device_tool().is_some()
                            || event.device().is_some_and(|d| {
                                matches!(
                                    d.source(),
                                    gdk::InputSource::Touchscreen | gdk::InputSource::Pen
                                )
                            });
                    }
                }
                match (phase, point) {
                    (ContactPhase::Down, Some(point)) => w.edge_grab_press(event, point, sequence, starting),
                    (ContactPhase::Up | ContactPhase::Cancel, Some(point)) => w.edge_grab_release(phase, point, &sequence),
                    _ => {}
                }
                if handled {
                    column_click.set(None);
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        ));
        self.surface.add_controller(pointer);
    }
}

fn margins(widget: &impl IsA<gtk::Widget>, value: i32) {
    widget.set_margin_start(value);
    widget.set_margin_end(value);
    widget.set_margin_top(value);
    widget.set_margin_bottom(value);
}
pub(crate) fn scroll(child: &impl IsA<gtk::Widget>) -> gtk::Widget {
    crate::input::pen_scroller(gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .child(child)
        .build())
        .upcast()
}
pub(crate) fn selected(widget: &impl IsA<gtk::Widget>, selected: bool) {
    if selected {
        widget.add_css_class("selected-tool");
    } else {
        widget.remove_css_class("selected-tool");
    }
}
#[cfg(test)]
#[path = "tests.rs"]
pub(crate) mod tests;
#[cfg(test)]
#[path = "workspace_allocation_tests.rs"]
mod allocation_tests;
