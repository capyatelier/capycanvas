use accesskit::Role;
use layer_ui::{
    ColumnDrawerMeasurement, ContentDrawer, DockLayout, DrawerAnchor, DrawerPlacement, Panel,
    UiAction, UiSnapshot,
};
use ctk_scene::{ClipNode, GlassMode, Radii, Rect, TransformId};
use ctk::a11y::labeled_node;
use ctk::{
    AnimTarget, EventResponse, PointerEvent, PointerPhase, SubtreePainter, connected_radii,
    emit_equal_tab_strip, emit_sheet_column,
};

use crate::a11y::{TOOL_DRAWER_NODE_ID, WORKSPACE_CONTAINER_NODE_ID};
use crate::hit::{ComponentKey, HitTarget};
use crate::host::CapyCtx;
use crate::panel_ctx::{PanelA11y, PanelContentContext, PanelRenderOutput};
use crate::panels::{AppMsg, PanelDeps};
use crate::property_nodes::PropertyTarget;
use crate::glass::GlassSurfaceId;
use crate::retained::{
    CHROME_DEP_CUSTOMIZATION, CHROME_DEP_LOCALIZATION, SubtreeBuilder, panel_deps_mask, rect_bits,
};
use crate::theme::{CAPY_TOKENS, CapyTokens, bounds_to_rect};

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
    const BUILTIN: [Panel; 19] = [
        Panel::Toolbar, Panel::Commands, Panel::Brushes, Panel::BrushSets, Panel::FilterTypes,
        Panel::SculptSets, Panel::Tools, Panel::ToolSettings, Panel::Color, Panel::Palettes,
        Panel::Sizes, Panel::Layers, Panel::Adjustments, Panel::Properties, Panel::Stats,
        Panel::Navigator, Panel::Proof, Panel::Histogram, Panel::Waveform,
    ];
    match panel {
        Panel::CustomToolbar(id) => 100 + id,
        _ => BUILTIN.iter().position(|&p| p == panel).map_or(0, |i| i as u32 + 1),
    }
}

pub(crate) fn all_drawers(snapshot: &UiSnapshot) -> impl Iterator<Item = &ContentDrawer> + Clone {
    snapshot.customization.drawer.iter().chain(snapshot.customization.column_drawers.iter())
}

pub(crate) fn find_drawer(snapshot: &UiSnapshot, key: u32) -> Option<&ContentDrawer> {
    all_drawers(snapshot).find(|d| drawer_key(d.anchor) == key)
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

struct ResolvedDrawerFrame<'a> {
    snapshot: &'a UiSnapshot,
    drawer: &'a ContentDrawer,
    placement: DrawerPlacement,
    target_rect: Rect,
    rect: Rect,
    conn_rect: Option<Rect>,
    radii: Radii,
    glass_mode: GlassMode,
    include_in_backdrops: bool,
    animating: bool,
}

pub fn drawer_slide_offset(placement: &DrawerPlacement) -> [f32; 2] {
    match placement.direction {
        layer_ui::Edge::Bottom => [0.0, -placement.bounds.height],
        layer_ui::Edge::Top => [0.0, placement.bounds.height],
        layer_ui::Edge::Right => [-placement.bounds.width, 0.0],
        layer_ui::Edge::Left => [placement.bounds.width, 0.0],
    }
}

fn resolve_drawer_frame<'a>(ctx: &'a CapyCtx<'_>, key: u32) -> Option<ResolvedDrawerFrame<'a>> {
    let f = ctx.frame();
    let (snapshot, layout) = (f.snapshot?, f.effective_layout?);
    let drawer = find_drawer(snapshot, key)?;
    let theme = &f.tokens;
    let placement = resolve_drawer_placement(drawer, layout, f.viewport, theme)?;
    let rect = bounds_to_rect(placement.bounds);
    if rect.width < 1.0 || rect.height < 1.0 { return None; }
    let tx = ctx.state().allocator.id_for(PropertyTarget::Drawer(key));
    let animating = ctx.state().motion.has_active_target(AnimTarget::Transform(tx));
    let (glass_mode, include_in_backdrops) = ctx.state().glass.surface_state(GlassSurfaceId::Drawer(key), animating);
    let (radii, conn_rect) = match placement.connection() {
        Some(conn) => {
            let r = bounds_to_rect(conn.bounds);
            (connected_radii(theme.radius.surface, conn.square_corners), (!r.is_empty()).then_some(r))
        }
        None => (Radii::uniform(theme.radius.surface), None),
    };
    Some(ResolvedDrawerFrame {
        snapshot, drawer, placement, target_rect: rect, rect, conn_rect, radii,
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
        let (mut combined_deps, mut panel_revs) = (PanelDeps::NONE, 0xcbf2_9ce4_8422_2325_u64);
        for &panel in df.drawer.columns.iter().flatten() {
            combined_deps = combined_deps.union(s.panels.deps(panel));
            panel_revs = panel_revs.wrapping_mul(0x1000_0000_01b3) ^ s.panels.state_revision(panel);
        }
        s.generations.stamp_with(
            CHROME_DEP_CUSTOMIZATION | CHROME_DEP_LOCALIZATION | panel_deps_mask(combined_deps),
            (
                rect_bits(df.rect), df.conn_rect.map(rect_bits), df.radii.0.map(f32::to_bits),
                panel_revs, std::mem::discriminant(&df.glass_mode), df.include_in_backdrops,
                df.animating, f.zen_effect, f.scale.to_bits(), f.colors_fp,
            ),
        )
    }

    pub(crate) fn build(&mut self, ctx: &CapyCtx<'_>, out: &mut SubtreeBuilder) {
        self.panel_output = PanelRenderOutput::default();
        let Some(df) = resolve_drawer_frame(ctx, self.key) else { return; };
        let (f, s) = (ctx.frame(), ctx.state());
        let (colors, theme) = (&f.tokens.color, &f.tokens);
        let tx = s.allocator.id_for(PropertyTarget::Drawer(self.key));
        out.set_root_transform(tx);

        let reveal_clip = df.animating.then(|| {
            let bounds = df.conn_rect.map_or(df.rect, |cr| df.rect.union(cr));
            out.clips.push(ClipNode { parent: None, rect: bounds, radii: Radii::ZERO, transform: TransformId::ROOT })
        });
        let clip = out.push_sheet_surface_clipped(df.rect, df.conn_rect, df.radii, df.glass_mode, df.include_in_backdrops, reveal_clip, theme, tx, f.zen_effect);
        out.hits.push(df.rect, true, None, HitTarget::DrawerBody { drawer_key: self.key, transform_id: tx });
        out.stamp_owner(ComponentKey::Drawer(self.key));
        let drawer_a11y = PanelA11y::drawer(df.snapshot, df.drawer, df.target_rect);
        out.push_a11y(Some(WORKSPACE_CONTAINER_NODE_ID), drawer_a11y.parent, || {
            let author = match df.drawer.anchor {
                DrawerAnchor::Column { group, .. } if drawer_a11y.parent != TOOL_DRAWER_NODE_ID => format!("column-drawer-{group}"),
                _ => "tool-drawer".to_owned(),
            };
            labeled_node(Role::Group, author, "", Some(drawer_a11y.bounds))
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
            let active_idx = tabs.panels.iter().position(|p| *p == tabs.active);
            emit_equal_tab_strip(
                Rect::new(df.rect.x, df.rect.y, df.rect.width, tab_h),
                top_radii, theme.tab_icon_only_width, theme.tab_padding_x,
                tabs.panels.len(), active_idx,
                |idx| tabs.panels[idx].localized_label(&df.snapshot.settings.localization),
                theme, tx, Some(clip), f.zen_effect, out,
            );
            body_y = df.rect.y + tab_h + theme.pad_drawer;
        }

        for (col_idx, col_panels) in df.drawer.columns.iter().enumerate() {
            let col_bounds = df.placement.columns.get(col_idx).copied()
                .map(|c| Rect::new(df.rect.x + c.x, body_y, c.width, (df.rect.max_y() - body_y - theme.pad_drawer).max(0.0)))
                .unwrap_or_else(|| Rect::new(df.rect.x + theme.pad_drawer, body_y, (df.rect.width - theme.pad_drawer * 2.0).max(0.0), (df.rect.max_y() - body_y - theme.pad_drawer).max(0.0)));
            emit_sheet_column(
                col_bounds, theme.pad_drawer, theme.drawer_title_gap, col_panels.len(),
                |pi| col_panels[pi].localized_label(&df.snapshot.settings.localization),
                theme, tx, Some(clip), f.zen_effect, out,
                |pi, body, out| {
                    let panel = col_panels[pi];
                    let mut panel_ctx = PanelContentContext {
                        painter: SubtreePainter {
                            tokens: &theme.ctk, colors, tx, clip, effect: f.zen_effect,
                            interactive: !df.animating, out,
                        },
                        panel,
                        snapshot: df.snapshot,
                        theme,
                        optimistic_sdr: f.panel_input.optimistic_sdr,
                        panel_scroll_offset: 0.0,
                        slider_overrides: Vec::new(),
                        allocator: &s.allocator,
                        a11y: drawer_a11y,
                        requested_thumbnails: &mut self.panel_output.requested_thumbnails,
                        navigator_overviews: &mut self.panel_output.navigator_overviews,
                        inventory: None,
                        visible_clip: body,
                        active_scroll_y: 0.0,
                    };
                    s.panels.paint_panel(panel, &mut panel_ctx, body);
                    out.stamp_owner(ComponentKey::Panel(panel));
                },
            );
        }
    }

    pub(crate) fn handle_pointer(&mut self, hit: Option<&HitTarget>, event: &PointerEvent) -> EventResponse<AppMsg> {
        if event.phase == PointerPhase::Down && matches!(hit, Some(HitTarget::DrawerBody { .. })) {
            EventResponse::consumed()
        } else {
            EventResponse::ignored()
        }
    }
}
