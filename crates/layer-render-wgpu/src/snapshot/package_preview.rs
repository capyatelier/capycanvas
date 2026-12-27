use super::*;
use layer_core::color::RgbSpace;
use layer_core::package::{codec::CapturedPreview, preview::{MAX_PREVIEW_DIMENSION, Preview}};

pub(super) const PREVIEW_PIXEL_BYTES: u64 = 128 * 1024 * 1024;
const REGIONS_IN_FLIGHT: usize = 4;
const REGION_TARGET_BYTES: u64 = 3 * scene::sources::NORMALIZED_PAGE_BYTES;

/// Regions of one or two painted pages, as wide as the regions of a band.
fn painted_regions(painted: &[bool], [top, bottom]: [u32; 2], width: u32) -> Vec<PixelRect> {
    let mut regions = Vec::new();
    let mut column = 0;
    while column < painted.len() {
        let pages = painted[column..].iter().take(2).take_while(|page| **page).count();
        if pages > 0 {
            let left = column as u32 * PAGE_SIZE;
            regions.push(PixelRect::new(left, top, (left + pages as u32 * PAGE_SIZE).min(width), bottom));
        }
        column += pages.max(1);
    }
    regions
}

fn halves(region: PixelRect) -> Option<[PixelRect; 2]> {
    let [left, top, right, bottom] = [region.min_x(), region.min_y(), region.max_x(), region.max_y()];
    if region.width() > PAGE_SIZE {
        let middle = left + PAGE_SIZE;
        Some([PixelRect::new(left, top, middle, bottom), PixelRect::new(middle, top, right, bottom)])
    } else if region.height() > 16 {
        let middle = top + region.height() / 2;
        Some([PixelRect::new(left, top, right, middle), PixelRect::new(left, middle, right, bottom)])
    } else { None }
}

impl SnapshotRenderer {
    /// Whether each page, row by row, can differ from the plain backdrop. Every
    /// page counts as painted unless each visible layer above a constant, unlit
    /// backdrop names the area that it covers.
    fn painted_pages(&self) -> Vec<bool> {
        let [columns, rows] = self.extent.map(|side| side.div_ceil(PAGE_SIZE));
        let view = self.scene.view().with_scope(&self.scope).with_offset(self.offset);
        let mut painted = vec![false; (columns * rows) as usize];
        let mut mark = |bounds: DocRect| for [x, y] in page_coordinates(bounds.in_frame(self.extent)) {
            painted[(y * columns + x) as usize] = true;
        };
        let backdrop = view.constant_backdrop();
        let bounded = layer_core::paper::lit_paper(view).is_none() && view.order().iter()
            .filter(|handle| view.visible(**handle) && !backdrop.contains(handle)).all(|&handle| {
            match view.occurrence(handle).unwrap().content {
                OccurrenceContent::Paint(paint) => {
                    let source = view.paint(paint).unwrap();
                    let target = SourceTarget::Paint(paint);
                    let offset = view.target_offset(target);
                    let data = &self.backing[&target];
                    let halo = data.watercolor.map_or(0, |style| (2. * style.edge_width.clamp(1., 16.)).ceil() as u32);
                    if let Some(base) = &source.base {
                        mark(DocRect::from(source_access::paint_base_bounds(base)).expand(halo).translated(offset));
                    }
                    for key in data.tiles.keys() {
                        mark(DocRect::from(page_rect(key.coordinate)).expand(halo).translated(offset));
                    }
                    source.operations.is_empty()
                }
                OccurrenceContent::Objects(_) => { mark(scene::Scene::object_content_bounds(view, handle)); true }
                OccurrenceContent::Vector(_) => { mark(scene::Scene::vector_content_bounds(view, handle)); true }
                OccurrenceContent::Stack(_) | OccurrenceContent::Selection(_) => true,
                OccurrenceContent::Effect(_) => false,
            }
        });
        if !bounded { painted.fill(true); }
        painted
    }

    /// The composite averaged to fit `MAX_PREVIEW_DIMENSION`. Each row of
    /// pages is reduced on the GPU and read back once, at two or more samples
    /// per preview pixel.
    async fn area_preview(&mut self, check: impl Fn() -> Result<(), String>) -> Result<([u32; 2], Vec<[f32; 4]>), String> {
        let extent = self.extent;
        let level = (extent[0].max(extent[1]) / (2 * MAX_PREVIEW_DIMENSION)).max(1).ilog2();
        let step = 1 << level;
        let mut reduction = layer_color::AreaPreview::reduced(extent, [MAX_PREVIEW_DIMENSION; 2], step)?;
        let pages = self.painted_pages();
        let columns = extent[0].div_ceil(PAGE_SIZE);
        self.prepare_effect_analysis_async(scene::Output::Artwork(None)).await?;
        let backdrop = match pages.iter().position(|painted| !painted) {
            Some(page) => {
                let [x, y] = [page as u32 % columns, page as u32 / columns].map(|page| page * PAGE_SIZE);
                self.read_region_async([x, y, 1, 1]).await.map_err(|e| e.to_string())?[0]
            }
            None => [0.; 4],
        };
        let width = extent[0].div_ceil(step) as usize;
        for (top, painted) in (0..extent[1]).step_by(PAGE_SIZE as usize).zip(pages.chunks_exact(columns as usize)) {
            check()?;
            let bottom = (top + PAGE_SIZE).min(extent[1]);
            let regions = painted_regions(painted, [top, bottom], extent[0]);
            let mut samples = if regions.is_empty() { vec![backdrop; width * (bottom - top).div_ceil(step) as usize] }
                else { self.reduce_regions(regions, level, &check).await? };
            for row in samples.chunks_exact_mut(width) {
                for (pixels, _) in row.chunks_mut((PAGE_SIZE / step) as usize).zip(painted).filter(|(_, painted)| !**painted) {
                    pixels.fill(backdrop);
                }
                reduction.push(row)?;
            }
        }
        reduction.finish()
    }

    async fn reduce_regions(&mut self, mut regions: Vec<PixelRect>, level: u32, check: &impl Fn() -> Result<(), String>) -> Result<Vec<[f32; 4]>, String> {
        let [top, bottom] = [regions[0].min_y(), regions[0].max_y()];
        let device = self.renderer.device.clone();
        let queue = self.renderer.queue.clone();
        let pipelines = self.renderer.recipes.display.clone();
        self.renderer.compilation.prepare_all([&pipelines.reduce]).await?;
        let plan = display_mips::Plan::at([self.extent[0], bottom - top], level as i32);
        let mut strip = display_mips::Image::with_device(&device, plan, level);
        let reserved = strip.storage_bytes() + REGIONS_IN_FLIGHT as u64 * REGION_TARGET_BYTES;
        regions.reverse();
        let mut submitted = 0;
        while let Some(region) = regions.pop() {
            check()?;
            let result = self.capture_region_gpu([region.min_x(), region.min_y(), region.width(), region.height()], reserved, |device, target, encoder| {
                for page in page_coordinates(region) {
                    let part = page_rect(page).intersect(region);
                    let local = PixelRect::new(part.min_x() - region.min_x(), 0, part.max_x() - region.min_x(), part.height());
                    strip.copy_to_scratch(encoder, target, local, [0, part.min_y() - top])?;
                    if part.max_y() == bottom { strip.reduce_scratch(device, &pipelines, encoder, [page[0], 0])?; }
                }
                Ok::<_, GpuRasterError>(())
            }).await.flatten();
            match (result, halves(region)) {
                (Err(GpuRasterError::CaptureBudget { .. }), Some([first, second])) => { regions.extend([second, first]); continue; }
                (result, _) => result.map_err(|e| e.to_string())?,
            }
            submitted += 1;
            if submitted % REGIONS_IN_FLIGHT == 0 { crate::local_tone::wait_async(&device, &queue).await?; }
        }
        let mut encoder = submission::CommandEncoder::new(&device, &Default::default());
        let readback = RegionReadback::copy(&device, &strip.texture, &mut encoder);
        encoder.submit(&queue);
        self.finish_region(readback).await.map_err(|e| e.to_string())
    }
}

impl SnapshotGpu {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn package_preview(&self, capture: &ArtworkCapture, cancelled: &AtomicBool) -> Option<CapturedPreview> {
        pollster::block_on(self.package_preview_async(capture, cancelled))
    }

    pub async fn package_preview_async(&self, capture: &ArtworkCapture, cancelled: &AtomicBool) -> Option<CapturedPreview> {
        self.render_package_preview(capture, cancelled).await.ok()
    }

    async fn render_package_preview(&self, capture: &ArtworkCapture, cancelled: &AtomicBool) -> Result<CapturedPreview, String> {
        let check = || if cancelled.load(Ordering::Relaxed) { Err("Preview cancelled".to_string()) } else { Ok(()) };
        check()?;
        let artwork = &capture.artwork;
        let output = artwork.outputs.get(artwork.default_output).ok_or("Missing default output")?;
        for raster in artwork.paint.iter().map(|(_,_,p)| &p.raster).chain(artwork.coverage.iter().map(|(_,_,p)| &p.raster)) {
            raster.wait_data_cancellable(cancelled)?;
        }
        let mut renderer = self.capture(capture.clone(), Default::default()).map_err(|e| e.to_string())?;
        renderer.planned_pixel_bytes = PREVIEW_PIXEL_BYTES;
        let extent = renderer.extent;
        let working = renderer.color().space;
        let guide = if renderer.sdr_rendition.is_some() { Some(renderer.local_tone_guide_async().await?) } else { None };
        let (size, mut pixels) = renderer.area_preview(check).await?;
        check()?;
        let space = if let (Some(rendition), Some(guide)) = (renderer.sdr_rendition, guide) {
            let mapper = rendition.mapper(working, RgbSpace::Srgb);
            for (index, pixel) in pixels.iter_mut().enumerate() {
                let position = [index as u32 % size[0], index as u32 / size[0]];
                *pixel = mapper.map_local_premultiplied(*pixel,
                    std::array::from_fn(|i| (position[i] as f32 + 0.5) * extent[i] as f32 / size[i] as f32), &guide);
            }
            RgbSpace::Srgb
        } else { working };
        let bytes = SnapshotPreview { extent: size, space, pixels }.srgb_bytes()?;
        let preview = Preview::from_rgba(size, bytes.into())?;
        check()?;
        Ok(CapturedPreview { checkpoint: capture.checkpoint, context: output.context.clone(), preview })
    }
}
