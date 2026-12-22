use layer_core::color::RgbSpace;
use serde::{Deserialize, Serialize};

pub const TRANSPARENCY_CHECKER_CELL: f32 = 5.;

const TINT_CHROMA: f64 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct HexColor(pub [u8; 3]);

impl TryFrom<String> for HexColor {
    type Error = String;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let digits = value.strip_prefix('#').unwrap_or("");
        if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Enter a hex color such as #333333.".into());
        }
        Ok(Self(std::array::from_fn(|i| {
            u8::from_str_radix(&digits[i * 2..i * 2 + 2], 16).unwrap()
        })))
    }
}

impl From<HexColor> for String {
    fn from(color: HexColor) -> Self {
        color.to_string()
    }
}

impl std::fmt::Display for HexColor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [r, g, b] = self.0;
        write!(f, "#{r:02x}{g:02x}{b:02x}")
    }
}

impl HexColor {
    pub fn linear(self) -> [f32; 4] {
        let [r, g, b] = self
            .0
            .map(|v| layer_core::color::srgb_decode(v as f32 / 255.0));
        [r, g, b, 1.0]
    }
    pub fn oklab(self) -> [f64; 3] {
        layer_core::color::oklab::to_lab(
            self.0
                .map(|v| RgbSpace::Srgb.decode(f64::from(v) / 255.0)),
        )
    }
    pub fn oklch(lightness: f64, chroma: f64, hue: f64) -> Self {
        let rgb =
            |c: f64| layer_core::color::oklab::from_lab([lightness, c * hue.cos(), c * hue.sin()]);
        let fits = |c| rgb(c).iter().all(|v| (-1e-6..=1.0 + 1e-6).contains(v));
        let chroma = if fits(chroma) {
            chroma
        } else {
            let (mut fitting, mut over) = (0.0, chroma);
            for _ in 0..24 {
                let mid = (fitting + over) / 2.0;
                if fits(mid) { fitting = mid } else { over = mid }
            }
            fitting
        };
        Self(rgb(chroma).map(|v| {
            (layer_core::color::srgb_encode(v.clamp(0.0, 1.0) as f32) * 255.0).round() as u8
        }))
    }
    pub fn tint(self, accent: HexColor, shift: f64) -> Self {
        let [_, a, b] = accent.oklab();
        Self::oklch(
            (self.oklab()[0] + shift).clamp(0.0, 1.0),
            a.hypot(b).min(TINT_CHROMA),
            b.atan2(a),
        )
    }
    pub fn relationship(self) -> Self {
        let [lightness, a, b] = self.oklab();
        Self::oklch((lightness - 0.06).max(0.), a.hypot(b), b.atan2(a))
    }
    pub fn contrasting(self) -> Self {
        Self(if self.oklab()[0] > 0.72 {
            [46, 46, 50]
        } else {
            [255; 3]
        })
    }
    pub fn surface(self, anchor: u8, reference: [u8; 3]) -> Self {
        Self(std::array::from_fn(|i| {
            let base = self.0[i] as f64;
            let anchor = anchor as f64;
            let target = reference[i] as f64;
            let value = if target <= anchor {
                base * target / anchor
            } else {
                base + (255.0 - base) * (target - anchor) / (255.0 - anchor)
            };
            value.round() as u8
        }))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct GlassColor(pub [f32; 4]);

impl GlassColor {
    pub fn over(target: [f32; 3], under: [f32; 3], alpha: f32) -> Self {
        let [r, g, b] = std::array::from_fn(|i| {
            ((target[i] - (1. - alpha) * under[i]) / alpha).clamp(0., 1.)
        });
        Self([r, g, b, alpha])
    }
    pub fn linear_premultiplied(self) -> [f32; 4] {
        let [r, g, b, a] = self.0;
        let [r, g, b] = [r, g, b].map(|v| layer_core::color::srgb_decode(v) * a);
        [r, g, b, a]
    }
    pub fn composite(self, under: [f32; 3]) -> [f32; 3] {
        let [r, g, b, a] = self.0;
        let color = [r, g, b];
        std::array::from_fn(|i| color[i] * a + under[i] * (1. - a))
    }
    pub fn matches(self, rgba: [f32; 4]) -> bool {
        self.0.iter().zip(rgba).all(|(a, b)| (a - b).abs() < 1. / 512.)
    }
}

impl std::fmt::Display for GlassColor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [r, g, b, a] = self.0;
        write!(f, "rgba({:.3}, {:.3}, {:.3}, {a:.4})", r * 255., g * 255., b * 255.)
    }
}
