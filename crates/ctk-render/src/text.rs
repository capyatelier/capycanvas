use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use ctk_scene::{
    FontFamilyKind, Rect, Rotation, Size, TextAlign, TextMeasureRequest, TextMeasurer, TextRun, TextStyle,
    TextTruncate, f32_key,
};
use etagere::{AllocId, Allocation, AtlasAllocator, size2};
use parley::{
    Alignment, AlignmentOptions, FontContext, FontData, FontFamily, FontFamilyName, FontFeature,
    FontFeatures, FontWeight, GenericFamily, Language, Layout, LayoutContext, LineHeight,
    PositionedLayoutItem, StyleProperty,
};
use skrifa::bitmap::{BitmapData, BitmapStrikes, Origin as BitmapOrigin};
use skrifa::color::{
    Brush, ColorGlyphCollection, ColorPainter, ColorPalettes, ColorStop, CompositeMode, Extend,
    Transform as ColrTransform,
};
use skrifa::instance::{LocationRef, NormalizedCoord, Size as FontSize};
use skrifa::outline::{DrawSettings, HintingInstance, HintingOptions, OutlineGlyph, OutlinePen};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, GlyphId, MetadataProvider, OutlineGlyphCollection};
use zeno::{Command, Format, Mask, Origin, Placement, Point as ZenoPoint, Scratch, Transform};

const GLYPH_ATLAS_SIZE: u32 = 1024;
const GLYPH_PADDING: u32 = 1;
const TURN_STEPS_PER_DEGREE: f32 = 16.;
const TURN_STEPS: u16 = 360 * TURN_STEPS_PER_DEGREE as u16;
const OVERFLOW_TOLERANCE_PX: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CachedGlyph {
    pub(crate) uv: [f32; 4],
    pub(crate) bearing_x: f32,
    pub(crate) bearing_y: f32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) is_color: bool,
    alloc: AllocId,
}

#[derive(Clone, Copy, Debug)]
struct GlyphSlot {
    glyph: Option<CachedGlyph>,
    used: u64,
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
    pub(crate) baseline_px: f32,
    pub(crate) control_shift_px: f32,
    pub(crate) block_px: f32,
    pub(crate) glyphs: Vec<ShapedGlyph>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct TextCacheKey {
    text_key: u64,
    width_bits: u32,
    height_bits: u32,
    size_bits: u32,
    weight_bits: u32,
    scale_bits: u32,
    family: FontFamilyKind,
    wrap: ctk_scene::TextWrap,
    tabular_nums: bool,
    line_height_bits: Option<u32>,
    align: TextAlign,
    max_lines: u32,
    truncate: TextTruncate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct GlyphCacheKey {
    font_id: u32,
    glyph_id: u16,
    size_q: u32,
    phase: [u8; 2],
    turn_q: u16,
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
    coords: Arc<[NormalizedCoord]>,
    has_colr: bool,
    has_bitmap: bool,
}

#[derive(Default)]
struct FontInstances {
    fonts: Vec<InternedFont>,
    lookup: HashMap<FontKey, Vec<u32>>,
}

impl FontInstances {
    fn intern(&mut self, font: &FontData, coords: impl Iterator<Item = NormalizedCoord> + Clone) -> u32 {
        let key = FontKey { blob_id: font.data.id(), index: font.index };
        if let Some(id) = self.lookup.get(&key).and_then(|ids| {
            ids.iter().copied().find(|&id| self.fonts[id as usize].coords.iter().copied().eq(coords.clone()))
        }) {
            return id;
        }
        let (has_colr, has_bitmap) = FontRef::from_index(font.data.as_ref(), font.index)
            .map(|fr| (fr.colr().is_ok(), !BitmapStrikes::new(&fr).is_empty()))
            .unwrap_or((false, false));
        let id = self.fonts.len() as u32;
        self.fonts.push(InternedFont { data: font.clone(), coords: coords.collect::<Vec<_>>().into(), has_colr, has_bitmap });
        self.lookup.entry(key).or_default().push(id);
        id
    }
}

fn rasterize_outline_mask(
    outline: &OutlineGlyph<'_>, size: FontSize, location: LocationRef<'_>, hint: Option<&HintingInstance>,
    transform: Transform, commands: &mut Vec<Command>, scratch: &mut Scratch,
) -> Option<(Vec<u8>, Placement)> {
    let mut pen = ZenoPen { commands: std::mem::take(commands) };
    pen.commands.clear();
    let drawn = match hint {
        Some(instance) => outline.draw(DrawSettings::hinted(instance, false), &mut pen),
        None => outline.draw(DrawSettings::unhinted(size, location), &mut pen),
    };
    *commands = pen.commands;
    if drawn.is_err() || commands.is_empty() { return None; }
    let (mask, placement) = Mask::with_scratch(commands.as_slice(), scratch)
        .format(Format::Alpha).origin(Origin::TopLeft).transform(Some(transform)).render();
    (placement.width > 0 && placement.height > 0).then_some((mask, placement))
}

static TABULAR_NUMS_FEATURE: std::sync::LazyLock<[FontFeature; 1]> = std::sync::LazyLock::new(|| {
    [FontFeature::parse_css_list("'tnum' 1").next().unwrap().unwrap()]
});

pub type LetterFinder = Arc<dyn Fn(&Layout<()>, &str, FontFamilyKind) -> bool + Send + Sync>;

#[derive(Default)]
pub struct TextShaper {
    font_cx: FontContext,
    layout_cx: LayoutContext<()>,
    locale: Option<Language>,
}

impl TextShaper {
    pub fn set_font_context(&mut self, font_cx: FontContext) {
        self.font_cx = font_cx;
    }

    pub fn set_locale(&mut self, locale: Option<Language>) {
        self.locale = locale;
    }

    pub(crate) fn layout(
        &mut self,
        text: &str,
        style: TextStyle,
        scale: f32,
        align: TextAlign,
        max_width: Option<f32>,
    ) -> Layout<()> {
        let generic = match style.family {
            FontFamilyKind::SansSerif | FontFamilyKind::Named(_) => GenericFamily::SansSerif,
            FontFamilyKind::Monospace => GenericFamily::Monospace,
            FontFamilyKind::Serif => GenericFamily::Serif,
        };
        let emoji_families = [FontFamilyName::Generic(GenericFamily::Emoji), FontFamilyName::Generic(generic)];

        let mut builder = self.layout_cx.ranged_builder(&mut self.font_cx, text, scale, true);
        builder.push_default(StyleProperty::FontSize(style.font_size));
        builder.push_default(StyleProperty::Locale(self.locale));
        builder.push_default(StyleProperty::FontWeight(FontWeight::new(style.font_weight)));
        style.family.with_fallbacks(
            FontFamilyName::Generic(generic), FontFamilyName::Generic(GenericFamily::Emoji), FontFamilyName::named,
            |stack| builder.push_default(StyleProperty::FontFamily(FontFamily::List(stack.into()))),
        );
        if style.wrap == ctk_scene::TextWrap::WordChar {
            builder.push_default(StyleProperty::OverflowWrap(parley::OverflowWrap::BreakWord));
        }
        if style.tabular_nums {
            builder.push_default(StyleProperty::FontFeatures(FontFeatures::List(TABULAR_NUMS_FEATURE[..].into())));
        }
        if let Some(lh) = style.line_height && lh > 0.0 && lh.is_finite() {
            builder.push_default(StyleProperty::LineHeight(LineHeight::FontSizeRelative(lh)));
        }
        for range in emoji_byte_ranges(text) {
            builder.push(StyleProperty::FontFamily(FontFamily::List(emoji_families[..].into())), range);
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

    pub(crate) fn layout_fitting(
        &mut self,
        text: &str,
        style: TextStyle,
        scale: f32,
        align: TextAlign,
        max_width: Option<f32>,
    ) -> Layout<()> {
        let layout = self.layout(text, style, scale, align, max_width);
        let Some(limit_w) = max_width.filter(|_| layout.len() > 1) else { return layout };
        let relaxed = self.layout(text, style, scale, align, Some(limit_w + OVERFLOW_TOLERANCE_PX));
        if relaxed.len() < layout.len() { relaxed } else { layout }
    }
}

impl TextMeasurer for TextShaper {
    fn measure(&mut self, text: &str, font_size: f32, font_weight: f32, max_width: Option<f32>) -> Size {
        let layout = self.layout(text, TextStyle::new(font_size).with_weight(font_weight), 1.0, TextAlign::Start, max_width);
        Size::new(layout.width(), layout.height())
    }

    fn measure_styled(&mut self, req: TextMeasureRequest<'_>) -> Size {
        let layout = self.layout(req.text, req.style, 1.0, TextAlign::Start, req.max_width);
        let Some(max_lines) = req.max_lines else { return Size::new(layout.width(), layout.height()); };
        if max_lines == 0 { return Size::new(0.0, 0.0); }
        let limit = max_lines as usize;
        if layout.len() <= limit { return Size::new(layout.width(), layout.height()); }
        let (w, h) = layout.lines().take(limit).fold((0.0_f32, 0.0_f32), |(w, h), line| {
            let m = line.metrics();
            (w.max(m.advance), h.max(m.block_max_coord))
        });
        Size::new(w, h)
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
    find_letters: Option<LetterFinder>,
    zeno_scratch: Scratch,
    pen_commands: Vec<Command>,
    fonts: FontInstances,
    hinting_instances: HashMap<(u32, u32), Option<HintingInstance>>,
    glyphs: HashMap<GlyphCacheKey, GlyphSlot>,
    frame: u64,
    out_of_room: bool,
    layouts: HashMap<TextCacheKey, ShapedText>,
    shape_count: u64,
    raster_count: u64,
}

impl GlyphAtlas {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let make_atlas = |label: &str, format: wgpu::TextureFormat| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: GLYPH_ATLAS_SIZE, height: GLYPH_ATLAS_SIZE, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            (texture, view, AtlasAllocator::new(size2(GLYPH_ATLAS_SIZE as i32, GLYPH_ATLAS_SIZE as i32)))
        };
        let (alpha_texture, alpha_view, alpha_allocator) = make_atlas("ui glyph alpha atlas", wgpu::TextureFormat::R8Unorm);
        let (color_texture, color_view, color_allocator) = make_atlas("ui glyph color atlas", wgpu::TextureFormat::Rgba8Unorm);

        Self {
            alpha_texture,
            alpha_view,
            alpha_allocator,
            color_texture,
            color_view,
            color_allocator,
            shaper: TextShaper::default(),
            find_letters: None,
            zeno_scratch: Scratch::new(),
            pen_commands: Vec::with_capacity(64),
            fonts: FontInstances::default(),
            hinting_instances: HashMap::new(),
            glyphs: HashMap::new(),
            frame: 0,
            out_of_room: false,
            layouts: HashMap::new(),
            shape_count: 0,
            raster_count: 0,
        }
    }

    pub(crate) fn begin_frame(&mut self) { self.frame += 1; }
    pub(crate) fn alpha_view(&self) -> &wgpu::TextureView { &self.alpha_view }
    pub(crate) fn color_view(&self) -> &wgpu::TextureView { &self.color_view }
    pub fn shape_count(&self) -> u64 { self.shape_count }
    pub fn raster_count(&self) -> u64 { self.raster_count }
    pub(crate) fn estimated_bytes(&self) -> u64 { u64::from(GLYPH_ATLAS_SIZE) * u64::from(GLYPH_ATLAS_SIZE) * 5 }

    pub fn set_font_context(&mut self, font_cx: FontContext) {
        self.shaper.set_font_context(font_cx);
        self.layouts.clear();
    }

    pub fn set_letter_finder(&mut self, find_letters: LetterFinder) {
        self.find_letters = Some(find_letters);
        self.layouts.clear();
    }

    pub fn set_text_locale(&mut self, locale: Option<Language>) {
        self.shaper.set_locale(locale);
        self.layouts.clear();
    }

    pub(crate) fn shape_text_run(&mut self, run: &TextRun, scale: f32) -> &ShapedText {
        let max_width = (run.rect.width > 0.0 && run.rect.width.is_finite()).then_some(run.rect.width * scale);
        let key = TextCacheKey {
            text_key: run.text_key,
            width_bits: max_width.map_or(0, f32_key),
            height_bits: f32_key(run.rect.height),
            size_bits: f32_key(run.font_size),
            weight_bits: f32_key(run.font_weight),
            scale_bits: f32_key(scale),
            family: run.family,
            wrap: run.wrap,
            tabular_nums: run.tabular_nums,
            line_height_bits: run.line_height.map(f32_key),
            align: run.align,
            max_lines: run.max_lines.unwrap_or(0),
            truncate: run.truncate,
        };
        if !self.layouts.contains_key(&key) {
            if self.layouts.len() >= 4096 { self.layouts.clear(); }
            let shaped = self.compute_layout(run, scale, max_width);
            self.layouts.insert(key, shaped);
            self.shape_count = self.shape_count.saturating_add(1);
        }
        self.layouts.get(&key).unwrap()
    }

    fn compute_layout(&mut self, run: &TextRun, scale: f32, max_width: Option<f32>) -> ShapedText {
        let (style, family) = (run.style(), run.family);
        let mut text = Cow::Borrowed(run.text.as_ref());
        let mut layout = self.shaper.layout_fitting(&text, style, scale, run.align, max_width);
        let max_lines = run.max_lines.unwrap_or(u32::MAX) as usize;
        let max_y = (run.rect.height > 0.0 && run.rect.height.is_finite())
            .then_some(run.rect.height * scale + run.font_size * scale * 0.5);

        if run.truncate == TextTruncate::Ellipsis && let Some(limit_w) = max_width && limit_w > 0.0 && !run.text.is_empty() {
            if max_lines == 0 {
                return ShapedText { glyphs: Vec::new(), baseline_px: 0., control_shift_px: 0., block_px: 0. };
            }
            let allowed = if run.max_lines.is_some() {
                max_lines
            } else if let Some(limit_y) = max_y {
                layout.lines().take_while(|line| line.metrics().baseline <= limit_y).count().max(1)
            } else {
                layout.len().max(1)
            };
            let overflows = layout.len() > allowed
                || layout.lines().nth(allowed - 1).is_some_and(|line| line.metrics().advance > limit_w + OVERFLOW_TOLERANCE_PX);
            if overflows {
                text = truncate_with_ellipsis(&mut self.shaper, &text, &layout, style, scale, limit_w, allowed).into();
                layout = self.shaper.layout(&text, style, scale, run.align, max_width);
            }
        }

        let root = layout.root_span_metrics();
        let mut cap_height = None;
        let mut glyphs = Vec::new();
        let (mut shaped, mut lacks_letter) = (0, false);
        for line in layout.lines().take(max_lines) {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyph_run) = item else { continue };
                let run = glyph_run.run();
                if cap_height.is_none() {
                    let m = run.font_metrics();
                    if root.is_some_and(|r| m.ascent.round() == r.ascent && m.descent.round() == r.descent) {
                        cap_height = m.cap_height.filter(|h| h.is_finite() && *h > 0.);
                    }
                }
                let font_id = self.fonts.intern(run.font(), run.normalized_coords().iter().map(|c| NormalizedCoord::from_bits(c.to_bits())));
                let size_px = glyph_run.run().font_size();
                for glyph in glyph_run.positioned_glyphs() {
                    shaped += 1;
                    lacks_letter |= glyph.id == 0;
                    if glyph.id > u16::MAX as u32
                        || max_width.is_some_and(|lx| glyph.x > lx)
                        || max_y.is_some_and(|ly| glyph.y > ly)
                    {
                        continue;
                    }
                    glyphs.push(ShapedGlyph { font_id, glyph_id: glyph.id as u16, size_px, x_px: glyph.x, y_px: glyph.y });
                }
            }
        }
        let is_drawn_from_parts = shaped > text.chars().count();
        if (lacks_letter || is_drawn_from_parts || text.contains('\u{FE0F}')) && self.find_letters.as_ref().is_some_and(|find| find(&layout, &text, family)) {
            glyphs.retain(|glyph: &ShapedGlyph| glyph.glyph_id != 0);
        }
        let first = layout.lines().next().map(|line| *line.metrics());
        let baseline_px = first.map_or(0., |line| line.baseline);
        let control_shift_px = first.zip(cap_height).map_or(0., |(line, cap)| (line.line_height + cap) * 0.5 - baseline_px);
        let block_px = layout.lines().take(max_lines).map(|line| *line.metrics())
            .take_while(|line| max_y.is_none_or(|limit| line.baseline <= limit)).map(|line| line.line_height).sum();
        ShapedText { glyphs, baseline_px, control_shift_px, block_px }
    }

    fn rotation_turn_q(rotation: Rotation) -> u16 {
        let [cos, sin] = rotation.vector([1., 0.]);
        (sin.atan2(cos).to_degrees().rem_euclid(360.) * TURN_STEPS_PER_DEGREE).round() as u16 % TURN_STEPS
    }

    pub(crate) fn placed_glyph(
        &mut self, queue: &wgpu::Queue, font_id: u32, glyph_id: u16, size_px: f32, origin: [f32; 2], rotation: Rotation,
    ) -> Option<(Rect, CachedGlyph, Rotation)> {
        let turn_q = Self::rotation_turn_q(rotation);
        let quarter = |v: f32| (v * 4. + 0.5).floor() * 0.25;
        let pen = [quarter(origin[0]), if turn_q == 0 { (origin[1] + 0.5).floor() } else { quarter(origin[1]) }];
        let cell = pen.map(f32::floor);
        let phase = [0, 1].map(|axis| ((pen[axis] - cell[axis]) * 4.) as u8);
        let image = self.rasterize_glyph(queue, font_id, glyph_id, size_px, phase, turn_q)?;
        let rect = Rect::new(cell[0] + image.bearing_x, cell[1] + image.bearing_y, image.width as f32, image.height as f32);
        if image.is_color && turn_q != 0 { return Some((rotation.move_center(rect, pen), image, rotation)); }
        Some((rect, image, Rotation::IDENTITY))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn scaled_glyph(
        &mut self, queue: &wgpu::Queue, font_id: u32, glyph_id: u16, size_px: f32,
        origin: [f32; 2], scale: [f32; 2], rotation: Rotation,
    ) -> Option<(Rect, CachedGlyph, Rotation)> {
        let turn_q = Self::rotation_turn_q(rotation);
        let image = self.rasterize_glyph(queue, font_id, glyph_id, size_px, [0, 0], turn_q)?;
        let rect = Rect::new(
            origin[0] + image.bearing_x * scale[0],
            origin[1] + image.bearing_y * scale[1],
            image.width as f32 * scale[0],
            image.height as f32 * scale[1],
        );
        if image.is_color && turn_q != 0 { return Some((rotation.move_center(rect, origin), image, rotation)); }
        Some((rect, image, Rotation::IDENTITY))
    }

    fn rasterize_glyph(
        &mut self, queue: &wgpu::Queue, font_id: u32, glyph_id: u16, size_px: f32, phase: [u8; 2], turn_q: u16,
    ) -> Option<CachedGlyph> {
        let size_px = size_px.clamp(1.0, 256.0);
        let size_q = (size_px * 4.0).round() as u32;
        let key = GlyphCacheKey { font_id, glyph_id, size_q, phase, turn_q };
        if let Some(slot) = self.glyphs.get_mut(&key) {
            slot.used = self.frame;
            return slot.glyph;
        }

        let interned = self.fonts.fonts.get(font_id as usize)?;
        let font_data = interned.data.clone();
        let coords = interned.coords.clone();
        let location = LocationRef::new(&coords);
        let has_colr = interned.has_colr;
        let has_bitmap = interned.has_bitmap;
        let font_ref = FontRef::from_index(font_data.data.as_ref(), font_data.index).ok()?;
        let gid = GlyphId::from(glyph_id);

        let entry = (if has_colr {
            self.try_rasterize_colr(queue, &font_ref, gid, size_px, location)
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
        .map(|mut image| {
            image.bearing_x += f32::from(phase[0]) * 0.25;
            image.bearing_y += f32::from(phase[1]) * 0.25;
            image
        })
        .or_else(|| {
            let [cos, sin] = Rotation::degrees(f32::from(turn_q) / TURN_STEPS_PER_DEGREE).vector([1., 0.]);
            let [x, y] = phase.map(|quarters| f32::from(quarters) * 0.25);
            self.try_rasterize_outline(queue, font_id, size_q, &font_ref, gid, size_px, Transform::new(cos, sin, -sin, cos, x, y), location)
        });

        if !std::mem::take(&mut self.out_of_room) || entry.is_some() {
            self.glyphs.insert(key, GlyphSlot { glyph: entry, used: self.frame });
        }
        if entry.is_some() {
            self.raster_count = self.raster_count.saturating_add(1);
        }
        entry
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
        transform: Transform,
        location: LocationRef<'_>,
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
                    location,
                    HintingOptions::default(),
                )
                .ok()
            });

        let upright = transform.xy == 0. && transform.yx == 0.;
        let (mask, placement) = rasterize_outline_mask(&outline, size, location, hinted.as_ref().filter(|_| upright),
            transform, &mut self.pen_commands, &mut self.zeno_scratch)?;
        let (uv, alloc) = self.upload_alpha(queue, placement.width, placement.height, &mask)?;
        Some(CachedGlyph {
            uv,
            bearing_x: placement.left as f32,
            bearing_y: placement.top as f32,
            width: placement.width,
            height: placement.height,
            is_color: false,
            alloc,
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

        let ((uv, alloc), is_color) = if is_alpha_only {
            let scaled = if dst_w == src_w && dst_h == src_h { raw_rgba } else { resize_bilinear::<1>(&raw_rgba, src_w, src_h, dst_w, dst_h) };
            (self.upload_alpha(queue, dst_w, dst_h, &scaled)?, false)
        } else {
            let scaled = if dst_w == src_w && dst_h == src_h { raw_rgba } else { resize_bilinear::<4>(&raw_rgba, src_w, src_h, dst_w, dst_h) };
            (self.upload_color(queue, dst_w, dst_h, &scaled)?, true)
        };
        Some(CachedGlyph { uv, bearing_x, bearing_y, width: dst_w, height: dst_h, is_color, alloc })
    }

    fn try_rasterize_colr(
        &mut self,
        queue: &wgpu::Queue,
        font_ref: &FontRef<'_>,
        gid: GlyphId,
        size_px: f32,
        location: LocationRef<'_>,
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
            color_glyph.bounding_box(location, FontSize::new(size_px))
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
            location,
            scale,
            min_x,
            min_y,
            width,
            height,
            &mut self.zeno_scratch,
        );
        if color_glyph.paint(location, &mut painter).is_err() {
            return None;
        }
        let rgba = painter.finish();
        if !rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 0) {
            return None;
        }

        let (uv, alloc) = self.upload_color(queue, width, height, &rgba)?;
        Some(CachedGlyph {
            uv,
            bearing_x: min_x,
            bearing_y: min_y,
            width,
            height,
            is_color: true,
            alloc,
        })
    }

    fn upload_alpha(&mut self, queue: &wgpu::Queue, width: u32, height: u32, data: &[u8]) -> Option<([f32; 4], AllocId)> {
        let alloc = self.allocate(false, width, height)?;
        Some((upload_atlas_region(&alloc, &self.alpha_texture, queue, width, height, 1, data), alloc.id))
    }

    fn upload_color(&mut self, queue: &wgpu::Queue, width: u32, height: u32, rgba: &[u8]) -> Option<([f32; 4], AllocId)> {
        let alloc = self.allocate(true, width, height)?;
        Some((upload_atlas_region(&alloc, &self.color_texture, queue, width, height, 4, rgba), alloc.id))
    }

    fn allocate(&mut self, color: bool, width: u32, height: u32) -> Option<Allocation> {
        let size = size2((width + GLYPH_PADDING * 2) as i32, (height + GLYPH_PADDING * 2) as i32);
        let allocator = if color { &mut self.color_allocator } else { &mut self.alpha_allocator };
        loop {
            if let Some(alloc) = allocator.allocate(size) {
                return Some(alloc);
            }
            let stored = |slot: &GlyphSlot| slot.glyph.filter(|glyph| glyph.is_color == color);
            let Some(oldest) = self.glyphs.values().filter(|slot| stored(slot).is_some()).map(|slot| slot.used).min().filter(|used| *used < self.frame) else {
                self.out_of_room = true;
                return None;
            };
            for (_, slot) in self.glyphs.extract_if(|_, slot| slot.used == oldest && stored(slot).is_some()) {
                allocator.deallocate(slot.glyph.unwrap().alloc);
            }
        }
    }
}

fn upload_atlas_region(
    alloc: &Allocation,
    texture: &wgpu::Texture,
    queue: &wgpu::Queue,
    width: u32,
    height: u32,
    bpp: u32,
    data: &[u8],
) -> [f32; 4] {
    let (alloc_w, alloc_h) = (width + GLYPH_PADDING * 2, height + GLYPH_PADDING * 2);
    let (ox, oy) = (alloc.rectangle.min.x as u32, alloc.rectangle.min.y as u32);
    let (x, y) = (ox + GLYPH_PADDING, oy + GLYPH_PADDING);
    let row_bytes = (width * bpp) as usize;
    let mut padded = vec![0u8; (alloc_w * alloc_h * bpp) as usize];
    for row in 0..height {
        let src = (row * width * bpp) as usize;
        let dst = (((row + GLYPH_PADDING) * alloc_w + GLYPH_PADDING) * bpp) as usize;
        padded[dst..dst + row_bytes].copy_from_slice(&data[src..src + row_bytes]);
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d { x: ox, y: oy, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        &padded,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(alloc_w * bpp), rows_per_image: Some(alloc_h) },
        wgpu::Extent3d { width: alloc_w, height: alloc_h, depth_or_array_layers: 1 },
    );
    let inv = 1.0 / GLYPH_ATLAS_SIZE as f32;
    [x as f32 * inv, y as f32 * inv, (x + width) as f32 * inv, (y + height) as f32 * inv]
}

fn truncate_with_ellipsis(
    shaper: &mut TextShaper,
    text: &str,
    layout: &Layout<()>,
    style: TextStyle,
    scale: f32,
    limit_w: f32,
    allowed_lines: usize,
) -> String {
    let last_start = layout
        .lines()
        .nth(allowed_lines.saturating_sub(1))
        .map_or(0, |line| line.text_range().start.min(text.len()));
    let prefix = &text[..last_start];
    let tail = text[last_start..].split('\n').next().unwrap_or("");
    let boundaries: Vec<usize> = std::iter::once(0)
        .chain(tail.char_indices().map(|(i, c)| i + c.len_utf8()))
        .collect();
    let mut scratch = String::with_capacity(tail.len() + 4);
    let (mut lo, mut hi, mut best) = (0usize, boundaries.len() - 1, None);
    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        let end = boundaries[mid];
        scratch.clear();
        scratch.push_str(tail[..end].trim_end());
        scratch.push('…');
        let probe = shaper.layout(&scratch, style, scale, TextAlign::Start, Some(limit_w));
        let fits = probe.len() == 1
            && probe.lines().next().is_some_and(|l| l.metrics().advance <= limit_w + OVERFLOW_TOLERANCE_PX);
        if fits {
            best = Some(end);
            lo = mid + 1;
        } else if mid == 0 {
            break;
        } else {
            hi = mid - 1;
        }
    }
    best.map_or_else(String::new, |best| format!("{prefix}{}…", tail[..best].trim_end()))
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

fn resize_bilinear<const CH: usize>(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut dst = vec![0u8; (dst_w * dst_h) as usize * CH];
    let (sx, sy) = (src_w as f32 / dst_w as f32, src_h as f32 / dst_h as f32);
    for y in 0..dst_h {
        let fy = ((y as f32 + 0.5) * sy - 0.5).clamp(0.0, (src_h - 1) as f32);
        let (y0, wy) = (fy.floor() as u32, fy.fract());
        let y1 = (y0 + 1).min(src_h - 1);
        for x in 0..dst_w {
            let fx = ((x as f32 + 0.5) * sx - 0.5).clamp(0.0, (src_w - 1) as f32);
            let (x0, wx) = (fx.floor() as u32, fx.fract());
            let x1 = (x0 + 1).min(src_w - 1);
            let [i00, i10, i01, i11, out_i] = [
                (y0 * src_w + x0) as usize * CH,
                (y0 * src_w + x1) as usize * CH,
                (y1 * src_w + x0) as usize * CH,
                (y1 * src_w + x1) as usize * CH,
                (y * dst_w + x) as usize * CH,
            ];
            for c in 0..CH {
                let top = src[i00 + c] as f32 * (1.0 - wx) + src[i10 + c] as f32 * wx;
                let bot = src[i01 + c] as f32 * (1.0 - wx) + src[i11 + c] as f32 * wx;
                dst[out_i + c] = (top * (1.0 - wy) + bot * wy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    dst
}

struct ColrCanvas<'a> {
    outlines: &'a OutlineGlyphCollection<'a>,
    palette: &'a [[u8; 4]],
    location: LocationRef<'a>,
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
        location: LocationRef<'a>,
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
            location,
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
                DrawSettings::unhinted(FontSize::unscaled(), self.location),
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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    fn shaped_face(shaper: &mut TextShaper, weight: f32) -> Option<(FontData, Vec<NormalizedCoord>, GlyphId)> {
        let layout = shaper.layout("M", TextStyle::new(11.0 * 96.0 / 72.0).with_weight(weight), 1.0, TextAlign::Start, None);
        let run = layout.lines().next()?.runs().next()?;
        let glyph = run.clusters().flat_map(|c| c.glyphs()).find(|g| g.id != 0)?;
        let coords = run.normalized_coords().iter().map(|c| NormalizedCoord::from_bits(c.to_bits())).collect();
        Some((run.font().clone(), coords, GlyphId::from(glyph.id)))
    }

    #[test]
    fn named_face_shapes_at_physical_scale_and_falls_back_to_the_desktop_font() {
        let mut shaper = TextShaper::default();
        let collection = &mut shaper.font_cx.collection;
        let mono = collection.generic_families(GenericFamily::Monospace).next().expect("system monospace");
        let requested = ["Adwaita Sans", "Segoe UI", "Helvetica Neue", "Roboto", "Noto Sans", "Liberation Sans", "DejaVu Sans", "Arial"]
            .into_iter().find(|name| collection.family_id(name).is_some_and(|id| id != mono)).expect("system sans");
        collection.set_generic_families(GenericFamily::SansSerif, std::iter::once(mono));
        let mut shape = |family, scale| {
            let layout = shaper.layout("OKLCH 29", TextStyle::new(10.).with_weight(700.).with_family(family), scale, TextAlign::Start, None);
            let run = layout.lines().next().unwrap().runs().next().unwrap();
            (run.font().data.id(), run.font_size(), layout.width())
        };
        let (id, _, width) = shape(FontFamilyKind::Named(requested), 1.);
        for scale in [1., 2.] {
            let named = shape(FontFamilyKind::Named(requested), scale);
            let sans = shape(FontFamilyKind::SansSerif, scale);
            assert_ne!(named.0, sans.0);
            assert_eq!((named.0, named.1), (id, 10. * scale));
            assert!((named.2 - width * scale).abs() <= 1.);
            assert_eq!(shape(FontFamilyKind::Named("Unavailable UI Font"), scale), sans);
        }
    }

    #[test]
    fn variable_font_instances_keep_shaped_weights_in_hinted_and_unhinted_masks() {
        let mut shaper = TextShaper::default();
        let (font, _, _) = shaped_face(&mut shaper, 400.0).expect("system font for instance cache");
        let mut instances = FontInstances::default();
        let default = instances.intern(&font, std::iter::once(NormalizedCoord::ZERO));
        let heavy = instances.intern(&font, std::iter::once(NormalizedCoord::from_f32(0.5)));
        assert_ne!(heavy, default);
        assert_eq!(heavy, instances.intern(&font, std::iter::once(NormalizedCoord::from_f32(0.5))));
        let adwaita_installed = shaper.font_cx.collection.family_id("Adwaita Sans").is_some();
        let pair = ["Adwaita Sans", "Segoe UI Variable", "Roboto Flex", "Noto Sans", "Inter"].into_iter().find_map(|family| {
            let id = shaper.font_cx.collection.family_id(family)?;
            shaper.font_cx.collection.set_generic_families(GenericFamily::SansSerif, std::iter::once(id));
            let (regular, rc, rg) = shaped_face(&mut shaper, 400.0)?;
            let (bold, bc, bg) = shaped_face(&mut shaper, 700.0)?;
            (regular.data.id() == bold.data.id() && regular.index == bold.index && rg == bg && rc != bc)
                .then_some((regular, rc, bc, rg))
        });
        assert!(pair.is_some() || !adwaita_installed, "installed GTK UI font must exercise variable masks");
        let Some((font, rc, bc, glyph)) = pair else { return };
        let regular_id = instances.intern(&font, rc.iter().copied());
        let bold_id = instances.intern(&font, bc.iter().copied());
        assert_ne!(regular_id, bold_id);
        assert_eq!(regular_id, instances.intern(&font, rc.iter().copied()));
        assert_eq!(bold_id, instances.intern(&font, bc.iter().copied()));

        let font = FontRef::from_index(font.data.as_ref(), font.index).unwrap();
        let outlines = font.outline_glyphs();
        let outline = outlines.get(glyph).unwrap();
        let size = FontSize::new(11.0 * 96.0 / 72.0);
        let mut commands = Vec::new();
        let mut scratch = Scratch::new();
        for hinted in [false, true] {
            let mut draw = |coords: &[NormalizedCoord]| {
                let location = LocationRef::new(coords);
                let hints = hinted.then(|| HintingInstance::new(&outlines, size, location, HintingOptions::default()).unwrap());
                rasterize_outline_mask(&outline, size, location, hints.as_ref(), Transform::IDENTITY, &mut commands, &mut scratch).unwrap().0
            };
            let regular = draw(&rc);
            let bold = draw(&bc);
            assert_ne!(regular, bold);
            let coverage = |mask: &[u8]| mask.iter().map(|v| u64::from(*v)).sum::<u64>();
            assert!(coverage(&bold) > coverage(&regular));
        }
    }
}
