use std::collections::HashMap;

pub const LAYER_BUCKET_PX: u32 = 128;
const DEFAULT_BUDGET_BYTES: u64 = 64 * 1024 * 1024;

pub const fn bucket_size(dim: u32) -> u32 {
    let d = if dim == 0 { 1 } else { dim };
    d.div_ceil(LAYER_BUCKET_PX) * LAYER_BUCKET_PX
}

fn bytes_per_pixel(format: wgpu::TextureFormat) -> u64 {
    match format {
        wgpu::TextureFormat::R8Unorm => 1,
        wgpu::TextureFormat::Rg8Unorm => 2,
        wgpu::TextureFormat::Rgba16Float => 8,
        wgpu::TextureFormat::Rgba32Float => 16,
        _ => 4,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LayerHandle {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub bucket_width: u32,
    pub bucket_height: u32,
    pub format: wgpu::TextureFormat,
}

struct CachedLayer {
    id: u64,
    bucket_width: u32,
    bucket_height: u32,
    format: wgpu::TextureFormat,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    in_use: bool,
    last_used_frame: u64,
    bytes: u64,
}

pub struct LayerCache {
    entries: HashMap<u64, CachedLayer>,
    next_id: u64,
    frame: u64,
    alloc_count: u64,
    total_bytes: u64,
    budget_bytes: u64,
}

impl Default for LayerCache {
    fn default() -> Self {
        Self::new(DEFAULT_BUDGET_BYTES)
    }
}

impl LayerCache {
    pub fn new(budget_bytes: u64) -> Self {
        Self {
            entries: HashMap::new(),
            next_id: 1,
            frame: 0,
            alloc_count: 0,
            total_bytes: 0,
            budget_bytes,
        }
    }

    pub fn begin_frame(&mut self) {
        self.frame = self.frame.saturating_add(1);
    }

    pub fn frame(&self) -> u64 {
        self.frame
    }

    pub fn touch(&mut self, id: u64) {
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.last_used_frame = self.frame;
        }
    }

    pub fn contains(&self, id: u64) -> bool {
        self.entries.contains_key(&id)
    }

    pub fn acquire(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> LayerHandle {
        let bw = bucket_size(width);
        let bh = bucket_size(height);

        let reuse_id = self
            .entries
            .values()
            .filter(|e| {
                !e.in_use && e.bucket_width == bw && e.bucket_height == bh && e.format == format
            })
            .max_by_key(|e| e.last_used_frame)
            .map(|e| e.id);

        if let Some(id) = reuse_id {
            let entry = self.entries.get_mut(&id).unwrap();
            entry.in_use = true;
            entry.last_used_frame = self.frame;
            self.evict_over_budget();
            return LayerHandle {
                id,
                width,
                height,
                bucket_width: bw,
                bucket_height: bh,
                format,
            };
        }

        let bytes = u64::from(bw) * u64::from(bh) * bytes_per_pixel(format);
        self.evict_to(self.budget_bytes.saturating_sub(bytes));

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ui layer cache"),
            size: wgpu::Extent3d {
                width: bw,
                height: bh,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.alloc_count = self.alloc_count.saturating_add(1);
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        self.entries.insert(
            id,
            CachedLayer {
                id,
                bucket_width: bw,
                bucket_height: bh,
                format,
                texture,
                view,
                in_use: true,
                last_used_frame: self.frame,
                bytes,
            },
        );
        self.evict_over_budget();

        LayerHandle {
            id,
            width,
            height,
            bucket_width: bw,
            bucket_height: bh,
            format,
        }
    }

    pub fn budget_bytes(&self) -> u64 {
        self.budget_bytes
    }

    pub fn in_use_bytes(&self) -> u64 {
        self.entries
            .values()
            .filter(|e| e.in_use)
            .map(|e| e.bytes)
            .sum()
    }

    pub fn can_acquire_within_budget(
        &self,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> bool {
        let bw = bucket_size(width);
        let bh = bucket_size(height);
        let bytes = u64::from(bw) * u64::from(bh) * bytes_per_pixel(format);
        self.in_use_bytes().saturating_add(bytes) <= self.budget_bytes
    }

    pub fn release(&mut self, id: u64) {
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.in_use = false;
        }
    }

    pub fn release_all(&mut self) {
        for entry in self.entries.values_mut() {
            entry.in_use = false;
        }
    }

    pub fn texture(&self, id: u64) -> Option<&wgpu::Texture> {
        self.entries.get(&id).map(|e| &e.texture)
    }

    pub fn view(&self, id: u64) -> Option<&wgpu::TextureView> {
        self.entries.get(&id).map(|e| &e.view)
    }

    pub fn alloc_count(&self) -> u64 {
        self.alloc_count
    }

    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn evict_over_budget(&mut self) {
        self.evict_to(self.budget_bytes);
    }

    pub fn evict_idle(&mut self, max_idle_frames: u64) {
        let cutoff = self.frame.saturating_sub(max_idle_frames);
        let total_bytes = &mut self.total_bytes;
        self.entries.retain(|_, e| {
            if !e.in_use && e.last_used_frame < cutoff {
                *total_bytes = total_bytes.saturating_sub(e.bytes);
                false
            } else {
                true
            }
        });
    }

    fn evict_to(&mut self, max_bytes: u64) {
        while self.total_bytes > max_bytes {
            let victim = self
                .entries
                .values()
                .filter(|e| !e.in_use)
                .min_by_key(|e| e.last_used_frame)
                .map(|e| e.id);
            let Some(id) = victim else {
                break;
            };
            if let Some(removed) = self.entries.remove(&id) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
            }
        }
    }
}
