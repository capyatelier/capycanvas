use super::*;
use std::collections::{BTreeMap, BTreeSet};
use wgpu::util::DeviceExt;

const LIMIT:u64=32*1024*1024;
type Key=(SourceTarget,[u32;2]);

pub(super) struct Preview<'a> {
    pub level: u32, pub contribution: bool,
    pub layers: &'a BTreeMap<SourceTarget, BTreeSet<[u32; 2]>>,
}
impl Preview<'_> {
    fn sole_id(&self) -> Option<SourceTarget> {
        (self.layers.len() == 1).then(|| *self.layers.keys().next().unwrap())
    }
    fn contains(&self, id: SourceTarget, c: [u32; 2]) -> bool {
        self.layers.get(&id).is_some_and(|tiles| tiles.contains(&c))
    }
}

pub(super) struct ChangedCells {
    pub disabled:wgpu::Buffer,
    pages:BTreeMap<Key,wgpu::Buffer>,
    forced:BTreeSet<Key>,
    retired:Vec<wgpu::Buffer>,
    side:u32,
    admission:Option<display_mips::Plan>,
    baseline:Option<Arc<crate::scene::scale::SignatureFrame>>,
    charge:crate::residency::Charge,
}
impl ChangedCells {
    pub fn new(device:&PipelineDevice,display:&Arc<crate::residency::Tier>)->Self {
        let disabled=device.create_buffer(&wgpu::BufferDescriptor {
            label:Some("disabled changed cells"),size:20,usage:wgpu::BufferUsages::STORAGE,mapped_at_creation:false,
        });
        let charge=display.charge(disabled.size());
        Self {disabled,pages:BTreeMap::new(),forced:BTreeSet::new(),retired:Vec::new(),side:1,admission:None,baseline:None,charge}
    }
    fn recharge(&mut self,r:&WgpuRasterizer) {
        let bytes=self.storage_bytes();
        if self.charge.bytes()!=bytes || !Arc::ptr_eq(self.charge.tier(),&r.scene_tiers.display) {self.charge=r.scene_tiers.display.charge(bytes);}
    }
    pub fn storage_bytes(&self)->u64 {
        self.disabled.size()+self.pages.first_key_value().map_or(0,|(_,b)|b.size()*self.pages.len() as u64)
    }
    pub fn take_retired(&mut self)->Vec<wgpu::Buffer> {std::mem::take(&mut self.retired)}
    fn retire(&mut self,r:&WgpuRasterizer,wanted:&BTreeSet<Key>,side:u32) {
        let retired:BTreeSet<_>=self.pages.keys().copied().filter(|key|side!=self.side || !wanted.contains(key)).collect();
        for ((id,coordinate),buffer) in self.pages.extract_if(..,|key,_|retired.contains(key)) {
            r.forget_bindings(Some(id),coordinate,&[],std::slice::from_ref(&buffer));
            self.retired.push(buffer);
        }
        if self.pages.is_empty() {self.baseline=None;}
        self.recharge(r);
    }
    pub fn baseline(&self)->Option<&Arc<crate::scene::scale::SignatureFrame>> {self.baseline.as_ref()}
    pub fn buffer(&self,id:SourceTarget,coordinate:[u32;2])->Option<&wgpu::Buffer> {
        self.pages.get(&(id,coordinate))
    }
    pub fn reusable(&self,id:SourceTarget,coordinate:[u32;2])->Option<&wgpu::Buffer> {
        (!self.forced.contains(&(id,coordinate))).then(||self.buffer(id,coordinate)).flatten()
    }
    pub fn force_all(&mut self) {self.forced.extend(self.pages.keys().copied());}
    fn force_source(&mut self,id:SourceTarget) {
        self.forced.extend(self.pages.range((id,[0,0])..=(id,[u32::MAX;2])).map(|(key,_)|*key));
    }
    pub fn force(&mut self,id:SourceTarget,region:PixelRect) {
        self.forced.extend(page_coordinates(region).map(|c|(id,c)));
    }
    pub fn prepare(&mut self,r:&WgpuRasterizer,packet:FramePacket<'_>,tiles:&[Vec<brush_tiles::BrushTile>],unchanged:bool,encoder:&mut submission::CommandEncoder) {
        let Some(cache)=r.scale_display.as_ref().filter(|c|c.evaluation==scene::scale::Evaluation::Display && c.plan.level>0) else {
            self.retire(r,&BTreeSet::new(),self.side);self.admission=None;return;
        };
        let available=r.memory.display_grant()
            .saturating_sub(cache.storage_bytes()+r.scene.as_ref().map_or(0,|scene|scene.working_bytes()));
        if unchanged && self.admission==Some(cache.plan) && self.storage_bytes()<=LIMIT && self.storage_bytes()<=available
            && !packet.reset_layers && !packet.composite_all
            && packet.restore_rasters.is_empty() && packet.dabs.is_empty() && packet.dab_batches.is_empty()
            && r.transform_damage.is_empty() && r.document_damage.is_empty() && r.transform_preview.is_none() && r.moving_layer.is_none() && r.moving_pixels.is_empty()
            && r.preview_layers.is_empty()
            && !r.stamp.has_any_overlay() {return;}
        self.admission=None;
        self.forced.clear();
        let side=(1<<cache.plan.level).min(PAGE_SIZE);
        let allowed=!packet.reset_layers && !packet.composite_all && packet.restore_rasters.is_empty()
            && scene::same_metadata(r,packet);
        let wanted:BTreeSet<_>=r.paint_layers.iter().filter(|l|allowed && cache.native_preview_input(packet,l.id)
            && packet.scene.target_offset(l.id)==[0; 2]).flat_map(|l|l.pages.iter().map(|p|(l.id,p.coordinate)))
            .filter(|&(id,c)|!r.base_copy(packet.scene,id,c))
            .chain(tiles.iter().zip(packet.dab_batches).filter(|(_,b)|allowed && cache.native_preview_input(packet,b.target)
                && packet.scene.target_offset(b.target)==[0; 2]).flat_map(|(t,b)|t.iter().map(|t|(b.target,t.coordinate))))
            .chain(r.preview_layers.iter().filter(|&(&id, _)| !packet.commit_rasters && allowed && r.preview_contribution && cache.native_preview_input(packet, id))
                .flat_map(|(&id, layer)| layer.pages.iter().filter(|p| layer.footprint.contains(&p.coordinate))
                    .map(move |p| (id, p.coordinate)))).collect();
        let bytes=16+u64::from((PAGE_SIZE/side).pow(2))*4;
        let required=self.disabled.size()+wanted.len() as u64*bytes;
        if required>LIMIT || required>available {
            self.retire(r,&BTreeSet::new(),self.side);return;
        }
        self.retire(r,&wanted,side);
        let missing=wanted.iter().filter(|key|!self.pages.contains_key(key)).count() as u64*bytes;
        let Ok(reservation)=r.admit_display(None,crate::residency::Class::Authored,missing,crate::frame_demand::Allowance::Fresh) else {
            self.retire(r,&BTreeSet::new(),self.side);return;
        };
        self.admission=Some(cache.plan);
        self.baseline=cache.expected_frame();
        self.side=side;
        for key in wanted {
            let buffer=self.pages.entry(key).or_insert_with(|| {
                let mut data=vec![0u8;bytes as usize];
                data[..4].copy_from_slice(&side.to_le_bytes());data[4..8].copy_from_slice(&1u32.to_le_bytes());
                r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {label:Some("source changed cells"),contents:&data,
                    usage:wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_DST|wgpu::BufferUsages::COPY_SRC})
            });
            encoder.clear_buffer(buffer,16,None);
        }
        self.recharge(r);drop(reservation);
        for batch in packet.dab_batches {
            if is_stamp_batch(batch) {
                if crate::stamp::batch_has_fed_dabs(batch, packet.dabs) {
                    self.force_source(batch.target);
                }
            } else if is_pooled_contact_batch(batch) {
                if crate::stamp::contact::batch_has_fed_dabs(batch, packet.dabs) {
                    self.force_source(batch.target);
                }
            } else if batch.kind!=DabBatchKind::Preview && (!r.in_place_dry_material(batch) || (batch.stroke_end && batch.style.execution.heals())) {
                self.force_source(batch.target);
            }
        }
        for target in r.stamp.overlay_targets() {
            self.force_source(target);
        }
        for &(id,region) in &r.transform_damage {self.force(id,region);}
        if packet.dab_batches.iter().any(|b|!matches!(b.target,SourceTarget::Paint(_)))
            || r.transform_damage.iter().any(|(id,_)|!matches!(id,SourceTarget::Paint(_))) {self.force_all();}
    }
    pub fn prepare_preview(&mut self,r:&WgpuRasterizer,old:&Preview<'_>,new:&Preview<'_>) {
        let same_sole = old.sole_id().is_some() && old.sole_id() == new.sole_id();
        for (&id, layer) in &r.preview_layers {
            for page in &layer.pages {
                let warm=same_sole && old.level==new.level && old.contribution && new.contribution
                    && old.contains(id,page.coordinate) && new.contains(id,page.coordinate) && !page.active_secondary
                    && page.primary.preview()==Some((id,page.coordinate))
                    && page.primary.size().width==PAGE_SIZE>>new.level && page.primary.size().height==PAGE_SIZE>>new.level
                    && page.primary.format()==r.device.working_format() && (1<<new.level)<=self.side
                    && r.pipelines.dry_material.in_place();
                if !warm {page.primary.set_preview(None);}
                if let Some(secondary)=&page.secondary {secondary.set_preview(None);}
            }
        }
        for state in [old,new] {
            for (&id, tiles) in state.layers {
                for &coordinate in tiles {
                    if !r.preview_layers.get(&id).is_some_and(|layer| layer.pages.all_at(coordinate).any(|p|p.primary.preview()==Some((id,coordinate)))) {
                        self.forced.insert((id,coordinate));
                    }
                }
            }
        }
    }
    pub fn preview_reusable(&self,r:&WgpuRasterizer,id:SourceTarget,coordinate:[u32;2],surface:&resident::Resident<PageSurface>)->bool {
        surface.preview()==Some((id,coordinate)) && surface.format()==r.device.working_format()
            && surface.size().width==PAGE_SIZE>>r.preview_level && surface.size().height==PAGE_SIZE>>r.preview_level
            && (1<<r.preview_level)<=self.side && self.reusable(id,coordinate).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retiring_changed_cells_visits_only_the_bindings_held_at_the_retired_pages() {
        let doc=crate::memory::memory_tests::layered_raster_document(8,8);
        let extent=doc.composition().size;
        let open=|| {
            let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
            crate::test_support::submit_settled(&mut r,crate::test_support::packet(doc.scene(),extent));r
        };
        let retire_every_page=|r:&mut WgpuRasterizer| {
            for index in 0..r.paint_layers.len() {
                for coordinate in page_coordinates(PixelRect::full(extent)) {
                    if r.paint_layers[index].pages.at(coordinate).is_none() {
                        let page=r.create_page(coordinate,"retired changed cells");r.paint_layers[index].pages.push(page);
                    }
                }
            }
            let mut cells=r.changed_cells.take().unwrap();
            for layer in &r.paint_layers {for page in &layer.pages {cells.pages.insert((layer.id,page.coordinate),r.device.create_buffer(&wgpu::BufferDescriptor {
                label:None,size:20,usage:wgpu::BufferUsages::STORAGE,mapped_at_creation:false}));}}
            let (keys,side,before)=(cells.pages.len(),cells.side,crate::test_support::PassCounts::snapshot());
            cells.retire(r,&BTreeSet::new(),side);
            r.changed_cells=Some(cells);
            (keys,crate::test_support::PassCounts::snapshot().delta(before).binding_visits)
        };
        let (keys,visits)=retire_every_page(&mut open());
        assert!(keys>=8*64,"every page of every layer has changed cells: {keys}");
        assert_eq!(visits,0,"with no binding cached, retiring {keys} changed-cell pages visits no surface");
        let mut r=open();
        let target=r.paint_layers[0].id;
        let dab=crate::tests::test_dab([700.,700.],[0.9,0.1,0.3,1.],0.8);
        let batch=crate::test_support::dab_batch(target,crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen),dab.bounds());
        crate::test_support::submit_settled(&mut r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),..crate::test_support::packet(doc.scene(),extent)});
        let holders=4*page_coordinates(crate::pixel_rect::pixel_rect(dab.bounds(),extent)).count() as u64;
        let (keys,visits)=retire_every_page(&mut r);
        assert!((1..=holders).contains(&visits),"retiring {keys} changed-cell pages visited {visits} surfaces; only the {holders} at the stroke's pages hold its bindings");
    }
}
