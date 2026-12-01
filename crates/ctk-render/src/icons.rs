use std::collections::HashMap;

use etagere::{AtlasAllocator, size2};
use resvg::tiny_skia;
use resvg::usvg;

pub const ICON_ATLAS_SIZE: u32 = 1024;
const ICON_PADDING: u32 = 1;

const BUILTIN_ICONS: &[(&str, &str, &str)] = include!(concat!(env!("OUT_DIR"), "/builtin_icons.rs"));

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
];

fn resolve_icon_alias(name: &str) -> &str {
    match name {
        "list-add-symbolic" => "add-layer",
        "folder-new-symbolic" | "folder-symbolic" => "folder",
        "insert-image-symbolic" => "image",
        "user-trash-symbolic" => "delete",
        "system-search-symbolic" => "search",
        "edit-undo-symbolic" => "undo",
        "document-edit-symbolic" => "pencil",
        "pan-down-symbolic" | "pan-up-symbolic" | "pan-end-symbolic" => "chevron-down",
        "view-refresh-symbolic" => "rotate-right",
        "zoom-in-symbolic" => "zoom-in",
        "zoom-out-symbolic" => "zoom-out",
        other => other,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IconEntry {
    pub uv: [f32; 4],
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct IconKey {
    name: &'static str,
    size_px: u32,
}

pub struct IconAtlas {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    allocator: AtlasAllocator,
    svgs: HashMap<&'static str, &'static str>,
    entries: HashMap<IconKey, IconEntry>,
    raster_count: u64,
}

impl IconAtlas {
    pub fn new(device: &wgpu::Device) -> Self {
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
        let mut svgs = HashMap::with_capacity(BUILTIN_ICONS.len() * 2 + WINDOW_CONTROL_ICONS.len());
        for &(short, stem, svg) in BUILTIN_ICONS {
            svgs.insert(short, svg);
            svgs.insert(stem, svg);
        }
        for &(name, svg) in WINDOW_CONTROL_ICONS {
            svgs.entry(name).or_insert(svg);
        }
        Self {
            texture,
            view,
            allocator: AtlasAllocator::new(size2(ICON_ATLAS_SIZE as i32, ICON_ATLAS_SIZE as i32)),
            svgs,
            entries: HashMap::new(),
            raster_count: 0,
        }
    }

    pub fn register_svg(&mut self, name: &'static str, svg: &'static str) {
        self.svgs.insert(name, svg);
    }

    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }

    pub fn raster_count(&self) -> u64 {
        self.raster_count
    }

    pub fn estimated_bytes(&self) -> u64 {
        u64::from(ICON_ATLAS_SIZE) * u64::from(ICON_ATLAS_SIZE) * 4
    }

    pub fn get_or_rasterize(
        &mut self,
        queue: &wgpu::Queue,
        name: &'static str,
        size_px: u32,
    ) -> Option<IconEntry> {
        let size_px = size_px.clamp(1, 256);
        let key = IconKey { name, size_px };
        if let Some(&entry) = self.entries.get(&key) {
            return Some(entry);
        }

        let alias = resolve_icon_alias(name);
        let stripped = alias
            .strip_prefix("layer-")
            .unwrap_or(alias)
            .strip_suffix("-symbolic")
            .unwrap_or(alias);
        let svg_src = self
            .svgs
            .get(alias)
            .or_else(|| self.svgs.get(stripped))
            .copied()
            .or_else(|| {
                let dashed = stripped.replace('_', "-");
                self.svgs.get(dashed.as_str()).copied()
            })
            .or_else(|| {
                let underscored = stripped.replace('-', "_");
                self.svgs.get(underscored.as_str()).copied()
            })?;
        let normalized = svg_src.replace("currentColor", "#ffffff");
        let options = usvg::Options::default();
        let tree = usvg::Tree::from_str(&normalized, &options).ok()?;
        let tree_size = tree.size();
        let max_dim = tree_size.width().max(tree_size.height()).max(1e-3);
        let scale = size_px as f32 / max_dim;
        let dx = (size_px as f32 - tree_size.width() * scale) * 0.5;
        let dy = (size_px as f32 - tree_size.height() * scale) * 0.5;

        let mut pixmap = tiny_skia::Pixmap::new(size_px, size_px)?;
        let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(dx, dy);
        resvg::render(&tree, transform, &mut pixmap.as_mut());

        let alloc_w = size_px + ICON_PADDING * 2;
        let alloc_h = size_px + ICON_PADDING * 2;
        let alloc = self
            .allocator
            .allocate(size2(alloc_w as i32, alloc_h as i32))?;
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
            width: size_px,
            height: size_px,
        };
        self.entries.insert(key, entry);
        self.raster_count = self.raster_count.saturating_add(1);
        Some(entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_control_svgs_parse_and_rasterize_with_visible_pixels() {
        for &(name, svg) in WINDOW_CONTROL_ICONS {
            let normalized = svg.replace("currentColor", "#ffffff");
            let tree = usvg::Tree::from_str(&normalized, &usvg::Options::default())
                .unwrap_or_else(|e| panic!("{name} SVG failed to parse: {e}"));
            let mut pixmap = tiny_skia::Pixmap::new(16, 16).unwrap();
            resvg::render(&tree, tiny_skia::Transform::identity(), &mut pixmap.as_mut());
            let opaque = pixmap.data().chunks_exact(4).filter(|px| px[3] > 0).count();
            assert!(opaque > 0, "{name} rasterized empty");
        }
        assert!(BUILTIN_ICONS.iter().any(|&(short, _, _)| short == "window-close"));
    }
}
