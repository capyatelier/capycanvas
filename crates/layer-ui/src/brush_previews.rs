use std::collections::BTreeMap;
use std::f32::consts::{FRAC_PI_2, FRAC_PI_3};

macro_rules! previews {
    ($preset:expr, $theme:literal; $($id:literal),*) => {
        match $preset {
            $($id => Some(include_bytes!(concat!("../../../assets/brush-previews/", $id, "-", $theme, ".webp")) as &'static [u8]),)*
            _ => None,
        }
    };
    ($preset:expr, $theme:literal) => {
        previews!($preset, $theme; 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18,
            19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40,
            41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 55, 56, 57, 58, 59, 60, 61, 62,
            63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82, 83,
            84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101, 102, 103,
            104, 105, 106, 107, 108, 109, 110, 111, 112, 113, 114, 115, 116, 117, 118, 119, 120,
            121, 122, 123, 124, 125, 126, 127, 128, 129, 130, 131, 132, 133, 134, 135, 136, 137,
            138, 139, 140, 141, 142, 143, 144, 145, 146, 147, 148, 149, 150, 151, 152, 153, 154,
            155, 156, 157, 158, 159, 160, 161, 162, 163, 164, 165, 166, 167, 168, 169, 170, 171,
            172, 173, 174, 175, 176, 177, 178, 179, 180, 181, 201, 202)
    };
}

pub const TOOL_PREVIEW_FIRST: u32 = 0x0080_0000;

macro_rules! tool_preview_table {
    ($($variant:pat => $name:literal),* $(,)?) => {
        const TOOL_PREVIEWS: &[(&str, &[u8], &[u8])] = &[
            $(($name,
                include_bytes!(concat!("../../../assets/tool-previews/", $name, "-light.webp")),
                include_bytes!(concat!("../../../assets/tool-previews/", $name, "-dark.webp")),
            ),)*
        ];

        pub fn tool_preview_id(variant: crate::ToolVariant) -> Option<u32> {
            use crate::{BalloonShape, CommandId, FigureShape, RulerKind, ToolVariant};
            use layer_core::GradientShape;
            let mut idx = 0u32;
            $(
                if matches!(variant, $variant) {
                    return Some(TOOL_PREVIEW_FIRST + idx);
                }
                idx += 1;
            )*
            let _ = idx;
            None
        }
    };
}

tool_preview_table! {
    ToolVariant::Command { command: CommandId::Fill } => "fill",
    ToolVariant::Command { command: CommandId::LassoFill } => "lasso-fill",
    ToolVariant::Command { command: CommandId::EncloseFill } => "enclose-and-fill",
    ToolVariant::Command { command: CommandId::PaintUnfilled } => "paint-unfilled",
    ToolVariant::Gradient { shape: GradientShape::Linear } => "gradient-linear",
    ToolVariant::Gradient { shape: GradientShape::Radial } => "gradient-radial",
    ToolVariant::Gradient { shape: GradientShape::Reflected } => "gradient-reflected",
    ToolVariant::Figure { shape: FigureShape::Line } => "line",
    ToolVariant::Figure { shape: FigureShape::Rectangle } => "rectangle",
    ToolVariant::Figure { shape: FigureShape::Ellipse } => "ellipse",
    ToolVariant::Figure { shape: FigureShape::Polygon } => "polygon",
    ToolVariant::Figure { shape: FigureShape::Star } => "star",
    ToolVariant::Figure { shape: FigureShape::Path } => "path",
    ToolVariant::Command { command: CommandId::Text } => "text",
    ToolVariant::Balloon { shape: BalloonShape::Oval } => "balloon-oval",
    ToolVariant::Balloon { shape: BalloonShape::Rounded } => "balloon-rounded",
    ToolVariant::Balloon { shape: BalloonShape::Cloud } => "balloon-cloud",
    ToolVariant::Balloon { shape: BalloonShape::Burst } => "balloon-burst",
    ToolVariant::Balloon { shape: BalloonShape::Wavy } => "balloon-wavy",
    ToolVariant::Ruler { kind: RulerKind::Straight } => "ruler-straight",
    ToolVariant::Ruler { kind: RulerKind::Radial } => "ruler-radial",
    ToolVariant::Ruler { kind: RulerKind::Symmetry } => "ruler-symmetry",
    ToolVariant::Ruler { kind: RulerKind::Perspective } => "ruler-perspective",
    ToolVariant::Ruler { kind: RulerKind::Ellipse } => "ruler-ellipse",
}

pub fn tool_preview_ids() -> impl Iterator<Item = (u32, &'static str)> {
    TOOL_PREVIEWS
        .iter()
        .enumerate()
        .map(|(idx, &(name, _, _))| (TOOL_PREVIEW_FIRST + idx as u32, name))
}

pub fn bundled_brush_preview(id: u32, theme: crate::Theme) -> Option<&'static [u8]> {
    let tool = id.checked_sub(TOOL_PREVIEW_FIRST).and_then(|idx| {
        let &(_, light, dark) = TOOL_PREVIEWS.get(idx as usize)?;
        Some(if theme == crate::Theme::Dark { dark } else { light })
    });
    match theme {
        crate::Theme::Dark => previews!(id, "dark").or(tool),
        crate::Theme::Light => previews!(id, "light").or(tool),
    }
}

pub const PREVIEW_CANVAS: [u32; 2] = [1600, 320];
pub const PREVIEW_SIZE: &str = "preview_size";
pub const PREVIEW_PRESSURE_MIN: &str = "preview_pressure_min";
pub const PREVIEW_PRESSURE_SCALE: &str = "preview_pressure_scale";
pub const PREVIEW_TILT_ANGLE: &str = "preview_tilt_angle";
pub const PREVIEW_WET_MIX: &str = "preview_wet_mix";
pub(crate) const PREVIEW_SETTINGS: [&str; 5] = [PREVIEW_SIZE, PREVIEW_PRESSURE_MIN, PREVIEW_PRESSURE_SCALE, PREVIEW_TILT_ANGLE, PREVIEW_WET_MIX];

pub const PROCREATE_PREVIEW_CANVAS: [f32; 2] = [1060.0, 324.0];
const PATH_START: [f32; 2] = [122.06892, 133.71185];
const PATH_LENGTH: f32 = 810.0;
const PATH_SLOPE_DEGREES: f32 = 6.000014;
const SWING: f32 = 60.00541;
const SWING_PHASE: f32 = FRAC_PI_3;
const SWING_TURN: f32 = 3.7591707;
const SWELL_WIDTH: f32 = 1.0 / 3.0;
const PRESSURE_GAIN: f32 = 1.02;
const SAMPLES: u32 = 35;
const SAMPLE_RATE_HZ: u64 = 240;
const DEFAULT_SIZES: [f32; 2] = [16.0, 100.0];
const TURNED_PEN_LEAN: f32 = 0.05;
const SIZE_LIMIT: [f32; 2] = [0.5, 2048.0];
const TILT_ANGLE_LIMIT: f32 = 4.0;
const SWATCH_PRESSURE_HALF: [f32; 18] = [
    0.1059249, 0.1359825, 0.172023, 0.2144414, 0.2634203, 0.3188661,
    0.3803522, 0.4470768, 0.5178415, 0.591058, 0.664786, 0.7368043,
    0.8047129, 0.8660606, 0.9184895, 0.9598836, 0.9885111, 1.0031434,
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushPreview {
    pub size: f32,
    pub pressure_min: f32,
    pub pressure_scale: f32,
    pub tilt_angle: Option<f32>,
    pub wet_mix: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewSample {
    pub position: [f32; 2],
    pub pressure: f32,
    pub micros: u64,
    pub tilt: Option<[f32; 2]>,
}

impl BrushPreview {
    pub fn at_size(size: f32) -> Self {
        Self { size, pressure_min: 0.0, pressure_scale: 1.0, tilt_angle: None, wet_mix: true }.clamped()
    }

    pub fn for_diameter(diameter: f32) -> Self {
        Self::at_size(diameter.clamp(DEFAULT_SIZES[0], DEFAULT_SIZES[1]))
    }

    pub fn clamped(self) -> Self {
        let finite = |value: f32, fallback: f32| if value.is_finite() { value } else { fallback };
        Self {
            size: finite(self.size, DEFAULT_SIZES[0]).clamp(SIZE_LIMIT[0], SIZE_LIMIT[1]),
            pressure_min: finite(self.pressure_min, 0.0).clamp(0.0, 1.0),
            pressure_scale: finite(self.pressure_scale, 1.0).clamp(0.0, 2.0),
            tilt_angle: self.tilt_angle.filter(|angle| angle.is_finite()).map(|angle| angle.clamp(-TILT_ANGLE_LIMIT, TILT_ANGLE_LIMIT)),
            wet_mix: self.wet_mix,
        }
    }

    pub fn read(settings: &BTreeMap<String, f32>, fallback: Self) -> Self {
        let value = |key: &str| settings.get(key).copied();
        Self {
            size: value(PREVIEW_SIZE).unwrap_or(fallback.size),
            pressure_min: value(PREVIEW_PRESSURE_MIN).unwrap_or(fallback.pressure_min),
            pressure_scale: value(PREVIEW_PRESSURE_SCALE).unwrap_or(fallback.pressure_scale),
            tilt_angle: value(PREVIEW_TILT_ANGLE).or(fallback.tilt_angle),
            wet_mix: value(PREVIEW_WET_MIX).map_or(fallback.wet_mix, |v| v >= 0.5),
        }
        .clamped()
    }

    pub fn settings(&self) -> impl Iterator<Item = (&'static str, f32)> {
        [(PREVIEW_SIZE, self.size), (PREVIEW_PRESSURE_MIN, self.pressure_min), (PREVIEW_PRESSURE_SCALE, self.pressure_scale)]
            .into_iter()
            .chain(self.tilt_angle.map(|angle| (PREVIEW_TILT_ANGLE, angle)))
            .chain((!self.wet_mix).then_some((PREVIEW_WET_MIX, 0.0)))
    }

    pub fn pressure(&self, along: f32) -> f32 {
        let swell = (-((along.clamp(0.0, 1.0) - 0.5) / SWELL_WIDTH).powi(2)).exp();
        (self.pressure_min + PRESSURE_GAIN * self.pressure_scale * swell).clamp(0.0, 1.0)
    }

    pub fn diameter(&self, [_, height]: [f32; 2]) -> f32 {
        self.size * height / PREVIEW_CANVAS[1] as f32
    }

    pub fn samples(&self, canvas: [f32; 2]) -> impl Iterator<Item = PreviewSample> + '_ {
        let tilt = self.tilt_angle.map(|angle| {
            let (sin, cos) = ((angle - 1.0) * FRAC_PI_2).sin_cos();
            [TURNED_PEN_LEAN * cos, TURNED_PEN_LEAN * sin]
        });
        (0..=SAMPLES).map(move |i| {
            let along = i as f32 / SAMPLES as f32;
            PreviewSample {
                position: path(along, canvas),
                pressure: self.pressure(along),
                micros: (u64::from(i) * 1_000_000 + SAMPLE_RATE_HZ / 2) / SAMPLE_RATE_HZ,
                tilt,
            }
        })
    }
}

pub(crate) fn preview_pressure_response(along: f32) -> f32 {
    let j = 35.0 * along.clamp(0.0, 1.0);
    let i = (j.trunc() as usize).min(34);
    let at = |k: usize| SWATCH_PRESSURE_HALF[if k < 18 { k } else { 35 - k }];
    let a = at(i);
    a + (at(i + 1) - a) * (j - i as f32)
}

pub(crate) fn path(along: f32, [width, height]: [f32; 2]) -> [f32; 2] {
    let (sin, cos) = PATH_SLOPE_DEGREES.to_radians().sin_cos();
    let forward = PATH_LENGTH * along;
    let across = SWING * (SWING_PHASE + SWING_TURN * along).sin();
    [
        (PATH_START[0] + cos * forward - sin * across) * (width / PROCREATE_PREVIEW_CANVAS[0]),
        (PATH_START[1] + sin * forward + cos * across) * (height / PROCREATE_PREVIEW_CANVAS[1]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sample_stroke_swells_from_light_ends_to_the_brushs_preview_pressure() {
        let round = |v: f32| (v * 1000.0).round() / 1000.0;
        let plain = BrushPreview::at_size(40.0);
        assert_eq!([0.0, 0.5, 1.0].map(|t| round(plain.pressure(t))), [0.108, 1.0, 0.108]);
        let charged = BrushPreview { pressure_min: 0.3, pressure_scale: 0.5, ..plain };
        assert_eq!([0.0, 0.5, 1.0].map(|t| round(charged.pressure(t))), [0.354, 0.81, 0.354]);
    }

    #[test]
    fn the_sample_stroke_crosses_either_preview_canvas_at_240_hz_on_procreates_wave() {
        let preview = BrushPreview { tilt_angle: Some(0.5), wet_mix: false, ..BrushPreview::at_size(40.0) };
        let procreate: Vec<_> = preview.samples(PROCREATE_PREVIEW_CANVAS).collect();
        for [width, height] in [PREVIEW_CANVAS.map(|side| side as f32), PROCREATE_PREVIEW_CANVAS] {
            let samples: Vec<_> = preview.samples([width, height]).collect();
            assert_eq!((samples.len(), samples[0].micros, samples[samples.len() - 1].micros), (36, 0, 145_833));
            assert!(samples.iter().all(|s| (0.0..width).contains(&s.position[0]) && (0.0..height).contains(&s.position[1])));
            let (sin, cos, swing) = (6f32.to_radians().sin(), 6f32.to_radians().cos(), 60.0 * FRAC_PI_3.sin());
            let start = [(122.07 - sin * swing) * width / PROCREATE_PREVIEW_CANVAS[0], (133.71 + cos * swing) * height / PROCREATE_PREVIEW_CANVAS[1]];
            assert!((samples[0].position[0] - start[0]).abs() < 0.01 && (samples[0].position[1] - start[1]).abs() < 0.01);
            assert!(samples.windows(2).all(|pair| pair[1].position[0] > pair[0].position[0]));
            for (drawn, original) in samples.iter().zip(&procreate) {
                let scaled = [drawn.position[0] * PROCREATE_PREVIEW_CANVAS[0] / width, drawn.position[1] * PROCREATE_PREVIEW_CANVAS[1] / height];
                assert!((scaled[0] - original.position[0]).abs() < 0.01 && (scaled[1] - original.position[1]).abs() < 0.01);
                assert_eq!((drawn.pressure, drawn.micros, drawn.tilt), (original.pressure, original.micros, original.tilt));
            }
            assert!((preview.diameter([width, height]) - 40.0 * height / PREVIEW_CANVAS[1] as f32).abs() < 1e-4);
        }
    }

    #[test]
    fn a_preview_tilt_turns_the_pen_a_quarter_turn_from_its_angle() {
        let turned = |angle: f32| BrushPreview { tilt_angle: Some(angle), ..BrushPreview::at_size(40.0) }.samples(PROCREATE_PREVIEW_CANVAS).next().unwrap().tilt.unwrap();
        let direction = |[x, y]: [f32; 2]| (y.atan2(x) / FRAC_PI_2 * 1000.0).round() / 1000.0;
        assert_eq!([direction(turned(1.0)), direction(turned(0.5)), direction(turned(0.0))], [0.0, -0.5, -1.0]);
        assert_eq!([direction(turned(2.0)), direction(turned(-0.5))], [1.0, -1.5]);
    }

    #[test]
    fn saved_preview_settings_read_back_clamped_and_missing_ones_keep_the_fallback() {
        let fallback = BrushPreview::for_diameter(3.0);
        assert_eq!(fallback, BrushPreview { size: 16.0, pressure_min: 0.0, pressure_scale: 1.0, tilt_angle: None, wet_mix: true });
        assert_eq!(BrushPreview::read(&BTreeMap::new(), fallback), fallback);
        let saved: BTreeMap<String, f32> = [
            (PREVIEW_SIZE, 9000.0),
            (PREVIEW_PRESSURE_MIN, -1.0),
            (PREVIEW_TILT_ANGLE, 2.2),
            (PREVIEW_WET_MIX, 0.0),
        ]
        .map(|(k, v)| (k.to_owned(), v))
        .into();
        assert_eq!(
            BrushPreview::read(&saved, fallback),
            BrushPreview { size: 2048.0, pressure_min: 0.0, pressure_scale: 1.0, tilt_angle: Some(2.2), wet_mix: false }
        );
        let written: BTreeMap<String, f32> = BrushPreview::read(&saved, fallback).settings().map(|(k, v)| (k.to_owned(), v)).collect();
        assert_eq!(BrushPreview::read(&written, BrushPreview::for_diameter(100.0)), BrushPreview::read(&saved, fallback));
    }
}
