use super::*;
use layer_engine::{PenEvent,PenPhase,SampleFlags};
use layer_ui::{CommandId,Platform,PreferenceAction,PreferenceId,PreferenceValue,UiAction,UiSession};

type Contents=BTreeMap<TileKey,Vec<u8>>;
struct Canvas {session:UiSession<WgpuRasterizer>,clock:std::time::Instant}
impl Canvas {
    fn new()->Self {
        let document=layer_core::Document::new(layer_core::PortableId::random(),512,256,layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let mut session=UiSession::new(Self::renderer(&document),document,[900,600],Platform::Gtk).unwrap();
        session.dispatch(UiAction::Preferences {action:PreferenceAction::Edit {id:PreferenceId::Feedback,value:PreferenceValue::Bool(false)}}).unwrap();
        session.dispatch(UiAction::SelectBrush {id:layer_core::DefaultBrushPreset::GPen as u32}).unwrap();
        session.dispatch(UiAction::SetBrushSize {value:40.}).unwrap();
        let mut canvas=Self {session,clock:std::time::Instant::now()};canvas.finish();canvas
    }
    fn renderer(document:&layer_core::Document)->WgpuRasterizer {crate::memory::memory_tests::legacy_scene_renderer(document.composition().color)}
    fn frame(&mut self)->Result<(),String> {
        let now=1_000_000_000+self.clock.elapsed().as_nanos() as u64;
        let result=self.session.frame(now,now).map(drop);crate::test_support::complete(self.session.renderer_mut());result
    }
    fn finish(&mut self) {
        crate::test_support::wait_until("the canvas must settle",|| {
            self.frame().unwrap();let engine=self.session.engine();
            if !self.session.holding_input() && !engine.has_pending_input() && !engine.has_pending_document_edits()
                && !engine.raster_backing_pending() && !engine.has_active_stroke() && self.session.require_document_idle().is_ok() {Ok(())} else {Err(())}
        });
    }
    fn pen(&mut self,sequence:u64,phase:PenPhase,point:[f32;2]) {
        let [a,b,c,d,x,y]=self.session.camera().document_to_surface();
        self.session.pen(PenEvent {timestamp_ns:sequence*100_000_000,view_revision:self.session.camera().revision,
            pressure:if phase==PenPhase::Up {0.}else {1.},
            ..crate::test_support::pen(sequence,phase,[a*point[0]+c*point[1]+x,b*point[0]+d*point[1]+y],SampleFlags::PRIMARY)});
    }
    fn fail_raster_backing(&mut self) {
        let runtime=self.session.renderer_mut().raster.as_ref().unwrap();
        *runtime.worker.as_ref().unwrap().error.lock().unwrap()=Some("Raster backing failed".into());
    }
    fn fail_frame(&mut self) {
        crate::test_support::wait_until("the frame after a raster backing failure must fail",||self.frame().err().ok_or(()));
    }
    fn restart(&mut self) {
        self.session.suspend_renderer().unwrap();
        let renderer=Self::renderer(self.session.engine().document());
        drop(self.session.replace_renderer(renderer).unwrap());self.finish();
    }
    fn contents(&self)->Vec<Contents> {
        self.session.engine().document().artwork.paint.iter().map(|(_,_,source)|source.raster.wait_data().unwrap().tiles.iter()
            .map(|(key,tile)|(*key,tile.wait_backing().unwrap().decode_on_worker().unwrap())).collect()).collect()
    }
}

#[test]
fn a_restart_after_a_failed_stroke_commit_restores_the_pixels_from_before_the_stroke() {
    let mut canvas=Canvas::new();
    canvas.pen(1,PenPhase::Down,[112.,96.]);canvas.pen(2,PenPhase::Move,[256.,96.]);canvas.pen(3,PenPhase::Up,[400.,96.]);canvas.finish();
    let before=canvas.contents();let checkpoint=canvas.session.engine().checkpoint();
    assert!(before.iter().any(|layer|!layer.is_empty()));
    canvas.pen(4,PenPhase::Down,[112.,160.]);canvas.pen(5,PenPhase::Move,[256.,160.]);canvas.frame().unwrap();
    canvas.fail_raster_backing();
    canvas.pen(6,PenPhase::Up,[400.,160.]);canvas.fail_frame();
    assert_eq!(canvas.session.engine().metrics().committed_strokes,2,"the failed frame is the one that commits the stroke");
    canvas.restart();
    let after=canvas.contents();
    assert!(after==before,"the layer keeps the pixels from before the failed stroke: {:?} tiles became {:?}",
        before.iter().map(Contents::len).collect::<Vec<_>>(),after.iter().map(Contents::len).collect::<Vec<_>>());
    assert_eq!(canvas.session.engine().checkpoint(),checkpoint,"the stroke whose commit failed leaves history");
}

#[test]
fn a_restart_after_a_failed_bake_restores_the_layers_from_before_the_bake() {
    let mut canvas=Canvas::new();
    canvas.pen(1,PenPhase::Down,[112.,96.]);canvas.pen(2,PenPhase::Move,[256.,96.]);canvas.pen(3,PenPhase::Up,[400.,96.]);canvas.finish();
    let before=canvas.contents();let checkpoint=canvas.session.engine().checkpoint();
    canvas.fail_raster_backing();
    canvas.session.dispatch(UiAction::Invoke {command:CommandId::MergeVisible}).unwrap();
    assert_ne!(canvas.session.engine().checkpoint(),checkpoint);
    canvas.fail_frame();
    canvas.restart();
    let after=canvas.contents();
    assert!(after==before,"the layers keep the pixels from before the failed bake: {:?} tiles became {:?}",
        before.iter().map(Contents::len).collect::<Vec<_>>(),after.iter().map(Contents::len).collect::<Vec<_>>());
    assert_eq!(canvas.session.engine().checkpoint(),checkpoint,"the bake whose commit failed leaves history");
}

#[test]
fn every_layer_root_reader_shows_the_resident_layer_while_its_root_is_refused() {
    let mut document=layer_core::Document::new(layer_core::PortableId::random(),96,64,layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
    let target=document.working.target.unwrap();
    let resident=crate::test_support::tiled_raster(document.composition().color,&[[0,0]]);
    document.apply(layer_core::Edit::SetRaster {target,revision:resident.clone()}).unwrap();
    let extent=document.composition().size;
    let mut r=WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    crate::test_support::submit_settled(&mut r,crate::test_support::packet(document.scene(),extent));
    let shown=r.current_raster_version(target,RasterPlane::Color,[0,0]).unwrap();
    let refused=RasterRevision::pending();
    document.apply(layer_core::Edit::SetRaster {target,revision:refused.clone()}).unwrap();
    refused.publish(Err("Not enough memory to submit the raster edit".into())).unwrap();
    let restore=[(target,refused)];
    let frame=FramePacket {restore_rasters:&restore,..crate::test_support::packet(document.scene(),extent)};
    {
        let resident_roots=r.resident_roots(frame);
        let frame=resident_roots.packet(frame);
        let scene=frame.scene;
        let resident=|root:&RasterRevision|root.content_fingerprint().is_some()&&root.content_fingerprint()==resident.content_fingerprint();
        let readers:[(&str,Result<bool,GpuRasterError>);8]=[
            ("scene root",Ok(scene.raster(target).is_some_and(resident))),
            ("restore root",Ok(frame.restore_rasters.iter().all(|(_,root)|resident(root)))),
            ("raster versions",r.raster_versions(scene,target).map(|versions|versions.tile(RasterPlane::Color,[0,0]).matches(&shown)==Some(true))),
            ("declared versions",contents::declared_versions(scene,target).map(|versions|versions.tile(RasterPlane::Color,[0,0]).matches(&shown)==Some(true))),
            ("tile version",r.raster_version_for(scene,target,RasterPlane::Color,[0,0]).map(|version|version.matches(&shown)==Some(true))),
            ("tile",r.raster_tile_for(scene,target,RasterPlane::Color,[0,0]).map(|tile|tile.is_some())),
            ("restore backing",Ok(r.raster_restore_backing_ready(frame))),
            ("dependencies",Ok(r.raster_dependencies_ready(frame,None))),
        ];
        for (reader,outcome) in readers {assert_eq!(outcome,Ok(true),"{reader} reads the resident layer while its root is refused");}
    }
    crate::test_support::submit_settled(&mut r,crate::test_support::packet(document.scene(),extent));
    assert_eq!(r.current_raster_version(target,RasterPlane::Color,[0,0]).unwrap().matches(&shown),Some(true),"a frame with a refused root keeps the resident layer");
}

#[test]
fn a_failed_root_without_a_runtime_entry_keeps_a_multi_turn_restore_from_restarting() {
    let extent = [5 * PAGE_SIZE, 4 * PAGE_SIZE];
    let tiles: Vec<[u32; 2]> = (0..17u32).map(|index| [index % 5, index / 5]).collect();
    let mut artwork = layer_core::authored::Artwork::new(extent).unwrap();
    let (_, stored) = crate::test_support::add_paint(&mut artwork, "Stored", extent);
    let (_, failed_first) = crate::test_support::add_paint(&mut artwork, "Failed first", extent);
    let document = layer_core::Document::from_artwork(artwork).unwrap();
    let color = document.composition().color;
    let raster_with = |salt: u8| {
        RasterRevision::backed(RasterData {
            tiles: tiles.iter().map(|&coordinate| {
                let bytes: Vec<u8> = (0..layer_core::raster::TILE_SIZE * layer_core::raster::TILE_SIZE)
                    .flat_map(|i| [(i as u8).wrapping_add(salt), (i >> 8) as u8, (coordinate[0] * 17 + coordinate[1] * 31) as u8, 255])
                    .collect();
                (TileKey { plane: RasterPlane::Color, coordinate }, RasterTile::backed(TileBlob::encode(color.paint_descriptor(), &bytes).unwrap()))
            }).collect(),
            watercolor: None,
        })
    };
    let refused_root = || {
        let root = RasterRevision::pending();
        root.publish(Err("Not enough memory to submit the raster edit".into())).unwrap();
        root
    };
    let mut document = document;
    document.apply(layer_core::Edit::SetRaster { target: stored, revision: raster_with(1) }).unwrap();
    document.apply(layer_core::Edit::SetRaster { target: failed_first, revision: refused_root() }).unwrap();

    let dabs: Vec<_> = tiles.iter().map(|&[x, y]| {
        crate::tests::test_dab([(x * PAGE_SIZE + PAGE_SIZE / 2) as f32, (y * PAGE_SIZE + PAGE_SIZE / 2) as f32], [0.2, 0.4, 0.8, 1.0], 1.0)
    }).collect();
    let batch = layer_render::DabBatch {
        dab_count: dabs.len() as u32,
        stroke_start: true,
        stroke_end: false,
        ..crate::test_support::dab_batch(stored, crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen), layer_core::Rect::from_extent(extent))
    };

    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let drive = |r: &mut WgpuRasterizer, doc: &layer_core::Document, stroke_id: u64, label: &str| {
        let batch = layer_render::DabBatch {
            stroke_id: layer_core::StrokeId(stroke_id),
            ..batch.clone()
        };
        let frame = FramePacket {
            dabs: &dabs,
            dab_batches: std::slice::from_ref(&batch),
            ..crate::test_support::packet(doc.scene(), extent)
        };
        let deadline = std::time::Instant::now() + crate::READBACK_TIMEOUT;
        let (mut held_turns, mut runnable_turns) = (0usize, 0usize);
        loop {
            r.poll_pending(frame.view).unwrap();
            crate::test_support::pace(r);
            match r.submission_turn(frame, None) {
                layer_render::SubmissionTurn::Ready(ready) => {
                    r.submit_ready(ready, frame).unwrap();
                    break;
                }
                layer_render::SubmissionTurn::Held => {
                    if r.restore_preflight.is_some() {
                        held_turns += 1;
                        if r.restore_preparation() == Some(crate::frame_demand::Outstanding::Runnable) {
                            runnable_turns += 1;
                            assert!(runnable_turns <= 32, "{label}: restore kept restarting instead of finishing across turns");
                        }
                    }
                }
                layer_render::SubmissionTurn::Refused(_, error) => panic!("{label}: unexpected refusal: {error}"),
            }
            assert!(std::time::Instant::now() < deadline, "{label}: timed out waiting for multi-turn restore");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(held_turns >= 1, "{label}: restore must take at least two turns");
    };

    assert!(r.raster.is_none());
    drive(&mut r, &document, 1, "missing raster runtime");
    assert!(r.raster.is_some());

    let mut artwork = document.artwork.clone();
    let (_, failed_second) = crate::test_support::add_paint(&mut artwork, "Failed second", extent);
    let mut document = layer_core::Document::from_artwork(artwork).unwrap();
    document.apply(layer_core::Edit::SetRaster { target: stored, revision: raster_with(2) }).unwrap();
    document.apply(layer_core::Edit::SetRaster { target: failed_second, revision: refused_root() }).unwrap();
    assert!(!r.raster.as_ref().unwrap().targets.contains_key(&failed_second));
    drive(&mut r, &document, 2, "missing target entry");
}
