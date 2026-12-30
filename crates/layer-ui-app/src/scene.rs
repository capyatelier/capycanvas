use std::sync::Arc;
use std::time::Duration;

use accesskit::ActionRequest;
use ctk::a11y::TreeBuilder;
use ctk::{
    AnimProp, Component, ComponentInput, Components, LocalHit, PodDamageTracker,
    PointerPhase, RoutedHit, SceneAssembly, Transition, Update, hash_key,
};
use ctk_scene::{EffectId, Rect};
use layer_ui::{Panel, ResolvedLayout, UiSnapshot};
use layer_ui_kit::{CAPY_METRICS, CapyTheme};
use layer_ui_kit::components::dock::DockTabSnapshot;

use crate::a11y;
use crate::bubbles::{self, BubbleComponent, BubblesController};
use crate::drawers::{
    all_drawers, settle_drawer_transitions, sync_drawer_transitions,
};
use crate::header::{self, HeaderComponent, resolve_header_geometry_with_order};
use crate::hit::{ComponentKey, DrawerId, PanelSlot};
use crate::host::{BuildFrameCtx, BuiltScene, CapyCtx, CapyEventCtx, HostState, MeasuredSurface, ZEN_FADE_DURATION_NS};
use layer_ui_kit::components::header::ids::FloatingPanelId;
use crate::inventory::WorkspaceInventory;
use crate::overlays::{
    build_canvas_overlay, build_popups_overlay, canvas_overlay_visible,
    close_menu_in, handle_canvas_pointer, handle_popups_key, handle_popups_pointer,
    is_active_menu_valid, is_active_menu_valid_in, popups_overlay_visible,
};
use crate::panel_ctx::PanelRenderOutput;
use crate::panels::{AppIntent, PanelEvent, PanelPart};
use crate::workspace::{self, MountedDockSurface, WorkspaceController};

pub(crate) enum CapyComponent {
    TransitionBackdrop,
    Header(Box<HeaderComponent>),
    Phone(Box<crate::phone::PhoneComponent>),
    PhoneSliders(Box<crate::phone::PhoneSlidersComponent>),
    PhoneMenuShell(crate::phone::PhoneMenuShellComponent),
    PhoneMenuFocus,
    PhoneMenu(Box<crate::phone::PhoneMenuComponent>),
    PhoneScrim,
    Bridges, CollapsedColumn(u32, Vec<ctk_scene::Rect>), Group(u32, MountedDockSurface),
    Workspace, DropHint, Drawer(DrawerId, MountedDockSurface), Bubble(BubbleComponent), Canvas, BrushSettings, Calibration, Reading, Popups,
    Panel(PanelSlot, Panel), Gallery(Box<crate::gallery::GalleryScreenComponent>), TransitionHero, Launch, WindowOutline,
}

impl CapyComponent {
    pub(crate) fn has_active_slide(&self) -> bool {
        match self {
            Self::Group(_, surface) | Self::Drawer(_, surface) => surface.tabs.is_active(),
            Self::Header(h) => h.has_active_slide(),
            Self::Phone(p) => p.has_active_slide(),
            _ => false,
        }
    }
    pub(crate) fn from_key(key: &ComponentKey) -> Self {
        use ComponentKey as K;
        match *key {
            K::TransitionBackdrop => Self::TransitionBackdrop,
            K::Header => Self::Header(Box::default()),
            K::Phone => Self::Phone(Box::default()),
            K::PhoneSliders => Self::PhoneSliders(Box::default()),
            K::PhoneScrim => Self::PhoneScrim,
            K::PhoneMenuShell => Self::PhoneMenuShell(crate::phone::PhoneMenuShellComponent),
            K::PhoneMenuFocus => Self::PhoneMenuFocus,
            K::PhoneMenu => Self::PhoneMenu(Box::default()),
            K::Bridges => Self::Bridges,
            K::CollapsedColumn(id) => Self::CollapsedColumn(id, Vec::new()),
            K::Group(id) => Self::Group(id, MountedDockSurface::default()),
            K::Workspace => Self::Workspace, K::DropHint => Self::DropHint,
            K::Drawer(id) => Self::Drawer(id, MountedDockSurface::default()), K::Bubble(id) => Self::Bubble(BubbleComponent::new(id)),
            K::Canvas => Self::Canvas, K::BrushSettings => Self::BrushSettings, K::Calibration => Self::Calibration, K::Reading => Self::Reading, K::Popups => Self::Popups,
            K::Panel(slot, panel) => Self::Panel(slot, panel),
            K::Gallery => Self::Gallery(Box::default()),
            K::TransitionHero => Self::TransitionHero,
            K::Launch => Self::Launch,
            K::WindowOutline => Self::WindowOutline,
        }
    }
}

pub(crate) type BuildInputs<'a, 'frame> = ctk::BuildInputs<'a, 'frame, CapyComponent>;

fn with_chrome_effect(
    inputs: &mut BuildInputs<'_, '_>,
    out: &mut crate::retained::CapyPaintCtx<'_>,
    f: impl FnOnce(&mut BuildInputs<'_, '_>, &mut crate::retained::CapyPaintCtx<'_>),
) {
    let (effect, moving) = inputs.read(|ctx| (ctx.frame().canvas_chrome_effect, ctx.frame().canvas_chrome_moving));
    out.with_surface_motion(moving, |out| {
        if effect == EffectId::ROOT {
            f(inputs, out);
        } else {
            out.with_effect(effect, |out| f(inputs, out));
        }
    });
}

pub(crate) fn hit_always_allows_finger(snap: &UiSnapshot, parts: &crate::targets::ScenePartTables, hit: LocalHit) -> bool {
    let zen = snap.layout.workspace.zen_mode;
    parts.header(hit).is_some_and(|p| matches!(p,
        header::HeaderPart::Item { item: layer_ui::HeaderItem::Settings | layer_ui::HeaderItem::Menu, .. }
            | header::HeaderPart::MenuButton(layer_ui::ApplicationMenu::Primary | layer_ui::ApplicationMenu::Edit)
            | header::HeaderPart::Overflow { .. })
        || (zen && matches!(p, header::HeaderPart::ZenButton | header::HeaderPart::Item { item: layer_ui::HeaderItem::Capy, .. })))
        || parts.gallery(hit).is_some_and(|p| matches!(p,
            layer_ui_kit::components::gallery::GalleryPart::Capy | layer_ui_kit::components::gallery::GalleryPart::More))
        || parts.phone(hit).is_some_and(|p| crate::phone::part_reaches_preferences(snap, p))
        || parts.phone_menu(hit).is_some_and(|p| crate::phone::menu_part_reaches_preferences(snap, &snap.layout.phone.menu_navigation.current(), p))
}

impl Component for CapyComponent {
    type Key = ComponentKey;
    type BuildCtx<'a> = CapyCtx<'a>;
    type EventCtx<'a> = CapyEventCtx<'a>;
    type Target = LocalHit;
    type Msg = AppIntent;

    fn directional_claim(ctx: &CapyEventCtx<'_>, leaf: &RoutedHit<LocalHit, ComponentKey>, rect: Rect, ev: &ctk::PointerEvent) -> Option<ctk::DirectionalClaim<Self>> {
        workspace::WorkspaceController::directional_claim(ctx, leaf, rect, ev)
            .or_else(|| crate::overlays::dialog_swipe_claim(ctx, leaf, rect, ev))
            .or_else(|| crate::phone::phone_pager_claim(ctx, leaf, rect, ev))
            .or_else(|| crate::phone::phone_menu_swipe_claim(ctx, leaf, rect, ev))
    }
    fn holds_for_context(ctx: &CapyEventCtx<'_>, hit: &LocalHit) -> bool {
        let layout = ctx.layout();
        layout.parts.opens_workspace_options(*hit)
            || layout.snapshot.as_deref().zip(layout.parts.form_part(*hit)).is_some_and(|(snap, part)| crate::dialogs::OpenDialog::of(snap).is_some_and(|dialog| dialog.context_menu(part).is_some()))
            || layout.snapshot.as_deref().zip(layout.parts.form_part(*hit)).is_some_and(|(snap, part)| crate::brush_settings::holds_row_menu(snap, part))
            || layout.snapshot.as_deref().and_then(|snap| layout.parts.context_target(*hit, snap)).is_some_and(|(_, hold)| hold)
            || layout.snapshot.as_deref().is_some_and(|snap| layout.parts.with_panel(*hit, |panel, part| crate::panels::tool_set::holds_choice_menu(panel, snap, part)) == Some(true))
            || layout.parts.with_panel(*hit, |_, part| part.split_menu().is_some()) == Some(true)
            || layout.parts.gallery(*hit).is_some_and(|part| crate::gallery::holds_for_context(layout.snapshot.as_deref().map(|snap| &*snap.gallery), part))
    }
    fn holds_for_tooltip(ctx: &CapyEventCtx<'_>, hit: &LocalHit) -> bool {
        let layout = ctx.layout();
        let header_editing = ctx.state().snapshot.as_ref().is_some_and(|s| s.customization.header_editing);
        !(header_editing && layout.parts.header(*hit).is_some()) && layout.parts.holds_tooltip(*hit)
    }
    fn additional_contact_reach(ctx: &CapyEventCtx<'_>, hit: &LocalHit, _rect: Rect) -> Option<Rect> {
        bubbles::additional_contact_reach(ctx.layout(), *hit)
    }
    fn holds_from_mouse(ctx: &CapyEventCtx<'_>, hit: &LocalHit) -> bool {
        let layout = ctx.layout();
        layout.parts.with_panel(*hit, |_, part| matches!(part, crate::panels::PanelPart::LayerRow { .. })) == Some(true)
            || layout.snapshot.as_deref().zip(layout.parts.gallery(*hit)).is_some_and(|(snap, part)| crate::gallery::holds_from_mouse(&snap.gallery, part))
    }
    fn container_handle(ctx: &CapyEventCtx<'_>, hit: &LocalHit) -> Option<ctk::ContainerHandle> {
        use workspace::WorkspacePart as W;
        Some(match ctx.layout().parts.workspace(*hit)? {
            W::GroupGrip { .. } | W::CollapsedColumnGrip { .. } => ctk::ContainerHandle::Grip,
            W::TabStripDrag { .. } => ctk::ContainerHandle::Title,
            W::PanelTab { .. } | W::QuickMenuTab { .. } | W::CollapsedColumnIcon { .. } => ctk::ContainerHandle::Tab,
            _ => return None,
        })
    }
    fn scroll_area(ctx: &CapyEventCtx<'_>, hit: &LocalHit) -> Option<ctk::ScrollBinding> {
        let layout = ctx.layout();
        if layout.parts.gallery(*hit).is_some_and(|part| crate::gallery::lifts_on_drag(layout.snapshot.as_deref().map(|snap| &*snap.gallery), part)) {
            return None;
        }
        layout.scroll_bindings.get(&layout.parts.scroll_key(*hit)?).copied()
    }
    fn scroll_parent(ctx: &CapyEventCtx<'_>, hit: &LocalHit) -> Option<ctk::ScrollParentDecl> {
        crate::phone::sheet_scroll_parent(ctx, hit)
    }
    fn admits_scroll_parent(
        ctx: &CapyEventCtx<'_>,
        parent: &RoutedHit<LocalHit, ComponentKey>,
        leaf: &RoutedHit<LocalHit, ComponentKey>,
        leaf_rect: Rect,
        leaf_offers: ctk::LeafOffers,
        ev: &ctk::PointerEvent,
        decl: ctk::ScrollParentDecl,
    ) -> bool {
        crate::phone::admits_sheet_scroll_parent(ctx, parent, leaf, leaf_rect, leaf_offers, ev, decl)
    }
    fn with_scroll_parent<R>(
        &mut self,
        ctx: &mut CapyEventCtx<'_>,
        hit: &LocalHit,
        f: impl FnOnce(&mut dyn ctk::ScrollParent<AppIntent>) -> R,
    ) -> Option<R> {
        crate::phone::with_sheet_scroll_parent(ctx, hit, f)
    }
    fn takes_wheel(ctx: &CapyEventCtx<'_>, hit: &LocalHit) -> bool {
        use crate::panels::PanelPart as P;
        let parts = &ctx.layout().parts;
        workspace::takes_wheel(parts.workspace(*hit))
            || parts.with_panel(*hit, |_, part| matches!(part, P::NumericReadout { .. })) == Some(true)
            || parts.form_part(*hit).is_some_and(|part| {
                matches!(part.item, crate::dialogs::DialogItem::Brush(_))
                    && part.target == layer_ui_kit::components::form::FormTarget::Readout
            })
    }
    fn scroll_view<'a, 'b>(&'a mut self, ctx: &'a mut CapyEventCtx<'b>, hit: &LocalHit) -> Option<&'a mut ctk::ScrollView> {
        let key = ctx.layout().parts.scroll_key(*hit)?;
        ctx.state_mut().scroll_view_mut(key)
    }
    fn takes_secondary_press(ctx: &CapyEventCtx<'_>, hit: &LocalHit) -> bool {
        ctx.layout().parts.with_overlay(*hit, |_| ()).is_some()
            && ctx.snapshot()
                .and_then(|s| s.preferences.as_ref().as_ref())
                .and_then(|p| p.capture.as_ref())
                .is_some_and(layer_ui::ShortcutCapture::accepts_secondary_click)
    }
    fn drag_claims(ctx: &CapyEventCtx<'_>, hit: &LocalHit) -> ctk::GestureOffers {
        use ctk::GestureOffers as G;
        use layer_ui_kit::drag_roles as R;
        let layout = ctx.layout();
        if let Some(part) = layout.parts.header(*hit) {
            let editing = ctx.state().snapshot.as_ref().is_some_and(|s| s.customization.header_editing);
            return match part {
                header::HeaderPart::DrawingTab { .. } | header::HeaderPart::DrawingTabCompact { .. } => R::caption_axes(true),
                header::HeaderPart::Item { item, .. } if !editing => {
                    let documents = ctx.state().snapshot.as_ref().map_or(0, |s| s.document.tabs.len());
                    match item.title_bar_role(documents) {
                        layer_ui::TitleBarRole::Tabs => R::caption_axes(true),
                        layer_ui::TitleBarRole::Tear => R::caption_axes(false),
                        layer_ui::TitleBarRole::Control | layer_ui::TitleBarRole::TitleBar => G::NONE,
                    }
                }
                header::HeaderPart::Item { .. } | header::HeaderPart::EditorChip(_) if editing => R::caption_axes(false),
                _ => G::NONE,
            };
        }
        if layout.parts.with_panel(*hit, |_, _| ()).is_some() { R::caption_axes(false) } else { G::NONE }
    }
    fn gesture_offers(ctx: &CapyEventCtx<'_>, hit: &LocalHit, ev: &ctk::PointerEvent, rect: Rect) -> ctk::LeafOffers {
        use ctk::{GestureOffers as G, LeafOffers as L, TapBinding as T};
        use crate::panels::PanelPart as P;
        use layer_ui_kit::components::form::FormTarget;
        use layer_ui_kit::drag_roles as R;
        use workspace::WorkspacePart as W;
        if matches!(ev.source, ctk::PointerSource::Mouse { button } if button != ctk::MouseButton::Primary) { return L::NONE; }
        let layout = ctx.layout();
        if !ctx.state().layout.parts.contains(*hit) { return L::NONE; }
        let mut offers = (|| -> L {
            if layout.resolved.as_ref().is_some_and(|r| r.phone.is_some()) && crate::phone::is_sheet_grip(&layout.parts, *hit) { return R::phone_sheet_grip().into(); }
            if layout.parts.bubble(*hit).is_some() { return bubbles::gesture_offers(layout, *hit, ev.source, ev.pos); }
            if let Some(part) = layout.parts.phone(*hit) {
                let Some(phone) = layout.resolved.as_ref().and_then(|r| r.phone.as_ref()) else { return L::NONE };
                return crate::phone::gesture_offers(ctx, part, ev, phone);
            }
            if let Some(part) = layout.parts.gallery(*hit) {
                let rename_open = ctx.state().gallery_rename.is_open();
                let rename_focused = ctx.state().gallery_rename.focused_by(ctx.focused());
                return crate::gallery::gesture_offers(layout.snapshot.as_deref().map(|snap| &*snap.gallery), part, ev.source, rename_open, rename_focused);
            }
            if let Some(part) = layout.parts.phone_menu(*hit) {
                use layer_ui_kit::components::header::phone_menu::PhoneMenuPart as M;
                return match part {
                    M::Page | M::Body => G::NONE.into(),
                    _ => G::TAP_YIELDING_DRAGS.into(),
                };
            }
            if let Some(part) = layout.parts.form_part(*hit) {
                if let Some(offers) = crate::brush_library::gesture_offers(ctx, part, ev, rect) { return offers; }
                let form_node = crate::overlays::OverlayPart::Form(part).node();
                if matches!(part.target, FormTarget::Field | FormTarget::Readout)
                    && let Some(node) = form_node
                    && ctx.focused() == Some(node)
                    && ctx.state().has_active_form_editor(node)
                {
                    return L { gestures: R::text_selection(ev.source), tap: Some(T::TEXT) };
                }
                if part.target == FormTarget::Field && ctx.state().form_is_scrub(&part.item) {
                    return R::readout(ev.source, false).into();
                }
                if part.target == FormTarget::Field {
                    return L { gestures: Some(G::TAP_YIELDING_DRAGS), tap: Some(T::TEXT) };
                }
                if part.target == FormTarget::Label
                    && let crate::dialogs::DialogItem::Brush(brush_item) = part.item
                    && let Some(preset) = crate::brush_settings::resettable_label_preset(ctx.snapshot(), brush_item)
                {
                    return L {
                        gestures: Some(G::TAP_YIELDING_DRAGS),
                        tap: Some(T::CONTROL.keyed(ctk::hash_key(("brush-label", preset, brush_item)))),
                    };
                }
                if part.target == FormTarget::Surface && part.item == crate::dialogs::DialogItem::ColorWheel {
                    let active = layout.snapshot.as_deref()
                        .and_then(crate::dialogs::OpenDialog::of)
                        .is_some_and(|dialog| dialog.owns_surface_point(part.item, rect, ev.pos));
                    return L { gestures: Some(if active { G::direct_surface() } else { G::NONE }), tap: None };
                }
            }
            if let Some(offers) = layout.parts.with_overlay(*hit, |part| match part {
                crate::overlays::OverlayPart::CommandSearchInput => L {
                    gestures: part.gesture_offers(ev.source),
                    tap: Some(T::TEXT),
                },
                crate::overlays::OverlayPart::Form(layer_ui_kit::components::form::FormPart {
                    item: crate::dialogs::DialogItem::Brush(crate::brush_settings::BrushItem::Curve(pen)),
                    target: FormTarget::Surface,
                }) => L {
                    gestures: part.gesture_offers(ev.source),
                    tap: crate::brush_settings::curve_epoch(ctx.snapshot(), *pen).map(|(preset, epoch)| {
                        T::CONTROL
                            .within(layer_ui::CURVE_PICK_RADIUS_FINGER, layer_ui::CURVE_PICK_RADIUS_PRECISE)
                            .keyed(ctk::hash_key(("brush-curve", *pen, preset, epoch)))
                    }),
                },
                crate::overlays::OverlayPart::Form(layer_ui_kit::components::form::FormPart {
                    item: crate::dialogs::DialogItem::Calibration(crate::calibration::CalibrationItem::Curve),
                    target: FormTarget::Surface,
                }) => L {
                    gestures: part.gesture_offers(ev.source),
                    tap: crate::calibration::curve_epoch(ctx.snapshot()).map(|(tilt, id, epoch)| {
                        T::CONTROL
                            .within(layer_ui::CURVE_PICK_RADIUS_FINGER, layer_ui::CURVE_PICK_RADIUS_PRECISE)
                            .keyed(ctk::hash_key(("cal-curve", tilt, id, epoch)))
                    }),
                },
                _ => part.gesture_offers(ev.source).into(),
            }) {
                return offers;
            }
            if let Some(part) = layout.parts.header(*hit) {
                let editing = ctx.state().snapshot.as_ref().is_some_and(|s| s.customization.header_editing);
                return match part {
                    header::HeaderPart::DragRegion { .. } => L::tap(T::TITLE),
                    header::HeaderPart::Item { id, .. } if !editing => {
                        let has_dc = ctx.snapshot().is_some_and(|s| s.header_items.iter().any(|item| item.id == id && item.double_click.is_some()));
                        if has_dc { L::tap(T::CONTROL) } else { L::NONE }
                    }
                    header::HeaderPart::Item { .. } | header::HeaderPart::EditorChip(_) if editing => ctk::Pickup::Immediate.offers().into(),
                    _ => L::NONE,
                };
            }
            if let Some(part) = layout.parts.workspace(*hit) {
                let ws_id = ctx.snapshot().and_then(|s| s.layout.workspace_id.as_deref());
                return match part {
                    W::GroupGrip { group, .. } | W::TabStripDrag { group } => L::tap(T::CONTROL.keyed(ctk::hash_key(("ws-group", ws_id, group)))),
                    W::CollapsedColumnGrip { column, .. } => L::tap(T::CONTROL.keyed(ctk::hash_key(("ws-col", ws_id, column)))),
                    W::CollapsedColumnIcon { .. } => (G::TAP | G::HOLD_DRAG).into(),
                    W::CollapsedColumnBody { column, .. } => L {
                        gestures: ctk::allows_long_press(ev.source).then_some(G::TAP),
                        tap: Some(T::CONTROL.keyed(ctk::hash_key(("ws-col", ws_id, column)))),
                    },
                    W::GroupBody { .. } | W::DrawerBody { id: DrawerId::Column { .. }, .. } => G::NONE.into(),
                    W::ZoomField(_) => R::plot_x(ev.source).into(),
                    W::PhoneSheetFilterAction { .. } => G::TAP_YIELDING_DRAGS.into(),
                    _ => L::NONE,
                };
            }
            layout.parts.with_panel(*hit, |panel, part| {
                let in_settings_bar = ctx.state().panels.slot_for(hit.mount) == Some(PanelSlot::SettingsBar);
                let trial_serial = in_settings_bar.then(|| {
                    ctx.snapshot()
                        .and_then(|s| s.bar_view(layer_ui::CanvasBarSlot::Settings))
                        .and_then(|b| b.items.iter().find_map(|item| match &item.option {
                            layer_ui::ToolOption::Property { trial_serial, .. } => *trial_serial,
                            _ => None,
                        }))
                }).flatten();
                let bar_tap = || match trial_serial {
                    Some(serial) => T::CONTROL.keyed(ctk::hash_key(("trial-bar", *hit, serial))),
                    None => T::CONTROL,
                };
                let bar_reset = layout.parts.bar_reset(*hit);
                let tap_owner = ctx.snapshot().and_then(|s| if ctx.state().panels.slot_for(hit.mount).is_some_and(PanelSlot::is_settings_bar) {
                    s.controls.settings_bar_tap_owner
                } else {
                    s.controls.toolbar_tap_owner
                });
                let bar_track_tap = |r: layer_ui::SettingResetBinding| T::CONTROL.within(layer_ui::SettingResetBinding::TRACK_FINGER_DIST, ctk::DEFAULT_DOUBLE_CLICK_DIST).keyed(ctk::hash_key(("bar-reset", hit.mount, tap_owner, r.entry_id)));
                let bar_label_tap = |r: layer_ui::SettingResetBinding| T::CONTROL.keyed(ctk::hash_key(("bar-reset", hit.mount, tap_owner, r.entry_id)));
                let bar_action_tap = |r: layer_ui::SettingResetBinding| T::CONTROL.keyed(ctk::hash_key(("bar-reset", hit.mount, tap_owner, r.entry_id, part.key().token())));
                let (mut gestures, tap) = match part {
                    P::BarSettingReset { .. } => (R::button_in_scroll(ev.source), bar_reset.map(bar_label_tap)),
                    P::NumericLabel { .. } => (Some(G::TAP), Some(bar_tap())),
                    P::ScrollArea { .. } => (Some(G::NONE), None),
                    P::Slider { vertical, surface: crate::panels::SliderSurface::Track | crate::panels::SliderSurface::Bar, .. } => (
                        if in_settings_bar { R::bar_slider(ev.source) } else { R::slider(ev.source, *vertical) },
                        bar_reset.map(bar_track_tap),
                    ),
                    P::NumericRange { vertical, .. } => (
                        if in_settings_bar { R::bar_slider(ev.source) } else { R::slider(ev.source, *vertical) },
                        bar_reset.map(bar_track_tap),
                    ),
                    P::Slider { id, vertical, surface: crate::panels::SliderSurface::Scrub, .. } => {
                        let tap = match id {
                            crate::SliderId::ToolbarSize(_) => Some(layer_ui::ToolbarNumericBinding::BrushSize),
                            crate::SliderId::ToolbarStrength(_) => Some(layer_ui::ToolbarNumericBinding::BrushStrength),
                            _ => None,
                        }
                        .and_then(|binding| {
                            let snap = ctx.snapshot()?;
                            let bound = snap.controls.resolve_toolbar_slider(binding)?;
                            crate::panels::brush_rail_tap(snap, bound, ("toolbar-slider", hit.mount, id), *vertical, ev.display_density)
                        });
                        (R::scrub_slider(ev.source, *vertical), tap)
                    }
                    P::NumericReadout { id, bar_track, .. } => {
                        let readout_tap = || T::CONTROL.keyed(ctk::hash_key(("bar-readout", hit.mount, id, trial_serial)));
                        if ctx.state().panels.is_editing_part(hit.mount, part, ctx.focused()) {
                            (R::text_selection(ev.source), Some(T::TEXT))
                        } else if in_settings_bar && bar_track.is_some() {
                            (R::bar_slider(ev.source), Some(readout_tap()))
                        } else {
                            (R::readout(ev.source, bar_track.is_some()), bar_track.is_some().then(readout_tap))
                        }
                    }
                    P::LayerRenameInput { .. } => (
                        if ctx.state().panels.is_editing_part(hit.mount, part, ctx.focused()) { R::text_selection(ev.source) } else { Some(G::TAP_YIELDING_DRAGS) },
                        Some(T::TEXT),
                    ),
                    P::Local { .. } if ctx.state().panels.is_open_text_part(hit.mount, part) => (
                        if ctx.state().panels.is_editing_part(hit.mount, part, ctx.focused()) { R::text_selection(ev.source) } else { Some(G::TAP_YIELDING_DRAGS) },
                        Some(T::TEXT),
                    ),
                    P::GradientBar { .. } => (R::plot_x(ev.source), None),
                    P::LevelsPlot { .. } => (R::plot_x(ev.source), bar_reset.map(bar_track_tap)),
                    P::CurvePlot { .. } | P::NumericDial { .. } | P::NavigatorOverview => (
                        Some(G::direct_surface()),
                        match part {
                            P::CurvePlot { layer_id, key, epoch, .. } => Some(T::CONTROL
                                .within(layer_ui::CURVE_PICK_RADIUS_FINGER, layer_ui::CURVE_PICK_RADIUS_PRECISE)
                                .keyed(ctk::hash_key(("curve", hit.mount, *layer_id, key.as_str(), *epoch, trial_serial)))),
                            P::NumericDial { .. } => Some(bar_tap()),
                            _ => None,
                        },
                    ),
                    P::ProofDial { size, document_epoch } => {
                        let dp = layer_ui::proof_panel::sdr_dial_hit(*size, [ev.pos[0] - rect.x, ev.pos[1] - rect.y]);
                        (
                            Some(if dp.is_some() { G::direct_surface() } else { G::NONE }),
                            dp.filter(|&d| d != 3).map(|d| T::CONTROL.keyed(ctk::hash_key(("proof-dial", hit.mount, *document_epoch, d)))),
                        )
                    }
                    P::LayerRow { geometry, id, .. } => {
                        let row = geometry.at_hit(rect);
                        let rename = row.title.contains(ev.pos)
                            && ctx.snapshot().is_some_and(|s| s.document.layers.iter().any(|l| l.id == *id && l.can_rename));
                        if row.grip.is_some_and(|r| r.contains(ev.pos)) { (Some(R::grab_handle(ev.source)), None) }
                        else { (G::list_row(ev.source, true), rename.then_some(T::CONTROL)) }
                    }
                    P::LayerSwipeAction { .. } => (G::swipe_action(ev.source), None),
                    P::ColorWheelStage { wheel, stage_size, shape, hdr_range, hdr_sensitive, context } => {
                        let owns = context.is_some() && layer_ui::ColorStageContact::owns_point(
                            wheel.to_array(), *stage_size, hdr_range.is_some(), [ev.pos[0] - rect.x, ev.pos[1] - rect.y],
                        );
                        let hdr = context.and_then(|c| {
                            layer_ui::ColorStageContact::hit([rect.x, rect.y], *stage_size, wheel.to_array(), *shape, *hdr_range, *hdr_sensitive, ev.pos)
                                .filter(|d| d.kind() == layer_ui::ColorContactKind::Intensity)
                                .map(|_| T::CONTROL.keyed(ctk::hash_key(("color-hdr", hit.mount, c))))
                        });
                        (Some(if owns { G::direct_surface() | G::MULTI_TAP } else { G::NONE }), hdr)
                    }
                    P::PaletteSwatch { .. } => (Some(G::TAP | G::HOLD | R::sheet_grip()), None),
                    P::PaletteChoice(_) => (G::context_hold(ev.source), None),
                    p if panel == Panel::Color && crate::panels::color::ColorPanel::editable_slot(p).is_some() => {
                        let slot = crate::panels::color::ColorPanel::editable_slot(p).unwrap();
                        let tap = ctx.snapshot().and_then(|s| s.color_menu_context)
                            .map(|live| T::CONTROL.keyed(ctk::hash_key(("color-slot", hit.mount, live.edit.for_slot(slot)))));
                        (G::context_hold(ev.source), tap)
                    }
                    P::PhoneSheetFilterAction { .. } => (Some(G::TAP_YIELDING_DRAGS), None),
                    P::Local { key } if *key == crate::panels::tool_settings::SETTINGS_BAR_SURFACE_KEY
                        && layout.resolved.as_ref().is_some_and(|r| r.phone.is_none()) => (Some(ctk::Pickup::Immediate.offers()), None),
                    P::LocalButton { key } if *key == crate::panels::tool_settings::SETTINGS_BAR_MORE_KEY
                        && layout.resolved.as_ref().is_some_and(|r| r.phone.is_none()) => (Some(ctk::Pickup::Immediate.offers()), None),
                    P::ToolbarTile { tile_id, control } if control.slider().is_none() => {
                        let has_dc = ctx.snapshot()
                            .and_then(|s| s.toolbar_tile(panel, *tile_id, *control))
                            .is_some_and(|v| v.double_click.is_some());
                        let plain_pull = layer_ui::BubbleSource::tears_without_hold(*control)
                            || (!matches!(panel, Panel::QuickMenuToolbar(_))
                                && ctx.snapshot().is_some_and(|s| s.customization.quick_menu.is_some()));
                        (
                            Some(ctk::Pickup::Hold.offers() | if plain_pull { R::pull_out() } else { G::NONE }),
                            has_dc.then_some(T::CONTROL),
                        )
                    }
                    P::ToolChoice { .. } => (Some(R::pull_out()), None),
                    P::BarReorderGrip { .. } => (Some(R::grab_handle(ev.source)), None),
                    P::Action { action, .. } if matches!(action.unscoped(), layer_ui::UiAction::Layer { action: layer_ui::LayerAction::Visibility { id: 1.., .. } }) => (R::sweep_toggle(ev.source), None),
                    p if p.is_button() || matches!(p, P::Menu { .. }) => (R::button_in_scroll(ev.source), bar_reset.map(bar_action_tap)),
                    _ => return L::NONE,
                };
                if panel == Panel::Layers && matches!(part, P::LayerRow { .. } | P::ScrollArea { .. })
                    && let Some(single) = gestures
                {
                    gestures = Some(single | G::MULTI_TAP | G::MULTI_HOLD | G::TRANSFORM | G::QUICK_PINCH);
                }
                L { gestures, tap }
            }).unwrap_or(L::NONE)
        })();
        if let Some(id) = workspace::eligible_edge_reset(ctx.state(), layout, *hit, rect, ev) {
            let ws_id = layout.snapshot.as_ref().and_then(|s| s.layout.workspace_id.as_deref());
            offers.tap = Some(T::CONTROL.keyed(workspace::edge_reset_tap_key(ws_id, id)));
        }
        offers
    }
    fn touch_risk(ctx: &CapyEventCtx<'_>, hit: Option<&LocalHit>) -> ctk::TouchRisk {
        let Some(snap) = ctx.snapshot() else { return ctk::TouchRisk::Standard };
        let allow = crate::dialogs::OpenDialog::is_preferences_owned(snap)
            || hit.is_some_and(|hit| hit_always_allows_finger(snap, &ctx.layout().parts, *hit));
        if allow { ctk::TouchRisk::AlwaysAllowFinger } else { ctk::TouchRisk::Standard }
    }
    fn target_mount(target: &LocalHit) -> Option<ctk::MountId> { Some(target.mount) }
    fn key(&self) -> ComponentKey {
        use ComponentKey as K;
        match self {
            Self::TransitionBackdrop => K::TransitionBackdrop,
            Self::Header(_) => K::Header,
            Self::Phone(_) => K::Phone,
            Self::PhoneSliders(_) => K::PhoneSliders,
            Self::PhoneScrim => K::PhoneScrim,
            Self::PhoneMenuShell(_) => K::PhoneMenuShell,
            Self::PhoneMenuFocus => K::PhoneMenuFocus,
            Self::PhoneMenu(_) => K::PhoneMenu,
            Self::Bridges => K::Bridges,
            Self::CollapsedColumn(id, _) => K::CollapsedColumn(*id), Self::Group(id, _) => K::Group(*id),
            Self::Workspace => K::Workspace, Self::DropHint => K::DropHint,
            Self::Drawer(id, _) => K::Drawer(*id), Self::Bubble(b) => K::Bubble(b.id),
            Self::Canvas => K::Canvas, Self::BrushSettings => K::BrushSettings, Self::Calibration => K::Calibration, Self::Reading => K::Reading, Self::Popups => K::Popups,
            Self::Panel(slot, p) => K::Panel(*slot, *p),
            Self::Gallery(_) => K::Gallery,
            Self::TransitionHero => K::TransitionHero,
            Self::Launch => K::Launch,
            Self::WindowOutline => K::WindowOutline,
        }
    }
    fn can_reuse(&self) -> bool {
        !matches!(self, Self::Header(header) if header.has_tab_drag())
            && !matches!(self, Self::Phone(phone) if phone.has_active_slide())
    }
    fn presence(&self, ctx: &CapyCtx<'_>) -> ctk::Presence {
        let presented = |shown: bool| if shown { ctx.frame().canvas_chrome } else { ctk::Presence::Hidden };
        let editing_title_bar = ctx.frame().snapshot.is_some_and(|s| s.customization.header_editing);
        let chrome = |shown: bool| presented(shown && !editing_title_bar);
        let live = |shown: bool| if shown { ctk::Presence::Live } else { ctk::Presence::Hidden };
        match self {
            Self::TransitionBackdrop => ctx.frame().transition_backdrop,
            Self::Header(_) => presented(!crate::phone::visible(ctx)),
            Self::Phone(_) => chrome(crate::phone::visible(ctx)),
            Self::PhoneSliders(_) => chrome(crate::phone::sliders_component_visible(ctx)),
            Self::PhoneScrim => live(crate::overlays::phone_scrim_visible(ctx)),
            Self::PhoneMenuShell(_) | Self::PhoneMenuFocus | Self::PhoneMenu(_) => chrome(crate::phone::menu_visible(ctx)),
            Self::Bridges => chrome(workspace::bridges_visible(ctx)),
            Self::CollapsedColumn(id, _) => chrome(workspace::collapsed_column_visible(*id, ctx)),
            Self::Drawer(id, _) if ctx.state().drawer_transitions.get(id).is_some_and(|t| t.retiring.is_some()) => match chrome(true) {
                ctk::Presence::Live => ctk::Presence::Inert,
                presence => presence,
            },
            Self::Group(..) | Self::Drawer(..) => chrome(true),
            Self::Workspace => chrome(workspace::workspace_visible(ctx)),
            Self::DropHint => chrome(workspace::drop_hint_visible(ctx)),
            Self::Bubble(b) => chrome(bubbles::bubble_visible(b.id, ctx)),
            Self::Canvas => chrome(canvas_overlay_visible(ctx)),
            Self::BrushSettings => chrome(crate::brush_settings::floating_visible(ctx)),
            Self::Calibration => chrome(crate::calibration::visible(ctx)),
            Self::Reading => chrome(crate::reading_popover::visible(ctx)),
            Self::Popups => live(popups_overlay_visible(ctx)),
            Self::Panel(PanelSlot::SettingsBar, Panel::ToolSettings) => {
                let popover = ctx.frame().snapshot.and_then(|snap| ctx.state().panels.bar_editor_target(snap));
                let shown = ((ctx.state().settings_bar_morph.is_visible() && !ctx.frame().settings_bar_zen_hidden)
                    || popover.is_some_and(|(_, t)| t.slot() == layer_ui::CanvasBarSlot::Command || !ctx.frame().settings_bar_zen_hidden))
                    && !editing_title_bar;
                if !shown { ctk::Presence::Hidden }
                else if (ctx.frame().phone_settings_bar_opacity <= f32::EPSILON || ctx.state().settings_bar_morph.shown().is_none()) && popover.is_none() { ctk::Presence::Inert }
                else { ctx.frame().canvas_chrome }
            }
            Self::Panel(PanelSlot::SettingsBarPopover, Panel::ToolSettings) => chrome(
                ctx.frame().resolved.and_then(|r| r.phone.as_ref()).is_some()
                    && ctx.state().phone.sheet.owns(|k| k.bar_slot().is_some()),
            ),
            Self::Panel(_, _) => ctk::Presence::Hidden,
            Self::Gallery(_) => ctx.frame().gallery,
            Self::TransitionHero => live(crate::gallery::hero_visible(ctx)),
            Self::Launch => live(crate::launch::launch_cover_visible(ctx)),
            Self::WindowOutline => live(ctx.frame().chrome.outline),
        }
    }
    fn translation(&self, ctx: &CapyCtx<'_>) -> [f32; 2] {
        match self {
            Self::Group(id, _) => workspace::group_translation(ctx, *id),
            Self::CollapsedColumn(id, _) => workspace::collapsed_column_translation(*id, ctx),
            Self::Bubble(b) => bubbles::bubble_translation(b.id, ctx),
            Self::Panel(PanelSlot::SettingsBar, Panel::ToolSettings) => settings_bar_translation(ctx),
            Self::Panel(PanelSlot::SettingsBarPopover, Panel::ToolSettings) => {
                crate::phone::sheet_translation(ctx, |k| k.bar_slot().is_some())
            }
            Self::Drawer(DrawerId::Phone, _) => crate::phone::sheet_translation(ctx, crate::phone::is_drawer_kind),
            Self::PhoneMenuShell(_) => crate::phone::sheet_translation(ctx, |k| k == layer_ui::PhoneSheetKind::Menu),
            Self::PhoneMenuFocus | Self::PhoneMenu(_) => crate::phone::menu_content_translation(ctx),
            Self::BrushSettings => crate::phone::sheet_translation(ctx, |k| k == layer_ui::PhoneSheetKind::BrushSettings),
            Self::Calibration => crate::phone::sheet_translation(ctx, |k| k == layer_ui::PhoneSheetKind::Calibration),
            Self::Popups => if let Some(kind) = crate::overlays::popups_retained_phone_sheet_kind(ctx) {
                crate::phone::sheet_translation(ctx, |k| k == kind)
            } else {
                [0.0, 0.0]
            },
            Self::PhoneSliders(_) => crate::phone::sliders_translation(ctx),
            _ => [0.0, 0.0],
        }
    }
    fn live_scalar(&self, ctx: &CapyCtx<'_>, key: u64) -> Option<f32> {
        match self {
            Self::PhoneMenu(_) => crate::phone::menu_live_scalar(ctx, key),
            Self::Panel(PanelSlot::SettingsBar, Panel::ToolSettings) => crate::phone::name_bar_live_scalar(ctx, key),
            _ => None,
        }
    }
    fn live_clip(&self, ctx: &CapyCtx<'_>, key: u64) -> Option<(Rect, ctk_scene::Radii)> {
        match self {
            Self::PhoneMenuFocus | Self::PhoneMenu(_) => crate::phone::menu_content_live_clip(ctx, key),
            _ => None,
        }
    }
    fn build(&mut self, inputs: &mut BuildInputs<'_, '_>, out: &mut crate::retained::CapyPaintCtx<'_>) {
        #[cfg(test)]
        crate::tests::record_mounted_build(self.key());
        match self {
            Self::TransitionBackdrop => crate::gallery::build_transition_backdrop(inputs, out),
            Self::Bridges => with_chrome_effect(inputs, out, workspace::build_bridges),
            Self::DropHint => with_chrome_effect(inputs, out, workspace::build_drop_hint),
            Self::Header(h) => with_chrome_effect(inputs, out, |inputs, out| h.build(inputs, out)),
            Self::Phone(p) => with_chrome_effect(inputs, out, |inputs, out| p.build(inputs, out)),
            Self::PhoneSliders(s) => with_chrome_effect(inputs, out, |inputs, out| s.build(inputs, out)),
            Self::PhoneScrim => crate::overlays::build_phone_scrim(inputs, out),
            Self::PhoneMenuShell(s) => with_chrome_effect(inputs, out, |inputs, out| s.build(inputs, out)),
            Self::PhoneMenuFocus => with_chrome_effect(inputs, out, crate::phone::build_phone_menu_focus),
            Self::PhoneMenu(m) => with_chrome_effect(inputs, out, |inputs, out| m.build(inputs, out)),
            Self::CollapsedColumn(id, dividers) => with_chrome_effect(inputs, out, |inputs, out| workspace::build_collapsed_column(*id, inputs, out, dividers)),
            Self::Group(id, surface) => with_chrome_effect(inputs, out, |inputs, out| surface.build_group(*id, inputs.current_frame(), out)),
            Self::Workspace => with_chrome_effect(inputs, out, workspace::build_workspace),
            Self::Drawer(id, surface) => with_chrome_effect(inputs, out, |inputs, out| surface.build_drawer(*id, inputs, out)),
            Self::Bubble(b) => with_chrome_effect(inputs, out, |inputs, out| b.build(inputs.current_frame(), out)),
            Self::Canvas => with_chrome_effect(inputs, out, build_canvas_overlay),
            Self::BrushSettings => with_chrome_effect(inputs, out, crate::brush_settings::build),
            Self::Calibration => with_chrome_effect(inputs, out, crate::calibration::build),
            Self::Reading => with_chrome_effect(inputs, out, crate::reading_popover::build),
            Self::Popups => build_popups_overlay(inputs, out),
            Self::Panel(PanelSlot::SettingsBar, Panel::ToolSettings) => {
                let (effect, moving, tx) = inputs.read(|ctx| (
                    ctx.frame().phone_settings_bar_effect,
                    ctx.frame().canvas_chrome_moving || ctx.state().settings_bar_motion.is_moving(),
                    ctx.state().allocator.id_for(crate::property_nodes::PropertyTarget::Surface(a11y::SETTINGS_BAR_NODE_ID)),
                ));
                let _morph = inputs.read(|ctx| ctx.state().settings_bar_morph.revision());
                let has_settings = inputs.read(|ctx| {
                    matches!(ctx.state().settings_bar_morph.shown(), Some(crate::host::SettingsBarFace::Settings { .. }))
                        || matches!(ctx.state().settings_bar_morph.outgoing(), Some(crate::host::SettingsBarFace::Settings { .. }))
                });
                let _settings_bar_view = has_settings.then(|| inputs.read(|ctx| ctx.frame().snapshot.and_then(|s| (*s.settings_bar).clone())));
                let _bar_key = inputs.read(move |ctx| {
                    let face_key = match ctx.state().settings_bar_morph.shown() {
                        Some(crate::host::SettingsBarFace::WorkspaceName { rect, names, active, landscape }) => {
                            let names_hash = names.iter().fold(0u64, |h, n| hash_key((h, n.as_ref())));
                            (1u8, rect.to_array().map(f32::to_bits), names_hash, (*active as u64) << 1 | u64::from(*landscape))
                        }
                        Some(crate::host::SettingsBarFace::Loading { rect, loading }) => {
                            (2u8, rect.to_array().map(f32::to_bits), loading.progress.map_or(0, |p| u64::from(p.to_bits()) | (1 << 32)), hash_key(loading.label))
                        }
                        Some(crate::host::SettingsBarFace::Settings { rect, .. }) => {
                            (3u8, rect.to_array().map(f32::to_bits), 0, 0)
                        }
                        None => (0u8, [0; 4], 0, 0),
                    };
                    let loading_lang = matches!(ctx.state().settings_bar_morph.shown(), Some(crate::host::SettingsBarFace::Loading { .. }))
                        .then(|| ctx.frame().snapshot.map(|s| s.settings.settings.language));
                    let scrollbars = ctx.frame().scrollbars.clone();
                    let open_menu = crate::overlays::open_canvas_menu(ctx.state());
                    let popover_rev = ctx.state().panels.mount_for(PanelSlot::SettingsBarPopover, Panel::ToolSettings)
                        .map(|m| ctx.state().panels.state_revision(m));
                    let settings_key = has_settings.then(|| {
                        let snap = ctx.frame().snapshot;
                        (
                            ctx.frame().settings_bar.map(|(r, fit)| (r.to_array().map(f32::to_bits), fit.clone())),
                            ctx.frame().optimistic_sdr,
                            snap.map(|s| (
                                s.settings.settings.language,
                                s.settings.platform,
                                s.brush.colors.clone(),
                                s.histograms.tonal_histogram.clone(),
                                s.application_menu(layer_ui::ApplicationMenu::Select).cloned(),
                                s.sdr_rendition,
                                s.is_float_document,
                                s.display_headroom.to_bits(),
                                s.preview_sdr,
                                s.hdr_display_available,
                                s.controls.surface_revision(layer_ui::ControlSurface::SettingsBar),
                                (s.active_phone_sheet.and_then(|k| k.bar_slot()), ctx.state().panels.bar_editor_target(s).map(|(g, _)| (g, s.revision))),
                            )),
                            ctx.state().panels.mount_for(PanelSlot::SettingsBar, Panel::ToolSettings)
                                .map(|m| ctx.state().panels.state_revision(m)),
                        )
                    });
                    let popover_key = ctx.frame().snapshot.and_then(|s| ctx.state().panels.bar_editor_target(s).map(|(g, target)| {
                        let slot = target.slot();
                        let opener = ctx.state().bar_more_rect(slot).map(|r| r.to_array().map(f32::to_bits));
                        (g, target, s.revision, ctx.frame().usable_viewport.to_array().map(f32::to_bits),
                            s.controls.surface_revision(slot.control_surface()), opener)
                    }));
                    (face_key, loading_lang, ctx.frame().theme, scrollbars, open_menu, popover_rev, settings_key, popover_key)
                });
                inputs.publish((out, effect, moving, tx), |ctx, (out, effect, moving, tx)| {
                    out.set_root_transform(tx);
                    out.with_transform(tx, |out| out.with_surface_motion(moving, |out| out.with_effect(effect, |out| {
                        build_settings_bar(ctx, out);
                    })));
                });
            }
            Self::Panel(PanelSlot::SettingsBarPopover, Panel::ToolSettings) => {
                build_phone_settings_bar_sheet(inputs, out);
            }
            Self::Panel(_, _) => {}
            Self::Gallery(g) => g.build(inputs, out),
            Self::TransitionHero => crate::gallery::build_transition_hero(inputs, out),
            Self::Launch => crate::launch::build_launch_cover(inputs, out),
            Self::WindowOutline => {
                let (theme, viewport, chrome) = inputs.read(|ctx| (ctx.frame().theme, ctx.frame().viewport, ctx.frame().chrome));
                theme.paint_window_outline(out, viewport, chrome.outer_corner_radius, chrome.control_shape);
            }
        }
        inputs.publish(self.key(), |ctx, key| {
            let demand = std::mem::take(&mut *ctx.state().demand.borrow_mut());
            ctx.state().retained_demand.borrow_mut().insert(key, demand);
        });
    }
    #[cfg(debug_assertions)]
    fn verify_cached(&self, inputs: &mut BuildInputs<'_, '_>, out: &mut crate::retained::CapyPaintCtx<'_>) -> bool {
        match self {
            Self::TransitionBackdrop => crate::gallery::build_transition_backdrop(inputs, out),
            Self::Bridges => with_chrome_effect(inputs, out, workspace::build_bridges),
            Self::DropHint => with_chrome_effect(inputs, out, workspace::build_drop_hint),
            Self::Workspace => with_chrome_effect(inputs, out, workspace::build_workspace),
            Self::Header(header) => with_chrome_effect(inputs, out, |inputs, out| { header.paint(inputs, out); }),
            Self::CollapsedColumn(id, _) => with_chrome_effect(inputs, out, |inputs, out| workspace::build_collapsed_column(*id, inputs, out, &mut Vec::new())),
            Self::Canvas => with_chrome_effect(inputs, out, build_canvas_overlay),
            Self::Popups => build_popups_overlay(inputs, out),
            _ => return false,
        }
        true
    }
    fn accessibility(&self, ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
        if matches!(self, Self::Canvas) && ctx.state().screen_switch.target() == ctk::ScreenTarget::Primary { a11y::canvas::emit(ctx, tree); }
    }

    fn handle(
        &mut self, ctx: &mut CapyEventCtx<'_>, hit: Option<&RoutedHit<LocalHit, ComponentKey>>,
        hit_rect: Rect, input: ComponentInput<'_, LocalHit, ComponentKey>,
    ) -> Update<AppIntent> {
        use ComponentInput as I;
        let hit_target = hit.map(|h| h.target);
        let down_hit = matches!(input, I::Pointer(ev, _) if ev.phase == PointerPhase::Down)
            .then_some(hit_target).flatten();
        let context = match &input {
            I::SecondaryClick(ev) => Some((ev.pos, false)),
            I::LongPress(ev) => Some((ev.pos, true)),
            _ => None,
        };
        let opener = if let Self::Bubble(b) = self { Some(bubbles::menu_opener(b.id)) } else { None };
        if let I::Pointer(ev, _) = input
            && let Some(id) = ev.double_click_key().and_then(|key| workspace::edge_reset_for_tap_key(ctx.state(), ctx.layout(), key))
        {
            let mut out = if down_hit.is_none() {
                let cancel = ev.cancelled();
                self.handle_input(ctx, hit_target, None, hit_rect, I::Pointer(&cancel, ctk::Interaction::NONE))
            } else {
                Update::consumed()
            };
            out.push_intent(AppIntent::from(layer_ui::UiAction::ResetColumnWidth { id, viewport: ev.viewport }));
            return if down_hit.is_none() { out.with_release().with_rebuild() } else { out.with_rebuild() };
        }
        let mut update = self.handle_input(ctx, hit_target, down_hit, hit_rect, input);
        if let Some(hit) = down_hit && let I::Pointer(ev, _) = input && !update.requests_capture() {
            let rect = if hit_rect.is_empty() { ctx.rect_of(hit).unwrap_or(hit_rect) } else { hit_rect };
            if workspace::eligible_edge_reset(ctx.state(), ctx.layout(), hit, rect, ev).is_some() {
                update = update.with_capture();
            }
        }
        match (context, hit_target) {
            (Some((pos, long_press)), Some(hit)) if !update.consumed => crate::popup::open_context_menu(ctx, hit, hit_rect, Some(pos), long_press, opener)
                .or_else(|| long_press.then(|| {
                    let layout = ctx.layout();
                    if !layout.parts.holds_tooltip(hit) { return None; }
                    let snap = layout.snapshot.as_deref();
                    let loc = snap.map(|s| s.settings.localization.clone())
                        .unwrap_or_else(|| layer_ui::Localizer::shared(layer_ui::UiLanguage::English));
                    let content = crate::targets::tooltip_for(&layout.parts, snap, hit, &loc, layout.maximized)?;
                    Some(Update::intent(AppIntent::ShowTooltip { target: hit, content, anchor: hit_rect }))
                }).flatten())
                .unwrap_or(update),
            _ => update,
        }
    }

    fn accessibility_action(
        &mut self, ctx: &mut CapyEventCtx<'_>, req: &ActionRequest,
    ) -> Option<Update<AppIntent>> {
        if let Some(upd) = crate::phone::sheet_accessibility_action(ctx, req) {
            return Some(upd);
        }
        match self {
            Self::Header(_) => header::accessibility_action(ctx, req),
            Self::PhoneSliders(_) => crate::phone::sliders_accessibility_action(ctx, req),
            Self::CollapsedColumn(id, _) => a11y::panels::action_collapsed_column(*id, ctx, req),
            component @ (Self::Group(..) | Self::Drawer(..)) => a11y::panels::action_dock_surface(component.key(), ctx, req),
            Self::Bubble(b) => bubbles::accessibility_action(b.id, ctx, req),
            Self::Canvas => a11y::canvas::action(ctx, req),
            Self::Popups | Self::PhoneScrim => a11y::popups::action(ctx, req),
            Self::BrushSettings => crate::brush_settings::accessibility_action(ctx, req),
            Self::Calibration => crate::calibration::accessibility_action(ctx, req),
            Self::Reading => crate::reading_popover::accessibility_action(ctx, req),
            Self::Panel(slot, panel) => a11y::panels::action_panel(*slot, *panel, ctx, req),
            Self::Gallery(g) => g.accessibility_action(ctx, req),
            _ => None,
        }
    }
}

impl CapyComponent {
    fn handle_input(
        &mut self, ctx: &mut CapyEventCtx<'_>, hit_target: Option<LocalHit>, down_hit: Option<LocalHit>,
        hit_rect: Rect, input: ComponentInput<'_, LocalHit, ComponentKey>,
    ) -> Update<AppIntent> {
        use ComponentInput as I;
        match (self, input) {
            (Self::Header(h), I::Pointer(ev, inter)) => {
                h.handle_pointer(ctx, hit_target, hit_rect, ev, inter)
            }
            (Self::Phone(p), I::Pointer(ev, inter)) => p.handle_pointer(ctx, hit_target, hit_rect, ev, inter),
            (Self::Phone(p), I::LongPress(_)) => p.long_press(ctx, hit_target),
            (Self::Phone(p), I::Key(key, _)) => p.key(ctx, key),
            (Self::PhoneSliders(s), I::Pointer(ev, _)) => s.handle_pointer(ctx, hit_target, ev),
            (Self::PhoneSliders(s), I::Key(key, _)) => s.key(ctx, key),
            (Self::PhoneMenuShell(_) | Self::PhoneMenu(_), I::Pointer(ev, inter)) => crate::phone::handle_phone_menu_pointer(ctx, hit_target, hit_rect, ev, inter),
            (Self::PhoneMenuShell(_) | Self::PhoneMenuFocus | Self::PhoneMenu(_), I::Key(key, _)) => crate::phone::handle_phone_menu_key(ctx, key),
            (component @ Self::Header(_), I::Key(key, _)) if crate::panels::activation_key(key) => {
                let Some(node) = ctx.focused() else { return Update::ignored() };
                component.accessibility_action(ctx, &ActionRequest {
                    action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: node, data: None,
                }).unwrap_or_else(Update::ignored)
            }
            (Self::Workspace | Self::Group(..) | Self::Drawer(..) | Self::CollapsedColumn(..), I::Scroll(scroll)) => workspace::wheel(ctx, hit_target, scroll),
            (Self::Workspace, I::SecondaryClick(_)) if hit_target.is_some_and(|hit| matches!(ctx.layout().parts.workspace(hit), Some(workspace::WorkspacePart::CanvasViewInfo))) =>
                ctx.state_mut().workspace.zoom.open(),
            (Self::Workspace, I::Key(key, _)) => {
                let Some(part) = ctx.focused_hit().and_then(|hit| ctx.layout().parts.workspace(hit)) else { return Update::ignored() };
                let Some(snap) = ctx.state().snapshot.clone() else { return Update::ignored() };
                let state = ctx.state_mut();
                state.workspace.zoom.handle_key(key, part, &snap, || state.shell.next_action_seq()).unwrap_or_else(Update::ignored)
            }
            (Self::Workspace | Self::Group(..) | Self::Drawer(..), I::Pointer(ev, _)) => {
                { let layout = ctx.layout_arc(); WorkspaceController::handle_pointer_in(ctx.state_mut(), &layout, ev, hit_target, hit_rect) }
            }
            (Self::Bubble(_), I::Pointer(ev, _)) => {
                { let layout = ctx.layout_arc(); BubblesController::handle_pointer_in(ctx.state_mut(), &layout, ev, down_hit) }
            }
            (Self::Bubble(_), I::ContactGesture(gesture)) => {
                let (layout, viewport) = (ctx.layout_arc(), ctx.layout().viewport);
                BubblesController::handle_gesture_in(ctx.state_mut(), &layout, gesture, hit_target, viewport)
            }
            (Self::Canvas, I::Pointer(ev, _)) => handle_canvas_pointer(ctx, hit_target, ev),
            (Self::Canvas, I::Key(key, _)) if crate::panels::activation_key(key) => {
                let Some(node) = ctx.focused() else { return Update::ignored() };
                Self::Canvas.accessibility_action(ctx, &ActionRequest {
                    action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: node, data: None,
                }).unwrap_or_else(Update::ignored)
            }
            (Self::Launch, _) => Update::consumed(),
            (Self::Popups | Self::PhoneScrim, I::Pointer(ev, _)) => handle_popups_pointer(ctx, down_hit, hit_target, ev),
            (Self::Popups, I::SecondaryClick(ev)) => crate::overlays::handle_popups_secondary(ctx, &ev),
            (Self::Popups, I::Key(key, phase)) => handle_popups_key(ctx, key, phase, ctx.now_ns()),
            (Self::Popups, I::Ime(ime)) => crate::overlays::handle_popups_ime(ctx, ime),
            (Self::Popups, I::FocusLost(node)) => crate::overlays::handle_popups_focus_lost(ctx, node),
            (Self::BrushSettings, I::Pointer(ev, _)) => crate::brush_settings::pointer(ctx, hit_target, ev),
            (Self::BrushSettings, I::SecondaryClick(ev)) => crate::brush_settings::secondary(ctx, hit_target, hit_rect, Some(ev.pos)),
            (Self::BrushSettings, I::LongPress(_)) => crate::brush_settings::secondary(ctx, hit_target, hit_rect, None),
            (Self::BrushSettings, I::Key(key, _)) => crate::brush_settings::key(ctx, key),
            (Self::BrushSettings, I::Ime(ime)) => crate::brush_settings::ime(ctx, ime),
            (Self::BrushSettings, I::Scroll(scroll)) => crate::brush_settings::scroll(ctx, hit_target, scroll),
            (Self::BrushSettings, I::FocusLost(node)) => crate::brush_settings::focus_lost(ctx, node),
            (Self::Calibration, I::Pointer(ev, _)) => crate::calibration::pointer(ctx, down_hit, ev),
            (Self::Calibration, I::Key(key, _)) => crate::calibration::key(ctx, key),
            (Self::Reading, I::Pointer(ev, _)) => crate::reading_popover::pointer(ctx, hit_target, ev),
            (Self::Reading, I::Key(key, _)) => crate::reading_popover::key(ctx, key),
            (Self::Reading, I::Ime(ime)) => crate::reading_popover::ime(ctx, ime),
            (Self::Reading, I::FocusLost(node)) => crate::reading_popover::focus_lost(ctx, node),
            (Self::Gallery(g), I::Pointer(ev, inter)) => g.handle_pointer(ctx, hit_target, hit_rect, ev, inter),
            (Self::Gallery(g), I::SecondaryClick(ev)) => g.handle_context_menu(ctx, hit_target, hit_rect, Some(ev.pos)),
            (Self::Gallery(g), I::LongPress(ev)) => g.long_press(ctx, hit_target, hit_rect, ev.pos),
            (Self::Gallery(g), I::Key(key, _)) => g.handle_key(ctx, key),
            (Self::Gallery(g), I::Ime(ime)) => g.handle_ime(ctx, ime),
            (Self::Gallery(g), I::FocusLost(node)) => g.handle_focus_lost(ctx, node),
            (Self::Panel(slot, panel), input) => {
                let Some(mount) = hit_target.map(|h| h.mount)
                    .or_else(|| ctx.state().panels.mount_for(*slot, *panel))
                else { return Update::ignored() };
                if let I::Pointer(ev, _) = input {
                    if *slot == PanelSlot::SettingsBarPopover
                        && ctx.layout().resolved.as_ref().is_some_and(|r| r.phone.is_some())
                    {
                        let layout = ctx.layout_arc();
                        let part = down_hit.or(hit_target).and_then(|h| layout.parts.panel_for_mount(mount, h));
                        let on_grip = matches!(part, Some(PanelPart::Local { key }) if key == crate::panels::tool_settings::BAR_EDITOR_SHEET_GRIP_KEY);
                        if ctx.state().phone.sheet.is_held() || on_grip {
                            return crate::phone::handle_sheet_grip_pointer(ctx.state_mut(), &layout, ev, on_grip, false);
                        }
                        if let Some(PanelPart::PhoneSheetFilterAction { context, target, enabled }) = part {
                            let snap = ctx.snapshot_arc();
                            return crate::phone::footer_target_pointer_update(
                                (snap.as_deref(), ctx.state().snapshot.as_deref()), context, target, enabled, ev, hit_target, hit_rect,
                            );
                        }
                    }
                    if *slot == PanelSlot::SettingsBar
                        && let Some(update) = handle_settings_bar_drag(ctx, mount, ev, down_hit, hit_rect)
                    {
                        return update;
                    }
                    let layout = ctx.layout_arc();
                    let tile = down_hit.filter(|_| !ev.is_double_click()).and_then(|hit| layout.parts.panel_for_mount(mount, hit)).and_then(|p| match p {
                        PanelPart::ToolbarTile { tile_id, control } if control.slider().is_none() => Some((tile_id, control)), _ => None });
                    if let Some(update) = WorkspaceController::tile_pointer(ctx.state_mut(), &layout, ev, tile.map(|(tile, control)| (*panel, tile, control, hit_rect))) {
                        return update;
                    }
                }
                let part = |h: Option<LocalHit>| h.and_then(|x| ctx.parts().panel_for_mount(mount, x));
                match input {
                    I::ContactGesture(event) => hit_target.and_then(|hit| ctx.hit_layout().panel_gesture(mount, hit, event))
                        .map_or_else(Update::consumed, |action| Update::intent(AppIntent::from(action))),
                    I::Pointer(ev, interaction) => {
                        let over = interaction.is_hovered();
                        let p = if ev.phase == PointerPhase::Up && over {
                            hit_target.and_then(|h| ctx.parts().with_panel(h, |_, part| {
                                part.is_button().then(|| part.clone())
                            }).flatten())
                        } else { part(down_hit) };
                        let mut update = if ctx.state().configuration_sliders.is_dragging()
                            || matches!(p.as_ref(), Some(crate::panels::PanelPart::Slider { id: crate::SliderId::Configuration(_), .. }))
                        {
                            ctx.with_configuration_sliders(mount, |sliders, pc| crate::panels::handle_slider_group_pointer(sliders, ev, p.as_ref(), hit_rect, pc)
                                .unwrap_or_else(Update::ignored))
                        } else {
                            ctx.with_panel(mount, |v, pc| v.event(PanelEvent::Pointer { event: ev, part: p.as_ref(), hit_rect, ctx: pc }))
                        };
                        if !update.consumed && let Some(hit) = hit_target
                            && ctx.parts().with_panel(hit, |_, part| part.is_button()) == Some(true)
                        {
                            update.merge(ctk::button_pointer_update(ev, || {
                                ctx.click_panel_hit(hit, ev).unwrap_or_else(Update::ignored)
                            }));
                        }
                        update
                    }
                    I::SecondaryClick(ev) => {
                        let p = part(hit_target);
                        ctx.with_panel(mount, |v, pc| v.event(PanelEvent::SecondaryClick {
                            event: ev, part: p.as_ref(), hit_rect, ctx: pc,
                        }))
                    }
                    I::LongPress(ev) => {
                        let p = part(hit_target);
                        ctx.with_panel(mount, |v, pc| v.event(PanelEvent::LongPress {
                            event: ev, part: p.as_ref(), hit_rect, ctx: pc,
                        }))
                    }
                    I::Scroll(s) => part(hit_target).map_or_else(Update::ignored, |p| {
                        let before = ctx.state().panels.state_revision(mount);
                        let mut update = ctx.with_panel(mount, |v, pc| v.event(PanelEvent::Scroll { delta: s.delta, modifiers: s.modifiers, part: &p, ctx: pc }));
                        update.rebuild |= ctx.state().panels.state_revision(mount) != before;
                        update
                    }),
                    I::Key(key, phase) => {
                        let (focused, hit, now_ns) = (ctx.focused(), ctx.focused_hit(), ctx.now_ns());
                        ctx.with_panel(mount, |v, pc| v.event(PanelEvent::Key { key, phase, focused, hit, now_ns, ctx: pc }))
                    }
                    I::KeyEnd(end) => ctx.state_mut().panels.get_mut_by_mount(mount)
                        .map_or_else(Update::ignored, |v| v.event(PanelEvent::KeyEnd(end))),
                    I::Ime(ime) => ctx.state_mut().panels.get_mut_by_mount(mount)
                        .map_or_else(Update::ignored, |v| v.event(PanelEvent::Ime(ime))),
                    I::FocusLost(node) => {
                        let snap = ctx.snapshot_arc();
                        ctx.state_mut().panels.get_mut_by_mount(mount)
                            .map_or_else(Update::ignored, |v| v.event(PanelEvent::FocusLost(node, snap.as_deref())))
                    }
                }
            }
            _ => Update::ignored(),
        }
    }
}

fn reconcile_rename_focus(components: &mut Components<CapyComponent>, old: Option<accesskit::NodeId>, new: Option<accesskit::NodeId>) {
    if old == new { return; }
    if let Some(node) = new {
        components.set_focus(Some(node));
        components.focus_mut().set_focused_takes_text(true);
    } else if components.focused_node() == old {
        components.set_focus(Some(a11y::DRAWING_CANVAS_NODE_ID));
    }
}

pub(crate) fn handoff_phone_menu_swipe(components: &mut Components<CapyComponent>, handoff: Option<ctk::PageSwipeHandoff>) {
    components.handoff_page_swipe(&ComponentKey::PhoneMenu, layer_ui_kit::components::header::phone_menu::phone_menu_pages_stack(), handoff);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FlightVisual {
    pub(crate) direction: layer_ui::gallery::GalleryFlightDirection, pub(crate) serial: Option<u64>,
    pub(crate) dispatch_seq: Option<u64>, pub(crate) phase: layer_ui::gallery::GalleryFlightPhase,
    pub(crate) target: layer_ui::gallery::GalleryFlightTarget, pub(crate) settled: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FlightLocal {
    pub(crate) screen: Option<layer_ui::gallery::ScreenMode>, pub(crate) last_ack: u64,
    pub(crate) highest: Option<(u64, layer_ui::gallery::GalleryFlightDirection, layer_ui::gallery::GalleryFlightPhase)>,
    pub(crate) consumed_serial: u64, pub(crate) visual: Option<FlightVisual>,
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct FlightIncoming<'a> {
    pub(crate) screen: layer_ui::gallery::ScreenMode, pub(crate) acked_action_seq: u64,
    pub(crate) flight: Option<&'a layer_ui::gallery::GalleryFlight>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FlightVerdict { Keep, Supersede(u64), Reverse, End, Ignore }

pub(crate) fn decide_gallery_flight(local: FlightLocal, incoming: FlightIncoming<'_>) -> FlightVerdict {
    use layer_ui::gallery::{GalleryFlight as GF, GalleryFlightDirection as Dir, GalleryFlightPhase as Phase, GalleryFlightTarget as Target, ScreenMode};
    let Some(prev_screen) = local.screen else { return FlightVerdict::End; };
    let stale_ack = incoming.acked_action_seq < local.last_ack || local.visual.is_some_and(|l| l.dispatch_seq.is_some_and(|d| incoming.acked_action_seq < d));
    let stale_flight = incoming.flight.is_some_and(|f| local.highest.is_some_and(|(hi, dir, phase)| {
        f.serial < hi || (f.serial == hi && (f.direction != dir || (phase != Phase::Pending && f.phase != phase)))
    }));
    if stale_ack || stale_flight { return FlightVerdict::Ignore; }
    let unbound_exc = local.visual.is_some_and(|l| l.serial.is_none() && l.dispatch_seq.is_some());
    let f_consumed = incoming.flight.is_some_and(|f| f.serial <= local.consumed_serial);
    if f_consumed && !unbound_exc { return FlightVerdict::Ignore; }
    let terminal = |p| matches!(p, Phase::Refused | Phase::Failed);
    let same = |l: FlightVisual, f: &GF| l.direction == f.direction && match l.serial {
        Some(s) => s == f.serial,
        None => l.dispatch_seq.is_some() && l.dispatch_seq == f.dispatch_seq,
    };
    let active_f = incoming.flight.filter(|_| !f_consumed);
    let same_terminal = match active_f {
        Some(f) if terminal(f.phase) => local.visual.is_some_and(|l| same(l, f)),
        None if unbound_exc => true,
        _ => false,
    };
    if same_terminal && incoming.screen == ScreenMode::Gallery && local.visual.is_some_and(|l| !l.settled && l.direction == Dir::Open && l.phase == Phase::Pending) {
        return FlightVerdict::Reverse;
    }
    if same_terminal || active_f.is_some_and(|f| terminal(f.phase)) { return FlightVerdict::End; }
    let Some(f) = active_f else {
        return if prev_screen == incoming.screen && local.visual.is_none_or(|l| l.serial.is_none() && l.dispatch_seq.is_none()) { FlightVerdict::Keep } else { FlightVerdict::End };
    };
    if let Some(l) = local.visual && same(l, f) { return if l.settled { FlightVerdict::End } else { FlightVerdict::Keep }; }
    if f.phase == Phase::Pending { return FlightVerdict::End; }
    if let Some(l) = local.visual && !l.settled && l.direction != f.direction
        && (l.target.key().zip(f.target.key()).is_some_and(|(a, b)| a == b) || matches!((l.target, f.target), (Target::LiveCanvas, Target::LiveCanvas)))
    {
        return FlightVerdict::Reverse;
    }
    if prev_screen == incoming.screen || (f.direction == Dir::Open && matches!(f.target, Target::Missing)) { return FlightVerdict::End; }
    FlightVerdict::Supersede(f.serial)
}

pub(crate) fn update_snapshot(
    state: &mut HostState, components: &mut Components<CapyComponent>, mut next: Arc<UiSnapshot>, now_ns: u64,
) -> bool {
    use layer_ui::gallery::{GalleryFlightDirection as Dir, GalleryFlightPhase as Phase, GalleryFlightTarget as Target, ScreenMode};
    let had_snapshot = state.snapshot.is_some();
    if !had_snapshot { state.pending_full_redraw = true; }
    let verdict = decide_gallery_flight(
        FlightLocal { screen: state.gallery_screen_last, last_ack: state.gallery_last_ack, highest: state.gallery_highest_flight, consumed_serial: state.consumed_gallery_flight_serial, visual: state.gallery_flight.map(crate::gallery::ActiveGalleryFlight::as_visual) },
        FlightIncoming { screen: next.gallery.screen, acked_action_seq: next.acked_action_seq, flight: next.gallery.flight.as_ref() },
    );
    if verdict == FlightVerdict::Ignore && let Some(prev) = state.snapshot.as_deref() {
        let same_settled_flight = next.acked_action_seq >= state.gallery_last_ack
            && next.gallery.screen == prev.gallery.screen
            && next.gallery.texture_gen >= prev.gallery.texture_gen
            && prev.gallery.flight.as_ref().zip(next.gallery.flight.as_ref())
                .is_some_and(|(p, n)| (p.serial, p.direction, p.phase) == (n.serial, n.direction, n.phase));
        if !same_settled_flight && (next.gallery.screen != prev.gallery.screen || next.gallery.flight != prev.gallery.flight) {
            let g = Arc::make_mut(&mut Arc::make_mut(&mut next).gallery);
            (g.screen, g.flight) = (prev.gallery.screen, prev.gallery.flight.clone());
        }
    }
    if verdict == FlightVerdict::End { state.closing_document = None; }
    else if verdict != FlightVerdict::Ignore && state.gallery_screen_last != Some(next.gallery.screen) {
        let closes_last = state.gallery_screen_last == Some(ScreenMode::Canvas) && next.gallery.active_drawing.is_none();
        state.closing_document = state.snapshot.as_ref().filter(|prev| closes_last && prev.gallery.active_drawing.is_some())
            .map(|prev| Box::new(crate::host::ClosingDocument { shown: prev.clone(), latest: next.clone() }));
    }
    if let Some(closing) = state.closing_document.as_mut() {
        next = closing.overlay_live(next);
    }
    state.platform = next.settings.platform;
    let reduced_motion = state.reduced_motion_override.unwrap_or(next.settings.reduced_motion);
    state.launch.sync(next.launch, now_ns, reduced_motion);
    state.shell.set_reduced_motion(reduced_motion);
    components.set_reduced_motion(reduced_motion);
    let snap_changed = state.snapshot.as_ref().is_none_or(|prev| !Arc::ptr_eq(prev, &next));

    let workspace_changed = state.snapshot.as_ref().is_some_and(|prev| prev.layout.workspace_id != next.layout.workspace_id);
    let switched = |prev: Option<&str>, next: Option<&str>| matches!((prev, next), (Some(prev), Some(next)) if prev != next);
    navigate_gallery(state, &next);
    let gallery_view_changed = |prev: &UiSnapshot| {
        prev.gallery.screen == layer_ui::gallery::ScreenMode::Gallery
            && next.gallery.screen == layer_ui::gallery::ScreenMode::Gallery
            && (prev.gallery.route != next.gallery.route || prev.gallery.path != next.gallery.path)
    };
    let flight_carries_switch = |prev: &UiSnapshot| prev.gallery.screen != next.gallery.screen;
    let pager_carries_workspace_switch = next.layout.phone.last_workspace_switch.is_some_and(|e| {
        e.seq > state.phone.pager.last_switch_seq()
            && e.outcome == layer_ui::PhoneWorkspaceSwitchOutcome::Committed
    });
    let next_gen = next.navigator_generation;
    if next_gen > state.navigator_generation {
        state.navigator_generation = next_gen;
        if state.navigator_ready_generation.is_some_and(|ready| ready < next_gen) {
            state.navigator_ready_generation = None;
        }
    }
    if next.gallery.screen == layer_ui::gallery::ScreenMode::Gallery
        || state.snapshot.as_deref().is_some_and(flight_carries_switch)
        || (next_gen != 0 && state.navigator_ready_generation == Some(next_gen))
    {
        state.navigator_handoff = None;
    } else if next_gen == state.navigator_generation && next_gen != 0 {
        state.navigator_handoff = next.navigator_handoff;
    }
    if state.snapshot.as_deref().is_some_and(|prev| (switched(prev.layout.workspace_id.as_deref(), next.layout.workspace_id.as_deref()) && !pager_carries_workspace_switch)
        || (switched(crate::popup::active_document_id_str(prev), crate::popup::active_document_id_str(&next)) && !flight_carries_switch(prev))
        || gallery_view_changed(prev))
    {
        state.motion.request_cross_fade(CAPY_METRICS.motion.cross_fade(), now_ns);
    }
    if workspace_changed {
        state.workspace = WorkspaceController::new();
        state.drawer_transitions.clear();
    }
    if state.snapshot.as_deref().is_some_and(|prev| prev.document.document_file.epoch != next.document.document_file.epoch) {
        let _ = state.workspace.zoom.clear_sliders();
        let _ = state.configuration_sliders.discard_optimistic_where(|id| matches!(id, crate::SliderId::Configuration(layer_ui::PanelControl::LayerOpacity)));
    }
    let ws_rec = state.workspace.reconcile(now_ns, next.acked_action_seq);
    let bubble_reconciled = state.bubbles.interaction.reconcile(next.acked_action_seq);
    state.bubbles.retain_stamp_previews(&next);
    let prev_rename = state.panels.inline_rename_focus_node();
    let preferred_rename_mount = components.focused_owner()
        .and_then(|key| components.mounts().get(&key));
    let panels_rec = state.panels.reconcile_all(&next, state.snapshot.as_deref(), state.last_scale, preferred_rename_mount);
    reconcile_rename_focus(components, prev_rename, state.panels.inline_rename_focus_node());
    let reconciled = ws_rec || bubble_reconciled;

    let zen_now = next.layout.workspace.zen_mode;
    let target = if zen_now { 0.0 } else { 1.0 };
    if had_snapshot && zen_now != state.last_zen_mode {
        let fade = Transition::new(AnimProp::Opacity, CAPY_METRICS.motion.css_ease_out, Duration::from_nanos(ZEN_FADE_DURATION_NS));
        state.zen_fade.start((), state.zen_opacity, target, fade, now_ns, reduced_motion);
    } else if !had_snapshot { state.zen_opacity = target; }
    if reduced_motion { state.zen_opacity = target; }
    state.last_zen_mode = zen_now;

    let search = next.command_search.as_ref().as_ref();
    let param_key = search.and_then(|s| s.parameter.as_ref()).map(|p| p.id.as_str());
    let init_q = search.and_then(|s| s.parameter.as_ref()).and_then(|p| p.parameter.as_ref())
        .map(|pm| pm.text.as_str()).or_else(|| search.map(|s| s.query.as_str())).unwrap_or("");
    state.command_search.sync(search.is_some(), param_key, init_q, CAPY_METRICS.typography.body.size);
    let shown = state.snapshot.as_deref().and_then(|snap| snap.command_search.as_ref().as_ref());
    let moved = |view: &layer_ui::CommandSearchView, was: &layer_ui::CommandSearchView|
        view.selected != was.selected || view.parameter.is_some() != was.parameter.is_some() || view.query != was.query;
    let changed = match (search, shown) { (Some(view), Some(was)) => moved(view, was), (view, was) => view.is_some() != was.is_some() };
    if changed { state.command_search.reveal_selection(); }
    if search.is_none() && components.focused_node() == Some(a11y::COMMAND_SEARCH_NODE_ID) {
        components.set_focus(Some(a11y::DRAWING_CANVAS_NODE_ID));
        components.focus_mut().set_focused_takes_text(false);
    }
    let prev_qm_id = state.snapshot.as_deref()
        .and_then(|s| s.customization.quick_menu.as_ref())
        .and_then(|d| d.quick_menu.as_ref())
        .map(|qm| qm.menu);
    let next_qm = next.customization.quick_menu.as_ref().and_then(|d| d.quick_menu.as_ref());
    if next_qm.is_some_and(|qm| qm.opened_by_keyboard && prev_qm_id != Some(qm.menu)) {
        state.pending_quick_menu_focus = true;
    } else if next_qm.is_none() {
        state.pending_quick_menu_focus = false;
    }
    if prev_qm_id.is_some()
        && next.customization.quick_menu.is_none()
        && let Some(focused) = components.focused_node()
    {
        let qm_scope = crate::drawers::quick_menu_focus_scope();
        let qm_mount = components.mount_id(&ComponentKey::Drawer(DrawerId::QuickMenu));
        let in_quick_menu = focused == a11y::quick_menu_drawer_node_id()
            || components.focus().entries().iter().any(|entry| {
                entry.node == focused
                    && (entry.scope == qm_scope
                        || Some(entry.mount) == qm_mount
                        || state.panels.slot_for(entry.mount) == Some(PanelSlot::Drawer(DrawerId::QuickMenu)))
            });
        if in_quick_menu {
            components.set_focus(Some(a11y::DRAWING_CANVAS_NODE_ID));
            components.focus_mut().set_focused_takes_text(false);
        }
    }

    sync_drawer_transitions(state, &next, now_ns);
    let next_phone = (state.last_viewport[0] > 0.0 && state.last_viewport[1] > 0.0)
        .then(|| next.layout.phone.resolve(&next.layout.workspace.layout, state.last_viewport))
        .flatten();
    let phone_flags = crate::phone::PhoneFrameFlags {
        kb: components.focus().focused_takes_text(),
        searching: state.brush_settings.library.search_open || state.brush_settings.search_open,
        popup_open: state.popups.top_menu().is_some(),
        palette_history_expanded: state.panels.palettes_history_expanded(PanelSlot::Drawer(DrawerId::Phone)),
    };
    if state.phone.sync_snapshot(state.snapshot.as_ref(), &next, next_phone.as_ref(), phone_flags, now_ns, reduced_motion, |h| handoff_phone_menu_swipe(components, h)) {
        components.clear_double_click();
    }
    let prev = state.snapshot.clone();
    crate::phone::install_menu_page(state, components, prev.as_deref(), &next, next_phone.as_ref(), now_ns, reduced_motion);
    state.expansion.sync(next.panel_configuration.as_ref(), &next.layout.workspace.layout, now_ns, state.motion.reduced_motion());
    let _ = state.configuration_sliders.reconcile(next.acked_action_seq);
    let dialog = crate::dialogs::OpenDialog::of(&next);
    let vp = state.last_viewport;
    let single_pane = crate::overlays::presentation(Some(&next), state.layout.resolved.as_deref(), vp, layer_ui::Bounds { x: 0.0, y: 0.0, width: vp[0], height: vp[1] }, layer_ui::DialogRole::Editor).single_pane();
    let values = dialog.as_ref().map(|dialog| dialog.field_values(single_pane)).unwrap_or_default();
    let drafted = state.dialogs.sync(dialog.map_or((0, 0), |dialog| (dialog.page_key(single_pane), dialog.depth(single_pane))), values, components.focused_node(), CAPY_METRICS.typography.body.size);
    if let Some(node) = drafted.and_then(|item| crate::overlays::OverlayPart::Form(layer_ui_kit::components::form::FormPart {
        item, target: layer_ui_kit::components::form::FormTarget::Field }).node()) {
        components.focus_when_mounted(node);
    }
    if let Some(node) = crate::dialogs::search_focus(state.snapshot.as_deref(), &next, components.focused_node()) {
        components.focus_when_mounted(node);
    }
    state.dialogs.acknowledge(next.acked_action_seq, now_ns, |item| dialog.and_then(|d| d.card_keys(item)));
    let was_brush_page = state.snapshot.as_deref().and_then(|s| s.brush_settings.as_ref()).map(|v| v.page);
    let was_brush_open = state.snapshot.as_deref().and_then(|s| s.brush_settings.as_ref())
        .is_some_and(|v| v.available || v.page == layer_ui::LibraryPage::Library);
    let now_brush_page = next.brush_settings.as_ref().map(|v| v.page);
    let now_brush_open = next.brush_settings.as_ref()
        .is_some_and(|v| v.available || v.page == layer_ui::LibraryPage::Library);
    crate::brush_settings::sync(state, Some(&next), components.focused_node(), CAPY_METRICS.typography.body.size);
    crate::calibration::sync(state, Some(&next), components.focused_node(), CAPY_METRICS.typography.body.size);
    let prev_naming = crate::brush_settings::naming_node(state.snapshot.as_deref());
    let next_naming = crate::brush_settings::naming_node(Some(&next));
    reconcile_rename_focus(components, prev_naming, next_naming);
    if (!was_brush_open || was_brush_page != now_brush_page) && now_brush_open && next_naming.is_none()
        && let Some(node) = crate::brush_settings::initial_focus_node(Some(&next))
    {
        components.focus_when_mounted(node);
    }

    let prev_gallery_rename = state.gallery_rename.is_open().then(|| state.gallery_rename.node()).flatten();
    let next_gallery_rename = crate::gallery::sync_rename(state, &next.gallery, state.last_scale);
    if next_gallery_rename != prev_gallery_rename {
        if let Some(node) = next_gallery_rename {
            components.focus_when_mounted(node);
        } else if components.focused_node() == prev_gallery_rename {
            components.set_focus(None);
        }
    }

    let next_screen = next.gallery.screen;
    let motion = CAPY_METRICS.motion.shared_element();
    let layout_resolved = state.layout.resolved.clone();
    let fallback_resolved = layout_resolved.is_none().then(|| next.layout_input.resolve(state.last_viewport));
    let resolved = layout_resolved.as_deref().or(fallback_resolved.as_ref());

    if verdict != FlightVerdict::Ignore {
        let prev_screen = state.gallery_screen_last;
        (state.gallery_screen_last, state.gallery_last_ack) = (Some(next_screen), state.gallery_last_ack.max(next.acked_action_seq));
        if let Some(f) = next.gallery.flight.as_ref() { state.gallery_highest_flight = Some((f.serial, f.direction, f.phase)); }
        let has_open_tab = |snap: &UiSnapshot, key: layer_ui::gallery::DrawingKey| snap.gallery.items.iter().any(|i| matches!(i, layer_ui::gallery::GalleryItem::Drawing(d) if d.open_tab.is_some() && snap.gallery.key_for(&d.id) == Some(key)));
        let scroll_if_first = |state: &mut HostState, hero_key: u64| {
            if hero_key != 0 && next.gallery.items.first().and_then(|i| next.gallery.item_key(i)).map(layer_ui::gallery::DrawingKey::get) == Some(hero_key) && state.gallery_scroll.offset_y() > 0.0 { state.gallery_scroll.sync_offset(0.0, None); }
        };
        let retarget_close_items = |state: &mut HostState| {
            if state.screen_switch.has_layout_motion() && state.screen_switch.target() == ctk::ScreenTarget::Secondary
                && let Some(hero_key) = state.screen_switch.hero_key().filter(|&k| k != 0) && state.snapshot.as_deref().is_some_and(|p| p.gallery.items != next.gallery.items) && let Some(a) = state.gallery_flight
            {
                scroll_if_first(state, hero_key);
                state.screen_switch.retarget(gallery_tile_paper_rect(state, Some(&next), resolved, state.last_viewport, hero_key, false, false), a.canvas_bounds.hero_pose(a.presented.is_some()), now_ns, motion, |p, _| p);
                state.pending_full_redraw = true;
            }
        };
        let start_flight = |state: &mut HostState, components: &mut Components<CapyComponent>, f: &layer_ui::gallery::GalleryFlight, preserve: bool, cont: bool| {
            let (open, prev, live_fade) = (f.direction == Dir::Open, state.gallery_flight, matches!(f.target, Target::LiveCanvas));
            let same_close = !open && prev.is_some_and(|p| p.target == f.target);
            if open { components.clear_retired(&ComponentKey::Popups); }
            if !cont { state.retire_gallery_flight_serial(); }
            let key_val = (!live_fade).then(|| f.target.key()).flatten();
            let hero_key = key_val.map_or(0, layer_ui::gallery::DrawingKey::get);
            let cont_close = !open && !live_fade && same_close && cont && state.screen_switch.hero_key() == Some(hero_key);
            let picture_chosen = (!open && !live_fade && state.is_hidden_open_for(key_val)) || (cont_close && prev.is_some_and(|p| !p.capture_pending));
            let kept = prev.filter(|p| picture_chosen || (cont_close && p.presented.is_some()));
            let departing = (!open).then(|| state.snapshot.clone().filter(|_| state.closing_document.is_some())).flatten();
            let source = departing.as_deref().unwrap_or(&next);
            let clean_fallback = !open && !state.snapshot.as_deref().unwrap_or(&next).document.document_file.modified && !source.document.document_file.modified;
            let (presented, whole, pinned_thumb, retain_gen) = if live_fade { (None, None, None, 0) }
                else if let Some(p) = kept { (p.presented, p.whole.or(f.whole.filter(|_| !picture_chosen)), state.gallery_flight_thumb.clone(), p.retain_gen) }
                else if preserve && (open || same_close) && (open || (f.presented.is_none() && f.whole.is_none() && (cont || clean_fallback))) && let Some(p) = prev.filter(|p| p.presented.is_some() || p.whole.is_some()) {
                    (p.presented, p.whole, state.gallery_flight_thumb.clone(), p.retain_gen)
                } else {
                    let presented = if open { (!preserve || cont).then_some(f.presented).flatten() } else { f.presented };
                    let (whole, mut pinned) = if let Some(w) = f.whole { (Some(w), None) }
                        else if open && cont && state.gallery_flight_thumb.is_some() { (None, state.gallery_flight_thumb.clone()) }
                        else if presented.is_none() && let Some(k) = key_val { if open { let (t, _, p) = crate::gallery::item_picture(state, &next.gallery, k, false); (t, p) } else { resolve_close_fallback(state, &next.gallery, k, clean_fallback) } }
                        else { (None, None) };
                    if same_close && cont && pinned.is_none() && whole.is_none() { pinned = state.gallery_flight_thumb.clone(); }
                    let rg = crate::gallery::ActiveGalleryFlight::retain_gen_for(presented.is_some(), whole.is_some(), pinned.is_some(), next.gallery.texture_gen);
                    (presented, whole, pinned, rg)
                };
            let capture_pending = !open && !live_fade && !picture_chosen && (f.capture_pending || (presented.is_some() && whole.is_none()));
            state.gallery_flight = None;
            let use_live = !open || live_fade || key_val.is_some_and(|k| has_open_tab(&next, k) && state.snapshot.as_deref().is_some_and(|p| has_open_tab(p, k)));
            let bounds = kept.map_or_else(|| gallery_canvas_bounds(state, Some(source), resolved, state.last_viewport, state.last_scale, use_live), |p| p.canvas_bounds);
            let prev_cont = prev.filter(|_| cont && (open || same_close));
            let doc_aspect = kept.and_then(|p| p.doc_aspect)
                .or_else(|| f.canvas_size.or_else(|| active_document_size(state, Some(source))).filter(|&[w, h]| w > 0 && h > 0).map(|[w, h]| w as f32 / h as f32))
                .or_else(|| prev_cont.and_then(|p| p.doc_aspect));
            state.gallery_flight_thumb = pinned_thumb;
            state.gallery_flight = Some(crate::gallery::ActiveGalleryFlight {
                serial: Some(f.serial), dispatch_seq: f.dispatch_seq, presented, whole, capture_pending, clean_fallback,
                canvas_size: kept.and_then(|p| p.canvas_size).or(f.canvas_size).or_else(|| prev_cont.and_then(|p| p.canvas_size)),
                paper_color: kept.and_then(|p| p.paper_color).or(f.paper_color).or_else(|| prev_cont.and_then(|p| p.paper_color)), doc_aspect, retain_gen,
                ..crate::gallery::ActiveGalleryFlight::new(f.direction, Phase::Adopted, f.target, bounds)
            });
            let hero_pose = bounds.hero_pose(presented.is_some());
            if open {
                if cont && !live_fade && state.screen_switch.has_layout_motion() && state.screen_switch.target() == ctk::ScreenTarget::Primary {
                    state.screen_switch.rebind_open(hero_key, hero_pose, now_ns, motion);
                } else {
                    let element = (!live_fade).then(|| {
                        let ps = key_val.map_or(1.0, |k| components.press_scale_at(&ComponentKey::Gallery, ("gallery-item", layer_ui_kit::components::gallery::GalleryCardId::for_key(&next.gallery, k)), now_ns));
                        (hero_key, gallery_tile_paper_rect(state, Some(&next), resolved, state.last_viewport, hero_key, matches!(f.target, Target::FirstSlot(_)), true).map(|r| r.scale_about_center(ps)))
                    });
                    let chrome_ready = HostState::glass_prepared(&next);
                    state.screen_switch.begin_open(element, hero_pose, reduced_motion, chrome_ready, now_ns, motion);
                    state.screen_switch_turns = source.applied_quarter_turns;
                }
            } else {
                scroll_if_first(state, hero_key);
                let element = (!live_fade).then(|| (hero_key, gallery_tile_paper_rect(state, Some(&next), resolved, state.last_viewport, hero_key, false, false)));
                if cont && same_close && state.screen_switch.has_layout_motion() && state.screen_switch.target() == ctk::ScreenTarget::Secondary && state.screen_switch.hero_key() == (!live_fade).then_some(hero_key) {
                    if let Some((_, tile_rect)) = element { state.screen_switch.retarget(tile_rect, hero_pose, now_ns, motion, |p, _| p); }
                } else {
                    state.screen_switch.begin_close(element, hero_pose, reduced_motion || prev.is_some_and(|p| cont && p.reduced), now_ns, motion);
                    state.screen_switch_turns = source.applied_quarter_turns;
                    if capture_pending && presented.is_none() { state.screen_switch.await_close_hero(); }
                }
            }
            state.pending_full_redraw = true;
        };

        let f_full = next.gallery.flight.as_ref().filter(|f| f.serial > state.consumed_gallery_flight_serial);
        match verdict {
            FlightVerdict::Ignore => {}
            FlightVerdict::End => {
                state.retire_gallery_flight_serial();
                if let Some(f) = next.gallery.flight.as_ref().filter(|f| f.phase != Phase::Pending) { state.consumed_gallery_flight_serial = state.consumed_gallery_flight_serial.max(f.serial); }
                state.clear_gallery_flight();
                let target = if next_screen == ScreenMode::Canvas { ctk::ScreenTarget::Primary } else { ctk::ScreenTarget::Secondary };
                if state.screen_switch.is_animating() || state.screen_switch.target() != target || prev_screen != Some(next_screen) { state.pending_full_redraw = true; }
                state.screen_switch.settle(target);
            }
            FlightVerdict::Supersede(_) => if let Some(f) = f_full { start_flight(state, components, f, false, false); },
            FlightVerdict::Reverse => match f_full.filter(|f| f.phase == Phase::Adopted) {
                Some(f) => start_flight(state, components, f, true, false),
                None => {
                    state.retire_gallery_flight_serial();
                    if let Some(f) = next.gallery.flight.as_ref() { state.consumed_gallery_flight_serial = state.consumed_gallery_flight_serial.max(f.serial); }
                    let (key, canvas) = (state.gallery_flight.and_then(|f| f.key()).map_or(0, layer_ui::gallery::DrawingKey::get), state.gallery_flight.map_or_else(|| ctk::HeroPose::from(Rect::from_size(state.last_viewport)), |f| f.canvas_bounds.hero_pose(f.presented.is_some())));
                    if let Some(a) = state.gallery_flight.as_mut() { (a.serial, a.dispatch_seq, a.direction, a.phase, a.capture_pending) = (None, None, Dir::Close, Phase::Adopted, false); }
                    state.screen_switch.begin_close(Some((key, gallery_tile_paper_rect(state, Some(&next), resolved, state.last_viewport, key, false, true))), canvas, reduced_motion, now_ns, motion);
                    state.pending_full_redraw = true;
                }
            },
            FlightVerdict::Keep => match f_full {
                None => retarget_close_items(state),
                Some(f) if f.phase == Phase::Pending => if let Some(a) = state.gallery_flight.as_mut() {
                    (a.serial, a.paper_color, a.canvas_size) = (Some(f.serial), f.paper_color.or(a.paper_color), f.canvas_size.or(a.canvas_size));
                    if f.target != a.target { a.target = f.target; if let Some(k) = f.target.key() { state.screen_switch.rebind_open(k.get(), a.canvas_bounds.hero_pose(a.presented.is_some()), now_ns, motion); state.pending_full_redraw = true; } }
                },
                Some(f) if state.gallery_flight.is_some_and(|a| a.phase == Phase::Pending) => start_flight(state, components, f, true, true),
                Some(f) if f.direction == Dir::Open => if state.screen_switch.is_animating() && state.screen_switch.target() == ctk::ScreenTarget::Primary {
                    let prev_flight = state.snapshot.as_deref().and_then(|p| p.gallery.flight.as_ref()).filter(|p| p.serial == f.serial);
                    let edge = state.gallery_flight.is_some_and(|a| a.serial == Some(f.serial))
                        && prev_flight.map_or(f.ready || f.interrupted, |p| p.ready != f.ready || p.interrupted != f.interrupted);
                    if edge { state.pending_full_redraw = true; }
                    let same_geometry = state.snapshot.as_deref().is_none_or(|p| {
                        p.geometry_epoch == next.geometry_epoch && p.applied_quarter_turns == next.applied_quarter_turns
                    });
                    if same_geometry && state.screen_switch.has_layout_motion() && (f.ready || state.snapshot.as_deref().is_some_and(|p| p.camera != next.camera)) {
                        let bounds = gallery_canvas_bounds(state, Some(&next), resolved, state.last_viewport, state.last_scale, true);
                        let has_presented = state.gallery_flight.is_some_and(|a| a.presented.is_some());
                        if let Some(a) = state.gallery_flight.as_mut() { a.canvas_bounds = bounds; }
                        state.screen_switch.retarget_open_canvas(bounds.hero_pose(has_presented), now_ns, motion);
                        state.pending_full_redraw = true;
                    }
                },
                Some(f) => if state.screen_switch.has_layout_motion() && state.screen_switch.target() == ctk::ScreenTarget::Secondary {
                    let (mut redraw, mut hero_ready, mut resolve_empty) = (false, false, None);
                    if let Some(a) = state.gallery_flight.as_mut() {
                        a.paper_color = f.paper_color.or(a.paper_color);
                        if (a.capture_pending || (a.presented.is_none() && a.whole.is_none())) && let Some(tex) = f.whole && a.whole != Some(tex) {
                            (a.whole, state.gallery_flight_thumb, redraw) = (Some(tex), None, true);
                            if a.presented.is_none() { a.retain_gen = next.gallery.texture_gen; }
                        }
                        if a.capture_pending && !f.capture_pending && (a.presented.is_none() || a.whole.is_some()) { (a.capture_pending, hero_ready, redraw) = (false, true, true); if a.presented.is_none() && a.whole.is_none() && a.clean_fallback { resolve_empty = a.key(); } }
                    }
                    if let Some(k) = resolve_empty {
                        let (tex, thumb) = resolve_close_fallback(state, &next.gallery, k, true);
                        if thumb.is_some() { state.gallery_flight_thumb = thumb; }
                        if let Some(a) = state.gallery_flight.as_mut() { if tex.is_some() { a.whole = tex; } a.retain_gen = crate::gallery::ActiveGalleryFlight::retain_gen_for(false, a.whole.is_some(), state.gallery_flight_thumb.is_some(), next.gallery.texture_gen); }
                    }
                    if hero_ready { state.screen_switch.note_close_hero_ready(now_ns); }
                    state.pending_full_redraw |= redraw;
                    retarget_close_items(state);
                },
            },
        }
    }

    if HostState::glass_prepared(&next) { state.screen_switch.note_chrome_ready(now_ns); }
    let stale = !is_active_menu_valid(state, components.mounts(), &next, false);
    if stale {
        let mut out = ctk::WindowOutcome::default();
        close_menu_in(components, state, now_ns, &mut out);
    }

    let previous = state.snapshot.replace(next);
    let refreshed = !stale && crate::overlays::refresh_active_menu(state, previous.as_deref(), None);
    snap_changed || reconciled || panels_rec || stale || refreshed
}

#[derive(Clone, Copy)]
pub(crate) enum RepaintScope {
    Panel(Panel),
    Owner(ComponentKey),
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_scene_inner(
    state: &mut HostState, components: &mut Components<CapyComponent>, damage: &mut PodDamageTracker,
    viewport: [f32; 2], scale: f32, theme: CapyTheme, now_ns: u64,
    mut inventory: Option<&mut WorkspaceInventory>, repaint_scope: Option<RepaintScope>,
) -> BuiltScene {
    let (viewport, scale) = ([viewport[0].max(1.0), viewport[1].max(1.0)], scale.max(0.5));
    let repaint = repaint_scope.filter(|_| viewport == state.last_viewport && scale == state.last_scale
        && !state.pending_full_redraw && !state.is_animating(components) && !state.screen_switch.is_animating() && inventory.is_none()
        && state.layout.resolved.is_some()
        && (state.layout.header_geometry.is_some() || state.layout.resolved.as_ref().is_some_and(|r| r.phone.is_some())));
    let (prev_viewport, prev_scale) = (state.last_viewport, state.last_scale);
    (state.last_viewport, state.last_scale) = (viewport, scale);
    let chrome = state.window_chrome.chrome();
    let mut assembly = SceneAssembly::new(
        state.allocator.build_tree(), viewport, scale, chrome.outer_corner_radius, components.corner_curve(),
    );
    let mut output = PanelRenderOutput::default();

    let mut snapshot = state.snapshot.clone();
    let (mut motion_settled, snapshot_missing) = (false, snapshot.is_none());
    let edge_move = snapshot.as_deref().and_then(|_| state.workspace.advance_edge(now_ns, viewport, &state.layout.tabs));
    let opt_layout = state.workspace.optimistic_layout().cloned();
    let pre_resolved = repaint.is_none().then(|| snapshot.as_ref().map(|snap| {
        state.workspace.divider_resolver().unwrap_or(&snap.layout_input)
            .with_layout(opt_layout.as_ref().unwrap_or(&**snap.layout_input))
            .with_phone_insets(crate::phone::window_insets(state), viewport).resolve(viewport)
    })).flatten();
    let flight_resolved = if repaint.is_some() { state.layout.resolved.as_deref() } else { pre_resolved.as_ref() };
    let gallery_phone = flight_resolved.is_some_and(|r| r.phone.is_some());
    let motion_tokens = CAPY_METRICS.motion.shared_element();
    let turn_changed = state.layout.snapshot.as_deref().zip(snapshot.as_deref()).is_some_and(|(p, n)| {
        p.geometry_epoch != n.geometry_epoch || p.applied_quarter_turns != n.applied_quarter_turns
    });
    let layout_changed = state.layout.resolved.as_deref().zip(flight_resolved).is_some_and(|(p, n)| {
        p.work_area != n.work_area || p.phone.as_ref().map(|x| x.landscape) != n.phone.as_ref().map(|x| x.landscape)
    });
    if (viewport != prev_viewport || scale != prev_scale || turn_changed || layout_changed)
        && state.screen_switch.is_animating()
    {
        let next_turns = snapshot.as_deref().map(|s| s.applied_quarter_turns);
        let turn_quarters = next_turns.map_or(0, |next| u32::from(next.wrapping_sub(state.screen_switch_turns) % 4));
        let hero_key = state.screen_switch.hero_key().unwrap_or(0);
        let use_live = snapshot.as_deref().is_some_and(|s| state.pending_open().is_none_or(|o| s.gallery.active_key() == o.key()));
        let bounds = gallery_canvas_bounds(state, snapshot.as_deref(), flight_resolved, viewport, scale, use_live);
        let fallback_slot_zero = state.gallery_flight.is_some_and(|f| matches!(f.target, layer_ui::gallery::GalleryFlightTarget::FirstSlot(_)));
        let tile_rect = gallery_tile_paper_rect(state, snapshot.as_deref(), flight_resolved, viewport, hero_key, fallback_slot_zero, false);
        let prev_flight = state.gallery_flight;
        let dropped_presented = (turn_quarters != 0 || viewport != prev_viewport)
            && prev_flight.is_some_and(|f| f.presented.is_some());
        if let Some(mut flight) = state.gallery_flight {
            if dropped_presented {
                if flight.whole.is_none()
                    && let (Some(snap), Some(key)) = (snapshot.as_deref(), flight.key())
                {
                    let (tex, thumb) = resolve_close_fallback(state, &snap.gallery, key, flight.clean_fallback);
                    if tex.is_some() {
                        flight.whole = tex;
                        if thumb.is_some() {
                            state.gallery_flight_thumb = thumb;
                        }
                    }
                }
                flight.presented = None;
            }
            flight.canvas_bounds = bounds;
            state.gallery_flight = Some(flight);
        }
        let has_presented = state.gallery_flight.is_some_and(|f| f.presented.is_some());
        state.screen_switch.retarget(
            tile_rect,
            bounds.hero_pose(has_presented),
            now_ns,
            motion_tokens,
            |pose, prev_progress| {
                let pose = if dropped_presented && let Some(prev) = prev_flight {
                    presented_to_whole_pose(pose, prev.canvas_bounds, prev.whole.is_some(), prev_progress)
                } else {
                    pose
                };
                pose.turn_quarters(prev_viewport, viewport, prev_scale / scale, turn_quarters)
            },
        );
        if let Some(next) = next_turns {
            state.screen_switch_turns = next;
        }
    }
    let glass_prepared = !theme.uses_glass() || snapshot.as_deref().is_some_and(|s| s.glass_prepared);
    let switch_was_animating = state.screen_switch.is_animating();
    let (release_primary, interrupt_primary) = state.gallery_flight
        .filter(|a| a.direction == layer_ui::gallery::GalleryFlightDirection::Open)
        .map_or((true, false), |a| {
            snapshot.as_deref().and_then(|s| s.gallery.flight.as_ref())
                .filter(|f| f.direction == layer_ui::gallery::GalleryFlightDirection::Open && f.phase == layer_ui::gallery::GalleryFlightPhase::Adopted && a.serial == Some(f.serial))
                .map_or((false, false), |f| (f.ready, f.interrupted))
        });
    let switch_sample = state.screen_switch.advance(now_ns, motion_tokens, release_primary, interrupt_primary);
    if !switch_sample.active {
        state.settle_gallery_flight();
        motion_settled |= switch_was_animating;
    }
    if !switch_sample.active && let Some(closing) = state.closing_document.take() {
        state.snapshot = Some(closing.latest);
        snapshot.clone_from(&state.snapshot);
        motion_settled = true;
    }
    let captured_owner = components.pointer_owner();
    let painted_while_captured = |captured: bool, presence| match presence {
        ctk::Presence::Hidden if captured => ctk::Presence::Inert,
        presence => presence,
    };
    let gallery = painted_while_captured(captured_owner == Some(ComponentKey::Gallery), switch_sample.presence(ctk::ScreenTarget::Secondary));
    let canvas_chrome = painted_while_captured(
        matches!(
            captured_owner,
            Some(
                ComponentKey::Header
                    | ComponentKey::Phone
                    | ComponentKey::PhoneSliders
                    | ComponentKey::Workspace
                    | ComponentKey::Group(..)
                    | ComponentKey::Drawer(..)
                    | ComponentKey::Panel(..)
                    | ComponentKey::BrushSettings
            )
        ),
        switch_sample.presence(ctk::ScreenTarget::Primary),
    );
    let gallery_effect = assembly.effects.push(Some(EffectId::ROOT), switch_sample.secondary_opacity);
    let canvas_chrome_effect = if switch_sample.primary_chrome_opacity < 1.0 {
        assembly.effects.push(Some(EffectId::ROOT), switch_sample.primary_chrome_opacity)
    } else {
        EffectId::ROOT
    };
    let hero_frame = switch_sample
        .hero_pose()
        .filter(|_| switch_sample.hero_opacity > 0.0)
        .map(|pose| (pose, switch_sample.hero_radius));
    let hero_progress = switch_sample.hero_progress;
    let hero_doc_aspect = active_document_size(state, snapshot.as_deref())
        .map(|[w, h]| w as f32 / h as f32)
        .or_else(|| state.gallery_flight.and_then(|f| f.doc_aspect));
    let hero_effect = assembly.effects.push(Some(EffectId::ROOT), switch_sample.hero_opacity);
    let hero_backing = switch_sample.hide_live_canvas.then(|| {
        let hero_key = switch_sample.hero_key.and_then(layer_ui::gallery::DrawingKey::new);
        let snap_ref = snapshot.as_deref();
        state.gallery_flight.and_then(|f| f.paper_color)
            .or_else(|| snap_ref.filter(|_| state.pending_open().is_none()).and_then(|s| s.gallery.active_paper_color))
            .or_else(|| hero_key.and_then(|k| snap_ref?.gallery.paper_color(k)))
            .map_or(theme.gallery_tokens().preview_paper, ctk_scene::Color)
    });
    let gallery_hidden_hero_index = (switch_sample.active && switch_sample.hides_tile && hero_frame.is_some())
        .then(|| hero_item_index(&snapshot.as_deref()?.gallery, switch_sample.hero_key?))
        .flatten();
    let zen_target = if snapshot.as_ref().is_some_and(|s| s.layout.workspace.zen_mode) { 0.0 } else { 1.0 };
    let zen_was_animating = !state.zen_fade.is_empty();
    let reduced = state.motion.reduced_motion();
    if reduced {
        state.zen_fade.clear();
        state.gallery_sidebar_tween.clear();
    }
    state.zen_fade.step(now_ns);
    state.gallery_sidebar_tween.step(now_ns);
    state.popups.step_motion(now_ns);
    let zen_opacity = state.zen_fade.sample(&(), zen_target, now_ns);
    state.zen_opacity = zen_opacity;
    let zen_hidden = zen_opacity == 0.0;
    let zen_fading = !state.zen_fade.is_empty();
    if zen_was_animating && !zen_fading { motion_settled = true; }
    let gallery_has_sidebar = snapshot.as_deref().is_some_and(|s| !s.gallery.sidebar.is_empty());
    let gallery_sidebar_open = if gallery_phone {
        gallery_has_sidebar && state.gallery_phone_sidebar_open
    } else {
        snapshot.as_deref().is_some_and(|s| !s.settings.settings.gallery_sidebar_hidden)
    };
    let sidebar_target = if gallery_sidebar_open { 1.0 } else { 0.0 };
    let observed = (gallery_phone, gallery_sidebar_open);
    if state.gallery_sidebar_open != Some(observed) {
        let slide = Transition::new(AnimProp::Translation, CAPY_METRICS.motion.ease_out, CAPY_METRICS.motion.slide_sheet);
        if gallery != ctk::Presence::Hidden && state.gallery_sidebar_open.is_some_and(|(phone, _)| phone == gallery_phone) {
            state.gallery_sidebar_tween.set_target((), sidebar_target, 1.0 - sidebar_target, slide, now_ns, reduced);
        } else {
            state.gallery_sidebar_tween.clear();
        }
        state.gallery_sidebar_open = Some(observed);
    }
    let gallery_sidebar_slide = state.gallery_sidebar_tween.sample_at(&(), sidebar_target, now_ns);
    let gallery_sidebar_fits = gallery_phone || (gallery_has_sidebar && viewport[0] >= layer_ui_kit::metrics::gallery::SIDEBAR_MIN_VIEWPORT_WIDTH);
    let gallery_sidebar_progress = if gallery_sidebar_fits { gallery_sidebar_slide } else { 0.0 };
    let gallery_chrome_progress = if gallery_phone { 1.0 } else { gallery_sidebar_slide };
    state.gallery_sidebar_progress = gallery_sidebar_progress;
    let saved_sidebar_width = layer_ui::gallery::sidebar_width(snapshot.as_deref().and_then(|s| s.settings.settings.gallery_sidebar_width));
    ctk::DirectDrag::reconcile_slot(&mut state.gallery_sidebar_resize, now_ns, snapshot.as_deref().map_or(0, |s| s.acked_action_seq));
    let gallery_sidebar_width = state.gallery_sidebar_resize.as_ref().map_or(saved_sidebar_width, crate::gallery::SidebarResize::width);
    state.gallery_sidebar_width = gallery_sidebar_width;
    let zen_effect = assembly.effects.push(Some(canvas_chrome_effect), zen_opacity);
    let launch_was_covering = state.launch.covers();
    let launch = state.launch.frame(&CAPY_METRICS.motion, now_ns, reduced);
    motion_settled |= launch_was_covering && !state.launch.covers();
    let launch_effect = assembly.effects.push(Some(EffectId::ROOT), launch.map_or(0.0, |frame| frame.opacity));
    let launch = launch.map(|frame| (launch_effect, frame));
    let launch_opaque = launch.is_some_and(|(_, frame)| frame.takes_input && frame.opacity >= 1.0);
    let startup_backdrop = snapshot.as_deref().is_some_and(|s| s.startup_backdrop)
        && !switch_sample.active
        && !switch_sample.hide_live_canvas
        && switch_sample.secondary_opacity < 1.0
        && !launch_opaque;
    let transition_backdrop_fill = startup_backdrop || (switch_sample.hide_live_canvas && switch_sample.secondary_opacity < 1.0);
    let transition_backdrop = if switch_sample.active
        && (switch_sample.target == ctk::ScreenTarget::Secondary || state.pending_open().is_some())
        && captured_owner != Some(ComponentKey::Gallery)
    {
        ctk::Presence::Live
    } else if transition_backdrop_fill {
        ctk::Presence::Inert
    } else {
        ctk::Presence::Hidden
    };
    if let Some(snap) = snapshot.as_deref() {
        crate::host::sync_brush_loading_notice_in(state, components, snap, false, now_ns);
    }
    damage.begin_frame();

    if state.popups.open_menu_key().is_some() && state.layout.theme.as_ref() != Some(&theme) {
        crate::overlays::refresh_active_menu(state, None, Some(&theme));
    }
    let (dark, colors_fp) = (theme.palette.dark, theme.colors_fingerprint());
    components.sync_transition_theme(colors_fp);
    let (mut header_geom, mut resolved_owned, mut optimistic_sdr) = (None, None, None);
    let was_phone = state.layout.resolved.as_ref().map(|r| r.phone.is_some());

    let phone_flags = crate::phone::PhoneFrameFlags {
        kb: components.focus().focused_takes_text(),
        searching: state.brush_settings.library.search_open || state.brush_settings.search_open,
        popup_open: state.popups.top_menu().is_some(),
        palette_history_expanded: state.panels.palettes_history_expanded(PanelSlot::Drawer(DrawerId::Phone)),
    };
    let mut bridges = Default::default();
    let mut phone_sheet_progress = 0.0f32;
    let scene_keys = if let (Some(_), Some(snap)) = (repaint, snapshot.as_ref()) {
        header_geom = state.layout.header_geometry.clone();
        resolved_owned = state.layout.resolved.clone();
        bridges = state.layout.bridges.clone();
        optimistic_sdr = state.panels.optimistic_sdr();
        let phone = resolved_owned.as_deref().and_then(|r| r.phone.as_ref());
        let (sp, ps, tap_reset) = state.phone.step_frame(Some(snap), phone, phone_flags, now_ns, reduced, |h| handoff_phone_menu_swipe(components, h));
        if tap_reset { components.clear_double_click(); }
        phone_sheet_progress = sp;
        motion_settled |= ps;
        scene_component_keys(state, snap, resolved_owned.as_deref().unwrap())
    } else if let Some(snap) = snapshot.as_ref() {
        let effective = opt_layout.as_ref().unwrap_or(&**snap.layout_input);
        let mut resolved = pre_resolved.expect("resolved layout");
        if resolved.phone.is_none() {
            header_geom = Some(Arc::new(resolve_header_geometry_with_order(
                snap, viewport[0], chrome, &theme.metrics, Some(&state.system_status), state.window_control_order,
            )));
            let previous = state.layout.snapshot.as_ref().filter(|s| s.layout.workspace_id == snap.layout.workspace_id)
                .and(state.layout.resolved.as_deref());
            state.workspace.interpolate_layout(previous, &mut resolved, effective, now_ns, reduced, snap.acked_action_seq);
            let (presented, contours) = workspace::presented_bridges(&state.workspace, snap, resolved, &mut state.panel_vectors, scale);
            resolved = presented;
            bridges = Arc::new(contours);
            let old_bubbles: Vec<_> = state.bubbles.interaction.motion_ids().collect();
            state.bubbles.interaction.set_work_area(crate::bubbles::bubble_work_area(Some(snap), Some(&resolved), viewport));
            state.bubbles.interaction.step_layout_motion(&snap.bubbles, &snap.bubble_placements, snap.acked_action_seq, &snap.faded_bubbles, now_ns, reduced);
            motion_settled |= old_bubbles.iter().any(|old| state.bubbles.interaction.motion_ids().all(|cur| cur != *old));
        }
        if let Some(inv) = inventory.as_deref_mut() {
            let w = resolved.work_area;
            (inv.viewport, inv.scale, inv.work_area) = (viewport, scale, [w.x, w.y, w.width, w.height]);
        }
        motion_settled |= settle_drawer_transitions(state, now_ns);
        motion_settled |= state.expansion.settle(now_ns);
        if resolved.phone.is_some()
            && state.phone.sheet.active() != crate::phone::active_sheet_in(snap)
        {
            state.phone.sheet.sync_snapshot(state.snapshot.as_ref(), snap, resolved.phone.as_ref(), phone_flags, false, now_ns, reduced);
        } else if resolved.phone.is_none() && (state.phone.sheet.is_open() || state.phone.sheet.retiring_kind().is_some()) {
            state.phone.sheet.sync_snapshot(state.snapshot.as_ref(), snap, None, phone_flags, false, now_ns, reduced);
        }
        let (sp, ps, tap_reset) = state.phone.step_frame(Some(snap), resolved.phone.as_ref(), phone_flags, now_ns, reduced, |h| handoff_phone_menu_swipe(components, h));
        if tap_reset { components.clear_double_click(); }
        phone_sheet_progress = sp;
        motion_settled |= ps;
        let keys = scene_component_keys(state, snap, &resolved);
        optimistic_sdr = state.panels.optimistic_sdr();
        resolved_owned = Some(Arc::new(resolved));
        keys
    } else {
        static_component_keys()
    };

    const POLICY_RAIL_REVEAL_HERO_OPACITY: f32 = 0.05;
    let is_phone = resolved_owned.as_deref().is_some_and(|r| r.phone.is_some());
    let on_gallery = snapshot.as_deref().is_some_and(|s| s.gallery.screen == layer_ui::gallery::ScreenMode::Gallery);
    let on_canvas = snapshot.as_deref().is_some_and(|s| s.gallery.screen == layer_ui::gallery::ScreenMode::Canvas);
    let reveal_uncovers_rails = is_phone && theme.uses_glass() && !reduced
        && state.gallery_flight.is_none_or(|f| f.presented.is_none())
        && switch_sample.target == ctk::ScreenTarget::Primary && switch_sample.show_primary
        && !switch_sample.has_layout_motion() && !switch_sample.hide_live_canvas
        && switch_sample.hero_opacity <= POLICY_RAIL_REVEAL_HERO_OPACITY;
    let rail_covering = on_gallery || state.pending_open().is_some() || (switch_sample.active && !reveal_uncovers_rails)
        || launch.is_some();
    let rail_ready = on_canvas && !rail_covering && switch_sample.target == ctk::ScreenTarget::Primary && glass_prepared;
    motion_settled |= state.phone.rail_reveal.sync(rail_covering, rail_ready, now_ns, reduced || !is_phone, CAPY_METRICS.motion.popup());

    let mut unmount_out = ctk::WindowOutcome::default();
    let (unmount_upd, unmount_tr) = {
        let mut ev_ctx = CapyEventCtx::new(state, &[], components.focused_node(), now_ns);
        components.sync_order_with_ctx(&scene_keys, &mut ev_ctx, now_ns, CapyComponent::from_key)
    };
    state.apply_capture_transition(unmount_tr, None, &mut unmount_out);
    state.apply_update(components, unmount_upd, &mut unmount_out);
    state.parts_builder.retain_live(components.mounts());
    let prev_rename = state.panels.inline_rename_focus_node();
    let preferred_rename_mount = components.focused_owner()
        .and_then(|key| components.mounts().get(&key));
    let effective_layout = snapshot.as_deref().map(|s| opt_layout.as_ref().unwrap_or(&**s.layout_input));
    let drawers: Arc<[crate::drawers::PresentedDrawer]> = if repaint.is_some() { state.layout.drawers.clone() } else {
        crate::drawers::presented_drawers(state, snapshot.as_deref(), effective_layout, viewport, scale, now_ns).into()
    };
    state.panels.sync_mounts(
        components.mounts(), &scene_keys, snapshot.as_deref(), scale, preferred_rename_mount,
    );
    reconcile_rename_focus(components, prev_rename, state.panels.inline_rename_focus_node());
    if state.popups.is_opener_stale(components.mounts()) {
        close_menu_in(components, state, now_ns, &mut unmount_out);
    }

    let settings_bar_measure = snapshot.as_deref().and_then(|snap| {
        let bar = snap.bar_view(layer_ui::CanvasBarSlot::Settings)?;
        let m = &theme.metrics;
        let key = (
            bar.context,
            [m.typography.label.size.to_bits(), m.control_height.to_bits(), m.icon.md.to_bits(), m.spacing.md.to_bits()],
        );
        let measure = if let Some((cached_key, cached)) = &state.reports.settings_bar_cache && *cached_key == key {
            cached.clone()
        } else {
            let measured = layer_ui_kit::components::header::canvas_bar_measure(bar, &theme, &snap.settings.localization);
            state.reports.settings_bar_cache = Some((key, measured.clone()));
            measured
        };
        Some(layer_ui::UiAction::MeasureCanvasBar { measure })
    });

    let settings_bar_fallback = snapshot.as_deref().and_then(|snap| {
        let bar = snap.bar_view(layer_ui::CanvasBarSlot::Settings)?;
        let pres = snap.bar_presentation(layer_ui::CanvasBarSlot::Settings);
        if pres.is_some_and(|p| p.suppressed) || (pres.is_some_and(|p| p.context == bar.context && p.layout.is_some()) && snap.settings_bar_fit.is_some()) { return None; }
        let resolved = resolved_owned.as_deref()?;
        let (_, measure) = state.reports.settings_bar_cache.as_ref().filter(|((ctx, _), _)| *ctx == bar.context)?;
        let compact_hash = resolved.compact_edges.iter().fold(0u64, |h, s| {
            let b = |r: layer_ui::Bounds| [r.x.to_bits(), r.y.to_bits(), r.width.to_bits(), r.height.to_bits()];
            s.toolbars.iter().fold(hash_key((h, s.edge as u8, b(s.band))), |h, t| hash_key((h, b(*t))))
        });
        let area = resolved.phone.as_ref().map_or(resolved.work_area, |p| p.bar_area());
        let key = (bar.context, [area.x.to_bits(), area.y.to_bits(), area.width.to_bits(),
            area.height.to_bits(), resolved.status.y.to_bits(), resolved.status.height.to_bits()], resolved.phone.is_some(), resolved.settings_bar_position, compact_hash);
        if state.reports.settings_bar_pending.as_ref().is_none_or(|(k, _)| *k != key) {
            state.reports.settings_bar_pending = Some((key, layer_ui::place_settings_bar(bar, measure, resolved)));
        }
        let (layout, fit) = &state.reports.settings_bar_pending.as_ref()?.1;
        Some((layer_ui_kit::bounds_to_rect(layout.bounds), fit.clone()))
    });
    let brush_loading_bar = snapshot
        .as_deref()
        .zip(state.brush_loading_notice.shown())
        .zip(resolved_owned.as_deref())
        .map(|((snap, loading), resolved)| {
            let text = snap.settings.localization.text(loading.label);
            let size = layer_ui_kit::components::header::brush_loading_bar_size(&text, &theme, loading.progress.is_some());
            let rect = layer_ui_kit::bounds_to_rect(layer_ui::place_settings_bar_box(size, resolved));
            (rect, loading)
        });
    let settings_bar = if brush_loading_bar.is_some() {
        None
    } else {
        snapshot.as_deref().and_then(|snap| {
            let bar = snap.bar_view(layer_ui::CanvasBarSlot::Settings)?;
            let pres = snap.bar_presentation(layer_ui::CanvasBarSlot::Settings);
            if pres.is_some_and(|p| p.suppressed) { return None; }
            pres.filter(|p| p.context == bar.context).and_then(|p| p.layout)
                .zip(snap.settings_bar_fit.as_ref().as_ref())
                .map(|(layout, fit)| (layer_ui_kit::bounds_to_rect(layout.bounds), fit))
                .or_else(|| settings_bar_fallback.as_ref().map(|(rect, fit)| (*rect, fit)))
        })
    };
    let workspace_drag = state.workspace.is_item_dragging() || snapshot.as_deref().is_some_and(|s| s.workspace_update.drag.is_some());
    let reduced = state.motion.reduced_motion();
    let settings_bar_stays_in_zen = snapshot.as_deref().and_then(|snap| snap.bar_view(layer_ui::CanvasBarSlot::Settings)).is_some_and(layer_ui::CanvasBarView::stays_in_zen);
    let settings_bar_zen_hidden = zen_hidden && !settings_bar_stays_in_zen;
    if let (Some((rect, _)), Some(resolved)) = (settings_bar, resolved_owned.as_deref())
        && resolved.phone.is_none()
        && !settings_bar_zen_hidden
    {
        let acked_seq = snapshot.as_deref().map_or(0, |s| s.acked_action_seq);
        let bar = snapshot.as_deref().and_then(|snap| snap.bar_view(layer_ui::CanvasBarSlot::Settings));
        let measure = state.reports.settings_bar_cache.as_ref().filter(|((context, _), _)| bar.is_some_and(|bar| bar.context == *context));
        let place = |slot| measure.zip(bar).map(|((_, measure), bar)| layer_ui::place_settings_bar_at(bar, measure, resolved, slot).0.bounds).map(|b| [b.x, b.y]);
        let area = layer_ui_kit::bounds_to_rect(layer_ui::settings_bar_slot_area(resolved));
        state.settings_bar_motion.sync_layout((resolved.settings_bar_position, rect), area, place, acked_seq, workspace_drag, now_ns, reduced);
    } else {
        state.settings_bar_motion.clear();
    }
    let command_bar_origin = snapshot.as_deref().and_then(|s| s.bar_view(layer_ui::CanvasBarSlot::Command)
        .and_then(|b| s.bar_presentation(layer_ui::CanvasBarSlot::Command).filter(|p| !p.suppressed && p.context == b.context)?.layout)
        .map(|l| [l.bounds.x, l.bounds.y]));
    state.command_bar_settle.sync_drop(command_bar_origin, workspace_drag, now_ns, reduced);
    if let Some((rect, fit)) = settings_bar {
        state.set_bar_more_rect(layer_ui::CanvasBarSlot::Settings, Some(layer_ui_kit::bounds_to_rect(fit.more).translate(rect.x, rect.y)));
    }
    for slot in [layer_ui::CanvasBarSlot::Command, layer_ui::CanvasBarSlot::Settings] {
        if snapshot.as_deref().and_then(|s| s.bar_view(slot)).is_none() {
            state.set_bar_more_rect(slot, None);
        }
    }

    let expansion = if repaint.is_some() { state.layout.expansion.clone() } else {
        effective_layout.and_then(|layout| state.expansion.presented(layout, &theme, viewport, now_ns))
    };
    let mut splice_moved = Vec::new();
    if components.has_capture() {
        if let Some(resolved) = resolved_owned.as_deref().or(state.layout.resolved.as_deref())
            && let Some(snap) = snapshot.as_deref()
        {
            for g in &resolved.groups {
                let tr = workspace::group_translation_for(g, &state.workspace, snap);
                let key = ComponentKey::Group(g.id);
                if tr != components.rest_translation(&key).unwrap_or([0.0, 0.0]) {
                    splice_moved.push(key);
                }
            }
        }
        if let Some(snap) = snapshot.as_deref() {
            for b in snap.bubbles.iter() {
                let key = ComponentKey::Bubble(b.view.id);
                let center = state.bubbles.interaction.placement_for(b.view.id, &snap.bubble_placements).center;
                if center != components.rest_translation(&key).unwrap_or([0.0, 0.0]) {
                    splice_moved.push(key);
                }
            }
        }
    }
    let workspace_name_face = snapshot
        .as_deref()
        .zip(resolved_owned.as_deref().and_then(|r| r.phone.as_ref()))
        .and_then(|(snap, phone)| state.phone.workspace_name_bar_face(snap, phone, &theme));
    let live_face = workspace_name_face
        .or_else(|| brush_loading_bar.map(|(rect, loading)| crate::host::SettingsBarFace::Loading { rect, loading }))
        .or_else(|| snapshot.clone().zip(settings_bar).map(|(snapshot, (rect, fit))| crate::host::SettingsBarFace::Settings { snapshot, rect, fit: fit.clone() }));
    state.settings_bar_morph.sync(live_face, layer_ui_kit::CAPY_METRICS.motion.popup(), reduced, now_ns);
    let settings_bar_rect = state.settings_bar_morph.bounds();
    let phone_settings_bar_opacity = if let Some(phone) = resolved_owned.as_deref().and_then(|r| r.phone.as_ref()) {
        let covered = settings_bar_rect.is_some_and(|rect| {
            state.phone.sheet.current_visible_bounds(phone, phone_flags.kb, &theme, now_ns).is_some_and(|sheet| {
                phone.filter_try_covered_by_sheet(sheet, layer_ui_kit::rect_to_bounds(rect))
            })
        });
        if covered || !phone.landscape { (1.0 - phone_sheet_progress).clamp(0.0, 1.0) } else { 1.0 }
    } else {
        1.0
    };
    let phone_sliders_sheet_effect = assembly.effects.push(Some(zen_effect), (1.0 - phone_sheet_progress).clamp(0.0, 1.0));
    let phone_sliders_reveal_at = state.phone.rail_reveal.fade_origin();
    let phone_sliders_effect = assembly.effects.push(Some(phone_sliders_sheet_effect), if phone_sliders_reveal_at.is_some() { 0.0 } else { 1.0 });
    let phone_sliders_damage = resolved_owned.as_deref().and_then(|r| r.phone.as_ref()).map_or(
        ctk_scene::Rect::ZERO,
        |phone| layer_ui_kit::components::header::phone::phone_sliders_damage_rect(phone, viewport),
    );
    if !zen_hidden && let Some(started_ns) = phone_sliders_reveal_at && !phone_sliders_damage.is_empty() {
        assembly.declared_opacities.push(ctk::DeclaredOpacity {
            key: hash_key("phone-sliders-reveal"), effect: phone_sliders_effect, from: 0.0, to: 1.0,
            damage: phone_sliders_damage, transition: CAPY_METRICS.motion.menu().enter, started_ns,
        });
    }
    let phone_settings_bar_effect = assembly.effects.push(Some(if settings_bar_stays_in_zen { canvas_chrome_effect } else { zen_effect }), phone_settings_bar_opacity);
    let mut splice = assembly.splice_target();
    let usable_viewport = crate::host::usable_popup_rect(viewport, chrome.insets);
    let dialog_visible = if chrome.insets.keyboard.bottom > 0.0 {
        layer_ui_kit::rect_to_bounds(usable_viewport)
    } else {
        layer_ui::Bounds { x: 0.0, y: 0.0, width: viewport[0], height: viewport[1] }
    };
    let frame = BuildFrameCtx {
        snapshot: snapshot.as_deref(), effective_layout, resolved: resolved_owned.as_deref(), drawers: &drawers, expansion: expansion.as_ref(), bridges: &bridges, splice_moved: &splice_moved,
        header_geometry: header_geom.as_deref(), theme, chrome,
        zen_effect, zen_fading, zen_hidden, launch, optimistic_sdr, viewport, usable_viewport, dialog_visible, want_inventory: inventory.is_some(),
        scrollbars: state.shell.scrollbars(), system_status: &state.system_status, now_ns, window_control_order: state.window_control_order,
        gallery, gallery_effect, gallery_sidebar_progress, gallery_chrome_progress, gallery_sidebar_width, canvas_chrome, canvas_chrome_effect,
        canvas_chrome_moving: switch_sample.has_layout_motion(),
        transition_backdrop, transition_backdrop_fill,
        gallery_hidden_hero_index, hero_frame, hero_progress, hero_doc_aspect, hero_effect, hero_backing,
        settings_bar,
        settings_bar_zen_hidden,
        phone_sheet_progress,
        phone_sliders_effect,
        phone_settings_bar_effect,
        phone_settings_bar_opacity,
    };
    let mut tabs = workspace::previous_tabs(state).cloned().unwrap_or_default();
    let mut live_tab_groups = Vec::new();
    let owners = repaint.map(|scope| match scope {
        RepaintScope::Panel(panel) => state.panels.paint_owners(panel),
        RepaintScope::Owner(key) => vec![key],
    });
    components.build_selected(
        &CapyCtx::build(state, frame), (viewport, scale), now_ns, &mut splice, |key| owners.as_ref().is_none_or(|owners| owners.contains(key)),
        |comp, subtree, tr| {
        if let (Some(inv), CapyComponent::CollapsedColumn(_, dividers)) = (inventory.as_deref_mut(), comp) {
            inv.rail_separators.extend(dividers.iter().map(|line| line.translate(tr[0], tr[1]).to_array()));
        }
        if let (Some(inv), CapyComponent::Header(header)) = (inventory.as_deref_mut(), comp) {
            inv.header.rect = header.painted.rect.translate(tr[0], tr[1]).to_array();
            inv.header.workspace_switcher = header.painted.workspace_switcher.map(|rect| rect.translate(tr[0], tr[1]).to_array());
        }
        let (panel_out, tab_allocation) = match comp {
            CapyComponent::Group(_, surface) | CapyComponent::Drawer(_, surface) => (Some(&surface.panel_output), surface.tabs.allocation()),
            CapyComponent::Bubble(b) => (b.panel_output.as_deref(), None),
            CapyComponent::PhoneSliders(s) => (Some(&s.output), None),
            CapyComponent::Gallery(g) => (Some(&g.output), None),
            _ => (None, None),
        };
        if let Some(out) = panel_out { output.merge_from(out, tr, inventory.as_deref_mut()); }
        if let Some(demand) = state.retained_demand.borrow().get(&comp.key()) { output.merge_from(demand, tr, None); }
        if let Some((group, allocation)) = tab_allocation {
            DockTabSnapshot::publish(&mut tabs, group, allocation);
            live_tab_groups.push(group);
        }
        damage.record_subtree(comp.key(), subtree, tr, &CAPY_METRICS.elevation, CAPY_METRICS.dirty_expand_pad);
    });
    if state.pending_quick_menu_focus
        && let Some(drawer) = snapshot.as_deref().and_then(|s| s.customization.quick_menu.as_ref())
        && let Some(target) = crate::drawers::quick_menu_initial_focus(components.focus().entries(), Some(drawer))
    {
        state.pending_quick_menu_focus = false;
        let modality = if components.focus().modality() == ctk::FocusModality::Keyboard {
            ctk::FocusModality::Keyboard
        } else {
            ctk::FocusModality::Programmatic
        };
        components.focus_mut().set_focus(Some(target), modality);
    }

    state.retained_demand.get_mut().retain(|key, _| components.mounts().get(key).is_some());
    output.merge_from(&std::mem::take(state.demand.get_mut()), [0.0; 2], None);
    DockTabSnapshot::retain_live(&mut tabs, &live_tab_groups);
    state.workspace.tabs.finish_frame();
    let parts = crate::targets::ScenePartTables(state.parts_builder.snapshot());
    let crossed_phone_line = was_phone.zip(resolved_owned.as_ref().map(|r| r.phone.is_some())).is_some_and(|(was, is)| was != is);
    if let Some(snap) = snapshot.as_deref()
        && (crossed_phone_line || !is_active_menu_valid_in(state, components.mounts(), snap, &assembly.hits, &parts))
    {
        close_menu_in(components, state, now_ns, &mut unmount_out);
    }
    let menu_class = state.popups.open_menu_key().map(crate::popup::AppPopupKey::menu_class).unwrap_or_default();
    let menu_content_block = components.mounts().get(&ComponentKey::Popups).map(|mount| (ComponentKey::Popups, LocalHit::probe(mount, 0)));
    if let Some((bounds, rev)) = menu_content_block.and_then(|content_block| state.popups.paint_menus_in_window(
        &mut assembly.splice_target(), viewport, scale, menu_class, &theme, content_block,
    )) {
        let expanded = bounds.expand(CAPY_METRICS.dirty_expand_pad);
        let id = ctk::WidgetId::keyed(
            ctk::WidgetId::from_raw(std::num::NonZeroU64::new(1).unwrap()),
            "window-menus",
        );
        damage.record(id, rev, bounds, expanded, vec![expanded]);
    }
    let scroll_bindings = assembly.scroll_bindings(|hit| parts.scroll_key(*hit));
    state.panels.sync_rename_box();
    state.panels.sync_pending_reveals(|owner| state.phone.sheet.motion(owner, now_ns));
    let revealed = state.command_search.sync_reveal();
    state.apply_update(components, revealed, &mut unmount_out);
    let mut tile_keys = std::collections::HashSet::new();
    output.requested_tile_images.retain(|req| tile_keys.insert(req.key()));
    let mut scroll_damage = Vec::new();
    if let Some(snap) = snapshot.as_deref() {
        output.requested_brush_swatches.extend(snap.bubbles.iter().flat_map(|b| b.view.brush_previews()));
        let mut swatches = std::collections::HashSet::new();
        output.requested_brush_swatches.retain(|&id| {
            swatches.insert(id) && state.panels.shared.brush_swatch_needs_request(id, |untinted| snap.brush_swatch_generation(untinted))
        });
        match output.waveform_request.as_ref() {
            None => state.panels.shared.desired_waveform_key = None,
            Some(demand) => if let Some(source) = demand.live() {
                state.panels.shared.desired_waveform_key = Some(source.revision);
            }
        }
        state.brush_settings.flush_reveals(state.phone.sheet.motion(ComponentKey::BrushSettings, now_ns));
        for (&key, b, hit) in scroll_bindings.iter_routed() {
            let phase = state.phone.sheet.layout_phase(hit.owner, now_ns);
            let live = state.scroll_view_mut(key).map_or(b.built_offset_y, |view| { view.on_binding(*b, phase); view.shown_offset_y() });
            if live != b.built_offset_y {
                assembly.scrolls.scroll_by(b.scroll_id, b.axis.vector(live - b.built_offset_y), &mut assembly.transforms);
                scroll_damage.push(b.viewport_rect);
            }
            state.motion.rebind_scroll_fling(key, b.scroll_id, b.transform_id, b.max_scroll_y);
        }
    }

    let force_full = snapshot_missing || std::mem::take(&mut state.pending_full_redraw);
    let panels_blur = theme.uses_glass() && switch_sample.primary_chrome_opacity > 0.0;
    let blurs_artwork = panels_blur && launch.is_none() && !startup_backdrop;
    let glass_still = if panels_blur && switch_sample.hide_live_canvas {
        crate::gallery::glass_still(state, &theme, viewport, scale, hero_doc_aspect, hero_backing)
    } else {
        state.glass_still = None;
        None
    };
    let surface_hash = hash_key((
        viewport.map(f32::to_bits), scale.to_bits(), dark, colors_fp,
        (theme.palette.blur_levels, theme.palette.blur_offset.to_bits()),
        chrome, zen_opacity.to_bits(),
        launch.map(|(_, frame)| frame.opacity.to_bits()),
        (
            switch_sample.primary_chrome_opacity.to_bits(),
            switch_sample.secondary_opacity.to_bits(),
            gallery_sidebar_progress.to_bits(),
            gallery_chrome_progress.to_bits(),
            gallery_sidebar_width.to_bits(),
            switch_sample.hero_opacity.to_bits(),
            switch_sample.hide_live_canvas,
            transition_backdrop_fill,
            transition_backdrop,
            gallery_hidden_hero_index,
            hero_frame.map(|(p, rad)| (p.rect.to_array().map(f32::to_bits), p.degrees.to_bits(), rad.to_bits())),
            (
                hero_progress.to_bits(),
                hero_doc_aspect.map(f32::to_bits),
                state.gallery_flight.and_then(|f| f.presented).map(|(t, p)| (t, p.map(f32::to_bits))),
                state.gallery_flight.and_then(|f| f.whole),
                state.navigator_generation,
                state.navigator_handoff,
                state.gallery_flight.map(|f| (
                    f.canvas_bounds.clip_rect.to_array().map(f32::to_bits),
                    f.canvas_bounds.paper_rect.map(|r| r.to_array().map(f32::to_bits)),
                    f.canvas_bounds.rotated_paper.map(|(r, a)| (r.to_array().map(f32::to_bits), a.to_bits())),
                )),
            ),
        ),
    ));
    let (mut scene, hits) = assembly.finalize(
        viewport, surface_hash, force_full, now_ns, damage, &mut state.motion,
    );
    {
        let list = Arc::make_mut(&mut scene.display_list);
        list.blur_levels = theme.palette.blur_levels;
        list.blur_offset = theme.palette.blur_offset;
    }
    let resolved_sliders_opacity = scene.effects.effective_opacity(phone_sliders_effect);
    if (resolved_sliders_opacity - state.last_phone_sliders_opacity).abs() > f32::EPSILON {
        state.last_phone_sliders_opacity = resolved_sliders_opacity;
        if !phone_sliders_damage.is_empty() {
            scroll_damage.push(phone_sliders_damage);
        }
    }
    let resolved_settings_bar_opacity = scene.effects.effective_opacity(phone_settings_bar_effect);
    if (resolved_settings_bar_opacity - state.last_phone_settings_bar_opacity).abs() > f32::EPSILON {
        state.last_phone_settings_bar_opacity = resolved_settings_bar_opacity;
        if let Some(rect) = settings_bar_rect
            && !rect.is_empty()
        {
            let clipped = CAPY_METRICS.elevation.shadow_bounds(rect, false).intersect(ctk_scene::Rect::from_size(viewport));
            if !clipped.is_empty() {
                scroll_damage.push(clipped);
            }
        }
    }
    if let Some(inv) = inventory { inv.record_text_runs(&scene); }
    if !scene.full_redraw { scene.dirty_rects.extend(scroll_damage); }
    components.publish_input_receipts(&mut scene.hit_regions);
    scene.hit_regions.4 = state.popups.presented_menu();
    hits.stamp_finger_allowed(
        &mut scene.hit_regions,
        &scroll_bindings,
        snapshot.as_deref().is_some_and(crate::dialogs::OpenDialog::is_preferences_owned),
        |hit| snapshot.as_deref().is_some_and(|snap| hit_always_allows_finger(snap, &parts, *hit)),
    );
    let previous = &state.layout;
    let header_geom = header_geom.map(|header| match &previous.header_geometry {
        Some(last) if last == &header => last.clone(),
        _ => header,
    });
    let (mut actions, mut effects) = (Vec::new(), Vec::new());
    actions.extend(edge_move);
    if let (Some(header), Some(snap)) = (&header_geom, snapshot.as_deref()) {
        let model = &snap.layout.workspace.layout;
        let same_source = previous.snapshot.as_deref().is_some_and(|old| {
            old.layout.workspace_id == snap.layout.workspace_id &&
                old.layout.workspace.layout.header_presentation == model.header_presentation
        });
        let already_reported = same_source && previous.header_geometry.as_ref().is_some_and(|last| Arc::ptr_eq(last, header));
        let header_height = layer_ui_kit::components::header::header_measured_height(header, chrome);
        let menu = Some(header.menu_presentation(&model.header, theme.metrics.header_compact_menu_threshold));
        if !already_reported && (header_height != model.header_presentation.height
            || menu != model.header_presentation.menu
            || !header.measured_items(&model.header).eq(model.header_presentation.items.iter().copied())) {
            actions.push(layer_ui::UiAction::MeasureHeader {
                height: header_height, items: header.measured_items(&model.header).collect(), menu,
            });
        }
    }
    let sheet_edge = resolved_owned.as_deref().and_then(|r| r.phone.as_ref())
        .and_then(|phone| state.phone.sheet.edge(phone, state.phone.keyboard_focused, &theme, now_ns));
    let sheet_outline = resolved_owned.as_deref().and_then(|r| r.phone.as_ref()).and_then(|phone| {
        let snap = snapshot.as_deref()?;
        let active = crate::phone::active_sheet_in(snap)?;
        if !matches!(active, layer_ui::PhoneSheetKind::Drawer(_) | layer_ui::PhoneSheetKind::Menu | layer_ui::PhoneSheetKind::Bar { .. }) { return None; }
        let bounds = state.phone.sheet.current_visible_bounds(phone, state.phone.keyboard_focused, &theme, now_ns).unwrap_or_else(|| phone.sheet_layout(false).open);
        let connection = active.bar_slot()
            .and_then(|slot| snap.bar_presentation(slot))
            .and_then(|p| p.layout)
            .map(|l| l.bounds);
        Some((bounds, connection))
    });
    let canvas_interactive = snapshot.as_deref().is_some_and(|snap| {
        !state.workspace_close_recovery_open && snap.command_search.is_none()
            && layer_ui::pending_close_confirm(&snap.host.requests).is_none()
            && !crate::overlays::modal_open(snap) && state.pending_open().is_none()
    });
    let policy = components.gesture_policy();
    scene.hit_regions.8 = if canvas_interactive && !zen_hidden
        && let (Some(snap), Some(edge), Some(kind)) = (snapshot.as_deref(), sheet_edge, state.phone.sheet.active())
    {
        crate::phone::presented_edge_candidate(snap, edge, &hits, &parts, kind, policy).map(Box::new)
    } else {
        None
    };
    let push_outline = |out: &mut Vec<ctk_scene::PopupOutline>, b: layer_ui::Bounds| {
        out.push(ctk_scene::PopupOutline::rectangular(layer_ui_kit::bounds_to_rect(b)));
    };
    let push_pair = |out: &mut Vec<_>, (b, c): (layer_ui::Bounds, Option<layer_ui::Bounds>)| {
        push_outline(out, b);
        if let Some(c) = c { push_outline(out, c); }
    };
    let push_collapsed = |out: &mut Vec<_>, c: &layer_ui::CollapsedColumnPlacement| {
        push_outline(out, c.bounds);
        if let Some(open) = &c.open {
            push_outline(out, open.bounds);
            for (_, conn) in &open.connections { push_outline(out, conn.bounds); }
        }
    };
    let dismissal_spec = if canvas_interactive && let Some(snap) = snapshot.as_deref() {
        let is_filters_trial = |d: &layer_ui::ContentDrawer| {
            d.picker == Some(layer_ui::DrawerPicker::Filters) && snap.filter_trial_active
        };
        if let Some(phone) = resolved_owned.as_deref().and_then(|r| r.phone.as_ref()) {
            let quick_menu = snap.customization.quick_menu.as_ref();
            crate::phone::active_sheet_in(snap).and_then(|active| {
                let (cm, ct, cp, chord) = match active {
                    layer_ui::PhoneSheetKind::Menu => (true, true, true, true),
                    layer_ui::PhoneSheetKind::Bar { slot } => {
                        let pass = snap.bar_view(slot).is_some_and(|b| !b.mode.blocks_canvas());
                        (!pass, !pass, !pass, !pass)
                    }
                    layer_ui::PhoneSheetKind::Drawer(_) => {
                        let d = snap.customization.drawer.as_ref().filter(|d| d.dismissal == layer_ui::DrawerDismissal::OutsideContact)?;
                        let pass = is_filters_trial(d);
                        (!pass, !pass, false, !pass)
                    }
                    _ => return None,
                };
                let mut outlines = Vec::new();
                if let Some(pair) = sheet_outline { push_pair(&mut outlines, pair); }
                if let Some(shown) = quick_menu.and_then(|open| drawers.iter().find(|shown| shown.anchor == open.anchor)) {
                    let (b, c) = shown.outline();
                    push_pair(&mut outlines, (layer_ui::ResizeEdge::outer_bounds(b), c));
                }
                push_outline(&mut outlines, phone.grid);
                Some((
                    crate::host::ContentDismissalKey::Phone(snap.layout.phone.sheet_serial, active),
                    crate::host::ContentDismissalTarget::PhoneSheet(snap.layout.phone.sheet_serial),
                    (outlines, cm, ct, cp, chord),
                ))
            }).or_else(|| {
                let qm = quick_menu?;
                let mut outlines = Vec::new();
                if let Some(shown) = drawers.iter().find(|shown| shown.anchor == qm.anchor) {
                    let (b, c) = shown.outline();
                    push_pair(&mut outlines, (layer_ui::ResizeEdge::outer_bounds(b), c));
                }
                if let Some(shown) = snap.customization.drawer.as_ref().and_then(|open| drawers.iter().find(|shown| shown.anchor == open.anchor)) {
                    push_pair(&mut outlines, shown.outline());
                }
                Some((
                    crate::host::ContentDismissalKey::Desktop {
                        drawer: snap.customization.drawer.as_ref().map(|d| (d.anchor, d.picker)),
                        expanded: None,
                        columns: Vec::new(),
                        quick_menu: qm.quick_menu.as_ref().map(|q| q.menu),
                    },
                    crate::host::ContentDismissalTarget::Desktop {
                        close_expanded: snap.customization.drawer.is_some(),
                        columns: Vec::new(),
                        close_quick_menu: true,
                    },
                    (outlines, true, true, false, true),
                ))
            })
        } else {
            let (mut columns, mut outlines) = (Vec::new(), Vec::new());
            if snap.workspace_update.drag.is_none() {
                let resolved = resolved_owned.as_deref().filter(|_| !zen_hidden);
                for d in snap.customization.column_drawers.iter().filter(|d| d.dismissal == layer_ui::DrawerDismissal::OutsideContact) {
                    let layer_ui::DrawerAnchor::Column { column, .. } = d.anchor else { continue; };
                    if !columns.contains(&column) { columns.push(column); }
                    if let Some(r) = resolved && let Some(strip) = r.collapsed.iter().find(|c| c.id == column) {
                        for c in r.collapsed.iter().filter(|c| c.stack == strip.stack) { push_outline(&mut outlines, c.bounds); }
                        push_collapsed(&mut outlines, strip);
                    }
                    if let Some(shown) = drawers.iter().find(|shown| shown.anchor == d.anchor) { push_pair(&mut outlines, shown.outline()); }
                }
                for stack in snap.layout.workspace.layout.column_stacks.iter().filter(|s| !zen_hidden && s.auto_hide && s.open_column.is_some()) {
                    if !columns.contains(&stack.column) { columns.push(stack.column); }
                    if let Some(r) = resolved {
                        for c in r.collapsed.iter().filter(|c| c.stack == stack.column) { push_collapsed(&mut outlines, c); }
                    }
                }
            }
            let drawer = snap.customization.drawer.as_ref().filter(|d| d.dismissal == layer_ui::DrawerDismissal::OutsideContact);
            if let Some(shown) = drawer.and_then(|open| drawers.iter().find(|shown| shown.anchor == open.anchor)) {
                push_pair(&mut outlines, shown.outline());
            }
            let quick_menu = snap.customization.quick_menu.as_ref();
            if let Some(shown) = quick_menu.and_then(|open| drawers.iter().find(|shown| shown.anchor == open.anchor)) {
                let (b, c) = shown.outline();
                push_pair(&mut outlines, (layer_ui::ResizeEdge::outer_bounds(b), c));
            }
            if let Some((exp, _)) = expansion.as_ref() { push_outline(&mut outlines, exp.bounds); }
            let close_expanded = snap.customization.expanded.is_some() || drawer.is_some();
            let close_quick_menu = quick_menu.is_some();
            (close_expanded || close_quick_menu || !columns.is_empty()).then(|| {
                let filters_trial = drawer.is_some_and(is_filters_trial);
                let has_expanded = snap.customization.expanded.is_some();
                let consume = has_expanded || close_quick_menu || !columns.is_empty() || !filters_trial;
                (
                    crate::host::ContentDismissalKey::Desktop {
                        drawer: drawer.map(|d| (d.anchor, d.picker)),
                        expanded: snap.customization.expanded,
                        columns: columns.clone(),
                        quick_menu: quick_menu.and_then(|d| d.quick_menu.as_ref().map(|q| q.menu)),
                    },
                    crate::host::ContentDismissalTarget::Desktop { close_expanded, columns, close_quick_menu },
                    (outlines, consume, consume, has_expanded, consume),
                )
            })
        }
    } else {
        None
    };
    let (key, target, presented) = match dismissal_spec {
        Some((k, t, p)) => (Some(k), Some(t), Some(p)),
        None => (None, None, None),
    };
    let (content_dismissal, presented_content_dismissal) = match (state.content_dismissal_generation(key), target, presented) {
        (Some(generation), Some(target), Some((outlines, consume_mouse, consume_touch, consume_pen, pending_touch_chord))) => (
            Some((generation, target)),
            Some(ctk_scene::PresentedContentDismissal {
                generation, outlines: Arc::from(outlines), consume_mouse, consume_touch, consume_pen, pending_touch_chord, touch_slop: policy.slop,
            }),
        ),
        _ => (None, None),
    };
    scene.hit_regions.9 = presented_content_dismissal.map(Box::new);
    let sheet_extent = resolved_owned.as_deref().and_then(|r| r.phone.as_ref())
        .and_then(|phone| state.phone.sheet.built_extent(phone, state.phone.keyboard_focused, now_ns));
    let gallery_texture_gen = snapshot.as_deref().map(|s| s.gallery.texture_gen).into_iter()
        .chain(state.gallery_flight.map(|f| f.retain_gen))
        .chain(state.closing_document.as_ref().map(|c| c.shown.gallery.texture_gen.min(c.latest.gallery.texture_gen)))
        .filter(|&g| g != 0)
        .min()
        .unwrap_or(0);
    state.layout = Arc::new(crate::host::LayoutTree {
        theme: Some(theme),
        hits: Arc::new(hits), parts, tabs, bridges, drawers, expansion, resolved: resolved_owned,
        header_geometry: header_geom, optimistic_layout: opt_layout.map(Arc::new), snapshot: state.snapshot.clone(),
        maximized: chrome.maximized, copied: state.copied, zen_hidden, scale, viewport, insets: chrome.insets, usable_viewport,
        scroll_bindings: Arc::new(scroll_bindings), sampled_scroll_offsets: None, sampled_transform_offsets: None,
        semantics: None, menu_a11y: None, sheet_extent, sheet_outline, content_dismissal, gallery_texture_gen,
        settings_bar_popover: output.settings_bar_popover,
    });
    components.reconcile_long_press_target(&state.layout.hits);
    if state.shell.reconcile_tooltip(components, &state.layout.hits) {
        unmount_out.a11y_changed = true;
    }
    let pruned_upd = components.drain_pruned_focus(&mut CapyEventCtx::new(
        state, &[], components.focused_node(), now_ns,
    ));
    state.apply_update(components, pruned_upd, &mut unmount_out);
    let snap = snapshot.as_deref();
    let command_bar_measure = snap
        .and_then(|snap| snap.bar_view(layer_ui::CanvasBarSlot::Command).map(|bar| (snap, bar)))
        .map(|(snap, bar)| layer_ui::UiAction::MeasureCanvasBar {
            measure: layer_ui_kit::components::header::canvas_bar_measure(bar, &theme, &snap.settings.localization),
        });
    let measured = [
        (MeasuredSurface::BubbleCard, crate::bubbles::BubblesController::measure_card(snap, &theme.metrics)),
        (MeasuredSurface::Phone, snap.and_then(|snap| crate::phone::metrics(state, snap))),
        (MeasuredSurface::Floating(FloatingPanelId::BrushSettings), crate::brush_settings::measure(snap, viewport, &theme)),
        (MeasuredSurface::BrushPad, crate::brush_settings::pad_size(snap, scale, &theme)),
        (MeasuredSurface::Floating(FloatingPanelId::Calibration), crate::calibration::measure(state, snap, viewport)),
        (MeasuredSurface::CanvasBar(layer_ui::CanvasBarSlot::Command), command_bar_measure),
        (MeasuredSurface::CanvasBar(layer_ui::CanvasBarSlot::Settings), settings_bar_measure),
    ];
    actions.extend(measured.into_iter().filter_map(|(surface, measure)| state.reports.surfaces.report(surface, measure)));
    for op in unmount_out.ops {
        match op {
            ctk::UpdateOp::Intent(AppIntent::Session(crate::SessionCommand::Ui(a))) => actions.push(a),
            ctk::UpdateOp::Effect(e) => effects.push(e),
            _ => {}
        }
    }
    BuiltScene {
        scene,
        motion: state.motion.clone(), zen_effect, panels: output,
        a11y_changed: motion_settled || unmount_out.a11y_changed,
        animating: state.is_animating(components),
        hides_live_canvas: switch_sample.hide_live_canvas || launch_opaque || startup_backdrop,
        glass_still, actions, effects, chrome: None,
        blurs_artwork,
    }
}

fn presented_to_whole_pose(
    pose: ctk::HeroPose,
    prev_bounds: layer_ui_kit::components::gallery::CanvasHeroBounds,
    had_whole: bool,
    progress: f32,
) -> ctk::HeroPose {
    if layer_ui_kit::components::gallery::presented_hero_alpha(had_whole, progress) <= 0.0 {
        return pose;
    }
    let Some((rot_rect, rot_deg)) = prev_bounds.rotated_paper else {
        return pose;
    };
    let clip = prev_bounds.clip_rect;
    if clip.is_empty() || pose.rect.is_empty() {
        return pose;
    }
    let (sx, sy) = (pose.rect.width / clip.width, pose.rect.height / clip.height);
    let (s, c) = rot_deg.to_radians().sin_cos();
    let (c2, s2) = (c * c, s * s);
    let w = rot_rect.width * (sx * c2 + sy * s2);
    let h = rot_rect.height * (sx * s2 + sy * c2);
    let nx = (rot_rect.x + rot_rect.width * 0.5 - clip.x) / clip.width;
    let ny = (rot_rect.y + rot_rect.height * 0.5 - clip.y) / clip.height;
    let cx = pose.rect.x + nx * pose.rect.width;
    let cy = pose.rect.y + ny * pose.rect.height;
    ctk::HeroPose::new(Rect::new(cx - w * 0.5, cy - h * 0.5, w, h), rot_deg)
}

fn resolve_close_fallback(state: &HostState, gallery: &layer_ui::gallery::GalleryView, key: layer_ui::gallery::DrawingKey, clean: bool) -> (Option<u64>, Option<layer_ui::gallery::GalleryThumb>) {
    if let Some(live) = gallery.live_texture(key) { return (Some(live), None); }
    if clean {
        let (tex, _, thumb) = crate::gallery::item_picture(state, gallery, key, false);
        if tex.is_some() || thumb.is_some() { return (tex, thumb); }
    }
    (gallery.borrowed_whole(key), None)
}

pub(crate) fn active_document_size(state: &HostState, snap: Option<&UiSnapshot>) -> Option<[u32; 2]> {
    let size = match state.pending_open() {
        Some(open) => open.canvas_size,
        None => {
            let s = snap?;
            s.gallery.active_canvas_size
                .or_else(|| s.gallery.flight.as_ref().and_then(|f| f.canvas_size))
                .or_else(|| {
                    let item = s.gallery.items.get(hero_item_index(&s.gallery, s.gallery.active_key()?.get())?)?;
                    match item { layer_ui::gallery::GalleryItem::Saving(sv) => sv.canvas_size, _ => item.picture()?.1 }
                })
        }
    };
    size.filter(|&[w, h]| w > 0 && h > 0)
}

pub(crate) fn gallery_canvas_bounds(
    state: &HostState,
    snap: Option<&UiSnapshot>,
    resolved: Option<&ResolvedLayout>,
    viewport: [f32; 2],
    scale: f32,
    use_live_camera: bool,
) -> layer_ui_kit::components::gallery::CanvasHeroBounds {
    let area = resolved
        .map(|r| layer_ui_kit::bounds_to_rect(r.work_area))
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| Rect::from_size(viewport));
    let doc = active_document_size(state, snap);
    let opening = snap.zip(doc).filter(|_| !use_live_camera)
        .map(|(s, doc)| s.camera.opening(doc, s.layout_input.canvas_fit(viewport)));
    let camera = opening.as_ref().or_else(|| snap.map(|s| s.camera.as_ref()));
    layer_ui_kit::components::gallery::canvas_hero_bounds(area, viewport, scale, doc, camera)
}

fn gallery_layout(
    state: &HostState, snap: &UiSnapshot, resolved: Option<&ResolvedLayout>, viewport: [f32; 2], count: usize,
) -> layer_ui_kit::components::gallery::GalleryLayoutSpec {
    let chrome = state.window_chrome.chrome();
    let phone = resolved.is_some_and(|r| r.phone.is_some());
    layer_ui_kit::components::gallery::GalleryLayoutSpec::compute_with_progress(
        viewport,
        crate::gallery::gallery_safe_area(viewport, chrome, resolved, snap),
        chrome.insets.keyboard.bottom,
        phone,
        chrome.rtl,
        snap.gallery.select_mode || matches!(snap.gallery.route, layer_ui::gallery::GalleryRoute::Trash),
        snap.gallery.banner.is_some(),
        snap.gallery.trash_note.is_some(),
        snap.gallery.import_progress.is_some(),
        count,
        state.gallery_sidebar_progress,
        state.gallery_sidebar_width,
    )
}

fn navigate_gallery(state: &mut HostState, next: &UiSnapshot) {
    use layer_ui::gallery::{GalleryItem, GalleryRoute, stack_within};
    fn path(route: &GalleryRoute) -> Option<&str> {
        match route {
            GalleryRoute::Root => Some(""),
            GalleryRoute::Stack { name } => Some(name),
            GalleryRoute::Trash => None,
        }
    }
    let Some(prev) = state.snapshot.as_ref().map(|s| &s.gallery) else { return };
    let view = &next.gallery;
    let same_location = prev.active_location == view.active_location;
    if same_location && prev.route == view.route { return; }
    let history = &mut state.gallery_parent_offsets;
    let mut offset = 0.0;
    if same_location && let (Some(from), Some(to)) = (path(&prev.route), path(&view.route)) {
        let saved = history.remove(to);
        offset = saved.unwrap_or_default();
        let ancestor = |folder: &str| folder.is_empty() || stack_within(to, folder);
        history.retain(|folder, _| ancestor(folder));
        if ancestor(from) {
            history.insert(from.to_owned(), state.gallery_scroll.offset_y());
        } else if let Some(index) = view.items.iter().position(|item| matches!(item, GalleryItem::Stack(s) if stack_within(from, &s.path))) {
            let spec = gallery_layout(state, next, state.layout.resolved.as_deref(), state.last_viewport, view.items.len());
            let viewport = spec.scroll_viewport;
            offset = offset.min((spec.content_height - viewport.height).max(0.0));
            let cell = spec.cell_rect_in_viewport(index, offset);
            if saved.is_none() || cell.intersect(viewport).is_empty() {
                offset += ctk::widget::reveal_delta(cell.y, cell.height, viewport.y, viewport.height, ctk::widget::RevealAlign::Nearest);
            }
        }
    } else {
        history.clear();
    }
    state.gallery_scroll.sync_offset(offset, None);
}

fn hero_item_index(gallery: &layer_ui::gallery::GalleryView, hero_key: u64) -> Option<usize> {
    (hero_key != 0).then(|| gallery.items.iter().position(|item| gallery.item_key(item).map(layer_ui::gallery::DrawingKey::get) == Some(hero_key))).flatten()
}

pub(crate) fn gallery_tile_paper_rect(
    state: &HostState,
    snap: Option<&UiSnapshot>,
    resolved: Option<&ResolvedLayout>,
    viewport: [f32; 2],
    hero_key: u64,
    fallback_slot_zero: bool,
    use_cached_rects: bool,
) -> Option<Rect> {
    if use_cached_rects && hero_key != 0 && let Some(rect) = state.gallery_item_rects.borrow().get(&hero_key).copied() {
        return Some(rect);
    }
    let snap = snap?;
    let slot_index = hero_item_index(&snap.gallery, hero_key).or(fallback_slot_zero.then_some(0))?;
    let spec = gallery_layout(state, snap, resolved, viewport, snap.gallery.items.len().max(slot_index + 1));
    let slot_size = snap.gallery.items.get(slot_index).and_then(|item| match item {
        layer_ui::gallery::GalleryItem::Saving(s) => s.canvas_size,
        _ => item.picture()?.1,
    }).filter(|&[w, h]| w > 0 && h > 0);
    let aspect = active_document_size(state, Some(snap)).or(slot_size).map(|[w, h]| w as f32 / h as f32);
    let rect = spec.slot_paper_rect(slot_index, state.gallery_scroll.offset_y(), aspect);
    (!fallback_slot_zero && !spec.scroll_viewport.is_empty() && rect.intersect(spec.scroll_viewport).is_empty()).then_some(()).map_or(Some(rect), |_| None)
}

pub(crate) fn static_component_keys() -> Vec<ComponentKey> {
    vec![ComponentKey::TransitionBackdrop, ComponentKey::Gallery, ComponentKey::TransitionHero, ComponentKey::Header, ComponentKey::Workspace, ComponentKey::Canvas, ComponentKey::BrushSettings, ComponentKey::Calibration, ComponentKey::Reading, ComponentKey::Popups, ComponentKey::Launch, ComponentKey::WindowOutline]
}

fn settings_bar_translation(ctx: &CapyCtx<'_>) -> [f32; 2] {
    let Some((rect, _)) = ctx.frame().settings_bar else { return [0.0, 0.0] };
    ctx.state().settings_bar_motion.translation([rect.x, rect.y], ctx.frame().now_ns)
}

fn handle_settings_bar_drag(
    ctx: &mut CapyEventCtx<'_>,
    mount: ctk::MountId,
    ev: &ctk::PointerEvent,
    down_hit: Option<LocalHit>,
    hit_rect: Rect,
) -> Option<Update<AppIntent>> {
    let layout = ctx.layout_arc();
    let resolved = layout.resolved.as_ref().filter(|r| r.phone.is_none())?;
    if ctx.state().settings_bar_motion.drag.as_ref().is_some_and(|d| d.is_held() && !d.accepts(ev.source)) {
        return Some(Update::consumed().with_capture());
    }
    let prev_pos = ctx.state().settings_bar_motion.drag.as_ref().map(ctk::DirectDrag::target);
    let request = layout.snapshot.as_deref()
        .map(|snap| ctx.state().settings_bar_motion.request(snap.layout.workspace.layout.settings_bar_position, snap.acked_action_seq));
    let start_rect = ev.source.contact_device().is_some()
        .then(|| down_hit.and_then(|h| layout.parts.panel_for_mount(mount, h)))
        .flatten()
        .and_then(|part| match part {
            PanelPart::Local { key } if key == crate::panels::tool_settings::SETTINGS_BAR_SURFACE_KEY => Some(hit_rect),
            PanelPart::LocalButton { key }
                if key == crate::panels::tool_settings::SETTINGS_BAR_MORE_KEY
                    && ctk::Pickup::Immediate.lifts(ev) =>
            {
                let surface = layout.parts.panel_hit(
                    mount,
                    &crate::panels::PanelPartKey::Local(crate::panels::tool_settings::SETTINGS_BAR_SURFACE_KEY),
                )?;
                ctx.rect_of(surface)
            }
            _ => None,
        });
    let step = ctk::DirectDrag::track_slot_settle_on_leave(
        &mut ctx.state_mut().settings_bar_motion.drag,
        || start_rect.zip(request).map(|(r, req)| (([r.width, r.height], false, req), [r.x, r.y])),
        ev,
        || 0,
    )?;
    match step {
        ctk::DirectStep::Down => Some(Update::consumed().with_capture_cursor(ctk_scene::CursorIcon::Grabbing)),
        ctk::DirectStep::Move => {
            let drag = ctx.state_mut().settings_bar_motion.drag.as_mut()?;
            if !drag.payload.1 && ev.moved_past(drag.origin()) {
                drag.payload.1 = true;
                ctx.state_mut().panels.dismiss_transient(None);
            }
            if ctx.state().settings_bar_motion.is_drag_moving() {
                Some(Update::consumed().with_capture().with_rebuild())
            } else {
                Some(Update::consumed().with_capture())
            }
        }
        ctk::DirectStep::Up(handoff) => {
            let reduced = ctx.state().motion.reduced_motion();
            let (anchor, ([w, h], moved, _)) = ctx.state().settings_bar_motion.drag.as_ref().map(|d| (d.anchor(), d.payload))?;
            let request = request?;
            if !moved {
                let dst = ctx.state().settings_bar_motion.layout_origin().unwrap_or(anchor);
                ctx.state_mut().settings_bar_motion.spring_into(ctk::ReleaseHandoff { from: anchor, velocity: [0.0, 0.0], ..handoff }, dst, request, reduced);
                return Some(if anchor != dst { Update::consumed().with_rebuild() } else { Update::consumed() });
            }
            let cur = handoff.from;
            let snap = layout.snapshot.as_deref()?;
            let bar = snap.bar_view(layer_ui::CanvasBarSlot::Settings)?;
            let measure = ctx.state().reports.settings_bar_cache.as_ref().filter(|((c, _), _)| *c == bar.context)?.1.clone();
            let (target, dst) = layer_ui::nearest_settings_bar_position(bar, &measure, resolved, [cur[0] + w * 0.5, cur[1] + h * 0.5]);
            if target != request.0 {
                let ack_floor = ctx.state_mut().shell.next_action_seq().max(snap.acked_action_seq.saturating_add(1));
                ctx.state_mut().settings_bar_motion.spring_into(handoff, [dst.x, dst.y], (target, ack_floor), reduced);
                Some(Update::intent(AppIntent::from(layer_ui::UiAction::Customize {
                    action: layer_ui::CustomizationAction::SetSettingsBarPosition { position: target },
                })).with_rebuild())
            } else {
                ctx.state_mut().settings_bar_motion.spring_into(handoff, [dst.x, dst.y], request, reduced);
                Some(Update::consumed().with_rebuild())
            }
        }
        ctk::DirectStep::Cancel => {
            let drag = ctx.state_mut().settings_bar_motion.drag.take()?;
            let from = if drag.payload.1 { prev_pos.unwrap_or(drag.anchor()) } else { drag.anchor() };
            let dst = ctx.state().settings_bar_motion.layout_origin().unwrap_or(drag.anchor());
            let reduced = ctx.state().motion.reduced_motion();
            ctx.state_mut().settings_bar_motion.start_settle(from, dst, ev.now_ns, reduced);
            Some(Update::consumed().with_rebuild())
        }
    }
}

fn build_settings_bar(ctx: &CapyCtx<'_>, out: &mut crate::retained::CapyPaintCtx<'_>) {
    let (s, f) = (ctx.state(), ctx.frame());
    let Some(snap) = f.snapshot else { return };
    let key = ComponentKey::Panel(PanelSlot::SettingsBar, Panel::ToolSettings);
    let mut output = PanelRenderOutput::default();
    if !f.settings_bar_zen_hidden {
        if let Some(bounds) = s.settings_bar_morph.bounds() {
            out.set_base_rect(bounds, false);
        }
        let block = out.mount_id(&key).map(|mount| LocalHit::probe(mount, 0));
        out.paint_surface_morph(
            &s.settings_bar_morph,
            block,
            |out, rect, radius| layer_ui_kit::components::header::paint_canvas_bar_surface_with_radius(out, &f.theme, rect, radius),
            |out, face| match face {
                crate::host::SettingsBarFace::Loading { rect, loading } => {
                    let label = snap.settings.localization.text(loading.label);
                    layer_ui_kit::components::header::paint_brush_loading_content(out, &f.theme, *rect, &label, loading.progress);
                    out.a11y_owned(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), a11y::SETTINGS_BAR_NODE_ID, key, || {
                        ctk::a11y::labeled_node(accesskit::Role::Status, "brush-loading-bar", label.as_ref(), Some(*rect))
                    });
                }
                crate::host::SettingsBarFace::Settings { snapshot, rect, fit } => {
                    let label = snapshot.settings.localization.text(layer_ui::MessageId::WORKSPACE_PANEL_TOOL_SETTINGS);
                    out.a11y_owned(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), a11y::SETTINGS_BAR_NODE_ID, key, || {
                        ctk::a11y::labeled_node(accesskit::Role::Toolbar, "settings-bar", label.as_ref(), Some(*rect))
                    });
                    crate::panel_ctx::paint_mounted_panel(
                        s, &BuildFrameCtx { settings_bar: Some((*rect, fit)), ..*f }, &f.theme, out, PanelSlot::SettingsBar, Panel::ToolSettings,
                        (*rect, ctk_scene::Radii::ZERO), a11y::SETTINGS_BAR_NODE_ID, snapshot, None, None, &mut output,
                    );
                }
                crate::host::SettingsBarFace::WorkspaceName { rect, names, active, landscape } => {
                    crate::phone::paint_workspace_name_content(ctx, out, *rect, names, *active, *landscape);
                }
            },
        );
    }
    if let Some((generation, target)) = s.panels.bar_editor_target(snap)
        && (target.slot() == layer_ui::CanvasBarSlot::Command || !f.settings_bar_zen_hidden)
        && !(f.resolved.is_some_and(|r| r.phone.is_some()) && matches!(target, crate::panels::tool_settings::BarPopoverTarget::Drawer { .. }))
    {
        let (opener, a11y_parent) = match target {
            crate::panels::tool_settings::BarPopoverTarget::Drawer { slot, .. } => (
                s.bar_more_rect(slot),
                match slot {
                    layer_ui::CanvasBarSlot::Command
                        if snap.bar_view(slot).and_then(|b| snap.presented_canvas_bar(b.context)).is_some() => a11y::CANVAS_ACTION_BAR_NODE_ID,
                    layer_ui::CanvasBarSlot::Settings if f.settings_bar.is_some() => a11y::SETTINGS_BAR_NODE_ID,
                    _ => a11y::WORKSPACE_CONTAINER_NODE_ID,
                },
            ),
            crate::panels::tool_settings::BarPopoverTarget::CommandGroup { context, .. } => {
                let bar = snap.bar_presentation(layer_ui::CanvasBarSlot::Command)
                    .filter(|p| p.context == context)
                    .and_then(|p| p.layout)
                    .map(|layout| layer_ui_kit::bounds_to_rect(layout.bounds));
                (Some(layer_ui_kit::components::header::canvas_bar_editor_opener(bar, f.viewport)), a11y::CANVAS_ACTION_BAR_NODE_ID)
            }
        };
        if let Some(opener) = opener && !opener.is_empty() {
            let scope = out.begin_overlay();
            let pivot = [
                (opener.x + opener.width * 0.5).clamp(f.usable_viewport.x, f.usable_viewport.max_x()),
                (opener.y + opener.height * 0.5).clamp(f.usable_viewport.y, f.usable_viewport.max_y()),
            ];
            let transform = s.allocator.id_for(crate::property_nodes::PropertyTarget::BarEditor);
            out.with_menu_layer(|out| out.popover_surface(("bar-editor", generation), f.theme.metrics.motion.menu(), transform, pivot, |out| {
                out.with_focus_scope(ctk::FocusScopeId::popover(generation), ctk::FocusScopeKind::Popover, |out| {
                    crate::panel_ctx::paint_mounted_panel(
                        s, f, &f.theme, out, PanelSlot::SettingsBarPopover, Panel::ToolSettings,
                        (opener, ctk_scene::Radii::ZERO), a11y_parent, snap, None, None, &mut output,
                    );
                });
            }));
            out.end_overlay(scope);
        }
    }
    s.demand.borrow_mut().merge_from(&output, [0.0; 2], None);
}

fn build_phone_settings_bar_sheet(inputs: &mut BuildInputs<'_, '_>, out: &mut crate::retained::CapyPaintCtx<'_>) {
    let Some(phone) = inputs.read(|ctx| ctx.frame().resolved.and_then(|r| r.phone.clone())) else { return };
    let Some(slot) = inputs.read(|ctx| {
        let s = &ctx.state().phone.sheet;
        s.active().and_then(|k| k.bar_slot()).or_else(|| s.retiring_kind().and_then(|k| k.bar_slot()))
    }) else { return };
    let kind = layer_ui::PhoneSheetKind::Bar { slot };
    fn sheet_snap<'a>(ctx: &'a CapyCtx<'_>, kind: layer_ui::PhoneSheetKind) -> Option<&'a UiSnapshot> {
        ctx.state().phone.sheet.retiring_snapshot(|k| k == kind).or(ctx.frame().snapshot)
    }
    let _settings_bar_view = inputs.read(move |ctx| sheet_snap(ctx, kind).and_then(|s| s.bar_view(slot).cloned()));
    let _snap_key = inputs.read(move |ctx| {
        let s = sheet_snap(ctx, kind)?;
        Some((
            s.revision,
            slot,
            s.settings.settings.language,
            s.settings.platform,
            s.brush.colors.clone(),
            s.controls.surface_revision(slot.control_surface()),
            s.layout.workspace.layout.phone_tool_settings_bar(s.layout.phone.preset),
            crate::phone::filter_try_bar(s).map(|b| (b.context, b.key.clone(), b.items.len(), b.completion.len())),
        ))
    });
    let _layout_ext = inputs.read(move |ctx| {
        crate::phone::sheet_retained_key(ctx, &phone, kind, ctx.state().phone.keyboard_focused)
    });
    let _theme = inputs.read(|ctx| ctx.frame().theme);
    let _scrollbars = inputs.read(|ctx| ctx.frame().scrollbars.clone());
    let _optimistic_sdr = inputs.read(|ctx| ctx.frame().optimistic_sdr);
    let _open_menu = inputs.read(|ctx| crate::overlays::open_canvas_menu(ctx.state()));
    let _panel_rev = inputs.read(|ctx| {
        ctx.state().panels.mount_for(PanelSlot::SettingsBarPopover, Panel::ToolSettings)
            .map(|m| ctx.state().panels.state_revision(m))
    });
    inputs.publish((out, slot), |ctx, (out, slot)| {
        let (s, f) = (ctx.state(), ctx.frame());
        let Some(phone) = f.resolved.and_then(|r| r.phone.as_ref()) else { return };
        let kind = layer_ui::PhoneSheetKind::Bar { slot };
        let Some(snap) = sheet_snap(ctx, kind) else { return };
        let sheet_theme = crate::phone::sheet_theme(&f.theme, kind, snap);
        let open_menu = crate::overlays::open_canvas_menu(s);
        let key = ComponentKey::Panel(PanelSlot::SettingsBarPopover, Panel::ToolSettings);
        let mut output = PanelRenderOutput::default();
        let (presented, ()) = crate::phone::paint_phone_sheet(
            out, s, &sheet_theme, phone, kind, snap, f.now_ns, true,
            |out, _, local, content, filter_footer| {
                let sheet_ctx = crate::panel_ctx::PhoneSheetPanelContext {
                    sample: *local,
                    grip_band_hit: local.grip_band_hit(sheet_theme.metrics.drawer.padding),
                    filter_footer,
                    open_menu,
                };
                crate::panel_ctx::paint_mounted_panel_in_phone_sheet(
                    s, f, &sheet_theme, out, PanelSlot::SettingsBarPopover, Panel::ToolSettings,
                    content, a11y::settings_bar_sheet_node_id(), snap, sheet_ctx, &mut output,
                );
            },
        );
        if out.declares_a11y() && !presented.retiring {
            let fallback = snap.settings.localization.text(layer_ui::MessageId::WORKSPACE_PANEL_TOOL_SETTINGS);
            let label = snap.bar_view(slot)
                .and_then(|b| b.label.as_deref())
                .unwrap_or(fallback.as_ref());
            out.a11y_owned(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), a11y::settings_bar_sheet_node_id(), key, || {
                ctk::a11y::labeled_node(accesskit::Role::Region, "settings-bar-sheet", label, Some(presented.sample.open_rect))
            });
        }
    });
}

fn scene_component_keys(state: &HostState, snap: &UiSnapshot, res: &ResolvedLayout) -> Vec<ComponentKey> {
    let phone_live_grid = res.phone.as_ref().is_some_and(|p| !state.phone.sheet.is_full_page(p, state.phone.keyboard_focused));
    let mut keys = vec![ComponentKey::TransitionBackdrop, ComponentKey::Gallery, ComponentKey::TransitionHero, ComponentKey::Header];
    if !phone_live_grid {
        keys.push(ComponentKey::Phone);
    }
    keys.push(ComponentKey::PhoneSliders);
    keys.push(ComponentKey::Bridges);
    let dragged_column = state.workspace.dragged_column(res);
    keys.extend(res.collapsed.iter().filter(|c| Some(c.id) != dragged_column).map(|c| ComponentKey::CollapsedColumn(c.id)));
    let raised = state.expansion.panel().and_then(|panel| snap.layout.workspace.layout.panel_group(panel)).filter(|id| res.groups.iter().any(|g| g.id == *id));
    let dragged = state.workspace.dragged_group_id(res, snap).filter(|id| Some(*id) != raised);
    let ordered = state.workspace.ordered_group_ids(res, state.workspace.drag_presentation(snap));
    keys.extend(ordered.filter(|id| Some(*id) != raised && Some(*id) != dragged).map(ComponentKey::Group));
    keys.push(ComponentKey::Workspace);
    keys.extend(raised.map(ComponentKey::Group));
    keys.extend(snap.bubbles.iter().map(|b| ComponentKey::Bubble(b.view.id)));
    keys.push(ComponentKey::Canvas);
    let phone_reading_docked = state.reading.is_open()
        && crate::reading_popover::is_phone_docked(res.phone.is_some(), state.layout.viewport);
    if !phone_reading_docked {
        keys.push(ComponentKey::Panel(PanelSlot::SettingsBar, Panel::ToolSettings));
    }
    let phone_settings_sheet = res.phone.is_some()
        && state.phone.sheet.owns(|k| k.bar_slot().is_some());
    if !phone_reading_docked && !phone_settings_sheet && state.panels.bar_editor_target(snap).is_some() {
        keys.push(ComponentKey::Panel(PanelSlot::SettingsBarPopover, Panel::ToolSettings));
    }
    let phone_drawer_owned = state.phone.sheet.owns(crate::phone::is_drawer_kind);
    let active_drawers: Vec<_> = all_drawers(snap)
        .filter(|d| res.phone.is_none() || DrawerId::from_anchor(d.anchor) != DrawerId::Phone || phone_drawer_owned)
        .collect();
    let retiring: Vec<_> = state.drawer_transitions.iter().filter_map(|(&id, t)| {
        crate::drawers::find_drawer(t.retiring.as_deref()?, id)
    }).collect();
    let retiring_phone = res.phone.as_ref()
        .filter(|_| phone_drawer_owned && !active_drawers.iter().any(|d| DrawerId::from_anchor(d.anchor) == DrawerId::Phone))
        .and_then(|_| state.phone.sheet.retiring_snapshot(crate::phone::is_drawer_kind))
        .and_then(|prev| crate::drawers::find_drawer(prev, DrawerId::Phone));
    let drawers = active_drawers.into_iter().chain(retiring).chain(retiring_phone);
    keys.extend(drawers.clone().map(|d| ComponentKey::Drawer(DrawerId::from_anchor(d.anchor))));
    keys.push(ComponentKey::PhoneMenuShell);
    keys.push(ComponentKey::PhoneMenuFocus);
    keys.push(ComponentKey::PhoneMenu);
    if phone_settings_sheet {
        keys.push(ComponentKey::Panel(PanelSlot::SettingsBarPopover, Panel::ToolSettings));
    }
    keys.extend(dragged.map(ComponentKey::Group));
    keys.extend(dragged_column.map(ComponentKey::CollapsedColumn));
    keys.extend([ComponentKey::DropHint, ComponentKey::BrushSettings, ComponentKey::Calibration, ComponentKey::Reading]);
    if phone_live_grid {
        keys.push(ComponentKey::Phone);
    }
    keys.push(ComponentKey::PhoneScrim);
    keys.push(ComponentKey::Popups);
    keys.extend(res.groups.iter().map(|g| ComponentKey::Panel(PanelSlot::Group(g.id), g.active)));
    for drawer in drawers {
        let did = DrawerId::from_anchor(drawer.anchor);
        keys.extend(drawer.columns.iter().flatten().map(move |&p| ComponentKey::Panel(PanelSlot::Drawer(did), drawer.page_panel(p))));
    }
    keys.extend(snap.bubbles.iter().filter_map(|b| b.view.card.as_ref().map(|card| ComponentKey::Panel(PanelSlot::Bubble(b.view.id), bubbles::card_panel(card)))));
    for key in state.panels.tearing_choice_mounts() {
        if !keys.contains(&key) { keys.push(key); }
    }
    if let Some((panel, ..)) = state.workspace.dragged_tile()
        && matches!(panel, Panel::QuickMenuToolbar(_))
    {
        let key = ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), panel);
        if !keys.contains(&key) { keys.push(key); }
    }
    keys.extend([ComponentKey::Launch, ComponentKey::WindowOutline]);
    keys
}
