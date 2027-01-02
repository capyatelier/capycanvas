use std::collections::HashMap;

use accesskit::{Node, NodeId};
use ctk::a11y::keyed_node;
use ctk::{
    Interaction, LocalHit, MountId, PaintCtx,
    PartTable, ScrollScope, ScrollSpec, ScrollView, SliderGroup,
    StableTransformPool,
};
use ctk_scene::{CursorIcon, Radii, Rect, TextAlign, TransformId};
use layer_core::{GradientDefinition, color::hdr::SdrRendition};
use layer_ui::{
    DockLayout, GroupPlacement, MessageId, NumericControl,
    Panel, UiAction, UiSnapshot,
};
use layer_ui_kit::components::controls::{
    GradientBarGeometry, PanelSliderDraw, TextRole, paint_control_button,
    paint_gradient_bar_geometry, paint_separator, paint_text, paint_text_lines,
};
use layer_ui_kit::{CapyClass, CapySeparator, CapyTheme, components::layer_row::BubbleCardLayout, metrics::slider};

use crate::a11y::{slider_input_node_id, slider_node_id};
use crate::hit::{ComponentKey, PanelSlot};
use crate::host::{BuildFrameCtx, HostState};
use crate::inventory::{ElementKind, PanelInventory, WorkspaceInventory};
use crate::panels::{PanelPart, PanelPartKey, PanelSharedData, navigator::NavigatorOverviewSpec};
use crate::retained::CapyPaintCtx;
use crate::targets::A11yBinding;
use crate::{SliderId, property_nodes::PropertyTarget};

pub use layer_ui_kit::components::number_row::resolve_slider_fill_and_text;
use layer_ui_kit::components::number_row::NumericNode;

pub mod scroll_keys {
    use {ctk::ScrollAreaKey, layer_ui::Panel};
    pub const LAYERS: ScrollAreaKey = ScrollAreaKey(1);
    pub const BRUSHES: ScrollAreaKey = ScrollAreaKey(2);
    pub const TOOL_SETTINGS: ScrollAreaKey = ScrollAreaKey(3);
    pub const PROPERTIES: ScrollAreaKey = ScrollAreaKey(4);
    pub const ADJUSTMENTS: ScrollAreaKey = ScrollAreaKey(5);
    pub const PALETTES: ScrollAreaKey = ScrollAreaKey(6);
    pub const SIZES: ScrollAreaKey = ScrollAreaKey(7);
    pub const PROOF: ScrollAreaKey = ScrollAreaKey(8);
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum OverlayScroll { Dialog, WorkspacePrompt, PresetPrompt, KeymapImport, BrushSettings, BrushSettingsRail, BrushSettingsSections, PenDynamics, BrushLibraryRows, BrushLibrarySets, BrushLibraryChips, Calibration, PhoneMenu, PhoneDrawer, ShortcutSheet, CommandResults, SetList }
    impl OverlayScroll {
        pub fn key(self) -> ScrollAreaKey { ScrollAreaKey(ctk::hash_key(self)) }
    }
    pub fn for_panel(panel: Panel) -> ScrollAreaKey {
        match panel {
            Panel::Layers => LAYERS, Panel::Brushes => BRUSHES,
            Panel::ToolSettings => TOOL_SETTINGS, Panel::Properties => PROPERTIES,
            Panel::Adjustments => ADJUSTMENTS, Panel::Palettes => PALETTES,
            Panel::Sizes => SIZES, Panel::Proof => PROOF,
            Panel::Toolbar => ScrollAreaKey(101), Panel::Commands => ScrollAreaKey(102),
            Panel::BrushSets => ScrollAreaKey(103), Panel::FilterTypes => ScrollAreaKey(104),
            Panel::SculptSets => ScrollAreaKey(105), Panel::Tools => ScrollAreaKey(106),
            Panel::Color => ScrollAreaKey(107), Panel::Stats => ScrollAreaKey(108),
            Panel::Navigator => ScrollAreaKey(109), Panel::Histogram => ScrollAreaKey(110),
            Panel::Waveform => ScrollAreaKey(111),
            Panel::CustomToolbar(id) => ScrollAreaKey(1000 + id as u64),
            Panel::QuickMenuToolbar(id) => ScrollAreaKey(ctk::hash_key(("quick-menu-toolbar", id)) | (1u64 << 63)),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct PanelRenderOutput {
    pub requested_thumbnails: Vec<(u64, u64, bool)>,
    pub gallery_thumbs: std::sync::Arc<[layer_ui::gallery::GalleryThumb]>,
    pub requested_brush_swatches: Vec<u32>,
    pub requested_tile_images: Vec<crate::TileImageRequest>,
    pub requested_toolbar_stamp: bool,
    pub requested_filter_previews: Vec<std::sync::Arc<str>>,
    pub requested_font_pictures: crate::FontPictureDemand,
    pub waveform_request: Option<ctk::MotionContent<layer_ui::snapshot::WaveformRequest>>,
    pub navigator_overviews: Vec<ctk::MotionContent<NavigatorOverviewSpec>>,
    pub settings_bar_popover: Option<Rect>,
    pub(crate) inventory: Vec<PanelInventory>,
}
impl PanelRenderOutput {
    pub(crate) fn inventory_panel(&mut self, collect: bool, panel: Panel, rect: Rect) {
        if collect { self.inventory.push(PanelInventory::new(format!("{panel:?}"), rect)); }
    }

    pub(crate) fn merge_from(&mut self, other: &Self, translation: [f32; 2], inventory: Option<&mut WorkspaceInventory>) {
        let [dx, dy] = translation;
        if let Some(workspace) = inventory {
            for panel in &other.inventory { workspace.insert(panel.translated(dx, dy)); }
        }
        self.requested_thumbnails.extend_from_slice(&other.requested_thumbnails);
        if !other.gallery_thumbs.is_empty() {
            self.gallery_thumbs = other.gallery_thumbs.clone();
        }
        self.requested_brush_swatches.extend_from_slice(&other.requested_brush_swatches);
        self.requested_tile_images.extend_from_slice(&other.requested_tile_images);
        self.requested_toolbar_stamp |= other.requested_toolbar_stamp;
        for id in &other.requested_filter_previews {
            if !self.requested_filter_previews.contains(id) { self.requested_filter_previews.push(id.clone()); }
        }
        if !other.requested_font_pictures.rows.is_empty() { self.requested_font_pictures = other.requested_font_pictures.clone(); }
        if let Some(request) = &other.waveform_request { self.waveform_request = Some(request.clone()); }
        self.navigator_overviews.extend_from_slice(&other.navigator_overviews);
        if let Some(rect) = other.settings_bar_popover { self.settings_bar_popover = Some(rect.translate(dx, dy)); }
    }
}
#[derive(Clone, Copy)]
pub(crate) struct PhoneSheetPanelContext<'a> {
    pub sample: layer_ui_kit::components::phone_sheet::EdgeSheetSample,
    pub grip_band_hit: Option<Rect>,
    pub filter_footer: Option<(&'a layer_ui::CanvasBarView, Rect)>,
    pub open_menu: Option<layer_ui::CanvasBarMenuId>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_mounted_panel<'a>(
    s: &HostState, f: &BuildFrameCtx<'a>, theme: &'a CapyTheme, out: &mut CapyPaintCtx<'_>,
    slot: PanelSlot, panel: Panel, (body, surface_radii): (Rect, Radii), a11y_parent: NodeId,
    snapshot: &'a UiSnapshot, group: Option<(&'a DockLayout, &'a GroupPlacement)>,
    output: &mut PanelRenderOutput,
) {
    paint_mounted_panel_with(s, f, theme, out, slot, panel, (body, surface_radii), a11y_parent, snapshot, group, None, 0.0, output);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_mounted_panel_in_phone_sheet<'a>(
    s: &HostState, f: &BuildFrameCtx<'a>, theme: &'a CapyTheme, out: &mut CapyPaintCtx<'_>,
    slot: PanelSlot, panel: Panel, body: Rect, a11y_parent: NodeId,
    snapshot: &'a UiSnapshot, phone_sheet: PhoneSheetPanelContext<'a>, output: &mut PanelRenderOutput,
) {
    paint_mounted_panel_with(s, f, theme, out, slot, panel, (body, Radii::ZERO), a11y_parent, snapshot, None, Some(phone_sheet), 0.0, output);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_mounted_panel_with<'a>(
    s: &HostState, f: &BuildFrameCtx<'a>, theme: &'a CapyTheme, out: &mut CapyPaintCtx<'_>,
    slot: PanelSlot, panel: Panel, (body, surface_radii): (Rect, Radii), a11y_parent: NodeId,
    snapshot: &'a UiSnapshot, group: Option<(&'a DockLayout, &'a GroupPlacement)>,
    phone_sheet: Option<PhoneSheetPanelContext<'a>>, end_inset: f32, output: &mut PanelRenderOutput,
) {
    let panel_key = ComponentKey::Panel(slot, panel);
    let Some(panel_mount) = out.mount_id(&panel_key) else { return };
    let mut mounted = crate::targets::MountedParts::take_panel(&s.parts_builder, panel_mount);
    let bar_editor = (slot == PanelSlot::SettingsBarPopover)
        .then(|| s.panels.bar_editor_target(snapshot))
        .flatten();
    {
        let mut pctx = PanelContentContext {
            paint: out.reborrow(), parts: &mut mounted.hits, a11y_bindings: &mut mounted.a11y,
            bar_resets: &mut mounted.bar_resets, bar_reset: None,
            panel_mount, slot,
            is_primary: s.panels.is_primary(panel_mount), panel, shared: &s.panels.shared,
            snapshot, group, theme, drawers: f.drawers,
            optimistic_sdr: None, scroll_state: None,
            slider_overrides: None, allocator: &s.allocator, a11y_parent,
            output, panel_clip: body, inner_content_clip: None, viewport: f.viewport, usable_viewport: f.usable_viewport, scrollbars: f.scrollbars,
            file_drop: (panel == Panel::Layers).then(|| s.file_drop_row(snapshot)).flatten(), copied: s.copied,
            document_stand_in_texture: (panel == Panel::Navigator).then(|| s.document_stand_in_texture(snapshot)).flatten(),
            navigator_generation: s.navigator_generation,
            navigator_handoff: (panel == Panel::Navigator).then_some(s.navigator_handoff).flatten(),
            settings_bar_fit: slot.is_settings_bar().then_some(f.settings_bar_fit).flatten(),
            settings_bar_area: slot.is_settings_bar().then(|| f.resolved.map(|r| layer_ui_kit::bounds_to_rect(layer_ui::settings_bar_area(r)))).flatten(),
            settings_bar_floating: slot.is_settings_bar() && f.resolved.is_some_and(|r| r.phone.is_none()),
            bar_editor_generation: bar_editor.map(|(generation, _)| generation),
            bar_editor_x: bar_editor.and_then(|_| s.panels.bar_editor_x()),
            bar_editor_slot: bar_editor
                .map(|(_, target)| target.slot())
                .or_else(|| phone_sheet.and_then(|_| snapshot.active_phone_sheet.and_then(|k| k.bar_slot())))
                .unwrap_or(layer_ui::CanvasBarSlot::Settings),
            bar_editor_group: bar_editor.and_then(|(_, target)| match target {
                crate::panels::tool_settings::BarPopoverTarget::CommandGroup { context, group } => Some((context, group)),
                crate::panels::tool_settings::BarPopoverTarget::Drawer { .. } => None,
            }),
            open_canvas_menu: crate::overlays::open_canvas_menu_popup(s),
            slider_preview_free_rect: (slot != PanelSlot::Drawer(crate::hit::DrawerId::QuickMenu)
                && !matches!(panel, Panel::QuickMenuToolbar(_)))
                .then(|| slider_preview_free_rect(f, snapshot))
                .flatten(),
            phone_sheet,
            end_inset,
        };
        let card = pctx.layer_card().map(|card| {
            let layout = BubbleCardLayout::for_disclosure_in(
                pctx.fixed_body(body),
                card.full,
                card.properties,
                &snapshot.document.layer_properties.disclosure,
                surface_radii,
                &theme.metrics,
            );
            (card, layout)
        });
        let content = card.as_ref().map_or(body, |(_, layout)| layout.content);
        if group.is_none() || (content.width >= layer_ui_kit::metrics::panel::MIN_BODY_EXTENT
            && content.height >= layer_ui_kit::metrics::panel::MIN_BODY_EXTENT)
        {
            pctx.panel_clip = content;
            let layer = pctx.paint.begin_retained_layer();
            match card.as_ref() {
                Some((card, _)) => pctx.sliding_pages((ctk::hash_key(("layer-card-pages", slot)), u64::from(card.properties)), content, true,
                    |pctx| s.panels.paint_panel(panel_mount, pctx, content)),
                None => s.panels.paint_panel(panel_mount, &mut pctx, content),
            }
            pctx.paint.end_retained_layer(layer);
            if let Some((card, layout)) = card {
                pctx.panel_clip = body;
                paint_layer_card_footer(&mut pctx, &card, &layout);
            }
        }
    }
    if group.is_some() {
        out.stamp_hit_owners(|h| match mounted.hits.resolve_hit(*h) {
            Some(PanelPart::TileGrip { .. }) => ComponentKey::Workspace,
            _ => panel_key,
        });
    } else {
        out.stamp_owner(panel_key);
    }
    s.parts_builder.publish(panel_mount, crate::targets::MountedParts::Panel(panel, mounted));
}

pub(crate) struct LayerCard<'a> {
    pub full: bool, pub properties: bool, compact_label: &'a str, toggle: UiAction,
    key: u64, author: &'static str, add: Option<u64>,
}

fn paint_layer_card_footer(ctx: &mut PanelContentContext<'_>, card: &LayerCard<'_>, layout: &BubbleCardLayout) {
    use crate::panels::{bind_panel_button, PanelButtonOptions};
    use layer_ui::LayerFooterButton;
    use layer_ui_kit::components::layer_row::{paint_layer_footer_button_radii, paint_layer_icon, paint_property_disclosure_button, LayerIconTone};
    let (snapshot, theme) = (ctx.snapshot, ctx.theme);
    let m = &theme.metrics;
    ctx.paint.record_damage(layout.content.union(layout.divider).union(layout.disclosure));
    ctx.separator(layout.divider, CapySeparator::Border);
    if let (Some((add, icon)), Some(key)) = (layout.add, card.add) {
        let action = snapshot.document.layer_tools.footer.iter().find(|slot| slot.button == LayerFooterButton::NewLayer && slot.item.enabled).and_then(|slot| slot.item.action.clone());
        let state = ctx.action_state(key, action.is_some());
        paint_layer_footer_button_radii(&mut ctx.paint, ctx.theme, add, icon, "layer-add-layer-symbolic", layout.add_radii, state);
        let label = snapshot.settings.localization.text(MessageId::COMMAND_ADD_LAYER);
        bind_panel_button(ctx, add, key, action.clone(), &label, PanelButtonOptions { author_id: Some("bubble-new-layer"), enabled: action.is_some(), ..Default::default() });
    }
    let props = &snapshot.document.layer_properties;
    let enabled = props.drawer_toggle_enabled(card.properties);
    let label = if card.full { if card.properties { props.disclosure.return_label.as_str() } else { props.disclosure.label.as_str() } } else { card.compact_label };
    let key = card.key;
    let state = ctx.action_state(key, enabled);
    paint_property_disclosure_button(&mut ctx.paint, ctx.theme, layout.disclosure, layout.chevron, layout.disclosure_radii, card.properties, state);
    if let Some(icon) = layout.icon {
        paint_layer_icon(&mut ctx.paint, ctx.theme, icon, "layer-properties-symbolic", m.icon.md, LayerIconTone::Panel, Interaction::default());
    }
    ctx.text(layout.label, label, TextRole::Body, layout.align);
    if let Some(summary) = layout.summary {
        if props.disclosure.import_note_warning {
            ctx.text_lines(summary, &props.disclosure.summary, TextRole::CaptionWarning, layout.align, Some(2));
        } else {
            ctx.text(summary, &props.disclosure.summary, TextRole::CaptionSecondary, layout.align);
        }
    }
    bind_panel_button(ctx, layout.disclosure, key, card.toggle.clone(), label,
        PanelButtonOptions { author_id: Some(card.author), enabled, ..Default::default() });
}

pub struct PanelContentContext<'a> {
    pub paint: PaintCtx<'a, LocalHit, ComponentKey>, pub parts: &'a mut PartTable<PanelPart, PanelPartKey>,
    pub(crate) a11y_bindings: &'a mut HashMap<NodeId, A11yBinding>,
    pub(crate) bar_resets: &'a mut HashMap<u64, layer_ui::SettingResetBinding>,
    bar_reset: Option<layer_ui::SettingResetBinding>,
    pub panel_mount: MountId, pub slot: PanelSlot, pub is_primary: bool,
    pub panel: Panel, pub shared: &'a PanelSharedData, pub snapshot: &'a UiSnapshot,
    pub(crate) drawers: &'a [crate::drawers::PresentedDrawer],
    pub group: Option<(&'a DockLayout, &'a GroupPlacement)>, pub theme: &'a CapyTheme,
    pub optimistic_sdr: Option<SdrRendition>, pub(crate) scroll_state: Option<&'a ScrollView>,
    pub(crate) slider_overrides: Option<&'a SliderGroup<SliderId, NumericControl>>, pub allocator: &'a StableTransformPool<PropertyTarget>,
    pub a11y_parent: NodeId, pub output: &'a mut PanelRenderOutput,
    pub(crate) panel_clip: Rect, pub(crate) inner_content_clip: Option<Rect>, pub viewport: [f32; 2], pub(crate) usable_viewport: Rect, pub(crate) scrollbars: &'a ctk::ScrollbarReveal,
    pub(crate) file_drop: Option<layer_ui::LayerDropHint>,
    pub(crate) copied: Option<crate::panels::CopyTarget>,
    pub(crate) document_stand_in_texture: Option<u64>,
    pub(crate) navigator_generation: u64,
    pub(crate) navigator_handoff: Option<layer_ui::NavigatorHandoff>,
    pub(crate) settings_bar_fit: Option<&'a layer_ui::SettingsBarFit>,
    pub(crate) settings_bar_area: Option<Rect>,
    pub(crate) settings_bar_floating: bool,
    pub(crate) bar_editor_generation: Option<u64>,
    pub(crate) bar_editor_x: Option<&'a crate::panels::tool_settings::BarEditorPin>,
    pub(crate) bar_editor_slot: layer_ui::CanvasBarSlot,
    pub(crate) bar_editor_group: Option<(layer_ui::CanvasBarContext, layer_ui::CanvasBarEditorGroup)>,
    pub(crate) open_canvas_menu: Option<layer_ui::CanvasBarMenuId>,
    pub(crate) slider_preview_free_rect: Option<Rect>,
    pub(crate) phone_sheet: Option<PhoneSheetPanelContext<'a>>,
    pub(crate) end_inset: f32,
}

fn slider_preview_free_rect(f: &BuildFrameCtx<'_>, snapshot: &UiSnapshot) -> Option<Rect> {
    if snapshot.layout.workspace.zen_mode { return None; }
    let work_area = layer_ui_kit::bounds_to_rect(f.resolved?.work_area);
    let pad = layer_ui::PhoneLayout::SLIDER_EDGE_GAP;
    let extra = (pad - layer_ui::WORKSPACE_SPACING).max(0.0);
    let clamped = work_area
        .inset(ctk_scene::Edges::all(extra))
        .intersect(Rect::from_size(f.viewport).inset(ctk_scene::Edges::all(pad)));
    (!clamped.is_empty()).then_some(clamped)
}

pub(crate) use ctk::paint::MountedFocus;
use ctk::paint::MountedControlSpec;

pub(crate) fn panel_button_base_node(panel: Panel, key: &PanelPartKey) -> Option<NodeId> {
    let (kind, key) = match *key {
        PanelPartKey::Action(key) => ("panel-action", key),
        PanelPartKey::CircleAction(key) => ("panel-circle-action", key),
        PanelPartKey::Menu(key) => ("panel-menu", key),
        PanelPartKey::Local(key) => ("panel-local", key),
        _ => return None,
    };
    Some(NodeId(ctk::hash_key((kind, panel, key))))
}

pub(crate) fn scoped_panel_node(secondary: Option<MountId>, base: NodeId) -> NodeId {
    secondary.map_or(base, |mount| keyed_node(base.0, mount))
}

pub(crate) fn panel_control_surface(slot: PanelSlot, panel: Panel, popover_slot: layer_ui::CanvasBarSlot) -> Option<layer_ui::ControlSurface> {
    match slot {
        PanelSlot::SettingsBar => Some(layer_ui::ControlSurface::SettingsBar),
        PanelSlot::SettingsBarPopover => Some(popover_slot.control_surface()),
        _ => match panel {
            Panel::ToolSettings => Some(layer_ui::ControlSurface::ToolPanel),
            Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_) | Panel::QuickMenuToolbar(_) => Some(layer_ui::ControlSurface::Toolbar),
            Panel::Properties => Some(layer_ui::ControlSurface::LayerProperties),
            _ => None,
        },
    }
}

pub(crate) fn scope_control_action(
    controls: &layer_ui::ControlOffers,
    surface: layer_ui::ControlSurface,
    action: layer_ui::UiAction,
    enabled: bool,
) -> layer_ui::UiAction {
    if let Some(wrapped) = controls.wrap_action(surface, action.clone()) { return wrapped; }
    debug_assert!(!enabled, "enabled control on {surface:?} has no live binding: {action:?}");
    layer_ui::ControlInput::activate(layer_ui::ControlRef { revision: 0, surface: surface as u32, slot: 0 }, action)
}

pub(crate) fn scope_control_menu(
    mut menu: layer_ui::ContextMenu,
    scope: &impl Fn(layer_ui::UiAction) -> layer_ui::UiAction,
) -> layer_ui::ContextMenu {
    fn walk(sections: &mut [Vec<layer_ui::ContextMenuItem>], scope: &impl Fn(layer_ui::UiAction) -> layer_ui::UiAction) {
        for item in sections.iter_mut().flatten() {
            if let Some(action) = item.action.take() { item.action = item.enabled.then(|| scope(action)); }
            if !item.sections.is_empty() { walk(&mut item.sections, scope); }
        }
    }
    walk(&mut menu.sections, scope);
    menu
}

impl<'a> PanelContentContext<'a> {
    pub(crate) fn control_surface(&self) -> Option<layer_ui::ControlSurface> {
        panel_control_surface(self.slot, self.panel, self.bar_editor_slot)
    }

    pub(crate) fn scope_action(&self, action: layer_ui::UiAction, enabled: bool) -> layer_ui::UiAction {
        let Some(surface) = self.control_surface() else { return action };
        if matches!(
            action,
            layer_ui::UiAction::Control { .. } | layer_ui::UiAction::GradientColorMenu { .. }
                | layer_ui::UiAction::PropertyColorMenu { .. } | layer_ui::UiAction::Customize { .. }
                | layer_ui::UiAction::ImportReport { .. } | layer_ui::UiAction::Bubble { .. }
                | layer_ui::UiAction::Effect { action: layer_ui::EffectAction::InsertAttached { .. } }
                | layer_ui::UiAction::Phone { action: layer_ui::PhoneAction::Panel { .. } }
        ) {
            return action;
        }
        if let Some(reset) = self.bar_reset
            && let Some(wrapped) = self.snapshot.controls.wrap_action_in_group(surface, reset.entry_id, action.clone())
        {
            return wrapped;
        }
        scope_control_action(&self.snapshot.controls, surface, action, enabled)
    }

    pub(crate) fn scope_menu(&self, menu: layer_ui::ContextMenu) -> layer_ui::ContextMenu {
        if self.control_surface().is_none() { return menu; }
        scope_control_menu(menu, &|a| self.scope_action(a, true))
    }

    pub(crate) fn sliding_pages<R>(&mut self, (stack, page): (u64, u64), rect: Rect, vertical: bool, f: impl FnOnce(&mut Self) -> R) -> R {
        let pages = ctk::PageStack {
            stack, page: ctk::DialogPage { key: page, direction: std::cmp::Ordering::Equal, transform: TransformId::ROOT }, swipe: ctk::PageSwipe::Rest,
            look: ctk::StackLook::Slide { vertical, radii: ctk_scene::Radii::ZERO },
            pool: self.allocator, key: PropertyTarget::PageLayer,
        };
        let scope = pages.begin(&mut self.paint, &self.theme.metrics.motion, rect);
        let result = f(self);
        pages.end(&mut self.paint, scope);
        result
    }

    pub fn component_key(&self) -> ComponentKey { ComponentKey::Panel(self.slot, self.panel) }
    pub(crate) fn bubble_card(&self) -> Option<(u32, &'a layer_ui::BubbleCard)> {
        let PanelSlot::Bubble(id) = self.slot else { return None; };
        self.snapshot.bubbles.iter().find(|bubble| bubble.view.id == id).and_then(|bubble| bubble.view.card.as_ref()).map(|card| (id, card))
    }
    pub(crate) fn layer_card(&self) -> Option<LayerCard<'a>> {
        if let Some((id, card)) = self.bubble_card() {
            return Some(LayerCard { full: card.full, properties: card.properties, compact_label: &card.disclosure,
                toggle: UiAction::Bubble { action: layer_ui::BubbleAction::Properties { id } },
                key: ctk::hash_key(("bubble-layer-properties", id)), author: "bubble-layer-properties", add: Some(ctk::hash_key(("bubble-new-layer", id))) });
        }
        let PanelSlot::Drawer(id) = self.slot else { return None };
        let properties = crate::drawers::find_drawer(self.snapshot, id)?.layer_properties?;
        Some(LayerCard { full: true, properties, compact_label: "",
            toggle: UiAction::Customize { action: layer_ui::CustomizationAction::ToggleLayerDrawerProperties },
            key: ctk::hash_key(("drawer-layer-properties", id)), author: "layer-properties-disclosure", add: None })
    }
    pub fn interactive(&self) -> bool { self.paint.interactive }
    pub fn declares_a11y(&self) -> bool { self.paint.declares_a11y() }
    pub fn scoped_node(&self, base: NodeId) -> NodeId {
        scoped_panel_node((!self.is_primary).then_some(self.panel_mount), base)
    }
    pub(crate) fn bind_a11y(&mut self, node: NodeId, binding: A11yBinding) {
        if self.declares_a11y() {
            self.a11y_bindings.insert(node, binding);
        }
    }
    pub(crate) fn button_node(&self, key: &PanelPartKey) -> Option<NodeId> {
        panel_button_base_node(self.panel, key).map(|node| self.scoped_node(node))
    }
    fn register_focus(&mut self, node: NodeId, hit: LocalHit, focus: MountedFocus, rect: Option<Rect>) {
        let owner = self.component_key();
        focus.register_in_rect(&mut self.paint, owner, hit, node, rect);
    }
    pub(crate) fn mount_control(&mut self, rect: Rect, part: PanelPart, spec: MountedControlSpec,
        shape: Option<ctk::paint::MountedHitShape>,
    ) -> Option<(LocalHit, Rect)> {
        let keep_focus = self.paint.keeps_unhit_focus(spec.focus, spec.node);
        let rect = match self.inner_content_clip {
            Some(clip) => {
                let clipped = rect.intersect(clip);
                if clipped.is_empty() {
                    if keep_focus {
                        let hit = self.register_part(part);
                        self.register_focus(spec.node, hit, spec.focus, Some(rect));
                    }
                    return None;
                }
                clipped
            }
            None => rect,
        };
        if !keep_focus && !(self.declares_a11y() && self.paint.scrolled_out(rect)) {
            self.paint.resolve_hit_rect(rect)?;
        }
        use ctk::paint::MountedHitShape;
        let shape = shape.unwrap_or(if matches!(part, PanelPart::CircleAction { .. }) { MountedHitShape::Circle } else { MountedHitShape::Rect });
        let hit = self.register_part(part);
        let (owner, clip) = (self.component_key(), self.visible_clip());
        ctk::paint::MountedControl { hit, spec, shape }
            .bind(&mut self.paint, owner, rect, clip).map(|world| (hit, world))
    }
    pub(crate) fn bind_control(&mut self, rect: Rect, part: PanelPart, spec: MountedControlSpec,
        shape: Option<ctk::paint::MountedHitShape>,
        semantics: impl FnOnce(LocalHit, Rect) -> (A11yBinding, Node),
    ) -> Option<Rect> {
        let node = spec.node;
        let key = self.declares_a11y().then(|| part.key());
        let mounted = self.mount_control(rect, part, spec, shape);
        if let Some(key) = key {
            let shown = mounted.map(|(hit, world)| (hit, world.intersect(self.visible_clip())))
                .or_else(|| self.paint.scrolled_out(rect).then(|| self.parts.lookup_keyed(self.panel_mount, &key)).flatten().map(|hit| (hit, Rect::ZERO)));
            if let Some((hit, world)) = shown {
                let (binding, declaration) = semantics(hit, world);
                self.bind_a11y(node, binding);
                self.declare_scrolled(None, node, rect, || declaration);
            }
        }
        mounted.map(|(_, world)| world)
    }
    pub fn interaction_for_part(&mut self, key: &PanelPartKey, a11y_node: Option<NodeId>) -> Interaction {
        let probe = self.parts.lookup_keyed(self.panel_mount, key)
            .unwrap_or_else(|| LocalHit::probe(self.panel_mount, key.token()));
        let node = a11y_node.or_else(|| self.button_node(key));
        self.paint.interaction_for_owned(&self.component_key(), &probe, node)
    }
    pub fn interaction_for(&mut self, part: &PanelPart, a11y_node: Option<NodeId>) -> Interaction {
        self.interaction_for_part(&part.key(), a11y_node)
    }
    pub fn interaction_for_action(&mut self, key: u64, a11y_node: Option<NodeId>) -> Interaction {
        self.interaction_for_part(&PanelPartKey::Action(key), a11y_node)
    }
    pub fn interaction_for_circle_action(&mut self, key: u64, a11y_node: Option<NodeId>) -> Interaction {
        self.interaction_for_part(&PanelPartKey::CircleAction(key), a11y_node)
    }
    pub fn action_state(&mut self, key: u64, enabled: bool) -> Interaction {
        if enabled { self.interaction_for_action(key, None) } else { Interaction::DISABLED }
    }
    pub(crate) fn slider_eval(
        &mut self, id: &SliderId, numeric: &NumericControl, base: f32,
    ) -> (f32, f32, String, Interaction) {
        let value = self.slider_value(id, base);
        let (fill, readout) = resolve_slider_fill_and_text(numeric, value);
        let node = self.scoped_node(slider_node_id(self.panel, id));
        let state = self.interaction_for_part(&PanelPartKey::Slider(id.clone()), Some(node));
        (value, fill, readout, state)
    }
    pub(crate) fn with_bar_reset<R>(&mut self, reset: Option<layer_ui::SettingResetBinding>, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = std::mem::replace(&mut self.bar_reset, reset);
        let res = f(self);
        self.bar_reset = prev;
        res
    }
    pub fn register_part(&mut self, part: PanelPart) -> LocalHit {
        let resettable = matches!(part, PanelPart::BarSettingReset { .. } | PanelPart::NumericRange { .. } | PanelPart::LevelsPlot { .. } | PanelPart::Action { .. }
            | PanelPart::Slider { surface: crate::panels::SliderSurface::Bar | crate::panels::SliderSurface::Track, .. });
        let hit = self.parts.register_keyed(self.panel_mount, part.key(), part);
        if resettable && let Some(reset) = self.bar_reset { self.bar_resets.insert(hit.part_key, reset); }
        hit
    }
    pub fn record(&mut self, kind: ElementKind, rect: Rect, text: Option<&str>) {
        let clip = self.visible_clip();
        let Some(inv) = self.output.inventory.last_mut() else { return };
        inv.record_visible(kind, rect, text, self.paint.scroll_y(), clip);
    }
    pub fn slider_override(&self, id: &SliderId) -> Option<f32> {
        self.slider_overrides.and_then(|sliders| sliders.optimistic_value(id))
    }
    pub fn slider_value(&self, id: &SliderId, base: f32) -> f32 {
        self.slider_override(id).unwrap_or(base)
    }
    pub fn slider_thumb(&mut self, id: &SliderId, offset: [f32; 2]) -> TransformId {
        self.paint.alloc_transform(self.allocator, PropertyTarget::SliderThumb(self.panel_mount, id.clone()), offset, [1., 1.])
    }
    #[allow(clippy::too_many_arguments)]
    pub fn bind_slider(
        &mut self, id: SliderId, tx: TransformId, track: Rect, vertical: bool, surface: crate::panels::SliderSurface,
        hit_rect: Option<Rect>, accessible_track: Rect, numeric: &NumericControl, value: f32,
    ) -> Option<LocalHit> {
        let rect = hit_rect.filter(|_| self.paint.interactive)?;
        let (sy, scroll_id) = (self.paint.scroll_y(), self.paint.active_scroll().map(|s| s.scroll_id));
        let node = self.scoped_node(slider_node_id(self.panel, &id));
        let part = PanelPart::Slider {
            id: id.clone(), tx, track_offset: track.translate(-rect.x, -rect.y).scale(self.paint.surface_scale()), vertical, surface, numeric: numeric.clone(), value,
        };
        let hit = self.register_part(part);
        self.declare_numeric(node, &id, numeric, value, rect, NumericNode::Slider { track: accessible_track, hit, index: 0 });
        if matches!(self.panel, Panel::ToolSettings | Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_) | Panel::QuickMenuToolbar(_) | Panel::Layers | Panel::Properties) {
            self.register_focus(node, hit, MountedFocus::Numeric, Some(rect));
        }
        self.paint.hit_raw(rect.translate(0.0, -sy), scroll_id, hit);
        Some(hit)
    }
    pub fn declare_disabled_slider(&mut self, id: &SliderId, rect: Rect, track: Rect, numeric: &NumericControl, value: f32) {
        if !self.declares_a11y() { return; }
        let node = self.scoped_node(slider_node_id(self.panel, id));
        let (author, label, _) = slider_presentation(id, self.snapshot);
        let slider_author = if author.is_empty() { String::new() } else { format!("{author}-slider") };
        let spec = ctk::a11y::SliderA11ySpec {
            author_id: &slider_author, label: &label, hit_rect: rect, track,
            value: f64::from(value), min: numeric.min, max: numeric.max, step: numeric.step,
        };
        let mut slider = ctk::a11y::slider_node(&spec);
        slider.set_value(numeric.compact_text(f64::from(value)));
        slider.set_disabled();
        for action in [
            accesskit::Action::Focus,
            accesskit::Action::SetValue,
            accesskit::Action::Increment,
            accesskit::Action::Decrement,
            accesskit::Action::Click,
        ] {
            slider.remove_action(action);
        }
        self.declare_scrolled(None, node, spec.bounds(), || slider);
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn mount_numeric_row(
        &mut self,
        id: SliderId,
        slider_part: Option<(PanelPart, Rect)>,
        numeric: &NumericControl,
        value: f32,
        layout: layer_ui_kit::components::number_row::NumberRowLayout,
        editor: Option<(&ctk::TextField, bool)>,
        bar_track: Option<Rect>,
    ) {
        let slider = slider_part.filter(|_| self.paint.interactive).map(|(part, accessible_track)| {
            let hit = self.register_part(part);
            let node = self.scoped_node(slider_node_id(self.panel, &id));
            let focus = matches!(self.panel, Panel::ToolSettings | Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_) | Panel::QuickMenuToolbar(_) | Panel::Layers | Panel::Properties);
            (hit, node, accessible_track, focus)
        });
        let readout_node = self.scoped_node(slider_input_node_id(self.panel, &id));
        let readout_hit = self.register_part(PanelPart::NumericReadout { id: id.clone(), numeric: numeric.clone(), value, bar_track });
        let (author, label, editable) = slider_presentation(&id, self.snapshot);
        let owner = self.component_key();
        let clip = self.visible_clip();
        let parent = self.a11y_parent;
        let loc = &self.snapshot.settings.localization;
        let a11y_bindings = &mut *self.a11y_bindings;
        layer_ui_kit::components::number_row::MountedNumericControl {
            slider,
            readout: Some((readout_hit, readout_node)),
            readout_drags_track: bar_track.is_some(),
            parent,
            author: &author,
            label: &label,
            editable,
            numeric,
            value,
            layout,
            editor,
            enabled: true,
            loc,
        }.mount(&mut self.paint, owner, clip, |node, hit, input| {
            a11y_bindings.insert(node, A11yBinding::Numeric { hit, index: 0, input });
        });
    }

    fn bind_numeric_readout(&mut self, node: NodeId, part: PanelPart, rect: Rect, editing: bool) -> LocalHit {
        let hit = self.register_part(part);
        self.register_focus(node, hit, if editing { MountedFocus::NumericText } else { MountedFocus::Numeric }, Some(rect));
        self.paint.hit_cursor(rect, ctk::CursorRole::NumericReadout { editing }.icon(), hit);
        hit
    }
    pub(crate) fn bind_standalone_numeric(&mut self, id: SliderId, rect: Rect, numeric: &NumericControl, value: f32, enabled: bool, editing: bool) {
        let node = self.scoped_node(slider_input_node_id(self.panel, &id));
        let focus = if editing { MountedFocus::NumericText } else { MountedFocus::Numeric };
        let visible = self.paint.resolve_hit_rect(rect).is_some_and(|(world, _)| !world.intersect(self.visible_clip()).is_empty());
        if !visible {
            if enabled && self.paint.keeps_unhit_focus(focus, node) {
                let hit = self.register_part(PanelPart::NumericReadout { id, numeric: numeric.clone(), value, bar_track: None });
                self.register_focus(node, hit, focus, Some(rect));
            }
            return;
        }
        let binding = enabled.then(|| self.bind_numeric_readout(node, PanelPart::NumericReadout { id: id.clone(), numeric: numeric.clone(), value, bar_track: None }, rect, editing));
        self.declare_numeric(node, &id, numeric, value, rect, NumericNode::Standalone(binding));
    }
    pub fn bind_range_handles(&mut self, part: PanelPart, layout: layer_ui_kit::components::number_row::RangeSliderRowLayout) {
        let PanelPart::NumericRange { ids, numerics, values, .. } = &part else { return };
        let hit = self.register_part(part.clone());
        for (i, handle) in [layout.slider.low_handle, layout.slider.high_handle].into_iter().enumerate() {
            let id = &ids[i];
            let node = self.scoped_node(slider_input_node_id(self.panel, id));
            self.register_focus(node, hit, MountedFocus::Numeric, Some(handle));
            self.declare_numeric(node, id, &numerics[i], values[i], handle, NumericNode::Slider { track: Rect::ZERO, hit, index: i as u8 });
        }
        self.paint.hit(layout.slider_rect, hit);
    }
    pub fn push_action_hit(&mut self, rect: Rect, key: u64, action: UiAction) -> Option<Rect> {
        self.push_part_cursor(rect, CursorIcon::Default, PanelPart::Action { key, action })
    }
    pub fn push_part_cursor(&mut self, rect: Rect, cursor: CursorIcon, part: PanelPart) -> Option<Rect> {
        let hit = self.register_part(part);
        self.paint.hit_cursor(rect, cursor, hit)
    }
    pub fn declare(&mut self, parent: Option<NodeId>, id: NodeId, node: impl FnOnce() -> Node) {
        self.paint.a11y_owned(Some(parent.unwrap_or(self.a11y_parent)), id, self.component_key(), node);
    }
    pub fn declare_scrolled(&mut self, parent: Option<NodeId>, id: NodeId, rect: Rect, node: impl FnOnce() -> Node) {
        let (owner, clip) = (self.component_key(), self.visible_clip());
        self.paint.a11y_owned_scrolled(Some(parent.unwrap_or(self.a11y_parent)), id, owner, rect, clip, node);
    }
    fn declare_numeric(&mut self, node: NodeId, id: &SliderId, numeric: &NumericControl, value: f32, bounds: Rect,
        kind: NumericNode,
    ) {
        if !self.declares_a11y() { return; }
        let presentation = slider_presentation(id, self.snapshot);
        let Some((bounds, declaration)) = kind.build(presentation, numeric, value, bounds, &self.snapshot.settings.localization) else { return; };
        if let Some((hit, index, input)) = kind.binding() { self.bind_a11y(node, A11yBinding::Numeric { hit, index, input }); }
        self.declare_scrolled(None, node, bounds, || declaration);
    }
    pub fn visible_clip(&self) -> Rect {
        match (self.paint.active_scroll(), self.inner_content_clip) {
            (Some(scroll), Some(inner)) => scroll.shown(inner).intersect(scroll.viewport),
            (Some(scroll), None) => scroll.viewport,
            (None, Some(inner)) => self.panel_clip.intersect(inner),
            (None, None) => self.panel_clip,
        }
    }
    pub fn bind_popover_surface(&mut self, outline: ctk_scene::PopupOutline, key: u64) {
        self.paint.record_damage(outline.bounds());
        let hit = self.register_part(PanelPart::Local { key });
        self.paint.hit_popup_outline(outline, hit);
    }

    pub fn with_steer<R>(&mut self, steer: Option<ctk_scene::SteerTarget>, paint: impl FnOnce(&mut Self) -> R) -> R {
        let prev = self.paint.begin_steer(steer); let res = paint(self); self.paint.end_steer(prev); res
    }
    pub fn with_popup_trigger<R>(&mut self, trigger: Option<ctk::PopupTrigger>, paint: impl FnOnce(&mut Self) -> R) -> R {
        let prev = self.paint.begin_popup_trigger(trigger); let res = paint(self); self.paint.end_steer(prev); res
    }
    pub fn with_popup<R>(&mut self, entry: ctk_scene::SurfaceEntry, paint: impl FnOnce(&mut Self) -> R) -> R {
        let prev = self.paint.begin_popup(entry); let res = paint(self); self.paint.end_popup(prev); res
    }
    pub fn with_overlay(&mut self, paint: impl FnOnce(&mut Self)) {
        let scope = self.paint.begin_overlay();
        let clip = std::mem::replace(&mut self.panel_clip, Rect::from_size(self.viewport));
        let focus = self.paint.replace_focus_kind(ctk::FocusScopeKind::Popover);
        paint(self);
        self.paint.replace_focus_kind(focus);
        self.panel_clip = clip;
        self.paint.end_overlay(scope);
    }

    pub fn with_exclusive_touch<R>(&mut self, paint: impl FnOnce(&mut Self) -> R) -> R {
        let start = self.paint.hit_count();
        let result = paint(self);
        self.paint.mark_exclusive_touch_from(start);
        result
    }

    pub fn with_scroll<R>(
        &mut self, viewport: Rect, content_height: f32, f: impl FnOnce(&mut Self, ScrollScope) -> R,
    ) -> R {
        self.with_scroll_at(viewport, content_height, None, f)
    }

    pub fn with_scroll_at<R>(
        &mut self, viewport: Rect, content_height: f32, offset_override: Option<f32>, f: impl FnOnce(&mut Self, ScrollScope) -> R,
    ) -> R {
        if let Some(outer) = self.paint.active_scroll() {
            let clip = self.paint.push_clip(self.paint.clip, viewport, Radii::ZERO, self.paint.transform);
            let prev_clip = self.paint.clip.replace(clip);
            let next_inner = self.inner_content_clip.map_or(viewport, |existing| existing.intersect(viewport));
            let prev_inner = self.inner_content_clip.replace(next_inner);
            let scope = ScrollScope {
                scroll_id: outer.scroll_id,
                transform: self.paint.transform,
                clip,
                offset_y: 0.0,
                max_scroll_y: 0.0,
            };
            let res = f(self, scope);
            self.inner_content_clip = prev_inner;
            self.paint.clip = prev_clip;
            return res;
        }
        self.with_scroll_view(self.scroll_state.expect("scrolling panels own a ScrollView"), viewport, content_height, offset_override, f)
    }

    pub fn with_scroll_view<R>(
        &mut self, scroll: &ScrollView, viewport: Rect, content_height: f32, offset_override: Option<f32>, f: impl FnOnce(&mut Self, ScrollScope) -> R,
    ) -> R {
        let reaches_bottom = viewport.max_y() >= self.panel_clip.max_y() - self.theme.metrics.spacing.panel_inset - 0.5;
        let content_height = content_height + if reaches_bottom { self.end_inset } else { 0.0 };
        let (key, offset_y, mount, parts) = (scroll.key(), offset_override.unwrap_or_else(|| scroll.offset_y()), self.panel_mount, &mut *self.parts);
        let spec = ScrollSpec { key: PropertyTarget::Scroll(key), viewport, content_height, offset_y, axis: ctk::GestureAxis::Vertical };
        let guard = self.paint.begin_scroll(self.allocator, spec, |_, max_scroll_y| {
            let part = PanelPart::ScrollArea { key, max_scroll_y };
            parts.register_keyed(mount, part.key(), part)
        });
        let scope = guard.scope;
        let res = f(self, scope);
        if let Some(presentation) = self.scrollbars.presentation(key, scroll.has_active_drag()) && scope.max_scroll_y > 0.5 {
            let state = self.interaction_for_part(&PanelPartKey::Scrollbar(key), None);
            if let Some(track) = self.paint.end_scroll_with_bar(guard, viewport, self.panel_clip.max_x(), CapyClass, state, presentation, self.theme) {
                let hit = self.register_part(PanelPart::Scrollbar { key, track });
                self.paint.scrollbar_hit(track, hit);
            }
        } else {
            self.paint.end_scroll(guard);
        }
        res
    }
    pub(crate) fn fixed_body(&self, body: Rect) -> Rect {
        Rect { height: (body.height - self.end_inset).max(0.0), ..body }
    }
    pub fn text(&mut self, rect: Rect, text: &str, role: TextRole, align: TextAlign) {
        paint_text(&mut self.paint, self.theme, rect, text, role, align);
        self.record(ElementKind::TextRun, rect, Some(text));
    }
    pub fn text_lines(&mut self, rect: Rect, text: &str, role: TextRole, align: TextAlign, max_lines: Option<u32>) {
        paint_text_lines(&mut self.paint, self.theme, rect, text, role, align, max_lines);
        self.record(ElementKind::TextRun, rect, Some(text));
    }
    pub fn separator(&mut self, rect: Rect, class: CapySeparator) {
        paint_separator(&mut self.paint, self.theme, rect, class);
    }
    pub fn control_button(&mut self, rect: Rect, label: &str, caption_size: bool, state: Interaction) {
        let text_rect = paint_control_button(&mut self.paint, self.theme, rect, label, caption_size, state);
        self.record(ElementKind::Button, rect, None);
        self.record(ElementKind::TextRun, text_rect, Some(label));
    }
    pub fn gradient_bar_geometry(
        &mut self, geometry: GradientBarGeometry, radii: Radii, gradient: &GradientDefinition, selected_stop: Option<usize>, interaction: Interaction,
    ) {
        let display = self.color_display();
        paint_gradient_bar_geometry(&mut self.paint, self.theme, geometry, radii, gradient, selected_stop, display, interaction);
    }
    pub fn numeric_slider(&mut self, id: SliderId, label: &str, numeric: &NumericControl, base_value: f32, rect: Rect, enabled: bool) {
        if rect.width < slider::LABELED_MIN_WIDTH || rect.height < slider::LABELED_MIN_HEIGHT { return; }
        let (value, fill, readout, state) = self.slider_eval(&id, numeric, base_value);
        let (pool, key) = (self.allocator, PropertyTarget::SliderThumb(self.panel_mount, id.clone()));
        let slider = PanelSliderDraw { label, readout: &readout, on_screen: numeric.on_screen, fill, rect, state: state.with(Interaction::DISABLED, !enabled) };
        let (layout, thumb) = self.with_inventory(|paint, theme, record| slider.paint(paint, theme, pool, key, record));
        if let Some(hit) = self.bind_slider(id.clone(), thumb, layout.track_rect, false, crate::panels::SliderSurface::Track, enabled.then_some(rect), layout.track_rect, numeric, value) {
            let on_screen = numeric.on_screen.then(|| self.snapshot.settings.localization.text(MessageId::BRUSH_SETTINGS_SCREEN_SIZE));
            self.parts.declare_tip(&PanelPartKey::Slider(id.clone()), on_screen.as_deref().unwrap_or(label));
            let input = self.scoped_node(slider_input_node_id(self.panel, &id));
            self.declare_numeric(input, &id, numeric, value, layout.readout_rect, NumericNode::Readout(hit));
        }
    }
}

fn slider_presentation(id: &SliderId, snap: &UiSnapshot) -> (String, String, bool) {
    let text = |key| snap.settings.localization.text(key).to_string();
    match id {
        SliderId::ToolSetting(name) => (format!("tool-setting-{name}"), snap.tool_setting(name)
            .map_or_else(|| (*name).to_owned(), |setting| setting.label.to_string()), true),
        SliderId::LayerOpacity(_) => ("layer-opacity".into(), text(MessageId::RESOURCES_OPACITY), true),
        SliderId::ToolbarSize(tool) => (format!("toolbar-size-{tool}"), text(MessageId::WORKSPACE_CONTROL_BRUSH_SIZE), false),
        SliderId::ToolbarStrength(tool) => (format!("toolbar-strength-{tool}"), text(MessageId::WORKSPACE_CONTROL_BRUSH_OPACITY), false),
        SliderId::LayerProperty { layer, key } => {
            let label = snap
                .bar_view(layer_ui::CanvasBarSlot::Settings)
                .and_then(|bar| {
                    bar.items
                        .iter()
                        .chain(bar.entries.iter().filter_map(|entry| entry.item.as_ref()))
                        .find_map(|item| match &item.option {
                            layer_ui::ToolOption::Property { layer: item_layer, control, .. }
                                if item_layer == layer && control.key == *key =>
                            {
                                Some(control.label.as_str())
                            }
                            _ => None,
                        })
                })
                .or_else(|| {
                    snap.document
                        .layer_properties
                        .controls
                        .iter()
                        .find(|control| control.key == *key)
                        .map(|control| control.label.as_str())
                })
                .map_or_else(|| key.clone(), str::to_owned);
            (format!("layer-property-{key}"), label, true)
        }
        SliderId::GradientPosition { target, .. } => {
            let prefix = match target { layer_ui::GradientDestination::Tool { .. } => "gradient".into(), layer_ui::GradientDestination::Effect { key, .. } => format!("gradient-{key}") };
            (format!("{prefix}-position"), text(MessageId::TOOL_CONTROL_GROUP_POSITION), true)
        }
        SliderId::ProofNumber { key, .. } => (format!("proof-{key}"), layer_ui::proof_panel::number_label(key).map_or_else(|| (*key).to_owned(), text), false),
    }
}
