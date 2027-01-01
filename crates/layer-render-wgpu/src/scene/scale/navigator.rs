use super::*;

#[cfg(test)]
std::thread_local! {
    static RENDER_GRAPHS:std::cell::Cell<u64>=const {std::cell::Cell::new(0)};
}

pub(crate) struct Navigator {
    cache: Option<Box<Cache>>,
    refreshed: f32,
    pub revision: u64,
    contact: Option<u64>,
    stale: bool,
    visible: bool,
    force_refresh: bool,
}

impl Default for Navigator {
    fn default() -> Self {
        Self { cache: None, refreshed: 0., revision: 0, contact: None, stale: false, visible: true, force_refresh: false }
    }
}

impl Navigator {
    pub(crate) fn is_visible(&self) -> bool { self.visible }
    pub(crate) fn set_visible(&mut self, visible: bool) -> bool {
        if self.visible == visible { return false; }
        self.visible = visible;
        self.stale = true;
        if visible {
            self.force_refresh = true;
        } else {
            self.release();
        }
        true
    }
    pub fn pending(&self) -> bool {
        self.visible && (self.stale || self.cache.as_ref().is_some_and(|cache| !cache.presented_displays_expected()
            || cache.submission_valid.as_ref().is_some_and(|valid|!valid.load(std::sync::atomic::Ordering::Acquire))))
    }
    fn held(&self,r:&WgpuRasterizer)->bool {self.view().is_some() && self.cache.as_ref().is_some_and(|cache|cache.held(r))}
    fn behind_contact(&self,display:&Cache)->bool {self.view().is_some() && !self.follows(display) && display.contact_is_live()}
    fn inheritable(&self,r:&WgpuRasterizer,cache:&Cache)->bool {
        cache.has_window() && r.scale_display.as_ref().into_iter()
            .flat_map(|display|std::iter::once(display).chain(display.overview.as_deref()))
            .any(|window|window.current_window(cache,pages::Accuracy::Display).is_some())
    }
    pub(crate) fn outstanding(&self,r:&WgpuRasterizer)->Option<crate::frame_demand::Outstanding> {
        if !self.visible || self.held(r) || !self.pending() || r.scale_display.as_ref().is_some_and(|display|self.behind_contact(display)) || self.awaits_producer(r) {return None;}
        let Some(cache)=self.cache.as_ref() else {
            return r.scale_display.is_some().then_some(crate::frame_demand::Outstanding::Runnable);
        };
        let demand=cache.cells_demand(r,false).or_else(||cache.residual_demand(r,false));
        if demand==Some(crate::frame_demand::Outstanding::Runnable) || self.inheritable(r,cache) {
            Some(crate::frame_demand::Outstanding::Runnable)
        } else {
            demand
        }
    }
    fn awaits_producer(&self,r:&WgpuRasterizer)->bool {
        self.cache.as_ref().is_some_and(|cache|r.scale_display.as_ref().into_iter().flat_map(|display|std::iter::once(display).chain(display.overview.as_deref())).any(|window|window.produces_for(cache)))
    }
    pub fn view(&self) -> Option<&wgpu::TextureView> {
        self.cache.as_ref().filter(|c| c.submission_valid.as_ref()
            .is_none_or(|v| v.load(std::sync::atomic::Ordering::Acquire)))
            .and_then(|c| c.pixels.committed_root()).map(pages::CommittedImage::view)
    }
    pub(crate) fn content_revision(&self)->Option<(u64,u64)> {
        let cache=self.cache.as_ref().filter(|cache|!self.stale && self.view().is_some() && cache.presented_displays_expected())?;
        let store=cache.pages.lock().unwrap();let scene=store.expected()?.scene();
        Some((scene.owner(),scene.revision()))
    }
    pub fn scale(&self) -> f32 { self.cache.as_ref().map_or(1., |c| display_mips::doc_per_texel(c.plan.level)) }
    pub fn storage_bytes(&self) -> u64 { self.cache.as_deref().map_or(0, Cache::window_bytes) }
    pub(crate) fn release(&mut self) { self.cache = None; self.contact = None; }

    pub(in crate::scene) fn prepare(&mut self,r:&WgpuRasterizer,packet:FramePacket<'_>,scene:&Scene,pages:Pages,reset:bool)->Result<(),GpuRasterError> {
        if !self.visible {
            self.stale = true;
            return Ok(());
        }
        #[cfg(test)] crate::test_support::PassCounts {navigator_checks:1,..Default::default()}.record();
        self.contact=None;self.stale=false;
        let plan=display_mips::Plan::new(packet.document_extent)?;
        if reset || self.cache.as_ref().is_none_or(|cache|cache.plan!=plan) {
            let window=self.cache.as_ref().map(|cache|cache.window);
            self.cache=Some(Box::new(Cache::new(r,Request {plan,evaluation:Evaluation::Display},packet.scene.order().len())));
            if let Some(window)=window {self.cache.as_mut().unwrap().window=window;}
        }
        let cache=self.cache.as_mut().unwrap();
        cache.pages=pages;
        cache.prepare_graph(r,packet,scene)
    }
    #[cfg(test)]
    fn inherited(&self)->Option<&pages::Inherited> {self.cache.as_ref()?.pixels.inherited()}
    #[cfg(test)]
    fn clear_inherited(&mut self) {if let Some(cache)=&mut self.cache {cache.pixels.clear_inherited();}}
    fn inherited_since(&self)->Option<u64> {
        let cache=self.cache.as_ref()?;
        let earlier=cache.pixels.inherited()?;
        let valid=cache.submission_valid.as_ref().is_none_or(|valid|valid.load(std::sync::atomic::Ordering::Acquire));
        let root=cache.pixels.committed_root()?;
        let matches=valid
            && root.image().texture.format()==cache.precision.format()
            && root.submission().same(&earlier.submission);
        matches.then_some(earlier.taken)
    }
    pub(crate) fn cache(&self)->Option<&Cache> {self.cache.as_deref()}
    pub(in crate::scene) fn follows(&self,display:&Cache)->bool {self.contact.is_some() && self.contact==display.contact_id()}
    pub(super) fn append_wanted_work(&self,display:&Cache,r:&WgpuRasterizer,packet:FramePacket<'_>,scene:&Scene,windows:&mut Vec<pages::Interest>) {
        if !self.visible || self.held(r) || !self.pending() || self.behind_contact(display) { return; }
        let Some(cache)=&self.cache else { return; };
        if std::iter::once(display).chain(display.overview.as_deref()).any(|window|window.produces_for(cache)) { return; }
        cache.append_wanted_work(r,packet,scene,false,windows);
    }

    pub fn refresh(&mut self, r: &mut WgpuRasterizer, packet: FramePacket<'_>, changed: bool,
        encoder: &mut crate::submission::CommandEncoder, budget: &mut WorkBudget,
    ) -> Result<(), GpuRasterError> {
        if !self.visible {
            self.stale = true;
            return Ok(());
        }
        crate::performance_trace::counter(c"Capy Navigator age us", ((packet.time_seconds - self.refreshed).max(0.) * 1e6) as u64);
        crate::performance_trace::counter(c"Capy Navigator pending", u64::from(self.pending()));
        crate::performance_trace::counter(c"Capy Navigator bytes", self.storage_bytes());
        let Some(display) = r.scale_display.as_ref() else { return Ok(()); };
        let followed=self.cache.as_ref().zip(display.contact_id()).and_then(|(cache,contact)|display.contact_window(contact,cache).map(|source|(source,contact)));
        let follows=followed.is_some();
        let behind=!follows && display.contact_is_live();
        let deferred=self.held(r) || (!self.force_refresh && changed && self.view().is_some() && packet.time_seconds>=self.refreshed && packet.time_seconds-self.refreshed<0.05);
        let mut candidate=None;
        let source=if let Some((source,contact))=followed {
            if deferred {
                self.stale=true;self.contact=Some(contact);return Ok(());
            }
            let since=self.inherited_since();
            let (taken,region)=r.scale_display.as_mut().unwrap().take_window_changes(&source,since);
            if region.is_empty() && self.cache.as_ref().is_some_and(|cache|cache.presented_matches_expected()) {
                if let Some(earlier)=self.cache.as_mut().and_then(|cache|cache.pixels.inherited_mut()) {earlier.taken=taken;}
                self.contact=Some(contact);self.stale=false;self.force_refresh=false;return Ok(());
            }
            candidate=Some(taken);
            Some((source,Some(contact),region))
        } else if behind && self.view().is_some() {
            self.contact=None;
            if let Some(cache)=&mut self.cache {cache.pixels.clear_inherited();}
            self.stale=true;return Ok(());
        } else {
            let pages=display.pages.clone();
            self.prepare(r,packet,r.scene.as_ref().unwrap(),pages,false)?;
            let cache=self.cache.as_mut().unwrap();
            let matches=cache.presented_displays_expected();
            let valid=cache.submission_valid.as_ref().is_none_or(|valid|valid.load(std::sync::atomic::Ordering::Acquire));
            if matches && valid { self.force_refresh = false; return Ok(()); }
            if deferred { return Ok(()); }
            let cache=self.cache.as_ref().unwrap();
            let selected=r.scale_display.as_ref().into_iter().flat_map(|display|std::iter::once(display).chain(display.overview.as_deref()))
                .filter_map(|window|window.current_window(cache,pages::Accuracy::Display).map(|source|(source,window.contact_id()))).max_by_key(|(source,_)|source.level());
            match selected {
                Some((source,contact))=>{
                    let since=self.inherited_since();
                    let (taken,region)=r.scale_display.as_mut().unwrap().take_window_changes(&source,since);
                    candidate=Some(taken);
                    Some((source,contact,region))
                },
                None if self.awaits_producer(r)=>{self.stale=true;return Ok(());},
                None=>None,
            }
        };
        let contact=source.as_ref().and_then(|(source,contact,_)|contact.filter(|_|source.current()));
        let cache = self.cache.as_mut().unwrap();
        if source.as_ref().is_some_and(|(_,_,region)|region.is_empty()) {
            let (source,_,_)=source.unwrap();
            cache.release_streaming();
            cache.commit_inherited(encoder.submission(),source);
            if !follows && !cache.presented_displays_expected() {return Ok(());}
            self.contact=contact;
            if let Some(taken)=candidate {cache.pixels.set_inherited(Some(pages::Inherited {submission:encoder.submission(),taken}));}
            self.stale=behind;
            self.force_refresh = false;
            return Ok(());
        }
        let write = crate::submission::CacheWrite::new();
        let mut scene = r.scene.take().unwrap();
        let scene_write = scene.begin_write(r,encoder)?;
        let mut commands = scene.scale_commands.take().unwrap_or_else(|| RegionRecords::charged(r, &scene.tiers.gpu));
        commands.begin();
        let _trace = crate::performance_trace::Span::new(c"capy.navigator_refresh");
        r.telemetry.phase_begin(13, &r.device, &r.queue, encoder);
        let result=(|| {
            if let Some((source,_,region))=source {
                cache.release_streaming();
                Ok(cache.inherit(&scene,r,encoder,&mut commands,source,region)?.area())
            }else {
                #[cfg(test)]
                RENDER_GRAPHS.with(|count|count.set(count.get()+1));
                let written=cache.render_graph(&mut scene,r,packet,&mut Encoding {encoder,commands:&mut commands, retained:0, budget},Destination::Navigator)?;
                let [_,_,width,height]=display_mips::texel_rect(written.window_local(cache.plan.bounds),cache.plan.level);
                Ok(u64::from(width)*u64::from(height))
            }
        })();
        r.telemetry.phase_end(13, encoder);
        scene.scale_commands = Some(commands);
        r.scene = Some(scene);
        let texels=match result {
            Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_)|GpuRasterError::NotPublished|GpuRasterError::SourceWorkingSetExceeded)=> {
                scene_write.track(encoder);
                return Ok(());
            },
            result=>result?,
        };
        if !follows && !cache.presented_displays_expected() {
            scene_write.track(encoder);
            return Ok(());
        }
        cache.submission_valid = Some(write.validity());
        self.contact=contact;
        if let Some(taken)=candidate {cache.pixels.set_inherited(Some(pages::Inherited {submission:encoder.submission(),taken}));}
        write.track(encoder);
        scene_write.track(encoder);
        self.refreshed = packet.time_seconds;self.stale=behind;self.force_refresh=false;
        self.revision = self.revision.wrapping_add(1);
        crate::performance_trace::counter(c"Capy Navigator refreshes", self.revision);
        crate::performance_trace::counter(c"Capy Navigator pixels", texels);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{float_pixels, packet, submit_settled};
    use layer_core::{Affine, Document, ImageTransform, Point};

    fn document() -> Document {
        let mut doc = Document::new(layer_core::authored::PortableId::random(), 1025, 513, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        let SourceTarget::Paint(paint) = doc.working.target.unwrap() else { unreachable!() };
        doc.artwork.paint.get_mut(paint).unwrap().base = Some(layer_core::authored::PaintBase::new((layer_core::color::source::rgba8_source([1025, 513], |x, y|
            [(x / 5) as u8, (y / 3) as u8, 40, 255])).into()));
        doc
    }
    fn pixels(r: &WgpuRasterizer) -> Vec<[f32; 4]> {
        float_pixels(r, r.navigator.cache.as_ref().unwrap().texture())
    }
    fn assert_same_picture(r: &WgpuRasterizer, actual: &[[f32; 4]], expected: &[[f32; 4]]) {
        assert_eq!(actual.len(),expected.len());
        let width=r.navigator.cache.as_ref().unwrap().plan.size[0];
        let mut worst=(0u32,[0u32;2],0usize,0f32,0f32);
        for (index,(actual,expected)) in actual.iter().zip(expected).enumerate() {
            for (channel,(&actual,&expected)) in actual.iter().zip(expected).enumerate() {
                assert!(actual.is_finite() && expected.is_finite(),"nonfinite Navigator comparison: pixel={index}, channel={channel}, actual={actual}, expected={expected}");
                let ordered=|value:f32| {let bits=value.to_bits();if bits&0x8000_0000!=0 {!bits}else {bits|0x8000_0000}};
                let distance=if actual==expected {0}else {ordered(actual).abs_diff(ordered(expected))};
                if distance>worst.0 {worst=(distance,[index as u32%width,index as u32/width],channel,actual,expected);}
            }
        }
        assert!(worst.0<=1,"repeated Navigator picture exceeds one stored-format ULP: worst(ulp,xy,channel,actual,expected)={worst:?}");
    }
    fn pose(r: &mut WgpuRasterizer, doc: &Document, x: f32) {
        r.set_transform_preview(Some(&layer_render::TransformPreview::single(
            1, true, doc.working.target.unwrap(), None,
            ImageTransform::affine(Affine::translation(Point { x, y: 0. })),
        ))).unwrap();
    }

    #[test]
    fn navigator_coalesces_poses_and_flushes_without_further_input() {
        let doc = document();
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut frame = packet(doc.scene(), doc.composition().size);
        frame.composite_all = false;
        frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
        submit_settled(&mut r, frame);
        let original = pixels(&r);
        let revision = r.navigator.revision;
        for step in 1..=4 {
            pose(&mut r, &doc, step as f32 * 20.);
            frame.time_seconds = step as f32 * 0.01;
            crate::test_support::submit_ready(&mut r, frame).unwrap();
            assert_eq!(r.navigator.revision, revision);
            assert!(r.navigator.pending() && r.next_frame()==layer_render::FrameDemand::Work);
        }
        assert_eq!(pixels(&r), original);
        frame.time_seconds = 0.06;
        pose(&mut r, &doc, 100.);
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        assert_eq!(r.navigator.revision, revision + 1);
        assert_ne!(pixels(&r), original);
        assert!(!r.navigator.pending());
        frame.time_seconds = 0.07;
        pose(&mut r, &doc, 120.);
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        assert!(r.next_frame()==layer_render::FrameDemand::Work);
        frame.time_seconds = 0.071;
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        assert_eq!(r.navigator.revision, revision + 2);
        assert!(!r.navigator.pending());
        let settled = pixels(&r);
        for step in 1..=3 {
            frame.time_seconds += 0.1;
            frame.view.document_to_surface[4] = step as f32 * -80.;
            crate::test_support::submit_ready(&mut r, frame).unwrap();
            assert_eq!(r.navigator.revision, revision + 2);
            assert_eq!(pixels(&r), settled);
        }
        for step in 1..=20 {
            frame.time_seconds += 0.06;
            pose(&mut r, &doc, 120. + step as f32);
            crate::test_support::submit_ready(&mut r, frame).unwrap();
            assert_eq!(r.navigator.revision, revision + 2 + step);
        }
        r.prepare_moving_pixels(Vec::new());
        r.set_transform_preview(None).unwrap();
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        submit_settled(&mut r, frame);
        assert_same_picture(&r, &pixels(&r), &original);
    }

    #[test]
    fn navigator_history_and_blending_refresh_before_native_refinement() {
        let doc = document();
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut frame = packet(doc.scene(), doc.composition().size);
        frame.composite_all = false;
        frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
        submit_settled(&mut r, frame);
        let original = pixels(&r);
        let original_format=r.navigator.cache.as_ref().unwrap().texture().format();
        let mut edited = doc.clone();
        edited.artwork.occurrences.get_mut(doc.working.occurrence.unwrap()).unwrap().opacity = 0.3;
        let mut alternate = None;
        for (step, document) in [&edited, &doc, &edited, &doc].into_iter().enumerate() {
            frame.time_seconds += 0.01;
            let edit = FramePacket { scene: document.scene(), ..frame };
            let previous = pixels(&r);
            r.submit(edit).unwrap();
            assert!(r.navigator.pending());
            r.background_ready = Arc::new(std::sync::atomic::AtomicBool::new(false));
            r.submit(edit).unwrap();
            assert!(pixels(&r) != previous, "logical edits must reach Navigator while native refinement is held");
            r.background_ready.store(true, std::sync::atomic::Ordering::Release);
            submit_settled(&mut r, edit);
            assert!(!r.navigator.pending());
            let actual = pixels(&r);
            if step == 0 { assert_ne!(actual, original); alternate = Some((actual,r.navigator.cache.as_ref().unwrap().texture().format())); }
            else {
                let (expected,expected_format)=if step%2==0 {alternate.clone().unwrap()}else {(original.clone(),original_format)};
                let format=r.navigator.cache.as_ref().unwrap().texture().format();
                assert_eq!((format,expected_format),(wgpu::TextureFormat::Rgba16Float,wgpu::TextureFormat::Rgba16Float));
                assert_same_picture(&r,&actual,&expected);
            }
        }
        frame.blend_space = layer_core::BlendSpace::Perceptual;
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        submit_settled(&mut r, frame);
        assert!(!r.navigator.pending());
        assert_ne!(pixels(&r), original);
    }

    #[test]
    fn navigator_tracks_temporary_brush_tails_and_their_removal() {
        let doc = document();
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut frame = packet(doc.scene(), doc.composition().size);
        frame.composite_all = false;
        frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
        submit_settled(&mut r, frame);
        let original = pixels(&r);
        let mut dab = crate::tests::test_dab([100., 100.], [0.9, 0.02, 0.1, 1.], 1.);
        dab.radii = [45.; 2];
        for (time, x) in [(0.01, 100.), (0.03, 150.), (0.06, 200.)] {
            dab.center.x = x;
            let batch = DabBatch { kind: DabBatchKind::Preview, ..crate::test_support::dab_batch(
                doc.working.target.unwrap(), crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen), dab.bounds()) };
            frame.time_seconds = time;
            crate::test_support::submit_ready(&mut r, FramePacket { dabs: &[dab], dab_batches: &[batch], ..frame }).unwrap();
        }
        assert_ne!(pixels(&r), original);
        frame.time_seconds = 0.07;
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        assert!(r.navigator.pending());
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        submit_settled(&mut r, frame);
        assert!(!r.navigator.pending());
        assert_same_picture(&r, &pixels(&r), &original);
    }

    #[test]
    fn w1_a_contact_stroke_holds_the_standalone_navigator_until_the_contact_ends() {
        let doc = document();
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut frame = packet(doc.scene(), doc.composition().size);
        frame.composite_all = false;
        frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
        submit_settled(&mut r, frame);
        let extent = [64; 2];
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut presenter = crate::ViewportPresenter::for_overview_surface(&r, format, crate::SdrSurfaceColor::Srgb).unwrap();
        presenter.set_overviews(&r, &[crate::OverviewPlacement { bounds: [0., 0., 64., 64.], clip: None,
            work_area: [[0., 0.], [64., 0.], [64., 64.], [0., 64.]], outline_linear: [1.; 3], scale: 1., opacity: 1. }]);
        pollster::block_on(presenter.prepare(&r)).unwrap();
        let (_texture, target) = crate::create_target(r.device(), extent, format, "W1 Navigator");
        presenter.present_overviews(&r, &target, extent).unwrap();
        let revision = r.navigator.revision;
        let mut dab = crate::tests::test_dab([100., 100.], [0.9, 0.02, 0.1, 1.], 1.);
        dab.radii = [20.; 2];
        let batch = |start, end, dab: &crate::Dab| DabBatch { stroke_start: start, stroke_end: end, ..crate::test_support::dab_batch(
            doc.working.target.unwrap(), crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen), dab.bounds()) };
        for step in 1..=30u8 {
            dab.center.x = 100. + f32::from(step) * 20.;
            frame.time_seconds = f32::from(step) / 60.;
            crate::test_support::submit_ready(&mut r, FramePacket { dabs: &[dab], dab_batches: &[batch(step == 1, false, &dab)], ..frame }).unwrap();
            assert!(r.follows_contact());
            assert!(!presenter.needs_overview_present(&r, extent), "step {step} republished the Navigator during the contact");
        }
        assert!(r.navigator.revision > revision);
        frame.time_seconds = 31. / 60.;
        crate::test_support::submit_ready(&mut r, FramePacket { dabs: &[dab], dab_batches: &[batch(false, true, &dab)], ..frame }).unwrap();
        submit_settled(&mut r, frame);
        assert!(!r.follows_contact());
        assert!(presenter.needs_overview_present(&r, extent));
    }

    #[test]
    fn a_contact_stroke_at_sixty_hertz_republishes_the_navigator_at_most_every_fifty_milliseconds() {
        let doc = document();
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut frame = packet(doc.scene(), doc.composition().size);
        frame.composite_all = false;
        frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
        submit_settled(&mut r, frame);
        let revision = r.navigator.revision;
        let mut dab = crate::tests::test_dab([100., 100.], [0.9, 0.02, 0.1, 1.], 1.);
        dab.radii = [20.; 2];
        for step in 1..=30u8 {
            dab.center.x = 100. + f32::from(step) * 20.;
            let batch = DabBatch { stroke_start: step == 1, stroke_end: false, ..crate::test_support::dab_batch(
                doc.working.target.unwrap(), crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen), dab.bounds()) };
            frame.time_seconds = f32::from(step) / 60.;
            crate::test_support::submit_ready(&mut r, FramePacket { dabs: &[dab], dab_batches: &[batch], ..frame }).unwrap();
        }
        let published = r.navigator.revision - revision;
        assert!((1..=10).contains(&published), "half a second of painting republished the Navigator {published} times");
    }

    #[test]
    fn hidden_navigator_skips_work_and_wakes_then_refreshes_on_first_show() {
        let doc = document();
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        layer_render::CanvasRenderer::set_navigator_visible(&mut r, false);
        let mut frame = packet(doc.scene(), doc.composition().size);
        frame.composite_all = false;
        frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
        let before = crate::test_support::PassCounts::snapshot();
        submit_settled(&mut r, frame);
        assert_eq!(crate::test_support::PassCounts::snapshot().delta(before).navigator_checks, 0);
        assert_eq!(r.navigator.revision, 0);
        assert!(r.navigator.view().is_none());
        assert!(!r.navigator.pending());
        assert!(r.navigator.outstanding(&r).is_none());
        assert_ne!(r.next_frame(), layer_render::FrameDemand::Work);

        let mut dab = crate::tests::test_dab([160., 160.], [0.9, 0.05, 0.1, 1.], 1.);
        dab.radii = [40.; 2];
        let batch = DabBatch { stroke_start: true, stroke_end: true, ..crate::test_support::dab_batch(
            doc.working.target.unwrap(), crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen), dab.bounds()) };
        frame.time_seconds = 0.5;
        crate::test_support::submit_ready(&mut r, FramePacket { dabs: &[dab], dab_batches: &[batch], ..frame }).unwrap();
        assert_eq!(r.navigator.revision, 0);
        assert!(r.navigator.view().is_none());
        assert!(!r.navigator.pending());
        assert!(r.navigator.outstanding(&r).is_none());

        layer_render::CanvasRenderer::set_navigator_visible(&mut r, true);
        assert!(r.navigator.pending());
        assert!(r.navigator.outstanding(&r).is_some());
        assert_eq!(r.next_frame(), layer_render::FrameDemand::Work);
        submit_settled(&mut r, frame);
        assert!(r.navigator.revision > 0);
        assert!(r.navigator.view().is_some());
        assert!(layer_render::CanvasRenderer::showing_navigator(&r));
        assert!(!r.navigator.pending());

        layer_render::CanvasRenderer::set_navigator_visible(&mut r, false);
        assert!(r.navigator.view().is_none());
        assert!(!layer_render::CanvasRenderer::showing_navigator(&r));
        assert!(!r.navigator.pending());

        let before_edit = {
            layer_render::CanvasRenderer::set_navigator_visible(&mut r, true);
            submit_settled(&mut r, frame);
            let snapshot = pixels(&r);
            layer_render::CanvasRenderer::set_navigator_visible(&mut r, false);
            snapshot
        };
        let mut green = crate::tests::test_dab([320., 220.], [0.05, 0.9, 0.1, 1.], 1.);
        green.radii = [90.; 2];
        let green_batch = DabBatch { stroke_id: layer_core::StrokeId(2), stroke_start: true, stroke_end: true, ..crate::test_support::dab_batch(
            doc.working.target.unwrap(), crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen), green.bounds()) };
        frame.time_seconds = 1.0;
        crate::test_support::submit_ready(&mut r, FramePacket { dabs: &[green], dab_batches: &[green_batch], ..frame }).unwrap();
        submit_settled(&mut r, frame);
        assert!(r.navigator.view().is_none());
        assert!(!layer_render::CanvasRenderer::showing_navigator(&r));

        layer_render::CanvasRenderer::set_navigator_visible(&mut r, true);
        assert!(r.navigator.view().is_none());
        assert!(!layer_render::CanvasRenderer::showing_navigator(&r));
        assert_eq!(r.next_frame(), layer_render::FrameDemand::Work);
        submit_settled(&mut r, frame);
        assert!(layer_render::CanvasRenderer::showing_navigator(&r));
        assert_ne!(pixels(&r), before_edit);
    }

    #[test]
    fn an_animated_effect_at_sixty_hertz_republishes_the_navigator_at_most_every_fifty_milliseconds() {
        let mut doc = document();
        let mut grain = layer_core::EffectInstance::new(layer_core::bundled_effect_catalog().get("film_grain").unwrap().program());
        grain.set("animate", layer_core::EffectValue::Toggle(true)).unwrap();
        let grain = super::super::tests::effect_occurrence(&mut doc, grain, "Grain");
        super::super::tests::insert_occurrence(&mut doc, grain, 0);
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut frame = packet(doc.scene(), doc.composition().size);
        frame.composite_all = false;
        frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
        submit_settled(&mut r, frame);
        let revision = r.navigator.revision;
        for step in 1..=30u8 {
            frame.time_seconds = f32::from(step) / 60.;
            crate::test_support::submit_ready(&mut r, frame).unwrap();
        }
        let published = r.navigator.revision - revision;
        assert!((1..=10).contains(&published), "half a second of animation republished the Navigator {published} times");
    }

    #[test]
    fn navigator_refreshes_current_contact_pages_without_replanning() {
        let doc = document();
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut frame = packet(doc.scene(), doc.composition().size);
        frame.composite_all = false;
        frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
        submit_settled(&mut r, frame);
        let original = pixels(&r);
        let mut dab = crate::tests::test_dab([100., 100.], [0.9, 0.02, 0.1, 1.], 1.);
        dab.radii = [45.; 2];
        for (time, x) in [(0.01, 100.), (0.03, 150.), (0.06, 200.)] {
            dab.center.x = x;
            let batch = DabBatch { kind: DabBatchKind::Preview, ..crate::test_support::dab_batch(
                doc.working.target.unwrap(), crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen), dab.bounds()) };
            frame.time_seconds = time;
            let renders=RENDER_GRAPHS.with(std::cell::Cell::get);
            crate::test_support::submit_ready(&mut r, FramePacket { dabs: &[dab], dab_batches: &[batch], ..frame }).unwrap();
            assert_eq!(RENDER_GRAPHS.with(std::cell::Cell::get),renders,
                "dab-carrying frame at {time}s must not render the Navigator graph");
        }
        assert_ne!(pixels(&r), original,"Navigator must refresh during the contact by 0.06s");
        assert!(!r.navigator.pending(),"the timer publication must be current during contact");
    }

    #[test]
    fn a_navigator_coarser_than_the_view_shows_the_stroke_during_contact() {
        let doc = document();
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut frame = packet(doc.scene(), doc.composition().size);
        frame.composite_all = false;
        frame.view.document_to_surface = [0.5, 0., 0., 0.5, 0., 0.];
        submit_settled(&mut r, frame);
        assert!(r.navigator.cache.as_ref().unwrap().plan.level>r.scale_display.as_ref().unwrap().plan.level,"the Navigator is coarser than the view");
        let original = pixels(&r);
        let mut dab = crate::tests::test_dab([100., 100.], [0.9, 0.02, 0.1, 1.], 1.);
        dab.radii = [45.; 2];
        for (time, x) in [(0.01, 100.), (0.03, 150.), (0.06, 200.), (0.12, 250.)] {
            dab.center.x = x;
            let batch = DabBatch { kind: DabBatchKind::Preview, ..crate::test_support::dab_batch(
                doc.working.target.unwrap(), crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen), dab.bounds()) };
            frame.time_seconds = time;
            crate::test_support::submit_ready(&mut r, FramePacket { dabs: &[dab], dab_batches: &[batch], ..frame }).unwrap();
        }
        assert_ne!(pixels(&r), original,"the Navigator shows the stroke before pen-up");
        assert!(!r.navigator.pending(),"the contact publication is current");
    }

    #[test]
    fn navigator_keeps_its_picture_when_contact_projection_is_not_current() {
        let doc=document();let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut frame=packet(doc.scene(),doc.composition().size);frame.composite_all=false;
        frame.view.document_to_surface=[0.5,0.,0.,0.5,0.,0.];submit_settled(&mut r,frame);
        let original=pixels(&r);let revision=r.navigator.revision;
        let mut dab=crate::tests::test_dab([100.,100.],[0.9,0.02,0.1,1.],1.);dab.radii=[45.;2];
        let batch=DabBatch {kind:DabBatchKind::Preview,..crate::test_support::dab_batch(doc.working.target.unwrap(),
            crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen),dab.bounds())};
        frame.time_seconds=0.06;let renders=RENDER_GRAPHS.with(std::cell::Cell::get);
        crate::test_support::submit_ready(&mut r,FramePacket {dabs:&[dab],dab_batches:&[batch],..frame}).unwrap();
        assert_eq!(RENDER_GRAPHS.with(std::cell::Cell::get),renders,"a missing matching-level projection must not evaluate the graph during contact");
        assert!(r.navigator.view().is_some(),"the previous committed Navigator must remain presentable");
        if r.navigator.revision==revision {assert_eq!(pixels(&r),original,"an unpublishable projection must keep the previous picture");}
        else {assert!(!r.navigator.pending(),"a new publication must carry current matching-level witnesses");}
    }

    #[test]
    fn navigator_replacement_and_discarded_submission_never_publish_old_pixels() {
        let doc = document();
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let validation=r.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut frame = packet(doc.scene(), doc.composition().size);
        frame.composite_all = false;
        frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
        submit_settled(&mut r, frame);
        let original = pixels(&r);
        let mut discarded_doc=doc.clone();
        discarded_doc.artwork.occurrences.get_mut(doc.working.occurrence.unwrap()).unwrap().opacity=0.3;
        let discarded_frame=FramePacket {time_seconds:0.1,scene:discarded_doc.scene(),..frame};
        crate::scene::scale::tests::prepare_fixture_frame(&r,discarded_frame,r.scene.as_ref().unwrap());
        let mut navigator = std::mem::take(&mut r.navigator);
        navigator.prepare(&r,discarded_frame,r.scene.as_ref().unwrap(),r.scale_display.as_ref().unwrap().pages.clone(),false).unwrap();
        let revision=navigator.revision;
        let receipt;
        {
            let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
            let before=crate::test_support::PassCounts::snapshot();
            crate::test_support::query_ready(&mut r,&mut encoder,|r,encoder| {
                {let mut work=crate::test_support::work(false);navigator.refresh(r,discarded_frame,false,encoder,&mut work)?;}
                if navigator.revision==revision {Err(GpuRasterError::NotReady)}else {Ok(())}
            });
            receipt=encoder.submission();
            assert!(crate::test_support::PassCounts::snapshot().delta(before).total>0,"the discarded publication must encode real GPU work");
            assert!(navigator.revision>revision,"the authored change must create a new publication");
            let cache=navigator.cache.as_ref().unwrap();
            assert_eq!(crate::test_support::published_coverage(crate::test_support::coverage_hash(&cache.geometry)).unwrap().receipt,receipt.observation_id());
            assert!(!receipt.discarded());
        }
        assert!(receipt.discarded(),"the actual publication receipt must remain discarded");
        assert!(navigator.pending());
        assert!(navigator.view().is_none());
        r.navigator = navigator;
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        submit_settled(&mut r, frame);
        assert!(!r.navigator.pending());
        assert_same_picture(&r, &pixels(&r), &original);
        let mut replacement_doc = doc.clone();
        let SourceTarget::Paint(paint) = replacement_doc.working.target.unwrap() else { unreachable!() };
        replacement_doc.artwork.paint.get_mut(paint).unwrap().base = Some(layer_core::authored::PaintBase::new((layer_core::color::source::rgba8_source([1025, 513], |_, _| [0, 0, 255, 255])).into()));
        let replacement = FramePacket { reset_layers: true, scene: replacement_doc.scene(), ..frame };
        submit_settled(&mut r, replacement);
        let changed = pixels(&r);
        assert!(changed.iter().all(|c| c[0] == 0. && c[1] == 0. && c[2] > 0.99 && c[3] == 1.));
        let mut recovered = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        submit_settled(&mut recovered, replacement);
        assert_eq!(pixels(&recovered), changed);
        assert!(pollster::block_on(validation.pop()).is_none());
    }

    #[test]
    fn navigator_checks_selected_signatures_without_an_invalidation_hint() {
        let mut doc=freshness_document();let extent=doc.composition().size;
        let owner=doc.working.occurrence.unwrap();let SourceTarget::Paint(paint)=doc.working.target.unwrap() else {unreachable!()};
        doc.artwork.paint.get_mut(paint).unwrap().base=Some(layer_core::authored::PaintBase::new(
            layer_core::color::source::rgba8_source(extent,|_,_|[180,70,30,255]).into()));
        doc.artwork.occurrences.get_mut(owner).unwrap().opacity=0.5;
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let frame=FramePacket {blend_space:doc.composition().blend,composite_all:false,..packet(doc.scene(),extent)};
        submit_settled(&mut r,frame);let previous=pixels(&r);let revision=r.navigator.revision;
        let mut changed=doc.clone();changed.artwork.occurrences.get_mut(owner).unwrap().opacity=0.25;
        let edit=FramePacket {time_seconds:0.1,scene:changed.scene(),..frame};
        let scene=r.scene.take().unwrap();scene.prepare_signatures(&r,edit).unwrap();r.scene=Some(scene);
        let mut navigator=std::mem::take(&mut r.navigator);
        let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
        crate::test_support::query_ready(&mut r,&mut encoder,|r,encoder| {
            {let mut work=crate::test_support::work(false);navigator.refresh(r,edit,false,encoder,&mut work)?;}
            if navigator.pending() {Err(GpuRasterError::NotReady)}else {Ok(())}
        });
        r.uploads.finish(&encoder);encoder.submit(&r.queue);crate::test_support::complete(&r);
        r.navigator=navigator;
        assert!(r.navigator.revision>revision,"a changed selected signature must publish without an invalidation hint");
        assert_ne!(pixels(&r),previous,"the changed opacity must reach actual Navigator pixels");
        let (error,first)=freshness_errors(&r,&changed);
        assert!(error[2]<2e-5,"Navigator must match the selected contents without an invalidation hint: {error:?}, first={first:?}");
    }

    #[test]
    fn a_navigator_refused_while_the_view_moves_keeps_its_refusals_when_the_motion_ends() {
        let doc=document();let extent=doc.composition().size;let owner=doc.working.occurrence.unwrap();
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view.document_to_surface=[0.25,0.,0.,0.25,0.,0.];
        submit_settled(&mut r,frame);
        let mut changed=doc.clone();changed.artwork.occurrences.get_mut(owner).unwrap().opacity=0.5;
        let edit=FramePacket {time_seconds:1.,scene:changed.scene(),..frame};
        let scene=r.scene.take().unwrap();scene.prepare_signatures(&r,edit).unwrap();r.scene=Some(scene);
        let mut navigator=std::mem::take(&mut r.navigator);
        let cache=navigator.cache.as_ref().unwrap();
        cache.evict_window(cache.plan.bounds);
        cache.refuse(cache.plan.bounds,&r.scene_tiers.display.wanting(crate::residency::Class::Navigator,u64::MAX),crate::frame_demand::Allowance::Fresh);
        let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
        for moving in [true,false] {
            let before=crate::test_support::PassCounts::snapshot();
            navigator.refresh(&mut r,edit,false,&mut encoder,&mut crate::test_support::work(moving)).unwrap();
            assert_eq!(crate::test_support::PassCounts::snapshot().delta(before).destination_units,0,
                "the Navigator asks its cells at one class whether or not the view moves, so a pass refused while moving keeps its refusals: moving={moving}");
        }
        r.navigator=navigator;r.uploads.finish(&encoder);encoder.submit(&r.queue);crate::test_support::complete(&r);
    }

    #[test]
    fn a_navigator_frame_after_a_stroke_replans_only_the_cells_the_stroke_changed() {
        use super::super::tests::cell_keys::{assert_cached_keys_are_exact,begin_frame,cached_cells,expected,replanned,touched};
        use crate::test_support::dab_batch;
        let doc=super::super::tests::document_at([2048,1024]);let extent=doc.composition().size;let target=doc.working.target.unwrap();
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut frame=packet(doc.scene(),extent);frame.composite_all=false;
        frame.view.width_px=2048;frame.view.height_px=1024;frame.view.document_to_surface=[1.,0.,0.,1.,0.,0.];
        submit_settled(&mut r,frame);begin_frame(&mut r,frame);
        let content=r.navigator.cache.as_ref().unwrap().graph.content.clone().unwrap();
        let settled=cached_cells(&r,r.scale_display.as_ref().unwrap());let before=expected(&r);let revision=r.navigator.revision;
        let dab=crate::tests::test_dab([300.,300.],[0.9,0.1,0.3,1.],0.8);
        let batch=dab_batch(target,crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen),dab.bounds());
        crate::test_support::submit_ready(&mut r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),time_seconds:1.,..frame}).unwrap();
        submit_settled(&mut r,FramePacket {time_seconds:2.,..frame});
        assert!(r.navigator.revision>revision,"the Navigator refreshes after the stroke");
        assert!(Arc::ptr_eq(r.navigator.cache.as_ref().unwrap().graph.content.as_ref().unwrap(),&content),"the Navigator keeps its expression identity across stroke frames");
        let cache=r.scale_display.as_ref().unwrap();let damaged=touched(&batch,&settled);
        assert!(!damaged.is_empty() && damaged.len()<settled.len());
        assert_eq!(replanned(cache,&settled,&before,&expected(&r)),damaged,"the Navigator frame re-plans only the {} cells the stroke changed",damaged.len());
        let refreshed=cached_cells(&r,cache);
        for (region,version) in &refreshed {assert_eq!(damaged.contains(region),settled[region].identity()!=version.identity(),"only the damaged cells change their key: {region:?}");}
        assert_cached_keys_are_exact(cache,&expected(&r),&refreshed);
        let cached=super::super::signatures::tests::cached_len(&expected(&r));
        begin_frame(&mut r,FramePacket {time_seconds:3.,..frame});
        assert_eq!(super::super::signatures::tests::cached_len(&expected(&r)),cached,"an unchanged Navigator frame reuses every cached key");
    }

    const CONTACT_FRAMES:usize=18;
    const MISHAP_FRAME:usize=7;
    fn under_the_stroke()->PixelRect {PixelRect::new(990,234,991,235)}
    #[derive(Clone,Copy,PartialEq)]
    enum Mishap {None,DroppedRecord,Released,Restroked,DroppedPublication,BlockedCell(usize)}
    #[derive(Clone,Copy,Debug)]
    struct Contact {id:Option<u64>,shown:bool,owed:bool,sourced:bool,remembered:bool}
    struct Followed {display:display_mips::Plan,navigator:display_mips::Plan,reduced:Vec<[u64;2]>,published:Vec<[bool;2]>,contacts:Vec<Contact>,pending:[bool;2]}
    impl Followed {
        fn whole(&self)->u64 {self.navigator.size.map(u64::from).into_iter().product()}
        fn cell(&self)->u64 {
            let (level,extent)=(self.display.level,self.display.extent);
            pages::bounds(pages::coordinates(under_the_stroke(),level).next().unwrap(),level,extent).intersect(self.display.bounds).area()>>(2*self.navigator.level)
        }
        fn patched(&self)->usize {self.reduced.iter().filter(|[partial,all]|*partial>0 && partial<all).count()}
        fn refreshes_from(&self,step:usize)->Vec<u64> {self.reduced[step..].iter().map(|[partial,_]|*partial).filter(|texels|*texels>0).collect()}
    }
    fn follows_like_a_navigator_that_reduces_the_whole_window(label:&str,zoom:f32,preset:layer_core::DefaultBrushPreset,tip:bool,mishap:Mishap)->Followed {
        let mut doc=freshness_document();let extent=doc.composition().size;let target=doc.working.target.unwrap();
        if matches!(mishap,Mishap::BlockedCell(_)) {
            let below=crate::scene::scale::tests::paint_occurrence(&mut doc,"Below",Some(layer_core::color::source::rgba8_source(extent,|x,y|[(x/9) as u8,(y/5) as u8,140,255])));
            let working=doc.scene().position(doc.working.occurrence.unwrap()).unwrap();
            crate::scene::scale::tests::insert_occurrence(&mut doc,below,working+1);
        }
        let style=crate::layer_tests::preset_style(preset);
        let mut frame=FramePacket {blend_space:doc.composition().blend,composite_all:false,..packet(doc.scene(),extent)};
        frame.view.document_to_surface=[zoom,0.,0.,zoom,0.,0.];
        let mut twins=[(),()].map(|()| {
            let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
            layer_render::CanvasRenderer::set_working_layer(&mut r,doc.working.occurrence);
            submit_settled(&mut r,frame);r.navigator.clear_inherited();r
        });
        let (mut reduced,mut published,mut contacts)=(Vec::new(),Vec::new(),Vec::new());
        for step in 0..=CONTACT_FRAMES {
            let paused=step==CONTACT_FRAMES;
            let at=[900.+13.*step as f32,200.+5.*step as f32];
            let dabs=[at,[at[0]+9.,at[1]+3.]].map(|[x,y]|super::super::tests::contact::material_dab(x,y,&style));
            let dabs=if paused {&[][..]}else {&dabs[..=usize::from(tip)]};
            let restroked=mishap==Mishap::Restroked && step>=MISHAP_FRAME;
            let batches=dabs.iter().enumerate().map(|(index,dab)|DabBatch {kind:if index==0 {DabBatchKind::Persistent}else {DabBatchKind::Preview},
                stroke_id:layer_core::StrokeId(1+u64::from(restroked)),first_dab:index as u32,stroke_start:index==0 && (step==0 || restroked && step==MISHAP_FRAME),stroke_end:false,
                ..crate::test_support::dab_batch(target,style.clone(),dab.bounds())}).collect::<Vec<_>>();
            let time=0.02*(step+1) as f32+if paused {0.04}else {0.};
            let mut frames=[(0,false);2];
            for (twin,r) in twins.iter_mut().enumerate() {
                match mishap {
                    Mishap::DroppedRecord if step==MISHAP_FRAME=>r.scale_display.as_ref().unwrap().evict_window(under_the_stroke()),
                    Mishap::Released if step==MISHAP_FRAME=>r.navigator.release(),
                    Mishap::DroppedPublication if step==MISHAP_FRAME=>{
                        let mut navigator=std::mem::take(&mut r.navigator);
                        let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
                        navigator.refresh(r,FramePacket {time_seconds:time-0.02,..frame},false,&mut encoder,&mut crate::test_support::work(false)).unwrap();
                        drop(encoder);
                        assert!(navigator.view().is_none(),"{label}: a publication whose commands were dropped is not shown");
                        r.navigator=navigator;
                    },
                    Mishap::BlockedCell(blocked) if step==blocked=>{
                        crate::test_support::settle_decodes(r);
                        crate::scene::scale::tests::evict_composite_pages(r.scale_display.as_ref().unwrap(),&[under_the_stroke()]);
                        r.moving_decode=None;r.source_tiles.borrow_mut().invalidate();
                        r.device.source_samples.trim_to(0);
                    },
                    Mishap::BlockedCell(blocked) if step==blocked+1=>crate::test_support::settle_decodes(r),
                    _=>{},
                }
                if twin==1 {r.navigator.clear_inherited();}
                let (counts,revision)=(crate::test_support::PassCounts::snapshot(),r.navigator.revision);
                crate::test_support::submit_ready(r,FramePacket {dabs,dab_batches:&batches,time_seconds:time,..frame}).unwrap();
                frames[twin]=(crate::test_support::PassCounts::snapshot().delta(counts).window_reduced_texels,r.navigator.revision!=revision);
            }
            let [partial,all]=twins.each_ref().map(|r|pixels(r).into_iter().map(|texel|texel.map(f32::to_bits)).collect::<Vec<_>>());
            let differing=partial.iter().zip(&all).filter(|(partial,all)|partial!=all).count();
            assert_eq!(differing,0,"{label} at {zoom}, frame {step}: Navigator texels differ from a Navigator that reduces the whole window at every refresh; (texels reduced, published) {frames:?}");
            reduced.push(frames.map(|(texels,_)|texels));published.push(frames.map(|(_,published)|published));
            let [contact,_]=twins.each_ref().map(|r| {
                let display=r.scale_display.as_ref().unwrap();
                let cell=pages::coordinates(under_the_stroke(),display.plan.level).next().unwrap();
                Contact {id:display.contact_id(),shown:display.coverage_complete(),remembered:r.navigator.inherited().is_some(),
                    owed:display.shown_cells().into_iter().any(|(coordinate,shown)|coordinate==cell && shown.is_none()),
                    sourced:display.contact_id().zip(r.navigator.cache.as_ref()).is_some_and(|(id,cache)|display.contact_window(id,cache).is_some())}
            });
            contacts.push(contact);
        }
        Followed {display:twins[0].scale_display.as_ref().unwrap().plan,navigator:twins[0].navigator.cache.as_ref().unwrap().plan,
            reduced,published,contacts,pending:twins.each_ref().map(|r|r.navigator.pending())}
    }

    #[test]
    fn a_navigator_following_a_contact_reduces_the_whole_window_once_and_then_only_what_the_stroke_changed() {
        let followed=follows_like_a_navigator_that_reduces_the_whole_window("a G-pen",1.,layer_core::DefaultBrushPreset::GPen,false,Mishap::None);
        let (whole,Followed {reduced,published,pending,..})=(followed.whole(),followed);
        let refreshes=reduced[..CONTACT_FRAMES].iter().filter(|[partial,_]|*partial>0).collect::<Vec<_>>();
        assert!(refreshes.len()>=5 && refreshes.iter().all(|[_,all]|*all==whole),"the stroke refreshes the Navigator, and its twin reduces all {whole} texels each time: {reduced:?}");
        assert_eq!(refreshes[0][0],whole,"the first refresh of a contact reduces the whole window");
        assert!(refreshes[1..].iter().all(|[partial,_]|partial*4<whole) && refreshes[1..].iter().any(|[partial,_]|partial*64<whole),
            "every later refresh reduces under a quarter of the Navigator's {whole} texels, and one inside a cell under a sixty-fourth: {reduced:?}");
        assert_eq!((reduced[CONTACT_FRAMES],published[CONTACT_FRAMES],pending),([0,whole],[false,true],[false;2]),"a paused pen that changed nothing reduces and publishes nothing, and owes nothing");
    }

    #[test]
    fn a_navigator_following_a_contact_matches_one_that_reduces_the_whole_window_at_every_refresh() {
        use layer_core::DefaultBrushPreset::{Eraser,GPen,Paintbrush};
        for zoom in [1.,0.25] {
            for (label,preset,tip) in [("a stroke across a cell edge",GPen,false),("a predicted tip",Paintbrush,true),("an eraser",Eraser,false)] {
                let followed=follows_like_a_navigator_that_reduces_the_whole_window(label,zoom,preset,tip,Mishap::None);
                assert!(followed.patched()>=3,"{label} at {zoom}: the Navigator reduces part of the window: {:?}",followed.reduced);
            }
            let dropped=follows_like_a_navigator_that_reduces_the_whole_window("a cell whose record was dropped",zoom,GPen,true,Mishap::DroppedRecord);
            assert!(dropped.refreshes_from(MISHAP_FRAME)[0]>=dropped.cell() && dropped.patched()>=3,"at {zoom} the refresh after a dropped record reduces the cell's {} texels: {:?}",dropped.cell(),dropped.reduced);
            let released=follows_like_a_navigator_that_reduces_the_whole_window("a Navigator released in mid-stroke",zoom,GPen,false,Mishap::Released);
            let refreshes=released.refreshes_from(MISHAP_FRAME);
            assert!(refreshes.len()>=2 && refreshes[0]==released.whole() && refreshes[1..].iter().all(|texels|texels*4<released.whole()),
                "at {zoom} a released Navigator reduces the whole window once and then part of it: {:?}",released.reduced);
        }
        let restroked=follows_like_a_navigator_that_reduces_the_whole_window("a second stroke on the next frame",1.,GPen,false,Mishap::Restroked);
        let refreshes=restroked.refreshes_from(MISHAP_FRAME);
        assert!(!refreshes.is_empty() && refreshes.iter().all(|texels|texels*4<restroked.whole()),
            "a second stroke on the next frame reduces only what it changed: {:?}",restroked.reduced);
        let dropped=follows_like_a_navigator_that_reduces_the_whole_window("a publication whose commands were dropped",1.,GPen,false,Mishap::DroppedPublication);
        let refreshes=dropped.refreshes_from(MISHAP_FRAME);
        assert!(refreshes[0]==dropped.whole() && refreshes[1..].iter().any(|texels|texels*4<dropped.whole()),
            "the first refresh after a publication whose commands were dropped reduces the whole window, and a later one part of it: {:?}",dropped.reduced);
        let at=MISHAP_FRAME+1;
        let blocked=follows_like_a_navigator_that_reduces_the_whole_window("a cell blocked on a tile that is not decoded",1.,GPen,false,Mishap::BlockedCell(at));
        let contacts=[at-1,at,at+1].map(|step|blocked.contacts[step]);
        let [before,during,after]=contacts;
        assert!(during.id.is_some() && [before.id,after.id]==[during.id;2] && contacts.iter().all(|contact|contact.shown) && !before.owed && during.owed && !after.owed,
            "a cell is blocked in frame {at} of a contact, keeps its ink and composes in the next: {contacts:?}");
        let (whole,next)=(blocked.whole(),blocked.refreshes_from(at+1)[0]);
        assert!(!during.sourced && !during.remembered && !blocked.published[at][0] && next==whole,
            "the Navigator does not follow a window whose record is not current, and its next follow refresh reduces the whole window: {during:?} {:?}",blocked.reduced);
    }

    fn freshness_document()->Document {
        let extent=[1536,768];
        let mut doc=Document::new(layer_core::authored::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Current ink".into(),paper:"Paper".into()});
        let SourceTarget::Paint(paint)=doc.working.target.unwrap() else {unreachable!()};
        doc.artwork.paint.get_mut(paint).unwrap().base=Some(layer_core::authored::PaintBase::new(
            layer_core::color::source::rgba8_source(extent,|x,y|[(x/5) as u8,(y/3) as u8,40,255]).into()));
        let root=doc.artwork.root;
        let composition=doc.artwork.compositions.get_mut(root).unwrap();
        composition.color.depth=layer_core::color::SampleDepth::F32;
        composition.blend=layer_core::BlendSpace::Linear;doc
    }

    fn freshness_reference(doc:&Document)->Vec<[f32;4]> {
        let reference=freshness_reference_renderer(doc);
        float_pixels(&reference,crate::test_support::document_texture(&reference))
    }

    fn freshness_reference_renderer(doc:&Document)->WgpuRasterizer {
        let mut reference=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        reference.test.reference=true;
        submit_settled(&mut reference,FramePacket {blend_space:doc.composition().blend,
            ..packet(doc.scene(),doc.composition().size)});
        crate::test_support::complete(&reference);reference
    }

    fn freshness_difference(actual:&[[f32;4]],expected:&[[f32;4]],plan:display_mips::Plan,format:wgpu::TextureFormat)
        ->Option<([u32;2],[f32;4],[f32;4])> {
        freshness_mismatches(actual,expected,plan,format).0
    }

    type FreshnessMismatch = ([u32; 2], [f32; 4], [f32; 4]);

    fn freshness_mismatches(actual:&[[f32;4]],expected:&[[f32;4]],plan:display_mips::Plan,format:wgpu::TextureFormat)
        ->(Option<FreshnessMismatch>,[usize;2]) {
        let side=1<<plan.level;
        let mut first=None;let mut halves=[0;2];
        for y in 0..plan.size[1] {for x in 0..plan.size[0] {
            let mut sum=[0.;4];let mut count=0.;
            for yy in plan.bounds.min_y()+y*side..(plan.bounds.min_y()+(y+1)*side).min(plan.bounds.max_y()) {
                for xx in plan.bounds.min_x()+x*side..(plan.bounds.min_x()+(x+1)*side).min(plan.bounds.max_x()) {
                    for c in 0..4 {sum[c]+=expected[(yy*plan.extent[0]+xx) as usize][c];}count+=1.;
                }
            }
            let expected=sum.map(|value|value/count);
            let expected=match format {wgpu::TextureFormat::Rgba16Float=>expected.map(|value|layer_core::color::f16::from_f32(value).to_f32()),
                wgpu::TextureFormat::Rgba32Float=>expected,format=>panic!("unexpected actual format: {format:?}")};
            let actual=actual[(y*plan.size[0]+x) as usize];
            if actual.iter().zip(expected).any(|(a,b)|(*a-b).abs()>=2e-5) {
                first.get_or_insert(([x,y],actual,expected));
                halves[usize::from(plan.bounds.min_x()+x*side>=4096)]+=1;
            }
        }}
        (first,halves)
    }

    fn freshness_errors(r:&WgpuRasterizer,doc:&Document)->([f32;3],Option<FreshnessMismatch>) {
        let expected=freshness_reference(doc);
        let cache=r.navigator.cache.as_ref().expect("Navigator must publish an image");
        let actual=pixels(r);let format=cache.texture().format();
        (crate::scene::scale::tests::quality(&actual,&expected,cache.plan,format),freshness_difference(&actual,&expected,cache.plan,format))
    }

    fn settle_freshness_engine(engine:&mut layer_engine::CanvasEngine<WgpuRasterizer>) {
        let deadline=std::time::Instant::now()+crate::READBACK_TIMEOUT;
        loop {
            engine.render_frame().unwrap();crate::test_support::complete(engine.backend());
            if !engine.has_pending_input() && !engine.has_pending_document_edits() && engine.backend().next_frame()!=layer_render::FrameDemand::Work {break;}
            assert!(std::time::Instant::now()<deadline,"Navigator/history work must settle under its existing deadline");
            std::thread::yield_now();
        }
    }

    #[test]
    fn navigator_freshness_matches_selected_stroke_history_and_layer_moves() {
        use layer_engine::{CanvasEngine,PenPhase,SampleFlags,ViewTransform,input_queue};
        let doc=freshness_document();let extent=doc.composition().size;
        let r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let (mut input,consumer)=input_queue(64);
        let view=layer_render::ViewState {width_px:512,height_px:256,document_to_surface:[0.5,0.,0.,0.5,0.,0.]};
        let mut engine=CanvasEngine::new(r,doc,consumer,view,ViewTransform {revision:1,surface_to_document:[2.,0.,0.,2.,0.,0.]}).unwrap();
        engine.set_brush(layer_core::BrushSnapshot {diameter:96.,mappings:Arc::from([]),
            ..layer_core::default_brush(layer_core::DefaultBrushPreset::GPen)}).unwrap();
        let mut failures=Vec::new();
        let check=|label:&str,engine:&CanvasEngine<WgpuRasterizer>,failures:&mut Vec<String>| {
            let (error,first)=freshness_errors(engine.backend(),engine.document());
            if error[2]>=2e-5 {failures.push(format!("{label}: Navigator/fresh-selected-native error={error:?}, first(xy,actual,expected)={first:?}"));}
        };
        settle_freshness_engine(&mut engine);check("open",&engine,&mut failures);
        for (index,phase) in [PenPhase::Down,PenPhase::Move,PenPhase::Up].into_iter().enumerate() {
            let mut event=crate::test_support::pen((index+1) as u64,phase,[72.+index as f32*28.,64.],SampleFlags::PRIMARY);
            event.view_revision=1;input.push(event).unwrap();
            engine.render_frame().unwrap();crate::test_support::complete(engine.backend());
        }
        settle_freshness_engine(&mut engine);check("stroke",&engine,&mut failures);
        assert!(engine.undo().unwrap());settle_freshness_engine(&mut engine);check("undo stroke",&engine,&mut failures);
        assert!(engine.redo().unwrap());settle_freshness_engine(&mut engine);check("redo stroke",&engine,&mut failures);
        let owner=engine.document().working.occurrence.unwrap();
        let edit=engine.document().move_layers_edit(&[(owner,[128,64])]).unwrap();
        engine.apply_edit(edit).unwrap();settle_freshness_engine(&mut engine);check("move layer",&engine,&mut failures);
        assert!(engine.undo().unwrap());settle_freshness_engine(&mut engine);check("undo layer move",&engine,&mut failures);
        assert_eq!(engine.document().composition().size,extent);
        assert!(failures.is_empty(),"{}",failures.join("\n"));
    }

    #[test]
    fn navigator_matches_a_fresh_renderer_after_each_stroke_and_undo_at_fit() {
        use layer_engine::{CanvasEngine,PenPhase,SampleFlags,ViewTransform,input_queue};
        let mut doc=freshness_document();
        let root=doc.artwork.root;doc.artwork.compositions.get_mut(root).unwrap().color.depth=layer_core::color::SampleDepth::U8;
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let (wake,woken)=std::sync::mpsc::channel();let wake=std::sync::Mutex::new(wake);
        r.set_preparation_wake(Arc::new(move||{let _=wake.lock().unwrap().send(());}));
        let (mut input,consumer)=input_queue(64);
        let view=layer_render::ViewState {width_px:384,height_px:192,document_to_surface:[0.25,0.,0.,0.25,0.,0.]};
        let mut engine=CanvasEngine::new(r,doc,consumer,view,ViewTransform {revision:1,surface_to_document:[4.,0.,0.,4.,0.,0.]}).unwrap();
        engine.set_brush(layer_core::BrushSnapshot {diameter:96.,mappings:Arc::from([]),
            ..layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush)}).unwrap();
        let clock=std::cell::Cell::new(1_000_000_000u64);
        let frame=|engine:&mut CanvasEngine<WgpuRasterizer>| {
            clock.set(clock.get()+8_333_333);engine.render_frame_at(clock.get()).unwrap();crate::test_support::complete(engine.backend());
        };
        let settle=|engine:&mut CanvasEngine<WgpuRasterizer>| {
            let deadline=std::time::Instant::now()+crate::READBACK_TIMEOUT;
            loop {
                frame(engine);
                if (engine.has_pending_input() || engine.has_pending_document_edits() || engine.backend().next_frame()==layer_render::FrameDemand::Work)
                    || woken.recv_timeout(std::time::Duration::from_millis(500)).is_ok() {
                    while woken.try_recv().is_ok() {}
                    assert!(std::time::Instant::now()<deadline,"work must settle");continue;
                }
                break;
            }
        };
        let mut failures=Vec::new();
        let check=|label:&str,engine:&CanvasEngine<WgpuRasterizer>,failures:&mut Vec<String>| {
            assert!(engine.backend().scale_display.as_ref().unwrap().overview.is_none(),"the view at Fit has no overview");
            let format=engine.backend().navigator.cache.as_ref().unwrap().texture().format();
            assert_eq!(format,wgpu::TextureFormat::Rgba16Float);
            let (error,first)=freshness_errors(engine.backend(),engine.document());
            if error[2]>=5e-4 || error[0]>=1e-6 {failures.push(format!("{label}: Navigator/fresh error={error:?}, first(xy,actual,expected)={first:?}"));}
        };
        settle(&mut engine);check("open",&engine,&mut failures);
        let mut sequence=0;
        for stroke in 0..3u8 {
            let y=40.+f32::from(stroke)*48.;
            for (index,phase) in [PenPhase::Down,PenPhase::Move,PenPhase::Move,PenPhase::Up].into_iter().enumerate() {
                sequence+=1;
                let mut event=crate::test_support::pen(sequence,phase,[60.+index as f32*80.,y],SampleFlags::PRIMARY);
                event.view_revision=1;input.push(event).unwrap();
                frame(&mut engine);
            }
            settle(&mut engine);check(&format!("stroke {stroke}"),&engine,&mut failures);
        }
        assert!(engine.undo().unwrap());settle(&mut engine);check("undo",&engine,&mut failures);
        assert!(engine.redo().unwrap());settle(&mut engine);check("redo",&engine,&mut failures);
        assert!(engine.undo().unwrap());assert!(engine.undo().unwrap());settle(&mut engine);check("undo twice",&engine,&mut failures);
        assert!(failures.is_empty(),"{}",failures.join("\n"));
    }

    fn pictures(r:&WgpuRasterizer)->Vec<(&'static str,display_mips::Plan,Vec<[f32;4]>)> {
        let cache=r.scale_display.as_ref().unwrap();
        let mut out=vec![("view",cache.plan,crate::scene::scale::tests::display_pixels(r))];
        if let Some(overview)=cache.overview.as_deref() {
            out.push(("overview",overview.plan,crate::scene::scale::tests::window_pixels(r,overview.pixels.root().unwrap(),overview.plan)));
        }
        out.push(("navigator",r.navigator.cache.as_ref().unwrap().plan,pixels(r)));
        out
    }

    fn masked_stack()->(Document,OccurrenceHandle,OccurrenceHandle) {
        let mut base=document();let extent=base.composition().size;let working=base.working.occurrence.unwrap();
        let above=crate::scene::scale::tests::paint_occurrence(&mut base,"Above",Some(layer_core::color::source::rgba8_source(extent,|x,y|[90,(x/7) as u8,(y/2) as u8,120])));
        crate::scene::scale::tests::insert_occurrence(&mut base,above,1);
        crate::scene::scale::tests::coverage_mask(&mut base,working,[0,0],Some(layer_core::Selection::polygon(vec![
            Point {x:60.,y:40.},Point {x:420.,y:40.},Point {x:420.,y:300.},Point {x:60.,y:300.}]).unwrap()));
        base.artwork.occurrences.get_mut(working).unwrap().mask.as_mut().unwrap().enabled=false;
        (base,working,above)
    }
    #[allow(clippy::type_complexity)]
    fn contact_pictures(prepared:Option<&Document>,start:&Document,later:&Document)->Vec<Vec<(&'static str,display_mips::Plan,Vec<[f32;4]>)>> {
        let extent=start.composition().size;
        let mut r=WgpuRasterizer::new_native_headless(start.composition().color).unwrap();
        layer_render::CanvasRenderer::set_working_layer(&mut r,start.working.occurrence);
        let mut frame=packet(start.scene(),extent);frame.composite_all=false;
        frame.view.document_to_surface=[0.5,0.,0.,0.5,0.,0.];
        if let Some(prepared)=prepared {submit_settled(&mut r,FramePacket {scene:prepared.scene(),..frame});}
        submit_settled(&mut r,frame);
        let mut dab=crate::tests::test_dab([100.,100.],[0.9,0.02,0.1,1.],1.);dab.radii=[45.;2];
        let mut frames=Vec::new();
        for (step,x) in [100.,150.,200.,250.,300.].into_iter().enumerate() {
            dab.center.x=x;
            let batch=DabBatch {stroke_start:step==0,stroke_end:false,..crate::test_support::dab_batch(
                start.working.target.unwrap(),crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen),dab.bounds())};
            let document=if step==0 {start}else {later};
            crate::test_support::submit_ready(&mut r,FramePacket {scene:document.scene(),dabs:&[dab],dab_batches:&[batch],time_seconds:0.06*(step+1) as f32,..frame}).unwrap();
            frames.push(pictures(&r));
        }
        frames
    }
    fn picture_error(actual:&[[f32;4]],expected:&[[f32;4]])->f32 {
        actual.iter().zip(expected).flat_map(|(a,b)|a.iter().zip(b).map(|(a,b)|(a-b).abs())).fold(0f32,f32::max)
    }

    #[test]
    fn every_contact_frame_after_a_scene_change_matches_the_same_change_made_before_contact_once_it_lands() {
        let (base,working,above)=masked_stack();
        type Change=fn(&mut layer_core::authored::Occurrence);
        let changes:[(&str,OccurrenceHandle,Change,bool);3]=[
            ("opacity of the stroked layer",working,|occurrence|occurrence.opacity=0.4,true),
            ("visibility of the layer above",above,|occurrence|occurrence.visible=false,false),
            ("mask of the stroked layer",working,|occurrence|occurrence.mask.as_mut().unwrap().enabled=true,false)];
        for (label,id,change,held) in changes {
            let mut changed=base.clone();change(changed.artwork.occurrences.get_mut(id).unwrap());
            let during=contact_pictures(Some(&changed),&base,&changed);let before=contact_pictures(None,&changed,&changed);
            let mut landed=None;
            for (step,(frame,expected)) in during.iter().zip(&before).enumerate().skip(1) {
                assert_eq!(frame.len(),expected.len(),"{label}: frame {} has the same pictures",step+1);
                let errors=frame.iter().zip(expected).map(|((_,plan,actual),(_,expected_plan,expected))| {assert_eq!(plan,expected_plan);picture_error(actual,expected)}).collect::<Vec<_>>();
                if errors.iter().all(|error|*error<5e-6) {landed.get_or_insert(step);continue;}
                assert!(landed.is_none() && !held,"{label}: contact frame {} differs from the change made before contact by {errors:?}",step+1);
                let previous=picture_error(&frame[0].2,&during[step-1][0].2);
                assert!(previous<5e-6,"{label}: contact frame {} shows neither the held picture nor the change: {previous}",step+1);
            }
            assert!(landed.is_some(),"{label}: the change lands before the stroke ends");
        }
    }

    #[test]
    fn a_contact_change_waiting_on_new_inputs_never_mixes_revisions_and_lands_before_the_stroke_ends() {
        let (base,working,_)=masked_stack();
        let mut changed=base.clone();changed.artwork.occurrences.get_mut(working).unwrap().mask.as_mut().unwrap().enabled=true;
        let during=contact_pictures(None,&base,&changed);let before=contact_pictures(None,&changed,&changed);
        let view=|frame:&Vec<(&'static str,display_mips::Plan,Vec<[f32;4]>)>|frame[0].2.clone();
        let mut landed=None;
        for (step,frame) in during.iter().enumerate().skip(1) {
            let [held,new]=[&during[step-1],&before[step]].map(|expected|picture_error(&view(frame),&view(expected)));
            assert!(held<5e-6 || new<5e-6,"contact frame {step} mixes revisions: {held} from the held picture, {new} from the changed one");
            if new<5e-6 {landed.get_or_insert(step);}else {assert!(landed.is_none(),"contact frame {step} returns to the held picture");}
        }
        assert!(landed.is_some(),"the change lands before the stroke ends");
    }

    #[test]
    fn view_overview_and_navigator_match_a_fresh_renderer_through_strokes_undo_redo_and_cancel() {
        use layer_engine::{CanvasEngine,PenPhase,SampleFlags,ViewTransform,input_queue};
        let signature_frame=|engine:&CanvasEngine<WgpuRasterizer>|engine.backend().scene.as_ref().and_then(|scene|scene.scale_pages.lock().unwrap().expected().cloned());
        for (scale,mask) in [(0.25f32,false),(0.5,false),(2.,false),(2.,true)] {
            let mut doc=freshness_document();
            if mask {
                let working=doc.working.occurrence.unwrap();let mask=crate::scene::scale::tests::coverage_mask(&mut doc,working,[0,0],None);
                doc.artwork.coverage.get_mut(mask).unwrap().default_coverage=0.5;doc.working.target=Some(SourceTarget::Coverage(mask));
            }
            let root=doc.artwork.root;doc.artwork.compositions.get_mut(root).unwrap().color.depth=layer_core::color::SampleDepth::U8;
            let extent=doc.composition().size;
            let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
            let (wake,woken)=std::sync::mpsc::channel();let wake=std::sync::Mutex::new(wake);
            r.set_preparation_wake(Arc::new(move||{let _=wake.lock().unwrap().send(());}));
            let (mut input,consumer)=input_queue(64);
            let view=layer_render::ViewState {width_px:384,height_px:192,document_to_surface:[scale,0.,0.,scale,0.,0.]};
            let mut engine=CanvasEngine::new(r,doc,consumer,view,ViewTransform {revision:1,surface_to_document:[1./scale,0.,0.,1./scale,0.,0.]}).unwrap();
            engine.set_brush(layer_core::BrushSnapshot {diameter:64.,mappings:Arc::from([]),
                ..layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush)}).unwrap();
            let clock=std::cell::Cell::new(1_000_000_000u64);
            let frame=|engine:&mut CanvasEngine<WgpuRasterizer>| {
                clock.set(clock.get()+8_333_333);engine.render_frame_at(clock.get()).unwrap();crate::test_support::complete(engine.backend());
                if let Some(expected)=signature_frame(engine) {super::super::signatures::tests::assert_authored_versions_are_exact(&expected);}
            };
            let settle=|engine:&mut CanvasEngine<WgpuRasterizer>| {
                let deadline=std::time::Instant::now()+crate::READBACK_TIMEOUT;
                loop {
                    frame(engine);
                    if engine.has_pending_input() || engine.has_pending_document_edits() || engine.backend().next_frame()==layer_render::FrameDemand::Work
                        || woken.recv_timeout(std::time::Duration::from_millis(300)).is_ok() {
                        while woken.try_recv().is_ok() {}
                        assert!(std::time::Instant::now()<deadline,"work must settle");continue;
                    }
                    break;
                }
            };
            let mut failures=Vec::new();
            let mut compare=|label:&str,engine:&CanvasEngine<WgpuRasterizer>| {
                let mut fresh=WgpuRasterizer::new_native_headless(engine.document().composition().color).unwrap();
                submit_settled(&mut fresh,FramePacket {composite_all:false,view,blend_space:engine.document().composition().blend,..packet(engine.document().scene(),extent)});
                let [actual,expected]=[engine.backend(),&fresh].map(pictures);
                assert_eq!(actual.iter().map(|(name,plan,_)|(*name,*plan)).collect::<Vec<_>>(),expected.iter().map(|(name,plan,_)|(*name,*plan)).collect::<Vec<_>>(),"{label} at {scale} mask={mask}: the same windows");
                for ((name,_,actual),(_,_,expected)) in actual.iter().zip(&expected) {
                    let error=actual.iter().zip(expected).flat_map(|(a,b)|a.iter().zip(b).map(|(a,b)|(a-b).abs())).fold(0f32,f32::max);
                    let limit=if *name=="navigator" {3e-3}else {2e-3};
                    if error>limit {failures.push(format!("{label} at {scale} mask={mask}: {name} differs from a fresh renderer by {error}"));}
                }
            };
            settle(&mut engine);compare("open",&engine);
            let opened=pictures(engine.backend()).swap_remove(0).2;
            let mut sequence=0;
            let mut stroke=|engine:&mut CanvasEngine<WgpuRasterizer>,y:f32,end:PenPhase| {
                for (index,phase) in [PenPhase::Down,PenPhase::Move,PenPhase::Move,end].into_iter().enumerate() {
                    sequence+=1;
                    let mut event=crate::test_support::pen(sequence,phase,[60.+index as f32*60.,y],SampleFlags::PRIMARY);
                    event.view_revision=1;input.push(event).unwrap();
                    frame(engine);
                }
            };
            stroke(&mut engine,40.,PenPhase::Up);settle(&mut engine);compare("stroke",&engine);
            assert!(picture_error(&pictures(engine.backend())[0].2,&opened)>0.05,"the stroke at {scale} mask={mask} shows in the view");
            stroke(&mut engine,90.,PenPhase::Up);settle(&mut engine);compare("second stroke",&engine);
            assert!(engine.undo().unwrap());settle(&mut engine);compare("undo",&engine);
            stroke(&mut engine,140.,PenPhase::Cancel);settle(&mut engine);compare("cancel",&engine);
            engine.redo().unwrap();settle(&mut engine);compare("redo",&engine);
            assert!(failures.is_empty(),"{}",failures.join("\n"));
        }
    }

    #[test]
    fn a_zoom_in_mid_contact_leaves_no_live_contact_after_pen_up_and_the_overview_and_navigator_follow_later_edits() {
        use layer_engine::{CanvasEngine,PenEvent,PenPhase,SampleFlags,ViewTransform,input_queue};
        let extent=[2048,1024];let mut doc=crate::scene::scale::tests::document_at(extent);
        let other=crate::scene::scale::tests::paint_occurrence(&mut doc,"Other",Some(layer_core::color::source::rgba8_source(extent,|x,_|[20,(x/9) as u8,200,90])));
        crate::scene::scale::tests::insert_occurrence(&mut doc,other,0);
        let camera=|scale:f32,offset:[f32;2],size:[u32;2],revision:u64|(layer_render::ViewState {width_px:size[0],height_px:size[1],document_to_surface:[scale,0.,0.,scale,offset[0],offset[1]]},
            ViewTransform {revision,surface_to_document:[1./scale,0.,0.,1./scale,-offset[0]/scale,-offset[1]/scale]});
        let fit=camera(0.25,[0.;2],[512,256],1);let zoomed=camera(1.,[-200.;2],[512,256],2);
        let (mut input,consumer)=input_queue(64);
        let mut engine=CanvasEngine::new(WgpuRasterizer::new_native_headless(doc.composition().color).unwrap(),doc,consumer,fit.0,fit.1).unwrap();
        engine.set_brush(layer_core::BrushSnapshot {diameter:64.,..layer_core::default_brush(layer_core::DefaultBrushPreset::GPen)}).unwrap();
        let clock=std::cell::Cell::new(1_000_000_000u64);
        let frame=|engine:&mut CanvasEngine<WgpuRasterizer>| {clock.set(clock.get()+8_333_333);engine.render_frame_at(clock.get()).unwrap();engine.backend_mut().wait_idle().unwrap();};
        let settle=|engine:&mut CanvasEngine<WgpuRasterizer>| {
            let deadline=std::time::Instant::now()+crate::READBACK_TIMEOUT;
            loop {
                frame(engine);
                if !engine.has_pending_input() && !engine.has_pending_document_edits() && engine.backend().next_frame()!=layer_render::FrameDemand::Work {break;}
                assert!(std::time::Instant::now()<deadline,"work must settle");
            }
        };
        let mut pen=|engine:&mut CanvasEngine<WgpuRasterizer>,step:u64,phase:PenPhase,x:f32,(view,transform):(layer_render::ViewState,ViewTransform)| {
            let [a,_,_,d,tx,ty]=view.document_to_surface;
            input.push(PenEvent {timestamp_ns:clock.get()+8_333_333,view_revision:transform.revision,..crate::test_support::pen(step,phase,[a*x+tx,d*300.+ty],SampleFlags::PRIMARY)}).unwrap();
            frame(engine);
            while engine.has_pending_input() || engine.has_pending_document_edits() {frame(engine);}
        };
        settle(&mut engine);
        for (step,phase) in [PenPhase::Down,PenPhase::Up].into_iter().enumerate() {pen(&mut engine,step as u64+10,phase,1800.,fit);}
        settle(&mut engine);
        let fit_plan=engine.backend().scale_display.as_ref().unwrap().plan;
        for (step,x) in [300.,340.,380.].into_iter().enumerate() {pen(&mut engine,step as u64+1,if step==0 {PenPhase::Down}else {PenPhase::Move},x,fit);}
        assert!(engine.backend().scale_display.as_ref().unwrap().contact_id().is_some(),"the fit view is in contact");
        engine.set_view(zoomed.0,zoomed.1);
        for (step,x) in [420.,460.].into_iter().enumerate() {pen(&mut engine,step as u64+4,PenPhase::Move,x,zoomed);}
        assert_eq!(engine.backend().scale_display.as_ref().unwrap().overview.as_ref().unwrap().plan,fit_plan,"the zoomed-in view keeps the fit cache as its overview");
        pen(&mut engine,6,PenPhase::Up,500.,zoomed);
        settle(&mut engine);
        let display=engine.backend().scale_display.as_ref().unwrap();
        assert!(std::iter::once(display).chain(display.overview.as_deref()).all(|cache|cache.contact_id().is_none()),"no cache holds a live contact after pen-up");
        let mut failures=Vec::new();
        let mut compare=|label:&str,engine:&CanvasEngine<WgpuRasterizer>| {
            let mut fresh=WgpuRasterizer::new_native_headless(engine.document().composition().color).unwrap();
            submit_settled(&mut fresh,FramePacket {composite_all:false,view:engine.view(),blend_space:engine.document().composition().blend,..packet(engine.document().scene(),extent)});
            for ((name,_,actual),(_,_,expected)) in pictures(engine.backend()).iter().zip(&pictures(&fresh)) {
                let error=picture_error(actual,expected);
                if error>2e-3 {failures.push(format!("the {name} {label} differs from a fresh renderer by {error}"));}
            }
        };
        compare("after pen-up",&engine);
        engine.set_layer_opacity(other,0.4).unwrap();settle(&mut engine);
        let panned=camera(1.,[-900.,-200.],[512,256],3);engine.set_view(panned.0,panned.1);settle(&mut engine);
        compare("after an edit to another layer and a pan",&engine);
        assert!(engine.undo().unwrap());settle(&mut engine);
        engine.set_view(zoomed.0,ViewTransform {revision:4,..zoomed.1});settle(&mut engine);
        compare("after undo and a pan",&engine);
        assert!(failures.is_empty(),"{}",failures.join("\n"));
    }

    #[test]
    fn navigator_freshness_covers_the_far_half_of_an_8192_pixel_drawing() {
        let extent=[8192,768];let mut doc=freshness_document();
        let mut artwork=layer_core::authored::Artwork::new(extent).unwrap();
        let (owner,target)=crate::test_support::add_paint(&mut artwork,"Far-half ink",extent);
        let SourceTarget::Paint(paint)=target else {unreachable!()};
        artwork.paint.get_mut(paint).unwrap().base=Some(layer_core::authored::PaintBase::new(
            layer_core::color::source::rgba8_source(extent,|x,y|if x>=4096 {[231,(y%127) as u8,19,255]}else {[11,31,97,255]}).into()));
        let root=artwork.root;artwork.compositions.get_mut(root).unwrap().color=doc.composition().color;
        artwork.compositions.get_mut(root).unwrap().blend=layer_core::BlendSpace::Linear;
        let stack=artwork.compositions.get(root).unwrap().result;artwork.stacks.get_mut(stack).unwrap().entries=vec![owner];
        doc=Document::from_artwork(artwork).unwrap();
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        submit_settled(&mut r,FramePacket {blend_space:doc.composition().blend,..packet(doc.scene(),extent)});
        let expected=freshness_reference(&doc);
        let display=r.scale_display.as_ref().unwrap();
        for (label,cache) in std::iter::once(("main",display)).chain(display.overview.as_deref().map(|overview|("overview",overview))) {
            let actual=float_pixels(&r,cache.texture());
            let error=crate::scene::scale::tests::quality(&actual,&expected,cache.plan,cache.texture().format());
            assert!(error[2]<2e-5,"8192-wide {label} must cover matching pixels at document x>=4096: {error:?}, first={:?}",freshness_difference(&actual,&expected,cache.plan,cache.texture().format()));
        }
        let mut presenter=crate::test_support::float_presenter(&r);
        let (texture,target)=create_color_target(&r.device,extent,"wide root publication oracle");
        presenter.present(&r,&target,crate::test_support::view(extent),[0.;4]).unwrap();
        let shown=float_pixels(&r,&texture);
        let reference=freshness_reference_renderer(&doc);
        let mut reference_presenter=crate::test_support::float_presenter(&reference);
        let (reference_texture,reference_target)=create_color_target(&reference.device,extent,"wide fresh presented reference");
        reference_presenter.present(&reference,&reference_target,crate::test_support::view(extent),[0.;4]).unwrap();
        let presented_expected=float_pixels(&reference,&reference_texture);
        assert!(crate::test_support::max_error(&shown,&presented_expected)<2e-5,"presented root must cover the far half of the8192-wide drawing, first={:?}",freshness_difference(&shown,&presented_expected,display_mips::Plan::at(extent,0),texture.format()));
        let cache=r.navigator.cache.as_ref().unwrap();assert_eq!(cache.plan.extent,extent);
        let actual=pixels(&r);let right=cache.plan.size[0]/2;
        assert!((0..cache.plan.size[1]).all(|y|(right..cache.plan.size[0]).all(|x|actual[(y*cache.plan.size[0]+x) as usize][0]>0.5)),
            "Navigator must cover document x>=4096, not leave the far half empty or stale");
        let error=crate::scene::scale::tests::quality(&actual,&expected,cache.plan,cache.texture().format());
        let (first,halves)=freshness_mismatches(&actual,&expected,cache.plan,cache.texture().format());
        let first_document=first.map(|(at,_,_)|[cache.plan.bounds.min_x()+(at[0]<<cache.plan.level),cache.plan.bounds.min_y()+(at[1]<<cache.plan.level)]);
        assert!(error[2]<2e-5,"8192-wide Navigator must match selected contents over its whole coverage: {error:?}, first(navigator_xy,actual,expected)={first:?}, first_document_xy={first_document:?}, mismatching_pixels(x<4096,x>=4096)={halves:?}");
    }

    fn replaced_base(extent:[u32;2])->(Document,Document,Arc<layer_core::color::source::SourceImage>) {
        let mut doc=Document::new(layer_core::authored::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Revision window".into(),paper:"Paper".into()});
        let target=doc.working.target.unwrap();let owner=doc.working.occurrence.unwrap();
        let SourceTarget::Paint(paint)=target else {unreachable!()};
        let root=doc.artwork.root;
        let composition=doc.artwork.compositions.get_mut(root).unwrap();
        composition.color.depth=layer_core::color::SampleDepth::F32;
        composition.blend=layer_core::BlendSpace::Linear;
        let stack=composition.result;doc.artwork.stacks.get_mut(stack).unwrap().entries=vec![owner];
        doc.artwork.paint.get_mut(paint).unwrap().base=Some(layer_core::authored::PaintBase::new(
            layer_core::color::source::rgba8_source(extent,|_,_|[11,31,197,255]).into()));
        let replacement=layer_core::color::source::rgba8_source(extent,|_,_|[231,19,47,255]);
        let mut changed=doc.clone();changed.artwork.paint.get_mut(paint).unwrap().base=Some(layer_core::authored::PaintBase::new(replacement.clone().into()));
        (doc,changed,replacement)
    }
    fn prepare_replacement_tiles(r:&mut WgpuRasterizer,replacement:&Arc<layer_core::color::source::SourceImage>,tiles:&[[u32;2]])->crate::test_support::GatedStore {
        let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
        for coordinate in tiles {
            let pixels=crate::prepare_image_tile(replacement,*coordinate,r.device.working_space(),&r.device.source_samples,None).unwrap();
            let tile=Scene::decode_prepared_for(r,&mut encoder,replacement,*coordinate,pixels,crate::scene::sources::SourceUse::Exact,crate::residency::Class::Visible).unwrap();
            Scene::promote_source(r,&mut encoder,tile).unwrap();
        }
        r.uploads.finish(&encoder);encoder.submit(&r.queue);crate::test_support::complete(r);
        crate::test_support::GatedStore::new(&layer_core::raster_storage::RetainedTiles::from_sources([replacement.as_ref()]),false)
    }

    #[test]
    fn an_authored_window_does_not_wait_for_a_margin_cell_outside_the_view() {
        let (doc,changed,replacement)=replaced_base([512,256]);let extent=doc.composition().size;
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut frame=FramePacket {blend_space:doc.composition().blend,composite_all:false,..packet(doc.scene(),extent)};
        frame.view.width_px=256;frame.view.height_px=256;
        submit_settled(&mut r,frame);crate::test_support::complete(&r);
        assert!(r.scale_display.as_ref().unwrap().plan.bounds==PixelRect::full(extent),"the view's plan keeps the second cell as margin");
        let mut presenter=crate::test_support::float_presenter(&r);
        let (output,view)=create_color_target(&r.device,[256,256],"margin-cell authored publication");
        let store=prepare_replacement_tiles(&mut r,&replacement,&[[0;2]]);
        let next=FramePacket {scene:changed.scene(),..frame};
        crate::test_support::submit_ready(&mut r,next).unwrap();crate::test_support::complete(&r);store.gate.entered();
        crate::test_support::submit_ready(&mut r,next).unwrap();crate::test_support::complete(&r);
        presenter.present(&r,&view,next.view,[0.;4]).unwrap();
        let shown=float_pixels(&r,&output);
        store.gate.release();
        let fresh=freshness_reference_renderer(&changed);let mut fresh_presenter=crate::test_support::float_presenter(&fresh);
        let (fresh_output,fresh_view)=create_color_target(&fresh.device,[256,256],"margin-cell fresh publication");
        fresh_presenter.present(&fresh,&fresh_view,next.view,[0.;4]).unwrap();let reference=float_pixels(&fresh,&fresh_output);
        assert!(shown[0].iter().zip(reference[0]).all(|(a,b)|(a-b).abs()<2e-5),
            "the visible cell presents the new revision although the margin cell is gated: {:?} {:?}",shown[0],reference[0]);
    }

    #[test]
    fn a_held_decode_blocks_display_frames_until_its_completion_wakes_one() {
        use layer_render::{CanvasRenderer,FrameDemand};
        let (doc,changed,replacement)=replaced_base([512,256]);let extent=doc.composition().size;
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let (wake,woken)=std::sync::mpsc::channel();let wake=std::sync::Mutex::new(wake);
        r.set_preparation_wake(Arc::new(move||{let _=wake.lock().unwrap().send(());}));
        let frame=FramePacket {blend_space:doc.composition().blend,composite_all:false,..packet(doc.scene(),extent)};
        submit_settled(&mut r,frame);crate::test_support::complete(&r);
        let store=crate::test_support::GatedStore::new(&layer_core::raster_storage::RetainedTiles::from_sources([replacement.as_ref()]),false);
        let next=FramePacket {scene:changed.scene(),time_seconds:frame.time_seconds+0.1,..frame};
        crate::test_support::submit_ready(&mut r,next).unwrap();crate::test_support::complete(&r);store.gate.entered();
        let start=std::time::Instant::now();let mut idle=0;
        while start.elapsed()<std::time::Duration::from_secs(2) {
            if r.next_frame()==FrameDemand::Work {idle+=1;crate::test_support::submit_ready(&mut r,next).unwrap();crate::test_support::complete(&r);}
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(idle,0,"a display waiting on a held decode runs no frames");
        while woken.try_recv().is_ok() {}
        store.gate.release();
        woken.recv_timeout(std::time::Duration::from_secs(10)).expect("the decode's completion wakes the host");
        crate::test_support::land_decodes(&r);
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(10);let mut woke=0;let mut approximate=false;
        while r.next_frame()==FrameDemand::Work {
            woke+=1;crate::test_support::submit_ready(&mut r,next).unwrap();crate::test_support::complete(&r);
            if woke==1 {
                let cache=r.scale_display.as_ref().unwrap();approximate = !cache.output_complete();
                assert!(cache.presented_matches_expected(),"the decode's completion presents the new revision in its first frame");
            }
            assert!(std::time::Instant::now()<deadline,"the woken display settles");
        }
        assert_eq!(woke,1+usize::from(approximate),"the decode's completion wakes the frame that presents it, and one refinement frame if that frame is approximate");
    }

    #[test]
    fn a_root_window_keeps_its_previous_revision_until_every_visible_page_matches() {
        let (doc,changed,replacement)=replaced_base([512,256]);let extent=doc.composition().size;
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let frame=FramePacket {blend_space:doc.composition().blend,composite_all:false,..packet(doc.scene(),extent)};
        submit_settled(&mut r,frame);crate::test_support::complete(&r);
        let mut presenter=crate::test_support::float_presenter(&r);
        let (output,view)=create_color_target(&r.device,extent,"whole-revision root publication");
        presenter.present(&r,&view,frame.view,[0.;4]).unwrap();let previous=float_pixels(&r,&output);
        let cache=r.scale_display.as_ref().unwrap();
        let receipt=crate::test_support::published_coverage(crate::test_support::coverage_hash(&cache.geometry)).unwrap().receipt;
        let store=prepare_replacement_tiles(&mut r,&replacement,&[[0;2]]);
        let next=FramePacket {scene:changed.scene(),..frame};
        crate::test_support::submit_ready(&mut r,next).unwrap();crate::test_support::complete(&r);store.gate.entered();
        for index in 0..=2 {
            if index!=0 {crate::test_support::submit_ready(&mut r,next).unwrap();crate::test_support::complete(&r);}
            let cache=r.scale_display.as_ref().unwrap();let coverage=cache.coverage_snapshot();
            assert!(coverage.ready(PixelRect::new(0,0,256,256),pages::Accuracy::Display),"the fixture must commit one real page of the new revision");
            assert!(!coverage.ready(PixelRect::new(256,0,512,256),pages::Accuracy::Display),"the gated page must remain owed");
            presenter.present(&r,&view,frame.view,[0.;4]).unwrap();
            assert!(crate::test_support::max_error(&float_pixels(&r,&output),&previous)<2e-5,
                "an authored root window must stay wholly previous while any visible page of the requested revision is missing, first={:?}",freshness_difference(&float_pixels(&r,&output),&previous,display_mips::Plan::at(extent,0),output.format()));
            let published=crate::test_support::published_coverage(crate::test_support::coverage_hash(&cache.geometry)).unwrap();
            assert_eq!(published.receipt,receipt,"a partial new revision cannot replace the root publication witness");
        }
        store.gate.release();submit_settled(&mut r,next);crate::test_support::complete(&r);
        let cache=r.scale_display.as_ref().unwrap();assert!(cache.coverage_snapshot().ready(PixelRect::full(extent),pages::Accuracy::Display));
        let published=crate::test_support::published_coverage(crate::test_support::coverage_hash(&cache.geometry)).unwrap();assert_ne!(published.receipt,receipt);
        presenter.present(&r,&view,frame.view,[0.;4]).unwrap();let actual=float_pixels(&r,&output);
        let reference=freshness_reference_renderer(&changed);
        let raw=float_pixels(&r,crate::test_support::document_texture(&r));
        let raw_expected=float_pixels(&reference,crate::test_support::document_texture(&reference));
        let raw_error=crate::test_support::max_error(&raw,&raw_expected);
        assert!(raw_error<2e-5,"complete raw root differs from fresh raw reference: max={raw_error}, first={:?}",
            freshness_difference(&raw,&raw_expected,display_mips::Plan::at(extent,0),crate::test_support::document_texture(&r).format()));
        let mut reference_presenter=crate::test_support::float_presenter(&reference);
        let (reference_texture,reference_target)=create_color_target(&reference.device,extent,"whole-revision fresh presented reference");
        reference_presenter.present(&reference,&reference_target,frame.view,[0.;4]).unwrap();
        let expected=float_pixels(&reference,&reference_texture);
        let error=crate::test_support::max_error(&actual,&expected);
        assert!(error<2e-5,"complete presented root differs from fresh presented reference: max={error}, first={:?}",
            freshness_difference(&actual,&expected,display_mips::Plan::at(extent,0),output.format()));
        assert!(crate::test_support::max_error(&actual,&previous)>0.5,"the complete new revision must really replace the previous picture");
    }
    fn navigator_texel(r:&WgpuRasterizer,[x,y]:[u32;2])->[f32;4] {
        let plan=r.navigator.cache.as_ref().unwrap().plan;
        pixels(r)[(((y-plan.bounds.min_y())>>plan.level)*plan.size[0]+((x-plan.bounds.min_x())>>plan.level)) as usize]
    }
    fn stroke_batch(target:SourceTarget,style:&layer_render::DabStyle,dab:&layer_render::Dab,start:bool,end:bool)->DabBatch {
        DabBatch {stroke_start:start,stroke_end:end,..crate::test_support::dab_batch(target,style.clone(),dab.bounds())}
    }

    #[test]
    fn a_stroke_admitted_beside_cells_without_a_current_record_leaves_the_navigator_pending_until_it_shows_them() {
        let (doc,changed,replacement)=replaced_base([1024,256]);let extent=doc.composition().size;let target=doc.working.target.unwrap();
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        layer_render::CanvasRenderer::set_working_layer(&mut r,doc.working.occurrence);
        let frame=FramePacket {blend_space:doc.composition().blend,composite_all:false,..packet(doc.scene(),extent)};
        submit_settled(&mut r,frame);crate::test_support::complete(&r);
        r.scale_display.as_ref().unwrap().evict_window(PixelRect::new(512,0,1024,256));
        let store=prepare_replacement_tiles(&mut r,&replacement,&[[0,0],[1,0]]);
        let next=FramePacket {scene:changed.scene(),time_seconds:1.,..frame};
        crate::test_support::submit_ready(&mut r,next).unwrap();crate::test_support::complete(&r);store.gate.entered();
        let style=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen);
        let dab=super::super::tests::contact::material_dab(100.,128.,&style);
        let send=|r:&mut WgpuRasterizer,end:bool,time:f32| {
            let batch=stroke_batch(target,&style,&dab,!end,end);
            crate::test_support::submit_ready(r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),time_seconds:time,..next}).unwrap();
            crate::test_support::complete(r);
        };
        send(&mut r,false,2.);
        assert!(r.scale_display.as_ref().unwrap().contact_id().is_some(),"the stroke enters contact beside the gated cells");
        let shown=navigator_texel(&r,[896,128]);
        assert!(r.navigator.pending() && r.navigator.content_revision().is_none() || shown[0]>shown[2],
            "the Navigator reports a current picture that shows the gated cell's old color: {shown:?}");
        store.gate.release();
        send(&mut r,true,3.);
        submit_settled(&mut r,FramePacket {time_seconds:4.,..next});
        let shown=navigator_texel(&r,[896,128]);
        assert!(!r.navigator.pending() && shown[0]>shown[2],"once the cell's input arrives the Navigator shows its new color: {shown:?}");
    }

    fn zoomed_ink()->(Document,OccurrenceHandle,SourceTarget) {
        let extent=[8192,768];
        let mut artwork=layer_core::authored::Artwork::new(extent).unwrap();
        let (owner,target)=crate::test_support::add_paint(&mut artwork,"Zoomed ink",extent);
        let SourceTarget::Paint(paint)=target else {unreachable!()};
        artwork.paint.get_mut(paint).unwrap().base=Some(layer_core::authored::PaintBase::new(layer_core::color::source::rgba8_source(extent,|_,_|[11,31,97,255]).into()));
        let stack=artwork.compositions.get(artwork.root).unwrap().result;artwork.stacks.get_mut(stack).unwrap().entries=vec![owner];
        (Document::from_artwork(artwork).unwrap(),owner,target)
    }
    fn zoomed_in(doc:&Document,owner:OccurrenceHandle)->(WgpuRasterizer,FramePacket<'_>) {
        let extent=doc.composition().size;
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        layer_render::CanvasRenderer::set_working_layer(&mut r,Some(owner));
        let mut frame=FramePacket {blend_space:doc.composition().blend,composite_all:false,..packet(doc.scene(),extent)};
        frame.view.width_px=1024;frame.view.height_px=768;frame.view.document_to_surface=[1.,0.,0.,1.,0.,0.];
        submit_settled(&mut r,frame);crate::test_support::complete(&r);
        assert!(r.scale_display.as_ref().unwrap().plan.bounds!=PixelRect::full(extent),"the view's window covers part of the drawing");
        (r,frame)
    }
    fn marks()->(layer_render::DabStyle,[layer_render::Dab;2]) {
        let style=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen);
        let mut mark=super::super::tests::contact::material_dab(600.,400.,&style);mark.radii=[120.;2];
        let dabs=[super::super::tests::contact::material_dab(300.,300.,&style),mark];
        (style,dabs)
    }

    #[test]
    fn the_first_mark_of_a_stroke_never_evaluates_the_whole_drawing_for_the_navigator() {
        let (mut doc,..)=zoomed_ink();let extent=doc.composition().size;
        let (owner,target)=crate::test_support::add_paint(&mut doc.artwork,"Empty",extent);
        let stack=doc.composition().result;doc.artwork.stacks.get_mut(stack).unwrap().entries.reverse();crate::artwork_sample_tests::refresh(&mut doc);
        let (mut r,frame)=zoomed_in(&doc,owner);let (style,dabs)=marks();
        let before=[[300,300],[600,400]].map(|at|navigator_texel(&r,at));let renders=RENDER_GRAPHS.with(std::cell::Cell::get);
        for (index,end,time) in [(0,false,1.),(1,false,1.2),(1,true,1.4)] {
            let batch=stroke_batch(target,&style,&dabs[index],index==0,end);
            crate::test_support::submit_ready(&mut r,FramePacket {dabs:&dabs[index..=index],dab_batches:std::slice::from_ref(&batch),time_seconds:time,..frame}).unwrap();
            if end {break;}
            assert!(r.scale_display.as_ref().unwrap().contact_id().is_some(),"the stroke holds its contact");
            assert_eq!(RENDER_GRAPHS.with(std::cell::Cell::get),renders,"mark {index} waits for the whole drawing");
            assert!(r.navigator.view().is_some() && r.navigator.pending());
            assert_eq!(r.navigator.outstanding(&r),None,"a Navigator that waits for the stroke asks for no frames");
        }
        submit_settled(&mut r,FramePacket {time_seconds:2.,..frame});
        let shown=[[300,300],[600,400]].map(|at|navigator_texel(&r,at));
        assert!(!r.navigator.pending() && shown.iter().zip(&before).all(|(shown,before)|shown[0]>before[0]+0.2),"after pen-up the Navigator shows the stroke: {shown:?}, before {before:?}");
    }

    #[test]
    fn a_navigator_beside_a_zoomed_in_contact_stays_pending_until_it_shows_the_strokes_new_mark() {
        let (doc,owner,target)=zoomed_ink();let (mut r,frame)=zoomed_in(&doc,owner);let (style,dabs)=marks();
        let send=|r:&mut WgpuRasterizer,index:usize,end:bool,time:f32| {
            let batch=stroke_batch(target,&style,&dabs[index],index==0,end);
            crate::test_support::submit_ready(r,FramePacket {dabs:&dabs[index..=index],dab_batches:std::slice::from_ref(&batch),time_seconds:time,..frame}).unwrap();
            crate::test_support::complete(r);
        };
        let before=navigator_texel(&r,[600,400]);
        send(&mut r,0,false,1.);
        assert!(r.scale_display.as_ref().unwrap().contact_id().is_some(),"the stroke enters contact");
        send(&mut r,1,false,1.2);
        assert!(r.scale_display.as_ref().unwrap().contact_id().is_some(),"the contact holds through the mark");
        let shown=navigator_texel(&r,[600,400]);
        assert!(r.navigator.pending() && r.navigator.content_revision().is_none() || shown[0]>before[0]+0.2,
            "the Navigator reports a current picture without the stroke's mark: {shown:?}, before the stroke {before:?}");
        send(&mut r,1,true,1.4);
        submit_settled(&mut r,FramePacket {time_seconds:2.,..frame});
        let shown=navigator_texel(&r,[600,400]);
        assert!(!r.navigator.pending() && shown[0]>before[0]+0.2,"after pen-up the Navigator shows the mark: {shown:?}, before the stroke {before:?}");
    }

    #[test]
    fn a_navigator_beside_a_zoomed_in_contact_stays_pending_after_the_contact_retracts_its_first_prediction() {
        let (doc,owner,target)=zoomed_ink();let (mut r,frame)=zoomed_in(&doc,owner);let (style,dabs)=marks();
        let before=navigator_texel(&r,[600,400]);
        let batches=[DabBatchKind::Persistent,DabBatchKind::Preview].map(|kind|{let index=usize::from(kind==DabBatchKind::Preview);
            DabBatch {kind,first_dab:index as u32,..stroke_batch(target,&style,&dabs[index],index==0,false)}});
        crate::test_support::submit_ready(&mut r,FramePacket {dabs:&dabs,dab_batches:&batches,time_seconds:1.,..frame}).unwrap();crate::test_support::complete(&r);
        assert!(r.scale_display.as_ref().unwrap().contact_id().is_some(),"the stroke enters contact with its prediction");
        crate::test_support::submit_ready(&mut r,FramePacket {dabs:&[],dab_batches:&[],time_seconds:1.2,..frame}).unwrap();crate::test_support::complete(&r);
        assert!(r.scale_display.as_ref().unwrap().contact_id().is_some(),"the contact holds through the retraction");
        let shown=navigator_texel(&r,[600,400]);
        assert!(r.navigator.pending() && r.navigator.content_revision().is_none() || crate::test_support::max_error(&[shown],&[before])<1e-4,
            "the Navigator reports a current picture that shows the retracted prediction: {shown:?}, before the stroke {before:?}");
    }

    #[test]
    fn a_navigator_released_beside_a_zoomed_in_contact_shows_a_first_picture_before_pen_up() {
        let (doc,owner,target)=zoomed_ink();let (mut r,frame)=zoomed_in(&doc,owner);let (style,dabs)=marks();
        let send=|r:&mut WgpuRasterizer,index:usize,[start,end]:[bool;2],time:f32| {
            let batch=stroke_batch(target,&style,&dabs[index],start,end);
            crate::test_support::submit_ready(r,FramePacket {dabs:&dabs[index..=index],dab_batches:std::slice::from_ref(&batch),time_seconds:time,..frame}).unwrap();
            crate::test_support::complete(r);
        };
        let before=navigator_texel(&r,[600,400]);
        send(&mut r,0,[true,false],1.);send(&mut r,1,[false,false],1.2);
        r.navigator.release();
        send(&mut r,1,[false,false],1.4);
        assert!(r.scale_display.as_ref().unwrap().contact_id().is_some(),"the contact holds");
        assert!(r.navigator.view().is_some(),"a released Navigator shows a first picture before pen-up");
        assert!(r.navigator.pending() && r.navigator.content_revision().is_none(),"the first picture behind the contact is pending and names no revision");
        send(&mut r,1,[false,true],1.6);
        submit_settled(&mut r,FramePacket {time_seconds:2.,..frame});
        let shown=navigator_texel(&r,[600,400]);
        assert!(!r.navigator.pending() && r.navigator.content_revision().is_some() && shown[0]>before[0]+0.2,
            "after pen-up the Navigator names the revision that shows the mark: {shown:?}, before the stroke {before:?}");
    }

    fn renderer(doc:&Document)->WgpuRasterizer {
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        layer_render::CanvasRenderer::set_working_layer(&mut r,doc.working.occurrence);
        r
    }
    fn odd_hdr_document()->Document {
        let extent=[2051,1027];
        let mut doc=Document::new(layer_core::authored::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Current ink".into(),paper:"Paper".into()});
        let SourceTarget::Paint(paint)=doc.working.target.unwrap() else {unreachable!()};
        doc.artwork.paint.get_mut(paint).unwrap().base=Some(layer_core::authored::PaintBase::new(
            layer_core::color::source::rgba8_source(extent,|x,y|[(x/9) as u8,(y/5) as u8,40,255]).into()));
        let root=doc.artwork.root;
        let composition=doc.artwork.compositions.get_mut(root).unwrap();
        composition.color.depth=layer_core::color::SampleDepth::F32;
        composition.blend=layer_core::BlendSpace::Linear;
        doc
    }
    fn hdr_dab(x:f32,y:f32,style:&layer_render::DabStyle,color:[f32;4])->layer_render::Dab {
        let mut dab=super::super::tests::contact::material_dab(x,y,style);
        dab.color_rgba_linear=color;
        dab
    }
    fn view_frame<'a>(doc:&'a Document,zoom:f32,width_px:u32,height_px:u32)->FramePacket<'a> {
        let mut frame=FramePacket {blend_space:doc.composition().blend,composite_all:false,..packet(doc.scene(),doc.composition().size)};
        frame.view=layer_render::ViewState {width_px,height_px,document_to_surface:[zoom,0.,0.,zoom,0.,0.]};
        frame
    }
    fn tap(target:SourceTarget,style:&layer_render::DabStyle,stroke_id:u64,dab:&layer_render::Dab)->DabBatch {
        DabBatch {stroke_id:layer_core::StrokeId(stroke_id),stroke_start:true,stroke_end:true,..crate::test_support::dab_batch(target,style.clone(),dab.bounds())}
    }
    fn empty_pen_up(target:SourceTarget,style:&layer_render::DabStyle,stroke_id:u64)->DabBatch {
        DabBatch {stroke_id:layer_core::StrokeId(stroke_id),stroke_start:false,stroke_end:true,first_dab:0,dab_count:0,
            ..crate::test_support::dab_batch(target,style.clone(),layer_core::Rect::EMPTY)}
    }
    fn whole_texels(r:&WgpuRasterizer)->u64 {r.navigator.cache.as_ref().unwrap().plan.size.map(u64::from).into_iter().product()}
    fn assert_twin_bits(label:&str,twins:&[WgpuRasterizer;2]) {
        let [partial,all]=twins.each_ref().map(|r|pixels(r).into_iter().map(|texel|texel.map(f32::to_bits)).collect::<Vec<_>>());
        assert_eq!(partial.len(),all.len(),"{label}: Navigator dimensions match");
        let differing=partial.iter().zip(&all).filter(|(a,b)|a!=b).count();
        assert_eq!(differing,0,"{label}: {differing} Navigator texels differ from full-window reduction");
    }
    fn step_one(r:&mut WgpuRasterizer,frame:FramePacket<'_>,dabs:&[layer_render::Dab],batches:&[DabBatch],time:f32,clear_cursor:bool)->(u64,bool) {
        let (counts,revision)=(crate::test_support::PassCounts::snapshot(),r.navigator.revision);
        crate::test_support::submit_ready_before(r,FramePacket {dabs,dab_batches:batches,time_seconds:time,..frame},
            |r|if clear_cursor {r.navigator.clear_inherited();}).unwrap();
        crate::test_support::complete(r);
        (crate::test_support::PassCounts::snapshot().delta(counts).window_reduced_texels,r.navigator.revision!=revision)
    }
    fn step_twins(label:&str,twins:&mut [WgpuRasterizer;2],frame:FramePacket<'_>,dabs:&[layer_render::Dab],batches:&[DabBatch],time:f32)->([u64;2],[bool;2]) {
        let (a,b)=(step_one(&mut twins[0],frame,dabs,batches,time,false),step_one(&mut twins[1],frame,dabs,batches,time,true));
        assert_eq!(twins[0].navigator.view().is_some(),twins[1].navigator.view().is_some(),"{label}: view availability matches");
        assert_twin_bits(label,twins);
        ([a.0,b.0],[a.1,b.1])
    }
    fn settle_one(r:&mut WgpuRasterizer,frame:FramePacket<'_>,time:f32,clear_cursor:bool)->u64 {
        let counts=crate::test_support::PassCounts::snapshot();
        crate::test_support::submit_settled_with(r,FramePacket {time_seconds:time,..frame},
            |r|if clear_cursor {r.navigator.clear_inherited();},|_|{});
        crate::test_support::PassCounts::snapshot().delta(counts).window_reduced_texels
    }
    fn refresh_once(r:&mut WgpuRasterizer,frame:FramePacket<'_>,submit:bool)->(u64,submission::Submission) {
        let mut navigator=std::mem::take(&mut r.navigator);
        let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
        let counts=crate::test_support::PassCounts::snapshot();
        navigator.refresh(r,frame,false,&mut encoder,&mut crate::test_support::work(false)).unwrap();
        let (texels,receipt)=(crate::test_support::PassCounts::snapshot().delta(counts).window_reduced_texels,encoder.submission());
        r.navigator=navigator;
        if submit {r.uploads.finish(&encoder);encoder.submit(&r.queue);crate::test_support::complete(r);} else {drop(encoder);}
        (texels,receipt)
    }
    fn settle_twins(label:&str,twins:&mut [WgpuRasterizer;2],frame:FramePacket<'_>,time:f32)->[u64;2] {
        let texels=[settle_one(&mut twins[0],frame,time,false),settle_one(&mut twins[1],frame,time,true)];
        assert_eq!(twins[0].navigator.view().is_some(),twins[1].navigator.view().is_some(),"{label}: view availability matches");
        assert_twin_bits(label,twins);
        texels
    }

    #[test]
    fn each_pen_down_after_pen_up_reduces_only_what_its_dab_changed_into_the_navigator() {
        let doc=odd_hdr_document();
        let target=doc.working.target.unwrap();
        let style=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen);
        let fit=view_frame(&doc,0.27,1200,600);
        let mut twins=[renderer(&doc),renderer(&doc)];
        settle_twins("fresh destination",&mut twins,fit,0.);
        let whole=whole_texels(&twins[0]);
        let mut time=0.06;
        for (stroke,[x,y]) in [(1,[1960.,960.]),(2,[600.,300.])] {
            let dab=hdr_dab(x,y,&style,[1.8,0.4,1.2,1.]);
            let batch=DabBatch {stroke_id:layer_core::StrokeId(stroke),stroke_start:true,stroke_end:false,..crate::test_support::dab_batch(target,style.clone(),dab.bounds())};
            let (texels,published)=step_twins("pen-down",&mut twins,fit,std::slice::from_ref(&dab),std::slice::from_ref(&batch),time);
            assert!(published==[true,true] && texels[0]>0 && texels[0]*4<whole && texels[1]==whole,
                "stroke {stroke}: the pen-down frame reduces only what its dab changed: {texels:?} of {whole}");
            step_twins("pen-up",&mut twins,fit,&[],&[empty_pen_up(target,&style,stroke)],time+0.06);
            settle_twins("after pen-up",&mut twins,fit,time+0.12);
            time+=0.18;
        }
    }

    #[test]
    fn a_post_contact_navigator_matches_full_window_reduction_through_pen_up_deferral_abandon_and_source_switches() {
        let doc=odd_hdr_document();
        let extent=doc.composition().size;
        let target=doc.working.target.unwrap();
        let style=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen);
        let fit_next=view_frame(&doc,0.27,1200,600);
        let mut zoomed=view_frame(&doc,2.,512,512);
        zoomed.view.document_to_surface=[2.,0.,0.,2.,-3600.,0.];
        let mut twins=[renderer(&doc),renderer(&doc)];

        let fresh=settle_twins("fresh destination",&mut twins,fit_next,0.);
        let whole=whole_texels(&twins[0]);
        assert_eq!(twins[0].navigator.cache.as_ref().unwrap().plan.size,[257,129]);
        assert_eq!(fresh,[whole,whole]);
        assert!(twins[0].scale_display.as_ref().unwrap().pixels.committed_next().is_some() && twins[0].navigator.inherited().is_some());

        let mut time=0.06;
        for (step,[x,y]) in [[1960.,960.],[2036.,1012.]].into_iter().enumerate() {
            let dab=hdr_dab(x,y,&style,[1.8,0.4,1.2,1.]);
            let batch=DabBatch {stroke_id:layer_core::StrokeId(1),stroke_start:step==0,stroke_end:false,..crate::test_support::dab_batch(target,style.clone(),dab.bounds())};
            step_twins("in-contact stroke",&mut twins,fit_next,std::slice::from_ref(&dab),std::slice::from_ref(&batch),time);
            time+=0.06;
        }
        let edge_before=navigator_texel(&twins[0],[extent[0]-1,extent[1]-1]);
        let pen_up=hdr_dab(2049.,1025.,&style,[2.4,0.25,1.6,1.]);
        let pen_up_batch=DabBatch {stroke_id:layer_core::StrokeId(1),stroke_start:false,stroke_end:true,..crate::test_support::dab_batch(target,style.clone(),pen_up.bounds())};
        let (pen_up_texels,pen_up_pub)=step_twins("pen-up odd HDR edge",&mut twins,fit_next,std::slice::from_ref(&pen_up),std::slice::from_ref(&pen_up_batch),time);
        assert!(pen_up_texels[0]>0 && pen_up_texels[0]*4<whole && pen_up_texels[1]==whole && pen_up_pub==[true,true],
            "pen-up inherits partially while oracle reduces whole: {pen_up_texels:?} / {whole}");
        assert!(navigator_texel(&twins[0],[extent[0]-1,extent[1]-1])[0]>edge_before[0]+0.5);

        let before_def=(navigator_texel(&twins[0],[260,220]),navigator_texel(&twins[0],[extent[0]-1,320]));
        let (da,db)=(hdr_dab(260.,220.,&style,[0.2,2.1,0.5,1.]),hdr_dab(2049.,320.,&style,[0.3,0.4,2.3,1.]));
        let (ba,bb)=(tap(target,&style,2,&da),tap(target,&style,3,&db));
        assert_eq!(step_twins("deferred A",&mut twins,fit_next,std::slice::from_ref(&da),std::slice::from_ref(&ba),time+0.01).0[0],0);
        assert_eq!(step_twins("deferred B",&mut twins,fit_next,std::slice::from_ref(&db),std::slice::from_ref(&bb),time+0.03).0[0],0);
        let (flush,flush_pub)=step_twins("flush deferred",&mut twins,fit_next,&[],&[],time+0.04);
        assert!(flush[0]>0 && flush[0]<whole && flush[1]==whole && flush_pub==[true,true] && !twins[0].navigator.pending());
        assert!(navigator_texel(&twins[0],[260,220])[1]>before_def.0[1]+0.5 && navigator_texel(&twins[0],[extent[0]-1,320])[2]>before_def.1[2]+0.5);

        time+=0.04;
        let abandon_before=navigator_texel(&twins[0],[900,extent[1]-1]);
        let abandon_dab=hdr_dab(900.,1025.,&style,[2.5,1.9,0.2,1.]);
        let abandon_batch=tap(target,&style,4,&abandon_dab);
        assert_eq!(step_twins("before abandon",&mut twins,fit_next,std::slice::from_ref(&abandon_dab),std::slice::from_ref(&abandon_batch),time+0.01).0[0],0);
        for (twin,r) in twins.iter_mut().enumerate() {
            if twin==1 {r.navigator.clear_inherited();}
            refresh_once(r,FramePacket {time_seconds:time+0.02,..fit_next},false);
            assert!(r.navigator.view().is_none() && r.navigator.pending());
        }
        assert_eq!(step_twins("recover abandon",&mut twins,fit_next,&[],&[],time+0.08),([whole,whole],[true,true]));
        assert!(navigator_texel(&twins[0],[900,extent[1]-1])[0]>abandon_before[0]+0.5);

        time+=0.14;
        settle_twins("zoom to overview",&mut twins,zoomed,time);
        assert!(twins[0].scale_display.as_ref().unwrap().overview.is_some());
        let mut ov_switch=hdr_dab(2050.,100.,&style,[2.3,0.3,0.4,1.]);ov_switch.radii=[1.,1.];
        let ov_switch_batch=tap(target,&style,5,&ov_switch);
        let sw=step_twins("switch to overview",&mut twins,zoomed,std::slice::from_ref(&ov_switch),std::slice::from_ref(&ov_switch_batch),time+0.06).0[0]
            +settle_twins("settle overview switch",&mut twins,zoomed,time+0.12)[0];
        assert_eq!(sw,whole,"switching from main to overview falls back to full bounds");

        let ov_before=navigator_texel(&twins[0],[extent[0]-1,200]);
        let mut ov_partial=hdr_dab(2050.,200.,&style,[0.2,2.4,0.3,1.]);ov_partial.radii=[1.,1.];
        let ov_partial_batch=tap(target,&style,6,&ov_partial);
        let partial=step_twins("partial overview",&mut twins,zoomed,std::slice::from_ref(&ov_partial),std::slice::from_ref(&ov_partial_batch),time+0.18).0[0]
            +settle_twins("settle partial overview",&mut twins,zoomed,time+0.24)[0];
        assert!(partial>0 && partial*4<whole,"staying on overview reduces partially: {partial} / {whole}");
        assert!(crate::test_support::max_error(&[navigator_texel(&twins[0],[extent[0]-1,200])],&[ov_before])>0.05);

        settle_twins("zoom back to main",&mut twins,fit_next,time+0.30);
        for r in &mut twins {let cache=r.navigator.cache.as_mut().unwrap();cache.pixels.take();cache.forget_cells();}
        assert!(twins[0].navigator.inherited().is_none());
        assert_eq!(step_twins("fresh destination without release",&mut twins,fit_next,&[],&[],time+0.36).0,[whole,whole]);
    }

    #[test]
    fn a_failed_or_invalid_post_contact_navigator_cursor_never_skips_damage_and_empty_damage_carries_proof() {
        let doc=super::super::tests::document_at([1537,769]);
        let target=doc.working.target.unwrap();
        let style=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen);
        let fit=view_frame(&doc,0.5,1024,512);
        let mut r=renderer(&doc);
        settle_one(&mut r,fit,0.,false);
        let whole=whole_texels(&r);
        assert_eq!(r.navigator.cache.as_ref().unwrap().texture().format(),wgpu::TextureFormat::Rgba16Float);

        let contact_dab=hdr_dab(300.,250.,&style,[0.8,0.2,0.1,1.]);
        let contact_batch=DabBatch {stroke_id:layer_core::StrokeId(1),stroke_start:true,stroke_end:false,..crate::test_support::dab_batch(target,style.clone(),contact_dab.bounds())};
        step_one(&mut r,fit,std::slice::from_ref(&contact_dab),std::slice::from_ref(&contact_batch),0.06,false);
        let (before_taken,before_rev)=(r.navigator.inherited().unwrap().taken,r.navigator.revision);
        let pen_up=empty_pen_up(target,&style,1);
        assert_eq!(step_one(&mut r,fit,&[],std::slice::from_ref(&pen_up),0.14,false),(0,false));
        assert_ne!(r.navigator.inherited().unwrap().taken,before_taken);
        assert_eq!((r.navigator.revision,r.navigator.pending(),r.navigator.content_revision()),
            (before_rev,false,Some((doc.scene().owner(),doc.scene().revision()))));
        let next_dab=hdr_dab(400.,300.,&style,[0.9,0.1,0.2,1.]);
        let next_batch=tap(target,&style,2,&next_dab);
        let (after_proof,_)=step_one(&mut r,fit,std::slice::from_ref(&next_dab),std::slice::from_ref(&next_batch),0.22,false);
        assert!(after_proof>0 && after_proof*4<whole,"proof-only inherit preserves cursor continuity: {after_proof} / {whole}");

        let fail_before=navigator_texel(&r,[1200,500]);
        let fail_dab=hdr_dab(1200.,500.,&style,[0.95,0.05,0.95,1.]);
        let fail_batch=tap(target,&style,3,&fail_dab);
        assert_eq!(step_one(&mut r,fit,std::slice::from_ref(&fail_dab),std::slice::from_ref(&fail_batch),0.23,false).0,0);
        let (before_taken,before_rev)=(r.navigator.inherited().unwrap().taken,r.navigator.revision);
        layer_render::CanvasRenderer::set_clipping_preview(&mut r,true,false);
        r.scene_tiers.windows.update_limit(0);
        assert_eq!(refresh_once(&mut r,FramePacket {time_seconds:0.24,..fit},true).0,0);
        assert_eq!((r.navigator.revision,r.navigator.inherited().unwrap().taken),(before_rev,before_taken),"failed inherit must not advance durable cursor");
        r.scene_tiers.windows.update_limit(u64::MAX);
        layer_render::CanvasRenderer::set_clipping_preview(&mut r,false,false);
        assert_eq!(step_one(&mut r,fit,&[],&[],0.30,false),(whole,true));
        assert!(crate::test_support::max_error(&[navigator_texel(&r,[1200,500])],&[fail_before])>0.3);

        let fmt_before=navigator_texel(&r,[700,600]);
        let fmt_dab=hdr_dab(700.,600.,&style,[0.95,0.05,0.95,1.]);
        let fmt_batch=tap(target,&style,4,&fmt_dab);
        assert_eq!(step_one(&mut r,fit,std::slice::from_ref(&fmt_dab),std::slice::from_ref(&fmt_batch),0.31,false).0,0);
        layer_render::CanvasRenderer::set_clipping_preview(&mut r,true,false);
        assert_eq!(refresh_once(&mut r,FramePacket {time_seconds:0.37,..fit},true).0,whole,"destination format change on a live cursor falls back to full bounds");
        assert_eq!(r.navigator.cache.as_ref().unwrap().texture().format(),wgpu::TextureFormat::Rgba32Float);
        assert!(crate::test_support::max_error(&[navigator_texel(&r,[700,600])],&[fmt_before])>0.3);
    }

    #[test]
    fn write_free_graph_preserves_partial_inheritance() {
        let doc=super::super::tests::document_at([1537,769]);
        let (target,owner)=(doc.working.target.unwrap(),doc.working.occurrence.unwrap());
        let style=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen);
        let fit=view_frame(&doc,0.5,1024,512);
        let mut twins=[renderer(&doc),renderer(&doc)];
        settle_twins("initial settle",&mut twins,fit,0.);
        let whole=whole_texels(&twins[0]);
        let mut edited=doc.clone();
        edited.artwork.occurrences.get_mut(owner).unwrap().opacity=0.3;
        let edit_frame=FramePacket {scene:edited.scene(),time_seconds:0.08,..fit};
        {
            let r=&mut twins[0];
            let scene=r.scene.take().unwrap();scene.prepare_signatures(r,edit_frame).unwrap();r.scene=Some(scene);
            let (before_renders,before_rev)=(RENDER_GRAPHS.with(std::cell::Cell::get),r.navigator.revision);
            let before_texture=r.navigator.cache.as_ref().unwrap().texture().clone();
            let before_sub=r.navigator.cache.as_ref().unwrap().pixels.committed_root().unwrap().submission().clone();
            let before_taken=r.navigator.inherited().unwrap().taken;
            r.scene_tiers.display.update_limit(0);
            refresh_once(r,edit_frame,true);
            r.scene_tiers.display.update_limit(u64::MAX);
            assert!(RENDER_GRAPHS.with(std::cell::Cell::get)>before_renders && r.navigator.revision==before_rev);
            assert_eq!(r.navigator.cache.as_ref().unwrap().texture(),&before_texture);
            assert!(r.navigator.cache.as_ref().unwrap().pixels.committed_root().unwrap().submission().same(&before_sub));
            assert_eq!(r.navigator.inherited().unwrap().taken,before_taken,"write-free graph attempt keeps producer token intact");
        }
        let dab=hdr_dab(400.,300.,&style,[0.9,0.1,0.2,1.]);
        let batch=tap(target,&style,2,&dab);
        let recover=FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),..fit};
        let texels=settle_twins("local dab after write-free graph",&mut twins,recover,0.16);
        assert!(texels[0]>0 && texels[0]<whole && texels[1]==whole,"write-free graph preserves partial inherit: {texels:?} / {whole}");
    }

    #[test]
    fn navigator_root_write_before_not_ready_forces_full_inherit() {
        use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};
        let extent=[1024,512];
        let mut doc=super::super::tests::document_at(extent);
        let target=doc.working.target.unwrap();
        let clear_src=layer_core::color::source::rgba8_source([256,256],|_,_|[0,0,0,0]);
        let overlay=super::super::tests::paint_occurrence(&mut doc,"Cell A overlay",Some(clear_src));
        let base=doc.scene().order()[0];
        super::super::tests::set_root_entries(&mut doc,vec![overlay,base]);
        let mut alt_doc=doc.clone();
        let overlay_index=alt_doc.scene().order().iter().position(|&handle|handle==overlay).unwrap();
        let descriptor=RasterPlane::Color.descriptor(doc.composition().color);
        let red_tile=RasterTile::backed(TileBlob::encode(descriptor,&[240,20,20,255].repeat((PAGE_SIZE*PAGE_SIZE) as usize)).unwrap());
        let red_blob=red_tile.try_backing().unwrap().unwrap();
        let mut tiles=BTreeMap::new();
        tiles.insert(TileKey {plane:RasterPlane::Color,coordinate:[0,0]},red_tile);
        super::super::tests::paint_mut(&mut alt_doc,overlay_index).raster=RasterRevision::backed(RasterData {tiles:tiles.into(),..Default::default()});
        let style=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen);
        let half=view_frame(&doc,0.5,512,256);
        let fit=view_frame(&doc,1.,1024,512);
        let mut twins=[renderer(&doc),renderer(&doc)];
        for r in &mut twins {layer_render::CanvasRenderer::set_clipping_preview(r,true,false);}
        settle_twins("initial settle half",&mut twins,half,0.);
        for r in &mut twins {
            layer_render::CanvasRenderer::set_clipping_preview(r,false,false);
            let cache=r.navigator.cache.as_mut().unwrap();cache.pixels.take();cache.forget_cells();
        }
        settle_twins("settle fit",&mut twins,fit,0.06);
        assert_eq!(twins[0].navigator.cache.as_ref().unwrap().texture().format(),wgpu::TextureFormat::Rgba16Float);
        let whole=whole_texels(&twins[0]);
        {
            let r=&mut twins[0];
            let before_a=navigator_texel(r,[64,64]);
            let before_sub=r.navigator.cache.as_ref().unwrap().pixels.committed_root().unwrap().submission().clone();
            assert!(r.navigator.inherited().is_some());
            let mut needs=crate::compile::Needs::capture_scene(r,alt_doc.scene(),false);
            needs.render.extend(crate::startup::SourceKinds::for_scene(alt_doc.scene()).pipelines(&r.scene_pipelines.source).cloned());
            needs.compute.extend(r.scene_pipelines.scale_pipelines(wgpu::TextureFormat::Rgba16Float).cloned());
            pollster::block_on(needs.prepare(&r.compilation)).unwrap();
            let dummy=hdr_dab(64.,64.,&style,[0.;4]);
            let dummy_batch=tap(target,&style,2,&dummy);
            let frame_a=FramePacket {scene:alt_doc.scene(),dabs:std::slice::from_ref(&dummy),dab_batches:std::slice::from_ref(&dummy_batch),time_seconds:0.14,..fit};
            let (mut scene,mut nav_cache)=(r.scene.take().unwrap(),r.navigator.cache.take().unwrap());
            let cell_a=PixelRect::new(0,0,512,512);
            {
                let prep=crate::object_image_mips::prepare_raster_tile(&red_blob,doc.composition().color.space,&r.device.source_samples).unwrap();
                let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
                Scene::decode_prepared_raster(r,&mut encoder,&red_blob,doc.composition().color.space,r.device.working_space(),prep,Class::Navigator).unwrap();
                let mut work=crate::test_support::work(false);
                scene.begin_frame();scene.scale_sources.prepare(r,frame_a,&[]);
                super::super::tests::prepare_fixture_frame(r,frame_a,&scene);nav_cache.prepare_graph(r,frame_a,&scene).unwrap();
                let reqs=nav_cache.region_sources(&scene,r,frame_a,cell_a,true);
                if !nav_cache.sources_ready(&scene,r,&reqs) {
                    let node=nav_cache.graph.content.clone().unwrap_or_else(||nav_cache.graph.root.clone().unwrap());
                    let handle=nav_cache.accept_parent(&mut scene,r,frame_a,cell_a,&reqs,0,true,std::slice::from_ref(&node),Root::Window,false,Class::Navigator,Class::Prefetch,crate::frame_demand::Allowance::Fresh,None,&mut encoder).unwrap().unwrap();
                    let streamed=nav_cache.stream_sources(&mut scene,r,frame_a,&mut encoder,&handle,&reqs,Class::Navigator,false,&mut work,None,None).unwrap();
                    assert!(matches!(streamed,super::sources::Streamed::Complete),"cell A Navigator inputs must finish streaming");
                    nav_cache.pages.lock().unwrap().finish_inputs(&handle);
                }
                r.uploads.finish(&encoder);encoder.submit(&r.queue);crate::test_support::complete(r);
            }
            assert!(nav_cache.pixels.inherited().is_some(),"preparing source inputs for cell A keeps inheritance cursor intact");
            let paused=r.compilation.batch();
            let compiled=std::mem::replace(&mut r.scene_pipelines.scale.half.project,Pipelines::new(&r.device).half.project);
            let mut commands=scene.scale_commands.take().unwrap_or_else(||RegionRecords::charged(r,&scene.tiers.gpu));
            commands.begin();
            let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
            let mut work=crate::test_support::work(false);
            scene.begin_frame();scene.scale_sources.prepare(r,frame_a,&[]);
            super::super::tests::prepare_fixture_frame(r,frame_a,&scene);nav_cache.prepare_graph(r,frame_a,&scene).unwrap();
            let reqs_a=nav_cache.region_sources(&scene,r,frame_a,cell_a,true);
            assert!(nav_cache.sources_ready(&scene,r,&reqs_a),"cell A inputs must be resident before pausing projection");
            let outcome=nav_cache.render_graph(&mut scene,r,frame_a,&mut Encoding {encoder:&mut encoder,commands:&mut commands,retained:0,budget:&mut work},Destination::Navigator);
            assert!(matches!(outcome,Err(GpuRasterError::NotReady)),"expected paused projection NotReady, got {outcome:?}");
            scene.scale_commands=Some(commands);r.navigator.cache=Some(nav_cache);r.scene=Some(scene);
            r.uploads.finish(&encoder);encoder.submit(&r.queue);crate::test_support::complete(r);
            r.scene_pipelines.scale.half.project=compiled;drop(paused);
            assert!(r.navigator.cache.as_ref().unwrap().pixels.committed_root().unwrap().submission().same(&before_sub));
            let after_a=navigator_texel(r,[64,64]);
            assert!(crate::test_support::max_error(&[after_a],&[before_a])>0.2,"failed Navigator direct compose must write cell A: before={before_a:?} after={after_a:?}");
            assert!(r.navigator.inherited().is_none(),"encoding a root write invalidates the inheritance cursor");
        }
        let dab_b=hdr_dab(700.,256.,&style,[0.05,0.1,0.95,1.]);
        let batch_b=tap(target,&style,3,&dab_b);
        let (texels,_)=step_twins("cell B change after Navigator root write NotReady",&mut twins,fit,std::slice::from_ref(&dab_b),std::slice::from_ref(&batch_b),0.22);
        assert_eq!(texels,[whole,whole],"Navigator root write before NotReady forces whole-root reduction");
    }

    #[test]
    fn direct_compose_records_damage_before_copy_cells_error() {
        let doc=super::super::tests::document_at([1024,512]);
        let target=doc.working.target.unwrap();
        let style=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen);
        let fit=view_frame(&doc,0.54,1024,512);
        let mut twins=[renderer(&doc),renderer(&doc)];
        settle_twins("initial settle",&mut twins,fit,0.);
        let warm=hdr_dab(600.,64.,&style,[0.5,0.5,0.5,1.]);
        let warm_batch=tap(target,&style,1,&warm);
        step_twins("warm brush",&mut twins,fit,std::slice::from_ref(&warm),std::slice::from_ref(&warm_batch),0.06);
        settle_twins("settle warm",&mut twins,fit,0.12);
        let whole=whole_texels(&twins[0]);

        let before_a=navigator_texel(&twins[0],[64,64]);
        let dab_a=hdr_dab(64.,64.,&style,[0.95,0.05,0.05,1.]);
        let batch_a=tap(target,&style,2,&dab_a);
        let frame_a=FramePacket {dabs:std::slice::from_ref(&dab_a),dab_batches:std::slice::from_ref(&batch_a),time_seconds:0.20,..fit};
        step_one(&mut twins[1],fit,std::slice::from_ref(&dab_a),std::slice::from_ref(&batch_a),0.20,true);
        {
            let r=&mut twins[0];
            let before_sub=r.scale_display.as_ref().unwrap().pixels.committed_root().unwrap().submission().clone();
            r.scale_display.as_ref().unwrap().evict_window(PixelRect::new(256,0,512,256));
            let paused=r.compilation.batch();
            let compiled=std::mem::replace(&mut r.scene_pipelines.scale.half.project,Pipelines::new(&r.device).half.project);
            r.submit_frame(frame_a,None,false,web_time::Instant::now()).unwrap();crate::test_support::complete(r);
            let (mut scene,mut cache)=(r.scene.take().unwrap(),r.scale_display.take().unwrap());
            let mut commands=scene.scale_commands.take().unwrap_or_else(||RegionRecords::charged(r,&scene.tiers.gpu));
            commands.begin();
            let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
            let mut work=crate::test_support::work(false);
            scene.prepare_signatures(r,frame_a).unwrap();cache.prepare_graph(r,frame_a,&scene).unwrap();
            let outcome=cache.render_graph(&mut scene,r,frame_a,&mut Encoding {encoder:&mut encoder,commands:&mut commands,retained:0,budget:&mut work},Destination::View);
            assert!(matches!(outcome,Err(GpuRasterError::NotReady)));
            scene.scale_commands=Some(commands);r.scale_display=Some(cache);r.scene=Some(scene);
            r.uploads.finish(&encoder);encoder.submit(&r.queue);crate::test_support::complete(r);
            assert!(r.scale_display.as_ref().unwrap().pixels.committed_root().unwrap().submission().same(&before_sub));
            assert!(r.scale_display.as_ref().unwrap().displays(PixelRect::new(0,0,256,256)));
            r.scene_pipelines.scale.half.project=compiled;drop(paused);
        }
        let dab_c=hdr_dab(600.,64.,&style,[0.05,0.1,0.95,1.]);
        let batch_c=tap(target,&style,3,&dab_c);
        let (texels,_)=step_twins("disjoint edit after copy_cells NotReady",&mut twins,fit,std::slice::from_ref(&dab_c),std::slice::from_ref(&batch_c),0.28);
        assert!(texels[0]>0 && texels[0]<whole,"Navigator inherits partially while covering cell A and cell C: {texels:?} / {whole}");
        assert!(crate::test_support::max_error(&[navigator_texel(&twins[0],[64,64])],&[before_a])>0.2);
        let [mip_partial,mip_oracle]=twins.each_ref().map(|r|float_pixels(r,&r.scale_display.as_ref().unwrap().pixels.next().unwrap().texture)
            .into_iter().map(|texel|texel.map(f32::to_bits)).collect::<Vec<_>>());
        assert_eq!(mip_partial,mip_oracle,"main next mip must cover cell A write encoded before copy_cells NotReady");
    }

    #[test]
    fn proof_only_abandonment_keeps_old_pixels_and_falls_back_to_full_bounds() {
        let doc=super::super::tests::document_at([1537,769]);
        let target=doc.working.target.unwrap();
        let style=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen);
        let fit=view_frame(&doc,0.5,1024,512);
        let mut r=renderer(&doc);
        settle_one(&mut r,fit,0.,false);
        let whole=whole_texels(&r);

        let dab=hdr_dab(300.,250.,&style,[0.8,0.2,0.1,1.]);
        let contact=DabBatch {stroke_id:layer_core::StrokeId(1),stroke_start:true,stroke_end:false,..crate::test_support::dab_batch(target,style.clone(),dab.bounds())};
        step_one(&mut r,fit,std::slice::from_ref(&dab),std::slice::from_ref(&contact),0.06,false);
        let (old_pixels,old_rev)=(pixels(&r),r.navigator.revision);
        let old_receipt=r.navigator.cache.as_ref().unwrap().pixels.committed_root().unwrap().submission().clone();
        let pen_up=empty_pen_up(target,&style,1);
        assert_eq!(step_one(&mut r,fit,&[],std::slice::from_ref(&pen_up),0.07,false),(0,false));

        let (proof_texels,proof_receipt)=refresh_once(&mut r,FramePacket {time_seconds:0.14,..fit},false);
        assert_eq!((proof_texels,r.navigator.revision),(0,old_rev));
        assert!(proof_receipt.discarded() && r.navigator.view().is_some() && r.navigator.pending() && pixels(&r)==old_pixels);
        assert!(r.navigator.cache.as_ref().unwrap().pixels.committed_root().unwrap().submission().same(&old_receipt));
        assert_eq!(step_one(&mut r,fit,&[],&[],0.20,false),(whole,true));
        assert!(!r.navigator.pending());
    }

    #[test]
    fn a_parked_navigator_inherits_a_complete_overview_while_display_prefetch_is_refused() {
        use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};
        use layer_render::{CanvasRenderer, FrameDemand};
        let extent = [4096, 4096];
        let mut doc = super::super::tests::document_at(extent);
        let descriptor = doc.composition().color.paint_descriptor();
        let raster = |rgba: [u8; 4]| {
            let mut buf = rgba.repeat((PAGE_SIZE * PAGE_SIZE) as usize);
            let tiles = (0..extent[0] / PAGE_SIZE).flat_map(|x| (0..extent[1] / PAGE_SIZE).map(move |y| [x, y])).map(|coordinate| {
                buf[0] = rgba[0].saturating_sub(coordinate[0] as u8);
                buf[1] = rgba[1].saturating_add(coordinate[1] as u8);
                (TileKey { plane: RasterPlane::Color, coordinate }, RasterTile::backed(TileBlob::encode(descriptor, &buf).unwrap()))
            }).collect();
            RasterRevision::backed(RasterData { tiles, ..Default::default() })
        };
        let SourceTarget::Paint(paint) = doc.working.target.unwrap() else { unreachable!() };
        doc.artwork.paint.get_mut(paint).unwrap().raster = raster([220, 20, 20, 255]);
        let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { host_default_bytes: Some(2 << 30), override_bytes: Some(2 << 30), ..Default::default() });
        let facts = layer_core::DeviceMemoryFacts { budget_bytes: Some(2 << 30), unified: false, ..Default::default() };
        let mut r = crate::memory::memory_tests::renderer_in_budget(doc.composition().color, facts, budget.clone()).unwrap();
        let (wake_tx, wake_rx) = std::sync::mpsc::channel();
        let wake_tx = std::sync::Mutex::new(wake_tx);
        r.set_preparation_wake(Arc::new(move || { let _ = wake_tx.lock().unwrap().send(()); }));

        let frame = view_frame(&doc, 0.5, 1280, 1024);
        submit_settled(&mut r, FramePacket { time_seconds: 0., ..frame });
        crate::test_support::complete(&r);
        assert!(pixels(&r).iter().all(|px| px[0] > 0.5 && px[2] < 0.2), "initial Navigator must show red");
        assert!(r.scale_display.as_ref().is_some_and(|d| d.overview.is_some()));

        budget.update_device(r.factory.memory_device(), layer_core::DeviceMemoryFacts { budget_bytes: Some(48 << 20), unified: false, ..Default::default() });
        r.publish_memory();
        budget.flush_reports();
        r.refresh_memory_limits();
        let non_decoded = r.scene_tiers.display.used().saturating_sub(r.source_tiles.borrow().gpu_bytes());
        let optional_cap = r.scene_tiers.display.limit().min(r.memory.display_owner().grant().gpu_bytes).saturating_sub(r.scene_tiers.display.floor());
        let _optional_full = r.scene_tiers.display.charge(optional_cap.saturating_sub(non_decoded).saturating_add(4 << 20));
        assert_eq!(r.scene_tiers.display.headroom(Class::Navigator), 0);

        let (mut edited, mut gated_a, mut gated_b) = (doc.clone(), doc.clone(), doc.clone());
        let blue = raster([20, 40, 230, 255]);
        let blue_data = blue.try_data().unwrap().unwrap();
        let key_a = TileKey { plane: RasterPlane::Color, coordinate: [15, 14] };
        let key_b = TileKey { plane: RasterPlane::Color, coordinate: [15, 15] };
        gated_a.artwork.paint.get_mut(paint).unwrap().raster = RasterRevision::backed(RasterData { tiles: [(key_a, blue_data.tiles[&key_a].clone())].into(), ..Default::default() });
        gated_b.artwork.paint.get_mut(paint).unwrap().raster = RasterRevision::backed(RasterData { tiles: [(key_b, blue_data.tiles[&key_b].clone())].into(), ..Default::default() });
        edited.artwork.paint.get_mut(paint).unwrap().raster = blue;
        let store_a = crate::test_support::GatedStore::new(&layer_core::Editor::new(gated_a).retained_tiles(), false);
        let store_b = crate::test_support::GatedStore::new(&layer_core::Editor::new(gated_b).retained_tiles(), false);
        let next = FramePacket { scene: edited.scene(), time_seconds: 0.01, ..frame };
        let drive = |r: &mut WgpuRasterizer, packet: FramePacket<'_>, stop_at_work: bool, done: &dyn Fn(&WgpuRasterizer) -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            let mut steps = 0usize;
            loop {
                if stop_at_work && done(r) { break; }
                match r.next_frame() {
                    FrameDemand::Animate | FrameDemand::Work => {
                        steps += 1;
                        assert!(steps < 256 && std::time::Instant::now() < deadline, "wake loop did not settle: {:?}", r.outstanding_terms());
                        crate::test_support::submit_ready(r, packet).unwrap();
                        crate::test_support::complete(r);
                    }
                    FrameDemand::WaitUntil(at) => {
                        let _ = wake_rx.recv_timeout(at.saturating_duration_since(web_time::Instant::now()).min(std::time::Duration::from_millis(200)));
                        while wake_rx.try_recv().is_ok() {}
                        assert!(std::time::Instant::now() < deadline, "wake loop timed out: {:?}", r.outstanding_terms());
                    }
                    FrameDemand::Wait if done(r) => break,
                    FrameDemand::Wait => {
                        let timed_out = wake_rx.recv_timeout(std::time::Duration::from_millis(500)).is_err();
                        while wake_rx.try_recv().is_ok() {}
                        if timed_out && (r.settled() || std::time::Instant::now() >= deadline) { break; }
                    }
                }
            }
        };

        crate::test_support::submit_ready(&mut r, next).unwrap();
        crate::test_support::complete(&r);
        drive(&mut r, next, false, &|_| store_a.gate.reads.load(std::sync::atomic::Ordering::Acquire) > 0
            && store_b.gate.reads.load(std::sync::atomic::Ordering::Acquire) > 0);
        store_a.gate.entered();
        store_b.gate.entered();
        while wake_rx.try_recv().is_ok() {}
        store_a.gate.release();
        wake_rx.recv_timeout(std::time::Duration::from_secs(5)).expect("releasing store_a wakes the host");
        drive(&mut r, next, false, &|r| r.navigator.cache().is_some_and(|nav| nav.refused(r, nav.plan.bounds)
            && nav.cells_demand(r, false).is_none() && nav.residual_demand(r, false).is_none()));
        {
            let nav = r.navigator.cache().unwrap();
            assert!(nav.refused(&r, nav.plan.bounds) && nav.cells_demand(&r, false).is_none() && nav.residual_demand(&r, false).is_none(),
                "Navigator's own cell must park under the tight budget: refused={} cells={:?} residual={:?} hr={} used={} gr={} fl={} terms={:?}",
                nav.refused(&r, nav.plan.bounds), nav.cells_demand(&r, false), nav.residual_demand(&r, false),
                r.scene_tiers.display.headroom(Class::Navigator), r.scene_tiers.display.used(),
                r.scene_tiers.display.grant(), r.scene_tiers.display.floor(), r.outstanding_terms());
            assert!(r.navigator.outstanding(&r).is_none() && r.next_frame() == FrameDemand::Wait);
        }

        while wake_rx.try_recv().is_ok() {}
        store_b.gate.release();
        wake_rx.recv_timeout(std::time::Duration::from_secs(5)).expect("releasing the overview tile wakes the host");
        crate::test_support::land_decodes(&r);
        let deferred = FramePacket { composite_all: true, time_seconds: 0.02, ..next };
        drive(&mut r, deferred, true, &|r| r.scale_display.as_ref().and_then(|d| d.overview.as_ref()).is_some_and(|ov| ov.complete && ov.ready_at(pages::Accuracy::Display)));
        {
            let disp = r.scale_display.as_ref().unwrap();
            let ov = disp.overview.as_ref().unwrap();
            let nav = r.navigator.cache().unwrap();
            assert!(ov.complete && ov.ready_at(pages::Accuracy::Display)
                && ov.pixels.committed_root().and_then(pages::CommittedImage::authored).is_some()
                && disp.pixels.committed_root().and_then(pages::CommittedImage::authored).is_none(),
                "overview must stamp itself complete while display's off-screen prefetch stays unstamped");
            assert!(nav.cells_demand(&r, false).is_none() && nav.residual_demand(&r, false).is_none(), "Navigator's own cell stays parked");
            assert_eq!(r.navigator.outstanding(&r), Some(crate::frame_demand::Outstanding::Runnable));
            assert_eq!(r.next_frame(), FrameDemand::Work);
        }

        let inherit = FramePacket { time_seconds: 0.02, ..next };
        drive(&mut r, inherit, true, &|r| !r.navigator.pending());
        assert!(!r.navigator.pending() && r.scale_display.as_ref().unwrap().pixels.committed_root().and_then(pages::CommittedImage::authored).is_none(),
            "Navigator must inherit the finished overview immediately while display prefetch is still unstamped");
        drive(&mut r, inherit, false, &|r| !r.navigator.pending() && r.settled());
        assert!(!r.navigator.pending() && r.navigator.content_revision().is_some() && r.next_frame() == FrameDemand::Wait);
        assert!(pixels(&r).iter().all(|px| px[2] > 0.5 && px[0] < 0.2), "Navigator must show blue at rest: {:?}", pixels(&r)[0]);
    }

    #[test]
    fn navigator_keeps_packed_u8_picture_until_new_paint() {
        use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};
        let mut doc = super::super::tests::document_at([1024, 512]);
        let descriptor = RasterPlane::Color.descriptor(doc.composition().color);
        let tile = RasterTile::backed(TileBlob::encode(descriptor, &[60, 120, 180, 255].repeat((PAGE_SIZE * PAGE_SIZE) as usize)).unwrap());
        let key0 = TileKey { plane: RasterPlane::Color, coordinate: [0, 0] };
        super::super::tests::paint_mut(&mut doc, 0).raster = RasterRevision::backed(RasterData {
            tiles: BTreeMap::from([(key0, tile.clone())]).into(), ..Default::default()
        });
        let mut r = renderer(&doc);
        settle_one(&mut r, view_frame(&doc, 0.5, 512, 256), 0., false);
        assert!(r.navigator.inherited().is_some() && !r.navigator.pending());
        let before_rev = r.navigator.revision;
        let before_graphs = RENDER_GRAPHS.with(std::cell::Cell::get);

        let (canonical, comparison) = RasterTile::pending_from_live(descriptor, tile.content_version());
        let mut comparison = Some(comparison);
        super::super::tests::paint_mut(&mut doc, 0).raster = RasterRevision::backed(RasterData {
            tiles: BTreeMap::from([(key0, canonical)]).into(), ..Default::default()
        });
        for resolved in [false, true] {
            if resolved { comparison.take().unwrap().resolve(true).unwrap(); }
            let frame = FramePacket { time_seconds: if resolved { 0.14 } else { 0.08 }, ..view_frame(&doc, 0.5, 512, 256) };
            let scene = r.scene.take().unwrap();
            scene.prepare_signatures(&r, frame).unwrap();
            r.scene = Some(scene);
            assert!(r.scale_display.as_ref().unwrap().current_window(r.navigator.cache.as_ref().unwrap(), pages::Accuracy::Exact).is_none(), "no exact producer for packed={resolved}");
            assert!(!r.navigator.pending(), "packing alone must not pend Navigator, resolved={resolved}");
            assert!(r.navigator.outstanding(&r).is_none(), "packing alone must not demand Navigator work, resolved={resolved}");
            assert_eq!(r.navigator.content_revision(), Some((doc.scene().owner(), doc.scene().revision())));
            let (texels, _) = refresh_once(&mut r, frame, true);
            assert_eq!((texels, r.navigator.revision, RENDER_GRAPHS.with(std::cell::Cell::get)), (0, before_rev, before_graphs));
            assert!(!r.navigator.cache.as_ref().unwrap().presented_matches_expected(), "exact match still fails, resolved={resolved}");
        }

        let red = RasterTile::backed(TileBlob::encode(descriptor, &[240, 20, 20, 255].repeat((PAGE_SIZE * PAGE_SIZE) as usize)).unwrap());
        super::super::tests::paint_mut(&mut doc, 0).raster = RasterRevision::backed(RasterData {
            tiles: BTreeMap::from([(key0, red)]).into(), ..Default::default()
        });
        let next = FramePacket { time_seconds: 0.22, ..view_frame(&doc, 0.5, 512, 256) };
        let scene = r.scene.take().unwrap();
        scene.prepare_signatures(&r, next).unwrap();
        r.scene = Some(scene);
        assert!(r.navigator.pending() && r.navigator.content_revision().is_none(), "new paint must pend Navigator");
        settle_one(&mut r, next, 0.22, false);
        assert!(r.navigator.revision > before_rev && !r.navigator.pending());
        assert!(r.navigator.cache.as_ref().unwrap().presented_matches_expected());
        assert!(navigator_texel(&r, [64, 64])[0] > 0.7);

        let mut small = super::super::tests::document_at([512, 512]);
        let small_desc = RasterPlane::Color.descriptor(small.composition().color);
        let tile0 = RasterTile::backed(TileBlob::encode(small_desc, &[60, 120, 180, 255].repeat((PAGE_SIZE * PAGE_SIZE) as usize)).unwrap());
        let tile1 = RasterTile::backed(TileBlob::encode(small_desc, &[60, 180, 120, 255].repeat((PAGE_SIZE * PAGE_SIZE) as usize)).unwrap());
        let key1 = TileKey { plane: RasterPlane::Color, coordinate: [1, 0] };
        super::super::tests::paint_mut(&mut small, 0).raster = RasterRevision::backed(RasterData {
            tiles: BTreeMap::from([(key0, tile0.clone()), (key1, tile1)]).into(), ..Default::default()
        });
        let mut sr = renderer(&small);
        settle_one(&mut sr, view_frame(&small, 0.5, 256, 256), 0., false);
        assert_eq!((sr.scale_display.as_ref().unwrap().plan.level, sr.navigator.cache.as_ref().unwrap().plan.level), (1, 0));
        assert!(!sr.navigator.pending());
        let (small_rev, small_graphs) = (sr.navigator.revision, RENDER_GRAPHS.with(std::cell::Cell::get));

        let (repacked0, cmp0) = RasterTile::pending_from_live(small_desc, tile0.content_version());
        cmp0.resolve(true).unwrap();
        let red1 = RasterTile::backed(TileBlob::encode(small_desc, &[240, 20, 20, 255].repeat((PAGE_SIZE * PAGE_SIZE) as usize)).unwrap());
        let red1_blob = red1.try_backing().unwrap().unwrap();
        super::super::tests::paint_mut(&mut small, 0).raster = RasterRevision::backed(RasterData {
            tiles: BTreeMap::from([(key0, repacked0), (key1, red1)]).into(), ..Default::default()
        });
        let prep = crate::object_image_mips::prepare_raster_tile(&red1_blob, small.composition().color.space, &sr.device.source_samples).unwrap();
        let ws = sr.device.working_space();
        let mut enc = crate::submission::CommandEncoder::new(&sr.device, &Default::default());
        Scene::decode_prepared_raster(&mut sr, &mut enc, &red1_blob, small.composition().color.space, ws, prep, Class::Navigator).unwrap();
        sr.uploads.finish(&enc);
        enc.submit(&sr.queue);
        crate::test_support::complete(&sr);
        let mixed = FramePacket { time_seconds: 0.08, ..view_frame(&small, 0.5, 256, 256) };
        let mut scene = sr.scene.take().unwrap();
        scene.prepare_scale_sources(&sr, mixed, &[]);
        scene.prepare_signatures(&sr, mixed).unwrap();
        sr.scene = Some(scene);
        assert!(sr.scale_display.as_ref().unwrap().current_window(sr.navigator.cache.as_ref().unwrap(), pages::Accuracy::Display).is_none());
        assert!(sr.navigator.pending());
        refresh_once(&mut sr, mixed, true);
        assert_eq!(RENDER_GRAPHS.with(std::cell::Cell::get), small_graphs + 1);
        assert_eq!(sr.navigator.revision, small_rev + 1, "standalone mixed refresh must advance revision");
        assert!(navigator_texel(&sr, [320, 64])[0] > 0.7, "new paint must be visible");
        assert!(!sr.navigator.pending() && sr.navigator.outstanding(&sr).is_none());
        assert_eq!(sr.navigator.content_revision(), Some((small.scene().owner(), small.scene().revision())));
    }

    #[test]
    fn navigator_closes_deferred_contact_and_tip_removal_from_packed_main_window() {
        use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileKey};
        let doc = super::super::tests::document_at([1537, 769]);
        let extent = doc.composition().size;
        let target = doc.working.target.unwrap();
        let style = crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen);
        let fit = view_frame(&doc, 0.5, 1024, 512);
        let mut r = renderer(&doc);
        settle_one(&mut r, fit, 0., false);
        let whole = whole_texels(&r);
        let before_dab2 = navigator_texel(&r, [600, 250]);
        let before_tip = navigator_texel(&r, [1100, 500]);

        let dab1 = hdr_dab(300., 250., &style, [0.95, 0.05, 0.05, 1.]);
        let tip = hdr_dab(1100., 500., &style, [0.05, 0.05, 0.95, 1.]);
        let b1 = DabBatch { stroke_id: layer_core::StrokeId(1), stroke_start: true, stroke_end: false, first_dab: 0, dab_count: 1, ..crate::test_support::dab_batch(target, style.clone(), dab1.bounds()) };
        let b_tip = DabBatch { kind: DabBatchKind::Preview, stroke_id: layer_core::StrokeId(1), stroke_start: false, stroke_end: false, first_dab: 1, dab_count: 1, ..crate::test_support::dab_batch(target, style.clone(), tip.bounds()) };
        step_one(&mut r, fit, &[dab1, tip], &[b1, b_tip.clone()], 0.06, false);
        assert!(r.scale_display.as_ref().unwrap().contact_id().is_some());
        assert!(navigator_texel(&r, [1100, 500])[2] > before_tip[2] + 0.3, "predicted tip appears on Navigator during contact");

        let dab2 = hdr_dab(600., 250., &style, [0.05, 0.95, 0.05, 1.]);
        let b2 = DabBatch { stroke_id: layer_core::StrokeId(1), stroke_start: false, stroke_end: false, first_dab: 0, dab_count: 1, ..crate::test_support::dab_batch(target, style.clone(), dab2.bounds()) };
        assert_eq!(step_one(&mut r, fit, &[dab2, tip], &[b2, b_tip], 0.08, false).0, 0, "last dab inside 50 ms throttle is deferred");
        assert_eq!(step_one(&mut r, fit, &[], &[empty_pen_up(target, &style, 1)], 0.09, false).0, 0, "pen-up inside 50 ms throttle leaves Navigator deferred");
        assert!(r.scale_display.as_ref().unwrap().contact_id().is_none(), "main window closed contact and keyed post-exit cells");
        assert!(crate::test_support::max_error(&[navigator_texel(&r, [600, 250])], &[before_dab2]) < 0.02);
        assert!(navigator_texel(&r, [1100, 500])[2] > before_tip[2] + 0.3);

        let descriptor = RasterPlane::Color.descriptor(doc.composition().color);
        let live_contents = &r.raster.as_ref().unwrap().targets[&target].contents;
        let live_versions = live_contents.versions();
        let mut tiles = BTreeMap::new();
        for coordinate in page_coordinates(PixelRect::full(extent)) {
            if !live_versions.authored(RasterPlane::Color, coordinate) { continue; }
            let key = TileKey { plane: RasterPlane::Color, coordinate };
            let (tile, comparison) = RasterTile::pending_from_live(descriptor, live_contents.version(key));
            comparison.resolve(true).unwrap();
            tiles.insert(key, tile);
        }
        assert!(!tiles.is_empty());
        let mut packed_doc = doc.clone();
        super::super::tests::paint_mut(&mut packed_doc, 0).raster = RasterRevision::backed(RasterData { tiles: tiles.into(), ..Default::default() });
        let packed_frame = FramePacket { scene: packed_doc.scene(), time_seconds: 0.14, ..fit };
        let scene = r.scene.take().unwrap();
        scene.prepare_signatures(&r, packed_frame).unwrap();
        r.scene = Some(scene);
        assert!(r.scale_display.as_ref().unwrap().current_window(r.navigator.cache.as_ref().unwrap(), pages::Accuracy::Exact).is_none(), "exact current_window misses the packed main window");
        assert!(r.navigator.pending(), "old derived contact picture must still close contact");

        let before_graphs = RENDER_GRAPHS.with(std::cell::Cell::get);
        let (texels, _) = refresh_once(&mut r, packed_frame, true);
        assert_eq!(RENDER_GRAPHS.with(std::cell::Cell::get), before_graphs, "closing contact from packed main window uses zero standalone graph calls");
        assert!(texels > 0 && texels < whole, "only the damaged rectangle reduces into Navigator: {texels} / {whole}");
        assert!(navigator_texel(&r, [600, 250])[1] > before_dab2[1] + 0.3, "deferred last dab reached Navigator");
        assert!(crate::test_support::max_error(&[navigator_texel(&r, [1100, 500])], &[before_tip]) < 0.02, "removed predicted tip disappeared from Navigator");
        assert!(!r.navigator.pending());
        assert_eq!(r.navigator.content_revision(), Some((packed_doc.scene().owner(), packed_doc.scene().revision())));
        assert!(!r.navigator.cache.as_ref().unwrap().presented_matches_expected());
    }
}
