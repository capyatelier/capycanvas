use super::*;
use layer_core::brush_pictures::{BrushPictures, LatePicture, brush_pictures};

#[derive(Clone)]
pub(super) struct PreparedMask {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) pixels: std::sync::Arc<[u8]>,
    pub(super) outline: Option<std::sync::Arc<layer_render::TipOutline>>,
}
type Generate = fn(&'static str) -> Result<PreparedMask, GpuRasterError>;

type PreparedPixels = std::sync::Mutex<Option<Result<PreparedMask, GpuRasterError>>>;
enum Pixels {
    Here(Deferred<PreparedPixels>),
    Later(&'static str, Option<std::sync::Arc<LatePicture>>),
}
struct Mask {
    id: AssetId,
    pixels: Pixels,
    requested: bool,
    selected: bool,
    uploaded: bool,
}
pub(super) struct Masks {
    pictures: &'static BrushPictures,
    masks: Vec<Mask>,
}
impl Default for Masks {
    fn default() -> Self { Self::new(brush_pictures()) }
}
impl Masks {
    pub fn new(pictures: &'static BrushPictures) -> Self {
        let masks = builtin_masks()
            .filter(|(id, _)| *id != WHITE_MASK_ASSET)
            .map(|(id, generate)| Mask {
                id: AssetId::from(id),
                pixels: if pictures.comes_later(id) { Pixels::Later(id, None) } else { Pixels::Here(prepared(id, move || generate(id))) },
                requested: false,
                selected: false,
                uploaded: false,
            })
            .collect();
        Self { pictures, masks }
    }
    pub fn set_wake(&self, wake: &std::sync::Arc<dyn Fn() + Send + Sync>) { self.pictures.wake_painter(wake); }
    pub fn reset_requests(&mut self) {
        for mask in &mut self.masks {
            mask.requested = false;
            mask.selected = false;
        }
    }
    pub fn style(
        &mut self,
        compiler: &compile::Scope,
        style: &layer_render::DabStyle,
        priority: startup::Class,
        generation: Option<u64>,
    ) {
        let key = WgpuRasterizer::texture_set_key(style);
        for id in style
            .tip
            .assets()
            .iter()
            .cloned()
            .chain(crate::stamp::second_tip_assets(style))
            .chain([key.primary, key.grain])
        {
            if let Some(mask) = self.masks.iter_mut().find(|m| m.id == id) {
                mask.requested = true;
                mask.selected |= generation.is_some();
                match (&mut mask.pixels, generation) {
                    (Pixels::Here(pixels), Some(generation)) => { compiler.require_generation([&*pixels], priority, generation); }
                    (Pixels::Here(pixels), None) => { compiler.require([&*pixels], priority); }
                    (Pixels::Later(_, Some(picture)), _) if picture.get().is_some() => {}
                    (Pixels::Later(asset, picture), _) => *picture = Some(self.pictures.want(asset)),
                }
            }
        }
    }
    pub fn generates(&self, id: &AssetId) -> bool {
        self.masks.iter().any(|mask| mask.id == *id)
    }
    pub fn idle(&self) -> bool { self.masks.iter().all(|m| !m.requested || m.uploaded) }
    pub fn ready(&self) -> bool { self.remaining() == 0 }
    pub fn remaining(&self) -> usize { self.masks.iter().filter(|m| m.selected && !m.uploaded).count() }
    pub fn take_ready(&mut self, compiler: &compile::Scope) -> Result<Vec<(AssetId, PreparedMask)>, GpuRasterError> {
        let mut ready = Vec::new();
        for mask in &mut self.masks {
            if let Pixels::Later(asset, Some(picture)) = &mask.pixels && let Some(png) = picture.get().cloned() {
                let pixels = prepared(asset, move || decoded(&png));
                compiler.require([&pixels], startup::BRUSH);
                mask.pixels = Pixels::Here(pixels);
            }
            if !mask.uploaded
                && let Pixels::Here(pixels) = &mask.pixels
                && pixels.ready()
                && let Some(result) = pixels.compile().lock().unwrap().take()
            {
                ready.push((mask.id.clone(), result?));
                mask.uploaded = true;
            }
        }
        Ok(ready)
    }
}

fn prepared(id: &'static str, make: impl FnOnce() -> Result<PreparedMask, GpuRasterError> + Send + 'static) -> Deferred<PreparedPixels> {
    Deferred::independent(move || std::sync::Mutex::new(Some(make().map(|mut mask| {
        if layer_core::tip_masks::BUILTIN_TIPS.contains(&id) {
            mask.outline = Some(std::sync::Arc::new(layer_render::mask_outline(mask.width, mask.height, mask.width, &mask.pixels)));
        }
        mask
    }))))
}

fn decoded(png: &[u8]) -> Result<PreparedMask, GpuRasterError> {
    let (width, height, pixels) = layer_core::tip_masks::decode_builtin_picture(png).map_err(|_| GpuRasterError::InvalidImage)?;
    Ok(PreparedMask { width, height, pixels: pixels.into(), outline: None })
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn all() -> &'static [(&'static str, PreparedMask)] {
    static MASKS: std::sync::LazyLock<Vec<(&'static str, PreparedMask)>> = std::sync::LazyLock::new(|| {
        builtin_masks().map(|(id, generate)| (id, generate(id).expect("built-in mask"))).collect()
    });
    &MASKS
}

// Recipes are cheap to enumerate. Procedural textures are generated only when
// selected by the startup dependency queue (or immediately by eager hosts).
pub(super) fn builtin_masks() -> impl Iterator<Item = (&'static str, Generate)> {
    let white: Generate = |_| Ok(PreparedMask { width: 1, height: 1, pixels: vec![255].into(), outline: None });
    let tip: Generate = |asset| {
        let (width, height, pixels) = layer_core::tip_masks::builtin_tip_pixels(asset).expect("built-in tip");
        Ok(PreparedMask { width, height, pixels: pixels.into(), outline: None })
    };
    let texture: Generate = |asset| {
        let (width, height, pixels) = layer_core::tip_masks::builtin_stroke_texture_pixels(asset).expect("built-in stroke texture");
        Ok(PreparedMask { width, height, pixels: pixels.into(), outline: None })
    };
    std::iter::once((WHITE_MASK_ASSET, white))
        .chain(layer_core::tip_masks::BUILTIN_TIPS.iter().map(move |&asset| (asset, tip)))
        .chain(layer_core::tip_masks::builtin_stroke_textures().map(move |asset| (asset, texture)))
}

#[cfg(test)]
#[path = "builtin_masks_tests.rs"]
mod tests;
