use std::ops::Range;

use ctk::{ButtonCatalog, Interaction, PaintCtx, TypeStyle};
use ctk_scene::{Color, Radii, Rect, TextAlign, TextTruncate};

use crate::metrics::breadcrumb as bm;
use crate::CapyTheme;

pub const BREADCRUMB_ELLIPSIS: &str = "…";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BreadcrumbTokens {
    pub text: TypeStyle,
    pub current: TypeStyle,
    pub color: Color,
    pub current_color: Color,
    pub separator_color: Color,
    pub separator_icon: &'static str,
}

impl CapyTheme {
    pub fn breadcrumb_tokens(&self) -> BreadcrumbTokens {
        let (m, c) = (&self.metrics, &self.palette);
        BreadcrumbTokens {
            text: m.typography.label,
            current: TypeStyle { weight: bm::CURRENT_WEIGHT, ..m.typography.label },
            color: c.secondary_text,
            current_color: c.text,
            separator_color: c.secondary_text,
            separator_icon: crate::CAPY_ICONS.submenu_arrow,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crumb<'a> {
    pub id: u64,
    pub label: &'a str,
    pub link: bool,
    pub actionable: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CrumbPlace {
    Segment { index: usize, rect: Rect },
    Collapsed { covers: Range<usize>, rect: Rect },
    Separator { rect: Rect },
}

impl CrumbPlace {
    pub fn rect(&self) -> Rect {
        match self {
            Self::Segment { rect, .. } | Self::Collapsed { rect, .. } | Self::Separator { rect } => *rect,
        }
    }
}

pub fn crumb_target(crumbs: &[Crumb<'_>], place: &CrumbPlace) -> Option<usize> {
    match place {
        CrumbPlace::Segment { index, .. } => crumbs.get(*index).filter(|crumb| crumb.link).map(|_| *index),
        CrumbPlace::Collapsed { covers, .. } => covers.clone().rev().find(|&index| crumbs[index].link),
        CrumbPlace::Separator { .. } => None,
    }
}

pub fn measure_crumbs<T, O>(ctx: &mut PaintCtx<'_, T, O>, tokens: &BreadcrumbTokens, crumbs: &[Crumb<'_>]) -> Vec<f32> {
    let last = crumbs.len().saturating_sub(1);
    crumbs
        .iter()
        .enumerate()
        .map(|(index, crumb)| {
            let style = if index == last { tokens.current } else { tokens.text };
            (ctx.measure_text(crumb.label, style, None).width + bm::PAD_X * 2.0).ceil()
        })
        .collect()
}

pub fn measure_ellipsis<T, O>(ctx: &mut PaintCtx<'_, T, O>, tokens: &BreadcrumbTokens) -> f32 {
    (ctx.measure_text(BREADCRUMB_ELLIPSIS, tokens.text, None).width + bm::PAD_X * 2.0).ceil()
}

pub fn breadcrumb_min_width(widths: &[f32], ellipsis_width: f32) -> f32 {
    let parents = if widths.len() > 1 { ellipsis_width + bm::SEPARATOR_WIDTH } else { 0.0 };
    parents + widths.last().map_or(0.0, |current| current.min(bm::CURRENT_MIN_WIDTH))
}

fn collapse(count: usize, collapsed: usize) -> (Vec<Option<usize>>, Range<usize>) {
    if collapsed == 0 {
        return ((0..count).map(Some).collect(), 0..0);
    }
    if collapsed + 2 <= count {
        let covers = 1..1 + collapsed;
        let pieces = [Some(0), None].into_iter().chain((covers.end..count).map(Some)).collect();
        return (pieces, covers);
    }
    (vec![None, Some(count - 1)], 0..count - 1)
}

pub fn layout_breadcrumb(
    widths: &[f32],
    ellipsis_width: f32,
    start: f32,
    available: f32,
    y: f32,
    height: f32,
    rtl: bool,
) -> Vec<CrumbPlace> {
    let count = widths.len();
    if widths.last().is_none_or(|current| available < current.min(ellipsis_width)) {
        return Vec::new();
    }
    let separator = bm::SEPARATOR_WIDTH;
    let width_of = |piece: &Option<usize>| piece.map_or(ellipsis_width, |index| widths[index]);
    let total = |pieces: &[Option<usize>]| {
        pieces.iter().map(width_of).sum::<f32>() + separator * pieces.len().saturating_sub(1) as f32
    };
    let (pieces, covers) = (0..count)
        .map(|collapsed| collapse(count, collapsed))
        .find(|(pieces, _)| total(pieces) <= available)
        .or_else(|| (breadcrumb_min_width(widths, ellipsis_width) <= available).then(|| collapse(count, count - 1)))
        .unwrap_or_else(|| (vec![Some(count - 1)], 0..0));
    let leading = total(&pieces[..pieces.len() - 1]) + if pieces.len() > 1 { separator } else { 0.0 };
    let mut places = Vec::with_capacity(pieces.len() * 2);
    let mut cursor = 0.0;
    let place = |offset: f32, width: f32| {
        let x = if rtl { start - offset - width } else { start + offset };
        Rect::new(x, y, width, height)
    };
    let last = pieces.len() - 1;
    for (n, piece) in pieces.into_iter().enumerate() {
        if n > 0 {
            places.push(CrumbPlace::Separator { rect: place(cursor, separator) });
            cursor += separator;
        }
        let width = if n == last { width_of(&piece).min(available - leading) } else { width_of(&piece) };
        let rect = place(cursor, width);
        places.push(match piece {
            Some(index) => CrumbPlace::Segment { index, rect },
            None => CrumbPlace::Collapsed { covers: covers.clone(), rect },
        });
        cursor += width;
    }
    places
}

pub fn paint_crumb<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    label: &str,
    current: bool,
    state: Option<Interaction>,
    rtl: bool,
) {
    let tokens = theme.breadcrumb_tokens();
    if let Some(state) = state {
        let ghost = theme.button_style(crate::CapyButton::Ghost, ctx.tone, state);
        ctx.declare(rect)
            .shape(ghost.shape)
            .radii(Radii::uniform(ghost.radius))
            .fill(theme.flat_tint(state))
            .focus_ring(ghost.focus_ring)
            .finish();
    }
    let (style, color) = if current { (tokens.current, tokens.current_color) } else { (tokens.text, tokens.color) };
    let text = Rect::new(
        rect.x + bm::PAD_X,
        rect.y + (rect.height - style.line_height) * 0.5,
        (rect.width - bm::PAD_X * 2.0).max(0.0),
        style.line_height,
    );
    let align = if rtl { TextAlign::End } else { TextAlign::Start };
    ctx.declare(text)
        .text(label, style, color, align)
        .max_lines(Some(1))
        .text_truncate(TextTruncate::Ellipsis)
        .finish();
}

pub fn paint_separator<T, O>(ctx: &mut PaintCtx<'_, T, O>, tokens: &BreadcrumbTokens, rect: Rect, rtl: bool) {
    let icon = if rtl { crate::CAPY_ICONS.submenu_back } else { tokens.separator_icon };
    ctx.declare(rect).icon(icon, tokens.separator_color, Some(bm::SEPARATOR_ICON)).finish();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widths_of(places: &[CrumbPlace]) -> Vec<String> {
        places
            .iter()
            .map(|place| match place {
                CrumbPlace::Segment { index, .. } => index.to_string(),
                CrumbPlace::Collapsed { covers, .. } => format!("…{}-{}", covers.start, covers.end),
                CrumbPlace::Separator { .. } => "›".into(),
            })
            .collect()
    }

    #[test]
    fn breadcrumb_collapses_middle_segments_before_shrinking_the_last() {
        let widths = [100.0, 120.0, 90.0, 140.0];
        let sep = bm::SEPARATOR_WIDTH;
        let full = widths.iter().sum::<f32>() + sep * 3.0;
        let at = |available: f32| layout_breadcrumb(&widths, 30.0, 0.0, available, 0.0, 34.0, false);
        assert_eq!(widths_of(&at(full)), ["0", "›", "1", "›", "2", "›", "3"]);
        assert_eq!(widths_of(&at(full - 1.0)), ["0", "›", "…1-2", "›", "2", "›", "3"]);
        assert_eq!(widths_of(&at(100.0 + 30.0 + 140.0 + sep * 2.0)), ["0", "›", "…1-3", "›", "3"]);
        assert_eq!(widths_of(&at(30.0 + 140.0 + sep)), ["…0-3", "›", "3"]);
        let squeezed = at(30.0 + bm::CURRENT_MIN_WIDTH + sep);
        assert_eq!(widths_of(&squeezed), ["…0-3", "›", "3"]);
        assert_eq!(squeezed.last().unwrap().rect().width, bm::CURRENT_MIN_WIDTH);
        assert_eq!(widths_of(&at(30.0 + bm::CURRENT_MIN_WIDTH + sep - 1.0)), ["3"], "no room for both leaves the current name");
    }

    #[test]
    fn a_breadcrumb_never_leaves_its_space_and_never_leaves_an_empty_part() {
        for widths in [&[140.0][..], &[25.0], &[100.0, 25.0], &[100.0, 140.0], &[100.0, 120.0, 90.0, 140.0]] {
            assert_eq!(breadcrumb_min_width(&widths[..1], 30.0), widths[0].min(bm::CURRENT_MIN_WIDTH), "a name alone needs no more than itself");
            for rtl in [false, true] {
                for tenth in -20..6000 {
                    let available = tenth as f32 * 0.1;
                    let places = layout_breadcrumb(widths, 30.0, 500.0, available, 0.0, 34.0, rtl);
                    let case = format!("{widths:?} in {available} rtl={rtl}: {places:?}");
                    let (left, right) = if rtl { (500.0 - available, 500.0) } else { (500.0, 500.0 + available) };
                    assert!(places.iter().all(|p| p.rect().x >= left - 0.01 && p.rect().max_x() <= right + 0.01 && p.rect().width >= 14.0), "{case}");
                    let last = widths.len() - 1;
                    assert_eq!(places.is_empty(), available < widths[last].min(30.0), "{case}");
                    assert!(places.last().is_none_or(|p| matches!(p, CrumbPlace::Segment { index, .. } if *index == last)), "{case}");
                    assert_eq!(places.len() > 1, widths.len() > 1 && available >= breadcrumb_min_width(widths, 30.0), "{case}");
                }
            }
        }
    }

    #[test]
    fn breadcrumb_mirrors_in_rtl_and_collapsed_runs_target_the_deepest_link() {
        let crumbs = [
            Crumb { id: 0, label: "Documents", link: false, actionable: true },
            Crumb { id: 1, label: "Capy Canvas", link: true, actionable: true },
            Crumb { id: 2, label: "Sketchbook", link: false, actionable: true },
        ];
        let places = layout_breadcrumb(&[80.0, 90.0, 85.0], 30.0, 500.0, 400.0, 0.0, 34.0, true);
        assert_eq!(places[0].rect().max_x(), 500.0);
        assert!(places.windows(2).all(|pair| pair[1].rect().max_x() <= pair[0].rect().x + 0.01));
        let collapsed = CrumbPlace::Collapsed { covers: 0..2, rect: Rect::ZERO };
        assert_eq!(crumb_target(&crumbs, &collapsed), Some(1));
        assert_eq!(crumb_target(&crumbs, &CrumbPlace::Segment { index: 0, rect: Rect::ZERO }), None);
        assert_eq!(crumb_target(&crumbs, &CrumbPlace::Segment { index: 2, rect: Rect::ZERO }), None);
    }

    #[test]
    fn a_hovered_crumb_takes_the_ghost_button_squircle() {
        let theme = CapyTheme::light_default();
        let rect = Rect::new(10.0, 10.0, 120.0, 34.0);
        let (_, cmds) = crate::components::capture([200.0, 60.0], |ctx| paint_crumb(ctx, &theme, rect, "Studies", false, Some(ctk::Interaction::HOVER), false));
        let ghost = theme.button_style(crate::CapyButton::Ghost, ctk::SurfaceTone::default(), ctk::Interaction::HOVER);
        assert!(cmds.iter().any(|cmd| matches!(cmd, ctk_scene::DrawCmd::QuadSdf { rect: painted, radii, shape, .. }
            if *painted == rect && *shape == ghost.shape && *radii == Radii::uniform(ghost.radius))), "{cmds:?}");
    }
}
