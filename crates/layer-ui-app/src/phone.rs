use ctk::{GestureOffers, Interaction, LocalHit, Pickup, PointerEvent, PointerPhase, ReorderDrag, ReorderStep, Update, button_pointer_update};
use ctk_scene::Rect;
use layer_ui::{
    ContactPhase, DrawerAnchor, MessageId, PhoneAction, PhoneBarContact, PhoneBarOutcome, PhoneDrawerAnchor, PhoneLayout,
    PhoneMenuContact, PhoneMenuSwipe,
    ToolbarContext, ToolbarNumericBinding, UiAction, UiSnapshot,
};
use layer_ui_kit::bounds_to_rect;
use layer_ui_kit::components::brush_slider::{
    BrushSliderEvent, BrushSliderPreviewSpec, BrushSliderState, BrushSliderTile, bookmark_values_for, paint_brush_slider_preview,
    toolbar_binding_value,
};
use layer_ui_kit::components::header::phone::{
    PhoneBarContent, PhonePart, PhoneSlider, mount_phone_bar, phone_slider_geometry,
};
use layer_ui_kit::components::header::phone_menu::{PHONE_MENU_NODE_ID, PhoneMenuContent, PhoneMenuFrame, PhoneMenuPart, mount_phone_menu, phone_menu_parts, place_phone_menu};
use layer_ui_kit::components::surface::GlassState;

use crate::glass::GlassSurfaceId;
use crate::hit::ComponentKey;
use crate::host::{CapyCtx, CapyEventCtx, HostState};
use crate::panel_ctx::{resolve_slider_fill_and_text, scroll_keys::OverlayScroll};
use crate::panels::AppIntent;
use crate::panels::toolbar::brush_contact;
use crate::property_nodes::{PropertyTarget, SliderId};
use crate::retained::CapyPaintCtx;
use crate::scene::BuildInputs;

pub(crate) struct PhoneComponent {
    slider: BrushSliderState<ToolbarContext>,
    scrub: Option<(usize, f32)>,
    slider_gesture_id: u64,
    slider_setting_id: Option<&'static str>,
    reorder: Option<(ReorderDrag<u32>, PhoneBarContact)>,
    capy: Option<ReorderDrag<()>>,
    pub(crate) output: crate::panel_ctx::PanelRenderOutput,
}

impl Default for PhoneComponent {
    fn default() -> Self {
        Self {
            slider: BrushSliderState::new(),
            scrub: None,
            slider_gesture_id: 0,
            slider_setting_id: None,
            reorder: None,
            capy: None,
            output: Default::default(),
        }
    }
}

pub(crate) fn gesture_offers(part: PhonePart) -> Option<GestureOffers> {
    match part {
        PhonePart::Bar(_) | PhonePart::Title => Some(GestureOffers::DRAG),
        PhonePart::Tool(_) => Some(Pickup::Hold.offers()),
        PhonePart::Capy => Some(GestureOffers::TAP | GestureOffers::HOLD_DRAG),
        PhonePart::Settings | PhonePart::WindowControl(_) => Some(GestureOffers::TAP_YIELDING_DRAGS),
        PhonePart::Slider(_) => None,
    }
}

pub(crate) fn phone_layout<'a>(ctx: &'a CapyCtx<'_>) -> Option<&'a PhoneLayout> {
    ctx.frame().resolved?.phone.as_ref()
}

pub(crate) fn visible(ctx: &CapyCtx<'_>) -> bool { phone_layout(ctx).is_some() }

fn binding(index: usize) -> ToolbarNumericBinding {
    PhoneLayout::SLIDERS[index].slider().unwrap_or(ToolbarNumericBinding::BrushSize)
}

fn slider_value(snap: &UiSnapshot, binding: ToolbarNumericBinding) -> f32 {
    toolbar_binding_value(binding, &snap.brush.tool_settings, snap.brush.brush.diameter, snap.brush.brush.opacity)
}

fn slider_id(index: usize) -> SliderId {
    if index == 0 { SliderId::ToolbarSize(u32::MAX) } else { SliderId::ToolbarStrength(u32::MAX) }
}

pub(crate) fn metrics(state: &HostState, snap: &UiSnapshot) -> Option<UiAction> {
    let chrome = state.window_chrome.chrome();
    let counts = [0, 1].map(|side| state.window_control_order.side(side, chrome).count() as u32);
    let native = counts.map(|count| count as f32 * layer_ui::HeaderSize::Medium.tile());
    let edges = |e: ctk::EdgeInsets| [e.left, e.top, e.right, e.bottom];
    let insets = chrome.insets;
    let phone = &snap.layout.phone;
    let [safe, bars] = [insets.safe_area, insets.system_bars].map(edges);
    let next = (native, counts, edges(insets.cutout), std::array::from_fn(|side| safe[side].max(bars[side])), !chrome.fullscreen, insets.keyboard.bottom,
        insets.corners.to_array());
    let action = UiAction::Phone { action: PhoneAction::Metrics {
        native, native_counts: counts, insets: next.2, corners: next.6, safe_area: next.3, movable: next.4, keyboard: next.5,
    } };
    (next != (phone.native, phone.native_counts, phone.insets, phone.safe_area, phone.movable, phone.keyboard, phone.corners)).then_some(action)
}

impl PhoneComponent {
    pub(crate) fn build(&mut self, inputs: &mut BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
        let ctx = inputs.current_frame();
        let f = ctx.frame();
        let (Some(snap), Some(layout)) = (f.snapshot, phone_layout(ctx)) else { return };
        let Some(view) = snap.phone_bar.as_deref() else { return };
        let Some(mount) = out.mount_id(&ComponentKey::Phone) else { return };
        let state = ctx.state();
        let loc = &snap.settings.localization;
        let tiles = snap.layout.workspace.layout.phone.as_deref().unwrap_or_default();
        let held = self.reorder.as_ref().map(|(_, contact)| contact).filter(|contact| contact.valid(layout, tiles));
        let geometry = held.map_or(layout.tools, |contact| contact.geometry(layout));
        let tools: Vec<Rect> = geometry.iter().take(view.tools.len()).map(|b| bounds_to_rect(*b)).collect();
        let texts = [0, 1].map(|index| {
            let binding = binding(index);
            let numeric = binding.numeric_in(&snap.brush.tool_settings);
            let value = self.scrub.filter(|(i, _)| *i == index).map_or_else(|| slider_value(snap, binding), |(_, v)| v);
            let fill = resolve_slider_fill_and_text(&numeric, value).0;
            let title = loc.text(if binding == ToolbarNumericBinding::BrushSize { MessageId::TOOL_CONTROL_GROUP_SIZE } else { binding.label() });
            let offset = phone_slider_geometry(layout, index).thumb_offset(fill);
            let thumb = out.alloc_transform(&state.allocator, PropertyTarget::SliderThumb(mount, slider_id(index)), offset, [1., 1.]);
            (binding, numeric.compact_value(f64::from(value)), numeric.unit.clone(), title, thumb)
        });
        let sliders = [0, 1].map(|index| {
            let (binding, value, unit, title, thumb) = &texts[index];
            PhoneSlider { binding: *binding, value_text: value, unit, title, thumb: *thumb, enabled: true }
        });
        let drawer = f.drawers.iter().find_map(|d| match d.anchor {
            DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(id) } => Some((Some(id), d.source()?)),
            DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::ToolSettings } => Some((None, d.source()?)),
            _ => None,
        });
        let color_pair = view.tools.iter().any(|v| v.resolved_control == layer_ui::ToolbarControl::Color)
            .then(|| crate::panels::color::color_pair(snap, f.optimistic_sdr));
        let capy_source = f.drawers.iter().find(|d| d.anchor == DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Capy }).and_then(|d| d.source())
            .or_else(|| menu_open(snap).then(|| menu_frame(snap, layout, f.viewport, &f.theme)).flatten()
                .map(|frame| layer_ui::DrawerSource { anchor: frame.placement.anchor, direction: frame.placement.direction }));
        let content = PhoneBarContent {
            layout, view, tools: &tools, lifted: held.and_then(PhoneBarContact::lifted), sliders, capy_icon: snap.settings.settings.zen_icon.icon(), drawer, capy_source, color_pair,
            chrome: f.chrome, window_control_order: f.window_control_order, loc,
        };
        let (mode, backdrop) = state.glass.surface_state(GlassSurfaceId::Header, false);
        let parts = mount_phone_bar(out, ComponentKey::Phone, mount, &f.theme, &content, GlassState::new(mode, backdrop));
        self.output.requested_toolbar_stamp = self.paint_preview(out, snap, layout, f, &state.panels.shared);
        inputs.publish((mount, parts), |ctx, (mount, parts)| ctx.state().parts_builder.publish(mount, crate::targets::MountedParts::Phone(parts)));
    }

    fn paint_preview(&self, out: &mut CapyPaintCtx<'_>, snap: &UiSnapshot, layout: &PhoneLayout, f: &crate::host::BuildFrameCtx<'_>,
        shared: &crate::panels::PanelSharedData) -> bool {
        let Some(index) = self.slider.preview_tile().map(|tile| tile as usize).filter(|_| self.slider.is_dragging()) else { return false };
        let binding = binding(index);
        let value = self.scrub.filter(|(i, _)| *i == index).map_or_else(|| slider_value(snap, binding), |(_, v)| v);
        let geometry = phone_slider_geometry(layout, index);
        let camera = &snap.camera;
        let scale = (camera.viewport[0] as f32 / f.viewport[0]).max(f32::EPSILON);
        let overlay = out.begin_overlay();
        let numeric = binding.numeric_in(&snap.brush.tool_settings);
        paint_brush_slider_preview(out, &f.theme, &BrushSliderPreviewSpec {
            control: PhoneLayout::SLIDERS[index], tile_style: layer_ui::TileStyle::Medium,
            axis: if layout.edge == layer_ui::Edge::Top { layer_ui::Axis::Horizontal } else { layer_ui::Axis::Vertical },
            value, handle_rect: geometry.thumb_rect_at(resolve_slider_fill_and_text(&numeric, value).0),
            strip_rect: bounds_to_rect([layout.size, layout.strength][index]), viewport: Rect::from_size(f.viewport),
            stamp_texture: shared.toolbar_stamp.map(|(id, w, h, extent, _)| (id, w, h, extent, camera.zoom / scale)),
            bookmarked: false, bookmark_state: Interaction::NONE, localizer: &snap.settings.localization,
        });
        out.end_overlay(overlay);
        true
    }

    pub(crate) fn handle_pointer(
        &mut self, ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, hit_rect: Rect, event: &PointerEvent, interaction: Interaction,
    ) -> Update<AppIntent> {
        if let Some(update) = self.carry(ctx, hit, hit_rect, event) { return update; }
        if let Some(update) = self.slide(ctx, hit, hit_rect, event) { return update; }
        let Some((hit, part)) = hit.and_then(|hit| Some((hit, ctx.parts().phone(hit)?))) else { return Update::ignored() };
        let window = |ctx: &mut CapyEventCtx<'_>, drag: bool, control| ctx.state_mut().window_chrome.handle_pointer(drag, control, event, interaction)
            .unwrap_or_else(|| if event.phase == PointerPhase::Down { Update::ignored() } else { Update::ignored().with_release() });
        match part {
            PhonePart::WindowControl(button) => window(ctx, false, Some(button)),
            PhonePart::Bar(_) | PhonePart::Title => window(ctx, true, None),
            PhonePart::Slider(_) => Update::consumed(),
            part => button_pointer_update(event, || activate(ctx, part, hit, hit_rect, event)),
        }
    }

    pub(crate) fn long_press(&mut self, ctx: &CapyEventCtx<'_>, hit: Option<LocalHit>) -> Update<AppIntent> {
        if hit.and_then(|hit| ctx.parts().phone(hit)) != Some(PhonePart::Capy) { return Update::ignored(); }
        Update::intent(AppIntent::from(UiAction::Phone { action: PhoneAction::CapyHold }))
    }

    fn carry(&mut self, ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, grab: Rect, event: &PointerEvent) -> Option<Update<AppIntent>> {
        let snap = ctx.state().snapshot.clone()?;
        let layout = ctx.layout().resolved.as_ref()?.phone.clone()?;
        let tiles = snap.layout.workspace.layout.phone.as_deref().unwrap_or_default();
        if Pickup::Hold.lifts(event) {
            match hit.and_then(|hit| ctx.parts().phone(hit))? {
                PhonePart::Tool(tile) => {
                    let mut contact = PhoneBarContact::begin(&layout, event.pos, false)?;
                    contact.set_tools(tiles);
                    contact.hold();
                    self.reorder = Some((ReorderDrag::pickup(tile, event, grab), contact));
                    ctx.state_mut().shell.set_capture_cursor(Some(ctk_scene::CursorIcon::Grabbing));
                }
                PhonePart::Capy => self.capy = Some(ReorderDrag::pickup((), event, grab)),
                _ => return None,
            }
            return Some(Update::consumed().with_capture().with_rebuild());
        }
        if let Some(drag) = self.capy.as_mut() {
            let tracked = drag.track(event, || 0);
            let step = tracked.intents_iter().next().copied();
            let mut update = tracked.flat_map(|_| Update::consumed());
            let position = match step {
                Some(ReorderStep::Dropped(point)) => point,
                Some(ReorderStep::Cancelled) => [-1.; 2],
                _ => return Some(update.with_consumed(true)),
            };
            self.capy = None;
            update.push_intent(AppIntent::from(UiAction::Phone { action: PhoneAction::CapyDrop { position } }));
            return Some(update.with_consumed(true));
        }
        let (drag, contact) = self.reorder.as_mut()?;
        let tracked = drag.track(event, || 0);
        let step = tracked.intents_iter().next().copied();
        let mut update = tracked.flat_map(|_| Update::consumed()).with_rebuild();
        let outcome = match step {
            Some(ReorderStep::Moved(point)) => contact.motion(&layout, tiles, point, true),
            Some(ReorderStep::Dropped(point)) => contact.finish(&layout, tiles, point),
            Some(ReorderStep::Cancelled) => contact.cancel(),
            None => return Some(update.with_consumed(true)),
        };
        if let PhoneBarOutcome::Move { tile, before } = outcome {
            update.push_intent(AppIntent::from(UiAction::Phone { action: PhoneAction::MoveTool { tile, before } }));
        }
        if matches!(step, Some(ReorderStep::Dropped(_) | ReorderStep::Cancelled)) || outcome == PhoneBarOutcome::Cancel {
            self.reorder = None;
        }
        Some(update.with_consumed(true))
    }

    fn slide(&mut self, ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, hit_rect: Rect, event: &PointerEvent) -> Option<Update<AppIntent>> {
        let mut reset = None;
        let (tile, context, change, mut out, began, released) = if event.phase == PointerPhase::Down {
            let Some(PhonePart::Slider(index)) = hit.and_then(|h| ctx.parts().phone(h)) else { return None };
            let snap = ctx.state().snapshot.clone()?;
            let layout = ctx.layout().resolved.as_ref()?.phone.clone()?;
            let tile = BrushSliderTile { id: index as u32, binding: binding(index) };
            let numeric = tile.binding.numeric_in(&snap.brush.tool_settings);
            let value = slider_value(&snap, tile.binding);
            let fill = resolve_slider_fill_and_text(&numeric, value).0;
            let bookmarks = if numeric.same_rules(&tile.binding.numeric()) {
                bookmark_values_for(&snap.settings.settings, snap.brush.brush.preset, tile.binding)
            } else { Vec::new() };
            let context = snap.brush.toolbar_context;
            let change = self.slider.begin(tile, numeric, context, event.pos, event.viewport, value, fill, hit_rect,
                phone_slider_geometry(&layout, index), &bookmarks, &snap.settings.localization);
            self.slider_gesture_id = crate::panels::alloc_slider_gesture_id();
            self.slider_setting_id = tile.binding.bound_setting(&snap.brush.tool_settings).map(|field| field.id);
            let mut out = Update::intent(brush_contact(tile.control(), ContactPhase::Down, self.slider_gesture_id)).with_capture().with_rebuild();
            if let Some(setting_id) = self.slider_setting_id
                && matches!(change, BrushSliderEvent::None)
            {
                out.push_intent(AppIntent::from(UiAction::ToolbarEdit {
                    context,
                    action: Box::new(UiAction::ToolSettingContact {
                        id: setting_id.into(),
                        phase: ContactPhase::Down,
                        value: Some(value),
                        gesture_id: self.slider_gesture_id,
                    }),
                }));
            }
            (tile, context, change, out, true, false)
        } else {
            let (tile, context) = self.slider.target()?;
            let mut released = false;
            let change = match event.phase {
                PointerPhase::Move => self.slider.move_pointer(event.pos, event.viewport),
                PointerPhase::Up => {
                    released = true;
                    let policy = ctx.state().window_chrome.chrome().double_click.for_source(event.source);
                    if self.slider.is_double_tap(event.pos, event.now_ns, policy) {
                        reset = ctx.state().snapshot.as_deref().and_then(|snap| tile.binding.bound_setting(&snap.brush.tool_settings)).map(|field| field.id);
                    }
                    self.slider.release(event.pos, event.viewport)
                }
                _ => self.slider.cancel(),
            };
            let out = if event.phase == PointerPhase::Move { Update::consumed() } else { Update::consumed().with_release().with_rebuild() };
            (tile, context, change, out, false, released)
        };
        let index = tile.id as usize;
        let gesture_id = self.slider_gesture_id;
        let setting_id = self.slider_setting_id;
        match change {
            BrushSliderEvent::Updated { value, commit, .. } => {
                self.scrub = (!commit).then_some((index, value));
                let phase = if commit {
                    ContactPhase::Up
                } else if began {
                    ContactPhase::Down
                } else {
                    ContactPhase::Move
                };
                let action = match setting_id {
                    Some(setting_id) => UiAction::ToolSettingContact {
                        id: setting_id.into(),
                        phase,
                        value: Some(value),
                        gesture_id,
                    },
                    None => tile.binding.action(value),
                };
                out.push_intent(AppIntent::from(UiAction::ToolbarEdit { context, action: Box::new(action) }));
                if commit {
                    out.push_intent(brush_contact(tile.control(), ContactPhase::Up, gesture_id));
                    self.slider_setting_id = None;
                }
                if let Some(id) = reset { out.push_intent(AppIntent::from(UiAction::ResetToolSetting { id: id.into() })); }
                out = out.with_rebuild();
            }
            BrushSliderEvent::Cancelled { origin_value } => {
                self.scrub = None;
                let action = match setting_id {
                    Some(setting_id) => UiAction::ToolSettingContact {
                        id: setting_id.into(),
                        phase: ContactPhase::Cancel,
                        value: Some(origin_value),
                        gesture_id,
                    },
                    None => tile.binding.action(origin_value),
                };
                out.push_intent(AppIntent::from(UiAction::ToolbarEdit { context, action: Box::new(action) }));
                out.push_intent(brush_contact(tile.control(), ContactPhase::Cancel, gesture_id));
                self.slider_setting_id = None;
            }
            BrushSliderEvent::None => {
                if released {
                    if let Some(setting_id) = setting_id {
                        out.push_intent(AppIntent::from(UiAction::ToolbarEdit {
                            context,
                            action: Box::new(UiAction::ToolSettingContact {
                                id: setting_id.into(),
                                phase: ContactPhase::Up,
                                value: None,
                                gesture_id,
                            }),
                        }));
                    }
                    if let Some(id) = reset { out.push_intent(AppIntent::from(UiAction::ResetToolSetting { id: id.into() })); }
                    self.slider_setting_id = None;
                }
            }
        }
        if event.phase != PointerPhase::Down && event.phase != PointerPhase::Move { self.scrub = None; }
        Some(out)
    }
}

fn activate(ctx: &mut CapyEventCtx<'_>, part: PhonePart, hit: LocalHit, rect: Rect, event: &PointerEvent) -> Update<AppIntent> {
    let Some(snap) = ctx.state().snapshot.clone() else { return Update::consumed() };
    let action = match part {
        PhonePart::Capy => PhoneAction::Capy,
        PhonePart::Settings => PhoneAction::ToolSettings,
        PhonePart::Tool(tile) => {
            let anchor = DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(tile) };
            let view = snap.phone_bar.as_deref().and_then(|bar| bar.tools.iter().find(|view| view.id == Some(tile)));
            if view.is_some_and(|view| view.menu) {
                return crate::popup::tool_menu(&snap, anchor, rect, (hit.mount, Some(part.node()))).map_or_else(Update::consumed, Update::intent);
            }
            if let Some(update) = ctx.tool_click(view.and_then(|view| Some((anchor, view.double_click.as_ref()?))), event) { return update; }
            PhoneAction::Tool { tile }
        }
        _ => return Update::consumed(),
    };
    Update::intent(AppIntent::from(UiAction::Phone { action }))
}

pub(crate) struct PhoneMenuComponent {
    contact: PhoneMenuContact,
    nav: ctk::InlineMenuNav<PhoneMenuPart>,
    page: (u64, usize),
    direction: std::cmp::Ordering,
    swiped: bool,
    carried: bool,
}

impl Default for PhoneMenuComponent {
    fn default() -> Self {
        Self { contact: PhoneMenuContact::default(), nav: ctk::InlineMenuNav::new(OverlayScroll::PhoneMenu.key()), page: (0, 0), direction: std::cmp::Ordering::Equal, swiped: false, carried: false }
    }
}

fn menu_open(snap: &UiSnapshot) -> bool { snap.layout.phone.menu && snap.phone_menu.is_some() }

pub(crate) fn menu_visible(ctx: &CapyCtx<'_>) -> bool {
    visible(ctx) && ctx.frame().snapshot.is_some_and(menu_open)
}

fn menu_frame(snap: &UiSnapshot, layout: &PhoneLayout, viewport: [f32; 2], theme: &layer_ui_kit::CapyTheme) -> Option<PhoneMenuFrame> {
    place_phone_menu(snap.phone_menu.as_deref()?, layout, viewport, theme)
}

pub(crate) fn menu_outline(state: &HostState, snap: &UiSnapshot, layout: &crate::host::LayoutTree) -> Option<(layer_ui::Bounds, Option<layer_ui::Bounds>)> {
    let phone = layout.resolved.as_ref()?.phone.as_ref().filter(|_| menu_open(snap))?;
    let placement = menu_frame(snap, phone, layout.viewport, &state.frame_theme(None))?.placement;
    Some((placement.bounds, placement.connection().map(|connection| connection.bounds)))
}

fn time_ms(now_ns: u64) -> u32 { (now_ns / 1_000_000) as u32 }

impl PhoneMenuComponent {
    pub(crate) fn build(&mut self, inputs: &mut BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
        let ctx = inputs.current_frame();
        let f = ctx.frame();
        let (Some(snap), Some(layout)) = (f.snapshot, phone_layout(ctx)) else { return };
        let (Some(view), Some(mount)) = (snap.phone_menu.as_deref(), out.mount_id(&ComponentKey::PhoneMenu)) else { return };
        let Some(frame) = menu_frame(snap, layout, f.viewport, &f.theme) else { return };
        let anchor = frame.placement.anchor;
        let surface = ctx.state().allocator.id_for(PropertyTarget::Surface(PHONE_MENU_NODE_ID));
        let navigation = &snap.layout.phone.menu_navigation;
        let (route, parent) = (navigation.current(), navigation.parent());
        let page = (ctk::hash_key(route.name()), navigation.depth());
        self.nav.show_page(page.0);
        if page != self.page {
            (self.direction, self.carried, self.swiped) = (page.1.cmp(&self.page.1), self.swiped, false);
            self.page = page;
        }
        let width = frame.geometry.list.width.max(1.);
        let reveal = out.settle_value(("phone-menu-reveal", route.name()), self.nav.reveal() * width, self.nav.tracking(), f.theme.metrics.motion.navigation) / width;
        let content = PhoneMenuContent {
            view, frame: &frame, route: &route, parent: parent.as_ref(), reveal, close_width: view.close_width,
            page: ctk::DialogPage { key: page.0, direction: self.direction, transform: ctk_scene::TransformId::ROOT },
            page_swipe: if self.carried { ctk::PageSwipe::Carried } else { ctk::PageSwipe::Rest }, page_key: PropertyTarget::PageLayer,
            viewport: f.viewport, capy_hit: bounds_to_rect(layout.capy_target), scroll: self.nav.scroll(), scrollbars: f.scrollbars, pool: &ctx.state().allocator, scroll_key: PropertyTarget::Scroll(OverlayScroll::PhoneMenu.key()),
        };
        let (mode, backdrop) = ctx.state().glass.surface_state(GlassSurfaceId::Header, false);
        let label = snap.settings.localization.text(MessageId::MENU_MAIN_MENU);
        let parts = out.surface(PHONE_MENU_NODE_ID, f.theme.metrics.motion.menu(), surface, [anchor.x + anchor.width * 0.5, anchor.y + anchor.height * 0.5],
            |out| mount_phone_menu(out, ComponentKey::PhoneMenu, mount, &f.theme, &content, GlassState::new(mode, backdrop), &label));
        inputs.publish((mount, parts), |ctx, (mount, parts)| ctx.state().parts_builder.publish(mount, crate::targets::MountedParts::PhoneMenu(parts)));
    }

    pub(crate) fn handle_pointer(&mut self, ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, event: &PointerEvent, interaction: Interaction) -> Update<AppIntent> {
        let Some(snap) = ctx.state().snapshot.clone() else { return Update::ignored() };
        let navigation = &snap.layout.phone.menu_navigation;
        let route = navigation.current();
        let width = ctx.layout().resolved.as_ref().and_then(|r| r.phone.as_ref())
            .and_then(|layout| menu_frame(&snap, layout, ctx.layout().viewport, &ctx.state().frame_theme(None)))
            .map_or(1., |frame| frame.geometry.list.width);
        let time = time_ms(event.device_ns);
        match event.phase {
            PointerPhase::Down => {
                let Some(part) = hit.and_then(|hit| ctx.parts().phone_menu(hit)) else { return Update::ignored() };
                if part == PhoneMenuPart::Outside { return Update::consumed(); }
                if let Some(hit) = part.hit() { self.contact.press(&route, hit); } else { self.contact.cancel_press(); }
                self.contact.begin_swipe_at(&route, time, navigation.parent().is_some());
                self.nav.press(part, event.pos);
                Update::consumed().with_capture()
            }
            PointerPhase::Move => {
                let contact = &mut self.contact;
                let split = |delta, past_slop| match contact.sample_swipe(delta, width, past_slop, false, time) {
                    PhoneMenuSwipe::Back(progress) => ctk::InlineMenuSample::Reveal(progress),
                    PhoneMenuSwipe::Scroll | PhoneMenuSwipe::Pending => ctk::InlineMenuSample::Pending,
                };
                match self.nav.drag(event, split) {
                    None => Update::ignored(),
                    Some(true) => Update::consumed().with_rebuild(),
                    Some(false) => Update::consumed(),
                }
            }
            PointerPhase::Up => {
                let Some(release) = self.nav.release() else { return Update::ignored() };
                let settle = self.contact.release_swipe(&route, time, width, false);
                let update = Update::consumed().with_release().with_rebuild();
                let part = match release {
                    ctk::InlineMenuRelease::Revealed => {
                        self.swiped = settle.action.is_some();
                        return settle.action.map_or(update, |action| Update::intent(AppIntent::from(UiAction::Phone { action })).with_release().with_rebuild());
                    }
                    ctk::InlineMenuRelease::Released(part) => part,
                };
                let accepted = part.hit().is_some_and(|hit| self.contact.release(&route, &hit, interaction.is_hovered()));
                match accepted.then(|| menu_action(&snap, &route, part)).flatten() {
                    Some(action) => Update::intent(AppIntent::from(action)).with_release().with_rebuild(),
                    None => update,
                }
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                self.nav.cancel();
                self.contact.cancel_press();
                self.contact.begin_swipe();
                Update::consumed().with_release().with_rebuild()
            }
        }
    }
}

impl PhoneMenuComponent {
    pub(crate) fn scroll_mut(&mut self) -> &mut ctk::ScrollView { self.nav.scroll_mut() }

    pub(crate) fn key(&mut self, ctx: &CapyEventCtx<'_>, key: &ctk::KeyPress) -> Update<AppIntent> {
        let Some(snap) = ctx.state().snapshot.clone() else { return Update::ignored() };
        let Some(view) = snap.phone_menu.as_deref() else { return Update::ignored() };
        let route = snap.layout.phone.menu_navigation.current();
        let parts: Vec<_> = phone_menu_parts(view, &route).into_iter().filter(|part| menu_action(&snap, &route, *part).is_some()).collect();
        let focused = ctx.focused().and_then(|node| parts.iter().position(|part| part.node() == node));
        let focus = |index: usize| parts.get(index).map_or_else(Update::consumed, |part| Update::consumed().with_focus(part.node()));
        let activate = |part: Option<&PhoneMenuPart>| part.and_then(|part| menu_action(&snap, &route, *part))
            .map_or_else(Update::consumed, |action| Update::intent(AppIntent::from(action)).with_rebuild());
        match ctk::InlineMenuNav::<PhoneMenuPart>::key(key, focused, parts.len()) {
            ctk::InlineMenuKey::Back => Update::intent(AppIntent::from(UiAction::Phone { action: PhoneAction::MenuBack { route } })).with_rebuild(),
            ctk::InlineMenuKey::Focus(index) => focus(index),
            ctk::InlineMenuKey::Open(index) => activate(index.and_then(|index| parts.get(index)).filter(|part| matches!(part, PhoneMenuPart::Row(_) | PhoneMenuPart::Switcher))
                .filter(|part| matches!(menu_action(&snap, &route, **part), Some(UiAction::Phone { action: PhoneAction::MenuSelect { .. } | PhoneAction::MenuOpen { .. } })))),
            ctk::InlineMenuKey::Activate(index) => activate(index.and_then(|index| parts.get(index))),
            ctk::InlineMenuKey::Ignored => Update::ignored(),
        }
    }
}

fn menu_action(snap: &UiSnapshot, route: &layer_ui::PhoneMenuRoute, part: PhoneMenuPart) -> Option<UiAction> {
    let view = snap.phone_menu.as_deref()?;
    let row = |position: [usize; 2]| view.pages.iter().find(|page| page.id == *route)?.sections.get(position[0])?.get(position[1]);
    match part {
        PhoneMenuPart::Strip(index) => view.strip.get(index)?.action.clone(),
        PhoneMenuPart::Back => Some(UiAction::Phone { action: PhoneAction::MenuBack { route: route.clone() } }),
        PhoneMenuPart::Row(position) => {
            let row = row(position)?;
            row.target.clone().map(|route| UiAction::Phone { action: PhoneAction::MenuSelect { route } }).or_else(|| row.action.clone())
        }
        PhoneMenuPart::Close(position) => Some(row(position)?.close.as_ref()?.action.clone()),
        PhoneMenuPart::Switcher => Some(view.switcher.as_ref()?.action.clone()),
        PhoneMenuPart::SwitcherChoice(index) => view.switcher.as_ref()?.choices.get(index)?.action.clone(),
        PhoneMenuPart::SwitcherOptions => view.switcher.as_ref()?.options.action.clone(),
        PhoneMenuPart::Page | PhoneMenuPart::Outside => None,
    }
}

#[cfg(test)]
#[path = "phone/tests.rs"]
pub(crate) mod tests;
