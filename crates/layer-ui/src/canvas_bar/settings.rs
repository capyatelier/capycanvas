use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasBarRow {
    Bottom,
    Upper,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorTrackKind {
    Hue,
    Saturation,
    Lightness,
    Temperature,
    Tint,
    CyanRed,
    MagentaGreen,
    YellowBlue,
    Cyan,
    Magenta,
    Yellow,
    Black,
    Red,
    Green,
    Blue,
    Constant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasBarFace {
    Action,
    Toggle,
    ChoiceIcon,
    ChoiceWord,
    ChoiceMode,
    ToneStrip,
    ScalarGlyph,
    ScalarName,
    Count,
    GradientStrip,
    Checklist,
    ColorTrack(ColorTrackKind),
    ColorDots,
    ColorSwatch,
    Caption,
    LevelsPlot,
    CurvePlot,
}

pub fn property_menu_id(layer: u64, key: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in layer.to_le_bytes().into_iter().chain(key.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorDotRole {
    Spectrum,
    Tone,
    Red,
    Yellow,
    Green,
    Cyan,
    Blue,
    Magenta,
    White,
    Neutral,
    Black,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LevelsMarkerRole {
    Black,
    Gamma,
    White,
}

impl LevelsMarkerRole {
    pub const ALL: [Self; 3] = [Self::Black, Self::Gamma, Self::White];

    pub fn index(self) -> usize {
        match self {
            Self::Black => 0,
            Self::Gamma => 1,
            Self::White => 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LevelsMarker {
    pub key: String,
    pub label: String,
    pub value: f32,
    pub min: f32,
    pub max: f32,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LevelsBarModel {
    pub layer: u64,
    pub epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial_serial: Option<u64>,
    pub black: LevelsMarker,
    pub gamma: LevelsMarker,
    pub white: LevelsMarker,
}

const LEVELS_ENDPOINT_GAP: f32 = 0.01;
const LEVELS_GAMMA_MIN: f32 = 0.1;
const LEVELS_GAMMA_MAX: f32 = 10.0;
const LEVELS_MIN_SPAN: f32 = 1e-4;

impl LevelsBarModel {
    pub fn marker(&self, role: LevelsMarkerRole) -> &LevelsMarker {
        match role {
            LevelsMarkerRole::Black => &self.black,
            LevelsMarkerRole::Gamma => &self.gamma,
            LevelsMarkerRole::White => &self.white,
        }
    }

    pub fn markers(&self) -> [&LevelsMarker; 3] {
        [&self.black, &self.gamma, &self.white]
    }

    pub fn markers_mut(&mut self) -> [&mut LevelsMarker; 3] {
        [&mut self.black, &mut self.gamma, &mut self.white]
    }

    pub fn enabled(&self) -> bool {
        self.black.enabled || self.gamma.enabled || self.white.enabled
    }

    pub fn summary(&self) -> String {
        format!("{:.2} · {:.2} · {:.2}", self.black.value, self.gamma.value, self.white.value)
    }

    pub fn marker_positions(&self) -> [f32; 3] {
        let b = self.black.value.clamp(0.0, 1.0);
        let wh = self.white.value.clamp(b, 1.0);
        let gamma_lo = self.gamma.min.max(LEVELS_GAMMA_MIN);
        let gamma_hi = self.gamma.max.max(gamma_lo);
        let gamma = self.gamma.value.clamp(gamma_lo, gamma_hi);
        let mid = (b + (wh - b) * 0.5_f32.powf(gamma)).clamp(b, wh);
        [b, mid, wh]
    }

    pub fn pick_marker(&self, t: f32) -> Option<LevelsMarkerRole> {
        let positions = self.marker_positions();
        LevelsMarkerRole::ALL
            .into_iter()
            .filter(|role| self.marker(*role).enabled)
            .min_by(|a, b| (t - positions[a.index()]).abs().total_cmp(&(t - positions[b.index()]).abs()))
    }

    pub fn value_for_position(&self, role: LevelsMarkerRole, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        let m = self.marker(role);
        match role {
            LevelsMarkerRole::Black => t.min(self.white.value - LEVELS_ENDPOINT_GAP).clamp(m.min.max(0.0), m.max.min(1.0)),
            LevelsMarkerRole::Gamma => {
                let lo = m.min.max(LEVELS_GAMMA_MIN);
                let hi = m.max.max(lo);
                let frac = ((t - self.black.value) / (self.white.value - self.black.value).max(LEVELS_MIN_SPAN))
                    .clamp(1e-6, 1.0 - 1e-6);
                (frac.ln() / 0.5_f32.ln()).clamp(lo, hi)
            }
            LevelsMarkerRole::White => t.max(self.black.value + LEVELS_ENDPOINT_GAP).clamp(m.min.max(0.0), m.max.min(1.0)),
        }
    }

    pub fn gesture_action(&self, role: LevelsMarkerRole, phase: ContactPhase, value: f32) -> UiAction {
        UiAction::Effect {
            action: EffectAction::Gesture {
                phase,
                action: Box::new(EffectAction::Set {
                    layer: self.layer,
                    key: self.marker(role).key.clone(),
                    value: layer_core::EffectValue::Number(value),
                }),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CanvasBarSetting {
    pub id: String,
    pub face: CanvasBarFace,
    pub row: CanvasBarRow,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dot_roles: Vec<ColorDotRole>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SettingsBarEntry {
    pub id: String,
    pub visible: bool,
    pub item: Option<CanvasBarItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FittedBarRect {
    pub id: String,
    pub bounds: Bounds,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub compact: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SettingsBarFit {
    pub size: [f32; 2],
    pub items: Vec<FittedBarRect>,
    pub more: Bounds,
    pub completion: Vec<FittedBarRect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paged_sliders: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paged_upper: Vec<String>,
}

impl SettingsBarFit {
    pub fn paged_group(&self) -> &[String] {
        if self.paged_upper.len() >= 2 { &self.paged_upper } else { &self.paged_sliders }
    }
}

const MAX_ORDINARY_SLIDERS: usize = 3;
pub(crate) const TWO_ROW_OUTER_PADDING: f32 = 4.;
pub(crate) const TWO_ROW_GAP: f32 = 2.;
const LEVELS_PLOT_HEIGHT: f32 = 76.;
const CURVE_PLOT_HEIGHT_DESKTOP: f32 = 132.;
const CURVE_PLOT_HEIGHT_PHONE: f32 = 96.;

pub(crate) const fn max_two_row_settings_bar_height(phone: bool) -> f32 {
    let upper = if phone { CURVE_PLOT_HEIGHT_PHONE } else { CURVE_PLOT_HEIGHT_DESKTOP };
    upper + TWO_ROW_GAP + TILE_SIZE + 2. * TWO_ROW_OUTER_PADDING
}

fn is_ordinary_slider(face: CanvasBarFace) -> bool {
    matches!(face, CanvasBarFace::ScalarGlyph | CanvasBarFace::ScalarName)
}

fn is_pageable_bottom_slider(face: CanvasBarFace) -> bool {
    matches!(face, CanvasBarFace::ScalarGlyph | CanvasBarFace::ScalarName | CanvasBarFace::ColorTrack(_))
}

pub fn fit_settings_bar_in(
    bar: &CanvasBarView,
    measure: &CanvasBarMeasure,
    max_width: f32,
    phone: bool,
) -> SettingsBarFit {
    struct Slot<'a> { id: &'a str, face: CanvasBarFace, natural: f32, min: f32, compact_w: Option<f32>, width: f32, compact: bool }
    struct UpperSlot<'a> { id: &'a str, face: CanvasBarFace, natural: f32 }
    let gap = measure.gap.max(0.);
    let bottom_height = measure.height.max(0.);
    let (mut scope_natural, mut slots, mut upper_slots, mut sliders_kept) = (None, Vec::new(), Vec::new(), 0usize);
    for (index, item) in bar.items.iter().enumerate() {
        let Some(setting) = item.setting.as_ref() else { continue };
        let natural = measure.items.get(index).copied().unwrap_or(0.);
        if setting.id == "filter-scope" {
            scope_natural = Some(natural);
        } else if setting.row == CanvasBarRow::Upper {
            upper_slots.push(UpperSlot { id: setting.id.as_str(), face: setting.face, natural });
        } else {
            if is_ordinary_slider(setting.face) {
                if sliders_kept >= MAX_ORDINARY_SLIDERS { continue; }
                sliders_kept += 1;
            }
            let (min, compact_w) = match setting.face {
                CanvasBarFace::ScalarGlyph => ((natural * 0.65).clamp(68., 120.).min(natural), None),
                CanvasBarFace::ScalarName => ((natural * 0.62).clamp(84., 120.).min(natural), None),
                CanvasBarFace::ColorTrack(_) => ((natural * 0.65).clamp(72., 120.).min(natural), None),
                CanvasBarFace::GradientStrip => (76.0_f32.min(natural), None),
                CanvasBarFace::ChoiceWord | CanvasBarFace::Checklist => ((natural * 0.72).max(56.).min(natural), None),
                CanvasBarFace::Caption => (56.0_f32.min(natural), None),
                CanvasBarFace::Count => ((bottom_height * 2. + 2. * gap + 32.).min(natural), None),
                CanvasBarFace::ChoiceMode | CanvasBarFace::ColorDots => (natural, Some(bottom_height)),
                CanvasBarFace::ToneStrip => ((natural * 0.72).max(112.).min(natural), Some(bottom_height)),
                CanvasBarFace::Action | CanvasBarFace::Toggle | CanvasBarFace::ChoiceIcon | CanvasBarFace::ColorSwatch => (natural, None),
                CanvasBarFace::LevelsPlot | CanvasBarFace::CurvePlot => (140.0_f32.min(natural), None),
            };
            slots.push(Slot { id: setting.id.as_str(), face: setting.face, natural, min, compact_w, width: natural, compact: false });
        }
    }

    let has_upper = !upper_slots.is_empty();
    let (outer_padding, row_gap) = if has_upper { (TWO_ROW_OUTER_PADDING, TWO_ROW_GAP) } else { (0., 0.) };
    let inner_limit = (max_width - 2. * outer_padding).max(0.);
    let mut scope_compact = false;
    let completion_gap = |item: &CanvasBarItem| {
        gap + if item.separated { TOOLBAR_DIVIDER_SIZE + gap } else { 0. }
    };
    let mut completion_w = 0.0_f32;
    for (index, item) in bar.completion.iter().enumerate() {
        completion_w += completion_gap(item) + measure.completion.get(index).copied().unwrap_or(0.);
    }
    let scope_w_for = |compact: bool| scope_natural.map(|w| if compact { bottom_height.min(w) } else { w });
    let reserved_for = |compact: bool| measure.more.max(0.) + completion_w + scope_w_for(compact).map_or(0., |w| w + gap);
    let total_w_for = |slots: &[Slot<'_>], compact: bool| {
        let reserved = reserved_for(compact);
        if slots.is_empty() { reserved } else {
            slots.iter().map(|s| s.width).sum::<f32>() + gap * (slots.len() - 1) as f32 + if reserved > 0. { gap + reserved } else { 0. }
        }
    };
    let shrink = |slots: &mut [Slot<'_>], compact: bool| {
        for s in slots.iter_mut() { s.width = if s.compact { s.compact_w.unwrap_or(s.natural) } else { s.natural }; }
        let excess = total_w_for(slots, compact) - inner_limit;
        if excess <= 0. { return true; }
        let floor = |s: &Slot<'_>| if s.compact { 56.0_f32.min(s.width) } else { s.min };
        let slack: f32 = slots.iter().map(|s| (s.width - floor(s)).max(0.)).sum();
        if slack > 0. {
            let ratio = (excess / slack).min(1.);
            for s in slots.iter_mut() {
                let fl = floor(s);
                s.width = (s.width - (s.width - fl).max(0.) * ratio).floor().max(fl);
            }
        }
        total_w_for(slots, compact) <= inner_limit + 0.5
    };
    let mut paged_sliders = Vec::new();
    let page = |slots: &mut Vec<Slot<'_>>, paged: &mut Vec<String>| {
        if !paged.is_empty() { return false; }
        let ids: Vec<String> = slots.iter().filter(|s| is_pageable_bottom_slider(s.face)).map(|s| s.id.to_owned()).collect();
        if ids.len() < 2 { return false; }
        let chosen_id = ids[0].as_str();
        let (max_nat, max_min) = slots.iter().filter(|s| is_pageable_bottom_slider(s.face))
            .fold((0.0_f32, 0.0_f32), |(n, m), s| (n.max(s.natural), m.max(s.min)));
        slots.retain(|s| !is_pageable_bottom_slider(s.face) || s.id == chosen_id);
        if let Some(slot) = slots.iter_mut().find(|s| s.id == chosen_id) {
            slot.natural = max_nat;
            slot.min = max_min;
            slot.width = max_nat;
        }
        *paged = ids;
        true
    };

    if phone { page(&mut slots, &mut paged_sliders); }
    if !shrink(&mut slots, scope_compact) {
        let collapsed = slots.iter_mut().fold(false, |any, s| if s.compact_w.is_some() && !s.compact { s.compact = true; true } else { any });
        if (!collapsed || !shrink(&mut slots, scope_compact)) && (!page(&mut slots, &mut paged_sliders) || !shrink(&mut slots, scope_compact)) {
            if scope_natural.is_some_and(|w| w > bottom_height) {
                scope_compact = true;
            }
            if !shrink(&mut slots, scope_compact) {
                let reserved = reserved_for(scope_compact);
                while !slots.is_empty() && !shrink(&mut slots, scope_compact) {
                    if slots.len() == 1
                        && (slots[0].compact
                            || !matches!(
                                slots[0].face,
                                CanvasBarFace::Action
                                    | CanvasBarFace::Toggle
                                    | CanvasBarFace::ChoiceIcon
                                    | CanvasBarFace::ColorSwatch
                                    | CanvasBarFace::Count
                                    | CanvasBarFace::ChoiceMode
                                    | CanvasBarFace::ColorDots
                            ))
                    {
                        let room = (inner_limit - if reserved > 0. { reserved + gap } else { 0. }).floor();
                        if room >= 48. {
                            slots[0].width = room;
                            break;
                        }
                    }
                    if is_pageable_bottom_slider(slots.pop().unwrap().face) {
                        paged_sliders.clear();
                    }
                }
            }
        }
    }

    let bottom_w = total_w_for(&slots, scope_compact);
    let mut items = Vec::with_capacity(upper_slots.len() + slots.len() + usize::from(scope_natural.is_some()));
    let mut paged_upper = Vec::new();
    let mut page_upper = |upper: &[UpperSlot<'_>]| {
        let w = bottom_w.max(upper.iter().map(|u| u.natural).fold(0.0_f32, f32::max)).min(inner_limit).max(0.);
        paged_upper = upper.iter().map(|u| u.id.to_owned()).collect();
        items.push(FittedBarRect {
            id: upper[0].id.into(),
            bounds: Bounds { x: outer_padding, y: outer_padding, width: w, height: bottom_height },
            compact: false,
        });
        (w, bottom_height)
    };
    let (upper_w, upper_height) = if !has_upper {
        (0.0_f32, 0.0_f32)
    } else if upper_slots.len() == 1 && matches!(upper_slots[0].face, CanvasBarFace::LevelsPlot | CanvasBarFace::CurvePlot) {
        let u = &upper_slots[0];
        let h = if u.face == CanvasBarFace::LevelsPlot {
            LEVELS_PLOT_HEIGHT
        } else if phone {
            CURVE_PLOT_HEIGHT_PHONE
        } else {
            CURVE_PLOT_HEIGHT_DESKTOP
        };
        let w = bottom_w.max(u.natural).min(inner_limit).max(0.);
        items.push(FittedBarRect { id: u.id.into(), bounds: Bounds { x: outer_padding, y: outer_padding, width: w, height: h }, compact: false });
        (w, h)
    } else if upper_slots.len() == 4 && upper_slots.iter().all(|u| matches!(u.face, CanvasBarFace::ColorTrack(_))) {
        let pair_hgap = 12.0_f32;
        if !phone && 2.0 * 136.0 + pair_hgap <= inner_limit {
            let (sub_h, pair_vgap) = (26.0_f32, 4.0_f32);
            let nat_pair = upper_slots.chunks(2).map(|c| c[0].natural + c[1].natural + pair_hgap).fold(0.0_f32, f32::max);
            let w = bottom_w.max(nat_pair).min(inner_limit).max(0.);
            let col_w = ((w - pair_hgap) * 0.5).max(0.).floor();
            for (i, u) in upper_slots.iter().enumerate() {
                let x = outer_padding + if i % 2 == 0 { 0. } else { w - col_w };
                let y = outer_padding + (i / 2) as f32 * (sub_h + pair_vgap);
                items.push(FittedBarRect { id: u.id.into(), bounds: Bounds { x, y, width: col_w, height: sub_h }, compact: false });
            }
            (w, sub_h * 2.0 + pair_vgap)
        } else {
            page_upper(&upper_slots)
        }
    } else {
        let n = upper_slots.len();
        let all_tracks = upper_slots.iter().all(|u| matches!(u.face, CanvasBarFace::ColorTrack(_)));
        let can_fit_row = n == 1 || (!phone && (n as f32) * 108.0 + (n.saturating_sub(1) as f32) * gap <= inner_limit);
        if all_tracks && !can_fit_row {
            page_upper(&upper_slots)
        } else {
            let nat_sum = upper_slots.iter().map(|u| u.natural).sum::<f32>() + gap * (n.saturating_sub(1) as f32);
            let w = bottom_w.max(nat_sum).min(inner_limit).max(0.);
            let cell_w = ((w - gap * (n.saturating_sub(1) as f32)) / n as f32).max(0.).floor();
            for (i, u) in upper_slots.iter().enumerate() {
                let x = outer_padding + i as f32 * (cell_w + gap);
                let width = if i + 1 == n { (outer_padding + w - x).max(0.) } else { cell_w };
                items.push(FittedBarRect { id: u.id.into(), bounds: Bounds { x, y: outer_padding, width, height: bottom_height }, compact: false });
            }
            (w, bottom_height)
        }
    };

    let bottom_y = outer_padding + if has_upper { upper_height + row_gap } else { 0. };
    let inner_w = bottom_w.max(upper_w);
    let mut cursor = outer_padding;
    for slot in slots {
        if cursor > outer_padding { cursor += gap; }
        items.push(FittedBarRect { id: slot.id.into(), bounds: Bounds { x: cursor, y: bottom_y, width: slot.width, height: bottom_height }, compact: slot.compact });
        cursor += slot.width;
    }
    let reserved = reserved_for(scope_compact);
    let right_start = if has_upper && inner_w > bottom_w {
        (outer_padding + inner_w - reserved).max(if cursor > outer_padding { cursor + gap } else { outer_padding })
    } else if cursor > outer_padding {
        cursor + gap
    } else {
        outer_padding
    };
    let mut right_cursor = right_start;
    if let Some(width) = scope_w_for(scope_compact) {
        items.push(FittedBarRect { id: "filter-scope".into(), bounds: Bounds { x: right_cursor, y: bottom_y, width, height: bottom_height }, compact: scope_compact });
        right_cursor += width + gap;
    }
    let more = Bounds { x: right_cursor, y: bottom_y, width: measure.more.max(0.), height: bottom_height };
    right_cursor += more.width;
    let completion = bar.completion.iter().enumerate().filter_map(|(index, item)| {
        let id = item.setting_id()?;
        let width = measure.completion.get(index).copied().unwrap_or(0.);
        right_cursor += completion_gap(item);
        let rect = FittedBarRect { id: id.into(), bounds: Bounds { x: right_cursor, y: bottom_y, width, height: bottom_height }, compact: false };
        right_cursor += width;
        Some(rect)
    }).collect();

    SettingsBarFit {
        size: [((right_cursor - outer_padding).max(inner_w) + 2. * outer_padding).ceil(), (bottom_y + bottom_height + outer_padding).ceil()],
        items, more, completion, paged_sliders, paged_upper,
    }
}

pub fn settings_bar_area(resolved: &ResolvedLayout) -> Bounds {
    if let Some(phone) = &resolved.phone {
        return phone.bar_area();
    }
    let mut area = resolved.work_area;
    if resolved.status.height > 0. && resolved.status.y < area.y + area.height {
        area.height = (resolved.status.y - area.y).max(0.);
    }
    area
}

fn canvas_info_pill_trailing_status_obstacle(resolved: &ResolvedLayout, position: SettingsBarPosition) -> Option<Bounds> {
    (resolved.status.height > 0. && position == SettingsBarPosition::BottomRight).then_some(resolved.status)
}

fn place_settings_bar_rect(area: Bounds, obstacles: &[Bounds], size: [f32; 2], two_row: bool, position: SettingsBarPosition) -> Bounds {
    let margin = CANVAS_BAR_MARGIN;
    let [width, height] = [size[0].min(area.width - 2. * margin).max(0.), size[1]];
    let (min_x, max_x) = (area.x + margin, (area.x + area.width - margin - width).max(area.x + margin));
    let limit = area.x + area.width - margin;
    let ideal_x = match position.horizontal() {
        0 => min_x,
        1 => (area.x + (area.width - width) * 0.5).clamp(min_x, max_x),
        _ => max_x,
    };
    let (min_y, max_y) = (area.y + margin, (area.y + area.height - margin - height).max(area.y + margin));
    let base_y = if position.is_top() {
        min_y
    } else if two_row {
        (max_y + TWO_ROW_OUTER_PADDING).min(area.y + area.height - height).max(min_y)
    } else {
        max_y
    };
    let best_x = |y: f32, pad: f32| -> Option<f32> {
        crate::layout::uncovered_spans(min_x, limit, y, y + height, pad, obstacles)
            .into_iter()
            .filter(|(s, e)| e - s + 0.01 >= width)
            .map(|(s, e)| {
                let left_pad = if pad == 0. && s > min_x { margin } else { 0. };
                let right_pad = if pad == 0. && e < limit { margin } else { 0. };
                let scale = if left_pad + right_pad > 0. { ((e - s - width).max(0.) / (left_pad + right_pad)).min(1.) } else { 0. };
                let lo = s + left_pad * scale;
                ideal_x.clamp(lo, (e - width - right_pad * scale).max(lo))
            })
            .min_by(|a, b| (a - ideal_x).abs().total_cmp(&(b - ideal_x).abs()))
    };
    let mut ys = vec![base_y];
    ys.extend(obstacles.iter()
        .flat_map(|o| [o.y + o.height + margin, o.y - margin - height])
        .filter(|&cy| cy >= min_y && cy <= max_y));
    ys[1..].sort_by(|a, b| (a - base_y).abs().total_cmp(&(b - base_y).abs()));
    for &y in &ys {
        if let Some(x) = best_x(y, margin) {
            return Bounds { x, y, width, height };
        }
    }
    ys.extend([min_y, max_y]);
    ys.extend(obstacles.iter()
        .flat_map(|o| [o.y + o.height, o.y - height])
        .filter(|&cy| cy >= min_y && cy <= max_y));
    ys[1..].sort_by(|a, b| (a - base_y).abs().total_cmp(&(b - base_y).abs()));
    for &y in &ys {
        if let Some(x) = best_x(y, 0.) {
            return Bounds { x, y, width, height };
        }
    }
    let mut xs = vec![ideal_x, min_x, max_x];
    for o in obstacles {
        xs.extend([(o.x - width).clamp(min_x, max_x), (o.x + o.width).clamp(min_x, max_x)]);
    }
    let score = |b: Bounds| {
        let overlap: f32 = obstacles.iter().filter_map(|o| b.intersection(*o)).map(|i| i.width * i.height).sum();
        (overlap, (b.x - ideal_x).powi(2) + (b.y - base_y).powi(2))
    };
    xs.into_iter().flat_map(|x| ys.iter().map(move |&y| Bounds { x, y, width, height }))
        .min_by(|a, b| { let (oa, da) = score(*a); let (ob, db) = score(*b); oa.total_cmp(&ob).then_with(|| da.total_cmp(&db)) })
        .unwrap_or(Bounds { x: ideal_x, y: base_y, width, height })
}

fn bar_has_upper_row(bar: &CanvasBarView) -> bool {
    bar.items.iter().any(|item| item.setting.as_ref().is_some_and(|s| s.row == CanvasBarRow::Upper))
}

fn corner_edge_area(resolved: &ResolvedLayout, position: SettingsBarPosition) -> Option<(Bounds, &[Bounds])> {
    if resolved.phone.is_some() || position.horizontal() == 1 {
        return None;
    }
    let work = resolved.work_area;
    let edge = if position.is_top() { crate::Edge::Top } else { crate::Edge::Bottom };
    let bottom_anchor = if resolved.status.height > 0. {
        (work.y + work.height).max(resolved.status.y + resolved.status.height)
    } else {
        work.y + work.height
    };
    let strip = resolved.compact_edges.iter().find(|s| {
        s.edge == edge && if position.is_top() {
            ((s.band.y + s.band.height) - work.y).abs() <= 0.5
        } else {
            (s.band.y - bottom_anchor).abs() <= 0.5
        }
    })?;
    let y = if position.is_top() { strip.band.y } else { work.y };
    let bottom = if position.is_top() { work.y + work.height } else { strip.band.y + strip.band.height };
    Some((Bounds { x: work.x, y, width: work.width, height: (bottom - y).max(0.) }, strip.toolbars.as_slice()))
}

fn place_settings_bar_corner(
    edge_area: Bounds, obstacles: &[Bounds], edge_toolbars: &[Bounds], status: Option<Bounds>, size: [f32; 2], two_row: bool, position: SettingsBarPosition,
) -> Option<Bounds> {
    let m = CANVAS_BAR_MARGIN;
    let [width, height] = [size[0].min(edge_area.width - 2. * m).max(0.), size[1]];
    let (min_x, max_x) = (edge_area.x + m, (edge_area.x + edge_area.width - m - width).max(edge_area.x + m));
    let (min_y, max_y) = (edge_area.y + m, (edge_area.y + edge_area.height - m - height).max(edge_area.y + m));
    let x = if position.horizontal() == 0 { min_x } else { max_x };
    let y = if position.is_top() { min_y } else if two_row { (max_y + TWO_ROW_OUTER_PADDING).min(edge_area.y + edge_area.height - height).max(min_y) } else { max_y };
    let candidate = Bounds { x, y, width, height };
    let pad = (m - 0.01).max(0.);
    obstacles.iter().chain(edge_toolbars).chain(status.as_ref()).all(|o| {
        candidate.intersection(Bounds { x: o.x - pad, y: o.y - pad, width: o.width + 2. * pad, height: o.height + 2. * pad }).is_none()
    }).then_some(candidate)
}

fn place_settings_bar_in(resolved: &ResolvedLayout, obstacles: &[Bounds], size: [f32; 2], two_row: bool, position: SettingsBarPosition) -> Bounds {
    let status = canvas_info_pill_trailing_status_obstacle(resolved, position);
    if let Some((edge_area, toolbars)) = corner_edge_area(resolved, position)
        && let Some(corner) = place_settings_bar_corner(edge_area, obstacles, toolbars, status, size, two_row, position)
    {
        return corner;
    }
    let area = if position.is_top() { resolved.work_area } else { settings_bar_area(resolved) };
    place_settings_bar_rect(area, obstacles, size, two_row, position)
}

pub fn settings_bar_slot_area(resolved: &ResolvedLayout) -> Bounds {
    let mut area = settings_bar_area(resolved);
    if let Some((top, _)) = corner_edge_area(resolved, SettingsBarPosition::TopLeft) {
        let bottom = area.y + area.height;
        area.y = area.y.min(top.y);
        area.height = (bottom - area.y).max(0.);
    }
    if let Some((bottom, _)) = corner_edge_area(resolved, SettingsBarPosition::BottomLeft) {
        area.height = ((bottom.y + bottom.height) - area.y).max(area.height);
    }
    area
}

pub fn place_settings_bar_box(size: [f32; 2], resolved: &ResolvedLayout) -> Bounds {
    let position = if resolved.phone.is_some() { SettingsBarPosition::BottomCenter } else { resolved.settings_bar_position };
    let obstacles = super::floating_obstacles(resolved);
    place_settings_bar_in(resolved, &obstacles, size, false, position)
}

pub fn place_settings_bar_at(bar: &CanvasBarView, measure: &CanvasBarMeasure, resolved: &ResolvedLayout, position: SettingsBarPosition) -> (CanvasBarLayout, SettingsBarFit) {
    let position = if resolved.phone.is_some() { SettingsBarPosition::BottomCenter } else { position };
    let fit = fit_settings_bar_in(bar, measure, resolved.work_area.width - 2. * CANVAS_BAR_MARGIN, resolved.phone.is_some());
    let obstacles = super::floating_obstacles(resolved);
    let bounds = place_settings_bar_in(resolved, &obstacles, fit.size, bar_has_upper_row(bar), position);
    (CanvasBarLayout { bounds, items: fit.items.len(), side: CanvasBarSide::BottomEdge }, fit)
}

pub fn place_settings_bar(bar: &CanvasBarView, measure: &CanvasBarMeasure, resolved: &ResolvedLayout) -> (CanvasBarLayout, SettingsBarFit) {
    place_settings_bar_at(bar, measure, resolved, resolved.settings_bar_position)
}

pub fn nearest_settings_bar_position(bar: &CanvasBarView, measure: &CanvasBarMeasure, resolved: &ResolvedLayout, center: [f32; 2]) -> (SettingsBarPosition, Bounds) {
    let fit = fit_settings_bar_in(bar, measure, resolved.work_area.width - 2. * CANVAS_BAR_MARGIN, resolved.phone.is_some());
    let obstacles = super::floating_obstacles(resolved);
    let two_row = bar_has_upper_row(bar);
    SettingsBarPosition::ALL.into_iter().map(|pos| {
        let b = place_settings_bar_in(resolved, &obstacles, fit.size, two_row, pos);
        ((pos, b), (b.x + b.width * 0.5 - center[0]).hypot(b.y + b.height * 0.5 - center[1]))
    }).min_by(|a, b| a.1.total_cmp(&b.1))
        .map_or_else(|| (SettingsBarPosition::BottomCenter, place_settings_bar_in(resolved, &obstacles, fit.size, two_row, SettingsBarPosition::BottomCenter)), |(slot, _)| slot)
}

impl CanvasBarItem {
    pub fn setting_id(&self) -> Option<&str> {
        self.setting.as_ref().map(|s| s.id.as_str())
    }

    pub(crate) fn accepts_action(&self, action: &UiAction) -> bool {
        let action = match action {
            UiAction::ToolbarEdit { action, .. } => action.as_ref(),
            other => other,
        };
        fn inner_effect(action: &UiAction) -> Option<&EffectAction> {
            match action {
                UiAction::Effect { action: EffectAction::Gesture { action, .. } } => Some(action.as_ref()),
                UiAction::Effect { action } => Some(action),
                _ => None,
            }
        }
        self.action_state(action).is_some_and(|state| state.enabled) || match &self.option {
            ToolOption::Numeric(field) => matches!(
                action,
                UiAction::SetToolSetting { id, .. }
                    | UiAction::StepToolSetting { id, .. }
                    | UiAction::ResetToolSetting { id }
                    | UiAction::ToolSettingContact { id, .. }
                    if id == field.id
            ),
            ToolOption::Range { bounds, .. } => matches!(
                action,
                UiAction::SetToolSetting { id, .. }
                    | UiAction::StepToolSetting { id, .. }
                    | UiAction::ResetToolSetting { id }
                    | UiAction::ToolSettingContact { id, .. }
                    if id == bounds[0].id || id == bounds[1].id
            ),
            ToolOption::Gradient(control) => !control.disabled && matches!(
                inner_effect(action),
                Some(EffectAction::Gradient { target, .. }) if control.gradient.as_ref().is_some_and(|g| &g.destination == target)
            ),
            ToolOption::Property { layer, trial_serial, control, .. } if !control.disabled => match action {
                UiAction::PropertyColorMenu { target } => matches!(control.kind, PropertyKind::Color { .. })
                    && target.layer == *layer
                    && target.key == control.key
                    && target.trial_serial == *trial_serial,
                UiAction::PaperPicker { action: crate::PaperPickerAction::Open { layer: l } } => {
                    control.paper.is_some() && l == layer
                }
                UiAction::CurveEditor { target: crate::CurveEditorTarget::Effect { layer: l, key }, .. } => {
                    matches!(control.kind, PropertyKind::Curve) && l == layer && key == &control.key
                }
                _ => matches!(
                    inner_effect(action),
                    Some(
                        EffectAction::Set { layer: l, key, .. }
                            | EffectAction::Number { layer: l, key, .. }
                            | EffectAction::Reset { layer: l, key }
                            | EffectAction::UseCurrentColor { layer: l, key }
                            | EffectAction::CurvePoint { layer: l, key, .. }
                            | EffectAction::CurveSelectPoint { layer: l, key, .. }
                            | EffectAction::CurveNumber { layer: l, key, .. }
                            | EffectAction::CurveRemoveAt { layer: l, key, .. }
                            | EffectAction::CurveContact { layer: l, key, .. }
                            | EffectAction::CurveKey { layer: l, key, .. }
                    ) if l == layer && key == &control.key
                ),
            },
            ToolOption::Levels(model) => matches!(
                inner_effect(action),
                Some(
                    EffectAction::Set { layer: l, key, .. }
                        | EffectAction::Number { layer: l, key, .. }
                        | EffectAction::Reset { layer: l, key }
                ) if *l == model.layer && model.markers().iter().any(|m| m.enabled && m.key == *key)
            ),
            _ => false,
        }
    }
}

const TOOL_BAR_SCHEMAS: &[(&str, &[(&str, bool)])] = &[
    ("fill", &[
        ("selection-source", true), ("close-gaps", true), ("tolerance", true),
        ("opacity", false), ("fill-scope", false), ("region-edges", false),
        ("edge_offset", false), ("smooth_region_edges", false), ("grain_depth", false),
        ("reference-layers", false), ("stop_at_colors", false),
    ]),
    ("lasso_fill", &[("opacity", true), ("grain_depth", false)]),
    ("enclose_fill", &[
        ("selection-source", true), ("fill-areas", true), ("close-gaps", true),
        ("tolerance", false), ("opacity", false), ("region-edges", false),
        ("edge_offset", false), ("smooth_region_edges", false), ("grain_depth", false),
        ("reference-layers", false),
    ]),
    ("paint_unfilled", &[
        ("unfilled_size", true), ("close-gaps", true), ("selection-source", false),
        ("fill-areas", false), ("tolerance", false), ("opacity", false),
        ("region-edges", false), ("edge_offset", false), ("smooth_region_edges", false),
        ("grain_depth", false), ("reference-layers", false),
    ]),
    ("gradient", &[
        ("gradient", true), ("gradient-reverse", true), ("opacity", true),
        ("gradient-interpolation", false), ("gradient-remove-stop", false), ("gradient-reset", false),
        ("grain_depth", false),
    ]),
    ("figure/line", &[("size", true), ("opacity", true)]),
    ("figure/rectangle", &[
        ("figure-mode", true), ("size", true), ("figure_corner_radius", true), ("opacity", false),
    ]),
    ("figure/ellipse", &[("figure-mode", true), ("size", true), ("opacity", false)]),
    ("figure/path", &[("figure-mode", true), ("size", true), ("opacity", false)]),
    ("figure/polygon", &[
        ("figure-mode", true), ("size", true), ("figure_corners", true), ("opacity", false),
    ]),
    ("figure/star", &[
        ("figure-mode", true), ("size", true), ("figure_points", true),
        ("figure_inner_radius", false), ("opacity", false),
    ]),
    ("ruler", &[("show_rulers", true), ("snap_rulers", true), ("delete_ruler", true)]),
    ("move", &[("move_leave_copy", true), ("transform_snapping", true)]),
    ("zoom", &[("zoom-click", true), ("zoom-drag", true), ("center_zoom_clicks", false)]),
    ("vector_eraser", &[("vector-eraser-mode", true)]),
    ("select/lasso", &[
        ("selection-mode", true),
        ("selection_feather", false),
        ("selection_antialias", false),
    ]),
    ("select/rectangle", &[
        ("selection-mode", true),
        ("selection_feather", false),
        ("selection_antialias", false),
        ("selection_fixed_ratio", false),
        ("selection_fixed_size", false),
        ("selection_from_center", false),
        ("selection_ratio_width", false),
        ("selection_ratio_height", false),
        ("selection_width", false),
        ("selection_height", false),
    ]),
    ("select/ellipse", &[
        ("selection-mode", true),
        ("selection_feather", false),
        ("selection_antialias", false),
        ("selection_fixed_ratio", false),
        ("selection_fixed_size", false),
        ("selection_from_center", false),
        ("selection_ratio_width", false),
        ("selection_ratio_height", false),
        ("selection_width", false),
        ("selection_height", false),
    ]),
    ("select/polygon", &[
        ("selection-mode", true),
        ("selection_feather", false),
        ("selection_antialias", false),
        ("selection_constrain_angles", false),
    ]),
    ("select/auto", &[
        ("selection-mode", true),
        ("tolerance", true),
        ("close-gaps", true),
        ("selection-source", false),
        ("selection_feather", false),
        ("selection_antialias", false),
        ("region-edges", false),
        ("edge_offset", false),
        ("reference-layers", false),
        ("stop_at_colors", false),
    ]),
    ("select/color", &[
        ("selection-mode", true),
        ("tolerance", true),
        ("selection-source", false),
        ("selection_feather", false),
        ("selection_antialias", false),
        ("region-edges", false),
        ("edge_offset", false),
        ("reference-layers", false),
        ("stop_at_colors", false),
    ]),
    ("select/tonal", &[
        ("selection-mode", true),
        ("tonal-tones", true),
        ("tonal_softness", true),
        ("tonal", false),
        ("selection_feather", false),
    ]),
    ("select/brush", &[
        ("selection-mode", true),
        ("selection_brush_size", true),
        ("selection_brush_hardness", true),
        ("selection_brush_opacity", false),
        ("selection_brush_pressure", false),
    ]),
];

pub(crate) fn brush_bar_key_id(key: &str) -> Option<u32> {
    let raw = key.strip_prefix("brush/")?;
    let id = raw.parse::<u32>().ok()?;
    (raw == id.to_string() && crate::tools::is_valid_brush_id(id)).then_some(id)
}

pub fn is_settings_bar_key(key: &str) -> bool {
    TOOL_BAR_SCHEMAS.iter().any(|(name, _)| *name == key)
        || key.strip_prefix("filter/").is_some_and(|program| !program.is_empty())
        || brush_bar_key_id(key).is_some()
}

pub fn resolve_bar_entries(saved: Option<&[BarEntry]>, defaults: &[(&str, bool)]) -> Vec<BarEntry> {
    let mut out = Vec::with_capacity(defaults.len());
    for entry in saved.unwrap_or(&[]) {
        if defaults.iter().any(|(id, _)| *id == entry.id) && !out.iter().any(|e: &BarEntry| e.id == entry.id) {
            out.push(entry.clone());
        }
    }
    for &(id, visible) in defaults {
        if !out.iter().any(|e| e.id == id) {
            out.push(BarEntry { id: id.into(), visible });
        }
    }
    out
}

fn schema_defaults(key: &str) -> Option<&'static [(&'static str, bool)]> {
    TOOL_BAR_SCHEMAS.iter().find_map(|&(name, defaults)| (name == key).then_some(defaults))
}

fn command_setting_id(command: CommandId) -> Option<&'static str> {
    Some(match command {
        CommandId::SmoothRegionEdges => "smooth_region_edges",
        CommandId::StopAtColors => "stop_at_colors",
        CommandId::ShowRulers => "show_rulers",
        CommandId::SnapRulers => "snap_rulers",
        CommandId::DeleteRuler => "delete_ruler",
        CommandId::SelectionAntialias => "selection_antialias",
        CommandId::SelectionFixedRatio => "selection_fixed_ratio",
        CommandId::SelectionFixedSize => "selection_fixed_size",
        CommandId::SelectionFromCenter => "selection_from_center",
        CommandId::SelectionConstrainAngles => "selection_constrain_angles",
        CommandId::SelectionBrushPressure => "selection_brush_pressure",
        CommandId::MoveLeaveCopy => "move_leave_copy",
        CommandId::TransformSnapping => "transform_snapping",
        CommandId::CenterZoomClicks => "center_zoom_clicks",
        CommandId::EditLastStroke => "edit_last_stroke",
        CommandId::ResetBrush => "reset_brush",
        CommandId::LiquifyAdjust => "liquify_adjust",
        CommandId::LiquifyReset => "liquify_reset",
        CommandId::CloneAligned => "clone_aligned",
        CommandId::CloneFlipHorizontal => "clone_flip_horizontal",
        CommandId::CloneFlipVertical => "clone_flip_vertical",
        CommandId::CloneResetOffset => "clone_reset_offset",
        CommandId::CloneSourceArm => "clone_source_arm",
        _ => return None,
    })
}

pub fn option_setting_id(option: &ToolOption) -> Option<&'static str> {
    match option {
        ToolOption::Numeric(field) => Some(field.id),
        ToolOption::Range { id, .. } | ToolOption::Choice { id, .. } | ToolOption::Checklist { id, .. } => Some(*id),
        ToolOption::Gradient(_) => Some("gradient"),
        ToolOption::Action { state, .. } => command_setting_id(state.id),
        ToolOption::Property { .. } | ToolOption::Levels { .. } => None,
    }
}

pub fn setting_face(id: &str, option: &ToolOption) -> CanvasBarFace {
    match id {
        "selection-source" => CanvasBarFace::ChoiceIcon,
        "close-gaps" => CanvasBarFace::Toggle,
        "fill-areas" | "region-edges" | "fill-scope" | "gradient-interpolation" => CanvasBarFace::ChoiceWord,
        "figure-mode" | "vector-eraser-mode" | "selection-mode" => CanvasBarFace::ChoiceMode,
        "tonal-tones" => CanvasBarFace::ToneStrip,
        "size" | "unfilled_size" | "figure_corner_radius" | "opacity" | "selection_brush_size" | "selection_brush_opacity" => {
            CanvasBarFace::ScalarGlyph
        }
        "figure_corners" | "figure_points" => CanvasBarFace::Count,
        _ => match option {
            ToolOption::Numeric(_) | ToolOption::Range { .. } => CanvasBarFace::ScalarName,
            ToolOption::Gradient(_) => CanvasBarFace::GradientStrip,
            ToolOption::Checklist { .. } => CanvasBarFace::Checklist,
            ToolOption::Action { checkable: true, .. } => CanvasBarFace::Toggle,
            ToolOption::Action { checkable: false, .. } => CanvasBarFace::Action,
            ToolOption::Choice { segmented: true, .. } => CanvasBarFace::ChoiceMode,
            ToolOption::Choice { segmented: false, .. } => CanvasBarFace::ChoiceWord,
            ToolOption::Property { .. } | ToolOption::Levels { .. } => CanvasBarFace::ScalarName,
        },
    }
}

pub fn tool_option_face(option: &ToolOption) -> CanvasBarFace {
    setting_face(option_setting_id(option).unwrap_or(""), option)
}

pub fn tool_option_icon(id: &str, option: &ToolOption) -> Option<&'static str> {
    match option {
        ToolOption::Action { state, .. } => state.resolved_icon(),
        ToolOption::Choice { items, .. } => {
            if id == "close-gaps" {
                Some("close-gap")
            } else if id == "tonal-tones" {
                items.iter().find(|c| c.selected && !c.icon.is_empty()).map(|c| c.icon).or(Some("tonal-select"))
            } else {
                items.iter().find(|c| c.selected && !c.icon.is_empty())
                    .or_else(|| items.iter().find(|c| !c.icon.is_empty()))
                    .map(|c| c.icon)
            }
        }
        ToolOption::Numeric(field) => Some(tool_setting_icon(field.id)),
        ToolOption::Range { bounds, .. } => Some(tool_setting_icon(bounds[0].id)),
        ToolOption::Checklist { .. } => Some("reference"),
        ToolOption::Gradient(_) | ToolOption::Property { .. } | ToolOption::Levels { .. } => None,
    }
}

pub fn format_bar_count(id: &str, value: f32, localizer: &Localizer) -> Option<String> {
    let msg = match id {
        "figure_corners" => MessageId::TOOL_CONTROL_CORNERS_COUNT,
        "figure_points" => MessageId::TOOL_CONTROL_POINTS_COUNT,
        _ => return None,
    };
    let mut args = fluent_bundle::FluentArgs::new();
    args.set("count", value.round().max(0.0) as i64);
    Some(localizer.format(msg, &args))
}

fn color_mix_icon(space: layer_core::ColorMixSpace) -> &'static str {
    match space {
        layer_core::ColorMixSpace::Oklab => "color-mix-oklab",
        layer_core::ColorMixSpace::LinearRgb | layer_core::ColorMixSpace::Paint => "color-mix-linear",
        layer_core::ColorMixSpace::Classic => "color-mix-classic",
    }
}

fn bar_set_item(
    label: std::sync::Arc<str>,
    icon: &'static str,
    action: UiAction,
    selected: bool,
    enabled: bool,
    tooltip: Option<std::sync::Arc<str>>,
) -> ToolSetItem {
    ToolSetItem {
        label, icon, action, tap_action: None, selected, enabled,
        disabled_reason: None, tooltip, preview: None, changed: false,
    }
}

fn bar_choice_option(
    id: &'static str,
    label: std::sync::Arc<str>,
    segmented: bool,
    labeled: bool,
    items: Vec<ToolSetItem>,
) -> ToolOption {
    ToolOption::Choice {
        id, label, segmented, labeled, columns: None, beside: None, before: None, heading: None, items,
    }
}

fn bar_action_item(
    id: &'static str,
    label: std::sync::Arc<str>,
    icon: &'static str,
    action: UiAction,
    enabled: bool,
    accent: bool,
) -> CanvasBarItem {
    let mut item = CanvasBarItem::from_item(
        id, bar_set_item(label, icon, action, false, enabled, None), true, accent,
    ).with_setting(id, CanvasBarFace::Action, CanvasBarRow::Bottom);
    item.icon = Some(icon);
    item
}

fn gradient_sub_item(control: Option<&PropertyControl>, id: &str, localizer: &Localizer) -> Option<CanvasBarItem> {
    let control = control?;
    let (layer_core::EffectValue::Gradient(gradient), Some(g)) = (&control.value, control.gradient.as_ref()) else {
        return None;
    };
    let enabled = !control.disabled;
    let action_item = |setting_id: &'static str, label: std::sync::Arc<str>, icon: &'static str, edit: GradientEdit| {
        bar_action_item(setting_id, label, icon, g.destination.edit_action(edit, None), enabled, false)
    };
    match id {
        "gradient-reverse" => Some(action_item("gradient-reverse", g.reverse_label.as_str().into(), "swap-sides", GradientEdit::Reverse)),
        "gradient-interpolation" => {
            let items: Vec<_> = g.interpolations.iter().map(|(space, text)| {
                bar_set_item(
                    text.as_str().into(), color_mix_icon(*space),
                    g.destination.edit_action(GradientEdit::Interpolation { value: *space }, None),
                    gradient.interpolation == *space, enabled, None,
                )
            }).collect();
            let icon = Some(color_mix_icon(gradient.interpolation));
            let label: std::sync::Arc<str> = g.interpolation_label.as_str().into();
            let option = bar_choice_option("gradient-interpolation", label.clone(), false, true, items);
            Some(
                CanvasBarItem { icon, ..CanvasBarItem::plain(option, label) }
                    .with_setting("gradient-interpolation", CanvasBarFace::ChoiceWord, CanvasBarRow::Bottom),
            )
        }
        "gradient-remove-stop" => GradientTrack::movable_stop(g.selected, gradient.stops.len()).then(|| {
            action_item("gradient-remove-stop", localizer.text(MessageId::NATIVE_COLOR_REMOVE_STOP), "minus", GradientEdit::remove_stop(g.selected))
        }),
        "gradient-reset" => Some(action_item("gradient-reset", localizer.text(MessageId::NATIVE_COLOR_RESET_GRADIENT), "reset", GradientEdit::Reset)),
        _ => None,
    }
}

fn bind_setting_item(options: &mut Vec<ToolOption>, id: &str, localizer: &Localizer) -> Option<CanvasBarItem> {
    if matches!(id, "gradient-reverse" | "gradient-interpolation" | "gradient-remove-stop" | "gradient-reset") {
        let control = options.iter().find_map(|o| match o { ToolOption::Gradient(c) => Some(c.as_ref()), _ => None });
        return gradient_sub_item(control, id, localizer);
    }
    let index = options.iter().position(|option| option_setting_id(option) == Some(id))?;
    let mut option = if matches!(options[index], ToolOption::Gradient(_)) {
        options[index].clone()
    } else {
        options.swap_remove(index)
    };
    let face = setting_face(id, &option);
    let icon = tool_option_icon(id, &option);
    let (icon, icon_only, label) = match &mut option {
        ToolOption::Action { state, .. } => {
            let label = if state.icon.is_some() { "".into() } else { short_label(state.id, localizer) };
            (state.icon, state.icon.is_some(), label)
        }
        ToolOption::Choice { label, segmented, .. } => {
            if matches!(face, CanvasBarFace::ChoiceIcon | CanvasBarFace::ChoiceWord | CanvasBarFace::Toggle) {
                *segmented = false;
            }
            let icon_only = matches!(
                face,
                CanvasBarFace::ChoiceIcon | CanvasBarFace::ChoiceMode | CanvasBarFace::ToneStrip | CanvasBarFace::Toggle
            );
            (icon, icon_only, label.clone())
        }
        ToolOption::Numeric(field) => (icon, false, field.label.clone()),
        ToolOption::Range { label, .. } | ToolOption::Checklist { label, .. } => (icon, false, label.clone()),
        ToolOption::Gradient(control) => (Some("gradient"), false, control.label.as_str().into()),
        ToolOption::Property { .. } | ToolOption::Levels { .. } => unreachable!("tool settings never bind filter properties"),
    };
    Some(CanvasBarItem { icon, icon_only, ..CanvasBarItem::plain(option, label) }.with_setting(id, face, CanvasBarRow::Bottom))
}

impl UiState {
    pub fn settings_bar_key(&self) -> Option<&'static str> {
        Some(match self.layer_tools.tool {
            LayerCanvasTool::Region { fill: true, .. } => "fill",
            LayerCanvasTool::LassoFill => "lasso_fill",
            LayerCanvasTool::EncloseFill { .. } => "enclose_fill",
            LayerCanvasTool::PaintUnfilled { .. } => "paint_unfilled",
            LayerCanvasTool::Gradient { .. } => "gradient",
            LayerCanvasTool::Figure { shape: FigureShape::Line, .. } => "figure/line",
            LayerCanvasTool::Figure { shape: FigureShape::Rectangle, .. } => "figure/rectangle",
            LayerCanvasTool::Figure { shape: FigureShape::Ellipse, .. } => "figure/ellipse",
            LayerCanvasTool::Figure { shape: FigureShape::Path, .. } => "figure/path",
            LayerCanvasTool::Figure { shape: FigureShape::Polygon, .. } => "figure/polygon",
            LayerCanvasTool::Figure { shape: FigureShape::Star, .. } => "figure/star",
            LayerCanvasTool::Ruler { .. } => "ruler",
            LayerCanvasTool::Move => "move",
            LayerCanvasTool::Zoom => "zoom",
            tool if tool.selection_tool().is_some() => match tool.selection_tool().unwrap() {
                SelectionTool::Lasso => "select/lasso",
                SelectionTool::Rectangle => "select/rectangle",
                SelectionTool::Ellipse => "select/ellipse",
                SelectionTool::Polygon => "select/polygon",
                SelectionTool::Wand => "select/auto",
                SelectionTool::Color => "select/color",
                SelectionTool::Tonal => "select/tonal",
                SelectionTool::Brush => "select/brush",
            },
            LayerCanvasTool::Paint if self.tool_set.subtools.iter().any(|item| matches!(
                item.action,
                UiAction::Invoke {
                    command: CommandId::EraseTouchedPart | CommandId::EraseWholePaths | CommandId::EraseToIntersection
                }
            )) => "vector_eraser",
            _ => return None,
        })
    }

    pub(crate) fn settings_bar_title(&self, key: &str) -> String {
        if key == "vector_eraser" {
            return CommandId::Eraser.localized_label(&self.localization).to_string();
        }
        if key == "zoom" {
            return CommandId::Zoom.localized_label(&self.localization).to_string();
        }
        ToolVariant::active(self)
            .map(|variant| variant.label_in(self))
            .unwrap_or_else(|| self.localization.text(MessageId::WORKSPACE_PANEL_TOOL_SETTINGS).to_string())
    }

    pub fn settings_bar_items(&self) -> Option<(&'static str, Vec<SettingsBarEntry>)> {
        let key = self.settings_bar_key()?;
        let defaults = schema_defaults(key)?;
        let mut options = self.tool_setting_options();
        let saved = self.workspace.layout.bar_settings.get(key).map(Vec::as_slice);
        let entries = resolve_bar_entries(saved, defaults)
            .into_iter()
            .map(|entry| {
                let item = bind_setting_item(&mut options, &entry.id, &self.localization);
                SettingsBarEntry { id: entry.id, visible: entry.visible, item }
            })
            .collect();
        Some((key, entries))
    }
}

pub(super) struct SettingsBarSource {
    pub key: String,
    pub label: String,
    pub items: Vec<CanvasBarItem>,
    pub entries: Vec<SettingsBarEntry>,
    pub completion: Vec<CanvasBarItem>,
}

fn filter_param_icon(key: &str, kind: &layer_core::EffectParameterKind, dimension: layer_core::authored::Dimension) -> &'static str {
    if matches!(key, "angle" | "light") || dimension == layer_core::authored::Dimension::Angle {
        return "angle";
    }
    match key {
        "size" | "cell_size" | "spacing" => "size",
        "width" | "radius" | "sigma" | "distance" | "wavelength" | "feather" => "width",
        "opacity" | "density" | "amount" | "strength" | "intensity" | "relief" | "through_paint" => "opacity",
        "center_x" => "position-x",
        "center_y" => "position-y",
        "scale" => "scale",
        "spread" => "spread",
        "stretch" => "stretch",
        "turn" => "swirl",
        "animate" | "speed" | "time" => "animation",
        "invert" => "invert",
        "preserve_luminance" | "protect_skin" => "lock",
        "threshold" | "alpha_threshold" => "threshold",
        "exposure" | "hdr_stops" => "exposure",
        "gamma" => "tone",
        "offset" | "brightness" | "contrast" => "brightness_contrast",
        "shadows" | "black" | "output_black" => "tonal-shadows",
        "highlights" | "white" | "output_white" => "tonal-highlights",
        "balance" => "color_balance",
        "vibrance" | "saturation" => "vibrance",
        "hue" => "hue_saturation",
        "lightness" => "blend-lightness",
        "colorize" | "tint" | "monochrome" => "color",
        "temperature" => "white-balance",
        "texture" => "paper",
        "style" => "gradient",
        _ if key.ends_with("_hue") => "hue_saturation",
        _ if key.ends_with("_saturation") => "vibrance",
        _ if key.ends_with("_lightness") => "blend-lightness",
        _ if key.ends_with("_black") => "tonal-shadows",
        _ if key.ends_with("_white") => "tonal-highlights",
        _ if key.ends_with("_gamma") => "tone",
        _ if key.ends_with("_center") | key.ends_with("_width") | key.ends_with("_feather") => "angle",
        _ if key.ends_with("_red") | key.ends_with("_green") | key.ends_with("_blue")
            | key.ends_with("_cyan") | key.ends_with("_magenta") | key.ends_with("_yellow")
            | key.ends_with("_constant") => "color-channel",
        _ => match kind {
            layer_core::EffectParameterKind::Color => "color",
            layer_core::EffectParameterKind::Gradient => "gradient",
            layer_core::EffectParameterKind::Curve => "curves",
            _ => "settings",
        },
    }
}

fn filter_action_spec(action: &EffectAction) -> Option<(&'static str, &'static str)> {
    use layer_core::levels::CalibrationRole;
    Some(match action {
        EffectAction::Calibrate { role: CalibrationRole::Black, .. } => ("filter-action-calibrate-black", "eyedropper"),
        EffectAction::Calibrate { role: CalibrationRole::Gray, .. } => ("filter-action-calibrate-gray", "eyedropper"),
        EffectAction::Calibrate { role: CalibrationRole::White, .. } => ("filter-action-calibrate-white", "eyedropper"),
        EffectAction::AutoLevels { .. } => ("filter-action-auto-levels", "levels"),
        EffectAction::TargetCurve { .. } => ("filter-action-target-curve", "cursor-sight"),
        EffectAction::ImportLookup { .. } => ("filter-action-import-lookup", "folder-open"),
        _ => return None,
    })
}

fn filter_color_track(program_id: &str, role: &str) -> Option<(ColorTrackKind, CanvasBarRow)> {
    use ColorTrackKind as K;
    use CanvasBarRow::{Bottom, Upper};
    Some(match (program_id, role) {
        ("hue_saturation", "hue" | "colorize_hue") => (K::Hue, Upper),
        ("hue_saturation", "saturation" | "colorize_saturation") => (K::Saturation, Upper),
        ("hue_saturation", "lightness") => (K::Lightness, Upper),
        ("color_balance", "red") => (K::CyanRed, Upper),
        ("color_balance", "green") => (K::MagentaGreen, Upper),
        ("color_balance", "blue") => (K::YellowBlue, Upper),
        ("selective_color", "cyan") => (K::Cyan, Upper),
        ("selective_color", "magenta") => (K::Magenta, Upper),
        ("selective_color", "yellow") => (K::Yellow, Upper),
        ("selective_color", "black") => (K::Black, Upper),
        ("channel_mixer", "red") => (K::Red, Upper),
        ("channel_mixer", "green") => (K::Green, Upper),
        ("channel_mixer", "blue") => (K::Blue, Upper),
        ("channel_mixer", "constant") => (K::Constant, Upper),
        ("white_balance", "temperature") => (K::Temperature, Bottom),
        ("white_balance", "tint") => (K::Tint, Bottom),
        ("black_white", k) if super::filter_trial::BW_CHANNEL_KEYS.contains(&k) => (K::Lightness, Bottom),
        _ => return None,
    })
}

fn page_role<'a>(page: Option<&str>, key: &'a str) -> &'a str {
    match page {
        Some(p) if p != "rgb" => key.strip_prefix(p).and_then(|rest| rest.strip_prefix('_')).unwrap_or(key),
        _ => key,
    }
}

fn is_spatial_hidden(program_id: &str, key: &str) -> bool {
    match program_id {
        "vignette" | "ripple" => matches!(key, "center_x" | "center_y"),
        "swirl" => matches!(key, "turn" | "center_x" | "center_y"),
        "kaleidoscope" => matches!(key, "angle" | "center_x" | "center_y"),
        "gradient_fill" => matches!(key, "angle" | "scale" | "center_x" | "center_y"),
        _ => false,
    }
}

fn filter_page_choice_icon(program_id: &str, page_id: &str) -> &'static str {
    match (program_id, page_id) {
        ("color_balance", "shadows") => "tonal-shadows",
        ("color_balance", "midtones") => "tonal-midtones",
        ("color_balance", "highlights") => "tonal-highlights",
        ("hue_saturation", "rgb") => "color-circle",
        ("levels" | "curves", "rgb") => "tone",
        _ => "color-channel",
    }
}

fn filter_page_dot_role(program_id: &str, page_id: &str) -> ColorDotRole {
    match (program_id, page_id) {
        ("hue_saturation", "rgb") => ColorDotRole::Spectrum,
        ("levels" | "curves", "rgb") => ColorDotRole::Tone,
        (_, "reds" | "red") => ColorDotRole::Red,
        (_, "yellows") => ColorDotRole::Yellow,
        (_, "greens" | "green") => ColorDotRole::Green,
        (_, "cyans") => ColorDotRole::Cyan,
        (_, "blues" | "blue") => ColorDotRole::Blue,
        (_, "magentas") => ColorDotRole::Magenta,
        (_, "whites") => ColorDotRole::White,
        (_, "blacks") => ColorDotRole::Black,
        _ => ColorDotRole::Neutral,
    }
}

fn levels_marker_from_control(control: &PropertyControl, fallback_bounds: [f32; 2], enabled: bool) -> LevelsMarker {
    let value = match control.value {
        layer_core::EffectValue::Number(v) => v,
        _ => fallback_bounds[0],
    };
    let [min, max] = match &control.kind {
        PropertyKind::Number { numeric } => [numeric.min as f32, numeric.max as f32],
        _ => fallback_bounds,
    };
    LevelsMarker {
        key: control.key.clone(),
        label: control.label.clone(),
        value,
        min,
        max,
        enabled: enabled && !control.disabled,
    }
}

struct FilterParamMeta<'a> {
    key: &'a str,
    face: CanvasBarFace,
    row: CanvasBarRow,
    icon: &'static str,
}

pub(super) fn patch_filter_bar_values(bar: &mut CanvasBarView, controls: &[PropertyControl]) -> bool {
    let find = |key: &str| controls.iter().find(|c| c.key == key);
    let patch_option = |option: &mut ToolOption| {
        match option {
            ToolOption::Property { control, .. } if matches!(control.kind, PropertyKind::Number { .. }) => {
                let Some(live) = find(&control.key) else { return false };
                control.value = live.value.clone();
            }
            ToolOption::Levels(model) => {
                for marker in model.markers_mut() {
                    let Some(live) = find(&marker.key) else { return false };
                    if let layer_core::EffectValue::Number(v) = live.value {
                        marker.value = v;
                    }
                }
            }
            _ => {}
        }
        true
    };
    for item in &mut bar.items {
        if !patch_option(&mut item.option) {
            return false;
        }
    }
    for entry in &mut bar.entries {
        if let Some(item) = entry.item.as_mut()
            && !patch_option(&mut item.option)
        {
            return false;
        }
    }
    true
}

fn panel_row_setting_ids(panel: &crate::ToolPanelView) -> Vec<&'static str> {
    use crate::ToolPanelRow;
    let mut ids = Vec::new();
    let mut push = |id: &'static str| {
        if !ids.contains(&id) { ids.push(id); }
    };
    for row in &panel.rows {
        match row {
            ToolPanelRow::Number(n) => push(n.setting.id),
            ToolPanelRow::Range { id, .. } => push(id),
            ToolPanelRow::Option(opt, _) => match opt {
                ToolOption::Numeric(s) => push(s.id),
                ToolOption::Range { id, .. } | ToolOption::Choice { id, .. } | ToolOption::Checklist { id, .. } => push(id),
                ToolOption::Gradient(_) => push("gradient"),
                ToolOption::Action { state, .. } if state.id != CommandId::EditBrush => {
                    if let Some(id) = command_setting_id(state.id) { push(id); }
                }
                _ => {}
            },
            ToolPanelRow::Dropdown { id, .. } | ToolPanelRow::Segmented { id, .. } => push(id),
            ToolPanelRow::Check(cmd) | ToolPanelRow::Button(cmd) if cmd.command != CommandId::EditBrush => {
                if let Some(id) = command_setting_id(cmd.command) { push(id); }
            }
            ToolPanelRow::Buttons { items, .. } => {
                for cmd in items {
                    if cmd.command != CommandId::EditBrush
                        && let Some(id) = command_setting_id(cmd.command)
                    {
                        push(id);
                    }
                }
            }
            _ => {}
        }
    }
    ids
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(crate) fn brush_settings_shown_elsewhere(&self) -> bool {
        if self.halo().is_some()
            || self.panel_visible(Panel::ToolSettings)
            || self.brush_settings.as_ref().is_some_and(|s| s.page == crate::brush_library::LibraryPage::Brush)
        {
            return true;
        }
        self.state.workspace.layout.panels.iter().any(|config| {
            matches!(
                &config.content,
                PanelContent::Toolbar { tiles, .. }
                    if tiles.iter().any(|t| matches!(t.control, ToolbarControl::ToolOptions { .. }))
            ) && self.panel_visible(config.id)
        })
    }

    pub(super) fn brush_settings_bar(&self) -> Option<SettingsBarSource> {
        if self.state.layer_tools.tool != LayerCanvasTool::Paint
            || self.state.settings_bar_key().is_some()
            || self.brush_settings_shown_elsewhere()
        {
            return None;
        }
        let preset = self.state.brush.preset;
        let base = self.tools.base_id(preset);
        let key = format!("brush/{preset}");
        let loc = self.localization();
        let label = self.tools.label(preset, loc)
            .map(|name| name.to_string())
            .unwrap_or_else(|| self.state.settings_bar_title(&key));
        let ring = self.brush_ring_settings();
        let ring_ids: Vec<&'static str> = ring.iter().map(|s| s.id).collect();
        let panel = self.state.tool_settings_panel();
        let panel_ids = panel_row_setting_ids(&panel);

        let mut options = self.state.tool_setting_options();
        for setting in self.bound_brush_settings() {
            if !options.iter().any(|o| matches!(o, ToolOption::Numeric(f) if f.id == setting.id)) {
                options.push(ToolOption::Numeric(setting));
            }
        }

        let mut defaults: Vec<(&str, bool)> = panel_ids.iter().map(|&id| (id, ring_ids.contains(&id))).collect();
        for &id in &ring_ids {
            if !defaults.iter().any(|(d, _)| *d == id) {
                defaults.push((id, true));
            }
        }
        let saved = self.state.workspace.layout.bar_settings.get(&key)
            .or_else(|| (base != preset).then(|| self.state.workspace.layout.bar_settings.get(&format!("brush/{base}"))).flatten())
            .map(Vec::as_slice);
        if let Some(saved_entries) = saved {
            for entry in saved_entries {
                if !defaults.iter().any(|(d, _)| *d == entry.id)
                    && let Some(id) = options.iter().find_map(|o| match o {
                        ToolOption::Numeric(f) if f.id == entry.id => Some(f.id),
                        _ => None,
                    })
                {
                    defaults.push((id, false));
                }
            }
        }
        let entries: Vec<SettingsBarEntry> = resolve_bar_entries(saved, &defaults)
            .into_iter()
            .map(|entry| {
                let item = bind_setting_item(&mut options, &entry.id, loc);
                SettingsBarEntry { id: entry.id, visible: entry.visible, item }
            })
            .collect();
        if !entries.iter().any(|e| e.item.is_some()) {
            return None;
        }
        let items: Vec<CanvasBarItem> = if saved.is_some() {
            entries.iter().filter(|e| e.visible).filter_map(|e| e.item.clone()).collect()
        } else {
            ring_ids.iter()
                .filter_map(|&id| entries.iter().find(|e| e.id == id && e.visible).and_then(|e| e.item.clone()))
                .collect()
        };
        Some(SettingsBarSource { key, label, items, entries, completion: Vec::new() })
    }

    pub(super) fn filter_settings_bar(&self) -> Option<SettingsBarSource> {
        let trial = self.filter_trial.as_ref()?;
        #[cfg(test)]
        crate::session::test_support::FILTER_BAR_SOURCE_BUILDS.with(|count| count.set(count.get() + 1));
        let program = &trial.draft().program;
        let program_id = program.id.as_ref();
        let view = &trial.properties;
        let layer = view.layer?;
        let (epoch, serial, enabled) = (view.epoch, trial.serial, view.enabled);
        let loc = self.localization();
        let key = format!("filter/{program_id}");
        let title = view.title.clone();
        let is_six_upper = !program.pages.is_empty()
            && matches!(program_id, "hue_saturation" | "color_balance" | "selective_color" | "channel_mixer" | "levels" | "curves");
        let is_paper = layer_core::paper::is_paper(program);
        let is_lookup = matches!(program.auxiliary, Some(layer_core::EffectAuxiliary::Lut3d { .. }));

        let mut defaults: Vec<(&str, bool)> = Vec::new();
        fn add_default<'a>(defaults: &mut Vec<(&'a str, bool)>, id: &'a str, visible: bool) {
            if !defaults.iter().any(|(existing, _)| *existing == id) { defaults.push((id, visible)); }
        }
        if is_six_upper || program_id == "black_white" { add_default(&mut defaults, "filter-page", true); }
        if program_id == "levels" && is_six_upper { add_default(&mut defaults, "filter-levels", true); }
        if is_lookup { add_default(&mut defaults, "filter-resource", true); }

        let (mut visible_numbers, mut seen_choice, mut has_gradient) = (0usize, false, false);
        let mut param_meta: Vec<FilterParamMeta<'_>> = Vec::new();
        for param in program.parameters.iter() {
            let pkey = param.key.as_ref();
            if matches!(param.kind, layer_core::EffectParameterKind::Texture | layer_core::EffectParameterKind::Lut3d) {
                if is_paper && pkey == "texture" {
                    defaults.push((pkey, true));
                    param_meta.push(FilterParamMeta { key: pkey, face: CanvasBarFace::ChoiceWord, row: CanvasBarRow::Bottom, icon: "paper" });
                }
                continue;
            }
            let role = page_role(param.page.as_deref(), pkey);
            let (face, row, default_visible) = if let Some((track, row)) = filter_color_track(program_id, role)
                .filter(|&(_, r)| r == CanvasBarRow::Bottom || is_six_upper)
            {
                (CanvasBarFace::ColorTrack(track), row, true)
            } else if is_six_upper {
                match (&param.kind, program_id) {
                    (layer_core::EffectParameterKind::Curve, "curves") => (CanvasBarFace::CurvePlot, CanvasBarRow::Upper, true),
                    (layer_core::EffectParameterKind::Toggle, _) => (CanvasBarFace::Toggle, CanvasBarRow::Bottom, false),
                    (layer_core::EffectParameterKind::Choice { .. }, _) => (CanvasBarFace::ChoiceWord, CanvasBarRow::Bottom, false),
                    _ => (CanvasBarFace::ScalarName, CanvasBarRow::Bottom, false),
                }
            } else {
                match (program_id, pkey, &param.kind) {
                    ("white_balance" | "black_white", "tint", layer_core::EffectParameterKind::Toggle) => (CanvasBarFace::Toggle, CanvasBarRow::Bottom, false),
                    ("black_white", "tint_color", _) => (CanvasBarFace::ColorSwatch, CanvasBarRow::Bottom, false),
                    ("paper", "color", _) => (CanvasBarFace::ColorSwatch, CanvasBarRow::Bottom, true),
                    ("paper", "relief", _) => (CanvasBarFace::ScalarName, CanvasBarRow::Bottom, true),
                    ("paper", "light", _) => (CanvasBarFace::ScalarGlyph, CanvasBarRow::Bottom, false),
                    ("color_lookup", "intensity", _) => (CanvasBarFace::ScalarName, CanvasBarRow::Bottom, true),
                    ("color_lookup", _, _) => (CanvasBarFace::ChoiceWord, CanvasBarRow::Bottom, false),
                    ("gradient_fill", "style", _) => (CanvasBarFace::ChoiceMode, CanvasBarRow::Bottom, true),
                    ("gradient_fill", "angle", _) => (CanvasBarFace::ScalarGlyph, CanvasBarRow::Bottom, false),
                    ("gradient_map", _, layer_core::EffectParameterKind::Number { .. }) => (CanvasBarFace::ScalarName, CanvasBarRow::Bottom, true),
                    (_, _, layer_core::EffectParameterKind::Gradient) => { has_gradient = true; (CanvasBarFace::GradientStrip, CanvasBarRow::Bottom, true) }
                    (_, _, layer_core::EffectParameterKind::Number { .. }) => {
                        let hidden = (program.time && matches!(pkey, "speed" | "time"))
                            || is_spatial_hidden(program_id, pkey)
                            || matches!(program_id, "paper" | "gradient_fill" | "white_balance" | "black_white");
                        let vis = if hidden || visible_numbers >= MAX_ORDINARY_SLIDERS {
                            false
                        } else {
                            visible_numbers += 1;
                            true
                        };
                        let face = if matches!(pkey, "size" | "width" | "angle" | "opacity") {
                            CanvasBarFace::ScalarGlyph
                        } else {
                            CanvasBarFace::ScalarName
                        };
                        (face, CanvasBarRow::Bottom, vis)
                    }
                    (_, _, layer_core::EffectParameterKind::Color) => (CanvasBarFace::ColorSwatch, CanvasBarRow::Bottom, true),
                    (_, _, layer_core::EffectParameterKind::Choice { .. }) => {
                        let vis = !seen_choice;
                        seen_choice = true;
                        (CanvasBarFace::ChoiceWord, CanvasBarRow::Bottom, vis)
                    }
                    (_, _, layer_core::EffectParameterKind::Toggle) => {
                        (CanvasBarFace::Toggle, CanvasBarRow::Bottom, (program.time && pkey == "animate") || (program_id == "edge_detect" && pkey == "invert"))
                    }
                    (_, _, layer_core::EffectParameterKind::Curve) => (CanvasBarFace::CurvePlot, CanvasBarRow::Bottom, true),
                    (_, _, layer_core::EffectParameterKind::Texture | layer_core::EffectParameterKind::Lut3d) => unreachable!(),
                }
            };
            defaults.push((pkey, default_visible));
            param_meta.push(FilterParamMeta { key: pkey, face, row, icon: filter_param_icon(pkey, &param.kind, param.dimension) });
            if is_paper && pkey == "relief" {
                defaults.push(("scale", false));
                param_meta.push(FilterParamMeta { key: "scale", face: CanvasBarFace::ScalarName, row: CanvasBarRow::Bottom, icon: "scale" });
            }
        }
        if has_gradient {
            for sub in ["gradient-reverse", "gradient-interpolation", "gradient-remove-stop", "gradient-reset"] {
                add_default(&mut defaults, sub, false);
            }
        }
        for action in &view.actions {
            if let Some((aid, _)) = filter_action_spec(&action.action) { add_default(&mut defaults, aid, false); }
        }

        let gradient_control = view.controls.iter().find(|c| matches!(c.kind, PropertyKind::Gradient));
        let saved = self.state.workspace.layout.bar_settings.get(&key).map(Vec::as_slice);
        let resolved = resolve_bar_entries(saved, &defaults);
        let active_bw_key = (program_id == "black_white").then(|| {
            super::filter_trial::BW_CHANNEL_KEYS[usize::from(trial.bw_channel).min(super::filter_trial::BW_CHANNEL_KEYS.len() - 1)]
        });

        let mut entries: Vec<SettingsBarEntry> = resolved.into_iter().map(|entry| {
            let item = match entry.id.as_str() {
                "filter-page" => {
                    let (face, icon, label, items, dot_roles) = if program_id == "black_white" {
                        let mut items = Vec::new();
                        let mut roles = Vec::new();
                        for (i, &k) in super::filter_trial::BW_CHANNEL_KEYS.iter().enumerate() {
                            let Some(ctrl) = view.controls.iter().find(|c| c.key == k) else { continue };
                            let label: std::sync::Arc<str> = ctrl.label.as_str().into();
                            items.push(bar_set_item(
                                label.clone(), "color-channel",
                                UiAction::Effect { action: EffectAction::SelectPage { layer, page: k.into() } },
                                i == usize::from(trial.bw_channel), enabled && !ctrl.disabled, Some(label),
                            ));
                            roles.push(filter_page_dot_role(program_id, k));
                        }
                        (CanvasBarFace::ColorDots, "colors", loc.text(MessageId::RESOURCES_ILLUSTRATION_COLORS), items, roles)
                    } else if view.pages.len() > 1 || (program_id == "channel_mixer" && !view.pages.is_empty()) {
                        let (face, icon, label) = match program_id {
                            "color_balance" => (CanvasBarFace::ChoiceMode, "tone", loc.text(MessageId::RESOURCES_CATEGORY_TONE)),
                            "hue_saturation" | "selective_color" => (CanvasBarFace::ColorDots, "colors", loc.text(MessageId::RESOURCES_ILLUSTRATION_COLORS)),
                            _ => (CanvasBarFace::ColorDots, "color-channel", loc.text(MessageId::NATIVE_COLOR_CHANNEL)),
                        };
                        let mut items = Vec::with_capacity(view.pages.len());
                        let mut roles = Vec::new();
                        for page in &view.pages {
                            let label: std::sync::Arc<str> = page.label.as_str().into();
                            items.push(bar_set_item(
                                label.clone(), filter_page_choice_icon(program_id, &page.id),
                                UiAction::Effect { action: EffectAction::SelectPage { layer, page: page.id.clone() } },
                                view.page.as_deref() == Some(page.id.as_str()), enabled, Some(label),
                            ));
                            if face == CanvasBarFace::ColorDots {
                                roles.push(filter_page_dot_role(program_id, &page.id));
                            }
                        }
                        (face, icon, label, items, roles)
                    } else {
                        (CanvasBarFace::ColorDots, "colors", loc.text(MessageId::RESOURCES_ILLUSTRATION_COLORS), Vec::new(), Vec::new())
                    };
                    (!items.is_empty()).then(|| CanvasBarItem {
                        icon: Some(icon),
                        icon_only: true,
                        ..CanvasBarItem::plain(bar_choice_option("filter-page", label.clone(), true, false, items), label)
                    }.with_setting("filter-page", face, CanvasBarRow::Bottom).with_dot_roles(dot_roles))
                }
                "filter-levels" => {
                    let prefix = view.page.as_deref().filter(|p| *p != "rgb");
                    let find = |suffix: &str| {
                        let want = prefix.map_or_else(|| suffix.to_string(), |p| format!("{p}_{suffix}"));
                        view.controls.iter().find(|c| c.key == want)
                    };
                    match (find("black"), find("gamma"), find("white")) {
                        (Some(black), Some(gamma), Some(white)) => Some(CanvasBarItem {
                            icon: Some("levels"),
                            ..CanvasBarItem::plain(
                                ToolOption::Levels(Box::new(LevelsBarModel {
                                    layer,
                                    epoch,
                                    trial_serial: Some(serial),
                                    black: levels_marker_from_control(black, [0.0, 1.0], enabled),
                                    gamma: levels_marker_from_control(gamma, [LEVELS_GAMMA_MIN, LEVELS_GAMMA_MAX], enabled),
                                    white: levels_marker_from_control(white, [0.0, 1.0], enabled),
                                })),
                                loc.text(MessageId::RESOURCES_FILTER_LEVELS),
                            )
                        }.with_setting("filter-levels", CanvasBarFace::LevelsPlot, CanvasBarRow::Upper)),
                        _ => None,
                    }
                }
                "filter-resource" => {
                    let items: Vec<_> = view.actions.iter().enumerate()
                        .filter(|&(_, act)| matches!(act.action, EffectAction::LookupPreset { .. }))
                        .map(|(i, act)| bar_set_item(
                            act.label.as_str().into(), "color_lookup",
                            UiAction::Effect { action: act.action.clone() },
                            view.resource_selection == Some(i), enabled, None,
                        ))
                        .collect();
                    let label: std::sync::Arc<str> = view.resource_label.as_deref().unwrap_or("").into();
                    let caption: std::sync::Arc<str> = view.resource_name.as_deref().unwrap_or(label.as_ref()).into();
                    (!items.is_empty()).then(|| CanvasBarItem {
                        icon: Some("color_lookup"),
                        ..CanvasBarItem::plain(bar_choice_option("filter-resource", label, false, true, items), caption)
                    }.with_setting("filter-resource", CanvasBarFace::ChoiceWord, CanvasBarRow::Bottom))
                }
                sub @ ("gradient-reverse" | "gradient-interpolation" | "gradient-remove-stop" | "gradient-reset") => {
                    gradient_sub_item(gradient_control, sub, loc)
                }
                id if id.starts_with("filter-action-") => view.actions.iter().find_map(|act| {
                    let (aid, icon) = filter_action_spec(&act.action)?;
                    (aid == id).then(|| bar_action_item(aid, act.label.as_str().into(), icon, UiAction::Effect { action: act.action.clone() }, enabled, false))
                }),
                id => if active_bw_key.is_some_and(|active| super::filter_trial::BW_CHANNEL_KEYS.contains(&id) && id != active) {
                    None
                } else {
                    view.controls.iter().find(|c| c.key == id).map(|control| {
                        let meta = param_meta.iter().find(|m| m.key == id);
                        let (face, row, icon) = meta.map_or(
                            (CanvasBarFace::ScalarName, CanvasBarRow::Bottom, "settings"),
                            |m| (m.face, m.row, m.icon),
                        );
                        if program_id == "gradient_fill" && id == "style" && let PropertyKind::Choice { options } = &control.kind {
                            let selected = match control.value { layer_core::EffectValue::Choice(i) => i as usize, _ => 0 };
                            let icons = ["gradient", "gradient-radial", "gradient-reflected"];
                            let items = options.iter().enumerate().map(|(i, opt)| bar_set_item(
                                opt.clone(), icons.get(i).copied().unwrap_or("gradient"),
                                UiAction::Effect { action: EffectAction::Set { layer, key: control.key.clone(), value: layer_core::EffectValue::Choice(i as u32) } },
                                i == selected, enabled && !control.disabled, Some(opt.clone()),
                            )).collect();
                            let label: std::sync::Arc<str> = control.label.as_str().into();
                            return CanvasBarItem {
                                icon: Some("gradient"), icon_only: true,
                                ..CanvasBarItem::plain(bar_choice_option("style", label.clone(), true, false, items), label)
                            }.with_setting("style", CanvasBarFace::ChoiceMode, CanvasBarRow::Bottom);
                        }
                        let mut control = control.clone();
                        control.disabled |= !enabled;
                        let label: std::sync::Arc<str> = control.label.as_str().into();
                        let icon_only = matches!(face, CanvasBarFace::Toggle | CanvasBarFace::ColorSwatch | CanvasBarFace::ChoiceIcon);
                        let option = if matches!(control.kind, PropertyKind::Gradient) {
                            ToolOption::Gradient(Box::new(control))
                        } else {
                            ToolOption::Property { layer, epoch, trial_serial: Some(serial), curve_white: view.curve_white, control: Box::new(control) }
                        };
                        CanvasBarItem { icon: Some(icon), icon_only, ..CanvasBarItem::plain(option, label) }.with_setting(id, face, row)
                    })
                },
            };
            SettingsBarEntry { id: entry.id, visible: entry.visible, item }
        }).collect();

        let visible_indices: Vec<usize> = entries.iter().enumerate()
            .filter_map(|(i, e)| (e.visible && e.item.is_some()).then_some(i))
            .collect();
        if let [sole] = visible_indices.as_slice()
            && let Some(item) = entries[*sole].item.as_mut()
            && item.setting.as_ref().is_some_and(|s| is_ordinary_slider(s.face))
            && matches!(item.option, ToolOption::Property { .. })
        {
            item.label = title.as_str().into();
            if let Some(setting) = item.setting.as_mut() { setting.face = CanvasBarFace::ScalarName; }
        }
        let mut items: Vec<CanvasBarItem> = entries.iter().filter(|e| e.visible).filter_map(|e| e.item.clone()).collect();
        if items.is_empty() {
            let label: std::sync::Arc<str> = title.as_str().into();
            items.push(
                CanvasBarItem::plain(bar_choice_option("filter-caption", label.clone(), false, false, Vec::new()), label)
                    .with_setting("filter-caption", CanvasBarFace::Caption, CanvasBarRow::Bottom),
            );
        }
        if !trial.plan.availability.fixed {
            let scope_label = loc.text(MessageId::RESOURCES_FILTER_SCOPE);
            let scope_item = |scope: FilterScope, label: std::sync::Arc<str>, icon: &'static str, enabled: bool, reason: &Option<std::sync::Arc<str>>| {
                let mut item = bar_set_item(
                    label.clone(), icon,
                    UiAction::Effect { action: EffectAction::TrialScope { serial, scope } },
                    trial.plan.scope == Some(scope), enabled, Some(reason.clone().unwrap_or(label)),
                );
                item.disabled_reason = reason.clone();
                item
            };
            let scope_items = vec![
                scope_item(FilterScope::Layer, loc.text(MessageId::RESOURCES_FILTER_SCOPE_LAYER), "layer-one", trial.plan.availability.layer_enabled(), &trial.plan.availability.layer_reason),
                scope_item(FilterScope::WholeImage, loc.text(MessageId::RESOURCES_FILTER_SCOPE_WHOLE_IMAGE), "layers", trial.plan.availability.whole_enabled(), &trial.plan.availability.whole_reason),
            ];
            let icon = Some(if trial.plan.scope == Some(FilterScope::Layer) { "layer-one" } else { "layers" });
            items.push(CanvasBarItem {
                icon, icon_only: true, separated: true,
                ..CanvasBarItem::plain(bar_choice_option("filter-scope", scope_label.clone(), true, false, scope_items), scope_label)
            }.with_setting("filter-scope", CanvasBarFace::ChoiceMode, CanvasBarRow::Bottom));
        }

        let mut cancel = bar_action_item(
            "filter-cancel", loc.text(MessageId::COMMON_CANCEL), "close",
            UiAction::Effect { action: EffectAction::DiscardTrial { serial } }, true, false,
        );
        cancel.separated = true;
        let apply = bar_action_item(
            "filter-apply", loc.text(MessageId::COMMON_APPLY), "check",
            UiAction::Effect { action: EffectAction::ApplyTrial { serial } }, true, true,
        );
        let completion = vec![cancel, apply];

        Some(SettingsBarSource { key, label: title, items, entries, completion })
    }
}
