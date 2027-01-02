use std::sync::Arc;
use accesskit::NodeId;
use ctk_scene::{CursorIcon, GlassMode};
use layer_ui::{
    Bounds, ColumnDrawerMeasurement, ContentDrawer, DrawerAnchor,
    DrawerPlacement, Panel, UiAction, UiSnapshot,
};
use layer_ui_kit::components::surface::{
    DockTabFrame, DrawerContentMeasure, DrawerShellHit, DrawerSurfaceGeometry, PanelShellNode, PhoneDrawerRects,
    PhoneDrawerScrollMode, dock_tab_strip_rect, drawer_column_divider,
    drawer_panel_bodies, drawer_surface_clipped, paint_drawer_columns, panel_grip,
    phone_drawer_panel_bodies,
};
use layer_ui_kit::{
    CAPY_METRICS,
};
use crate::{
    a11y::{COLUMN_DRAWER_BASE, TOOL_DRAWER_NODE_ID, WORKSPACE_CONTAINER_NODE_ID, quick_menu_drawer_node_id},
    hit::{ComponentKey, DrawerId, PanelSlot},
    host::HostState,
    panel_ctx::paint_mounted_panel,
    panels::color::hdr_paint,
    property_nodes::PropertyTarget,
    retained::CapyPaintCtx,
    workspace::{DockTabMount, MountedDockSurface, WorkspacePart, compose_surface, paint_mounted_tabs},
};

pub(crate) fn quick_menu_focus_scope() -> ctk::FocusScopeId {
    ctk::FocusScopeId::popover(quick_menu_drawer_node_id().0)
}

pub(crate) fn quick_menu_initial_focus(
    entries: &[ctk::FocusEntry],
    drawer: Option<&ContentDrawer>,
) -> Option<accesskit::NodeId> {
    let scope = quick_menu_focus_scope();
    let is_tab = |node: accesskit::NodeId| {
        drawer.and_then(|d| d.tabs.as_ref()).is_some_and(|tabs| {
            tabs.panels
                .iter()
                .any(|&panel| crate::a11y::panel_tab_node_id(tabs.group, panel) == node)
        })
    };
    entries
        .iter()
        .find(|e| e.scope == scope && !is_tab(e.node))
        .map(|e| e.node)
        .or_else(|| {
            drawer.and_then(|d| d.tabs.as_ref()).and_then(|tabs| {
                let id = crate::a11y::panel_tab_node_id(tabs.group, tabs.active);
                entries.iter().any(|e| e.scope == scope && e.node == id).then_some(id)
            })
        })
        .or_else(|| entries.iter().find(|e| e.scope == scope).map(|e| e.node))
}

pub(crate) fn all_drawers(snap: &UiSnapshot) -> impl Iterator<Item = &ContentDrawer> + Clone {
    snap.customization
        .quick_menu
        .iter()
        .chain(snap.customization.drawer.iter())
        .chain(snap.customization.column_drawers.iter())
}
pub(crate) fn open_reveal_align(phone: bool) -> ctk::widget::RevealAlign {
    if phone { ctk::widget::RevealAlign::Center } else { ctk::widget::RevealAlign::Nearest }
}
pub(crate) fn find_drawer(snap: &UiSnapshot, id: DrawerId) -> Option<&ContentDrawer> {
    all_drawers(snap).find(|d| DrawerId::from_anchor(d.anchor) == id)
}
pub(crate) fn with_content_measure<R>(snap: &UiSnapshot, f: impl FnOnce(DrawerContentMeasure<'_>) -> R) -> R {
    let measure = |panel, width, metrics: &layer_ui_kit::CapyMetrics| crate::panels::measure_panel(snap, panel, width, metrics);
    let theme = std::cell::OnceCell::new();
    let tab_widths = |panel| {
        let theme = theme.get_or_init(layer_ui_kit::CapyTheme::dark_default);
        let (label, _) = snap.layout.workspace.layout.panel_label_icon(panel, &snap.settings.localization);
        layer_ui_kit::components::surface::dock_tab_widths(theme, &label)
    };
    f(DrawerContentMeasure {
        properties: Some(&snap.document.layer_properties),
        palette_cells: Some(snap.brush.color_library.active_palette().swatches.len() + 1),
        palette_history_expanded: false,
        drawer_picker: snap.brush_settings.as_deref().and_then(|v| v.drawer_picker.as_deref()),
        panel_measure: Some(&measure),
        tab_widths: snap.customization.quick_menu.is_some().then_some(&tab_widths as _),
        customization: Some(&snap.customization),
    })
}
pub use layer_ui_kit::components::surface::resolve_drawer_placement;
pub fn measure_column_drawers_action(snapshot: &UiSnapshot, viewport: [f32; 2]) -> UiAction {
    let measurements = snapshot.customization.column_drawers.iter().filter_map(|drawer| {
        let DrawerAnchor::Column { group, .. } = drawer.anchor else { return None };
        let b = with_content_measure(snapshot, |content| {
            resolve_drawer_placement(
                drawer,
                &snapshot.layout_input,
                viewport,
                hdr_paint(snapshot),
                &CAPY_METRICS,
                content,
            )
        })?
        .bounds;
        let ok = [b.x, b.y, b.width, b.height].into_iter().all(f32::is_finite);
        (ok && b.width > 0.0 && b.height > 0.0).then_some(ColumnDrawerMeasurement { group, bounds: b })
    }).collect();
    UiAction::MeasureColumnDrawers { measurements }
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct DrawerSwipe { swipe: ctk::DirectSwipe<(DrawerId, Panel)>, press: ctk::PressId, travel: f32 }
impl DrawerSwipe {
    pub(crate) fn press(id: DrawerId, panel: Panel, press: ctk::PressId, origin: f32, inward: f32, device_ns: u64, now_ns: u64) -> Self {
        Self { swipe: ctk::DirectSwipe::press((id, panel), origin, inward, 0.0, device_ns, now_ns), press, travel: f32::MAX }
    }
    pub(crate) fn id(&self) -> DrawerId { self.swipe.payload.0 }
    pub(crate) fn panel(&self) -> Panel { self.swipe.payload.1 }
    fn spec(&self) -> ctk::SettleSpec {
        ctk::SettleSpec { free: [0.0, self.travel], below: ctk::settle::Zone::Locked, above: ctk::settle::Zone::Locked, detents: Vec::new(),
            snaps: ctk::SnapPoints::Points(vec![0.0, self.travel]), spring: CAPY_METRICS.motion.navigation, fling_velocity: self.travel * 0.5, first_stop_fling: ctk::FirstStopFling::Ordinary, no_overshoot: false }
    }
    pub(crate) fn drag(&mut self, x: f32, device_ns: u64, now_ns: u64, reduced: bool) { let s = self.spec(); self.swipe.drag(&s, x, device_ns, now_ns, reduced); }
    pub(crate) fn release(&mut self, x: Option<f32>, device_ns: u64, now_ns: u64, reduced: bool) -> bool { let s = self.spec(); self.swipe.release(&s, x, device_ns, now_ns, reduced).unwrap_or(0.0) > 0.0 }
    pub(crate) fn held(&self) -> bool { self.swipe.is_held() }
    pub(crate) fn press_id(&self) -> ctk::PressId { self.press }
    pub(crate) fn is_owned_by(&self, ev: &ctk::PointerEvent) -> bool { self.held() && ev.belongs_to(self.press) }
    pub(crate) fn placed(&self) -> bool { self.travel < f32::MAX }
    pub(crate) fn settling(&self, now_ns: u64) -> bool { self.swipe.settling(now_ns) }
    fn progress(&self, now_ns: u64) -> f32 { (self.swipe.position(now_ns) / self.travel.max(1.0)).clamp(0.0, 1.0) }
}

fn drawer_travel(target: &DrawerPlacement) -> f32 {
    let (open, closed) = (target.bounds, target.closed_bounds());
    (open.x - closed.x).abs().max((open.x + open.width - closed.x - closed.width).abs()).max(1.0)
}

#[derive(Clone, Copy, Debug)]
enum DrawerMotion { Fade(ctk::PopupFade), Swipe }

#[derive(Clone)]
pub(crate) struct DrawerTransition {
    motion: DrawerMotion,
    pub(crate) retiring: Option<Arc<UiSnapshot>>,
}

impl DrawerTransition {
    fn follows_swipe(&self) -> bool { matches!(self.motion, DrawerMotion::Swipe) }

    fn entrance(&self) -> Option<ctk::PopupFade> {
        match self.motion {
            DrawerMotion::Fade(fade) if self.retiring.is_none() => Some(fade),
            _ => None,
        }
    }

    fn swipe_bounds(&self, target: &DrawerPlacement, swipe: Option<&DrawerSwipe>, now_ns: u64) -> Bounds {
        match swipe {
            Some(swipe) => target.bounds.interpolate_from(target.closed_bounds(), swipe.progress(now_ns)),
            None if self.retiring.is_some() => target.closed_bounds(),
            None => target.bounds,
        }
    }

    fn step(&mut self, swipe: Option<&DrawerSwipe>, now_ns: u64) -> bool {
        match &mut self.motion {
            DrawerMotion::Fade(fade) => fade.step(now_ns),
            DrawerMotion::Swipe => swipe.is_some_and(|swipe| swipe.held() || swipe.settling(now_ns)),
        }
    }
}

pub(crate) fn sync_drawer_transitions(state: &mut HostState, next: &UiSnapshot, now_ns: u64) {
    let previous = state.snapshot.clone().filter(|s| s.layout.workspace_id == next.layout.workspace_id);
    let reduced = state.motion.reduced_motion();
    let menu = CAPY_METRICS.motion.popup();
    let torn_away = next.workspace_update.drag.is_some();
    let viewport = state.last_viewport;
    let swiped = state.drawer_swipe.map(|swipe| swipe.id());
    let shown_in = |snap: &UiSnapshot, drawer: &ContentDrawer| find_drawer(snap, DrawerId::from_anchor(drawer.anchor)).is_some();
    let docked = |drawer: &&ContentDrawer| DrawerId::from_anchor(drawer.anchor) != DrawerId::Phone;
    let closed: Vec<_> = previous.iter().flat_map(|snap| all_drawers(snap).filter(docked).filter(|d| !shown_in(next, d))).collect();
    let opened: Vec<_> = all_drawers(next).filter(docked).filter(|d| !previous.as_deref().is_some_and(|snap| shown_in(snap, d))).collect();
    let switched = !closed.is_empty() && !opened.is_empty();
    for drawer in closed {
        let id = DrawerId::from_anchor(drawer.anchor);
        let detached_brush = drawer.is_brush() && next.brush_settings.as_ref().is_some_and(|view| !view.anchored);
        let motion = if switched || torn_away || detached_brush || id == DrawerId::QuickMenu { None }
            else if swiped == Some(id) { Some(DrawerMotion::Swipe) }
            else { ctk::PopupFade::exit(menu, reduced, state.drawer_transitions.get(&id).and_then(DrawerTransition::entrance)).map(DrawerMotion::Fade) };
        match motion {
            Some(motion) => { state.drawer_transitions.insert(id, DrawerTransition { motion, retiring: previous.clone() }); }
            None => { state.drawer_transitions.remove(&id); }
        }
    }
    for drawer in opened {
        let id = DrawerId::from_anchor(drawer.anchor);
        let motion = if swiped == Some(id) {
            with_content_measure(next, |content| resolve_drawer_placement(drawer, &next.layout_input, viewport, hdr_paint(next), &CAPY_METRICS, content))
                .zip(state.drawer_swipe.as_mut()).map(|(target, swipe)| { swipe.travel = drawer_travel(&target); DrawerMotion::Swipe })
        } else if switched { None } else { ctk::PopupFade::enter(menu, reduced, now_ns).map(DrawerMotion::Fade) };
        match motion {
            Some(motion) => { state.drawer_transitions.insert(id, DrawerTransition { motion, retiring: None }); }
            None => { state.drawer_transitions.remove(&id); }
        }
    }
}

pub(crate) fn settle_drawer_transitions(state: &mut HostState, now_ns: u64) -> bool {
    let swipe = state.drawer_swipe;
    let running = state.drawer_transitions.len();
    state.drawer_transitions.retain(|id, transition| transition.step(swipe.filter(|swipe| swipe.id() == *id).as_ref(), now_ns));
    if swipe.is_some_and(|swipe| !swipe.held() && !swipe.settling(now_ns)) { state.drawer_swipe = None; }
    state.drawer_transitions.len() != running
}

pub(crate) struct PresentedDrawer {
    pub anchor: DrawerAnchor,
    placement: DrawerPlacement,
    geometry: DrawerSurfaceGeometry,
    fade: Option<(f32, [f32; 2], [f32; 2])>,
    closing: bool,
}

impl PresentedDrawer {
    pub fn outline(&self) -> (layer_ui::Bounds, Option<layer_ui::Bounds>) {
        (self.placement.bounds, self.placement.connection().map(|connection| connection.bounds))
    }
    pub fn source(&self) -> Option<layer_ui::DrawerSource> {
        self.geometry.connection.filter(|_| !self.closing).map(|_| layer_ui::DrawerSource { anchor: self.placement.anchor, direction: self.placement.direction })
    }
}

pub(crate) fn presented_drawers(state: &HostState, next: Option<&UiSnapshot>, layout: Option<&layer_ui::DockLayout>,
    viewport: [f32; 2], scale: f32, now_ns: u64) -> Vec<PresentedDrawer> {
    let Some(next) = next else { return Vec::new() };
    let current = next.layout_input.with_layout(layout.unwrap_or(&next.layout.workspace.layout));
    let retiring = state.drawer_transitions.iter().filter_map(|(id, transition)| {
        let previous = transition.retiring.as_deref()?;
        Some((
            find_drawer(previous, *id)?,
            previous.layout_input.with_layout(&previous.layout.workspace.layout),
            hdr_paint(previous),
            previous,
        ))
    });
    all_drawers(next)
        .map(|drawer| (drawer, current.clone(), hdr_paint(next), next))
        .chain(retiring)
        .filter_map(|(drawer, input, hdr, snap)| {
            let mut placement = with_content_measure(snap, |content| {
                resolve_drawer_placement(drawer, &input, viewport, hdr, &CAPY_METRICS, content)
            })?;
            let full = placement.bounds;
            let id = DrawerId::from_anchor(drawer.anchor);
            let transition = state.drawer_transitions.get(&id);
            if let Some(transition) = transition.filter(|t| t.follows_swipe()) {
                placement.bounds = transition.swipe_bounds(&placement, state.drawer_swipe.filter(|swipe| swipe.id() == id).as_ref(), now_ns);
            }
            let placement = placement.snapped(scale);
            let metrics = CAPY_METRICS.for_drawer_opt(placement.scale());
            let geometry = DrawerSurfaceGeometry::resolve(&placement, full, &metrics)?;
            let fade = transition.and_then(|t| match t.motion {
                DrawerMotion::Fade(fade) => Some((fade, t.retiring.is_some())),
                DrawerMotion::Swipe => None,
            });
            let outer = geometry.connection.map_or(geometry.rect, |c| geometry.rect.union(layer_ui_kit::bounds_to_rect(c.bounds)));
            Some(PresentedDrawer {
                anchor: drawer.anchor, closing: fade.is_some_and(|(_, closing)| closing),
                fade: fade.map(|(fade, _)| fade.window_frame(layer_ui_kit::bounds_to_rect(placement.anchor), outer)), placement, geometry,
            })
        }).collect()
}

impl MountedDockSurface {
    pub(crate) fn build_drawer(&mut self, id: DrawerId, inputs: &mut crate::scene::BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
        if id == DrawerId::Phone && inputs.read(|ctx| ctx.frame().resolved.is_some_and(|r| r.phone.is_some())) {
            self.build_phone_sheet_drawer(inputs, out);
            return;
        }
        self.begin_build();
        let ctx = inputs.current_frame();
        let (f, s) = (ctx.frame(), ctx.state());
        let transition = s.drawer_transitions.get(&id);
        let retiring = transition.and_then(|t| t.retiring.as_deref());
        let Some(snapshot) = retiring.or(f.snapshot) else { return };
        let Some(drawer) = find_drawer(snapshot, id) else { return };
        if drawer.tabs.is_none() { self.tabs.clear(); }
        let (base_theme, loc) = (&f.theme, &snapshot.settings.localization);
        let Some(frame) = f.drawers.iter().find(|d| d.anchor == drawer.anchor) else { return };
        let (placement, geometry) = (&frame.placement, &frame.geometry);
        let drawer_theme = base_theme.for_drawer(placement.scale());
        let theme = &drawer_theme;
        let (rect, content, radii) = (geometry.rect, geometry.content, geometry.radii);
        let animating = transition.is_some();
        let is_quick_menu = matches!(drawer.anchor, DrawerAnchor::QuickMenu { .. });
        let interactive = !animating || is_quick_menu;
        let glass = GlassMode::ElevatedBlur;
        let column_group = match drawer.anchor {
            DrawerAnchor::Column { group, .. } => Some(group),
            _ => None,
        };
        let active_panel = drawer.tabs.as_ref().map(|t| t.active)
            .or_else(|| drawer.columns.first().and_then(|c| c.first()).copied())
            .unwrap_or(Panel::Layers);
        let has_tab_bar = drawer.tabs.is_some();
        compose_surface(out, s, ComponentKey::Drawer(id), PropertyTarget::Drawer(id), f.canvas_chrome_effect, |out, surface| {
            let (opacity, tx) = frame.fade.map_or((1.0, surface.tx), |(opacity, translation, scale)|
                (opacity, out.alloc_transform(&s.allocator, PropertyTarget::DrawerFade(id), translation, scale)));
            let paint_body = |out: &mut CapyPaintCtx<'_>| {
                out.with_opacity(opacity, |out| out.with_accessibility(interactive, |out| {
                    let shell_hit = if retiring.is_some() {
                        out.mount_id(&ComponentKey::Drawer(id))
                            .map_or(DrawerShellHit::None, |mount| DrawerShellHit::Retiring { block: ctk::LocalHit::probe(mount, 0) })
                    } else {
                        DrawerShellHit::Active { connector: surface.register(WorkspacePart::DrawerJoint { id }), owner: ComponentKey::Drawer(id) }
                    };
                    let clip = drawer_surface_clipped(
                        out, theme, geometry, glass, transition.is_some_and(DrawerTransition::follows_swipe), has_tab_bar, tx,
                        crate::hit::SURFACE_SLOT_PRIMARY, shell_hit,
                    );
                    let tool = snapshot.customization.drawer.as_ref().is_some_and(|d| std::ptr::eq(d, drawer));
                    let column = column_group.filter(|_| !tool && !is_quick_menu);
                    let drawer_parent = if is_quick_menu {
                        quick_menu_drawer_node_id()
                    } else {
                        column.map_or(TOOL_DRAWER_NODE_ID, |group| NodeId(COLUMN_DRAWER_BASE + u64::from(group)))
                    };
                    let qm_title = drawer.quick_menu.as_ref().and_then(|qm| {
                        snapshot
                            .settings
                            .settings
                            .effective_quick_menus()
                            .iter()
                            .find(|m| m.id == qm.menu)
                            .map(|m| m.first_tab_name(loc))
                    });
                    let label = if let Some(title) = qm_title.as_deref() {
                        title
                    } else {
                        snapshot.brush_settings.as_deref()
                            .filter(|v| drawer.is_picker() && v.page == layer_ui::LibraryPage::Library)
                            .map_or("", |v| v.library.as_deref().map(|l| l.eyebrow.as_ref()).or_else(|| v.drawer_picker.as_deref().map(|p| p.title.as_ref())).unwrap_or(""))
                    };
                    let shell_node = PanelShellNode {
                        parent: WORKSPACE_CONTAINER_NODE_ID, node: drawer_parent,
                        author: if is_quick_menu { "quick-menu".into() } else { column.map_or_else(|| "tool-drawer".into(), |group| format!("column-drawer-{group}")) }, label,
                    };
                    surface.bind_body(out, crate::hit::SURFACE_SLOT_PRIMARY, (rect, radii), Some(WorkspacePart::DrawerBody { id, transform_id: surface.tx }), Some(shell_node), |out, surface, body_region| {
                    let grip_hit = column_group.map(|group| surface.grip(group, active_panel));
                    let mut paint_inner = |out: &mut CapyPaintCtx<'_>| {
                        if let Some(tabs) = &drawer.tabs {
                            let tab_group = tabs.group;
                            let drag_pres = (!is_quick_menu).then(|| s.workspace.drag_presentation(snapshot)).flatten();
                            let tab_drag = if is_quick_menu {
                                snapshot.customization.quick_menu_drag.as_ref().and_then(|d| d.tab.as_ref()).filter(|t| t.group == tab_group)
                            } else {
                                drag_pres.and_then(|d| d.tab.as_ref()).filter(|t| t.group == tab_group)
                            };
                            let dragged_tab = if is_quick_menu {
                                s.workspace.dragged_quick_menu_tab(tab_group, tab_drag)
                            } else {
                                s.workspace.dragged_tab(tab_group, drag_pres)
                            };
                            let grip = column_group.zip(grip_hit).map(|(group, gh)| (surface.tab_strip_drag(group), gh));
                            paint_mounted_tabs(&mut self.tabs, s, out, theme, surface, DockTabMount {
                                group: tab_group, parent: drawer_parent, grip, grip_node: false, quick_menu: is_quick_menu,
                            }, DockTabFrame {
                                colors: crate::panels::color::color_pair(snapshot, f.optimistic_sdr),
                                rect: content, radii, glass, layout: &snapshot.layout.workspace.layout, localizer: loc,
                                panels: &tabs.panels, active: tabs.active, presentations: &placement.tab_presentations,
                                drag: tab_drag, dragged_tab, translation: [0.0, 0.0],
                                dragging: tab_drag.is_some() || s.workspace.is_dragging_tab_in(tab_group),
                                now_ns: f.now_ns, reduced_motion: s.motion.reduced_motion(),
                            });
                            if is_quick_menu
                                && let Some(hovered) = snapshot.customization.quick_menu_drag.as_ref().and_then(|d| d.hovered_tab)
                                && let Some(idx) = tabs.panels.iter().position(|p| *p == hovered)
                                && let Some((_, alloc)) = self.tabs.allocation()
                                && let Some(tab_r) = alloc.visible_tab(idx)
                            {
                                ctk::DropIndicator { rect: tab_r }.paint(out, theme);
                            }
                        } else if let Some(gh) = grip_hit {
                            let grip = dock_tab_strip_rect(rect, &theme.metrics).intersect(rect);
                            panel_grip(out, theme, grip, false);
                            if !animating && !grip.is_empty() {
                                out.hit_unconditional_cursor(grip, CursorIcon::Grab, gh);
                                out.stamp_owner(ComponentKey::Workspace);
                            }
                        }

                        if drawer.is_picker() {
                            out.with_surface_motion(animating, |out| {
                                crate::brush_settings::build_in_drawer(ctx, snapshot, out, theme, content, drawer_parent, None, false, [0.0; 2]);
                            });
                        } else {
                            let hdr = hdr_paint(snapshot);
                            let panel_theme = base_theme
                                .for_drawer(placement.scale())
                                .with_palette_swatch_span(placement.color.map(|c| c.wheel_width));
                            let bodies = with_content_measure(snapshot, |content| {
                                drawer_panel_bodies(&panel_theme.metrics, drawer, &snapshot.layout.workspace.layout,
                                    placement, geometry, hdr, content)
                            });
                            paint_drawer_columns(out, &panel_theme, bodies, |out, panel, body| {
                                self.panel_output.inventory_panel(f.want_inventory && !animating, panel, body);
                                out.with_surface_motion(animating, |out| {
                                    paint_mounted_panel(s, f, &panel_theme, out, PanelSlot::Drawer(id), panel, (body, radii),
                                        drawer_parent, snapshot, None, &mut self.panel_output);
                                });
                            });
                        }
                    };
                    out.with_hit_parent(body_region, |out| out.with_clip_id(Some(clip), |out| out.with_interactive(interactive, |out| {
                        if is_quick_menu {
                            out.with_focus_scope(quick_menu_focus_scope(), ctk::FocusScopeKind::Drawer, paint_inner);
                        } else {
                            paint_inner(out);
                        }
                    })));
                    if is_quick_menu {
                        crate::workspace::register_resize_handles(out, surface, rect, radii, crate::workspace::ResizeTarget::QuickMenu);
                    }
                });
                }));
            };
            if frame.fade.is_some() {
                out.with_hit_transform(tx, paint_body);
            } else {
                out.with_transform(tx, paint_body);
            }
        });
    }

    fn build_phone_sheet_drawer(&mut self, inputs: &mut crate::scene::BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
        let Some(mount) = out.mount_id(&ComponentKey::Drawer(DrawerId::Phone)) else { return };
        let Some(phone) = inputs.read(|ctx| ctx.frame().resolved.and_then(|r| r.phone.clone())) else { return };
        let owned = inputs.read(|ctx| ctx.state().phone.sheet.owns(crate::phone::is_drawer_kind));
        if !owned { return; }
        let snap_key = inputs.read(|ctx| {
            let s = ctx.state().phone.sheet.retiring_snapshot(crate::phone::is_drawer_kind).or(ctx.frame().snapshot)?;
            let d = find_drawer(s, DrawerId::Phone)?;
            let layer_ui::DrawerAnchor::Phone { anchor } = d.anchor else { return None };
            let panel_revs: Vec<_> = d.columns.iter().flatten().map(|&p| {
                let pm = ctx.state().panels.mount_for(PanelSlot::Drawer(DrawerId::Phone), d.page_panel(p));
                pm.map(|m| ctx.state().panels.state_revision(m))
            }).collect();
            let bs_key = d.is_picker().then(|| ctx.state().brush_settings.retained_key());
            Some((
                s.revision,
                anchor,
                panel_revs,
                bs_key,
                crate::phone::filter_try_bar(s).map(|b| (b.context, b.key.clone(), b.items.len(), b.completion.len())),
            ))
        });
        let Some((_, anchor, ..)) = snap_key else { return };
        let _layout_ext = inputs.read(move |ctx| {
            crate::phone::sheet_retained_key(ctx, &phone, layer_ui::PhoneSheetKind::Drawer(anchor), ctx.state().phone.keyboard_focused)
        });
        let _theme = inputs.read(|ctx| ctx.frame().theme);
        let _scrollbars = inputs.read(|ctx| ctx.frame().scrollbars.clone());
        let _drawer_scroll_rev = inputs.read(|ctx| ctx.state().phone.drawer_scroll.revision());
        let _want_inventory = inputs.read(|ctx| ctx.frame().want_inventory);
        let _navigator_whole = inputs.read(|ctx| (ctx.state().navigator_generation, ctx.state().navigator_handoff));
        let _open_footer_menu = inputs.read(|ctx| crate::overlays::open_canvas_menu(ctx.state()));
        inputs.publish((out, &mut *self, mount, anchor), |ctx, (out, this, mount, anchor)| {
            this.begin_build();
            let (f, s) = (ctx.frame(), ctx.state());
            let Some(phone) = f.resolved.and_then(|r| r.phone.as_ref()) else { return };
            let Some(snapshot) = s.phone.sheet.retiring_snapshot(crate::phone::is_drawer_kind).or(f.snapshot) else { return };
            let Some(drawer) = find_drawer(snapshot, DrawerId::Phone) else { return };
            if drawer.tabs.is_none() { this.tabs.clear(); }
            let mut table = crate::targets::MountedParts::take_workspace(&s.parts_builder, mount);
            let list_scaled = drawer.phone_scale().drawer_scale().is_some();
            let drawer_theme = crate::phone::sheet_theme(&f.theme, layer_ui::PhoneSheetKind::Drawer(anchor), snapshot);
            let (theme, loc) = (&drawer_theme, &snapshot.settings.localization);
            let open_menu = crate::overlays::open_canvas_menu(s);
            let (presented, ()) = crate::phone::paint_phone_sheet(
                out, s, theme, phone, layer_ui::PhoneSheetKind::Drawer(anchor), snapshot, f.now_ns, true,
                |out, presented, local, content, filter_footer| {
                    let body_hit = crate::workspace::reg(&mut table, mount, WorkspacePart::DrawerBody {
                        id: DrawerId::Phone, transform_id: presented.transform,
                    });
                    local.surface_body(out, crate::hit::SURFACE_SLOT_PRIMARY, body_hit, |out, body_region| {
                        out.stamp_owner(ComponentKey::Workspace);
                        out.with_hit_parent(body_region, |out| {
                        if drawer.is_picker() {
                            let bottom_clearance = if list_scaled {
                                local.scroll_bottom_extra(content, theme)
                            } else {
                                [local.end_inset(); 2]
                            };
                            crate::brush_settings::build_in_drawer(ctx, snapshot, out, theme, content, TOOL_DRAWER_NODE_ID, local.grip_hit, true, bottom_clearance);
                        } else {
                            let outer_inset = if list_scaled {
                                0.0
                            } else {
                                (theme.metrics.drawer.padding - theme.metrics.spacing.panel_inset).max(0.0)
                            };
                            let drawer_rects = PhoneDrawerRects::from_sheet(local, outer_inset);
                            let panel_content = drawer_rects.visible;
                            let bodies = with_content_measure(snapshot, |mut measure| {
                                measure.palette_history_expanded = s.panels.palettes_history_expanded(PanelSlot::Drawer(DrawerId::Phone));
                                phone_drawer_panel_bodies(
                                    &theme.metrics, drawer, &snapshot.layout.workspace.layout, drawer_rects,
                                    phone.landscape, hdr_paint(snapshot), measure,
                                )
                            });
                            let clip_to_visible = bodies.clip_to_visible;
                            let scroll_mode = bodies.scroll;
                            let scroll_key = crate::panel_ctx::scroll_keys::OverlayScroll::PhoneDrawer.key();
                            let paint_scrolled = |out: &mut CapyPaintCtx<'_>, table: &mut ctk::PartTable<WorkspacePart>, viewport: ctk_scene::Rect, content_height: f32, paint_inner: &mut dyn FnMut(&mut CapyPaintCtx<'_>)| {
                                let scroll_hit = crate::workspace::reg(table, mount, WorkspacePart::PhoneDrawerScroll);
                                let guard = out.begin_scroll(
                                    &s.allocator,
                                    ctk::ScrollSpec {
                                        key: crate::property_nodes::PropertyTarget::Scroll(scroll_key),
                                        viewport,
                                        content_height,
                                        offset_y: s.phone.drawer_scroll.offset_y(),
                                        axis: ctk::GestureAxis::Vertical,
                                    },
                                    |_, _| scroll_hit,
                                );
                                out.stamp_owner(ComponentKey::Workspace);
                                paint_inner(out);
                                if let Some(pres) = f.scrollbars.presentation(scroll_key, s.phone.drawer_scroll.has_active_drag())
                                    && guard.scope.max_scroll_y > 0.5
                                {
                                    let _ = out.end_scroll_with_bar(guard, viewport, viewport.max_x(), layer_ui_kit::CapyClass, ctk::Interaction::NONE, pres, theme);
                                } else {
                                    out.end_scroll(guard);
                                }
                            };
                            let paint_body = |out: &mut CapyPaintCtx<'_>, panel_output: &mut crate::panel_ctx::PanelRenderOutput, panel: Panel, body: ctk_scene::Rect| {
                                panel_output.inventory_panel(f.want_inventory && !presented.retiring, panel, body);
                                let end_inset = if out.active_scroll().is_none() && body.max_y() >= panel_content.max_y() - 0.5 { drawer_rects.end_inset } else { 0.0 };
                                crate::panel_ctx::paint_mounted_panel_with(s, f, theme, out, PanelSlot::Drawer(DrawerId::Phone), panel, (body, ctk_scene::Radii::ZERO), TOOL_DRAWER_NODE_ID, snapshot, None, None, end_inset, panel_output);
                            };
                            let paint_drawer_bodies = |out: &mut CapyPaintCtx<'_>, table: &mut ctk::PartTable<WorkspacePart>, panel_output: &mut crate::panel_ctx::PanelRenderOutput| {
                                if clip_to_visible && bodies.columns.len() == 2 {
                                    let side_col = bodies.columns[1];
                                    let side_visible = side_col.x >= panel_content.x - 0.5 && side_col.max_x() <= panel_content.max_x() + 0.5;
                                    let (columns, panel_bodies) = bodies.into_parts();
                                    let (primary, secondary): (Vec<_>, Vec<_>) = panel_bodies
                                        .into_iter()
                                        .partition(|(_, body)| body.x < side_col.x - 0.5);
                                    for (panel, body) in primary {
                                        paint_body(out, panel_output, panel, body);
                                    }
                                    for col in columns.iter().skip(1) {
                                        drawer_column_divider(out, theme, col.x, col.y, col.height);
                                    }
                                    out.with_interactive(side_visible, |out| out.with_accessibility(side_visible, |out| match scroll_mode {
                                        PhoneDrawerScrollMode::SideColumn { viewport, content_height, .. } => {
                                            paint_scrolled(out, table, viewport, content_height, &mut |out| {
                                                for &(panel, body) in &secondary {
                                                    paint_body(out, panel_output, panel, body);
                                                }
                                            });
                                        }
                                        _ => {
                                            for (panel, body) in secondary {
                                                paint_body(out, panel_output, panel, body);
                                            }
                                        }
                                    }));
                                } else {
                                    match scroll_mode {
                                        PhoneDrawerScrollMode::WholeColumn { viewport, content_height } => {
                                            let parts = bodies.into_parts();
                                            paint_scrolled(out, table, viewport, content_height, &mut |out| {
                                                paint_drawer_columns(out, theme, parts.clone(), |out, panel, body| {
                                                    paint_body(out, panel_output, panel, body);
                                                });
                                            });
                                        }
                                        _ => {
                                            paint_drawer_columns(out, theme, bodies.into_parts(), |out, panel, body| {
                                                paint_body(out, panel_output, panel, body);
                                            });
                                        }
                                    }
                                }
                            };
                            if clip_to_visible {
                                out.with_clip(panel_content, ctk_scene::Radii::ZERO, |out| {
                                    paint_drawer_bodies(out, &mut table, &mut this.panel_output);
                                });
                            } else {
                                paint_drawer_bodies(out, &mut table, &mut this.panel_output);
                            }
                        }
                        if let Some((bar, footer)) = filter_footer {
                            layer_ui_kit::components::phone_sheet::mount_edge_sheet_filter_footer_controls(
                                out,
                                ComponentKey::Workspace,
                                theme,
                                footer,
                                bar,
                                open_menu,
                                ctk::paint::ButtonParent::Node(TOOL_DRAWER_NODE_ID),
                                "phone-sheet-try",
                                |context, target, enabled| {
                                    let part = WorkspacePart::PhoneSheetFilterAction {
                                        context,
                                        target: target.footer_target(),
                                        enabled,
                                    };
                                    let hit = crate::workspace::reg(&mut table, mount, part);
                                    let node = ctk::a11y::keyed_node(TOOL_DRAWER_NODE_ID.0 + 50, part.part_key());
                                    Some((hit, node))
                                },
                            );
                        }
                        if let Some(grip_hit) = local.grip_band_hit(theme.metrics.drawer.padding) {
                            let hit = crate::workspace::reg(&mut table, mount, WorkspacePart::PhoneSheetGrip { id: DrawerId::Phone });
                            out.hit_unconditional_cursor(grip_hit, CursorIcon::Grab, hit);
                            out.stamp_owner(ComponentKey::Workspace);
                        }
                        });
                    });
                },
            );
            if out.declares_a11y() && !presented.retiring {
                let label = loc.text(layer_ui::MessageId::WORKSPACE_PANEL_TOOL_SETTINGS);
                out.a11y_owned(Some(WORKSPACE_CONTAINER_NODE_ID), TOOL_DRAWER_NODE_ID, ComponentKey::Workspace, || {
                    ctk::a11y::labeled_node(accesskit::Role::Region, "tool-drawer", label.as_ref(), Some(presented.sample.open_rect))
                });
            }
            s.parts_builder.publish(mount, crate::targets::MountedParts::Workspace(table));
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::OutcomeActions;
    use std::sync::Arc;

    use ctk_scene::DrawCmd;
    use layer_ui::{
        ContactPhase, CustomizationAction, Localizer, Platform,
        PointerButton, PreparedWorkspace, UiAction, UiChange, UiLanguage, UiSession, UiSnapshot,
        WorkspaceCapture, WorkspacePreset, regions,
    };

    use super::WorkspacePart;
    use crate::{TargetQuery, WorkspaceHost};

    #[derive(Default)]
    struct StubRenderer;

    impl layer_render::CanvasRenderer for StubRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(
            &mut self,
            _: &layer_core::AssetId,
            _: layer_render::HostImage<'_>,
        ) -> Result<(), Self::Error> {
            Ok(())
        }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
    }

    fn make_session() -> UiSession<StubRenderer> {
        let mut session = UiSession::blank_localized(
            StubRenderer,
            [1600, 1000],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        let layout = WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let capture = WorkspaceCapture::from_template(&layout).unwrap();
        let prepared = PreparedWorkspace::new(capture).unwrap();
        let _ = session.adopt_workspace(prepared).unwrap();
        let _ = session.finish_workspace_startup();
        session.set_host_attention(true);
        session
    }

    fn snap(session: &mut UiSession<StubRenderer>, prev: Option<&UiSnapshot>, seq: u64) -> Arc<UiSnapshot> {
        let change = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
        let next = match prev {
            Some(p) => p.publish_session(session, change, seq),
            None => UiSnapshot::from_state(session.state(), change, 0).publish_session(session, change, seq),
        };
        Arc::new(next)
    }

    #[test]
    fn lb2_a_layers_drawer_scrolls_the_editing_layer_into_view_like_gtk() {
        use crate::{hit::{ComponentKey, PanelSlot}, panels::PanelPart};
        use layer_ui::LayerAction;
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        for _ in 0..40 { session.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap(); }
        let bottom = session.state().layers.last().unwrap().id;
        session.dispatch(UiAction::Layer { action: LayerAction::Select { id: bottom, mask: false } }).unwrap();
        let group = session.state().workspace.layout.panel_group(layer_ui::Panel::Layers).unwrap();
        session.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group, collapsed: true } }).unwrap();
        let column = session.state().workspace.layout.collapsed_column_for_group(group).unwrap();
        session.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column, drawers: true } }).unwrap();
        session.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group, panel: layer_ui::Panel::Layers } }).unwrap();
        let mut host = WorkspaceHost::new();
        let s0 = snap(&mut session, None, 1);
        host.update_snapshot(s0.clone(), 0);
        let built = host.build_scene(vp, 1.0, Some(true), 0);
        for action in built.actions.iter().filter(|a| matches!(a, UiAction::MeasureColumnDrawers { .. })) {
            session.dispatch(action.clone()).unwrap();
        }
        session.dispatch(super::measure_column_drawers_action(&s0, vp)).unwrap();
        host.update_snapshot(snap(&mut session, Some(&s0), 2), 1);
        for t in 1..40 { host.build_scene(vp, 1.0, Some(true), t * 20_000_000); }
        let layout = host.latest_layout();
        let drawer_layers = |owner: &ComponentKey| matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(_), layer_ui::Panel::Layers));
        let list = layout.hits.iter_entries().find_map(|(r, _, owner, hit)| (drawer_layers(owner)
            && matches!(layout.parts.panel(*hit)?.1, PanelPart::ScrollArea { .. })).then_some(*r)).expect("the drawer's layer list");
        let row = layout.hits.iter_entries().find_map(|(r, _, owner, hit)| (drawer_layers(owner)
            && matches!(layout.parts.panel(*hit)?.1, PanelPart::LayerRow { id, .. } if id == bottom)).then_some(*r)).expect("the editing row is mounted");
        let offset = layout.scroll_bindings.iter().find(|(_, binding)| binding.viewport_rect == list).map_or(0.0, |(_, binding)| binding.built_offset_y);
        assert!(offset > 0.0, "the drawer's list scrolled to the bottom layer");
        assert!(row.y >= list.y - 0.5 && row.max_y() <= list.max_y() + 0.5, "the editing row is in view: {row:?} {list:?} {offset}");
    }

    #[derive(Clone, Copy, Debug)]
    enum DrawerKind { Tile, Header, Column }

    struct DrawerRig { session: UiSession<StubRenderer>, host: WorkspaceHost, snapshot: Arc<UiSnapshot>, seq: u64, toggles: Vec<UiAction> }

    impl DrawerRig {
        const VIEWPORT: [f32; 2] = [1600.0, 1000.0];

        fn new(kind: DrawerKind, reduced: bool, dark: bool) -> Self {
            use layer_ui::{HeaderItem, Panel, TileAnchor, ToolbarControl};
            let preset = if matches!(kind, DrawerKind::Header) { WorkspacePreset::Painter } else { WorkspacePreset::initial(Platform::Gtk, false) };
            let mut layout = preset.layout(Platform::Gtk);
            let controls = [ToolbarControl::Panel { panel: Panel::Layers }, ToolbarControl::Color];
            let bar = layout.add_toolbar(None, "Drawers", &controls).unwrap();
            let mut session = UiSession::blank_localized(StubRenderer, [1600, 1000], Platform::Gtk, Localizer::shared(UiLanguage::English)).unwrap();
            let _ = session.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
            let _ = session.finish_workspace_startup();
            session.set_host_attention(true);
            session.set_viewport(Self::VIEWPORT, [1600, 1000]).unwrap();
            let mut host = WorkspaceHost::new();
            host.set_reduced_motion(reduced);
            let snapshot = snap(&mut session, None, 1);
            host.update_snapshot(snapshot.clone(), 0);
            let built = host.build_scene(Self::VIEWPORT, 1.0, Some(dark), 0);
            for action in built.actions.into_iter().filter(|a| matches!(a, UiAction::MeasureHeader { .. })) { session.dispatch(action).unwrap(); }
            let layout = &session.state().workspace.layout;
            let toggles = match kind {
                DrawerKind::Tile => layout.panel(bar).unwrap().tiles().iter().map(|tile| CustomizationAction::ToggleToolDrawer { anchor: TileAnchor { panel: bar, tile: tile.id } }).collect(),
                DrawerKind::Header => controls.into_iter().filter_map(|control| layout.header.entries()
                    .find(|e| e.item == HeaderItem::Tool { control })
                    .map(|e| CustomizationAction::ToggleHeaderDrawer { id: e.id })).collect(),
                DrawerKind::Column => {
                    let group = layout.panel_group(Panel::Layers).unwrap();
                    session.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group, collapsed: true } }).unwrap();
                    let column = session.state().workspace.layout.collapsed_column_for_group(group).unwrap();
                    session.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column, drawers: true } }).unwrap();
                    vec![CustomizationAction::ToggleColumnDrawer { group, panel: Panel::Layers }]
                }
            }.into_iter().map(|action| UiAction::Customize { action }).collect();
            let mut rig = Self { session, host, snapshot, seq: 1, toggles };
            rig.publish(None, 0);
            rig.present(400_000_000, dark);
            rig
        }

        fn publish(&mut self, toggle: Option<usize>, time: u64) {
            if let Some(index) = toggle { self.session.dispatch(self.toggles[index].clone()).unwrap(); }
            self.seq += 1;
            self.snapshot = snap(&mut self.session, Some(&self.snapshot), self.seq);
            self.host.update_snapshot(self.snapshot.clone(), time);
        }

        fn opener(&self, index: usize) -> [f32; 2] {
            let layout = &self.session.state().workspace.layout;
            let rect = match &self.toggles[index] {
                UiAction::Customize { action: CustomizationAction::ToggleHeaderDrawer { id } } => {
                    let layer_ui::HeaderItem::Tool { control } = layout.header.entry(*id).unwrap().item else { panic!("a header tool") };
                    self.host.target_rect(TargetQuery::HeaderTool(control)).expect("header opener")
                }
                UiAction::Customize { action: CustomizationAction::ToggleToolDrawer { anchor } } => {
                    let control = layout.panel(anchor.panel).unwrap().tiles().iter().find(|t| t.id == anchor.tile).unwrap().control;
                    let shown = self.host.latest_layout();
                    let tiles: Vec<_> = shown.hits.iter().filter(|(_, hit)| matches!(shown.parts.panel(**hit),
                        Some((_, crate::panels::PanelPart::ToolbarTile { tile_id, control: c })) if tile_id == anchor.tile && c == control)).map(|(r, _)| *r).collect();
                    let [rect] = tiles.as_slice() else { panic!("one opener tile, got {tiles:?}") };
                    *rect
                }
                action => panic!("no opener for {action:?}"),
            };
            [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5]
        }

        fn contact(&mut self, phase: ContactPhase, at: [f32; 2], time: u64) -> Vec<PresentedFrame> {
            for op in self.host.pointer_event(phase, PointerButton::Primary, at, Self::VIEWPORT, time).ops {
                match op {
                    crate::AppOutputOp::Action(crate::SessionCommand::Ui { action, .. }) => { self.session.dispatch(action).unwrap(); }
                    crate::AppOutputOp::Action(crate::SessionCommand::Chrome { event, facts, viewport }) => {
                        self.session.input(layer_ui::UiInput::Chrome { event, facts, viewport }).unwrap();
                    }
                    _ => {}
                }
            }
            self.publish(None, time);
            self.present(time, false)
        }

        fn present(&mut self, time: u64, dark: bool) -> Vec<PresentedFrame> {
            let built = self.host.build_scene(Self::VIEWPORT, 1.0, Some(dark), time);
            self.host.latest_layout().drawers.iter().map(|drawer| {
                let (scene, body) = (&built.scene, drawer.geometry.rect);
                let outer = drawer.geometry.connection.map_or(body, |c| body.union(layer_ui_kit::bounds_to_rect(c.bounds)));
                let glass = scene.display_list.commands.iter().filter_map(|cmd| match cmd {
                    DrawCmd::GlassPanel { rect, .. } | DrawCmd::GlassPath { rect, .. } if outer.expand(0.5).intersect(*rect) == *rect => Some((*rect, cmd)),
                    _ => None,
                }).max_by(|a, b| (a.0.width * a.0.height).total_cmp(&(b.0.width * b.0.height))).expect("drawer glass");
                PresentedFrame {
                    body, outer, anchor: layer_ui_kit::bounds_to_rect(drawer.placement.anchor), joined: drawer.source().is_some(),
                    glass: glass.0, world: glass.1.world_bounds(&scene.transforms), opacity: scene.effects.effective_opacity(glass.1.effect()),
                    commands: scene.display_list.commands.iter().filter(|cmd| !cmd.world_bounds(&scene.transforms).intersect(outer).is_empty()).map(|cmd| {
                        let painted = (cmd.world_bounds(&scene.transforms), cmd.clip().and_then(|clip| scene.clips.resolved(clip, &scene.transforms)), scene.effects.effective_opacity(cmd.effect()));
                        let mut plain = cmd.clone();
                        let (transform, clip, effect) = plain.properties_mut();
                        (*transform, *clip, *effect) = (ctk_scene::TransformId::ROOT, None, ctk_scene::EffectId::ROOT);
                        format!("{plain:?} {painted:?}")
                    }).collect(),
                }
            }).collect()
        }
    }

    #[derive(Clone, Debug, PartialEq)]
    struct PresentedFrame { body: ctk_scene::Rect, outer: ctk_scene::Rect, anchor: ctk_scene::Rect, joined: bool, glass: ctk_scene::Rect, world: ctk_scene::Rect, opacity: f32, commands: Vec<String> }

    impl PresentedFrame {
        fn menu_frame(&self, opacity: f32, scale: f32) -> (ctk_scene::Rect, f32) {
            let pivot = [
                (self.anchor.x + self.anchor.width * 0.5).clamp(self.outer.x, self.outer.max_x()),
                (self.anchor.y + self.anchor.height * 0.5).clamp(self.outer.y, self.outer.max_y()),
            ];
            let b = self.glass;
            (ctk_scene::Rect::new(pivot[0] + (b.x - pivot[0]) * scale, pivot[1] + (b.y - pivot[1]) * scale, b.width * scale, b.height * scale), opacity)
        }
    }

    #[test]
    fn every_drawer_kind_fades_in_and_out_like_a_menu_at_its_final_rect() {
        const FRAME_NS: u64 = 8_000_000;
        let menu = layer_ui_kit::CAPY_METRICS.motion.popup();
        let eased = |elapsed: u64, duration: std::time::Duration| menu.curve.sample(elapsed as f32 / duration.as_nanos() as f32);
        let close_enough = |a: ctk_scene::Rect, b: ctk_scene::Rect| [a.x - b.x, a.y - b.y, a.width - b.width, a.height - b.height].iter().all(|d| d.abs() < 0.01);
        for kind in [DrawerKind::Tile, DrawerKind::Header, DrawerKind::Column] {
            for dark in [false, true] {
                let mut rig = DrawerRig::new(kind, false, dark);
                let open_at = 1_000_000_000;
                rig.publish(Some(0), open_at);
                let opening: Vec<_> = (0..=24).map(|frame| (frame * FRAME_NS, rig.present(open_at + frame * FRAME_NS, dark))).collect();
                let settled = rig.present(open_at + 400_000_000, dark);
                assert!(!rig.host.has_animating_drawers(), "{kind:?}: the drawer settles");
                let [rest] = settled.as_slice() else { panic!("{kind:?}: one open drawer, got {settled:?}") };
                assert_eq!((rest.world, rest.opacity, rest.joined), (rest.glass, 1.0, true), "{kind:?}: a settled drawer has no fade left and joins its opener");
                for (elapsed, frames) in &opening {
                    let [frame] = frames.as_slice() else { panic!("{kind:?} +{elapsed}: the drawer is presented from its first frame, got {frames:?}") };
                    assert_eq!((frame.body, frame.joined), (rest.body, true), "{kind:?} +{elapsed}: the drawer is laid out at its final rect and joins its opener");
                    let opacity = eased(*elapsed, menu.open);
                    let (world, expected) = frame.menu_frame(opacity, menu.scale + (1.0 - menu.scale) * opacity);
                    assert!((frame.opacity - expected).abs() < 1e-4 && close_enough(frame.world, world),
                        "{kind:?} +{elapsed}: opens like a menu: {:?} at {} vs {world:?} at {expected}", frame.world, frame.opacity);
                }
                assert!(opening[0].1[0].opacity < 0.01, "{kind:?}: the first frame starts transparent");

                let mut reduced = DrawerRig::new(kind, true, dark);
                reduced.publish(Some(0), open_at);
                let instant = reduced.present(open_at, dark);
                assert!(!reduced.host.has_animating_drawers(), "{kind:?}: reduced motion opens at once");
                assert_eq!(instant, settled, "{kind:?} dark={dark}: a settled drawer paints as one opened without motion");

                let close_at = 2_000_000_000;
                rig.publish(Some(0), close_at);
                for frame in 0..=16 {
                    let elapsed = frame * FRAME_NS;
                    let frames = rig.present(close_at + elapsed, dark);
                    if elapsed >= menu.close.as_nanos() as u64 {
                        assert!(frames.is_empty() && !rig.host.has_animating_drawers(), "{kind:?} +{elapsed}: the closed drawer is gone");
                        continue;
                    }
                    let [frame] = frames.as_slice() else { panic!("{kind:?} +{elapsed}: the closing drawer is presented, got {frames:?}") };
                    assert_eq!((frame.body, frame.world, frame.joined), (rest.body, rest.glass, false), "{kind:?} +{elapsed}: closes in place and releases its opener");
                    assert!((frame.opacity - (1.0 - eased(elapsed, menu.close))).abs() < 1e-4, "{kind:?} +{elapsed}: closes like a menu, opacity {}", frame.opacity);
                    assert!(rig.host.target_rect(TargetQuery::Drawer).is_none(), "{kind:?} +{elapsed}: a closing drawer takes no input");
                }
                reduced.publish(Some(0), close_at);
                assert!(reduced.present(close_at, dark).is_empty() && !reduced.host.has_animating_drawers(), "{kind:?}: reduced motion closes at once");
            }
        }
    }

    #[test]
    fn a_closing_drawer_keeps_presses_off_the_canvas_and_leaves_the_controls_beneath_live_until_it_has_faded() {
        let close = layer_ui_kit::CAPY_METRICS.motion.popup().close.as_nanos() as u64;
        let contact = |rig: &mut DrawerRig, path: [[f32; 2]; 3], time: u64| -> Vec<UiAction> {
            [ContactPhase::Down, ContactPhase::Move, ContactPhase::Up].into_iter().zip(path)
                .flat_map(|(phase, at)| rig.host.pointer_event(phase, PointerButton::Primary, at, DrawerRig::VIEWPORT, time).into_ui_actions()).collect()
        };
        for kind in [DrawerKind::Tile, DrawerKind::Header, DrawerKind::Column] {
            let mut rig = DrawerRig::new(kind, false, false);
            rig.publish(Some(0), 1_000_000_000);
            let [open] = &rig.present(1_400_000_000, false)[..] else { panic!("{kind:?}: one open drawer") };
            let (canvas, outer) = ([open.body.x + open.body.width * 0.5, open.body.y + open.body.height * 0.5], open.outer);
            let close_at = 2_000_000_000;
            rig.publish(Some(0), close_at);
            let _ = rig.present(close_at, false);
            let mid = close_at + close / 2;
            let closing = rig.host.build_scene(DrawerRig::VIEWPORT, 1.0, Some(false), mid);
            assert!(rig.host.has_animating_drawers() && closing.scene.hit_regions.opaque_at(canvas), "{kind:?}: a press on the closing drawer never reaches the canvas");
            let layout = rig.host.latest_layout();
            let divider = layout.hits.iter().find_map(|(r, hit)| matches!(layout.parts.workspace(*hit), Some(crate::workspace::WorkspacePart::Divider { .. }))
                .then(|| r.intersect(outer)).filter(|r| !r.is_empty()).map(|r| [r.x + r.width * 0.5, r.y + r.height * 0.5]))
                ;
            assert_eq!(divider.is_some(), matches!(kind, DrawerKind::Column), "{kind:?}: only the column drawer lies over a resizable divider");
            let over_canvas = contact(&mut rig, [canvas; 3], mid + 1);
            assert!(over_canvas.is_empty(), "{kind:?}: a press on the closing drawer over the canvas does nothing: {over_canvas:?}");
            if let Some(divider) = divider {
                let dragged = contact(&mut rig, [divider, [divider[0] + 12.0, divider[1] + 12.0], [divider[0] + 12.0, divider[1] + 12.0]], mid + 2);
                assert!(dragged.len() == 3 && dragged.iter().all(|a| matches!(a, UiAction::DragDivider { .. })),
                    "{kind:?}: the divider beneath the closing drawer still takes the drag: {dragged:?}");
            }
            let closed = rig.host.build_scene(DrawerRig::VIEWPORT, 1.0, Some(false), close_at + close);
            assert!(!rig.host.has_animating_drawers() && !closed.scene.hit_regions.opaque_at(canvas), "{kind:?}: once the drawer has faded the canvas takes the press");
        }
    }

    #[test]
    fn tapping_a_sibling_opener_swaps_its_drawer_at_once_like_menu_bar_menus() {
        for kind in [DrawerKind::Tile, DrawerKind::Header] {
            let mut rig = DrawerRig::new(kind, false, false);
            rig.publish(Some(0), 1_000_000_000);
            let first = rig.present(1_400_000_000, false);
            let at = rig.opener(1);
            let pressed = rig.contact(ContactPhase::Down, at, 2_000_000_000);
            assert!(rig.session.state().customization.drawer.is_some() && !rig.host.has_animating_drawers(),
                "{kind:?}: pressing a sibling opener keeps the open drawer; shown (anchor, opacity, joined): {:?}",
                pressed.iter().map(|f| (f.anchor, f.opacity, f.joined)).collect::<Vec<_>>());
            assert_eq!(pressed, first, "{kind:?}: the open drawer is unchanged at press");
            let switched = rig.contact(ContactPhase::Up, at, 2_045_000_000);
            let [frame] = switched.as_slice() else { panic!("{kind:?}: only the sibling drawer is shown, got {switched:?}") };
            assert_ne!(frame.anchor, first[0].anchor, "{kind:?}: the sibling drawer replaces the first in the same frame");
            assert_eq!((frame.world, frame.opacity), (frame.glass, 1.0), "{kind:?}: the sibling drawer appears without a fade");
            assert!(!rig.host.has_animating_drawers(), "{kind:?}: a switch has no motion");
        }
    }

    #[test]
    fn a_drawer_blurs_the_panels_beneath_it_while_opening_and_at_rest() {
        use ctk_scene::GlassMode;
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let group = session.state().workspace.layout.panel_group(layer_ui::Panel::Layers).unwrap();
        session.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group, collapsed: true } }).unwrap();
        let column = session.state().workspace.layout.collapsed_column_for_group(group).unwrap();
        session.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column, drawers: true } }).unwrap();
        let initial = snap(&mut session, None, 1);
        let mut host = WorkspaceHost::new();
        let mut frame = 0;
        let mut present = |host: &mut WorkspaceHost, time| {
            let built = host.build_scene(vp, 1.0, Some(true), time);
            frame += 1;
            host.record_submitted_scene(frame);
            host.ack_scene_presented(frame);
            let drawer = host.target_rect(TargetQuery::Drawer);
            let modes: Vec<GlassMode> = built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
                DrawCmd::GlassPanel { mode, .. } | DrawCmd::GlassPath { mode, .. }
                    if drawer.is_some_and(|d| !cmd.world_bounds(&built.scene.transforms).intersect(d).is_empty()) => Some(*mode),
                _ => None,
            }).collect();
            modes
        };
        host.update_snapshot(initial.clone(), 0);
        assert!(present(&mut host, 0).is_empty(), "no drawer is open");
        session.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group, panel: layer_ui::Panel::Layers } }).unwrap();
        let opened = snap(&mut session, Some(&initial), 2);
        session.dispatch(super::measure_column_drawers_action(&opened, vp)).unwrap();
        host.update_snapshot(snap(&mut session, Some(&opened), 3), 10_000_000);
        present(&mut host, 10_000_000);
        assert!(present(&mut host, 55_000_000).contains(&GlassMode::ElevatedBlur), "an opening drawer blurs the panels beneath it");
        present(&mut host, 400_000_000);
        let resting = present(&mut host, 420_000_000);
        assert!(resting.contains(&GlassMode::ElevatedBlur), "an open drawer blurs the panels beneath it: {resting:?}");
    }

    #[test]
    fn dragging_a_connected_panel_withdraws_its_bridge_in_the_same_frame() {
        let mut session = make_session();
        let panel = layer_ui::Panel::Layers;
        let group = session.state().workspace.layout.panel_group(panel).unwrap();
        let vp = [1600.,1000.];
        session.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group, collapsed: true } }).unwrap();
        let column = session.state().workspace.layout.collapsed_column_for_group(group).unwrap();
        session.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column, drawers: false } }).unwrap();
        if session.state().workspace.layout.column_stack(column).open_column != Some(column) {
            session.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group, panel } }).unwrap();
        }
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snap(&mut session, None, 1), 0);
        let original = host.build_scene(vp, 1., Some(true), 0);
        let attached = |scene: &crate::host::BuiltScene, origin: [f32; 2]| scene.scene.display_list.commands.iter().any(|cmd|
            matches!(cmd, DrawCmd::GlassPath { origin: actual, .. } if *actual == origin));
        let layout = host.resolved_layout().unwrap();
        let connected = layout.groups.iter().find(|g| attached(&original, [g.bounds.x, g.bounds.y]))
            .expect("an open column paints at least one connection to the collapsed rail");
        let panel = connected.active;
        let origin = [connected.bounds.x, connected.bounds.y];
        let grip = host.target_rect(TargetQuery::GroupGrip(panel)).unwrap();
        let start = [grip.x + grip.width * 0.5, grip.y + grip.height * 0.5];
        host.pointer_event(ContactPhase::Down, PointerButton::Primary, start, vp, 1_000_000);
        host.pointer_event(ContactPhase::Move, PointerButton::Primary, [start[0] - 60., start[1]+9.], vp, 12_000_000);
        let moved = host.build_scene(vp, 1., Some(true), 12_000_000);
        assert_ne!(host.target_rect(TargetQuery::GroupGrip(panel)), Some(grip));
        assert!(!attached(&moved, origin));
        host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, start, vp, 20_000_000);
        let restored = host.build_scene(vp, 1., Some(true), 30_000_000);
        assert!(attached(&restored, origin));
    }

    #[test]
    fn column_drawer_switches_tabs_via_dock_tab_bar_uses_concave_connector_and_omits_duplicate_titles() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let mut host = WorkspaceHost::new();
        let init_snap = snap(&mut session, None, 1);
        host.update_snapshot(init_snap.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);
        let multi_group = host
            .resolved_layout()
            .unwrap()
            .groups
            .iter()
            .find(|g| g.tabs_visible && g.panels.len() >= 2)
            .cloned()
            .expect("multi-panel group");
        let first_panel = multi_group.panels[0];
        let second_panel = multi_group.panels[1];
        let before_cols = session.state().workspace.layout.collapsed.len();
        session
            .dispatch(UiAction::Customize {
                action: CustomizationAction::SetColumnCollapsed {
                    group: multi_group.id,
                    collapsed: true,
                },
            })
            .unwrap();
        let col_id = session.state().workspace.layout.collapsed[before_cols].root;
        session
            .dispatch(UiAction::Customize {
                action: CustomizationAction::SetColumnDrawers { column: col_id, drawers: true },
            })
            .unwrap();
        session
            .dispatch(UiAction::Customize {
                action: CustomizationAction::ToggleColumnDrawer {
                    group: multi_group.id,
                    panel: first_panel,
                },
            })
            .unwrap();

        let opened = snap(&mut session, Some(&init_snap), 2);
        session.dispatch(super::measure_column_drawers_action(&opened, vp)).unwrap();
        let s0 = snap(&mut session, Some(&opened), 3);
        host.update_snapshot(s0.clone(), 10_000_000);
        let (built, inventory) = host.build_scene_with_inventory(vp, 1.0, Some(true), 400_000_000);
        let panel = inventory.panels.get(&format!("{first_panel:?}")).expect("mounted drawer panel inventory");
        assert!(panel.rect[2] > 0. && panel.rect[3] > 0. && !panel.elements.is_empty());
        assert!(!inventory.panels.contains_key(&format!("{second_panel:?}")));
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);
        let receipt = host.presented_layout().unwrap();
        let strip = receipt.tabs.strip(multi_group.id).expect("presented drawer tab allocation");

        let second_tab_rect = host
            .latest_layout().hits
            .iter()
            .find_map(|(r, h)| match host.latest_layout().parts.workspace(*h) {
                Some(WorkspacePart::PanelTab { group: g, panel: p, .. })
                    if g == multi_group.id && p == second_panel =>
                {
                    Some(*r)
                }
                _ => None,
            })
            .expect("clickable column drawer tab hit");
        let second_tab = crate::a11y::panel_tab_node_id(multi_group.id, second_panel);
        let first_tab = crate::a11y::panel_tab_node_id(multi_group.id, first_panel);
        let tree = host.build_accessibility_tree();
        let at = |id| tree.nodes.iter().find(|(nid, _)| *nid == id).map(|(_, n)| n).expect("real mounted drawer tab");
        let node = at(second_tab);
        assert_eq!(node.bounds(), Some(ctk::a11y::ak_rect(second_tab_rect)));
        assert_eq!(strip.visible_tab(1), Some(second_tab_rect));
        let drag_region = host.target_rect(TargetQuery::DrawerGrip(first_panel)).unwrap();
        assert_eq!(drag_region.intersect(strip.grip), strip.grip, "the painted grip remains inside the full empty-strip drag target");
        assert_eq!(node.role(), accesskit::Role::Tab);
        assert!(node.supports_action(accesskit::Action::Click) && node.is_selected().is_none());
        assert_ne!(at(first_tab).state_description(), node.state_description());
        let tablist = at(accesskit::NodeId(crate::a11y::PANEL_TABLIST_OFFSET + u64::from(multi_group.id)));
        assert_eq!(tablist.role(), accesskit::Role::TabList);
        assert_eq!(tablist.bounds(), Some(ctk::a11y::ak_rect(strip.clip)));
        assert!(tablist.children().contains(&first_tab) && tablist.children().contains(&second_tab));

        let centre = [second_tab_rect.x + second_tab_rect.width * 0.5, second_tab_rect.y + second_tab_rect.height * 0.5];
        let press = host.pointer_event(ContactPhase::Down, PointerButton::Primary, centre, vp, 410_000_000);
        assert!(!press.ui_actions().any(|a| matches!(a, UiAction::SelectPanelTab { .. })));
        let click = host.pointer_event(ContactPhase::Up, PointerButton::Primary, centre, vp, 420_000_000);
        assert!(click.ui_actions().any(|a| matches!(
            a,
            UiAction::SelectPanelTab { group, panel }
                if *group == multi_group.id && *panel == second_panel
        )));

        assert!(host.target_rect(TargetQuery::DrawerGrip(first_panel)).is_some());
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(
            *c,
            DrawCmd::ShadowSdf { offset, blur_radius, color, cutout: Some(_), .. }
                if offset == [0.0, 2.0] && (blur_radius - 8.0).abs() < 0.01 && (color[3] - 0.16).abs() < 0.01
        )));
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(
            *c,
            DrawCmd::GlassPanel { radii, .. } if radii.has_negative()
        )));

        let drawer_rect = host.target_rect(TargetQuery::Drawer).expect("drawer body rect");
        let label = first_panel.localized_label(&s0.settings.localization);
        let body_title_hits = built
            .scene
            .display_list
            .commands
            .iter()
            .filter(|c| matches!(
                c,
                DrawCmd::TextRun(run)
                    if run.text.as_ref() == label.as_ref()
                        && run.rect.x >= drawer_rect.x
                        && run.rect.x <= drawer_rect.max_x()
                        && run.rect.y >= drawer_rect.y + 36.0
                        && run.rect.y <= drawer_rect.y + 72.0
            ))
            .count();
        assert_eq!(body_title_hits, 0, "column drawer must not duplicate tab title inside body");
        for action in click.into_ui_actions() { session.dispatch(action).unwrap(); }
        let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary,
            [second_tab_rect.x + second_tab_rect.width * 0.5, second_tab_rect.y + second_tab_rect.height * 0.5], vp, 420_000_000);
        for action in up.into_ui_actions() { session.dispatch(action).unwrap(); }
        let next = snap(&mut session, Some(&s0), 4);
        host.update_snapshot(next.clone(), 430_000_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 650_000_000);
        host.record_submitted_scene(2);
        host.ack_scene_presented(2);
        assert_eq!(next.customization.column_drawers.iter().find_map(|d| d.tabs.as_ref().filter(|t| t.group == multi_group.id)).unwrap().active, second_panel);
        assert!(host.target_rect(TargetQuery::DrawerGrip(second_panel)).is_some());
        let tree = host.build_accessibility_tree();
        let active = tree.nodes.iter().find(|(id, _)| *id == second_tab).unwrap().1.state_description();
        assert_eq!(active, Some(next.settings.localization.text(layer_ui::MessageId::NATIVE_SEARCH_SELECTED).as_ref()));
        let select = host.apply_accessibility_action(accesskit::ActionRequest { action: accesskit::Action::Click,
            target_tree: accesskit::TreeId::ROOT, target_node: first_tab, data: None }, 660_000_000);
        assert!(select.ui_actions().any(|a| matches!(a, UiAction::SelectPanelTab { group, panel } if *group == multi_group.id && *panel == first_panel)));
    }

    #[test]
    fn layers_drawer_keeps_header_insets_leading_icon_column_and_disclosure_fill_radii() {
        use crate::{hit::{ComponentKey, PanelSlot}, panels::PanelPart};
        use layer_ui::{DrawerScale, Panel, TileAnchor, TileStyle, ToolbarControl};
        let vp = [1600.0, 1000.0];
        for style in [TileStyle::Small, TileStyle::Medium, TileStyle::Large] {
            let mut session = UiSession::blank_localized(
                StubRenderer,
                [1600, 1000],
                Platform::Gtk,
                Localizer::shared(UiLanguage::English),
            )
            .unwrap();
            let mut layout = WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
            let bar = layout
                .add_toolbar(None, "Layers", &[ToolbarControl::Panel { panel: Panel::Layers }])
                .unwrap();
            let tile = layout.panel(bar).unwrap().tiles()[0].id;
            let capture = WorkspaceCapture::from_template(&layout).unwrap();
            let prepared = PreparedWorkspace::new(capture).unwrap();
            let _ = session.adopt_workspace(prepared).unwrap();
            let _ = session.finish_workspace_startup();
            session.set_host_attention(true);
            session.set_viewport(vp, [vp[0] as u32, vp[1] as u32]).unwrap();
            session.dispatch(UiAction::Customize {
                action: CustomizationAction::SetTileStyle { panel: bar, style },
            }).unwrap();
            session.dispatch(UiAction::Customize {
                action: CustomizationAction::ToggleToolDrawer { anchor: TileAnchor { panel: bar, tile } },
            }).unwrap();
            let mut host = WorkspaceHost::new();
            let s0 = snap(&mut session, None, 1);
            host.update_snapshot(s0, 0);
            let _ = host.build_scene(vp, 1.0, Some(true), 0);
            let _ = host.build_scene(vp, 1.0, Some(true), 400_000_000);
            let drawer_rect = host.target_rect(TargetQuery::Drawer).expect("open layers drawer");
            let disclosure_rect = host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
                (matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(_), Panel::Layers))
                    && matches!(host.latest_layout().parts.panel(*hit)?.1, PanelPart::Action { action: UiAction::Customize { action: CustomizationAction::ToggleLayerDrawerProperties }, .. }))
                    .then_some(*r)
            }).expect("layers drawer disclosure hit");
            let blend_rect = host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
                (matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(_), Panel::Layers))
                    && matches!(host.latest_layout().parts.panel(*hit)?.1, PanelPart::LayerBlendButton { .. }))
                    .then_some(*r)
            }).expect("layers drawer blend button");

            let scale = DrawerScale::from_tile_height(style.size()[1]);
            let metrics = layer_ui_kit::CAPY_METRICS.for_drawer(scale);
            assert_eq!(blend_rect.x - drawer_rect.x, metrics.drawer.layer_edge_inset, "{style:?}: blend left");
            assert_eq!(blend_rect.y - drawer_rect.y, metrics.drawer.layer_edge_inset, "{style:?}: blend top");

            let hover = [disclosure_rect.x + disclosure_rect.width * 0.5, disclosure_rect.y + disclosure_rect.height * 0.5];
            let _ = host.pointer_hover_with(Some(hover), None, ctk::KeyModifiers::default(), 410_000_000);
            let built = host.build_scene(vp, 1.0, Some(true), 420_000_000);

            let icon_center_x = |name: &str| {
                built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                    DrawCmd::Icon { icon, .. } if icon.as_str() == name => {
                        let world = cmd.world_bounds(&built.scene.transforms);
                        (world.x >= drawer_rect.x - 0.5 && world.max_x() <= drawer_rect.max_x() + 0.5
                            && world.y >= drawer_rect.y - 0.5 && world.max_y() <= drawer_rect.max_y() + 0.5)
                            .then_some(world.x + world.width * 0.5)
                    }
                    _ => None,
                })
            };
            let props_cx = icon_center_x("layer-properties-symbolic").expect("disclosure icon");
            let new_cx = icon_center_x("layer-add-layer-symbolic").expect("footer new-layer icon");
            assert!((props_cx - new_cx).abs() < 0.01, "{style:?}: props {props_cx} vs new-layer {new_cx}");

            let drawer_radii = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                DrawCmd::GlassPanel { radii, .. } if cmd.world_bounds(&built.scene.transforms) == drawer_rect => Some(*radii),
                _ => None,
            }).expect("drawer glass surface");
            let expected_radii = ctk_scene::Radii::new(0.0, 0.0, drawer_radii.0[2], drawer_radii.0[3]);
            let fill_radii = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                DrawCmd::QuadSdf { radii, .. } if cmd.world_bounds(&built.scene.transforms) == disclosure_rect => Some(*radii),
                _ => None,
            }).expect("hovered disclosure fill quad");
            assert_eq!(fill_radii, expected_radii, "{style:?}: disclosure fill radii");
        }

        let phone_vp = [390.0_f32, 844.0_f32];
        let mut session = UiSession::blank_localized(StubRenderer, [390, 844], Platform::Android, Localizer::shared(UiLanguage::English)).unwrap();
        let mut layout = WorkspacePreset::Illustrator.layout(Platform::Android);
        layout.phone_grid = Some(WorkspacePreset::Illustrator.phone_grid_from(1));
        let _ = session.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
        let _ = session.finish_workspace_startup();
        session.set_host_attention(true);
        session.set_viewport(phone_vp, [390, 844]).unwrap();
        let layers_tile = snap(&mut session, None, 1).phone_bar.as_deref().unwrap().tiles.iter()
            .find(|t| t.kind == layer_ui::PhoneTileKind::Control(ToolbarControl::Panel { panel: Panel::Layers })).unwrap().id;
        session.dispatch(UiAction::Phone { action: layer_ui::PhoneAction::ActivateTile { id: layers_tile } }).unwrap();
        let mut host = WorkspaceHost::with_platform(Platform::Android);
        host.update_snapshot(snap(&mut session, None, 2), 0);
        let _ = host.build_scene(phone_vp, 1.0, Some(true), 0);
        let _ = host.build_scene(phone_vp, 1.0, Some(true), 500_000_000);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);
        let disclosure_rect = host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
            (matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(_), Panel::Layers))
                && matches!(host.latest_layout().parts.panel(*hit)?.1, PanelPart::Action { action: UiAction::Customize { action: CustomizationAction::ToggleLayerDrawerProperties }, .. }))
            .then_some(*r)
        }).expect("phone layers sheet disclosure hit");
        let press = [disclosure_rect.x + disclosure_rect.width * 0.5, disclosure_rect.y + disclosure_rect.height * 0.5];
        let _ = host.dispatch_pointer(ctk::PointerEvent::from_source(
            ctk::PointerSource::Touch { id: 1 }, ctk::PointerPhase::Down, press, phone_vp, 520_000_000,
        ));
        let built = host.build_scene(phone_vp, 1.0, Some(true), 540_000_000);
        let (fill_radii, clip_id) = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::QuadSdf { radii, fill, clip: Some(clip), .. } if fill[3] > 0.0 && cmd.world_bounds(&built.scene.transforms) == disclosure_rect => Some((*radii, *clip)),
            _ => None,
        }).expect("pressed phone disclosure fill quad inside sheet clip");
        let clip_radii = built.scene.clips.get(clip_id).expect("sheet clip").radii;
        assert!(clip_radii.0[2] > 0.0 && clip_radii.0[3] > 0.0, "phone sheet clip must round bottom corners: {clip_radii:?}");
        assert_eq!(fill_radii, ctk_scene::Radii::ZERO, "phone disclosure fill must keep zero bottom radii inside sheet clip");
    }

    #[test]
    fn outside_popup_openers_close_open_drawers_while_inside_and_open_popups_keep_them() {
        use crate::{
            header::HeaderPart,
            hit::{ComponentKey, PanelSlot},
            host::AppOutputOp,
            overlays::OverlayPart,
            panels::{PanelPart, SessionCommand},
            popup::AppPopupKey,
            workspace::WorkspacePart,
        };
        use ctk::{MouseButton, PointerPhase, PointerSource};
        use layer_ui::{
            ApplicationMenu, CommandId, DockTarget, DrawerAnchor, DrawerDismissal, Edge, HeaderItem,
            HeaderZone, LayerGesture, Panel, PhoneTileKind, TileAnchor, ToolbarControl,
        };
        use layer_ui_kit::components::header::phone::PhonePart;

        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum DrawerKind { Tile, TitleBar, Column }

        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum DesktopOpener {
            Burger,
            FileMenuLabel,
            WorkspaceCompact,
            WorkspaceOptions,
            HeaderOverflow,
            DrawingSelector,
            HeaderToolMenu,
            CanvasBarMenu,
            SettingsBarMenu,
            SettingsBarMore,
            ToolbarToolMenu,
            ToolbarToolOptionsMenu,
            DockedPanelMenu,
            DockedLayerBlend,
            ContextMenu,
            ZoomPopover,
        }

        let enrich = |session: &UiSession<StubRenderer>, snapshot: &mut Arc<UiSnapshot>| {
            let s = Arc::make_mut(snapshot);
            let layout = Arc::make_mut(&mut s.layout);
            layout.workspace_ready = true;
            layout.workspace_switcher = (0..3)
                .map(|i| layer_ui::WorkspaceChoice { id: format!("ws-{i}"), name: format!("Space {i}") })
                .collect();
            layout.workspace_id = Some("ws-0".into());
            let show = |id: &str| UiAction::WorkspaceManager {
                command: layer_ui::WorkspaceCommand::ShowInSwitcher { id: id.into(), visible: true },
            };
            let menu = |title: &str, item: &str, action: UiAction| {
                Some(Arc::new(layer_ui::ContextMenu {
                    title: title.into(),
                    sections: vec![vec![layer_ui::ContextMenuItem::command(item, action)]],
                }))
            };
            s.workspace_switcher_menu = menu("Workspaces", "Space 2", show("ws-2"));
            s.workspace_switcher_options = menu("Workspace options", "Space 2", show("ws-2"));
            let labels: Vec<_> = (1..=10)
                .map(|id| layer_ui::DocumentTabLabel {
                    id,
                    title: format!("Drawing {id}"),
                    location: String::new(),
                    uri: None,
                    export_uri: None,
                    modified: false,
                })
                .collect();
            Arc::make_mut(&mut s.document).tabs = labels
                .iter()
                .map(|label| layer_ui::DocumentTab {
                    id: label.id.to_string(),
                    title: label.title.clone(),
                    active: label.id == 1,
                    modified: false,
                    location: String::new(),
                    width: 1024,
                    height: 768,
                })
                .collect();
            s.drawing_selector_menu = Some(Arc::new(
                layer_ui::DrawingSelector::new(
                    &labels,
                    1,
                    &session.command(CommandId::NewDocument),
                    session.localization(),
                )
                .context_menu(),
            ));
        };

        struct Harness {
            session: UiSession<StubRenderer>,
            host: WorkspaceHost,
            router: crate::tests::TestRouter,
            snap: Arc<UiSnapshot>,
            vp: [f32; 2],
            seq: u64,
            now: u64,
            last_popup_fact: bool,
            desktop: bool,
        }

        impl Harness {
            fn build_scene(&mut self) -> crate::BuiltScene {
                let built = self.host.build_scene(self.vp, 1.0, Some(true), self.now);
                if let Some((_, facts, _)) = &built.chrome {
                    self.last_popup_fact = facts.popup_open;
                }
                self.router.sync(built.scene.hit_regions.clone());
                built
            }

            fn publish(&mut self, enrich: &impl Fn(&UiSession<StubRenderer>, &mut Arc<UiSnapshot>)) {
                self.seq += 1;
                self.snap = snap(&mut self.session, Some(&self.snap), self.seq);
                if self.desktop {
                    enrich(&self.session, &mut self.snap);
                }
                self.host.update_snapshot(self.snap.clone(), self.now);
            }

            fn sync(&mut self, enrich: &impl Fn(&UiSession<StubRenderer>, &mut Arc<UiSnapshot>)) {
                for _ in 0..6 {
                    self.now += 20_000_000;
                    let built = self.build_scene();
                    let mut changed = false;
                    for action in built.actions {
                        if self.session.dispatch(action).is_ok() {
                            changed = true;
                        }
                    }
                    if !self.snap.customization.column_drawers.is_empty()
                        && let Ok(change) = self.session.dispatch(super::measure_column_drawers_action(&self.snap, self.vp))
                        && change.regions != 0
                    {
                        changed = true;
                    }
                    if !changed && let Some(due) = self.host.next_timer_ns() {
                        self.now = self.now.max(due);
                        for action in self.host.tick_timers(self.now).into_ui_actions() {
                            if self.session.dispatch(action).is_ok() {
                                changed = true;
                            }
                        }
                    }
                    if !changed { break; }
                    self.publish(enrich);
                }
                self.now += 400_000_000;
                for _ in 0..2 {
                    self.now += 20_000_000;
                    let _ = self.build_scene();
                }
            }

            fn apply_outcome(&mut self, out: crate::UiEventOutcome, enrich: &impl Fn(&UiSession<StubRenderer>, &mut Arc<UiSnapshot>)) {
                for op in out.ops {
                    match op {
                        AppOutputOp::Action(SessionCommand::Ui { action, .. }) => {
                            let _ = self.session.dispatch(action);
                        }
                        AppOutputOp::Action(SessionCommand::Chrome { event, facts, viewport }) => {
                            self.last_popup_fact = facts.popup_open;
                            let _ = self.session.input(layer_ui::UiInput::Chrome { event, facts, viewport });
                        }
                        _ => {}
                    }
                }
                self.publish(enrich);
                let _ = self.build_scene();
            }

            fn press(&mut self, pos: [f32; 2], phase: PointerPhase, enrich: &impl Fn(&UiSession<StubRenderer>, &mut Arc<UiSnapshot>)) {
                self.now += 20_000_000;
                let out = self.router.mouse(&mut self.host, phase, pos, self.vp, 1.0, self.now);
                self.apply_outcome(out, enrich);
            }

            fn click(&mut self, rect: ctk_scene::Rect, enrich: &impl Fn(&UiSession<StubRenderer>, &mut Arc<UiSnapshot>)) {
                let pos = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
                self.press(pos, PointerPhase::Down, enrich);
                self.press(pos, PointerPhase::Up, enrich);
            }

            fn secondary_click(&mut self, rect: ctk_scene::Rect, enrich: &impl Fn(&UiSession<StubRenderer>, &mut Arc<UiSnapshot>)) {
                self.now += 20_000_000;
                let pos = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
                let out = self.host.secondary_click_for_scene(
                    ctk::SecondaryClickEvent {
                        source: PointerSource::Mouse { button: MouseButton::Secondary },
                        pos,
                        modifiers: ctk::KeyModifiers::default(),
                        now_ns: self.now,
                    },
                    0,
                    None,
                );
                self.apply_outcome(out, enrich);
            }

            fn drawer_open(&self, kind: DrawerKind) -> bool {
                match kind {
                    DrawerKind::Tile | DrawerKind::TitleBar => self.session.state().customization.drawer.is_some(),
                    DrawerKind::Column => !self.session.state().customization.column_drawers.is_empty(),
                }
            }
        }

        let setup_desktop = |kind: DrawerKind, opener: DesktopOpener, panel: Panel| -> Harness {
            let mut vp = if opener == DesktopOpener::HeaderOverflow { [760.0, 900.0] } else { [1600.0, 1000.0] };
            let mut session = UiSession::blank_localized(
                StubRenderer,
                [vp[0] as u32, vp[1] as u32],
                Platform::Gtk,
                Localizer::shared(UiLanguage::English),
            ).unwrap();
            let mut layout = WorkspacePreset::Illustrator.layout(Platform::Gtk);
            if matches!(opener, DesktopOpener::SettingsBarMenu | DesktopOpener::SettingsBarMore) {
                layout.settings_presentation = Some(layer_ui::SettingsPresentation::FixedBar);
                let _ = layout.set_panel_visible(Panel::ToolSettings, false);
            }
            layout.canvas_info.visible = true;
            if matches!(opener, DesktopOpener::FileMenuLabel | DesktopOpener::WorkspaceCompact) {
                for z in &mut layout.header.zones { z.retain(|e| e.item != HeaderItem::Menu); }
                if !layout.header.entries().any(|e| e.item == HeaderItem::MenuLabels) {
                    layout.header.add(HeaderZone::Left, None, &[HeaderItem::MenuLabels]).unwrap();
                }
            } else {
                for z in &mut layout.header.zones { z.retain(|e| e.item != HeaderItem::MenuLabels); }
                if !layout.header.entries().any(|e| e.item == HeaderItem::Menu) {
                    layout.header.add(HeaderZone::Left, None, &[HeaderItem::Menu]).unwrap();
                }
            }
            if !layout.header.entries().any(|e| e.item == HeaderItem::Workspaces) {
                layout.header.add(HeaderZone::Right, None, &[HeaderItem::Workspaces]).unwrap();
            }
            if opener == DesktopOpener::HeaderToolMenu {
                layout.header.add(HeaderZone::Left, None, &[HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::OneFingerDrag } }]).unwrap();
            }
            if opener == DesktopOpener::HeaderOverflow {
                let extra = [
                    CommandId::Undo, CommandId::Redo, CommandId::Cut, CommandId::Copy, CommandId::Fill,
                    CommandId::ZoomIn, CommandId::ZoomOut, CommandId::FitCanvas, CommandId::ActualPixels,
                ].map(|command| HeaderItem::Tool { control: ToolbarControl::Command { command } });
                layout.header.add(HeaderZone::Right, None, &extra).unwrap();
            }
            let header_drawer_item = HeaderItem::Tool { control: ToolbarControl::Panel { panel } };
            if kind == DrawerKind::TitleBar && !layout.header.entries().any(|e| e.item == header_drawer_item) {
                layout.header.add(HeaderZone::Center, None, &[header_drawer_item]).unwrap();
            }
            let mut bar_controls = vec![
                ToolbarControl::Panel { panel },
                ToolbarControl::Command { command: CommandId::OneFingerDrag },
            ];
            if opener == DesktopOpener::ToolbarToolOptionsMenu {
                bar_controls.push(ToolbarControl::TOOL_OPTIONS);
            }
            let bar = layout.add_toolbar(None, "AuditBar", &bar_controls).unwrap();
            let bar_tile = layout.panel(bar).unwrap().tiles()[0].id;
            if opener == DesktopOpener::DockedPanelMenu || (opener == DesktopOpener::DockedLayerBlend && kind == DrawerKind::Column) {
                let left_group = layout.panel_group(Panel::ToolSettings)
                    .or_else(|| layout.panel_group(Panel::Brushes))
                    .expect("left docked group");
                layout.add_panel_to_group(Panel::Histogram, left_group).unwrap();
            }
            if kind == DrawerKind::Column && layout.panel_group(panel).is_none() {
                if let Some(group) = layout.panel_group(Panel::Layers)
                    .or_else(|| layout.panel_group(Panel::Navigator))
                    .or_else(|| layout.panel_group(Panel::Color))
                {
                    let _ = layout.add_panel_to_group(panel, group);
                } else {
                    let _ = layout.move_panel(vp, panel, DockTarget::Edge { edge: Edge::Right, outer: false });
                }
            }

            let capture = WorkspaceCapture::from_template(&layout).unwrap();
            let prepared = PreparedWorkspace::new(capture).unwrap();
            let _ = session.adopt_workspace(prepared).unwrap();
            let _ = session.finish_workspace_startup();
            session.set_host_attention(true);
            session.set_viewport(vp, [vp[0] as u32, vp[1] as u32]).unwrap();

            if matches!(opener, DesktopOpener::SettingsBarMenu | DesktopOpener::SettingsBarMore | DesktopOpener::ToolbarToolOptionsMenu) {
                session.dispatch(UiAction::Invoke { command: CommandId::Fill }).unwrap();
            }
            if opener == DesktopOpener::CanvasBarMenu {
                session.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
                session.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
            }
            if opener == DesktopOpener::DockedPanelMenu
                && let Some(group) = session.state().workspace.layout.panel_group(Panel::Histogram)
            {
                session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Histogram }).unwrap();
            }
            if opener == DesktopOpener::DockedLayerBlend
                && let Some(group) = session.state().workspace.layout.panel_group(Panel::Layers)
            {
                let _ = session.dispatch(UiAction::Customize {
                    action: CustomizationAction::SetColumnCollapsed { group, collapsed: false },
                });
                session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Layers }).unwrap();
            }

            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            let mut s0 = snap(&mut session, None, 1);
            enrich(&session, &mut s0);
            if opener == DesktopOpener::WorkspaceCompact {
                let ws_id = s0.layout.workspace.layout.header.entries()
                    .find(|e| e.item == HeaderItem::Workspaces).unwrap().id;
                vp[0] = (500..1600).step_by(20).map(|w| w as f32).find(|w| {
                    let geom = crate::header::resolve_header_geometry(&s0, *w);
                    geom.items.iter().any(|item| item.id == ws_id) && geom.compact.contains(&ws_id)
                }).expect("width where Workspaces is compact");
            }
            host.update_snapshot(s0.clone(), 0);
            let mut h = Harness { session, host, router: crate::tests::TestRouter::new(), snap: s0, vp, seq: 1, now: 0, last_popup_fact: false, desktop: true };
            h.sync(&enrich);

            match kind {
                DrawerKind::Tile => {
                    h.session.dispatch(UiAction::Customize {
                        action: CustomizationAction::ToggleToolDrawer { anchor: TileAnchor { panel: bar, tile: bar_tile } },
                    }).unwrap();
                    assert_eq!(h.session.state().customization.drawer.as_ref().unwrap().dismissal, DrawerDismissal::OutsideContact);
                }
                DrawerKind::TitleBar => {
                    let id = h.session.state().workspace.layout.header.entries()
                        .find(|e| e.item == header_drawer_item)
                        .expect("header drawer item").id;
                    h.session.dispatch(UiAction::ActivateHeaderItem { id }).unwrap();
                    assert_eq!(h.session.state().customization.drawer.as_ref().unwrap().dismissal, DrawerDismissal::OutsideContact);
                }
                DrawerKind::Column => {
                    let group = h.session.state().workspace.layout.panel_group(panel)
                        .expect("column drawer group");
                    h.session.dispatch(UiAction::Customize {
                        action: CustomizationAction::SetColumnCollapsed { group, collapsed: true },
                    }).unwrap();
                    let column = h.session.state().workspace.layout.collapsed_column_for_group(group).unwrap();
                    h.session.dispatch(UiAction::Customize {
                        action: CustomizationAction::SetColumnDrawers { column, drawers: true },
                    }).unwrap();
                    h.session.dispatch(UiAction::Customize {
                        action: CustomizationAction::SetColumnAutoHide { column, auto_hide: true },
                    }).unwrap();
                    h.session.dispatch(UiAction::Customize {
                        action: CustomizationAction::ToggleColumnDrawer { group, panel },
                    }).unwrap();
                    assert_eq!(h.session.state().customization.column_drawers[0].dismissal, DrawerDismissal::OutsideContact);
                }
            }
            h.publish(&enrich);
            h.sync(&enrich);
            assert!(h.drawer_open(kind), "{kind:?}/{opener:?}: drawer must start open");
            assert!(!h.host.popup_open(), "{kind:?}/{opener:?}: no popup before press");
            h
        };

        let find_desktop_opener = |h: &Harness, opener: DesktopOpener| -> ctk_scene::Rect {
            let layout = h.host.latest_layout();
            match opener {
                DesktopOpener::Burger => layout.hits.iter().find_map(|(r, hit)| {
                    matches!(layout.parts.header(*hit), Some(HeaderPart::MenuButton(ApplicationMenu::Primary))).then_some(*r)
                }).expect("burger rect"),
                DesktopOpener::FileMenuLabel => layout.hits.iter().find_map(|(r, hit)| {
                    matches!(layout.parts.header(*hit), Some(HeaderPart::MenuButton(ApplicationMenu::File))).then_some(*r)
                }).expect("File menu label rect"),
                DesktopOpener::WorkspaceCompact => layout.hits.iter().find_map(|(r, hit)| {
                    matches!(layout.parts.header(*hit), Some(HeaderPart::WorkspaceCompact)).then_some(*r)
                }).expect("compact workspace switcher rect"),
                DesktopOpener::WorkspaceOptions => layout.hits.iter().find_map(|(r, hit)| {
                    matches!(layout.parts.header(*hit), Some(HeaderPart::WorkspaceOptions)).then_some(*r)
                }).expect("workspace options rect"),
                DesktopOpener::HeaderOverflow => layout.hits.iter().find_map(|(r, hit)| {
                    matches!(layout.parts.header(*hit), Some(HeaderPart::Overflow { .. })).then_some(*r)
                }).expect("header overflow rect"),
                DesktopOpener::DrawingSelector => layout.hits.iter().find_map(|(r, hit)| {
                    matches!(layout.parts.header(*hit), Some(HeaderPart::DrawingTabCompact { .. })).then_some(*r)
                }).expect("compact drawing selector rect"),
                DesktopOpener::HeaderToolMenu => layout.hits.iter().find_map(|(r, hit)| {
                    matches!(layout.parts.header(*hit), Some(HeaderPart::Item { item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::OneFingerDrag } }, .. })).then_some(*r)
                }).expect("header OneFingerDrag tool rect"),
                DesktopOpener::CanvasBarMenu => layout.hits.iter().find_map(|(r, hit)| {
                    (layout.parts.with_overlay(*hit, |p| matches!(p, OverlayPart::CanvasBarMenu { enabled: true, .. })) == Some(true)).then_some(*r)
                }).expect("canvas bar menu button rect"),
                DesktopOpener::SettingsBarMenu => layout.hits.iter_entries().find_map(|(r, _, owner, hit)| {
                    (matches!(owner, ComponentKey::Panel(PanelSlot::SettingsBar, Panel::ToolSettings))
                        && matches!(layout.parts.panel(*hit)?.1, PanelPart::Menu { .. }))
                    .then_some(*r)
                }).expect("settings bar dropdown rect"),
                DesktopOpener::SettingsBarMore => layout.hits.iter_entries().find_map(|(r, _, owner, hit)| {
                    (matches!(owner, ComponentKey::Panel(PanelSlot::SettingsBar, Panel::ToolSettings))
                        && matches!(layout.parts.panel(*hit)?.1, PanelPart::LocalButton { key } if key == crate::panels::tool_settings::SETTINGS_BAR_MORE_KEY))
                    .then_some(*r)
                }).expect("settings bar more button rect"),
                DesktopOpener::ToolbarToolMenu => layout.hits.iter_entries().find_map(|(r, _, owner, hit)| {
                    (matches!(owner, ComponentKey::Panel(PanelSlot::Group(_), _))
                        && matches!(layout.parts.panel(*hit)?.1, PanelPart::ToolbarTile { control: ToolbarControl::Command { command: CommandId::OneFingerDrag }, .. }))
                    .then_some(*r)
                }).expect("toolbar OneFingerDrag tile rect"),
                DesktopOpener::ToolbarToolOptionsMenu => layout.hits.iter_entries().find_map(|(r, _, owner, hit)| {
                    (matches!(owner, ComponentKey::Panel(PanelSlot::Group(_), Panel::CustomToolbar(_)))
                        && matches!(layout.parts.panel(*hit)?.1, PanelPart::Menu { .. }))
                    .then_some(*r)
                }).expect("toolbar ToolOptions dropdown rect"),
                DesktopOpener::DockedPanelMenu => layout.hits.iter_entries().find_map(|(r, _, owner, hit)| {
                    (matches!(owner, ComponentKey::Panel(PanelSlot::Group(_), Panel::Histogram))
                        && matches!(layout.parts.panel(*hit)?.1, PanelPart::Menu { .. }))
                    .then_some(*r)
                }).expect("docked Histogram dropdown rect"),
                DesktopOpener::DockedLayerBlend => layout.hits.iter_entries().find_map(|(r, _, owner, hit)| {
                    (matches!(owner, ComponentKey::Panel(PanelSlot::Group(_), Panel::Layers))
                        && matches!(layout.parts.panel(*hit)?.1, PanelPart::LayerBlendButton { .. }))
                    .then_some(*r)
                }).expect("docked Layers blend button rect"),
                DesktopOpener::ContextMenu => layout.hits.iter().find_map(|(r, hit)| {
                    matches!(layout.parts.workspace(*hit), Some(WorkspacePart::PanelTab { panel: Panel::ToolSettings, .. })).then_some(*r)
                }).expect("docked ToolSettings tab rect"),
                DesktopOpener::ZoomPopover => layout.hits.iter().find_map(|(r, hit)| {
                    matches!(layout.parts.workspace(*hit), Some(WorkspacePart::CanvasViewInfo)).then_some(*r)
                }).expect("zoom readout pill rect"),
            }
        };

        let openers = [
            DesktopOpener::Burger,
            DesktopOpener::FileMenuLabel,
            DesktopOpener::WorkspaceCompact,
            DesktopOpener::WorkspaceOptions,
            DesktopOpener::HeaderOverflow,
            DesktopOpener::DrawingSelector,
            DesktopOpener::HeaderToolMenu,
            DesktopOpener::CanvasBarMenu,
            DesktopOpener::SettingsBarMenu,
            DesktopOpener::SettingsBarMore,
            DesktopOpener::ToolbarToolMenu,
            DesktopOpener::ToolbarToolOptionsMenu,
            DesktopOpener::DockedPanelMenu,
            DesktopOpener::DockedLayerBlend,
            DesktopOpener::ContextMenu,
            DesktopOpener::ZoomPopover,
        ];
        for kind in [DrawerKind::Tile, DrawerKind::TitleBar, DrawerKind::Column] {
            for opener in openers {
                let panel = if opener == DesktopOpener::DockedLayerBlend { Panel::Histogram } else { Panel::Layers };
                let mut h = setup_desktop(kind, opener, panel);
                let rect = find_desktop_opener(&h, opener);
                if opener == DesktopOpener::ContextMenu {
                    h.secondary_click(rect, &enrich);
                } else {
                    h.click(rect, &enrich);
                }
                assert!(!h.drawer_open(kind), "{kind:?} x {opener:?}: outside popup opener must close open drawer");
                assert!(h.host.popup_open(), "{kind:?} x {opener:?}: opener must open its popup");
                assert!(h.last_popup_fact, "{kind:?} x {opener:?}: session must learn popup_open = true");
            }
        }

        for kind in [DrawerKind::Tile, DrawerKind::TitleBar, DrawerKind::Column] {
            let mut h = setup_desktop(kind, DesktopOpener::Burger, Panel::Layers);
            let drawer_rect = match kind {
                DrawerKind::Tile | DrawerKind::TitleBar => h.host.target_rect(TargetQuery::Drawer).expect("drawer rect"),
                DrawerKind::Column => h.host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
                    (matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(_), Panel::Layers))
                        && matches!(h.host.latest_layout().parts.panel(*hit)?.1, PanelPart::ScrollArea { .. }))
                    .then_some(*r)
                }).expect("column drawer scroll rect"),
            };
            h.click(ctk_scene::Rect::new(drawer_rect.x + drawer_rect.width * 0.5, drawer_rect.y + drawer_rect.height * 0.5, 2.0, 2.0), &enrich);
            assert!(h.drawer_open(kind), "{kind:?}: press inside drawer keeps it open");

            if let Some(conn) = h.host.latest_layout().drawers.iter().find_map(|d| d.outline().1) {
                h.click(layer_ui_kit::bounds_to_rect(conn), &enrich);
                assert!(h.drawer_open(kind), "{kind:?}: press on drawer connection keeps it open");
            }

            let blend_rect = h.host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
                (matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(_), Panel::Layers))
                    && matches!(h.host.latest_layout().parts.panel(*hit)?.1, PanelPart::LayerBlendButton { .. }))
                .then_some(*r)
            }).expect("drawer blend button");
            h.click(blend_rect, &enrich);
            assert!(h.drawer_open(kind), "{kind:?}: opening Layers blend dropdown keeps drawer open");
            assert!(matches!(h.host.active_menu_popup().map(|m| &m.kind), Some(ctk::PopupKind::Menu { menu: AppPopupKey::LayerBlend { .. }, .. })), "{kind:?}: blend menu open");

            let item_rect = h.host.active_menu_popup().unwrap().items.iter()
                .find(|i| i.enabled && !i.heading && i.action.is_some())
                .expect("enabled blend item").rect;
            let pick = h.host.popup_pointer_click(h.host.menu_row_center(item_rect));
            h.apply_outcome(pick, &enrich);
            assert!(h.drawer_open(kind), "{kind:?}: clicking inside blend dropdown keeps drawer open");
            assert!(!h.host.popup_open(), "{kind:?}: blend menu closed after pick");

            h.click(blend_rect, &enrich);
            assert!(h.host.popup_open(), "{kind:?}: blend menu reopened");
            let burger_rect = find_desktop_opener(&h, DesktopOpener::Burger);
            h.click(burger_rect, &enrich);
            assert!(h.drawer_open(kind), "{kind:?}: press while blend menu is open only dismisses the menu, keeping drawer open");
            assert!(!h.host.popup_open() && !h.last_popup_fact, "{kind:?}: blend menu dismissed and session notified");

            let layer_id = h.session.state().layers[0].id;
            let document_epoch = h.session.state().document_file.epoch;
            let layers_mount = h.host.latest_layout().hits.iter_entries().find_map(|(_, _, owner, hit)| {
                matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(_), Panel::Layers)).then_some(hit.mount)
            }).expect("drawer layers mount");
            h.session.dispatch(UiAction::LayerGesture {
                document_epoch,
                document_revision: None,
                surface: ctk::hash_key(layers_mount),
                gesture: LayerGesture::Opacity(layer_id),
            }).unwrap();
            h.publish(&enrich);
            h.sync(&enrich);
            assert!(h.host.popup_open(), "{kind:?}: opacity popover open");
            let receipt = crate::panels::layers::opacity_receipt(&h.snap).expect("opacity receipt");
            let popover_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                matches!(h.host.latest_layout().parts.panel(*hit), Some((Panel::Layers, PanelPart::Local { key })) if key == receipt).then_some(*r)
            }).expect("opacity popover rect");
            h.press([popover_rect.x + 6.0, popover_rect.y + 6.0], PointerPhase::Down, &enrich);
            assert!(h.drawer_open(kind), "{kind:?}: press inside already-open opacity popover keeps drawer open");

            let mut hist = setup_desktop(kind, DesktopOpener::Burger, Panel::Histogram);
            let hist_menu = hist.host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
                (matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(_), Panel::Histogram))
                    && matches!(hist.host.latest_layout().parts.panel(*hit)?.1, PanelPart::Menu { .. }))
                .then_some(*r)
            }).expect("drawer Histogram dropdown");
            hist.click(hist_menu, &enrich);
            assert!(hist.drawer_open(kind), "{kind:?}: Down-opening dropdown inside drawer keeps drawer open");
            assert!(hist.host.popup_open(), "{kind:?}: Histogram dropdown opened");

            let mut pal = setup_desktop(kind, DesktopOpener::Burger, Panel::Palettes);
            let swatch = pal.host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
                (matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(_), Panel::Palettes))
                    && matches!(pal.host.latest_layout().parts.panel(*hit)?.1, PanelPart::PaletteSwatch { .. }))
                .then_some(*r)
            }).expect("drawer palette swatch");
            pal.secondary_click(swatch, &enrich);
            assert!(pal.drawer_open(kind), "{kind:?}: secondary click inside drawer keeps drawer open");
            assert!(pal.host.popup_open(), "{kind:?}: swatch context menu opened");
        }

        #[derive(Clone, Copy, Debug)]
        enum PhoneOpener { MenuTile, OneFingerDragTile, CanvasBarMenu, SettingsBarMenu }

        for opener in [PhoneOpener::MenuTile, PhoneOpener::OneFingerDragTile, PhoneOpener::CanvasBarMenu, PhoneOpener::SettingsBarMenu] {
            let vp = if matches!(opener, PhoneOpener::CanvasBarMenu | PhoneOpener::SettingsBarMenu) {
                [1400.0_f32, 390.0_f32]
            } else {
                [844.0_f32, 390.0_f32]
            };
            let mut session = UiSession::blank_localized(
                StubRenderer,
                [vp[0] as u32, vp[1] as u32],
                Platform::Android,
                Localizer::shared(UiLanguage::English),
            ).unwrap();
            let mut layout = WorkspacePreset::Illustrator.layout(Platform::Android);
            layout.phone_grid = Some(WorkspacePreset::Illustrator.phone_grid_from(1));
            if matches!(opener, PhoneOpener::OneFingerDragTile) {
                layout.insert_phone_tools(WorkspacePreset::Illustrator, None, &[ToolbarControl::Command { command: CommandId::OneFingerDrag }]).unwrap();
            }
            let capture = WorkspaceCapture::from_template(&layout).unwrap();
            let prepared = PreparedWorkspace::new(capture).unwrap();
            let _ = session.adopt_workspace(prepared).unwrap();
            let _ = session.finish_workspace_startup();
            session.set_host_attention(true);
            session.set_viewport(vp, [vp[0] as u32, vp[1] as u32]).unwrap();
            if matches!(opener, PhoneOpener::CanvasBarMenu) {
                session.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
                session.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
            }
            if matches!(opener, PhoneOpener::SettingsBarMenu) {
                session.dispatch(UiAction::Invoke { command: CommandId::Fill }).unwrap();
            }
            let mut host = WorkspaceHost::with_platform(Platform::Android);
            let s0 = snap(&mut session, None, 1);
            host.update_snapshot(s0.clone(), 0);
            let mut h = Harness { session, host, router: crate::tests::TestRouter::new(), snap: s0, vp, seq: 1, now: 0, last_popup_fact: false, desktop: false };
            h.sync(&enrich);

            let layers_tile = h.snap.phone_bar.as_deref().unwrap().tiles.iter()
                .find(|t| t.kind == PhoneTileKind::Control(ToolbarControl::Panel { panel: Panel::Layers }))
                .expect("phone Layers tile").id;
            h.session.dispatch(UiAction::Phone { action: layer_ui::PhoneAction::ActivateTile { id: layers_tile } }).unwrap();
            h.publish(&enrich);
            h.sync(&enrich);
            assert!(matches!(h.session.state().customization.drawer.as_ref().map(|d| (d.anchor, d.dismissal)), Some((DrawerAnchor::Phone { .. }, DrawerDismissal::OutsideContact))));

            let rect = {
                let layout = h.host.latest_layout();
                match opener {
                    PhoneOpener::MenuTile => {
                        let id = h.snap.phone_bar.as_deref().unwrap().tiles.iter()
                            .find(|t| t.kind == PhoneTileKind::Menu).unwrap().id;
                        layout.hits.iter().find_map(|(r, hit)| (layout.parts.phone(*hit) == Some(PhonePart::Tile(id))).then_some(*r)).expect("phone menu tile")
                    }
                    PhoneOpener::OneFingerDragTile => {
                        let id = h.snap.phone_bar.as_deref().unwrap().tiles.iter()
                            .find(|t| t.kind == PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::OneFingerDrag })).unwrap().id;
                        layout.hits.iter().find_map(|(r, hit)| (layout.parts.phone(*hit) == Some(PhonePart::Tile(id))).then_some(*r)).expect("phone OneFingerDrag tile")
                    }
                    PhoneOpener::CanvasBarMenu => layout.hits.iter().find_map(|(r, hit)| {
                        (layout.parts.with_overlay(*hit, |p| matches!(p, OverlayPart::CanvasBarMenu { enabled: true, .. })) == Some(true)).then_some(*r)
                    }).expect("phone canvas bar menu"),
                    PhoneOpener::SettingsBarMenu => layout.hits.iter_entries().find_map(|(r, _, owner, hit)| {
                        (matches!(owner, ComponentKey::Panel(PanelSlot::SettingsBar, Panel::ToolSettings))
                            && matches!(layout.parts.panel(*hit)?.1, PanelPart::Menu { .. }))
                        .then_some(*r)
                    }).expect("phone settings bar dropdown"),
                }
            };
            h.click(rect, &enrich);
            assert!(h.session.state().customization.drawer.is_none(), "Phone x {opener:?}: outside opener must close phone sheet");
            match opener {
                PhoneOpener::MenuTile | PhoneOpener::OneFingerDragTile => {
                    assert!(h.session.state().phone.menu, "Phone x {opener:?}: phone menu must open");
                }
                PhoneOpener::CanvasBarMenu | PhoneOpener::SettingsBarMenu => {
                    assert!(h.host.popup_open() && h.last_popup_fact, "Phone x {opener:?}: popup must open and report popup_open = true");
                }
            }
        }

        let vp = [844.0_f32, 390.0_f32];
        let mut session = UiSession::blank_localized(StubRenderer, [844, 390], Platform::Android, Localizer::shared(UiLanguage::English)).unwrap();
        let mut layout = WorkspacePreset::Illustrator.layout(Platform::Android);
        layout.phone_grid = Some(WorkspacePreset::Illustrator.phone_grid_from(1));
        let capture = WorkspaceCapture::from_template(&layout).unwrap();
        let _ = session.adopt_workspace(PreparedWorkspace::new(capture).unwrap()).unwrap();
        let _ = session.finish_workspace_startup();
        session.set_host_attention(true);
        session.set_viewport(vp, [vp[0] as u32, vp[1] as u32]).unwrap();
        let mut host = WorkspaceHost::with_platform(Platform::Android);
        let s0 = snap(&mut session, None, 1);
        host.update_snapshot(s0.clone(), 0);
        let mut ph = Harness { session, host, router: crate::tests::TestRouter::new(), snap: s0, vp, seq: 1, now: 0, last_popup_fact: false, desktop: false };
        ph.sync(&enrich);
        let layers_tile = ph.snap.phone_bar.as_deref().unwrap().tiles.iter()
            .find(|t| t.kind == PhoneTileKind::Control(ToolbarControl::Panel { panel: Panel::Layers })).unwrap().id;
        ph.session.dispatch(UiAction::Phone { action: layer_ui::PhoneAction::ActivateTile { id: layers_tile } }).unwrap();
        ph.publish(&enrich);
        ph.sync(&enrich);
        let sheet_scroll = ph.host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
            (matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(_), Panel::Layers))
                && matches!(ph.host.latest_layout().parts.panel(*hit)?.1, PanelPart::ScrollArea { .. }))
            .then_some(*r)
        }).expect("phone sheet scroll area");
        ph.click(ctk_scene::Rect::new(sheet_scroll.x + sheet_scroll.width * 0.5, sheet_scroll.y + sheet_scroll.height * 0.5, 2.0, 2.0), &enrich);
        assert!(ph.session.state().customization.drawer.is_some(), "Phone: press inside sheet keeps it open");

        let phone_blend = ph.host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
            (matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(_), Panel::Layers))
                && matches!(ph.host.latest_layout().parts.panel(*hit)?.1, PanelPart::LayerBlendButton { .. }))
            .then_some(*r)
        }).expect("phone sheet blend button");
        ph.click(phone_blend, &enrich);
        assert!(ph.session.state().customization.drawer.is_some(), "Phone: opening blend dropdown keeps sheet open");
        assert!(ph.host.popup_open(), "Phone: blend menu open");
        let item_rect = ph.host.active_menu_popup().unwrap().items.iter()
            .find(|i| i.enabled && !i.heading && i.action.is_some()).unwrap().rect;
        let pick = ph.host.popup_pointer_click(ph.host.menu_row_center(item_rect));
        ph.apply_outcome(pick, &enrich);
        assert!(ph.session.state().customization.drawer.is_some(), "Phone: picking blend item keeps sheet open");

        ph.click(phone_blend, &enrich);
        assert!(ph.host.popup_open(), "Phone: blend menu reopened");
        let menu_tile = ph.snap.phone_bar.as_deref().unwrap().tiles.iter()
            .find(|t| t.kind == PhoneTileKind::Menu).unwrap().id;
        let menu_rect = ph.host.latest_layout().hits.iter()
            .find_map(|(r, hit)| (ph.host.latest_layout().parts.phone(*hit) == Some(PhonePart::Tile(menu_tile))).then_some(*r))
            .expect("phone menu tile");
        ph.click(menu_rect, &enrich);
        assert!(ph.session.state().customization.drawer.is_some(), "Phone: press while blend menu is open keeps sheet open");
        assert!(!ph.host.popup_open() && !ph.last_popup_fact, "Phone: blend menu dismissed and session notified");
    }

    #[test]
    fn quick_menu_renders_all_tabs_preserves_top_left_supports_phone_pick_and_focus_return() {
        use layer_ui::{Panel, QuickMenuAction, QuickMenuNewTab, QuickMenuTabKey, STARTER_QUICK_MENU_ID, STARTER_QUICK_MENU_TOOLBAR_ID};
        use crate::{hit::{ComponentKey, DrawerId, PanelSlot}, panels::PanelPart};

        for dark in [false, true] {
            let vp = [1280.0, 800.0];
            let mut session = make_session();
            session.set_viewport(vp, [1280, 800]).unwrap();
            let mut host = WorkspaceHost::new();
            host.set_reduced_motion(true);
            let mut seq = 1;
            let mut snapshot = snap(&mut session, None, seq);
            host.update_snapshot(snapshot.clone(), 0);
            let _ = host.build_scene(vp, 1.0, Some(dark), 0);

            session.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([560.0, 340.0]) },
            }).unwrap();
            seq += 1;
            snapshot = snap(&mut session, Some(&snapshot), seq);
            host.update_snapshot(snapshot.clone(), 10_000_000);
            let built = host.build_scene(vp, 1.0, Some(dark), 20_000_000);

            let qm_rect = host.latest_layout().drawers.iter()
                .find(|d| matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. }))
                .map(|d| d.geometry.rect)
                .expect("quick menu drawer mounted");
            assert!(qm_rect.width > 150.0 && qm_rect.height > 150.0, "dark={dark}: starter tiles rect {qm_rect:?}");
            let plan = built.scene.hit_regions.canvas_plan().expect("quick menu outside dismissal");
            assert!(plan.mouse.blocks_canvas && plan.touch.blocks_canvas && !plan.pen.blocks_canvas);

            let brushes_tab = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                matches!(host.latest_layout().parts.workspace(*hit), Some(WorkspacePart::QuickMenuTab { panel: Panel::Brushes, .. })).then_some(*r)
            }).expect("Brushes quick menu tab");
            let tab_click = [brushes_tab.x + brushes_tab.width * 0.5, brushes_tab.y + brushes_tab.height * 0.5];
            let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, tab_click, vp, 30_000_000);
            let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, tab_click, vp, 40_000_000);
            for action in up.into_ui_actions() { session.dispatch(action).unwrap(); }
            seq += 1;
            snapshot = snap(&mut session, Some(&snapshot), seq);
            host.update_snapshot(snapshot.clone(), 50_000_000);
            let _ = host.build_scene(vp, 1.0, Some(dark), 60_000_000);
            let brushes_rect = host.latest_layout().drawers.iter()
                .find(|d| matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. }))
                .map(|d| d.geometry.rect)
                .expect("quick menu on Brushes tab");
            assert!((brushes_rect.x - qm_rect.x).abs() < 1.0 && (brushes_rect.y - qm_rect.y).abs() < 1.0,
                "dark={dark}: switching tabs keeps top-left corner ({qm_rect:?} vs {brushes_rect:?})");
            assert_eq!(snapshot.customization.quick_menu.as_ref().unwrap().tabs.as_ref().unwrap().active, Panel::Brushes);

            for panel in [Panel::QuickMenuToolbar(layer_ui::STARTER_TOOLS_TOOLBAR_ID), Panel::Color, Panel::Palettes] {
                session.dispatch(UiAction::QuickMenu {
                    action: QuickMenuAction::SelectTab { menu: STARTER_QUICK_MENU_ID, panel, top_left: None },
                }).unwrap();
                seq += 1;
                snapshot = snap(&mut session, Some(&snapshot), seq);
                host.update_snapshot(snapshot.clone(), 70_000_000);
                let _ = host.build_scene(vp, 1.0, Some(dark), 80_000_000);
                assert!(host.latest_layout().drawers.iter().any(|d| matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. })), "dark={dark}: {panel:?} renders");
            }

            session.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::AddTab { menu: STARTER_QUICK_MENU_ID, tab: QuickMenuNewTab::NewToolbar },
            }).unwrap();
            seq += 1;
            snapshot = snap(&mut session, Some(&snapshot), seq);
            host.update_snapshot(snapshot.clone(), 90_000_000);
            let _ = host.build_scene(vp, 1.0, Some(dark), 100_000_000);
            let has_add_tools = host.latest_layout().hits.iter_entries().any(|(_, _, owner, hit)| {
                matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), Panel::QuickMenuToolbar(_)))
                    && matches!(host.latest_layout().parts.panel(*hit), Some((_, PanelPart::Action { action: UiAction::Customize { action: CustomizationAction::InsertTools { .. } }, .. })))
            });
            assert!(has_add_tools, "dark={dark}: empty quick menu toolbar shows Add Tools…");

            session.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();
            seq += 1;
            snapshot = snap(&mut session, Some(&snapshot), seq);
            host.update_snapshot(snapshot.clone(), 110_000_000);
            let _ = host.build_scene(vp, 1.0, Some(dark), 120_000_000);
            assert!(host.latest_layout().drawers.iter().all(|d| !matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. })));
        }

        let phone_vp = [390.0, 844.0];
        let mut phone = UiSession::blank_localized(StubRenderer, [390, 844], Platform::Android, Localizer::shared(UiLanguage::English)).unwrap();
        let mut layout = WorkspacePreset::Illustrator.layout(Platform::Android);
        layout.phone_grid = Some(WorkspacePreset::Illustrator.phone_grid_from(1));
        let _ = phone.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
        let _ = phone.finish_workspace_startup();
        phone.set_host_attention(true);
        phone.set_viewport(phone_vp, [390, 844]).unwrap();
        phone.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: Some(QuickMenuTabKey::Toolbar { id: STARTER_QUICK_MENU_TOOLBAR_ID }), origin: Some([195.0, 420.0]) },
        }).unwrap();
        let mut phone_host = WorkspaceHost::with_platform(Platform::Android);
        phone_host.set_reduced_motion(true);
        phone_host.update_snapshot(snap(&mut phone, None, 1), 0);
        let built = phone_host.build_scene(phone_vp, 1.0, Some(true), 10_000_000);
        let phone_qm = phone_host.latest_layout().drawers.iter()
            .find(|d| matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. }))
            .map(|d| d.geometry.rect)
            .expect("phone quick menu drawer mounted");
        assert!(phone_qm.x >= 0.0 && phone_qm.max_x() <= phone_vp[0] + 0.5 && phone_qm.y >= 0.0 && phone_qm.max_y() <= phone_vp[1] + 0.5,
            "phone quick menu stays inside viewport: {phone_qm:?}");
        let phone_plan = built.scene.hit_regions.canvas_plan().expect("phone quick menu dismissal");
        assert!(phone_plan.mouse.blocks_canvas && phone_plan.touch.blocks_canvas && !phone_plan.pen.blocks_canvas);
    }

    #[test]
    fn quick_menus_and_toolbar_drawers_stay_painted_in_zen_mode() {
        use layer_ui::{CommandId, Panel, QuickMenuAction, QuickMenuTabKey, STARTER_QUICK_MENU_ID, TileAnchor};
        let vp = [1600.0, 1000.0];
        let mut session = UiSession::blank_localized(StubRenderer, [1600, 1000], Platform::Gtk, Localizer::shared(UiLanguage::English)).unwrap();
        let mut layout = WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let panel = layout.add_toolbar(None, "Layers", &[layer_ui::ToolbarControl::Panel { panel: Panel::Layers }]).unwrap();
        let tile = layout.panel(panel).unwrap().tiles()[0].id;
        let _ = session.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
        let _ = session.finish_workspace_startup();
        session.set_host_attention(true);
        session.set_viewport(vp, [1600, 1000]).unwrap();
        session.dispatch(UiAction::Customize { action: CustomizationAction::SetShowInZen { panel, shown: true } }).unwrap();
        let zen = || UiAction::Invoke { command: CommandId::ZenMode };
        let open_menu = || UiAction::QuickMenu {
            action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: Some(QuickMenuTabKey::Panel { panel: Panel::Brushes }), origin: Some([800.0, 400.0]) },
        };
        let close_menu = || UiAction::QuickMenu { action: QuickMenuAction::Close };
        let open_drawer = UiAction::Customize { action: CustomizationAction::ToggleToolDrawer { anchor: TileAnchor { panel, tile } } };
        let mut host = WorkspaceHost::new();
        host.set_reduced_motion(true);
        let mut snapshot = snap(&mut session, None, 1);
        host.update_snapshot(snapshot.clone(), 0);
        let steps = [
            ("a menu opened before Zen", vec![open_menu()], false),
            ("the open menu once Zen starts", vec![zen()], true),
            ("the open menu once Zen ends", vec![zen()], false),
            ("a menu opened in Zen", vec![close_menu(), zen(), open_menu()], true),
            ("a drawer of a toolbar shown in Zen", vec![close_menu(), open_drawer], true),
        ];
        for (sequence, (what, actions, zen_hidden)) in (2_u64..).zip(steps) {
            for action in actions { session.dispatch(action).unwrap(); }
            snapshot = snap(&mut session, Some(&snapshot), sequence);
            host.update_snapshot(snapshot.clone(), sequence * 1_000_000_000);
            let built = host.build_scene(vp, 1.0, Some(false), sequence * 1_000_000_000 + 500_000_000);
            assert_eq!(host.latest_layout().zen_hidden, zen_hidden, "{what}");
            assert_eq!(host.latest_layout().drawers.len(), 1, "{what}");
            let rect = host.latest_layout().drawers[0].geometry.rect;
            assert!(built.scene.text_runs_in_view().any(|(_, text)| rect.contains([text.x, text.y])), "{what} is painted in {rect:?}");
            let _ = built.scene.hit_regions.canvas_plan().unwrap_or_else(|| panic!("a tap outside closes {what}"));
            assert!(built.scene.hit_regions.opaque_at([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5]), "{what} stays open for a tap inside");
            if snapshot.customization.quick_menu.is_some() {
                let edge = [rect.x + 1.0, rect.y + rect.height * 0.5];
                assert!(host.content_gesture_region().unwrap().content_revision(edge).is_some(), "{what} can be resized with a finger");
            }
        }
    }

    #[test]
    fn quick_menu_tab_bar_has_no_grip_and_gives_all_five_tabs_full_width() {
        use ctk_scene::{CursorIcon, DrawCmd, Rect};
        use layer_ui::{QuickMenuAction, QuickMenuTabKey, STARTER_QUICK_MENU_ID, STARTER_QUICK_MENU_TOOLBAR_ID};

        let check_tabs = |host: &WorkspaceHost, built: &crate::BuiltScene, label: &str| {
            let qm_rect = host.latest_layout().drawers.iter()
                .find(|d| matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. }))
                .map(|d| d.geometry.rect)
                .expect("quick menu drawer mounted");
            let strip = Rect::new(qm_rect.x, qm_rect.y, qm_rect.width, layer_ui_kit::CAPY_METRICS.tab_bar_height);
            let mut tabs: Vec<(usize, Rect)> = host.latest_layout().hits.iter().filter_map(|(r, hit)| {
                match host.latest_layout().parts.workspace(*hit) {
                    Some(WorkspacePart::QuickMenuTab { index, .. }) => Some((index, *r)),
                    _ => None,
                }
            }).collect();
            tabs.sort_by_key(|(idx, _)| *idx);
            assert_eq!(tabs.len(), 5, "{label}: all five starter tabs mounted");
            let expected_w = layer_ui_kit::CAPY_METRICS.tab_bar_height;
            for (idx, tab_r) in &tabs {
                assert!(
                    (tab_r.width - expected_w).abs() < 1.0,
                    "{label}: tab {idx} keeps full width {expected_w} (got {tab_r:?} in {qm_rect:?})"
                );
                assert!(
                    tab_r.x >= qm_rect.x - 0.5 && tab_r.max_x() <= qm_rect.max_x() + 0.5,
                    "{label}: tab {idx} stays inside menu ({tab_r:?} vs {qm_rect:?})"
                );
            }
            assert!(
                (tabs[4].1.max_x() - qm_rect.max_x()).abs() < 1.0,
                "{label}: fifth tab reaches menu edge without grip gap ({:?} vs {qm_rect:?})",
                tabs[4].1
            );
            let grip_icons: Vec<Rect> = built.scene.display_list.commands.iter().filter_map(|cmd| {
                match cmd {
                    DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-grip-symbolic" => {
                        let world = cmd.world_bounds(&built.scene.transforms);
                        (!world.intersect(strip).is_empty()).then_some(world)
                    }
                    _ => None,
                }
            }).collect();
            assert!(grip_icons.is_empty(), "{label}: no grip icon painted in quick menu tab strip: {grip_icons:?}");
            let y = strip.y + strip.height * 0.5;
            for (idx, tab_r) in &tabs {
                for frac in [0.25_f32, 0.5, 0.85] {
                    let pt = [tab_r.x + tab_r.width * frac, y];
                    let hit = host.latest_layout().hits.hit_test_owned_scrolled(pt, &[])
                        .expect("tab strip point hits tab");
                    assert!(
                        matches!(host.latest_layout().parts.workspace(*hit.2), Some(WorkspacePart::QuickMenuTab { index, .. }) if index == *idx),
                        "{label}: point {pt:?} hits tab {idx}, got {:?}",
                        host.latest_layout().parts.workspace(*hit.2)
                    );
                    assert_ne!(host.latest_layout().hits.cursor_at(pt, &[]), Some(CursorIcon::Grab), "{label}: no grab cursor over tab {idx} at {pt:?}");
                }
            }
        };

        for dark in [false, true] {
            let vp = [1280.0, 800.0];
            let mut session = make_session();
            session.set_viewport(vp, [1280, 800]).unwrap();
            let mut host = WorkspaceHost::new();
            host.set_reduced_motion(true);
            session.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([560.0, 340.0]) },
            }).unwrap();
            host.update_snapshot(snap(&mut session, None, 1), 0);
            let built = host.build_scene(vp, 1.0, Some(dark), 10_000_000);
            let qm_rect = host.latest_layout().drawers.iter()
                .find(|d| matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. }))
                .unwrap().geometry.rect;
            assert!((qm_rect.width - 180.0).abs() < 1.0, "starter default width is 180 px, got {qm_rect:?}");
            check_tabs(&host, &built, if dark { "desktop-dark" } else { "desktop-light" });
        }

        let phone_vp = [390.0, 844.0];
        let mut phone = UiSession::blank_localized(StubRenderer, [390, 844], Platform::Android, Localizer::shared(UiLanguage::English)).unwrap();
        let mut layout = WorkspacePreset::Illustrator.layout(Platform::Android);
        layout.phone_grid = Some(WorkspacePreset::Illustrator.phone_grid_from(1));
        let _ = phone.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
        let _ = phone.finish_workspace_startup();
        phone.set_host_attention(true);
        phone.set_viewport(phone_vp, [390, 844]).unwrap();
        phone.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: Some(QuickMenuTabKey::Toolbar { id: STARTER_QUICK_MENU_TOOLBAR_ID }), origin: Some([195.0, 420.0]) },
        }).unwrap();
        let mut phone_host = WorkspaceHost::with_platform(Platform::Android);
        phone_host.set_reduced_motion(true);
        phone_host.update_snapshot(snap(&mut phone, None, 1), 0);
        let built = phone_host.build_scene(phone_vp, 1.0, Some(false), 10_000_000);
        check_tabs(&phone_host, &built, "phone");
    }

    #[test]
    fn quick_menu_drag_hides_lifted_color_wheel_shows_tile_ghost_above_menu_and_places_toolbar_plus_at_pointer() {
        use ctk_scene::{DrawCmd, Rect};
        use layer_ui::{BubbleAction, BubbleGrab, Panel, QuickMenuAction, STARTER_QUICK_MENU_ID, ToolbarControl};
        use crate::{hit::{ComponentKey, PanelSlot}, panels::PanelPart};

        let vp = [1280.0, 800.0];
        let mut session = make_session();
        session.set_viewport(vp, [1280, 800]).unwrap();
        let mut host = WorkspaceHost::new();
        host.set_reduced_motion(true);
        let mut seq = 1;
        let mut snapshot = snap(&mut session, None, seq);
        host.update_snapshot(snapshot.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(false), 0);

        session.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([720.0, 220.0]) },
        }).unwrap();
        let color_tile = session.state().workspace.layout.panel(Panel::Toolbar).unwrap().tiles()
            .iter().find(|t| t.control == ToolbarControl::Color).unwrap().id;
        let color_grab = BubbleGrab::Tile { panel: Panel::Toolbar, tile: color_tile };
        let start = [460.0, 320.0];
        session.dispatch(UiAction::Bubble {
            action: BubbleAction::Drag { grab: color_grab, phase: ContactPhase::Down, position: start, viewport: vp, velocity: None, drop_under: host.drop_surface_at(start, crate::host::DraggedSurface::None) },
        }).unwrap();
        session.dispatch(UiAction::Bubble {
            action: BubbleAction::Drag { grab: color_grab, phase: ContactPhase::Up, position: start, viewport: vp, velocity: None, drop_under: host.drop_surface_at(start, crate::host::DraggedSurface::None) },
        }).unwrap();
        let bubble_id = session.state().workspace.layout.bubbles.bubbles[0].id;
        seq += 1;
        snapshot = snap(&mut session, Some(&snapshot), seq);
        host.update_snapshot(snapshot.clone(), 10_000_000);
        let sync_built = host.build_scene(vp, 1.0, Some(false), 20_000_000);
        if let Some((event, facts, viewport)) = sync_built.chrome {
            let _ = session.input(layer_ui::UiInput::Chrome { event, facts, viewport });
        }

        let apply = |s: &mut UiSession<StubRenderer>, out: crate::UiEventOutcome| {
            for action in out.into_ui_actions() {
                s.dispatch(action).unwrap();
            }
        };
        let qm_rect = host.latest_layout().drawers.iter()
            .find(|d| matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. }))
            .unwrap().geometry.rect;
        let over_menu = [qm_rect.x + qm_rect.width * 0.5, qm_rect.y + qm_rect.height * 0.6];
        let just_outside = [qm_rect.max_x() + 28.0, qm_rect.y + qm_rect.height * 0.6];

        let bubble_rect = host.target_rect(crate::TargetQuery::Bubble(bubble_id)).expect("Color bubble rect");
        let bubble_center = [bubble_rect.x + bubble_rect.width * 0.5, bubble_rect.y + bubble_rect.height * 0.5];
        let out = host.pointer_event(ContactPhase::Down, PointerButton::Primary, bubble_center, vp, 24_000_000);
        apply(&mut session, out);
        let out = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [bubble_center[0] + bubble_rect.width * 1.15, bubble_center[1]], vp, 26_000_000);
        apply(&mut session, out);
        let out = host.pointer_event(ContactPhase::Move, PointerButton::Primary, over_menu, vp, 28_000_000);
        apply(&mut session, out);
        seq += 1;
        snapshot = snap(&mut session, Some(&snapshot), seq);
        host.update_snapshot(snapshot.clone(), 30_000_000);
        let over_built = host.build_scene(vp, 1.0, Some(false), 40_000_000);

        let wheel_near_menu = |built: &crate::BuiltScene| {
            built.scene.display_list.commands.iter().any(|cmd| {
                matches!(cmd, DrawCmd::Custom(_)) && {
                    let w = cmd.world_bounds(&built.scene.transforms);
                    w.width > 150.0 && w.x + w.width * 0.5 > 350.0
                }
            })
        };
        let qm_glass_idx = |built: &crate::BuiltScene| {
            built.scene.display_list.commands.iter().enumerate().find_map(|(i, cmd)| {
                matches!(cmd, DrawCmd::GlassPanel { .. } | DrawCmd::GlassPath { .. })
                    .then(|| cmd.world_bounds(&built.scene.transforms))
                    .filter(|w| w.intersect(qm_rect).width > 120.0 && w.intersect(qm_rect).height > 120.0)
                    .map(|_| i)
            })
        };
        let plus_badge = |built: &crate::BuiltScene, menu_i: usize| -> Option<(usize, Rect)> {
            built.scene.display_list.commands.iter().enumerate().rev().find_map(|(i, cmd)| {
                (i > menu_i).then(|| match cmd {
                    DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-plus-symbolic" => {
                        Some((i, cmd.world_bounds(&built.scene.transforms)))
                    }
                    _ => None,
                }).flatten()
            })
        };
        let tile_ghost_idx = |built: &crate::BuiltScene, at: [f32; 2]| -> Option<usize> {
            let [gw, gh] = layer_ui::TileStyle::Medium.size();
            let expected = Rect::new(at[0] - gw * 0.5, at[1] - gh * 0.5, gw, gh);
            built.scene.display_list.commands.iter().enumerate().find_map(|(i, cmd)| {
                matches!(cmd, DrawCmd::ShadowSdf { .. } | DrawCmd::QuadSdf { .. }).then(|| {
                    let w = cmd.world_bounds(&built.scene.transforms);
                    ((w.width - expected.width).abs() < 2.0
                        && (w.height - expected.height).abs() < 2.0
                        && (w.x - expected.x).abs() < 2.0
                        && (w.y - expected.y).abs() < 2.0)
                        .then_some(i)
                }).flatten()
            })
        };

        let [gw, gh] = layer_ui::TileStyle::Medium.size();
        assert!(!wheel_near_menu(&over_built), "lifted Color wheel must not paint while dragged over quick menu");
        let menu_i = qm_glass_idx(&over_built).expect("quick menu glass painted");
        let ghost_i = tile_ghost_idx(&over_built, over_menu).expect("Color tile ghost painted at pointer");
        let (plus_i, plus_r) = plus_badge(&over_built, menu_i).expect("+ badge painted on tile ghost");
        assert!(ghost_i > menu_i && plus_i > ghost_i, "tile ghost ({ghost_i}) and + ({plus_i}) paint above quick menu ({menu_i})");
        assert!((plus_r.x + plus_r.width * 0.5 - (over_menu[0] + gw * 0.5)).abs() < 3.0);
        assert!((plus_r.y + plus_r.height * 0.5 - (over_menu[1] - gh * 0.5)).abs() < 3.0);

        let out = host.pointer_event(ContactPhase::Move, PointerButton::Primary, just_outside, vp, 48_000_000);
        apply(&mut session, out);
        seq += 1;
        snapshot = snap(&mut session, Some(&snapshot), seq);
        host.update_snapshot(snapshot.clone(), 50_000_000);
        let outside_built = host.build_scene(vp, 1.0, Some(false), 60_000_000);
        let outside_menu_i = qm_glass_idx(&outside_built).expect("quick menu glass painted");
        assert!(wheel_near_menu(&outside_built), "Color wheel returns as soon as pointer leaves quick menu");
        assert!(plus_badge(&outside_built, outside_menu_i).is_none(), "no + badge outside quick menu");
        assert!(tile_ghost_idx(&outside_built, just_outside).is_none(), "no tile ghost outside quick menu");

        let out = host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, just_outside, vp, 61_000_000);
        apply(&mut session, out);
        session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::PutBackBubbles }).unwrap();
        seq += 1;
        snapshot = snap(&mut session, Some(&snapshot), seq);
        host.update_snapshot(snapshot.clone(), 62_000_000);
        let _ = host.build_scene(vp, 1.0, Some(false), 64_000_000);

        let docked_color_rect = host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
            (matches!(owner, ComponentKey::Panel(PanelSlot::Group(_), Panel::Toolbar))
                && matches!(host.latest_layout().parts.panel(*hit)?.1, PanelPart::ToolbarTile { control: ToolbarControl::Color, .. }))
            .then_some(*r)
        }).expect("docked Color tile");
        let color_pt = [docked_color_rect.x + docked_color_rect.width * 0.5, docked_color_rect.y + docked_color_rect.height * 0.5];
        let out = host.pointer_event(ContactPhase::Down, PointerButton::Primary, color_pt, vp, 65_000_000);
        apply(&mut session, out);
        let out = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [color_pt[0] + 24.0, color_pt[1]], vp, 65_500_000);
        apply(&mut session, out);
        let out = host.pointer_event(ContactPhase::Move, PointerButton::Primary, start, vp, 66_000_000);
        apply(&mut session, out);
        seq += 1;
        snapshot = snap(&mut session, Some(&snapshot), seq);
        host.update_snapshot(snapshot.clone(), 66_500_000);
        let pulled_out = host.build_scene(vp, 1.0, Some(false), 67_000_000);
        assert!(wheel_near_menu(&pulled_out), "pulled Color tile becomes wheel over canvas");

        let out = host.pointer_event(ContactPhase::Move, PointerButton::Primary, over_menu, vp, 68_000_000);
        apply(&mut session, out);
        seq += 1;
        snapshot = snap(&mut session, Some(&snapshot), seq);
        host.update_snapshot(snapshot.clone(), 68_500_000);
        let pulled_over = host.build_scene(vp, 1.0, Some(false), 69_000_000);
        assert!(!wheel_near_menu(&pulled_over), "pulled Color wheel hides when dragged over quick menu");
        let menu_i2 = qm_glass_idx(&pulled_over).expect("quick menu glass painted");
        let ghost_i2 = tile_ghost_idx(&pulled_over, over_menu).expect("pulled Color tile ghost at pointer");
        let (plus_i2, _) = plus_badge(&pulled_over, menu_i2).expect("pulled Color + badge");
        assert!(ghost_i2 > menu_i2 && plus_i2 > ghost_i2, "pulled ghost ({ghost_i2}) and + ({plus_i2}) paint above quick menu ({menu_i2})");

        let out = host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, over_menu, vp, 69_500_000);
        apply(&mut session, out);

        let grip_rect = host.target_rect(crate::TargetQuery::GroupGrip(Panel::Toolbar)).expect("Tools toolbar grip");
        let bottom_grip = [grip_rect.x + grip_rect.width * 0.5, grip_rect.y + grip_rect.height * 0.5];
        let near_top_qm = [qm_rect.x + qm_rect.width * 0.5, qm_rect.y + 18.0];
        let out = host.pointer_event(ContactPhase::Down, PointerButton::Primary, bottom_grip, vp, 70_000_000);
        apply(&mut session, out);
        let out = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [bottom_grip[0] + 24.0, bottom_grip[1]], vp, 71_000_000);
        apply(&mut session, out);
        let out = host.pointer_event(ContactPhase::Move, PointerButton::Primary, near_top_qm, vp, 72_000_000);
        apply(&mut session, out);
        seq += 1;
        snapshot = snap(&mut session, Some(&snapshot), seq);
        host.update_snapshot(snapshot.clone(), 75_000_000);
        let tb_built = host.build_scene(vp, 1.0, Some(false), 80_000_000);
        let tb_menu_i = qm_glass_idx(&tb_built).expect("quick menu glass painted");
        let (_, tb_plus) = plus_badge(&tb_built, tb_menu_i).expect("+ badge painted when dragging toolbar over quick menu");
        let plus_center = [tb_plus.x + tb_plus.width * 0.5, tb_plus.y + tb_plus.height * 0.5];
        assert!(
            tb_plus.y >= 0.0 && (plus_center[0] - (near_top_qm[0] + 14.0)).abs() < 2.0 && (plus_center[1] - (near_top_qm[1] - 14.0)).abs() < 2.0,
            "toolbar + badge stays on screen next to pointer ({near_top_qm:?}), got {tb_plus:?}"
        );
    }

    #[test]
    fn quick_menu_panel_buttons_stay_open_and_localized_tab_titles_use_real_widths() {
        use layer_ui::{ColorAction, Panel, QuickMenuAction, QuickMenuNewTab, QuickMenuTabKey, STARTER_QUICK_MENU_ID};
        use crate::{hit::{ComponentKey, DrawerId, PanelSlot}, panels::PanelPart};

        let vp = [1280.0, 800.0];
        let mut session = make_session();
        session.set_viewport(vp, [1280, 800]).unwrap();
        session.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::AddTab { menu: STARTER_QUICK_MENU_ID, tab: QuickMenuNewTab::Panel { panel: Panel::Navigator } },
        }).unwrap();
        session.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::AddTab { menu: STARTER_QUICK_MENU_ID, tab: QuickMenuNewTab::Panel { panel: Panel::Sizes } },
        }).unwrap();

        let mut host = WorkspaceHost::new();
        host.set_reduced_motion(true);
        let mut seq = 1;
        let mut snapshot = snap(&mut session, None, seq);
        let sync = |session: &mut UiSession<StubRenderer>, host: &mut WorkspaceHost, snapshot: &mut Arc<UiSnapshot>, seq: &mut u64, time: u64| {
            *seq += 1;
            *snapshot = snap(session, Some(snapshot), *seq);
            host.update_snapshot(snapshot.clone(), time);
            host.build_scene(vp, 1.0, Some(true), time)
        };
        host.update_snapshot(snapshot.clone(), 0);

        session.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: Some(QuickMenuTabKey::Panel { panel: Panel::Color }), origin: Some([600.0, 400.0]) },
        }).unwrap();
        let _ = sync(&mut session, &mut host, &mut snapshot, &mut seq, 10_000_000);

        session.dispatch(UiAction::Color { action: ColorAction::Swap }).unwrap();
        assert!(session.state().customization.quick_menu.is_some(), "Swap in Color tab keeps quick menu open");

        session.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::SelectTab { menu: STARTER_QUICK_MENU_ID, panel: Panel::Navigator, top_left: None },
        }).unwrap();
        let _ = sync(&mut session, &mut host, &mut snapshot, &mut seq, 20_000_000);
        session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::ZoomIn }).unwrap();
        assert!(session.state().customization.quick_menu.is_some(), "Zoom button in Navigator tab keeps quick menu open");

        session.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::SelectTab { menu: STARTER_QUICK_MENU_ID, panel: Panel::Sizes, top_left: None },
        }).unwrap();
        let _ = sync(&mut session, &mut host, &mut snapshot, &mut seq, 30_000_000);
        let size_action = host.latest_layout().hits.iter_entries().find_map(|(_, _, owner, hit)| {
            if !matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), Panel::Sizes)) {
                return None;
            }
            match host.latest_layout().parts.panel(*hit) {
                Some((_, PanelPart::Action { action: action @ UiAction::SetBrushSize { .. }, .. })) => Some(action),
                _ => None,
            }
        }).expect("size preset button in Sizes tab");
        session.dispatch(size_action).unwrap();
        assert!(session.state().customization.quick_menu.is_none(), "picking a size in Sizes tab closes quick menu");

        session.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: Some(QuickMenuTabKey::Panel { panel: Panel::Brushes }), origin: Some([600.0, 400.0]) },
        }).unwrap();
        let _ = sync(&mut session, &mut host, &mut snapshot, &mut seq, 40_000_000);
        session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Pencil as u32 }).unwrap();
        assert!(session.state().customization.quick_menu.is_none(), "picking a brush in Brushes tab closes quick menu");

        let theme = layer_ui_kit::CapyTheme::dark_default();
        for language in [UiLanguage::Japanese, UiLanguage::German] {
            let mut loc_session = UiSession::blank_localized(StubRenderer, [1280, 800], Platform::Gtk, Localizer::shared(language)).unwrap();
            let layout = WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
            let _ = loc_session.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
            let _ = loc_session.finish_workspace_startup();
            loc_session.set_host_attention(true);
            loc_session.set_viewport(vp, [1280, 800]).unwrap();
            loc_session.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: Some(QuickMenuTabKey::Panel { panel: Panel::Color }), origin: Some([600.0, 400.0]) },
            }).unwrap();
            let loc_snap = snap(&mut loc_session, None, 1);
            let mut loc_host = WorkspaceHost::new();
            loc_host.set_reduced_motion(true);
            loc_host.update_snapshot(loc_snap.clone(), 0);
            let _ = loc_host.build_scene(vp, 1.0, Some(true), 10_000_000);
            let drawer = loc_host.latest_layout().drawers.iter()
                .find(|d| matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. }))
                .expect("localized quick menu drawer");
            let tabs = loc_snap.customization.quick_menu.as_ref().unwrap().tabs.as_ref().unwrap();
            let total_needed: f32 = tabs.panels.iter().zip(&drawer.placement.tab_presentations).map(|(&panel, pres)| {
                let (label, _) = loc_snap.layout.workspace.layout.panel_label_icon(panel, &loc_snap.settings.localization);
                let widths = layer_ui_kit::components::surface::dock_tab_widths(&theme, &label);
                if pres.show_name { widths[0] } else { widths[1] }
            }).sum();
            assert!(
                total_needed <= drawer.placement.bounds.width + 0.5,
                "{language:?}: shown titles must fit the Color tab width (needed {total_needed} vs available {})",
                drawer.placement.bounds.width
            );
            assert!(
                drawer.placement.tab_presentations.iter().any(|p| p.show_name),
                "{language:?}: Color tab width has room for at least the active tab title"
            );
        }
    }

    #[test]
    fn quick_menu_reports_its_new_place_when_the_part_under_the_pointer_leaves() {
        use crate::{hit::{ComponentKey, DrawerId, PanelSlot}, panels::PanelPart};
        use layer_ui::{Panel, QuickMenuAction, QuickMenuTabKey, STARTER_QUICK_MENU_ID, STARTER_QUICK_MENU_TOOLBAR_ID};

        let vp = [1440.0, 900.0];
        let mut session = make_session();
        session.set_viewport(vp, [1440, 900]).unwrap();
        session.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::Open {
                menu: STARTER_QUICK_MENU_ID,
                tab: Some(QuickMenuTabKey::Panel { panel: Panel::Color }),
                origin: Some([680.0, 420.0]),
            },
        }).unwrap();
        let mut host = WorkspaceHost::new();
        host.set_reduced_motion(true);
        let color = snap(&mut session, None, 1);
        host.update_snapshot(color.clone(), 0);
        let opened = host.build_scene(vp, 1.0, Some(false), 10_000_000);
        let (event, facts, viewport) = opened.chrome.expect("opening reports the quick menu");
        assert!(facts.quick_menu.is_some());
        session.input(layer_ui::UiInput::Chrome { event, facts, viewport }).unwrap();

        let wheel = host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
            (matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), Panel::Color))
                && matches!(host.latest_layout().parts.panel(*hit)?.1, PanelPart::ColorWheelStage { .. }))
            .then_some([r.x + r.width * 0.5, r.y + r.height * 0.5])
        }).expect("quick menu color wheel");
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);
        let _ = host.pointer_hover(Some(wheel), 20_000_000);
        assert!(host.hovered_owner().is_some(), "the pointer rests on the color wheel");

        session.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::SelectTab {
                menu: STARTER_QUICK_MENU_ID,
                panel: Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID),
                top_left: None,
            },
        }).unwrap();
        host.update_snapshot(snap(&mut session, Some(&color), 2), 30_000_000);
        let switched = host.build_scene(vp, 1.0, Some(false), 40_000_000);
        let shown = host.latest_layout().quick_menu_bounds().expect("quick menu stays open");
        assert_eq!(switched.chrome.and_then(|(_, facts, _)| facts.quick_menu), Some(shown), "the session learns the new place of the quick menu");
    }

    #[test]
    fn quick_menu_resize_handles_wheel_growth_staying_open_and_real_tab_rect_drops() {
        use layer_ui::{
            BubbleAction, BubbleGrab, Panel, QuickMenuAction, QuickMenuTabKey, ResizeEdge,
            STARTER_QUICK_MENU_ID, STARTER_QUICK_MENU_TOOLBAR_ID, STARTER_TOOLS_TOOLBAR_ID,
            ToolVariant,
        };
        use crate::{hit::{ComponentKey, DrawerId, PanelSlot}, panels::PanelPart, workspace::ResizeTarget};

        let apply_outcome = |session: &mut UiSession<StubRenderer>, out: crate::UiEventOutcome| {
            for op in out.ops {
                if let crate::AppOutputOp::Action(cmd) = op {
                    match cmd {
                        crate::SessionCommand::Ui { action, .. } => { let _ = session.dispatch(action); }
                        crate::SessionCommand::Chrome { event, facts, viewport } => {
                            let _ = session.input(layer_ui::UiInput::Chrome { event, facts, viewport });
                        }
                        _ => {}
                    }
                }
            }
        };

        for dark in [false, true] {
            let vp = [1440.0, 900.0];
            let mut session = make_session();
            session.set_viewport(vp, [1440, 900]).unwrap();
            let mut host = WorkspaceHost::new();
            host.set_reduced_motion(true);
            let mut seq = 1;
            let mut snapshot = snap(&mut session, None, seq);
            host.update_snapshot(snapshot.clone(), 0);
            let _ = host.build_scene(vp, 1.0, Some(dark), 0);

            session.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::Open {
                    menu: STARTER_QUICK_MENU_ID,
                    tab: Some(QuickMenuTabKey::Panel { panel: Panel::Color }),
                    origin: Some([680.0, 420.0]),
                },
            }).unwrap();
            seq += 1;
            snapshot = snap(&mut session, Some(&snapshot), seq);
            host.update_snapshot(snapshot.clone(), 10_000_000);
            let built = host.build_scene(vp, 1.0, Some(dark), 20_000_000);
            if let Some((event, facts, viewport)) = built.chrome {
                let _ = session.input(layer_ui::UiInput::Chrome { event, facts, viewport });
            }

            let color_wheel_width = |host: &WorkspaceHost| {
                host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
                    (matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), Panel::Color))
                        && matches!(host.latest_layout().parts.panel(*hit)?.1, PanelPart::ColorWheelStage { .. }))
                    .then_some(r.width)
                })
            };
            let initial_wheel = color_wheel_width(&host).expect("quick menu color wheel");
            let br_handle = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                matches!(
                    host.latest_layout().parts.workspace(*hit),
                    Some(WorkspacePart::Resize { target: ResizeTarget::QuickMenu, edge: ResizeEdge::BottomRight })
                ).then_some(*r)
            }).expect("quick menu bottom-right resize handle");
            let start = [br_handle.max_x() - 2.0, br_handle.max_y() - 2.0];
            let end = [start[0] + 150.0, start[1] + 150.0];

            let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, start, vp, 30_000_000);
            apply_outcome(&mut session, down);
            assert!(session.state().customization.quick_menu.is_some(), "dark={dark}: resize handle never dismisses quick menu");
            let mv = host.pointer_event(ContactPhase::Move, PointerButton::Primary, end, vp, 40_000_000);
            apply_outcome(&mut session, mv);
            let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, end, vp, 50_000_000);
            apply_outcome(&mut session, up);

            seq += 1;
            snapshot = snap(&mut session, Some(&snapshot), seq);
            host.update_snapshot(snapshot.clone(), 60_000_000);
            let _ = host.build_scene(vp, 1.0, Some(dark), 70_000_000);
            let grown_wheel = color_wheel_width(&host).expect("resized quick menu color wheel");
            assert!(grown_wheel > initial_wheel + 80.0, "dark={dark}: wheel grew {initial_wheel} -> {grown_wheel}");

            session.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::SetTabSize {
                    menu: STARTER_QUICK_MENU_ID,
                    tab: QuickMenuTabKey::Toolbar { id: STARTER_QUICK_MENU_TOOLBAR_ID },
                    size: Some([340.0, 220.0]),
                },
            }).unwrap();
            session.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::SelectTab {
                    menu: STARTER_QUICK_MENU_ID,
                    panel: Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID),
                    top_left: None,
                },
            }).unwrap();
            let brush_grab = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: layer_core::DefaultBrushPreset::Airbrush as u32 } };
            let spawn_under = host.drop_surface_at([360.0, 420.0], crate::host::DraggedSurface::None);
            session.dispatch(UiAction::Bubble {
                action: BubbleAction::Drag { grab: brush_grab, phase: ContactPhase::Down, position: [360.0, 420.0], viewport: vp, velocity: None, drop_under: spawn_under },
            }).unwrap();
            session.dispatch(UiAction::Bubble {
                action: BubbleAction::Drag { grab: brush_grab, phase: ContactPhase::Up, position: [360.0, 420.0], viewport: vp, velocity: None, drop_under: spawn_under },
            }).unwrap();
            let bubble_id = session.state().workspace.layout.bubbles.bubbles[0].id;

            seq += 1;
            snapshot = snap(&mut session, Some(&snapshot), seq);
            host.update_snapshot(snapshot.clone(), 80_000_000);
            let built_tb = host.build_scene(vp, 1.0, Some(dark), 90_000_000);
            if let Some((event, facts, viewport)) = built_tb.chrome {
                let _ = session.input(layer_ui::UiInput::Chrome { event, facts, viewport });
            }

            let qm_drawer = host.latest_layout().drawers.iter()
                .find(|d| matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. }))
                .expect("quick menu on Quick Menu tab");
            assert!(qm_drawer.placement.tab_presentations[0].show_name, "dark={dark}: Quick Menu active tab shows its title");
            let mut tile_cols: Vec<i32> = host.latest_layout().hits.iter_entries().filter_map(|(r, _, owner, hit)| {
                (matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), p) if *p == Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID))
                    && matches!(host.latest_layout().parts.panel(*hit)?.1, PanelPart::ToolbarTile { .. }))
                .then_some(r.x.round() as i32)
            }).collect();
            tile_cols.sort();
            tile_cols.dedup();
            assert!(tile_cols.len() >= 5, "dark={dark}: widened quick menu toolbar reflows into more columns (got {})", tile_cols.len());
            let tools_panel = Panel::QuickMenuToolbar(STARTER_TOOLS_TOOLBAR_ID);
            let qm_panel = Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID);
            let tools_tab = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                matches!(host.latest_layout().parts.workspace(*hit), Some(WorkspacePart::QuickMenuTab { panel, .. }) if panel == tools_panel)
                    .then_some(*r)
            }).expect("Tools tab rect");

            let docked_tile = session.state().workspace.layout.panel(Panel::Toolbar).unwrap().tiles()
                .iter().find(|t| layer_ui::BubbleSource::tears_without_hold(t.control)).unwrap().clone();
            let outside_tile = host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
                (matches!(owner, ComponentKey::Panel(PanelSlot::Group(_), Panel::Toolbar))
                    && matches!(host.latest_layout().parts.panel(*hit)?.1, PanelPart::ToolbarTile { control, .. } if control.slider().is_none()))
                .then_some(*r)
            }).expect("docked toolbar tile");
            let tile_pt = [outside_tile.x + outside_tile.width * 0.5, outside_tile.y + outside_tile.height * 0.5];
            let tools_center = [tools_tab.x + tools_tab.width * 0.5, tools_tab.y + tools_tab.height * 0.5];
            let drag_down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, tile_pt, vp, 90_500_000);
            apply_outcome(&mut session, drag_down);
            let drag_move = host.pointer_event(ContactPhase::Move, PointerButton::Primary, tools_center, vp, 91_000_000);
            apply_outcome(&mut session, drag_move);
            seq += 1;
            snapshot = snap(&mut session, Some(&snapshot), seq);
            host.update_snapshot(snapshot.clone(), 91_000_000);
            let copy_scene = host.build_scene(vp, 1.0, Some(dark), 91_000_000);
            assert!(copy_scene.scene.display_list.commands.iter().any(|cmd| matches!(cmd, ctk_scene::DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-plus-symbolic")), "dark={dark}: copy drag shows + badge");
            let spring_out = host.tick_timers(91_000_000 + ctk::SPRING_LOAD_NS + 1);
            assert!(spring_out.ui_actions().any(|a| matches!(a, UiAction::QuickMenu { action: QuickMenuAction::SelectTab { panel, .. } } if *panel == tools_panel)),
                "dark={dark}: resting over Tools tab spring-opens it");
            let drag_cancel = host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, tools_center, vp, 91_500_000);
            apply_outcome(&mut session, drag_cancel);

            let qm_tile_rect = host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
                (matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), p) if *p == qm_panel)
                    && matches!(host.latest_layout().parts.panel(*hit)?.1, PanelPart::ToolbarTile { .. }))
                .then_some(*r)
            }).expect("quick menu toolbar tile");
            let qm_bounds = host.latest_layout().quick_menu_bounds().expect("qm bounds");
            let bin_pt = [qm_bounds.x + qm_bounds.width * 0.5, qm_bounds.y + qm_bounds.height + 28.0];
            let qm_start = [qm_tile_rect.x + qm_tile_rect.width * 0.5, qm_tile_rect.y + qm_tile_rect.height * 0.5];
            let qm_down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, qm_start, vp, 91_600_000);
            apply_outcome(&mut session, qm_down);
            let hold_due = host.next_timer_ns().expect("hold timer on quick menu tile");
            let qm_lift = host.tick_timers(hold_due);
            apply_outcome(&mut session, qm_lift);
            let qm_move = host.pointer_event(ContactPhase::Move, PointerButton::Primary, bin_pt, vp, hold_due + 10_000_000);
            apply_outcome(&mut session, qm_move);
            seq += 1;
            snapshot = snap(&mut session, Some(&snapshot), seq);
            host.update_snapshot(snapshot.clone(), hold_due + 12_000_000);
            let bin_scene = host.build_scene(vp, 1.0, Some(dark), hold_due + 12_000_000);
            assert!(bin_scene.scene.display_list.commands.iter().any(|cmd| matches!(cmd, ctk_scene::DrawCmd::Icon { icon, .. } if icon.as_str() == "user-trash-symbolic")), "dark={dark}: dragging menu tile shows remove bin");
            let qm_cancel = host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, bin_pt, vp, hold_due + 14_000_000);
            apply_outcome(&mut session, qm_cancel);
            seq += 1;
            snapshot = snap(&mut session, Some(&snapshot), seq);
            host.update_snapshot(snapshot.clone(), hold_due + 16_000_000);
            let _ = host.build_scene(vp, 1.0, Some(dark), hold_due + 16_000_000);

            let sample_points = [
                tools_center,
                [tools_tab.x + 2.0, tools_tab.y + tools_tab.height * 0.5],
                [tools_tab.max_x() - 2.0, tools_tab.y + tools_tab.height * 0.5],
            ];
            let mut drop_t = hold_due + 20_000_000;
            for pt in sample_points {
                let qm_before = session.state().workspace.layout.panel(qm_panel).unwrap().tiles().len();
                let tools_before = session.state().workspace.layout.panel(tools_panel).unwrap().tiles().len();
                let out = host.pointer_event(ContactPhase::Down, PointerButton::Primary, tile_pt, vp, drop_t);
                apply_outcome(&mut session, out);
                drop_t += 10_000_000;
                let out = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [tile_pt[0] + 24.0, tile_pt[1]], vp, drop_t);
                apply_outcome(&mut session, out);
                drop_t += 10_000_000;
                let out = host.pointer_event(ContactPhase::Move, PointerButton::Primary, pt, vp, drop_t);
                apply_outcome(&mut session, out);
                assert_eq!(session.state().customization.quick_menu_drag.as_ref().and_then(|d| d.hovered_tab), Some(tools_panel), "dark={dark}: tile hover at {pt:?}");
                drop_t += 10_000_000;
                let out = host.pointer_event(ContactPhase::Up, PointerButton::Primary, pt, vp, drop_t);
                apply_outcome(&mut session, out);
                assert_eq!(session.state().workspace.layout.panel(tools_panel).unwrap().tiles().len(), tools_before + 1, "dark={dark}: tile lands in Tools at {pt:?}");
                assert_eq!(session.state().workspace.layout.panel(qm_panel).unwrap().tiles().len(), qm_before);

                seq += 1;
                drop_t += 10_000_000;
                snapshot = snap(&mut session, Some(&snapshot), seq);
                host.update_snapshot(snapshot.clone(), drop_t);
                let b_sync = host.build_scene(vp, 1.0, Some(dark), drop_t);
                if let Some((event, facts, viewport)) = b_sync.chrome {
                    let _ = session.input(layer_ui::UiInput::Chrome { event, facts, viewport });
                }

                let tools_before = session.state().workspace.layout.panel(tools_panel).unwrap().tiles().len();
                let b_rect = host.target_rect(crate::TargetQuery::Bubble(bubble_id)).expect("bubble rect");
                let b_center = [b_rect.x + b_rect.width * 0.5, b_rect.y + b_rect.height * 0.5];
                drop_t += 10_000_000;
                let out = host.pointer_event(ContactPhase::Down, PointerButton::Primary, b_center, vp, drop_t);
                apply_outcome(&mut session, out);
                drop_t += 10_000_000;
                let out = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [b_center[0] + 24.0, b_center[1]], vp, drop_t);
                apply_outcome(&mut session, out);
                drop_t += 10_000_000;
                let out = host.pointer_event(ContactPhase::Move, PointerButton::Primary, pt, vp, drop_t);
                apply_outcome(&mut session, out);
                assert_eq!(session.state().customization.quick_menu_drag.as_ref().and_then(|d| d.hovered_tab), Some(tools_panel), "dark={dark}: bubble hover at {pt:?}");
                drop_t += 10_000_000;
                let out = host.pointer_event(ContactPhase::Up, PointerButton::Primary, pt, vp, drop_t);
                apply_outcome(&mut session, out);
                assert_eq!(session.state().workspace.layout.panel(tools_panel).unwrap().tiles().len(), tools_before + 1, "dark={dark}: bubble lands in Tools at {pt:?}");
                assert_eq!(session.state().workspace.layout.panel(qm_panel).unwrap().tiles().len(), qm_before);

                seq += 1;
                drop_t += 10_000_000;
                snapshot = snap(&mut session, Some(&snapshot), seq);
                host.update_snapshot(snapshot.clone(), drop_t);
                let b_sync2 = host.build_scene(vp, 1.0, Some(dark), drop_t);
                if let Some((event, facts, viewport)) = b_sync2.chrome {
                    let _ = session.input(layer_ui::UiInput::Chrome { event, facts, viewport });
                }
            }

            let _ = docked_tile;
            drop_t += 10_000_000;
            let down_out = host.pointer_event(ContactPhase::Down, PointerButton::Primary, tile_pt, vp, drop_t);
            apply_outcome(&mut session, down_out);
            assert!(session.state().customization.quick_menu.is_some(), "dark={dark}: pressing outside draggable tile keeps quick menu open");
            drop_t += 10_000_000;
            let up_out = host.pointer_event(ContactPhase::Up, PointerButton::Primary, tile_pt, vp, drop_t);
            assert!(up_out.ops.iter().all(|op| !matches!(op, crate::AppOutputOp::Action(crate::SessionCommand::Ui { action: UiAction::ActivateTile { .. }, .. }))),
                "dark={dark}: unmoved tap on outside draggable tile is consumed");
            apply_outcome(&mut session, up_out);
            assert!(session.state().customization.quick_menu.is_none(), "dark={dark}: unmoved release closes quick menu");

            let color_tile = session.state().workspace.layout.panel(Panel::Toolbar).unwrap().tiles()
                .iter().find(|t| t.control == layer_ui::ToolbarControl::Color).unwrap().id;
            let color_grab = BubbleGrab::Tile { panel: Panel::Toolbar, tile: color_tile };
            let color_under = host.drop_surface_at([360.0, 620.0], crate::host::DraggedSurface::None);
            session.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab: color_grab, phase: ContactPhase::Down, position: [360.0, 620.0], viewport: vp, velocity: None, drop_under: color_under } }).unwrap();
            session.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab: color_grab, phase: ContactPhase::Up, position: [360.0, 620.0], viewport: vp, velocity: None, drop_under: color_under } }).unwrap();
            let color_bubble_id = session.state().workspace.layout.bubbles.bubbles.iter()
                .find(|b| b.source == layer_ui::BubbleSource::Control { control: layer_ui::ToolbarControl::Color })
                .unwrap().id;
            session.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([980.0, 420.0]) },
            }).unwrap();
            seq += 1;
            snapshot = snap(&mut session, Some(&snapshot), seq);
            host.update_snapshot(snapshot.clone(), 120_000_000);
            let built_wheel = host.build_scene(vp, 1.0, Some(dark), 125_000_000);
            if let Some((event, facts, viewport)) = built_wheel.chrome {
                let _ = session.input(layer_ui::UiInput::Chrome { event, facts, viewport });
            }
            let color_view = &snapshot.bubbles.iter().find(|b| b.view.id == color_bubble_id).unwrap().view;
            let wheel_size = color_view.color.unwrap().wheel_size();
            let wheel_center = snapshot.bubble_placements.iter().find(|b| b.id == color_bubble_id).unwrap().center;
            session.dispatch(UiAction::SetColor { rgba: [0.85, 0.2, 0.2, 1.0] }).unwrap();
            let hue_start = [wheel_center[0] + wheel_size * 0.44, wheel_center[1]];
            let hue_moved = [wheel_center[0], wheel_center[1] + wheel_size * 0.44];
            let fg_before_drag = session.state().colors.foreground;
            let w_down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, hue_start, vp, 130_000_000);
            apply_outcome(&mut session, w_down);
            let w_move = host.pointer_event(ContactPhase::Move, PointerButton::Primary, hue_moved, vp, 140_000_000);
            apply_outcome(&mut session, w_move);
            let w_up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, hue_moved, vp, 150_000_000);
            assert!(w_up.ui_actions().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Wheel { id, phase: ContactPhase::Up, .. } } if *id == color_bubble_id)),
                "dark={dark}: wheel drag past threshold finishes with Up");
            apply_outcome(&mut session, w_up);
            assert_ne!(session.state().colors.foreground, fg_before_drag, "dark={dark}: wheel drag keeps chosen color");
            assert!(session.state().customization.quick_menu.is_some(), "dark={dark}: wheel drag leaves quick menu open");
            assert!(session.state().color_picker.preview.is_none(), "dark={dark}: no wheel contact left open in session");

            let hue_cancel_moved = [wheel_center[0] - wheel_size * 0.44, wheel_center[1]];
            let fg_before_cancel = session.state().colors.foreground;
            let rc_down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, hue_start, vp, 152_000_000);
            let wheel_id = rc_down.ui_actions().find_map(|a| match a {
                UiAction::Bubble { action: BubbleAction::Wheel { id, phase: ContactPhase::Down, contact: Some(cid), .. } }
                    if *id == color_bubble_id => Some(*cid),
                _ => None,
            }).expect("wheel Down ID");
            apply_outcome(&mut session, rc_down);
            let rc_move = host.pointer_event(ContactPhase::Move, PointerButton::Primary, hue_cancel_moved, vp, 154_000_000);
            apply_outcome(&mut session, rc_move);
            let moved_fg = session.state().colors.foreground;
            assert_ne!(moved_fg, fg_before_cancel, "dark={dark}: wheel move changes foreground");
            let rc_cancel = host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, hue_cancel_moved, vp, 156_000_000);
            let lost_ids: Vec<_> = rc_cancel.ui_actions().filter_map(|a| match a {
                UiAction::Control { input: layer_ui::ControlInput::Lost { id } } => Some(*id),
                _ => None,
            }).collect();
            assert_eq!(lost_ids, vec![wheel_id], "dark={dark}: physical Cancel after moving emits one Lost for the wheel ID");
            assert!(
                !rc_cancel.ui_actions().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Wheel { phase: ContactPhase::Cancel, .. } })),
                "dark={dark}: physical Cancel after moving emits no Wheel Cancel"
            );
            apply_outcome(&mut session, rc_cancel);
            assert_eq!(session.state().colors.foreground, moved_fg, "dark={dark}: physical Cancel after moving keeps moved color");
            assert!(!session.dispatch(layer_ui::ControlInput::lost(wheel_id)).unwrap().control_admitted, "dark={dark}: no wheel contact left open");
            assert!(session.state().color_picker.preview.is_none(), "dark={dark}: no wheel preview left open");

            let fg_before_unmoved_cancel = session.state().colors.foreground;
            let uc_down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, hue_start, vp, 157_000_000);
            apply_outcome(&mut session, uc_down);
            let uc_cancel = host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, hue_start, vp, 157_500_000);
            assert!(
                uc_cancel.ui_actions().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Wheel { id, phase: ContactPhase::Cancel, .. } } if *id == color_bubble_id)),
                "dark={dark}: physical Cancel below slop cancels wheel"
            );
            assert!(
                !uc_cancel.ui_actions().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Lost { .. } })),
                "dark={dark}: physical Cancel below slop emits no Lost"
            );
            apply_outcome(&mut session, uc_cancel);
            assert_eq!(session.state().colors.foreground, fg_before_unmoved_cancel, "dark={dark}: physical Cancel below slop restores starting color");

            let fg_before_tap = session.state().colors.foreground;
            let tap_pt = [wheel_center[0] + wheel_size * 0.44, wheel_center[1]];
            let t_down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, tap_pt, vp, 158_000_000);
            apply_outcome(&mut session, t_down);
            let t_up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, tap_pt, vp, 159_000_000);
            assert!(t_up.ui_actions().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Wheel { id, phase: ContactPhase::Cancel, .. } } if *id == color_bubble_id)),
                "dark={dark}: unmoved tap on wheel cancels cleanly");
            apply_outcome(&mut session, t_up);
            assert_eq!(session.state().colors.foreground, fg_before_tap, "dark={dark}: unmoved tap restores starting color");
            assert!(session.state().customization.quick_menu.is_none(), "dark={dark}: unmoved tap on wheel closes quick menu");
            assert!(session.state().color_picker.preview.is_none(), "dark={dark}: no wheel contact left open after tap");

            seq += 1;
            snapshot = snap(&mut session, Some(&snapshot), seq);
            host.update_snapshot(snapshot.clone(), 160_000_000);
            let _ = host.build_scene(vp, 1.0, Some(dark), 165_000_000);
            let before_fg = session.state().colors.foreground;
            let sv_start = [wheel_center[0] + wheel_size * 0.12, wheel_center[1]];
            let sv_moved = [wheel_center[0] + wheel_size * 0.24, wheel_center[1] - wheel_size * 0.12];
            let w2_down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, sv_start, vp, 170_000_000);
            apply_outcome(&mut session, w2_down);
            let w2_move = host.pointer_event(ContactPhase::Move, PointerButton::Primary, sv_moved, vp, 180_000_000);
            apply_outcome(&mut session, w2_move);
            let w2_up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, sv_moved, vp, 190_000_000);
            assert!(w2_up.ui_actions().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Wheel { id, phase: ContactPhase::Up, .. } } if *id == color_bubble_id)),
                "dark={dark}: second press on wheel works normally");
            apply_outcome(&mut session, w2_up);
            assert_ne!(session.state().colors.foreground, before_fg, "dark={dark}: second wheel drag picks color normally");
        }
    }

    #[test]
    fn quick_menu_keyboard_focus_arrows_enter_and_escape() {
        use crate::a11y::quick_menu_drawer_node_id;
        use layer_ui::{Panel, QuickMenuAction, UiAction, UiInput};

        let vp = [1280.0, 800.0];
        let mut session = make_session();
        session.set_viewport(vp, [1280, 800]).unwrap();
        let mut host = WorkspaceHost::new();
        let mut seq = 1u64;
        let mut snapshot = snap(&mut session, None, seq);
        host.update_snapshot(snapshot.clone(), 1_000_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 2_000_000);
        let _ = host.focus_canvas(3_000_000);
        assert_eq!(host.focused_a11y_node(), Some(crate::a11y::DRAWING_CANVAS_NODE_ID));

        session.input(UiInput::Key {
            key: "y".into(),
            latin: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
            editing: false,
            divider: None,
        }).unwrap();
        session.input(UiInput::Key {
            key: "y".into(),
            latin: None,
            pressed: false,
            repeat: false,
            modifiers: Default::default(),
            editing: false,
            divider: None,
        }).unwrap();
        seq += 1;
        snapshot = snap(&mut session, Some(&snapshot), seq);
        host.update_snapshot(snapshot.clone(), 4_000_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 5_000_000);

        let tree = host.build_accessibility_tree();
        let drawer_node = tree
            .nodes
            .iter()
            .find(|(id, _)| *id == quick_menu_drawer_node_id())
            .map(|(_, node)| node)
            .expect("quick menu drawer node in a11y tree");
        assert_eq!(drawer_node.label(), Some("Essentials"), "drawer group has menu title");

        let focused_open = host.focused_a11y_node().expect("keyboard open focuses first item");
        assert_ne!(focused_open, crate::a11y::DRAWING_CANVAS_NODE_ID);
        assert!(!host.focus_visible(), "opening with key from canvas shows no focus ring yet");

        let space_key = ctk::KeyPress {
            keysym: ctk::text_edit::KEYSYM_SPACE,
            utf8: " ".into(),
            modifiers: ctk::KeyModifiers::default(),
        };
        assert!(!host.control_takes_key(&space_key), "Space passes to canvas while no focus ring is shown");
        assert!(!host.key_press(&space_key, ctk::KeyPhase::Down(None), 5_500_000).consumed);

        let right_key = ctk::KeyPress {
            keysym: ctk::text_edit::KEYSYM_RIGHT,
            utf8: String::new(),
            modifiers: ctk::KeyModifiers::default(),
        };
        let right_out = host.key_press(&right_key, ctk::KeyPhase::Down(None), 6_000_000);
        assert!(right_out.consumed, "arrow key is consumed by quick menu");
        let focused_after_right = host.focused_a11y_node().expect("focus stays in quick menu");
        assert_ne!(focused_after_right, focused_open, "Right arrow moves focus to next item");
        assert!(host.focus_visible(), "arrow key reveals focus ring");

        let enter_key = ctk::KeyPress {
            keysym: ctk::text_edit::KEYSYM_RETURN,
            utf8: "\r".into(),
            modifiers: ctk::KeyModifiers::default(),
        };
        let enter_out = host.key_press(&enter_key, ctk::KeyPhase::Down(None), 7_000_000);
        assert!(enter_out.consumed);
        let mut activated_tile = false;
        for action in enter_out.ui_actions() {
            let inner = match action {
                UiAction::Control { input } => input.inner_action().unwrap_or(action),
                other => other,
            };
            if matches!(inner, UiAction::ActivateTile { panel: Panel::QuickMenuToolbar(1), .. }) {
                activated_tile = true;
            }
            session.dispatch(action.clone()).unwrap();
        }
        assert!(activated_tile, "Enter activates the focused quick menu tile");
        assert!(session.state().customization.quick_menu.is_none(), "picking tile closes quick menu");
        seq += 1;
        snapshot = snap(&mut session, Some(&snapshot), seq);
        host.update_snapshot(snapshot.clone(), 8_000_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 9_000_000);
        assert_eq!(host.focused_a11y_node(), Some(crate::a11y::DRAWING_CANVAS_NODE_ID), "closing returns focus to canvas");

        session.input(UiInput::Key {
            key: "y".into(),
            latin: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
            editing: false,
            divider: None,
        }).unwrap();
        session.input(UiInput::Key {
            key: "y".into(),
            latin: None,
            pressed: false,
            repeat: false,
            modifiers: Default::default(),
            editing: false,
            divider: None,
        }).unwrap();
        seq += 1;
        snapshot = snap(&mut session, Some(&snapshot), seq);
        host.update_snapshot(snapshot.clone(), 10_000_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 11_000_000);
        let esc_key = ctk::KeyPress {
            keysym: ctk::text_edit::KEYSYM_ESCAPE,
            utf8: String::new(),
            modifiers: ctk::KeyModifiers::default(),
        };
        let esc_out = host.key_press(&esc_key, ctk::KeyPhase::Down(None), 12_000_000);
        assert!(esc_out.consumed);
        assert!(esc_out.ui_actions().any(|a| matches!(a, UiAction::QuickMenu { action: QuickMenuAction::Close })));
    }

    #[test]
    fn quick_menu_phone_child_tile_drawer() {
        use layer_ui::{ContactPhase, Panel, Platform, PointerButton, QuickMenuAction, ToolbarControl, UiAction, UiInput};

        let phone_vp = [390.0, 844.0];
        let mut p_session = UiSession::blank_localized(
            StubRenderer,
            [390, 844],
            Platform::Android,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        let p_layout = WorkspacePreset::initial(Platform::Android, true).layout(Platform::Android);
        let p_capture = WorkspaceCapture::from_template(&p_layout).unwrap();
        let _ = p_session.adopt_workspace(PreparedWorkspace::new(p_capture).unwrap()).unwrap();
        let _ = p_session.finish_workspace_startup();
        p_session.set_host_attention(true);
        p_session.set_viewport(phone_vp, [390, 844]).unwrap();
        let mut p_host = WorkspaceHost::with_platform(Platform::Android);
        p_session.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::Open { menu: layer_ui::STARTER_QUICK_MENU_ID, tab: None, origin: Some([120.0, 320.0]) },
        }).unwrap();
        let layers_tile = p_session
            .state()
            .workspace
            .layout
            .panel(Panel::QuickMenuToolbar(1))
            .unwrap()
            .tiles()
            .iter()
            .find(|t| t.control == ToolbarControl::Panel { panel: Panel::Layers })
            .unwrap()
            .id;
        p_session.dispatch(UiAction::ActivateTile { panel: Panel::QuickMenuToolbar(1), tile: layers_tile }).unwrap();
        assert!(p_session.state().customization.drawer.is_some());
        let p_snap = snap(&mut p_session, None, 1);
        p_host.update_snapshot(p_snap.clone(), 1_000_000);
        let p_built = p_host.build_scene(phone_vp, 1.0, Some(true), 2_000_000);
        let (event, facts, viewport) = p_built.chrome.expect("phone quick menu + child drawer publishes chrome facts");
        let child_anchor = p_session.state().customization.drawer.as_ref().unwrap().anchor;
        let child_bounds = p_host.latest_layout().drawers.iter()
            .find(|d| d.anchor == child_anchor)
            .expect("presented child tile drawer")
            .outline()
            .0;
        let qm_bounds = facts.quick_menu.expect("quick menu bounds");
        let _ = p_session.input(UiInput::Chrome { event, facts: facts.clone(), viewport });
        let probe = [
            if child_bounds.x + child_bounds.width > qm_bounds.x + qm_bounds.width + 6.0 {
                child_bounds.x + child_bounds.width - 4.0
            } else {
                child_bounds.x + child_bounds.width * 0.5
            },
            if child_bounds.y + child_bounds.height > qm_bounds.y + qm_bounds.height + 6.0 {
                child_bounds.y + child_bounds.height - 4.0
            } else {
                child_bounds.y + child_bounds.height * 0.5
            },
        ];
        assert!(child_bounds.contains(probe[0], probe[1]));
        let touch_out = p_host.pointer_event(ContactPhase::Down, PointerButton::Primary, probe, phone_vp, 3_000_000);
        for op in touch_out.ops {
            match op {
                crate::AppOutputOp::Action(crate::SessionCommand::Chrome { event, facts, viewport }) => {
                    let _ = p_session.input(UiInput::Chrome { event, facts, viewport });
                }
                crate::AppOutputOp::Action(crate::SessionCommand::Ui { action, .. }) => {
                    let _ = p_session.dispatch(action);
                }
                _ => {}
            }
        }
        assert!(p_session.state().customization.drawer.is_some(), "touching child drawer on phone keeps it open");
        assert!(p_session.state().customization.quick_menu.is_some(), "touching child drawer on phone keeps quick menu open");
    }

    #[test]
    fn quick_menu_closes_without_fade_or_canvas_block_on_tile_click_and_second_press() {
        use crate::{hit::{ComponentKey, DrawerId, PanelSlot}, panels::PanelPart};
        use layer_ui::{Panel, QuickMenuAction, STARTER_QUICK_MENU_ID, STARTER_QUICK_MENU_TOOLBAR_ID, ToolbarControl, UiAction, UiInput};

        let vp = [1280.0, 800.0];
        let mut session = make_session();
        session.set_viewport(vp, [1280, 800]).unwrap();
        let mut host = WorkspaceHost::new();
        let mut seq = 1u64;
        let mut snapshot = snap(&mut session, None, seq);
        let sync = |session: &mut UiSession<StubRenderer>, host: &mut WorkspaceHost, snapshot: &mut Arc<UiSnapshot>, seq: &mut u64, time: u64| {
            *seq += 1;
            *snapshot = snap(session, Some(snapshot), *seq);
            host.update_snapshot(snapshot.clone(), time);
            host.build_scene(vp, 1.0, Some(false), time)
        };
        host.update_snapshot(snapshot.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(false), 0);

        session.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([600.0, 400.0]) },
        }).unwrap();
        let _ = sync(&mut session, &mut host, &mut snapshot, &mut seq, 10_000_000);
        assert!(host.has_animating_drawers(), "opening keeps its fade motion");
        let open_scene = host.build_scene(vp, 1.0, Some(false), 300_000_000);
        assert!(!host.has_animating_drawers());
        let qm_rect = host.latest_layout().drawers.iter()
            .find(|d| matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. }))
            .expect("open quick menu").geometry.rect;
        let middle = [qm_rect.x + qm_rect.width * 0.5, qm_rect.y + qm_rect.height * 0.5];
        assert!(open_scene.scene.hit_regions.opaque_at(middle));

        let pick_tile = host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
            (matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID)))
                && matches!(host.latest_layout().parts.panel(*hit), Some((_, PanelPart::ToolbarTile { control: ToolbarControl::Command { .. } | ToolbarControl::Brush { .. }, .. }))))
            .then_some(*r)
        }).expect("tool or brush tile in starter quick menu");
        let tile_center = [pick_tile.x + pick_tile.width * 0.5, pick_tile.y + pick_tile.height * 0.5];
        for (phase, t) in [(ContactPhase::Down, 310_000_000), (ContactPhase::Up, 320_000_000)] {
            let out = host.pointer_event(phase, PointerButton::Primary, tile_center, vp, t);
            for a in out.into_ui_actions() {
                let _ = session.dispatch(a);
            }
        }
        assert!(session.state().customization.quick_menu.is_none(), "clicking a tile closes the menu");
        let after_click = sync(&mut session, &mut host, &mut snapshot, &mut seq, 321_000_000);
        assert!(host.latest_layout().drawers.iter().all(|d| !matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. })));
        assert!(!host.has_animating_drawers(), "closing after click has no fade transition");
        assert!(!after_click.scene.hit_regions.opaque_at(middle), "old middle is immediately unblocked after click");

        let reopen = 1_000_000_000;
        session.input(UiInput::Key {
            key: "y".into(),
            latin: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
            editing: false,
            divider: None,
        }).unwrap();
        let _ = sync(&mut session, &mut host, &mut snapshot, &mut seq, reopen);
        assert!(host.has_animating_drawers(), "key open keeps its fade motion");
        let _ = host.build_scene(vp, 1.0, Some(false), reopen + 300_000_000);
        let qm_rect_2 = host.latest_layout().drawers.iter()
            .find(|d| matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. }))
            .expect("reopened quick menu").geometry.rect;
        let middle_2 = [qm_rect_2.x + qm_rect_2.width * 0.5, qm_rect_2.y + qm_rect_2.height * 0.5];
        session.input(UiInput::Key {
            key: "y".into(),
            latin: None,
            pressed: false,
            repeat: false,
            modifiers: Default::default(),
            editing: false,
            divider: None,
        }).unwrap();
        assert!(session.state().customization.quick_menu.is_some(), "releasing key keeps the menu open");
        session.input(UiInput::Key {
            key: "y".into(),
            latin: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
            editing: false,
            divider: None,
        }).unwrap();
        assert!(session.state().customization.quick_menu.is_none(), "second key press closes the menu");
        let after_close = sync(&mut session, &mut host, &mut snapshot, &mut seq, reopen + 401_000_000);
        assert!(host.latest_layout().drawers.iter().all(|d| !matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. })));
        assert!(!host.has_animating_drawers(), "closing after second press has no fade transition");
        assert!(!after_close.scene.hit_regions.opaque_at(middle_2), "old middle is immediately unblocked after second press");
    }

    #[test]
    fn quick_menu_corner_handles_meet_visible_curve_and_keep_interior_content() {
        use ctk_scene::CursorIcon;
        use layer_ui::{Panel, QuickMenuAction, QuickMenuTabKey, ResizeEdge, STARTER_QUICK_MENU_ID, STARTER_QUICK_MENU_TOOLBAR_ID, UiAction, UiInput};

        let vp = [1440.0, 900.0];
        let mut session = make_session();
        session.set_viewport(vp, [1440, 900]).unwrap();
        let mut host = WorkspaceHost::new();
        host.set_reduced_motion(true);
        let mut seq = 1u64;
        let mut snapshot = snap(&mut session, None, seq);
        let sync = |session: &mut UiSession<StubRenderer>, host: &mut WorkspaceHost, snapshot: &mut Arc<UiSnapshot>, seq: &mut u64, time: u64| {
            *seq += 1;
            *snapshot = snap(session, Some(snapshot), *seq);
            host.update_snapshot(snapshot.clone(), time);
            host.build_scene(vp, 1.0, Some(true), time)
        };
        host.update_snapshot(snapshot.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);

        let curve = layer_ui::CAPY_CORNER_CURVE;
        let diag = std::f32::consts::FRAC_1_SQRT_2;
        for tab in [
            QuickMenuTabKey::Toolbar { id: STARTER_QUICK_MENU_TOOLBAR_ID },
            QuickMenuTabKey::Panel { panel: Panel::Color },
        ] {
            session.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: Some(tab), origin: Some([720.0, 450.0]) },
            }).unwrap();
            let built = sync(&mut session, &mut host, &mut snapshot, &mut seq, 10_000_000);
            if let Some((event, facts, viewport)) = built.chrome {
                let _ = session.input(UiInput::Chrome { event, facts, viewport });
            }
            let drawer = host.latest_layout().drawers.iter()
                .find(|d| matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. }))
                .expect("quick menu drawer");
            let rect = drawer.geometry.rect;
            let radii = drawer.geometry.radii.clamped(rect.width, rect.height).0;
            let corners = [
                (ResizeEdge::TopLeft, [rect.x, rect.y], [-1.0_f32, -1.0_f32], radii[0], CursorIcon::NwseResize),
                (ResizeEdge::TopRight, [rect.max_x(), rect.y], [1.0, -1.0], radii[1], CursorIcon::NeswResize),
                (ResizeEdge::BottomRight, [rect.max_x(), rect.max_y()], [1.0, 1.0], radii[2], CursorIcon::NwseResize),
                (ResizeEdge::BottomLeft, [rect.x, rect.max_y()], [-1.0, 1.0], radii[3], CursorIcon::NeswResize),
            ];
            for (edge, corner, dir, r, cursor) in corners {
                let inset = r * curve.safe_interior_inset();
                let on_curve = [corner[0] - dir[0] * inset, corner[1] - dir[1] * inset];
                for d in [1.0_f32, 3.0, 5.0] {
                    let pt = [on_curve[0] + dir[0] * d * diag, on_curve[1] + dir[1] * d * diag];
                    let _ = host.pointer_hover(Some(pt), 20_000_000);
                    assert_eq!(host.desired_cursor(), cursor, "{tab:?} {edge:?} +{d}px cursor");
                    let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, pt, vp, 30_000_000);
                    let mut saw_resize = false;
                    for op in down.ops {
                        match op {
                            crate::AppOutputOp::Action(crate::SessionCommand::Chrome { event, facts, viewport }) => {
                                let _ = session.input(UiInput::Chrome { event, facts, viewport });
                            }
                            crate::AppOutputOp::Action(crate::SessionCommand::Ui {
                                action: UiAction::QuickMenu {
                                    action: QuickMenuAction::Resize { edge: got, phase: ContactPhase::Down, .. },
                                },
                                ..
                            }) => {
                                assert_eq!(got, edge, "{tab:?} {edge:?} +{d}px edge");
                                saw_resize = true;
                            }
                            _ => {}
                        }
                    }
                    assert!(saw_resize, "{tab:?} {edge:?} +{d}px hits resize handle");
                    assert!(session.state().customization.quick_menu.is_some(), "{tab:?} {edge:?} +{d}px never closes menu");
                    let _ = host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, pt, vp, 40_000_000);
                }
                let inside = [on_curve[0] - dir[0] * 2.0 * diag, on_curve[1] - dir[1] * 2.0 * diag];
                let _ = host.pointer_hover(Some(inside), 50_000_000);
                assert_ne!(host.desired_cursor(), cursor, "{tab:?} {edge:?} -2px stays inside body");
                let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, inside, vp, 60_000_000);
                assert!(
                    !down.ui_actions().any(|a| matches!(a, UiAction::QuickMenu { action: QuickMenuAction::Resize { .. } })),
                    "{tab:?} {edge:?} -2px must not start resize"
                );
                let _ = host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, inside, vp, 70_000_000);
            }
        }
    }

    #[test]
    fn quick_menu_toolbar_tiles_stay_mounted_and_inside_body_across_fractional_scales() {
        use crate::{hit::{ComponentKey, DrawerId, PanelSlot}, panels::PanelPart};
        use ctk_scene::Rect;
        use layer_ui::{CommandId, Panel, QuickMenuAction, STARTER_QUICK_MENU_ID, STARTER_QUICK_MENU_TOOLBAR_ID, ToolbarControl, UiAction};
        use std::collections::HashSet;

        let vp = [1280.0, 800.0];
        let scales = [1.0_f32, 1.1, 1.25, 1.333, 1.5, 1.75, 2.0, 2.625];
        let origins = [[311.3_f32, 217.7], [517.6, 303.4], [720.2, 220.8]];
        let pool = [
            ToolbarControl::Command { command: CommandId::Brush },
            ToolbarControl::Command { command: CommandId::Eraser },
            ToolbarControl::Command { command: CommandId::Lasso },
            ToolbarControl::Command { command: CommandId::Move },
            ToolbarControl::Command { command: CommandId::Undo },
            ToolbarControl::Command { command: CommandId::Redo },
            ToolbarControl::Command { command: CommandId::ZoomIn },
            ToolbarControl::Command { command: CommandId::ZoomOut },
            ToolbarControl::Command { command: CommandId::FitCanvas },
            ToolbarControl::Command { command: CommandId::FlipHorizontal },
            ToolbarControl::AlphaLock,
            ToolbarControl::ClipToLayerBelow,
            ToolbarControl::SwapColors,
            ToolbarControl::PreviousTool,
        ];
        let panel = Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID);
        let mut session = make_session();
        session.set_viewport(vp, [1280, 800]).unwrap();
        let existing: Vec<u32> = session.state().workspace.layout.panel(panel).unwrap().tiles().iter().map(|t| t.id).collect();
        for tile in existing {
            session.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::RemoveTile { menu: STARTER_QUICK_MENU_ID, toolbar: STARTER_QUICK_MENU_TOOLBAR_ID, tile },
            }).unwrap();
        }
        let mut host = WorkspaceHost::new();
        host.set_reduced_motion(true);
        let mut seq = 1u64;
        let mut snapshot = snap(&mut session, None, seq);
        host.update_snapshot(snapshot.clone(), 0);

        for (i, control) in pool.into_iter().enumerate() {
            let count = i + 1;
            session.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::InsertControl {
                    menu: STARTER_QUICK_MENU_ID,
                    toolbar: STARTER_QUICK_MENU_TOOLBAR_ID,
                    before: None,
                    control,
                },
            }).unwrap();
            let expected_ids: HashSet<u32> = session.state().workspace.layout.panel(panel).unwrap().tiles().iter().map(|t| t.id).collect();
            assert_eq!(expected_ids.len(), count);
            for origin in origins {
                session.dispatch(UiAction::QuickMenu {
                    action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some(origin) },
                }).unwrap();
                seq += 1;
                snapshot = snap(&mut session, Some(&snapshot), seq);
                host.update_snapshot(snapshot.clone(), seq * 1_000_000);
                for scale in scales {
                    let _ = host.build_scene(vp, scale, Some(false), seq * 1_000_000);
                    let layout = host.latest_layout();
                    let qm = layout.drawers.iter()
                        .find(|d| matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. }))
                        .expect("quick menu drawer");
                    let tab_h = layer_ui::TAB_BAR_HEIGHT;
                    let body = Rect::new(
                        qm.geometry.rect.x,
                        qm.geometry.rect.y + tab_h,
                        qm.geometry.rect.width,
                        (qm.geometry.rect.height - tab_h).max(0.0),
                    );
                    let mut seen = HashSet::new();
                    for (r, _, owner, hit) in layout.hits.iter_entries() {
                        if *owner == ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), panel)
                            && let Some((_, PanelPart::ToolbarTile { tile_id, .. })) = layout.parts.panel(*hit)
                        {
                            assert!(seen.insert(tile_id), "scale={scale} count={count} origin={origin:?}: duplicate tile {tile_id}");
                            assert!(
                                r.x >= body.x - 0.01
                                    && r.y >= body.y - 0.01
                                    && r.max_x() <= body.max_x() + 0.01
                                    && r.max_y() <= body.max_y() + 0.01,
                                "scale={scale} count={count} origin={origin:?}: tile {tile_id} rect {r:?} outside body {body:?}"
                            );
                        }
                    }
                    assert_eq!(seen, expected_ids, "scale={scale} count={count} origin={origin:?}: every tile mounted once");
                }
            }
        }
    }

    #[test]
    fn resized_quick_menu_toolbar_grows_for_added_row_and_restores_saved_size_when_removed() {
        use crate::{hit::{ComponentKey, DrawerId, PanelSlot}, panels::PanelPart};
        use ctk_scene::Rect;
        use layer_ui::{CommandId, Panel, QuickMenuAction, ResizeEdge, STARTER_QUICK_MENU_ID, STARTER_QUICK_MENU_TOOLBAR_ID, ToolbarControl, UiAction, UiInput};
        use std::collections::HashSet;

        let vp = [1280.0, 800.0];
        let panel = Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID);
        let mut session = make_session();
        session.set_viewport(vp, [1280, 800]).unwrap();
        let mut host = WorkspaceHost::new();
        host.set_reduced_motion(true);
        let mut seq = 1u64;
        let mut snapshot = snap(&mut session, None, seq);
        let sync = |session: &mut UiSession<StubRenderer>, host: &mut WorkspaceHost, snapshot: &mut Arc<UiSnapshot>, seq: &mut u64| {
            *seq += 1;
            *snapshot = snap(session, Some(snapshot), *seq);
            host.update_snapshot(snapshot.clone(), *seq * 1_000_000);
            host.build_scene(vp, 1.0, Some(false), *seq * 1_000_000)
        };
        host.update_snapshot(snapshot.clone(), 0);

        session.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([500.0, 300.0]) },
        }).unwrap();
        let built = sync(&mut session, &mut host, &mut snapshot, &mut seq);
        if let Some((event, facts, viewport)) = built.chrome {
            let _ = session.input(UiInput::Chrome { event, facts, viewport });
        }
        let initial = host.latest_layout().drawers.iter()
            .find(|d| matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. }))
            .unwrap().geometry.rect;
        let handle = [initial.x + initial.width * 0.5, initial.max_y() + 2.0];
        for (phase, pos) in [
            (ContactPhase::Down, handle),
            (ContactPhase::Move, [handle[0], handle[1] + 24.0]),
            (ContactPhase::Up, [handle[0], handle[1] + 24.0]),
        ] {
            session.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::Resize { edge: ResizeEdge::Bottom, phase, position: pos, viewport: vp },
            }).unwrap();
        }
        let _ = sync(&mut session, &mut host, &mut snapshot, &mut seq);
        let saved_before = snapshot.settings.settings.effective_quick_menus()
            .iter().find(|m| m.id == STARTER_QUICK_MENU_ID).unwrap()
            .tab_for_panel(panel).unwrap().size.expect("custom saved size");
        let rect_before = host.latest_layout().drawers.iter()
            .find(|d| matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. }))
            .unwrap().geometry.rect;

        session.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::InsertControl {
                menu: STARTER_QUICK_MENU_ID,
                toolbar: STARTER_QUICK_MENU_TOOLBAR_ID,
                before: None,
                control: ToolbarControl::Command { command: CommandId::Hand },
            },
        }).unwrap();
        let added_id = session.state().workspace.layout.panel(panel).unwrap().tiles().last().unwrap().id;
        let _ = sync(&mut session, &mut host, &mut snapshot, &mut seq);
        let layout = host.latest_layout();
        let rect_grown = layout.drawers.iter()
            .find(|d| matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. }))
            .unwrap().geometry.rect;
        assert!(rect_grown.height > rect_before.height + 10.0, "fourth row raises shown height: before={rect_before:?} grown={rect_grown:?}");
        let tab_h = layer_ui::TAB_BAR_HEIGHT;
        let body = Rect::new(rect_grown.x, rect_grown.y + tab_h, rect_grown.width, rect_grown.height - tab_h);
        let expected_ids: HashSet<u32> = session.state().workspace.layout.panel(panel).unwrap().tiles().iter().map(|t| t.id).collect();
        let mut seen = HashSet::new();
        for (r, _, owner, hit) in layout.hits.iter_entries() {
            if *owner == ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), panel)
                && let Some((_, PanelPart::ToolbarTile { tile_id, .. })) = layout.parts.panel(*hit)
            {
                assert!(seen.insert(tile_id));
                assert!(
                    r.x >= body.x - 0.01 && r.y >= body.y - 0.01 && r.max_x() <= body.max_x() + 0.01 && r.max_y() <= body.max_y() + 0.01,
                    "tile {tile_id} rect {r:?} outside body {body:?}"
                );
            }
        }
        assert_eq!(seen, expected_ids);
        let saved_after_add = snapshot.settings.settings.effective_quick_menus()
            .iter().find(|m| m.id == STARTER_QUICK_MENU_ID).unwrap()
            .tab_for_panel(panel).unwrap().size;
        assert_eq!(saved_after_add, Some(saved_before), "saved size is not rewritten when a row is added");

        session.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::RemoveTile { menu: STARTER_QUICK_MENU_ID, toolbar: STARTER_QUICK_MENU_TOOLBAR_ID, tile: added_id },
        }).unwrap();
        let _ = sync(&mut session, &mut host, &mut snapshot, &mut seq);
        let rect_restored = host.latest_layout().drawers.iter()
            .find(|d| matches!(d.anchor, layer_ui::DrawerAnchor::QuickMenu { .. }))
            .unwrap().geometry.rect;
        assert!((rect_restored.height - rect_before.height).abs() < 0.5, "removing added tile restores saved height: before={rect_before:?} restored={rect_restored:?}");
    }

    #[test]
    fn held_outside_docked_tool_still_cancels_after_menu_closes_elsewhere_and_next_click_works() {
        use crate::{hit::{ComponentKey, PanelSlot}, panels::PanelPart};
        use layer_ui::{CommandId, Panel, QuickMenuAction, STARTER_QUICK_MENU_ID, ToolbarControl, UiAction, UiInput};

        let vp = [1280.0, 800.0];
        let mut session = make_session();
        session.set_viewport(vp, [1280, 800]).unwrap();
        let mut host = WorkspaceHost::new();
        host.set_reduced_motion(true);
        let mut seq = 1u64;
        let mut snapshot = snap(&mut session, None, seq);
        let sync = |session: &mut UiSession<StubRenderer>, host: &mut WorkspaceHost, snapshot: &mut Arc<UiSnapshot>, seq: &mut u64, time: u64| {
            *seq += 1;
            *snapshot = snap(session, Some(snapshot), *seq);
            host.update_snapshot(snapshot.clone(), time);
            host.build_scene(vp, 1.0, Some(false), time)
        };
        host.update_snapshot(snapshot.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(false), 0);

        session.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([720.0, 360.0]) },
        }).unwrap();
        let built = sync(&mut session, &mut host, &mut snapshot, &mut seq, 10_000_000);
        if let Some((event, facts, viewport)) = built.chrome {
            let _ = session.input(UiInput::Chrome { event, facts, viewport });
        }

        let tool_before = session.state().brush.tool;
        let tile_rect = host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
            let ComponentKey::Panel(PanelSlot::Group(_), Panel::Toolbar) = owner else { return None };
            let Some((_, PanelPart::ToolbarTile { control: ToolbarControl::Command { command: CommandId::Eraser }, .. })) = host.latest_layout().parts.panel(*hit) else {
                return None;
            };
            Some(*r)
        }).expect("non-active docked tool tile");
        let pt = [tile_rect.x + tile_rect.width * 0.5, tile_rect.y + tile_rect.height * 0.5];

        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, pt, vp, 20_000_000);
        for op in down.ops {
            if let crate::AppOutputOp::Action(crate::SessionCommand::Chrome { event, facts, viewport }) = op {
                let _ = session.input(UiInput::Chrome { event, facts, viewport });
            }
        }
        assert!(session.state().customization.quick_menu.is_some(), "pressing outside drag source keeps quick menu open");

        let close_change = session.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();
        seq += 1;
        snapshot = Arc::new(snapshot.publish_session(&mut session, close_change, seq));
        host.update_snapshot(snapshot.clone(), 30_000_000);
        let _ = host.build_scene(vp, 1.0, Some(false), 30_000_000);
        assert!(session.state().customization.quick_menu.is_none());

        let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, pt, vp, 40_000_000);
        assert!(!up.surfaces_dismissed.is_empty(), "releasing held outside tool after menu closed elsewhere still dismisses the press");
        let activated = up.ui_actions().any(|a| !matches!(a, UiAction::QuickMenu { action: QuickMenuAction::Close } | UiAction::CloseSurfaces { .. }));
        assert!(!activated, "releasing held outside tool after menu closed elsewhere must not choose the tool: {:?}", up.ui_actions().collect::<Vec<_>>());
        for a in up.into_ui_actions() {
            let _ = session.dispatch(a);
        }
        assert_eq!(session.state().brush.tool, tool_before, "tool must stay unchanged");

        let _ = sync(&mut session, &mut host, &mut snapshot, &mut seq, 50_000_000);
        for (phase, t) in [(ContactPhase::Down, 100_000_000), (ContactPhase::Up, 120_000_000)] {
            let out = host.pointer_event(phase, PointerButton::Primary, pt, vp, t);
            for a in out.into_ui_actions() {
                let _ = session.dispatch(a);
            }
        }
        assert_ne!(session.state().brush.tool, tool_before, "next click on the docked tool works normally");
    }

    #[test]
    fn tooltip_never_outlives_or_appears_after_its_button_disappears() {
        use crate::{hit::{ComponentKey, DrawerId, PanelSlot}, panels::PanelPart};
        use ctk::{KeyModifiers, MouseButton, PointerSource};
        use ctk_scene::Rect;
        use layer_ui::{
            CommandId, CustomizationAction, Panel, QuickMenuAction, QuickMenuNewTab,
            STARTER_QUICK_MENU_ID, ToolbarControl, UiAction,
        };

        let vp = [1280.0, 800.0];
        let mouse = PointerSource::Mouse { button: MouseButton::Primary };
        let sample = |pt: [f32; 2]| Some((pt, mouse, KeyModifiers::default()));

        let build_present = |host: &mut WorkspaceHost, seq: &mut u64, t: u64| {
            let _ = host.build_scene(vp, 1.0, Some(true), t);
            *seq += 1;
            host.record_submitted_scene(*seq);
            host.ack_scene_presented(*seq);
        };

        let find_add_tools = |host: &WorkspaceHost| -> Option<Rect> {
            let layout = host.latest_layout();
            layout.hits.iter_entries().find_map(|(r, _, owner, hit)| {
                (matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), Panel::QuickMenuToolbar(_)))
                    && matches!(
                        layout.parts.panel(*hit),
                        Some((_, PanelPart::Action { action: UiAction::Customize { action: CustomizationAction::InsertTools { .. } }, .. }))
                    ))
                .then_some(*r)
            })
        };

        for armed_only in [true, false] {
            let mut session = make_session();
            session.set_viewport(vp, [1280, 800]).unwrap();
            let mut host = WorkspaceHost::new();
            let mut snap_seq = 0u64;
            let mut scene_seq = 0u64;
            let mut snapshot = snap(&mut session, None, snap_seq);
            host.update_snapshot(snapshot.clone(), 0);
            build_present(&mut host, &mut scene_seq, 0);

            session.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::AddTab { menu: STARTER_QUICK_MENU_ID, tab: QuickMenuNewTab::NewToolbar },
            }).unwrap();
            let empty_tab = session.state().settings
                .effective_quick_menus()
                .iter()
                .find(|m| m.id == STARTER_QUICK_MENU_ID)
                .unwrap()
                .tabs
                .last()
                .unwrap()
                .key();
            let toolbar_id = match empty_tab {
                layer_ui::QuickMenuTabKey::Toolbar { id } => id,
                _ => panic!("expected toolbar tab"),
            };
            session.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: Some(empty_tab), origin: Some([640.0, 400.0]) },
            }).unwrap();
            snap_seq += 1;
            snapshot = snap(&mut session, Some(&snapshot), snap_seq);
            host.update_snapshot(snapshot.clone(), 10_000_000);
            build_present(&mut host, &mut scene_seq, 10_000_000);

            let add_rect = find_add_tools(&host).expect("Add Tools button");
            let rest_pt = [add_rect.x + add_rect.width * 0.5, add_rect.y + add_rect.height * 0.5];
            let _ = host.presented_hover(sample(rest_pt), 20_000_000);
            let due = host.next_timer_ns().expect("Add Tools arms tooltip");
            if !armed_only {
                let _ = host.tick_timers(due);
                assert!(host.active_tooltip_popup().is_some());
            }

            session.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::InsertControl {
                    menu: STARTER_QUICK_MENU_ID,
                    toolbar: toolbar_id,
                    before: None,
                    control: ToolbarControl::Command { command: CommandId::Hand },
                },
            }).unwrap();
            let t_insert = if armed_only { due - 10_000_000 } else { due + 10_000_000 };
            snap_seq += 1;
            snapshot = snap(&mut session, Some(&snapshot), snap_seq);
            host.update_snapshot(snapshot.clone(), t_insert);
            let _ = host.build_scene(vp, 1.0, Some(true), t_insert);
            assert!(find_add_tools(&host).is_none(), "Add Tools button replaced by inserted tool");
            if armed_only {
                let _ = host.tick_timers(due);
                assert!(
                    host.active_tooltip_popup().is_none(),
                    "insert_control_armed: tooltip opened after Add Tools vanished"
                );
            } else {
                assert!(
                    host.active_tooltip_popup().is_none(),
                    "insert_control_visible: tooltip outlived vanished Add Tools"
                );
            }
        }
    }

    #[test]
    fn every_default_workspace_tooltip_stays_up_across_presented_frames() {
        use ctk::{KeyModifiers, MouseButton, PointerSource};

        layer_ui_kit::CapyTheme::install_ui_font();
        let vp = [1600.0_f32, 1000.0_f32];
        let mouse = PointerSource::Mouse { button: MouseButton::Primary };

        for (name, preset) in [("Paint", WorkspacePreset::Illustrator), ("Sketch", WorkspacePreset::Painter)] {
            let mut session = UiSession::blank_localized(
                StubRenderer,
                [1600, 1000],
                Platform::Gtk,
                Localizer::shared(UiLanguage::English),
            )
            .unwrap();
            let layout = preset.layout(Platform::Gtk);
            session.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
            let _ = session.finish_workspace_startup();
            session.set_host_attention(true);
            session.set_viewport(vp, [1600, 1000]).unwrap();

            let mut host = WorkspaceHost::new();
            let mut snap_seq = 0u64;
            let mut scene_seq = 0u64;
            let mut t = 1_000_000_000u64;
            let mut snapshot = snap(&mut session, None, snap_seq);
            host.update_snapshot(snapshot.clone(), t);
            let built0 = host.build_scene(vp, 1.0, Some(true), t);
            for a in built0.actions {
                snap_seq = host.next_action_seq();
                let _ = session.dispatch(a);
            }
            snapshot = snap(&mut session, Some(&snapshot), snap_seq);
            host.update_snapshot(snapshot.clone(), t);
            let _ = host.build_scene(vp, 1.0, Some(true), t);
            scene_seq += 1;
            host.record_submitted_scene(scene_seq);
            host.ack_scene_presented(scene_seq);

            let loc = snapshot.settings.localization.clone();
            let targets: Vec<([f32; 2], ctk::TooltipContent)> = {
                let laid = host.latest_layout();
                let mut seen = Vec::new();
                for (rect, hit) in laid.hits.iter() {
                    if rect.width <= 1.0 || rect.height <= 1.0 {
                        continue;
                    }
                    let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
                    let Some((routed, _)) = laid.hits.routed_hit_scrolled(center, &[]) else {
                        continue;
                    };
                    if routed.target != *hit {
                        continue;
                    }
                    let Some(tip) = crate::targets::tooltip_for(&laid.parts, Some(&snapshot), *hit, &loc, laid.maximized) else {
                        continue;
                    };
                    if !tip.is_empty() {
                        seen.push((center, tip));
                    }
                }
                seen
            };
            assert!(targets.len() >= 10, "{name}: expected tipped targets in default workspace, found {}", targets.len());

            for (center, expected) in targets {
                t += 10_000_000;
                let _ = host.pointer_hover(None, t);
                t += ctk::TOOLTIP_DELAY_NS + 10_000_000;
                let _ = host.tick_timers(t);
                assert!(host.active_tooltip_popup().is_none(), "{name}: cleared prior tooltip before {center:?}");
                let _ = host.pointer_hover(Some(center), t);
                t += ctk::TOOLTIP_DELAY_NS;
                let _ = host.tick_timers(t);
                let opened = host.active_tooltip_popup().unwrap_or_else(|| panic!("{name}: target at {center:?} ({:?}) did not open tooltip", expected.text));
                let (id, anchor) = (opened.id, opened.anchor_rect);
                assert!(matches!(&opened.kind, ctk::PopupKind::Tooltip(cur) if *cur == expected), "{name}: unexpected tooltip for {:?}", expected.text);
                assert!(!anchor.is_empty(), "{name}: empty anchor for {:?}", expected.text);

                for frame in 1..=3 {
                    t += 16_666_667;
                    let _ = host.build_scene(vp, 1.0, Some(true), t);
                    scene_seq += 1;
                    host.record_submitted_scene(scene_seq);
                    host.ack_scene_presented(scene_seq);
                    let _ = host.presented_hover(Some((center, mouse, KeyModifiers::default())), t + 1_000_000);
                    let still = host.active_tooltip_popup().unwrap_or_else(|| {
                        panic!("{name} frame {frame}: tooltip {:?} disappeared while its button stayed at {center:?}", expected.text)
                    });
                    assert_eq!(still.id, id, "{name} frame {frame}: tooltip {:?} re-armed or changed id", expected.text);
                    assert_eq!(still.anchor_rect, anchor, "{name} frame {frame}: tooltip {:?} anchor moved", expected.text);
                    assert!(matches!(&still.kind, ctk::PopupKind::Tooltip(cur) if *cur == expected), "{name} frame {frame}: tooltip {:?} content changed", expected.text);
                }
            }
        }
    }

    #[test]
    fn phone_tile_hold_drag_into_open_quick_menu_shows_marker_and_adds_copy() {
        use layer_ui_kit::components::header::phone::PhonePart;
        use ctk::{PointerEvent, PointerPhase};
        use layer_ui::{Panel, PhoneTileKind, Platform, QuickMenuAction, STARTER_QUICK_MENU_ID, STARTER_QUICK_MENU_TOOLBAR_ID, ToolbarControl, UiAction, UiInput};

        let vp = [390.0, 844.0];
        let mut session = UiSession::blank_localized(
            StubRenderer,
            [390, 844],
            Platform::Android,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        let layout = WorkspacePreset::initial(Platform::Android, true).layout(Platform::Android);
        let capture = WorkspaceCapture::from_template(&layout).unwrap();
        let _ = session.adopt_workspace(PreparedWorkspace::new(capture).unwrap()).unwrap();
        let _ = session.finish_workspace_startup();
        session.set_host_attention(true);
        session.set_viewport(vp, [390, 844]).unwrap();
        let mut host = WorkspaceHost::with_platform(Platform::Android);
        host.set_reduced_motion(true);

        session.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([140.0, 340.0]) },
        }).unwrap();

        let mut seq = 0u64;
        let mut t = 1_000_000u64;
        let mut snapshot: Option<Arc<UiSnapshot>> = None;
        let sync = |session: &mut UiSession<StubRenderer>, host: &mut WorkspaceHost, snapshot: &mut Option<Arc<UiSnapshot>>, seq: &mut u64, t: &mut u64| {
            *seq += 1;
            *t += 16_000_000;
            let _ = session.step_bubbles(*t);
            let next = snap(session, snapshot.as_deref(), *seq);
            host.update_snapshot(next.clone(), *t);
            let built = host.build_scene(vp, 1.0, Some(true), *t);
            if let Some((event, facts, viewport)) = built.chrome {
                let _ = session.input(UiInput::Chrome { event, facts, viewport });
            }
            *snapshot = Some(next);
        };
        let apply = |session: &mut UiSession<StubRenderer>, out: crate::UiEventOutcome| {
            for op in out.ops {
                match op {
                    crate::AppOutputOp::Action(crate::SessionCommand::Chrome { event, facts, viewport }) => {
                        let _ = session.input(UiInput::Chrome { event, facts, viewport });
                    }
                    crate::AppOutputOp::Action(crate::SessionCommand::Ui { action, .. }) => {
                        session.dispatch(action).unwrap();
                    }
                    _ => {}
                }
            }
        };

        sync(&mut session, &mut host, &mut snapshot, &mut seq, &mut t);
        let qm_panel = Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID);
        let qm_before = session.state().workspace.layout.panel(qm_panel).unwrap().tiles().len();
        let color_tile = snapshot.as_ref().unwrap().phone_bar.as_ref().unwrap().tiles.iter()
            .find(|tile| tile.kind == PhoneTileKind::Control(ToolbarControl::Color))
            .expect("Color tile on phone bar")
            .id;
        let phone_tiles_before = snapshot.as_ref().unwrap().phone_bar.as_ref().unwrap().tiles.len();
        let tile_rect = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            (host.latest_layout().parts.phone(*hit) == Some(PhonePart::Tile(color_tile))).then_some(*r)
        }).expect("Color tile hit rect");
        let tile_pt = [tile_rect.x + tile_rect.width * 0.5, tile_rect.y + tile_rect.height * 0.5];
        let qm_rect = host.latest_layout().quick_menu_rect().expect("open Essentials rect");
        let qm_pt = [qm_rect.x + qm_rect.width * 0.5, qm_rect.y + qm_rect.height * 0.65];

        let out = host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Down, tile_pt, vp, t));
        apply(&mut session, out);
        sync(&mut session, &mut host, &mut snapshot, &mut seq, &mut t);
        let due = host.next_timer_ns().expect("hold timer for phone tile");
        t = due;
        let out = host.tick_timers(t);
        apply(&mut session, out);
        sync(&mut session, &mut host, &mut snapshot, &mut seq, &mut t);

        let mid = [(tile_pt[0] + qm_pt[0]) * 0.5, (tile_pt[1] + qm_pt[1]) * 0.5];
        let qm_pt2 = [qm_pt[0] + 4.0, qm_pt[1]];
        for pos in [mid, qm_pt, qm_pt2] {
            t += 16_000_000;
            let out = host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Move, pos, vp, t));
            apply(&mut session, out);
            sync(&mut session, &mut host, &mut snapshot, &mut seq, &mut t);
        }
        assert!(
            session.state().customization.quick_menu_drag.as_ref().is_some_and(|d| d.copy && d.drop_hint.is_some()),
            "dragging lifted phone tile into open quick menu must show copy marker",
        );

        t += 16_000_000;
        let out = host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Up, qm_pt2, vp, t));
        apply(&mut session, out);
        sync(&mut session, &mut host, &mut snapshot, &mut seq, &mut t);

        let qm_tiles = session.state().workspace.layout.panel(qm_panel).unwrap().tiles();
        assert_eq!(qm_tiles.len(), qm_before + 1, "Essentials must gain a copy of the dragged phone tile");
        assert!(qm_tiles.iter().any(|tile| tile.control == ToolbarControl::Color));
        assert_eq!(snapshot.as_ref().unwrap().phone_bar.as_ref().unwrap().tiles.len(), phone_tiles_before);
    }

    #[test]
    fn every_drop_source_drops_on_open_quick_menu_and_bare_canvas_through_real_pointer_input() {
        use crate::{
            brush_library::LibraryItem,
            brush_settings::BrushItem,
            dialogs::DialogItem,
            hit::{ComponentKey, DrawerId, PanelSlot},
            overlays::OverlayPart,
            panels::PanelPart,
            workspace::WorkspacePart,
        };
        use ctk::{PointerEvent, PointerPhase};
        use layer_ui::{
            BrushLibraryAction, BubbleAction, BubbleGrab, CustomizationAction, DropSurface, Panel,
            PhoneTileKind, Platform, QuickMenuAction, STARTER_QUICK_MENU_ID,
            STARTER_QUICK_MENU_TOOLBAR_ID, ToolVariant, ToolbarControl, UiAction, UiInput,
        };
        use layer_ui_kit::components::form::FormTarget;
        use layer_ui_kit::components::header::phone::PhonePart;

        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Source {
            PhoneTile,
            ToolbarTile,
            ToolSetTile,
            BrushRow,
            ColorWheel,
            Bubble,
            FloatingGroup,
            Column,
            QuickMenuTile,
        }
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Dest {
            QuickMenu,
            Canvas,
        }

        let center = |r: ctk_scene::Rect| [r.x + r.width * 0.5, r.y + r.height * 0.5];
        let sync = |session: &mut UiSession<StubRenderer>,
                    host: &mut WorkspaceHost,
                    snapshot: &mut Option<Arc<UiSnapshot>>,
                    vp: [f32; 2],
                    seq: &mut u64,
                    t: &mut u64|
         -> crate::BuiltScene {
            *seq += 1;
            *t += 16_000_000;
            let _ = session.step_bubbles(*t);
            let next = snap(session, snapshot.as_deref(), *seq);
            host.update_snapshot(next.clone(), *t);
            let built = host.build_scene(vp, 1.0, Some(true), *t);
            if let Some((event, facts, viewport)) = built.chrome.clone() {
                let _ = session.input(UiInput::Chrome { event, facts, viewport });
            }
            for action in &built.actions {
                if matches!(action, UiAction::BrushSettings { .. }) {
                    let _ = session.dispatch(action.clone());
                }
            }
            *snapshot = Some(next);
            built
        };
        let apply = |session: &mut UiSession<StubRenderer>, out: crate::UiEventOutcome| -> Option<DropSurface> {
            let mut seen = None;
            for op in out.ops {
                match op {
                    crate::AppOutputOp::Action(crate::SessionCommand::Chrome { event, facts, viewport }) => {
                        let _ = session.input(UiInput::Chrome { event, facts, viewport });
                    }
                    crate::AppOutputOp::Action(crate::SessionCommand::Ui { action, .. }) => {
                        match &action {
                            UiAction::QuickMenu { action: QuickMenuAction::DragControl { drop_under, .. } }
                            | UiAction::Bubble { action: BubbleAction::Drag { drop_under, .. } }
                            | UiAction::DragWorkspace { drop_under, .. } => {
                                seen = Some(*drop_under);
                            }
                            _ => {}
                        }
                        session.dispatch(action).unwrap();
                    }
                    _ => {}
                }
            }
            seen
        };
        let find_canvas_pt = |built: &crate::BuiltScene, session: &UiSession<StubRenderer>, avoid: Option<ctk_scene::Rect>, kind: ctk_scene::HitPointerKind| -> [f32; 2] {
            let wa = session.state().camera.work_area;
            for iy in 1..20 {
                let fy = iy as f32 / 20.0;
                for ix in 1..20 {
                    let fx = ix as f32 / 20.0;
                    let pt = [wa[0] + wa[2] * fx, wa[1] + wa[3] * fy];
                    if avoid.is_some_and(|r| ctk_scene::Rect::new(r.x - 56.0, r.y - 56.0, r.width + 112.0, r.height + 112.0).contains(pt)) {
                        continue;
                    }
                    if built.scene.hit_regions.opaque_hit_for(pt, kind).is_none() {
                        return pt;
                    }
                }
            }
            panic!("could not find bare canvas point in work_area {wa:?}");
        };
        let qm_panel = Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID);
        let qm_tile_count = |session: &UiSession<StubRenderer>| {
            session.state().workspace.layout.panel(qm_panel).unwrap().tiles().len()
        };
        let qm_tab_count = |snap: &UiSnapshot| {
            snap.settings
                .settings
                .effective_quick_menus()
                .iter()
                .find(|m| m.id == STARTER_QUICK_MENU_ID)
                .unwrap()
                .tabs
                .len()
        };
        let desktop_rig = |vp: [f32; 2]| {
            let mut session = UiSession::blank_localized(
                StubRenderer,
                [vp[0] as u32, vp[1] as u32],
                Platform::Gtk,
                Localizer::shared(UiLanguage::English),
            )
            .unwrap();
            let layout = WorkspacePreset::Illustrator.layout(Platform::Gtk);
            let capture = WorkspaceCapture::from_template(&layout).unwrap();
            let _ = session.adopt_workspace(PreparedWorkspace::new(capture).unwrap()).unwrap();
            let _ = session.finish_workspace_startup();
            session.set_host_attention(true);
            session.set_viewport(vp, [vp[0] as u32, vp[1] as u32]).unwrap();
            let mut host = WorkspaceHost::new();
            host.set_reduced_motion(true);
            (session, host)
        };
        let phone_rig = |vp: [f32; 2]| {
            let mut session = UiSession::blank_localized(
                StubRenderer,
                [vp[0] as u32, vp[1] as u32],
                Platform::Android,
                Localizer::shared(UiLanguage::English),
            )
            .unwrap();
            let layout = WorkspacePreset::initial(Platform::Android, true).layout(Platform::Android);
            let capture = WorkspaceCapture::from_template(&layout).unwrap();
            let _ = session.adopt_workspace(PreparedWorkspace::new(capture).unwrap()).unwrap();
            let _ = session.finish_workspace_startup();
            session.set_host_attention(true);
            session.set_viewport(vp, [vp[0] as u32, vp[1] as u32]).unwrap();
            let mut host = WorkspaceHost::with_platform(Platform::Android);
            host.set_reduced_motion(true);
            (session, host)
        };

        let cases = [
            Source::PhoneTile,
            Source::ToolbarTile,
            Source::ToolSetTile,
            Source::BrushRow,
            Source::ColorWheel,
            Source::Bubble,
            Source::FloatingGroup,
            Source::Column,
            Source::QuickMenuTile,
        ];

        for source in cases {
            for dest in [Dest::QuickMenu, Dest::Canvas] {
                let label = format!("{source:?}/{dest:?}");
                let vp = match source {
                    Source::PhoneTile => [390.0, 844.0],
                    Source::BrushRow => [1920.0, 1080.0],
                    _ => [1280.0, 800.0],
                };
                let (mut session, mut host) = if source == Source::PhoneTile {
                    phone_rig(vp)
                } else {
                    desktop_rig(vp)
                };
                let (mut seq, mut t, mut snapshot) = (0u64, 1_000_000u64, None);
                let _ = sync(&mut session, &mut host, &mut snapshot, vp, &mut seq, &mut t);

                let mut tracked_bubble = None;
                let mut floating_group = None;

                match source {
                    Source::PhoneTile => {
                        session.dispatch(UiAction::QuickMenu {
                            action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([140.0, 340.0]) },
                        }).unwrap();
                    }
                    Source::ToolbarTile => {
                        session.dispatch(UiAction::QuickMenu {
                            action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([620.0, 260.0]) },
                        }).unwrap();
                    }
                    Source::ToolSetTile => {
                        let group = session.state().workspace.layout.panel_group(Panel::Brushes).unwrap();
                        session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Brushes }).unwrap();
                        session.dispatch(UiAction::QuickMenu {
                            action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([560.0, 260.0]) },
                        }).unwrap();
                    }
                    Source::BrushRow => {
                        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::OpenLibrary }).unwrap();
                        let _ = sync(&mut session, &mut host, &mut snapshot, vp, &mut seq, &mut t);
                        let lib_max_x = host.latest_layout().hits.iter_entries()
                            .filter(|(_, _, owner, _)| **owner == ComponentKey::BrushSettings)
                            .map(|(r, ..)| r.max_x())
                            .fold(0.0f32, f32::max);
                        let qm_x = if lib_max_x + 280.0 < vp[0] { lib_max_x + 40.0 } else { 1020.0 };
                        session.dispatch(UiAction::QuickMenu {
                            action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([qm_x, 220.0]) },
                        }).unwrap();
                    }
                    Source::ColorWheel => {
                        let color_r = host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
                            (matches!(owner, ComponentKey::Panel(PanelSlot::Group(_), Panel::Toolbar))
                                && matches!(host.latest_layout().parts.panel(*hit)?.1, PanelPart::ToolbarTile { control: ToolbarControl::Color, .. }))
                            .then_some(*r)
                        }).expect("docked Color tile");
                        let start = center(color_r);
                        let spawn_pt = [420.0, 420.0];
                        for (phase, pos) in [(ContactPhase::Down, start), (ContactPhase::Move, [start[0] + 24.0, start[1]]), (ContactPhase::Move, spawn_pt), (ContactPhase::Up, spawn_pt)] {
                            t += 16_000_000;
                            let out = host.pointer_event(phase, PointerButton::Primary, pos, vp, t);
                            let _ = apply(&mut session, out);
                            let _ = sync(&mut session, &mut host, &mut snapshot, vp, &mut seq, &mut t);
                        }
                        tracked_bubble = Some(session.state().workspace.layout.bubbles.bubbles[0].id);
                        session.dispatch(UiAction::QuickMenu {
                            action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([780.0, 260.0]) },
                        }).unwrap();
                    }
                    Source::Bubble => {
                        let group = session.state().workspace.layout.panel_group(Panel::Brushes).unwrap();
                        session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Brushes }).unwrap();
                        let _ = sync(&mut session, &mut host, &mut snapshot, vp, &mut seq, &mut t);
                        let brush_r = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                            matches!(
                                host.latest_layout().parts.panel(*hit),
                                Some((Panel::Brushes, PanelPart::ToolChoice { grab: BubbleGrab::Variant { variant: ToolVariant::BrushPreset { .. } }, .. }))
                            )
                            .then_some(*r)
                        }).expect("Brushes panel choice");
                        let start = center(brush_r);
                        let spawn_pt = [420.0, 420.0];
                        for (phase, pos) in [(ContactPhase::Down, start), (ContactPhase::Move, [start[0] - 48.0, start[1]]), (ContactPhase::Move, spawn_pt), (ContactPhase::Up, spawn_pt)] {
                            t += 16_000_000;
                            let out = host.pointer_event(phase, PointerButton::Primary, pos, vp, t);
                            let _ = apply(&mut session, out);
                            let _ = sync(&mut session, &mut host, &mut snapshot, vp, &mut seq, &mut t);
                        }
                        tracked_bubble = Some(session.state().workspace.layout.bubbles.bubbles[0].id);
                        session.dispatch(UiAction::QuickMenu {
                            action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([780.0, 260.0]) },
                        }).unwrap();
                    }
                    Source::FloatingGroup => {
                        session.dispatch(UiAction::MovePanel {
                            panel: Panel::Navigator,
                            target: layer_ui::DockTarget::Float { position: [340.0, 420.0] },
                            viewport: vp,
                        }).unwrap();
                        let gid = session.state().workspace.layout.panel_group(Panel::Navigator).unwrap();
                        floating_group = Some(gid);
                        assert!(
                            session.state().workspace.layout.floating.iter().any(|f| matches!(&f.root, layer_ui::DockNode::Tabs { id, .. } if *id == gid)),
                            "{label}: Navigator must be floating",
                        );
                        session.dispatch(UiAction::QuickMenu {
                            action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([780.0, 220.0]) },
                        }).unwrap();
                    }
                    Source::Column => {
                        let group = session.state().workspace.layout.panel_group(Panel::Layers).unwrap();
                        session.dispatch(UiAction::Customize {
                            action: CustomizationAction::SetColumnCollapsed { group, collapsed: true },
                        }).unwrap();
                        session.dispatch(UiAction::QuickMenu {
                            action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([620.0, 260.0]) },
                        }).unwrap();
                    }
                    Source::QuickMenuTile => {
                        session.dispatch(UiAction::QuickMenu {
                            action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([640.0, 260.0]) },
                        }).unwrap();
                    }
                }

                let built = sync(&mut session, &mut host, &mut snapshot, vp, &mut seq, &mut t);
                let qm_rect = host.latest_layout().quick_menu_rect().expect("open Essentials rect");
                let qm_drop_pt = [qm_rect.x + qm_rect.width * 0.5, qm_rect.y + qm_rect.height * 0.65];
                let hit_kind = if source == Source::PhoneTile {
                    ctk_scene::HitPointerKind::Touch
                } else {
                    ctk_scene::HitPointerKind::Mouse
                };
                let canvas_pt = find_canvas_pt(&built, &session, Some(qm_rect), hit_kind);

                let qm_tiles_before = qm_tile_count(&session);
                let qm_tabs_before = qm_tab_count(snapshot.as_ref().unwrap());
                let bubbles_before = session.state().workspace.layout.bubbles.bubbles.len();
                let bubble_pos_before = tracked_bubble.map(|id| {
                    snapshot.as_ref().unwrap().bubble_placements.iter().find(|p| p.id == id).unwrap().center
                });
                let float_pos_before = floating_group.map(|gid| {
                    session.state().workspace.layout.floating.iter()
                        .find(|f| matches!(&f.root, layer_ui::DockNode::Tabs { id, .. } if *id == gid))
                        .unwrap()
                        .position
                });
                let phone_tiles_before = snapshot.as_ref().unwrap().phone_bar.as_ref().map(|b| b.tiles.len());
                let qm_order_before: Vec<u32> = session.state().workspace.layout.panel(qm_panel).unwrap().tiles().iter().map(|t| t.id).collect();

                let (start_pt, nudge_pt, target_pt, hold_lift, use_touch) = match source {
                    Source::PhoneTile => {
                        let color_tile = snapshot.as_ref().unwrap().phone_bar.as_ref().unwrap().tiles.iter()
                            .find(|tile| tile.kind == PhoneTileKind::Control(ToolbarControl::Color))
                            .expect("Color tile on phone bar").id;
                        let r = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                            (host.latest_layout().parts.phone(*hit) == Some(PhonePart::Tile(color_tile))).then_some(*r)
                        }).expect("phone Color tile rect");
                        let start = center(r);
                        let target = if dest == Dest::QuickMenu { qm_drop_pt } else { canvas_pt };
                        (start, [(start[0] + target[0]) * 0.5, (start[1] + target[1]) * 0.5], target, true, true)
                    }
                    Source::ToolbarTile => {
                        let r = host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
                            (matches!(owner, ComponentKey::Panel(PanelSlot::Group(_), Panel::Toolbar))
                                && matches!(host.latest_layout().parts.panel(*hit)?.1, PanelPart::ToolbarTile { control, .. } if layer_ui::BubbleSource::tears_without_hold(control)))
                            .then_some(*r)
                        }).expect("docked toolbar tile");
                        let start = center(r);
                        let target = if dest == Dest::QuickMenu { qm_drop_pt } else { canvas_pt };
                        (start, [start[0] + 28.0, start[1]], target, false, false)
                    }
                    Source::ToolSetTile => {
                        let r = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                            matches!(
                                host.latest_layout().parts.panel(*hit),
                                Some((Panel::Brushes, PanelPart::ToolChoice { grab: BubbleGrab::Variant { variant: ToolVariant::BrushPreset { .. } }, .. }))
                            )
                            .then_some(*r)
                        }).expect("Tool Set brush choice");
                        let start = center(r);
                        let target = if dest == Dest::QuickMenu { qm_drop_pt } else { canvas_pt };
                        (start, [start[0] - 60.0, start[1]], target, false, false)
                    }
                    Source::BrushRow => {
                        let r = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                            let is_brush = host.latest_layout().parts.with_overlay(*hit, |part| {
                                matches!(
                                    part,
                                    OverlayPart::Form(f) if f.target == FormTarget::Activate
                                        && matches!(f.item, DialogItem::Brush(BrushItem::Library(LibraryItem::Brush(_))))
                                )
                            }) == Some(true);
                            is_brush.then_some(*r)
                        }).expect("Brush Library row");
                        let start = center(r);
                        let target = if dest == Dest::QuickMenu { qm_drop_pt } else { canvas_pt };
                        (start, [target[0], start[1]], target, false, false)
                    }
                    Source::ColorWheel => {
                        let r = host.target_rect(crate::TargetQuery::Bubble(tracked_bubble.unwrap())).expect("Color wheel rect");
                        let start = center(r);
                        let target = if dest == Dest::QuickMenu { qm_drop_pt } else { canvas_pt };
                        (start, [start[0] + r.width * 1.15, start[1]], target, false, false)
                    }
                    Source::Bubble => {
                        let r = host.target_rect(crate::TargetQuery::Bubble(tracked_bubble.unwrap())).expect("bubble rect");
                        let start = center(r);
                        let target = if dest == Dest::QuickMenu { qm_drop_pt } else { canvas_pt };
                        (start, [start[0] + 24.0, start[1]], target, false, false)
                    }
                    Source::FloatingGroup => {
                        let r = host.target_rect(crate::TargetQuery::GroupGrip(Panel::Navigator)).expect("floating Navigator grip");
                        let start = center(r);
                        let target = if dest == Dest::QuickMenu { qm_drop_pt } else { canvas_pt };
                        (start, [start[0] + 24.0, start[1]], target, false, false)
                    }
                    Source::Column => {
                        let r = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                            matches!(
                                host.latest_layout().parts.workspace(*hit),
                                Some(WorkspacePart::CollapsedColumnGrip { .. })
                            )
                            .then_some(*r)
                        }).or_else(|| {
                            host.latest_layout().hits.iter().find_map(|(r, hit)| {
                                matches!(
                                    host.latest_layout().parts.workspace(*hit),
                                    Some(WorkspacePart::CollapsedColumnBody { .. })
                                )
                                .then_some(*r)
                            })
                        }).expect("collapsed column grip/body");
                        let start = center(r);
                        let target = if dest == Dest::QuickMenu { qm_drop_pt } else { canvas_pt };
                        (start, [start[0] - 28.0, start[1]], target, false, false)
                    }
                    Source::QuickMenuTile => {
                        let qm_tiles: Vec<(ctk_scene::Rect, ToolbarControl)> = host.latest_layout().hits.iter_entries()
                            .filter(|(_, _, owner, _)| matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), p) if *p == qm_panel))
                            .filter_map(|(r, _, _, hit)| match host.latest_layout().parts.panel(*hit)?.1 {
                                PanelPart::ToolbarTile { control, .. } => Some((*r, control)),
                                _ => None,
                            })
                            .collect();
                        let first_r = qm_tiles.iter()
                            .find(|(_, c)| layer_ui::BubbleSource::for_control(*c).is_some())
                            .expect("bubble-capable tile in Essentials")
                            .0;
                        let last_r = qm_tiles.iter()
                            .max_by(|(a, _), (b, _)| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)))
                            .expect("last tile in Essentials")
                            .0;
                        let start = center(first_r);
                        let target = if dest == Dest::QuickMenu {
                            [last_r.max_x() - 2.0, last_r.y + last_r.height * 0.5]
                        } else {
                            canvas_pt
                        };
                        (start, [(start[0] + target[0]) * 0.5, (start[1] + target[1]) * 0.5], target, true, false)
                    }
                };

                let send_pt = |host: &mut WorkspaceHost, phase: PointerPhase, pos: [f32; 2], time: u64| {
                    if use_touch {
                        host.dispatch_pointer(PointerEvent::touch(1, phase, pos, vp, time))
                    } else {
                        host.dispatch_pointer(PointerEvent::mouse(ctk::MouseButton::Primary, phase, pos, vp, time))
                    }
                };

                let out = send_pt(&mut host, PointerPhase::Down, start_pt, t);
                let _ = apply(&mut session, out);
                let _ = sync(&mut session, &mut host, &mut snapshot, vp, &mut seq, &mut t);
                if hold_lift {
                    let due = host.next_timer_ns().unwrap_or_else(|| panic!("{label}: expected hold timer"));
                    t = due;
                    let out = host.tick_timers(t);
                    let _ = apply(&mut session, out);
                    let _ = sync(&mut session, &mut host, &mut snapshot, vp, &mut seq, &mut t);
                }

                let target_pt2 = [target_pt[0] + 2.0, target_pt[1]];
                let mut last_under = None;
                for pos in [nudge_pt, target_pt, target_pt2] {
                    t += 16_000_000;
                    let out = send_pt(&mut host, PointerPhase::Move, pos, t);
                    if let Some(under) = apply(&mut session, out) {
                        last_under = Some(under);
                    }
                    let _ = sync(&mut session, &mut host, &mut snapshot, vp, &mut seq, &mut t);
                }
                let hover_has_marker = session.state().customization.quick_menu_drag.as_ref().is_some_and(|d| d.drop_hint.is_some());

                t += 16_000_000;
                let out = send_pt(&mut host, PointerPhase::Up, target_pt2, t);
                let up_under = apply(&mut session, out).or(last_under);
                let _ = sync(&mut session, &mut host, &mut snapshot, vp, &mut seq, &mut t);

                let expected_under = match (source, dest) {
                    (Source::Column, _) => DropSurface::Canvas,
                    (_, Dest::QuickMenu) => DropSurface::QuickMenu,
                    (_, Dest::Canvas) => DropSurface::Canvas,
                };
                assert_eq!(up_under, Some(expected_under), "{label}: drop_under must match {expected_under:?}");

                match (source, dest) {
                    (Source::PhoneTile, Dest::QuickMenu) => {
                        assert!(hover_has_marker, "{label}: marker visible over quick menu");
                        assert_eq!(qm_tile_count(&session), qm_tiles_before + 1, "{label}");
                        assert_eq!(snapshot.as_ref().unwrap().phone_bar.as_ref().map(|b| b.tiles.len()), phone_tiles_before);
                    }
                    (Source::PhoneTile, Dest::Canvas) => {
                        assert!(!hover_has_marker, "{label}: no marker over bare canvas");
                        assert_eq!(qm_tile_count(&session), qm_tiles_before, "{label}");
                        assert_eq!(snapshot.as_ref().unwrap().phone_bar.as_ref().map(|b| b.tiles.len()), phone_tiles_before);
                    }
                    (Source::ToolbarTile | Source::ToolSetTile | Source::BrushRow, Dest::QuickMenu) => {
                        assert!(hover_has_marker, "{label}: marker visible over quick menu");
                        assert_eq!(qm_tile_count(&session), qm_tiles_before + 1, "{label}");
                        assert_eq!(session.state().workspace.layout.bubbles.bubbles.len(), bubbles_before, "{label}");
                    }
                    (Source::ToolbarTile | Source::ToolSetTile | Source::BrushRow, Dest::Canvas) => {
                        assert!(!hover_has_marker, "{label}: no marker over bare canvas");
                        assert_eq!(qm_tile_count(&session), qm_tiles_before, "{label}");
                        assert_eq!(session.state().workspace.layout.bubbles.bubbles.len(), bubbles_before + 1, "{label}");
                    }
                    (Source::ColorWheel | Source::Bubble, Dest::QuickMenu) => {
                        assert!(hover_has_marker, "{label}: marker visible over quick menu");
                        assert_eq!(qm_tile_count(&session), qm_tiles_before + 1, "{label}");
                        assert_eq!(session.state().workspace.layout.bubbles.bubbles.len(), bubbles_before, "{label}");
                    }
                    (Source::ColorWheel | Source::Bubble, Dest::Canvas) => {
                        assert!(!hover_has_marker, "{label}: no marker over bare canvas");
                        assert_eq!(qm_tile_count(&session), qm_tiles_before, "{label}");
                        t += 500_000_000;
                        let _ = sync(&mut session, &mut host, &mut snapshot, vp, &mut seq, &mut t);
                        let after = snapshot.as_ref().unwrap().bubble_placements.iter()
                            .find(|p| p.id == tracked_bubble.unwrap()).unwrap().center;
                        let before = bubble_pos_before.unwrap();
                        assert!((after[0] - before[0]).hypot(after[1] - before[1]) > 10.0, "{label}: bubble moved from {before:?} to {after:?}");
                    }
                    (Source::FloatingGroup, Dest::QuickMenu) => {
                        assert!(hover_has_marker, "{label}: marker visible over quick menu");
                        assert_eq!(qm_tab_count(snapshot.as_ref().unwrap()), qm_tabs_before + 1, "{label}");
                    }
                    (Source::FloatingGroup, Dest::Canvas) => {
                        assert!(!hover_has_marker, "{label}: no marker over bare canvas");
                        assert_eq!(qm_tab_count(snapshot.as_ref().unwrap()), qm_tabs_before, "{label}");
                        let gid = floating_group.unwrap();
                        let after = session.state().workspace.layout.floating.iter()
                            .find(|f| matches!(&f.root, layer_ui::DockNode::Tabs { id, .. } if *id == gid))
                            .unwrap()
                            .position;
                        let before = float_pos_before.unwrap();
                        assert!((after[0] - before[0]).hypot(after[1] - before[1]) > 10.0, "{label}: floating group moved from {before:?} to {after:?}");
                    }
                    (Source::Column, Dest::QuickMenu | Dest::Canvas) => {
                        assert!(session.state().customization.quick_menu.is_none(), "{label}: pressing collapsed column closes quick menu");
                        assert!(!hover_has_marker, "{label}: column does not drop into quick menu");
                        assert_eq!(qm_tabs_before, qm_tab_count(snapshot.as_ref().unwrap()), "{label}");
                        assert_eq!(qm_tiles_before, qm_tile_count(&session), "{label}");
                    }
                    (Source::QuickMenuTile, Dest::QuickMenu) => {
                        assert!(hover_has_marker, "{label}: reorder marker visible inside quick menu");
                        assert_eq!(qm_tile_count(&session), qm_tiles_before, "{label}");
                        let qm_order_after: Vec<u32> = session.state().workspace.layout.panel(qm_panel).unwrap().tiles().iter().map(|t| t.id).collect();
                        assert_ne!(qm_order_after, qm_order_before, "{label}: quick menu tile reordered");
                        assert_eq!(session.state().workspace.layout.bubbles.bubbles.len(), bubbles_before, "{label}");
                    }
                    (Source::QuickMenuTile, Dest::Canvas) => {
                        assert!(!hover_has_marker, "{label}: no marker over bare canvas");
                        assert_eq!(qm_tile_count(&session), qm_tiles_before, "{label}");
                        assert_eq!(session.state().workspace.layout.bubbles.bubbles.len(), bubbles_before + 1, "{label}: menu tile tears bubble onto canvas");
                    }
                }
            }
        }
    }

    #[test]
    fn quick_menu_while_held_release_mid_color_and_slider_drag_keeps_values_and_releases_capture() {
        use layer_ui::{
            ContactPhase, Modifiers, Panel, PointerButton, PreferenceAction, QuickMenuAction,
            QuickMenuOpener, SettingsPage, STARTER_QUICK_MENU_ID,
            STARTER_QUICK_MENU_TOOLBAR_ID, ToolbarControl, UiAction, UiInput,
        };
        use crate::{
            SliderId,
            hit::{ComponentKey, DrawerId, PanelSlot},
            panels::PanelPart,
            tests::OutcomeActions,
        };

        let key = |k: &str, pressed: bool| UiInput::Key {
            key: k.into(),
            latin: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::default(),
            editing: false,
            divider: None,
        };
        let vp = [1280.0, 800.0];
        let mut session = make_session();
        session.set_viewport(vp, [1280, 800]).unwrap();
        session.set_quick_menu_canvas_pointer(Some([640.0, 400.0]));
        session.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::InsertControl {
                menu: STARTER_QUICK_MENU_ID,
                toolbar: STARTER_QUICK_MENU_TOOLBAR_ID,
                before: None,
                control: ToolbarControl::BrushSizeSlider,
            },
        }).unwrap();
        let y_opener = QuickMenuOpener::Key { chord: layer_ui::KeyChord::new("y", Modifiers::default()) };
        session.dispatch(UiAction::OpenSettings { page: SettingsPage::QuickMenus }).unwrap();
        session.dispatch(UiAction::Preferences { action: PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID } }).unwrap();
        session.dispatch(UiAction::Preferences { action: PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: Some(y_opener) } }).unwrap();
        session.dispatch(UiAction::Preferences { action: PreferenceAction::SetQuickMenuOpenerWhileHeld { menu: STARTER_QUICK_MENU_ID, while_held: true } }).unwrap();
        session.dispatch(UiAction::CloseSettings).unwrap();

        let mut host = WorkspaceHost::new();
        host.set_reduced_motion(true);
        let mut seq = 1u64;
        let mut t = 10_000_000u64;
        let mut snapshot = snap(&mut session, None, seq);
        let pump = |session: &mut UiSession<StubRenderer>, host: &mut WorkspaceHost, snapshot: &mut Arc<UiSnapshot>, seq: &mut u64, t: &mut u64| {
            *t += 16_000_000;
            *seq += 1;
            *snapshot = snap(session, Some(snapshot), *seq);
            let up_out = host.update_snapshot(snapshot.clone(), *t);
            for a in up_out.into_ui_actions() {
                let _ = session.dispatch(a);
            }
            let built = host.build_scene(vp, 1.0, Some(true), *t);
            for a in built.actions {
                let _ = session.dispatch(a);
            }
            if let Some((event, facts, viewport)) = built.chrome {
                let _ = session.input(UiInput::Chrome { event, facts, viewport });
            }
        };
        let apply = |session: &mut UiSession<StubRenderer>, out: crate::UiEventOutcome| {
            for a in out.into_ui_actions() {
                let _ = session.dispatch(a);
            }
        };

        session.input(key("y", true)).unwrap();
        session.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::SelectTab { menu: STARTER_QUICK_MENU_ID, panel: Panel::Color, top_left: None },
        }).unwrap();
        pump(&mut session, &mut host, &mut snapshot, &mut seq, &mut t);
        let wheel = host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
            if !matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), Panel::Color)) {
                return None;
            }
            match host.latest_layout().parts.panel(*hit)?.1 {
                PanelPart::ColorWheelStage { wheel, .. } => Some(wheel.translate(r.x, r.y)),
                _ => None,
            }
        }).expect("color wheel in quick menu");
        let start_color = session.state().colors.foreground;
        let wheel_down = [wheel.x + wheel.width * 0.5, wheel.y + wheel.height * 0.5];
        let wheel_drag = [wheel.x + wheel.width * 0.72, wheel.y + wheel.height * 0.35];
        t += 16_000_000;
        let out = host.pointer_event(ContactPhase::Down, PointerButton::Primary, wheel_down, vp, t);
        apply(&mut session, out);
        pump(&mut session, &mut host, &mut snapshot, &mut seq, &mut t);
        t += 16_000_000;
        let out = host.pointer_event(ContactPhase::Move, PointerButton::Primary, wheel_drag, vp, t);
        apply(&mut session, out);
        pump(&mut session, &mut host, &mut snapshot, &mut seq, &mut t);
        let dragged_color = session.state().colors.foreground;
        assert_ne!(dragged_color, start_color);
        assert!(host.has_pointer_capture());

        session.input(key("y", false)).unwrap();
        assert!(session.state().customization.quick_menu.is_none());
        pump(&mut session, &mut host, &mut snapshot, &mut seq, &mut t);
        assert!(!host.has_pointer_capture(), "color drag capture cleared when held quick menu closes");
        assert_eq!(session.state().colors.foreground, dragged_color, "color keeps its last dragged value");
        t += 16_000_000;
        let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, wheel_drag, vp, t);

        session.input(key("y", true)).unwrap();
        session.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::SelectTab { menu: STARTER_QUICK_MENU_ID, panel: Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID), top_left: None },
        }).unwrap();
        pump(&mut session, &mut host, &mut snapshot, &mut seq, &mut t);
        let slider_rect = host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
            (matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), Panel::QuickMenuToolbar(_)))
                && matches!(host.latest_layout().parts.panel(*hit)?.1, PanelPart::Slider { id: SliderId::ToolbarSize(_), .. }))
            .then_some(*r)
        }).expect("brush size slider in quick menu");
        let start_size = session.state().brush.diameter;
        let s_down = [slider_rect.x + slider_rect.width * 0.5, slider_rect.y + slider_rect.height * 0.5];
        let s_drag = [slider_rect.x + slider_rect.width * 0.5, slider_rect.y + slider_rect.height * 0.15];
        t += 16_000_000;
        let out = host.pointer_event(ContactPhase::Down, PointerButton::Primary, s_down, vp, t);
        apply(&mut session, out);
        pump(&mut session, &mut host, &mut snapshot, &mut seq, &mut t);
        t += 16_000_000;
        let out = host.pointer_event(ContactPhase::Move, PointerButton::Primary, s_drag, vp, t);
        apply(&mut session, out);
        pump(&mut session, &mut host, &mut snapshot, &mut seq, &mut t);
        let dragged_size = session.state().brush.diameter;
        assert!((dragged_size - start_size).abs() > 1.0);
        assert!(host.has_pointer_capture());

        session.input(key("y", false)).unwrap();
        assert!(session.state().customization.quick_menu.is_none());
        pump(&mut session, &mut host, &mut snapshot, &mut seq, &mut t);
        assert!(!host.has_pointer_capture(), "slider drag capture cleared when held quick menu closes");
        assert!((session.state().brush.diameter - dragged_size).abs() < 0.01, "slider keeps its last dragged value");
        t += 16_000_000;
        let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, s_drag, vp, t);
    }

}
