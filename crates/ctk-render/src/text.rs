use std::collections::HashMap;

use etagere::{AtlasAllocator, size2};
use ctk_scene::{Size, TextAlign, TextMeasurer, TextRun};
use parley::{
    Alignment, AlignmentOptions, FontContext, FontData, FontFamily, FontFamilyName, FontWeight,
    GenericFamily, Layout, LayoutContext, PositionedLayoutItem, StyleProperty,
};
use skrifa::bitmap::{BitmapData, BitmapStrikes, Origin as BitmapOrigin};
use skrifa::color::{
    Brush, ColorGlyphCollection, ColorPainter, ColorPalettes, ColorStop, CompositeMode, Extend,
    Transform as ColrTransform,
};
use skrifa::instance::{LocationRef, Size as FontSize};
use skrifa::outline::{DrawSettings, HintingInstance, HintingOptions, OutlinePen};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, GlyphId, MetadataProvider, OutlineGlyphCollection};
use zeno::{Command, Format, Mask, Origin, Point as ZenoPoint, Scratch, Vector};

const GLYPH_ATLAS_SIZE: u32 = 1024;
const GLYPH_PADDING: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CachedGlyph {
    pub(crate) uv: [f32; 4],
    pub(crate) bearing_x: f32,
    pub(crate) bearing_y: f32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) is_color: bool,
    pub(crate) empty: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ShapedGlyph {
    pub(crate) font_id: u32,
    pub(crate) glyph_id: u16,
    pub(crate) size_px: f32,
    pub(crate) x_px: f32,
    pub(crate) y_px: f32,
}

#[derive(Clone, Debug)]
pub(crate) struct ShapedText {
    pub(crate) glyphs: Vec<ShapedGlyph>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct TextCacheKey {
    text_key: u64,
    width_bits: u32,
    size_bits: u32,
    weight_bits: u32,
    scale_bits: u32,
    align: u8,
    max_lines: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct GlyphCacheKey {
    font_id: u32,
    glyph_id: u16,
    size_q: u32,
    subpixel_x: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct FontKey {
    blob_id: u64,
    index: u32,
}

struct ZenoPen {
    commands: Vec<Command>,
}

impl OutlinePen for ZenoPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.commands.push(Command::MoveTo(ZenoPoint::new(x, -y)));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.commands.push(Command::LineTo(ZenoPoint::new(x, -y)));
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.commands.push(Command::QuadTo(
            ZenoPoint::new(cx0, -cy0),
            ZenoPoint::new(x, -y),
        ));
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.commands.push(Command::CurveTo(
            ZenoPoint::new(cx0, -cy0),
            ZenoPoint::new(cx1, -cy1),
            ZenoPoint::new(x, -y),
        ));
    }

    fn close(&mut self) {
        self.commands.push(Command::Close);
    }
}

struct InternedFont {
    data: FontData,
    has_colr: bool,
    has_bitmap: bool,
}

/// Shapes text with the UI font stack. The renderer draws its glyphs and layout measures it,
/// so both agree on every line break and advance.
#[derive(Default)]
pub struct TextShaper {
    font_cx: FontContext,
    layout_cx: LayoutContext<()>,
}

impl TextShaper {
    pub(crate) fn layout(
        &mut self,
        text: &str,
        font_size: f32,
        font_weight: f32,
        scale: f32,
        align: TextAlign,
        max_width: Option<f32>,
    ) -> Layout<()> {
        let mut builder = self
            .layout_cx
            .ranged_builder(&mut self.font_cx, text, scale, true);
        builder.push_default(StyleProperty::FontSize(font_size));
        builder.push_default(StyleProperty::FontWeight(FontWeight::new(font_weight)));
        builder.push_default(StyleProperty::FontFamily(FontFamily::List(
            std::borrow::Cow::Borrowed(&[
                FontFamilyName::Generic(GenericFamily::SansSerif),
                FontFamilyName::Generic(GenericFamily::Emoji),
            ]),
        )));
        for range in emoji_byte_ranges(text) {
            builder.push(
                StyleProperty::FontFamily(FontFamily::List(std::borrow::Cow::Borrowed(&[
                    FontFamilyName::Generic(GenericFamily::Emoji),
                    FontFamilyName::Generic(GenericFamily::SansSerif),
                ]))),
                range,
            );
        }
        let mut layout: Layout<()> = builder.build(text);
        let alignment = match align {
            TextAlign::Start => Alignment::Start,
            TextAlign::Center => Alignment::Center,
            TextAlign::End => Alignment::End,
        };
        layout.set_alignment(alignment, AlignmentOptions::default());
        layout.break_all_lines(max_width);
        layout
    }
}

impl TextMeasurer for TextShaper {
    fn measure(&mut self, text: &str, font_size: f32, font_weight: f32, max_width: Option<f32>) -> Size {
        let layout = self.layout(text, font_size, font_weight, 1.0, TextAlign::Start, max_width);
        Size::new(layout.width(), layout.height())
    }
}

pub struct GlyphAtlas {
    alpha_texture: wgpu::Texture,
    alpha_view: wgpu::TextureView,
    alpha_allocator: AtlasAllocator,
    color_texture: wgpu::Texture,
    color_view: wgpu::TextureView,
    color_allocator: AtlasAllocator,
    shaper: TextShaper,
    zeno_scratch: Scratch,
    pen_commands: Vec<Command>,
    fonts: Vec<InternedFont>,
    font_lookup: HashMap<FontKey, u32>,
    hinting_instances: HashMap<(u32, u32), Option<HintingInstance>>,
    glyphs: HashMap<GlyphCacheKey, CachedGlyph>,
    layouts: HashMap<TextCacheKey, ShapedText>,
    shape_count: u64,
    raster_count: u64,
}

impl GlyphAtlas {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let alpha_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ui glyph alpha atlas"),
            size: wgpu::Extent3d {
                width: GLYPH_ATLAS_SIZE,
                height: GLYPH_ATLAS_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let alpha_view = alpha_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let color_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ui glyph color atlas"),
            size: wgpu::Extent3d {
                width: GLYPH_ATLAS_SIZE,
                height: GLYPH_ATLAS_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let color_view = color_texture.create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            alpha_texture,
            alpha_view,
            alpha_allocator: AtlasAllocator::new(size2(
                GLYPH_ATLAS_SIZE as i32,
                GLYPH_ATLAS_SIZE as i32,
            )),
            color_texture,
            color_view,
            color_allocator: AtlasAllocator::new(size2(
                GLYPH_ATLAS_SIZE as i32,
                GLYPH_ATLAS_SIZE as i32,
            )),
            shaper: TextShaper::default(),
            zeno_scratch: Scratch::new(),
            pen_commands: Vec::with_capacity(64),
            fonts: Vec::new(),
            font_lookup: HashMap::new(),
            hinting_instances: HashMap::new(),
            glyphs: HashMap::new(),
            layouts: HashMap::new(),
            shape_count: 0,
            raster_count: 0,
        }
    }

    pub(crate) fn alpha_view(&self) -> &wgpu::TextureView {
        &self.alpha_view
    }

    pub(crate) fn color_view(&self) -> &wgpu::TextureView {
        &self.color_view
    }

    pub fn shape_count(&self) -> u64 {
        self.shape_count
    }

    pub fn raster_count(&self) -> u64 {
        self.raster_count
    }

    pub(crate) fn estimated_bytes(&self) -> u64 {
        let pixels = u64::from(GLYPH_ATLAS_SIZE) * u64::from(GLYPH_ATLAS_SIZE);
        pixels + pixels * 4
    }

    pub(crate) fn shape_text_run(&mut self, run: &TextRun, scale: f32) -> &ShapedText {
        let max_width = if run.rect.width > 0.0 && run.rect.width.is_finite() {
            Some(run.rect.width * scale)
        } else {
            None
        };
        let key = TextCacheKey {
            text_key: run.text_key,
            width_bits: max_width.map_or(0, f32::to_bits),
            size_bits: run.font_size.to_bits(),
            weight_bits: run.font_weight.to_bits(),
            scale_bits: scale.to_bits(),
            align: match run.align {
                TextAlign::Start => 0,
                TextAlign::Center => 1,
                TextAlign::End => 2,
            },
            max_lines: run.max_lines.unwrap_or(0),
        };

        if !self.layouts.contains_key(&key) {
            if self.layouts.len() >= 4096 {
                self.layouts.clear();
            }
            let shaped = self.compute_layout(run, scale, max_width);
            self.layouts.insert(key, shaped);
            self.shape_count = self.shape_count.saturating_add(1);
        }
        self.layouts.get(&key).unwrap()
    }

    fn compute_layout(
        &mut self,
        run: &TextRun,
        scale: f32,
        max_width: Option<f32>,
    ) -> ShapedText {
        let layout = self.shaper.layout(
            run.text.as_ref(),
            run.font_size,
            run.font_weight,
            scale,
            run.align,
            max_width,
        );

        let mut glyphs = Vec::new();
        let max_lines = run.max_lines.unwrap_or(u32::MAX) as usize;
        let max_y = if run.rect.height > 0.0 && run.rect.height.is_finite() {
            Some(run.rect.height * scale + run.font_size * scale * 0.5)
        } else {
            None
        };

        for (line_idx, line) in layout.lines().enumerate() {
            if line_idx >= max_lines {
                break;
            }
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                    continue;
                };
                let font_data = glyph_run.run().font();
                let font_id = self.intern_font(font_data);
                let size_px = glyph_run.run().font_size();
                for glyph in glyph_run.positioned_glyphs() {
                    if glyph.id > u16::MAX as u32 {
                        continue;
                    }
                    if let Some(limit_x) = max_width {
                        if glyph.x > limit_x {
                            continue;
                        }
                    }
                    if let Some(limit_y) = max_y {
                        if glyph.y > limit_y {
                            continue;
                        }
                    }
                    glyphs.push(ShapedGlyph {
                        font_id,
                        glyph_id: glyph.id as u16,
                        size_px,
                        x_px: glyph.x,
                        y_px: glyph.y,
                    });
                }
            }
        }

        ShapedText { glyphs }
    }

    fn intern_font(&mut self, font: &FontData) -> u32 {
        let key = FontKey {
            blob_id: font.data.id(),
            index: font.index,
        };
        if let Some(&id) = self.font_lookup.get(&key) {
            return id;
        }
        let (has_colr, has_bitmap) = FontRef::from_index(font.data.as_ref(), font.index)
            .map(|fr| {
                let colr = fr.colr().is_ok();
                let bmp = !BitmapStrikes::new(&fr).is_empty();
                (colr, bmp)
            })
            .unwrap_or((false, false));
        let id = self.fonts.len() as u32;
        self.fonts.push(InternedFont {
            data: font.clone(),
            has_colr,
            has_bitmap,
        });
        self.font_lookup.insert(key, id);
        id
    }

    pub(crate) fn rasterize_glyph(
        &mut self,
        queue: &wgpu::Queue,
        font_id: u32,
        glyph_id: u16,
        size_px: f32,
        subpixel_x: f32,
    ) -> Option<CachedGlyph> {
        let size_px = size_px.clamp(1.0, 256.0);
        let size_q = (size_px * 4.0).round() as u32;
        let sub_q = if size_px >= 20.0 {
            0
        } else {
            ((subpixel_x.rem_euclid(1.0)) * 4.0).floor().min(3.0) as u8
        };
        let key = GlyphCacheKey {
            font_id,
            glyph_id,
            size_q,
            subpixel_x: sub_q,
        };
        if let Some(&cached) = self.glyphs.get(&key) {
            return Some(cached);
        }

        let interned = self.fonts.get(font_id as usize)?;
        let font_data = interned.data.clone();
        let has_colr = interned.has_colr;
        let has_bitmap = interned.has_bitmap;
        let font_ref = FontRef::from_index(font_data.data.as_ref(), font_data.index).ok()?;
        let gid = GlyphId::from(glyph_id);

        let entry = (if has_colr {
            self.try_rasterize_colr(queue, &font_ref, gid, size_px)
        } else {
            None
        })
        .or_else(|| {
            if has_bitmap {
                self.try_rasterize_bitmap(queue, &font_ref, gid, size_px)
            } else {
                None
            }
        })
        .or_else(|| {
            self.try_rasterize_outline(
                queue,
                font_id,
                size_q,
                &font_ref,
                gid,
                size_px,
                sub_q as f32 * 0.25,
            )
        })
        .unwrap_or(CachedGlyph {
            uv: [0.0; 4],
            bearing_x: 0.0,
            bearing_y: 0.0,
            width: 0,
            height: 0,
            is_color: false,
            empty: true,
        });

        self.glyphs.insert(key, entry);
        if !entry.empty {
            self.raster_count = self.raster_count.saturating_add(1);
        }
        Some(entry)
    }

    #[allow(clippy::too_many_arguments)]
    fn try_rasterize_outline(
        &mut self,
        queue: &wgpu::Queue,
        font_id: u32,
        size_q: u32,
        font_ref: &FontRef<'_>,
        gid: GlyphId,
        size_px: f32,
        subpixel_offset: f32,
    ) -> Option<CachedGlyph> {
        let outlines = font_ref.outline_glyphs();
        let outline = outlines.get(gid)?;
        let size = FontSize::new(size_px);

        if self.hinting_instances.len() >= 128 && !self.hinting_instances.contains_key(&(font_id, size_q)) {
            self.hinting_instances.clear();
        }
        let hinted = self
            .hinting_instances
            .entry((font_id, size_q))
            .or_insert_with(|| {
                HintingInstance::new(
                    &outlines,
                    FontSize::new(size_q as f32 * 0.25),
                    LocationRef::default(),
                    HintingOptions::default(),
                )
                .ok()
            });

        let mut pen = ZenoPen {
            commands: std::mem::take(&mut self.pen_commands),
        };
        pen.commands.clear();
        let drawn = match hinted.as_ref() {
            Some(instance) => outline.draw(DrawSettings::hinted(instance, false), &mut pen),
            None => outline.draw(DrawSettings::unhinted(size, LocationRef::default()), &mut pen),
        };
        let commands = pen.commands;
        if drawn.is_err() || commands.is_empty() {
            self.pen_commands = commands;
            return None;
        }

        let (mask, placement) = Mask::with_scratch(&commands, &mut self.zeno_scratch)
            .format(Format::Alpha)
            .origin(Origin::TopLeft)
            .offset(Vector::new(subpixel_offset, 0.0))
            .render();
        self.pen_commands = commands;

        if placement.width == 0 || placement.height == 0 {
            return None;
        }

        let uv = self.upload_alpha(queue, placement.width, placement.height, &mask)?;
        Some(CachedGlyph {
            uv,
            bearing_x: placement.left as f32,
            bearing_y: placement.top as f32,
            width: placement.width,
            height: placement.height,
            is_color: false,
            empty: false,
        })
    }

    fn try_rasterize_bitmap(
        &mut self,
        queue: &wgpu::Queue,
        font_ref: &FontRef<'_>,
        gid: GlyphId,
        size_px: f32,
    ) -> Option<CachedGlyph> {
        let strikes = BitmapStrikes::new(font_ref);
        let glyph = strikes.glyph_for_size(FontSize::new(size_px), gid)?;

        let (raw_rgba, src_w, src_h, is_alpha_only) = match glyph.data {
            BitmapData::Png(bytes) => {
                let (rgba, w, h) = decode_png_premul_rgba(bytes)?;
                (rgba, w, h, false)
            }
            BitmapData::Bgra(bytes) => {
                let count = (glyph.width as usize).checked_mul(glyph.height as usize)?;
                if bytes.len() < count * 4 {
                    return None;
                }
                let mut rgba = vec![0u8; count * 4];
                for i in 0..count {
                    rgba[i * 4] = bytes[i * 4 + 2];
                    rgba[i * 4 + 1] = bytes[i * 4 + 1];
                    rgba[i * 4 + 2] = bytes[i * 4];
                    rgba[i * 4 + 3] = bytes[i * 4 + 3];
                }
                (rgba, glyph.width, glyph.height, false)
            }
            BitmapData::Mask(mask) => {
                let count = (glyph.width as usize).checked_mul(glyph.height as usize)?;
                let mut alpha = vec![0u8; count];
                mask.decode_to_slice(glyph.width, glyph.height, &mut alpha)
                    .ok()?;
                (alpha, glyph.width, glyph.height, true)
            }
        };

        if src_w == 0 || src_h == 0 {
            return None;
        }

        let scale = if glyph.ppem_y > 0.0 {
            size_px / glyph.ppem_y
        } else {
            1.0
        };
        let dst_w = ((src_w as f32 * scale).round() as u32).clamp(1, 256);
        let dst_h = ((src_h as f32 * scale).round() as u32).clamp(1, 256);

        let bearing_x = glyph.inner_bearing_x * scale;
        let bearing_y = match glyph.placement_origin {
            BitmapOrigin::TopLeft => -glyph.inner_bearing_y * scale,
            BitmapOrigin::BottomLeft => -(glyph.inner_bearing_y * scale + dst_h as f32),
        };

        if is_alpha_only {
            let scaled = if dst_w == src_w && dst_h == src_h {
                raw_rgba
            } else {
                resize_alpha(&raw_rgba, src_w, src_h, dst_w, dst_h)
            };
            let uv = self.upload_alpha(queue, dst_w, dst_h, &scaled)?;
            Some(CachedGlyph {
                uv,
                bearing_x,
                bearing_y,
                width: dst_w,
                height: dst_h,
                is_color: false,
                empty: false,
            })
        } else {
            let scaled = if dst_w == src_w && dst_h == src_h {
                raw_rgba
            } else {
                resize_rgba(&raw_rgba, src_w, src_h, dst_w, dst_h)
            };
            let uv = self.upload_color(queue, dst_w, dst_h, &scaled)?;
            Some(CachedGlyph {
                uv,
                bearing_x,
                bearing_y,
                width: dst_w,
                height: dst_h,
                is_color: true,
                empty: false,
            })
        }
    }

    fn try_rasterize_colr(
        &mut self,
        queue: &wgpu::Queue,
        font_ref: &FontRef<'_>,
        gid: GlyphId,
        size_px: f32,
    ) -> Option<CachedGlyph> {
        let color_glyphs = ColorGlyphCollection::new(font_ref);
        let color_glyph = color_glyphs.get(gid)?;
        let upem = font_ref.head().ok()?.units_per_em().max(1) as f32;
        let scale = size_px / upem;

        let palettes = ColorPalettes::new(font_ref);
        let palette: Vec<[u8; 4]> = palettes
            .get(0)
            .map(|p| {
                p.colors()
                    .iter()
                    .map(|c| [c.red, c.green, c.blue, c.alpha])
                    .collect()
            })
            .unwrap_or_default();

        let (min_x, min_y, width, height) = if let Some(bb) =
            color_glyph.bounding_box(LocationRef::default(), FontSize::new(size_px))
        {
            let x0 = bb.x_min.floor() as i32;
            let y0 = (-bb.y_max).floor() as i32;
            let x1 = bb.x_max.ceil() as i32;
            let y1 = (-bb.y_min).ceil() as i32;
            let w = (x1 - x0).clamp(1, 256) as u32;
            let h = (y1 - y0).clamp(1, 256) as u32;
            (x0 as f32, y0 as f32, w, h)
        } else {
            let dim = (size_px.ceil() as u32 + 4).clamp(2, 256);
            (-2.0, -(size_px * 0.85).ceil() - 2.0, dim, dim)
        };

        let outlines = font_ref.outline_glyphs();
        let mut painter = ColrCanvas::new(
            &outlines,
            &palette,
            scale,
            min_x,
            min_y,
            width,
            height,
            &mut self.zeno_scratch,
        );
        if color_glyph.paint(LocationRef::default(), &mut painter).is_err() {
            return None;
        }
        let rgba = painter.finish();
        if !rgba.chunks_exact(4).any(|px| px[3] > 0) {
            return None;
        }

        let uv = self.upload_color(queue, width, height, &rgba)?;
        Some(CachedGlyph {
            uv,
            bearing_x: min_x,
            bearing_y: min_y,
            width,
            height,
            is_color: true,
            empty: false,
        })
    }

    fn upload_alpha(
        &mut self,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        data: &[u8],
    ) -> Option<[f32; 4]> {
        let alloc_w = width + GLYPH_PADDING * 2;
        let alloc_h = height + GLYPH_PADDING * 2;
        let alloc = self
            .alpha_allocator
            .allocate(size2(alloc_w as i32, alloc_h as i32))?;
        let x = alloc.rectangle.min.x as u32 + GLYPH_PADDING;
        let y = alloc.rectangle.min.y as u32 + GLYPH_PADDING;

        let mut padded = vec![0u8; (alloc_w * alloc_h) as usize];
        for row in 0..height {
            let src_start = (row * width) as usize;
            let dst_start = ((row + GLYPH_PADDING) * alloc_w + GLYPH_PADDING) as usize;
            padded[dst_start..dst_start + width as usize]
                .copy_from_slice(&data[src_start..src_start + width as usize]);
        }

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.alpha_texture,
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
                bytes_per_row: Some(alloc_w),
                rows_per_image: Some(alloc_h),
            },
            wgpu::Extent3d {
                width: alloc_w,
                height: alloc_h,
                depth_or_array_layers: 1,
            },
        );

        let inv = 1.0 / GLYPH_ATLAS_SIZE as f32;
        Some([
            x as f32 * inv,
            y as f32 * inv,
            (x + width) as f32 * inv,
            (y + height) as f32 * inv,
        ])
    }

    fn upload_color(
        &mut self,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Option<[f32; 4]> {
        let alloc_w = width + GLYPH_PADDING * 2;
        let alloc_h = height + GLYPH_PADDING * 2;
        let alloc = self
            .color_allocator
            .allocate(size2(alloc_w as i32, alloc_h as i32))?;
        let x = alloc.rectangle.min.x as u32 + GLYPH_PADDING;
        let y = alloc.rectangle.min.y as u32 + GLYPH_PADDING;

        let mut padded = vec![0u8; (alloc_w * alloc_h * 4) as usize];
        for row in 0..height {
            let src_start = (row * width * 4) as usize;
            let dst_start = (((row + GLYPH_PADDING) * alloc_w + GLYPH_PADDING) * 4) as usize;
            padded[dst_start..dst_start + (width * 4) as usize]
                .copy_from_slice(&rgba[src_start..src_start + (width * 4) as usize]);
        }

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.color_texture,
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

        let inv = 1.0 / GLYPH_ATLAS_SIZE as f32;
        Some([
            x as f32 * inv,
            y as f32 * inv,
            (x + width) as f32 * inv,
            (y + height) as f32 * inv,
        ])
    }
}

fn is_emoji_codepoint(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x1F300..=0x1FAFF
            | 0x2600..=0x27BF
            | 0x231A..=0x231B
            | 0x23E9..=0x23F3
            | 0x23F8..=0x23FA
            | 0x25FD..=0x25FE
            | 0x2B50
            | 0x2B55
            | 0xFE0F
            | 0x200D
    )
}

fn emoji_byte_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let mut start: Option<usize> = None;
    for (idx, ch) in text.char_indices() {
        if is_emoji_codepoint(ch) {
            if start.is_none() {
                start = Some(idx);
            }
        } else if let Some(s) = start.take() {
            ranges.push(s..idx);
        }
    }
    if let Some(s) = start {
        ranges.push(s..text.len());
    }
    ranges
}

fn decode_png_premul_rgba(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let data = &buf[..info.buffer_size()];
    let w = info.width;
    let h = info.height;
    let count = (w as usize).checked_mul(h as usize)?;
    let mut out = vec![0u8; count * 4];
    match info.color_type {
        png::ColorType::Rgba => {
            for i in 0..count {
                let a = data[i * 4 + 3];
                let af = f32::from(a) / 255.0;
                out[i * 4] = (f32::from(data[i * 4]) * af).round() as u8;
                out[i * 4 + 1] = (f32::from(data[i * 4 + 1]) * af).round() as u8;
                out[i * 4 + 2] = (f32::from(data[i * 4 + 2]) * af).round() as u8;
                out[i * 4 + 3] = a;
            }
        }
        png::ColorType::Rgb => {
            for i in 0..count {
                out[i * 4] = data[i * 3];
                out[i * 4 + 1] = data[i * 3 + 1];
                out[i * 4 + 2] = data[i * 3 + 2];
                out[i * 4 + 3] = 255;
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for i in 0..count {
                let g = data[i * 2];
                let a = data[i * 2 + 1];
                let pg = (f32::from(g) * (f32::from(a) / 255.0)).round() as u8;
                out[i * 4] = pg;
                out[i * 4 + 1] = pg;
                out[i * 4 + 2] = pg;
                out[i * 4 + 3] = a;
            }
        }
        png::ColorType::Grayscale => {
            for i in 0..count {
                let g = data[i];
                out[i * 4] = g;
                out[i * 4 + 1] = g;
                out[i * 4 + 2] = g;
                out[i * 4 + 3] = 255;
            }
        }
        png::ColorType::Indexed => return None,
    }
    Some((out, w, h))
}

fn resize_rgba(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut dst = vec![0u8; (dst_w * dst_h * 4) as usize];
    let sx = src_w as f32 / dst_w as f32;
    let sy = src_h as f32 / dst_h as f32;
    for y in 0..dst_h {
        let fy = ((y as f32 + 0.5) * sy - 0.5).clamp(0.0, (src_h - 1) as f32);
        let y0 = fy.floor() as u32;
        let y1 = (y0 + 1).min(src_h - 1);
        let wy = fy - y0 as f32;
        for x in 0..dst_w {
            let fx = ((x as f32 + 0.5) * sx - 0.5).clamp(0.0, (src_w - 1) as f32);
            let x0 = fx.floor() as u32;
            let x1 = (x0 + 1).min(src_w - 1);
            let wx = fx - x0 as f32;
            let i00 = ((y0 * src_w + x0) * 4) as usize;
            let i10 = ((y0 * src_w + x1) * 4) as usize;
            let i01 = ((y1 * src_w + x0) * 4) as usize;
            let i11 = ((y1 * src_w + x1) * 4) as usize;
            let out_i = ((y * dst_w + x) * 4) as usize;
            for c in 0..4 {
                let top = src[i00 + c] as f32 * (1.0 - wx) + src[i10 + c] as f32 * wx;
                let bot = src[i01 + c] as f32 * (1.0 - wx) + src[i11 + c] as f32 * wx;
                dst[out_i + c] = (top * (1.0 - wy) + bot * wy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    dst
}

fn resize_alpha(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut dst = vec![0u8; (dst_w * dst_h) as usize];
    let sx = src_w as f32 / dst_w as f32;
    let sy = src_h as f32 / dst_h as f32;
    for y in 0..dst_h {
        let fy = ((y as f32 + 0.5) * sy - 0.5).clamp(0.0, (src_h - 1) as f32);
        let y0 = fy.floor() as u32;
        let y1 = (y0 + 1).min(src_h - 1);
        let wy = fy - y0 as f32;
        for x in 0..dst_w {
            let fx = ((x as f32 + 0.5) * sx - 0.5).clamp(0.0, (src_w - 1) as f32);
            let x0 = fx.floor() as u32;
            let x1 = (x0 + 1).min(src_w - 1);
            let wx = fx - x0 as f32;
            let top = src[(y0 * src_w + x0) as usize] as f32 * (1.0 - wx)
                + src[(y0 * src_w + x1) as usize] as f32 * wx;
            let bot = src[(y1 * src_w + x0) as usize] as f32 * (1.0 - wx)
                + src[(y1 * src_w + x1) as usize] as f32 * wx;
            dst[(y * dst_w + x) as usize] =
                (top * (1.0 - wy) + bot * wy).round().clamp(0.0, 255.0) as u8;
        }
    }
    dst
}

struct ColrCanvas<'a> {
    outlines: &'a OutlineGlyphCollection<'a>,
    palette: &'a [[u8; 4]],
    width: u32,
    height: u32,
    scratch: &'a mut Scratch,
    transforms: Vec<[f32; 6]>,
    clips: Vec<Vec<u8>>,
    layers: Vec<(Vec<u8>, CompositeMode)>,
    current: Vec<u8>,
}

impl<'a> ColrCanvas<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        outlines: &'a OutlineGlyphCollection<'a>,
        palette: &'a [[u8; 4]],
        scale: f32,
        min_x: f32,
        min_y: f32,
        width: u32,
        height: u32,
        scratch: &'a mut Scratch,
    ) -> Self {
        let root = [scale, 0.0, 0.0, -scale, -min_x, -min_y];
        let count = (width * height) as usize;
        Self {
            outlines,
            palette,
            width,
            height,
            scratch,
            transforms: vec![root],
            clips: vec![vec![255u8; count]],
            layers: Vec::new(),
            current: vec![0u8; count * 4],
        }
    }

    fn finish(self) -> Vec<u8> {
        self.current
    }

    fn current_transform(&self) -> [f32; 6] {
        *self.transforms.last().unwrap()
    }

    fn concat(a: [f32; 6], b: ColrTransform) -> [f32; 6] {
        [
            a[0] * b.xx + a[2] * b.yx,
            a[1] * b.xx + a[3] * b.yx,
            a[0] * b.xy + a[2] * b.yy,
            a[1] * b.xy + a[3] * b.yy,
            a[0] * b.dx + a[2] * b.dy + a[4],
            a[1] * b.dx + a[3] * b.dy + a[5],
        ]
    }

    fn invert(m: [f32; 6]) -> Option<[f32; 6]> {
        let det = m[0] * m[3] - m[1] * m[2];
        if det.abs() < 1e-10 {
            return None;
        }
        let inv = 1.0 / det;
        let xx = m[3] * inv;
        let yx = -m[1] * inv;
        let xy = -m[2] * inv;
        let yy = m[0] * inv;
        let dx = -(xx * m[4] + xy * m[5]);
        let dy = -(yx * m[4] + yy * m[5]);
        Some([xx, yx, xy, yy, dx, dy])
    }

    fn palette_rgba(&self, palette_index: u16, alpha: f32) -> [f32; 4] {
        let base = if palette_index == 0xFFFF {
            [1.0, 1.0, 1.0, 1.0]
        } else {
            self.palette
                .get(usize::from(palette_index))
                .map_or([1.0, 1.0, 1.0, 1.0], |c| {
                    [
                        f32::from(c[0]) / 255.0,
                        f32::from(c[1]) / 255.0,
                        f32::from(c[2]) / 255.0,
                        f32::from(c[3]) / 255.0,
                    ]
                })
        };
        [base[0], base[1], base[2], (base[3] * alpha).clamp(0.0, 1.0)]
    }

    fn sample_stops(&self, stops: &[ColorStop], t: f32, extend: Extend) -> [f32; 4] {
        if stops.is_empty() {
            return [0.0; 4];
        }
        if stops.len() == 1 {
            return self.palette_rgba(stops[0].palette_index, stops[0].alpha);
        }
        let t = match extend {
            Extend::Pad => t.clamp(0.0, 1.0),
            Extend::Repeat => t.rem_euclid(1.0),
            Extend::Reflect => {
                let p = t.rem_euclid(2.0);
                if p > 1.0 { 2.0 - p } else { p }
            }
            _ => t.clamp(0.0, 1.0),
        };
        let mut prev = stops[0];
        for &next in &stops[1..] {
            if t <= next.offset {
                let span = (next.offset - prev.offset).max(1e-6);
                let frac = ((t - prev.offset) / span).clamp(0.0, 1.0);
                let a = self.palette_rgba(prev.palette_index, prev.alpha);
                let b = self.palette_rgba(next.palette_index, next.alpha);
                return [
                    a[0] + (b[0] - a[0]) * frac,
                    a[1] + (b[1] - a[1]) * frac,
                    a[2] + (b[2] - a[2]) * frac,
                    a[3] + (b[3] - a[3]) * frac,
                ];
            }
            prev = next;
        }
        self.palette_rgba(prev.palette_index, prev.alpha)
    }

    fn rasterize_glyph_mask(&mut self, glyph_id: GlyphId) -> Vec<u8> {
        let count = (self.width * self.height) as usize;
        let mut mask = vec![0u8; count];
        let Some(outline) = self.outlines.get(glyph_id) else {
            return mask;
        };
        let mut pen = ColrPen {
            m: self.current_transform(),
            commands: Vec::with_capacity(64),
        };
        if outline
            .draw(
                DrawSettings::unhinted(FontSize::unscaled(), LocationRef::default()),
                &mut pen,
            )
            .is_err()
            || pen.commands.is_empty()
        {
            return mask;
        }
        Mask::with_scratch(&pen.commands, self.scratch)
            .format(Format::Alpha)
            .origin(Origin::TopLeft)
            .size(self.width, self.height)
            .render_into(&mut mask, Some(self.width as usize));
        mask
    }
}

struct ColrPen {
    m: [f32; 6],
    commands: Vec<Command>,
}

impl ColrPen {
    fn map(&self, x: f32, y: f32) -> ZenoPoint {
        ZenoPoint::new(
            self.m[0] * x + self.m[2] * y + self.m[4],
            self.m[1] * x + self.m[3] * y + self.m[5],
        )
    }
}

impl OutlinePen for ColrPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.commands.push(Command::MoveTo(self.map(x, y)));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.commands.push(Command::LineTo(self.map(x, y)));
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.commands
            .push(Command::QuadTo(self.map(cx0, cy0), self.map(x, y)));
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.commands.push(Command::CurveTo(
            self.map(cx0, cy0),
            self.map(cx1, cy1),
            self.map(x, y),
        ));
    }

    fn close(&mut self) {
        self.commands.push(Command::Close);
    }
}

impl ColorPainter for ColrCanvas<'_> {
    fn push_transform(&mut self, transform: ColrTransform) {
        let next = Self::concat(self.current_transform(), transform);
        self.transforms.push(next);
    }

    fn pop_transform(&mut self) {
        if self.transforms.len() > 1 {
            self.transforms.pop();
        }
    }

    fn push_clip_glyph(&mut self, glyph_id: GlyphId) {
        let mut mask = self.rasterize_glyph_mask(glyph_id);
        let parent = self.clips.last().unwrap();
        for (m, &p) in mask.iter_mut().zip(parent.iter()) {
            *m = ((u16::from(*m) * u16::from(p) + 127) / 255) as u8;
        }
        self.clips.push(mask);
    }

    fn push_clip_box(&mut self, clip_box: skrifa::raw::types::BoundingBox<f32>) {
        let m = self.current_transform();
        let corners = [
            (clip_box.x_min, clip_box.y_min),
            (clip_box.x_max, clip_box.y_min),
            (clip_box.x_min, clip_box.y_max),
            (clip_box.x_max, clip_box.y_max),
        ]
        .map(|(x, y)| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]));
        let x0 = corners.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
        let x1 = corners.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max);
        let y0 = corners.iter().map(|p| p.1).fold(f32::INFINITY, f32::min);
        let y1 = corners.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max);
        let parent = self.clips.last().unwrap().clone();
        let mut mask = vec![0u8; parent.len()];
        for y in 0..self.height {
            let py = y as f32 + 0.5;
            if py < y0 || py > y1 {
                continue;
            }
            for x in 0..self.width {
                let px = x as f32 + 0.5;
                if px >= x0 && px <= x1 {
                    let i = (y * self.width + x) as usize;
                    mask[i] = parent[i];
                }
            }
        }
        self.clips.push(mask);
    }

    fn pop_clip(&mut self) {
        if self.clips.len() > 1 {
            self.clips.pop();
        }
    }

    fn fill(&mut self, brush: Brush<'_>) {
        let clip = self.clips.last().unwrap().clone();
        let inv = Self::invert(self.current_transform());
        for y in 0..self.height {
            for x in 0..self.width {
                let idx = (y * self.width + x) as usize;
                let cov = f32::from(clip[idx]) / 255.0;
                if cov <= 0.0 {
                    continue;
                }
                let rgba = match &brush {
                    Brush::Solid {
                        palette_index,
                        alpha,
                    } => self.palette_rgba(*palette_index, *alpha),
                    Brush::LinearGradient {
                        p0,
                        p1,
                        color_stops,
                        extend,
                    } => {
                        let Some(im) = inv else { continue };
                        let px = x as f32 + 0.5;
                        let py = y as f32 + 0.5;
                        let fx = im[0] * px + im[2] * py + im[4];
                        let fy = im[1] * px + im[3] * py + im[5];
                        let dx = p1.x - p0.x;
                        let dy = p1.y - p0.y;
                        let denom = dx * dx + dy * dy;
                        let t = if denom > 1e-6 {
                            ((fx - p0.x) * dx + (fy - p0.y) * dy) / denom
                        } else {
                            0.0
                        };
                        self.sample_stops(color_stops, t, *extend)
                    }
                    Brush::RadialGradient {
                        c0,
                        r0,
                        c1,
                        r1,
                        color_stops,
                        extend,
                    } => {
                        let Some(im) = inv else { continue };
                        let px = x as f32 + 0.5;
                        let py = y as f32 + 0.5;
                        let fx = im[0] * px + im[2] * py + im[4];
                        let fy = im[1] * px + im[3] * py + im[5];
                        let d = ((fx - c1.x).powi(2) + (fy - c1.y).powi(2)).sqrt();
                        let t = if (r1 - r0).abs() > 1e-6 {
                            (d - r0) / (r1 - r0)
                        } else {
                            let d0 = ((fx - c0.x).powi(2) + (fy - c0.y).powi(2)).sqrt();
                            if d0 <= *r1 { 0.0 } else { 1.0 }
                        };
                        self.sample_stops(color_stops, t, *extend)
                    }
                    Brush::SweepGradient {
                        c0,
                        start_angle,
                        end_angle,
                        color_stops,
                        extend,
                    } => {
                        let Some(im) = inv else { continue };
                        let px = x as f32 + 0.5;
                        let py = y as f32 + 0.5;
                        let fx = im[0] * px + im[2] * py + im[4];
                        let fy = im[1] * px + im[3] * py + im[5];
                        let deg = (fy - c0.y).atan2(fx - c0.x).to_degrees().rem_euclid(360.0);
                        let span = (end_angle - start_angle).max(1e-4);
                        let t = (deg - start_angle) / span;
                        self.sample_stops(color_stops, t, *extend)
                    }
                };
                let sa = rgba[3] * cov;
                let sr = rgba[0] * sa;
                let sg = rgba[1] * sa;
                let sb = rgba[2] * sa;
                let out_i = idx * 4;
                let dr = f32::from(self.current[out_i]) / 255.0;
                let dg = f32::from(self.current[out_i + 1]) / 255.0;
                let db = f32::from(self.current[out_i + 2]) / 255.0;
                let da = f32::from(self.current[out_i + 3]) / 255.0;
                let inv_a = 1.0 - sa;
                self.current[out_i] = ((sr + dr * inv_a) * 255.0).round().clamp(0.0, 255.0) as u8;
                self.current[out_i + 1] =
                    ((sg + dg * inv_a) * 255.0).round().clamp(0.0, 255.0) as u8;
                self.current[out_i + 2] =
                    ((sb + db * inv_a) * 255.0).round().clamp(0.0, 255.0) as u8;
                self.current[out_i + 3] =
                    ((sa + da * inv_a) * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    fn push_layer(&mut self, composite_mode: CompositeMode) {
        let len = self.current.len();
        let saved = std::mem::replace(&mut self.current, vec![0u8; len]);
        self.layers.push((saved, composite_mode));
    }

    fn pop_layer(&mut self) {
        let Some((mut dst, _mode)) = self.layers.pop() else {
            return;
        };
        for i in (0..dst.len()).step_by(4) {
            let sr = f32::from(self.current[i]) / 255.0;
            let sg = f32::from(self.current[i + 1]) / 255.0;
            let sb = f32::from(self.current[i + 2]) / 255.0;
            let sa = f32::from(self.current[i + 3]) / 255.0;
            let dr = f32::from(dst[i]) / 255.0;
            let dg = f32::from(dst[i + 1]) / 255.0;
            let db = f32::from(dst[i + 2]) / 255.0;
            let da = f32::from(dst[i + 3]) / 255.0;
            let inv_a = 1.0 - sa;
            dst[i] = ((sr + dr * inv_a) * 255.0).round().clamp(0.0, 255.0) as u8;
            dst[i + 1] = ((sg + dg * inv_a) * 255.0).round().clamp(0.0, 255.0) as u8;
            dst[i + 2] = ((sb + db * inv_a) * 255.0).round().clamp(0.0, 255.0) as u8;
            dst[i + 3] = ((sa + da * inv_a) * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        self.current = dst;
    }
}
