use super::*;
use super::mounted::{ChromeMount, HeaderPart};
use accesskit::{NodeId, Role};
use ctk::a11y::{labeled_node, toggled};
use ctk::paint::ButtonParent;
use ctk::{Button, Checkbox, LocalHit, ReorderDrag, ReorderStep, SegmentedControl, SegmentedItem, Size, Update};
use layer_ui::{HeaderAction, HeaderDrag, HeaderDragPreview, HeaderDragSource, HeaderDragStart, HeaderLayout, Platform};
use crate::metrics::header_editor as he;
use crate::theme::{CapyCheckbox, CapySegmented};

const EDITOR_INSET: f32 = 6.0;
const CHIP_GAP: f32 = 6.0;
const LINE_GAP: f32 = 8.0;
const OPTION_GAP: f32 = 12.0;
const CHIP_ICON: f32 = 16.0;
const CHIP_ICON_GAP: f32 = 6.0;
const CHECK_GAP: f32 = 8.0;

pub fn palette_sources(header: &HeaderLayout, platform: Platform) -> impl Iterator<Item = HeaderDragSource> + '_ {
    std::iter::once(HeaderDragSource::Tools).chain(HeaderItem::COMPONENTS.into_iter()
        .filter(move |item| item.available_on(platform) && !(item.singleton() && header.entries().any(|e| e.item == *item)))
        .map(HeaderDragSource::Component))
}

pub fn chip_key(source: HeaderDragSource) -> &'static str {
    match source {
        HeaderDragSource::Tools => "tools",
        HeaderDragSource::Component(item) => item.id(),
        HeaderDragSource::Item(_) => "item",
    }
}

fn chip_label(source: HeaderDragSource, loc: &Localizer) -> String {
    match source {
        HeaderDragSource::Component(item) => item.palette_label(loc),
        _ => loc.text(MessageId::WORKSPACE_ADD_TOOLS_MENU).to_string(),
    }
}

fn chip_icon(source: HeaderDragSource) -> Option<&'static str> {
    use HeaderItem as I;
    match source {
        HeaderDragSource::Tools => Some("list-add-symbolic"),
        HeaderDragSource::Component(I::Capy) => Some("layer-zen-looking-up-symbolic"),
        HeaderDragSource::Component(I::Menu | I::MenuLabels | I::Workspaces) => Some("layer-menu-symbolic"),
        HeaderDragSource::Component(I::Settings) => Some("layer-settings-symbolic"),
        HeaderDragSource::Component(I::Fullscreen) => Some("layer-fullscreen-enter-symbolic"),
        HeaderDragSource::Component(I::DocumentTitle) => Some("layer-new-document-symbolic"),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HeaderEditorLayout {
    pub rect: Rect,
    pub chips: Vec<(HeaderDragSource, Rect)>,
    pub sizes: Rect,
    pub canvas_info: Rect,
    pub cancel: Rect,
    pub done: Rect,
}

impl HeaderEditorLayout {
    pub fn resolve(header: &HeaderLayout, platform: Platform, loc: &Localizer, m: &CapyMetrics, width: f32, top: f32) -> Self {
        let height = he::CHIP_HEIGHT;
        let label = |text: &str| measure_text_style(text, m.typography.label, None, Some(1))[0].ceil();
        let pad = m.spacing.md;
        let sources: Vec<_> = palette_sources(header, platform).collect();
        let chip_widths = sources.iter().map(|s| pad * 2.0 + CHIP_ICON + CHIP_ICON_GAP
            + chip_icon(*s).map_or(0.0, |_| CHIP_ICON + CHIP_ICON_GAP) + label(&chip_label(*s, loc)));
        let size_w: Vec<f32> = HeaderSize::ALL.iter().map(|s| label(&s.localized_label(loc)) + pad * 2.0).collect();
        let info_w = CHIP_ICON + CHECK_GAP + label(&loc.text(MessageId::WORKSPACE_HEADER_SHOW_FOOTER));
        let [cancel_w, done_w] = [MessageId::COMMON_CANCEL, MessageId::COMMON_DONE].map(|id| (label(&loc.text(id)) + pad * 2.0).max(m.control_height * 2.0));
        let options = [size_w.iter().sum(), info_w, cancel_w, done_w];
        let options_w = options.iter().sum::<f32>() + OPTION_GAP * 2.0 + CHIP_GAP;
        let [pad_x, pad_y] = he::PAD;
        let inner = Rect::new(EDITOR_INSET + pad_x, top + EDITOR_INSET + pad_y, (width - EDITOR_INSET * 2.0 - pad_x * 2.0).max(1.0), 0.0);
        let sizes = chip_widths.chain([options_w]).map(|w| Size::new(w.min(inner.width), height));
        let (mut rects, content) = ctk::wrap([inner.x, inner.y], inner.width, [CHIP_GAP, LINE_GAP], sizes);
        let mut block = rects.pop().unwrap_or(Rect::ZERO);
        block.x = inner.max_x() - block.width;
        let mut x = block.x;
        let mut next = |w: f32, gap: f32| { let r = Rect::new(x, block.y, w, height); x += w + gap; r };
        let (sizes, canvas_info) = (next(options[0], OPTION_GAP), next(options[1], OPTION_GAP));
        let (cancel, done) = (next(options[2], CHIP_GAP), next(options[3], 0.0));
        Self {
            rect: Rect::new(EDITOR_INSET, top + EDITOR_INSET, (width - EDITOR_INSET * 2.0).max(1.0), content + pad_y * 2.0),
            chips: sources.into_iter().zip(rects).collect(), sizes, canvas_info, cancel, done,
        }
    }

    pub fn height(&self) -> f32 { self.rect.height + EDITOR_INSET * 2.0 }
}

pub(super) fn paint_chip<T, O>(out: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, source: HeaderDragSource, rect: Rect, loc: &Localizer, state: Interaction) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let fill = theme.state_tint(c.text.with_alpha(c.text.0[3] * he::CHIP_FILL_ALPHA), state, 0.08, 0.16);
    out.declare(rect).radius(m.radius.control).shape(m.radius.corner_shape).fill(fill).finish();
    let mut x = rect.x + m.spacing.md;
    let icon = |out: &mut PaintCtx<'_, T, O>, name: &'static str, x: f32, color: Color| {
        out.declare(Rect::new(x, rect.y + (rect.height - CHIP_ICON) * 0.5, CHIP_ICON, CHIP_ICON)).icon(name, color, Some(CHIP_ICON)).finish();
    };
    icon(out, "layer-grip-symbolic", x, c.secondary_text);
    x += CHIP_ICON + CHIP_ICON_GAP;
    if let Some(name) = chip_icon(source) {
        icon(out, name, x, c.text);
        x += CHIP_ICON + CHIP_ICON_GAP;
    }
    let line = m.typography.label.line_height;
    let text = Rect::new(x, rect.y + (rect.height - line) * 0.5, (rect.max_x() - x - m.spacing.md).max(1.0), line);
    out.declare(text).text(chip_label(source, loc).as_str(), m.typography.label, c.text, TextAlign::Start).max_lines(Some(1)).finish();
}

pub struct HeaderEditorPaint<'a> {
    pub layout: &'a HeaderEditorLayout,
    pub size: HeaderSize,
    pub canvas_info: bool,
    pub capacity: bool,
}

pub(super) fn paint_header_editor<O: Copy + Eq + std::hash::Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>, controls: &mut ChromeMount<O, HeaderPart>, theme: &CapyTheme,
    editor: &HeaderEditorPaint<'_>, loc: &Localizer, ch: &mut Vec<NodeId>,
) -> Rect {
    let (layout, c) = (editor.layout, &theme.palette);
    let surface = theme.metrics.radius.surface;
    let shadow = ctk::BoxShadow { color: c.shadow.with_alpha(he::SHADOW_ALPHA), offset: [0.0, he::SHADOW_OFFSET], blur: he::SHADOW_BLUR, spread: 0.0 };
    out.box_shadows(layout.rect, Radii::uniform(surface), theme.metrics.radius.corner_shape, &[shadow]);
    out.declare(layout.rect).radius(surface).fill(c.surround).finish();
    for &(source, rect) in &layout.chips {
        let hit = controls.hit(HeaderPart::EditorChip(source));
        let state = out.interaction_for_owned(&controls.owner, &hit, None);
        paint_chip(out, theme, source, rect, loc, state.with(Interaction::DISABLED, !editor.capacity));
        if !editor.capacity { continue; }
        out.hit_unconditional_cursor(rect, ctk_scene::CursorIcon::Grab, hit);
        let label = chip_label(source, loc);
        let node = super::mounted::part_node(&HeaderPart::EditorChip(source));
        if out.declares_a11y() && !ch.contains(&node) {
            out.a11y(None, node, || {
                let mut node = labeled_node(Role::ListItem, format!("header-component-{}", chip_key(source)), label.as_str(), Some(rect));
                node.set_description(layer_ui::header_drag_label(&label, loc));
                node
            });
            ch.push(node);
        }
    }
    let labels: Vec<_> = HeaderSize::ALL.iter().map(|s| s.localized_label(loc)).collect();
    let items: Vec<_> = HeaderSize::ALL.iter().zip(&labels).map(|(size, label)| {
        let part = HeaderPart::EditorSize(*size);
        let hit = controls.hit(part.clone());
        let state = out.interaction_for_owned(&controls.owner, &hit, Some(super::mounted::part_node(&part)));
        SegmentedItem { label: Some(label.as_ref()), icon: None, selected: *size == editor.size, state }
    }).collect();
    SegmentedControl { class: CapySegmented::Linked, rect: layout.sizes, items: &items }.paint_linked(out, theme, false, |index, rect, out| {
        let size = HeaderSize::ALL[index];
        controls.button(HeaderPart::EditorSize(size), true).bind(out, controls.owner, rect, ButtonParent::Children(ch),
            || ctk::a11y::toggle_button(format!("header-size-{index}"), labels[index].as_ref(), rect, size == editor.size, true));
    });
    let info = loc.text(MessageId::WORKSPACE_HEADER_SHOW_FOOTER);
    let state = controls.button(HeaderPart::EditorCanvasInfo, true).bind(out, controls.owner, layout.canvas_info, ButtonParent::Children(ch), || {
        let mut node = labeled_node(Role::CheckBox, "header-canvas-info", info.as_ref(), Some(layout.canvas_info));
        node.set_toggled(toggled(editor.canvas_info));
        node
    });
    Checkbox { class: CapyCheckbox::Standard, rect: layout.canvas_info, checked: editor.canvas_info, label: Some(info.as_ref()), state }.paint(out, theme);
    for (part, rect, label, class, author) in [
        (HeaderPart::EditorCancel, layout.cancel, loc.text(MessageId::COMMON_CANCEL), CapyButton::Standard, "header-edit-cancel"),
        (HeaderPart::EditorDone, layout.done, loc.text(MessageId::COMMON_DONE), CapyButton::Accent, "header-edit-done"),
    ] {
        let state = controls.button(part, true).bind(out, controls.owner, rect, ButtonParent::Children(ch),
            || ctk::a11y::labeled_button(author, label.as_ref(), rect));
        Button::new(class, rect).label(label.as_ref()).state(state).paint(out, theme);
    }
    layout.rect
}

pub struct HeaderEditDrag {
    reorder: ReorderDrag<HeaderDragSource>,
    policy: HeaderDrag,
    preview: HeaderDragPreview,
}

pub struct HeaderEditStart<'a> {
    pub model: &'a HeaderModel<'a>,
    pub geometry: &'a HeaderGeometry,
    pub width: f32,
    pub chrome: WindowChromeState,
    pub metrics: &'a CapyMetrics,
    pub status: Option<&'a SystemStatus>,
    pub order: WindowControlOrder,
}

impl HeaderEditDrag {
    pub fn begin(start: HeaderEditStart<'_>, source: HeaderDragSource, event: &ctk::PointerEvent, grab: Rect) -> Option<Self> {
        let (header, metrics, insets) = start.model.measured(start.chrome, start.metrics, start.status, start.order);
        let mut policy = HeaderDrag::new(&header, HeaderDragStart {
            source, geometry: start.geometry.clone(), metrics, width: start.width, insets, press: event.pos, grab: rect_to_bounds(grab),
        })?;
        let preview = policy.preview(event.pos)?;
        Some(Self { reorder: ReorderDrag::pickup(source, event, grab), policy, preview })
    }

    pub fn source(&self) -> HeaderDragSource { *self.reorder.source() }
    pub fn preview(&self) -> &HeaderDragPreview { &self.preview }
    pub fn is_current(&self, model: &HeaderModel<'_>) -> bool { self.policy.is_current(&model.header.projected_for_host(model.platform, model.gallery_available)) }

    pub fn track(&mut self, event: &ctk::PointerEvent, seq: impl FnOnce() -> u64) -> Update<HeaderAction> {
        let (policy, preview) = (&mut self.policy, &mut self.preview);
        let update = self.reorder.track(event, || {
            if let Some(next) = policy.preview(event.pos) { *preview = next; }
            if preview.action.is_some() { seq() } else { 0 }
        });
        update.flat_map(|step| match step {
            ReorderStep::Moved(point) => {
                if let Some(next) = policy.preview(point) { *preview = next; }
                Update::consumed()
            }
            ReorderStep::Dropped(_) => preview.action.clone().map_or_else(Update::consumed, Update::intent),
            ReorderStep::Cancelled => Update::consumed(),
        })
    }

    pub fn is_acknowledged(&self, acked_seq: u64) -> bool { self.reorder.drag.is_acknowledged(acked_seq) }

    pub fn is_dropped(&self) -> bool { self.reorder.is_released() }
}
