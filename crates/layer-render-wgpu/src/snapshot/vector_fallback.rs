use super::*;
use layer_core::authored::{Affine64, Image, Occurrence, OccurrenceContent, SceneSnapshot, VectorHandle, vector::{VectorObject, WeakVectorObject}};

const FALLBACK_MAX_EXTENT: u32 = 4096;
const FALLBACK_CACHE_BYTES: usize = 64 * 1024 * 1024;
const FALLBACK_CACHE_ENTRIES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VectorFallbackCapture { CarryOn, Cancelled }

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct FallbackKey {
    content: layer_core::raster::ContentStamp,
    transform: [u64; 6],
    slots_hash: u64,
    grid: Option<([u32; 2], [u64; 6])>,
    color: layer_core::color::DocumentColor,
    blend: layer_core::BlendSpace,
}

fn hash_vector_slots(object: &VectorObject) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    object.slots().len().hash(&mut h);
    for slot in object.slots().iter() {
        std::mem::discriminant(slot).hash(&mut h);
        match slot {
            layer_core::authored::vector::Slot::Image(img) => img.id().hash(&mut h),
            layer_core::authored::vector::Slot::TextStory(r)
            | layer_core::authored::vector::Slot::TextResult(r) => r.id().hash(&mut h),
            layer_core::authored::vector::Slot::Resource(r) => r.id.hash(&mut h),
        }
    }
    h.finish()
}

fn fallback_grid(object: &VectorObject) -> Result<Option<([u32; 2], Affine64)>, String> {
    let Some([x0, y0, x1, y1]) = object.bounds() else {
        return Ok(None);
    };
    let limit = f64::from(FALLBACK_MAX_EXTENT.min(layer_core::MAX_EXTENT));
    let min = [x0.floor() - 1., y0.floor() - 1.];
    let max = [x1.ceil() + 1., y1.ceil() + 1.];
    let span = [(max[0] - min[0]).max(2.), (max[1] - min[1]).max(2.)];
    let mut step = 1.0f64;
    while {
        let w = (span[0] / step).ceil();
        let h = (span[1] / step).ceil();
        w > limit || h > limit || w * h * 16. > package_preview::PREVIEW_PIXEL_BYTES as f64
    } {
        step *= 2.0;
        if !step.is_finite() {
            return Err("Vector fallback extent exceeds admission".into());
        }
    }
    let extent = [(span[0] / step).ceil().max(2.) as u32, (span[1] / step).ceil().max(2.) as u32];
    let hf = Affine64([step, 0., 0., step, min[0], min[1]]).canonical();
    Ok(Some((extent, hf)))
}

struct CachedFallback {
    owner: WeakVectorObject,
    image: Image,
    anchor: Affine64,
    bytes: usize,
    used: u64,
}

#[derive(Default)]
pub(crate) struct FallbackCache {
    entries: HashMap<FallbackKey, CachedFallback>,
    total_bytes: usize,
    clock: u64,
    #[cfg(test)]
    renders: u64,
}
impl FallbackCache {
    fn prune(&mut self) {
        self.entries.retain(|_, entry| {
            let alive = entry.owner.alive();
            if !alive {
                self.total_bytes = self.total_bytes.saturating_sub(entry.bytes);
            }
            alive
        });
    }
    fn get(&mut self, key: &FallbackKey) -> Option<(Image, Affine64)> {
        self.prune();
        self.clock += 1;
        let used = self.clock;
        let entry = self.entries.get_mut(key)?;
        entry.used = used;
        Some((entry.image.clone(), entry.anchor))
    }
    fn insert(&mut self, key: FallbackKey, owner: WeakVectorObject, image: Image, anchor: Affine64) {
        self.prune();
        let bytes: usize = image.tiles.values().map(|tile| tile.compressed_len()).sum();
        if let Some(previous) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(previous.bytes);
        }
        if bytes > FALLBACK_CACHE_BYTES {
            return;
        }
        self.clock += 1;
        let used = self.clock;
        while (self.total_bytes + bytes > FALLBACK_CACHE_BYTES || self.entries.len() >= FALLBACK_CACHE_ENTRIES)
            && let Some(oldest) = self.entries.iter().min_by_key(|(_, entry)| entry.used).map(|(key, _)| key.clone())
        {
            if let Some(removed) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
            }
        }
        self.total_bytes += bytes;
        self.entries.insert(key, CachedFallback { owner, image, anchor, bytes, used });
    }
}

impl SnapshotGpu {
    #[cfg(test)]
    pub fn vector_fallback_renders(&self) -> u64 {
        self.device.vector_fallbacks.lock().unwrap().renders
    }

    #[cfg(test)]
    pub fn vector_fallback_cache_len(&self) -> usize {
        let mut cache = self.device.vector_fallbacks.lock().unwrap();
        cache.prune();
        cache.entries.len()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn capture_vector_fallbacks(&self, capture: &mut ArtworkCapture, cancelled: &AtomicBool) -> VectorFallbackCapture {
        pollster::block_on(self.capture_vector_fallbacks_async(capture, cancelled))
    }

    pub async fn capture_vector_fallbacks_async(&self, capture: &mut ArtworkCapture, cancelled: &AtomicBool) -> VectorFallbackCapture {
        let needed: Vec<VectorHandle> = capture.artwork.vectors.iter()
            .filter(|(_, _, object)| object.needs_fallback_capture())
            .map(|(handle, _, _)| handle)
            .collect();
        if needed.is_empty() {
            return if cancelled.load(Ordering::Relaxed) { VectorFallbackCapture::Cancelled } else { VectorFallbackCapture::CarryOn };
        }
        if cancelled.load(Ordering::Relaxed) { return VectorFallbackCapture::Cancelled; }
        let Some(composition) = capture.artwork.compositions.get(capture.artwork.root).cloned() else {
            return VectorFallbackCapture::CarryOn;
        };
        let mut artwork = (*capture.artwork).clone();
        let mut changed = false;
        for handle in needed {
            if cancelled.load(Ordering::Relaxed) { return VectorFallbackCapture::Cancelled; }
            let Some(object) = artwork.vectors.get(handle).cloned() else { continue; };
            let grid = fallback_grid(&object).ok().flatten().map(|(extent, hf)| (extent, hf.0.map(f64::to_bits)));
            let key = FallbackKey {
                content: object.content_version().identity(),
                transform: object.transform().0.map(f64::to_bits),
                slots_hash: hash_vector_slots(&object),
                grid,
                color: composition.color,
                blend: composition.blend,
            };
            let cached = self.device.vector_fallbacks.lock().unwrap().get(&key);
            let captured = match cached {
                Some(hit) => Some(hit),
                None if self.device.loss().error().is_some() => None,
                None => match self.render_vector_fallback(&object, composition.color, composition.blend, cancelled).await {
                    Ok((image, anchor)) => {
                        let mut cache = self.device.vector_fallbacks.lock().unwrap();
                        #[cfg(test)] { cache.renders += 1; }
                        cache.insert(key, object.weak(), image.clone(), anchor);
                        Some((image, anchor))
                    }
                    Err(_) => {
                        if cancelled.load(Ordering::Relaxed) { return VectorFallbackCapture::Cancelled; }
                        None
                    }
                },
            };
            if let Some((image, anchor)) = captured
                && let Ok(updated) = object.with_captured_fallback(image, anchor)
                && let Some(slot) = artwork.vectors.get_mut(handle)
            {
                *slot = updated;
                changed = true;
            }
        }
        if cancelled.load(Ordering::Relaxed) { return VectorFallbackCapture::Cancelled; }
        if changed { capture.artwork = Arc::new(artwork); }
        VectorFallbackCapture::CarryOn
    }

    async fn render_vector_fallback(
        &self,
        object: &VectorObject,
        color: layer_core::color::DocumentColor,
        blend: layer_core::BlendSpace,
        cancelled: &AtomicBool,
    ) -> Result<(Image, Affine64), String> {
        let check = || if cancelled.load(Ordering::Relaxed) { Err("Package operation cancelled".to_string()) } else { Ok(()) };
        check()?;
        let Some((extent, hf)) = fallback_grid(object)? else {
            return Ok((layer_core::authored::vector::clear_fallback_image(), Affine64::default()));
        };
        let hf_inv = hf.inverse().ok_or("Singular vector fallback grid")?;
        let anchor = object.inverse_transform().compose(hf).canonical();
        anchor.validate().map_err(|e| e.to_string())?;
        let render_transform = hf_inv.compose(object.transform()).canonical();
        render_transform.validate().map_err(|e| e.to_string())?;
        let mut temp = layer_core::Artwork::new(extent).map_err(|e| e.to_string())?;
        {
            let root = temp.compositions.get_mut(temp.root).ok_or("Missing fallback composition")?;
            root.color = color;
            root.blend = blend;
        }
        let rendered = object.with_transform(render_transform).map_err(str::to_string)?;
        let vector = temp.vectors.insert(layer_core::PortableId::random(), rendered).map_err(|e| e.to_string())?;
        let occurrence = temp.occurrences.insert(
            layer_core::PortableId::random(),
            Occurrence::new(OccurrenceContent::Vector(vector), "Fallback"),
        ).map_err(|e| e.to_string())?;
        let stack = temp.compositions.get(temp.root).unwrap().result;
        temp.stacks.get_mut(stack).unwrap().entries.push(occurrence);
        let index = Arc::new(SceneIndex::build(&temp).map_err(|e| e.to_string())?);
        #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "Shared scene ownership includes single-threaded Wasm Liquify fields"))]
        let scene = Arc::new(SceneSnapshot::new(temp, index, 0, 1, Default::default()));
        let mut snapshot = SnapshotRenderer::construct_async(scene, SceneScope::All, CaptureControl::default(), self)
            .await
            .map_err(|e| e.to_string())?;
        snapshot.planned_pixel_bytes = package_preview::PREVIEW_PIXEL_BYTES;
        let mut rows = layer_color::SourceRows::new(layer_color::ClipRows {
            extent,
            origin: [0, 0],
            color: snapshot.color(),
            resolution: None,
            rendition: None,
            source: true,
            limit: layer_color::photo::PhotoMemoryBudget::from_limit(layer_core::MemoryBudget::process().import_headroom_bytes()).encode_bytes,
        })?;
        let region = [0, 0, extent[0], extent[1]];
        let mut row = 0;
        while row < extent[1] {
            check()?;
            let (count, mut pixels) = snapshot.read_window_band_async(region, row).await.map_err(|e| e.to_string())?;
            rows.push(&mut pixels)?;
            row += count;
        }
        check()?;
        let source = Arc::new(rows.finish()?);
        Ok((Image::new(source), anchor))
    }
}
