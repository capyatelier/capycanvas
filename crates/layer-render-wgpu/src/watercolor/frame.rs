use super::wet::{painting, preview_batch_support, simulated, tile_grid, Context, Op, Plan, StrokeRecord, Watermark, Writes, PAGE_BYTES};
use super::timeline::MAX_STEPS_PER_FRAME;
use super::{Finish, WetLayer};
use crate::{frame_demand, paper, prepared_raster_output, source_access, submission::{CommandEncoder, WashClock, WashMark}, GpuRasterError, PixelRect, RasterOutput, WgpuRasterizer, PAGE_SIZE};
use layer_core::{raster::{RasterPlane, TileKey, MAX_PUBLICATION_BYTES}, ProjectLimits, SceneView, SourceTarget, StrokeId};
use layer_render::{DabBatch, DabBatchKind, DabStyle, FramePacket};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

const PAGE: wgpu::Extent3d = wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 };

fn contacts<'a>(packet: FramePacket<'a>, batch: &DabBatch) -> &'a [layer_render::Dab] {
    packet.dabs.get(batch.first_dab as usize..(batch.first_dab + batch.dab_count) as usize).unwrap_or_default()
}

#[derive(Default)]
struct Wash { context: Option<Context>, existing: bool, added: BTreeSet<[u32; 2]>, fresh: BTreeSet<[u32; 2]>, injected: bool }

pub(crate) struct Room { tiles: usize, pub bytes: u64, durable: BTreeSet<(SourceTarget, [u32; 2])>, captured: BTreeSet<(SourceTarget, TileKey)> }
impl Room {
    pub(crate) fn admits(&mut self, target: SourceTarget, tile: [u32; 2], bytes: u64) -> bool {
        let key = (target, TileKey { plane: RasterPlane::Color, coordinate: tile });
        let tiles = usize::from(!self.durable.contains(&(target, tile)));
        let bytes = if self.captured.contains(&key) { 0 } else { bytes };
        if tiles > self.tiles || bytes > self.bytes { return false; }
        (self.tiles, self.bytes) = (self.tiles - tiles, self.bytes - bytes);
        self.durable.insert((target, tile));
        self.captured.insert(key);
        true
    }
}

pub(crate) struct Legacy {
    target: SourceTarget,
    style: Option<crate::WatercolorLayerStyle>,
    wetness: Vec<crate::WatercolorWetnessPage>,
    coverage: Vec<([u32; 2], Option<StrokeId>, Option<crate::MaterialState>)>,
}

#[derive(Default)]
pub(crate) struct WashFlights(Vec<(crate::submission::Submission, [u32; 3])>);

impl WashFlights {
    pub(crate) fn busy(&self) -> bool { self.0.iter().any(|(receipt, _)| receipt.pending()) }

    pub(crate) fn full(&self) -> bool { self.0.iter().filter(|(receipt, _)| receipt.pending()).nth(1).is_some() }

    pub(crate) fn admits(&self, load: [u32; 3]) -> bool {
        let [groups, visits, pages] = self.0.iter().filter(|(receipt, _)| receipt.pending()).fold(load, |sum, (_, cost)| std::array::from_fn(|i| sum[i] + cost[i]));
        groups <= CommandEncoder::WASH_GROUPS && visits <= CommandEncoder::WASH_VISITS
            && pages <= CommandEncoder::WASH_PAGES
    }

    pub(crate) fn adopt(&mut self, previous: &mut Self) {
        self.0.append(&mut previous.0);
        self.0.retain(|(receipt, _)| receipt.pending());
    }

    pub(crate) fn issued(&mut self, receipt: crate::submission::Submission, load: [u32; 3]) {
        self.0.retain(|(receipt, _)| receipt.pending());
        self.0.push((receipt, load));
    }
}

pub(crate) struct WashBudget {
    share: f64,
    flights: std::collections::VecDeque<(f64, Vec<Arc<WashMark>>)>,
    clock: WashClock,
}

impl WashBudget {
    pub(crate) fn new(clock: WashClock) -> Self {
        Self { share: 1., flights: Default::default(), clock }
    }
    pub(crate) fn set_clock(&mut self, clock: WashClock) { self.clock = clock; }
}

impl WashBudget {
    const MOST: [u32; 2] = [CommandEncoder::WASH_GROUPS, CommandEncoder::WASH_VISITS];
    const LEAST: f64 = 1. / 1024.;
    const MEANINGFUL: f64 = 1. / 32.;
    const GROW_BELOW: f64 = 0.4;
    const GROWTH: f64 = 4.;

    pub(crate) fn limit(&self) -> [u32; 2] { Self::MOST.map(|most| ((f64::from(most) * self.share) as u32).max(1)) }

    pub(crate) fn limit_wash(&self, encoder: &mut CommandEncoder) { encoder.limit_wash(self.limit(), self.clock.clone()); }

    fn share_of(load: [u32; 2]) -> f64 {
        (f64::from(load[0]) / f64::from(Self::MOST[0])).max(f64::from(load[1]) / f64::from(Self::MOST[1]))
    }

    pub(crate) fn time(&mut self, encoder: &CommandEncoder) {
        let marks = encoder.wash_marks();
        if !marks.is_empty() { self.flights.push_back((Self::share_of(encoder.wash_load()), marks)); }
    }

    pub(crate) fn settle(&mut self, period_ns: u64) {
        while let Some(charged) = self.flights.front().and_then(|(_, marks)| marks.iter().map(|mark| mark.charged()).collect::<Option<Vec<_>>>()?.into_iter().max()) {
            let (share, _) = self.flights.pop_front().unwrap();
            self.observe(charged, share, period_ns);
        }
    }

    pub(crate) fn observe(&mut self, gpu_ns: u64, carried: f64, period_ns: u64) {
        if carried >= self.share * Self::MEANINGFUL {
            let (period, charge) = (period_ns as f64, gpu_ns.max(1) as f64);
            self.share = if gpu_ns > period_ns { (self.share * period / charge).max(self.share / 2.) }
                else if charge < period * Self::GROW_BELOW { (carried * period * Self::GROW_BELOW / charge).clamp(self.share, self.share * Self::GROWTH) }
                else { self.share }.clamp(Self::LEAST, 1.);
        }
        crate::performance_trace::counter(c"Capy wash cap visits", u64::from(self.limit()[1]));
        crate::performance_trace::counter(c"Capy wash charged ns", gpu_ns);
    }

    pub(crate) fn adopt(&mut self, previous: &Self) { (self.share, self.clock) = (previous.share, previous.clock.clone()); }
}

pub(crate) struct WashWork {
    encoder: CommandEncoder,
    begun: web_time::Instant,
    timed: Option<u64>,
    drawn: layer_render::DrawnInk,
    endings: Vec<(SourceTarget, Option<layer_core::raster::RasterIdentity>)>,
}

impl WashWork {
    pub(crate) fn new(encoder: CommandEncoder, begun: web_time::Instant, timed: Option<u64>, mut drawn: layer_render::DrawnInk, packet: FramePacket<'_>) -> Self {
        drawn.record(packet);
        Self { encoder, begun, timed, drawn, endings: Vec::new() }
    }
}

impl WgpuRasterizer {
    pub(crate) fn finish_wash_at(&mut self, target: SourceTarget, revision: Option<layer_core::raster::RasterIdentity>) {
        if let Some(work) = &mut self.wash_work { work.endings.push((target, revision)); }
        else if let Some(revision) = revision { self.wet.end_at(target, revision); }
        else { self.wet.forget(target); }
    }

    fn retired_wash(&mut self) -> GpuRasterError {
        self.device.loss().report("GPU device service retired".into());
        self.abandon_wet();
        self.settle_device_loss();
        self.device.loss().error().unwrap().clone()
    }

    pub(crate) fn wash_slot_open(&self) -> bool {
        if !self.wash_flights.full() { return true; }
        if let Some(wake) = &self.preparation_wake { self.device.on_next_completion(wake); }
        !self.wash_flights.full()
    }

    pub(crate) fn wash_drain_ready(&self) -> bool {
        self.background_ready.load(std::sync::atomic::Ordering::Acquire) && self.wash_work.as_ref().is_some_and(|work|
            work.encoder.ordinary_wash().map_or_else(|| !self.wash_flights.busy(), |load| self.wash_flights.admits(load)))
    }

    pub(crate) fn advance_wash_work(&mut self) -> Result<(), GpuRasterError> {
        self.wash_budget.settle(self.wet.period_ns());
        if !self.wash_drain_ready() { return Ok(()); }
        let Some(mut work) = self.wash_work.take() else { return Ok(()) };
        if work.encoder.needs_wash_drain() && let Some(prefix) = work.encoder.take_prefix(&self.device) {
            self.hold_background(false, &prefix);
            self.wash_budget.time(&prefix);
            self.last_submission = Some(prefix.submit(&self.queue)
                .ok_or_else(|| self.retired_wash())?);
            self.wash_work = Some(work);
        } else {
            let load = if let Some(load) = work.encoder.ordinary_wash() { load } else {
                self.hold_background(false, &work.encoder);
                [CommandEncoder::WASH_GROUPS, CommandEncoder::WASH_VISITS, CommandEncoder::WASH_PAGES]
            };
            self.wash_flights.issued(work.encoder.submission(), load);
            self.wash_budget.time(&work.encoder);
            self.last_submission = Some(self.submit_observed(work.encoder, work.begun, work.timed).map_err(|_| self.retired_wash())?);
            self.drawn = work.drawn;
            self.accept_wet();
            self.abandon_wet();
            for (target, revision) in work.endings { self.finish_wash_at(target, revision); }
            self.telemetry.submitted(&self.queue);
            self.metrics.submissions = self.metrics.submissions.saturating_add(1);
        }
        Ok(())
    }

    fn restart_at(&self, packet: FramePacket<'_>, target: SourceTarget) -> Option<Op> {
        if let Some((_, root)) = packet.restore_rasters.iter().find(|(restored, _)| *restored == target) {
            let revision = root.identity();
            let resume = self.wet.restore_input(target, revision, packet.scene.target_extent(target)).is_some_and(|saved| {
                !self.transform_preview.iter().any(|p| p.contains(target))
                    && packet.dab_batches.iter().find(|b| b.target == target && b.kind != DabBatchKind::Preview)
                        .is_none_or(|batch| simulated(batch) && saved.state.context == Context::of(&batch.style))
            });
            return Some(Op::Restore(target, revision, resume));
        }
        let live = self.wet.target(target).is_some_and(|wet| !wet.ended) && !self.resets(packet);
        self.root_changed(packet.scene, target).then_some(if live { Op::Disown(target) } else { Op::Drop(target) })
    }

    fn resets(&self, packet: FramePacket<'_>) -> bool { packet.reset_layers || packet.document_extent != self.document_extent }

    fn legacy_at(&self, packet: FramePacket<'_>, target: SourceTarget) -> Option<crate::scene::Settlement> {
        let extent = packet.scene.target_extent(target);
        let Some(data) = self.installed_raster(packet, target) else {
            return self.paint_layers.iter().any(|layer| layer.id == target && layer.watercolor.is_some())
                .then(|| crate::scene::Scene::legacy_settlement(self, target, extent));
        };
        let wetness = data.tiles.keys().filter(|key| key.plane == RasterPlane::WatercolorWetness).map(|key| key.coordinate);
        data.watercolor.is_some().then(|| crate::scene::Settlement::of(target, wetness, extent))
    }

    fn held(&self, target: SourceTarget, wash: &Wash) -> BTreeSet<[u32; 2]> {
        let existing = self.wet.target(target).filter(|_| wash.existing).into_iter().flat_map(|wet| wet.layer.tiles());
        existing.chain(wash.added.iter().copied()).collect()
    }

    fn holds(&self, target: SourceTarget, wash: &Wash, tile: [u32; 2]) -> bool {
        wash.added.contains(&tile) || wash.existing && self.wet.owns(target, tile)
    }

    pub(crate) fn growth_room(&self, packet: FramePacket<'_>, held: &BTreeMap<SourceTarget, BTreeSet<[u32; 2]>>) -> Room {
        let scene = packet.scene;
        let wash = held.iter().flat_map(|(&target, tiles)| tiles.iter().map(move |&coordinate| (target, TileKey { plane: RasterPlane::Color, coordinate })));
        let written = packet.dab_batches.iter().filter(|batch| batch.kind != DabBatchKind::Preview && !simulated(batch)).flat_map(|batch| {
            let plane = if batch.target.is_coverage() { RasterPlane::Mask } else { RasterPlane::Color };
            crate::page_coordinates(crate::batch_pixel_rect(batch, scene.target_extent(batch.target))).map(move |coordinate| (batch.target, TileKey { plane, coordinate }))
        });
        let reached: BTreeSet<_> = wash.chain(written).collect();
        let mut stored = BTreeSet::new();
        for target in reached.iter().map(|&(target, _)| target).collect::<BTreeSet<_>>() {
            let data = scene.raster(target).and_then(|root| root.try_data()).and_then(Result::ok).or_else(|| self.native_backing(target).cloned());
            stored.extend(data.iter().flat_map(|data| data.tiles.keys()).map(|&key| (target, key)));
        }
        let used = scene.saved_tiles().saturating_add(reached.difference(&stored).count());
        let durable = stored.iter().chain(&reached).filter(|(_, key)| key.plane == RasterPlane::Color).map(|&(target, key)| (target, key.coordinate)).collect();
        let mut roots = source_access::pending_roots(scene);
        for &target in held.keys() { roots.entry(target).or_insert(scene); }
        let captured = self.native_output_keys(&roots, reached.iter().copied());
        let bytes = self.native_output_bytes(&roots, &captured).map_or(0, |(bytes, _)| MAX_PUBLICATION_BYTES.saturating_sub(bytes));
        Room { tiles: ProjectLimits::default().tile_capacity().saturating_sub(used), bytes, durable, captured }
    }

    pub(crate) fn plan_wet(&self, packet: FramePacket<'_>, settling: bool) -> Plan {
        let mut plan = Plan { ready: true, settling, ..Default::default() };
        if settling { return plan; }
        let (mut outputs, mut required) = (BTreeSet::new(), BTreeSet::new());
        let restarts: BTreeMap<_, _> = self.wet.targets().keys().copied().chain(self.wet.marked()).chain(packet.restore_rasters.iter().map(|(target, _)| *target)
            .filter(|target| matches!(target, SourceTarget::Paint(_)))).filter_map(|target| Some((target, self.restart_at(packet, target)?))).collect();
        let restarted: BTreeSet<_> = restarts.keys().copied().collect();
        let mut marks: BTreeMap<SourceTarget, Option<Watermark>> = restarts.iter()
            .map(|(&target, op)| (target, self.wet.watermark(target).filter(|_| matches!(op, Op::Disown(_))).map(|mark| Watermark { closed: true, ..mark }))).collect();
        for (&target, op) in &restarts {
            if let Op::Restore(_, revision, true) = op
                && let Some(saved) = self.wet.restore_input(target, *revision, packet.scene.target_extent(target)) {
                marks.insert(target, saved.mark);
                if packet.dab_batches.iter().any(|b| b.target == target && b.kind == DabBatchKind::Persistent) {
                    outputs.extend(saved.fields.tiles.iter().map(|&tile| (target, tile)));
                }
            }
        }
        plan.ops.extend(restarts.into_values().map(|op| (0, op)));
        let (mut washes, mut ended) = (BTreeMap::new(), BTreeSet::new());
        for (&target, wet) in self.wet.targets().iter().filter(|(target, _)| !restarted.contains(*target)) {
            if wet.ended { ended.insert(target); continue; }
            washes.insert(target, Wash { context: Some(wet.state.context.clone()), existing: true, ..Default::default() });
        }
        let backstop = |plan: &mut Plan, outputs: &mut BTreeSet<_>, marks: &mut BTreeMap<_, Option<Watermark>>, washes: &mut BTreeMap<SourceTarget, Wash>, position: usize, target: SourceTarget| {
            let Some(wash) = washes.remove(&target) else { return };
            outputs.extend(self.held(target, &wash).into_iter().map(|tile| (target, tile)));
            plan.ops.push_back((position, Op::Backstop(target)));
            let mark = marks.entry(target).or_insert_with(|| self.wet.watermark(target));
            *mark = mark.map(|mark| Watermark { closed: true, ..mark });
        };
        let moved = self.transform_preview.iter().flat_map(|preview| preview.targets.iter().map(|entry| entry.target));
        for target in moved.collect::<Vec<_>>() { backstop(&mut plan, &mut outputs, &mut marks, &mut washes, 0, target); }
        let mut legacy = BTreeSet::new();
        let mut coalescing: Option<(SourceTarget, Context)> = None;
        let mut preview_strokes: BTreeMap<SourceTarget, BTreeMap<StrokeId, StrokeRecord>> = BTreeMap::new();
        for (index, batch) in packet.dab_batches.iter().enumerate() {
            let target = batch.target;
            if !simulated(batch) {
                if batch.kind != DabBatchKind::Preview {
                    coalescing = None;
                    preview_strokes.remove(&target);
                    backstop(&mut plan, &mut outputs, &mut marks, &mut washes, index, target);
                }
                continue;
            }
            if batch.kind != DabBatchKind::Persistent { continue; }
            let context = Context::of(&batch.style);
            let prior = marks.get(&target).copied().unwrap_or_else(|| self.wet.watermark(target));
            let writes = Watermark::admit(prior, batch).is_ok_and(|(skip, _)| contacts(packet, batch).len() > skip);
            if writes && washes.get(&target).is_some_and(|wash: &Wash| wash.context.as_ref() != Some(&context)) {
                coalescing = None;
                preview_strokes.remove(&target);
                backstop(&mut plan, &mut outputs, &mut marks, &mut washes, index, target);
            }
            if writes && ended.remove(&target) {
                coalescing = None;
                preview_strokes.remove(&target);
                plan.ops.push_back((index, Op::Close(target)));
            }
            if legacy.insert(target) && let Some(settlement) = self.legacy_at(packet, target) {
                coalescing = None;
                outputs.extend(settlement.outputs().iter().map(|&tile| (target, tile)));
                required.extend(settlement.reads().iter().map(|&tile| (target, tile)));
                plan.ops.push_back((index, Op::Settle(Box::new(settlement))));
            }
            let mark = marks.entry(target).or_insert_with(|| self.wet.watermark(target));
            let prev_mark = *mark;
            let skip = match Watermark::admit(prev_mark, batch) {
                Ok((skip, next)) => { *mark = Some(next); skip }
                Err(error) => { plan.failure.get_or_insert(error); continue; }
            };
            let dabs = contacts(packet, batch).get(skip..).unwrap_or_default();
            let closed_edge = batch.stroke_end
                && (prev_mark.is_some_and(|m| m.stroke == batch.stroke_id && !m.closed) || !dabs.is_empty());
            let wash = washes.entry(target).or_insert_with(|| Wash { context: Some(context.clone()), ..Default::default() });
            wash.injected |= !dabs.is_empty();
            let grid = tile_grid(packet.scene.target_extent(target));
            let strokes = preview_strokes.entry(target).or_insert_with(|| {
                self.wet.target(target).filter(|_| wash.existing).map_or_else(BTreeMap::new, |wet| wet.strokes.clone())
            });
            let (alloc, bake) = preview_batch_support(strokes, batch, dabs, grid, self.wet.pitch());
            if !alloc.is_empty() && closed_edge { wash.injected = true; }
            let fresh: Vec<_> = alloc.into_iter().filter(|tile| !self.holds(target, wash, *tile)).collect();
            wash.added.extend(fresh);
            wash.fresh.extend(bake);
            if closed_edge
                && let Some(wet) = self.wet.target(target).filter(|_| wash.existing)
            {
                let bead_alloc = wet.open_bead_tiles(batch.stroke_id, 0.0);
                if !bead_alloc.is_empty() {
                    wash.injected = true;
                    for tile in bead_alloc {
                        if !self.holds(target, wash, tile) {
                            wash.added.insert(tile);
                        }
                    }
                    wash.fresh.extend(wet.open_bead_tiles(batch.stroke_id, wet.layer.pitch().bake_margin()));
                }
            }
            if coalescing.as_ref().is_some_and(|(last_target, last_context)| *last_target == target && *last_context == context)
                && let Some((pos, Op::Inject(items))) = plan.ops.back_mut()
            {
                *pos = index;
                items.push((index, skip));
            } else {
                plan.ops.push_back((index, Op::Inject(vec![(index, skip)])));
            }
            coalescing = Some((target, context));
        }
        let pending = if washes.is_empty() { BTreeMap::new() } else { source_access::pending_roots(packet.scene) };
        let (mut paced, mut room) = (Vec::new(), None);
        let holding: BTreeMap<_, _> = washes.iter().map(|(&target, wash)| (target, self.held(target, wash))).collect();
        for (target, wash) in washes {
            let current = self.wet.target(target).filter(|_| wash.existing);
            let held = &holding[&target];
            let unread: Vec<_> = current.into_iter().flat_map(|wet| wet.unread()).collect();
            let mut growth: Vec<_> = current.filter(|_| packet.commit_rasters).into_iter().flat_map(|wet| wet.requested()).filter(|tile| !held.contains(tile)).collect();
            if !growth.is_empty() {
                let room = room.get_or_insert_with(|| self.growth_room(packet, &holding));
                growth.retain(|&tile| room.admits(target, tile, self.native_key_bytes(packet.scene, target, TileKey { plane: RasterPlane::Color, coordinate: tile })));
            }
            let capture = pending.get(&target).filter(|_| packet.commit_rasters).and_then(|scene| scene.raster(target)).filter(|root| !self.wet.flushed(target, root)).cloned();
            let reset = self.resets(packet) && current.is_some();
            let inked: BTreeSet<_> = wash.fresh.intersection(held).copied().collect();
            let tiles = if reset || capture.is_some() { held.clone() } else { inked.clone() };
            if tiles.len() < held.len() && packet.commit_rasters && !self.wet.leased(target) {
                let ahead = if wash.injected || current.is_some_and(|wet| !wet.frozen) { MAX_STEPS_PER_FRAME } else { 0 };
                let frame = self.wet.frames();
                paced.extend(held.iter().filter(|tile| !inked.contains(*tile)).filter_map(|&tile| match current {
                    None => Some((u64::MAX, f32::INFINITY, 0, target, tile)),
                    Some(wet) => Some((wet.overdue(tile, frame).unwrap_or(u64::MAX), wet.due(tile, ahead, frame)?,
                        wet.state.written.get(&tile).map_or(0, |written| written.projection), target, tile)),
                }));
            }
            let extent = packet.scene.target_extent(target);
            let added: Vec<[u32; 2]> = wash.added.iter().copied().collect();
            if current.is_none() && !added.is_empty() {
                plan.cold_tiles.insert(target, added.clone());
            }
            let atlas = |tiles: &[[u32; 2]]| if tiles.is_empty() { 0 } else {
                current.map_or_else(|| WetLayer::atlas_bytes(extent, tiles, self.wet.pitch()), |wet| wet.layer.growth_bytes(tiles))
            };
            let base_atlas = atlas(&added);
            plan.bytes += base_atlas + PAGE_BYTES * added.len() as u64;
            if !growth.is_empty() {
                let both: Vec<[u32; 2]> = added.iter().copied().chain(growth.iter().copied()).collect();
                plan.growth += atlas(&both).saturating_sub(base_atlas) + PAGE_BYTES * growth.len() as u64;
            }
            outputs.extend(tiles.iter().chain(&unread).chain(&growth).chain(&wash.added).map(|&tile| (target, tile)));
            plan.writes.insert(target, Writes { tiles, capture, reset, growth });
        }
        paced.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)).then(a.2.cmp(&b.2)));
        for (.., target, tile) in paced.into_iter().take(self.wet.budget()) {
            plan.writes.get_mut(&target).unwrap().tiles.insert(tile);
            outputs.insert((target, tile));
        }
        plan.outputs = outputs.into_iter().collect();
        plan.required = required.into_iter().collect();
        plan
    }

    pub(crate) fn reserve_wet(&mut self) -> bool {
        let (bytes, growth) = (self.wet_plan.bytes, self.wet_plan.growth);
        if let Some(held) = &mut self.wet_reservation { drop(held.split(held.bytes().saturating_sub(bytes))); }
        if let Some(held) = &mut self.wet_growth_reservation { drop(held.split(held.bytes().saturating_sub(growth))); }
        if bytes != 0 && self.wet_reservation.as_ref().is_none_or(|held| held.bytes() < bytes) {
            self.wet_growth_reservation = None;
            self.wet_reservation = None;
            let admitted = self.admit_raster_working(bytes, frame_demand::Allowance::Fresh);
            self.note_restore_admission(&admitted);
            self.wet_reservation = admitted.ok();
            if self.wet_reservation.is_none() { return false; }
        }
        if growth == 0 {
            self.wet_growth_reservation = None;
        } else if self.wet_growth_reservation.as_ref().is_none_or(|held| held.bytes() < growth) {
            self.wet_growth_reservation = None;
            match self.admit_optional_group(growth,0,&mut Vec::new()) {
                Ok((_, held)) => self.wet_growth_reservation = Some(held),
                Err(_) => self.clip_wet_growth(),
            }
        }
        true
    }

    pub(crate) fn clip_wet_growth(&mut self) {
        self.wet_growth_reservation = None;
        let plan = &mut self.wet_plan;
        let refused: BTreeSet<_> = plan.writes.iter_mut().flat_map(|(&target, writes)| std::mem::take(&mut writes.growth).into_iter().map(move |tile| (target, tile))).collect();
        let kept: BTreeSet<_> = plan.writes.iter().flat_map(|(&target, writes)| writes.tiles.iter().map(move |&tile| (target, tile))).collect();
        plan.outputs.retain(|key| !refused.contains(key) || kept.contains(key));
        plan.growth = 0;
    }

    pub(crate) fn watercolor_wait(&mut self, packet: FramePacket<'_>) -> Option<frame_demand::UnitWait> {
        let painting: Vec<_> = painting(packet).collect();
        if painting.is_empty() { return None; }
        let mut compiling = crate::compile::Needs::default();
        let pipelines = super::pipelines(self).clone();
        self.require_brush(pipelines.required_kernels(), &mut compiling.compute);
        let generation = self.compilation.generation();
        for deferred in pipelines.deferred_kernels() {
            self.compilation.warm(deferred, crate::startup::ORDERED, generation);
        }
        if self.wet_plan.ops.iter().any(|(_, op)| matches!(op, Op::Settle(_))) {
            self.require_brush([&self.pipelines.watercolor_compute.1], &mut compiling.compute);
        }
        if painting.iter().any(|batch| batch.style.selection.is_some()) { self.require_brush(self.selection_clip.pipelines(), &mut compiling.compute); }
        if !compiling.compute.is_empty() {
            return Some(frame_demand::UnitWait::input(frame_demand::Producer::Compile(Arc::new(compiling))));
        }
        for binding in painting.iter().filter_map(|batch| batch.style.paper.clone()) {
            if let Err(error) = self.prepare_paper_binding(&binding, crate::startup::BRUSH) { self.wet_plan.failure = Some(error); return None; }
            if let Some(id) = paper::PaperTile::id_for(&binding).filter(|id| self.papers.view(id).is_none()) {
                return Some(frame_demand::UnitWait::input(frame_demand::Producer::Texture(id)));
            }
        }
        None
    }

    fn wet_paper(&mut self, style: &DabStyle) -> Result<(wgpu::TextureView, paper::Grain), GpuRasterError> {
        let Some(binding) = &style.paper else { return Ok((self.wet.flat_paper(&self.device, &self.queue), paper::Grain::FLAT)) };
        self.prepare_paper_binding(binding, crate::startup::BRUSH)?;
        let tile = paper::PaperTile::new(&binding.surface)?;
        let view = paper::PaperTile::id_for(binding).and_then(|id| self.papers.view(&id)).ok_or(GpuRasterError::NotReady)?;
        Ok((view.clone(), tile.grain(binding)))
    }

    fn create_wash(&mut self, batch: &DabBatch, scene: SceneView<'_>, encoder: &mut CommandEncoder) -> Result<(), GpuRasterError> {
        let (paper, grain) = self.wet_paper(&batch.style)?;
        let extent = scene.target_extent(batch.target);
        let cold = self.wet_plan.cold_tiles.get(&batch.target).map_or(&[][..], Vec::as_slice);
        let mut layer = WetLayer::new_for_tiles(&self.device, super::pipelines(self).clone(), paper, grain, extent, cold)?;
        let selection = batch.style.selection.as_ref().map(|geometry| {
            let mut clip = self.selection_clip.sharing(&self.raster_tiers.paint);
            clip.prepare(&self.device, encoder, extent, geometry).map(|()| Arc::new(clip))
        }).transpose()?;
        layer.select(selection.as_ref().and_then(|clip| clip.buffer.as_ref()));
        let charge = self.raster_tiers.paint.charge(0);
        let binary = scene.color_mode(batch.target) == layer_core::color::LayerColorMode::TwoTone;
        self.wet.create(batch.target, layer, super::wet::WashState::new(Context::of(&batch.style), binary), charge).state.selection = selection;
        Ok(())
    }

    pub(crate) fn begin_wet(&mut self, packet: FramePacket<'_>, settling: bool) {
        self.telemetry.timed = self.wet.writing();
        if !self.wet_plan.ready || self.wet_plan.settling != settling { self.wet_plan = self.plan_wet(packet, settling); }
        if settling { return; }
        self.wet.begin();
        let gone: Vec<_> = self.wet.targets().iter()
            .filter(|(target, wet)| !self.paint_layers.iter().any(|layer| layer.id == **target) || wet.layer.extent() != packet.scene.target_extent(**target))
            .map(|(&target, _)| target).collect();
        for target in gone { self.wet.forget(target); }
        if self.resets(packet) {
            let washes: Vec<_> = self.wet.targets().keys().copied().collect();
            for target in washes { self.wet.reset(target); }
        }
    }

    pub(crate) fn run_wet(&mut self, position: usize, packet: FramePacket<'_>, now: web_time::Instant, encoder: &mut CommandEncoder) -> Result<(), GpuRasterError> {
        if self.wet_plan.settling { return Ok(()); }
        if let Some(growth) = self.wet_growth_reservation.take() {
            if let Some(held) = &mut self.wet_reservation { held.merge(growth); }
            else { self.wet_reservation = Some(growth); }
        }
        while self.wet_plan.ops.front().is_some_and(|(at, _)| *at <= position) {
            let Some((_, op)) = self.wet_plan.ops.pop_front() else { break };
            match op {
                Op::Restore(target, revision, resume) => {
                    let upcoming = self.wet_plan.cold_tiles.get(&target).map_or(&[][..], Vec::as_slice);
                    self.wet.rewind(&self.device, &self.raster_tiers.paint, encoder, (target, revision), resume.then_some(upcoming), now)?;
                    self.wet.clear_frame_decision(target);
                }
                Op::Drop(target) => {
                    self.wet.forget(target);
                    self.wet.clear_frame_decision(target);
                }
                Op::Disown(target) => {
                    self.wet.disown(target);
                    self.wet.clear_frame_decision(target);
                    debug_assert!(false, "a replaced root reached {target:?} before its wash was handed off");
                }
                Op::Close(target) => {
                    self.wet.close(target);
                    self.wet.clear_frame_decision(target);
                }
                Op::Backstop(target) => {
                    if self.wet.target(target).is_none() { continue; }
                    self.flush_wash(target, packet.scene, encoder)?;
                    self.wet.disown(target);
                    self.wet.clear_frame_decision(target);
                    debug_assert!(false, "a foreign write reached {target:?} before its wash was handed off");
                }
                Op::Settle(settlement) => {
                    self.stage_legacy(settlement.target);
                    let mut scene = self.scene.take().map(Ok).unwrap_or_else(|| crate::scene::Scene::new(self))?;
                    let settled = scene.settle_legacy(self, packet, &settlement, encoder);
                    self.scene = Some(scene);
                    settled?;
                }
                Op::Inject(items) => {
                    if let Some((index, _)) = items.iter().find(|&&(i, skip)| skip == 0 && packet.dab_batches[i].first_stroke_dab == 0 && packet.dab_batches[i].dab_count > 0) {
                        self.wet.confirm_predecessor(packet.dab_batches[*index].target, &self.raster_tiers.paint, encoder);
                    }
                    if !self.wet.frame_prepared() {
                        self.prepare_frame_wet(packet, &items);
                    }
                    self.inject_batches(packet, &items, now, encoder)?;
                }
            }
        }
        Ok(())
    }

    fn stage_legacy(&mut self, target: SourceTarget) {
        if self.wet_legacy.iter().any(|staged| staged.target == target) { return; }
        let Some(layer) = self.paint_layers.iter().find(|layer| layer.id == target) else { return };
        let wetness = layer.watercolor_wetness_pages.iter()
            .map(|page| crate::WatercolorWetnessPage { coordinate: page.coordinate, surface: page.surface.shared_storage(), needs_clear: page.needs_clear }).collect();
        let coverage = layer.coverage_pages.iter().map(|page| (page.coordinate, page.owner, page.state.clone())).collect();
        self.wet_legacy.push(Legacy { target, style: layer.watercolor, wetness, coverage });
    }

    fn prepare_frame_wet(&mut self, packet: FramePacket<'_>, first_items: &[(usize, usize)]) {
        #[derive(Default)]
        struct FrameTarget {
            mark: Option<Watermark>,
            stroke_started: bool,
            has_active: bool,
            tiles: BTreeSet<[u32; 2]>,
            strokes: BTreeMap<StrokeId, StrokeRecord>,
        }
        let mut per_target = BTreeMap::<SourceTarget, FrameTarget>::new();
        let mut stopped = BTreeSet::new();
        let mut scan_items = |items: &[(usize, usize)], stopped: &BTreeSet<SourceTarget>| {
            for &(index, skip) in items {
                let batch = &packet.dab_batches[index];
                let target = batch.target;
                if stopped.contains(&target) || self.wet.has_frame_decision(target) || !self.paint_layers.iter().any(|layer| layer.id == target) {
                    continue;
                }
                let entry = per_target.entry(target).or_insert_with(|| {
                    let tiles = self.wet.target(target).map_or_else(BTreeSet::new, |wet| wet.layer.tiles().collect());
                    let strokes = self.wet.target(target).map_or_else(BTreeMap::new, |wet| wet.strokes.clone());
                    FrameTarget { mark: self.wet.watermark(target), tiles, strokes, ..Default::default() }
                });
                let prev_mark = entry.mark;
                let Ok((_, next)) = Watermark::admit(prev_mark, batch) else { continue };
                let slice = contacts(packet, batch).get(skip..).unwrap_or_default();
                let closed_edge = batch.stroke_end
                    && (prev_mark.is_some_and(|m| m.stroke == batch.stroke_id && !m.closed) || !slice.is_empty());
                let grid = tile_grid(packet.scene.target_extent(target));
                let (alloc, _) = preview_batch_support(&mut entry.strokes, batch, slice, grid, self.wet.pitch());
                if !slice.is_empty() {
                    entry.has_active = true;
                    if batch.first_stroke_dab == 0 && skip == 0
                        && prev_mark.is_none_or(|m| m.stroke < batch.stroke_id || (m.stroke == batch.stroke_id && m.accepted == 0))
                    {
                        entry.stroke_started = true;
                    }
                    entry.tiles.extend(alloc);
                } else if closed_edge && !alloc.is_empty() {
                    entry.has_active = true;
                    entry.tiles.extend(alloc);
                }
                if closed_edge
                    && let Some(wet) = self.wet.target(target)
                {
                    let bead = wet.open_bead_tiles(batch.stroke_id, 0.0);
                    if !bead.is_empty() {
                        entry.has_active = true;
                        entry.tiles.extend(bead);
                    }
                }
                entry.mark = Some(next);
            }
        };
        scan_items(first_items, &stopped);
        for (_, op) in &self.wet_plan.ops {
            match op {
                Op::Restore(t, ..) | Op::Backstop(t) | Op::Drop(t) | Op::Disown(t) | Op::Close(t) => { stopped.insert(*t); }
                Op::Inject(more) => scan_items(more, &stopped),
                Op::Settle(_) => {}
            }
        }
        let all_targets: BTreeSet<SourceTarget> = per_target.keys().copied()
            .chain(self.wet_plan.writes.keys().copied())
            .collect();
        for target in all_targets {
            if self.wet.has_frame_decision(target) || !self.paint_layers.iter().any(|layer| layer.id == target) {
                continue;
            }
            let FrameTarget { stroke_started, has_active, mut tiles, .. } = per_target.remove(&target).unwrap_or_else(|| {
                let tiles = self.wet.target(target).map_or_else(BTreeSet::new, |wet| wet.layer.tiles().collect());
                FrameTarget { mark: self.wet.watermark(target), tiles, ..Default::default() }
            });
            if packet.commit_rasters
                && let Some(writes) = self.wet_plan.writes.get(&target)
            {
                tiles.extend(writes.growth.iter().copied());
            }
            let in_writes = self.wet_plan.writes.contains_key(&target) && !stopped.contains(&target);
            let existing_active = self.wet.target(target).is_some_and(|wet| !wet.frozen && !wet.ended);
            let survives = packet.commit_rasters && has_active && in_writes;
            let will_step = packet.commit_rasters && in_writes && (has_active || existing_active);
            self.wet.decide_frame_target(target, stroke_started, survives, will_step, tiles.len() as u32);
        }
        self.wet.mark_frame_prepared();
    }

    fn inject_batches(&mut self, packet: FramePacket<'_>, items: &[(usize, usize)], now: web_time::Instant, encoder: &mut CommandEncoder)
        -> Result<(), GpuRasterError> {
        let Some(&(first, _)) = items.first() else { return Ok(()) };
        let target = packet.dab_batches[first].target;
        if !self.paint_layers.iter().any(|layer| layer.id == target) { return Ok(()); }
        let batches: Vec<(&DabBatch, usize, &[layer_render::Dab])> = items.iter().map(|&(index, skip)| {
            let batch = &packet.dab_batches[index];
            (batch, skip, contacts(packet, batch))
        }).collect();
        if self.wet.target(target).is_none()
            && let Some(&(creating, _, _)) = batches.iter().find(|&&(_, skip, dabs)| dabs.len() > skip)
        {
            self.create_wash(creating, packet.scene, encoder)?;
        }
        let decision = self.wet.wash_decision(target, now);
        let mut later_batches = Vec::new();
        for (_, op) in &self.wet_plan.ops {
            match op {
                Op::Restore(t, ..) | Op::Backstop(t) | Op::Drop(t) | Op::Disown(t) | Op::Close(t) if *t == target => break,
                Op::Inject(more) => {
                    for &(index, skip) in more {
                        if packet.dab_batches[index].target == target {
                            let batch = &packet.dab_batches[index];
                            later_batches.push((batch, skip, contacts(packet, batch)));
                        }
                    }
                }
                _ => {}
            }
        }
        let planned_growth = if self.wet.frame_survives(target) {
            self.wet_plan.writes.get(&target).map(|w| w.growth.as_slice()).unwrap_or(&[])
        } else {
            &[]
        };
        self.wet.reserve_capacity(encoder, target, &batches, &later_batches, planned_growth)?;
        let extra_batches = if decision.do_early { &later_batches[..] } else { &[] };
        if decision.do_early
            && let Some(writes) = self.wet_plan.writes.get_mut(&target)
            && !writes.growth.is_empty()
        {
            let growth = std::mem::take(&mut writes.growth);
            self.wet.admit_requests(encoder, target, &growth)?;
        }
        self.wet.inject_batches(&self.device, &self.queue, encoder, &mut self.uploads, &batches, extra_batches, now, decision)?;
        self.read_bases(target, encoder)
    }

    pub(crate) fn finish_wet(&mut self, packet: FramePacket<'_>, now: web_time::Instant, encoder: &mut CommandEncoder) -> Result<(), GpuRasterError> {
        if self.wet_plan.settling { return Ok(()); }
        let writes = std::mem::take(&mut self.wet_plan.writes);
        for (&target, planned) in &writes {
            if self.wet.target(target).is_some_and(|wet| !wet.ended) { self.wet.admit_requests(encoder, target, &planned.growth)?; }
        }
        let targets: Vec<_> = self.wet.targets().keys().copied().collect();
        for &target in &targets { self.read_bases(target, encoder)?; }
        let stepped = if packet.commit_rasters { self.wet.step(&self.device, &self.queue, &mut self.uploads, encoder, now)? } else { Vec::new() };
        let mut checkpoints = Vec::new();
        for (target, planned) in writes {
            let Some(wet) = self.wet.target(target).filter(|wet| !wet.ended) else { continue };
            let flush = planned.reset || planned.capture.is_some();
            let leased = self.wet.leased(target);
            if flush || !wet.fresh.is_empty() { self.wet.invalidate(target); }
            let tiles: Vec<_> = if flush { wet.layer.tiles().collect() } else {
                planned.tiles.iter().copied().filter(|_| !leased).chain(wet.fresh.iter().copied()).collect()
            };
            self.write_wash(target, tiles, flush, packet.scene, encoder)?;
            self.wet.note_due(target);
            if let Some(root) = &planned.capture {
                let ending = self.wet.target(target).is_some_and(|wet| wet.ending == Some(root.identity()));
                if ending || !packet.dab_batches.iter().any(|batch| batch.target == target && batch.dab_count > 0) {
                    checkpoints.push((target, root.identity(), ending));
                }
                self.wet.capture(target, root);
            }
        }
        self.wet.sample_activity(&self.device, encoder, &stepped);
        for (target, revision, ending) in checkpoints {
            self.wet.remember_history(target, revision, ending, &self.raster_tiers.paint, encoder);
        }
        if let Some(reservation) = self.wet_reservation.take() { self.commit_raster_working(reservation); }
        Ok(())
    }

    fn flush_wash(&mut self, target: SourceTarget, scene: SceneView<'_>, encoder: &mut CommandEncoder) -> Result<(), GpuRasterError> {
        self.wet.invalidate(target);
        let stale: Vec<_> = self.wet.target(target).map_or_else(Vec::new, |wet| wet.stale().collect());
        self.write_wash(target, stale, true, scene, encoder)
    }

    fn write_wash(&mut self, target: SourceTarget, tiles: Vec<[u32; 2]>, flush: bool, scene: SceneView<'_>, encoder: &mut CommandEncoder) -> Result<(), GpuRasterError> {
        let Some(alpha_locked) = self.wet.target(target).filter(|_| !tiles.is_empty()).map(|wet| wet.state.context.alpha_locked) else { return Ok(()) };
        let frame = self.wet.frames();
        let mut seen = BTreeSet::new();
        let ready: Vec<[u32; 2]> = tiles.into_iter().filter(|&tile| seen.insert(tile)
            && self.wet.target(target).is_some_and(|wet| wet.layer.slot(tile).is_some() && !wet.current(tile)
                && (flush || wet.fresh.contains(&tile) || wet.due(tile, 0, frame).is_some()))).collect();
        if ready.is_empty() { return Ok(()); }
        let [mode, threshold, ..] = crate::layer_color_parameters(scene.color_mode(target), self.document_color);
        let finish = Finish { mode, threshold, alpha_locked, luma: self.document_color.space.to_xyz()[1].map(|v| v as f32) };
        let layer = self.paint_layers.iter().position(|layer| layer.id == target);
        let receipt = encoder.submission();
        for chunk in ready.chunks(super::BAKE_BATCH) {
            let mut planned = Vec::with_capacity(chunk.len());
            for &tile in chunk {
                self.accepted_raster_output(target, RasterOutput::Color(tile))?;
                let intent = self.raster_intent(target, RasterPlane::Color, tile)?;
                let paint_layer = layer.map(|index| &self.paint_layers[index]).ok_or(GpuRasterError::MissingPaintLayer(target))?;
                let page = prepared_raster_output(paint_layer.pages.iter().find(|page| page.coordinate == tile))?;
                let complete = page.active().read(intent.version(), Some(&receipt)).is_some_and(|read| read.complete());
                let wet = self.wet.target(target).ok_or(GpuRasterError::Invariant("a written wet tile has no wash"))?;
                let base = wet.state.bases.get(&tile).ok_or(GpuRasterError::Invariant("a wet tile has no base"))?.as_ref();
                let previous = wet.state.written.get(&tile).copied().unwrap_or_default();
                let same_base = previous.baked.is_some_and(|(name, old_finish)| old_finish == finish && intent.version().matches(&name.into()) == Some(true))
                    || base.is_none() && intent.version().matches(&crate::raster::contents::empty_page(wet.layer.extent(), RasterPlane::Color, tile)) == Some(true);
                let bounds = if complete && same_base { previous.bake_region(tile) } else { PixelRect::full([PAGE_SIZE; 2]) };
                planned.push((tile, intent, bounds));
            }
            let active: Vec<[u32; 2]> = planned.iter().filter(|(_, _, bounds)| !bounds.is_empty()).map(|&(tile, _, _)| tile).collect();
            if !active.is_empty() {
                let wet = self.wet.stepping_mut(target).ok_or(GpuRasterError::Invariant("a written wet tile has no wash"))?;
                wet.layer.prepare_bake(encoder, &mut self.uploads, &active, finish, |tile| {
                    planned.iter().find_map(|&(t, _, bounds)| (t == tile).then_some(bounds)).unwrap_or_default()
                })?;
            }
            for (tile, intent, bounds) in planned {
                let paint_layer = layer.map(|index| &mut self.paint_layers[index]).ok_or(GpuRasterError::MissingPaintLayer(target))?;
                let page = prepared_raster_output(paint_layer.pages.iter_mut().find(|page| page.coordinate == tile))?;
                let write = page.active_mut().write(&intent, &receipt).ok_or(GpuRasterError::Invariant("a wet tile's live page is not writable"))?;
                let wet = self.wet.stepping_mut(target).ok_or(GpuRasterError::Invariant("a written wet tile has no wash"))?;
                let base = wet.state.bases.get(&tile).ok_or(GpuRasterError::Invariant("a wet tile has no base"))?.as_ref();
                write.value().preview.set(None);
                if bounds.is_empty() {
                    self.wet.wrote(target, tile);
                    continue;
                }
                wet.layer.bake_region(encoder, tile, base.map(|base| &base.view), &write.value().view, finish, bounds)?;
                let name = layer_core::raster::ContentName::fresh();
                wet.state.written.entry(tile).or_default().baked = Some((name, finish));
                let written = write.encoded(name).certified(crate::resident::Delta::InPlace(bounds))
                    .publish(&receipt);
                self.record_raster_write(target, written)?;
                self.wet.wrote(target, tile);
                let damage = bounds.translated(tile.map(|i| i * PAGE_SIZE));
                self.transform_damage.push((target, damage));
                if let Some(regions) = &mut self.regions { regions.damaged(scene, self.document_extent, vec![(target, damage)]); }
            }
        }
        Ok(())
    }

    fn read_bases(&mut self, target: SourceTarget, encoder: &mut CommandEncoder) -> Result<(), GpuRasterError> {
        let unread: Vec<_> = self.wet.target(target).map_or_else(Vec::new, |wet| wet.unread().collect());
        for tile in unread {
            let base = self.wet_base(target, tile, encoder)?;
            self.wet.target_mut(target).unwrap().state.bases.insert(tile, base);
        }
        Ok(())
    }

    fn wet_base(&mut self, target: SourceTarget, tile: [u32; 2], encoder: &mut CommandEncoder) -> Result<Option<super::wet::WetBase>, GpuRasterError> {
        const UNADMITTED: GpuRasterError = GpuRasterError::Invariant("a wet base was not admitted before its dab");
        let empty = crate::raster::contents::empty_page(self.wet.target(target).map_or([0; 2], |wet| wet.layer.extent()), RasterPlane::Color, tile);
        let version = self.current_raster_version(target, RasterPlane::Color, tile)?;
        if version.matches(&empty) == Some(true) { return Ok(None); }
        let read = self.read_layer_color(target, tile, &version, Some(&encoder.submission())).ok_or(UNADMITTED)?;
        if !read.complete() { return Err(UNADMITTED); }
        let texture = read.value().texture.clone();
        let copy = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Watercolor base"), size: PAGE, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format: self.device.working_format(), usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[],
        });
        encoder.copy_texture_to_texture(texture.as_image_copy(), copy.as_image_copy(), PAGE);
        let bytes = u64::from(PAGE.width * PAGE.height * copy.format().block_copy_size(None).unwrap());
        drop(self.wet_reservation.as_mut().and_then(|held| held.split(bytes)));
        let base = super::wet::WetBase { view: copy.create_view(&Default::default()), charge: Arc::new(self.raster_tiers.paint.charge(bytes)) };
        encoder.hold(base.charge.clone());
        Ok(Some(base))
    }

    pub(crate) fn accept_wet(&mut self) {
        self.wet.accept(&self.raster_tiers.paint, &self.queue);
        self.wet_legacy.clear();
    }

    pub(crate) fn abandon_wet(&mut self) {
        for staged in std::mem::take(&mut self.wet_legacy) {
            let Some(layer) = self.paint_layers.iter_mut().find(|layer| layer.id == staged.target) else { continue };
            layer.watercolor = staged.style;
            layer.watercolor_wetness_pages = staged.wetness;
            for (page, (coordinate, owner, state)) in layer.coverage_pages.iter_mut().zip(staged.coverage) {
                if page.coordinate == coordinate { (page.owner, page.state) = (owner, state); }
            }
        }
        self.wet.abandon();
    }

    pub(crate) fn receive_wet(&mut self) {
        self.wet.observe(self.telemetry.take_elapsed(), web_time::Instant::now());
        for target in self.wet.receive() { self.wet.close(target); }
    }
}
