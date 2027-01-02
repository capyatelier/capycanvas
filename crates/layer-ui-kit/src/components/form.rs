use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::Arc;

use accesskit::{Node, NodeId, Role};
use ctk::a11y::{labeled_node, set_click_enabled, toggled};
use ctk::paint::{MountedControl, MountedFocus, MountedHitShape};
use ctk::text_edit::{ImeEvent, KEYSYM_DOWN, KEYSYM_UP, KeyModifiers, KeyPress};
use ctk::{Border, BoxShadow, Button, Checkbox, DialogKey, Grid, Interaction, Pickup, ScrollAreaKey, ScrollView, ListMotion, ListRows, LocalHit, MenuButton, MenuButtonCatalog, MouseButton, PaintCtx,
    PointerEvent, PointerPhase, PointerSource, PressId, PressMap, ReorderDrag, ReorderStep, SegmentedControl, SegmentedItem, SegmentedOptions, SliderGroup, SliderHit, TextField, TextFieldEvent, TextFieldKind,
    TextFieldView, ToggleSwitch, TypeStyle, Update, dialog_key, hash_key};
use ctk_scene::{Color, CursorIcon, FillStyle, GradientStops, Radii, Rect, TextAlign, TextMeasureRequest, TextStyle, TextTruncate, TextWrap, TransformId};

use layer_ui::{BoxedListMetrics, NumericControl, NumericOperation};

use super::card_grid::{CardDragHost, FormCardGrid, card_grid_height, paint_card_grid};
use super::controls::{BRUSH_SETTING_DOT_SIZE, ToolNumberStyle, scroll_top_fade_opacity, with_scroll_top_fade};
use super::field::{FieldFrame, FieldMount};
use super::number_row::{MountedNumericControl, NUMBER_ROW_HEIGHT, NumberRow, NumberRowLayout, NumberRowMode, PenDynamicsButton, resolve_slider_fill_and_text, zero_fill};
use super::quick_menu_picture::{paint_quick_menu_row, quick_menu_row_height, quick_menu_rows_height};

pub use super::card_grid::{CardGridKind, CardPicture, FormCard};
pub use super::panel_drawings::QuickMenuVisuals;

use crate::theme::{CapyCheckbox, CapySlider};
use crate::components::curve::CurveEditor;
use crate::components::panel_layout::ColorPanelStage;
use crate::{CapyButton, CapyMenuButton, CapySegmented, CapyTextInput, CapyTheme, CapyToggle, FormMetrics};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FormTarget { Activate, Option(usize), Card(u64), CardGrip(u64), Step(i8), Field, Toggle(usize), MenuAnchor(usize), Action(usize), Grip(usize), Surface, Slider, Reset, Row, Reason, Label, Eye, Pen, Readout, Value }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FormPart<I> { pub item: I, pub target: FormTarget }

pub struct FormOption<'a> { pub label: &'a str, pub face: OptionFace, pub selected: bool, pub enabled: bool }

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OptionFace { Label, Icon(&'static str), IconLabel(&'static str), Picture(FormPicture) }

impl OptionFace {
    fn icon(self) -> Option<&'static str> { match self { Self::Label | Self::Picture(_) => None, Self::Icon(icon) | Self::IconLabel(icon) => Some(icon) } }
    fn labeled(self) -> bool { !matches!(self, Self::Icon(_)) }
}

fn swatch_reveal_key(id: &impl Hash) -> u64 { hash_key(("swatch-editor", id)) }

fn option_width(option: &FormOption<'_>, labeled: f32, icon: f32, theme: &CapyTheme) -> f32 {
    match option.face { OptionFace::Label => labeled, OptionFace::Icon(_) => icon, OptionFace::IconLabel(_) => labeled + theme.metrics.icon.md + 4.0,
        OptionFace::Picture(_) => labeled + FormPicture::SIZE[0] + FormPicture::GAP }
}

pub struct FormAction<'a> { pub label: &'a str, pub icon: &'static str, pub text: bool, pub flat: bool, pub enabled: bool }

pub enum FormControl<'a, I> {
    Switch(bool),
    Options(Vec<FormOption<'a>>),
    Menu(&'a str),
    PictureMenu(&'a str, FormPicture),
    FlatMenu(&'a str),
    Action(&'a str),
    FlatAction(&'a str),
    Opener { steer: ctk_scene::SteerKey, open: bool },
    Accent(&'a str),
    Icon { icon: &'static str, label: &'a str },
    Button { label: &'a str, icon: Option<&'static str>, destructive: bool, tip: &'a str },
    Actions(Vec<FormAction<'a>>),
    Eyedropper(&'a str),
    Field { field: Option<&'a TextField>, placeholder: &'a str, unit: &'a str, steps: bool },
    Fields(Vec<FormField<'a, I>>, Option<FormIcon<'a>>),
    Value(&'a str),
    WrappedValue(&'a str),
    Copyable(&'a str, FormIcon<'a>),
    Link(&'a str),
    Grid { columns: usize, options: Vec<FormOption<'a>> },
    Slider { numeric: &'a NumericControl, value: f32 },
    Number { numeric: &'a NumericControl, value: f32, field: Option<&'a TextField> },
    Color(FormSwatch),
    Next,
    Expander(bool),
    ExpanderDetail { value: &'a str, open: bool, warning: bool },
    Detail { value: &'a str, next: bool },
    MenuBelow(&'a str),
    Check(bool),
    Affixed { field: Option<&'a TextField>, prefix: &'a str, unit: &'a str, chars: usize, menu: bool },
    Toggle { icon: &'static str, on: bool },
    Status { text: &'a str, problem: bool },
    Badge(&'a str),
    Tile(FormEntry<'a>),
    Pair { swatches: [FormSwatch; 2], captions: [&'a str; 2] },
    Patch(FormSwatch),
    Summary(FormEntry<'a>),
    Card(FormEntry<'a>),
}

pub struct FormSetting<'a, I> {
    pub row: FormRow<'a, I>,
    pub eye: Option<FormNumberEye<'a>>,
    pub reset: Option<&'a str>,
    pub toggles: Vec<FormToggle<'a>>,
}

#[derive(Clone, Copy)]
pub struct SectionCollapse<'a> {
    pub open: bool,
    pub summary: &'a [std::sync::Arc<str>],
}

pub struct FormNumberEye<'a> {
    pub shown: bool,
    pub enabled: bool,
    pub label: &'a str,
}

pub struct FormNumberRow<'a, I> {
    pub id: I,
    pub label: &'a str,
    pub description: &'a str,
    pub numeric: &'a NumericControl,
    pub value: f32,
    pub eye: Option<FormNumberEye<'a>>,
    pub indent: bool,
    pub dynamics: Option<&'a layer_ui::ToolSettingDetails>,
    pub pen_expanded: bool,
    pub pen_steer: Option<ctk_scene::SteerKey>,
    pub reset: Option<&'a str>,
    pub trailing: Option<FormToggle<'a>>,
    pub editor: Option<(&'a TextField, bool)>,
    pub enabled: bool,
    pub pen_sets: bool,
}

pub struct FormField<'a, I> { pub item: I, pub field: Option<&'a TextField>, pub name: &'a str, pub invalid: bool, pub readout: Option<FormReadout<'a>> }

#[derive(Clone, Copy)]
pub struct FormReadout<'a> { pub text: &'a str, pub large: bool }

pub struct FormIcon<'a> { pub icon: &'static str, pub label: &'a str }

pub struct FormRow<'a, I> {
    pub id: I,
    pub label: &'a str,
    pub description: &'a str,
    pub control: FormControl<'a, I>,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Caption { #[default] Hidden, Before, Indented, Above }

impl Caption {
    fn indent(self, m: &Metrics) -> f32 { if self == Self::Indented { m.f.caption_indent } else { 0.0 } }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CellSpacing { #[default] Tight, Group }

pub struct FormCell<'a, I> { pub row: FormRow<'a, I>, pub caption: Caption, pub grow: f32, pub attached: bool }

impl<'a, I> From<FormRow<'a, I>> for FormCell<'a, I> {
    fn from(row: FormRow<'a, I>) -> Self {
        let grow = if matches!(row.control, FormControl::Menu(_)) { 1.0 } else { 0.0 };
        Self { row, caption: Caption::Hidden, grow, attached: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewSize { pub bounds: [f32; 2], pub fit: [f32; 2] }

impl<I> FormRow<'_, I> {
    fn steer(&self) -> Option<ctk_scene::SteerTarget> {
        if let FormControl::Opener { steer, .. } = self.control { Some(ctk_scene::SteerTarget::keep(steer)) } else { None }
    }

    fn subtitle(&self) -> &str {
        match self.control { FormControl::MenuBelow(value) if self.description.is_empty() => value, _ => self.description }
    }

    fn has_focused_field(&self, focused: Option<NodeId>) -> bool {
        match &self.control {
            FormControl::Field { field, .. }
            | FormControl::Number { field, .. }
            | FormControl::Affixed { field, .. } => field.is_some_and(|f| f.focused_by(focused)),
            FormControl::Fields(fields, _) => fields.iter().any(|f| f.field.is_some_and(|f| f.focused_by(focused))),
            FormControl::Switch(_) | FormControl::Options(_) | FormControl::Menu(_) | FormControl::PictureMenu(_, _)
            | FormControl::FlatMenu(_) | FormControl::Action(_) | FormControl::FlatAction(_) | FormControl::Accent(_)
            | FormControl::Icon { .. } | FormControl::Button { .. } | FormControl::Actions(_)
            | FormControl::Eyedropper(_) | FormControl::Value(_) | FormControl::WrappedValue(_)
            | FormControl::Copyable(_, _) | FormControl::Link(_) | FormControl::Grid { .. } | FormControl::Slider { .. }
            | FormControl::Color(_) | FormControl::Next | FormControl::Expander(_) | FormControl::ExpanderDetail { .. }
            | FormControl::Detail { .. } | FormControl::MenuBelow(_) | FormControl::Check(_)
            | FormControl::Toggle { .. } | FormControl::Status { .. } | FormControl::Badge(_) | FormControl::Tile(_)
            | FormControl::Pair { .. } | FormControl::Patch(_) | FormControl::Summary(_) | FormControl::Card(_) | FormControl::Opener { .. } => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FormSwatch { pub color: Color, pub aspect: Option<f32>, pub glass: Option<[f32; 2]> }

impl FormSwatch {
    pub fn preview(color: layer_core::color::RgbColor, display: super::charts::ColorDisplay, aspect: Option<f32>) -> Self {
        Self { color: crate::theme::swatch_color(Some(color), display, 1.0), aspect, glass: None }
    }

    pub fn rgb(color: layer_core::color::RgbColor, aspect: Option<f32>) -> Self {
        let [r, g, b, _] = color.rgba.map(f64::from);
        let [r, g, b] = color.space.convert(layer_core::color::RgbSpace::Srgb, [r, g, b]).map(|v| v as f32);
        Self { color: Color::rgba(r, g, b, color.rgba[3]), aspect, glass: None }
    }

    pub fn hex(hex: layer_color::HexColor) -> Self { Self { color: crate::color_from_hex(hex, 1.0), aspect: None, glass: None } }

    pub fn glass(alphas: [f32; 2]) -> Self { Self { color: Color::TRANSPARENT, aspect: None, glass: Some(alphas) } }
}

pub struct FormChip<'a> { pub swatch: FormSwatch, pub label: &'a str, pub selected: bool, pub icon: Option<&'a str>, pub ink: Option<Color> }

pub struct FormSwatchEditor<'a, I> { pub field: FormField<'a, I>, pub placeholder: &'a str }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SwatchLayout { #[default] Grid, Inline, Below }

pub struct ColorStage<'a> {
    pub colors: &'a layer_ui::ColorState,
    pub headroom: f32,
    pub hdr_range: Option<[f32; 2]>,
    pub label: &'a str,
}

#[derive(Clone, Copy)]
pub struct FormEntry<'a> {
    pub label: &'a str,
    pub detail: &'a str,
    pub icon: Option<&'a str>,
    pub swatch: Option<FormSwatch>,
    pub image: Option<u64>,
    pub image_key: Option<u64>,
    pub mask: bool,
    pub selected: bool,
    pub enabled: bool,
    pub marked: bool,
    pub warning: bool,
    pub action: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FormPicture { pub key: u64, pub texture: Option<u64>, pub uv: Option<[f32; 4]> }

impl FormPicture {
    pub const SIZE: [f32; 2] = [40.0, 20.0];
    const GAP: f32 = 8.0;
}

pub struct FormToggle<'a> { pub icon: &'static str, pub label: &'a str, pub on: Option<bool>, pub enabled: bool, pub ink: ToggleInk }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToggleInk { Plain, Menu(bool), Eye, Link, Input }

pub struct FormEditor<'a, I> { pub id: I, pub field: Option<&'a TextField>, pub invalid: bool }

pub struct FormOrdered<'a, I> { pub entry: FormEntry<'a>, pub action: Option<(&'a str, bool)>, pub toggle: Option<FormToggle<'a>>, pub grip: bool, pub editor: Option<FormEditor<'a, I>> }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrderedDrag { pub from: usize, pub to: usize, pub offset: [f32; 2] }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderedListStep {
    Moved,
    Dropped { from: usize, to: usize },
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrderedListGeometry {
    pub origin_y: f32,
    pub first: usize,
    pub pitch: f32,
    pub count: usize,
    pub midpoint_after: bool,
    pub gap: Option<(usize, f32)>,
}

pub struct OrderedListDrag {
    reorder: ReorderDrag<usize>,
    geometry: OrderedListGeometry,
    to: usize,
}

impl OrderedListDrag {
    pub fn pickup(from: usize, event: &PointerEvent, grab: Rect, mut geometry: OrderedListGeometry) -> Self {
        geometry.pitch = geometry.pitch.max(1.0);
        Self { reorder: ReorderDrag::pickup(from, event, grab), geometry, to: from }
    }

    pub fn state(&self) -> OrderedDrag {
        OrderedDrag { from: *self.reorder.source(), to: self.to, offset: self.reorder.drag.delta() }
    }

    fn slot(&self, y: f32) -> usize {
        let g = self.geometry;
        let y = match g.gap {
            Some((cut, advance)) if cut >= g.first => {
                let gap_top = g.origin_y + (cut - g.first) as f32 * g.pitch;
                if y <= gap_top {
                    y
                } else if y < gap_top + advance {
                    gap_top
                } else {
                    y - advance
                }
            }
            _ => y,
        };
        let pos = (y - g.origin_y) / g.pitch;
        let slot = if g.midpoint_after {
            (pos + 0.5).floor() + g.first as f32
        } else {
            (pos - 0.5).ceil() + g.first as f32
        };
        slot.clamp(0.0, g.count as f32) as usize
    }

    pub fn press_id(&self) -> ctk::PressId { self.reorder.press_id() }
    pub fn contact(&self) -> PointerSource { self.reorder.contact() }
    pub fn is_owned_by(&self, event: &PointerEvent) -> bool { event.belongs_to(self.press_id()) }

    pub fn track<J>(&mut self, event: &PointerEvent, scroll: &mut ScrollView) -> (Update<J>, Option<OrderedListStep>) {
        if !self.is_owned_by(event) {
            return (Update::ignored(), None);
        }
        let tracked = self.reorder.track(event, || 0);
        let step = tracked.intents_iter().next().copied();
        let mut update: Update<J> = tracked.flat_map(|_| Update::consumed());
        let outcome = match step {
            Some(ReorderStep::Moved(point)) => {
                let edge = self.reorder.edge_scroll(scroll.viewport(), event.now_ns);
                update.merge(scroll.scroll_by(edge));
                self.to = self.slot(point[1] + scroll.presented_offset_y());
                Some(OrderedListStep::Moved)
            }
            Some(ReorderStep::Dropped(point)) => {
                Some(OrderedListStep::Dropped { from: *self.reorder.source(), to: self.slot(point[1] + scroll.presented_offset_y()) })
            }
            Some(ReorderStep::Cancelled) => Some(OrderedListStep::Cancelled),
            None => None,
        };
        (update.with_consumed(true), outcome)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileSize { Preview, Large, Medium, Small, Icon }

impl TileSize {
    fn min_width(self) -> f32 {
        match self { Self::Preview => f32::MAX, Self::Large => 132.0, Self::Medium => 104.0, Self::Small => 88.0, Self::Icon => 0.0 }
    }
}

#[derive(Clone, Copy)]
pub struct BrushTypeFooter<'a, I> {
    pub item: I,
    pub label: &'a str,
    pub value: &'a str,
    pub description: &'a str,
    pub reset: Option<&'a str>,
}

impl<I> BrushTypeFooter<'_, I> {
    fn button(theme: &CapyTheme) -> f32 { theme.metrics.drawer.tile_scale.map_or(32.0, |_| theme.metrics.drawer.header_button_visual.min(36.0)) }

    fn value_size(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, width: f32, indented: bool) -> ctk::Size {
        let (m, style) = (&theme.metrics, theme.metrics.typography.body);
        let used = Self::button(theme) + m.spacing.xs + if indented { m.form.panel_nav_pad[0] } else { 0.0 }
            + if self.reset.is_some() { m.form.change_button + m.spacing.xs } else { 0.0 };
        let width = (width - used).max(0.0);
        ctk::Size::new(width, ctx.measure_text(self.value, style, Some(width)).height.clamp(style.line_height, style.line_height * 2.0))
    }

    pub fn height(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, width: f32, indented: bool) -> f32 {
        let m = &theme.metrics;
        let min_h = if m.drawer.tile_scale.is_some() { 44.0 } else { 32.0 };
        (m.typography.caption.line_height + self.value_size(ctx, theme, width, indented).height + 8.0).max(min_h)
    }
}

pub fn paint_brush_type_footer<O: Copy + Eq + Hash, I: Copy + Eq + Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    theme: &CapyTheme,
    rect: Rect,
    footer: &BrushTypeFooter<'_, I>,
    binding: &mut FormBinding<'_, O, I>,
    indented: bool,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let label_style = TypeStyle { size: m.form.quiet_label_size, ..m.typography.caption };
    let value_style = m.typography.body;
    let btn_size = BrushTypeFooter::<I>::button(theme).min(rect.height);
    let hit_size = if m.drawer.tile_scale.is_some() { btn_size.max(44.0).min(rect.height) } else { btn_size };
    let btn_rect = Rect::new(rect.max_x() - btn_size, rect.y + ((rect.height - btn_size) * 0.5).round(), btn_size, btn_size);
    let btn_hit = Rect::new(
        (btn_rect.x + (btn_size - hit_size) * 0.5).clamp(rect.x, (rect.max_x() - hit_size).max(rect.x)),
        rect.y + ((rect.height - hit_size) * 0.5).round(),
        hit_size.min(rect.width),
        hit_size.min(rect.height),
    );
    let label_area = Rect::new(rect.x, rect.y, (btn_hit.x - rect.x).max(0.0), rect.height);
    if !label_area.is_empty() {
        let hit = (binding.bind)(FormPart { item: footer.item, target: FormTarget::Row }, "").0;
        ctx.hit(label_area, hit);
    }
    let pad_left = if indented { m.form.panel_nav_pad[0] } else { 0.0 };
    let text_x = rect.x + pad_left;
    let value = footer.value_size(ctx, theme, rect.width, indented);
    let text_w = value.width;
    let text_h = label_style.line_height + value.height;
    let text_top = rect.y + ((rect.height - text_h) * 0.5).round();
    let caption_r = Rect::new(text_x, text_top, (btn_rect.x - m.spacing.xs - text_x).max(0.0), label_style.line_height);
    ctx.declare(caption_r)
        .text(footer.label, label_style, c.secondary_text, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis)
        .max_lines(Some(1))
        .finish();
    let value_r = Rect::new(text_x, caption_r.max_y(), text_w, value.height);
    ctx.declare(value_r)
        .text(footer.value, value_style, c.text, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis)
        .max_lines(Some(2))
        .finish();
    if let Some(reset_tip) = footer.reset {
        let side = m.form.change_button;
        let value_w = ctx.measure_text(footer.value, value_style, None).width.ceil().min(text_w);
        let dx = (text_x + value_w + m.spacing.xs).min((btn_rect.x - side).max(text_x));
        let target = Rect::new(dx, value_r.y + ((value_r.height - side) * 0.5).round(), side, side);
        let state = bind_tipped_control(ctx, binding, FormPart { item: footer.item, target: FormTarget::Reset }, target, true, MountedFocus::Button, reset_tip,
            |r| labeled_node(Role::Button, "", reset_tip, Some(r)));
        super::controls::paint_reset_dot(ctx, theme, target, state);
    }
    let btn_state = bind_tipped_control(ctx, binding, FormPart { item: footer.item, target: FormTarget::Activate }, btn_hit, true, MountedFocus::Button, "", |r| {
        let mut node = labeled_node(Role::ComboBox, "", footer.label, Some(r));
        node.set_value(footer.value);
        node.set_has_popup(accesskit::HasPopup::Menu);
        node
    });
    Button::new(CapyButton::Standard, btn_rect).state(btn_state).paint(ctx, theme);
    let icon_size = m.icon.sm.max(15.0).min(btn_rect.width);
    let icon_alpha = if btn_state.is_hovered() || btn_state.is_pressed() || btn_state.is_focus_visible() { 0.85 } else { 0.50 };
    let icon_rect = Rect::new(btn_rect.x + ((btn_rect.width - icon_size) * 0.5).round(), btn_rect.y + ((btn_rect.height - icon_size) * 0.5).round(), icon_size, icon_size);
    ctx.declare(icon_rect)
        .icon_id(ctk_scene::IconId::intern("layer-document-edit-symbolic"), c.text.with_alpha(c.text.0[3] * icon_alpha), Some(icon_size))
        .finish();
}

pub enum FormBlock<'a, I> {
    Heading(&'a str),
    GroupHeader { warning: bool, heading: &'a str, hint: &'a str },
    SectionHeading { id: I, icon: Option<&'static str>, text: &'a str, tooltip: &'a str, reset: Option<&'a str>, collapse: Option<SectionCollapse<'a>> },
    Title(&'a str),
    Lead(&'a str),
    Note(&'a str),
    Caption { id: I, text: &'a str, reset: &'a str },
    Error(&'a str),
    Row(FormRow<'a, I>),
    Flat(FormRow<'a, I>),
    TypeFooter(BrushTypeFooter<'a, I>),
    Break,
    Setting(FormSetting<'a, I>),
    Number(FormNumberRow<'a, I>),
    More { id: I, label: &'a str, set: &'a str, open: bool, tooltip: &'a str },
    List { id: I, entries: Vec<FormEntry<'a>> },
    Checks { id: I, entries: Vec<FormEntry<'a>> },
    Choices { id: I, entries: Vec<FormEntry<'a>> },
    Links { id: I, entries: Vec<FormEntry<'a>> },
    Destinations { id: I, entries: Vec<FormEntry<'a>> },
    QuickMenus { id: I, list: FormQuickMenus<'a> },
    Cards { id: I, grid: Box<FormCardGrid<'a, I>> },
    Picks { id: I, entries: Vec<FormEntry<'a>> },
    Ordered { id: I, rows: Vec<FormOrdered<'a, I>>, drag: Option<OrderedDrag> },
    Chips { id: I, entries: Vec<FormEntry<'a>> },
    Strip { id: I, entries: Vec<FormEntry<'a>> },
    Tiles { id: I, entries: Vec<FormEntry<'a>>, size: TileSize },
    Library(FormLibrary<'a, I>),
    Well { id: I, entries: Vec<FormEntry<'a>>, orders: Vec<Option<usize>>, multi_select: bool, closed: Option<[usize; 2]>, wide: bool, more: &'a str },
    Comparison { labels: [&'a str; 2], textures: Option<[u64; 2]>, aspect: f32 },
    Swatches { id: I, chips: Vec<FormChip<'a>>, add: Option<(&'a str, bool)>, layout: SwatchLayout, editor: Option<FormSwatchEditor<'a, I>> },
    Picker { id: I, stage: ColorStage<'a> },
    Curve { id: I, curve: CurveEditor<'a>, square: bool, readouts: Option<[FormField<'a, I>; 2]>, reset: &'a str },
    Image { texture: Option<u64>, aspect: f32 },
    Inline { cells: Vec<FormCell<'a, I>>, spacing: CellSpacing },
    Panes { lead: Form<'a, I>, main: Form<'a, I>, minimum: [f32; 2] },
    Faded(Form<'a, I>),
    Preview { id: I, entry: FormEntry<'a>, note: &'a str, sizes: [PreviewSize; 2] },
    Document { id: I, text: Option<&'a DocumentText> },
}

pub struct FormQuickMenus<'a> {
    pub menus: &'a [layer_ui::QuickMenuListRow],
    pub opens_with: &'a str,
    pub not_set: &'a str,
    pub visuals: QuickMenuVisuals<'a>,
}

pub struct FormLibrary<'a, I> {
    pub id: I,
    pub name: &'a str,
    pub note: &'a str,
    pub toggle: &'a str,
    pub open: bool,
    pub wide: bool,
    pub import: (I, &'a str),
}

impl<I> Form<'_, I> {
    fn has_focused_field(&self, focused: Option<NodeId>) -> bool {
        focused.is_some() && self.blocks.iter().any(|block| block.has_focused_field(focused))
    }
}

impl<I> FormBlock<'_, I> {
    fn has_focused_field(&self, focused: Option<NodeId>) -> bool {
        match self {
            Self::Row(row) | Self::Flat(row) | Self::Setting(FormSetting { row, .. }) => row.has_focused_field(focused),
            Self::Number(num) => num.editor.is_some_and(|(f, _)| f.focused_by(focused)),
            Self::Ordered { rows, .. } => rows.iter().any(|r| r.editor.as_ref().and_then(|e| e.field).is_some_and(|f| f.focused_by(focused))),
            Self::Swatches { editor, .. } => editor.as_ref().and_then(|e| e.field.field).is_some_and(|f| f.focused_by(focused)),
            Self::Curve { readouts, .. } => readouts.as_ref().is_some_and(|fs| fs.iter().any(|ff| ff.field.is_some_and(|f| f.focused_by(focused)))),
            Self::Inline { cells, .. } => cells.iter().any(|c| c.row.has_focused_field(focused)),
            Self::Panes { lead, main, .. } => lead.has_focused_field(focused) || main.has_focused_field(focused),
            Self::Faded(form) => form.has_focused_field(focused),
            Self::Heading(_) | Self::GroupHeader { .. } | Self::SectionHeading { .. } | Self::Title(_) | Self::Lead(_)
            | Self::Note(_) | Self::Caption { .. } | Self::Error(_) | Self::TypeFooter(_) | Self::Break
            | Self::More { .. } | Self::List { .. } | Self::Checks { .. } | Self::Choices { .. } | Self::Links { .. }
            | Self::Destinations { .. } | Self::QuickMenus { .. } | Self::Cards { .. } | Self::Picks { .. } | Self::Chips { .. } | Self::Strip { .. }
            | Self::Tiles { .. } | Self::Library(_) | Self::Well { .. } | Self::Comparison { .. } | Self::Picker { .. }
            | Self::Image { .. } | Self::Preview { .. } | Self::Document { .. } => false,
        }
    }
}

impl<I: Hash> FormBlock<'_, I> {
    fn key(&self, index: usize) -> u64 {
        let kind = std::mem::discriminant(self);
        match self {
            Self::Heading(text) | Self::Title(text) | Self::Lead(text) | Self::Note(text) | Self::Error(text) => hash_key((kind, text)),
            Self::GroupHeader { heading, hint, .. } => hash_key((kind, heading, hint)),
            Self::SectionHeading { id, text, .. } => hash_key((kind, id, text)),
            Self::Row(row) | Self::Flat(row) | Self::Setting(FormSetting { row, .. }) => hash_key((kind, &row.id)),
            Self::TypeFooter(footer) => hash_key((kind, &footer.item)),
            Self::Number(row) => hash_key((kind, &row.id)),
            Self::Library(library) => hash_key((kind, &library.id)),
            Self::More { id, .. }
            | Self::List { id, .. } | Self::Checks { id, .. } | Self::Choices { id, .. } | Self::Links { id, .. } | Self::Destinations { id, .. } | Self::QuickMenus { id, .. } | Self::Cards { id, .. } | Self::Picks { id, .. } | Self::Caption { id, .. } | Self::Ordered { id, .. } | Self::Chips { id, .. } | Self::Strip { id, .. } | Self::Tiles { id, .. } | Self::Well { id, .. }
            | Self::Swatches { id, .. } | Self::Picker { id, .. } | Self::Curve { id, .. } | Self::Preview { id, .. } | Self::Document { id, .. } => hash_key((kind, id)),
            Self::Inline { cells, .. } => hash_key((kind, cells.first().map(|cell| &cell.row.id))),
            Self::Comparison { .. } | Self::Image { .. } | Self::Panes { .. } | Self::Faded(_) | Self::Break => hash_key((kind, index)),
        }
    }
}

pub struct Form<'a, I> { pub blocks: Vec<FormBlock<'a, I>> }

impl<'a, I> Form<'a, I> {
    pub fn lead_note(&mut self) -> &'a str {
        match self.blocks.first() {
            Some(&FormBlock::Note(text)) => { self.blocks.remove(0); text }
            _ => "",
        }
    }
}

pub struct FormRows<'b, O> {
    pub list: u64,
    pub motion: ListMotion,
    pub transform: &'b RowTransform<'b, O>,
}

impl<O> Clone for FormRows<'_, O> {
    fn clone(&self) -> Self { *self }
}

impl<O> Copy for FormRows<'_, O> {}

pub type RowTransform<'b, O> = dyn Fn(&mut PaintCtx<'_, LocalHit, O>, u64, f32) -> TransformId + 'b;

pub struct FormBinding<'b, O, I> {
    pub owner: O,
    pub parent: NodeId,
    pub clip: Rect,
    pub bind: &'b mut FormBind<'b, I>,
    pub thumb: &'b mut SliderThumb<'b, O, I>,
    pub rows: Option<FormRows<'b, O>>,
    pub strip: Option<&'b mut StripScroll<'b, O>>,
    pub loc: &'b layer_ui::Localizer,
    pub missing_images: Option<&'b mut Vec<u64>>,
    pub top_fade: bool,
}

pub type StripScroll<'b, O> = dyn FnMut(&mut PaintCtx<'_, LocalHit, O>, Rect, f32, Option<(f32, f32)>) -> ctk::ScrollGuard + 'b;

pub type FormBind<'b, I> = dyn FnMut(FormPart<I>, &str) -> (LocalHit, NodeId) + 'b;

pub type SliderThumb<'b, O, I> = dyn FnMut(&mut PaintCtx<'_, LocalHit, O>, FormPart<I>, Rect, f32) -> TransformId + 'b;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FormStyle { #[default] Preferences, Sheet, ToolSheet, Compact, Picker, Panel, BrushColumn }

#[derive(Clone, Copy)]
struct Metrics { narrow: bool, control: f32, gap: f32, pad: f32, cell_gap: f32, label: TypeStyle, detail: TypeStyle, heading: TypeStyle, subtitle: TypeStyle,
    slider: CapySlider, ink: Color, muted: Color, fg: Color, dim: Color, affix: Color, off: Color, group_gap: f32, note_gap: f32, wrap: bool, boxed: bool, panel: bool, brush_column: bool, panel_check: f32, picker: bool, f: FormMetrics, list: BoxedListMetrics }

const BRUSH_EYE_GAP: f32 = 8.0;
const BRUSH_ROW_GAP: f32 = 12.0;
const BRUSH_PEN_ROW_GAP: f32 = 20.0;
const BRUSH_HEADING_GAP: f32 = 24.0;
const BRUSH_HEADING_AFTER: f32 = 12.0;
const BRUSH_MORE_PAD: f32 = 6.0;
const BRUSH_SEGMENT_GAP: f32 = 6.0;
const BRUSH_SETTING_NOTE_GAP: f32 = 2.0;
const BRUSH_SEGMENT_PAD_X: f32 = 10.0;
const BRUSH_CURVE_SIZE: f32 = 200.0;
const BRUSH_CURVE_Y_AXIS: f32 = 42.0;
const BRUSH_CURVE_Y_GAP: f32 = 4.0;

impl Metrics {
    fn new(theme: &CapyTheme, style: FormStyle) -> Self {
        let (m, c) = (&theme.metrics, &theme.palette);
        let body = m.typography.body;
        let is_panel = matches!(style, FormStyle::Panel | FormStyle::BrushColumn);
        let brush_column = style == FormStyle::BrushColumn;
        let subtitle = match style {
            FormStyle::Preferences => m.display.subtitle,
            FormStyle::Sheet | FormStyle::ToolSheet | FormStyle::Compact | FormStyle::Picker => body,
            FormStyle::Panel | FormStyle::BrushColumn => m.typography.caption,
        };
        let [group_gap, note_gap] = match style {
            FormStyle::Preferences => [m.form.group_gap, m.form.group_header_gap],
            FormStyle::Sheet | FormStyle::ToolSheet | FormStyle::Compact | FormStyle::Picker => [m.form.sheet_gap; 2],
            FormStyle::Panel => [0.0; 2],
            FormStyle::BrushColumn => [BRUSH_ROW_GAP; 2],
        };
        let compact = matches!(style, FormStyle::Compact | FormStyle::Picker | FormStyle::Panel | FormStyle::BrushColumn);
        let (fg, dim) = match style {
            FormStyle::Panel | FormStyle::BrushColumn => (c.text, c.secondary_text),
            FormStyle::Preferences | FormStyle::Sheet | FormStyle::ToolSheet | FormStyle::Compact | FormStyle::Picker => (c.view_foreground, c.view_foreground.with_alpha(c.view_foreground.0[3] * m.form.dim_opacity)),
        };
        Self { narrow: false, control: m.control_height, gap: m.spacing.sm, pad: m.spacing.md, cell_gap: m.spacing.xs, label: body, detail: m.typography.caption,
            heading: m.typography.header, subtitle, group_gap, note_gap, wrap: style == FormStyle::ToolSheet,
            slider: match style { FormStyle::Preferences => CapySlider::Preference, FormStyle::Sheet | FormStyle::ToolSheet | FormStyle::Compact | FormStyle::Picker => CapySlider::Dialog, FormStyle::Panel => CapySlider::BrushSettings, FormStyle::BrushColumn => CapySlider::Editor }, ink: c.text, muted: c.secondary_text, fg, dim, affix: fg.with_alpha(fg.0[3] * m.form.affix_opacity), off: fg.with_alpha(fg.0[3] * m.form.disabled_opacity), boxed: !compact, panel: is_panel, brush_column, panel_check: m.histogram_checkbox_size, picker: style == FormStyle::Picker, f: if style == FormStyle::Picker { FormMetrics { field_height: m.form.readout_height[0], spin_pad: m.picker.spin_pad, ..m.form } } else { m.form }, list: m.boxed_list }
    }
    fn indent(&self) -> f32 { if self.brush_column { self.f.eye_width + BRUSH_EYE_GAP } else { 0.0 } }
    fn grid(&self, columns: usize, count: usize) -> [f32; 2] {
        let columns = columns.max(1);
        let span = |cells: usize| cells as f32 * self.cell() + cells.saturating_sub(1) as f32 * self.cell_gap;
        [span(columns.min(count)), span(count.div_ceil(columns))]
    }
    fn control_height<I>(&self, control: &FormControl<'_, I>) -> f32 {
        match control {
            FormControl::Grid { columns, options } => self.grid(*columns, options.len())[1].max(self.control),
            FormControl::Switch(_) if self.panel => self.control,
            FormControl::Switch(_) => self.f.switch_size[1],
            FormControl::Check(_) => self.label.line_height.max(self.check().1),
            FormControl::Tile(_) | FormControl::Summary(_) => self.f.tile_thumb + self.f.tile_pad[0] * 2.0,
            FormControl::Card(entry) => self.boxed_entry_height(entry, [self.label.line_height, self.subtitle.line_height]),
            FormControl::Status { .. } | FormControl::Badge(_) => self.detail.line_height,
            FormControl::Pair { .. } => self.f.pair_patch[1] + self.f.subtitle_gap + self.detail.line_height,
            FormControl::Patch(_) => self.f.pair_patch[1],
            FormControl::FlatMenu(_) => self.f.flat_menu_height,
            FormControl::Eyedropper(_) => self.f.pick_button[0],
            FormControl::Fields(fields, _) if readouts(fields) => self.f.readout_height[usize::from(fields.iter().any(|f| f.readout.is_some_and(|r| r.large)))],
            _ => self.f.field_height,
        }
    }
    fn inline_control_height<I>(&self, control: &FormControl<'_, I>) -> f32 {
        if self.brush_column && matches!(control, FormControl::Menu(_) | FormControl::PictureMenu(..) | FormControl::Action(_) | FormControl::Color(_)) { self.control } else { self.control_height(control) }
    }
    fn affixed_width(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, prefix: &str, unit: &str, chars: usize, menu: bool) -> f32 {
        let digits = ctx.measure_text("0", self.label, None).width * chars as f32;
        self.f.affix_pad * 2.0 + self.f.spin_pad * 2.0 + self.affix(ctx, prefix) + digits.ceil() + self.affix(ctx, unit) + if menu { self.f.toggle_width } else { 0.0 }
    }
    fn affix(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, text: &str) -> f32 {
        if text.is_empty() { 0.0 } else { ctx.measure_text(text, self.detail, None).width.ceil() + self.f.affix_pad * 0.5 }
    }
    fn preview_size(&self, sizes: &[PreviewSize; 2]) -> PreviewSize { sizes[usize::from(self.narrow)] }
    fn preview_height(&self, sizes: &[PreviewSize; 2], note: &str) -> f32 {
        self.preview_size(sizes).bounds[1] + self.f.preview_gap + self.label.line_height
            + if note.is_empty() { 0.0 } else { self.cell_gap + self.detail.line_height }
    }
    fn chip_class(&self) -> CapyButton { if self.boxed { CapyButton::Raised } else if self.panel { CapyButton::Chip } else { CapyButton::PanelAction } }
    fn chips<'e>(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, entries: &'e [FormEntry<'_>], width: f32) -> Vec<(Rect, &'e FormEntry<'e>)> {
        let (mut x, mut y) = (0.0_f32, 0.0_f32);
        let height = if self.boxed { self.f.field_height } else if self.panel { self.f.chip_height } else { self.f.pill_height };
        entries.iter().map(|entry| {
            let dot = if entry.marked { self.label.line_height * 0.4 + self.gap } else { 0.0 };
            let icon = entry.icon.map_or(0.0, |_| {
                let style = ctk::ButtonCatalog::button_style(theme, self.chip_class(), ctx.tone, Interaction::default());
                style.icon_size + style.gap
            });
            let w = (theme.button_natural_width(self.chip_class(), ctx.tone, |text| ctx.measure_text(entry.label, text, None).width.ceil()) + icon + dot).min(width);
            if x > 0.0 && x + w > width { (x, y) = (0.0, y + height + self.gap); }
            let cell = Rect::new(x, y, w, height);
            x += w + self.gap;
            (cell, entry)
        }).collect()
    }
    fn spin(&self) -> bool { !self.boxed && !self.panel }
    fn flat(&self) -> Self { Self { boxed: false, ..*self } }
    fn stacked<I>(&self, control: &FormControl<'_, I>) -> bool {
        (self.brush_column && matches!(control, FormControl::Options(opts) if opts.iter().any(|o| o.face.labeled())))
            || (!self.boxed && !self.panel && matches!(control, FormControl::Slider { .. }))
    }
    fn cell(&self) -> f32 { if self.panel { self.control } else { self.f.field_height } }
    fn check(&self) -> (CapyCheckbox, f32) {
        if self.panel { (CapyCheckbox::Standard, self.panel_check) } else { (CapyCheckbox::Dialog, self.f.check_box[0]) }
    }
    fn check_gap(&self) -> f32 { if self.panel { self.gap } else { self.f.check_gap } }
    fn check_pad(&self) -> f32 { if self.panel { 0.0 } else { self.f.check_pad } }
    fn check_label_height(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, label: &str, cell: f32) -> f32 {
        let width = (cell - self.check_pad() * 2.0 - self.check().1 - self.check_gap()).max(1.0);
        ctx.measure_text(label, self.label, Some(width)).height.max(self.label.line_height)
    }
    fn menu(&self) -> CapyMenuButton { if self.panel { CapyMenuButton::ChoiceField } else { CapyMenuButton::AlertChoice } }
    fn raised(&self) -> CapyButton { if self.boxed { CapyButton::Raised } else { CapyButton::AlertControl } }
    fn action(&self) -> CapyButton { if self.boxed { CapyButton::Secondary } else { CapyButton::AlertControl } }
    fn input(&self) -> CapyTextInput {
        if self.panel { CapyTextInput::Field } else if self.boxed { CapyTextInput::Page } else if self.picker { CapyTextInput::Picker } else { CapyTextInput::Alert }
    }
    fn spin_width(&self, text: f32) -> f32 { text + self.f.spin_pad * 2.0 + self.f.spin_button * 2.0 }
    fn toggle_size(&self, ink: ToggleInk) -> [f32; 2] {
        match ink {
            ToggleInk::Eye => [self.f.eye_width, self.control],
            ToggleInk::Input => [self.f.input_button; 2],
            ToggleInk::Menu(_) => [self.f.field_height; 2],
            ToggleInk::Plain | ToggleInk::Link => [self.control; 2],
        }
    }
    fn trailing(&self, setting: &FormSetting<'_, impl Sized>) -> f32 { setting.toggles.iter().map(|toggle| self.toggle_size(toggle.ink)[0] + self.gap).sum() }
    fn tile_grid(&self, width: f32, min_width: f32) -> Grid {
        let base = Grid::responsive(width, min_width, self.gap, 0.0).gap(self.gap, self.gap);
        base.row_height(self.tile_height(base.cell_width(width)))
    }
    fn chip_grid(&self, width: f32) -> Grid {
        Grid::fixed_cells(width, [self.control, self.control], [self.gap, self.gap], None)
    }
    fn swatch_grid(&self, width: f32) -> Grid {
        Grid::fixed_cells(width, [self.f.swatch_size[1]; 2], [self.f.swatch_gap; 2], None)
    }
    fn icon_grid(&self, width: f32, count: usize) -> Grid {
        let [tile, _, gap] = self.f.icon_tile;
        Grid::fixed_cells(width, [tile, tile], [gap, gap], Some(count.max(1))).centered(true)
    }
    fn well_grid(&self, width: f32, count: usize, max_cols: Option<usize>, wide: bool) -> Grid {
        let [tile, gap, _] = self.f.well_tile;
        if wide {
            let grid = match max_cols {
                Some(max) => Grid::responsive_clamped(width, tile - gap, 1, max, gap, 0.0).gap(gap, gap),
                None => Grid::responsive(width, tile - gap, gap, 0.0).gap(gap, gap),
            };
            return grid.row_height(grid.cell_width(width));
        }
        let limit = max_cols.map_or(count, |max| count.min(max)).max(1);
        Grid::fixed_cells(width, [tile, tile], [gap, gap], Some(limit))
    }
    fn entry_height(&self, entry: &FormEntry<'_>) -> f32 {
        let text = self.label.line_height + if entry.detail.is_empty() { 0.0 } else { self.detail.line_height };
        text.max(self.control) + self.gap
    }
    fn boxed_entry_height(&self, entry: &FormEntry<'_>, [label, detail]: [f32; 2]) -> f32 {
        if !self.boxed { return self.entry_height(entry); }
        let text = label + if entry.detail.is_empty() { 0.0 } else { self.f.subtitle_gap + detail };
        (text + self.f.row_pad[1] * 2.0).max(self.f.row_height)
    }
    fn entry_text(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, entry: &FormEntry<'_>, detail: TypeStyle, width: f32, trailing: Trailing) -> [f32; 2] {
        if self.wrap {
            let measure = |text: &str, style: TypeStyle| ctx.measure_text(text, style, Some(width)).height.max(style.line_height);
            return [measure(entry.label, self.label), measure(entry.detail, detail)];
        }
        if trailing == Trailing::Open {
            let req = TextMeasureRequest::new(entry.label, self.label.into()).with_max_width(Some(width)).with_max_lines(Some(2));
            let label_h = ctx.measure_styled_text(req).height.max(self.label.line_height);
            return [label_h, detail.line_height];
        }
        [self.label.line_height, detail.line_height]
    }
    fn entry_lines(&self) -> Option<u32> { (!self.wrap).then_some(1) }
    fn entry_label_lines(&self, trailing: Trailing) -> Option<u32> {
        if self.wrap { None } else if trailing == Trailing::Open { Some(2) } else { Some(1) }
    }
    fn listed_entry_height(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, entry: &FormEntry<'_>, width: f32, trailing: Trailing) -> f32 {
        let shown = if trailing == Trailing::Next { FormEntry { detail: "", ..*entry } } else { *entry };
        let width = if self.wrap || trailing == Trailing::Open {
            entry_boxes(ctx, theme, self, entry, Rect::new(0.0, 0.0, width, 0.0), trailing, self.boxed).text.width
        } else {
            width
        };
        self.boxed_entry_height(&shown, self.entry_text(ctx, &shown, self.subtitle, width, trailing))
    }
    fn entry_rows_height(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, entries: &[FormEntry<'_>], width: f32, trailing: Trailing) -> f32 {
        entries.iter().map(|entry| self.listed_entry_height(ctx, theme, entry, width, trailing)).sum()
    }
    fn ordered_height(&self, entry: &FormEntry<'_>) -> f32 {
        if self.panel { self.entry_height(entry) } else { self.entry_height(entry).max(self.list.row_height) }
    }
    fn nav_row_height(&self) -> f32 { if self.panel { self.label.line_height + 2.0 * self.f.panel_nav_pad[1] } else { self.f.nav_row_height } }
    fn nav_row_pad(&self) -> f32 { if self.panel { self.f.panel_nav_pad[0] } else { self.f.nav_row_pad } }
    fn nav_icon_gap(&self) -> f32 { if self.panel { self.gap } else { self.f.nav_icon_gap } }
    fn lead_icon(&self, theme: &CapyTheme) -> f32 { if self.brush_column { theme.metrics.icon.sm.max(16.0) } else { theme.metrics.icon.md } }
    fn nav_entry_height(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, entry: &FormEntry<'_>, width: f32) -> f32 {
        if !self.panel { return self.nav_row_height(); }
        let mut reserved = 2.0 * self.nav_row_pad();
        if entry.icon.is_some() || entry.swatch.is_some() { reserved += self.lead_icon(theme) + self.nav_icon_gap(); }
        if entry.marked { reserved += BRUSH_SETTING_DOT_SIZE + self.gap; }
        let text_w = (width - reserved).max(16.0);
        let measured = ctx.measure_text(entry.label, self.label, Some(text_w)).height.min(self.label.line_height * 2.0);
        let lines = measured.max(self.label.line_height) + if entry.detail.is_empty() { 0.0 } else { self.subtitle.line_height };
        (lines + 2.0 * self.f.panel_nav_pad[1]).max(self.nav_row_height()).max(theme.metrics.drawer.section_row_height)
    }
    fn nav_height(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, entries: &[FormEntry<'_>], width: f32) -> f32 {
        entries.iter().map(|entry| self.nav_entry_height(ctx, theme, entry, width) + self.f.nav_row_gap).sum()
    }
    fn stage_height(&self, tile: f32) -> f32 { (tile * 0.62).min(self.control * 4.0) }
    fn comparison_cells(&self, width: f32) -> [Rect; 2] {
        let layout = layer_ui::comparison_layout(width);
        let height = self.label.line_height + layer_ui::color_comparison::LABEL_GAP as f32 + layout.height;
        let left = ((width - layout.width * 2.0 - layout.gap) * 0.5).floor();
        [Rect::new(left, 0.0, layout.width, height), Rect::new(left + layout.width + layout.gap, 0.0, layout.width, height)]
    }
    fn tile_height(&self, tile: f32) -> f32 { self.stage_height(tile) + self.label.line_height + self.detail.line_height + self.gap * 2.0 }
    fn chip_columns(&self, width: f32) -> usize { self.chip_grid(width).cols() }
    fn chip(&self, area: Rect, index: usize) -> Rect {
        self.chip_grid(area.width).cell(area.width, index).translate(area.x, area.y)
    }
    fn swatch_row(&self, count: usize, size: f32) -> f32 { count as f32 * size + count.saturating_sub(1) as f32 * self.f.swatch_gap }
    fn swatch_editor(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>) -> f32 { ctx.measure_text(SWATCH_EDITOR_TEXT, self.label, None).width.ceil() + self.pad * 2.0 }
    fn swatch_columns(&self, width: f32) -> usize { self.swatch_grid(width).cols() }
    fn swatch_height(&self, width: f32, count: usize) -> f32 { self.swatch_grid(width).height(count) }
    fn icon_tiles(&self, area: Rect, count: usize) -> impl Iterator<Item = Rect> {
        let grid = self.icon_grid(area.width, count);
        (0..count).map(move |index| grid.cell(area.width, index).translate(area.x, area.y))
    }
    fn well_tiles(&self, area: Rect, count: usize, max_cols: Option<usize>, wide: bool) -> impl Iterator<Item = Rect> {
        let grid = self.well_grid(area.width, count, max_cols, wide);
        (0..count).map(move |index| grid.cell(area.width, index).translate(area.x, area.y))
    }
    fn well_split(&self, width: f32, entries: &[FormEntry<'_>], closed: Option<[usize; 2]>, wide: bool) -> [usize; 2] {
        let shown = closed.map_or(entries.len(), |[rows, max_cols]| {
            entries.len().min(rows * self.well_grid(width, entries.len(), Some(max_cols), wide).cols())
        });
        let chosen = |from: usize| entries[from..].iter().filter(|entry| entry.selected).count();
        if chosen(shown) == 0 { [shown, 0] } else { [shown - 1, chosen(shown - 1)] }
    }
    fn tiles_height(&self, width: f32, count: usize, size: TileSize) -> f32 {
        if count == 0 { return 0.0; }
        match size {
            TileSize::Icon => self.icon_grid(width, count).height(count) + self.gap,
            _ => {
                let grid = self.tile_grid(width, size.min_width());
                grid.rows(count) as f32 * grid.row_stride()
            }
        }
    }
}

fn panes(m: &Metrics, minimum: [f32; 2], width: f32) -> (Metrics, [Rect; 2]) {
    let gap = m.f.pane_gap;
    if layer_ui::dialog_panes_fit(width, minimum, gap) {
        let lead = minimum[0];
        return (Metrics { narrow: false, ..*m }, [Rect::new(0.0, 0.0, lead, 0.0), Rect::new(lead + gap, 0.0, width - lead - gap, 0.0)]);
    }
    let lead = minimum[0].min(width);
    (Metrics { narrow: true, ..*m }, [Rect::new(((width - lead) * 0.5).floor(), 0.0, lead, 0.0), Rect::new(0.0, 0.0, width, 0.0)])
}

const SPIN_MIN_TEXT: &str = "000";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FormSlot { pub area: Rect, pub card: Option<usize>, pub separator: bool, pub edges: [bool; 2], pub suffix: bool }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FormLayout { pub slots: Vec<FormSlot>, pub cards: Vec<Rect>, pub height: f32 }

impl<I: Copy + Eq + Hash> Form<'_, I> {
    fn control_width(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, m: &Metrics, row: &FormRow<'_, I>, width: f32) -> f32 {
        let text = |label: &str| ctx.measure_text(label, m.label, None).width.ceil();
        let share = if row.label.is_empty() { 1.0 } else { 0.6 };
        let span = match &row.control {
            FormControl::Switch(_) if m.panel => theme.metrics.prop_toggle_width,
            FormControl::Switch(_) => m.f.switch_size[0],
            FormControl::Options(options) if !m.boxed && !m.panel => options.iter().map(|o| option_width(o, text(o.label) + m.pad * 2.0, m.f.toggle_width + theme.metrics.segmented.well_pad, theme))
                .sum::<f32>() + theme.metrics.segmented.well_pad * 2.0,
            FormControl::Options(options) => options.iter().map(|o| option_width(o, text(o.label) + m.pad * 2.0, m.control, theme)).sum::<f32>()
                .max(m.control * options.len() as f32),
            FormControl::Menu(label) | FormControl::PictureMenu(label, _) if m.brush_column => {
                let picture = if matches!(&row.control, FormControl::PictureMenu(_, FormPicture { uv: Some(_), .. })) { FormPicture::SIZE[0] + FormPicture::GAP } else { 0.0 };
                let natural = picture + theme.menu_button_natural_width(m.menu(), ctx.tone, false, m.control,
                    |style| ctx.measure_text(label, style, None).width.ceil());
                let beside_label = width - text(row.label) - m.f.change_button - m.f.row_spacing;
                natural.max((width * 0.54).floor()).min((width * 0.58).max(beside_label))
            }
            FormControl::Menu(label) | FormControl::PictureMenu(label, _) if !m.boxed => theme.menu_button_natural_width(m.menu(), ctx.tone, false, m.f.field_height,
                |style| ctx.measure_text(label, style, None).width.ceil()),
            FormControl::Menu(label) | FormControl::PictureMenu(label, _) => text(label) + m.f.suffix_gap + theme.metrics.icon.md,
            FormControl::FlatMenu(label) => theme.menu_button_natural_width(CapyMenuButton::Flat, ctx.tone, false, m.f.flat_menu_height, |style| ctx.measure_text(label, style, None).width.ceil()),
            FormControl::Action(label) => theme.button_natural_width(m.action(), ctx.tone, |style| ctx.measure_text(label, style, None).width.ceil()),
            FormControl::FlatAction(label) => theme.button_natural_width(CapyButton::Ghost, ctx.tone, |style| ctx.measure_text(label, style, None).width.ceil()),
            FormControl::Accent(label) => theme.button_natural_width(CapyButton::Suggested, ctx.tone, |style| ctx.measure_text(label, style, None).width.ceil()),
            FormControl::Icon { .. } => m.control,
            FormControl::Eyedropper(_) => m.f.pick_button[0],
            FormControl::Field { .. } | FormControl::Actions(_) if row.label.is_empty() => f32::MAX,
            FormControl::Actions(actions) => {
                let total = actions.iter().map(|a| {
                    let w = if a.text && a.icon.is_empty() {
                        let class = if a.flat { CapyButton::Ghost } else if m.boxed { CapyButton::PanelAction } else { m.raised() };
                        theme.button_natural_width(class, ctx.tone, |style| ctx.measure_text(a.label, style, None).width.ceil())
                    } else if a.text {
                        text(a.label) + m.pad * 2.0 + m.control
                    } else {
                        m.f.field_height
                    };
                    w + m.gap
                }).sum::<f32>() - m.gap;
                return total.min(width);
            }
            FormControl::Field { field, steps: true, .. } if m.spin() => m.spin_width(text(field.map_or("", |f| f.text())).max(text(SPIN_MIN_TEXT))),
            FormControl::Field { unit, steps, .. } => 160.0 + if unit.is_empty() { 0.0 } else { text(unit) + m.gap }
                + if *steps { (m.f.field_height + m.gap) * 2.0 } else { 0.0 },
            FormControl::Fields(fields, icon) => fields.len() as f32 * (m.control * 3.0 + m.gap) + if icon.is_some() { m.f.copy_button + m.f.copy_margin + m.gap } else { 0.0 },
            FormControl::Value(value) | FormControl::Link(value) => text(value),
            FormControl::WrappedValue("") => 0.0,
            FormControl::WrappedValue(value) => text(value),
            FormControl::Copyable(value, _) => text(value) + m.gap + m.f.copy_button + m.f.copy_margin,
            FormControl::Detail { value, next } => text(value) + if *next { m.f.suffix_gap + theme.metrics.icon.md } else { 0.0 },
            FormControl::ExpanderDetail { value, .. } => {
                if value.is_empty() { theme.metrics.icon.md } else { text(value) + m.f.suffix_gap + theme.metrics.icon.md }
            }
            FormControl::Grid { columns, options } => m.grid(*columns, options.len())[0],
            FormControl::Slider { .. } | FormControl::Button { .. } | FormControl::Card(_) => f32::MAX,
            FormControl::Number { numeric, .. } => numeric.width_samples(false).iter().fold(text(SPIN_MIN_TEXT), |width, sample| width.max(text(sample))) + m.f.entry_pad * 2.0,
            FormControl::Color(_) => m.control * 2.0,
            FormControl::Next | FormControl::Expander(_) | FormControl::MenuBelow(_) => theme.metrics.icon.md,
            FormControl::Opener { .. } => 0.0,
            FormControl::Check(_) => m.check().1,
            FormControl::Affixed { prefix, unit, chars, menu, .. } => m.affixed_width(ctx, prefix, unit, *chars, *menu),
            FormControl::Toggle { .. } => m.f.toggle_width,
            FormControl::Status { text, .. } => ctx.measure_text(text, m.detail, None).width.ceil(),
            FormControl::Badge("") => 0.0,
            FormControl::Badge(text) => ctx.measure_text(text, m.detail, None).width.ceil() + m.f.badge[0] * 2.0,
            FormControl::Pair { .. } => m.f.pair_patch[0] * 2.0,
            FormControl::Patch(_) => m.f.pair_patch[0],
            FormControl::Tile(entry) | FormControl::Summary(entry) => m.f.tile_thumb + m.f.caption_gap + m.f.tile_pad[0] + m.f.tile_pad[1]
                + ctx.measure_text(entry.label, m.heading, None).width.ceil().max(ctx.measure_text(entry.detail, m.detail, None).width.ceil()),
        };
        span.min(width * share)
    }

    pub fn natural_width(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, style: FormStyle) -> f32 {
        let m = Metrics::new(theme, style);
        self.blocks.iter().map(|block| match block {
            FormBlock::Row(row) => ctx.measure_text(row.label, m.label, None).width.ceil() + m.f.row_spacing + m.f.row_pad[0] * 2.0
                + self.control_width(ctx, theme, &m, row, f32::MAX),
            FormBlock::Setting(setting) => ctx.measure_text(setting.row.label, m.label, None).width.ceil() + m.f.row_spacing + m.f.row_pad[0] * 2.0 + m.control
                + self.control_width(ctx, theme, &m, &setting.row, f32::MAX).min(240.0) + m.trailing(setting),
            _ => 0.0,
        }).fold(0.0, f32::max)
    }

    fn wraps_label(control: &FormControl<'_, I>) -> bool {
        matches!(control, FormControl::ExpanderDetail { .. } | FormControl::WrappedValue(_))
    }

    fn actions_stack(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, m: &Metrics, row: &FormRow<'_, I>, inner: f32) -> bool {
        let FormControl::Actions(actions) = &row.control else { return false };
        if row.label.is_empty() || !actions.iter().all(|a| a.text && a.icon.is_empty()) {
            return false;
        }
        let label_natural = ctx.measure_text(row.label, m.label, None).width.ceil();
        let control_w = self.control_width(ctx, theme, m, row, inner);
        label_natural + m.f.row_spacing + control_w > inner
    }

    fn row_height(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, m: &Metrics, row: &FormRow<'_, I>, width: f32) -> f32 {
        let inner = width - if m.boxed { m.f.row_pad[0] * 2.0 } else { 0.0 };
        if self.actions_stack(ctx, theme, m, row, inner) {
            let content = m.label.line_height + m.gap + m.control_height(&row.control);
            return if m.boxed { (content + m.f.row_pad[1] * 2.0).max(m.f.row_height) } else { content };
        }
        let control_w = self.control_width(ctx, theme, m, row, inner);
        let spacing = if control_w > 0.0 { m.f.row_spacing } else { 0.0 };
        let warning_prefix = if matches!(row.control, FormControl::ExpanderDetail { warning: true, .. }) { 14.0 + theme.metrics.spacing.xs + 2.0 } else { 0.0 };
        let label = (inner - control_w - spacing - warning_prefix).max(m.control);
        let label_height = if Self::wraps_label(&row.control) && !row.label.is_empty() {
            ctx.measure_text(row.label, m.label, Some(label)).height.max(m.label.line_height)
        } else {
            m.label.line_height
        };
        let subtitle = if m.brush_column { "" } else { row.subtitle() };
        let text = label_height + if subtitle.is_empty() { 0.0 } else {
            m.f.subtitle_gap + ctx.measure_text(subtitle, m.subtitle, Some(label)).height
        };
        if matches!(row.control, FormControl::Button { .. }) { return m.f.button_row_height; }
        if m.brush_column {
            return if m.stacked(&row.control) { m.label.line_height + BRUSH_SEGMENT_GAP + m.control } else { m.f.brush_slider_slots.row_height().max(m.inline_control_height(&row.control)) };
        }
        if m.panel {
            if row.label.is_empty() && matches!(row.control, FormControl::Field { .. }) {
                return m.control_height(&row.control) + m.gap;
            }
            return text.max(m.control_height(&row.control)) + m.gap * 2.0;
        }
        if m.stacked(&row.control) { return m.label.line_height * 2.0; }
        if matches!(row.control, FormControl::Number { .. }) { return text.max(m.f.field_height) + m.f.number_track_top + m.f.field_height + m.f.number_pad[0] * 2.0; }
        if !m.boxed { return text.max(m.control_height(&row.control)); }
        (text.max(m.control_height(&row.control)) + m.f.row_pad[1] * 2.0).max(m.f.row_height)
    }

    pub fn layout(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, width: f32, style: FormStyle) -> FormLayout {
        self.layout_in(ctx, theme, width, &Metrics::new(theme, style))
    }

    fn layout_in(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, width: f32, m: &Metrics) -> FormLayout {
        let m = *m;
        let mut out = FormLayout::default();
        let mut y = 0.0;
        let mut open: Option<usize> = None;
        let close = |out: &mut FormLayout, open: &mut Option<usize>, y: f32| if let Some(card) = open.take() {
            out.cards[card].height = y - out.cards[card].y;
            if let Some(last) = out.slots.iter_mut().rev().find(|slot| slot.card == Some(card) && !slot.suffix) { last.edges[1] = true; }
        };
        for (index, block) in self.blocks.iter().enumerate() {
            let boxed = m.boxed && match block {
                FormBlock::Row(_) | FormBlock::Setting(_) | FormBlock::Checks { .. } | FormBlock::Choices { .. } | FormBlock::Links { .. } | FormBlock::Destinations { .. } | FormBlock::QuickMenus { .. } | FormBlock::Picks { .. } => true,
                FormBlock::Tiles { .. } | FormBlock::Swatches { layout: SwatchLayout::Inline | SwatchLayout::Below, .. } =>
                    matches!(index.checked_sub(1).map(|i| &self.blocks[i]), Some(FormBlock::Row(_))) && open.is_some(),
                _ => false,
            };
            let after_card = !boxed && open.is_some();
            if !boxed { close(&mut out, &mut open, y); }
            let prev = index.checked_sub(1).map(|i| &self.blocks[i]);
            let after_heading = matches!(prev, Some(FormBlock::Heading(_) | FormBlock::GroupHeader { .. } | FormBlock::SectionHeading { .. }));
            y += match block {
                _ if index == 0 => 0.0,
                _ if after_heading && m.brush_column => BRUSH_HEADING_AFTER,
                FormBlock::Well { .. } if matches!(prev, Some(FormBlock::Library(_) | FormBlock::Chips { .. })) => m.gap,
                FormBlock::Chips { .. } if matches!(prev, Some(FormBlock::Library(_))) => m.cell_gap,
                _ if after_heading => 0.0,
                FormBlock::Break => 0.0,
                FormBlock::Heading(_) | FormBlock::GroupHeader { .. } | FormBlock::SectionHeading { .. } if m.brush_column => BRUSH_HEADING_GAP,
                FormBlock::Note(_) if m.brush_column && matches!(prev, Some(FormBlock::Setting(_))) => BRUSH_SETTING_NOTE_GAP,
                FormBlock::Number(num) if m.brush_column && num.trailing.is_some()
                    && matches!(prev, Some(FormBlock::Number(prev_num)) if prev_num.trailing.is_some()) => BRUSH_PEN_ROW_GAP,
                FormBlock::Inline { cells, .. } if !m.boxed && readout_line(cells)
                    && matches!(prev, Some(FormBlock::Inline { cells, .. }) if readout_line(cells)) => m.f.readout_row_gap,
                _ if !m.boxed => m.group_gap,
                FormBlock::Flat(_) => m.f.sheet_gap,
                FormBlock::Note(_) if matches!(prev, Some(FormBlock::Cards { .. })) => m.f.sheet_gap + m.note_gap,
                FormBlock::Lead(_) | FormBlock::Note(_) | FormBlock::Error(_) | FormBlock::Caption { .. } => m.note_gap,
                FormBlock::Heading(_) | FormBlock::GroupHeader { .. } | FormBlock::SectionHeading { .. } => m.group_gap,
                _ if boxed && open.is_none() && matches!(index.checked_sub(1).map(|i| &self.blocks[i]), Some(FormBlock::Inline { .. })) => m.f.sheet_gap,
                FormBlock::Inline { .. } if matches!(index.checked_sub(1).map(|i| &self.blocks[i]), Some(FormBlock::Lead(_))) => m.f.sheet_gap,
                _ if after_card || boxed && open.is_none() || matches!(block, FormBlock::Comparison { .. } | FormBlock::Image { .. } | FormBlock::Inline { .. } | FormBlock::Cards { .. }) => m.group_gap,
                _ => 0.0,
            };
            let mut separator = false;
            let mut first = false;
            if boxed {
                match open {
                    Some(_) if matches!(block, FormBlock::Row(_) | FormBlock::Setting(_)) => { separator = true; y += 1.0; }
                    Some(_) => {}
                    None => {
                        out.cards.push(Rect::new(0.0, y, width, 0.0));
                        open = Some(out.cards.len() - 1);
                        first = true;
                    }
                }
            }
            if let (true, FormBlock::Swatches { chips, layout: SwatchLayout::Inline, editor, .. }, Some(FormBlock::Row(row)), Some(previous)) =
                (boxed, block, index.checked_sub(1).map(|i| &self.blocks[i]), out.slots.last().copied()) {
                let span = m.swatch_row(chips.len(), m.f.swatch_size[0]) + editor.as_ref().map_or(0.0, |_| m.swatch_editor(ctx) + m.f.swatch_gap);
                let room = width - m.f.row_pad[0] * 2.0 - ctx.measure_text(row.label, m.label, None).width.ceil() - m.f.row_spacing;
                if span <= room {
                    let glass = chips.first().is_some_and(|chip| chip.swatch.glass.is_some());
                    let height = m.f.swatch_rows[usize::from(glass)];
                    if let Some(row) = out.slots.last_mut() { y += height - row.area.height; row.area.height = height; }
                    let area = Rect::new(width - m.f.row_pad[0] - span, previous.area.y, span, height);
                    out.slots.push(FormSlot { area, card: open, separator: false, edges: [false, false], suffix: true });
                    continue;
                }
            }
            let (x, w) = match block {
                FormBlock::Tiles { .. } | FormBlock::Swatches { .. } if boxed => (m.f.row_pad[0], width - m.f.row_pad[0] * 2.0),
                FormBlock::List { .. } if !m.panel => (m.f.nav_row_margin, width - m.f.nav_row_margin * 2.0),
                FormBlock::List { .. } if m.brush_column => (m.indent() - m.nav_row_pad(), (width - m.indent() + m.nav_row_pad()).max(0.0)),
                FormBlock::Number(_) | FormBlock::More { .. } => (0.0, width),
                FormBlock::Library(FormLibrary { wide: true, .. }) | FormBlock::Well { wide: true, .. } => (0.0, width),
                FormBlock::Chips { .. } if matches!(prev, Some(FormBlock::Library(FormLibrary { wide: true, .. }))) => (0.0, width),
                _ if m.brush_column => (m.indent(), (width - m.indent()).max(0.0)),
                _ => (0.0, width),
            };
            let height = match block {
                FormBlock::Title(_) => theme.metrics.display.title2.line_height + m.f.group_header_gap,
                FormBlock::SectionHeading { collapse: Some(_), .. } if m.brush_column => {
                    (m.heading.line_height + 16.0).max(if theme.metrics.drawer.tile_scale.is_some() { 44.0 } else { NUMBER_ROW_HEIGHT })
                }
                FormBlock::Heading(_) | FormBlock::GroupHeader { .. } | FormBlock::SectionHeading { .. } if m.brush_column => m.heading.line_height,
                FormBlock::Heading(_) | FormBlock::GroupHeader { .. } | FormBlock::SectionHeading { .. } if m.panel => m.heading.line_height + m.pad,
                FormBlock::Heading("") => 0.0,
                FormBlock::Heading(_) | FormBlock::GroupHeader { .. } | FormBlock::SectionHeading { .. } if !m.boxed => m.heading.line_height + m.f.group_header_gap,
                FormBlock::Heading(_) | FormBlock::GroupHeader { .. } | FormBlock::SectionHeading { .. } => m.f.group_header + m.f.group_header_gap,
                FormBlock::Note(text) if m.brush_column && matches!(prev, Some(FormBlock::Setting(_))) => ctx.measure_text(text, m.detail, Some(w)).height,
                FormBlock::Note(text) | FormBlock::Error(text) if m.brush_column => ctx.measure_text(text, m.label, Some(w)).height,
                FormBlock::Note(text) | FormBlock::Error(text) if m.panel => ctx.measure_text(text, m.detail, Some(w)).height + m.gap,
                FormBlock::Lead(text) | FormBlock::Note(text) | FormBlock::Error(text) => ctx.measure_text(text, m.label, Some(w)).height,
                FormBlock::Caption { text, .. } => ctx.measure_text(text, m.label, Some((w - m.control - m.gap).max(0.0))).height.max(m.control),
                FormBlock::Row(_) if boxed && self.titles_content(index) => m.f.image_row_top * 2.0 + m.label.line_height,
                FormBlock::Row(row) => self.row_height(ctx, theme, &m, row, w),
                FormBlock::Flat(row) => self.row_height(ctx, theme, &m.flat(), row, w),
                FormBlock::TypeFooter(footer) => footer.height(ctx, theme, w, false),
                FormBlock::Break => 0.0,
                FormBlock::Setting(setting) => self.row_height(ctx, theme, &m, &setting.row, w - m.trailing(setting)),
                FormBlock::Number(_) | FormBlock::More { .. } => m.f.brush_slider_slots.row_height(),
                FormBlock::Chips { entries, .. } => m.chips(ctx, theme, entries, w).last().map_or(0.0, |(cell, _)| cell.max_y() + m.gap),
                FormBlock::Strip { entries, .. } => m.chips(ctx, theme, entries, f32::INFINITY).last().map_or(0.0, |(cell, _)| {
                    if m.f.chip_strip_height > cell.height { m.f.chip_strip_height } else { cell.max_y() + m.gap }
                }),
                FormBlock::Curve { curve, square, readouts, .. } => {
                    let plot_h = if m.brush_column && *square {
                        (w - BRUSH_CURVE_Y_AXIS - BRUSH_CURVE_Y_GAP).clamp(64.0, BRUSH_CURVE_SIZE)
                    } else {
                        curve.height(w, *square)
                    };
                    let axis_h = if m.brush_column && *square { m.gap + m.detail.line_height } else { m.gap + m.control + m.gap };
                    plot_h + axis_h + if readouts.is_some() { m.control + m.gap } else { 0.0 }
                }
                FormBlock::List { entries, .. } => m.nav_height(ctx, theme, entries, w),
                FormBlock::Checks { entries, .. } => m.entry_rows_height(ctx, theme, entries, w, Trailing::Check),
                FormBlock::Choices { entries, .. } => m.entry_rows_height(ctx, theme, entries, w, Trailing::Reserve(0.0)),
                FormBlock::Picks { entries, .. } => m.entry_rows_height(ctx, theme, entries, w, Trailing::Mark),
                FormBlock::Destinations { entries, .. } => m.entry_rows_height(ctx, theme, entries, w, Trailing::Open),
                FormBlock::QuickMenus { list, .. } => quick_menu_rows_height(ctx, theme, list, w),
                FormBlock::Cards { grid, .. } => card_grid_height(ctx, grid, w),
                FormBlock::Links { entries, .. } => m.entry_rows_height(ctx, theme, entries, w, Trailing::Next),
                FormBlock::Ordered { rows, .. } => rows.iter().map(|row| m.ordered_height(&row.entry)).sum(),
                FormBlock::Tiles { entries, size, .. } => m.tiles_height(w, entries.len(), *size) + if boxed { m.f.image_row_top } else { 0.0 },
                FormBlock::Library(_) => m.control,
                FormBlock::Well { entries, closed, wide, .. } => {
                    let max_cols = closed.map(|[_, cols]| cols);
                    let [shown, chosen] = m.well_split(w, entries, *closed, *wide);
                    let count = shown + usize::from(chosen > 0);
                    if count == 0 { 0.0 } else { m.well_grid(w, count, max_cols, *wide).height(count) + m.gap }
                }
                FormBlock::Comparison { .. } => m.comparison_cells(width)[1].max_y(),
                FormBlock::Swatches { id, chips, layout: SwatchLayout::Inline | SwatchLayout::Below, editor, .. } => m.swatch_height(w, chips.len())
                    + if boxed { m.f.image_row_top } else { m.f.row_pad[1] }
                    + (m.f.field_height + m.f.swatch_gap) * ctx.current_value(swatch_reveal_key(id), f32::from(u8::from(editor.is_some()))),
                FormBlock::Swatches { chips, add, .. } => (chips.len() + usize::from(add.is_some())).div_ceil(m.chip_columns(width)) as f32 * (m.control + m.gap),
                FormBlock::Picker { stage, .. } => ColorPanelStage::bare_height(width, stage.hdr_range.is_some()) + m.gap,
                FormBlock::Image { .. } => layer_ui::comparison_layout(width).height * 2.0,
                FormBlock::Inline { cells, spacing } => self.inline_cells(ctx, theme, &m, cells, *spacing, width).1,
                FormBlock::Panes { lead, main, minimum } => {
                    let (narrow, [lead_area, main_area]) = panes(&m, *minimum, width);
                    let heights = [lead.layout_in(ctx, theme, lead_area.width, &narrow).height, main.layout_in(ctx, theme, main_area.width, &narrow).height];
                    if narrow.narrow { heights[0] + m.f.pane_gap + heights[1] } else { heights[0].max(heights[1]) }
                }
                FormBlock::Faded(form) => form.layout_in(ctx, theme, w, &m).height,
                FormBlock::Preview { sizes, note, .. } => m.preview_height(sizes, note),
                FormBlock::Document { text, .. } => {
                    let [pad_x, pad_y] = m.f.row_pad;
                    text.map_or(pad_y * 2.0 + m.detail.line_height, |doc| doc.height_for_width(w, pad_x, pad_y, m.detail))
                }
            };
            out.slots.push(FormSlot { area: Rect::new(x, y, w, height), card: open, separator, edges: [first, false], suffix: false });
            y += height;
        }
        close(&mut out, &mut open, y);
        out.height = y;
        out
    }

    pub fn inline_width(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, style: FormStyle) -> f32 {
        let m = Metrics::new(theme, style);
        self.blocks.iter().map(|block| match block {
            FormBlock::Inline { cells, spacing } => {
                let gaps = cells.iter().skip(1).filter(|cell| !cell.attached).count() as f32 * Self::inline_gap(&m, *spacing);
                let naturals = self.inline_naturals(ctx, theme, &m, cells, f32::INFINITY);
                cells.iter().zip(naturals).map(|(cell, natural)| if cell.grow > 0.0 { natural.max(m.gap) } else { natural }).sum::<f32>() + gaps
            }
            _ => 0.0,
        }).fold(0.0, f32::max)
    }

    fn inline_gap(m: &Metrics, spacing: CellSpacing) -> f32 {
        match spacing { CellSpacing::Tight => m.f.cell_gap, CellSpacing::Group => m.group_gap }
    }

    fn inline_naturals(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, m: &Metrics, cells: &[FormCell<'_, I>], width: f32) -> Vec<f32> {
        let mut naturals: Vec<f32> = cells.iter().map(|cell| self.cell_natural(ctx, theme, m, cell).min(width)).collect();
        let tile = |cell: &FormCell<'_, I>| matches!(cell.row.control, FormControl::Tile(_));
        let tile_width = cells.iter().zip(&naturals).filter(|(cell, _)| tile(cell)).map(|(_, natural)| *natural).fold(0.0, f32::max);
        for (cell, natural) in cells.iter().zip(&mut naturals) {
            if tile(cell) { *natural = tile_width; }
        }
        naturals
    }

    fn inline_cells(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, m: &Metrics, cells: &[FormCell<'_, I>], spacing: CellSpacing, width: f32) -> (Vec<Rect>, f32) {
        let gap = Self::inline_gap(m, spacing);
        let naturals = self.inline_naturals(ctx, theme, m, cells, width);
        let mut runs: Vec<std::ops::Range<usize>> = Vec::new();
        for (index, cell) in cells.iter().enumerate() {
            match runs.last_mut() {
                Some(run) if cell.attached => run.end = index + 1,
                _ => runs.push(index..index + 1),
            }
        }
        let span = |run: &std::ops::Range<usize>| naturals[run.clone()].iter().sum::<f32>();
        let mut lines: Vec<std::ops::Range<usize>> = Vec::new();
        let mut used = 0.0;
        for run in runs {
            match lines.last_mut() {
                Some(line) if used + gap + span(&run) <= width => { used += gap + span(&run); line.end = run.end; }
                _ => { used = span(&run); lines.push(run); }
            }
        }
        let mut rects = vec![Rect::new(0.0, 0.0, 0.0, 0.0); cells.len()];
        let mut y = 0.0;
        for line in &lines {
            let gaps = cells[line.clone()].iter().skip(1).filter(|cell| !cell.attached).count() as f32 * gap;
            let spare = (width - naturals[line.clone()].iter().sum::<f32>() - gaps).max(0.0);
            let grow: f32 = cells[line.clone()].iter().map(|cell| cell.grow).sum();
            let mut x = 0.0;
            for index in line.clone() {
                if index > line.start && !cells[index].attached { x += gap; }
                let w = naturals[index] + if grow > 0.0 { spare * cells[index].grow / grow } else { 0.0 };
                rects[index] = Rect::new(x, y, w, 0.0);
                x += w;
            }
            let height = line.clone().map(|index| self.cell_height(ctx, m, &cells[index], rects[index].width)).fold(0.0, f32::max);
            for index in line.clone() { rects[index].height = height; }
            y += height + gap;
        }
        (rects, (y - gap).max(0.0))
    }

    fn titles_content(&self, index: usize) -> bool {
        matches!(self.blocks.get(index + 1), Some(FormBlock::Swatches { layout: SwatchLayout::Inline | SwatchLayout::Below, .. } | FormBlock::Tiles { .. }))
    }

    fn cell_metrics(m: &Metrics, cell: &FormCell<'_, I>) -> Metrics {
        if matches!(cell.row.control, FormControl::Menu(_)) { m.flat() } else { *m }
    }

    fn cell_natural(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, m: &Metrics, cell: &FormCell<'_, I>) -> f32 {
        let (row, m) = (&cell.row, &Self::cell_metrics(m, cell));
        let control = match row.control {
            FormControl::Check(_) => {
                let word = if m.panel { ctx.measure_text(row.label, m.label, None).width.ceil() }
                    else { row.label.split_whitespace().map(|word| ctx.measure_text(word, m.label, None).width.ceil()).fold(0.0, f32::max) };
                m.check_pad() * 2.0 + m.check().1 + m.check_gap() + word
            }
            FormControl::Menu(_) if cell.grow > 0.0 && cell.caption == Caption::Hidden => 0.0,
            _ => Some(self.control_width(ctx, theme, m, row, f32::MAX)).filter(|width| *width < f32::MAX).unwrap_or(0.0),
        };
        match cell.caption {
            Caption::Hidden => control,
            Caption::Before | Caption::Indented => cell.caption.indent(m) + ctx.measure_text(row.label, m.label, None).width.ceil() + m.f.caption_gap + control,
            Caption::Above => ctx.measure_text(row.label, m.detail, None).width.ceil().max(control),
        }
    }

    fn cell_height(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, m: &Metrics, cell: &FormCell<'_, I>, width: f32) -> f32 {
        let m = &Self::cell_metrics(m, cell);
        let control = match cell.row.control {
            FormControl::Check(_) => m.check_label_height(ctx, cell.row.label, width) + m.check_pad() * 2.0,
            _ => m.control_height(&cell.row.control),
        };
        match cell.caption {
            Caption::Above => m.detail.line_height + m.f.subtitle_gap + control,
            Caption::Hidden | Caption::Before | Caption::Indented => control.max(m.label.line_height),
        }
    }

    pub fn height(&self, ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, width: f32, style: FormStyle) -> f32 {
        self.layout(ctx, theme, width, style).height
    }

    pub fn paint<O: Copy + Eq + Hash>(&self, ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, rect: Rect, style: FormStyle, binding: &mut FormBinding<'_, O, I>) {
        self.paint_in(ctx, theme, rect, &Metrics::new(theme, style), binding);
    }

    fn paint_in<O: Copy + Eq + Hash>(&self, ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, rect: Rect, m: &Metrics, binding: &mut FormBinding<'_, O, I>) {
        let m = *m;
        let c = &theme.palette;
        for block in &self.blocks {
            if let FormBlock::Swatches { id, editor, .. } = block {
                ctx.transition_value(swatch_reveal_key(id), f32::from(u8::from(editor.is_some())), Some(theme.metrics.motion.reveal()));
            }
        }
        let layout = self.layout_in(ctx, theme, rect.width, &m);
        let visible = binding.clip.translate(0.0, ctx.scroll_y());
        let radius = m.f.list_radius;
        for card in &layout.cards {
            let card = card.translate(rect.x, rect.y);
            if let Some((clipped, radii)) = clip_card_to_viewport(card, visible, radius) {
                paint_card_radii(ctx, theme, clipped, radii);
            }
        }
        let row_motion = binding.rows;
        let rows = row_motion.map(|motion| {
            ListRows::animate(
                ctx,
                motion.list,
                self.blocks.iter().zip(&layout.slots).enumerate().map(|(index, (block, slot))| (block.key(index), slot.area.y)),
                0..self.blocks.len(),
                motion.motion,
            )
        });
        for (index, (block, slot)) in self.blocks.iter().zip(&layout.slots).enumerate() {
            let shift = rows.as_ref().map_or(0.0, |rows| rows.offset(index));
            let area = slot.area.translate(rect.x, rect.y);
            let block_visible = !(area.intersect(visible).is_empty()
                && area.translate(0.0, shift).intersect(visible).is_empty()
                && !block.has_focused_field(ctx.focused_node()));
            if !block_visible && ctx.active_scroll().is_none() && !ctx.declares_a11y() {
                continue;
            }
            let list_row = block_visible.then(|| rows.as_ref().map(|rows| rows.row(index, area))).flatten();
            let row = list_row.map(|row| {
                let motion = row_motion.expect("row motion matches animated rows");
                let key = hash_key((motion.list, block.key(index)));
                row.begin_with(ctx, |ctx, offset| (motion.transform)(ctx, key, offset))
            });
            if block_visible && slot.separator && !list_row.is_some_and(|row| row.is_hidden()) {
                let card = layout.cards[slot.card.unwrap_or_default()];
                ctx.declare(Rect::new(rect.x + card.x, area.y - 1.0, card.width, 1.0)).fill(c.card_shade).finish();
            }
            let fade_outer = block_visible && binding.top_fade && !matches!(block, FormBlock::List { .. } | FormBlock::Well { .. });
            let fade_alpha = if fade_outer { scroll_top_fade_opacity(area.translate(0.0, shift), binding.clip, ctx.scroll_y()) } else { 1.0 };
            let cell_visible = if block_visible { visible } else { Rect::ZERO };
            let paint_block = |ctx: &mut PaintCtx<'_, LocalHit, O>, binding: &mut FormBinding<'_, O, I>| match block {
                FormBlock::Heading("") | FormBlock::Break => {}
                FormBlock::Flat(row) => self.paint_row(ctx, theme, &m.flat(), row, None, area, Radii::ZERO, binding, false),
                FormBlock::TypeFooter(footer) => paint_brush_type_footer(ctx, theme, area, footer, binding, false),
                FormBlock::Title(text) => {
                    let title = theme.metrics.display.title2;
                    ctx.declare(Rect::new(area.x, area.y, area.width, title.line_height)).text(*text, title, m.ink, TextAlign::Start).max_lines(Some(1)).finish();
                }
                FormBlock::Heading(text) => {
                    let top = if m.brush_column { area.y }
                        else if m.panel { area.max_y() - m.heading.line_height - m.gap } else if !m.boxed { area.y }
                        else { area.y + ((m.f.group_header - m.heading.line_height) * 0.5).round() };
                    let line = Rect::new(area.x, top, area.width, m.heading.line_height);
                    ctx.declare(line).text(*text, m.heading, m.ink, TextAlign::Start).max_lines(Some(1)).finish();
                }
                FormBlock::GroupHeader { warning, heading, hint } => {
                    let top = if m.brush_column { area.y }
                        else if m.panel { area.max_y() - m.heading.line_height - m.gap } else if !m.boxed { area.y }
                        else { area.y + ((m.f.group_header - m.heading.line_height) * 0.5).round() };
                    let mut x = area.x;
                    if *warning {
                        let badge_sz = 14.0_f32;
                        let badge = Rect::new(x, top + ((m.heading.line_height - badge_sz) * 0.5).round(), badge_sz, badge_sz);
                        let badge_ink = if c.dark { c.panel_opaque } else { c.accent_fg };
                        ctx.declare(badge).fill(c.warning).circle().finish();
                        ctx.declare(badge).text("!", TypeStyle { size: 10.0, line_height: 10.0, weight: 700.0 }, badge_ink, TextAlign::Center).finish();
                        x = badge.max_x() + theme.metrics.spacing.xs + 2.0;
                    }
                    let hw = ctx.measure_text(heading, m.heading, None).width.ceil().min((area.max_x() - x).max(0.0));
                    let head_rect = Rect::new(x, top, hw, m.heading.line_height);
                    ctx.declare(head_rect).text(*heading, m.heading, m.ink, TextAlign::Start).max_lines(Some(1)).finish();
                    x = head_rect.max_x() + m.gap;
                    if !hint.is_empty() && x < area.max_x() {
                        let hint_y = top + ((m.heading.line_height - m.subtitle.line_height) * 0.5).round();
                        let hint_rect = Rect::new(x, hint_y, (area.max_x() - x).max(0.0), m.subtitle.line_height);
                        ctx.declare(hint_rect).text(*hint, m.subtitle, m.dim, TextAlign::Start).text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
                    }
                }
                FormBlock::SectionHeading { id, icon, text, tooltip, reset, collapse } => {
                    if let Some(collapse) = collapse {
                        let pad_x = 4.0_f32;
                        let left_pad = pad_x.min((area.x - rect.x).max(0.0));
                        let box_rect = Rect::new(area.x - left_pad, area.y, area.width + left_pad, area.height);
                        let state = bind_tipped_control(ctx, binding, FormPart { item: *id, target: FormTarget::Activate }, box_rect, true, MountedFocus::Button, tooltip, |r| {
                            let mut node = labeled_node(Role::Button, "", *text, Some(r));
                            node.set_expanded(collapse.open);
                            if !collapse.summary.is_empty() {
                                node.set_description(collapse.summary.join(", "));
                            }
                            node
                        });
                        let fill = theme.state_tint(Color::TRANSPARENT, state, 0.08, 0.16);
                        if fill.0[3] > 0.0 || state.is_focus_visible() {
                            let border = if state.is_focus_visible() { Border::new(theme.palette.accent, theme.metrics.border.selected) } else { Border::NONE };
                            ctx.declare(box_rect).radii(Radii::uniform(theme.metrics.radius.control)).fill(fill).border(border).finish();
                        }
                        let mut x = area.x;
                        let chevron_size = theme.metrics.icon.sm;
                        let chevron_r = Rect::new(
                            area.max_x() - pad_x - chevron_size,
                            area.y + ((area.height - chevron_size) * 0.5).round(),
                            chevron_size,
                            chevron_size,
                        );
                        ctx.declare(chevron_r)
                            .icon_id(ctk_scene::IconId::intern("layer-chevron-down-symbolic"), m.muted, Some(chevron_size))
                            .atlas_rotation(if collapse.open { 0.0 } else { -90.0 })
                            .finish();
                        if let Some(icon) = icon {
                            let size = m.lead_icon(theme);
                            let ir = Rect::new(x, area.y + ((area.height - size) * 0.5).round(), size, size);
                            ctx.declare(ir).icon_id(ctk_scene::IconId::intern(icon), m.muted, Some(size)).finish();
                            x += size + m.gap;
                        }
                        let right_limit = (chevron_r.x - m.gap).max(x);
                        let text_w = ctx.measure_text(text, m.heading, None).width.ceil().min((right_limit - x).max(0.0));
                        let title_r = Rect::new(x, area.y + ((area.height - m.heading.line_height) * 0.5).round(), text_w, m.heading.line_height);
                        ctx.declare(title_r).text(*text, m.heading, m.ink, TextAlign::Start).text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
                        if !collapse.summary.is_empty() {
                            let sum_x = title_r.max_x() + m.gap;
                            let sum_w = (right_limit - sum_x).max(0.0);
                            let fitting = (0..=collapse.summary.len()).rev().map(|count| summary_text(collapse.summary, count))
                                .find(|text| ctx.measure_text(text, m.detail, None).width.ceil() <= sum_w);
                            if let Some(summary) = fitting {
                                let sum_r = Rect::new(sum_x, area.y + ((area.height - m.detail.line_height) * 0.5).round(), sum_w, m.detail.line_height);
                                ctx.declare(sum_r)
                                    .text(summary, m.detail, m.muted, TextAlign::End)
                                    .max_lines(Some(1))
                                    .finish();
                            }
                        }
                    } else {
                        let top = if m.brush_column { area.y }
                            else if m.panel { area.max_y() - m.heading.line_height - m.gap } else if !m.boxed { area.y }
                            else { area.y + ((m.f.group_header - m.heading.line_height) * 0.5).round() };
                        let mut x = area.x;
                        if let Some(icon) = icon {
                            let size = theme.metrics.icon.sm;
                            let ir = Rect::new(x, top + ((m.heading.line_height - size) * 0.5).round(), size, size);
                            ctx.declare(ir).icon_id(ctk_scene::IconId::intern(icon), m.muted, Some(size)).finish();
                            x += size + m.gap;
                        }
                        let tw = ctx.measure_text(text, m.heading, None).width.ceil().min((area.max_x() - x).max(0.0));
                        let line = Rect::new(x, top, (area.max_x() - x).max(0.0), m.heading.line_height);
                        if !tooltip.is_empty() {
                            let hit = (binding.bind)(FormPart { item: *id, target: FormTarget::Row }, tooltip).0;
                            ctx.hit(Rect::new(area.x, top, (x - area.x + tw).min(area.width), m.heading.line_height), hit);
                        }
                        ctx.declare(line).text(*text, m.heading, m.ink, TextAlign::Start).max_lines(Some(1)).finish();
                        if let Some(reset_tip) = reset {
                            let side = m.f.change_button;
                            let dx = (x + tw + m.gap).min(area.max_x() - side);
                            let target = Rect::new(dx, top + (m.heading.line_height - side) * 0.5, side, side);
                            let state = bind_tipped_control(ctx, binding, FormPart { item: *id, target: FormTarget::Reset }, target, true, MountedFocus::Button, reset_tip,
                                |r| labeled_node(Role::Button, "", *reset_tip, Some(r)));
                            super::controls::paint_reset_dot(ctx, theme, target, state);
                        }
                    }
                }
                FormBlock::Lead(text) => {
                    ctx.declare(area).text(*text, m.label, m.dim, TextAlign::Center).max_lines(None).finish();
                }
                FormBlock::Note(text) => {
                    let style = if m.brush_column && matches!(index.checked_sub(1).and_then(|i| self.blocks.get(i)), Some(FormBlock::Setting(_))) {
                        m.detail
                    } else {
                        m.label
                    };
                    ctx.declare(area).text(*text, style, m.muted, TextAlign::Start).max_lines(None).finish();
                }
                FormBlock::Caption { id, text, reset } => {
                    let button = Rect::new(area.max_x() - m.control, area.y, m.control, m.control);
                    let text_area = Rect::new(area.x, area.y, (area.width - m.control - m.gap).max(0.0), area.height);
                    ctx.declare(text_area).text(*text, m.label, m.muted, TextAlign::Start).max_lines(None).finish();
                    let state = bind_tipped_control(ctx, binding, FormPart { item: *id, target: FormTarget::Reset }, button, true, MountedFocus::Button, reset,
                        |r| labeled_node(Role::Button, "", *reset, Some(r)));
                    let ink = super::charts::paint_flat_button_background(ctx, theme, button, state);
                    let icon = theme.metrics.icon.md;
                    ctx.declare(Rect::new(button.x + (m.control - icon) * 0.5, button.y + (m.control - icon) * 0.5, icon, icon))
                        .icon_id(ctk_scene::IconId::intern("edit-undo-symbolic"), ink, Some(icon)).finish();
                }
                FormBlock::Error(text) => {
                    ctx.declare(area).text(*text, m.label, c.destructive, TextAlign::Start).max_lines(None).finish();
                }
                FormBlock::Inline { cells, spacing } => self.paint_inline(ctx, theme, &m, cells, *spacing, area, binding),
                FormBlock::Panes { lead, main, minimum } => {
                    let (narrow, [lead_area, main_area]) = panes(&m, *minimum, area.width);
                    let lead_height = lead.layout_in(ctx, theme, lead_area.width, &narrow).height;
                    let main_top = if narrow.narrow { lead_height + m.f.pane_gap } else { 0.0 };
                    let rows = binding.rows.take();
                    lead.paint_in(ctx, theme, Rect::new(area.x + lead_area.x, area.y, lead_area.width, lead_height), &narrow, binding);
                    main.paint_in(ctx, theme, Rect::new(area.x + main_area.x, area.y + main_top, main_area.width, (area.height - main_top).max(0.0)), &narrow, binding);
                    binding.rows = rows;
                }
                FormBlock::Faded(form) => {
                    let rows = binding.rows.take();
                    ctx.with_opacity(m.f.faded_opacity, |ctx| form.paint_in(ctx, theme, area, &m, binding));
                    binding.rows = rows;
                }
                FormBlock::Preview { id, entry, note, sizes } => paint_preview(ctx, theme, &m, binding, FormPart { item: *id, target: FormTarget::Activate }, entry, note, m.preview_size(sizes), area),
                FormBlock::Row(row) => {
                    let radii = Radii::new(if slot.edges[0] { radius } else { 0.0 }, if slot.edges[0] { radius } else { 0.0 },
                        if slot.edges[1] { radius } else { 0.0 }, if slot.edges[1] { radius } else { 0.0 });
                    let nested = index.checked_sub(1).is_some_and(|previous| matches!(&self.blocks[previous], FormBlock::Row(FormRow { control: FormControl::Expander(true), .. })));
                    if nested { ctx.declare(area).radii(radii).fill(c.card_shade.with_alpha(c.card_shade.0[3] * m.f.nested_fill)).finish(); }
                    self.paint_row(ctx, theme, &m, row, None, area, radii, binding, self.titles_content(index))
                }
                FormBlock::List { id, entries } => {
                    let mut top = area.y;
                    let scroll_y = ctx.scroll_y();
                    for (index, entry) in entries.iter().enumerate() {
                        let h = m.nav_entry_height(ctx, theme, entry, area.width);
                        let cell = Rect::new(area.x, top, area.width, h);
                        top += h + m.f.nav_row_gap;
                        paint_visible(ctx, binding, cell, cell_visible, |ctx, binding| {
                            let state = bind_control(ctx, binding, FormPart { item: *id, target: FormTarget::Option(index) }, cell, entry.enabled,
                                MountedFocus::Button, |r| choice_node(Role::Tab, entry, r));
                            if binding.top_fade {
                                with_scroll_top_fade(ctx, cell, binding.clip, scroll_y, |ctx| paint_nav_entry(ctx, theme, &m, entry, cell, state));
                            } else {
                                paint_nav_entry(ctx, theme, &m, entry, cell, state);
                            }
                        });
                    }
                }
                FormBlock::Setting(setting) => {
                    let radii = Radii::new(if slot.edges[0] { radius } else { 0.0 }, if slot.edges[0] { radius } else { 0.0 },
                        if slot.edges[1] { radius } else { 0.0 }, if slot.edges[1] { radius } else { 0.0 });
                    if m.brush_column {
                        let full = Rect::new(rect.x, area.y, rect.width, area.height);
                        let hit = (binding.bind)(FormPart { item: setting.row.id, target: row_target(setting.row.enabled) }, setting.row.description).0;
                        ctx.with_steer(setting.row.steer(), |ctx| ctx.hit(full, hit));
                    }
                    let pad = if m.boxed && !setting.toggles.is_empty() {
                        if setting.toggles.last().is_some_and(|t| matches!(t.ink, ToggleInk::Menu(_))) {
                            ((area.height - m.f.field_height) * 0.5).max(0.0)
                        } else {
                            m.f.row_pad[0]
                        }
                    } else { 0.0 };
                    let row = Rect::new(area.x, area.y, area.width - m.trailing(setting) - pad, area.height);
                    self.paint_row(ctx, theme, &m, &setting.row, setting.reset, row, radii, binding, false);
                    if let Some(eye) = &setting.eye {
                        let eye_h = m.control;
                        let eye_r = Rect::new(rect.x, area.y + ((area.height - eye_h) * 0.5).round(), m.f.eye_width, eye_h);
                        paint_eye_button(ctx, theme, &m, binding, setting.row.id, eye, eye_r, setting.row.enabled);
                    }
                    let mut x = row.max_x();
                    for (index, toggle) in setting.toggles.iter().enumerate() {
                        let [width, height] = m.toggle_size(toggle.ink);
                        let r = Rect::new(x + m.gap, area.y + (area.height - height) * 0.5, width, height);
                        x = r.max_x();
                        if matches!(toggle.ink, ToggleInk::Menu(_)) {
                            let anchor = Rect::new(r.x, area.y, (area.max_x() - r.x).max(r.width), area.height);
                            ctx.hit(anchor, (binding.bind)(FormPart { item: setting.row.id, target: FormTarget::MenuAnchor(index) }, "").0);
                        }
                        paint_toggle(ctx, theme, binding, FormPart { item: setting.row.id, target: FormTarget::Toggle(index) }, toggle, r);
                    }
                }
                FormBlock::Number(num) => paint_number_row(ctx, theme, &m, num, area, binding),
                FormBlock::More { id, label, set, open, tooltip } => paint_more_row(ctx, theme, &m, MoreRow { id: *id, label, set, open: *open, tooltip }, area, binding),
                FormBlock::Checks { id, entries } => paint_entry_rows(ctx, theme, &m, binding, *id, entries, area, slot.edges, cell_visible, Trailing::Check),
                FormBlock::Choices { id, entries } => paint_entry_rows(ctx, theme, &m, binding, *id, entries, area, slot.edges, cell_visible, Trailing::Reserve(0.0)),
                FormBlock::Links { id, entries } => paint_entry_rows(ctx, theme, &m, binding, *id, entries, area, slot.edges, cell_visible, Trailing::Next),
                FormBlock::Destinations { id, entries } => paint_entry_rows(ctx, theme, &m, binding, *id, entries, area, slot.edges, cell_visible, Trailing::Open),
                FormBlock::QuickMenus { id, list } => paint_boxed_rows(
                    ctx, theme, &m, binding, *id, list.menus.len(), area, slot.edges, cell_visible,
                    |ctx, i| quick_menu_row_height(ctx, theme, list, &list.menus[i], area.width),
                    |_| true,
                    |i, r| labeled_node(Role::Button, "", list.menus[i].accessible_label(list.opens_with, list.not_set), Some(r)),
                    |ctx, i, cell, state, boxed| paint_quick_menu_row(ctx, theme, list, &list.menus[i], cell, state, boxed),
                ),
                FormBlock::Cards { id, grid } => paint_card_grid(ctx, theme, binding, *id, grid, area, cell_visible),
                FormBlock::Picks { id, entries } => paint_entry_rows(ctx, theme, &m, binding, *id, entries, area, slot.edges, cell_visible, Trailing::Mark),
                FormBlock::Ordered { id, rows, drag } => {
                    let om = Metrics { pad: m.f.ordered_pad, ..m };
                    let mut top = area.y;
                    let mut cells = Vec::with_capacity(rows.len());
                    let mut states = Vec::with_capacity(rows.len());
                    if !m.panel && !rows.is_empty()
                        && let Some((clipped, radii)) = clip_card_to_viewport(area, visible, theme.metrics.radius.control)
                    {
                        ctx.declare(clipped).radii(radii).fill(c.card).finish();
                    }
                    for (index, row) in rows.iter().enumerate() {
                        let cell = Rect::new(area.x, top, area.width, m.ordered_height(&row.entry));
                        top = cell.max_y();
                        cells.push(cell);
                        let mut state = Interaction::default();
                        paint_visible(ctx, binding, cell, cell_visible, |ctx, binding| {
                            if !m.panel && index > 0 {
                                ctx.declare(Rect::new(cell.x, cell.y, cell.width, m.list.separator)).fill(c.card_shade).finish();
                            }
                            let part = |target| FormPart { item: *id, target };
                            state = bind_control(ctx, binding, part(FormTarget::Option(index)), cell, row.entry.enabled,
                                MountedFocus::Button, |r| choice_node(Role::ListItem, &row.entry, r));
                            let (grip_width, slot_gap) = (m.f.grip_width, m.f.slot_gap);
                            let action_width = row.action.map_or(0.0, |(label, _)| {
                                theme.button_natural_width(m.action(), ctx.tone, |style| ctx.measure_text(label, style, None).width.ceil())
                            });
                            let reserve = if row.grip { grip_width + slot_gap } else { 0.0 }
                                + if row.toggle.is_some() { m.control + slot_gap } else { 0.0 }
                                + if action_width > 0.0 { action_width + slot_gap } else { 0.0 };
                            let source_opacity = if drag.is_some_and(|drag| drag.from == index) { m.f.drag_source_opacity } else { 1.0 };
                            ctx.with_opacity(source_opacity, |ctx| {
                                match &row.editor {
                                    Some(editor) => {
                                        paint_entry(ctx, theme, &om, &FormEntry { label: "", detail: "", ..row.entry }, cell, state, Trailing::Reserve(reserve), None);
                                        let input = Rect::new(cell.x + om.pad, cell.y + (cell.height - m.control) * 0.5, (cell.width - om.pad * 2.0 - reserve).max(m.control), m.control);
                                        paint_field(ctx, theme, binding, FormField { item: editor.id, field: editor.field, name: row.entry.label, invalid: editor.invalid, readout: None }, FieldSlot { placeholder: "", rect: input, enabled: true, class: m.input(), frame: None });
                                    }
                                    None => paint_entry(ctx, theme, &om, &row.entry, cell, state, Trailing::Reserve(reserve), None),
                                }
                            });
                            let mut right = cell.max_x() - om.pad;
                            let mut slot = |width: f32| {
                                right -= width;
                                let r = Rect::new(right, cell.y + (cell.height - m.control) * 0.5, width, m.control);
                                right -= slot_gap;
                                r
                            };
                            if row.grip {
                                let r = slot(grip_width);
                                paint_bound_reorder_grip(ctx, theme, binding, part(FormTarget::Grip(index)), r, row.entry.label, drag.is_some(), true);
                            }
                            if let Some(toggle) = &row.toggle {
                                let r = slot(m.control);
                                let state = bind_control(ctx, binding, part(FormTarget::Toggle(index)), r, toggle.enabled, MountedFocus::Button, |r| {
                                    let role = if toggle.on.is_some() { Role::Switch } else { Role::Button };
                                    let mut node = labeled_node(role, "", toggle.label, Some(r));
                                    if let Some(on) = toggle.on { node.set_toggled(toggled(on)); }
                                    node
                                });
                                Button::new(CapyButton::Ghost, r).icon(toggle.icon).state(state.with(Interaction::SELECTED, toggle.on == Some(true))).paint(ctx, theme);
                            }
                            if let Some((label, enabled)) = row.action {
                                let r = slot(action_width);
                                let state = bind_control(ctx, binding, part(FormTarget::Action(index)), r, enabled, MountedFocus::Button, |r| {
                                    let mut node = labeled_node(Role::Button, "", label, Some(r));
                                    set_click_enabled(&mut node, enabled);
                                    node
                                });
                                Button::new(m.action(), r).label(label).state(state).paint(ctx, theme);
                            }
                        });
                        states.push(state);
                    }
                    if let Some((drag, row, cell, state)) = drag.and_then(|drag| Some((drag, rows.get(drag.from)?, cells.get(drag.from)?, *states.get(drag.from)?))) {
                        let edge = cells.get(drag.to).map_or(area.y + area.height, |cell| cell.y);
                        ctx.declare(Rect::new(area.x, edge - 1.0, area.width, 2.0)).fill(c.accent).finish();
                        let ghost = cell.translate(drag.offset[0], drag.offset[1]);
                        ctk::PickupGhost { rect: ghost, removing: false }.paint(ctx, theme, |ctx, rect| {
                            paint_entry(ctx, theme, &om, &row.entry, rect, state, Trailing::Reserve(0.0), None);
                        });
                    }
                }
                FormBlock::Chips { id, entries } => paint_chips(ctx, theme, &m, binding, *id, (area, 0.0), cell_visible, m.chips(ctx, theme, entries, area.width)),
                FormBlock::Strip { id, entries } => {
                    let mut cells = m.chips(ctx, theme, entries, f32::INFINITY);
                    let pill_h = cells.first().map_or(0.0, |(cell, _)| cell.height);
                    let strip_h = if cells.is_empty() { 0.0 } else { m.f.chip_strip_height.max(pill_h) };
                    let offset_y = ((strip_h - pill_h) * 0.5).round().max(0.0);
                    if offset_y > 0.0 {
                        for (cell, _) in &mut cells { cell.y += offset_y; }
                    }
                    let content = cells.last().map_or(0.0, |(cell, _)| cell.max_x());
                    let row = Rect::new(area.x, area.y, area.width, strip_h);
                    let selected = cells.iter().find(|(_, entry)| entry.selected).map(|(cell, _)| (cell.x - pill_h, cell.width + 2.0 * pill_h));
                    match binding.strip.as_mut().map(|begin| begin(ctx, row, content, selected)) {
                        Some(scroll) => {
                            paint_chips(ctx, theme, &m, binding, *id, (area, strip_h), Rect::ZERO, cells);
                            ctx.end_scroll(scroll);
                        }
                        None => ctx.with_clip(row, Radii::ZERO, |ctx| paint_chips(ctx, theme, &m, binding, *id, (area, strip_h), Rect::ZERO, cells)),
                    }
                }
                FormBlock::Tiles { id, entries, size: TileSize::Icon } => {
                    for ((index, entry), cell) in entries.iter().enumerate().zip(m.icon_tiles(area, entries.len())) {
                        paint_visible(ctx, binding, cell, cell_visible, |ctx, binding| {
                            let state = bind_control(ctx, binding, FormPart { item: *id, target: FormTarget::Option(index) }, cell, entry.enabled,
                                MountedFocus::Button, |r| choice_node(Role::RadioButton, entry, r));
                            Button::new(CapyButton::ImageChoice, cell).state(state.with(Interaction::SELECTED, entry.selected)).paint(ctx, theme);
                            if let Some(icon) = entry.icon {
                                let size = m.f.icon_tile[1];
                                let r = Rect::new(cell.x + (cell.width - size) * 0.5, cell.y + (cell.height - size) * 0.5, size, size);
                                let ink = if entry.enabled { m.ink } else { m.muted };
                                ctx.declare(r).icon_id(ctk_scene::IconId::intern(icon), ink, Some(size)).finish();
                            }
                        });
                    }
                }
                FormBlock::Library(library) => paint_library(ctx, theme, &m, library, area, binding),
                FormBlock::Well { id, entries, orders, multi_select, closed, wide, more } => {
                    let max_cols = closed.map(|[_, cols]| cols);
                    let [shown, chosen] = m.well_split(area.width, entries, *closed, *wide);
                    let cells: Vec<_> = m.well_tiles(area, shown + usize::from(chosen > 0), max_cols, *wide).collect();
                    ctx.hit(area, (binding.bind)(FormPart { item: *id, target: FormTarget::Row }, "").0);
                    let badge_style = TypeStyle { weight: 600.0, ..m.detail };
                    for ((index, entry), cell) in entries.iter().enumerate().zip(cells.iter().copied()).take(shown) {
                        paint_visible(ctx, binding, cell, cell_visible, |ctx, binding| {
                            let is_action = entry.action;
                            if entry.image.is_none()
                                && let Some(key) = entry.image_key
                                && let Some(missing) = binding.missing_images.as_deref_mut()
                            {
                                missing.push(key);
                            }
                            let state = bind_tipped_control(ctx, binding, FormPart { item: *id, target: FormTarget::Option(index) }, cell, entry.enabled,
                                MountedFocus::Button, entry.label, |r| {
                                    if is_action {
                                        labeled_node(Role::Button, "", entry.label, Some(r))
                                    } else if *multi_select {
                                        let mut node = check_node(entry, r);
                                        node.set_selected(entry.selected);
                                        node
                                    } else {
                                        choice_node(Role::RadioButton, entry, r)
                                    }
                                });
                            let paint_tile_cell = |ctx: &mut PaintCtx<'_, LocalHit, O>| {
                                let ring = if !is_action && (entry.selected || state.is_focus_visible()) { Border::new(c.accent, m.f.tile_ring) } else { Border::NONE };
                                let fill = ctk::ButtonCatalog::button_style(theme, CapyButton::Standard, ctx.tone, state).fill;
                                ctx.declare(cell).radii(Radii::uniform(m.f.well_radius)).fill(fill).border(ring).finish();
                                let fade = |ink: Color| if entry.enabled { ink } else { ink.with_alpha(ink.0[3] * m.f.disabled_opacity) };
                                if let Some(icon) = entry.icon.filter(|_| entry.image.is_none()) {
                                    let size = theme.metrics.icon.md;
                                    let r = Rect::new(cell.x + ((cell.width - size) * 0.5).round(), cell.y + ((cell.height - size) * 0.5).round(), size, size);
                                    ctx.declare(r).icon_id(ctk_scene::IconId::intern(icon), fade(m.ink), Some(size)).finish();
                                } else if let Some(texture) = entry.image {
                                    let image = cell.inset(ctk_scene::Edges::all(m.f.well_tile[2]));
                                    let ink = if entry.mask { c.brush_ink } else { Color::WHITE };
                                    ctx.declare(image).radii(Radii::uniform(theme.metrics.radius.xs)).image(texture, [0.0, 0.0, 1.0, 1.0], fade(ink)).finish();
                                    if let Some(icon) = entry.icon {
                                        let size = theme.metrics.icon.sm;
                                        let badge = Rect::new(image.x, image.max_y() - size, size, size);
                                        ctx.declare(badge).radii(Radii::uniform(theme.metrics.radius.xs)).fill(c.panel_opaque).finish();
                                        ctx.declare(badge).icon_id(ctk_scene::IconId::intern(icon), fade(m.ink), Some(size)).finish();
                                    }
                                }
                                if let Some(order) = orders.get(index).copied().flatten() {
                                    let label = (order + 1).to_string();
                                    let [my, mx] = m.f.tip_order_margin;
                                    let tw = ctx.measure_text(&label, badge_style, None).width.ceil();
                                    let bw = (tw + 6.0).max(16.0);
                                    let bh = badge_style.line_height.max(14.0);
                                    let badge = Rect::new(cell.max_x() - bw - mx, cell.y + my, bw, bh);
                                    ctx.declare(badge).radii(Radii::uniform(bh * 0.5)).fill(c.accent).finish();
                                    ctx.declare(badge).text(label.as_str(), badge_style, Color::WHITE, TextAlign::Center).max_lines(Some(1)).finish();
                                }
                            };
                            if binding.top_fade {
                                with_scroll_top_fade(ctx, cell, binding.clip, ctx.scroll_y(), paint_tile_cell);
                            } else {
                                paint_tile_cell(ctx);
                            }
                        });
                    }
                    if chosen > 0 && let Some(&cell) = cells.last() {
                        paint_visible(ctx, binding, cell, cell_visible, |ctx, binding| {
                            let state = bind_tipped_control(ctx, binding, FormPart { item: *id, target: FormTarget::Activate }, cell, true,
                                MountedFocus::Button, more, |r| labeled_node(Role::Button, "", *more, Some(r)));
                            Button::new(CapyButton::Standard, cell).state(state).paint(ctx, theme);
                            paint_menu_label(ctx, theme, &chosen.to_string(), cell, state);
                        });
                    }
                }
                FormBlock::Tiles { id, entries, size } => {
                    let grid = m.tile_grid(area.width, size.min_width());
                    for (index, entry) in entries.iter().enumerate() {
                        let cell = grid.cell(area.width, index).translate(area.x, area.y);
                        paint_visible(ctx, binding, cell, cell_visible, |ctx, binding| {
                            if entry.image.is_none()
                                && let Some(key) = entry.image_key
                                && let Some(missing) = binding.missing_images.as_deref_mut()
                            {
                                missing.push(key);
                            }
                            let state = bind_control(ctx, binding, FormPart { item: *id, target: FormTarget::Option(index) }, cell, entry.enabled,
                                MountedFocus::Button, |r| choice_node(Role::RadioButton, entry, r));
                            paint_tile(ctx, theme, &m, entry, cell, state, *size);
                        });
                    }
                }
                FormBlock::Comparison { labels, textures, aspect } => {
                    for (index, cell) in m.comparison_cells(area.width).into_iter().enumerate() {
                        let cell = cell.translate(area.x, area.y);
                        let label = Rect::new(cell.x, cell.y, cell.width, m.label.line_height);
                        ctx.declare(label).text(labels[index], m.label, m.ink, TextAlign::Center).max_lines(Some(1)).finish();
                        let stage = Rect::new(cell.x, label.max_y() + layer_ui::color_comparison::LABEL_GAP as f32, cell.width, layer_ui::comparison_layout(area.width).height);
                        if let Some(textures) = textures { paint_stage(ctx, theme, stage, Some(textures[index]), *aspect); }
                    }
                }
                FormBlock::Swatches { id, chips, add, layout, editor } => {
                    let inline = *layout != SwatchLayout::Grid;
                    let suffix = slot.suffix;
                    let mut area = area;
                    if let Some(editor) = editor {
                        let width = m.swatch_editor(ctx);
                        let reveal = ctx.current_value(swatch_reveal_key(id), 1.0);
                        let (shown, rect) = if suffix {
                            let shown = Rect::new(area.x, area.y + ((area.height - m.f.field_height) * 0.5).round(), width * reveal, m.f.field_height);
                            area = Rect::new(shown.max_x() + m.f.swatch_gap * reveal, area.y, area.width - (width + m.f.swatch_gap) * reveal, area.height);
                            (shown, Rect::new(shown.max_x() - width, shown.y, width, shown.height))
                        } else {
                            area.height -= (m.f.field_height + m.f.swatch_gap) * reveal;
                            let shown = Rect::new(area.x + ((area.width - width) * 0.5).floor(), area.y + m.swatch_height(area.width, chips.len()) + m.f.swatch_gap * reveal, width, m.f.field_height * reveal);
                            (shown, Rect::new(shown.x, shown.max_y() - m.f.field_height, width, m.f.field_height))
                        };
                        let FormField { item, field, name, invalid, readout } = editor.field;
                        ctx.with_clip(shown, Radii::ZERO, |ctx| paint_field(ctx, theme, binding, FormField { item, field, name, invalid, readout },
                            FieldSlot { placeholder: editor.placeholder, rect, enabled: true, class: m.input(), frame: None }));
                    }
                    let size = if suffix { m.f.swatch_size[0] } else { m.f.swatch_size[1] };
                    let columns = if suffix { chips.len().max(1) } else { m.swatch_columns(area.width) };
                    for (index, chip) in chips.iter().enumerate() {
                        let cell = if inline {
                            let (row, column) = (index / columns, index % columns);
                            let shown = (chips.len() - row * columns).min(columns);
                            let left = area.x + ((area.width - m.swatch_row(shown, size)) * 0.5).floor();
                            let top = if suffix { area.y + ((area.height - size) * 0.5).round() } else { area.y + row as f32 * (size + m.f.swatch_gap) };
                            Rect::new(left + column as f32 * (size + m.f.swatch_gap), top, size, size)
                        } else { m.chip(area, index) };
                        paint_visible(ctx, binding, cell, cell_visible, |ctx, binding| {
                            let state = bind_control(ctx, binding, FormPart { item: *id, target: FormTarget::Option(index) }, cell, true, MountedFocus::Button, |r| {
                                let mut node = labeled_node(Role::Button, "", chip.label, Some(r));
                                node.set_selected(chip.selected);
                                node
                            });
                            paint_chip(ctx, theme, chip, cell, state, *layout);
                        });
                    }
                    if let Some((label, enabled)) = add {
                        let cell = m.chip(area, chips.len());
                        paint_visible(ctx, binding, cell, cell_visible, |ctx, binding| {
                            let state = bind_control(ctx, binding, FormPart { item: *id, target: FormTarget::Activate }, cell, *enabled, MountedFocus::Button,
                                |r| labeled_node(Role::Button, "", *label, Some(r)));
                            Button::new(CapyButton::Standard, cell).icon("list-add-symbolic").state(state).paint(ctx, theme);
                        });
                    }
                }
                FormBlock::Curve { id, curve, square, readouts, reset } => {
                    let (plot, show_y_axis) = if m.brush_column && *square {
                        let side = (area.width - BRUSH_CURVE_Y_AXIS - BRUSH_CURVE_Y_GAP).clamp(64.0, BRUSH_CURVE_SIZE);
                        (Rect::new(area.x + BRUSH_CURVE_Y_AXIS + BRUSH_CURVE_Y_GAP, area.y, side, side), true)
                    } else {
                        let height = curve.height(area.width, *square);
                        let width = if *square { height } else { area.width };
                        (Rect::new(area.x + (area.width - width) * 0.5, area.y, width, height), false)
                    };
                    if show_y_axis {
                        let y_axis = &curve.view.controls.axes[1];
                        let y_col = Rect::new(area.x, plot.y, BRUSH_CURVE_Y_AXIS, plot.height);
                        ctx.declare(Rect::new(y_col.x, y_col.y, y_col.width, m.detail.line_height))
                            .text(y_axis.maximum.as_str(), m.detail, m.muted, TextAlign::End).max_lines(Some(1)).finish();
                        ctx.declare(Rect::new(y_col.x, y_col.max_y() - m.detail.line_height, y_col.width, m.detail.line_height))
                            .text(y_axis.minimum.as_str(), m.detail, m.muted, TextAlign::End).max_lines(Some(1)).finish();
                        let label_w = ctx.measure_text(&y_axis.label, m.detail, None).width.ceil().min(plot.height);
                        let cx = y_col.x + y_col.width * 0.5;
                        let cy = y_col.y + y_col.height * 0.5;
                        ctx.declare(Rect::new(cx - label_w * 0.5, cy - m.detail.line_height * 0.5, label_w, m.detail.line_height))
                            .text(y_axis.label.as_str(), m.detail, m.muted, TextAlign::Center).atlas_rotation(-90.0).max_lines(Some(1)).finish();
                    }
                    curve.paint(ctx, theme, plot);
                    bind_tipped_control(ctx, binding, FormPart { item: *id, target: FormTarget::Surface }, plot, !curve.disabled, MountedFocus::Button, &curve.view.controls.help,
                        |r| labeled_node(Role::Canvas, "", &curve.view.controls.help, Some(r)));
                    let axis = &curve.view.controls.axes[0];
                    let row = if show_y_axis {
                        Rect::new(plot.x, plot.max_y() + m.gap, plot.width, m.detail.line_height)
                    } else {
                        Rect::new(plot.x, plot.max_y() + m.gap, plot.width, m.control)
                    };
                    let text = Rect::new(row.x, row.y + (row.height - m.detail.line_height) * 0.5, row.width, m.detail.line_height);
                    let [low, title, high] = [&axis.minimum, &axis.label, &axis.maximum].map(|label| ctx.measure_text(label, m.detail, None).width.ceil());
                    let (first, last) = (text.x + low + m.gap, text.max_x() - high - m.gap - title);
                    let centered = text.x + (text.width - title) * 0.5;
                    let title = Rect { x: if (first..=last).contains(&centered) { centered } else { (first + last) * 0.5 }, width: if first <= last { title } else { 0. }, ..text };
                    for (rect, label, align) in [(text, &axis.minimum, TextAlign::Start), (title, &axis.label, TextAlign::Center), (text, &axis.maximum, TextAlign::End)] {
                        if rect.width > 0. { ctx.declare(rect).text(label.as_str(), m.detail, m.muted, align).max_lines(Some(1)).finish(); }
                    }
                    if curve.view.modified {
                        let size = m.f.circular_button;
                        let button = Rect::new(plot.max_x() - size, plot.max_y() - size, size, size);
                        let state = bind_tipped_control(ctx, binding, FormPart { item: *id, target: FormTarget::Activate }, button, !curve.disabled, MountedFocus::Button, reset,
                            |r| labeled_node(Role::Button, "", *reset, Some(r)));
                        Button::new(CapyButton::Ghost, button).circle().icon("layer-reset-symbolic").state(state).paint(ctx, theme);
                    }
                    if let Some(fields) = readouts {
                        let width = (row.width - m.gap) * 0.5;
                        for (index, field) in fields.iter().enumerate() {
                            let input = Rect::new(row.x + index as f32 * (width + m.gap), row.max_y() + m.gap, width, m.control);
                            paint_field(ctx, theme, binding, FormField { item: field.item, field: field.field, name: field.name, invalid: field.invalid, readout: None }, FieldSlot { placeholder: field.name, rect: input, enabled: !curve.disabled, class: m.input(), frame: None });
                        }
                    }
                }
                FormBlock::Picker { id, stage } => if let Some(picker) = ColorPanelStage::bare(area, stage.hdr_range.is_some()) {
                    let ev = stage.hdr_range.map_or(0.0, |_| stage.colors.hdr_intensity());
                    picker.paint_picker(ctx, theme, stage.colors, stage.headroom, ev, stage.hdr_range, super::charts::ColorWheelHold { key: 0, hold: None });
                    let surface = Rect::new(area.x, area.y, area.width, area.height - m.gap);
                    bind_control(ctx, binding, FormPart { item: *id, target: FormTarget::Surface }, surface, true, MountedFocus::Button,
                        |r| labeled_node(Role::ColorWell, "", stage.label, Some(r)));
                }
                FormBlock::Image { texture, aspect } => paint_stage(ctx, theme, area, *texture, *aspect),
                FormBlock::Document { text, .. } => {
                    if let Some((card_rect, card_radii)) = clip_card_to_viewport(area, visible, m.f.list_radius) {
                        ctx.declare(card_rect)
                            .radii(card_radii)
                            .fill(c.card)
                            .border(Border::new(c.card_shade, theme.metrics.border.thin))
                            .finish();
                    }
                    if let Some(doc) = text {
                        doc.paint(ctx, area, visible, m.f.row_pad, m.detail, m.fg);
                    }
                }
            };
            if !block_visible {
                paint_offscreen(ctx, binding, paint_block);
            } else if fade_alpha < 0.999 {
                ctx.with_opacity(fade_alpha, |ctx| paint_block(ctx, binding));
            } else {
                paint_block(ctx, binding);
            }
            if let Some(row) = row { row.end(ctx); }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_inline<O: Copy + Eq + Hash>(&self, ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, m: &Metrics, cells: &[FormCell<'_, I>], spacing: CellSpacing, area: Rect,
        binding: &mut FormBinding<'_, O, I>) {
        let (rects, _) = self.inline_cells(ctx, theme, m, cells, spacing, area.width);
        for (cell, rect) in cells.iter().zip(rects) {
            let rect = rect.translate(area.x, area.y);
            let ink = if cell.row.enabled { m.fg } else { m.off };
            let control = match cell.caption {
                Caption::Hidden => {
                    let height = self.cell_height(ctx, m, cell, rect.width).min(rect.height);
                    Rect::new(rect.x, rect.y + ((rect.height - height) * 0.5).round(), rect.width, height)
                }
                Caption::Before | Caption::Indented => {
                    let width = ctx.measure_text(cell.row.label, m.label, None).width.ceil();
                    let label = Rect::new(rect.x + cell.caption.indent(m), rect.y + ((rect.height - m.label.line_height) * 0.5).round(), width, m.label.line_height);
                    ctx.declare(label).text(cell.row.label, m.label, ink, TextAlign::Start).max_lines(Some(1)).finish();
                    Rect::new(label.max_x() + m.f.caption_gap, rect.y, (rect.max_x() - label.max_x() - m.f.caption_gap).max(0.0), rect.height)
                }
                Caption::Above => {
                    let caption = Rect::new(rect.x, rect.y, rect.width, m.detail.line_height);
                    ctx.declare(caption).text(cell.row.label, m.detail, if cell.row.enabled { m.dim } else { m.off }, TextAlign::Start)
                        .text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
                    let top = caption.max_y() + m.f.subtitle_gap;
                    Rect::new(rect.x, top, rect.width, (rect.max_y() - top).max(0.0))
                }
            };
            self.paint_control(ctx, theme, &Self::cell_metrics(m, cell), &cell.row, control, control, Radii::ZERO, binding);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_row<O: Copy + Eq + Hash>(
        &self, ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, m: &Metrics, row: &FormRow<'_, I>, reset: Option<&str>, area: Rect, radii: Radii,
        binding: &mut FormBinding<'_, O, I>, beside_suffix: bool,
    ) {
        let pad = if m.boxed { m.f.row_pad[0] } else { 0.0 };
        if m.boxed && row.enabled { ctx.hit(area, (binding.bind)(FormPart { item: row.id, target: FormTarget::Row }, "").0); }
        let inner = Rect::new(area.x + pad, area.y, area.width - pad * 2.0, area.height);
        let stacked_actions = self.actions_stack(ctx, theme, m, row, inner.width);
        let stacked = m.stacked(&row.control) || stacked_actions;
        let label_natural = ctx.measure_text(row.label, m.label, None).width.ceil();
        let control_width = if stacked { inner.width } else { self.control_width(ctx, theme, m, row, inner.width) };
        let spacing = if control_width > 0.0 { m.f.row_spacing } else { 0.0 };
        let warning_badge = matches!(row.control, FormControl::ExpanderDetail { warning: true, .. });
        let warning_prefix = if warning_badge { 14.0 + theme.metrics.spacing.xs + 2.0 } else { 0.0 };
        let label_width = if stacked { inner.width } else { (inner.width - control_width - spacing - warning_prefix).max(0.0) };
        let wraps = Self::wraps_label(&row.control) && !row.label.is_empty();
        let label_height = if wraps {
            ctx.measure_text(row.label, m.label, Some(label_width)).height.max(m.label.line_height)
        } else {
            m.label.line_height
        };
        let text_ink = if !row.enabled { m.off } else if matches!(row.control, FormControl::Status { problem: true, .. }) { theme.palette.destructive } else { m.fg };
        let subtitle = if m.brush_column { "" } else { row.subtitle() };
        let description = (!subtitle.is_empty()).then(|| ctx.measure_text(subtitle, m.subtitle, Some(label_width)).height);
        let text_height = label_height + description.map_or(0.0, |h| m.f.subtitle_gap + h);
        let number = matches!(row.control, FormControl::Number { .. });
        let header = area.y + m.f.number_pad[0];
        let top = if m.brush_column {
            if stacked { area.y } else { area.y + ((area.height - text_height) * 0.5).round() }
        } else if stacked_actions {
            area.y + if m.boxed { m.f.row_pad[1] } else { 0.0 }
        } else if m.panel { area.y + m.gap } else if stacked { area.y } else if number { header + ((text_height.max(m.f.field_height) - text_height) * 0.5).round() }
            else if beside_suffix { area.y + m.f.image_row_top } else { area.y + ((area.height - text_height) * 0.5).round() };
        let label = Rect::new(inner.x + warning_prefix, top, label_width, label_height);
        if warning_badge {
            let c = &theme.palette;
            let badge_sz = 14.0_f32;
            let badge = Rect::new(inner.x, top + ((m.label.line_height - badge_sz) * 0.5).round(), badge_sz, badge_sz);
            let badge_ink = if c.dark { c.panel_opaque } else { c.accent_fg };
            ctx.declare(badge).fill(c.warning).circle().finish();
            ctx.declare(badge).text("!", TypeStyle { size: 10.0, line_height: 10.0, weight: 700.0 }, badge_ink, TextAlign::Center).finish();
        }
        if let FormControl::Opener { open, .. } = row.control {
            let height = m.control.min(area.height);
            let button = Rect::new(label.x - BRUSH_MORE_PAD, area.y + (area.height - height) * 0.5, label_natural.min(label.width) + BRUSH_MORE_PAD * 2.0, height);
            let part = FormPart { item: row.id, target: FormTarget::Activate };
            let state = ctx.with_steer(row.steer(), |ctx| bind_tipped_control(ctx, binding, part, button, row.enabled, MountedFocus::Button, row.description, |r| {
                let mut node = labeled_node(Role::Button, "", row.label, Some(r));
                node.set_has_popup(accesskit::HasPopup::Dialog);
                node.set_expanded(open);
                node
            }));
            paint_text_button_background(ctx, theme, button, state);
        }
        if wraps {
            ctx.declare(label).text(row.label, m.label, text_ink, TextAlign::Start).max_lines(None).finish();
        } else {
            ctx.declare(label).text(row.label, m.label, text_ink, TextAlign::Start).text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
        }
        if reset.is_some() && row.enabled && row.steer().is_none() {
            let text = label_natural.min(label_width);
            ctx.hit(Rect::new(label.x, label.y, text, label.height), (binding.bind)(FormPart { item: row.id, target: FormTarget::Label }, "").0);
        }
        if let Some(height) = description {
            let below = Rect::new(inner.x, label.max_y() + m.f.subtitle_gap, label_width, height);
            ctx.declare(below).text(subtitle, m.subtitle, m.dim, TextAlign::Start).max_lines(None).finish();
        }
        let control = if stacked_actions {
            let h = m.control_height(&row.control);
            Rect::new(inner.x, label.max_y() + m.gap, inner.width, h)
        } else if stacked {
            let gap = if m.brush_column { BRUSH_SEGMENT_GAP } else { 0.0 };
            Rect::new(inner.x, label.max_y() + gap, inner.width, (area.max_y() - label.max_y() - gap).max(0.0))
        } else if number {
            Rect::new(inner.max_x() - control_width, header + ((text_height.max(m.f.field_height) - m.f.field_height) * 0.5).round(), control_width, m.f.field_height)
        } else {
            let control_height = m.inline_control_height(&row.control);
            let x = if m.brush_column && row.label.is_empty() && matches!(row.control, FormControl::Menu(_) | FormControl::Action(_)) {
                inner.x
            } else {
                inner.max_x() - control_width
            };
            let y = if m.panel && row.label.is_empty() && matches!(row.control, FormControl::Field { .. }) {
                area.y
            } else {
                area.y + ((area.height - control_height) * 0.5).round()
            };
            Rect::new(x, y, control_width, control_height)
        };
        self.paint_control(ctx, theme, m, row, control, area, radii, binding);
        if let Some(tooltip) = reset {
            let side = m.f.change_button;
            let (x, y) = ((label.x + label_natural + m.gap).min(label.max_x() - side), label.y + (label.height - side) * 0.5);
            let target = Rect::new(x, y, side, side);
            let state = bind_tipped_control(ctx, binding, FormPart { item: row.id, target: FormTarget::Reset }, target, row.enabled, MountedFocus::Button, tooltip,
                |r| labeled_node(Role::Button, "", tooltip, Some(r)));
            super::controls::paint_reset_dot(ctx, theme, target, state);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_control<O: Copy + Eq + Hash>(&self, ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, m: &Metrics, row: &FormRow<'_, I>,
        control: Rect, area: Rect, radii: Radii, binding: &mut FormBinding<'_, O, I>) {
        let text_ink = if row.enabled { m.fg } else { m.off };
        let part = |target| FormPart { item: row.id, target };
        let named = |role: Role, r: Rect| labeled_node(role, "", row.label, Some(r));
        match &row.control {
            FormControl::Switch(on) => {
                let state = bind_control(ctx, binding, part(FormTarget::Activate), control, row.enabled, MountedFocus::Button, |r| {
                    let mut node = named(Role::Switch, r);
                    node.set_toggled(toggled(*on));
                    node
                });
                let (class, switch) = if m.panel {
                    let size = [theme.metrics.prop_toggle_width, theme.metrics.prop_toggle_height];
                    (if m.brush_column { CapyToggle::Editor } else { CapyToggle::Panel }, Rect::new(control.max_x() - size[0], control.y + ((control.height - size[1]) * 0.5).round(), size[0], size[1]))
                } else { (CapyToggle::Row, control) };
                ToggleSwitch { class, rect: switch, on: *on, state }.paint(ctx, theme);
            }
            FormControl::Options(options) => {
                if m.brush_column {
                    let mut widths: Vec<f32> = options.iter().map(|o| {
                        let text = if matches!(o.face, OptionFace::Picture(_)) { theme.metrics.typography.header } else { m.label };
                        let tw = ctx.measure_text(o.label, text, None).width.ceil();
                        option_width(o, tw + BRUSH_SEGMENT_PAD_X * 2.0, m.control, theme)
                    }).collect();
                    let sum: f32 = widths.iter().sum();
                    let roomy = sum <= control.width;
                    if !roomy && sum > 0.0 {
                        let scale = control.width / sum;
                        for w in &mut widths { *w = (*w * scale).max(16.0); }
                    }
                    let total: f32 = widths.iter().sum();
                    let seg_rect = Rect::new(control.x, control.y, total.min(control.width), m.control.min(control.height));
                    ctx.declare(seg_rect).radii(Radii::uniform(theme.metrics.radius.control)).fill(theme.palette.native_control_fill).finish();
                    let mut items = Vec::with_capacity(options.len());
                    let mut x = seg_rect.x;
                    for (index, (option, &w)) in options.iter().zip(&widths).enumerate() {
                        let cell = Rect::new(x, seg_rect.y, w, seg_rect.height);
                        x += w;
                        let tip = if option.face.labeled() { "" } else { option.label };
                        if row.enabled && !option.enabled { ctx.hit(cell, (binding.bind)(part(FormTarget::Option(index)), tip).0); }
                        let state = bind_tipped_control(ctx, binding, part(FormTarget::Option(index)), cell, row.enabled && option.enabled, MountedFocus::Button, tip, |r| {
                            let mut node = labeled_node(Role::RadioButton, "", option.label, Some(r));
                            node.set_toggled(toggled(option.selected));
                            node
                        });
                        let picture = if let OptionFace::Picture(picture) = option.face && roomy { Some(picture) } else { None };
                        if let Some(FormPicture { key, texture: None, .. }) = picture && let Some(missing) = binding.missing_images.as_deref_mut() { missing.push(key); }
                        items.push(SegmentedItem { label: (option.face.labeled() && picture.is_none()).then_some(option.label), icon: option.face.icon(), selected: option.selected, state });
                    }
                    SegmentedControl { class: CapySegmented::Linked, rect: seg_rect, items: &items }
                        .paint_widths(ctx, theme, SegmentedOptions { linked: true, vertical: false }, &widths, |index, cell, ctx| {
                            let (OptionFace::Picture(picture), None) = (options[index].face, items[index].label) else { return };
                            let style = ctk::SegmentedCatalog::segmented_style(theme, CapySegmented::Linked, ctx.tone, items[index].state.with(ctk::Interaction::SELECTED, items[index].selected));
                            let text = Rect::new(cell.x + BRUSH_SEGMENT_PAD_X, cell.y + (cell.height - style.text.line_height) * 0.5, cell.width - BRUSH_SEGMENT_PAD_X * 2.0, style.text.line_height);
                            paint_pictured_label(ctx, &picture, options[index].label, cell, text, style.text, style.text_color);
                        });
                } else {
                    let (control, class) = if m.boxed || m.panel { (control, CapySegmented::Linked) } else {
                        (Rect::new(control.x, control.y + ((control.height - m.f.field_height) * 0.5).round(), control.width, m.f.field_height), CapySegmented::Well)
                    };
                    let layout = SegmentedOptions { linked: class != CapySegmented::Well, vertical: false };
                    let bound: Vec<_> = options.iter().enumerate().map(|(index, option)| {
                        let bound = (binding.bind)(part(FormTarget::Option(index)), if option.face.labeled() { "" } else { option.label });
                        let state = bound_state(ctx, binding, bound, row.enabled && option.enabled);
                        (bound, SegmentedItem { label: option.face.labeled().then_some(option.label), icon: option.face.icon(), selected: option.selected, state })
                    }).collect();
                    let items: Vec<_> = bound.iter().map(|(_, item)| *item).collect();
                    let segmented = SegmentedControl { class, rect: control, items: &items };
                    let widths = segmented.fitted_widths(ctx, theme, layout.linked);
                    let rects = segmented.item_rects(ctx, theme, layout, Some(&widths));
                    for (index, (option, (bound, _))) in options.iter().zip(&bound).enumerate() {
                        let left = if index == 0 { control.x } else { (rects[index - 1].max_x() + rects[index].x) * 0.5 };
                        let right = rects.get(index + 1).map_or(control.max_x(), |next| (rects[index].max_x() + next.x) * 0.5);
                        mount_bound(ctx, binding, *bound, Rect::new(left, control.y, right - left, control.height), row.enabled && option.enabled, MountedFocus::Button, |r| {
                            let mut node = labeled_node(Role::RadioButton, "", option.label, Some(r));
                            node.set_toggled(toggled(option.selected));
                            node
                        });
                    }
                    segmented.paint_widths(ctx, theme, layout, &widths, |_, _, _| {});
                }
            }
            FormControl::FlatMenu(value) => {
                let state = bind_control(ctx, binding, part(FormTarget::Activate), control, row.enabled, MountedFocus::Button, |r| {
                    let mut node = named(Role::ComboBox, r);
                    node.set_value(*value);
                    node.set_has_popup(accesskit::HasPopup::Menu);
                    node
                });
                let height = m.f.flat_menu_height;
                let button = Rect::new(control.x, control.y + ((control.height - height) * 0.5).round(), control.width, height);
                MenuButton { class: CapyMenuButton::Flat, rect: button, icon: None, label: value, state }.paint(ctx, theme);
            }
            FormControl::Menu(value) | FormControl::PictureMenu(value, _) if !m.boxed => {
                let state = bind_control(ctx, binding, part(FormTarget::Activate), control, row.enabled, MountedFocus::Button, |r| {
                    let mut node = named(Role::ComboBox, r);
                    node.set_value(*value);
                    node.set_has_popup(accesskit::HasPopup::Menu);
                    node
                });
                let height = if m.brush_column { m.control } else { m.f.field_height };
                let button = Rect::new(control.x, control.y + ((control.height - height) * 0.5).round(), control.width, height);
                let FormControl::PictureMenu(_, picture) = &row.control else {
                    MenuButton { class: m.menu(), rect: button, icon: None, label: value, state }.paint(ctx, theme);
                    return;
                };
                if picture.texture.is_none() && let Some(missing) = binding.missing_images.as_deref_mut() { missing.push(picture.key); }
                paint_picture_menu(ctx, theme, m.menu(), button, value, picture, state);
            }
            FormControl::Check(on) => {
                let state = bind_control(ctx, binding, part(FormTarget::Activate), control, row.enabled, MountedFocus::Button, |r| {
                    let mut node = named(Role::CheckBox, r);
                    node.set_toggled(toggled(*on));
                    node
                });
                let ((class, size), pad, gap) = (m.check(), m.check_pad(), m.check_gap());
                Checkbox { class, rect: Rect::new(control.x + pad, control.y, size, control.height), checked: *on, label: None, state }.paint(ctx, theme);
                let height = m.check_label_height(ctx, row.label, control.width);
                let text = Rect::new(control.x + pad + size + gap, control.y + ((control.height - height) * 0.5).round(), (control.width - pad * 2.0 - size - gap).max(0.0), height);
                ctx.declare(text).text(row.label, m.label, text_ink, TextAlign::Start).max_lines(None).finish();
            }
            FormControl::Menu(value) | FormControl::PictureMenu(value, _) | FormControl::MenuBelow(value) => {
                let shown = if matches!(row.control, FormControl::MenuBelow(_)) { "" } else { *value };
                let icon = theme.metrics.icon.md;
                let chevron = Rect::new(control.max_x() - icon, area.y + ((area.height - icon) * 0.5).round(), icon, icon);
                let text = Rect::new(control.x, area.y + ((area.height - m.label.line_height) * 0.5).round(), (chevron.x - m.f.suffix_gap - control.x).max(0.0), m.label.line_height);
                let value_x = text.max_x() - ctx.measure_text(shown, m.label, None).width.ceil().min(text.width);
                let dropdown = Rect::new(value_x, area.y, chevron.max_x() - value_x, area.height);
                if row.enabled { ctx.hit(dropdown, (binding.bind)(part(FormTarget::Value), "").0); }
                let state = bind_control(ctx, binding, part(FormTarget::Activate), area, row.enabled, MountedFocus::Button, |r| {
                    let mut node = named(Role::ComboBox, r);
                    node.set_value(*value);
                    node.set_has_popup(accesskit::HasPopup::Menu);
                    node
                });
                let tint = theme.state_tint(Color::TRANSPARENT, state, ROW_HOVER, ROW_PRESS);
                if tint.0[3] > 0.0 { ctx.declare(area).radii(radii).fill(tint).finish(); }
                ctx.declare(chevron).icon(theme.metrics.icons.dropdown_arrow, text_ink, Some(icon)).finish();
                ctx.declare(text).text(shown, m.label, text_ink, TextAlign::End).text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
            }
            FormControl::Detail { value, next } => {
                let state = bind_control(ctx, binding, part(FormTarget::Activate), area, row.enabled, MountedFocus::Button, |r| named(Role::Button, r));
                let tint = theme.state_tint(Color::TRANSPARENT, state, ROW_HOVER, ROW_PRESS);
                if tint.0[3] > 0.0 { ctx.declare(area).radii(radii).fill(tint).finish(); }
                let icon = theme.metrics.icon.md;
                let end = if *next {
                    ctx.declare(Rect::new(control.max_x() - icon, area.y + ((area.height - icon) * 0.5).round(), icon, icon))
                        .icon(theme.metrics.icons.submenu_arrow, text_ink, Some(icon)).finish();
                    control.max_x() - icon - m.f.suffix_gap
                } else { control.max_x() };
                let r = Rect::new(control.x, area.y + ((area.height - m.label.line_height) * 0.5).round(), (end - control.x).max(0.0), m.label.line_height);
                ctx.declare(r).text(*value, m.label, if row.enabled { m.dim } else { m.off }, TextAlign::End).max_lines(Some(1)).finish();
            }
            FormControl::Next => {
                let state = bind_control(ctx, binding, part(FormTarget::Activate), area, row.enabled, MountedFocus::Button, |r| named(Role::Button, r));
                let tint = theme.state_tint(Color::TRANSPARENT, state, ROW_HOVER, ROW_PRESS);
                if tint.0[3] > 0.0 { ctx.declare(area).radii(radii).fill(tint).finish(); }
                let size = control.width;
                ctx.declare(Rect::new(control.x, area.y + ((area.height - size) * 0.5).round(), size, size))
                    .icon(theme.metrics.icons.submenu_arrow, text_ink, Some(control.width)).finish();
            }
            FormControl::Expander(open) => {
                let state = bind_control(ctx, binding, part(FormTarget::Activate), area, row.enabled, MountedFocus::Button, |r| {
                    let mut node = labeled_node(Role::Button, "", row.label, Some(r));
                    node.set_expanded(*open);
                    node
                });
                let tint = theme.state_tint(Color::TRANSPARENT, state, ROW_HOVER, ROW_PRESS);
                if tint.0[3] > 0.0 { ctx.declare(area).radii(radii).fill(tint).finish(); }
                let size = control.width;
                let turn = ctx.transition_control_value("arrow", f32::from(u8::from(*open)), Some(theme.metrics.motion.rotation()));
                ctx.declare(Rect::new(control.x, area.y + ((area.height - size) * 0.5).round(), size, size))
                    .icon_id(ctk_scene::IconId::intern("layer-chevron-down-symbolic"), text_ink, Some(size))
                    .atlas_rotation(180. * turn).finish();
            }
            FormControl::ExpanderDetail { value, open, .. } => {
                let state = bind_control(ctx, binding, part(FormTarget::Activate), area, row.enabled, MountedFocus::Button, |r| {
                    let mut node = labeled_node(Role::Button, "", row.label, Some(r));
                    node.set_expanded(*open);
                    node
                });
                let tint = theme.state_tint(Color::TRANSPARENT, state, ROW_HOVER, ROW_PRESS);
                if tint.0[3] > 0.0 { ctx.declare(area).radii(radii).fill(tint).finish(); }
                let icon = theme.metrics.icon.md;
                let turn = ctx.transition_control_value("arrow", f32::from(u8::from(*open)), Some(theme.metrics.motion.rotation()));
                ctx.declare(Rect::new(control.max_x() - icon, area.y + ((area.height - icon) * 0.5).round(), icon, icon))
                    .icon_id(ctk_scene::IconId::intern("layer-chevron-down-symbolic"), if row.enabled { m.dim } else { m.off }, Some(icon))
                    .atlas_rotation(180. * turn).finish();
                if !value.is_empty() {
                    let end = control.max_x() - icon - m.f.suffix_gap;
                    let r = Rect::new(control.x, area.y + ((area.height - m.label.line_height) * 0.5).round(), (end - control.x).max(0.0), m.label.line_height);
                    ctx.declare(r).text(*value, m.label, if row.enabled { m.dim } else { m.off }, TextAlign::End).max_lines(Some(1)).finish();
                }
            }
            FormControl::Button { label, icon, destructive, tip } => {
                let state = bind_tipped_control(ctx, binding, part(FormTarget::Activate), area, row.enabled, MountedFocus::Button, tip,
                    |r| labeled_node(Role::Button, "", *label, Some(r)));
                let tint = theme.state_tint(Color::TRANSPARENT, state, ROW_HOVER, ROW_PRESS);
                if tint.0[3] > 0.0 || state.is_focus_visible() {
                    ctx.declare(area).radii(radii).fill(tint).focus_ring(theme.focus_ring(state)).finish();
                }
                let ink = if !row.enabled { m.off } else if *destructive { theme.palette.destructive } else { m.fg };
                let style = TypeStyle { weight: m.heading.weight, ..m.label };
                let _ = super::controls::paint_centered_icon_label(ctx, area, super::controls::CenteredIconLabel {
                    icon: *icon,
                    icon_size: theme.metrics.icon.md,
                    gap: m.f.suffix_gap,
                    label,
                    style,
                    ink,
                    pad_x: 0.0,
                    trailing_w: 0.0,
                    align_pixels: true,
                });
            }
            FormControl::Action(label) => {
                let state = bind_control(ctx, binding, part(FormTarget::Activate), control, row.enabled, MountedFocus::Button,
                    |r| labeled_node(Role::Button, "", *label, Some(r)));
                Button::new(if m.panel { CapyButton::Standard } else { m.action() }, control).label(label).state(state).paint(ctx, theme);
            }
            FormControl::Opener { .. } => {}
            FormControl::FlatAction(label) => {
                let state = bind_control(ctx, binding, part(FormTarget::Activate), control, row.enabled, MountedFocus::Button,
                    |r| labeled_node(Role::Button, "", *label, Some(r)));
                Button::new(CapyButton::Ghost, control).label(label).state(state).paint(ctx, theme);
            }
            FormControl::Accent(label) => {
                let state = bind_control(ctx, binding, part(FormTarget::Activate), control, row.enabled, MountedFocus::Button,
                    |r| labeled_node(Role::Button, "", *label, Some(r)));
                Button::new(CapyButton::Suggested, control).label(label).state(state).paint(ctx, theme);
            }
            FormControl::Icon { icon, label } => {
                let button = Rect::new(control.x, control.y + ((control.height - m.control) * 0.5).round(), m.control, m.control);
                let state = bind_tipped_control(ctx, binding, part(FormTarget::Activate), button, row.enabled, MountedFocus::Button, label,
                    |r| labeled_node(Role::Button, "", *label, Some(r)));
                let ink = super::charts::paint_flat_button_background(ctx, theme, button, state);
                let size = theme.metrics.icon.md;
                ctx.declare(Rect::new(button.x + (m.control - size) * 0.5, button.y + (m.control - size) * 0.5, size, size))
                    .icon_id(ctk_scene::IconId::intern(icon), ink, Some(size)).finish();
            }
            FormControl::Eyedropper(label) => {
                let [side, icon] = m.f.pick_button;
                let button = Rect::new(control.x, control.y + ((control.height - side) * 0.5).round(), side, side);
                let state = bind_tipped_control(ctx, binding, part(FormTarget::Activate), button, row.enabled, MountedFocus::Button, label,
                    |r| labeled_node(Role::Button, "", *label, Some(r)));
                Button::new(CapyButton::Raised, button).state(state).paint(ctx, theme);
                let ink = ctk::ButtonCatalog::button_style(theme, CapyButton::Raised, ctx.tone, state).icon_color;
                ctx.declare(Rect::new(button.x + (side - icon) * 0.5, button.y + (side - icon) * 0.5, icon, icon))
                    .icon_id(ctk_scene::IconId::intern("layer-eyedropper-symbolic"), ink, Some(icon)).finish();
            }
            FormControl::Actions(actions) => {
                if actions.iter().all(|a| a.text && a.icon.is_empty()) {
                    let mut widths: Vec<f32> = actions.iter().map(|a| {
                        let class = if a.flat { CapyButton::Ghost } else if m.boxed { CapyButton::PanelAction } else { m.raised() };
                        theme.button_natural_width(class, ctx.tone, |style| ctx.measure_text(a.label, style, None).width.ceil())
                    }).collect();
                    let gaps = m.gap * actions.len().saturating_sub(1) as f32;
                    let sum: f32 = widths.iter().sum::<f32>() + gaps;
                    if sum > control.width && sum > gaps {
                        let avail = (control.width - gaps).max(0.0);
                        let raw_sum: f32 = widths.iter().sum();
                        if raw_sum > 0.0 {
                            let scale = avail / raw_sum;
                            for w in &mut widths { *w = (*w * scale).floor().max(24.0); }
                        }
                    }
                    let mut x = control.x;
                    for (index, (action, w)) in actions.iter().zip(widths).enumerate() {
                        let cell = Rect::new(x, control.y, w, control.height);
                        x += w + m.gap;
                        let state = bind_control(ctx, binding, part(FormTarget::Option(index)), cell, row.enabled && action.enabled, MountedFocus::Button,
                            |r| labeled_node(Role::Button, "", action.label, Some(r)));
                        let class = if action.flat { CapyButton::Ghost } else if m.boxed { CapyButton::PanelAction } else { m.raised() };
                        Button::new(class, cell).label(action.label).state(state).paint(ctx, theme);
                    }
                } else {
                    let width = if actions.iter().any(|a| a.text) { (control.width - m.gap * actions.len().saturating_sub(1) as f32) / actions.len().max(1) as f32 } else { m.f.field_height };
                    for (index, action) in actions.iter().enumerate() {
                        let cell = Rect::new(control.x + index as f32 * (width + m.gap), control.y, width, control.height);
                        let state = bind_control(ctx, binding, part(FormTarget::Option(index)), cell, row.enabled && action.enabled, MountedFocus::Button,
                            |r| labeled_node(Role::Button, "", action.label, Some(r)));
                        let button = Button::new(if action.flat { CapyButton::Ghost } else { CapyButton::Standard }, cell).icon(action.icon).state(state);
                        if action.text { button.label(action.label) } else { button }.paint(ctx, theme);
                    }
                }
            }
            FormControl::Field { field, placeholder, steps: true, .. } if m.spin() => {
                let pill = Rect::new(control.x, control.y + ((control.height - m.f.field_height) * 0.5).round(), control.width, m.f.field_height);
                let entry = Rect::new(pill.x, pill.y, (pill.width - m.f.spin_button * 2.0).max(0.0), pill.height);
                paint_field(ctx, theme, binding, FormField { item: row.id, field: *field, name: row.label, invalid: false, readout: None }, FieldSlot { placeholder, rect: entry, enabled: row.enabled, class: CapyTextInput::Spin, frame: Some((m.input(), pill)) });
                for (index, (delta, icon)) in [(-1i8, "layer-minus-symbolic"), (1, "layer-plus-symbolic")].into_iter().enumerate() {
                    let r = Rect::new(entry.max_x() + index as f32 * m.f.spin_button, pill.y, m.f.spin_button, pill.height);
                    let state = bind_control(ctx, binding, part(FormTarget::Step(delta)), r, row.enabled, MountedFocus::Button,
                        |r| labeled_node(Role::Button, "", row.label, Some(r)));
                    Button::new(CapyButton::Ghost, r).icon(icon).state(state).paint(ctx, theme);
                }
            }
            FormControl::Field { field, placeholder, unit, steps } => {
                let step = if *steps { m.f.field_height + m.gap } else { 0.0 };
                let unit_width = if unit.is_empty() { 0.0 } else { ctx.measure_text(unit, m.label, None).width.ceil() + m.gap };
                let input = Rect::new(control.x, control.y, (control.width - step * 2.0 - unit_width).max(m.control), control.height);
                paint_field(ctx, theme, binding, FormField { item: row.id, field: *field, name: row.label, invalid: false, readout: None }, FieldSlot { placeholder, rect: input, enabled: row.enabled, class: m.input(), frame: None });
                if !unit.is_empty() {
                    let r = Rect::new(input.max_x() + m.gap, control.y + (control.height - m.label.line_height) * 0.5, unit_width - m.gap, m.label.line_height);
                    ctx.declare(r).text(*unit, m.label, m.dim, TextAlign::Start).max_lines(Some(1)).finish();
                }
                if *steps {
                    for (index, (delta, icon)) in [(-1i8, "layer-minus-symbolic"), (1, "layer-plus-symbolic")].into_iter().enumerate() {
                        let r = Rect::new(control.max_x() - step * (2 - index) as f32 + m.gap, control.y, m.f.field_height, m.f.field_height);
                        let state = bind_control(ctx, binding, part(FormTarget::Step(delta)), r, row.enabled, MountedFocus::Button,
                            |r| labeled_node(Role::Button, "", row.label, Some(r)));
                        Button::new(if m.panel { CapyButton::Standard } else { m.raised() }, r).icon(icon).state(state).paint(ctx, theme);
                    }
                }
            }
            FormControl::Fields(fields, icon) => {
                let reserved = if icon.is_some() { m.f.copy_button + m.f.copy_margin + m.gap } else { 0.0 };
                let width = (control.width - reserved - m.gap * (fields.len() as f32 - 1.0)) / fields.len().max(1) as f32;
                for (index, entry) in fields.iter().enumerate() {
                    let input = Rect::new(control.x + index as f32 * (width + m.gap), control.y, width, control.height);
                    let entry = FormField { item: entry.item, field: entry.field, name: entry.name, invalid: entry.invalid, readout: entry.readout };
                    let name = entry.name;
                    paint_field(ctx, theme, binding, entry, FieldSlot { placeholder: name, rect: input, enabled: row.enabled, class: m.input(), frame: None });
                }
                if let Some(icon) = icon {
                    let button = Rect::new(control.max_x() - m.f.copy_button - m.f.copy_margin, control.y + (control.height - m.f.copy_button) * 0.5, m.f.copy_button, m.f.copy_button);
                    let state = bind_control(ctx, binding, part(FormTarget::Activate), button, row.enabled, MountedFocus::Button,
                        |r| labeled_node(Role::Button, "", icon.label, Some(r)));
                    Button::new(CapyButton::Standard, button).icon(icon.icon).state(state).paint(ctx, theme);
                }
            }
            FormControl::Value(value) => {
                let r = Rect::new(control.x, area.y + ((area.height - m.label.line_height) * 0.5).round(), control.width, m.label.line_height);
                ctx.declare(r).text(*value, m.label, text_ink, TextAlign::End).max_lines(Some(1)).finish();
            }
            FormControl::WrappedValue(value) => {
                if !value.is_empty() {
                    let r = Rect::new(control.x, area.y + ((area.height - m.label.line_height) * 0.5).round(), control.width, m.label.line_height);
                    ctx.declare(r).text(*value, m.label, if row.enabled { m.dim } else { m.off }, TextAlign::End).max_lines(Some(1)).finish();
                }
            }
            FormControl::Copyable(value, icon) => {
                let button = Rect::new(control.max_x() - m.f.copy_button - m.f.copy_margin, area.y + ((area.height - m.f.copy_button) * 0.5).round(), m.f.copy_button, m.f.copy_button);
                let r = Rect::new(control.x, area.y + ((area.height - m.label.line_height) * 0.5).round(), (button.x - m.gap - control.x).max(0.0), m.label.line_height);
                ctx.declare(r).text(*value, m.label, text_ink, TextAlign::End).max_lines(Some(1)).finish();
                let state = bind_tipped_control(ctx, binding, part(FormTarget::Activate), button, row.enabled, MountedFocus::Button, icon.label,
                    |r| labeled_node(Role::Button, "", icon.label, Some(r)));
                Button::new(CapyButton::Standard, button).icon(icon.icon).state(state).paint(ctx, theme);
            }
            FormControl::Link(label) => {
                let r = Rect::new(control.x, area.y + ((area.height - m.label.line_height) * 0.5).round(), control.width, m.label.line_height);
                let state = bind_control(ctx, binding, part(FormTarget::Activate), r, row.enabled, MountedFocus::Button,
                    |r| labeled_node(Role::Link, "", *label, Some(r)));
                let ink = if row.enabled { theme.state_tint(theme.palette.standalone_accent, state, 0.16, 0.32) } else { m.off };
                ctx.declare(r).text(*label, m.label, ink, TextAlign::End).max_lines(Some(1)).finish();
            }
            FormControl::Grid { columns, options } => {
                let columns = (*columns).max(1);
                let pitch = m.cell() + m.cell_gap;
                for (index, option) in options.iter().enumerate() {
                    let cell = Rect::new(control.x + (index % columns) as f32 * pitch, control.y + (index / columns) as f32 * pitch, m.cell(), m.cell());
                    let state = bind_control(ctx, binding, part(FormTarget::Option(index)), cell, row.enabled && option.enabled, MountedFocus::Button, |r| {
                        let mut node = labeled_node(Role::RadioButton, "", option.label, Some(r));
                        node.set_toggled(toggled(option.selected));
                        node
                    });
                    let class = if m.panel { CapyButton::PanelAction } else { m.raised() };
                    let button = Button::new(class, cell).state(state.with(Interaction::SELECTED, option.selected));
                    match option.face.icon() {
                        Some(icon) => button.icon(icon).paint(ctx, theme),
                        None => button.paint(ctx, theme),
                    };
                }
            }
            FormControl::Color(swatch) => {
                let state = bind_control(ctx, binding, part(FormTarget::Activate), control, row.enabled, MountedFocus::Button,
                    |r| labeled_node(Role::Button, "", row.label, Some(r)));
                let border = if state.is_focus_visible() { Border::new(theme.palette.accent, theme.metrics.border.selected) }
                    else { Border::new(theme.palette.border, theme.metrics.border.thin) };
                let radii = Radii::uniform(theme.metrics.radius.control);
                let [light, shade] = layer_ui::TRANSPARENCY_CHECKER.map(|gray| Color::from_rgb_u8(gray.0, 1.0).0);
                ctx.declare(control).radii(radii).fill_style(FillStyle::checker(8.0, light, shade)).finish();
                ctx.declare(control).radii(radii).fill(swatch.color).border(border).finish();
            }
            FormControl::Slider { numeric, value } => {
                let (fill, readout) = resolve_slider_fill_and_text(numeric, *value);
                let (hit, node) = (binding.bind)(part(FormTarget::Slider), "");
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
                NumberRow { layout, label: "", readout: &readout, mode: NumberRowMode::Slider { fill, zero: None, thumb_transform }, slider: m.slider,
                    row_state: state, readout_state: state, editor: None, invalid: false }.paint(ctx, theme);
            }
            FormControl::Number { numeric, value, field } => {
                let (fill, readout) = resolve_slider_fill_and_text(numeric, *value);
                paint_field(ctx, theme, binding, FormField { item: row.id, field: *field, name: row.label, invalid: false, readout: Some(FormReadout { text: &readout, large: false }) },
                    FieldSlot { placeholder: "", rect: control, enabled: row.enabled, class: m.input(), frame: None });
                let side = m.f.field_height;
                let track = Rect::new(area.x + m.f.number_pad[1], area.max_y() - m.f.number_pad[0] - side, area.width - m.f.number_pad[1] * 2.0, side);
                for (index, (delta, icon)) in [(-1i8, "layer-minus-symbolic"), (1, "layer-plus-symbolic")].into_iter().enumerate() {
                    let r = Rect::new(if index == 0 { track.x } else { track.max_x() - side }, track.y, side, side);
                    let state = bind_control(ctx, binding, part(FormTarget::Step(delta)), r, row.enabled, MountedFocus::Button,
                        |r| labeled_node(Role::Button, "", row.label, Some(r)));
                    Button::new(CapyButton::Ghost, r).icon(icon).state(state).paint(ctx, theme);
                }
                let slider = Rect::new(track.x + side, track.y, (track.width - side * 2.0).max(0.0), side);
                let (hit, node) = (binding.bind)(part(FormTarget::Slider), "");
                let state = ctx.interaction_for_owned(&binding.owner, &hit, Some(node)).with(Interaction::DISABLED, !row.enabled);
                if row.enabled {
                    MountedControl { hit, spec: MountedFocus::Button.control(node, CursorIcon::Default), shape: MountedHitShape::Rect }
                        .bind(ctx, binding.owner, slider, binding.clip);
                }
                if ctx.declares_a11y() {
                    ctx.a11y_owned_scrolled(Some(binding.parent), node, binding.owner, slider, binding.clip, || {
                        let mut declared = labeled_node(Role::Slider, "", row.label, Some(slider));
                        declared.set_numeric_value(f64::from(*value));
                        declared.set_min_numeric_value(numeric.min);
                        declared.set_max_numeric_value(numeric.max);
                        declared.set_value(readout.as_str());
                        set_click_enabled(&mut declared, row.enabled);
                        declared
                    });
                }
                let pad = m.f.scale_pad;
                let track = Rect::new(slider.x + pad, slider.y + (slider.height - 4.0) * 0.5, (slider.width - pad * 2.0).max(0.0), 4.0);
                let layout = NumberRowLayout { hit_rect: slider, track_rect: Some(track), ..NumberRowLayout::default() };
                let thumb_transform = (binding.thumb)(ctx, part(FormTarget::Slider), layout.scale_travel(theme).unwrap_or(track), fill);
                NumberRow { layout, label: "", readout: "", mode: NumberRowMode::Scale { fill, thumb_transform }, slider: m.slider,
                    row_state: state, readout_state: state, editor: None, invalid: false }.paint(ctx, theme);
            }
            FormControl::Affixed { field, prefix, unit, menu, .. } => {
                let pill = Rect::new(control.x, control.y + ((control.height - m.f.field_height) * 0.5).round(), control.width, m.f.field_height);
                let (lead, trail, chevron) = (m.affix(ctx, prefix), m.affix(ctx, unit), if *menu { m.f.toggle_width } else { 0.0 });
                let ink = if row.enabled { m.affix } else { m.off };
                let text_top = pill.y + ((pill.height - m.detail.line_height) * 0.5).round();
                let input = Rect::new(pill.x + m.f.affix_pad + lead, pill.y, (pill.width - m.f.affix_pad * 2.0 - lead - trail - chevron).max(0.0), pill.height);
                paint_field(ctx, theme, binding, FormField { item: row.id, field: *field, name: row.label, invalid: false, readout: None },
                    FieldSlot { placeholder: "", rect: input, enabled: row.enabled, class: CapyTextInput::Spin, frame: Some((m.input(), pill)) });
                if !prefix.is_empty() {
                    ctx.declare(Rect::new(pill.x + m.f.affix_pad, text_top, lead, m.detail.line_height)).text(*prefix, m.detail, ink, TextAlign::Start).max_lines(Some(1)).finish();
                }
                if !unit.is_empty() {
                    ctx.declare(Rect::new(input.max_x() + m.f.affix_pad * 0.5, text_top, trail, m.detail.line_height)).text(*unit, m.detail, ink, TextAlign::Start).max_lines(Some(1)).finish();
                }
                if *menu {
                    let side = pill.height - m.f.tile_pad[0] * 2.0;
                    let r = Rect::new(pill.max_x() - m.f.tile_pad[0] - side, pill.y + m.f.tile_pad[0], side, side);
                    let state = bind_control(ctx, binding, part(FormTarget::Activate), r, row.enabled, MountedFocus::Button, |r| {
                        let mut node = named(Role::Button, r);
                        node.set_has_popup(accesskit::HasPopup::Menu);
                        node
                    });
                    Button::new(CapyButton::Ghost, r).radius(m.f.affix_menu_radius).icon(theme.metrics.icons.dropdown_arrow).state(state).paint(ctx, theme);
                }
            }
            FormControl::Toggle { icon, on } => {
                let r = Rect::new(control.x, control.y + ((control.height - m.f.field_height) * 0.5).round(), control.width, m.f.field_height);
                paint_toggle(ctx, theme, binding, part(FormTarget::Activate), &FormToggle { icon, label: row.label, on: Some(*on), enabled: row.enabled, ink: ToggleInk::Link }, r);
            }
            FormControl::Status { text, problem } => {
                let ink = if *problem { theme.palette.destructive } else if row.enabled { m.dim } else { m.off };
                let r = Rect::new(control.x, control.y + ((control.height - m.detail.line_height) * 0.5).round(), control.width, m.detail.line_height);
                ctx.declare(r).text(*text, m.detail, ink, TextAlign::Start).text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
            }
            FormControl::Badge(text) if !text.is_empty() => {
                let [pad, fill, radius] = m.f.badge;
                let ink = if row.enabled { m.ink } else { m.off };
                let pill = Rect::new(control.x, control.y + ((control.height - m.detail.line_height) * 0.5).round(), control.width, m.detail.line_height);
                paint_badge_pill(ctx, pill, text, m.detail, ink, ink.with_alpha(ink.0[3] * fill), pad, radius, true);
            }
            FormControl::Badge(_) => {}
            FormControl::Pair { swatches, captions } => {
                let [width, height] = m.f.pair_patch;
                let top = control.y + ((control.height - m.control_height(&row.control)) * 0.5).round();
                let frame = Rect::new(control.x, top, width * 2.0, height);
                let radius = theme.metrics.radius.control;
                for (index, (swatch, caption)) in swatches.iter().zip(captions).enumerate() {
                    let patch = Rect::new(frame.x + width * index as f32, top, width, height);
                    let corners = if index == 0 { Radii::new(radius, 0.0, 0.0, radius) } else { Radii::new(0.0, radius, radius, 0.0) };
                    let state = bind_control(ctx, binding, part(FormTarget::Option(index)), patch, row.enabled, MountedFocus::Button,
                        |r| labeled_node(Role::Button, "", *caption, Some(r)));
                    ctx.declare(patch).radii(corners).fill(theme.state_tint(swatch.color, state, 0.08, 0.16)).finish();
                    let line = Rect::new(patch.x, frame.max_y() + m.f.subtitle_gap, width, m.detail.line_height);
                    ctx.declare(line).text(*caption, m.detail, m.dim, TextAlign::Center).text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
                }
                ctx.declare(frame).radius(radius).border(Border::new(theme.palette.border, theme.metrics.border.thin)).finish();
            }
            FormControl::Patch(swatch) => {
                let [width, height] = m.f.pair_patch;
                let patch = Rect::new(control.x, control.y + ((control.height - height) * 0.5).round(), width, height);
                ctx.declare(patch).radius(theme.metrics.radius.control).fill(swatch.color).border(Border::new(theme.palette.border, theme.metrics.border.thin)).finish();
            }
            FormControl::Tile(entry) => {
                if entry.image.is_none()
                    && let Some(key) = entry.image_key
                    && let Some(missing) = binding.missing_images.as_deref_mut()
                {
                    missing.push(key);
                }
                let tile = Rect::new(control.x, control.y + ((control.height - m.control_height(&row.control)) * 0.5).round(), control.width, m.control_height(&row.control));
                let state = bind_control(ctx, binding, part(FormTarget::Activate), tile, row.enabled, MountedFocus::Button, |r| choice_node(Role::Button, entry, r));
                let (tint, border) = selection(theme, false, state);
                let frame = FieldFrame { class: CapyTextInput::Alert, rect: tile, state: state.with(Interaction::DISABLED, !row.enabled) };
                frame.paint_fill(ctx, theme);
                ctx.declare(tile).radii(Radii::uniform(frame.radius(theme))).fill(tint).border(border).finish();
                paint_tile_content(ctx, theme, m, entry, tile, text_ink);
            }
            FormControl::Summary(entry) => {
                let tile = Rect::new(control.x, control.y + ((control.height - m.control_height(&row.control)) * 0.5).round(), control.width, m.control_height(&row.control));
                paint_tile_content(ctx, theme, m, entry, tile, text_ink);
            }
            FormControl::Card(entry) => {
                let card = Rect::new(control.x, control.y + ((control.height - m.control_height(&row.control)) * 0.5).round(), control.width, m.control_height(&row.control));
                let state = bind_control(ctx, binding, part(FormTarget::Activate), card, row.enabled, MountedFocus::Button, |r| choice_node(Role::ListItem, entry, r));
                paint_card(ctx, theme, card, m.f.list_radius);
                paint_entry(ctx, theme, m, entry, card, state, Trailing::Reserve(0.0), Some(Radii::uniform(m.f.list_radius)));
            }
        }
    }
}

fn paint_tile_content<O>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, m: &Metrics, entry: &FormEntry<'_>, tile: Rect, ink: Color) {
    let [pad, end] = m.f.tile_pad;
    let thumb = Rect::new(tile.x + pad, tile.y + pad, m.f.tile_thumb, m.f.tile_thumb);
    let radii = Radii::uniform(m.f.field_radius - 1.0);
    match (entry.image, entry.swatch, entry.icon) {
        (Some(texture), _, _) => { ctx.declare(thumb).radii(radii).image(texture, [0.0, 0.0, 1.0, 1.0], Color::WHITE).finish(); }
        (None, Some(swatch), _) => { ctx.declare(thumb).radii(radii).fill(swatch.color).border(Border::new(theme.palette.border, theme.metrics.border.thin)).finish(); }
        (None, None, Some(icon)) => {
            let size = theme.metrics.icon.md;
            ctx.declare(Rect::new(thumb.x + (thumb.width - size) * 0.5, thumb.y + (thumb.height - size) * 0.5, size, size)).icon_id(ctk_scene::IconId::intern(icon), m.dim, Some(size)).finish();
        }
        (None, None, None) => {}
    }
    let x = thumb.max_x() + m.f.caption_gap;
    let width = (tile.max_x() - end - x).max(0.0);
    let lines = m.heading.line_height + if entry.detail.is_empty() { 0.0 } else { m.detail.line_height };
    let top = tile.y + ((tile.height - lines) * 0.5).round();
    ctx.declare(Rect::new(x, top, width, m.heading.line_height)).text(entry.label, m.heading, ink, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
    if !entry.detail.is_empty() {
        ctx.declare(Rect::new(x, top + m.heading.line_height, width, m.detail.line_height)).text(entry.detail, m.detail, m.dim, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_preview<O: Copy + Eq + Hash, I>(
    ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, m: &Metrics, binding: &mut FormBinding<'_, O, I>, part: FormPart<I>,
    entry: &FormEntry<'_>, note: &str, size: PreviewSize, area: Rect,
) {
    let [width, height] = size.bounds;
    let card = Rect::new(area.x + ((area.width - width) * 0.5).floor(), area.y, width, height);
    let state = bind_control(ctx, binding, part, card, entry.enabled, MountedFocus::Button, |r| labeled_node(Role::Button, "", entry.label, Some(r)));
    let (tint, border) = selection(theme, false, state);
    let radii = Radii::uniform(m.f.preview_radius);
    ctx.declare(card).radii(radii).fill(theme.palette.view).finish();
    ctx.declare(card).radii(radii).fill(tint).border(border).finish();
    if let Some(swatch) = entry.swatch {
        let aspect = swatch.aspect.unwrap_or(1.0).max(0.01);
        let [fit_w, fit_h] = size.fit;
        let side = (fit_w / aspect).min(fit_h);
        let sheet = Rect::new((card.x + (width - side * aspect) * 0.5).round(), (card.y + (height - side) * 0.5).round(), (side * aspect).round().max(4.0), side.round().max(4.0));
        let c = &theme.palette;
        ctx.box_shadows(sheet, Radii::ZERO, &[
            BoxShadow { color: c.shadow.with_alpha(m.f.sheet_shadow_alpha[0]), offset: [0.0, 1.0], blur: 2.0, spread: 0.0 },
            BoxShadow { color: c.shadow.with_alpha(m.f.sheet_shadow_alpha[1]), offset: [0.0, 4.0], blur: 14.0, spread: 0.0 },
        ]);
        ctx.declare(sheet).fill(swatch.color).finish();
    }
    let caption = Rect::new(area.x, card.max_y() + m.f.preview_gap, area.width, m.label.line_height);
    let name = TypeStyle { weight: 600.0, ..m.label };
    let separator = format!(" · {}", entry.detail);
    let widths = [ctx.measure_text(entry.label, name, None).width.ceil(), if entry.detail.is_empty() { 0.0 } else { ctx.measure_text(&separator, m.label, None).width.ceil() }];
    let left = caption.x + ((caption.width - widths[0] - widths[1]) * 0.5).max(0.0).floor();
    ctx.declare(Rect::new(left, caption.y, widths[0].min(caption.width), caption.height)).text(entry.label, name, m.fg, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
    if !entry.detail.is_empty() {
        let x = left + widths[0];
        ctx.declare(Rect::new(x, caption.y, (caption.max_x() - x).max(0.0), caption.height)).text(separator.as_str(), m.label, m.dim, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
    }
    if !note.is_empty() {
        ctx.declare(Rect::new(area.x, caption.max_y() + m.cell_gap, area.width, m.detail.line_height)).text(note, m.detail, m.fg, TextAlign::Center)
            .text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
    }
}

struct FieldSlot<'s> { placeholder: &'s str, rect: Rect, enabled: bool, class: CapyTextInput, frame: Option<(CapyTextInput, Rect)> }

const SWATCH_EDITOR_TEXT: &str = "#DDDDDDD";

fn paint_field<O: Copy + Eq + Hash, I>(
    ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, binding: &mut FormBinding<'_, O, I>, entry: FormField<'_, I>,
    FieldSlot { placeholder, rect: input, enabled, class, frame }: FieldSlot<'_>,
) -> Interaction {
    let (hit, node) = (binding.bind)(FormPart { item: entry.item, target: FormTarget::Field }, "");
    let mount = FieldMount { hit, node, owner: binding.owner, parent: binding.parent, rect: input, clip: binding.clip };
    let state = mount.bind(ctx, entry.field, enabled);
    if let Some((class, rect)) = frame { FieldFrame { class, rect, state }.paint(ctx, theme); }
    let Some(field) = entry.field else { return state };
    match entry.readout.filter(|_| !state.is_focused()) {
        Some(readout) => paint_readout(ctx, theme, class, readout, input, state, entry.invalid),
        None => TextFieldView { class, field, rect: input, state, placeholder: Some(placeholder), invalid: entry.invalid }.paint(ctx, theme),
    }
    mount.declare(ctx, field, "", if entry.name.is_empty() { placeholder } else { entry.name }, entry.invalid);
    state
}

fn readouts<I>(fields: &[FormField<'_, I>]) -> bool { !fields.is_empty() && fields.iter().all(|f| f.readout.is_some()) }

fn readout_line<I>(cells: &[FormCell<'_, I>]) -> bool {
    cells.iter().any(|cell| matches!(&cell.row.control, FormControl::Fields(fields, _) if readouts(fields) && !fields.iter().any(|f| f.readout.is_some_and(|r| r.large))))
}

fn paint_readout<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, class: CapyTextInput, readout: FormReadout<'_>, rect: Rect, state: Interaction, invalid: bool) {
    let style = ctk::TextInputCatalog::text_input_style(theme, class, TextFieldKind::Number, ctx.tone, state);
    let border = if invalid { style.error_border } else { Border::NONE };
    ctx.declare(rect).radius(theme.metrics.radius.control).fill(theme.flat_tint(state)).border(border).finish();
    let (body, f) = (theme.metrics.typography.body, &theme.metrics.form);
    let text = if readout.large { TypeStyle { size: body.size * f.large_readout[0], line_height: (body.line_height * f.large_readout[0]).round(), weight: f.large_readout[1] } } else { style.text };
    let line = Rect::new(rect.x + style.pad_x, rect.y + ((rect.height - text.line_height) * 0.5).round(), (rect.width - style.pad_x * 2.0).max(0.0), text.line_height);
    ctx.declare(line).text(readout.text, text, style.text_color, TextAlign::End).text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
}

fn paint_stage<O>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, stage: Rect, texture: Option<u64>, aspect: f32) {
    let fit = (stage.width / aspect.max(0.01)).min(stage.height);
    let image = Rect::new(stage.x + ((stage.width - fit * aspect) * 0.5).round(), stage.y + ((stage.height - fit) * 0.5).round(), fit * aspect, fit);
    match texture {
        Some(texture) => { ctx.declare(image).image(texture, [0.0, 0.0, 1.0, 1.0], Color::WHITE).finish(); }
        None => { ctx.declare(image).fill(theme.palette.paper_tile_fill).finish(); }
    }
}

const ROW_HOVER: f32 = 0.03;
const ROW_PRESS: f32 = 0.08;

pub(super) fn bind_control<O: Copy + Eq + Hash, I>(
    ctx: &mut PaintCtx<'_, LocalHit, O>, binding: &mut FormBinding<'_, O, I>, part: FormPart<I>, rect: Rect, enabled: bool,
    focus: MountedFocus, node: impl FnOnce(Rect) -> Node,
) -> Interaction {
    bind_tipped_control(ctx, binding, part, rect, enabled, focus, "", node)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn bind_tipped_control<O: Copy + Eq + Hash, I>(
    ctx: &mut PaintCtx<'_, LocalHit, O>, binding: &mut FormBinding<'_, O, I>, part: FormPart<I>, rect: Rect, enabled: bool,
    focus: MountedFocus, tip: &str, node: impl FnOnce(Rect) -> Node,
) -> Interaction {
    let bound = (binding.bind)(part, tip);
    mount_bound(ctx, binding, bound, rect, enabled, focus, node);
    bound_state(ctx, binding, bound, enabled)
}

fn bound_state<O: Copy + Eq + Hash, I>(ctx: &mut PaintCtx<'_, LocalHit, O>, binding: &FormBinding<'_, O, I>, (hit, id): (LocalHit, NodeId), enabled: bool) -> Interaction {
    ctx.interaction_for_owned(&binding.owner, &hit, Some(id)).with(Interaction::DISABLED, !enabled)
}

fn mount_bound<O: Copy + Eq + Hash, I>(
    ctx: &mut PaintCtx<'_, LocalHit, O>, binding: &FormBinding<'_, O, I>, (hit, id): (LocalHit, NodeId), rect: Rect, enabled: bool,
    focus: MountedFocus, node: impl FnOnce(Rect) -> Node,
) {
    if enabled {
        MountedControl { hit, spec: focus.control(id, CursorIcon::Default), shape: MountedHitShape::Rect }.bind(ctx, binding.owner, rect, binding.clip);
    }
    if ctx.declares_a11y() {
        ctx.a11y_owned_scrolled(Some(binding.parent), id, binding.owner, rect, binding.clip, || {
            let mut declared = node(rect);
            set_click_enabled(&mut declared, enabled);
            declared
        });
    }
}

pub fn brush_column_indent(theme: &CapyTheme) -> f32 { Metrics::new(theme, FormStyle::BrushColumn).indent() }

fn row_target(enabled: bool) -> FormTarget { if enabled { FormTarget::Row } else { FormTarget::Reason } }

fn paint_number_row<O: Copy + Eq + Hash, I: Copy + Eq + Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, m: &Metrics, num: &FormNumberRow<'_, I>, area: Rect, binding: &mut FormBinding<'_, O, I>,
) {
    let part = |target| FormPart { item: num.id, target };
    ctx.hit(area, (binding.bind)(part(row_target(num.enabled)), num.description).0);
    let indent = if num.indent { m.indent() } else { 0.0 };
    let trailing_w = num.trailing.as_ref().map_or(0.0, |toggle| m.toggle_size(toggle.ink)[0] + m.f.cell_gap);
    let row_rect = Rect::new(area.x + indent, area.y, (area.width - indent - trailing_w).max(0.0), area.height);
    let (fill, readout) = resolve_slider_fill_and_text(num.numeric, num.value);
    let (slider_hit, slider_node) = (binding.bind)(part(FormTarget::Slider), num.description);
    let slider_state = ctx.interaction_for_owned(&binding.owner, &slider_hit, Some(slider_node)).with(Interaction::DISABLED, !num.enabled);
    let on_screen = num.numeric.on_screen.then(|| binding.loc.text(layer_ui::MessageId::BRUSH_SETTINGS_SCREEN_SIZE));
    let (readout_hit, readout_node) = (binding.bind)(part(FormTarget::Readout), on_screen.as_deref().unwrap_or(num.description));
    let readout_state = ctx.interaction_for_owned(&binding.owner, &readout_hit, Some(readout_node)).with(Interaction::DISABLED, !num.enabled);
    let mut layout = NumberRowLayout::brush_setting(ctx, row_rect, theme, num.numeric, num.editor.is_none().then_some(readout.as_str()));
    let dot_reserve = if num.reset.is_some() { m.f.change_button + 2.0 } else { 0.0 };
    let mut pen_caption = Rect { width: (layout.label_rect.width - dot_reserve).max(0.0), ..layout.label_rect };
    let pen = num.dynamics.and_then(|details| {
        let button = PenDynamicsButton::place_editor(ctx, theme, &mut pen_caption, num.label, details)?;
        Some((button, details))
    });
    if pen.is_some() {
        layout.label_rect = pen_caption;
    } else if dot_reserve > 0.0 {
        layout.label_rect.width = pen_caption.width;
    }
    let track = layout.track_rect.unwrap_or(layout.hit_rect);
    let thumb_transform = (binding.thumb)(ctx, part(FormTarget::Slider), track, fill);
    if num.pen_sets {
        ctx.declare(layout.label_rect).text(num.label, m.label, m.fg, TextAlign::Start).text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
    }
    NumberRow {
        layout: if num.pen_sets { NumberRowLayout { label_rect: Rect::default(), ..layout } } else { layout }, label: num.label, readout: &readout,
        mode: NumberRowMode::Slider { fill, zero: zero_fill(num.numeric).filter(|_| m.brush_column), thumb_transform },
        slider: m.slider,
        row_state: slider_state, readout_state,
        editor: num.editor.map(|(field, _)| field), invalid: num.editor.is_some_and(|(_, bad)| bad),
    }.paint(ctx, theme);
    if num.enabled {
        let natural_label = ctx.measure_text(num.label, m.label, None).width.ceil().min(layout.label_rect.width);
        let label_hit_rect = Rect::new(layout.label_rect.x, layout.label_rect.y, natural_label, layout.label_rect.height);
        ctx.hit(label_hit_rect, (binding.bind)(part(FormTarget::Label), num.description).0);
    }
    let after_label = if let Some((button, details)) = pen {
        let state = ctx.with_steer(num.pen_steer.map(ctk_scene::SteerTarget::keep), |ctx| {
            bind_tipped_control(ctx, binding, part(FormTarget::Pen), button.rect, num.enabled || num.pen_sets, MountedFocus::Button, &details.pen_tooltip, |r| {
                let mut node = labeled_node(Role::Button, "", &*details.pen_tooltip, Some(r));
                node.set_has_popup(accesskit::HasPopup::Dialog);
                node.set_expanded(num.pen_expanded);
                node
            })
        });
        button.paint(ctx, theme, state, |_, _, _| {});
        button.rect.max_x()
    } else {
        layout.label_rect.x + ctx.measure_text(num.label, m.label, None).width.ceil().min(layout.label_rect.width) + m.gap
    };
    MountedNumericControl {
        slider: Some((slider_hit, slider_node, track, true)),
        readout: Some((readout_hit, readout_node)),
        readout_drags_track: false,
        parent: binding.parent,
        author: "",
        label: num.label,
        editable: true,
        numeric: num.numeric,
        value: num.value,
        layout,
        editor: num.editor,
        enabled: num.enabled,
        loc: binding.loc,
    }.mount(ctx, binding.owner, binding.clip, |_, _, _| {});
    if let Some(tooltip) = num.reset {
        let side = m.f.change_button;
        let x = after_label.min(layout.readout_rect.x - side);
        let target = Rect::new(x, layout.label_rect.y + (layout.label_rect.height - side) * 0.5, side, side);
        let state = bind_tipped_control(ctx, binding, part(FormTarget::Reset), target, num.enabled, MountedFocus::Button, tooltip,
            |r| labeled_node(Role::Button, "", tooltip, Some(r)));
        super::controls::paint_reset_dot(ctx, theme, target, state);
    }
    if let Some(eye) = &num.eye {
        let eye_h = m.control;
        let eye_r = Rect::new(area.x, layout.label_rect.y + (layout.label_rect.height - eye_h) * 0.5, m.f.eye_width, eye_h);
        paint_eye_button(ctx, theme, m, binding, num.id, eye, eye_r, num.enabled);
    }
    if let Some(toggle) = &num.trailing {
        let [w, h] = m.toggle_size(toggle.ink);
        let cy = track.y + track.height * 0.5;
        let r = Rect::new(area.max_x() - w, (cy - h * 0.5).round(), w, h);
        paint_toggle(ctx, theme, binding, part(FormTarget::Toggle(0)), toggle, r);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_eye_button<O: Copy + Eq + Hash, I: Copy + Eq + Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    theme: &CapyTheme,
    _m: &Metrics,
    binding: &mut FormBinding<'_, O, I>,
    id: I,
    eye: &FormNumberEye<'_>,
    eye_r: Rect,
    row_enabled: bool,
) {
    let part = FormPart { item: id, target: FormTarget::Eye };
    let state = bind_tipped_control(ctx, binding, part, eye_r, row_enabled && eye.enabled, MountedFocus::Button, eye.label, |r| {
        let mut node = labeled_node(Role::Button, "", eye.label, Some(r));
        node.set_toggled(toggled(eye.shown));
        node
    });
    if row_enabled && !eye.enabled {
        let (eye_hit, _) = (binding.bind)(part, eye.label);
        ctx.hit(eye_r, eye_hit);
    }
    paint_eye_toggle(ctx, theme, eye_r, eye.shown, eye.enabled, state);
}

pub fn paint_eye_toggle<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, shown: bool, enabled: bool, state: Interaction) {
    let icon = if shown { "layer-eye-symbolic" } else { "layer-eye-hidden-symbolic" };
    let text = theme.palette.text;
    let ink = if !shown || !enabled {
        text.with_alpha(text.0[3] * theme.metrics.form.toggle_fade[usize::from(state.is_hovered() && enabled)])
    } else {
        text
    };
    ctx.declare(rect).radii(Radii::uniform(theme.metrics.radius.control)).fill(theme.state_tint(Color::TRANSPARENT, state, 0.08, 0.16)).finish();
    let size = theme.metrics.icon.md;
    ctx.declare(Rect::new(rect.x + (rect.width - size) * 0.5, rect.y + (rect.height - size) * 0.5, size, size))
        .icon(icon, ink, Some(size)).finish();
}

pub fn paint_reorder_grip<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect) {
    let size = theme.metrics.icon.md;
    ctx.declare(Rect::new(rect.x + (rect.width - size) * 0.5, rect.y + (rect.height - size) * 0.5, size, size))
        .icon("layer-grip-symbolic", theme.palette.secondary_text, Some(size)).finish();
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_bound_reorder_grip<O: Copy + Eq + Hash, I>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    theme: &CapyTheme,
    binding: &mut FormBinding<'_, O, I>,
    part: FormPart<I>,
    rect: Rect,
    label: &str,
    lifted: bool,
    interactive: bool,
) {
    let state = if interactive {
        let (hit, node) = (binding.bind)(part, "");
        let cursor = ctk::CursorRole::Handle { lifted }.icon();
        MountedControl { hit, spec: MountedFocus::Button.control(node, cursor), shape: MountedHitShape::Rect }
            .bind(ctx, binding.owner, rect, binding.clip);
        if ctx.declares_a11y() {
            ctx.a11y_owned_scrolled(Some(binding.parent), node, binding.owner, rect, binding.clip, || labeled_node(Role::Button, "", label, Some(rect)));
        }
        ctx.interaction_for_owned(&binding.owner, &hit, Some(node))
    } else {
        Interaction::default()
    };
    if let Some(ring) = theme.focus_ring(state) {
        ctx.declare(rect).radius(theme.metrics.radius.control).shape(ctk_scene::ShapeKind::Squircle).focus_ring(Some(ring)).finish();
    }
    paint_reorder_grip(ctx, theme, rect);
}

pub fn paint_reorder_feedback<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, list: Rect, insert_y: f32, ghost: Rect, label: &str) {
    ctx.declare(Rect::new(list.x, insert_y - 1.0, list.width, 2.0)).fill(theme.palette.accent).finish();
    ctk::PickupGhost { rect: ghost, removing: false }.paint(ctx, theme, |ctx, rect| {
        let lh = theme.metrics.typography.body.line_height.min(rect.height);
        let pad = theme.metrics.form.ordered_pad;
        super::controls::paint_text_styled(ctx, Rect::new(rect.x + pad, rect.y + (rect.height - lh) * 0.5, (rect.width - pad * 2.0).max(0.0), lh),
            label, theme.metrics.typography.body, theme.palette.text, TextAlign::Start, Some(1));
    });
}

fn paint_text_button_background<O: Copy + Eq + Hash>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, button: Rect, state: Interaction) {
    let fill = theme.state_tint(Color::TRANSPARENT, state, 0.08, 0.16);
    if fill.0[3] <= 0.0 && !state.is_focus_visible() { return; }
    let border = if state.is_focus_visible() { Border::new(theme.palette.accent, theme.metrics.border.selected) } else { Border::NONE };
    ctx.declare(button).radii(Radii::uniform(theme.metrics.radius.control)).fill(fill).border(border).finish();
}

struct MoreRow<'a, I> {
    id: I,
    label: &'a str,
    set: &'a str,
    open: bool,
    tooltip: &'a str,
}

fn paint_more_row<O: Copy + Eq + Hash, I: Copy + Eq + Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, m: &Metrics, more: MoreRow<'_, I>, area: Rect, binding: &mut FormBinding<'_, O, I>,
) {
    let MoreRow { id, label, set, open, tooltip } = more;
    let icon = if open { "layer-pan-up-symbolic" } else { "layer-chevron-down-symbolic" };
    let icon_size = theme.metrics.icon.md;
    let text_w = ctx.measure_text(label, m.label, None).width.ceil();
    let x = (area.x + m.indent() - BRUSH_MORE_PAD).max(area.x);
    let set_w = if set.is_empty() { 0.0 } else { ctx.measure_text(set, m.detail, None).width.ceil() + m.f.cell_gap };
    let w = (BRUSH_MORE_PAD * 2.0 + text_w + set_w + m.f.cell_gap + icon_size).min(area.max_x() - x).max(0.0);
    let h = m.control.min(area.height);
    let button = Rect::new(x, area.y + (area.height - h) * 0.5, w, h);
    let state = bind_tipped_control(ctx, binding, FormPart { item: id, target: FormTarget::Activate }, button, true, MountedFocus::Button, tooltip, |r| {
        let mut node = labeled_node(Role::Button, set, label, Some(r));
        node.set_expanded(open);
        node
    });
    paint_text_button_background(ctx, theme, button, state);
    let tx = button.x + BRUSH_MORE_PAD;
    let text_r = Rect::new(tx, button.y + (button.height - m.label.line_height) * 0.5, text_w.min((button.max_x() - tx - set_w - icon_size - m.f.cell_gap).max(0.0)), m.label.line_height);
    ctx.declare(text_r).text(label, m.label, m.dim, TextAlign::Start).text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
    if !set.is_empty() {
        let set_r = Rect::new(text_r.max_x() + m.f.cell_gap, button.y + (button.height - m.detail.line_height) * 0.5, set_w - m.f.cell_gap, m.detail.line_height);
        ctx.declare(set_r).text(set, m.detail, m.fg, TextAlign::Start).max_lines(Some(1)).finish();
    }
    let ix = text_r.max_x() + set_w + m.f.cell_gap;
    ctx.declare(Rect::new(ix, button.y + (button.height - icon_size) * 0.5, icon_size, icon_size)).icon(icon, m.dim, Some(icon_size)).finish();
}

fn paint_toggle<O: Copy + Eq + Hash, I>(
    ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, binding: &mut FormBinding<'_, O, I>, part: FormPart<I>, toggle: &FormToggle<'_>, rect: Rect,
) {
    let state = bind_control(ctx, binding, part, rect, toggle.enabled, MountedFocus::Button, |r| {
        let mut node = labeled_node(Role::Button, "", toggle.label, Some(r));
        if let Some(on) = toggle.on { node.set_toggled(toggled(on)); }
        node
    });
    let (text, f) = (theme.palette.text, &theme.metrics.form);
    let ink = match toggle.ink {
        ToggleInk::Input if toggle.on == Some(false) => text.with_alpha(text.0[3] * f.pen_add_opacity),
        ToggleInk::Eye if toggle.on == Some(false) || !toggle.enabled => text.with_alpha(text.0[3] * f.toggle_fade[usize::from(state.is_hovered() && toggle.enabled)]),
        ToggleInk::Link if toggle.on == Some(true) => theme.palette.standalone_accent,
        ToggleInk::Link => text.with_alpha(text.0[3] * f.link_toggle_alpha),
        _ if toggle.on != Some(false) && toggle.enabled => text,
        _ => theme.palette.secondary_text.with_alpha(0.5),
    };
    let visual = match toggle.ink {
        ToggleInk::Menu(true) => state.with(Interaction::PRESSED, true),
        _ => state,
    };
    ctx.declare(rect)
        .radii(Radii::uniform(theme.metrics.radius.control))
        .fill(theme.state_tint(Color::TRANSPARENT, visual, 0.08, 0.16))
        .focus_ring(theme.focus_ring(state))
        .finish();
    let size = theme.metrics.icon.md;
    ctx.declare(Rect::new(rect.x + (rect.width - size) * 0.5, rect.y + (rect.height - size) * 0.5, size, size)).icon(toggle.icon, ink, Some(size)).finish();
}

fn summary_text(values: &[std::sync::Arc<str>], count: usize) -> String {
    let more = (count < values.len()).then(|| format!("+{}", values.len() - count));
    values[..count].iter().map(|value| value.to_string()).chain(more).collect::<Vec<_>>().join(", ")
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

pub(super) fn selection(theme: &CapyTheme, selected: bool, state: Interaction) -> (Color, Border) {
    let c = &theme.palette;
    let base = if selected { c.selection } else { Color::TRANSPARENT };
    let border = if state.is_focus_visible() { Border::new(c.accent, theme.metrics.border.selected) } else { Border::NONE };
    (theme.state_tint(base, state, 0.08, 0.16), border)
}

#[derive(Clone, Copy, PartialEq)]
enum Trailing { Check, Reserve(f32), Next, Open, Mark }

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_badge_pill<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, pill: Rect, text: &str, style: TypeStyle, ink: Color, fill: Color, pad_x: f32, radius: f32, single_line: bool,
) {
    ctx.declare(pill).radius(radius).fill(fill).finish();
    let inner = Rect::new(pill.x + pad_x, pill.y, (pill.width - pad_x * 2.0).max(0.0), pill.height);
    let mut decl = ctx.declare(inner).text(text, style, ink, TextAlign::Center).max_lines(single_line.then_some(1));
    if !single_line {
        decl = decl.text_wrap(TextWrap::WordChar);
    }
    decl.finish();
}

fn paint_offscreen<O: Copy + Eq + Hash, I>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    binding: &mut FormBinding<'_, O, I>,
    paint: impl FnOnce(&mut PaintCtx<'_, LocalHit, O>, &mut FormBinding<'_, O, I>),
) {
    if ctx.active_scroll().is_none() && !ctx.declares_a11y() {
        return;
    }
    let missing = binding.missing_images.take();
    let strip = binding.strip.take();
    ctx.offscreen(|ctx| paint(ctx, binding));
    binding.missing_images = missing;
    binding.strip = strip;
}

pub(super) fn paint_visible<O: Copy + Eq + Hash, I>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    binding: &mut FormBinding<'_, O, I>,
    rect: Rect,
    visible: Rect,
    paint: impl FnOnce(&mut PaintCtx<'_, LocalHit, O>, &mut FormBinding<'_, O, I>),
) {
    if visible.is_empty() || !rect.intersect(visible).is_empty() {
        paint(ctx, binding);
    } else {
        paint_offscreen(ctx, binding, paint);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_boxed_rows<O: Copy + Eq + Hash, I: Copy + Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, m: &Metrics, binding: &mut FormBinding<'_, O, I>, id: I, count: usize,
    area: Rect, edges: [bool; 2], visible: Rect,
    mut height: impl FnMut(&PaintCtx<'_, LocalHit, O>, usize) -> f32,
    mut enabled: impl FnMut(usize) -> bool,
    mut node: impl FnMut(usize, Rect) -> Node,
    mut paint: impl FnMut(&mut PaintCtx<'_, LocalHit, O>, usize, Rect, Interaction, Option<Radii>),
) {
    let (mut top, last) = (area.y, count.saturating_sub(1));
    for index in 0..count {
        let cell = Rect::new(area.x, top, area.width, height(ctx, index));
        top = cell.max_y();
        paint_visible(ctx, binding, cell, visible, |ctx, binding| {
            if m.boxed && index > 0 { ctx.declare(Rect::new(cell.x, cell.y, cell.width, 1.0)).fill(theme.palette.card_shade).finish(); }
            let state = bind_control(ctx, binding, FormPart { item: id, target: FormTarget::Option(index) }, cell, enabled(index), MountedFocus::Button, |r| node(index, r));
            let corner = |edge: bool| if edge { m.f.list_radius } else { 0.0 };
            let [top_e, bot_e] = [edges[0] && index == 0, edges[1] && index == last];
            paint(ctx, index, cell, state, m.boxed.then(|| Radii::new(corner(top_e), corner(top_e), corner(bot_e), corner(bot_e))));
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_entry_rows<O: Copy + Eq + Hash, I: Copy + Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, m: &Metrics, binding: &mut FormBinding<'_, O, I>, id: I, entries: &[FormEntry<'_>],
    area: Rect, edges: [bool; 2], visible: Rect, trailing: Trailing,
) {
    paint_boxed_rows(
        ctx, theme, m, binding, id, entries.len(), area, edges, visible,
        |ctx, i| m.listed_entry_height(ctx, theme, &entries[i], area.width, trailing),
        |i| entries[i].enabled,
        |i, r| match trailing {
            Trailing::Check => check_node(&entries[i], r),
            Trailing::Reserve(_) => choice_node(Role::ListItem, &entries[i], r),
            Trailing::Next | Trailing::Open => choice_node(Role::Button, &entries[i], r),
            Trailing::Mark => { let mut n = choice_node(Role::RadioButton, &entries[i], r); n.set_toggled(toggled(entries[i].selected)); n }
        },
        |ctx, i, cell, state, boxed| paint_entry(ctx, theme, m, &entries[i], cell, state, trailing, boxed),
    );
}

struct EntryBoxes { check: Option<Rect>, arrow: Option<Rect>, value: Option<Rect>, mark: Option<Rect>, icon: Option<Rect>, swatch: Option<Rect>, dot: Option<Rect>, text: Rect }

fn entry_boxes(ctx: &PaintCtx<'_, impl Sized, impl Sized>, theme: &CapyTheme, m: &Metrics, entry: &FormEntry<'_>, cell: Rect, trailing: Trailing, boxed: bool) -> EntryBoxes {
    let size = theme.metrics.icon.md;
    let pad = if boxed { m.f.row_pad[0] } else { m.pad };
    let mut x = cell.x + pad;
    let mut right = cell.max_x() - pad - if let Trailing::Reserve(width) = trailing { width } else { 0.0 };
    let check = (trailing == Trailing::Check).then(|| { right -= size; let rect = Rect::new(right, cell.y, size, cell.height); right -= m.gap; rect });
    let icon_at = |right: f32| Rect::new(right - size, cell.y + ((cell.height - size) * 0.5).round(), size, size);
    let arrow = matches!(trailing, Trailing::Next | Trailing::Open).then(|| { let rect = icon_at(right); right -= size + m.f.suffix_gap; rect });
    let value = (trailing == Trailing::Next).then(|| {
        let value = ctx.measure_text(entry.detail, m.label, None).width.ceil().min((right - x).max(0.0));
        right -= value;
        let rect = Rect::new(right, cell.y + ((cell.height - m.label.line_height) * 0.5).round(), value, m.label.line_height);
        right -= m.f.row_spacing;
        rect
    });
    let mark = (trailing == Trailing::Mark).then(|| { let rect = icon_at(right); right -= size + m.f.suffix_gap; rect });
    let icon = entry.icon.map(|_| { let rect = Rect::new(x, cell.y + (cell.height - size) * 0.5, size, size); x += size + if boxed { pad } else { m.gap }; rect });
    let swatch = entry.swatch.map(|_| {
        let size = m.control - m.gap * 2.0;
        let rect = Rect::new(x, cell.y + (cell.height - size) * 0.5, size, size);
        x += size + m.gap;
        rect
    });
    let dot = entry.marked.then(|| {
        let dot = m.label.line_height * 0.4;
        right -= dot;
        let rect = Rect::new(right, cell.y + (cell.height - dot) * 0.5, dot, dot);
        right -= m.gap;
        rect
    });
    EntryBoxes { check, arrow, value, mark, icon, swatch, dot, text: Rect::new(x, cell.y, (right - x).max(0.0), cell.height) }
}

#[allow(clippy::too_many_arguments)]
fn paint_entry<O>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, m: &Metrics, entry: &FormEntry<'_>, cell: Rect, state: Interaction, trailing: Trailing,
    boxed: Option<Radii>) {
    let highlight = entry.selected && matches!(trailing, Trailing::Reserve(_));
    let (fill, border) = selection(theme, highlight, state);
    let border = if highlight && !m.panel && boxed.is_none() { Border::new(theme.palette.accent, m.list.separator) } else { border };
    ctx.declare(cell).radii(boxed.unwrap_or(Radii::uniform(theme.metrics.radius.control))).fill(fill).border(border).finish();
    let ink = if entry.enabled { m.ink } else { m.muted };
    let size = theme.metrics.icon.md;
    let boxes = entry_boxes(ctx, theme, m, entry, cell, trailing, boxed.is_some());
    if let Some(rect) = boxes.check {
        Checkbox { class: CapyCheckbox::Standard, rect, checked: entry.selected, label: None, state }.paint(ctx, theme);
    }
    if let Some(rect) = boxes.arrow {
        ctx.declare(rect).icon(theme.metrics.icons.submenu_arrow, ink, Some(size)).finish();
    }
    if let Some(rect) = boxes.value {
        ctx.declare(rect).text(entry.detail, m.label, if entry.enabled { m.dim } else { m.off }, TextAlign::End).max_lines(Some(1)).finish();
    }
    if let Some(rect) = boxes.mark.filter(|_| entry.selected) {
        ctx.declare(rect).icon_id(ctk_scene::IconId::intern("object-select-symbolic"), ink, Some(size)).finish();
    }
    if let (Some(icon), Some(rect)) = (entry.icon, boxes.icon) {
        let icon_ink = if entry.warning { theme.palette.warning } else { ink };
        ctx.declare(rect).icon_id(ctk_scene::IconId::intern(icon), icon_ink, Some(size)).finish();
    }
    if let (Some(swatch), Some(rect)) = (entry.swatch, boxes.swatch) {
        ctx.declare(rect).radii(Radii::uniform(rect.width * 0.5)).fill(swatch.color).finish();
    }
    if let Some(rect) = boxes.dot {
        ctx.declare(rect).circle().fill(theme.palette.accent).finish();
    }
    let (detail, gap) = if boxed.is_some() { (m.subtitle, m.f.subtitle_gap) } else { (m.detail, 0.0) };
    let entry = &if trailing == Trailing::Next { FormEntry { detail: "", ..*entry } } else { *entry };
    let [label_h, detail_h] = m.entry_text(ctx, entry, detail, boxes.text.width, trailing);
    let lines = label_h + if entry.detail.is_empty() { 0.0 } else { gap + detail_h };
    let top = cell.y + (cell.height - lines) * 0.5;
    let (x, width) = (boxes.text.x, boxes.text.width);
    ctx.declare(Rect::new(x, top, width, label_h)).text(entry.label, m.label, ink, TextAlign::Start).max_lines(m.entry_label_lines(trailing)).finish();
    if !entry.detail.is_empty() {
        ctx.declare(Rect::new(x, top + label_h + gap, width, detail_h)).text(entry.detail, detail, m.muted, TextAlign::Start).max_lines(m.entry_lines()).finish();
    }
}

fn paint_picture_menu<O>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, class: CapyMenuButton, rect: Rect, label: &str, picture: &FormPicture, state: ctk::Interaction) {
    if picture.uv.is_none() {
        MenuButton { class, rect, icon: None, label, state }.paint(ctx, theme);
        return;
    }
    let style = theme.menu_button_style(class, ctx.tone, state);
    let layout = MenuButton { class, rect, icon: None, label: "", state }.paint(ctx, theme);
    paint_pictured_label(ctx, picture, label, rect, layout.text_rect, style.text, style.text_color);
}

fn paint_pictured_label<O>(ctx: &mut PaintCtx<'_, LocalHit, O>, picture: &FormPicture, label: &str, button: Rect, area: Rect, text: TypeStyle, ink: Color) {
    let [width, height] = FormPicture::SIZE;
    let image = Rect::new(area.x, button.y + ((button.height - height) * 0.5).round(), width, height);
    if let (Some(texture), Some(uv)) = (picture.texture, picture.uv) { ctx.declare(image).image(texture, uv, ink).finish(); }
    let x = image.max_x() + FormPicture::GAP;
    ctx.declare(Rect { x, width: (area.max_x() - x).max(0.0), ..area }).text(label, text, ink, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
}

fn paint_library<O: Copy + Eq + Hash, I: Copy + Eq + Hash>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, m: &Metrics, library: &FormLibrary<'_, I>, area: Rect, binding: &mut FormBinding<'_, O, I>) {
    let (import, import_label) = library.import;
    let import_rect = Rect::new(area.max_x() - m.control, area.y, m.control, area.height);
    let state = bind_tipped_control(ctx, binding, FormPart { item: import, target: FormTarget::Activate }, import_rect, true, MountedFocus::Button, import_label,
        |r| labeled_node(Role::Button, "", import_label, Some(r)));
    Button::new(CapyButton::Ghost, import_rect).icon("list-add-symbolic").state(state).paint(ctx, theme);
    let measure = |style: TypeStyle| ctx.measure_text(library.toggle, style, None).width.ceil();
    let height = m.f.flat_menu_height.min(area.height);
    let width = if library.open { theme.button_natural_width(CapyButton::Accent, ctx.tone, measure) } else { theme.menu_button_natural_width(CapyMenuButton::Flat, ctx.tone, false, height, measure) };
    let toggle = Rect::new((import_rect.x - m.cell_gap - width).max(area.x), area.y + ((area.height - height) * 0.5).round(), width.min(import_rect.x - m.cell_gap - area.x), height);
    let state = bind_control(ctx, binding, FormPart { item: library.id, target: FormTarget::Activate }, toggle, true, MountedFocus::Button, |r| {
        let mut node = labeled_node(Role::Button, "", library.toggle, Some(r));
        node.set_expanded(library.open);
        node
    });
    if library.open {
        Button::new(CapyButton::Accent, toggle).label(library.toggle).state(state).paint(ctx, theme);
    } else {
        MenuButton { class: CapyMenuButton::Flat, rect: toggle, icon: None, label: library.toggle, state }.paint(ctx, theme);
    }
    let text = Rect::new(area.x, area.y, (toggle.x - m.gap - area.x).max(0.0), area.height);
    ctx.hit(text, (binding.bind)(FormPart { item: library.id, target: FormTarget::Row }, "").0);
    let note_height = if library.note.is_empty() { 0.0 } else { m.detail.line_height };
    let top = area.y + ((area.height - m.heading.line_height - note_height) * 0.5).round();
    ctx.declare(Rect::new(text.x, top, text.width, m.heading.line_height)).text(library.name, m.heading, m.ink, TextAlign::Start).text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
    if note_height > 0.0 {
        ctx.declare(Rect::new(text.x, top + m.heading.line_height, text.width, note_height)).text(library.note, m.detail, m.muted, TextAlign::Start).text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
    }
}

fn paint_menu_label<O: Copy + Eq + Hash>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, label: &str, cell: Rect, state: Interaction) {
    let style = ctk::MenuButtonCatalog::menu_button_style(theme, CapyMenuButton::Flat, ctx.tone, state);
    let size = theme.metrics.icon.chevron;
    let text = ctx.measure_text(label, style.text, None).width.ceil();
    let x = cell.x + ((cell.width - text - size) * 0.5).round();
    ctx.declare(Rect::new(x, cell.y + ((cell.height - style.text.line_height) * 0.5).round(), text, style.text.line_height))
        .text(label, style.text, style.text_color, TextAlign::Start).max_lines(Some(1)).finish();
    ctx.declare(Rect::new(x + text, cell.y + ((cell.height - size) * 0.5).round(), size, size)).icon(style.dropdown_icon, style.chevron_color, None).finish();
}

#[allow(clippy::too_many_arguments)]
fn paint_chips<O: Copy + Eq + Hash, I: Copy + Hash>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, m: &Metrics, binding: &mut FormBinding<'_, O, I>,
    id: I, (area, hit_height): (Rect, f32), visible: Rect, cells: Vec<(Rect, &FormEntry<'_>)>) {
    for (index, (cell, entry)) in cells.into_iter().enumerate() {
        let cell = cell.translate(area.x, area.y);
        let hit_rect = if hit_height > cell.height {
            Rect::new(cell.x, area.y, cell.width, hit_height)
        } else {
            cell
        };
        paint_visible(ctx, binding, hit_rect, visible, |ctx, binding| {
            let state = bind_control(ctx, binding, FormPart { item: id, target: FormTarget::Option(index) }, hit_rect, entry.enabled,
                MountedFocus::Button, |r| choice_node(Role::Tab, entry, r));
            let button = Button::new(m.chip_class(), cell).label(entry.label).state(state.with(Interaction::SELECTED, entry.selected));
            match entry.icon {
                Some(icon) => button.icon(ctk_scene::IconId::intern(icon).as_str()),
                None => button,
            }.paint(ctx, theme);
            if entry.marked {
                let dot = m.label.line_height * 0.4;
                ctx.declare(Rect::new(cell.max_x() - m.pad - dot, cell.y + (cell.height - dot) * 0.5, dot, dot))
                    .circle().fill(theme.palette.accent).finish();
            }
        });
    }
}

fn clip_card_to_viewport(card: Rect, visible: Rect, radius: f32) -> Option<(Rect, Radii)> {
    if visible.is_empty() {
        return Some((card, Radii::uniform(radius)));
    }
    if card.intersect(visible.expand(radius)).is_empty() {
        return None;
    }
    let top_clipped = card.y < visible.y - radius;
    let top = if top_clipped { visible.y } else { card.y };
    let top_r = if top_clipped { 0.0 } else { radius };
    let max_bottom = top + visible.height + radius;
    let bot_clipped = card.max_y() > visible.max_y() + radius || card.max_y() > max_bottom;
    let bottom = if bot_clipped {
        card.max_y().min(visible.max_y().max(top)).min(max_bottom)
    } else {
        card.max_y()
    };
    let bot_r = if bot_clipped { 0.0 } else { radius };
    let height = (bottom - top).max(0.0);
    (height > 0.0).then_some((Rect::new(card.x, top, card.width, height), Radii::new(top_r, top_r, bot_r, bot_r)))
}

pub(crate) fn paint_card<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, card: Rect, radius: f32) {
    paint_card_radii(ctx, theme, card, Radii::uniform(radius));
}

fn paint_card_radii<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, card: Rect, radii: Radii) {
    let c = &theme.palette;
    ctx.box_shadows(card, radii, &[
        BoxShadow { color: c.card_ring, offset: [0.0; 2], blur: 0.0, spread: 1.0 },
        BoxShadow { color: c.card_shadow, offset: [0.0, 1.0], blur: 3.0, spread: 1.0 },
        BoxShadow { color: c.card_far_shadow, offset: [0.0, 2.0], blur: 6.0, spread: 2.0 },
    ]);
    ctx.declare(card).radii(radii).fill(c.card).finish();
}

fn paint_chip<O>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, chip: &FormChip<'_>, cell: Rect, state: Interaction, layout: SwatchLayout) {
    let c = &theme.palette;
    if layout == SwatchLayout::Grid {
        let ring = if chip.selected || state.is_focus_visible() { Border::new(c.accent, theme.metrics.border.selected) } else { Border::new(c.border, theme.metrics.border.thin) };
        ctx.declare(cell).radii(Radii::uniform(theme.metrics.radius.control)).fill(theme.state_tint(chip.swatch.color, state, 0.08, 0.16)).border(ring).finish();
        return;
    }
    let f = &theme.metrics.form;
    let ring = Border::new(c.text.with_alpha(f.swatch_ring_opacity), 1.0);
    if let Some(alphas) = chip.swatch.glass {
        paint_glass_preview(ctx, theme, cell, alphas[usize::from(c.dark)], state);
    } else {
        let fill = if chip.swatch.color.0[3] > 0.0 { chip.swatch.color } else { c.text.with_alpha(f.swatch_empty_opacity) };
        ctx.declare(cell).circle().fill(theme.state_tint(fill, state, 0.08, 0.16)).border(ring).finish();
    }
    if chip.selected || state.is_focus_visible() {
        let outline = cell.expand(f.swatch_outline[0] + f.swatch_outline[1]);
        ctx.declare(outline).circle().border(Border::new(c.text, f.swatch_outline[1])).finish();
    }
    let icon = chip.icon.or(chip.selected.then_some("check"));
    if let Some(icon) = icon {
        let size = theme.metrics.icon.md;
        let r = Rect::new(cell.x + ((cell.width - size) * 0.5).round(), cell.y + ((cell.height - size) * 0.5).round(), size, size);
        ctx.declare(r).icon_id(ctk_scene::IconId::intern(icon), chip.ink.unwrap_or(c.text), Some(size)).finish();
    }
}

fn paint_glass_preview<O>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, cell: Rect, alpha: f32, state: Interaction) {
    let see_through = alpha < 1.0;
    if see_through {
        let [light, shade] = layer_ui::TRANSPARENCY_CHECKER.map(|gray| Color::from_rgb_u8(gray.0, 1.0).0);
        ctx.declare(cell).circle().fill_style(FillStyle::checker(cell.width / GLASS_CHECKS, light, shade)).finish();
    }
    let tint = GLASS_TINT[usize::from(theme.palette.dark)];
    ctx.declare(cell).circle().fill(Color::rgba(tint, tint, tint, alpha)).finish();
    if see_through {
        let sheen = GradientStops::two([1.0, 1.0, 1.0, (GLASS_SHEEN[0] + GLASS_SHEEN[1] * (1.0 - alpha)).min(1.0)], [1.0, 1.0, 1.0, 0.0]);
        ctx.declare(cell).circle().fill_style(FillStyle::radial(GLASS_SHEEN_CENTER, 0.5, sheen)).finish();
    }
    ctx.declare(cell).circle().fill(theme.state_tint(Color::TRANSPARENT, state, 0.08, 0.16)).border(Border::new(GLASS_RING, 1.0)).finish();
}

const GLASS_CHECKS: f32 = 4.0;
const GLASS_TINT: [f32; 2] = [0.8, 0.55];
const GLASS_SHEEN: [f32; 2] = [0.25, 1.2];
const GLASS_SHEEN_CENTER: [f32; 2] = [0.32, 0.26];
const GLASS_RING: Color = Color::rgba(0.5, 0.5, 0.5, 0.45);

fn paint_nav_entry<O>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, m: &Metrics, entry: &FormEntry<'_>, cell: Rect, state: Interaction) {
    let c = &theme.palette;
    let base = if entry.selected { m.fg.with_alpha(m.fg.0[3] * NAV_SELECTED) } else { Color::TRANSPARENT };
    let fill = theme.state_tint(base, state, NAV_HOVER, NAV_PRESS);
    let border = if state.is_focus_visible() { Border::new(c.accent, theme.metrics.border.selected) } else { Border::NONE };
    ctx.declare(cell).radius(if m.panel { m.f.panel_nav_radius } else { m.f.nav_row_radius }).fill(fill).border(border).finish();
    let ink = if entry.enabled { m.fg } else { m.off };
    let size = m.lead_icon(theme);
    let mut x = cell.x + m.nav_row_pad();
    if let Some(icon) = entry.icon {
        ctx.declare(Rect::new(x, cell.y + ((cell.height - size) * 0.5).round(), size, size)).icon_id(ctk_scene::IconId::intern(icon), ink, Some(size)).finish();
        x += size + m.nav_icon_gap();
    }
    if let Some(swatch) = entry.swatch {
        ctx.declare(Rect::new(x, cell.y + ((cell.height - size) * 0.5).round(), size, size)).radius(size * 0.5).fill(swatch.color).finish();
        x += size + m.nav_icon_gap();
    }
    let dot_reserve = if entry.marked { BRUSH_SETTING_DOT_SIZE + m.gap } else { 0.0 };
    let width = (cell.max_x() - m.nav_row_pad() - dot_reserve - x).max(0.0);
    let label_h = if m.panel {
        ctx.measure_text(entry.label, m.label, Some(width)).height.clamp(m.label.line_height, m.label.line_height * 2.0)
    } else {
        m.label.line_height
    };
    let lines = label_h + if entry.detail.is_empty() { 0.0 } else { m.subtitle.line_height };
    let top = cell.y + ((cell.height - lines) * 0.5).round();
    ctx.declare(Rect::new(x, top, width, label_h)).text(entry.label, m.label, ink, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis).max_lines(Some(if m.panel { 2 } else { 1 })).finish();
    if !entry.detail.is_empty() {
        ctx.declare(Rect::new(x, top + label_h, width, m.subtitle.line_height)).text(entry.detail, m.subtitle, m.dim, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
    }
    if entry.marked {
        let dot = BRUSH_SETTING_DOT_SIZE;
        ctx.declare(Rect::new(cell.max_x() - m.nav_row_pad() - dot, cell.y + ((cell.height - dot) * 0.5).round(), dot, dot))
            .circle().fill(c.accent).finish();
    }
}

const NAV_SELECTED: f32 = 0.10;
const NAV_HOVER: f32 = 0.07;
const NAV_PRESS: f32 = 0.16;

fn paint_tile<O>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, m: &Metrics, entry: &FormEntry<'_>, cell: Rect, state: Interaction, size: TileSize) {
    let c = &theme.palette;
    let (radius, stage_radius, stage_fill) = match size {
        TileSize::Medium => (m.f.paper_tile_radius[0], m.f.paper_tile_radius[1], c.text.with_alpha(c.text.0[3] * m.f.paper_stage_fill)),
        TileSize::Large => (m.f.preset_tile_radius, theme.metrics.radius.control, c.paper_tile_fill),
        _ => (theme.metrics.radius.surface, theme.metrics.radius.control, c.paper_tile_fill),
    };
    let ring = if entry.selected || state.is_focus_visible() { Border::new(c.accent, m.f.tile_ring) } else { Border::NONE };
    ctx.declare(cell).radii(Radii::uniform(radius)).fill(theme.state_tint(Color::TRANSPARENT, state, 0.08, 0.16)).border(ring).finish();
    let pad = m.f.stage_pad;
    let stage = Rect::new(cell.x + pad, cell.y + pad, cell.width - pad * 2.0, m.stage_height(cell.width) - pad);
    let texture = entry.image.filter(|_| size == TileSize::Medium && !entry.mask);
    if let Some(texture) = texture {
        let side = stage.width.min(stage.height);
        let image = Rect::new(stage.x + ((stage.width - side) * 0.5).round(), stage.y + ((stage.height - side) * 0.5).round(), side, side);
        ctx.declare(image).radii(Radii::uniform(stage_radius)).image(texture, [0.0, 0.0, 1.0, 1.0], Color::WHITE).finish();
    } else {
        ctx.declare(stage).radii(Radii::uniform(stage_radius)).fill(stage_fill).finish();
    }
    if let Some(texture) = entry.image.filter(|_| texture.is_none()) {
        let side = stage.width.min(stage.height) - m.gap;
        let image = Rect::new(stage.x + (stage.width - side) * 0.5, stage.y + (stage.height - side) * 0.5, side, side);
        let ink = if entry.mask { c.brush_ink } else { Color::WHITE };
        ctx.declare(image).radii(Radii::uniform(theme.metrics.radius.xs)).image(texture, [0.0, 0.0, 1.0, 1.0], ink).finish();
    } else if let Some(swatch) = entry.swatch {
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

#[derive(Clone, Copy)]
struct ParagraphSpan {
    start: usize,
    end: usize,
    y: f32,
    height: f32,
    measured: bool,
}

struct DocumentLayout {
    paragraphs: Vec<ParagraphSpan>,
    width: f32,
    text_style: TypeStyle,
    total_height: f32,
}

impl DocumentLayout {
    fn index_paragraphs(text: &str) -> Vec<ParagraphSpan> {
        let mut out = Vec::new();
        let mut start = 0usize;
        for (idx, byte) in text.bytes().enumerate() {
            if byte == b'\n' {
                let end = if idx > start && text.as_bytes()[idx - 1] == b'\r' { idx - 1 } else { idx };
                out.push(ParagraphSpan { start, end, y: 0.0, height: 0.0, measured: false });
                start = idx + 1;
            }
        }
        out.push(ParagraphSpan { start, end: text.len(), y: 0.0, height: 0.0, measured: false });
        out
    }

    fn prepare(&mut self, text: &str, content_w: f32, style: TypeStyle) {
        let width_same = (self.width - content_w).abs() < 0.5;
        let style_same = (self.text_style.size - style.size).abs() < 0.01
            && (self.text_style.line_height - style.line_height).abs() < 0.01
            && (self.text_style.weight - style.weight).abs() < 0.01;
        if width_same && style_same && self.total_height > 0.0 {
            return;
        }
        self.width = content_w;
        self.text_style = style;
        let min_h = style.line_height.max(style.size * 1.2);
        let chars_per_line = (content_w / (style.size * 0.52).max(1.0)).max(1.0);
        let mut y = 0.0_f32;
        for span in &mut self.paragraphs {
            let slice = &text[span.start..span.end];
            let lines = if slice.is_empty() {
                1.0
            } else {
                (slice.chars().count() as f32 / chars_per_line).ceil().max(1.0)
            };
            span.y = y;
            span.height = lines * min_h;
            span.measured = false;
            y += span.height;
        }
        self.total_height = y.max(min_h);
    }
}

pub struct DocumentText {
    text: Arc<str>,
    layout: RefCell<DocumentLayout>,
}

impl DocumentText {
    pub fn new(text: Arc<str>) -> Self {
        let paragraphs = DocumentLayout::index_paragraphs(&text);
        Self {
            text,
            layout: RefCell::new(DocumentLayout {
                paragraphs,
                width: 0.0,
                text_style: TypeStyle { size: 0.0, line_height: 0.0, weight: 0.0 },
                total_height: 0.0,
            }),
        }
    }

    pub fn set_text(&mut self, text: Arc<str>) {
        if Arc::ptr_eq(&self.text, &text) {
            return;
        }
        let paragraphs = DocumentLayout::index_paragraphs(&text);
        self.text = text;
        let mut layout = self.layout.borrow_mut();
        layout.paragraphs = paragraphs;
        layout.width = 0.0;
        layout.total_height = 0.0;
    }

    pub fn height_for_width(&self, width: f32, pad_x: f32, pad_y: f32, style: TypeStyle) -> f32 {
        let content_w = (width - pad_x * 2.0).max(16.0);
        let mut layout = self.layout.borrow_mut();
        layout.prepare(&self.text, content_w, style);
        layout.total_height + pad_y * 2.0
    }

    fn paint<O>(&self, ctx: &mut PaintCtx<'_, LocalHit, O>, area: Rect, visible: Rect, pad: [f32; 2], style: TypeStyle, color: Color) {
        let content_w = (area.width - pad[0] * 2.0).max(16.0);
        let content_x = area.x + pad[0];
        let content_y = area.y + pad[1];
        let local_top = if visible.is_empty() { 0.0 } else { (visible.y - content_y).max(0.0) };
        let local_bottom = if visible.is_empty() { area.height } else { (visible.max_y() - content_y).max(local_top) };

        let mut layout = self.layout.borrow_mut();
        layout.prepare(&self.text, content_w, style);
        let min_h = style.line_height.max(style.size * 1.2);
        let mut idx = layout.paragraphs.partition_point(|span| span.y + span.height < local_top);
        let mut pending_delta = 0.0_f32;
        while idx < layout.paragraphs.len() && layout.paragraphs[idx].y + pending_delta <= local_bottom {
            layout.paragraphs[idx].y += pending_delta;
            if !layout.paragraphs[idx].measured {
                let span = layout.paragraphs[idx];
                let slice = &self.text[span.start..span.end];
                let actual_h = if slice.is_empty() {
                    min_h
                } else {
                    let req = TextMeasureRequest::new(slice, TextStyle::from(style).with_wrap(TextWrap::WordChar))
                        .with_max_width(Some(content_w));
                    ctx.measure_styled_text(req).height.max(min_h)
                };
                let delta = actual_h - layout.paragraphs[idx].height;
                layout.paragraphs[idx].height = actual_h;
                layout.paragraphs[idx].measured = true;
                if delta.abs() > 0.5 {
                    pending_delta += delta;
                }
            }
            let span = layout.paragraphs[idx];
            if span.y + span.height >= local_top && span.y <= local_bottom {
                let slice = &self.text[span.start..span.end];
                if !slice.is_empty() {
                    let para_rect = Rect::new(content_x, content_y + span.y, content_w, span.height);
                    ctx.declare(para_rect)
                        .text(slice, style, color, TextAlign::Start)
                        .text_wrap(TextWrap::WordChar)
                        .max_lines(None)
                        .finish();
                }
            }
            idx += 1;
        }
        if pending_delta.abs() > 0.5 {
            for later in &mut layout.paragraphs[idx..] {
                later.y += pending_delta;
            }
            layout.total_height = (layout.total_height + pending_delta).max(min_h);
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum FormValue<'a> {
    Text(&'a str),
    Edit(&'a str),
    Draft(&'a str),
    Search(&'a str),
    FocusedSearch(&'a str),
    KeySearch(&'a str),
    Scrub(&'a str),
    Number(&'a NumericControl, f64),
    Document(&'a Arc<str>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum FormEvent<I> {
    Text(I, TextFieldEvent),
    Number(I, f64),
    Slide(I, PointerPhase, f32, PressId),
    Escape(Option<(I, String)>),
    Press(NodeId),
    Reorder { item: I, from: usize, to: usize },
    ReorderCards { item: I, order: Vec<u64> },
    Contact { item: I, phase: PointerPhase, point: [f32; 2], start: [f32; 2], rect: Rect, source: PointerSource, secondary: bool, double_first: Option<[f32; 2]>, press: Option<PressId> },
    Reset(I),
    Scrub { item: I, phase: PointerPhase, pixels: f32, modifiers: KeyModifiers },
    Step { item: I, steps: f32, modifiers: KeyModifiers },
    Key { item: I, key: KeyPress },
    Clipboard(ctk::text_edit::ClipboardCommand),
}

struct FieldPress<I> { item: I, drag: ctk::ScrubDrag }

#[derive(Clone, Copy)]
struct SurfacePress<I> { item: I, rect: Rect, start: [f32; 2], secondary: bool, label: bool }

type Numbers<I> = HashMap<I, (NumericControl, f64)>;

pub struct FormPress<'a, I> {
    pub part: FormPart<I>,
    pub rect: Rect,
    pub slider: Option<(&'a NumericControl, f32)>,
    pub reorder: Option<(Vec<(usize, Rect)>, usize)>,
}

/// ```compile_fail,E0624
/// let mut host = layer_ui_kit::components::form::FormHost::<u8>::default();
/// let event = ctk::PointerEvent::touch(1, ctk::PointerPhase::Move, [4.0; 2], [10.0; 2], 0);
/// let _ = host.drag(&event);
/// ```
/// ```compile_fail,E0624
/// let mut host = layer_ui_kit::components::form::FormHost::<u8>::default();
/// let event = ctk::PointerEvent::touch(1, ctk::PointerPhase::Down, [4.0; 2], [10.0; 2], 0);
/// let _ = host.slide(None, &event, || 0);
/// ```
/// ```
/// let mut host = layer_ui_kit::components::form::FormHost::<u8>::default();
/// let event = ctk::PointerEvent::touch(1, ctk::PointerPhase::Down, [4.0; 2], [10.0; 2], 0);
/// assert!(!host.input(None, &event, None, || 0).consumed);
/// ```
pub struct FormHost<I: Eq + Hash> {
    fields: HashMap<I, TextField>,
    documents: HashMap<I, DocumentText>,
    numbers: Numbers<I>,
    sliders: SliderGroup<I, NumericControl>,
    scroll: ScrollView,
    parent_scrolls: Vec<(u64, u8, ScrollView)>,
    layer_scroll: ScrollView,
    strip_scroll: ScrollView,
    drag: Option<(I, OrderedListDrag)>,
    card_drag: Box<CardDragHost<I>>,
    last_pulse: Cell<u64>,
    last_ack: u64,
    contact: PressMap<SurfacePress<I>>,
    page: (u64, u8),
    rail_page: u64,
    direction: std::cmp::Ordering,
    images: ctk::AsyncResults<u64, u64>,
    scrubs: HashSet<I>,
    key_searches: HashSet<I>,
    key_searched: Option<I>,
    committed: HashMap<I, String>,
    press: PressMap<FieldPress<I>>,
    swipe: Option<PageSwipeBack>,
}

#[derive(Clone, Debug)]
struct PageSwipeBack { swipe: ctk::DirectSwipe<u64>, press: Option<PressId>, spec: ctk::SettleSpec, vertical: bool, back: Option<bool> }

impl<I: Eq + Hash> Default for FormHost<I> {
    fn default() -> Self {
        Self {
            fields: HashMap::new(), documents: HashMap::new(), numbers: HashMap::new(), sliders: SliderGroup::default(), scroll: page_scroll("form", 0), parent_scrolls: Vec::new(), drag: None, card_drag: Box::default(), last_pulse: Cell::new(0), last_ack: 0, contact: PressMap::new(),
            layer_scroll: page_scroll("form-layer", 0), strip_scroll: page_scroll("form-strip", 0), page: (0, 0), rail_page: 0, direction: std::cmp::Ordering::Equal, images: ctk::AsyncResults::default(), scrubs: HashSet::new(), key_searches: HashSet::new(), key_searched: None, committed: HashMap::new(), press: PressMap::new(), swipe: None,
        }
    }
}

fn page_scroll(role: &str, page: u64) -> ScrollView {
    ScrollView::new(ScrollAreaKey(ctk::hash_key((role, page)))).with_zero_crossing_rebuild()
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
    pub fn sync<'a>(&mut self, page: (u64, u8), values: impl IntoIterator<Item = (I, FormValue<'a>)>, focused: Option<NodeId>, font_size: f32) -> Option<I> {
        self.sync_with_rail(page, page.0, values, focused, font_size)
    }

    pub fn sync_with_rail<'a>(&mut self, (page, depth): (u64, u8), rail_page: u64, values: impl IntoIterator<Item = (I, FormValue<'a>)>, focused: Option<NodeId>, font_size: f32) -> Option<I> {
        if self.page.0 != page {
            self.direction = depth.cmp(&self.page.1);
            let left = std::mem::replace(&mut self.scroll, page_scroll("form", page));
            if self.direction == std::cmp::Ordering::Greater {
                self.parent_scrolls.push((self.page.0, self.page.1, left));
            } else if let Some(index) = self.parent_scrolls.iter().position(|&(key, level, _)| (key, level) == (page, depth)) {
                self.scroll = self.parent_scrolls.swap_remove(index).2;
            }
            self.parent_scrolls.retain(|&(_, level, _)| level < depth);
            self.swipe = self.swipe.take().filter(|swipe| swipe.back == Some(true) && swipe.swipe.payload == self.page.0);
            self.card_drag.clear();
            let _ = self.sliders.cancel(|_, _, _, _| Option::<()>::None);
            let _ = self.sliders.discard_optimistic_where(|_| true);
        }
        if self.rail_page != rail_page {
            self.layer_scroll = page_scroll("form-layer", rail_page);
            self.strip_scroll = page_scroll("form-strip", rail_page);
            self.rail_page = rail_page;
        }
        self.page = (page, depth);
        self.numbers.clear();
        self.scrubs.clear();
        self.key_searches.clear();
        self.committed.clear();
        let mut live = Vec::new();
        let mut live_documents = Vec::new();
        let mut drafted = None;
        for (id, value) in values {
            if let FormValue::Document(text) = value {
                live_documents.push(id);
                let doc = self.documents.entry(id).or_insert_with(|| DocumentText::new(Arc::clone(text)));
                doc.set_text(Arc::clone(text));
                continue;
            }
            live.push(id);
            let draft = matches!(value, FormValue::Draft(_));
            let search = matches!(value, FormValue::FocusedSearch(_));
            let (kind, text) = match value {
                FormValue::Text(text) | FormValue::Draft(text) => (TextFieldKind::Text, text.to_owned()),
                FormValue::Edit(text) => {
                    self.committed.insert(id, text.to_owned());
                    (TextFieldKind::Text, text.to_owned())
                }
                FormValue::Scrub(text) => {
                    self.scrubs.insert(id);
                    self.committed.insert(id, text.to_owned());
                    (TextFieldKind::Text, text.to_owned())
                }
                FormValue::Search(text) | FormValue::FocusedSearch(text) => (TextFieldKind::Search, text.to_owned()),
                FormValue::KeySearch(text) => {
                    self.key_searches.insert(id);
                    (TextFieldKind::Search, text.to_owned())
                }
                FormValue::Number(control, value) => {
                    self.numbers.insert(id, (control.clone(), value));
                    (TextFieldKind::Number, control.resolve(value, NumericOperation::Format).map(|v| v.edit).unwrap_or_default())
                }
                FormValue::Document(_) => unreachable!(),
            };
            let field = self.fields.entry(id).or_insert_with(|| TextField::new(kind));
            if (draft || search) && !field.is_open() { drafted.get_or_insert(id); }
            let searched = self.key_searched == Some(id) && field.value() != text;
            if searched { self.key_searched = None; }
            if !field.is_open() || searched || (!draft && !field.focused_by(focused) && field.value() != text) {
                field.open(&text, font_size, 1.0);
                if search { field.move_to_end(); }
            }
        }
        self.fields.retain(|id, _| live.contains(id));
        self.documents.retain(|id, _| live_documents.contains(id));
        drafted
    }

    pub fn field(&self, id: I) -> Option<&TextField> { self.fields.get(&id) }
    pub fn document(&self, id: I) -> Option<&DocumentText> { self.documents.get(&id) }
    pub fn is_scrub(&self, id: &I) -> bool { self.scrubs.contains(id) }
    pub fn slider_value(&self, id: I, value: f32) -> f32 { self.sliders.optimistic_value(&id).unwrap_or(value) }
    pub fn set_slider_value(&mut self, id: I, value: f32, release_seq: Option<u64>) { self.sliders.set_optimistic_value(id, value, release_seq); }
    pub fn discard_slider_value(&mut self, id: &I) -> bool { self.sliders.discard_optimistic_where(|item| item == id) }
    pub fn discard_all_sliders(&mut self) -> bool { self.sliders.discard_optimistic_where(|_| true) }

    pub fn acknowledge(&mut self, acked_action_seq: u64, now_ns: u64, card_keys: impl FnOnce(I) -> Option<Vec<u64>>) -> bool {
        self.last_ack = acked_action_seq;
        let sliders = self.sliders.reconcile(acked_action_seq);
        let cards = self.card_drag.sync(acked_action_seq, now_ns, card_keys);
        sliders || cards
    }
    pub fn card_drag(&self) -> &CardDragHost<I> { &self.card_drag }
    pub fn highlights(&self) -> &Cell<u64> { &self.last_pulse }

    fn slide(&mut self, pressed: Option<(FormPart<I>, Rect, &NumericControl, f32)>, event: &PointerEvent, release_seq: impl FnOnce() -> u64)
        -> Option<Update<FormEvent<I>>> {
        let hit = pressed.filter(|(part, ..)| part.target == FormTarget::Slider)
            .map(|(part, track, meta, value)| (part.item, track, meta.clone(), value));
        let hit = hit.as_ref().map(|(id, track, meta, value)| SliderHit { id, track: *track, vertical: false, value: *value, meta });
        self.sliders.handle_pointer(event, hit, release_seq,
            |numeric, current, fraction| numeric.resolve_position(f64::from(current), fraction) as f32,
            |id, phase, value, press| Some(FormEvent::Slide(*id, phase, value, press)))
    }

    pub fn image(&self, key: u64) -> Option<u64> { self.images.get(&key).copied() }

    pub fn set_image(&mut self, key: u64, texture: u64) {
        self.images.retain(|other, existing| *other == key || *existing != texture);
        self.images.insert(key, texture);
    }
    pub fn scroll(&self) -> &ScrollView { &self.scroll }
    pub fn scroll_views(&self) -> [&ScrollView; 3] { [&self.scroll, &self.layer_scroll, &self.strip_scroll] }
    pub fn scroll_views_mut(&mut self) -> [&mut ScrollView; 3] { [&mut self.scroll, &mut self.layer_scroll, &mut self.strip_scroll] }
    pub fn page(&self, transform: TransformId) -> ctk::DialogPage { ctk::DialogPage { key: self.page.0, direction: self.direction, transform } }

    pub fn press_swipe(&mut self, origin: [f32; 2], travel: f32, sheet: bool, device_ns: u64, now_ns: u64) {
        self.begin_swipe(None, origin, travel, sheet, device_ns, now_ns);
    }

    pub fn press_swipe_owned(&mut self, press: PressId, origin: [f32; 2], travel: f32, sheet: bool, device_ns: u64, now_ns: u64) {
        self.begin_swipe(Some(press), origin, travel, sheet, device_ns, now_ns);
    }

    fn begin_swipe(&mut self, press: Option<PressId>, origin: [f32; 2], travel: f32, sheet: bool, device_ns: u64, now_ns: u64) {
        let motion = crate::theme::CAPY_METRICS.motion;
        let spec = if sheet {
            ctk::SettleSpec::stops(vec![0.0, travel], motion.bottom_sheet, 300.0).overshooting_below(travel * 0.1)
        } else {
            ctk::SettleSpec::stops(vec![0.0, travel], motion.navigation, 300.0)
        };
        let swipe = ctk::DirectSwipe::press(self.page.0, origin[usize::from(sheet)], 1.0, 0.0, device_ns, now_ns);
        self.swipe = Some(PageSwipeBack { swipe, press, spec, vertical: sheet, back: None });
    }

    pub fn drag_swipe(&mut self, at: [f32; 2], device_ns: u64, now_ns: u64, reduced: bool) -> bool {
        self.swipe.as_mut().is_some_and(|s| s.swipe.drag(&s.spec, at[usize::from(s.vertical)], device_ns, now_ns, reduced).is_some())
    }

    pub fn swipe_pointer(&mut self, event: &ctk::PointerEvent, reduced: bool) -> ctk::SwipeStep {
        let Some(swipe) = self.swipe.as_mut().filter(|s| s.press.is_none_or(|p| event.belongs_to(p))) else {
            return ctk::SwipeStep::Ignored;
        };
        let step = swipe.swipe.pointer_immediate_cancel(&swipe.spec, event, event.pos[usize::from(swipe.vertical)], reduced);
        match step {
            ctk::SwipeStep::Released { index, .. } => swipe.back = Some(index > 0),
            ctk::SwipeStep::Cancelled => swipe.back = Some(false),
            ctk::SwipeStep::Ignored | ctk::SwipeStep::Held | ctk::SwipeStep::Moved => {}
        }
        step
    }

    pub fn swiping(&self) -> bool { self.swipe.as_ref().is_some_and(|swipe| swipe.swipe.is_held()) }
    pub fn swiping_by(&self, event: &PointerEvent) -> bool {
        self.swipe.as_ref().is_some_and(|swipe| swipe.swipe.is_held() && swipe.press.is_none_or(|p| event.belongs_to(p)))
    }

    pub fn page_swipe(&self) -> ctk::PageSwipe {
        match self.swipe.as_ref() {
            None => ctk::PageSwipe::Rest,
            Some(swipe) => ctk::PageSwipe::Active {
                settle: swipe.swipe.settle(),
                back: swipe.back,
                left: swipe.swipe.payload != self.page.0,
            },
        }
    }
    pub fn layer_scroll(&self) -> &ScrollView { &self.layer_scroll }
    pub fn strip_scroll(&self) -> &ScrollView { &self.strip_scroll }
    pub fn strip_scroll_mut(&mut self) -> &mut ScrollView { &mut self.strip_scroll }
    pub fn has_contact(&self) -> bool { self.contact.values().any(|c| !c.label) }
    pub fn typed_revision(&self) -> u64 { self.fields.values().fold(0, |sum, field| sum.wrapping_add(field.revision())) }
    pub fn has_slider_drag(&self) -> bool { self.sliders.is_dragging() }
    pub fn cancel_slider_drag(&mut self) -> Option<Update<FormEvent<I>>> {
        self.sliders.is_dragging().then(|| self.sliders.cancel(|id, phase, value, press| Some(FormEvent::Slide(*id, phase, value, press))))
    }
    pub fn cancel_brush_contact(&mut self) {
        let _ = self.sliders.cancel(|_, _, _, _| None::<()>);
        let _ = self.sliders.discard_optimistic_where(|_| true);
        self.contact.clear();
        self.press.clear();
    }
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

    pub fn input(&mut self, pressed: Option<FormPress<'_, I>>, event: &PointerEvent, focused: Option<NodeId>, seq: impl FnOnce() -> u64) -> Update<FormEvent<I>> {
        let mut seq = Some(seq);
        if let Some(drag) = self.card_drag.input(pressed.as_ref().map(|p| (p.part, p.rect)), event, &mut self.scroll, self.last_ack, || seq.take().expect("seq once")()) {
            return drag;
        }
        if let Some(drag) = self.drag(event) { return drag; }
        let lift = (!event.yields_to(self.drag.as_ref().map(|(_, drag)| drag.press_id()))).then(|| pressed.as_ref().and_then(|press| match press.part.target {
            FormTarget::Grip(row) if Pickup::Immediate.lifts(event) => Some(row),
            FormTarget::Option(row) if Pickup::Hold.lifts(event) => Some(row),
            _ => None,
        }.zip(press.reorder.clone()).map(|(from, (rows, count))| (press.part.item, from, rows, count)))).flatten();
        if let Some(lift) = lift.and_then(|(item, from, rows, count)| self.lift(item, from, rows, count, event)) { return lift; }
        let slider = pressed.as_ref().and_then(|press| press.slider.map(|(numeric, value)| (press.part, press.rect, numeric, value)));
        if let Some(slide) = self.slide(slider, event, || seq.take().expect("seq once")()) { return slide; }
        self.pointer(pressed.map(|press| (press.part, press.rect)), event, focused)
    }

    fn pointer(&mut self, pressed: Option<(FormPart<I>, Rect)>, event: &PointerEvent, focused: Option<NodeId>) -> Update<FormEvent<I>> {
        let contact = |held: SurfacePress<I>, secondary, double_first, press| FormEvent::Contact {
            item: held.item, phase: event.phase, point: event.pos, start: held.start, rect: held.rect, source: event.source, secondary, double_first, press,
        };
        if let Some((part, rect)) = pressed.filter(|(part, _)| event.phase == PointerPhase::Down && matches!(part.target, FormTarget::Surface | FormTarget::Label)) {
            if self.contact.held_by_other(event) { return Update::consumed(); }
            self.contact.clear();
            let label = part.target == FormTarget::Label;
            let secondary = !label && matches!(event.source, PointerSource::Mouse { button: MouseButton::Secondary });
            if label && event.is_double_click() { return Update::intent(FormEvent::Reset(part.item)); }
            if label && event.source.contact_device().is_none() { return Update::consumed(); }
            let held = SurfacePress { item: part.item, rect, start: event.pos, secondary, label };
            if !label && !secondary && event.is_double_click() && let Some(first) = event.double_click_first() {
                return Update::intent(contact(held, false, Some(first), None));
            }
            let press = event.press_or_alloc();
            self.contact.insert(press, held);
            return if label { Update::consumed() } else { Update::intent(contact(held, secondary, None, Some(press))) }.with_capture();
        }
        if let Some(update) = self.scrub(pressed, event, focused) {
            return update;
        }
        if let Some(press) = self.contact.resolve(event)
            && let Some(&held) = self.contact.get(press)
        {
            return match event.phase {
                PointerPhase::Move => if held.label { Update::consumed() } else { Update::intent(contact(held, held.secondary, None, Some(press))) },
                PointerPhase::Up => {
                    let _ = self.contact.take(press);
                    if held.label && !held.rect.contains(event.pos) { return Update::consumed().with_release().veto_tap(); }
                    if held.label {
                        return (if event.is_double_click() { Update::intent(FormEvent::Reset(held.item)) } else { Update::consumed() }).with_release();
                    }
                    let double_first = (!held.secondary && event.is_double_click()).then(|| event.double_click_first()).flatten();
                    Update::intent(contact(held, held.secondary, double_first, Some(press))).with_release()
                }
                PointerPhase::Cancel | PointerPhase::Leave => {
                    let _ = self.contact.take(press);
                    if held.label { Update::consumed() } else { Update::intent(contact(held, held.secondary, None, Some(press))) }.with_release()
                }
                PointerPhase::Down => Update::consumed(),
            };
        }
        let field = pressed.filter(|(part, _)| event.phase == PointerPhase::Down && part.target == FormTarget::Field).map(|(part, _)| part.item);
        let selection = match field {
            Some(item) => {
                if self.press.held_by_other(event) || self.fields.values().any(|field| event.yields_to(field.press_id())) {
                    return Update::consumed();
                }
                self.fields.get_mut(&item).map(|field| (item, field.pointer(event, true)))
            }
            None => self.fields.iter_mut().find(|(_, field)| event.belongs_to(field.press_id())).map(|(item, field)| (*item, field.pointer(event, false))),
        };
        selection.map_or_else(Update::ignored, |(item, update)| events(&self.numbers, item, update))
    }

    fn scrub(&mut self, pressed: Option<(FormPart<I>, Rect)>, event: &PointerEvent, focused: Option<NodeId>) -> Option<Update<FormEvent<I>>> {
        if event.phase == PointerPhase::Down {
            let (part, _) = pressed.filter(|(part, _)| part.target == FormTarget::Field && self.scrubs.contains(&part.item))?;
            if self.press.held_by_other(event) { return Some(Update::consumed()); }
            self.press.clear();
            if self.fields.get(&part.item).is_some_and(|field| field.focused_by(focused)) { return None; }
            self.press.insert(event.press_or_alloc(), FieldPress { item: part.item, drag: ctk::ScrubDrag::press(event) });
            return Some(Update::consumed().with_capture());
        }
        let press_id = self.press.resolve(event)?;
        let scrub = |item, phase, pixels| FormEvent::Scrub { item, phase, pixels, modifiers: event.modifiers };
        match event.phase {
            PointerPhase::Move => {
                let press = self.press.get_mut(press_id)?;
                Some(press.drag.drag(event)
                    .map_or_else(Update::consumed, |pixels| Update::intent(scrub(press.item, event.phase, pixels))))
            }
            PointerPhase::Up => {
                let press = self.press.take(press_id)?;
                if press.drag.moved() {
                    return Some(Update::intent(scrub(press.item, event.phase, press.drag.pixels(event.pos[1]))).with_release());
                }
                let node = event.activation().and_then(|_| self.fields.get_mut(&press.item).and_then(TextField::request_typing));
                Some(node.map_or_else(Update::consumed, |node| Update::consumed().with_focus(node)).with_release())
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                let press = self.press.take(press_id)?;
                let upd = if press.drag.moved() {
                    Update::intent(scrub(press.item, PointerPhase::Cancel, press.drag.pixels(event.pos[1])))
                } else {
                    Update::consumed()
                };
                Some(upd.with_release())
            }
            PointerPhase::Down => Some(Update::consumed()),
        }
    }

    pub fn key(&mut self, focused: Option<NodeId>, surface: Option<I>, key: &KeyPress, now_ns: u64) -> Update<FormEvent<I>> {
        let escape = dialog_key(key) == DialogKey::Escape;
        self.key_searched = None;
        if escape && self.card_drag.is_held() {
            let _ = self.card_drag.cancel(now_ns);
            return Update::consumed().with_release().with_rebuild();
        }
        if let Some(command) = ctk::text_edit::clipboard_command(key).filter(|_| focused_in(&mut self.fields, focused).is_none()) {
            return Update::intent(FormEvent::Clipboard(command));
        }
        if let Some(item) = surface.filter(|_| dialog_key(key) == DialogKey::Swallow) {
            return Update::intent(FormEvent::Key { item, key: key.clone() });
        }
        if let Some((item, field)) = focused_in(&mut self.fields, focused) {
            if escape && !field.is_composing() {
                if let Some(text) = self.committed.get(&item) {
                    let _ = field.set_text(text);
                    return Update::consumed().with_ime_changed();
                }
                self.key_searched = Some(item);
                return Update::intent(FormEvent::Escape(Some((item, field.value()))));
            }
            if self.key_searches.contains(&item) && !field.is_composing() && ctk::text_edit::shortcut_search_key(key) {
                self.key_searched = Some(item);
                return Update::intent(FormEvent::Key { item, key: key.clone() });
            }
            let steps = match key.keysym { KEYSYM_UP => 1.0, KEYSYM_DOWN => -1.0, _ => 0.0 };
            if steps != 0.0 && self.scrubs.contains(&item) && !field.is_composing() {
                return Update::intent(FormEvent::Step { item, steps, modifiers: key.modifiers });
            }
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

    fn lift(&mut self, item: I, from: usize, rows: Vec<(usize, Rect)>, count: usize, event: &PointerEvent) -> Option<Update<FormEvent<I>>> {
        let grab = rows.iter().find(|(index, _)| *index == from)?.1;
        let (&(first, top), &(last, bottom)) = (rows.first()?, rows.last()?);
        let pitch = (bottom.max_y() - top.y) / (last + 1 - first) as f32;
        let geometry = OrderedListGeometry { origin_y: top.y, first, pitch, count, midpoint_after: false, gap: None };
        self.drag = Some((item, OrderedListDrag::pickup(from, event, grab, geometry)));
        Some(Update::consumed().with_capture().with_rebuild())
    }

    fn drag(&mut self, event: &PointerEvent) -> Option<Update<FormEvent<I>>> {
        let (item, drag) = self.drag.as_mut().filter(|(_, drag)| drag.is_owned_by(event))?;
        let item = *item;
        let (mut update, step) = drag.track(event, &mut self.scroll);
        match step {
            Some(OrderedListStep::Dropped { from, to }) => {
                self.drag = None;
                if to != from && to != from + 1 { update.push_intent(FormEvent::Reorder { item, from, to }); }
            }
            Some(OrderedListStep::Cancelled) => self.drag = None,
            Some(OrderedListStep::Moved) | None => {}
        }
        Some(update)
    }

    pub fn ordered(&self, item: I) -> Option<OrderedDrag> {
        self.drag.as_ref().filter(|(drag_item, _)| *drag_item == item).map(|(_, drag)| drag.state())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::{Component, Components, Effect, KeyModifiers, SceneAssembly, ToggleCatalog, DialogCatalog};
    use ctk_scene::TransformTree;

    #[test]
    fn inline_width_keeps_the_row_whole_with_the_standard_gap_in_its_spacer() {
        struct Probe(f32, Vec<Rect>);
        impl Component for Probe {
            type Key = u8;
            type BuildCtx<'a> = CapyTheme;
            type EventCtx<'a> = ();
            type Target = ();
            type Msg = ();
            fn key(&self) -> u8 { 0 }
            fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, (), u8>) {
                let theme = inputs.current_frame();
                let action = |icon| FormAction { label: "", icon, text: false, flat: false, enabled: true };
                let option = |icon| FormOption { label: "", face: OptionFace::Icon(icon), selected: false, enabled: true };
                let cell = |id, label, control, caption, grow| FormCell { row: FormRow { id, label, description: "", control, enabled: true }, caption, grow, attached: false };
                let cells = vec![
                    cell(1u8, "Empfindlichkeit", FormControl::Actions(vec![action("layer-minus-symbolic"), action("layer-plus-symbolic")]), Caption::Before, 0.0),
                    cell(2, "", FormControl::Value(""), Caption::Hidden, 1.0),
                    cell(3, "Richtung", FormControl::Options(vec![option("layer-plus-symbolic"), option("layer-minus-symbolic")]), Caption::Before, 0.0),
                ];
                let form = Form { blocks: vec![FormBlock::Inline { cells, spacing: CellSpacing::Group }] };
                let FormBlock::Inline { cells, spacing } = &form.blocks[0] else { unreachable!() };
                self.0 = form.inline_width(out, theme, FormStyle::Panel);
                self.1 = form.inline_cells(out, theme, &Metrics::new(theme, FormStyle::Panel), cells, *spacing, self.0).0;
            }
        }
        let theme = CapyTheme::light_default();
        let mut assembly = SceneAssembly::new(TransformTree::new(), [800.0, 600.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(Probe(0.0, Vec::new()));
        comps.build_scene(&theme, [800.0, 600.0], 1.0, &mut assembly.splice_target());
        let rects = comps.get(&0).map(|probe| probe.1.clone()).expect("probe built");
        assert!(rects.iter().all(|rect| rect.y == rects[0].y), "one line at its inline width: {rects:?}");
        assert_eq!(rects[1].width, theme.metrics.spacing.sm, "the spacer keeps the standard gap: {rects:?}");
    }

    #[test]
    fn brush_column_single_line_rows_hold_their_control_at_every_tile_size() {
        struct Probe<'a>(Form<'a, u8>, Vec<FormLayout>);
        impl Component for Probe<'_> {
            type Key = u8;
            type BuildCtx<'a> = Vec<CapyTheme>;
            type EventCtx<'a> = ();
            type Target = ();
            type Msg = ();
            fn key(&self) -> u8 { 0 }
            fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, (), u8>) {
                self.1 = inputs.current_frame().iter().map(|theme| self.0.layout(out, theme, 360.0, FormStyle::BrushColumn)).collect();
            }
        }
        let row = |id, label, control| FormBlock::Row(FormRow { id, label, description: "", control, enabled: true });
        let form = Form { blocks: vec![row(1u8, "Angle follows", FormControl::Menu("Fixed")), row(2, "Pressure", FormControl::Switch(true))] };
        let scales = [layer_ui::TileStyle::Small, layer_ui::TileStyle::Medium, layer_ui::TileStyle::Large]
            .map(|style| layer_ui::DrawerScale::from_tile_height(style.size()[1]));
        let themes: Vec<CapyTheme> = scales.iter().map(|scale| CapyTheme::light_default().for_drawer(Some(*scale))).collect();
        let mut assembly = SceneAssembly::new(TransformTree::new(), [800.0, 600.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(Probe(form, Vec::new()));
        comps.build_scene(&themes, [800.0, 600.0], 1.0, &mut assembly.splice_target());
        let layouts = comps.get(&0).map(|probe| probe.1.clone()).expect("probe built");
        for (theme, layout) in themes.iter().zip(&layouts) {
            let control = theme.metrics.control_height;
            let heights: Vec<f32> = layout.slots.iter().map(|slot| slot.area.height).collect();
            assert!(heights.iter().all(|h| *h >= control), "rows {heights:?} must hold a {control} px control");
            assert!(heights.iter().all(|h| *h >= NUMBER_ROW_HEIGHT), "rows {heights:?} keep the editor's {NUMBER_ROW_HEIGHT} px pitch");
        }
    }

    #[test]
    fn phone_brush_editor_metrics_scale_brush_column_without_changing_desktop_for_drawer() {
        use crate::components::number_row::{EDITOR_PEN_HEIGHT, EDITOR_PEN_PAD_X};

        let desktop_medium = CapyTheme::dark_default().for_drawer(Some(layer_ui::DrawerScale::dialog()));
        let base = CapyTheme::dark_default();
        let phone = CapyTheme::dark_default().for_phone_sheet_scale(layer_ui::PhoneSheetScale::Controls);

        for (name, theme) in [("base", &base), ("desktop-medium", &desktop_medium)] {
            assert_eq!(theme.metrics.form.brush_slider_slots, ctk::SliderRowSlots::GTK, "{name}: slider slots");
            assert_eq!(theme.metrics.form.brush_slider_slots.row_height(), NUMBER_ROW_HEIGHT, "{name}: slider row height");
            assert_eq!(theme.metrics.form.editor_pen_button, [EDITOR_PEN_HEIGHT, EDITOR_PEN_PAD_X, 14.0], "{name}: pen button");
            assert_eq!(theme.metrics.form.chip_height, 24.0, "{name}: chip height");
            assert_eq!(theme.metrics.form.chip_strip_height, 0.0, "{name}: strip height");
            assert_eq!(theme.metrics.form.eye_width, 28.0, "{name}: eye width");
            assert_eq!(theme.metrics.form.input_button, 24.0, "{name}: input button");
            assert_eq!(theme.metrics.form.well_tile[0], 42.0, "{name}: well tile");
            assert_eq!((theme.metrics.prop_toggle_width, theme.metrics.prop_toggle_height, theme.metrics.prop_toggle_knob_diameter), (44.0, 26.0, 20.0), "{name}: switch");
        }

        let pm = &phone.metrics;
        assert_eq!(pm.form.brush_slider_slots, pm.slider_row_slots());
        assert_eq!(pm.form.brush_slider_slots.row_height(), 48.0);
        assert_eq!(pm.form.editor_pen_button, [32.0, 12.0, 19.0]);
        assert_eq!(pm.form.chip_height, pm.control_height);
        assert_eq!(pm.form.chip_strip_height, pm.drawer.chip_strip_height);
        assert_eq!(pm.form.eye_width, 37.0);
        assert_eq!(pm.form.input_button, 32.0);
        assert_eq!(pm.form.well_tile, [56.0, 5.0, 3.0]);
        assert_eq!((pm.prop_toggle_width, pm.prop_toggle_height, pm.prop_toggle_knob_diameter), (59.0, 35.0, 27.0));

        struct StripProbe(Option<(f32, f32)>);
        impl Component for StripProbe {
            type Key = u8;
            type BuildCtx<'a> = CapyTheme;
            type EventCtx<'a> = ();
            type Target = ();
            type Msg = ();
            fn key(&self) -> u8 { 0 }
            fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, (), u8>) {
                let theme = inputs.current_frame();
                let entry = |label| FormEntry {
                    label, detail: "", icon: None, swatch: None, image: None, image_key: None,
                    mask: false, selected: false, enabled: true, marked: false, warning: false, action: false,
                };
                let strip = Form { blocks: vec![FormBlock::Strip { id: 1u8, entries: vec![entry("Main"), entry("Stroke")] }] };
                let layout = strip.layout(out, theme, 320.0, FormStyle::Panel);
                self.0 = Some((layout.height, theme.metrics.form.chip_height));
            }
        }
        let mut assembly = SceneAssembly::new(TransformTree::new(), [400.0, 200.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(StripProbe(None));
        comps.build_scene(&phone, [400.0, 200.0], 1.0, &mut assembly.splice_target());
        assert_eq!(comps.get(&0).and_then(|p| p.0), Some((48.0, 35.0)));
    }

    #[test]
    fn preference_groups_resolve_to_adwaita_boxed_list_geometry() {
        let theme = CapyTheme::light_default();
        let f = theme.metrics.form;
        assert_eq!((f.dialog_radius, f.header_height, f.list_radius, f.row_height, f.row_pad, f.switch_size, f.switch_knob),
            (layer_ui::squircle_radius(15.0), 46.0, layer_ui::squircle_radius(12.0), 54.0, [14.0, 8.0], [46.0, 26.0], 20.0));
        assert_eq!((f.nav_row_height + f.nav_row_gap, f.nav_row_margin, f.nav_row_pad, f.nav_icon_gap), (44.0, 6.0, 14.0, 12.0));
        assert_eq!([f.sidebar_width(1000.0), f.sidebar_width(500.0)], [210.0, 190.0]);
        assert_eq!(layer_ui::preferences_content_width(790.0, 0.0), 567.0);
        let row = |id, label, control| FormBlock::Row(FormRow { id, label, description: "", control, enabled: true });
        let form = Form { blocks: vec![
            FormBlock::Heading("Interface"),
            row(1u8, "Language", FormControl::Menu("Use system language")),
            row(2, "Color theme", FormControl::Menu("Light")),
            FormBlock::Heading("Zen mode"),
            row(3, "Show Capy in Zen mode", FormControl::Switch(true)),
        ] };
        let export = Form { blocks: vec![
            row(4, "Format", FormControl::MenuBelow("PNG")),
            FormBlock::Comparison { labels: ["Master", "Output"], textures: None, aspect: 4.0 / 3.0 },
            FormBlock::Row(FormRow { id: 5, label: "Size", description: "1200 × 900 px", control: FormControl::Next, enabled: true }),
        ] };
        struct Probe<'a>(Vec<(Form<'a, u8>, FormStyle, f32)>, Vec<FormLayout>);
        impl Component for Probe<'_> {
            type Key = u8;
            type BuildCtx<'a> = CapyTheme;
            type EventCtx<'a> = ();
            type Target = ();
            type Msg = ();
            fn key(&self) -> u8 { 0 }
            fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, (), u8>) {
                self.1 = self.0.iter().map(|(form, style, width)| form.layout(out, inputs.current_frame(), *width, *style)).collect();
            }
        }
        let mut assembly = SceneAssembly::new(TransformTree::new(), [800.0, 600.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        let inline = |id, label, control| FormRow { id, label, description: "", control, enabled: true };
        let compact = Form { blocks: vec![
            row(6, "Width", FormControl::Switch(false)),
            FormBlock::Inline { cells: vec![inline(7, "Pixels", FormControl::Menu("Pixels")).into(), inline(8, "Relative", FormControl::Check(false)).into()], spacing: CellSpacing::Group },
            FormBlock::Note("Current size"),
        ] };
        let chip = |selected| FormChip { swatch: FormSwatch { color: Color::rgba(0.0, 0.0, 0.0, 1.0), aspect: None, glass: None }, label: "", selected, icon: None, ink: None };
        let swatches = Form { blocks: vec![
            row(9, "Dark theme base color", FormControl::Value("")),
            FormBlock::Swatches { id: 9, chips: (0..4).map(|i| chip(i == 2)).collect(), add: None, layout: SwatchLayout::Inline, editor: None },
            row(10, "Accent color", FormControl::Value("")),
            FormBlock::Swatches { id: 10, chips: (0..11).map(|i| chip(i == 0)).collect(), add: None, layout: SwatchLayout::Below, editor: None },
        ] };
        let groups = Form { blocks: vec![
            row(11, "Format", FormControl::Switch(true)),
            row(12, "Flatten", FormControl::Switch(false)),
            FormBlock::Flat(inline(13, "Quality", FormControl::Value("90"))),
            FormBlock::Break,
            row(14, "Clip HDR", FormControl::Switch(false)),
            FormBlock::Row(inline(15, "", FormControl::Button { label: "Remove", icon: None, destructive: true, tip: "" })),
        ] };
        comps.push(Probe(vec![(form, FormStyle::Preferences, 567.0), (export, FormStyle::Sheet, 444.0), (compact, FormStyle::Compact, 252.0),
            (swatches, FormStyle::Preferences, 567.0), (groups, FormStyle::Preferences, 567.0)], Vec::new()));
        comps.build_scene(&theme, [800.0, 600.0], 1.0, &mut assembly.splice_target());
        let [layout, sheet, compact, chips, groups] = comps.get(&0).map(|probe| probe.1.clone()).and_then(|layouts| layouts.try_into().ok()).expect("probe built");
        assert_eq!((chips.slots[1].suffix, chips.slots[1].area), (true, Rect::new(567.0 - 14.0 - 142.0, 0.0, 142.0, 58.0)),
            "colour swatch rows are GTK's 58 px plus the separator, 59 px apart");
        assert_eq!(chips.slots[0].area.height, 58.0);
        assert_eq!((chips.slots[2].area.y, chips.slots[2].area.height), (59.0, 42.0), "a row above its swatches holds GTK's 12 px padding, title and 12 px spacing");
        assert_eq!((chips.slots[3].suffix, chips.slots[3].area.y, chips.slots[3].area.height), (false, 101.0, 44.0), "swatches below a title end 12 px above the card edge");
        assert_eq!(chips.cards, [Rect::new(0.0, 0.0, 567.0, 145.0)]);
        assert_eq!(groups.cards.len(), 2, "a break starts a new card: {:?}", groups.cards);
        assert_eq!((groups.slots[2].card, groups.slots[2].area.y), (None, groups.cards[0].max_y() + 12.0), "a flat row sits below its card");
        assert_eq!(groups.cards[1].y, groups.slots[2].area.max_y() + 24.0);
        assert_eq!([groups.slots[4].card, groups.slots[5].card], [Some(1); 2], "a button row joins the rows around it");
        assert!(compact.cards.is_empty());
        assert_eq!(compact.slots.iter().map(|slot| [slot.area.y, slot.area.height]).collect::<Vec<_>>()[..2], [[0.0, 26.0], [38.0, 34.0]]);
        let alert = theme.dialog_style(crate::CapyDialog::Alert, ctk::SurfaceTone::Opaque, Interaction::NONE);
        assert_eq!((alert.radius, alert.response_height), (layer_ui::DrawerScale::dialog().corner_radius(), 44.0));
        let sheet_areas: Vec<[f32; 2]> = sheet.slots.iter().map(|slot| [slot.area.y, slot.area.height]).collect();
        assert_eq!(sheet_areas, [[0.0, 55.0], [67.0, 142.0], [221.0, 55.0]]);
        assert_eq!(sheet.slots[1].area.x, 0.0);
        let areas: Vec<[f32; 2]> = layout.slots.iter().map(|slot| [slot.area.y, slot.area.height]).collect();
        assert_eq!(areas, [[0.0, 40.0], [40.0, 54.0], [95.0, 54.0], [173.0, 40.0], [213.0, 54.0]]);
        assert_eq!(layout.cards, [Rect::new(0.0, 40.0, 567.0, 109.0), Rect::new(0.0, 213.0, 567.0, 54.0)]);
        assert_eq!(layout.slots.iter().map(|slot| (slot.separator, slot.edges)).collect::<Vec<_>>(),
            [(false, [false, false]), (false, [true, false]), (true, [false, true]), (false, [false, false]), (false, [true, true])]);
        assert_eq!(layout.height, 267.0);
        let style = theme.dialog_style(crate::CapyDialog::Modal, ctk::SurfaceTone::Opaque, Interaction::NONE);
        assert_eq!((style.radius, style.surface_fill, style.heading.weight), (layer_ui::DrawerScale::dialog().corner_radius(), theme.palette.settings, 700.0));
        assert_eq!(style.shadows.map(|s| (s.blur, s.spread)), [(14.0, 2.0), (5.0, 2.0), (0.0, 1.0)]);
        let switch = theme.toggle_style(CapyToggle::Row, ctk::SurfaceTone::Opaque, Interaction::NONE);
        assert_eq!((switch.width, switch.height, switch.knob_diameter, switch.knob_shadow.blur), (46.0, 26.0, 20.0, 4.0));
    }

    #[test]
    fn tm5_tp3_check_and_choice_lists_are_boxed_cards_of_action_rows() {
        let theme = CapyTheme::light_default();
        let f = theme.metrics.form;
        let entry = |label| FormEntry { label, detail: "Detail", icon: None, swatch: None, image: None, image_key: None, mask: false, selected: false, enabled: true, marked: false, warning: false, action: false };
        let form = Form { blocks: vec![
            FormBlock::Row(FormRow { id: 1u8, label: "Search", description: "", control: FormControl::Value(""), enabled: true }),
            FormBlock::Break,
            FormBlock::Checks { id: 2, entries: vec![entry("Brush"), entry("Eraser")] },
            FormBlock::Break,
            FormBlock::Choices { id: 3, entries: vec![entry("Toolbar"), entry("Colors"), entry("Layers")] },
        ] };
        struct Probe<'a>(Form<'a, u8>, Option<FormLayout>);
        impl Component for Probe<'_> {
            type Key = u8;
            type BuildCtx<'a> = CapyTheme;
            type EventCtx<'a> = ();
            type Target = ();
            type Msg = ();
            fn key(&self) -> u8 { 0 }
            fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, (), u8>) {
                self.1 = Some(self.0.layout(out, inputs.current_frame(), 400.0, FormStyle::Sheet));
            }
        }
        let mut assembly = SceneAssembly::new(TransformTree::new(), [800.0, 600.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(Probe(form, None));
        comps.build_scene(&theme, [800.0, 600.0], 1.0, &mut assembly.splice_target());
        let layout = comps.get(&0).and_then(|probe| probe.1.clone()).expect("probe built");
        assert_eq!(layout.cards.len(), 3, "the search row, the check list and the choice list are separate cards: {:?}", layout.cards);
        assert_eq!([layout.slots[2].card, layout.slots[4].card], [Some(1), Some(2)]);
        assert_eq!((layout.slots[4].area.x, layout.slots[4].area.width), (0.0, 400.0), "a choice list fills its card");
        assert!(layout.slots[4].area.height >= f.row_height * 3.0, "each choice is an action row: {:?}", layout.slots[4]);
        assert!(layout.slots[2].area.height >= f.row_height * 2.0, "each check is an action row: {:?}", layout.slots[2]);
    }

    #[test]
    fn a_well_dims_its_disabled_image_and_icon_tiles_like_disabled_rows_and_leaves_enabled_ones_alone() {
        use ctk_scene::DrawCmd;
        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        struct Probe<'a>(&'a CapyTheme, &'a layer_ui::Localizer, bool);
        impl Component for Probe<'_> {
            type Key = u8;
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();
            type Target = LocalHit;
            type Msg = ();
            fn key(&self) -> u8 { 1 }
            fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, LocalHit, u8>) {
                let entry = |label, image, mask, icon| FormEntry { label, detail: "", icon, swatch: None, image, image_key: image, mask, selected: false, enabled: self.2, marked: false, warning: false, action: icon.is_some() };
                let entries = vec![entry("Picture", Some(7), false, None), entry("Mask", Some(8), true, None), entry("Import", None, false, Some("list-add-symbolic"))];
                let form = Form { blocks: vec![FormBlock::Well { id: 1u8, entries, orders: Vec::new(), multi_select: false, closed: None, wide: false, more: "" }] };
                let mount = out.mount_id(&1).unwrap();
                let mut bind = |part: FormPart<u8>, _: &str| (LocalHit::probe(mount, hash_key(part)), NodeId(hash_key(part) | 1));
                let mut thumb = |_: &mut PaintCtx<'_, LocalHit, u8>, _: FormPart<u8>, _: Rect, _: f32| TransformId::ROOT;
                let rect = Rect::new(0.0, 0.0, 400.0, 600.0);
                form.paint(out, self.0, rect, FormStyle::BrushColumn, &mut FormBinding {
                    owner: 1u8, parent: NodeId(1), clip: rect, bind: &mut bind, thumb: &mut thumb, rows: None, strip: None, loc: self.1, missing_images: None, top_fade: false,
                });
            }
        }
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let tints = |enabled| {
                let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
                comps.push(Probe(&theme, &loc, enabled));
                let mut assembly = SceneAssembly::new(TransformTree::new(), [800.0, 600.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
                comps.build_scene(&(), [800.0, 600.0], 1.0, &mut assembly.splice_target());
                let image = |id| assembly.list.commands.iter().find_map(|cmd| match cmd { DrawCmd::Image { texture_id, tint, .. } if *texture_id == id => Some(*tint), _ => None }).expect("tile image");
                let icon = assembly.list.commands.iter().find_map(|cmd| match cmd { DrawCmd::Icon { icon, tint, .. } if icon.as_str() == "list-add-symbolic" => Some(*tint), _ => None }).expect("import icon");
                [image(7), image(8), icon]
            };
            let (on, off) = (tints(true), tints(false));
            let c = &theme.palette;
            assert_eq!(on, [Color::WHITE.0, c.brush_ink.0, c.text.0], "enabled tiles keep their look");
            let dim = theme.metrics.form.disabled_opacity;
            for (index, (on, off)) in on.iter().zip(off).enumerate() {
                assert_eq!(off, [on[0], on[1], on[2], on[3] * dim], "disabled tile {index} fades like a disabled row");
            }
        }
    }

    #[test]
    fn the_count_of_hidden_chosen_pictures_and_its_arrow_fit_their_tile() {
        use ctk_scene::DrawCmd;
        struct Probe<'a>(&'a CapyTheme, bool, Rect);
        impl Component for Probe<'_> {
            type Key = u8;
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();
            type Target = LocalHit;
            type Msg = ();
            fn key(&self) -> u8 { 1 }
            fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, LocalHit, u8>) {
                let m = Metrics::new(self.0, FormStyle::BrushColumn);
                let cell = m.well_tiles(Rect::new(0.0, 0.0, 374.0, 200.0), 8, None, self.1).last().unwrap();
                paint_menu_label(out, self.0, &layer_core::MAX_BRUSH_TIP_IMAGES.to_string(), cell, Interaction::default());
                self.2 = cell;
            }
        }
        let dark = CapyTheme::dark_default();
        for (theme, wide) in [
            (dark, false),
            (dark.for_drawer(Some(layer_ui::DrawerScale::dialog())), false),
            (dark.for_phone_sheet_scale(layer_ui::PhoneSheetScale::Controls), true),
        ] {
            let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.push(Probe(&theme, wide, Rect::ZERO));
            let mut assembly = SceneAssembly::new(TransformTree::new(), [800.0, 600.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_scene(&(), [800.0, 600.0], 1.0, &mut assembly.splice_target());
            let cell = comps.get(&1).unwrap().2;
            let text = assembly.list.commands.iter().find_map(|cmd| match cmd { DrawCmd::TextRun(run) => Some(run.rect), _ => None }).unwrap();
            let arrow = assembly.list.commands.iter().find_map(|cmd| match cmd { DrawCmd::Icon { rect, .. } => Some(*rect), _ => None }).unwrap();
            assert!(cell.x + 2.0 <= text.x && text.max_x() <= arrow.x && arrow.max_x() + 2.0 <= cell.max_x(), "{cell:?} {text:?} {arrow:?}");
        }
    }

    #[test]
    fn boxed_icon_rows_space_the_icon_like_the_row_edge_and_plain_rows_keep_the_control_gap() {
        use ctk_scene::DrawCmd;
        let theme = CapyTheme::light_default();
        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        struct Probe<'a>(&'a CapyTheme, &'a layer_ui::Localizer, FormStyle, f32);
        impl Component for Probe<'_> {
            type Key = u8;
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();
            type Target = LocalHit;
            type Msg = ();
            fn key(&self) -> u8 { 1 }
            fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, LocalHit, u8>) {
                let entry = |label| FormEntry { label, detail: "", icon: Some("tool-brush"), swatch: None, image: None, image_key: None, mask: false, selected: false, enabled: true, marked: false, warning: false, action: false };
                let card = FormBlock::Row(FormRow { id: 3, label: "", description: "", control: FormControl::Card(entry("Carded")), enabled: true });
                let form = Form { blocks: vec![FormBlock::Checks { id: 1u8, entries: vec![entry("Checked")] }, FormBlock::Break, FormBlock::Choices { id: 2, entries: vec![entry("Chosen")] }, FormBlock::Break, card] };
                let mount = out.mount_id(&1).unwrap();
                let mut bind = |part: FormPart<u8>, _: &str| (LocalHit::probe(mount, hash_key(part)), NodeId(hash_key(part) | 1));
                let mut thumb = |_: &mut PaintCtx<'_, LocalHit, u8>, _: FormPart<u8>, _: Rect, _: f32| TransformId::ROOT;
                let rect = Rect::new(0.0, 0.0, self.3, 600.0);
                form.paint(out, self.0, rect, self.2, &mut FormBinding {
                    owner: 1u8, parent: NodeId(1), clip: rect, bind: &mut bind, thumb: &mut thumb, rows: None, strip: None, loc: self.1, missing_images: None, top_fade: false,
                });
            }
        }
        let gaps = |style, width| {
            let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.push(Probe(&theme, &loc, style, width));
            let mut assembly = SceneAssembly::new(TransformTree::new(), [800.0, 600.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_scene(&(), [800.0, 600.0], 1.0, &mut assembly.splice_target());
            let commands = &assembly.list.commands;
            let icons: Vec<Rect> = commands.iter().filter_map(|cmd| match cmd { DrawCmd::Icon { rect, .. } => Some(*rect), _ => None }).collect();
            ["Checked", "Chosen", "Carded"].map(|label| {
                let text = commands.iter().find_map(|cmd| match cmd { DrawCmd::TextRun(run) if run.text.as_ref() == label => Some(run.rect), _ => None }).expect("row label");
                let icon = icons.iter().rfind(|icon| icon.y < text.max_y() && icon.max_y() > text.y && icon.max_x() <= text.x).expect("row icon");
                text.x - icon.max_x()
            })
        };
        let f = theme.metrics.form;
        for (name, style, width) in [("tool picker and Toolbars sheet", FormStyle::Sheet, 400.0), ("Preferences", FormStyle::Preferences, 567.0)] {
            assert_eq!(gaps(style, width), [f.row_pad[0]; 3], "{name} boxed rows put the row's leading pad after the icon");
        }
        for (name, style) in [("Compact", FormStyle::Compact), ("brush editor", FormStyle::BrushColumn)] {
            assert_eq!(gaps(style, 400.0)[..2], [theme.metrics.spacing.sm; 2], "{name} plain list rows keep the control gap after the icon");
        }
    }

    #[test]
    fn only_the_tool_sheet_wraps_list_text_and_grows_its_rows() {
        use ctk_scene::{DrawCmd, TextMeasureRequest};
        let theme = CapyTheme::light_default();
        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        struct Probe<'a> { theme: &'a CapyTheme, loc: &'a layer_ui::Localizer, style: FormStyle, width: f32, detail: &'static str, rows: Vec<(FormPart<u8>, LocalHit)> }
        impl Component for Probe<'_> {
            type Key = u8;
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();
            type Target = LocalHit;
            type Msg = ();
            fn key(&self) -> u8 { 1 }
            fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, LocalHit, u8>) {
                let entry = |label| FormEntry { label, detail: self.detail, icon: Some("tool-brush"), swatch: None, image: None, image_key: None, mask: false, selected: false, enabled: true, marked: false, warning: false, action: false };
                let form = Form { blocks: vec![FormBlock::Checks { id: 1u8, entries: vec![entry("Checked")] }, FormBlock::Break, FormBlock::Choices { id: 2, entries: vec![entry("Chosen")] }] };
                let mount = out.mount_id(&1).unwrap();
                let mut rows = Vec::new();
                let mut bind = |part: FormPart<u8>, _: &str| {
                    let hit = LocalHit::probe(mount, hash_key(part));
                    rows.push((part, hit));
                    (hit, NodeId(hash_key(part) | 1))
                };
                let mut thumb = |_: &mut PaintCtx<'_, LocalHit, u8>, _: FormPart<u8>, _: Rect, _: f32| TransformId::ROOT;
                let rect = Rect::new(0.0, 0.0, self.width, 900.0);
                form.paint(out, self.theme, rect, self.style, &mut FormBinding {
                    owner: 1u8, parent: NodeId(1), clip: rect, bind: &mut bind, thumb: &mut thumb, rows: None, strip: None, loc: self.loc, missing_images: None, top_fade: false,
                });
                self.rows = rows;
            }
        }
        let paint = |style, width, detail| {
            let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.push(Probe { theme: &theme, loc: &loc, style, width, detail, rows: Vec::new() });
            let mut assembly = SceneAssembly::new(TransformTree::new(), [800.0, 900.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_scene(&(), [800.0, 900.0], 1.0, &mut assembly.splice_target());
            let probe = comps.get(&1).expect("probe built");
            let rows: Vec<Rect> = probe.rows.iter().filter(|(part, _)| part.target == FormTarget::Option(0))
                .filter_map(|(_, hit)| assembly.hits.iter().find_map(|(rect, h)| (*h == *hit).then_some(*rect))).collect();
            assert_eq!(rows.len(), 2);
            let run = |text: &str, row: &Rect| assembly.list.commands.iter().find_map(|cmd| match cmd {
                DrawCmd::TextRun(run) if run.text.as_ref() == text && row.contains([run.rect.x + 1.0, run.rect.y + 1.0]) => Some(run.clone()),
                _ => None,
            }).expect("row text");
            let detail_runs: Vec<_> = rows.iter().map(|row| run(detail, row)).collect();
            (rows, detail_runs)
        };
        let f = theme.metrics.form;
        let description = "Shows where colours fall outside the screen while you paint, without changing the drawing or its export";
        for width in [340.0, 560.0] {
            let (rows, runs) = paint(FormStyle::ToolSheet, width, description);
            for (row, run) in rows.iter().zip(&runs) {
                let full = ctk::with_shared_measurer(|m| m.measure(TextMeasureRequest::new(description, run.style()).with_max_width(Some(run.rect.width))));
                assert_eq!(run.max_lines, None, "{width}: tool descriptions wrap");
                assert!(full.height > run.font_size * 1.5 && full.height <= run.rect.height + 0.5 && full.width <= run.rect.width + 0.5,
                    "{width}: description box {:?} holds all of its {full:?}", run.rect);
                assert!(run.rect.max_y() + f.row_pad[1] <= row.max_y() + 0.5 && run.rect.max_x() <= row.max_x() - f.row_pad[0] + 0.5, "{width}: row {row:?} grows around {:?}", run.rect);
            }
        }
        for (name, style, width) in [("Preferences", FormStyle::Preferences, 567.0), ("Toolbars sheet", FormStyle::Sheet, 400.0)] {
            let ((short_rows, short), (long_rows, long)) = (paint(style, width, "Short"), paint(style, width, description));
            assert_eq!(long_rows, short_rows, "{name} rows keep one line of description");
            assert!(long.iter().zip(&short).all(|(long, short)| long.max_lines == Some(1) && long.rect == short.rect), "{name} descriptions stay one line");
        }
    }

    #[test]
    fn a_flat_actions_row_sits_on_the_sheet_without_a_card() {
        let theme = CapyTheme::light_default();
        let action = |icon| FormAction { label: "Add", icon, text: false, flat: true, enabled: true };
        let actions = |flat: bool| {
            let row = FormRow { id: 1u8, label: "", description: "", control: FormControl::Actions(vec![action("list-add-symbolic")]), enabled: true };
            Form { blocks: vec![if flat { FormBlock::Flat(row) } else { FormBlock::Row(row) }] }
        };
        struct Probe<'a>(Form<'a, u8>, Option<FormLayout>);
        impl Component for Probe<'_> {
            type Key = u8;
            type BuildCtx<'a> = CapyTheme;
            type EventCtx<'a> = ();
            type Target = ();
            type Msg = ();
            fn key(&self) -> u8 { 0 }
            fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, (), u8>) {
                self.1 = Some(self.0.layout(out, inputs.current_frame(), 400.0, FormStyle::Sheet));
            }
        }
        let cards = |flat: bool| {
            let mut assembly = SceneAssembly::new(TransformTree::new(), [800.0, 600.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.push(Probe(actions(flat), None));
            comps.build_scene(&theme, [800.0, 600.0], 1.0, &mut assembly.splice_target());
            comps.get(&0).and_then(|probe| probe.1.clone()).expect("probe built").cards.len()
        };
        assert_eq!((cards(false), cards(true)), (1, 0));
    }

    #[test]
    fn d1_link_lists_are_boxed_rows_with_the_count_on_the_label_line() {
        let theme = CapyTheme::light_default();
        let f = theme.metrics.form;
        let entry = |label, detail| FormEntry { label, detail, icon: None, swatch: None, image: None, image_key: None, mask: false, selected: false, enabled: true, marked: false, warning: false, action: false };
        let form = Form { blocks: vec![
            FormBlock::Heading("Keyboard Shortcuts"),
            FormBlock::Links { id: 1u8, entries: vec![entry("Modifier keys", "6"), entry("Tools", "41"), entry("Painting", "31")] },
            FormBlock::Heading("Tools"),
            FormBlock::Picks { id: 2, entries: vec![entry("Pen / Pencil", "P"), entry("Paint tools", "B")] },
        ] };
        struct Probe<'a>(Form<'a, u8>, Option<FormLayout>);
        impl Component for Probe<'_> {
            type Key = u8;
            type BuildCtx<'a> = CapyTheme;
            type EventCtx<'a> = ();
            type Target = ();
            type Msg = ();
            fn key(&self) -> u8 { 0 }
            fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, (), u8>) {
                self.1 = Some(self.0.layout(out, inputs.current_frame(), 567.0, FormStyle::Preferences));
            }
        }
        let mut assembly = SceneAssembly::new(TransformTree::new(), [800.0, 600.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(Probe(form, None));
        comps.build_scene(&theme, [800.0, 600.0], 1.0, &mut assembly.splice_target());
        let layout = comps.get(&0).and_then(|probe| probe.1.clone()).expect("probe built");
        assert_eq!(layout.cards.len(), 2, "each list is its own boxed card: {:?}", layout.cards);
        assert_eq!((layout.slots[1].card, layout.slots[1].area.x, layout.slots[1].area.width), (Some(0), 0.0, 567.0), "category rows fill their card");
        assert_eq!(layout.slots[1].area.height, f.row_height * 3.0, "a count sits on the label line, so each category is one GTK row");
        assert_eq!(layout.slots[3].area.height, f.row_height * 2.0, "a picked action keeps its key as a subtitle inside its row");
    }

    #[test]
    fn back_returns_to_where_the_parent_page_was_scrolled_and_other_pages_start_at_the_top() {
        let mut host = FormHost::<u8>::default();
        let visit = |host: &mut FormHost<u8>, page: (u64, u8)| {
            host.sync(page, [], None, 13.);
            host.scroll().offset_y()
        };
        visit(&mut host, (1, 0));
        host.scroll_views_mut()[0].sync_offset(180., None);
        assert_eq!(visit(&mut host, (2, 1)), 0., "a subpage opens at its top");
        host.scroll_views_mut()[0].sync_offset(40., None);
        assert_eq!(visit(&mut host, (3, 1)), 0., "a sibling subpage opens at its top");
        assert_eq!(visit(&mut host, (1, 0)), 180., "Back returns to the parent's scroll");
        assert_eq!(visit(&mut host, (4, 0)), 0., "another root page opens at its top");
        assert_eq!(visit(&mut host, (1, 0)), 0., "a page reached sideways is not a Back");
    }

    #[test]
    fn number_fields_show_the_bare_value_like_gtk_spin_buttons() {
        let control = NumericControl::number(1., 4000., 1., 0).unit("px");
        let mut host = FormHost::<u8>::default();
        host.sync((1, 0), [(1, FormValue::Number(&control, 640.))], None, 13.);
        assert_eq!(host.field(1).unwrap().text(), "640");
    }

    #[test]
    fn form_text_and_number_fields_copy_cut_and_paste_through_clipboard_effects() {
        let control = NumericControl::number(1., 4000., 1., 0);
        let mut host = FormHost::<u8>::default();
        host.sync((1, 0), [(0, FormValue::Text("Harbor")), (1, FormValue::Number(&control, 640.))], None, 13.);
        let (name, width) = (NodeId(20), NodeId(21));
        host.field(0).unwrap().set_node(name);
        host.field(1).unwrap().set_node(width);
        let shortcut = |keysym| KeyPress { keysym, utf8: String::new(), modifiers: KeyModifiers { ctrl: true, ..Default::default() } };

        let _ = host.key(Some(name), None, &shortcut(0x61), 0);
        let cut = host.key(Some(name), None, &shortcut(0x78), 0);
        assert!(cut.effects_iter().eq([&Effect::WriteClipboardText("Harbor".into())]));
        assert!(cut.intents_iter().eq([&FormEvent::Text(0, TextFieldEvent::Edited(String::new()))]));

        let shown = host.field(1).unwrap().value();
        let _ = host.key(Some(width), None, &shortcut(0x61), 0);
        assert!(host.key(Some(width), None, &shortcut(0x63), 0).effects_iter().eq([&Effect::WriteClipboardText(shown)]));
        assert!(host.key(Some(width), None, &shortcut(0x76), 0).effects_iter().eq([&Effect::ReadClipboardText(width)]));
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
        let dragged = match released.intents_iter().next() { Some(FormEvent::Slide(7, PointerPhase::Up, value, _)) => *value, other => panic!("{other:?}") };
        assert!((dragged - 0.75).abs() < 0.01);

        assert!(!host.acknowledge(40, 0, |_| None), "a snapshot from before the release does not move the slider back");
        assert_eq!(host.slider_value(7, 0.1), dragged);
        assert!(host.acknowledge(41, 0, |_| None));
        assert_eq!(host.slider_value(7, 0.5), 0.5, "once acknowledged the published value wins");
    }

    #[test]
    fn switching_form_page_clears_optimistic_slider_values() {
        let control = NumericControl::percent();
        let mut host = FormHost::<u8>::default();
        host.sync((10, 0), [], None, 13.);
        let track = Rect::new(0.0, 0.0, 100.0, 20.0);
        let part = FormPart { item: 7, target: FormTarget::Slider };
        let event = |phase, x| PointerEvent::mouse(ctk::MouseButton::Primary, phase, [x, 10.0], [200.0, 200.0], 1);
        let _ = host.slide(Some((part, track, &control, 0.1)), &event(PointerPhase::Down, 10.0), || 40);
        let _ = host.slide(None, &event(PointerPhase::Move, 75.0), || 40);
        let released = host.slide(None, &event(PointerPhase::Up, 75.0), || 41).expect("the drag ends");
        let dragged = match released.intents_iter().next() { Some(FormEvent::Slide(7, PointerPhase::Up, value, _)) => *value, other => panic!("{other:?}") };
        assert_eq!(host.slider_value(7, 0.1), dragged);

        host.sync((11, 0), [], None, 13.);
        assert_eq!(host.slider_value(7, 0.1), 0.1, "a new form page must not inherit stale optimistic slider state");
    }

    #[test]
    fn l5_form_scrub_starts_at_the_shared_ctk_slop_and_reports_raw_pixels() {
        let mut host = FormHost::<u8>::default();
        host.sync((1, 0), [(0, FormValue::Scrub("59"))], None, 13.);
        let field = Some((FormPart { item: 0, target: FormTarget::Field }, Rect::new(0., 0., 60., 30.)));
        let primary = |phase, y, now| PointerEvent::mouse(MouseButton::Primary, phase, [10., y], [400., 400.], now);
        let _ = host.pointer(field, &primary(PointerPhase::Down, 20., 1), None);
        let slop = primary(PointerPhase::Move, 0., 0).slop();
        let still = host.pointer(None, &primary(PointerPhase::Move, 20. - slop * 0.5, 2), None);
        assert!(still.consumed && still.intents_iter().next().is_none());
        let moved = host.pointer(None, &primary(PointerPhase::Move, 20. - slop, 3), None);
        assert!(matches!(moved.intents_iter().next(), Some(FormEvent::Scrub { pixels, .. }) if *pixels == slop));
        let back = host.pointer(None, &primary(PointerPhase::Move, 21., 4), None);
        assert!(matches!(back.intents_iter().next(), Some(FormEvent::Scrub { pixels, .. }) if *pixels == -1.));
    }

    #[test]
    fn cancelled_or_left_scrub_press_clears_state_without_requesting_typing() {
        let mut host = FormHost::<u8>::default();
        host.sync((1, 0), [(0, FormValue::Scrub("59"))], None, 13.);
        let node = NodeId(30);
        host.field(0).unwrap().set_node(node);
        let field = Some((FormPart { item: 0, target: FormTarget::Field }, Rect::new(0., 0., 60., 30.)));
        let primary = |phase, pos, now| PointerEvent::mouse(MouseButton::Primary, phase, pos, [400., 400.], now);

        for (i, end) in [PointerPhase::Cancel, PointerPhase::Leave].into_iter().enumerate() {
            let t = (i as u64 + 1) * 10;
            let req0 = host.fields.get_mut(&0).unwrap().ime_state().unwrap().keyboard_request;
            let down = host.pointer(field, &primary(PointerPhase::Down, [10., 20.], t), None);
            assert!(down.consumed);
            let ended = host.pointer(None, &primary(end, [10., 20.], t + 1), None);
            assert!(ended.consumed && ended.releases_capture(), "{end:?}: releases capture");
            assert!(ended.intents_iter().next().is_none(), "{end:?}: unmoved press emits no scrub");
            assert!(ended.ops.iter().all(|op| !matches!(op, ctk::UpdateOp::Focus(_))), "{end:?}: unmoved cancel/leave must not focus field");
            assert_eq!(host.fields.get_mut(&0).unwrap().ime_state().unwrap().keyboard_request, req0, "{end:?}: unmoved cancel/leave must not request keyboard");
            let stray = host.pointer(None, &primary(PointerPhase::Move, [10., 5.], t + 2), None);
            assert!(!stray.consumed, "{end:?}: press state cleared after end");
        }

        for (i, end) in [PointerPhase::Cancel, PointerPhase::Leave].into_iter().enumerate() {
            let t = (i as u64 + 4) * 10;
            let _ = host.pointer(field, &primary(PointerPhase::Down, [10., 20.], t), None);
            let moved = host.pointer(None, &primary(PointerPhase::Move, [10., 8.], t + 1), None);
            assert!(matches!(moved.intents_iter().next(), Some(FormEvent::Scrub { item: 0, phase: PointerPhase::Move, .. })));
            let ended = host.pointer(None, &primary(end, [10., 8.], t + 2), None);
            assert!(ended.releases_capture(), "{end:?}: moved press releases capture");
            assert!(
                matches!(ended.intents_iter().next(), Some(FormEvent::Scrub { item: 0, phase: PointerPhase::Cancel, .. })),
                "{end:?}: moved cancel/leave ends scrub as Cancel",
            );
            let stray = host.pointer(None, &primary(PointerPhase::Move, [10., 2.], t + 3), None);
            assert!(!stray.consumed, "{end:?}: moved press state cleared after end");
        }

        let req0 = host.fields.get_mut(&0).unwrap().ime_state().unwrap().keyboard_request;
        let clicked = tap_scrub_field(&mut host, [10., 20.], [10., 20.], 70);
        assert!(clicked.ops.iter().any(|op| matches!(op, ctk::UpdateOp::Focus(focus) if *focus == node)));
        assert_ne!(host.fields.get_mut(&0).unwrap().ime_state().unwrap().keyboard_request, req0);
    }

    fn tap_scrub_field(host: &mut FormHost<u8>, down_pos: [f32; 2], up_pos: [f32; 2], t: u64) -> Update<FormEvent<u8>> {
        struct ScrubTapComp(Rect);
        impl ctk::Component for ScrubTapComp {
            type Key = u8;
            type Target = u8;
            type Msg = FormEvent<u8>;
            type BuildCtx<'a> = ();
            type EventCtx<'a> = FormHost<u8>;
            fn key(&self) -> u8 { 1 }
            fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
            fn handle(&mut self, host: &mut Self::EventCtx<'_>, _: Option<&ctk::RoutedHit<u8, u8>>, _: Rect, input: ctk::ComponentInput<'_, u8, u8>) -> Update<FormEvent<u8>> {
                let ctk::ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
                let pressed = (ev.phase == PointerPhase::Down).then_some((FormPart { item: 0, target: FormTarget::Field }, self.0));
                host.pointer(pressed, ev, None)
            }
        }
        let rect = Rect::new(0., 0., 60., 30.);
        let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(ScrubTapComp(rect));
        let mut hits = ctk::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(rect, true, None, 1, 1);
        let primary = |phase, pos, now| PointerEvent::mouse(MouseButton::Primary, phase, pos, [400., 400.], now);
        let _ = comps.route_pointer(host, &hits, primary(PointerPhase::Down, down_pos, t));
        comps.route_pointer(host, &hits, primary(PointerPhase::Up, up_pos, t + 1))
    }

    #[test]
    fn scrub_fields_drag_step_or_focus_and_surfaces_take_keys_and_double_or_secondary_presses() {
        let mut host = FormHost::<u8>::default();
        host.sync((1, 0), [(0, FormValue::Scrub("59"))], None, 13.);
        let node = NodeId(30);
        host.field(0).unwrap().set_node(node);
        let field = Some((FormPart { item: 0, target: FormTarget::Field }, Rect::new(0., 0., 60., 30.)));
        let mouse = |button, phase, pos, now| PointerEvent::mouse(button, phase, pos, [400., 400.], now);
        let primary = |phase, pos, now| mouse(MouseButton::Primary, phase, pos, now);
        let pressed = host.pointer(field, &primary(PointerPhase::Down, [10., 20.], 1), None);
        assert!(pressed.consumed && pressed.intents_iter().next().is_none());
        let moved = host.pointer(None, &primary(PointerPhase::Move, [10., 8.], 2), None);
        assert!(matches!(moved.intents_iter().next(), Some(FormEvent::Scrub { item: 0, phase: PointerPhase::Move, pixels, .. }) if *pixels == 12.));
        let ended = host.pointer(None, &primary(PointerPhase::Up, [10., 8.], 3), None);
        assert!(matches!(ended.intents_iter().next(), Some(FormEvent::Scrub { phase: PointerPhase::Up, .. })));
        let request = host.fields.get_mut(&0).unwrap().ime_state().unwrap().keyboard_request;
        let clicked = tap_scrub_field(&mut host, [10., 20.], [10., 21.], 4);
        assert!(clicked.intents_iter().next().is_none() && clicked.ops.iter().any(|op| matches!(op, ctk::UpdateOp::Focus(focus) if *focus == node)));
        assert_ne!(host.fields.get_mut(&0).unwrap().ime_state().unwrap().keyboard_request, request);
        let up = KeyPress { keysym: KEYSYM_UP, utf8: String::new(), modifiers: KeyModifiers { shift: true, ..Default::default() } };
        assert!(matches!(host.key(Some(node), None, &up, 0).intents_iter().next(), Some(FormEvent::Step { item: 0, steps: 1., modifiers }) if modifiers.shift));

        let left = KeyPress { keysym: ctk::text_edit::KEYSYM_LEFT, utf8: String::new(), modifiers: KeyModifiers::default() };
        assert!(matches!(host.key(Some(NodeId(31)), Some(7), &left, 0).intents_iter().next(), Some(FormEvent::Key { item: 7, .. })));
        let surface_rect = Rect::new(0., 0., 100., 100.);
        struct FormComp {
            rect: Rect,
        }
        impl ctk::Component for FormComp {
            type Key = u8;
            type Target = u8;
            type Msg = FormEvent<u8>;
            type BuildCtx<'a> = ();
            type EventCtx<'a> = FormHost<u8>;
            fn key(&self) -> u8 { 1 }
            fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, _: &mut PaintCtx<'_, u8, u8>) {}
            fn gesture_offers(_: &Self::EventCtx<'_>, _: &u8, _: &PointerEvent, _: Rect) -> ctk::LeafOffers {
                ctk::LeafOffers::from(ctk::GestureOffers::direct_surface())
                    .with_tap(ctk::TapBinding::CONTROL.within(layer_ui::CURVE_PICK_RADIUS_FINGER, layer_ui::CURVE_PICK_RADIUS_PRECISE))
            }
            fn handle(&mut self, host: &mut Self::EventCtx<'_>, _: Option<&ctk::RoutedHit<u8, u8>>, _: Rect, input: ctk::ComponentInput<'_, u8, u8>) -> Update<FormEvent<u8>> {
                let ctk::ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
                let pressed = (ev.phase == PointerPhase::Down).then_some((FormPart { item: 7, target: FormTarget::Surface }, self.rect));
                host.pointer(pressed, ev, None)
            }
        }
        let mut comps = ctk::Components::new(layer_ui::CAPY_CORNER_CURVE);
        comps.sync_order(&[1], |_| FormComp { rect: surface_rect });
        let mut hits = ctk::OwnedHits::new(layer_ui::CAPY_CORNER_CURVE);
        hits.push(surface_rect, false, None, 1u8, 1u8);
        let mut press = |now| {
            let down = comps.route_pointer(&mut host, &hits, primary(PointerPhase::Down, [40., 40.], now));
            let up = comps.route_pointer(&mut host, &hits, primary(PointerPhase::Up, [40., 40.], now + 1));
            let down_double = down.intents_iter().any(|event| matches!(event, FormEvent::Contact { double_first: Some(_), .. }));
            assert!(!down_double, "mouse double-click never commits on Down");
            up.intents_iter().find_map(|event| match event { FormEvent::Contact { secondary, double_first, .. } => Some((*secondary, double_first.is_some())), _ => None })
        };
        assert_eq!(press(10_000_000), Some((false, false)));
        assert_eq!(press(20_000_000), Some((false, true)));
        let surface = Some((FormPart { item: 7, target: FormTarget::Surface }, surface_rect));
        let _ = host.pointer(surface, &mouse(MouseButton::Secondary, PointerPhase::Down, [40., 40.], 900_000_000), None);
        let sec_up = host.pointer(None, &mouse(MouseButton::Secondary, PointerPhase::Up, [40., 40.], 900_000_001), None);
        assert_eq!(
            sec_up.intents_iter().find_map(|event| match event { FormEvent::Contact { secondary, double_first, .. } => Some((*secondary, double_first.is_some())), _ => None }),
            Some((true, false)),
        );
    }

    #[test]
    fn form_more_and_fewer_settings_move_rows_without_overlapping_entering_or_leaving_controls() {
        use ctk::motion::CompositorMotionState;
        use ctk::retained::SceneAssembly;
        use ctk::tree::PodDamageTracker;
        use ctk::{BuildInputs, Component, Components, LocalHit, PaintCtx};
        use ctk_scene::{DrawCmd, TransformTree};

        const MS: u64 = 1_000_000;
        let rect = Rect::new(0.0, 0.0, 320.0, 400.0);

        struct TestForm {
            theme: CapyTheme,
            loc: std::sync::Arc<layer_ui::Localizer>,
            pool: ctk::StableTransformPool<u64>,
        }

        impl Component for TestForm {
            type Key = u8;
            type Target = LocalHit;
            type Msg = ();
            type BuildCtx<'a> = bool;
            type EventCtx<'a> = ();

            fn key(&self) -> u8 { 1 }

            fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, LocalHit, u8>) {
                let open = *inputs.current_frame();
                let mut blocks = vec![
                    FormBlock::Heading("Basic"),
                    FormBlock::Row(FormRow { id: 1u8, label: "Primary", description: "", control: FormControl::Switch(true), enabled: true }),
                ];
                if open {
                    blocks.push(FormBlock::Row(FormRow { id: 2u8, label: "Extra One", description: "", control: FormControl::Switch(false), enabled: true }));
                    blocks.push(FormBlock::Row(FormRow { id: 3u8, label: "Extra Two", description: "", control: FormControl::Switch(false), enabled: true }));
                }
                blocks.push(FormBlock::More { id: 9u8, label: if open { "Fewer settings" } else { "More settings" }, set: "", open, tooltip: "" });
                let form = Form { blocks };
                let rect = Rect::new(0.0, 0.0, 320.0, 400.0);
                let mount = out.mount_id(&1).unwrap();
                let mut bind = |part: FormPart<u8>, _: &str| (LocalHit::probe(mount, hash_key(part)), NodeId(hash_key(part) | 1));
                let mut thumb = |_: &mut PaintCtx<'_, LocalHit, u8>, _: FormPart<u8>, _: Rect, _: f32| TransformId::ROOT;
                let row_tx = |ctx: &mut PaintCtx<'_, LocalHit, u8>, key: u64, offset: f32| {
                    ctx.alloc_transform(&self.pool, key, [0.0, offset], [1.0, 1.0])
                };
                form.paint(out, &self.theme, rect, FormStyle::BrushColumn, &mut FormBinding {
                    owner: 1u8,
                    parent: NodeId(1),
                    clip: rect,
                    bind: &mut bind,
                    thumb: &mut thumb,
                    rows: Some(FormRows { list: hash_key("form-test"), motion: self.theme.metrics.motion.list(), transform: &row_tx }),
                    strip: None,
                    loc: &self.loc,
                    missing_images: None,
                    top_fade: false,
                });
            }
        }

        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(TestForm { theme: CapyTheme::default(), loc: layer_ui::Localizer::shared(layer_ui::UiLanguage::English), pool: ctk::StableTransformPool::default() });
        let mut damage = PodDamageTracker::new();
        let mut motion = CompositorMotionState::new();

        let mut paint_form = |open: bool, now_ns: u64| {
            let mut assembly = SceneAssembly::new(TransformTree::new(), [rect.width, rect.height], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_selected(&open, ([rect.width, rect.height], 1.0), now_ns, &mut assembly.splice_target(), |_| true, |_, _, _| {});
            assembly.finalize([rect.width, rect.height], 1, false, now_ns, &mut damage, &mut motion).0
        };

        let text_bounds = |scene: &ctk_scene::SceneTransaction, label: &str| -> Option<Rect> {
            let mut bounds: Option<Rect> = None;
            for cmd in &scene.display_list.commands {
                if let DrawCmd::TextRun(run) = cmd && run.text.as_ref() == label {
                    let opacity = run.color[3] * scene.effects.effective_opacity(run.effect);
                    if opacity <= 0.0 { continue; }
                    let mut r = cmd.world_bounds(&scene.transforms);
                    if let Some(cid) = run.clip && let Some((clip_r, _)) = scene.clips.resolved(cid, &scene.transforms) {
                        r = r.intersect(clip_r);
                    }
                    if !r.is_empty() {
                        bounds = Some(bounds.map_or(r, |b| b.union(r)));
                    }
                }
            }
            bounds
        };

        let closed = paint_form(false, 0);
        let more_closed = text_bounds(&closed, "More settings").expect("More settings button visible");
        assert!(text_bounds(&closed, "Extra One").is_none());

        let expand_0 = paint_form(true, 1000 * MS);
        let expand_20 = paint_form(true, 1020 * MS);
        let expand_60 = paint_form(true, 1060 * MS);
        let expand_200 = paint_form(true, 1200 * MS);

        let y_0 = text_bounds(&expand_0, "Fewer settings").expect("Fewer settings at t=0").y;
        let y_20 = text_bounds(&expand_20, "Fewer settings").expect("Fewer settings at t=20ms").y;
        let y_60 = text_bounds(&expand_60, "Fewer settings").expect("Fewer settings at t=60ms").y;
        let y_200 = text_bounds(&expand_200, "Fewer settings").expect("Fewer settings settled").y;
        assert!((y_0 - more_closed.y).abs() < 1.0, "More/Fewer must start from its previous y: {y_0} vs {}", more_closed.y);
        assert!(y_0 < y_20 && y_20 < y_60 && y_60 < y_200, "More/Fewer must move down smoothly: 0={y_0}, 20={y_20}, 60={y_60}, 200={y_200}");

        assert!(text_bounds(&expand_0, "Extra One").is_none(), "Extra One must stay hidden on frame 0 before space opens");
        assert!(text_bounds(&expand_0, "Extra Two").is_none(), "Extra Two must stay hidden on frame 0 before space opens");
        for (label_t, scene, moving_y) in [("0ms", &expand_0, y_0), ("20ms", &expand_20, y_20), ("60ms", &expand_60, y_60)] {
            for extra in ["Extra One", "Extra Two"] {
                if let Some(extra_r) = text_bounds(scene, extra) {
                    assert!(extra_r.max_y() <= moving_y + 0.5,
                        "entering {extra} ({extra_r:?}) must stay clear of moving row (y={moving_y}) at {label_t}");
                }
            }
        }
        assert!(text_bounds(&expand_60, "Extra One").is_some(), "Extra One should reveal once space above Fewer settings opens");
        assert!(text_bounds(&expand_200, "Extra One").is_some());
        assert!(text_bounds(&expand_200, "Extra Two").is_some());

        let collapse_0 = paint_form(false, 2000 * MS);
        let collapse_20 = paint_form(false, 2020 * MS);
        let collapse_60 = paint_form(false, 2060 * MS);
        let collapse_200 = paint_form(false, 2200 * MS);

        for (label_t, scene) in [("0ms", &collapse_0), ("20ms", &collapse_20), ("60ms", &collapse_60)] {
            assert!(text_bounds(scene, "Extra One").is_none(), "Extra One must leave at once on Fewer settings ({label_t})");
            assert!(text_bounds(scene, "Extra Two").is_none(), "Extra Two must leave at once on Fewer settings ({label_t})");
        }
        let cy_0 = text_bounds(&collapse_0, "More settings").expect("More settings at collapse t=0").y;
        let cy_20 = text_bounds(&collapse_20, "More settings").expect("More settings at collapse t=20ms").y;
        let cy_60 = text_bounds(&collapse_60, "More settings").expect("More settings at collapse t=60ms").y;
        let cy_200 = text_bounds(&collapse_200, "More settings").expect("More settings settled").y;
        assert!((cy_0 - y_200).abs() < 1.0, "More/Fewer must start closing up from expanded y: {cy_0} vs {y_200}");
        assert!(cy_0 > cy_20 && cy_20 > cy_60 && cy_60 > cy_200, "More/Fewer must close up smoothly: 0={cy_0}, 20={cy_20}, 60={cy_60}, 200={cy_200}");
        assert!((cy_200 - more_closed.y).abs() < 1.0);
    }

    #[test]
    fn strip_chips_scrolled_sideways_into_view_are_drawn_and_scrolled_out_chips_are_clipped() {
        use ctk::motion::CompositorMotionState;
        use ctk::retained::SceneAssembly;
        use ctk::tree::PodDamageTracker;
        use ctk::{BuildInputs, Component, Components, LocalHit, PaintCtx};
        use ctk_scene::{DrawCmd, TransformTree};

        const LABELS: [&str; 8] = ["Main", "Tip", "Texture", "Material", "Color", "Blending", "Smoothing", "Dynamics"];
        let screen = Rect::new(0.0, 0.0, 360.0, 120.0);
        let strip = Rect::new(20.0, 10.0, 200.0, 60.0);

        struct StripForm {
            theme: CapyTheme,
            loc: std::sync::Arc<layer_ui::Localizer>,
            pool: ctk::StableTransformPool<u64>,
            strip: Rect,
        }

        impl Component for StripForm {
            type Key = u8;
            type Target = LocalHit;
            type Msg = ();
            type BuildCtx<'a> = f32;
            type EventCtx<'a> = ();

            fn key(&self) -> u8 { 1 }

            fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, LocalHit, u8>) {
                let offset_x = *inputs.current_frame();
                let entry = |label| FormEntry { label, detail: "", icon: None, swatch: None, image: None, image_key: None, mask: false, selected: false, enabled: true, marked: false, warning: false, action: false };
                let form = Form { blocks: vec![FormBlock::Strip { id: 1u8, entries: LABELS.map(entry).to_vec() }] };
                let mount = out.mount_id(&1).unwrap();
                let pool = &self.pool;
                let mut bind = |part: FormPart<u8>, _: &str| (LocalHit::probe(mount, hash_key(part)), NodeId(hash_key(part) | 1));
                let mut thumb = |_: &mut PaintCtx<'_, LocalHit, u8>, _: FormPart<u8>, _: Rect, _: f32| TransformId::ROOT;
                let mut begin = |ctx: &mut PaintCtx<'_, LocalHit, u8>, viewport: Rect, content: f32, _: Option<(f32, f32)>| ctx.begin_scroll(pool,
                    ctk::ScrollSpec { key: 7, viewport, content_height: content, offset_y: offset_x, axis: ctk::GestureAxis::Horizontal },
                    |_, _| LocalHit::probe(mount, 99));
                form.paint(out, &self.theme, self.strip, FormStyle::BrushColumn, &mut FormBinding {
                    owner: 1u8, parent: NodeId(1), clip: self.strip, bind: &mut bind, thumb: &mut thumb, rows: None,
                    strip: Some(&mut begin), loc: &self.loc, missing_images: None, top_fade: false,
                });
            }
        }

        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(StripForm { theme: CapyTheme::default(), loc: layer_ui::Localizer::shared(layer_ui::UiLanguage::English), pool: ctk::StableTransformPool::default(), strip });
        let (mut damage, mut motion) = (PodDamageTracker::new(), CompositorMotionState::new());
        let mut drawn = |offset_x: f32, now_ns: u64| -> Vec<(&'static str, Rect)> {
            let mut assembly = SceneAssembly::new(TransformTree::new(), [screen.width, screen.height], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_selected(&offset_x, ([screen.width, screen.height], 1.0), now_ns, &mut assembly.splice_target(), |_| true, |_, _, _| {});
            let scene = assembly.finalize([screen.width, screen.height], 1, false, now_ns, &mut damage, &mut motion).0;
            LABELS.into_iter().filter_map(|label| scene.display_list.commands.iter().find_map(|cmd| {
                let DrawCmd::TextRun(run) = cmd else { return None };
                let clip = run.clip.and_then(|id| scene.clips.resolved(id, &scene.transforms)).map_or(screen, |(rect, _)| rect);
                let shown = cmd.world_bounds(&scene.transforms).intersect(clip);
                (run.text.as_ref() == label && !shown.is_empty()).then_some((label, shown))
            })).collect()
        };

        let at_start = drawn(0.0, 0);
        assert!(at_start.iter().all(|(_, shown)| strip.intersect(*shown) == *shown), "chips stay inside the strip: {at_start:?}");
        assert!(!at_start.iter().any(|(label, _)| *label == "Dynamics"), "the last chip starts off the strip: {at_start:?}");
        let scrolled = drawn(400.0, 1_000_000);
        assert!(scrolled.iter().any(|(label, _)| *label == "Dynamics"), "the last chip scrolled into the strip is drawn: {scrolled:?}");
        assert!(!scrolled.iter().any(|(label, _)| *label == "Main"), "the first chip scrolled out of the strip is clipped: {scrolled:?}");
        assert!(scrolled.iter().all(|(_, shown)| strip.intersect(*shown) == *shown), "scrolled chips stay inside the strip: {scrolled:?}");
    }

    #[test]
    fn ordered_list_drag_preserves_midpoint_rounding_for_both_hosts() {
        let grab = Rect::new(0.0, 0.0, 200.0, 40.0);
        let down = PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Down, [10.0, 20.0], [400.0, 400.0], 1);
        let form_geo = OrderedListGeometry { origin_y: 0.0, first: 0, pitch: 40.0, count: 4, midpoint_after: false, gap: None };
        let bar_geo = OrderedListGeometry { midpoint_after: true, ..form_geo };
        let mut form_drag = OrderedListDrag::pickup(0, &down, grab, form_geo);
        let mut bar_drag = OrderedListDrag::pickup(0, &down, grab, bar_geo);
        let mut scroll = ScrollView::new(ctk::ScrollAreaKey(1));

        let at_mid = PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, [10.0, 20.0], [400.0, 400.0], 2);
        assert_eq!(form_drag.track::<()>(&at_mid, &mut scroll).1, Some(OrderedListStep::Dropped { from: 0, to: 0 }));
        assert_eq!(bar_drag.track::<()>(&at_mid, &mut scroll).1, Some(OrderedListStep::Dropped { from: 0, to: 1 }));

        let mut form_drag2 = OrderedListDrag::pickup(0, &down, grab, form_geo);
        let mut bar_drag2 = OrderedListDrag::pickup(0, &down, grab, bar_geo);
        let past_mid = PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, [10.0, 20.1], [400.0, 400.0], 3);
        assert_eq!(form_drag2.track::<()>(&past_mid, &mut scroll).1, Some(OrderedListStep::Dropped { from: 0, to: 1 }));
        let before_mid = PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, [10.0, 19.9], [400.0, 400.0], 3);
        assert_eq!(bar_drag2.track::<()>(&before_mid, &mut scroll).1, Some(OrderedListStep::Dropped { from: 0, to: 0 }));

        scroll.sync_offset(40.0, Some(200.0));
        let mut scrolled_bar = OrderedListDrag::pickup(0, &down, grab, bar_geo);
        assert_eq!(scrolled_bar.track::<()>(&at_mid, &mut scroll).1, Some(OrderedListStep::Dropped { from: 0, to: 2 }));
    }

    #[test]
    fn dialog_page_and_bottom_sheet_swipes_cancel_immediately_without_spring_or_back() {
        const MS: u64 = 1_000_000;
        let vp = [400.0, 800.0];
        let touch = |phase, pos, t| {
            PointerEvent::from_source(ctk::PointerSource::Touch { id: 1 }, phase, pos, vp, t).with_device_ns(t)
        };
        for sheet in [false, true] {
            for terminal in [PointerPhase::Cancel, PointerPhase::Leave] {
                let mut host = FormHost::<u8>::default();
                let origin = [40.0, 120.0];
                host.press_swipe(origin, 400.0, sheet, 0, 0);
                let pulled = if sheet { [origin[0], origin[1] + 100.0] } else { [origin[0] + 100.0, origin[1]] };
                assert!(host.drag_swipe(pulled, 200 * MS, 200 * MS, false));
                assert!(host.swiping());
                let ctk::PageSwipe::Active { settle: before, back: None, .. } = host.page_swipe() else {
                    panic!("expected active swipe");
                };
                assert!((before.sample(200 * MS) - 100.0).abs() < 1e-3);

                let step = host.swipe_pointer(&touch(terminal, pulled, 216 * MS), false);
                assert_eq!(step, ctk::SwipeStep::Cancelled);
                assert!(!host.swiping());
                let ctk::PageSwipe::Active { settle, back, left } = host.page_swipe() else {
                    panic!("expected cancelled swipe state");
                };
                assert_eq!((back, left), (Some(false), false));
                assert_eq!(settle.sample(216 * MS), 0.0);
                assert_eq!(settle.sample(250 * MS), 0.0);
                assert!(!settle.settling(216 * MS));
                assert!(!settle.is_moving());
            }
        }
    }

    #[test]
    fn sheet_insert_tools_card_contains_first_choice_text_bounds_quads_and_landscape_fits_four_choices() {
        use ctk_scene::DrawCmd;
        let theme = CapyTheme::light_default();
        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let preview = layer_ui::PhoneGridInsertPreview {
            cols: 7,
            rows: 1,
            tiles: vec![
                layer_ui::PhoneTileView {
                    id: 0,
                    kind: layer_ui::PhoneTileKind::Control(layer_ui::ToolbarControl::Command { command: layer_ui::CommandId::DrawingBrush }),
                    label: String::new(),
                    icon: None,
                    selected: false,
                    sheet_open: false,
                    enabled: true,
                    tile: None,
                };
                7
            ],
            insert_index: 6,
            inserted_count: 1,
        };
        let pad = theme.metrics.form.sheet_margin;
        let body_top = theme.metrics.form.header_height + theme.metrics.spacing.sm;
        let portrait_body = Rect::new(pad, body_top, 390.0 - pad * 2.0, 844.0 - body_top);
        let (_, portrait_form_r) = crate::components::phone_sheet::PhoneGridPreviewLayout::insert_tools_split(
            portrait_body, &preview, 6, false, false, &theme,
        );
        let land_body = Rect::new(pad, body_top, 844.0 - pad * 2.0, 390.0 - body_top);
        let (_, land_form_r) = crate::components::phone_sheet::PhoneGridPreviewLayout::insert_tools_split(
            land_body, &preview, 7, true, false, &theme,
        );

        let mut labels: Vec<String> = Vec::with_capacity(130);
        labels.push("Search Commands…".to_owned());
        for i in 1..130 {
            labels.push(format!("Tool {i}"));
        }

        struct PickerProbe<'a> {
            theme: &'a CapyTheme,
            loc: &'a layer_ui::Localizer,
            rect: Rect,
            scroll_y: f32,
            labels: &'a [String],
            pool: ctk::StableTransformPool<u64>,
        }
        impl Component for PickerProbe<'_> {
            type Key = u8;
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();
            type Target = LocalHit;
            type Msg = ();
            fn key(&self) -> u8 { 1 }
            fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, LocalHit, u8>) {
                let entries: Vec<FormEntry<'_>> = self.labels.iter().map(|label| FormEntry {
                    label: label.as_str(),
                    detail: "",
                    icon: Some("tool-brush"),
                    swatch: None,
                    image: None,
                    image_key: None,
                    mask: false,
                    selected: false,
                    enabled: true,
                    marked: false,
                    warning: false,
                    action: false,
                }).collect();
                let form = Form {
                    blocks: vec![
                        FormBlock::Row(FormRow {
                            id: 1u8,
                            label: "",
                            description: "",
                            control: FormControl::Field { field: None, placeholder: "Search tools", unit: "", steps: false },
                            enabled: true,
                        }),
                        FormBlock::Break,
                        FormBlock::Checks { id: 2u8, entries },
                    ],
                };
                let mount = out.mount_id(&1).unwrap();
                let mut bind = |part: FormPart<u8>, _: &str| (LocalHit::probe(mount, hash_key(part)), NodeId(hash_key(part) | 1));
                let mut thumb = |_: &mut PaintCtx<'_, LocalHit, u8>, _: FormPart<u8>, _: Rect, _: f32| TransformId::ROOT;
                let form_h = form.height(out, self.theme, self.rect.width, FormStyle::Sheet);
                let mut scroll = ScrollView::new(ctk::ScrollAreaKey(7));
                scroll.sync_offset(self.scroll_y, Some((form_h - self.rect.height).max(0.0)));
                let reveal = ctk::ScrollbarReveal::default();
                let area = ctk::DialogScrollArea {
                    pool: &self.pool,
                    key: 7u64,
                    class: crate::CapyClass,
                    viewport: self.rect,
                    content_height: form_h,
                    scrollbars: &reveal,
                };
                let scroll_hit = LocalHit::probe(mount, 999);
                scroll.paint(out, self.theme, area, scroll_hit, |out, inner| {
                    form.paint(out, self.theme, inner, FormStyle::Sheet, &mut FormBinding {
                        owner: 1u8,
                        parent: NodeId(1),
                        clip: self.rect,
                        bind: &mut bind,
                        thumb: &mut thumb,
                        rows: None,
                        strip: None,
                        loc: self.loc,
                        missing_images: None,
                        top_fade: false,
                    });
                });
            }
        }

        let radius = theme.metrics.form.list_radius;
        let scale = 3.0_f32;
        for (name, vp, form_r) in [
            ("portrait", [390.0, 844.0], portrait_form_r),
            ("landscape", [844.0, 390.0], land_form_r),
        ] {
            for scroll_y in [0.0_f32, 10.0, 2500.0, 6200.0] {
                let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
                comps.push(PickerProbe {
                    theme: &theme,
                    loc: &loc,
                    rect: form_r,
                    scroll_y,
                    labels: &labels,
                    pool: ctk::StableTransformPool::default(),
                });
                let mut assembly = SceneAssembly::new(TransformTree::new(), vp, scale, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
                comps.build_scene(&(), vp, scale, &mut assembly.splice_target());
                let max_h = form_r.height + radius + 0.5;
                for cmd in &assembly.list.commands {
                    match *cmd {
                        DrawCmd::QuadSdf { rect, .. } | DrawCmd::ShadowSdf { rect, .. } => {
                            assert!(
                                rect.height <= max_h,
                                "{name} scroll={scroll_y}: quad height {} exceeded viewport+radius ({max_h})",
                                rect.height
                            );
                            assert!(
                                rect.height * scale < 16_382.0,
                                "{name} scroll={scroll_y}: physical quad height {} exceeded pack_half_u16 limit",
                                rect.height * scale
                            );
                        }
                        _ => {}
                    }
                }
                if scroll_y == 0.0 {
                    let cards: Vec<(Rect, Radii)> = assembly
                        .list
                        .commands
                        .iter()
                        .filter_map(|cmd| match *cmd {
                            DrawCmd::QuadSdf { rect, radii, fill, .. } if fill == theme.palette.card.0 => Some((rect, radii)),
                            _ => None,
                        })
                        .collect();
                    assert_eq!(cards.len(), 2, "{name}: expected search card and choices card, got {cards:?}");
                    let (choices_card, choices_radii) = cards[1];
                    assert!(choices_radii.0[0] > 0.0 && choices_radii.0[1] > 0.0);
                    let first_text = assembly
                        .list
                        .commands
                        .iter()
                        .find_map(|cmd| match cmd {
                            DrawCmd::TextRun(run) if run.text.as_ref() == "Search Commands…" => Some(run.rect),
                            _ => None,
                        })
                        .expect("first choice row text");
                    assert!(
                        choices_card.x <= first_text.x
                            && first_text.max_x() <= choices_card.max_x()
                            && choices_card.y <= first_text.y
                            && first_text.max_y() <= choices_card.max_y(),
                        "{name}: choices card {choices_card:?} must contain first choice text {first_text:?}"
                    );
                    let visible_rows = labels
                        .iter()
                        .filter(|label| {
                            assembly.list.commands.iter().any(|cmd| match cmd {
                                DrawCmd::TextRun(run) if run.text.as_ref() == label.as_str() => {
                                    run.rect.y >= form_r.y && run.rect.max_y() <= form_r.max_y()
                                }
                                _ => false,
                            })
                        })
                        .count();
                    assert!(
                        visible_rows >= 4,
                        "{name}: expected at least 4 visible choice rows inside {form_r:?}, got {visible_rows}"
                    );
                }
            }
        }
    }

    #[test]
    fn document_text_measures_only_visible_paragraphs() {
        let mut big = String::new();
        for i in 0..5000 {
            big.push_str(&format!("Paragraph {i}: Permission is hereby granted, free of charge, to any person obtaining a copy.\n"));
        }
        let doc = DocumentText::new(Arc::from(big));
        let measured = |d: &DocumentText| d.layout.borrow().paragraphs.iter().filter(|span| span.measured).count();
        let theme = CapyTheme::dark_default();
        let style = theme.metrics.typography.caption;
        let pad = theme.metrics.form.row_pad;
        let total_h = doc.height_for_width(500.0, pad[0], pad[1], style);
        assert!(total_h > 50_000.0);
        assert_eq!(measured(&doc), 0);

        struct DocProbe<'a> {
            doc: &'a DocumentText,
            theme: &'a CapyTheme,
            total_h: f32,
        }
        impl Component for DocProbe<'_> {
            type Key = u8;
            type Target = LocalHit;
            type Msg = ();
            type BuildCtx<'a> = Rect;
            type EventCtx<'a> = ();
            fn key(&self) -> u8 { 1 }
            fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, LocalHit, u8>) {
                let visible = *inputs.current_frame();
                let area = Rect::new(0.0, 0.0, 500.0, self.total_h);
                self.doc.paint(out, area, visible, self.theme.metrics.form.row_pad, self.theme.metrics.typography.caption, self.theme.palette.text);
            }
        }

        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(DocProbe { doc: &doc, theme: &theme, total_h });

        let mut assembly = SceneAssembly::new(TransformTree::new(), [600.0, 400.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_scene(&Rect::new(0.0, 0.0, 500.0, 360.0), [600.0, 400.0], 1.0, &mut assembly.splice_target());
        let first = measured(&doc);
        assert!(first > 0 && first < 40, "expected <40 measured paragraphs for 360px viewport, got {first}");

        let mut assembly2 = SceneAssembly::new(TransformTree::new(), [600.0, 400.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_scene(&Rect::new(0.0, 40_000.0, 500.0, 360.0), [600.0, 400.0], 1.0, &mut assembly2.splice_target());
        let after_jump = measured(&doc);
        assert!(after_jump < 80, "scrolling to middle must not measure intervening paragraphs: {after_jump}");

        let checksum = "8381c33b9a44f066f2b99dba3d416a2342891e28c956a35dfd8d16ee2987e6d4";
        let narrow = DocumentText::new(Arc::from(checksum));
        let narrow_h = narrow.height_for_width(220.0, pad[0], pad[1], style);
        let mut narrow_comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        narrow_comps.push(DocProbe { doc: &narrow, theme: &theme, total_h: narrow_h });
        let mut narrow_asm = SceneAssembly::new(TransformTree::new(), [300.0, 300.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        narrow_comps.build_scene(&Rect::new(0.0, 0.0, 220.0, 260.0), [300.0, 300.0], 1.0, &mut narrow_asm.splice_target());
        let runs: Vec<_> = narrow_asm.list.commands.iter().filter_map(|cmd| match cmd {
            ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == checksum => Some(run),
            _ => None,
        }).collect();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].wrap, TextWrap::WordChar);
        assert!(runs[0].rect.height > style.line_height * 1.5, "checksum must wrap across lines at phone width: {:?}", runs[0].rect);
    }

    #[test]
    fn destination_row_wraps_long_title_to_two_lines_on_narrow_width() {
        let theme = CapyTheme::dark_default();
        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let long_title = "Noto Sans CJK, Noto Sans Thai and Noto Sans Math";
        struct DestProbe<'a> { theme: &'a CapyTheme, loc: &'a layer_ui::Localizer, title: &'a str }
        impl Component for DestProbe<'_> {
            type Key = u8;
            type Target = LocalHit;
            type Msg = ();
            type BuildCtx<'a> = f32;
            type EventCtx<'a> = ();
            fn key(&self) -> u8 { 1 }
            fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, LocalHit, u8>) {
                let width = *inputs.current_frame();
                let mount = out.mount_id(&1).unwrap();
                let form = Form {
                    blocks: vec![FormBlock::Destinations {
                        id: 1u8,
                        entries: vec![FormEntry {
                            label: self.title,
                            detail: "SIL Open Font License 1.1",
                            icon: None, swatch: None, image: None, image_key: None,
                            mask: false, selected: false, enabled: true, marked: false, warning: false, action: false,
                        }],
                    }],
                };
                let layout = form.layout(out, self.theme, width, FormStyle::Preferences);
                let mut bind = |part: FormPart<u8>, _: &str| (LocalHit::probe(mount, hash_key(part)), NodeId(hash_key(part) | 1));
                let mut thumb = |_: &mut PaintCtx<'_, LocalHit, u8>, _: FormPart<u8>, _: Rect, _: f32| TransformId::ROOT;
                let area = Rect::new(0.0, 0.0, width, layout.height);
                form.paint(out, self.theme, area, FormStyle::Preferences, &mut FormBinding {
                    owner: 1u8,
                    parent: NodeId(1),
                    clip: area,
                    bind: &mut bind,
                    thumb: &mut thumb,
                    rows: None,
                    strip: None,
                    loc: self.loc,
                    missing_images: None,
                    top_fade: false,
                });
            }
        }
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(DestProbe { theme: &theme, loc: &loc, title: long_title });
        let mut asm = SceneAssembly::new(TransformTree::new(), [360.0, 400.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_scene(&320.0, [360.0, 400.0], 1.0, &mut asm.splice_target());
        let title_run = asm.list.commands.iter().find_map(|cmd| match cmd {
            ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == long_title => Some(run),
            _ => None,
        }).expect("destination title run");
        assert_eq!(title_run.max_lines, Some(2));
        assert!(title_run.rect.height > theme.metrics.typography.body.line_height * 1.5, "long title should wrap onto two lines: {:?}", title_run.rect);
    }

    struct ScrollFormHarness<F> {
        theme: CapyTheme,
        loc: Arc<layer_ui::Localizer>,
        viewport: Rect,
        style: FormStyle,
        scope: ctk::FocusScopeId,
        pool: ctk::StableTransformPool<u64>,
        scroll: RefCell<ScrollView>,
        binding: std::cell::Cell<Option<ctk::ScrollBinding>>,
        content_height: std::cell::Cell<f32>,
        missing_images: RefCell<Vec<u64>>,
        build_form: F,
    }

    impl<F: Fn() -> Form<'static, u32>> ScrollFormHarness<F> {
        fn new(viewport: Rect, style: FormStyle, scope: ctk::FocusScopeId, build_form: F) -> Self {
            Self {
                theme: CapyTheme::light_default(),
                loc: layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
                viewport,
                style,
                scope,
                pool: ctk::StableTransformPool::default(),
                scroll: RefCell::new(ScrollView::new(ScrollAreaKey(42))),
                binding: std::cell::Cell::new(None),
                content_height: std::cell::Cell::new(0.0),
                missing_images: RefCell::new(Vec::new()),
                build_form,
            }
        }
    }

    fn modal_scope() -> ctk::FocusScopeId { ctk::FocusScopeId::modal(NodeId(2)) }

    fn mount_scroll_form<F: Fn() -> Form<'static, u32>>(
        viewport: Rect,
        a11y: bool,
        build_form: F,
    ) -> Components<ScrollFormHarness<F>> {
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.set_accessibility_active(a11y);
        comps.push(ScrollFormHarness::new(viewport, FormStyle::Preferences, modal_scope(), build_form));
        comps
    }

    impl<F: Fn() -> Form<'static, u32>> Component for ScrollFormHarness<F> {
        type Key = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        type Target = LocalHit;
        type Msg = ();
        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, LocalHit, u8>) {
            let form = (self.build_form)();
            let mount = out.mount_id(&1).unwrap();
            let mut bind = |part: FormPart<u32>, _: &str| (LocalHit::probe(mount, hash_key(part)), NodeId(hash_key(part) | 1));
            let mut thumb = |_: &mut PaintCtx<'_, LocalHit, u8>, _: FormPart<u32>, _: Rect, _: f32| TransformId::ROOT;
            let content_height = form.height(out, &self.theme, self.viewport.width, self.style);
            self.content_height.set(content_height);
            let mut missing = self.missing_images.borrow_mut();
            missing.clear();
            let reveal = ctk::ScrollbarReveal::default();
            let area = ctk::DialogScrollArea {
                pool: &self.pool,
                key: 42u64,
                class: crate::CapyClass,
                viewport: self.viewport,
                content_height,
                scrollbars: &reveal,
            };
            let scroll_hit = LocalHit::probe(mount, 999_999);
            out.with_focus_scope(self.scope, ctk::FocusScopeKind::ModalDialog, |out| {
                self.scroll.borrow().paint(out, &self.theme, area, scroll_hit, |out, inner| {
                    form.paint(out, &self.theme, inner, self.style, &mut FormBinding {
                        owner: 1u8,
                        parent: NodeId(1),
                        clip: self.viewport,
                        bind: &mut bind,
                        thumb: &mut thumb,
                        rows: None,
                        strip: None,
                        loc: &self.loc,
                        missing_images: Some(&mut missing),
                        top_fade: false,
                    });
                });
            });
        }
    }

    fn build_scroll_form<F: Fn() -> Form<'static, u32>>(
        comps: &mut Components<ScrollFormHarness<F>>,
        vp: [f32; 2],
    ) -> (usize, usize, Vec<NodeId>) {
        let mut assembly = SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        comps.build_scene(&(), vp, 1.0, &mut assembly.splice_target());
        let bindings = assembly.scroll_bindings(|hit| (hit.part_key == 999_999).then_some(ScrollAreaKey(42)));
        let binding = bindings.get(&ScrollAreaKey(42)).copied();
        comps.get(&1).unwrap().binding.set(binding);
        let a11y_ids: Vec<NodeId> = comps
            .build_accessibility(&(), ctk::a11y::TreeBuilder::new(NodeId(1), NodeId(1)), Node::new(Role::Window))
            .nodes
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        (assembly.list.commands.len(), assembly.hits.len(), a11y_ids)
    }

    fn step_tab_and_reveal<F: Fn() -> Form<'static, u32>>(
        comps: &mut Components<ScrollFormHarness<F>>,
        vp: [f32; 2],
        backwards: bool,
    ) -> NodeId {
        let (node, _) = comps.traverse_focus_in(&mut (), Some(modal_scope()), backwards);
        let node = node.expect("tab lands on a focusable control");
        let reveal = comps.focus().focused_entry().and_then(|e| e.scroll_reveal);
        if let Some((_, start, size)) = reveal {
            let h = comps.get(&1).unwrap();
            let binding = h.binding.get().expect("scroll binding");
            let _ = h.scroll.borrow_mut().reveal::<()>(start as f32, size as f32, binding);
        }
        let _ = build_scroll_form(comps, vp);
        let entry = comps.focus().focused_entry().expect("focused entry after reveal");
        assert_eq!(entry.node, node);
        if let Some((_, start, size)) = entry.scroll_reveal {
            let h = comps.get(&1).unwrap();
            let offset = h.scroll.borrow().offset_y();
            assert!(
                (start as f32) >= offset - 1.0 && (start + size) as f32 <= offset + h.viewport.height + 1.0,
                "focused node {node:?} ({start}..+{size}) must be visible inside {offset}..+{}",
                h.viewport.height
            );
        }
        node
    }

    fn form_node(item: u32, target: FormTarget) -> NodeId {
        NodeId(hash_key(FormPart { item, target }) | 1)
    }

    fn plain_entry(label: &'static str, enabled: bool) -> FormEntry<'static> {
        FormEntry {
            label, detail: "", icon: None, swatch: None, image: None, image_key: None,
            mask: false, selected: false, enabled, marked: false, warning: false, action: false,
        }
    }

    #[test]
    fn tab_and_shift_tab_walk_three_pane_multi_block_page_without_wheel_and_keep_offscreen_paint_free() {
        let vp = [480.0, 260.0];
        let pane = Rect::new(20.0, 20.0, 440.0, 220.0);
        let make_form = || Form {
            blocks: vec![
                FormBlock::Heading("Top section"),
                FormBlock::Row(FormRow { id: 1, label: "Top switch", description: "", control: FormControl::Switch(true), enabled: true }),
                FormBlock::Row(FormRow { id: 2, label: "Disabled row", description: "", control: FormControl::Switch(false), enabled: false }),
                FormBlock::Row(FormRow { id: 3, label: "Top action", description: "", control: FormControl::Action("Run"), enabled: true }),
                FormBlock::Break,
                FormBlock::Heading("Middle links"),
                FormBlock::Links { id: 4, entries: vec![plain_entry("Link A", true), plain_entry("Link B", false), plain_entry("Link C", true)] },
                FormBlock::Break,
                FormBlock::Heading("Middle chips"),
                FormBlock::Chips { id: 5, entries: vec![plain_entry("Chip 1", true), plain_entry("Chip 2", true)] },
                FormBlock::Break,
                FormBlock::Heading("Lower destinations"),
                FormBlock::Destinations { id: 6, entries: vec![plain_entry("Dest 1", true), plain_entry("Dest 2", true)] },
                FormBlock::Break,
                FormBlock::Heading("Lower tiles"),
                FormBlock::Tiles {
                    id: 7,
                    entries: vec![
                        FormEntry { image_key: Some(701), ..plain_entry("Tile 1", true) },
                        FormEntry { image_key: Some(702), ..plain_entry("Tile 2", true) },
                        FormEntry { image_key: Some(703), ..plain_entry("Tile 3", true) },
                    ],
                    size: TileSize::Medium,
                },
                FormBlock::Break,
                FormBlock::Heading("Bottom section"),
                FormBlock::Row(FormRow { id: 8, label: "Bottom button", description: "", control: FormControl::Button { label: "Reset all", icon: None, destructive: false, tip: "" }, enabled: true }),
                FormBlock::Row(FormRow { id: 9, label: "Bottom link", description: "", control: FormControl::Link("Learn more"), enabled: true }),
            ],
        };
        let expected = vec![
            form_node(1, FormTarget::Activate),
            form_node(3, FormTarget::Activate),
            form_node(4, FormTarget::Option(0)),
            form_node(4, FormTarget::Option(2)),
            form_node(5, FormTarget::Option(0)),
            form_node(5, FormTarget::Option(1)),
            form_node(6, FormTarget::Option(0)),
            form_node(6, FormTarget::Option(1)),
            form_node(7, FormTarget::Option(0)),
            form_node(7, FormTarget::Option(1)),
            form_node(7, FormTarget::Option(2)),
            form_node(8, FormTarget::Activate),
            form_node(9, FormTarget::Activate),
        ];

        let mut comps = mount_scroll_form(pane, false, make_form);
        let (cmds_no_a11y, hits_no_a11y, a11y_off) = build_scroll_form(&mut comps, vp);
        assert!(comps.get(&1).unwrap().content_height.get() >= pane.height * 3.0);
        assert_eq!(a11y_off.len(), 1);
        assert!(comps.get(&1).unwrap().missing_images.borrow().is_empty(), "offscreen tiles must not request thumbnails");

        let mut comps_a11y = mount_scroll_form(pane, true, make_form);
        let (cmds_with_a11y, hits_with_a11y, a11y_on) = build_scroll_form(&mut comps_a11y, vp);
        assert_eq!(cmds_no_a11y, cmds_with_a11y);
        assert_eq!(hits_no_a11y, hits_with_a11y);
        assert!(comps_a11y.get(&1).unwrap().missing_images.borrow().is_empty());
        for node in &expected {
            assert!(a11y_on.contains(node), "screen reader must see offscreen node {node:?} at scroll_y=0");
        }
        assert!(a11y_on.contains(&form_node(2, FormTarget::Activate)));

        let mut forward = Vec::new();
        for _ in 0..expected.len() {
            forward.push(step_tab_and_reveal(&mut comps, vp, false));
        }
        assert_eq!(forward, expected);
        assert!(comps.get(&1).unwrap().scroll.borrow().offset_y() > pane.height * 2.0);

        let wrapped = step_tab_and_reveal(&mut comps, vp, false);
        assert_eq!(wrapped, expected[0]);
        let wrap_offset = comps.get(&1).unwrap().scroll.borrow().offset_y();
        assert!(wrap_offset < pane.height * 0.5, "wrap scrolls back near top: {wrap_offset}");

        let mut backward = Vec::new();
        for _ in 0..expected.len() {
            backward.push(step_tab_and_reveal(&mut comps, vp, true));
        }
        let mut rev_expected = expected.clone();
        rev_expected.reverse();
        assert_eq!(backward, rev_expected);
    }

    #[test]
    fn tab_and_shift_tab_walk_single_block_larger_than_pane_without_wheel() {
        let vp = [480.0, 260.0];
        let pane = Rect::new(20.0, 20.0, 440.0, 220.0);
        for use_tiles in [false, true] {
            let make_form = move || {
                let entries: Vec<_> = (0..24).map(|i| FormEntry {
                    image_key: Some(1000 + i as u64),
                    ..plain_entry(if i % 5 == 2 { "Disabled" } else { "Item" }, i % 5 != 2)
                }).collect();
                let block = if use_tiles {
                    FormBlock::Tiles { id: 10, entries, size: TileSize::Medium }
                } else {
                    FormBlock::Checks { id: 10, entries }
                };
                Form { blocks: vec![block] }
            };
            let expected: Vec<NodeId> = (0..24).filter(|i| i % 5 != 2).map(|i| form_node(10, FormTarget::Option(i))).collect();

            let mut comps = mount_scroll_form(pane, false, make_form);
            let (cmds_no_a11y, hits_no_a11y, _) = build_scroll_form(&mut comps, vp);
            assert!(comps.get(&1).unwrap().content_height.get() >= pane.height * 3.0);
            assert!(hits_no_a11y < 16);
            if use_tiles {
                let missing = comps.get(&1).unwrap().missing_images.borrow();
                assert!(!missing.is_empty() && missing.len() < 12, "only visible tiles request thumbnails: {}", missing.len());
            }

            let mut comps_a11y = mount_scroll_form(pane, true, make_form);
            let (cmds_with_a11y, _, a11y_on) = build_scroll_form(&mut comps_a11y, vp);
            assert_eq!(cmds_no_a11y, cmds_with_a11y);
            for i in 0..24 {
                assert!(a11y_on.contains(&form_node(10, FormTarget::Option(i))));
            }

            let mut forward = Vec::new();
            for _ in 0..expected.len() {
                forward.push(step_tab_and_reveal(&mut comps, vp, false));
            }
            assert_eq!(forward, expected);
            assert_eq!(step_tab_and_reveal(&mut comps, vp, false), expected[0]);

            let mut backward = Vec::new();
            for _ in 0..expected.len() {
                backward.push(step_tab_and_reveal(&mut comps, vp, true));
            }
            let mut rev = expected.clone();
            rev.reverse();
            assert_eq!(backward, rev);
        }
    }

    #[test]
    fn first_tab_and_shift_tab_after_wheel_scroll_work_without_prior_keyboard() {
        let vp = [480.0, 260.0];
        let pane = Rect::new(20.0, 20.0, 440.0, 220.0);
        let make_form = || Form {
            blocks: (0..18u32).map(|i| {
                FormBlock::Row(FormRow { id: i + 1, label: "Setting", description: "", control: FormControl::Switch(false), enabled: true })
            }).collect(),
        };
        let first = form_node(1, FormTarget::Activate);
        let last = form_node(18, FormTarget::Activate);

        for (backwards, want) in [(false, first), (true, last)] {
            let mut comps = mount_scroll_form(pane, false, make_form);
            let _ = build_scroll_form(&mut comps, vp);
            assert!(comps.get(&1).unwrap().content_height.get() >= pane.height * 3.0);
            assert_eq!(comps.focused_node(), None);

            let binding = comps.get(&1).unwrap().binding.get().expect("scroll binding");
            let wheel = ctk::ScrollInput::new([100.0, 100.0], [0.0, pane.height * 1.5], 1_000_000);
            let _ = comps.get(&1).unwrap().scroll.borrow_mut().handle_scroll::<()>(&wheel, binding);
            assert!(comps.get(&1).unwrap().scroll.borrow().offset_y() > pane.height);
            let _ = build_scroll_form(&mut comps, vp);

            let landed = step_tab_and_reveal(&mut comps, vp, backwards);
            assert_eq!(landed, want);
        }
    }
}
