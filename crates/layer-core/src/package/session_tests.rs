use crate::package::session_store::tests::SavedSession;
use crate::{authored::*, color::{ColorProfile, ColorReduction, RgbColor, RgbSpace, ProofRecipe, TwoTone, TwoToneColors, hdr::SdrRendition},
    raster::{RasterData, RasterPlane, RasterRevision, RasterTile, RasterWatercolor, TileBlob, TileKey, TILE_SIZE},
    BlendSpace, Document, DocumentNames, Edit, Editor, EffectInstance, EffectValue, ImageResolution,
    LayerBlend, Lut3d, PhotoMetadata, Point,
    ProjectLimits, RulerGeometry, Selection, SelectionMaskProperties, SelectionPixels};
use serde_json::json;
use std::{collections::BTreeSet, sync::{Arc, atomic::AtomicBool}};

#[path="session_compat.rs"]
pub(crate) mod compat;

fn raster(plane:RasterPlane,marker:u8,material:bool)->RasterRevision {
    let planes=if material {vec![plane,RasterPlane::WatercolorWetness]}else{vec![plane]};
    RasterRevision::backed(RasterData {
        tiles:planes.into_iter().map(|plane|{let descriptor=plane.descriptor(Default::default());
            (TileKey {plane,coordinate:[0,0]},RasterTile::backed(TileBlob::encode(descriptor,
                &vec![marker;descriptor.byte_len([TILE_SIZE;2]).unwrap()]).unwrap()))}).collect(),
        watercolor:material.then_some(RasterWatercolor {wet_edge:0.25,burnt_edge:0.5,edge_width:2.}),
    })
}
fn pixels()->Selection {
    Selection::pixels(Arc::new(SelectionPixels::new([9,2],[0,0,9,2],vec![0x43214321,4,0x12341234,1]).unwrap()))
}
fn lut(marker:f32)->Arc<Lut3d> {
    Arc::new(Lut3d::from_samples(2,[[0.;3],[1.;3]],Arc::from("Lookup 色"),vec![[marker;3];8].into()).unwrap())
}
fn fixture()->Editor {fixture_with(true)}
fn fixture_with(newer:bool)->Editor {
    let initial=Document::new(PortableId::random(),19,11,DocumentNames {paint:"Ink 色".into(),paper:"Paper".into()});
    let mut art=initial.artwork.clone();
    let paint=art.paint.iter().next().unwrap().0;
    let ink=initial.working.occurrence.unwrap();
    let original=crate::color::source::rgba8_source([19,11],|x,y|[x as u8,y as u8,73,255]);
    *art.paint.get_mut(paint).unwrap()=PaintSource {domain:[19,11],raster:raster(RasterPlane::Color,23,true),base:Some(PaintBase::new(Image::new(original))),operations:Arc::default()};
    let coverage=art.coverage.insert(PortableId::random(),CoverageSource {domain:[19,11],raster:raster(RasterPlane::Mask,127,false),
        default_coverage:0.375,operations:Arc::default()}).unwrap();
    *art.occurrences.get_mut(ink).unwrap()=Occurrence {content:OccurrenceContent::Paint(paint),name:"Ink 色".into(),visible:false,
        opacity:0.625,blend:LayerBlend::Multiply,locked:true,position_locked:newer,pixels_locked:newer,alpha_locked:true,reference:true,color_reduction:newer.then_some(ColorReduction::Grayscale),attachment:Attachment::None,
        offset:[2,-3],
        mask:Some(MaskUse {source:coverage,enabled:false,linked:false,inverted:true,offset:[3,1]})};
    let saved=art.selections.insert(PortableId::random(),SavedSelection {selection:pixels(),}).unwrap();
    let selection=art.occurrences.insert(PortableId::random(),Occurrence::new(OccurrenceContent::Selection(saved),"Selected 色")).unwrap();
    let program=crate::bundled_effect_catalog().get("color_lookup").unwrap().program();
    let mut effect=EffectInstance::new(program.clone());effect.set("resource",EffectValue::Lut3d(Some(lut(0.25)))).unwrap();
    let lookup=art.effects.insert(PortableId::random(),EffectApplication::new(effect.program,effect.values,[19,11])).unwrap();
    let lookup_occurrence=art.occurrences.insert(PortableId::random(),Occurrence::new(OccurrenceContent::Effect(lookup),"Lookup 色")).unwrap();
    let stack=art.compositions.get(art.root).unwrap().result;
    let mut entries=art.stacks.get(stack).unwrap().entries.clone();entries.extend([lookup_occurrence,selection]);
    *art.stacks.get_mut(stack).unwrap()=Stack {entries};
    art.guides.insert(PortableId::random(),Guides {rulers:vec![crate::Ruler::new(PortableId::random(),RulerGeometry::Straight {start:Point{x:1.,y:2.},end:Point{x:9.,y:3.},parallel:true})]}).unwrap();
    art.metadata=Arc::new(PhotoMetadata {exif:Some(Resource::from(vec![11;53])),xmp:Some(Resource::from(vec![13;67])),iptc:Some(Resource::from(vec![17;31]))});
    let mut document=Document::from_artwork(art).unwrap();
    document.working=WorkingState {generation:0,selection:Some(pixels()),selection_overlays:SelectionOverlays {
        visibility:[(selection,false)].into(),properties:[(saved,SelectionMaskProperties {
            color:RgbColor {space:RgbSpace::DisplayP3,rgba:[0.25,0.5,0.75,1.],linear_rgb:None},opacity:0.75})].into()},
        layer_selection:[ink,selection].into(),layer_anchor:Some(ink),solo_visibility:Some([(ink,true),(selection,false)].into()),
        occurrence:Some(ink),target:Some(SourceTarget::Coverage(coverage)),inspect_mask:Some(ink),view_origin:[-300,17],vector_items:None};
    Editor::new(document)
}
fn edit_family(edit:&Edit)->&'static str {
    match edit {
        Edit::Composition(_)=>"composition",Edit::Stack(_)=>"stack",Edit::Occurrence(_)=>"occurrence",
        Edit::ImageObject(_)=>"image",Edit::Vector(_)=>"vector",Edit::Paint(_)=>"paint",Edit::Coverage(_)=>"coverage",Edit::Effect(_)=>"effect",
        Edit::SavedSelection(_)=>"selection",Edit::Guides(_)=>"guides",Edit::Output(_)=>"output",Edit::ImportReport(_)=>"import_report",Edit::ImportNote(_)=>"import_note",Edit::Working(_)=>"working",
        Edit::Batch(_)=>"batch",Edit::SetRaster{..}=>"raster",
    }
}
fn perform_all(editor:&mut Editor) {
    let mut families=BTreeSet::new();
    macro_rules! perform {($edit:expr)=>{{let edit=$edit;families.insert(edit_family(&edit));editor.perform(edit).unwrap();}};}
    macro_rules! change {
        ($store:ident,$variant:ident,$handle:expr,$value:expr)=>{{
            let edit=Edit::$variant(RecordChange::replace(&editor.document().artwork.$store,$handle,Some($value)).unwrap());
            perform!(edit);
        }};
    }
    let art=&editor.document().artwork;
    let root=art.root;let stack=art.compositions.get(root).unwrap().result;
    let ink=editor.document().working.occurrence.unwrap();
    let paint=art.paint.iter().next().unwrap().0;let coverage=art.coverage.iter().next().unwrap().0;
    let saved=art.selections.iter().next().unwrap().0;let guides=art.guides.iter().next().unwrap().0;
    let lookup=art.effects.iter().find(|(_,_,e)|e.program.id.as_ref()=="color_lookup").unwrap().0;
    let output=art.default_output;
    let composition=art.compositions.get(root).unwrap();
    let composition=Composition {size:[23,17],color:composition.color,blend:BlendSpace::Linear,
        resolution:Some(ImageResolution::ppi(240)),result:stack};
    change!(compositions,Composition,root,composition);
    let mut entries=editor.document().artwork.stacks.get(stack).unwrap().entries.clone();entries.rotate_left(1);
    change!(stacks,Stack,stack,Stack {entries});
    let mut occurrence=editor.document().artwork.occurrences.get(ink).unwrap().clone();occurrence.name="Renamed 🖌".into();occurrence.opacity=0.375;
    change!(occurrences,Occurrence,ink,occurrence);
    change!(paint,Paint,paint,PaintSource {domain:[19,11],raster:raster(RasterPlane::Color,37,true),
        base:Some(PaintBase::new(Image::new(crate::color::source::rgba8_source([19,11],|x,y|[y as u8,x as u8,97,255])))),operations:Arc::default()});
    change!(coverage,Coverage,coverage,CoverageSource {domain:[19,11],raster:raster(RasterPlane::Mask,79,false),default_coverage:0.625,operations:Arc::default()});
    let mut program=crate::effect_catalog::custom_program("color_lookup");
    Arc::make_mut(&mut Arc::make_mut(&mut program).parameters).iter_mut().find(|parameter|parameter.key.as_ref()=="resource").unwrap().dimension=Dimension::Normalized;
    let mut effect=EffectInstance::new(program);effect.set("resource",EffectValue::Lut3d(Some(lut(0.75)))).unwrap();
    change!(effects,Effect,lookup,EffectApplication::new(effect.program,effect.values,[19,11]));
    change!(selections,SavedSelection,saved,SavedSelection {selection:Selection::polygon(vec![Point{x:2.,y:1.},Point{x:17.,y:1.},Point{x:17.,y:8.}]).unwrap(),});
    change!(guides,Guides,guides,Guides {rulers:vec![crate::Ruler::new(PortableId::random(),RulerGeometry::Radial {center:Point{x:7.,y:5.}})]});
    let mut proof=ProofRecipe::new("Print 色".into(),ColorProfile::Builtin(RgbSpace::AdobeRgb));proof.simulate_paper=true;
    change!(outputs,Output,output,Output {composition:root,name:"Output 色".into(),context:EvaluationContext {elapsed:0.,phases:Arc::new(vec![(lookup,0.625)])},
        sdr:SdrRendition {exposure:0.5,contrast:1.25,headroom:2.,highlight_color:0.25,balance:0.125},proof:Some(proof)});
    let mut working=editor.document().working.clone();working.selection=Some(Selection::polygon(vec![Point{x:1.,y:1.},Point{x:8.,y:1.},Point{x:8.,y:7.}]).unwrap());
    perform!(Edit::Working(working));
    perform!(Edit::SetRaster {target:SourceTarget::Paint(paint),revision:raster(RasterPlane::Color,59,true)});
    let art=&editor.document().artwork;let mut o=art.occurrences.get(ink).unwrap().clone();o.visible=true;o.locked=false;
    let mut working=editor.document().working.clone();working.selection=None;
    perform!(Edit::Batch(vec![Edit::Occurrence(RecordChange::replace(&art.occurrences,ink,Some(o)).unwrap()),Edit::Working(working)]));
    assert_eq!(families,["composition","stack","occurrence","paint","coverage","effect","selection","guides","output","working","raster","batch"].into());
}
fn assert_raster(a:&RasterRevision,b:&RasterRevision) {
    let a=a.wait_data().unwrap();let b=b.wait_data().unwrap();
    assert_eq!(a.watercolor,b.watercolor);assert_eq!(a.tiles.len(),b.tiles.len());
    for (key,tile) in &a.tiles {
        let a=tile.wait_backing().unwrap();let b=b.tiles[key].wait_backing().unwrap();
        assert_eq!(a.descriptor,b.descriptor);assert_eq!(a.resource_id(),b.resource_id());assert_eq!(a.decode_on_worker().unwrap(),b.decode_on_worker().unwrap());
    }
}
fn assert_shader(a:&crate::EffectShader,b:&crate::EffectShader) {
    let a=a.sources().unwrap();let b=b.sources().unwrap();assert_eq!(a.len(),b.len());
    for (a,b) in a.iter().zip(b) {assert_eq!(a.id(),b.id());assert_eq!(a.as_ref(),b.as_ref());}
}
fn normalize_shader(a:&mut crate::EffectShader,b:&mut crate::EffectShader) {
    assert_shader(a,b);
    for shader in [a,b] {
        if let crate::EffectShader::Linked {sources}=shader && sources.len()==1 { *shader=crate::EffectShader::Code(sources[0].clone()); }
    }
}
fn assert_editor(expected:&Editor,actual:&Editor) {
    assert_eq!(expected.checkpoint(),actual.checkpoint());assert_eq!(expected.can_undo(),actual.can_undo());assert_eq!(expected.can_redo(),actual.can_redo());
    assert_eq!(expected.document().working,actual.document().working);assert_eq!(expected.document().next_stroke_id(),actual.document().next_stroke_id());
    let mut a=expected.document().artwork.clone();let mut b=actual.document().artwork.clone();
    for (handle,id,source) in expected.document().artwork.paint.iter() {
        let other=actual.document().artwork.paint.get(handle).unwrap();assert_eq!(actual.document().artwork.paint.id(handle),Some(id));
        assert_raster(&source.raster,&other.raster);
        if let Some(original)=&source.base {let original=&original.image;let restored=&other.base.as_ref().unwrap().image;
            for (coordinate,tile) in &original.tiles {let other=&restored.tiles[coordinate];assert_eq!(tile.resource_id(),other.resource_id());assert_eq!(tile.decode_on_worker().unwrap(),other.decode_on_worker().unwrap());}}
        b.paint.get_mut(handle).unwrap().raster=source.raster.clone();
    }
    for (handle,_,source) in expected.document().artwork.coverage.iter() {
        assert_raster(&source.raster,&actual.document().artwork.coverage.get(handle).unwrap().raster);
        b.coverage.get_mut(handle).unwrap().raster=source.raster.clone();
    }
    for (handle,id,_) in expected.document().artwork.effects.iter() {
        assert_eq!(b.effects.id(handle),Some(id));
        let left=Arc::make_mut(&mut a.effects.get_mut(handle).unwrap().program);
        let right=Arc::make_mut(&mut b.effects.get_mut(handle).unwrap().program);
        normalize_shader(&mut left.wgsl,&mut right.wgsl);assert_eq!(left.lookups.len(),right.lookups.len());
        for (a,b) in Arc::make_mut(&mut left.lookups).iter_mut().zip(Arc::make_mut(&mut right.lookups).iter_mut()) {normalize_shader(&mut a.wgsl,&mut b.wgsl);}
        if crate::bundled_effect_catalog().get(&left.id).is_none() {
            let encode=|program:&crate::EffectProgram|crate::package::effect_records::encode_program(
                &Arc::new(program.clone()),&mut crate::package::resources::ResourceInventory::default()).unwrap();
            assert_eq!(encode(left),encode(right));
            assert_eq!(EffectInstance::new(Arc::new(left.clone())).gpu_parameters(RgbSpace::Srgb).unwrap(),
                EffectInstance::new(Arc::new(right.clone())).gpu_parameters(RgbSpace::Srgb).unwrap());
            *left=right.clone();
        }
    }
    assert_eq!(a,b);
}
fn reopen(editor:&Editor)->Editor {
    let cancel=AtomicBool::new(false);
    let capture=editor.capture_session(editor.capture(11,editor.document().output().context.clone()).unwrap()).unwrap();
    let metadata=json!({"destination":"file:///private/色.capy","saved_checkpoint":3,"camera":{"zoom":1.75,"rotation":0.25}});
    let saved=SavedSession::new(&capture,metadata.clone(),&cancel).unwrap();let loaded=saved.load().unwrap();
    assert_eq!(loaded.metadata.value,metadata);assert_eq!(loaded.editor.document().working.generation,editor.document().working.generation);
    assert_editor(editor,&loaded.editor);loaded.editor
}

#[test]
fn saved_selection_overlay_visibility_is_private_and_survives_recovery() {
    let mut original=fixture();let artwork=original.document().artwork.clone();let checkpoint=original.checkpoint();
    let handle=original.document().working.selection_overlays.visibility.keys().copied().next().unwrap();
    for visible in [true,false] {
        let mut working=original.document().working.clone();working.selection_overlays.visibility.insert(handle,visible);
        original.perform(Edit::Working(working)).unwrap();assert_eq!(original.document().artwork,artwork);assert_eq!(original.checkpoint(),checkpoint);
        let restored=reopen(&original);assert_eq!(restored.document().effective_visibility(handle),visible);
        assert_eq!(restored.document().working.selection_overlays.visibility.get(&handle),Some(&visible));
    }
}
#[test]
fn every_record_and_raster_edit_restores_semantics_across_undo_redo_and_branching() {
    let mut original=fixture();original.allocate_stroke_id();original.allocate_stroke_id();perform_all(&mut original);
    for _ in 0..5 {assert!(original.undo().unwrap());}
    let mut restored=reopen(&original);assert_editor(&original,&restored);
    for redo in [true,true,false,false,true,true,true,true,true,false,false] {
        assert_eq!(if redo {original.redo()}else{original.undo()}.unwrap(),if redo {restored.redo()}else{restored.undo()}.unwrap());
        assert_editor(&original,&restored);
    }
    while original.undo().unwrap() {assert!(restored.undo().unwrap());assert_editor(&original,&restored);}
    assert!(!restored.undo().unwrap());
    while original.redo().unwrap() {assert!(restored.redo().unwrap());assert_editor(&original,&restored);}
    assert!(!restored.redo().unwrap());
    let mut restored=reopen(&restored);assert_editor(&original,&restored);
    assert!(original.undo().unwrap());assert!(restored.undo().unwrap());
    let saved_checkpoint=original.checkpoint();
    for editor in [&mut original,&mut restored] {
        let art=&editor.document().artwork;let h=editor.document().working.occurrence.unwrap();let mut occurrence=art.occurrences.get(h).unwrap().clone();occurrence.name="Branch 色".into();
        editor.perform(Edit::Occurrence(RecordChange::replace(&art.occurrences,h,Some(occurrence)).unwrap())).unwrap();
        assert!(!editor.can_redo());assert!(editor.checkpoint()>saved_checkpoint);
    }
    assert_editor(&original,&restored);
    assert_eq!(original.allocate_stroke_id(),restored.allocate_stroke_id());
}
#[test]
fn amending_after_an_undo_drops_redo_and_the_session_reopens() {
    for backed in [false,true] {
        let mut editor=fixture();
        let target=SourceTarget::Paint(editor.document().artwork.paint.iter().next().unwrap().0);
        for stroke in [1,2,3] {editor.perform(Edit::SetRaster {target,revision:raster(RasterPlane::Color,stroke,true)}).unwrap();}
        assert!(editor.undo().unwrap());assert!(reopen(&editor).redo().unwrap());
        let revision=raster(RasterPlane::Color,4,true);
        if backed {editor.amend_backed(target,revision)}else {editor.amend(Edit::SetRaster {target,revision})}.unwrap();
        assert!(!editor.can_redo());
        let mut restored=reopen(&editor);
        while editor.undo().unwrap() {assert!(restored.undo().unwrap());assert_editor(&editor,&restored);}
    }
}
#[test]
fn replayed_history_matches_validated_apply() {
    let mut editor=fixture();
    let paint=SourceTarget::Paint(editor.document().artwork.paint.iter().next().unwrap().0);
    let coverage=SourceTarget::Coverage(editor.document().artwork.coverage.iter().next().unwrap().0);
    for stroke in 0..64u8 {
        if stroke==20 {
            let art=&editor.document().artwork;let h=editor.document().working.occurrence.unwrap();
            let mut occurrence=art.occurrences.get(h).unwrap().clone();occurrence.name="Hatching 色".into();
            editor.perform(Edit::Occurrence(RecordChange::replace(&art.occurrences,h,Some(occurrence)).unwrap())).unwrap();
        }
        let (target,data)=if stroke%2==0 {(paint,raster(RasterPlane::Color,stroke,true))}else {(coverage,raster(RasterPlane::Mask,stroke,false))};
        if stroke==40 {
            let pending=RasterRevision::pending();
            editor.perform(Edit::SetRaster {target,revision:pending.clone()}).unwrap();
            pending.publish(Ok((*data.wait_data().unwrap()).clone())).unwrap();
        }else {editor.perform(Edit::SetRaster {target,revision:data}).unwrap();}
    }
    for _ in 0..5 {assert!(editor.undo().unwrap());}
    let cancel=AtomicBool::new(false);
    let capture=editor.capture_session(editor.capture(11,editor.document().output().context.clone()).unwrap()).unwrap();
    let (current,undo,redo)=capture.documents(&cancel).unwrap();
    for (replayed,entries) in [(undo,&capture.undo),(redo,&capture.redo)] {
        let mut document=current.clone();document.revision=0;document.working.generation=0;
        assert_eq!(replayed.len(),entries.len());
        for ((state,checkpoint),(edit,expected)) in replayed.iter().zip(entries.iter().rev()) {
            document.apply(edit.clone()).unwrap();
            assert_eq!(checkpoint,expected);assert_eq!(state.revision,document.revision);assert_eq!(state.working,document.working);
            assert_eq!(state.next_stroke_id,document.next_stroke_id);assert_eq!(state.artwork,document.artwork);
        }
    }
    let mut restored=reopen(&editor);
    while editor.undo().unwrap() {assert!(restored.undo().unwrap());assert_editor(&editor,&restored);}
    assert!(!restored.undo().unwrap());
    while editor.redo().unwrap() {assert!(restored.redo().unwrap());assert_editor(&editor,&restored);}
    assert!(!restored.redo().unwrap());
}

#[test]
fn color_reductions_survive_private_history() {
    let mut original=Editor::new(Document::new(PortableId::random(),19,11,DocumentNames {paint:"Paint".into(),paper:"Paper".into()}));
    let handle=original.document().working.occurrence.unwrap();
    for reduction in [Some(ColorReduction::Grayscale),Some(ColorReduction::TwoTone(TwoTone {threshold:0.3,alpha_threshold:0.,colors:TwoToneColors::White})),None] {
        let art=&original.document().artwork;let occurrence=crate::Occurrence {color_reduction:reduction,..art.occurrences.get(handle).unwrap().clone()};
        original.perform(Edit::Occurrence(RecordChange::replace(&art.occurrences,handle,Some(occurrence)).unwrap())).unwrap();
    }
    assert!(original.undo().unwrap());let mut restored=reopen(&original);
    for redo in [false,false,true,true,true,false,true] {
        assert_eq!(if redo {original.redo()}else{original.undo()}.unwrap(),if redo {restored.redo()}else{restored.undo()}.unwrap());
        assert_editor(&original,&restored);
    }
}

#[test]
fn partial_locks_survive_private_history() {
    let mut original=Editor::new(Document::new(PortableId::random(),19,11,DocumentNames {paint:"Paint".into(),paper:"Paper".into()}));
    let handle=original.document().working.occurrence.unwrap();
    for (position_locked,pixels_locked) in [(true,false),(true,true),(false,true),(false,false)] {
        let art=&original.document().artwork;
        let occurrence=crate::Occurrence {position_locked,pixels_locked,..art.occurrences.get(handle).unwrap().clone()};
        original.perform(Edit::Occurrence(RecordChange::replace(&art.occurrences,handle,Some(occurrence)).unwrap())).unwrap();
    }
    assert!(original.undo().unwrap());
    let mut restored=reopen(&original);
    for redo in [false,false,false,true,true,true,true,false] {
        assert_eq!(if redo {original.redo()}else{original.undo()}.unwrap(),if redo {restored.redo()}else{restored.undo()}.unwrap());
        assert_editor(&original,&restored);
    }
}

#[test]
fn dehaze_program_and_shared_shader_modules_survive_restart_and_history() {
    let mut original=fixture();
    let effect=original.document().artwork.effects.iter().find(|(_,_,effect)|effect.program.id.as_ref()=="color_lookup").unwrap().0;
    let program=crate::bundled_effect_catalog().get("dehaze").unwrap().program();
    assert_eq!(program.analysis(),Some(crate::EffectAnalysisKind::Dehaze));
    assert_eq!(program.wgsl.sources().unwrap().len(),3);
    let mut instance=EffectInstance::new(program.clone());instance.set("amount",EffectValue::Number(-35.)).unwrap();
    original.perform(Edit::Batch(vec![
        Edit::Effect(RecordChange::replace(&original.document().artwork.effects,effect,Some(EffectApplication::new(program.clone(),instance.values,[19,11]))).unwrap()),
    ])).unwrap();
    let mut restored=reopen(&original);
    assert!(original.undo().unwrap());assert!(restored.undo().unwrap());assert_editor(&original,&restored);
    let mut restored=reopen(&restored);
    assert!(original.redo().unwrap());assert!(restored.redo().unwrap());assert_editor(&original,&restored);
    assert_eq!(restored.document().artwork.effects.get(effect).unwrap().program.analysis(),Some(crate::EffectAnalysisKind::Dehaze));
}

#[test]
fn gradient_defaults_interpolation_hdr_colors_and_stops_survive_restart_and_history() {
    let gradient=|interpolation|crate::GradientDefinition {
        stops:vec![
            crate::GradientStop {position:0.,color:RgbColor::from_linear(RgbSpace::DisplayP3,[0.1,0.2,1.8,0.25]).unwrap()},
            crate::GradientStop {position:0.375,color:RgbColor::new(RgbSpace::AdobeRgb,[0.7,0.3,0.2,0.625]).unwrap()},
            crate::GradientStop {position:1.,color:RgbColor::from_linear(RgbSpace::Srgb,[1.25,0.4,0.05,1.]).unwrap()},
        ],interpolation,
    };
    let mut original=fixture();
    let art=&original.document().artwork;
    let effect=art.effects.iter().find(|(_,_,effect)|effect.program.id.as_ref()=="color_lookup").unwrap().0;
    let mut program=crate::effect_catalog::custom_program("gradient_map");
    Arc::make_mut(&mut Arc::make_mut(&mut program).parameters).iter_mut().find(|parameter|parameter.key.as_ref()=="gradient").unwrap()
        .default=EffectValue::Gradient(gradient(crate::ColorMixSpace::Classic));
    let mut instance=EffectInstance::new(program.clone());
    instance.set("gradient",EffectValue::Gradient(gradient(crate::ColorMixSpace::LinearRgb))).unwrap();
    original.perform(Edit::Batch(vec![
        Edit::Effect(RecordChange::replace(&art.effects,effect,Some(EffectApplication::new(program.clone(),instance.values,[19,11]))).unwrap()),
    ])).unwrap();
    for interpolation in [crate::ColorMixSpace::Oklab,crate::ColorMixSpace::Classic] {
        let mut value=gradient(interpolation);value.reverse();
        let mut instance=EffectInstance::new(program.clone());instance.set("gradient",EffectValue::Gradient(value)).unwrap();
        original.perform(Edit::Effect(RecordChange::replace(&original.document().artwork.effects,effect,
            Some(EffectApplication::new(program.clone(),instance.values,[19,11]))).unwrap())).unwrap();
    }
    assert!(original.undo().unwrap());
    let mut restored=reopen(&original);
    while original.undo().unwrap() {assert!(restored.undo().unwrap());assert_editor(&original,&restored);}
    assert!(!restored.undo().unwrap());
    let mut restored=reopen(&restored);
    while original.redo().unwrap() {assert!(restored.redo().unwrap());assert_editor(&original,&restored);}
    assert!(!restored.redo().unwrap());
    assert!(original.undo().unwrap());assert!(restored.undo().unwrap());
    for editor in [&mut original,&mut restored] {
        let instance=EffectInstance::new(program.clone());
        editor.perform(Edit::Effect(RecordChange::replace(&editor.document().artwork.effects,effect,
            Some(EffectApplication::new(program.clone(),instance.values,[19,11]))).unwrap())).unwrap();
        assert!(!editor.can_redo());
    }
    assert_editor(&original,&restored);
    let restored=reopen(&restored);
    assert_editor(&original,&restored);
}

#[test]
fn dependent_effect_and_output_phase_removal_survive_restart_and_undo() {
    let mut original=fixture();
    let art=&mut original.document.artwork;
    let effect=art.effects.iter().find(|(_,_,effect)|effect.program.id.as_ref()=="color_lookup").unwrap().0;
    let occurrence=art.occurrences.iter().find(|(_,_,occurrence)|occurrence.content==OccurrenceContent::Effect(effect)).unwrap().0;
    art.outputs.get_mut(art.default_output).unwrap().context=EvaluationContext {elapsed:0.,phases:vec![(effect,0.625)].into()};
    original.perform(original.document().delete_layers_edit(&[occurrence]).unwrap()).unwrap();
    assert!(original.document().artwork.effects.get(effect).is_none());
    assert!(original.document().output().context.phases.is_empty());
    let mut restored=reopen(&original);
    assert!(original.undo().unwrap());assert!(restored.undo().unwrap());assert_editor(&original,&restored);
    assert_eq!(restored.document().output().context.phases.as_slice(),&[(effect,0.625)]);
    let mut restored=reopen(&restored);
    assert!(original.redo().unwrap());assert!(restored.redo().unwrap());assert_editor(&original,&restored);
    assert!(restored.document().artwork.effects.get(effect).is_none());
    assert!(restored.document().output().context.phases.is_empty());
}

#[test]
fn captured_output_phases_remain_reversible_across_session_history() {
    for deferred in [false,true] {
    for navigation in [false,true] {
    let mut original=Editor::new(Document::new(PortableId::random(),32,32,DocumentNames {paint:"Layer".into(),paper:"Paper".into()}));
    let document=original.document();let art=&document.artwork;let owner=document.working.occurrence.unwrap();let stack=document.composition().result;
    let program=crate::bundled_effect_catalog().get("motion_blur").unwrap().program();
    let values=EffectInstance::new(program.clone()).values;
    let application=crate::RecordChange::insert(&art.effects,EffectApplication::new(program,values,[32;2]));
    let effect=application.handle;let mut occurrence=Occurrence::new(OccurrenceContent::Effect(effect),"Motion blur");occurrence.attachment=Attachment::Effect;
    let occurrence=crate::RecordChange::insert(&art.occurrences,occurrence);
    let mut scratch=art.occurrences.clone();scratch.change(occurrence.handle,occurrence.id,occurrence.value.clone()).unwrap();
    let paint=crate::RecordChange::insert(&art.paint,PaintSource {domain:[32,32],base:None,raster:Default::default(),operations:Default::default()});
    let base=crate::RecordChange::insert(&scratch,Occurrence::new(OccurrenceContent::Paint(paint.handle),"Base"));
    let mut placed=art.occurrences.get(owner).unwrap().clone();placed.attachment=Attachment::Clip;
    let mut entries=art.stacks.get(stack).unwrap().clone();entries.entries.insert(0,occurrence.handle);entries.entries.insert(2,base.handle);
    original.perform(Edit::Batch(vec![Edit::Effect(application),Edit::Occurrence(occurrence),Edit::Paint(paint),Edit::Occurrence(base),
        Edit::Occurrence(crate::RecordChange::replace(&art.occurrences,owner,Some(placed)).unwrap()),Edit::Stack(crate::RecordChange::replace(&art.stacks,stack,Some(entries)).unwrap())])).unwrap();
    let art=&original.document().artwork;let mut named=art.occurrences.get(owner).unwrap().clone();named.name="Renamed".into();
    original.perform(Edit::Occurrence(crate::RecordChange::replace(&art.occurrences,owner,Some(named)).unwrap())).unwrap();original.undo().unwrap();
    if navigation {
        original.redo().unwrap();let mut selected=original.document().working.clone();selected.selection=Some(Selection::empty());
        original.perform(Edit::Working(selected.clone())).unwrap();selected.selection=None;original.perform(Edit::Working(selected)).unwrap();original.undo().unwrap();
    }
    let context=EvaluationContext {elapsed:0.,phases:original.document().scene().order().iter().filter_map(|h|original.document().scene().effect_handle(*h).map(|e|(e,3.25))).collect::<Vec<_>>().into()};
    let authored=original.document().output().context.clone();let checkpoint=original.checkpoint();let cancel=AtomicBool::new(false);
    let mut capture=original.capture_session(original.capture(11,if deferred {authored.clone()}else{context.clone()}).unwrap()).unwrap();
    let artwork=Arc::make_mut(&mut capture.artwork_mut().artwork);artwork.outputs.get_mut(artwork.default_output).unwrap().context=context.clone();
    let saved=SavedSession::new(&capture,json!({}),&cancel).unwrap();
    let mut restored=saved.load().unwrap().editor;
    {
        assert_eq!(restored.checkpoint(),checkpoint);assert_eq!(restored.document().output().context,context);
        assert!(restored.redo().unwrap());assert_eq!(&restored.document().output().context,if navigation{&context}else{&authored});
        assert!(restored.undo().unwrap());assert_eq!(restored.document().output().context,context);
        if navigation {
            assert!(restored.undo().unwrap());assert_eq!(restored.document().output().context,context);assert_eq!(restored.checkpoint(),checkpoint);
            assert!(restored.undo().unwrap());assert_eq!(restored.document().output().context,authored);
        }
        assert!(restored.undo().unwrap());assert!(restored.document().artwork.effects.get(effect).is_none());assert_eq!(restored.document().output().context,authored);
        assert!(restored.redo().unwrap());assert!(restored.document().artwork.effects.get(effect).is_some());assert_eq!(&restored.document().output().context,if navigation{&authored}else{&context});
        if navigation {assert!(restored.redo().unwrap());assert_eq!(restored.document().output().context,context);assert!(restored.redo().unwrap());assert_eq!(restored.checkpoint(),checkpoint);}
    }
    assert_eq!(original.checkpoint(),checkpoint);assert_eq!(original.document().output().context,authored);
    }
    }
}

#[test]
fn attachment_chains_and_common_clip_bases_survive_restart_and_history() {
    use crate::operation_test_support as f;
    let mut document=f::document([32,32],&["Top","Curves","Saved","Blur","Shade","Base blur","Base","Backdrop","Group","Member"]);
    f::effect(&mut document,"Curves","exposure");f::effect(&mut document,"Blur","gaussian_blur");f::effect(&mut document,"Base blur","gaussian_blur");
    f::saved(&mut document,"Saved",Selection::empty());let group=f::nest(&mut document,"Group",&["Member"]);
    let top=f::id(&document,"Top");let shade=f::id(&document,"Shade");let base=f::id(&document,"Base");
    let blur=f::id(&document,"Blur");let curves=f::id(&document,"Curves");
    let mut original=Editor::new(document);
    for blend in [LayerBlend::Multiply,LayerBlend::PassThrough] {
        original.perform(original.document().group_blend_edit(group,blend).unwrap()).unwrap();
    }
    for name in ["Base blur","Blur","Curves","Shade","Top"] {
        let handle=f::id(original.document(),name);
        original.perform(original.document().attachment_edit(handle,true,false).unwrap()).unwrap();
    }
    original.perform(original.document().attachment_edit(curves,false,false).unwrap()).unwrap();original.undo().unwrap();
    let mut restored=reopen(&original);
    for editor in [&original,&restored] {
        let scene=editor.document().scene();
        assert_eq!(scene.clipping_base(top),Some(base));assert_eq!(scene.clipping_base(shade),Some(base));
        assert_eq!(scene.attached_effects(shade),[blur,curves]);assert_eq!(scene.effect_owner(curves),Some(shade));
        assert_eq!(scene.occurrence(group).unwrap().blend,LayerBlend::PassThrough);
    }
    while original.undo().unwrap() {assert!(restored.undo().unwrap());assert_editor(&original,&restored);}
    assert!(!restored.undo().unwrap());let mut restored=reopen(&restored);
    while original.redo().unwrap() {assert!(restored.redo().unwrap());assert_editor(&original,&restored);}
    assert!(!restored.redo().unwrap());
    assert!(original.undo().unwrap());assert!(restored.undo().unwrap());
    for editor in [&mut original,&mut restored] {
        editor.perform(editor.document().attach_effect_edit(blur,shade,1,false).unwrap()).unwrap();
        assert!(!editor.can_redo());assert_eq!(editor.document().scene().attached_effects(shade),[curves,blur]);
    }
    let restored=reopen(&restored);assert_editor(&original,&restored);
}

#[test]
fn custom_opaque_color_parameters_and_authored_alpha_survive_restart_and_history() {
    let mut original=fixture();let art=&original.document().artwork;
    let effect=art.effects.iter().find(|(_,_,effect)|effect.program.id.as_ref()=="color_lookup").unwrap().0;
    let mut program=crate::effect_catalog::custom_program("black_white");
    let mut instance=EffectInstance::new(program.clone());
    instance.set("tint_color",EffectValue::Color(RgbColor::from_linear(RgbSpace::DisplayP3,[0.1,0.2,1.75,0.375]).unwrap())).unwrap();
    assert!(program.parameters.iter().find(|parameter|parameter.key.as_ref()=="tint_color").unwrap().opaque);
    original.perform(Edit::Batch(vec![
        Edit::Effect(RecordChange::replace(&art.effects,effect,Some(EffectApplication::new(program.clone(),instance.values,[19,11]))).unwrap()),
    ])).unwrap();
    Arc::make_mut(&mut Arc::make_mut(&mut program).parameters).iter_mut().find(|parameter|parameter.key.as_ref()=="tint_color").unwrap().opaque=false;
    let mut instance=EffectInstance::new(program.clone());
    instance.set("tint_color",EffectValue::Color(RgbColor::from_linear(RgbSpace::DisplayP3,[0.1,0.2,1.75,0.375]).unwrap())).unwrap();
    original.perform(Edit::Batch(vec![
        Edit::Effect(RecordChange::replace(&original.document().artwork.effects,effect,Some(EffectApplication::new(program.clone(),instance.values,[19,11]))).unwrap()),
    ])).unwrap();
    original.undo().unwrap();let mut restored=reopen(&original);
    assert!(original.undo().unwrap());assert!(restored.undo().unwrap());assert_editor(&original,&restored);
    let mut restored=reopen(&restored);
    while original.redo().unwrap() {assert!(restored.redo().unwrap());assert_editor(&original,&restored);}
    assert!(!restored.redo().unwrap());let restored=reopen(&restored);assert_editor(&original,&restored);
    let art=&restored.document().artwork;let application=art.effects.get(effect).unwrap();let program=&application.program;
    assert!(!program.parameters.iter().find(|parameter|parameter.key.as_ref()=="tint_color").unwrap().opaque);
    let Some(EffectValue::Color(color))=crate::EffectView::new(program,&application.values).value("tint_color") else {panic!()};
    assert_eq!(color.rgba[3],0.375);
}
