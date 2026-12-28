use super::*;
use super::text_words::Words;
use crate::fonts::{Emphasis, FontShelf};
use layer_core::authored::text::{CharStyle, Story, TextAlign, WritingMode};
use std::sync::Arc;

pub(super) const TEXT_FONT: &str = "text-font";
pub(super) const TEXT_STYLE: &str = "text-style";
pub(super) const TEXT_ALIGN: &str = "text-align";
pub(super) const TEXT_FLOW: &str = "text-flow";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextSide { Start, Center, End, Justify }
impl TextSide {
    const ALL: [Self; 4] = [Self::Start, Self::Center, Self::End, Self::Justify];
    fn align(self) -> TextAlign { match self { Self::Start => TextAlign::Start, Self::Center => TextAlign::Center, Self::End => TextAlign::End, Self::Justify => TextAlign::Justify } }
    fn label(self) -> MessageId { match self { Self::Start => MessageId::TEXT_ALIGN_START, Self::Center => MessageId::TEXT_ALIGN_CENTER, Self::End => MessageId::TEXT_ALIGN_END, Self::Justify => MessageId::TEXT_ALIGN_JUSTIFY } }
    fn icon(self) -> &'static str { match self { Self::Start => "text-start", Self::Center => "text-center", Self::End => "text-end", Self::Justify => "text-justify" } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextFlow { Horizontal, Vertical }
impl TextFlow {
    const ALL: [Self; 2] = [Self::Horizontal, Self::Vertical];
    fn writing(self) -> WritingMode { match self { Self::Horizontal => WritingMode::HorizontalTb, Self::Vertical => WritingMode::VerticalRl } }
    fn label(self) -> MessageId { match self { Self::Horizontal => MessageId::TEXT_FLOW_HORIZONTAL, Self::Vertical => MessageId::TEXT_FLOW_VERTICAL } }
    fn icon(self) -> &'static str { match self { Self::Horizontal => "text-horizontal", Self::Vertical => "text-vertical" } }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextLook {
    Size(f32),
    Bold(bool),
    Italic(bool),
    Align(TextSide),
    Flow(TextFlow),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Shown<T> {
    pub(super) value: T,
    pub(super) mixed: bool,
}

impl<T> Shown<T> {
    pub(super) fn from_items<I>(
        items: &[I],
        get: impl Fn(&I) -> T,
        same: impl Fn(&T, &T) -> bool,
    ) -> Option<Self> {
        let first = items.first()?;
        let value = get(first);
        let mixed = items.iter().skip(1).any(|item| !same(&get(item), &value));
        Some(Self { value, mixed })
    }

    pub(super) fn of<I>(items: &[I], get: impl Fn(&I) -> T) -> Option<Self>
    where
        T: PartialEq,
    {
        Self::from_items(items, get, |a, b| a == b)
    }
}

impl Shown<f64> {
    pub(super) fn of_f64<I>(items: &[I], eps: f64, get: impl Fn(&I) -> f64) -> Option<Self> {
        Self::from_items(items, get, |a, b| (a - b).abs() <= eps)
    }
}

impl Shown<bool> {
    pub(super) fn switch_on(self) -> bool {
        self.value && !self.mixed
    }
}

pub(super) fn overlapping_char_styles(story: &Story, range: (usize, usize)) -> Vec<&CharStyle> {
    let (a, b) = range;
    if story.text.is_empty() || a >= b {
        let idx = story.para_rows.first().map_or(0, |&(_, c)| c as usize);
        return story.chars.get(idx).into_iter().collect();
    }
    let mut out = Vec::new();
    let mut pos = 0usize;
    for &(len, ci) in story.runs.iter() {
        let next = pos + len as usize;
        if next > a && pos < b
            && let Some(st) = story.chars.get(ci as usize)
        {
            out.push(st);
        }
        pos = next;
    }
    if out.is_empty() {
        let idx = story.para_rows.first().map_or(0, |&(_, c)| c as usize);
        if let Some(st) = story.chars.get(idx) {
            out.push(st);
        }
    }
    out
}

pub(super) fn emphasis_of(words: &Words, shelf: &FontShelf) -> Emphasis {
    if words.style.is_some() || words.selection.is_empty() { return shelf.emphasis(words.style(), words.fonts()); }
    let (from, to) = words.selection.ordered();
    let styles = overlapping_char_styles(&words.story, (from as usize, to as usize));
    let all = |on: fn(Emphasis) -> bool| Shown::of(&styles, |style| on(shelf.emphasis(style, &words.story.fonts))).is_some_and(Shown::switch_on);
    Emphasis { bold: all(|emphasis| emphasis.bold), italic: all(|emphasis| emphasis.italic) }
}

impl TextLook {
    pub(super) fn apply(&self, words: &mut Words, shelf: &FontShelf) -> Result<(), String> {
        let mut emphasize = |change: &dyn Fn(Emphasis) -> Emphasis| words.restyle(|chars, fonts| shelf.emphasize(change, chars, fonts));
        match self {
            Self::Bold(bold) => emphasize(&|now| Emphasis { bold: *bold, ..now }),
            Self::Italic(italic) => emphasize(&|now| Emphasis { italic: *italic, ..now }),
            Self::Size(size) => words.restyle(|chars, _| chars.size = Some(f64::from(*size))),
            Self::Align(side) => words.restyle_paragraphs(|paragraph| paragraph.alignment = Some(side.align())),
            Self::Flow(flow) => { words.write_along(flow.writing()); Ok(()) }
        }
    }
}

pub(super) fn resolve_align(align: TextAlign, rtl: bool) -> TextAlign {
    match (align, rtl) {
        (TextAlign::Left, false) | (TextAlign::Right, true) => TextAlign::Start,
        (TextAlign::Right, false) | (TextAlign::Left, true) => TextAlign::End,
        (other, _) => other,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct TextNow { font: Arc<str>, size: f64, emphasis: Emphasis, align: TextAlign, writing: WritingMode, boxed: bool }
impl TextNow {
    pub fn of(words: &Words, shelf: &FontShelf, font: Arc<str>, size: f64, boxed: bool) -> Self {
        let paragraph = words.paragraph();
        let focus = (words.selection.focus as usize).min(words.story.text.len());
        let para_idx = words.story.text[..focus].bytes().filter(|b| *b == b'\n').count();
        let part = words.story.text.split('\n').nth(para_idx).unwrap_or("");
        let rtl = layer_text::analyze::paragraph_is_rtl(part, paragraph.direction);
        Self {
            font, size: words.style().size.unwrap_or(size), emphasis: emphasis_of(words, shelf),
            align: resolve_align(paragraph.alignment.unwrap_or(TextAlign::Start), rtl), writing: words.story.writing.unwrap_or(WritingMode::HorizontalTb), boxed,
        }
    }
}

pub(super) fn size_setting(now: &TextNow, l: &Localizer) -> ToolSetting {
    let label = MessageId::TEXT_SIZE;
    ToolSetting {
        preview: false, id: "size", label: l.text(label), label_id: label, group_id: "", group: Arc::from(""),
        numeric: NumericControl { soft_max: 400., ..NumericControl::outline_width() }, value: now.size as f32, details: Default::default(),
    }
}

pub(super) fn options(now: &TextNow, l: &Localizer) -> Vec<ToolOption> {
    let item = |label: Arc<str>, icon: &'static str, action: TextAction, selected: bool| ToolSetItem {
        enabled: true, disabled_reason: None, tooltip: None, label, icon, action: UiAction::Text { action }, tap_action: None, selected, preview: None, changed: false,
    };
    let font = ToolSetItem { tooltip: Some(l.text(MessageId::TEXT_FONT)), ..item(now.font.clone(), "text", TextAction::Fonts { beside: None, layer: None }, false) };
    let item = |label, icon, look, selected| item(label, icon, TextAction::Look { look }, selected);
    let Emphasis { bold, italic } = now.emphasis;
    let styles = vec![
        item(l.text(MessageId::TEXT_BOLD), "text-bold", TextLook::Bold(!bold), bold),
        item(l.text(MessageId::TEXT_ITALIC), "text-italic", TextLook::Italic(!italic), italic),
    ];
    let sides = TextSide::ALL.map(|side| {
        let enabled = side != TextSide::Justify || now.boxed;
        let choice = item(l.text(side.label()), side.icon(), TextLook::Align(side), now.align == side.align());
        ToolSetItem { enabled, disabled_reason: (!enabled).then(|| l.text(MessageId::TEXT_JUSTIFY_NEEDS_BOX)), ..choice }
    }).into();
    let flows = TextFlow::ALL.map(|flow| item(l.text(flow.label()), flow.icon(), TextLook::Flow(flow), now.writing == flow.writing())).into();
    let option = |id, label, items| ToolOption::Choice {
        id, label: l.text(label), segmented: true, labeled: true, columns: None, beside: None, before: None, heading: None, reset: None, items,
    };
    vec![
        ToolOption::Button { id: TEXT_FONT, before: None, item: font },
        option(TEXT_STYLE, MessageId::TEXT_STYLE, styles),
        option(TEXT_ALIGN, MessageId::TEXT_ALIGN, sides),
        option(TEXT_FLOW, MessageId::TEXT_FLOW, flows),
    ]
}
