use super::{
    import::{is_upright, proportional_feature}, PATH_REVERSED, STRIKETHROUGH, SYNTHESIS_BOLD, SYNTHESIS_ITALIC, UNDERLINE,
};
use crate::export_report::ExportTextLoss;
use layer_core::{
    authored::{
        Affine64,
        text::{
            BlockAlign, BreakRules, CharStyle, DigitStyle, FontDescriptor, FontSlant, Frame,
            FrameKind, GlyphOrientation, GroupItem, HangingStops, Hyphens, Kerning, KoreanBreaks,
            Length, LengthUnit, LineBreaks, MixedSizeAlign, Operand, Padding, ParagraphStyle, PathAlign,
            PunctuationWidth, ResultDraw, ResultMode, SpanBody, StepEntry, StepList, StepOp, Story, TextAlign,
            TextCase, TextDirection, TextItem, TextPosition, TextResult, TextState, UprightMode,
            WritingMode,
        },
        vector::{Cap, ItemId, Join, Paint, PaintEntry, Record, Slot, Stroke, Style, VectorObject},
    },
    color::{RgbColor, RgbSpace},
};
use psd_format::text::{
    RomanDirection, TypeAlign, TypeCaps, TypeColor, TypeKerning, TypeOutline as LetterOutline,
    TypeLineRules, TypeLineUp, TypeParagraph, TypePath, TypePosition, TypePunctuation, TypeShape, TypeStyle, TypeText, TypeWarp, is_east_asian, type_language,
    write_type_layer,
};
use std::{collections::BTreeSet, ops::Range, sync::Arc};

const DEFAULT_SIZE: f64 = 16.0;
const DEFAULT_AUTO_LEADING: f64 = 1.2;
const OVERLINE: u8 = 2;
const PATH_FLIPPED: u8 = 2;
const MAX_LAYER_NAME: usize = 64;
const BALLOON_BOX_SLACK: f64 = 1.0;
const BOLD_WEIGHT: f64 = 600.0;

type Losses = BTreeSet<ExportTextLoss>;

#[derive(Clone, Debug)]
pub struct TypeLayer {
    pub text: TypeText,
    pub outline: Option<TypeOutline>,
    pub name: String,
    pub visible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypeOutline {
    pub width: f64,
    pub color: RgbColor,
    pub over_letters: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum VectorPart {
    Pixels(VectorObject),
    Type(Box<TypeLayer>, VectorObject),
    Group { name: Option<Arc<str>>, opacity: f64, visible: bool, parts: Vec<VectorPart> },
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SplitVector {
    pub parts: Vec<VectorPart>,
    pub losses: Losses,
    pub paths_as_pixels: bool,
    pub texts_as_pixels: bool,
}

impl SplitVector {
    pub fn has_type(&self) -> bool {
        fn any(parts: &[VectorPart]) -> bool {
            parts.iter().any(|part| match part {
                VectorPart::Pixels(_) => false,
                VectorPart::Type(..) => true,
                VectorPart::Group { parts, .. } => any(parts),
            })
        }
        any(&self.parts)
    }
}

pub(crate) fn has_text(object: &VectorObject) -> bool {
    object.records().any(|(_, record)| record.text().is_some())
}

pub(crate) fn split_vector(object: &VectorObject, origin: [i64; 2], space: RgbSpace) -> SplitVector {
    let records: Vec<&Record> = object.records().map(|(_, record)| record).collect();
    let nodes = read_nodes(&mut records.iter().copied());
    let place = Affine64([1.0, 0.0, 0.0, 1.0, origin[0] as f64, origin[1] as f64]).compose(object.transform());
    let mut splitter = Splitter { object, nodes: &nodes, space, out: SplitVector::default() };
    let parts = splitter.split(&nodes, place);
    SplitVector { parts, ..splitter.out }
}

enum Node<'a> {
    Item(&'a Record),
    Group(&'a GroupItem, Vec<Node<'a>>),
}

fn read_nodes<'a>(records: &mut impl Iterator<Item = &'a Record>) -> Vec<Node<'a>> {
    let mut open: Vec<(&GroupItem, Vec<Node>)> = Vec::new();
    let mut nodes = Vec::new();
    for record in records {
        match record {
            Record::Group(group) => open.push((group, std::mem::take(&mut nodes))),
            Record::End => {
                if let Some((group, outer)) = open.pop() {
                    let children = std::mem::replace(&mut nodes, outer);
                    nodes.push(Node::Group(group, children));
                }
            }
            item => nodes.push(Node::Item(item)),
        }
    }
    nodes
}

#[derive(Default)]
struct Contents {
    texts: usize,
    others: usize,
}

fn contents(nodes: &[Node]) -> Contents {
    let mut out = Contents::default();
    for node in nodes {
        match node {
            Node::Item(Record::Text(text)) if editable(text).is_some() => out.texts += 1,
            Node::Item(_) => out.others += 1,
            Node::Group(_, children) => {
                let inner = contents(children);
                out.texts += inner.texts;
                out.others += inner.others;
            }
        }
    }
    out
}

fn editable(text: &TextItem) -> Option<(&Story, &Frame, Option<&TextResult>)> {
    match text.state() {
        TextState::Editable { story, frame, result } => Some((story, frame, result.as_deref())),
        TextState::Settled { .. } => None,
    }
}

struct Splitter<'a> {
    object: &'a VectorObject,
    nodes: &'a [Node<'a>],
    space: RgbSpace,
    out: SplitVector,
}

impl<'a> Splitter<'a> {
    fn split(&mut self, nodes: &'a [Node<'a>], place: Affine64) -> Vec<VectorPart> {
        let mut parts = Vec::new();
        let mut pending = BTreeSet::new();
        for node in nodes {
            match node {
                Node::Item(Record::Text(text)) => {
                    if let Some(layer) = self.type_layer(text, place) {
                        self.flush(&mut pending, &mut parts);
                        let stripped = strip_outline(text, layer.outline.is_some());
                        let part = self.part(&BTreeSet::from([text.id]), &text.links, Some(&stripped));
                        parts.push(VectorPart::Type(Box::new(layer), part));
                    } else {
                        self.out.texts_as_pixels = true;
                        pending.insert(text.id);
                    }
                }
                Node::Item(record) => {
                    self.out.paths_as_pixels = true;
                    pending.extend(record.id());
                }
                Node::Group(group, children) => {
                    let inside = contents(children);
                    let step = group_step(group.steps.as_deref(), &inside, &mut self.out.losses);
                    let Some(step) = step.filter(|_| inside.texts > 0) else {
                        self.out.texts_as_pixels |= inside.texts > 0;
                        self.out.paths_as_pixels |= inside.others > 0;
                        pending.insert(group.id);
                        continue;
                    };
                    self.flush(&mut pending, &mut parts);
                    if group.clip.is_some() {
                        self.out.losses.insert(ExportTextLoss::Crop);
                    }
                    let inner = self.split(children, place.compose(group.placement).compose(step));
                    if group.hidden || group.opacity < 1.0 {
                        parts.push(VectorPart::Group {
                            name: group.name.clone(),
                            opacity: group.opacity,
                            visible: !group.hidden,
                            parts: inner,
                        });
                    } else {
                        parts.extend(inner);
                    }
                }
            }
        }
        self.flush(&mut pending, &mut parts);
        parts
    }

    fn flush(&self, pending: &mut BTreeSet<ItemId>, parts: &mut Vec<VectorPart>) {
        if !pending.is_empty() {
            parts.push(VectorPart::Pixels(self.part(&std::mem::take(pending), &[], None)));
        }
    }

    fn part(&self, shown: &BTreeSet<ItemId>, linked: &[ItemId], text: Option<&TextItem>) -> VectorObject {
        let mut records = Vec::new();
        keep(self.nodes, &Kept { shown, linked, text }, &mut records);
        let chunks = VectorObject::from_records(records).chunks().to_vec();
        let part = VectorObject::with_slots(chunks, self.object.slots().clone());
        part.with_transform(self.object.transform()).unwrap_or(part)
    }

    fn type_layer(&mut self, item: &TextItem, place: Affine64) -> Option<TypeLayer> {
        let (story, frame, result) = editable(item)?;
        let losses = &mut self.out.losses;
        let steps = read_steps(item.steps.as_deref(), losses);
        let place = place.compose(item.placement).compose(steps.affine);
        let picture = item.media.first().and_then(|&slot| self.object.slots().get(slot)).and_then(|slot| match slot {
            Slot::Image(image) => Some(image.storage().extent.map(f64::from)),
            _ => None,
        });
        let converter = Converter {
            story,
            frame,
            result,
            picture,
            space: self.space,
            losses,
        };
        let mut text = converter.convert()?;
        text.transform = place.0;
        if let Some((warp, area)) = steps.warp {
            text.warp = Some(warp);
            text.bounds = area;
        }
        write_type_layer(&text, 0).ok()?;
        let outline = steps.outline.map(|(width, color, over_letters)| TypeOutline {
            width: width * place.max_scale(),
            color,
            over_letters,
        });
        let name = item.name.as_deref().map(str::to_owned).unwrap_or_else(|| words_name(&story.text));
        Some(TypeLayer { text, outline, name, visible: !item.hidden })
    }
}

fn words_name(words: &str) -> String {
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    words.chars().take(MAX_LAYER_NAME).collect()
}

struct Kept<'a> {
    shown: &'a BTreeSet<ItemId>,
    linked: &'a [ItemId],
    text: Option<&'a TextItem>,
}

fn keep(nodes: &[Node], kept: &Kept, out: &mut Vec<Record>) {
    for node in nodes {
        match node {
            Node::Item(Record::Text(text)) if kept.shown.contains(&text.id) => {
                let shown = kept.text.unwrap_or(text);
                out.push(Record::Text(Box::new(shown.clone())));
            }
            Node::Item(record) => {
                let id = record.id();
                if id.is_some_and(|id| kept.shown.contains(&id)) {
                    out.push((*record).clone());
                } else if let Record::Path(path) = record
                    && kept.linked.contains(&path.id)
                {
                    let mut path = path.clone();
                    path.hidden = true;
                    out.push(Record::Path(path));
                }
            }
            Node::Group(group, children) => {
                if kept.shown.contains(&group.id) {
                    out.push(Record::Group((*group).clone()));
                    keep_all(children, out);
                    out.push(Record::End);
                    continue;
                }
                let start = out.len();
                let open = GroupItem { hidden: false, opacity: 1.0, ..(*group).clone() };
                out.push(Record::Group(open));
                keep(children, kept, out);
                if out.len() == start + 1 {
                    out.truncate(start);
                } else {
                    out.push(Record::End);
                }
            }
        }
    }
}

fn keep_all(nodes: &[Node], out: &mut Vec<Record>) {
    for node in nodes {
        match node {
            Node::Item(record) => out.push((*record).clone()),
            Node::Group(group, children) => {
                out.push(Record::Group((*group).clone()));
                keep_all(children, out);
                out.push(Record::End);
            }
        }
    }
}

fn group_step(steps: Option<&StepList>, inside: &Contents, losses: &mut Losses) -> Option<Affine64> {
    let mut affine = Affine64::default();
    let Some(steps) = steps else { return Some(affine) };
    let mut lost = Losses::new();
    for entry in &steps.entries {
        match entry {
            StepEntry::Contents { .. } => {}
            StepEntry::Map { op, .. } => match op.as_ref() {
                StepOp::Affine(map) => affine = map.compose(affine),
                op => {
                    lost.insert(map_loss(op));
                }
            },
            StepEntry::Paint(_) if inside.texts + inside.others > 1 => return None,
            StepEntry::Paint(_) => {
                lost.insert(ExportTextLoss::Outlines);
            }
        }
    }
    if !lost.is_empty() && inside.others > 0 {
        return None;
    }
    losses.append(&mut lost);
    Some(affine)
}

fn map_loss(op: &StepOp) -> ExportTextLoss {
    match op {
        StepOp::Perspective { .. } => ExportTextLoss::Perspective,
        _ => ExportTextLoss::Bend,
    }
}

struct ReadSteps {
    affine: Affine64,
    warp: Option<(TypeWarp, [f64; 4])>,
    outline: Option<(f64, RgbColor, bool)>,
}

fn plain_outline(steps: &StepList) -> Option<usize> {
    let mut paints = steps.entries.iter().enumerate().filter(|(_, e)| matches!(e, StepEntry::Paint(_)));
    let (index, entry) = paints.next()?;
    let StepEntry::Paint(PaintEntry::Stroke(Stroke { paint: Paint::Color { .. }, profile: None, .. })) = entry else {
        return None;
    };
    let mapped_after = steps.entries[index..].iter().any(|e| matches!(e, StepEntry::Map { .. }));
    (paints.next().is_none() && !mapped_after).then_some(index)
}

fn strip_outline(text: &TextItem, outlined: bool) -> TextItem {
    let mut text = text.clone();
    text.hidden = false;
    if outlined
        && let Some(steps) = &text.steps
        && let Some(index) = plain_outline(steps)
    {
        let mut entries = steps.entries.to_vec();
        entries.remove(index);
        text.steps = Some(Arc::new(StepList::new(entries)));
    }
    text
}

fn read_steps(steps: Option<&StepList>, losses: &mut Losses) -> ReadSteps {
    let mut out = ReadSteps { affine: Affine64::default(), warp: None, outline: None };
    let Some(steps) = steps else { return out };
    let outline = plain_outline(steps);
    let mut contents_seen = false;
    for (index, entry) in steps.entries.iter().enumerate() {
        match entry {
            StepEntry::Contents { .. } => contents_seen = true,
            StepEntry::Map { op, .. } => match op.as_ref() {
                StepOp::Affine(map) => out.affine = map.compose(out.affine),
                &StepOp::Bend { style, vertical, bend, hd, vd, rect: [x, y, w, h] }
                    if out.warp.is_none() && out.affine.is_identity() =>
                {
                    if let Some(style) = usize::from(style).checked_sub(1) {
                        let warp = TypeWarp { style, vertical, bend, horizontal: hd, perspective: vd };
                        out.warp = Some((warp, [x, y, x + w, y + h]));
                    }
                }
                op => {
                    losses.insert(map_loss(op));
                }
            },
            StepEntry::Paint(PaintEntry::Stroke(stroke)) if outline == Some(index) => {
                out.outline = stroke.paint.rgb().map(|color| (stroke.width, color, contents_seen));
            }
            StepEntry::Paint(_) => {
                losses.insert(ExportTextLoss::Outlines);
            }
        }
    }
    out
}

struct Converter<'a> {
    story: &'a Story,
    frame: &'a Frame,
    result: Option<&'a TextResult>,
    picture: Option<[f64; 2]>,
    space: RgbSpace,
    losses: &'a mut Losses,
}

impl Converter<'_> {
    fn is_vertical(&self) -> bool {
        !matches!(self.story.writing, None | Some(WritingMode::HorizontalTb))
    }

    fn convert(mut self) -> Option<TypeText> {
        let story = self.story;
        let vertical = self.is_vertical();
        if story.writing == Some(WritingMode::VerticalLr) {
            self.losses.insert(ExportTextLoss::VerticalSettings);
        }
        let cells = self.read_spans(vertical);
        let fit = self.result.map_or(1.0, |result| result.fit);
        let mut words = Words::default();
        let mut runs: Vec<(usize, TypeStyle)> = Vec::new();
        let mut at = 0;
        for &(len, style) in &story.runs {
            let end = at + usize::try_from(len).ok()?;
            let char_style = story.chars.get(usize::try_from(style).ok()?)?;
            let base = self.type_style(char_style, fit);
            if vertical && base.roman == RomanDirection::Sideways && story.text.get(at..end)?.contains(is_upright) {
                self.losses.insert(ExportTextLoss::VerticalSettings);
            }
            let mut from = at;
            while from < end {
                let next = cells.partition_point(|cell| cell[1] <= from);
                let mut style = base.clone();
                let to = match cells.get(next) {
                    Some(&[start, cell_end]) if start <= from => {
                        style.roman = RomanDirection::Combined;
                        cell_end.min(end)
                    }
                    Some(&[start, _]) => start.min(end),
                    None => end,
                };
                let written = words.push(&story.text, from..to, char_style)?;
                match runs.last_mut() {
                    Some((len, last)) if *last == style => *len += written,
                    _ => runs.push((written, style)),
                }
                from = to;
            }
            at = end;
        }
        words.offsets.push(words.out.len());

        let mut paragraphs = Vec::with_capacity(story.para_rows.len());
        let mut end_style = TypeStyle::default();
        let mut lines = story.text.split('\n');
        for &(paragraph, insertion) in &story.para_rows {
            let insertion = story.chars.get(usize::try_from(insertion).ok()?)?;
            let style = story.paragraphs.get(usize::try_from(paragraph).ok()?)?;
            paragraphs.push(self.paragraph(style, insertion, lines.next().unwrap_or(""), fit));
            end_style = self.type_style(insertion, fit);
        }
        let kerns = self.kerns(&words);
        let shape = self.shape()?;
        let bounds = match &shape {
            TypeShape::Box(area) => *area,
            TypeShape::Area(sides) => extent(sides.as_flattened()).unwrap_or_default(),
            TypeShape::Point | TypeShape::Path(_) => self.drawn_area().unwrap_or_default(),
        };
        Some(TypeText {
            text: words.out,
            runs,
            end_style,
            paragraphs,
            kerns,
            vertical,
            no_room: self.result.is_some_and(|result| {
                result.playback.stamp.mode == ResultMode::SourcePixels && result.consumed.len == 0 && !story.text.is_empty()
            }),
            shape,
            bounds,
            ..TypeText::default()
        })
    }

    fn read_spans(&mut self, vertical: bool) -> Vec<[usize; 2]> {
        let text = &self.story.text;
        let mut combined = Vec::new();
        let mut separate = Vec::new();
        for span in &self.story.spans {
            let range = [span.range.start as usize, (span.range.start + span.range.len) as usize];
            match &span.body {
                SpanBody::Pair(_) => {}
                SpanBody::Upright(upright) if upright.mode == UprightMode::Combine => combined.push(range),
                SpanBody::Upright(_) => separate.push(range),
                SpanBody::Reading(_) => {
                    self.losses.insert(ExportTextLoss::Readings);
                }
                SpanBody::Treatment(_) | SpanBody::Pen(_) | SpanBody::Fit(_) => {
                    self.losses.insert(ExportTextLoss::MovedLetters);
                }
            }
        }
        if vertical {
            let mut marked: Vec<[usize; 2]> = combined.iter().chain(&separate).copied().collect();
            marked.sort_unstable();
            let mut paragraph_start = 0;
            for (line, &(style, _)) in text.split('\n').zip(&self.story.para_rows) {
                let rule = self.story.paragraphs.get(style as usize).and_then(|p| p.upright_numbers);
                if let Some((digits, pairs)) = rule {
                    automatic_cells(line, paragraph_start, (usize::from(digits), pairs), &marked, &mut combined);
                }
                paragraph_start += line.len() + 1;
            }
            combined.sort_unstable();
        }
        combined
    }

    fn kerns(&self, words: &Words) -> Vec<(usize, i64)> {
        let mut kerns: Vec<(usize, i64)> = self
            .story
            .spans
            .iter()
            .filter_map(|span| {
                let SpanBody::Pair(pair) = &span.body else { return None };
                let size = self.size_at(span.range.start as usize);
                let amount = pair.kern.map_or(0.0, |kern| in_em(kern, size));
                let seam = words.offset((span.range.start + pair.seam) as usize)?;
                Some((seam, (amount * 1000.0).round() as i64))
            })
            .collect();
        kerns.sort_unstable();
        kerns
    }

    fn size_at(&self, offset: usize) -> f64 {
        let mut at = 0;
        for &(len, style) in &self.story.runs {
            at += len as usize;
            if offset < at {
                return self.story.chars.get(style as usize).and_then(|c| c.size).unwrap_or(DEFAULT_SIZE);
            }
        }
        DEFAULT_SIZE
    }

    fn type_style(&mut self, style: &CharStyle, fit: f64) -> TypeStyle {
        let size = style.size.unwrap_or(DEFAULT_SIZE);
        let decoration = style.decoration.unwrap_or(0);
        if decoration & OVERLINE != 0 {
            self.losses.insert(ExportTextLoss::Overline);
        }
        if style.emphasis.is_some() {
            self.losses.insert(ExportTextLoss::EmphasisMarks);
        }
        if style.axes.as_deref().is_some_and(|axes| !axes.is_empty()) {
            self.losses.insert(ExportTextLoss::FontAxes);
        }
        let synthesis = style.synthesis.unwrap_or(0);
        let font = self.story.fonts.get(style.face as usize);
        let version = font.filter(|font| font.catalog.is_none()).and_then(|font| font.version.as_deref());
        let (kerning, features) = self.kerning_and_features(style);
        TypeStyle {
            font: font.map(postscript_name).unwrap_or_default(),
            font_version: version.unwrap_or_default().into(),
            size: size * fit,
            leading: style.leading.map(|leading| in_px(leading, size) * fit),
            tracking: style.tracking.map_or(0.0, |tracking| in_em(tracking, size) * 1000.0),
            kerning,
            baseline_shift: style.baseline_shift.map_or(0.0, |shift| in_px(shift, size) * fit),
            scale: [style.scale_x.unwrap_or(1.0), style.scale_y.unwrap_or(1.0)],
            caps: match style.case {
                Some(TextCase::SmallCaps) => TypeCaps::Small,
                Some(TextCase::Uppercase) => TypeCaps::All,
                Some(TextCase::Normal | TextCase::Lowercase | TextCase::Capitalize) | None => TypeCaps::Normal,
            },
            position: match style.position {
                Some(TextPosition::Superscript) => TypePosition::Superscript,
                Some(TextPosition::Subscript) => TypePosition::Subscript,
                Some(TextPosition::Normal) | None => TypePosition::Normal,
            },
            roman: match style.orientation {
                Some(GlyphOrientation::Upright) => RomanDirection::Upright,
                Some(GlyphOrientation::Sideways) => RomanDirection::Sideways,
                Some(GlyphOrientation::Mixed) | None => RomanDirection::Mixed,
            },
            faux_bold: synthesis & SYNTHESIS_BOLD != 0,
            faux_italic: synthesis & SYNTHESIS_ITALIC != 0,
            underline: decoration & UNDERLINE != 0,
            strikethrough: decoration & STRIKETHROUGH != 0,
            hindi_digits: style.digits == Some(DigitStyle::Arabic),
            features,
            language: style.language.as_deref().and_then(type_language),
            ..self.letter_paint(style.paint.as_deref(), fit)
        }
    }

    fn kerning_and_features(&self, style: &CharStyle) -> (TypeKerning, Vec<([u8; 4], u32)>) {
        let asked = |tag: [u8; 4]| style.features.iter().flatten().any(|(asked, value)| asked.0 == tag && *value > 0);
        let [along, across] = [self.is_vertical(), !self.is_vertical()].map(|vertical| asked(proportional_feature(vertical)));
        let east_asian = self.story.text.contains(is_east_asian);
        let kerning = match style.kerning {
            Some(Kerning::Off) => TypeKerning::Off,
            Some(Kerning::Optical) => TypeKerning::Optical,
            Some(Kerning::Metrics) | None if east_asian && !along => TypeKerning::LatinMetrics,
            Some(Kerning::Metrics) | None => TypeKerning::Metrics,
        };
        let from_metrics = east_asian && kerning == TypeKerning::Metrics;
        let mut out = TypeStyle::default();
        for (tag, value) in style.features.iter().flatten().filter(|(tag, _)| !matches!(&tag.0, b"palt" | b"vpal")) {
            out.set_feature(tag.0, *value);
        }
        if along && (across || !from_metrics) {
            out.set_feature(*b"palt", 1);
        }
        (kerning, out.features)
    }

    fn letter_paint(&mut self, paint: Option<&Style>, fit: f64) -> TypeStyle {
        let Some(paint) = paint else { return TypeStyle::default() };
        let mut out = TypeStyle { filled: false, ..TypeStyle::default() };
        for entry in &paint.entries {
            match entry {
                PaintEntry::Fill(fill) if !out.filled => {
                    let Some((color, alpha)) = self.color(&fill.paint) else { continue };
                    out = TypeStyle { filled: true, color, alpha, ..out };
                    if let Some(outline) = &mut out.outline {
                        outline.under_fill = true;
                    }
                }
                PaintEntry::Stroke(stroke) if out.outline.is_none() && stroke.profile.is_none() => {
                    let Some((color, alpha)) = self.color(&stroke.paint) else { continue };
                    if stroke.cap != Cap::Butt || stroke.join != Join::Miter {
                        self.losses.insert(ExportTextLoss::Outlines);
                    }
                    out.outline = Some(LetterOutline { color, alpha, width: stroke.width * fit, under_fill: false });
                }
                _ => {
                    self.losses.insert(ExportTextLoss::Outlines);
                }
            }
        }
        out
    }

    fn color(&mut self, paint: &Paint) -> Option<(TypeColor, f64)> {
        let color = match paint {
            Paint::Gradient { gradient, .. } => {
                self.losses.insert(ExportTextLoss::Gradients);
                gradient.stops.first().map(|(_, color)| *color)
            }
            paint => paint.rgb(),
        };
        let [red, green, blue, alpha] = color?.encoded_in(self.space).ok()?.map(f64::from);
        Some((TypeColor::Rgb([red, green, blue]), alpha))
    }

    fn paragraph(&mut self, style: &ParagraphStyle, insertion: &CharStyle, words: &str, fit: f64) -> TypeParagraph {
        let rtl = match style.direction {
            Some(TextDirection::Ltr) => false,
            Some(TextDirection::Rtl) => true,
            Some(TextDirection::Auto) | None => starts_right_to_left(words),
        };
        let punctuation = match (style.punctuation_width, style.gap_beside_latin) {
            (Some(PunctuationWidth::Half), _) => Some(TypePunctuation::Half),
            (Some(PunctuationWidth::Full), _) => Some(TypePunctuation::Full),
            (Some(PunctuationWidth::Auto) | None, gap) => gap.map(|_| TypePunctuation::Off),
        };
        let gap_lost = style.gap_beside_latin.is_some_and(|gap| gap.value != 0.0 || punctuation != Some(TypePunctuation::Off));
        let vertical = self.is_vertical();
        let line_up = match style.mixed_sizes {
            Some(MixedSizeAlign::Baseline) => Some(TypeLineUp::Baseline),
            Some(MixedSizeAlign::Top) if vertical => Some(TypeLineUp::Top),
            Some(MixedSizeAlign::Bottom) if vertical => Some(TypeLineUp::Bottom),
            _ => None,
        };
        let ruled = matches!(style.breaks, Some(LineBreaks::Even))
            || matches!(style.korean_breaks, Some(KoreanBreaks::Syllables))
            || gap_lost
            || style.mixed_sizes.is_some() && line_up.is_none();
        if ruled {
            self.losses.insert(ExportTextLoss::LineRules);
        }
        let side = |align: Option<TextAlign>| match (align.unwrap_or(TextAlign::Start), rtl) {
            (TextAlign::Start, false) | (TextAlign::End, true) | (TextAlign::Left, _) => TypeAlign::Left,
            (TextAlign::Start, true) | (TextAlign::End, false) | (TextAlign::Right, _) => TypeAlign::Right,
            (TextAlign::Center, _) => TypeAlign::Center,
            (TextAlign::Justify, _) => TypeAlign::JustifyAll,
        };
        let align = match (style.alignment, side(style.last_line)) {
            (Some(TextAlign::Justify), TypeAlign::Right) => TypeAlign::JustifyRight,
            (Some(TextAlign::Justify), TypeAlign::Center) => TypeAlign::JustifyCenter,
            (Some(TextAlign::Justify), TypeAlign::JustifyAll) => TypeAlign::JustifyAll,
            (Some(TextAlign::Justify), _) => TypeAlign::JustifyLeft,
            (align, _) => side(align),
        };
        let size = insertion.size.unwrap_or(DEFAULT_SIZE) * fit;
        let px = |length: Option<Length>| length.map_or(0.0, |length| in_px(length, size));
        TypeParagraph {
            align,
            first_indent: px(style.first_indent),
            start_indent: px(style.start_indent),
            end_indent: px(style.end_indent),
            space_before: px(style.spacing.map(|s| s[0])),
            space_after: px(style.spacing.map(|s| s[1])),
            auto_leading: style.auto_leading.unwrap_or(DEFAULT_AUTO_LEADING),
            hyphenate: style.hyphens == Some(Hyphens::On),
            line_rules: match style.break_rules {
                Some(BreakRules::Strict) => Some(TypeLineRules::Hard),
                Some(BreakRules::Normal) => Some(TypeLineRules::Soft),
                Some(BreakRules::Loose) => Some(TypeLineRules::Off),
                Some(BreakRules::Auto) | None => None,
            },
            hanging_stops: style.hanging_stops == Some(HangingStops::WhenNeeded),
            punctuation,
            right_to_left: (rtl || style.direction == Some(TextDirection::Ltr)).then_some(rtl),
            line_up,
        }
    }

    fn shape(&mut self) -> Option<TypeShape> {
        let frame = self.frame;
        if frame.exclusions.as_deref().is_some_and(|e| !e.is_empty()) {
            self.losses.insert(ExportTextLoss::BalloonShape);
        }
        Some(match frame.kind {
            FrameKind::Point => TypeShape::Point,
            FrameKind::Box => {
                let [width, height] = frame.size?;
                TypeShape::Box([0.0, self.aligned_top(height), width, height])
            }
            FrameKind::Area => {
                if let Some(sides) = own_shape(frame) {
                    return Some(TypeShape::Area(sides));
                }
                self.losses.insert(ExportTextLoss::BalloonShape);
                let [left, top, right, bottom] = self.drawn_area()?;
                TypeShape::Box([
                    left - BALLOON_BOX_SLACK,
                    top,
                    right + BALLOON_BOX_SLACK,
                    bottom + BALLOON_BOX_SLACK,
                ])
            }
            FrameKind::Path => {
                let flags = frame.path_flags.unwrap_or(0);
                if flags & PATH_FLIPPED != 0 || !matches!(frame.path_align, None | Some(PathAlign::Baseline)) {
                    self.losses.insert(ExportTextLoss::PathSide);
                }
                let curve = frame.curve.as_deref()?.subpaths().first()?;
                let mut path = TypePath {
                    segments: curve
                        .segments()
                        .map(|s| [s.from, s.control[0], s.control[1], s.to])
                        .collect(),
                    closed: curve.closed,
                    start: 0.0,
                    end: None,
                    reversed: flags & PATH_REVERSED != 0,
                };
                let length = path.length();
                let station = |value: Length| match value.unit {
                    LengthUnit::Fraction => value.value * length,
                    LengthUnit::Px | LengthUnit::Em => value.value,
                };
                path.start = frame.start.map_or(0.0, station);
                path.end = frame.end.map(station);
                TypeShape::Path(path)
            }
        })
    }

    fn aligned_top(&mut self, height: f64) -> f64 {
        if matches!(self.frame.block_align, None | Some(BlockAlign::Start)) {
            return 0.0;
        }
        let horizontal = matches!(self.story.writing, None | Some(WritingMode::HorizontalTb));
        let first = self.result.and_then(|result| result.fragments.first()).filter(|_| horizontal);
        match first {
            Some(first) => (first.origin[1] - first.ascent).clamp(0.0, height),
            None => {
                self.losses.insert(ExportTextLoss::BoxAlign);
                0.0
            }
        }
    }

    fn drawn_area(&self) -> Option<[f64; 4]> {
        let result = self.result?;
        let mut points = Vec::new();
        for cluster in &result.clusters {
            let line = result.fragments.get(cluster.fragment as usize)?;
            let [x, y] = line.tangent;
            let ascent = [y, -x];
            for along in [[0.0; 2], cluster.advance] {
                for reach in [line.ascent, -line.descent] {
                    points.push([
                        cluster.origin[0] + along[0] + ascent[0] * reach,
                        cluster.origin[1] + along[1] + ascent[1] * reach,
                    ]);
                }
            }
        }
        for draw in &result.playback.ink {
            if let ResultDraw::Image { transform, .. } = draw
                && points.is_empty()
                && let Some([width, height]) = self.picture
            {
                let corners = [[0.0, 0.0], [width, 0.0], [0.0, height], [width, height]];
                points.extend(corners.map(|corner| transform.map(corner)));
            }
        }
        extent(&points)
    }
}

fn extent(points: &[[f64; 2]]) -> Option<[f64; 4]> {
    let first = points.first()?;
    Some(points.iter().fold([first[0], first[1], first[0], first[1]], |a, p| {
        [a[0].min(p[0]), a[1].min(p[1]), a[2].max(p[0]), a[3].max(p[1])]
    }))
}

fn own_shape(frame: &Frame) -> Option<Vec<[[f64; 2]; 4]>> {
    let [region] = frame.regions.as_deref()? else { return None };
    let [Operand::Owned { geometry, transform, .. }] = &*region.operands else { return None };
    let [side] = geometry.subpaths() else { return None };
    let from_the_top = matches!(frame.block_align, None | Some(BlockAlign::Start));
    if !side.closed || !from_the_top || region.padding != Padding::Edges([0.0; 4]) {
        return None;
    }
    let segments = side.segments().map(|s| [s.from, s.control[0], s.control[1], s.to]);
    Some(segments.map(|points| points.map(|point| transform.map(point))).collect())
}

#[derive(Default)]
struct Words {
    out: String,
    offsets: Vec<usize>,
}

impl Words {
    fn push(&mut self, source: &str, range: Range<usize>, style: &CharStyle) -> Option<usize> {
        let start = self.out.len();
        let mut before = source.get(..range.start)?.chars().next_back();
        for letter in source.get(range)?.chars() {
            self.offsets.resize(self.offsets.len() + letter.len_utf8(), self.out.len());
            let word_start = !before.is_some_and(|before| before.is_alphanumeric() || before == '\'');
            let shown = shown_digit(letter, style.digits);
            match style.case {
                Some(TextCase::Lowercase) => self.out.extend(shown.to_lowercase()),
                Some(TextCase::Capitalize) if word_start => self.out.extend(shown.to_uppercase()),
                _ => self.out.push(shown),
            }
            before = Some(letter);
        }
        Some(self.out.len() - start)
    }

    fn offset(&self, at: usize) -> Option<usize> {
        self.offsets.get(at).copied()
    }
}

fn shown_digit(letter: char, style: Option<DigitStyle>) -> char {
    let zero = match style {
        None | Some(DigitStyle::AsTyped) => return letter,
        Some(DigitStyle::Western | DigitStyle::Arabic) => '0',
        Some(DigitStyle::Persian) => '\u{6f0}',
    };
    ['0', '\u{660}', '\u{6f0}']
        .iter()
        .find_map(|&from| (letter as u32).checked_sub(from as u32).filter(|value| *value < 10))
        .and_then(|value| char::from_u32(zero as u32 + value))
        .unwrap_or(letter)
}

fn automatic_cells(
    line: &str,
    line_start: usize,
    (digits, pairs): (usize, bool),
    marked: &[[usize; 2]],
    cells: &mut Vec<[usize; 2]>,
) {
    let is_mark = |letter: char| matches!(letter, '!' | '?' | '！' | '？');
    let mut letters = line.char_indices().peekable();
    while let Some((at, letter)) = letters.next() {
        if !letter.is_ascii_digit() && !is_mark(letter) {
            continue;
        }
        let same = |other: char| if is_mark(letter) { is_mark(other) } else { other.is_ascii_digit() };
        let by_hand = |at: usize| {
            let at = line_start + at;
            let next = marked.partition_point(|range| range[1] <= at);
            marked.get(next).is_some_and(|range| range[0] <= at)
        };
        if by_hand(at) {
            continue;
        }
        let mut count = 1;
        let mut end = at + letter.len_utf8();
        while let Some(&(next, other)) = letters.peek() {
            if !same(other) || by_hand(next) {
                break;
            }
            count += 1;
            end = next + other.len_utf8();
            letters.next();
        }
        let joined = matches!(letters.peek(), Some((_, '\u{fe0f}' | '\u{20e3}')));
        let one_cell = if is_mark(letter) { pairs && count == 2 } else { count <= digits };
        if one_cell && !joined {
            cells.push([line_start + at, line_start + end]);
        }
    }
}

fn starts_right_to_left(words: &str) -> bool {
    let first = words.chars().find(|letter| letter.is_alphabetic());
    first.is_some_and(|letter| {
        matches!(
            letter,
            '\u{590}'..='\u{8ff}'
                | '\u{fb1d}'..='\u{fdff}'
                | '\u{fe70}'..='\u{feff}'
                | '\u{10800}'..='\u{10fff}'
                | '\u{1e800}'..='\u{1efff}'
        )
    })
}

fn in_px(length: Length, size: f64) -> f64 {
    match length.unit {
        LengthUnit::Px => length.value,
        LengthUnit::Em | LengthUnit::Fraction => length.value * size,
    }
}

fn in_em(length: Length, size: f64) -> f64 {
    match length.unit {
        LengthUnit::Px => length.value / size,
        LengthUnit::Em | LengthUnit::Fraction => length.value,
    }
}

fn postscript_name(font: &FontDescriptor) -> String {
    if let Some(name) = &font.postscript {
        return name.to_string();
    }
    let joined = |name: &str| name.split_whitespace().collect::<String>();
    let family = font.families.first().map(|name| joined(name)).unwrap_or_default();
    let face = match &font.subfamily {
        Some(name) => joined(name),
        None => {
            let bold = font.weight.is_some_and(|weight| weight >= BOLD_WEIGHT);
            let italic = !matches!(font.slant, None | Some(FontSlant::Upright));
            match (bold, italic) {
                (false, false) => "Regular",
                (true, false) => "Bold",
                (false, true) => "Italic",
                (true, true) => "BoldItalic",
            }
            .to_owned()
        }
    };
    format!("{family}-{face}")
}
