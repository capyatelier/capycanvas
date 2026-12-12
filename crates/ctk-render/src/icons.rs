use std::collections::HashMap;
use std::sync::Arc;

use ctk_scene::IconId;
use etagere::{AllocId, AtlasAllocator, Size, size2};
use resvg::tiny_skia;
use resvg::usvg;

const ICON_ATLAS_SIZE: u32 = 1024;
const ICON_PADDING: u32 = 1;
const ATLAS_ICON_MAX_PX: u32 = 256;
const LARGE_ICON_MAX_PX: u32 = 2048;
const LARGE_ICON_TEXTURE_BASE: u64 = 1 << 62;

const WINDOW_CONTROL_ICONS: &[(&str, &str)] = &[
    (
        "window-minimize",
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path fill="currentColor" d="M4 9.75h8v1.5H4z"/></svg>"#,
    ),
    (
        "window-maximize",
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round" d="M4.75 4.75h6.5v6.5h-6.5z"/></svg>"#,
    ),
    (
        "window-restore",
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round" d="M4.25 6.25h5.5v5.5h-5.5zM6.25 6.25V4.25h5.5v5.5h-2"/></svg>"#,
    ),
    (
        "window-caption-minimize",
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path fill="currentColor" d="M3 7.5h10v1H3z"/></svg>"#,
    ),
    (
        "window-caption-maximize",
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><rect x="3.5" y="3.5" width="9" height="9" rx="1" fill="none" stroke="currentColor"/></svg>"#,
    ),
    (
        "window-caption-restore",
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><g fill="none" stroke="currentColor"><rect x="3.5" y="5.5" width="7" height="7" rx="1"/><path d="M5.5 3.5h6a1 1 0 0 1 1 1v6"/></g></svg>"#,
    ),
    (
        "window-breeze-minimize",
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 18 18"><path d="M4 7l5 5l5-5" fill="none" stroke="currentColor" stroke-linecap="round"/></svg>"#,
    ),
    (
        "window-breeze-maximize",
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 18 18"><path d="M4 11l5-5l5 5" fill="none" stroke="currentColor" stroke-linecap="round"/></svg>"#,
    ),
    (
        "window-breeze-restore",
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 18 18"><path d="M4 9l5-5l5 5l-5 5z" fill="none" stroke="currentColor" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "window-breeze-close",
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 18 18"><path d="M5 5l8 8m0-8l-8 8" fill="none" stroke="currentColor" stroke-linecap="round"/></svg>"#,
    ),
    (
        "window-caption-close",
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path fill="none" stroke="currentColor" d="M3.5 3.5l9 9m0-9l-9 9"/></svg>"#,
    ),
];

pub trait IconSet: Send + Sync + 'static {
    fn svg(&self, name: &str) -> Option<&'static str>;

    fn svg_for_id(&self, icon: IconId) -> Option<&'static str> {
        self.svg(icon.as_str())
    }
    fn resolve(&self, icon: IconId) -> Option<&'static str> {
        self.svg_for_id(icon).or_else(|| window_control_svg(icon.as_str()))
    }
}

fn window_control_svg(name: &str) -> Option<&'static str> {
    WINDOW_CONTROL_ICONS
        .iter()
        .find_map(|&(control, svg)| (control == name).then_some(svg))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct IconEntry {
    pub(crate) uv: [f32; 4],
    pub(crate) texture_id: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct IconKey {
    icon: IconId,
    size_px: u32,
    ink: Option<[u8; 3]>,
}

struct Slot {
    entry: IconEntry,
    alloc: AllocId,
    used: u64,
}

struct LargeSlot {
    entry: IconEntry,
    used: u64,
}

fn has_own_colors(svg: &str) -> bool {
    ["fill=\"#", "stroke=\"#", "fill:#", "stroke:#"].iter().any(|attribute| svg.contains(attribute))
}

fn tinted_svg(svg: &str, ink: Option<[u8; 3]>) -> String {
    let [r, g, b] = ink.unwrap_or([255; 3]);
    svg.replace("currentColor", &format!("#{r:02x}{g:02x}{b:02x}"))
}

pub(crate) struct IconAtlas {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    allocator: AtlasAllocator,
    icons: Option<Arc<dyn IconSet>>,
    entries: HashMap<IconKey, Slot>,
    large: HashMap<IconKey, LargeSlot>,
    created: Vec<(u64, wgpu::TextureView)>,
    released: Vec<u64>,
    next_large: u64,
    raster_count: u64,
    frame: u64,
}

fn rasterize(svg: &str, size_px: u32, ink: Option<[u8; 3]>) -> Option<tiny_skia::Pixmap> {
    let tree = usvg::Tree::from_str(&tinted_svg(svg, ink), &usvg::Options::default()).ok()?;
    let tree_size = tree.size();
    let max_dim = tree_size.width().max(tree_size.height()).max(1e-3);
    let scale = size_px as f32 / max_dim;
    let dx = (size_px as f32 - tree_size.width() * scale) * 0.5;
    let dy = (size_px as f32 - tree_size.height() * scale) * 0.5;
    let mut pixmap = tiny_skia::Pixmap::new(size_px, size_px)?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale).post_translate(dx, dy), &mut pixmap.as_mut());
    Some(pixmap)
}

impl IconAtlas {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ui icon atlas"),
            size: wgpu::Extent3d {
                width: ICON_ATLAS_SIZE,
                height: ICON_ATLAS_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            texture,
            view,
            allocator: AtlasAllocator::new(size2(ICON_ATLAS_SIZE as i32, ICON_ATLAS_SIZE as i32)),
            icons: None,
            entries: HashMap::new(),
            large: HashMap::new(),
            created: Vec::new(),
            released: Vec::new(),
            next_large: 0,
            raster_count: 0,
            frame: 0,
        }
    }

    pub(crate) fn register(&mut self, icons: Arc<dyn IconSet>) {
        self.icons = Some(icons);
        self.entries.clear();
        self.allocator.clear();
        self.created.clear();
        self.released.extend(self.large.drain().map(|(_, slot)| slot.entry.texture_id));
    }

    pub(crate) fn take_created(&mut self) -> Vec<(u64, wgpu::TextureView)> {
        std::mem::take(&mut self.created)
    }

    pub(crate) fn take_released(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.released)
    }

    fn insert_large(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, key: IconKey, pixmap: &tiny_skia::Pixmap) -> IconEntry {
        let stale: Vec<IconKey> = self.large.iter().filter(|(_, slot)| slot.used < self.frame).map(|(&key, _)| key).collect();
        for key in stale {
            if let Some(slot) = self.large.remove(&key) {
                self.released.push(slot.entry.texture_id);
            }
        }
        let extent = wgpu::Extent3d { width: key.size_px, height: key.size_px, depth_or_array_layers: 1 };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ui large icon"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            texture.as_image_copy(),
            pixmap.data(),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(key.size_px * 4), rows_per_image: Some(key.size_px) },
            extent,
        );
        let entry = IconEntry { uv: [0.0, 0.0, 1.0, 1.0], texture_id: LARGE_ICON_TEXTURE_BASE + self.next_large };
        self.next_large += 1;
        self.created.push((entry.texture_id, texture.create_view(&wgpu::TextureViewDescriptor::default())));
        self.large.insert(key, LargeSlot { entry, used: self.frame });
        self.raster_count = self.raster_count.saturating_add(1);
        entry
    }

    pub(crate) fn begin_frame(&mut self) {
        self.frame += 1;
    }

    fn allocate(&mut self, size: Size) -> Option<etagere::Allocation> {
        loop {
            if let Some(alloc) = self.allocator.allocate(size) {
                return Some(alloc);
            }
            let stale = self.entries.iter().filter(|(_, slot)| slot.used < self.frame).min_by_key(|(_, slot)| slot.used).map(|(&key, _)| key)?;
            let slot = self.entries.remove(&stale)?;
            self.allocator.deallocate(slot.alloc);
        }
    }

    pub(crate) fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    pub(crate) fn estimated_bytes(&self) -> u64 {
        u64::from(ICON_ATLAS_SIZE) * u64::from(ICON_ATLAS_SIZE) * 4
    }

    #[cfg(test)]
    pub(crate) fn raster_count(&self) -> u64 {
        self.raster_count
    }

    pub(crate) fn get_or_rasterize(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        icon: IconId,
        size_px: u32,
        tint: [f32; 4],
    ) -> Option<(IconEntry, bool)> {
        let size_px = size_px.clamp(1, LARGE_ICON_MAX_PX);
        let svg_src = self.icons.as_ref().map_or_else(|| window_control_svg(icon.as_str()), |icons| icons.resolve(icon))?;
        let ink = has_own_colors(svg_src).then(|| [0, 1, 2].map(|i| (tint[i].clamp(0.0, 1.0) * 255.0).round() as u8));
        let key = IconKey { icon, size_px, ink };
        if let Some(slot) = self.entries.get_mut(&key) {
            slot.used = self.frame;
            return Some((slot.entry, ink.is_some()));
        }
        if let Some(slot) = self.large.get_mut(&key) {
            slot.used = self.frame;
            return Some((slot.entry, ink.is_some()));
        }
        let pixmap = rasterize(svg_src, size_px, ink)?;
        if size_px > ATLAS_ICON_MAX_PX {
            return Some((self.insert_large(device, queue, key, &pixmap), ink.is_some()));
        }

        let alloc_w = size_px + ICON_PADDING * 2;
        let alloc_h = size_px + ICON_PADDING * 2;
        let alloc = self.allocate(size2(alloc_w as i32, alloc_h as i32))?;
        let x = alloc.rectangle.min.x as u32 + ICON_PADDING;
        let y = alloc.rectangle.min.y as u32 + ICON_PADDING;

        let mut padded = vec![0u8; (alloc_w * alloc_h * 4) as usize];
        let src = pixmap.data();
        for row in 0..size_px {
            let src_start = (row * size_px * 4) as usize;
            let dst_start = (((row + ICON_PADDING) * alloc_w + ICON_PADDING) * 4) as usize;
            padded[dst_start..dst_start + (size_px * 4) as usize]
                .copy_from_slice(&src[src_start..src_start + (size_px * 4) as usize]);
        }

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: alloc.rectangle.min.x as u32,
                    y: alloc.rectangle.min.y as u32,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &padded,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(alloc_w * 4),
                rows_per_image: Some(alloc_h),
            },
            wgpu::Extent3d {
                width: alloc_w,
                height: alloc_h,
                depth_or_array_layers: 1,
            },
        );

        let inv = 1.0 / ICON_ATLAS_SIZE as f32;
        let entry = IconEntry {
            uv: [
                x as f32 * inv,
                y as f32 * inv,
                (x + size_px) as f32 * inv,
                (y + size_px) as f32 * inv,
            ],
            texture_id: 0,
        };
        self.entries.insert(key, Slot { entry, alloc: alloc.id, used: self.frame });
        self.raster_count = self.raster_count.saturating_add(1);
        Some((entry, ink.is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multicolor_icons_keep_their_own_colors_and_ink_only_current_color() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><circle fill="#33d17a" cx="8" cy="8" r="5.5"/><circle fill="none" stroke="currentColor" stroke-width="1.5" cx="8" cy="8" r="5.5"/></svg>"##;
        assert!(has_own_colors(svg));
        assert!(!has_own_colors(WINDOW_CONTROL_ICONS[0].1));
        let tree = usvg::Tree::from_str(&tinted_svg(svg, Some([46, 46, 50])), &usvg::Options::default()).unwrap();
        let mut pixmap = tiny_skia::Pixmap::new(16, 16).unwrap();
        resvg::render(&tree, tiny_skia::Transform::identity(), &mut pixmap.as_mut());
        let px = |x: u32, y: u32| pixmap.pixel(x, y).unwrap().demultiply();
        let center = px(8, 8);
        assert_eq!([center.red(), center.green(), center.blue()], [0x33, 0xd1, 0x7a]);
        let ring = px(8, 2);
        assert!(ring.red() < 80 && ring.green() < 80 && ring.alpha() > 200, "ring takes the ink: {ring:?}");
    }

    #[test]
    fn window_control_svgs_parse_and_rasterize_with_visible_pixels() {
        for &(name, svg) in WINDOW_CONTROL_ICONS {
            let normalized = svg.replace("currentColor", "#ffffff");
            let tree = usvg::Tree::from_str(&normalized, &usvg::Options::default())
                .unwrap_or_else(|e| panic!("{name} SVG failed to parse: {e}"));
            let mut pixmap = tiny_skia::Pixmap::new(16, 16).unwrap();
            resvg::render(&tree, tiny_skia::Transform::identity(), &mut pixmap.as_mut());
            let opaque = pixmap.data().as_chunks::<4>().0.iter().filter(|px| px[3] > 0).count();
            assert!(opaque > 0, "{name} rasterized empty");
            assert_eq!(window_control_svg(name), Some(svg));
        }
        assert_eq!(window_control_svg("window-close"), None);
    }
}
