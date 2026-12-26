use crate::clip::container::BinReader;

const ROUND_DOTS: u32 = 1;
const LINES: u32 = 4;
const NOISE: u32 = 7;
const DENSITY_FROM_COLOR: u32 = 0;
const DENSITY_FROM_BRIGHTNESS: u32 = 1;
const FIXED_DENSITY: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToneShape {
    Dots,
    Lines,
    Noise,
}

impl ToneShape {
    pub fn choice_id(self) -> &'static str {
        match self {
            Self::Dots => "dots",
            Self::Lines => "lines",
            Self::Noise => "noise",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToneSpec {
    pub shape: ToneShape,
    pub size: f32,
    pub angle: f32,
    pub clear_paper: bool,
    pub fixed_density: Option<u8>,
    pub origin: [f64; 2],
}

pub enum Tone {
    Off,
    Supported(ToneSpec),
    Unsupported,
}

pub fn read_tone(mut r: BinReader<'_>, document_dpi: Option<f64>, posterized: bool) -> Tone {
    match r.u32() {
        Some(0) => Tone::Off,
        Some(_) if posterized => Tone::Unsupported,
        Some(_) => read_spec(r, document_dpi).map_or(Tone::Unsupported, Tone::Supported),
        None => Tone::Unsupported,
    }
}

fn read_spec(mut r: BinReader<'_>, document_dpi: Option<f64>) -> Option<ToneSpec> {
    let resolution = r.f64()?;
    let (shape, density_source, density) = (r.u32()?, r.u32()?, r.u32()?);
    let frequency = r.f64()?;
    r.slice(8)?;
    let raw_angle = r.i32()?;
    r.slice(8)?;
    let origin = [f64::from(r.i32()?), f64::from(r.i32()?)];
    let shape = match shape {
        ROUND_DOTS => ToneShape::Dots,
        LINES => ToneShape::Lines,
        NOISE => ToneShape::Noise,
        _ => return None,
    };
    let (clear_paper, fixed_density) = match density_source {
        DENSITY_FROM_COLOR => (false, None),
        DENSITY_FROM_BRIGHTNESS => (true, None),
        FIXED_DENSITY if density <= 100 => (true, Some(density as u8)),
        _ => return None,
    };
    let dpi = document_dpi.filter(|d| d.is_finite() && *d > 0.0).unwrap_or(resolution);
    if !resolution.is_finite() || !frequency.is_finite() || frequency <= 0.0 {
        return None;
    }
    let size = (dpi / frequency) as f32;
    if !(2.0..=256.0).contains(&size) {
        return None;
    }
    let mut angle = f64::from(raw_angle).rem_euclid(360.0);
    if angle > 180.0 {
        angle -= 360.0;
    }
    Some(ToneSpec { shape, size, angle: angle as f32, clear_paper, fixed_density, origin })
}
