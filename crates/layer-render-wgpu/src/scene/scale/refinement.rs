use super::*;
use super::cell_plan::Detail;
use crate::frame_demand::Allowance;

pub(super) fn objects_or_vectors(scene: SceneView<'_>) -> bool {
    scene.order().iter().any(|&owner| scene.object_layer(owner).is_some() || scene.vector_layer(owner).is_some())
}

pub(super) fn exact_at_view_level(scene: SceneView<'_>, level: i32) -> bool {
    level > 0 || objects_or_vectors(scene)
}

pub(super) fn presented_accuracy(r: &WgpuRasterizer, scene: SceneView<'_>, level: i32, preview: bool, approximate: bool) -> pages::Accuracy {
    if !preview && r.moving_layer.is_none() && exact_at_view_level(scene, level) && !approximate {pages::Accuracy::Exact} else {pages::Accuracy::Display}
}

pub(super) fn refining(r: &WgpuRasterizer) -> bool {
    r.moving_layer.is_none() && !r.transform_preview.as_ref().is_some_and(|preview| preview.moving)
}

pub(crate) fn refines_at(r: &WgpuRasterizer, view: layer_render::ViewState) -> bool {
    refining(r) && r.artwork_frame.as_ref().is_none_or(|frame| frame.view.document_to_surface == view.document_to_surface)
}

enum Outcome {Committed,Waiting(crate::frame_demand::UnitWait),Refused(PixelRect,crate::residency::Blocked),Skipped,Deferred}

struct Admitted {interest:pages::Interest,view:layer_render::ViewState,work:u64,waiting:Option<crate::frame_demand::UnitWait>}

#[derive(Default)]
pub(super) struct Streaming {units:Vec<Admitted>,turned:u64}
impl Streaming {
    fn work(&self)->u64 {self.units.iter().map(|unit|unit.work).sum()}
}

#[derive(Clone)]
enum Closed {Full,Refused(crate::residency::Blocked)}
impl Closed {
    fn applies(&self,class:Class,allowance:Allowance)->bool {match self {Self::Full=>true,Self::Refused(refusal)=>allowance==Allowance::Fresh && class>=refusal.class()}}
}

struct Pass {started:bool,owed:bool,closed:Option<Closed>}

fn asleep(wait:Option<&crate::frame_demand::UnitWait>,r:&WgpuRasterizer)->crate::frame_demand::Outstanding {
    use crate::frame_demand::{Input,Outstanding::{Blocked,Runnable},Turn};
    match wait.map(|wait|wait.observe(r)) {Some(Turn::Sleep(input))=>Blocked(input),Some(Turn::Dormant)=>Blocked(Input::Residency),_=>Runnable}
}

fn needs_frame(r:&WgpuRasterizer,demand:Option<crate::frame_demand::Outstanding>)->bool {
    use crate::frame_demand::Outstanding::{Blocked,Runnable};
    match demand {Some(Runnable)=>true,Some(Blocked(input))=>!r.wakes(input),None=>false}
}

#[derive(Default)]
pub(super) struct Exact {pub(super) blocks:Vec<(pages::Key,Option<crate::frame_demand::UnitWait>)>,pub(super) refusals:Vec<(PixelRect,crate::residency::Blocked,Allowance)>,
    pub(super) pivot:sources::Prepared}
impl Exact {
    fn refuse(&mut self,region:PixelRect,refusal:crate::residency::Blocked,allowance:Allowance,pivot:bool) {
        if pivot {self.pivot.refusal.get_or_insert_with(||refusal.clone());}
        self.refusals.push((region,refusal,allowance));
    }
}

impl Cache {
    pub fn approximating(&self) -> bool { !self.output_complete() || !self.preparing.is_empty() || self.overview.as_ref().is_some_and(|overview| overview.approximating()) }


    pub fn has_pending_work(&self, r: &WgpuRasterizer) -> bool {needs_frame(r,self.outstanding(r))}
    pub(crate) fn owes_frame(&self, r: &WgpuRasterizer, packet: FramePacket<'_>) -> bool {
        needs_frame(r,if packet.dab_batches.is_empty() {self.rest_outstanding(r)}else {self.stroke_outstanding(r)})
    }
    pub(crate) fn outstanding(&self, r: &WgpuRasterizer) -> Option<crate::frame_demand::Outstanding> {
        if self.previewed {self.stroke_outstanding(r)}else {self.rest_outstanding(r)}
    }
    #[cfg(test)]
    pub(crate) fn queued_page_steps(&self) -> std::collections::BTreeMap<(i32, [u32; 2]), usize> {
        self.pages.lock().unwrap().queued_steps()
    }
    pub(crate) fn stale_cells_demand(&self, r: &WgpuRasterizer) -> Option<crate::frame_demand::Outstanding> {
        if self.contact_owes_frame() {
            return Some(crate::frame_demand::Outstanding::Runnable);
        }
        self.stale_demand(r)
    }
    pub(crate) fn stale_view_demand(&self, r: &WgpuRasterizer, view: layer_render::ViewState) -> Option<crate::frame_demand::Outstanding> {
        self.stale_demand_in(r, display_mips::view_bounds(view, self.plan.extent, 0).ok()?)
    }
    fn stroke_outstanding(&self, r: &WgpuRasterizer) -> Option<crate::frame_demand::Outstanding> {
        self.with_overview(r,self.stroke_demand(r),|overview,r|
            if overview.owes_derivation(self) {Some(crate::frame_demand::Outstanding::Runnable)}else {overview.stroke_demand(r)})
    }
    fn rest_outstanding(&self, r: &WgpuRasterizer) -> Option<crate::frame_demand::Outstanding> {
        self.with_overview(r,self.display_demand(r).or_else(||self.pivot_demand(r)),Self::display_demand)
    }
    fn with_overview(&self,r:&WgpuRasterizer,own:Option<crate::frame_demand::Outstanding>,
        demand:impl Fn(&Self,&WgpuRasterizer)->Option<crate::frame_demand::Outstanding>,
    )->Option<crate::frame_demand::Outstanding> {
        crate::frame_demand::Outstanding::either(own,self.overview.as_ref().filter(|overview|!overview.held(r)).and_then(|overview|demand(overview,r)))
    }
    fn display_demand(&self, r: &WgpuRasterizer) -> Option<crate::frame_demand::Outstanding> {
        if self.contact {Some(crate::frame_demand::Outstanding::Runnable)}else {self.picture_demand(r,refining(r),||self.cells_demand(r,refining(r)))}
    }
    fn stroke_demand(&self, r: &WgpuRasterizer) -> Option<crate::frame_demand::Outstanding> {
        if self.contact_owes_frame() {return Some(crate::frame_demand::Outstanding::Runnable);}
        let exact=self.presented==pages::Accuracy::Exact;
        self.picture_demand(r,exact,||if self.gesture.is_some() {self.stale_demand(r)}else {self.cells_demand(r,exact)})
    }
    fn picture_demand(&self, r: &WgpuRasterizer, exact: bool, cells: impl FnOnce() -> Option<crate::frame_demand::Outstanding>) -> Option<crate::frame_demand::Outstanding> {
        use crate::frame_demand::Outstanding::{self,Runnable};
        if self.retired.is_some() {return Some(Runnable);}
        let prepared=self.preparing.iter().map(|wait|wait.demand(r)).fold(None,Outstanding::either);
        Outstanding::either(cells().or_else(||self.pixels.committed_root().is_none().then(||self.residual_demand(r,exact)).flatten())
            .or_else(||self.reduction_demand(r)),prepared)
    }
    fn reduction_demand(&self,r:&WgpuRasterizer)->Option<crate::frame_demand::Outstanding> {
        (self.samples_next && !self.pixels.unreduced().is_empty() && self.pixels.committed_root().is_some() && self.coverage_complete())
            .then(||asleep(self.reduction_wait.as_ref(),r))
    }

    pub(super) fn detail(&self,r:&WgpuRasterizer,packet:FramePacket<'_>)->Detail {
        self.detail_or(if self.gesture.is_none() && packet.dab_batches.is_empty() && refining(r) {Detail::Rest}else {Detail::Gesture})
    }
    pub(super) fn detail_or(&self,detail:Detail)->Detail {if self.distant {Detail::Distant}else {detail}}
    pub(super) fn approximates(&self,r:&WgpuRasterizer,packet:FramePacket<'_>)->bool {
        self.graph.root.as_ref().is_some_and(|root|super::cell_plan::Footprint::approximate(root,packet.scene,self.plan.level,self.detail(r,packet)))
    }
    pub(super) fn domains(&self,packet:FramePacket<'_>,detail:Detail)->[BTreeSet<SourceTarget>;2] {
        self.graph.root.as_ref().map(|root|super::cell_plan::Footprint::of(root,packet.scene,self.plan.bounds,self.plan.extent,self.plan.level,detail).domains()).unwrap_or_default()
    }
    pub(super) fn release_streaming(&mut self) {self.streaming=Streaming::default();}
    fn settles_at_view(&self)->bool {
        self.pages.lock().unwrap().expected().is_some_and(|frame|exact_at_view_level(frame.scene(),self.plan.level))
    }
    pub(super) fn shows(&self,expression:&graph::Node)->bool {
        self.graph.content.as_ref()==Some(expression) || self.pivot_half_nodes().into_iter().flatten().any(|half|half==expression)
    }
    fn current(&self,cell:&pages::Key)->bool {self.shows(&cell.expression) || self.overview.as_ref().is_some_and(|overview|overview.graph.content.as_ref()==Some(&cell.expression))}
    fn full(&self,r:&WgpuRasterizer,budget:&WorkBudget,work:u64)->bool {
        let flight=std::iter::once(self).chain(r.scale_display.as_ref()).chain(r.navigator.cache()).map(|cache|cache.streaming.work()).sum::<u64>();
        flight!=0 && flight.saturating_add(budget.spent()).saturating_add(work)>budget.capacity()
    }
    fn flight(&self,region:PixelRect,closed:&Closed)->Outcome {
        match closed {
            Closed::Refused(refusal)=>Outcome::Refused(region,refusal.clone()),
            Closed::Full=>self.streaming.units.iter().map(|unit|unit.waiting.clone()).collect::<Option<Vec<_>>>()
                .and_then(|waiting|waiting.into_iter().next()).map_or(Outcome::Deferred,Outcome::Waiting),
        }
    }
    fn retain_exact(&self,key:&pages::Key) {
        if key.level!=self.plan.level || !self.shows(&key.expression) {self.pages.lock().unwrap().set_optional(key);}
    }
    pub(super) fn pivot_half_nodes(&self)->[Option<&graph::Node>;2] {
        self.graph.halves().map(|half|half.filter(|node|self.graph.caches(node)))
    }
    pub(super) fn pivot_half_keys(&self)->[Option<pages::Key>;2] {
        self.pivot_half_nodes().map(|node|node.map(|node|self.page_key(node.clone(),self.plan.bounds)))
    }
    pub(super) fn pivot_missing_locked(&self,store:&pages::Store,keys:&mut [Option<pages::Key>;2],region:PixelRect,required_input_level:u32)->bool {
        pages::coordinates(region.intersect(self.plan.bounds),self.plan.level).any(|coordinate| {
            let cell=pages::bounds(coordinate,self.plan.level,self.plan.extent).intersect(self.plan.bounds);
            keys.iter_mut().flatten().any(|key|{key.coordinate=coordinate;!store.has_display_or_exact(key,cell,required_input_level)})
        })
    }
    pub(super) fn pivot_missing(&self,region:PixelRect)->bool {
        let mut keys=self.pivot_half_keys();
        !keys.iter().all(Option::is_none) && self.pivot_missing_locked(&self.pages.lock().unwrap(),&mut keys,region,self.required_input_level())
    }
    pub(super) fn note_pivot_edit(&mut self) {
        let Some((owner,active))=self.graph.active().zip(self.graph.parts.as_ref().map(|parts|parts.nodes[1].clone())) else {return;};
        let Some(stamp)=self.pages.lock().unwrap().expected().and_then(|frame|frame.authored_revision(&active).ok()) else {return;};
        if self.pivot_edit.is_some_and(|(held,..)|held!=owner) {self.pivot_refusal=None;}
        self.pivot_edit=Some(match self.pivot_edit {
            Some((held,base,edited)) if held==owner=>(held,base,edited || base!=stamp),
            selected=>(owner,stamp,selected.is_some()),
        });
    }
    pub(super) fn pivot_edited(&self)->bool {self.pivot_edit.is_some_and(|(_,_,edited)|edited)}
    pub(super) fn pivot_allowance(&self,r:&WgpuRasterizer)->Option<Allowance> {self.pivot_refusal.as_ref().map_or(Some(Allowance::Fresh),|wait|wait.eligible(r))}
    pub(super) fn exact_yields(&self,budget:&WorkBudget,region:PixelRect,class:Class,owed:bool)->bool {
        !owed && budget.yields(class,self.displays(region))
    }
    pub(super) fn settle_pivot(&mut self,prepared:sources::Prepared,allowance:Allowance) {
        self.pivot_refusal=prepared.refusal.map(|refusal|crate::frame_demand::UnitWait::parked(refusal,allowance));
        if prepared.waiting.is_some() {self.pivot_waiting=prepared.waiting;}
    }
    fn folds_halves(&self,key:&pages::Key,class:Class)->bool {
        let halves=self.pivot_halves();
        let region=key.plan().bounds;
        !halves.is_empty() && (self.pivot_edited() && class==Class::Refinement || halves.into_iter().all(|half|
            self.pages.lock().unwrap().get(&pages::Key {expression:half,..key.clone()},region,pages::Accuracy::Exact,0,class).is_some()))
    }
    pub(super) fn wanted_cells(&self,region:PixelRect,view:layer_render::ViewState)->Vec<PixelRect> {
        let mut cells=pages::coordinates(region.intersect(self.plan.bounds),self.plan.level).map(|coordinate|pages::bounds(coordinate,self.plan.level,self.plan.extent)).collect::<Vec<_>>();
        let near=self.pointer.map_or(view,|point|centred(view,point));
        cells.sort_by_key(|cell|centre_distance(near,*cell));
        cells
    }
    pub(super) fn half_keys(&self,cells:&[PixelRect])->Vec<pages::Key> {
        let halves=self.pivot_halves();
        let settles=self.settles_at_view();
        cells.iter().flat_map(|cell|{let cell=if settles {self.page_key(self.graph.root.clone().unwrap(),*cell)}else {self.refinement_interest(self.plan.level,*cell).key};
            halves.iter().map(move|half|pages::Key {expression:half.clone(),..cell.clone()})}).collect()
    }
    #[expect(clippy::too_many_arguments, reason = "Halves share the frame's scene, encoding and budget with the pass that wants them")]
    pub(super) fn build_halves(
        &mut self, scene: &mut Scene, r: &mut WgpuRasterizer, packet: FramePacket<'_>,
        encoder: &mut crate::submission::CommandEncoder, budget: &mut WorkBudget, retained: u64,
        cells: Vec<PixelRect>, class: Class, owed: bool, pivot: Option<Allowance>,
    ) -> Result<Exact, GpuRasterError> {
        if cells.is_empty() || !owed && budget.yields(class,false) {return Ok(Exact::default());}
        let halves=self.pivot_halves();
        if !exact_at_view_level(packet.scene,self.plan.level) {
            let keys=self.half_keys(&cells);
            return self.exact_units(scene,r,packet,encoder,budget,&halves,keys,&|_|class,owed,pivot);
        }
        let mut half_keys=self.pivot_half_keys();
        let cells=if half_keys.iter().all(Option::is_none) {Vec::new()} else {
            let (required_input_level,store)=(self.required_input_level(),self.pages.lock().unwrap());
            cells.into_iter().filter(|cell|self.pivot_missing_locked(&store,&mut half_keys,*cell,required_input_level)).collect()
        };
        let mut completed=ReadyUnits::default();
        let built=self.half_units(scene,r,packet,encoder,retained,budget,cells,&halves,class,pivot,&mut completed)?;
        self.encode_ready_units(scene,r,encoder,&mut completed)?;
        for ready in completed.units {self.pages.lock().unwrap().finish_inputs(&ready.handle);}
        let mut exact=Exact::default();
        for (region,wait) in built.blocks {exact.blocks.extend(halves.first().map(|half|(self.page_key(half.clone(),region),wait)));}
        for (region,refusal,allowance) in built.refusals {exact.refuse(region,refusal,allowance,true);}
        Ok(exact)
    }
    pub(super) fn pivot_halves(&self)->Vec<graph::Node> {
        self.pivot_half_nodes().into_iter().flatten().cloned().collect()
    }
    fn pivot_demand(&self,r:&WgpuRasterizer)->Option<crate::frame_demand::Outstanding> {
        if !refining(r) || self.gesture.is_some() || self.graph.parts.is_none() {return None;}
        let waiting=||Some(asleep(self.pivot_waiting.as_ref(),r));
        let halves=self.pivot_half_nodes();
        if self.streaming.units.iter().any(|unit|halves.iter().flatten().any(|half|**half==unit.interest.key.expression)) {return waiting();}
        self.pivot_allowance(r)?;
        if !self.pivot_edited() || halves.iter().all(Option::is_none) {return self.pivot_input(r);}
        let mut display_keys=self.pivot_half_keys();
        let mut exact_keys=halves.map(|node|node.map(|node|pages::Key {expression:node.clone(),..self.refinement_interest(self.plan.level,self.plan.bounds).key}));
        let (required_input_level,refusals_hold)=(self.required_input_level(),self.refusals_hold(r));
        {
            let (cells,mut store)=self.lock_cells_and_store();
            let settles=store.expected().is_some_and(|frame|exact_at_view_level(frame.scene(),self.plan.level));
            for (index,coordinate) in pages::coordinates(self.plan.bounds,self.plan.level).enumerate() {
                let region=pages::bounds(coordinate,self.plan.level,self.plan.extent).intersect(self.plan.bounds);
                let ready=display_keys.iter_mut().flatten().all(|key|{key.coordinate=coordinate;store.has_display_or_exact(key,region,required_input_level)});
                if ready || refusals_hold && cells.is_refused(index,r) {continue;}
                if settles || exact_keys.iter_mut().flatten().any(|key|{key.coordinate=coordinate;store.needs_exact_refinement(key)}) {return waiting();}
            }
        }
        self.pivot_input(r)
    }
    fn pivot_input(&self,r:&WgpuRasterizer)->Option<crate::frame_demand::Outstanding> {self.pivot_pending.then(||asleep(self.pivot_waiting.as_ref(),r))}
    pub(super) fn pivot_requests(&self,scene:&Scene,r:&WgpuRasterizer,packet:FramePacket<'_>,region:PixelRect)->Vec<(SourceTarget,SourceRequest)> {
        if self.graph.parts.is_none() || self.pivot_missing(region) {return Vec::new();}
        let root=self.graph.root.as_ref().unwrap();
        let tiled=(self.graph.pivot_candidates.is_some() || use_tiles(r,self.plan,packet,Some(scene)))
            && !(self.plan.level>0 && self.graph.fused_transform(r,root));
        self.region_sources_in(scene,r,packet,region,tiled,true)
    }
    fn pivot_pending_requests(&self,scene:&Scene,r:&WgpuRasterizer,packet:FramePacket<'_>)->Vec<(SourceTarget,SourceRequest)> {
        let requests=self.pivot_requests(scene,r,packet,self.plan.bounds);
        if self.sources_ready(scene,r,&requests) {Vec::new()}else {requests}
    }
    pub(super) fn pivot_inputs_pending(&self,scene:&Scene,r:&WgpuRasterizer,packet:FramePacket<'_>)->bool {
        !self.pivot_pending_requests(scene,r,packet).is_empty()
    }

    pub(super) fn refine(
        &mut self, scene: &mut Scene, r: &mut WgpuRasterizer, packet: FramePacket<'_>,
        encoder: &mut crate::submission::CommandEncoder, commands: &mut RegionRecords, budget: &mut WorkBudget,
    ) -> Result<PixelRect, GpuRasterError> {
        if self.gesture.is_some() || !refining(r) || self.graph.root.is_none() {return Ok(PixelRect::EMPTY);}
        self.reconcile_overview_pairs(refines_at(r,packet.view));
        self.pairing=self.overview.as_deref().filter(|_|self.plan.level==0).map_or_else(Default::default,Cache::pairing);
        let pivot=self.pivot_allowance(r);
        let halves=if self.pivot_edited() {self.pivot_halves()}else {Vec::new()};
        let wanted=if halves.is_empty() {Vec::new()}else {self.wanted_cells(self.plan.bounds,packet.view)};
        let settles=exact_at_view_level(packet.scene,self.plan.level);
        let mut exact=if settles {
            self.build_halves(scene,r,packet,encoder,budget,0,wanted,Class::Refinement,false,pivot)?
        } else {
            let content=self.graph.content.clone().unwrap_or_else(||self.graph.root.clone().unwrap());
            let mut expressions=Vec::with_capacity(1+halves.len());
            expressions.push(content);
            expressions.extend(halves.iter().cloned());
            let mut coordinates=self.exact_refinement_coordinates();
            coordinates.sort_by_key(|coordinate|centre_distance(packet.view,pages::bounds(*coordinate,self.plan.level,self.plan.extent)));
            let mut keys=coordinates.into_iter().map(|coordinate|self.refinement_interest(self.plan.level,pages::bounds(coordinate,self.plan.level,self.plan.extent)).key).collect::<Vec<_>>();
            keys.extend(self.half_keys(&wanted));
            self.exact_units(scene,r,packet,encoder,budget,&expressions,keys,&|_|Class::Refinement,false,pivot)?
        };
        if !budget.yielding() || !exact.blocks.is_empty() {
            self.pivot_waiting=exact.blocks.iter().find(|(key,_)|halves.contains(&key.expression)).and_then(|(_,wait)|wait.clone());
        }
        for (key,wait) in &exact.blocks {self.block(key.plan().bounds,wait.clone());}
        for (region,refusal,allowance) in &exact.refusals {self.refuse(*region,refusal,*allowance);}
        let pivot_requests=self.pivot_pending_requests(scene,r,packet);
        self.pivot_pending = !pivot_requests.is_empty();
        if let Some(allowance)=pivot {
            let mut prepared=std::mem::take(&mut exact.pivot);
            if !budget.yielding() && self.pivot_pending && prepared.refusal.is_none() {
                prepared=prepared.or(self.prepare_pivot(scene,r,packet,encoder,budget,self.plan.bounds,pivot_requests,&|_|Class::Refinement,allowance)?);
                self.pivot_pending=self.pivot_inputs_pending(scene,r,packet);
            }
            if !budget.yielding() || prepared.refusal.is_some() || prepared.waiting.is_some() {
                self.settle_pivot(prepared,allowance);
            }
        }
        if settles {Ok(PixelRect::EMPTY)}else {self.project_exact(scene,r,encoder,commands)}
    }

    #[expect(clippy::too_many_arguments, reason = "Exact units share the frame's scene, encoding and budget with the pass that selected their cells")]
    pub(super) fn exact_units(
        &mut self, scene: &mut Scene, r: &mut WgpuRasterizer, packet: FramePacket<'_>,
        encoder: &mut crate::submission::CommandEncoder, budget: &mut WorkBudget,
        expressions: &[graph::Node], cells: Vec<pages::Key>, class: &dyn Fn(PixelRect)->Class, owed: bool, pivot: Option<Allowance>,
    ) -> Result<Exact, GpuRasterError> {
        let mut exact=Exact::default();
        let halves=self.pivot_halves();
        let mut outcomes=std::collections::HashMap::<pages::Key,(bool,Option<crate::frame_demand::UnitWait>)>::new();
        {let units=std::mem::take(&mut self.streaming.units);let pages=self.pages.lock().unwrap();
            self.streaming.units=units.into_iter().filter(|unit|self.current(&unit.interest.key) && pages.accepted(&unit.interest.key,unit.interest.key.plan().bounds,0)).collect();}
        let admitted=self.streaming.units.iter().map(|unit|unit.interest.key.clone()).filter(|unit|expressions.contains(&unit.expression)).collect::<Vec<_>>();
        let mut pass=Pass {started:false,owed,closed:None};
        let flying=admitted.len();
        let mut gathering=None;
        for (index,cell) in admitted.into_iter().chain(cells).enumerate() {
            let half=halves.contains(&cell.expression);
            let region=cell.plan().bounds;
            if self.exact_yields(budget,region,class(region),owed) {continue;}
            if index>=flying && (self.refused(r,region) || half && pivot.is_none()) {continue;}
            if index>=flying && !half && !class(region).demanded() && self.awaits_pair(region) {continue;}
            let allowance=if !owed && self.cell_allowance(r,region)==Allowance::Spent || half && pivot!=Some(Allowance::Fresh) {Allowance::Spent}else {Allowance::Fresh};
            if let Some(wait)=&gathering {exact.blocks.push((cell,Some(crate::frame_demand::UnitWait::clone(wait))));continue;}
            if index>=flying && let Some(closed)=pass.closed.as_ref().filter(|closed|closed.applies(class(region),allowance)) {
                match self.flight(region,closed) {
                    Outcome::Waiting(input)=>exact.blocks.push((cell.clone(),Some(input))),
                    Outcome::Refused(region,refusal)=>exact.refuse(region,refusal,allowance,half),
                    _=>{},
                }
                continue;
            }
            if !self.pages.lock().unwrap().needs_exact_refinement(&cell) {continue;}
            let (mut pending,mut waiting)=(false,None);
            let mut pinned=Vec::new();
            if let Some((held,outcome))=outcomes.get(&cell) {
                pending = *held;waiting=outcome.clone();
            } else {
                let outcome=self.exact_unit(scene,r,packet,encoder,budget,&mut pass,&mut pinned,&cell,class,allowance)?;
                match outcome {
                    Outcome::Committed | Outcome::Waiting(_) | Outcome::Deferred => {
                        pending = !matches!(outcome,Outcome::Committed);
                        waiting=match outcome {Outcome::Waiting(input)=>Some(input),_=>None};
                        outcomes.insert(cell.clone(),(pending,waiting.clone()));
                    },
                    Outcome::Refused(region,refusal)=>exact.refuse(region,refusal,allowance,half),
                    Outcome::Skipped=>if class(region).demanded() {exact.refuse(region,outgrown(r,class(region)),allowance,half);},
                }
            }
            for page in pinned {page.track(encoder);}
            gathering=waiting.clone().filter(|_|scene.gathers_whole_input(packet.scene));
            if waiting.is_some() {exact.blocks.push((cell,waiting));}
            else if !pending && !budget.yielding() && let Some(allowance)=pivot.filter(|_|exact.pivot.refusal.is_none()) {
                let requests=self.pivot_requests(scene,r,packet,region);
                let prepared=self.prepare_pivot(scene,r,packet,encoder,budget,region,requests,class,allowance)?;
                exact.pivot=std::mem::take(&mut exact.pivot).or(prepared);
            }
        }
        Ok(exact)
    }

    fn cell_parts(&self,cell:&pages::Key)->Vec<pages::Key> {
        let halves=if self.graph.content.as_ref()==Some(&cell.expression) {self.graph.halves()}else {[None;2]};
        std::iter::once(cell.expression.clone()).chain(halves.into_iter().flatten().cloned())
            .map(|expression|pages::Key {expression,..cell.clone()}).collect()
    }
    fn continues_admitted(&self,key:&pages::Key)->bool {self.streaming.units.iter().any(|unit|self.cell_parts(&unit.interest.key).contains(key))}
    fn keep_committed_halves(&self,key:&pages::Key) {
        let Some(unit)=self.streaming.units.iter().find(|unit|unit.interest.key==*key) else {return;};
        let mut store=self.pages.lock().unwrap();
        let committed=self.cell_parts(key).into_iter().skip(1).filter(|half|store.has(half,half.plan().bounds,pages::Accuracy::Exact,0)).collect::<Vec<_>>();
        store.keep_outputs(&unit.interest,&committed);
    }
    pub(super) fn streamed_interests(&self,view:layer_render::ViewState)->impl Iterator<Item=pages::Interest>+'_ {
        let visible=display_mips::view_bounds(view,self.plan.extent,0).unwrap_or(PixelRect::EMPTY);
        self.streaming.units.iter().filter(move|unit|unit.view==view || !unit.interest.key.plan().bounds.intersect(visible).is_empty()).map(|unit|unit.interest.clone())
    }

    #[expect(clippy::too_many_arguments, reason = "The pivot's display sources share the frame's scene, encoding and budget with the exact cell they follow")]
    fn prepare_pivot(
        &mut self, scene: &mut Scene, r: &mut WgpuRasterizer, packet: FramePacket<'_>,
        encoder: &mut crate::submission::CommandEncoder, budget: &mut WorkBudget, region: PixelRect,
        requests: Vec<(SourceTarget,SourceRequest)>, class: &dyn Fn(PixelRect)->Class, allowance: Allowance,
    ) -> Result<sources::Prepared, GpuRasterError> {
        let mut prepared=sources::Prepared::default();
        for (id,request) in requests {
            if prepared.refusal.is_some() {break;}
            if !self.source_ready(scene,r,id,&request) {prepared=prepared.or(self.prepare_source(scene,r,packet,encoder,id,request,class(region),allowance,budget)?);}
        }
        Ok(prepared)
    }

    pub(crate) fn draws_next(&self,r:&WgpuRasterizer)->bool {
        use crate::frame_demand::{Input,Outstanding::Blocked};
        self.outstanding(r).is_some_and(|demand|demand!=Blocked(Input::Residency)) || self.reclaiming(r)
    }
    #[expect(clippy::too_many_arguments, reason = "An exact unit shares the frame's scene, encoding and budget with its cell")]
    fn exact_unit(
        &mut self, scene: &mut Scene, r: &mut WgpuRasterizer, packet: FramePacket<'_>,
        encoder: &mut crate::submission::CommandEncoder, budget: &mut WorkBudget, pass: &mut Pass, pinned: &mut Vec<pages::Held>,
        key: &pages::Key, class: &dyn Fn(PixelRect)->Class, allowance: Allowance,
    ) -> Result<Outcome, GpuRasterError> {
        let region=key.plan().bounds;
        let Some((nodes,scopes))=self.graph.parts.as_ref().filter(|_|self.graph.content.as_ref()==Some(&key.expression) && self.folds_halves(key,class(region)))
            .map(|parts|(self.graph.halves().map(|half|half.cloned()),parts.scopes.clone())) else {
            let scope=self.graph.parts.as_ref().and_then(|parts|parts.nodes.iter().position(|node|*node==key.expression).map(|index|parts.scopes[index].clone()));
            return self.exact_capture(scene,r,packet,encoder,budget,pass,pinned,key,scope.as_ref(),None,class,allowance);
        };
        let mut halves=[None,None];
        for (half,index) in [(0,0),(1,2)] {
            let Some(node)=&nodes[half] else {continue;};
            let part=pages::Key {expression:node.clone(),..key.clone()};
            if self.pages.lock().unwrap().get(&part,region,pages::Accuracy::Exact,0,class(region)).is_none() {
                match self.exact_capture(scene,r,packet,encoder,budget,pass,pinned,&part,Some(&scopes[index]),None,class,allowance)? {
                    Outcome::Committed=>{},
                    outcome=>{if matches!(outcome,Outcome::Refused(..)) {self.keep_committed_halves(key);}return Ok(outcome);},
                }
            }
            halves[half]=Some(self.pages.lock().unwrap().get(&part,region,pages::Accuracy::Exact,0,class(region))
                .ok_or(GpuRasterError::Invariant("a committed exact part is missing"))?);
        }
        self.exact_capture(scene,r,packet,encoder,budget,pass,pinned,key,Some(&scopes[1]),Some(halves),class,allowance)
    }

    #[expect(clippy::too_many_arguments, reason = "An exact capture shares the frame's scene, encoding and budget with its cell")]
    fn exact_capture(
        &mut self, scene: &mut Scene, r: &mut WgpuRasterizer, packet: FramePacket<'_>,
        encoder: &mut crate::submission::CommandEncoder, budget: &mut WorkBudget, pass: &mut Pass, pinned: &mut Vec<pages::Held>,
        key: &pages::Key, scope: Option<&layer_core::authored::SceneScope>, halves: Option<[Option<pages::Held>;2]>, class: &dyn Fn(PixelRect)->Class, allowance: Allowance,
    ) -> Result<Outcome, GpuRasterError> {
        if self.exact_yields(budget,key.plan().bounds,class(key.plan().bounds),pass.owed) {return Ok(Outcome::Deferred);}
        let admitted=self.streaming.units.iter().position(|unit|unit.interest.key==*key);
        let bounded=!pass.owed && !self.continues_admitted(key);
        if bounded && pass.closed.is_none() && self.full(r,budget,self.streaming.turned) {pass.closed=Some(Closed::Full);}
        if bounded && let Some(closed)=pass.closed.as_ref().filter(|closed|closed.applies(class(key.plan().bounds),allowance)) {return Ok(self.flight(key.plan().bounds,closed));}
        let packet=match scope {Some(scope)=>FramePacket {scene:packet.scene.with_scope(scope),..packet},None=>packet};
        let passes=packet.scene.order().iter().filter_map(|handle|packet.scene.effect(*handle).filter(|effect|
            effect.program.image_boundary() && packet.scene.visible(*handle)))
            .map(|effect|effect.program.passes.len().max(1) as u64).sum::<u64>();
        let region=key.plan().bounds;
        let window=scene.cached_capture_window(packet.scene,region);
        let plan=key.plan();
        let destination=Image {texture:r.empty_texture.clone(),view:r.empty_view.clone(),plan};
        let drawn=self.drawn(r,packet,&key.expression,window,true)?;
        let drawn_before=scene.images.input_updates;
        let prepared=r.ensure_exact_preview(packet.scene,encoder).and_then(|()|{scene.begin_frame();scene.prepare_drawn_region(r,packet,(region,window),drawn,encoder)})
            .and_then(|()|scene.declare_capture(r,packet,&destination,&[region],scene::Output::Display,None,None));
        let inputs=match prepared {
            Ok(inputs)=>inputs,
            Err(error@(GpuRasterError::NotReady|GpuRasterError::Waiting(_)|GpuRasterError::NotPublished))=>return Ok(waiting_on(scene,r,self.declarations(),&error).map_or(Outcome::Deferred,Outcome::Waiting)),
            Err(GpuRasterError::SourceWorkingSetExceeded)=>return Ok(Outcome::Skipped),
            Err(error)=>return Err(error),
        };
        let filtered=if scene.images.input_updates==drawn_before {region}else {window.in_frame(packet.document_extent)};
        let folds=halves.as_ref().map_or(0,|halves|halves.iter().flatten().count() as u64+1);
        let work=region.area().saturating_mul((inputs.reads()+folds).max(1)).saturating_add(filtered.area().saturating_mul(passes));
        let contact=self.contact_target();
        let scratch=self.graph.root.as_ref().unwrap().cost_with(|id|scene.scale_sources.is_known_empty_paint(r,id,contact)).1 as usize+1;
        let interest=Self::exact_interest(key.clone(),region);
        if bounded && self.full(r,budget,work) {
            self.streaming.turned=work;pass.closed=Some(Closed::Full);
            return Ok(self.flight(region,&Closed::Full));
        }
        let parts=if halves.is_some() {self.cell_parts(key)}else {vec![key.clone()]};
        let outputs=parts.into_iter().map(|part|(part,region)).collect();
        #[cfg(test)] crate::test_support::PassCounts {destination_admissions:1,..Default::default()}.record();
        let handle=match self.accept_working(scene,r,interest.clone(),outputs,inputs,[scratch,0],plan,true,class(region),class(region),allowance,None,Default::default(),encoder)? {
            Ok(handle)=>handle,
            Err(None)=>return Ok(waiting_on(scene,r,self.declarations(),&GpuRasterError::NotReady).map_or(Outcome::Deferred,Outcome::Waiting)),
            Err(Some(refusal))=>{let refusal=refusal.alone();if allowance==Allowance::Fresh {pass.closed=Some(Closed::Refused(refusal.clone()));}return Ok(Outcome::Refused(region,refusal));},
        };
        let unit=admitted.unwrap_or_else(||{self.streaming.units.push(Admitted {interest,view:packet.view,work,waiting:None});self.streaming.units.len()-1});
        if pass.started && bounded && work>budget.remaining() {self.streaming.units[unit].waiting=None;return Ok(Outcome::Deferred);}
        #[cfg(test)] crate::test_support::PassCounts {destination_units:1,..Default::default()}.record();
        let image=self.pages.lock().unwrap().allocated(key,class(region)).expect("accepted exact page");
        let write=self.pages.lock().unwrap().prepare_write(key.clone(),region,pages::Accuracy::Exact,0)?;
        let mut held=self.pages.lock().unwrap().take_inputs(&handle)?;
        held.clone().track(encoder);
        let result=(|| {
            #[cfg(test)]
            let _record=crate::scene::sources::record_reads(&held);
            let accepted=&mut held;
            scene.capture_prepared_regions(r,packet,&image,&[region],scene::Output::Display,false,None,encoder, accepted)?;
            if let Some(halves)=&halves {scene.fold_over(r,encoder,&image,halves)?;}
            Ok(())
        })();
        match result {
            Ok(())=>{
                budget.spend(work.max(object_cache::PASS_TAPS));pass.started=true;
                self.streaming.units.remove(unit);
                self.pages.lock().unwrap().commit(write,work,encoder);
                self.retain_exact(key);
                pinned.extend(halves.into_iter().flatten().flatten());
                r.metrics.composited_pixels+=region.area();r.metrics.frame_composited_pages.push((0,key.coordinate));
                pinned.push(image);
                self.pages.lock().unwrap().finish_inputs(&handle);
                Ok(Outcome::Committed)
            },
            Err(error@(GpuRasterError::NotReady|GpuRasterError::Waiting(_)|GpuRasterError::NotPublished))=>{
                self.pages.lock().unwrap().hold_inputs(&handle,held)?;
                let wait=waiting_on(scene,r,self.declarations(),&error);self.streaming.units[unit].waiting=wait.clone();
                Ok(wait.map_or(Outcome::Deferred,Outcome::Waiting))
            },
            Err(GpuRasterError::SourceWorkingSetExceeded)=>{self.streaming.units.remove(unit);self.pages.lock().unwrap().finish_inputs(&handle);Ok(Outcome::Skipped)},
            Err(error)=>Err(error),
        }
    }

    fn project_exact(&mut self,scene:&Scene,r:&mut WgpuRasterizer,encoder:&mut crate::submission::CommandEncoder,commands:&mut RegionRecords)->Result<PixelRect,GpuRasterError> {
        let view=self.copy_level(scene,r,encoder,commands)?;
        Ok(self.presented(view,PixelRect::EMPTY))
    }
}

impl Scene {
    fn fold_over(&mut self,r:&mut WgpuRasterizer,encoder:&mut crate::submission::CommandEncoder,root:&pages::Held,[above,below]:&[Option<pages::Held>;2])->Result<(),GpuRasterError> {
        let over=|front:Option<&wgpu::TextureView>,back:Option<&wgpu::TextureView>,output:&wgpu::TextureView| {
            let mut values=[0;24];
            values[..8].copy_from_slice(&[0,0,root.plan.size[0],root.plan.size[1],0,0,1,if back.is_some() {2}else {0}]);
            values[12]=(if front.is_some() {1f32}else {0.}).to_bits();
            values[14]=1f32.to_bits();
            let sources=[front,back,None,None].map(|source|source.unwrap_or(&r.empty_view).clone());
            Job::Compose {values,output:output.clone(),sources,_leases:Vec::new(),format:output.texture().format()}
        };
        let slot=self.reserve(r)?;
        let middle=self.pool[slot].view.clone();
        self.jobs.push(over(Some(&root.view),below.as_ref().map(|page|&page.view),&middle));
        self.jobs.push(over(above.as_ref().map(|page|&page.view),Some(&middle),&root.view));
        let result=self.encode_jobs(r,encoder);
        self.free(slot);
        result
    }
    pub fn refine_display(
        &mut self, r: &mut WgpuRasterizer, packet: FramePacket<'_>,
        encoder: &mut crate::submission::CommandEncoder, budget: &mut WorkBudget,
    ) -> Result<PixelRect, GpuRasterError> {
        let write = self.begin_write(r,encoder)?;
        let Some(mut cache) = r.scale_display.take() else { return Ok(PixelRect::EMPTY) };
        cache.submission_valid = Some(self.valid.clone());
        let mut commands = self.scale_commands.take().unwrap_or_else(|| RegionRecords::charged(r, &self.tiers.gpu));
        commands.begin();
        let result = cache.refine(self, r, packet, encoder, &mut commands, budget);
        self.scale_commands = Some(commands);
        r.scale_display = Some(cache);
        if matches!(&result, Err(error) if error.is_preparation_pending()) { self.clear_unencoded_jobs(); }
        if result.is_ok() || matches!(&result,Err(error) if error.is_preparation_pending()) {write.track(encoder);}
        result
    }
}


#[cfg(all(test, not(target_arch="wasm32")))]
mod tests {
    use super::*;
    use crate::frame_demand::{Input, Turn, UnitWait};
    use crate::residency::Search;
    use crate::test_support::{PassCounts, complete, packet, submit_settled, work};

    #[test]
    fn a_spent_exact_capture_enters_a_refused_pass_without_searching_again() {
        let extent = [512, 256];
        let document = super::super::tests::document_at(extent);
        let frame = packet(document.scene(), extent);
        let mut r = crate::memory::memory_tests::legacy_scene_renderer(document.composition().color);
        submit_settled(&mut r, frame);
        complete(&r);

        let mut scene = r.scene.take().unwrap();
        let mut cache = r.scale_display.take().unwrap();
        let region = PixelRect::new(0, 0, PAGE_SIZE, PAGE_SIZE);
        let key = cache.refinement_interest(0, region).key;
        pages::evict_composite_pages_where(&cache, &[region], |page| page.level == 0);
        let tier = cache.pages.lock().unwrap().tier();
        assert!(cache.pages.lock().unwrap().needs_exact_refinement(&key), "the exact leaf still needs capture");
        tier.update_limit(0);

        let reclaim = Search::open([]);
        let retirement = reclaim.hold();
        let need = tier.wanting(Class::Refinement, 1).reclaiming(Some(reclaim.seal()));
        let wait = UnitWait::parked(need.clone(), Allowance::Fresh);
        assert_eq!(wait.observe(&r), Turn::Sleep(Input::Residency));
        drop(retirement);
        assert_eq!(wait.observe(&r), Turn::Enter(Allowance::Spent));
        let allowance = wait.eligible(&r).unwrap();

        for closed in [false, true] {
            let earlier = Search::open([]);
            let earlier_retirement = earlier.hold();
            let sibling = tier.wanting(Class::Refinement, 1).reclaiming(Some(earlier.seal()));
            let mut pass = Pass {
                started: false,
                owed: false,
                closed: closed.then(|| Closed::Refused(sibling.clone())),
            };
            assert_eq!(pass.closed.as_ref().is_some_and(|closed| closed.applies(Class::Refinement, Allowance::Fresh)), closed);
            let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
            let before = PassCounts::snapshot();
            let mut pinned = Vec::new();
            let outcome = {
                let mut budget = work(false);
                cache.exact_capture(&mut scene, &mut r, frame, &mut encoder, &mut budget, &mut pass,
                    &mut pinned, &key, None, None, &|_|Class::Refinement, allowance).unwrap()
            };
            let counts = PassCounts::snapshot().delta(before);
            assert_eq!(counts.destination_admissions, 1, "the spent unit gets its own admission turn even after a sibling's refusal");
            assert_eq!(counts.room_scans, 0, "a spent turn cannot start another search");
            assert_eq!(counts.destination_units, 0, "the refused unit encoded no capture");
            let Outcome::Refused(refused_region, refusal) = outcome else {panic!("the exact capture must refuse without room");};
            assert_eq!(refused_region, region);
            assert!(refusal.waiting().is_none(), "a spent refusal owns no new reclaim batch");
            match (&pass.closed, closed) {
                (Some(Closed::Refused(saved)), true) => assert!(saved.same(&sibling), "the earlier refusal still owns the pass closure"),
                (None, false) => {},
                _ => panic!("a spent refusal cannot close the pass against Fresh siblings"),
            }
            drop(earlier_retirement);
            r.uploads.finish(&encoder);
            encoder.submit(&r.queue);
            complete(&r);
        }
    }

    #[test]
    fn an_exact_capture_that_stalls_halfway_leaves_no_jobs_behind() {
        let extent = [PAGE_SIZE; 2];
        let mut document = super::super::tests::document_at(extent);
        let layers = (0..17).map(|index| super::super::tests::paint_occurrence(&mut document, "Layer",
            Some(layer_core::color::source::rgba8_source(extent, move |_, _| [index * 13, 40, 90, 128])))).collect();
        super::super::tests::set_root_entries(&mut document, layers);
        let frame = packet(document.scene(), extent);
        let mut r = crate::memory::memory_tests::legacy_scene_renderer(document.composition().color);
        submit_settled(&mut r, frame);
        complete(&r);

        let mut scene = r.scene.take().unwrap();
        let mut cache = r.scale_display.take().unwrap();
        let region = PixelRect::full(extent);
        let key = cache.refinement_interest(0, region).key;
        pages::evict_composite_pages_where(&cache, &[region], |page| page.level == 0);
        let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        let mut capture = |scene: &mut Scene, r: &mut WgpuRasterizer, encoder: &mut crate::submission::CommandEncoder, spent: bool| {
            let mut budget = work(false);
            if spent { budget.spend(budget.remaining()); }
            cache.exact_capture(scene, r, frame, encoder, &mut budget, &mut Pass { started: spent, owed: false, closed: None },
                &mut Vec::new(), &key, None, None, &|_| Class::Visible, Allowance::Fresh).unwrap()
        };
        assert!(matches!(capture(&mut scene, &mut r, &mut encoder, true), Outcome::Deferred), "the cell is admitted but not drawn yet");
        drop(scene.trim_scratch(1));
        scene.tiers.gpu.update_limit(0);
        assert!(matches!(capture(&mut scene, &mut r, &mut encoder, false), Outcome::Waiting(_) | Outcome::Deferred), "the cell stalls on its second scratch page");
        assert_eq!(super::super::tests::unencoded_job_counts(&scene), [0, 0], "the next unit must not encode the stalled cell's jobs");
        scene.tiers.gpu.update_limit(u64::MAX);
        assert!(matches!(capture(&mut scene, &mut r, &mut encoder, false), Outcome::Committed), "the cell finishes once it has room");
        r.uploads.finish(&encoder);
        encoder.submit(&r.queue);
        complete(&r);
    }
}
