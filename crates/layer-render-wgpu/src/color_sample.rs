//! Point/area sampling from artwork textures before view transforms. At most
//! 10,201 texels, one reusable buffer and one asynchronous request are resident.
//! Source-backed pixels use the bounded working cache; no paint materialization
//! or full-image readback is needed.
use super::*;
use layer_render::{ColorSample, ColorSampleRequest, ColorSampleSource, LAYER_PICK_ALPHA};

pub(super) struct ColorSampler {
    capture: artwork::Capture,
    buffer: Option<wgpu::Buffer>,
    rx: Option<crate::frame_demand::Delivery<ColorSample>>,
    waiting: Option<(ColorSampleRequest, Option<Arc<artwork::Frame>>)>,
    charge: crate::residency::Charge,
    lease: Option<crate::watercolor::Lease>,
}
impl ColorSampler {
    pub(super) fn storage_bytes(&self) -> u64 {
        self.buffer.as_ref().map_or(0, |b| b.size()) + self.capture.storage_bytes()
    }
    fn account(&mut self) {
        let bytes = self.storage_bytes();
        self.charge.resize(bytes);
    }
    pub fn new(tier: &Arc<crate::residency::Tier>) -> Self {
        Self {
            charge: tier.charge(0),
            capture: Default::default(),
            buffer: None,
            rx: None,
            waiting: None,
            lease: None,
        }
    }
    pub(super) fn awaiting(&self) -> Option<crate::frame_demand::Producer> { self.capture.awaiting() }
    pub fn take(&mut self) -> Option<Result<ColorSample, GpuRasterError>> {
        let result = self.rx.as_ref()?.take()?;
        (self.rx, self.lease) = (None, None);
        Some(result)
    }
    fn buffer(&mut self, device: &wgpu::Device, capacity: u64) -> wgpu::Buffer {
        if self.buffer.as_ref().is_some_and(|b| b.size() < capacity) { self.buffer = None; }
        let buffer = self.buffer.get_or_insert_with(|| device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("bounded artwork color sample"),
            size: capacity,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        })).clone();
        self.account();
        buffer
    }
}
impl WgpuRasterizer {
    pub fn color_sample_pending(&self) -> bool {
        self.color_sampler.rx.is_some() || self.color_sampler.waiting.is_some()
    }
    pub(super) fn color_sample_ready(&self) -> bool {
        self.wash_work.is_none() && self.color_sampler.waiting.is_some() || self.color_sampler.rx.as_ref().is_some_and(crate::frame_demand::Delivery::arrived)
    }

    pub(super) fn start_color_sample(
        &mut self,
        request: ColorSampleRequest,
    ) -> Result<bool, GpuRasterError> {
        if self.color_sample_pending() {
            return Ok(false);
        }
        let frame=self.artwork_frame.clone();
        let sampled: Vec<_> = match request.source {
            ColorSampleSource::Source(id) => vec![id],
            ColorSampleSource::Composite | ColorSampleSource::TopLayer => frame.iter().flat_map(|frame| frame.scene.view().targets().collect::<Vec<_>>()).collect(),
        };
        self.color_sampler.lease = Some(self.wet.lease(sampled));
        let encoded = self.encode_color_sample(request, frame);
        if encoded.is_err() { self.color_sampler.lease = None; }
        encoded
    }

    pub(super) fn poll_color_sample(&mut self) -> Option<Result<ColorSample, GpuRasterError>> {
        if let Some((request, frame)) = self.color_sampler.waiting.take()
            && let Err(error) = self.encode_color_sample(request, frame) {
            self.color_sampler.lease = None;
            return Some(Err(error));
        }
        self.color_sampler.take()
    }

    pub(super) fn sampled_region(&mut self, packet: FramePacket<'_>, region: PixelRect, size: [u32; 2],
        encoder: &mut crate::submission::CommandEncoder) -> Result<source_access::RawTile, GpuRasterError> {
        let mut capture = mem::take(&mut self.color_sampler.capture);
        let result = capture.region(self, packet, region, size, encoder);
        self.color_sampler.capture = capture;
        self.color_sampler.account();
        result
    }

    fn has_content_at(&self, view: layer_core::SceneView<'_>, handle: OccurrenceHandle, [x, y]: [u32; 2]) -> bool {
        if let Some(target) = view.source_target(handle) {
            let offset = view.target_offset(target);
            let [lx, ly] = [i64::from(x) - offset[0], i64::from(y) - offset[1]];
            let [lw, lh] = view.local_extent(handle);
            if lx < 0 || ly < 0 || lx >= i64::from(lw) || ly >= i64::from(lh) { return false; }
            if self.watercolor_style(target).is_some() || self.has_preview_layer(target) || self.has_stamp_overlay(target) { return true; }
            let tile = [(lx as u32) / PAGE_SIZE, (ly as u32) / PAGE_SIZE];
            return view.paint_base(target).is_some_and(|base| source_access::paint_base_contains(base, tile))
                || self.paint_layers.iter().any(|l| l.id == target && l.pages.iter().any(|p| p.coordinate == tile))
                || self.native_color_tile(target, tile).map_or(true, |blob| blob.is_some());
        }
        view.vector_layer(handle).is_none_or(|v| v.paths().next().is_some())
    }

    fn encode_layer_pick(&mut self, request: ColorSampleRequest, frame: Option<Arc<artwork::Frame>>) -> Result<bool, GpuRasterError> {
        let (request_id, [x, y]) = (request.request_id, request.position);
        let extent = frame.as_ref().map_or(self.document_extent, |frame| frame.scene.view().composition().size);
        let Some(frame) = frame.filter(|_| x < extent[0] && y < extent[1]) else {
            let (tx, rx) = crate::frame_demand::Delivery::channel(self.device.loss());
            let _ = tx.send(Ok(ColorSample { request_id, rgba: [0.; 4], layer: None }));
            self.color_sampler.rx = Some(rx);
            return Ok(true);
        };
        let view = frame.scene.view().with_scope(&SceneScope::All);
        let candidates: Vec<(OccurrenceHandle, f32)> = view.order().iter().copied().filter_map(|handle| {
            let occ = view.occurrence(handle)?;
            if !occ.is_artwork() || occ.kind() == layer_core::LayerKind::Group || !view.visible(handle)
                || layer_core::paper::is_paper_layer(view, handle)
                || view.effect(handle).is_some_and(|e| e.program.kind != layer_core::EffectKind::Generator) { return None; }
            let ancestor_opacity = std::iter::successors(view.parent(handle), |&p| view.parent(p))
                .fold(1.0_f32, |acc, ancestor| acc * view.occurrence(ancestor).map_or(1., |o| o.opacity));
            (occ.opacity * ancestor_opacity >= LAYER_PICK_ALPHA && self.has_content_at(view, handle, [x, y]))
                .then_some((handle, ancestor_opacity))
        }).collect();
        if candidates.is_empty() {
            let (tx, rx) = crate::frame_demand::Delivery::channel(self.device.loss());
            let _ = tx.send(Ok(ColorSample { request_id, rgba: [0.; 4], layer: None }));
            self.color_sampler.rx = Some(rx);
            return Ok(true);
        }
        let capacity = candidates.len() as u64 * 256;
        let buffer = self.color_sampler.buffer(&self.device, capacity);
        let mut encoder = crate::submission::CommandEncoder::new(&self.device, &wgpu::CommandEncoderDescriptor { label: Some("artwork layer pick") });
        self.drain_image_decodes(&mut encoder)?;
        encoder.clear_buffer(&buffer, 0, None);
        let region = PixelRect::new(x, y, x + 1, y + 1);
        for (index, &(handle, _)) in candidates.iter().enumerate() {
            let scope = SceneScope::Reference(handle);
            let packet = FramePacket { scene: frame.scene.view().with_scope(&scope), ..frame.packet(extent) };
            let result = self.sampled_region(packet, region, [1, 1], &mut encoder);
            if matches!(result, Err(GpuRasterError::NotReady | GpuRasterError::Waiting(_) | GpuRasterError::NotPublished)) {
                self.uploads.finish(&encoder);
                encoder.submit(&self.queue);
                self.color_sampler.waiting = Some((request, Some(frame)));
                return Ok(true);
            }
            let texture = result?.texture;
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo { origin: wgpu::Origin3d::ZERO, ..texture.as_image_copy() },
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout { offset: index as u64 * 256, bytes_per_row: Some(256), ..Default::default() },
                },
                wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            );
        }
        self.uploads.finish(&encoder);
        encoder.submit(&self.queue);
        let (tx, rx) = crate::frame_demand::Delivery::channel(self.device.loss());
        crate::raster::map_then(&self.device, None, &buffer, capacity, move |data| {
            let layer = candidates.iter().enumerate().find_map(|(index, &(handle, ancestor_opacity))| {
                let offset = index * 256;
                let alpha = f32::from_ne_bytes(data[offset + 12..offset + 16].try_into().unwrap()) * ancestor_opacity;
                (alpha >= LAYER_PICK_ALPHA).then_some(handle)
            });
            Ok(ColorSample { request_id, rgba: [0.; 4], layer })
        }, move |result| { let _ = tx.send(result); });
        self.color_sampler.rx = Some(rx);
        Ok(true)
    }

    fn encode_color_sample(&mut self, request: ColorSampleRequest, frame: Option<Arc<artwork::Frame>>)
        -> Result<bool, GpuRasterError> {
        if self.wash_work.is_some() {
            self.color_sampler.waiting = Some((request, frame));
            return Ok(true);
        }
        if request.source == ColorSampleSource::TopLayer {
            return self.encode_layer_pick(request, frame);
        }
        let request_id = request.request_id;
        let [x, y] = request.position;
        let extent = frame.as_ref().map_or(self.document_extent, |frame| frame.scene.view().composition().size);
        let inside = x < extent[0] && y < extent[1];
        if !inside {
            let (tx, rx) = crate::frame_demand::Delivery::channel(self.device.loss());
            let _ = tx.send(Ok(ColorSample {
                request_id,
                rgba: [0.;4],
                layer: None,
            }));
            self.color_sampler.rx = Some(rx);
            return Ok(true);
        }
        let radius = request.area.width() / 2;
        let left = x.saturating_sub(radius);
        let top = y.saturating_sub(radius);
        let right = x.saturating_add(radius + 1).min(extent[0]);
        let bottom = y.saturating_add(radius + 1).min(extent[1]);
        let width = right - left;
        let count = width * (bottom - top);
        let stride = 16;
        let capacity = u64::from(count * stride).div_ceil(256) * 256;
        let buffer = self.color_sampler.buffer(&self.device, capacity);
        let mut encoder = crate::submission::CommandEncoder::new(
            &self.device,
            &wgpu::CommandEncoderDescriptor {
                label: Some("artwork color sample"),
            },
        );
        // Sparse missing pages contribute transparent black, never old buffer
        // contents. Copy each contiguous row segment across page boundaries.
        self.drain_image_decodes(&mut encoder)?;
        encoder.clear_buffer(&buffer, 0, None);
        let composite = if request.source == ColorSampleSource::Composite {
            let frame = frame.clone().ok_or(GpuRasterError::InvalidExtent)?;
            let region = PixelRect::new(left, top, right, bottom);
            let result = self.sampled_region(frame.packet(extent), region, [width, bottom - top], &mut encoder);
            if matches!(result, Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_)|GpuRasterError::NotPublished)) {
                self.uploads.finish(&encoder);
                encoder.submit(&self.queue);
                self.color_sampler.waiting = Some((request, Some(frame)));
                return Ok(true);
            }
            Some(result?.texture)
        } else {
            None
        };
        for ty in top / PAGE_SIZE..bottom.div_ceil(PAGE_SIZE) {
            for tx in left / PAGE_SIZE..right.div_ceil(PAGE_SIZE) {
                let x0 = left.max(tx * PAGE_SIZE);
                let x1 = right.min((tx + 1) * PAGE_SIZE);
                let y0 = top.max(ty * PAGE_SIZE);
                let y1 = bottom.min((ty + 1) * PAGE_SIZE);
                let (source, origin) = match request.source {
                    ColorSampleSource::Composite => (composite.clone().unwrap(), [left, top]),
                    ColorSampleSource::Source(id) => {
                        let mut capture = mem::take(&mut self.color_sampler.capture);
                        let result=match &frame {Some(frame)=>capture.layer_tile_at(self,frame,id,[tx,ty],&mut encoder),None=>Err(GpuRasterError::InvalidExtent)};
                        self.color_sampler.capture = capture;
                        self.color_sampler.account();
                        if matches!(result, Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_)|GpuRasterError::NotPublished)) {
                            self.uploads.finish(&encoder);
                            encoder.submit(&self.queue);
                            self.color_sampler.waiting = Some((request, frame));
                            return Ok(true);
                        }
                        (result?.uncertified().texture, [tx * PAGE_SIZE, ty * PAGE_SIZE])
                    }
                    ColorSampleSource::TopLayer => unreachable!(),
                };
                for row in y0..y1 {
                    encoder.copy_texture_to_buffer(
                        wgpu::TexelCopyTextureInfo {
                            origin: wgpu::Origin3d { x: x0 - origin[0], y: row - origin[1], z: 0 },
                            ..source.as_image_copy()
                        },
                        wgpu::TexelCopyBufferInfo {
                            buffer: &buffer,
                            layout: wgpu::TexelCopyBufferLayout {
                                offset: u64::from(((row - top) * width + x0 - left) * stride),
                                bytes_per_row: Some((width * stride).div_ceil(256) * 256),
                                ..Default::default()
                            },
                        },
                        wgpu::Extent3d { width: x1 - x0, height: 1, depth_or_array_layers: 1 },
                    );
                }
            }
        }
        self.uploads.finish(&encoder);
        encoder.submit(&self.queue);
        let (tx, rx) = crate::frame_demand::Delivery::channel(self.device.loss());
        let space = self.document_color.space;
        crate::raster::map_then(
            &self.device,
            None,
            &buffer,
            buffer.size(),
            move |data| {
                let mut sum = [0f64; 4];
                let mut weight = 0.;
                let perceptual = request.area.perceptual();
                let to_srgb = space.linear_transform(layer_core::color::RgbSpace::Srgb);
                let from_srgb = layer_core::color::RgbSpace::Srgb.linear_transform(space);
                for (i, texel) in data[..count as usize * stride as usize]
                    .chunks_exact(stride as usize)
                    .enumerate()
                {
                    let dx = (left + i as u32 % width) as f64 - x as f64;
                    let dy = (top + i as u32 / width) as f64 - y as f64;
                    if perceptual && dx * dx + dy * dy > (request.area.width() as f64 * 0.5).powi(2) {
                        continue;
                    }
                    weight += 1.;
                    let color: [f32; 4] = std::array::from_fn(|c| {
                        f32::from_ne_bytes(texel[c * 4..c * 4 + 4].try_into().unwrap())
                    });
                    if color[3] > 0. {
                        let alpha = color[3] as f64;
                        if perceptual {
                            let rgb = [color[0], color[1], color[2]].map(|v| v as f64 / alpha);
                            let lab = layer_core::color::oklab::to_lab(layer_core::color::rgb::apply(to_srgb, rgb));
                            for c in 0..3 { sum[c] += lab[c] * alpha; }
                            sum[3] += alpha;
                        } else {
                            for c in 0..4 { sum[c] += color[c] as f64; }
                        }
                    }
                }
                let rgba = if sum[3] > 0. {
                    let mut rgb = [sum[0], sum[1], sum[2]].map(|v| v / sum[3]);
                    if perceptual {
                        rgb = layer_core::color::rgb::apply(from_srgb, layer_core::color::oklab::from_lab(rgb));
                    }
                    [rgb[0] as f32, rgb[1] as f32, rgb[2] as f32, (sum[3] / weight) as f32]
                } else {
                    [0.; 4]
                };
                Ok(ColorSample { request_id, rgba, layer: None })
            },
            move |result| {
                let _ = tx.send(result);
            },
        );
        self.color_sampler.rx = Some(rx);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_cold_offscreen_source_sample_waits_for_the_shared_decode_queue() {
        let extent=[513;2];let mut artwork=layer_core::Artwork::new(extent).unwrap();
        let (_,target)=crate::test_support::add_paint(&mut artwork,"source",extent);
        let SourceTarget::Paint(handle)=target else {unreachable!()};
        artwork.paint.get_mut(handle).unwrap().base=Some(layer_core::authored::PaintBase::new(layer_core::color::source::rgba8_source(extent,|_,_|[255,0,0,255]).into()));
        let document=layer_core::Document::from_artwork(artwork).unwrap();
        let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        r.ensure_document_metadata(extent,document.scene()).unwrap();
        r.artwork_frame=Some(Arc::new(artwork::Frame::new(crate::test_support::packet(document.scene(),extent),document.scene().snapshot().context)));
        assert!(r.start_color_sample(ColorSampleRequest {request_id:9,source:ColorSampleSource::Source(target),position:[400;2],area:layer_render::ColorSampleArea::Average5}).unwrap());
        assert!(r.color_sampler.waiting.is_some());assert!(r.paint_layers[0].pages.is_empty());
        let deadline=std::time::Instant::now()+Duration::from_secs(10);
        loop {
            if let Some(sample)=r.poll_color_sample() {let sample=sample.unwrap();assert_eq!(sample.request_id,9);assert_eq!(sample.rgba,[1.,0.,0.,1.]);break;}
            assert!(std::time::Instant::now()<deadline);std::thread::sleep(Duration::from_millis(1));
        }
        assert!(r.paint_layers[0].pages.is_empty());assert!(!r.color_sample_pending());
    }
    #[test]
    fn a_color_sample_reaches_a_host_that_reads_frame_demand_twice_per_tick() {
        use layer_render::{CanvasRenderer, FrameDemand};
        let extent=[256;2];
        let doc=crate::layer_tests::placement::paint_document(extent,"sampled");
        let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let frame=crate::test_support::packet(doc.scene(),extent);
        crate::test_support::submit_settled(&mut r,frame);
        let (signal,woken)=std::sync::mpsc::channel();
        r.set_preparation_wake(Arc::new(move||{let _=signal.send(());}));
        let idle=FramePacket {composite_all:false,..frame};
        let render=|r:&mut WgpuRasterizer| {
            r.poll_pending(idle.view).unwrap();
            if r.can_submit() && let std::task::Poll::Ready(result)=r.submit_when_ready(idle,None) {result.unwrap();}
            r.take_color_sample().map(Result::unwrap)
        };
        let deadline=std::time::Instant::now()+Duration::from_secs(20);
        let tick=|r:&mut WgpuRasterizer,demand:FrameDemand|->Option<layer_render::ColorSample> {
            let remaining=deadline.saturating_duration_since(std::time::Instant::now());
            assert!(!remaining.is_zero(),"the host must reach the colour sample, not wait on {:?}",r.outstanding_terms());
            match demand {
                FrameDemand::Wait=>{assert!(woken.recv_timeout(remaining).is_ok(),"the renderer stopped asking for frames before the colour sample was taken, while {:?} were outstanding",r.outstanding_terms());return None;},
                FrameDemand::WaitUntil(at)=>std::thread::sleep(at.saturating_duration_since(std::time::Instant::now())),
                _=>{},
            }
            render(r)
        };
        loop {
            let demand=r.next_frame();
            if demand==FrameDemand::Wait {break;}
            tick(&mut r,demand);
        }
        assert!(r.request_color_sample(ColorSampleRequest {request_id:5,source:ColorSampleSource::Composite,position:[64;2],area:layer_render::ColorSampleArea::Average5}).unwrap());
        let sample=loop {
            let _screen_check=r.next_frame();
            let demand=r.next_frame();
            if let Some(sample)=tick(&mut r,demand) {break sample;}
        };
        assert_eq!(sample.request_id,5);
    }

    #[test]
    fn top_layer_pick_respects_order_masks_groups_locks_paper_and_alpha_threshold() {
        use layer_core::{PortableId, authored::{Occurrence, OccurrenceContent}};
        let extent = [128, 128];
        let base_doc = layer_core::Document::new(
            PortableId::random(),
            extent[0],
            extent[1],
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        let paper = base_doc.bottom_paper().unwrap();
        let mut artwork = base_doc.artwork;
        let make_paint = |artwork: &mut layer_core::Artwork, name: &str, f: fn(u32, u32) -> [u8; 4]| {
            let (occ, target) = crate::test_support::add_paint(artwork, name, extent);
            let SourceTarget::Paint(handle) = target else { unreachable!() };
            artwork.paint.get_mut(handle).unwrap().base =
                Some(layer_core::authored::PaintBase::new(layer_core::color::source::rgba8_source(extent, f).into()));
            occ
        };
        let faint = make_paint(&mut artwork, "Faint", |x, _| if x < 64 { [255, 0, 0, 10] } else { [0; 4] });
        let locked_top = make_paint(&mut artwork, "LockedTop", |x, y| if x < 64 && y < 64 { [0, 255, 0, 255] } else { [0; 4] });
        artwork.occurrences.get_mut(locked_top).unwrap().locked = true;
        let masked = make_paint(&mut artwork, "Masked", |_, _| [0, 0, 255, 255]);
        let mut mask = layer_core::CoverageSnapshot::reveal_all(artwork.coverage.next_handle(), extent, [0; 2]);
        let descriptor = artwork.compositions.get(artwork.root).unwrap().color.coverage_descriptor();
        let mut mask_bytes = vec![255u8; descriptor.byte_len([PAGE_SIZE; 2]).unwrap()];
        for y in 0..64usize {
            for x in 64..128usize { mask_bytes[y * PAGE_SIZE as usize + x] = 0; }
        }
        let mask_data = Arc::new(layer_core::raster::RasterData {
            tiles: [(layer_core::raster::TileKey { plane: layer_core::raster::RasterPlane::Mask, coordinate: [0; 2] },
                layer_core::raster::RasterTile::backed(layer_core::raster::TileBlob::encode(descriptor, &mask_bytes).unwrap()))].into(),
            ..Default::default()
        });
        mask.source.raster = layer_core::raster::RasterRevision::backed((*mask_data).clone());
        artwork.coverage.insert(PortableId::random(), mask.source).unwrap();
        artwork.occurrences.get_mut(masked).unwrap().mask = Some(mask.use_);
        let nested = make_paint(&mut artwork, "Nested", |x, y| if x >= 64 && y < 64 { [255, 255, 0, 255] } else { [0; 4] });
        let group_stack = artwork.stacks.insert(PortableId::random(), layer_core::authored::Stack { entries: vec![nested] }).unwrap();
        let group = artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Stack(group_stack), "Group")).unwrap();
        let root = artwork.compositions.get(artwork.root).unwrap().result;
        artwork.stacks.get_mut(root).unwrap().entries = vec![faint, locked_top, masked, group, paper];
        let mut doc = layer_core::Document::from_artwork(artwork).unwrap();
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let frame = crate::test_support::packet(doc.scene(), extent);
        crate::test_support::submit_settled(&mut r, frame);
        let pick = |r: &mut WgpuRasterizer, position: [u32; 2], id: u64| {
            crate::test_support::color_sample(r, ColorSampleRequest {
                request_id: id, source: ColorSampleSource::TopLayer, position, area: layer_render::ColorSampleArea::Point,
            }).layer
        };
        assert_eq!(pick(&mut r, [16, 16], 1), Some(locked_top));
        assert_eq!(pick(&mut r, [80, 16], 2), Some(nested));
        assert_eq!(pick(&mut r, [80, 96], 3), Some(masked));
        assert_eq!(pick(&mut r, [16, 96], 4), Some(masked));
        doc.artwork.occurrences.get_mut(masked).unwrap().visible = false;
        let doc = layer_core::Document::from_artwork(doc.artwork).unwrap();
        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc.scene(), extent));
        assert_eq!(pick(&mut r, [80, 96], 5), None);
    }
}
