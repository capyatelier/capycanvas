use std::collections::HashMap;
use std::hash::Hash;

use accesskit::{Node, NodeId, Role};
use ctk::a11y::{labeled_node, set_click_enabled, toggled};
use ctk::paint::{MountedControl, MountedFocus, MountedHitShape};
use ctk::text_edit::{ImeEvent, KeyPress};
use ctk::{Border, Button, Checkbox, DialogKey, DialogScroll, Interaction, LocalHit, MenuButton, PaintCtx, PointerEvent, PointerPhase, ReorderDrag, ReorderStep,
    SegmentedControl, SegmentedItem, SliderGroup, SliderHit, TextField, TextFieldEvent, TextFieldKind, TextFieldView, ToggleSwitch, TypeStyle,
    Update, dialog_key};
use ctk_scene::{Color, CursorIcon, Radii, Rect, ShapeKind, TextAlign, TextTruncate, TransformId};

use layer_ui::{NumericControl, NumericOperation};

use super::controls::ToolNumberStyle;
use super::number_row::{NumberRow, NumberRowLayout, NumberRowMode, resolve_slider_fill_and_text};

use crate::theme::CapyCheckbox;
use crate::components::curve::CurveEditor;
use crate::components::panel_layout::ColorPanelStage;
use crate::{CapyButton, CapyClass, CapyMenuButton, CapySegmented, CapyTheme};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FormTarget { Activate, Option(usize), Step(i8), Field, Toggle(usize), Grip(usize), Surface, Slider, Reset }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FormPart<I> { pub item: I, pub target: FormTarget }

pub struct FormOption<'a> { pub label: &'a str, pub icon: Option<&'static str>, pub selected: bool }

pub enum FormControl<'a, I> {
    Switch(bool),
    Options(Vec<FormOption<'a>>),
    Menu(&'a str),
    Action(&'a str),
    Field { field: Option<&'a TextField>, placeholder: &'a str, unit: &'a str, steps: bool },
    Fields(Vec<FormField<'a, I>>),
    Value(&'a str),
    Grid { columns: usize, options: Vec<FormOption<'a>> },
    Slider { numeric: &'a NumericControl, value: f32 },
    Color(FormSwatch),
}

pub struct FormSetting<'a, I> {
    pub row: FormRow<'a, I>,
    pub reset: Option<&'a str>,
    pub toggles: Vec<FormToggle<'a>>,
}

pub struct FormField<'a, I> { pub item: I, pub field: Option<&'a TextField>, pub name: &'a str }

pub struct FormRow<'a, I> {
    pub id: I,
    pub label: &'a str,
    pub description: &'a str,
    pub control: FormControl<'a, I>,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FormSwatch { pub color: Color, pub aspect: Option<f32> }

impl FormSwatch {
    pub fn rgb(color: layer_core::color::RgbColor, aspect: Option<f32>) -> Self {
        let [r, g, b, _] = color.rgba.map(f64::from);
        let [r, g, b] = color.space.convert(layer_core::color::RgbSpace::Srgb, [r, g, b]).map(|v| v as f32);
        Self { color: Color::rgba(r, g, b, color.rgba[3]), aspect }
    }

    pub fn hex(hex: layer_color::HexColor) -> Self { Self { color: crate::color_from_hex(hex, 1.0), aspect: None } }
}

pub struct FormChip<'a> { pub swatch: FormSwatch, pub label: &'a str, pub selected: bool }

pub struct ColorStage<'a> {
    pub colors: &'a layer_ui::ColorState,
    pub headroom: f32,
    pub rendition: layer_core::color::hdr::SdrRendition,
    pub hdr_range: Option<[f32; 2]>,
    pub label: &'a str,
}

pub struct FormEntry<'a> {
    pub label: &'a str,
    pub detail: &'a str,
    pub icon: Option<&'static str>,
    pub swatch: Option<FormSwatch>,
    pub selected: bool,
    pub enabled: bool,
    pub marked: bool,
}

pub struct FormToggle<'a> { pub icon: &'static str, pub label: &'a str, pub on: bool, pub enabled: bool }

pub struct FormOrdered<'a> { pub entry: FormEntry<'a>, pub toggle: Option<FormToggle<'a>>, pub grip: bool }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrderedDrag { pub from: usize, pub to: usize, pub offset: [f32; 2] }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileSize { Preview, Large, Medium, Small }

impl TileSize {
    fn min_width(self) -> f32 {
        match self { Self::Preview => f32::MAX, Self::Large => 132.0, Self::Medium => 104.0, Self::Small => 88.0 }
    }
}

pub enum FormBlock<'a, I> {
    Heading(&'a str),
    Note(&'a str),
    Row(FormRow<'a, I>),
    Setting(FormSetting<'a, I>),
    List { id: I, entries: Vec<FormEntry<'a>> },
    Checks { id: I, entries: Vec<FormEntry<'a>> },
    Ordered { id: I, rows: Vec<FormOrdered<'a>>, drag: Option<OrderedDrag> },
    Chips { id: I, entries: Vec<FormEntry<'a>> },
    Tiles { id: I, entries: Vec<FormEntry<'a>>, size: TileSize },
    Comparison { labels: [&'a str; 2], textures: Option<[u64; 2]>, aspect: f32 },
    Swatches { id: I, chips: Vec<FormChip<'a>>, add: Option<&'a str> },
    Picker { id: I, stage: ColorStage<'a> },
    Curve { id: I, curve: CurveEditor<'a>, square: bool, readouts: Option<[FormField<'a, I>; 2]>, reset: &'a str },
    Image { texture: Option<u64>, aspect: f32 },
}

pub struct Form<'a, I> { pub blocks: Vec<FormBlock<'a, I>> }

pub struct FormBinding<'b, O, I> {
    pub owner: O,
    pub parent: NodeId,
    pub clip: Rect,
    pub bind: &'b mut dyn FnMut(FormPart<I>) -> (LocalHit, NodeId),
    pub thumb: &'b mut SliderThumb<'b, O, I>,
}

pub type SliderThumb<'b, O, I> = dyn FnMut(&mut PaintCtx<'_, LocalHit, O>, FormPart<I>, Rect, f32) -> TransformId + 'b;

struct Metrics { control: f32, gap: f32, pad: f32, cell_gap: f32, label: TypeStyle, detail: TypeStyle, heading: TypeStyle, ink: Color, muted: Color }

impl Metrics {
    fn new(theme: &CapyTheme) -> Self {
        let (m, c) = (&theme.metrics, &theme.palette);
        Self { control: m.control_height, gap: m.spacing.sm, pad: m.spacing.md, cell_gap: m.spacing.xs, label: m.typography.body, detail: m.typography.caption,
            heading: m.typography.header, ink: c.text, muted: c.secondary_text }
    }
    fn grid(&self, columns: usize, count: usize) -> [f32; 2] {
        let columns = columns.max(1);
        let span = |cells: usize| cells as f32 * self.control + cells.saturating_sub(1) as f32 * self.cell_gap;
        [span(columns.min(count)), span(count.div_ceil(columns))]
    }
    fn control_height<I>(&self, control: &FormControl<'_, I>) -> f32 {
        match control { FormControl::Grid { columns, options } => self.grid(*columns, options.len())[1].max(self.control), _ => self.control }
    }
    fn chips<'e>(&self, ctx: &PaintCtx<'_, LocalHit, impl Sized>, entries: &'e [FormEntry<'_>], width: f32) -> Vec<(Rect, &'e FormEntry<'e>)> {
        let (mut x, mut y) = (0.0_f32, 0.0_f32);
        entries.iter().map(|entry| {
            let dot = if entry.marked { self.label.line_height * 0.4 + self.gap } else { 0.0 };
            let w = (ctx.measure_text(entry.label, self.label, None).width.ceil() + self.pad * 2.0 + dot).min(width);
            if x > 0.0 && x + w > width { (x, y) = (0.0, y + self.control + self.gap); }
            let cell = Rect::new(x, y, w, self.control);
            x += w + self.gap;
            (cell, entry)
        }).collect()
    }
    fn trailing(&self, setting: &FormSetting<'_, impl Sized>) -> f32 { setting.toggles.len() as f32 * (self.control + self.gap) }
    fn tile_columns(&self, width: f32, min_width: f32) -> usize { (((width + self.gap) / (min_width + self.gap)).floor() as usize).max(1) }
    fn tile_width(&self, width: f32, columns: usize) -> f32 { (width - self.gap * (columns as f32 - 1.0)) / columns as f32 }
    fn entry_height(&self, entry: &FormEntry<'_>) -> f32 {
        let text = self.label.line_height + if entry.detail.is_empty() { 0.0 } else { self.detail.line_height };
        text.max(self.control) + self.gap
    }
    fn stage_height(&self, tile: f32) -> f32 { (tile * 0.62).min(self.control * 4.0) }
    fn comparison_cells(&self, width: f32) -> [Rect; 2] {
        let layout = layer_ui::comparison_layout(width);
        let height = self.label.line_height + layout.height;
        if layout.split {
            let cell = (width - layout.gap) * 0.5;
            [Rect::new(0.0, 0.0, cell, height), Rect::new(cell + layout.gap, 0.0, cell, height)]
        } else {
            [Rect::new(0.0, 0.0, width, height), Rect::new(0.0, height + self.gap, width, height)]
        }
    }
    fn tile_height(&self, tile: f32) -> f32 { self.stage_height(tile) + self.label.line_height + self.detail.line_height + self.gap * 2.0 }
    fn chip_columns(&self, width: f32) -> usize { self.tile_columns(width, self.control) }
    fn chip(&self, area: Rect, index: usize) -> Rect {
        let columns = self.chip_columns(area.width);
        let pitch = self.control + self.gap;
        Rect::new(area.x + (index % columns) as f32 * pitch, area.y + (index / columns) as f32 * pitch, self.control, self.control)
    }
}

impl<I: Copy + Eq + Hash> Form<'_, I> {
    fn control_width(&self, ctx: &PaintCtx<'_, LocalHit, impl Sized>, theme: &CapyTheme, row: &FormRow<'_, I>, width: f32) -> f32 {
        let m = Metrics::new(theme);
        let text = |label: &str| ctx.measure_text(label, m.label, None).width.ceil();
        let share = if row.label.is_empty() { 1.0 } else { 0.6 };
        let span = match &row.control {
            FormControl::Switch(_) => theme.metrics.prop_toggle_width,
            FormControl::Options(options) => options.iter().map(|o| text(o.label) + m.pad * 2.0).sum::<f32>().max(m.control * options.len() as f32),
            FormControl::Menu(label) => theme.menu_button_natural_width(CapyMenuButton::ChoiceField, ctx.tone,
                |style| ctx.measure_text(label, style, None).width.ceil()),
            FormControl::Action(label) => text(label) + m.pad * 2.0,
            FormControl::Field { .. } if row.label.is_empty() => f32::MAX,
            FormControl::Field { unit, steps, .. } => 160.0 + if unit.is_empty() { 0.0 } else { text(unit) + m.gap }
                + if *steps { (m.control + m.gap) * 2.0 } else { 0.0 },
            FormControl::Fields(fields) => fields.len() as f32 * (m.control * 3.0 + m.gap),
            FormControl::Value(value) => text(value),
            FormControl::Grid { columns, options } => m.grid(*columns, options.len())[0],
            FormControl::Slider { .. } => f32::MAX,
            FormControl::Color(_) => m.control * 2.0,
        };
        span.min(width * share)
    }

    pub fn natural_width(&self, ctx: &PaintCtx<'_, LocalHit, impl Sized>, theme: &CapyTheme) -> f32 {
        let m = Metrics::new(theme);
        self.blocks.iter().map(|block| match block {
            FormBlock::Row(row) => ctx.measure_text(row.label, m.label, None).width.ceil() + m.pad + self.control_width(ctx, theme, row, f32::MAX),
            FormBlock::Setting(setting) => ctx.measure_text(setting.row.label, m.label, None).width.ceil() + m.pad * 2.0 + m.control
                + self.control_width(ctx, theme, &setting.row, f32::MAX).min(240.0) + m.trailing(setting),
            _ => 0.0,
        }).fold(0.0, f32::max)
    }

    fn row_height(&self, ctx: &PaintCtx<'_, LocalHit, impl Sized>, theme: &CapyTheme, row: &FormRow<'_, I>, width: f32) -> f32 {
        let m = Metrics::new(theme);
        let label = (width - self.control_width(ctx, theme, row, width) - m.pad).max(m.control);
        let description = if row.description.is_empty() { 0.0 } else { ctx.measure_text(row.description, m.detail, Some(label)).height };
        (m.label.line_height + description).max(m.control_height(&row.control)) + m.gap * 2.0
    }

    fn block_height(&self, ctx: &PaintCtx<'_, LocalHit, impl Sized>, theme: &CapyTheme, block: &FormBlock<'_, I>, width: f32) -> f32 {
        let m = Metrics::new(theme);
        match block {
            FormBlock::Heading(_) => m.heading.line_height + m.pad,
            FormBlock::Note(text) => ctx.measure_text(text, m.detail, Some(width)).height + m.gap,
            FormBlock::Row(row) => self.row_height(ctx, theme, row, width),
            FormBlock::Setting(setting) => self.row_height(ctx, theme, &setting.row, width - m.trailing(setting)),
            FormBlock::List { entries, .. } | FormBlock::Checks { entries, .. } => entries.iter().map(|e| m.entry_height(e)).sum(),
            FormBlock::Ordered { rows, .. } => rows.iter().map(|row| m.entry_height(&row.entry)).sum(),
            FormBlock::Chips { entries, .. } => m.chips(ctx, entries, width).last().map_or(0.0, |(cell, _)| cell.max_y() + m.gap),
            FormBlock::Tiles { entries, size, .. } => {
                let columns = m.tile_columns(width, size.min_width());
                let rows = entries.len().div_ceil(columns) as f32;
                rows * (m.tile_height(m.tile_width(width, columns)) + m.gap)
            }
            FormBlock::Comparison { .. } => m.comparison_cells(width)[1].max_y() + m.gap,
            FormBlock::Swatches { chips, add, .. } => (chips.len() + usize::from(add.is_some())).div_ceil(m.chip_columns(width)) as f32 * (m.control + m.gap),
            FormBlock::Picker { stage, .. } => ColorPanelStage::bare_height(width, stage.hdr_range.is_some()) + m.gap,
            FormBlock::Curve { curve, square, readouts, .. } => curve.height(width, *square) + m.gap + m.control + m.gap
                + if readouts.is_some() { m.control + m.gap } else { 0.0 },
            FormBlock::Image { .. } => layer_ui::comparison_layout(width).height * 2.0 + m.gap,
        }
    }

    pub fn height(&self, ctx: &PaintCtx<'_, LocalHit, impl Sized>, theme: &CapyTheme, width: f32) -> f32 {
        self.blocks.iter().map(|block| self.block_height(ctx, theme, block, width)).sum()
    }

    pub fn paint<O: Copy + Eq + Hash>(&self, ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, rect: Rect, binding: &mut FormBinding<'_, O, I>) {
        let m = Metrics::new(theme);
        let mut y = rect.y;
        for block in &self.blocks {
            let height = self.block_height(ctx, theme, block, rect.width);
            let area = Rect::new(rect.x, y, rect.width, height);
            y += height;
            if area.intersect(binding.clip.translate(0.0, ctx.scroll_y())).is_empty() { continue; }
            match block {
                FormBlock::Heading(text) => {
                    let line = Rect::new(area.x, area.max_y() - m.heading.line_height - m.gap, area.width, m.heading.line_height);
                    ctx.declare(line).text(*text, m.heading, m.ink, TextAlign::Start).max_lines(Some(1)).finish();
                }
                FormBlock::Note(text) => {
                    ctx.declare(area).text(*text, m.detail, m.muted, TextAlign::Start).max_lines(None).finish();
                }
                FormBlock::Row(row) => self.paint_row(ctx, theme, row, None, area, binding),
                FormBlock::Setting(setting) => {
                    let row = Rect::new(area.x, area.y, area.width - m.trailing(setting), area.height);
                    self.paint_row(ctx, theme, &setting.row, setting.reset, row, binding);
                    for (index, toggle) in setting.toggles.iter().enumerate() {
                        let x = row.max_x() + m.gap + index as f32 * (m.control + m.gap);
                        let r = Rect::new(x, area.y + (area.height - m.control) * 0.5, m.control, m.control);
                        paint_toggle(ctx, theme, binding, FormPart { item: setting.row.id, target: FormTarget::Toggle(index) }, toggle, r);
                    }
                }
                FormBlock::List { id, entries } | FormBlock::Checks { id, entries } => {
                    let checks = matches!(block, FormBlock::Checks { .. });
                    let mut top = area.y;
                    for (index, entry) in entries.iter().enumerate() {
                        let cell = Rect::new(area.x, top, area.width, m.entry_height(entry));
                        top = cell.max_y();
                        let state = bind_control(ctx, binding, FormPart { item: *id, target: FormTarget::Option(index) }, cell, entry.enabled,
                            MountedFocus::Button, |r| if checks { check_node(entry, r) } else { choice_node(Role::Tab, entry, r) });
                        paint_entry(ctx, theme, &m, entry, cell, state, if checks { Trailing::Check } else { Trailing::Reserve(0.0) });
                    }
                }
                FormBlock::Ordered { id, rows, drag } => {
                    let mut top = area.y;
                    let mut cells = Vec::with_capacity(rows.len());
                    let mut states = Vec::with_capacity(rows.len());
                    for (index, row) in rows.iter().enumerate() {
                        let cell = Rect::new(area.x, top, area.width, m.entry_height(&row.entry));
                        top = cell.max_y();
                        cells.push(cell);
                        let part = |target| FormPart { item: *id, target };
                        let state = bind_control(ctx, binding, part(FormTarget::Option(index)), cell, row.entry.enabled,
                            MountedFocus::Button, |r| choice_node(Role::ListItem, &row.entry, r));
                        let slots = usize::from(row.toggle.is_some()) + usize::from(row.grip);
                        paint_entry(ctx, theme, &m, &row.entry, cell, state, Trailing::Reserve((m.control + m.gap) * slots as f32));
                        states.push(state);
                        let mut right = cell.max_x() - m.pad;
                        let mut slot = || {
                            right -= m.control;
                            let r = Rect::new(right, cell.y + (cell.height - m.control) * 0.5, m.control, m.control);
                            right -= m.gap;
                            r
                        };
                        if row.grip {
                            let r = slot();
                            let (hit, node) = (binding.bind)(part(FormTarget::Grip(index)));
                            let cursor = ctk::CursorRole::Handle { lifted: drag.is_some() }.icon();
                            MountedControl { hit, spec: MountedFocus::Button.control(node, cursor), shape: MountedHitShape::Rect }
                                .bind(ctx, binding.owner, r, binding.clip);
                            if ctx.declares_a11y() {
                                ctx.a11y_owned_scrolled(Some(binding.parent), node, binding.owner, r, binding.clip, || labeled_node(Role::Button, "", row.entry.label, Some(r)));
                            }
                            let size = theme.metrics.icon.md;
                            ctx.declare(Rect::new(r.x + (r.width - size) * 0.5, r.y + (r.height - size) * 0.5, size, size))
                                .icon("layer-grip-symbolic", m.muted, Some(size)).finish();
                        }
                        if let Some(toggle) = &row.toggle {
                            let r = slot();
                            let state = bind_control(ctx, binding, part(FormTarget::Toggle(index)), r, toggle.enabled, MountedFocus::Button, |r| {
                                let mut node = labeled_node(Role::Switch, "", toggle.label, Some(r));
                                node.set_toggled(toggled(toggle.on));
                                node
                            });
                            Button::new(CapyButton::Ghost, r).icon(toggle.icon).state(state.with(Interaction::SELECTED, toggle.on)).paint(ctx, theme);
                        }
                    }
                    if let Some((drag, row, cell, state)) = drag.and_then(|drag| Some((drag, rows.get(drag.from)?, cells.get(drag.from)?, *states.get(drag.from)?))) {
                        let edge = cells.get(drag.to).map_or(area.y + area.height, |cell| cell.y);
                        ctk::DropIndicator { rect: Rect::new(area.x, edge - 1.0, area.width, 2.0) }.paint(ctx, theme);
                        let ghost = cell.translate(drag.offset[0], drag.offset[1]);
                        ctk::PickupGhost { rect: ghost, removing: false }.paint(ctx, theme, |ctx, rect| {
                            paint_entry(ctx, theme, &m, &row.entry, rect, state, Trailing::Reserve(0.0));
                        });
                    }
                }
                FormBlock::Chips { id, entries } => {
                    for (index, (cell, entry)) in m.chips(ctx, entries, area.width).into_iter().enumerate() {
                        let cell = cell.translate(area.x, area.y);
                        let state = bind_control(ctx, binding, FormPart { item: *id, target: FormTarget::Option(index) }, cell, entry.enabled,
                            MountedFocus::Button, |r| choice_node(Role::Tab, entry, r));
                        Button::new(CapyButton::PanelAction, cell).label(entry.label).state(state.with(Interaction::SELECTED, entry.selected)).paint(ctx, theme);
                        if entry.marked {
                            let dot = m.label.line_height * 0.4;
                            ctx.declare(Rect::new(cell.max_x() - m.pad - dot, cell.y + (cell.height - dot) * 0.5, dot, dot))
                                .shape(ShapeKind::Circle).radii(Radii::uniform(dot * 0.5)).fill(theme.palette.accent).finish();
                        }
                    }
                }
                FormBlock::Tiles { id, entries, size } => {
                    let columns = m.tile_columns(area.width, size.min_width());
                    let tile = m.tile_width(area.width, columns);
                    for (index, entry) in entries.iter().enumerate() {
                        let (row, column) = (index / columns, index % columns);
                        let cell = Rect::new(area.x + column as f32 * (tile + m.gap), area.y + row as f32 * (m.tile_height(tile) + m.gap), tile, m.tile_height(tile));
                        let state = bind_control(ctx, binding, FormPart { item: *id, target: FormTarget::Option(index) }, cell, entry.enabled,
                            MountedFocus::Button, |r| choice_node(Role::RadioButton, entry, r));
                        paint_tile(ctx, theme, &m, entry, cell, state);
                    }
                }
                FormBlock::Comparison { labels, textures, aspect } => {
                    for (index, cell) in m.comparison_cells(area.width).into_iter().enumerate() {
                        let cell = cell.translate(area.x, area.y);
                        let label = Rect::new(cell.x, cell.y, cell.width, m.label.line_height);
                        ctx.declare(label).text(labels[index], m.detail, m.muted, TextAlign::Center).max_lines(Some(1)).finish();
                        let stage = Rect::new(cell.x, label.max_y(), cell.width, cell.height - label.height);
                        paint_stage(ctx, theme, stage, textures.map(|textures| textures[index]), *aspect);
                    }
                }
                FormBlock::Swatches { id, chips, add } => {
                    for (index, chip) in chips.iter().enumerate() {
                        let cell = m.chip(area, index);
                        let state = bind_control(ctx, binding, FormPart { item: *id, target: FormTarget::Option(index) }, cell, true, MountedFocus::Button, |r| {
                            let mut node = labeled_node(Role::Button, "", chip.label, Some(r));
                            node.set_selected(chip.selected);
                            node
                        });
                        paint_chip(ctx, theme, chip, cell, state);
                    }
                    if let Some(label) = add {
                        let cell = m.chip(area, chips.len());
                        let state = bind_control(ctx, binding, FormPart { item: *id, target: FormTarget::Activate }, cell, true, MountedFocus::Button,
                            |r| labeled_node(Role::Button, "", *label, Some(r)));
                        Button::new(CapyButton::Standard, cell).icon("list-add-symbolic").state(state).paint(ctx, theme);
                    }
                }
                FormBlock::Curve { id, curve, square, readouts, reset } => {
                    let height = curve.height(area.width, *square);
                    let width = if *square { height } else { area.width };
                    let plot = Rect::new(area.x + (area.width - width) * 0.5, area.y, width, height);
                    curve.paint(ctx, theme, plot);
                    bind_control(ctx, binding, FormPart { item: *id, target: FormTarget::Surface }, plot, !curve.disabled, MountedFocus::Button,
                        |r| labeled_node(Role::Canvas, "", &curve.view.controls.help, Some(r)));
                    let axis = &curve.view.controls.axes[0];
                    let row = Rect::new(plot.x, plot.max_y() + m.gap, plot.width, m.control);
                    let reset_width = if curve.view.modified { m.control + m.gap } else { 0.0 };
                    let text = Rect::new(row.x, row.y + (row.height - m.detail.line_height) * 0.5, row.width - reset_width, m.detail.line_height);
                    for (label, align) in [(&axis.minimum, TextAlign::Start), (&axis.label, TextAlign::Center), (&axis.maximum, TextAlign::End)] {
                        ctx.declare(text).text(label.as_str(), m.detail, m.muted, align).max_lines(Some(1)).finish();
                    }
                    if curve.view.modified {
                        let button = Rect::new(row.max_x() - m.control, row.y, m.control, m.control);
                        let state = bind_control(ctx, binding, FormPart { item: *id, target: FormTarget::Activate }, button, !curve.disabled, MountedFocus::Button,
                            |r| labeled_node(Role::Button, "", *reset, Some(r)));
                        Button::new(CapyButton::Standard, button).icon("layer-reset-symbolic").state(state).paint(ctx, theme);
                    }
                    if let Some(fields) = readouts {
                        let width = (row.width - m.gap) * 0.5;
                        for (index, field) in fields.iter().enumerate() {
                            let input = Rect::new(row.x + index as f32 * (width + m.gap), row.max_y() + m.gap, width, m.control);
                            paint_field(ctx, theme, binding, FormField { item: field.item, field: field.field, name: field.name }, field.name, input, !curve.disabled);
                        }
                    }
                }
                FormBlock::Picker { id, stage } => {
                    let Some(picker) = ColorPanelStage::bare(area, stage.hdr_range.is_some()) else { continue };
                    let ev = stage.hdr_range.map_or(0.0, |_| stage.colors.hdr_intensity());
                    picker.paint_picker(ctx, theme, stage.colors, stage.headroom, stage.rendition, ev, stage.hdr_range);
                    let surface = Rect::new(area.x, area.y, area.width, area.height - m.gap);
                    bind_control(ctx, binding, FormPart { item: *id, target: FormTarget::Surface }, surface, true, MountedFocus::Button,
                        |r| labeled_node(Role::ColorWell, "", stage.label, Some(r)));
                }
                FormBlock::Image { texture, aspect } => paint_stage(ctx, theme, Rect::new(area.x, area.y, area.width, area.height - m.gap), *texture, *aspect),
            }
        }
    }

    fn paint_row<O: Copy + Eq + Hash>(
        &self, ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, row: &FormRow<'_, I>, reset: Option<&str>, area: Rect,
        binding: &mut FormBinding<'_, O, I>,
    ) {
        let m = Metrics::new(theme);
        let control_width = self.control_width(ctx, theme, row, area.width);
        let label_width = (area.width - control_width - m.pad).max(0.0);
        let text_ink = if row.enabled { m.ink } else { m.muted };
        let label = Rect::new(area.x, area.y + m.gap, label_width, m.label.line_height);
        ctx.declare(label).text(row.label, m.label, text_ink, TextAlign::Start).text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
        if let Some(tooltip) = reset {
            let side = m.label.line_height;
            let x = (label.x + ctx.measure_text(row.label, m.label, None).width.ceil() + m.gap).min(label.max_x() - side);
            let target = Rect::new(x, label.y, side, side);
            let state = bind_control(ctx, binding, FormPart { item: row.id, target: FormTarget::Reset }, target, row.enabled, MountedFocus::Button,
                |r| labeled_node(Role::Button, "", tooltip, Some(r)));
            let dot = side * 0.4;
            let fill = theme.state_tint(theme.palette.accent, state, 0.16, 0.32);
            ctx.declare(Rect::new(target.x + (side - dot) * 0.5, target.y + (side - dot) * 0.5, dot, dot))
                .shape(ShapeKind::Circle).radii(Radii::uniform(dot * 0.5)).fill(fill).finish();
        }
        if !row.description.is_empty() {
            let below = Rect::new(area.x, label.max_y(), label_width, area.max_y() - label.max_y() - m.gap);
            ctx.declare(below).text(row.description, m.detail, m.muted, TextAlign::Start).max_lines(None).finish();
        }
        let control_height = m.control_height(&row.control);
        let control = Rect::new(area.max_x() - control_width, area.y + (area.height - control_height) * 0.5, control_width, control_height);
        let part = |target| FormPart { item: row.id, target };
        let named = |role: Role, r: Rect| labeled_node(role, "", row.label, Some(r));
        match &row.control {
            FormControl::Switch(on) => {
                let switch = Rect::new(control.max_x() - theme.metrics.prop_toggle_width, area.y + (area.height - theme.metrics.prop_toggle_height) * 0.5,
                    theme.metrics.prop_toggle_width, theme.metrics.prop_toggle_height);
                let state = bind_control(ctx, binding, part(FormTarget::Activate), switch, row.enabled, MountedFocus::Button, |r| {
                    let mut node = named(Role::Switch, r);
                    node.set_toggled(toggled(*on));
                    node
                });
                ToggleSwitch { class: CapyClass, rect: switch, on: *on, state }.paint(ctx, theme);
            }
            FormControl::Options(options) => {
                let width = control.width / options.len().max(1) as f32;
                let mut items = Vec::with_capacity(options.len());
                for (index, option) in options.iter().enumerate() {
                    let cell = Rect::new(control.x + index as f32 * width, control.y, width, control.height);
                    let state = bind_control(ctx, binding, part(FormTarget::Option(index)), cell, row.enabled, MountedFocus::Button, |r| {
                        let mut node = labeled_node(Role::RadioButton, "", option.label, Some(r));
                        node.set_toggled(toggled(option.selected));
                        node
                    });
                    items.push(SegmentedItem { label: option.icon.is_none().then_some(option.label), icon: option.icon, selected: option.selected, state });
                }
                SegmentedControl { class: CapySegmented::Linked, rect: control, items: &items }.paint_linked(ctx, theme, false, |_, _, _| {});
            }
            FormControl::Menu(value) => {
                let state = bind_control(ctx, binding, part(FormTarget::Activate), control, row.enabled, MountedFocus::Button, |r| {
                    let mut node = named(Role::ComboBox, r);
                    node.set_value(*value);
                    node.set_has_popup(accesskit::HasPopup::Menu);
                    node
                });
                MenuButton { class: CapyMenuButton::ChoiceField, rect: control, icon: None, label: value, state }.paint(ctx, theme);
            }
            FormControl::Action(label) => {
                let state = bind_control(ctx, binding, part(FormTarget::Activate), control, row.enabled, MountedFocus::Button,
                    |r| labeled_node(Role::Button, "", *label, Some(r)));
                Button::new(CapyButton::Standard, control).label(label).state(state).paint(ctx, theme);
            }
            FormControl::Field { field, placeholder, unit, steps } => {
                let step = if *steps { m.control + m.gap } else { 0.0 };
                let unit_width = if unit.is_empty() { 0.0 } else { ctx.measure_text(unit, m.label, None).width.ceil() + m.gap };
                let input = Rect::new(control.x, control.y, (control.width - step * 2.0 - unit_width).max(m.control), control.height);
                paint_field(ctx, theme, binding, FormField { item: row.id, field: *field, name: row.label }, placeholder, input, row.enabled);
                if !unit.is_empty() {
                    let r = Rect::new(input.max_x() + m.gap, control.y + (control.height - m.label.line_height) * 0.5, unit_width - m.gap, m.label.line_height);
                    ctx.declare(r).text(*unit, m.label, m.muted, TextAlign::Start).max_lines(Some(1)).finish();
                }
                if *steps {
                    for (index, (delta, icon)) in [(-1i8, "layer-minus-symbolic"), (1, "layer-plus-symbolic")].into_iter().enumerate() {
                        let r = Rect::new(control.max_x() - step * (2 - index) as f32 + m.gap, control.y, m.control, m.control);
                        let state = bind_control(ctx, binding, part(FormTarget::Step(delta)), r, row.enabled, MountedFocus::Button,
                            |r| labeled_node(Role::Button, "", row.label, Some(r)));
                        Button::new(CapyButton::Standard, r).icon(icon).state(state).paint(ctx, theme);
                    }
                }
            }
            FormControl::Fields(fields) => {
                let width = (control.width - m.gap * (fields.len() as f32 - 1.0)) / fields.len().max(1) as f32;
                for (index, entry) in fields.iter().enumerate() {
                    let input = Rect::new(control.x + index as f32 * (width + m.gap), control.y, width, control.height);
                    paint_field(ctx, theme, binding, FormField { item: entry.item, field: entry.field, name: entry.name }, entry.name, input, row.enabled);
                }
            }
            FormControl::Value(value) => {
                let r = Rect::new(control.x, control.y + (control.height - m.label.line_height) * 0.5, control.width, m.label.line_height);
                ctx.declare(r).text(*value, m.label, m.muted, TextAlign::End).max_lines(Some(1)).finish();
            }
            FormControl::Grid { columns, options } => {
                let columns = (*columns).max(1);
                let pitch = m.control + m.cell_gap;
                for (index, option) in options.iter().enumerate() {
                    let cell = Rect::new(control.x + (index % columns) as f32 * pitch, control.y + (index / columns) as f32 * pitch, m.control, m.control);
                    let state = bind_control(ctx, binding, part(FormTarget::Option(index)), cell, row.enabled, MountedFocus::Button, |r| {
                        let mut node = labeled_node(Role::RadioButton, "", option.label, Some(r));
                        node.set_toggled(toggled(option.selected));
                        node
                    });
                    let button = Button::new(CapyButton::PanelAction, cell).state(state.with(Interaction::SELECTED, option.selected));
                    match option.icon {
                        Some(icon) => button.icon(icon).paint(ctx, theme),
                        None => button.paint(ctx, theme),
                    };
                }
            }
            FormControl::Color(swatch) => {
                let state = bind_control(ctx, binding, part(FormTarget::Activate), control, row.enabled, MountedFocus::Button,
                    |r| labeled_node(Role::Button, "", row.label, Some(r)));
                let border = if state.is_focused() { Border::new(theme.palette.accent, theme.metrics.border.selected) }
                    else { Border::new(theme.palette.border, theme.metrics.border.thin) };
                ctx.declare(control).radii(Radii::uniform(theme.metrics.radius.control)).fill(swatch.color).border(border).finish();
            }
            FormControl::Slider { numeric, value } => {
                let (fill, readout) = resolve_slider_fill_and_text(numeric, *value);
                let (hit, node) = (binding.bind)(part(FormTarget::Slider));
                let state = ctx.interaction_for_owned(&binding.owner, &hit, Some(node)).with(Interaction::DISABLED, !row.enabled);
                let layout = NumberRowLayout::for_control(ctx, theme, ToolNumberStyle::Inline, control, numeric, ("", Some(&readout)), state);
                if row.enabled {
                    MountedControl { hit, spec: MountedFocus::Button.control(node, CursorIcon::Default), shape: MountedHitShape::Rect }
                        .bind(ctx, binding.owner, layout.hit_rect, binding.clip);
                }
                if ctx.declares_a11y() {
                    ctx.a11y_owned_scrolled(Some(binding.parent), node, binding.owner, layout.hit_rect, binding.clip, || {
                        let mut declared = labeled_node(Role::Slider, "", row.label, Some(layout.hit_rect));
                        declared.set_numeric_value(f64::from(*value));
                        declared.set_min_numeric_value(numeric.min);
                        declared.set_max_numeric_value(numeric.max);
                        declared.set_value(readout.as_str());
                        set_click_enabled(&mut declared, row.enabled);
                        declared
                    });
                }
                let thumb_transform = (binding.thumb)(ctx, part(FormTarget::Slider), layout.track_rect.unwrap_or(layout.hit_rect), fill);
                NumberRow { layout, label: "", readout: &readout, mode: NumberRowMode::Slider { fill, thumb_transform },
                    row_state: state, readout_state: state, editor: None, invalid: false }.paint(ctx, theme);
            }
        }
    }
}

fn paint_field<O: Copy + Eq + Hash, I>(
    ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, binding: &mut FormBinding<'_, O, I>, entry: FormField<'_, I>, placeholder: &str, input: Rect, enabled: bool,
) {
    let (hit, node) = (binding.bind)(FormPart { item: entry.item, target: FormTarget::Field });
    let world = enabled.then(|| MountedControl { hit, spec: MountedFocus::Text.control(node, CursorIcon::Text), shape: MountedHitShape::Rect }
        .bind(ctx, binding.owner, input, binding.clip)).flatten();
    let state = ctx.interaction_for_owned(&binding.owner, &hit, Some(node)).with(Interaction::DISABLED, !enabled);
    let Some(field) = entry.field else { return };
    field.set_node(node);
    field.place(world);
    TextFieldView { class: CapyClass, field, rect: input, state, placeholder: Some(placeholder), invalid: false }.paint(ctx, theme);
    if ctx.declares_a11y() {
        ctx.a11y_owned_scrolled(Some(binding.parent), node, binding.owner, input, binding.clip, || field.accessibility("", entry.name, input, false));
    }
}

fn paint_stage<O>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, stage: Rect, texture: Option<u64>, aspect: f32) {
    ctx.declare(stage).radii(Radii::uniform(theme.metrics.radius.control)).fill(theme.palette.paper_tile_fill).finish();
    let fit = (stage.width / aspect.max(0.01)).min(stage.height);
    let image = Rect::new(stage.x + (stage.width - fit * aspect) * 0.5, stage.y + (stage.height - fit) * 0.5, fit * aspect, fit);
    if let Some(texture) = texture {
        ctx.declare(image).image(texture, [0.0, 0.0, 1.0, 1.0], Color::WHITE).finish();
    }
}

fn bind_control<O: Copy + Eq + Hash, I>(
    ctx: &mut PaintCtx<'_, LocalHit, O>, binding: &mut FormBinding<'_, O, I>, part: FormPart<I>, rect: Rect, enabled: bool,
    focus: MountedFocus, node: impl FnOnce(Rect) -> Node,
) -> Interaction {
    let (hit, id) = (binding.bind)(part);
    if enabled {
        MountedControl { hit, spec: focus.control(id, CursorIcon::Default), shape: MountedHitShape::Rect }.bind(ctx, binding.owner, rect, binding.clip);
    }
    let state = ctx.interaction_for_owned(&binding.owner, &hit, Some(id));
    if ctx.declares_a11y() {
        ctx.a11y_owned_scrolled(Some(binding.parent), id, binding.owner, rect, binding.clip, || {
            let mut declared = node(rect);
            set_click_enabled(&mut declared, enabled);
            declared
        });
    }
    state.with(Interaction::DISABLED, !enabled)
}

fn paint_toggle<O: Copy + Eq + Hash, I>(
    ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, binding: &mut FormBinding<'_, O, I>, part: FormPart<I>, toggle: &FormToggle<'_>, rect: Rect,
) {
    let state = bind_control(ctx, binding, part, rect, toggle.enabled, MountedFocus::Button, |r| {
        let mut node = labeled_node(Role::Button, "", toggle.label, Some(r));
        node.set_toggled(toggled(toggle.on));
        node
    });
    let ink = if toggle.on && toggle.enabled { theme.palette.text } else { theme.palette.secondary_text.with_alpha(0.5) };
    ctx.declare(rect).radii(Radii::uniform(theme.metrics.radius.control)).fill(theme.state_tint(Color::TRANSPARENT, state, 0.08, 0.16)).finish();
    let size = theme.metrics.icon.md;
    ctx.declare(Rect::new(rect.x + (rect.width - size) * 0.5, rect.y + (rect.height - size) * 0.5, size, size)).icon(toggle.icon, ink, Some(size)).finish();
}

fn check_node(entry: &FormEntry<'_>, rect: Rect) -> Node {
    let mut node = labeled_node(Role::CheckBox, "", entry.label, Some(rect));
    if !entry.detail.is_empty() { node.set_description(entry.detail); }
    node.set_toggled(toggled(entry.selected));
    node
}

fn choice_node(role: Role, entry: &FormEntry<'_>, rect: Rect) -> Node {
    let mut node = labeled_node(role, "", entry.label, Some(rect));
    if !entry.detail.is_empty() { node.set_description(entry.detail); }
    node.set_selected(entry.selected);
    node
}

fn selection(theme: &CapyTheme, selected: bool, state: Interaction) -> (Color, Border) {
    let c = &theme.palette;
    let base = if selected { c.selection } else { Color::TRANSPARENT };
    let border = if state.is_focused() { Border::new(c.accent, theme.metrics.border.selected) } else { Border::NONE };
    (theme.state_tint(base, state, 0.08, 0.16), border)
}

#[derive(Clone, Copy)]
enum Trailing { Check, Reserve(f32) }

fn paint_entry<O>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, m: &Metrics, entry: &FormEntry<'_>, cell: Rect, state: Interaction, trailing: Trailing) {
    let (check, reserved) = match trailing { Trailing::Check => (true, 0.0), Trailing::Reserve(width) => (false, width) };
    let (fill, border) = selection(theme, entry.selected && !check, state);
    ctx.declare(cell).radii(Radii::uniform(theme.metrics.radius.control)).fill(fill).border(border).finish();
    let ink = if entry.enabled { m.ink } else { m.muted };
    let mut x = cell.x + m.pad;
    let mut right = cell.max_x() - m.pad - reserved;
    if check {
        let size = theme.metrics.icon.md;
        right -= size;
        let rect = Rect::new(right, cell.y, size, cell.height);
        Checkbox { class: CapyCheckbox::Standard, rect, checked: entry.selected, label: None, state }.paint(ctx, theme);
        right -= m.gap;
    }
    if let Some(icon) = entry.icon {
        let size = theme.metrics.icon.md;
        ctx.declare(Rect::new(x, cell.y + (cell.height - size) * 0.5, size, size)).icon(icon, ink, Some(size)).finish();
        x += size + m.gap;
    }
    if let Some(swatch) = entry.swatch {
        let size = m.control - m.gap * 2.0;
        ctx.declare(Rect::new(x, cell.y + (cell.height - size) * 0.5, size, size)).radii(Radii::uniform(size * 0.5)).fill(swatch.color).finish();
        x += size + m.gap;
    }
    if entry.marked {
        let dot = m.label.line_height * 0.4;
        right -= dot;
        ctx.declare(Rect::new(right, cell.y + (cell.height - dot) * 0.5, dot, dot)).shape(ShapeKind::Circle).radii(Radii::uniform(dot * 0.5))
            .fill(theme.palette.accent).finish();
        right -= m.gap;
    }
    let lines = m.label.line_height + if entry.detail.is_empty() { 0.0 } else { m.detail.line_height };
    let top = cell.y + (cell.height - lines) * 0.5;
    let width = (right - x).max(0.0);
    ctx.declare(Rect::new(x, top, width, m.label.line_height)).text(entry.label, m.label, ink, TextAlign::Start).max_lines(Some(1)).finish();
    if !entry.detail.is_empty() {
        ctx.declare(Rect::new(x, top + m.label.line_height, width, m.detail.line_height)).text(entry.detail, m.detail, m.muted, TextAlign::Start).max_lines(Some(1)).finish();
    }
}

fn paint_chip<O>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, chip: &FormChip<'_>, cell: Rect, state: Interaction) {
    let c = &theme.palette;
    let ring = if chip.selected || state.is_focused() { Border::new(c.accent, theme.metrics.border.selected) } else { Border::new(c.border, theme.metrics.border.thin) };
    ctx.declare(cell).radii(Radii::uniform(theme.metrics.radius.control)).fill(theme.state_tint(chip.swatch.color, state, 0.08, 0.16)).border(ring).finish();
}

fn paint_tile<O>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, m: &Metrics, entry: &FormEntry<'_>, cell: Rect, state: Interaction) {
    let (fill, border) = selection(theme, entry.selected, state);
    let c = &theme.palette;
    ctx.declare(cell).radii(Radii::uniform(theme.metrics.radius.surface)).fill(fill).border(border).finish();
    let stage = Rect::new(cell.x + m.gap, cell.y + m.gap, cell.width - m.gap * 2.0, m.stage_height(cell.width) - m.gap);
    ctx.declare(stage).radii(Radii::uniform(theme.metrics.radius.control)).fill(c.paper_tile_fill).finish();
    if let Some(swatch) = entry.swatch {
        let sheet = match swatch.aspect {
            Some(aspect) => {
                let fit = (stage.width * 0.8 / aspect.max(0.01)).min(stage.height * 0.8);
                let (w, h) = (fit * aspect.max(0.01), fit);
                Rect::new(stage.x + (stage.width - w) * 0.5, stage.y + (stage.height - h) * 0.5, w, h)
            }
            None => {
                let d = stage.height * 0.6;
                Rect::new(stage.x + (stage.width - d) * 0.5, stage.y + (stage.height - d) * 0.5, d, d)
            }
        };
        let radius = if swatch.aspect.is_some() { theme.metrics.radius.xs } else { sheet.height * 0.5 };
        ctx.declare(sheet).radii(Radii::uniform(radius)).fill(swatch.color).border(Border::new(c.border, theme.metrics.border.thin)).finish();
    }
    let ink = if entry.enabled { m.ink } else { m.muted };
    let label = Rect::new(cell.x + m.gap, stage.max_y() + m.gap, cell.width - m.gap * 2.0, m.label.line_height);
    ctx.declare(label).text(entry.label, m.label, ink, TextAlign::Center).text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
    if !entry.detail.is_empty() {
        ctx.declare(Rect::new(label.x, label.max_y(), label.width, m.detail.line_height))
            .text(entry.detail, m.detail, m.muted, TextAlign::Center).text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
    }
}

#[derive(Clone, Copy, Debug)]
pub enum FormValue<'a> {
    Text(&'a str),
    Draft(&'a str),
    Search(&'a str),
    Number(&'a NumericControl, f64),
}

#[derive(Clone, Debug, PartialEq)]
pub enum FormEvent<I> {
    Text(I, TextFieldEvent),
    Number(I, f64),
    Slide(I, PointerPhase, f32),
    Escape(Option<(I, String)>),
    Press(NodeId),
    Reorder { item: I, from: usize, to: usize },
    Contact { item: I, phase: PointerPhase, point: [f32; 2], start: [f32; 2], rect: Rect },
}

type Numbers<I> = HashMap<I, (NumericControl, f64)>;

struct FormDrag<I> { item: I, reorder: ReorderDrag<usize>, rows: Vec<Rect>, to: usize }

impl<I> FormDrag<I> {
    fn slot(&self, point: [f32; 2]) -> usize { self.rows.iter().filter(|row| row.y + row.height * 0.5 < point[1]).count() }
}

pub struct FormHost<I: Eq + Hash> {
    fields: HashMap<I, TextField>,
    numbers: Numbers<I>,
    sliders: SliderGroup<I, NumericControl>,
    scroll: DialogScroll,
    drag: Option<FormDrag<I>>,
    contact: Option<(I, Rect, [f32; 2])>,
}

impl<I: Eq + Hash> Default for FormHost<I> {
    fn default() -> Self {
        Self { fields: HashMap::new(), numbers: HashMap::new(), sliders: SliderGroup::default(), scroll: DialogScroll::default(), drag: None, contact: None }
    }
}

fn focused_in<I: Copy>(fields: &mut HashMap<I, TextField>, focused: Option<NodeId>) -> Option<(I, &mut TextField)> {
    fields.iter_mut().find(|(_, field)| field.focused_by(focused)).map(|(id, field)| (*id, field))
}

fn events<I: Copy + Eq + Hash>(numbers: &Numbers<I>, item: I, update: Update<TextFieldEvent>) -> Update<FormEvent<I>> {
    update.flat_map(|event| match (numbers.get(&item), event) {
        (Some((control, value)), TextFieldEvent::Submitted(text) | TextFieldEvent::Blurred(text)) =>
            control.resolve(*value, NumericOperation::Expression { text }).map_or_else(|_| Update::ignored(), |v| Update::intent(FormEvent::Number(item, v.value))),
        (Some(_), _) => Update::ignored(),
        (None, event) => Update::intent(FormEvent::Text(item, event)),
    }).with_ime_changed()
}

impl<I: Copy + Eq + Hash> FormHost<I> {
    pub fn sync<'a>(&mut self, page: u64, values: impl IntoIterator<Item = (I, FormValue<'a>)>, focused: Option<NodeId>, font_size: f32) {
        self.scroll.show(page);
        self.numbers.clear();
        let mut live = Vec::new();
        for (id, value) in values {
            live.push(id);
            let draft = matches!(value, FormValue::Draft(_));
            let (kind, text) = match value {
                FormValue::Text(text) | FormValue::Draft(text) => (TextFieldKind::Text, text.to_owned()),
                FormValue::Search(text) => (TextFieldKind::Search, text.to_owned()),
                FormValue::Number(control, value) => {
                    self.numbers.insert(id, (control.clone(), value));
                    (TextFieldKind::Text, control.resolve(value, NumericOperation::Format).map(|v| v.text).unwrap_or_default())
                }
            };
            let field = self.fields.entry(id).or_insert_with(|| TextField::new(kind));
            if !field.is_open() || (!draft && !field.focused_by(focused) && field.value() != text) { field.open(&text, font_size, 1.0); }
        }
        self.fields.retain(|id, _| live.contains(id));
    }

    pub fn field(&self, id: I) -> Option<&TextField> { self.fields.get(&id) }
    pub fn slider_value(&self, id: I, value: f32) -> f32 { self.sliders.optimistic_value(&id).unwrap_or(value) }

    pub fn acknowledge(&mut self, acked_action_seq: u64) -> bool { self.sliders.reconcile(acked_action_seq) }

    pub fn slide(&mut self, pressed: Option<(FormPart<I>, Rect, &NumericControl, f32)>, event: &PointerEvent, release_seq: impl FnOnce() -> u64)
        -> Option<Update<FormEvent<I>>> {
        let hit = pressed.filter(|(part, ..)| part.target == FormTarget::Slider)
            .map(|(part, track, meta, value)| (part.item, track, meta.clone(), value));
        let hit = hit.as_ref().map(|(id, track, meta, value)| SliderHit { id, track: *track, vertical: false, value: *value, meta });
        self.sliders.handle_pointer(event, hit, release_seq,
            |numeric, current, fraction| numeric.resolve_position(f64::from(current), fraction) as f32,
            |id, phase, value| FormEvent::Slide(*id, phase, value))
    }
    pub fn scroll(&self) -> &DialogScroll { &self.scroll }
    pub fn focused_field(&mut self, focused: Option<NodeId>) -> Option<&mut TextField> { focused_in(&mut self.fields, focused).map(|(_, field)| field) }
    pub fn focused(&self, focused: Option<NodeId>) -> Option<&TextField> { self.fields.values().find(|field| field.focused_by(focused)) }

    pub fn step(&self, part: FormPart<I>) -> Option<FormEvent<I>> {
        let FormTarget::Step(steps) = part.target else { return None };
        let (control, value) = self.numbers.get(&part.item)?;
        control.resolve(*value, NumericOperation::Step { steps: f64::from(steps) }).ok().map(|v| FormEvent::Number(part.item, v.value))
    }

    pub fn blur(&mut self, lost: NodeId) -> Update<FormEvent<I>> {
        match focused_in(&mut self.fields, Some(lost)) {
            Some((item, field)) => events(&self.numbers, item, field.blur(lost)),
            None => Update::ignored(),
        }
    }

    pub fn pointer(&mut self, pressed: Option<(FormPart<I>, Rect)>, event: &PointerEvent) -> Update<FormEvent<I>> {
        let contact = |(item, rect, start)| FormEvent::Contact { item, phase: event.phase, point: event.pos, start, rect };
        if let Some((part, rect)) = pressed.filter(|(part, _)| event.phase == PointerPhase::Down && part.target == FormTarget::Surface) {
            self.contact = Some((part.item, rect, event.pos));
            return Update::intent(contact((part.item, rect, event.pos))).with_capture();
        }
        if let Some(held) = self.contact {
            return match event.phase {
                PointerPhase::Move => Update::intent(contact(held)),
                PointerPhase::Up | PointerPhase::Cancel => {
                    self.contact = None;
                    Update::intent(contact(held)).with_release()
                }
                PointerPhase::Down | PointerPhase::Leave => Update::consumed(),
            };
        }
        let field = pressed.filter(|(part, _)| event.phase == PointerPhase::Down && part.target == FormTarget::Field).map(|(part, _)| part.item);
        let selection = match field {
            Some(item) => self.fields.get_mut(&item).map(|field| (item, field.pointer(event, true))),
            None => self.fields.iter_mut().find(|(_, field)| field.is_selecting()).map(|(item, field)| (*item, field.pointer(event, false))),
        };
        selection.map_or_else(Update::ignored, |(item, update)| events(&self.numbers, item, update))
    }

    pub fn key(&mut self, focused: Option<NodeId>, key: &KeyPress) -> Update<FormEvent<I>> {
        let escape = dialog_key(key) == DialogKey::Escape;
        if let Some((item, field)) = focused_in(&mut self.fields, focused) {
            if escape && !field.is_composing() { return Update::intent(FormEvent::Escape(Some((item, field.value())))); }
            let update = field.key(key);
            if update.consumed || update.has_intents() { return events(&self.numbers, item, update); }
        }
        match dialog_key(key) {
            DialogKey::Escape => Update::intent(FormEvent::Escape(None)),
            DialogKey::Traverse => Update::ignored(),
            DialogKey::Swallow => Update::consumed(),
            DialogKey::Activate => focused.map_or_else(Update::consumed, |node| Update::intent(FormEvent::Press(node))),
        }
    }

    pub fn ime(&mut self, focused: Option<NodeId>, ime: &ImeEvent) -> Option<Update<FormEvent<I>>> {
        focused_in(&mut self.fields, focused).map(|(item, field)| events(&self.numbers, item, field.ime(ime)))
    }

    pub fn set_text(&mut self, node: NodeId, text: &str) -> Option<Update<FormEvent<I>>> {
        focused_in(&mut self.fields, Some(node)).map(|(item, field)| events(&self.numbers, item, field.set_text(text)))
    }

    pub fn lift(&mut self, item: I, from: usize, rows: Vec<Rect>, event: &PointerEvent) -> Option<Update<FormEvent<I>>> {
        let grab = *rows.get(from)?;
        self.drag = Some(FormDrag { item, reorder: ReorderDrag::pickup(from, event, grab), rows, to: from });
        Some(Update::consumed().with_capture().with_rebuild())
    }

    pub fn drag(&mut self, event: &PointerEvent) -> Option<Update<FormEvent<I>>> {
        let drag = self.drag.as_mut()?;
        let tracked = drag.reorder.track(event, || 0);
        let step = tracked.intents_iter().next().copied();
        let mut update = tracked.flat_map(|_| Update::consumed());
        match step {
            Some(ReorderStep::Moved(point)) => drag.to = drag.slot(point),
            Some(ReorderStep::Dropped(point)) => {
                let (item, from, to) = (drag.item, *drag.reorder.source(), drag.slot(point));
                self.drag = None;
                if to != from && to != from + 1 { update.push_intent(FormEvent::Reorder { item, from, to }); }
            }
            Some(ReorderStep::Cancelled) => self.drag = None,
            None => {}
        }
        Some(update.with_consumed(true))
    }

    pub fn ordered(&self, item: I) -> Option<OrderedDrag> {
        self.drag.as_ref().filter(|drag| drag.item == item)
            .map(|drag| OrderedDrag { from: *drag.reorder.source(), to: drag.to, offset: drag.reorder.drag.delta() })
    }

    pub fn wheel(&mut self, delta: f32) -> Update<FormEvent<I>> {
        let update = Update::consumed();
        if self.scroll.scroll_by(delta) { update.with_rebuild() } else { update }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::{Effect, KeyModifiers};

    #[test]
    fn form_text_and_number_fields_copy_cut_and_paste_through_clipboard_effects() {
        let control = NumericControl::number(1., 4000., 1., 0);
        let mut host = FormHost::<u8>::default();
        host.sync(1, [(0, FormValue::Text("Harbor")), (1, FormValue::Number(&control, 640.))], None, 13.);
        let (name, width) = (NodeId(20), NodeId(21));
        host.field(0).unwrap().set_node(name);
        host.field(1).unwrap().set_node(width);
        let shortcut = |keysym| KeyPress { keysym, utf8: String::new(), modifiers: KeyModifiers { ctrl: true, ..Default::default() } };

        let _ = host.key(Some(name), &shortcut(0x61));
        let cut = host.key(Some(name), &shortcut(0x78));
        assert!(cut.effects_iter().eq([&Effect::WriteClipboardText("Harbor".into())]));
        assert!(cut.intents_iter().eq([&FormEvent::Text(0, TextFieldEvent::Edited(String::new()))]));

        let shown = host.field(1).unwrap().value();
        let _ = host.key(Some(width), &shortcut(0x61));
        assert!(host.key(Some(width), &shortcut(0x63)).effects_iter().eq([&Effect::WriteClipboardText(shown)]));
        assert!(host.key(Some(width), &shortcut(0x76)).effects_iter().eq([&Effect::ReadClipboardText(width)]));
        let _ = host.ime(Some(width), &ImeEvent { commit: Some("800".into()), ..ImeEvent::default() });
        assert!(host.blur(width).intents_iter().eq([&FormEvent::Number(1, 800.)]));
    }

    #[test]
    fn a_released_slider_keeps_its_value_until_the_owner_acknowledges_the_edit() {
        let control = NumericControl::percent();
        let mut host = FormHost::<u8>::default();
        let track = Rect::new(0.0, 0.0, 100.0, 20.0);
        let part = FormPart { item: 7, target: FormTarget::Slider };
        let event = |phase, x| PointerEvent::mouse(ctk::MouseButton::Primary, phase, [x, 10.0], [200.0, 200.0], 1);
        let _ = host.slide(Some((part, track, &control, 0.1)), &event(PointerPhase::Down, 10.0), || 40);
        let _ = host.slide(None, &event(PointerPhase::Move, 75.0), || 40);
        let released = host.slide(None, &event(PointerPhase::Up, 75.0), || 41).expect("the drag ends");
        let dragged = match released.intents_iter().next() { Some(FormEvent::Slide(7, PointerPhase::Up, value)) => *value, other => panic!("{other:?}") };
        assert!((dragged - 0.75).abs() < 0.01);

        assert!(!host.acknowledge(40), "a snapshot from before the release does not move the slider back");
        assert_eq!(host.slider_value(7, 0.1), dragged);
        assert!(host.acknowledge(41));
        assert_eq!(host.slider_value(7, 0.5), 0.5, "once acknowledged the published value wins");
    }
}
