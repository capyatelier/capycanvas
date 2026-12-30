use crate::api::ProposalMedia;
use crate::fonts::InstantiatedFace;
use crate::outlines::{OutlineCache, rect_outline};
use harfrust::GlyphId;
use layer_core::authored::{
    Affine64,
    text::{
        Gradient, GradientBox, GradientKind, GradientMix, GradientSpread, OutlineSegment,
        TextOutline, canon_f64,
    },
    vector::{Fill, FillRule, Paint, PaintEntry, Style},
};
use layer_core::color::{RgbColor, RgbSpace};
use read_fonts::{
    model::glyph::{
        bitmap::{Origin, Pixels},
        color::{Brush, Color, ColorStop, CompositeMode, Extend, PaintSink},
    },
    types::{BoundingBox, Matrix},
};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct ColorVectorLayer {
    pub outline: TextOutline,
    pub local_transform_em: Affine64,
    pub paint: Arc<Style>,
    pub has_gradient_in_em: bool,
}

#[derive(Clone, Debug)]
pub enum GlyphColorVisual {
    VectorLayers(Vec<ColorVectorLayer>),
    Bitmap {
        media: ProposalMedia,
        pixel_to_em: Affine64,
        has_coverage: bool,
    },
}

fn font_matrix_to_em(m: Matrix<f32>, upem: f64) -> Affine64 {
    Affine64([
        canon_f64(f64::from(m.xx)),
        canon_f64(-f64::from(m.yx)),
        canon_f64(-f64::from(m.xy)),
        canon_f64(f64::from(m.yy)),
        canon_f64(f64::from(m.dx) / upem),
        canon_f64(-f64::from(m.dy) / upem),
    ])
}

fn resolve_cpal_color(
    palette: Option<&[Color]>,
    palette_index: u16,
    alpha_mul: f32,
    foreground: RgbColor,
) -> RgbColor {
    let a_mul = alpha_mul.clamp(0.0, 1.0);
    if palette_index == 0xFFFF {
        let mut rgba = foreground.rgba;
        rgba[3] = (rgba[3] * a_mul).clamp(0.0, 1.0);
        return RgbColor::new(foreground.space, rgba).unwrap_or(foreground);
    }
    if let Some(colors) = palette
        && let Some(c) = colors.get(usize::from(palette_index))
    {
        let r = f32::from(c.red) / 255.0;
        let g = f32::from(c.green) / 255.0;
        let b = f32::from(c.blue) / 255.0;
        let a = (f32::from(c.alpha) / 255.0 * a_mul).clamp(0.0, 1.0);
        return RgbColor::new(RgbSpace::Srgb, [r, g, b, a]).unwrap_or(RgbColor::BLACK);
    }
    RgbColor::BLACK
}

fn map_extend(ext: Extend) -> GradientSpread {
    match ext {
        Extend::Repeat => GradientSpread::Repeat,
        Extend::Reflect => GradientSpread::Reflect,
        _ => GradientSpread::Pad,
    }
}

fn convert_stops(
    stops: &[ColorStop],
    palette: Option<&[Color]>,
    foreground: RgbColor,
) -> Box<[(f64, RgbColor)]> {
    let mut out: Vec<(f64, RgbColor)> = stops
        .iter()
        .map(|s| {
            (
                canon_f64(f64::from(s.offset).clamp(0.0, 1.0)),
                resolve_cpal_color(palette, s.palette_index, s.alpha, foreground),
            )
        })
        .collect();
    if out.len() == 1 {
        let c = out[0].1;
        out = vec![(0.0, c), (1.0, c)];
    }
    out.into()
}

pub fn foreground_from_style(style: Option<&Style>) -> RgbColor {
    if let Some(st) = style {
        for entry in st.entries.iter() {
            if let PaintEntry::Fill(f) = entry
                && let Paint::Color { color, .. } = f.paint
            {
                return color;
            }
        }
    }
    RgbColor::BLACK
}

pub fn bake_em_style_to_frame(
    style: &Style,
    glyph_to_frame: Affine64,
    fallback_to_frame: Affine64,
) -> Result<Arc<Style>, &'static str> {
    if !glyph_to_frame.0.iter().all(|v| v.is_finite()) {
        return Err("Color glyph gradient transform is not finite");
    }
    let map = if glyph_to_frame.has_area() { glyph_to_frame } else { fallback_to_frame };
    let entries: Vec<PaintEntry> = style
        .entries
        .iter()
        .map(|e| match e {
            PaintEntry::Fill(f) => Ok(PaintEntry::Fill(Fill {
                paint: match &f.paint {
                    Paint::Gradient { gradient, unknown } => {
                        let mut g = (**gradient).clone();
                        g.transform = map.compose(g.transform).canonical();
                        if !layer_core::authored::text::check_invertible(g.transform) {
                            return Err("Baked color glyph gradient transform is not invertible");
                        }
                        Paint::Gradient {
                            gradient: Arc::new(g),
                            unknown: unknown.clone(),
                        }
                    }
                    other => other.clone(),
                },
                unknown: f.unknown.clone(),
            })),
            other => Ok(other.clone()),
        })
        .collect::<Result<_, _>>()?;
    Ok(Arc::new(Style {
        entries: entries.into(),
    }))
}

#[derive(Clone, Copy)]
enum ClipKind {
    Glyph(GlyphId, Affine64),
    Box(BoundingBox<f32>, Affine64),
}

struct ColrVectorCollector<'a> {
    face: &'a InstantiatedFace,
    upem: f64,
    palette: Option<&'a [Color]>,
    foreground: RgbColor,
    outline_cache: &'a mut OutlineCache,
    transform_stack: Vec<Affine64>,
    clip_stack: Vec<ClipKind>,
    layer_depth: usize,
    needs_raster: bool,
    layers: Vec<ColorVectorLayer>,
}

impl<'a> ColrVectorCollector<'a> {
    fn cur_transform(&self) -> Affine64 {
        *self.transform_stack.last().unwrap_or(&Affine64::default())
    }

    fn push_brush_layer(
        &mut self,
        outline: TextOutline,
        outline_m: Affine64,
        brush_m: Affine64,
        brush: Brush<'_>,
    ) {
        match brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => {
                let color = resolve_cpal_color(self.palette, palette_index, alpha, self.foreground);
                let style = Arc::new(Style {
                    entries: vec![PaintEntry::Fill(Fill {
                        paint: Paint::Color {
                            color,
                            unknown: None,
                        },
                        unknown: None,
                    })]
                    .into(),
                });
                self.layers.push(ColorVectorLayer {
                    outline,
                    local_transform_em: outline_m,
                    paint: style,
                    has_gradient_in_em: false,
                });
            }
            Brush::LinearGradient {
                p0,
                p1,
                color_stops,
                extend,
            } => {
                if color_stops.is_empty() {
                    return;
                }
                let s0 = [f64::from(p0.x) / self.upem, -f64::from(p0.y) / self.upem];
                let s1 = [f64::from(p1.x) / self.upem, -f64::from(p1.y) / self.upem];
                let grad = Arc::new(Gradient {
                    kind: GradientKind::Linear {
                        start: [canon_f64(s0[0]), canon_f64(s0[1])],
                        end: [canon_f64(s1[0]), canon_f64(s1[1])],
                    },
                    box_mode: GradientBox::Absolute,
                    spread: map_extend(extend),
                    mix: GradientMix::Srgb,
                    transform: brush_m,
                    stops: convert_stops(color_stops, self.palette, self.foreground),
                });
                let style = Arc::new(Style {
                    entries: vec![PaintEntry::Fill(Fill {
                        paint: Paint::Gradient {
                            gradient: grad,
                            unknown: None,
                        },
                        unknown: None,
                    })]
                    .into(),
                });
                self.layers.push(ColorVectorLayer {
                    outline,
                    local_transform_em: outline_m,
                    paint: style,
                    has_gradient_in_em: true,
                });
            }
            Brush::RadialGradient {
                c0,
                r0,
                c1,
                r1,
                color_stops,
                extend,
            } => {
                if color_stops.is_empty() {
                    return;
                }
                let p0 = [f64::from(c0.x) / self.upem, -f64::from(c0.y) / self.upem];
                let p1 = [f64::from(c1.x) / self.upem, -f64::from(c1.y) / self.upem];
                let grad = Arc::new(Gradient {
                    kind: GradientKind::Radial {
                        center0: [canon_f64(p0[0]), canon_f64(p0[1])],
                        radius0: canon_f64((f64::from(r0) / self.upem).max(0.0)),
                        center1: [canon_f64(p1[0]), canon_f64(p1[1])],
                        radius1: canon_f64((f64::from(r1) / self.upem).max(0.0)),
                    },
                    box_mode: GradientBox::Absolute,
                    spread: map_extend(extend),
                    mix: GradientMix::Srgb,
                    transform: brush_m,
                    stops: convert_stops(color_stops, self.palette, self.foreground),
                });
                let style = Arc::new(Style {
                    entries: vec![PaintEntry::Fill(Fill {
                        paint: Paint::Gradient {
                            gradient: grad,
                            unknown: None,
                        },
                        unknown: None,
                    })]
                    .into(),
                });
                self.layers.push(ColorVectorLayer {
                    outline,
                    local_transform_em: outline_m,
                    paint: style,
                    has_gradient_in_em: true,
                });
            }
            Brush::SweepGradient { .. } => {
                self.needs_raster = true;
            }
        }
    }
}

impl PaintSink for ColrVectorCollector<'_> {
    fn push_transform(&mut self, transform: Matrix<f32>) {
        let cur = self.cur_transform();
        let next = cur.compose(font_matrix_to_em(transform, self.upem));
        self.transform_stack.push(next);
    }

    fn pop_transform(&mut self) {
        if self.transform_stack.len() > 1 {
            self.transform_stack.pop();
        }
    }

    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        self.clip_stack
            .push(ClipKind::Glyph(glyph, self.cur_transform()));
    }

    fn push_clip_box(&mut self, clip_box: BoundingBox<f32>) {
        self.clip_stack
            .push(ClipKind::Box(clip_box, self.cur_transform()));
    }

    fn pop_clip(&mut self) {
        self.clip_stack.pop();
    }

    fn fill(&mut self, brush: Brush<'_>) {
        if self.needs_raster {
            return;
        }
        let glyph_clips: Vec<(GlyphId, Affine64)> = self
            .clip_stack
            .iter()
            .filter_map(|c| match *c {
                ClipKind::Glyph(g, m) => Some((g, m)),
                ClipKind::Box(..) => None,
            })
            .collect();
        if glyph_clips.len() > 1 || self.layer_depth > 0 {
            self.needs_raster = true;
            return;
        }
        let brush_m = self.cur_transform();
        if let Some((gid, outline_m)) = glyph_clips.first().copied() {
            if let Some(outline) = self.outline_cache.get_or_extract(
                self.face.loaded.key.0,
                self.face.loaded.face_index,
                &self.face.instance,
                false,
                gid,
            ) {
                self.push_brush_layer((*outline).clone(), outline_m, brush_m, brush);
            }
        } else if let Some(ClipKind::Box(bb, bm)) = self.clip_stack.last().copied() {
            let outline = rect_outline(
                (f64::from(bb.x_min) / self.upem) as f32,
                (-f64::from(bb.y_max) / self.upem) as f32,
                (f64::from(bb.x_max) / self.upem) as f32,
                (-f64::from(bb.y_min) / self.upem) as f32,
            );
            self.push_brush_layer(outline, bm, brush_m, brush);
        }
    }

    fn push_layer(&mut self, composite_mode: CompositeMode) {
        if composite_mode != CompositeMode::SrcOver {
            self.needs_raster = true;
        }
        self.layer_depth += 1;
    }

    fn pop_layer(&mut self) {
        self.layer_depth = self.layer_depth.saturating_sub(1);
    }
}

fn flatten_outline_polygons(outline: &TextOutline, m: Affine64) -> Vec<Vec<[f64; 2]>> {
    let mut polys = Vec::with_capacity(outline.contours.len());
    for c in outline.contours.iter() {
        let mut pts = Vec::new();
        let mut prev = m.map([f64::from(c.start[0]), f64::from(c.start[1])]);
        pts.push(prev);
        for seg in c.segments.iter() {
            match *seg {
                OutlineSegment::Line(p) => {
                    prev = m.map([f64::from(p[0]), f64::from(p[1])]);
                    pts.push(prev);
                }
                OutlineSegment::Cubic(c1, c2, p) => {
                    let p0 = prev;
                    let p1 = m.map([f64::from(c1[0]), f64::from(c1[1])]);
                    let p2 = m.map([f64::from(c2[0]), f64::from(c2[1])]);
                    let p3 = m.map([f64::from(p[0]), f64::from(p[1])]);
                    const STEPS: usize = 12;
                    for s in 1..=STEPS {
                        let t = s as f64 / STEPS as f64;
                        let u = 1.0 - t;
                        let x = u * u * u * p0[0]
                            + 3.0 * u * u * t * p1[0]
                            + 3.0 * u * t * t * p2[0]
                            + t * t * t * p3[0];
                        let y = u * u * u * p0[1]
                            + 3.0 * u * u * t * p1[1]
                            + 3.0 * u * t * t * p2[1]
                            + t * t * t * p3[1];
                        pts.push([x, y]);
                    }
                    prev = p3;
                }
            }
        }
        if pts.len() >= 3 {
            polys.push(pts);
        }
    }
    polys
}

fn point_in_polys(px: f64, py: f64, polys: &[Vec<[f64; 2]>], rule: FillRule) -> bool {
    let mut winding = 0i32;
    for poly in polys {
        let n = poly.len();
        for i in 0..n {
            let a = poly[i];
            let b = poly[(i + 1) % n];
            if a[1] <= py {
                if b[1] > py {
                    let cross = (b[0] - a[0]) * (py - a[1]) - (px - a[0]) * (b[1] - a[1]);
                    if cross > 0.0 {
                        winding += 1;
                    }
                }
            } else if b[1] <= py {
                let cross = (b[0] - a[0]) * (py - a[1]) - (px - a[0]) * (b[1] - a[1]);
                if cross < 0.0 {
                    winding -= 1;
                }
            }
        }
    }
    match rule {
        FillRule::NonZero => winding != 0,
        FillRule::EvenOdd => winding % 2 != 0,
    }
}

fn eval_stops_srgb(stops: &[(f64, RgbColor)], mut t: f64, spread: Extend) -> [f64; 4] {
    if stops.is_empty() {
        return [0.0, 0.0, 0.0, 0.0];
    }
    t = match spread {
        Extend::Repeat => t.rem_euclid(1.0),
        Extend::Reflect => {
            let r = t.rem_euclid(2.0);
            if r <= 1.0 { r } else { 2.0 - r }
        }
        _ => t.clamp(0.0, 1.0),
    };
    if t <= stops[0].0 {
        let c = stops[0].1.rgba;
        return [f64::from(c[0]), f64::from(c[1]), f64::from(c[2]), f64::from(c[3])];
    }
    for win in stops.windows(2) {
        if t <= win[1].0 {
            let span = (win[1].0 - win[0].0).max(1e-9);
            let f = ((t - win[0].0) / span).clamp(0.0, 1.0);
            let a = win[0].1.rgba;
            let b = win[1].1.rgba;
            return [
                f64::from(a[0]) + (f64::from(b[0]) - f64::from(a[0])) * f,
                f64::from(a[1]) + (f64::from(b[1]) - f64::from(a[1])) * f,
                f64::from(a[2]) + (f64::from(b[2]) - f64::from(a[2])) * f,
                f64::from(a[3]) + (f64::from(b[3]) - f64::from(a[3])) * f,
            ];
        }
    }
    let c = stops.last().unwrap().1.rgba;
    [f64::from(c[0]), f64::from(c[1]), f64::from(c[2]), f64::from(c[3])]
}

fn blend_channel(sc: f64, dc: f64, mode: CompositeMode) -> f64 {
    match mode {
        CompositeMode::Multiply => sc * dc,
        CompositeMode::Screen => sc + dc - sc * dc,
        CompositeMode::SoftLight => {
            if sc <= 0.5 {
                dc - (1.0 - 2.0 * sc) * dc * (1.0 - dc)
            } else {
                let d = if dc <= 0.25 {
                    ((16.0 * dc - 12.0) * dc + 4.0) * dc
                } else {
                    libm::sqrt(dc)
                };
                dc + (2.0 * sc - 1.0) * (d - dc)
            }
        }
        _ => sc,
    }
}

fn composite_pixel(dst: [f64; 4], src: [f64; 4], mode: CompositeMode) -> [f64; 4] {
    let sa = src[3].clamp(0.0, 1.0);
    let da = dst[3].clamp(0.0, 1.0);
    match mode {
        CompositeMode::Clear => [0.0, 0.0, 0.0, 0.0],
        CompositeMode::Src => src,
        CompositeMode::Dest => dst,
        CompositeMode::SrcIn => {
            let a = sa * da;
            [src[0], src[1], src[2], a]
        }
        CompositeMode::DestIn => {
            let a = sa * da;
            [dst[0], dst[1], dst[2], a]
        }
        CompositeMode::SrcOut => {
            let a = sa * (1.0 - da);
            [src[0], src[1], src[2], a]
        }
        CompositeMode::DestOut => {
            let a = da * (1.0 - sa);
            [dst[0], dst[1], dst[2], a]
        }
        CompositeMode::Plus => [
            (src[0] * sa + dst[0] * da).min(1.0),
            (src[1] * sa + dst[1] * da).min(1.0),
            (src[2] * sa + dst[2] * da).min(1.0),
            (sa + da).min(1.0),
        ],
        CompositeMode::Multiply | CompositeMode::Screen | CompositeMode::SoftLight => {
            let out_a = sa + da * (1.0 - sa);
            if out_a <= 1e-9 {
                return [0.0, 0.0, 0.0, 0.0];
            }
            let mut rgb = [0.0f64; 3];
            for ch in 0..3 {
                let b = blend_channel(src[ch], dst[ch], mode);
                let premul = sa * (1.0 - da) * src[ch] + da * (1.0 - sa) * dst[ch] + sa * da * b;
                rgb[ch] = (premul / out_a).clamp(0.0, 1.0);
            }
            [rgb[0], rgb[1], rgb[2], out_a.clamp(0.0, 1.0)]
        }
        _ => {
            let out_a = sa + da * (1.0 - sa);
            if out_a <= 1e-9 {
                return [0.0, 0.0, 0.0, 0.0];
            }
            let mut rgb = [0.0f64; 3];
            for ch in 0..3 {
                rgb[ch] = ((src[ch] * sa + dst[ch] * da * (1.0 - sa)) / out_a).clamp(0.0, 1.0);
            }
            [rgb[0], rgb[1], rgb[2], out_a.clamp(0.0, 1.0)]
        }
    }
}

struct ColrRasterSink<'a> {
    face: &'a InstantiatedFace,
    upem: f64,
    palette: Option<&'a [Color]>,
    foreground: RgbColor,
    outline_cache: &'a mut OutlineCache,
    width: u32,
    height: u32,
    em_to_px: Affine64,
    px_to_em: Affine64,
    transform_stack: Vec<Affine64>,
    clip_masks: Vec<Vec<u8>>,
    layer_stack: Vec<(CompositeMode, Vec<[f64; 4]>)>,
}

impl<'a> ColrRasterSink<'a> {
    fn cur_transform(&self) -> Affine64 {
        *self.transform_stack.last().unwrap_or(&Affine64::default())
    }

    fn raster_outline_mask(&self, outline: &TextOutline, outline_em_m: Affine64) -> Vec<u8> {
        let m = self.em_to_px.compose(outline_em_m);
        let polys = flatten_outline_polygons(outline, m);
        let len = (self.width as usize) * (self.height as usize);
        let mut mask = vec![0u8; len];
        let prev = self.clip_masks.last();
        for y in 0..self.height {
            let py = f64::from(y) + 0.5;
            for x in 0..self.width {
                let idx = (y * self.width + x) as usize;
                if prev.is_some_and(|pm| pm[idx] == 0) {
                    continue;
                }
                let px = f64::from(x) + 0.5;
                if point_in_polys(px, py, &polys, outline.rule) {
                    mask[idx] = 255;
                }
            }
        }
        mask
    }
}

impl PaintSink for ColrRasterSink<'_> {
    fn push_transform(&mut self, transform: Matrix<f32>) {
        let cur = self.cur_transform();
        self.transform_stack
            .push(cur.compose(font_matrix_to_em(transform, self.upem)));
    }

    fn pop_transform(&mut self) {
        if self.transform_stack.len() > 1 {
            self.transform_stack.pop();
        }
    }

    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        let m = self.cur_transform();
        let mask = if let Some(outline) = self.outline_cache.get_or_extract(
            self.face.loaded.key.0,
            self.face.loaded.face_index,
            &self.face.instance,
            false,
            glyph,
        ) {
            self.raster_outline_mask(&outline, m)
        } else {
            vec![0u8; (self.width as usize) * (self.height as usize)]
        };
        self.clip_masks.push(mask);
    }

    fn push_clip_box(&mut self, clip_box: BoundingBox<f32>) {
        let outline = rect_outline(
            (f64::from(clip_box.x_min) / self.upem) as f32,
            (-f64::from(clip_box.y_max) / self.upem) as f32,
            (f64::from(clip_box.x_max) / self.upem) as f32,
            (-f64::from(clip_box.y_min) / self.upem) as f32,
        );
        let mask = self.raster_outline_mask(&outline, self.cur_transform());
        self.clip_masks.push(mask);
    }

    fn pop_clip(&mut self) {
        self.clip_masks.pop();
    }

    fn fill(&mut self, brush: Brush<'_>) {
        let cur_m = self.cur_transform();
        let inv_brush = cur_m.inverse().unwrap_or_default();
        let width = self.width;
        let height = self.height;
        let px_to_em = self.px_to_em;
        let upem = self.upem;
        let palette = self.palette;
        let foreground = self.foreground;
        let clip = self.clip_masks.last();
        let Some((_, canvas)) = self.layer_stack.last_mut() else {
            return;
        };

        for y in 0..height {
            for x in 0..width {
                let idx = (y * width + x) as usize;
                if clip.is_some_and(|cm| cm[idx] == 0) {
                    continue;
                }
                let em_pt = px_to_em.map([f64::from(x) + 0.5, f64::from(y) + 0.5]);
                let bp = inv_brush.map(em_pt);
                let src = match &brush {
                    Brush::Solid {
                        palette_index,
                        alpha,
                    } => {
                        let c = resolve_cpal_color(
                            palette,
                            *palette_index,
                            *alpha,
                            foreground,
                        )
                        .rgba;
                        [f64::from(c[0]), f64::from(c[1]), f64::from(c[2]), f64::from(c[3])]
                    }
                    Brush::LinearGradient {
                        p0,
                        p1,
                        color_stops,
                        extend,
                    } => {
                        let stops = convert_stops(color_stops, palette, foreground);
                        let a = [f64::from(p0.x) / upem, -f64::from(p0.y) / upem];
                        let b = [f64::from(p1.x) / upem, -f64::from(p1.y) / upem];
                        let dx = b[0] - a[0];
                        let dy = b[1] - a[1];
                        let len2 = dx * dx + dy * dy;
                        let t = if len2 > 1e-12 {
                            ((bp[0] - a[0]) * dx + (bp[1] - a[1]) * dy) / len2
                        } else {
                            0.0
                        };
                        eval_stops_srgb(&stops, t, *extend)
                    }
                    Brush::RadialGradient {
                        c0,
                        r0,
                        c1,
                        r1,
                        color_stops,
                        extend,
                    } => {
                        let stops = convert_stops(color_stops, palette, foreground);
                        let center = [f64::from(c1.x) / upem, -f64::from(c1.y) / upem];
                        let _ = c0;
                        let rad0 = f64::from(*r0) / upem;
                        let rad1 = (f64::from(*r1) / upem).max(1e-9);
                        let dist = libm::hypot(bp[0] - center[0], bp[1] - center[1]);
                        let t = (dist - rad0) / (rad1 - rad0).max(1e-9);
                        eval_stops_srgb(&stops, t, *extend)
                    }
                    Brush::SweepGradient {
                        c0,
                        start_angle,
                        end_angle,
                        color_stops,
                        extend,
                    } => {
                        let stops = convert_stops(color_stops, palette, foreground);
                        let center = [f64::from(c0.x) / upem, -f64::from(c0.y) / upem];
                        let ang = libm::atan2(bp[1] - center[1], bp[0] - center[0])
                            .to_degrees()
                            .rem_euclid(360.0);
                        let span = f64::from(*end_angle - *start_angle);
                        let t = if span.abs() > 1e-6 {
                            (ang - f64::from(*start_angle)) / span
                        } else {
                            0.0
                        };
                        eval_stops_srgb(&stops, t, *extend)
                    }
                };
                canvas[idx] = composite_pixel(canvas[idx], src, CompositeMode::SrcOver);
            }
        }
    }

    fn push_layer(&mut self, composite_mode: CompositeMode) {
        let len = (self.width as usize) * (self.height as usize);
        self.layer_stack
            .push((composite_mode, vec![[0.0, 0.0, 0.0, 0.0]; len]));
    }

    fn pop_layer(&mut self) {
        if self.layer_stack.len() <= 1 {
            return;
        }
        let Some((mode, src_layer)) = self.layer_stack.pop() else {
            return;
        };
        if let Some((_, dst_layer)) = self.layer_stack.last_mut() {
            for (d, s) in dst_layer.iter_mut().zip(src_layer.iter()) {
                *d = composite_pixel(*d, *s, mode);
            }
        }
    }
}

const LARGEST_PNG_LETTER: u32 = 1024;

fn read_png_letter(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let (width, height) = reader.info().size();
    if width.max(height) > LARGEST_PNG_LETTER {
        return None;
    }
    let mut pixels = vec![0; reader.output_buffer_size()?];
    if reader.next_frame(&mut pixels).ok()?.color_type == png::ColorType::GrayscaleAlpha {
        pixels = pixels.as_chunks::<2>().0.iter().flat_map(|&[shade, alpha]| [shade, shade, shade, alpha]).collect();
    }
    Some((width, height, pixels))
}

pub fn extract_color_visual(
    face: &InstantiatedFace,
    gid: GlyphId,
    effective_px: f64,
    foreground: RgbColor,
    outline_cache: &mut OutlineCache,
) -> Option<GlyphColorVisual> {
    let upem = f64::from(face.instance.units_per_em().max(1));

    if let Some(cg) = face.instance.color_glyphs().get(gid) {
        let pal = face.instance.palettes().get(0);
        let colors = pal.as_ref().map(|p| p.colors());
        let mut collector = ColrVectorCollector {
            face,
            upem,
            palette: colors,
            foreground,
            outline_cache,
            transform_stack: vec![Affine64::default()],
            clip_stack: Vec::new(),
            layer_depth: 0,
            needs_raster: false,
            layers: Vec::new(),
        };
        if cg.paint(&mut collector).is_ok() {
            if !collector.needs_raster && !collector.layers.is_empty() {
                return Some(GlyphColorVisual::VectorLayers(collector.layers));
            }
            if collector.needs_raster {
                let ext = cg.extents().ok();
                let (x0, y0, w_em, h_em) = if let Some(e) = ext
                    && e.width > 0.0
                    && e.height < 0.0
                {
                    (
                        f64::from(e.x_bearing) / upem,
                        -f64::from(e.y_bearing) / upem,
                        f64::from(e.width) / upem,
                        f64::from(-e.height) / upem,
                    )
                } else {
                    (0.0, -0.8, 1.0, 1.0)
                };
                let dim = effective_px.ceil().clamp(16.0, 128.0) as u32;
                let pw = (dim as f64 * (w_em / h_em.max(1e-6)).clamp(0.25, 4.0)).round().clamp(16.0, 128.0) as u32;
                let ph = dim;
                let px_to_em = Affine64([
                    canon_f64(w_em / f64::from(pw)),
                    0.0,
                    0.0,
                    canon_f64(h_em / f64::from(ph)),
                    canon_f64(x0),
                    canon_f64(y0),
                ]);
                let em_to_px = px_to_em.inverse().unwrap_or_default();
                let mut rsink = ColrRasterSink {
                    face,
                    upem,
                    palette: colors,
                    foreground,
                    outline_cache,
                    width: pw,
                    height: ph,
                    em_to_px,
                    px_to_em,
                    transform_stack: vec![Affine64::default()],
                    clip_masks: Vec::new(),
                    layer_stack: vec![(
                        CompositeMode::SrcOver,
                        vec![[0.0, 0.0, 0.0, 0.0]; (pw as usize) * (ph as usize)],
                    )],
                };
                if cg.paint(&mut rsink).is_ok() {
                    let mut rgba8 = Vec::with_capacity((pw as usize) * (ph as usize) * 4);
                    let mut has_cov = false;
                    for px in &rsink.layer_stack[0].1 {
                        let a = (px[3].clamp(0.0, 1.0) * 255.0).round() as u8;
                        if a > 0 {
                            has_cov = true;
                        }
                        rgba8.push((px[0].clamp(0.0, 1.0) * 255.0).round() as u8);
                        rgba8.push((px[1].clamp(0.0, 1.0) * 255.0).round() as u8);
                        rgba8.push((px[2].clamp(0.0, 1.0) * 255.0).round() as u8);
                        rgba8.push(a);
                    }
                    return Some(GlyphColorVisual::Bitmap {
                        media: ProposalMedia {
                            width: pw,
                            height: ph,
                            rgba8: Arc::from(rgba8),
                        },
                        pixel_to_em: px_to_em,
                        has_coverage: has_cov,
                    });
                }
            }
        }
    }

    if let Some(bm) = face
        .instance
        .bitmap_strikes()
        .select_bitmap(gid, Some(effective_px as f32))
    {
        let (mut w, mut h) = (bm.width(), bm.height());
        if w == 0 || h == 0 {
            return None;
        }
        let mut rgba8 = Vec::with_capacity((w as usize) * (h as usize) * 4);
        let mut has_cov = false;
        match bm.pixels() {
            Pixels::Bgra(bgra) => {
                for y in 0..h {
                    for x in 0..w {
                        let [b, g, r, a] = bgra.pixel(x, y).unwrap_or([0, 0, 0, 0]);
                        if a > 0 {
                            has_cov = true;
                        }
                        let (r, g, b) = if a == 0 || a == 255 {
                            (r, g, b)
                        } else {
                            let af = f32::from(a) / 255.0;
                            (
                                (f32::from(r) / af).round().clamp(0.0, 255.0) as u8,
                                (f32::from(g) / af).round().clamp(0.0, 255.0) as u8,
                                (f32::from(b) / af).round().clamp(0.0, 255.0) as u8,
                            )
                        };
                        rgba8.extend_from_slice(&[r, g, b, a]);
                    }
                }
            }
            Pixels::Mask(mask) => {
                let fg = foreground.rgba;
                let fr = (fg[0].clamp(0.0, 1.0) * 255.0).round() as u8;
                let fg_g = (fg[1].clamp(0.0, 1.0) * 255.0).round() as u8;
                let fb = (fg[2].clamp(0.0, 1.0) * 255.0).round() as u8;
                let fa = fg[3].clamp(0.0, 1.0);
                for y in 0..h {
                    for x in 0..w {
                        let cov = mask.pixel(x, y).unwrap_or(0);
                        let a = ((f32::from(cov) * fa).round().clamp(0.0, 255.0)) as u8;
                        if a > 0 {
                            has_cov = true;
                        }
                        rgba8.extend_from_slice(&[fr, fg_g, fb, a]);
                    }
                }
            }
            Pixels::Png(bytes) => {
                (w, h, rgba8) = read_png_letter(bytes)?;
                has_cov = rgba8.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0);
            }
        }
        let ppem_x = f64::from(bm.ppem_x().max(1));
        let ppem_y = f64::from(bm.ppem_y().max(1));
        let ox = f64::from(bm.x_bearing()) / upem;
        let oy = f64::from(bm.y_bearing()) / upem;
        let inner_top = match bm.origin() {
            Origin::TopLeft => bm.inner_y_bearing(),
            Origin::BottomLeft => bm.inner_y_bearing() + h as i32,
        };
        let em_left = ox + f64::from(bm.inner_x_bearing()) / ppem_x;
        let em_top = -(oy + f64::from(inner_top) / ppem_y);
        let pixel_to_em = Affine64([
            canon_f64(1.0 / ppem_x),
            0.0,
            0.0,
            canon_f64(1.0 / ppem_y),
            canon_f64(em_left),
            canon_f64(em_top),
        ]);
        return Some(GlyphColorVisual::Bitmap {
            media: ProposalMedia {
                width: w,
                height: h,
                rgba8: Arc::from(rgba8),
            },
            pixel_to_em,
            has_coverage: has_cov,
        });
    }

    None
}
