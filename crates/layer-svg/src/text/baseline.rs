use super::walk::WalkedText;
use crate::limits::SvgImportError;
use crate::style::ComputedStyle;
use layer_core::authored::text::{Frame, Length, Story, canon_f64};
use layer_text::outlines::outline_bounds;
use layer_text::{ComposeInput, Composer, FontSource, Outcome, Work};
use std::sync::{Arc, atomic::AtomicBool};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BaselineEdge {
    #[default]
    Alphabetic,
    Ideographic,
    Middle,
    Central,
    Mathematical,
    Hanging,
    TextBefore,
}

impl BaselineEdge {
    pub fn of(style: &ComputedStyle) -> Self {
        let read = |property: &str| {
            Some(match style.get(property)?.trim().to_ascii_lowercase().as_str() {
                "alphabetic" => Self::Alphabetic,
                "ideographic" | "text-after-edge" => Self::Ideographic,
                "middle" => Self::Middle,
                "central" => Self::Central,
                "mathematical" => Self::Mathematical,
                "hanging" => Self::Hanging,
                "text-before-edge" => Self::TextBefore,
                "after-edge" if property == "alignment-baseline" => Self::Ideographic,
                "before-edge" if property == "alignment-baseline" => Self::TextBefore,
                _ => return None,
            })
        };
        read("alignment-baseline").or_else(|| read("dominant-baseline")).unwrap_or_default()
    }

    fn drop(self, story: &Story, style: usize, letters: &str, fonts: &dyn FontSource, cancelled: &AtomicBool) -> Result<f64, SvgImportError> {
        if self == Self::Alphabetic {
            return Ok(0.0);
        }
        let letter = letters.chars().find(|letter| letter.is_alphanumeric() && self != Self::Middle).unwrap_or('x');
        let Some([ascent, descent, height]) = letter_metrics(story, style, letter, fonts, cancelled)? else {
            return Ok(0.0);
        };
        Ok(match self {
            Self::Alphabetic => 0.0,
            Self::Ideographic => -descent,
            Self::Middle => height / 2.0,
            Self::Central => (ascent - descent) / 2.0,
            Self::Mathematical => ascent / 2.0,
            Self::Hanging => ascent * 0.8,
            Self::TextBefore => ascent,
        })
    }
}

fn letter_metrics(
    story: &Story,
    style: usize,
    letter: char,
    fonts: &dyn FontSource,
    cancelled: &AtomicBool,
) -> Result<Option<[f64; 3]>, SvgImportError> {
    let mut chars = story.chars.clone();
    chars[style].baseline_shift = None;
    let probe = Story {
        text: letter.to_string().into(),
        chars,
        runs: Box::from([(letter.len_utf8() as u64, style as u64)]),
        para_rows: Box::from([(0, style as u64)]),
        spans: Box::default(),
        next_mark: None,
        ..story.clone()
    };
    let input = ComposeInput::new(Arc::new(probe), Arc::new(Frame::point()));
    let result = match Composer::new().compose(&input, fonts, &mut Work::with_cancel(cancelled)) {
        Outcome::Ready(proposal) => proposal.result,
        Outcome::NeedAssets(_) => return Err(SvgImportError::PendingFonts),
        Outcome::Cancelled => return Err(SvgImportError::Cancelled),
        Outcome::NeedChoice(_) | Outcome::Failed(_) => return Ok(None),
    };
    let Some(line) = result.fragments.first() else { return Ok(None) };
    let top = result.playback.instances.iter().filter_map(|instance| {
        let [x0, y0, x1, _] = outline_bounds(result.playback.outlines.get(instance.outline as usize)?)?;
        Some(instance.transform.map([x0, y0])[1].min(instance.transform.map([x1, y0])[1]))
    });
    let height = line.origin[1] - top.fold(line.origin[1], f64::min);
    Ok(Some([line.ascent, line.descent, height]))
}

pub fn settle_baselines(walked: &mut WalkedText, fonts: &dyn FontSource, cancelled: &AtomicBool) -> Result<f64, SvgImportError> {
    let story = &mut walked.story;
    if story.writing.is_some() || walked.baseline_edges.iter().all(|edge| *edge == BaselineEdge::Alphabetic) {
        return Ok(0.0);
    }
    let mut drops = vec![None; story.chars.len()];
    let mut at = 0;
    for &(len, style) in story.runs.iter() {
        let (style, end) = (style as usize, at + len as usize);
        if drops[style].is_none() {
            let edge = walked.baseline_edges.get(style).copied().unwrap_or_default();
            drops[style] = Some(edge.drop(story, style, &story.text[at..end], fonts, cancelled)?);
        }
        at = end;
    }
    let mut used = drops.iter().flatten().copied();
    let first = used.next().unwrap_or(0.0);
    if used.all(|drop| (drop - first).abs() < 0.01) {
        return Ok(first);
    }
    for (style, drop) in story.chars.iter_mut().zip(drops) {
        let shift = style.baseline_shift.map_or(0.0, |own| own.value) - drop.unwrap_or(0.0);
        style.baseline_shift = (shift.abs() > 1e-4).then(|| Length::px(canon_f64(shift)));
    }
    Ok(0.0)
}
