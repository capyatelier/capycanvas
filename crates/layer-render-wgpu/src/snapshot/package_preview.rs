use super::*;
use std::collections::VecDeque;
use layer_core::color::RgbSpace;
use layer_core::package::{codec::CapturedPreview, preview::{MAX_PREVIEW_DIMENSION, Preview}};

pub(super) const PREVIEW_PIXEL_BYTES: u64 = 128 * 1024 * 1024;
const REGIONS_IN_FLIGHT: usize = 4;
const REGION_TARGET_BYTES: u64 = 3 * scene::sources::NORMALIZED_PAGE_BYTES;

struct Row<'a> {
    samples: Vec<[f32; 4]>,
    strip: Option<((RegionReadback, submission::Completion), u64)>,
    painted: &'a [bool],
}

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
    /// per preview pixel. `reduced` is called after each with the rows so far.
    pub(super) async fn area_preview(&mut self, check: impl Fn() -> Result<(), String>,
        mut reduced: impl FnMut(&layer_color::AreaPreview) -> Result<(), String>) -> Result<[u32; 2], String> {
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
        let (mut in_flight, mut previous) = (VecDeque::new(), None::<Row>);
        for row in (0..extent[1]).step_by(PAGE_SIZE as usize).zip(pages.chunks_exact(columns as usize)).map(Some).chain([None]) {
            check()?;
            let next = if let Some((top, painted)) = row {
                let bottom = (top + PAGE_SIZE).min(extent[1]);
                let regions = painted_regions(painted, [top, bottom], extent[0]);
                Some(if regions.is_empty() { Row { samples: vec![backdrop; width * (bottom - top).div_ceil(step) as usize], strip: None, painted } } else {
                    let strip = self.reduce_regions(regions, level, &mut in_flight, previous.as_mut(), &check).await?;
                    Row { samples: Vec::new(), strip: Some(strip), painted }
                })
            } else { None };
            let Some(mut row) = std::mem::replace(&mut previous, next) else { continue };
            self.read_back(&mut row).await?;
            for samples in row.samples.chunks_exact_mut(width) {
                for (pixels, _) in samples.chunks_mut((PAGE_SIZE / step) as usize).zip(row.painted).filter(|(_, painted)| !**painted) {
                    pixels.fill(backdrop);
                }
                reduction.push(samples)?;
            }
            reduced(&reduction)?;
        }
        Ok(reduction.extent())
    }

    async fn read_back(&mut self, row: &mut Row<'_>) -> Result<bool, String> {
        let Some((strip, _)) = row.strip.take() else { return Ok(false) };
        row.samples = self.finish_region(strip).await.map_err(|e| e.to_string())?;
        Ok(true)
    }

    async fn reduce_regions(&mut self, mut regions: Vec<PixelRect>, level: u32, in_flight: &mut VecDeque<submission::Completion>,
        mut previous: Option<&mut Row<'_>>, check: &impl Fn() -> Result<(), String>) -> Result<((RegionReadback, submission::Completion), u64), String> {
        let [top, bottom] = [regions[0].min_y(), regions[0].max_y()];
        let device = self.renderer.device.clone();
        let queue = self.renderer.queue.clone();
        let pipelines = self.renderer.recipes.display.clone();
        self.renderer.compilation.prepare_all([&pipelines.reduce]).await?;
        let plan = display_mips::Plan::at([self.extent[0], bottom - top], level as i32);
        let mut strip = display_mips::Image::with_device(&device, plan, level);
        let one_row = strip.storage_bytes() + REGIONS_IN_FLIGHT as u64 * REGION_TARGET_BYTES;
        regions.reverse();
        while let Some(region) = regions.pop() {
            check()?;
            if in_flight.len() == REGIONS_IN_FLIGHT { in_flight.pop_front().unwrap().wait(&device).await?; }
            let reserved = one_row + previous.as_ref().and_then(|row| row.strip.as_ref()).map_or(0, |(_, bytes)| *bytes);
            let result = self.capture_region_gpu([region.min_x(), region.min_y(), region.width(), region.height()], reserved, |device, target, encoder| {
                for page in page_coordinates(region) {
                    let part = page_rect(page).intersect(region);
                    let local = PixelRect::new(part.min_x() - region.min_x(), 0, part.max_x() - region.min_x(), part.height());
                    strip.copy_to_scratch(encoder, target, local, [0, part.min_y() - top])?;
                    if part.max_y() == bottom { strip.reduce_scratch(device, &pipelines, encoder, [page[0], 0])?; }
                }
                Ok::<_, GpuRasterError>(encoder.completion())
            }).await.flatten();
            if matches!(result, Err(GpuRasterError::CaptureBudget { .. })) && let Some(row) = previous.as_deref_mut() && self.read_back(row).await? {
                for drawn in in_flight.drain(..) { drawn.wait(&device).await?; }
                regions.push(region);
                continue;
            }
            match (result, halves(region)) {
                (Err(GpuRasterError::CaptureBudget { .. }), Some([first, second])) => regions.extend([second, first]),
                (result, _) => in_flight.push_back(result.map_err(|e| e.to_string())?),
            }
        }
        let mut encoder = submission::CommandEncoder::new(&device, &Default::default());
        let readback = RegionReadback::copy(&device, &strip.texture, &mut encoder);
        encoder.submit(&queue);
        let bytes = strip.storage_bytes() + readback.buffer.size();
        Ok((readback.map(&device), bytes))
    }
}

impl SnapshotGpu {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn package_preview(&self, capture: &ArtworkCapture, cancelled: &AtomicBool) -> Option<CapturedPreview> {
        pollster::block_on(self.package_preview_async(capture, cancelled))
    }

    pub async fn package_preview_async(&self, capture: &ArtworkCapture, cancelled: &AtomicBool) -> Option<CapturedPreview> {
        let (size, bytes) = self.picture_async(capture, cancelled).await.ok()?;
        let context = capture.artwork.outputs.get(capture.artwork.default_output)?.context.clone();
        let preview = Preview::from_rgba(size, bytes.into()).ok()?;
        (!cancelled.load(Ordering::Relaxed)).then_some(CapturedPreview { checkpoint: capture.checkpoint, context, preview })
    }

    /// The size and straight-alpha sRGB bytes of the artwork, fitted to
    /// `MAX_PREVIEW_DIMENSION`.
    pub async fn picture_async(&self, capture: &ArtworkCapture, cancelled: &AtomicBool) -> Result<([u32; 2], Vec<u8>), String> {
        let check = || if cancelled.load(Ordering::Relaxed) { Err("Preview cancelled".to_string()) } else { Ok(()) };
        check()?;
        let artwork = &capture.artwork;
        for raster in artwork.paint.iter().map(|(_,_,p)| &p.raster).chain(artwork.coverage.iter().map(|(_,_,p)| &p.raster)) {
            raster.wait_data_cancellable(cancelled)?;
        }
        let mut renderer = self.capture(capture.clone(), Default::default()).map_err(|e| e.to_string())?;
        renderer.planned_pixel_bytes = PREVIEW_PIXEL_BYTES;
        let extent = renderer.extent;
        let working = renderer.color().space;
        let guide = if renderer.sdr_rendition.is_some() { Some(renderer.local_tone_guide_async().await?) } else { None };
        let tone = renderer.sdr_rendition.map(|rendition| rendition.mapper(working, RgbSpace::Srgb)).zip(guide);
        let encoder = preview_encoder(if tone.is_some() { RgbSpace::Srgb } else { working }, RgbSpace::Srgb)?;
        let mut bytes = Vec::new();
        let size = renderer.area_preview(check, |reduced| {
            let (size, first) = (reduced.extent(), bytes.len() / 4);
            let mut pixels = reduced.finished(first);
            if let Some((mapper, guide)) = &tone {
                for (index, pixel) in (first as u32..).zip(&mut pixels) {
                    let position = [index % size[0], index / size[0]];
                    *pixel = mapper.map_local_premultiplied(*pixel,
                        std::array::from_fn(|i| (position[i] as f32 + 0.5) * extent[i] as f32 / size[i] as f32), guide);
                }
            }
            bytes.resize((first + pixels.len()) * 4, 0);
            encoder.encode_premultiplied(&pixels, &mut bytes[first * 4..], None, [0, 0]).map(drop)
        }).await?;
        check()?;
        Ok((size, bytes))
    }
}
