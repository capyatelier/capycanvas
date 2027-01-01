#[cfg(test)]
use super::RangeState;
use super::{ImmutableBacking, MAX_RANGE_BYTES, manifest::{Manifest, decimal_u64}, values::{self, DecodeError, DecodeResult}};
use super::RASTER_TILE_SIZE as TILE_SIZE;
use crate::{authored::{OpaqueResource, PortableId, Resource, ResourceEncoding, EncodedBytes, EncodedIntegrity, vector::{Slot, VectorChunk, VectorObject}}, color::{PixelDescriptor, SampleType, TransferEncoding, AlphaAssociation, ColorProfile}, raster::{TileBlob}, Lut3d};
use serde_json::{Value, json};
use std::{collections::{BTreeMap, BTreeSet, HashSet}, sync::{Arc, atomic::{AtomicBool, Ordering}}};

pub(crate) enum VectorFault { Content(String), Picture(String), Package(DecodeError) }
impl VectorFault {
    pub(crate) fn from_content(err: DecodeError) -> Self {
        match err { DecodeError::Invalid(m) => Self::Content(m), DecodeError::Unsupported(m) => Self::Picture(m), other => Self::Package(other) }
    }
    pub(crate) fn from_check(err: crate::authored::text::CheckError) -> Self {
        if err.outcome == crate::authored::text::CheckOutcome::Invalid { Self::Content(err.message.into()) } else { Self::Picture(err.message.into()) }
    }
    pub(crate) fn into_decode_error(self) -> DecodeError {
        match self { Self::Content(m) => DecodeError::Invalid(m), Self::Picture(m) => DecodeError::Unsupported(m), Self::Package(e) => e }
    }
}

pub(crate) const WRAPPERS: [&str; 2] = ["capy.lz4-bytes/1", "capy.deflate-bytes/1"];
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResourcePlan {
    Deferred,
    Load { decoded_limit: usize, stored_limit: u64 },
    Opaque,
}
enum TextAdmission { Load { stored_limit: u64 }, OverLimit, Unsupported }
fn text_admission(record: &Value, limit: usize) -> DecodeResult<TextAdmission> {
    if !super::manifest::resource_supported(record)? { return Ok(TextAdmission::Unsupported); }
    let encoding = record["encoding"].as_str().ok_or("Missing resource encoding")?;
    let wrapped = WRAPPERS.contains(&encoding);
    if !wrapped && encoding != "raw" { return Ok(TextAdmission::Unsupported); }
    let encoded = decimal_u64(&record["bytes"])?;
    let decoded = if wrapped { decimal_u64(&record["data"]["decoded_bytes"])? } else { encoded };
    let stored_limit = if wrapped { crate::authored::text::max_compressed_text_bytes(decoded) } else { decoded };
    if decoded > limit as u64 || encoded > stored_limit { return Ok(TextAdmission::OverLimit); }
    Ok(TextAdmission::Load { stored_limit })
}
pub(crate) fn resource_plan(record: &Value) -> DecodeResult<ResourcePlan> {
    let kind = record["type"].as_str().unwrap_or("");
    if matches!(kind, "capy.text-story/1" | "capy.text-result/1") {
        let limit = if kind == "capy.text-story/1" { crate::authored::text::MAX_STORY_BYTES } else { crate::authored::text::MAX_RESULT_BYTES };
        return Ok(match text_admission(record, limit)? {
            TextAdmission::Load { stored_limit, .. } => ResourcePlan::Load { decoded_limit: limit, stored_limit },
            TextAdmission::OverLimit | TextAdmission::Unsupported => ResourcePlan::Opaque,
        });
    }
    if !super::manifest::resource_supported(record)? { return Ok(ResourcePlan::Deferred); }
    let limit = match kind {
        "capy.icc/1" => crate::color::source::MAX_PROFILE_BYTES,
        "capy.wgsl/1" => 4 * 1024 * 1024,
        "capy.lut3d/1" => (Lut3d::MAX_SIZE as usize).pow(3) * 12,
        "capy.vector-items/1" => super::vector_records::MAX_CHUNK_BYTES,
        "capy.photo-metadata/1" => crate::PhotoMetadata::MAX_BYTES,
        "capy.selection-coverage/1" => 65536,
        "capy.raster-tile/1" => parse_descriptor(&record["data"])?.byte_len([TILE_SIZE; 2]).ok_or("Invalid tile descriptor")?,
        _ => return Ok(ResourcePlan::Deferred),
    };
    let encoded = decimal_u64(&record["bytes"])?;
    let decoded = if WRAPPERS.contains(&record["encoding"].as_str().unwrap_or("")) { decimal_u64(&record["data"]["decoded_bytes"])? } else { encoded };
    let tile_or_coverage = matches!(kind, "capy.raster-tile/1" | "capy.selection-coverage/1");
    if !tile_or_coverage && decoded > limit as u64 { return Err(DecodeError::Unsupported("Resource exceeds decoded size admission".into())); }
    let stored_limit = lz4_flex::block::get_maximum_output_size(limit) as u64;
    if encoded > stored_limit { return Err(DecodeError::Unsupported("Resource exceeds encoded size bound".into())); }
    Ok(ResourcePlan::Load { decoded_limit: limit, stored_limit })
}
pub fn reference(id: PortableId) -> Value { json!({"ref":id}) }
pub fn reference_id(value: &Value) -> DecodeResult<PortableId> {
    values::string(values::required(values::object(value, &["ref"])?, "ref")?)?.parse().map_err(DecodeError::from)
}
fn compress(bytes: &[u8], raw: impl FnOnce() -> Arc<[u8]>) -> EncodedBytes {
    let compressed = lz4_flex::block::compress(bytes);
    if compressed.len() < bytes.len() { EncodedBytes { encoding: ResourceEncoding::Lz4, bytes: compressed.into() } }
    else { EncodedBytes { encoding: ResourceEncoding::Raw, bytes: raw() } }
}

#[cfg(test)]
std::thread_local! {pub(crate) static DESCRIBED_TILES: std::cell::Cell<u64> = const {std::cell::Cell::new(0)};}
#[derive(Clone, Debug)]
pub enum Payload { Tile(Arc<TileBlob>), Bytes(Resource<[u8]>), Code(Resource<str>), Encoded(Resource<[u8]>), Opaque(Arc<crate::authored::OpaqueResource>) }
impl Payload {
    pub fn id(&self) -> PortableId { match self { Self::Tile(tile) => tile.resource_id(), Self::Bytes(bytes) | Self::Encoded(bytes) => bytes.id(), Self::Code(code) => code.id(), Self::Opaque(resource) => resource.id } }
    pub fn same_owner(&self, other: &Self) -> bool { match (self, other) {
        (Self::Tile(a),Self::Tile(b)) => Arc::ptr_eq(&a.compressed,&b.compressed), (Self::Bytes(a),Self::Bytes(b)) | (Self::Encoded(a),Self::Encoded(b)) => a.same_owner(b),
        (Self::Code(a),Self::Code(b)) => a.same_owner(b), (Self::Opaque(a),Self::Opaque(b)) => Arc::ptr_eq(a,b), _ => false,
    } }
    pub(crate) fn reconcile(&self, incoming: &Self, transfer: bool) -> Result<bool, &'static str> {
        fn matches_default_encoding(raw: &[u8], enc: &EncodedBytes) -> bool {
            if enc.encoding == ResourceEncoding::Deflate { return false; }
            let default = compress(raw, || Arc::from(raw));
            default.encoding == enc.encoding && default.bytes == enc.bytes
        }
        fn encoded_compatible(raw: &[u8], before: Option<&EncodedBytes>, after: Option<&EncodedBytes>, error: &'static str) -> Result<bool, &'static str> {
            match (before, after) {
                (Some(before), Some(after)) if before.encoding != after.encoding || before.bytes != after.bytes => Err(error),
                (None, Some(after)) => if matches_default_encoding(raw, after) { Ok(true) } else { Err(error) },
                (Some(before), None) => if matches_default_encoding(raw, before) { Ok(false) } else { Err(error) },
                _ => Ok(false),
            }
        }
        if self.same_owner(incoming) { return Ok(false); }
        match (self, incoming) {
            (Self::Tile(before), Self::Tile(after)) => {
                if !before.same_content(after) { return Err("tile contents differ"); }
                Ok(before.compressed.needs_preparation() && !after.compressed.needs_preparation())
            }
            (Self::Bytes(before), Self::Bytes(after)) => {
                if before.as_ref() != after.as_ref() { return Err("resource bytes differ"); }
                encoded_compatible(before, before.encoded_if_ready(), after.encoded_if_ready(), "encoded resource bytes differ")
            }
            (Self::Code(before), Self::Code(after)) => {
                if before.as_ref() != after.as_ref() { return Err("shader bytes differ"); }
                encoded_compatible(before.as_bytes(), before.encoded_if_ready(), after.encoded_if_ready(), "encoded shader bytes differ")
            }
            (Self::Encoded(before), Self::Encoded(after)) => {
                if transfer {
                    if before.is_empty() { return Ok(!after.is_empty()); }
                    if after.is_empty() { return Ok(false); }
                }
                if before.as_ref() != after.as_ref() { return Err("encoded bytes differ"); }
                Ok(false)
            }
            (Self::Opaque(before), Self::Opaque(after)) => {
                if !before.same_content(after) { return Err("opaque resource differs"); }
                Ok(false)
            }
            _ => Err("payload kind differs"),
        }
    }
    pub(crate) fn weak_owner(&self)->std::sync::Weak<dyn Send+Sync> {
        match self {
            Self::Tile(tile)=>{let owner:Arc<dyn Send+Sync>=tile.compressed.clone();Arc::downgrade(&owner)},
            Self::Bytes(value)|Self::Encoded(value)=>value.weak_owner(),Self::Code(value)=>value.weak_owner(),
            Self::Opaque(value)=>{let owner:Arc<dyn Send+Sync>=value.clone();Arc::downgrade(&owner)},
        }
    }
    pub(crate) fn prepared(&self, cancelled:&AtomicBool) -> Result<(ResourceEncoding,EncodedIntegrity),String> {
        match self {
            Self::Opaque(_)=>Err("Range resources use bounded reads".into()),
            Self::Tile(tile)=>Ok((ResourceEncoding::Raw,tile.compressed.integrity(cancelled)?)),
            Self::Encoded(bytes)=>Ok((ResourceEncoding::Raw,bytes.encoded_integrity(cancelled,||Ok(bytes.storage().clone()))?)),
            Self::Bytes(bytes)=>{
                let encoded=bytes.encoded(|data|compress(data,||bytes.storage().clone()));
                Ok((encoded.encoding,bytes.encoded_integrity(cancelled,||Ok(encoded.bytes.clone()))?))
            },
            Self::Code(code)=>{
                let encoded=code.encoded(|data|compress(data.as_bytes(),||Arc::from(data.as_bytes())));
                Ok((encoded.encoding,code.encoded_integrity(cancelled,||Ok(encoded.bytes.clone()))?))
            },
        }
    }
    fn digest(&self,cancelled:&AtomicBool)->Result<[u8;32],String> {
        match self {
            Self::Opaque(_)=>Err("Range resources use bounded reads".into()),
            Self::Tile(tile)=>tile.compressed.digest(cancelled),
            Self::Bytes(bytes)|Self::Encoded(bytes)=>bytes.encoded_digest(cancelled,||Ok(self.encoded()?.bytes)),
            Self::Code(code)=>code.encoded_digest(cancelled,||Ok(self.encoded()?.bytes)),
        }
    }
    pub fn encoded(&self) -> Result<EncodedBytes, String> { Ok(match self {
        Self::Opaque(_) => return Err("Range resources use bounded reads".into()),
        Self::Tile(tile) => {
            #[cfg(not(target_arch="wasm32"))]
            let bytes=tile.compressed_on_worker()?.into_arc();
            #[cfg(target_arch="wasm32")]
            let bytes=tile.memory_compressed()?.ok_or("Package input bytes were not supplied to the worker")?;
            EncodedBytes {encoding:ResourceEncoding::Raw,bytes}
        },
        Self::Encoded(bytes) => EncodedBytes { encoding:ResourceEncoding::Raw, bytes:bytes.storage().clone() },
        Self::Bytes(bytes) => bytes.encoded(|data| compress(data, || bytes.storage().clone())).clone(),
        Self::Code(code) => code.encoded(|data| compress(data.as_bytes(), || Arc::from(data.as_bytes()))).clone(),
    }) }
}
pub(crate) trait ResourceInput {
    async fn prepared(payload:&Payload,cancelled:&AtomicBool)->Result<(ResourceEncoding,EncodedIntegrity),String>;
    async fn encoded(payload:&Payload)->Result<super::ByteRange,String>;
    async fn digest(payload:&Payload,cancelled:&AtomicBool)->Result<[u8;32],String>;
    async fn opaque(resource:&OpaqueResource,offset:u64,length:usize,cancelled:&AtomicBool)->Result<super::ByteRange,String>;
}
pub(crate) struct ReadyResources;
pub(crate) struct LeasedResources;
impl ResourceInput for ReadyResources {
    async fn prepared(payload:&Payload,cancelled:&AtomicBool)->Result<(ResourceEncoding,EncodedIntegrity),String> {payload.prepared(cancelled)}
    async fn encoded(payload:&Payload)->Result<super::ByteRange,String> {let bytes=payload.encoded()?.bytes;let length=bytes.len();super::ByteRange::new(bytes,0..length).map_err(str::to_string)}
    async fn digest(payload:&Payload,cancelled:&AtomicBool)->Result<[u8;32],String> {payload.digest(cancelled)}
    async fn opaque(resource:&OpaqueResource,offset:u64,length:usize,cancelled:&AtomicBool)->Result<super::ByteRange,String> {resource.read_chunk(offset,length,cancelled).map_err(|error|error.to_string())}
}
impl ResourceInput for LeasedResources {
    async fn prepared(payload:&Payload,cancelled:&AtomicBool)->Result<(ResourceEncoding,EncodedIntegrity),String> {
        if let Payload::Tile(tile)=payload && tile.compressed.needs_preparation() {tile.read_compressed().await?;}
        payload.prepared(cancelled)
    }
    async fn encoded(payload:&Payload)->Result<super::ByteRange,String> {
        match payload {Payload::Tile(tile)=>tile.read_compressed().await,_=>ReadyResources::encoded(payload).await}
    }
    async fn digest(payload:&Payload,cancelled:&AtomicBool)->Result<[u8;32],String> {
        match payload {Payload::Tile(tile)=>tile.compressed.digest_async(cancelled).await,_=>payload.digest(cancelled)}
    }
    async fn opaque(resource:&OpaqueResource,offset:u64,length:usize,cancelled:&AtomicBool)->Result<super::ByteRange,String> {resource.read_chunk_async(offset,length,cancelled).await.map_err(|error|error.to_string())}
}
#[derive(Clone, Debug)]
pub struct ResourceEntry { pub kind: &'static str, pub data: Value, pub raw_encoding: &'static str, pub payload: Payload }
impl ResourceEntry {
    pub(crate) fn raw(kind: &'static str, bytes: &Resource<[u8]>, data: Value) -> Self { Self { kind, data, raw_encoding: "raw", payload: Payload::Bytes(bytes.clone()) } }
    pub(crate) fn stored_record_bound(&self)->crate::JsonSize {
        let widest=u64::MAX.to_string();let id=self.payload.id();let tile=matches!(self.payload,Payload::Tile(_));
        let encoding=if tile || self.raw_encoding.len()>"capy.lz4-bytes/1".len() {self.raw_encoding}else {"capy.lz4-bytes/1"};
        let mut record=json!({"id":id,"type":self.kind,"data":self.data,"encoding":encoding,"bytes":widest,"crc32":"ffffffff",
            "location":{"pack":format!("packs/{id}.bin"),"offset":widest}});
        if !tile {record["decoded_bytes"]=widest.into();}
        crate::json_metrics(&record)
    }
    pub(crate) fn store_record(&self,cancelled:&AtomicBool)->Result<(Value,EncodedIntegrity),String> {
        let (encoded,integrity)=self.payload.prepared(cancelled)?;
        let mut data=self.data.clone();
        let encoding=match encoded {
            ResourceEncoding::Lz4 | ResourceEncoding::Deflate => {
                let length=match &self.payload {
                    Payload::Bytes(bytes)=>bytes.len(),Payload::Code(code)=>code.len(),
                    _=>return Err("Invalid resource compression owner".into()),
                };
                data.as_object_mut().ok_or("Invalid resource descriptor")?.insert("decoded_bytes".into(),length.to_string().into());
                if encoded==ResourceEncoding::Lz4 {"capy.lz4-bytes/1"} else {"capy.deflate-bytes/1"}
            }
            ResourceEncoding::Raw => self.raw_encoding,
        };
        Ok((json!({"id":self.payload.id(),"type":self.kind,"data":data,"encoding":encoding,
            "bytes":integrity.bytes.to_string(),"crc32":format!("{:08x}",integrity.crc32)}),integrity))
    }
}
#[derive(Clone, Debug, Default)]
pub struct ResourceInventory {
    pub entries: BTreeMap<PortableId, ResourceEntry>,
    pub(crate) stored: crate::JsonSize,
    pub(crate) transfer: bool,
    pub(crate) private: bool,
    pub(crate) metadata_only: bool,
    pub(crate) images: BTreeMap<PortableId, Value>,
    pub(crate) transfer_selections: BTreeMap<SelectionKey, Arc<crate::SelectionPixels>>,
    pub(crate) selection_chunks: BTreeMap<PortableId, (usize, crate::SelectionPixels)>,
    pub(crate) admission_vectors: BTreeMap<usize, Resource<[u8]>>,
    pub(crate) opaque: BTreeMap<PortableId, Arc<OpaqueResource>>,
}
impl ResourceInventory {
    pub(crate) fn for_transfer() -> Self { Self { transfer: true, private: true, ..Default::default() } }
    pub(crate) fn for_admission() -> Self { Self { transfer: true, private: true, metadata_only: true, ..Default::default() } }
    pub(crate) fn entry_compatible(&self, entry: &ResourceEntry) -> bool {
        let id = entry.payload.id();
        !self.images.contains_key(&id)
            && self.selection_chunks.get(&id).is_none_or(|(i, p)| Self::chunk_matches_entry(*i, p, entry))
            && self.entries.get(&id).is_none_or(|prev| prev.kind == entry.kind && prev.data == entry.data && prev.raw_encoding == entry.raw_encoding
                && match (&prev.payload, &entry.payload) {
                    (Payload::Tile(a), Payload::Tile(b)) => a.same_bytes(b, true),
                    (Payload::Opaque(a), Payload::Opaque(b)) => a.same_stored_bytes(b),
                    _ => prev.payload.reconcile(&entry.payload, self.transfer).is_ok(),
                })
    }
    pub(crate) fn selection_chunk_compatible(&self, id: PortableId, index: usize, pixels: &crate::SelectionPixels) -> bool {
        !self.images.contains_key(&id) && !self.opaque.contains_key(&id)
            && self.selection_chunks.get(&id).is_none_or(|(pi, p)| *pi == index && p.same_chunk_words(pixels, index)
                && ((p.transfer_chunks().is_none() && pixels.transfer_chunks().is_none()) || p.package_chunks().ok().zip(pixels.package_chunks().ok()).is_some_and(|(a, b)| a[index].as_ref() == b[index].as_ref())))
            && self.entries.get(&id).is_none_or(|e| Self::chunk_matches_entry(index, pixels, e))
    }
    fn chunk_matches_entry(index: usize, pixels: &crate::SelectionPixels, entry: &ResourceEntry) -> bool {
        entry.kind == "capy.selection-coverage/1" && entry.raw_encoding == "capy.lz4-coverage/1"
            && entry.data == super::selection_records::chunk_descriptor(pixels.extent(), pixels.bounds(), pixels.coverage_format() == 2, index)
            && matches!(&entry.payload, Payload::Encoded(b) if pixels.package_chunks().is_ok_and(|c| c[index].as_ref() == b.as_ref()))
    }
    pub(crate) fn opaque_matches_entry_bytes(&self, resource: &crate::authored::OpaqueResource, entry: &ResourceEntry) -> bool {
        self.opaque_matches_entry(resource, entry, true).is_ok()
    }
    pub fn insert(&mut self, entry: ResourceEntry) -> Result<Value, String> {
        let id = entry.payload.id();
        let added = (!self.entries.contains_key(&id)).then(|| entry.stored_record_bound());
        self.admit(entry)?;
        if let Some(added) = added { self.stored.add_item(added); }
        Ok(reference(id))
    }
    pub(crate) fn admit(&mut self, entry: ResourceEntry) -> Result<(), String> {
        let id = entry.payload.id();
        if self.images.contains_key(&id) {return Err("Object and resource identities overlap".into());}
        let conflict=|reason:&str|format!("Conflicting immutable resource identity {id} ({}): {reason}",entry.kind);
        if let Some((index, pixels)) = self.selection_chunks.get(&id) {
            let expected = super::selection_records::chunk_descriptor(pixels.extent(), pixels.bounds(), pixels.coverage_format() == 2, *index);
            if entry.kind != "capy.selection-coverage/1" || entry.raw_encoding != "capy.lz4-coverage/1" || entry.data != expected {
                return Err(conflict("descriptor differs"));
            }
        }
        if let Some(previous) = self.entries.get(&id) {
            if previous.kind != entry.kind || previous.data != entry.data || previous.raw_encoding != entry.raw_encoding {
                return Err(conflict("descriptor differs"));
            }
            if previous.payload.reconcile(&entry.payload, self.transfer).map_err(conflict)? {
                self.entries.insert(id, entry);
            }
        } else { self.entries.insert(id, entry); }
        Ok(())
    }
    pub(crate) fn selection_pixels(&mut self, pixels: &crate::SelectionPixels) -> Result<(), String> {
        let chunks = pixels.transfer_chunks();
        for (index, &id) in pixels.transfer_chunk_ids().iter().enumerate() {
            if self.images.contains_key(&id) || self.opaque.contains_key(&id) {
                return Err("Object and resource identities overlap".into());
            }
            let data = super::selection_records::chunk_descriptor(pixels.extent(), pixels.bounds(), pixels.coverage_format() == 2, index);
            if let Some((previous_index, previous)) = self.selection_chunks.get_mut(&id) {
                if *previous_index != index {
                    return Err(format!("Conflicting immutable resource identity {id} (capy.selection-coverage/1): descriptor differs"));
                }
                if (chunks.is_none() || previous.transfer_chunks().is_none()) && !previous.same_chunk_words(pixels, index) {
                    return Err(format!("Conflicting immutable resource identity {id} (capy.selection-coverage/1): selection words differ"));
                }
                if previous.transfer_chunks().is_none() && chunks.is_some() {
                    *previous = pixels.clone();
                }
            } else {
                self.selection_chunks.insert(id, (index, pixels.clone()));
            }
            if let Some(chunks) = chunks {
                self.insert(ResourceEntry { kind: "capy.selection-coverage/1", data, raw_encoding: "capy.lz4-coverage/1", payload: Payload::Encoded(chunks[index].clone()) })?;
            } else if let Some(entry) = self.entries.get(&id)
                && (entry.kind != "capy.selection-coverage/1" || entry.raw_encoding != "capy.lz4-coverage/1" || entry.data != data)
            {
                return Err(format!("Conflicting immutable resource identity {id} (capy.selection-coverage/1): descriptor differs"));
            }
        }
        Ok(())
    }
    pub(crate) fn image(&mut self,id:PortableId,record:Value)->Result<Value,String> {
        if self.entries.contains_key(&id) || self.selection_chunks.contains_key(&id) || self.opaque.contains_key(&id) {return Err("Object and resource identities overlap".into());}
        if let Some(previous)=self.images.get(&id) {
            if previous!=&record {return Err("Conflicting immutable image identity".into());}
        } else {self.images.insert(id,record);}
        Ok(reference(id))
    }
    pub(crate) fn slot(&mut self, slot: &Slot) -> Result<Value, String> {
        match slot {
            Slot::Image(image) => super::artwork_records::encode_image(image, self),
            Slot::TextStory(bytes) => self.bytes("capy.text-story/1", bytes, json!({})),
            Slot::TextResult(bytes) => self.bytes("capy.text-result/1", bytes, json!({})),
            Slot::Resource(resource) => {
                if self.selection_chunks.contains_key(&resource.id) || self.images.contains_key(&resource.id) {return Err("Object and resource identities overlap".into());}
                if let Some(previous) = self.opaque.get(&resource.id) {
                    if !previous.same_content(resource) { return Err("Conflicting slot resource identity".into()); }
                } else {
                    self.opaque.insert(resource.id, resource.clone());
                }
                Ok(reference(resource.id))
            }
        }
    }
    pub(crate) fn validate_opaque(&self) -> Result<(), String> {
        for (id, resource) in &self.opaque {
            if self.selection_chunks.contains_key(id) || self.images.contains_key(id) {
                return Err("Object and resource identities overlap".into());
            }
            if let Some(entry) = self.entries.get(id) {
                self.opaque_matches_entry(resource, entry, false)?;
            }
        }
        Ok(())
    }
    pub(crate) fn with_opaque(&self, retained: impl IntoIterator<Item = Arc<OpaqueResource>>) -> Result<Vec<Arc<OpaqueResource>>, String> {
        self.validate_opaque()?;
        let mut all = self.opaque.clone();
        for resource in retained {
            if self.selection_chunks.contains_key(&resource.id) || self.images.contains_key(&resource.id) {
                return Err("Object and resource identities overlap".into());
            }
            if let Some(entry) = self.entries.get(&resource.id) {
                self.opaque_matches_entry(&resource, entry, false)?;
            }
            if let Some(previous) = all.get(&resource.id) {
                if !previous.same_content(&resource) { return Err("Conflicting opaque resource identity".into()); }
            } else {
                all.insert(resource.id, resource);
            }
        }
        Ok(all.into_values().collect())
    }
    pub fn bytes(&mut self, kind: &'static str, bytes: &Resource<[u8]>, data: Value) -> Result<Value, String> {
        self.insert(ResourceEntry::raw(kind, bytes, data))
    }
    pub fn profile(&mut self, profile: &ColorProfile) -> Result<Value, String> { Ok(match profile {
        ColorProfile::Builtin(space) => json!({"builtin":values::encode_rgb_space(*space)}),
        ColorProfile::Icc(bytes) => json!({"resource":self.bytes("capy.icc/1",bytes,json!({}))?}),
    }) }
    pub fn vector_bytes(&mut self, bytes: &Resource<[u8]>, data: Value) -> Result<Value, String> {
        self.insert(ResourceEntry { kind:"capy.vector-items/1", data, raw_encoding:"capy.vector-records/1", payload:Payload::Bytes(bytes.clone()) })
    }
    pub fn vector_chunk(&mut self, chunk: &Resource<VectorChunk>) -> Result<Value, String> {
        let bytes = if self.metadata_only {
            chunk.wire_bytes_if_ready(chunk.id()).unwrap_or_else(|| {
                self.admission_vectors.entry(chunk.owner_identity()).or_insert_with(|| Resource::with_id(chunk.id(), Arc::from([]))).alias(chunk.id())
            })
        } else {
            chunk.wire_bytes(chunk.id())
        };
        self.vector_bytes(&bytes, json!({"records":chunk.records().len()}))
    }
    pub fn tile(&mut self, tile: Arc<TileBlob>) -> Result<Value, String> {
        let id = tile.resource_id();
        if self.entries.get(&id).is_some_and(|entry| matches!(&entry.payload, Payload::Tile(inserted) if Arc::ptr_eq(inserted, &tile))) {return Ok(reference(id));}
        #[cfg(test)] DESCRIBED_TILES.with(|tiles|tiles.set(tiles.get()+1));
        let data = encode_descriptor(tile.descriptor)?;
        self.insert(ResourceEntry { kind:"capy.raster-tile/1", data, raw_encoding:"capy.lz4-tile/1", payload:Payload::Tile(tile) })
    }
    fn opaque_matches_entry(&self, resource: &crate::authored::OpaqueResource, entry: &ResourceEntry, exact_bytes: bool) -> Result<(), String> {
        let err = || "Opaque resource conflicts with authored resource".to_string();
        let mut data = resource.data.clone();
        let wrapped = WRAPPERS.contains(&resource.encoding.as_ref());
        let decoded_bytes = wrapped.then(|| {
            data.as_object_mut().ok_or("Invalid wrapped resource descriptor")
                .map(|m| m.remove("decoded_bytes").and_then(|v| decimal_u64(&v).ok()))
        }).transpose()?.flatten();
        if resource.kind.as_ref() != entry.kind || data != entry.data || !resource.extra_fields.is_empty()
            || (resource.encoding.as_ref() != entry.raw_encoding && !wrapped)
        { return Err(err()); }
        if !exact_bytes && self.metadata_only && matches!(&entry.payload, Payload::Bytes(b) if b.is_empty()) { return Ok(()); }
        let op_bytes = if exact_bytes && !matches!(&entry.payload, Payload::Opaque(_) | Payload::Tile(_)) {
            Some(resource.memory_slice().ok_or("Opaque resource bytes are not in memory")?)
        } else { None };
        let check_bytes = |raw: &[u8], encoded: Option<&EncodedBytes>, integrity: Option<EncodedIntegrity>| -> Result<(), String> {
            if wrapped && decoded_bytes != Some(raw.len() as u64) { return Err(err()); }
            let owned;
            let (enc, crc) = match encoded {
                Some(enc) => (enc, integrity.map_or_else(|| crc32fast::hash(&enc.bytes), |i| i.crc32)),
                None => {
                    if resource.encoding.as_ref() == "capy.deflate-bytes/1" { return Err(err()); }
                    owned = compress(raw, || Arc::from(raw));
                    (&owned, crc32fast::hash(&owned.bytes))
                }
            };
            let expected_enc = match enc.encoding {
                ResourceEncoding::Raw => entry.raw_encoding,
                ResourceEncoding::Lz4 => "capy.lz4-bytes/1",
                ResourceEncoding::Deflate => "capy.deflate-bytes/1",
            };
            if resource.encoding.as_ref() != expected_enc || enc.bytes.len() as u64 != resource.length
                || crc != resource.crc32 || op_bytes.is_some_and(|op| enc.bytes.as_ref() != op)
            { return Err(err()); }
            Ok(())
        };
        match &entry.payload {
            Payload::Bytes(b) => check_bytes(b, b.encoded_if_ready(), b.encoded_integrity_if_ready())?,
            Payload::Code(c) => check_bytes(c.as_bytes(), c.encoded_if_ready(), c.encoded_integrity_if_ready())?,
            Payload::Encoded(b) => if b.len() as u64 != resource.length
                || b.encoded_integrity_if_ready().map_or_else(|| crc32fast::hash(b), |i| i.crc32) != resource.crc32
                || op_bytes.is_some_and(|op| b.as_ref() != op)
            { return Err(err()); }
            Payload::Tile(tile) => if exact_bytes {
                if !tile.compressed.matches_opaque(resource) { return Err(err()); }
            } else if let Some(i) = tile.compressed.known_integrity().or_else(|| tile.compressed.filtered_integrity())
                && (i.bytes != resource.length || i.crc32 != resource.crc32)
            { return Err(err()); }
            Payload::Opaque(prev) => if !(if exact_bytes { prev.same_stored_bytes(resource) } else { prev.same_content(resource) }) { return Err(err()); }
        }
        Ok(())
    }
    pub(crate) fn validate_opaque_alias(&self,resource:&crate::authored::OpaqueResource)->Result<bool,String> {
        let Some(entry)=self.entries.get(&resource.id) else {
            if self.selection_chunks.contains_key(&resource.id) {return Err("Conflicting immutable preserved resource identity".into());}
            return Ok(false);
        };
        self.opaque_matches_entry(resource, entry, false)?;
        Ok(true)
    }
    pub fn prepare(&self,cancelled:&AtomicBool)->Result<PreparedResources,String> {super::archive::ready(self.prepare_using::<ReadyResources>(cancelled))}
    pub async fn prepare_async(&self,cancelled:&AtomicBool)->Result<PreparedResources,String> {self.prepare_using::<LeasedResources>(cancelled).await}
    pub(crate) async fn prepare_using<I:ResourceInput>(&self, cancelled: &AtomicBool) -> Result<PreparedResources, String> {
        if self.transfer { return Err("Worker transfer inventory cannot be written as a package".into()); }
        let mut entries: Vec<PreparedResource> = Vec::with_capacity(self.entries.len());
        enum Candidates { Single(usize), Hashed(BTreeMap<[u8;32],Vec<usize>>) }
        let mut candidates = BTreeMap::<(u64,u32),Candidates>::new();
        let mut length = 0u64;
        let mut combined = crc32fast::Hasher::new();
        for (id, entry) in &self.entries {
            if cancelled.load(Ordering::Relaxed) { return Err("Package operation cancelled".into()); }
            let (encoded,integrity) = I::prepared(&entry.payload,cancelled).await?;
            let mut data = entry.data.clone();
            let encoding = match encoded {
                ResourceEncoding::Lz4 | ResourceEncoding::Deflate => {
                    let decoded = match &entry.payload { Payload::Bytes(bytes) => bytes.len(), Payload::Code(code) => code.len(),
                        _ => return Err("Invalid resource compression owner".into()) };
                    data.as_object_mut().ok_or("Invalid resource descriptor")?.insert("decoded_bytes".into(), decoded.to_string().into());
                    if encoded == ResourceEncoding::Lz4 { "capy.lz4-bytes/1" } else { "capy.deflate-bytes/1" }
                }
                ResourceEncoding::Raw => entry.raw_encoding,
            };
            let EncodedIntegrity {bytes,crc32:crc}=integrity;
            let mut alias = None;
            match candidates.entry((bytes,crc)) {
                std::collections::btree_map::Entry::Vacant(bucket)=>{bucket.insert(Candidates::Single(entries.len()));},
                std::collections::btree_map::Entry::Occupied(mut bucket)=>{
                    if let Candidates::Single(index)=*bucket.get() {
                        let digest=I::digest(&entries[index].payload,cancelled).await?;
                        *bucket.get_mut()=Candidates::Hashed([(digest,vec![index])].into());
                    }
                    let digest=I::digest(&entry.payload,cancelled).await?;
                    let Candidates::Hashed(hashes)=bucket.get_mut() else {unreachable!()};
                    let indices=hashes.entry(digest).or_default();
                    for &index in indices.iter() {
                        let previous=&entries[index];
                        if previous.record["type"]==entry.kind && previous.record["data"]==data && previous.record["encoding"]==encoding
                            && (previous.payload.same_owner(&entry.payload) || *I::encoded(&previous.payload).await?==*I::encoded(&entry.payload).await?) {
                            alias=Some(index);break;
                        }
                    }
                    if alias.is_none() {indices.push(entries.len());}
                },
            }
            let offset = alias.map_or_else(||length.to_string(),|index|entries[index].record["location"]["offset"].as_str().unwrap().to_owned());
            let record = json!({"id":id,"type":entry.kind,"data":data,"encoding":encoding,
                "location":{"pack":"data/tiles-1.bin","offset":offset},"bytes":bytes.to_string(),"crc32":format!("{crc:08x}")});
            if alias.is_none() {
                combined.combine(&crc32fast::Hasher::new_with_initial_len(crc, bytes));
                length = length.checked_add(bytes).ok_or("Package resource length overflow")?;
            }
            entries.push(PreparedResource { record, payload:entry.payload.clone(), bytes, crc, physical:alias.is_none() });
        }
        Ok(PreparedResources { entries, length, crc:combined.finalize() })
    }
}
#[derive(Clone, Debug)]
pub struct PreparedResource { pub record: Value, pub payload: Payload, pub bytes: u64, pub crc: u32, physical: bool }
#[derive(Clone, Debug)]
pub struct PreparedResources { pub entries: Vec<PreparedResource>, pub length: u64, pub crc: u32 }
pub struct PackReader<'a> { entries: &'a [PreparedResource], index: usize, current: Option<super::ByteRange>, position: u64, hasher: crc32fast::Hasher, cancelled: &'a AtomicBool }
impl PreparedResources {
    pub fn reader<'a>(&'a self, cancelled: &'a AtomicBool) -> PackReader<'a> { PackReader { entries:&self.entries,index:0,current:None,position:0,hasher:crc32fast::Hasher::new(),cancelled } }
}
impl std::io::Read for PackReader<'_> {
    fn read(&mut self,output:&mut [u8])->std::io::Result<usize> {super::archive::ready(self.read_using::<ReadyResources>(output))}
}
impl super::archive::ReadCursor for PackReader<'_> {
    fn read_exact<'a>(&'a mut self,output:&'a mut [u8])->super::store_io::FileFuture<'a,()> {
        Box::pin(async move {
            let mut position=0;
            while position<output.len() {
                let count=self.read_using::<LeasedResources>(&mut output[position..]).await.map_err(|error|format!("Package I/O failed: {error}"))?;
                if count==0 {return Err("Package I/O failed: failed to fill whole buffer".into());}position+=count;
            }Ok(())
        })
    }
}
impl PackReader<'_> {
    async fn read_using<I:ResourceInput>(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
        if self.cancelled.load(Ordering::Relaxed) { return Err(std::io::Error::other("Package operation cancelled")); }
        if output.is_empty() { return Ok(0); }
        loop {
            if self.entries.get(self.index).is_some_and(|entry|!entry.physical) { self.index+=1; continue; }
            if let Some(PreparedResource {payload:Payload::Opaque(resource),..})=self.entries.get(self.index) {
                let count=output.len().min(MAX_RANGE_BYTES).min(resource.length.saturating_sub(self.position).min(usize::MAX as u64) as usize);
                if count==0 {
                    let crc=std::mem::replace(&mut self.hasher,crc32fast::Hasher::new()).finalize();
                    if crc!=resource.crc32 {return Err(std::io::Error::other(resource.backing.fail("Opaque resource checksum failed".into())));}
                    self.index+=1;self.position=0;continue;
                }
                let bytes=I::opaque(resource,self.position,count,self.cancelled).await.map_err(std::io::Error::other)?;
                self.hasher.update(&bytes);output[..count].copy_from_slice(&bytes);self.position+=count as u64;return Ok(count);
            }
            if self.current.is_none() {
                let Some(entry) = self.entries.get(self.index) else { return Ok(0) };
                let bytes = I::encoded(&entry.payload).await.map_err(std::io::Error::other)?;
                let (_,integrity)=I::prepared(&entry.payload,self.cancelled).await.map_err(std::io::Error::other)?;
                if bytes.len() as u64 != entry.bytes || integrity.bytes != entry.bytes || integrity.crc32 != entry.crc { return Err(std::io::Error::other("Immutable resource changed during save")); }
                self.current = Some(bytes); self.position = 0;
            }
            let bytes = self.current.as_ref().unwrap();
            let count = output.len().min(bytes.len() - self.position as usize);
            if count == 0 { self.index += 1; self.current = None; self.position=0; continue; }
            output[..count].copy_from_slice(&bytes[self.position as usize..self.position as usize+count]); self.position += count as u64;
            return Ok(count);
        }
    }
}

#[derive(serde::Serialize)]
pub(crate) struct DescriptorFields {alpha:&'static str,channels:&'static str,depth:&'static str,transfer:&'static str}
pub(crate) fn descriptor_fields(descriptor:PixelDescriptor)->Result<DescriptorFields,String> {
    if descriptor.byte_len([TILE_SIZE;2]).is_none() { return Err("Invalid tile descriptor".into()); }
    let channels = match (descriptor.channels,descriptor.alpha,descriptor.encoding) {
        (1,_,TransferEncoding::Linear) => "coverage", (1,_,_) => "gray", (2,_,_) => "gray_alpha", (3,_,_) => "rgb", (4,AlphaAssociation::None,_) => "cmyk", (4,_,_) => "rgba", _ => return Err("Unknown raster channels".into()),
    };
    let depth = match (descriptor.sample,descriptor.bits_per_channel) { (SampleType::Unsigned,8)=>"u8",(SampleType::Unsigned,16)=>"u16",(SampleType::Float,16)=>"f16",(SampleType::Float,32)=>"f32",_=>return Err("Invalid raster sample depth".into()) };
    let transfer = match descriptor.encoding { TransferEncoding::Linear=>"linear", TransferEncoding::Profile=>"profile", TransferEncoding::Srgb=>return Err("Unsupported raster transfer".into()) };
    let alpha = match descriptor.alpha { AlphaAssociation::None=>"none", AlphaAssociation::Straight=>"straight", AlphaAssociation::PremultipliedLinear=>return Err("Unsupported raster alpha".into()) };
    Ok(DescriptorFields {alpha,channels,depth,transfer})
}
pub fn encode_descriptor(descriptor:PixelDescriptor)->Result<Value,String> {
    serde_json::to_value(descriptor_fields(descriptor)?).map_err(|error|error.to_string())
}
pub fn parse_descriptor(value: &Value) -> DecodeResult<PixelDescriptor> {
    let data = values::object(value,&["channels","depth","transfer","alpha"])?;
    let name = values::string(values::required(data,"channels")?)?;
    let channels = match name { "coverage"|"gray"=>1,"gray_alpha"=>2,"rgb"=>3,"rgba"|"cmyk"=>4,unknown=>return Err(DecodeError::Unsupported(format!("Unknown raster channels {unknown}"))) };
    let depth = values::parse_depth(values::required(data,"depth")?)?;
    let encoding = match values::string(values::required(data,"transfer")?)? {"linear"=>TransferEncoding::Linear,"profile"=>TransferEncoding::Profile,unknown=>return Err(DecodeError::Unsupported(format!("Unknown transfer {unknown}")))};
    let alpha = match values::string(values::required(data,"alpha")?)? {"none"=>AlphaAssociation::None,"straight"=>AlphaAssociation::Straight,unknown=>return Err(DecodeError::Unsupported(format!("Unknown alpha {unknown}")))};
    let descriptor = PixelDescriptor { channels, bits_per_channel:depth.bits(), sample:if depth.is_float(){SampleType::Float}else{SampleType::Unsigned}, encoding, alpha };
    if descriptor.byte_len([TILE_SIZE;2]).is_none() || name == "coverage" && (depth.is_float() || encoding != TransferEncoding::Linear || alpha != AlphaAssociation::None)
        || matches!(name,"cmyk"|"gray"|"rgb") && alpha != AlphaAssociation::None || matches!(name,"rgba"|"gray_alpha") && alpha == AlphaAssociation::None {
        return Err("Invalid raster sample interpretation".into());
    }
    Ok(descriptor)
}

pub(crate) type SelectionKey = ([u32; 2], [u32; 4], bool, Vec<PortableId>);

pub struct ResourceReader<'a> {
    pub(crate) admission: Option<crate::MemoryReservation>,
    pub manifest: &'a Manifest, pub backing: &'a ImmutableBacking, pub cancelled: &'a AtomicBool,
    pub limits: crate::ProjectLimits,
    pub(crate) private: bool,
    pub(crate) waits: bool,
    pub(crate) store:Option<&'a super::session_store::StoreResources>,
    pub(crate) trusted_programs: super::TrustedPrograms,
    pub(crate) bytes: BTreeMap<PortableId, Resource<[u8]>>, pub(crate) texts: BTreeMap<PortableId, Resource<str>>,
    pub(crate) tiles: BTreeMap<PortableId, Arc<TileBlob>>, pub(crate) luts: BTreeMap<PortableId, Arc<Lut3d>>, pub(super) decoded: u64,
    verified: bool,
    aliases: BTreeMap<(usize,u64,u64), (PortableId,Value)>,
    pub(super) rasters: BTreeMap<PortableId, crate::raster::RasterTile>,
    pub(crate) selections: BTreeMap<SelectionKey, Arc<crate::SelectionPixels>>,
    selection_pages: HashSet<Arc<[u32]>>,
    pub(crate) images: BTreeMap<PortableId, (Value, crate::authored::Image)>,
    pub(crate) programs: BTreeMap<Vec<u8>, Arc<crate::EffectProgram>>,
    pub(crate) vectors: VectorChunkCache,
    pub(crate) opaque: BTreeMap<PortableId, Arc<OpaqueResource>>,
    pub(crate) text_cache: super::text_frame::TextParseCache,
    package:super::PackageLease,
    prepared:BTreeMap<PortableId,Arc<[u8]>>,prepared_bytes:u64,
    blanks:Vec<(Vec<u8>,Arc<TileBlob>)>,
}
type VectorChunkCache = BTreeMap<(PortableId, Vec<bool>), (Vec<bool>, u64, bool, Resource<VectorChunk>)>;
type DecodedVectorAnchor = (super::vector_records::DecodedAnchor, Option<Resource<[u8]>>);

#[derive(Default)]
pub(crate) struct ResourceCache {
    pub(crate) admission: Option<crate::MemoryReservation>,
    bytes: BTreeMap<PortableId, Resource<[u8]>>, texts: BTreeMap<PortableId, Resource<str>>,
    tiles: BTreeMap<PortableId, Arc<TileBlob>>, luts: BTreeMap<PortableId, Arc<Lut3d>>, decoded: u64,
    aliases: BTreeMap<(usize,u64,u64), (PortableId,Value)>, rasters: BTreeMap<PortableId, crate::raster::RasterTile>,
    selections: BTreeMap<SelectionKey, Arc<crate::SelectionPixels>>, selection_pages: HashSet<Arc<[u32]>>, images: BTreeMap<PortableId, (Value, crate::authored::Image)>,
    programs: BTreeMap<Vec<u8>, Arc<crate::EffectProgram>>,
    vectors: VectorChunkCache,
    opaque: BTreeMap<PortableId, Arc<OpaqueResource>>,
    text_cache: super::text_frame::TextParseCache,
    blanks: Vec<(Vec<u8>, Arc<TileBlob>)>,
}
impl<'a> ResourceReader<'a> {
    pub fn new(manifest: &'a Manifest, backing: &'a ImmutableBacking, cancelled: &'a AtomicBool, limits: crate::ProjectLimits) -> Self {
        Self::with_budget(manifest, backing, cancelled, limits, crate::MemoryBudget::process())
    }
    pub(crate) fn with_budget(manifest: &'a Manifest, backing: &'a ImmutableBacking, cancelled: &'a AtomicBool, limits: crate::ProjectLimits, budget: crate::MemoryBudget) -> Self {
        Self {admission:budget.admit_import(0),package:super::PackageLease::new(backing.clone()),prepared:Default::default(),prepared_bytes:0,manifest,backing,cancelled,limits,private:false,waits:false,
            store:None,trusted_programs:Default::default(),bytes:BTreeMap::new(),texts:BTreeMap::new(),tiles:BTreeMap::new(),luts:BTreeMap::new(),decoded:0,verified:false,aliases:BTreeMap::new(),rasters:BTreeMap::new(),selections:BTreeMap::new(),selection_pages:HashSet::new(),images:BTreeMap::new(),programs:BTreeMap::new(),vectors:BTreeMap::new(),opaque:BTreeMap::new(),text_cache:Default::default(),blanks:Vec::new()}
    }
    pub(crate) async fn prepare_metadata(&mut self)->DecodeResult<()> {
        let gray=super::legacy_color_mode::has_gray_tiles(self.manifest.objects.values());
        for (&id,record) in &self.manifest.resources {
            if record.value["type"]=="capy.raster-tile/1" && !(gray && super::legacy_color_mode::is_gray_tile(&record.value)) {continue;}
            let ResourcePlan::Load { stored_limit, .. } = resource_plan(&record.value)? else {continue;};
            if record.bytes > stored_limit {return Err(DecodeError::Unsupported("Resource exceeds encoded size bound".into()));}
            self.prepared_bytes=self.prepared_bytes.checked_add(record.bytes).ok_or("Metadata range size overflow")?;
            self.charge_covered(0).await?;
            let range=record.range.ok_or("Missing metadata resource range")?;
            let mut bytes=Vec::with_capacity(record.bytes as usize);
            while bytes.len()<record.bytes as usize {
                if self.cancelled.load(Ordering::Relaxed) {return Err("Package operation cancelled".into());}
                let chunk=self.backing.wait(range.offset+bytes.len() as u64,(record.bytes as usize-bytes.len()).min(MAX_RANGE_BYTES)).await.map_err(DecodeError::Io)?;
                bytes.extend_from_slice(&chunk);
            }
            if crc32fast::hash(&bytes)!=record.crc32 {return Err(self.backing.fail("Resource checksum failed".into()).into());}
            self.prepared.insert(id,bytes.into());
        }
        let mut slots=BTreeSet::new();
        for object in self.manifest.objects.values() {
            if let Some(values)=object["data"]["slots"].as_array() {for value in values {
                let id=reference_id(value)?;
                if self.manifest.resources.contains_key(&id) && !self.prepared.contains_key(&id) { slots.insert(id); }
            }}
        }
        for id in slots {
            let resource=self.opaque_location(id)?;self.charge_covered(resource.length).await?;
            resource.verify_async(self.cancelled).await?;self.decoded+=resource.length;self.opaque.insert(id,resource);
        }
        Ok(())
    }
    pub(crate) fn install_cache(&mut self, cache: ResourceCache) {
        self.admission=cache.admission.or_else(||self.admission.take());
        self.bytes=cache.bytes;self.texts=cache.texts;self.tiles=cache.tiles;self.luts=cache.luts;self.decoded=cache.decoded;
        self.aliases=cache.aliases;self.rasters=cache.rasters;self.selections=cache.selections;self.selection_pages=cache.selection_pages;self.images=cache.images;self.programs=cache.programs;self.vectors=cache.vectors;self.opaque=cache.opaque;self.text_cache=cache.text_cache;self.blanks=cache.blanks;
    }
    pub(crate) fn into_cache(self)->ResourceCache {
        ResourceCache {admission:self.admission,bytes:self.bytes,texts:self.texts,tiles:self.tiles,luts:self.luts,decoded:self.decoded,
            aliases:self.aliases,rasters:self.rasters,selections:self.selections,selection_pages:self.selection_pages,images:self.images,programs:self.programs,vectors:self.vectors,opaque:self.opaque,text_cache:self.text_cache,blanks:self.blanks}
    }
    pub(crate) fn require_verified(&mut self) { self.verified = true; }
    fn alias(&self, id:PortableId) -> DecodeResult<Option<PortableId>> {
        if self.cancelled.load(Ordering::Relaxed) { return Err("Package operation cancelled".into()); }
        let record=self.manifest.resources.get(&id).ok_or("Missing resource")?;
        let Some(range)=record.range else { return Ok(None) };
        let Some((alias,previous))=self.aliases.get(&(range.member,range.offset,range.length)) else { return Ok(None) };
        let identity_field=|key:&&String| key.as_str()!="id"&&key.as_str()!="location";
        if !record.value.as_object().ok_or("Invalid resource record")?.iter().filter(|(key,_)|identity_field(key))
                .eq(previous.as_object().ok_or("Invalid resource record")?.iter().filter(|(key,_)|identity_field(key))) {
            return Err("Conflicting aliased resource descriptors".into());
        }
        Ok(Some(*alias))
    }
    fn remember_alias(&mut self,id:PortableId) {
        if let Some(range)=self.manifest.resources[&id].range {
            self.aliases.entry((range.member,range.offset,range.length)).or_insert_with(||(id,self.manifest.resources[&id].value.clone()));
        }
    }
    pub(super) fn charge(&self, bytes: u64) -> DecodeResult<()> {
        let decoded = self.decoded.checked_add(bytes).ok_or("Decoded resource size overflow")?;
        if decoded > self.limits.raster_bytes.saturating_add(self.limits.asset_bytes) { return Err(DecodeError::MemoryBudgetExceeded); }
        if self.admission.as_ref().is_some_and(|admission| !admission.resize(decoded.saturating_add(self.prepared_bytes).max(admission.reserved_bytes()))) { return Err(DecodeError::MemoryBudgetExceeded); }
        if self.waits && self.admission.as_ref().is_some_and(|admission| !admission.covered()) { return Err(DecodeError::Uncovered); }
        Ok(())
    }
    async fn charge_covered(&self, bytes: u64) -> DecodeResult<()> {
        match self.charge(bytes) { Err(DecodeError::Uncovered) => self.covering().await, result => result }
    }
    fn selection_page(&mut self, words: &[u32]) -> DecodeResult<Arc<[u32]>> {
        if let Some(page) = self.selection_pages.get(words) { return Ok(page.clone()); }
        let bytes = std::mem::size_of_val(words) as u64;
        self.charge(bytes)?;
        let page: Arc<[u32]> = words.into();
        self.selection_pages.insert(page.clone()); self.decoded += bytes;
        Ok(page)
    }
    pub(crate) async fn covering(&self) -> DecodeResult<()> {
        let Some(admission) = &self.admission else { return Ok(()) };
        Ok(admission.covering(self.cancelled).await?)
    }
    pub fn raster_tile(&mut self, reference:&Value) -> DecodeResult<crate::raster::RasterTile> {
        let id = reference_id(reference)?;
        if let Some(tile) = self.rasters.get(&id) { return Ok(tile.clone()); }
        let tile = crate::raster::RasterTile::backed_shared(self.tile(reference)?);
        self.rasters.insert(id,tile.clone());
        Ok(tile)
    }
    pub fn record(&self, reference: &Value, kind: &str) -> DecodeResult<(PortableId, &Value)> {
        let id = reference_id(reference)?;
        let record = &self.manifest.resources.get(&id).ok_or("Missing resource")?.value;
        let actual=values::string(&record["type"])?;
        if !super::manifest::known_resource(actual) {return Err(DecodeError::Unsupported(format!("Unknown resource type {actual}")));}
        if actual != kind { return Err(DecodeError::Unsupported("Resource type does not match binding".into())); }
        if !super::manifest::resource_supported(record)? {return Err(DecodeError::Unsupported("Unknown resource interpretation".into()));}
        Ok((id,record))
    }
    fn stored(&self, id: PortableId, limit: usize) -> DecodeResult<(Arc<[u8]>,EncodedIntegrity)> {
        if self.verified { return Err("Missing verified resource payload".into()); }
        let record = self.manifest.resources.get(&id).ok_or("Missing resource")?;
        let range = record.range.ok_or_else(|| DecodeError::Unsupported("Unknown resource location".into()))?;
        if record.bytes > limit as u64 { return Err(DecodeError::Unsupported("Resource exceeds encoded size bound".into())); }
        if range.length != record.bytes {return Err("Resource range length disagrees with descriptor".into());}
        if let Some(store)=self.store {
            if store.unprepared.contains(&id) { return Err(DecodeError::MemoryBudgetExceeded); }
            let bytes=store.loaded.get(&id).ok_or("Stored resource bytes are not prepared")?.clone();
            return Ok((bytes,EncodedIntegrity {bytes:record.bytes,crc32:record.crc32}));
        }
        if let Some(bytes)=self.prepared.get(&id) {return Ok((bytes.clone(),EncodedIntegrity {bytes:record.bytes,crc32:record.crc32}));}
        let mut bytes = Vec::new(); bytes.try_reserve_exact(record.bytes as usize).map_err(|_| DecodeError::Unsupported("Resource allocation failed".into()))?;
        while bytes.len() < record.bytes as usize {
            if self.cancelled.load(Ordering::Relaxed) { return Err("Package operation cancelled".into()); }
            let length = (record.bytes as usize - bytes.len()).min(MAX_RANGE_BYTES);
            let chunk=self.backing.read_on_worker(range.offset.checked_add(bytes.len() as u64).ok_or("Resource offset overflow")?,length).map_err(DecodeError::Io)?;
            bytes.extend_from_slice(&chunk);
        }
        let integrity=EncodedIntegrity::calculate(&bytes,self.cancelled)?;
        if integrity.crc32 != record.crc32 { return Err(self.backing.fail("Resource checksum failed".into()).into()); }
        Ok((bytes.into(),integrity))
    }
    pub(super) fn stored_tile(&self, id: PortableId, descriptor: PixelDescriptor) -> DecodeResult<Arc<[u8]>> {
        let (stored,integrity)=self.stored(id,TileBlob::max_compressed_len(descriptor).ok_or("Invalid tile descriptor")?)?;
        if self.manifest.resources[&id].value["encoding"]!="capy.deflate-tile/1" {return Ok(stored);}
        Ok(super::normalize_filtered_tile(descriptor,&stored,integrity.crc32)?)
    }
    pub fn bytes(&mut self, reference: &Value, kind: &str, limit: usize) -> DecodeResult<Resource<[u8]>> {
        let (id,record) = self.record(reference,kind)?;
        let plan = resource_plan(record)?;
        let stored_limit = match plan {
            ResourcePlan::Load { stored_limit, .. } => stored_limit,
            ResourcePlan::Opaque => return Err(DecodeError::Unsupported("Resource exceeds text admission or unsupported encoding".into())),
            ResourcePlan::Deferred => lz4_flex::block::get_maximum_output_size(limit) as u64,
        };
        let encoding = record["encoding"].as_str().ok_or("Missing resource encoding")?;
        let wrapper = WRAPPERS.iter().position(|name| *name == encoding);
        let expected_raw = match kind {"capy.wgsl/1"=>"utf8","capy.lut3d/1"=>"capy.rgb-f32/1","capy.vector-items/1"=>"capy.vector-records/1",_=>"raw"};
        if wrapper.is_none() && encoding != expected_raw { return Err(DecodeError::Unsupported("Unknown resource encoding".into())); }
        let expected = if wrapper.is_some() { decimal_u64(&record["data"]["decoded_bytes"])? } else { self.manifest.resources[&id].bytes };
        if expected > limit as u64 { return Err(DecodeError::Unsupported("Resource exceeds decoded size admission".into())); }
        if !self.verified && self.manifest.resources[&id].bytes > stored_limit {
            return Err(DecodeError::Unsupported("Resource exceeds encoded size bound".into()));
        }
        if let Some(bytes) = self.bytes.get(&id) { return Ok(bytes.clone()); }
        if let Some(previous)=self.alias(id)?.and_then(|alias|self.bytes.get(&alias)) {
            let result=previous.alias(id);
            self.bytes.insert(id,result.clone()); return Ok(result);
        }
        self.charge(expected)?;
        let (stored,integrity) = self.stored(id, stored_limit.min(usize::MAX as u64) as usize)?;
        let result = match wrapper {
            Some(0) => {
                let mut bytes = vec![0;expected as usize];
                let written = lz4_flex::block::decompress_into(&stored,&mut bytes).map_err(|_| self.backing.fail("Invalid compressed resource".into()))?;
                if written != bytes.len() { return Err(self.backing.fail("Incomplete compressed resource".into()).into()); }
                Resource::with_id_and_encoded(id,bytes.into(),EncodedBytes { encoding:ResourceEncoding::Lz4,bytes:stored })
            }
            Some(_) => {
                let inflated = super::archive::inflate(&stored,expected as usize,true).map_err(|e|self.backing.fail(e))?;
                if matches!(kind, "capy.text-story/1" | "capy.text-result/1") {
                    Resource::with_id_and_encoded(id,inflated.into(),EncodedBytes { encoding:ResourceEncoding::Deflate,bytes:stored })
                } else {
                    Resource::with_id(id,inflated.into())
                }
            }
            None => Resource::with_id_and_encoded(id,stored.clone(),EncodedBytes { encoding:ResourceEncoding::Raw,bytes:stored }),
        };
        if result.encoded_if_ready().is_some() { result.set_encoded_integrity(integrity)?; }
        self.decoded+=expected; self.remember_alias(id);
        self.bytes.insert(id,result.clone()); Ok(result)
    }
    pub(crate) fn slots(&mut self, value: Option<&Value>) -> DecodeResult<Arc<[Slot]>> {
        let Some(value) = value else { return Ok(Arc::default()) };
        let list = value.as_array().ok_or("Expected vector slots")?;
        list.iter().map(|reference| {
            let id = reference_id(reference)?;
            if let Some(record) = self.manifest.resources.get(&id) {
                if self.verified && let Some(bytes) = self.bytes.get(&id) {
                    return match record.value["type"].as_str() {
                        Some("capy.text-story/1") => Ok(Slot::TextStory(bytes.clone())),
                        Some("capy.text-result/1") => Ok(Slot::TextResult(bytes.clone())),
                        _ => self.opaque_resource(id).map(Slot::Resource),
                    };
                }
                return self.opaque_resource(id).map(Slot::Resource);
            }
            match self.manifest.objects.get(&id).map(|record| &record["type"]) {
                Some(kind) if kind == "capy.image/1" => super::artwork_records::image_reference(reference, self).map(Slot::Image),
                Some(_) => Err(DecodeError::Unsupported("Unsupported vector slot target".into())),
                None => Err("Missing vector slot target".into()),
            }
        }).collect()
    }
    pub(crate) fn resource_backing(&self,_id:PortableId,offset:u64)->DecodeResult<(ImmutableBacking,u64)> {
            if let Some(store)=self.store {return Ok((store.locations.get(&_id).ok_or("Missing stored resource location")?.backing()?,0));}
        Ok((self.backing.clone(),offset))
    }
    fn opaque_location(&self, id:PortableId) -> DecodeResult<Arc<OpaqueResource>> {
        let record = &self.manifest.resources[&id];
        if !super::references(&record.value, super::manifest::ManifestLimits::default().traversal_nodes)?.is_empty() {
            return Err(DecodeError::Unsupported("A slot resource references other records".into()));
        }
        let range = record.range.ok_or("Missing slot resource range")?;
        let (backing,offset)=self.resource_backing(id,range.offset)?;
        let resource = Arc::new(OpaqueResource::from_record(id, &record.value, backing, offset, record.bytes, record.crc32).map_err(DecodeError::from)?);
        Ok(resource)
    }
    fn opaque_resource(&mut self,id:PortableId)->DecodeResult<Arc<OpaqueResource>> {
        if let Some(resource)=self.opaque.get(&id) {return Ok(resource.clone());}
        let resource=self.opaque_location(id)?;
        self.charge(resource.length)?;
        if let Some(store)=self.store {
            store.verify_opaque(id);
        } else if let Some(bytes)=self.prepared.get(&id) {
            if bytes.len() as u64 != resource.length || crc32fast::hash(bytes) != resource.crc32 {
                return Err(self.backing.fail("Opaque resource checksum failed".into()).into());
            }
        } else {
            resource.verify(self.cancelled)?;
        }
        self.decoded+=resource.length;self.opaque.insert(id,resource.clone());Ok(resource)
    }
    pub(crate) fn promote_text_slot(&mut self, slots: &mut [Slot], index: usize, expected_kind: &'static str, limit: usize) -> Result<(), VectorFault> {
        let Some(slot) = slots.get(index) else { return Err(VectorFault::Content("Slot index out of range".into())); };
        let is_story = expected_kind == "capy.text-story/1";
        match slot {
            Slot::TextStory(_) if is_story => Ok(()),
            Slot::TextResult(_) if !is_story => Ok(()),
            Slot::Resource(opaque) => {
                let id = opaque.id;
                let record = self.manifest.resources.get(&id).ok_or_else(|| VectorFault::Package("Missing resource".into()))?;
                if record.value["type"].as_str() != Some(expected_kind) {
                    return Err(VectorFault::Picture("Text slot resource type mismatch".into()));
                }
                match text_admission(&record.value, limit).map_err(VectorFault::Package)? {
                    TextAdmission::Unsupported => return Err(VectorFault::Picture("Unsupported text resource encoding or descriptor".into())),
                    TextAdmission::OverLimit => return if is_story { Ok(()) } else { Err(VectorFault::Picture("Text result exceeds admission".into())) },
                    TextAdmission::Load { .. } => {}
                };
                let bytes = if self.verified {
                    if let Some(bytes) = self.bytes.get(&id).cloned() {
                        bytes
                    } else if self.opaque.contains_key(&id) {
                        return Err(VectorFault::Picture("Text resource kept opaque in transfer".into()));
                    } else {
                        return Err(VectorFault::Package("Missing verified resource payload".into()));
                    }
                } else {
                    self.bytes(&reference(id), expected_kind, limit).map_err(VectorFault::Package)?
                };
                slots[index] = if is_story { Slot::TextStory(bytes) } else { Slot::TextResult(bytes) };
                Ok(())
            }
            _ => Err(VectorFault::Picture("Text slot does not name expected text resource".into())),
        }
    }
    pub(crate) fn vector_object(
        &mut self,
        items: &[Value],
        slots: Arc<[Slot]>,
        next_item: Option<u64>,
        has_fallback: bool,
    ) -> Result<(VectorObject, Option<DecodedVectorAnchor>), VectorFault> {
        let mut reading = super::vector_records::Reading::slots(slots.len());
        let mut records = 0usize;
        let mut chunks = Vec::with_capacity(items.len());
        let mut anchor_resource = None;
        for item in items {
            let (id, record) = self.record(item, "capy.vector-items/1").map_err(VectorFault::Package)?;
            let count = usize::try_from(record["data"]["records"].as_u64().ok_or_else(|| VectorFault::Package("Vector items require a record count".into()))?)
                .map_err(|_| VectorFault::Picture("Vector record count exceeds admission".into()))?;
            records = records.saturating_add(count);
            if records > super::vector_records::MAX_RECORDS + usize::from(reading.anchor.is_some() || !reading.seen_records) {
                return Err(VectorFault::Picture("Vector object exceeds the admitted record count".into()));
            }
            let chunk = match self.vectors.get(&(id, reading.parent_stack.clone())) {
                Some((end_stack, highest, new_vocab, chunk)) => {
                    if chunk.summary().max_slot.is_some_and(|slot| slot >= reading.slots as u64) {
                        return Err(VectorFault::Content("Invalid vector data: slot index out of range".into()));
                    }
                    let chunk_max = (i64::from(reading.open) + chunk.wire_peak()).max(0) as u32;
                    reading.parent_stack = end_stack.clone();
                    reading.open = end_stack.len() as u32;
                    reading.open_opaque = end_stack.iter().filter(|&&g| !g).count() as u32;
                    reading.highest = reading.highest.max(*highest);
                    reading.uses_new_vocab |= *new_vocab;
                    reading.max_combined_depth = reading.max_combined_depth.max(chunk_max);
                    reading.seen_records = true;
                    if reading.uses_new_vocab && reading.max_combined_depth > super::vector_records::MAX_DEPTH {
                        return Err(VectorFault::Picture("Unsupported vector data: nesting exceeds the admitted depth".into()));
                    }
                    Some(chunk.clone())
                }
                None => {
                    let (start_stack, highest, had_anchor, prev_new, prev_depth) = (
                        reading.parent_stack.clone(),
                        std::mem::take(&mut reading.highest),
                        reading.anchor.is_some(),
                        std::mem::take(&mut reading.uses_new_vocab),
                        std::mem::take(&mut reading.max_combined_depth),
                    );
                    let bytes = self.bytes(item, "capy.vector-items/1", super::vector_records::MAX_CHUNK_BYTES).map_err(VectorFault::Package)?;
                    let chunk = super::vector_records::decode_chunk(&bytes, count, &mut reading).map_err(VectorFault::from_content)?;
                    let own = std::mem::replace(&mut reading.highest, highest);
                    let own_new = reading.uses_new_vocab;
                    reading.highest = reading.highest.max(own);
                    reading.uses_new_vocab |= prev_new;
                    reading.max_combined_depth = reading.max_combined_depth.max(prev_depth);
                    if reading.uses_new_vocab && reading.max_combined_depth > super::vector_records::MAX_DEPTH {
                        return Err(VectorFault::Picture("Unsupported vector data: nesting exceeds the admitted depth".into()));
                    }
                    let yielded_anchor = !had_anchor && reading.anchor.is_some();
                    if yielded_anchor && chunk.records().is_empty() {
                        anchor_resource = Some(bytes);
                        None
                    } else {
                        let resource = if yielded_anchor {
                            Resource::new(Arc::new(chunk))
                        } else {
                            chunk.set_wire_bytes(bytes);
                            Resource::with_id(id, Arc::new(chunk))
                        };
                        let resident = crate::history_budget::Accounting::default().charge_vector(&VectorObject::from_chunks(vec![resource.clone()])) as u64;
                        self.charge(resident).map_err(VectorFault::Package)?;
                        self.decoded += resident;
                        if !yielded_anchor {
                            self.vectors.insert((id, start_stack), (reading.parent_stack.clone(), own, own_new, resource.clone()));
                        }
                        Some(resource)
                    }
                }
            };
            if records > super::vector_records::MAX_RECORDS + usize::from(reading.anchor.is_some()) {
                return Err(VectorFault::Picture("Vector object exceeds the admitted record count".into()));
            }
            if let Some(chunk) = chunk { chunks.push(chunk); }
        }
        if reading.open != 0 {
            return Err(VectorFault::Content("Invalid vector data: unbalanced end marker".into()));
        }
        let has_next_ok = match next_item {
            Some(next) if next > reading.highest => true,
            None if items.is_empty() => true,
            _ => false,
        };
        if !has_next_ok { return Err(VectorFault::Content("Invalid vector data: the next item must follow every item identity".into())); }
        if reading.anchor.is_some() && !has_fallback {
            return Err(VectorFault::Content("Vector anchor requires a fallback image".into()));
        }
        let mut object = match next_item {
            Some(next) => VectorObject::with_slots(chunks, slots).with_next_item(next),
            None => VectorObject::with_slots(chunks, slots),
        };
        object.validate_typed().map_err(|e| match e {
            crate::authored::vector::VectorValidateError::NestingLimit => VectorFault::Picture(format!("Unsupported vector data: {}", e.message())),
            crate::authored::vector::VectorValidateError::Invalid(msg) => VectorFault::Content(format!("Invalid vector data: {msg}")),
        })?;
        if object.chunks().iter().any(|c| c.summary().newer_required && c.records().iter().any(|r| matches!(r, crate::authored::vector::Record::Text(_)))) {
            let mut resolved_chunks = object.chunks().to_vec();
            let mut resolved_slots = object.slots().to_vec();
            super::text_frame::resolve_vector_texts_with_reader(&mut resolved_chunks, &mut resolved_slots, Some(self), Vec::new())?;
            object = object.with_remapped_resources(Some(resolved_chunks), None, Some(resolved_slots.into()), None);
        }
        Ok((object, reading.anchor.map(|anchor| (anchor, anchor_resource))))
    }
    pub fn profile(&mut self, value: &Value) -> DecodeResult<ColorProfile> {
        let fields = values::object(value,&["builtin","resource"])?;
        if fields.len()!=1 {return Err("Invalid profile binding".into());}
        if let Some(value)=fields.get("builtin") {return Ok(ColorProfile::Builtin(values::parse_rgb_space(value)?));}
        let bytes=self.bytes(values::required(fields,"resource")?,"capy.icc/1",crate::color::source::MAX_PROFILE_BYTES)?;
        if bytes.is_empty() {return Err("Empty ICC profile".into());}
        Ok(ColorProfile::Icc(bytes))
    }
    pub(super) fn readable(&self, reference: &Value) -> DecodeResult<bool> {
        let id = reference_id(reference)?;
        Ok(self.store.is_none_or(|store| !store.unreadable.contains(&id)))
    }
    pub(super) fn blank_tile(&mut self, descriptor: PixelDescriptor, pixel: &[u8]) -> DecodeResult<Arc<TileBlob>> {
        if let Some((_, tile)) = self.blanks.iter().find(|(fill, tile)| fill == pixel && tile.descriptor == descriptor) { return Ok(tile.clone()); }
        let length = descriptor.byte_len([TILE_SIZE; 2]).ok_or("Invalid tile descriptor")?;
        let tile = Arc::new(TileBlob::encode(descriptor, &pixel.repeat(length / pixel.len()))?);
        self.charge(tile.compressed_len() as u64)?;
        self.decoded += tile.compressed_len() as u64;
        self.blanks.push((pixel.into(), tile.clone()));
        Ok(tile)
    }
    pub fn tile(&mut self, reference: &Value) -> DecodeResult<Arc<TileBlob>> {
        let (id,record)=self.record(reference,"capy.raster-tile/1")?;
        if let Some(tile)=self.tiles.get(&id) {return Ok(tile.clone());}
        let filtered=match record["encoding"].as_str() {Some("capy.lz4-tile/1")=>false,Some("capy.deflate-tile/1")=>true,_=>return Err(DecodeError::Unsupported("Unknown tile encoding".into()))};
        if let Some(previous)=self.alias(id)?.and_then(|alias|self.tiles.get(&alias)) {
            let tile=Arc::new(previous.alias(id));
            self.tiles.insert(id,tile.clone()); return Ok(tile);
        }
        let descriptor=parse_descriptor(&record["data"])?;
        descriptor.byte_len([TILE_SIZE;2]).ok_or("Invalid tile descriptor")?;
            if let Some(store)=self.store && !filtered {
            let location=store.locations.get(&id).ok_or("Missing stored tile location")?.clone();
            let tile=Arc::new(TileBlob::from_store(id,descriptor,location)?);
            self.remember_alias(id);self.tiles.insert(id,tile.clone());return Ok(tile);
        }
        let record=&self.manifest.resources[&id];let range=record.range.ok_or("Missing tile range")?;
        let range=self.package.range(range.offset,record.bytes,record.crc32,descriptor,filtered)?;
        let tile=Arc::new(TileBlob::from_package_range(id,descriptor,range)?);
        self.remember_alias(id);self.tiles.insert(id,tile.clone());Ok(tile)
    }
}

impl super::effect_records::ResourceWriter for ResourceInventory {
    fn code(&mut self, code: &Resource<str>) -> Result<Value, String> {
        self.insert(ResourceEntry {kind:"capy.wgsl/1",data:json!({}),raw_encoding:"utf8",payload:Payload::Code(code.clone())})
    }
    fn lut(&mut self, lut: &Lut3d) -> Result<Value, String> {
        let payload=lut.resource().ok_or("Unresolved color lookup resource")?;
        let resource=self.insert(ResourceEntry {kind:"capy.lut3d/1",data:json!({"size":lut.size(),"domain":lut.domain()}),raw_encoding:"capy.rgb-f32/1",payload:Payload::Bytes(payload.clone())})?;
        Ok(json!({"resource":resource,"title":lut.title()}))
    }
    fn image(&mut self, image: &crate::authored::Image) -> Result<Value, String> {
        super::artwork_records::encode_image(image,self)
    }
}
impl super::effect_records::ResourceReader for ResourceReader<'_> {
    fn resolve_program(&self, program: &Arc<crate::EffectProgram>) -> DecodeResult<Arc<crate::EffectProgram>> { self.trusted_programs.resolve(program) }
    fn code(&mut self, value: &Value) -> DecodeResult<Resource<str>> {
        let (id,record)=self.record(value,"capy.wgsl/1")?;
        values::object(&record["data"],&["decoded_bytes"])?;
        if let Some(code)=self.texts.get(&id) {return Ok(code.clone());}
        if let Some(previous)=self.alias(id)?.and_then(|alias|self.texts.get(&alias)) {
            let code=previous.alias(id);
            self.texts.insert(id,code.clone()); return Ok(code);
        }
        let bytes=self.bytes(value,"capy.wgsl/1",4*1024*1024)?;
        let text:Arc<str>=std::str::from_utf8(&bytes).map_err(|_|"Invalid UTF-8 shader resource")?.into();
        let code: Resource<str>=match bytes.encoded_if_ready() {Some(encoded)=>Resource::with_id_and_encoded(id,text,encoded.clone()),None=>Resource::with_id(id,text)};
        if let Some(integrity)=bytes.encoded_integrity_if_ready() {code.set_encoded_integrity(integrity)?;}
        self.texts.insert(id,code.clone()); self.bytes.remove(&id); Ok(code)
    }
    fn lut(&mut self, value: &Value) -> DecodeResult<Arc<Lut3d>> {
        let binding=values::object(value,&["resource","title"])?;
        let title:Arc<str>=values::string(values::required(binding,"title")?)?.into();
        if title.chars().count()>256 {return Err(DecodeError::Unsupported("Color lookup title exceeds the current limit".into()));}
        let resource=values::required(binding,"resource")?;
        let (id,record)=self.record(resource,"capy.lut3d/1")?;
        if let Some(lut)=self.luts.get(&id) {return Ok(Arc::new(lut.with_title(title)?));}
        if let Some(previous)=self.alias(id)?.and_then(|alias|self.luts.get(&alias)) {
            let lut=Arc::new(previous.alias_resource(id)?.with_title(title)?);
            self.luts.insert(id,lut.clone()); return Ok(lut);
        }
        let data=values::object(&record["data"],&["size","domain","decoded_bytes"])?;
        let size=values::u32_value(values::required(data,"size")?)?;
        if size>Lut3d::MAX_SIZE {return Err(DecodeError::Unsupported("Color lookup size exceeds the current limit".into()));}
        let domain=values::array(values::required(data,"domain")?,2)?;
        let mut bounds=[[0.;3];2];
        for (out,row) in bounds.iter_mut().zip(domain) { for (component,value) in out.iter_mut().zip(values::array(row,3)?) { *component=values::finite_f32(value)?; } }
        let bytes=self.bytes(resource,"capy.lut3d/1",(Lut3d::MAX_SIZE as usize).pow(3)*12)?;
        let lut=Arc::new(Lut3d::from_resource(size,bounds,title,bytes).map_err(|e|self.backing.fail(e.into()))?);
        lut.validate_gpu_domain().map_err(|e|DecodeError::Unsupported(e.into()))?;
        self.luts.insert(id,lut.clone()); Ok(lut)
    }
    fn image(&mut self, value: &Value) -> DecodeResult<crate::authored::Image> {
        super::artwork_records::image_reference(value,self)
    }
}
impl super::selection_records::SelectionResourceWriter for ResourceInventory {
    fn validate_selection(&self, selection:&crate::Selection) -> Result<(),String> {
        if self.transfer {super::selection_records::validate_selection_metadata(selection)}
        else {selection.validate().map_err(|e|e.to_string())}
    }
    fn pixels(&mut self, pixels:&crate::SelectionPixels) -> Result<Value,String> {
        let ids = pixels.transfer_chunk_ids();
        let key = (pixels.extent(), pixels.bounds(), pixels.coverage_format() == 2, ids.to_vec());
        self.selection_pixels(pixels)?;
        let refs = if self.transfer {
            if let Some(previous) = self.transfer_selections.get(&key) {
                if (ids.is_empty() || previous.transfer_chunks().is_none() || pixels.transfer_chunks().is_none()) && previous.words() != pixels.words() {
                    return Err("Conflicting immutable selection identity".into());
                }
                if previous.transfer_chunks().is_none() && pixels.transfer_chunks().is_some() {
                    self.transfer_selections.insert(key, Arc::new(pixels.clone()));
                }
            } else {
                for (index, id) in ids.iter().enumerate() {
                    let bytes = pixels.transfer_chunks().map(|chunks| chunks[index].clone())
                        .unwrap_or_else(||Resource::with_id(*id,Arc::from([])));
                    self.chunk(&bytes, super::selection_records::chunk_descriptor(pixels.extent(),pixels.bounds(),pixels.coverage_format()==2,index))?;
                }
                self.transfer_selections.insert(key, Arc::new(pixels.clone()));
            }
            ids.iter().copied().map(reference).collect::<Vec<_>>()
        } else {
            pixels.package_chunks()?.iter().enumerate().map(|(index,chunk)|self.chunk(chunk,
                super::selection_records::chunk_descriptor(pixels.extent(),pixels.bounds(),pixels.coverage_format()==2,index))).collect::<Result<Vec<_>,_>>()?
        };
        Ok(json!({"extent":pixels.extent(),"bounds":pixels.bounds(),"depth":if pixels.coverage_format()==2 {"u8"}else{"u4"},"chunks":refs}))
    }
    fn chunk(&mut self, bytes:&Resource<[u8]>, data:Value) -> Result<Value,String> {
        self.insert(ResourceEntry {kind:"capy.selection-coverage/1",data,raw_encoding:"capy.lz4-coverage/1",payload:Payload::Encoded(bytes.clone())})
    }
}
impl super::selection_records::SelectionResourceReader for ResourceReader<'_> {
    fn validate_selection(&self, selection:&crate::Selection) -> DecodeResult<()> {
        if self.verified {super::selection_records::validate_selection_metadata(selection).map_err(DecodeError::from)}
        else {selection.validate().map_err(|e|DecodeError::from(e.to_string()))}
    }
    fn pixels(&mut self, extent: [u32; 2], bounds: [u32; 4], bytes: bool, chunks: Vec<Resource<[u8]>>) -> DecodeResult<Arc<crate::SelectionPixels>> {
        let key = (extent, bounds, bytes, chunks.iter().map(Resource::id).collect());
        if let Some(pixels) = self.selections.get(&key) { return Ok(pixels.clone()); }
        if self.verified { return Err("Missing verified selection pixels".into()); }
        let canonical=(extent,bounds,bytes,chunks.iter().map(|chunk|self.alias(chunk.id()).map(|alias|alias.unwrap_or(chunk.id()))).collect::<DecodeResult<Vec<_>>>()?);
        let pixels=if let Some(previous)=self.selections.get(&canonical) {
            Arc::new(previous.with_chunks(chunks.iter().map(Resource::id).collect(),Some(chunks)).ok_or("Invalid verified selection descriptor")?)
        } else {
            let flat=if bytes {0}else {u64::from(extent[0].div_ceil(8))*u64::from(extent[1])*4};
            self.charge(flat)?;
            let pixels=Arc::new(crate::SelectionPixels::from_package_chunks(extent,bounds,bytes,chunks,|page|self.selection_page(page))?);
            self.decoded+=flat;
            self.selections.insert(canonical,pixels.clone()); pixels
        };
        self.selections.insert(key, pixels.clone());
        Ok(pixels)
    }
    fn limits(&self) -> crate::ProjectLimits {self.limits}
    fn chunk(&mut self, value:&Value, expected:&Value) -> DecodeResult<Resource<[u8]>> {
        let (id,record)=self.record(value,"capy.selection-coverage/1")?;
        if record["encoding"]!="capy.lz4-coverage/1" {return Err(DecodeError::Unsupported("Unknown selection compression".into()));}
        if record["data"]!=*expected {return Err("Selection resource descriptor disagrees with source".into());}
        if let Some(bytes)=self.bytes.get(&id) {return Ok(bytes.clone());}
        if let Some(previous)=self.alias(id)?.and_then(|alias|self.bytes.get(&alias)) {
            let bytes=previous.alias(id);
            self.bytes.insert(id,bytes.clone()); return Ok(bytes);
        }
        let (stored,integrity)=self.stored(id,lz4_flex::block::get_maximum_output_size(65536))?;
        let bytes=Resource::with_id(id,stored);bytes.set_encoded_integrity(integrity)?;
        self.remember_alias(id);
        self.bytes.insert(id,bytes.clone()); Ok(bytes)
    }
}

impl PreparedResources {
    pub fn append_opaque(&mut self,resources:Vec<Arc<OpaqueResource>>,cancelled:&AtomicBool)->Result<(),String> {super::archive::ready(self.append_opaque_using::<ReadyResources>(resources,cancelled))}
    pub(crate) async fn append_opaque_using<I:ResourceInput>(&mut self, resources:Vec<Arc<crate::authored::OpaqueResource>>, cancelled:&AtomicBool) -> Result<(),String> {
        let mut combined=crc32fast::Hasher::new_with_initial_len(self.crc,self.length);
        let ids:BTreeMap<_,_>=self.entries.iter().enumerate().map(|(index,entry)|(entry.payload.id(),index)).collect();
        for resource in resources {
            if cancelled.load(Ordering::Relaxed) {return Err("Package operation cancelled".into());}
            if let Some(index)=ids.get(&resource.id) {
                let existing=&self.entries[*index];
                let candidate=resource.record(existing.record["location"].clone());
                if candidate!=existing.record {return Err("Opaque resource conflicts with authored resource".into());}
                let bytes=I::encoded(&existing.payload).await?;
                let mut offset=0;
                while offset<bytes.len() {
                    let count=(bytes.len()-offset).min(MAX_RANGE_BYTES);
                    if *I::opaque(&resource,offset as u64,count,cancelled).await?!=bytes[offset..offset+count] {return Err("Conflicting resource bytes".into());}
                    offset+=count;
                }
                continue;
            }
            let record=resource.record(json!({"pack":"data/tiles-1.bin","offset":self.length.to_string()}));
            combined.combine(&crc32fast::Hasher::new_with_initial_len(resource.crc32,resource.length));
            self.length=self.length.checked_add(resource.length).ok_or("Opaque package size overflow")?;
            self.entries.push(PreparedResource {record,bytes:resource.length,crc:resource.crc32,payload:Payload::Opaque(resource),physical:true});
        }
        self.crc=combined.finalize(); Ok(())
    }
}

#[cfg(test)]
mod tests;
