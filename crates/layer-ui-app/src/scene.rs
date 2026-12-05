use std::sync::Arc;
use std::time::Duration;

use accesskit::ActionRequest;
use ctk::a11y::TreeBuilder;
use ctk::{
    AnimProp, AnimTarget, Animation, Component, ComponentInput, Components, LocalHit, PodDamageTracker,
    PointerPhase, RoutedHit, SceneAssembly, Transition, Update, hash_key,
};
use ctk_scene::{EffectId, Rect};
use layer_ui::{LayoutResolveInput, Panel, ResolvedLayout, UiSnapshot};
use layer_ui_kit::{BUBBLE_SPRING, CAPY_METRICS, CapyTheme};

use crate::a11y;
use crate::bubbles::{self, BubbleComponent, BubblesController};
use crate::drawers::{
    DrawerComponent, all_drawers, drawer_column_group, settle_drawer_transitions, sync_drawer_transitions,
};
use crate::glass::GlassSurfaceId;
use crate::header::{self, HeaderComponent, resolve_header_geometry_with_order};
use crate::hit::{ComponentKey, DrawerId, PanelSlot};
use crate::host::{BuildFrameCtx, BuiltScene, CapyCtx, CapyEventCtx, HostState, ZEN_FADE_DURATION_NS};
use crate::inventory::WorkspaceInventory;
use crate::overlays::{
    build_canvas_overlay, build_popups_overlay, canvas_overlay_fingerprint, canvas_overlay_visible,
    close_menu_in, handle_canvas_pointer, handle_popups_key, handle_popups_pointer,
    is_active_menu_valid, popups_overlay_fingerprint, popups_overlay_visible,
};
use crate::panel_ctx::PanelRenderOutput;
use crate::panels::navigator::NavigatorOverviewSpec;
use crate::panels::{AppIntent, BUILTIN_PANELS, PanelEvent};
use crate::property_nodes::{PropertyTarget, ScenePropertyNodes};
use crate::targets::extract_scene_bindings;
use crate::workspace::{self, GroupComponent, WorkspaceController};

pub(crate) enum CapyComponent {
    Header(Box<HeaderComponent>), Bridges, CollapsedColumn(u32), Group(GroupComponent),
    Workspace, DropHint, Drawer(DrawerComponent), Bubble(BubbleComponent), Canvas, Popups,
    Panel(PanelSlot, Panel),
}

impl CapyComponent {
    pub(crate) fn has_active_slide(&self) -> bool {
        match self {
            Self::Group(g) => g.has_active_slide(),
            Self::Header(h) => h.has_active_slide(),
            Self::Drawer(d) => d.has_active_slide(),
            _ => false,
        }
    }
    pub(crate) fn from_key(key: &ComponentKey) -> Self {
        use ComponentKey as K;
        match *key {
            K::Header => Self::Header(Box::default()), K::Bridges => Self::Bridges,
            K::CollapsedColumn(id) => Self::CollapsedColumn(id),
            K::Group(id) => Self::Group(GroupComponent::new(id)),
            K::Workspace => Self::Workspace, K::DropHint => Self::DropHint,
            K::Drawer(id) => Self::Drawer(DrawerComponent::new(id)), K::Bubble(id) => Self::Bubble(BubbleComponent::new(id)),
            K::Canvas => Self::Canvas, K::Popups => Self::Popups,
            K::Panel(slot, panel) => Self::Panel(slot, panel),
        }
    }
}

impl Component for CapyComponent {
    type Key = ComponentKey;
    type BuildCtx<'a> = CapyCtx<'a>;
    type EventCtx<'a> = CapyEventCtx<'a>;
    type Target = LocalHit;
    type Msg = AppIntent;

    fn key(&self) -> ComponentKey {
        use ComponentKey as K;
        match self {
            Self::Header(_) => K::Header, Self::Bridges => K::Bridges,
            Self::CollapsedColumn(id) => K::CollapsedColumn(*id), Self::Group(g) => K::Group(g.id),
            Self::Workspace => K::Workspace, Self::DropHint => K::DropHint,
            Self::Drawer(d) => K::Drawer(d.id), Self::Bubble(b) => K::Bubble(b.id),
            Self::Canvas => K::Canvas, Self::Popups => K::Popups,
            Self::Panel(slot, p) => K::Panel(*slot, *p),
        }
    }
    fn visible(&self, ctx: &CapyCtx<'_>) -> bool {
        match self {
            Self::Header(_) => true, Self::Bridges => workspace::bridges_visible(ctx),
            Self::CollapsedColumn(id) => workspace::collapsed_column_visible(*id, ctx),
            Self::Group(g) => g.visible(ctx), Self::Workspace => workspace::workspace_visible(ctx),
            Self::DropHint => workspace::drop_hint_visible(ctx), Self::Drawer(d) => d.visible(ctx),
            Self::Bubble(b) => bubbles::bubble_visible(b.id, ctx),
            Self::Canvas => canvas_overlay_visible(ctx), Self::Popups => popups_overlay_visible(ctx),
            Self::Panel(_, _) => false,
        }
    }
    fn translation(&self, ctx: &CapyCtx<'_>) -> [f32; 2] {
        match self {
            Self::Group(g) => g.translation(ctx),
            Self::Bubble(b) => bubbles::bubble_translation(b.id, ctx),
            _ => [0.0, 0.0],
        }
    }
    fn fingerprint(&self, ctx: &CapyCtx<'_>) -> u64 {
        match self {
            Self::Header(h) => h.fingerprint(ctx), Self::Bridges => workspace::bridges_fingerprint(ctx),
            Self::CollapsedColumn(id) => workspace::collapsed_column_fingerprint(*id, ctx),
            Self::Group(g) => g.fingerprint(ctx), Self::Workspace => workspace::workspace_fingerprint(ctx),
            Self::DropHint => workspace::drop_hint_fingerprint(ctx), Self::Drawer(d) => d.fingerprint(ctx),
            Self::Bubble(b) => bubbles::bubble_fingerprint(b.id, ctx),
            Self::Canvas => canvas_overlay_fingerprint(ctx),
            Self::Popups => popups_overlay_fingerprint(ctx), Self::Panel(_, _) => 0,
        }
    }
    fn build(&mut self, ctx: &CapyCtx<'_>, out: &mut crate::retained::CapyPaintCtx<'_>) {
        match self {
            Self::Header(h) => h.build(ctx, out), Self::Bridges => workspace::build_bridges(ctx, out),
            Self::CollapsedColumn(id) => workspace::build_collapsed_column(*id, ctx, out),
            Self::Group(g) => g.build(ctx, out), Self::Workspace => workspace::build_workspace(ctx, out),
            Self::DropHint => workspace::build_drop_hint(ctx, out), Self::Drawer(d) => d.build(ctx, out),
            Self::Bubble(b) => b.build(ctx, out),
            Self::Canvas => build_canvas_overlay(ctx, out),
            Self::Popups => build_popups_overlay(ctx, out), Self::Panel(_, _) => {}
        }
    }
    fn accessibility(&self, ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
        match self {
            Self::Canvas => a11y::canvas::emit(ctx, tree),
            Self::Popups => a11y::popups::emit(ctx, tree),
            _ => {}
        }
    }

    fn handle(
        &mut self, ctx: &mut CapyEventCtx<'_>, hit: Option<&RoutedHit<LocalHit, ComponentKey>>,
        hit_rect: Rect, input: ComponentInput<'_>,
    ) -> Update<AppIntent> {
        use ComponentInput as I;
        let hit_target = hit.map(|h| h.target);
        let down_hit = matches!(input, I::Pointer(ev, _) if ev.phase == PointerPhase::Down)
            .then_some(hit_target).flatten();
        match (self, input) {
            (Self::Header(h), I::Pointer(ev, inter)) => {
                h.handle_pointer(ctx, hit_target, hit_rect, ev, inter)
            }
            (component @ (Self::Header(_) | Self::Canvas), I::Key(key)) if crate::panels::activation_key(key) => {
                let Some(node) = ctx.focused() else { return Update::ignored() };
                component.accessibility_action(ctx, &ActionRequest {
                    action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: node, data: None,
                }).unwrap_or_else(Update::ignored)
            }
            (Self::CollapsedColumn(_), I::Pointer(ev, _)) => {
                workspace::handle_collapsed_column_pointer(ctx.state(), down_hit, ev)
            }
            (Self::Group(g), I::Pointer(ev, _)) => g.handle_pointer(ctx.state(), down_hit, ev),
            (Self::Workspace, I::Pointer(ev, _)) => {
                WorkspaceController::handle_pointer_in(ctx.state_mut(), ev, down_hit)
            }
            (Self::Drawer(d), I::Pointer(ev, _)) => d.handle_pointer(ctx.state(), down_hit, ev),
            (Self::Bubble(_), I::Pointer(ev, _)) => {
                BubblesController::handle_pointer_in(ctx.state_mut(), ev, down_hit)
            }
            (Self::Canvas, I::Pointer(ev, inter)) => handle_canvas_pointer(ctx, hit_target, ev, inter),
            (Self::Popups, I::Pointer(ev, _)) => handle_popups_pointer(ctx, down_hit, ev),
            (Self::Popups, I::Key(key)) => handle_popups_key(ctx, key, ctx.now_ns()),
            (Self::Popups, I::Ime(ime)) => {
                let s = ctx.state_mut();
                let action = s.command_search.handle_ime(ime);
                crate::overlays::search_update(s, action)
            }
            (Self::Panel(slot, panel), input) => {
                let Some(mount) = hit_target.map(|h| h.mount)
                    .or_else(|| ctx.state().panels.mount_for(*slot, *panel))
                else { return Update::ignored() };
                let part = |h: Option<LocalHit>| h.and_then(|x| ctx.state().parts.panel_for_mount(mount, x));
                match input {
                    I::Pointer(ev, interaction) => {
                        let over = interaction.is_hovered();
                        let p = if ev.phase == PointerPhase::Up && over {
                            hit_target.and_then(|h| ctx.state().parts.with_panel(h, |_, part| {
                                part.is_button().then(|| part.clone())
                            }).flatten())
                        } else { part(down_hit) };
                        let mut update = ctx.with_panel(mount, |v, pc| {
                            v.event(PanelEvent::Pointer { event: ev, part: p.as_ref(), hit_rect, ctx: pc })
                        });
                        if !update.consumed && let Some(hit) = hit_target
                            && ctx.state().parts.with_panel(hit, |_, part| part.is_button()) == Some(true)
                        {
                            update.merge(ctk::button_pointer_update(ev.phase, over, || {
                                ctx.activate_panel_hit(hit).unwrap_or_else(Update::ignored)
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
                    I::Scroll(s) => part(hit_target).and_then(|p| {
                        ctx.state_mut().panels.get_mut_by_mount(mount)
                            .map(|v| v.event(PanelEvent::Scroll { delta: s.delta, modifiers: s.modifiers, part: &p }))
                    }).unwrap_or_else(Update::ignored),
                    I::Key(key) => {
                        let focused = ctx.focused();
                        ctx.with_panel(mount, |v, pc| v.event(PanelEvent::Key { key, focused, ctx: pc }))
                    }
                    I::Ime(ime) => ctx.state_mut().panels.get_mut_by_mount(mount)
                        .map_or_else(Update::ignored, |v| v.event(PanelEvent::Ime(ime))),
                    I::FocusLost(node) => ctx.state_mut().panels.get_mut_by_mount(mount)
                        .map_or_else(Update::ignored, |v| v.event(PanelEvent::FocusLost(node))),
                }
            }
            _ => Update::ignored(),
        }
    }

    fn accessibility_action(
        &mut self, ctx: &mut CapyEventCtx<'_>, req: &ActionRequest,
    ) -> Option<Update<AppIntent>> {
        match self {
            Self::Header(_) => header::accessibility_action(ctx, req),
            Self::CollapsedColumn(id) => a11y::panels::action_collapsed_column(*id, ctx, req),
            Self::Group(g) => a11y::panels::action_group(g.id, ctx, req),
            Self::Drawer(d) => a11y::panels::action_drawer(d.id, ctx, req),
            Self::Bubble(b) => bubbles::accessibility_action(b.id, ctx, req),
            Self::Canvas => a11y::canvas::action(ctx, req),
            Self::Popups => a11y::popups::action(ctx, req),
            Self::Panel(slot, panel) => a11y::panels::action_panel(*slot, *panel, ctx, req),
            _ => None,
        }
    }
}

pub(crate) fn update_snapshot(
    state: &mut HostState, components: &mut Components<CapyComponent>, next: Arc<UiSnapshot>, now_ns: u64,
) -> bool {
    let had_snapshot = state.snapshot.is_some();
    if !had_snapshot { state.pending_full_redraw = true; }
    state.platform = next.settings.platform;
    let reduced_motion = state.reduced_motion_override.unwrap_or(next.settings.reduced_motion);
    state.motion.set_reduced_motion(reduced_motion);
    components.set_reduced_motion(reduced_motion);
    let snap_changed = state.generations.update_from_snapshot(state.snapshot.as_deref(), &next);
    if let Some(prev) = state.snapshot.as_deref() && !Arc::ptr_eq(&prev.layout, &next.layout) {
        let (pl, nl) = (&prev.layout.workspace.layout, &next.layout.workspace.layout);
        let custom = state.resolved.as_ref().into_iter().flat_map(|r| &r.groups)
            .map(|g| g.active).filter(|p| matches!(p, Panel::CustomToolbar(_)));
        for panel in BUILTIN_PANELS.iter().copied().chain(custom) {
            state.panel_config_gens.advance_if(panel, pl.panel(panel).ok() != nl.panel(panel).ok());
        }
    }

    let (ws_rec, ws_tx) = state.workspace.reconcile(next.acked_action_seq);
    let bubble_tx = state.bubbles.reconcile(next.acked_action_seq);
    state.bubbles.retain_stamp_previews(&next);
    let prev_rename = state.panels.inline_rename_focus_node();
    let preferred_rename_mount = components.focused_owner()
        .and_then(|key| components.mounts().get(&key));
    let panels_rec = state.panels.reconcile_all(&next, state.last_scale, preferred_rename_mount);
    let next_rename = state.panels.inline_rename_focus_node();
    if next_rename != prev_rename {
        if let Some(node) = next_rename {
            components.set_focus(Some(node));
            components.focus_mut().set_focused_takes_text(true);
        } else if prev_rename.is_some() && components.focused_node() == prev_rename {
            components.set_focus(Some(a11y::DRAWING_CANVAS_NODE_ID));
        }
    }
    let reconciled = ws_rec || bubble_tx.is_some();
    for tx in ws_tx.into_iter().chain(bubble_tx) { state.motion.clear_local_offset(tx); }
    if reconciled && state.settle_moving_glass() { state.generations.bump_glass(); }

    let zen_now = next.layout.workspace.zen_mode;
    if had_snapshot && zen_now != state.last_zen_mode {
        let fade = Transition::new(
            AnimProp::Opacity, CAPY_METRICS.motion.ease_out, Duration::from_nanos(ZEN_FADE_DURATION_NS),
        );
        let (from, to) = if zen_now { (1.0, 0.0) } else { (0.0, 1.0) };
        let zen_id = state.zen_effect_id;
        state.shell.motion.start(Animation::tween(
            AnimTarget::Effect(zen_id), fade, [from, 0.0], [to, 0.0], now_ns,
        ));
        for idx in 0..32u32 { state.shell.glass.mark_moving(GlassSurfaceId::HeaderBar(idx)); }
        state.generations.bump_glass();
    }
    state.last_zen_mode = zen_now;

    sync_drawer_transitions(state, &next, now_ns);

    for p in next.bubble_placements.iter() {
        if let Some(tx) = state.property_nodes.transform(&PropertyTarget::Bubble(p.id)) && p.homing {
            let prev = state.snapshot.as_ref()
                .and_then(|s| s.bubble_placements.iter().find(|x| x.id == p.id))
                .map_or(p.center, |x| x.center);
            let anim = Animation::spring(
                AnimTarget::Transform(tx), AnimProp::Translation, BUBBLE_SPRING, prev, p.center, now_ns,
            );
            if state.motion.retarget(anim) {
                state.glass.mark_moving(GlassSurfaceId::Bubble(p.id));
                state.generations.bump_glass();
            }
        }
    }

    let search = next.command_search.as_ref().as_ref();
    let param_key = search.and_then(|s| s.parameter.as_ref()).map(|p| p.id.as_str());
    let init_q = search.and_then(|s| s.parameter.as_ref()).and_then(|p| p.parameter.as_ref())
        .map(|pm| pm.text.as_str()).or_else(|| search.map(|s| s.query.as_str())).unwrap_or("");
    match state.command_search.sync(search.is_some(), param_key, init_q, CAPY_METRICS.typography.body.size) {
        Some(true) => { components.set_focus(Some(a11y::COMMAND_SEARCH_NODE_ID)); }
        Some(false) if components.focused_node() == Some(a11y::COMMAND_SEARCH_NODE_ID) => {
            components.set_focus(Some(a11y::DRAWING_CANVAS_NODE_ID));
        }
        _ => {}
    }

    let stale = !is_active_menu_valid(state, components.mounts(), &next, false);
    if stale {
        let mut out = ctk::WindowOutcome::default();
        close_menu_in(components, state, now_ns, &mut out);
    }

    let previous = state.snapshot.replace(next);
    let refreshed = !stale && crate::overlays::refresh_active_menu(state, previous.as_deref());
    snap_changed || reconciled || panels_rec || stale || refreshed
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_scene_inner(
    state: &mut HostState, components: &mut Components<CapyComponent>, damage: &mut PodDamageTracker,
    viewport: [f32; 2], scale: f32, theme: CapyTheme, now_ns: u64,
    mut inventory: Option<&mut WorkspaceInventory>,
) -> BuiltScene {
    let (viewport, scale) = ([viewport[0].max(1.0), viewport[1].max(1.0)], scale.max(0.5));
    (state.last_viewport, state.last_scale) = (viewport, scale);
    state.popups.set_viewport(Rect::new(0.0, 0.0, viewport[0], viewport[1]));
    let chrome = state.window_chrome.chrome();
    let window_control_states = state.window_control_states(components);
    let mut assembly =
        SceneAssembly::new(state.allocator.build_tree(), viewport, scale, chrome.outer_corner_radius);
    let mut output = PanelRenderOutput::default();
    let mut property_nodes = ScenePropertyNodes::default();

    let snapshot = state.snapshot.clone();
    let (mut motion_settled, snapshot_missing) = (false, snapshot.is_none());
    let zen = snapshot.as_ref().is_some_and(|s| s.layout.workspace.zen_mode);
    let zen_opacity = if zen { 0.0 } else { 1.0 };
    let zen_effect = assembly.effects.push(Some(EffectId::ROOT), zen_opacity);
    state.zen_effect_id = zen_effect;
    damage.begin_frame();

    let (dark, colors_fp) = (theme.palette.dark, theme.colors_fingerprint());
    components.sync_transition_theme(colors_fp);
    let opt_layout = state.workspace.optimistic_layout().cloned();
    let (mut header_geom, mut resolved_owned, mut optimistic_sdr) = (None, None, None);

    let scene_keys = if let Some(snap) = snapshot.as_ref() {
        header_geom = Some(resolve_header_geometry_with_order(
            snap, viewport[0], chrome, &theme.metrics, Some(&state.system_status), state.window_control_order,
        ));
        let mut resolved = opt_layout.as_ref().map_or_else(
            || snap.layout_input.resolve(viewport).with_panel_bridges(),
            |l| {
                LayoutResolveInput::from(l.clone())
                    .with_phone(snap.layout.phone.clone())
                    .resolve(viewport)
                    .with_panel_bridges()
            },
        );
        let previous_motion: Vec<_> = state.workspace.animating_surfaces().collect();
        state.workspace.interpolate_layout(state.resolved.as_ref(), &mut resolved, now_ns, state.motion.reduced_motion(), snap.acked_action_seq);
        let current_motion: Vec<_> = state.workspace.animating_surfaces().collect();
        for id in current_motion {
            if state.shell.glass.mark_moving(id) { state.generations.bump_glass(); }
        }
        for id in previous_motion.into_iter().filter(|id| !state.workspace.surface_animating(*id)) {
            let rev = state.shell.next_chrome_rev();
            if state.shell.glass.mark_settled(id, rev) { state.generations.bump_glass(); }
        }
        state.panel_vectors.resolve(&mut resolved, scale);
        if let Some(inv) = inventory.as_deref_mut() {
            let w = resolved.work_area;
            (inv.viewport, inv.scale, inv.work_area) = (viewport, scale, [w.x, w.y, w.width, w.height]);
        }
        motion_settled |= settle_drawer_transitions(state, now_ns);
        state.shell.settle_elapsed_motion(now_ns, |_| None);
        for group in &resolved.groups {
            let prev = state.resolved.as_ref().and_then(|r| r.groups.iter().find(|g| g.id == group.id));
            state.group_gens.advance_if(group.id, prev != Some(group));
        }
        state.workspace.retain_tabs(|id| resolved.groups.iter().any(|g| g.id == id && g.tabs_visible)
            || all_drawers(snap).any(|d| d.tabs.as_ref().is_some_and(|t| t.group == id)));
        let keys = scene_component_keys(state, snap, &resolved);
        optimistic_sdr = state.panels.optimistic_sdr();
        resolved_owned = Some(resolved);
        keys
    } else {
        static_component_keys()
    };

    let mut unmount_out = ctk::WindowOutcome::default();
    let (unmount_upd, unmount_tr) = {
        let mut ev_ctx = CapyEventCtx::new(state, &[], components.focused_node(), now_ns);
        components.sync_order_with_ctx(&scene_keys, &mut ev_ctx, now_ns, CapyComponent::from_key)
    };
    state.apply_capture_transition(unmount_tr, None, &mut unmount_out);
    state.apply_update(components, unmount_upd, &mut unmount_out);
    state.parts.retain_live(components.mounts());
    let prev_rename = state.panels.inline_rename_focus_node();
    let preferred_rename_mount = components.focused_owner()
        .and_then(|key| components.mounts().get(&key));
    state.panels.sync_mounts(
        components.mounts(), &scene_keys, snapshot.as_deref(), scale, preferred_rename_mount,
    );
    let next_rename = state.panels.inline_rename_focus_node();
    if next_rename != prev_rename {
        if let Some(node) = next_rename {
            components.set_focus(Some(node));
            components.focus_mut().set_focused_takes_text(true);
        } else if prev_rename.is_some() && components.focused_node() == prev_rename {
            components.set_focus(Some(a11y::DRAWING_CANVAS_NODE_ID));
        }
    }
    if state.popups.is_opener_stale(components.mounts()) {
        close_menu_in(components, state, now_ns, &mut unmount_out);
    }
    if unmount_out.glass_changed { state.generations.bump_glass(); }

    let effective_layout = snapshot.as_deref().map(|s| opt_layout.as_ref().unwrap_or(&s.layout.workspace.layout));
    let mut splice = assembly.splice_target();
    let frame = BuildFrameCtx {
        snapshot: snapshot.as_deref(), effective_layout, resolved: resolved_owned.as_ref(),
        header_geometry: header_geom.as_ref(), theme, colors_fp, dark, chrome, window_control_states,
        zen_effect, optimistic_sdr, viewport, scale, want_inventory: inventory.is_some(),
        show_scrollbars: state.show_scrollbars(), system_status: &state.system_status, now_ns, window_control_order: state.window_control_order,
    };
    components.build_scene_with_time(
        &CapyCtx::build(state, frame), viewport, scale, now_ns, &mut splice,
        |comp, subtree, tr| {
        if let Some(tx) = subtree.root_transform {
            let target = match comp {
                CapyComponent::CollapsedColumn(id) => Some(PropertyTarget::CollapsedColumn(*id)),
                CapyComponent::Group(g) => Some(PropertyTarget::Group(g.id)),
                CapyComponent::Drawer(d) => {
                    if let Some(g) = snapshot.as_deref().and_then(|s| drawer_column_group(s, d.id)) {
                        property_nodes.insert_transform(PropertyTarget::Group(g), tx);
                    }
                    Some(PropertyTarget::Drawer(d.id))
                }
                CapyComponent::Bubble(b) => Some(PropertyTarget::Bubble(b.id)),
                _ => None,
            };
            if let Some(t) = target { property_nodes.insert_transform(t, tx); }
        }
        let panel_out = match comp {
            CapyComponent::Group(g) => {
                if let (Some(ws), Some(pi)) = (inventory.as_deref_mut(), g.inventory.as_ref()) {
                    ws.insert(pi.translated(tr[0], tr[1]));
                }
                Some(&g.panel_output)
            }
            CapyComponent::Drawer(d) => Some(&d.panel_output),
            CapyComponent::Bubble(b) => b.panel_output.as_deref(),
            _ => None,
        };
        if let Some(out) = panel_out {
            output.requested_thumbnails.extend_from_slice(&out.requested_thumbnails);
            output.requested_brush_swatches.extend_from_slice(&out.requested_brush_swatches);
            output.requested_toolbar_stamp |= out.requested_toolbar_stamp;
            if let Some(receipt) = out.toolbar_transient {
                output.toolbar_transient = Some(receipt.translated(tr[0], tr[1]));
            }
            for id in &out.requested_filter_previews {
                if !output.requested_filter_previews.contains(id) { output.requested_filter_previews.push(id.clone()); }
            }
            if let Some(request) = &out.waveform_request { output.waveform_request = Some(request.clone()); }
            output.navigator_overviews.extend(out.navigator_overviews.iter().map(|ov| NavigatorOverviewSpec {
                overview_rect: ov.overview_rect.translate(tr[0], tr[1]),
                clip_rect: ov.clip_rect.translate(tr[0], tr[1]), ..*ov
            }));
        }
        damage.record_subtree(comp.key(), subtree, tr, &CAPY_METRICS.elevation, CAPY_METRICS.dirty_expand_pad);
    });

    extract_scene_bindings(&assembly.hits, &state.parts, &mut property_nodes);
    state.panels.sync_rename_box();
    if let Some(snap) = snapshot.as_deref() {
        for id in snap.bubbles.iter().flat_map(|b| b.view.brush_previews()) {
            if (!state.panels.shared.brush_swatches.contains_key(&id)
                || state.panels.shared.brush_swatch_gen.get(&id).copied() != Some(snap.brush.toolbar_context_generation))
                && !output.requested_brush_swatches.contains(&id)
            {
                output.requested_brush_swatches.push(id);
            }
        }
        if !output.requested_brush_swatches.is_empty() {
            state.panels.mark_brush_swatches_requested(
                &output.requested_brush_swatches,
                snap.brush.toolbar_context_generation,
            );
        }
        state.panels.shared.desired_waveform_key = output.waveform_request.as_ref().map(|source| source.revision);
        state.workspace.sync_drag_transform(resolved_owned.as_ref(), &property_nodes);
        for (target, &tx) in &property_nodes.transforms {
            if let PropertyTarget::Bubble(id) = *target { state.bubbles.sync_drag_transform(id, tx); }
        }
        for (&key, b) in &property_nodes.scrolls {
            state.panels.on_scroll_built(key, *b);
            state.motion.rebind_scroll_fling(key, b.scroll_id, b.transform_id, b.max_scroll_y);
        }
        (state.header_geometry, state.resolved) = (header_geom, resolved_owned);
    }
    let property_nodes = Arc::new(property_nodes);
    state.property_nodes = Arc::clone(&property_nodes);

    let force_full = snapshot_missing || std::mem::take(&mut state.pending_full_redraw);
    let surface_hash = hash_key((
        viewport.map(f32::to_bits), scale.to_bits(), dark, colors_fp, chrome, zen_opacity.to_bits(),
    ));
    let (mut scene, hits, still_backdrops) = assembly.finalize(
        viewport, chrome.outer_corner_radius, surface_hash, force_full, now_ns, damage, &state.motion,
    );
    scene.hit_regions.1 = output.toolbar_transient;
    state.hits = hits;
    components.reconcile_long_press_target(&state.hits);
    let pruned_upd = components.drain_pruned_focus(&mut CapyEventCtx::new(
        state, &[], components.focused_node(), now_ns,
    ));
    state.apply_update(components, pruned_upd, &mut unmount_out);
    if let Some(snap) = snapshot.as_deref()
        && !is_active_menu_valid(state, components.mounts(), snap, true)
    {
        close_menu_in(components, state, now_ns, &mut unmount_out);
    }
    let (mut actions, mut effects) = (Vec::new(), Vec::new());
    let card_measure_key = state.generations.stamp(crate::retained::CHROME_DEP_THEME | crate::retained::CHROME_DEP_LOCALIZATION
        | crate::retained::panel_deps_mask(crate::panels::panel_deps(Panel::Layers).union(crate::panels::panel_deps(Panel::Properties))));
    if let Some(action) = state.bubbles.measure_card(snapshot.as_deref(), card_measure_key, &theme.metrics) { actions.push(action); }
    let bar_measure_key = state.generations.stamp_with(
        crate::retained::CHROME_DEP_CANVAS_BAR | crate::retained::CHROME_DEP_THEME, snapshot.is_some());
    if bar_measure_key != state.canvas_bar_measure_key {
        let measure = snapshot.as_deref().and_then(|snap| snap.canvas_bar.as_ref().as_ref()
            .map(|bar| layer_ui_kit::components::header::canvas_bar_measure(bar, &theme)));
        if measure != state.last_canvas_bar_measure {
            if let Some(measure) = &measure { actions.push(layer_ui::UiAction::MeasureCanvasBar { measure: measure.clone() }); }
            state.last_canvas_bar_measure = measure;
        }
        state.canvas_bar_measure_key = bar_measure_key;
    }
    for op in unmount_out.ops {
        match op {
            ctk::UpdateOp::Intent(AppIntent::Ui(a)) => actions.push(a),
            ctk::UpdateOp::Effect(e) => effects.push(e),
            _ => {}
        }
    }
    let PanelRenderOutput { requested_thumbnails, requested_brush_swatches, requested_toolbar_stamp,
        requested_filter_previews, waveform_request, navigator_overviews, .. } = output;
    BuiltScene {
        scene, still_backdrops,
        need_full_cache: state.glass.need_full_cache() || state.motion.is_active() || state.workspace.has_size_transition() || !state.drawer_transitions.is_empty(),
        need_subsurface_sync: state.glass.need_embedded_sync(state.canvas_camera_moving),
        motion: state.motion.clone(), zen_effect, requested_thumbnails, requested_brush_swatches,
        waveform_request, requested_toolbar_stamp, requested_filter_previews, navigator_overviews,
        property_nodes, a11y_changed: motion_settled || unmount_out.a11y_changed,
        animating: components.has_active_transitions() || state.workspace.has_size_transition() || !state.drawer_transitions.is_empty() || components.iter().any(CapyComponent::has_active_slide), actions, effects,
    }
}

pub(crate) fn static_component_keys() -> Vec<ComponentKey> {
    vec![ComponentKey::Header, ComponentKey::Workspace, ComponentKey::Canvas, ComponentKey::Popups]
}

fn scene_component_keys(state: &HostState, snap: &UiSnapshot, res: &ResolvedLayout) -> Vec<ComponentKey> {
    let mut keys = vec![ComponentKey::Header, ComponentKey::Bridges];
    keys.extend(res.collapsed.iter().map(|c| ComponentKey::CollapsedColumn(c.id)));
    let ordered = state.workspace.ordered_group_ids(res, snap.workspace_update.drag.as_ref());
    keys.extend(ordered.map(ComponentKey::Group));
    keys.extend([ComponentKey::Workspace, ComponentKey::DropHint]);
    let drawers = all_drawers(snap);
    keys.extend(drawers.clone().map(|d| ComponentKey::Drawer(DrawerId::from_anchor(d.anchor))));
    for (&id, transition) in &state.drawer_transitions {
        if transition.retiring.is_some() { keys.push(ComponentKey::Drawer(id)); }
    }
    keys.extend(snap.bubbles.iter().map(|b| ComponentKey::Bubble(b.view.id)));
    keys.extend([ComponentKey::Canvas, ComponentKey::Popups]);
    keys.extend(res.groups.iter().map(|g| ComponentKey::Panel(PanelSlot::Group(g.id), g.active)));
    let retiring = state.drawer_transitions.iter().filter_map(|(&id, t)| {
        crate::drawers::find_drawer(t.retiring.as_deref()?, id)
    });
    for drawer in drawers.chain(retiring) {
        let did = DrawerId::from_anchor(drawer.anchor);
        keys.extend(drawer.columns.iter().flatten().copied().map(move |p| ComponentKey::Panel(PanelSlot::Drawer(did), p)));
    }
    keys.extend(snap.bubbles.iter().filter_map(|b| b.view.card.as_ref().map(|card| ComponentKey::Panel(PanelSlot::Bubble(b.view.id), bubbles::card_panel(card)))));
    for key in state.panels.tearing_choice_mounts() {
        if !keys.contains(&key) { keys.push(key); }
    }
    keys
}
