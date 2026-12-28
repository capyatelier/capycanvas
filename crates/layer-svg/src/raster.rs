use crate::dom::{
    ViewRect, collect_ids_and_flags, parse_roxml_doc, parse_view_box, resolve_root_viewport,
    select_switch_child, viewbox_transform,
};
use crate::effect_area::with_effects_limited_to;
use crate::limits::{
    SvgImportError, SvgImportLimits, check_cancelled, decode_data_uri, is_external_reference,
};
use crate::own_box::read_svg_text;
use crate::style::{
    ComputedStyle, LengthAxis, StyleTexts, Stylesheet, UnitContext, XLINK_NS, affine_scale, affine_translate,
};
use crate::text::fonts::EmbeddedFonts;
use layer_core::authored::vector::{FillRule, PathGeometry};
use layer_core::authored::{Affine64, Image, ImageInterpolation, ImageObject};
use layer_core::color::source::{SourceBuilder, SourceChannels, SourceImage, SourceInterpretation};
use layer_core::color::{ColorProfile, DocumentColor, RgbSpace, SampleDepth};
use layer_text::FontSource;
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::str::FromStr;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

fn photo_decode_limits(limits: &SvgImportLimits) -> layer_color::photo::DecodeLimits {
    layer_color::photo::DecodeLimits {
        source_bytes: limits.photo.source_bytes.min(limits.max_data_uri_bytes),
        codec_bytes: limits.photo.codec_bytes.min(limits.max_data_uri_bytes),
        dimension: limits.photo.dimension.min(limits.max_dimension),
    }
}

#[expect(clippy::too_many_arguments, reason = "Embedded image decode takes href, placement box, preserveAspectRatio, transform, fonts, limits and cancellation")]
pub fn decode_embedded_image(
    href: &str,
    x: f64,
    y: f64,
    w_opt: Option<f64>,
    h_opt: Option<f64>,
    par_raw: Option<&str>,
    world_tx: Affine64,
    caller_fonts: Option<&dyn FontSource>,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<Option<ImageObject>, SvgImportError> {
    check_cancelled(cancelled)?;
    if is_external_reference(href) {
        return Ok(None);
    }
    let (mime, bytes) = decode_data_uri(href, limits, cancelled)?;
    if mime.eq_ignore_ascii_case("image/svg+xml") {
        return rasterize_svg_image_bytes(
            &bytes, x, y, w_opt, h_opt, par_raw, world_tx, caller_fonts, limits, cancelled,
        );
    }
    let Ok(decoded) = layer_color::photo::read_photo_reserved(
        std::io::BufReader::new(Cursor::new(bytes)),
        photo_decode_limits(limits),
        cancelled,
        &layer_core::MemoryBudget::process(),
    ) else {
        return Ok(None);
    };
    let [iw, ih] = decoded.source.extent;
    if iw == 0 || ih == 0 {
        return Ok(None);
    }
    let target_w = w_opt.unwrap_or(f64::from(iw));
    let target_h = h_opt.unwrap_or(f64::from(ih));
    if !(target_w > 0.0 && target_h > 0.0 && target_w.is_finite() && target_h.is_finite()) {
        return Ok(None);
    }
    let par = par_raw.and_then(|s| svgtypes::AspectRatio::from_str(s).ok());
    let vb = ViewRect {
        x: 0.0,
        y: 0.0,
        width: f64::from(iw),
        height: f64::from(ih),
    };
    let fit = affine_translate(x, y).compose(viewbox_transform(vb, target_w, target_h, par));
    let affine = world_tx.compose(fit).canonical();
    if affine.validate().is_err() {
        return Ok(None);
    }
    Ok(Some(ImageObject {
        image: Image::new(Arc::new(decoded.source)),
        affine,
        interpolation: ImageInterpolation::Linear,
        vector: None,
    }))
}

#[expect(clippy::too_many_arguments, reason = "SVG-in-image rasterization forwards bytes, viewport rect, preserveAspectRatio, world transform, fonts, limits and cancellation")]
fn rasterize_svg_image_bytes(
    svg_bytes: &[u8],
    x: f64,
    y: f64,
    w_opt: Option<f64>,
    h_opt: Option<f64>,
    par_raw: Option<&str>,
    world_tx: Affine64,
    caller_fonts: Option<&dyn FontSource>,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<Option<ImageObject>, SvgImportError> {
    let raw_text = read_svg_text(svg_bytes, caller_fonts, limits, cancelled)?;
    let mut missing_glyphs = false;
    let text = replace_texts_with_paths(&raw_text, caller_fonts, limits, cancelled, &mut missing_glyphs)?;
    let Ok(tree) = usvg_tree(&text, limits, &Arc::default()) else {
        return Ok(None);
    };
    let sz = tree.size();
    let src_w = f64::from(sz.width()).max(1.0);
    let src_h = f64::from(sz.height()).max(1.0);
    let target_w = w_opt.unwrap_or(src_w);
    let target_h = h_opt.unwrap_or(src_h);
    if !(target_w > 0.0 && target_h > 0.0 && target_w.is_finite() && target_h.is_finite()) {
        return Ok(None);
    }
    let px_w = (target_w.ceil() as u32).clamp(1, limits.max_dimension.min(4096));
    let px_h = (target_h.ceil() as u32).clamp(1, limits.max_dimension.min(4096));
    let Some(mut pix) = resvg::tiny_skia::Pixmap::new(px_w, px_h) else {
        return Ok(None);
    };
    let sx = f64::from(px_w) / src_w;
    let sy = f64::from(px_h) / src_h;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(sx as f32, sy as f32),
        &mut pix.as_mut(),
    );
    let source = pixmap_to_source_image(&pix)?;
    let par = par_raw.and_then(|s| svgtypes::AspectRatio::from_str(s).ok());
    let vb = ViewRect {
        x: 0.0,
        y: 0.0,
        width: f64::from(px_w),
        height: f64::from(px_h),
    };
    let fit = affine_translate(x, y).compose(viewbox_transform(vb, target_w, target_h, par));
    let affine = world_tx.compose(fit).canonical();
    if affine.validate().is_err() {
        return Ok(None);
    }
    Ok(Some(ImageObject {
        image: Image::new(source),
        affine,
        interpolation: ImageInterpolation::Linear,
        vector: None,
    }))
}

fn decode_raster_to_png(
    bytes: &[u8],
    decode_limits: layer_color::photo::DecodeLimits,
) -> Option<Vec<u8>> {
    let cancel = AtomicBool::new(false);
    let decoded = layer_color::photo::read_photo_reserved(
        std::io::BufReader::new(Cursor::new(bytes)),
        decode_limits,
        &cancel,
        &layer_core::MemoryBudget::process(),
    )
    .ok()?;
    let (srgb, _) = layer_color::rasterize_source(
        &decoded.source,
        DocumentColor::default(),
        decode_limits.source_bytes,
        || false,
    )
    .ok()?;
    let mut png = Vec::new();
    layer_color::photo::write_png(&mut png, &srgb).ok()?;
    Some(png)
}

fn path_geometry_to_tiny_skia(geom: &PathGeometry, tx: Affine64) -> Option<resvg::tiny_skia::Path> {
    let mut pb = resvg::tiny_skia::PathBuilder::new();
    for sp in geom.subpaths() {
        let Some(first) = sp.anchors().next() else { continue };
        let start = tx.map(first.point());
        pb.move_to(start[0] as f32, start[1] as f32);
        for seg in sp.segments() {
            let to = tx.map(seg.to);
            if seg.is_line() {
                pb.line_to(to[0] as f32, to[1] as f32);
            } else {
                let (p1, p2) = (tx.map(seg.control[0]), tx.map(seg.control[1]));
                pb.cubic_to(p1[0] as f32, p1[1] as f32, p2[0] as f32, p2[1] as f32, to[0] as f32, to[1] as f32);
            }
        }
        if sp.closed { pb.close(); }
    }
    pb.finish()
}

fn scale_alpha_sample(depth: SampleDepth, existing: Option<&[u8]>, mask: u8, dst: &mut [u8]) {
    let mf = f32::from(mask) / 255.0;
    match depth {
        SampleDepth::U8 => dst[0] = match existing {
            Some(s) if mask == 255 => s[0],
            Some(s) => ((u16::from(s[0]) * u16::from(mask) + 127) / 255) as u8,
            None => mask,
        },
        SampleDepth::U16 => {
            let v = match existing {
                Some(s) if mask == 255 => u16::from_le_bytes([s[0], s[1]]),
                Some(s) => ((u32::from(u16::from_le_bytes([s[0], s[1]])) * u32::from(mask) + 127) / 255) as u16,
                None => u16::from(mask) * 257,
            };
            dst[..2].copy_from_slice(&v.to_le_bytes());
        }
        SampleDepth::F16 => {
            let v = match existing {
                Some(s) if mask == 255 => [s[0], s[1]],
                Some(s) => layer_core::color::f16::from_f32(
                    layer_core::color::f16::from_le_bytes([s[0], s[1]]).to_f32() * mf,
                ).to_le_bytes(),
                None => layer_core::color::f16::from_f32(mf).to_le_bytes(),
            };
            dst[..2].copy_from_slice(&v);
        }
        SampleDepth::F32 => {
            let v = match existing {
                Some(s) if mask == 255 => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
                Some(s) => f32::from_le_bytes([s[0], s[1], s[2], s[3]]) * mf,
                None => mf,
            };
            dst[..4].copy_from_slice(&v.to_le_bytes());
        }
    }
}

pub enum ImageClipResult {
    Clipped(ImageObject),
    Empty,
    Unclipped(ImageObject),
}

pub fn clip_image_object(
    img_obj: ImageObject,
    clips: &[(PathGeometry, FillRule)],
    limits: &SvgImportLimits,
) -> Result<ImageClipResult, SvgImportError> {
    if clips.is_empty() { return Ok(ImageClipResult::Clipped(img_obj)); }
    let [iw, ih] = img_obj.image.extent;
    if iw == 0 || ih == 0 { return Ok(ImageClipResult::Empty); }
    let Some(inv) = img_obj.affine.inverse() else { return Ok(ImageClipResult::Unclipped(img_obj)); };

    let mut local_clips = Vec::with_capacity(clips.len());
    let (mut bx0, mut by0, mut bx1, mut by1) = (0.0f64, 0.0f64, f64::from(iw), f64::from(ih));
    for (geom, rule) in clips {
        let Ok(local) = geom.transformed(|p| inv.map(p)) else { return Ok(ImageClipResult::Unclipped(img_obj)); };
        let hull = local.hull();
        if !hull.iter().all(|v| v.is_finite()) { return Ok(ImageClipResult::Unclipped(img_obj)); }
        bx0 = bx0.max(hull[0]);
        by0 = by0.max(hull[1]);
        bx1 = bx1.min(hull[2]);
        by1 = by1.min(hull[3]);
        local_clips.push((local, *rule));
    }
    if bx1 <= bx0 + 1e-6 || by1 <= by0 + 1e-6 { return Ok(ImageClipResult::Empty); }

    let (x0, y0) = ((bx0.floor().max(0.0) as u32).min(iw), (by0.floor().max(0.0) as u32).min(ih));
    let (x1, y1) = ((bx1.ceil().max(0.0) as u32).min(iw), (by1.ceil().max(0.0) as u32).min(ih));
    if x1 <= x0 || y1 <= y0 { return Ok(ImageClipResult::Empty); }
    let (cw, ch) = (x1 - x0, y1 - y0);
    let budget = limits.photo.source_bytes.max(limits.max_data_uri_bytes);
    let Some(mask_bytes) = (cw as usize).checked_mul(ch as usize).filter(|&b| b <= budget) else {
        return Ok(ImageClipResult::Unclipped(img_obj));
    };
    let mut combined = Vec::new();
    if combined.try_reserve_exact(mask_bytes).is_err() { return Ok(ImageClipResult::Unclipped(img_obj)); }
    combined.resize(mask_bytes, 255u8);

    let shift = affine_translate(-f64::from(x0), -f64::from(y0));
    for (local, rule) in &local_clips {
        let Some(path) = path_geometry_to_tiny_skia(local, shift) else { return Ok(ImageClipResult::Empty); };
        let Some(mut mask) = resvg::tiny_skia::Mask::new(cw, ch) else { return Ok(ImageClipResult::Unclipped(img_obj)); };
        let ts_rule = match rule {
            FillRule::EvenOdd => resvg::tiny_skia::FillRule::EvenOdd,
            FillRule::NonZero => resvg::tiny_skia::FillRule::Winding,
        };
        mask.fill_path(&path, ts_rule, true, resvg::tiny_skia::Transform::identity());
        for (dst, &src) in combined.iter_mut().zip(mask.data()) {
            *dst = ((u16::from(*dst) * u16::from(src) + 127) / 255) as u8;
        }
    }

    let Some((mx0, my0, fw, fh)) = alpha_bounds(cw, ch, |x, y| combined[(y as usize) * (cw as usize) + x as usize]) else {
        return Ok(ImageClipResult::Empty);
    };
    let (fx0, fy0) = (x0 + mx0, y0 + my0);
    let next_affine = img_obj.affine.compose(affine_translate(f64::from(fx0), f64::from(fy0))).canonical();
    if next_affine.validate().is_err() { return Ok(ImageClipResult::Unclipped(img_obj)); }

    let converted_cmyk;
    let src_ref: &SourceImage = if img_obj.image.interpretation.channels == SourceChannels::Cmyk {
        let Ok((rgb_src, _)) = layer_color::rasterize_source(
            &img_obj.image,
            DocumentColor { space: RgbSpace::Srgb, depth: img_obj.image.interpretation.depth },
            budget,
            || false,
        ) else {
            return Ok(ImageClipResult::Unclipped(img_obj));
        };
        converted_cmyk = rgb_src;
        &converted_cmyk
    } else {
        &img_obj.image
    };

    let src_interp = &src_ref.interpretation;
    let dst_channels = match src_interp.channels {
        SourceChannels::Gray | SourceChannels::GrayAlpha => SourceChannels::GrayAlpha,
        SourceChannels::Rgb | SourceChannels::Rgba | SourceChannels::Cmyk => SourceChannels::Rgba,
    };
    let dst_interp = SourceInterpretation {
        channels: dst_channels,
        depth: src_interp.depth,
        profile: src_interp.profile.clone(),
        profile_assumed: src_interp.profile_assumed,
    };
    let (src_bpp, dst_bpp) = (src_interp.pixel_bytes(), dst_interp.pixel_bytes());
    let color_bytes = (dst_channels.count() - 1) * src_interp.depth.bytes();
    let has_src_alpha = src_interp.channels.has_alpha();
    let max_out_bytes = (fw as usize).saturating_mul(fh as usize).saturating_mul(dst_bpp).saturating_add(4096).max(64 * 1024);
    let Ok(mut builder) = SourceBuilder::new([fw, fh], dst_interp, max_out_bytes) else {
        return Ok(ImageClipResult::Unclipped(img_obj));
    };
    let (mut rows, mut src_row, mut dst_row) = (src_ref.rows(), vec![0u8; src_ref.row_bytes()], vec![0u8; (fw as usize) * dst_bpp]);

    for dy in 0..fh {
        if rows.read(fy0 + dy, &mut src_row).is_err() { return Ok(ImageClipResult::Unclipped(img_obj)); }
        let mask_row = ((my0 + dy) as usize) * (cw as usize) + (mx0 as usize);
        for dx in 0..fw as usize {
            let (m, s_off, d_off) = (combined[mask_row + dx], (fx0 as usize + dx) * src_bpp, dx * dst_bpp);
            if m == 0 {
                dst_row[d_off..d_off + dst_bpp].fill(0);
            } else {
                dst_row[d_off..d_off + color_bytes].copy_from_slice(&src_row[s_off..s_off + color_bytes]);
                let existing = has_src_alpha.then(|| &src_row[s_off + color_bytes..s_off + src_bpp]);
                scale_alpha_sample(src_interp.depth, existing, m, &mut dst_row[d_off + color_bytes..d_off + dst_bpp]);
            }
        }
        if builder.push_row(&dst_row).is_err() { return Ok(ImageClipResult::Unclipped(img_obj)); }
    }

    let Ok(mut clipped_source) = builder.finish() else { return Ok(ImageClipResult::Unclipped(img_obj)); };
    clipped_source.resolution = img_obj.image.resolution;
    Ok(ImageClipResult::Clipped(ImageObject {
        image: Image::new(Arc::new(clipped_source)),
        affine: next_affine,
        interpolation: img_obj.interpolation,
        vector: None,
    }))
}

fn safe_usvg_options(limits: &SvgImportLimits, lost_pictures: Arc<AtomicBool>) -> resvg::usvg::Options<'static> {
    let max_bytes = limits.max_data_uri_bytes;
    let decode_limits = photo_decode_limits(limits);
    let mut opts = resvg::usvg::Options {
        resources_dir: None,
        ..resvg::usvg::Options::default()
    };
    opts.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let default_data = resvg::usvg::ImageHrefResolver::default_data_resolver();
    opts.image_href_resolver.resolve_data = Box::new(move |mime, data, options| {
        if data.len() > max_bytes {
            return None;
        }
        if mime.eq_ignore_ascii_case("image/svg+xml") {
            return default_data(mime, data, options);
        }
        let png = decode_raster_to_png(&data, decode_limits);
        lost_pictures.fetch_or(png.is_none(), Ordering::Relaxed);
        png.map(|png| resvg::usvg::ImageKind::PNG(Arc::new(png)))
    });
    opts
}

pub(crate) fn usvg_tree(xml: &str, limits: &SvgImportLimits, lost_pictures: &Arc<AtomicBool>) -> Result<resvg::usvg::Tree, resvg::usvg::Error> {
    resvg::usvg::Tree::from_str(&plain_url_references(xml), &safe_usvg_options(limits, lost_pictures.clone()))
}

fn plain_url_references(xml: &str) -> String {
    const QUOTES: [&str; 8] = ["\"", "'", "&quot;", "&apos;", "&#34;", "&#39;", "&#x22;", "&#x27;"];
    let ids: HashSet<&str> = xml
        .match_indices("id")
        .filter_map(|(at, name)| {
            let value = xml[at + name.len()..].trim_start().strip_prefix('=')?.trim_start();
            let quote = value.chars().next().filter(|quote| "\"'".contains(*quote))?;
            value[1..].split_once(quote).map(|(id, _)| id)
        })
        .collect();
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(at) = rest.find("url(") {
        let (before, tail) = rest.split_at(at);
        let Some((inside, after)) = tail[4..].split_once(')') else { break };
        let bare = inside.trim();
        let bare = QUOTES.iter().find_map(|quote| bare.strip_prefix(quote)?.strip_suffix(quote)).unwrap_or(bare).trim();
        let is_filter = before.trim_end_matches([' ', ':', '=', '"', '\'']).ends_with("filter");
        out.push_str(before);
        if is_filter && bare.strip_prefix('#').is_some_and(|id| !ids.contains(id)) {
            out.push_str("none");
        } else {
            out.extend(["url(", bare, ")"]);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

const MAX_RASTER_EXPANDED_ELEMENTS: usize = 2_000_000;

#[derive(Clone, Copy)]
enum ScanState {
    Active(usize),
    Done(usize, bool),
}

pub(crate) fn href_target<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    id_index: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
) -> Option<roxmltree::Node<'a, 'input>> {
    let href = node.attribute("href").or_else(|| node.attribute((XLINK_NS, "href")))?;
    id_index.get(href.trim().strip_prefix('#')?).copied()
}

fn usvg_expands_ref(prop: &str, t: roxmltree::Node<'_, '_>) -> bool {
    let u = |k, v| t.attribute(k) == Some(v);
    match (t.tag_name().name(), prop.to_ascii_lowercase().as_str()) {
        ("marker", "marker" | "marker-start" | "marker-mid" | "marker-end") => true,
        ("mask", "mask") => !(u("maskUnits", "userSpaceOnUse") && u("maskContentUnits", "userSpaceOnUse")),
        ("clipPath", "clip-path") => u("clipPathUnits", "objectBoundingBox"),
        ("pattern", "fill" | "stroke") => {
            !(u("patternUnits", "userSpaceOnUse")
                && !u("patternContentUnits", "objectBoundingBox")
                && t.attribute("viewBox").is_none())
        }
        ("filter", "filter") => !(u("filterUnits", "userSpaceOnUse") && u("primitiveUnits", "userSpaceOnUse")),
        _ => false,
    }
}

struct DocScanner<'a, 'input> {
    id_index: &'a HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    limits: &'a SvgImportLimits,
    cancelled: &'a AtomicBool,
    memo: HashMap<roxmltree::NodeId, ScanState>,
    active_uses: Vec<(usize, roxmltree::NodeId)>,
    cyclic_uses: HashSet<roxmltree::NodeId>,
}

impl<'a, 'input> DocScanner<'a, 'input> {
    fn expanded_refs(&self, node: roxmltree::Node<'a, 'input>) -> Vec<roxmltree::Node<'a, 'input>> {
        let mut out = Vec::new();
        let tag = node.tag_name().name();
        if (tag == "feImage" || (matches!(tag, "pattern" | "filter") && !node.children().any(|c| c.is_element())))
            && let Some(target) = href_target(node, self.id_index)
        {
            out.push(target);
        }
        let mut push_val = |prop: &str, val: &str| {
            if val.contains('#') {
                for id in crate::text::frame::extract_url_refs(val) {
                    if let Some(&target) = self.id_index.get(id.as_str())
                        && usvg_expands_ref(prop, target)
                    {
                        out.push(target);
                    }
                }
            }
        };
        for attr in node.attributes() {
            if attr.name() == "style" && attr.value().contains('#') {
                for decl in attr.value().split(';') {
                    if let Some((k, v)) = decl.split_once(':') {
                        push_val(k.trim(), v.trim());
                    }
                }
            } else {
                push_val(attr.name(), attr.value());
            }
        }
        out
    }

    fn scan_node(
        &mut self,
        node: roxmltree::Node<'a, 'input>,
        depth: usize,
    ) -> Result<(usize, bool), SvgImportError> {
        check_cancelled(self.cancelled)?;
        match self.memo.get(&node.id()).copied() {
            Some(ScanState::Done(cost, has_text)) => return Ok((cost, has_text)),
            Some(ScanState::Active(entry_depth)) => {
                if let Some(&(_, use_id)) = self.active_uses.iter().rev().find(|&&(d, _)| d >= entry_depth) {
                    self.cyclic_uses.insert(use_id);
                }
                return Ok((0, false));
            }
            None => {}
        }
        if depth > self.limits.max_depth.saturating_mul(2) {
            return Err(SvgImportError::DepthLimitExceeded);
        }
        self.memo.insert(node.id(), ScanState::Active(depth));

        let tag = node.tag_name().name();
        let mut cost = 1usize;
        let mut has_text = matches!(tag, "text" | "flowRoot");

        if tag == "use" {
            if let Some(target) = href_target(node, self.id_index) {
                self.active_uses.push((depth, node.id()));
                let sub = self.scan_node(target, depth + 1);
                self.active_uses.pop();
                let (sc, st) = sub?;
                if !self.cyclic_uses.contains(&node.id()) {
                    cost = cost.saturating_add(sc);
                    has_text |= st;
                }
            }
        } else {
            for target in self.expanded_refs(node) {
                let (sc, _) = self.scan_node(target, depth + 1)?;
                cost = cost.saturating_add(sc);
            }
            for child in node.children().filter(|c| c.is_element()) {
                let (sc, st) = self.scan_node(child, depth + 1)?;
                cost = cost.saturating_add(sc);
                has_text |= st;
            }
        }

        let max_elements = MAX_RASTER_EXPANDED_ELEMENTS.max(self.limits.max_elements as usize);
        if cost > max_elements {
            return Err(SvgImportError::ElementLimitExceeded);
        }
        self.memo.insert(node.id(), ScanState::Done(cost, has_text));
        Ok((cost, has_text))
    }
}

struct TextReplaceCtx<'a, 'input> {
    raw_xml: &'a str,
    sheet: &'a Stylesheet<'input>,
    id_index: &'a HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    embedded_fonts: &'a EmbeddedFonts,
    caller_fonts: Option<&'a dyn FontSource>,
    limits: &'a SvgImportLimits,
    cancelled: &'a AtomicBool,
    missing_glyphs: bool,
    scan_memo: &'a HashMap<roxmltree::NodeId, ScanState>,
    cyclic_uses: &'a HashSet<roxmltree::NodeId>,
    use_stack: Vec<roxmltree::NodeId>,
    written_bytes: u64,
}

impl<'a, 'input> TextReplaceCtx<'a, 'input> {
    fn node_has_text(&self, node: roxmltree::Node<'a, 'input>) -> bool {
        matches!(self.scan_memo.get(&node.id()), Some(ScanState::Done(_, true)))
    }

    fn note_written(&mut self, added: usize, replaced: usize) -> Result<(), SvgImportError> {
        self.written_bytes = self
            .written_bytes
            .saturating_add(added.saturating_sub(replaced) as u64);
        if self.written_bytes > self.limits.max_expanded_bytes {
            return Err(SvgImportError::TooLarge("expanded SVG exceeds size limit".into()));
        }
        Ok(())
    }

    fn visit(
        &mut self,
        node: roxmltree::Node<'a, 'input>,
        parent_style: &ComputedStyle,
        units: UnitContext,
        depth: usize,
        out: &mut Vec<(std::ops::Range<usize>, String)>,
    ) -> Result<(), SvgImportError> {
        check_cancelled(self.cancelled)?;
        if depth > self.limits.max_depth {
            return Ok(());
        }
        let chosen_in_switch = (node.tag_name().name() == "switch")
            .then(|| select_switch_child(node, self.limits.language.as_deref()));
        for child in node.children().filter(|c| c.is_element()) {
            if let Some(chosen) = chosen_in_switch
                && Some(child) != chosen
            {
                out.push((child.range(), String::new()));
                continue;
            }
            let tag = child.tag_name().name();
            if matches!(tag, "symbol" | "style" | "script" | "title" | "desc" | "metadata") {
                continue;
            }
            let style = ComputedStyle::resolve(child, Some(parent_style), self.sheet, units, self.limits);
            if style.display_none {
                continue;
            }
            let mut elem_units = units.with_font_size(style.font_size);
            if tag == "svg"
                && let Some(vb) = child.attribute("viewBox").and_then(parse_view_box)
                && vb.width > 0.0
                && vb.height > 0.0
            {
                elem_units = UnitContext { viewport_w: vb.width, viewport_h: vb.height, ..elem_units };
            }
            if matches!(tag, "text" | "flowRoot") {
                let repl = crate::text::text_node_to_svg_paths(
                    child, &style, elem_units, self.sheet, self.id_index, self.embedded_fonts,
                    self.caller_fonts, self.limits, self.cancelled, &mut self.missing_glyphs,
                )?
                .unwrap_or_default();
                let repl = if node.tag_name().name() == "clipPath" {
                    letters_as_clip_shapes(&repl, child.attribute("transform"))
                } else {
                    repl
                };
                self.note_written(repl.len(), child.range().len())?;
                out.push((child.range(), repl));
            } else if tag == "use"
                && let Some(target) = href_target(child, self.id_index)
            {
                if self.cyclic_uses.contains(&child.id()) || self.use_stack.contains(&target.id()) {
                    out.push((child.range(), String::new()));
                } else if self.node_has_text(target)
                    && let Some(expanded) = self.expand_use(child, target, &style, elem_units, depth + 1)?
                {
                    out.push((child.range(), expanded));
                }
            } else {
                self.visit(child, &style, elem_units, depth + 1, out)?;
            }
        }
        Ok(())
    }

    fn expand_use(
        &mut self,
        use_node: roxmltree::Node<'a, 'input>,
        target: roxmltree::Node<'a, 'input>,
        use_style: &ComputedStyle,
        use_units: UnitContext,
        depth: usize,
    ) -> Result<Option<String>, SvgImportError> {
        use std::fmt::Write;
        check_cancelled(self.cancelled)?;
        if self.use_stack.contains(&target.id()) {
            return Ok(Some(String::new()));
        }
        let ttag = target.tag_name().name();
        let tstyle = ComputedStyle::resolve(target, Some(use_style), self.sheet, use_units, self.limits);
        if tstyle.display_none {
            return Ok(Some(String::new()));
        }
        let tunits = use_units.with_font_size(tstyle.font_size);
        self.use_stack.push(target.id());
        let inner_res = if matches!(ttag, "text" | "flowRoot") {
            crate::text::text_node_to_svg_paths(
                target, &tstyle, tunits, self.sheet, self.id_index, self.embedded_fonts,
                self.caller_fonts, self.limits, self.cancelled, &mut self.missing_glyphs,
            )
            .map(|opt| Some(opt.unwrap_or_default()))
        } else if let Some(base) = self.raw_xml.get(target.range()) {
            let mut sub_out = Vec::new();
            self.visit(target, &tstyle, tunits, depth + 1, &mut sub_out)
                .map(|()| Some(apply_replacements(base, target.range().start, &mut sub_out)))
        } else {
            Ok(None)
        };
        self.use_stack.pop();
        let Some(inner) = inner_res? else {
            return Ok(None);
        };
        let ux = use_node.attribute("x").and_then(|v| use_units.resolve_length(v, LengthAxis::X)).unwrap_or(0.0);
        let uy = use_node.attribute("y").and_then(|v| use_units.resolve_length(v, LengthAxis::Y)).unwrap_or(0.0);
        let mut g = String::from("<g");
        let tx = match (use_node.attribute("transform").map(str::trim).filter(|s| !s.is_empty()), ux.abs() > 1e-6 || uy.abs() > 1e-6) {
            (Some(t), true) => Some(format!("{t} translate({ux},{uy})")),
            (Some(t), false) => Some(t.to_owned()),
            (None, true) => Some(format!("translate({ux},{uy})")),
            (None, false) => None,
        };
        if let Some(t) = tx {
            push_escaped_attr(&mut g, "transform", &t);
        }
        if use_style.opacity < 0.9999 {
            let _ = write!(g, " opacity=\"{:.4}\"", use_style.opacity.clamp(0.0, 1.0));
        }
        for prop in ["filter", "mask", "clip-path", "mix-blend-mode"] {
            if let Some(v) = use_style.get(prop).map(str::trim).filter(|s| !s.is_empty()) {
                push_escaped_attr(&mut g, prop, v);
            }
        }
        if !matches!(ttag, "text" | "flowRoot") {
            let css = inherited_css_string(use_style);
            if !css.is_empty() {
                push_escaped_attr(&mut g, "style", &css);
            }
        }
        g.push('>');
        g.push_str(&inner);
        g.push_str("</g>");
        self.note_written(g.len(), use_node.range().len())?;
        Ok(Some(g))
    }
}

fn letters_as_clip_shapes(letters: &str, transform: Option<&str>) -> String {
    let mut path = String::from("<path");
    if let Some(transform) = transform {
        push_escaped_attr(&mut path, "transform", transform);
    }
    path.push(' ');
    let shapes = letters.split_once('>').map_or("", |(_, rest)| rest.trim_end_matches("</g>"));
    shapes.replace("<path ", &path)
}

pub(crate) fn inherited_css_string(style: &ComputedStyle) -> String {
    let mut out = String::new();
    for (k, v) in &style.props {
        if crate::style::is_inherited_property(k) || k.starts_with("--") {
            out.push_str(k);
            out.push(':');
            out.push_str(v);
            out.push(';');
        }
    }
    out
}

pub(crate) fn apply_replacements(
    base: &str,
    origin: usize,
    replacements: &mut [(std::ops::Range<usize>, String)],
) -> String {
    let mut rewritten = base.to_owned();
    replacements.sort_by_key(|a| std::cmp::Reverse(a.0.start));
    for (range, repl) in replacements.iter() {
        let s = range.start.saturating_sub(origin);
        let e = range.end.saturating_sub(origin);
        if e <= rewritten.len() && rewritten.is_char_boundary(s) && rewritten.is_char_boundary(e) {
            rewritten.replace_range(s..e, repl);
        }
    }
    rewritten
}

fn replace_texts_with_paths(
    svg_xml: &str,
    caller_fonts: Option<&dyn FontSource>,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
    missing_glyphs: &mut bool,
) -> Result<String, SvgImportError> {
    let may_have_text = svg_xml.contains("<text")
        || svg_xml.contains("<flowRoot")
        || svg_xml.contains(":text")
        || svg_xml.contains(":flowRoot");
    if !may_have_text && !svg_xml.contains('#') {
        return Ok(svg_xml.to_owned());
    }
    let doc = match parse_roxml_doc(svg_xml, limits, cancelled) {
        Ok(doc) => doc,
        Err(SvgImportError::InvalidXml(_)) => return Ok(svg_xml.to_owned()),
        Err(e) => return Err(e),
    };
    let (id_index, _) = collect_ids_and_flags(&doc, cancelled)?;
    let root = doc.root_element();
    let mut scanner = DocScanner {
        id_index: &id_index,
        limits,
        cancelled,
        memo: HashMap::new(),
        active_uses: Vec::new(),
        cyclic_uses: HashSet::new(),
    };
    let (_, has_text) = scanner.scan_node(root, 0)?;
    if !has_text && scanner.cyclic_uses.is_empty() {
        return Ok(svg_xml.to_owned());
    }
    let mut replacements = Vec::new();
    if has_text {
        let styles = StyleTexts::collect(&doc, limits, cancelled)?;
        let sheet = Stylesheet::parse(&styles, limits, cancelled)?;
        let embedded_fonts = EmbeddedFonts::from_rules(&sheet.font_faces, limits, cancelled);
        let (vw, vh) = match resolve_root_viewport(root, &sheet, limits) {
            Ok((w, h, vb, _)) => match vb {
                Some(v) if v.width > 0.0 && v.height > 0.0 => (v.width, v.height),
                _ => (w.max(1.0), h.max(1.0)),
            },
            Err(_) => (300.0, 150.0),
        };
        let root_units = UnitContext::root(vw, vh);
        let root_style = ComputedStyle::resolve(root, None, &sheet, root_units, limits);
        let mut ctx = TextReplaceCtx {
            raw_xml: svg_xml,
            sheet: &sheet,
            id_index: &id_index,
            embedded_fonts: &embedded_fonts,
            caller_fonts,
            limits,
            cancelled,
            missing_glyphs: false,
            scan_memo: &scanner.memo,
            cyclic_uses: &scanner.cyclic_uses,
            use_stack: Vec::new(),
            written_bytes: svg_xml.len() as u64,
        };
        ctx.visit(root, &root_style, root_units.with_font_size(root_style.font_size), 0, &mut replacements)?;
        *missing_glyphs |= ctx.missing_glyphs;
    }
    if !scanner.cyclic_uses.is_empty() {
        replacements.sort_by_key(|a| a.0.start);
        let visit_len = replacements.len();
        for cid in scanner.cyclic_uses {
            if let Some(r) = doc.get_node(cid).map(|n| n.range()) {
                let idx = replacements[..visit_len].partition_point(|(ex, _)| ex.end <= r.start);
                if !replacements[..visit_len].get(idx).is_some_and(|(ex, _)| ex.start < r.end) {
                    replacements.push((r, String::new()));
                }
            }
        }
    }
    if replacements.is_empty() {
        return Ok(svg_xml.to_owned());
    }
    Ok(apply_replacements(svg_xml, 0, &mut replacements))
}

pub enum PartPicture {
    Drawn(ImageObject),
    Blank,
    Failed,
}

#[derive(Default)]
pub struct PartLosses {
    pub letters: bool,
    pub pictures: bool,
}

pub fn rasterize_part(
    [cw, ch]: [u32; 2],
    part_xml: &str,
    caller_fonts: Option<&dyn FontSource>,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
    losses: &mut PartLosses,
) -> Result<PartPicture, SvgImportError> {
    check_cancelled(cancelled)?;
    let scale = (4096.0 / f64::from(cw.max(ch).max(1))).min(1.0);
    let pw = ((f64::from(cw) * scale).ceil() as u32).max(1);
    let ph = ((f64::from(ch) * scale).ceil() as u32).max(1);
    let est_bytes = u64::from(pw).saturating_mul(u64::from(ph)).saturating_mul(4);
    if est_bytes > limits.max_data_uri_bytes as u64 {
        return Ok(PartPicture::Failed);
    }

    let snippet = replace_texts_with_paths(part_xml, caller_fonts, limits, cancelled, &mut losses.letters)?;
    let lost_pictures = Arc::default();
    let Some(mut tree) = usvg_tree(&snippet, limits, &lost_pictures).ok().filter(|tree| tree.root().has_children()) else {
        return Ok(PartPicture::Failed);
    };
    losses.pictures = lost_pictures.load(Ordering::Relaxed);
    let margin = 2.0 / scale as f32;
    let around_canvas = resvg::usvg::Rect::from_ltrb(-margin, -margin, cw as f32 + margin, ch as f32 + margin);
    if let Some(snippet) = around_canvas.and_then(|area| with_effects_limited_to(&snippet, &tree, area)) {
        tree = usvg_tree(&snippet, limits, &lost_pictures).unwrap_or(tree);
    }
    check_cancelled(cancelled)?;

    let Some(mut pix) = resvg::tiny_skia::Pixmap::new(pw, ph) else {
        return Ok(PartPicture::Failed);
    };
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale as f32, scale as f32),
        &mut pix.as_mut(),
    );
    check_cancelled(cancelled)?;

    let Some((crop_x, crop_y, crop_w, crop_h)) = non_empty_bounds(&pix) else {
        return Ok(PartPicture::Blank);
    };
    let Some(cropped) = crop_pixmap(&pix, crop_x, crop_y, crop_w, crop_h) else {
        return Ok(PartPicture::Failed);
    };
    let source = pixmap_to_source_image(&cropped)?;
    let inv_scale = 1.0 / scale;
    let affine = affine_translate(f64::from(crop_x) * inv_scale, f64::from(crop_y) * inv_scale)
        .compose(affine_scale(inv_scale, inv_scale))
        .canonical();
    Ok(PartPicture::Drawn(ImageObject {
        image: Image::new(source),
        affine,
        interpolation: ImageInterpolation::Linear,
        vector: None,
    }))
}

fn alpha_bounds(w: u32, h: u32, alpha: impl Fn(u32, u32) -> u8) -> Option<(u32, u32, u32, u32)> {
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (w, h, 0u32, 0u32);
    for y in 0..h {
        for x in 0..w {
            if alpha(x, y) != 0 {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    (min_x <= max_x && min_y <= max_y).then(|| (min_x, min_y, max_x - min_x + 1, max_y - min_y + 1))
}

fn non_empty_bounds(pix: &resvg::tiny_skia::Pixmap) -> Option<(u32, u32, u32, u32)> {
    let (w, h, data) = (pix.width(), pix.height(), pix.data());
    alpha_bounds(w, h, |x, y| data[((y as usize) * (w as usize) + x as usize) * 4 + 3])
}

fn crop_pixmap(
    pix: &resvg::tiny_skia::Pixmap,
    x0: u32,
    y0: u32,
    cw: u32,
    ch: u32,
) -> Option<resvg::tiny_skia::Pixmap> {
    let mut out = resvg::tiny_skia::Pixmap::new(cw, ch)?;
    let src_w = pix.width() as usize;
    let src = pix.data();
    let dst = out.data_mut();
    for y in 0..ch as usize {
        let s_off = ((y0 as usize + y) * src_w + x0 as usize) * 4;
        let d_off = y * (cw as usize) * 4;
        dst[d_off..d_off + (cw as usize) * 4]
            .copy_from_slice(&src[s_off..s_off + (cw as usize) * 4]);
    }
    Some(out)
}

fn unpremultiply_rgba_pixel(src: &[u8; 4]) -> [u8; 4] {
    let a = src[3];
    if a == 0 {
        [0, 0, 0, 0]
    } else if a == 255 {
        *src
    } else {
        let unpremul = |c: u8| -> u8 {
            ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8
        };
        [unpremul(src[0]), unpremul(src[1]), unpremul(src[2]), a]
    }
}

fn pixmap_to_source_image(pix: &resvg::tiny_skia::Pixmap) -> Result<Arc<SourceImage>, SvgImportError> {
    let w = pix.width();
    let h = pix.height();
    let data = pix.data();
    let max_bytes = (w as usize)
        .saturating_mul(h as usize)
        .saturating_mul(4)
        .saturating_add(4096)
        .max(64 * 1024);
    let mut builder = SourceBuilder::new(
        [w, h],
        SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: SampleDepth::U8,
            profile: ColorProfile::default(),
            profile_assumed: false,
        },
        max_bytes,
    )
    .map_err(SvgImportError::InvalidSvg)?;
    let mut row = vec![0u8; (w as usize) * 4];
    for src_row in data.chunks_exact((w as usize) * 4) {
        for (src, dst) in src_row
            .as_chunks::<4>()
            .0
            .iter()
            .zip(row.as_chunks_mut::<4>().0.iter_mut())
        {
            *dst = unpremultiply_rgba_pixel(src);
        }
        builder
            .push_row(&row)
            .map_err(SvgImportError::InvalidSvg)?;
    }
    builder
        .finish()
        .map(Arc::new)
        .map_err(SvgImportError::InvalidSvg)
}

pub(crate) fn push_xml_escaped(out: &mut String, val: &str) {
    for ch in val.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
}

pub(crate) fn push_escaped_attr(out: &mut String, attr: &str, val: &str) {
    out.push(' ');
    out.push_str(attr);
    out.push_str("=\"");
    push_xml_escaped(out, val);
    out.push('"');
}

pub fn render_svg_preview(
    reader: impl std::io::Read,
    max_edge: u32,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
    caller_fonts: Option<&dyn FontSource>,
) -> Result<([u32; 2], Vec<u8>), SvgImportError> {
    let bytes = crate::limits::read_bounded(reader, limits, cancelled)?;
    render_svg_preview_bytes(&bytes, max_edge, limits, cancelled, caller_fonts)
}

fn render_svg_pixmap(
    svg_bytes: &[u8],
    max_edge: u32,
    caller_fonts: Option<&dyn FontSource>,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
) -> Result<resvg::tiny_skia::Pixmap, SvgImportError> {
    check_cancelled(cancelled)?;
    let raw_text = read_svg_text(svg_bytes, caller_fonts, limits, cancelled)?;
    let mut missing_glyphs = false;
    let text = replace_texts_with_paths(&raw_text, caller_fonts, limits, cancelled, &mut missing_glyphs)?;
    let tree = usvg_tree(&text, limits, &Arc::default())
        .map_err(|e| SvgImportError::InvalidSvg(e.to_string()))?;
    check_cancelled(cancelled)?;
    let sz = tree.size();
    let src_w = f64::from(sz.width()).max(1.0);
    let src_h = f64::from(sz.height()).max(1.0);
    let cap = max_edge.clamp(1, limits.max_dimension.min(4096));
    let scale = (f64::from(cap) / src_w.max(src_h)).min(1.0);
    let px_w = ((src_w * scale).round() as u32).clamp(1, cap);
    let px_h = ((src_h * scale).round() as u32).clamp(1, cap);
    let mut pix = resvg::tiny_skia::Pixmap::new(px_w, px_h)
        .ok_or(SvgImportError::UnsupportedDimension { width: px_w, height: px_h })?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(
            (f64::from(px_w) / src_w) as f32,
            (f64::from(px_h) / src_h) as f32,
        ),
        &mut pix.as_mut(),
    );
    check_cancelled(cancelled)?;
    Ok(pix)
}

pub fn render_svg_preview_bytes(
    svg_bytes: &[u8],
    max_edge: u32,
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
    caller_fonts: Option<&dyn FontSource>,
) -> Result<([u32; 2], Vec<u8>), SvgImportError> {
    let pix = render_svg_pixmap(svg_bytes, max_edge, caller_fonts, limits, cancelled)?;
    let px_w = pix.width();
    let px_h = pix.height();
    let mut rgba = vec![0u8; (px_w as usize) * (px_h as usize) * 4];
    for (src, dst) in pix
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
    {
        *dst = unpremultiply_rgba_pixel(src);
    }
    Ok(([px_w, px_h], rgba))
}

pub fn render_svg_source_image(
    svg_bytes: &[u8],
    limits: &SvgImportLimits,
    cancelled: &AtomicBool,
    caller_fonts: Option<&dyn FontSource>,
) -> Result<Arc<SourceImage>, SvgImportError> {
    let pix = render_svg_pixmap(svg_bytes, limits.max_dimension.min(4096), caller_fonts, limits, cancelled)?;
    pixmap_to_source_image(&pix)
}

pub fn image_node_rect(node: &crate::dom::ResolvedNode) -> (f64, f64, Option<f64>, Option<f64>) {
    (
        node.length_attr("x", LengthAxis::X).unwrap_or(0.0),
        node.length_attr("y", LengthAxis::Y).unwrap_or(0.0),
        node.length_attr("width", LengthAxis::X),
        node.length_attr("height", LengthAxis::Y),
    )
}
