use accesskit::Role;
use ctk::a11y::labeled_node;
use ctk::widget::tab_bar::TAB_FOOT_RADIUS;
use ctk::{
    AnimTarget, Curve, DockTabBar, DockTabItem, LocalHit, PointerEvent, PointerPhase,
    TabBarCatalog, Update, connected_radii, hash_key,
};
use ctk_scene::{CursorIcon, Radii, Rect, TransformId};
use layer_ui::{
    ColumnDrawerMeasurement, ContentDrawer, DockLayout, DrawerAnchor, DrawerConnection,
    DrawerPlacement, Edge, Panel, UiAction, UiSnapshot,
};
use layer_ui_kit::components::surface::{
    GlassState, TAB_GRIP_ICON, drawer_column_divider, drawer_surface_clipped, panel_grip,
    tab_grip_color,
};
use layer_ui_kit::{
    CAPY_METRICS, CapyMetrics, CapyTabBar, DRAWER_ANIM_DURATION_NS, bounds_to_rect,
    metrics::drawer,
};
use crate::{
    a11y::{TOOL_DRAWER_NODE_ID, WORKSPACE_CONTAINER_NODE_ID},
    glass::GlassSurfaceId,
    hit::{ComponentKey, DrawerId, PanelSlot},
    host::{CapyCtx, HostState},
    panel_ctx::{PanelA11y, PanelRenderOutput, paint_mounted_panel},
    panels::{AppIntent, PanelDeps},
    property_nodes::PropertyTarget,
    retained::{
        CHROME_DEP_CUSTOMIZATION, CHROME_DEP_LOCALIZATION, CapyPaintCtx, panel_deps_mask, rect_bits,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawerPart {
    Body { id: DrawerId, transform_id: TransformId, tab: Option<(u32, Panel, usize)> },
    ColumnGrip { group: u32, panel: Panel, transform_id: TransformId },
}
impl DrawerPart {
    pub fn part_key(&self) -> u64 {
        match self {
            Self::Body { id, tab: None, .. } => hash_key((1u8, *id)),
            Self::Body { id, tab: Some((group, panel, _)), .. } => hash_key((3u8, *id, *group, *panel)),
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
pub fn drawer_slide_progress(elapsed_ns: u64, reduced_motion: bool) -> f32 {
    if reduced_motion || elapsed_ns >= DRAWER_ANIM_DURATION_NS {
        return 1.0;
    }
    let raw = (elapsed_ns as f32 / DRAWER_ANIM_DURATION_NS as f32).clamp(0.0, 1.0);
    Curve::EASE_OUT_CUBIC.sample(raw)
}
pub fn drawer_interpolated_placement(
    from: &DrawerPlacement, to: &DrawerPlacement, elapsed_ns: u64, reduced_motion: bool,
) -> DrawerPlacement {
    to.interpolate_from(from, drawer_slide_progress(elapsed_ns, reduced_motion))
}
pub fn drawer_closing_placement(
    from: &DrawerPlacement, elapsed_ns: u64, reduced_motion: bool,
) -> DrawerPlacement {
    let closed = from.closed();
    closed.interpolate_from(from, drawer_slide_progress(elapsed_ns, reduced_motion))
}

struct ResolvedDrawerFrame<'a> {
    snapshot: &'a UiSnapshot, drawer: &'a ContentDrawer, placement: DrawerPlacement,
    rect: Rect, connection: Option<DrawerConnection>, radii: Radii,
    tx: TransformId, glass: GlassState, animating: bool,
}
fn resolve_drawer_frame<'a>(ctx: &'a CapyCtx<'_>, id: DrawerId) -> Option<ResolvedDrawerFrame<'a>> {
    let (f, s) = (ctx.frame(), ctx.state());
    let (snapshot, layout) = (f.snapshot?, f.effective_layout?);
    let drawer = find_drawer(snapshot, id)?;
    let placement = resolve_drawer_placement(drawer, layout, f.viewport, &f.theme.metrics)?
        .snapped(f.scale);
    let rect = bounds_to_rect(placement.bounds);
    if rect.width < 1.0 || rect.height < 1.0 { return None; }
    let tx = s.allocator.id_for(PropertyTarget::Drawer(id));
    let animating = s.motion.has_active_target(AnimTarget::Transform(tx));
    let (mode, bd) = s.glass.surface_state(GlassSurfaceId::Drawer(id), animating);
    let r = f.theme.metrics.radius.surface;
    let connection = placement.connection().filter(|c| !bounds_to_rect(c.bounds).is_empty());
    let radii = connection.map_or(Radii::uniform(r), |c| connected_radii(r, c.square_corners));
    Some(ResolvedDrawerFrame {
        snapshot, drawer, placement, rect, connection, radii, tx,
        glass: GlassState::new(mode, bd), animating,
    })
}

pub(crate) struct DrawerComponent {
    pub(crate) id: DrawerId,
    pub(crate) panel_output: PanelRenderOutput,
    last_placement: Option<DrawerPlacement>,
}
impl DrawerComponent {
    pub(crate) fn new(id: DrawerId) -> Self {
        Self { id, panel_output: PanelRenderOutput::default(), last_placement: None }
    }
    pub(crate) fn visible(&self, ctx: &CapyCtx<'_>) -> bool { resolve_drawer_frame(ctx, self.id).is_some() }
    pub(crate) fn fingerprint(&self, ctx: &CapyCtx<'_>) -> u64 {
        let Some(df) = resolve_drawer_frame(ctx, self.id) else { return 0 };
        let (f, s) = (ctx.frame(), ctx.state());
        let (mut deps, mut revs) = (PanelDeps::NONE, 0xcbf2_9ce4_8422_2325_u64);
        let slot = PanelSlot::Drawer(self.id);
        for &panel in df.drawer.columns.iter().flatten() {
            deps = deps.union(s.panels.deps(panel));
            revs = revs.wrapping_mul(0x1000_0000_01b3) ^ s.panels.state_revision_for(slot, panel);
        }
        let conn_key = df.connection.map(|c| {
            (rect_bits(bounds_to_rect(c.bounds)), c.radii.map(f32::to_bits), c.square_corners)
        });
        let active_tab = df.drawer.tabs.as_ref().map(|t| (t.active, t.panels.len()));
        let mask = CHROME_DEP_CUSTOMIZATION | CHROME_DEP_LOCALIZATION | panel_deps_mask(deps);
        s.generations.stamp_with(mask, (
            rect_bits(df.rect), conn_key, df.radii.0.map(f32::to_bits), revs, active_tab,
            std::mem::discriminant(&df.glass.mode), df.glass.include_in_backdrops,
            df.animating, f.zen_effect, f.scale.to_bits(), f.colors_fp,
        ))
    }
    pub(crate) fn build(&mut self, ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
        self.panel_output = PanelRenderOutput::default();
        let Some(df) = resolve_drawer_frame(ctx, self.id) else {
            self.last_placement = None;
            return;
        };
        self.last_placement = Some(df.placement.clone());
        let (f, s) = (ctx.frame(), ctx.state());
        let (theme, m, tx, loc) = (&f.theme, &f.theme.metrics, df.tx, &df.snapshot.settings.localization);
        let Some(drawer_mount) = out.mount_id(&ComponentKey::Drawer(self.id)) else { return };
        let column_group = match df.drawer.anchor {
            DrawerAnchor::Column { group, .. } => Some(group),
            _ => None,
        };
        let mut table = s.parts.take_drawer(drawer_mount);
        let body_hit = table.register_hit(
            drawer_mount,
            DrawerPart::Body { id: self.id, transform_id: tx, tab: None }.part_key(),
            DrawerPart::Body { id: self.id, transform_id: tx, tab: None },
        );
        let active_panel = df.drawer.tabs.as_ref().map(|t| t.active)
            .or_else(|| df.drawer.columns.first().and_then(|c| c.first()).copied())
            .unwrap_or(Panel::Layers);
        let grip_hit = column_group.map(|group| {
            let p = DrawerPart::ColumnGrip { group, panel: active_panel, transform_id: tx };
            table.register_hit(drawer_mount, p.part_key(), p)
        });
        let has_tab_bar = df.drawer.tabs.is_some();
        let tab_h = if has_tab_bar { m.tab_bar_height } else { 0.0 };
        out.set_root_transform(tx);
        out.with_transform(tx, |out| out.with_effect(f.zen_effect, |out| {
            let clip = drawer_surface_clipped(
                out, theme, df.rect, df.connection, df.radii, df.glass, df.animating, tab_h, tx,
            );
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
            out.with_clip_id(Some(clip), |out| {
                if let Some(tabs) = &df.drawer.tabs {
                    let tab_group = column_group.unwrap_or(0);
                    let tab_style = theme.tab_bar_style(CapyTabBar::Dock, out.tone, ctk::Interaction::NONE);
                    let icon_size = m.icon.sm;
                    let items: Vec<_> = tabs.panels.iter().enumerate().map(|(idx, &panel)| {
                        let pres = df.placement.tab_presentations.get(idx);
                        let (show_icon, show_name, label) = (
                            pres.is_none_or(|p| p.show_icon), pres.is_none_or(|p| p.show_name), panel.localized_label(loc),
                        );
                        let natural_w = if show_name {
                            let w = out.measure_text(label.as_ref(), tab_style.text, None).width;
                            DockTabBar::natural_item_width(w, show_icon, icon_size, &tab_style)
                                .clamp(m.tab_natural_min_width, m.tab_natural_max_width)
                        } else {
                            m.tab_icon_only_width
                        };
                        DockTabItem {
                            natural_w,
                            label,
                            icon: panel.icon(),
                            active: panel == tabs.active,
                            show_icon,
                            show_name,
                            hover_bottom: pres.map_or([0, 0], |p| p.hover_bottom),
                            preview_dx: 0.0,
                            dragged_x_w: None,
                        }
                    }).collect();
                    let tab_rect = Rect::new(df.rect.x, df.rect.y, df.rect.width, m.tab_bar_height);
                    let fallback_grip = grip_hit.unwrap_or(body_hit);
                    DockTabBar {
                        class: CapyTabBar::Dock,
                        rect: tab_rect,
                        radii: df.radii,
                        top_radius: m.radius.surface,
                        foot_radius: TAB_FOOT_RADIUS,
                        icon_size,
                        grip_slot_width: m.tab_grip_width,
                        grip_icon: TAB_GRIP_ICON,
                        grip_color: Some(tab_grip_color(theme)),
                        glass_mode: Some(df.glass.mode),
                        dragging: false,
                        items: &items,
                    }.paint(
                        out,
                        theme,
                        |idx| {
                            let part = DrawerPart::Body {
                                id: self.id,
                                transform_id: tx,
                                tab: Some((tab_group, tabs.panels[idx], idx)),
                            };
                            table.register_hit(drawer_mount, part.part_key(), part)
                        },
                        || fallback_grip,
                    );
                    out.stamp_hit_owners(|h| match table.resolve_hit(*h) {
                        Some(DrawerPart::ColumnGrip { .. }) => ComponentKey::Workspace,
                        _ => ComponentKey::Drawer(self.id),
                    });
                } else if let Some(gh) = grip_hit {
                    let grip = Rect::new(df.rect.x, df.rect.y, df.rect.width, m.tab_bar_height);
                    panel_grip(out, theme, grip, false);
                    out.hit_unconditional_cursor(grip, CursorIcon::Grab, gh);
                    out.stamp_owner(ComponentKey::Workspace);
                }

                let default_body_y = df.rect.y + tab_h;
                let default_col_h = (df.rect.max_y() - default_body_y).max(0.0);
                for (col_idx, col_panels) in df.drawer.columns.iter().enumerate() {
                    let col_rect = df.placement.columns.get(col_idx).map_or_else(
                        || Rect::new(df.rect.x, default_body_y, df.rect.width, default_col_h),
                        |c| {
                            let local_y = c.y.max(tab_h);
                            let local_h = (c.y + c.height - local_y).max(0.0);
                            Rect::new(df.rect.x + c.x, df.rect.y + local_y, c.width, local_h)
                        },
                    );
                    if col_idx > 0 {
                        drawer_column_divider(out, theme, col_rect.x, col_rect.y, col_rect.height);
                    }
                    let count = col_panels.len();
                    if count == 0 || col_rect.width < 1.0 || col_rect.height < 1.0 {
                        continue;
                    }
                    let gap = if count > 1 { m.spacing.sm } else { 0.0 };
                    let per_h = ((col_rect.height - gap * (count - 1) as f32) / count as f32).max(0.0);
                    for (pi, &panel) in col_panels.iter().enumerate() {
                        let body = Rect::new(
                            col_rect.x,
                            col_rect.y + pi as f32 * (per_h + gap),
                            col_rect.width,
                            per_h,
                        );
                        if body.width < 1.0 || body.height < 1.0 {
                            continue;
                        }
                        out.with_interactive(!df.animating, |out| {
                            paint_mounted_panel(
                                s, f, out, PanelSlot::Drawer(self.id), panel, body,
                                drawer_a11y, df.snapshot, None, &mut self.panel_output, None,
                            );
                        });
                    }
                }
            });
        }));
        s.parts.put_drawer(drawer_mount, table);
    }
    pub(crate) fn handle_pointer(
        &mut self, state: &HostState, hit: Option<LocalHit>, event: &PointerEvent,
    ) -> Update<AppIntent> {
        if event.phase != PointerPhase::Down {
            return Update::ignored();
        }
        match hit.and_then(|h| state.parts.drawer(h)) {
            Some(DrawerPart::Body { tab: Some((group, panel, _)), .. }) => {
                Update::intent(AppIntent::Ui(UiAction::SelectPanelTab { group, panel }))
            }
            Some(DrawerPart::Body { tab: None, .. }) => Update::consumed(),
            _ => Update::ignored(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ctk_scene::DrawCmd;
    use layer_ui::{
        Bounds, ContactPhase, CustomizationAction, DrawerPlacement, Edge, Localizer, Panel, Platform,
        PointerButton, PreparedWorkspace, UiAction, UiChange, UiLanguage, UiSession, UiSnapshot,
        WorkspaceCapture, WorkspacePreset, regions,
    };
    use layer_ui_kit::DRAWER_ANIM_DURATION_NS;

    use super::{drawer_closing_placement, drawer_interpolated_placement, DrawerPart};
    use crate::{TargetQuery, WorkspaceHost};

    #[derive(Default)]
    struct StubRenderer;

    impl layer_render::CanvasRenderer for StubRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(
            &mut self,
            _: &layer_core::AssetId,
            _: layer_render::HostImage<'_>,
        ) -> Result<(), Self::Error> {
            Ok(())
        }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
    }

    fn make_session() -> UiSession<StubRenderer> {
        let mut session = UiSession::blank_localized(
            StubRenderer,
            [1600, 1000],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        let layout = WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let capture = WorkspaceCapture::from_template(&layout).unwrap();
        let prepared = PreparedWorkspace::new(capture).unwrap();
        let _ = session.adopt_workspace(prepared).unwrap();
        let _ = session.finish_workspace_startup();
        session
    }

    fn snap(session: &mut UiSession<StubRenderer>, prev: Option<&UiSnapshot>, seq: u64) -> Arc<UiSnapshot> {
        let change = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
        let next = match prev {
            Some(p) => p.publish_session(session, change, seq),
            None => UiSnapshot::from_state(session.state(), change, 0).publish_session(session, change, seq),
        };
        Arc::new(next)
    }

    #[test]
    fn column_drawer_switches_tabs_via_dock_tab_bar_uses_concave_connector_and_omits_duplicate_titles() {
        let vp = [1600.0, 1000.0];
        let mut session = make_session();
        let mut host = WorkspaceHost::new();
        let init_snap = snap(&mut session, None, 1);
        host.update_snapshot(init_snap.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);
        let multi_group = host
            .resolved_layout()
            .unwrap()
            .groups
            .iter()
            .find(|g| g.tabs_visible && g.panels.len() >= 2)
            .cloned()
            .expect("multi-panel group");
        let first_panel = multi_group.panels[0];
        let second_panel = multi_group.panels[1];
        let before_cols = session.state().workspace.layout.collapsed.len();
        session
            .dispatch(UiAction::Customize {
                action: CustomizationAction::SetColumnCollapsed {
                    group: multi_group.id,
                    collapsed: true,
                },
            })
            .unwrap();
        let col_id = session.state().workspace.layout.collapsed[before_cols].root;
        session
            .dispatch(UiAction::Customize {
                action: CustomizationAction::SetColumnDrawers { column: col_id, drawers: true },
            })
            .unwrap();
        session
            .dispatch(UiAction::Customize {
                action: CustomizationAction::ToggleColumnDrawer {
                    group: multi_group.id,
                    panel: first_panel,
                },
            })
            .unwrap();

        let s0 = snap(&mut session, Some(&init_snap), 2);
        host.update_snapshot(s0.clone(), 10_000_000);
        let built = host.build_scene(vp, 1.0, Some(true), 400_000_000);

        let second_tab_rect = host
            .hits()
            .iter()
            .find_map(|(r, h)| match host.parts().drawer(*h) {
                Some(DrawerPart::Body { tab: Some((g, p, _)), .. })
                    if g == multi_group.id && p == second_panel =>
                {
                    Some(*r)
                }
                _ => None,
            })
            .expect("clickable column drawer tab hit");

        let click = host.pointer_event(
            ContactPhase::Down,
            PointerButton::Primary,
            [
                second_tab_rect.x + second_tab_rect.width * 0.5,
                second_tab_rect.y + second_tab_rect.height * 0.5,
            ],
            vp,
            410_000_000,
        );
        assert!(click.actions().iter().any(|a| matches!(
            a,
            UiAction::SelectPanelTab { group, panel }
                if *group == multi_group.id && *panel == second_panel
        )));

        assert!(host.target_rect(TargetQuery::DrawerGrip(first_panel)).is_some());
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(
            *c,
            DrawCmd::ShadowSdf { offset, blur_radius, color, cutout: Some(_), .. }
                if offset == [0.0, 2.0] && (blur_radius - 8.0).abs() < 0.01 && (color[3] - 0.16).abs() < 0.01
        )));
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(
            *c,
            DrawCmd::GlassPanel { radii, .. } if radii.has_negative()
        )));

        let drawer_rect = host.target_rect(TargetQuery::Drawer).expect("drawer body rect");
        let label = first_panel.localized_label(&s0.settings.localization);
        let body_title_hits = built
            .scene
            .display_list
            .commands
            .iter()
            .filter(|c| matches!(
                c,
                DrawCmd::TextRun(run)
                    if run.text.as_ref() == label.as_ref()
                        && run.rect.x >= drawer_rect.x
                        && run.rect.x <= drawer_rect.max_x()
                        && run.rect.y >= drawer_rect.y + 36.0
                        && run.rect.y <= drawer_rect.y + 72.0
            ))
            .count();
        assert_eq!(body_title_hits, 0, "column drawer must not duplicate tab title inside body");
    }

    #[test]
    fn drawer_slide_interpolation_runs_over_200ms_and_cuts_under_reduced_motion() {
        let open = DrawerPlacement {
            bounds: Bounds { x: 50.0, y: 60.0, width: 260.0, height: 320.0 },
            anchor: Bounds { x: 8.0, y: 100.0, width: 36.0, height: 36.0 },
            direction: Edge::Right,
            columns: vec![Bounds { x: 0.0, y: 36.0, width: 260.0, height: 284.0 }],
            tab_presentations: Vec::new(),
        };
        let closed = open.closed();
        let mid = drawer_interpolated_placement(&closed, &open, DRAWER_ANIM_DURATION_NS / 2, false);
        assert!(mid.bounds.width > closed.bounds.width && mid.bounds.width < open.bounds.width);
        let done = drawer_interpolated_placement(&closed, &open, DRAWER_ANIM_DURATION_NS, false);
        assert!((done.bounds.width - open.bounds.width).abs() < 0.05);

        let rm = drawer_interpolated_placement(&closed, &open, 0, true);
        assert!((rm.bounds.width - open.bounds.width).abs() < 0.05);

        let closing_mid = drawer_closing_placement(&open, DRAWER_ANIM_DURATION_NS / 2, false);
        assert!(closing_mid.bounds.width < open.bounds.width && closing_mid.bounds.width > closed.bounds.width);
        let closing_done = drawer_closing_placement(&open, DRAWER_ANIM_DURATION_NS, false);
        assert!((closing_done.bounds.width - closed.bounds.width).abs() < 0.05);
        let _ = Panel::Layers;
    }
}
