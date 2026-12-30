use super::*;
use layer_core::authored::{
    text::{CaretAffinity, ReadingLayout, ReadingSide, SpanBody, Story, WritingMode, has_hard_break},
    text_reading::{
        ParsedReading, ReadingMismatchHighlight, ReadingParseError, base_grapheme_lens,
        is_story_length_limit_error, parse_reading_input,
    },
};
use layer_text::{CaretPos, EditMap, SelectionRange};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ReadingFieldView {
    pub base: Arc<str>,
    pub value: Arc<str>,
    pub base_highlight: Option<(u32, u32)>,
    pub input_highlight: Option<(u32, u32)>,
    pub error: Option<Arc<str>>,
    pub invalid: bool,
    pub example: Option<Arc<str>>,
    pub can_prev: bool,
    pub can_next: bool,
    pub remove_count: usize,
    pub anchor_rect: [f32; 4],
    pub vertical: bool,
    pub reading_on_right: bool,
    pub field_revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReadingError {
    Parse(ReadingParseError),
    TooLong,
    LayoutFailed,
}

#[derive(Clone)]
struct StoryPair {
    start: usize,
    end: usize,
    text: Arc<str>,
    layout: ReadingLayout,
    side: Option<ReadingSide>,
}

#[derive(Clone)]
struct PreviewKey {
    token: Arc<()>,
    place: Option<Place>,
    base_rev: u64,
    draft_rev: u64,
}

#[derive(Clone)]
pub(super) struct ReadingPreviewJob {
    key: PreviewKey,
    typed: TypedText,
}

pub(super) struct ReadingPreviewReply {
    key: PreviewKey,
    pub(super) laid: Option<Box<Laid>>,
}

impl ReadingPreviewJob {
    pub(super) fn run(self, layout: &dyn TextLayout) -> ReadingPreviewReply {
        ReadingPreviewReply { key: self.key, laid: self.typed.lay_out(layout).map(Box::new) }
    }
}

pub(super) struct ReadingDraft {
    doc_owner: u64,
    opening_selection: SelectionRange,
    pub(super) target: (usize, usize),
    grapheme_lens: Vec<usize>,
    base_text: Arc<str>,
    anchor_doc_bounds: [f64; 4],
    existing: Option<StoryPair>,
    pub(super) scope_selection: Option<(usize, usize)>,
    bulk_scope: Option<(usize, usize, usize)>,
    selection_targets: Vec<(usize, usize)>,
    visited_targets: Vec<(usize, usize)>,
    value: String,
    edited: bool,
    field_undo: Vec<String>,
    field_redo: Vec<String>,
    field_revision: u64,
    draft_rev: u64,
    pub(super) asked_rev: u64,
    preview_story: Option<(u64, Arc<Story>)>,
    pub(super) preview_laid: Option<(u64, Arc<Laid>)>,
    error: Option<ReadingError>,
    show_error: bool,
}

impl ReadingDraft {
    pub(super) fn pending_delete(&self) -> bool {
        self.edited && self.existing.is_some() && self.error.is_none()
            && matches!(parse_reading_input(&self.value, &self.grapheme_lens), Ok(ParsedReading::Empty))
    }

    pub(super) fn base_error_range(&self) -> Option<(usize, usize)> {
        self.show_error.then_some(self.error).flatten().and_then(|e| match e {
            ReadingError::Parse(ReadingParseError::CountMismatch {
                highlight: ReadingMismatchHighlight::BaseRange(s, e), ..
            }) => Some((self.target.0 + s, self.target.0 + e)),
            _ => None,
        })
    }
}

fn is_han(ch: char) -> bool {
    matches!(ch as u32, 0x3005..=0x3007 | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x323AF)
}

fn is_hangul(ch: char) -> bool {
    matches!(ch as u32, 0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF)
}

fn reading_example_for(existing: Option<&StoryPair>, base_text: &str, lang_tag: &str) -> Option<Arc<str>> {
    if existing.is_some_and(|p| p.layout == ReadingLayout::Zhuyin) {
        return Some(Arc::from("ㄊㄞˊ ㄨㄢ"));
    }
    let t = lang_tag.to_ascii_lowercase().replace('_', "-");
    if t.starts_with("zh-hant") || t.starts_with("zh-tw") || t.starts_with("zh-hk") || t.starts_with("zh-mo") {
        Some(Arc::from("ㄊㄞˊ ㄨㄢ"))
    } else if t == "zh" || t.starts_with("zh-hans") || t.starts_with("zh-cn") || t.starts_with("zh-sg")
        || t == "ko" || t.starts_with("ko-") || base_text.chars().any(is_hangul)
    {
        None
    } else {
        Some(Arc::from("とう きょう"))
    }
}

fn is_hard_break(ch: char) -> bool { matches!(ch, '\n' | '\u{2028}') }

fn is_ignorable_punct(ch: char) -> bool {
    ch.is_whitespace() || ch.is_ascii_punctuation() || matches!(ch as u32,
        0x2010..=0x206F | 0x3000..=0x3004 | 0x3008..=0x303F | 0x30FB
        | 0xFF01..=0xFF0F | 0xFF1A..=0xFF20 | 0xFF3B..=0xFF40 | 0xFF5B..=0xFF65)
}

fn visit_map(visit: &Visit) -> Arc<EditMap> {
    visit.map().cloned().unwrap_or_else(|| Arc::new(EditMap::empty(visit.words.story.writing.unwrap_or(WritingMode::HorizontalTb))))
}

fn story_pairs(story: &Story) -> Vec<StoryPair> {
    let mut out = Vec::new();
    for sp in story.spans.iter() {
        let SpanBody::Reading(r) = &sp.body else { continue };
        let (mut cur, layout) = (sp.range.start as usize, r.layout.unwrap_or(ReadingLayout::Apart));
        for pair in r.pairs.iter() {
            let nxt = cur + pair.base_len as usize;
            out.push(StoryPair { start: cur, end: nxt, text: pair.text.clone(), layout, side: r.side });
            cur = nxt;
        }
    }
    out
}

fn grapheme_bounds(map: &EditMap, text: &str) -> Vec<usize> {
    if map.grapheme_boundaries.len() >= 2 && *map.grapheme_boundaries.last().unwrap() as usize == text.len() {
        map.grapheme_boundaries.iter().map(|&b| b as usize).collect()
    } else {
        std::iter::once(0).chain(base_grapheme_lens(text).into_iter().scan(0, |a, l| { *a += l; Some(*a) })).collect()
    }
}

fn snap_to_graphemes(bounds: &[usize], start: usize, end: usize) -> (usize, usize) {
    let lo = bounds.iter().copied().rfind(|&b| b <= start).unwrap_or(0);
    let hi = bounds.iter().copied().find(|&b| b >= end).unwrap_or(*bounds.last().unwrap_or(&end));
    (lo, hi)
}

fn pair_overlapping(pairs: &[StoryPair], start: usize, end: usize) -> Option<&StoryPair> {
    pairs.iter().find(|p| p.start < end && p.end > start)
}

fn pair_at_caret(pairs: &[StoryPair], text_len: usize, pos: CaretPos) -> Option<&StoryPair> {
    let off = pos.offset as usize;
    if off == text_len { return pairs.iter().find(|p| p.end == off); }
    if off == 0 { return pairs.iter().find(|p| p.start == 0); }
    pairs.iter().find(|p| p.start < off && off < p.end).or_else(|| match pos.affinity {
        CaretAffinity::Upstream => pairs.iter().find(|p| p.end == off),
        CaretAffinity::Downstream => pairs.iter().find(|p| p.start == off),
    })
}

fn unmarked_han_run_at(text: &str, bounds: &[usize], pairs: &[StoryPair], idx: usize, limit: (usize, usize)) -> Option<(usize, usize)> {
    let ok = |i: usize| {
        let (s, e) = (bounds[i], bounds[i + 1]);
        s >= limit.0 && e <= limit.1 && pair_overlapping(pairs, s, e).is_none() && text[s..e].chars().next().is_some_and(is_han)
    };
    if !ok(idx) { return None; }
    let (mut lo, mut hi) = (idx, idx + 1);
    while lo > 0 && ok(lo - 1) { lo -= 1; }
    while hi + 1 < bounds.len() && ok(hi) { hi += 1; }
    Some((bounds[lo], bounds[hi]))
}

fn unmarked_word_at(text: &str, map: &EditMap, bounds: &[usize], pairs: &[StoryPair], idx: usize, limit: (usize, usize)) -> Option<(usize, usize)> {
    if let Some(run) = unmarked_han_run_at(text, bounds, pairs, idx, limit) { return Some(run); }
    let (gs, ge) = (bounds[idx], bounds[idx + 1]);
    let wr = map.word_range_at(gs as u64);
    let mut lo = (wr.start as usize).max(limit.0).min(gs);
    let mut hi = ((wr.start + wr.len) as usize).min(limit.1).max(ge);
    for p in pairs {
        if p.end <= gs { lo = lo.max(p.end); }
        if p.start >= ge { hi = hi.min(p.start); }
    }
    if let Some(b) = text[lo..gs].rfind(is_hard_break) { lo += b + text[lo + b..].chars().next().map_or(1, char::len_utf8); }
    if let Some(b) = text[ge..hi].find(is_hard_break) { hi = ge + b; }
    let trimmed = text[lo..hi].trim_matches(is_ignorable_punct);
    if trimmed.is_empty() { return None; }
    let off = trimmed.as_ptr() as usize - text.as_ptr() as usize;
    let (s, e) = snap_to_graphemes(bounds, off, off + trimmed.len());
    (s < e && pair_overlapping(pairs, s, e).is_none()).then_some((s, e))
}

fn resolve_caret_target(story: &Story, map: &EditMap, pos: CaretPos) -> Option<(usize, usize)> {
    let (text, pairs) = (story.text.as_ref(), story_pairs(story));
    if let Some(p) = pair_at_caret(&pairs, text.len(), pos) { return Some((p.start, p.end)); }
    let bounds = grapheme_bounds(map, text);
    if bounds.len() < 2 { return None; }
    let start_idx = bounds.partition_point(|&b| b < (pos.offset as usize).min(text.len())).min(bounds.len() - 1);
    let mut skipped_punct = false;
    for i in start_idx..bounds.len() - 1 {
        let (gs, ge) = (bounds[i], bounds[i + 1]);
        let ch = text[gs..ge].chars().next()?;
        if is_hard_break(ch) { break; }
        if let Some(p) = pair_overlapping(&pairs, gs, ge) { return Some((p.start, p.end)); }
        if !is_ignorable_punct(ch) { return unmarked_word_at(text, map, &bounds, &pairs, i, (0, text.len())); }
        skipped_punct = true;
    }
    if !skipped_punct && start_idx > 0 {
        let (ps, pe) = (bounds[start_idx - 1], bounds[start_idx]);
        let ch = text[ps..pe].chars().next()?;
        if !is_hard_break(ch) && !is_ignorable_punct(ch) {
            return pair_overlapping(&pairs, ps, pe).map(|p| (p.start, p.end))
                .or_else(|| unmarked_word_at(text, map, &bounds, &pairs, start_idx - 1, (0, text.len())));
        }
    }
    None
}

fn step_han_or_pair(text: &str, bounds: &[usize], pairs: &[StoryPair], pos: usize, forward: bool) -> Option<(usize, usize)> {
    if forward {
        let next_pair = pairs.iter().find(|p| p.start >= pos).map(|p| (p.start, p.end));
        let stop = next_pair.map_or(text.len(), |(s, _)| s);
        for i in bounds.partition_point(|&b| b < pos)..bounds.len().saturating_sub(1) {
            if bounds[i] >= stop { break; }
            if let Some(run) = unmarked_han_run_at(text, bounds, pairs, i, (pos, stop)) { return Some(run); }
        }
        next_pair
    } else {
        let prev_pair = pairs.iter().rfind(|p| p.end <= pos).map(|p| (p.start, p.end));
        let floor = prev_pair.map_or(0, |(_, e)| e);
        for i in (0..bounds.partition_point(|&b| b <= pos).saturating_sub(1)).rev() {
            if bounds[i + 1] <= floor { break; }
            if let Some(run) = unmarked_han_run_at(text, bounds, pairs, i, (floor, pos)) { return Some(run); }
        }
        prev_pair
    }
}

fn step_target(story: &Story, map: &EditMap, draft: &ReadingDraft, forward: bool) -> Option<(usize, usize)> {
    if forward && let Some(&next) = draft.selection_targets.iter().find(|&&(s, _)| s >= draft.target.1) {
        return Some(next);
    }
    let (pairs, bounds) = (story_pairs(story), grapheme_bounds(map, &story.text));
    let mut best = step_han_or_pair(&story.text, &bounds, &pairs, if forward { draft.target.1 } else { draft.target.0 }, forward);
    if !forward {
        for &(s, e) in draft.selection_targets.iter().chain(&draft.visited_targets) {
            if e <= draft.target.0 && best.is_none_or(|(bs, _)| s > bs) { best = Some((s, e)); }
        }
    }
    best
}

struct OpenResolution {
    target: (usize, usize),
    scope_selection: Option<(usize, usize)>,
    bulk_scope: Option<(usize, usize, usize)>,
    selection_targets: Vec<(usize, usize)>,
}

fn resolve_open(story: &Story, map: &EditMap, sel: SelectionRange, from_object: bool) -> Option<OpenResolution> {
    let (text, pairs, bounds) = (story.text.as_ref(), story_pairs(story), grapheme_bounds(map, &story.text));
    let single = |target| Some(OpenResolution { target, scope_selection: None, bulk_scope: None, selection_targets: vec![target] });
    if from_object {
        let first = pairs.first().map(|p| (p.start, p.end))
            .or_else(|| step_han_or_pair(text, &bounds, &pairs, 0, true))
            .or_else(|| (0..bounds.len().saturating_sub(1)).find_map(|i| {
                let ch = text[bounds[i]..bounds[i + 1]].chars().next()?;
                (!is_hard_break(ch) && !is_ignorable_punct(ch)).then(|| unmarked_word_at(text, map, &bounds, &pairs, i, (0, text.len()))).flatten()
            }))?;
        return single(first);
    }
    if sel.is_empty() { return single(resolve_caret_target(story, map, sel.focus_pos())?); }
    let (raw_s, raw_e) = sel.ordered();
    let (mut eff_s, mut eff_e, mut ov_count, mut last_pair) = (raw_s as usize, raw_e as usize, 0usize, None);
    for p in &pairs {
        if p.start < eff_e && p.end > eff_s {
            eff_s = eff_s.min(p.start);
            eff_e = eff_e.max(p.end);
            ov_count += 1;
            last_pair = Some((p.start, p.end));
        }
    }
    if ov_count == 1 && last_pair == Some((eff_s, eff_e)) { return single((eff_s, eff_e)); }
    if ov_count == 0 && !has_hard_break(&text[eff_s..eff_e]) {
        let trimmed = text[eff_s..eff_e].trim();
        if trimmed.is_empty() { return None; }
        let off = trimmed.as_ptr() as usize - text.as_ptr() as usize;
        let target = snap_to_graphemes(&bounds, off, off + trimmed.len());
        return (target.0 < target.1).then(|| OpenResolution { target, scope_selection: None, bulk_scope: None, selection_targets: vec![target] });
    }
    let (mut targets, mut pos) = (Vec::new(), eff_s);
    while pos < eff_e {
        if let Some(p) = pairs.iter().find(|p| p.start <= pos && pos < p.end) {
            if targets.last().copied() != Some((p.start, p.end)) { targets.push((p.start, p.end)); }
            pos = p.end;
            continue;
        }
        let gi = bounds.partition_point(|&b| b < pos).min(bounds.len().saturating_sub(2));
        let (gs, ge) = (bounds[gi], bounds[gi + 1]);
        let Some(ch) = text[gs..ge].chars().next() else { break };
        if !is_hard_break(ch) && !is_ignorable_punct(ch)
            && let Some((ws, we)) = unmarked_word_at(text, map, &bounds, &pairs, gi, (eff_s, eff_e))
        {
            if targets.last().copied() != Some((ws, we)) { targets.push((ws, we)); }
            pos = we.max(ge);
        } else {
            pos = ge;
        }
    }
    let first = *targets.first()?;
    Some(OpenResolution {
        target: first,
        scope_selection: (targets.len() > 1 || eff_s < first.0 || eff_e > first.1).then_some((eff_s, eff_e)),
        bulk_scope: (ov_count >= 2).then_some((eff_s, eff_e, ov_count)),
        selection_targets: targets,
    })
}

pub(super) fn reading_target_range_at(story: &Story, sel: SelectionRange) -> Option<(usize, usize)> {
    if sel.is_empty() {
        let pairs = story_pairs(story);
        return pair_at_caret(&pairs, story.text.len(), sel.focus_pos()).map(|p| (p.start, p.end));
    }
    let (s, e) = sel.ordered();
    Some((s as usize, e as usize))
}

fn reading_error_message(l: &Localizer, err: ReadingError) -> Arc<str> {
    match err {
        ReadingError::Parse(ReadingParseError::LineBreak) => l.text(MessageId::TEXT_READING_ERROR_LINE_BREAK),
        ReadingError::Parse(ReadingParseError::SpaceBetweenReadings) => l.text(MessageId::TEXT_READING_ERROR_SPACE),
        ReadingError::Parse(ReadingParseError::BadTone { .. }) => l.text(MessageId::TEXT_READING_ERROR_TONE),
        ReadingError::Parse(ReadingParseError::CountMismatch { readings, chars, .. }) => {
            let mut args = FluentArgs::new();
            args.set("readings", readings as i64);
            args.set("chars", chars as i64);
            Arc::from(l.format(MessageId::TEXT_READING_ERROR_COUNT, &args))
        }
        ReadingError::TooLong => l.text(MessageId::TEXT_READING_ERROR_TOO_LONG),
        ReadingError::LayoutFailed => l.text(MessageId::TEXT_READING_ERROR_LAYOUT),
    }
}

fn target_doc_bounds(visit: &Visit, plane: &TextPlane, (start, end): (usize, usize)) -> [f64; 4] {
    let mut acc: Option<[f64; 4]> = None;
    if let Some(map) = visit.map() {
        for corner in map.selection_shapes(start as u64, end as u64).into_iter().flat_map(|q| q.corners()) {
            if let Some([x, y]) = plane.map(corner) {
                acc = Some(acc.map_or([x, y, x, y], |[x0, y0, x1, y1]| [x0.min(x), y0.min(y), x1.max(x), y1.max(y)]));
            }
        }
    }
    acc.unwrap_or_else(|| {
        let b = visit.bounds();
        plane.map([b[0], b[1]]).zip(plane.map([b[2], b[3]])).map_or([0.; 4], |([x0, y0], [x1, y1])| [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)])
    })
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(in crate::session) fn reading_open(&self) -> bool { self.typing.reading.is_some() }

    pub(in crate::session) fn reconcile_reading(&mut self) -> bool {
        let Some(draft) = self.typing.reading.as_ref() else { return false };
        let doc = self.engine.document();
        let valid = self.typing.visit.as_ref().is_some_and(|v| doc.owner == draft.doc_owner
            && v.place.is_none_or(|p| !doc.is_locked(p.layer) && self.editable_text(p.layer, p.item).is_some_and(|(s, ..)| *s == *v.words.story)));
        if valid { return false; }
        self.cancel_reading();
        true
    }

    pub(super) fn open_reading(&mut self) -> Result<(), String> {
        if self.reading_open() || self.typing.trial.is_some() || self.typing.fonts_for.is_some() { return Ok(()); }
        let select_first = self.localization().text(MessageId::TEXT_READING_SELECT_FIRST).to_string();
        let from_object = !self.typing.open();
        if from_object {
            let selection = self.selected_vector_items().cloned().ok_or_else(|| select_first.clone())?;
            if self.engine.document().is_locked(selection.layer) {
                return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
            }
            let texts: Vec<ItemId> = selection.items.iter().copied().filter(|&id| self.is_text(selection.layer, id)).collect();
            if texts.len() > 1 { return Err(self.localization().text(MessageId::TEXT_READING_ONE_BOX).to_string()); }
            let target_item = if texts.len() == 1 && selection.items.len() == 1 {
                texts[0]
            } else if texts.is_empty() && selection.items.len() == 1
                && let Some((_, tid, _)) = self.selected_balloon_text().filter(|(l, ..)| *l == selection.layer)
            {
                tid
            } else {
                return Err(select_first);
            };
            if self.editable_text(selection.layer, target_item).is_none() {
                return Err(self.localization().text(MessageId::TEXT_SHOWN_ONLY).to_string());
            }
            self.edit_text(selection.layer, target_item, None)?;
        } else {
            if self.typing.visit.as_ref().and_then(|v| v.place.map(|p| p.layer).or_else(|| v.balloon.map(|b| b.layer))).is_some_and(|l| self.engine.document().is_locked(l)) {
                return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
            }
            if self.typing.visit.as_ref().is_some_and(|v| v.words.marked.is_some()) { return Ok(()); }
        }
        self.settle_text()?;
        let visit = self.typing.visit.as_ref().ok_or_else(|| select_first.clone())?;
        let res = resolve_open(&visit.words.story, &visit_map(visit), visit.words.selection, from_object).ok_or(select_first)?;
        self.enter_reading_target(visit.words.selection, res, Vec::new(), 1)
    }

    fn enter_reading_target(&mut self, opening_selection: SelectionRange, res: OpenResolution, mut visited_targets: Vec<(usize, usize)>, field_revision: u64) -> Result<(), String> {
        let visit = self.typing.visit.as_ref().ok_or("No text is open")?;
        let bounds = grapheme_bounds(&visit_map(visit), &visit.words.story.text);
        let grapheme_lens = bounds.windows(2).filter(|w| w[0] >= res.target.0 && w[1] <= res.target.1).map(|w| w[1] - w[0]).collect();
        let existing = story_pairs(&visit.words.story).into_iter().find(|p| (p.start, p.end) == res.target);
        let value = existing.as_ref().map_or_else(String::new, |p| p.text.to_string());
        let plane = self.typing_plane().unwrap_or_else(|| TextPlane::new(Vec::new(), [0.; 4], Affine64::default()));
        let anchor_doc_bounds = target_doc_bounds(visit, &plane, res.target);
        if !visited_targets.contains(&res.target) { visited_targets.push(res.target); }
        let draft = ReadingDraft {
            doc_owner: self.engine.document().owner,
            opening_selection,
            target: res.target,
            grapheme_lens,
            base_text: Arc::from(&visit.words.story.text[res.target.0..res.target.1]),
            anchor_doc_bounds,
            existing,
            scope_selection: res.scope_selection,
            bulk_scope: res.bulk_scope,
            selection_targets: res.selection_targets,
            visited_targets,
            value,
            edited: false,
            field_undo: Vec::new(),
            field_redo: Vec::new(),
            field_revision,
            draft_rev: 0,
            asked_rev: 0,
            preview_story: None,
            preview_laid: None,
            error: None,
            show_error: false,
        };
        if let Some(visit) = &mut self.typing.visit {
            visit.words.select(res.target.0 as u64, CaretPos::upstream(res.target.1 as u64));
            visit.ime_reset += 1;
            visit.follow = TextFollow::Words;
        }
        self.typing.reading = Some(draft);
        if self.close_phone_sheets_except(None) != 0 {
            self.refresh_chrome();
            self.refresh_commands();
        }
        let _ = self.show_caret();
        self.layer_interaction.changed = true;
        Ok(())
    }

    pub(super) fn set_reading_input(&mut self, text: String) -> Result<(), String> {
        let Some(draft) = self.typing.reading.as_mut() else { return Ok(()) };
        if draft.value == text { return Ok(()); }
        let prev = std::mem::replace(&mut draft.value, text);
        draft.field_undo.push(prev);
        draft.field_redo.clear();
        draft.edited = true;
        draft.bulk_scope = None;
        self.recompute_reading_preview();
        Ok(())
    }

    pub(super) fn reading_field_history(&mut self, redo: bool) {
        let Some(draft) = self.typing.reading.as_mut() else { return };
        let Some(next) = (if redo { draft.field_redo.pop() } else { draft.field_undo.pop() }) else { return };
        let cur = std::mem::replace(&mut draft.value, next);
        if redo { draft.field_undo.push(cur); } else { draft.field_redo.push(cur); }
        draft.field_revision += 1;
        draft.edited = true;
        draft.bulk_scope = None;
        self.recompute_reading_preview();
    }

    fn evaluate_draft(story: &Story, draft: &ReadingDraft) -> Result<Option<Story>, ReadingError> {
        if !draft.edited { return Ok(None); }
        let (start, end) = draft.target;
        match parse_reading_input(&draft.value, &draft.grapheme_lens) {
            Err(err) => Err(ReadingError::Parse(err)),
            Ok(ParsedReading::Empty) => {
                if draft.existing.is_none() { return Ok(None); }
                let next = story.remove_readings_in_range(start, end).map_err(|_| ReadingError::TooLong)?;
                Ok((next != *story).then_some(next))
            }
            Ok(ParsedReading::Pairs { pairs, layout }) => match story.set_reading_range(start, end, &pairs, layout) {
                Ok(next) => Ok((next != *story).then_some(next)),
                Err(err) if is_story_length_limit_error(err) => Err(ReadingError::TooLong),
                Err(_) => Err(ReadingError::LayoutFailed),
            },
        }
    }

    fn recompute_reading_preview(&mut self) {
        let (Some(visit), Some(draft)) = (&self.typing.visit, self.typing.reading.as_mut()) else { return };
        draft.draft_rev += 1;
        draft.preview_laid = None;
        match Self::evaluate_draft(&visit.words.story, draft) {
            Ok(next) => {
                draft.error = None;
                draft.show_error = false;
                draft.preview_story = next.map(|s| (draft.draft_rev, Arc::new(s)));
            }
            Err(err) => {
                draft.error = Some(err);
                draft.show_error = matches!(err, ReadingError::Parse(ReadingParseError::LineBreak) | ReadingError::TooLong);
                draft.preview_story = None;
            }
        }
        self.layer_interaction.changed = true;
    }

    pub(super) fn take_reading_preview_job(&mut self) -> Option<ReadingPreviewJob> {
        let area_sources = self.typing.visit.as_ref().and_then(|v| self.area_sources_for_visit(v));
        let (visit, draft) = (self.typing.visit.as_ref()?, self.typing.reading.as_mut()?);
        let (draft_rev, story) = draft.preview_story.as_ref()?;
        if draft.asked_rev == *draft_rev { return None; }
        draft.asked_rev = *draft_rev;
        let mut typed = visit.typed_text(area_sources);
        typed.words.story = story.clone();
        Some(ReadingPreviewJob {
            key: PreviewKey { token: visit.token.clone(), place: visit.place, base_rev: visit.revision, draft_rev: *draft_rev },
            typed,
        })
    }

    pub(super) fn finish_reading_preview(&mut self, reply: ReadingPreviewReply) -> bool {
        let (Some(visit), Some(draft)) = (&self.typing.visit, self.typing.reading.as_mut()) else { return false };
        if !Arc::ptr_eq(&visit.token, &reply.key.token) || visit.place != reply.key.place
            || visit.revision != reply.key.base_rev || draft.draft_rev != reply.key.draft_rev
        {
            return false;
        }
        match reply.laid {
            Some(laid) if laid.result.is_some() => draft.preview_laid = Some((reply.key.draft_rev, Arc::from(laid))),
            Some(_) => { draft.preview_laid = None; draft.error = Some(ReadingError::LayoutFailed); draft.show_error = true; }
            None => return false,
        }
        self.layer_interaction.changed = true;
        true
    }

    fn apply_reading_story(&mut self, next_story: Option<Story>, select: (usize, usize), ready_preview: Option<Arc<Laid>>) -> Result<(), String> {
        let Some(visit) = &mut self.typing.visit else { return Ok(()) };
        if let Some(story) = next_story && story != *visit.words.story {
            let before = visit.words.clone();
            visit.words.story = Arc::new(story);
            visit.words.select(select.0 as u64, CaretPos::upstream(select.1 as u64));
            visit.note(&before, EditKind::Whole, false);
            visit.keep_steps = true;
            if let Some(laid) = ready_preview {
                let mut adopted = (*laid).clone();
                adopted.words = visit.words.clone();
                adopted.revision = visit.revision;
                adopted.step = visit.step;
                return self.show_text(adopted);
            }
            return self.settle_text();
        }
        visit.words.select(select.0 as u64, CaretPos::upstream(select.1 as u64));
        Ok(())
    }

    fn commit_current_reading(&mut self) -> Result<bool, String> {
        let (Some(visit), Some(draft)) = (&self.typing.visit, self.typing.reading.as_mut()) else { return Ok(true) };
        let next = match Self::evaluate_draft(&visit.words.story, draft) {
            Ok(next) => next,
            Err(err) => { draft.error = Some(err); draft.show_error = true; self.layer_interaction.changed = true; return Ok(false); }
        };
        let target = draft.target;
        let ready = draft.preview_laid.take().filter(|(r, l)| *r == draft.draft_rev && l.result.is_some() && !l.waits()).map(|(_, l)| l);
        draft.preview_story = None;
        self.apply_reading_story(next, target, ready)?;
        Ok(true)
    }

    fn clear_reading(&mut self) {
        self.typing.reading = None;
        if let Some(visit) = &mut self.typing.visit {
            visit.ime_reset += 1;
        }
        self.layer_interaction.changed = true;
    }

    pub(super) fn accept_reading(&mut self) -> Result<(), String> {
        if !self.commit_current_reading()? { return Ok(()); }
        self.clear_reading();
        Ok(())
    }

    pub(super) fn commit_or_drop_reading(&mut self) -> Result<(), String> {
        if !self.reading_open() { return Ok(()); }
        if !self.commit_current_reading()? {
            self.cancel_reading();
            return Ok(());
        }
        self.clear_reading();
        Ok(())
    }

    pub(super) fn cancel_reading(&mut self) {
        let Some(draft) = self.typing.reading.take() else { return };
        if let Some(visit) = &mut self.typing.visit {
            visit.words.selection = draft.opening_selection;
            visit.ime_reset += 1;
        }
        self.layer_interaction.changed = true;
    }

    pub(super) fn step_reading(&mut self, forward: bool) -> Result<(), String> {
        if !self.commit_current_reading()? { return Ok(()); }
        let (Some(visit), Some(draft)) = (&self.typing.visit, self.typing.reading.as_ref()) else { return Ok(()) };
        let Some(target) = step_target(&visit.words.story, &visit_map(visit), draft, forward) else {
            if forward { self.clear_reading(); }
            return Ok(());
        };
        let res = OpenResolution { target, scope_selection: None, bulk_scope: None, selection_targets: draft.selection_targets.clone() };
        let (visited, f_rev) = (draft.visited_targets.clone(), draft.field_revision + 1);
        let opening = SelectionRange { anchor: target.0 as u64, focus: target.1 as u64, focus_affinity: CaretAffinity::Upstream };
        self.enter_reading_target(opening, res, visited, f_rev)
    }

    pub(super) fn remove_reading(&mut self) -> Result<(), String> {
        let (Some(visit), Some(draft)) = (&self.typing.visit, self.typing.reading.as_ref()) else { return Ok(()) };
        let range = if let Some((s, e, _)) = draft.bulk_scope { (s, e) }
            else if draft.existing.is_some() { draft.target }
            else { self.clear_reading(); return Ok(()); };
        let next = visit.words.story.remove_readings_in_range(range.0, range.1)?;
        self.clear_reading();
        self.apply_reading_story(Some(next), range, None)?;
        Ok(())
    }

    pub(super) fn tap_during_reading(&mut self, point: [f64; 2], reach: f64) -> Result<(), String> {
        let same_hit = self.typing.visit.as_ref().and_then(|v| {
            let hit = v.shown.as_ref()?.laid.hit_test(self.typed_spot(point)?);
            hit.inside.then_some(hit.pos)
        });
        let other_hit = same_hit.is_none().then(|| {
            let cur = self.typing.visit.as_ref().and_then(|v| v.place);
            self.text_under(point, reach)
                .or_else(|| {
                    let (l, pid, bkey) = self.balloon_body_under(point)?;
                    let obj = self.engine.document().scene().vector_layer(l)?;
                    let tid = super::text_balloon::linked_text_for_body(obj, pid, bkey)?;
                    Some((l, tid))
                })
                .filter(|&(l, i)| cur != Some(Place { layer: l, item: i })
                    && !self.engine.document().is_locked(l) && self.editable_text(l, i).is_some())
        }).flatten();

        if let Some(pos) = same_hit {
            if !self.commit_current_reading()? { return Ok(()); }
            let Some(visit) = self.typing.visit.as_ref() else { return Ok(()) };
            let Some(target) = resolve_caret_target(&visit.words.story, &visit_map(visit), pos) else {
                self.clear_reading();
                return Ok(());
            };
            let f_rev = self.typing.reading.as_ref().map_or(1, |d| d.field_revision + 1);
            let opening = SelectionRange { anchor: target.0 as u64, focus: target.1 as u64, focus_affinity: CaretAffinity::Upstream };
            return self.enter_reading_target(opening, OpenResolution { target, scope_selection: None, bulk_scope: None, selection_targets: vec![target] }, Vec::new(), f_rev);
        }
        if let Some((layer, item)) = other_hit {
            if !self.commit_current_reading()? { return Ok(()); }
            self.typing.reading = None;
            self.close_text()?;
            self.edit_text(layer, item, Some(point))?;
            self.settle_text()?;
            let _ = self.open_reading();
            return Ok(());
        }
        if self.typing.reading.as_ref().is_some_and(ReadingDraft::pending_delete) { self.cancel_reading(); return Ok(()); }
        self.accept_reading()
    }

    pub(super) fn reading_field_view(&self) -> Option<ReadingFieldView> {
        let (visit, draft) = (self.typing.visit.as_ref()?, self.typing.reading.as_ref()?);
        let map = visit_map(visit);
        let to_view = self.document_to_logical();
        let [x0, y0, x1, y1] = draft.anchor_doc_bounds;
        let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(|[x, y]| to_view(Point { x: x as f32, y: y as f32 }));
        let fold = |a: usize, f: fn(f32, f32) -> f32| corners.iter().map(|c| c[a]).reduce(f).unwrap_or_default();
        let (ax, ay) = (fold(0, f32::min), fold(1, f32::min));
        let anchor_rect = [ax, ay, (fold(0, f32::max) - ax).max(1.), (fold(1, f32::max) - ay).max(1.)];
        let example = (draft.grapheme_lens.len() >= 2).then(|| {
            let lang = visit.words.story.base_char_style_at(draft.target.0).language.as_deref()
                .unwrap_or_else(|| self.localization().language().tag());
            reading_example_for(draft.existing.as_ref(), &draft.base_text, lang)
        }).flatten();
        let (base_highlight, input_highlight) = match draft.show_error.then_some(draft.error).flatten() {
            Some(ReadingError::Parse(ReadingParseError::CountMismatch { highlight: ReadingMismatchHighlight::BaseRange(s, e), .. })) => (Some((s as u32, e as u32)), None),
            Some(ReadingError::Parse(ReadingParseError::CountMismatch { highlight: ReadingMismatchHighlight::InputRange(s, e), .. })) => (None, Some((s as u32, e as u32))),
            Some(ReadingError::Parse(ReadingParseError::BadTone { input_range: (s, e) })) => (None, Some((s as u32, e as u32))),
            _ => (None, None),
        };
        Some(ReadingFieldView {
            base: draft.base_text.clone(),
            value: Arc::from(draft.value.as_str()),
            base_highlight,
            input_highlight,
            error: draft.show_error.then(|| draft.error.map(|e| reading_error_message(self.localization(), e))).flatten(),
            invalid: draft.show_error && draft.error.is_some(),
            example,
            can_prev: step_target(&visit.words.story, &map, draft, false).is_some(),
            can_next: step_target(&visit.words.story, &map, draft, true).is_some(),
            remove_count: draft.bulk_scope.map_or(usize::from(draft.existing.is_some()), |(_, _, n)| n),
            anchor_rect,
            vertical: visit.words.story.writing.is_some_and(|w| w != WritingMode::HorizontalTb),
            reading_on_right: draft.existing.as_ref().is_none_or(|p| p.layout == ReadingLayout::Zhuyin || p.side != Some(ReadingSide::Under)),
            field_revision: draft.field_revision,
        })
    }
}
