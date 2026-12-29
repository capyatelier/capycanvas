//! Semantic docking topology. Coordinates are logical UI units, never pixels
//! belonging to the raster document. Earlier bands own shared corners.

use crate::{
    BubbleLayout, PanelConfig, PanelContent, TileStyle, ToolbarControl, ToolbarTile,
    WORKSPACE_SPACING,
};
use serde::{Deserialize, Serialize};

#[path = "column_stacks.rs"]
mod column_stacks;
#[path = "edge_grab.rs"]
mod edge_grab;
pub use edge_grab::{EdgeContact, EdgeGrab, EdgeGrabProgress, EdgeMotion, EdgeTarget, EDGE_GRAB_CATCH_UP_MS, EDGE_GRAB_DISTANCE, quick_menu_edge_grab_at};
pub(crate) use edge_grab::edge_workspace_revision;
#[path = "layout_columns.rs"]
mod columns;
#[path = "notice_placement.rs"]
mod notice_placement;
pub(crate) use notice_placement::uncovered_spans;
pub use notice_placement::NoticePlacement;
pub use column_stacks::{ColumnStack, OpenColumn};
pub use columns::{CollapsedColumn, CollapsedColumnPlacement, CollapsedGroup, ColumnIcon};
pub(crate) use columns::{EdgeOwner, OwnerResize};
#[cfg(test)]
#[path = "layout_tile_group_tests.rs"]
mod tile_group_tests;

pub const TILE_SIZE: f32 = 36.0;
/// Space between standard tiles; `TileStyle::gap` widens it for large tiles.
pub const TILE_GAP: f32 = 2.0;
pub fn tile_corner_radius(width: f32, height: f32) -> f32 {
    width.min(height).max(0.0) / 2.0
}
/// Squircle corner radius of panels, drawers and small-tile toolbars.
pub const SURFACE_RADIUS: f32 = TILE_SIZE / 2.0;
/// Six standard toolbar tiles, including their five gaps.
pub const LAYERS_MIN_WIDTH: f32 = 6.0 * TILE_SIZE + 5.0 * TILE_GAP;
pub const PANEL_CONTENT_INSET: f32 = 8.0;
pub const LAYER_EDGE_INSET: f32 = 6.0;
pub const PANEL_CONTROL_SPACING: f32 = 4.0;
pub const PANEL_GROUP_SPACING: f32 = 6.0;
pub const PANEL_COMPOUND_SPACING: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct PanelControlMetrics {
    pub inset: f32,
    pub control_spacing: f32,
    pub group_spacing: f32,
    pub compound_spacing: f32,
    pub control_height: f32,
    pub slider_height: f32,
    pub field_padding: f32,
    pub label_width_chars: u32,
    pub icon_size: f32,
    pub control_radius: f32,
    pub layer_edge_inset: f32,
    pub disclosure_height: f32,
    pub layer_unit_height: f32,
    pub layer_swipe_action_width: f32,
    pub layer_swipe_threshold: f32,
    pub tab_bar_height: f32,
    pub tab_grip_width: f32,
    pub tab_grip_height: f32,
    pub drawer_layers_min_height: f32,
    pub drawer_filters_min_height: f32,
    pub configuration_width: f32,
    pub panel_shadow_blur: f32,
    pub panel_shadow_offset: f32,
    pub panel_shadow_opacity: f32,
    pub expanded_shadow_blur: f32,
    pub expanded_shadow_offset: f32,
    pub expanded_shadow_opacity: f32,
    pub drop_hint_radius: f32,
    pub drop_hint_alpha: f32,
    pub drop_hint_body_alpha: f32,
    pub drop_hint_border: f32,
    pub switch_knob: f32,
    pub switch_knob_margin: f32,
}
impl PanelControlMetrics {
    pub const fn switch_size(self) -> [f32; 2] {
        [2. * (self.switch_knob + 2. * self.switch_knob_margin), self.control_height]
    }

    pub fn tab_widths(self, label_width: f32) -> [f32; 2] {
        [2. * self.inset + self.icon_size + self.group_spacing + label_width.ceil(), self.tab_bar_height]
    }
}

pub const PANEL_CONTROL_METRICS: PanelControlMetrics = PanelControlMetrics {
    inset: PANEL_CONTENT_INSET,
    control_spacing: PANEL_CONTROL_SPACING,
    group_spacing: PANEL_GROUP_SPACING,
    compound_spacing: PANEL_COMPOUND_SPACING,
    control_height: 26.,
    slider_height: 36.,
    field_padding: 6.,
    label_width_chars: 9,
    icon_size: 16.,
    control_radius: 13.,
    layer_edge_inset: LAYER_EDGE_INSET,
    disclosure_height: crate::LayerDrawerSizing::FOOTER_HEIGHT,
    layer_unit_height: TILE_SIZE,
    layer_swipe_action_width: 72.,
    layer_swipe_threshold: 0.4,
    tab_bar_height: TAB_BAR_HEIGHT,
    tab_grip_width: 20.,
    tab_grip_height: 24.,
    drawer_layers_min_height: 360.,
    drawer_filters_min_height: 440.,
    configuration_width: PANEL_CONFIGURATION_WIDTH,
    panel_shadow_blur: 8.,
    panel_shadow_offset: 2.,
    panel_shadow_opacity: 0.16,
    expanded_shadow_blur: 24.,
    expanded_shadow_offset: 8.,
    expanded_shadow_opacity: 0.4,
    drop_hint_radius: 0.,
    drop_hint_alpha: 0.95,
    drop_hint_body_alpha: 0.25,
    drop_hint_border: 2.,
    switch_knob: 20.,
    switch_knob_margin: 1.,
};

pub const LEGACY_CSS_CORNER_FIT: f32 = 0.54;

pub const fn squircle_radius(css_radius: f32) -> f32 {
    css_radius / LEGACY_CSS_CORNER_FIT
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct FieldMetrics {
    pub dialog_height: f32,
    pub dialog_radius: f32,
    pub fill_opacity: f32,
    pub focus_ring_width: f32,
    pub focus_ring_opacity: f32,
    pub selection_opacity: f32,
    pub caret_width: f32,
    pub error_width: f32,
    pub error_color: [u8; 3],
    pub disabled_opacity: f32,
    pub icon_size: f32,
}

pub const FIELD_METRICS: FieldMetrics = FieldMetrics {
    dialog_height: 34.,
    dialog_radius: 9.,
    fill_opacity: 0.07,
    focus_ring_width: 2.,
    focus_ring_opacity: 0.5,
    selection_opacity: 0.3,
    caret_width: 1.,
    error_width: 1.,
    error_color: [0xee, 0x55, 0x55],
    disabled_opacity: 0.5,
    icon_size: 16.,
};

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct SegmentedMetrics {
    pub well_pad: f32,
    pub well_fill_opacity: f32,
}

pub const SEGMENTED_METRICS: SegmentedMetrics = SegmentedMetrics { well_pad: 4., well_fill_opacity: 0.06 };

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct BoxedListMetrics {
    pub row_height: f32,
    pub separator: f32,
}

pub const BOXED_LIST_METRICS: BoxedListMetrics = BoxedListMetrics { row_height: 56., separator: 1. };
/// Three standard tiles, two gaps, and the tool list's two content insets.
pub const TOOL_PANEL_MIN_WIDTH: f32 = 3.0 * TILE_SIZE + 2.0 * TILE_GAP + 2.0 * PANEL_CONTENT_INSET;
/// Six standard tiles, five gaps, and two content insets.
pub const PANEL_MIN_WIDTH: f32 = 6.0 * TILE_SIZE + 5.0 * TILE_GAP + 2.0 * PANEL_CONTENT_INSET;
/// A single icon/name row; labels may ellipsize at the minimum width.
pub const BRUSH_SETS_MIN_WIDTH: f32 = 104.0;
pub const TAB_BAR_HEIGHT: f32 = TILE_SIZE;
pub const COLUMN_MAX_WIDTH: f32 = 800.;
const PANEL_GRIP_HEIGHT: f32 = 20.0;
const TOOLBAR_GRIP_SIZE: f32 = 20.0;
pub const TOOLBAR_PADDING: f32 = 4.0;
/// The slot a divider takes along a strip of tiles.
pub const TOOLBAR_DIVIDER_SIZE: f32 = 8.0;
/// A divider's line, centred across its strip, for toolbars, column groups and the canvas bar.
pub const DIVIDER_LENGTH: f32 = TILE_SIZE / 2.0;
pub const TOOLBAR_DIVIDER_INSET: f32 = (TILE_SIZE - DIVIDER_LENGTH) / 2.0;
/// Shared gesture distances in logical UI pixels, not preferences.
pub const WORKSPACE_PROXIMITY: f32 = 80.0;
const PANEL_SNAP_DISTANCE: f32 = WORKSPACE_PROXIMITY * 0.5;
const COLUMN_COLLAPSE_DISTANCE: f32 = 3.0 * TILE_SIZE;
const COLUMN_REOPEN_HYSTERESIS: f32 = 50.0;
#[cfg(test)]
const TOOL_TILE_COUNT: usize = crate::TOOLBAR_CONTROLS.len();

// Reserve the trailing grip and one gap between it and the last tile.
fn ribbon_lanes(length: f32, count: usize, along: f32, gap: f32) -> usize {
    let slots = (((length - TOOLBAR_GRIP_SIZE) / (along + gap)).floor() as usize).max(1);
    count.max(1).div_ceil(slots)
}

/// Minimum and preferred along-axis lengths, with optional lane expansion.
/// All nonuniform items use this policy for docking, floats and drawer bodies.
#[derive(Clone, Copy)]
struct ItemSpan {
    min: f32,
    preferred: f32,
    fill: bool,
}
fn toolbar_item_span(
    tile: &ToolbarTile,
    along: f32,
    gap: f32,
    axis: Axis,
    capacity: f32,
) -> ItemSpan {
    let tiles = |count: f32| count * (along + gap) - gap;
    let length = match tile.control {
        ToolbarControl::Divider => TOOLBAR_DIVIDER_SIZE,
        ToolbarControl::BrushSizeSlider | ToolbarControl::BrushStrengthSlider =>
            tiles(4.0) + if tile.slider_style.show_value {
                crate::toolbar_slider_readout_extent(along, axis) - 8.
            } else { 0. },
        ToolbarControl::ToolOptions { .. } => tiles(if axis == Axis::Vertical { 8.0 } else { 16.0 }),
        _ => along,
    }
    .min(capacity);
    let fill = tile.control.options_style().is_some()
        || (tile.control.slider().is_some() && tile.slider_style.expand && axis == Axis::Horizontal);
    ItemSpan {
        min: if tile.control.options_style().is_some() { along.min(capacity) } else { length },
        preferred: length,
        fill,
    }
}
fn collapse_toolbar_dividers(tiles: &mut Vec<ToolbarTile>) {
    tiles.dedup_by(|a, b| {
        a.control == ToolbarControl::Divider && b.control == ToolbarControl::Divider
    });
}
pub(crate) enum ToolbarSplice<'a> {
    Insert(Option<u32>, &'a [ToolbarControl]),
    Remove(u32),
    Place(Option<u32>, ToolbarTile),
}
impl<'a> ToolbarSplice<'a> {
    fn insert(before: Option<u32>, controls: &'a [ToolbarControl]) -> Result<Self, String> {
        if controls.is_empty() { return Err("Select at least one tool".into()); }
        for control in controls { control.validate()?; }
        Ok(Self::Insert(before, controls))
    }
}
pub(crate) fn splice_toolbar(tiles: &mut Vec<ToolbarTile>, next_id: &mut u32, edit: ToolbarSplice<'_>, normalize: bool, limit: Option<usize>) -> Result<(), String> {
    match edit {
        ToolbarSplice::Remove(id) => { let index = tiles.iter().position(|t| t.id == id).ok_or("The tool no longer exists")?; tiles.remove(index); }
        ToolbarSplice::Place(before, tile) => {
            let index = before.map(|id| tiles.iter().position(|t| t.id == id).ok_or("The target tool no longer exists")).transpose()?.unwrap_or(tiles.len());
            tiles.insert(index, tile);
        }
        ToolbarSplice::Insert(before, controls) => {
            let index = before.map(|id| tiles.iter().position(|t| t.id == id).ok_or("The target tool no longer exists")).transpose()?.unwrap_or(tiles.len());
            if limit.is_some_and(|limit| tiles.iter().filter(|t| t.control != ToolbarControl::Divider).count()
                + controls.iter().filter(|c| **c != ToolbarControl::Divider).count() > limit) { return Err("Phone toolbar is full".into()); }
            let end = next_id.checked_add(u32::try_from(controls.len()).map_err(|_| "Too many tools")?).ok_or("Toolbar tile ID space exhausted")?;
            tiles.splice(index..index, controls.iter().zip(*next_id..end).map(|(&control, id)| ToolbarTile::new(id, control)));
            *next_id = end;
        }
    }
    if normalize { collapse_toolbar_dividers(tiles); }
    Ok(())
}
fn toolbar_span(tiles: &[ToolbarTile], along: f32, gap: f32, axis: Axis) -> f32 {
    tiles
        .iter()
        .map(|t| toolbar_item_span(t, along, gap, axis, f32::INFINITY).preferred + gap)
        .sum()
}
fn toolbar_lanes_in(capacity: f32, tiles: &[ToolbarTile], along: f32, gap: f32, axis: Axis) -> usize {
    let (mut lanes, mut used) = (1, 0.0);
    for tile in tiles {
        let size = toolbar_item_span(tile, along, gap, axis, capacity).min;
        if used > 0.0 && used + size > capacity {
            lanes += 1;
            used = 0.0;
        }
        used += size + gap;
    }
    lanes
}
fn toolbar_lanes(length: f32, tiles: &[ToolbarTile], along: f32, gap: f32, axis: Axis) -> usize {
    toolbar_lanes_in((length - TOOLBAR_GRIP_SIZE - gap).max(1.0), tiles, along, gap, axis)
}

/// Rows are shared by floating toolboxes, wider edge bars and drawer bodies.
/// Separators and contextual options occupy an entire row; other items pack
/// left-to-right. Minimum/preferred heights keep short options in the last row.
pub(crate) struct ToolbarRow {
    pub(crate) items: Vec<(usize, f32, f32)>,
    min_height: f32,
    preferred_height: f32,
    full_width: bool,
    fill: bool,
}
const TOOLBAR_SNAP_TOLERANCE: f32 = 1.0 - 1e-3;

fn toolbar_columns(content_width: f32, tile_width: f32, gap: f32) -> usize {
    ((content_width + gap + TOOLBAR_SNAP_TOLERANCE) / (tile_width + gap))
        .floor()
        .max(1.) as usize
}

pub(crate) fn toolbar_rows(width: f32, tiles: &[ToolbarTile], style: TileStyle) -> Vec<ToolbarRow> {
    let [w, h] = style.size();
    let gap = style.gap();
    let columns = toolbar_columns(width, w, gap);
    let mut rows: Vec<ToolbarRow> = Vec::new();
    for (i, tile) in tiles.iter().enumerate() {
        let full_width =
            tile.control == ToolbarControl::Divider || tile.control.options_style().is_some();
        if full_width
            || rows
                .last()
                .is_none_or(|r| r.full_width || r.items.len() >= columns)
        {
            rows.push(ToolbarRow {
                items: Vec::new(),
                min_height: 0.,
                preferred_height: 0.,
                full_width,
                fill: false,
            });
        }
        let row = rows.last_mut().unwrap();
        row.fill |= tile.control.slider().is_some() && tile.slider_style.expand;
        let span = toolbar_item_span(tile, h, gap, Axis::Vertical, f32::INFINITY);
        let preferred = if tile.control.options_style().is_some() {
            8usize.div_ceil(columns) as f32 * (h + gap) - gap
        } else {
            span.preferred
        };
        row.items
            .push((i, if full_width { width } else { w.min(width) }, span.min));
        row.min_height = row.min_height.max(span.min);
        row.preferred_height = row.preferred_height.max(preferred);
    }
    rows
}
fn toolbar_rows_height(rows: &[ToolbarRow], preferred: bool, gap: f32) -> f32 {
    rows.iter()
        .map(|r| {
            if preferred {
                r.preferred_height
            } else {
                r.min_height
            }
        })
        .sum::<f32>()
        + rows.len().saturating_sub(1) as f32 * gap
}
fn lane_positions(pad: f32, span: f32, lanes: usize, tile: f32, gap: f32) -> (f32, f32) {
    let grid = lanes as f32 * (tile + gap) - gap;
    if lanes <= 1 {
        let inset = ((span - grid) * 0.5).floor().max(0.);
        return (pad + inset, tile + gap);
    }
    let step = if span > grid {
        (span - tile) / (lanes - 1) as f32
    } else {
        tile + gap
    };
    (pad, step)
}
fn toolbar_grid_layout(
    width: f32,
    height: f32,
    tiles: &[ToolbarTile],
    standalone: bool,
    style: TileStyle,
) -> TileLayout {
    let gap = style.gap();
    let pad = if standalone { 0. } else { TOOLBAR_PADDING };
    let content_width = (width - pad * 2.).max(1.);
    let content_height =
        (height - pad * 2. - if standalone { TOOLBAR_GRIP_SIZE + gap } else { 0. }).max(0.);
    let rows = toolbar_rows(content_width, tiles, style);
    let fills = rows.iter().filter(|r| r.fill).count();
    let expansion = (content_height - toolbar_rows_height(&rows, true, gap)).max(0.)
        / fills.max(1) as f32;
    let mut spare = (content_height - toolbar_rows_height(&rows, false, gap)).max(0.);
    let columns = toolbar_columns(content_width, style.size()[0], gap);
    let (col_start, col_step) = lane_positions(pad, content_width, columns, style.size()[0], gap);
    let mut bounds = vec![Bounds::default(); tiles.len()];
    let mut insertion = Vec::with_capacity(tiles.len() + 1);
    let mut y = pad;
    for row in rows {
        let growth = (row.preferred_height - row.min_height
            + if row.fill { expansion } else { 0. }).min(spare);
        let row_height = row.min_height + growth;
        spare -= growth;
        for (col, (i, w, h)) in row.items.into_iter().enumerate() {
            let x = if row.full_width {
                pad
            } else {
                (col_start + col as f32 * col_step).round()
            };
            let h = if row.full_width || (tiles[i].control.slider().is_some() && tiles[i].slider_style.expand) {
                row_height
            } else { h };
            let b = Bounds {
                x,
                y: y.min(pad + content_height),
                width: w,
                height: h.min((pad + content_height - y).max(0.)),
            };
            let vertical_flow = row.full_width || columns == 1;
            insertion.push(if vertical_flow {
                Bounds {
                    y: (y - 1.5).max(0.),
                    height: 3.,
                    ..b
                }
            } else {
                Bounds {
                    x: (x - 1.5).max(0.),
                    width: 3.,
                    ..b
                }
            });
            bounds[i] = b;
        }
        y += row_height + gap;
    }
    let mut layout =
        allocated_toolbar_layout(bounds, width, height, Axis::Vertical, standalone, style);
    if let Some(last) = layout.tiles.last() {
        insertion.push(Bounds {
            x: last.x,
            y: (last.y + last.height - 1.5).max(0.),
            width: last.width,
            height: 3.,
        });
    }
    if insertion.is_empty() {
        insertion.push(Bounds {
            x: pad,
            y: pad,
            width: style.size()[0].min(content_width),
            height: 3.,
        });
    }
    layout.insertion = insertion;
    layout
}
/// Intrinsic thickness uses the same rows as final allocation. Dividers must
/// count as whole rows, even inside drawers or a multi-column edge toolbar.
fn toolbar_cross_extent(length: f32, tiles: &[ToolbarTile], style: TileStyle, axis: Axis) -> f32 {
    let [w, h] = style.size();
    let gap = style.gap();
    if axis == Axis::Horizontal {
        return toolbar_lanes(length, tiles, w, gap, axis) as f32 * (h + gap) - gap;
    }
    let (mut best_width, mut best_height) = (w, f32::INFINITY);
    for columns in 1..=tiles.len().max(1) {
        let width = columns as f32 * (w + gap) - gap;
        let height = toolbar_rows_height(&toolbar_rows(width, tiles, style), false, gap)
            + TOOLBAR_GRIP_SIZE
            + gap;
        if height < best_height {
            best_width = width;
            best_height = height;
        }
        if height <= length {
            break;
        }
    }
    best_width
}

/// Shared strip/toolbox allocation for docked, floating and retained drawer
/// toolbars. Uniform horizontal strips keep the ordinary tile-grid fast path.
pub fn toolbar_tile_layout(
    width: f32,
    height: f32,
    axis: Axis,
    tiles: &[ToolbarTile],
    standalone: bool,
    style: TileStyle,
) -> TileLayout {
    if axis == Axis::Vertical {
        return toolbar_grid_layout(width, height, tiles, standalone, style);
    }
    if tiles
        .iter()
        .all(|t| !t.control.is_component() && t.control != ToolbarControl::Divider)
    {
        return tile_layout(width, height, axis, tiles.len(), standalone, style);
    }
    let [along, across] = style.size();
    let gap = style.gap();
    let pad = if standalone { 0.0 } else { TOOLBAR_PADDING };
    let capacity =
        (width - pad * 2.0 - if standalone { TOOLBAR_GRIP_SIZE + gap } else { 0.0 }).max(1.0);
    let spans: Vec<_> = tiles
        .iter()
        .map(|tile| toolbar_item_span(tile, along, gap, axis, capacity))
        .collect();
    let mut rows: Vec<Vec<usize>> = vec![Vec::new()];
    let mut used = 0.0;
    for (i, span) in spans.iter().enumerate() {
        if used > 0.0 && used + span.min > capacity {
            rows.push(Vec::new());
            used = 0.0;
        }
        rows.last_mut().unwrap().push(i);
        used += span.min + gap;
    }
    let (lane_start, lane_step) = lane_positions(pad, (height - pad * 2.0).max(0.0), rows.len(), across, gap);
    let mut bounds = vec![Bounds::default(); tiles.len()];
    for (lane, items) in rows.iter().enumerate() {
        let lane_y = (lane_start + lane as f32 * lane_step).round();
        let shown = |position: usize| tiles[items[position]].control != ToolbarControl::Divider
            || !((position == 0 && lane > 0) || (position + 1 == items.len() && lane + 1 < rows.len()));
        let spare = (capacity - items.iter().enumerate().filter(|&(p, _)| shown(p))
            .map(|(_, &i)| spans[i].min + gap).sum::<f32>() + gap).max(0.);
        let fills = items.iter().filter(|&&i| spans[i].fill).count();
        let share = (spare / fills.max(1) as f32).floor();
        let mut remaining = fills;
        let mut x = pad;
        for (position, &i) in items.iter().enumerate() {
            if !shown(position) {
                bounds[i] = Bounds { x, y: lane_y, width: 0., height: across };
                continue;
            }
            let width = spans[i].min
                + if spans[i].fill {
                    remaining -= 1;
                    if remaining == 0 {
                        spare - share * (fills - 1) as f32
                    } else {
                        share
                    }
                } else {
                    0.
                };
            bounds[i] = Bounds {
                x,
                y: lane_y,
                width,
                height: across,
            };
            x += width + gap;
        }
    }
    allocated_toolbar_layout(bounds, width, height, axis, standalone, style)
}

fn allocated_toolbar_layout(
    bounds: Vec<Bounds>,
    width: f32,
    height: f32,
    axis: Axis,
    standalone: bool,
    style: TileStyle,
) -> TileLayout {
    let horizontal = axis == Axis::Horizontal;
    let line = |b: Bounds, after: bool| {
        if horizontal {
            Bounds {
                x: (b.x + if after { b.width } else { 0.0 } - 1.5).max(0.0),
                y: b.y,
                width: 3.0,
                height: b.height,
            }
        } else {
            Bounds {
                x: b.x,
                y: (b.y + if after { b.height } else { 0.0 } - 1.5).max(0.0),
                width: b.width,
                height: 3.0,
            }
        }
    };
    let mut insertion: Vec<_> = bounds.iter().map(|&b| line(b, false)).collect();
    if let Some(&last) = bounds.last() {
        insertion.push(line(last, true));
    }
    TileLayout {
        tiles: bounds,
        insertion,
        tile_style: style,
        grip: standalone.then_some(if horizontal {
            Bounds {
                x: (width - TOOLBAR_GRIP_SIZE).max(0.0),
                y: 0.0,
                width: TOOLBAR_GRIP_SIZE.min(width),
                height,
            }
        } else {
            Bounds {
                x: 0.0,
                y: (height - TOOLBAR_GRIP_SIZE).max(0.0),
                width,
                height: TOOLBAR_GRIP_SIZE.min(height),
            }
        }),
    }
}

/// Natural height for a padded toolbar body at a measured drawer/panel width.
pub fn toolbar_content_height(width: f32, tiles: &[ToolbarTile], style: TileStyle) -> f32 {
    toolbar_rows_height(&toolbar_rows((width - 2.0 * TOOLBAR_PADDING).max(1.), tiles, style), true, style.gap())
        .max(style.size()[1])
        + 2.0 * TOOLBAR_PADDING
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TileLayout {
    pub tiles: Vec<Bounds>,
    pub grip: Option<Bounds>,
    /// One insertion marker per slot, including append. Same order as tiles.
    pub insertion: Vec<Bounds>,
    pub tile_style: TileStyle,
}

impl TileLayout {
    // Overflow is clipped, not scrolled. Preserve slot indices but never turn a
    // hidden tile into a visible insertion target at the panel edge.
    pub(crate) fn drop_slot(&self, point: [f32; 2], width: f32, height: f32) -> Option<(usize, Bounds)> {
        let clip = Bounds {
            width,
            height,
            ..Bounds::default()
        };
        if !clip.contains(point[0], point[1])
            || self.grip.is_some_and(|b| b.contains(point[0], point[1]))
        {
            return None;
        }
        let distance = |b: Bounds| {
            (point[0] - point[0].clamp(b.x, b.x + b.width)).powi(2)
                + (point[1] - point[1].clamp(b.y, b.y + b.height)).powi(2)
        };
        self.insertion
            .iter()
            .enumerate()
            .filter_map(|(index, line)| {
                if let Some(tile) = self.tiles.get(index).or_else(|| self.tiles.last()).filter(|tile| tile.width > 0. && tile.height > 0.) {
                    tile.intersection(clip)?;
                }
                Some((index, line.intersection(clip)?))
            })
            .min_by(|(_, a), (_, b)| distance(*a).total_cmp(&distance(*b)))
    }
}

/// One tile allocator for native and web strips. Cross-axis resizing
/// adds lanes; standalone ribbons also wrap when their long axis is constrained.
/// Tabbed tools retain their content inset; standalone strips are flush.
pub fn tile_layout(
    width: f32,
    height: f32,
    axis: Axis,
    count: usize,
    standalone: bool,
    style: TileStyle,
) -> TileLayout {
    let horizontal = axis == Axis::Horizontal;
    let [tile_width, tile_height] = style.size();
    let (along_size, cross_size) = if horizontal {
        (tile_width, tile_height)
    } else {
        (tile_height, tile_width)
    };
    let gap = style.gap();
    let cross = if horizontal { height } else { width };
    let padding = if standalone { 0.0 } else { TOOLBAR_PADDING };
    let mut lanes = toolbar_columns(cross - padding * 2.0, cross_size, gap).clamp(1, count.max(1));
    if standalone {
        let length = if horizontal { width } else { height };
        lanes = lanes.max(ribbon_lanes(length, count, along_size, gap));
    }
    let slots = count.max(1).div_ceil(lanes);
    let (lane_start, lane_step) = lane_positions(padding, (cross - padding * 2.0).max(0.0), lanes, cross_size, gap);
    let tiles: Vec<_> = (0..count)
        .map(|i| {
            let (along, across) = if standalone {
                (i % slots, i / slots)
            } else {
                (i / lanes, i % lanes)
            };
            let along = padding + along as f32 * (along_size + gap);
            let across = (lane_start + across as f32 * lane_step).round();
            Bounds {
                x: if horizontal { along } else { across },
                y: if horizontal { across } else { along },
                width: tile_width,
                height: tile_height,
            }
        })
        .collect();
    // The entire trailing strip is a handle, including beside the centered
    // dots. A 20px trailing extent keeps their inset aligned with tab grips.
    let grip = standalone.then_some(if horizontal {
        Bounds {
            x: width - TOOLBAR_GRIP_SIZE,
            y: 0.0,
            width: TOOLBAR_GRIP_SIZE,
            height,
        }
    } else {
        Bounds {
            x: 0.0,
            y: height - TOOLBAR_GRIP_SIZE,
            width,
            height: TOOLBAR_GRIP_SIZE,
        }
    });
    let flow = if (!standalone && lanes > 1) || (standalone && slots == 1) {
        if horizontal {
            Axis::Vertical
        } else {
            Axis::Horizontal
        }
    } else {
        axis
    };
    let line = |b: Bounds, after: bool| {
        let marker = if flow == Axis::Horizontal {
            Bounds {
                x: (b.x + if after { b.width } else { 0.0 } - 1.5).max(0.0),
                y: b.y,
                width: 3.0,
                height: b.height,
            }
        } else {
            Bounds {
                x: b.x,
                y: (b.y + if after { b.height } else { 0.0 } - 1.5).max(0.0),
                width: b.width,
                height: 3.0,
            }
        };
        marker
            .intersection(Bounds {
                width,
                height,
                ..Bounds::default()
            })
            .unwrap_or(marker)
    };
    let mut insertion = tiles.iter().map(|&b| line(b, false)).collect::<Vec<_>>();
    insertion.push(line(
        tiles.last().copied().unwrap_or(Bounds {
            x: padding,
            y: padding,
            width: tile_width.min(width),
            height: tile_height.min(height),
        }),
        !tiles.is_empty(),
    ));
    TileLayout {
        tiles,
        grip,
        insertion,
        tile_style: style,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DividerGive { pub column: u32, pub moving_edge: Edge, pub under: f32 }

#[derive(Clone, Copy, Debug, Default)]
pub struct DividerDrag {
    offset: [f32; 2],
    owner: Option<OwnerResize>,
    give: Option<DividerGive>,
}
impl DividerDrag {
    pub fn give(&self) -> Option<DividerGive> { self.give }
    fn new(pointer: [f32; 2], divider: Bounds) -> Self {
        Self {
            owner: None,
            give: None,
            offset: [
                pointer[0] - divider.x - divider.width * 0.5,
                pointer[1] - divider.y - divider.height * 0.5,
            ],
        }
    }
    fn position(self, pointer: [f32; 2]) -> [f32; 2] {
        [pointer[0] - self.offset[0], pointer[1] - self.offset[1]]
    }
}

fn validate_divider_input(position: [f32; 2], viewport: [f32; 2]) -> Result<(), String> {
    if !viewport.into_iter().all(|v| v.is_finite() && v > 0.) { return Err("Invalid dock size".into()); }
    if !position.into_iter().all(f32::is_finite) { return Err("Invalid divider position".into()); }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TabHit {
    pub group: u32,
    pub index: usize,
    pub bounds: Bounds,
}
#[derive(Clone, Debug, Serialize)]
pub struct DropHint {
    pub target: DockTarget,
    pub bounds: Bounds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Panel {
    Toolbar,
    Commands,
    Brushes,
    BrushSets,
    FilterTypes,
    SculptSets,
    Tools,
    ToolSettings,
    Color,
    Palettes,
    Sizes,
    Layers,
    Adjustments,
    Properties,
    Stats,
    Navigator,
    Proof,
    Histogram,
    Waveform,
    CustomToolbar(u32),
    QuickMenuToolbar(u32),
}

const PANEL_NAMES: [(Panel, &str); 19] = [
    (Panel::Toolbar, "toolbar"),
    (Panel::Commands, "commands"),
    (Panel::Brushes, "brushes"),
    (Panel::BrushSets, "brush_sets"),
    (Panel::FilterTypes, "filter_types"),
    (Panel::SculptSets, "sculpt_sets"),
    (Panel::Tools, "tools"),
    (Panel::ToolSettings, "tool_settings"),
    (Panel::Color, "color"),
    (Panel::Palettes, "palettes"),
    (Panel::Sizes, "sizes"),
    (Panel::Layers, "layers"),
    (Panel::Adjustments, "adjustments"),
    (Panel::Properties, "properties"),
    (Panel::Stats, "stats"),
    (Panel::Navigator, "navigator"),
    (Panel::Proof, "proof"),
    (Panel::Histogram, "histogram"),
    (Panel::Waveform, "waveform"),
];
impl From<Panel> for String {
    fn from(panel: Panel) -> Self {
        match panel {
            Panel::CustomToolbar(id) => format!("toolbar:{id}"),
            Panel::QuickMenuToolbar(id) => format!("quick_menu_toolbar:{id}"),
            _ => PANEL_NAMES.iter().find(|(p, _)| *p == panel).unwrap().1.into(),
        }
    }
}
impl TryFrom<String> for Panel {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        if let Some((panel, _)) = PANEL_NAMES.iter().find(|(_, name)| *name == value) {
            return Ok(*panel);
        }
        let id: u32 = value
            .strip_prefix("toolbar:")
            .and_then(|id| id.parse().ok())
            .filter(|id| *id > 0)
            .ok_or("Unknown panel identity")?;
        if value != format!("toolbar:{id}") {
            return Err("Invalid toolbar identity".into());
        }
        Ok(Self::CustomToolbar(id))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelKind {
    Content,
    Tiles,
}

impl Panel {
    /// Normal starting column width, excluding its divider. Allocation may
    /// raise this to a measured minimum or fit it into a smaller viewport.
    pub fn default_width(self, viewport_width: f32) -> f32 {
        match self {
            Self::BrushSets | Self::SculptSets | Self::FilterTypes => 160.,
            _ if self.kind() == PanelKind::Content => PANEL_MIN_WIDTH
                + if viewport_width >= 1600. { TILE_SIZE + TILE_GAP } else { 0. },
            _ => TILE_SIZE,
        }
    }

    pub fn kind(self) -> PanelKind {
        if matches!(
            self,
            Self::Toolbar | Self::Commands | Self::CustomToolbar(_) | Self::QuickMenuToolbar(_)
        ) {
            PanelKind::Tiles
        } else {
            PanelKind::Content
        }
    }
    pub const ALL: [Self; 19] = [
        Self::Toolbar,
        Self::Commands,
        Self::Brushes,
        Self::ToolSettings,
        Self::Color,
        Self::Palettes,
        Self::Sizes,
        Self::Layers,
        Self::Adjustments,
        Self::Properties,
        Self::Stats,
        Self::Navigator,
        Self::Proof,
        Self::Histogram,
        Self::Waveform,
        Self::BrushSets,
        Self::Tools,
        Self::SculptSets,
        Self::FilterTypes,
    ];
    pub fn canonical_label(self) -> std::sync::Arc<str> {
        self.localized_label(&crate::Localizer::shared(crate::UiLanguage::English))
    }
    pub fn icon(self) -> &'static str {
        match self {
            Self::Toolbar | Self::CustomToolbar(_) | Self::QuickMenuToolbar(_) => "toolbar",
            Self::Commands => "menu",
            Self::Brushes => "tool-set",
            Self::BrushSets => "drawing-tools",
            Self::FilterTypes => "adjustments",
            Self::SculptSets => "sculpt",
            Self::Tools => "brush",
            Self::ToolSettings => "tool-settings",
            Self::Color => "colors",
            Self::Palettes => "palette",
            Self::Sizes => "size",
            Self::Layers => "layers",
            Self::Adjustments => "adjustments",
            Self::Properties => "properties",
            Self::Stats => "stats",
            Self::Navigator => "navigator",
            Self::Proof => "image",
            Self::Histogram => "stats",
            Self::Waveform => "waveform",
        }
    }
}

crate::variants! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Edge {
        Top,
        Bottom,
        Left,
        Right,
    }
}
impl Edge {
    pub fn axis(self) -> Axis {
        match self {
            Self::Top | Self::Bottom => Axis::Vertical,
            Self::Left | Self::Right => Axis::Horizontal,
        }
    }
}

crate::variants! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Axis {
        Horizontal,
        Vertical,
    }
}

impl From<Axis> for contact_gestures::Axis {
    fn from(axis: Axis) -> Self {
        match axis { Axis::Horizontal => Self::Horizontal, Axis::Vertical => Self::Vertical }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DockNode {
    Tabs {
        id: u32,
        #[serde(default, deserialize_with = "crate::lenient::vec")]
        panels: Vec<Panel>,
        active: Panel,
        #[serde(default, deserialize_with = "crate::lenient::or_default")]
        tab_style: crate::TabStyle,
    },
    Split {
        id: u32,
        axis: Axis,
        fraction: f32,
        first: Box<DockNode>,
        second: Box<DockNode>,
    },
}
impl DockNode {
    fn keep_active_tabs(&mut self, current: &DockLayout) {
        match self {
            Self::Tabs { panels, active, .. } => {
                if let Some(shown) = panels.first().and_then(|panel| current.active_panel(*panel)).filter(|shown| panels.contains(shown)) { *active = shown; }
            }
            Self::Split { first, second, .. } => { first.keep_active_tabs(current); second.keep_active_tabs(current); }
        }
    }
    pub(crate) fn group_for(&self, panel: Panel) -> Option<(u32, Panel)> {
        match self {
            Self::Tabs {
                id, panels, active, ..
            } => panels.contains(&panel).then_some((*id, *active)),
            Self::Split { first, second, .. } => {
                first.group_for(panel).or_else(|| second.group_for(panel))
            }
        }
    }
    fn has_content(&self) -> bool {
        match self {
            Self::Tabs { panels, .. } => panels.iter().any(|p| p.kind() == PanelKind::Content),
            Self::Split { first, second, .. } => first.has_content() || second.has_content(),
        }
    }
    pub fn id(&self) -> u32 {
        match self {
            Self::Tabs { id, .. } | Self::Split { id, .. } => *id,
        }
    }
    fn find_mut(&mut self, target: u32) -> Option<&mut Self> {
        if self.id() == target {
            return Some(self);
        }
        match self {
            Self::Split { first, second, .. } => {
                first.find_mut(target).or_else(|| second.find_mut(target))
            }
            _ => None,
        }
    }
    fn find(&self, target: u32) -> Option<&Self> {
        if self.id() == target {
            return Some(self);
        }
        match self {
            Self::Split { first, second, .. } => first.find(target).or_else(|| second.find(target)),
            _ => None,
        }
    }
    fn remove(self, panel: Panel) -> Option<Self> {
        match self {
            Self::Tabs {
                id,
                mut panels,
                mut active,
                tab_style,
            } => {
                panels.retain(|item| *item != panel);
                if panels.is_empty() {
                    return None;
                }
                if active == panel {
                    active = panels[0];
                }
                Some(Self::Tabs {
                    id,
                    panels,
                    active,
                    tab_style,
                })
            }
            Self::Split {
                id,
                axis,
                fraction,
                first,
                second,
            } => match (first.remove(panel), second.remove(panel)) {
                (Some(first), Some(second)) => Some(Self::Split {
                    id,
                    axis,
                    fraction,
                    first: Box::new(first),
                    second: Box::new(second),
                }),
                (first, second) => first.or(second),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DockBand {
    /// Compact toolbar regions share a strip but align independently along it.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::or_default")]
    pub alignment: Option<EdgeAlignment>,
    pub id: u32,
    pub edge: Edge,
    /// Zero selects the responsive content width; positive values retain manual sizes.
    pub extent: f32,
    pub root: DockNode,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FloatingGroup {
    pub root: DockNode,
    pub position: [f32; 2],
    pub width: f32,
    /// Width inherited on tear-off, retained when manually resizing.
    #[serde(default, deserialize_with = "crate::lenient::or_default")]
    pub default_width: Option<f32>,
    /// None sizes to active content; a preserved tear-off size or manual resize
    /// supplies an explicit height.
    #[serde(default, deserialize_with = "crate::lenient::or_default")]
    pub height: Option<f32>,
    /// Default-size cycle and flow direction for a standalone floating toolbar.
    #[serde(default, deserialize_with = "crate::lenient::or_default")]
    pub toolbar_layout: FloatingToolbarLayout,
}

crate::variants! {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum FloatingToolbarLayout {
        #[default]
        Compact,
        Vertical,
        Horizontal,
    }
}
impl FloatingToolbarLayout {
    fn next(self) -> Self {
        match self {
            Self::Compact => Self::Vertical,
            Self::Vertical => Self::Horizontal,
            Self::Horizontal => Self::Compact,
        }
    }
    fn width(self, style: TileStyle, tiles: &[ToolbarTile]) -> f32 {
        match self {
            Self::Compact => style.floating_width(),
            Self::Vertical => style.size()[0],
            Self::Horizontal => {
                let [along, gap] = [style.size()[0], style.gap()];
                toolbar_span(tiles, along, gap, Axis::Horizontal).max(along + gap) + TOOLBAR_GRIP_SIZE
            }
        }
    }
}

/// Native measurements only. Rust owns sizing rules and resulting geometry.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PanelScrollMeasurement {
    /// Controls and padding outside the scrolling content, excluding workspace chrome.
    pub fixed_height: f32,
    /// One complete row (including spacing), or zero for continuous content.
    pub unit_height: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PanelMeasurement {
    pub panel: Panel,
    pub tab_widths: [f32;2],
    /// Natural body height including all scroll content and fixed controls, but
    /// excluding the workspace tab bar/footer grip. Zero means not yet measured.
    pub content_height: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_height: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scroll: Option<PanelScrollMeasurement>,
}
impl PanelMeasurement {
    pub fn minimum_content_height(&self) -> f32 {
        self.minimum_height.unwrap_or_else(|| self.content_height_for_rows(1.))
    }
    fn content_height_for_rows(&self, rows: f32) -> f32 {
        self.scroll.map_or(self.content_height, |m| {
            let unit = if m.unit_height > 0. { m.unit_height } else { TILE_SIZE };
            let minimum_rows = if self.panel == Panel::Palettes { 2. } else { 0. };
            (m.fixed_height + rows.max(minimum_rows) * unit)
                .min(self.content_height.max(m.fixed_height + minimum_rows * unit))
        })
    }
}

#[cfg(test)]
#[path = "floating_drop_tests.rs"]
mod floating_drop_tests;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsPresentation {
    #[default]
    Panels,
    FixedBar,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BarEntry {
    pub id: String,
    pub visible: bool,
}

crate::variants! {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum SettingsBarPosition {
        TopLeft,
        TopCenter,
        TopRight,
        BottomLeft,
        #[default]
        BottomCenter,
        BottomRight,
    }
}

impl SettingsBarPosition {
    pub const fn is_default(&self) -> bool { matches!(self, Self::BottomCenter) }
    pub const fn is_top(self) -> bool { matches!(self, Self::TopLeft | Self::TopCenter | Self::TopRight) }
    pub const fn horizontal(self) -> u8 {
        match self { Self::TopLeft | Self::BottomLeft => 0, Self::TopCenter | Self::BottomCenter => 1, Self::TopRight | Self::BottomRight => 2 }
    }
    pub const fn slug(self) -> &'static str {
        match self {
            Self::TopLeft => "top-left", Self::TopCenter => "top-center", Self::TopRight => "top-right",
            Self::BottomLeft => "bottom-left", Self::BottomCenter => "bottom-center", Self::BottomRight => "bottom-right",
        }
    }
    pub fn localized_label(self, localization: &crate::Localizer) -> std::sync::Arc<str> {
        use crate::MessageId as M;
        localization.text(match self {
            Self::TopLeft => M::WORKSPACE_BAR_POSITION_TOP_LEFT, Self::TopCenter => M::WORKSPACE_BAR_POSITION_TOP_CENTER, Self::TopRight => M::WORKSPACE_BAR_POSITION_TOP_RIGHT,
            Self::BottomLeft => M::WORKSPACE_BAR_POSITION_BOTTOM_LEFT, Self::BottomCenter => M::WORKSPACE_BAR_POSITION_BOTTOM_CENTER, Self::BottomRight => M::WORKSPACE_BAR_POSITION_BOTTOM_RIGHT,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "DecodedDockLayout")]
pub struct DockLayout {
    #[serde(default)]
    pub phone: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone_grid: Option<crate::PhoneGridLayout>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    gallery_placed: bool,
    #[serde(default, skip_serializing_if = "upgrades::none")]
    upgrades: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_presentation: Option<SettingsPresentation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_canvas_upright: Option<bool>,
    #[serde(default)]
    pub header: crate::HeaderLayout,
    #[serde(default)]
    pub canvas_info: crate::CanvasInfoLayout,
    pub canvas_bar: bool,
    #[serde(default = "crate::lenient::default_true", skip_serializing_if = "crate::lenient::is_true")]
    pub tool_settings_bar: bool,
    #[serde(default, skip_serializing_if = "SettingsBarPosition::is_default")]
    pub settings_bar_position: SettingsBarPosition,
    #[serde(skip)]
    pub header_presentation: crate::HeaderPresentation,
    #[serde(default)]
    pub bands: Vec<DockBand>,
    #[serde(default)]
    pub panels: Vec<PanelConfig>,
    #[serde(skip)]
    pub(crate) quick_menu_panels: std::sync::Arc<[PanelConfig]>,
    #[serde(default)]
    pub floating: Vec<FloatingGroup>,
    #[serde(default)]
    pub collapsed: Vec<CollapsedColumn>,
    #[serde(default)]
    pub column_stacks: Vec<ColumnStack>,
    #[serde(skip)]
    pub column_scroll: Vec<(u32, f32)>,
    #[serde(default)]
    pub fit_tab_groups: Vec<u32>,
    #[serde(default)]
    pub fit_height_groups: Vec<u32>,
    #[serde(skip)]
    pub measurements: Vec<PanelMeasurement>,
    #[serde(skip)]
    pub layout_grid: f32,
    #[serde(skip)]
    pub titlebar_insets: [f32; 3],
    #[serde(skip)]
    pub bottom_inset: f32,
    #[serde(default, skip_serializing_if = "BubbleLayout::is_empty")]
    pub bubbles: BubbleLayout,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brush_settings_position: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub bar_settings: std::collections::BTreeMap<String, Vec<BarEntry>>,
    next_tile_id: u32,
    next_id: u32,
}

#[derive(Deserialize)]
struct DecodedDockLayout {
    #[serde(default)]
    phone: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "crate::phone::deserialize_optional_phone_grid")]
    phone_grid: Option<crate::PhoneGridLayout>,
    #[serde(default, deserialize_with = "crate::lenient::or_default")]
    gallery_placed: bool,
    #[serde(default, deserialize_with = "crate::lenient::or_default")]
    upgrades: u32,
    #[serde(default, deserialize_with = "crate::lenient::or_default")]
    settings_presentation: Option<SettingsPresentation>,
    #[serde(default, deserialize_with = "crate::lenient::or_default")]
    keep_canvas_upright: Option<bool>,
    #[serde(default, deserialize_with = "crate::lenient::or_default")]
    header: crate::HeaderLayout,
    #[serde(default, deserialize_with = "crate::lenient::or_default")]
    canvas_info: crate::CanvasInfoLayout,
    canvas_bar: bool,
    #[serde(default = "crate::lenient::default_true", deserialize_with = "crate::lenient::or_true")]
    tool_settings_bar: bool,
    #[serde(default, deserialize_with = "crate::lenient::or_default")]
    settings_bar_position: SettingsBarPosition,
    #[serde(default, deserialize_with = "crate::lenient::vec")]
    bands: Vec<DockBand>,
    #[serde(default, deserialize_with = "crate::lenient::vec")]
    panels: Vec<PanelConfig>,
    #[serde(default, deserialize_with = "crate::lenient::vec")]
    floating: Vec<FloatingGroup>,
    #[serde(default, deserialize_with = "crate::lenient::vec")]
    collapsed: Vec<CollapsedColumn>,
    #[serde(default, deserialize_with = "crate::lenient::vec")]
    column_stacks: Vec<ColumnStack>,
    #[serde(default, deserialize_with = "crate::lenient::vec")]
    fit_tab_groups: Vec<u32>,
    #[serde(default, deserialize_with = "crate::lenient::vec")]
    fit_height_groups: Vec<u32>,
    #[serde(default, deserialize_with = "crate::lenient::fields")]
    bubbles: BubbleLayout,
    #[serde(default, deserialize_with = "crate::lenient::or_default")]
    brush_settings_position: Option<[f32; 2]>,
    #[serde(default, deserialize_with = "crate::lenient::map_of_vecs")]
    bar_settings: std::collections::BTreeMap<String, Vec<BarEntry>>,
    next_tile_id: u32,
    next_id: u32,
}

impl From<DecodedDockLayout> for DockLayout {
    fn from(raw: DecodedDockLayout) -> Self {
        let mut layout = Self {
            phone: raw.phone,
            phone_grid: raw.phone_grid,
            gallery_placed: raw.gallery_placed,
            upgrades: raw.upgrades,
            settings_presentation: raw.settings_presentation,
            keep_canvas_upright: raw.keep_canvas_upright,
            header: raw.header,
            canvas_info: raw.canvas_info,
            canvas_bar: raw.canvas_bar,
            tool_settings_bar: raw.tool_settings_bar,
            settings_bar_position: raw.settings_bar_position,
            header_presentation: Default::default(),
            bands: raw.bands,
            panels: raw.panels,
            quick_menu_panels: std::sync::Arc::from([]),
            floating: raw.floating,
            collapsed: raw.collapsed,
            column_stacks: raw.column_stacks,
            column_scroll: Vec::new(),
            fit_tab_groups: raw.fit_tab_groups,
            fit_height_groups: raw.fit_height_groups,
            measurements: Vec::new(),
            layout_grid: 0.0,
            titlebar_insets: [0.0; 3],
            bottom_inset: 0.0,
            bubbles: raw.bubbles,
            brush_settings_position: raw.brush_settings_position,
            bar_settings: raw.bar_settings,
            next_tile_id: raw.next_tile_id,
            next_id: raw.next_id,
        };
        layout.discard_conflicting_phone_grid();
        layout
    }
}

#[derive(Clone, Debug)]
pub struct LayoutResolveInput<'a> {
    phone_state: crate::PhoneState,
    layout: std::borrow::Cow<'a,DockLayout>,
    zen_mode: bool,
    zen_peek_edge: Option<Edge>,
    cache: Option<crate::panel_measurements::PanelMeasurementCache>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LayoutResolveWire<'a> {
    #[serde(default)]
    phone_state: crate::PhoneState,
    layout: std::borrow::Cow<'a,DockLayout>,
    header_presentation: std::borrow::Cow<'a,crate::HeaderPresentation>,
    column_scroll: std::borrow::Cow<'a,[(u32,f32)]>,
    column_open: Vec<(u32,Option<u32>)>,
    measurements: std::borrow::Cow<'a,[PanelMeasurement]>,
    titlebar_insets: [f32;3],
    bottom_inset: f32,
    #[serde(default)]
    zen_mode: bool,
    zen_peek_edge: Option<Edge>,
    cache: Option<crate::panel_measurements::PanelMeasurementCache>,
}

impl<'a> LayoutResolveInput<'a> {
    pub(crate) fn new(layout:&'a DockLayout,zen_peek_edge:Option<Edge>)->Self {
        Self {layout:std::borrow::Cow::Borrowed(layout),zen_mode:false,zen_peek_edge,cache:None,phone_state:Default::default()}
    }
    pub fn with_layout<'b>(&self, layout: &'b DockLayout) -> LayoutResolveInput<'b> {
        LayoutResolveInput { layout: std::borrow::Cow::Borrowed(layout), phone_state: self.phone_state.clone(),
            zen_mode: self.zen_mode, zen_peek_edge: self.zen_peek_edge, cache: self.cache.clone() }
    }
    pub fn for_divider_drag(&self, viewport: [f32; 2]) -> Self {
        let Some(cache) = self.cache.as_ref().filter(|cache| cache.context.is_some()) else { return self.clone(); };
        let requests = self.resolve(viewport).measurement_requests;
        self.clone().with_cache(cache.freeze_non_analytical(&requests))
    }
    pub(crate) fn take_cache(self) -> Option<crate::panel_measurements::PanelMeasurementCache> {
        self.cache
    }
    pub fn begin_divider_drag(&self, id: u32, position: [f32; 2], viewport: [f32; 2]) -> Result<DividerDrag, String> {
        validate_divider_input(position, viewport)?;
        let geometry = self.resolve(viewport);
        let divider = geometry.dividers.iter().find(|d| d.id == id).ok_or("Unknown divider")?;
        if divider.fixed {
            return Err("Divider is fixed".into());
        }
        let mut drag = DividerDrag::new(position, divider.bounds);
        drag.owner = self.layout.owner_resize(divider, &geometry, position[1]);
        Ok(drag)
    }
    pub fn with_phone(mut self, state: crate::PhoneState) -> Self {
        self.phone_state = state;
        self
    }
    pub fn with_zen(mut self, zen_mode: bool) -> Self {
        self.zen_mode = zen_mode;
        self
    }
    pub fn phone_state(&self) -> crate::PhoneState { self.phone_state.clone() }
    pub fn with_phone_insets(&self, live: crate::PhoneWindowInsets, viewport: [f32; 2]) -> LayoutResolveInput<'_> {
        let mut phone_state = self.phone_state.clone();
        phone_state.apply_window_insets(live, viewport);
        LayoutResolveInput {
            layout: std::borrow::Cow::Borrowed(self.layout.as_ref()),
            phone_state,
            zen_mode: self.zen_mode,
            zen_peek_edge: self.zen_peek_edge,
            cache: self.cache.clone(),
        }
    }
    pub fn phone_presentation(&self, viewport: [f32; 2]) -> Option<crate::PhoneLayout> {
        self.phone_state.resolve(&self.layout, viewport)
    }
    pub fn canvas_fit(&self, viewport: [f32; 2]) -> crate::Fit {
        if !self.zen_mode && self.layout.bands.iter().any(|band| band.alignment.is_none()) && self.phone_presentation(viewport).is_none() {
            crate::Fit::WorkArea
        } else {
            crate::Fit::Screen
        }
    }
    pub fn into_owned(self) -> LayoutResolveInput<'static> {
        LayoutResolveInput { layout: std::borrow::Cow::Owned(self.layout.into_owned()),
            phone_state: self.phone_state, zen_mode: self.zen_mode, zen_peek_edge: self.zen_peek_edge, cache: self.cache }
    }
    pub(crate) fn keeps(&self,group:u32)->bool {
        self.layout.shows_in_zen(group)
            || self.zen_peek_edge.is_some_and(|edge|self.layout.group_edge(group)==Some(edge))
    }
    pub(crate) fn with_cache(mut self,cache:crate::panel_measurements::PanelMeasurementCache)->Self {
        self.cache=Some(cache);self
    }
    fn requests(&self,cache:&crate::panel_measurements::PanelMeasurementCache,result:&ResolvedLayout)->Vec<crate::PanelMeasurementRequest> {
        cache.identities.iter().map(|identity| {
            let width=result.groups.iter().find(|group|group.panels.contains(&identity.panel))
                .map_or_else(||crate::ContentDrawer::column_width(identity.panel,result.viewport[0]),|group|group.bounds.width);
            cache.request(identity,width)
        }).collect()
    }
    pub(crate) fn measured_layout(&self, viewport: [f32; 2]) -> DockLayout {
        let mut layout = self.sized_layout(viewport);
        if let Some(cache) = &self.cache {
            layout.measurements.retain(|measurement| cache.has_report(measurement));
        }
        layout
    }
    pub(crate) fn sized_layout(&self, viewport: [f32; 2]) -> DockLayout {
        let mut layout = self.layout.as_ref().clone();
        if let Some(cache) = self.cache.as_ref().filter(|cache| cache.context.is_some()) {
            layout.layout_grid = cache.context.as_ref().unwrap().layout_grid;
            layout.measurements = cache.project(&cache.identities.iter().map(|identity| cache.request(identity, 0.)).collect::<Vec<_>>());
            let top_inset = self.phone_state.insets[1].max(self.phone_state.safe_area[1]).max(0.0);
            let top = if top_inset > 0.0 { layout.header.size.height() + top_inset } else { crate::HEADER_HEIGHT };
            let requests = self.requests(cache, &layout.workspace_in(viewport[0], viewport[1], top, top_inset, crate::STATUS_HEIGHT));
            layout.measurements = cache.project(&requests);
        }
        layout
    }
    pub fn resolve(&self, viewport: [f32; 2]) -> ResolvedLayout {
        if let Some(phone) = self.phone_presentation(viewport) {
            return ResolvedLayout { viewport, keyboard: phone.keyboard, work_area: phone.work_area,
                phone: Some(phone),
                settings_bar_position: SettingsBarPosition::BottomCenter,
                vector_surfaces: Vec::new(), measurement_requests: Vec::new(), tab_bar_height: TAB_BAR_HEIGHT,
                status: Bounds::default(), groups: Vec::new(), collapsed: Vec::new(), dividers: Vec::new(),
                compact_edges: Vec::new() };
        }
        let top_inset = self.phone_state.insets[1].max(self.phone_state.safe_area[1]).max(0.0);
        let top = if top_inset > 0.0 {
            self.layout.header.size.height() + top_inset
        } else {
            crate::HEADER_HEIGHT
        };
        let mut result = if self.cache.is_some() {
            self.sized_layout(viewport).workspace_in(viewport[0], viewport[1], top, top_inset, crate::STATUS_HEIGHT)
        } else {
            self.layout.workspace_in(viewport[0], viewport[1], top, top_inset, crate::STATUS_HEIGHT)
        };
        if let Some(cache)=&self.cache {
            result.measurement_requests=self.requests(cache,&result).into_iter().filter(|request|request.width>0.).collect();
        }
        for group in &mut result.groups {group.zen_kept=self.keeps(group.id);}
        result.keyboard = self.phone_state.keyboard;
        result
    }
    pub fn panel_measurement_requests(
        &self, viewport: [f32; 2], context: &crate::PanelMetricContext,
    ) -> Result<Vec<crate::PanelMeasurementRequest>, String> {
        let cache = self.cache.as_ref().unwrap_or(&Default::default()).with_context(context.clone())?;
        Ok(LayoutResolveInput::new(&self.layout, self.zen_peek_edge).with_phone(self.phone_state.clone())
            .with_cache(cache).resolve(viewport).measurement_requests)
    }

    pub fn with_panel_measurements(&self,batch:crate::PanelMeasurementBatch)->Result<Self,String> {
        let mut input=self.clone();
        input.cache=Some(input.cache.unwrap_or_default().accept(batch)?);
        Ok(input)
    }

}

impl Default for LayoutResolveInput<'static> {
    fn default() -> Self { Self::from(DockLayout::default()) }
}
impl From<DockLayout> for LayoutResolveInput<'static> {
    fn from(layout: DockLayout) -> Self {
        Self { layout: std::borrow::Cow::Owned(layout), phone_state: Default::default(), zen_mode: false, zen_peek_edge: None, cache: None }
    }
}
impl std::ops::Deref for LayoutResolveInput<'_> {
    type Target = DockLayout;
    fn deref(&self) -> &DockLayout { &self.layout }
}
impl std::ops::DerefMut for LayoutResolveInput<'_> {
    fn deref_mut(&mut self) -> &mut DockLayout { self.layout.to_mut() }
}

impl Serialize for LayoutResolveInput<'_> {
    fn serialize<S:serde::Serializer>(&self,serializer:S)->Result<S::Ok,S::Error> {
        let layout=self.layout.as_ref();
        LayoutResolveWire {
            phone_state: self.phone_state.clone(),
            layout:std::borrow::Cow::Borrowed(layout),
            header_presentation:std::borrow::Cow::Borrowed(&layout.header_presentation),
            column_scroll:std::borrow::Cow::Borrowed(&layout.column_scroll),
            column_open:layout.column_stacks.iter().map(|stack|(stack.column,stack.open_column)).collect(),
            measurements:std::borrow::Cow::Borrowed(&layout.measurements),
            titlebar_insets:layout.titlebar_insets,bottom_inset:layout.bottom_inset,zen_mode:self.zen_mode,zen_peek_edge:self.zen_peek_edge,cache:self.cache.clone(),
        }.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for LayoutResolveInput<'_> {
    fn deserialize<D:serde::Deserializer<'de>>(deserializer:D)->Result<Self,D::Error> {
        let wire=LayoutResolveWire::deserialize(deserializer)?;
        let mut layout=wire.layout.into_owned();
        if wire.column_open.len()!=layout.column_stacks.len()
            || wire.column_open.iter().enumerate().any(|(i,(id,_))|
                wire.column_open[..i].iter().any(|(previous,_)|previous==id)
                    || !layout.column_stacks.iter().any(|stack|stack.column==*id)) {
            return Err(serde::de::Error::custom("Invalid column presentation"));
        }
        for stack in &mut layout.column_stacks {
            stack.open_column=wire.column_open.iter().find(|(id,_)|*id==stack.column).and_then(|(_,open)|*open);
        }
        layout.header_presentation=wire.header_presentation.into_owned();
        layout.column_scroll=wire.column_scroll.into_owned();layout.measurements=wire.measurements.into_owned();
        layout.titlebar_insets=wire.titlebar_insets;layout.bottom_inset=wire.bottom_inset;
        Ok(Self {layout:std::borrow::Cow::Owned(layout),zen_mode:wire.zen_mode,zen_peek_edge:wire.zen_peek_edge,cache:wire.cache,phone_state:wire.phone_state})
    }
}

#[path = "compact_edges.rs"]
mod compact_edges;
pub use compact_edges::EdgeAlignment;

fn initial_tile_id() -> u32 {
    crate::TOOLBAR_CONTROLS.len() as u32 + 1
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DockTarget {
    /// Content-sized toolbar stack aligned at the start, center or end of an edge.
    CompactEdge { edge: Edge, alignment: EdgeAlignment },
    /// Insert a collapsed column, or a panel/tab group as a new column member.
    StackColumn { column: u32, before: bool },
    Float {
        position: [f32; 2],
    },
    /// A new band adjacent to the center; `outer` grants corner priority.
    Edge {
        edge: Edge,
        outer: bool,
    },
    /// Dock alongside the complete sidebar, without splitting one of its panels.
    BesideBand {
        band: u32,
    },
    Tab {
        group: u32,
        /// Insertion slot before removal; absent appends. Supports same-group reorder.
        #[serde(default)]
        index: Option<usize>,
    },
    Split {
        group: u32,
        edge: Edge,
    },
    Tile {
        panel: Panel,
        /// Insert before this stable tile ID; absent appends.
        before: Option<u32>,
    },
    /// Make the moved tool its own group at an existing toolbar separator.
    TileGroup {
        panel: Panel,
        divider: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DockItem {
    Panel { panel: Panel },
    Group { group: u32 },
    Column { column: u32 },
    Tile { panel: Panel, tile: u32 },
}
impl DockItem {
    pub fn move_action(self, target: DockTarget, viewport: [f32; 2]) -> crate::UiAction {
        match self {
            Self::Column { column } => crate::UiAction::MoveColumn {
                column,
                target,
                viewport,
            },
            Self::Panel { panel } => crate::UiAction::MovePanel {
                panel,
                target,
                viewport,
            },
            Self::Group { group } => crate::UiAction::MoveGroup {
                group,
                target,
                viewport,
            },
            Self::Tile { panel, tile } => crate::UiAction::MoveTile {
                panel,
                tile,
                target,
                viewport,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
impl Bounds {
    pub fn snapped(self, scale: f32) -> Self {
        if scale <= 0. { return self; }
        let snap = |v: f32| (v * scale).round() / scale;
        let (x, y) = (snap(self.x), snap(self.y));
        Self { x, y, width: snap(self.x + self.width) - x, height: snap(self.y + self.height) - y }
    }

    pub fn slice(mut self, axis: Axis, start: f32, extent: f32) -> Self {
        if axis == Axis::Horizontal {
            self.x += start;
            self.width = extent;
        } else {
            self.y += start;
            self.height = extent;
        }
        self
    }
    pub fn interpolate_from(self, from: Self, progress: f32) -> Self {
        let p = progress.clamp(0.0, 1.0);
        let mix = |a: f32, b: f32| a + (b - a) * p;
        Self {
            x: mix(from.x, self.x),
            y: mix(from.y, self.y),
            width: mix(from.width, self.width),
            height: mix(from.height, self.height),
        }
    }
    pub fn distance_to(self, point: [f32; 2]) -> f32 {
        (point[0] - point[0].clamp(self.x, self.x + self.width))
            .hypot(point[1] - point[1].clamp(self.y, self.y + self.height))
    }
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }
    pub fn intersection(self, other: Self) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let width = (self.x + self.width).min(other.x + other.width) - x;
        let height = (self.y + self.height).min(other.y + other.height) - y;
        (width > 0.0 && height > 0.0).then_some(Self {
            x,
            y,
            width,
            height,
        })
    }
    fn strip(&mut self, edge: Edge, amount: f32) -> Self {
        let mut out = *self;
        match edge {
            Edge::Left => {
                out.width = amount;
                self.x += amount;
                self.width -= amount;
            }
            Edge::Right => {
                out.width = amount;
                self.width -= amount;
                out.x += self.width;
            }
            Edge::Top => {
                out.height = amount;
                self.y += amount;
                self.height -= amount;
            }
            Edge::Bottom => {
                out.height = amount;
                self.height -= amount;
                out.y += self.height;
            }
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FloatingResizeHandle {
    pub edge: ResizeEdge,
    pub bounds: Bounds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResizeEdge {
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}
impl ResizeEdge {
    pub const HANDLE_HIT: f32 = 6.0;

    pub fn outer_bounds(b: Bounds) -> Bounds {
        Bounds {
            x: b.x - Self::HANDLE_HIT,
            y: b.y - Self::HANDLE_HIT,
            width: b.width + 2.0 * Self::HANDLE_HIT,
            height: b.height + 2.0 * Self::HANDLE_HIT,
        }
    }

    pub fn cursor(self) -> &'static str {
        match self {
            Self::Left | Self::Right => "ew-resize",
            Self::Top | Self::Bottom => "ns-resize",
            Self::TopLeft | Self::BottomRight => "nwse-resize",
            Self::TopRight | Self::BottomLeft => "nesw-resize",
        }
    }
    pub fn handles(b: Bounds, radii: [f32; 4]) -> Vec<FloatingResizeHandle> {
        let (hit, right, bottom) = (Self::HANDLE_HIT, b.x + b.width, b.y + b.height);
        let max_r = b.width.min(b.height).max(0.0) * 0.5;
        let [tl, tr, br, bl] = radii.map(|r| r.clamp(0.0, max_r));
        let t = |r: f32, span: f32| (r * 0.5).min(span * 0.25);
        let (lt, lb, rt, rb) = (t(tl, b.height), t(bl, b.height), t(tr, b.height), t(br, b.height));
        let (tl_x, tr_x, bl_x, br_x) = (t(tl, b.width), t(tr, b.width), t(bl, b.width), t(br, b.width));
        [
            (Self::TopLeft, [b.x - hit, b.y - hit, tl + hit, tl + hit]),
            (Self::TopRight, [right - tr, b.y - hit, tr + hit, tr + hit]),
            (Self::BottomLeft, [b.x - hit, bottom - bl, bl + hit, bl + hit]),
            (Self::BottomRight, [right - br, bottom - br, br + hit, br + hit]),
            (Self::Left, [b.x - hit, b.y + lt, hit, (b.height - lt - lb).max(0.0)]),
            (Self::Right, [right, b.y + rt, hit, (b.height - rt - rb).max(0.0)]),
            (Self::Top, [b.x + tl_x, b.y - hit, (b.width - tl_x - tr_x).max(0.0), hit]),
            (Self::Bottom, [b.x + bl_x, bottom, (b.width - bl_x - br_x).max(0.0), hit]),
        ]
        .into_iter()
        .map(|(edge, [x, y, width, height])| FloatingResizeHandle { edge, bounds: Bounds { x, y, width, height } })
        .collect()
    }

    pub fn resize_bounds(
        self,
        start: Bounds,
        delta: [f32; 2],
        min_size: [f32; 2],
        limits: Bounds,
    ) -> Result<Bounds, String> {
        if !delta.into_iter().all(f32::is_finite)
            || ![start.x, start.y, start.width, start.height, limits.x, limits.y, limits.width, limits.height]
                .into_iter()
                .all(f32::is_finite)
            || start.width <= 0.0
            || start.height <= 0.0
            || limits.width <= 0.0
            || limits.height <= 0.0
        {
            return Err("Invalid floating panel size".into());
        }
        let min_w = min_size[0].min(limits.width).max(1.0);
        let min_h = min_size[1].min(limits.height).max(1.0);
        let max_x = limits.x + limits.width;
        let max_y = limits.y + limits.height;
        let mut left = start.x;
        let mut right = start.x + start.width;
        let mut top = start.y;
        let mut bottom = start.y + start.height;
        if matches!(self, Self::Left | Self::TopLeft | Self::BottomLeft) {
            left = (left + delta[0]).clamp(limits.x, (right - min_w).max(limits.x));
        }
        if matches!(self, Self::Right | Self::TopRight | Self::BottomRight) {
            right = (right + delta[0]).clamp(left + min_w, max_x.max(left + min_w));
        }
        if matches!(self, Self::Top | Self::TopLeft | Self::TopRight) {
            top = (top + delta[1]).clamp(limits.y, (bottom - min_h).max(limits.y));
        }
        if matches!(self, Self::Bottom | Self::BottomLeft | Self::BottomRight) {
            bottom = (bottom + delta[1]).clamp(top + min_h, max_y.max(top + min_h));
        }
        Ok(Bounds { x: left, y: top, width: right - left, height: bottom - top })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroupPlacement {
    pub id: u32,
    pub bounds: Bounds,
    pub corner_radii: [f32; 4],
    pub panels: Vec<Panel>,
    pub tab_presentations: Vec<crate::TabPresentation>,
    pub active: Panel,
    pub axis: Axis,
    pub tabs_visible: bool,
    /// Minimum body content height inside an outer scroller, excluding header and footer.
    pub min_body_height: f32,
    /// Content-local trailing drag strip for a lone built-in panel with no tab.
    pub footer_grip: Option<Bounds>,
    #[serde(default)]
    pub scrolls: bool,
    pub floating: bool,
    pub zen_kept: bool,
    /// Content-local geometry for the current tool ribbon (no host tab inset math).
    pub tiles: Option<TileLayout>,
}
impl GroupPlacement {
    pub fn body(&self) -> Bounds {
        let tabs = if self.tabs_visible { TAB_BAR_HEIGHT } else { 0. };
        Bounds {
            y: self.bounds.y + tabs,
            height: (self.bounds.height - tabs).max(0.),
            ..self.bounds
        }
    }
    /// Presentation-only interpolation; external resize targets follow the panel.
    pub fn interpolate_from(&mut self, from: Bounds, progress: f32) {
        self.bounds = self.bounds.interpolate_from(from, progress);
        if let Some(grip) = &mut self.footer_grip {
            *grip = Bounds { x: 0., y: (self.bounds.height - PANEL_GRIP_HEIGHT).max(0.),
                width: self.bounds.width, height: PANEL_GRIP_HEIGHT.min(self.bounds.height) };
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Divider {
    /// Nothing opens or resizes from this edge; hosts omit the resize affordance.
    pub fixed: bool,
    #[serde(default)]
    pub owner_side: Option<Edge>,
    pub id: u32,
    pub band: bool,
    pub axis: Axis,
    pub bounds: Bounds,
    /// Parent bounds make native drag translation unambiguous.
    pub parent: Bounds,
    pub reversed: bool,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompactEdgeStrip {
    pub edge: Edge,
    pub band: Bounds,
    pub toolbars: Vec<Bounds>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResolvedLayout {
    #[serde(default)]
    pub phone: Option<crate::PhoneLayout>,
    #[serde(default, skip_serializing_if = "SettingsBarPosition::is_default")]
    pub settings_bar_position: SettingsBarPosition,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vector_surfaces: Vec<crate::PanelVectorSurface>,
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    pub measurement_requests: Vec<crate::PanelMeasurementRequest>,
    pub viewport: [f32; 2],
    #[serde(default)]
    pub keyboard: f32,
    pub tab_bar_height: f32,
    /// Unobstructed document fitting area, not the GPU widget allocation.
    pub work_area: Bounds,
    /// HUD strip inside the free area, above any bottom dock.
    pub status: Bounds,
    pub groups: Vec<GroupPlacement>,
    pub collapsed: Vec<CollapsedColumnPlacement>,
    pub dividers: Vec<Divider>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compact_edges: Vec<CompactEdgeStrip>,
}

/// Transient two-column presentation; coordinates of the columns are local to
/// `bounds`. Hosts supply measured content heights and an animation fraction.
/// No saved docking dimensions, neighbor allocations or canvas fit are changed.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct PanelExpansion {
    pub group: u32,
    pub bounds: Bounds,
    pub preview: Bounds,
    pub configuration: Bounds,
    /// Only the first active tab reaches the left edge with the content color.
    /// Other joins meet the darker tab strip and must stay flat.
    pub concave_join: bool,
}
impl PanelExpansion {
    /// One interpolation for opening, closing and changing tabs. Starting from
    /// the last presented placement also makes interrupted animations continuous.
    pub fn interpolate_from(self, from: Self, progress: f32) -> Self {
        Self {
            bounds: self.bounds.interpolate_from(from.bounds, progress),
            preview: self.preview.interpolate_from(from.preview, progress),
            configuration: self
                .configuration
                .interpolate_from(from.configuration, progress),
            ..self
        }
    }
    pub fn contains(self, point: [f32; 2]) -> bool {
        let local = [point[0] - self.bounds.x, point[1] - self.bounds.y];
        self.bounds.contains(point[0], point[1])
            && (self.preview.contains(local[0], local[1])
                || self.configuration.contains(local[0], local[1]))
    }
    pub fn header_contains(self, point: [f32; 2]) -> bool {
        let mut header = self.preview;
        header.x += self.bounds.x;
        header.y += self.bounds.y;
        header.height = self.configuration.y.min(header.height);
        header.contains(point[0], point[1])
    }
}

pub const PANEL_CONFIGURATION_WIDTH: f32 = 380.0;
pub const PANEL_EXPANSION_MS: u32 = 200;

impl DockLayout {
    /// Selects initial/reset geometry, never migrates a saved workspace.
    pub fn for_platform(platform: crate::Platform) -> Self {
        let mut layout = Self::editor_default();
        layout.header = crate::HeaderLayout::for_platform(platform);
        layout
    }

    pub fn editor_default() -> Self {
        use crate::CommandId::*;
        use ToolbarControl::{Color, Divider};
        let command = |command| ToolbarControl::Command { command };
        let tools = [
            command(Pen),
            command(Pencil),
            command(Brush),
            command(Eraser),
            command(Airbrush),
            ToolbarControl::ToolSlot { slot: crate::ToolSlotId::Retouch },
            command(Blend),
            command(Liquify),
            Divider,
            command(Lasso),
            command(AutoSelect),
            command(Fill),
            command(Gradient),
            Divider,
            command(Move),
            command(Figure),
            command(Ruler),
            command(Hand),
            command(Zoom),
            command(Eyedropper),
            Color,
        ];
        let commands = [
            command(NewDocument),
            command(OpenDocument),
            command(SaveDocument),
            Divider,
            command(Undo),
            command(Redo),
            Divider,
            command(ClearLayer),
            command(FillSelection),
            command(ScaleRotate),
            Divider,
            command(FlipHorizontal),
        ];
        let tabs = |id, panels: &[Panel]| DockNode::Tabs {
            id,
            panels: panels.to_vec(),
            active: panels[0],
            tab_style: crate::TabStyle::default(),
        };
        let stack = |id, fraction, first, second| DockNode::Split {
            id,
            axis: Axis::Vertical,
            fraction,
            first: Box::new(first),
            second: Box::new(second),
        };
        let mut layout = Self {
            next_tile_id: 1,
            ..Self::default()
        };
        for (id, controls) in [
            (Panel::Toolbar, tools.as_slice()),
            (Panel::Commands, commands.as_slice()),
        ] {
            let tiles = controls
                .iter()
                .map(|&control| {
                    let id = layout.next_tile_id;
                    layout.next_tile_id += 1;
                    ToolbarTile::new(id, control)
                })
                .collect();
            let config = PanelConfig {
                id,
                hide_tab: false,
                zen: false,
                tile_style: TileStyle::Small,
                content: PanelContent::Toolbar {
                    name: None,
                    tiles,
                },
                icon_override: None,
            };
            if let Some(existing) = layout.panels.iter_mut().find(|p| p.id == id) {
                *existing = config;
            } else {
                layout.panels.push(config);
            }
        }
        // Earlier bands own corners: side columns extend to the bottom while
        // the Commands ribbon occupies only the work area between them.
        layout.bands = vec![
            DockBand {
                alignment: None,
                id: 1,
                edge: Edge::Left,
                extent: TILE_SIZE + WORKSPACE_SPACING,
                root: tabs(2, &[Panel::Toolbar]),
            },
            DockBand {
                alignment: None,
                id: 3,
                edge: Edge::Left,
                extent: 0.,
                root: stack(
                    4,
                    // Tool Set takes Brush size's former space; Settings and
                    // Color retain their shares of the column.
                    0.4592,
                    tabs(6, &[Panel::Brushes]),
                    stack(
                        5,
                        0.1936 / 0.5408,
                        tabs(7, &[Panel::ToolSettings, Panel::Sizes]),
                        tabs(10, &[Panel::Color]),
                    ),
                ),
            },
            DockBand {
                alignment: None,
                id: 11,
                edge: Edge::Right,
                extent: 0.,
                root: stack(
                    12,
                    // Navigator gains five percent of the column from Layers;
                    // Properties keeps its thirty-percent share.
                    0.55,
                    stack(
                        13,
                        5. / 11.,
                        tabs(14, &[Panel::Navigator, Panel::Stats]),
                        tabs(15, &[Panel::Properties, Panel::Adjustments]),
                    ),
                    tabs(16, &[Panel::Layers]),
                ),
            },
            DockBand {
                alignment: None,
                id: 17,
                edge: Edge::Top,
                extent: TILE_SIZE + WORKSPACE_SPACING,
                root: tabs(18, &[Panel::Commands]),
            },
        ];
        layout.next_id = 19;
        layout
    }

    pub(crate) fn keep_active_tabs(&mut self, current: &Self) {
        for root in self.bands.iter_mut().map(|b| &mut b.root).chain(self.floating.iter_mut().map(|f| &mut f.root)) { root.keep_active_tabs(current); }
    }
    pub fn panel_group(&self, panel: Panel) -> Option<u32> {
        self.bands
            .iter()
            .map(|b| &b.root)
            .chain(self.floating.iter().map(|f| &f.root))
            .find_map(|root| root.group_for(panel))
            .map(|(id, _)| id)
    }
    pub(crate) fn reveal_after(&mut self, panel: Panel, anchor: Panel) -> Result<(), String> {
        if self.active_panel(panel) == Some(panel) {
            return Ok(());
        }
        if let Some(group) = self.panel_group(anchor) {
            self.add_panel_to_group(panel, group)?;
            if let Some(DockNode::Tabs { panels, active, .. }) = self.node_mut(group) {
                panels.retain(|p| *p != panel);
                let index = panels.iter().position(|p| *p == anchor).unwrap() + 1;
                panels.insert(index, panel);
                *active = panel;
            }
            Ok(())
        } else if let Some(group) = self.panel_group(panel) {
            self.select_tab(group, panel).map(|_| ())
        } else {
            self.set_panel_visible(panel, true)
        }
    }

    pub fn active_panel(&self, panel: Panel) -> Option<Panel> {
        self.bands
            .iter()
            .map(|b| &b.root)
            .chain(self.floating.iter().map(|f| &f.root))
            .find_map(|root| root.group_for(panel))
            .map(|(_, active)| active)
    }

    pub fn expanded_panel(
        &self,
        viewport: [f32; 2],
        panel: Panel,
        content_heights: [f32; 2],
        progress: f32,
    ) -> Option<PanelExpansion> {
        if !viewport
            .into_iter()
            .chain(content_heights)
            .chain([progress])
            .all(f32::is_finite)
            || viewport[0] < 1.0
            || viewport[1] < 1.0
        {
            return None;
        }
        let edge = self
            .bands
            .iter()
            .find(|b| b.root.group_for(panel).is_some())
            .map(|b| b.edge);
        let resolved = self.resolved(viewport);
        let group = resolved.groups.iter().find(|g| g.panels.contains(&panel))?;
        let docked = group.bounds;
        let gap = crate::WORKSPACE_SPACING;
        let available = Bounds {
            x: gap,
            y: crate::HEADER_HEIGHT,
            width: (viewport[0] - gap * 2.0).max(1.0),
            height: (self.workspace_height(viewport[1]) - crate::HEADER_HEIGHT - gap).max(1.0),
        };
        let preview_width = docked.width.min(available.width * 0.5);
        let config_width = PANEL_CONFIGURATION_WIDTH.min(available.width - preview_width);
        let tab_height = if group.tabs_visible {
            TAB_BAR_HEIGHT
        } else {
            0.0
        };
        let width = preview_width + config_width;
        let height = docked
            .height
            .max(content_heights[0])
            .max(content_heights[1] + tab_height)
            .min(available.height);
        let config_left = edge == Some(Edge::Right)
            || (edge.is_none() && docked.x + docked.width * 0.5 > viewport[0] * 0.5);
        let x = if config_left {
            docked.x + docked.width - width
        } else {
            docked.x
        };
        let end = Bounds {
            x: x.clamp(available.x, available.x + available.width - width),
            y: docked.y.clamp(available.y, available.y + available.height - height),
            width,
            height,
        };
        let p = progress.clamp(0.0, 1.0);
        let mix = |a, b| a + (b - a) * p;
        let bounds = Bounds {
            x: mix(docked.x, end.x),
            y: mix(docked.y, end.y),
            width: mix(docked.width, end.width),
            height: mix(docked.height, end.height),
        };
        let preview_width = mix(docked.width, preview_width);
        let revealed = (bounds.width - preview_width).max(0.0);
        Some(PanelExpansion {
            group: group.id,
            bounds,
            concave_join: config_left
                && group.tabs_visible
                && group.panels.first() == Some(&group.active),
            preview: Bounds {
                x: if config_left { revealed } else { 0.0 },
                y: 0.0,
                width: preview_width,
                height: bounds.height,
            },
            configuration: Bounds {
                x: if config_left {
                    revealed - config_width
                } else {
                    preview_width
                },
                y: tab_height,
                width: config_width,
                height: (bounds.height - tab_height).max(0.0),
            },
        })
    }
}

#[path = "layout_presets.rs"]
mod presets;
pub use presets::WorkspacePreset;
pub(crate) use presets::PAINT_TOOLS_CONTROLS;
#[path = "layout_upgrades.rs"]
mod upgrades;
pub use upgrades::LayoutOrigin;

impl Default for DockLayout {
    fn default() -> Self {
        let tabs = |id, panel| DockNode::Tabs {
            tab_style: crate::TabStyle::default(),
            id,
            panels: vec![panel],
            active: panel,
        };
        Self {
            panels: PanelConfig::defaults(),
            quick_menu_panels: std::sync::Arc::from([]),
            phone: None,
            phone_grid: None,
            gallery_placed: true,
            upgrades: upgrades::CURRENT,
            settings_presentation: None,
            keep_canvas_upright: None,
            header: Default::default(),
            canvas_info: Default::default(),
            canvas_bar: true,
            tool_settings_bar: true,
            settings_bar_position: SettingsBarPosition::BottomCenter,
            header_presentation: Default::default(),
            floating: Vec::new(),
            collapsed: Vec::new(),
            column_stacks: Vec::new(),
            column_scroll: Vec::new(),
            fit_tab_groups: Vec::new(),
            fit_height_groups: Vec::new(),
            measurements: Vec::new(),
            layout_grid: 0.,
            titlebar_insets: [0.0; 3],
            bottom_inset: 0.0,
            bubbles: BubbleLayout::default(),
            brush_settings_position: None,
            bar_settings: std::collections::BTreeMap::new(),
            next_tile_id: initial_tile_id(),
            bands: vec![
                DockBand {
                    alignment: None,
                    id: 3,
                    edge: Edge::Left,
                    extent: 0.,
                    root: DockNode::Split {
                        id: 4,
                        axis: Axis::Vertical,
                        fraction: 0.68,
                        first: Box::new(tabs(5, Panel::Brushes)),
                        second: Box::new(tabs(6, Panel::Sizes)),
                    },
                },
                DockBand {
                    alignment: None,
                    id: 7,
                    edge: Edge::Right,
                    extent: 0.,
                    root: DockNode::Tabs {
                        id: 8,
                        panels: vec![Panel::Layers, Panel::Adjustments, Panel::Properties],
                        active: Panel::Layers,
                        tab_style: crate::TabStyle::default(),
                    },
                },
                DockBand {
                    alignment: None,
                    id: 1,
                    edge: Edge::Top,
                    extent: TILE_SIZE + WORKSPACE_SPACING,
                    root: tabs(2, Panel::Toolbar),
                },
            ],
            next_id: 9,
        }
    }
}

impl DockLayout {
    pub fn starting_layout_candidate(&self, starting: &Self, phone: bool) -> Result<Self, String> {
        let mut candidate = if phone { self.clone() } else { starting.clone() };
        candidate.phone_grid = if phone { starting.phone_grid.clone() } else { self.phone_grid.clone() };
        if phone {
            candidate.keep_canvas_upright = starting.keep_canvas_upright;
        } else {
            candidate.phone = self.phone.clone();
        }
        let desktop: std::collections::BTreeSet<_> = candidate.panels.iter().flat_map(|p| p.tiles()).map(|t| t.id).collect();
        let highest = desktop
            .iter()
            .copied()
            .chain(candidate.phone_grid.iter().flat_map(|g| g.tiles.iter().map(|t| t.id)))
            .max()
            .unwrap_or(0);
        candidate.next_tile_id = self
            .next_tile_id
            .max(starting.next_tile_id)
            .max(highest.checked_add(1).ok_or("Toolbar tile ID space exhausted")?);
        let next = &mut candidate.next_tile_id;
        let mut fresh = || -> Result<u32, String> {
            let id = *next;
            *next = id.checked_add(1).ok_or("Toolbar tile ID space exhausted")?;
            Ok(id)
        };
        for tile in candidate.phone_grid.iter_mut().flat_map(|grid| &mut grid.tiles) {
            if desktop.contains(&tile.id) { tile.id = fresh()?; }
        }
        let released = candidate.phone.iter_mut().filter_map(|phone| phone.as_array_mut()).flatten().filter_map(|tile| tile.get_mut("id"));
        for id in released {
            if id.as_u64().and_then(|id| u32::try_from(id).ok()).is_some_and(|id| desktop.contains(&id)) { *id = fresh()?.into(); }
        }
        candidate.validate()?;
        Ok(candidate)
    }
    pub fn starting_layout_available(&self, starting: &Self, phone: bool) -> bool {
        let Ok(candidate) = self.starting_layout_candidate(starting, phone) else { return false; };
        Self::canonical_for_equality(self) != Self::canonical_for_equality(&candidate)
    }
    pub(crate) fn canonical_for_equality(layout: &Self) -> Self {
        let mut normalized = crate::durable_layout(layout);
        normalized.phone = None;
        normalized.next_tile_id = 0;
        for panel in &mut normalized.panels {
            if let Ok(tiles) = panel.tiles_mut() {
                for tile in tiles {
                    tile.id = 0;
                }
            }
        }
        if let Some(grid) = &mut normalized.phone_grid {
            for tile in &mut grid.tiles {
                tile.id = 0;
            }
        }
        normalized.header.clear_ids();
        normalized.renumber_groups();
        normalized.gallery_placed = false;
        normalized.upgrades = 0;
        normalized.settings_presentation = Some(normalized.settings_presentation());
        normalized.keep_canvas_upright = Some(normalized.keep_canvas_upright());
        normalized
    }
    fn renumber_groups(&mut self) {
        fn number(id: &mut u32, order: &mut std::collections::BTreeMap<u32, u32>) {
            let next = order.len() as u32 + 1;
            *id = *order.entry(*id).or_insert(next);
        }
        fn visit(node: &mut DockNode, order: &mut std::collections::BTreeMap<u32, u32>) {
            match node {
                DockNode::Tabs { id, .. } => number(id, order),
                DockNode::Split { id, first, second, .. } => {
                    number(id, order);
                    visit(first, order);
                    visit(second, order);
                }
            }
        }
        let mut order = std::collections::BTreeMap::new();
        for band in &mut self.bands {
            number(&mut band.id, &mut order);
            visit(&mut band.root, &mut order);
        }
        for floating in &mut self.floating {
            visit(&mut floating.root, &mut order);
        }
        self.collapsed.iter_mut().map(|column| &mut column.root)
            .chain(self.column_stacks.iter_mut().flat_map(|stack| std::iter::once(&mut stack.column).chain(&mut stack.members)))
            .chain(&mut self.fit_tab_groups)
            .chain(&mut self.fit_height_groups)
            .for_each(|id| number(id, &mut order));
        self.fit_tab_groups.sort_unstable();
        self.fit_height_groups.sort_unstable();
        self.next_id = 0;
    }
    pub(crate) fn canonical_for_desktop_equality(layout: &Self) -> Self {
        let mut normalized = Self::canonical_for_equality(layout);
        normalized.phone_grid = None;
        normalized.keep_canvas_upright = None;
        normalized
    }
    pub fn settings_presentation(&self) -> SettingsPresentation {
        self.settings_presentation.unwrap_or(SettingsPresentation::Panels)
    }
    pub fn keep_canvas_upright(&self) -> bool {
        self.keep_canvas_upright.unwrap_or(false)
    }
    pub fn fixed_settings(&self) -> bool {
        self.settings_presentation() == SettingsPresentation::FixedBar
    }
    pub(crate) fn fixed_settings_at(&self, anchor: crate::DrawerAnchor) -> bool {
        matches!(anchor, crate::DrawerAnchor::Phone { .. }) || self.fixed_settings()
    }
    pub fn set_bar_settings(&mut self, key: String, entries: Vec<BarEntry>) {
        self.bar_settings.insert(key, entries);
    }
    pub fn reset_bar_settings(&mut self, key: &str) -> bool {
        self.bar_settings.remove(key).is_some()
    }
    pub fn resolve_settings_defaults(&mut self, preset: crate::WorkspacePreset) {
        if self.settings_presentation.is_none() {
            self.settings_presentation = Some(preset.settings_presentation());
        }
        if self.keep_canvas_upright.is_none() {
            self.keep_canvas_upright = Some(preset.keep_canvas_upright());
        }
    }
    pub fn effective_phone_grid(&self, preset: crate::WorkspacePreset) -> std::borrow::Cow<'_, crate::PhoneGridLayout> {
        match &self.phone_grid {
            Some(grid) => std::borrow::Cow::Borrowed(grid),
            None => std::borrow::Cow::Owned(preset.phone_grid_from(self.next_tile_id)),
        }
    }
    pub fn phone_tool_settings_bar(&self, preset: crate::WorkspacePreset) -> bool {
        self.phone_grid
            .as_ref()
            .map_or_else(|| preset.phone_tool_settings_bar(), |grid| grid.tool_settings_bar)
    }
    fn prepared_phone_grid(&self, preset: crate::WorkspacePreset) -> Result<(crate::PhoneGridLayout, u32), String> {
        if let Some(grid) = &self.phone_grid {
            return Ok((grid.clone(), self.next_tile_id));
        }
        let kinds = preset.phone_grid_tiles();
        let mut next = self.next_tile_id.max(1);
        let mut tiles = Vec::with_capacity(kinds.len());
        for &kind in kinds {
            let id = next;
            next = next.checked_add(1).ok_or("Toolbar tile ID space exhausted")?;
            tiles.push(crate::PhoneGridTile::new(id, kind));
        }
        Ok((
            crate::PhoneGridLayout {
                tiles,
                tool_settings_bar: preset.phone_tool_settings_bar(),
            },
            next,
        ))
    }
    pub fn has_tool(&self, control: ToolbarControl) -> bool {
        self.header.has_tool(control) || self.panels.iter().any(|panel| panel.tiles().iter().any(|tile| tile.control == control))
    }
    fn edit_phone_grid(
        &mut self,
        preset: crate::WorkspacePreset,
        edit: impl FnOnce(&mut crate::PhoneGridLayout, &mut u32) -> Result<bool, String>,
    ) -> Result<(), String> {
        let (mut grid, mut next) = self.prepared_phone_grid(preset)?;
        if edit(&mut grid, &mut next)? {
            self.phone_grid = Some(grid);
            self.next_tile_id = next;
        }
        Ok(())
    }
    pub fn insert_phone_tiles(
        &mut self,
        preset: crate::WorkspacePreset,
        before: Option<u32>,
        kinds: &[crate::PhoneTileKind],
    ) -> Result<(), String> {
        if kinds.is_empty() {
            return Err("Select at least one tool".into());
        }
        for &kind in kinds {
            match kind {
                crate::PhoneTileKind::Menu => {
                    return Err("This tool cannot be placed in the phone toolbar".into());
                }
                crate::PhoneTileKind::Capy => {}
                crate::PhoneTileKind::Control(control) => {
                    control.validate()?;
                    if !crate::phone::tool_allowed(control) {
                        return Err("This tool cannot be placed in the phone toolbar".into());
                    }
                }
            }
        }
        self.edit_phone_grid(preset, |grid, next| {
            let index = before
                .map(|id| grid.tiles.iter().position(|t| t.id == id).ok_or("The target tool no longer exists"))
                .transpose()?
                .unwrap_or(grid.tiles.len());
            if grid.tiles.len() + kinds.len() > crate::PhoneLayout::MAX_TILES {
                return Err("Phone toolbar is full".into());
            }
            let existing_capy = grid.tiles.iter().filter(|t| t.kind == crate::PhoneTileKind::Capy).count();
            let added_capy = kinds.iter().filter(|&&k| k == crate::PhoneTileKind::Capy).count();
            if existing_capy + added_capy > 1 {
                return Err("This tool cannot be placed in the phone toolbar".into());
            }
            let end = next
                .checked_add(u32::try_from(kinds.len()).map_err(|_| "Too many tools")?)
                .ok_or("Toolbar tile ID space exhausted")?;
            let inserted = kinds
                .iter()
                .zip(*next..end)
                .map(|(&kind, id)| crate::PhoneGridTile::new(id, kind));
            grid.tiles.splice(index..index, inserted);
            *next = end;
            Ok(true)
        })
    }
    pub fn insert_phone_tools(
        &mut self,
        preset: crate::WorkspacePreset,
        before: Option<u32>,
        controls: &[ToolbarControl],
    ) -> Result<(), String> {
        let kinds: Vec<_> = controls
            .iter()
            .copied()
            .map(crate::phone::picker_control_to_phone_tile)
            .collect();
        self.insert_phone_tiles(preset, before, &kinds)
    }
    pub fn remove_phone_tool(&mut self, preset: crate::WorkspacePreset, tile: u32) -> Result<(), String> {
        self.edit_phone_grid(preset, |grid, _| {
            let index = grid
                .tiles
                .iter()
                .position(|t| t.id == tile)
                .ok_or("The tool no longer exists")?;
            if !grid.tiles[index].kind.removable() {
                return Err("This tool cannot be removed from the phone toolbar".into());
            }
            grid.tiles.remove(index);
            Ok(true)
        })
    }
    pub fn move_phone_tool(&mut self, preset: crate::WorkspacePreset, tile: u32, before: Option<u32>) -> Result<(), String> {
        self.edit_phone_grid(preset, |grid, _| {
            let source_index = grid
                .tiles
                .iter()
                .position(|t| t.id == tile)
                .ok_or("The tool no longer exists")?;
            let target_index = before
                .map(|id| grid.tiles.iter().position(|t| t.id == id).ok_or("The target tool no longer exists"))
                .transpose()?
                .unwrap_or(grid.tiles.len());
            if target_index == source_index || target_index == source_index + 1 {
                return Ok(false);
            }
            let source = grid.tiles.remove(source_index);
            let insert_at = if target_index > source_index { target_index - 1 } else { target_index };
            grid.tiles.insert(insert_at, source);
            Ok(true)
        })
    }
    pub fn set_phone_tool_settings_bar(&mut self, preset: crate::WorkspacePreset, shown: bool) -> Result<(), String> {
        if self.phone_tool_settings_bar(preset) == shown {
            return Ok(());
        }
        self.edit_phone_grid(preset, |grid, _| {
            grid.tool_settings_bar = shown;
            Ok(true)
        })
    }
    pub fn toggle_phone_tool_settings_bar(&mut self, preset: crate::WorkspacePreset) -> Result<(), String> {
        let next = !self.phone_tool_settings_bar(preset);
        self.set_phone_tool_settings_bar(preset, next)
    }
    pub fn retain_admitted(&mut self) {
        for config in &mut self.panels {
            let panel = config.id;
            match &mut config.content {
                PanelContent::Controls { visible } => {
                    let mut seen = Vec::new();
                    visible.retain(|control| crate::PanelControl::available(panel).contains(control) && !seen.contains(control) && { seen.push(*control); true });
                }
                PanelContent::Toolbar { tiles, .. } => tiles.retain(|tile| tile.control.validate_admission().is_ok()),
            }
        }
        if let Some(grid) = &mut self.phone_grid {
            grid.tiles.retain(|tile| match tile.kind {
                crate::PhoneTileKind::Menu | crate::PhoneTileKind::Capy => true,
                crate::PhoneTileKind::Control(control) => {
                    crate::phone::tool_allowed(control) && control.validate_admission().is_ok()
                }
            });
        }
        self.discard_conflicting_phone_grid();
        self.header.retain_admitted();
        self.bubbles.retain_admitted();
        self.bar_settings.retain(|key, _| !key.starts_with("brush/") || crate::session::brush_bar_key_id(key).is_some());
        if self.brush_settings_position.is_some_and(|p| !p[0].is_finite() || !p[1].is_finite()) {
            self.brush_settings_position = None;
        }
    }
    pub(crate) fn discard_conflicting_phone_grid(&mut self) {
        let Some(grid) = &self.phone_grid else { return };
        if !grid.is_legal() {
            self.phone_grid = None;
            return;
        }
        let mut desktop_tile_ids = std::collections::BTreeSet::new();
        for config in &self.panels {
            for tile in config.tiles() {
                desktop_tile_ids.insert(tile.id);
            }
        }
        let conflicts = grid
            .tiles
            .iter()
            .any(|tile| tile.id >= self.next_tile_id || desktop_tile_ids.contains(&tile.id));
        if conflicts {
            self.phone_grid = None;
        }
    }
    /// Visible panels occur exactly once; hidden panels retain their registry entry.
    /// globally unique IDs, finite dimensions, and valid active tabs/ratios.
    pub fn validate(&self) -> Result<(), String> {
        self.header.validate()?;
        let mut ids = std::collections::BTreeSet::new();
        let mut panels = Vec::new();
        fn node(
            n: &DockNode,
            ids: &mut std::collections::BTreeSet<u32>,
            panels: &mut Vec<Panel>,
            depth: usize,
        ) -> Result<(), String> {
            if depth > 128 || !ids.insert(n.id()) {
                return Err("Invalid workspace node identity or depth".into());
            }
            match n {
                DockNode::Tabs {
                    panels: tabs,
                    active,
                    ..
                } => {
                    if tabs.is_empty() || !tabs.contains(active) {
                        return Err("Invalid workspace tab selection".into());
                    }
                    for panel in tabs {
                        if matches!(panel, Panel::QuickMenuToolbar(_)) {
                            return Err("Quick menu toolbars cannot be docked".into());
                        }
                        if panels.contains(panel) {
                            return Err("Workspace contains duplicate panels".into());
                        }
                        panels.push(*panel);
                    }
                }
                DockNode::Split {
                    fraction,
                    first,
                    second,
                    ..
                } => {
                    if !fraction.is_finite() || *fraction <= 0.0 || *fraction >= 1.0 {
                        return Err("Invalid workspace split ratio".into());
                    }
                    node(first, ids, panels, depth + 1)?;
                    node(second, ids, panels, depth + 1)?;
                }
            }
            Ok(())
        }
        for band in &self.bands {
            if !ids.insert(band.id) || !band.extent.is_finite() || band.extent < 0.0 {
                return Err("Invalid workspace dock band".into());
            }
            if band.alignment.is_some() {
                self.validate_compact_band(band)?;
            }
            node(&band.root, &mut ids, &mut panels, 0)?;
        }
        for floating in &self.floating {
            if !matches!(floating.root, DockNode::Tabs { .. })
                || !floating.position.into_iter().all(f32::is_finite)
                || !floating.width.is_finite()
                || floating.width <= 0.0
                || floating
                    .default_width
                    .is_some_and(|w| !w.is_finite() || w <= 0.0)
                || floating.height.is_some_and(|h| !h.is_finite() || h <= 0.0)
            {
                return Err("Invalid floating panel geometry".into());
            }
            node(&floating.root, &mut ids, &mut panels, 0)?;
        }
        self.validate_columns()?;
        for groups in [&self.fit_tab_groups, &self.fit_height_groups] {
            for (i, group) in groups.iter().enumerate() {
                self.group_panels(*group)?;
                if groups[..i].contains(group) {
                    return Err("Duplicate group sizing identity".into());
                }
            }
        }
        let mut tile_ids = std::collections::BTreeSet::new();
        if let Some(grid) = &self.phone_grid {
            if grid.tiles.len() > crate::PhoneLayout::MAX_TILES {
                return Err("Phone toolbar is full".into());
            }
            let mut menu_count = 0usize;
            let mut capy_count = 0usize;
            for tile in &grid.tiles {
                if tile.id == 0 || !tile_ids.insert(tile.id) {
                    return Err("Invalid phone toolbar tile".into());
                }
                match tile.kind {
                    crate::PhoneTileKind::Menu => menu_count += 1,
                    crate::PhoneTileKind::Capy => capy_count += 1,
                    crate::PhoneTileKind::Control(control) => {
                        if !crate::phone::tool_allowed(control) {
                            return Err("Invalid phone toolbar tile".into());
                        }
                        control
                            .validate_admission()
                            .map_err(crate::WorkspaceValidationError::diagnostic)?;
                    }
                }
            }
            if menu_count != 1 || capy_count > 1 {
                return Err("Invalid phone toolbar tile".into());
            }
        }
        let mut names = std::collections::BTreeSet::new();
        for (index, config) in self.panels.iter().enumerate() {
            if matches!(config.id, Panel::QuickMenuToolbar(_)) {
                return Err("Quick menu toolbars cannot be saved in workspaces".into());
            }
            config.validate()?;
            if self.panels[..index].iter().any(|p| p.id == config.id) {
                return Err("Duplicate panel configuration".into());
            }
            if let Panel::CustomToolbar(id) = config.id
                && (id == 0 || !ids.insert(id))
            {
                return Err("Invalid toolbar identity".into());
            }
            if let Some(name) = config.custom_name()
                && !names.insert(name.to_lowercase())
            {
                return Err("Panel names must be unique".into());
            }
            for tile in config.tiles() {
                if tile.id == 0 || !tile_ids.insert(tile.id) {
                    return Err("Duplicate or invalid toolbar tile identity".into());
                }
            }
            if let Some(index) = panels.iter().position(|id| *id == config.id) {
                panels.remove(index);
            }
        }
        if !panels.is_empty()
            || Panel::ALL
                .iter()
                .filter(|id| id.kind() == PanelKind::Content)
                .any(|id| !self.panels.iter().any(|p| p.id == *id))
        {
            return Err("Workspace panel configuration is incomplete".into());
        }
        if tile_ids.last().is_some_and(|id| self.next_tile_id <= *id) {
            return Err("Invalid toolbar tile ID allocator".into());
        }
        self.bubbles.validate(&mut ids)?;
        if self.brush_settings_position.is_some_and(|p| !p[0].is_finite() || !p[1].is_finite()) {
            return Err("Brush settings position must be finite".into());
        }
        if ids.last().is_some_and(|id| self.next_id <= *id) {
            return Err("Invalid workspace ID allocator".into());
        }
        Ok(())
    }

    pub fn panel_label_icon(&self, panel: Panel, loc: &crate::Localizer) -> (String, &'static str) {
        self.panel(panel).map_or_else(
            |_| (panel.localized_label(loc).to_string(), panel.icon()),
            |config| (config.title_localized(loc), config.icon()),
        )
    }

    pub(crate) fn any_presented_panel(&self, mut predicate: impl FnMut(Panel) -> bool) -> bool {
        fn visit_open(node: &DockNode, predicate: &mut impl FnMut(Panel) -> bool) -> bool {
            match node {
                DockNode::Tabs { panels, .. } => panels.iter().copied().any(predicate),
                DockNode::Split { first, second, .. } => {
                    visit_open(first, predicate) || visit_open(second, predicate)
                }
            }
        }
        fn visit(layout: &DockLayout, node: &DockNode, predicate: &mut impl FnMut(Panel) -> bool) -> bool {
            if layout.is_collapsed(node.id()) {
                return layout
                    .open_stack_column(node.id())
                    .and_then(|open| node.find(open))
                    .is_some_and(|member| visit_open(member, predicate));
            }
            match node {
                DockNode::Tabs { panels, .. } => panels.iter().copied().any(predicate),
                DockNode::Split { first, second, .. } => {
                    visit(layout, first, predicate) || visit(layout, second, predicate)
                }
            }
        }
        self.bands.iter().any(|band| visit(self, &band.root, &mut predicate))
            || self.floating.iter().any(|group| visit(self, &group.root, &mut predicate))
    }

    pub fn panel(&self, id: Panel) -> Result<&PanelConfig, String> {
        if matches!(id, Panel::QuickMenuToolbar(_)) {
            return self
                .quick_menu_panels
                .iter()
                .find(|p| p.id == id)
                .ok_or_else(|| "Unknown panel".into());
        }
        self.panels
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| "Unknown panel".into())
    }
    pub(crate) fn panel_mut(&mut self, id: Panel) -> Result<&mut PanelConfig, String> {
        self.panels
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or_else(|| "Unknown panel".into())
    }
    pub fn shows_in_zen(&self, group: u32) -> bool {
        self.group_panels(group).is_ok_and(|panels| panels.iter().any(|p| self.panel(*p).is_ok_and(|c| c.zen)))
    }
    pub fn group_panels(&self, id: u32) -> Result<&[Panel], String> {
        match self.node(id) {
            Some(DockNode::Tabs { panels, .. }) => Ok(panels),
            _ => Err("Unknown tab group".into()),
        }
    }
    pub fn group_tab_style(&self, group: u32) -> Result<crate::TabStyle, String> {
        match self.node(group) {
            Some(DockNode::Tabs { tab_style, .. }) => Ok(*tab_style),
            _ => Err("Unknown tab group".into()),
        }
    }
    pub(crate) fn set_tab_style(
        &mut self,
        group: u32,
        style: crate::TabStyle,
    ) -> Result<(), String> {
        match self.node_mut(group) {
            Some(DockNode::Tabs { tab_style, .. }) => {
                *tab_style = style;
                Ok(())
            }
            _ => Err("Unknown tab group".into()),
        }
    }

    /// Explicit recovery of a missing built-in; ordinary Reset preserves the registry.
    pub fn restore_builtin_toolbar(
        &mut self,
        panel: Panel,
        group: Option<u32>,
    ) -> Result<(), String> {
        if !matches!(panel, Panel::Toolbar | Panel::Commands) {
            return Err("Choose a built-in toolbar".into());
        }
        let mut next = self.clone();
        if next.panel(panel).is_err() {
            let preset = Self::editor_default();
            let mut config = preset.panel(panel)?.clone();
            let controls: Vec<_> = config.tiles().iter().map(|t| t.control).collect();
            config.content = PanelContent::Toolbar {
                name: None,
                tiles: Vec::new(),
            };
            next.panels.push(config);
            next.insert_tools(panel, None, &controls)?;
        }
        if let Some(group) = group {
            next.add_panel_to_group(panel, group)?;
        } else {
            next.set_panel_visible(panel, true)?;
        }
        next.validate()?;
        *self = next;
        Ok(())
    }

    pub fn add_toolbar(
        &mut self,
        group: Option<u32>,
        name: &str,
        controls: &[ToolbarControl],
    ) -> Result<Panel, String> {
        let name = name.trim();
        self.validate_toolbar_name(name)?;
        if let Some(group) = group {
            self.group_panels(group)?;
        }
        let mut next = self.clone();
        let id = Panel::CustomToolbar(next.allocate()?);
        next.panels.push(PanelConfig {
            id,
            hide_tab: false,
            zen: false,
            tile_style: crate::TileStyle::Small,
            content: PanelContent::Toolbar {
                name: Some(name.into()),
                tiles: Vec::new(),
            },
            icon_override: None,
        });
        if !controls.is_empty() {
            next.insert_tools(id, None, controls)?;
        }
        if let Some(group) = group {
            next.add_panel_to_group(id, group)?;
        } else {
            next.set_panel_visible(id, true)?;
        }
        next.validate()?;
        *self = next;
        Ok(id)
    }

    fn detach(&mut self, panels: &[Panel]) {
        self.detach_column_members(panels);
        self.bands = std::mem::take(&mut self.bands)
            .into_iter()
            .filter_map(|band| {
                let mut root = Some(band.root);
                for panel in panels {
                    root = root?.remove(*panel);
                }
                Some(DockBand {
                    root: root?,
                    ..band
                })
            })
            .collect();
        self.floating = std::mem::take(&mut self.floating)
            .into_iter()
            .filter_map(|mut floating| {
                let was_group =
                    matches!(&floating.root, DockNode::Tabs { panels, .. } if panels.len() > 1);
                let mut root = Some(floating.root);
                for panel in panels {
                    root = root?.remove(*panel);
                }
                floating.root = root?;
                if was_group
                    && let DockNode::Tabs { panels, active, .. } = &floating.root
                    && panels.len() == 1
                    && active.kind() == PanelKind::Tiles
                {
                    let width = self
                        .panel(*active)
                        .expect("validated toolbar")
                        .tile_style
                        .floating_width();
                    floating.width = width;
                    floating.default_width = Some(width);
                    floating.height = None;
                    floating.toolbar_layout = FloatingToolbarLayout::Compact;
                }
                Some(floating)
            })
            .collect();
        let groups = self
            .fit_tab_groups
            .iter()
            .copied()
            .filter(|g| {
                self.group_panels(*g)
                    .is_ok_and(|panels| panels.len() != 1 || panels[0].kind() != PanelKind::Tiles)
            })
            .collect();
        self.fit_tab_groups = groups;
        self.retain_fitted_height_groups();
    }
    fn retain_fitted_height_groups(&mut self) {
        let mut fitted = std::mem::take(&mut self.fit_height_groups);
        fitted.retain(|g| self.group_panels(*g).is_ok());
        self.fit_height_groups = fitted;
    }

    pub fn set_panel_visible(&mut self, panel: Panel, visible: bool) -> Result<(), String> {
        self.panel(panel)?;
        if visible == self.panel_group(panel).is_some() {
            return Ok(());
        }
        if !visible {
            self.detach(&[panel]);
            return Ok(());
        }
        // Newly opened Proof belongs with Color in existing workspaces too;
        // an already placed Proof tab keeps the user's own placement.
        if panel == Panel::Proof
            && let Some(group) = self.panel_group(Panel::Color)
        {
            return self.add_panel_to_group(panel, group);
        }
        let mut next = self.clone();
        let group = next.allocate()?;
        let band = next.allocate()?;
        let edge = match panel {
            Panel::FilterTypes
            | Panel::BrushSets
            | Panel::SculptSets
            | Panel::Tools
            | Panel::Brushes
            | Panel::ToolSettings
            | Panel::Color
            | Panel::Palettes
            | Panel::Sizes => Edge::Left,
            _ if panel.kind() == PanelKind::Tiles => Edge::Top,
            _ => Edge::Right,
        };
        next.bands.push(DockBand {
            alignment: None,
            id: band,
            edge,
            extent: if panel.kind() == PanelKind::Tiles {
                next.panel(panel)?.tile_style.size()[1] + WORKSPACE_SPACING
            } else {
                0.
            },
            root: DockNode::Tabs {
                tab_style: crate::TabStyle::default(),
                id: group,
                panels: vec![panel],
                active: panel,
            },
        });
        next.validate()?;
        *self = next;
        Ok(())
    }

    pub fn add_panel_to_group(&mut self, panel: Panel, group: u32) -> Result<(), String> {
        self.panel(panel)?;
        if self.group_panels(group)?.contains(&panel) {
            return Ok(());
        }
        if matches!(self.group_edge(group), Some(Edge::Top | Edge::Bottom)) {
            return Err("Top and bottom docks only support standalone toolbars".into());
        }
        self.detach(&[panel]);
        let Some(DockNode::Tabs { panels, active, .. }) = self.node_mut(group) else {
            unreachable!()
        };
        panels.push(panel);
        *active = panel;
        let merged = panels.clone();
        for panel in merged {
            self.panel_mut(panel)?.hide_tab = false;
        }
        self.fit_tabs(group);
        Ok(())
    }

    pub fn group_band(&self, group: u32) -> Option<&DockBand> {
        let panel = *self.group_panels(group).ok()?.first()?;
        self.bands.iter().find(|b| b.root.group_for(panel).is_some())
    }

    pub fn group_edge(&self, group: u32) -> Option<Edge> {
        self.group_band(group).map(|b| b.edge)
    }

    pub fn rename_toolbar(&mut self, panel: Panel, name: &str) -> Result<(), String> {
        self.check_toolbar_name(name, Some(panel))?;
        let PanelContent::Toolbar { name: old, .. } = &mut self.panel_mut(panel)?.content else {
            return Err("Built-in panels cannot be renamed".into());
        };
        *old = Some(name.trim().into());
        Ok(())
    }

    pub fn duplicate_toolbar(&mut self, panel: Panel, name: &str) -> Result<Panel, String> {
        let original = self.panel(panel)?.clone();
        if panel.kind() != PanelKind::Tiles {
            return Err("Choose a toolbar".into());
        }
        let id = self.add_toolbar(
            self.panel_group(panel)
                .filter(|g| !matches!(self.group_edge(*g), Some(Edge::Top | Edge::Bottom))),
            name,
            &original
                .tiles()
                .iter()
                .map(|t| t.control)
                .collect::<Vec<_>>(),
        )?;
        let config = self.panel_mut(id)?;
        config.tile_style = original.tile_style;
        for (copy, source) in config.tiles_mut()?.iter_mut().zip(original.tiles()) {
            copy.slider_style = source.slider_style;
        }
        Ok(id)
    }

    pub fn delete_toolbar(&mut self, panel: Panel) -> Result<(), String> {
        self.panel(panel)?;
        if panel.kind() != PanelKind::Tiles {
            return Err("Built-in panels can be hidden, not deleted".into());
        }
        self.detach(&[panel]);
        self.panels.retain(|p| p.id != panel);
        Ok(())
    }

    pub fn insert_tools(
        &mut self,
        panel: Panel,
        before: Option<u32>,
        controls: &[ToolbarControl],
    ) -> Result<(), String> {
        let edit = ToolbarSplice::insert(before, controls)?;
        let mut next_id = self.next_tile_id;
        splice_toolbar(self.panel_mut(panel)?.tiles_mut()?, &mut next_id, edit, true, None)?;
        self.next_tile_id = next_id;
        Ok(())
    }

    pub fn remove_tool(&mut self, panel: Panel, tile: u32) -> Result<(), String> {
        self.remove_tool_raw(panel, tile)?;
        collapse_toolbar_dividers(self.panel_mut(panel)?.tiles_mut()?);
        Ok(())
    }

    // Moves must preserve the destination separator until insertion completes.
    fn remove_tool_raw(&mut self, panel: Panel, tile: u32) -> Result<(), String> {
        let mut next_id = self.next_tile_id;
        splice_toolbar(self.panel_mut(panel)?.tiles_mut()?, &mut next_id, ToolbarSplice::Remove(tile), false, None)
    }

    /// Upgrade existing empty toolbar groups without changing nonempty groups.
    fn move_tile(&mut self, panel: Panel, tile: u32, target: DockTarget) -> Result<(), String> {
        let source = self
            .panel(panel)?
            .tiles()
            .iter()
            .find(|t| t.id == tile)
            .ok_or("The dragged tool no longer exists")?
            .clone();
        if let DockTarget::TileGroup {
            panel: destination,
            divider,
        } = target
        {
            return self.move_tile_group(panel, source, destination, divider);
        }
        let DockTarget::Tile {
            panel: destination,
            before,
        } = target
        else {
            return Err("Drop tools inside a toolbar".into());
        };
        if self.panel(destination)?.id.kind() != PanelKind::Tiles {
            return Err("Drop tools inside a toolbar".into());
        }
        if let Some(id) = before
            && !self.panel(destination)?.tiles().iter().any(|t| t.id == id)
        {
            return Err("The target tool no longer exists".into());
        }
        if panel == destination && before == Some(tile) {
            return Ok(());
        }
        // All fallible lookups are checked before either toolbar changes.
        self.remove_tool_raw(panel, tile)?;
        let mut next_id = self.next_tile_id;
        splice_toolbar(self.panel_mut(destination)?.tiles_mut()?, &mut next_id, ToolbarSplice::Place(before, source), true, None)?;
        if panel != destination {
            collapse_toolbar_dividers(self.panel_mut(panel)?.tiles_mut()?);
        }
        Ok(())
    }

    fn move_tile_group(
        &mut self,
        panel: Panel,
        source: ToolbarTile,
        destination: Panel,
        divider: u32,
    ) -> Result<(), String> {
        if source.control == ToolbarControl::Divider {
            return Err("A separator cannot form a tool group".into());
        }
        let tiles = self.panel(destination)?.tiles();
        let index = tiles
            .iter()
            .position(|t| t.id == divider && t.control == ToolbarControl::Divider)
            .ok_or("The target separator no longer exists")?;
        // A tool already alone on either side is already a separate group.
        // Do not manufacture empty groups or allocate IDs for a no-op drop.
        if panel == destination {
            let alone_before = index > 0
                && tiles[index - 1].id == source.id
                && (index == 1 || tiles[index - 2].control == ToolbarControl::Divider);
            let alone_after = tiles.get(index + 1).is_some_and(|t| t.id == source.id)
                && tiles
                    .get(index + 2)
                    .is_none_or(|t| t.control == ToolbarControl::Divider);
            if alone_before || alone_after {
                return Ok(());
            }
        }
        // Plan after removal and reserve an ID before either toolbar changes.
        // Reuse a following separator (or the toolbar end) when possible.
        let needs_separator = tiles[index + 1..]
            .iter()
            .find(|t| panel != destination || t.id != source.id)
            .is_some_and(|t| t.control != ToolbarControl::Divider);
        let separator_id = self.next_tile_id;
        let next_id = self
            .next_tile_id
            .checked_add(u32::from(needs_separator))
            .ok_or("Toolbar tile ID space exhausted")?;
        self.remove_tool_raw(panel, source.id)?;
        let tiles = self.panel_mut(destination)?.tiles_mut()?;
        let index = tiles.iter().position(|t| t.id == divider).unwrap() + 1;
        tiles.insert(index, source);
        if needs_separator {
            tiles.insert(index + 1, ToolbarTile::new(separator_id, ToolbarControl::Divider));
        }
        collapse_toolbar_dividers(tiles);
        if panel != destination {
            collapse_toolbar_dividers(self.panel_mut(panel)?.tiles_mut()?);
        }
        self.next_tile_id = next_id;
        Ok(())
    }

    /// Restore docking defaults without throwing away customized panels/tools.
    pub fn reset_docking(&mut self, platform: crate::Platform) -> Result<(), String> {
        let mut next = self.clone();
        let defaults = Self::for_platform(platform);
        next.bands = defaults.bands;
        next.floating.clear();
        next.brush_settings_position = None;
        next.bubbles.put_back(|_| true);
        next.collapsed.clear();
        next.column_stacks.clear();
        next.column_scroll.clear();
        next.fit_tab_groups.clear();
        next.fit_height_groups.clear();
        let tools: Vec<_> = self
            .panels
            .iter()
            .filter(|p| p.id.kind() == PanelKind::Tiles)
            .map(|p| p.id)
            .collect();
        // A user may have deleted either built-in toolbar. Reset positions, not
        // the registry, names, tile contents or visibility of deleted toolbars.
        let missing: Vec<_> = Panel::ALL
            .into_iter()
            .filter(|p| p.kind() == PanelKind::Tiles && !tools.contains(p))
            .collect();
        next.detach(&missing);
        // Saved/custom toolbar IDs share the docking allocator. Allocate fresh
        // topology IDs instead of colliding with IDs from an older preset.
        fn reidentify(node: &mut DockNode, next: &mut u32) -> Result<(), String> {
            let id = match node {
                DockNode::Tabs { id, .. } | DockNode::Split { id, .. } => id,
            };
            *id = *next;
            *next = next
                .checked_add(1)
                .ok_or("Workspace identity limit reached")?;
            if let DockNode::Split { first, second, .. } = node {
                reidentify(first, next)?;
                reidentify(second, next)?;
            }
            Ok(())
        }
        for band in &mut next.bands {
            band.id = next.next_id;
            next.next_id = next
                .next_id
                .checked_add(1)
                .ok_or("Workspace identity limit reached")?;
            reidentify(&mut band.root, &mut next.next_id)?;
        }
        for panel in tools {
            next.set_panel_visible(panel, true)?;
        }
        next.validate()?;
        *self = next;
        Ok(())
    }

    pub fn drag_divider(
        &mut self, id: u32, position: [f32; 2], viewport: [f32; 2], drag: &mut DividerDrag,
        original: &DockLayout, resolver: &LayoutResolveInput<'_>,
    ) -> Result<(), String> {
        validate_divider_input(position, viewport)?;
        let resolve = |layout: &DockLayout| resolver.with_layout(layout).resolve(viewport);
        let point = drag.position(position);
        if resolve(self).dividers.iter().find(|d| d.id == id).is_some_and(|d| d.fixed) {
            return Ok(());
        }
        let Some(mut owner) = drag.owner else { return self.resize_workspace(id, point, viewport); };
        drag.give = None;
        for _ in 0..2 {
            if !self.owner_open(owner.owner) {
                if owner.closes(point[0]) { break; }
                owner = self.open_resize_owner(owner, id, viewport, &resolve)?;
                continue;
            }
            if owner.closes(point[0]) {
                owner = self.close_resize_owner(owner, viewport, original, &resolve)?;
            } else {
                owner.caught |= owner.catches(point[0]);
                if owner.caught {
                    let target = owner.width(point[0]);
                    if owner.moved || (target - owner.reopen_width).abs() >= 0.001 {
                        owner.moved = true;
                        self.set_resize_owner_width(owner, target, viewport)?;
                    }
                    let under = owner.min_width - target;
                    drag.give = (under > 0.).then_some(DividerGive {
                        column: owner.owner.root(),
                        moving_edge: owner.moving_edge(),
                        under,
                    });
                }
            }
            break;
        }
        drag.owner = Some(owner);
        Ok(())
    }

    fn set_resize_owner_width(&mut self, owner: OwnerResize, target: f32, viewport: [f32; 2]) -> Result<(), String> {
        let width = target.clamp(owner.min_width, owner.max_width);
        match owner.owner {
            EdgeOwner::Member(member) => {
                self.collapsed.iter_mut().find(|c| c.root == member)
                    .ok_or("Unknown collapsed column")?.expanded_width = width;
            }
            EdgeOwner::Column(column) | EdgeOwner::Stack(column) => {
                let affected = self.column_groups(column);
                self.fit_tab_groups.retain(|g| !affected.contains(g));
                let needs_siblings = self.bands.iter().find(|b| b.root.find(column).is_some())
                    .is_some_and(|b| b.root.id() != column);
                let geometry = needs_siblings.then(|| {
                    let top = if self.header_presentation.height > 0. { self.header_presentation.height } else { crate::HEADER_HEIGHT };
                    let mut unsnapped = self.clone();
                    unsnapped.layout_grid = 0.;
                    unsnapped.resolve_bands(
                        (viewport[0] - WORKSPACE_SPACING * 2.0).max(1.),
                        (self.workspace_height(viewport[1]) - top - WORKSPACE_SPACING).max(1.),
                        &unsnapped.bands, false, viewport[0],
                    )
                });
                let band = self.bands.iter_mut().find(|b| b.root.find(column).is_some()).ok_or("Unknown column")?;
                let extent = match geometry.as_ref() {
                    Some(geometry) => columns::column_width(&mut band.root, column, width, geometry).ok_or("Unknown column")? + WORKSPACE_SPACING,
                    None => width + WORKSPACE_SPACING,
                };
                band.extent = extent.clamp(TILE_SIZE + WORKSPACE_SPACING, COLUMN_MAX_WIDTH);
            }
        }
        Ok(())
    }

    fn resize_owner_width(&self, owner: EdgeOwner, resolve: &impl Fn(&DockLayout) -> ResolvedLayout) -> Option<f32> {
        let geometry = resolve(self);
        match owner {
            EdgeOwner::Member(member) => geometry.collapsed.iter().find_map(|c| c.open.as_ref().filter(|o| o.column == member)).map(|o| o.bounds.width),
            EdgeOwner::Column(column) | EdgeOwner::Stack(column) => self.node(column).and_then(|node| columns::subtree_bounds(node, &geometry)).map(|b| b.width),
        }
    }

    fn open_resize_owner(&mut self, mut owner: OwnerResize, id: u32, viewport: [f32; 2], resolve: &impl Fn(&DockLayout) -> ResolvedLayout) -> Result<OwnerResize, String> {
        match owner.owner {
            EdgeOwner::Column(column) if owner.caught => {
                if let Some(c) = self.collapsed.iter_mut().find(|c| c.root == column) { c.expanded_width = owner.reopen_width; }
                self.set_column_collapsed(column, false, viewport)?;
            }
            EdgeOwner::Column(column) => self.expand_column_for_resize(column, viewport)?,
            EdgeOwner::Member(member) => {
                if owner.caught && let Some(c) = self.collapsed.iter_mut().find(|c| c.root == member) { c.expanded_width = owner.reopen_width; }
                self.column_stack_mut(member).open_column = Some(member);
            }
            EdgeOwner::Stack(stack) => {
                let reach = |c: &CollapsedColumnPlacement| c.bounds.distance_to([c.bounds.x, owner.cross]);
                let member = resolve(self).collapsed.iter().filter(|c| c.stack == stack)
                    .min_by(|a, b| reach(a).total_cmp(&reach(b))).map(|c| c.id).ok_or("The stack has no visible member")?;
                self.column_stack_mut(stack).open_column = Some(member);
            }
        }
        let geometry = resolve(self);
        let divider = geometry.dividers.iter().find(|d| d.id == id).ok_or("Unknown divider")?;
        owner = self.owner_resize(divider, &geometry, owner.cross).ok_or("The opened column has no edge")?.opened_from(owner);
        if !owner.caught { owner.hold = self.resize_owner_width(owner.owner, resolve).ok_or("The opened column is not visible")?; }
        Ok(owner)
    }

    fn close_resize_owner(&mut self, mut owner: OwnerResize, viewport: [f32; 2], original: &DockLayout, resolve: &impl Fn(&DockLayout) -> ResolvedLayout) -> Result<OwnerResize, String> {
        if !owner.caught {
            let mut restored = original.clone();
            restored.adopt_runtime(self);
            restored.column_scroll.clone_from(&self.column_scroll);
            *self = restored;
            return Ok(owner);
        }
        let root = owner.owner.root();
        owner.reopen_width = self.resize_owner_width(owner.owner, resolve).unwrap_or(owner.reopen_width);
        owner.close_at += COLUMN_REOPEN_HYSTERESIS;
        let original = original.collapsed.iter().find(|c| c.root == root).map(|c| c.expanded_width)
            .or_else(|| original.column_width_before_resize(root, viewport));
        match owner.owner {
            EdgeOwner::Member(member) => self.column_stack_mut(member).open_column = None,
            EdgeOwner::Column(column) | EdgeOwner::Stack(column) => self.set_column_collapsed(column, true, viewport)?,
        }
        if let Some(width) = original && let Some(c) = self.collapsed.iter_mut().find(|c| c.root == root) { c.expanded_width = width; }
        Ok(owner)
    }

    pub fn resize_workspace(
        &mut self,
        id: u32,
        position: [f32; 2],
        viewport: [f32; 2],
    ) -> Result<(), String> {
        if !viewport.into_iter().all(|v|v.is_finite() && v>0.) {return Err("Invalid dock size".into());}
        let top=if self.header_presentation.height>0. {self.header_presentation.height} else {crate::HEADER_HEIGHT};
        self.resize_available(
            id,
            [
                position[0] - WORKSPACE_SPACING,
                position[1] - top,
            ],
            [
                (viewport[0] - WORKSPACE_SPACING * 2.0).max(1.),
                (self.workspace_height(viewport[1]) - top - WORKSPACE_SPACING).max(1.),
            ],
            viewport[0],
        )
    }
    pub fn free_area(&self, viewport: [f32; 2]) -> Bounds {
        let top = self.header_presentation.height.max(crate::HEADER_HEIGHT);
        Bounds {
            x: WORKSPACE_SPACING,
            y: top,
            width: viewport[0] - WORKSPACE_SPACING * 2.0,
            height: (self.workspace_height(viewport[1]) - top - WORKSPACE_SPACING).max(1.0),
        }
    }
    pub(crate) fn allocate(&mut self) -> Result<u32, String> {
        let id = self.next_id;
        self.next_id = id.checked_add(1).ok_or("Workspace ID space exhausted")?;
        Ok(id)
    }
    pub(crate) fn node(&self, id: u32) -> Option<&DockNode> {
        self.bands
            .iter()
            .map(|b| &b.root)
            .chain(self.floating.iter().map(|f| &f.root))
            .find_map(|root| root.find(id))
    }
    fn node_mut(&mut self, id: u32) -> Option<&mut DockNode> {
        self.bands
            .iter_mut()
            .map(|b| &mut b.root)
            .chain(self.floating.iter_mut().map(|f| &mut f.root))
            .find_map(|root| root.find_mut(id))
    }
    fn fit_tabs(&mut self, group: u32) {
        if !self.fit_tab_groups.contains(&group) {
            self.fit_tab_groups.push(group);
        }
        if let Some(f) = self.floating.iter_mut().find(|f| f.root.id() == group) {
            f.height = None;
        }
    }
    fn fitted_height(&self, node: &DockNode, width: f32) -> Option<f32> {
        if let DockNode::Split {
            axis,
            fraction,
            first,
            second,
            ..
        } = node
        {
            let child_width = if *axis == Axis::Horizontal { (width - WORKSPACE_SPACING).max(0.) } else { width };
            let first = self.fitted_height(first, child_width * if *axis == Axis::Horizontal { *fraction } else { 1. })?;
            let second = self.fitted_height(second, child_width * if *axis == Axis::Horizontal { 1. - fraction } else { 1. })?;
            return Some(if *axis == Axis::Vertical {
                first + second + WORKSPACE_SPACING
            } else {
                first.max(second)
            });
        }
        let DockNode::Tabs {
            id, panels, active, ..
        } = node
        else {
            return None;
        };
        if !self.fit_height_groups.contains(id) {
            return None;
        }
        if panels.len() == 1 && active.kind() == PanelKind::Tiles {
            let config = self.panel(*active).ok()?;
            let gap = config.tile_style.gap();
            return Some(toolbar_rows_height(&toolbar_rows(width, config.tiles(), config.tile_style), true, gap)
                + TOOLBAR_GRIP_SIZE + gap);
        }
        // Fitting belongs to the group, not the selected page. Reserve enough
        // room for its pages so switching tabs never moves adjacent dividers.
        let content = self.group_content_height(panels)?;
        let grip = panels.len() == 1 && self.panel(*active).is_ok_and(|p| p.hide_tab);
        Some(content + if grip { PANEL_GRIP_HEIGHT } else { TAB_BAR_HEIGHT })
    }
    fn group_content_height(&self, panels: &[Panel]) -> Option<f32> {
        self.measurements
            .iter()
            .filter(|m| panels.contains(&m.panel))
            .map(|m| m.content_height_for_rows(4.))
            .filter(|h| *h > 0.0)
            .reduce(f32::max)
    }
    pub(crate) fn column_min_width(&self, node: &DockNode, height: f32) -> f32 {
        node_width(node, self, DockLayout::group_min_width)
            .max(ribbon_cross_width(node, Axis::Vertical, height, self, false, RibbonWidthMode::Min))
            .max(TILE_SIZE)
    }
    pub(crate) fn column_resize_min_width(&self, node: &DockNode, height: f32) -> f32 {
        node_width(node, self, DockLayout::group_min_width)
            .max(ribbon_cross_width(node, Axis::Vertical, height, self, false, RibbonWidthMode::ResizeFloor))
            .max(TILE_SIZE)
    }
    pub(crate) fn panel_scrolls(&self, panel: Panel, body_height: f32) -> bool {
        panel.kind() == PanelKind::Content
            && self.measurements.iter().find(|m| m.panel == panel && m.content_height > 0.)
                .is_none_or(|m| m.scroll.is_some() && m.content_height > body_height + 0.5)
    }
    pub(crate) fn group_min_body_height(&self, panels: &[Panel]) -> f32 {
        self.measurements.iter()
            .filter(|m| panels.contains(&m.panel) && m.content_height > 0.)
            .map(PanelMeasurement::minimum_content_height)
            .reduce(f32::max).unwrap_or(TILE_SIZE)
    }
    fn floating_min_height(&self, node: &DockNode) -> f32 {
        let DockNode::Tabs { panels, active, .. } = node else { unreachable!() };
        if panels.len() == 1 && active.kind() == PanelKind::Tiles { return TILE_SIZE; }
        let chrome = if panels.len() == 1 && self.panel(*active).is_ok_and(|p| p.hide_tab) {
            PANEL_GRIP_HEIGHT
        } else { TAB_BAR_HEIGHT };
        chrome + self.measurements.iter()
            .filter(|m| panels.contains(&m.panel) && m.content_height > 0.)
            .map(|m| if m.scroll.is_some() { m.minimum_content_height() } else { m.content_height.min(TILE_SIZE) })
            .reduce(f32::max).unwrap_or(TILE_SIZE)
    }
    fn fitted_split(&self, first: &DockNode, second: &DockNode, usable: f32, width: f32) -> Option<f32> {
        let (height, sibling, leading) = match self.fitted_height(first, width) {
            Some(height) => (height, second, true),
            None => (self.fitted_height(second, width)?, first, false),
        };
        let own = if leading { first } else { second };
        let [floor, minimum, _] = stacked_heights(own, self);
        let [sibling_floor, sibling_minimum, sibling_ideal] = stacked_heights(sibling, self);
        let size = if minimum + sibling_minimum <= usable {
            height.min(usable - sibling_ideal).clamp(minimum, usable - sibling_minimum)
        } else {
            split_size(usable, minimum / (minimum + sibling_minimum), floor, sibling_floor)
        };
        Some(if leading { size } else { usable - size })
    }
    fn tab_width(&self, group: u32) -> f32 {
        if !self.fit_tab_groups.contains(&group) {
            return 0.0;
        }
        self.group_panels(group)
            .map(|panels| {
                if let [panel] = panels
                    && (panel.kind() == PanelKind::Tiles
                        || self.panel(*panel).is_ok_and(|p| p.hide_tab))
                {
                    return 0.0;
                }
                panels
                    .iter()
                    .map(|p| {
                        self.measurements
                            .iter()
                            .find(|m| m.panel == *p)
                            .map_or(0.0, |m| {
                                let style=self.group_tab_style(group).unwrap();
                                if style==crate::TabStyle::Automatic {m.tab_widths[0]}
                                else {self.tab_presentation(*p).width(m.tab_widths,PANEL_CONTROL_METRICS)}
                            })
                    })
                    .sum::<f32>()
                    + PANEL_CONTROL_METRICS.tab_grip_width
                    + TILE_GAP * panels.len().saturating_sub(1) as f32
            })
            .unwrap_or(0.0)
    }

    pub(crate) fn panel_min_width(panel: Panel) -> f32 {
        match panel {
            Panel::Layers => LAYERS_MIN_WIDTH,
            Panel::BrushSets | Panel::SculptSets | Panel::FilterTypes => BRUSH_SETS_MIN_WIDTH,
            Panel::Tools | Panel::Brushes => TOOL_PANEL_MIN_WIDTH,
            Panel::ToolSettings | Panel::Palettes | Panel::Histogram | Panel::Waveform
            | Panel::Properties | Panel::Adjustments | Panel::Proof => PANEL_MIN_WIDTH,
            Panel::Navigator => 192.0,
            Panel::Color => 4.0 * TILE_SIZE,
            Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_) | Panel::QuickMenuToolbar(_) | Panel::Sizes | Panel::Stats => 0.0,
        }
    }

    pub(crate) fn group_min_width(&self, group: u32) -> f32 {
        self.group_panels(group).map_or(0.0, |panels| {
            panels
                .iter()
                .map(|&p| Self::panel_min_width(p))
                .fold(0.0, f32::max)
        })
    }

    fn group_preferred_width(&self, group: u32) -> f32 {
        self.group_min_width(group).max(self.tab_width(group))
    }

    fn group_default_width(&self, group: u32, viewport_width: f32) -> f32 {
        self.group_panels(group).map_or(0., |panels| panels.iter()
            .map(|p| p.default_width(viewport_width)).fold(self.group_preferred_width(group), f32::max))
    }

    pub fn move_panel(
        &mut self,
        viewport: [f32; 2],
        panel: Panel,
        target: DockTarget,
    ) -> Result<(), String> {
        self.move_item(viewport, DockItem::Panel { panel }, target)
    }

    /// Both individual tabs and whole groups use one transactional move path.
    /// Group moves preserve tab order, active tab and the group's identity.
    /// Moves preserve each panel's tab visibility preference, including merges.
    pub fn move_item(
        &mut self,
        viewport: [f32; 2],
        item: DockItem,
        target: DockTarget,
    ) -> Result<(), String> {
        if !viewport.into_iter().all(|v| v.is_finite() && v > 0.0) {
            return Err("Invalid workspace size".into());
        }
        if let DockItem::Tile { panel, tile } = item {
            return self.move_tile(panel, tile, target);
        }
        if let DockItem::Column { column } = item {
            return self.move_column(viewport, column, target);
        }
        if matches!(
            target,
            DockTarget::Tile { .. } | DockTarget::TileGroup { .. }
        ) {
            return Err("Only tools can be dropped inside a toolbar".into());
        }
        if let DockTarget::Split { group, .. } = target
            && self.floating.iter().any(|f| f.root.id() == group)
        {
            return Err("Floating groups accept tabs, not docking splits".into());
        }
        if let DockTarget::Float { position } = target
            && !position.into_iter().all(f32::is_finite)
        {
            return Err("Invalid floating panel position".into());
        }
        let before = self.resolved(viewport);
        let mut next = self.clone();
        let (moving, selected, source_group, source_index, source_len) = match item {
            DockItem::Panel { panel } => {
                let (id, index, len) = next
                    .bands
                    .iter()
                    .map(|b| &b.root)
                    .chain(next.floating.iter().map(|f| &f.root))
                    .find_map(|root| find_tab(root, panel))
                    .ok_or("Unknown panel")?;
                (vec![panel], panel, id, index, len)
            }
            DockItem::Group { group } => {
                let Some(DockNode::Tabs { panels, active, .. }) = next.node_mut(group) else {
                    return Err("Unknown tab group".into());
                };
                (panels.clone(), *active, group, 0, panels.len())
            }
            DockItem::Tile { .. } | DockItem::Column { .. } => unreachable!(),
        };
        let whole = moving.len() == source_len;
        let stack_target = if let DockTarget::StackColumn { column, .. } = target {
            if !self.is_collapsed(column) || !self.column_stack(column).members.contains(&column) {
                return Err("The target must be a collapsed column member".into());
            }
            // Removing a group from its own column can replace the column root.
            // Follow the survivor, or keep an already standalone member as is.
            let mut retained = self.node(column).cloned();
            for panel in &moving {
                retained = retained.and_then(|n| n.remove(*panel));
            }
            let Some(retained) = retained else {
                return Ok(());
            };
            Some(retained.id())
        } else {
            None
        };
        if let DockTarget::Tab { group, index } = target
            && group == source_group
        {
            let index = index.unwrap_or(source_len).min(source_len);
            if whole || index == source_index || index == source_index + 1 {
                return Ok(());
            }
        }
        let moving_id = if whole || matches!(target, DockTarget::Tab { .. }) {
            source_group
        } else {
            next.allocate()?
        };
        let previous_float = self
            .floating
            .iter()
            .find(|f| f.root.id() == source_group && whole)
            .cloned();
        let was_fitted = self.fit_tab_groups.contains(&source_group) && whole;
        let height_fitted = self.fit_height_groups.contains(&source_group) && whole;
        next.detach(&moving);
        let tiles = moving.len() == 1 && selected.kind() == PanelKind::Tiles;
        let dock_edge = match &target {
            DockTarget::Edge { edge, .. } | DockTarget::CompactEdge { edge, .. } => Some(*edge),
            DockTarget::BesideBand { band } => {
                next.bands.iter().find(|b| b.id == *band).map(|b| b.edge)
            }
            DockTarget::Tab { group, .. } | DockTarget::Split { group, .. } => {
                next.group_edge(*group)
            }
            _ => None,
        };
        if matches!(dock_edge, Some(Edge::Top | Edge::Bottom))
            && (!tiles || matches!(target, DockTarget::Tab { .. }))
        {
            return Err("Top and bottom docks only support standalone toolbars".into());
        }
        if matches!(target, DockTarget::CompactEdge { .. }) && !tiles {
            return Err("Compact edges only support standalone toolbars".into());
        }
        if let DockTarget::Tab { group, .. } | DockTarget::Split { group, .. } = target
            && let Some(band) = next.compact_band(group)
            && (!tiles || !matches!(target, DockTarget::Split { edge, .. } if edge.axis() != band.edge.axis()))
        {
            return Err("Stack standalone toolbars at the ends of a compact edge region".into());
        }
        let source = before.groups.iter().find(|g| g.id == source_group);
        let tile_size = next.panel(selected)?.tile_style.size();
        let moved_width = if tiles {
            tile_size[0]
        } else {
            source.map_or(selected.default_width(viewport[0]), |g| g.bounds.width)
        };
        let moving = DockNode::Tabs {
            id: moving_id,
            panels: moving,
            active: selected,
            tab_style: if whole {
                self.group_tab_style(source_group)?
            } else {
                crate::TabStyle::default()
            },
        };
        match target {
            DockTarget::CompactEdge { edge, alignment } => {
                next.dock_compact_toolbar(moving, edge, alignment)?;
            }
            DockTarget::StackColumn {
                before: insert_before,
                ..
            } => {
                let width = self
                    .collapsed_column_for_group(source_group)
                    .map_or(moved_width, |column| self.expanded_column_width(column, viewport[0]))
                    .max(self.group_preferred_width(source_group))
                    .clamp(128., 800.);
                next.reclaim_removed_columns(self, &before);
                next.collapsed.push(CollapsedColumn {
                    root: moving_id,
                    expanded_width: width,
                });
                next.insert_stack_member(moving, stack_target.unwrap(), insert_before, viewport[0])?;
                if was_fitted {
                    next.fit_tabs(moving_id);
                }
                if height_fitted {
                    next.fit_height_groups.push(moving_id);
                }
                next.validate()?;
                *self = next;
                return Ok(());
            }
            DockTarget::Float { position } => {
                let width = previous_float.as_ref().map(|f| f.width).unwrap_or_else(|| {
                    if tiles {
                        next.panel(selected).unwrap().tile_style.floating_width()
                    } else {
                        source.map_or(selected.default_width(viewport[0]), |g| g.bounds.width).max(self.group_min_width(source_group).max(TILE_SIZE))
                    }
                });
                next.floating.push(FloatingGroup {
                    root: moving,
                    width,
                    toolbar_layout: previous_float
                        .as_ref()
                        .map_or(FloatingToolbarLayout::Compact, |f| f.toolbar_layout),
                    default_width: previous_float
                        .as_ref()
                        .and_then(|f| f.default_width)
                        .or(Some(width)),
                    position: [
                        position[0] - width * 0.5,
                        position[1] - TAB_BAR_HEIGHT * 0.5,
                    ],
                    height: previous_float.and_then(|f| f.height),
                });
                if was_fitted {
                    next.fit_tabs(moving_id);
                }
            }
            DockTarget::Tile { .. } | DockTarget::TileGroup { .. } => unreachable!(),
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
                            .ok_or("The target sidebar no longer exists")?;
                        (next.bands[index].edge, index + 1)
                    }
                    _ => unreachable!(),
                };
                let id = next.allocate()?;
                let band = DockBand {
                    alignment: None,
                    id,
                    edge,
                    extent: if edge.axis() == Axis::Horizontal {
                        moved_width + WORKSPACE_SPACING
                    } else if tiles {
                        tile_size[usize::from(edge.axis() == Axis::Vertical)] + WORKSPACE_SPACING
                    } else {
                        252.0
                    },
                    root: moving,
                };
                next.bands.insert(index, band);
                if was_fitted {
                    next.fit_tabs(moving_id);
                }
            }
            DockTarget::Tab { group, index } => {
                let Some(DockNode::Tabs { panels, active, .. }) = next.node_mut(group) else {
                    return Err("The tab target no longer exists".into());
                };
                let mut index = index.unwrap_or(panels.len() + usize::from(group == source_group));
                if group == source_group && index > source_index {
                    index -= 1;
                }
                let DockNode::Tabs { panels: moved, .. } = moving else {
                    unreachable!()
                };
                let index = index.min(panels.len());
                panels.splice(index..index, moved);
                *active = selected;
                next.fit_tabs(group);
            }
            DockTarget::Split { group, edge } => {
                let mut fraction = 0.5;
                if edge.axis() == Axis::Horizontal && next.compact_band(group).is_none() {
                    let target_width = before
                        .groups
                        .iter()
                        .find(|g| g.id == group)
                        .ok_or("Unknown split target")?
                        .bounds
                        .width;
                    let after = next.resolved(viewport);
                    let current = after
                        .groups
                        .iter()
                        .find(|g| g.id == group)
                        .ok_or("The split target no longer exists")?
                        .bounds
                        .width;
                    let band = next
                        .bands
                        .iter_mut()
                        .find_map(|b| b.root.find_mut(group).is_some().then_some(b))
                        .ok_or("Unknown target dock")?;
                    let bounds = after
                        .dividers
                        .iter()
                        .find(|d| d.band && d.id == band.id)
                        .unwrap();
                    let root_width = if band.edge.axis() == Axis::Horizontal {
                        if bounds.reversed {
                            bounds.parent.x + bounds.parent.width
                                - bounds.bounds.x
                                - bounds.bounds.width
                        } else {
                            bounds.bounds.x - bounds.parent.x
                        }
                    } else {
                        bounds.parent.width
                    };
                    let desired = target_width + moved_width + WORKSPACE_SPACING;
                    let grow = desired - current;
                    if band.edge.axis() == Axis::Horizontal {
                        resize_node_extent(
                            &mut band.root,
                            group,
                            Axis::Horizontal,
                            root_width,
                            grow,
                        );
                        band.extent = root_width + grow + WORKSPACE_SPACING;
                    } else if grow > 0.5 {
                        return Err("Not enough horizontal space to preserve panel widths".into());
                    }
                    let width = if band.edge.axis() == Axis::Horizontal {
                        desired
                    } else {
                        current
                    };
                    fraction = if edge == Edge::Left {
                        moved_width / (width - WORKSPACE_SPACING)
                    } else {
                        1.0 - moved_width / (width - WORKSPACE_SPACING)
                    };
                }
                let id = next.allocate()?;
                // A new stacked group belongs to the same collapsed column.
                // Horizontal splits create a neighboring, independent column.
                if edge.axis() == Axis::Vertical {
                    next.replace_column_root(group, id);
                }
                let node = next
                    .node_mut(group)
                    .ok_or("The split target no longer exists")?;
                if !matches!(node, DockNode::Tabs { .. }) {
                    return Err("Split targets must be tab groups".into());
                }
                let (first, second) = if matches!(edge, Edge::Top | Edge::Left) {
                    (moving, node.clone())
                } else {
                    (node.clone(), moving)
                };
                *node = DockNode::Split {
                    id,
                    axis: edge.axis(),
                    fraction,
                    first: Box::new(first),
                    second: Box::new(second),
                };
                if was_fitted {
                    next.fit_tabs(moving_id);
                }
            }
        }
        // Removing and reinserting at the same place may create new split IDs,
        // regroup same-axis splits and reset fractions to 0.5. Keep the original
        // tree (and all manually sized heights/widths) when placement is unchanged.
        if self.same_placement(&next) {
            return Ok(());
        }
        if let DockTarget::Split {
            group,
            edge: Edge::Left | Edge::Right,
        } = target
            && next.compact_band(group).is_none()
        {
            let after = next.resolved(viewport);
            let width = |layout: &ResolvedLayout, id| {
                layout
                    .groups
                    .iter()
                    .find(|g| g.id == id)
                    .map(|g| g.bounds.width)
                    .unwrap_or(0.0)
            };
            if width(&after, group) + 0.5 < width(&before, group)
                || width(&after, moving_id) + 0.5 < moved_width
                || after.groups.iter().any(|g| {
                    g.id != moving_id
                        && g.axis == Axis::Vertical
                        && g.bounds.width + 0.5 < width(&before, g.id)
                })
            {
                return Err("Not enough horizontal space to preserve panel widths".into());
            }
        }
        next.reclaim_removed_columns(self, &before);
        if height_fitted && next.group_panels(moving_id).is_ok() {
            next.fit_height_groups.push(moving_id);
        }
        next.validate()?;
        *self = next;
        Ok(())
    }

    /// Dock topology without sizing or binary split association: A/(B/C) and
    /// (A/B)/C describe the same column. Collapsed member boundaries and stack
    /// preferences remain significant, as do floating geometry and order.
    pub(crate) fn same_placement(&self, other: &Self) -> bool {
        #[derive(PartialEq)]
        enum Part<'a> {
            Band(Edge, Option<EdgeAlignment>),
            Split(Axis),
            Tabs(u32, &'a [Panel]),
            Stack(bool, bool),
            Member,
            End,
        }
        fn append<'a>(
            layout: &DockLayout,
            node: &'a DockNode,
            parent: Option<Axis>,
            out: &mut Vec<Part<'a>>,
        ) {
            if layout.is_collapsed(node.id()) {
                let stack = layout.column_stack(node.id());
                out.push(Part::Stack(stack.drawers, stack.auto_hide));
                for member in stack.members {
                    if let Some(member) = node.find(member) {
                        out.push(Part::Member);
                        append_tree(layout, member, None, out);
                        out.push(Part::End);
                    }
                }
                out.push(Part::End);
            } else {
                append_tree(layout, node, parent, out);
            }
        }
        fn append_tree<'a>(
            layout: &DockLayout,
            node: &'a DockNode,
            parent: Option<Axis>,
            out: &mut Vec<Part<'a>>,
        ) {
            match node {
                DockNode::Tabs { id, panels, .. } => out.push(Part::Tabs(*id, panels)),
                DockNode::Split {
                    axis,
                    first,
                    second,
                    ..
                } => {
                    let nested = parent != Some(*axis);
                    if nested {
                        out.push(Part::Split(*axis));
                    }
                    append(layout, first, Some(*axis), out);
                    append(layout, second, Some(*axis), out);
                    if nested {
                        out.push(Part::End);
                    }
                }
            }
        }
        fn order(layout: &DockLayout) -> Vec<Part<'_>> {
            let mut out = Vec::new();
            for band in &layout.bands {
                out.push(Part::Band(band.edge, band.alignment));
                append(layout, &band.root, None, &mut out);
                out.push(Part::End);
            }
            out
        }
        self.floating == other.floating && self.bubbles == other.bubbles && order(self) == order(other)
    }

    /// A single multi-column section determines a sidebar's natural width;
    /// full-width rows follow it. Independent multi-column sections keep the
    /// shared width and let the surviving children fill their vacated space.
    pub(crate) fn reclaim_removed_columns(&mut self, before: &Self, geometry: &ResolvedLayout) {
        // Horizontal splits form one row, regardless of their binary nesting.
        // Vertical splits combine independent rows in the current column.
        // Return (original width, surviving width, split rows in this column).
        fn measure(
            node: &DockNode,
            retained: &DockNode,
            geometry: &ResolvedLayout,
            widths: &mut Vec<(u32, f32)>,
        ) -> (f32, Option<f32>, usize) {
            if let Some(column) = geometry.collapsed.iter().find(|c| c.id == node.id()) {
                fn survivor<'a>(node: &DockNode, retained: &'a DockNode) -> Option<&'a DockNode> {
                    retained.find(node.id()).or_else(|| match node {
                        DockNode::Tabs { .. } => None,
                        DockNode::Split { first, second, .. } => {
                            survivor(first, retained).or_else(|| survivor(second, retained))
                        }
                    })
                }
                let now = survivor(node, retained).map(|n| {
                    widths.push((n.id(), column.bounds.width));
                    column.bounds.width
                });
                return (column.bounds.width, now, 0);
            }
            let result = match node {
                DockNode::Tabs { id, panels, .. } => {
                    let width = geometry
                        .groups
                        .iter()
                        .find(|g| g.id == *id)
                        .map(|g| g.bounds.width)
                        .unwrap_or(0.0);
                    let present = panels.iter().any(|p| {
                        retained
                            .group_for(*p)
                            .is_some_and(|(group, _)| group == *id)
                    });
                    (width, present.then_some(width), 0)
                }
                DockNode::Split {
                    axis,
                    first,
                    second,
                    ..
                } => {
                    let (old_a, a, sections_a) = measure(first, retained, geometry, widths);
                    let (old_b, b, sections_b) = measure(second, retained, geometry, widths);
                    if *axis == Axis::Horizontal {
                        let width = match (a, b) {
                            (Some(a), Some(b)) => Some(a + b + WORKSPACE_SPACING),
                            (a, b) => a.or(b),
                        };
                        (old_a + old_b + WORKSPACE_SPACING, width, 1)
                    } else {
                        let old = old_a.max(old_b);
                        let sections = sections_a + sections_b;
                        let width = if a.is_none() && b.is_none() {
                            None
                        } else if sections == 1 {
                            // Full-width rows follow the only split row. If
                            // that entire row disappears, keep the old width.
                            Some(if sections_a == 1 { a } else { b }.unwrap_or(old))
                        } else {
                            Some(old)
                        };
                        (old, width, sections)
                    }
                }
            };
            if let Some(width) = result.1 {
                widths.push((node.id(), width));
            }
            result
        }
        fn reweight(
            node: &mut DockNode,
            widths: &[(u32, f32)],
            collapsed: &[CollapsedColumn],
        ) -> Option<f32> {
            if collapsed.iter().any(|c| c.root == node.id()) {
                return widths
                    .iter()
                    .find(|(id, _)| *id == node.id())
                    .map(|(_, w)| *w);
            }
            match node {
                DockNode::Tabs { .. } => (),
                DockNode::Split {
                    axis,
                    fraction,
                    first,
                    second,
                    ..
                } => {
                    let a = reweight(first, widths, collapsed)?;
                    let b = reweight(second, widths, collapsed)?;
                    if *axis == Axis::Horizontal {
                        *fraction = a / (a + b).max(1.0);
                    }
                }
            }
            widths
                .iter()
                .find(|(id, _)| *id == node.id())
                .map(|(_, w)| *w)
        }
        for band in &mut self.bands {
            if band.edge.axis() != Axis::Horizontal {
                continue;
            }
            let Some(old) = before.bands.iter().find(|b| b.id == band.id) else {
                continue;
            };
            // Relocating into another part of this band can add a new split;
            // its explicit docking allocation must not be overwritten here.
            let old_groups: Vec<_> = before
                .panels
                .iter()
                .filter_map(|p| old.root.group_for(p.id).map(|g| g.0))
                .collect();
            if self
                .panels
                .iter()
                .filter_map(|p| band.root.group_for(p.id))
                .any(|(id, _)| !old_groups.contains(&id))
            {
                continue;
            }
            let mut widths = Vec::new();
            let (was, now, _) = measure(&old.root, &band.root, geometry, &mut widths);
            if let Some(now) = now
                && now + 0.5 < was
            {
                band.extent = now + WORKSPACE_SPACING;
                reweight(&mut band.root, &widths, &self.collapsed);
            }
        }
    }

    /// Select a tab, returning whether the active tab changed.
    pub fn select_tab(&mut self, group: u32, panel: Panel) -> Result<bool, String> {
        if let Some(DockNode::Tabs { panels, active, .. }) = self.node_mut(group)
            && panels.contains(&panel)
        {
            let changed = *active != panel;
            *active = panel;
            Ok(changed)
        } else {
            Err("Panel is not in this tab group".into())
        }
    }
    /// Both hosts supply a divider center. The shared allocator owns handle
    /// thickness, reversed edges, split ratios and clamping in one place.
    pub fn resize(
        &mut self,
        id: u32,
        position: [f32; 2],
        viewport: [f32; 2],
    ) -> Result<(), String> {
        self.resize_available(id,position,viewport,viewport[0])
    }
    fn resize_available(
        &mut self,
        id: u32,
        position: [f32;2],
        viewport: [f32;2],
        viewport_width: f32,
    ) -> Result<(),String> {
        if !position.into_iter().chain(viewport).all(f32::is_finite)
            || viewport.into_iter().any(|v| v <= 0.0)
        {
            return Err("Invalid dock size".into());
        }
        let resolved = self.resolve_available(viewport[0], viewport[1],viewport_width);
        let d = resolved
            .dividers
            .iter()
            .find(|d| d.id == id)
            .ok_or("Unknown divider")?;
        let center = if d.axis == Axis::Horizontal {
            d.bounds.x + d.bounds.width * 0.5
        } else {
            d.bounds.y + d.bounds.height * 0.5
        };
        let coordinate = position[usize::from(d.axis == Axis::Vertical)];
        if (coordinate - center).abs() < 0.001 {
            return Ok(());
        }
        if let Some(column) = resolved.open_column_at_divider(id) {
            let open = resolved.collapsed.iter().find_map(|c| c.open.as_ref().filter(|o| o.column == column)).unwrap();
            let delta = coordinate - center;
            let width = open.bounds.width + if open.direction == Edge::Right { delta } else { -delta };
            let minimum = self.open_column_minimum(column);
            self.collapsed.iter_mut().find(|c| c.root == column).unwrap().expanded_width = width.clamp(minimum, COLUMN_MAX_WIDTH);
            return Ok(());
        }
        if self.fixed_stack_divider(d) || self.fixed_toolbar_divider(d) {
            return Ok(());
        }
        let base = self.column_stacks.iter().any(|s| self.open_stack_column(s.column).is_some())
            .then(|| self.resolve_bands(viewport[0], viewport[1], &self.bands, false, viewport_width));
        let original = base
            .as_ref()
            .and_then(|base| base.dividers.iter().find(|b| b.id == id))
            .unwrap_or(d);
        let dimension = usize::from(d.axis == Axis::Vertical);
        let original_center = if dimension == 0 {
            original.bounds.x + original.bounds.width * 0.5
        } else {
            original.bounds.y + original.bounds.height * 0.5
        };
        let mut position = position;
        position[dimension] = original_center + coordinate - center;
        let d = original;
        if self.resize_column_edge(d, coordinate - center, base.as_ref().unwrap_or(&resolved)) {
            return Ok(());
        }
        if d.axis == Axis::Horizontal {
            // A deliberate width adjustment takes over from tab auto-sizing.
            let affected: Vec<_> = resolved
                .groups
                .iter()
                .filter(|g| {
                    d.parent.contains(
                        g.bounds.x + g.bounds.width / 2.0,
                        g.bounds.y + g.bounds.height / 2.0,
                    )
                })
                .map(|g| g.id)
                .collect();
            self.fit_tab_groups.retain(|g| !affected.contains(g));
        } else if let Some(DockNode::Split { first, second, .. }) = self.node(id) {
            let children = [first.id(), second.id()];
            self.fit_height_groups.retain(|g| !children.contains(g));
        }
        let (offset, extent, gap) = if d.axis == Axis::Horizontal {
            (position[0] - d.parent.x, d.parent.width, d.bounds.width)
        } else {
            (position[1] - d.parent.y, d.parent.height, d.bounds.height)
        };
        if d.band {
            let extent = if d.reversed {
                extent - offset + gap * 0.5
            } else {
                offset + gap * 0.5
            };
            self.bands.iter_mut().find(|b| b.id == id).unwrap().extent =
                extent.clamp(TILE_SIZE + WORKSPACE_SPACING, 800.0);
        } else if let Some(DockNode::Split { fraction, .. }) = self.node_mut(id) {
            *fraction = ((offset - gap * 0.5) / (extent - gap).max(1.0)).clamp(0.15, 0.85);
        }
        Ok(())
    }
    pub fn resolve(&self, width: f32, height: f32) -> ResolvedLayout { self.resolve_available(width, height, width) }

    fn resolve_available(&self, width: f32, height: f32, viewport_width: f32) -> ResolvedLayout {
        let base = self.resolve_bands(width, height, &self.bands, false, viewport_width);
        if !self
            .column_stacks
            .iter()
            .any(|s| self.open_stack_column(s.column).is_some())
        {
            return base;
        }
        let bands = self.projected_column_bands(&base, viewport_width);
        self.resolve_bands(width, height, &bands, true, viewport_width)
    }
    pub(super) fn band_limit(
        &self, trailing: &[DockBand], available: f32, height: f32, axis: Axis, minimum: f32, open_columns: bool,
    ) -> f32 {
        let reserved_width = if axis == Axis::Vertical {
            trailing
                .iter()
                .filter(|b| matches!(b.edge, Edge::Left | Edge::Right))
                .map(|b| {
                    ribbon_cross_width(&b.root, Axis::Vertical, height, self, open_columns, RibbonWidthMode::Min)
                        + WORKSPACE_SPACING
                })
                .sum::<f32>()
        } else {
            0.
        };
        let canvas_min = if axis == Axis::Vertical { 128.0 } else { 64.0 };
        (available - reserved_width - canvas_min)
            .max(minimum)
            .min(available)
            .max(0.0)
    }

    fn resolve_bands(
        &self,
        width: f32,
        height: f32,
        bands: &[DockBand],
        open_columns: bool,
        viewport_width: f32,
    ) -> ResolvedLayout {
        let mut remaining = Bounds {
            x: 0.0,
            y: 0.0,
            width: finite_extent(width),
            height: finite_extent(height),
        };
        let mut result = ResolvedLayout {
            phone: None,
            settings_bar_position: self.settings_bar_position,
            vector_surfaces: Vec::new(),
            measurement_requests: Vec::new(),
            viewport: [width, height],
            keyboard: 0.,
            tab_bar_height: TAB_BAR_HEIGHT,
            work_area: remaining,
            status: Bounds::default(),
            groups: Vec::new(),
            collapsed: Vec::new(),
            dividers: Vec::new(),
            compact_edges: Vec::new(),
        };
        for (band_index, band) in bands.iter().enumerate() {
            if band.alignment.is_some() {
                if !bands[..band_index]
                    .iter()
                    .any(|b| b.edge == band.edge && b.alignment.is_some())
                {
                    self.resolve_compact_edge(bands, band.edge, &mut remaining, &mut result);
                }
                continue;
            }
            let parent = remaining;
            let axis = if matches!(band.edge, Edge::Left | Edge::Right) {
                Axis::Vertical
            } else {
                Axis::Horizontal
            };
            let length = if axis == Axis::Horizontal {
                remaining.width
            } else {
                remaining.height
            };
            let ribbon_min = ribbon_cross_width(&band.root, axis, length, self, open_columns, RibbonWidthMode::Min);
            let available = if band.edge.axis() == Axis::Horizontal {
                remaining.width
            } else {
                remaining.height
            };
            let minimum = if ribbon_min > 0.0 {
                ribbon_min + WORKSPACE_SPACING
            } else {
                0.0
            };
            let limit = self.band_limit(&bands[band_index + 1..], available, remaining.height, axis, minimum, open_columns);
            let preferred = if axis == Axis::Vertical {
                ribbon_cross_width(&band.root, axis, length, self, open_columns, RibbonWidthMode::Preferred) + WORKSPACE_SPACING
            } else {
                minimum
            };
            let requested = if self.fixed_toolbar_band(band) {
                minimum
            } else if band.extent == 0. {
                node_width(&band.root, self, |layout, group| layout.group_default_width(group, viewport_width)) + WORKSPACE_SPACING
            } else { band.extent };
            let extent = requested.max(minimum).max(preferred).min(limit);
            let mut bounds = remaining.strip(band.edge, extent);
            // The inside six logical units are a generous native drag handle.
            let opposite = match band.edge {
                Edge::Left => Edge::Right,
                Edge::Right => Edge::Left,
                Edge::Top => Edge::Bottom,
                Edge::Bottom => Edge::Top,
            };
            let divider = self.native_bounds(bounds.strip(opposite, extent.min(WORKSPACE_SPACING)));
            result.dividers.push(Divider {
                fixed: false,
                owner_side: None,
                id: band.id,
                band: true,
                axis: band.edge.axis(),
                bounds: divider,
                parent,
                reversed: matches!(band.edge, Edge::Bottom | Edge::Right),
            });
            resolve_node(&band.root, bounds, bounds.height, axis, self, &mut result, open_columns);
        }
        for divider in &mut result.dividers {
            divider.fixed = (self.fixed_stack_divider(divider) && !self.divider_opens_member(divider))
                || self.fixed_toolbar_divider(divider);
            divider.owner_side = self.divider_owner(divider);
        }
        result.work_area = remaining;
        result
    }

    pub(crate) fn adopt_runtime(&mut self, from: &DockLayout) {
        self.measurements.clear();
        self.quick_menu_panels = std::sync::Arc::clone(&from.quick_menu_panels);
        self.layout_grid = from.layout_grid;
        self.titlebar_insets = from.titlebar_insets;
        self.bottom_inset = from.bottom_inset;
        let same_header = self.header == from.header;
        self.header_presentation = crate::HeaderPresentation {
            height: if from.header_presentation.height > 0. && self.header.size != from.header.size {
                self.header.size.height()
            } else {
                from.header_presentation.height
            },
            items: if same_header { from.header_presentation.items.clone() } else { Vec::new() },
            menu: same_header.then_some(from.header_presentation.menu).flatten(),
        };
    }

    pub(crate) fn workspace_height(&self, height: f32) -> f32 {
        (height - self.bottom_inset).max(1.0)
    }

    pub(super) fn native_bounds(&self, bounds: Bounds) -> Bounds {
        let grid = self.layout_grid;
        if grid == 0. {
            return bounds;
        }
        let snap = |value: f32| (value / grid).round() * grid;
        let (x, y) = (snap(bounds.x), snap(bounds.y));
        let width = if bounds.width <= 0. {
            0.
        } else {
            (snap(bounds.x + bounds.width) - x).max(grid)
        };
        let height = if bounds.height <= 0. {
            0.
        } else {
            (snap(bounds.y + bounds.height) - y).max(grid)
        };
        Bounds { x, y, width, height }
    }

    #[inline]
    pub(crate) fn resolved(&self, viewport: [f32; 2]) -> ResolvedLayout {
        self.workspace(viewport[0], viewport[1], crate::HEADER_HEIGHT, crate::STATUS_HEIGHT)
    }

    /// Hosts supply measured native chrome in logical units. All panel and
    /// divider coordinates remain relative to the full-window canvas.
    pub fn workspace(&self, width: f32, height: f32, top: f32, bottom: f32) -> ResolvedLayout {
        self.workspace_in(width, height, top, 0.0, bottom)
    }

    pub(crate) fn workspace_in(&self, width: f32, height: f32, top: f32, top_inset: f32, bottom: f32) -> ResolvedLayout {
        let native_header = self.header_presentation.height > 0.;
        let top_inset = top_inset.max(0.0);
        let top = if native_header {
            if top_inset > 0.0 {
                let min_header = self.header.size.height() + top_inset;
                let measured_bottom = self
                    .header_presentation
                    .items
                    .iter()
                    .map(|item| item.bounds.y + item.bounds.height + self.header.size.item_gap())
                    .fold(0.0_f32, f32::max);
                self.header_presentation.height.max(min_header).max(measured_bottom)
            } else {
                self.header_presentation.height
            }
        } else {
            top
        };
        let bottom = if native_header && !self.canvas_info.visible {
            0.
        } else {
            bottom
        };
        let viewport = [width, height];
        let height = self.workspace_height(height);
        // The header already includes bottom padding. Keep the outer inset on
        // the sides/bottom only, rather than doubling the gap above the docks.
        let mut result = self.resolve_available(
            (width - WORKSPACE_SPACING * 2.0).max(1.0),
            (height - top - WORKSPACE_SPACING).max(1.0), width,
        );
        result.viewport = viewport;
        let offset = |b: &mut Bounds| {
            b.x += WORKSPACE_SPACING;
            b.y += top;
        };
        offset(&mut result.work_area);
        let hud_height = bottom.min(result.work_area.height);
        result.status = Bounds {
            x: result.work_area.x,
            y: result.work_area.y + result.work_area.height - hud_height,
            width: result.work_area.width,
            height: hud_height,
        };
        if !native_header {
            result.work_area.height -= hud_height;
        }
        for group in &mut result.groups {
            offset(&mut group.bounds);
        }
        for column in &mut result.collapsed {
            column.translate([WORKSPACE_SPACING, top]);
        }
        for divider in &mut result.dividers {
            offset(&mut divider.bounds);
            offset(&mut divider.parent);
        }
        for strip in &mut result.compact_edges {
            offset(&mut strip.band);
            for toolbar in &mut strip.toolbars {
                offset(toolbar);
            }
        }
        for floating in &self.floating {
            let DockNode::Tabs {
                id, panels, active, ..
            } = &floating.root
            else {
                continue;
            };
            let config = self.panel(*active).expect("validated floating panel");
            let toolbar = panels.len() == 1 && active.kind() == PanelKind::Tiles;
            let axis = if toolbar && floating.toolbar_layout == FloatingToolbarLayout::Horizontal {
                Axis::Horizontal
            } else {
                Axis::Vertical
            };
            let max_width = (width - WORKSPACE_SPACING * 2.0).max(1.0);
            let max_height = (height - top - WORKSPACE_SPACING).max(1.0);
            let mut width = floating.width.max(self.group_preferred_width(*id)).min(max_width);
            if toolbar && axis == Axis::Vertical && floating.height.is_none() {
                width=width.max(toolbar_cross_extent(max_height,config.tiles(),config.tile_style,axis)).min(max_width);
            }
            let horizontal=self.native_bounds(Bounds {x:floating.position[0]
                .clamp(WORKSPACE_SPACING,WORKSPACE_SPACING+max_width-width),width,height:1.,..Default::default()});
            width=horizontal.width;
            let natural = if toolbar {
                let [tile_width, tile_height] = config.tile_style.size();
                let gap = config.tile_style.gap();
                if axis == Axis::Horizontal {
                    toolbar_lanes(width, config.tiles(), tile_width, gap, axis) as f32 * (tile_height + gap)
                        - gap
                } else {
                    toolbar_rows_height(&toolbar_rows(width, config.tiles(), config.tile_style), true, gap)
                        + TOOLBAR_GRIP_SIZE
                        + gap
                }
            } else if active.kind() == PanelKind::Tiles {
                // Divider extents and balanced wrapping can require more room
                // than a uniform tile-count grid. Use the same body allocator.
                toolbar_content_height(width, config.tiles(), config.tile_style) + TAB_BAR_HEIGHT
            } else {
                (self.group_content_height(panels).unwrap_or(320.)
                    + if panels.len() == 1 && config.hide_tab {
                        PANEL_GRIP_HEIGHT
                    } else {
                        TAB_BAR_HEIGHT
                    })
                .min(height * 0.75)
            };
            let height = floating
                .height
                .unwrap_or(natural)
                .max(self.floating_min_height(&floating.root))
                .min(max_height);
            let bounds = self.native_bounds(Bounds {
                x: horizontal.x,
                y: floating.position[1].clamp(top, top + max_height - height),
                width,
                height,
            });
            resolve_node(&floating.root, bounds, max_height, axis, self, &mut result, false);
            let group = result.groups.last_mut().unwrap();
            group.floating = true;
        }
        result
    }

    /// Move without changing size or replacing the group; native hosts retain
    /// their widgets and pointer grab throughout the gesture.
    pub fn move_floating(
        &mut self,
        group: u32,
        position: [f32; 2],
        viewport: [f32; 2],
    ) -> Result<(), String> {
        if !viewport.into_iter().all(|v| v.is_finite() && v > 0.0)
            || !position.into_iter().all(f32::is_finite)
        {
            return Err("Invalid floating panel position".into());
        }
        let b = self
            .resolved(viewport)
            .groups
            .into_iter()
            .find(|g| g.id == group && g.floating)
            .ok_or("Unknown floating group")?
            .bounds;
        self.floating
            .iter_mut()
            .find(|f| f.root.id() == group)
            .unwrap()
            .position = [
            position[0].clamp(
                WORKSPACE_SPACING,
                (viewport[0] - WORKSPACE_SPACING - b.width).max(WORKSPACE_SPACING),
            ),
            position[1].clamp(
                crate::HEADER_HEIGHT,
                (self.workspace_height(viewport[1]) - WORKSPACE_SPACING - b.height)
                    .max(crate::HEADER_HEIGHT),
            ),
        ];
        Ok(())
    }

    /// Settle a floating drag once, inside its existing history transaction. The host
    /// measures content at the floating width; the held preview never uses this
    /// policy. Subsequent content updates do not resize the established window.
    pub(crate) fn settle_floating_drop(
        &mut self,
        group: u32,
        viewport: [f32; 2],
        preview: Bounds,
        source_height: Option<f32>,
        newly_floating: bool,
    ) -> Result<(), String> {
        let placement = self
            .resolved(viewport)
            .groups
            .into_iter()
            .find(|g| g.id == group && g.floating)
            .ok_or("Unknown floating group")?;
        // Toolbars already have an exact compact grid and wrap to fit the window.
        if placement.panels.len() == 1 && placement.active.kind() == PanelKind::Tiles {
            return self.move_floating(group, [preview.x, preview.y], viewport);
        }
        let top = crate::HEADER_HEIGHT;
        let bottom = self.workspace_height(viewport[1]) - WORKSPACE_SPACING;
        let usable = (bottom - top).max(1.0);
        let chrome = if placement.tabs_visible {
            TAB_BAR_HEIGHT
        } else {
            PANEL_GRIP_HEIGHT
        };
        let measured = || {
            self.measurements
                .iter()
                .filter(|m| placement.panels.contains(&m.panel) && m.content_height > 0.0)
        };
        let natural = measured()
            .map(|m| m.content_height + chrome)
            .reduce(f32::max)
            .unwrap_or(preview.height)
            .max(TAB_BAR_HEIGHT)
            .min(usable);
        let scroll = measured().any(|m| m.scroll.is_some());
        let minimum = self
            .group_content_height(&placement.panels)
            .map_or(natural, |content| (chrome + content).min(natural));
        let budget = 400.0_f32.min(usable * 0.5).max(minimum).min(usable);
        let preferred = if !newly_floating {
            preview.height.min(usable)
        } else if !scroll || natural <= budget {
            natural
        } else {
            source_height
                .filter(|h| *h >= minimum && *h <= budget)
                .unwrap_or(budget)
        };
        // Compact controls stay whole. Scrollable content can lose rows, down to
        // four (or all rows if fewer exist), before its grab edge moves inward.
        let minimum = if !newly_floating && !scroll {
            preferred
        } else {
            minimum.min(preferred)
        };
        let footer = !placement.tabs_visible;
        let anchor = if footer {
            (preview.y + preview.height).min(bottom)
        } else {
            preview.y.max(top)
        };
        let room = if footer {
            anchor - top
        } else {
            bottom - anchor
        };
        let height = preferred
            .min(room.max(minimum))
            .max(TAB_BAR_HEIGHT)
            .min(usable);
        self.floating
            .iter_mut()
            .find(|f| f.root.id() == group)
            .unwrap()
            .height = Some(height);
        self.move_floating(
            group,
            [preview.x, if footer { anchor - height } else { anchor }],
            viewport,
        )
    }

    pub fn resize_floating(
        &mut self,
        group: u32,
        edge: ResizeEdge,
        start: Bounds,
        delta: [f32; 2],
        viewport: [f32; 2],
    ) -> Result<(), String> {
        if !viewport.into_iter().all(|v| v.is_finite() && v > 0.0) {
            return Err("Invalid floating panel size".into());
        }
        let minimum_width = self.group_min_width(group).max(TILE_SIZE);
        let available_height = self.workspace_height(viewport[1]);
        let node = &self.floating.iter().find(|f| f.root.id() == group)
            .ok_or("Unknown floating group")?.root;
        let minimum_height = self.floating_min_height(node)
            .min((available_height - crate::HEADER_HEIGHT - WORKSPACE_SPACING).max(1.));
        let limits = Bounds {
            x: WORKSPACE_SPACING,
            y: crate::HEADER_HEIGHT,
            width: (viewport[0] - 2.0 * WORKSPACE_SPACING).max(1.0),
            height: (available_height - crate::HEADER_HEIGHT - WORKSPACE_SPACING).max(1.0),
        };
        let next = edge.resize_bounds(start, delta, [minimum_width, minimum_height], limits)?;
        self.fit_tab_groups.retain(|id| *id != group);
        let floating = self
            .floating
            .iter_mut()
            .find(|f| f.root.id() == group)
            .ok_or("Unknown floating group")?;
        floating.position = [next.x, next.y];
        floating.width = next.width;
        floating.height = Some(next.height);
        Ok(())
    }

    /// Empty headers and grips accept double-clicks, but tab labels do not.
    /// Column headers accept whole groups regardless of tab count. Other
    /// docked handles retain their singleton behavior; floating handles also
    /// restore sizes and cycle toolbar layouts.
    pub fn panel_handle_target(&self, item: DockItem) -> Option<u32> {
        let group = match item {
            DockItem::Group { group } => group,
            DockItem::Panel { panel } if panel.kind() == PanelKind::Tiles => {
                self.panel_group(panel)?
            }
            _ => return None,
        };
        let lone = self.group_panels(group).ok()?.len() == 1;
        (lone
            || (matches!(item, DockItem::Group { .. })
                && (self.column_for_group(group).is_some()
                    || self.floating.iter().any(|f| f.root.id() == group))))
        .then_some(group)
    }

    pub fn set_tile_style(
        &mut self,
        panel: Panel,
        style: TileStyle,
        viewport: [f32; 2],
    ) -> Result<(), String> {
        if panel.kind() != PanelKind::Tiles {
            return Err("Choose a toolbar".into());
        }
        let old = self.panel(panel)?.tile_style;
        if old == style {
            return Ok(());
        }
        let before = self.resolved(viewport);
        self.panel_mut(panel)?.tile_style = style;
        let Some(group) = before
            .groups
            .iter()
            .find(|g| g.active == panel && !g.tabs_visible)
        else {
            return Ok(());
        };
        if group.floating {
            let mode = self
                .floating
                .iter()
                .find(|f| f.root.id() == group.id)
                .expect("resolved floating group")
                .toolbar_layout;
            return self.set_floating_default(group.id, mode);
        }
        let axis = if group.axis == Axis::Horizontal {
            Axis::Vertical
        } else {
            Axis::Horizontal
        };
        let cross = if axis == Axis::Horizontal {
            group.bounds.width
        } else {
            group.bounds.height
        };
        let dimension = usize::from(axis == Axis::Vertical);
        // Preserve manually expanded multi-lane ribbons. A one-lane ribbon
        // follows the new tile size in either direction, including shrinking.
        if cross + old.gap() >= (old.size()[dimension] + old.gap()) * 2.0 {
            return Ok(());
        }
        self.resize_docked_group_cross(&before, group, style.size()[dimension]);
        Ok(())
    }

    /// Change the target ribbon's thickness without stretching side-by-side
    /// neighbors. The resolver supplies any extra lanes needed for overflow.
    fn resize_docked_group_cross(
        &mut self,
        before: &ResolvedLayout,
        group: &GroupPlacement,
        size: f32,
    ) {
        let axis = if group.axis == Axis::Horizontal {
            Axis::Vertical
        } else {
            Axis::Horizontal
        };
        let cross = if axis == Axis::Horizontal {
            group.bounds.width
        } else {
            group.bounds.height
        };
        let band = self
            .bands
            .iter_mut()
            .find(|b| b.root.group_for(group.active).is_some())
            .unwrap();
        // Compact regions derive both dimensions from their contents. They
        // have no resize divider and already refit after tile-style changes.
        if band.alignment.is_some() {
            return;
        }
        let divider = before
            .dividers
            .iter()
            .find(|d| d.band && d.id == band.id)
            .unwrap();
        let extent = if axis == Axis::Horizontal {
            if divider.reversed {
                divider.parent.x + divider.parent.width - divider.bounds.x - divider.bounds.width
            } else {
                divider.bounds.x - divider.parent.x
            }
        } else if divider.reversed {
            divider.parent.y + divider.parent.height - divider.bounds.y - divider.bounds.height
        } else {
            divider.bounds.y - divider.parent.y
        };
        let delta = size - cross;
        resize_node_extent(&mut band.root, group.id, axis, extent, delta);
        band.extent = extent + delta + WORKSPACE_SPACING;
    }

    pub fn reset_floating_size(&mut self, group: u32) -> Result<(), String> {
        self.set_floating_default(group, FloatingToolbarLayout::Compact)
    }

    /// Docked lone panels toggle their tab; lone toolbars refit to their dock.
    /// Floating groups first restore a custom size. At default size, a lone
    /// toolbar cycles layouts and a lone built-in panel toggles its tab.
    pub fn double_click_panel_handle(
        &mut self,
        group: u32,
        viewport: [f32; 2],
    ) -> Result<(), String> {
        let Some(floating) = self.floating.iter().find(|f| f.root.id() == group) else {
            if let [panel] = self.group_panels(group)? {
                if panel.kind() == PanelKind::Content {
                    let config = self.panel_mut(*panel)?;
                    config.hide_tab = !config.hide_tab;
                } else {
                    let before = self.resolved(viewport);
                    if let Some(g) = before.groups.iter().find(|g| g.id == group) {
                        let size = self.panel(*panel)?.tile_style.size()
                            [usize::from(g.axis == Axis::Horizontal)];
                        self.resize_docked_group_cross(&before, g, size);
                    }
                }
            }
            return Ok(());
        };
        let DockNode::Tabs { panels, active, .. } = &floating.root else {
            return Err("Invalid floating group".into());
        };
        let panel = *active;
        let lone = panels.len() == 1;
        let current = floating.toolbar_layout;
        let mut default = self.clone();
        default.set_floating_default(group, current)?;
        let size = |layout: &Self| {
            let g = layout
                .resolved(viewport)
                .groups
                .into_iter()
                .find(|g| g.id == group)
                .unwrap();
            [g.bounds.width, g.bounds.height]
        };
        let at_default = size(self)
            .into_iter()
            .zip(size(&default))
            .all(|(a, b)| (a - b).abs() < 0.5);
        if lone && panel.kind() == PanelKind::Tiles {
            self.set_floating_default(
                group,
                if at_default {
                    current.next()
                } else {
                    FloatingToolbarLayout::Compact
                },
            )
        } else {
            self.reset_floating_size(group)?;
            if lone && at_default {
                let config = self.panel_mut(panel)?;
                config.hide_tab = !config.hide_tab;
            }
            Ok(())
        }
    }

    fn set_floating_default(
        &mut self,
        group: u32,
        layout: FloatingToolbarLayout,
    ) -> Result<(), String> {
        let floating = self
            .floating
            .iter()
            .find(|f| f.root.id() == group)
            .ok_or("Unknown floating group")?;
        let DockNode::Tabs { panels, active, .. } = &floating.root else {
            return Err("Invalid floating group".into());
        };
        let toolbar = panels.len() == 1 && active.kind() == PanelKind::Tiles;
        let width = if toolbar {
            let config = self.panel(*active)?;
            layout.width(config.tile_style, config.tiles())
        } else {
            floating.default_width.unwrap_or(floating.width)
        };
        let floating = self
            .floating
            .iter_mut()
            .find(|f| f.root.id() == group)
            .unwrap();
        floating.width = width;
        floating.height = None;
        floating.toolbar_layout = if toolbar {
            layout
        } else {
            FloatingToolbarLayout::Compact
        };
        if toolbar {
            self.fit_tab_groups.retain(|id| *id != group);
        } else {
            self.fit_tabs(group);
        }
        Ok(())
    }
}

impl ResolvedLayout {
    /// A divider gets a centered target one third of the toolbar tile's extent
    /// along its flow axis. Other tile bodies keep the ordinary insertion path.
    pub fn tile_group_drop_hint(&self, point: [f32; 2], config: &DockLayout) -> Option<DropHint> {
        for group in self.groups.iter().rev() {
            let Some(tiles) = &group.tiles else { continue };
            let body = group.body();
            if !body.contains(point[0], point[1]) {
                continue;
            }
            let local = [point[0] - body.x, point[1] - body.y];
            if tiles.grip.is_some_and(|b| b.contains(local[0], local[1])) {
                return None;
            }
            let config = config.panel(group.active).ok()?;
            let axis = usize::from(group.axis == Axis::Vertical);
            let size = tiles.tile_style.size()[axis] / 3.;
            let clip = Bounds {
                width: body.width,
                height: body.height,
                ..Bounds::default()
            };
            for (tile, b) in config.tiles().iter().zip(&tiles.tiles) {
                if tile.control != ToolbarControl::Divider {
                    continue;
                }
                let center = [b.x + b.width / 2., b.y + b.height / 2.];
                if !clip.contains(center[0], center[1]) {
                    continue;
                }
                let half = [b.width, b.height][axis] / 2.;
                if !b.slice(group.axis, half - size / 2., size).contains(local[0], local[1]) {
                    continue;
                }
                let line = b.slice(group.axis, half - 1.5, 3.).intersection(clip)?;
                return Some(DropHint {
                    target: DockTarget::TileGroup {
                        panel: group.active,
                        divider: tile.id,
                    },
                    bounds: Bounds {
                        x: body.x + line.x,
                        y: body.y + line.y,
                        ..line
                    },
                });
            }
            return None;
        }
        None
    }

    pub fn tile_drop_hint(&self, point: [f32; 2], config: &DockLayout) -> Option<DropHint> {
        for group in self.groups.iter().rev() {
            let Some(tiles) = &group.tiles else { continue };
            let body = group.body();
            if !body.contains(point[0], point[1]) {
                continue;
            }
            let local = [point[0] - body.x, point[1] - body.y];
            let (index, line) = tiles.drop_slot(local, body.width, body.height)?;
            return Some(DropHint {
                target: DockTarget::Tile {
                    panel: group.active,
                    before: config
                        .panel(group.active)
                        .ok()?
                        .tiles()
                        .get(index)
                        .map(|t| t.id),
                },
                bounds: Bounds {
                    x: body.x + line.x,
                    y: body.y + line.y,
                    ..line
                },
            });
        }
        None
    }
    /// Measured native tab rectangles take priority over split zones. The top
    /// 20% of the body selects a tab slot, the center prepends a tab and the
    /// bottom 20% splits vertically.
    /// Hidden docks have no targets, including the otherwise bare screen edges.
    pub fn drop_hint(
        &self,
        x: f32,
        y: f32,
        tabs: &[TabHit],
        docks_visible: bool,
    ) -> Option<DropHint> {
        let screen = Bounds {
            width: self.viewport[0],
            height: self.viewport[1],
            ..Bounds::default()
        };
        if !screen.contains(x, y) {
            return None;
        }
        for group in self.groups.iter().rev() {
            if !docks_visible && !group.floating {
                continue;
            }
            let b = group.bounds;
            if !b.contains(x, y) {
                continue;
            }
            let body = group.body();
            // Extend every tab strip into the former upper body split
            // zone. The horizontal position still selects the exact tab slot.
            if group.tabs_visible && y < body.y + body.height * 0.2 {
                // Native geometry preferences may arrive in dictionary order.
                // Resolve the first logical slot independently of that order.
                let index = tabs
                    .iter()
                    .filter(|t| {
                        t.group == group.id
                            && x < b.x + b.width - 20.0
                            && x < t.bounds.x + t.bounds.width * 0.5
                    })
                    .map(|t| t.index)
                    .min()
                    .unwrap_or(group.panels.len());
                return Some(DropHint {
                    target: DockTarget::Tab {
                        group: group.id,
                        index: Some(index),
                    },
                    bounds: tab_insertion_line(group, tabs, index),
                });
            }
            let contents = Bounds {
                height: (body.height - group.footer_grip.map_or(0., |grip| grip.height)).max(0.),
                ..body
            };
            let body_hint = || DropHint {
                target: DockTarget::Tab {
                    group: group.id,
                    index: Some(0),
                },
                bounds: contents,
            };
            if group.floating {
                return Some(body_hint());
            }
            let narrow_center = !group.tabs_visible
                && group.axis == Axis::Vertical
                && body.width
                    < group
                        .tiles
                        .as_ref()
                        .and_then(|t| t.tiles.first())
                        .map_or(TILE_SIZE, |t| t.width)
                        * 2.0
                        + TILE_GAP
                && x >= body.x + body.width / 3.0
                && x <= body.x + body.width * 2.0 / 3.0;
            let edge = if narrow_center {
                None
            } else if x < body.x + 18.0 {
                Some(Edge::Left)
            } else if x > body.x + body.width - 18.0 {
                Some(Edge::Right)
            } else if y > body.y + body.height * 0.8 {
                Some(Edge::Bottom)
            } else {
                None
            };
            return Some(if let Some(edge) = edge {
                DropHint {
                    target: DockTarget::Split {
                        group: group.id,
                        edge,
                    },
                    bounds: edge_line(b, edge),
                }
            } else {
                body_hint()
            });
        }
        if docks_visible
            && let Some(hint) = self
                .collapsed
                .iter()
                .rev()
                .find_map(|c| c.drop_hint([x, y]))
        {
            return Some(hint);
        }
        // Free canvas has no drop indicator. Within the fixed snap reach,
        // prefer the closest panel boundary or the window edge.
        // The drawing workspace begins below the app title bar. Its top snap
        // distances and indicator share this boundary, not the window's y=0.
        let dock_screen = Bounds {
            y: crate::HEADER_HEIGHT.min(screen.height),
            height: (screen.height - crate::HEADER_HEIGHT).max(0.0),
            ..screen
        };
        let (mut screen_distance, screen_edge) = nearest_edge(dock_screen, x, y);
        if !docks_visible {
            // A hidden screen edge must not steal a nearby floating tab target.
            screen_distance = f32::INFINITY;
        }
        let nearest = self
            .groups
            .iter()
            .rev()
            .filter(|g| docks_visible || g.floating)
            .map(|g| (g.bounds.distance_to([x, y]), g))
            .filter(|(distance, group)| {
                *distance
                    <= if group.floating {
                        WORKSPACE_PROXIMITY
                    } else {
                        PANEL_SNAP_DISTANCE
                    }
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((distance, group)) = nearest
            && distance < screen_distance
        {
            if group.floating {
                return Some(DropHint {
                    target: DockTarget::Tab {
                        group: group.id,
                        index: None,
                    },
                    bounds: tab_insertion_line(group, tabs, group.panels.len()),
                });
            }
            let edge = nearest_edge(group.bounds, x, y).1;
            return Some(DropHint {
                target: DockTarget::Split {
                    group: group.id,
                    edge,
                },
                bounds: edge_line(group.bounds, edge),
            });
        }
        if !docks_visible {
            return None;
        }
        // Beyond an individual panel's 40px reach, the next 40px selects the
        // whole sidebar. Collapsed sidebars have no expanded panel targets but
        // still expose this full insertion line on their canvas-facing side.
        let sidebar = self
            .dividers
            .iter()
            .filter(|d| d.band)
            .filter(|d| {
                let mut body = d.parent;
                match (d.axis, d.reversed) {
                    (Axis::Horizontal, false) => body.width = d.bounds.x - body.x,
                    (Axis::Horizontal, true) => {
                        body.width -= d.bounds.x + d.bounds.width - body.x;
                        body.x = d.bounds.x + d.bounds.width;
                    }
                    (Axis::Vertical, false) => body.height = d.bounds.y - body.y,
                    (Axis::Vertical, true) => {
                        body.height -= d.bounds.y + d.bounds.height - body.y;
                        body.y = d.bounds.y + d.bounds.height;
                    }
                }
                let contains = |b: Bounds| body.contains(b.x + b.width * 0.5, b.y + b.height * 0.5);
                self.groups
                    .iter()
                    .any(|g| !g.floating && contains(g.bounds))
                    || (d.axis == Axis::Horizontal
                        && if d.reversed {
                            x <= d.bounds.x + d.bounds.width
                        } else {
                            x >= d.bounds.x
                        }
                        && self.collapsed.iter().any(|c| contains(c.bounds)))
            })
            .map(|d| (d.bounds.distance_to([x, y]), d))
            .filter(|(distance, _)| *distance <= WORKSPACE_PROXIMITY && *distance < screen_distance)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, divider)) = sidebar {
            let mut line = divider.bounds;
            if divider.axis == Axis::Horizontal {
                line.x += (line.width - 3.0) * 0.5;
                line.width = 3.0;
            } else {
                line.y += (line.height - 3.0) * 0.5;
                line.height = 3.0;
            }
            return Some(DropHint {
                target: DockTarget::BesideBand { band: divider.id },
                bounds: line,
            });
        }
        (screen_distance <= WORKSPACE_PROXIMITY).then(|| {
            let outer = !matches!(screen_edge, Edge::Top | Edge::Bottom)
                || screen_distance <= PANEL_SNAP_DISTANCE;
            let bounds = if outer {
                dock_screen
            } else {
                Bounds {
                    height: self.work_area.height + self.status.height,
                    ..self.work_area
                }
            };
            DropHint {
                target: DockTarget::Edge {
                    edge: screen_edge,
                    outer,
                },
                bounds: edge_line(bounds, screen_edge),
            }
        })
    }
}

fn finite_extent(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

fn tab_min_width(node: &DockNode, layout: &DockLayout) -> f32 {
    node_width(node, layout, DockLayout::group_min_width)
}

fn tab_preferred_width(node: &DockNode, layout: &DockLayout) -> f32 {
    node_width(node, layout, DockLayout::group_preferred_width)
}

fn node_width(node: &DockNode, layout: &DockLayout, group_width: impl Fn(&DockLayout, u32) -> f32 + Copy) -> f32 {
    if layout.is_collapsed(node.id()) {
        return TILE_SIZE;
    }
    expanded_node_width(node, layout, group_width)
}

fn expanded_node_width(node: &DockNode, layout: &DockLayout, group_width: impl Fn(&DockLayout, u32) -> f32 + Copy) -> f32 {
    match node {
        DockNode::Tabs { id, .. } => group_width(layout, *id),
        DockNode::Split {
            axis,
            first,
            second,
            ..
        } => {
            let a = node_width(first, layout, group_width);
            let b = node_width(second, layout, group_width);
            if *axis == Axis::Horizontal && (a > 0.0 || b > 0.0) {
                a + b + WORKSPACE_SPACING
            } else {
                a.max(b)
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RibbonWidthMode {
    Min,
    ResizeFloor,
    Preferred,
}

fn ribbon_preferred_width(node: &DockNode, ribbon_axis: Axis, length: f32, layout: &DockLayout) -> f32 {
    ribbon_cross_width(node, ribbon_axis, length, layout, false, RibbonWidthMode::Preferred)
}

fn ribbon_cross_width(node: &DockNode, ribbon_axis: Axis, length: f32, layout: &DockLayout, open_columns: bool, mode: RibbonWidthMode) -> f32 {
    if layout.is_collapsed(node.id()) {
        return TILE_SIZE + if open_columns {
            layout.open_stack_column(node.id()).map_or(0., |member| {
                expanded_ribbon_cross_width(node.find(member).unwrap(), ribbon_axis, length, layout, false, mode) + WORKSPACE_SPACING
            })
        } else { 0. };
    }
    expanded_ribbon_cross_width(node, ribbon_axis, length, layout, open_columns, mode)
}

fn expanded_ribbon_cross_width(node: &DockNode, ribbon_axis: Axis, length: f32, layout: &DockLayout, open_columns: bool, mode: RibbonWidthMode) -> f32 {
    let group_width: fn(&DockLayout, u32) -> f32 = if mode == RibbonWidthMode::Preferred {
        DockLayout::group_preferred_width
    } else {
        DockLayout::group_min_width
    };
    let minimum = match node {
        DockNode::Tabs { id, panels, active, .. }
            if panels.len() == 1 && active.kind() == PanelKind::Tiles =>
        {
            let config = layout.panel(*active).unwrap();
            if ribbon_axis == Axis::Vertical && (mode == RibbonWidthMode::Min || layout.fit_height_groups.contains(id)) {
                config.tile_style.size()[0]
            } else {
                toolbar_cross_extent(length, config.tiles(), config.tile_style, ribbon_axis)
            }
        }
        DockNode::Tabs { panels, active, .. } if panels.iter().any(|p| p.kind() == PanelKind::Tiles) => {
            if ribbon_axis == Axis::Horizontal && panels.iter().all(|p| p.kind() == PanelKind::Tiles) {
                let config = layout.panel(*active).unwrap();
                let [w, h] = config.tile_style.size();
                let gap = config.tile_style.gap();
                let lanes = toolbar_lanes_in(
                    (length - 2.0 * TOOLBAR_PADDING).max(1.0),
                    config.tiles(),
                    w,
                    gap,
                    ribbon_axis,
                );
                lanes as f32 * (h + gap) - gap + 2.0 * TOOLBAR_PADDING + TAB_BAR_HEIGHT
            } else {
                panels
                    .iter()
                    .filter_map(|p| layout.panel(*p).ok())
                    .filter(|p| p.id.kind() == PanelKind::Tiles)
                    .map(|p| p.tile_style.size()[usize::from(ribbon_axis == Axis::Horizontal)])
                    .fold(TILE_SIZE, f32::max)
                    + 2.0 * TOOLBAR_PADDING
                    + if ribbon_axis == Axis::Horizontal {
                        TAB_BAR_HEIGHT
                    } else {
                        0.0
                    }
            }
        }
        DockNode::Tabs { .. } => 0.0,
        DockNode::Split {
            axis,
            fraction,
            first,
            second,
            ..
        } => {
            if *axis == ribbon_axis {
                let usable = (length - WORKSPACE_SPACING).max(0.0);
                let first_length = if *axis == Axis::Horizontal {
                    split_size(
                        usable,
                        *fraction,
                        tab_min_width(first, layout),
                        tab_min_width(second, layout),
                    )
                } else {
                    usable * fraction
                };
                ribbon_cross_width(first, ribbon_axis, first_length, layout, open_columns, mode).max(ribbon_cross_width(
                    second,
                    ribbon_axis,
                    usable - first_length,
                    layout,
                    open_columns,
                    mode,
                ))
            } else {
                let a = ribbon_cross_width(first, ribbon_axis, length, layout, open_columns, mode);
                let b = ribbon_cross_width(second, ribbon_axis, length, layout, open_columns, mode);
                if a == 0.0 && b == 0.0 {
                    0.0
                } else {
                    a + b + WORKSPACE_SPACING
                }
            }
        }
    };
    if ribbon_axis == Axis::Vertical
        && let DockNode::Tabs { id, .. } = node
    {
        minimum.max(group_width(layout, *id))
    } else {
        minimum
    }
}
fn stacked_heights(node: &DockNode, layout: &DockLayout) -> [f32; 3] {
    match node {
        DockNode::Tabs { panels, active, .. } => {
            let minimum = layout.group_min_body_height(panels);
            let heights = [minimum.min(TILE_SIZE), minimum, layout.group_content_height(panels).unwrap_or(TILE_SIZE)];
            let chrome = if panels.len() == 1 && layout.panel(*active).is_ok_and(|p| p.hide_tab) {
                PANEL_GRIP_HEIGHT
            } else { TAB_BAR_HEIGHT };
            heights.map(|height| chrome + height)
        }
        DockNode::Split { axis, first, second, .. } => {
            let a = stacked_heights(first, layout);
            let b = stacked_heights(second, layout);
            std::array::from_fn(|i| if *axis == Axis::Vertical {
                a[i] + b[i] + WORKSPACE_SPACING
            } else { a[i].max(b[i]) })
        }
    }
}
fn split_size(usable: f32, fraction: f32, a: f32, b: f32) -> f32 {
    if a + b <= usable {
        (usable * fraction).clamp(a, usable - b)
    } else {
        usable * a / (a + b)
    }
}

fn find_tab(node: &DockNode, panel: Panel) -> Option<(u32, usize, usize)> {
    match node {
        DockNode::Tabs { id, panels, .. } => panels
            .iter()
            .position(|p| *p == panel)
            .map(|index| (*id, index, panels.len())),
        DockNode::Split { first, second, .. } => {
            find_tab(first, panel).or_else(|| find_tab(second, panel))
        }
    }
}
// Expand only the target branch. Horizontal siblings keep their width;
// vertical siblings share the wider column, keeping their height fractions.
fn resize_node_extent(
    node: &mut DockNode,
    group: u32,
    dimension: Axis,
    width: f32,
    delta: f32,
) -> bool {
    if let DockNode::Tabs { id, .. } = node {
        return *id == group;
    }
    let DockNode::Split {
        axis,
        fraction,
        first,
        second,
        ..
    } = node
    else {
        unreachable!()
    };
    if *axis != dimension {
        return resize_node_extent(first, group, dimension, width, delta)
            || resize_node_extent(second, group, dimension, width, delta);
    }
    let usable = (width - WORKSPACE_SPACING).max(0.0);
    let first_width = usable * *fraction;
    if resize_node_extent(first, group, dimension, first_width, delta) {
        *fraction = (first_width + delta) / (usable + delta);
        true
    } else if resize_node_extent(second, group, dimension, usable - first_width, delta) {
        *fraction = first_width / (usable + delta);
        true
    } else {
        false
    }
}

pub(crate) fn tab_insertion_line(group: &GroupPlacement, tabs: &[TabHit], index: usize) -> Bounds {
    let b = group.bounds;
    let slot = tabs
        .iter()
        .find(|t| t.group == group.id && t.index == index)
        .map(|t| t.bounds.x)
        .or_else(|| {
            tabs.iter()
                .filter(|t| t.group == group.id)
                .max_by_key(|t| t.index)
                .map(|t| t.bounds.x + t.bounds.width)
        })
        .unwrap_or(b.x);
    // Reserve the fixed 20px grip, including the full
    // marker width. Off-screen/wrapped tabs never hide an append indicator.
    Bounds {
        x: (slot - 1.5).clamp(b.x, b.x + (b.width - 23.0).max(0.0)),
        y: b.y,
        width: 3.0,
        height: TAB_BAR_HEIGHT.min(b.height),
    }
}

fn nearest_edge(b: Bounds, x: f32, y: f32) -> (f32, Edge) {
    [
        (x - b.x, Edge::Left),
        (b.x + b.width - x, Edge::Right),
        (y - b.y, Edge::Top),
        (b.y + b.height - y, Edge::Bottom),
    ]
    .into_iter()
    .min_by(|a, b| a.0.total_cmp(&b.0))
    .unwrap()
}
fn edge_line(mut b: Bounds, edge: Edge) -> Bounds {
    b.strip(edge, 3.0)
}
fn tabs_placement(
    node: &DockNode,
    bounds: Bounds,
    orientation: Axis,
    layout: &DockLayout,
    style: TileStyle,
) -> GroupPlacement {
    let DockNode::Tabs {
        id, panels, active, ..
    } = node
    else {
        unreachable!()
    };
    let standalone = panels.len() == 1;
    let config = layout.panel(*active).expect("validated panel");
    let tabs_visible = !standalone || (active.kind() != PanelKind::Tiles && !config.hide_tab);
    GroupPlacement {
        id: *id,
        bounds,
        corner_radii: [SURFACE_RADIUS; 4],
        panels: panels.clone(),
        tab_presentations: layout.tab_presentations(*id,bounds.width),
        active: *active,
        axis: orientation,
        tabs_visible,
        min_body_height: if active.kind() == PanelKind::Content { layout.group_min_body_height(panels) } else { 0. },
        footer_grip: (!tabs_visible && active.kind() == PanelKind::Content).then_some(Bounds {
            x: 0.0,
            y: (bounds.height - PANEL_GRIP_HEIGHT).max(0.0),
            width: bounds.width,
            height: PANEL_GRIP_HEIGHT.min(bounds.height),
        }),
        scrolls: layout.panel_scrolls(*active, bounds.height - if tabs_visible { TAB_BAR_HEIGHT } else if active.kind() == PanelKind::Content { PANEL_GRIP_HEIGHT } else { 0. }),
        floating: false,
        zen_kept: layout.shows_in_zen(*id),
        tiles: (active.kind() == PanelKind::Tiles).then(|| {
            toolbar_tile_layout(
                bounds.width,
                bounds.height - if tabs_visible { TAB_BAR_HEIGHT } else { 0.0 },
                orientation,
                config.tiles(),
                standalone,
                style,
            )
        }),
    }
}

fn resolve_node(
    node: &DockNode,
    bounds: Bounds,
    width_stage_height: f32,
    orientation: Axis,
    layout: &DockLayout,
    result: &mut ResolvedLayout,
    open_columns: bool,
) {
    let bounds=layout.native_bounds(bounds);
    if layout.is_collapsed(node.id()) {
        layout.resolve_stack(node, bounds, result, open_columns);
        return;
    }
    match node {
        DockNode::Tabs { active, .. } => {
            let style = layout.panel(*active).expect("validated panel").tile_style;
            result
                .groups
                .push(tabs_placement(node, bounds, orientation, layout, style));
        }
        DockNode::Split {
            id,
            axis,
            fraction,
            first,
            second,
        } => {
            let mut rest = bounds;
            let length = if *axis == Axis::Horizontal {
                bounds.width
            } else {
                bounds.height
            };
            let gap = length.min(WORKSPACE_SPACING);
            let edge = if *axis == Axis::Horizontal {
                Edge::Left
            } else {
                Edge::Top
            };
            let usable = length - gap;
            let mut first_size = if *axis == Axis::Horizontal || *axis != orientation {
                let minimum = |node: &DockNode, preferred: bool| {
                    let group_width: fn(&DockLayout, u32) -> f32 = if preferred { DockLayout::group_preferred_width } else { DockLayout::group_min_width };
                    let tabs = if *axis == Axis::Horizontal {
                        node_width(node, layout, group_width)
                    } else {
                        0.0
                    };
                    let ribbon = if *axis != orientation {
                        ribbon_cross_width(
                            node,
                            orientation,
                            if orientation == Axis::Horizontal {
                                bounds.width
                            } else {
                                width_stage_height
                            },
                            layout,
                            open_columns,
                            if preferred { RibbonWidthMode::Preferred } else { RibbonWidthMode::Min },
                        )
                    } else {
                        0.0
                    };
                    tabs.max(ribbon)
                };
                let mut a = minimum(first, false);
                let mut b = minimum(second, false);
                if *axis == Axis::Horizontal {
                    let preferred_a = minimum(first, true);
                    let preferred_b = minimum(second, true);
                    if preferred_a + preferred_b <= usable {
                        a = preferred_a;
                        b = preferred_b;
                    }
                }
                split_size(usable, *fraction, a, b)
            } else if let Some(size) = layout.fitted_split(first, second, usable, bounds.width) {
                size
            } else {
                let a = stacked_heights(first, layout);
                let b = stacked_heights(second, layout);
                let tier = usize::from(a[1] + b[1] <= usable);
                split_size(usable, *fraction, a[tier], b[tier])
            };
            if *axis == Axis::Horizontal {
                if layout.is_collapsed(first.id()) && !(open_columns && layout.open_stack_column(first.id()).is_some()) {
                    first_size = TILE_SIZE.min(usable);
                } else if layout.is_collapsed(second.id()) && !(open_columns && layout.open_stack_column(second.id()).is_some()) {
                    first_size = (usable - TILE_SIZE).max(0.);
                }
            }
            let a = rest.strip(edge, first_size);
            let divider = layout.native_bounds(rest.strip(edge, gap));
            result.dividers.push(Divider {
                fixed: false,
                owner_side: None,
                id: *id,
                band: false,
                axis: *axis,
                bounds: divider,
                parent: bounds,
                reversed: false,
            });
            let stage_usable=(width_stage_height-WORKSPACE_SPACING).max(0.);
            let first_height=if *axis==Axis::Vertical {stage_usable*fraction}else{width_stage_height};
            let second_height=if *axis==Axis::Vertical {stage_usable*(1.-fraction)}else{width_stage_height};
            resolve_node(first, a, first_height, orientation, layout, result, open_columns);
            resolve_node(second, rest, second_height, orientation, layout, result, open_columns);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measured_paint_stacks() -> DockLayout {
        let mut layout = crate::WorkspacePreset::Illustrator.layout(crate::Platform::Windows);
        layout.collapsed.clear();
        layout.measurements = [
            (Panel::Brushes, 400., Some(PanelScrollMeasurement { fixed_height: 0., unit_height: 40. })),
            (Panel::ToolSettings, 500., Some(PanelScrollMeasurement { fixed_height: 0., unit_height: 0. })),
            (Panel::Color, 300., None),
            (Panel::Navigator, 180., Some(PanelScrollMeasurement { fixed_height: 44., unit_height: 0. })),
            (Panel::Properties, 240., Some(PanelScrollMeasurement { fixed_height: 0., unit_height: 0. })),
            (Panel::Layers, 500., Some(PanelScrollMeasurement { fixed_height: 92., unit_height: 40. })),
        ].into_iter().map(|(panel, content_height, scroll)| PanelMeasurement {
            minimum_height: None, panel, tab_widths: [0.; 2], content_height, scroll,
        }).collect();
        layout
    }

    #[test]
    fn paint_stack_divider_tracks_pointer_when_preferred_heights_do_not_fit() {
        let layout = measured_paint_stacks();
        let viewport = [1280., 560.];
        let before = layout.resolve(viewport[0], viewport[1]);
        let divider = before.dividers.iter().find(|divider| divider.id == 13).unwrap();
        let DockNode::Split { first, second, .. } = layout.node(13).unwrap() else { panic!("Properties/Layers split") };
        let a = stacked_heights(first, &layout);
        let b = stacked_heights(second, &layout);
        let usable = divider.parent.height - divider.bounds.height;
        assert!(a[1] + b[1] <= usable && usable < a[2] + b[2], "Properties {a:?}, Layers {b:?}, usable {usable}");
        let center = [divider.bounds.x + divider.bounds.width * 0.5, divider.bounds.y + divider.bounds.height * 0.5];
        for delta in [-40., 40.] {
            let mut changed = layout.clone();
            changed.resize(13, [center[0], center[1] + delta], viewport).unwrap();
            let after = changed.resolve(viewport[0], viewport[1]);
            let moved = group(&after, Panel::Properties).height - group(&before, Panel::Properties).height;
            assert!((moved - delta).abs() < 0.001, "Properties divider moved {moved} for pointer delta {delta}");
            assert!(group(&after, Panel::Properties).height >= a[1]);
            assert!(group(&after, Panel::Layers).height >= b[1]);
            for panel in [Panel::Color, Panel::Navigator] {
                assert_eq!(group(&after, panel).height, group(&before, panel).height);
            }
            assert_eq!(changed.fit_height_groups, layout.fit_height_groups);
        }
    }

    #[test]
    fn paint_stack_fitted_heights_stay_unchanged() {
        let layout = measured_paint_stacks();
        let heights = [480., 560., 640., 720., 900., 1200.].map(|height| {
            let resolved = layout.resolve(1280., height);
            [group(&resolved, Panel::Color).height, group(&resolved, Panel::Navigator).height]
        });
        assert_eq!(heights, [[324., 116.], [336., 116.], [336., 160.], [336., 216.], [336., 216.], [336., 216.]]);
    }

    #[test]
    fn reopened_panels_have_legal_docks_and_monitors_default_to_right() {
        for panel in Panel::ALL {
            let mut layout=DockLayout::editor_default();layout.set_panel_visible(panel,false).unwrap();layout.set_panel_visible(panel,true).unwrap();layout.validate().unwrap();
            let group=layout.panel_group(panel).unwrap();let band=layout.bands.iter().find(|b|b.root.group_for(panel).is_some()).unwrap();
            if panel.kind()==PanelKind::Content {assert!(matches!(band.edge,Edge::Left|Edge::Right),"{panel:?}");}
            if matches!(panel,Panel::Histogram|Panel::Waveform) {assert_eq!(band.edge,Edge::Right);layout.move_panel([1000.,800.],panel,DockTarget::Tab{group,index:None}).unwrap();}
        }
    }


    #[test]
    fn editor_default_has_complete_tools_and_independent_command_ribbon() {
        use crate::CommandId::*;
        let layout = DockLayout::editor_default();
        layout.validate().unwrap();
        assert_eq!(
            serde_json::from_str::<DockLayout>(&serde_json::to_string(&layout).unwrap()).unwrap(),
            layout
        );
        let commands = |panel| {
            layout
                .panel(panel)
                .unwrap()
                .tiles()
                .iter()
                .filter_map(|t| {
                    if let ToolbarControl::Command { command } = t.control {
                        Some(command)
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            commands(Panel::Toolbar),
            [
                Pen, Pencil, Brush, Eraser, Airbrush, Blend, Liquify, Lasso,
                AutoSelect, Fill, Gradient, Move, Figure, Ruler, Hand, Zoom, Eyedropper
            ]
        );
        assert_eq!(
            commands(Panel::Commands),
            [
                NewDocument,
                OpenDocument,
                SaveDocument,
                Undo,
                Redo,
                ClearLayer,
                FillSelection,
                ScaleRotate,
                FlipHorizontal
            ]
        );
        let tools = layout.panel(Panel::Toolbar).unwrap().tiles();
        assert_eq!(tools[5].control, ToolbarControl::ToolSlot { slot: crate::ToolSlotId::Retouch });
        assert_eq!(tools[8].control, ToolbarControl::Divider);
        assert_eq!(tools[13].control, ToolbarControl::Divider);
        assert_eq!(tools.last().unwrap().control, ToolbarControl::Color);
        let settings_group = layout.panel_group(Panel::ToolSettings).unwrap();
        assert_eq!(layout.panel(Panel::ToolSettings).unwrap().canonical_title(), "Tool");
        assert_eq!(crate::PanelControl::ToolSettings.canonical_label().as_ref(), "Tool");
        let DockNode::Tabs { panels, active, .. } = layout.node(settings_group).unwrap() else {
            panic!("Tool tab group");
        };
        assert_eq!(panels, &[Panel::ToolSettings, Panel::Sizes]);
        assert_eq!(*active, Panel::ToolSettings);
        for viewport in [[1600., 1200.], [1200., 900.], [900., 640.], [640., 480.]] {
            let r = layout.resolved(viewport);
            assert!(
                r.work_area.width > 0. && r.work_area.height > 0.,
                "{viewport:?}: {r:?}"
            );
            let toolbar = group(&r, Panel::Toolbar);
            let brushes = group(&r, Panel::Brushes);
            let settings = group(&r, Panel::ToolSettings);
            let sizes = group(&r, Panel::Sizes);
            let color = group(&r, Panel::Color);
            let nav = group(&r, Panel::Navigator);
            let properties = group(&r, Panel::Properties);
            let layers = group(&r, Panel::Layers);
            let command = group(&r, Panel::Commands);
            assert!(toolbar.x + toolbar.width < brushes.x);
            assert_eq!(brushes.x, settings.x);
            assert_eq!(settings, sizes);
            assert_eq!(settings.x, color.x);
            assert!(brushes.y + brushes.height < settings.y);
            assert!(settings.y + settings.height < color.y);
            // Before tabbing Brush size, this column had two vertical pairs:
            // Set/Settings (44%) and Sizes/Color (56%). Recover the removed
            // panel and divider for Tool Set without resizing its neighbors.
            let height = color.y + color.height - brushes.y;
            let upper = (height - WORKSPACE_SPACING) * 0.44 - WORKSPACE_SPACING;
            let lower = (height - WORKSPACE_SPACING) * 0.56 - WORKSPACE_SPACING;
            assert!((settings.height - upper * 0.44).abs() < 1.);
            assert!((color.height - lower * 0.62).abs() < 1.);
            assert!((brushes.height - upper * 0.56 - lower * 0.38 - WORKSPACE_SPACING).abs() < 1.);
            assert!(nav.y + nav.height < properties.y);
            assert!(properties.y + properties.height < layers.y);
            assert_eq!(group(&r, Panel::Stats), nav);
            assert_eq!(group(&r, Panel::Adjustments), properties);
            assert!(command.x > brushes.x + brushes.width);
            assert!(command.x + command.width < nav.x);
            assert!(brushes.width >= TOOL_PANEL_MIN_WIDTH && layers.width >= LAYERS_MIN_WIDTH);
            for panel in [Panel::Toolbar, Panel::Commands] {
                let g = r.groups.iter().find(|g| g.active == panel).unwrap();
                assert!(!g.tabs_visible);
                let t = toolbar_tile_layout(
                    g.bounds.width,
                    g.bounds.height,
                    g.axis,
                    layout.panel(panel).unwrap().tiles(),
                    true,
                    TileStyle::Small,
                );
                for b in t.tiles {
                    assert_tile_fits(b, [g.bounds.width + 0.01, g.bounds.height + 0.01]);
                    assert!(b.intersection(t.grip.unwrap()).is_none());
                }
            }
        }
    }

    #[test]
    fn editor_navigator_height_comes_from_layers_not_properties() {
        let layout = DockLayout::editor_default();
        let mut previous = layout.clone();
        for (id, prior) in [(12, 0.5), (13, 0.4)] {
            let DockNode::Split { fraction, .. } = previous.node_mut(id).unwrap() else {
                panic!("right sidebar split");
            };
            *fraction = prior;
        }
        for [width, height] in [[1600., 1200.], [1200., 900.], [900., 640.], [640., 480.]] {
            let resolve = |layout: &DockLayout| {
                layout.workspace(width, height, crate::HEADER_HEIGHT, crate::STATUS_HEIGHT)
            };
            let old = resolve(&previous);
            let new = resolve(&layout);
            let gained =
                group(&new, Panel::Navigator).height - group(&old, Panel::Navigator).height;
            let released = group(&old, Panel::Layers).height - group(&new, Panel::Layers).height;
            assert!(gained > 0. && (gained - released).abs() < 1.);
            assert!(
                (group(&new, Panel::Properties).height - group(&old, Panel::Properties).height)
                    .abs()
                    < 1.,
                "Properties only permits subpixel split rounding"
            );
            for panel in [
                Panel::Toolbar,
                Panel::Commands,
                Panel::Brushes,
                Panel::ToolSettings,
                Panel::Sizes,
                Panel::Color,
            ] {
                assert_eq!(group(&new, panel), group(&old, panel));
            }
        }
    }

    #[test]
    fn restored_builtin_toolbar_keeps_default_identity_and_literal_custom_names() {
        let mut layout = DockLayout::default();
        let old_tools = layout.panel(Panel::Toolbar).unwrap().clone();
        let custom = layout
            .add_toolbar(None, "Commands", &[ToolbarControl::Color])
            .unwrap();
        layout
            .restore_builtin_toolbar(Panel::Commands, None)
            .unwrap();
        assert_eq!(layout.panel(Panel::Toolbar).unwrap(), &old_tools);
        assert_eq!(layout.panel(custom).unwrap().canonical_title(), "Commands");
        assert!(layout.panel(Panel::Commands).unwrap().custom_name().is_none());
        for language in crate::UiLanguage::ALL {
            let localization = crate::Localizer::shared(language);
            assert_eq!(layout.panel(Panel::Commands).unwrap().title_localized(&localization), Panel::Commands.localized_label(&localization).as_ref());
            assert_eq!(layout.panel(custom).unwrap().title_localized(&localization), "Commands");
        }
        assert_eq!(
            layout.group_edge(layout.panel_group(Panel::Commands).unwrap()),
            Some(Edge::Top)
        );
        let controls = |layout: &DockLayout| {
            layout
                .panel(Panel::Commands)
                .unwrap()
                .tiles()
                .iter()
                .map(|t| t.control)
                .collect::<Vec<_>>()
        };
        assert_eq!(controls(&layout), controls(&DockLayout::editor_default()));
        let saved = serde_json::to_string(&layout).unwrap();
        assert_eq!(serde_json::from_str::<DockLayout>(&saved).unwrap(), layout);
        layout
            .restore_builtin_toolbar(Panel::Commands, None)
            .unwrap();
        assert_eq!(serde_json::to_string(&layout).unwrap(), saved);
        layout.validate().unwrap();
    }

    #[test]
    fn editor_reset_preserves_customization_and_avoids_old_allocator_collisions() {
        for initial in [DockLayout::default(), DockLayout::editor_default()] {
            for delete in [None, Some(Panel::Toolbar), Some(Panel::Commands)] {
                let mut layout = initial.clone();
                let custom = layout
                    .add_toolbar(None, "My commands", &[ToolbarControl::Color])
                    .unwrap();
                layout
                    .set_tile_style(custom, TileStyle::Large, [1200., 900.])
                    .unwrap();
                if let Some(panel) = delete.filter(|p| layout.panel(*p).is_ok()) {
                    layout.delete_toolbar(panel).unwrap();
                }
                let configs = layout.panels.clone();
                layout.reset_docking(crate::Platform::Gtk).unwrap();
                layout.validate().unwrap();
                assert_eq!(layout.panels, configs);
                assert!(layout.panel_group(custom).is_some());
                let properties = layout.panel_group(Panel::Properties).unwrap();
                assert_eq!(
                    layout.group_panels(properties).unwrap(),
                    [Panel::Properties, Panel::Adjustments]
                );
                assert_eq!(
                    layout
                        .group_panels(layout.panel_group(Panel::Layers).unwrap())
                        .unwrap(),
                    [Panel::Layers]
                );
                assert!(layout.next_id > initial.next_id);
                let json = serde_json::to_string(&layout).unwrap();
                assert_eq!(serde_json::from_str::<DockLayout>(&json).unwrap(), layout);
                layout.add_toolbar(None, "After reset", &[]).unwrap();
                layout.validate().unwrap();
            }
        }
    }

    #[test]
    fn dividers_at_wrapped_row_edges_take_no_space() {
        let style = TileStyle::Medium;
        let [along, across] = style.size();
        let gap = style.gap();
        let tile = |id, control| ToolbarTile::new(id, control);
        let command = ToolbarControl::Command { command: crate::CommandId::Undo };
        let width = 4. * (along + gap) + TOOLBAR_GRIP_SIZE + gap;
        for (tiles, hidden) in [
            ((0..4).map(|id| tile(id, command)).chain([tile(4, ToolbarControl::Divider), tile(5, command)]).collect::<Vec<_>>(), 4),
            ((0..3).map(|id| tile(id, command)).chain([tile(3, ToolbarControl::Divider), tile(4, command), tile(5, command)]).collect(), 3),
        ] {
            let layout = toolbar_tile_layout(width, 2. * (across + gap), Axis::Horizontal, &tiles, true, style);
            for (index, bounds) in layout.tiles.iter().enumerate() {
                let divider = tiles[index].control == ToolbarControl::Divider;
                assert_eq!(bounds.width == 0., divider && index == hidden, "{index}: {bounds:?}");
            }
            let second = layout.tiles.iter().filter(|b| b.width > 0. && b.y > 0.).map(|b| b.x).fold(f32::INFINITY, f32::min);
            assert_eq!(second, 0., "the wrapped row starts with a tile");
        }
        let middle = [tile(0, command), tile(1, ToolbarControl::Divider), tile(2, command)];
        let layout = toolbar_tile_layout(width, across, Axis::Horizontal, &middle, true, style);
        assert_eq!(layout.tiles[1].width, TOOLBAR_DIVIDER_SIZE);
    }

    #[test]
    fn compact_dividers_share_wrap_geometry_and_stable_drop_slots() {
        let tiles: Vec<_> = (0..9)
            .map(|id| ToolbarTile::new(
                id,
                if id % 3 == 2 {
                    ToolbarControl::Divider
                } else {
                    ToolbarControl::Color
                },
            ))
            .collect();
        for axis in [Axis::Horizontal, Axis::Vertical] {
            for style in [TileStyle::Small, TileStyle::Large, TileStyle::Labeled] {
                let [w, h] = style.size();
                let along = if axis == Axis::Horizontal { w } else { h };
                for length in [along * 3. + 72., along * 6. + 72., 1000.0] {
                    let thickness = toolbar_cross_extent(length, &tiles, style, axis);
                    let (width, height) = if axis == Axis::Horizontal {
                        (length, thickness)
                    } else {
                        (thickness, length)
                    };
                    let layout = toolbar_tile_layout(width, height, axis, &tiles, true, style);
                    assert_eq!(layout.tiles.len(), tiles.len());
                    assert_eq!(layout.insertion.len(), tiles.len() + 1);
                    let hidden = |index: usize| tiles[index].control == ToolbarControl::Divider && layout.tiles[index].width == 0.;
                    for (index, (tile, b)) in tiles.iter().zip(&layout.tiles).enumerate() {
                        assert_tile_fits(*b, [width, height]);
                        assert!(b.intersection(layout.grip.unwrap()).is_none());
                        assert_eq!(
                            if axis == Axis::Horizontal {
                                b.width
                            } else {
                                b.height
                            },
                            if hidden(index) { 0. } else { toolbar_item_span(tile, along, style.gap(), axis, f32::INFINITY).preferred }
                        );
                        let line = layout.insertion[index];
                        let point = [line.x + line.width * 0.5, line.y + line.height * 0.5];
                        let slot = layout.drop_slot(point, width, height).unwrap().0;
                        assert!(slot == index || (index > 0 && hidden(index - 1) && slot == index - 1), "{index}: {slot}");
                    }
                }
            }
        }
    }

    #[test]
    fn content_panels_respect_their_tile_minimums_when_floating_or_docked() {
        assert_eq!(PANEL_MIN_WIDTH - 2. * PANEL_CONTENT_INSET, 6. * TILE_SIZE + 5. * TILE_GAP);
        for (panel, minimum) in [(Panel::Brushes, TOOL_PANEL_MIN_WIDTH),
            (Panel::ToolSettings, PANEL_MIN_WIDTH), (Panel::Palettes, PANEL_MIN_WIDTH),
            (Panel::Histogram, PANEL_MIN_WIDTH), (Panel::Waveform, PANEL_MIN_WIDTH),
            (Panel::Properties, PANEL_MIN_WIDTH), (Panel::Adjustments, PANEL_MIN_WIDTH), (Panel::Proof, PANEL_MIN_WIDTH)] {
            let viewport = [1200., 900.];
            let mut layout = DockLayout::default();
            let bounds = |layout: &DockLayout| layout.resolved(viewport).groups.into_iter()
                .find(|g| g.panels.contains(&panel)).unwrap().bounds;
            layout.set_panel_visible(panel, true).unwrap();
            layout.move_panel(viewport, panel, DockTarget::Float { position: [400., 200.] }).unwrap();
            let group = layout.panel_group(panel).unwrap();
            layout.resize_floating(group, ResizeEdge::Right, bounds(&layout), [-1000., 0.], viewport).unwrap();
            assert_eq!(bounds(&layout).width, minimum);
            layout.move_panel(viewport, panel, DockTarget::Edge { edge: Edge::Left, outer: false }).unwrap();
            layout.bands.iter_mut().find(|b| find_tab(&b.root, panel).is_some()).unwrap().extent = 1.;
            assert_eq!(bounds(&layout).width, minimum);
        }
    }

    #[test]
    fn layers_minimum_survives_dock_and_floating_resize() {
        let mut layout = DockLayout::default();
        layout.bands.iter_mut().find(|b| b.id == 7).unwrap().extent = 45.;
        let r = layout.workspace(1200., 900., crate::HEADER_HEIGHT, crate::STATUS_HEIGHT);
        let row = r.groups.iter().find(|g| g.active == Panel::Layers).unwrap();
        assert_eq!(row.bounds.width, PANEL_MIN_WIDTH);
        layout
            .move_panel(
                [1200., 900.],
                Panel::Layers,
                DockTarget::Float {
                    position: [600., 200.],
                },
            )
            .unwrap();
        let r = layout.workspace(1200., 900., crate::HEADER_HEIGHT, crate::STATUS_HEIGHT);
        let row = r.groups.iter().find(|g| g.active == Panel::Layers).unwrap();
        let right = row.bounds.x + row.bounds.width;
        layout
            .resize_floating(
                row.id,
                ResizeEdge::Left,
                row.bounds,
                [1000., 0.],
                [1200., 900.],
            )
            .unwrap();
        let r = layout.workspace(1200., 900., crate::HEADER_HEIGHT, crate::STATUS_HEIGHT);
        let row = r.groups.iter().find(|g| g.active == Panel::Layers).unwrap();
        assert_eq!(row.bounds.width, LAYERS_MIN_WIDTH);
        assert_eq!(row.bounds.x + row.bounds.width, right);
    }

    #[test]
    fn floating_content_floors_apply_to_every_edge_and_restored_size() {
        let viewport = [1440., 1000.];
        let scroll = |fixed_height, unit_height| Some(PanelScrollMeasurement { fixed_height, unit_height });
        for (panel, natural, measurement, minimum) in [
            (Panel::Navigator, 213.5, scroll(44., 0.), 80.),
            (Panel::Layers, 10_000., scroll(92., 40.), 132.),
            (Panel::Properties, 157., scroll(0., 0.), 36.),
            (Panel::Adjustments, 3760., scroll(40., 64.), 104.),
            (Panel::Proof, 160., None, 36.),
            (Panel::Color, 300., None, 36.),
            (Panel::Palettes, 500., scroll(60., 38.), 136.),
            (Panel::Palettes, 60., scroll(60., 38.), 136.),
            (Panel::Histogram, 260., None, 36.),
        ] {
            for footer in [false, true] {
                let mut initial = DockLayout::default();
                initial.set_panel_visible(panel, true).unwrap();
                initial.panel_mut(panel).unwrap().hide_tab = footer;
                initial.measurements = vec![PanelMeasurement { minimum_height: None, panel, tab_widths:[0.;2], content_height: natural, scroll: measurement }];
                initial.move_panel(viewport, panel, DockTarget::Float { position: [400., 100.] }).unwrap();
                let id = initial.panel_group(panel).unwrap();
                let placement = |l: &DockLayout| l.resolved(viewport).groups.into_iter().find(|g| g.id == id).unwrap();
                let start = placement(&initial);
                for (edge, delta) in [
                    (ResizeEdge::Left, [10_000., 0.]), (ResizeEdge::Right, [-10_000., 0.]),
                    (ResizeEdge::Top, [0., 10_000.]), (ResizeEdge::Bottom, [0., -10_000.]),
                    (ResizeEdge::TopLeft, [10_000., 10_000.]), (ResizeEdge::TopRight, [-10_000., 10_000.]),
                    (ResizeEdge::BottomLeft, [10_000., -10_000.]), (ResizeEdge::BottomRight, [-10_000., -10_000.]),
                ] {
                    let mut layout = initial.clone();
                    layout.resize_floating(id, edge, start.bounds, delta, viewport).unwrap();
                    let g = placement(&layout);
                    let content = g.body().height - g.footer_grip.map_or(0., |b| b.height);
                    assert!(content + 0.001 >= minimum, "{panel:?} {edge:?} footer={footer}: {:?}", g.bounds);
                    if matches!(panel, Panel::Properties | Panel::Adjustments | Panel::Proof) {
                        assert!(g.bounds.width >= PANEL_MIN_WIDTH);
                    }
                    if measurement.is_none() {
                        layout.measurements[0].content_height += 1000.;
                        let grown = placement(&layout);
                        assert_eq!(grown.bounds, g.bounds);
                        assert!(grown.min_body_height > g.min_body_height);
                    }
                }
                initial.floating[0].width = 1.;
                initial.floating[0].height = Some(1.);
                let durable = crate::durable_layout(&initial);
                let g = placement(&initial);
                assert!(g.body().height - g.footer_grip.map_or(0., |b| b.height) + 0.001 >= minimum);
                assert_eq!(crate::durable_layout(&initial), durable);
            }
        }
    }

    fn column_fixture(two_sections: bool) -> (DockLayout, [Panel; 4]) {
        let mut layout = DockLayout::default();
        let mut panels = [Panel::Toolbar; 4];
        for (i, panel) in panels.iter_mut().enumerate().skip(1) {
            *panel = layout
                .add_toolbar(None, &format!("Column {i}"), &[ToolbarControl::Color])
                .unwrap();
        }
        let tab = |id, panel| DockNode::Tabs {
            tab_style: crate::TabStyle::default(),
            id,
            panels: vec![panel],
            active: panel,
        };
        let horizontal = |id, fraction, first, second| DockNode::Split {
            id,
            axis: Axis::Horizontal,
            fraction,
            first: Box::new(first),
            second: Box::new(second),
        };
        let section = if two_sections {
            DockNode::Split {
                id: 107,
                axis: Axis::Vertical,
                fraction: 0.5,
                first: Box::new(horizontal(
                    108,
                    0.35,
                    tab(102, panels[0]),
                    tab(103, panels[1]),
                )),
                second: Box::new(horizontal(
                    109,
                    0.4,
                    tab(104, panels[2]),
                    tab(105, panels[3]),
                )),
            }
        } else {
            horizontal(
                107,
                0.15,
                tab(102, panels[0]),
                horizontal(108, 0.35, tab(103, panels[1]), tab(104, panels[2])),
            )
        };
        layout.bands = vec![DockBand {
            alignment: None,
            id: 99,
            edge: Edge::Left,
            extent: 612.0,
            root: DockNode::Split {
                id: 100,
                axis: Axis::Vertical,
                fraction: 0.2,
                first: Box::new(tab(101, Panel::Brushes)),
                second: Box::new(section),
            },
        }];
        layout.next_id = 110;
        layout.validate().unwrap();
        (layout, panels)
    }

    #[test]
    fn removing_nested_columns_reclaims_only_a_unique_multicolumn_section() {
        let viewport = [1600.0, 1600.0];
        for two_sections in [false, true] {
            for (index, merge) in (0..3).flat_map(|i| [(i, false), (i, true)]) {
                let (mut layout, panels) = column_fixture(two_sections);
                let before = layout.resolved(viewport);
                let removed = group(&before, panels[index]).width;
                let original_width = group(&before, Panel::Brushes).width;
                layout
                    .move_panel(
                        viewport,
                        panels[index],
                        if merge {
                            DockTarget::Tab {
                                group: layout.panel_group(panels[(index + 1) % 3]).unwrap(),
                                index: None,
                            }
                        } else {
                            DockTarget::Float {
                                position: [1000.0, 600.0],
                            }
                        },
                    )
                    .unwrap();
                let after = layout.resolved(viewport);
                assert!(
                    (group(&after, Panel::Brushes).width
                        - if two_sections {
                            original_width
                        } else {
                            original_width - removed - WORKSPACE_SPACING
                        })
                    .abs()
                        < 0.01
                );
                if !two_sections {
                    for (other, panel) in panels[..3].iter().enumerate() {
                        if other != index {
                            assert!(
                                (group(&after, *panel).width - group(&before, *panel).width).abs()
                                    < 0.01,
                                "surviving subcolumns retain their widths"
                            );
                        }
                    }
                }
                layout.validate().unwrap();
            }
        }
    }

    #[test]
    fn column_reclaim_recurses_through_stacked_rows_inside_subcolumns() {
        let (mut layout, panels) = column_fixture(false);
        *layout.node_mut(103).unwrap() = DockNode::Split {
            id: 110,
            axis: Axis::Vertical,
            fraction: 0.3,
            first: Box::new(DockNode::Tabs {
                tab_style: crate::TabStyle::default(),
                id: 111,
                panels: vec![Panel::Sizes],
                active: Panel::Sizes,
            }),
            second: Box::new(DockNode::Split {
                id: 112,
                axis: Axis::Horizontal,
                fraction: 0.45,
                first: Box::new(DockNode::Tabs {
                    tab_style: crate::TabStyle::default(),
                    id: 113,
                    panels: vec![panels[1]],
                    active: panels[1],
                }),
                second: Box::new(DockNode::Tabs {
                    tab_style: crate::TabStyle::default(),
                    id: 114,
                    panels: vec![panels[3]],
                    active: panels[3],
                }),
            }),
        };
        layout.next_id = 115;
        layout.validate().unwrap();
        let viewport = [1800.0, 1800.0];
        let before = layout.resolved(viewport);
        layout
            .move_panel(
                viewport,
                panels[1],
                DockTarget::Float {
                    position: [1200.0, 800.0],
                },
            )
            .unwrap();
        let after = layout.resolved(viewport);
        let removed = group(&before, panels[1]).width + WORKSPACE_SPACING;
        for panel in [Panel::Brushes, Panel::Sizes] {
            assert!(
                (group(&after, panel).width - group(&before, panel).width + removed).abs() < 0.01
            );
        }
        for panel in [panels[0], panels[2], panels[3]] {
            assert!((group(&after, panel).width - group(&before, panel).width).abs() < 0.01);
        }
    }

    #[test]
    fn column_shrinking_continues_after_each_nested_child_hits_its_minimum() {
        let (mut layout, panels) = column_fixture(false);
        layout.panel_mut(panels[1]).unwrap().tile_style = TileStyle::Large;
        layout.panel_mut(panels[2]).unwrap().tile_style = TileStyle::Large;
        let minimum = 36.0 + 72.0 + 72.0 + WORKSPACE_SPACING * 2.0;
        for requested in [600.0, 400.0, 300.0, 250.0, 220.0, 200.0, 192.0, 160.0] {
            layout.bands[0].extent = requested + WORKSPACE_SPACING;
            let resolved =
                layout.workspace(1600.0, 2000.0, crate::HEADER_HEIGHT, crate::STATUS_HEIGHT);
            let full_width = group(&resolved, Panel::Brushes).width;
            assert!(
                (full_width - requested.max(minimum)).abs() < 0.01,
                "requested={requested}, actual={full_width}"
            );
            for (i, panel) in panels[..3].iter().enumerate() {
                let width = group(&resolved, *panel).width;
                let min = if i == 0 { 36.0 } else { 72.0 };
                assert!(width + 0.01 >= min);
                if requested < minimum {
                    assert!((width - min).abs() < 0.01);
                }
            }
        }
        // Mixed content/ribbon minima compose before applying split ratios;
        // max(sum(tab minima), sum(tile minima)) would undercount this case.
        *layout.node_mut(103).unwrap() = DockNode::Tabs {
            tab_style: crate::TabStyle::default(),
            id: 103,
            panels: vec![Panel::Sizes],
            active: Panel::Sizes,
        };
        layout.fit_tabs(103);
        layout.measurements.push(PanelMeasurement {
            minimum_height: None, panel: Panel::Sizes,
            tab_widths:[80.0,36.],
            content_height: 100.0,
            scroll: None,
        });
        layout.bands[0].extent = 50.0;
        let resolved = layout.workspace(1600.0, 2000.0, crate::HEADER_HEIGHT, crate::STATUS_HEIGHT);
        assert_eq!(group(&resolved, Panel::Sizes).width, 100.0);
        assert_eq!(
            group(&resolved, Panel::Brushes).width,
            36.0 + 100.0 + 72.0 + 12.0
        );
    }

    #[test]
    fn sidebar_snap_has_distinct_panel_and_whole_stack_zones() {
        for edge in [Edge::Left, Edge::Right] {
            let mut layout = DockLayout::default();
            // Keep only the stacked Sizes/Brushes band and the Layers band.
            layout.set_panel_visible(Panel::Toolbar, false).unwrap();
            layout
                .bands
                .iter_mut()
                .find(|b| b.root.group_for(Panel::Layers).is_some())
                .unwrap()
                .edge = if edge == Edge::Left {
                Edge::Right
            } else {
                Edge::Left
            };
            let band = layout
                .bands
                .iter_mut()
                .find(|b| b.root.group_for(Panel::Sizes).is_some())
                .unwrap();
            band.edge = edge;
            let band_id = band.id;
            let r = layout.workspace(1600.0, 1000.0, crate::HEADER_HEIGHT, crate::STATUS_HEIGHT);
            let divider = r
                .dividers
                .iter()
                .find(|d| d.id == band_id && d.band)
                .unwrap();
            for panel in [Panel::Sizes, Panel::Brushes] {
                let g = r.groups.iter().find(|g| g.panels.contains(&panel)).unwrap();
                let y = g.bounds.y + g.bounds.height * 0.5;
                let boundary = if edge == Edge::Left {
                    g.bounds.x + g.bounds.width
                } else {
                    g.bounds.x
                };
                let sign = if edge == Edge::Left { 1.0 } else { -1.0 };
                let split = if edge == Edge::Left {
                    Edge::Right
                } else {
                    Edge::Left
                };
                for distance in [1.0, 20.0, 40.0] {
                    assert_eq!(
                        r.drop_hint(boundary + sign * distance, y, &[], true)
                            .unwrap()
                            .target,
                        DockTarget::Split {
                            group: g.id,
                            edge: split
                        }
                    );
                }
                let hint = r.drop_hint(boundary + sign * 60.0, y, &[], true).unwrap();
                assert_eq!(hint.target, DockTarget::BesideBand { band: band_id });
                assert_eq!(hint.bounds.height, divider.bounds.height);
                let mut moved = layout.clone();
                let old_width = r
                    .groups
                    .iter()
                    .find(|g| g.active == Panel::Layers)
                    .unwrap()
                    .bounds
                    .width;
                moved
                    .move_panel([1600.0, 1000.0], Panel::Layers, hint.target)
                    .unwrap();
                let after =
                    moved.workspace(1600.0, 1000.0, crate::HEADER_HEIGHT, crate::STATUS_HEIGHT);
                let layers = after
                    .groups
                    .iter()
                    .find(|g| g.active == Panel::Layers)
                    .unwrap();
                assert_eq!(layers.bounds.height, divider.bounds.height);
                assert_eq!(layers.bounds.width, old_width);
                assert_eq!(
                    moved.bands.iter().find(|b| b.id == band_id).unwrap().root,
                    layout.bands.iter().find(|b| b.id == band_id).unwrap().root
                );
                assert!(r.drop_hint(boundary + sign * 90.0, y, &[], true).is_none());
            }
        }
        let empty = DockLayout {
            bands: Vec::new(),
            ..Default::default()
        }
        .workspace(1200.0, 900.0, crate::HEADER_HEIGHT, crate::STATUS_HEIGHT);
        let top = empty.drop_hint(600.0, 0.0, &[], true).unwrap();
        assert_eq!(
            top.target,
            DockTarget::Edge {
                edge: Edge::Top,
                outer: true
            }
        );
        assert_eq!(top.bounds.y, crate::HEADER_HEIGHT);
        let mut layout = DockLayout::default();
        layout.set_panel_visible(Panel::Toolbar, false).unwrap();
        let r = layout.workspace(1200.0, 900.0, crate::HEADER_HEIGHT, crate::STATUS_HEIGHT);
        for edge in [Edge::Top, Edge::Bottom] {
            for (distance, outer) in [(1.0, true), (40.0, true), (41.0, false), (80.0, false)] {
                let y = if edge == Edge::Top {
                    crate::HEADER_HEIGHT + distance
                } else {
                    900.0 - distance
                };
                let hint = r.drop_hint(600.0, y, &[], true).unwrap();
                assert_eq!(hint.target, DockTarget::Edge { edge, outer });
                assert_eq!(
                    hint.bounds.width,
                    if outer { 1200.0 } else { r.work_area.width }
                );
                assert_eq!(hint.bounds.x, if outer { 0.0 } else { r.work_area.x });
            }
            let y = if edge == Edge::Top {
                crate::HEADER_HEIGHT + 81.0
            } else {
                819.0
            };
            assert!(r.drop_hint(600.0, y, &[], true).is_none());
        }
    }

    #[test]
    fn floating_toolbar_cycles_orient_grip_and_fit_all_tiles() {
        for viewport in [[1600.0, 1200.0], [420.0, 300.0]] {
            for style in [TileStyle::Small, TileStyle::Large, TileStyle::Labeled] {
                let mut layout = DockLayout::default();
                layout.panel_mut(Panel::Toolbar).unwrap().tile_style = style;
                layout
                    .move_panel(
                        viewport,
                        Panel::Toolbar,
                        DockTarget::Float {
                            position: [200.0, 150.0],
                        },
                    )
                    .unwrap();
                let group = layout.panel_group(Panel::Toolbar).unwrap();
                for mode in [
                    FloatingToolbarLayout::Vertical,
                    FloatingToolbarLayout::Horizontal,
                    FloatingToolbarLayout::Compact,
                ] {
                    layout.double_click_panel_handle(group, viewport).unwrap();
                    assert_eq!(layout.floating[0].toolbar_layout, mode);
                    let g = layout.resolved(viewport)
                        .groups
                        .into_iter()
                        .find(|g| g.id == group)
                        .unwrap();
                    let horizontal = mode == FloatingToolbarLayout::Horizontal;
                    assert_eq!(
                        g.axis,
                        if horizontal {
                            Axis::Horizontal
                        } else {
                            Axis::Vertical
                        }
                    );
                    let tiles = g.tiles.unwrap();
                    let grip = tiles.grip.unwrap();
                    if horizontal {
                        assert_eq!(
                            [grip.x, grip.y, grip.width, grip.height],
                            [g.bounds.width - 20.0, 0.0, 20.0, g.bounds.height]
                        );
                    } else {
                        assert_eq!(
                            [grip.x, grip.y, grip.width, grip.height],
                            [0.0, g.bounds.height - 20.0, g.bounds.width, 20.0]
                        );
                    }
                    for b in &tiles.tiles {
                        assert_tile_fits(*b, [g.bounds.width, g.bounds.height]);
                        assert!(b.intersection(grip).is_none());
                    }
                    if viewport[0] == 1600.0 {
                        if mode == FloatingToolbarLayout::Vertical {
                            assert!(tiles.tiles.iter().all(|b| b.x == 0.0));
                        } else if horizontal {
                            assert!(tiles.tiles.iter().all(|b| b.y == 0.0));
                        }
                    }
                    layout.validate().unwrap();
                    for new_style in [
                        TileStyle::Large,
                        TileStyle::Labeled,
                        TileStyle::Small,
                        style,
                    ] {
                        layout
                            .set_tile_style(Panel::Toolbar, new_style, viewport)
                            .unwrap();
                        assert_eq!(layout.floating[0].toolbar_layout, mode);
                        assert_eq!(
                            layout.floating[0].width,
                            mode.width(new_style, layout.panel(Panel::Toolbar).unwrap().tiles())
                        );
                        assert!(layout.floating[0].height.is_none());
                    }
                }
            }
        }
    }

    #[test]
    fn toolbar_style_changes_refit_floats_and_single_lane_docks() {
        let viewport = [1600.0, 1200.0];
        let resolve = |l: &DockLayout| l.resolved(viewport);
        for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
            let mut layout = DockLayout::default();
            layout
                .move_panel(
                    viewport,
                    Panel::Toolbar,
                    DockTarget::Edge { edge, outer: true },
                )
                .unwrap();
            for style in [TileStyle::Large, TileStyle::Labeled, TileStyle::Small] {
                layout
                    .set_tile_style(Panel::Toolbar, style, viewport)
                    .unwrap();
                let g = resolve(&layout)
                    .groups
                    .into_iter()
                    .find(|g| g.active == Panel::Toolbar)
                    .unwrap();
                assert_eq!(
                    if edge.axis() == Axis::Horizontal {
                        g.bounds.width
                    } else {
                        g.bounds.height
                    },
                    style.size()[usize::from(edge.axis() == Axis::Vertical)],
                    "{edge:?} {style:?}"
                );
                layout.validate().unwrap();
            }
            let band = layout
                .bands
                .iter_mut()
                .find(|b| b.root.group_for(Panel::Toolbar).is_some())
                .unwrap();
            band.extent = 180.0;
            let before = resolve(&layout)
                .groups
                .into_iter()
                .find(|g| g.active == Panel::Toolbar)
                .unwrap()
                .bounds;
            layout
                .set_tile_style(Panel::Toolbar, TileStyle::Large, viewport)
                .unwrap();
            let after = resolve(&layout)
                .groups
                .into_iter()
                .find(|g| g.active == Panel::Toolbar)
                .unwrap()
                .bounds;
            if matches!(edge, Edge::Top | Edge::Bottom) {
                assert_eq!(before.height, TileStyle::Small.size()[1]);
                assert_eq!(after.height, TileStyle::Large.size()[1]);
            } else {
                assert_eq!(before, after);
            }
        }
        let mut layout = DockLayout::default();
        layout
            .move_panel(
                viewport,
                Panel::Toolbar,
                DockTarget::Float {
                    position: [700.0, 350.0],
                },
            )
            .unwrap();
        let group = layout.panel_group(Panel::Toolbar).unwrap();
        assert_eq!(
            layout.panel_handle_target(DockItem::Panel {
                panel: Panel::Toolbar
            }),
            Some(group)
        );
        for style in [TileStyle::Large, TileStyle::Labeled, TileStyle::Small] {
            layout.floating[0].width = 390.0;
            layout.floating[0].height = Some(310.0);
            let position = layout.floating[0].position;
            layout
                .set_tile_style(Panel::Toolbar, style, viewport)
                .unwrap();
            assert_eq!(layout.floating[0].width, style.floating_width());
            assert_eq!(layout.floating[0].height, None);
            assert_eq!(layout.floating[0].position, position);
        }
        layout
            .move_panel(
                viewport,
                Panel::Sizes,
                DockTarget::Tab { group, index: None },
            )
            .unwrap();
        layout.floating[0].width = 390.0;
        layout.floating[0].height = Some(310.0);
        layout
            .set_tile_style(Panel::Toolbar, TileStyle::Large, viewport)
            .unwrap();
        assert_eq!(layout.floating[0].width, 390.0);
        assert_eq!(layout.floating[0].height, Some(310.0));
        assert_eq!(
            layout.panel_handle_target(DockItem::Panel {
                panel: Panel::Toolbar
            }),
            None
        );
        assert_eq!(
            layout.panel_handle_target(DockItem::Panel {
                panel: Panel::Sizes
            }),
            None
        );
        assert_eq!(
            layout.panel_handle_target(DockItem::Group { group }),
            Some(group)
        );
    }

    #[test]
    fn docking_resets_toolbar_width_and_nested_tile_refits_preserve_neighbors() {
        let viewport = [1600.0, 2200.0];
        let resolve = |l: &DockLayout| l.resolved(viewport);
        for style in [TileStyle::Small, TileStyle::Large, TileStyle::Labeled] {
            for edge in [Edge::Left, Edge::Right] {
                for split in [false, true] {
                    let mut layout = DockLayout::default();
                    layout
                        .set_tile_style(Panel::Toolbar, style, viewport)
                        .unwrap();
                    layout
                        .move_panel(
                            viewport,
                            Panel::Toolbar,
                            DockTarget::Float {
                                position: [700.0, 350.0],
                            },
                        )
                        .unwrap();
                    layout.floating[0].width = 400.0;
                    layout.floating[0].height = Some(250.0);
                    let sizes = layout.panel_group(Panel::Sizes).unwrap();
                    let target = if split {
                        DockTarget::Split { group: sizes, edge }
                    } else {
                        DockTarget::Edge { edge, outer: true }
                    };
                    layout.move_panel(viewport, Panel::Toolbar, target).unwrap();
                    let before = resolve(&layout);
                    let toolbar = before
                        .groups
                        .iter()
                        .find(|g| g.active == Panel::Toolbar)
                        .unwrap();
                    assert!(
                        (toolbar.bounds.width - style.size()[0]).abs() < 0.01,
                        "{edge:?} {style:?} split={split}: {:?}",
                        toolbar.bounds
                    );
                    let other = before
                        .groups
                        .iter()
                        .find(|g| g.id == sizes)
                        .unwrap()
                        .bounds
                        .width;
                    layout.resize_docked_group_cross(&before, toolbar, style.size()[0] + 120.0);
                    layout
                        .double_click_panel_handle(toolbar.id, viewport)
                        .unwrap();
                    let restored = resolve(&layout);
                    assert!(
                        (restored
                            .groups
                            .iter()
                            .find(|g| g.id == toolbar.id)
                            .unwrap()
                            .bounds
                            .width
                            - toolbar.bounds.width)
                            .abs()
                            < 0.01
                    );
                    assert!(
                        (restored
                            .groups
                            .iter()
                            .find(|g| g.id == sizes)
                            .unwrap()
                            .bounds
                            .width
                            - other)
                            .abs()
                            < 0.01,
                        "Refitting a nested toolbar preserves the adjacent content width"
                    );
                    let next = if style == TileStyle::Small {
                        TileStyle::Large
                    } else {
                        TileStyle::Small
                    };
                    layout
                        .set_tile_style(Panel::Toolbar, next, viewport)
                        .unwrap();
                    let after = resolve(&layout);
                    assert!(
                        (after
                            .groups
                            .iter()
                            .find(|g| g.active == Panel::Toolbar)
                            .unwrap()
                            .bounds
                            .width
                            - next.size()[0])
                            .abs()
                            < 0.01,
                        "{edge:?} {style:?}->{next:?} split={split}: {:?}",
                        after
                            .groups
                            .iter()
                            .find(|g| g.active == Panel::Toolbar)
                            .unwrap()
                            .bounds
                    );
                    assert!(
                        (after
                            .groups
                            .iter()
                            .find(|g| g.id == sizes)
                            .unwrap()
                            .bounds
                            .width
                            - other)
                            .abs()
                            < 0.01
                    );
                    layout.validate().unwrap();
                }
            }
        }
    }

    #[test]
    fn horizontal_docks_reject_content_and_tab_groups_including_existing_ribbon_targets() {
        for edge in [Edge::Top, Edge::Bottom] {
            let mut base = DockLayout::default();
            base.move_panel(
                VIEWPORT,
                Panel::Toolbar,
                DockTarget::Edge { edge, outer: true },
            )
            .unwrap();
            let toolbar = base.panel_group(Panel::Toolbar).unwrap();
            let band = base
                .bands
                .iter()
                .find(|b| b.root.id() == toolbar)
                .unwrap()
                .id;
            for grouped in [false, true] {
                let mut layout = base.clone();
                if grouped {
                    layout.add_panel_to_group(Panel::Sizes, 5).unwrap();
                }
                let item = if grouped {
                    DockItem::Group { group: 5 }
                } else {
                    DockItem::Panel {
                        panel: Panel::Brushes,
                    }
                };
                for target in [
                    DockTarget::Edge { edge, outer: false },
                    DockTarget::Edge { edge, outer: true },
                    DockTarget::BesideBand { band },
                    DockTarget::Tab {
                        group: toolbar,
                        index: None,
                    },
                    DockTarget::Split {
                        group: toolbar,
                        edge: Edge::Top,
                    },
                    DockTarget::Split {
                        group: toolbar,
                        edge: Edge::Bottom,
                    },
                ] {
                    let before = layout.clone();
                    assert!(layout.move_item(VIEWPORT, item, target).is_err());
                    assert_eq!(layout, before, "a rejected drop is atomic");
                }
                layout
                    .move_item(
                        VIEWPORT,
                        item,
                        DockTarget::Split {
                            group: 8,
                            edge: Edge::Top,
                        },
                    )
                    .unwrap();
            }
            assert!(base.add_panel_to_group(Panel::Brushes, toolbar).is_err());
            let duplicate = base
                .duplicate_toolbar(Panel::Toolbar, "Another toolbar")
                .unwrap();
            assert_ne!(base.panel_group(duplicate), Some(toolbar));
            assert_eq!(base.group_panels(toolbar).unwrap(), &[Panel::Toolbar]);
            assert!(
                base.move_panel(
                    VIEWPORT,
                    duplicate,
                    DockTarget::Tab {
                        group: toolbar,
                        index: None
                    }
                )
                .is_err()
            );
            base.move_panel(VIEWPORT, duplicate, DockTarget::Edge { edge, outer: false })
                .unwrap();
            base.validate().unwrap();
        }
    }

    #[test]
    fn snapped_toolbars_add_only_the_lanes_required_to_avoid_overflow() {
        let viewport = [1000.0, 800.0];
        for style in [TileStyle::Small, TileStyle::Large, TileStyle::Labeled] {
            for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
                for count in [6, 17, 29] {
                    let mut layout = DockLayout::default();
                    let panel = layout
                        .add_toolbar(None, "Wrapping", &vec![ToolbarControl::Color; count])
                        .unwrap();
                    layout.set_tile_style(panel, style, viewport).unwrap();
                    layout
                        .move_panel(
                            viewport,
                            panel,
                            DockTarget::Float {
                                position: [500.0, 400.0],
                            },
                        )
                        .unwrap();
                    layout.floating[0].width = 480.0;
                    layout
                        .move_panel(viewport, panel, DockTarget::Edge { edge, outer: true })
                        .unwrap();
                    let resolved = layout.resolved(viewport);
                    let g = resolved.groups.iter().find(|g| g.active == panel).unwrap();
                    let horizontal = edge.axis() == Axis::Vertical;
                    let (length, cross, along_size, cross_size) = if horizontal {
                        (
                            g.bounds.width,
                            g.bounds.height,
                            style.size()[0],
                            style.size()[1],
                        )
                    } else {
                        (
                            g.bounds.height,
                            g.bounds.width,
                            style.size()[1],
                            style.size()[0],
                        )
                    };
                    let gap = style.gap();
                    let slots = ((length - TOOLBAR_GRIP_SIZE) / (along_size + gap)).floor() as usize;
                    let lanes = count.div_ceil(slots);
                    assert_eq!(
                        cross,
                        lanes as f32 * (cross_size + gap) - gap,
                        "{style:?} {edge:?} count={count}"
                    );
                    let tiles = g.tiles.as_ref().unwrap();
                    let grip = tiles.grip.unwrap();
                    for tile in &tiles.tiles {
                        assert_tile_fits(*tile, [g.bounds.width, g.bounds.height]);
                        assert!(tile.intersection(grip).is_none());
                    }
                }
            }
        }
    }

    #[test]
    fn floating_resize_targets_are_external_and_anchor_the_opposite_edges() {
        let viewport = [1600.0, 1200.0];
        let resolve = |l: &DockLayout| l.resolved(viewport);
        let mut layout = DockLayout::default();
        layout
            .move_panel(
                viewport,
                Panel::Sizes,
                DockTarget::Float {
                    position: [700.0, 350.0],
                },
            )
            .unwrap();
        let g = resolve(&layout)
            .groups
            .into_iter()
            .find(|g| g.floating)
            .unwrap();
        let b = g.bounds;
        let handles = ResizeEdge::handles(b, [0.0; 4]);
        for (i, handle) in handles.iter().enumerate() {
            assert!(handle.bounds.intersection(b).is_none());
            assert!(
                handles[..i]
                    .iter()
                    .all(|other| other.bounds.intersection(handle.bounds).is_none())
            );
            let mut changed = layout.clone();
            changed
                .resize_floating(g.id, handle.edge, b, [20.0, 30.0], viewport)
                .unwrap();
            let actual = resolve(&changed)
                .groups
                .into_iter()
                .find(|f| f.id == g.id)
                .unwrap()
                .bounds;
            let (left, right, top, bottom) = match handle.edge {
                ResizeEdge::Left => (20.0, 0.0, 0.0, 0.0),
                ResizeEdge::Right => (0.0, 20.0, 0.0, 0.0),
                ResizeEdge::Top => (0.0, 0.0, 30.0, 0.0),
                ResizeEdge::Bottom => (0.0, 0.0, 0.0, 30.0),
                ResizeEdge::TopLeft => (20.0, 0.0, 30.0, 0.0),
                ResizeEdge::TopRight => (0.0, 20.0, 30.0, 0.0),
                ResizeEdge::BottomLeft => (20.0, 0.0, 0.0, 30.0),
                ResizeEdge::BottomRight => (0.0, 20.0, 0.0, 30.0),
            };
            assert_eq!(
                actual,
                Bounds {
                    x: b.x + left,
                    y: b.y + top,
                    width: b.width + right - left,
                    height: b.height + bottom - top
                }
            );
            changed.reset_floating_size(g.id).unwrap();
            let reset = resolve(&changed)
                .groups
                .into_iter()
                .find(|f| f.id == g.id)
                .unwrap()
                .bounds;
            assert_eq!([reset.width, reset.height], [b.width, b.height]);
            assert_eq!([reset.x, reset.y], [actual.x, actual.y]);
        }
    }

    #[test]
    fn tile_modes_share_allocation_without_overlap_or_grip_collisions() {
        for style in [TileStyle::Small, TileStyle::Large, TileStyle::Labeled] {
            for axis in [Axis::Horizontal, Axis::Vertical] {
                for standalone in [false, true] {
                    for count in [0, 1, 2, 7, 31] {
                        let layout = tile_layout(1000.0, 800.0, axis, count, standalone, style);
                        assert_eq!(layout.tiles.len(), count);
                        assert_eq!(layout.insertion.len(), count + 1);
                        for (i, tile) in layout.tiles.iter().enumerate() {
                            assert_eq!([tile.width, tile.height], style.size());
                            assert_tile_fits(*tile, [1000.0, 800.0]);
                            assert!(
                                layout.tiles[..i]
                                    .iter()
                                    .all(|other| tile.intersection(*other).is_none())
                            );
                            assert!(layout.grip.is_none_or(|g| tile.intersection(g).is_none()));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn moving_a_panel_preserves_tab_visibility_for_every_dock_target() {
        let viewport = [1600., 1200.];
        for hidden in [false, true] {
            for target_kind in 0..4 {
                let mut layout = DockLayout::default();
                layout.panel_mut(Panel::Sizes).unwrap().hide_tab = hidden;
                layout.panel_mut(Panel::Layers).unwrap().hide_tab = true;
                let preferences = layout.panels.clone();
                let item = DockItem::Panel {
                    panel: Panel::Sizes,
                };
                layout
                    .move_item(
                        viewport,
                        item,
                        DockTarget::Float {
                            position: [800., 500.],
                        },
                    )
                    .unwrap();
                assert_eq!(layout.panels, preferences, "Floating preserves preferences");
                let group = layout.panel_group(Panel::Layers).unwrap();
                let target = match target_kind {
                    0 => DockTarget::Edge {
                        edge: Edge::Right,
                        outer: true,
                    },
                    1 => DockTarget::BesideBand {
                        band: layout
                            .bands
                            .iter()
                            .find(|b| b.edge == Edge::Right)
                            .unwrap()
                            .id,
                    },
                    2 => DockTarget::Split {
                        group,
                        edge: Edge::Bottom,
                    },
                    _ => DockTarget::Tab { group, index: None },
                };
                layout.move_item(viewport, item, target).unwrap();
                assert_eq!(
                    layout.panels, preferences,
                    "Docking preserves both panels' preferences"
                );
                let resolved = layout.resolved(viewport);
                let docked = resolved
                    .groups
                    .iter()
                    .find(|g| g.panels.contains(&Panel::Sizes))
                    .unwrap();
                assert!(!docked.floating);
                assert_eq!(docked.tabs_visible, target_kind == 3 || !hidden);
                assert_eq!(docked.footer_grip.is_some(), target_kind != 3 && hidden);
                if target_kind == 3 {
                    // A merged group shows tabs without clearing either preference.
                    // Moving the whole group, then tearing one tab out, preserves both.
                    layout
                        .move_item(
                            viewport,
                            DockItem::Group { group },
                            DockTarget::Float {
                                position: [800., 500.],
                            },
                        )
                        .unwrap();
                    layout
                        .move_item(
                            viewport,
                            item,
                            DockTarget::Float {
                                position: [450., 500.],
                            },
                        )
                        .unwrap();
                    assert_eq!(layout.panels, preferences);
                    let resolved = layout.resolved(viewport);
                    let separate = resolved
                        .groups
                        .iter()
                        .find(|g| g.active == Panel::Sizes)
                        .unwrap();
                    assert_eq!(separate.tabs_visible, !hidden);
                }
            }
        }
        // Direct dock-to-dock moves preserve the same preference.
        let mut layout = DockLayout::default();
        layout.panel_mut(Panel::Sizes).unwrap().hide_tab = true;
        layout
            .move_item(
                viewport,
                DockItem::Panel {
                    panel: Panel::Sizes,
                },
                DockTarget::Edge {
                    edge: Edge::Right,
                    outer: true,
                },
            )
            .unwrap();
        assert!(layout.panel(Panel::Sizes).unwrap().hide_tab);
    }

    #[test]
    fn tab_only_measurements_preserve_floating_panel_bodies() {
        for panel in [Panel::Layers, Panel::Adjustments, Panel::Properties] {
            let mut layout = DockLayout::default();
            layout
                .move_panel(
                    [1200.0, 900.0],
                    panel,
                    DockTarget::Float {
                        position: [500.0, 300.0],
                    },
                )
                .unwrap();
            let height = |layout: &DockLayout| {
                group(
                    &layout.workspace(1200.0, 900.0, crate::HEADER_HEIGHT, crate::STATUS_HEIGHT),
                    panel,
                )
                .height
            };
            let default_height = height(&layout);
            assert!(default_height > TAB_BAR_HEIGHT);
            layout.measurements.push(PanelMeasurement {
                minimum_height: None, panel,
                tab_widths:[140.0,36.],
                content_height: 0.0,
                scroll: None,
            });
            assert_eq!(height(&layout), default_height);
            layout.measurements[0].content_height = 180.0;
            assert_eq!(height(&layout), 180.0 + TAB_BAR_HEIGHT);
        }
    }

    #[test]
    fn floating_groups_share_tabs_size_from_content_and_survive_hidden_docks() {
        let viewport = [1200.0, 900.0];
        let resolve = |layout: &DockLayout| {
            layout.resolved(viewport)
        };
        let mut layout = DockLayout {
            measurements: vec![
                PanelMeasurement {
                    minimum_height: None, panel: Panel::Brushes,
                    tab_widths:[200.0,36.],
                    content_height: 1000.0,
                    scroll: None,
                },
                PanelMeasurement {
                    minimum_height: None, panel: Panel::Layers,
                    tab_widths:[140.0,36.],
                    content_height: 100.0,
                    scroll: None,
                },
            ],
            ..Default::default()
        };
        let initial = resolve(&layout);
        let original_width = initial
            .groups
            .iter()
            .find(|g| g.active == Panel::Brushes)
            .unwrap()
            .bounds
            .width;
        let center = [
            initial.work_area.x + initial.work_area.width / 2.0,
            initial.work_area.y + initial.work_area.height / 2.0,
        ];
        assert!(initial.drop_hint(center[0], center[1], &[], true).is_none());
        layout
            .move_panel(
                viewport,
                Panel::Brushes,
                DockTarget::Float { position: center },
            )
            .unwrap();
        let group = layout.panel_group(Panel::Brushes).unwrap();
        let floating = resolve(&layout)
            .groups
            .into_iter()
            .find(|g| g.id == group)
            .unwrap();
        assert!(floating.floating && ResizeEdge::handles(floating.bounds, floating.corner_radii).len() == 8);
        assert_eq!(floating.bounds.width, original_width);
        assert_eq!(floating.bounds.height, 675.0);
        layout.add_panel_to_group(Panel::Layers, group).unwrap();
        let current = resolve(&layout);
        let floating = current.groups.iter().find(|g| g.id == group).unwrap();
        assert_eq!(floating.bounds.width, 362.0);
        assert_eq!(
            floating.bounds.height, 675.0,
            "group fitting includes its taller page"
        );
        for [x, y] in [
            [floating.bounds.x + 1.0, floating.bounds.y + 1.0],
            [
                floating.bounds.x + floating.bounds.width - 1.0,
                floating.bounds.y + floating.bounds.height - 1.0,
            ],
        ] {
            assert!(
                matches!(current.drop_hint(x, y, &[], true).unwrap().target, DockTarget::Tab { group: id, .. } if id == group)
            );
        }
        layout
            .resize_floating(
                group,
                ResizeEdge::BottomRight,
                floating.bounds,
                [
                    230.0 - floating.bounds.width,
                    300.0 - floating.bounds.height,
                ],
                viewport,
            )
            .unwrap();
        layout.select_tab(group, Panel::Brushes).unwrap();
        let resized = resolve(&layout)
            .groups
            .into_iter()
            .find(|g| g.id == group)
            .unwrap();
        assert_eq!(resized.bounds.width, 230.0);
        assert_eq!(
            resized.bounds.height, 300.0,
            "changing tabs preserves the manually resized group"
        );
        layout.validate().unwrap();
        let saved = serde_json::to_value(&layout).unwrap();
        assert!(saved.get("measurements").is_none());
        let restored: DockLayout = serde_json::from_value(saved).unwrap();
        restored.validate().unwrap();
        layout
            .move_item(
                viewport,
                DockItem::Group { group },
                DockTarget::Edge {
                    edge: Edge::Left,
                    outer: false,
                },
            )
            .unwrap();
        assert!(layout.floating.is_empty());
        assert_eq!(
            layout.group_panels(group).unwrap(),
            &[Panel::Brushes, Panel::Layers]
        );
    }

    #[test]
    fn floating_toolbars_default_to_three_small_or_large_columns_and_two_labeled() {
        for (style, columns) in [
            (TileStyle::Small, 3),
            (TileStyle::Large, 3),
            (TileStyle::Labeled, 2),
        ] {
            let mut layout = DockLayout::default();
            layout.panel_mut(Panel::Toolbar).unwrap().tile_style = style;
            layout
                .move_panel(
                    VIEWPORT,
                    Panel::Toolbar,
                    DockTarget::Float {
                        position: [600.0, 350.0],
                    },
                )
                .unwrap();
            let resolved = layout.resolved(VIEWPORT);
            let group = resolved
                .groups
                .iter()
                .find(|g| g.active == Panel::Toolbar)
                .unwrap();
            let [w, h] = style.size();
            let gap = style.gap();
            assert_eq!(group.bounds.width, columns as f32 * (w + gap) - gap);
            assert_eq!(
                group.bounds.height,
                crate::TOOLBAR_CONTROLS.len().div_ceil(columns) as f32 * (h + gap) + TOOLBAR_GRIP_SIZE
            );
            let tiles = group.tiles.as_ref().unwrap();
            assert!(
                tiles
                    .tiles
                    .iter()
                    .all(|t| t.x + t.width <= group.bounds.width
                        && t.y + t.height <= group.bounds.height - TOOLBAR_GRIP_SIZE - gap)
            );
        }
    }

    #[test]
    fn fitted_tab_captions_preserve_opposing_dock_controls_on_narrow_windows() {
        let mut layout = DockLayout::editor_default();
        layout.bands[0].extent = 134.;
        layout.fit_tab_groups = vec![6, 7, 14, 15, 16];
        for text_scale in [1., 1.5] {
            layout.measurements = [
                (Panel::Brushes, 250.),
                (Panel::ToolSettings, 260.),
                (Panel::Sizes, 220.),
                (Panel::Navigator, 200.),
                (Panel::Stats, 180.),
                (Panel::Properties, 240.),
                (Panel::Adjustments, 240.),
                (Panel::Layers, 220.),
            ].into_iter().map(|(panel, width)| PanelMeasurement {
                minimum_height: None, panel,
                tab_widths:[width * text_scale,36.],
                content_height: 200.,
                scroll: None,
            }).collect();
            let saved = serde_json::to_value(&layout).unwrap();
            let wide = layout.workspace(1440., 900., 48., 28.);
            assert!(group(&wide, Panel::ToolSettings).width >= 480. * text_scale + PANEL_CONTROL_METRICS.tab_grip_width + TILE_GAP);
            for width in [640., 744., 1200., 1440., 640.] {
                let resolved = layout.workspace(width, 900., 48., 28.);
                let leading = group(&resolved, Panel::ToolSettings);
                let trailing = group(&resolved, Panel::Layers);
                assert!(leading.width >= PANEL_MIN_WIDTH, "{width} {text_scale} {leading:?}");
                assert!(trailing.width >= LAYERS_MIN_WIDTH, "{width} {text_scale} {trailing:?}");
                assert!(group(&resolved, Panel::Navigator).width >= 192.);
                assert!(leading.x + leading.width <= trailing.x);
                assert!(resolved.work_area.width > 0.);
                assert_eq!(serde_json::to_value(&layout).unwrap(), saved);
            }
            assert_eq!(
                serde_json::to_value(layout.workspace(1440., 900., 48., 28.)).unwrap(),
                serde_json::to_value(wide).unwrap(),
            );
            layout.bands.swap(1, 2);
            let reversed = layout.workspace(744., 900., 48., 28.);
            assert!(group(&reversed, Panel::ToolSettings).width >= PANEL_MIN_WIDTH);
            assert!(group(&reversed, Panel::Layers).width >= LAYERS_MIN_WIDTH);
            assert!(group(&reversed, Panel::Navigator).width >= 192.);
            layout.bands.swap(1, 2);
            assert_eq!(serde_json::to_value(&layout).unwrap(), saved);
        }
    }

    #[test]
    fn open_collapsed_columns_reserve_controls_before_opposing_caption_growth() {
        let mut layout = DockLayout::editor_default();
        layout.set_panel_visible(Panel::Palettes, true).unwrap();
        layout.move_panel(VIEWPORT, Panel::Palettes, DockTarget::Tab { group: 10, index: None }).unwrap();
        layout.select_tab(10, Panel::Color).unwrap();
        layout.collapsed.push(CollapsedColumn { root: 12, expanded_width: 254. });
        layout.bands[1].extent = 248.;
        layout.bands[2].extent = TILE_SIZE + WORKSPACE_SPACING;
        layout.column_stack_mut(12).open_column = Some(12);
        layout.fit_tab_groups = vec![6, 10, 14];
        for scale in [1., 1.5] {
            layout.measurements = [(Panel::Color, 70.), (Panel::Palettes, 95.), (Panel::Navigator, 140.)]
                .into_iter().map(|(panel, width)| PanelMeasurement {
                    minimum_height: None, panel, tab_widths:[width * scale,36.], content_height: 200., scroll: None,
                }).collect();
            let saved = serde_json::to_value(&layout).unwrap();
            for reversed in [false, true] {
                if reversed { layout.bands.swap(1, 2); }
                for viewport in [[744., 513.], [640., 513.], [1200., 900.], [640., 513.]] {
                    let resolved = layout.workspace(viewport[0], viewport[1], 48., 28.);
                    let layers = group(&resolved, Panel::Layers);
                    let color = group(&resolved, Panel::Color);
                    assert!(layers.width >= LAYERS_MIN_WIDTH, "{viewport:?} {scale} {layers:?}");
                    assert!(color.width >= layout.group_min_width(10));
                    assert!(color.x + color.width <= layers.x);
                    assert!(resolved.work_area.width > 0.);
                    let open = resolved.collapsed.iter().find_map(|c| c.open.as_ref()).unwrap();
                    assert_eq!(open.bounds.width, layers.width);
                }
                if reversed { layout.bands.swap(1, 2); }
                assert_eq!(serde_json::to_value(&layout).unwrap(), saved);
            }
        }
    }

    #[test]
    fn narrow_vertical_toolbar_has_a_merge_target_and_tab_growth_is_reversible() {
        let mut layout = DockLayout::default();
        // This sizing fixture specifically compares two tab captions.
        for panel in [Panel::Adjustments, Panel::Properties] {
            layout.set_panel_visible(panel, false).unwrap();
        }
        layout
            .move_panel(
                VIEWPORT,
                Panel::Toolbar,
                DockTarget::Edge {
                    edge: Edge::Left,
                    outer: false,
                },
            )
            .unwrap();
        let resolved = layout.resolved(VIEWPORT);
        let ribbon = resolved
            .groups
            .iter()
            .find(|g| g.active == Panel::Toolbar)
            .unwrap();
        assert_eq!(ribbon.bounds.width, 36.0);
        let hint = resolved
            .drop_hint(ribbon.bounds.x + 18.0, ribbon.bounds.y + 100.0, &[], true)
            .unwrap();
        assert!(matches!(hint.target, DockTarget::Tab { .. }));
        layout.measurements = vec![
            PanelMeasurement {
                minimum_height: None, panel: Panel::Brushes,
                tab_widths:[150.0,36.],
                content_height: 200.0,
                scroll: None,
            },
            PanelMeasurement {
                minimum_height: None, panel: Panel::Layers,
                tab_widths:[180.0,36.],
                content_height: 200.0,
                scroll: None,
            },
        ];
        layout.add_panel_to_group(Panel::Brushes, 8).unwrap();
        let resolved = layout.resolved(VIEWPORT);
        assert_eq!(
            resolved
                .groups
                .iter()
                .find(|g| g.id == 8)
                .unwrap()
                .bounds
                .width,
            352.0
        );
        let divider = resolved.dividers.iter().find(|d| d.id == 7).unwrap();
        layout
            .resize_workspace(7, [divider.bounds.x + 83.0, divider.bounds.y], VIEWPORT)
            .unwrap();
        assert!(
            layout.resolved(VIEWPORT)
                .groups
                .iter()
                .find(|g| g.id == 8)
                .unwrap()
                .bounds
                .width
                < 352.0
        );
    }

    #[test]
    fn expanded_columns_open_inward_and_only_grow_to_content() {
        let mut layout = DockLayout::default();
        let viewport = [1200.0, 900.0];
        for edge in [Edge::Left, Edge::Right] {
            layout.bands = vec![DockBand {
                alignment: None,
                id: 3,
                edge,
                extent: 0.,
                root: DockNode::Tabs {
                    tab_style: crate::TabStyle::default(),
                    id: 5,
                    panels: vec![Panel::Sizes],
                    active: Panel::Sizes,
                },
            }];
            let before = layout.clone();
            let normal = layout.resolved(viewport);
            let docked = normal.groups[0].bounds;
            let start = layout
                .expanded_panel(viewport, Panel::Sizes, [340.0, 480.0], 0.0)
                .unwrap();
            let end = layout
                .expanded_panel(viewport, Panel::Sizes, [340.0, 480.0], 1.0)
                .unwrap();
            let middle = layout
                .expanded_panel(viewport, Panel::Sizes, [340.0, 480.0], 0.5)
                .unwrap();
            assert_eq!(start.bounds, docked);
            assert_eq!(end.bounds.height, docked.height.max(480.0 + TAB_BAR_HEIGHT));
            assert_eq!(
                middle.bounds.height,
                (docked.height + end.bounds.height) * 0.5
            );
            assert_eq!(
                end.preview.height,
                end.configuration.height + TAB_BAR_HEIGHT
            );
            assert_eq!(end.configuration.y, TAB_BAR_HEIGHT);
            assert_eq!(
                end.bounds.width,
                end.preview.width + end.configuration.width
            );
            assert_eq!(end.preview.width, docked.width);
            if edge == Edge::Right {
                assert_eq!(end.configuration.x, 0.0);
                assert!(end.concave_join);
            }
            if edge == Edge::Left {
                assert_eq!(end.preview.x, 0.0);
                assert!(!end.concave_join);
            }
            assert!(end.bounds.x >= 6.0 && end.bounds.y >= crate::HEADER_HEIGHT);
            assert!(end.bounds.x + end.bounds.width <= viewport[0] - 6.0);
            assert!(end.bounds.y + end.bounds.height <= viewport[1] - 6.0);
            assert_eq!(layout, before);
            for small in [[640.0, 480.0], [320.0, 400.0]] {
                let expanded = layout
                    .expanded_panel(small, Panel::Sizes, [2000.0; 2], 1.0)
                    .unwrap();
                assert!(expanded.bounds.x + expanded.bounds.width <= small[0]);
                assert!(expanded.bounds.y + expanded.bounds.height <= small[1]);
            }
        }
        assert!(
            layout
                .expanded_panel(viewport, Panel::Sizes, [f32::NAN, 10.0], 1.0)
                .is_none()
        );
        layout.bands[0].edge = Edge::Right;
        layout.bands[0].root = DockNode::Tabs {
            tab_style: crate::TabStyle::default(),
            id: 5,
            panels: vec![Panel::Layers, Panel::Sizes],
            active: Panel::Sizes,
        };
        assert!(
            !layout
                .expanded_panel(viewport, Panel::Sizes, [300.0, 400.0], 1.0)
                .unwrap()
                .concave_join
        );
    }
    #[test]
    fn tab_size_changes_interpolate_from_the_presented_bounds() {
        let layout = DockLayout {
            bands: vec![DockBand {
                alignment: None,
                id: 3,
                edge: Edge::Right,
                extent: 160.0,
                root: DockNode::Tabs {
                    tab_style: crate::TabStyle::default(),
                    id: 5,
                    panels: vec![Panel::Layers, Panel::Sizes],
                    active: Panel::Sizes,
                },
            }],
            ..DockLayout::default()
        };
        let shape = |height, progress| {
            layout
                .expanded_panel([1200.0, 900.0], Panel::Sizes, [240.0, height], progress)
                .unwrap()
        };
        let from = shape(320.0, 1.0);
        let to = shape(480.0, 1.0);
        let check = |actual: PanelExpansion, expected: PanelExpansion| {
            assert_eq!(actual.bounds, expected.bounds);
            assert_eq!(actual.preview, expected.preview);
            assert_eq!(actual.configuration, expected.configuration);
        };
        check(to.interpolate_from(from, 0.0), from);
        check(to.interpolate_from(from, 1.0), to);
        let middle = to.interpolate_from(from, 0.5);
        assert_eq!(
            middle.bounds.height,
            (from.bounds.height + to.bounds.height) * 0.5
        );
        assert_eq!(middle.bounds.y, (from.bounds.y + to.bounds.y) * 0.5);
        assert_eq!(
            middle.preview.height,
            middle.configuration.height + TAB_BAR_HEIGHT
        );
        // Switching again or closing midway must start exactly at this frame.
        let next = shape(280.0, 1.0);
        check(next.interpolate_from(middle, 0.0), middle);
        let closing = shape(280.0, 0.0);
        check(closing.interpolate_from(middle, 0.0), middle);
        check(closing.interpolate_from(middle, 1.0), closing);
        for progress in [0.0, 0.25, 0.5, 1.0] {
            check(from.interpolate_from(from, progress), from);
        }
    }
    #[test]
    fn clipped_ribbons_keep_tiles_but_only_offer_visible_drop_slots() {
        for axis in [Axis::Horizontal, Axis::Vertical] {
            for standalone in [false, true] {
                for (width, height) in [(59.0, 75.0), (81.0, 51.0)] {
                    let layout = tile_layout(width, height, axis, 30, standalone, TileStyle::Small);
                    let clip = Bounds {
                        width,
                        height,
                        ..Bounds::default()
                    };
                    assert_eq!(layout.tiles.len(), 30);
                    assert!(layout.tiles.iter().any(|b| b.intersection(clip).is_none()));
                    let mut targets = std::collections::BTreeSet::new();
                    for x in 0..width as usize {
                        for y in 0..height as usize {
                            let point = [x as f32 + 0.5, y as f32 + 0.5];
                            let hint = layout.drop_slot(point, width, height);
                            if layout.grip.is_some_and(|b| b.contains(point[0], point[1])) {
                                assert!(hint.is_none());
                            }
                            if let Some((index, line)) = hint {
                                assert_eq!(line.intersection(clip), Some(line));
                                assert!(layout.tiles[index.min(29)].intersection(clip).is_some());
                                targets.insert(index);
                            }
                        }
                    }
                    assert!(!targets.is_empty());
                    assert!(targets.len() < 31);
                    let expanded =
                        tile_layout(900.0, 900.0, axis, 30, standalone, TileStyle::Small);
                    for (index, line) in expanded.insertion.iter().enumerate() {
                        let point = [line.x + line.width * 0.5, line.y + line.height * 0.5];
                        assert_eq!(expanded.drop_slot(point, 900.0, 900.0).unwrap().0, index);
                    }
                }
            }
        }
    }

    #[test]
    fn floating_group_becoming_a_lone_toolbar_restores_its_default_grid() {
        for style in [TileStyle::Small, TileStyle::Large, TileStyle::Labeled] {
            for hide in [false, true] {
                let mut layout = DockLayout::default();
                layout.panel_mut(Panel::Toolbar).unwrap().tile_style = style;
                layout
                    .move_panel(
                        VIEWPORT,
                        Panel::Toolbar,
                        DockTarget::Float {
                            position: [600.0, 450.0],
                        },
                    )
                    .unwrap();
                let group = layout.panel_group(Panel::Toolbar).unwrap();
                layout.add_panel_to_group(Panel::Layers, group).unwrap();
                let f = &mut layout.floating[0];
                f.width = 450.0;
                f.height = Some(600.0);
                let position = f.position;
                if hide {
                    layout.set_panel_visible(Panel::Layers, false).unwrap();
                } else {
                    layout
                        .move_panel(
                            VIEWPORT,
                            Panel::Layers,
                            DockTarget::Edge {
                                edge: Edge::Right,
                                outer: true,
                            },
                        )
                        .unwrap();
                }
                let f = &layout.floating[0];
                assert_eq!(f.root.id(), group);
                assert_eq!(f.position, position);
                assert_eq!(f.width, style.floating_width());
                assert_eq!(f.default_width, Some(style.floating_width()));
                assert_eq!(f.height, None);
                assert!(!layout.fit_tab_groups.contains(&group));
                let resolved = layout.resolved(VIEWPORT);
                let toolbar = resolved.groups.iter().find(|g| g.id == group).unwrap();
                assert!(!toolbar.tabs_visible);
                assert_eq!(toolbar.bounds.width, style.floating_width());
                assert!(toolbar.bounds.height < 600.0);
            }
        }
    }

    #[test]
    fn hidden_slots_are_not_clamped_into_the_last_visible_row() {
        let layout = tile_layout(36.0, 36.0, Axis::Horizontal, 12, true, TileStyle::Small);
        let (index, line) = layout.drop_slot([1.0, 35.5], 36.0, 36.0).unwrap();
        assert_eq!(index, 0);
        assert_eq!(line.y, 0.0);
        // The next row is still hidden even if its marker straddles the clip.
        let layout = tile_layout(80.0, 38.0, Axis::Horizontal, 12, true, TileStyle::Small);
        assert_eq!(layout.drop_slot([1.0, 37.5], 80.0, 38.0).unwrap().0, 0);
    }

    #[test]
    fn exhausted_workspace_ids_fail_atomically() {
        let mut layout = DockLayout {
            next_id: u32::MAX,
            ..DockLayout::default()
        };
        layout.validate().unwrap();
        let before = layout.clone();
        assert!(
            layout
                .move_panel(
                    [1200.0, 900.0],
                    Panel::Toolbar,
                    DockTarget::Edge {
                        edge: Edge::Bottom,
                        outer: true
                    }
                )
                .is_err()
        );
        assert_eq!(layout, before);
    }
    const VIEWPORT: [f32; 2] = [1200.0, 900.0];

    #[test]
    fn same_slot_drops_preserve_sizes_ids_and_active_tabs() {
        let viewport = [1800.0, 1200.0];
        for axis in [Axis::Vertical, Axis::Horizontal] {
            let mut original = DockLayout::default();
            original.bands[0].extent = 560.0;
            let DockNode::Split {
                axis: direction,
                fraction,
                second,
                ..
            } = &mut original.bands[0].root
            else {
                unreachable!()
            };
            *direction = axis;
            *fraction = 0.26;
            **second = DockNode::Split {
                id: 9,
                axis,
                fraction: 0.41,
                first: second.clone(),
                second: Box::new(DockNode::Tabs {
                    id: 10,
                    panels: vec![Panel::Color],
                    active: Panel::Color,
                    tab_style: crate::TabStyle::default(),
                }),
            };
            original.next_id = 11;
            original.validate().unwrap();
            let leading = if axis == Axis::Vertical {
                Edge::Top
            } else {
                Edge::Left
            };
            let trailing = if axis == Axis::Vertical {
                Edge::Bottom
            } else {
                Edge::Right
            };
            for (source, target, edge) in [
                (5, 6, leading),
                (6, 5, trailing),
                (6, 10, leading),
                (10, 6, trailing),
            ] {
                for item in [
                    DockItem::Group { group: source },
                    DockItem::Panel {
                        panel: original.group_panels(source).unwrap()[0],
                    },
                ] {
                    let mut next = original.clone();
                    next.move_item(
                        viewport,
                        item,
                        DockTarget::Split {
                            group: target,
                            edge,
                        },
                    )
                    .unwrap();
                    assert_eq!(next, original, "same slot in {axis:?}: {item:?}");
                }
            }
            let mut reordered = original.clone();
            reordered
                .move_item(
                    viewport,
                    DockItem::Group { group: 10 },
                    DockTarget::Split {
                        group: 5,
                        edge: leading,
                    },
                )
                .unwrap();
            assert!(
                !reordered.same_placement(&original),
                "real reorder must still work"
            );
        }
        let original = DockLayout::default();
        for (panel, index) in [
            (Panel::Adjustments, Some(1)),
            (Panel::Adjustments, Some(2)),
            (Panel::Properties, None),
        ] {
            let mut next = original.clone();
            next.move_panel(viewport, panel, DockTarget::Tab { group: 8, index })
                .unwrap();
            assert_eq!(
                next, original,
                "no tab activation or fit reset for same-slot drops"
            );
        }
        // A full band dropped at its current priority/edge retains its extent
        // and ID rather than becoming a newly allocated default-width band.
        let mut next = original.clone();
        next.bands.retain(|band| band.id == 7);
        next.bands[0].extent = 315.0;
        let original = next.clone();
        next.move_item(
            viewport,
            DockItem::Group { group: 8 },
            DockTarget::Edge {
                edge: Edge::Right,
                outer: false,
            },
        )
        .unwrap();
        assert_eq!(next, original);
    }
    #[test]
    fn side_drops_preserve_widths_while_vertical_drops_share_height() {
        for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
            let mut layout = DockLayout::default();
            layout.bands[0].extent = 272.0;
            let before = layout.workspace(1200.0, 900.0, 48.0, 28.0);
            layout
                .move_panel(
                    VIEWPORT,
                    Panel::Brushes,
                    DockTarget::Split { group: 8, edge },
                )
                .unwrap();
            let after = layout.workspace(1200.0, 900.0, 48.0, 28.0);
            let moved = group(&after, Panel::Brushes);
            let target = group(&after, Panel::Layers);
            if edge.axis() == Axis::Horizontal {
                assert!((moved.width - group(&before, Panel::Brushes).width).abs() < 0.01);
                assert!((target.width - group(&before, Panel::Layers).width).abs() < 0.01);
                assert_eq!(moved.height, target.height);
                layout
                    .move_panel(VIEWPORT, Panel::Sizes, DockTarget::Split { group: 8, edge })
                    .unwrap();
                let nested = layout.workspace(1200.0, 900.0, 48.0, 28.0);
                assert!((group(&nested, Panel::Brushes).width - moved.width).abs() < 0.01);
                assert!((group(&nested, Panel::Layers).width - target.width).abs() < 0.01);
            } else {
                assert_eq!(moved.width, target.width);
                assert_eq!(moved.height, target.height);
                assert_eq!(
                    moved.height + target.height + 6.0,
                    group(&before, Panel::Layers).height
                );
            }
        }
        for viewport in [[480.0, 480.0], [700.0, 900.0]] {
            let mut layout = DockLayout::default();
            let before = layout.clone();
            assert!(
                layout
                    .move_panel(
                        viewport,
                        Panel::Sizes,
                        DockTarget::Split {
                            group: 5,
                            edge: Edge::Right
                        }
                    )
                    .is_err()
            );
            assert_eq!(
                layout, before,
                "an impossible width-preserving drop is atomic"
            );
        }
    }
    #[test]
    fn group_grip_moves_all_tabs_and_preserves_active_order_and_identity() {
        let mut layout = DockLayout::default();
        layout
            .move_panel(
                VIEWPORT,
                Panel::Toolbar,
                DockTarget::Tab {
                    group: 8,
                    index: None,
                },
            )
            .unwrap();
        layout
            .move_panel(
                VIEWPORT,
                Panel::Brushes,
                DockTarget::Tab {
                    group: 8,
                    index: None,
                },
            )
            .unwrap();
        layout.select_tab(8, Panel::Toolbar).unwrap();
        let original = layout.node_mut(8).unwrap().clone();
        let before = layout.clone();
        assert!(
            layout
                .move_item(
                    VIEWPORT,
                    DockItem::Group { group: 8 },
                    DockTarget::Split {
                        group: 8,
                        edge: Edge::Left
                    }
                )
                .is_err()
        );
        assert_eq!(layout, before);
        layout
            .move_item(
                VIEWPORT,
                DockItem::Group { group: 8 },
                DockTarget::Edge {
                    edge: Edge::Left,
                    outer: false,
                },
            )
            .unwrap();
        assert_eq!(layout.bands.last().unwrap().root, original);
        assert_eq!(
            layout.bands.last().unwrap().extent,
            Panel::Layers.default_width(VIEWPORT[0]) + WORKSPACE_SPACING,
            "a mixed tab group retains its width"
        );
        layout
            .move_item(
                VIEWPORT,
                DockItem::Group { group: 8 },
                DockTarget::Split {
                    group: 6,
                    edge: Edge::Top,
                },
            )
            .unwrap();
        assert_eq!(*layout.node_mut(8).unwrap(), original);
        layout
            .move_item(
                VIEWPORT,
                DockItem::Group { group: 8 },
                DockTarget::Tab {
                    group: 6,
                    index: Some(0),
                },
            )
            .unwrap();
        assert!(
            matches!(layout.node_mut(6).unwrap(), DockNode::Tabs {panels, active: Panel::Toolbar, ..} if *panels == [Panel::Layers, Panel::Adjustments,Panel::Properties, Panel::Toolbar, Panel::Brushes, Panel::Sizes])
        );
    }
    #[test]
    fn square_tiles_wrap_across_strip_and_tabbed_strips_have_no_grip() {
        for (axis, width, height) in [
            (Axis::Horizontal, 500.0, TILE_SIZE),
            (Axis::Vertical, TILE_SIZE, 500.0),
        ] {
            let layout = tile_layout(width, height, axis, 6, true, TileStyle::Small);
            assert_eq!((layout.tiles[0].x, layout.tiles[0].y), (0.0, 0.0));
            assert!(layout.grip.is_some());
            let grip = layout.grip.unwrap();
            assert_eq!(
                (grip.width, grip.height),
                if axis == Axis::Horizontal {
                    (20.0, height)
                } else {
                    (width, 20.0)
                }
            );
            assert_eq!(
                if axis == Axis::Horizontal {
                    grip.x + grip.width
                } else {
                    grip.y + grip.height
                },
                if axis == Axis::Horizontal {
                    width
                } else {
                    height
                }
            );
            assert!(
                layout
                    .tiles
                    .iter()
                    .all(|b| b.width == 36.0 && b.height == 36.0)
            );
            assert!(
                layout
                    .tiles
                    .windows(2)
                    .all(|p| if axis == Axis::Horizontal {
                        p[0].y == p[1].y
                    } else {
                        p[0].x == p[1].x
                    })
            );
        }
        let rows = tile_layout(500.0, 82.0, Axis::Horizontal, 6, true, TileStyle::Small);
        assert_eq!(rows.tiles[0].x, rows.tiles[3].x);
        assert_eq!(rows.tiles[0].y, rows.tiles[2].y);
        let columns = tile_layout(82.0, 500.0, Axis::Vertical, 6, false, TileStyle::Small);
        assert!(columns.grip.is_none());
        assert_eq!((columns.tiles[0].x, columns.tiles[0].y), (4.0, 4.0));
        assert_eq!(columns.tiles[0].y, columns.tiles[1].y);
        assert_eq!(columns.tiles[0].x, columns.tiles[2].x);
    }
    #[test]
    fn standalone_ribbons_wrap_grow_and_unwrap_without_changing_saved_extent() {
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            let mut layout = DockLayout::default();
            // This geometry fixture explicitly exercises six tiles.
            if let PanelContent::Toolbar { tiles, .. } =
                &mut layout.panel_mut(Panel::Toolbar).unwrap().content
            {
                tiles.truncate(6);
            }
            layout.bands.retain(|b| b.id == 1);
            layout.bands[0].edge = edge;
            let horizontal = matches!(edge, Edge::Top | Edge::Bottom);
            for (length, cross) in [
                (58.0, 226.0),
                (96.0, 112.0),
                (134.0, 74.0),
                (247.0, 74.0),
                (248.0, 36.0),
                (500.0, 36.0),
            ] {
                let viewport = if horizontal {
                    [length, 800.0]
                } else {
                    [800.0, length]
                };
                let resolved = layout.resolve(viewport[0], viewport[1]);
                let g = &resolved.groups[0];
                assert_eq!(
                    if horizontal {
                        g.bounds.height
                    } else {
                        g.bounds.width
                    },
                    cross
                );
                let tiles = tile_layout(
                    g.bounds.width,
                    g.bounds.height,
                    g.axis,
                    layout.panel(Panel::Toolbar).unwrap().tiles().len(),
                    true,
                    TileStyle::Small,
                );
                let grip = tiles.grip.unwrap();
                for tile in &tiles.tiles {
                    assert_tile_fits(*tile, [g.bounds.width, g.bounds.height]);
                    assert!(if horizontal {
                        tile.x + tile.width + 2.0 <= grip.x
                    } else {
                        tile.y + tile.height + 2.0 <= grip.y
                    });
                }
                let d = &resolved.dividers[0];
                layout
                    .resize(
                        d.id,
                        [
                            d.bounds.x + d.bounds.width * 0.5,
                            d.bounds.y + d.bounds.height * 0.5,
                        ],
                        viewport,
                    )
                    .unwrap();
                assert_eq!(layout.bands[0].extent, TILE_SIZE + 6.0);
            }
        }
    }
    #[test]
    fn nested_ribbons_grow_and_tabbed_ribbons_keep_one_visible_lane() {
        for split_axis in [Axis::Horizontal, Axis::Vertical] {
            let mut layout = DockLayout::default();
            layout.bands.retain(|b| b.id == 1);
            layout.bands[0].root = DockNode::Split {
                id: 9,
                axis: split_axis,
                fraction: 0.5,
                first: Box::new(DockNode::Tabs {
                    tab_style: crate::TabStyle::default(),
                    id: 2,
                    panels: vec![Panel::Toolbar],
                    active: Panel::Toolbar,
                }),
                second: Box::new(DockNode::Tabs {
                    tab_style: crate::TabStyle::default(),
                    id: 10,
                    panels: vec![Panel::Brushes],
                    active: Panel::Brushes,
                }),
            };
            let resolved = layout.resolve(200.0, 800.0);
            let b = group(&resolved, Panel::Toolbar);
            let tiles = tile_layout(
                b.width,
                b.height,
                Axis::Horizontal,
                TOOL_TILE_COUNT,
                true,
                TileStyle::Small,
            );
            assert!(tiles.tiles.iter().all(
                |t| t.y + t.height <= b.height && t.x + t.width + 2.0 <= tiles.grip.unwrap().x
            ));
        }
        let mut layout = DockLayout::default();
        layout.bands.retain(|b| b.id == 1);
        layout.bands[0].root = DockNode::Tabs {
            tab_style: crate::TabStyle::default(),
            id: 2,
            panels: vec![Panel::Toolbar, Panel::Brushes],
            active: Panel::Toolbar,
        };
        assert_eq!(
            group(&layout.resolve(100.0, 800.0), Panel::Toolbar).height,
            TAB_BAR_HEIGHT + TILE_SIZE + 8.0
        );
        let resolved = layout.resolve(100.0, 800.0);
        let g = &resolved.groups[0];
        let first = g.tiles.as_ref().unwrap().tiles[0];
        assert!(first.y + first.height <= g.bounds.height - TAB_BAR_HEIGHT);
        // Selecting another tab must not collapse the ribbon's reserved lane.
        layout.select_tab(2, Panel::Brushes).unwrap();
        assert_eq!(layout.resolve(100.0, 800.0).groups[0].bounds, g.bounds);
    }
    #[test]
    fn toolbar_and_status_stay_between_sides_and_above_bottom() {
        let mut layout = DockLayout::default();
        let bottom_panel = layout
            .add_toolbar(None, "Bottom", &[ToolbarControl::Color])
            .unwrap();
        layout
            .move_panel(
                VIEWPORT,
                bottom_panel,
                DockTarget::Edge {
                    edge: Edge::Bottom,
                    outer: false,
                },
            )
            .unwrap();
        let r = layout.workspace(1200.0, 900.0, 48.0, 28.0);
        let toolbar = group(&r, Panel::Toolbar);
        let bottom = group(&r, bottom_panel);
        assert_eq!(toolbar.y, 48.0, "header padding must not be counted twice");
        assert_eq!(toolbar.x, r.status.x);
        assert_eq!(toolbar.width, r.status.width);
        assert!(r.status.y + r.status.height <= bottom.y);
        assert_eq!(r.work_area.y + r.work_area.height, r.status.y);
    }
    #[test]
    fn surface_coordinates_do_not_feed_back_during_resize() {
        let mut layout = DockLayout::default();
        let d = layout
            .workspace(1200.0, 900.0, 48.0, 28.0)
            .dividers
            .into_iter()
            .find(|d| d.id == 3)
            .unwrap();
        let pointer = [d.bounds.x + 1.0, d.bounds.y + 20.0];
        let drag = DividerDrag::new(pointer, d.bounds);
        for dx in [0.0, 8.0, 16.0, 32.0, 32.0, 64.0, 64.0, 0.0] {
            layout
                .resize_workspace(
                    3,
                    drag.position([pointer[0] + dx, pointer[1]]),
                    [1200.0, 900.0],
                )
                .unwrap();
            assert_eq!(layout.resolved([1200., 900.]).groups.iter()
                .find(|g| g.panels.contains(&Panel::Brushes)).unwrap().bounds.width, PANEL_MIN_WIDTH + dx);
        }
    }
    #[test]
    fn vertical_drop_zones_cover_twenty_percent_but_not_the_tab_bar() {
        let layout = DockLayout::default().workspace(1200.0, 900.0, 48.0, 28.0);
        let b = group(&layout, Panel::Layers);
        for (fraction, target) in [
            (0.01, DockTarget::Tab { group: 8, index: Some(3) }),
            (0.19, DockTarget::Tab { group: 8, index: Some(3) }),
            (0.21, DockTarget::Tab { group: 8, index: Some(0) }),
            (0.79, DockTarget::Tab { group: 8, index: Some(0) }),
            (0.81, DockTarget::Split { group: 8, edge: Edge::Bottom }),
            (0.99, DockTarget::Split { group: 8, edge: Edge::Bottom }),
        ] {
            let hint = layout
                .drop_hint(
                    b.x + b.width * 0.5,
                    b.y + TAB_BAR_HEIGHT + (b.height - TAB_BAR_HEIGHT) * fraction,
                    &[],
                    true,
                )
                .unwrap();
            assert_eq!(hint.target, target);
        }
        assert!(matches!(
            layout
                .drop_hint(b.x + 40.0, b.y + 10.0, &[], true)
                .unwrap()
                .target,
            DockTarget::Tab { .. }
        ));
    }
    #[test]
    fn floating_tabbed_toolbar_fits_dividers_and_every_tile_style() {
        let viewport = [1200., 1000.];
        for style in [
            TileStyle::Small,
            TileStyle::Medium,
            TileStyle::Large,
            TileStyle::MediumLabeled,
            TileStyle::Labeled,
        ] {
            let mut layout = crate::WorkspaceState::for_platform(crate::Platform::Mac).layout;
            layout.panel_mut(Panel::Toolbar).unwrap().tile_style = style;
            let group = layout.panel_group(Panel::Brushes).unwrap();
            layout
                .move_panel(
                    viewport,
                    Panel::Toolbar,
                    DockTarget::Tab { group, index: None },
                )
                .unwrap();
            layout.set_column_collapsed(group, true, viewport).unwrap();
            layout
                .move_item(
                    viewport,
                    DockItem::Group { group },
                    DockTarget::Float {
                        position: [500., 300.],
                    },
                )
                .unwrap();
            let resolved = layout.resolved(viewport);
            let floating = resolved.groups.iter().find(|g| g.id == group).unwrap();
            assert!(floating.floating && floating.tabs_visible);
            for tile in &floating.tiles.as_ref().unwrap().tiles {
                assert_tile_fits(*tile, [floating.bounds.width + 0.01, floating.bounds.height - TAB_BAR_HEIGHT + 0.01]);
            }
        }
    }

    #[test]
    fn tab_drop_is_independent_of_host_measurement_order() {
        let layout = DockLayout::default().workspace(1200., 900., 48., 28.);
        let group = layout.groups.iter().find(|g| g.id == 8).unwrap();
        let b = group.bounds;
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            let tabs: Vec<_> = order
                .into_iter()
                .map(|index| TabHit {
                    group: group.id,
                    index,
                    bounds: Bounds {
                        x: b.x + index as f32 * 60.,
                        y: b.y,
                        width: 60.,
                        height: TAB_BAR_HEIGHT,
                    },
                })
                .collect();
            for (x, index) in [
                (10., 0),
                (65., 1),
                (130., 2),
                (b.width - 10., group.panels.len()),
            ] {
                let hint = layout.drop_hint(b.x + x, b.y + 18., &tabs, true).unwrap();
                assert_eq!(
                    hint.target,
                    DockTarget::Tab {
                        group: group.id,
                        index: Some(index)
                    },
                    "measurement order {order:?}, x={x}"
                );
                let marker =
                    (b.x + index as f32 * 60. - 1.5).clamp(b.x, b.x + (b.width - 23.).max(0.));
                assert_eq!(hint.bounds.x, marker);
            }
        }
    }

    #[test]
    fn append_preview_is_vertical_and_clamped_before_the_grip() {
        let layout = DockLayout::default().workspace(1200.0, 900.0, 48.0, 28.0);
        let group = layout.groups.iter().find(|g| g.id == 8).unwrap();
        let b = group.bounds;
        for width in [70.0, b.width + 200.0] {
            let tabs = [TabHit {
                group: 8,
                index: 0,
                bounds: Bounds {
                    width,
                    height: TAB_BAR_HEIGHT,
                    ..b
                },
            }];
            let hint = layout.drop_hint(b.x + b.width - 10.0, b.y + 10.0, &tabs, true).unwrap();
            assert_eq!(hint.target, DockTarget::Tab { group: 8, index: Some(3) });
            assert_eq!(hint.bounds.width, 3.0);
            assert_eq!(hint.bounds.height, TILE_SIZE);
            assert_eq!(hint.bounds.y, b.y);
            assert_eq!(hint.bounds.x, (b.x + width - 1.5).min(b.x + b.width - 23.0));
        }
    }
    #[test]
    fn header_slots_take_priority_and_tabs_can_reorder_in_place() {
        let mut layout = DockLayout::default();
        layout
            .move_panel(
                VIEWPORT,
                Panel::Brushes,
                DockTarget::Tab {
                    group: 8,
                    index: None,
                },
            )
            .unwrap();
        let r = layout.workspace(1200.0, 900.0, 48.0, 28.0);
        let b = r.groups.iter().find(|g| g.id == 8).unwrap().bounds;
        let tabs = [
            TabHit {
                group: 8,
                index: 0,
                bounds: Bounds {
                    width: 70.0,
                    height: TAB_BAR_HEIGHT,
                    ..b
                },
            },
            TabHit {
                group: 8,
                index: 1,
                bounds: Bounds {
                    x: b.x + 70.0,
                    width: 90.0,
                    height: TAB_BAR_HEIGHT,
                    ..b
                },
            },
        ];
        let hint = r.drop_hint(b.x + 10.0, b.y + 5.0, &tabs, true).unwrap();
        assert_eq!(
            hint.target,
            DockTarget::Tab {
                group: 8,
                index: Some(0)
            }
        );
        assert_eq!(hint.bounds.width, 3.0);
        layout
            .move_panel(VIEWPORT, Panel::Brushes, hint.target)
            .unwrap();
        assert!(
            matches!(layout.node_mut(8).unwrap(), DockNode::Tabs {panels, ..} if *panels == [Panel::Brushes, Panel::Layers,Panel::Adjustments,Panel::Properties])
        );
        layout
            .move_panel(
                VIEWPORT,
                Panel::Brushes,
                DockTarget::Tab {
                    group: 8,
                    index: None,
                },
            )
            .unwrap();
        assert!(
            matches!(layout.node_mut(8).unwrap(), DockNode::Tabs {panels, ..} if *panels == [Panel::Layers,Panel::Adjustments,Panel::Properties, Panel::Brushes])
        );
        assert_eq!(
            r.drop_hint(b.x + 100.0, b.y + b.height - 2.0, &tabs, true)
                .unwrap()
                .target,
            DockTarget::Split {
                group: 8,
                edge: Edge::Bottom
            }
        );
    }
    #[test]
    fn workspace_bottom_clearance_keeps_controls_inside_the_full_canvas() {
        for viewport in [[375., 486.], [1200., 900.]] {
            let mut layout = DockLayout {
                bottom_inset: TILE_SIZE,
                ..Default::default()
            };
            let bottom = viewport[1] - TILE_SIZE - WORKSPACE_SPACING;
            let resolved = layout.resolved(viewport);
            assert_eq!(resolved.viewport, viewport);
            for divider in &resolved.dividers {
                let mut inset = layout.clone();
                let mut plain = layout.clone();
                plain.bottom_inset = 0.;
                let position = [viewport[0] * 0.4, viewport[1] * 0.8];
                inset
                    .resize_workspace(divider.id, position, viewport)
                    .unwrap();
                plain
                    .resize_workspace(divider.id, position, [viewport[0], viewport[1] - TILE_SIZE])
                    .unwrap();
                assert_eq!(
                    crate::workspace::durable_layout(&inset),
                    plain,
                    "Divider resizing must use the same available height as placement"
                );
            }
            for bounds in resolved
                .groups
                .iter()
                .map(|g| g.bounds)
                .chain(resolved.dividers.iter().map(|d| d.bounds))
                .chain([resolved.status])
            {
                assert!(bounds.y + bounds.height <= bottom + 0.001, "{bounds:?}");
            }
            layout
                .move_panel(
                    viewport,
                    Panel::Layers,
                    DockTarget::Float {
                        position: [100., 5000.],
                    },
                )
                .unwrap();
            let group = layout.panel_group(Panel::Layers).unwrap();
            layout
                .move_floating(group, [100., 5000.], viewport)
                .unwrap();
            let placed = layout.resolved(viewport);
            let bounds = placed.groups.iter().find(|g| g.id == group).unwrap().bounds;
            assert!(bounds.y + bounds.height <= bottom + 0.001);
            layout
                .resize_floating(group, ResizeEdge::Bottom, bounds, [0., 5000.], viewport)
                .unwrap();
            let floating = layout
                .floating
                .iter()
                .find(|f| f.root.id() == group)
                .unwrap();
            assert!(floating.position[1] + floating.height.unwrap() <= bottom + 0.001);
            let expanded = layout
                .expanded_panel(viewport, Panel::Layers, [5000., 5000.], 1.)
                .unwrap();
            assert!(expanded.bounds.y + expanded.bounds.height <= bottom + 0.001);
        }
    }

    #[test]
    fn workspace_insets_follow_panel_geometry() {
        let layout = DockLayout::default();
        let resolved = layout.workspace(1200.0, 900.0, 48.0, 28.0);
        assert_eq!(resolved.groups[0].bounds.x, 6.0);
        assert_eq!(resolved.groups[0].bounds.y, 48.0);
        let mut hidden = layout;
        hidden.bands.clear();
        let resolved = hidden.workspace(1200.0, 900.0, 48.0, 28.0);
        assert!(resolved.groups.is_empty() && resolved.dividers.is_empty());
        assert_eq!(resolved.work_area.width, 1188.0);
    }
    fn assert_tile_fits(tile: Bounds, extent: [f32; 2]) {
        assert!(tile.x >= 0. && tile.y >= 0.);
        assert!(tile.x + tile.width <= extent[0] && tile.y + tile.height <= extent[1], "{tile:?} {extent:?}");
    }

    fn group(layout: &ResolvedLayout, panel: Panel) -> Bounds {
        layout
            .groups
            .iter()
            .find(|g| g.panels.contains(&panel))
            .unwrap()
            .bounds
    }
    #[test]
    fn divider_centers_roundtrip_for_every_edge_and_nested_split() {
        let mut layout = DockLayout::default();
        let bottom_panel = layout
            .add_toolbar(None, "Bottom", &[ToolbarControl::Color])
            .unwrap();
        layout
            .move_panel(
                VIEWPORT,
                bottom_panel,
                DockTarget::Edge {
                    edge: Edge::Bottom,
                    outer: false,
                },
            )
            .unwrap();
        layout
            .move_panel(
                VIEWPORT,
                Panel::Brushes,
                DockTarget::Split {
                    group: 8,
                    edge: Edge::Top,
                },
            )
            .unwrap();
        let viewport = [1600.0, 1000.0];
        for d in layout.resolve(viewport[0], viewport[1]).dividers {
            let before = layout.clone();
            let center = [
                d.bounds.x + d.bounds.width * 0.5,
                d.bounds.y + d.bounds.height * 0.5,
            ];
            layout.resize(d.id, center, viewport).unwrap();
            assert_eq!(layout, before, "zero-distance resize should not jump");
        }
        let before = layout.clone();
        assert!(layout.resize(99, [10.0; 2], viewport).is_err());
        assert!(layout.resize(1, [f32::NAN, 0.0], viewport).is_err());
        assert_eq!(layout, before);
        layout
            .move_panel(
                VIEWPORT,
                Panel::Toolbar,
                DockTarget::Edge {
                    edge: Edge::Left,
                    outer: true,
                },
            )
            .unwrap();
        assert_eq!(
            layout.bands[0].extent,
            TILE_SIZE + 6.0,
            "a side toolbar defaults to one square tile column"
        );
    }
    #[test]
    fn adjacent_right_docks_and_tabs_preserve_every_panel() {
        let mut layout = DockLayout::default();
        layout
            .move_panel(
                VIEWPORT,
                Panel::Sizes,
                DockTarget::Edge {
                    edge: Edge::Right,
                    outer: false,
                },
            )
            .unwrap();
        let resolved = layout.resolve(1600.0, 1000.0);
        let layers = group(&resolved, Panel::Layers);
        let sizes = group(&resolved, Panel::Sizes);
        assert!(sizes.x + sizes.width <= layers.x);
        layout
            .move_panel(
                VIEWPORT,
                Panel::Brushes,
                DockTarget::Tab {
                    group: 8,
                    index: None,
                },
            )
            .unwrap();
        let node = layout.node_mut(8).unwrap();
        assert!(
            matches!(node, DockNode::Tabs {panels, active: Panel::Brushes, ..} if panels.len() == 4)
        );
        layout.select_tab(8, Panel::Layers).unwrap();
        for panel in [
            Panel::Toolbar,
            Panel::Brushes,
            Panel::Sizes,
            Panel::Layers,
            Panel::Adjustments,
            Panel::Properties,
        ] {
            assert_eq!(
                layout
                    .resolve(1600.0, 1000.0)
                    .groups
                    .iter()
                    .filter(|g| g.panels.contains(&panel))
                    .count(),
                1
            );
        }
    }
    #[test]
    fn failed_move_is_atomic_and_small_viewports_never_overlap() {
        let mut layout = DockLayout::default();
        let before = layout.clone();
        assert!(
            layout
                .move_panel(
                    VIEWPORT,
                    Panel::Brushes,
                    DockTarget::Tab {
                        group: 999,
                        index: None
                    }
                )
                .is_err()
        );
        assert_eq!(before, layout);
        layout
            .move_panel(
                VIEWPORT,
                Panel::Sizes,
                DockTarget::Split {
                    group: 8,
                    edge: Edge::Right,
                },
            )
            .unwrap();
        for size in [0.0, 12.0, 360.0, 1400.0] {
            let out = layout.resolve(size, size);
            for g in out.groups {
                assert!(g.bounds.width >= 0.0 && g.bounds.height >= 0.0);
                assert!(g.bounds.x + g.bounds.width <= size + 0.001);
            }
            assert!(out.work_area.width >= 0.0 && out.work_area.height >= 0.0);
        }
        assert!(layout.resize(4, [f32::NAN, 0.0], [1400.0, 900.0]).is_err());
    }

    #[test]
    fn wide_toolbars_spread_multi_lane_tiles_to_padding_edges_and_keep_single_lane_centered() {
        let cmd = ToolbarControl::Command { command: crate::CommandId::Undo };
        let uniform: Vec<_> = (0..6).map(|id| ToolbarTile::new(id, cmd)).collect();
        let divided = vec![
            ToolbarTile::new(0, cmd),
            ToolbarTile::new(1, cmd),
            ToolbarTile::new(2, ToolbarControl::Divider),
            ToolbarTile::new(3, cmd),
            ToolbarTile::new(4, cmd),
            ToolbarTile::new(5, cmd),
        ];
        for style in [TileStyle::Small, TileStyle::Medium, TileStyle::Large] {
            let [tw, th] = style.size();
            let gap = style.gap();
            let inner_r = style.corner_radius();
            for standalone in [true, false] {
                let pad = if standalone { 0.0 } else { TOOLBAR_PADDING };
                let outer_r = inner_r + pad;
                for lanes in [2usize, 3] {
                    let slack = 16.0;
                    let v_width = pad * 2.0 + lanes as f32 * tw + (lanes - 1) as f32 * gap + slack;
                    let v_height = 600.0;
                    let v = toolbar_tile_layout(v_width, v_height, Axis::Vertical, &uniform, standalone, style);
                    let first = v.tiles[0];
                    let last = v.tiles[lanes - 1];
                    let left_gap = first.x;
                    let right_gap = v_width - (last.x + last.width);
                    assert_eq!(left_gap, pad, "{style:?} standalone={standalone} vertical {lanes}L left");
                    assert!((right_gap - pad).abs() <= 0.5, "{style:?} standalone={standalone} vertical {lanes}L right {right_gap}");
                    assert_eq!(outer_r, inner_r + left_gap);
                    let col_gap = v.tiles[1].x - (v.tiles[0].x + v.tiles[0].width);
                    assert!(col_gap > gap + 1.0, "{style:?} vertical {lanes}L gap {col_gap} <= {gap}");
                    for (index, line) in v.insertion[..uniform.len()].iter().enumerate() {
                        let p = [line.x + line.width * 0.5, line.y + line.height * 0.5];
                        assert_eq!(v.drop_slot(p, v_width, v_height).unwrap().0, index, "{style:?} vertical drop {index}");
                    }

                    let h_width = 800.0;
                    let h_height = pad * 2.0 + lanes as f32 * th + (lanes - 1) as f32 * gap + slack;
                    let h = tile_layout(h_width, h_height, Axis::Horizontal, uniform.len(), standalone, style);
                    let min_y = h.tiles.iter().map(|b| b.y).fold(f32::INFINITY, f32::min);
                    let max_b = h.tiles.iter().map(|b| b.y + b.height).fold(0.0_f32, f32::max);
                    assert_eq!(min_y, pad, "{style:?} standalone={standalone} horiz {lanes}L top");
                    assert!((h_height - max_b - pad).abs() <= 0.5, "{style:?} standalone={standalone} horiz {lanes}L bottom");
                    let mut ys: Vec<f32> = h.tiles.iter().map(|b| b.y).collect();
                    ys.sort_by(f32::total_cmp);
                    ys.dedup_by(|a, b| (*a - *b).abs() < 0.5);
                    assert_eq!(ys.len(), lanes);
                    assert!(ys[1] - (ys[0] + th) > gap + 1.0, "{style:?} horiz {lanes}L gap");
                    for (index, line) in h.insertion[..uniform.len()].iter().enumerate() {
                        let p = [line.x + line.width * 0.5, line.y + line.height * 0.5];
                        assert_eq!(h.drop_slot(p, h_width, h_height).unwrap().0, index, "{style:?} horiz drop {index}");
                    }
                }

                let wrap_w = pad * 2.0 + 3.0 * tw + 2.0 * gap + if standalone { TOOLBAR_GRIP_SIZE + gap } else { 0.0 };
                let wrap_h = pad * 2.0 + 2.0 * th + gap + 16.0;
                let wrapped = toolbar_tile_layout(wrap_w, wrap_h, Axis::Horizontal, &divided, standalone, style);
                let min_y = wrapped.tiles.iter().filter(|b| b.width > 0.0).map(|b| b.y).fold(f32::INFINITY, f32::min);
                let max_b = wrapped.tiles.iter().filter(|b| b.width > 0.0).map(|b| b.y + b.height).fold(0.0_f32, f32::max);
                assert_eq!(min_y, pad, "{style:?} standalone={standalone} wrapped top");
                assert!((wrap_h - max_b - pad).abs() <= 0.5, "{style:?} standalone={standalone} wrapped bottom");
                assert!(max_b - th - (min_y + th) > gap + 1.0, "{style:?} wrapped inter-row gap");

                let v_single_w = pad * 2.0 + tw + 16.0;
                let v_single = toolbar_tile_layout(v_single_w, 600.0, Axis::Vertical, &uniform, standalone, style);
                assert_eq!(v_single.tiles[0].x, pad + 8.0, "{style:?} standalone={standalone} single vertical lane stays centered");

                let h_single_h = pad * 2.0 + th + 16.0;
                let h_single = tile_layout(800.0, h_single_h, Axis::Horizontal, 4, standalone, style);
                assert_eq!(h_single.tiles[0].y, pad + 8.0, "{style:?} standalone={standalone} single horizontal lane stays centered");
            }
        }

        let seven: Vec<_> = (0..7).map(|id| ToolbarTile::new(id, cmd)).collect();
        let partial = toolbar_tile_layout(280.0, 400.0, Axis::Vertical, &seven[..4], false, TileStyle::Small);
        assert_eq!(partial.tiles[0].x, TOOLBAR_PADDING);
        let partial_gap = partial.tiles[1].x - (partial.tiles[0].x + partial.tiles[0].width);
        assert!(partial_gap <= 4.0, "partial row stays packed instead of stretching: gap={partial_gap}");
        assert!(partial.tiles[3].x + partial.tiles[3].width < 180.0);

        let full = toolbar_tile_layout(280.0, 400.0, Axis::Vertical, &seven, false, TileStyle::Small);
        assert_eq!(full.tiles[0].x, TOOLBAR_PADDING);
        assert!((280.0 - (full.tiles[6].x + full.tiles[6].width) - TOOLBAR_PADDING).abs() <= 0.5);

        let one = toolbar_tile_layout(280.0, 400.0, Axis::Vertical, &seven[..1], false, TileStyle::Small);
        assert_eq!(one.tiles[0].x, TOOLBAR_PADDING);
        assert_eq!((one.insertion[0].width, one.insertion[0].height), (3.0, TILE_SIZE));
    }
}
