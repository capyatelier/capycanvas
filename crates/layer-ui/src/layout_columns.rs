//! Collapsing is a projection of the existing recursive dock tree. Its nodes,
//! tab selection and internal split ratios survive; no floating panels or
//! duplicate panel registrations are created.
use super::*;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CollapsedColumn {
    pub root: u32,
    pub expanded_width: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColumnIcon {
    pub panel: Panel,
    pub bounds: Bounds,
    pub corner_radii: [f32; 4],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CollapsedGroup {
    pub group: u32,
    pub active: Panel,
    pub bounds: Bounds,
    /// Visible one-pixel line, in workspace coordinates, including its inset.
    pub divider: Bounds,
    pub icons: Vec<ColumnIcon>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CollapsedColumnPlacement {
    pub id: u32,
    /// The owner of Drawers and Auto-hide; a singleton owns itself.
    pub stack: u32,
    pub bounds: Bounds,
    pub grip: Bounds,
    pub corner_radii: [f32; 4],
    pub empty: Bounds,
    /// Clip/scroll the groups in this area, leaving the grip fixed.
    pub content: Bounds,
    pub scroll_offset: f32,
    pub scroll_max: f32,
    pub groups: Vec<CollapsedGroup>,
    pub open: Option<OpenColumn>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum EdgeOwner {
    Column(u32),
    Member(u32),
    Stack(u32),
}
impl EdgeOwner {
    pub fn root(self) -> u32 {
        match self {
            Self::Column(id) | Self::Member(id) | Self::Stack(id) => id,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct OwnerResize {
    pub owner: EdgeOwner,
    sign: f32,
    closed_edge: f32,
    outer: f32,
    pub(super) min_width: f32,
    pub(super) max_width: f32,
    pub(super) close_at: f32,
    pub hold: f32,
    pub caught: bool,
    pub moved: bool,
    pub reopen_width: f32,
    pub cross: f32,
}
impl OwnerResize {
    pub(super) fn moving_edge(self) -> Edge { if self.sign > 0. { Edge::Right } else { Edge::Left } }
    pub(super) fn width(self, x: f32) -> f32 {
        (x - self.outer) * self.sign - WORKSPACE_SPACING * 0.5
    }
    pub fn closes(self, x: f32) -> bool {
        if self.caught { self.width(x) <= self.close_at } else { (x - self.closed_edge) * self.sign < TILE_SIZE }
    }
    pub fn narrows(self) -> bool {
        self.close_at.is_finite() || self.reopen_width - self.min_width >= 0.5
    }
    pub fn catches(self, x: f32) -> bool {
        self.width(x) >= self.hold
    }
    pub fn opened_from(self, source: Self) -> Self {
        Self { caught: source.caught, closed_edge: source.closed_edge, cross: source.cross, hold: source.hold, reopen_width: source.reopen_width, ..self }
    }
}

impl CollapsedColumnPlacement {
    pub fn interpolate_from(&mut self, from: Bounds, progress: f32, edge: Edge) {
        let target = self.bounds;
        self.bounds = target.interpolate_from(from, progress);
        let x = if edge == Edge::Right { self.bounds.x + self.bounds.width - target.width } else { self.bounds.x };
        let dx = x - target.x;
        let dy = self.bounds.y - target.y;
        let dh = self.bounds.height - target.height;
        let translate = |b: &mut Bounds| { b.x += dx; b.y += dy; };
        translate(&mut self.grip);
        self.grip.y += dh;
        translate(&mut self.content);
        self.content.height = (self.content.height + dh).max(0.);
        translate(&mut self.empty);
        self.empty.height = (self.empty.height + dh).max(0.);
        for group in &mut self.groups {
            translate(&mut group.bounds);
            translate(&mut group.divider);
            for icon in &mut group.icons { translate(&mut icon.bounds); }
        }
        self.scroll_max = (self.scroll_max - dh).max(0.);
        self.scroll(self.scroll_offset);
    }

    pub(crate) fn prepend_group_drop_hint(&self, point: [f32; 2]) -> Option<DropHint> {
        let first = self.groups.first()?;
        if first.bounds.y < self.content.y || self.content.height <= 0. {
            return None;
        }
        let target = Bounds {
            y: self.bounds.y - WORKSPACE_SPACING,
            height: WORKSPACE_SPACING,
            ..self.bounds
        };
        target.contains(point[0], point[1]).then(|| DropHint {
            target: DockTarget::Split {
                group: first.group,
                edge: Edge::Top,
            },
            bounds: Bounds {
                height: 3.0_f32.min(self.content.height),
                ..self.content
            },
        })
    }

    /// The final tile boundary has the same 12px reach as an internal divider.
    /// Compact members have only the 6px footer margin below their last tile:
    /// use that margin and the tile's lower edge, without taking the grip.
    pub(crate) fn append_group_drop_hint(&self, point: [f32; 2]) -> Option<DropHint> {
        let last = self.groups.last()?;
        let bottom = last.bounds.y + last.bounds.height;
        if bottom <= self.content.y || bottom > self.content.y + self.content.height {
            return None;
        }
        let available = Bounds {
            height: (self.grip.y - self.content.y).max(0.),
            ..self.content
        };
        let target = Bounds {
            y: bottom - TILE_SIZE / 6.,
            height: TILE_SIZE / 3.,
            ..self.content
        }
        .intersection(available)?;
        if !target.contains(point[0], point[1]) || self.grip.contains(point[0], point[1]) {
            return None;
        }
        Some(DropHint {
            target: DockTarget::Split {
                group: last.group,
                edge: Edge::Bottom,
            },
            bounds: Bounds {
                y: bottom - 1.5,
                height: 3.,
                ..self.content
            }
            .intersection(available)?,
        })
    }

    fn divider_bounds(bounds: Bounds, leading: bool) -> Bounds {
        let center = bounds.y
            - if leading {
                0.
            } else {
                TOOLBAR_DIVIDER_SIZE * 0.5 + 2.
            };
        Bounds {
            x: bounds.x + 4.,
            y: center - 0.5,
            width: (bounds.width - 8.).max(0.),
            height: if leading { 0. } else { 1. },
        }
    }
    fn divider_y(&self, group: &CollapsedGroup) -> f32 {
        Self::divider_bounds(
            group.bounds,
            self.groups.first().is_some_and(|g| g.group == group.group),
        )
        .y + 0.5
    }
    fn divider_drop_hint(&self, group: &CollapsedGroup) -> DropHint {
        let center = self.divider_y(group);
        // At the clip edge use a thinner preview instead of shifting its center
        // away from the visible separator.
        let half = 1.5_f32.min(self.content.height * 0.5);
        let visible = (center - self.content.y).min(self.content.y + self.content.height - center);
        let half = if visible > 0. {
            half.min(visible)
        } else {
            half
        };
        let center = center.clamp(
            self.content.y + half,
            self.content.y + self.content.height - half,
        );
        DropHint {
            target: DockTarget::Split {
                group: group.group,
                edge: Edge::Top,
            },
            bounds: Bounds {
                x: self.content.x,
                y: center - half,
                width: self.content.width,
                height: half * 2.,
            },
        }
    }
    pub fn expand_action(&self) -> crate::UiAction {
        crate::UiAction::Customize {
            action: crate::CustomizationAction::SetColumnCollapsed {
                group: self.id,
                collapsed: false,
            },
        }
    }
    pub(super) fn scroll(&mut self, offset: f32) {
        let bottom = self
            .groups
            .last()
            .map_or(self.content.y, |g| g.bounds.y + g.bounds.height);
        let next = offset.clamp(0., self.scroll_max);
        let offset = next - self.scroll_offset;
        self.scroll_offset = next;
        for g in &mut self.groups {
            g.bounds.y -= offset;
            g.divider.y -= offset;
            for i in &mut g.icons {
                i.bounds.y -= offset;
            }
        }
        self.empty.y = (bottom - offset + WORKSPACE_SPACING).min(self.grip.y);
        self.empty.height = (self.grip.y - self.empty.y).max(0.);
    }
    /// Vertical strips insert tabs vertically; divider neighborhoods create groups.
    /// The grip and clipped overflow are never accidental targets.
    pub fn drop_hint(&self, point: [f32; 2]) -> Option<DropHint> {
        if let Some(hint) = self.prepend_group_drop_hint(point) {
            return Some(hint);
        }
        let [x, y] = point;
        if !self.bounds.contains(x, y)
            || self.grip.contains(x, y)
            || (!self.content.contains(x, y) && !self.empty.contains(x, y))
        {
            return None;
        }
        // The total target is one third of a tile (12px), centered on the
        // separator. Adjacent tile bodies retain their tab insertion targets.
        // Check all separators first so the preceding group cannot steal a hit.
        for group in self.groups.iter().skip(1) {
            let divider_y = self.divider_y(group);
            if self.content.contains(x, divider_y) && (y - divider_y).abs() <= TILE_SIZE / 6. {
                return Some(self.divider_drop_hint(group));
            }
        }
        for group in &self.groups {
            if group
                .bounds
                .intersection(self.content)
                .is_some_and(|b| b.contains(x, y))
            {
                let index = group
                    .icons
                    .iter()
                    .position(|i| y < i.bounds.y + i.bounds.height * 0.5)
                    .unwrap_or(group.icons.len());
                let at = group
                    .icons
                    .get(index)
                    .map_or(group.bounds.y + group.bounds.height, |i| i.bounds.y);
                return Some(DropHint {
                    target: DockTarget::Tab {
                        group: group.group,
                        index: Some(index),
                    },
                    bounds: Bounds {
                        x: group.bounds.x,
                        y: (at - 1.5).clamp(
                            self.content.y,
                            (self.content.y + self.content.height - 3.).max(self.content.y),
                        ),
                        width: group.bounds.width,
                        height: 3.0_f32.min(self.content.height),
                    },
                });
            }
            if y < group.bounds.y {
                return Some(self.divider_drop_hint(group));
            }
        }
        let last = self.groups.last()?;
        Some(DropHint {
            target: DockTarget::Split {
                group: last.group,
                edge: Edge::Bottom,
            },
            bounds: self.empty.slice(Axis::Vertical, 0., 3.0_f32.min(self.empty.height)),
        })
    }
    pub(super) fn translate(&mut self, delta: [f32; 2]) {
        let shift = |b: &mut Bounds| {
            b.x += delta[0];
            b.y += delta[1];
        };
        shift(&mut self.bounds);
        shift(&mut self.grip);
        shift(&mut self.empty);
        shift(&mut self.content);
        if let Some(p) = &mut self.open {
            shift(&mut p.bounds);
            for (_, connection) in &mut p.connections { shift(&mut connection.bounds); }
        }
        for group in &mut self.groups {
            shift(&mut group.bounds);
            shift(&mut group.divider);
            for icon in &mut group.icons {
                shift(&mut icon.bounds);
            }
        }
    }
}

impl DockLayout {
    /// Extend side-column prepend targets through the title/menu bar. Use the
    /// first visible group below the pointer, or the first collapsed member.
    pub(crate) fn menubar_drop_hint(&self, resolved: &ResolvedLayout, point: [f32; 2]) -> Option<DropHint> {
        let header_height = if self.header_presentation.height > 0. {
            self.header_presentation.height
        } else {
            crate::HEADER_HEIGHT
        };
        if point[1] >= header_height {
            return None;
        }
        let [x, _] = point;
        if let Some(c) = resolved.collapsed.iter().find(|c| {
            x >= c.bounds.x && x < c.bounds.x + c.bounds.width
                && self.column_stack(c.id).members.first() == Some(&c.id)
        }) {
            return Some(DropHint {
                target: DockTarget::StackColumn { column: c.id, before: true },
                bounds: edge_line(c.bounds, Edge::Top),
            });
        }
        let group = resolved.groups.iter().filter(|g| {
            !g.floating && x >= g.bounds.x && x < g.bounds.x + g.bounds.width
                && matches!(self.group_edge(g.id), Some(Edge::Left | Edge::Right))
        }).min_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y))?;
        Some(DropHint {
            target: DockTarget::Split { group: group.id, edge: Edge::Top },
            bounds: edge_line(group.bounds, Edge::Top),
        })
    }

    /// Top-level columns are reached through side-by-side splits only. Once
    /// groups are stacked vertically, their inner columns cannot collapse.
    pub(crate) fn is_top_level_column(&self, column: u32) -> bool {
        fn contains(node: &DockNode, column: u32) -> bool {
            match node {
                DockNode::Split { axis: Axis::Horizontal, first, second, .. } => {
                    contains(first, column) || contains(second, column)
                }
                _ => node.id() == column,
            }
        }
        self.bands.iter().any(|b| {
            b.alignment.is_none()
                && matches!(b.edge, Edge::Left | Edge::Right) && contains(&b.root, column)
        })
    }

    pub(crate) fn collapsible_column_for_group(&self, group: u32) -> Option<u32> {
        self.column_for_group(group).filter(|c| self.is_top_level_column(*c))
    }

    pub fn is_collapsed(&self, root: u32) -> bool {
        self.collapsed.iter().any(|c| c.root == root)
    }

    /// A vertical insertion replaces a column's root even while it is expanded.
    /// Its remembered preferences and any stack membership follow the new root.
    pub(super) fn replace_column_root(&mut self, from: u32, to: u32) {
        if let Some(column) = self.collapsed.iter_mut().find(|c| c.root == from) {
            column.root = to;
        }
        for stack in &mut self.column_stacks {
            if stack.column == from { stack.column = to; }
            for member in &mut stack.members {
                if *member == from { *member = to; }
            }
            if stack.open_column == Some(from) { stack.open_column = Some(to); }
        }
    }

    /// The closest horizontal split establishes a separate column; vertical
    /// splits stack groups within it. Standalone toolbars retain ribbon behavior.
    pub fn column_for_group(&self, group: u32) -> Option<u32> {
        fn find(node: &DockNode, group: u32, column: u32) -> Option<u32> {
            if node.id() == group {
                return Some(column);
            }
            let DockNode::Split {
                axis,
                first,
                second,
                ..
            } = node
            else {
                return None;
            };
            [first, second].into_iter().find_map(|child| {
                find(
                    child,
                    group,
                    if *axis == Axis::Horizontal {
                        child.id()
                    } else {
                        column
                    },
                )
            })
        }
        self.group_panels(group).ok()?;
        let band = self.bands.iter().find(|b| b.root.find(group).is_some())?;
        if band.alignment.is_some() || !matches!(band.edge, Edge::Left | Edge::Right) {
            return None;
        }
        let root = find(&band.root, group, band.root.id())?;
        if matches!(band.root.find(root)?, DockNode::Tabs { panels, active, .. }
            if panels.len() == 1 && active.kind() == PanelKind::Tiles)
        {
            return None;
        }
        Some(root)
    }

    pub fn collapsed_column_for_group(&self, group: u32) -> Option<u32> {
        self.collapsed.iter().find_map(|c| {
            self.is_top_level_column(c.root).then(|| self.column_stack(c.root))?
                .members.into_iter().find(|m| self.column_contains(*m, group))
        })
    }

    /// A column moves intact through the same dock tree. Inserting it among
    /// panel groups expands its contents; collapsed stacks stay at the top level.
    pub(super) fn move_column(
        &mut self,
        viewport: [f32; 2],
        column: u32,
        target: DockTarget,
    ) -> Result<(), String> {
        if let DockTarget::StackColumn { column: target, before } = target {
            return self.stack_column(viewport, column, target, before);
        }
        if !self.is_collapsed(column) {
            return Err("Only collapsed columns move as a unit".into());
        }
        let settings = self.column_stack(column);
        if !settings.members.contains(&column) {
            return Err("Move individual stack members".into());
        }
        let moving = self.node(column).ok_or("Unknown column")?.clone();
        let before = self.resolved(viewport);
        match target {
            DockTarget::Edge {
                edge: Edge::Left | Edge::Right,
                ..
            } => {}
            DockTarget::BesideBand { band }
                if self
                    .bands
                    .iter()
                    .any(|b| b.id == band && matches!(b.edge, Edge::Left | Edge::Right)) =>
            {
                if self
                    .bands
                    .iter()
                    .any(|b| b.id == band && b.root.id() == column)
                {
                    return Ok(());
                }
            }
            DockTarget::Split {
                group,
                ..
            } if self.bands.iter().any(|b| {
                // Column targets can be split subtrees containing a whole
                // stack, so membership cannot use the tab-only group lookup.
                matches!(b.edge, Edge::Left | Edge::Right) && b.root.find(group).is_some()
            }) =>
            {
                if moving.find(group).is_some() {
                    return Ok(());
                }
            }
            _ => return Err("Columns dock at side edges or inside side columns".into()),
        }
        let panels: Vec<_> = self
            .panels
            .iter()
            .filter_map(|p| moving.group_for(p.id).map(|_| p.id))
            .collect();
        let collapsed = self.collapsed.iter().find(|c| c.root == column).unwrap().clone();
        let preference = ColumnStack {
            drawers: settings.drawers,
            auto_hide: settings.auto_hide,
            open_column: settings.open_column.filter(|_| settings.column == column),
            ..ColumnStack::single(column)
        };
        let mut next = self.clone();
        next.detach(&panels);
        next.reclaim_removed_columns(self, &before);
        // Removing one member can replace a two-member stack's root. A drop
        // beside that stack follows its surviving member, not the retired ID.
        let target = match target {
            DockTarget::Split { group, edge } => {
                let anchor = self.column_stacks.iter().find(|s| s.column == group)
                    .and_then(|s| s.members.iter().find(|m| moving.find(**m).is_none()));
                DockTarget::Split { group: anchor.map_or(group, |m| next.column_stack(*m).column), edge }
            }
            target => target,
        };
        let nested = matches!(target, DockTarget::Split { edge: Edge::Top | Edge::Bottom, .. });
        match target {
            DockTarget::Edge { .. } | DockTarget::BesideBand { .. } => {
                let (edge, index) = match target {
                    DockTarget::Edge { edge, outer } => {
                        (edge, if outer { 0 } else { next.bands.len() })
                    }
                    DockTarget::BesideBand { band } => {
                        let index = next
                            .bands
                            .iter()
                            .position(|b| b.id == band)
                            .ok_or("The target column no longer exists")?;
                        (next.bands[index].edge, index + 1)
                    }
                    _ => unreachable!(),
                };
                let id = next.allocate()?;
                next.bands.insert(
                    index,
                    DockBand {
                        alignment: None,
                        id,
                        edge,
                        extent: TILE_SIZE + WORKSPACE_SPACING,
                        root: moving,
                    },
                );
            }
            DockTarget::Split { group, edge: edge @ (Edge::Top | Edge::Bottom) } => {
                let id = next.allocate()?;
                let node = next.node_mut(group).ok_or("The target column no longer exists")?;
                let (first, second) = if edge == Edge::Top {
                    (moving, node.clone())
                } else {
                    (node.clone(), moving)
                };
                *node = DockNode::Split {
                    id,
                    axis: Axis::Vertical,
                    fraction: 0.5,
                    first: Box::new(first),
                    second: Box::new(second),
                };
                next.replace_column_root(group, id);
            }
            DockTarget::Split { group, edge } => {
                let after = next.resolved(viewport);
                let width = subtree_bounds(
                    next.node(group)
                        .ok_or("The target column no longer exists")?,
                    &after,
                )
                .ok_or("The target column is not visible")?
                .width;
                let band = next
                    .bands
                    .iter_mut()
                    .find(|b| b.root.find(group).is_some())
                    .ok_or("The target column is not docked")?;
                band.extent = column_width(
                    &mut band.root,
                    group,
                    width + TILE_SIZE + WORKSPACE_SPACING,
                    &after,
                )
                .ok_or("Invalid target column")?
                    + WORKSPACE_SPACING;
                let id = next.allocate()?;
                let node = next.node_mut(group).unwrap();
                let (first, second, fraction) = if edge == Edge::Left {
                    (moving, node.clone(), TILE_SIZE / (width + TILE_SIZE))
                } else {
                    (node.clone(), moving, width / (width + TILE_SIZE))
                };
                *node = DockNode::Split {
                    id,
                    axis: Axis::Horizontal,
                    fraction,
                    first: Box::new(first),
                    second: Box::new(second),
                };
            }
            _ => unreachable!(),
        }
        if !nested {
            next.collapsed.push(collapsed);
            next.column_stacks.push(preference);
        }
        if self.same_placement(&next) {
            return Ok(());
        }
        next.validate()?;
        *self = next;
        Ok(())
    }

    pub(crate) fn column_drop_hint(
        &self,
        resolved: &ResolvedLayout,
        source: u32,
        point: [f32; 2],
    ) -> Option<DropHint> {
        let moving = self.node(source)?;
        // Member handles insert whole columns. Tile/group drop rules never
        // reinterpret this target as merging tabs.
        for member in &resolved.collapsed {
            if member.id != source && member.bounds.contains(point[0], point[1]) {
                let before = point[1] < member.bounds.y + member.bounds.height * 0.5;
                return Some(DropHint {
                    target: DockTarget::StackColumn { column: member.id, before },
                    bounds: edge_line(member.bounds, if before { Edge::Top } else { Edge::Bottom }),
                });
            }
        }
        // The spacing between members is also an insertion target. Dropping
        // there must not pull the column out beside its own stack.
        for pair in resolved.collapsed.windows(2) {
            let (above, below) = (&pair[0], &pair[1]);
            if above.stack != below.stack {
                continue;
            }
            let gap = Bounds {
                x: above.bounds.x,
                y: above.bounds.y + above.bounds.height,
                width: above.bounds.width,
                height: below.bounds.y - above.bounds.y - above.bounds.height,
            };
            if gap.contains(point[0], point[1]) {
                let (column, before) = if above.id == source {
                    (below.id, true)
                } else {
                    (above.id, false)
                };
                let height = gap.height.min(3.);
                return Some(DropHint {
                    target: DockTarget::StackColumn { column, before },
                    bounds: Bounds {
                        y: gap.y + (gap.height - height) * 0.5,
                        height,
                        ..gap
                    },
                });
            }
        }

        // Only the visible outside of a column is eligible, not its internal
        // stacked groups. The closest boundary wins in gaps between columns.
        let mut roots: Vec<_> = resolved.collapsed.iter().map(|c| c.stack).collect();
        roots.extend(
            resolved
                .groups
                .iter()
                .filter(|g| !g.floating)
                .filter_map(|g| {
                    self.column_for_group(g.id).or_else(|| {
                        matches!(self.group_edge(g.id), Some(Edge::Left | Edge::Right))
                            .then_some(g.id)
                    })
                }),
        );
        roots.sort_unstable();
        roots.dedup();
        let mut nearest = None;
        let mut distance = f32::INFINITY;
        for root in roots {
            if moving.find(root).is_some() {
                continue;
            }
            let b = subtree_bounds(self.node(root)?, resolved)?;
            if point[1] < b.y || point[1] > b.y + b.height {
                continue;
            }
            for (edge, x) in [(Edge::Left, b.x), (Edge::Right, b.x + b.width)] {
                let d = (point[0] - x).abs();
                if d <= WORKSPACE_PROXIMITY && d < distance {
                    distance = d;
                    nearest = Some(DropHint {
                        target: DockTarget::Split { group: root, edge },
                        bounds: edge_line(b, edge),
                    });
                }
            }
        }
        if nearest.is_some() {
            return nearest;
        }
        resolved
            .drop_hint(point[0], point[1], &[], true)
            .filter(|h| {
                matches!(
                    h.target,
                    DockTarget::Edge {
                        edge: Edge::Left | Edge::Right,
                        ..
                    } | DockTarget::BesideBand { .. }
                )
            })
    }

    /// `group` is any contained tab group when collapsing, or the strip's root
    /// when expanding. Only width outside the subtree changes; its internal
    /// split proportions remain the expanded layout's proportions.
    pub fn set_column_collapsed(
        &mut self,
        group: u32,
        collapsed: bool,
        viewport: [f32; 2],
    ) -> Result<(), String> {
        let stack = self.column_stack(group);
        if !collapsed && stack.members.len() > 1 && stack.column == group {
            return Err("Unstack a member before expanding it".into());
        }
        if !collapsed && stack.members.len() > 1 && stack.members.contains(&group) {
            let edge = self.bands.iter().find(|b| b.root.find(group).is_some())
                .map_or(Edge::Right, |b| if b.edge == Edge::Right { Edge::Left } else { Edge::Right });
            let mut next = self.clone();
            next.move_column(viewport, group, DockTarget::Split { group: stack.column, edge })?;
            next.set_column_collapsed(group, false, viewport)?;
            *self = next;
            return Ok(());
        }
        self.set_column_collapsed_with_minimum(group, collapsed, viewport, false)?;
        if !collapsed {
            for s in &mut self.column_stacks {
                if !self.collapsed.iter().any(|c| c.root == s.column) {
                    s.open_column = None;
                }
            }
        }
        Ok(())
    }

    /// Reset the entire side band through its canvas-facing divider. Tabs and
    /// stacks share the widest component; horizontal splits add their widths.
    pub fn reset_column_width(&mut self, id: u32, viewport: [f32; 2]) -> Result<(), String> {
        if !viewport.into_iter().all(|v| v.is_finite() && v > 0.) {
            return Err("Invalid workspace size".into());
        }
        let resolved = self.resolved(viewport);
        if let Some(member) = resolved.open_column_at_divider(id) {
            let mut tree = self.node(member).ok_or("Unknown open column")?.clone();
            let height = resolved.collapsed.iter().find_map(|c| c.open.as_ref()
                .filter(|o| o.column == member)).unwrap().bounds.height;
            let mut expanded = self.clone();
            expanded.collapsed.retain(|c| c.root != member);
            let width = default_column_width(&mut tree, height, viewport[0], &expanded);
            self.collapsed.iter_mut().find(|c| c.root == member).unwrap().expanded_width = if tree.has_content() { 0. } else { width };
            *self.node_mut(member).unwrap() = tree;
            return Ok(());
        }
        let divider = resolved.dividers.iter().find(|d| d.id == id).ok_or("Unknown divider")?;
        if self.fixed_stack_divider(divider) {
            return Ok(());
        }
        let (column, _) = self.divider_column(divider).ok_or("This divider has no side column")?;
        let mut tree = self.node(column).ok_or("Unknown column")?.clone();
        let bounds = subtree_bounds(&tree, &resolved).ok_or("The column is not visible")?;
        self.collapsed.retain(|c| c.root != column);
        let width = default_column_width(&mut tree, bounds.height, viewport[0], self);
        let automatic = tree.has_content();
        *self.node_mut(column).unwrap() = tree;
        let band = self.bands.iter_mut().find(|b| b.root.find(column).is_some()).unwrap();
        band.extent = if automatic && band.root.id() == column {
            0.
        } else {
            column_width(&mut band.root, column, width, &resolved).unwrap() + WORKSPACE_SPACING
        };
        Ok(())
    }

    /// Opening with a resize gesture starts at the allocation minimum, so the
    /// pointer can reach the edge without traversing the previous column width.
    pub(crate) fn expand_column_for_resize(
        &mut self,
        root: u32,
        viewport: [f32; 2],
    ) -> Result<(), String> {
        self.set_column_collapsed_with_minimum(root, false, viewport, true)
    }

    fn set_column_collapsed_with_minimum(
        &mut self,
        group: u32,
        collapsed: bool,
        viewport: [f32; 2],
        expand_to_minimum: bool,
    ) -> Result<(), String> {
        if !viewport.into_iter().all(|v| v.is_finite() && v > 0.) {
            return Err("Invalid workspace size".into());
        }
        let root = if self.is_collapsed(group)
            || matches!(self.node(group), Some(DockNode::Split { .. }))
        {
            group
        } else {
            self.column_for_group(group)
                .ok_or("This group has no collapsible column")?
        };
        if collapsed && !self.is_top_level_column(root) {
            return Err("Only top-level columns can be collapsed".into());
        }
        if self.is_collapsed(root) == collapsed {
            return Ok(());
        }
        if !self
            .bands
            .iter()
            .any(|b| matches!(b.edge, Edge::Left | Edge::Right) && b.root.find(root).is_some())
        {
            return Err("This group has no collapsible column".into());
        }
        let before = self.resolved(viewport);
        let node = self.node(root).ok_or("The column no longer exists")?;
        let bounds = subtree_bounds(node, &before).ok_or("The column is not visible")?;
        let width = if collapsed {
            if !bounds.width.is_finite() || bounds.width <= 0. {
                return Err("The column has no measurable width".into());
            }
            self.collapsed.push(CollapsedColumn {
                root,
                expanded_width: if self.bands.iter().any(|b| b.root.id() == root && b.extent == 0.) { 0. } else { bounds.width },
            });
            TILE_SIZE
        } else {
            let index = self.collapsed.iter().position(|c| c.root == root).unwrap();
            let remembered = self.expanded_column_width(root, viewport[0]);
            let automatic = self.collapsed.remove(index).expanded_width == 0.;
            if automatic && !expand_to_minimum && let Some(band) = self.bands.iter_mut().find(|b| b.root.id() == root) {
                band.extent = 0.;
                return Ok(());
            }
            if expand_to_minimum {
                let node = self.node(root).unwrap();
                tab_preferred_width(node, self)
                    .max(ribbon_preferred_width(node, Axis::Vertical, bounds.height, self))
                    .max(TILE_SIZE)
            } else {
                remembered
            }
        };
        let band = self
            .bands
            .iter_mut()
            .find(|b| b.root.find(root).is_some())
            .unwrap();
        band.extent =
            column_width(&mut band.root, root, width, &before).unwrap() + WORKSPACE_SPACING;
        Ok(())
    }
    pub(crate) fn column_width_before_resize(&self, root: u32, viewport: [f32; 2]) -> Option<f32> {
        let geometry = self.resolved(viewport);
        subtree_bounds(self.node(root)?, &geometry).map(|b| b.width)
    }

    /// Collapsed columns touching the left and right sides of a width divider.
    /// Follow horizontal splits so a band's outside handle can also open its
    /// outermost collapsed column. Vertical groups contain no collapsed columns.
    pub(crate) fn collapsed_divider_columns(&self, divider: &Divider) -> [Option<u32>; 2] {
        let mut columns = [None; 2];
        if let Some((column, edge)) = self.divider_column(divider).filter(|(column, _)| self.is_collapsed(*column)) {
            columns[usize::from(edge == Edge::Right)] = Some(column);
        }
        columns
    }

    /// A closed stack has no column body whose width could be changed.
    /// Expanding its aggregate tree would expose partially collapsed members.
    pub fn fixed_stack_divider(&self, divider: &Divider) -> bool {
        self.collapsed_divider_columns(divider).into_iter().flatten().any(|column| {
            self.column_stack(column).members.len() > 1
                && self.open_stack_column(column).is_none()
        })
    }

    pub(crate) fn fixed_toolbar_band(&self, band: &DockBand) -> bool {
        fn tiles_only(node: &DockNode) -> bool {
            match node {
                DockNode::Tabs { panels, .. } => {
                    !panels.is_empty() && panels.iter().all(|panel| panel.kind() == PanelKind::Tiles)
                }
                DockNode::Split { first, second, .. } => tiles_only(first) && tiles_only(second),
            }
        }
        band.alignment.is_none()
            && matches!(band.edge, Edge::Top | Edge::Bottom)
            && tiles_only(&band.root)
    }

    pub fn fixed_toolbar_divider(&self, divider: &Divider) -> bool {
        divider.axis == Axis::Vertical
            && self.bands.iter().any(|band| {
                self.fixed_toolbar_band(band)
                    && if divider.band {
                        band.id == divider.id
                    } else {
                        band.root.find(divider.id).is_some()
                    }
            })
    }

    pub(crate) fn divider_column(&self, divider: &Divider) -> Option<(u32, Edge)> {
        fn split_on_chain(node: &DockNode, id: u32) -> Option<&DockNode> {
            match node {
                DockNode::Split { id: split, axis: Axis::Horizontal, first, second, .. } => {
                    if *split == id { Some(node) } else { split_on_chain(first, id).or_else(|| split_on_chain(second, id)) }
                }
                _ => None,
            }
        }
        if divider.axis != Axis::Horizontal {
            return None;
        }
        let band = self.bands.iter().find(|b| if divider.band { b.id == divider.id } else { b.root.find(divider.id).is_some() })?;
        if band.alignment.is_some() || !matches!(band.edge, Edge::Left | Edge::Right) {
            return None;
        }
        let left = band.edge == Edge::Left;
        let mut node = if divider.band {
            &band.root
        } else {
            let DockNode::Split { first, second, .. } = split_on_chain(&band.root, divider.id)? else { return None };
            if left { first } else { second }
        };
        while let DockNode::Split { axis: Axis::Horizontal, first, second, .. } = node {
            node = if left { second } else { first };
        }
        Some((node.id(), band.edge))
    }

    pub fn divider_open_column(&self, divider_id: u32, band: bool, axis: Axis) -> Option<u32> {
        if axis == Axis::Horizontal {
            let d = Divider {
                fixed: false,
                owner_side: None,
                id: divider_id,
                band,
                axis,
                bounds: Bounds::default(),
                parent: Bounds::default(),
                reversed: false,
            };
            let (col, _) = self.divider_column(&d)?;
            return self.open_stack_column(col).or_else(|| self.is_collapsed(col).then_some(col));
        }
        if !band {
            return self.column_stacks.iter().find_map(|s| {
                let open = self.open_stack_column(s.column)?;
                self.node(open).is_some_and(|n| n.find(divider_id).is_some()).then_some(open)
            });
        }
        None
    }

    pub(crate) fn divider_owner(&self, divider: &Divider) -> Option<Edge> {
        if divider.band {
            self.bands.iter().find(|b| b.id == divider.id).map(|b| b.edge)
        } else {
            self.divider_column(divider).map(|(_, edge)| edge)
        }
    }

    pub fn column_groups(&self, column: u32) -> Vec<u32> {
        fn groups(node: &DockNode, out: &mut Vec<u32>) {
            match node {
                DockNode::Tabs { id, .. } => out.push(*id),
                DockNode::Split { first, second, .. } => { groups(first, out); groups(second, out); }
            }
        }
        let mut out = Vec::new();
        if let Some(node) = self.node(column) { groups(node, &mut out); }
        out
    }

    pub(super) fn resize_column_edge(&mut self, divider: &Divider, delta: f32, geometry: &ResolvedLayout) -> bool {
        let Some((column, edge)) = self.divider_column(divider) else { return false };
        let Some(bounds) = self.node(column).and_then(|node| subtree_bounds(node, geometry)) else { return false };
        let node = self.node(column).unwrap();
        let mut width = (bounds.width + if edge == Edge::Left { delta } else { -delta }).max(self.column_min_width(node, bounds.height));
        let affected = self.column_groups(column);
        self.fit_tab_groups.retain(|g| !affected.contains(g));
        let band = self.bands.iter_mut().find(|b| b.root.find(column).is_some()).unwrap();
        let mut extent = column_width(&mut band.root, column, width, geometry).unwrap() + WORKSPACE_SPACING;
        if extent > COLUMN_MAX_WIDTH {
            width -= extent - COLUMN_MAX_WIDTH;
            extent = column_width(&mut band.root, column, width, geometry).unwrap() + WORKSPACE_SPACING;
        }
        band.extent = extent.max(TILE_SIZE + WORKSPACE_SPACING);
        true
    }

    pub(crate) fn divider_opens_member(&self, divider: &Divider) -> bool {
        self.collapsed_divider_columns(divider)
            .into_iter()
            .flatten()
            .any(|column| self.column_stack(column).members.len() > 1 && !self.column_stack(column).drawers)
    }

    pub(crate) fn open_column_minimum(&self, column: u32) -> f32 {
        self.node(column).map_or(128., |node| expanded_node_width(node, self, DockLayout::group_preferred_width).clamp(128., COLUMN_MAX_WIDTH))
    }

    fn owner_max_width(&self, column: u32, current_width: f32, min_width: f32, cap_extent: bool, geometry: &ResolvedLayout) -> f32 {
        let Some(band_index) = self.bands.iter().position(|b| b.root.find(column).is_some()) else {
            return COLUMN_MAX_WIDTH.max(min_width);
        };
        let band = &self.bands[band_index];
        let Some(band_divider) = geometry.dividers.iter().find(|d| d.band && d.id == band.id) else {
            return COLUMN_MAX_WIDTH.max(min_width);
        };
        let parent = band_divider.parent;
        let open_columns = self.column_stacks.iter().any(|s| self.open_stack_column(s.column).is_some());
        let ribbon_min = ribbon_cross_width(&band.root, Axis::Vertical, parent.height, self, open_columns, RibbonWidthMode::Min);
        let minimum = if ribbon_min > 0. { ribbon_min + WORKSPACE_SPACING } else { 0. };
        let limit = self.band_limit(&self.bands[band_index + 1..], parent.width, parent.height, Axis::Vertical, minimum, open_columns);
        let current_extent = if band.edge == Edge::Left {
            band_divider.bounds.x + band_divider.bounds.width - parent.x
        } else {
            parent.x + parent.width - band_divider.bounds.x
        };
        let other_extent = (current_extent - current_width).max(WORKSPACE_SPACING);
        if cap_extent {
            (limit.min(COLUMN_MAX_WIDTH) - other_extent).max(min_width)
        } else {
            (limit - other_extent).min(COLUMN_MAX_WIDTH).max(min_width)
        }
    }

    pub(crate) fn owner_resize(&self, divider: &Divider, geometry: &ResolvedLayout, cross: f32) -> Option<OwnerResize> {
        if divider.axis != Axis::Horizontal {
            return None;
        }
        if let Some(member) = geometry.open_column_at_divider(divider.id) {
            let open = geometry.collapsed.iter().find_map(|c| c.open.as_ref().filter(|o| o.column == member))?;
            let sign = if open.direction == Edge::Left { -1. } else { 1. };
            let outer = if sign > 0. { open.bounds.x } else { open.bounds.x + open.bounds.width };
            let min_width = self.open_column_minimum(member);
            let max_width = self.owner_max_width(member, open.bounds.width, min_width, false, geometry);
            return Some(OwnerResize {
                owner: EdgeOwner::Member(member),
                sign,
                closed_edge: outer - sign * WORKSPACE_SPACING * 0.5,
                outer,
                min_width,
                max_width,
                close_at: (min_width - COLUMN_COLLAPSE_DISTANCE).max(TILE_SIZE),
                hold: 0.,
                caught: true,
                moved: false,
                reopen_width: open.bounds.width,
                cross,
            });
        }
        let (column, edge) = self.divider_column(divider)?;
        let node = self.node(column)?;
        let bounds = subtree_bounds(node, geometry)?;
        let sign = if edge == Edge::Left { 1. } else { -1. };
        let collapsed = self.is_collapsed(column);
        let min_width = self.column_resize_min_width(node, bounds.height);
        let max_width = self.owner_max_width(column, bounds.width, min_width, true, geometry);
        Some(OwnerResize {
            owner: if collapsed && self.column_stack(column).members.len() > 1 { EdgeOwner::Stack(column) } else { EdgeOwner::Column(column) },
            sign,
            closed_edge: divider.bounds.x + divider.bounds.width * 0.5,
            outer: if sign > 0. { bounds.x } else { bounds.x + bounds.width },
            min_width,
            max_width,
            close_at: if node.has_content() {
                (tab_preferred_width(node, self).max(ribbon_preferred_width(node, Axis::Vertical, divider.parent.height, self))
                    - COLUMN_COLLAPSE_DISTANCE).max(TILE_SIZE)
            } else {
                f32::NEG_INFINITY
            },
            hold: 0.,
            caught: !collapsed,
            moved: false,
            reopen_width: bounds.width,
            cross,
        })
    }

    pub(crate) fn owner_open(&self, owner: EdgeOwner) -> bool {
        match owner {
            EdgeOwner::Column(column) => !self.is_collapsed(column),
            EdgeOwner::Member(member) => self.open_stack_column(self.column_stack(member).column) == Some(member),
            EdgeOwner::Stack(_) => false,
        }
    }

    pub(super) fn validate_columns(&self) -> Result<(), String> {
        for (index, column) in self.collapsed.iter().enumerate() {
            if !column.expanded_width.is_finite()
                || column.expanded_width < 0.
                || self.collapsed[..index]
                    .iter()
                    .any(|c| c.root == column.root)
                || !self.bands.iter().any(|b| {
                    matches!(b.edge, Edge::Left | Edge::Right) && b.root.find(column.root).is_some()
                })
                || !self.allowed_collapsed_column(column.root)
            {
                return Err("Invalid collapsed column".into());
            }
        }
        for (i, stack) in self.column_stacks.iter().enumerate() {
            if self.column_stacks[..i].iter().any(|s| s.column == stack.column)
                || stack.members.is_empty()
            {
                return Err("Invalid column stack".into());
            }
            let Some(root) = self.node(stack.column) else {
                return Err("Invalid column stack".into());
            };
            if !self.is_top_level_column(stack.column) {
                return Err("Column stacks must be top-level columns".into());
            }
            if stack.members.len() > 1 && (!self.is_collapsed(stack.column)
                || stack.members.iter().any(|m| !self.is_collapsed(*m)))
            {
                return Err("Stack members must remain collapsed".into());
            }
            if stack.members.iter().enumerate().any(|(i, member)| {
                stack.members[..i].contains(member)
                    || root.find(*member).is_none()
                    || stack.members.iter().any(|other| {
                        other != member && self.column_contains(*other, *member)
                    })
            }) || self.panels.iter().any(|p| {
                root.group_for(p.id).is_some()
                    && !stack.members.iter().any(|m| {
                        self.node(*m).is_some_and(|n| n.group_for(p.id).is_some())
                    })
            }) {
                return Err("Invalid column stack".into());
            }
        }
        Ok(())
    }

    fn allowed_collapsed_column(&self, column: u32) -> bool {
        self.is_top_level_column(column) || self.column_stacks.iter().any(|s| {
            self.is_top_level_column(s.column) && self.is_collapsed(s.column)
                && s.members.contains(&column)
        })
    }

    // Removing the final member of one branch can replace a split root with
    // its surviving child. Transfer collapse state to that child, not a stale ID.
    pub(super) fn detach_column_members(&mut self, panels: &[Panel]) {
        let mut preferences = Vec::new();
        for setting in &self.column_stacks {
            let remove = |root| {
                let mut retained = self.node(root).cloned();
                for panel in panels { retained = retained.and_then(|n| n.remove(*panel)); }
                retained.map(|n| n.id())
            };
            if let Some(column) = remove(setting.column) {
                let mut setting = setting.clone();
                setting.column = column;
                setting.members = setting.members.iter().filter_map(|m| remove(*m)).collect();
                setting.open_column = setting.open_column.and_then(remove)
                    .filter(|m| setting.members.contains(m));
                if !setting.members.is_empty() && !preferences.iter().any(|s: &ColumnStack| s.column == column) {
                    preferences.push(setting);
                }
            }
        }
        self.column_stacks = preferences;
        let mut columns: Vec<CollapsedColumn> = Vec::new();
        for column in &self.collapsed {
            let mut retained = self.node(column.root).cloned();
            for panel in panels {
                retained = retained.and_then(|n| n.remove(*panel));
            }
            if let Some(node) = retained {
                if let Some(existing) = columns.iter_mut().find(|c| c.root == node.id()) {
                    existing.expanded_width = existing.expanded_width.max(column.expanded_width);
                } else {
                    columns.push(CollapsedColumn {
                        root: node.id(),
                        ..column.clone()
                    });
                }
            }
        }
        self.collapsed = columns;
    }
}

fn default_column_width(node: &mut DockNode, height: f32, viewport_width: f32, layout: &DockLayout) -> f32 {
    if layout.is_collapsed(node.id()) {
        return TILE_SIZE;
    }
    match node {
        DockNode::Tabs { id, .. } => layout.group_default_width(*id, viewport_width)
            .max(ribbon_preferred_width(node, Axis::Vertical, height, layout)),
        DockNode::Split {
            axis,
            fraction,
            first,
            second,
            ..
        } => {
            if *axis == Axis::Horizontal {
                let a = default_column_width(first, height, viewport_width, layout);
                let b = default_column_width(second, height, viewport_width, layout);
                // Restore each side's preferred share as well as the total.
                *fraction = a / (a + b);
                a + b + WORKSPACE_SPACING
            } else {
                let usable = (height - WORKSPACE_SPACING).max(0.);
                let a = default_column_width(first, usable * *fraction, viewport_width, layout);
                let b = default_column_width(second, usable * (1. - *fraction), viewport_width, layout);
                a.max(b)
            }
        }
    }
}

pub(super) fn subtree_bounds(node: &DockNode, geometry: &ResolvedLayout) -> Option<Bounds> {
    if let Some(column) = geometry.collapsed.iter().find(|c| c.id == node.id()) {
        return Some(column.bounds);
    }
    match node {
        DockNode::Tabs { id, .. } => geometry
            .groups
            .iter()
            .find(|g| g.id == *id)
            .map(|g| g.bounds),
        DockNode::Split { first, second, .. } => {
            let a = subtree_bounds(first, geometry)?;
            let b = subtree_bounds(second, geometry)?;
            Some(Bounds {
                x: a.x.min(b.x),
                y: a.y.min(b.y),
                width: (a.x + a.width).max(b.x + b.width) - a.x.min(b.x),
                height: (a.y + a.height).max(b.y + b.height) - a.y.min(b.y),
            })
        }
    }
}
// Size the changed branch from actual child allocations, not saved fractions.
// Full-width rows follow it; independently split rows retain their own widths.
pub(super) fn column_width(
    node: &mut DockNode,
    root: u32,
    width: f32,
    geometry: &ResolvedLayout,
) -> Option<f32> {
    if node.id() == root {
        return Some(width);
    }
    if let DockNode::Split {
        axis,
        fraction,
        first,
        second,
        ..
    } = node
    {
        let in_first = first.find(root).is_some();
        let (changed, other) = if in_first {
            (first, second)
        } else {
            (second, first)
        };
        let changed_width = column_width(changed, root, width, geometry)?;
        let other_width = subtree_bounds(other, geometry)?.width;
        if *axis == Axis::Horizontal {
            let total = changed_width + other_width;
            *fraction = if in_first { changed_width } else { other_width } / total.max(1.);
            Some(total + WORKSPACE_SPACING)
        } else {
            fn split_columns(node: &DockNode) -> bool {
                match node {
                    DockNode::Tabs { .. } => false,
                    DockNode::Split {
                        axis,
                        first,
                        second,
                        ..
                    } => *axis == Axis::Horizontal || split_columns(first) || split_columns(second),
                }
            }
            Some(changed_width.max(if split_columns(other) {
                other_width
            } else {
                0.
            }))
        }
    } else {
        None
    }
}

pub(super) fn resolve_column(node: &DockNode, bounds: Bounds) -> CollapsedColumnPlacement {
    let width = bounds.width.min(TILE_SIZE);
    let bounds = Bounds { width, ..bounds };
    let grip_height = PANEL_GRIP_HEIGHT.min(bounds.height);
    let grip = Bounds {
        y: bounds.y + bounds.height - grip_height,
        height: grip_height,
        width,
        ..bounds
    };
    let top = bounds.y.min(grip.y);
    let content = Bounds {
        y: top,
        height: (grip.y - WORKSPACE_SPACING - top).max(0.),
        width,
        ..bounds
    };
    let mut groups = Vec::new();
    fn visit(node: &DockNode, content: Bounds, y: &mut f32, groups: &mut Vec<CollapsedGroup>) {
        match node {
            DockNode::Tabs {
                id, panels, active, ..
            } => {
                let bounds = Bounds {
                    y: *y,
                    height: panels.len() as f32 * (TILE_SIZE + TILE_GAP) - TILE_GAP,
                    ..content
                };
                let icons = panels
                    .iter()
                    .enumerate()
                    .map(|(index, panel)| ColumnIcon {
                        panel: *panel,
                        corner_radii: [TILE_SIZE * 0.5; 4],
                        bounds: Bounds {
                            y: *y + index as f32 * (TILE_SIZE + TILE_GAP),
                            height: TILE_SIZE,
                            ..content
                        },
                    })
                    .collect();
                groups.push(CollapsedGroup {
                    group: *id,
                    active: *active,
                    bounds,
                    divider: CollapsedColumnPlacement::divider_bounds(bounds, groups.is_empty()),
                    icons,
                });
                // Match a toolbar divider: 8px separator and a 2px tile gap on each side.
                *y += bounds.height + TOOLBAR_DIVIDER_SIZE + 4.;
            }
            DockNode::Split { first, second, .. } => {
                visit(first, content, y, groups);
                visit(second, content, y, groups);
            }
        }
    }
    let mut y = content.y;
    visit(node, content, &mut y, &mut groups);
    let empty = Bounds {
        y: y.min(grip.y),
        height: (grip.y - y).max(0.),
        width,
        ..bounds
    };
    CollapsedColumnPlacement {
        open: None,
        id: node.id(),
        stack: node.id(),
        bounds,
        grip,
        corner_radii: [SURFACE_RADIUS; 4],
        content,
        empty,
        scroll_offset: 0.,
        scroll_max: (groups.last().map_or(content.y, |group| group.bounds.y + group.bounds.height) - content.y - content.height).max(0.),
        groups,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const VIEW: [f32; 2] = [1600., 1000.];
    fn geometry(layout: &DockLayout) -> ResolvedLayout {
        layout.resolved(VIEW)
    }

    #[test]
    fn column_headers_accept_multiple_tabs_but_tab_buttons_do_not() {
        let mut layout = DockLayout::default();
        for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
            layout.bands[1].edge = edge;
            assert_eq!(
                layout.panel_handle_target(DockItem::Group { group: 8 }),
                matches!(edge, Edge::Left | Edge::Right).then_some(8)
            );
            for &panel in layout.group_panels(8).unwrap() {
                assert_eq!(layout.panel_handle_target(DockItem::Panel { panel }), None);
            }
        }
    }

    #[test]
    fn column_width_reset_restores_shipped_starting_widths() {
        let preset = DockLayout::editor_default();
        let mut layout = preset.clone();
        for band in &mut layout.bands {
            if matches!(band.edge, Edge::Left | Edge::Right) {
                band.extent += 120.;
            }
        }
        for id in [1, 3, 11] {
            layout.reset_column_width(id, VIEW).unwrap();
        }
        assert_eq!(layout, preset);
        for id in [17, 4, 999] {
            assert!(layout.reset_column_width(id, VIEW).is_err());
            assert_eq!(layout, preset);
        }
        assert!(layout.reset_column_width(3, [f32::NAN, 1000.]).is_err());
        assert_eq!(layout, preset);
    }

    #[test]
    fn column_width_reset_recurses_through_tabs_stacks_and_side_by_side_groups() {
        let tabs = |id, panels: &[Panel]| DockNode::Tabs {
            id,
            panels: panels.to_vec(),
            active: panels[0],
            tab_style: crate::TabStyle::default(),
        };
        let split = |id, axis, fraction, first, second| DockNode::Split {
            id,
            axis,
            fraction,
            first: Box::new(first),
            second: Box::new(second),
        };
        let mut layout = DockLayout::editor_default();
        layout.bands = vec![DockBand {
            alignment: None,
            id: 40,
            edge: Edge::Left,
            extent: 800.,
            root: split(
                41,
                Axis::Vertical,
                0.4,
                tabs(42, &[Panel::Sizes, Panel::Layers]),
                split(
                    43,
                    Axis::Horizontal,
                    0.8,
                    tabs(44, &[Panel::Brushes]),
                    split(
                        45,
                        Axis::Vertical,
                        0.3,
                        tabs(46, &[Panel::Navigator]),
                        tabs(47, &[Panel::ToolSettings]),
                    ),
                ),
            ),
        }];
        layout.next_id = 48;
        layout.validate().unwrap();
        layout.reset_column_width(40, VIEW).unwrap();
        assert_eq!(layout.bands[0].extent, 0.);
        let widths = |layout: &DockLayout| {
            geometry(layout)
                .groups
                .iter()
                .map(|g| (g.id, g.bounds.width))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            widths(&layout),
            vec![(42, 566.), (44, 280.), (46, 280.), (47, 280.)]
        );
        for (id, expected) in [(41, 0.4), (43, 0.5), (45, 0.3)] {
            let DockNode::Split { fraction, .. } = layout.node(id).unwrap() else {
                panic!()
            };
            assert_eq!(*fraction, expected);
        }

        let mut tab_only = layout.clone();
        tab_only.bands[0].root = tabs(42, &[Panel::Sizes, Panel::Layers]);
        tab_only.reset_column_width(40, VIEW).unwrap();
        assert_eq!(widths(&tab_only), vec![(42, 280.)]);

        // Measured tab minimums can exceed the normal starting width.
        layout.fit_tab_groups.push(44);
        layout.measurements.push(PanelMeasurement {
            minimum_height: None, panel: Panel::Brushes,
            tab_widths:[600.,36.],
            content_height: 0.,
            scroll: None,
        });
        layout.reset_column_width(40, VIEW).unwrap();
        assert_eq!(
            widths(&layout),
            vec![(42, 906.), (44, 620.), (46, 280.), (47, 280.)]
        );

        // Inner columns remain ordinary groups when the outer column opens.
        assert!(layout.set_column_collapsed(44, true, VIEW).is_err());
        layout.set_column_collapsed(41, true, VIEW).unwrap();
        layout.reset_column_width(40, VIEW).unwrap();
        assert!(layout.collapsed.is_empty());
        assert_eq!(widths(&layout)[0], (42, 906.));
        layout.validate().unwrap();
    }

    fn closes_column(layout: &DockLayout, id: u32, point: [f32; 2]) -> Option<u32> {
        let geometry = layout.resolved(VIEW);
        let divider = geometry.dividers.iter().find(|d| d.id == id)?;
        layout.owner_resize(divider, &geometry, point[1]).filter(|o| o.caught && o.closes(point[0])).map(|o| o.owner.root())
    }

    fn assert_collapse_threshold(
        layout: &DockLayout,
        divider: u32,
        root: u32,
        right: bool,
        threshold: f32,
        inclusive: bool,
    ) {
        let resolved = geometry(layout);
        let d = resolved.dividers.iter().find(|d| d.id == divider).unwrap();
        for (width, expected) in [
            (threshold + 36., None),
            (threshold + 0.5, None),
            (threshold, inclusive.then_some(root)),
            (threshold - 0.5, Some(root)),
        ] {
            let x = if right {
                d.parent.x + d.parent.width - width - WORKSPACE_SPACING * 0.5
            } else {
                d.parent.x + width + WORKSPACE_SPACING * 0.5
            };
            assert_eq!(
                closes_column(layout, divider, [x, d.bounds.y + 20.]),
                expected,
                "divider {divider}, root {root}, requested width {width}"
            );
        }
    }

    #[test]
    fn resize_collapse_uses_three_small_tiles_inside_minimum_on_both_edges() {
        for layout in [DockLayout::default(), DockLayout::editor_default()] {
            for (panel, minimum) in [
                (Panel::Brushes, TOOL_PANEL_MIN_WIDTH),
                (Panel::Layers, LAYERS_MIN_WIDTH),
            ] {
                let band = layout
                    .bands
                    .iter()
                    .find(|b| b.root.group_for(panel).is_some())
                    .unwrap();
                // The editor's paint column also contains Tool settings and Color.
                let minimum = if band.root.group_for(Panel::ToolSettings).is_some()
                    || band.root.group_for(Panel::Properties).is_some() {
                    minimum.max(PANEL_MIN_WIDTH)
                } else if band.root.group_for(Panel::Color).is_some() {
                    minimum.max(4.0 * TILE_SIZE)
                } else {
                    minimum
                };
                assert_collapse_threshold(
                    &layout,
                    band.id,
                    band.root.id(),
                    band.edge == Edge::Right,
                    (minimum - 108.).max(TILE_SIZE),
                    true,
                );
            }
        }
    }

    #[test]
    fn resize_collapse_acts_on_the_column_on_the_screen_side_of_each_edge() {
        let mut layout = DockLayout::default();
        let DockNode::Split { axis, .. } = &mut layout.bands[0].root else {
            unreachable!();
        };
        *axis = Axis::Horizontal;
        assert_eq!(layout.bands[0].edge, Edge::Left);
        assert_collapse_threshold(&layout, 4, 5, false, (TOOL_PANEL_MIN_WIDTH - 108.).max(TILE_SIZE), true);
        let r = geometry(&layout);
        let edge = r.dividers.iter().find(|d| d.id == 3).unwrap();
        let inner = r.groups.iter().find(|g| g.id == 6).unwrap().bounds;
        let at = |width: f32| [inner.x + width + WORKSPACE_SPACING * 0.5, edge.bounds.y + 20.];
        assert_eq!(closes_column(&layout, 3, at(TILE_SIZE)), Some(6), "the band edge collapses the column touching it");
        assert_eq!(closes_column(&layout, 3, at(TILE_SIZE + 0.5)), None);
        let gap = r.dividers.iter().find(|d| d.id == 4).unwrap();
        assert_eq!(
            closes_column(&layout, 4, [gap.parent.x + gap.parent.width - 1., gap.bounds.y + 20.]),
            None,
            "the gap between columns belongs to the outer column and never collapses the inner one"
        );
    }

    #[test]
    fn resize_collapse_follows_measured_minimum_and_ignores_row_dividers() {
        let mut layout = DockLayout::default();
        layout.fit_tab_groups.push(5);
        layout.measurements.push(PanelMeasurement {
            minimum_height: None, panel: Panel::Brushes,
            tab_widths:[300.,36.],
            content_height: 0.,
            scroll: None,
        });
        assert_collapse_threshold(&layout, 3, 4, false, 320. - 108., true);
        assert_eq!(closes_column(&layout, 4, [0., 0.]), None);

        // Standalone tool ribbons retain their existing resize behavior.
        layout.bands[2].edge = Edge::Left;
        let d = geometry(&layout)
            .dividers
            .into_iter()
            .find(|d| d.id == 1)
            .unwrap();
        assert_eq!(
            closes_column(&layout, 1, [d.parent.x, d.bounds.y + 20.]),
            None
        );
    }

    #[test]
    fn whole_column_moves_preserve_subtree_and_neighbor_widths() {
        for target in [
            DockTarget::Edge {
                edge: Edge::Right,
                outer: true,
            },
            DockTarget::BesideBand { band: 7 },
            DockTarget::Split {
                group: 8,
                edge: Edge::Left,
            },
            DockTarget::Split {
                group: 8,
                edge: Edge::Right,
            },
        ] {
            let mut layout = DockLayout::default();
            layout.set_column_collapsed(5, true, VIEW).unwrap();
            let moving = layout.node(4).unwrap().clone();
            let column = layout.collapsed[0].clone();
            let before = geometry(&layout);
            layout
                .move_item(VIEW, DockItem::Column { column: 4 }, target)
                .unwrap();
            assert_eq!(layout.node(4), Some(&moving));
            assert_eq!(layout.collapsed, [column]);
            assert_eq!(layout.group_edge(5), Some(Edge::Right));
            assert!(layout.floating.is_empty());
            let after = geometry(&layout);
            assert_eq!(after.collapsed[0].bounds.width, TILE_SIZE);
            assert!(
                (subtree_bounds(layout.node(8).unwrap(), &after)
                    .unwrap()
                    .width
                    - subtree_bounds(layout.node(8).unwrap(), &before)
                        .unwrap()
                        .width)
                    .abs()
                    < 0.5
            );
            layout.validate().unwrap();
            let saved = serde_json::to_string(&layout).unwrap();
            let restored: DockLayout = serde_json::from_str(&saved).unwrap();
            assert_eq!(restored, layout);
        }
    }
    #[test]
    fn column_moves_reject_float_merge_and_preserve_same_slot() {
        let mut layout = DockLayout::default();
        layout.set_column_collapsed(5, true, VIEW).unwrap();
        let before = layout.clone();
        for target in [
            DockTarget::Float {
                position: [600., 400.],
            },
            DockTarget::Tab {
                group: 8,
                index: None,
            },
            DockTarget::Edge {
                edge: Edge::Top,
                outer: true,
            },
        ] {
            assert!(
                layout
                    .move_item(VIEW, DockItem::Column { column: 4 }, target)
                    .is_err()
            );
            assert_eq!(layout, before);
        }
        layout
            .move_item(
                VIEW,
                DockItem::Column { column: 4 },
                DockTarget::Edge {
                    edge: Edge::Left,
                    outer: true,
                },
            )
            .unwrap();
        assert_eq!(layout, before);
        let resolved = geometry(&layout);
        assert!(
            layout
                .column_drop_hint(&resolved, 4, [800., 500.])
                .is_none()
        );
        let right = subtree_bounds(layout.node(8).unwrap(), &resolved).unwrap();
        let hint = layout
            .column_drop_hint(&resolved, 4, [right.x - 2., right.y + 180.])
            .unwrap();
        assert_eq!(
            hint.target,
            DockTarget::Split {
                group: 8,
                edge: Edge::Left
            }
        );
        layout
            .move_item(VIEW, DockItem::Column { column: 4 }, hint.target)
            .unwrap();
    }
    #[test]
    fn collapse_preserves_groups_and_restores_exact_widths() {
        let mut layout = DockLayout::default();
        let before = layout.clone();
        let expanded = geometry(&layout);
        layout.set_column_collapsed(5, true, VIEW).unwrap();
        layout.validate().unwrap();
        assert_eq!(layout.bands[0].root, before.bands[0].root);
        let narrow = geometry(&layout);
        let col = &narrow.collapsed[0];
        assert_eq!(col.bounds.width, TILE_SIZE);
        assert_eq!(
            col.groups.iter().map(|g| g.group).collect::<Vec<_>>(),
            [5, 6]
        );
        assert_eq!(col.groups[0].icons[0].panel, Panel::Brushes);
        assert_eq!(
            col.grip.y + col.grip.height,
            col.bounds.y + col.bounds.height
        );
        assert!(narrow.work_area.width > expanded.work_area.width);
        assert!(!narrow.groups.iter().any(|g| g.id == 5 || g.id == 6));
        layout.set_column_collapsed(4, false, VIEW).unwrap();
        assert_eq!(layout, before);
        assert_eq!(
            geometry(&layout).groups[0].bounds,
            expanded.groups[0].bounds
        );
    }
    #[test]
    fn outer_column_preserves_nested_groups_when_members_are_removed() {
        let mut layout = DockLayout::default();
        layout
            .move_panel(
                VIEW,
                Panel::Properties,
                DockTarget::Split {
                    group: 5,
                    edge: Edge::Right,
                },
            )
            .unwrap();
        let group = layout.panel_group(Panel::Properties).unwrap();
        let before = layout.clone();
        assert!(layout.set_column_collapsed(group, true, VIEW).is_err());
        assert_eq!(layout, before);
        layout.set_column_collapsed(6, true, VIEW).unwrap();
        layout.set_panel_visible(Panel::Brushes, false).unwrap();
        layout.validate().unwrap();
        let saved = serde_json::to_string(&layout).unwrap();
        let loaded: DockLayout = serde_json::from_str(&saved).unwrap();
        loaded.validate().unwrap();
        assert_eq!(loaded.collapsed, layout.collapsed);
        assert_eq!(geometry(&loaded).collapsed.len(), 1);
        layout.set_panel_visible(Panel::Properties, false).unwrap();
        layout.validate().unwrap();
        assert_eq!(layout.collapsed[0].root, 6);
        layout.set_panel_visible(Panel::Sizes, false).unwrap();
        layout.validate().unwrap();
        assert!(layout.collapsed.is_empty());
    }
    #[test]
    fn collapsing_before_a_measurable_viewport_preserves_valid_layout() {
        let mut layout = DockLayout::default();
        let before = layout.clone();
        assert!(layout.set_column_collapsed(5, true, [1., 1.]).is_err());
        assert_eq!(layout, before);
        layout.validate().unwrap();
        layout.set_column_collapsed(5, true, VIEW).unwrap();
        layout.validate().unwrap();
        assert!(layout.collapsed_column_for_group(5).is_some());
    }

    #[test]
    fn invalid_columns_and_toolbar_columns_are_rejected() {
        let mut layout = DockLayout::default();
        assert!(layout.set_column_collapsed(2, true, VIEW).is_err());
        assert!(
            layout
                .set_column_collapsed(5, true, [f32::NAN, 100.])
                .is_err()
        );
        layout.collapsed.push(CollapsedColumn {
            root: 999,
            expanded_width: 200.,
        });
        assert!(layout.validate().is_err());
        layout.collapsed[0].root = 2;
        assert!(layout.validate().is_err());
    }

    #[test]
    fn collapsed_sidebars_offer_a_canvas_side_column_target() {
        for right in [false, true] {
            for nested in [false, true] {
                let mut layout = DockLayout::default();
                layout.bands[0].edge = if right { Edge::Right } else { Edge::Left };
                layout.bands[1].edge = if right { Edge::Left } else { Edge::Right };
                if nested {
                    let DockNode::Split { axis, .. } = &mut layout.bands[0].root else {
                        unreachable!()
                    };
                    *axis = Axis::Horizontal;
                }
                layout.set_column_collapsed(5, true, VIEW).unwrap();
                if nested {
                    layout.set_column_collapsed(6, true, VIEW).unwrap();
                }
                let r = geometry(&layout);
                let d = r.dividers.iter().find(|d| d.id == 3).unwrap();
                let x = if right {
                    d.bounds.x
                } else {
                    d.bounds.x + d.bounds.width
                };
                let y = d.bounds.y + d.bounds.height * 0.5;
                let sign = if right { -1. } else { 1. };
                for distance in [0., 2., 20., 40., 60., 80.] {
                    let hint = r.drop_hint(x + sign * distance, y, &[], true).unwrap();
                    assert_eq!(
                        hint.target,
                        DockTarget::BesideBand { band: 3 },
                        "right={right}, nested={nested}, distance={distance}"
                    );
                    assert_eq!(hint.bounds.height, d.bounds.height);
                    assert_eq!(hint.bounds.width, 3.);
                    assert_eq!(hint.bounds.x + 1.5, d.bounds.x + d.bounds.width * 0.5);
                    assert!(r.drop_hint(x + sign * distance, y, &[], false).is_none());
                }
                assert!(r.drop_hint(x + sign * 90., y, &[], true).is_none());
                let outer = r
                    .drop_hint(if right { VIEW[0] - 1. } else { 1. }, y, &[], true)
                    .unwrap();
                assert_eq!(
                    outer.target,
                    DockTarget::Edge {
                        edge: if right { Edge::Right } else { Edge::Left },
                        outer: true,
                    }
                );
                for c in &r.collapsed {
                    let x = c.bounds.x + c.bounds.width * 0.5;
                    assert!(matches!(
                        r.drop_hint(x, c.groups[0].bounds.y + 18., &[], true)
                            .unwrap()
                            .target,
                        DockTarget::Tab { .. }
                    ));
                    // The new target is beside the strip, never over its controls.
                    assert!(!matches!(
                        r.drop_hint(x, c.grip.y + c.grip.height * 0.5, &[], true)
                            .map(|h| h.target),
                        Some(DockTarget::BesideBand { .. })
                    ));
                }
            }
        }
    }

    #[test]
    fn collapsed_dividers_have_one_third_tile_targets_and_aligned_previews() {
        for edge in [Edge::Left, Edge::Right] {
            let mut layout = DockLayout::default();
            layout.bands[0].edge = edge;
            layout.bands[1].edge = if edge == Edge::Left {
                Edge::Right
            } else {
                Edge::Left
            };
            layout.set_column_collapsed(5, true, VIEW).unwrap();
            let r = geometry(&layout);
            let c = &r.collapsed[0];
            for (index, group) in c.groups.iter().enumerate() {
                if index == 0 {
                    assert_eq!(group.bounds.y, c.bounds.y);
                    for x in [c.bounds.x + 1., c.bounds.x + 18., c.bounds.x + 35.] {
                        for offset in [-6., -3., -0.01] {
                            let hint = c.drop_hint([x, c.bounds.y + offset]).unwrap();
                            assert_eq!(hint.target, DockTarget::Split {
                                group: group.group,
                                edge: Edge::Top,
                            });
                            assert_eq!(hint.bounds.y, c.bounds.y);
                            assert_eq!(hint.bounds.height, 3.);
                        }
                        for offset in [0., 3., 6.] {
                            assert_eq!(c.drop_hint([x, group.bounds.y + offset]).unwrap().target,
                                DockTarget::Tab { group: group.group, index: Some(0) });
                        }
                    }
                    continue;
                }
                let divider_y = group.bounds.y - 6.;
                for x in [c.bounds.x + 1., c.bounds.x + 18., c.bounds.x + 35.] {
                    for offset in [-5., 0., 5.] {
                        let y = divider_y + offset;
                        if !c.content.contains(x, y) {
                            continue;
                        }
                        let hint = c.drop_hint([x, y]).unwrap();
                        assert_eq!(
                            hint.target,
                            DockTarget::Split {
                                group: group.group,
                                edge: Edge::Top,
                            },
                            "{edge:?} divider {index}, offset {offset}"
                        );
                        assert_eq!(hint.bounds.y + hint.bounds.height / 2., divider_y);
                        assert_eq!(c.drop_hint([x, divider_y]).unwrap().target, hint.target);
                    }
                    for (offset, tab_group) in [(-7., index.checked_sub(1)), (7., Some(index))] {
                        if let Some(tab_group) = tab_group {
                            assert!(
                                matches!(c.drop_hint([x, divider_y + offset]).unwrap().target,
                                DockTarget::Tab { group: id, .. } if id == c.groups[tab_group].group)
                            );
                        }
                    }
                }
                // The first/last icon centers still allow insertion on either
                // side of a tab, even in a single-icon group between dividers.
                for icon in &group.icons {
                    for offset in [14., 22.] {
                        assert!(
                            matches!(c.drop_hint([c.bounds.x + 18., icon.bounds.y + offset])
                            .unwrap().target, DockTarget::Tab { group: id, .. } if id == group.group)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn collapsed_divider_targets_respect_scrolling_and_fixed_controls() {
        let layout = DockLayout::default();
        for offset in [0., 1., 8., 32.] {
            let mut c = resolve_column(
                layout.node(4).unwrap(),
                Bounds {
                    x: 5.,
                    y: 12.,
                    width: TILE_SIZE,
                    height: 100.,
                },
            );
            assert_eq!(c.groups[0].divider.y + 0.5, c.bounds.y);
            c.scroll(offset);
            assert_eq!(c.prepend_group_drop_hint([c.bounds.x + 18., c.bounds.y - 3.]).is_some(), offset == 0.);
            for (index, group) in c.groups.iter().enumerate() {
                assert_eq!(group.divider.height, if index == 0 { 0. } else { 1. });
                assert_eq!(group.divider.y + 0.5, c.divider_y(group));
                assert_eq!(group.divider.x, c.content.x + 4.);
                assert_eq!(group.divider.width, c.content.width - 8.);
            }
            let encoded = serde_json::to_value(&c).unwrap();
            assert_eq!(
                encoded["groups"][0]["divider"],
                serde_json::to_value(c.groups[0].divider).unwrap()
            );
            let x = c.bounds.x + 18.;
            assert!(c.drop_hint([x, c.grip.y + c.grip.height / 2.]).is_none());
            for y in (c.content.y as i32)..((c.content.y + c.content.height) as i32) {
                let hint = c.drop_hint([x, y as f32]).unwrap();
                assert!(hint.bounds.height > 0.);
                assert!(hint.bounds.y >= c.content.y);
                assert!(hint.bounds.y + hint.bounds.height <= c.content.y + c.content.height);
            }
            if offset == 8. {
                // A scrolled-away divider must not steal the exposed tile edge.
                assert!(matches!(
                    c.drop_hint([x, c.content.y + 3.]).unwrap().target,
                    DockTarget::Tab { group: 5, .. }
                ));
            }
        }
    }

    #[test]
    fn collapsed_drop_targets_keep_tab_and_group_insertion_distinct() {
        let mut layout = DockLayout::default();
        layout.set_column_collapsed(5, true, VIEW).unwrap();
        let r = geometry(&layout);
        let c = &r.collapsed[0];
        let x = c.bounds.x + c.bounds.width * 0.5;
        let hint = r
            .drop_hint(x, c.groups[0].bounds.y + 14., &[], true)
            .unwrap();
        assert_eq!(
            hint.target,
            DockTarget::Tab {
                group: 5,
                index: Some(0)
            }
        );
        assert!(
            r.drop_hint(x, c.groups[0].bounds.y + 14., &[], false)
                .is_none()
        );
        layout
            .move_panel(VIEW, Panel::Properties, hint.target)
            .unwrap();
        assert_eq!(
            layout.group_panels(5).unwrap(),
            [Panel::Properties, Panel::Brushes]
        );
        assert_eq!(layout.collapsed[0].root, c.id);
        let r = geometry(&layout);
        let c = &r.collapsed[0];
        let hint = c.drop_hint([x, c.groups[1].bounds.y - 2.]).unwrap();
        assert_eq!(
            hint.target,
            DockTarget::Split {
                group: 6,
                edge: Edge::Top
            }
        );
        layout
            .move_panel(VIEW, Panel::Adjustments, hint.target)
            .unwrap();
        layout.validate().unwrap();
        let r = geometry(&layout);
        let c = &r.collapsed[0];
        assert_eq!(c.groups.len(), 3);
        assert_eq!(c.groups[1].icons[0].panel, Panel::Adjustments);
        let hint = c.drop_hint([x, c.empty.y + 2.]).unwrap();
        assert_eq!(
            hint.target,
            DockTarget::Split {
                group: 6,
                edge: Edge::Bottom
            }
        );
        assert!(c.drop_hint([x, c.grip.y + 2.]).is_none());
    }

    #[test]
    fn adding_a_group_to_a_single_group_column_preserves_collapse() {
        let mut layout = DockLayout::default();
        layout.set_column_collapsed(8, true, VIEW).unwrap();
        layout
            .move_panel(
                VIEW,
                Panel::Sizes,
                DockTarget::Split {
                    group: 8,
                    edge: Edge::Top,
                },
            )
            .unwrap();
        layout.validate().unwrap();
        let r = geometry(&layout);
        assert_eq!(r.collapsed.len(), 1);
        assert_eq!(r.collapsed[0].groups.len(), 2);
        assert_eq!(r.collapsed[0].groups[0].icons[0].panel, Panel::Sizes);
        assert_eq!(r.collapsed[0].bounds.width, TILE_SIZE);
    }

    #[test]
    fn collapse_does_not_reset_neighbor_width_during_removal() {
        let mut layout = DockLayout::default();
        let DockNode::Split { axis, .. } = &mut layout.bands[0].root else { panic!() };
        *axis = Axis::Horizontal;
        layout
            .move_panel(
                VIEW,
                Panel::Properties,
                DockTarget::Split {
                    group: 5,
                    edge: Edge::Right,
                },
            )
            .unwrap();
        layout
            .move_panel(
                VIEW,
                Panel::Adjustments,
                DockTarget::Split {
                    group: 5,
                    edge: Edge::Left,
                },
            )
            .unwrap();
        let group = layout.panel_group(Panel::Properties).unwrap();
        layout.set_column_collapsed(group, true, VIEW).unwrap();
        let before = layout.clone();
        let r = geometry(&layout);
        let original = r.groups.iter().find(|g| g.id == 5).unwrap().bounds.width;
        layout.set_panel_visible(Panel::Adjustments, false).unwrap();
        layout.reclaim_removed_columns(&before, &r);
        layout.validate().unwrap();
        let r = geometry(&layout);
        assert!(
            (r.groups.iter().find(|g| g.id == 5).unwrap().bounds.width - original).abs() < 0.01
        );
        assert_eq!(r.collapsed[0].bounds.width, TILE_SIZE);
    }

    #[test]
    fn collapse_is_undoable_without_changing_document_or_tab_state() {
        let mut state = crate::WorkspaceState::default();
        state.layout.select_tab(8, Panel::Properties).unwrap();
        let before = state.clone();
        let mut history = crate::workspace::WorkspaceHistory::default();
        history.begin(&state);
        state.layout.set_column_collapsed(8, true, VIEW).unwrap();
        history.finish(&state);
        let collapsed = state.clone();
        history.undo(&mut state);
        assert_eq!(state, before);
        history.redo(&mut state);
        assert_eq!(state, collapsed);
        let col = &geometry(&state.layout).collapsed[0];
        assert_eq!(col.groups[0].active, Panel::Properties);
        state.layout.select_tab(8, Panel::Adjustments).unwrap();
        assert_eq!(
            geometry(&state.layout).collapsed[0].groups[0].active,
            Panel::Adjustments
        );
        state
            .layout
            .reset_docking(crate::Platform::Gtk)
            .unwrap();
        assert!(state.layout.collapsed.is_empty());
        state.validate().unwrap();
    }

    #[test]
    fn strip_controls_stay_bounded_and_overflow_is_not_a_drop_target() {
        let mut layout = DockLayout::default();
        layout.set_column_collapsed(8, true, VIEW).unwrap();
        for height in [10., 30., 80., 120., 400.] {
            let bounds = Bounds {
                x: 5.,
                y: 12.,
                width: TILE_SIZE,
                height,
            };
            let c = resolve_column(layout.node(8).unwrap(), bounds);
            for b in [c.grip, c.content, c.empty] {
                assert!(b.x >= bounds.x && b.x + b.width <= bounds.x + bounds.width);
                assert!(b.y >= bounds.y && b.y + b.height <= bounds.y + bounds.height);
            }
            for icon in c.groups.iter().flat_map(|g| &g.icons) {
                let point = [icon.bounds.x + 18., icon.bounds.y + 18.];
                if !c.content.contains(point[0], point[1]) {
                    assert!(c.drop_hint(point).is_none());
                }
            }
        }
    }


}
