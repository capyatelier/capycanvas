use super::*;

pub(super) struct PreparedMask {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) pixels: std::sync::Arc<[u8]>,
    pub(super) outline: Option<std::sync::Arc<layer_render::TipOutline>>,
}
type Generate = fn(&'static str) -> Result<PreparedMask, GpuRasterError>;

type PreparedPixels = std::sync::Mutex<Option<Result<PreparedMask, GpuRasterError>>>;
struct Mask {
    id: AssetId,
    pixels: Deferred<PreparedPixels>,
    requested: bool,
    uploaded: bool,
}
pub(super) struct Masks(Vec<Mask>);
impl Masks {
    pub fn new() -> Self {
        Self(
            builtin_masks()
                .filter(|(id, _)| *id != WHITE_MASK_ASSET)
                .map(|(id, generate)| Mask {
                    id: AssetId::from(id),
                    pixels: Deferred::independent(move || std::sync::Mutex::new(Some(generate(id)))),
                    requested: false,
                    uploaded: false,
                })
                .collect(),
        )
    }
    pub fn style(
        &mut self,
        compiler: &compile::Scope,
        style: &layer_render::DabStyle,
        priority: startup::Class,
    ) {
        let key = WgpuRasterizer::texture_set_key(style);
        for id in style
            .tip
            .assets()
            .iter()
            .chain(crate::stamp::second_tip_assets(style))
            .cloned()
            .chain([key.primary, key.grain, key.transport])
        {
            if let Some(mask) = self.0.iter_mut().find(|m| m.id == id) {
                mask.requested = true;
                compiler.require([&mask.pixels], priority);
            }
        }
    }
    pub fn generates(&self, id: &AssetId) -> bool {
        self.0.iter().any(|mask| mask.id == *id)
    }
    pub fn ready(&self) -> bool { self.0.iter().all(|m| !m.requested || m.uploaded) }
    pub fn remaining(&self) -> usize { self.0.iter().filter(|m| m.requested && !m.uploaded).count() }
    pub fn take_ready(&mut self) -> Result<Vec<(AssetId, PreparedMask)>, GpuRasterError> {
        let mut ready = Vec::new();
        for mask in &mut self.0 {
            if !mask.uploaded
                && mask.pixels.ready()
                && let Some(result) = mask.pixels.compile().lock().unwrap().take()
            {
                ready.push((mask.id.clone(), result?));
                mask.uploaded = true;
            }
        }
        Ok(ready)
    }
}

// Recipes are cheap to enumerate. Procedural textures are generated only when
// selected by the startup dependency queue (or immediately by eager hosts).
pub(super) fn builtin_masks() -> impl Iterator<Item = (&'static str, Generate)> {
    let tables: [(&'static str, Generate); 3] = [
        (WHITE_MASK_ASSET, |_| Ok(PreparedMask { width: 1, height: 1, pixels: vec![255].into(), outline: None })),
        (bristle_table::HAIRS_ASSET, |_| {
            let (width, height, pixels) = bristle_table::hairs();
            Ok(PreparedMask { width, height, pixels: pixels.into(), outline: None })
        }),
        (bristle_table::FIELD_ASSET, |_| {
            let (width, height, pixels) = bristle_table::field();
            Ok(PreparedMask { width, height, pixels: pixels.into(), outline: None })
        }),
    ];
    let tip: Generate = |asset| {
        let (width, height, pixels) = layer_core::tip_masks::builtin_tip_pixels(asset).expect("built-in tip");
        let outline = std::sync::Arc::new(layer_render::mask_outline(width, height, width, &pixels));
        Ok(PreparedMask { width, height, pixels: pixels.into(), outline: Some(outline) })
    };
    let texture: Generate = |asset| {
        let (width, height, pixels) = layer_core::tip_masks::builtin_stroke_texture_pixels(asset).expect("built-in stroke texture");
        Ok(PreparedMask { width, height, pixels: pixels.into(), outline: None })
    };
    tables
        .into_iter()
        .chain(layer_core::tip_masks::BUILTIN_TIPS.iter().map(move |&asset| (asset, tip)))
        .chain(layer_core::tip_masks::builtin_stroke_textures().map(move |asset| (asset, texture)))
}

#[cfg(test)]
#[path = "builtin_masks_tests.rs"]
mod tests;
