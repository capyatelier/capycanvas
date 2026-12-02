use std::collections::HashMap;

use layer_ui::{
    ColumnDrawerMeasurement, ContentDrawer, DockLayout, DrawerAnchor, DrawerDismissal,
    DrawerPlacement, Panel, UiAction, UiSnapshot,
};
use ctk_scene::{ClipNode, DrawCmd, EffectId, GlassMode, Radii, Rect, ShapeKind, TextAlign, TransformId};
use ctk::{GlassOwnership, GlassSurfaceId, ResolvedColors, StillBackdropRect};

use crate::hit::{ComponentKey, HitTarget};
use crate::panel_ctx::{PanelContentContext, PanelRenderInput};
use crate::panels::{PanelDeps, PanelRegistry};
use crate::property_nodes::{PropertyNodeAllocator, PropertyTarget};
use crate::retained::{
    RetainedSubtree, StateGenerations, SubtreeBuilder, SubtreeCache, SubtreeDamageTracker,
    SubtreeKey, SubtreeSpliceTarget, rect_bits,
};
use crate::theme::{DRAWER_ANIM_DURATION_NS, UI_THEME, UiTheme, bounds_to_rect};

pub fn drawer_key(anchor: DrawerAnchor) -> u32 {
    match anchor {
        DrawerAnchor::Header { id } => 0x1000_0000 | id,
        DrawerAnchor::Tile { panel, tile } => {
            0x2000_0000 | ((panel_discriminant(panel) & 0xff) << 16) | (tile & 0xffff)
        }
        DrawerAnchor::Column { column, group, .. } => {
            0x3000_0000 | ((column & 0xfff) << 12) | (group & 0xfff)
        }
        DrawerAnchor::Phone { .. } => 0x4000_0000,
    }
}

fn panel_discriminant(panel: Panel) -> u32 {
    match panel {
        Panel::Toolbar => 1,
        Panel::Commands => 2,
        Panel::Brushes => 3,
        Panel::BrushSets => 4,
        Panel::FilterTypes => 5,
        Panel::SculptSets => 6,
        Panel::Tools => 7,
        Panel::ToolSettings => 8,
        Panel::Color => 9,
        Panel::Palettes => 10,
        Panel::Sizes => 11,
        Panel::Layers => 12,
        Panel::Adjustments => 13,
        Panel::Properties => 14,
        Panel::Stats => 15,
        Panel::Navigator => 16,
        Panel::Proof => 17,
        Panel::Histogram => 18,
        Panel::Waveform => 19,
        Panel::CustomToolbar(id) => 100 + id,
    }
}

pub fn resolve_drawer_placement(
    drawer: &ContentDrawer,
    layout: &DockLayout,
    viewport: [f32; 2],
    theme: &UiTheme,
) -> Option<DrawerPlacement> {
    let max_h = (viewport[1] - 96.0).max(160.0);
    let heights: Vec<f32> = drawer
        .columns
        .iter()
        .map(|col| {
            col.iter()
                .map(|p| drawer.body_minimum_height(*p).max(theme.drawer_min_body_height))
                .sum::<f32>()
                .min(max_h)
        })
        .collect();
    drawer.placement(layout, viewport, &heights)
}

pub fn measure_column_drawers_action(snapshot: &UiSnapshot, viewport: [f32; 2]) -> UiAction {
    let measurements = snapshot
        .customization
        .column_drawers
        .iter()
        .filter_map(|drawer| {
            let DrawerAnchor::Column { group, .. } = drawer.anchor else {
                return None;
            };
            let placement = resolve_drawer_placement(
                drawer,
                &snapshot.layout.workspace.layout,
                viewport,
                &UI_THEME,
            )?;
            let b = placement.bounds;
            ([b.x, b.y, b.width, b.height]
                .into_iter()
                .all(f32::is_finite)
                && b.width > 0.0
                && b.height > 0.0)
                .then_some(ColumnDrawerMeasurement { group, bounds: b })
        })
        .collect();
    UiAction::MeasureColumnDrawers { measurements }
}

#[derive(Clone, Debug, PartialEq)]
struct DrawerCacheKey {
    rect_bits: [u32; 4],
    conn_bits: Option<[u32; 4]>,
    radii_bits: [u32; 4],
    columns: Vec<Vec<Panel>>,
    tabs_active: Option<Panel>,
    tabs_panels: Vec<Panel>,
    deps_fp: u64,
    panel_revs: Vec<(Panel, u64)>,
    glass_mode: GlassMode,
    include_in_backdrops: bool,
    animating: bool,
    zen_effect: EffectId,
    scale_bits: u32,
    colors: ResolvedColors,
}

#[derive(Clone, Debug, Default)]
pub struct DrawersController {
    caches: HashMap<u32, SubtreeCache<DrawerCacheKey>>,
    anim_start: HashMap<u32, u64>,
}

impl DrawersController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_animating(&self) -> bool {
        !self.anim_start.is_empty()
    }

    pub fn sync_from_snapshot(
        &mut self,
        snapshot: &UiSnapshot,
        now_ns: u64,
        glass: &mut GlassOwnership,
    ) {
        let active_keys: Vec<u32> = snapshot
            .customization
            .drawer
            .iter()
            .chain(snapshot.customization.column_drawers.iter())
            .map(|d| drawer_key(d.anchor))
            .collect();
        self.anim_start.retain(|k, _| active_keys.contains(k));
        for key in active_keys {
            if !self.anim_start.contains_key(&key) {
                self.anim_start.insert(key, now_ns);
                glass.mark_moving(GlassSurfaceId::Drawer(key));
            }
        }
    }

    pub fn step_animations(
        &mut self,
        now_ns: u64,
        glass: &mut GlassOwnership,
        mut next_chrome_rev: impl FnMut() -> u64,
    ) -> HashMap<u32, f32> {
        let mut progress = HashMap::new();
        let mut finished = Vec::new();
        for (&key, &start_ns) in &self.anim_start {
            let elapsed = now_ns.saturating_sub(start_ns);
            if elapsed >= DRAWER_ANIM_DURATION_NS {
                progress.insert(key, 1.0);
                finished.push(key);
            } else {
                let inv = 1.0 - (elapsed as f32 / DRAWER_ANIM_DURATION_NS as f32).clamp(0.0, 1.0);
                progress.insert(key, 1.0 - inv * inv * inv);
            }
        }
        for key in finished {
            self.anim_start.remove(&key);
            glass.mark_settled(GlassSurfaceId::Drawer(key), next_chrome_rev());
        }
        progress
    }

    #[allow(clippy::too_many_arguments)]
    pub fn assemble(
        &mut self,
        snapshot: &UiSnapshot,
        layout: &DockLayout,
        viewport: [f32; 2],
        scale: f32,
        colors: &ResolvedColors,
        theme: &UiTheme,
        glass: &GlassOwnership,
        generations: &StateGenerations,
        zen_effect: EffectId,
        drawer_progress: &HashMap<u32, f32>,
        panel_input: PanelRenderInput,
        panels: &mut PanelRegistry,
        allocator: &mut PropertyNodeAllocator,
        splice: &mut SubtreeSpliceTarget<'_>,
        damage: &mut SubtreeDamageTracker,
    ) {
        let all_drawers: Vec<&ContentDrawer> = snapshot
            .customization
            .drawer
            .iter()
            .chain(snapshot.customization.column_drawers.iter())
            .collect();
        let active_keys: Vec<u32> = all_drawers.iter().map(|d| drawer_key(d.anchor)).collect();
        self.caches.retain(|k, _| active_keys.contains(k));

        if all_drawers.iter().any(|d| d.dismissal == DrawerDismissal::OutsideContact) {
            splice.hits.push(
                Rect::new(0.0, 0.0, viewport[0], viewport[1]),
                true,
                None,
                ComponentKey::Workspace,
                HitTarget::DrawerBackdrop,
            );
        }

        for drawer in all_drawers {
            let Some(target_placement) = resolve_drawer_placement(drawer, layout, viewport, theme) else {
                continue;
            };
            let key = drawer_key(drawer.anchor);
            let progress = drawer_progress.get(&key).copied().unwrap_or(1.0).clamp(0.0, 1.0);
            let placement = if progress < 0.999 {
                let closed = target_placement.closed();
                target_placement.interpolate_from(&closed, progress)
            } else {
                target_placement
            };
            let rect = bounds_to_rect(placement.bounds);
            if rect.width < 1.0 || rect.height < 1.0 {
                continue;
            }

            let tx = allocator.id_for(PropertyTarget::Drawer(key));
            splice.property_nodes.drawers.insert(key, tx);
            if let DrawerAnchor::Column { group, .. } = drawer.anchor {
                splice.property_nodes.groups.insert(group, tx);
            }

            let surface_id = GlassSurfaceId::Drawer(key);
            let animating = progress < 0.999;
            let glass_mode = if animating { GlassMode::MovingOwnsBlur } else { glass.mode_for(surface_id) };
            let include_in_backdrops = !animating && glass.include_in_canvas_backdrops(surface_id);

            let mut radii = [theme.surface_radius; 4];
            let mut conn_rect = None;
            if let Some(conn) = placement.connection() {
                for (i, sq) in conn.square_corners.into_iter().enumerate() {
                    if sq {
                        radii[i] = 0.0;
                    }
                }
                let r = bounds_to_rect(conn.bounds);
                if !r.is_empty() {
                    conn_rect = Some(r);
                }
            }

            let mut combined_deps = PanelDeps::NONE;
            let mut panel_revs = Vec::new();
            for &panel in drawer.columns.iter().flatten() {
                combined_deps = combined_deps.union(panels.deps(panel));
                panel_revs.push((panel, panels.state_revision(panel)));
            }

            let cache_key = DrawerCacheKey {
                rect_bits: rect_bits(rect),
                conn_bits: conn_rect.map(rect_bits),
                radii_bits: radii.map(f32::to_bits),
                columns: drawer.columns.clone(),
                tabs_active: drawer.tabs.as_ref().map(|t| t.active),
                tabs_panels: drawer.tabs.as_ref().map_or_else(Vec::new, |t| t.panels.clone()),
                deps_fp: generations.deps_fingerprint(combined_deps),
                panel_revs,
                glass_mode,
                include_in_backdrops,
                animating,
                zen_effect,
                scale_bits: scale.to_bits(),
                colors: *colors,
            };

            let subtree = self.caches.entry(key).or_default().ensure_built(cache_key, false, |rev| {
                build_drawer_subtree(
                    drawer,
                    &placement,
                    key,
                    tx,
                    rect,
                    conn_rect,
                    Radii(radii),
                    glass_mode,
                    include_in_backdrops,
                    animating,
                    snapshot,
                    colors,
                    theme,
                    zen_effect,
                    panel_input,
                    panels,
                    viewport,
                    scale,
                    allocator,
                    rev,
                )
            });

            splice.splice_subtree(subtree, [0.0, 0.0], None, None);
            damage.record_subtree(SubtreeKey::Drawer(key), subtree, [0.0, 0.0], theme);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_drawer_subtree(
    drawer: &ContentDrawer,
    placement: &DrawerPlacement,
    key: u32,
    tx: TransformId,
    rect: Rect,
    conn_rect: Option<Rect>,
    radii: Radii,
    mode: GlassMode,
    include_in_backdrops: bool,
    animating: bool,
    snapshot: &UiSnapshot,
    colors: &ResolvedColors,
    theme: &UiTheme,
    zen_effect: EffectId,
    panel_input: PanelRenderInput,
    panels: &mut PanelRegistry,
    viewport: [f32; 2],
    scale: f32,
    allocator: &mut PropertyNodeAllocator,
    revision: u64,
) -> RetainedSubtree {
    let mut builder = SubtreeBuilder::new(viewport, scale);
    builder.push_root_transform(tx);

    let mut outer_bounds = rect;
    if let Some(cr) = conn_rect {
        outer_bounds = outer_bounds.union(cr);
        builder.list.push(DrawCmd::GlassPanel {
            rect: cr,
            radii: Radii::ZERO,
            tint: colors.panel_glass,
            border_color: [0.0; 4],
            border_width: 0.0,
            mode,
            transform: tx,
            clip: None,
            effect: zen_effect,
        });
        if include_in_backdrops {
            builder.still_backdrops.push(StillBackdropRect { rect: cr, radii: Radii::ZERO });
        }
    }

    builder.push_glass_surface(
        rect,
        radii,
        ShapeKind::Squircle,
        colors.panel_glass,
        colors.border,
        theme.border_standard,
        true,
        mode,
        include_in_backdrops,
        colors,
        theme,
        tx,
        zen_effect,
    );
    let clip = builder.clips.push(ClipNode { parent: None, rect, radii, transform: tx });
    builder.hits.push(rect, true, None, HitTarget::DrawerBody { drawer_key: key, transform_id: tx });

    let mut body_y = rect.y + theme.pad_drawer;
    if let DrawerAnchor::Column { group, .. } = drawer.anchor {
        let active_panel = drawer
            .tabs
            .as_ref()
            .map(|t| t.active)
            .or_else(|| drawer.columns.first().and_then(|c| c.first()).copied())
            .unwrap_or(Panel::Layers);
        builder.hits.push(
            Rect::new(rect.x, rect.y, rect.width, theme.tab_bar_height),
            true,
            None,
            HitTarget::GroupGrip { group, panel: active_panel, transform_id: tx },
        );
    }
    builder.stamp_hit_owners(|t| t.default_owner(None));

    if let Some(tabs) = &drawer.tabs {
        let tab_h = theme.tab_bar_height;
        let top_radii = Radii::new(radii.0[0], radii.0[1], 0.0, 0.0);
        builder.push_quad(Rect::new(rect.x, rect.y, rect.width, tab_h), top_radii, ShapeKind::Squircle, colors.strip_glass, [0.0; 4], 0.0, tx, Some(clip), zen_effect);
        let tab_w = (rect.width / tabs.panels.len().max(1) as f32).max(theme.tab_icon_only_width);
        for (idx, panel) in tabs.panels.iter().enumerate() {
            let tr = Rect::new(rect.x + idx as f32 * tab_w, rect.y, tab_w, tab_h);
            let active = *panel == tabs.active;
            if active {
                builder.push_quad(tr, top_radii, ShapeKind::Squircle, colors.panel_glass, [0.0; 4], 0.0, tx, Some(clip), zen_effect);
            }
            let title = panel.localized_label(&snapshot.settings.localization);
            builder.push_text(
                title,
                Rect::new(tr.x + theme.tab_padding_x, tr.y + (tab_h - theme.line_height_title) * 0.5, (tr.width - theme.tab_padding_x * 2.0).max(8.0), theme.line_height_title),
                theme.font_label,
                if active { colors.text } else { colors.secondary_text },
                if active { theme.weight_semibold } else { theme.weight_regular },
                TextAlign::Start,
                tx,
                Some(clip),
                zen_effect,
            );
        }
        body_y = rect.y + tab_h + theme.pad_drawer;
    }

    for (col_idx, col_panels) in drawer.columns.iter().enumerate() {
        let col_bounds = placement
            .columns
            .get(col_idx)
            .copied()
            .map(|c| Rect::new(rect.x + c.x, body_y, c.width, (rect.max_y() - body_y - theme.pad_drawer).max(0.0)))
            .unwrap_or_else(|| Rect::new(rect.x + theme.pad_drawer, body_y, (rect.width - theme.pad_drawer * 2.0).max(0.0), (rect.max_y() - body_y - theme.pad_drawer).max(0.0)));
        let per_h = (col_bounds.height / col_panels.len().max(1) as f32).max(24.0);
        for (pi, panel) in col_panels.iter().enumerate() {
            let py = col_bounds.y + pi as f32 * per_h;
            builder.push_text(
                panel.localized_label(&snapshot.settings.localization),
                Rect::new(col_bounds.x + theme.pad_drawer, py, (col_bounds.width - theme.pad_drawer * 2.0).max(8.0), theme.line_height_title),
                theme.font_header,
                colors.text,
                theme.weight_semibold,
                TextAlign::Start,
                tx,
                Some(clip),
                zen_effect,
            );
            let body = Rect::new(col_bounds.x, py + theme.drawer_title_gap, col_bounds.width, (per_h - theme.drawer_title_gap - theme.gap_xs).max(0.0));
            if body.width >= 4.0 && body.height >= 4.0 {
                let mut panel_ctx = PanelContentContext {
                    panel: *panel,
                    snapshot,
                    colors,
                    theme,
                    tx,
                    clip,
                    effect: zen_effect,
                    translation: [0.0, 0.0],
                    interactive: !animating,
                    optimistic_sdr: panel_input.optimistic_sdr,
                    panel_scroll_offset: 0.0,
                    slider_overrides: Vec::new(),
                    allocator,
                    subtree_transforms: &mut builder.transforms,
                    clips: &mut builder.clips,
                    scrolls: &mut builder.scrolls,
                    list: &mut builder.list,
                    hits: &mut builder.hits,
                    scroll_bindings: &mut builder.extra.panel_output.scroll_bindings,
                    slider_bindings: &mut builder.extra.panel_output.slider_bindings,
                    requested_thumbnails: &mut builder.extra.panel_output.requested_thumbnails,
                    layer_row_transforms: &mut builder.extra.panel_output.layer_row_transforms,
                    navigator_overviews: &mut builder.extra.panel_output.navigator_overviews,
                    inline_rename_rect: &mut builder.extra.panel_output.inline_rename_rect,
                    inventory: None,
                    visible_clip: body,
                    active_scroll_y: 0.0,
                };
                panels.paint_panel(*panel, &mut panel_ctx, body);
                builder.stamp_hit_owners(|t| t.default_owner(Some(*panel)));
            }
        }
    }

    builder.finish(revision, Some(tx), outer_bounds, true, |t| t.default_owner(None))
}
