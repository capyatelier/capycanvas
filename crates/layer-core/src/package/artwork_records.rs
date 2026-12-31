use super::{effect_records, legacy_color_mode, selection_records, manifest::Manifest, resources::{ResourceInventory, ResourceReader, VectorFault, reference, reference_id}, values::{self as v, DecodeError, DecodeResult}};
use super::RASTER_TILE_SIZE as TILE_SIZE;
use crate::{authored::*, color::{ColorReduction, DocumentColor, SampleDepth, TwoTone, TwoToneColors, hdr::SdrRendition, source::{SourceImage, SourceChannels, SourceInterpretation}},
    raster::{RasterData, RasterRevision, RasterPlane, RasterTile, RasterWatercolor, TileKey},
    BlendSpace, LayerBlend, Perspective, PerspectiveDirection, PerspectiveFace, PerspectiveFisheye, PerspectiveGrid, PerspectiveOff, PerspectivePoints, PhotoMetadata, RulerGeometry, SymmetryMode};
use serde_json::{Map, Value, json};
use std::{collections::{BTreeMap, BTreeSet}, sync::{Arc, atomic::{AtomicBool, Ordering}}};

fn record(id:PortableId, kind:&str, data:Value)->Value {
    let descriptor=super::registry::descriptor(kind).expect("Registered authored record");
    let mut object=json!({"id":id,"type":descriptor.type_id,"data":data});
    if descriptor.ancillary {object["ancillary"]=Value::Bool(true);}
    if descriptor.copy_safe {object["copy_safe"]=Value::Bool(true);}
    object
}
fn record_fields<'a>(kind:&str,value:&'a Value)->DecodeResult<&'a Map<String,Value>> {
    fields(value,super::registry::descriptor(kind).ok_or("Missing record adapter")?.data_fields)
}
fn endpoint(id:PortableId)->Value {json!({"object":reference(id),"port":"color"})}
fn id<T>(store:&Store<T>, handle:Handle<T>)->Result<PortableId,String> {
    if store.get(handle).is_none() {return Err("Missing authored object".into());}
    store.id(handle).ok_or_else(||"Missing authored identity".into())
}
fn handle<T>(store:&Store<T>, value:&Value)->DecodeResult<Handle<T>> {
    store.allocated(reference_id(value)?).ok_or_else(||DecodeError::Unsupported("Reference has an unsupported object type".into()))
}
fn endpoint_handle<T>(store:&Store<T>, value:&Value)->DecodeResult<Handle<T>> {
    let fields=v::object(value,&["object","port"])?;
    let port=v::string(v::required(fields,"port")?)?;
    if port!="color" {return Err(DecodeError::Unsupported(format!("Unknown evaluation port {port}")));}
    handle(store,v::required(fields,"object")?)
}
fn fields<'a>(value:&'a Value, allowed:&[&str])->DecodeResult<&'a Map<String,Value>> {v::object(value,allowed)}
fn list(value:&Value)->DecodeResult<&[Value]> {value.as_array().map(Vec::as_slice).ok_or_else(||"Expected an array".into())}
fn bool_field(data:&Map<String,Value>,key:&str,default:bool)->DecodeResult<bool> {data.get(key).map(v::boolean).transpose().map(|value|value.unwrap_or(default))}
fn float_field(data:&Map<String,Value>,key:&str,default:f32)->DecodeResult<f32> {data.get(key).map(v::finite_f32).transpose().map(|value|value.unwrap_or(default))}
fn name(data:&Map<String,Value>)->DecodeResult<Arc<str>> {Ok(data.get("name").map(v::string).transpose()?.unwrap_or("").into())}
fn set_bool(data:&mut Map<String,Value>,key:&str,value:bool,default:bool) {if value!=default {data.insert(key.into(),Value::Bool(value));}}
fn set_float(data:&mut Map<String,Value>,key:&str,value:f32,default:f32)->Result<(),String> {
    if !value.is_finite() {return Err("Nonfinite authored value".into());}
    if value.to_bits()!=default.to_bits() {data.insert(key.into(),Value::from(f64::from(value)));} Ok(())
}
fn set_name(data:&mut Map<String,Value>,value:&str) {if !value.is_empty() {data.insert("name".into(),value.into());}}
fn optional_object(data:&mut Map<String,Value>,key:&str,value:Value) {if value.as_object().is_none_or(|v|!v.is_empty()) {data.insert(key.into(),value);}}
fn dimension(value:&Value,reader:&ResourceReader<'_>)->DecodeResult<[u32;2]> {
    let size=v::parse_domain(value)?;
    if size.iter().any(|n|*n>crate::MAX_EXTENT || *n>reader.limits.dimension) {return Err(DecodeError::Unsupported("Source exceeds dimension admission".into()));}
    Ok(size)
}
fn plane_name(plane:RasterPlane)->&'static str {match plane {RasterPlane::Color=>"color",RasterPlane::Mask=>"mask",RasterPlane::WatercolorWetness=>"watercolor_wetness"}}
fn parse_plane(value:&Value)->DecodeResult<RasterPlane> {Ok(match v::string(value)? {"color"=>RasterPlane::Color,"mask"=>RasterPlane::Mask,"watercolor_wetness"=>RasterPlane::WatercolorWetness,name=>return Err(DecodeError::Unsupported(format!("Unknown tile plane {name}")))})}
fn decode_color_reduction(value:&Value)->DecodeResult<ColorReduction> {
    let data=fields(value,&["kind","threshold","alpha_threshold","colors"])?;let default=TwoTone::default();
    let reduction=match v::string(v::required(data,"kind")?)? {
        "grayscale" if data.len()==1=>ColorReduction::Grayscale,
        "two_tone"=>ColorReduction::TwoTone(TwoTone {
            threshold:float_field(data,"threshold",default.threshold)?,alpha_threshold:float_field(data,"alpha_threshold",default.alpha_threshold)?,
            colors:match data.get("colors").map(v::string).transpose()? {
                None|Some("black_white")=>TwoToneColors::BlackWhite,Some("black")=>TwoToneColors::Black,Some("white")=>TwoToneColors::White,
                Some(name)=>return Err(DecodeError::Unsupported(format!("Unknown Two-tone colors {name}"))),
            },
        }),
        name=>return Err(DecodeError::Unsupported(format!("Unknown color reduction {name}"))),
    };
    reduction.validate()?;Ok(reduction)
}
fn coordinate(value:&Value)->DecodeResult<[u32;2]> {let pair=v::array(value,2)?; Ok([v::u32_value(&pair[0])?,v::u32_value(&pair[1])?])}
fn material(value:&Value)->DecodeResult<Option<RasterWatercolor>> {
    let data=fields(value,&["watercolor"])?;
    data.get("watercolor").map(|value| {let data=fields(value,&["wet_edge","burnt_edge","edge_width"])?;
        let material=RasterWatercolor {wet_edge:v::finite_f32(v::required(data,"wet_edge")?)?,burnt_edge:v::finite_f32(v::required(data,"burnt_edge")?)?,edge_width:v::finite_f32(v::required(data,"edge_width")?)?};
        if material.edge_width<=0. {return Err("Watercolor edge width must be positive".into());}
        if !(1. ..=16.).contains(&material.edge_width) {return Err(DecodeError::Unsupported("Watercolor edge width exceeds evaluator range".into()));}
        Ok(material)}).transpose()
}
fn encode_raster(raster:&RasterRevision, domain:[u32;2], mask:bool,color:DocumentColor,resources:&mut ResourceInventory,cancel:&AtomicBool)->Result<Map<String,Value>,String> {
    let raster=raster.wait_data_cancellable(cancel)?; raster.validate_index(domain,mask,color)?;
    let RasterData {tiles:raster_tiles,watercolor}=raster.as_ref();
    let mut data=Map::new();
    if !raster_tiles.is_empty() {
        let mut tiles=Vec::new();
        for (key,tile) in raster_tiles {
            if cancel.load(Ordering::Relaxed) {return Err("Package operation cancelled".into());}
            let backing=tile.wait_backing_cancellable(cancel)?;
            if backing.descriptor!=key.plane.descriptor(color) {return Err("Wrong raster tile interpretation".into());}
            tiles.push(json!({"coordinate":key.coordinate,"plane":plane_name(key.plane),"resource":resources.tile(backing)?}));
        }
        data.insert("tiles".into(),Value::Array(tiles));
    }
    if let Some(RasterWatercolor {wet_edge,burnt_edge,edge_width})=watercolor {
        data.insert("material".into(),json!({"watercolor":{"wet_edge":f64::from(*wet_edge),"burnt_edge":f64::from(*burnt_edge),"edge_width":f64::from(*edge_width)}}));
    }
    data.insert("domain".into(),v::encode_domain(domain)?); Ok(data)
}
fn decode_raster(data:&Map<String,Value>,domain:[u32;2],mask:bool,color:DocumentColor,gray:bool,blank:u8,reader:&mut ResourceReader<'_>)->DecodeResult<RasterRevision> {
    let mut raster=RasterData {tiles:Default::default(),watercolor:data.get("material").map(material).transpose()?.flatten()};
    if let Some(tiles)=data.get("tiles") {
        let tiles=list(tiles)?;
        for value in tiles {
            let tile=fields(value,&["coordinate","plane","resource"])?;
            let key=TileKey {coordinate:coordinate(v::required(tile,"coordinate")?)?,plane:parse_plane(v::required(tile,"plane")?)?};
            if raster.tiles.contains_key(&key) || key.coordinate[0]>=domain[0].div_ceil(TILE_SIZE) || key.coordinate[1]>=domain[1].div_ceil(TILE_SIZE) || mask!=(key.plane==RasterPlane::Mask) {return Err("Invalid raster tile index".into());}
            let resource=v::required(tile,"resource")?;
            raster.tiles.insert(key,if !reader.readable(resource)? {RasterTile::backed_shared(reader.blank_tile(key.plane.descriptor(color),&[blank])?)}
                else if gray && key.plane==RasterPlane::Color {reader.expanded_gray_tile(resource,color)?}else {reader.raster_tile(resource)?});
        }
    }
    raster.validate(domain,mask,color)?; Ok(RasterRevision::backed(raster))
}
fn encode_image_samples(source:&SourceImage,resources:&mut ResourceInventory)->Result<Value,String> {
    source.validate()?;
    let channels=match source.interpretation.channels {SourceChannels::Gray=>"gray",SourceChannels::GrayAlpha=>"gray_alpha",SourceChannels::Rgb=>"rgb",SourceChannels::Rgba=>"rgba",SourceChannels::Cmyk=>"cmyk"};
    let mut interpretation=json!({"channels":channels,"depth":v::encode_depth(source.interpretation.depth),"profile":resources.profile(&source.interpretation.profile)?});
    if source.interpretation.profile_assumed {interpretation["profile_assumed"]=true.into();}
    let mut data=json!({"extent":v::encode_size(source.extent)?,"interpretation":interpretation,"tiles":source.tiles.iter().map(|(coordinate,tile)|Ok(json!({"coordinate":coordinate,"resource":resources.tile(tile.clone())?}))).collect::<Result<Vec<_>,String>>()?});
    if let Some(resolution)=source.resolution {data["resolution"]=v::encode_resolution(resolution)?;}
    Ok(data)
}
fn black(interpretation:&SourceInterpretation)->Vec<u8> {
    let full=match interpretation.depth {SampleDepth::U8=>vec![u8::MAX],SampleDepth::U16=>vec![u8::MAX;2],SampleDepth::F16=>0x3c00_u16.to_le_bytes().to_vec(),SampleDepth::F32=>1_f32.to_le_bytes().to_vec()};
    let mut pixel=vec![0;interpretation.pixel_bytes()];
    if interpretation.channels.has_alpha() || interpretation.channels==SourceChannels::Cmyk {let last=pixel.len()-full.len();pixel[last..].copy_from_slice(&full);}
    pixel
}
fn decode_image(identity:PortableId,value:&Value,reader:&mut ResourceReader<'_>)->DecodeResult<Image> {
    if let Some((descriptor,image))=reader.images.get(&identity) {
        if descriptor!=value {return Err("Conflicting immutable image identity".into());}
        return Ok(image.clone());
    }
    let data=record_fields("capy.image/1",value)?;
    let extent=v::parse_size(v::required(data,"extent")?)?;
    if extent.iter().any(|n|*n>reader.limits.dimension) {return Err(DecodeError::Unsupported("Original exceeds dimension admission".into()));}
    let interpretation=fields(v::required(data,"interpretation")?,&["channels","depth","profile","profile_assumed"])?;
    let channels=match v::string(v::required(interpretation,"channels")?)? {"gray"=>SourceChannels::Gray,"gray_alpha"=>SourceChannels::GrayAlpha,"rgb"=>SourceChannels::Rgb,"rgba"=>SourceChannels::Rgba,"cmyk"=>SourceChannels::Cmyk,name=>return Err(DecodeError::Unsupported(format!("Unknown source channels {name}")))};
    let interpretation=SourceInterpretation {channels,depth:v::parse_depth(v::required(interpretation,"depth")?)?,profile:reader.profile(v::required(interpretation,"profile")?)?,profile_assumed:bool_field(interpretation,"profile_assumed",false)?};
    if interpretation.depth.is_float() && (!matches!(interpretation.profile,crate::color::ColorProfile::Builtin(_)) || !matches!(channels,SourceChannels::Rgb|SourceChannels::Rgba)) {
        return Err(DecodeError::Unsupported("HDR source interpretation is unsupported".into()));
    }
    let mut whole=true;let mut tiles=BTreeMap::new(); let records=list(v::required(data,"tiles")?)?;
    for value in records {
        let data=fields(value,&["coordinate","resource"])?; let coordinate=coordinate(v::required(data,"coordinate")?)?;
        if tiles.contains_key(&coordinate) || coordinate[0]>=extent[0].div_ceil(TILE_SIZE) || coordinate[1]>=extent[1].div_ceil(TILE_SIZE) {return Err("Invalid original tile index".into());}
        let resource=v::required(data,"resource")?;
        let tile=if reader.readable(resource)? {reader.tile(resource)?}else {whole=false;reader.blank_tile(interpretation.descriptor(),&black(&interpretation))?};
        tiles.insert(coordinate,tile);
    }
    let source=SourceImage {extent,interpretation,tiles,resolution:data.get("resolution").map(v::parse_resolution).transpose()?}; source.validate()?; let image=Image::with_id(if whole {identity}else {PortableId::random()},Arc::new(source)); reader.images.insert(identity,(value.clone(),image.clone())); Ok(image)
}
pub(super) fn encode_image(image:&Image,resources:&mut ResourceInventory)->Result<Value,String> {
    let data=encode_image_samples(image,resources)?;
    let value=record(image.id(),"capy.image/1",data);
    resources.image(image.id(),value)
}
pub(super) fn image_reference(value:&Value,reader:&mut ResourceReader<'_>)->DecodeResult<Image> {
    let identity=reference_id(value)?;
    if let Some((_,image))=reader.images.get(&identity) {return Ok(image.clone());}
    let record=reader.manifest.objects.get(&identity).ok_or("Missing immutable image")?;
    if record["type"]!="capy.image/1" {return Err(DecodeError::Unsupported("Reference has an unsupported object type".into()));}
    decode_image(identity,&record["data"].clone(),reader)
}
fn finite_double(value:&Value)->DecodeResult<f64> {value.as_f64().filter(|value|value.is_finite()).ok_or_else(||"Expected finite double".into())}
fn affine_error(error:Affine64Error)->DecodeError {match error {Affine64Error::Invalid(reason)=>DecodeError::Invalid(reason.into()),Affine64Error::Unsupported(reason)=>DecodeError::Unsupported(reason.into())}}
fn decode_affine(value:&Value)->DecodeResult<Affine64> {
    let values=v::array(value,6)?;let mut affine=[0.;6];for (slot,value) in affine.iter_mut().zip(values) {*slot=finite_double(value)?;}
    let affine=Affine64(affine);affine.validate().map_err(affine_error)?;Ok(affine)
}
fn encode_offset(offset:[i64;2])->Value {json!(offset.map(|value|value.to_string()))}
fn decode_offset(value:&Value)->DecodeResult<[i64;2]> {
    let pair=v::array(value,2)?;
    Ok([super::manifest::decimal_i64(&pair[0])?,super::manifest::decimal_i64(&pair[1])?])
}
fn symmetry_mode_name(mode:SymmetryMode)->&'static str {match mode {SymmetryMode::Mirror=>"mirror",SymmetryMode::Rotate=>"rotate"}}
const PERSPECTIVE_DIRECTIONS: [(PerspectiveDirection, &str); 5] = [
    (PerspectiveDirection::Depth, "depth"),
    (PerspectiveDirection::Across, "across"),
    (PerspectiveDirection::Left, "left"),
    (PerspectiveDirection::Right, "right"),
    (PerspectiveDirection::Upright, "upright"),
];
const PERSPECTIVE_FACES: [(PerspectiveFace, &str); 3] = [
    (PerspectiveFace::Floor, "floor"),
    (PerspectiveFace::Left, "left"),
    (PerspectiveFace::Right, "right"),
];
const PERSPECTIVE_EXTRA_NAMES: [&str; 3] = ["point_4", "point_5", "point_6"];
fn perspective_slot_name(points: PerspectivePoints, slot: usize) -> &'static str {
    if slot < 3 { PERSPECTIVE_DIRECTIONS.iter().find(|(d, _)| *d == points.directions()[slot]).unwrap().1 } else { PERSPECTIVE_EXTRA_NAMES[slot - 3] }
}
fn parse_perspective_slot(points: PerspectivePoints, name: &str) -> DecodeResult<usize> {
    PERSPECTIVE_EXTRA_NAMES.iter().position(|&s| s == name).map(|i| i + 3)
        .or_else(|| PERSPECTIVE_DIRECTIONS.iter().find(|(_, s)| *s == name).and_then(|(d, _)| points.directions().iter().position(|x| x == d)))
        .ok_or_else(|| DecodeError::Unsupported(format!("Unknown perspective direction {name}")))
}
fn encode_perspective_slots(points: PerspectivePoints, set: PerspectiveOff) -> Vec<Value> {
    (0..crate::MAX_PERSPECTIVE_SLOTS).filter(|&s| set.contains(s)).map(|s| Value::String(perspective_slot_name(points, s).into())).collect()
}
fn decode_perspective_slots(points: PerspectivePoints, value: &Value) -> DecodeResult<PerspectiveOff> {
    let mut set = PerspectiveOff::EMPTY;
    for entry in list(value)? { let s = parse_perspective_slot(points, v::string(entry)?)?; if set.contains(s) { return Err("Duplicate perspective direction".into()); } set.set(s, true); }
    Ok(set)
}
fn encode_perspective(p:Perspective)->Result<Value,String> {
    p.validate().map_err(|e|e.to_string())?;
    let mut map=json!({"kind":"perspective","place":p.place.0.map(f64::from)}).as_object().unwrap().clone();
    match p.points {
        PerspectivePoints::One {depth}=>{map.insert("points".into(),"one".into());map.insert("depth".into(),f64::from(depth).into());}
        PerspectivePoints::Two {left,right}=>{
            map.insert("points".into(),"two".into());
            if let Some(v)=left {map.insert("left".into(),f64::from(v).into());}
            if let Some(v)=right {map.insert("right".into(),f64::from(v).into());}
        }
        PerspectivePoints::Three {left,right,upright}=>{
            map.insert("points".into(),"three".into());
            if let Some(v)=left {map.insert("left".into(),f64::from(v).into());}
            if let Some(v)=right {map.insert("right".into(),f64::from(v).into());}
            if let Some(u)=upright {map.insert("upright".into(),v::encode_point(u)?);}
        }
        PerspectivePoints::Isometric=>{map.insert("points".into(),"isometric".into());}
    }
    if let Some(eye)=p.eye {map.insert("eye".into(),f64::from(eye).into());}
    if !p.off.is_empty() {map.insert("off".into(),Value::Array(encode_perspective_slots(p.points,p.off)));}
    if let Some(grid)=p.grid {
        let face=PERSPECTIVE_FACES.iter().find(|(f,_)|*f==grid.face).unwrap().1;
        let mut obj=json!({"face":face,"corner":v::encode_point(grid.corner)?,"size":f64::from(grid.size)}).as_object().unwrap().clone();
        set_bool(&mut obj,"snap",grid.snap,false);
        map.insert("grid".into(),Value::Object(obj));
    }
    if p.squares!=Perspective::DEFAULT_SQUARES {
        let mut obj=Map::new();
        for (face,name) in PERSPECTIVE_FACES {
            let ratio=p.squares[face.index()];
            if ratio!=1. {obj.insert(name.into(),f64::from(ratio).into());}
        }
        if !obj.is_empty() {map.insert("squares".into(),Value::Object(obj));}
    }
    if p.extra.iter().any(Option::is_some) {
        let extra = p.extra.into_iter().enumerate().filter_map(|(i, pt)| pt.map(|pt| Ok::<_, String>(json!({"number": i + 4, "point": v::encode_point(pt)?})))).collect::<Result<Vec<_>, _>>()?;
        map.insert("extra".into(), Value::Array(extra));
    }
    if !p.locked.is_empty() { map.insert("locked".into(), Value::Array(encode_perspective_slots(p.points, p.locked))); }
    if p.lines.iter().any(Option::is_some) {
        let lines = p.lines.into_iter().flatten().map(|l| Ok::<_, String>(json!({"point": perspective_slot_name(p.points, usize::from(l.slot)), "through": v::encode_point(l.through)?}))).collect::<Result<Vec<_>, _>>()?;
        map.insert("lines".into(), Value::Array(lines));
    }
    if let Some(fe) = p.fisheye {
        map.insert("fisheye".into(), json!({"active": fe.active, "center": v::encode_point(fe.center)?, "radius": f64::from(fe.radius), "bend": f64::from(fe.bend)}));
    }
    Ok(Value::Object(map))
}
fn decode_perspective(geometry:&Value)->DecodeResult<Perspective> {
    let kind=v::string(v::required(geometry.as_object().ok_or("Expected ruler geometry")?,"points")?)?;
    let (data,points)=match kind {
        "one"=>{let data=fields(geometry,&["kind","place","points","depth","eye","off","grid","squares","extra","locked","lines","fisheye"])?;(data,PerspectivePoints::One {depth:v::finite_f32(v::required(data,"depth")?)?})}
        "two"=>{let data=fields(geometry,&["kind","place","points","left","right","eye","off","grid","squares","extra","locked","lines","fisheye"])?;(data,PerspectivePoints::Two {left:data.get("left").map(v::finite_f32).transpose()?,right:data.get("right").map(v::finite_f32).transpose()?})}
        "three"=>{let data=fields(geometry,&["kind","place","points","left","right","upright","eye","off","grid","squares","extra","locked","lines","fisheye"])?;(data,PerspectivePoints::Three {left:data.get("left").map(v::finite_f32).transpose()?,right:data.get("right").map(v::finite_f32).transpose()?,upright:data.get("upright").map(v::parse_point).transpose()?})}
        "isometric"=>{let data=fields(geometry,&["kind","place","points","off","grid","squares","extra","locked","lines","fisheye"])?;(data,PerspectivePoints::Isometric)}
        name=>return Err(DecodeError::Unsupported(format!("Unknown perspective points {name}"))),
    };
    let values=v::array(v::required(data,"place")?,6)?;let mut place=[0.;6];for (slot,value) in place.iter_mut().zip(values) {*slot=v::finite_f32(value)?;}
    let place=crate::Affine(place);if place.inverse().is_none() {return Err("Singular perspective transform".into());}
    let eye=data.get("eye").map(v::finite_f32).transpose()?;
    if let Some(eye)=eye && (!(eye.is_finite() && eye>0.) || !points.needs_eye()) {return Err("Invalid perspective eye distance".into());}
    let off=data.get("off").map(|v|decode_perspective_slots(points,v)).transpose()?.unwrap_or(PerspectiveOff::EMPTY);
    let grid=data.get("grid").map(|value|{
        let g=fields(value,&["face","corner","size","snap"])?;
        let face_name=v::string(v::required(g,"face")?)?;
        let face=PERSPECTIVE_FACES.iter().find(|(_,s)|*s==face_name).map(|(f,_)|*f)
            .ok_or_else(||DecodeError::Unsupported(format!("Unknown perspective face {face_name}")))?;
        let corner=v::parse_point(v::required(g,"corner")?)?;
        let size=v::finite_f32(v::required(g,"size")?)?;
        if !(size.is_finite() && size>0.) {return Err("Invalid perspective grid size".into());}
        let snap=g.get("snap").map(v::boolean).transpose()?.unwrap_or(false);
        Ok::<_,DecodeError>(PerspectiveGrid {face,corner,size,snap})
    }).transpose()?;
    let mut squares=Perspective::DEFAULT_SQUARES;
    if let Some(value)=data.get("squares") {
        let s=fields(value,&["floor","left","right"])?;
        for (face,name) in PERSPECTIVE_FACES {
            if let Some(val)=s.get(name) {
                let ratio=v::finite_f32(val)?;
                if !(ratio.is_finite() && ratio>0.) {return Err("Invalid perspective square ratio".into());}
                squares[face.index()]=ratio;
            }
        }
    }
    let mut extra=[None;3];
    if let Some(value)=data.get("extra") {for entry in list(value)? {
        let e=fields(entry,&["number","point"])?; let num=v::u32_value(v::required(e,"number")?)?;
        if !(4..=6).contains(&num) {return Err(DecodeError::Unsupported(format!("Unknown perspective extra point {num}")));}
        if extra[(num-4) as usize].replace(v::parse_point(v::required(e,"point")?)?).is_some() {return Err("Duplicate perspective extra point".into());}
    }}
    let locked=data.get("locked").map(|v|decode_perspective_slots(points,v)).transpose()?.unwrap_or(PerspectiveOff::EMPTY);
    let mut lines=[None;crate::MAX_PERSPECTIVE_LINES];
    if let Some(value)=data.get("lines") {
        let entries=list(value)?; if entries.len()>crate::MAX_PERSPECTIVE_LINES {return Err(DecodeError::Unsupported("Too many perspective lines".into()));}
        for (dst,entry) in lines.iter_mut().zip(entries) {
            let l=fields(entry,&["point","through"])?;
            *dst=Some(crate::PerspectiveLine {slot:parse_perspective_slot(points,v::string(v::required(l,"point")?)?)? as u8,through:v::parse_point(v::required(l,"through")?)?});
        }
    }
    let fisheye=data.get("fisheye").map(|value|{
        let f=fields(value,&["active","center","radius","bend"])?;
        let (active,center,radius,bend)=(v::boolean(v::required(f,"active")?)?,v::parse_point(v::required(f,"center")?)?,v::finite_f32(v::required(f,"radius")?)?,v::finite_f32(v::required(f,"bend")?)?);
        if !(radius>0. && (0. ..=1.).contains(&bend)) {return Err("Invalid perspective fisheye".into());}
        Ok::<_,DecodeError>(PerspectiveFisheye {active,center,radius,bend})
    }).transpose()?;
    if let PerspectivePoints::Two {left:Some(l),right:Some(r)}|PerspectivePoints::Three {left:Some(l),right:Some(r),..}=points && l==r {return Err("Ruler endpoints must be distinct".into());}
    Ok(Perspective {place,points,eye,off,grid,squares,extra,locked,lines,fisheye})
}
fn encode_guides(guides:&Guides)->Result<Value,String> {
    if guides.rulers.len()>crate::rulers::MAX_RULERS {return Err("Too many rulers".into());}
    let mut seen=BTreeSet::new(); let mut rulers=Vec::new();
    for crate::Ruler {id,geometry,paused,layer} in &guides.rulers {
        if !seen.insert(*id) {return Err("Duplicate ruler identity".into());} geometry.validate().map_err(|e|e.to_string())?;
        let geometry=match *geometry {RulerGeometry::Straight {start,end,parallel}=>json!({"kind":if parallel {"parallel"} else {"straight"},"start":v::encode_point(start)?,"end":v::encode_point(end)?}),RulerGeometry::Radial {center}=>json!({"kind":"radial","center":v::encode_point(center)?}),
            RulerGeometry::Symmetry {center,end,mode,sections}=>json!({"kind":"symmetry","center":v::encode_point(center)?,"end":v::encode_point(end)?,"mode":symmetry_mode_name(mode),"sections":sections}),
            RulerGeometry::Perspective(perspective)=>encode_perspective(perspective)?,
            RulerGeometry::Ellipse {center,axis_a,axis_b,rings,wall_center}=>{
                let mut obj=json!({"kind":"ellipse","center":v::encode_point(center)?,"axis_a":v::encode_point(axis_a)?,"axis_b":v::encode_point(axis_b)?}).as_object().unwrap().clone();
                set_bool(&mut obj,"rings",rings,false);
                if let Some(wc)=wall_center {obj.insert("wall_center".into(),v::encode_point(wc)?);}
                Value::Object(obj)
            }};
        let mut ruler=json!({"id":id,"geometry":geometry}).as_object().unwrap().clone();set_bool(&mut ruler,"paused",*paused,false);
        if let Some(layer)=layer {ruler.insert("layer".into(),json!(layer));}
        rulers.push(Value::Object(ruler));
    }
    Ok(if rulers.is_empty() {json!({})} else {json!({"rulers":rulers})})
}
fn decode_guides(value:&Value)->DecodeResult<Guides> {
    let data=fields(value,&["rulers"])?; let mut rulers=Vec::new(); let mut seen=BTreeSet::new();
    if let Some(value)=data.get("rulers") {let records=list(value)?;if records.len()>crate::rulers::MAX_RULERS {return Err(DecodeError::Unsupported("Too many rulers".into()));}for ruler in records {
        let ruler=fields(ruler,&["id","geometry","paused","layer"])?; let id=v::string(v::required(ruler,"id")?)?.parse::<PortableId>()?;
        if !seen.insert(id) {return Err("Duplicate ruler identity".into());}
        let geometry=v::required(ruler,"geometry")?; let kind=v::string(v::required(geometry.as_object().ok_or("Expected ruler geometry")?,"kind")?)?;
        let geometry=match kind {"straight"|"parallel"=> {let data=fields(geometry,&["kind","start","end"])?; let start=v::parse_point(v::required(data,"start")?)?; let end=v::parse_point(v::required(data,"end")?)?; RulerGeometry::Straight {start,end,parallel:kind=="parallel"}},"radial"=> {let data=fields(geometry,&["kind","center"])?; RulerGeometry::Radial {center:v::parse_point(v::required(data,"center")?)?}},
            "symmetry"=> {let data=fields(geometry,&["kind","center","end","mode","sections"])?;
                let mode=match v::string(v::required(data,"mode")?)? {"mirror"=>SymmetryMode::Mirror,"rotate"=>SymmetryMode::Rotate,name=>return Err(DecodeError::Unsupported(format!("Unknown symmetry mode {name}")))};
                let sections=v::required(data,"sections")?.as_u64().ok_or("Expected a whole number of symmetry sections")?;
                let sections=u8::try_from(sections).map_err(|_|DecodeError::Unsupported("Too many symmetry sections".into()))?;
                RulerGeometry::Symmetry {center:v::parse_point(v::required(data,"center")?)?,end:v::parse_point(v::required(data,"end")?)?,mode,sections}},
            "perspective"=>RulerGeometry::Perspective(decode_perspective(geometry)?),
            "ellipse"=> {let data=fields(geometry,&["kind","center","axis_a","axis_b","rings","wall_center"])?;
                let wall_center=data.get("wall_center").map(v::parse_point).transpose()?;
                let geometry=RulerGeometry::Ellipse {center:v::parse_point(v::required(data,"center")?)?,axis_a:v::parse_point(v::required(data,"axis_a")?)?,axis_b:v::parse_point(v::required(data,"axis_b")?)?,rings:bool_field(data,"rings",false)?,wall_center};
                geometry.validate().map_err(|e|DecodeError::Invalid(e.to_string()))?;
                geometry},
            name=>return Err(DecodeError::Unsupported(format!("Unknown ruler {name}")))};
        let (start,end)=geometry.handles();
        if end==Some(start) {return Err("Ruler endpoints must be distinct".into());}
        geometry.validate().map_err(|e|DecodeError::Unsupported(e.to_string()))?; let layer=ruler.get("layer").map(|value|Ok::<_,DecodeError>(v::string(value)?.parse::<PortableId>()?)).transpose()?;
        rulers.push(crate::Ruler {id,geometry,paused:bool_field(ruler,"paused",false)?,layer});
    }} Ok(Guides {rulers})
}

pub(crate) fn encode_change(art:&Artwork,edit:&crate::Edit,resources:&mut ResourceInventory,cancel:&AtomicBool)->Result<Value,String> {
    let canvas=art.compositions.get(art.root).ok_or("Missing root composition")?;
    match edit {
        crate::Edit::Composition(change)=>{let identity=change.id;let c=change.value.as_ref().ok_or("Cannot encode removed record")?;
            if c.color.depth.is_float() && c.blend!=BlendSpace::Linear {return Err("Floating compositions require linear light blending".into());}
        let mut data=json!({"size":v::encode_size(c.size)?,"result":endpoint(id(&art.stacks,c.result)?)}).as_object().unwrap().clone();
        optional_object(&mut data,"color",v::encode_document_color(c.color)?);
        if c.blend!=BlendSpace::Linear {data.insert("blend".into(),v::encode_blend_space(c.blend));}
        if let Some(resolution)=c.resolution {data.insert("resolution".into(),v::encode_resolution(resolution)?);}
        Ok(record(identity,"capy.composition/2",Value::Object(data)))
        },
        crate::Edit::Stack(change)=>{let identity=change.id;let stack=change.value.as_ref().ok_or("Cannot encode removed record")?;
            let entries=stack.entries.iter().map(|h|id(&art.occurrences,*h).map(reference)).collect::<Result<Vec<_>,_>>()?;
        Ok(record(identity,"capy.stack/1",if entries.is_empty(){json!({})}else{json!({"entries":entries})}))
        },
        crate::Edit::Paint(change)=>{let identity=change.id;let paint=change.value.as_ref().ok_or("Cannot encode removed record")?;
            if !paint.operations.is_empty() {return Err("Wait for the current edit before transferring".into());}
            let mut data=encode_raster(&paint.raster,paint.domain,false,canvas.color,resources,cancel)?;
        if let Some(base)=&paint.base {
            base.validate(paint.domain,canvas.color).map_err(|e|e.to_string())?;
            let mut binding=json!({"image":encode_image(&base.image,resources)?});
            if base.offset!=[0;2] {binding["offset"]=json!(base.offset);}
            if base.policy==PaintBasePolicy::WorkingPixels {binding["policy"]="working_pixels".into();}
            data.insert("base".into(),binding);
        }
        Ok(record(identity,"capy.paint-source/2",Value::Object(data)))
        },
        crate::Edit::Coverage(change)=>{let identity=change.id;let coverage=change.value.as_ref().ok_or("Cannot encode removed record")?;
            if !coverage.operations.is_empty() {return Err("Wait for the current edit before transferring".into());}
            let mut data=encode_raster(&coverage.raster,coverage.domain,true,canvas.color,resources,cancel)?;
        if !(0. ..=1.).contains(&coverage.default_coverage) {return Err("Invalid default coverage".into());}
        set_float(&mut data,"default_coverage",coverage.default_coverage,1.)?;
        Ok(record(identity,"capy.coverage-source/2",Value::Object(data)))
        },
        crate::Edit::ImageObject(change)=>{let object=change.value.as_ref().ok_or("Cannot encode removed record")?;
            object.validate().map_err(|e|e.to_string())?;
            let mut data=json!({"image":encode_image(&object.image,resources)?}).as_object().unwrap().clone();
            if object.affine!=Affine64::default() {data.insert("affine".into(),json!(object.affine.0));}
            if object.interpolation==ImageInterpolation::Nearest {data.insert("interpolation".into(),"nearest".into());}
            if let Some(vector) = &object.vector {
                let items=vector.0.iter().map(|(descriptor,bytes)|resources.vector_bytes(bytes,descriptor.clone())).collect::<Result<Vec<_>,_>>()?;
                let mut fields=json!({"items":items,"fallback":Value::Object(data)});
                if let Some(next)=vector.2 {fields["next_item"]=next.to_string().into();}
                slots(&mut fields,&vector.1,resources)?;
                return Ok(record(change.id,"capy.vector-object/1",fields));
            }
            Ok(record(change.id,"capy.image-object/1",Value::Object(data)))
        },
        crate::Edit::Vector(change)=>{let object=change.value.as_ref().ok_or("Cannot encode removed record")?;
            let mut items=Vec::with_capacity(object.chunks().len() + usize::from(object.needs_fallback()));
            let mut fallback_value = None;
            if object.needs_fallback() {
                let anchor_bytes = object.anchor_resource().ok_or("Missing vector anchor resource")?;
                items.push(resources.vector_bytes(anchor_bytes, json!({"records": 1}))?);
                let (affine, interpolation, image) = match object.fallback() {
                    Some(fb) => (
                        fb.affine,
                        if fb.stale { ImageInterpolation::Nearest } else { ImageInterpolation::Linear },
                        fb.image.clone(),
                    ),
                    None => (
                        object.transform(),
                        ImageInterpolation::Nearest,
                        object.save_fallback_image().ok_or("Missing vector fallback image")?.clone(),
                    ),
                };
                let fb_object = ImageObject { image, affine, interpolation, vector: None };
                fb_object.validate().map_err(|e| e.to_string())?;
                let mut fb_data = json!({"image": encode_image(&fb_object.image, resources)?}).as_object().unwrap().clone();
                if fb_object.affine != Affine64::default() { fb_data.insert("affine".into(), json!(fb_object.affine.canonical().0)); }
                if fb_object.interpolation == ImageInterpolation::Nearest { fb_data.insert("interpolation".into(), "nearest".into()); }
                fallback_value = Some(Value::Object(fb_data));
            }
            for chunk in object.chunks() { items.push(resources.vector_chunk(chunk)?); }
            let mut fields = if items.is_empty() {
                if !object.slots().is_empty() && object.next_item() > 1 {
                    json!({"next_item": object.next_item().to_string()})
                } else {
                    json!({})
                }
            } else {
                json!({"items": items, "next_item": object.next_item().to_string()})
            };
            if let Some(fallback) = fallback_value { fields["fallback"] = fallback; }
            slots(&mut fields,object.slots(),resources)?;
            Ok(record(change.id,"capy.vector-object/1",fields))
        },
        crate::Edit::Effect(change)=>{let effect=change.value.as_ref().ok_or("Cannot encode removed record")?;
            effect.validate().map_err(str::to_string)?;
            let program=effect_records::encode_program(&effect.program,resources)?;
            let mut data=if program.get("builtin").is_some() {program.as_object().unwrap().clone()}else {
                json!({"program":program}).as_object().unwrap().clone()
            };
            data.insert("values".into(),effect_records::encode_values(&effect.program,&effect.values,resources)?);
            if let Some(spatial)=&effect.spatial {data.insert("spatial".into(),json!({"mapping":spatial.mapping.0,"extent":spatial.extent}));}
            let record=record(change.id,"capy.effect/2",Value::Object(data));
            let context=if resources.private {super::registry::RecordContext::Private}else{super::registry::RecordContext::Portable};
            super::registry::validate_context(&record,context).map_err(|error|error.to_string())?;
            Ok(record)
        },
        crate::Edit::SavedSelection(change)=>{let identity=change.id;let selection=change.value.as_ref().ok_or("Cannot encode removed record")?;
        Ok(record(identity,"capy.selection/1",selection_records::encode_selection(&selection.selection,resources)?))
        },
        crate::Edit::Guides(change)=>{let identity=change.id;let guides=change.value.as_ref().ok_or("Cannot encode removed record")?;
            Ok(record(identity,"capy.guides/1",encode_guides(guides)?))
        },
        crate::Edit::Occurrence(change)=>{let identity=change.id;let occurrence=change.value.as_ref().ok_or("Cannot encode removed record")?;
            if !(0. ..=1.).contains(&occurrence.opacity) {return Err("Invalid occurrence opacity".into());}
        if occurrence.blend==LayerBlend::PassThrough && !matches!(occurrence.content,OccurrenceContent::Stack(_)) {return Err("Pass through requires a stack".into());}
        let content=match &occurrence.content {OccurrenceContent::Paint(h)=>json!({"paint":reference(id(&art.paint,*h)?)}),OccurrenceContent::Stack(h)=>json!({"stack":reference(id(&art.stacks,*h)?)}),OccurrenceContent::Effect(h)=>json!({"effect":reference(id(&art.effects,*h)?)}),OccurrenceContent::Selection(h)=>json!({"selection":reference(id(&art.selections,*h)?)}),OccurrenceContent::Objects(h)=>json!({"object":reference(id(&art.objects,*h)?)}),OccurrenceContent::Vector(h)=>json!({"object":reference(id(&art.vectors,*h)?)})};
        let mut data=json!({"content":content}).as_object().unwrap().clone(); set_name(&mut data,&occurrence.name);
        for (key,value,default) in [("visible",occurrence.visible,true),("locked",occurrence.locked,false),("position_locked",occurrence.position_locked,false),("pixels_locked",occurrence.pixels_locked,false),("alpha_locked",occurrence.alpha_locked,false),("reference",occurrence.reference,false)] {set_bool(&mut data,key,value,default);}
        match occurrence.attachment {Attachment::None=>{},Attachment::Clip=>{data.insert("attachment".into(),json!("clip"));},Attachment::Effect=>{data.insert("attachment".into(),json!("effect"));}}
        set_float(&mut data,"opacity",occurrence.opacity,1.)?;
        if occurrence.blend!=LayerBlend::Normal {data.insert("blend".into(),v::encode_layer_blend(occurrence.blend));}
        if let Some(reduction)=occurrence.color_reduction {
            if !matches!(occurrence.content,OccurrenceContent::Paint(_)) {return Err("Only paint layers have a color mode".into());}
            reduction.validate()?;data.insert("color_reduction".into(),serde_json::to_value(reduction).map_err(|e|e.to_string())?);
        }
        if !occurrence.positioned() && occurrence.offset!=[0;2] {return Err("Effects and selections have no layer offset".into());}
        if occurrence.position_locked && !occurrence.positioned() {return Err("Only positioned layers lock position".into());}
        if occurrence.pixels_locked && !matches!(occurrence.content,OccurrenceContent::Paint(_)) {return Err("Only paint layers lock pixels".into());}
        if occurrence.alpha_locked && !matches!(occurrence.content,OccurrenceContent::Paint(_)) {return Err("Only paint layers lock transparency".into());}
        if occurrence.offset!=[0;2] {data.insert("offset".into(),encode_offset(occurrence.offset));}
        if let Some(mask)=&occurrence.mask {
            let mut m=json!({"source":reference(id(&art.coverage,mask.source)?)}).as_object().unwrap().clone();
            set_bool(&mut m,"enabled",mask.enabled,true); set_bool(&mut m,"linked",mask.linked,true); set_bool(&mut m,"inverted",mask.inverted,false);
            if mask.offset!=[0;2] {m.insert("offset".into(),encode_offset(mask.offset));}
            data.insert("mask".into(),Value::Object(m));
        }
        Ok(record(identity,"capy.occurrence/3",Value::Object(data)))
        },
        crate::Edit::Output(change)=>{let identity=change.id;let output=change.value.as_ref().ok_or("Cannot encode removed record")?;
            let mut data=json!({"source":endpoint(id(&art.compositions,output.composition)?)}).as_object().unwrap().clone(); set_name(&mut data,&output.name);
        let mut context=Map::new();
        let mut seen=BTreeSet::new(); let mut phases=Vec::new();
        for (effect,phase) in output.context.phases.iter() {
            let effect=id(&art.effects,*effect)?;
            if !seen.insert(effect) || !phase.is_finite() {return Err("Invalid output effect phase".into());}
            if phase.to_bits()!=0 {phases.push(json!({"effect":reference(effect),"phase":f64::from(*phase)}));}
        }
        if !phases.is_empty() {context.insert("effect_phases".into(),phases.into());}
        optional_object(&mut data,"context",Value::Object(context));
        optional_object(&mut data,"sdr",v::encode_sdr(output.sdr)?);
        if let Some(proof)=&output.proof {data.insert("proof".into(),v::encode_proof(proof,|profile|resources.profile(profile))?);}
        Ok(record(identity,"capy.output/2",Value::Object(data)))
        },
        crate::Edit::ImportReport(change)=>{let identity=change.id;let report=change.value.as_ref().ok_or("Cannot encode removed record")?;
            Ok(record(identity,"capy.import-report/1",encode_import_report_data(id(&art.compositions,report.composition)?,report)?))
        },
        crate::Edit::ImportNote(change)=>{let identity=change.id;let note=change.value.as_ref().ok_or("Cannot encode removed record")?;
            Ok(record(identity,"capy.import-note/1",encode_import_note_data(id(&art.occurrences,note.occurrence)?,note)?))
        },
        crate::Edit::Working(_)|crate::Edit::Batch(_)|crate::Edit::SetRaster{..}=>Err("Expected an authored record change".into()),
    }
}

fn slots(fields:&mut Value,slots:&[vector::Slot],resources:&mut ResourceInventory)->Result<(),String> {
    if !slots.is_empty() {fields["slots"]=slots.iter().map(|slot|resources.slot(slot)).collect::<Result<Vec<_>,_>>()?.into();}
    Ok(())
}
pub(crate) fn slot_resources(art:&Artwork)->BTreeSet<PortableId> {
    art.vectors.iter().flat_map(|(_,_,object)|object.slots().iter()).chain(art.objects.iter().filter_map(|(_,_,object)|object.vector.as_ref()).flat_map(|vector|vector.1.iter()))
        .filter_map(|slot|if let vector::Slot::Resource(resource)=slot {Some(resource.id)} else {None}).collect()
}
pub fn encode(art:&Artwork,cancel:&AtomicBool)->Result<(Vec<Value>,ResourceInventory),String> {
    encode_with_inventory(art,cancel,ResourceInventory::default())
}
pub(crate) fn encode_with_inventory(art:&Artwork,cancel:&AtomicBool,resources:ResourceInventory)->Result<(Vec<Value>,ResourceInventory),String> {
    encode_with_inventory_limit(art, cancel, resources, crate::authored::text::MAX_DRAWING_TEXT_BYTES)
}
pub(crate) fn encode_with_inventory_limit(art:&Artwork,cancel:&AtomicBool,mut resources:ResourceInventory,text_limit:u64)->Result<(Vec<Value>,ResourceInventory),String> {
    art.topology()?;
    crate::authored::text::validate_drawing_text_budget_limit(art.vectors.iter().map(|(_, _, v)| v), text_limit)?;
    let mut records=Vec::new();
    for (handle,id,value) in art.compositions.iter() {records.push(encode_change(art,&crate::Edit::Composition(crate::RecordChange {handle,id,value:Some(value.clone())}),&mut resources,cancel)?);}
    for (handle,id,value) in art.stacks.iter() {records.push(encode_change(art,&crate::Edit::Stack(crate::RecordChange {handle,id,value:Some(value.clone())}),&mut resources,cancel)?);}
    for (handle,id,value) in art.paint.iter() {records.push(encode_change(art,&crate::Edit::Paint(crate::RecordChange {handle,id,value:Some(value.clone())}),&mut resources,cancel)?);}
    for (handle,id,value) in art.coverage.iter() {records.push(encode_change(art,&crate::Edit::Coverage(crate::RecordChange {handle,id,value:Some(value.clone())}),&mut resources,cancel)?);}
    for (handle,id,value) in art.objects.iter() {records.push(encode_change(art,&crate::Edit::ImageObject(crate::RecordChange {handle,id,value:Some(value.clone())}),&mut resources,cancel)?);}
    for (handle,id,value) in art.vectors.iter() {records.push(encode_change(art,&crate::Edit::Vector(crate::RecordChange {handle,id,value:Some(value.clone())}),&mut resources,cancel)?);}
    for (handle,id,value) in art.effects.iter() {records.push(encode_change(art,&crate::Edit::Effect(crate::RecordChange {handle,id,value:Some(value.clone())}),&mut resources,cancel)?);}
    for (handle,id,value) in art.selections.iter() {records.push(encode_change(art,&crate::Edit::SavedSelection(crate::RecordChange {handle,id,value:Some(value.clone())}),&mut resources,cancel)?);}
    for (handle,id,value) in art.guides.iter() {records.push(encode_change(art,&crate::Edit::Guides(crate::RecordChange {handle,id,value:Some(value.clone())}),&mut resources,cancel)?);}
    for (handle,id,value) in art.occurrences.iter() {records.push(encode_change(art,&crate::Edit::Occurrence(crate::RecordChange {handle,id,value:Some(value.clone())}),&mut resources,cancel)?);}
    for (handle,id,value) in art.outputs.iter() {records.push(encode_change(art,&crate::Edit::Output(crate::RecordChange {handle,id,value:Some(value.clone())}),&mut resources,cancel)?);}
    for (handle,id,value) in art.import_reports.iter() {records.push(encode_change(art,&crate::Edit::ImportReport(crate::RecordChange {handle,id,value:Some(value.clone())}),&mut resources,cancel)?);}
    for (handle,id,value) in art.import_notes.iter() {records.push(encode_change(art,&crate::Edit::ImportNote(crate::RecordChange {handle,id,value:Some(value.clone())}),&mut resources,cancel)?);}
    art.metadata.validate()?;
    for (kind,block) in ["exif","xmp","iptc"].into_iter().zip(art.metadata.blocks()) {if let Some(bytes)=block {resources.bytes("capy.photo-metadata/1",bytes,json!({"kind":kind}))?;}}
    if cancel.load(Ordering::Relaxed) {return Err("Package operation cancelled".into());}
    resources.validate_opaque()?;
    records.extend(resources.images.values().cloned());
    Ok((records,resources))
}

fn payload(record:&Value)->DecodeResult<(&str,&Value)> {
    let raw=record.as_object().ok_or("Expected a JSON object")?;
    let kind=v::string(v::required(raw,"type")?)?;
    let descriptor=super::registry::descriptor(kind).ok_or("Missing record adapter")?;
    if !descriptor.ancillary {
        fields(record,&["id","type","data","ancillary","copy_safe"])?;
    }
    let ancillary=bool_field(raw,"ancillary",false)?;
    let copy_safe=bool_field(raw,"copy_safe",false)?;
    if ancillary!=descriptor.ancillary || copy_safe!=descriptor.copy_safe {return Err("Invalid ancillary flags".into());}
    Ok((kind,v::required(raw,"data")?))
}
fn compose_anchor_transform(anchor: Affine64, fallback_affine: Affine64) -> DecodeResult<Affine64> {
    if fallback_affine.canonical() == anchor.canonical() {
        return Ok(Affine64::default());
    }
    let inverse = anchor.inverse().ok_or_else(|| DecodeError::Unsupported("Anchor affine inverse exceeds numerical support".into()))?;
    let transform = fallback_affine.compose(inverse).canonical();
    if !transform.0.iter().all(|v| v.is_finite()) {
        return Err(DecodeError::Unsupported("Composed vector transform exceeds numerical support".into()));
    }
    transform.validate().map_err(|_| DecodeError::Unsupported("Composed vector transform exceeds numerical support".into()))?;
    Ok(transform)
}
fn decode_editable_vector(data: &serde_json::Map<String, Value>, reader: &mut ResourceReader<'_>) -> Result<vector::VectorObject, VectorFault> {
    let items = data.get("items").map(list).transpose().map_err(VectorFault::Package)?.unwrap_or_default();
    let slots = reader.slots(data.get("slots")).map_err(VectorFault::Package)?;
    let next_item = data.get("next_item").map(super::manifest::decimal_u64).transpose().map_err(DecodeError::from).map_err(VectorFault::Package)?;
    let has_fallback = data.contains_key("fallback");
    let (object, anchor) = reader.vector_object(items, slots, next_item, has_fallback)?;
    match (anchor, data.get("fallback")) {
        (Some((anchor, anchor_resource)), Some(fallback_value)) => {
            let fallback_fields = fallback_value.as_object().ok_or_else(|| VectorFault::Package("Invalid vector fallback".into()))?;
            let fallback_image = decode_image_object(fallback_fields, reader).map_err(VectorFault::Package)?;
            let transform = compose_anchor_transform(anchor.affine, fallback_image.affine).map_err(VectorFault::from_content)?;
            let fallback = Some(vector::VectorFallback {
                image: fallback_image.image,
                affine: fallback_image.affine.canonical(),
                anchor: anchor.affine.canonical(),
                stale: fallback_image.interpolation == ImageInterpolation::Nearest,
            });
            object.with_loaded_anchor(transform, fallback, anchor.unknown, anchor_resource).map_err(|e| VectorFault::Picture(e.into()))
        }
        (Some(_), None) => Err(VectorFault::Content("Vector anchor requires a fallback image".into())),
        (None, _) => Ok(object),
    }
}
fn classify_vector(
    identity: PortableId,
    record: &Value,
    reader: &mut ResourceReader<'_>,
    decoded: &mut BTreeMap<PortableId, Option<vector::VectorObject>>,
) -> DecodeResult<bool> {
    if let Some(cached) = decoded.get(&identity) { return Ok(cached.is_none()); }
    let data = record["data"].as_object().ok_or("Expected vector object data")?;
    if !data.contains_key("fallback") { return Ok(false); }
    match decode_editable_vector(data, reader) {
        Ok(object) => { decoded.insert(identity, Some(object)); Ok(false) }
        Err(VectorFault::Content(_) | VectorFault::Picture(_)) => { decoded.insert(identity, None); Ok(true) }
        Err(VectorFault::Package(error)) => Err(error),
    }
}
fn decode_image_object(data:&serde_json::Map<String,Value>,reader:&mut ResourceReader<'_>)->DecodeResult<ImageObject> {
    let affine=data.get("affine").map(decode_affine).transpose()?.unwrap_or_default();
    let interpolation=match data.get("interpolation").map(v::string).transpose()?.unwrap_or("linear") {
        "linear"=>ImageInterpolation::Linear,"nearest"=>ImageInterpolation::Nearest,
        name=>return Err(DecodeError::Unsupported(format!("Unknown image interpolation {name}"))),
    };
    let object=ImageObject {image:image_reference(v::required(data,"image")?,reader)?,affine,interpolation,vector:None};
    object.admit_affine().map_err(affine_error)?;object.validate()?;Ok(object)
}
fn reserve<T>(store:&mut Store<T>,id:PortableId,strict:bool)->DecodeResult<()> {
    if store.allocated(id).is_none() {if strict {return Err("Object is absent from runtime handle layout".into());}store.reserve(id)?;}Ok(())
}
fn decode_records_into(
    art:&mut Artwork,
    objects:&BTreeMap<PortableId,Value>,
    reader:&mut ResourceReader<'_>,
    decoded_vectors:&mut BTreeMap<PortableId, Option<vector::VectorObject>>,
)->DecodeResult<()> {
    for (identity,record) in objects {
        match record["type"].as_str().ok_or("Missing object type")? {
            "capy.composition/2"=>{if let Some(handle)=art.compositions.allocated(*identity) {art.compositions.remove(handle);}},
            "capy.stack/1"=>{if let Some(handle)=art.stacks.allocated(*identity) {art.stacks.remove(handle);}},
            "capy.occurrence/3"=>{if let Some(handle)=art.occurrences.allocated(*identity) {art.occurrences.remove(handle);}},
            "capy.paint-source/2"=>{if let Some(handle)=art.paint.allocated(*identity) {art.paint.remove(handle);}},
            "capy.coverage-source/2"=>{if let Some(handle)=art.coverage.allocated(*identity) {art.coverage.remove(handle);}},
            "capy.effect/2"=>{if let Some(handle)=art.effects.allocated(*identity) {art.effects.remove(handle);}},
            "capy.image-object/1"=>{if let Some(handle)=art.objects.allocated(*identity) {art.objects.remove(handle);}},
            "capy.vector-object/1"=>{
                if let Some(handle)=art.vectors.allocated(*identity) {art.vectors.remove(handle);}
                if let Some(handle)=art.objects.allocated(*identity) {art.objects.remove(handle);}
            },
            "capy.selection/1"=>{if let Some(handle)=art.selections.allocated(*identity) {art.selections.remove(handle);}},
            "capy.guides/1"=>{if let Some(handle)=art.guides.allocated(*identity) {art.guides.remove(handle);}},
            "capy.output/2"=>{if let Some(handle)=art.outputs.allocated(*identity) {art.outputs.remove(handle);}},
            "capy.import-report/1"=>{if let Some(handle)=art.import_reports.allocated(*identity) {art.import_reports.remove(handle);}},
            "capy.import-note/1"=>{if let Some(handle)=art.import_notes.allocated(*identity) {art.import_notes.remove(handle);}},
            _=>{},
        }
    }
    let mut known=Vec::new();
    for (identity,record) in objects {
        let kind=record["type"].as_str().ok_or("Missing object type")?;
        if !super::manifest::known_object(kind) {
            if record["ancillary"].as_bool()==Some(true) {continue;}
            return Err(DecodeError::Unsupported(format!("Unknown authored object {kind}")));
        }
        let context=if reader.private {super::registry::RecordContext::Private}else{super::registry::RecordContext::Portable};
        super::registry::validate_context(record,context)?;
        let (kind,data)=payload(record)?;
        if !super::registry::descriptor(kind).is_some_and(|d|d.ancillary) {record_fields(kind,data)?;}
        known.push((*identity,kind,data));
        match kind {"capy.composition/2"=>{reserve(&mut art.compositions,*identity,true)?;},"capy.stack/1"=>{reserve(&mut art.stacks,*identity,true)?;},"capy.occurrence/3"=>{reserve(&mut art.occurrences,*identity,true)?;},"capy.paint-source/2"=>{reserve(&mut art.paint,*identity,true)?;},"capy.coverage-source/2"=>{reserve(&mut art.coverage,*identity,true)?;},"capy.effect/2"=>{reserve(&mut art.effects,*identity,true)?;},"capy.image-object/1"=>{reserve(&mut art.objects,*identity,true)?;},"capy.vector-object/1"=>{if classify_vector(*identity,record,reader,decoded_vectors)? {reserve(&mut art.objects,*identity,true)?;} else {reserve(&mut art.vectors,*identity,true)?;}},"capy.image/1"=>{},"capy.selection/1"=>{reserve(&mut art.selections,*identity,true)?;},"capy.guides/1"=>{reserve(&mut art.guides,*identity,true)?;},"capy.output/2"=>{reserve(&mut art.outputs,*identity,true)?;},"capy.import-report/1"=>{reserve(&mut art.import_reports,*identity,true)?;},"capy.import-note/1"=>{reserve(&mut art.import_notes,*identity,true)?;},_=>unreachable!()}

    }
    for (identity,kind,value) in &known {if *kind=="capy.composition/2" {
        let data=record_fields(kind,value)?;
        let size=v::parse_size(v::required(data,"size")?)?;
        if size.iter().any(|n|*n>reader.limits.dimension || *n>crate::MAX_EXTENT) {return Err(DecodeError::Unsupported("Composition exceeds dimension admission".into()));}
        let color=data.get("color").map(v::parse_document_color).transpose()?.unwrap_or(DocumentColor {space:crate::color::RgbSpace::Srgb,depth:crate::color::SampleDepth::U8});
        let blend=data.get("blend").map(v::parse_blend_space).transpose()?.unwrap_or(BlendSpace::Linear);
        if color.depth.is_float() && blend!=BlendSpace::Linear {return Err(DecodeError::Unsupported("Float compositions require linear blending".into()));}
        let c=Composition {size,color,blend,resolution:data.get("resolution").map(v::parse_resolution).transpose()?,result:endpoint_handle(&art.stacks,v::required(data,"result")?)?};
        art.compositions.install(art.compositions.allocated(*identity).unwrap(),c)?;
    }}
    let canvas=art.compositions.get(art.root).ok_or("Missing root composition")?.clone();
    let inverted=known.iter().filter(|(_,kind,value)|*kind=="capy.occurrence/3" && value["mask"]["inverted"]==true).filter_map(|(_,_,value)|value["mask"]["source"]["ref"].as_str()).collect::<BTreeSet<_>>();
    for (identity,kind,value) in &known {match *kind {
        "capy.paint-source/2"=> {let data=record_fields(kind,value)?;let domain=dimension(v::required(data,"domain")?,reader)?;
            let gray=legacy_color_mode::reduction(&objects[identity])?.is_some();
            let raster=decode_raster(data,domain,false,canvas.color,gray,0,reader)?;
            let base=data.get("base").map(|value| {
                let data=fields(value,&["image","offset","policy"])?;
                let policy=match data.get("policy").map(v::string).transpose()?.unwrap_or("source_profile") {
                    "source_profile"=>PaintBasePolicy::SourceProfile,"working_pixels"=>PaintBasePolicy::WorkingPixels,
                    name=>return Err(DecodeError::Unsupported(format!("Unknown paint base policy {name}"))),
                };
                let base=PaintBase {image:image_reference(v::required(data,"image")?,reader)?,offset:data.get("offset").map(coordinate).transpose()?.unwrap_or([0;2]),policy};
                base.validate(domain,canvas.color)?;Ok::<_,DecodeError>(base)
            }).transpose()?;
            art.paint.install(art.paint.allocated(*identity).unwrap(),PaintSource {domain,raster,base,operations:Arc::default()})?;},
        "capy.image/1"=>{decode_image(*identity,value,reader)?;},
        "capy.image-object/1"=>{let data=record_fields(kind,value)?;
            let object=decode_image_object(data,reader)?;
            art.objects.install(art.objects.allocated(*identity).unwrap(),object)?;},
        "capy.vector-object/1"=>{let data=record_fields(kind,value)?;
            let items=data.get("items").map(list).transpose()?.unwrap_or_default();
            if let Some(object) = decoded_vectors.remove(identity).flatten() {
                art.vectors.install(art.vectors.allocated(*identity).unwrap(),object)?;
            } else if let Some(handle)=art.objects.allocated(*identity) {
                let fallback=v::required(data,"fallback")?.as_object().ok_or("Invalid vector fallback")?;
                let preserved=items.iter().map(|item| {
                    let (_,record)=reader.record(item,"capy.vector-items/1")?;
                    let mut descriptor=record["data"].clone();
                    if let Some(fields)=descriptor.as_object_mut() {fields.remove("decoded_bytes");}
                    Ok((descriptor,reader.bytes(item,"capy.vector-items/1",super::vector_records::MAX_CHUNK_BYTES)?))
                }).collect::<DecodeResult<Vec<_>>>()?;
                let next_item=data.get("next_item").map(super::manifest::decimal_u64).transpose()?;
                let object=ImageObject {vector:Some(crate::authored::PreservedVector(preserved.into(),reader.slots(data.get("slots"))?,next_item)),..decode_image_object(fallback,reader)?};
                art.objects.install(handle,object)?;
            } else {
                let object = decode_editable_vector(data, reader).map_err(VectorFault::into_decode_error)?;
                art.vectors.install(art.vectors.allocated(*identity).unwrap(),object)?;
            }},
        "capy.coverage-source/2"=> {let data=record_fields(kind,value)?;let domain=dimension(v::required(data,"domain")?,reader)?;
            let raster=decode_raster(data,domain,true,canvas.color,false,if inverted.contains(identity.to_string().as_str()) {u8::MAX}else {0},reader)?;
            let default_coverage=float_field(data,"default_coverage",1.)?;if !(0. ..=1.).contains(&default_coverage) {return Err("Invalid default coverage".into());}
            art.coverage.install(art.coverage.allocated(*identity).unwrap(),CoverageSource {domain,raster,default_coverage,operations:Arc::default()})?;},
        "capy.selection/1"=> {let selection=selection_records::decode_selection(value,reader)?;
            art.selections.install(art.selections.allocated(*identity).unwrap(),SavedSelection {selection})?;},
        "capy.guides/1"=> {let guides=decode_guides(value)?;art.guides.install(art.guides.allocated(*identity).unwrap(),guides)?;}, _=>{}
    }}
    for (identity,kind,value) in &known {if *kind=="capy.effect/2" {
        let data=record_fields(kind,value)?;
        let program=if let Some(program)=data.get("program") {
            if data.contains_key("builtin") || data.contains_key("version") {return Err("Effect program alternatives are exclusive".into());}
            super::registry::validate_program_context(if reader.private {super::registry::RecordContext::Private}else{super::registry::RecordContext::Portable})?;
            let key=serde_json::to_vec(program).map_err(|e|DecodeError::Invalid(e.to_string()))?;
            if let Some(program)=reader.programs.get(&key) {program.clone()} else {let program=effect_records::decode_program(program,reader)?;reader.programs.insert(key,program.clone());program}
        } else {effect_records::decode_program(&json!({"builtin":v::required(data,"builtin")?,"version":v::required(data,"version")?}),reader)?};
        let values=effect_records::decode_values(&program,v::required(data,"values")?,reader)?;
        let spatial=data.get("spatial").map(|value| {
            let data=fields(value,&["mapping","extent"])?;let extent=v::array(v::required(data,"extent")?,2)?;
            let spatial=EffectSpatialReference {mapping:decode_affine(v::required(data,"mapping")?)?,extent:[finite_double(&extent[0])?,finite_double(&extent[1])?]};
            if spatial.extent.iter().any(|value|*value>f64::from(crate::MAX_EXTENT)) {return Err(DecodeError::Unsupported("Effect reference extent exceeds admission".into()));}
            spatial.validate()?;Ok::<_,DecodeError>(spatial)
        }).transpose()?;
        let effect=EffectApplication {program,values,spatial};effect.validate()?;
        art.effects.install(art.effects.allocated(*identity).unwrap(),effect)?;
    }}
    for (identity,kind,value) in &known {match *kind {
        "capy.stack/1"=> {let data=record_fields(kind,value)?;let entries=data.get("entries").map(|v|list(v)?.iter().map(|value|handle(&art.occurrences,value)).collect::<DecodeResult<Vec<_>>>()).transpose()?.unwrap_or_default();art.stacks.install(art.stacks.allocated(*identity).unwrap(),Stack {entries})?;},
        "capy.occurrence/3"=> {
            let data=record_fields(kind,value)?;
            let content=fields(v::required(data,"content")?,&["paint","object","stack","effect","selection"])?;
            if content.len()!=1 {return Err("Occurrence requires one content alternative".into());}
            let (kind,value)=content.iter().next().unwrap();let content=match kind.as_str() {"paint"=>OccurrenceContent::Paint(handle(&art.paint,value)?),"object"=>match art.vectors.resolve(reference_id(value)?) {Some(vector)=>OccurrenceContent::Vector(vector),None=>OccurrenceContent::Objects(handle(&art.objects,value)?)},"stack"=>OccurrenceContent::Stack(handle(&art.stacks,value)?),"effect"=>OccurrenceContent::Effect(handle(&art.effects,value)?),"selection"=>OccurrenceContent::Selection(handle(&art.selections,value)?),_=>unreachable!()};
            let offset=data.get("offset").map(decode_offset).transpose()?.unwrap_or_default();
            let blend=data.get("blend").map(v::parse_layer_blend).transpose()?.unwrap_or(LayerBlend::Normal);
            if blend==LayerBlend::PassThrough && !matches!(content,OccurrenceContent::Stack(_)) {return Err(DecodeError::Unsupported("Pass through requires a stack".into()));}
            let opacity=float_field(data,"opacity",1.)?;if !(0. ..=1.).contains(&opacity) {return Err("Invalid occurrence opacity".into());}
            let mask=data.get("mask").map(|value| {let data=fields(value,&["source","enabled","linked","inverted","offset"])?;
                Ok::<_,DecodeError>(MaskUse {source:handle(&art.coverage,v::required(data,"source")?)?,enabled:bool_field(data,"enabled",true)?,linked:bool_field(data,"linked",true)?,
                    inverted:bool_field(data,"inverted",false)?,offset:data.get("offset").map(decode_offset).transpose()?.unwrap_or_default()})}).transpose()?;
            let attachment=match data.get("attachment").map(v::string).transpose()? {None|Some("none")=>Attachment::None,Some("clip")=>Attachment::Clip,Some("effect")=>Attachment::Effect,Some(name)=>return Err(DecodeError::Unsupported(format!("Unknown occurrence attachment {name}")))};
            let color_reduction=match (data.get("color_reduction"),&content) {
                (Some(reduction),OccurrenceContent::Paint(_))=>Some(decode_color_reduction(reduction)?),
                (None,OccurrenceContent::Paint(_))=>legacy_color_mode::reduction(&objects[&reference_id(value)?])?,
                (Some(_),_)=>return Err(DecodeError::Unsupported("Inapplicable occurrence fields".into())),_=>None,
            };
            let occurrence=Occurrence {content,name:name(data)?,visible:bool_field(data,"visible",true)?,opacity,blend,color_reduction,locked:bool_field(data,"locked",false)?,position_locked:bool_field(data,"position_locked",false)?,pixels_locked:bool_field(data,"pixels_locked",false)?,alpha_locked:bool_field(data,"alpha_locked",false)?,reference:bool_field(data,"reference",false)?,attachment,offset,mask};
            if !occurrence.positioned() && (data.contains_key("offset") || data.contains_key("position_locked")) || (occurrence.alpha_locked || data.contains_key("pixels_locked")) && !matches!(occurrence.content,OccurrenceContent::Paint(_)) {return Err(DecodeError::Unsupported("Inapplicable occurrence fields".into()));}
            art.occurrences.install(art.occurrences.allocated(*identity).unwrap(),occurrence)?;
        },_=>{}
    }}
    for (identity,kind,value) in &known {if *kind=="capy.output/2" {
        let data=record_fields(kind,value)?;
        let composition=endpoint_handle(&art.compositions,v::required(data,"source")?)?;
        let mut context=EvaluationContext::default();
        if let Some(value)=data.get("context") {let data=fields(value,&["effect_phases"])?;
            if let Some(value)=data.get("effect_phases") {let mut seen=BTreeSet::new();for phase in list(value)? {
                let data=fields(phase,&["effect","phase"])?;let effect=handle(&art.effects,v::required(data,"effect")?)?;
                let identity=art.effects.id(effect).unwrap();if !seen.insert(identity) {return Err("Duplicate output phase".into());}
                Arc::make_mut(&mut context.phases).push((effect,v::finite_f32(v::required(data,"phase")?)?));
            }}
        }
        let output=Output {composition,name:name(data)?,context,sdr:data.get("sdr").map(v::parse_sdr).transpose()?.unwrap_or(SdrRendition {exposure:0.,contrast:1.,headroom:2.3004484,highlight_color:0.3,balance:0.}),proof:data.get("proof").map(|v|v::parse_proof(v,|profile|reader.profile(profile))).transpose()?};
        art.outputs.install(art.outputs.allocated(*identity).unwrap(),output)?;
    }}
    for (identity,kind,value) in &known {match *kind {
        "capy.import-report/1"=>{
            let data=value.as_object().ok_or("Expected import report data object")?;
            let composition=handle(&art.compositions,v::required(data,"composition")?)?;
            let decoded=decode_import_report_data(value)?;
            let report=ImportReportRecord {composition,source_name:decoded.source_name,items:decoded.items,extras:decoded.extras,has_saved_composite:decoded.has_saved_composite};
            art.import_reports.install(art.import_reports.allocated(*identity).unwrap(),report)?;
        },
        "capy.import-note/1"=>{
            let data=value.as_object().ok_or("Expected import note data object")?;
            let occurrence=handle(&art.occurrences,v::required(data,"occurrence")?)?;
            let items=decode_import_note_items(value)?;
            art.import_notes.install(art.import_notes.allocated(*identity).unwrap(),ImportNoteRecord {occurrence,items})?;
        },
        _=>{},
    }}
    Ok(())
}

pub(crate) fn editable_vector_ids(
    objects: &BTreeMap<PortableId, Value>,
    candidates: &[PortableId],
    reader: &mut ResourceReader<'_>,
) -> DecodeResult<BTreeSet<PortableId>> {
    let mut editable = BTreeSet::new();
    let mut decoded = BTreeMap::new();
    for &identity in candidates {
        if let Some(record) = objects.get(&identity)
            && record["type"].as_str() == Some("capy.vector-object/1")
            && !classify_vector(identity, record, reader, &mut decoded)?
        {
            editable.insert(identity);
        }
    }
    Ok(editable)
}

pub fn decode(manifest:&Manifest,reader:&mut ResourceReader<'_>)->DecodeResult<Artwork> {
    decode_with_layout_limit(manifest, reader, None, crate::authored::text::MAX_DRAWING_TEXT_BYTES)
}
pub(crate) fn decode_with_layout(manifest:&Manifest,reader:&mut ResourceReader<'_>,layout:Option<&super::transfer::TransferLayout>)->DecodeResult<Artwork> {
    decode_with_layout_limit(manifest, reader, layout, crate::authored::text::MAX_DRAWING_TEXT_BYTES)
}
pub(crate) fn decode_with_layout_limit(manifest:&Manifest,reader:&mut ResourceReader<'_>,layout:Option<&super::transfer::TransferLayout>,text_limit:u64)->DecodeResult<Artwork> {
    let mut art=Artwork::new([1,1])?;
    art.id=manifest.document; art.compositions=Store::default();art.stacks=Store::default();art.occurrences=Store::default();art.paint=Store::default();art.coverage=Store::default();art.effects=Store::default();art.objects=Store::default();art.vectors=Store::default();art.selections=Store::default();art.guides=Store::default();art.outputs=Store::default();art.import_reports=Store::default();art.import_notes=Store::default();
    if let Some(layout)=layout {layout.install(&mut art)?;}
    let mut decoded_vectors = BTreeMap::new();
    for (identity,record) in &manifest.objects {
        match record["type"].as_str().ok_or("Missing object type")? {
            "capy.composition/2"=>{reserve(&mut art.compositions,*identity,layout.is_some())?;},
            "capy.stack/1"=>{reserve(&mut art.stacks,*identity,layout.is_some())?;},
            "capy.paint-source/2"=>{reserve(&mut art.paint,*identity,layout.is_some())?;},
            "capy.coverage-source/2"=>{reserve(&mut art.coverage,*identity,layout.is_some())?;},
            "capy.image-object/1"=>{reserve(&mut art.objects,*identity,layout.is_some())?;},
            "capy.vector-object/1"=>{if layout.is_some() && art.vectors.allocated(*identity).is_none() && art.objects.allocated(*identity).is_some() {decoded_vectors.insert(*identity, None);} else if classify_vector(*identity,record,reader,&mut decoded_vectors)? {reserve(&mut art.objects,*identity,layout.is_some())?;} else {reserve(&mut art.vectors,*identity,layout.is_some())?;}},
            "capy.image/1"=>{},
            "capy.effect/2"=>{reserve(&mut art.effects,*identity,layout.is_some())?;},
            "capy.selection/1"=>{reserve(&mut art.selections,*identity,layout.is_some())?;},
            "capy.guides/1"=>{reserve(&mut art.guides,*identity,layout.is_some())?;},
            "capy.occurrence/3"=>{reserve(&mut art.occurrences,*identity,layout.is_some())?;},
            "capy.output/2"=>{reserve(&mut art.outputs,*identity,layout.is_some())?;},
            "capy.import-report/1"=>{reserve(&mut art.import_reports,*identity,layout.is_some())?;},
            "capy.import-note/1"=>{reserve(&mut art.import_notes,*identity,layout.is_some())?;},
            kind if record["ancillary"].as_bool()!=Some(true)=>return Err(DecodeError::Unsupported(format!("Unknown authored object {kind}"))),
            _=>{},
        }
    }
    art.root=art.compositions.allocated(manifest.root).ok_or("Root is not a composition")?;
    decode_records_into(&mut art,&manifest.objects,reader,&mut decoded_vectors)?;
    crate::authored::text::validate_drawing_text_budget_limit(art.vectors.iter().map(|(_, _, v)| v), text_limit)
        .map_err(DecodeError::Unsupported)?;
    if art.guides.iter().map(|(_,_,guides)|guides.rulers.len()).sum::<usize>()>crate::rulers::MAX_RULERS {
        return Err(DecodeError::Unsupported("Too many rulers".into()));
    }
    let mut metadata=PhotoMetadata::default();
    if let Some(value)=&manifest.metadata {
        let data=fields(value,&["exif","xmp","iptc"])?;
        for (kind,slot) in [("exif",&mut metadata.exif),("xmp",&mut metadata.xmp),("iptc",&mut metadata.iptc)] {if let Some(value)=data.get(kind) {
            let (_,record)=reader.record(value,"capy.photo-metadata/1")?;
            let descriptor=fields(&record["data"],&["kind","decoded_bytes"])?;
            if v::string(v::required(descriptor,"kind")?)?!=kind {return Err("Photo metadata kind mismatch".into());}
            *slot=Some(reader.bytes(value,"capy.photo-metadata/1",PhotoMetadata::MAX_BYTES)?);
        }}
    }
    if metadata.blocks().into_iter().flatten().map(|block|block.len()).sum::<usize>()>PhotoMetadata::MAX_BYTES {
        return Err(DecodeError::Unsupported("Photo metadata exceeds admission".into()));
    }
    metadata.validate()?;art.metadata=Arc::new(metadata);
    let default=manifest.default_output.ok_or_else(||DecodeError::Unsupported("Artwork has no editable output".into()))?;
    art.default_output=art.outputs.allocated(default).ok_or_else(||DecodeError::Unsupported("Default is not an output".into()))?;
    if matches!(manifest.support,Support::Editable) {
        let index=Arc::new(SceneIndex::build(&art).map_err(DecodeError::Unsupported)?);let scene=SceneView::new(&art,&index);
        if scene.order().iter().any(|h|!crate::offsets::admitted(scene.layer_origin(Some(*h))) || scene.mask_origin(*h).is_some_and(|origin|!crate::offsets::admitted(origin)))
            || art.occurrences.iter().any(|(_,_,o)|!crate::offsets::admitted(o.offset) || o.mask.as_ref().is_some_and(|m|!crate::offsets::admitted(m.offset))) {
            return Err(DecodeError::Unsupported("Layer offsets exceed the editor's range".into()));
        }
    }
    Ok(art)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Point;
    use super::super::{ImmutableBacking, manifest::{ResourceRecord,ResourceRange}};
    use std::io::Read;

    fn captured(art:&Artwork)->(Manifest,ImmutableBacking) {
        let cancel=AtomicBool::new(false);
        let (objects,inventory)=encode(art,&cancel).unwrap(); let prepared=inventory.prepare(&cancel).unwrap();
        let mut bytes=Vec::new();prepared.reader(&cancel).read_to_end(&mut bytes).unwrap();
        let resources=prepared.entries.iter().map(|entry| {
            let offset=super::super::manifest::decimal_u64(&entry.record["location"]["offset"]).unwrap();
            (entry.payload.id(),ResourceRecord {value:entry.record.clone(),bytes:entry.bytes,crc32:entry.crc,range:Some(ResourceRange {member:0,offset,length:entry.bytes})})
        }).collect();
        let mut metadata=Map::new();for (kind,block) in ["exif","xmp","iptc"].into_iter().zip(art.metadata.blocks()) {if let Some(block)=block {metadata.insert(kind.into(),reference(block.id()));}}
        let manifest=Manifest {document:art.id,root:art.compositions.id(art.root).unwrap(),objects:objects.into_iter().map(|record|(record["id"].as_str().unwrap().parse().unwrap(),record)).collect(),resources,
            outputs:art.outputs.iter().map(|(_,id,_)|id).collect(),default_output:Some(art.outputs.id(art.default_output).unwrap()),metadata:(!metadata.is_empty()).then_some(Value::Object(metadata)),support:Support::Editable};
        let bytes:Arc<[u8]>=bytes.into(); (manifest,ImmutableBacking::new(Arc::new(bytes)).unwrap())
    }
    fn reopen(manifest:&Manifest,backing:&ImmutableBacking)->DecodeResult<Artwork> {let cancel=AtomicBool::new(false); decode(manifest,&mut ResourceReader::new(manifest,backing,&cancel,crate::ProjectLimits::default()))}
    fn object_data(art:&Artwork)->BTreeMap<PortableId,Value> {encode(art,&AtomicBool::new(false)).unwrap().0.into_iter().map(|record|(record["id"].as_str().unwrap().parse().unwrap(),record)).collect()}
    fn fixture()->Artwork {
        let mut art=Artwork::new([37,29]).unwrap();let color=art.compositions.get(art.root).unwrap().color;
        let mut raster=RasterData {watercolor:Some(RasterWatercolor {wet_edge:0.25,burnt_edge:0.3,edge_width:3.}),..Default::default()};
        for plane in [RasterPlane::Color,RasterPlane::WatercolorWetness] {
            let descriptor=plane.descriptor(color);let bytes=vec![73;descriptor.byte_len([TILE_SIZE;2]).unwrap()];
            raster.tiles.insert(TileKey {plane,coordinate:[0,0]},RasterTile::backed(crate::raster::TileBlob::encode(descriptor,&bytes).unwrap()));
        }
        let original=crate::color::source::rgba8_source([37,29],|x,y|[x as u8,y as u8,71,0]);
        let paint=art.paint.insert(PortableId::random(),PaintSource {domain:[37,29],raster:RasterRevision::backed(raster),base:Some(PaintBase::new(Image::new(original))),operations:Arc::default()}).unwrap();
        let coverage=art.coverage.insert(PortableId::random(),CoverageSource {domain:[37,29],raster:RasterRevision::default(),default_coverage:0.25,operations:Arc::default()}).unwrap();
        let mut occurrence=Occurrence::new(OccurrenceContent::Paint(paint),"Paint");occurrence.visible=false;occurrence.opacity=0.625;occurrence.offset=[-1300,7];occurrence.alpha_locked=true;occurrence.blend=LayerBlend::Multiply;
        occurrence.mask=Some(MaskUse {source:coverage,enabled:false,linked:false,inverted:true,offset:[1,2]});
        let occurrence=art.occurrences.insert(PortableId::random(),occurrence).unwrap();
        let inner=art.stacks.insert(PortableId::random(),Stack {entries:vec![occurrence]}).unwrap();
        let mut group=Occurrence::new(OccurrenceContent::Stack(inner),"Group");group.blend=LayerBlend::PassThrough;
        let group=art.occurrences.insert(PortableId::random(),group).unwrap();
        let stack=art.compositions.get(art.root).unwrap().result;art.stacks.get_mut(stack).unwrap().entries.push(group);
        art.paint.insert(PortableId::random(),PaintSource {domain:[3,5],raster:RasterRevision::default(),base:None,operations:Arc::default()}).unwrap();
        art.selections.insert(PortableId::random(),SavedSelection {selection:crate::Selection::full(),}).unwrap();
        art.selections.insert(PortableId::random(),SavedSelection {selection:crate::Selection::empty(),}).unwrap();
        art.guides.insert(PortableId::random(),Guides {rulers:vec![crate::Ruler::new(PortableId::random(),RulerGeometry::Straight {start:Point {x:1.,y:2.},end:Point {x:3.,y:4.},parallel:true})]}).unwrap();
        let program=crate::bundled_effect_catalog().filters()[0].program();let values=crate::EffectInstance::new(program.clone()).values;
        let effect=art.effects.insert(PortableId::random(),EffectApplication::new(program,values,[37,29])).unwrap();
        let output=art.outputs.get_mut(art.default_output).unwrap();output.context.phases=vec![(effect,0.75)].into();output.name="Export".into();output.sdr.exposure=0.625;
        output.proof=Some(crate::color::ProofRecipe::new("Print".into(),crate::color::ColorProfile::Builtin(crate::color::RgbSpace::AdobeRgb)));
        art.metadata=Arc::new(PhotoMetadata {exif:Some(Resource::from(vec![7;61])),xmp:Some(Resource::from(vec![11;71])),iptc:None});art
    }
    #[test]
    fn fixed_shared_image_fixture_preserves_authored_bits_and_bindings_across_all_transports() {
        use crate::package::{codec::OpenOutcome,session_store::tests::SavedSession};
        let bytes:Arc<[u8]>=Arc::from(include_bytes!("codec/fixtures/shared-image-objects.capy").as_slice());
        let backing=ImmutableBacking::new(Arc::new(bytes)).unwrap();let cancel=AtomicBool::new(false);let limits=crate::ProjectLimits::default();
        let OpenOutcome::Candidate {artwork,..}=crate::package::codec::open(backing,limits,&cancel).unwrap() else {panic!("Fixed object artwork must be editable")};
        let identity=|value:u128|PortableId::from_bytes(value.to_be_bytes());
        let expected=[
            [0x3ff0000000000000,0x3fc0000000000000,0x3fd0000000000000,0x3fec000000000000,0x4170000012000000,0xc160000028000000],
            [0xbff4000000000000,0x3fe0000000000000,0x3fc0000000000000,0x4000000000000000,0xc0934a4584fd0fdf,0x40c34a4587f00967],
        ];
        let verify=|art:&Artwork| {
            for (id,name,visible,object) in [(3,"First",true,9),(6,"Second",false,10)] {
                let occurrence=art.occurrences.get(art.occurrences.resolve(identity(id)).unwrap()).unwrap();
                assert_eq!((occurrence.name.as_ref(),occurrence.visible,occurrence.offset),(name,visible,[13,-9]));
                assert_eq!(occurrence.content,OccurrenceContent::Objects(art.objects.resolve(identity(object)).unwrap()));
            }
            let source=art.paint.get(art.paint.resolve(identity(7)).unwrap()).unwrap().base.as_ref().unwrap();
            assert_eq!(source.image.id(),identity(11));assert_eq!(source.offset,[3,5]);assert_eq!(source.policy,PaintBasePolicy::SourceProfile);
            for (index,bits) in expected.iter().enumerate() {let object=art.objects.get(art.objects.resolve(identity(9+index as u128)).unwrap()).unwrap();
                assert_eq!(object.affine.0.map(f64::to_bits),*bits);assert!(object.image.same_owner(&source.image));
            }
            let working=art.paint.get(art.paint.resolve(identity(8)).unwrap()).unwrap().base.as_ref().unwrap();
            assert_eq!(working.offset,[7,11]);assert_eq!(working.policy,PaintBasePolicy::WorkingPixels);assert_eq!(working.image.id(),identity(12));
            let mut row=vec![0;source.image.row_bytes()];source.image.rows().read(1,&mut row).unwrap();
            assert_eq!(u16::from_le_bytes(row[0..2].try_into().unwrap()),256);assert_eq!(u16::from_le_bytes(row[510..512].try_into().unwrap()),511);
            let mut row=vec![0;working.image.row_bytes()];working.image.rows().read(0,&mut row).unwrap();
            let bits=row[..32].as_chunks::<4>().0.iter().map(|bytes|u32::from_le_bytes(*bytes)).collect::<Vec<_>>();
            assert_eq!(bits,[1,0x80000000,0xbe800000,0,0x7f7fffff,0x40080000,0x3f000000,0x3f800000]);
        };
        let transfer_editor=crate::Editor::new(crate::Document::from_artwork(artwork.clone()).unwrap());
        let transfer_capture=transfer_editor.capture(0,Default::default()).unwrap();
        let transfer=pollster::block_on(crate::package::transfer::PreparedTransfer::capture_async(&transfer_capture,&None,&cancel,&crate::MemoryBudget::process())).unwrap();
        let descriptor=serde_json::from_slice(&serde_json::to_vec(transfer.descriptor()).unwrap()).unwrap();
        let chunks=(0..transfer.payload_count()).map(|index|vec![Arc::from(transfer.read_chunk(index,0,transfer.payload_len(index).unwrap() as usize).unwrap())]).collect();
        let transferred=pollster::block_on(crate::package::transfer::PreparedTransfer::from_chunks(descriptor,chunks)).unwrap().adopt_verified(limits,&cancel).unwrap();
        verify(&transferred.artwork);
        verify(&artwork);let (manifest,backing)=captured(&artwork);verify(&reopen(&manifest,&backing).unwrap());
        let mut editor=crate::Editor::new(crate::Document::from_artwork(artwork).unwrap());
        let object=editor.document().artwork.objects.resolve(identity(9)).unwrap();
        let mut changed=editor.document().artwork.objects.get(object).unwrap().clone();changed.affine.0=expected[1].map(f64::from_bits);
        editor.perform(crate::Edit::ImageObject(crate::RecordChange::replace(&editor.document().artwork.objects,object,Some(changed)).unwrap())).unwrap();editor.undo().unwrap();
        let capture=editor.capture_session(editor.capture(1,Default::default()).unwrap()).unwrap();
        let session=SavedSession::new(&capture,json!({}),&cancel).unwrap();
        let mut loaded=session.load().unwrap();verify(&loaded.editor.document().artwork);
        loaded.editor.redo().unwrap();assert_eq!(loaded.editor.document().artwork.objects.get(object).unwrap().affine.0.map(f64::to_bits),expected[1]);
        loaded.editor.undo().unwrap();verify(&loaded.editor.document().artwork);

    }
    #[test]
    fn shared_images_objects_and_paint_bindings_preserve_identity_and_f64_geometry() {
        let mut art=Artwork::new([37,29]).unwrap();
        let image=Image::new(crate::color::source::rgba8_source([11,7],|x,y|[x as u8,y as u8,71,255]));
        let mut children=Vec::new();
        for affine in [Affine64::default(),Affine64([0.,-1.,1.,0.,16_777_217.125,-8_388_609.25])] {
            let mut object=ImageObject::new(image.clone());object.affine=affine;
            children.push(art.objects.insert(PortableId::random(),object).unwrap());
        }
        let stack=art.compositions.get(art.root).unwrap().result;
        for child in &children {let occurrence=art.occurrences.insert(PortableId::random(),Occurrence::new(OccurrenceContent::Objects(*child),"Photo")).unwrap();art.stacks.get_mut(stack).unwrap().entries.push(occurrence);}
        let paint=art.paint.insert(PortableId::random(),PaintSource {domain:[37,29],base:Some(PaintBase {image:image.clone(),offset:[3,5],policy:PaintBasePolicy::SourceProfile}),raster:Default::default(),operations:Arc::default()}).unwrap();
        let (manifest,backing)=captured(&art);assert_eq!(manifest.objects.values().filter(|r|r["type"]=="capy.image/1").count(),1);
        assert_eq!(manifest.objects[&art.occurrences.iter().next().unwrap().1]["type"],"capy.occurrence/3");
        let restored=reopen(&manifest,&backing).unwrap();let restored_image=&restored.paint.get(restored.paint.resolve(art.paint.id(paint).unwrap()).unwrap()).unwrap().base.as_ref().unwrap().image;
        for child in children {let object=restored.objects.get(restored.objects.resolve(art.objects.id(child).unwrap()).unwrap()).unwrap();
            assert_eq!(object.image.id(),image.id());assert!(object.image.same_owner(restored_image));
            assert_eq!(object.affine.0.map(f64::to_bits),art.objects.get(child).unwrap().affine.0.map(f64::to_bits));
        }
    }
    #[test]
    fn occurrence_offsets_are_canonical_signed_decimal_strings_with_owner_relative_masks() {
        let mut art=fixture();let (handle,identity,_)=art.occurrences.iter().next().unwrap();
        let occurrence=art.occurrences.get_mut(handle).unwrap();occurrence.offset=[-16_777_216,3];
        let mask=occurrence.mask.as_mut().unwrap();mask.linked=true;mask.offset=[9,-2];
        let encoded=object_data(&art);assert_eq!(encoded[&identity]["type"],"capy.occurrence/3");
        assert_eq!(encoded[&identity]["data"]["offset"],json!(["-16777216","3"]));assert_eq!(encoded[&identity]["data"]["mask"]["offset"],json!(["9","-2"]));
        let (mut manifest,backing)=captured(&art);let restored=reopen(&manifest,&backing).unwrap();assert_eq!(object_data(&restored),encoded);
        let original=manifest.objects[&identity].clone();
        let mut reopened=|record:Value| {manifest.objects.insert(identity,record);let result=reopen(&manifest,&backing);manifest.objects.insert(identity,original.clone());result};
        let data=|key:&str,value:Value| {let mut record=original.clone();record["data"][key]=value;record};
        for noncanonical in [json!(["+1","0"]),json!(["-0","0"]),json!(["01","0"]),json!([1,0]),json!(["1"]),json!(["9223372036854775808","0"])] {
            assert!(matches!(reopened(data("offset",noncanonical.clone())),Err(DecodeError::Invalid(_))),"{noncanonical}");
        }
        assert!(matches!(reopened(data("offset",json!(["16777217","0"]))),Err(DecodeError::Unsupported(_))));
        assert!(matches!(reopened(data("offset",json!(["-9223372036854775808","0"]))),Err(DecodeError::Unsupported(_))));
        assert!(matches!(reopened(data("placement",json!({"translation":[1,2]}))),Err(DecodeError::Unsupported(_))));
        let mut legacy=original.clone();legacy["type"]="capy.occurrence/2".into();
        assert!(matches!(reopened(legacy),Err(DecodeError::Unsupported(_))));
        let group=art.occurrences.iter().find(|(_,_,o)|matches!(o.content,OccurrenceContent::Stack(_))).unwrap().1;
        let mut manifest=captured(&art).0;manifest.objects.get_mut(&group).unwrap()["data"]["alpha_locked"]=true.into();
        assert!(matches!(reopen(&manifest,&backing),Err(DecodeError::Unsupported(_))));
    }
    #[test]
    fn conflicting_immutable_image_ids_fail_across_reader_states() {
        let image=Image::new(crate::color::source::rgba8_source([2,2],|_,_|[1,2,3,255]));
        let mut resources=ResourceInventory::default();let reference=encode_image(&image,&mut resources).unwrap();
        let art=Artwork::new([2,2]).unwrap();let (manifest,backing)=captured(&art);let cancel=AtomicBool::new(false);
        let mut reader=ResourceReader::new(&manifest,&backing,&cancel,crate::ProjectLimits::default());
        let data=resources.images[&image.id()]["data"].clone();
        let mut descriptor=data.clone();descriptor["interpretation"]["profile_assumed"]=true.into();
        reader.images.insert(image.id(),(data,image.clone()));
        assert!(matches!(decode_image(image.id(),&descriptor,&mut reader),Err(DecodeError::Invalid(_))));
        let replacement=Image::with_id(image.id(),crate::color::source::rgba8_source([3,2],|_,_|[1,2,3,255]));
        assert!(encode_image(&replacement,&mut resources).is_err());assert_eq!(reference,super::super::resources::reference(image.id()));
    }
    #[test]
    fn records_preserve_all_stores_unplaced_work_and_compressed_resource_bytes() {
        let art=fixture();let expected=object_data(&art);let (manifest,backing)=captured(&art);let restored=reopen(&manifest,&backing).unwrap();
        assert_eq!(object_data(&restored),expected);assert_eq!(restored.id,art.id);assert_eq!(restored.metadata,art.metadata);
        assert_eq!(restored.paint.iter().count(),2);assert_eq!(restored.occurrences.iter().count(),2);
        let (_,before)=encode(&art,&AtomicBool::new(false)).unwrap();let (_,after)=encode(&restored,&AtomicBool::new(false)).unwrap();
        assert_eq!(before.entries.len(),after.entries.len());
        for (id,entry) in before.entries {let restored=&after.entries[&id];assert_eq!(entry.kind,restored.kind);assert_eq!(entry.data,restored.data);assert_eq!(entry.payload.encoded().unwrap().bytes,restored.payload.encoded().unwrap().bytes);}
    }
    #[test]
    fn minimal_records_omit_frozen_defaults() {
        let art=Artwork::new([11,17]).unwrap();let (manifest,backing)=captured(&art);
        assert_eq!(manifest.resources.len(),0);assert!(manifest.metadata.is_none());
        assert_eq!(manifest.objects[&art.stacks.iter().next().unwrap().1]["data"],json!({}));
        assert_eq!(manifest.objects[&art.outputs.id(art.default_output).unwrap()]["data"],json!({"source":endpoint(art.compositions.id(art.root).unwrap())}));
        assert_eq!(object_data(&reopen(&manifest,&backing).unwrap()),object_data(&art));
    }
    #[test]
    fn every_retained_known_record_rejects_invalid_and_unknown_fields() {
        let art=fixture();let (mut manifest,backing)=captured(&art);let paint=art.paint.iter().last().unwrap().1;
        let original=manifest.objects[&paint].clone();manifest.objects.get_mut(&paint).unwrap()["data"]["domain"]["size"]=json!([0,5]);
        assert!(matches!(reopen(&manifest,&backing),Err(DecodeError::Invalid(_))));
        manifest.objects.insert(paint,original.clone());manifest.objects.get_mut(&paint).unwrap()["data"]["future"]=true.into();
        assert!(matches!(reopen(&manifest,&backing),Err(DecodeError::Unsupported(_))));
        manifest.objects.insert(paint,original);let occurrence=art.occurrences.iter().next().unwrap().1;let original=manifest.objects[&occurrence].clone();
        manifest.objects.get_mut(&occurrence).unwrap()["data"]["mask"]["placement"]["interpolation"]="nearest".into();
        assert!(matches!(reopen(&manifest,&backing),Err(DecodeError::Unsupported(_))));
        manifest.objects.insert(occurrence,original.clone());manifest.objects.get_mut(&occurrence).unwrap()["data"]["attachment"]="future".into();
        assert!(matches!(reopen(&manifest,&backing),Err(DecodeError::Unsupported(_))));
        for attachment in ["clip","effect"] {manifest.objects.insert(occurrence,original.clone());manifest.objects.get_mut(&occurrence).unwrap()["data"]["attachment"]=attachment.into();assert!(matches!(reopen(&manifest,&backing),Err(DecodeError::Unsupported(_))));}
    }
    #[test]
    fn tile_coordinates_and_output_phase_duplicates_are_invalid() {
        let art=fixture();let (mut manifest,backing)=captured(&art);let paint=art.paint.iter().next().unwrap().1;
        let original=manifest.objects[&paint].clone();let tile=manifest.objects[&paint]["data"]["tiles"][0].clone();
        manifest.objects.get_mut(&paint).unwrap()["data"]["tiles"].as_array_mut().unwrap().push(tile);
        assert!(matches!(reopen(&manifest,&backing),Err(DecodeError::Invalid(_))));
        manifest.objects.insert(paint,original);let output=art.outputs.id(art.default_output).unwrap();
        let phase=manifest.objects[&output]["data"]["context"]["effect_phases"][0].clone();
        manifest.objects.get_mut(&output).unwrap()["data"]["context"]["effect_phases"].as_array_mut().unwrap().push(phase);
        assert!(matches!(reopen(&manifest,&backing),Err(DecodeError::Invalid(_))));
    }
    #[test]
    fn shared_known_content_still_validates_every_retained_payload() {
        let mut art=fixture();let paint=art.paint.iter().next().unwrap().0;
        art.occurrences.insert(PortableId::random(),Occurrence::new(OccurrenceContent::Paint(paint),"Shared unplaced paint")).unwrap();
        let shape=art.topology().unwrap();let root=art.compositions.id(art.root).unwrap();
        let support=shape.validate(root,GraphLimits::default()).unwrap();assert!(matches!(support,Support::Preserved(_)));
        let (mut manifest,backing)=captured(&art);manifest.support=support;
        assert!(reopen(&manifest,&backing).is_ok());
        let unplaced=art.paint.iter().last().unwrap().1;
        manifest.objects.get_mut(&unplaced).unwrap()["data"]["domain"]["size"]=json!([3,0]);
        assert!(matches!(reopen(&manifest,&backing),Err(DecodeError::Invalid(_))));
    }
    #[test]
    fn straight_and_parallel_guides_match_old_package_bytes() {
        let mut art = Artwork::new([64, 64]).unwrap();
        let gid = PortableId::from_bytes([1; 16]);
        let r_straight = PortableId::from_bytes([2; 16]);
        let r_parallel = PortableId::from_bytes([3; 16]);
        art.guides.insert(gid, Guides {
            rulers: vec![
                crate::Ruler::new(r_straight, RulerGeometry::Straight { start: Point { x: 10., y: 20. }, end: Point { x: 50., y: 20. }, parallel: false }),
                crate::Ruler::new(r_parallel, RulerGeometry::Straight { start: Point { x: 5., y: 15. }, end: Point { x: 45., y: 35. }, parallel: true }),
            ],
        }).unwrap();
        let (mut old_manifest, backing) = captured(&art);
        let old_record = json!({
            "rulers": [
                { "id": r_straight.to_string(), "geometry": { "kind": "straight", "start": [10.0, 20.0], "end": [50.0, 20.0] } },
                { "id": r_parallel.to_string(), "geometry": { "kind": "parallel", "start": [5.0, 15.0], "end": [45.0, 35.0] } }
            ]
        });
        assert_eq!(old_manifest.objects[&gid]["data"], old_record);
        old_manifest.objects.get_mut(&gid).unwrap()["data"] = old_record;
        let old_bytes = serde_json::to_vec(&old_manifest.objects[&gid]).unwrap();
        let reopened = reopen(&old_manifest, &backing).unwrap();
        let saved_rulers = &reopened.guides.get(reopened.guides.resolve(gid).unwrap()).unwrap().rulers;
        assert!(!saved_rulers[0].geometry.is_parallel());
        assert!(saved_rulers[1].geometry.is_parallel());
        let (new_manifest, _) = captured(&reopened);
        let new_bytes = serde_json::to_vec(&new_manifest.objects[&gid]).unwrap();
        assert_eq!(new_bytes, old_bytes);
    }

}
