use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

pub const PNG: &str = "font-calibration.png";
pub const UNITS: u32 = 1024;

pub struct FontFace {
    pub family: Option<String>,
    pub sha256: Option<String>,
    pub verified_chars: String,
    pub resolved_style: bool,
}

#[derive(Deserialize)]
pub struct Spec {
    pub schema: u32,
    pub family: String,
    pub glyphs: String,
    columns: u32,
    pub cell: [u32; 2],
    origin: [u32; 2],
    pub styles: Vec<[u32; 2]>,
}

impl Spec {
    pub fn load() -> Self {
        serde_json::from_str(include_str!("parity_font.json")).unwrap()
    }

    fn style_height(&self) -> u32 {
        (self.glyphs.chars().count() as u32).div_ceil(self.columns) * self.cell[1]
    }

    pub fn size(&self) -> [u32; 2] {
        [self.columns * self.cell[0], self.styles.len() as u32 * self.style_height()]
    }

    pub fn origin(&self, style: usize, glyph: usize) -> [u32; 2] {
        let glyph = glyph as u32;
        [self.origin[0] + glyph % self.columns * self.cell[0],
         self.origin[1] + style as u32 * self.style_height() + glyph / self.columns * self.cell[1]]
    }

    pub fn receipt(&self, out: &Path, run_id: &str, source: (&str, &str), theme: &str, scale: u32, faces: Vec<FontFace>) {
        let (host, requested) = source;
        assert_eq!(self.styles.len(), faces.len());
        let samples: Vec<_> = self.styles.iter().zip(faces).map(|(&[units, weight], face)| {
            json!({"size_units": units, "weight": weight, "requested_family": requested, "family": face.family,
                   "font_sha256": face.sha256, "verified_chars": face.verified_chars, "resolved_style": face.resolved_style})
        }).collect();
        let (bg, fg) = colours(theme);
        let png = fs::read(out.join(PNG)).expect("read calibration PNG");
        let metadata = json!({"schema": self.schema, "spec_sha256": sha256(include_bytes!("parity_font.json")),
            "run_id": run_id, "host": host, "theme": theme, "scale": scale, "size": self.size(),
            "background": ([bg; 3]), "foreground": ([fg; 3]), "samples": samples, "png_sha256": sha256(&png)});
        fs::write(out.join("font-calibration.json"), serde_json::to_vec_pretty(&metadata).unwrap()).unwrap();
    }
}

pub fn colours(theme: &str) -> (u8, u8) {
    match theme {
        "light" => (255, 0),
        "dark" => (0, 255),
        _ => panic!("unknown calibration theme {theme}"),
    }
}

pub fn sha256(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(result, "{byte:02x}").unwrap();
    }
    result
}

pub fn capture_only(capture: impl FnOnce(&Path, &str, &str, u32)) {
    assert!(std::env::var("WAYLAND_DISPLAY").is_ok_and(|display| display.starts_with("layer-bench-")),
            "font reference requires a private parity display");
    let dir = std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").expect("private capture directory");
    let run = std::env::var("CAPY_PARITY_RUN_ID").expect("capture run identity");
    let theme = std::env::var("CAPY_PARITY_THEME").expect("capture theme");
    let scale = std::env::var("CAPY_PARITY_SCALE").expect("capture scale").parse().unwrap();
    fs::create_dir_all(&dir).unwrap();
    capture(Path::new(&dir), &run, &theme, scale);
}
