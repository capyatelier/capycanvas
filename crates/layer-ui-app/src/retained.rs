use std::{hash::Hash, sync::Arc};
pub use ctk::rect_bits;
use ctk::{DepGenerations, DepMask, LocalHit};
use layer_ui::UiSnapshot;
use crate::{hit::ComponentKey, panels::PanelDeps};

const DEP_HEADER: u8 = 32; const DEP_LAYOUT: u8 = 33; const DEP_CUSTOMIZATION: u8 = 34;
const DEP_BUBBLES: u8 = 35; const DEP_THEME: u8 = 36; const DEP_GLASS: u8 = 37;
const DEP_HOST: u8 = 38; const DEP_COMMAND_SEARCH: u8 = 39; const DEP_CANVAS_BAR: u8 = 40;
const DEP_WORKSPACE_UPDATE: u8 = 41; const DEP_BUBBLE_PLACEMENTS: u8 = 42;
const DEP_LOCALIZATION: u8 = 43;
const POLICY_HEADROOM_EPSILON: f32 = 1e-4;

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

pub const fn panel_deps_mask(mask: PanelDeps) -> DepMask { DepMask::from_bits(mask.bits() as u64) }

#[derive(Clone, Debug, Default)]
pub struct StateGenerations { gens: DepGenerations }

impl StateGenerations {
    pub fn new() -> Self { Self { gens: DepGenerations::new() } }
    pub fn bump_deps(&mut self, mask: PanelDeps) { self.gens.bump(panel_deps_mask(mask)); }
    pub fn bump_all_deps(&mut self) { self.gens.bump(PANEL_DEPS_MASK); }
    pub fn bump_glass(&mut self) { self.gens.bump_bit(DEP_GLASS); }
    pub fn bump_header(&mut self) { self.gens.bump_bit(DEP_HEADER); }
    pub fn glass(&self) -> u64 { self.gens.stamp(CHROME_DEP_GLASS) }
    pub fn bump_theme_and_header(&mut self) { self.gens.bump(CHROME_DEP_THEME | CHROME_DEP_HEADER); }
    pub fn stamp(&self, mask: DepMask) -> u64 { self.gens.stamp(mask) }
    pub fn stamp_with<T: Hash>(&self, mask: DepMask, extra: T) -> u64 { self.gens.stamp_with(mask, extra) }

    pub fn update_from_snapshot(&mut self, prev: Option<&UiSnapshot>, next: &UiSnapshot) -> bool {
        let Some(prev) = prev else { self.gens.bump_all(); return true; };
        let (mut any, mut deps) = (prev.acked_action_seq != next.acked_action_seq, PanelDeps::NONE);
        let header_drawer = |snap: &UiSnapshot| match snap.customization.drawer.as_ref().map(|d| d.anchor) {
            Some(layer_ui::DrawerAnchor::Header { id }) => Some(id),
            _ => None,
        };
        if (!Arc::ptr_eq(&prev.header_items, &next.header_items) && prev.header_items != next.header_items)
            || prev.workspace_switcher_options.is_some() != next.workspace_switcher_options.is_some()
            || prev.settings.settings.zen_icon != next.settings.settings.zen_icon
            || prev.settings.settings_open != next.settings.settings_open
            || prev.document.document_file.modified != next.document.document_file.modified
            || header_drawer(prev) != header_drawer(next)
        {
            self.bump_header();
            any = true;
        }

        let mut add = |cond: bool, d: PanelDeps| if cond { deps = deps.union(d); };

        if !Arc::ptr_eq(&prev.settings, &next.settings) {
            any = true;
            if prev.settings.theme != next.settings.theme || prev.settings.palette != next.settings.palette
                || prev.settings.platform != next.settings.platform
                || prev.settings.high_contrast != next.settings.high_contrast
            { self.bump_theme_and_header(); }
            if !Arc::ptr_eq(&prev.settings.localization, &next.settings.localization) {
                self.gens.bump(PANEL_DEPS_MASK | CHROME_DEP_HEADER | CHROME_DEP_LAYOUT | CHROME_DEP_LOCALIZATION);
            }
            add(prev.settings.soft_proof != next.settings.soft_proof
                || prev.settings.preview_sdr != next.settings.preview_sdr
                || prev.settings.gamut_warning != next.settings.gamut_warning, PanelDeps::PROOF);
            add(prev.settings.hdr_display_available != next.settings.hdr_display_available, PanelDeps::HDR);
        }
        if !Arc::ptr_eq(&prev.layout, &next.layout) || !Arc::ptr_eq(&prev.layout_input, &next.layout_input) {
            any = true;
            self.gens.bump(CHROME_DEP_LAYOUT | CHROME_DEP_HEADER);
        }
        if self.gens.advance_arc_if(DEP_CUSTOMIZATION, &prev.customization, &next.customization) {
            any = true;
            if prev.customization.header_editing != next.customization.header_editing { self.gens.bump_bit(DEP_HEADER); }
        }
        any |= self.gens.advance_arc_if(DEP_WORKSPACE_UPDATE, &prev.workspace_update, &next.workspace_update);
        any |= self.gens.advance_arc_if(DEP_HOST, &prev.host, &next.host);
        any |= self.gens.advance_arc_if(DEP_COMMAND_SEARCH, &prev.command_search, &next.command_search);
        any |= self.gens.advance_arc_if(DEP_CANVAS_BAR, &prev.canvas_bar, &next.canvas_bar);
        any |= self.gens.advance_arc_if(DEP_BUBBLES, &prev.bubbles, &next.bubbles);
        any |= self.gens.advance_arc_if(DEP_BUBBLE_PLACEMENTS, &prev.bubble_placements, &next.bubble_placements);

        if !Arc::ptr_eq(&prev.document, &next.document) {
            any = true;
            add(!Arc::ptr_eq(&prev.document.layers, &next.document.layers)
                || prev.document.layer_tools != next.document.layer_tools
                || crate::popup::active_document_id_str(prev) != crate::popup::active_document_id_str(next),
                PanelDeps::DOCUMENT_LAYERS);
            add(prev.document.layer_properties != next.document.layer_properties, PanelDeps::DOCUMENT_PROPERTIES);
            add(prev.document.layer_tools.tool.picks_color() != next.document.layer_tools.tool.picks_color(), PanelDeps::BRUSH_TOOL_SETTINGS);
            if prev.document.tabs != next.document.tabs {
                add(true, PanelDeps::DOCUMENT_TABS);
                self.gens.bump_bit(DEP_HEADER);
            }
            let f_diff = prev.filter_catalog_revision != next.filter_catalog_revision
                || prev.document.filter_catalog_revision != next.document.filter_catalog_revision
                || prev.document.filter_picker != next.document.filter_picker;
            add(f_diff || prev.document.adjustments.iter().map(|a| a.label.as_ref())
                .ne(next.document.adjustments.iter().map(|a| a.label.as_ref())), PanelDeps::DOCUMENT_ADJUSTMENTS);
            add(f_diff || prev.document.filter_categories.iter().map(|c| c.label.as_ref())
                .ne(next.document.filter_categories.iter().map(|c| c.label.as_ref())), PanelDeps::DOCUMENT_FILTERS);
        }
        if !Arc::ptr_eq(&prev.brush, &next.brush) {
            any = true;
            add(prev.brush.brush != next.brush.brush, PanelDeps::BRUSH_STATE);
            add(prev.brush.colors != next.brush.colors, PanelDeps::BRUSH_COLORS);
            let (pl, nl) = (&prev.brush.color_library, &next.brush.color_library);
            add(pl.active != nl.active || pl.selected != nl.selected || pl.history != nl.history
                || pl.palettes != nl.palettes || pl.pending_name != nl.pending_name, PanelDeps::BRUSH_LIBRARY);
            let brush_changed = |brush: &layer_ui::snapshot::BrushSnapshot| {
                brush.tool_set.subtools.iter().chain(&brush.tool_panels.tools.subtools)
                    .any(|i| i.selected && i.changed)
            };
            let picker_controls = |p: &layer_ui::ColorPickerState| (p.calibrating, p.layer, p.can_sample_layer, p.sample_width, p.sample_sizes);
            add(prev.brush.tool_settings != next.brush.tool_settings
                || prev.brush.tool_extra != next.brush.tool_extra
                || prev.brush.tool_actions != next.brush.tool_actions
                || brush_changed(&prev.brush) != brush_changed(&next.brush)
                || picker_controls(&prev.brush.color_picker) != picker_controls(&next.brush.color_picker), PanelDeps::BRUSH_TOOL_SETTINGS);
            add(prev.brush.tool_set != next.brush.tool_set || prev.brush.tool_panels != next.brush.tool_panels,
                PanelDeps::BRUSH_TOOL_SET);
            add(prev.brush.tool_options != next.brush.tool_options
                || prev.brush.toolbar_context_generation != next.brush.toolbar_context_generation,
                PanelDeps::BRUSH_TOOL_OPTIONS);
        }
        if !Arc::ptr_eq(&prev.commands, &next.commands) {
            any = true;
            add(prev.commands.as_ref() != next.commands.as_ref(), PanelDeps::COMMANDS);
            let tool_command = |c: &&layer_ui::CommandState| next.brush.tool_actions.iter().any(|a| a.command == c.id);
            add(prev.commands.iter().filter(tool_command).ne(next.commands.iter().filter(tool_command)), PanelDeps::BRUSH_TOOL_SETTINGS);
            let navigator_command = |c: &&layer_ui::CommandState| layer_ui::NAVIGATOR_COMMANDS.contains(&c.id);
            add(prev.commands.iter().filter(navigator_command).ne(next.commands.iter().filter(navigator_command)), PanelDeps::NAVIGATOR_COMMANDS);
            let proof_command = |c: &&layer_ui::CommandState| matches!(c.id, layer_ui::CommandId::GamutWarning | layer_ui::CommandId::SoftProofSetup);
            add(prev.commands.iter().filter(proof_command).map(|c| (c.id, c.enabled))
                .ne(next.commands.iter().filter(proof_command).map(|c| (c.id, c.enabled))), PanelDeps::PROOF);
        }
        if !Arc::ptr_eq(&prev.camera, &next.camera) { any = true; add(true, PanelDeps::CAMERA); }
        if !Arc::ptr_eq(&prev.histograms, &next.histograms) { any = true; add(true, PanelDeps::HISTOGRAMS); }
        if !Arc::ptr_eq(&prev.stats, &next.stats) { any = true; add(true, PanelDeps::STATS); }

        let headroom_diff = (prev.display_headroom - next.display_headroom).abs() > POLICY_HEADROOM_EPSILON;
        if prev.sdr_rendition != next.sdr_rendition || prev.preview_sdr != next.preview_sdr
            || prev.soft_proof != next.soft_proof || prev.gamut_warning != next.gamut_warning || headroom_diff
            || prev.proof_mode != next.proof_mode || prev.proof_profile_name != next.proof_profile_name
        { any = true; add(true, PanelDeps::PROOF); }
        if prev.is_float_document != next.is_float_document
            || prev.hdr_display_available != next.hdr_display_available || headroom_diff
        { any = true; add(true, PanelDeps::HDR); }
        if deps != PanelDeps::NONE { self.bump_deps(deps); }
        any
    }
}

pub type RetainedSubtree = ctk::RetainedSubtree<LocalHit, ComponentKey>;
pub type SubtreeBuilder = ctk::SubtreeBuilder<LocalHit, ComponentKey>;
pub type CapyPaintCtx<'a> = ctk::PaintCtx<'a, LocalHit, ComponentKey>;
