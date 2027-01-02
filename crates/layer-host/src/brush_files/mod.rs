pub mod abr;
pub mod capybrushes;
pub mod classify;
pub use layer_psd::plist;
pub mod procreate;
pub use layer_psd::sqlite;
pub mod sut;
mod values;
#[cfg(test)]
mod tests;

use layer_color::photo::{DeliveryMetadata, write_png_rows};
use layer_core::authored::PortableId;
use layer_core::color::SampleDepth;
use layer_core::color::source::{SourceBuilder, SourceChannels, SourceInterpretation};
use layer_core::paper::{encode_png as encode_paper_png, is_builtin_paper_asset, paper_asset_id, paper_id_from_asset};
use layer_core::recipe::{self, Curve, Effect, How, Input, Original, Recipe, Response, Source, built_in_picture_name, table::SOURCE_IMAGES};
use layer_core::tip_masks::{
    MAX_COLOR_STRIP_TEXELS, MAX_TIP_SIDE, PictureKind, encode_strip_picture_png,
    encode_tip_picture_png, encode_tip_png, picture_identity, resample_picture, tip_asset_id,
    tip_id_from_asset, tip_identity,
};
use layer_core::{BrushAccumulation, DefaultBrushPreset, GrainBlendMode, ImageResolution, MAX_PAPER_IMAGE_EXTENT, MemoryBudget};
use layer_ui::brush_library::{BrushMeta, SET_NAME_LIMIT};
use layer_ui::brush_pack::{
    BrushArchiveManifest, BrushImportNote, BrushImportRefusal, BrushPack, MAX_BRUSH_JOB_BRUSHES,
    ManifestError, PackAsset, PackBrush, PackSet, PackedBrush, PackedSet, PortableBrushRef, PortableSetRef, canonical_asset_path,
};
use layer_ui::paper_library::{
    BRUSH_ASSET_BYTES, BRUSH_ASSET_ENTRIES, BrushAssetKind, paper_identity, sha256_hex,
};
use layer_ui::{BrushCurveKey, CurveChoice, CurveOverrides, PenInput, SavedBrushTexture, SavedBrushTip, Tool, same_curve_points};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};

pub use abr::{export_abr, read_abr};
pub use layer_ui::brush_pack::abr_export_loss_notes;
pub use capybrushes::{read_capybrushes, write_capybrushes};
use capybrushes::PICTURE_BYTES;
pub use classify::{BrushFileFormat, PrefixClass, WorkspaceFileKind, classify_prefix, detect_brush_format, sqlite_schema_prefix_len};
pub use procreate::{is_procreate_zip, read_procreate};
pub use sut::read_sut;

pub const MAX_BRUSH_JOB_FILES: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BrushJobBudget {
    pub max_bytes: u64, pub used_bytes: u64, pub max_brushes: usize, pub used_brushes: usize,
    pub max_assets: usize, pub used_assets: usize, pub max_files: usize, pub used_files: usize,
}

impl BrushJobBudget {
    pub fn for_process() -> Self {
        let cap = if cfg!(target_pointer_width = "32") { 256 << 20 } else { 512 << 20 };
        let ram = MemoryBudget::process().ram_limit_bytes();
        Self {
            max_bytes: if ram == 0 { cap } else { (ram / 2).clamp(64 << 20, cap) }, used_bytes: 0,
            max_brushes: MAX_BRUSH_JOB_BRUSHES, used_brushes: 0, max_assets: BRUSH_ASSET_ENTRIES, used_assets: 0,
            max_files: MAX_BRUSH_JOB_FILES, used_files: 0,
        }
    }
    pub fn with_max_bytes(mut self, max_bytes: u64) -> Self { self.max_bytes = max_bytes; self }
    pub fn charge_bytes(&mut self, bytes: u64) -> Result<(), BrushImportRefusal> {
        self.used_bytes = self.used_bytes.checked_add(bytes).filter(|&n| n <= self.max_bytes).ok_or(BrushImportRefusal::MemoryBudget)?;
        Ok(())
    }
    pub fn charge_file(&mut self) -> Result<(), BrushImportRefusal> {
        self.used_files = self.used_files.checked_add(1).filter(|&n| n <= self.max_files).ok_or(BrushImportRefusal::TooManyFiles)?;
        Ok(())
    }
    pub fn charge_brushes(&mut self, count: usize) -> Result<(), BrushImportRefusal> {
        self.used_brushes = self.used_brushes.checked_add(count).filter(|&n| n <= self.max_brushes).ok_or(BrushImportRefusal::TooManyBrushes)?;
        Ok(())
    }
    pub fn charge_assets(&mut self, count: usize, total_png_bytes: u64) -> Result<(), BrushImportRefusal> {
        let next = self.used_assets.saturating_add(count);
        if next > self.max_assets || total_png_bytes > BRUSH_ASSET_BYTES { return Err(BrushImportRefusal::TooManyAssets); }
        self.charge_bytes(total_png_bytes)?;
        self.used_assets = next;
        Ok(())
    }
}

pub fn check_cancelled(cancelled: &AtomicBool) -> Result<(), BrushImportRefusal> {
    if cancelled.load(Ordering::Relaxed) { Err(BrushImportRefusal::Cancelled) } else { Ok(()) }
}

pub(super) fn manifest_refusal(err: ManifestError) -> BrushImportRefusal {
    match err {
        ManifestError::UnsupportedVersion => BrushImportRefusal::UnsupportedVersion,
        _ => BrushImportRefusal::DamagedFile,
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReadBrushes {
    pub pack: BrushPack,
    pub pictures: BTreeMap<String, Vec<u8>>,
    pub notes: Vec<BrushImportNote>,
    pub skipped: Vec<(String, BrushImportRefusal)>,
}

impl ReadBrushes {
    fn skip_unknown(&mut self, names: &BTreeSet<String>) {
        self.skipped.extend(names.iter().map(|name| (name.clone(), BrushImportRefusal::UnsupportedVersion)));
    }

    fn add_brush(&mut self, recipe: &Recipe) -> bool {
        let Ok(brush) = PackedBrush::try_from(recipe) else {
            self.skipped.push((recipe.name.clone(), BrushImportRefusal::MemoryBudget));
            return false;
        };
        self.pack.brushes.push(brush);
        true
    }

    fn add_with_originals(
        &mut self, recipes: Vec<Recipe>, manifest: &mut BrushArchiveManifest, budget: &mut BrushJobBudget, mut original: impl FnMut(&str) -> Option<(Vec<u8>, bool)>,
    ) {
        let mut known = HashMap::new();
        for (mut recipe, brush) in recipes.into_iter().zip(std::mem::take(&mut manifest.brushes)) {
            if let Some(Source { original: main, second, .. }) = &mut recipe.source {
                for told in std::iter::once(main).chain(second.as_mut()) {
                    for [id, lookup] in std::mem::take(&mut told.images) {
                        let key = if lookup.is_empty() { id.clone() } else { lookup };
                        let (kept, whole) = known.entry(key.clone()).or_insert_with(|| {
                            let found = original(&key).filter(|(png, _)| {
                                png.len() <= PICTURE_BYTES
                                    && (self.pictures.contains_key(&sha256_hex(png))
                                        || budget.charge_assets(1, png.len() as u64).is_ok())
                            });
                            found.map_or((None, false), |(png, whole)| (Some(self.add_picture(png)), whole))
                        });
                        let kept = kept.clone().filter(|_| told.images.len() < SOURCE_IMAGES);
                        if kept.is_none() || !*whole { told.missing.push(id.clone()); }
                        told.images.extend(kept.map(|name| [id, name]));
                    }
                    told.missing.truncate(SOURCE_IMAGES);
                }
            }
            if self.add_brush(&recipe) { manifest.brushes.push(brush); }
        }
    }

    pub fn add_picture(&mut self, png: Vec<u8>) -> String {
        let name = sha256_hex(&png);
        self.pictures.entry(name.clone()).or_insert(png);
        name
    }
}

#[derive(Clone, Debug)]
pub struct ReadBrushArchive {
    pub manifest: BrushArchiveManifest,
    pub assets: Assets,
    pub notes: Vec<BrushImportNote>,
    pub imported: ReadBrushes,
}

pub fn read_brush_file<R: Read + Seek>(
    input: &mut R,
    source_name: &str,
    document_ppi: Option<f64>,
    budget: &mut BrushJobBudget,
    cancelled: &AtomicBool,
) -> Result<ReadBrushes, BrushImportRefusal> {
    check_cancelled(cancelled)?;
    let size = input.seek(SeekFrom::End(0)).map_err(|_| BrushImportRefusal::Unreadable)?;
    if size > budget.max_bytes { return Err(BrushImportRefusal::MemoryBudget); }
    input.seek(SeekFrom::Start(0)).map_err(|_| BrushImportRefusal::Unreadable)?;
    let mut prefix = vec![0u8; (size as usize).min(8192)];
    input.read_exact(&mut prefix).map_err(|_| BrushImportRefusal::Unreadable)?;
    input.seek(SeekFrom::Start(0)).map_err(|_| BrushImportRefusal::Unreadable)?;
    let read = match detect_brush_format(&prefix, source_name) {
        Some(BrushFileFormat::Abr) => {
            let mut bytes = Vec::with_capacity(size as usize);
            input.read_to_end(&mut bytes).map_err(|_| BrushImportRefusal::Unreadable)?;
            read_abr(&bytes, source_name, budget, cancelled)
        }
        Some(BrushFileFormat::Sut) => {
            let mut bytes = Vec::with_capacity(size as usize);
            input.read_to_end(&mut bytes).map_err(|_| BrushImportRefusal::Unreadable)?;
            read_sut(&bytes, source_name, document_ppi, budget, cancelled)
        }
        Some(BrushFileFormat::Procreate) => read_procreate(input, source_name, budget, cancelled),
        None if prefix.starts_with(b"PK\x03\x04") && is_procreate_zip(input) => {
            read_procreate(input, source_name, budget, cancelled)
        }
        _ => return read_capybrushes(input, budget, cancelled),
    };
    read.map(|read| read.imported)
}

pub(super) fn stamp_brush_base() -> BTreeMap<String, f32> {
    BTreeMap::from([
        ("opacity".into(), 1.0),
        ("roundness".into(), 1.0),
        ("squash_direction".into(), 0.0),
        ("angle".into(), 0.0),
        ("angle_follow".into(), 0.0),
        ("grain_depth".into(), 0.0),
        ("size@pressure".into(), 0.0),
        ("flow@pressure".into(), 0.0),
        ("overlap".into(), BrushAccumulation::Uniform as u8 as f32),
    ])
}

pub(super) fn normalize_angle_radians(mut rad: f32) -> f32 {
    let tau = std::f32::consts::TAU;
    let pi = std::f32::consts::PI;
    rad = (rad + pi).rem_euclid(tau) - pi;
    rad.clamp(-pi, pi)
}

pub(super) fn normalize_capy_curve(points: &[(f32, f32)]) -> Option<Vec<[f32; 2]>> {
    if points.len() < 2 { return None; }
    let mut out: Vec<[f32; 2]> = points.iter().map(|&(x, y)| [x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)]).collect();
    out.sort_by(|a, b| a[0].total_cmp(&b[0]));
    if out.first().is_some_and(|p| p[0] > 0.0) { out.insert(0, [0.0, out[0][1]]); }
    if out.last().is_some_and(|p| p[0] < 1.0) { let y = out[out.len() - 1][1]; out.push([1.0, y]); }
    out.dedup_by(|later, earlier| later[0] == earlier[0]);
    if out.len() > 32 {
        let last = *out.last()?;
        let step = (out.len() - 1) as f32 / 31.0;
        let mut sampled: Vec<[f32; 2]> = (0..31).map(|i| out[(i as f32 * step).round() as usize]).collect();
        sampled.push(last);
        out = sampled;
    }
    if out.len() < 2 { return None; }
    out[0][0] = 0.0;
    let last_idx = out.len() - 1;
    out[last_idx][0] = 1.0;
    if out.iter().all(|p| (p[0] - p[1]).abs() < 1e-3) {
        return Some(LINEAR_CURVE.to_vec());
    }
    out.windows(2).all(|w| w[0][0] < w[1][0]).then_some(out)
}

pub(super) const LINEAR_CURVE: [[f32; 2]; 2] = [[0.0, 0.0], [1.0, 1.0]];
pub(super) const FALLING_CURVE: [[f32; 2]; 2] = [[0.0, 1.0], [1.0, 0.0]];
const FLATTEST_TIP: f32 = 0.02;
const ASPECT_CURVE_STEPS: usize = 40;

pub(super) fn largest_brush_size() -> f32 {
    layer_ui::NumericControl::brush_size().max as f32
}

pub(super) fn input_curves<'a>(
    input: PenInput,
    shared: Option<&'a [[f32; 2]]>,
    responses: impl IntoIterator<Item = (&'a str, &'a [[f32; 2]])>,
) -> CurveOverrides {
    let responses: Vec<_> = responses.into_iter().collect();
    let shared = shared
        .or_else(|| responses.iter().map(|&(_, points)| points).find(|points| !same_curve_points(points, &LINEAR_CURVE)))
        .unwrap_or(&LINEAR_CURVE);
    let mut curves = CurveOverrides::new();
    if !same_curve_points(shared, &LINEAR_CURVE) {
        curves.insert(BrushCurveKey::Input(input), CurveChoice::Points(shared.to_vec()));
    }
    for (key, points) in responses {
        if !same_curve_points(points, shared) && let Some(key) = BrushCurveKey::parse(key) {
            curves.insert(key, CurveChoice::Points(points.to_vec()));
        }
    }
    curves
}

pub(super) fn sampled_effect(by: Input, range: [f64; 2], mult: impl Fn(f32) -> f32) -> Option<Effect> {
    let samples: Vec<f32> = (0..=ASPECT_CURVE_STEPS).map(|step| mult(step as f32 / ASPECT_CURVE_STEPS as f32)).collect();
    let (lo, hi) = samples.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    if (hi - lo) <= 1e-6 {
        return ((lo - 1.0).abs() > 1e-6).then_some(Effect::Value(f64::from(lo)));
    }
    let points = samples.iter().enumerate()
        .map(|(step, &v)| [step as f64 / ASPECT_CURVE_STEPS as f64, f64::from(((v - lo) / (hi - lo)).clamp(0.0, 1.0))])
        .collect();
    Some(Effect::Driven(Response { by, range, curve: Some(Curve { points, straight: true }) }, [f64::from(lo), f64::from(hi)]))
}

pub(super) fn flatten_aspect_rules(recipe: &mut Recipe) {
    recipe.main.rules.retain_mut(|rule| {
        if rule.target != "aspect" || rule.how != How::Multiply { return true; }
        let Effect::Driven(response, [low, high]) = &rule.effect else { return true };
        let rise = response.curve.as_ref().map(|curve| {
            let pts: Vec<[f32; 2]> = curve.points.iter().map(|&[x, y]| [x as f32, y as f32]).collect();
            layer_core::RuleCurve::new(&pts, curve.straight)
        });
        let (least, span) = (*low as f32, (*high - *low) as f32);
        let Some(effect) = sampled_effect(response.by, response.range, |x| {
            let y = rise.as_ref().map_or(x, |curve| curve.sample(x)).clamp(0.0, 1.0);
            1.0 / (least + span * y).clamp(FLATTEST_TIP, 1.0)
        }) else { return false };
        rule.effect = effect;
        true
    });
}

pub(super) fn grain_contrast(steepness: f32) -> f32 {
    if steepness > 1.0 { (1.0 - 1.0 / steepness) / 0.9 } else { steepness - 1.0 }
}

#[derive(Clone, Copy)]
pub(super) struct GrainLevels {
    slope: f32,
    mid: f32,
}

impl GrainLevels {
    pub(super) fn from_shift(inverted: bool, steepness: f32, shift: f32) -> Self {
        if steepness <= 0.0 {
            return Self { slope: 0.0, mid: (0.5 + shift).clamp(0.0, 1.0) };
        }
        let slope = if inverted { -steepness } else { steepness };
        Self { slope, mid: 0.5 - shift / slope }
    }

    pub(super) fn of_clip_studio(brightness: f32, contrast: f32, inverted: bool) -> Self {
        if contrast <= -1.0 {
            return Self { slope: 0.0, mid: 0.5 };
        }
        let steepness = if contrast < 0.0 { 1.0 + contrast } else if contrast >= 1.0 { f32::INFINITY } else { 1.0 / (1.0 - contrast) };
        Self { slope: if inverted { -steepness } else { steepness }, mid: 0.5 + 0.5 * brightness }
    }

    pub(super) fn affine(self, scale: f32, add: f32) -> Self {
        if self.slope == 0.0 {
            return Self { slope: 0.0, mid: (scale * self.mid + add).clamp(0.0, 1.0) };
        }
        if scale == 0.0 {
            return Self { slope: 0.0, mid: add.clamp(0.0, 1.0) };
        }
        let slope = scale * self.slope;
        Self { slope, mid: self.mid + (0.5 * (1.0 - scale) - add) / slope }
    }

    pub(super) fn swapped(self, stretch: f32, lift: f32) -> Self {
        self.affine(-stretch, 1.0 + lift)
    }

    pub(super) fn capped_at_zero(self) -> Self {
        self.swapped(1.0, 0.0).capped_at_one().swapped(1.0, 0.0)
    }

    fn constant(self) -> Option<f32> {
        if self.slope == 0.0 { return Some(self.mid.clamp(0.0, 1.0)); }
        if self.slope.is_infinite() {
            if self.mid <= 0.0 { return Some(f32::from(self.slope > 0.0)); }
            if self.mid >= 1.0 { return Some(f32::from(self.slope < 0.0)); }
            return None;
        }
        let (y0, y1) = (self.slope * -self.mid + 0.5, self.slope * (1.0 - self.mid) + 0.5);
        if y0 <= 0.0 && y1 <= 0.0 { Some(0.0) } else if y0 >= 1.0 && y1 >= 1.0 { Some(1.0) } else { None }
    }

    pub(super) fn capped_at_one(self) -> Self {
        if let Some(level) = self.constant() { return Self { slope: 0.0, mid: level }; }
        if self.slope.is_finite() && self.slope * -self.mid <= 0.5 && self.slope * (1.0 - self.mid) <= 0.5 {
            return self;
        }
        let rising = self.slope > 0.0;
        if rising && self.mid > 0.0 { return Self { slope: 0.5 / (1.0 - self.mid), mid: self.mid }; }
        if !rising && self.mid < 1.0 { return Self { slope: -0.5 / self.mid, mid: self.mid }; }
        let edge = (if rising { self.slope * -self.mid } else { self.slope * (1.0 - self.mid) } + 0.5).clamp(0.0, 1.0);
        let span = 1.0 - edge;
        if span <= 0.0 { Self { slope: 0.0, mid: 1.0 } }
        else if rising { Self { slope: span, mid: (0.5 - edge) / span } }
        else { Self { slope: -span, mid: 1.0 - (0.5 - edge) / span } }
    }

    pub(super) fn to_settings(self) -> (bool, f32, f32) {
        if let Some(level) = self.constant() { return (false, level - 0.5, -1.0); }
        let inverted = self.slope < 0.0;
        let offset = 0.5 - if inverted { 1.0 - self.mid } else { self.mid };
        let mut steepness = self.slope.abs().min(10.0);
        if offset.abs() * steepness > 1.0 { steepness = 1.0 / offset.abs(); }
        (inverted, (offset * steepness).clamp(-1.0, 1.0) + 0.0, grain_contrast(steepness).clamp(-1.0, 1.0) + 0.0)
    }

    pub(super) fn write_settings(self, settings: &mut BTreeMap<String, f32>, mode: GrainBlendMode, depth: f32) {
        let (inverted, brightness, contrast) = self.to_settings();
        settings.extend([
            ("grain_mode".into(), f32::from(mode as u8)),
            ("grain_depth".into(), depth.clamp(0.0, 1.0)),
            ("grain_invert".into(), f32::from(u8::from(inverted))),
            ("grain_brightness".into(), brightness),
            ("grain_contrast".into(), contrast),
        ]);
    }
}

pub(super) fn push_note(notes: &mut Vec<BrushImportNote>, note: BrushImportNote) {
    if !notes.contains(&note) { notes.push(note); }
}

pub(super) fn ensure_folder_set(
    folder_path: &[String],
    sets: &mut Vec<PackSet>,
    by_path: &mut HashMap<String, PortableId>,
) -> Option<PortableSetRef> {
    if folder_path.is_empty() { return None; }
    let key = folder_path.join(" / ");
    if let Some(&uid) = by_path.get(&key) { return Some(PortableSetRef::Own(uid)); }
    let name: String = key.trim().chars().take(SET_NAME_LIMIT).collect();
    if name.is_empty() { return None; }
    let uid = PortableId::random();
    sets.push(PackSet { uid, tool: Tool::Brush, name, origin: None });
    by_path.insert(key, uid);
    Some(PortableSetRef::Own(uid))
}

fn box_resize_gray(w: u32, h: u32, pixels: &[u8], nw: u32, nh: u32) -> Vec<u8> {
    if w == nw && h == nh { return pixels.to_vec(); }
    let span = |i: u32, n: u32, m: u32| {
        let at = |k: u32| usize::try_from(u64::from(k) * u64::from(n) / u64::from(m)).unwrap_or(usize::MAX);
        (at(i), at(i + 1).max(at(i).saturating_add(1)).min(n as usize))
    };
    let mut out = vec![0u8; (nw as usize) * (nh as usize)];
    for y in 0..nh {
        let (y0, y1) = span(y, h, nh);
        for x in 0..nw {
            let (x0, x1) = span(x, w, nw);
            let (mut sum, mut cnt) = (0u64, 0u64);
            for yy in y0..y1 {
                let row = yy * w as usize;
                for xx in x0..x1 {
                    sum += u64::from(pixels.get(row + xx).copied().unwrap_or(0));
                    cnt += 1;
                }
            }
            out[(y * nw + x) as usize] = ((sum + cnt / 2) / cnt.max(1)).min(255) as u8;
        }
    }
    out
}

pub(super) fn store_square_tip_asset(
    side: u32, pixels: &[u8],
    assets: &mut BTreeMap<(BrushAssetKind, String), Vec<u8>>,
    budget: &mut BrushJobBudget,
) -> Result<String, BrushImportRefusal> {
    if side == 0 || pixels.len() != (side as usize).saturating_mul(side as usize) {
        return Err(BrushImportRefusal::InvalidImage);
    }
    let id = tip_identity(side, side, pixels);
    let key = (BrushAssetKind::Tip, id.clone());
    if let std::collections::btree_map::Entry::Vacant(e) = assets.entry(key) {
        let png = encode_tip_png(side, side, pixels).map_err(|_| BrushImportRefusal::InvalidImage)?;
        budget.charge_assets(1, png.len() as u64)?;
        e.insert(png);
    }
    Ok(tip_asset_id(&id))
}

pub(super) fn store_tip_picture_asset(
    kind: PictureKind, w: u32, h: u32, pixels: &[u8], max_side: u32,
    assets: &mut BTreeMap<(BrushAssetKind, String), Vec<u8>>,
    budget: &mut BrushJobBudget,
) -> Result<(String, bool), BrushImportRefusal> {
    let ch = kind.channels();
    let expected = (w as usize).saturating_mul(h as usize).saturating_mul(ch);
    if w == 0 || h == 0 || pixels.len() < expected {
        return Err(BrushImportRefusal::InvalidImage);
    }
    let cap = if kind == PictureKind::Gray { max_side } else { max_side.min(MAX_TIP_SIDE) };
    let max_dim = w.max(h);
    let downsampled = max_dim > cap;
    let side = max_dim.min(cap);
    let scale = f64::from(side) / f64::from(max_dim);
    let sw = (f64::from(w) * scale).round().clamp(1.0, f64::from(side)) as u32;
    let sh = (f64::from(h) * scale).round().clamp(1.0, f64::from(side)) as u32;
    let scaled = if kind == PictureKind::Gray {
        box_resize_gray(w, h, pixels, sw, sh)
    } else {
        resample_picture(kind, w, h, pixels, sw, sh)
    };
    let square = if sw == side && sh == side {
        scaled
    } else {
        let (ox, oy) = ((side - sw) as usize / 2, (side - sh) as usize / 2);
        let row_bytes = sw as usize * ch;
        let mut buf = vec![0u8; (side as usize) * (side as usize) * ch];
        for y in 0..sh as usize {
            let dst = ((oy + y) * side as usize + ox) * ch;
            buf[dst..dst + row_bytes].copy_from_slice(&scaled[y * row_bytes..(y + 1) * row_bytes]);
        }
        buf
    };
    let id = picture_identity(kind, side, side, &square);
    let key = (BrushAssetKind::Tip, id.clone());
    if let std::collections::btree_map::Entry::Vacant(e) = assets.entry(key) {
        let png = encode_tip_picture_png(kind, side, side, &square).map_err(|_| BrushImportRefusal::InvalidImage)?;
        budget.charge_assets(1, png.len() as u64)?;
        e.insert(png);
    }
    Ok((tip_asset_id(&id), downsampled))
}

pub(super) fn store_tip_asset(
    w: u32, h: u32, pixels: &[u8], max_side: u32,
    assets: &mut BTreeMap<(BrushAssetKind, String), Vec<u8>>,
    budget: &mut BrushJobBudget,
) -> Result<(String, bool), BrushImportRefusal> {
    store_tip_picture_asset(PictureKind::Gray, w, h, pixels, max_side, assets, budget)
}

pub(super) fn paper_extent(w: u32, h: u32) -> (u32, u32) {
    let max_dim = w.max(h);
    if max_dim <= MAX_PAPER_IMAGE_EXTENT { return (w, h); }
    let scale = f64::from(MAX_PAPER_IMAGE_EXTENT) / f64::from(max_dim);
    let side = |v: u32| (f64::from(v) * scale).round().clamp(1.0, f64::from(MAX_PAPER_IMAGE_EXTENT)) as u32;
    (side(w), side(h))
}

pub(super) fn texture_scale_factor(source: (u32, u32), stored: (u32, u32)) -> f32 {
    source.0.max(source.1) as f32 / stored.0.max(stored.1).max(1) as f32
}

pub(super) fn store_texture_picture_asset(
    kind: PictureKind, w: u32, h: u32, pixels: &[u8],
    assets: &mut BTreeMap<(BrushAssetKind, String), Vec<u8>>,
    budget: &mut BrushJobBudget,
) -> Result<String, BrushImportRefusal> {
    if kind == PictureKind::Gray {
        return store_texture_asset(w, h, pixels, assets, budget);
    }
    let ch = kind.channels();
    let expected = (w as usize).saturating_mul(h as usize).saturating_mul(ch);
    let texels = u64::from(w).saturating_mul(u64::from(h));
    if w == 0 || h == 0 || w > MAX_PAPER_IMAGE_EXTENT || h > MAX_PAPER_IMAGE_EXTENT
        || texels > MAX_COLOR_STRIP_TEXELS || pixels.len() != expected
    {
        return Err(BrushImportRefusal::InvalidImage);
    }
    let id = picture_identity(kind, w, h, pixels);
    let key = (BrushAssetKind::Texture, id.clone());
    if let std::collections::btree_map::Entry::Vacant(e) = assets.entry(key) {
        let png = encode_strip_picture_png(kind, w, h, pixels).map_err(|_| BrushImportRefusal::InvalidImage)?;
        budget.charge_assets(1, png.len() as u64)?;
        e.insert(png);
    }
    Ok(paper_asset_id(&id))
}

pub(super) fn store_texture_asset(
    w: u32, h: u32, pixels: &[u8],
    assets: &mut BTreeMap<(BrushAssetKind, String), Vec<u8>>,
    budget: &mut BrushJobBudget,
) -> Result<String, BrushImportRefusal> {
    if w == 0 || h == 0 || pixels.len() < (w as usize).saturating_mul(h as usize) {
        return Err(BrushImportRefusal::InvalidImage);
    }
    let (tw, th) = paper_extent(w, h);
    let gray = if (tw, th) == (w, h) { pixels[..(w as usize) * (h as usize)].to_vec() } else { box_resize_gray(w, h, pixels, tw, th) };
    let interp = SourceInterpretation {
        channels: SourceChannels::Gray, depth: SampleDepth::U8, profile: Default::default(), profile_assumed: false,
    };
    let mut builder = SourceBuilder::new([tw, th], interp, 1 << 26).map_err(|_| BrushImportRefusal::InvalidImage)?;
    for row in gray.chunks_exact(tw as usize) { builder.push_row(row).map_err(|_| BrushImportRefusal::InvalidImage)?; }
    let mut source = builder.finish().map_err(|_| BrushImportRefusal::InvalidImage)?;
    source.resolution = Some(ImageResolution::ppi(300));
    let id = paper_identity(&source).map_err(|_| BrushImportRefusal::InvalidImage)?;
    let key = (BrushAssetKind::Texture, id.clone());
    if let std::collections::btree_map::Entry::Vacant(e) = assets.entry(key) {
        let png = encode_paper_png(&source).map_err(|_| BrushImportRefusal::InvalidImage)?;
        budget.charge_assets(1, png.len() as u64)?;
        e.insert(png);
    }
    Ok(paper_asset_id(&id))
}

type Assets = BTreeMap<(BrushAssetKind, String), Vec<u8>>;
type PictureNames = HashMap<(BrushAssetKind, String), String>;

const IMPORTER_VERSION: &str = "1";

impl ReadBrushes {
    fn convert(
        &mut self,
        brush: &mut PackBrush,
        assets: &Assets,
        picture_names: &mut PictureNames,
        budget: &mut BrushJobBudget,
    ) -> Result<Recipe, BrushImportRefusal> {
        self.convert_with(brush, assets, picture_names, budget, |_| {})
    }

    fn convert_with(
        &mut self,
        brush: &mut PackBrush,
        assets: &Assets,
        picture_names: &mut PictureNames,
        budget: &mut BrushJobBudget,
        adjust: impl FnOnce(&mut layer_core::BrushSnapshot),
    ) -> Result<Recipe, BrushImportRefusal> {
        if brush.texture.as_ref().is_some_and(|texture| *texture != SavedBrushTexture::Off) {
            for key in ["grain_brightness", "grain_contrast"] { brush.settings.entry(key.into()).or_insert(0.0); }
        }
        let mut snapshot = brush.to_snapshot().map_err(|_| BrushImportRefusal::DamagedFile)?;
        adjust(&mut snapshot);
        if !layer_engine::shows_stroke_tail(&snapshot) {
            snapshot.stabilization.strength = *brush.settings.entry("smoothing_strength".into()).or_insert(0.0);
        }
        let texture = snapshot.grain.as_ref().and_then(|grain| grain.texture.as_ref());
        let mut names = HashMap::new();
        for asset in snapshot.tip.assets().iter().chain(texture.filter(|asset| !is_builtin_paper_asset(&asset.0))) {
            let name = if let Some(name) = built_in_picture_name(&asset.0) { name.to_owned() } else {
                let tip = tip_id_from_asset(&asset.0).map(|id| (BrushAssetKind::Tip, id));
                let (kind, id) = tip.or_else(|| Some((BrushAssetKind::Texture, paper_id_from_asset(&asset.0)?))).ok_or(BrushImportRefusal::MissingAsset)?;
                let key = (kind, id.into());
                if let Some(name) = picture_names.get(&key) {
                    name.clone()
                } else {
                    let png = assets.get(&key).ok_or(BrushImportRefusal::MissingAsset)?;
                    let name = sha256_hex(png);
                    if !self.pictures.contains_key(&name) {
                        budget.charge_bytes(png.len() as u64)?;
                        self.pictures.insert(name.clone(), png.clone());
                    }
                    picture_names.insert(key, name.clone());
                    name
                }
            };
            names.insert(asset, name);
        }
        Ok(recipe::from_snapshot(&snapshot, &brush.uid.to_string(), &brush.name, recipe::Tool::Brush, &|asset| names[asset].clone()).recipe)
    }
}

fn named(app: &str, values: values::Values, ids: impl IntoIterator<Item = String>) -> Option<Source> {
    let mut seen = BTreeSet::new();
    let images = ids.into_iter().filter(|id| seen.insert(id.clone())).map(|id| [id, String::new()]).collect();
    source(app, Original { values, images, missing: Vec::new() }, None)
}

fn lossless_png(extent: [u32; 2], channels: SourceChannels, depth: SampleDepth, pixels: &[u8]) -> Option<Vec<u8>> {
    let interpretation = SourceInterpretation { channels, depth, profile: Default::default(), profile_assumed: true };
    let mut png = Vec::new();
    write_png_rows(&mut png, extent, &interpretation, &DeliveryMetadata::default(), |y, row| {
        let start = y as usize * row.len();
        row.copy_from_slice(pixels.get(start..start + row.len()).ok_or("The picture is too short")?);
        Ok(())
    }).ok()?;
    Some(png)
}

fn source(app: &str, original: Original, second: Option<Original>) -> Option<Source> {
    Some(Source { app: app.into(), importer: IMPORTER_VERSION.into(), original, second })
}

fn imported_brush(name: String, settings: BTreeMap<String, f32>, tip: SavedBrushTip) -> PackBrush {
    PackBrush {
        uid: PortableId::random(), base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush), name, set: None, settings,
        colors: BTreeMap::new(), curves: BTreeMap::new(), tip: Some(tip), second_tip: None, texture: None, brush_type: None, options: None, meta: None,
    }
}

fn finish_import(
    mut manifest: BrushArchiveManifest, mut assets: Assets, notes: Vec<BrushImportNote>, mut imported: ReadBrushes,
) -> Result<ReadBrushArchive, BrushImportRefusal> {
    let required = manifest.required_assets();
    assets.retain(|asset, _| required.contains(asset));
    manifest.assets = assets.iter().map(|((kind, id), png)| PackAsset {
        kind: *kind, id: id.clone(), path: canonical_asset_path(*kind, id), sha256: sha256_hex(png), bytes: png.len() as u64,
    }).collect();
    manifest.validate().map_err(manifest_refusal)?;
    imported.notes.clone_from(&notes);
    imported.pack.name.clone_from(&manifest.name);
    imported.pack.sets = manifest.sets.iter().map(|set| PackedSet { id: set.uid, name: set.name.clone(), tool: set.tool, origin: set.origin, show_under: None }).collect();
    for (told, brush) in imported.pack.brushes.iter_mut().zip(&manifest.brushes) {
        told.set = manifest.sets.iter().position(|set| brush.set == Some(PortableSetRef::Own(set.uid)));
        told.meta = BrushMeta { source_file: None, ..brush.meta.clone().unwrap_or_default() };
    }
    let used = imported.pack.pictures();
    imported.pictures.retain(|name, _| used.contains_key(name) && recipe::built_in_picture(name).is_none());
    Ok(ReadBrushArchive { manifest, assets, notes, imported })
}
