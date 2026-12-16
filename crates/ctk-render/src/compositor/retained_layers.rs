use std::hash::{DefaultHasher, Hash, Hasher};

use ctk_scene::{
    ClipId, DrawCmd, EffectId, PixelRect, Rect, RetainedLayer, SceneExtract, SceneTransaction, Size, f32_key,
};

use super::{CUSTOM_CACHE_IDLE_FRAMES, PassTarget, ResolvedClip, UiRenderer, resolve_cached_clip};
use crate::layer_cache::LayerHandle;

const MAX_LAYER_EXTENT: u32 = 4096;

struct LayerRaster {
    handle: LayerHandle,
    revision: u64,
    signature: u64,
    scale_bits: u32,
    space: crate::ChromeWorkingSpace,
    offset: [f32; 2],
    extent: [u32; 2],
}

#[derive(Default)]
pub(super) struct RetainedLayerState {
    origin: Option<[f32; 2]>,
    revision: u64,
    signature: Option<u64>,
    raster: Option<LayerRaster>,
    frame: u64,
}

pub(super) struct LayerBlit {
    pub(super) start: usize,
    pub(super) end: usize,
    handle: LayerHandle,
    dest: Rect,
    extent: [u32; 2],
    clip: Option<ClipId>,
    effect: EffectId,
}

pub(super) fn blit_covers(blits: &[LayerBlit], cmd_idx: usize) -> bool {
    blits.iter().any(|blit| (blit.start..blit.end).contains(&cmd_idx))
}

fn is_contrast_glass(cmd: &DrawCmd) -> bool {
    matches!(cmd, DrawCmd::GlassPanel { contrast: Some(_), .. } | DrawCmd::GlassPath { contrast: Some(_), .. })
}

fn samples_backdrop(tx: &SceneTransaction, cmd_idx: usize, cmd: &DrawCmd, punches: &[crate::GlassPunch]) -> bool {
    punches.binary_search_by_key(&cmd_idx, |p| p.cmd_idx).is_ok()
        || (tx.display_list.glass_fallback_weight > 0.0 && tx.display_list.glass_fallback_weight < 1.0 && is_contrast_glass(cmd))
}

fn layer_signature(tx: &SceneTransaction, layer: &RetainedLayer, textures: u64, punches: &[crate::GlassPunch]) -> Option<u64> {
    let base = tx.effects.effective_opacity(layer.effect);
    if base <= 0.0 {
        return None;
    }
    let origin = tx.transforms.world_offset(layer.transform);
    let mut hasher = DefaultHasher::new();
    textures.hash(&mut hasher);
    let mut previous = None;
    for (offset, cmd) in tx.display_list.commands.get(layer.commands())?.iter().enumerate() {
        if samples_backdrop(tx, layer.start + offset, cmd, punches) {
            return None;
        }
        if is_contrast_glass(cmd) {
            f32_key(tx.display_list.glass_fallback_weight).hash(&mut hasher);
        }
        let properties = (cmd.transform(), cmd.clip(), cmd.effect());
        if previous.replace(properties) == Some(properties) {
            continue;
        }
        let (transform, clip, effect) = properties;
        let [x, y] = tx.transforms.world_offset(transform);
        let [sx, sy] = tx.transforms.world_scale(transform);
        let clip = clip.filter(|&id| Some(id) != layer.clip).and_then(|id| tx.clips.resolved(id, &tx.transforms));
        let clip = clip.map(|(rect, radii)| (rect.translate(-origin[0], -origin[1]).to_array(), radii.0));
        let opacity = tx.effects.effective_opacity(effect) / base;
        [x - origin[0], y - origin[1], sx, sy, opacity].map(f32_key).hash(&mut hasher);
        clip.map(|(rect, radii)| (rect.map(f32_key), radii.map(f32_key))).hash(&mut hasher);
    }
    Some(hasher.finish())
}

fn visible_bounds(tx: &SceneTransaction, commands: &[DrawCmd]) -> Rect {
    commands.iter().fold(Rect::ZERO, |bounds, cmd| {
        let world = cmd.world_bounds(&tx.transforms);
        let clipped = cmd.clip().and_then(|id| tx.clips.resolved(id, &tx.transforms))
            .map_or(world, |(clip, _)| world.intersect(clip));
        bounds.union(clipped)
    })
}

impl UiRenderer {
    pub(super) fn plan_retained_layers(
        &mut self, device: &wgpu::Device, queue: &wgpu::Queue, tx: &SceneTransaction, frame_allocs: &mut u64,
    ) {
        self.layer_blits.clear();
        let scale = tx.display_list.scale.max(0.1);
        let frame = self.layer_cache.frame();
        let mut layers: Vec<&RetainedLayer> = tx.display_list.layers.iter().collect();
        layers.sort_by_key(|layer| (layer.start, std::cmp::Reverse(layer.end)));
        let mut covered = 0;
        for layer in layers {
            if layer.start < covered {
                continue;
            }
            let [x, y] = super::device_offset(&tx.transforms, layer.transform, scale);
            let origin = [x * scale, y * scale];
            let state = self.retained_layers.entry(layer.id).or_default();
            let moved = state.origin.is_some_and(|previous| previous != origin);
            let straddles_split = self.glass_classification.elevated.iter().any(|e| layer.start < e.split_idx && e.split_idx < layer.end);
            let signature = (!straddles_split && (moved || state.raster.is_some()))
                .then(|| layer_signature(tx, layer, self.texture_generation, &self.glass_classification.punches))
                .flatten();
            let stable = state.revision == layer.revision && signature.is_some() && state.signature == signature;
            (state.origin, state.revision, state.signature, state.frame) = (Some(origin), layer.revision, signature, frame);
            let current = state.raster.as_ref().is_some_and(|raster| {
                raster.revision == layer.revision && Some(raster.signature) == signature
                    && raster.scale_bits == f32_key(scale) && raster.space == self.working_space
            });
            let reuse = moved && stable;
            if !(reuse && current) && let Some(stale) = state.raster.take() {
                self.layer_cache.release(stale.handle.id);
            }
            if !reuse {
                continue;
            }
            if !current {
                let raster = signature.and_then(|signature| {
                    self.bake_layer(device, queue, tx, layer, (origin, signature), frame_allocs)
                });
                self.retained_layers.entry(layer.id).or_default().raster = raster;
            }
            let Some(raster) = self.retained_layers.get(&layer.id).and_then(|state| state.raster.as_ref()) else {
                continue;
            };
            let dest = Rect::new(
                origin[0] + raster.offset[0], origin[1] + raster.offset[1], raster.extent[0] as f32, raster.extent[1] as f32,
            );
            self.layer_blits.push(LayerBlit {
                start: layer.start, end: layer.end, handle: raster.handle, dest, extent: raster.extent,
                clip: layer.clip, effect: layer.effect,
            });
            covered = layer.end;
        }
        let cache = &mut self.layer_cache;
        self.retained_layers.retain(|_, state| {
            let live = state.frame + CUSTOM_CACHE_IDLE_FRAMES >= frame;
            if let Some(raster) = state.raster.as_ref().filter(|_| !live) {
                cache.release(raster.handle.id);
            }
            live
        });
    }

    fn bake_layer(
        &mut self, device: &wgpu::Device, queue: &wgpu::Queue, tx: &SceneTransaction, layer: &RetainedLayer,
        (origin, signature): ([f32; 2], u64), frame_allocs: &mut u64,
    ) -> Option<LayerRaster> {
        if self.pipelines.format == wgpu::TextureFormat::Rgb10a2Unorm {
            return None;
        }
        let scale = tx.display_list.scale.max(0.1);
        let commands = tx.display_list.commands.get(layer.commands())?;
        let px = visible_bounds(tx, commands).scale(scale);
        if px.is_empty() {
            return None;
        }
        let (x0, y0) = (px.x.floor() - 1.0, px.y.floor() - 1.0);
        let (width, height) = ((px.max_x().ceil() + 1.0 - x0) as u32, (px.max_y().ceil() + 1.0 - y0) as u32);
        let format = self.pipelines.format;
        if width > MAX_LAYER_EXTENT || height > MAX_LAYER_EXTENT
            || !self.layer_cache.can_acquire_within_budget(width, height, format)
        {
            return None;
        }
        let allocs = self.layer_cache.alloc_count();
        let handle = self.layer_cache.acquire(device, width, height, format);
        *frame_allocs += self.layer_cache.alloc_count() - allocs;
        let mut extract = SceneExtract::new(tx, [x0 / scale, y0 / scale], Size::new(width as f32 / scale, height as f32 / scale))
            .within(layer.clip, layer.effect);
        commands.iter().for_each(|cmd| extract.push(cmd.clone()));
        let child = extract.finish();
        let extent = [handle.bucket_width, handle.bucket_height];
        self.emit_scene(device, queue, &child, extent, None, &[], frame_allocs);
        self.upload_scene(device, queue, frame_allocs);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("ui retained layer bake") });
        let view = self.layer_cache.view(handle.id)?;
        let redraw = [PixelRect::full(extent)];
        self.encode_pass(&mut encoder, PassTarget { view, redraw_rects: &redraw, is_full: true }, None);
        queue.submit(Some(encoder.finish()));
        self.ensure_layer_bind_group(device, handle.id);
        Some(LayerRaster {
            handle, revision: layer.revision, signature, scale_bits: f32_key(scale), space: self.working_space,
            offset: [x0 - origin[0], y0 - origin[1]], extent: [width, height],
        })
    }

    pub(super) fn emit_layer_blit(
        &mut self, blit: &LayerBlit, tx: &SceneTransaction, target_extent: [u32; 2], damage_cull: Option<PixelRect>,
    ) {
        let opacity = tx.effects.effective_opacity(blit.effect);
        let resolved = resolve_cached_clip(&self.resolved_clips, blit.clip, blit.dest);
        let px_rect = blit.dest.to_pixel_rect(1.0, target_extent);
        if opacity <= 0.0 || matches!(resolved, ResolvedClip::Culled) || px_rect.is_empty()
            || damage_cull.is_some_and(|cull| px_rect.intersect(cull).is_empty())
        {
            return;
        }
        let Some((clip_rect, clip_radii)) = resolved.to_shader_clip() else { return };
        self.emit_cached_layer_blit(blit.handle, blit.dest, blit.extent, opacity, clip_rect, clip_radii, px_rect);
    }
}
