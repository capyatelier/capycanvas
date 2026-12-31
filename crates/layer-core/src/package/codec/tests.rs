use super::*;
use crate::{authored::*, color::{DocumentColor, SampleDepth, RgbSpace, ColorProfile, f16,
    source::{SourceImage, SourceInterpretation, SourceChannels}},
    raster::{RasterData, RasterPlane, RasterRevision, RasterTile, RasterWatercolor, TileBlob, TileKey, TILE_SIZE},
    Selection, SelectionPixels, EffectInstance, EffectValue, Lut3d, Point, PhotoMetadata};
use crate::package::{ByteSource, RangeState, transport::ChunkedBytes, MAX_RANGE_BYTES};
use std::{collections::BTreeSet, sync::{Mutex, atomic::AtomicUsize}};

#[path="admission.rs"]
mod admission;
#[path="optional.rs"]
mod optional;

fn identity(n: u128) -> PortableId { PortableId::from_bytes(n.to_be_bytes()) }
fn checkpoint(artwork: &Artwork) -> CaptureCheckpoint {
    CaptureCheckpoint {owner:17,document:artwork.id,session_generation:3,artwork_generation:7,working_generation:11,edit_checkpoint:13}
}
fn capture(artwork: &Artwork) -> ArtworkCapture { artwork.capture(checkpoint(artwork)).unwrap() }
fn preview() -> Preview { Preview::from_rgba([2,1],Arc::from([255,0,64,0,0,128,255,255])).unwrap() }
fn serialize(prepared: &PreparedPackage) -> Vec<u8> {
    let mut bytes=Vec::new(); prepared.write(&mut bytes,&AtomicBool::new(false)).unwrap(); bytes
}
fn prepare(artwork: &Artwork, with_preview: bool) -> PreparedPackage {
    let capture=capture(artwork);
    PreparedPackage::prepare(&capture,with_preview.then(||CapturedPreview {checkpoint:capture.checkpoint,context:capture.artwork.outputs.get(capture.artwork.default_output).unwrap().context.clone(),preview:preview()}),&AtomicBool::new(false)).unwrap()
}
fn backing(bytes: Vec<u8>) -> ImmutableBacking {
    let chunks=bytes.chunks(MAX_RANGE_BYTES).map(Arc::<[u8]>::from).collect();
    ImmutableBacking::new(Arc::new(ChunkedBytes::new(chunks).unwrap())).unwrap()
}
fn editable(bytes: Vec<u8>) -> Artwork {
    match open(backing(bytes),Default::default(),&AtomicBool::new(false)).unwrap() {
        OpenOutcome::Candidate {artwork,..}=>artwork, outcome=>panic!("expected editable artwork: {outcome:?}"),
    }
}
fn paint_samples(depth: SampleDepth) -> Vec<u8> {
    (0..TILE_SIZE*TILE_SIZE).flat_map(|pixel| {
        let values=if depth.is_float() {
            if pixel%2==0 {[if depth==SampleDepth::F16 {f16::from_bits(1).to_f32()} else {f32::from_bits(1)},-0.,-0.25,0.]}
            else {[if depth==SampleDepth::F16 {65504.} else {f32::MAX},2.125,0.5,1.]}
        } else if pixel%2==0 {[0.125,0.75,0.5,0.]} else {[1.,0.25,0.5,1.]};
        values.into_iter().flat_map(move |value| match depth {
            SampleDepth::U8=>vec![(value*255.) as u8], SampleDepth::U16=>((value*65535.) as u16).to_le_bytes().to_vec(),
            SampleDepth::F16=>f16::from_f32(value).to_le_bytes().to_vec(), SampleDepth::F32=>value.to_le_bytes().to_vec(),
        })
    }).collect()
}
fn fixture(depth: SampleDepth) -> Artwork {
    let mut artwork=Artwork::new([256,256]).unwrap();
    let color=DocumentColor {space:RgbSpace::DisplayP3,depth};
    let composition=artwork.compositions.get_mut(artwork.root).unwrap();
    composition.color=color;
    composition.resolution=Some(crate::ImageResolution {unit:crate::ResolutionUnit::Inch,density:[[601,2],[300,1]]});
    let stack=composition.result;
    let paint=Arc::new(TileBlob::encode(color.paint_descriptor(),&paint_samples(depth)).unwrap());
    let coverage_size=color.coverage_descriptor().byte_len([256;2]).unwrap();
    let material=Arc::new(TileBlob::encode(color.coverage_descriptor(),&vec![0x55;coverage_size]).unwrap());
    let raster=RasterRevision::backed(RasterData {tiles:[
        (TileKey{plane:RasterPlane::Color,coordinate:[0,0]},RasterTile::backed_shared(paint)),
        (TileKey{plane:RasterPlane::WatercolorWetness,coordinate:[0,0]},RasterTile::backed_shared(material.clone())),
    ].into(),watercolor:Some(RasterWatercolor {wet_edge:0.25,burnt_edge:0.75,edge_width:3.5})});
    let interpretation=SourceInterpretation {channels:SourceChannels::Gray,depth:SampleDepth::U16,
        profile:ColorProfile::Icc(Resource::from((0..256).map(|n|n as u8).collect::<Vec<_>>())),profile_assumed:false};
    let source_bytes=(0..256*256).flat_map(|n|(n as u16).to_le_bytes()).collect::<Vec<_>>();
    let tile=TileBlob::encode(interpretation.descriptor(),&source_bytes).unwrap();
    let original=Arc::new(SourceImage {extent:[256;2],resolution:Some(crate::ImageResolution::ppi(300)),
        tiles:[([0,0],Arc::new(tile))].into(),interpretation});
    let source=PaintSource {domain:[256;2],raster,base:Some(PaintBase::new(Image::with_id(identity(70),original))),operations:Default::default()};
    let first=artwork.paint.insert(identity(10),source.clone()).unwrap();
    let second=artwork.paint.insert(identity(11),source).unwrap();
    let selection=Selection::pixels(Arc::new(SelectionPixels::bytes([5,2],[0,0,5,2],vec![0xff804020,0x7f,0x804020ff,1]).unwrap()));
    let mask=artwork.coverage.insert(identity(12),CoverageSource {operations:Default::default(),domain:[256;2],default_coverage:0.75,
        raster:RasterRevision::backed(RasterData {tiles:[(TileKey{plane:RasterPlane::Mask,coordinate:[0,0]},RasterTile::backed_shared(material))].into(),watercolor:None})}).unwrap();
    let mut occurrence=Occurrence::new(OccurrenceContent::Paint(first),"Original source");
    occurrence.offset=[-125,9]; occurrence.opacity=0.625; occurrence.locked=true;
    occurrence.mask=Some(MaskUse {source:mask,enabled:true,linked:false,inverted:true,offset:[2,3]});
    let a=artwork.occurrences.insert(identity(20),occurrence).unwrap();
    let b=artwork.occurrences.insert(identity(21),Occurrence::new(OccurrenceContent::Paint(second),"Independent copy")).unwrap();
    let saved=artwork.selections.insert(identity(13),SavedSelection {selection,}).unwrap();
    let c=artwork.occurrences.insert(identity(22),Occurrence::new(OccurrenceContent::Selection(saved),"Saved coverage")).unwrap();
    artwork.stacks.get_mut(stack).unwrap().entries=vec![a,b,c];
    let lut=Arc::new(Lut3d::from_samples(2,[[0.;3],[1.;3]],"Exact table".into(),vec![[0.125,0.75,0.5];8].into()).unwrap());
    for (index,key) in ["color_lookup","domain_warp"].into_iter().enumerate() {
        let mut instance=EffectInstance::new(crate::bundled_effect_catalog().get(key).unwrap().program());
        if key=="color_lookup" {instance.set("resource",EffectValue::Lut3d(Some(lut.clone()))).unwrap();}
        let effect=artwork.effects.insert(identity(40+index as u128),EffectApplication::new(instance.program,instance.values,[256;2])).unwrap();
        let occurrence=artwork.occurrences.insert(identity(50+index as u128),Occurrence::new(OccurrenceContent::Effect(effect),key)).unwrap();
        artwork.stacks.get_mut(stack).unwrap().entries.push(occurrence);
        Arc::make_mut(&mut artwork.outputs.get_mut(artwork.default_output).unwrap().context.phases).push((effect,2.125+index as f32));
    }
    artwork.guides.insert(identity(60),Guides {rulers:vec![crate::Ruler::new(identity(61),crate::RulerGeometry::Radial {center:Point{x:12.5,y:8.}})]}).unwrap();
    artwork.metadata=Arc::new(PhotoMetadata {exif:Some(Resource::from(vec![0,255,17,5])),
        xmp:Some(Resource::from(b"<xmp>paint</xmp>".to_vec())),iptc:Some(Resource::from(vec![0x1c,2,120,0,1,42]))});
    let output=artwork.outputs.get_mut(artwork.default_output).unwrap();
    output.name="Captured output".into(); output.sdr.exposure=0.5;
    artwork
}
fn manifest_of(bytes: &[u8]) -> Value {
    let mut manifest=Value::Null; rewrite(bytes,|value|manifest=value.clone()); manifest
}
fn rewrite(bytes: &[u8], change: impl FnOnce(&mut Value)) -> Vec<u8> { rewrite_with(bytes,Vec::new(),change) }
fn rewrite_with(bytes: &[u8], added: Vec<(String,Vec<u8>)>, change: impl FnOnce(&mut Value)) -> Vec<u8> {
    let directory=Directory::read(&mut Cursor::new(bytes),262144,64*1024*1024).unwrap();
    let mut manifest:Value=serde_json::from_slice(&directory.read_member(&mut Cursor::new(bytes),directory.member("manifest.json").unwrap(),64*1024*1024).unwrap()).unwrap();
    change(&mut manifest);
    let changed=serde_json::to_vec(&manifest).unwrap();
    let mut inputs=directory.members.iter().map(|member| {
        let data=if member.name=="manifest.json" {changed.clone()} else {
            directory.read_member(&mut Cursor::new(bytes),member,MAX_RANGE_BYTES).unwrap()
        };
        (member.name.clone(),Cursor::new(data))
    }).chain(added.into_iter().map(|(name,data)|(name,Cursor::new(data)))).collect::<Vec<_>>();
    let mut members=inputs.iter_mut().map(|(name,input)|InputMember {name,length:input.get_ref().len() as u64,crc32:crc32fast::hash(input.get_ref()),input}).collect::<Vec<_>>();
    let mut output=Vec::new(); archive::write_archive(&mut output,&mut members,64*1024*1024).unwrap(); output
}

#[test]
fn symmetry_and_paused_guides_reopen_as_saved_and_later_kinds_are_preserved() {
    use crate::{RulerGeometry,SymmetryMode};
    let bytes=serialize(&prepare(&fixture(SampleDepth::U8),true));
    let record=|manifest:&Value|manifest["objects"].as_array().unwrap().iter().position(|r|r["type"]=="capy.guides/1").unwrap();
    let guides=|rulers:Value|rewrite(&bytes,|manifest| {let index=record(manifest);manifest["objects"][index]["data"]["rulers"]=rulers;});
    let saved=|artwork:&Artwork| {let manifest=manifest_of(&serialize(&prepare(artwork,true)));manifest["objects"][record(&manifest)]["data"]["rulers"].clone()};
    let id=identity(70);
    let symmetry=|mode:&str,sections:u32|json!([{"id":id,"geometry":{"kind":"symmetry","center":[4.5,8.0],"end":[4.5,2.0],"mode":mode,"sections":sections}}]);
    for (mode,name,sections) in [(SymmetryMode::Mirror,"mirror",2),(SymmetryMode::Mirror,"mirror",16),(SymmetryMode::Rotate,"rotate",5)] {
        let artwork=editable(guides(symmetry(name,sections)));
        assert_eq!(artwork.guides.iter().next().unwrap().2.rulers,[crate::Ruler::new(id,
            RulerGeometry::Symmetry {center:Point {x:4.5,y:8.},end:Point {x:4.5,y:2.},mode,sections:sections as u8})]);
        assert_eq!(saved(&artwork),symmetry(name,sections));
    }
    let layered=json!([{"id":id,"geometry":{"kind":"radial","center":[1.0,2.0]},"paused":true,"layer":identity(71)}]);
    let artwork=editable(guides(layered.clone()));
    let ruler=artwork.guides.iter().next().unwrap().2.rulers[0];
    assert_eq!((ruler.paused,ruler.layer),(true,Some(identity(71))));
    assert_eq!(saved(&artwork),layered);
    for later in [symmetry("mirror",5),symmetry("rotate",17),symmetry("rotate",900),symmetry("spiral",4)] {
        let outcome=open(backing(guides(later)),Default::default(),&AtomicBool::new(false)).unwrap();
        assert!(!matches!(outcome,OpenOutcome::Candidate {..}),"{outcome:?}");
    }
}

#[test]
fn perspective_guides_save_reopen_for_all_four_forms_and_reject_unknown_members() {
    use crate::{Affine, Perspective, PerspectiveOff, PerspectivePoints, RulerGeometry};
    let bytes = serialize(&prepare(&fixture(SampleDepth::U8), true));
    let record = |manifest: &Value| manifest["objects"].as_array().unwrap().iter().position(|r| r["type"] == "capy.guides/1").unwrap();
    let guides = |rulers: Value| rewrite(&bytes, |manifest| { let index = record(manifest); manifest["objects"][index]["data"]["rulers"] = rulers; });
    let saved = |artwork: &Artwork| { let manifest = manifest_of(&serialize(&prepare(artwork, true))); manifest["objects"][record(&manifest)]["data"]["rulers"].clone() };
    let id = identity(72);
    let place = Affine([1., 0.25, -0.25, 1., 120., 80.]);
    let mut off_one = PerspectiveOff::EMPTY;
    off_one.set(0, true);
    off_one.set(2, true);
    let mut off_two = PerspectiveOff::EMPTY;
    off_two.set(1, true);
    let cases = [
        (
            Perspective { off: off_one, ..Perspective::new(place, PerspectivePoints::One { depth: 42.5 }) },
            json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.25,-0.25,1.0,120.0,80.0],"points":"one","depth":42.5,"off":["depth","upright"]}}]),
        ),
        (
            Perspective { eye: Some(1200.), ..Perspective::new(place, PerspectivePoints::One { depth: 42.5 }) },
            json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.25,-0.25,1.0,120.0,80.0],"points":"one","depth":42.5,"eye":1200.0}}]),
        ),
        (
            Perspective::new(place, PerspectivePoints::Two { left: Some(-300.), right: None }),
            json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.25,-0.25,1.0,120.0,80.0],"points":"two","left":-300.0}}]),
        ),
        (
            Perspective { eye: Some(950.), ..Perspective::new(place, PerspectivePoints::Two { left: Some(-300.), right: None }) },
            json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.25,-0.25,1.0,120.0,80.0],"points":"two","left":-300.0,"eye":950.0}}]),
        ),
        (
            Perspective { eye: Some(800.), ..Perspective::new(place, PerspectivePoints::Three { left: None, right: Some(260.), upright: Some(Point { x: 0., y: 640. }) }) },
            json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.25,-0.25,1.0,120.0,80.0],"points":"three","right":260.0,"upright":[0.0,640.0],"eye":800.0}}]),
        ),
        (
            Perspective { off: off_two, ..Perspective::new(place, PerspectivePoints::Three { left: Some(-240.), right: Some(260.), upright: Some(Point { x: 0., y: 640. }) }) },
            json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.25,-0.25,1.0,120.0,80.0],"points":"three","left":-240.0,"right":260.0,"upright":[0.0,640.0],"off":["right"]}}]),
        ),
        (
            Perspective::new(place, PerspectivePoints::Three { left: Some(-240.), right: Some(260.), upright: None }),
            json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.25,-0.25,1.0,120.0,80.0],"points":"three","left":-240.0,"right":260.0}}]),
        ),
        (
            Perspective::new(place, PerspectivePoints::Isometric),
            json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.25,-0.25,1.0,120.0,80.0],"points":"isometric"}}]),
        ),
        (
            Perspective {
                grid: Some(crate::PerspectiveGrid { face: crate::PerspectiveFace::Floor, corner: Point { x: 10., y: 120. }, size: 48., snap: true }),
                squares: [1.5, 1., 0.75],
                ..Perspective::new(place, PerspectivePoints::Two { left: Some(-240.), right: Some(260.) })
            },
            json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.25,-0.25,1.0,120.0,80.0],"points":"two","left":-240.0,"right":260.0,"grid":{"face":"floor","corner":[10.0,120.0],"size":48.0,"snap":true},"squares":{"floor":1.5,"right":0.75}}}]),
        ),
        (
            Perspective {
                squares: [1., 1.25, 1.],
                ..Perspective::new(place, PerspectivePoints::Two { left: Some(50.), right: Some(250.) })
            },
            json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.25,-0.25,1.0,120.0,80.0],"points":"two","left":50.0,"right":250.0,"squares":{"left":1.25}}}]),
        ),
        (
            {
                let mut off_extra = PerspectiveOff::EMPTY;
                off_extra.set(5, true);
                let mut locked = PerspectiveOff::EMPTY;
                locked.set(0, true);
                locked.set(3, true);
                let mut lines = [None; crate::MAX_PERSPECTIVE_LINES];
                lines[0] = Some(crate::PerspectiveLine { slot: 0, through: Point { x: 10., y: 20. } });
                lines[1] = Some(crate::PerspectiveLine { slot: 3, through: Point { x: 30., y: -40. } });
                Perspective {
                    off: off_extra,
                    extra: [Some(Point { x: -240., y: -180. }), None, Some(Point { x: 260., y: -120. })],
                    locked,
                    lines,
                    ..Perspective::new(place, PerspectivePoints::Two { left: Some(-240.), right: Some(260.) })
                }
            },
            json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.25,-0.25,1.0,120.0,80.0],"points":"two","left":-240.0,"right":260.0,"off":["point_6"],"extra":[{"number":4,"point":[-240.0,-180.0]},{"number":6,"point":[260.0,-120.0]}],"locked":["left","point_4"],"lines":[{"point":"left","through":[10.0,20.0]},{"point":"point_4","through":[30.0,-40.0]}]}}]),
        ),
        (
            Perspective {
                fisheye: Some(crate::PerspectiveFisheye { active: true, center: Point { x: 12., y: -8. }, radius: 240., bend: 0.75 }),
                ..Perspective::new(place, PerspectivePoints::Two { left: Some(-240.), right: Some(260.) })
            },
            json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.25,-0.25,1.0,120.0,80.0],"points":"two","left":-240.0,"right":260.0,"fisheye":{"active":true,"center":[12.0,-8.0],"radius":240.0,"bend":0.75}}}]),
        ),
        (
            Perspective {
                fisheye: Some(crate::PerspectiveFisheye { active: false, center: Point { x: 0., y: 0. }, radius: 180., bend: 1. }),
                ..Perspective::new(place, PerspectivePoints::Isometric)
            },
            json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.25,-0.25,1.0,120.0,80.0],"points":"isometric","fisheye":{"active":false,"center":[0.0,0.0],"radius":180.0,"bend":1.0}}}]),
        ),
    ];
    for (perspective, expected) in cases {
        let artwork = editable(guides(expected.clone()));
        assert_eq!(artwork.guides.iter().next().unwrap().2.rulers, [crate::Ruler::new(id, RulerGeometry::Perspective(perspective))]);
        assert_eq!(saved(&artwork), expected);
    }
    let unknown_members = [
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"four"}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"distance":500.0}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"fisheye":{"active":true,"center":[0.0,0.0],"radius":200.0,"bend":1.0,"extra":1}}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"grid":{"face":"ceiling","corner":[0.0,10.0],"size":32.0}}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"grid":{"face":"floor","corner":[0.0,10.0],"size":32.0,"extra":1}}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"squares":{"ceiling":1.5}}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"off":["left"]}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"two","left":-10.0,"off":["depth"]}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"isometric","off":["extra"]}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"isometric","eye":1000.0}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"two"}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"two","left":-10.0,"upright":[0.0,20.0]}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"two","left":-10.0,"extra":[{"number":7,"point":[1.0,2.0]}]}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"locked":["across"]}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"locked":["point_4"]}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"off":["point_5"]}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"lines":[{"point":"point_4","through":[10.0,20.0]}]}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"lines":vec![json!({"point":"depth","through":[10.0,20.0]}); 13]}}]),
        json!([{"id":id,"geometry":{"kind":"spiral","center":[10.0,10.0]}}]),
        json!([{"id":id,"geometry":{"kind":"ellipse","center":[10.0,10.0],"axis_a":[20.0,0.0],"axis_b":[0.0,10.0],"extra":1}}]),
    ];
    for future in unknown_members {
        let outcome = open(backing(guides(future.clone())), Default::default(), &AtomicBool::new(false)).unwrap();
        assert!(matches!(outcome, OpenOutcome::Preserved { .. }), "{future}: {outcome:?}");
    }
    let invalid = [
        json!([{"id":id,"geometry":{"kind":"perspective","place":[0.0,0.0,0.0,0.0,0.0,0.0],"points":"isometric"}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"two","left":10.0,"right":10.0}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"isometric","off":["left","left"]}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"eye":0.0}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"eye":-500.0}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"two","left":-200.0,"right":200.0,"eye":500.0}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"three","left":-200.0,"right":200.0,"upright":[0.0,600.0],"eye":500.0}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"grid":{"face":"floor","corner":[0.0,10.0],"size":0.0}}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"grid":{"face":"floor","corner":[0.0,10.0],"size":-12.0}}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"squares":{"floor":0.0}}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"squares":{"left":-1.0}}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"extra":[{"number":4,"point":[1.0,2.0]},{"number":4,"point":[3.0,4.0]}]}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"locked":["depth","depth"]}}]),
        json!([{"id":id,"geometry":{"kind":"ellipse","center":[10.0,10.0],"axis_a":[0.0,0.0],"axis_b":[0.0,10.0]}}]),
        json!([{"id":id,"geometry":{"kind":"ellipse","center":[10.0,10.0],"axis_a":[20.0,0.0],"axis_b":[10.0,10.0]}}]),
        json!([{"id":id,"geometry":{"kind":"ellipse","center":[10.0,10.0],"axis_a":[20.0,0.0]}}]),
        json!([{"id":id,"geometry":{"kind":"ellipse","center":[10.0,10.0],"axis_a":[20.0,0.0],"axis_b":[0.0,10.0],"wall_center":[30.0,10.0]}}]),
        json!([{"id":id,"geometry":{"kind":"ellipse","center":[10.0,10.0],"axis_a":[20.0,0.0],"axis_b":[0.0,10.0],"wall_center":[40.0,10.0]}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"fisheye":{"radius":200.0}}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"fisheye":{"active":true,"center":[0.0,0.0],"radius":0.0,"bend":1.0}}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"fisheye":{"active":true,"center":[0.0,0.0],"radius":200.0,"bend":1.5}}}]),
        json!([{"id":id,"geometry":{"kind":"perspective","place":[1.0,0.0,0.0,1.0,0.0,0.0],"points":"one","depth":0.0,"fisheye":{"active":true,"center":[0.0,0.0],"radius":200.0,"bend":-0.1}}}]),
    ];
    let ellipse_expected = json!([{"id":id,"geometry":{"kind":"ellipse","center":[120.0,80.0],"axis_a":[40.0,30.0],"axis_b":[-15.0,20.0]}}]);
    let ellipse_artwork = editable(guides(ellipse_expected.clone()));
    assert_eq!(
        ellipse_artwork.guides.iter().next().unwrap().2.rulers,
        [crate::Ruler::new(id, RulerGeometry::Ellipse { center: Point { x: 120., y: 80. }, axis_a: Point { x: 40., y: 30. }, axis_b: Point { x: -15., y: 20. }, rings: false, wall_center: None })]
    );
    assert_eq!(saved(&ellipse_artwork), ellipse_expected);
    let rings_expected = json!([{"id":id,"geometry":{"kind":"ellipse","center":[120.0,80.0],"axis_a":[40.0,30.0],"axis_b":[-15.0,20.0],"rings":true,"wall_center":[130.0,85.0]}}]);
    let rings_artwork = editable(guides(rings_expected.clone()));
    assert_eq!(
        rings_artwork.guides.iter().next().unwrap().2.rulers,
        [crate::Ruler::new(id, RulerGeometry::Ellipse { center: Point { x: 120., y: 80. }, axis_a: Point { x: 40., y: 30. }, axis_b: Point { x: -15., y: 20. }, rings: true, wall_center: Some(Point { x: 130., y: 85. }) })]
    );
    assert_eq!(saved(&rings_artwork), rings_expected);
    let rings_false_in = json!([{"id":id,"geometry":{"kind":"ellipse","center":[120.0,80.0],"axis_a":[40.0,30.0],"axis_b":[-15.0,20.0],"rings":false}}]);
    assert_eq!(saved(&editable(guides(rings_false_in))), ellipse_expected);
    for bad in invalid {
        let outcome = open(backing(guides(bad.clone())), Default::default(), &AtomicBool::new(false)).unwrap();
        assert!(
            matches!(outcome, OpenOutcome::RecoveredView { cause: Some(PackageCause::Damaged), .. } | OpenOutcome::Failure { cause: Some(PackageCause::Damaged), .. }),
            "{bad}: {outcome:?}"
        );
    }
}
#[test]
fn object_layer_fixtures_reopen_and_save_the_same_records() {
    for fixed in [include_bytes!("fixtures/shared-image-objects.capy").as_slice(), include_bytes!("fixtures/vector-objects.capy"),
        include_bytes!("../../../tests/fixtures/shared-image-f64-builtin.capy"),
        include_bytes!("../../../tests/fixtures/shared-image-f64-icc.capy"),
        include_bytes!("../../../tests/fixtures/shared-image-f64-nearest.capy")] {
        let artwork=editable(fixed.to_vec());
        assert!(artwork.occurrences.iter().any(|(_,_,occurrence)|matches!(occurrence.content,OccurrenceContent::Objects(_)|OccurrenceContent::Vector(_))));
        let editor=crate::Editor::new(crate::Document::from_artwork(artwork).unwrap());
        let capture=editor.capture(0,Default::default()).unwrap();
        let mut saved=Vec::new();
        PreparedPackage::prepare(&capture,None,&AtomicBool::new(false)).unwrap().write(&mut saved,&AtomicBool::new(false)).unwrap();
        let without_color_modes=|bytes:&[u8]|rewrite(bytes,|manifest|for object in manifest["objects"].as_array_mut().unwrap() {object["data"].as_object_mut().unwrap().remove("color_mode");});
        assert!(rewrite(&saved,|_|{})==without_color_modes(fixed));
    }
    let fixed=include_bytes!("fixtures/unsupported-pass-through.capy");
    let OpenOutcome::Preserved {source,reason,..}=open(backing(fixed.to_vec()),Default::default(),&AtomicBool::new(false)).unwrap() else {panic!("pass-through stays preserved")};
    assert!(!reason.contains("Unknown occurrence content"),"{reason}");
    let mut copied=Vec::new();copy_original(&source,&mut copied,&AtomicBool::new(false)).unwrap();assert!(copied==fixed);
}

#[test]
fn vector_slots_admit_resources_and_images_only() {
    let fixed=include_bytes!("fixtures/vector-future.capy");
    let editable_object=|manifest:&mut Value|->usize {manifest["objects"].as_array().unwrap().iter().position(|r|r["type"]=="capy.vector-object/1" && r["data"].get("fallback").is_none()).unwrap()};
    let occurrence=rewrite(fixed,|manifest| {
        let target=manifest["objects"].as_array().unwrap().iter().find(|r|r["type"]=="capy.occurrence/3").unwrap()["id"].clone();
        let index=editable_object(manifest);manifest["objects"][index]["data"]["slots"][0]=json!({"ref":target});
    });
    let OpenOutcome::Preserved {reason,..}=open(backing(occurrence),Default::default(),&AtomicBool::new(false)).unwrap() else {panic!("an occurrence is not a slot target")};
    assert!(reason.contains("slot target"),"{reason}");
    let unknown=rewrite(fixed,|manifest| {
        let font=manifest["resources"].as_array().unwrap().iter().find(|r|r["type"]=="example.font/1").unwrap()["id"].clone();
        let index=editable_object(manifest);manifest["objects"][index]["data"]["items"].as_array_mut().unwrap().push(json!({"ref":font}));
    });
    assert!(matches!(open(backing(unknown),Default::default(),&AtomicBool::new(false)).unwrap(),OpenOutcome::Preserved {..}),"an unknown resource outside slots is required");
}

#[test]
fn deflate_resources_decode_exact_samples_and_save_back_as_lz4() {
    let fixed=include_bytes!("fixtures/deflate-resources.capy");
    let check=|artwork:&Artwork| {
        let paint=artwork.paint.iter().next().unwrap().2.raster.wait_data().unwrap();
        let samples:Vec<u8>=(0..256u32*256).flat_map(|i| {let (x,y)=(i%256,i/256);[x*257+y,y*131+x*7,(x^y)*251,40000+x*99].into_iter().flat_map(|v|(v as u16).to_le_bytes())}).collect();
        assert!(paint.tiles.values().next().unwrap().wait_backing().unwrap().decode_on_worker().unwrap()==samples);
        let image=&artwork.objects.iter().next().unwrap().2.image;
        let mut row=vec![0;image.row_bytes()];
        for y in [0,137,199] {image.rows().read(y,&mut row).unwrap();assert!(row.as_chunks::<3>().0.iter().enumerate().all(|(x,p)|*p==[x as u8,y as u8,(x as u32^y) as u8]));}
        let path=artwork.vectors.iter().next().unwrap().2.paths().next().unwrap().1;
        assert_eq!(path.geometry.subpaths()[0].anchors().map(|a|a.point()).collect::<Vec<_>>(),[[10.,20.],[150.,90.],[290.,180.]]);
        let EffectValue::Lut3d(Some(lut))=artwork.effects.iter().next().unwrap().2.values.iter().find(|v|matches!(v,EffectValue::Lut3d(_))).unwrap() else {panic!("lookup")};
        assert_eq!(lut.samples().unwrap().collect::<Vec<_>>(),(0..8).map(|i|[i as f32/8.,0.5,1.-i as f32/8.]).collect::<Vec<_>>());
        assert_eq!(artwork.metadata.xmp.as_deref(),Some(b"<xmp>deflated metadata</xmp>".as_slice()));
    };
    let artwork=editable(fixed.to_vec());check(&artwork);
    let saved=serialize(&PreparedPackage::prepare(&capture(&artwork),None,&AtomicBool::new(false)).unwrap());
    let directory=Directory::read(&mut Cursor::new(&saved),16,1<<24).unwrap();
    let manifest:Value=serde_json::from_slice(&directory.read_member(&mut Cursor::new(&saved),directory.member("manifest.json").unwrap(),1<<24).unwrap()).unwrap();
    assert!(manifest["resources"].as_array().unwrap().iter().all(|r|r["encoding"]!="capy.deflate-tile/1"&&r["encoding"]!="capy.deflate-bytes/1"));
    check(&editable(saved));
    let directory=Directory::read(&mut Cursor::new(fixed),16,1<<24).unwrap();
    let manifest:Value=serde_json::from_slice(&directory.read_member(&mut Cursor::new(fixed),directory.member("manifest.json").unwrap(),1<<24).unwrap()).unwrap();
    let pack=directory.read_member(&mut Cursor::new(fixed),directory.member("data/tiles-1.bin").unwrap(),1<<24).unwrap();
    let items=manifest["resources"].as_array().unwrap().iter().find(|r|r["type"]=="capy.vector-items/1").unwrap();
    let offset:usize=items["location"]["offset"].as_str().unwrap().parse().unwrap();let length:usize=items["bytes"].as_str().unwrap().parse().unwrap();
    let mut records=Vec::new();std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(&pack[offset..offset+length]),&mut records).unwrap();
    let variant=|trailing:&[u8],decoded:usize|->Vec<u8> {
        let mut encoder=flate2::write::ZlibEncoder::new(Vec::new(),flate2::Compression::new(6));
        encoder.write_all(&records).unwrap();
        let mut payload=encoder.finish().unwrap();payload.extend_from_slice(trailing);
        let moved=rewrite_with(fixed,Vec::new(),|value| {
            let resource=value["resources"].as_array_mut().unwrap().iter_mut().find(|r|r["type"]=="capy.vector-items/1").unwrap();
            resource["location"]=json!({"pack":"data/tiles-2.bin","offset":"0"});resource["data"]["decoded_bytes"]=decoded.to_string().into();
            resource["bytes"]=payload.len().to_string().into();resource["crc32"]=format!("{:08x}",crc32fast::hash(&payload)).into();
        });
        rewrite_with(&moved,vec![("data/tiles-2.bin".into(),payload)],|_|{})
    };
    check(&editable(variant(&[],records.len())));
    for broken in [variant(&[0],records.len()),variant(&[],records.len()-1),variant(&[],records.len()+1)] {
        assert!(matches!(open(backing(broken),Default::default(),&AtomicBool::new(false)).unwrap(),OpenOutcome::Failure {..}|OpenOutcome::RecoveredView {..}));
    }
}

#[test]
fn full_archives_preserve_authored_graph_exact_samples_material_and_resource_bytes() {
    for depth in [SampleDepth::U8,SampleDepth::U16,SampleDepth::F16,SampleDepth::F32] {
        let artwork=fixture(depth); let prepared=prepare(&artwork,true); let bytes=serialize(&prepared);
        let reopened=editable(bytes.clone());
        assert_eq!(reopened.id,artwork.id);
        let (loaded_shape,original_shape)=(reopened.topology().unwrap(),artwork.topology().unwrap());
        assert_eq!(loaded_shape.objects,original_shape.objects); assert_eq!(loaded_shape.outputs,original_shape.outputs);
        assert_eq!(loaded_shape.default_output,original_shape.default_output);
        assert_eq!(reopened.metadata,artwork.metadata);
        for (_,id,expected) in artwork.paint.iter() {
            let loaded=reopened.paint.get(reopened.paint.resolve(id).unwrap()).unwrap();
            assert_eq!(loaded.domain,expected.domain); assert_eq!(loaded.base,expected.base);
            let original_tile=&expected.base.as_ref().unwrap().image.tiles[&[0,0]];
            let loaded_tile=&loaded.base.as_ref().unwrap().image.tiles[&[0,0]];
            assert_eq!(loaded_tile.resource_id(),original_tile.resource_id());
            let (original,loaded)=(expected.raster.wait_data().unwrap(),loaded.raster.wait_data().unwrap());
            assert_eq!(loaded.watercolor,original.watercolor);
            for (key,tile) in &original.tiles {
                let (original,loaded)=(tile.wait_backing().unwrap(),loaded.tiles[key].wait_backing().unwrap());
                assert_eq!(loaded.resource_id(),original.resource_id()); assert_eq!(loaded.descriptor,original.descriptor);
                assert_eq!(loaded.decode_on_worker().unwrap(),original.decode_on_worker().unwrap()); assert_eq!(loaded.compressed_on_worker().map(|range| range.into_arc()).unwrap(),original.compressed_on_worker().map(|range| range.into_arc()).unwrap());
                if key.plane==RasterPlane::Color {assert_eq!(loaded.decode_on_worker().unwrap(),paint_samples(depth));}
            }
        }
        for (_,id,expected) in artwork.selections.iter() {
            assert_eq!(reopened.selections.get(reopened.selections.resolve(id).unwrap()).unwrap(),expected);
        }
        let saved=reopened.paint.get(reopened.paint.resolve(identity(10)).unwrap()).unwrap().raster.wait_data().unwrap();
        let duplicate=reopened.paint.get(reopened.paint.resolve(identity(11)).unwrap()).unwrap().raster.wait_data().unwrap();
        for (key,tile) in &saved.tiles {assert!(Arc::ptr_eq(&tile.wait_backing().unwrap(),&duplicate.tiles[key].wait_backing().unwrap()));}
        assert_eq!(serialize(&prepare(&reopened,true)),bytes);
        assert_eq!(serialize(&prepare(&artwork,true)),bytes);
        let mut zip=zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
        assert_eq!(zip.by_name("mimetype").unwrap().compression(),zip::CompressionMethod::Stored);
        assert!(prepared.resources().entries.iter().any(|entry|entry.record["type"]=="capy.icc/1"));
        assert!(prepared.resources().entries.iter().any(|entry|entry.record["type"]=="capy.lut3d/1"));
        assert!(!prepared.resources().entries.iter().any(|entry|entry.record["type"]=="capy.wgsl/1"));
    }
}

#[test]
fn a_new_document_copy_changes_only_the_document_identity() {
    let artwork=fixture(SampleDepth::U16); let bytes=serialize(&prepare(&artwork,true));
    let duplicate=|bytes:&[u8]| {let mut copied=Vec::new(); copy_as_new_document(&mut Cursor::new(bytes),&mut copied,identity(90)).unwrap(); copied};
    let mut reopened=editable(duplicate(&bytes));
    assert_eq!(reopened.id,identity(90));
    reopened.id=artwork.id;
    assert_eq!(serialize(&prepare(&reopened,true)),bytes);
    let members=|bytes:&[u8]| {
        let directory=Directory::read(&mut Cursor::new(bytes),262144,64*1024*1024).unwrap();
        directory.members.iter().map(|member|(member.name.clone(),directory.read_member(&mut Cursor::new(bytes),member,64*1024*1024).unwrap())).collect::<Vec<_>>()
    };
    let signed=rewrite_with(&bytes,vec![("META-INF/content_credential.c2pa".into(),b"signature".to_vec()),("extra/unreferenced.bin".into(),b"kept".to_vec())],|_|{});
    let (mut original,copy)=(members(&signed),members(&duplicate(&signed)));
    original.retain(|(name,_)|!name.starts_with("META-INF/"));
    assert_eq!(original.len(),copy.len());
    for ((name,original),(copy_name,copy)) in original.into_iter().zip(copy) {
        assert_eq!(name,copy_name);
        if name=="manifest.json" {
            assert_eq!(String::from_utf8(copy).unwrap(),String::from_utf8(original).unwrap().replace(&artwork.id.to_string(),&identity(90).to_string()));
        } else {assert!(copy==original,"{name} is copied byte for byte");}
    }
    let future=rewrite(&bytes,|manifest|manifest["version"]=json!(2));
    assert!(copy_as_new_document(&mut Cursor::new(&future),&mut Vec::new(),identity(91)).is_err());
}

#[test]
fn preview_is_checkpoint_bound_and_does_not_replace_editable_authorship() {
    let artwork=fixture(SampleDepth::U8); let capture=capture(&artwork);
    let mut stale=capture.checkpoint; stale.artwork_generation+=1;
    for (provided,status,expected_preview) in [(None,PreviewStatus::Unavailable,false),
        (Some(CapturedPreview {checkpoint:stale,context:capture.artwork.outputs.get(capture.artwork.default_output).unwrap().context.clone(),preview:preview()}),PreviewStatus::Stale,false),
        (Some(CapturedPreview {checkpoint:capture.checkpoint,context:capture.artwork.outputs.get(capture.artwork.default_output).unwrap().context.clone(),preview:preview()}),PreviewStatus::Included,true)] {
        let prepared=PreparedPackage::prepare(&capture,provided,&AtomicBool::new(false)).unwrap();
        assert_eq!(prepared.checkpoint,capture.checkpoint); assert_eq!(prepared.preview_status,status);
        let bytes=serialize(&prepared);
        let directory=Directory::read(&mut Cursor::new(&bytes),262144,64*1024*1024).unwrap();
        assert_eq!(directory.member("preview.png").is_some(),expected_preview);
        match open(backing(bytes),Default::default(),&AtomicBool::new(false)).unwrap() {
            OpenOutcome::Candidate {artwork:restored,preview:provided,..}=> {
                assert_eq!(restored.id,artwork.id); assert_eq!(provided.is_some(),expected_preview);
                if let Some(provided)=provided {assert_eq!(provided.pixels(),preview().pixels());}
            }, outcome=>panic!("expected editable capture: {outcome:?}"),
        }
    }
    let mut wrong=capture; wrong.checkpoint.document=PortableId::random();
    assert!(PreparedPackage::prepare(&wrong,None,&AtomicBool::new(false)).is_err());
}

#[test]
fn preview_from_an_earlier_phase_is_stale_at_the_same_edit_checkpoint() {
    let editor=crate::Editor::new(crate::Document::from_artwork(fixture(SampleDepth::U8)).unwrap());
    let context=editor.document().artwork.outputs.get(editor.document().artwork.default_output).unwrap().context.clone();
    let first=editor.capture(3,context.clone()).unwrap();
    let mut later=context.clone();
    Arc::make_mut(&mut later.phases)[0].1+=1.;
    let second=editor.capture(3,later.clone()).unwrap();
    assert_eq!(first.checkpoint,second.checkpoint);
    let provided=CapturedPreview {checkpoint:first.checkpoint,context,preview:preview()};
    let prepared=PreparedPackage::prepare(&second,Some(provided),&AtomicBool::new(false)).unwrap();
    assert_eq!(prepared.preview_status,PreviewStatus::Stale);
    assert!(Directory::read(&mut Cursor::new(serialize(&prepared)),262144,64*1024*1024).unwrap().member("preview.png").is_none());
    let matching=CapturedPreview {checkpoint:second.checkpoint,context:later,preview:preview()};
    assert_eq!(PreparedPackage::prepare(&second,Some(matching),&AtomicBool::new(false)).unwrap().preview_status,PreviewStatus::Included);
}

#[test]
fn unsupported_known_fields_future_objects_and_shared_sources_preserve_original_bytes() {
    let bytes=serialize(&prepare(&fixture(SampleDepth::U8),true));
    let variants=[rewrite(&bytes,|manifest|manifest["version"]=json!(2)),
        rewrite(&bytes,|manifest|manifest["objects"].as_array_mut().unwrap().push(json!({"id":identity(999),"type":"future.paint/1","data":{}}))),
        rewrite(&bytes,|manifest|manifest["objects"].as_array_mut().unwrap().iter_mut().find(|record|record["id"]==json!(identity(20))).unwrap()["data"]["future_behavior"]=json!(true)),
        rewrite(&bytes,|manifest|manifest["objects"].as_array_mut().unwrap().iter_mut().find(|record|record["type"]=="capy.paint-source/2").unwrap()["data"]["color_mode"]=json!("future_color")),
        rewrite(&bytes,|manifest|manifest["objects"].as_array_mut().unwrap().iter_mut().find(|record|record["id"]==json!(identity(20))).unwrap()["data"]["color_reduction"]=json!({"kind":"future_color"})),
        rewrite(&bytes,|manifest|manifest["objects"].as_array_mut().unwrap().iter_mut().find(|record|record["type"]=="capy.occurrence/3" && record["data"]["content"].get("effect").is_some()).unwrap()["data"]["position_locked"]=json!(true)),
        rewrite(&bytes,|manifest|manifest["objects"].as_array_mut().unwrap().iter_mut().find(|record|record["type"]=="capy.occurrence/3" && record["data"]["content"].get("effect").is_some()).unwrap()["data"]["pixels_locked"]=json!(true)),
        rewrite(&bytes,|manifest|manifest["objects"].as_array_mut().unwrap().iter_mut().find(|record|record["type"]=="capy.occurrence/3" && record["data"]["content"].get("selection").is_some()).unwrap()["data"]["pixels_locked"]=json!(true)),
        rewrite(&bytes,|manifest|manifest["objects"].as_array_mut().unwrap().iter_mut().find(|record|record["id"]==json!(identity(21))).unwrap()["data"]["content"]["paint"]=resources::reference(identity(10)))];
    for bytes in variants {
        let source=backing(bytes.clone());
        match open(source.clone(),Default::default(),&AtomicBool::new(false)).unwrap() {
            OpenOutcome::Preserved {source:original,preview,..}=>{
                assert_eq!(original.identity(),source.identity()); assert!(preview.is_some());
                let mut copied=Vec::new(); copy_original(&original,&mut copied,&AtomicBool::new(false)).unwrap(); assert_eq!(copied,bytes);
            },outcome=>panic!("unsupported package was not preserved: {outcome:?}"),
        }
    }
}

#[test]
fn future_record_types_and_selection_descriptors_preserve_the_package() {
    let bytes=serialize(&prepare(&fixture(SampleDepth::U8),true));
    for (collection,kind) in [("objects","capy.composition/2"),("objects","capy.stack/1"),
        ("objects","capy.occurrence/3"),("objects","capy.image/1"),("objects","capy.paint-source/2"),("objects","capy.coverage-source/2"),
        ("objects","capy.effect/2"),("objects","capy.selection/1"),
        ("objects","capy.guides/1"),("objects","capy.output/2"),("resources","capy.raster-tile/1"),
        ("resources","capy.selection-coverage/1"),("resources","capy.icc/1"),
        ("resources","capy.photo-metadata/1"),("resources","capy.lut3d/1")] {
        let changed=rewrite(&bytes,|manifest| {
            let records=manifest[collection].as_array_mut().unwrap();
            assert!(records.iter().any(|r|r["type"]==kind));
            for record in records.iter_mut().filter(|r|r["type"]==kind) {record["type"]=json!(format!("{kind}-future"));}
        });
        let OpenOutcome::Preserved {source,preview,..}=open(backing(changed.clone()),Default::default(),&AtomicBool::new(false)).unwrap()
            else {panic!("future {kind} must be preserved")};
        assert!(preview.is_some());
        let mut copied=Vec::new();copy_original(&source,&mut copied,&AtomicBool::new(false)).unwrap();assert_eq!(copied,changed);
    }
    for (key,value,preserved) in [("future_sampling",json!(true),true),("depth",json!("f32"),true),
        ("chunk",json!(7),false),("bounds",json!([0,0,4,2]),false)] {
        let changed=rewrite(&bytes,|manifest| {
            for record in manifest["resources"].as_array_mut().unwrap().iter_mut().filter(|r|r["type"]=="capy.selection-coverage/1") {
                record["data"][key]=value.clone();
            }
        });
        let outcome=open(backing(changed),Default::default(),&AtomicBool::new(false)).unwrap();
        if preserved {assert!(matches!(outcome,OpenOutcome::Preserved {..}),"{key}: {outcome:?}");}
        else {assert!(matches!(outcome,OpenOutcome::RecoveredView {..}),"{key}: {outcome:?}");}
    }
    let changed=rewrite(&bytes,|manifest| {
        for record in manifest["resources"].as_array_mut().unwrap().iter_mut().filter(|r|r["type"]=="capy.raster-tile/1") {
            record["type"]=json!("capy.icc/1");
        }
    });
    assert!(matches!(open(backing(changed),Default::default(),&AtomicBool::new(false)).unwrap(),OpenOutcome::Preserved {..}));
}

#[test]
fn selection_admission_preserves_a_valid_package() {
    let mut artwork=Artwork::new([8,1]).unwrap();
    artwork.selections.insert(identity(1),SavedSelection {selection:Selection::pixels(Arc::new(
        SelectionPixels::bytes([8,1],[0,0,8,1],vec![u32::MAX;2]).unwrap()))}).unwrap();
    let bytes=serialize(&prepare(&artwork,false));
    let OpenOutcome::Preserved {source,..}=open(backing(bytes.clone()),crate::ProjectLimits {raster_bytes:3,..Default::default()},&AtomicBool::new(false)).unwrap()
        else {panic!("selection admission must preserve the package")};
    let mut copied=Vec::new();copy_original(&source,&mut copied,&AtomicBool::new(false)).unwrap();assert_eq!(copied,bytes);
    assert_eq!(editable(copied).selections.len(),1);
}

#[test]
fn corrupt_authorship_returns_only_a_verified_preview_and_latches_resource_failure() {
    let bytes=serialize(&prepare(&fixture(SampleDepth::U8),true));
    for mutation in [0,1] {
        let mut broken=bytes.clone();
        let directory=Directory::read(&mut Cursor::new(&broken),262144,64*1024*1024).unwrap();
        let offset=if mutation==0 {directory.member("manifest.json").unwrap().offset} else {
            let bytes=directory.read_member(&mut Cursor::new(&broken),directory.member("manifest.json").unwrap(),64*1024*1024).unwrap();
            let ManifestRead::Known(manifest)=Manifest::parse(&bytes,&directory,Default::default()).unwrap() else {panic!("known fixture")};
            manifest.resources.values().find(|resource|resource.value["type"]=="capy.icc/1").unwrap().range.unwrap().offset
        };
        broken[offset as usize]^=1;
        let source=backing(broken.clone()); let owner=source.clone();
        match open(source,Default::default(),&AtomicBool::new(false)).unwrap() {
            OpenOutcome::RecoveredView {preview:recovered,reason,..}=>{
                assert_eq!(recovered.pixels(),preview().pixels()); assert!(!reason.is_empty());
                if mutation==1 {assert!(reason.contains("checksum")); assert_eq!(owner.poll(0,1).unwrap_err(),reason);}
            },outcome=>panic!("corrupt authorship became editable: {outcome:?}"),
        }
        let mut copied=Vec::new();
        copy_original(&owner,&mut copied,&AtomicBool::new(false)).unwrap();
        assert_eq!(copied,broken);
        if mutation==1 {assert!(owner.poll(0,1).is_err());}
    }
    let mut without_preview=serialize(&prepare(&fixture(SampleDepth::U8),false));
    let directory=Directory::read(&mut Cursor::new(&without_preview),262144,64*1024*1024).unwrap();
    without_preview[directory.member("manifest.json").unwrap().offset as usize]^=1;
    assert!(matches!(open(backing(without_preview),Default::default(),&AtomicBool::new(false)).unwrap(),OpenOutcome::Failure {..}));
    let cyclic=rewrite(&bytes,|manifest| {
        let stack=manifest["objects"].as_array().unwrap().iter().find(|record|record["type"]=="capy.stack/1").unwrap()["id"].clone();
        let occurrence=manifest["objects"].as_array_mut().unwrap().iter_mut().find(|record|record["id"]==json!(identity(20))).unwrap();
        occurrence["data"]["content"]=json!({"stack":{"ref":stack}});
    });
    assert!(matches!(open(backing(cyclic),Default::default(),&AtomicBool::new(false)).unwrap(),OpenOutcome::RecoveredView {..}));
}

#[test]
fn outputless_artwork_is_preserved_after_validating_its_known_records() {
    let bytes=serialize(&prepare(&fixture(SampleDepth::U8),false));
    let bytes=rewrite(&bytes,|manifest| {
        manifest["outputs"]=json!([]);
        manifest.as_object_mut().unwrap().remove("default_output");
        manifest["objects"].as_array_mut().unwrap().retain(|record|record["type"]!="capy.output/2");
    });
    let cancel=AtomicBool::new(false);
    let OpenOutcome::Preserved{source,outputs,..}=open(backing(bytes.clone()),Default::default(),&cancel).unwrap() else {panic!("Outputless artwork must be preserved")};
    assert!(outputs.is_empty());
    let mut copied=Vec::new();copy_original(&source,&mut copied,&cancel).unwrap();assert_eq!(copied,bytes);
    let invalid=rewrite(&bytes,|manifest| {
        manifest["objects"].as_array_mut().unwrap().iter_mut().find(|record|record["id"]==json!(identity(20))).unwrap()["data"]["opacity"]=json!(-1);
    });
    assert!(matches!(open(backing(invalid),Default::default(),&cancel).unwrap(),OpenOutcome::Failure{..}));
}

#[test]
fn reopened_animation_can_be_deleted_or_merged_and_undone() {
    let mut document=crate::Document::new(PortableId::random(),16,16,crate::DocumentNames{paint:"Ink".into(),paper:"Paper".into()});
    let occurrence=document.scene().order()[1];
    let effect=document.scene().effect_handle(occurrence).unwrap();
    let program=crate::bundled_effect_catalog().get("domain_warp").unwrap().program();
    *document.artwork.effects.get_mut(effect).unwrap()=EffectApplication::new(program.clone(),EffectInstance::new(program).values,[16;2]);
    let capture=crate::Editor::new(document).capture(0,EvaluationContext{elapsed:2.,phases:vec![(effect,0.75)].into()}).unwrap();
    let original=editable(serialize(&PreparedPackage::prepare(&capture,None,&AtomicBool::new(false)).unwrap()));
    let before=serialize(&prepare(&original,false));
    for merge in [false,true] {
        let document=crate::Document::from_artwork(original.clone()).unwrap();
        let occurrence=document.scene().order()[1];
        let effect=document.scene().effect_handle(occurrence).unwrap();
        let edit=if merge {crate::Edit::Batch(document.merge_plan(crate::MergeKind::Flatten).unwrap().edits)}
            else {document.delete_layers_edit(&[occurrence]).unwrap()};
        let mut editor=crate::Editor::new(document);editor.perform(edit).unwrap();
        assert!(editor.document().output().context.phases.is_empty());
        assert!(editor.document().artwork.effects.get(effect).is_none());
        assert!(editor.undo().unwrap());
        assert_eq!(serialize(&prepare(&editor.document().artwork,false)),before);
        assert!(editor.redo().unwrap());
        assert!(editor.document().output().context.phases.is_empty());
        assert!(editor.document().artwork.effects.get(effect).is_none());
    }
}

#[test]
fn effect_replacement_preserves_shared_program_and_undo() {
    let mut document=crate::Document::from_artwork(editable(serialize(&prepare(&fixture(SampleDepth::U8),false)))).unwrap();
    let occurrence=document.artwork.occurrences.resolve(identity(51)).unwrap();
    let application=document.scene().effect_application(occurrence).unwrap().clone();
    let (edit,copies)=document.duplicate_layers_edit(&[occurrence],&document.output().context).unwrap();document.apply(edit).unwrap();
    document.apply(document.delete_layers_edit(&[occurrence]).unwrap()).unwrap();
    assert!(Arc::ptr_eq(&document.scene().effect_application(copies[0]).unwrap().program,&application.program));
    let before=document.artwork.clone();
    let mut editor=crate::Editor::new(document);
    let effect=editor.document().scene().effect_handle(copies[0]).unwrap();
    let program=crate::bundled_effect_catalog().get("color_lookup").unwrap().program();
    let replacement=EffectApplication::new(program.clone(),EffectInstance::new(program).values,[256;2]);
    let changes=editor.document().effect_edits(vec![RecordChange::replace(&editor.document().artwork.effects,effect,Some(replacement)).unwrap()]).unwrap();
    editor.perform(crate::Edit::Batch(changes)).unwrap();
    let reopened=editable(serialize(&prepare(&editor.document().artwork,false)));
    assert_eq!(reopened.effects.get(reopened.effects.resolve(editor.document().artwork.effects.id(effect).unwrap()).unwrap()).unwrap().program.id.as_ref(),"color_lookup");
    assert!(editor.undo().unwrap());assert_eq!(editor.document().artwork,before);
    assert!(editor.redo().unwrap());
}

#[test]
fn custom_filters_stay_out_of_portable_files() {
    let mut document=crate::Document::new(PortableId::random(),16,16,crate::DocumentNames{paint:"Ink".into(),paper:"Paper".into()});
    let bytes=serialize(&prepare(&document.artwork,false));
    let paper=document.scene().effect_handle(document.scene().order()[1]).unwrap();
    let program=crate::effect_catalog::custom_program("solid_color");
    *document.artwork.effects.get_mut(paper).unwrap()=EffectApplication::new(program.clone(),EffectInstance::new(program.clone()).values,[16;2]);
    let error=PreparedPackage::prepare(&capture(&document.artwork),None,&AtomicBool::new(false)).unwrap_err();
    assert_eq!(error,"Custom effects require private context");
    let mut inventory=resources::ResourceInventory::default();
    let custom=super::super::effect_records::encode_program(&program,&mut inventory).unwrap();
    let values=super::super::effect_records::encode_values(&program,&document.artwork.effects.get(paper).unwrap().values,&mut inventory).unwrap();
    let sources=program.wgsl.sources().unwrap();
    let records:Vec<_>=sources.iter().map(|source|json!({"id":source.id(),"type":"capy.wgsl/1","data":{},"encoding":"utf8",
        "location":{"member":format!("data/{}",source.id())},"bytes":source.len().to_string(),"crc32":format!("{:08x}",crc32fast::hash(source.as_bytes()))})).collect();
    let members=sources.iter().map(|source|(format!("data/{}",source.id()),source.as_bytes().to_vec())).collect();
    let id=json!(document.artwork.effects.id(paper).unwrap());
    let spatial=document.artwork.effects.get(paper).unwrap().spatial;
    let bytes=rewrite_with(&bytes,members,|manifest| {
        manifest["objects"].as_array_mut().unwrap().iter_mut().find(|record|record["id"]==id).unwrap()["data"]=json!({"program":custom,"values":values,"spatial":spatial});
        if spatial.is_none() {manifest["objects"].as_array_mut().unwrap().iter_mut().find(|record|record["id"]==id).unwrap()["data"].as_object_mut().unwrap().remove("spatial");}
        manifest["resources"].as_array_mut().unwrap().extend(records);
    });
    let OpenOutcome::Preserved {reason,..}=open(backing(bytes),Default::default(),&AtomicBool::new(false)).unwrap() else {panic!("custom filters must open read-only")};
    assert!(reason.contains("context"));
}
#[test]
fn effect_reference_resize_preserves_authored_values_independently_of_display_units() {
    for dimension in [Dimension::Scalar,Dimension::Angle,Dimension::Time,Dimension::SourcePixels,Dimension::CompositionPixels,Dimension::Normalized] {
        for unit in ["","px"] {
            let mut document=crate::Document::new(PortableId::random(),16,16,crate::DocumentNames{paint:"Ink".into(),paper:"Paper".into()});
            let effect=document.scene().effect_handle(document.scene().order()[1]).unwrap();
            let mut program=crate::effect_catalog::custom_program("gaussian_blur");
            let parameters=Arc::make_mut(&mut Arc::make_mut(&mut program).parameters);
            let sigma=parameters.iter().position(|p|p.key.as_ref()=="sigma").unwrap();
            parameters[sigma].dimension=dimension;
            let crate::EffectParameterKind::Number{unit:label,..}=&mut parameters[sigma].kind else {unreachable!()};*label=unit.into();
            let mut instance=EffectInstance::new(program.clone());instance.set("sigma",EffectValue::Number(3.)).unwrap();
            *document.artwork.effects.get_mut(effect).unwrap()=EffectApplication::new(program,instance.values,[16;2]);
            let mut editor=crate::Editor::new(crate::Document::from_artwork(document.artwork).unwrap());
            let geometry=crate::CanvasGeometry::resize([16,16],[32,32],crate::Interpolation::Bicubic);
            let plan=editor.document().canvas_geometry_plan(&geometry,crate::ProjectLimits::default()).unwrap();
            editor.perform(crate::Edit::Batch(plan.edits)).unwrap();
            let effect=editor.document().scene().effect(editor.document().scene().order()[1]).unwrap();
            assert_eq!(effect.value("sigma"),Some(&EffectValue::Number(3.)),"{dimension:?}, {unit}");
            let application=editor.document().scene().effect_application(editor.document().scene().order()[1]).unwrap();
            assert_eq!(application.spatial.unwrap().mapping,Affine64([2.,0.,0.,2.,0.,0.]));
            assert_eq!(application.spatial.unwrap().extent,[16.;2]);
            assert!(editor.undo().unwrap());
            assert_eq!(editor.document().scene().effect(editor.document().scene().order()[1]).unwrap().value("sigma"),Some(&EffectValue::Number(3.)));
        }
    }
}

#[test]
fn cancellation_never_publishes_an_archive_and_does_not_poison_valid_owners() {
    let artwork=fixture(SampleDepth::U8); let cancelled=AtomicBool::new(true);
    assert!(PreparedPackage::prepare(&capture(&artwork),None,&cancelled).unwrap_err().contains("cancelled"));
    let prepared=prepare(&artwork,true); let mut bytes=Vec::new();
    assert!(prepared.write(&mut bytes,&cancelled).unwrap_err().contains("cancelled")); assert!(bytes.is_empty());
    struct CancelWriter<'a> {bytes:Vec<u8>,cancelled:&'a AtomicBool}
    impl Write for CancelWriter<'_> {
        fn write(&mut self,bytes:&[u8])->std::io::Result<usize> {self.bytes.extend_from_slice(bytes);self.cancelled.store(true,Ordering::Relaxed);Ok(bytes.len())}
        fn flush(&mut self)->std::io::Result<()> {Ok(())}
    }
    cancelled.store(false,Ordering::Relaxed);
    let mut output=CancelWriter {bytes:Vec::new(),cancelled:&cancelled};
    assert!(prepared.write(&mut output,&cancelled).is_err());
    assert!(Directory::read(&mut Cursor::new(&output.bytes),262144,64*1024*1024).is_err());
    let source=backing(serialize(&prepared));
    assert!(open(source.clone(),Default::default(),&cancelled).unwrap_err().contains("cancelled"));
    let mut copy=Vec::new(); assert!(copy_original(&source,&mut copy,&cancelled).is_err()); assert!(copy.is_empty());
    cancelled.store(false,Ordering::Relaxed);
    assert!(matches!(open(source,Default::default(),&cancelled).unwrap(),OpenOutcome::Candidate {..}));
}

struct CountingSource {bytes:ChunkedBytes,requests:Mutex<Vec<(u64,usize)>>,drops:Arc<AtomicUsize>}
impl ByteSource for CountingSource {
    fn byte_len(&self)->u64 {self.bytes.byte_len()}
    fn poll(&self,offset:u64,length:usize)->Result<RangeState,String> {
        self.requests.lock().unwrap().push((offset,length)); self.bytes.poll(offset,length)
    }
}
impl Drop for CountingSource {fn drop(&mut self) {self.drops.fetch_add(1,Ordering::Relaxed);}}

#[test]
fn async_metadata_waits_without_reading_tiles_or_treating_pending_as_damage() {
    struct PendingSource(Arc<[u8]>);
    impl ByteSource for PendingSource {
        fn byte_len(&self)->u64 {self.0.len() as u64}
        fn resident_bytes(&self)->usize {0}
        fn poll(&self,_:u64,_:usize)->Result<RangeState,String> {Ok(RangeState::Pending)}
        fn wait(&self,offset:u64,length:usize)->crate::package::store_io::FileFuture<'_,crate::package::ByteRange> {
            let mut yielded=false;Box::pin(std::future::poll_fn(move |cx| {
                if !yielded {yielded=true;cx.waker().wake_by_ref();return std::task::Poll::Pending;}
                std::task::Poll::Ready(crate::package::ByteRange::new(self.0.clone(),offset as usize..offset as usize+length).map_err(str::to_string))
            }))
        }
    }
    let source=ImmutableBacking::new(Arc::new(PendingSource(serialize(&prepare(&fixture(SampleDepth::U8),false)).into()))).unwrap();
    let cancel=AtomicBool::new(false);
    let OpenOutcome::Candidate {artwork,..}=pollster::block_on(open_artwork_async(source.clone(),Default::default(),&cancel)).unwrap() else {panic!("editable pending source")};
    let tile=artwork.paint.iter().next().unwrap().2.raster.wait_data().unwrap().tiles.values().next().unwrap().wait_backing().unwrap();
    let mut read=Box::pin(tile.read_compressed());
    let wake=std::task::Waker::noop();let mut context=std::task::Context::from_waker(wake);
    assert!(read.as_mut().poll(&mut context).is_pending());
    let bytes=pollster::block_on(read).unwrap();assert!(!tile.decode_bytes_on_worker(&bytes).unwrap().is_empty());
    assert!(source.healthy().is_ok());
}

#[test]
fn pressure_skips_file_package_ranges_and_releases_ram_package_backings() {
    struct FileRanges(Arc<CountingSource>);
    impl ByteSource for FileRanges {
        fn byte_len(&self)->u64 {self.0.byte_len()}
        fn resident_bytes(&self)->usize {0}
        fn poll(&self,offset:u64,length:usize)->Result<RangeState,String> {self.0.poll(offset,length)}
    }
    let bytes=serialize(&prepare(&fixture(SampleDepth::U8),false));let cancel=AtomicBool::new(false);
    for resident in [false,true] {
        let source=Arc::new(CountingSource {bytes:ChunkedBytes::new(bytes.chunks(MAX_RANGE_BYTES).map(Arc::<[u8]>::from).collect()).unwrap(),requests:Default::default(),drops:Default::default()});
        let backing=ImmutableBacking::new(if resident {source.clone()}else {Arc::new(FileRanges(source.clone()))}).unwrap();
        let OpenOutcome::Candidate {artwork,memory,..}=open(backing,Default::default(),&cancel).unwrap() else {panic!("editable fixture")};
        let editor=crate::Editor::new(crate::Document::from_artwork(artwork).unwrap().with_memory(memory));let retained=editor.retained_tiles();
        let before=retained.resident_bytes();source.requests.lock().unwrap().clear();
        let mut store=crate::raster_storage::tests::Store::new(&crate::raster_storage::RetainedTiles::default());
        pollster::block_on(store.store.make_durable(&retained,&cancel)).unwrap();
        let written=std::fs::read_dir(store.path.join("packs")).into_iter().flatten().map(|entry|entry.unwrap().metadata().unwrap().len()).sum::<u64>();
        if resident {
            let deadline=std::time::Instant::now()+std::time::Duration::from_secs(10);
            while Arc::strong_count(&source)>1 {assert!(std::time::Instant::now()<deadline,"the package stays in memory after its tiles are on disk");std::thread::sleep(std::time::Duration::from_millis(1));}
            assert!(written>0);assert!(!source.requests.lock().unwrap().is_empty());assert!(before-retained.resident_bytes()>=bytes.len());
            assert!(retained.blobs().unwrap().iter().all(|tile|tile.compressed.location().unwrap().is_some()));
        }else {assert_eq!(written,0);assert!(source.requests.lock().unwrap().is_empty());assert_eq!(retained.resident_bytes(),before);}
    }
}

#[test]
fn opening_tiles_keeps_immutable_ranges_without_reading_or_reserving_their_payloads() {
    let bytes=serialize(&prepare(&fixture(SampleDepth::U8),false));
    let directory=Directory::read(&mut Cursor::new(&bytes),262144,64*1024*1024).unwrap();
    let manifest=directory.read_member(&mut Cursor::new(&bytes),directory.member("manifest.json").unwrap(),64*1024*1024).unwrap();
    let ManifestRead::Known(manifest)=Manifest::parse(&manifest,&directory,Default::default()).unwrap() else {panic!("known fixture")};
    let ranges=manifest.resources.values().filter(|resource|resource.value["type"]=="capy.raster-tile/1")
        .map(|resource|resource.range.unwrap()).collect::<Vec<_>>();
    let source=Arc::new(CountingSource {bytes:ChunkedBytes::new(bytes.chunks(MAX_RANGE_BYTES).map(Arc::<[u8]>::from).collect()).unwrap(),
        requests:Default::default(),drops:Arc::new(AtomicUsize::new(0))});
    let original=ImmutableBacking::new(source.clone()).unwrap();
    let OpenOutcome::Candidate {artwork,memory,..}=open(original,Default::default(),&AtomicBool::new(false)).unwrap() else {panic!("editable fixture")};
    let requests=source.requests.lock().unwrap();
    assert!(requests.iter().all(|&(offset,length)|ranges.iter().all(|range|offset+length as u64<=range.offset || offset>=range.offset+range.length)),
        "opening read a tile payload: {requests:?}");drop(requests);
    let document=crate::Document::from_artwork(artwork).unwrap().with_memory(memory);
    let editor=crate::Editor::new(document);let retained=editor.retained_tiles();
    assert!(retained.blobs().unwrap().iter().all(|blob|blob.resident_bytes()==0));
    let blobs=retained.blobs().unwrap();assert!(blobs.len()>=3);
    let cold=blobs[0].clone();let encoded=cold.compressed_on_worker().unwrap();
    assert!(!encoded.is_empty());assert!(source.requests.lock().unwrap().iter().any(|&(offset,_)|ranges.iter().any(|range|offset==range.offset)));
    assert_eq!(cold.decode_on_worker().unwrap().len(),cold.descriptor.byte_len([TILE_SIZE;2]).unwrap());
}

#[test]
fn opaque_attachment_ranges_are_bounded_and_live_until_the_last_captured_save_owner() {
    let mut artwork=fixture(SampleDepth::U8);
    let payload:Arc<[u8]>=vec![0x91;MAX_RANGE_BYTES+31].into();
    let drops=Arc::new(AtomicUsize::new(0));
    let source=Arc::new(CountingSource {bytes:ChunkedBytes::new(payload.chunks(MAX_RANGE_BYTES).map(Arc::<[u8]>::from).collect()).unwrap(),
        requests:Mutex::new(Vec::new()),drops:drops.clone()});
    let source_owner=Arc::downgrade(&source);
    let attachment=Arc::new(OpaqueResource {id:identity(701),kind:"future.samples/1".into(),data:json!({"mode":3}),encoding:"future.binary/1".into(),
        extra_fields:[("future_descriptor".into(),json!([1,2,3]))].into_iter().collect(),backing:ImmutableBacking::new(source.clone()).unwrap(),offset:0,
        length:payload.len() as u64,crc32:crc32fast::hash(&payload)});
    Arc::make_mut(&mut artwork.extensions).resources.insert(attachment.id,attachment.clone());
    Arc::make_mut(&mut artwork.extensions).records.insert(identity(700),json!({"id":identity(700),"type":"future.note/1","ancillary":true,"copy_safe":true,
        "data":{"subject":resources::reference(identity(10)),"payload":resources::reference(attachment.id)}}));
    let capture=capture(&artwork); let prepared=PreparedPackage::prepare(&capture,None,&AtomicBool::new(false)).unwrap();
    drop(artwork); drop(capture); drop(attachment); drop(source);
    assert_eq!(drops.load(Ordering::Relaxed),0); assert!(source_owner.upgrade().is_some());
    let bytes=serialize(&prepared);
    let reopened=editable(bytes);
    assert_eq!(reopened.extensions.resources.len(),1);
    let loaded=&reopened.extensions.resources[&identity(701)];
    assert_eq!(loaded.data,json!({"mode":3})); assert_eq!(loaded.extra_fields["future_descriptor"],json!([1,2,3]));
    let live=BTreeSet::from_iter(reopened.paint.iter().map(|(_,id,_)|id));
    assert_eq!(reopened.extensions.edited_retained(&live).unwrap().1.len(),1);
    let mut emitted=Vec::new(); loaded.verify(&AtomicBool::new(false)).unwrap();
    for start in (0..payload.len()).step_by(MAX_RANGE_BYTES) {
        emitted.extend_from_slice(&loaded.read_chunk(start as u64,(payload.len()-start).min(MAX_RANGE_BYTES),&AtomicBool::new(false)).unwrap());
    }
    assert_eq!(emitted,&*payload);
    assert!(source_owner.upgrade().unwrap().requests.lock().unwrap().iter().all(|(_,length)|*length<=MAX_RANGE_BYTES));
    drop(prepared); assert_eq!(drops.load(Ordering::Relaxed),1); assert!(source_owner.upgrade().is_none());
}

#[test]
fn opening_only_the_artwork_leaves_the_preview_undecoded() {
    let bytes=serialize(&prepare(&fixture(SampleDepth::U8),true));
    let cancel=AtomicBool::new(false);
    let OpenOutcome::Candidate {artwork:full,preview:Some(_),..}=open(backing(bytes.clone()),Default::default(),&cancel).unwrap() else {panic!("a full open keeps the preview")};
    let OpenOutcome::Candidate {artwork,preview,..}=pollster::block_on(open_artwork_async(backing(bytes),Default::default(),&cancel)).unwrap() else {panic!("the artwork stays editable")};
    assert!(preview.is_none());
    assert_eq!(artwork.occurrences.len(),full.occurrences.len());
}

#[test]
fn valid_preview_remains_independent_when_its_png_is_corrupt_or_mismatched() {
    let bytes=serialize(&prepare(&fixture(SampleDepth::U8),true));
    let mut corrupted=bytes.clone();
    let directory=Directory::read(&mut Cursor::new(&corrupted),262144,64*1024*1024).unwrap();
    corrupted[directory.member("preview.png").unwrap().offset as usize+25]^=1;
    match open(backing(corrupted),Default::default(),&AtomicBool::new(false)).unwrap() {
        OpenOutcome::Candidate {preview,..}=>assert!(preview.is_none()), outcome=>panic!("preview corruption damaged authored content: {outcome:?}"),
    }
    let mismatched=rewrite(&bytes,|manifest| {
        manifest["objects"].as_array_mut().unwrap().iter_mut().find(|record|record["type"]=="capy.output/2").unwrap()["data"]["representation"]["size"]=json!([1,1]);
    });
    match open(backing(mismatched),Default::default(),&AtomicBool::new(false)).unwrap() {
        OpenOutcome::Candidate {preview,..}=>assert!(preview.is_none()), outcome=>panic!("mismatched preview replaced authored content: {outcome:?}"),
    }
}

#[path = "roundtrip_semantics.rs"]
mod roundtrip_semantics;

#[path="current_design.rs"]
mod current_design;

#[path="compat.rs"]
mod compat;
#[test]
fn package_io_failures_are_not_reported_as_damaged_content() {
    use crate::package::{ByteSource,RangeState};
    struct Failing {
        bytes: super::super::transport::ChunkedBytes,
        offset: u64,
        failed: Arc<AtomicBool>,
    }
    impl ByteSource for Failing {
        fn byte_len(&self)->u64 { self.bytes.byte_len() }
        fn poll(&self,offset:u64,length:usize)->Result<RangeState,String> {
            if offset==self.offset {
                self.failed.store(true,Ordering::Relaxed);
                return Err("PRIVATE I/O failure".into());
            }
            self.bytes.poll(offset,length)
        }
    }
    let bytes = include_bytes!("../../../tests/compat/1.0.15/samples-U8.capy");
    let directory = Directory::read(&mut Cursor::new(bytes.as_slice()),262_144,64*1024*1024).unwrap();
    for offset in [bytes.len() as u64-22,directory.member("manifest.json").unwrap().offset,directory.member("data/tiles-1.bin").unwrap().offset] {
        let failed = Arc::new(AtomicBool::new(false));
        let source = ImmutableBacking::new(Arc::new(Failing {bytes:super::super::transport::ChunkedBytes::new(vec![Arc::from(bytes.as_slice())]).unwrap(),offset,failed:failed.clone()})).unwrap();
        let outcome = open(source,Default::default(),&AtomicBool::new(false)).unwrap();
        assert!(failed.load(Ordering::Relaxed));
        assert!(matches!(outcome,OpenOutcome::Failure {cause:None,..} | OpenOutcome::RecoveredView {cause:None,..}),"offset {offset}: {outcome:?}");
    }
}

#[test]
fn leased_save_keeps_only_its_current_resource_pinned() {
    const CHILD:&str="CAPY_LEASED_SAVE_ACCOUNTING_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output=std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact","package::codec::tests::leased_save_keeps_only_its_current_resource_pinned","--test-threads=1"]).env(CHILD,"1").output().unwrap();
        assert!(output.status.success(),"{}{}",String::from_utf8_lossy(&output.stdout),String::from_utf8_lossy(&output.stderr));return;
    }
    use std::io::Write;
    struct Remove(std::path::PathBuf);
    impl Drop for Remove {fn drop(&mut self) {let _=std::fs::remove_file(&self.0);}}
    let path=Remove(std::env::temp_dir().join(format!("capy-leased-save-{}",PortableId::random())));
    let mut document=crate::Document::new(PortableId::random(),2048,256,crate::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
    let source=crate::color::source::rgba8_source([2048,256],|x,y| {
        let mut bits=x.wrapping_mul(0x9e37_79b9)^y.wrapping_mul(0x85eb_ca6b);bits^=bits>>16;bits=bits.wrapping_mul(0x7feb_352d);[bits as u8,(bits>>8) as u8,(bits>>16) as u8,255]
    });
    let maximum=source.tiles.values().map(|tile|tile.compressed_len() as u64).max().unwrap();
    let crate::SourceTarget::Paint(paint)=document.working.target.unwrap() else {unreachable!()};
    document.artwork.paint.get_mut(paint).unwrap().base=Some(PaintBase::new(Image::new(source)));
    let original=capture(&document.artwork);let cancel=AtomicBool::new(false);
    {let mut file=std::fs::File::create(&path.0).unwrap();PreparedPackage::prepare(&original,None,&cancel).unwrap().write(&mut file,&cancel).unwrap();}
    drop(original);drop(document);
    let file=Arc::new(std::fs::File::open(&path.0).unwrap());let length=file.metadata().unwrap().len();
    let source=ImmutableBacking::new(Arc::new(crate::tile_io::ReadSource::file(file,length))).unwrap();
    let OpenOutcome::Candidate {artwork,..}=open(source,Default::default(),&cancel).unwrap() else {panic!("editable fixture")};
    let capture=capture(&artwork);drop(artwork);
    let budget=crate::MemoryBudget::process();budget.flush_reports();
    let prepared=pollster::block_on(PreparedPackage::prepare_async(&capture,None,&cancel)).unwrap();
    struct Sink {budget:crate::MemoryBudget,maximum:u64,saw_pin:bool}
    impl Write for Sink {
        fn write(&mut self,bytes:&[u8])->std::io::Result<usize> {
            self.budget.flush_reports();let pins=self.budget.snapshot().rows[crate::MemoryOwnerKind::Other as usize].iter().map(|row|row.pinned_ram_bytes).sum::<u64>();
            assert!(pins<=2*self.maximum,"leased resource pins {pins} exceed two tiles {}",2*self.maximum);self.saw_pin|=pins>0;Ok(bytes.len())
        }
        fn flush(&mut self)->std::io::Result<()> {Ok(())}
    }
    let mut output=Sink {budget,maximum,saw_pin:false};pollster::block_on(prepared.write_async(&mut output,&cancel)).unwrap();assert!(output.saw_pin);
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn cold_original_copy_uses_worker_reads_without_revalidating_the_package() {
    use std::sync::atomic::{AtomicUsize,Ordering};
    struct Source {bytes:Arc<[u8]>,reads:AtomicUsize}
    impl super::super::ByteSource for Source {
        fn byte_len(&self)->u64 {self.bytes.len() as u64}
        fn poll(&self,_:u64,_:usize)->Result<super::super::RangeState,String> {Ok(super::super::RangeState::Pending)}
        fn poll_on_worker(&self,offset:u64,length:usize)->Result<super::super::RangeState,String> {
            self.reads.fetch_add(1,Ordering::Relaxed);
            Ok(super::super::RangeState::Ready(super::super::ByteRange::new(self.bytes.clone(),offset as usize..offset as usize+length)?))
        }
    }
    let input=Arc::new(Source {bytes:(0..65_537).map(|index|index as u8).collect::<Vec<_>>().into(),reads:AtomicUsize::new(0)});
    let source=ImmutableBacking::new(input.clone()).unwrap();
    let failure=source.fail("Invalid artwork must still be copied".into());
    let mut copied=Vec::new();
    copy_original(&source,&mut copied,&AtomicBool::new(false)).unwrap();
    assert_eq!(copied.as_slice(),input.bytes.as_ref());
    assert_eq!(input.reads.load(Ordering::Relaxed),2);
    assert_eq!(source.poll(0,1).unwrap_err(),failure);
    let mut cancelled=Vec::new();
    assert!(copy_original(&source,&mut cancelled,&AtomicBool::new(true)).is_err());
    assert!(cancelled.is_empty());
    assert_eq!(input.reads.load(Ordering::Relaxed),2);
}

#[test]
fn an_opened_package_decodes_only_into_room_another_owner_has_released() {
    use std::{future::Future,task::{Context,Poll,Waker}};
    let mut artwork=crate::Document::new(identity(70),64,64,crate::DocumentNames {paint:"Paint".into(),paper:"Paper".into()}).artwork;
    artwork.metadata=Arc::new(PhotoMetadata {xmp:Some(Resource::from(vec![7;8*1024*1024])),..Default::default()});
    let bytes=serialize(&prepare(&artwork,false));
    let budget=crate::MemoryBudget::with_facts(crate::MemoryFacts {override_bytes:Some(1<<30),..Default::default()});
    let limit=budget.ram_limit_bytes();
    let cache=budget.register_owner(crate::MemoryOwnerKind::Other,crate::MemoryClass::Warm,None);cache.set_wake(Arc::new(||true));
    cache.report(crate::MemoryReport {ram_bytes:limit-MAX_RANGE_BYTES as u64,demand_ram_bytes:limit,..Default::default()});
    let cancelled=AtomicBool::new(false);
    let mut opening=std::pin::pin!(open_async_with_budget(backing(bytes),Default::default(),&cancelled,budget.clone()));
    let mut context=Context::from_waker(Waker::noop());
    assert!(opening.as_mut().poll(&mut context).is_pending(),"the open decoded into room another owner still holds");
    cache.report(crate::MemoryReport {ram_bytes:cache.grant().ram_bytes,demand_ram_bytes:limit,..Default::default()});
    let Poll::Ready(Ok(OpenOutcome::Candidate {artwork:opened,memory,..}))=opening.as_mut().poll(&mut context) else {panic!("the release lets the open finish")};
    assert_eq!(opened.metadata,artwork.metadata);
    let snapshot=budget.snapshot();
    assert!(snapshot.ram_physical_bytes+snapshot.reserved_bytes<=limit,"physical {} reserved {} limit {limit}",snapshot.ram_physical_bytes,snapshot.reserved_bytes);
    drop(memory);
}

#[test]
fn read_summary_reads_size_and_preview_without_touching_tile_packs() {
    struct SpySource { bytes: Arc<[u8]>, reads: Mutex<Vec<(u64, u64)>> }
    impl ByteSource for SpySource {
        fn byte_len(&self) -> u64 { self.bytes.len() as u64 }
        fn poll(&self, offset: u64, len: usize) -> Result<RangeState, String> {
            self.reads.lock().unwrap().push((offset, offset + len as u64));
            Ok(RangeState::Ready(super::super::ByteRange::new(self.bytes.clone(), offset as usize..offset as usize + len)?))
        }
    }
    let artwork = fixture(SampleDepth::U8);
    let bytes = serialize(&prepare(&artwork, true));
    let directory = Directory::read(&mut Cursor::new(&bytes), 262_144, 64 * 1024 * 1024).unwrap();
    let pack = directory.member("data/tiles-1.bin").expect("tile pack present");
    let pack_range = pack.offset..pack.offset + pack.length;
    assert!(pack.length > 0);
    let spy = Arc::new(SpySource { bytes: bytes.clone().into(), reads: Mutex::new(Vec::new()) });
    let summary = read_summary(&ImmutableBacking::new(spy.clone()).unwrap(), Default::default(), &AtomicBool::new(false)).unwrap();
    assert_eq!(summary.document_id, Some(artwork.id));
    assert_eq!(summary.canvas_size, Some([256, 256]));
    assert_eq!(summary.preview.as_ref().map(Preview::size), Some([2, 1]));
    for &(start, end) in spy.reads.lock().unwrap().iter() {
        assert!(end <= pack_range.start || start >= pack_range.end, "summary read {start}..{end} overlapped tile pack {pack_range:?}");
    }
    let without_preview = serialize(&prepare(&artwork, false));
    let no_preview_summary = read_summary(&backing(without_preview), Default::default(), &AtomicBool::new(false)).unwrap();
    assert_eq!(no_preview_summary.document_id, Some(artwork.id));
    assert_eq!(no_preview_summary.canvas_size, Some([256, 256]));
    assert!(no_preview_summary.preview.is_none());
    let mismatched = rewrite(&bytes, |manifest| {
        for obj in manifest["objects"].as_array_mut().unwrap() {
            if obj["type"] == "capy.output/2" {
                obj["data"]["representation"]["size"] = json!([9, 9]);
            }
        }
    });
    let mismatched_summary = read_summary(&backing(mismatched), Default::default(), &AtomicBool::new(false)).unwrap();
    assert_eq!(mismatched_summary.canvas_size, Some([256, 256]));
    assert!(mismatched_summary.preview.is_none());
    let mut corrupt = bytes.clone();
    let preview_member = directory.member("preview.png").unwrap();
    corrupt[preview_member.offset as usize + 12] ^= 0xff;
    let corrupt_summary = read_summary(&backing(corrupt), Default::default(), &AtomicBool::new(false)).unwrap();
    assert_eq!(corrupt_summary.canvas_size, Some([256, 256]));
    assert!(corrupt_summary.preview.is_none());
    let future_envelope = rewrite(&bytes, |manifest| { manifest["version"] = json!(99); });
    let future_summary = read_summary(&backing(future_envelope), Default::default(), &AtomicBool::new(false)).unwrap();
    assert_eq!(future_summary.document_id, None);
    assert_eq!(future_summary.canvas_size, None);
    assert_eq!(future_summary.preview.as_ref().map(Preview::size), Some([2, 1]));
    assert!(read_summary(&backing(bytes), Default::default(), &AtomicBool::new(true)).is_err());
}

#[test]
fn read_summary_metadata_skips_preview_and_raw_preview_validates_ihdr_without_decoding() {
    struct SpySource { bytes: Arc<[u8]>, reads: Mutex<Vec<(u64, u64)>> }
    impl ByteSource for SpySource {
        fn byte_len(&self) -> u64 { self.bytes.len() as u64 }
        fn poll(&self, offset: u64, len: usize) -> Result<RangeState, String> {
            self.reads.lock().unwrap().push((offset, offset + len as u64));
            Ok(RangeState::Ready(super::super::ByteRange::new(self.bytes.clone(), offset as usize..offset as usize + len)?))
        }
    }
    let artwork = fixture(SampleDepth::U8);
    let bytes = serialize(&prepare(&artwork, true));
    let directory = Directory::read(&mut Cursor::new(&bytes), 262_144, 64 * 1024 * 1024).unwrap();
    let preview_member = directory.member("preview.png").expect("preview present");
    let preview_range = preview_member.offset..preview_member.offset + preview_member.length;
    let spy = Arc::new(SpySource { bytes: bytes.clone().into(), reads: Mutex::new(Vec::new()) });
    let meta = read_summary_metadata(&ImmutableBacking::new(spy.clone()).unwrap(), Default::default(), &AtomicBool::new(false)).unwrap();
    assert_eq!(meta.document_id, Some(artwork.id));
    assert_eq!(meta.canvas_size, Some([256, 256]));
    assert!(meta.preview.is_none());
    for &(start, end) in spy.reads.lock().unwrap().iter() {
        assert!(end <= preview_range.start || start >= preview_range.end, "metadata summary touched preview.png");
    }

    let raw = read_summary_raw_preview(&backing(bytes.clone()), Default::default(), &AtomicBool::new(false)).unwrap();
    assert_eq!(raw.canvas_size, Some([256, 256]));
    assert!(raw.preview_png.as_ref().is_some_and(|png| png.starts_with(b"\x89PNG\r\n\x1a\n")));

    let without_preview = serialize(&prepare(&artwork, false));
    let raw_none = read_summary_raw_preview(&backing(without_preview), Default::default(), &AtomicBool::new(false)).unwrap();
    assert_eq!(raw_none.canvas_size, Some([256, 256]));
    assert!(raw_none.preview_png.is_none());

    let mismatched = rewrite(&bytes, |manifest| {
        for obj in manifest["objects"].as_array_mut().unwrap() {
            if obj["type"] == "capy.output/2" {
                obj["data"]["representation"]["size"] = json!([9, 9]);
            }
        }
    });
    let raw_mismatched = read_summary_raw_preview(&backing(mismatched), Default::default(), &AtomicBool::new(false)).unwrap();
    assert!(raw_mismatched.preview_png.is_none());
}

#[test]
fn partial_layer_locks_omit_defaults_round_trip_and_reject_inapplicable_targets() {
    let base = fixture(SampleDepth::U8);
    let prepared_default = prepare(&base, false);
    let default_manifest: Value = serde_json::from_slice(prepared_default.manifest()).unwrap();
    for obj in default_manifest["objects"].as_array().unwrap().iter().filter(|r| r["type"] == "capy.occurrence/3") {
        assert!(obj["data"].get("position_locked").is_none());
        assert!(obj["data"].get("pixels_locked").is_none());
    }
    let default_bytes = serialize(&prepared_default);
    let OpenOutcome::Candidate { artwork: opened_default, .. } = open(backing(default_bytes.clone()), Default::default(), &AtomicBool::new(false)).unwrap()
        else { panic!("expected editable default package") };
    assert_eq!(opened_default.occurrences, base.occurrences);
    assert_eq!(serialize(&prepare(&opened_default, false)), default_bytes);

    let mut locked = base.clone();
    let paint_occ = locked.occurrences.iter().find_map(|(h, _, o)| matches!(o.content, OccurrenceContent::Paint(_)).then_some(h)).unwrap();
    let sub_stack = locked.stacks.insert(PortableId::random(), Stack { entries: Vec::new() }).unwrap();
    let group_occ = locked.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Stack(sub_stack), "Group")).unwrap();
    let root_stack = locked.compositions.get(locked.root).unwrap().result;
    locked.stacks.get_mut(root_stack).unwrap().entries.push(group_occ);
    {
        let o = locked.occurrences.get_mut(paint_occ).unwrap();
        o.position_locked = true;
        o.pixels_locked = true;
    }
    locked.occurrences.get_mut(group_occ).unwrap().position_locked = true;
    let prepared_locked = prepare(&locked, false);
    let locked_manifest: Value = serde_json::from_slice(prepared_locked.manifest()).unwrap();
    let mut saw_position = 0;
    let mut saw_pixels = 0;
    for obj in locked_manifest["objects"].as_array().unwrap().iter().filter(|r| r["type"] == "capy.occurrence/3") {
        if obj["data"].get("position_locked") == Some(&json!(true)) { saw_position += 1; }
        if obj["data"].get("pixels_locked") == Some(&json!(true)) { saw_pixels += 1; }
    }
    assert_eq!((saw_position, saw_pixels), (2, 1));
    let locked_bytes = serialize(&prepared_locked);
    let locks = |art: &Artwork| -> BTreeMap<PortableId, (bool, bool, bool, bool)> {
        art.occurrences.iter().map(|(_, id, o)| (id, (o.locked, o.position_locked, o.pixels_locked, o.alpha_locked))).collect()
    };
    let OpenOutcome::Candidate { artwork: reopened, .. } = open(backing(locked_bytes.clone()), Default::default(), &AtomicBool::new(false)).unwrap()
        else { panic!("expected editable locked package") };
    assert_eq!(locks(&reopened), locks(&locked));

    let bad_group_bytes = rewrite(&locked_bytes, |manifest| {
        manifest["objects"].as_array_mut().unwrap().iter_mut()
            .find(|r| r["type"] == "capy.occurrence/3" && r["data"]["content"].get("stack").is_some())
            .unwrap()["data"]["pixels_locked"] = json!(true);
    });
    assert!(matches!(open(backing(bad_group_bytes), Default::default(), &AtomicBool::new(false)).unwrap(), OpenOutcome::Preserved { .. }));

    let effect_occ = locked.occurrences.iter().find_map(|(h, _, o)| matches!(o.content, OccurrenceContent::Effect(_)).then_some(h)).unwrap();
    let mut bad_effect_pos = base.clone();
    bad_effect_pos.occurrences.get_mut(effect_occ).unwrap().position_locked = true;
    assert!(PreparedPackage::prepare(&capture(&bad_effect_pos), None, &AtomicBool::new(false)).is_err());

    let mut bad_group_pix = locked.clone();
    bad_group_pix.occurrences.get_mut(group_occ).unwrap().pixels_locked = true;
    assert!(PreparedPackage::prepare(&capture(&bad_group_pix), None, &AtomicBool::new(false)).is_err());

    let old_fixture = include_bytes!("fixtures/layer-color-modes.capy").to_vec();
    let OpenOutcome::Candidate { artwork: old_art, .. } = open(backing(old_fixture), Default::default(), &AtomicBool::new(false)).unwrap()
        else { panic!("old fixture must open editable") };
    assert!(old_art.occurrences.iter().all(|(_, _, o)| !o.position_locked && !o.pixels_locked));
}

#[test]
fn prepare_async_waits_for_pending_tiles_without_blocking() {
    use std::{pin::pin, task::{Context, Poll, Waker}};
    let mut cx = Context::from_waker(Waker::noop());
    let base = fixture(SampleDepth::U8);
    let color = base.compositions.get(base.root).unwrap().color;
    let ((paint_h, paint_id, _), (mask_h, mask_id, _)) = (base.paint.iter().next().unwrap(), base.coverage.iter().next().unwrap());
    let (paint_key, mask_key) = (TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, TileKey { plane: RasterPlane::Mask, coordinate: [0, 0] });
    let (paint_bytes, mask_bytes) = (paint_samples(SampleDepth::U8), vec![0x33; color.coverage_descriptor().byte_len([TILE_SIZE; 2]).unwrap()]);
    let one = |key, tile| RasterRevision::backed(RasterData { tiles: [(key, tile)].into(), watercolor: None });

    let (mut art, paint_rev, paint_tile, mask_tile) = (base.clone(), RasterRevision::pending(), RasterTile::pending(color.paint_descriptor()), RasterTile::pending(color.coverage_descriptor()));
    art.paint.get_mut(paint_h).unwrap().raster = paint_rev.clone();
    art.coverage.get_mut(mask_h).unwrap().raster = one(mask_key, mask_tile.clone());
    let (cap, cancel) = (capture(&art), AtomicBool::new(false));
    let mut prepared = pin!(PreparedPackage::prepare_async(&cap, None, &cancel));
    assert!(matches!(prepared.as_mut().poll(&mut cx), Poll::Pending));
    paint_rev.publish(Ok(RasterData { tiles: [(paint_key, paint_tile.clone())].into(), watercolor: None })).unwrap();
    assert!(matches!(prepared.as_mut().poll(&mut cx), Poll::Pending));
    paint_tile.publish(Ok(TileBlob::encode(color.paint_descriptor(), &paint_bytes).unwrap())).unwrap();
    assert!(matches!(prepared.as_mut().poll(&mut cx), Poll::Pending));
    mask_tile.publish(Ok(TileBlob::encode(color.coverage_descriptor(), &mask_bytes).unwrap())).unwrap();
    let Poll::Ready(Ok(pkg)) = prepared.as_mut().poll(&mut cx) else { panic!("expected Ready(Ok)") };
    let reopened = editable(serialize(&pkg));
    assert_eq!(reopened.paint.get(reopened.paint.resolve(paint_id).unwrap()).unwrap().raster.wait_data().unwrap().tiles[&paint_key].wait_backing().unwrap().decode_on_worker().unwrap(), paint_bytes);
    assert_eq!(reopened.coverage.get(reopened.coverage.resolve(mask_id).unwrap()).unwrap().raster.wait_data().unwrap().tiles[&mask_key].wait_backing().unwrap().decode_on_worker().unwrap(), mask_bytes);

    let (mut art, fail_tile) = (base.clone(), RasterTile::pending(color.paint_descriptor()));
    art.paint.get_mut(paint_h).unwrap().raster = one(paint_key, fail_tile.clone());
    let cap = capture(&art);
    let mut failed = pin!(PreparedPackage::prepare_async(&cap, None, &cancel));
    assert!(matches!(failed.as_mut().poll(&mut cx), Poll::Pending));
    fail_tile.fail(crate::raster::RasterFailure::Failed("encode boom".into())).unwrap();
    assert_eq!(failed.as_mut().poll(&mut cx).map(|r| r.map(|_| ())), Poll::Ready(Err("encode boom".into())));

    let mut art = base;
    art.paint.get_mut(paint_h).unwrap().raster = one(paint_key, RasterTile::pending(color.paint_descriptor()));
    let cap = capture(&art);
    let mut cancelled = pin!(PreparedPackage::prepare_async(&cap, None, &cancel));
    assert!(matches!(cancelled.as_mut().poll(&mut cx), Poll::Pending));
    crate::cancellable::cancel(&cancel);
    assert!(matches!(cancelled.as_mut().poll(&mut cx), Poll::Ready(Err(err)) if err.contains("cancelled")));
}
