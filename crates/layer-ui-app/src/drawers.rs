use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use accesskit::{Node, Role};
use layer_ui::{
    ColumnDrawerMeasurement, ContentDrawer, DockLayout, DrawerAnchor, DrawerPlacement, Panel,
    UiAction, UiSnapshot,
};
use ctk_scene::{ClipNode, DrawCmd, GlassMode, Radii, Rect, ShapeKind, TextAlign};
use ctk::a11y::ak_rect;
use ctk::{EventResponse, PointerEvent, PointerPhase, StillBackdropRect, Variant};

use crate::a11y::{TOOL_DRAWER_NODE_ID, WORKSPACE_CONTAINER_NODE_ID};
use crate::hit::{ComponentKey, HitTarget};
use crate::host::CapyCtx;
use crate::panel_ctx::{PanelA11y, PanelContentContext, PanelRenderOutput};
use crate::panels::{AppMsg, PanelDeps};
use crate::property_nodes::PropertyTarget;
use crate::glass::{GlassOwnership, GlassSurfaceId};
use crate::retained::{SubtreeBuilder, rect_bits};
use crate::theme::{CAPY_TOKENS, CapyTokens, DRAWER_ANIM_DURATION_NS, InkVariant, bounds_to_rect, selected_if};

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

pub(crate) fn find_drawer(snapshot: &UiSnapshot, key: u32) -> Option<&ContentDrawer> {
    snapshot
        .customization
        .drawer
        .iter()
        .chain(snapshot.customization.column_drawers.iter())
        .find(|d| drawer_key(d.anchor) == key)
}

pub(crate) fn drawer_column_group(snapshot: &UiSnapshot, key: u32) -> Option<u32> {
    match find_drawer(snapshot, key)?.anchor {
        DrawerAnchor::Column { group, .. } => Some(group),
        _ => None,
    }
}

pub fn resolve_drawer_placement(
    drawer: &ContentDrawer,
    layout: &DockLayout,
    viewport: [f32; 2],
    theme: &CapyTokens,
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
            let DrawerAnchor::Column { group, .. } = drawer.anchor else { return None };
            let placement = resolve_drawer_placement(drawer, &snapshot.layout.workspace.layout, viewport, &CAPY_TOKENS)?;
            let b = placement.bounds;
            ([b.x, b.y, b.width, b.height].into_iter().all(f32::is_finite) && b.width > 0.0 && b.height > 0.0)
                .then_some(ColumnDrawerMeasurement { group, bounds: b })
        })
        .collect();
    UiAction::MeasureColumnDrawers { measurements }
}

#[derive(Clone, Debug, Default)]
pub struct DrawersController {
    anim_start: HashMap<u32, u64>,
}

impl DrawersController {
    pub fn new() -> Self { Self::default() }

    pub fn has_animating(&self) -> bool { !self.anim_start.is_empty() }

    pub fn sync_from_snapshot(&mut self, snapshot: &UiSnapshot, now_ns: u64, glass: &mut GlassOwnership) {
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
                progress.insert(key, CAPY_TOKENS.motion.ease_out.sample(elapsed as f32 / DRAWER_ANIM_DURATION_NS as f32));
            }
        }
        for key in finished {
            self.anim_start.remove(&key);
            glass.mark_settled(GlassSurfaceId::Drawer(key), next_chrome_rev());
        }
        progress
    }
}

struct ResolvedDrawerFrame<'a> {
    snapshot: &'a UiSnapshot,
    drawer: &'a ContentDrawer,
    placement: DrawerPlacement,
    rect: Rect,
    conn_rect: Option<Rect>,
    radii: Radii,
    glass_mode: GlassMode,
    include_in_backdrops: bool,
    animating: bool,
}

fn resolve_drawer_frame<'a>(ctx: &'a CapyCtx<'_>, key: u32) -> Option<ResolvedDrawerFrame<'a>> {
    let f = ctx.frame();
    let (snapshot, layout) = (f.snapshot?, f.effective_layout?);
    let drawer = find_drawer(snapshot, key)?;
    let theme = &f.tokens;
    let target_placement = resolve_drawer_placement(drawer, layout, f.viewport, theme)?;
    let progress = f.drawer_progress.get(&key).copied().unwrap_or(1.0).clamp(0.0, 1.0);
    let placement = if progress < 0.999 {
        let closed = target_placement.closed();
        target_placement.interpolate_from(&closed, progress)
    } else {
        target_placement
    };
    let rect = bounds_to_rect(placement.bounds);
    if rect.width < 1.0 || rect.height < 1.0 { return None; }
    let surface_id = GlassSurfaceId::Drawer(key);
    let animating = progress < 0.999;
    let glass = &ctx.state().glass;
    let glass_mode = if animating { GlassMode::MovingOwnsBlur } else { glass.mode_for(surface_id) };
    let include_in_backdrops = !animating && glass.include_in_canvas_backdrops(surface_id);
    let mut radii = [theme.radius.surface; 4];
    let mut conn_rect = None;
    if let Some(conn) = placement.connection() {
        for (i, sq) in conn.square_corners.into_iter().enumerate() {
            if sq { radii[i] = 0.0; }
        }
        let r = bounds_to_rect(conn.bounds);
        if !r.is_empty() { conn_rect = Some(r); }
    }
    Some(ResolvedDrawerFrame {
        snapshot, drawer, placement, rect, conn_rect, radii: Radii(radii),
        glass_mode, include_in_backdrops, animating,
    })
}

pub(crate) struct DrawerComponent {
    pub(crate) key: u32,
    pub(crate) panel_output: PanelRenderOutput,
}

impl DrawerComponent {
    pub(crate) fn new(key: u32) -> Self {
        Self { key, panel_output: PanelRenderOutput::default() }
    }

    pub(crate) fn visible(&self, ctx: &CapyCtx<'_>) -> bool {
        resolve_drawer_frame(ctx, self.key).is_some()
    }

    pub(crate) fn fingerprint(&self, ctx: &CapyCtx<'_>) -> u64 {
        let Some(df) = resolve_drawer_frame(ctx, self.key) else { return 0; };
        let (f, s) = (ctx.frame(), ctx.state());
        let mut h = std::collections::hash_map::DefaultHasher::new();
        rect_bits(df.rect).hash(&mut h);
        df.conn_rect.map(rect_bits).hash(&mut h);
        df.radii.0.map(f32::to_bits).hash(&mut h);
        df.drawer.columns.hash(&mut h);
        df.drawer.tabs.as_ref().map(|t| t.active).hash(&mut h);
        if let Some(tabs) = &df.drawer.tabs { tabs.panels.hash(&mut h); }
        let mut combined_deps = PanelDeps::NONE;
        for &panel in df.drawer.columns.iter().flatten() {
            combined_deps = combined_deps.union(s.panels.deps(panel));
            panel.hash(&mut h);
            s.panels.state_revision(panel).hash(&mut h);
        }
        s.generations.deps_fingerprint(combined_deps).hash(&mut h);
        std::mem::discriminant(&df.glass_mode).hash(&mut h);
        df.include_in_backdrops.hash(&mut h);
        df.animating.hash(&mut h);
        f.zen_effect.hash(&mut h);
        f.scale.to_bits().hash(&mut h);
        f.colors_fp.hash(&mut h);
        h.finish()
    }

    pub(crate) fn build(&mut self, ctx: &CapyCtx<'_>, out: &mut SubtreeBuilder) {
        self.panel_output = PanelRenderOutput::default();
        let Some(df) = resolve_drawer_frame(ctx, self.key) else { return; };
        let (f, s) = (ctx.frame(), ctx.state());
        let (colors, theme) = (&f.tokens.color, &f.tokens);
        let tx = s.allocator.id_for(PropertyTarget::Drawer(self.key));
        out.set_root_transform(tx);

        let mut outer_bounds = df.rect;
        if let Some(cr) = df.conn_rect {
            outer_bounds = outer_bounds.union(cr);
            out.list.push(DrawCmd::GlassPanel {
                rect: cr, radii: Radii::ZERO, tint: colors.surface.0,
                border_color: [0.0; 4], border_width: 0.0, mode: df.glass_mode,
                transform: tx, clip: None, effect: f.zen_effect,
            });
            if df.include_in_backdrops {
                out.still_backdrops.push(StillBackdropRect { rect: cr, radii: Radii::ZERO });
            }
        }

        out.push_glass_surface(df.rect, df.radii, ShapeKind::Squircle, colors.surface.0, colors.border.0, theme.border.standard, true, df.glass_mode, df.include_in_backdrops, theme, tx, f.zen_effect);
        let clip = out.clips.push(ClipNode { parent: None, rect: df.rect, radii: df.radii, transform: tx });
        out.hits.push(df.rect, true, None, HitTarget::DrawerBody { drawer_key: self.key, transform_id: tx });
        out.stamp_owner(ComponentKey::Drawer(self.key));
        let drawer_a11y = PanelA11y::drawer(df.snapshot, df.drawer, s.last_viewport, theme);
        out.push_a11y(Some(WORKSPACE_CONTAINER_NODE_ID), drawer_a11y.parent, || {
            let mut node = Node::new(Role::Group);
            node.set_author_id(match df.drawer.anchor {
                DrawerAnchor::Column { group, .. } if drawer_a11y.parent != TOOL_DRAWER_NODE_ID => format!("column-drawer-{group}"),
                _ => "tool-drawer".to_owned(),
            });
            node.set_bounds(ak_rect(drawer_a11y.bounds));
            node
        });

        let mut body_y = df.rect.y + theme.pad_drawer;
        if let DrawerAnchor::Column { group, .. } = df.drawer.anchor {
            let active_panel = df.drawer.tabs.as_ref().map(|t| t.active)
                .or_else(|| df.drawer.columns.first().and_then(|c| c.first()).copied())
                .unwrap_or(Panel::Layers);
            out.hits.push(Rect::new(df.rect.x, df.rect.y, df.rect.width, theme.tab_bar_height), true, None, HitTarget::GroupGrip { group, panel: active_panel, transform_id: tx });
            out.stamp_owner(ComponentKey::Workspace);
        }

        if let Some(tabs) = &df.drawer.tabs {
            let tab_h = theme.tab_bar_height;
            let top_radii = Radii::new(df.radii.0[0], df.radii.0[1], 0.0, 0.0);
            out.push_quad(Rect::new(df.rect.x, df.rect.y, df.rect.width, tab_h), top_radii, ShapeKind::Squircle, colors.surface_strip.0, [0.0; 4], 0.0, tx, Some(clip), f.zen_effect);
            let tab_w = (df.rect.width / tabs.panels.len().max(1) as f32).max(theme.tab_icon_only_width);
            let tab_ink = InkVariant::Tab.resolve(theme);
            for (idx, panel) in tabs.panels.iter().enumerate() {
                let tr = Rect::new(df.rect.x + idx as f32 * tab_w, df.rect.y, tab_w, tab_h);
                let active = *panel == tabs.active;
                if active {
                    out.push_quad(tr, top_radii, ShapeKind::Squircle, colors.surface.0, [0.0; 4], 0.0, tx, Some(clip), f.zen_effect);
                }
                let ink = tab_ink.resolve(selected_if(active));
                out.push_text(
                    panel.localized_label(&df.snapshot.settings.localization),
                    Rect::new(tr.x + theme.tab_padding_x, tr.y + (tab_h - theme.typography.header.line_height) * 0.5, (tr.width - theme.tab_padding_x * 2.0).max(8.0), theme.typography.header.line_height),
                    theme.typography.label.size, ink.color.0, ink.weight, TextAlign::Start, tx, Some(clip), f.zen_effect,
                );
            }
            body_y = df.rect.y + tab_h + theme.pad_drawer;
        }

        for (col_idx, col_panels) in df.drawer.columns.iter().enumerate() {
            let col_bounds = df.placement.columns.get(col_idx).copied()
                .map(|c| Rect::new(df.rect.x + c.x, body_y, c.width, (df.rect.max_y() - body_y - theme.pad_drawer).max(0.0)))
                .unwrap_or_else(|| Rect::new(df.rect.x + theme.pad_drawer, body_y, (df.rect.width - theme.pad_drawer * 2.0).max(0.0), (df.rect.max_y() - body_y - theme.pad_drawer).max(0.0)));
            let per_h = (col_bounds.height / col_panels.len().max(1) as f32).max(24.0);
            for (pi, panel) in col_panels.iter().enumerate() {
                let py = col_bounds.y + pi as f32 * per_h;
                out.push_text(
                    panel.localized_label(&df.snapshot.settings.localization),
                    Rect::new(col_bounds.x + theme.pad_drawer, py, (col_bounds.width - theme.pad_drawer * 2.0).max(8.0), theme.typography.header.line_height),
                    theme.typography.header.size, colors.text.0, theme.typography.title.weight, TextAlign::Start, tx, Some(clip), f.zen_effect,
                );
                let body = Rect::new(col_bounds.x, py + theme.drawer_title_gap, col_bounds.width, (per_h - theme.drawer_title_gap - theme.spacing.xs).max(0.0));
                if body.width >= 4.0 && body.height >= 4.0 {
                    let mut panel_ctx = PanelContentContext {
                        panel: *panel,
                        snapshot: df.snapshot,
                        colors,
                        theme,
                        tx,
                        clip,
                        effect: f.zen_effect,
                        interactive: !df.animating,
                        optimistic_sdr: f.panel_input.optimistic_sdr,
                        panel_scroll_offset: 0.0,
                        slider_overrides: Vec::new(),
                        allocator: &s.allocator,
                        out,
                        a11y: drawer_a11y,
                        scroll_bindings: &mut self.panel_output.scroll_bindings,
                        slider_bindings: &mut self.panel_output.slider_bindings,
                        requested_thumbnails: &mut self.panel_output.requested_thumbnails,
                        layer_row_transforms: &mut self.panel_output.layer_row_transforms,
                        navigator_overviews: &mut self.panel_output.navigator_overviews,
                        inline_rename_rect: &mut self.panel_output.inline_rename_rect,
                        inventory: None,
                        visible_clip: body,
                        active_scroll_y: 0.0,
                    };
                    s.panels.paint_panel(*panel, &mut panel_ctx, body);
                    out.stamp_owner(ComponentKey::Panel(*panel));
                }
            }
        }

        out.base_rect = outer_bounds;
        out.elevated = true;
    }

    pub(crate) fn handle_pointer(&mut self, hit: Option<&HitTarget>, event: &PointerEvent) -> EventResponse<AppMsg> {
        if event.phase == PointerPhase::Down && matches!(hit, Some(HitTarget::DrawerBody { .. })) {
            EventResponse::consumed()
        } else {
            EventResponse::ignored()
        }
    }
}
