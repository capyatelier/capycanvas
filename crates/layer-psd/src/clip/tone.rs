use crate::{
    clip::{container::BinReader, tiles::ClipAdmission},
    error::PsdImportError,
    limits::{check_cancelled, try_alloc_zeroed},
};
use psd_format::{
    ChannelData, Compression, Rect, Version,
    compression::{PlaneLayout, decode_planes_cancellable},
    layer::CHANNEL_TRANSPARENCY,
};
use std::sync::atomic::AtomicBool;

const ROUND_DOTS: u32 = 1;
const DENSITY_FROM_BRIGHTNESS: u32 = 0;
const FIXED_DENSITY: u32 = 2;
const MAX_CELL_PIXELS: i64 = 1 << 16;

pub enum Tone {
    Off,
    Dots(DotScreen),
    Unsupported,
}

pub struct DotScreen {
    origin: (i64, i64),
    cell_width: i64,
    cell_shift: i64,
    rows: i64,
    ranks: Vec<u32>,
    fixed_density: Option<u64>,
}

pub fn read_tone(mut r: BinReader<'_>, document_dpi: Option<f64>) -> Tone {
    match r.u32() {
        Some(0) => Tone::Off,
        Some(_) => read_screen(r, document_dpi).map_or(Tone::Unsupported, Tone::Dots),
        None => Tone::Unsupported,
    }
}

fn read_screen(mut r: BinReader<'_>, document_dpi: Option<f64>) -> Option<DotScreen> {
    let resolution = r.f64()?;
    let (shape, density_source, density) = (r.u32()?, r.u32()?, r.u32()?);
    let frequency = r.f64()?;
    r.slice(8)?;
    let angle = r.i32()?;
    r.slice(8)?;
    let origin = (i64::from(r.i32()?), i64::from(r.i32()?));
    let same_resolution = document_dpi.is_some_and(|dpi| (dpi - resolution).abs() < 1e-6);
    let symmetric_angle = angle.rem_euclid(45) == 0;
    let fixed_density = match density_source {
        DENSITY_FROM_BRIGHTNESS => None,
        FIXED_DENSITY if density <= 100 => Some(u64::from(density)),
        _ => return None,
    };
    if shape != ROUND_DOTS || !symmetric_angle || !same_resolution || frequency <= 0.0 {
        return None;
    }
    DotScreen::new(resolution / frequency, f64::from(angle).to_radians(), origin, fixed_density)
}

fn extended_gcd(a: i64, b: i64) -> (i64, i64, i64) {
    if b == 0 {
        return (a.abs(), a.signum(), 0);
    }
    let (g, x, y) = extended_gcd(b, a.rem_euclid(b));
    (g, y, x - a.div_euclid(b) * y)
}

fn round_dot_spot(u: f64, v: f64) -> f64 {
    let (cu, cv) = ((2.0 * u - 1.0).abs(), (2.0 * v - 1.0).abs());
    if cu + cv <= 1.0 { 1.0 - (cu * cu + cv * cv) / 2.0 } else { ((1.0 - cu).powi(2) + (1.0 - cv).powi(2)) / 2.0 }
}

impl DotScreen {
    fn new(period: f64, angle: f64, origin: (i64, i64), fixed_density: Option<u64>) -> Option<Self> {
        if !(1.0..=256.0).contains(&period) {
            return None;
        }
        let (m, n) = ((period * angle.cos()).round() as i64, (period * angle.sin()).round() as i64);
        let cell = m * m + n * n;
        if !(2..=MAX_CELL_PIXELS).contains(&cell) {
            return None;
        }
        let (rows, i, j) = extended_gcd(n, m);
        let cell_width = cell / rows;
        let cell_shift = (i * m - j * n).rem_euclid(cell_width);
        let mut order: Vec<(f64, f64, usize)> = (0..cell)
            .map(|index| {
                let (x, y) = (index % cell_width, index / cell_width);
                let (u, v) = ((x * m + y * n).rem_euclid(cell) as f64 / cell as f64, (y * m - x * n).rem_euclid(cell) as f64 / cell as f64);
                let (du, dv) = (u - 0.5, v - 0.5);
                let lean = 2.0 * (du * m as f64 - dv * n as f64) + (du * n as f64 + dv * m as f64);
                (round_dot_spot(u, v), lean, index as usize)
            })
            .collect();
        order.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.total_cmp(&a.1)));
        let mut ranks = vec![0u32; cell as usize];
        for (rank, &(_, _, index)) in order.iter().enumerate() {
            ranks[index] = rank as u32;
        }
        Some(Self { origin, cell_width, cell_shift, rows, ranks, fixed_density })
    }

    fn rank(&self, x: i64, y: i64) -> u32 {
        let (x, y) = (x - self.origin.0, y - self.origin.1);
        let band = y.div_euclid(self.rows);
        let column = (x - band * self.cell_shift).rem_euclid(self.cell_width);
        self.ranks[((y - band * self.rows) * self.cell_width + column) as usize]
    }

    fn screened(&self, x: i64, y: i64, coverage: u64, full: u64) -> bool {
        coverage * self.ranks.len() as u64 >= (u64::from(self.rank(x, y)) + 1) * full
    }

    pub fn has_fixed_density(&self) -> bool {
        self.fixed_density.is_some()
    }

    pub fn draw(&self, rect: Rect, opacity: u8, channels: &mut [ChannelData], admission: &mut ClipAdmission, cancelled: &AtomicBool) -> Result<bool, PsdImportError> {
        let index_of = |id: i16| channels.iter().position(|ch| ch.id == id && (self.has_fixed_density() || ch.compression == Some(Compression::Rle)));
        let Some(slots) = [CHANNEL_TRANSPARENCY, 0, 1, 2].into_iter().map(index_of).collect::<Option<Vec<_>>>() else { return Ok(false) };
        if rect.is_empty() {
            return Ok(false);
        }
        let (width, height) = (rect.width() as usize, rect.height() as usize);
        let plane = (width as u64) * (height as u64);
        admission.check_working(plane.saturating_mul(6))?;
        let layout = PlaneLayout { planes: 1, width, height, depth: 8, version: Version::Psb };
        let planes = match self.fixed_density {
            Some(_) => Vec::new(),
            None => slots.iter().map(|&slot| decode_planes_cancellable(Compression::Rle, &channels[slot].data, &layout, cancelled)).collect::<Result<Vec<_>, _>>().map_err(PsdImportError::Parse)?,
        };
        let mut covered = try_alloc_zeroed::<u8>(width * height, admission.budget)?;
        let mut gray = try_alloc_zeroed::<u8>(width * height, admission.budget)?;
        for row in 0..height {
            if row & 63 == 0 { check_cancelled(cancelled)?; }
            let y = i64::from(rect.top) + row as i64;
            for col in 0..width {
                let (i, x) = (row * width + col, i64::from(rect.left) + col as i64);
                let (coverage, ink, full_ink) = match self.fixed_density {
                    Some(density) => (255 * u64::from(opacity), density, 100),
                    None => (u64::from(planes[0][i]) * u64::from(opacity), 255 - (299 * u64::from(planes[1][i]) + 587 * u64::from(planes[2][i]) + 114 * u64::from(planes[3][i]) + 500) / 1000, 255),
                };
                if self.screened(x, y, coverage * ink, 255 * 255 * full_ink) {
                    covered[i] = 255;
                } else if self.fixed_density.is_none() && self.screened(x, y, coverage, 255 * 255) {
                    covered[i] = 255;
                    gray[i] = 255;
                }
            }
        }
        drop(planes);
        for (slot, id) in slots.into_iter().zip([CHANNEL_TRANSPARENCY, 0, 1, 2]) {
            let channel = ChannelData::encode(id, Compression::Rle, if id == CHANNEL_TRANSPARENCY { &covered } else { &gray }, width, height, 8, Version::Psb).map_err(PsdImportError::Parse)?;
            admission.release_retained(channels[slot].data.len() as u64);
            admission.charge_retained(channel.data.len() as u64)?;
            channels[slot] = channel;
        }
        Ok(true)
    }
}
