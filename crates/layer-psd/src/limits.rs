use crate::{
    error::PsdImportError,
    smart::{SmartFilterCache, SmartFilterMaskLookup},
    vector::{parse_vector_mask, vector_mask_pixel_bounds},
};
use layer_core::{MemoryBudget, ProjectLimits, authored::GraphLimits, color::SampleDepth, raster::TILE_SIZE};
use psd_format::{Header, PsdFile, Rect, SectionType};
use std::sync::atomic::{AtomicBool, Ordering};

pub const DEFAULT_MAX_FILE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
pub const DEFAULT_MAX_NESTING_DEPTH: usize = 128;

#[derive(Clone, Debug)]
pub struct PsdImportLimits {
    pub project: ProjectLimits,
    pub memory_budget: Option<MemoryBudget>,
    pub max_file_bytes: u64,
    pub max_nesting_depth: usize,
}

impl Default for PsdImportLimits {
    fn default() -> Self {
        Self {
            project: ProjectLimits::for_import(),
            memory_budget: None,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_nesting_depth: DEFAULT_MAX_NESTING_DEPTH,
        }
    }
}

pub(crate) fn max_kept_group_depth(limits: &PsdImportLimits) -> usize {
    const ROOT_AND_LEAF_GRAPH_NODES: usize = 4;
    const GRAPH_NODES_PER_GROUP: usize = 2;
    const GENERATED_WRAPPER_LEVELS: usize = 1;
    let graph_levels = GraphLimits::default().depth.saturating_sub(ROOT_AND_LEAF_GRAPH_NODES) / GRAPH_NODES_PER_GROUP;
    limits
        .max_nesting_depth
        .saturating_sub(4)
        .min(graph_levels.saturating_sub(GENERATED_WRAPPER_LEVELS))
        .max(1)
}

pub fn effective_memory_budget(limits: &PsdImportLimits) -> u64 {
    let headroom = limits
        .memory_budget
        .as_ref()
        .map_or_else(
            || MemoryBudget::process().import_headroom_bytes(),
            MemoryBudget::import_headroom_bytes,
        );
    limits.project.raster_bytes.min(headroom)
}

pub fn check_cancelled(cancelled: &AtomicBool) -> Result<(), PsdImportError> {
    if cancelled.load(Ordering::Relaxed) {
        Err(PsdImportError::Cancelled)
    } else {
        Ok(())
    }
}

pub fn try_alloc_zeroed<T: Copy + Default>(
    len: usize,
    budget_bytes: u64,
) -> Result<Vec<T>, PsdImportError> {
    let byte_len = (len as u64).saturating_mul(std::mem::size_of::<T>() as u64);
    if byte_len > budget_bytes {
        return Err(PsdImportError::MemoryLimitExceeded {
            estimated_bytes: byte_len,
            budget_bytes,
        });
    }
    let mut vec = Vec::new();
    vec.try_reserve_exact(len)
        .map_err(|_| PsdImportError::MemoryLimitExceeded {
            estimated_bytes: byte_len,
            budget_bytes,
        })?;
    vec.resize(len, T::default());
    Ok(vec)
}

pub fn checked_rect_size(rect: Rect) -> Option<(u64, u64)> {
    let w = i64::from(rect.right).checked_sub(i64::from(rect.left))?;
    let h = i64::from(rect.bottom).checked_sub(i64::from(rect.top))?;
    if w < 0 || h < 0 {
        return None;
    }
    Some((w as u64, h as u64))
}

pub fn preflight_header(header: &Header, limits: &PsdImportLimits) -> Result<(), PsdImportError> {
    let max = limits.project.dimension.min(layer_core::MAX_EXTENT);
    if header.width == 0 || header.height == 0 || header.width > max || header.height > max {
        return Err(PsdImportError::UnsupportedDimension {
            width: header.width,
            height: header.height,
            max,
        });
    }
    if !matches!(header.depth, 1 | 8 | 16 | 32) {
        return Err(PsdImportError::UnsupportedDepth(header.depth));
    }
    Ok(())
}

pub(crate) fn unconverted_depth(header: &Header) -> SampleDepth {
    match (header.color_mode, header.depth) {
        (
            psd_format::ColorMode::Bitmap
            | psd_format::ColorMode::Indexed
            | psd_format::ColorMode::Duotone
            | psd_format::ColorMode::Multichannel,
            _,
        )
        | (_, 1 | 8) => SampleDepth::U8,
        (_, 16) => SampleDepth::U16,
        _ => SampleDepth::F32,
    }
}

pub fn estimate_merged_working_bytes(header: &Header, stored: SampleDepth) -> u64 {
    merged_decode_bytes(header, stored).saturating_add(tile_packing_bytes(stored.bytes() as u64))
}

fn tile_packing_bytes(bytes_per_sample: u64) -> u64 {
    let tile = u64::from(TILE_SIZE).pow(2) * 4 * bytes_per_sample;
    let copies = if bytes_per_sample > 1 { 2 } else { 1 };
    tile * copies + lz4_flex::block::get_maximum_output_size(tile as usize) as u64
}

fn merged_decode_bytes(header: &Header, stored: SampleDepth) -> u64 {
    let source_bps: u64 = match header.depth {
        1 | 8 => 1,
        16 => 2,
        32 => 4,
        _ => 4,
    };
    let out_bps = stored.bytes() as u64;
    let pixels = u64::from(header.width).saturating_mul(u64::from(header.height));
    let decoded_merged = pixels
        .saturating_mul(u64::from(header.channels.max(1)))
        .saturating_mul(source_bps);
    let output_composite = pixels.saturating_mul(4).saturating_mul(out_bps);
    let row_scratch = u64::from(header.width)
        .saturating_mul(4)
        .saturating_mul(16)
        .saturating_add(u64::from(header.width).saturating_mul(u64::from(TILE_SIZE)).saturating_mul(16));
    decoded_merged
        .saturating_add(output_composite)
        .saturating_add(row_scratch)
}

pub fn preflight_flattened_bytes(
    file_bytes: u64,
    header: &Header,
    stored: SampleDepth,
    limits: &PsdImportLimits,
) -> Result<u64, PsdImportError> {
    if file_bytes > limits.max_file_bytes {
        return Err(PsdImportError::MemoryLimitExceeded {
            estimated_bytes: file_bytes,
            budget_bytes: limits.max_file_bytes,
        });
    }
    preflight_header(header, limits)?;
    let budget = effective_memory_budget(limits);
    let estimated = estimate_merged_working_bytes(header, stored);
    if estimated > budget {
        return Err(PsdImportError::MemoryLimitExceeded {
            estimated_bytes: estimated,
            budget_bytes: budget,
        });
    }
    Ok(budget)
}

fn tile_storage_bytes(w: u64, h: u64, bpp: u64) -> u64 {
    let tiles_x = w.div_ceil(u64::from(TILE_SIZE));
    let tiles_y = h.div_ceil(u64::from(TILE_SIZE));
    let tile_bytes = u64::from(TILE_SIZE)
        .saturating_mul(u64::from(TILE_SIZE))
        .saturating_mul(bpp);
    tiles_x.saturating_mul(tiles_y).saturating_mul(tile_bytes)
}

pub fn head_retained_bytes(
    color_mode_data: &[u8],
    resources: &[psd_format::ImageResource],
) -> u64 {
    let mut total = color_mode_data.len() as u64;
    for resource in resources {
        total = total
            .saturating_add(std::mem::size_of::<psd_format::ImageResource>() as u64)
            .saturating_add(resource.name.len() as u64)
            .saturating_add(resource.data.len() as u64);
    }
    total
}

pub fn estimate_import_bytes(file: &PsdFile, stored: SampleDepth, decodes_merged: bool) -> u64 {
    let source_bps: u64 = match file.header.depth {
        1 | 8 => 1,
        16 => 2,
        32 => 4,
        _ => 4,
    };
    let output_channels: u64 = match file.header.color_mode {
        psd_format::ColorMode::Grayscale => 2,
        _ => 4,
    };
    let source_color_channels = u64::from(file.header.color_mode.color_channels().unwrap_or(3));
    let out_bps = source_bps.max(stored.bytes() as u64);
    let bpp = out_bps.saturating_mul(output_channels);
    let coverage_bps = (stored.coverage().bytes() as u64).max(if file.header.depth <= 8 { 1 } else { 2 });
    let mut retained = head_retained_bytes(&file.color_mode_data, &file.resources);
    let mut peak_scratch = 0u64;

    if decodes_merged {
        let merged_pixels = u64::from(file.header.width).saturating_mul(u64::from(file.header.height));
        retained = retained.saturating_add(merged_pixels.saturating_mul(4).saturating_mul(out_bps));
        peak_scratch = merged_decode_bytes(&file.header, stored);
        let extra_channels = file
            .header
            .color_mode
            .color_channels()
            .map(|c| file.header.channels.saturating_sub(c))
            .unwrap_or(0);
        retained = retained.saturating_add(merged_pixels.saturating_mul(u64::from(extra_channels)));
    }

    let smart_cache = SmartFilterCache::from_file(file);
    let canvas_size = [file.header.width, file.header.height];

    for layer in file.layers() {
        let mut layer_out_dims = checked_rect_size(layer.rect).unwrap_or((0, 0));
        if layer_out_dims.0 > 0 && layer_out_dims.1 > 0 {
            let decoded_planes = layer_out_dims
                .0
                .saturating_mul(layer_out_dims.1)
                .saturating_mul(source_color_channels.saturating_add(1))
                .saturating_mul(source_bps);
            let band_scratch = layer_out_dims
                .0
                .saturating_mul(layer_out_dims.1.min(u64::from(TILE_SIZE)))
                .saturating_mul(bpp);
            peak_scratch = peak_scratch.max(decoded_planes.saturating_add(band_scratch));
        }

        if let SmartFilterMaskLookup::Mix(mix) = smart_cache.filter_mask_mix_for_layer(layer)
            && let Some([x0, y0, x1, y1]) = mix.union_bounds(layer.rect)
        {
            let uw = (x1 - x0).max(0) as u64;
            let uh = (y1 - y0).max(0) as u64;
            layer_out_dims = (layer_out_dims.0.max(uw), layer_out_dims.1.max(uh));
            let unfilt_dims = checked_rect_size(mix.item.rect).unwrap_or((0, 0));
            let filt_dims = checked_rect_size(layer.rect).unwrap_or((0, 0));
            let mask_dims = mix
                .item
                .mask
                .as_ref()
                .and_then(|(r, _)| checked_rect_size(*r))
                .unwrap_or((0, 0));
            let unfilt_planes = unfilt_dims
                .0
                .saturating_mul(unfilt_dims.1)
                .saturating_mul(source_color_channels.saturating_add(1))
                .saturating_mul(source_bps);
            let filt_planes = filt_dims
                .0
                .saturating_mul(filt_dims.1)
                .saturating_mul(source_color_channels.saturating_add(1))
                .saturating_mul(source_bps);
            let mask_plane = mask_dims
                .0
                .saturating_mul(mask_dims.1)
                .saturating_mul(source_bps);
            let band_bytes = uw
                .saturating_mul(uh.min(u64::from(TILE_SIZE)))
                .saturating_mul(source_color_channels.saturating_add(1))
                .saturating_mul(source_bps)
                .saturating_add(uw.saturating_mul(uh.min(u64::from(TILE_SIZE))).saturating_mul(bpp));
            peak_scratch = peak_scratch.max(
                unfilt_planes
                    .saturating_add(filt_planes)
                    .saturating_add(mask_plane)
                    .saturating_add(band_bytes),
            );
        }

        if layer_out_dims.0 > 0 && layer_out_dims.1 > 0 {
            retained = retained.saturating_add(tile_storage_bytes(
                layer_out_dims.0,
                layer_out_dims.1,
                bpp,
            ));
        }

        if let Some((mw, mh, float_buffers)) = estimate_layer_mask_bounds(layer, canvas_size) {
            retained = retained.saturating_add(tile_storage_bytes(mw, mh, coverage_bps));
            let mask_work = mw
                .saturating_mul(mh)
                .saturating_mul(4)
                .saturating_mul(float_buffers)
                .saturating_add(mw.saturating_mul(mh).saturating_mul(source_bps));
            peak_scratch = peak_scratch.max(mask_work);
        }
    }

    retained.saturating_add(peak_scratch).saturating_add(tile_packing_bytes(out_bps))
}

pub(crate) fn compute_mask_bounds(
    raster_rect: Option<Rect>,
    user_feather: f64,
    vmask: Option<&crate::vector::ParsedVectorMask>,
    vec_feather: f64,
    canvas_size: [u32; 2],
) -> [i64; 4] {
    let user_pad = (user_feather.clamp(0.0, 250.0) * 3.0).ceil() as i64;
    let vec_pad = (vec_feather.clamp(0.0, 250.0) * 3.0).ceil() as i64;

    let mut x0 = i64::MAX;
    let mut y0 = i64::MAX;
    let mut x1 = i64::MIN;
    let mut y1 = i64::MIN;
    let include = |x0: &mut i64, y0: &mut i64, x1: &mut i64, y1: &mut i64, lx0: i64, ly0: i64, lx1: i64, ly1: i64| {
        if lx1 > lx0 && ly1 > ly0 {
            *x0 = (*x0).min(lx0);
            *y0 = (*y0).min(ly0);
            *x1 = (*x1).max(lx1);
            *y1 = (*y1).max(ly1);
        }
    };

    if let Some(rect) = raster_rect
        && let Some((rw, rh)) = checked_rect_size(rect)
        && rw > 0
        && rh > 0
    {
        include(
            &mut x0,
            &mut y0,
            &mut x1,
            &mut y1,
            i64::from(rect.left).saturating_sub(user_pad),
            i64::from(rect.top).saturating_sub(user_pad),
            i64::from(rect.right).saturating_add(user_pad),
            i64::from(rect.bottom).saturating_add(user_pad),
        );
    }
    if let Some(vm) = vmask
        && let Some([vx0, vy0, vx1, vy1]) = vector_mask_pixel_bounds(vm, canvas_size)
    {
        include(
            &mut x0,
            &mut y0,
            &mut x1,
            &mut y1,
            vx0.saturating_sub(vec_pad),
            vy0.saturating_sub(vec_pad),
            vx1.saturating_add(vec_pad),
            vy1.saturating_add(vec_pad),
        );
    }
    if x0 >= x1 || y0 >= y1 {
        return [0, 0, i64::from(canvas_size[0]), i64::from(canvas_size[1])];
    }
    [x0, y0, x1, y1]
}

pub(crate) fn estimate_layer_mask_bounds(
    layer: &psd_format::LayerRecord,
    canvas_size: [u32; 2],
) -> Option<(u64, u64, u64)> {
    let psd_mask = layer.layer_mask();
    let vmask = parse_vector_mask(layer).filter(|v| !v.disabled);
    let use_real = layer
        .channel(psd_format::layer::CHANNEL_REAL_USER_MASK)
        .is_some()
        && psd_mask.and_then(|m| m.real).is_some();
    let raster_rendered_from_vector = psd_mask.is_some_and(|m| m.flags & 8 != 0) && !use_real;
    let has_raster = if use_real {
        true
    } else if raster_rendered_from_vector && vmask.is_some() {
        false
    } else {
        psd_mask.is_some()
            && layer
                .channel(psd_format::layer::CHANNEL_USER_MASK)
                .is_some()
    };
    if !has_raster && vmask.is_none() {
        return None;
    }
    let (raster_rect, raster_flags) = if use_real {
        let real = psd_mask.and_then(|m| m.real).expect("checked real mask");
        (Some(real.rect), real.flags)
    } else if has_raster {
        let m = psd_mask.expect("checked user mask");
        (Some(m.rect), m.flags)
    } else {
        (None, 0)
    };
    let user_enabled = raster_flags & 2 == 0;
    let apply_user = has_raster && (user_enabled || vmask.is_none());

    let params = psd_mask.and_then(|m| m.parameters);
    let user_feather = if apply_user {
        params
            .and_then(|p| p.user_feather)
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(0.0)
    } else {
        0.0
    };
    let vec_feather = if vmask.is_some() {
        params
            .and_then(|p| p.vector_feather)
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(0.0)
    } else {
        0.0
    };
    let bounds = compute_mask_bounds(
        apply_user.then_some(raster_rect).flatten(),
        user_feather,
        vmask.as_ref(),
        vec_feather,
        canvas_size,
    );
    let w = bounds[2].saturating_sub(bounds[0]).max(0) as u64;
    let h = bounds[3].saturating_sub(bounds[1]).max(0) as u64;
    let has_feather = user_feather > 0.05 || vec_feather > 0.05;
    let float_buffers: u64 = if vmask.is_some() && has_feather {
        3
    } else if vmask.is_some() || has_feather {
        2
    } else {
        1
    };
    Some((w, h, float_buffers))
}

pub fn preflight_file(
    file: &PsdFile,
    stored: SampleDepth,
    decodes_merged: bool,
    limits: &PsdImportLimits,
    cancelled: &AtomicBool,
) -> Result<(), PsdImportError> {
    check_cancelled(cancelled)?;
    preflight_header(&file.header, limits)?;
    let layer_count = file.layers().iter().filter(|layer| layer.section_type() != SectionType::BoundingDivider).count();
    if layer_count > limits.project.layers {
        return Err(PsdImportError::UnsupportedLayerCount {
            count: layer_count,
            max: limits.project.layers,
        });
    }
    let max_dim = limits.project.dimension.min(layer_core::MAX_EXTENT);
    let max_dim_u64 = u64::from(max_dim);
    let smart_cache = SmartFilterCache::from_file(file);
    let canvas_size = [file.header.width, file.header.height];

    for layer in file.layers() {
        if let Some((w, h)) = checked_rect_size(layer.rect)
            && (w > max_dim_u64 || h > max_dim_u64)
        {
            return Err(PsdImportError::UnsupportedDimension {
                width: u32::try_from(w).unwrap_or(u32::MAX),
                height: u32::try_from(h).unwrap_or(u32::MAX),
                max: max_dim,
            });
        }
        if let SmartFilterMaskLookup::Mix(mix) = smart_cache.filter_mask_mix_for_layer(layer) {
            if let Some([x0, y0, x1, y1]) = mix.union_bounds(layer.rect) {
                let uw = x1.saturating_sub(x0).max(0) as u64;
                let uh = y1.saturating_sub(y0).max(0) as u64;
                if uw > max_dim_u64 || uh > max_dim_u64 {
                    return Err(PsdImportError::UnsupportedDimension {
                        width: u32::try_from(uw).unwrap_or(u32::MAX),
                        height: u32::try_from(uh).unwrap_or(u32::MAX),
                        max: max_dim,
                    });
                }
            }
            if let Some((mask_rect, _)) = &mix.item.mask
                && let Some((mw, mh)) = checked_rect_size(*mask_rect)
                && (mw > max_dim_u64 || mh > max_dim_u64)
            {
                return Err(PsdImportError::UnsupportedDimension {
                    width: u32::try_from(mw).unwrap_or(u32::MAX),
                    height: u32::try_from(mh).unwrap_or(u32::MAX),
                    max: max_dim,
                });
            }
        }
        if let Some((mw, mh, _)) = estimate_layer_mask_bounds(layer, canvas_size)
            && (mw > max_dim_u64 || mh > max_dim_u64)
        {
            return Err(PsdImportError::UnsupportedDimension {
                width: u32::try_from(mw).unwrap_or(u32::MAX),
                height: u32::try_from(mh).unwrap_or(u32::MAX),
                max: max_dim,
            });
        }
    }
    let estimated = estimate_import_bytes(file, stored, decodes_merged);
    let budget = effective_memory_budget(limits);
    if estimated > budget {
        return Err(PsdImportError::MemoryLimitExceeded {
            estimated_bytes: estimated,
            budget_bytes: budget,
        });
    }
    Ok(())
}
