use std::f32::consts::TAU;

use layer_core::{GrainBlendMode, SecondBrushJoin, tip_masks};
use serde::Serialize;

use crate::{MessageId, tool_settings};

const PICTURE: [f32; 2] = [170.0, 85.0];
const LARGE: Cells = Cells { size: [170, 85], columns: 3, top: 0, samples: 2 };
const SMALL: Cells = Cells { size: [64, 32], columns: 8, top: 448, samples: 3 };
const PAPER_SCALE: f32 = 3.0;
const GRAIN_DEPTH: f64 = 0.8;
const SECOND_COLOR_INK: f32 = 0.45;
const BAND_INK: [f32; 2] = [1.0, 0.3];
const STREAK_INK: [f32; 4] = [1.0, 0.45, 0.9, 0.25];

struct Cells { size: [usize; 2], columns: usize, top: usize, samples: usize }

impl Cells {
    fn origin(&self, index: usize) -> [usize; 2] {
        [index % self.columns * self.size[0], self.top + index / self.columns * self.size[1]]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct BrushModePicture { pub sheet: &'static str, index: usize }

impl BrushModePicture {
    pub const SHEET_SIDE: u32 = 512;
    pub const SHEETS: [&'static str; 3] = ["grain_mode", "second_mode", tool_settings::PICKUP];

    pub fn new(setting: &str, value: u8) -> Option<Self> {
        let sheet = Self::SHEETS.into_iter().find(|sheet| *sheet == setting)?;
        modes(sheet).position(|mode| mode == value).map(|index| Self { sheet, index })
    }

    pub fn about(self) -> Option<MessageId> {
        (self.sheet == "second_mode").then(|| modes(self.sheet).nth(self.index).and_then(about_join)).flatten()
    }

    pub fn uv(self, [width, height]: [f32; 2]) -> [f32; 4] {
        let cells = if width > SMALL.size[0] as f32 { LARGE } else { SMALL };
        let [cell_width, cell_height] = cells.size.map(|side| side as f32);
        let scale = (cell_width / width).min(cell_height / height);
        let shown = [width * scale, height * scale];
        let [left, top] = cells.origin(self.index);
        let (x, y) = (left as f32 + (cell_width - shown[0]) * 0.5, top as f32 + (cell_height - shown[1]) * 0.5);
        [x, y, x + shown[0], y + shown[1]].map(|edge| edge / Self::SHEET_SIDE as f32)
    }

    pub fn draw_sheet(sheet: &str) -> Vec<u8> {
        let side = Self::SHEET_SIDE as usize;
        let mut pixels = vec![0; side * side];
        for cells in [LARGE, SMALL] {
            let [width, height] = cells.size;
            let fine = [width * cells.samples, height * cells.samples];
            let places: Vec<[f32; 2]> = (0..fine[0] * fine[1])
                .map(|at| [0, 1].map(|axis| (([at % fine[0], at / fine[0]][axis] as f32) + 0.5) / fine[axis] as f32 * PICTURE[axis]))
                .collect();
            let cover = covers(sheet, &places);
            for (index, mode) in modes(sheet).enumerate() {
                let [left, top] = cells.origin(index);
                for (row, column) in (0..height).flat_map(|row| (0..width).map(move |column| (row, column))) {
                    let sum: f32 = (0..cells.samples * cells.samples)
                        .map(|part| cover(mode, (row * cells.samples + part / cells.samples) * fine[0] + column * cells.samples + part % cells.samples))
                        .sum();
                    pixels[(top + row) * side + left + column] = (sum / (cells.samples * cells.samples) as f32 * 255.0).round() as u8;
                }
            }
        }
        pixels
    }
}

fn modes(sheet: &str) -> impl Iterator<Item = u8> {
    tool_settings::choice(sheet).into_iter().flat_map(|choice| (choice.options)()).map(|(value, _)| value)
        .filter(move |value| sheet != "second_mode" || *value != tool_settings::SECOND_MODE_OFF)
}

fn covers<'a>(sheet: &str, places: &[[f32; 2]]) -> Box<dyn Fn(u8, usize) -> f32 + 'a> {
    if sheet == "second_mode" {
        let tips: Vec<[f32; 2]> = places.iter().map(|&at| [first_tip(at), second_tip(at)]).collect();
        return Box::new(move |mode, at| {
            let [first, second] = tips[at];
            match SecondBrushJoin::from_code(mode) {
                Some(join) => join.combine(first, second, 1.0),
                None => first * (1.0 - (1.0 - SECOND_COLOR_INK) * second),
            }
        });
    }
    if sheet == tool_settings::PICKUP {
        let places = places.to_vec();
        return Box::new(move |mode, at| pickup(places[at], mode == 1));
    }
    let paper = Paper::new();
    let strokes: Vec<[f32; 3]> = places.iter().map(|&at| { let [stroke, press] = soft_stroke(at); [stroke, press, paper.height(at)] }).collect();
    Box::new(move |mode, at| {
        let [stroke, press, height] = strokes[at];
        match GrainBlendMode::from_u8(mode) {
            Some(GrainBlendMode::Contact) => contact(stroke, press, height),
            Some(mode) => mode.apply(f64::from(stroke * (0.35 + 0.65 * press)), f64::from(height), GRAIN_DEPTH) as f32,
            None => 0.0,
        }
    })
}

fn unit(value: f32) -> f32 { value.clamp(0.0, 1.0) }

fn first_tip([x, y]: [f32; 2]) -> f32 {
    let [width, height] = PICTURE;
    let away = (y - height * 0.5 - 5.0 * (x / width * TAU).sin()).abs() / 27.0;
    (0.1 + 0.9 * unit((x - 8.0) / (width - 24.0)).powf(1.1)) * unit((1.0 - away) * 7.0) * unit((x - 4.0) / 5.0) * unit((width - 4.0 - x) / 5.0)
}

fn second_tip([x, y]: [f32; 2]) -> f32 {
    let [width, height] = PICTURE;
    let vary = |seed: f32| ((seed * 12.9898).sin() * 43758.547).rem_euclid(1.0);
    (0..12).map(|index| {
        let (row, place) = (index / 6, (index % 6) as f32);
        let center_x = 16.0 + place * 27.0 + [0.0, 13.0][row];
        let center_y = height * 0.5 + [-16.0, 16.0][row] + 5.0 * (center_x / width * TAU).sin() + 6.0 * vary(index as f32 + 0.7) - 3.0;
        let (dx, dy) = (x - center_x, y - center_y);
        let away = dx.hypot(dy);
        if away > 20.0 { return 0.0; }
        let edge = (3..8).map(|wave| {
            let seed = (index * 8 + wave) as f32;
            (0.4 + 1.1 * vary(seed)) * (wave as f32 * dy.atan2(dx) + TAU * vary(seed + 0.3)).cos()
        }).sum::<f32>() + 11.0;
        [0.5, 0.95][row] * unit((edge - away) / 1.6 + 0.5)
    }).fold(0.0, f32::max)
}

fn pickup([x, y]: [f32; 2], one_color: bool) -> f32 {
    let [width, height] = PICTURE;
    let across = y - height * 0.5;
    let inside = |radius: f32| unit(radius - (x - x.clamp(46.0, width - 27.0)).hypot(across));
    let stroke = if one_color { (BAND_INK[0] + BAND_INK[1]) * 0.5 } else { STREAK_INK[((across + 21.0) / 10.5).clamp(0.0, 3.0) as usize] };
    let bands = BAND_INK[usize::from(across > 0.0)] * unit(x - 6.0) * unit(80.0 - x) * unit(36.0 - across.abs());
    stroke * inside(21.0) + bands * (1.0 - inside(27.0))
}

fn soft_stroke([x, y]: [f32; 2]) -> [f32; 2] {
    let [width, height] = PICTURE;
    let away = (y - height * 0.5 - 9.0 * ((x - 13.0) / width * TAU).sin()).abs() / 23.0;
    let ends = unit((x - 8.0) / 15.0) * unit((width - 8.0 - x) / 15.0);
    [unit(1.0 - away.powi(3)) * ends, unit((x - 5.0) / (width - 23.0))]
}

fn contact(stroke: f32, press: f32, height: f32) -> f32 {
    if stroke <= 0.0 { return 0.0; }
    let rim = 0.6 * (1.0 - stroke);
    let reach = unit((0.5 * (0.35 + 1.3 * press) - rim + (1.0 + 0.25 * rim) * (height - 1.0) + 0.25) / 0.22);
    reach * reach * (3.0 - 2.0 * reach) * unit(stroke / 0.25)
}

struct Paper { size: [usize; 2], heights: Vec<u8>, low: f32, span: f32 }

impl Paper {
    fn new() -> Self {
        let (width, height, heights) = tip_masks::builtin_stroke_texture_pixels(tip_masks::WORN_LINEN_STROKE_TEXTURE).expect("the bundled paper decodes");
        let mut sorted = heights.clone();
        sorted.sort_unstable();
        let at = |share: usize| f32::from(sorted[(sorted.len() - 1) * share / 100]);
        Self { size: [width as usize, height as usize], low: at(3), span: (at(97) - at(3)).max(1.0), heights }
    }

    fn height(&self, at: [f32; 2]) -> f32 {
        let [x, y] = [0, 1].map(|axis| (at[axis] * PAPER_SCALE) as usize % self.size[axis]);
        unit((f32::from(self.heights[y * self.size[0] + x]) - self.low) / self.span)
    }
}

fn about_join(value: u8) -> Option<MessageId> {
    use SecondBrushJoin as J;
    if value == tool_settings::SECOND_MODE_TWO_COLORS { return Some(MessageId::BRUSH_SETTINGS_ABOUT_JOIN_TWO_COLORS); }
    Some(match SecondBrushJoin::from_code(value)? {
        J::Off => return None,
        J::Multiply => MessageId::BRUSH_SETTINGS_ABOUT_JOIN_MASK,
        J::Wash => MessageId::BRUSH_SETTINGS_ABOUT_JOIN_WASH,
        J::Normal => MessageId::BRUSH_SETTINGS_ABOUT_JOIN_NORMAL,
        J::Darken => MessageId::BRUSH_SETTINGS_ABOUT_JOIN_DARKEN,
        J::Lighten => MessageId::BRUSH_SETTINGS_ABOUT_JOIN_LIGHTEN,
        J::LinearBurn => MessageId::BRUSH_SETTINGS_ABOUT_JOIN_LINEAR_BURN,
        J::ColorBurn => MessageId::BRUSH_SETTINGS_ABOUT_JOIN_COLOR_BURN,
        J::ColorDodge => MessageId::BRUSH_SETTINGS_ABOUT_JOIN_COLOR_DODGE,
        J::Overlay => MessageId::BRUSH_SETTINGS_ABOUT_JOIN_OVERLAY,
        J::HardMix => MessageId::BRUSH_SETTINGS_ABOUT_JOIN_HARD_MIX,
        J::Difference => MessageId::BRUSH_SETTINGS_ABOUT_JOIN_DIFFERENCE,
        J::Divide => MessageId::BRUSH_SETTINGS_ABOUT_JOIN_DIVIDE,
        J::LinearHeight => MessageId::BRUSH_SETTINGS_ABOUT_JOIN_LINEAR_HEIGHT,
        J::LinearLight => MessageId::BRUSH_SETTINGS_ABOUT_JOIN_LINEAR_LIGHT,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mode_has_its_own_picture_inside_its_own_cell() {
        let side = BrushModePicture::SHEET_SIDE as usize;
        for sheet in BrushModePicture::SHEETS {
            let pixels = BrushModePicture::draw_sheet(sheet);
            assert_eq!(pixels.len(), side * side);
            for cells in [LARGE, SMALL] {
                let pictures: Vec<Vec<u8>> = modes(sheet).enumerate().map(|(index, _)| {
                    let [left, top] = cells.origin(index);
                    assert!(left + cells.size[0] <= side && top + cells.size[1] <= side);
                    (top..top + cells.size[1]).flat_map(|row| pixels[row * side + left..][..cells.size[0]].to_vec()).collect()
                }).collect();
                for (index, picture) in pictures.iter().enumerate() {
                    assert!(picture.iter().any(|&ink| ink > 150), "{sheet} {index} paints");
                    assert_eq!(picture[0], 0, "{sheet} {index} leaves its corner empty");
                    assert!(!pictures[index + 1..].contains(picture), "{sheet} {index} looks different from the others");
                }
            }
            let last_large = LARGE.origin(modes(sheet).count() - 1);
            assert!(last_large[1] + LARGE.size[1] <= SMALL.top);
        }
        assert_eq!(BrushModePicture::new("second_mode", tool_settings::SECOND_MODE_OFF), None);
        assert_eq!(BrushModePicture::new("order", 0), None);
    }

    #[test]
    fn a_picture_keeps_its_shape_in_every_size() {
        let picture = BrushModePicture::new("grain_mode", GrainBlendMode::Compare as u8).unwrap();
        for size in [[112.0, 40.0], [84.0, 42.0], [40.0, 20.0]] {
            let [left, top, right, bottom] = picture.uv(size);
            assert!(((right - left) / (bottom - top) - size[0] / size[1]).abs() < 0.001);
            assert!(left >= 0.0 && right <= 1.0 && top >= 0.0 && bottom <= 1.0);
        }
    }

    #[test]
    fn every_join_says_what_it_does() {
        assert!(modes("second_mode").all(|mode| about_join(mode).is_some()));
    }
}
