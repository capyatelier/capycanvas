use super::{Bounds, ResolvedLayout};
use serde::{Deserialize, Serialize};

/// Where the canvas notice sits, in workspace units: hosts centre the bubble's
/// bottom edge on `x`, `y`, keep it within `max_width`, and give the actions
/// their own row under the text when the text would be narrower than
/// `min_text_width` beside them. That is the whole `max_width`, so the text
/// never wraps beside the actions: it shares their row only on one line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NoticePlacement {
    pub x: f32,
    pub y: f32,
    pub max_width: f32,
    pub min_text_width: f32,
    /// The canvas area is too small for the bubble, so it sits at the
    /// window's bottom over the panels.
    pub window: bool,
    /// A canvas bar reaching below this line lifts the bubble above the bar.
    pub bar_floor: f32,
}

impl NoticePlacement {
    pub const MARGIN: f32 = 12.;
    const MAX_WIDTH: f32 = 960.;
    const MIN_WIDTH: f32 = 320.;
    const BAR_REACH: f32 = 72.;
    const AVOID_BAND: f32 = 200.;

    pub fn for_layout(resolved: &ResolvedLayout, avoid: &[Bounds]) -> Self {
        if let Some(phone) = &resolved.phone { return Self::within(phone.clear_area, avoid); }
        let slot = crate::settings_bar_slot_area(resolved);
        Self::centered_on(slot.x + slot.width * 0.5, resolved.viewport, resolved.work_area, resolved.status, avoid)
    }

    pub fn resolve(viewport: [f32; 2], work_area: Bounds, status: Bounds, avoid: &[Bounds]) -> Self {
        Self::centered_on(work_area.x + work_area.width * 0.5, viewport, work_area, status, avoid)
    }

    fn centered_on(middle: f32, viewport: [f32; 2], work_area: Bounds, status: Bounds, avoid: &[Bounds]) -> Self {
        let floor = (work_area.y + work_area.height).min(if status.height > 0. { status.y } else { f32::INFINITY });
        let band_top = (floor - Self::AVOID_BAND).max(work_area.y);
        let (mut span_x, mut span_w) = widest_uncovered_span(work_area.x, work_area.width, band_top, floor, avoid);
        let half = (middle - work_area.x).min(work_area.x + work_area.width - middle);
        if span_w >= work_area.width - 0.5 && 2. * (half - Self::MARGIN) >= Self::MIN_WIDTH {
            (span_x, span_w) = (middle - half, 2. * half);
        }
        let room = span_w - 2. * Self::MARGIN;
        let window = room < Self::MIN_WIDTH || floor - work_area.y < Self::MIN_WIDTH * 0.5;
        let (x, y, room) = if window {
            (viewport[0] * 0.5, viewport[1] - Self::MARGIN, viewport[0] - 2. * Self::MARGIN)
        } else {
            (span_x + span_w * 0.5, floor - Self::MARGIN, room)
        };
        let max_width = room.clamp(0., Self::MAX_WIDTH);
        Self { x, y, max_width, min_text_width: max_width, window, bar_floor: (if window { viewport[1] } else { floor }) - Self::BAR_REACH }
    }

    pub fn within(area: Bounds, avoid: &[Bounds]) -> Self {
        let floor = area.y + area.height;
        let band_top = (floor - Self::AVOID_BAND).max(area.y);
        let (span_x, span_w) = widest_uncovered_span(area.x, area.width, band_top, floor, avoid);
        let room = span_w - 2. * Self::MARGIN;
        let window = !avoid.is_empty() && span_w < area.width && room < Self::MIN_WIDTH;
        let (x, max_width) = if window {
            (area.x + area.width * 0.5, (area.width - 2. * Self::MARGIN).clamp(0., Self::MAX_WIDTH))
        } else {
            (span_x + span_w * 0.5, room.clamp(0., Self::MAX_WIDTH))
        };
        Self { x, y: floor - Self::MARGIN, max_width, min_text_width: max_width, window, bar_floor: floor - Self::BAR_REACH }
    }

    /// The anchor above a canvas bar placed along the canvas bottom.
    pub fn above(self, bar: Option<Bounds>) -> Self {
        match bar {
            Some(bar) if bar.y + bar.height > self.bar_floor => Self { y: self.y.min(bar.y - Self::MARGIN), ..self },
            _ => self,
        }
    }

    pub fn above_bars(self, bars: &[Bounds]) -> Self {
        let mut ordered: Vec<Bounds> = bars.iter().copied().filter(|b| b.width > 0. && b.height > 0.).collect();
        ordered.sort_by(|a, b| (b.y + b.height).total_cmp(&(a.y + a.height)));
        ordered.into_iter().fold(self, |placement, bar| {
            let lifted = placement.above(Some(bar));
            if bar.y + bar.height > placement.bar_floor {
                Self { bar_floor: placement.bar_floor.min(bar.y - Self::BAR_REACH), ..lifted }
            } else {
                lifted
            }
        })
    }

    pub fn above_notice(self, notice: Option<Bounds>) -> Self {
        match notice {
            Some(notice) => Self { y:self.y.min(notice.y-Self::MARGIN), ..self },
            None => self,
        }
    }

    /// Whether actions `actions` wide keep the text's row in a bubble whose
    /// content is `content` wide with `gap` between text and actions.
    pub fn actions_beside(&self, text: f32, content: f32, actions: f32, gap: f32) -> bool {
        actions == 0. || text + gap + actions <= content || content - actions - gap >= self.min_text_width
    }
}

pub(crate) fn uncovered_spans(x: f32, end: f32, band_top: f32, band_bottom: f32, pad: f32, avoid: &[Bounds]) -> Vec<(f32, f32)> {
    let mut covered: Vec<(f32, f32)> = avoid.iter()
        .filter(|r| r.width > 0. && r.height > 0. && r.y - pad < band_bottom && r.y + r.height + pad > band_top)
        .filter_map(|r| {
            let s = (r.x - pad).max(x);
            let e = (r.x + r.width + pad).min(end);
            (e > s).then_some((s, e))
        })
        .collect();
    covered.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut cursor = x;
    let mut spans = Vec::with_capacity(covered.len() + 1);
    for (s, e) in covered {
        if s > cursor { spans.push((cursor, s)); }
        cursor = cursor.max(e);
    }
    if end > cursor { spans.push((cursor, end)); }
    spans
}

fn widest_uncovered_span(x: f32, width: f32, band_top: f32, floor: f32, avoid: &[Bounds]) -> (f32, f32) {
    uncovered_spans(x, x + width, band_top, floor, 0., avoid)
        .into_iter()
        .map(|(s, e)| (s, e - s))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or((x, 0.))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DockLayout;

    fn area(x: f32, width: f32) -> Bounds { Bounds { x, y: 60., width, height: 800. } }

    #[test]
    fn notices_stay_inside_the_canvas_area_and_move_to_the_window_bottom_when_it_is_too_small() {
        let status = Bounds { x: 300., y: 836., width: 1000., height: 24. };
        let wide = NoticePlacement::resolve([1600., 900.], area(300., 1000.), status, &[]);
        assert_eq!((wide.x, wide.y, wide.max_width, wide.window), (800., 824., 960., false));
        let snug = NoticePlacement::resolve([900., 900.], area(250., 400.), Bounds::default(), &[]);
        assert_eq!((snug.x, snug.y, snug.max_width, snug.window), (450., 848., 376., false), "the bubble keeps to the canvas area");
        let squeezed = NoticePlacement::resolve([1100., 900.], area(450., 150.), Bounds::default(), &[]);
        assert_eq!((squeezed.x, squeezed.y, squeezed.max_width, squeezed.window), (550., 888., 960., true), "a sliver of canvas sends the bubble to the window bottom");
        let phone = NoticePlacement::resolve([400., 900.], area(0., 30.), Bounds::default(), &[]);
        assert_eq!((phone.x, phone.max_width, phone.window), (200., 376., true));
        assert!(phone.min_text_width <= phone.max_width);
    }

    #[test]
    fn text_that_needs_a_second_line_puts_the_actions_on_their_own_row() {
        for placement in [NoticePlacement::resolve([1600., 900.], area(300., 1000.), Bounds::default(), &[]), NoticePlacement::resolve([400., 900.], area(0., 30.), Bounds::default(), &[])] {
            assert_eq!(placement.min_text_width, placement.max_width);
            assert!(!placement.actions_beside(placement.max_width, placement.max_width, 120., 2.), "text never wraps beside the actions");
        }
    }

    #[test]
    fn intrinsic_notice_text_shares_the_exact_available_row() {
        for (content, expected) in [(301., false), (302., true), (303., true)] {
            let placement = NoticePlacement { min_text_width: content, ..NoticePlacement::default() };
            let text = 220.; let actions = 80.; let gap = 2.;
            assert_eq!(placement.actions_beside(text, content, actions, gap), expected);
            let request = serde_json::from_value(serde_json::json!({"type":"notice_layout","text":text,"content":content,"actions":actions,"gap":gap,"min_text_width":content})).unwrap();
            let reply = crate::toolbar_ui(request, &crate::Localizer::shared(crate::UiLanguage::English)).unwrap();
            assert_eq!(reply["beside"], expected);
        }
        let placement = NoticePlacement { min_text_width: 100., ..NoticePlacement::default() };
        assert!(placement.actions_beside(1000., 182., 80., 2.));
        assert!(!placement.actions_beside(1000., 181., 80., 2.));
        assert!(placement.actions_beside(1000., 0., 0., 2.));
    }

    #[test]
    fn a_canvas_bar_along_the_bottom_lifts_the_notice_above_it() {
        let placement = NoticePlacement::resolve([1600., 900.], area(300., 1000.), Bounds::default(), &[]);
        let bar = Bounds { x: 600., y: 800., width: 400., height: 44. };
        assert_eq!(placement.above(Some(bar)).y, 788.);
        assert_eq!(placement.above(Some(Bounds { y: 200., ..bar })).y, placement.y, "a bar near the top leaves the notice");
        assert_eq!(placement.above(None).y, placement.y);
        let returned = Bounds { y: 760., ..bar };
        assert_eq!(placement.above(Some(returned)).y, 748., "a returning bar uses its current bounds");
    }

    #[test]
    fn persistent_status_clears_a_timed_notice_after_canvas_bar_clearance() {
        let placement = NoticePlacement::within(Bounds { x:0.,y:24.,width:412.,height:800. }, &[]);
        let bar = Bounds { x:20.,y:730.,width:372.,height:60. };
        let timed = placement.above(Some(bar));
        let bubble = Bounds { x:60.,y:timed.y-80.,width:292.,height:80. };
        assert!(bubble.y+bubble.height < placement.bar_floor);
        let status = placement.above(Some(bar)).above_notice(Some(bubble));
        assert_eq!(status.y,bubble.y-NoticePlacement::MARGIN);
        assert_eq!(status.x,placement.x);
        assert_eq!(status.max_width,placement.max_width);
        assert_eq!(placement.above_notice(None),placement);
    }
    #[test]
    fn every_viewport_publishes_a_notice_that_fits_the_window() {
        for viewport in [[1600., 1000.], [1440., 900.], [1280., 900.], [640., 900.], [1200., 1920.]] {
            let layout = DockLayout::default().resolved(viewport);
            let notice = NoticePlacement::resolve(viewport, layout.work_area, layout.status, &[]);
            assert!(notice.max_width > 0. && notice.max_width <= viewport[0] - 2. * NoticePlacement::MARGIN, "{viewport:?} {notice:?}");
            assert!(notice.x - notice.max_width * 0.5 >= 0. && notice.x + notice.max_width * 0.5 <= viewport[0], "{viewport:?} {notice:?}");
            assert!(notice.y <= viewport[1], "{viewport:?} {notice:?}");
            assert!(notice.window || notice.max_width <= layout.work_area.width - 2. * NoticePlacement::MARGIN, "{viewport:?} {notice:?}");
        }
    }

    #[test]
    fn messages_are_centered_over_the_settings_bar_and_stay_off_the_edge_toolbars() {
        for preset in crate::WorkspacePreset::ALL {
            let layout = preset.layout(crate::Platform::Gtk);
            for viewport in [[1400., 900.], [820., 1180.], [412., 900.]] {
                let resolved = layout.resolved(viewport);
                let notice = NoticePlacement::for_layout(&resolved, &[]);
                let label = format!("{preset:?} {viewport:?} {notice:?}");
                let work = resolved.work_area;
                if notice.window { continue; }
                let half = notice.max_width * 0.5;
                assert!(notice.x - half >= work.x && notice.x + half <= work.x + work.width, "{label}");
                let bar = crate::place_settings_bar_box([200., 36.], &resolved);
                if viewport[0] > 600. {
                    assert!((notice.x - bar.x - bar.width * 0.5).abs() <= 0.5, "{label}: settings bar {bar:?}");
                }
            }
        }
    }

    #[test]
    fn avoid_rects_center_in_widest_bottom_span_and_fall_back_to_window() {
        let work = Bounds { x: 0., y: 48., width: 1366., height: 976. };
        let drawer = Bounds { x: 800., y: 54., width: 558., height: 964. };
        let wide = NoticePlacement::resolve([1366., 1024.], work, Bounds::default(), &[drawer]);
        assert!(!wide.window);
        assert_eq!(wide.x, 400.);
        assert_eq!(wide.max_width, 776.);
        assert!(wide.x + wide.max_width * 0.5 <= drawer.x);

        let top_only = Bounds { x: 800., y: 54., width: 300., height: 140. };
        let unaffected = NoticePlacement::resolve([1366., 1024.], work, Bounds::default(), &[top_only]);
        assert_eq!(unaffected, NoticePlacement::resolve([1366., 1024.], work, Bounds::default(), &[]));

        let narrow_work = Bounds { x: 0., y: 48., width: 720., height: 712. };
        let narrow_drawer = Bounds { x: 180., y: 54., width: 532., height: 700. };
        let fallback = NoticePlacement::resolve([720., 760.], narrow_work, Bounds::default(), &[narrow_drawer]);
        assert!(fallback.window);
        assert_eq!((fallback.x, fallback.y), (360., 748.));

        let phone_work = Bounds { x: 8., y: 56., width: 374., height: 720. };
        let phone_plain = NoticePlacement::within(phone_work, &[]);
        assert!(!phone_plain.window);
        assert_eq!((phone_plain.x, phone_plain.y, phone_plain.max_width), (195., 764., 350.));
        let phone_sheet = Bounds { x: 8., y: 380., width: 374., height: 396. };
        let phone_lifted = NoticePlacement::within(phone_work, &[phone_sheet]);
        assert!(phone_lifted.window);
        assert_eq!(phone_lifted.y, phone_work.y + phone_work.height - NoticePlacement::MARGIN);
    }

    #[test]
    fn above_bars_advances_floor_for_stacked_bars_on_canvas_and_window_notices() {
        let two_row_settings = Bounds { x: 400., y: 806., width: 320., height: 82. };
        let upper_command = Bounds { x: 440., y: 758., width: 240., height: 36. };
        let high_near_object = Bounds { x: 400., y: 120., width: 240., height: 36. };

        let canvas = NoticePlacement::resolve([1600., 900.], Bounds { x: 0., y: 48., width: 1600., height: 852. }, Bounds::default(), &[])
            .above_bars(&[upper_command, two_row_settings, high_near_object]);
        assert!(!canvas.window);
        assert_eq!(canvas.y, upper_command.y - NoticePlacement::MARGIN);

        let window = NoticePlacement::resolve([1100., 900.], Bounds { x: 450., y: 48., width: 150., height: 852. }, Bounds::default(), &[])
            .above_bars(&[upper_command, two_row_settings, high_near_object]);
        assert!(window.window);
        assert_eq!(window.y, upper_command.y - NoticePlacement::MARGIN);

        let high_only = NoticePlacement::resolve([1100., 900.], Bounds { x: 450., y: 48., width: 150., height: 852. }, Bounds::default(), &[])
            .above_bars(&[high_near_object]);
        assert_eq!(high_only.y, 900. - NoticePlacement::MARGIN);
    }
}
