use std::sync::Arc;

use ctk_scene::{Radii, Rect, SceneTransaction, Size, TextAlign, TextMeasureRequest, TextStyle};

use crate::overlay::popup_scene;
use crate::overlay::stack::{PopupKind, PopupModel};
use crate::paint::PaintCtx;
use crate::style::{TooltipCatalog, TooltipStyle, TypeStyle, with_shared_measurer};

const PLAIN_MAX_LINES: u32 = 4;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TooltipContent {
    pub title: Option<Arc<str>>,
    pub text: Arc<str>,
    pub rows: Vec<TooltipRow>,
    pub figures: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TooltipRow {
    pub label: Arc<str>,
    pub value: Arc<str>,
}

impl TooltipContent {
    pub fn titled(title: impl Into<Arc<str>>, text: impl Into<Arc<str>>) -> Self {
        Self { title: Some(title.into()), text: text.into(), ..Self::default() }
    }

    pub fn is_empty(&self) -> bool {
        self.title.as_deref().is_none_or(str::is_empty) && self.text.is_empty() && self.rows.is_empty()
    }

    pub fn plain(&self) -> String {
        self.title.as_deref().filter(|title| !title.is_empty()).map(str::to_owned).into_iter()
            .chain(std::iter::once(self.text.to_string()).filter(|text| !text.is_empty()))
            .chain(self.rows.iter().map(|row| format!("{}: {}", row.label, row.value)))
            .collect::<Vec<_>>().join("\n")
    }
}

impl From<Arc<str>> for TooltipContent {
    fn from(text: Arc<str>) -> Self { Self { text, ..Self::default() } }
}

impl From<String> for TooltipContent {
    fn from(text: String) -> Self { Arc::<str>::from(text).into() }
}

impl From<&str> for TooltipContent {
    fn from(text: &str) -> Self { Arc::<str>::from(text).into() }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TooltipLayout {
    pub(crate) size: [u32; 2],
    title: Option<Rect>,
    text: Option<Rect>,
    rows: Vec<[Rect; 2]>,
    max_lines: Option<u32>,
}

fn measure(text: &str, style: TypeStyle, tabular: bool, width: f32, max_lines: Option<u32>) -> Size {
    with_shared_measurer(|cached| cached.measure(
        TextMeasureRequest::new(text, TextStyle::from(style).with_tabular_nums(tabular))
            .with_max_width(Some(width))
            .with_max_lines(max_lines),
    ))
}

fn title_style(style: &TooltipStyle) -> TypeStyle {
    TypeStyle { weight: 600.0, ..style.text }
}

impl TooltipLayout {
    pub(crate) fn new(content: &TooltipContent, style: &TooltipStyle) -> Self {
        let inner = (style.max_width - style.pad_x * 2.0).max(40.0);
        let heading = title_style(style);
        let title_text = content.title.as_deref().filter(|t| !t.is_empty());
        let max_lines = (content.rows.is_empty() && title_text.is_none()).then_some(PLAIN_MAX_LINES);
        let value_style = if content.figures { style.figure } else { style.text };
        let title = title_text.map(|t| measure(t, heading, false, inner, None));
        let text = (!content.text.is_empty()).then(|| measure(&content.text, style.text, false, inner, max_lines));
        let keys: Vec<Size> = content.rows.iter().map(|row| measure(&row.label, style.text, false, inner, None)).collect();
        let key_width = keys.iter().fold(0f32, |w, size| w.max(size.width));
        let value_room = (inner - key_width - style.column_gap).max(40.0);
        let values: Vec<Size> = content.rows.iter()
            .map(|row| measure(&row.value, value_style, content.figures, value_room, None)).collect();
        let value_width = values.iter().fold(0f32, |w, size| w.max(size.width));
        let grid_width = if keys.is_empty() { 0.0 } else { key_width + style.column_gap + value_width };
        let content_width = title.map_or(0.0, |size| size.width).max(text.map_or(0.0, |size| size.width)).max(grid_width);
        let width = (content_width + style.pad_x * 2.0).clamp(44.0, style.max_width).ceil();
        let inner = width - style.pad_x * 2.0;
        let mut y = style.pad_y;
        let title = title.map(|size| {
            let rect = Rect::new(style.pad_x, y, inner, size.height.max(heading.line_height));
            y += rect.height;
            rect
        });
        if title.is_some() && text.is_some() { y += style.row_gap; }
        let text = text.map(|size| {
            let rect = Rect::new(style.pad_x, y, inner, size.height.max(style.text.line_height));
            y += rect.height;
            rect
        });
        if (title.is_some() || text.is_some()) && !keys.is_empty() { y += style.section_gap; }
        let value_x = style.pad_x + key_width + style.column_gap;
        let rows = keys.iter().zip(&values).enumerate().map(|(index, (key, value))| {
            if index > 0 { y += style.row_gap; }
            let height = key.height.max(value.height).max(style.text.line_height);
            let row = [Rect::new(style.pad_x, y, key_width, height), Rect::new(value_x, y, (width - style.pad_x - value_x).max(0.0), height)];
            y += height;
            row
        }).collect();
        let height = (y + style.pad_y).max(style.text.line_height + style.pad_y * 2.0).ceil();
        Self { size: [width as u32, height as u32], title, text, rows, max_lines }
    }
}

pub struct TooltipPopup<'a, C, M, A> {
    pub class: C,
    pub popup: &'a PopupModel<M, A>,
    pub scale: f32,
}

impl<C: Copy, M, A> TooltipPopup<'_, C, M, A> {
    pub fn paint<T, O, Th: TooltipCatalog<Class = C>>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th) {
        let style = theme.tooltip_style(self.class, ctx.tone);
        let [w, h] = self.popup.logical_size.map(|side| side.max(1) as f32);
        ctx.declare(Rect::new(0.0, 0.0, w, h))
            .radii(Radii::uniform(style.radius))
            .fill(style.surface_fill)
            .border(style.surface_border)
            .finish();
        let PopupKind::Tooltip(content) = &self.popup.kind else { return };
        let layout = TooltipLayout::new(content, &style);
        if let (Some(title), Some(rect)) = (content.title.as_ref(), layout.title) {
            ctx.declare(rect)
                .text(title.clone(), title_style(&style), style.text_color, TextAlign::Start)
                .finish();
        }
        if let Some(rect) = layout.text {
            ctx.declare(rect)
                .text(content.text.clone(), style.text, style.text_color, TextAlign::Start)
                .max_lines(layout.max_lines)
                .finish();
        }
        let (value_style, value_align) = if content.figures { (style.figure, TextAlign::End) } else { (style.text, TextAlign::Start) };
        for (row, [key, value]) in content.rows.iter().zip(layout.rows) {
            ctx.declare(key).text(row.label.clone(), style.text, style.key_color, TextAlign::Start).finish();
            ctx.declare(value).text(row.value.clone(), value_style, style.text_color, value_align)
                .text_tabular_nums(content.figures).finish();
        }
    }

    pub fn scene<Th: TooltipCatalog<Class = C>>(&self, theme: &Th, curve: ctk_scene::CornerCurve) -> SceneTransaction {
        popup_scene(self.popup.logical_size, self.scale, curve, |ctx, _| self.paint(ctx, theme))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::stack::TOOLTIP_ANCHOR_GAP;
    use crate::style::{DefaultClass, DefaultTheme, SurfaceTone};
    use ctk_scene::{DrawCmd, TextRun};

    #[test]
    fn tooltip_wraps_multiline_text_and_offsets_by_anchor_gap() {
        let theme = DefaultTheme::dark();
        let style = theme.tooltip_style(DefaultClass, SurfaceTone::Opaque);
        let anchor = Rect::new(40.0, 50.0, 36.0, 36.0);
        let short: PopupModel<&str, ()> = PopupModel::tooltip(1, "Brush".into(), anchor, &style, 0);
        let long: PopupModel<&str, ()> = PopupModel::tooltip(
            2,
            "Selects the paint brush tool and opens tool settings when tapped again in the header bar.".into(),
            anchor,
            &style,
            0,
        );
        assert!(long.logical_size[0] as f32 <= style.max_width + 1.0);
        assert!(long.logical_size[1] > short.logical_size[1]);
        let placed = short.placed_rect(Rect::new(0.0, 0.0, 800.0, 600.0));
        assert!((placed.y - (anchor.max_y() + TOOLTIP_ANCHOR_GAP)).abs() < 0.01);

        let scene = TooltipPopup { class: DefaultClass, popup: &long, scale: 1.0 }.scene(&theme, ctk_scene::CornerCurve::SQUIRCLE);
        assert_eq!(scene.display_list.commands.len(), 2);
        assert!(matches!(&scene.display_list.commands[0], DrawCmd::QuadSdf { radii, .. } if radii.0[0] == style.radius));
        assert!(matches!(&scene.display_list.commands[1], DrawCmd::TextRun(run) if run.max_lines == Some(PLAIN_MAX_LINES)));
    }

    #[test]
    fn rich_tooltip_lays_out_a_key_value_grid_with_right_aligned_tabular_figures() {
        let theme = DefaultTheme::dark();
        let style = theme.tooltip_style(DefaultClass, SurfaceTone::Opaque);
        let rows = ["Typical", "Slowest 5%", "Slowest 1%"].map(|label| TooltipRow { label: label.into(), value: "16.67 ms".into() });
        let text = (0..8).map(|i| format!("Line {i} of a long explanation")).collect::<Vec<_>>().join(" ");
        let content = TooltipContent { title: None, text: text.into(), rows: rows.to_vec(), figures: true };
        let plain: PopupModel<&str, ()> = PopupModel::tooltip(1, content.text.clone().into(), Rect::ZERO, &style, 0);
        let rich: PopupModel<&str, ()> = PopupModel::tooltip(2, content, Rect::ZERO, &style, 0);
        assert!(rich.logical_size[1] as f32 > plain.logical_size[1] as f32 + 3.0 * style.text.line_height);
        assert!(rich.logical_size[0] as f32 <= style.max_width);

        let scene = TooltipPopup { class: DefaultClass, popup: &rich, scale: 1.0 }.scene(&theme, ctk_scene::CornerCurve::SQUIRCLE);
        let runs: Vec<&TextRun> = scene.display_list.commands.iter().filter_map(|cmd| match cmd { DrawCmd::TextRun(run) => Some(run), _ => None }).collect();
        assert_eq!(runs.len(), 1 + 2 * rows.len());
        assert_eq!(runs[0].max_lines, None);
        for pair in runs[1..].chunks(2) {
            let (key, value) = (pair[0], pair[1]);
            assert_eq!(key.color, style.key_color.0);
            assert!(value.tabular_nums && value.align == TextAlign::End);
            assert!(value.rect.x >= key.rect.max_x() + style.column_gap && value.rect.y == key.rect.y);
            assert!(value.rect.max_x() <= rich.logical_size[0] as f32 - style.pad_x + 0.5);
        }
        assert!(runs[3].rect.y > runs[1].rect.max_y());
    }

    #[test]
    fn titled_tooltip_paints_bold_heading_above_untruncated_body() {
        let theme = DefaultTheme::dark();
        let style = theme.tooltip_style(DefaultClass, SurfaceTone::Opaque);
        let body = "Graphite simulation, also used for charcoal, chalk and crayon. A pressure map is calculated from a 3D pen tip and a height map of the paper, so light strokes only color the raised grain. A non-linear contact equation simulates the hardness of the material: hard pencils need more pressure to make a dark mark.";
        let content = TooltipContent::titled("Dry media", body);
        assert_eq!(content.plain(), format!("Dry media\n{body}"));
        let plain: PopupModel<&str, ()> = PopupModel::tooltip(1, body.into(), Rect::ZERO, &style, 0);
        let titled: PopupModel<&str, ()> = PopupModel::tooltip(2, content, Rect::ZERO, &style, 0);
        assert!(titled.logical_size[1] > plain.logical_size[1]);
        assert!(titled.logical_size[0] as f32 <= style.max_width);
        let scene = TooltipPopup { class: DefaultClass, popup: &titled, scale: 1.0 }.scene(&theme, ctk_scene::CornerCurve::SQUIRCLE);
        let runs: Vec<&TextRun> = scene.display_list.commands.iter().filter_map(|cmd| match cmd { DrawCmd::TextRun(run) => Some(run), _ => None }).collect();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].text.as_ref(), "Dry media");
        assert_eq!(runs[0].font_weight, 600.0);
        assert_eq!(runs[1].text.as_ref(), body);
        assert_eq!(runs[1].max_lines, None);
        assert!(runs[1].rect.y >= runs[0].rect.max_y() + style.row_gap - 0.1);
    }
}
