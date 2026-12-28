use layer_core::authored::{text::{CaretAffinity, CharStyle, FontDescriptor, ParagraphStyle, Story, WritingMode}, text_edits::{normalize_story_input, StoryClip}};
use layer_text::{CaretPos, EditMap, MoveDirection, MoveResult, MoveUnit, SelectionRange};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextWrite {
    pub delete_before: u32,
    pub delete_after: u32,
    pub commit: Option<String>,
    pub preedit: Option<String>,
    pub preedit_cursor: Option<[u32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<[u32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ime_reset: Option<u64>,
}

impl TextWrite {
    pub const LINE_BREAK: &str = "\u{2028}";
    pub fn text(text: impl Into<String>) -> Self { Self { commit: Some(text.into()), ..Self::default() } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextMove { Left, Right, Up, Down, Start, End }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextSpan { Letter, Word, Line, All }

#[derive(Clone, Debug, PartialEq)]
pub(super) struct TypingStyle { pub chars: CharStyle, pub fonts: Vec<FontDescriptor> }

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Words {
    pub story: Arc<Story>,
    pub selection: SelectionRange,
    pub marked: Option<(u64, u64)>,
    pub style: Option<Arc<TypingStyle>>,
    pub goal: Option<f64>,
}

fn floor(text: &str, offset: usize) -> usize {
    (0..=offset.min(text.len())).rev().find(|&at| text.is_char_boundary(at)).unwrap_or(0)
}

impl Words {
    pub fn new(story: Arc<Story>, caret: u64) -> Self {
        Self { story, selection: SelectionRange::caret(CaretPos::downstream(caret)), marked: None, style: None, goal: None }
    }
    pub fn text(&self) -> &Arc<str> { &self.story.text }
    pub fn blank(&self) -> bool { self.story.text.trim().is_empty() }

    pub fn select(&mut self, anchor: u64, focus: CaretPos) {
        let selection = SelectionRange { anchor, focus: focus.offset, focus_affinity: focus.affinity };
        if (selection.anchor, selection.focus) != (self.selection.anchor, self.selection.focus) { self.style = None; }
        self.selection = selection;
        self.goal = None;
    }
    pub fn select_all(&mut self) { self.select(0, CaretPos::upstream(self.story.text.len() as u64)); }

    fn put_caret(&mut self, offset: usize) {
        self.selection = SelectionRange::caret(CaretPos::upstream(offset as u64));
        self.goal = None;
    }

    fn replace(&mut self, start: usize, end: usize, text: &str, app_lang: &str) -> Result<usize, String> {
        if start == end && text.is_empty() { return Ok(start); }
        let before_story = self.story.clone();
        let caret_lang = self.style.as_ref().map(|s| s.chars.language.clone()).unwrap_or_else(|| {
            if start < end {
                layer_text::analyze::run_language_at(&before_story, start).map(Arc::from)
            } else {
                self.style().language.clone()
            }
        });
        let style = self.style.as_deref();
        let story = self.story.replace_range(start, end, text, style.map(|s| &s.chars), style.map_or(&[], |s| &s.fonts))?;
        let written = story.text.len() - (self.story.text.len() - (end - start));
        let story = layer_text::analyze::apply_typed_languages(
            &before_story,
            start,
            end,
            story,
            written,
            caret_lang.as_deref(),
            app_lang,
        )?;
        self.story = Arc::new(story);
        Ok(start + written)
    }

    fn swap(&mut self, start: usize, end: usize, text: &str, app_lang: &str) -> Result<usize, String> {
        let old = &self.story.text[start..end];
        let same = |(a, b): &(char, char)| a == b;
        let width = |ends: (char, char)| ends.0.len_utf8();
        let front: usize = old.chars().zip(text.chars()).take_while(same).map(width).sum();
        let back: usize = old[front..].chars().rev().zip(text[front..].chars().rev()).take_while(same).map(width).sum();
        Ok(self.replace(start + front, end - back, &text[front..text.len() - back], app_lang)? + back)
    }

    pub(super) fn finish_marked(&mut self) -> bool {
        let Some((_, end)) = self.marked.take() else { return false };
        self.put_caret(end as usize);
        true
    }

    pub(super) fn adds_only_marked_to(&self, before: &str) -> bool {
        self.marked.is_some_and(|(start, end)| before.starts_with(&self.text()[..start as usize]) && before.ends_with(&self.text()[end as usize..]))
    }

    pub(super) fn drop_marked(&mut self) -> Result<(), String> {
        let Some((start, end)) = self.marked.take() else { return Ok(()) };
        let caret = self.replace(start as usize, end as usize, "", "")?;
        self.put_caret(caret);
        Ok(())
    }

    pub fn write(&mut self, write: &TextWrite, app_lang: &str) -> Result<(), String> {
        let mut next = self.clone();
        if let Some([anchor, focus]) = write.selection {
            next.marked = None;
            let anchor = floor(&next.story.text, anchor as usize) as u64;
            let focus = floor(&next.story.text, focus as usize) as u64;
            next.select(anchor, CaretPos::upstream(focus));
            *self = next;
            return Ok(());
        }
        let marked = next.marked.take();
        let (start, end) = marked.unwrap_or_else(|| next.selection.ordered());
        let (start, end) = (start as usize, end as usize);
        let before = floor(&next.story.text, start.saturating_sub(write.delete_before as usize));
        let after = floor(&next.story.text, end.saturating_add(write.delete_after as usize)).max(end);
        let [commit, preedit] = [&write.commit, &write.preedit].map(|text| normalize_story_input(text.as_deref().unwrap_or("")));
        if marked.is_none() && write.commit.is_none() && preedit.is_empty() {
            next.replace(end, after, "", app_lang)?;
            next.replace(before, start, "", app_lang)?;
            if before < start || end < after {
                next.selection = SelectionRange { anchor: before as u64, focus: (before + end - start) as u64, focus_affinity: CaretAffinity::Upstream };
            }
            *self = next;
            return Ok(());
        }
        let end = next.swap(before, after, &[&*commit, &*preedit].concat(), app_lang)?;
        next.put_caret(end);
        if !preedit.is_empty() {
            let start = end - preedit.len();
            next.marked = Some((start as u64, end as u64));
            let [from, to] = write.preedit_cursor.map_or([end; 2], |cursor| cursor.map(|at| floor(&next.story.text[..end], start + at as usize)));
            next.put_caret(to);
            next.selection.anchor = from as u64;
        }
        *self = next;
        Ok(())
    }

    pub fn erase(&mut self, map: &EditMap, forward: bool, span: TextSpan) -> Result<(), String> {
        let mut next = self.clone();
        next.drop_marked()?;
        let (mut start, mut end) = next.selection.ordered();
        if start == end {
            let at = next.selection.focus_pos();
            (start, end) = match (span, forward) {
                (TextSpan::Letter | TextSpan::Word, _) => { let range = map.erase_range(start, !forward, span == TextSpan::Word); (range.start, range.start + range.len) }
                (TextSpan::Line, false) => (map.line_start(at).offset.min(start), end),
                (TextSpan::Line, true) => (start, map.line_end(at).offset.max(end)),
                (TextSpan::All, false) => (0, end),
                (TextSpan::All, true) => (start, next.story.text.len() as u64),
            };
        }
        let caret = next.replace(start as usize, end as usize, "", "")?;
        next.put_caret(caret);
        *self = next;
        Ok(())
    }

    pub fn step(&mut self, map: &EditMap, to: TextMove, span: TextSpan, extend: bool) {
        let at = self.selection.focus_pos();
        let down = self.story.writing.is_some_and(|writing| writing != WritingMode::HorizontalTb);
        let toward = |direction, rows| {
            let unit = match span {
                TextSpan::Letter => MoveUnit::Row,
                TextSpan::Word => MoveUnit::Word,
                TextSpan::Line if !rows => MoveUnit::LineEdge,
                TextSpan::Line | TextSpan::All => MoveUnit::StoryEdge,
            };
            map.move_caret(at, direction, unit, self.goal)
        };
        let edge = |pos| MoveResult { pos, preferred_cross: None };
        let moved = match to {
            TextMove::Left => toward(MoveDirection::Left, down),
            TextMove::Right => toward(MoveDirection::Right, down),
            TextMove::Up => toward(MoveDirection::Up, !down),
            TextMove::Down => toward(MoveDirection::Down, !down),
            TextMove::Start if span == TextSpan::Line => edge(map.line_start(at)),
            TextMove::End if span == TextSpan::Line => edge(map.line_end(at)),
            TextMove::Start => edge(CaretPos::downstream(0)),
            TextMove::End => edge(CaretPos::upstream(self.story.text.len() as u64)),
        };
        self.select(if extend { self.selection.anchor } else { moved.pos.offset }, moved.pos);
        self.goal = moved.preferred_cross;
    }

    pub fn style(&self) -> &CharStyle {
        if let Some(style) = &self.style { return &style.chars; }
        let (story, (start, end)) = (&*self.story, self.selection.ordered());
        let paragraph = story.text[..start as usize].bytes().filter(|b| *b == b'\n').count();
        let at = if start == end && !story.text[..start as usize].ends_with('\n') { start.saturating_sub(1) } else { start };
        let run = story.runs.iter().scan(0, |past, &(len, style)| { *past += len; Some((*past, style)) }).find(|(past, _)| *past > at);
        let row = story.para_rows[paragraph.min(story.para_rows.len() - 1)].1;
        let on_line = start != end || !matches!(story.text.as_bytes().get(at as usize), None | Some(b'\n'));
        &story.chars[run.filter(|_| on_line).map_or(row, |(_, style)| style) as usize]
    }
    pub fn fonts(&self) -> &[FontDescriptor] { self.style.as_ref().map_or(&*self.story.fonts, |style| &style.fonts) }
    pub fn font(&self) -> Option<&FontDescriptor> {
        let style = self.style();
        self.fonts().get(style.stand_in.as_ref().map_or(style.face, |stand_in| stand_in.face) as usize)
    }
    pub fn paragraph(&self) -> &ParagraphStyle {
        let row = self.story.text[..self.selection.focus as usize].bytes().filter(|b| *b == b'\n').count();
        &self.story.paragraphs[self.story.para_rows[row].0 as usize]
    }
    pub fn restyle(&mut self, update: impl Fn(&mut CharStyle, &mut Vec<FontDescriptor>)) -> Result<(), String> {
        let (start, end) = self.selection.ordered();
        if start == end && !self.story.text.is_empty() {
            let (mut chars, mut fonts) = (self.style().clone(), self.style.as_ref().map_or_else(|| self.story.fonts.to_vec(), |style| style.fonts.clone()));
            update(&mut chars, &mut fonts);
            self.style = Some(Arc::new(TypingStyle { chars, fonts }));
        } else {
            self.story = Arc::new(self.story.restyle_chars(start as usize, end as usize, update)?);
        }
        Ok(())
    }
    pub fn restyle_words(&mut self, update: impl Fn(&mut CharStyle, &mut Vec<FontDescriptor>)) -> Result<(), String> {
        if !self.selection.is_empty() { return self.restyle(update); }
        if let Some(style) = &self.style {
            let mut style = (**style).clone();
            update(&mut style.chars, &mut style.fonts);
            self.style = Some(Arc::new(style));
        }
        self.story = Arc::new(self.story.restyle_chars(0, self.story.text.len(), update)?);
        Ok(())
    }
    pub fn restyle_paragraphs(&mut self, update: impl Fn(&mut ParagraphStyle)) -> Result<(), String> {
        let (start, end) = self.selection.ordered();
        self.story = Arc::new(self.story.restyle_paragraphs(start as usize, end as usize, update)?);
        Ok(())
    }
    pub fn write_along(&mut self, writing: WritingMode) {
        self.story = Arc::new(Story { writing: Some(writing), ..(*self.story).clone() });
    }

    pub fn copy(&self) -> Result<Option<StoryClip>, String> {
        let (start, end) = self.selection.ordered();
        if start == end { return Ok(None); }
        Ok(Some(self.story.copy_range(start as usize, end as usize)?))
    }

    pub fn paste(&mut self, clip: &StoryClip) -> Result<(), String> {
        let mut next = self.clone();
        next.drop_marked()?;
        let (start, end) = next.selection.ordered();
        let tail = next.story.text.len() - end as usize;
        next.story = Arc::new(next.story.paste_range(start as usize, end as usize, clip)?);
        next.put_caret(next.story.text.len() - tail);
        *self = next;
        Ok(())
    }

    pub fn typed(&self) -> (Arc<str>, SelectionRange) {
        let Some((start, end)) = self.marked else { return (self.story.text.clone(), self.selection) };
        let text = &self.story.text;
        ([&text[..start as usize], &text[end as usize..]].concat().into(), SelectionRange::caret(CaretPos::upstream(start)))
    }
}

pub(super) fn text_name(words: &str) -> Option<String> {
    const LONGEST: usize = 32;
    let line = words.lines().map(str::trim).find(|line| !line.is_empty())?;
    let name: String = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let Some((cut, _)) = name.char_indices().nth(LONGEST) else { return Some(name) };
    let whole = name[..cut].rfind(' ').filter(|_| !name[cut..].starts_with(' ')).unwrap_or(cut);
    Some(name[..whole].to_owned())
}
