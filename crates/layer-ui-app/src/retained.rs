use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::num::NonZeroU64;
use std::sync::Arc;

use ctk::{DepGenerations, DepMask, PodDamageTracker, WidgetId, WindowChromeState};
pub use ctk::rect_bits;
use ctk_scene::{Rect, ScrollOffset};
use layer_ui::{Bounds, CommandState, TabHit, UiSnapshot};

use crate::hit::{ComponentKey, HitTarget};
use crate::inventory::{PanelInventory, WorkspaceInventory};
use crate::panel_ctx::PanelRenderOutput;
use crate::panels::PanelDeps;
use crate::property_nodes::ScenePropertyNodes;
use crate::theme::CapyTokens;

const DEP_HEADER: u8 = 32;
const DEP_LAYOUT: u8 = 33;
const DEP_CUSTOMIZATION: u8 = 34;
const DEP_BUBBLES: u8 = 35;
const DEP_THEME: u8 = 36;
const DEP_GLASS: u8 = 37;
const DEP_HOST: u8 = 38;
const DEP_COMMAND_SEARCH: u8 = 39;
const DEP_CANVAS_BAR: u8 = 40;
const DEP_WORKSPACE_UPDATE: u8 = 41;
const DEP_BUBBLE_PLACEMENTS: u8 = 42;
const DEP_LOCALIZATION: u8 = 43;

pub const CHROME_DEP_HOST: DepMask = DepMask::bit(DEP_HOST);
pub const CHROME_DEP_COMMAND_SEARCH: DepMask = DepMask::bit(DEP_COMMAND_SEARCH);
pub const CHROME_DEP_CANVAS_BAR: DepMask = DepMask::bit(DEP_CANVAS_BAR);
pub const CHROME_DEP_LAYOUT: DepMask = DepMask::bit(DEP_LAYOUT);
pub const CHROME_DEP_LOCALIZATION: DepMask = DepMask::bit(DEP_LOCALIZATION);

const PANEL_DEPS_MASK: DepMask = DepMask::from_bits((1u64 << PanelDeps::COUNT) - 1);

#[derive(Clone, Debug)]
pub struct StateGenerations {
    gens: DepGenerations,
    pub header_gen: u64,
    pub layout_gen: u64,
    pub customization_gen: u64,
    pub bubbles_gen: u64,
    pub theme_gen: u64,
    pub glass_gen: u64,
}

impl Default for StateGenerations {
    fn default() -> Self {
        Self::new()
    }
}

impl StateGenerations {
    pub fn new() -> Self {
        Self {
            gens: DepGenerations::new(),
            header_gen: 1,
            layout_gen: 1,
            customization_gen: 1,
            bubbles_gen: 1,
            theme_gen: 1,
            glass_gen: 1,
        }
    }

    pub fn bump_deps(&mut self, mask: PanelDeps) {
        self.gens.bump(DepMask::from_bits(u64::from(mask.bits())));
    }

    pub fn bump_all_deps(&mut self) {
        self.gens.bump(PANEL_DEPS_MASK);
    }

    pub fn bump_glass(&mut self) {
        self.gens.bump_bit(DEP_GLASS);
        self.glass_gen = self.gens.generation(DEP_GLASS);
    }

    pub fn bump_theme_and_header(&mut self) {
        self.gens.bump(DepMask::bit(DEP_THEME) | DepMask::bit(DEP_HEADER));
        self.theme_gen = self.gens.generation(DEP_THEME);
        self.header_gen = self.gens.generation(DEP_HEADER);
    }

    pub fn deps_fingerprint(&self, mask: PanelDeps) -> u64 {
        self.gens.stamp(DepMask::from_bits(u64::from(mask.bits())))
    }

    pub fn stamp(&self, mask: DepMask) -> u64 {
        self.gens.stamp(mask)
    }

    fn sync_public_fields(&mut self) {
        self.header_gen = self.gens.generation(DEP_HEADER);
        self.layout_gen = self.gens.generation(DEP_LAYOUT);
        self.customization_gen = self.gens.generation(DEP_CUSTOMIZATION);
        self.bubbles_gen = self.gens.generation(DEP_BUBBLES);
        self.theme_gen = self.gens.generation(DEP_THEME);
        self.glass_gen = self.gens.generation(DEP_GLASS);
    }

    pub fn update_from_snapshot(&mut self, prev: Option<&UiSnapshot>, next: &UiSnapshot) -> bool {
        let Some(prev) = prev else {
            self.gens.bump_all();
            self.sync_public_fields();
            return true;
        };

        let mut any_changed = prev.acked_action_seq != next.acked_action_seq;
        let mut dirty_deps = PanelDeps::NONE;

        if !Arc::ptr_eq(&prev.settings, &next.settings) {
            any_changed = true;
            if prev.settings.theme != next.settings.theme
                || prev.settings.palette != next.settings.palette
                || prev.settings.platform != next.settings.platform
            {
                self.gens.bump(DepMask::bit(DEP_THEME) | DepMask::bit(DEP_HEADER));
            }
            if !Arc::ptr_eq(&prev.settings.localization, &next.settings.localization) {
                self.gens.bump(
                    PANEL_DEPS_MASK
                        | DepMask::bit(DEP_HEADER)
                        | DepMask::bit(DEP_LAYOUT)
                        | DepMask::bit(DEP_LOCALIZATION),
                );
            }
            if prev.settings.soft_proof != next.settings.soft_proof
                || prev.settings.preview_sdr != next.settings.preview_sdr
                || prev.settings.gamut_warning != next.settings.gamut_warning
            {
                dirty_deps = dirty_deps.union(PanelDeps::PROOF);
            }
            if prev.settings.hdr_display_available != next.settings.hdr_display_available {
                dirty_deps = dirty_deps.union(PanelDeps::HDR);
            }
        }

        if !Arc::ptr_eq(&prev.layout, &next.layout)
            || !Arc::ptr_eq(&prev.layout_input, &next.layout_input)
        {
            any_changed = true;
            self.gens.bump(DepMask::bit(DEP_LAYOUT) | DepMask::bit(DEP_HEADER));
        }

        if self.gens.advance_arc_if(DEP_CUSTOMIZATION, &prev.customization, &next.customization) {
            any_changed = true;
            if prev.customization.header_editing != next.customization.header_editing {
                self.gens.bump_bit(DEP_HEADER);
            }
        }

        any_changed |= self.gens.advance_arc_if(DEP_WORKSPACE_UPDATE, &prev.workspace_update, &next.workspace_update);
        any_changed |= self.gens.advance_arc_if(DEP_HOST, &prev.host, &next.host);
        any_changed |= self.gens.advance_arc_if(DEP_COMMAND_SEARCH, &prev.command_search, &next.command_search);
        any_changed |= self.gens.advance_arc_if(DEP_CANVAS_BAR, &prev.canvas_bar, &next.canvas_bar);
        any_changed |= self.gens.advance_arc_if(DEP_BUBBLES, &prev.bubbles, &next.bubbles);
        any_changed |= self.gens.advance_arc_if(DEP_BUBBLE_PLACEMENTS, &prev.bubble_placements, &next.bubble_placements);

        if !Arc::ptr_eq(&prev.document, &next.document) {
            any_changed = true;
            if !Arc::ptr_eq(&prev.document.layers, &next.document.layers)
                || prev.document.layer_tools != next.document.layer_tools
            {
                dirty_deps = dirty_deps.union(PanelDeps::DOCUMENT_LAYERS);
            }
            if prev.document.layer_properties != next.document.layer_properties {
                dirty_deps = dirty_deps.union(PanelDeps::DOCUMENT_PROPERTIES);
            }
            if prev.document.tabs != next.document.tabs {
                dirty_deps = dirty_deps.union(PanelDeps::DOCUMENT_TABS);
                self.gens.bump_bit(DEP_HEADER);
            }
            let filter_rev_diff = prev.filter_catalog_revision != next.filter_catalog_revision
                || prev.document.filter_catalog_revision != next.document.filter_catalog_revision
                || prev.document.filter_picker != next.document.filter_picker;
            if filter_rev_diff
                || prev.document.adjustments.len() != next.document.adjustments.len()
                || prev
                    .document
                    .adjustments
                    .iter()
                    .map(|a| a.label.as_ref())
                    .ne(next.document.adjustments.iter().map(|a| a.label.as_ref()))
            {
                dirty_deps = dirty_deps.union(PanelDeps::DOCUMENT_ADJUSTMENTS);
            }
            if filter_rev_diff
                || prev.document.filter_categories.len() != next.document.filter_categories.len()
                || prev
                    .document
                    .filter_categories
                    .iter()
                    .map(|c| c.label.as_ref())
                    .ne(next.document.filter_categories.iter().map(|c| c.label.as_ref()))
            {
                dirty_deps = dirty_deps.union(PanelDeps::DOCUMENT_FILTERS);
            }
        }

        if !Arc::ptr_eq(&prev.brush, &next.brush) {
            any_changed = true;
            if prev.brush.brush != next.brush.brush {
                dirty_deps = dirty_deps.union(PanelDeps::BRUSH_STATE);
            }
            if prev.brush.colors != next.brush.colors {
                dirty_deps = dirty_deps.union(PanelDeps::BRUSH_COLORS);
            }
            let (prev_lib, next_lib) = (&prev.brush.color_library, &next.brush.color_library);
            if prev_lib.active != next_lib.active
                || prev_lib.selected != next_lib.selected
                || prev_lib.history != next_lib.history
                || prev_lib.palettes.len() != next_lib.palettes.len()
                || prev_lib.palettes.iter().zip(next_lib.palettes.iter()).any(|(a, b)| {
                    a.id != b.id || a.name != b.name || a.swatches.len() != b.swatches.len()
                })
            {
                dirty_deps = dirty_deps.union(PanelDeps::BRUSH_LIBRARY);
            }
            if prev.brush.tool_settings != next.brush.tool_settings {
                dirty_deps = dirty_deps.union(PanelDeps::BRUSH_TOOL_SETTINGS);
            }
            if prev.brush.tool_set != next.brush.tool_set
                || prev.brush.tool_panels != next.brush.tool_panels
            {
                dirty_deps = dirty_deps.union(PanelDeps::BRUSH_TOOL_SET);
            }
            if prev.brush.tool_options != next.brush.tool_options
                || prev.brush.toolbar_context_generation != next.brush.toolbar_context_generation
            {
                dirty_deps = dirty_deps.union(PanelDeps::BRUSH_TOOL_OPTIONS);
            }
        }

        if !Arc::ptr_eq(&prev.commands, &next.commands) {
            any_changed = true;
            if commands_selection_changed(&prev.commands, &next.commands) {
                dirty_deps = dirty_deps.union(PanelDeps::COMMANDS);
            }
        }
        if !Arc::ptr_eq(&prev.camera, &next.camera) {
            any_changed = true;
            dirty_deps = dirty_deps.union(PanelDeps::CAMERA);
        }
        if !Arc::ptr_eq(&prev.histograms, &next.histograms) {
            any_changed = true;
            dirty_deps = dirty_deps.union(PanelDeps::HISTOGRAMS);
        }
        if !Arc::ptr_eq(&prev.stats, &next.stats) {
            any_changed = true;
            dirty_deps = dirty_deps.union(PanelDeps::STATS);
        }

        if prev.sdr_rendition != next.sdr_rendition
            || prev.preview_sdr != next.preview_sdr
            || prev.soft_proof != next.soft_proof
            || prev.gamut_warning != next.gamut_warning
            || (prev.display_headroom - next.display_headroom).abs() > 1e-4
        {
            any_changed = true;
            dirty_deps = dirty_deps.union(PanelDeps::PROOF);
        }

        if prev.is_float_document != next.is_float_document
            || prev.hdr_display_available != next.hdr_display_available
            || (prev.display_headroom - next.display_headroom).abs() > 1e-4
        {
            any_changed = true;
            dirty_deps = dirty_deps.union(PanelDeps::HDR);
        }

        if dirty_deps != PanelDeps::NONE {
            self.bump_deps(dirty_deps);
        }
        self.sync_public_fields();
        any_changed
    }
}

fn commands_selection_changed(prev: &[CommandState], next: &[CommandState]) -> bool {
    prev.len() != next.len()
        || prev.iter().zip(next.iter()).any(|(a, b)| a.id != b.id || a.selected != b.selected)
}

pub type RetainedSubtree = ctk::RetainedSubtree<HitTarget, ComponentKey>;
pub type SubtreeBuilder = ctk::SubtreeBuilder<HitTarget, ComponentKey>;

pub fn bounds_bits(b: Bounds) -> [u32; 4] {
    [b.x.to_bits(), b.y.to_bits(), b.width.to_bits(), b.height.to_bits()]
}

pub(crate) fn colors_fingerprint(t: &CapyTokens) -> u64 {
    let (c, x) = (&t.color, &t.capy_color);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    c.dark.hash(&mut h);
    for rgba in [
        c.surface, c.surface_strip, x.source_glass, c.surface_subtle, x.switcher_glass, c.selection,
        x.document_tab_glass, c.text, c.secondary_text, c.accent, c.accent_fg, c.scrim, c.destructive,
        c.destructive_fill, c.error, c.control_fill, c.control_hover, c.border, c.divider, c.shadow,
        c.expanded_shadow, x.drop_hint_body, x.drop_hint_border,
    ] {
        rgba.0.map(f32::to_bits).hash(&mut h);
    }
    h.finish()
}

pub(crate) fn hash_chrome(chrome: WindowChromeState, h: &mut impl Hasher) {
    chrome.maximized.hash(h);
    chrome.fullscreen.hash(h);
    chrome.outer_corner_radius.to_bits().hash(h);
    chrome.capabilities.window_menu.hash(h);
    chrome.capabilities.maximize.hash(h);
    chrome.capabilities.minimize.hash(h);
}

pub fn rebase_panel_output(
    src: &PanelRenderOutput,
    translation: [f32; 2],
    scroll_offset: ScrollOffset,
    dst: &mut PanelRenderOutput,
    property_nodes: &mut ScenePropertyNodes,
) {
    for (&key, binding) in &src.scroll_bindings {
        let mut rebased = *binding;
        rebased.scroll_id = scroll_offset.rebase(binding.scroll_id);
        rebased.viewport_rect = binding.viewport_rect.translate(translation[0], translation[1]);
        dst.scroll_bindings.insert(key, rebased);
        property_nodes.scrolls.insert(key, rebased);
    }

    for ((panel, id), binding) in &src.slider_bindings {
        let mut rebased = *binding;
        rebased.track = binding.track.translate(translation[0], translation[1]);
        dst.slider_bindings.insert((*panel, id.clone()), rebased);
        property_nodes.panel_sliders.insert((*panel, id.clone()), rebased);
        property_nodes.sliders.insert(id.clone(), rebased);
    }

    for (&layer_id, &tx) in &src.layer_row_transforms {
        dst.layer_row_transforms.insert(layer_id, tx);
        property_nodes.layer_rows.insert(layer_id, tx);
    }

    dst.requested_thumbnails.extend_from_slice(&src.requested_thumbnails);

    for ov in &src.navigator_overviews {
        let mut moved = *ov;
        moved.overview_rect = ov.overview_rect.translate(translation[0], translation[1]);
        moved.clip_rect = ov.clip_rect.translate(translation[0], translation[1]);
        dst.navigator_overviews.push(moved);
    }

    if let Some(rename_rect) = src.inline_rename_rect {
        dst.inline_rename_rect = Some(rename_rect.translate(translation[0], translation[1]));
    }
}

pub fn rebase_group_metadata(
    group_id: u32,
    tabs: Option<&(Vec<TabHit>, Bounds)>,
    panel_inv: Option<&PanelInventory>,
    translation: [f32; 2],
    group_tabs: &mut HashMap<u32, (Vec<TabHit>, Bounds)>,
    inventory: Option<&mut WorkspaceInventory>,
) {
    if let Some((tabs, clip_bounds)) = tabs {
        let moved_tabs: Vec<TabHit> = tabs
            .iter()
            .map(|t| TabHit {
                group: t.group,
                index: t.index,
                bounds: Bounds {
                    x: t.bounds.x + translation[0],
                    y: t.bounds.y + translation[1],
                    width: t.bounds.width,
                    height: t.bounds.height,
                },
            })
            .collect();
        let moved_clip = Bounds {
            x: clip_bounds.x + translation[0],
            y: clip_bounds.y + translation[1],
            width: clip_bounds.width,
            height: clip_bounds.height,
        };
        group_tabs.insert(group_id, (moved_tabs, moved_clip));
    }

    if let (Some(ws_inv), Some(panel_inv)) = (inventory, panel_inv) {
        ws_inv.insert(panel_inv.translated(translation[0], translation[1]));
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceDamageKey {
    pub viewport_bits: [u32; 2],
    pub scale_bits: u32,
    pub dark: bool,
    pub chrome: ctk::WindowChromeState,
}

fn surface_damage_hash(key: SurfaceDamageKey, zen_opacity: f32) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key.viewport_bits.hash(&mut h);
    key.scale_bits.hash(&mut h);
    key.dark.hash(&mut h);
    hash_chrome(key.chrome, &mut h);
    zen_opacity.to_bits().hash(&mut h);
    h.finish()
}

fn damage_widget_id(key: ComponentKey) -> WidgetId {
    WidgetId::keyed(WidgetId::from_raw(NonZeroU64::new(1).unwrap()), key)
}

#[derive(Clone, Debug, Default)]
pub struct SubtreeDamageTracker {
    inner: PodDamageTracker,
}

impl SubtreeDamageTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin_frame(&mut self) {
        self.inner.begin_frame();
    }

    pub fn record_subtree(
        &mut self,
        key: ComponentKey,
        subtree: &RetainedSubtree,
        translation: [f32; 2],
        theme: &CapyTokens,
    ) {
        if subtree.base_rect.is_empty() && subtree.content_damage_base.is_empty() {
            return;
        }
        let world_bounds = subtree.base_rect.translate(translation[0], translation[1]);
        let shadow_bounds = if subtree.content_damage_base.is_empty() {
            theme.elevation.shadow_bounds(world_bounds, subtree.elevated)
        } else {
            subtree.content_damage_base.iter().fold(Rect::ZERO, |u, r| {
                u.union(theme.elevation.shadow_bounds(r.translate(translation[0], translation[1]), subtree.elevated))
            })
        };
        let content_damage = if subtree.content_damage_base.is_empty() {
            if world_bounds.is_empty() {
                Vec::new()
            } else {
                vec![world_bounds.expand(theme.dirty_expand_pad)]
            }
        } else {
            subtree
                .content_damage_base
                .iter()
                .filter(|r| !r.is_empty())
                .map(|r| r.translate(translation[0], translation[1]).expand(theme.dirty_expand_pad))
                .collect()
        };
        self.inner.record(damage_widget_id(key), subtree.revision, world_bounds, shadow_bounds, content_damage);
    }

    pub fn finish_frame(
        &mut self,
        surface_key: SurfaceDamageKey,
        zen_opacity: f32,
        viewport: [f32; 2],
        force_full: bool,
    ) -> (bool, Vec<Rect>) {
        self.inner
            .finish_frame(surface_damage_hash(surface_key, zen_opacity), viewport, force_full)
    }
}
