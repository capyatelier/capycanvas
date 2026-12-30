use super::{
    FORCED_LINE, PATH_REVERSED, STRIKETHROUGH, SYNTHESIS_BOLD, SYNTHESIS_ITALIC, UNDERLINE,
};
use crate::{color::PsdColorPlan, report::ReportKind};
use layer_core::{
    authored::{
        Affine64, Image, ImportTextSetting, Resource,
        text::{
            BreakRules, CharStyle, CoverageRef, DigitStyle, FontDescriptor, FontSlant, Frame,
            GlyphOrientation, HangingStops, Hyphens, ImageSampling, Kerning, Length, MixedSizeAlign,
            Operand, Padding, PairSpan, ParagraphStyle, PunctuationWidth, Region, ResultDraw,
            Span, SpanBody, StepEntry, StepList, StepOp, Story, Tag4, TextAlign,
            TextCase, TextDirection, TextItem, TextPosition, TextRange, TextResult,
            UprightMode, UprightSpan, WritingMode,
        },
        text_edits::is_combining_mark,
        vector::{
            Anchor, AnchorKind, Cap, Fill, FillRule, ItemId, Join, Paint, PaintEntry, PathGeometry,
            Record, Slot, Stroke, Style, Subpath, VectorObject, map::PlaneMap,
        },
    },
    color::RgbColor,
    package::text_result::encode_result,
};
use psd_format::text::{
    RomanDirection, TYPE_LANGUAGES, TypeAlign, TypeCaps, TypeColor, TypeKerning, TypeLineRules,
    TypeLineUp, TypeParagraph, TypePosition, TypePunctuation, TypeSetting, TypeShape, TypeStyle, TypeText,
    is_east_asian,
};
use std::sync::Arc;

const UNNAMED_FAMILY: &str = "sans-serif";
const MITER_LIMIT: f64 = 4.0;
const JOINER: char = '\u{200d}';

pub(crate) struct LayerPicture {
    pub image: Image,
    pub offset: [i64; 2],
}

pub(crate) fn live_text(
    text: &TypeText,
    picture: Option<LayerPicture>,
    colors: &PsdColorPlan,
) -> Option<VectorObject> {
    let origin = match text.shape {
        TypeShape::Box([left, top, ..]) => [left, top],
        TypeShape::Point | TypeShape::Area(_) | TypeShape::Path(_) => [0.0; 2],
    };
    let placement = Affine64(text.transform).compose(translation(origin)).canonical();
    placement.validate().ok()?;
    let to_frame = placement.inverse()?;
    let story = story(text, colors)?;
    let picture = picture.map(|p| (p.image, translation(p.offset.map(|v| v as f64))));
    let shown = if text.no_room { 0 } else { story.text.len() };
    let result = picture_result(shown, picture.as_ref().map(|(_, m)| to_frame.compose(*m)));
    let frame = frame(&text.shape)?.canonical_encode().ok()?;

    let mut item = TextItem::new(ItemId(1), 0, 1, frame.into());
    item.placement = placement;
    item.steps = bend(text, origin);
    let mut slots = vec![
        Slot::TextStory(Resource::from(story.canonical_encode().ok()?)),
        Slot::TextResult(Resource::from(encode_result(&result))),
    ];
    if let Some((image, _)) = &picture {
        item.media = Box::from([slots.len()]);
        slots.push(Slot::Image(image.clone()));
    }
    let chunks = VectorObject::from_records(vec![Record::Text(Box::new(item))]).chunks().to_vec();
    let vector = VectorObject::with_slots(chunks, slots.into());
    match picture {
        Some((image, place)) => vector.with_captured_fallback(image, place).ok(),
        None => Some(vector),
    }
}

pub(crate) fn settings_not_kept(text: &TypeText) -> impl Iterator<Item = ReportKind> + '_ {
    text.not_kept.iter().map(|setting| ReportKind::TextSettingNotKept {
        setting: match setting {
            TypeSetting::Spacing => ImportTextSetting::Spacing,
            TypeSetting::LineBreaks => ImportTextSetting::LineBreaks,
            TypeSetting::LineUp => ImportTextSetting::LineUp,
            TypeSetting::HardEdges => ImportTextSetting::HardEdges,
            TypeSetting::Alternates => ImportTextSetting::Alternates,
            TypeSetting::NamedStyles => ImportTextSetting::NamedStyles,
            TypeSetting::Font => ImportTextSetting::Font,
        },
    })
}

fn translation([x, y]: [f64; 2]) -> Affine64 {
    Affine64([1.0, 0.0, 0.0, 1.0, x, y])
}

pub(super) fn picture_result(text_bytes: usize, image_to_frame: Option<Affine64>) -> TextResult {
    let mut result = TextResult::waiting(range(0, text_bytes));
    if let Some(matrix) = image_to_frame {
        result.playback.silhouette = Box::from([CoverageRef::Image(0)]);
        result.playback.ink = Box::from([ResultDraw::Image {
            media_key: 0,
            transform: matrix.canonical(),
            sampling: ImageSampling::Linear,
            cluster: None,
            glyph: None,
        }]);
    }
    result
}

fn story(text: &TypeText, colors: &PsdColorPlan) -> Option<Story> {
    let mut fonts = Vec::new();
    let mut chars = Vec::new();
    let mut runs = Vec::new();
    let mut combined: Vec<[usize; 2]> = Vec::new();
    let mut paragraph_ends = Vec::new();
    let mut at = 0usize;
    let metrics_feature = text.text.contains(is_east_asian).then(|| proportional_feature(text.vertical));
    for (len, style) in &text.runs {
        let (start, end) = (at, at.checked_add(*len)?);
        let slice = text.text.get(start..end)?;
        at = end;
        if slice.is_empty() {
            continue;
        }
        for (piece, orientation) in standing(slice, style.roman, text.vertical) {
            let index = add_style(style, orientation, metrics_feature, colors, &mut fonts, &mut chars)?;
            runs.push((piece.len() as u64, index));
            paragraph_ends.extend(piece.bytes().filter(|&b| b == b'\n').map(|_| index));
        }
        if style.roman == RomanDirection::Combined {
            let mut from = start;
            for piece in slice.split_inclusive(['\n', FORCED_LINE]) {
                let to = from + piece.trim_end_matches(['\n', FORCED_LINE]).len();
                match combined.last_mut() {
                    Some(last) if last[1] == from => last[1] = to,
                    _ => combined.push([from, to]),
                }
                from += piece.len();
            }
        }
    }
    if at != text.text.len() {
        return None;
    }
    let end_orientation = standing("A", text.end_style.roman, text.vertical).next()?.1;
    paragraph_ends.push(add_style(&text.end_style, end_orientation, metrics_feature, colors, &mut fonts, &mut chars)?);
    if paragraph_ends.len() != text.paragraphs.len() {
        return None;
    }

    let mut spans: Vec<(TextRange, SpanBody)> = combined
        .into_iter()
        .filter(|[start, end]| start < end)
        .map(|[start, end]| {
            let upright = UprightSpan { mode: UprightMode::Combine };
            (range(start, end), SpanBody::Upright(upright))
        })
        .collect();
    spans.extend(text.kerns.iter().filter_map(|&(seam, amount)| {
        let [start, end] = letters_beside(&text.text, seam)?;
        let pair = PairSpan {
            seam: (seam - start) as u64,
            kern: Some(Length::em(amount as f64 / 1000.0)),
        };
        Some((range(start, end), SpanBody::Pair(pair)))
    }));
    spans.sort_by_key(|(range, _)| (range.start, std::cmp::Reverse(range.len)));
    let spans: Box<[Span]> =
        (1..).zip(spans).map(|(mark, (range, body))| Span { mark, range, body }).collect();

    Some(Story {
        text: text.text.as_str().into(),
        fonts: fonts.into(),
        chars: chars.into(),
        paragraphs: text.paragraphs.iter().map(paragraph_style).collect(),
        runs: runs.into(),
        para_rows: (0..).zip(paragraph_ends).collect(),
        next_mark: (!spans.is_empty()).then_some(spans.len() as u64 + 1),
        spans,
        writing: text.vertical.then_some(WritingMode::VerticalRl),
    })
}

fn letters_beside(text: &str, seam: usize) -> Option<[usize; 2]> {
    let (before, after) = text.split_at_checked(seam)?;
    let in_line = |letter: char| !matches!(letter, '\n' | FORCED_LINE);
    let begins = |text: &str, at: usize, letter: char| {
        !in_line(letter)
            || !is_combining_mark(letter)
                && !matches!(letter, JOINER | '\u{1f3fb}'..='\u{1f3ff}')
                && !text[..at].ends_with(JOINER)
    };
    let (start, first) = before.char_indices().rev().find(|&(at, letter)| begins(before, at, letter))?;
    let second = after.chars().next()?;
    let whole = begins(text, seam, second);
    let mut rest = after.char_indices().skip(1);
    let end = rest.find(|&(at, letter)| begins(after, at, letter)).map_or(after.len(), |(at, _)| at);
    (whole && in_line(first) && in_line(second)).then_some([start, seam + end])
}

fn standing(run: &str, roman: RomanDirection, vertical: bool) -> impl Iterator<Item = (&str, Option<GlyphOrientation>)> {
    let sideways = vertical && roman == RomanDirection::Sideways;
    let upright = (roman == RomanDirection::Upright).then_some(GlyphOrientation::Upright);
    let mut rest = run;
    std::iter::from_fn(move || {
        let first = rest.chars().next()?;
        let stands = |letter: char| sideways && !is_upright(letter);
        let lies = stands(first);
        let end = rest.find(|letter| stands(letter) != lies).unwrap_or(rest.len());
        let (piece, after) = rest.split_at(end);
        rest = after;
        Some((piece, if lies { Some(GlyphOrientation::Sideways) } else { upright }))
    })
}

pub(super) fn is_upright(letter: char) -> bool {
    matches!(letter, '\u{1100}'..='\u{11ff}' | '\u{2e80}'..='\u{a4cf}' | '\u{a960}'..='\u{a97f}' | '\u{ac00}'..='\u{d7ff}'
        | '\u{f900}'..='\u{faff}' | '\u{fe10}'..='\u{fe1f}' | '\u{fe30}'..='\u{fe4f}' | '\u{ff01}'..='\u{ffef}'
        | '\u{1f000}'..='\u{3ffff}')
}

fn range(start: usize, end: usize) -> TextRange {
    TextRange::new(start as u64, (end - start) as u64)
}

pub(super) fn proportional_feature(vertical: bool) -> [u8; 4] {
    if vertical { *b"vpal" } else { *b"palt" }
}

fn features(style: &TypeStyle, metrics_feature: Option<[u8; 4]>) -> Box<[(Tag4, u32)]> {
    let mut wanted = style.clone();
    if style.feature(b"palt").is_some_and(|value| value > 0) {
        wanted.set_feature(*b"vpal", 1);
    } else if let Some(tag) = metrics_feature.filter(|_| style.kerning == TypeKerning::Metrics) {
        wanted.set_feature(tag, 1);
    }
    wanted.features.into_iter().map(|(tag, value)| (Tag4(tag), value)).collect()
}

fn add_style(
    style: &TypeStyle,
    orientation: Option<GlyphOrientation>,
    metrics_feature: Option<[u8; 4]>,
    colors: &PsdColorPlan,
    fonts: &mut Vec<FontDescriptor>,
    chars: &mut Vec<CharStyle>,
) -> Option<u64> {
    let mut out = CharStyle::new(fonts.len() as u64);
    out.size = Some(style.size);
    out.language = style.language.and_then(|number| TYPE_LANGUAGES.get(number)).map(|tag| (*tag).into());
    out.paint = Some(Arc::new(letter_paint(style, colors)?));
    out.tracking = Some(Length::em(style.tracking / 1000.0));
    out.kerning = Some(match style.kerning {
        TypeKerning::Off => Kerning::Off,
        TypeKerning::Metrics | TypeKerning::LatinMetrics => Kerning::Metrics,
        TypeKerning::Optical => Kerning::Optical,
    });
    out.leading = style.leading.filter(|v| *v > 0.0).map(Length::px);
    out.baseline_shift = Some(Length::px(style.baseline_shift));
    out.scale_x = Some(style.scale[0]);
    out.scale_y = Some(style.scale[1]);
    out.case = Some(match style.caps {
        TypeCaps::Normal => TextCase::Normal,
        TypeCaps::Small => TextCase::SmallCaps,
        TypeCaps::All => TextCase::Uppercase,
    });
    out.position = Some(match style.position {
        TypePosition::Normal => TextPosition::Normal,
        TypePosition::Superscript => TextPosition::Superscript,
        TypePosition::Subscript => TextPosition::Subscript,
    });
    out.synthesis = Some(
        mask(style.faux_bold, SYNTHESIS_BOLD) | mask(style.faux_italic, SYNTHESIS_ITALIC),
    );
    out.decoration =
        Some(mask(style.underline, UNDERLINE) | mask(style.strikethrough, STRIKETHROUGH));
    out.orientation = orientation;
    out.digits = style.hindi_digits.then_some(DigitStyle::Arabic);
    out.features = Some(features(style, metrics_feature));
    fonts.push(font_request(&style.font, &style.font_version));
    chars.push(out);
    Some(chars.len() as u64 - 1)
}

fn mask(on: bool, bit: u8) -> u8 {
    if on { bit } else { 0 }
}

fn letter_paint(style: &TypeStyle, colors: &PsdColorPlan) -> Option<Style> {
    let mut entries = Vec::with_capacity(2);
    if style.filled {
        let paint = Paint::color(paint_color(style.color, style.alpha, colors)?);
        entries.push(PaintEntry::Fill(Fill { paint, unknown: None }));
    }
    if let Some(outline) = &style.outline {
        entries.push(PaintEntry::Stroke(Stroke {
            paint: Paint::color(paint_color(outline.color, outline.alpha, colors)?),
            width: outline.width,
            cap: Cap::Butt,
            join: Join::Miter,
            miter_limit: MITER_LIMIT,
            profile: None,
            unknown: None,
        }));
        if outline.under_fill {
            entries.reverse();
        }
    }
    Some(Style::new(entries))
}

fn paint_color(color: TypeColor, alpha: f64, colors: &PsdColorPlan) -> Option<RgbColor> {
    let mut color = match color {
        TypeColor::Gray(level) => colors.convert_gray_swatch(level as f32),
        TypeColor::Rgb(rgb) => colors.convert_source_rgb_swatch(rgb.map(|v| v as f32)),
        TypeColor::Cmyk(cmyk) => colors.convert_cmyk_swatch(cmyk),
        TypeColor::Lab(lab) => colors.convert_lab_swatch(lab),
    }?;
    color.rgba[3] = alpha.clamp(0.0, 1.0) as f32;
    Some(color)
}

fn paragraph_style(paragraph: &TypeParagraph) -> ParagraphStyle {
    let (alignment, last_line) = match paragraph.align {
        TypeAlign::Left => (TextAlign::Left, None),
        TypeAlign::Right => (TextAlign::Right, None),
        TypeAlign::Center => (TextAlign::Center, None),
        TypeAlign::JustifyLeft => (TextAlign::Justify, Some(TextAlign::Left)),
        TypeAlign::JustifyRight => (TextAlign::Justify, Some(TextAlign::Right)),
        TypeAlign::JustifyCenter => (TextAlign::Justify, Some(TextAlign::Center)),
        TypeAlign::JustifyAll => (TextAlign::Justify, Some(TextAlign::Justify)),
    };
    ParagraphStyle {
        alignment: Some(alignment),
        last_line,
        first_indent: Some(Length::px(paragraph.first_indent)),
        start_indent: Some(Length::px(paragraph.start_indent)),
        end_indent: Some(Length::px(paragraph.end_indent)),
        spacing: Some([paragraph.space_before, paragraph.space_after].map(|v| Length::px(v.max(0.0)))),
        auto_leading: Some(paragraph.auto_leading).filter(|v| *v > 0.0),
        hyphens: Some(if paragraph.hyphenate { Hyphens::On } else { Hyphens::Off }),
        direction: paragraph.right_to_left.map(|rtl| if rtl { TextDirection::Rtl } else { TextDirection::Ltr }),
        break_rules: paragraph.line_rules.map(|rules| match rules {
            TypeLineRules::Off => BreakRules::Loose,
            TypeLineRules::Soft => BreakRules::Normal,
            TypeLineRules::Hard => BreakRules::Strict,
        }),
        mixed_sizes: paragraph.line_up.map(|line_up| match line_up {
            TypeLineUp::Baseline => MixedSizeAlign::Baseline,
            TypeLineUp::Top => MixedSizeAlign::Top,
            TypeLineUp::Bottom => MixedSizeAlign::Bottom,
        }),
        hanging_stops: paragraph.hanging_stops.then_some(HangingStops::WhenNeeded),
        punctuation_width: match paragraph.punctuation {
            None | Some(TypePunctuation::Off) => None,
            Some(TypePunctuation::Half) => Some(PunctuationWidth::Half),
            Some(TypePunctuation::FullInside | TypePunctuation::FullMostly | TypePunctuation::Full) => Some(PunctuationWidth::Full),
        },
        gap_beside_latin: (paragraph.punctuation == Some(TypePunctuation::Off)).then_some(Length::em(0.0)),
        ..ParagraphStyle::default()
    }
}

fn frame(shape: &TypeShape) -> Option<Frame> {
    Some(match shape {
        TypeShape::Point => Frame::point(),
        TypeShape::Box([left, top, right, bottom]) => Frame::box_frame(right - left, bottom - top),
        TypeShape::Path(path) => Frame {
            start: Some(Length::px(path.start)),
            end: path.end.map(Length::px),
            path_flags: Some(mask(path.reversed, PATH_REVERSED)),
            ..Frame::path(Arc::new(curve(&path.segments, path.closed)?))
        },
        TypeShape::Area(sides) => Frame::area(vec![Region {
            operands: Box::new([Operand::Owned {
                geometry: Arc::new(curve(sides, true)?),
                rule: FillRule::NonZero,
                transform: Affine64::default(),
            }]),
            padding: Padding::Edges([0.0; 4]),
        }]),
    })
}

fn curve(segments: &[[[f64; 2]; 4]], closed: bool) -> Option<PathGeometry> {
    let handle = |from: [f64; 2], to: [f64; 2]| [to[0] - from[0], to[1] - from[1]];
    let mut anchors = Vec::with_capacity(segments.len() + 1);
    let last = segments.last()?;
    let mut incoming = if closed { handle(last[3], last[2]) } else { [0.0; 2] };
    for [from, out, into, to] in segments {
        anchors.push(Anchor::new(*from, incoming, handle(*from, *out), AnchorKind::CORNER));
        incoming = handle(*to, *into);
    }
    if !closed {
        anchors.push(Anchor::new(last[3], incoming, [0.0; 2], AnchorKind::CORNER));
    }
    PathGeometry::new(vec![Subpath::new(&anchors, closed)]).ok()
}

fn bend(text: &TypeText, origin: [f64; 2]) -> Option<Arc<StepList>> {
    let warp = text.warp?;
    let [left, top, right, bottom] = text.bounds;
    let extent = |low: f64, high: f64| if high > low { high - low } else { 1.0 };
    let op = StepOp::Bend {
        style: warp.style as u8 + 1,
        vertical: warp.vertical,
        bend: warp.bend,
        hd: warp.horizontal,
        vd: warp.perspective,
        rect: [left - origin[0], top - origin[1], extent(left, right), extent(top, bottom)],
    };
    PlaneMap::new(&op)?;
    Some(Arc::new(StepList::new(vec![
        StepEntry::Map { op: Arc::new(op), unknown: None },
        StepEntry::Contents { unknown: None },
    ])))
}

fn font_request(name: &str, version: &str) -> FontDescriptor {
    if name.is_empty() {
        return FontDescriptor::new(vec![UNNAMED_FAMILY.into()]);
    }
    let family = name.split_once('-').map_or(name, |(family, _)| family);
    let stated = font_library::stated_by(name);
    let plain = name.to_ascii_lowercase();
    let oblique = plain.contains("oblique") || plain.contains("slanted") || plain.ends_with("obl");
    FontDescriptor {
        postscript: Some(name.into()),
        weight: stated.weight.map(f64::from),
        width: stated.width.map(|width| f64::from(width) / 100.0),
        version: (!version.is_empty()).then(|| version.into()),
        slant: (stated.italic == Some(true) && !oblique).then_some(FontSlant::Italic),
        ..FontDescriptor::new(vec![readable_family(family).into()])
    }
}

fn readable_family(name: &str) -> String {
    let base = ["PSMT", "PS", "MT"]
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix).filter(|rest| !rest.is_empty()))
        .unwrap_or(name);
    let letters: Vec<char> = base.chars().collect();
    let mut out = String::with_capacity(base.len() + 4);
    for (index, &letter) in letters.iter().enumerate() {
        let word_start = letter.is_uppercase()
            && index > 0
            && (letters[index - 1].is_lowercase()
                || letters[index - 1].is_uppercase()
                    && letters.get(index + 1).is_some_and(|next| next.is_lowercase()));
        if word_start {
            out.push(' ');
        }
        out.push(letter);
    }
    out
}
