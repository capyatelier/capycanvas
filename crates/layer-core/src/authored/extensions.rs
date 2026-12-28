use super::PortableId;
#[cfg(test)]
use crate::package::RangeState;
use crate::package::{ByteRange, ImmutableBacking, MAX_RANGE_BYTES, manifest::Manifest, references, values::{DecodeError,DecodeResult}};
use serde_json::{Map, Value, json};
use std::{collections::{BTreeMap, BTreeSet}, fmt, sync::{Arc, atomic::{AtomicBool, Ordering}}};

const REFERENCE_NODES: usize = 4_194_304;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extensions {
    pub records: BTreeMap<PortableId, Value>,
    pub resources: BTreeMap<PortableId, Arc<OpaqueResource>>,
}
#[derive(Clone)]
pub struct OpaqueResource {
    pub id: PortableId,
    pub kind: Arc<str>,
    pub data: Value,
    pub encoding: Arc<str>,
    pub extra_fields: Map<String, Value>,
    pub backing: ImmutableBacking,
    pub offset: u64,
    pub length: u64,
    pub crc32: u32,
}
impl PartialEq for OpaqueResource {
    fn eq(&self,other:&Self)->bool {
        self.id==other.id && self.kind==other.kind && self.data==other.data && self.encoding==other.encoding
            && self.extra_fields==other.extra_fields && self.backing.identity()==other.backing.identity()
            && self.offset==other.offset && self.length==other.length && self.crc32==other.crc32
    }
}
impl fmt::Debug for OpaqueResource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpaqueResource").field("id", &self.id).field("kind", &self.kind)
            .field("encoding", &self.encoding).field("owner", &self.backing.identity())
            .field("offset", &self.offset).field("length", &self.length).field("crc32", &self.crc32).finish()
    }
}
fn check(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Relaxed) { Err("Package operation cancelled".into()) } else { Ok(()) }
}
impl OpaqueResource {
    pub(crate) fn alias(&self, id: PortableId) -> Arc<Self> { Arc::new(Self { id, ..self.clone() }) }
    pub fn same_content(&self, other: &Self) -> bool {
        self.id == other.id && self.kind == other.kind && self.data == other.data
            && self.encoding == other.encoding && self.extra_fields == other.extra_fields
            && self.length == other.length && self.crc32 == other.crc32
    }
    pub(crate) fn memory_slice(&self) -> Option<&[u8]> {
        let start = usize::try_from(self.offset).ok()?;
        let end = start.checked_add(usize::try_from(self.length).ok()?)?;
        self.backing.memory_bytes()?.get(start..end)
    }
    pub(crate) fn same_stored_bytes(&self, other: &Self) -> bool {
        self.same_content(other)
            && ((self.backing.identity() == other.backing.identity() && self.offset == other.offset)
                || matches!((self.memory_slice(), other.memory_slice()), (Some(a), Some(b)) if a == b))
    }
    pub(crate) fn from_record(id: PortableId, record: &Value, backing: ImmutableBacking, offset: u64, length: u64, crc32: u32) -> Result<Self, String> {
        let fields = record.as_object().ok_or("Invalid opaque resource record")?;
        let kind = fields.get("type").and_then(Value::as_str).ok_or("Missing opaque resource type")?;
        let encoding = fields.get("encoding").and_then(Value::as_str).ok_or("Missing opaque resource encoding")?;
        let data = fields.get("data").ok_or("Missing opaque resource descriptor")?.clone();
        let extra_fields = fields.iter().filter(|(key, _)| !["id", "type", "data", "encoding", "location", "bytes", "crc32"].contains(&key.as_str()))
            .map(|(key, value)| (key.clone(), value.clone())).collect();
        Ok(Self { id, kind: kind.into(), data, encoding: encoding.into(), extra_fields, backing, offset, length, crc32 })
    }
    pub fn record(&self, location: Value) -> Value {
        let mut fields = self.extra_fields.clone();
        for (key, value) in [("id", json!(self.id)), ("type", json!(self.kind)), ("data", self.data.clone()),
            ("encoding", json!(self.encoding)), ("location", location), ("bytes", self.length.to_string().into()),
            ("crc32", format!("{:08x}", self.crc32).into())] { fields.insert(key.into(), value); }
        Value::Object(fields)
    }
    pub fn read_chunk(&self, offset: u64, length: usize, cancelled: &AtomicBool) -> DecodeResult<ByteRange> {
        check(cancelled)?;
        if offset.checked_add(length as u64).is_none_or(|end| end > self.length) { return Err("Opaque resource read exceeds range".into()); }
        let absolute = self.offset.checked_add(offset).ok_or("Opaque resource offset overflow")?;
        let bytes=self.backing.read_on_worker(absolute,length).map_err(DecodeError::Io)?;
        check(cancelled)?;
        Ok(bytes)
    }
    pub async fn read_chunk_async(&self,offset:u64,length:usize,cancelled:&AtomicBool)->DecodeResult<ByteRange> {
        check(cancelled)?;
        if offset.checked_add(length as u64).is_none_or(|end|end>self.length) {return Err("Opaque resource read exceeds range".into());}
        let absolute=self.offset.checked_add(offset).ok_or("Opaque resource offset overflow")?;
        let bytes=self.backing.wait(absolute,length).await.map_err(DecodeError::Io)?;check(cancelled)?;Ok(bytes)
    }
    pub fn verify(&self, cancelled: &AtomicBool) -> DecodeResult<()> {
        check(cancelled)?;
        self.offset.checked_add(self.length).filter(|end| *end <= self.backing.byte_len()).ok_or("Opaque resource exceeds backing")?;
        if self.length == 0 { self.read_chunk(0, 0, cancelled)?; }
        let mut offset = 0;
        let mut checksum = crc32fast::Hasher::new();
        while offset < self.length {
            let length = (self.length - offset).min(MAX_RANGE_BYTES as u64) as usize;
            checksum.update(&self.read_chunk(offset, length, cancelled)?);
            offset += length as u64;
        }
        if checksum.finalize() != self.crc32 { return Err(self.backing.fail("Opaque resource checksum failed".into()).into()); }
        check(cancelled).map_err(DecodeError::from)
    }
    pub async fn verify_async(&self,cancelled:&AtomicBool)->DecodeResult<()> {
        let mut offset=0;let mut checksum=crc32fast::Hasher::new();
        loop {
            let length=(self.length-offset).min(MAX_RANGE_BYTES as u64) as usize;
            checksum.update(&self.read_chunk_async(offset,length,cancelled).await?);offset+=length as u64;
            if offset==self.length {break;}
        }
        if checksum.finalize()!=self.crc32 {return Err(self.backing.fail("Opaque resource checksum failed".into()).into());}Ok(())
    }
    fn references(&self) -> Result<Vec<PortableId>, String> {
        let mut result = references(&self.data, REFERENCE_NODES)?;
        for value in self.extra_fields.values() { result.extend(references(value, REFERENCE_NODES)?); }
        if result.len() > REFERENCE_NODES { return Err("Opaque resource references exceed limit".into()); }
        Ok(result)
    }
}
impl Extensions {
    pub fn load(manifest: &Manifest, backing: &ImmutableBacking, cancelled: &AtomicBool) -> DecodeResult<Self> {
        let result=Self::locations(manifest,backing,cancelled)?;
        for resource in result.resources.values() {resource.verify(cancelled)?;}Ok(result)
    }
    pub async fn load_async(manifest:&Manifest,backing:&ImmutableBacking,cancelled:&AtomicBool)->DecodeResult<Self> {
        let result=Self::locations(manifest,backing,cancelled)?;
        for resource in result.resources.values() {resource.verify_async(cancelled).await?;}Ok(result)
    }
    fn locations(manifest:&Manifest,backing:&ImmutableBacking,cancelled:&AtomicBool)->DecodeResult<Self> {
        check(cancelled)?;
        let records: BTreeMap<_, _> = manifest.objects.iter()
            .filter(|(_, record)| record["ancillary"] == true && !record["type"].as_str().is_some_and(crate::package::manifest::known_object))
            .map(|(id, record)| (*id, record.clone())).collect();
        let mut needed = BTreeSet::new();
        let mut pending = Vec::new();
        for record in records.values() {
            for id in references(record, REFERENCE_NODES)? {
                if manifest.resources.contains_key(&id) && needed.insert(id) { pending.push(id); }
            }
        }
        while let Some(id) = pending.pop() {
            check(cancelled)?;
            for target in references(&manifest.resources[&id].value, REFERENCE_NODES)? {
                if manifest.resources.contains_key(&target) && needed.insert(target) { pending.push(target); }
            }
        }
        let mut resources = BTreeMap::new();
        for id in needed {
            check(cancelled)?;
            let record = &manifest.resources[&id];
            let range = record.range.ok_or("Unknown ancillary resource location")?;
            let resource = Arc::new(OpaqueResource::from_record(id, &record.value, backing.clone(), range.offset, record.bytes, record.crc32)?);
            resources.insert(id, resource);
        }
        check(cancelled)?;
        Ok(Self { records, resources })
    }
    pub fn edited_retained(&self, live_object_ids: &BTreeSet<PortableId>) -> Result<(Vec<Value>, Vec<Arc<OpaqueResource>>), String> {
        let mut records = Vec::new();
        let mut resources = BTreeSet::new();
        for record in self.records.values().filter(|record| record["copy_safe"] == true) {
            let mut closure = BTreeSet::new();
            let mut pending = references(record, REFERENCE_NODES)?;
            let mut resolves = true;
            while let Some(id) = pending.pop() {
                if live_object_ids.contains(&id) { continue; }
                let Some(resource) = self.resources.get(&id) else { resolves = false; break; };
                if closure.insert(id) { pending.extend(resource.references()?); }
            }
            if resolves { records.push(record.clone()); resources.extend(closure); }
        }
        Ok((records, resources.into_iter().map(|id| self.resources[&id].clone()).collect()))
    }
}

#[cfg(test)]
mod tests;
