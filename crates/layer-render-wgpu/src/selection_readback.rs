use super::*;
use layer_render::RegionResult;

pub(super) struct Capture {
    pub buffer: wgpu::Buffer,
    pub size: u64,
    pub coverage_size: u64,
    pub underfill_offset: Option<u64>,
    pub seal_records: usize,
    pub seed_offset:Option<u64>,
    pub next:bool,
}
struct Captured {
    translucent_seed:bool,
    colour_on_solid: bool,
    pixels: std::sync::Arc<layer_core::SelectionPixels>,
    underfill: Option<std::sync::Arc<layer_core::SelectionPixels>>,
    active: usize,
    line_bounded: bool,
    stale: u32,
    extra: Vec<u8>,
    seals: Vec<layer_render::RegionSeal>,
    next:Option<[u32;2]>,
}
fn copy_words(bytes: &[u8], offset: usize, count: usize) -> std::sync::Arc<[u32]> {
    let source = &bytes[offset..offset + count * 4];
    let mut words = std::sync::Arc::<[u32]>::new_uninit_slice(count);
    unsafe {
        std::ptr::copy_nonoverlapping(
            source.as_ptr(),
            std::sync::Arc::get_mut(&mut words).unwrap().as_mut_ptr().cast::<u8>(),
            source.len(),
        );
        words.assume_init()
    }
}

#[allow(clippy::too_many_arguments)]
fn read_coverage(bytes:&[u8],extent:[u32;2],byte_coverage:bool,coverage_size:u64,underfill_offset:Option<u64>,seal_records:usize,seed_offset:Option<u64>,next:bool,budget:&layer_core::MemoryBudget)->Result<Captured,GpuRasterError> {
    let read=|offset:usize|u32::from_le_bytes(bytes[offset..offset+4].try_into().unwrap());
    let count=extent[0].div_ceil(if byte_coverage {4}else{8}) as usize*extent[1] as usize;
    let band_count=extent[0].div_ceil(8) as usize*extent[1] as usize;
    let words=count as u64+underfill_offset.map_or(0,|_|band_count as u64);
    let _admission=budget.admit_import(words.saturating_mul(4)).ok_or(GpuRasterError::StrokeMemory)?;
    let bounds_at=|offset:usize|if read(offset+16)==0 {[0;4]}else{std::array::from_fn(|i|read(offset+i*4))};
    let bounds=bounds_at(coverage_size as usize);
    let words=copy_words(bytes,32,count);
    let pixels=if byte_coverage {layer_core::SelectionPixels::bytes(extent,bounds,words)}else{layer_core::SelectionPixels::new(extent,bounds,words)}
        .map_err(|error|GpuRasterError::MapFailed(error.to_string()))?;
    let underfill=underfill_offset.map(|offset|
        layer_core::SelectionPixels::new(extent,bounds_at(offset as usize-32),copy_words(bytes,offset as usize,band_count))
            .map(std::sync::Arc::new).map_err(|error|GpuRasterError::MapFailed(error.to_string()))).transpose()?;
    let extra_start=underfill_offset.map_or(coverage_size as usize+32,|offset|offset as usize+band_count*4);
    let coord=|value:u32|[value&65535,value>>16];
    let seals=(0..seal_records).filter_map(|record| {
        let at=extra_start+record*20;
        (read(at+16)!=0).then(||layer_render::RegionSeal {id:read(at),start:coord(read(at+4)),end:coord(read(at+8)),
            bend:(read(at+12)!=u32::MAX).then(||coord(read(at+12)))})
    }).collect();
    let continues=Some(read(coverage_size as usize+24)).filter(|&point|next && point!=u32::MAX).map(coord);
    Ok(Captured {translucent_seed:!next && seed_offset.is_some_and(|offset|f32::from_le_bytes(bytes[offset as usize+12..offset as usize+16].try_into().unwrap())<0.99999),colour_on_solid:read(coverage_size as usize+28)&1!=0,next:continues,pixels:std::sync::Arc::new(pixels),underfill,active:read(24) as usize,line_bounded:read(28)!=0,
        stale:read(coverage_size as usize+20),extra:bytes[extra_start+seal_records*20..seed_offset.map_or(bytes.len(),|offset|offset as usize)].to_vec(),seals})
}

#[allow(clippy::too_many_arguments)]
pub(super) fn capture_selection<T:Send+'static>(
    device:&crate::PipelineDevice,
    budget:layer_core::MemoryBudget,
    capture:Capture,
    extent:[u32;2],
    byte_coverage:bool,
    request_id:u64,
    gaps:bool,
    tx:mpsc::Sender<Result<T,GpuRasterError>>,
    convert:impl FnOnce(RegionResult,u32,&[u8])->T+Send+'static,
) {
    let Capture {buffer,size,coverage_size,underfill_offset,seal_records,seed_offset,next}=capture;
    crate::raster::map_then(device,None,&buffer,size,move|bytes|read_coverage(bytes,extent,byte_coverage,coverage_size,underfill_offset,seal_records,seed_offset,next,&budget),move|part| {
        let result=part.and_then(|primary| {
            if gaps && primary.active>=5 {return Err(GpuRasterError::MapFailed("Invalid fill reach".into()));}
            let masks=gaps.then(||layer_render::RegionGapMasks {active:primary.active,line_bounded:primary.line_bounded,seals:primary.seals.into()});
            Ok(convert(RegionResult {next:primary.next,translucent_seed:primary.translucent_seed,colour_on_solid:primary.colour_on_solid,request_id,tonal_sample:None,pixels:primary.pixels,underfill:primary.underfill,
                placement:layer_core::Affine::IDENTITY,gaps:masks},primary.stale,&primary.extra))
        });
        let _=tx.send(result);
    });
}

pub(super) struct PaintedPageCapture {
    pub page_count: usize,
    pub capture_size: u64,
    pub extent: [u32; 2],
    pub base: layer_core::SelectionPageBase,
    pub before_pages: layer_core::SelectionPages,
    pub unchanged: std::sync::Arc<layer_core::SelectionPixels>,
    pub invert_before_pages: bool,
    pub resolved_base: bool,
    pub max_storage_binding: u64,
    pub request_id: u64,
}

pub(super) struct RamWait {
    pub capture: Box<PaintedPageCapture>,
    pub seen: u64,
    pub until: u64,
}

pub(super) enum MappedCapture {
    Ready(layer_render::SelectionPaintResult),
    NeedMemory(Box<PaintedPageCapture>, u64),
    WaitRam(RamWait),
}

fn try_read_painted_pages(
    bytes: &[u8],
    capture: PaintedPageCapture,
    budget: &layer_core::MemoryBudget,
    brake_until: Option<u64>,
    evict_first: bool,
) -> Result<MappedCapture, GpuRasterError> {
    let read = |offset: usize| u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
    let page_bytes = layer_core::SELECTION_PAGE_WORDS * 4;
    let data_start = 32 + capture.page_count * 32;
    let changed_indices: Vec<usize> = (0..capture.page_count).filter(|&i| read(32 + i * 32 + 16) & 1 != 0).collect();
    if changed_indices.is_empty() {
        return Ok(MappedCapture::Ready(layer_render::SelectionPaintResult {
            request_id: capture.request_id, pixels: capture.unchanged, changed: false,
        }));
    }
    let changed_coords: std::collections::BTreeSet<[u32; 2]> = if capture.invert_before_pages {
        changed_indices.iter().map(|&i| [read(32 + i * 32 + 20), read(32 + i * 32 + 24)]).collect()
    } else {
        std::collections::BTreeSet::new()
    };
    let resolved_bytes = if capture.resolved_base { (bytes.len() - capture.capture_size as usize) as u64 } else { 0 };
    let extra_pages = if capture.invert_before_pages {
        capture.before_pages.keys().filter(|coord| !changed_coords.contains(*coord)).count() as u64
    } else {
        0
    } + changed_indices.len() as u64;
    let needed = resolved_bytes.saturating_add(extra_pages.saturating_mul(page_bytes as u64));
    let _admission = match budget.admit_import(needed) {
        Some(ok) => ok,
        None if evict_first => return Ok(MappedCapture::NeedMemory(Box::new(capture), needed)),
        None => match budget.release_required_brake(brake_until) {
            Some(seen) => match budget.admit_import(needed) {
                Some(ok) => ok,
                None => return Ok(MappedCapture::WaitRam(RamWait {
                    capture: Box::new(capture), seen, until: brake_until.unwrap_or_else(|| seen.saturating_add(3)),
                })),
            },
            None => return Err(GpuRasterError::StrokeMemory),
        },
    };
    let PaintedPageCapture {
        capture_size, extent, mut base, before_pages: mut pages,
        invert_before_pages, resolved_base, max_storage_binding, request_id, ..
    } = capture;
    if resolved_base {
        let word_count = extent[0].div_ceil(4) as usize * extent[1] as usize;
        let resolved_pixels = std::sync::Arc::new(
            layer_core::SelectionPixels::bytes_from_words(extent, copy_words(bytes, capture_size as usize, word_count))
                .map_err(|error| GpuRasterError::MapFailed(error.to_string()))?,
        );
        base = layer_core::SelectionPageBase::Flat(resolved_pixels);
    } else if invert_before_pages {
        let mut inverted = layer_core::SelectionPages::new();
        for (coord, (words, _)) in pages {
            if changed_coords.contains(&coord) { continue; }
            let (comp, bounds) = layer_core::SelectionPixels::complement_page_words(extent, coord, &words);
            if !base.page_bytes_equal(extent, coord, &comp) { inverted.insert(coord, (comp, bounds)); }
        }
        pages = inverted;
    }
    for i in changed_indices {
        let at = 32 + i * 32;
        let (flags, coord) = (read(at + 16), [read(at + 20), read(at + 24)]);
        let bounds = if flags & 2 != 0 { [read(at), read(at + 4), read(at + 8), read(at + 12)] } else { [0; 4] };
        let words = copy_words(bytes, data_start + i * page_bytes, layer_core::SELECTION_PAGE_WORDS);
        let matches_base = match &base {
            layer_core::SelectionPageBase::Uniform(0 | 255) => flags & 4 == 0,
            _ => base.page_bytes_equal(extent, coord, &words),
        };
        if matches_base { pages.remove(&coord); } else { pages.insert(coord, (words, bounds)); }
    }
    let pixels = layer_core::SelectionPixels::from_pages(extent, base, pages)
        .map_err(|error| GpuRasterError::MapFailed(error.to_string()))?;
    if pixels.gpu_buffer_bytes() > max_storage_binding {
        return Err(GpuRasterError::StrokeMemory);
    }
    Ok(MappedCapture::Ready(layer_render::SelectionPaintResult { request_id, pixels: std::sync::Arc::new(pixels), changed: true }))
}

pub(super) fn read_mapped_pages(
    buffer: &wgpu::Buffer,
    size: u64,
    capture: PaintedPageCapture,
    budget: &layer_core::MemoryBudget,
    brake_until: Option<u64>,
    evict_first: bool,
) -> Result<MappedCapture, GpuRasterError> {
    #[cfg(test)]
    crate::test_support::PassCounts { selection_readback_maps: 1, ..Default::default() }.record();
    let result = buffer.slice(..size).get_mapped_range()
        .map_err(|e| GpuRasterError::MapFailed(e.to_string()))
        .and_then(|data| try_read_painted_pages(&data, capture, budget, brake_until, evict_first));
    if !matches!(result, Ok(MappedCapture::WaitRam(_) | MappedCapture::NeedMemory(..))) { buffer.unmap(); }
    result
}

pub(super) fn capture_painted_pages(
    device: &crate::PipelineDevice,
    budget: layer_core::MemoryBudget,
    buffer: &wgpu::Buffer,
    size: u64,
    capture: PaintedPageCapture,
    tx: mpsc::Sender<Result<MappedCapture, GpuRasterError>>,
) {
    crate::raster::map_async_with(
        device, None, buffer, size,
        move |ready| read_mapped_pages(ready, size, capture, &budget, None, true),
        move |result| { let _ = tx.send(result); },
    );
}
