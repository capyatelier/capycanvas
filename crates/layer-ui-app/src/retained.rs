use std::hash::Hash;
use std::sync::Arc;

use ctk::{DepGenerations, DepMask, hash_key};
pub use ctk::rect_bits;
use layer_ui::{CommandState, UiSnapshot};

use crate::hit::{ComponentKey, HitTarget};
use crate::panels::PanelDeps;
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

pub const CHROME_DEP_HEADER: DepMask = DepMask::bit(DEP_HEADER);
pub const CHROME_DEP_LAYOUT: DepMask = DepMask::bit(DEP_LAYOUT);
pub const CHROME_DEP_CUSTOMIZATION: DepMask = DepMask::bit(DEP_CUSTOMIZATION);
pub const CHROME_DEP_BUBBLES: DepMask = DepMask::bit(DEP_BUBBLES);
pub const CHROME_DEP_THEME: DepMask = DepMask::bit(DEP_THEME);
pub const CHROME_DEP_GLASS: DepMask = DepMask::bit(DEP_GLASS);
pub const CHROME_DEP_HOST: DepMask = DepMask::bit(DEP_HOST);
pub const CHROME_DEP_COMMAND_SEARCH: DepMask = DepMask::bit(DEP_COMMAND_SEARCH);
pub const CHROME_DEP_CANVAS_BAR: DepMask = DepMask::bit(DEP_CANVAS_BAR);
pub const CHROME_DEP_WORKSPACE_UPDATE: DepMask = DepMask::bit(DEP_WORKSPACE_UPDATE);
pub const CHROME_DEP_LOCALIZATION: DepMask = DepMask::bit(DEP_LOCALIZATION);

const PANEL_DEPS_MASK: DepMask = DepMask::from_bits((1u64 << PanelDeps::COUNT) - 1);

pub const fn panel_deps_mask(mask: PanelDeps) -> DepMask {
    DepMask::from_bits(mask.bits() as u64)
}

#[derive(Clone, Debug, Default)]
pub struct StateGenerations {
    gens: DepGenerations,
}

impl StateGenerations {
    pub fn new() -> Self { Self { gens: DepGenerations::new() } }
    pub fn bump_deps(&mut self, mask: PanelDeps) { self.gens.bump(panel_deps_mask(mask)); }
    pub fn bump_all_deps(&mut self) { self.gens.bump(PANEL_DEPS_MASK); }
    pub fn bump_glass(&mut self) { self.gens.bump_bit(DEP_GLASS); }
    pub fn bump_theme_and_header(&mut self) { self.gens.bump(CHROME_DEP_THEME | CHROME_DEP_HEADER); }
    pub fn stamp(&self, mask: DepMask) -> u64 { self.gens.stamp(mask) }
    pub fn stamp_with<T: Hash>(&self, mask: DepMask, extra: T) -> u64 { self.gens.stamp_with(mask, extra) }

    pub fn update_from_snapshot(&mut self, prev: Option<&UiSnapshot>, next: &UiSnapshot) -> bool {
        let Some(prev) = prev else {
            self.gens.bump_all();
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
        any_changed
    }
}

fn commands_selection_changed(prev: &[CommandState], next: &[CommandState]) -> bool {
    prev.len() != next.len()
        || prev.iter().zip(next.iter()).any(|(a, b)| a.id != b.id || a.selected != b.selected)
}

pub type RetainedSubtree = ctk::RetainedSubtree<HitTarget, ComponentKey>;
pub type SubtreeBuilder = ctk::SubtreeBuilder<HitTarget, ComponentKey>;

pub(crate) fn colors_fingerprint(t: &CapyTokens) -> u64 {
    let (c, x) = (&t.color, &t.capy_color);
    hash_key((
        c.dark,
        [
            c.surface, c.surface_strip, x.source_glass, c.surface_subtle, x.switcher_glass, c.selection,
            x.document_tab_glass, c.text, c.secondary_text, c.accent, c.accent_fg, c.scrim, c.destructive,
            c.destructive_fill, c.error, c.control_fill, c.control_hover, c.border, c.divider, c.shadow,
            c.expanded_shadow, x.drop_hint_body, x.drop_hint_border,
        ].map(|rgba| rgba.0.map(f32::to_bits)),
    ))
}
