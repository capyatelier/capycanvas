use crate::{
    color::{PixelConverter, PsdColorPlan},
    error::PsdImportError,
    limits::{check_cancelled, compute_mask_bounds, try_alloc_zeroed},
    report::{ReportKind, SavedComposite},
    smart::SmartFilterMix,
    vector::{
        ParsedVectorMask, apply_mask_density_and_feather, rasterize_vector_mask,
        vector_mask_default_coverage,
    },
};
use layer_core::{
    Affine, CoverageSource, MaskUse, PaintSource, SavedSelection, Selection, SelectionPixels,
    SelectionShape,
    color::{
        ColorProfile, SampleDepth, rgb,
        source::{SourceBuilder, SourceChannels, SourceInterpretation},
    },
    offsets,
    raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TILE_SIZE, TileBlob, TileKey},
};
use psd_format::{
    ColorMode, LayerRecord, PsdFile, Rect,
    layer::{CHANNEL_REAL_USER_MASK, CHANNEL_TRANSPARENCY, CHANNEL_USER_MASK},
    resources::ids as res_ids,
};
use std::sync::{Arc, atomic::AtomicBool};

pub struct DecodedLayerPixels {
    pub paint: PaintSource,
    pub offset: [i64; 2],
    pub had_pixels: bool,
    pub smart_filter_mask_unavailable: bool,
}

pub struct DecodedMask {
    pub coverage: CoverageSource,
    pub mask_use_template: MaskUseTemplate,
}

pub struct DecodedMaskOutcome {
    pub mask: Option<DecodedMask>,
    pub notes: Vec<ReportKind>,
}

pub struct MaskUseTemplate {
    pub enabled: bool,
    pub linked: bool,
    pub inverted: bool,
    pub mask_doc_origin: [i64; 2],
}

pub fn layer_has_stored_pixels(rec: &LayerRecord) -> bool {
    let Ok((w, h)) = rec.rect.size() else {
        return false;
    };
    if w == 0 || h == 0 {
        return false;
    }
    rec.channels
        .iter()
        .any(|c| c.id >= 0 && c.compression.is_some())
}

pub fn empty_paint_source(canvas_size: [u32; 2], plan: &PsdColorPlan) -> PaintSource {
    PaintSource {
        color_mode: plan.layer_color_mode,
        domain: canvas_size,
        raster: RasterRevision::default(),
        base: None,
        operations: Arc::default(),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn decode_layer_paint_source(
    rec: &LayerRecord,
    file: &PsdFile,
    plan: &PsdColorPlan,
    smart_mix: Option<&SmartFilterMix<'_>>,
    budget_bytes: u64,
    max_dim: u32,
    cancelled: &AtomicBool,
) -> Result<DecodedLayerPixels, PsdImportError> {
    check_cancelled(cancelled)?;
    let canvas_size = [file.header.width, file.header.height];
    let color_count = usize::from(plan.source_mode.color_channels().unwrap_or(3));

    let mut smart_filter_mask_unavailable = false;
    if let Some(mix) = smart_mix {
        if let Some(mixed) = try_decode_smart_filtered_layer(
            rec,
            file,
            plan,
            mix,
            budget_bytes,
            max_dim,
            cancelled,
        )? {
            return Ok(mixed);
        }
        smart_filter_mask_unavailable = true;
    }

    let (w, h) = match rec.rect.size() {
        Ok((w, h)) if w > 0 && h > 0 => (w, h),
        _ => {
            return Ok(DecodedLayerPixels {
                paint: empty_paint_source(canvas_size, plan),
                offset: [0, 0],
                had_pixels: false,
                smart_filter_mask_unavailable,
            });
        }
    };
    if w > max_dim as usize || h > max_dim as usize {
        return Err(PsdImportError::UnsupportedDimension {
            width: u32::try_from(w).unwrap_or(u32::MAX),
            height: u32::try_from(h).unwrap_or(u32::MAX),
            max: max_dim,
        });
    }

    let gray_in_rgb = plan.source_mode == ColorMode::Rgb
        && rec.channels.len() == 2
        && rec.channel(0).is_some()
        && rec.channel(CHANNEL_TRANSPARENCY).is_some();
    let stored_color_count = if gray_in_rgb { 1 } else { color_count };
    let mut color_planes: Vec<Vec<u8>> = Vec::with_capacity(stored_color_count);
    for c in 0..stored_color_count {
        check_cancelled(cancelled)?;
        if rec.channel(c as i16).is_none() {
            return Err(PsdImportError::Parse(psd_format::PsdError::Invalid(
                "layer missing required color channel".into(),
            )));
        }
        let decoded = rec
            .decode_channel(c as i16, file.header.depth, file.header.version)
            .map_err(PsdImportError::Parse)?;
        color_planes.push(decoded);
    }
    check_cancelled(cancelled)?;
    let alpha_plane = if rec.channel(CHANNEL_TRANSPARENCY).is_some() {
        Some(
            rec.decode_channel(CHANNEL_TRANSPARENCY, file.header.depth, file.header.version)
                .map_err(PsdImportError::Parse)?,
        )
    } else {
        None
    };

    let offset = [i64::from(rec.rect.left), i64::from(rec.rect.top)];
    if !offsets::admitted(offset) {
        return Ok(DecodedLayerPixels {
            paint: empty_paint_source(canvas_size, plan),
            offset: [0, 0],
            had_pixels: false,
            smart_filter_mask_unavailable,
        });
    }

    let color_slices: Vec<&[u8]> = color_planes.iter().map(Vec::as_slice).cycle().take(color_count).collect();
    let raster = encode_planes_to_raster(
        &color_slices,
        alpha_plane.as_deref(),
        w,
        h,
        plan,
        false,
        budget_bytes,
        cancelled,
    )?;

    Ok(DecodedLayerPixels {
        paint: PaintSource {
            color_mode: plan.layer_color_mode,
            domain: [w as u32, h as u32],
            raster,
            base: None,
            operations: Arc::default(),
        },
        offset,
        had_pixels: true,
        smart_filter_mask_unavailable,
    })
}

#[allow(clippy::too_many_arguments)]
fn try_decode_smart_filtered_layer(
    rec: &LayerRecord,
    file: &PsdFile,
    plan: &PsdColorPlan,
    mix: &SmartFilterMix<'_>,
    budget_bytes: u64,
    max_dim: u32,
    cancelled: &AtomicBool,
) -> Result<Option<DecodedLayerPixels>, PsdImportError> {
    let Some([union_left, union_top, union_right, union_bottom]) = mix.union_bounds(rec.rect)
    else {
        return Ok(None);
    };
    let uw_u64 = union_right.saturating_sub(union_left).max(0) as u64;
    let uh_u64 = union_bottom.saturating_sub(union_top).max(0) as u64;
    if uw_u64 == 0 || uh_u64 == 0 {
        return Ok(None);
    }
    if uw_u64 > u64::from(max_dim) || uh_u64 > u64::from(max_dim) {
        return Err(PsdImportError::UnsupportedDimension {
            width: u32::try_from(uw_u64).unwrap_or(u32::MAX),
            height: u32::try_from(uh_u64).unwrap_or(u32::MAX),
            max: max_dim,
        });
    }
    let uw = uw_u64 as usize;
    let uh = uh_u64 as usize;
    let offset = [union_left, union_top];
    if !offsets::admitted(offset) {
        return Ok(None);
    }

    let Some(crate::smart::UnfilteredSmartPlanes {
        rect: unfilt_rect,
        depth: unfilt_depth,
        colors: unfilt_colors,
        alpha: unfilt_alpha,
    }) = mix.decode_unfiltered_planes(plan.source_mode)
    else {
        return Ok(None);
    };
    if unfilt_depth != file.header.depth {
        return Ok(None);
    }
    let color_count = unfilt_colors.len();
    let Ok((fw, fh)) = rec.rect.size() else {
        return Ok(None);
    };
    if fw == 0 || fh == 0 {
        return Ok(None);
    }
    let mut filt_colors = Vec::with_capacity(color_count);
    for c in 0..color_count {
        let Ok(plane) = rec.decode_channel(c as i16, file.header.depth, file.header.version) else {
            return Ok(None);
        };
        filt_colors.push(plane);
    }
    let filt_alpha = if rec.channel(CHANNEL_TRANSPARENCY).is_some() {
        rec.decode_channel(CHANNEL_TRANSPARENCY, file.header.depth, file.header.version)
            .ok()
    } else {
        None
    };

    let mask_decoded = if let Some((mrect, _)) = &mix.item.mask {
        if let Ok((mw, mh)) = mrect.size()
            && (mw > max_dim as usize || mh > max_dim as usize)
        {
            return Err(PsdImportError::UnsupportedDimension {
                width: u32::try_from(mw).unwrap_or(u32::MAX),
                height: u32::try_from(mh).unwrap_or(u32::MAX),
                max: max_dim,
            });
        }
        let Some(decoded) = mix.item.decoded_mask() else {
            return Ok(None);
        };
        Some(decoded)
    } else {
        None
    };
    let bps = match file.header.depth {
        8 => 1usize,
        16 => 2,
        32 => 4,
        _ => return Ok(None),
    };
    let (uw_unfilt, uh_unfilt) = unfilt_rect.size().unwrap_or((0, 0));

    let descriptor = plan.layer_color_mode.descriptor(plan.document_color);
    let bpp = descriptor
        .bytes_per_pixel()
        .ok_or_else(|| PsdImportError::DocumentValidation("Invalid pixel descriptor".into()))?;
    let tiles_x = uw.div_ceil(TILE_SIZE as usize);
    let tiles_y = uh.div_ceil(TILE_SIZE as usize);
    let band_max_rows = uh.min(TILE_SIZE as usize);
    let plane_band_bytes = uw
        .checked_mul(band_max_rows)
        .and_then(|n| n.checked_mul(bps))
        .ok_or(PsdImportError::MemoryLimitExceeded {
            estimated_bytes: u64::MAX,
            budget_bytes,
        })?;
    let mut band_colors = Vec::with_capacity(color_count);
    for _ in 0..color_count {
        band_colors.push(try_alloc_zeroed::<u8>(plane_band_bytes, budget_bytes)?);
    }
    let mut band_alpha = try_alloc_zeroed::<u8>(plane_band_bytes, budget_bytes)?;
    let out_band_bytes = uw
        .checked_mul(band_max_rows)
        .and_then(|n| n.checked_mul(bpp))
        .ok_or(PsdImportError::MemoryLimitExceeded {
            estimated_bytes: u64::MAX,
            budget_bytes,
        })?;
    let mut out_band = try_alloc_zeroed::<u8>(out_band_bytes, budget_bytes)?;
    let mut tile_buf = vec![0u8; TILE_SIZE as usize * TILE_SIZE as usize * bpp];
    let mut row_out = vec![0u8; uw * bpp];
    let mut scratch_in = Vec::new();
    let mut scratch_lin = Vec::new();
    let mut raster = RasterData::default();

    for ty in 0..tiles_y {
        check_cancelled(cancelled)?;
        let y0 = ty * TILE_SIZE as usize;
        let y1 = (y0 + TILE_SIZE as usize).min(uh);
        let tile_h = y1 - y0;

        for local_y in 0..tile_h {
            if local_y % 32 == 0 {
                check_cancelled(cancelled)?;
            }
            let doc_y = union_top + (y0 + local_y) as i64;
            for x in 0..uw {
                let doc_x = union_left + x as i64;
                let raw_m = if let Some((mrect, ref mbytes)) = mask_decoded {
                    let (mw, mh) = mrect.size().unwrap_or((0, 0));
                    if doc_x >= i64::from(mrect.left)
                        && doc_x < i64::from(mrect.right)
                        && doc_y >= i64::from(mrect.top)
                        && doc_y < i64::from(mrect.bottom)
                        && mw > 0
                        && mh > 0
                    {
                        let mx = (doc_x - i64::from(mrect.left)) as usize;
                        let my = (doc_y - i64::from(mrect.top)) as usize;
                        read_sample_norm(mbytes, my * mw + mx, file.header.depth).clamp(0.0, 1.0)
                    } else {
                        mix.default_color as f32
                    }
                } else {
                    mix.default_color as f32
                };
                let m = ((1.0 - mix.density as f32) + raw_m * (mix.density as f32)).clamp(0.0, 1.0);

                let (fa, in_f, fidx) = if doc_x >= i64::from(rec.rect.left)
                    && doc_x < i64::from(rec.rect.right)
                    && doc_y >= i64::from(rec.rect.top)
                    && doc_y < i64::from(rec.rect.bottom)
                {
                    let idx = (doc_y - i64::from(rec.rect.top)) as usize * fw
                        + (doc_x - i64::from(rec.rect.left)) as usize;
                    let a = filt_alpha
                        .as_deref()
                        .map_or(1.0, |p| read_sample_norm(p, idx, file.header.depth).clamp(0.0, 1.0));
                    (a, true, idx)
                } else {
                    (0.0, false, 0)
                };

                let (ua, in_u, uidx) = if doc_x >= i64::from(unfilt_rect.left)
                    && doc_x < i64::from(unfilt_rect.right)
                    && doc_y >= i64::from(unfilt_rect.top)
                    && doc_y < i64::from(unfilt_rect.bottom)
                    && uw_unfilt > 0
                    && uh_unfilt > 0
                {
                    let idx = (doc_y - i64::from(unfilt_rect.top)) as usize * uw_unfilt
                        + (doc_x - i64::from(unfilt_rect.left)) as usize;
                    let a = unfilt_alpha
                        .as_deref()
                        .map_or(1.0, |p| read_sample_norm(p, idx, file.header.depth).clamp(0.0, 1.0));
                    (a, true, idx)
                } else {
                    (0.0, false, 0)
                };

                let out_a = (fa * m + ua * (1.0 - m)).clamp(0.0, 1.0);
                let out_idx = local_y * uw + x;
                write_sample_norm(&mut band_alpha, out_idx, file.header.depth, out_a);

                for c in 0..color_count {
                    let fc = if in_f {
                        read_sample_norm(&filt_colors[c], fidx, file.header.depth)
                    } else {
                        0.0
                    };
                    let uc = if in_u {
                        read_sample_norm(&unfilt_colors[c], uidx, file.header.depth)
                    } else {
                        0.0
                    };
                    let val = if out_a > 1e-6 {
                        (fc * fa * m + uc * ua * (1.0 - m)) / out_a
                    } else {
                        0.0
                    };
                    write_sample_norm(&mut band_colors[c], out_idx, file.header.depth, val);
                }
            }
        }

        let band_slices: Vec<&[u8]> = band_colors.iter().map(Vec::as_slice).collect();
        for local_y in 0..tile_h {
            convert_row_for_paint(
                &band_slices,
                Some(&band_alpha),
                uw,
                local_y,
                plan,
                false,
                &mut row_out,
                &mut scratch_in,
                &mut scratch_lin,
            )?;
            let dst = local_y * uw * bpp;
            out_band[dst..dst + uw * bpp].copy_from_slice(&row_out);
        }

        for tx in 0..tiles_x {
            let x0 = tx * TILE_SIZE as usize;
            let x1 = (x0 + TILE_SIZE as usize).min(uw);
            let copy_bytes = (x1 - x0) * bpp;
            tile_buf.fill(0);
            let mut any_nonzero = false;
            for local_y in 0..tile_h {
                let src_off = (local_y * uw + x0) * bpp;
                let dst_off = local_y * TILE_SIZE as usize * bpp;
                let slice = &out_band[src_off..src_off + copy_bytes];
                if !any_nonzero && slice.iter().any(|&b| b != 0) {
                    any_nonzero = true;
                }
                tile_buf[dst_off..dst_off + copy_bytes].copy_from_slice(slice);
            }
            if !any_nonzero {
                continue;
            }
            let blob = TileBlob::encode(descriptor, &tile_buf)
                .map_err(PsdImportError::DocumentValidation)?;
            raster.tiles.insert(
                TileKey {
                    plane: RasterPlane::Color,
                    coordinate: [tx as u32, ty as u32],
                },
                RasterTile::backed(blob),
            );
        }
    }

    Ok(Some(DecodedLayerPixels {
        paint: PaintSource {
            color_mode: plan.layer_color_mode,
            domain: [uw as u32, uh as u32],
            raster: RasterRevision::backed(raster),
            base: None,
            operations: Arc::default(),
        },
        offset,
        had_pixels: true,
        smart_filter_mask_unavailable: false,
    }))
}

fn read_sample_norm(plane: &[u8], idx: usize, depth: u16) -> f32 {
    match depth {
        8 => f32::from(plane[idx]) / 255.0,
        16 => {
            let off = idx * 2;
            f32::from(u16::from_be_bytes([plane[off], plane[off + 1]])) / 65535.0
        }
        32 => {
            let off = idx * 4;
            let v = f32::from_be_bytes([
                plane[off],
                plane[off + 1],
                plane[off + 2],
                plane[off + 3],
            ]);
            if v.is_finite() { v } else { 0.0 }
        }
        _ => 0.0,
    }
}

fn write_sample_norm(plane: &mut [u8], idx: usize, depth: u16, val: f32) {
    match depth {
        8 => plane[idx] = (val.clamp(0.0, 1.0) * 255.0).round() as u8,
        16 => {
            let off = idx * 2;
            let q = (val.clamp(0.0, 1.0) * 65535.0).round() as u16;
            plane[off..off + 2].copy_from_slice(&q.to_be_bytes());
        }
        32 => {
            let off = idx * 4;
            let v = if val.is_finite() { val } else { 0.0 };
            plane[off..off + 4].copy_from_slice(&v.to_be_bytes());
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn encode_planes_to_raster(
    color_planes: &[&[u8]],
    alpha_plane: Option<&[u8]>,
    width: usize,
    height: usize,
    plan: &PsdColorPlan,
    unmatte_white: bool,
    budget_bytes: u64,
    cancelled: &AtomicBool,
) -> Result<RasterRevision, PsdImportError> {
    let descriptor = plan.layer_color_mode.descriptor(plan.document_color);
    let bpp = descriptor
        .bytes_per_pixel()
        .ok_or_else(|| PsdImportError::DocumentValidation("Invalid pixel descriptor".into()))?;
    let mut raster = RasterData::default();
    let tiles_x = width.div_ceil(TILE_SIZE as usize);
    let tiles_y = height.div_ceil(TILE_SIZE as usize);
    let mut tile_buf = vec![0u8; TILE_SIZE as usize * TILE_SIZE as usize * bpp];
    let mut row_out = vec![0u8; width * bpp];
    let mut scratch_in = Vec::new();
    let mut scratch_lin = Vec::new();
    let band_max_rows = height.min(TILE_SIZE as usize);
    let band_len = band_max_rows
        .checked_mul(width)
        .and_then(|n| n.checked_mul(bpp))
        .ok_or(PsdImportError::MemoryLimitExceeded {
            estimated_bytes: u64::MAX,
            budget_bytes,
        })?;
    let mut band = try_alloc_zeroed::<u8>(band_len, budget_bytes)?;

    for ty in 0..tiles_y {
        check_cancelled(cancelled)?;
        let y0 = ty * TILE_SIZE as usize;
        let y1 = (y0 + TILE_SIZE as usize).min(height);
        let tile_h = y1 - y0;

        for local_y in 0..tile_h {
            let y = y0 + local_y;
            convert_row_for_paint(
                color_planes,
                alpha_plane,
                width,
                y,
                plan,
                unmatte_white,
                &mut row_out,
                &mut scratch_in,
                &mut scratch_lin,
            )?;
            let dst = local_y * width * bpp;
            band[dst..dst + width * bpp].copy_from_slice(&row_out);
        }

        for tx in 0..tiles_x {
            let x0 = tx * TILE_SIZE as usize;
            let x1 = (x0 + TILE_SIZE as usize).min(width);
            let copy_bytes = (x1 - x0) * bpp;
            tile_buf.fill(0);
            let mut any_nonzero = false;
            for local_y in 0..tile_h {
                let src_off = (local_y * width + x0) * bpp;
                let dst_off = local_y * TILE_SIZE as usize * bpp;
                let slice = &band[src_off..src_off + copy_bytes];
                if !any_nonzero && slice.iter().any(|&b| b != 0) {
                    any_nonzero = true;
                }
                tile_buf[dst_off..dst_off + copy_bytes].copy_from_slice(slice);
            }
            if !any_nonzero {
                continue;
            }
            let blob = TileBlob::encode(descriptor, &tile_buf)
                .map_err(PsdImportError::DocumentValidation)?;
            raster.tiles.insert(
                TileKey {
                    plane: RasterPlane::Color,
                    coordinate: [tx as u32, ty as u32],
                },
                RasterTile::backed(blob),
            );
        }
    }

    Ok(RasterRevision::backed(raster))
}

fn unmatte_white_u8(c: u8, a: u8) -> u8 {
    if a == 0 || a == 255 {
        return c;
    }
    let a32 = u32::from(a);
    ((u32::from(c) + a32).saturating_sub(255) * 255 + a32 / 2)
        .checked_div(a32)
        .map_or(c, |s| s.min(255) as u8)
}

struct MergedPlanes<'a> {
    color: Vec<&'a [u8]>,
    alpha: Option<&'a [u8]>,
    unmatte_white: bool,
}

fn split_merged_planes<'a>(
    file: &PsdFile,
    merged: &'a [u8],
    color_channels: usize,
    plane_bytes: usize,
    cancelled: &AtomicBool,
) -> Result<MergedPlanes<'a>, PsdImportError> {
    let color: Vec<&[u8]> = (0..color_channels)
        .map(|c| &merged[c * plane_bytes..(c + 1) * plane_bytes])
        .collect();
    let has_alpha = usize::from(file.header.channels) > color_channels
        && merged_has_alpha(file, Some(merged), cancelled)?;
    let alpha = has_alpha
        .then(|| merged.get(color_channels * plane_bytes..(color_channels + 1) * plane_bytes))
        .flatten();
    let unmatte_white = match alpha {
        Some(alpha) if file.header.color_mode == ColorMode::Rgb && file.header.depth == 8 => {
            rgb8_merge_is_white_matted(file, &color, alpha, file.header.width as usize, cancelled)?
        }
        Some(_) => matches!(
            file.header.color_mode,
            ColorMode::Rgb | ColorMode::Grayscale | ColorMode::Cmyk | ColorMode::Lab
        ),
        None => false,
    };
    Ok(MergedPlanes {
        color,
        alpha,
        unmatte_white,
    })
}

fn merged_has_alpha(
    file: &PsdFile,
    merged: Option<&[u8]>,
    cancelled: &AtomicBool,
) -> Result<bool, PsdImportError> {
    if file.merged_has_alpha() {
        return Ok(true);
    }
    match merged {
        Some(merged) => unmarked_fourth_plane_is_transparency(file, merged, cancelled),
        None => Ok(false),
    }
}

const CHANNEL_RESOURCES: [u16; 6] = [
    res_ids::ALPHA_NAMES,
    1007,
    res_ids::UNICODE_ALPHA_NAMES,
    1053,
    1067,
    1077,
];

fn unmarked_fourth_plane_is_transparency(
    file: &PsdFile,
    merged: &[u8],
    cancelled: &AtomicBool,
) -> Result<bool, PsdImportError> {
    let header = &file.header;
    let width = header.width as usize;
    let pixels = width.saturating_mul(header.height as usize);
    if header.color_mode != ColorMode::Rgb
        || header.depth != 8
        || header.channels != 4
        || width == 0
        || CHANNEL_RESOURCES.iter().any(|&id| file.resource(id).is_some())
    {
        return Ok(false);
    }
    let Some(alpha) = merged.get(3 * pixels..4 * pixels) else {
        return Ok(false);
    };
    let mut color_under_clear = None;
    for (y, row) in alpha.chunks_exact(width).enumerate() {
        if y % 64 == 0 {
            check_cancelled(cancelled)?;
        }
        for (x, _) in row.iter().enumerate().filter(|&(_, &a)| a == 0) {
            let i = y * width + x;
            let rgb = [merged[i], merged[pixels + i], merged[2 * pixels + i]];
            if *color_under_clear.get_or_insert(rgb) != rgb {
                return Ok(false);
            }
        }
    }
    Ok(color_under_clear.is_some())
}

const MIN_EDGE_PIXELS_FOR_STRAIGHT: usize = 16;

fn rgb8_merge_is_white_matted(
    file: &PsdFile,
    color: &[&[u8]],
    alpha: &[u8],
    width: usize,
    cancelled: &AtomicBool,
) -> Result<bool, PsdImportError> {
    let version_record = file.resource(res_ids::VERSION_INFO).is_some();
    let mut straight_edge_error = 0u64;
    let mut unmatted_edge_error = 0u64;
    let mut edge_pixels = 0usize;
    for (y, row) in alpha.chunks_exact(width.max(1)).enumerate() {
        if y % 64 == 0 {
            check_cancelled(cancelled)?;
        }
        for (x, &a) in row.iter().enumerate() {
            if a == 0 || a == 255 {
                continue;
            }
            let i = y * width + x;
            let rgb = [color[0][i], color[1][i], color[2][i]];
            if rgb.iter().any(|&c| u32::from(c) + u32::from(a) + 2 < 255) {
                return Ok(false);
            }
            if version_record {
                continue;
            }
            let opaque_neighbour = [
                (x > 0).then(|| i - 1),
                (x + 1 < width).then_some(i + 1),
                i.checked_sub(width),
                Some(i + width),
            ]
            .into_iter()
            .flatten()
            .find(|&j| alpha.get(j) == Some(&255));
            if let Some(j) = opaque_neighbour {
                edge_pixels += 1;
                for (c, plane) in rgb.into_iter().zip(color) {
                    straight_edge_error += u64::from(c.abs_diff(plane[j]));
                    unmatted_edge_error += u64::from(unmatte_white_u8(c, a).abs_diff(plane[j]));
                }
            }
        }
    }
    Ok(version_record || edge_pixels < MIN_EDGE_PIXELS_FOR_STRAIGHT || unmatted_edge_error < straight_edge_error)
}

#[allow(clippy::too_many_arguments)]
fn convert_row_for_paint(
    color_planes: &[&[u8]],
    alpha_plane: Option<&[u8]>,
    width: usize,
    y: usize,
    plan: &PsdColorPlan,
    unmatte_white: bool,
    out: &mut [u8],
    scratch_in: &mut Vec<u8>,
    scratch_lin: &mut Vec<[f32; 4]>,
) -> Result<(), PsdImportError> {
    let row_start = y * width;
    let depth = plan.source_depth;
    let unmatte_u8_val = |c: u8, a: u8| -> u8 {
        if unmatte_white { unmatte_white_u8(c, a) } else { c }
    };
    let unmatte_u16_val = |c: u16, a: u16| -> u16 {
        if !unmatte_white || a == 0 || a == 65535 {
            return c;
        }
        let a64 = u64::from(a);
        ((u64::from(c) + a64).saturating_sub(65535) * 65535 + a64 / 2)
            .checked_div(a64)
            .map_or(c, |s| s.min(65535) as u16)
    };
    let unmatte_f32_val = |c: f32, a: f32| -> f32 {
        if !unmatte_white || a <= 0.0 || a >= 1.0 {
            return c;
        }
        (c - (1.0 - a)) / a
    };

    match &plan.converter {
        PixelConverter::DirectRgb => match depth {
            8 => {
                for x in 0..width {
                    let i = row_start + x;
                    let a = alpha_plane.map_or(255, |p| p[i]);
                    let r = unmatte_u8_val(color_planes[0][i], a);
                    let g = unmatte_u8_val(color_planes[1][i], a);
                    let b = unmatte_u8_val(color_planes[2][i], a);
                    let o = x * 4;
                    out[o] = r;
                    out[o + 1] = g;
                    out[o + 2] = b;
                    out[o + 3] = a;
                }
            }
            16 => {
                for x in 0..width {
                    let i = (row_start + x) * 2;
                    let a = alpha_plane.map_or(u16::MAX, |p| u16::from_be_bytes([p[i], p[i + 1]]));
                    let r = unmatte_u16_val(u16::from_be_bytes([color_planes[0][i], color_planes[0][i + 1]]), a);
                    let g = unmatte_u16_val(u16::from_be_bytes([color_planes[1][i], color_planes[1][i + 1]]), a);
                    let b = unmatte_u16_val(u16::from_be_bytes([color_planes[2][i], color_planes[2][i + 1]]), a);
                    let o = x * 8;
                    out[o..o + 2].copy_from_slice(&r.to_le_bytes());
                    out[o + 2..o + 4].copy_from_slice(&g.to_le_bytes());
                    out[o + 4..o + 6].copy_from_slice(&b.to_le_bytes());
                    out[o + 6..o + 8].copy_from_slice(&a.to_le_bytes());
                }
            }
            32 => {
                for x in 0..width {
                    let i = (row_start + x) * 4;
                    let read_f = |p: &[u8]| {
                        let v = f32::from_be_bytes([p[i], p[i + 1], p[i + 2], p[i + 3]]);
                        if v.is_finite() { v } else { 0.0 }
                    };
                    let a = alpha_plane.map_or(1.0, read_f).clamp(0.0, 1.0);
                    let r = unmatte_f32_val(read_f(color_planes[0]), a);
                    let g = unmatte_f32_val(read_f(color_planes[1]), a);
                    let b = unmatte_f32_val(read_f(color_planes[2]), a);
                    let o = x * 16;
                    out[o..o + 4].copy_from_slice(&(if r.is_finite() { r } else { 0.0 }).to_le_bytes());
                    out[o + 4..o + 8].copy_from_slice(&(if g.is_finite() { g } else { 0.0 }).to_le_bytes());
                    out[o + 8..o + 12].copy_from_slice(&(if b.is_finite() { b } else { 0.0 }).to_le_bytes());
                    out[o + 12..o + 16].copy_from_slice(&a.to_le_bytes());
                }
            }
            other => return Err(PsdImportError::UnsupportedDepth(other)),
        },
        PixelConverter::DirectGray => match depth {
            8 => {
                for x in 0..width {
                    let i = row_start + x;
                    let a = alpha_plane.map_or(255, |p| p[i]);
                    let g = unmatte_u8_val(color_planes[0][i], a);
                    out[x * 2] = g;
                    out[x * 2 + 1] = a;
                }
            }
            16 => {
                for x in 0..width {
                    let i = (row_start + x) * 2;
                    let a = alpha_plane.map_or(u16::MAX, |p| u16::from_be_bytes([p[i], p[i + 1]]));
                    let g = unmatte_u16_val(u16::from_be_bytes([color_planes[0][i], color_planes[0][i + 1]]), a);
                    let o = x * 4;
                    out[o..o + 2].copy_from_slice(&g.to_le_bytes());
                    out[o + 2..o + 4].copy_from_slice(&a.to_le_bytes());
                }
            }
            32 => {
                for x in 0..width {
                    let i = (row_start + x) * 4;
                    let read_f = |p: &[u8]| {
                        let v = f32::from_be_bytes([p[i], p[i + 1], p[i + 2], p[i + 3]]);
                        if v.is_finite() { v } else { 0.0 }
                    };
                    let a = alpha_plane.map_or(1.0, read_f).clamp(0.0, 1.0);
                    let g = unmatte_f32_val(read_f(color_planes[0]), a);
                    let g = if g.is_finite() { g } else { 0.0 };
                    let o = x * 8;
                    out[o..o + 4].copy_from_slice(&g.to_le_bytes());
                    out[o + 4..o + 8].copy_from_slice(&a.to_le_bytes());
                }
            }
            other => return Err(PsdImportError::UnsupportedDepth(other)),
        },
        PixelConverter::IccRgbToWorking { decoder, target } => {
            let bps = if depth == 16 { 2 } else { 1 };
            scratch_in.resize(width * 4 * bps, 0);
            scratch_lin.resize(width, [0.0; 4]);
            if depth == 8 {
                for x in 0..width {
                    let i = row_start + x;
                    let a = alpha_plane.map_or(255, |p| p[i]);
                    let o = x * 4;
                    scratch_in[o] = unmatte_u8_val(color_planes[0][i], a);
                    scratch_in[o + 1] = unmatte_u8_val(color_planes[1][i], a);
                    scratch_in[o + 2] = unmatte_u8_val(color_planes[2][i], a);
                    scratch_in[o + 3] = a;
                }
            } else {
                for x in 0..width {
                    let i = (row_start + x) * 2;
                    let a = alpha_plane.map_or(u16::MAX, |p| u16::from_be_bytes([p[i], p[i + 1]]));
                    let r = unmatte_u16_val(u16::from_be_bytes([color_planes[0][i], color_planes[0][i + 1]]), a);
                    let g = unmatte_u16_val(u16::from_be_bytes([color_planes[1][i], color_planes[1][i + 1]]), a);
                    let b = unmatte_u16_val(u16::from_be_bytes([color_planes[2][i], color_planes[2][i + 1]]), a);
                    let o = x * 8;
                    scratch_in[o..o + 2].copy_from_slice(&r.to_le_bytes());
                    scratch_in[o + 2..o + 4].copy_from_slice(&g.to_le_bytes());
                    scratch_in[o + 4..o + 6].copy_from_slice(&b.to_le_bytes());
                    scratch_in[o + 6..o + 8].copy_from_slice(&a.to_le_bytes());
                }
            }
            decoder
                .decode_pixels(scratch_in, scratch_lin)
                .map_err(PsdImportError::UnsupportedColorProfile)?;
            encode_linear_rgba_row(scratch_lin, *target, plan.document_color.depth, out);
        }
        PixelConverter::IccGrayToWorking { decoder, target } => {
            let bps = if depth == 16 { 2 } else { 1 };
            scratch_in.resize(width * 2 * bps, 0);
            scratch_lin.resize(width, [0.0; 4]);
            if depth == 8 {
                for x in 0..width {
                    let i = row_start + x;
                    let a = alpha_plane.map_or(255, |p| p[i]);
                    scratch_in[x * 2] = unmatte_u8_val(color_planes[0][i], a);
                    scratch_in[x * 2 + 1] = a;
                }
            } else {
                for x in 0..width {
                    let i = (row_start + x) * 2;
                    let a = alpha_plane.map_or(u16::MAX, |p| u16::from_be_bytes([p[i], p[i + 1]]));
                    let g = unmatte_u16_val(u16::from_be_bytes([color_planes[0][i], color_planes[0][i + 1]]), a);
                    let o = x * 4;
                    scratch_in[o..o + 2].copy_from_slice(&g.to_le_bytes());
                    scratch_in[o + 2..o + 4].copy_from_slice(&a.to_le_bytes());
                }
            }
            decoder
                .decode_pixels(scratch_in, scratch_lin)
                .map_err(PsdImportError::UnsupportedColorProfile)?;
            let weights = target.to_xyz()[1];
            match plan.document_color.depth {
                SampleDepth::U8 => {
                    for (x, px) in scratch_lin.iter().enumerate() {
                        let lin = f64::from(px[0]) * weights[0]
                            + f64::from(px[1]) * weights[1]
                            + f64::from(px[2]) * weights[2];
                        let enc = (target.encode(lin.max(0.0)).clamp(0.0, 1.0) * 255.0).round() as u8;
                        let a = (px[3].clamp(0.0, 1.0) * 255.0).round() as u8;
                        out[x * 2] = enc;
                        out[x * 2 + 1] = a;
                    }
                }
                SampleDepth::U16 => {
                    for (x, px) in scratch_lin.iter().enumerate() {
                        let lin = f64::from(px[0]) * weights[0]
                            + f64::from(px[1]) * weights[1]
                            + f64::from(px[2]) * weights[2];
                        let enc =
                            (target.encode(lin.max(0.0)).clamp(0.0, 1.0) * 65535.0).round() as u16;
                        let a = (px[3].clamp(0.0, 1.0) * 65535.0).round() as u16;
                        let o = x * 4;
                        out[o..o + 2].copy_from_slice(&enc.to_le_bytes());
                        out[o + 2..o + 4].copy_from_slice(&a.to_le_bytes());
                    }
                }
                _ => return Err(PsdImportError::UnsupportedDepth(depth)),
            }
        }
        PixelConverter::IccCmykToWorking { decoder, target } => {
            let bps = if depth == 16 { 2 } else { 1 };
            scratch_in.resize(width * 4 * bps, 0);
            scratch_lin.resize(width, [0.0; 4]);
            if depth == 8 {
                for x in 0..width {
                    let i = row_start + x;
                    let a = alpha_plane.map_or(255, |p| p[i]);
                    let o = x * 4;
                    for c in 0..4 {
                        let raw = unmatte_u8_val(color_planes[c][i], a);
                        scratch_in[o + c] = 255u8.saturating_sub(raw);
                    }
                }
            } else {
                for x in 0..width {
                    let i = (row_start + x) * 2;
                    let a = alpha_plane.map_or(u16::MAX, |p| u16::from_be_bytes([p[i], p[i + 1]]));
                    let o = x * 8;
                    for c in 0..4 {
                        let raw = unmatte_u16_val(
                            u16::from_be_bytes([color_planes[c][i], color_planes[c][i + 1]]),
                            a,
                        );
                        let ink = u16::MAX.saturating_sub(raw);
                        scratch_in[o + c * 2..o + c * 2 + 2].copy_from_slice(&ink.to_le_bytes());
                    }
                }
            }
            decoder
                .decode_pixels(scratch_in, scratch_lin)
                .map_err(PsdImportError::UnsupportedColorProfile)?;
            for x in 0..width {
                let a_norm = if depth == 8 {
                    alpha_plane.map_or(1.0, |p| f32::from(p[row_start + x]) / 255.0)
                } else {
                    let i = (row_start + x) * 2;
                    alpha_plane.map_or(1.0, |p| {
                        f32::from(u16::from_be_bytes([p[i], p[i + 1]])) / 65535.0
                    })
                };
                scratch_lin[x][3] = a_norm;
            }
            encode_linear_rgba_row(scratch_lin, *target, plan.document_color.depth, out);
        }
        PixelConverter::LabToProPhoto { .. } => match depth {
            8 => {
                for x in 0..width {
                    let i = row_start + x;
                    let a = alpha_plane.map_or(255, |p| p[i]);
                    let rgb = plan.convert_lab_u8_matted_to_prophoto_u8(
                        color_planes[0][i],
                        color_planes[1][i],
                        color_planes[2][i],
                        a,
                        unmatte_white,
                    );
                    let o = x * 4;
                    out[o] = rgb[0];
                    out[o + 1] = rgb[1];
                    out[o + 2] = rgb[2];
                    out[o + 3] = a;
                }
            }
            16 => {
                for x in 0..width {
                    let i = (row_start + x) * 2;
                    let a = alpha_plane.map_or(u16::MAX, |p| u16::from_be_bytes([p[i], p[i + 1]]));
                    let l = u16::from_be_bytes([color_planes[0][i], color_planes[0][i + 1]]);
                    let ca = u16::from_be_bytes([color_planes[1][i], color_planes[1][i + 1]]);
                    let cb = u16::from_be_bytes([color_planes[2][i], color_planes[2][i + 1]]);
                    let rgb =
                        plan.convert_lab_u16_matted_to_prophoto_u16(l, ca, cb, a, unmatte_white);
                    let o = x * 8;
                    out[o..o + 2].copy_from_slice(&rgb[0].to_le_bytes());
                    out[o + 2..o + 4].copy_from_slice(&rgb[1].to_le_bytes());
                    out[o + 4..o + 6].copy_from_slice(&rgb[2].to_le_bytes());
                    out[o + 6..o + 8].copy_from_slice(&a.to_le_bytes());
                }
            }
            other => return Err(PsdImportError::UnsupportedDepth(other)),
        },
        PixelConverter::FloatMatrix { matrix } => {
            for x in 0..width {
                let i = (row_start + x) * 4;
                let read_f = |p: &[u8]| {
                    let v = f32::from_be_bytes([p[i], p[i + 1], p[i + 2], p[i + 3]]);
                    if v.is_finite() { v } else { 0.0 }
                };
                let a = alpha_plane.map_or(1.0, read_f).clamp(0.0, 1.0);
                let src = [
                    f64::from(unmatte_f32_val(read_f(color_planes[0]), a)),
                    f64::from(unmatte_f32_val(read_f(color_planes[1]), a)),
                    f64::from(unmatte_f32_val(read_f(color_planes[2]), a)),
                ];
                let dst = rgb::apply(*matrix, src);
                let o = x * 16;
                for c in 0..3 {
                    let v = dst[c] as f32;
                    let v = if v.is_finite() { v } else { 0.0 };
                    out[o + c * 4..o + c * 4 + 4].copy_from_slice(&v.to_le_bytes());
                }
                out[o + 12..o + 16].copy_from_slice(&a.to_le_bytes());
            }
        }
    }
    Ok(())
}

fn encode_linear_rgba_row(
    linear: &[[f32; 4]],
    space: layer_core::color::RgbSpace,
    depth: SampleDepth,
    out: &mut [u8],
) {
    match depth {
        SampleDepth::U8 => {
            for (x, px) in linear.iter().enumerate() {
                let o = x * 4;
                for c in 0..3 {
                    let enc = space.encode(f64::from(px[c]).max(0.0)).clamp(0.0, 1.0);
                    out[o + c] = (enc * 255.0).round() as u8;
                }
                out[o + 3] = (px[3].clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
        SampleDepth::U16 => {
            for (x, px) in linear.iter().enumerate() {
                let o = x * 8;
                for c in 0..3 {
                    let enc = space.encode(f64::from(px[c]).max(0.0)).clamp(0.0, 1.0);
                    let q = (enc * 65535.0).round() as u16;
                    out[o + c * 2..o + c * 2 + 2].copy_from_slice(&q.to_le_bytes());
                }
                let a = (px[3].clamp(0.0, 1.0) * 65535.0).round() as u16;
                out[o + 6..o + 8].copy_from_slice(&a.to_le_bytes());
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
pub fn decode_layer_mask(
    rec: &LayerRecord,
    file: &PsdFile,
    plan: &PsdColorPlan,
    vector_mask: Option<&ParsedVectorMask>,
    is_native_vector_layer: bool,
    budget_bytes: u64,
    max_dim: u32,
    cancelled: &AtomicBool,
) -> Result<DecodedMaskOutcome, PsdImportError> {
    check_cancelled(cancelled)?;
    let canvas_w = file.header.width;
    let canvas_h = file.header.height;
    let psd_mask = rec.layer_mask();

    let use_real_channel = rec.channel(CHANNEL_REAL_USER_MASK).is_some()
        && psd_mask.and_then(|m| m.real).is_some();

    let raster_rendered_from_vector = psd_mask.is_some_and(|m| m.flags & 8 != 0) && !use_real_channel;

    let has_raster_mask = if use_real_channel {
        true
    } else if raster_rendered_from_vector && (is_native_vector_layer || vector_mask.is_some()) {
        false
    } else {
        psd_mask.is_some() && rec.channel(CHANNEL_USER_MASK).is_some()
    };

    let vector_mask = if is_native_vector_layer { None } else { vector_mask };
    let kept_vector_mask = vector_mask.filter(|vm| !vm.disabled || !has_raster_mask);

    if !has_raster_mask && kept_vector_mask.is_none() {
        return Ok(DecodedMaskOutcome {
            mask: None,
            notes: Vec::new(),
        });
    }

    let (raster_rect, raster_default, raster_flags, raster_channel_id) = if use_real_channel {
        let m = psd_mask.expect("checked real mask");
        let real = m.real.expect("checked real mask");
        (
            real.rect,
            f32::from(real.background) / 255.0,
            real.flags,
            CHANNEL_REAL_USER_MASK,
        )
    } else if let Some(m) = psd_mask {
        (
            m.rect,
            f32::from(m.default_color) / 255.0,
            m.flags,
            CHANNEL_USER_MASK,
        )
    } else {
        (Rect::from_xywh(0, 0, canvas_w, canvas_h), 1.0, 0, CHANNEL_USER_MASK)
    };

    let user_enabled = raster_flags & 2 == 0;
    let user_linked = raster_flags & 1 == 0;
    let user_inverted = raster_flags & 4 != 0;

    let apply_user_mask = has_raster_mask && (user_enabled || kept_vector_mask.is_none());

    let mut notes = Vec::new();
    let params = psd_mask.and_then(|m| m.parameters);
    let user_density = params
        .and_then(|p| p.user_density)
        .map_or(1.0f32, |d| f32::from(d) / 255.0);
    let user_feather = params
        .and_then(|p| p.user_feather)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(0.0);
    let vec_density = params
        .and_then(|p| p.vector_density)
        .map_or(1.0f32, |d| f32::from(d) / 255.0);
    let vec_feather = params
        .and_then(|p| p.vector_feather)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(0.0);

    let has_user_param =
        apply_user_mask && ((user_density - 1.0).abs() > 1e-3 || user_feather > 0.05);
    let has_vec_param =
        kept_vector_mask.is_some() && ((vec_density - 1.0).abs() > 1e-3 || vec_feather > 0.05);
    if has_user_param || has_vec_param {
        notes.push(ReportKind::MaskFeatherOrDensityApplied);
    }
    if kept_vector_mask.is_some() {
        notes.push(ReportKind::VectorMaskAsPixels);
    } else if vector_mask.is_some() {
        notes.push(ReportKind::UnrecognizedLayerDataKeptPixels { key: "vmsk".into() });
    }

    let mut decoded_raster_plane: Option<(usize, usize, Vec<u8>)> = None;
    let mut user_mask_damaged = false;
    if apply_user_mask
        && let Ok((rw, rh)) = raster_rect.size()
        && rw > 0
        && rh > 0
    {
        match rec.decode_channel(raster_channel_id, file.header.depth, file.header.version) {
            Ok(plane) => decoded_raster_plane = Some((rw, rh, plane)),
            Err(_) => {
                user_mask_damaged = true;
                notes.push(ReportKind::DamagedMaskSkipped);
            }
        }
    }

    let use_user_mask = apply_user_mask && !user_mask_damaged;
    if !use_user_mask && kept_vector_mask.is_none() {
        return Ok(DecodedMaskOutcome { mask: None, notes });
    }

    let bounds = compute_mask_bounds(
        (use_user_mask && decoded_raster_plane.is_some()).then_some(raster_rect),
        if use_user_mask { user_feather } else { 0.0 },
        kept_vector_mask,
        if kept_vector_mask.is_some() {
            vec_feather
        } else {
            0.0
        },
        [canvas_w, canvas_h],
    );

    let w_u64 = bounds[2].saturating_sub(bounds[0]).max(0) as u64;
    let h_u64 = bounds[3].saturating_sub(bounds[1]).max(0) as u64;
    if w_u64 == 0 || h_u64 == 0 {
        return Ok(DecodedMaskOutcome { mask: None, notes });
    }
    if w_u64 > u64::from(max_dim) || h_u64 > u64::from(max_dim) {
        return Err(PsdImportError::UnsupportedDimension {
            width: u32::try_from(w_u64).unwrap_or(u32::MAX),
            height: u32::try_from(h_u64).unwrap_or(u32::MAX),
            max: max_dim,
        });
    }
    let w = w_u64 as usize;
    let h = h_u64 as usize;
    let pixel_count = w.checked_mul(h).ok_or(PsdImportError::MemoryLimitExceeded {
        estimated_bytes: u64::MAX,
        budget_bytes,
    })?;

    let bake_user_invert =
        use_user_mask && user_inverted && (kept_vector_mask.is_some() || (user_density - 1.0).abs() > 1e-4);

    let mut combined_opt: Option<(Vec<f32>, f32)> = if use_user_mask {
        let mut buf = try_alloc_zeroed::<f32>(pixel_count, budget_bytes)?;
        let default_pre = if bake_user_invert {
            1.0 - raster_default
        } else {
            raster_default
        };
        buf.fill(default_pre);
        if let Some((rw, rh, plane)) = decoded_raster_plane {
            for ry in 0..rh {
                if ry % 64 == 0 {
                    check_cancelled(cancelled)?;
                }
                let dy = i64::from(raster_rect.top) + ry as i64 - bounds[1];
                if dy < 0 || dy >= h as i64 {
                    continue;
                }
                for rx in 0..rw {
                    let dx = i64::from(raster_rect.left) + rx as i64 - bounds[0];
                    if dx < 0 || dx >= w as i64 {
                        continue;
                    }
                    let mut val = read_sample_norm(&plane, ry * rw + rx, file.header.depth)
                        .clamp(0.0, 1.0);
                    if bake_user_invert {
                        val = 1.0 - val;
                    }
                    buf[dy as usize * w + dx as usize] = val;
                }
            }
        }
        apply_mask_density_and_feather(
            &mut buf,
            w,
            h,
            default_pre,
            user_density,
            user_feather,
            budget_bytes,
            cancelled,
        )?;
        let eff_def = ((1.0 - user_density) + default_pre * user_density).clamp(0.0, 1.0);
        Some((buf, eff_def))
    } else {
        None
    };

    if let Some(vmask) = kept_vector_mask {
        let mut vec_buf =
            rasterize_vector_mask(vmask, [canvas_w, canvas_h], bounds, budget_bytes, cancelled)?;
        let vec_default_raw = vector_mask_default_coverage(vmask);
        apply_mask_density_and_feather(
            &mut vec_buf,
            w,
            h,
            vec_default_raw,
            vec_density,
            vec_feather,
            budget_bytes,
            cancelled,
        )?;
        let vec_default = ((1.0 - vec_density) + vec_default_raw * vec_density).clamp(0.0, 1.0);
        if let Some((combined, effective_default)) = combined_opt.as_mut() {
            for (dst, src) in combined.iter_mut().zip(&vec_buf) {
                *dst = (*dst * *src).clamp(0.0, 1.0);
            }
            *effective_default = (*effective_default * vec_default).clamp(0.0, 1.0);
        } else {
            combined_opt = Some((vec_buf, vec_default));
        }
    }

    let Some((combined, effective_default)) = combined_opt else {
        return Ok(DecodedMaskOutcome { mask: None, notes });
    };

    let (enabled, linked, inverted) = if let Some(vm) = kept_vector_mask {
        let link = if use_user_mask { user_linked } else { !vm.not_linked };
        (!vm.disabled, link, false)
    } else {
        (user_enabled, user_linked, user_inverted && !bake_user_invert)
    };

    let coverage_desc = plan.document_color.coverage_descriptor();
    let is_u16 = coverage_desc.bits_per_channel == 16;
    let bpp = if is_u16 { 2usize } else { 1usize };
    let default_u8 = (effective_default.clamp(0.0, 1.0) * 255.0).round() as u8;
    let default_u16 = (effective_default.clamp(0.0, 1.0) * 65535.0).round() as u16;
    let mut raster = RasterData::default();
    let tiles_x = w.div_ceil(TILE_SIZE as usize);
    let tiles_y = h.div_ceil(TILE_SIZE as usize);
    let mut tile_buf = vec![0u8; TILE_SIZE as usize * TILE_SIZE as usize * bpp];

    for ty in 0..tiles_y {
        check_cancelled(cancelled)?;
        let y0 = ty * TILE_SIZE as usize;
        let y1 = (y0 + TILE_SIZE as usize).min(h);
        for tx in 0..tiles_x {
            let x0 = tx * TILE_SIZE as usize;
            let x1 = (x0 + TILE_SIZE as usize).min(w);
            if is_u16 {
                for chunk in tile_buf.as_chunks_mut::<2>().0 {
                    chunk.copy_from_slice(&default_u16.to_le_bytes());
                }
            } else {
                tile_buf.fill(default_u8);
            }
            let mut differs = false;
            for py in y0..y1 {
                let local_y = py - y0;
                for px in x0..x1 {
                    let local_x = px - x0;
                    let v = combined[py * w + px].clamp(0.0, 1.0);
                    let dst_idx = local_y * TILE_SIZE as usize + local_x;
                    if is_u16 {
                        let q = (v * 65535.0).round() as u16;
                        if q != default_u16 {
                            differs = true;
                        }
                        tile_buf[dst_idx * 2..dst_idx * 2 + 2].copy_from_slice(&q.to_le_bytes());
                    } else {
                        let q = (v * 255.0).round() as u8;
                        if q != default_u8 {
                            differs = true;
                        }
                        tile_buf[dst_idx] = q;
                    }
                }
            }
            if !differs {
                continue;
            }
            let blob = TileBlob::encode(coverage_desc, &tile_buf)
                .map_err(PsdImportError::DocumentValidation)?;
            raster.tiles.insert(
                TileKey {
                    plane: RasterPlane::Mask,
                    coordinate: [tx as u32, ty as u32],
                },
                RasterTile::backed(blob),
            );
        }
    }

    let mask_doc_origin = [bounds[0], bounds[1]];
    if !offsets::admitted(mask_doc_origin) {
        return Ok(DecodedMaskOutcome { mask: None, notes });
    }

    Ok(DecodedMaskOutcome {
        mask: Some(DecodedMask {
            coverage: CoverageSource {
                domain: [w as u32, h as u32],
                raster: RasterRevision::backed(raster),
                default_coverage: effective_default.clamp(0.0, 1.0),
                operations: Arc::default(),
            },
            mask_use_template: MaskUseTemplate {
                enabled,
                linked,
                inverted,
                mask_doc_origin,
            },
        }),
        notes,
    })
}

impl MaskUseTemplate {
    pub fn into_mask_use(
        self,
        source: layer_core::CoverageHandle,
        layer_doc_origin: [i64; 2],
    ) -> MaskUse {
        let offset = if self.linked {
            [
                self.mask_doc_origin[0] - layer_doc_origin[0],
                self.mask_doc_origin[1] - layer_doc_origin[1],
            ]
        } else {
            self.mask_doc_origin
        };
        MaskUse {
            source,
            enabled: self.enabled,
            linked: self.linked,
            inverted: self.inverted,
            offset,
        }
    }
}

pub fn decode_saved_composite(
    file: &PsdFile,
    plan: &PsdColorPlan,
    decoded_merged: Option<&[u8]>,
    max_bytes: usize,
    cancelled: &AtomicBool,
) -> Result<Option<SavedComposite>, PsdImportError> {
    check_cancelled(cancelled)?;
    if file.has_real_merged_data() == Some(false) {
        return Ok(None);
    }
    let width = file.header.width as usize;
    let height = file.header.height as usize;
    if width == 0 || height == 0 {
        return Ok(None);
    }

    if plan.flattened_mode_label.is_some() {
        let rgba8 = decode_flattened_rgba8(file)?;
        let interpretation = SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: SampleDepth::U8,
            profile: ColorProfile::Builtin(plan.document_color.space),
            profile_assumed: false,
        };
        let mut builder = SourceBuilder::new([file.header.width, file.header.height], interpretation, max_bytes)
            .map_err(PsdImportError::DocumentValidation)?;
        for y in 0..height {
            if y % 64 == 0 {
                check_cancelled(cancelled)?;
            }
            let row = &rgba8[y * width * 4..(y + 1) * width * 4];
            builder
                .push_row(row)
                .map_err(PsdImportError::DocumentValidation)?;
        }
        let image = builder
            .finish()
            .map_err(PsdImportError::DocumentValidation)?;
        return Ok(Some(SavedComposite {
            image: Arc::new(image),
            color: plan.document_color,
            blend: plan.blend_space,
        }));
    }

    let Some(merged) = decoded_merged else {
        return Ok(None);
    };
    let Some(color_channels) = file.header.color_mode.color_channels() else {
        return Ok(None);
    };
    let cc = usize::from(color_channels);
    let bps = match file.header.depth {
        8 => 1usize,
        16 => 2,
        32 => 4,
        _ => return Ok(None),
    };
    let plane_bytes = width.saturating_mul(height).saturating_mul(bps);
    if merged.len() < plane_bytes.saturating_mul(cc) {
        return Ok(None);
    }
    let planes = split_merged_planes(file, merged, cc, plane_bytes, cancelled)?;

    let interpretation = SourceInterpretation {
        channels: SourceChannels::Rgba,
        depth: plan.document_color.depth,
        profile: ColorProfile::Builtin(plan.document_color.space),
        profile_assumed: false,
    };
    let mut builder = SourceBuilder::new([file.header.width, file.header.height], interpretation, max_bytes)
        .map_err(PsdImportError::DocumentValidation)?;

    let paint_bpp = plan
        .layer_color_mode
        .descriptor(plan.document_color)
        .bytes_per_pixel()
        .unwrap_or(4);
    let rgba_bpp = plan.document_color.depth.bytes() * 4;
    let mut row_paint = vec![0u8; width * paint_bpp];
    let mut row_rgba = vec![0u8; width * rgba_bpp];
    let mut scratch_in = Vec::new();
    let mut scratch_lin = Vec::new();

    for y in 0..height {
        if y % 64 == 0 {
            check_cancelled(cancelled)?;
        }
        convert_row_for_paint(
            &planes.color,
            planes.alpha,
            width,
            y,
            plan,
            planes.unmatte_white,
            &mut row_paint,
            &mut scratch_in,
            &mut scratch_lin,
        )?;
        if paint_bpp == rgba_bpp {
            builder
                .push_row(&row_paint)
                .map_err(PsdImportError::DocumentValidation)?;
        } else {
            expand_gray_alpha_to_rgba(&row_paint, plan.document_color.depth, width, &mut row_rgba);
            builder
                .push_row(&row_rgba)
                .map_err(PsdImportError::DocumentValidation)?;
        }
    }

    let image = builder
        .finish()
        .map_err(PsdImportError::DocumentValidation)?;
    Ok(Some(SavedComposite {
        image: Arc::new(image),
        color: plan.document_color,
        blend: plan.blend_space,
    }))
}

fn expand_gray_alpha_to_rgba(src: &[u8], depth: SampleDepth, width: usize, dst: &mut [u8]) {
    let step = depth.bytes();
    for x in 0..width {
        let g = &src[x * 2 * step..(x * 2 + 1) * step];
        let a = &src[(x * 2 + 1) * step..(x * 2 + 2) * step];
        let o = x * 4 * step;
        dst[o..o + step].copy_from_slice(g);
        dst[o + step..o + 2 * step].copy_from_slice(g);
        dst[o + 2 * step..o + 3 * step].copy_from_slice(g);
        dst[o + 3 * step..o + 4 * step].copy_from_slice(a);
    }
}

pub fn decode_flattened_paint_source(
    file: &PsdFile,
    plan: &PsdColorPlan,
    decoded_merged: Option<&[u8]>,
    budget_bytes: u64,
    cancelled: &AtomicBool,
) -> Result<PaintSource, PsdImportError> {
    check_cancelled(cancelled)?;
    let width = file.header.width as usize;
    let height = file.header.height as usize;
    if plan.flattened_mode_label.is_some() {
        let rgba8 = decode_flattened_rgba8(file)?;
        return pack_rgba8_to_paint_source(&rgba8, width, height, plan, cancelled);
    }

    let Some(merged) = decoded_merged else {
        return Err(PsdImportError::NoMergedImage);
    };
    let cc = usize::from(file.header.color_mode.color_channels().unwrap_or(3));
    let bps = match file.header.depth {
        8 => 1usize,
        16 => 2,
        32 => 4,
        other => return Err(PsdImportError::UnsupportedDepth(other)),
    };
    let plane_bytes = width.saturating_mul(height).saturating_mul(bps);
    if merged.len() < plane_bytes.saturating_mul(cc) {
        return Err(PsdImportError::NoMergedImage);
    }
    let planes = split_merged_planes(file, merged, cc, plane_bytes, cancelled)?;
    let raster = encode_planes_to_raster(
        &planes.color,
        planes.alpha,
        width,
        height,
        plan,
        planes.unmatte_white,
        budget_bytes,
        cancelled,
    )?;
    Ok(PaintSource {
        color_mode: plan.layer_color_mode,
        domain: [file.header.width, file.header.height],
        raster,
        base: None,
        operations: Arc::default(),
    })
}

fn decode_flattened_rgba8(file: &PsdFile) -> Result<Vec<u8>, PsdImportError> {
    let width = file.header.width as usize;
    let height = file.header.height as usize;
    let pixels = width.saturating_mul(height);

    if file.header.color_mode == ColorMode::Multichannel {
        let merged = file.decode_merged().map_err(PsdImportError::Parse)?;
        let bps = if file.header.depth == 16 { 2 } else { 1 };
        let ch = usize::from(file.header.channels).max(1);
        let plane = pixels.saturating_mul(bps);
        let sample = |c: usize, i: usize| -> u8 {
            if c >= ch || merged.len() < (c + 1) * plane {
                return 255;
            }
            if bps == 1 {
                merged[c * plane + i]
            } else {
                let off = c * plane + i * 2;
                (u16::from_be_bytes([merged[off], merged[off + 1]]) >> 8) as u8
            }
        };
        let mut rgba = vec![255u8; pixels * 4];
        for i in 0..pixels {
            let (r, g, b) = if ch == 1 {
                let v = sample(0, i);
                (v, v, v)
            } else if ch == 2 {
                (sample(0, i), sample(1, i), 255)
            } else if ch == 3 {
                (sample(0, i), sample(1, i), sample(2, i))
            } else {
                let k = u32::from(sample(3, i));
                (
                    ((u32::from(sample(0, i)) * k + 127) / 255) as u8,
                    ((u32::from(sample(1, i)) * k + 127) / 255) as u8,
                    ((u32::from(sample(2, i)) * k + 127) / 255) as u8,
                )
            };
            rgba[i * 4] = r;
            rgba[i * 4 + 1] = g;
            rgba[i * 4 + 2] = b;
            rgba[i * 4 + 3] = 255;
        }
        return Ok(rgba);
    }

    let mut img = file.composite_rgba8().map_err(PsdImportError::Parse)?;
    if file.header.color_mode == ColorMode::Indexed
        && let Some(res) = file.resource(1047)
        && res.data.len() >= 2
    {
        let transparent_index = u16::from_be_bytes([res.data[0], res.data[1]]);
        if transparent_index < 256
            && let Ok(merged) = file.decode_merged()
            && merged.len() >= pixels
        {
            let target = transparent_index as u8;
            for (i, &idx) in merged[..pixels].iter().enumerate() {
                if idx == target {
                    img.data[i * 4 + 3] = 0;
                }
            }
        }
    }
    Ok(img.data)
}

fn pack_rgba8_to_paint_source(
    rgba8: &[u8],
    width: usize,
    height: usize,
    plan: &PsdColorPlan,
    cancelled: &AtomicBool,
) -> Result<PaintSource, PsdImportError> {
    let descriptor = plan.layer_color_mode.descriptor(plan.document_color);
    let tiles_x = width.div_ceil(TILE_SIZE as usize);
    let tiles_y = height.div_ceil(TILE_SIZE as usize);
    let mut raster = RasterData::default();
    let mut tile_buf = vec![0u8; TILE_SIZE as usize * TILE_SIZE as usize * 4];

    for ty in 0..tiles_y {
        check_cancelled(cancelled)?;
        let y0 = ty * TILE_SIZE as usize;
        let y1 = (y0 + TILE_SIZE as usize).min(height);
        for tx in 0..tiles_x {
            let x0 = tx * TILE_SIZE as usize;
            let x1 = (x0 + TILE_SIZE as usize).min(width);
            tile_buf.fill(0);
            let mut any_nonzero = false;
            let copy_bytes = (x1 - x0) * 4;
            for py in y0..y1 {
                let src_off = (py * width + x0) * 4;
                let dst_off = (py - y0) * TILE_SIZE as usize * 4;
                let slice = &rgba8[src_off..src_off + copy_bytes];
                if !any_nonzero && slice.iter().any(|&b| b != 0) {
                    any_nonzero = true;
                }
                tile_buf[dst_off..dst_off + copy_bytes].copy_from_slice(slice);
            }
            if !any_nonzero {
                continue;
            }
            let blob = TileBlob::encode(descriptor, &tile_buf)
                .map_err(PsdImportError::DocumentValidation)?;
            raster.tiles.insert(
                TileKey {
                    plane: RasterPlane::Color,
                    coordinate: [tx as u32, ty as u32],
                },
                RasterTile::backed(blob),
            );
        }
    }
    Ok(PaintSource {
        color_mode: plan.layer_color_mode,
        domain: [width as u32, height as u32],
        raster: RasterRevision::backed(raster),
        base: None,
        operations: Arc::default(),
    })
}

pub struct DecodedAlphaChannels {
    pub selections: Vec<(String, SavedSelection)>,
    pub spot_channels: u32,
    pub damaged_channels: u32,
    pub damaged_channel_names: Vec<String>,
}

pub fn decode_alpha_channels_as_selections(
    file: &PsdFile,
    decoded_merged: Option<&[u8]>,
    budget_bytes: u64,
    cancelled: &AtomicBool,
) -> Result<DecodedAlphaChannels, PsdImportError> {
    check_cancelled(cancelled)?;
    let Some(color_channels) = file.header.color_mode.color_channels() else {
        return Ok(DecodedAlphaChannels {
            selections: Vec::new(),
            spot_channels: 0,
            damaged_channels: 0,
            damaged_channel_names: Vec::new(),
        });
    };
    let cc = usize::from(color_channels);
    let total_channels = usize::from(file.header.channels);
    let has_merged_alpha = merged_has_alpha(file, decoded_merged, cancelled)?;
    let extra_start = cc + usize::from(has_merged_alpha);
    if total_channels <= extra_start {
        return Ok(DecodedAlphaChannels {
            selections: Vec::new(),
            spot_channels: 0,
            damaged_channels: 0,
            damaged_channel_names: Vec::new(),
        });
    }

    let display_infos: Vec<psd_format::channel_resources::DisplayInfo> =
        if let Some(res) = file.resource(1077) {
            psd_format::channel_resources::display_info(&res.data, true).collect()
        } else if let Some(res) = file.resource(1007) {
            psd_format::channel_resources::display_info(&res.data, false).collect()
        } else {
            Vec::new()
        };

    let names = file.alpha_channel_names();
    let total_extra = total_channels - cc;
    let names_include_transparency = has_merged_alpha
        && (names.len() == total_extra
            || names.first().is_some_and(|n| n == "Transparency"));
    let info_includes_transparency = has_merged_alpha && display_infos.len() == total_extra;

    let mut spot_count = 0u32;
    let mut non_spot_channels: Vec<(usize, String)> = Vec::new();
    for ch_idx in extra_start..total_channels {
        let extra_rel = ch_idx - extra_start;
        let info_idx = extra_rel + usize::from(info_includes_transparency);
        if display_infos.get(info_idx).is_some_and(|di| di.kind == 2) {
            spot_count = spot_count.saturating_add(1);
        } else {
            let name_idx = extra_rel + usize::from(names_include_transparency);
            let name = names
                .get(name_idx)
                .filter(|n| !n.is_empty())
                .cloned()
                .unwrap_or_else(|| format!("Alpha {}", extra_rel + 1));
            non_spot_channels.push((ch_idx, name));
        }
    }
    if non_spot_channels.is_empty() {
        return Ok(DecodedAlphaChannels {
            selections: Vec::new(),
            spot_channels: spot_count,
            damaged_channels: 0,
            damaged_channel_names: Vec::new(),
        });
    }

    let Some(merged) = decoded_merged else {
        let damaged_channel_names: Vec<String> =
            non_spot_channels.into_iter().map(|(_, n)| n).collect();
        return Ok(DecodedAlphaChannels {
            selections: Vec::new(),
            spot_channels: spot_count,
            damaged_channels: damaged_channel_names.len() as u32,
            damaged_channel_names,
        });
    };
    let width = file.header.width as usize;
    let height = file.header.height as usize;
    let bps = match file.header.depth {
        8 => 1usize,
        16 => 2,
        32 => 4,
        _ => {
            let damaged_channel_names: Vec<String> =
                non_spot_channels.into_iter().map(|(_, n)| n).collect();
            return Ok(DecodedAlphaChannels {
                selections: Vec::new(),
                spot_channels: spot_count,
                damaged_channels: damaged_channel_names.len() as u32,
                damaged_channel_names,
            });
        }
    };
    let plane_bytes = width.saturating_mul(height).saturating_mul(bps);

    let mut selections = Vec::new();
    let mut damaged_channels = 0u32;
    let mut damaged_channel_names = Vec::new();

    for (ch_idx, name) in non_spot_channels {
        check_cancelled(cancelled)?;
        let Some(plane) = merged.get(ch_idx * plane_bytes..(ch_idx + 1) * plane_bytes) else {
            damaged_channels = damaged_channels.saturating_add(1);
            damaged_channel_names.push(name);
            continue;
        };

        let stride = width.div_ceil(4);
        let word_count = stride
            .checked_mul(height)
            .ok_or(PsdImportError::MemoryLimitExceeded {
                estimated_bytes: u64::MAX,
                budget_bytes,
            })?;
        let mut words = try_alloc_zeroed::<u32>(word_count, budget_bytes)?;
        let mut x0 = u32::MAX;
        let mut y0 = u32::MAX;
        let mut x1 = 0u32;
        let mut y1 = 0u32;

        for y in 0..height {
            if y % 64 == 0 {
                check_cancelled(cancelled)?;
            }
            for x in 0..width {
                let v = match file.header.depth {
                    8 => plane[y * width + x],
                    16 => {
                        let off = (y * width + x) * 2;
                        (u16::from_be_bytes([plane[off], plane[off + 1]]) >> 8) as u8
                    }
                    32 => {
                        let off = (y * width + x) * 4;
                        let f = f32::from_be_bytes([
                            plane[off],
                            plane[off + 1],
                            plane[off + 2],
                            plane[off + 3],
                        ]);
                        if f.is_finite() {
                            (f.clamp(0.0, 1.0) * 255.0).round() as u8
                        } else {
                            0
                        }
                    }
                    _ => 0,
                };
                if v != 0 {
                    x0 = x0.min(x as u32);
                    y0 = y0.min(y as u32);
                    x1 = x1.max(x as u32 + 1);
                    y1 = y1.max(y as u32 + 1);
                    let word_idx = y * stride + (x / 4);
                    words[word_idx] |= u32::from(v) << ((x % 4) * 8);
                }
            }
        }

        let bounds = if x0 == u32::MAX {
            [0, 0, 0, 0]
        } else {
            [x0, y0, x1, y1]
        };
        let Ok(sel_pixels) =
            SelectionPixels::bytes([file.header.width, file.header.height], bounds, words)
        else {
            damaged_channels = damaged_channels.saturating_add(1);
            damaged_channel_names.push(name);
            continue;
        };
        let selection = Selection {
            shape: SelectionShape::Pixels(Arc::new(sel_pixels)),
            affine: Affine::IDENTITY,
            inverted: false,
        };
        selections.push((name, SavedSelection { selection }));
    }

    Ok(DecodedAlphaChannels {
        selections,
        spot_channels: spot_count,
        damaged_channels,
        damaged_channel_names,
    })
}
