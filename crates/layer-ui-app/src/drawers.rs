use accesskit::Role;
use ctk::a11y::labeled_node;
use ctk::{
    AnimTarget, EqualTabStrip, LocalHit, PointerEvent, PointerPhase, SheetColumn, Update,
    connected_radii, hash_key,
};
use ctk_scene::{CursorIcon, Radii, Rect, TransformId};
use layer_ui::{
    ColumnDrawerMeasurement, ContentDrawer, DockLayout, DrawerAnchor, DrawerPlacement, Edge, Panel,
    UiAction, UiSnapshot,
};
use layer_ui_kit::components::surface::{GlassState, sheet_surface_clipped};
use layer_ui_kit::{CAPY_METRICS, CapyMetrics, CapyTabBar, bounds_to_rect, metrics::drawer};
use crate::{
    a11y::{TOOL_DRAWER_NODE_ID, WORKSPACE_CONTAINER_NODE_ID},
    glass::GlassSurfaceId, hit::{ComponentKey, DrawerId}, host::{CapyCtx, HostState},
    panel_ctx::{PanelA11y, PanelContentContext, PanelRenderOutput},
    panels::{AppIntent, PanelDeps}, property_nodes::PropertyTarget,
    retained::{CHROME_DEP_CUSTOMIZATION, CHROME_DEP_LOCALIZATION, CapyPaintCtx, panel_deps_mask, rect_bits},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawerPart {
    Body { id: DrawerId, transform_id: TransformId },
    ColumnGrip { group: u32, panel: Panel, transform_id: TransformId },
}
impl DrawerPart {
    pub fn part_key(&self) -> u64 {
        match self {
            Self::Body { id, .. } => hash_key((1u8, *id)),
            Self::ColumnGrip { group, panel, .. } => hash_key((2u8, *group, *panel)),
        }
    }
}

pub(crate) fn all_drawers(snap: &UiSnapshot) -> impl Iterator<Item = &ContentDrawer> + Clone {
    snap.customization.drawer.iter().chain(snap.customization.column_drawers.iter())
}
pub(crate) fn find_drawer(snap: &UiSnapshot, id: DrawerId) -> Option<&ContentDrawer> {
    all_drawers(snap).find(|d| DrawerId::from_anchor(d.anchor) == id)
}
pub(crate) fn drawer_column_group(snap: &UiSnapshot, id: DrawerId) -> Option<u32> {
    match find_drawer(snap, id)?.anchor { DrawerAnchor::Column { group, .. } => Some(group), _ => None }
}
pub fn resolve_drawer_placement(
    drawer: &ContentDrawer, layout: &DockLayout, viewport: [f32; 2], metrics: &CapyMetrics,
) -> Option<DrawerPlacement> {
    let max_h = (viewport[1] - drawer::VIEWPORT_RESERVE_HEIGHT).max(drawer::MIN_MAX_HEIGHT);
    let heights: Vec<f32> = drawer.columns.iter().map(|col| {
        col.iter().map(|p| drawer.body_minimum_height(*p).max(metrics.drawer_min_body_height))
            .sum::<f32>().min(max_h)
    }).collect();
    drawer.placement(layout, viewport, &heights)
}
pub fn measure_column_drawers_action(snapshot: &UiSnapshot, viewport: [f32; 2]) -> UiAction {
    let layout = &snapshot.layout.workspace.layout;
    let measurements = snapshot.customization.column_drawers.iter().filter_map(|drawer| {
        let DrawerAnchor::Column { group, .. } = drawer.anchor else { return None };
        let b = resolve_drawer_placement(drawer, layout, viewport, &CAPY_METRICS)?.bounds;
        let ok = [b.x, b.y, b.width, b.height].into_iter().all(f32::is_finite);
        (ok && b.width > 0.0 && b.height > 0.0).then_some(ColumnDrawerMeasurement { group, bounds: b })
    }).collect();
    UiAction::MeasureColumnDrawers { measurements }
}
pub fn drawer_slide_offset(placement: &DrawerPlacement) -> [f32; 2] {
    let (w, h) = (placement.bounds.width, placement.bounds.height);
    match placement.direction {
        Edge::Bottom => [0.0, -h], Edge::Top => [0.0, h], Edge::Right => [-w, 0.0], Edge::Left => [w, 0.0],
    }
}

struct ResolvedDrawerFrame<'a> {
    snapshot: &'a UiSnapshot, drawer: &'a ContentDrawer, placement: DrawerPlacement,
    rect: Rect, conn_rect: Option<Rect>, radii: Radii,
    tx: TransformId, glass: GlassState, animating: bool,
}
fn resolve_drawer_frame<'a>(ctx: &'a CapyCtx<'_>, id: DrawerId) -> Option<ResolvedDrawerFrame<'a>> {
    let (f, s) = (ctx.frame(), ctx.state());
    let (snapshot, layout) = (f.snapshot?, f.effective_layout?);
    let drawer = find_drawer(snapshot, id)?;
    let placement = resolve_drawer_placement(drawer, layout, f.viewport, &f.theme.metrics)?;
    let rect = bounds_to_rect(placement.bounds);
    if rect.width < 1.0 || rect.height < 1.0 { return None; }
    let tx = s.allocator.id_for(PropertyTarget::Drawer(id));
    let animating = s.motion.has_active_target(AnimTarget::Transform(tx));
    let (mode, bd) = s.glass.surface_state(GlassSurfaceId::Drawer(id), animating);
    let r = f.theme.metrics.radius.surface;
    let (radii, conn_rect) = placement.connection().map_or((Radii::uniform(r), None), |c| {
        let cr = bounds_to_rect(c.bounds);
        (connected_radii(r, c.square_corners), (!cr.is_empty()).then_some(cr))
    });
    Some(ResolvedDrawerFrame {
        snapshot, drawer, placement, rect, conn_rect, radii, tx,
        glass: GlassState::new(mode, bd), animating,
    })
}

pub(crate) struct DrawerComponent { pub(crate) id: DrawerId, pub(crate) panel_output: PanelRenderOutput }
impl DrawerComponent {
    pub(crate) fn new(id: DrawerId) -> Self { Self { id, panel_output: PanelRenderOutput::default() } }
    pub(crate) fn visible(&self, ctx: &CapyCtx<'_>) -> bool { resolve_drawer_frame(ctx, self.id).is_some() }
    pub(crate) fn fingerprint(&self, ctx: &CapyCtx<'_>) -> u64 {
        let Some(df) = resolve_drawer_frame(ctx, self.id) else { return 0 };
        let (f, s) = (ctx.frame(), ctx.state());
        let (mut deps, mut revs) = (PanelDeps::NONE, 0xcbf2_9ce4_8422_2325_u64);
        for &panel in df.drawer.columns.iter().flatten() {
            deps = deps.union(s.panels.deps(panel));
            revs = revs.wrapping_mul(0x1000_0000_01b3) ^ s.panels.state_revision(panel);
        }
        let mask = CHROME_DEP_CUSTOMIZATION | CHROME_DEP_LOCALIZATION | panel_deps_mask(deps);
        s.generations.stamp_with(mask, (
            rect_bits(df.rect), df.conn_rect.map(rect_bits), df.radii.0.map(f32::to_bits), revs,
            std::mem::discriminant(&df.glass.mode), df.glass.include_in_backdrops,
            df.animating, f.zen_effect, f.scale.to_bits(), f.colors_fp,
        ))
    }
    pub(crate) fn build(&mut self, ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
        self.panel_output = PanelRenderOutput::default();
        let Some(df) = resolve_drawer_frame(ctx, self.id) else { return };
        let (f, s) = (ctx.frame(), ctx.state());
        let (theme, m, tx, loc) = (&f.theme, &f.theme.metrics, df.tx, &df.snapshot.settings.localization);
        let drawer_mount = s.parts.mount_for(ComponentKey::Drawer(self.id));
        let (body_hit, grip_hit) = {
            let mut drawers = s.parts.drawers.borrow_mut();
            let table = drawers.entry(self.id).or_default();
            table.clear();
            let mut reg = |p: DrawerPart| table.register_hit(drawer_mount, p.part_key(), p);
            let bh = reg(DrawerPart::Body { id: self.id, transform_id: tx });
            let gh = if let DrawerAnchor::Column { group, .. } = df.drawer.anchor {
                let panel = df.drawer.tabs.as_ref().map(|t| t.active)
                    .or_else(|| df.drawer.columns.first().and_then(|c| c.first()).copied())
                    .unwrap_or(Panel::Layers);
                Some(reg(DrawerPart::ColumnGrip { group, panel, transform_id: tx }))
            } else { None };
            (bh, gh)
        };
        out.set_root_transform(tx);
        out.with_transform(tx, |out| out.with_effect(f.zen_effect, |out| {
            let clip =
                sheet_surface_clipped(out, theme, df.rect, df.conn_rect, df.radii, df.glass, df.animating);
            out.hit_unconditional(df.rect, body_hit);
            out.stamp_owner(ComponentKey::Drawer(self.id));
            let drawer_a11y = PanelA11y::drawer(df.snapshot, df.drawer, df.rect);
            out.a11y(Some(WORKSPACE_CONTAINER_NODE_ID), drawer_a11y.parent, || {
                let author = match df.drawer.anchor {
                    DrawerAnchor::Column { group, .. } if drawer_a11y.parent != TOOL_DRAWER_NODE_ID =>
                        format!("column-drawer-{group}"),
                    _ => "tool-drawer".to_owned(),
                };
                labeled_node(Role::Group, author, "", Some(drawer_a11y.bounds))
            });
            if let Some(gh) = grip_hit {
                let grip = Rect::new(df.rect.x, df.rect.y, df.rect.width, m.tab_bar_height);
                out.hit_unconditional_cursor(grip, CursorIcon::Grab, gh);
                out.stamp_owner(ComponentKey::Workspace);
            }
            let mut body_y = df.rect.y + m.pad_drawer;
            out.with_clip_id(Some(clip), |out| {
                if let Some(tabs) = &df.drawer.tabs {
                    EqualTabStrip {
                        class: CapyTabBar::Equal,
                        rect: Rect::new(df.rect.x, df.rect.y, df.rect.width, m.tab_bar_height),
                        top_radii: Radii::new(df.radii.0[0], df.radii.0[1], 0.0, 0.0),
                        min_tab_w: Some(m.tab_icon_only_width), pad_x: Some(m.tab_padding_x),
                        count: tabs.panels.len(),
                        active_idx: tabs.panels.iter().position(|p| *p == tabs.active),
                    }.paint(out, theme, |i| tabs.panels[i].localized_label(loc));
                    body_y = df.rect.y + m.tab_bar_height + m.pad_drawer;
                }
                let col_h = (df.rect.max_y() - body_y - m.pad_drawer).max(0.0);
                for (col_idx, col_panels) in df.drawer.columns.iter().enumerate() {
                    let (col_x, col_w) = df.placement.columns.get(col_idx).map_or_else(
                        || (df.rect.x + m.pad_drawer, (df.rect.width - m.pad_drawer * 2.0).max(0.0)),
                        |c| (df.rect.x + c.x, c.width),
                    );
                    SheetColumn {
                        class: CapyTabBar::Equal, bounds: Rect::new(col_x, body_y, col_w, col_h),
                        pad: m.pad_drawer, title_gap: m.drawer_title_gap,
                        bottom_gap: m.spacing.sm, count: col_panels.len(),
                    }.paint(out, theme, |pi| col_panels[pi].localized_label(loc),
                        |pi, body, out: &mut CapyPaintCtx<'_>| {
                            let panel = col_panels[pi];
                            let panel_mount = s.parts.mount_for(ComponentKey::Panel(panel));
                            let mut panel_tables = s.parts.panels.borrow_mut();
                            let p_table = panel_tables.entry(panel).or_default();
                            p_table.clear();
                            out.with_interactive(!df.animating, |out| {
                                let mut pctx = PanelContentContext {
                                    paint: out.reborrow(), parts: p_table, panel_mount,
                                    container_mount: drawer_mount, panel, snapshot: df.snapshot,
                                    layout: None, group: None, theme, a11y: drawer_a11y,
                                    optimistic_sdr: f.panel_input.optimistic_sdr,
                                    panel_scroll_offset: 0.0, slider_overrides: Vec::new(),
                                    allocator: &s.allocator, inventory: None, visible_clip: body,
                                    requested_thumbnails: &mut self.panel_output.requested_thumbnails,
                                    navigator_overviews: &mut self.panel_output.navigator_overviews,
                                    show_scrollbars: f.show_scrollbars,
                                };
                                s.panels.paint_panel(panel, &mut pctx, body);
                                pctx.paint.stamp_owner(ComponentKey::Panel(panel));
                            });
                        },
                    );
                }
            });
        }));
    }
    pub(crate) fn handle_pointer(
        &mut self, state: &HostState, hit: Option<LocalHit>, event: &PointerEvent,
    ) -> Update<AppIntent> {
        let part = hit.and_then(|h| state.parts.resolve_drawer(h));
        if event.phase == PointerPhase::Down && matches!(part, Some(DrawerPart::Body { .. })) {
            Update::consumed()
        } else { Update::ignored() }
    }
}
