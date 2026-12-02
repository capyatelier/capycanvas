use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use layer_ui::{Bounds, CommandState, Panel, TabHit, UiSnapshot};
use ctk_scene::{Rect, ScrollId};
pub use ctk::rect_bits;

use crate::inventory::{PanelInventory, WorkspaceInventory};
use crate::hit::{ComponentKey, HitTarget};
use crate::panel_ctx::PanelRenderOutput;
use crate::panels::PanelDeps;
use crate::property_nodes::ScenePropertyNodes;
use crate::theme::UiTheme;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SubtreeKey {
    Header,
    Bridges,
    CollapsedColumn(u32),
    Group(u32),
    Drawer(u32),
    Bubble(u32),
    DropHint,
}

#[derive(Clone, Debug)]
pub struct StateGenerations {
    deps: [u64; PanelDeps::COUNT],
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
            deps: [1; PanelDeps::COUNT],
            header_gen: 1,
            layout_gen: 1,
            customization_gen: 1,
            bubbles_gen: 1,
            theme_gen: 1,
            glass_gen: 1,
        }
    }

    pub fn bump_deps(&mut self, mask: PanelDeps) {
        let bits = mask.bits();
        for (idx, slot) in self.deps.iter_mut().enumerate() {
            if (bits & (1u32 << idx)) != 0 {
                *slot = slot.wrapping_add(1);
            }
        }
    }

    pub fn bump_all_deps(&mut self) {
        for slot in &mut self.deps {
            *slot = slot.wrapping_add(1);
        }
    }

    pub fn deps_fingerprint(&self, mask: PanelDeps) -> u64 {
        let bits = mask.bits();
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for (idx, &generation) in self.deps.iter().enumerate() {
            if (bits & (1u32 << idx)) != 0 {
                hash ^= generation.wrapping_add((idx as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
                hash = hash.wrapping_mul(0x1000_0000_01b3);
            }
        }
        hash
    }

    pub fn update_from_snapshot(&mut self, prev: Option<&UiSnapshot>, next: &UiSnapshot) -> bool {
        let Some(prev) = prev else {
            self.bump_all_deps();
            self.header_gen = self.header_gen.wrapping_add(1);
            self.layout_gen = self.layout_gen.wrapping_add(1);
            self.customization_gen = self.customization_gen.wrapping_add(1);
            self.bubbles_gen = self.bubbles_gen.wrapping_add(1);
            self.theme_gen = self.theme_gen.wrapping_add(1);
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
                self.theme_gen = self.theme_gen.wrapping_add(1);
                self.header_gen = self.header_gen.wrapping_add(1);
            }
            if !Arc::ptr_eq(&prev.settings.localization, &next.settings.localization) {
                self.bump_all_deps();
                self.header_gen = self.header_gen.wrapping_add(1);
                self.layout_gen = self.layout_gen.wrapping_add(1);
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
            self.layout_gen = self.layout_gen.wrapping_add(1);
            self.header_gen = self.header_gen.wrapping_add(1);
        }

        if !Arc::ptr_eq(&prev.customization, &next.customization) {
            any_changed = true;
            self.customization_gen = self.customization_gen.wrapping_add(1);
            if prev.customization.header_editing != next.customization.header_editing {
                self.header_gen = self.header_gen.wrapping_add(1);
            }
        }

        if !Arc::ptr_eq(&prev.workspace_update, &next.workspace_update) {
            any_changed = true;
        }

        if !Arc::ptr_eq(&prev.host, &next.host) {
            any_changed = true;
        }

        if !Arc::ptr_eq(&prev.command_search, &next.command_search) {
            any_changed = true;
        }

        if !Arc::ptr_eq(&prev.canvas_bar, &next.canvas_bar) {
            any_changed = true;
        }

        if !Arc::ptr_eq(&prev.bubbles, &next.bubbles) {
            any_changed = true;
            self.bubbles_gen = self.bubbles_gen.wrapping_add(1);
        }
        if !Arc::ptr_eq(&prev.bubble_placements, &next.bubble_placements) {
            any_changed = true;
        }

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
                self.header_gen = self.header_gen.wrapping_add(1);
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
            let prev_lib = &prev.brush.color_library;
            let next_lib = &next.brush.color_library;
            if prev_lib.active != next_lib.active
                || prev_lib.selected != next_lib.selected
                || prev_lib.history != next_lib.history
                || prev_lib.palettes.len() != next_lib.palettes.len()
                || prev_lib
                    .palettes
                    .iter()
                    .zip(next_lib.palettes.iter())
                    .any(|(a, b)| {
                        a.id != b.id
                            || a.name != b.name
                            || a.swatches.len() != b.swatches.len()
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
        || prev
            .iter()
            .zip(next.iter())
            .any(|(a, b)| a.id != b.id || a.selected != b.selected)
}

#[derive(Clone, Debug, Default)]
pub struct CapySubtreeData {
    pub panel_output: PanelRenderOutput,
    pub group_tabs: Option<(Vec<TabHit>, Bounds)>,
    pub inventory: Option<PanelInventory>,
}

pub type RetainedSubtree = ctk::RetainedSubtree<HitTarget, ComponentKey, CapySubtreeData>;
pub type SubtreeCache<K> = ctk::SubtreeCache<K, HitTarget, ComponentKey, CapySubtreeData>;
pub type SubtreeBuilder = ctk::SubtreeBuilder<HitTarget, ComponentKey, CapySubtreeData>;

pub fn bounds_bits(b: Bounds) -> [u32; 4] {
    [b.x.to_bits(), b.y.to_bits(), b.width.to_bits(), b.height.to_bits()]
}

pub struct SubtreeSpliceTarget<'a> {
    pub scene: ctk::SubtreeSpliceTarget<'a, HitTarget, ComponentKey>,
    pub panel_output: &'a mut PanelRenderOutput,
    pub property_nodes: &'a mut ScenePropertyNodes,
    pub group_tabs: &'a mut HashMap<u32, (Vec<TabHit>, Bounds)>,
    pub inventory: Option<&'a mut WorkspaceInventory>,
}

impl<'a> Deref for SubtreeSpliceTarget<'a> {
    type Target = ctk::SubtreeSpliceTarget<'a, HitTarget, ComponentKey>;

    fn deref(&self) -> &Self::Target {
        &self.scene
    }
}

impl DerefMut for SubtreeSpliceTarget<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.scene
    }
}

impl SubtreeSpliceTarget<'_> {
    pub fn splice_subtree(
        &mut self,
        subtree: &RetainedSubtree,
        live_translation: [f32; 2],
        group_id_for_tabs: Option<u32>,
        fallback_panel: Option<Panel>,
    ) {
        let offsets = subtree.splice_into(
            live_translation,
            &mut self.scene,
            HitTarget::translated_and_rebased,
            |target| target.default_owner(fallback_panel),
        );
        let scroll_base = offsets.scroll_base;
        let extra = &subtree.extra;

        for (&key, binding) in &extra.panel_output.scroll_bindings {
            let mut rebased = *binding;
            rebased.scroll_id = ScrollId(binding.scroll_id.0 + scroll_base);
            rebased.viewport_rect = binding
                .viewport_rect
                .translate(live_translation[0], live_translation[1]);
            self.panel_output.scroll_bindings.insert(key, rebased);
            self.property_nodes.scrolls.insert(key, rebased);
        }

        for ((panel, id), binding) in &extra.panel_output.slider_bindings {
            let mut rebased = *binding;
            rebased.track = binding
                .track
                .translate(live_translation[0], live_translation[1]);
            self.panel_output
                .slider_bindings
                .insert((*panel, id.clone()), rebased);
            self.property_nodes
                .panel_sliders
                .insert((*panel, id.clone()), rebased);
            self.property_nodes.sliders.insert(id.clone(), rebased);
        }

        for (&layer_id, &tx) in &extra.panel_output.layer_row_transforms {
            self.panel_output
                .layer_row_transforms
                .insert(layer_id, tx);
            self.property_nodes.layer_rows.insert(layer_id, tx);
        }

        self.panel_output
            .requested_thumbnails
            .extend_from_slice(&extra.panel_output.requested_thumbnails);

        for ov in &extra.panel_output.navigator_overviews {
            let mut moved = *ov;
            moved.overview_rect = ov
                .overview_rect
                .translate(live_translation[0], live_translation[1]);
            moved.clip_rect = ov
                .clip_rect
                .translate(live_translation[0], live_translation[1]);
            self.panel_output.navigator_overviews.push(moved);
        }

        if let Some(rename_rect) = extra.panel_output.inline_rename_rect {
            self.panel_output.inline_rename_rect =
                Some(rename_rect.translate(live_translation[0], live_translation[1]));
        }

        if let (Some(gid), Some((tabs, clip_bounds))) = (group_id_for_tabs, &extra.group_tabs) {
            let moved_tabs: Vec<TabHit> = tabs
                .iter()
                .map(|t| TabHit {
                    group: t.group,
                    index: t.index,
                    bounds: Bounds {
                        x: t.bounds.x + live_translation[0],
                        y: t.bounds.y + live_translation[1],
                        width: t.bounds.width,
                        height: t.bounds.height,
                    },
                })
                .collect();
            let moved_clip = Bounds {
                x: clip_bounds.x + live_translation[0],
                y: clip_bounds.y + live_translation[1],
                width: clip_bounds.width,
                height: clip_bounds.height,
            };
            self.group_tabs.insert(gid, (moved_tabs, moved_clip));
        }

        if let (Some(ws_inv), Some(panel_inv)) =
            (self.inventory.as_deref_mut(), extra.inventory.as_ref())
        {
            ws_inv.insert(panel_inv.translated(live_translation[0], live_translation[1]));
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct SubtreeFrameRecord {
    revision: u64,
    translation: [f32; 2],
    base_rect: Rect,
    shadow_bounds: Rect,
    content_damage: Vec<Rect>,
    elevated: bool,
    z_index: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceDamageKey {
    pub viewport_bits: [u32; 2],
    pub scale_bits: u32,
    pub dark: bool,
    pub chrome: ctk::WindowChromeState,
}

#[derive(Clone, Debug, Default)]
pub struct SubtreeDamageTracker {
    prev_surface_key: Option<SurfaceDamageKey>,
    prev_zen_opacity_bits: Option<u32>,
    prev_records: HashMap<SubtreeKey, SubtreeFrameRecord>,
    curr_records: HashMap<SubtreeKey, SubtreeFrameRecord>,
    next_z_index: usize,
}

impl SubtreeDamageTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin_frame(&mut self) {
        self.curr_records.clear();
        self.next_z_index = 0;
    }

    pub fn record_subtree(
        &mut self,
        key: SubtreeKey,
        subtree: &RetainedSubtree,
        translation: [f32; 2],
        theme: &UiTheme,
    ) {
        let z_index = self.next_z_index;
        self.next_z_index += 1;
        let world_bounds = subtree
            .base_rect
            .translate(translation[0], translation[1]);
        let shadow_bounds = if subtree.content_damage_base.is_empty() {
            theme.shadow_bounds(world_bounds, subtree.elevated)
        } else {
            let mut u = Rect::ZERO;
            for r in &subtree.content_damage_base {
                let moved = r.translate(translation[0], translation[1]);
                u = u.union(theme.shadow_bounds(moved, subtree.elevated));
            }
            u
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
                .map(|r| {
                    r.translate(translation[0], translation[1])
                        .expand(theme.dirty_expand_pad)
                })
                .collect()
        };
        self.curr_records.insert(
            key,
            SubtreeFrameRecord {
                revision: subtree.revision,
                translation,
                base_rect: subtree.base_rect,
                shadow_bounds,
                content_damage,
                elevated: subtree.elevated,
                z_index,
            },
        );
    }

    pub fn finish_frame(
        &mut self,
        surface_key: SurfaceDamageKey,
        zen_opacity: f32,
        viewport: [f32; 2],
        force_full: bool,
    ) -> (bool, Vec<Rect>) {
        let zen_bits = zen_opacity.to_bits();
        let full_redraw = force_full
            || self.prev_surface_key != Some(surface_key)
            || self.prev_zen_opacity_bits != Some(zen_bits)
            || self.prev_records.is_empty();

        let mut dirty_rects = Vec::new();
        if full_redraw {
            dirty_rects.push(Rect::new(0.0, 0.0, viewport[0], viewport[1]));
        } else {
            for (key, prev) in &self.prev_records {
                if !self.curr_records.contains_key(key) && !prev.shadow_bounds.is_empty() {
                    dirty_rects.push(prev.shadow_bounds);
                }
            }
            for (key, curr) in &self.curr_records {
                match self.prev_records.get(key) {
                    None => {
                        if !curr.shadow_bounds.is_empty() {
                            dirty_rects.push(curr.shadow_bounds);
                        }
                    }
                    Some(prev) => {
                        let moved_or_reshaped = prev.base_rect != curr.base_rect
                            || (prev.translation[0] - curr.translation[0]).abs() > 0.01
                            || (prev.translation[1] - curr.translation[1]).abs() > 0.01
                            || prev.elevated != curr.elevated
                            || prev.z_index != curr.z_index;
                        if moved_or_reshaped {
                            if !prev.shadow_bounds.is_empty() {
                                dirty_rects.push(prev.shadow_bounds);
                            }
                            if !curr.shadow_bounds.is_empty() {
                                dirty_rects.push(curr.shadow_bounds);
                            }
                        } else if prev.revision != curr.revision {
                            dirty_rects.extend_from_slice(&curr.content_damage);
                        }
                    }
                }
            }
        }

        self.prev_surface_key = Some(surface_key);
        self.prev_zen_opacity_bits = Some(zen_bits);
        std::mem::swap(&mut self.prev_records, &mut self.curr_records);
        self.curr_records.clear();

        (full_redraw, dirty_rects)
    }
}
