use super::{archive::{Directory, Member}, parse_json, references, registry::{self, RecordContext, RecordKind, RecordRole}};
use crate::authored::{Content, GraphLimits, GraphShape, PortableId, Shape, Support};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use super::values::{DecodeError, DecodeResult};

#[derive(Clone, Copy, Debug)]
pub struct ManifestLimits { pub metadata_bytes: usize, pub graph: GraphLimits, pub resources: usize, pub traversal_nodes: usize }
impl Default for ManifestLimits {
    fn default() -> Self { Self { metadata_bytes: 64 * 1024 * 1024, graph: GraphLimits::default(), resources: 262_144, traversal_nodes: super::json::MAX_JSON_NODES } }
}
#[derive(Debug)]
pub enum ManifestRead { Known(Manifest), UnsupportedEnvelope(Value), Limited { value: Value, reason: String } }
#[derive(Debug)]
pub struct Manifest {
    pub document: PortableId,
    pub root: PortableId,
    pub objects: BTreeMap<PortableId, Value>,
    pub resources: BTreeMap<PortableId, ResourceRecord>,
    pub outputs: Vec<PortableId>,
    pub default_output: Option<PortableId>,
    pub metadata: Option<Value>,
    pub support: Support,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResourceRange { pub member: usize, pub offset: u64, pub length: u64 }
#[derive(Debug)]
pub struct ResourceRecord { pub value: Value, pub bytes: u64, pub crc32: u32, pub range: Option<ResourceRange> }

fn object(value: &Value) -> Result<&Map<String, Value>, String> { value.as_object().ok_or_else(|| "Expected package object".into()) }
fn array(value: &Value) -> Result<&[Value], String> { value.as_array().map(Vec::as_slice).ok_or_else(|| "Expected package array".into()) }
fn required<'a>(fields: &'a Map<String, Value>, key: &str) -> Result<&'a Value, String> { fields.get(key).ok_or_else(|| format!("Missing package field {key}")) }
fn string(value: &Value) -> Result<&str, String> { value.as_str().ok_or_else(|| "Expected package string".into()) }
fn identity(value: &Value) -> Result<PortableId, String> { string(value)?.parse().map_err(str::to_string) }
fn reference(value: &Value) -> Result<PortableId, String> {
    let fields = object(value)?;
    if fields.len() != 1 { return Err("Invalid reference envelope".into()); }
    identity(required(fields, "ref")?)
}
fn boolean(fields: &Map<String, Value>, key: &str) -> Result<bool, String> {
    fields.get(key).map_or(Ok(false), |v| v.as_bool().ok_or_else(|| format!("Invalid {key} flag")))
}
fn extras(fields: &Map<String, Value>, known: &[&str]) -> bool { fields.keys().any(|key| !known.contains(&key.as_str())) }
pub fn decimal_u64(value: &Value) -> Result<u64, String> {
    let value = string(value)?;
    if value.is_empty() || value.len() > 20 || value.len() > 1 && value.starts_with('0') || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Noncanonical unsigned decimal integer".into());
    }
    value.parse().map_err(|_| "Unsigned decimal integer overflow".into())
}
fn checksum(value: &Value) -> Result<u32, String> {
    let value = string(value)?;
    if value.len() != 8 || !value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) { return Err("Invalid resource checksum".into()); }
    u32::from_str_radix(value, 16).map_err(|_| "Invalid resource checksum".into())
}
fn pack_name(name: &str) -> bool {
    name.strip_prefix("data/tiles-").and_then(|n| n.strip_suffix(".bin")).is_some_and(|n|
        !n.is_empty() && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit()))
}
fn data_name(name: &str) -> bool { name.strip_prefix("data/").is_some_and(|id| id.parse::<PortableId>().is_ok()) }
fn namespace(directory: &Directory) -> Result<(), String> {
    if directory.members.iter().any(|member| member.name.starts_with("data/")
        && !pack_name(&member.name) && !data_name(&member.name)) {
        return Err("Invalid package member namespace".into());
    }
    Ok(())
}
fn endpoint(value: &Value, ports: &[&str], reasons: &mut BTreeSet<&'static str>) -> Result<PortableId, String> {
    let fields = object(value)?;
    if extras(fields, &["object", "port"]) || !ports.contains(&string(required(fields, "port")?)?) { reasons.insert("Unknown evaluation endpoint"); }
    reference(required(fields, "object")?)
}
fn kind(record: &Value) -> Result<&str, String> {
    let name = string(required(object(record)?, "type")?)?;
    if name.is_empty() { return Err("Empty record type".into()); }
    Ok(name)
}
pub(crate) fn known_object(name: &str) -> bool { registry::descriptor(name).is_some_and(|record| record.role == RecordRole::Object) }
fn shape(record: &Value, refs: &[PortableId], context: RecordContext, reasons: &mut BTreeSet<&'static str>) -> Result<Shape, String> {
    let fields = object(record)?;
    let data = object(required(fields, "data")?)?;
    let ancillary = boolean(fields, "ancillary")?;
    let copy_safe = boolean(fields, "copy_safe")?;
    let name = kind(record)?;
    let descriptor = registry::descriptor(name).filter(|record| record.role == RecordRole::Object);
    if let Some(descriptor) = descriptor
        && (ancillary != descriptor.ancillary || copy_safe != descriptor.copy_safe)
    {
        return Err("Invalid ancillary flags".into());
    }
    if extras(fields, &["id", "type", "data", "ancillary", "copy_safe"]) && !ancillary { reasons.insert("Unknown object record field"); }
    let unknown = || Shape::Unknown { ancillary, references: refs.to_vec() };
    let Some(descriptor) = descriptor else { return Ok(unknown()); };
    if !descriptor.ancillary && extras(data, descriptor.data_fields) { reasons.insert("Unknown object data field"); }
    match registry::validate_context(record, context) {
        Err(DecodeError::Unsupported(_)) => { reasons.insert("Unsupported authored record context"); },
        Err(DecodeError::Invalid(reason) | DecodeError::Io(reason)) => return Err(reason),
        Err(DecodeError::MemoryBudgetExceeded | DecodeError::Uncovered) => return Err(crate::MEMORY_BUDGET_EXCEEDED.into()),
        Ok(()) => {},
    }
    Ok(match descriptor.kind {
        RecordKind::Composition => Shape::Composition { result: endpoint(required(data, "result")?, &["color"], reasons)? },
        RecordKind::Stack => Shape::Stack { entries: data.get("entries").map_or(Ok(Vec::new()), |v| array(v)?.iter().map(reference).collect())? },
        RecordKind::Occurrence => {
            let content = object(required(data, "content")?)?;
            let alternatives: &[&str] = &["paint", "stack", "effect", "selection", "object"];
            let recognized: Vec<_> = alternatives.iter().copied().filter(|key| content.contains_key(*key)).collect();
            if content.is_empty() || recognized.len() > 1 { return Err("Invalid occurrence content".into()); }
            if extras(content, alternatives) { reasons.insert("Unknown occurrence content"); }
            let content = match recognized.first().copied() {
                Some("paint") => Some(Content::Paint(reference(&content["paint"])?)),
                Some("stack") => Some(Content::Group(reference(&content["stack"])?)),
                Some("effect") => Some(Content::Effect(reference(&content["effect"])?)),
                Some("selection") => Some(Content::Selection(reference(&content["selection"])?)),
                Some("object") => Some(Content::Objects(reference(&content["object"])?)),
                _ => None,
            };
            if let Some(offset) = data.get("offset") { integer_offset(offset)?; }
            if let Some(mask) = data.get("mask") {
                let mask = object(mask)?;
                if extras(mask, &["source", "enabled", "linked", "inverted", "offset"]) { reasons.insert("Unknown mask data field"); }
                if let Some(offset) = mask.get("offset") { integer_offset(offset)?; }
            }
            let mask = data.get("mask").map(|m| reference(required(object(m)?, "source")?)).transpose()?;
            match content { Some(content) => Shape::Occurrence { content, mask }, None => unknown() }
        },
        RecordKind::PaintSource => Shape::Paint { image: data.get("base").map(|base| reference(required(object(base)?, "image")?)).transpose()? },
        RecordKind::Image => Shape::Image,
        RecordKind::ImageObject => Shape::ImageObject { image: reference(required(data, "image")?)? },
        RecordKind::VectorObject => Shape::VectorObject { fallback: data.get("fallback").map(|fallback| reference(required(object(fallback)?, "image")?)).transpose()? },
        RecordKind::CoverageSource => Shape::Coverage,
        RecordKind::Effect => Shape::Effect,
        RecordKind::Selection => Shape::Selection,
        RecordKind::Guides => Shape::Guides,
        RecordKind::Output => Shape::Output { composition: endpoint(required(data, "source")?, &["color"], reasons)? },
        RecordKind::ImportReport => Shape::ImportReport { composition: reference(required(data, "composition")?)?, references: refs.to_vec() },
        RecordKind::ImportNote => Shape::ImportNote { occurrence: reference(required(data, "occurrence")?)?, references: refs.to_vec() },
        _ => unreachable!(),
    })
}
fn integer_offset(value: &Value) -> Result<(), String> {
    let pair = array(value)?;
    if pair.len() != 2 { return Err("Expected an integer offset pair".into()); }
    for value in pair { decimal_i64(value)?; }
    Ok(())
}
pub fn decimal_i64(value: &Value) -> Result<i64, String> {
    let value = string(value)?;
    let digits = value.strip_prefix('-').unwrap_or(value);
    if digits.is_empty() || digits.len() > 19 || digits.len() > 1 && digits.starts_with('0')
        || value == "-0" || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Noncanonical signed decimal integer".into());
    }
    value.parse().map_err(|_| "Signed decimal integer overflow".into())
}
pub(crate) fn known_resource(name: &str) -> bool { registry::descriptor(name).is_some_and(|record| record.role == RecordRole::Resource) }
pub(crate) fn resource_supported(record: &Value) -> Result<bool, String> {
    let fields = object(record)?;
    let data = object(required(fields, "data")?)?;
    let encoding = string(required(fields, "encoding")?)?;
    let name = kind(record)?;
    let compressed = super::resources::WRAPPERS.contains(&encoding);
    if compressed { decimal_u64(required(data, "decoded_bytes")?)?; }
    else if matches!(encoding, "raw" | "utf8" | "capy.rgb-f32/1" | "capy.lz4-tile/1" | "capy.deflate-tile/1" | "capy.lz4-coverage/1" | "capy.vector-records/1") && data.contains_key("decoded_bytes") {
        return Err("Decoded length on an unwrapped resource".into());
    }
    let Some(descriptor) = registry::descriptor(name).filter(|record| record.role == RecordRole::Resource) else { return Ok(false); };
    let encoding_supported = match descriptor.kind {
        RecordKind::RasterTile => matches!(encoding, "capy.lz4-tile/1" | "capy.deflate-tile/1"),
        RecordKind::SelectionCoverage => encoding == "capy.lz4-coverage/1",
        RecordKind::VectorItems => compressed || encoding == "capy.vector-records/1",
        RecordKind::TextStory | RecordKind::TextResult => compressed || encoding == "raw",
        RecordKind::Icc => compressed || encoding == "raw",
        RecordKind::Wgsl => compressed || encoding == "utf8",
        RecordKind::PhotoMetadata => compressed || encoding == "raw",
        RecordKind::Lut3d => compressed || encoding == "capy.rgb-f32/1",
        _ => unreachable!(),
    };
    let mut values_supported = true;
    let enums: &[(&str, &[&str])] = match descriptor.kind {
        RecordKind::RasterTile => &[("channels", &["coverage", "gray", "gray_alpha", "rgb", "rgba", "cmyk"]),
            ("depth", &["u8", "u16", "f16", "f32"]), ("transfer", &["linear", "profile"]), ("alpha", &["none", "straight"])],
        RecordKind::SelectionCoverage => &[("depth", &["u4", "u8"])],
        RecordKind::PhotoMetadata => &[("kind", &["exif", "xmp", "iptc"])],
        _ => &[],
    };
    for (key, options) in enums { if let Some(value) = data.get(*key) { values_supported &= options.contains(&string(value)?); } }
    Ok(values_supported && encoding_supported && !extras(fields, &["id", "type", "data", "encoding", "location", "bytes", "crc32"]) && !extras(data, descriptor.data_fields))
}
pub(crate) fn resource(record: Value, id: PortableId, directory: &Directory, members: &BTreeMap<&str, (usize, &Member)>) -> Result<ResourceRecord, String> {
    let fields = object(&record)?;
    kind(&record)?; object(required(fields, "data")?)?; string(required(fields, "encoding")?)?;
    let bytes = decimal_u64(required(fields, "bytes")?)?;
    let crc32 = checksum(required(fields, "crc32")?)?;
    let location = object(required(fields, "location")?)?;
    if location.contains_key("member") && location.contains_key("pack") || location.is_empty() { return Err("Invalid resource location".into()); }
    let range = if let Some(value) = location.get("member") {
        let name = string(value)?;
        if name != format!("data/{id}") { return Err("Invalid standalone resource member".into()); }
        let (member, stored) = *members.get(name).ok_or("Missing resource member")?;
        if stored.length != bytes || stored.crc32 != crc32 { return Err("Resource member length or checksum mismatch".into()); }
        Some(ResourceRange { member, offset: stored.offset, length: bytes })
    } else if let Some(value) = location.get("pack") {
        let name = string(value)?;
        if !pack_name(name) { return Err("Invalid resource pack name".into()); }
        let (member, stored) = *members.get(name).ok_or("Missing resource pack")?;
        let offset = decimal_u64(required(location, "offset")?)?;
        let end = offset.checked_add(bytes).ok_or("Resource range overflow")?;
        if end > stored.length { return Err("Resource range exceeds pack".into()); }
        Some(ResourceRange { member, offset: stored.offset.checked_add(offset).ok_or("Resource offset overflow")?, length: bytes })
    } else { None };
    if let Some(range) = range { range.offset.checked_add(range.length).filter(|end| *end <= directory.length).ok_or("Resource outside archive")?; }
    Ok(ResourceRecord { value: record, bytes, crc32, range })
}
pub(crate) fn overlaps(resources: &BTreeMap<PortableId, ResourceRecord>) -> Result<(), String> {
    let mut ranges: Vec<_> = resources.values().filter_map(|r| r.range.map(|range| (range, r))).collect();
    ranges.sort_by_key(|(r, _)| (r.member, r.offset, r.length));
    let mut previous: Option<(ResourceRange, &ResourceRecord)> = None;
    for (range, record) in ranges {
        if let Some((before, other)) = previous.filter(|(before, _)| before.member == range.member) {
            if before.offset == range.offset && before.length == range.length {
                let identity_field = |key: &&String| key.as_str() != "id" && key.as_str() != "location";
                if !record.value.as_object().unwrap().iter().filter(|(key, _)| identity_field(key))
                    .eq(other.value.as_object().unwrap().iter().filter(|(key, _)| identity_field(key))) {
                    return Err("Conflicting aliased resource descriptors".into());
                }
                continue;
            }
            if range.length != 0 && before.length != 0 && range.offset < before.offset + before.length { return Err("Overlapping resource ranges".into()); }
            if range.length == 0 && range.offset < before.offset + before.length { continue; }
        }
        previous = Some((range, record));
    }
    Ok(())
}

impl Manifest {
    pub fn parse(bytes: &[u8], directory: &Directory, limits: ManifestLimits) -> DecodeResult<ManifestRead> {
        let value = parse_json(bytes, limits.metadata_bytes)?;
        Self::from_value(value,Some(directory),limits,RecordContext::Portable)
    }
    pub(crate) fn parse_private(bytes: &[u8], directory: &Directory, limits: ManifestLimits) -> DecodeResult<ManifestRead> {
        Self::from_value(parse_json(bytes, limits.metadata_bytes)?, Some(directory), limits, RecordContext::Private)
    }
    pub(crate) fn transfer(value:&Value,limits:ManifestLimits)->Result<ManifestRead,String> {
        if crate::json_len(value)>limits.metadata_bytes {return Err("Transfer metadata exceeds admission".into());}
        Self::from_value(value.clone(),None,limits,RecordContext::Private).map_err(String::from)
    }
    pub(crate) fn admit(value: &Value, limits: ManifestLimits) -> DecodeResult<()> {
        let fields = object(value)?;
        if array(required(fields,"objects")?)?.len() > limits.graph.objects
            || array(required(fields,"resources")?)?.len() > limits.resources {
            return Err(DecodeError::Unsupported("Manifest record limit exceeded".into()));
        }
        references(value, limits.traversal_nodes)?;
        Ok(())
    }
    fn from_value(value:Value,directory:Option<&Directory>,limits:ManifestLimits,context:RecordContext)->DecodeResult<ManifestRead> {
        let fields = object(&value)?;
        let format = string(required(fields, "format")?)?;
        let version = required(fields, "version")?.as_u64().filter(|v| *v <= u32::MAX as u64).ok_or("Invalid envelope version")?;
        if format != "capy.canvas" || version != 1 || extras(fields, &["format", "version", "document", "root", "objects", "resources", "outputs", "default_output", "metadata"]) {
            return Ok(ManifestRead::UnsupportedEnvelope(value));
        }
        if let Some(directory)=directory {namespace(directory)?;}
        let members = directory.into_iter().flat_map(|d|d.members.iter()).enumerate().map(|(i, m)| (m.name.as_str(), (i, m))).collect();
        match Self::admit(&value, limits) {
            Err(DecodeError::Unsupported(reason)) => return Ok(ManifestRead::Limited {value,reason}),
            result => result?,
        }
        let all_refs = references(&value, limits.traversal_nodes)?;
        let document = identity(required(fields, "document")?)?;
        let root = reference(required(fields, "root")?)?;
        let outputs = array(required(fields, "outputs")?)?.iter().map(reference).collect::<Result<Vec<_>, _>>()?;
        let default_output = fields.get("default_output").map(reference).transpose()?;
        let Value::Object(mut fields) = value else { unreachable!() };
        let metadata = fields.remove("metadata");
        let mut reasons = BTreeSet::new();
        if let Some(metadata) = &metadata {
            let fields = object(metadata)?;
            if extras(fields, &["exif", "xmp", "iptc"]) { reasons.insert("Unknown photo metadata binding"); }
            for key in ["exif", "xmp", "iptc"] { if let Some(value) = fields.get(key) { reference(value)?; } }
        }
        let mut objects = BTreeMap::new();
        let mut resources = BTreeMap::new();
        let mut identities = BTreeSet::from([document]);
        let Value::Array(records) = fields.remove("objects").unwrap() else { unreachable!() };
        for record in records {
            let id = identity(required(object(&record)?, "id")?)?;
            if !identities.insert(id) { return Err("Duplicate package identity".into()); }
            objects.insert(id, record);
        }
        let Value::Array(records) = fields.remove("resources").unwrap() else { unreachable!() };
        for record in records {
            let id = identity(required(object(&record)?, "id")?)?;
            if !identities.insert(id) { return Err("Duplicate package identity".into()); }
            let entry=if let Some(directory)=directory {resource(record,id,directory,&members)?} else {
                let fields=object(&record)?;kind(&record)?;object(required(fields,"data")?)?;string(required(fields,"encoding")?)?;
                let bytes=decimal_u64(required(fields,"bytes")?)?;let crc32=checksum(required(fields,"crc32")?)?;
                let location=object(required(fields,"location")?)?;
                if location.len()!=1||string(required(location,"member")?)?!=format!("data/{id}"){return Err("Invalid transfer resource location".into());}
                ResourceRecord {value:record,bytes,crc32,range:None}
            };
            resources.insert(id,entry);
        }
        if all_refs.iter().any(|id| *id == document || !identities.contains(id)) { return Err("Dangling package reference".into()); }
        let mut graph = GraphShape { outputs: outputs.clone(), default_output, resources: resources.keys().copied().collect(), ..Default::default() };
        let mut required_resources = BTreeSet::new();
        let mut ancillary_resources = BTreeSet::new();
        let mut slot_resources = BTreeSet::new();
        for (id, record) in &objects {
            let refs = references(record, limits.traversal_nodes)?;
            let shape = shape(record, &refs, context, &mut reasons)?;
            let ancillary = shape.ancillary();
            let slotted = match (&shape, record["data"].get("slots")) {
                (Shape::VectorObject { .. }, Some(slots)) => references(slots, limits.traversal_nodes)?,
                _ => Vec::new(),
            };
            let targets = if ancillary { &mut ancillary_resources } else { &mut required_resources };
            targets.extend(refs.iter().filter(|id| resources.contains_key(id) && !slotted.contains(id)).copied());
            slot_resources.extend(slotted.into_iter().filter(|id| resources.contains_key(id)));
            graph.objects.insert(*id, shape);
        }
        if let Some(metadata) = &metadata {
            for target in references(metadata, limits.traversal_nodes)? {
                if !resources.contains_key(&target) { return Err("Photo metadata must reference resources".into()); }
                required_resources.insert(target);
            }
        }
        for roots in [&mut required_resources, &mut ancillary_resources] {
            let mut pending: Vec<_> = roots.iter().copied().collect();
            while let Some(id) = pending.pop() {
                for target in references(&resources[&id].value, limits.traversal_nodes)? {
                    if resources.contains_key(&target) && roots.insert(target) { pending.push(target); }
                }
            }
        }
        let ancillary_record = |id: &PortableId| graph.objects.get(id).is_some_and(Shape::ancillary);
        let required_records = objects.iter().filter(|(id, _)| !ancillary_record(id)).map(|(_, record)| record)
            .chain(resources.iter().filter(|(id, _)| required_resources.contains(id) || !ancillary_resources.contains(id)).map(|(_, record)| &record.value))
            .chain(metadata.iter());
        for record in required_records {
            if references(record, limits.traversal_nodes)?.iter().any(ancillary_record) { return Err("Required data references an ancillary record".into()); }
        }
        for (id, record) in &resources {
            let location = object(required(object(&record.value)?, "location")?)?;
            let location_supported = (directory.is_none() || record.range.is_some()) && !extras(location, if location.contains_key("member") { &["member"] } else { &["pack", "offset"] });
            if !location_supported { reasons.insert("Unknown resource location"); }
            if !resource_supported(&record.value)? && (required_resources.contains(id) || !ancillary_resources.contains(id) && !slot_resources.contains(id)) { reasons.insert("Unknown required resource"); }
        }
        for member in directory.into_iter().flat_map(|d|d.members.iter()) {
            if data_name(&member.name) {
                let id: PortableId = member.name[5..].parse().unwrap();
                if !resources.contains_key(&id) { return Err("Unindexed standalone resource member".into()); }
            }
        }
        overlaps(&resources)?;
        match graph.validate(root, limits.graph) {
            Ok(Support::Preserved(graph_reasons)) => reasons.extend(graph_reasons),
            Err(crate::authored::GraphError::Unsupported(reason)) => { reasons.insert(reason); },
            Err(crate::authored::GraphError::Invalid(reason)) => return Err(reason.into()),
            Ok(Support::Editable) => {},
        }
        let support = if reasons.is_empty() { Support::Editable } else { Support::Preserved(reasons) };
        Ok(ManifestRead::Known(Self { document, root, objects, resources, outputs, default_output, metadata, support }))
    }
}

#[cfg(test)]
mod tests;
