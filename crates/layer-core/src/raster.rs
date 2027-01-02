//! Immutable sparse raster revisions shared by editing, history and file workers.
//! Pending GPU capture is explicit; only workers may wait for host backing.
use crate::color::PixelDescriptor;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
mod decoded_cache;
pub use decoded_cache::{DecodedTileCache, DecodedTileCacheStats};
mod contents;
pub use contents::{CanonicalName, CanonicalWriter, ContentName, ContentStamp, ContentTree, ContentVersion, RasterTiles};
use std::time::Duration;
use std::{
    sync::{
        Arc, Condvar, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

pub const TILE_SIZE: u32 = crate::package::RASTER_TILE_SIZE;
pub const MAX_TILE_BYTES: usize = (TILE_SIZE * TILE_SIZE * 16) as usize;
pub(crate) const MAX_COMPRESSED_TILE_BYTES: usize =
    lz4_flex::block::get_maximum_output_size(MAX_TILE_BYTES);
mod compression;
pub mod chunk;
pub const MAX_CAPTURE_BYTES: u64 = 256 * 1024 * 1024;
/// Immutable native output one capture window may hold: a full 60 MP 16-bit
/// edit with its linked mask. Larger edits publish through several windows.
pub const MAX_PUBLICATION_BYTES: u64 = 1024 * 1024 * 1024;

/// Raster pages of a target `extent` pixels large that `bounds` touches.
pub fn page_count(bounds: crate::Rect, extent: [u32; 2]) -> u64 {
    if bounds.is_empty() {
        return 0;
    }
    let size = TILE_SIZE as f32;
    let span = |min: f32, max: f32, limit: u32| {
        let first = (min.max(0.) / size).floor() as u64;
        let last = (max.min(limit as f32) / size).ceil() as u64;
        last.saturating_sub(first)
    };
    span(bounds.min.x, bounds.max.x, extent[0]) * span(bounds.min.y, bounds.max.y, extent[1])
}
pub const CAPTURE_TIMEOUT: Duration = Duration::from_secs(if cfg!(feature = "software-adapter-tests") { 180 } else { 30 });

#[cfg(not(target_arch = "wasm32"))]
mod deadline_timer {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Condvar, Mutex, Weak};
    use std::time::Instant;

    struct Deadlines {
        running: bool,
        next_id: u64,
        entries: BTreeMap<(Instant, u64), Weak<dyn Fn() + Send + Sync>>,
    }

    static DEADLINES: Mutex<Deadlines> = Mutex::new(Deadlines { running: false, next_id: 0, entries: BTreeMap::new() });
    static CHANGED: Condvar = Condvar::new();

    fn run() {
        let mut deadlines = DEADLINES.lock().unwrap();
        loop {
            let now = Instant::now();
            let first = deadlines.entries.first_key_value().map(|(&(deadline, _), _)| deadline);
            deadlines = match first {
                Some(deadline) if deadline <= now => {
                    let wake = deadlines.entries.pop_first().and_then(|(_, wake)| wake.upgrade());
                    drop(deadlines);
                    if let Some(wake) = wake {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| wake()));
                    }
                    DEADLINES.lock().unwrap()
                }
                Some(deadline) => CHANGED.wait_timeout(deadlines, deadline.saturating_duration_since(now)).unwrap().0,
                None => CHANGED.wait(deadlines).unwrap(),
            };
        }
    }

    pub(super) struct ScheduledWake((Instant, u64));

    impl ScheduledWake {
        pub(super) fn schedule(deadline: Instant, wake: &Arc<dyn Fn() + Send + Sync>) -> Option<Self> {
            let mut deadlines = DEADLINES.lock().unwrap();
            if !deadlines.running {
                std::thread::Builder::new().name("capy-raster-deadline".into()).spawn(run).ok()?;
                deadlines.running = true;
            }
            let key = (deadline, deadlines.next_id);
            deadlines.next_id += 1;
            if deadlines.entries.first_key_value().is_none_or(|(&first, _)| key < first) {
                CHANGED.notify_one();
            }
            deadlines.entries.insert(key, Arc::downgrade(wake));
            Some(Self(key))
        }

        pub(super) fn armed(&self) -> bool {
            DEADLINES.lock().unwrap().entries.contains_key(&self.0)
        }
    }

    impl Drop for ScheduledWake {
        fn drop(&mut self) {
            DEADLINES.lock().unwrap().entries.remove(&self.0);
        }
    }
}
static NEXT_PUBLICATION: AtomicU64 = AtomicU64::new(1);
static NEXT_TILE_OWNER: AtomicU64 = AtomicU64::new(1);
static FAILURES: AtomicU64 = AtomicU64::new(1);
fn next_tile_owner() -> u64 {
    NEXT_TILE_OWNER.try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1)).expect("Raster tile identity exhausted")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RasterFailure {
    Stopped(String),
    Failed(String),
}
impl RasterFailure {
    pub fn stopped(&self) -> bool { matches!(self, Self::Stopped(_)) }
}
impl std::fmt::Display for RasterFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self { Self::Stopped(cause) | Self::Failed(cause) => formatter.write_str(cause) }
    }
}
impl From<String> for RasterFailure {
    fn from(cause: String) -> Self { Self::Failed(cause) }
}
impl From<&str> for RasterFailure {
    fn from(cause: &str) -> Self { Self::Failed(cause.into()) }
}

/// Awaitable single publication, with errors preserved for every consumer.
/// Dropping a save never cancels a capture also owned by document history.
#[derive(Debug)]
struct Publication<T> {
    id: u64,
    value: Mutex<Option<Result<Arc<T>, RasterFailure>>>,
    ready: Condvar,
    wakers: Mutex<Vec<Weak<dyn Fn() + Send + Sync>>>,
}
impl<T> Default for Publication<T> {
    fn default() -> Self {
        Self {
            id: ContentName::fresh().0,
            value: Mutex::new(None),
            ready: Condvar::new(),
            wakers: Mutex::new(Vec::new()),
        }
    }
}
impl<T> Publication<T> {
    fn publish(&self, value: Result<Arc<T>, String>) -> Result<(), String> {
        self.settle(value.map_err(RasterFailure::Failed))
    }
    fn settle(&self, value: Result<Arc<T>, RasterFailure>) -> Result<(), String> {
        let mut state = self.value.lock().map_err(|_| "Raster publication failed")?;
        if state.is_some() {
            return Err("Raster revision was already published".into());
        }
        let failed = value.is_err();
        *state = Some(value);
        if failed {
            FAILURES.fetch_add(1, Ordering::Release);
        }
        self.ready.notify_all();
        let wakers = std::mem::take(&mut *self.wakers.lock().unwrap());
        drop(state);
        for wake in wakers.iter().filter_map(Weak::upgrade) {
            wake();
        }
        Ok(())
    }
    fn outcome(&self) -> Option<Result<Arc<T>, RasterFailure>> {
        self.value.lock().ok()?.clone()
    }
    fn get(&self) -> Option<Result<Arc<T>, String>> {
        Some(self.outcome()?.map_err(|failure| failure.to_string()))
    }
    fn get_if(&self, pred: impl FnOnce(&T) -> bool) -> Option<Result<Arc<T>, String>> {
        let state = self.value.lock().ok()?;
        match state.as_ref()? {
            Ok(arc) if pred(arc) => Some(Ok(arc.clone())),
            Ok(_) => None,
            Err(failure) => Some(Err(failure.to_string())),
        }
    }
    fn wait(&self) -> Result<Arc<T>, String> {
        self.wait_cancellable(None)
    }
    async fn wait_async(&self) -> Result<Arc<T>, String> {
        self.wait_async_cancellable(None).await
    }
    async fn wait_async_cancellable(&self, cancelled: Option<&AtomicBool>) -> Result<Arc<T>, String> {
        self.wait_async_with_timeout(
            cancelled,
            #[cfg(not(target_arch = "wasm32"))]
            CAPTURE_TIMEOUT,
        )
        .await
    }
    async fn wait_async_with_timeout(
        &self,
        cancelled: Option<&AtomicBool>,
        #[cfg(not(target_arch = "wasm32"))] timeout: Duration,
    ) -> Result<Arc<T>, String> {
        struct Waiting {
            slot: Arc<Mutex<Option<std::task::Waker>>>,
            _wake: Arc<dyn Fn() + Send + Sync>,
            #[cfg(not(target_arch = "wasm32"))]
            deadline: Option<deadline_timer::ScheduledWake>,
        }
        #[cfg(not(target_arch = "wasm32"))]
        let limit = std::time::Instant::now() + timeout;
        let mut waiting: Option<Waiting> = None;
        let is_cancelled = || cancelled.is_some_and(|flag| flag.load(Ordering::Acquire));
        std::future::poll_fn(|context| {
            let Ok(state) = self.value.lock() else {
                return std::task::Poll::Ready(Err("Raster publication failed".into()));
            };
            if is_cancelled() {
                return std::task::Poll::Ready(Err("Raster capture cancelled".into()));
            }
            if let Some(value) = &*state {
                return std::task::Poll::Ready(value.clone().map_err(|failure| failure.to_string()));
            }
            let waker = context.waker().clone();
            let replaced = match &waiting {
                Some(waiting) => waiting.slot.lock().unwrap().replace(waker),
                None => {
                    let slot = Arc::new(Mutex::new(Some(waker)));
                    let wake: Arc<dyn Fn() + Send + Sync> = {
                        let slot = Arc::clone(&slot);
                        Arc::new(move || {
                            let waker = slot.lock().unwrap().take();
                            if let Some(waker) = waker {
                                waker.wake();
                            }
                        })
                    };
                    let mut wakers = self.wakers.lock().unwrap();
                    wakers.retain(|wake| wake.strong_count() != 0);
                    wakers.push(Arc::downgrade(&wake));
                    drop(wakers);
                    if let Some(flag) = cancelled {
                        crate::cancellable::wake_on_cancel(flag, &wake);
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    let deadline = deadline_timer::ScheduledWake::schedule(limit, &wake);
                    waiting = Some(Waiting {
                        slot,
                        _wake: wake,
                        #[cfg(not(target_arch = "wasm32"))]
                        deadline,
                    });
                    None
                }
            };
            #[cfg(not(target_arch = "wasm32"))]
            let expired = waiting.as_ref().is_some_and(|waiting| waiting.deadline.as_ref().is_none_or(|deadline| !deadline.armed()));
            #[cfg(target_arch = "wasm32")]
            let expired = false;
            let ended = if is_cancelled() {
                Some("Raster capture cancelled")
            } else if expired {
                Some("Raster capture did not complete")
            } else {
                None
            };
            drop(state);
            drop(replaced);
            ended.map_or(std::task::Poll::Pending, |error| std::task::Poll::Ready(Err(error.into())))
        }).await
    }
    #[cfg(target_arch = "wasm32")]
    fn wait_cancellable(&self, cancelled: Option<&AtomicBool>) -> Result<Arc<T>, String> {
        if cancelled.is_some_and(|flag| flag.load(Ordering::Relaxed)) { return Err("Raster capture cancelled".into()); }
        self.get().ok_or("Raster capture is still pending")?
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn wait_cancellable(&self, cancelled: Option<&AtomicBool>) -> Result<Arc<T>, String> {
        let deadline = std::time::Instant::now() + CAPTURE_TIMEOUT;
        let mut state = self.value.lock().map_err(|_| "Raster publication failed")?;
        loop {
            if cancelled.is_some_and(|flag| flag.load(Ordering::Relaxed)) { return Err("Raster capture cancelled".into()); }
            if let Some(value) = &*state { return value.clone().map_err(|failure| failure.to_string()); }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() { return Err("Raster capture did not complete".into()); }
            let interval = if cancelled.is_some() { remaining.min(Duration::from_millis(10)) } else { remaining };
            (state, _) = self.ready.wait_timeout(state, interval).map_err(|_| "Raster publication failed")?;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RasterPlane {
    Color,
    Mask,
    WatercolorWetness,
}
impl RasterPlane {
    pub fn descriptor(self, color: crate::color::DocumentColor) -> PixelDescriptor {
        if self == Self::Color {
            color.paint_descriptor()
        } else {
            color.coverage_descriptor()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TileKey {
    pub plane: RasterPlane,
    pub coordinate: [u32; 2],
}

#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
pub(crate) enum TileContentIdentity {
    Encoded([u8;32]),
    Stored {bytes:u64,crc32:u32,descriptor:[u8;32]},
    Package {generation:crate::PortableId,offset:u64,bytes:u64,crc32:u32,descriptor:[u8;32]},
}
/// Independently compressed exact samples. Immutable backing
/// can be written repeatedly without readback, conversion or recompression.
pub struct TileBlob {
    resource_id: crate::authored::PortableId,
    owner_identity: u64,
    content_identity: Option<TileContentIdentity>,
    digest: OnceLock<[u8; 32]>,
    expected_digest: Option<[u8; 32]>,
    pub descriptor: PixelDescriptor,
    pub(crate) compressed: Arc<crate::raster_storage::Bytes>,
}
impl std::fmt::Debug for TileBlob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TileBlob")
            .field("owner_identity", &self.owner_identity)
            .field("resource_id", &self.resource_id)
            .field("digest", &self.digest.get())
            .field("descriptor", &self.descriptor)
            .field("compressed_bytes", &self.compressed.len())
            .finish()
    }
}
fn shuffle_samples(descriptor: PixelDescriptor, bytes: &[u8]) -> Vec<u8> {
    let bpp = descriptor
        .bytes_per_pixel()
        .expect("validated multibyte descriptor");
    let pixels = bytes.len() / bpp;
    let mut result = vec![0; bytes.len()];
    for (pixel, source) in bytes.chunks_exact(bpp).enumerate() {
        for (channel, byte) in source.iter().enumerate() {
            result[channel * pixels + pixel] = *byte;
        }
    }
    result
}
fn unshuffle_samples(descriptor: PixelDescriptor, bytes: &[u8]) -> Vec<u8> {
    fn interleave<const N: usize>(bytes: &[u8]) -> Vec<u8> {
        let pixels = bytes.len() / N;
        let planes: [&[u8]; N] = std::array::from_fn(|i| &bytes[i * pixels..(i + 1) * pixels]);
        let mut result = vec![0; bytes.len()];
        for (pixel, destination) in result.as_chunks_mut::<N>().0.iter_mut().enumerate() {
            for (channel, byte) in destination.iter_mut().enumerate() {
                *byte = planes[channel][pixel];
            }
        }
        result
    }
    let bpp = descriptor
        .bytes_per_pixel()
        .expect("validated multibyte descriptor");
    match bpp {
        1 => bytes.to_vec(), 2 => interleave::<2>(bytes), 3 => interleave::<3>(bytes), 4 => interleave::<4>(bytes),
        6 => interleave::<6>(bytes), 8 => interleave::<8>(bytes),
        12 => interleave::<12>(bytes), 16 => interleave::<16>(bytes),
        _ => unreachable!("validated multibyte descriptor"),
    }
}

impl TileBlob {
    pub fn owner_identity(&self) -> u64 { self.owner_identity }
    pub fn encoded_fingerprint(&self) -> Option<[u8; 32]> { match self.content_identity {Some(TileContentIdentity::Encoded(hash))=>Some(hash),_=>None} }
    pub(crate) fn content_identity(&self)->Option<TileContentIdentity> {self.content_identity.or_else(||self.compressed.package_identity(self.resource_id).ok().flatten())}
    pub(crate) fn same_content(&self,other:&Self)->bool {self.same_bytes(other,false)}
    pub(crate) fn same_bytes(&self,other:&Self,paste:bool)->bool {
        if self.descriptor!=other.descriptor {return false;}
        if self.owner_identity==other.owner_identity || Arc::ptr_eq(&self.compressed,&other.compressed) {return true;}
        if let (Some(a),Some(b))=(self.encoded_fingerprint(),other.encoded_fingerprint()) {return self.compressed_len()==other.compressed_len() && a==b;}
        if paste {return self.compressed.same_paste_bytes(&other.compressed);}
        if let (Ok(Some(a)),Ok(Some(b)))=(self.compressed.memory(),other.compressed.memory()) {return a.as_ref()==b.as_ref();}
        if !self.compressed.needs_preparation() && !other.compressed.needs_preparation() && self.compressed_len()!=other.compressed_len() {return false;}
        if let (Some(a),Some(b))=(self.compressed.known_integrity(),other.compressed.known_integrity()) {return a==b;}
        matches!((self.compressed.filtered_integrity(),other.compressed.filtered_integrity()),(Some(a),Some(b)) if a==b)
    }
    pub fn resource_id(&self) -> crate::authored::PortableId { self.resource_id }
    pub(crate) fn alias(&self, resource_id: crate::authored::PortableId) -> Self {
        Self { resource_id, owner_identity: self.owner_identity,
            content_identity: self.content_identity, digest: self.digest.clone(), expected_digest: self.expected_digest, descriptor: self.descriptor, compressed: self.compressed.clone() }
    }
    /// Worst-case encoded ownership reserved before a tile is published.
    pub fn max_compressed_len(descriptor: PixelDescriptor) -> Option<usize> {
        descriptor.byte_len([TILE_SIZE; 2]).map(lz4_flex::block::get_maximum_output_size)
    }
    pub fn encode(descriptor: PixelDescriptor, bytes: &[u8]) -> Result<Self, String> {
        Self::encode_with_id(crate::authored::PortableId::random(), descriptor, bytes)
    }
    pub fn from_filtered_deflate(resource_id: crate::authored::PortableId, descriptor: PixelDescriptor, stored: &[u8]) -> Result<Self, String> {
        let size = descriptor.byte_len([TILE_SIZE; 2]).ok_or("Unsupported raster pixels")?;
        let mut planes = crate::package::archive::inflate(stored, size, true)?;
        for row in planes.as_chunks_mut::<{ TILE_SIZE as usize }>().0 {
            for x in 1..row.len() { row[x] = row[x].wrapping_add(row[x - 1]); }
        }
        Self::encode_with_id(resource_id, descriptor, &unshuffle_samples(descriptor, &planes))
    }
    fn encode_with_id(resource_id: crate::authored::PortableId, descriptor: PixelDescriptor, bytes: &[u8]) -> Result<Self, String> {
        let expected = descriptor
            .byte_len([TILE_SIZE; 2])
            .ok_or("Unsupported raster pixels")?;
        if bytes.len() != expected {
            return Err("Invalid raster tile byte count".into());
        }
        descriptor.validate_samples(bytes)?;
        // Multibyte source channels benefit from byte planes: smooth high
        // bytes no longer alternate with noisy low bytes. This is a reversible
        // permutation, not a precision change.
        let shuffled = (descriptor.bits_per_channel > 8).then(|| shuffle_samples(descriptor, bytes));
        let compressed = compression::compress(shuffled.as_deref().unwrap_or(bytes))?;
        let content_identity = Some(TileContentIdentity::Encoded(Self::descriptor_digest(descriptor, &compressed)));
        Ok(Self {
            resource_id,
            owner_identity: next_tile_owner(),
            content_identity,
            digest: OnceLock::new(),
            expected_digest: None,
            descriptor,
            compressed: Arc::new(Arc::<[u8]>::from(compressed).into()),
        })
    }
    fn descriptor_digest(descriptor: PixelDescriptor, bytes: &[u8]) -> [u8; 32] {
        let mut hash = Sha256::new();
        // Representation participates in identity; equal bytes need not mean
        // equal samples. The descriptor vocabulary is intentionally restricted.
        hash.update(serde_json::to_vec(&descriptor).expect("fixed descriptor"));
        hash.update(bytes);
        hash.finalize().into()
    }
    pub fn compressed_len(&self) -> usize { self.compressed.len() }
    #[cfg(not(target_arch="wasm32"))]
    pub fn compressed_on_worker(&self)->Result<crate::package::ByteRange,String> {self.compressed.read_on_worker()}
    pub fn memory_compressed(&self)->Result<Option<Arc<[u8]>>,String> {self.compressed.memory()}
    pub fn ready_compressed(&self)->Result<Option<crate::package::ByteRange>,String> {self.compressed.ready_bytes()}
    pub fn poll_compressed(&self)->Result<crate::package::RangeState,String> {self.compressed.poll()}
    pub async fn read_compressed(&self)->Result<crate::package::ByteRange,String> {self.compressed.read().await}
    pub fn read_interest(&self)->Result<Option<crate::tile_io::ReadWait>,String> {self.compressed.read_interest()}
    pub(crate) fn has_package_origin(&self)->bool {matches!(self.content_identity,Some(TileContentIdentity::Package {..})) || self.compressed.package_origin()}
    pub fn resident_bytes(&self) -> usize { self.compressed.resident_bytes() }
    fn decode_samples(descriptor: PixelDescriptor, compressed: &[u8]) -> Result<Vec<u8>, String> {
        let size = descriptor.byte_len([TILE_SIZE; 2]).ok_or("Unsupported raster pixels")?;
        let mut bytes = compression::decompress(compressed, size)?;
        if descriptor.bits_per_channel > 8 { bytes = unshuffle_samples(descriptor, &bytes); }
        descriptor.validate_samples(&bytes)?;
        Ok(bytes)
    }
    #[cfg(not(target_arch="wasm32"))]
    pub fn decode_on_worker(&self)->Result<Vec<u8>,String> {
        let compressed=self.compressed_on_worker()?;
        self.decode_bytes_on_worker(&compressed)
    }
    pub fn decode_ready_on_worker(&self)->crate::package::store_io::FileFuture<'_,Vec<u8>> {
        Box::pin(async move {
            #[cfg(not(target_arch="wasm32"))]
            {self.decode_on_worker()}
            #[cfg(target_arch="wasm32")]
            {self.decode_bytes_on_worker(&self.ready_compressed()?.ok_or("Image input bytes were not supplied to the worker")?)}
        })
    }
    pub fn decode_async_on_worker(&self)->crate::package::store_io::FileFuture<'_,Vec<u8>> {
        Box::pin(async move {let bytes=self.read_compressed().await?;self.decode_bytes_on_worker(&bytes)})
    }
    pub fn decode_bytes_on_worker(&self,compressed:&[u8])->Result<Vec<u8>,String> {
        let bytes=Self::decode_samples(self.descriptor,compressed).map_err(|error|self.compressed.fail(error))?;
        if let Some(expected) = self.expected_digest {
            let actual = Self::descriptor_digest(self.descriptor, &bytes);
            if actual != expected { return Err(self.compressed.fail("Raster tile integrity check failed".into())); }
            let _ = self.digest.set(actual);
        }
        Ok(bytes)
    }
    /// Decodes and hashes exact samples on a worker; ordinary identity needs neither.
    #[cfg(not(target_arch="wasm32"))]
    pub fn content_digest(&self) -> Result<[u8; 32], String> {
        if let Some(digest) = self.digest.get() { return Ok(*digest); }
        let compressed = self.compressed_on_worker()?;
        self.content_digest_bytes_on_worker(&compressed)
    }
    pub fn content_digest_bytes_on_worker(&self, compressed: &[u8]) -> Result<[u8; 32], String> {
        if let Some(digest) = self.digest.get() { return Ok(*digest); }
        let bytes = self.decode_bytes_on_worker(compressed)?;
        if let Some(digest) = self.digest.get() { return Ok(*digest); }
        let digest = Self::descriptor_digest(self.descriptor, &bytes);
        let _ = self.digest.set(digest);
        Ok(digest)
    }
    pub(crate) fn from_store(resource_id:crate::PortableId,descriptor:PixelDescriptor,location:Arc<crate::package::session_store::StoreLocation>)->Result<Self,String> {
        if location.length==0 || location.length>MAX_COMPRESSED_TILE_BYTES as u64 || descriptor.byte_len([TILE_SIZE;2]).is_none() {return Err("Invalid stored raster tile".into());}
        Ok(Self {resource_id,owner_identity:next_tile_owner(),descriptor,content_identity:Some(location.content_identity()),digest:OnceLock::new(),expected_digest:None,
            compressed:Arc::new(crate::raster_storage::Bytes::stored(location))})
    }
    pub(crate) fn from_package_range(resource_id:crate::PortableId,descriptor:PixelDescriptor,range:Arc<crate::package::lease::PackageRange>)->Result<Self,String> {
        if range.identity.length()>MAX_COMPRESSED_TILE_BYTES || descriptor.byte_len([TILE_SIZE;2]).is_none() {return Err("Invalid package raster tile".into());}
        let content_identity=range.identity.identity(resource_id).ok();
        Ok(Self {resource_id,owner_identity:next_tile_owner(),descriptor,content_identity,digest:OnceLock::new(),expected_digest:None,
            compressed:Arc::new(crate::raster_storage::Bytes::package(range))})
    }
    pub(crate) fn from_transferred_range(resource_id:crate::PortableId,descriptor:PixelDescriptor,range:Arc<crate::package::lease::PackageRange>,identity:Option<TileContentIdentity>)->Result<Self,String> {
        if let Some(TileContentIdentity::Stored {bytes,crc32,descriptor:digest}|TileContentIdentity::Package {bytes,crc32,descriptor:digest,..})=identity
            && (range.identity.integrity()!=Some(crate::authored::EncodedIntegrity {bytes,crc32}) || crate::package::session_store::tile_fingerprint(resource_id,descriptor,bytes,crc32)?!=digest)
        {
            return Err("Conflicting immutable stored tile identity".into());
        }
        let mut tile=Self::from_package_range(resource_id,descriptor,range)?;
        if identity.is_some() {tile.content_identity=identity;}Ok(tile)
    }
    pub fn from_package(
        resource_id: crate::authored::PortableId,
        descriptor: PixelDescriptor,
        compressed: Arc<[u8]>,
    ) -> Result<Self, String> {
        if compressed.len() > MAX_COMPRESSED_TILE_BYTES { return Err("Oversized compressed raster tile".into()); }
        Self::decode_samples(descriptor, &compressed)?;
        let content_identity=Some(TileContentIdentity::Encoded(Self::descriptor_digest(descriptor,&compressed)));
        Ok(Self { resource_id, owner_identity: next_tile_owner(), descriptor,
            content_identity, digest: OnceLock::new(), expected_digest: None, compressed: Arc::new(compressed.into()) })
    }
    pub fn from_compressed(
        descriptor: PixelDescriptor,
        digest: [u8; 32],
        bytes: Arc<[u8]>,
    ) -> Result<Self, String> {
        Self::from_compressed_with_id(crate::authored::PortableId::random(), descriptor, digest, bytes)
    }
    pub fn from_compressed_with_id(
        resource_id: crate::authored::PortableId,
        descriptor: PixelDescriptor,
        digest: [u8; 32],
        bytes: Arc<[u8]>,
    ) -> Result<Self, String> {
        if bytes.len() > MAX_COMPRESSED_TILE_BYTES {
            return Err("Oversized compressed raster tile".into());
        }
        let result = Self {
            resource_id,
            descriptor,
            owner_identity: next_tile_owner(),
            content_identity: None,
            digest: OnceLock::new(),
            expected_digest: Some(digest),
            compressed: Arc::new(bytes.clone().into()),
        };
        result.decode_bytes_on_worker(&bytes)?;
        Ok(result)
    }

    /// Adopts a validated worker resource without decoding on the receiving owner.
    pub fn from_verified_resource(
        resource_id: crate::authored::PortableId,
        descriptor: PixelDescriptor,
        bytes: Arc<[u8]>,
    ) -> Result<Self, String> {
        Self::from_verified_resource_with_encoded_fingerprint(resource_id,descriptor,bytes,None)
    }
    pub fn from_backed_range(
        resource_id: crate::authored::PortableId,
        descriptor: PixelDescriptor,
        lease: &crate::package::PackageLease,
        offset: u64,
        length: u64,
        crc32: u32,
        encoded_fingerprint: Option<[u8; 32]>,
    ) -> Result<Self, String> {
        let range = lease.range(offset, length, crc32, descriptor, false)?;
        let mut tile = Self::from_package_range(resource_id, descriptor, range)?;
        if let Some(hash) = encoded_fingerprint {
            tile.content_identity = Some(TileContentIdentity::Encoded(hash));
        }
        Ok(tile)
    }
    pub fn from_verified_resource_with_encoded_fingerprint(
        resource_id: crate::authored::PortableId,
        descriptor: PixelDescriptor,
        bytes: Arc<[u8]>,
        encoded_fingerprint: Option<[u8;32]>,
    ) -> Result<Self, String> {
        Self::from_verified_resource_with_content_identity(resource_id,descriptor,bytes,encoded_fingerprint.map(TileContentIdentity::Encoded))
    }
    pub(crate) fn from_verified_resource_with_content_identity(
        resource_id:crate::PortableId,descriptor:PixelDescriptor,bytes:Arc<[u8]>,content_identity:Option<TileContentIdentity>,
    )->Result<Self,String> {
        if bytes.is_empty() || bytes.len() > MAX_COMPRESSED_TILE_BYTES || descriptor.byte_len([TILE_SIZE; 2]).is_none() {
            return Err("Invalid raster worker blob".into());
        }
        if let Some(TileContentIdentity::Stored {bytes:length,crc32,descriptor:digest}|TileContentIdentity::Package {bytes:length,crc32,descriptor:digest,..})=content_identity {
            crate::package::session_store::validate_tile_identity(resource_id,descriptor,&bytes,length,crc32,digest)?;
        }
        Ok(Self { resource_id, owner_identity: next_tile_owner(), descriptor,
            content_identity, digest: OnceLock::new(), expected_digest: None, compressed: Arc::new(bytes.into()) })
    }
}

/// A dirty tile's queue-ordered capture. Its CPU data is published once by the
/// readback/compression worker. Cloning a revision only clones these handles.
#[derive(Debug)]
struct TilePublication {
    data: Publication<TileBlob>,
    descriptor: PixelDescriptor,
    canonical: Option<Arc<CanonicalName>>,
}
#[derive(Clone, Debug)]
pub struct RasterTile(Arc<TilePublication>);
impl RasterTile {
    /// The native layout is known before readback completes. History can charge
    /// the correct pending payload even while document precision is changing.
    pub fn pending(descriptor: PixelDescriptor) -> Self {
        Self(Arc::new(TilePublication {
            data: Publication::default(),
            descriptor,
            canonical: None,
        }))
    }
    pub fn pending_from_live(descriptor: PixelDescriptor, before: ContentVersion) -> (Self, CanonicalWriter) {
        let writer = CanonicalWriter::new(before);
        (Self(Arc::new(TilePublication { data: Publication::default(), descriptor, canonical: Some(writer.0.clone()) })), writer)
    }
    pub fn content_version(&self) -> ContentVersion {
        self.0.canonical.as_ref().map_or_else(|| ContentName::captured(self).into(), |name| name.version())
    }
    pub fn capture_name(&self) -> ContentName { ContentName::captured(self) }
    pub fn descriptor(&self) -> PixelDescriptor {
        self.0.descriptor
    }
    pub fn identity(&self) -> u64 {
        self.0.data.id
    }
    pub fn backed(blob: TileBlob) -> Self {
        Self::backed_shared(Arc::new(blob))
    }
    pub fn backed_shared(blob: Arc<TileBlob>) -> Self {
        let tile = Self::pending(blob.descriptor);
        tile.0.data.publish(Ok(blob)).expect("new tile");
        tile
    }
    pub fn publish(&self, value: Result<TileBlob, String>) -> Result<(), String> {
        if value
            .as_ref()
            .is_ok_and(|blob| blob.descriptor != self.0.descriptor)
        {
            let error = "Raster capture changed its declared pixel representation".to_string();
            self.0.data.publish(Err(error.clone()))?;
            return Err(error);
        }
        self.0.data.publish(value.map(Arc::new))
    }
    pub fn try_backing(&self) -> Option<Result<Arc<TileBlob>, String>> {
        self.0.data.get()
    }
    pub(crate) fn try_backing_if(&self, want: impl FnOnce(crate::authored::PortableId) -> bool) -> Option<Result<Arc<TileBlob>, String>> {
        self.0.data.get_if(|blob| want(blob.resource_id()))
    }
    pub(crate) fn resource_id_if_backed(&self) -> Option<crate::authored::PortableId> {
        let state = self.0.data.value.lock().ok()?;
        state.as_ref()?.as_ref().ok().map(|blob| blob.resource_id())
    }
    pub fn fail(&self, failure: RasterFailure) -> Result<(), String> {
        self.0.data.settle(Err(failure))
    }
    pub fn try_backing_outcome(&self) -> Option<Result<Arc<TileBlob>, RasterFailure>> {
        self.0.data.outcome()
    }
    pub fn wait_backing(&self) -> Result<Arc<TileBlob>, String> {
        self.0.data.wait()
    }
    pub async fn await_backing(&self) -> Result<Arc<TileBlob>, String> {
        self.0.data.wait_async().await
    }
    pub async fn await_backing_cancellable(&self, cancelled: &AtomicBool) -> Result<Arc<TileBlob>, String> {
        self.0.data.wait_async_cancellable(Some(cancelled)).await
    }
    pub fn wait_backing_cancellable(&self, cancelled: &AtomicBool) -> Result<Arc<TileBlob>, String> {
        self.0.data.wait_cancellable(Some(cancelled))
    }
    pub fn same_capture(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Legacy saved Watercolor material for the wetness plane.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RasterWatercolor {
    pub wet_edge: f32,
    pub burnt_edge: f32,
    pub edge_width: f32,
}

#[derive(Clone, Debug, Default)]
pub struct RasterData {
    pub tiles: RasterTiles,
    pub watercolor: Option<RasterWatercolor>,
}
impl RasterData {
    pub fn same_tiles(&self, other: &Self) -> bool {
        self.watercolor == other.watercolor
            && self.tiles.len() == other.tiles.len()
            && self
                .tiles
                .iter()
                .zip(other.tiles.iter())
                .all(|((ka, ta), (kb, tb))| ka == kb && ta.same_capture(tb))
    }
    pub fn has_plane(&self, plane: RasterPlane) -> bool {
        self.tiles.range(TileKey { plane, coordinate: [0; 2] }..=TileKey { plane, coordinate: [u32::MAX; 2] }).next().is_some()
    }
    pub fn host_backed(&self) -> bool {
        self.tiles
            .values()
            .all(|tile| matches!(tile.try_backing(), Some(Ok(_))))
    }
    pub fn resident_bytes(&self) -> usize {
        self.tiles
            .values()
            .filter_map(|tile| tile.try_backing()?.ok())
            .map(|blob| blob.resident_bytes())
            .sum()
    }
    pub fn validate(
        &self,
        extent: [u32; 2],
        mask: bool,
        color: crate::color::DocumentColor,
    ) -> Result<(), String> {
        self.validate_index(extent, mask, color)?;
        for (key, tile) in &self.tiles {
            if tile.wait_backing()?.descriptor != key.plane.descriptor(color) {
                return Err("Raster plane has the wrong pixel representation".into());
            }
        }
        Ok(())
    }
    /// Validate topology without awaiting unrelated tile captures. Restoration
    /// checks each replacement's representation when it decodes that tile.
    pub fn validate_index(
        &self,
        extent: [u32; 2],
        mask: bool,
        color: crate::color::DocumentColor,
    ) -> Result<(), String> {
        if let Some(w) = self.watercolor
            && (mask
                || ![w.wet_edge, w.burnt_edge, w.edge_width]
                    .into_iter()
                    .all(f32::is_finite)
                || !(0.0..=1.0).contains(&w.wet_edge)
                || !(0.0..=1.0).contains(&w.burnt_edge)
                || !(1.0..=16.0).contains(&w.edge_width))
        {
            return Err("Invalid raster watercolor state".into());
        }
        for (key, tile) in &self.tiles {
            if key.coordinate[0] >= extent[0].div_ceil(TILE_SIZE)
                || key.coordinate[1] >= extent[1].div_ceil(TILE_SIZE)
                || mask != (key.plane == RasterPlane::Mask)
                || (key.plane == RasterPlane::WatercolorWetness && self.watercolor.is_none())
            {
                return Err("Invalid raster tile coordinates or plane".into());
            }
            if tile.descriptor() != key.plane.descriptor(color) {
                return Err("Raster plane has the wrong pixel representation".into());
            }
        }
        Ok(())
    }
}

/// A revision is a stable identity even before its GPU work is submitted. The
/// renderer publishes its sparse index, then the worker publishes tile backing.
/// Durability is deliberately absent: only atomic file publication grants it.
#[derive(Clone, Debug)]
pub struct RasterRevision(Arc<RasterPublication>, Arc<Mutex<Option<Arc<crate::liquify::State>>>>);
pub type RasterIdentity = u64;
#[derive(Debug)]
struct RasterPublication {
    data: Publication<RasterData>,
    pending_bytes: AtomicU64,
    pending_tiles: AtomicU64,
    sound_at: AtomicU64,
}
impl Default for RasterRevision {
    fn default() -> Self {
        Self::backed(RasterData::default())
    }
}
impl PartialEq for RasterRevision {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
            || match (self.try_data(), other.try_data()) {
                (Some(Ok(a)), Some(Ok(b))) => {
                    a.tiles.is_empty() && b.tiles.is_empty() && a.watercolor == b.watercolor
                }
                _ => false,
            }
    }
}
impl RasterRevision {
    /// Pending work may still succeed. Only an explicit producer failure makes
    /// a revision unusable for restoration or history navigation.
    pub fn failed(&self) -> bool {
        match self.try_data() {
            Some(Err(_)) => true,
            Some(Ok(data)) => {
                let failures = FAILURES.load(Ordering::Acquire);
                if self.0.sound_at.load(Ordering::Acquire) == failures {
                    return false;
                }
                let failed = data.tiles.values().any(|t| matches!(t.try_backing(), Some(Err(_))));
                if !failed {
                    self.0.sound_at.store(failures, Ordering::Release);
                }
                failed
            }
            None => false,
        }
    }
    pub fn identity(&self) -> RasterIdentity {
        self.0.data.id
    }
    pub fn is_empty(&self) -> bool {
        matches!(self.try_data(), Some(Ok(data)) if data.tiles.is_empty() && data.watercolor.is_none())
    }
    pub fn same_tiles(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
            || matches!(
                (self.try_data(), other.try_data()),
                (Some(Ok(a)), Some(Ok(b))) if a.same_tiles(&b)
            )
    }
    pub fn content_fingerprint(&self) -> Option<u64> {
        let data = self.try_data()?.ok()?;
        let mut bytes = Vec::with_capacity(data.tiles.len() * 25 + 12);
        for (key, tile) in data.tiles.iter() {
            let blob = tile.try_backing()?.ok()?;
            bytes.push(key.plane as u8);
            bytes.extend(key.coordinate.iter().flat_map(|value| value.to_le_bytes()));
            bytes.extend(blob.resource_id().bytes());
        }
        if let Some(RasterWatercolor { wet_edge, burnt_edge, edge_width }) = data.watercolor {
            bytes.extend([wet_edge, burnt_edge, edge_width].iter().flat_map(|value| value.to_bits().to_le_bytes()));
        }
        Some(bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)))
    }
    pub fn pending() -> Self {
        Self::pending_within(MAX_CAPTURE_BYTES)
    }
    /// A pending revision whose capture holds at most `bytes`, such as an
    /// empty new layer that operations write known pages into.
    pub fn pending_within(bytes: u64) -> Self {
        Self(Arc::new(RasterPublication {
            data: Publication::default(),
            pending_bytes: AtomicU64::new(bytes),
            pending_tiles: AtomicU64::new(u64::MAX),
            sound_at: AtomicU64::new(0),
        }), Arc::default())
    }
    /// A producer admitting a larger native publication must account its
    /// retained output before allocating it. This is not an allocation target;
    /// published tile identities replace the reservation in history accounting.
    pub fn reserve_pending_bytes(&self, bytes: u64) {
        self.0.pending_bytes.fetch_max(bytes, Ordering::Relaxed);
    }
    pub fn bound_pending_tiles(&self, tiles: usize) {
        self.0.pending_tiles.fetch_min(tiles as u64, Ordering::Relaxed);
    }
    pub fn tile_bound(&self, domain_tiles: usize) -> usize {
        match self.try_data() {
            Some(Ok(data)) => data.tiles.len(),
            Some(Err(_)) => 0,
            None => usize::try_from(self.0.pending_tiles.load(Ordering::Relaxed)).unwrap_or(usize::MAX).min(domain_tiles),
        }
    }
    pub(crate) fn pending_bytes(&self) -> usize {
        usize::try_from(self.0.pending_bytes.load(Ordering::Relaxed)).unwrap_or(usize::MAX)
    }
    pub fn backed(data: RasterData) -> Self {
        let revision = Self::pending();
        revision.publish(Ok(data)).expect("new revision");
        revision
    }
    pub fn publish(&self, value: Result<RasterData, String>) -> Result<(), String> {
        self.0.data.publish(value.map(Arc::new))
    }
    pub fn fail(&self, failure: RasterFailure) -> Result<(), String> {
        self.0.data.settle(Err(failure))
    }
    /// The failures of the revision and of its tiles' backing, each read once.
    pub fn failures(&self) -> Vec<RasterFailure> {
        match self.0.data.outcome() {
            None => Vec::new(),
            Some(Err(failure)) => vec![failure],
            Some(Ok(data)) => data.tiles.values().filter_map(|tile| tile.try_backing_outcome()?.err()).collect(),
        }
    }
    pub fn try_data(&self) -> Option<Result<Arc<RasterData>, String>> {
        self.0.data.get()
    }
    pub fn wait_data(&self) -> Result<Arc<RasterData>, String> {
        self.0.data.wait()
    }
    pub async fn await_data(&self) -> Result<Arc<RasterData>, String> {
        self.0.data.wait_async().await
    }
    pub async fn await_data_cancellable(&self, cancelled: &AtomicBool) -> Result<Arc<RasterData>, String> {
        self.0.data.wait_async_cancellable(Some(cancelled)).await
    }
    pub fn wait_data_cancellable(&self, cancelled: &AtomicBool) -> Result<Arc<RasterData>, String> {
        self.0.data.wait_cancellable(Some(cancelled))
    }
    pub fn host_backed(&self) -> bool {
        matches!(self.try_data(), Some(Ok(data)) if data.host_backed())
    }
    pub fn liquify(&self) -> Option<Arc<crate::liquify::State>> {
        self.1.lock().ok()?.clone()
    }
    pub fn set_liquify(&self, state: Arc<crate::liquify::State>) {
        *self.1.lock().expect("liquify revision") = Some(state);
    }
    pub fn drop_liquify(&self) {
        self.1.lock().expect("liquify revision").take();
    }
    pub fn without_liquify(&self) -> Self {
        Self(self.0.clone(), Arc::default())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn tile_resource_identity_preserves_saved_compression_and_samples() {
        let descriptor = crate::color::PixelDescriptor::COVERAGE8;
        let samples = vec![81; (super::TILE_SIZE * super::TILE_SIZE) as usize];
        let original = super::TileBlob::encode(descriptor, &samples).unwrap();
        assert!(original.digest.get().is_none());
        assert!(original.encoded_fingerprint().is_some());
        let alias = original.alias(crate::authored::PortableId::random());
        assert_eq!(alias.owner_identity(), original.owner_identity());
        assert_eq!(alias.encoded_fingerprint(), original.encoded_fingerprint());
        assert_eq!(original.decode_on_worker().unwrap(), samples);
        assert!(original.digest.get().is_none(), "ordinary decode does not compute a content hash");
        let encoded = original.compressed_on_worker().map(|range| range.into_arc()).unwrap();
        let restored = super::TileBlob::from_compressed_with_id(original.resource_id(), descriptor, original.content_digest().unwrap(), encoded.clone()).unwrap();
        assert_eq!(restored.resource_id(), original.resource_id());
        assert!(restored.encoded_fingerprint().is_none());
        assert!(std::sync::Arc::ptr_eq(&restored.compressed_on_worker().map(|range| range.into_arc()).unwrap(), &encoded));
        assert_eq!(restored.decode_on_worker().unwrap(), samples);
        let package = super::TileBlob::from_package(original.resource_id(), descriptor, encoded.clone()).unwrap();
        assert!(package.digest.get().is_none(), "package validation does not compute a content hash");
        assert_eq!(package.encoded_fingerprint(),original.encoded_fingerprint());
        let adopted = super::TileBlob::from_verified_resource(original.resource_id(), descriptor, encoded.clone()).unwrap();
        assert!(adopted.encoded_fingerprint().is_none());
        assert!(adopted.digest.get().is_none());
        assert_ne!(package.owner_identity(), original.owner_identity());
        assert_ne!(restored.owner_identity(), original.owner_identity());
        assert_eq!(package.content_digest().unwrap(), original.content_digest().unwrap());
        assert!(package.digest.get().is_some());
        assert_eq!(package.decode_on_worker().unwrap(), samples);
        assert_eq!(package.resource_id(), original.resource_id());
        assert!(std::sync::Arc::ptr_eq(&package.compressed_on_worker().map(|range| range.into_arc()).unwrap(), &encoded));
        let independent = super::TileBlob::encode(descriptor, &samples).unwrap();
        assert_ne!(independent.resource_id(), original.resource_id());
        assert_ne!(independent.owner_identity(), original.owner_identity());
        assert_eq!(independent.encoded_fingerprint(), original.encoded_fingerprint());
        assert_eq!(independent.content_digest().unwrap(), original.content_digest().unwrap());
    }

    use super::*;
    #[test]
    fn encoded_fingerprints_distinguish_descriptors_with_equal_compressed_bytes() {
        use crate::color::{AlphaAssociation, SampleType, TransferEncoding};
        let rgba = PixelDescriptor { sample: SampleType::Unsigned, channels: 4, bits_per_channel: 8,
            encoding: TransferEncoding::Srgb, alpha: AlphaAssociation::Straight };
        let rgba16 = PixelDescriptor { bits_per_channel: 16, encoding: TransferEncoding::Linear, ..rgba };
        for (first, second) in [
            (rgba, PixelDescriptor { alpha: AlphaAssociation::PremultipliedLinear, ..rgba }),
            (rgba, PixelDescriptor { encoding: TransferEncoding::Linear, ..rgba }),
            (rgba16, PixelDescriptor { sample: SampleType::Float, ..rgba16 }),
            (PixelDescriptor { bits_per_channel: 16, ..PixelDescriptor::COVERAGE8 },
                PixelDescriptor { channels: 2, alpha: AlphaAssociation::Straight, ..PixelDescriptor::COVERAGE8 }),
        ] {
            let first = TileBlob::encode(first, &vec![0; first.byte_len([TILE_SIZE; 2]).unwrap()]).unwrap();
            let second = TileBlob::encode(second, &vec![0; second.byte_len([TILE_SIZE; 2]).unwrap()]).unwrap();
            assert_eq!(first.compressed_on_worker().map(|range| range.into_arc()).unwrap(), second.compressed_on_worker().map(|range| range.into_arc()).unwrap());
            assert_ne!(first.encoded_fingerprint(), second.encoded_fingerprint());
            assert!(first.digest.get().is_none());
            assert!(second.digest.get().is_none());
        }
    }
    #[test]
    fn multibyte_tiles_preserve_every_channel_and_validate_integrity() {
        use crate::color::{AlphaAssociation, SampleType, TransferEncoding};
        for (sample, bits, channels) in [
            (SampleType::Unsigned, 16, 1), (SampleType::Unsigned, 16, 2),
            (SampleType::Unsigned, 16, 3), (SampleType::Unsigned, 16, 4),
            (SampleType::Float, 16, 3), (SampleType::Float, 16, 4),
            (SampleType::Float, 32, 3), (SampleType::Float, 32, 4),
        ] {
            let descriptor = PixelDescriptor {
                sample, bits_per_channel: bits, channels, encoding: TransferEncoding::Linear,
                alpha: if channels == 2 || channels == 4 { AlphaAssociation::Straight } else { AlphaAssociation::None },
            };
            let bytes: Vec<_> = (0..65536 * u32::from(channels)).flat_map(|i| {
                let code = (i.wrapping_mul(103) ^ (i / 37)) as u16;
                if bits == 32 { (f32::from(code) / 65535.).to_le_bytes().to_vec() }
                else { (if sample == SampleType::Float { code % 0x3c00 } else { code }).to_le_bytes().to_vec() }
            }).collect();
            let blob = TileBlob::encode(descriptor, &bytes).unwrap();
            assert_eq!(blob.decode_on_worker().unwrap(), bytes, "{descriptor:?}");
            let mut digest = blob.content_digest().unwrap();
            digest[7] ^= 1;
            assert!(TileBlob::from_compressed(descriptor, digest, blob.compressed_on_worker().map(|range| range.into_arc()).unwrap()).is_err());
        }
    }
    #[test]
    fn pending_history_charges_each_retained_tiles_own_precision() {
        use crate::color::{DocumentColor, SampleDepth, RgbSpace};
        use crate::{Document, Edit, Editor};
        for (bits, expected_undo) in [(8, 4), (16, 2), (32, 1)] {
            // Even while the current document is still sRGB8, old revision
            // tickets own their layout. No pixel allocation/readback is needed
            // to enforce the 512 MiB history ceiling. 450 tiles leave room
            // for the codec's worst-case expansion within that ceiling.
            let mut document = Document::new(crate::authored::PortableId::random(), 6400, 5120, crate::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() })
                .with_memory(crate::DocumentMemory::new(crate::MemoryBudget::with_facts(Default::default()), None));
            let color = DocumentColor {
                space: RgbSpace::ProPhoto,
                depth: match bits { 8 => SampleDepth::U8, 16 => SampleDepth::U16, _ => SampleDepth::F32 },
            };
            document.artwork.compositions.get_mut(document.artwork.root).unwrap().color = color;
            let mut editor = Editor::new(document);
            let descriptor = color.paint_descriptor();
            for _ in 0..3 {
                let data = RasterData {
                    tiles: (0..450)
                        .map(|i| {
                            (
                                TileKey {
                                    plane: RasterPlane::Color,
                                    coordinate: [i % 25, i / 25],
                                },
                                RasterTile::pending(descriptor),
                            )
                        })
                        .collect(),
                    watercolor: None,
                };
                editor
                    .perform(Edit::SetRaster {
                        target: editor.document().working.target.unwrap(),
                        revision: RasterRevision::backed(data),
                    })
                    .unwrap();
            }
            let mut composition = editor.document().composition().clone(); composition.color = DocumentColor::default();
            editor.perform(Edit::Batch(vec![
                Edit::SetRaster { target: editor.document().working.target.unwrap(), revision: RasterRevision::backed(RasterData::default()) },
                Edit::Composition(crate::authored::RecordChange::replace(&editor.document().artwork.compositions, editor.document().artwork.root, Some(composition)).unwrap()),
            ])).unwrap();
            let mut restored = 0;
            while editor.undo().unwrap() {
                restored += 1;
            }
            assert_eq!(restored, expected_undo, "{bits}-bit ticket accounting");
        }
    }
    #[test]
    fn pending_native_layout_is_stable_and_rejects_mismatched_publication() {
        use crate::color::{DocumentColor, SampleDepth, RgbSpace};
        let color = DocumentColor {
            space: RgbSpace::ProPhoto,
            depth: SampleDepth::U16,
        };
        let descriptor = RasterPlane::Color.descriptor(color);
        let tile = RasterTile::pending(descriptor);
        assert_eq!(tile.descriptor().byte_len([TILE_SIZE; 2]), Some(524288));
        let data = RasterData {
            tiles: RasterTiles::from([(
                TileKey {
                    plane: RasterPlane::Color,
                    coordinate: [0, 0],
                },
                tile.clone(),
            )]),
            watercolor: None,
        };
        data.validate_index([256; 2], false, color).unwrap();
        assert!(
            data.validate_index(
                [256; 2],
                false,
                DocumentColor {
                    depth: SampleDepth::U8,
                    ..color
                }
            )
            .is_err()
        );
        let wetness = TileKey { plane: RasterPlane::WatercolorWetness, coordinate: [0, 0] };
        let mut watercolor = RasterData { tiles: RasterTiles::from([(wetness, RasterTile::pending(RasterPlane::WatercolorWetness.descriptor(color)))]), watercolor: None };
        assert!(watercolor.validate_index([256; 2], false, color).is_err());
        watercolor.watercolor = Some(RasterWatercolor { wet_edge: 0.5, burnt_edge: 0.5, edge_width: 2. });
        watercolor.validate_index([256; 2], false, color).unwrap();
        let wrong = TileBlob::encode(crate::color::SRGB8_PAINT, &vec![0; 262144]).unwrap();
        assert!(tile.publish(Ok(wrong)).is_err());
        assert!(matches!(tile.try_backing(), Some(Err(_))));
        assert_eq!(tile.descriptor(), descriptor);
    }
    #[test]
    fn failed_raster_suffix_recovers_atomically_without_redoing_lost_pixels() {
        use crate::{Document, Edit, Editor};
        for tile_failure in [false, true] {
            let mut editor = Editor::new(Document::new(crate::authored::PortableId::random(), 256, 256, crate::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }));
            let first = RasterRevision::backed(RasterData::default());
            editor
                .perform(Edit::SetRaster {
                    target: editor.document().working.target.unwrap(),
                    revision: first.clone(),
                })
                .unwrap();
            let checkpoint = editor.checkpoint();
            let pending = RasterRevision::pending();
            editor
                .perform(Edit::SetRaster {
                    target: editor.document().working.target.unwrap(),
                    revision: pending.clone(),
                })
                .unwrap();
            assert_eq!(
                editor.recover_failed_rasters().unwrap(),
                0,
                "pending is not failed"
            );
            if tile_failure {
                let tile = RasterTile::pending(RasterPlane::Color.descriptor(Default::default()));
                tile.publish(Err("readback failed".into())).unwrap();
                pending
                    .publish(Ok(RasterData {
                        tiles: RasterTiles::from([(
                            TileKey {
                                plane: RasterPlane::Color,
                                coordinate: [0, 0],
                            },
                            tile,
                        )]),
                        ..Default::default()
                    }))
                    .unwrap();
            } else {
                pending.publish(Err("encoding failed".into())).unwrap();
            }
            assert_eq!(editor.recover_failed_rasters().unwrap(), 1);
            assert_eq!(editor.checkpoint(), checkpoint);
            assert_eq!(editor.document().target_raster(editor.document().working.target.unwrap()).unwrap(), &first);
            assert!(!editor.can_redo());
            assert!(editor.undo().unwrap());
            assert!(editor.redo().unwrap());
            assert_eq!(editor.document().target_raster(editor.document().working.target.unwrap()).unwrap(), &first);
            assert_eq!(editor.recover_failed_rasters().unwrap(), 0);
        }
        let mut document = Document::new(crate::authored::PortableId::random(), 256, 256, crate::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        let missing = RasterRevision::pending();
        document.apply(Edit::SetRaster { target: document.working.target.unwrap(), revision: missing.clone() }).unwrap();
        missing.publish(Err("lost source".into())).unwrap();
        let mut editor = Editor::new(document.clone());
        assert!(editor.recover_failed_rasters().is_err());
        assert_eq!(
            editor.document(),
            &document,
            "failure cannot partially roll back"
        );

        let mut editor = Editor::new(Document::new(crate::authored::PortableId::random(), 256, 256, crate::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }));
        let pending = RasterRevision::pending();
        editor
            .perform(Edit::SetRaster {
                target: editor.document().working.target.unwrap(),
                revision: pending.clone(),
            })
            .unwrap();
        editor.undo().unwrap();
        pending
            .publish(Err("abandoned queued frame".into()))
            .unwrap();
        assert!(editor.can_redo());
        assert_eq!(editor.recover_failed_rasters().unwrap(), 0);
        assert!(
            !editor.can_redo(),
            "late failure cannot be restored through redo"
        );
    }
    #[test]
    fn failed_pixels_are_unpublished_but_no_longer_arriving() {
        use crate::{Document, Edit, Editor};
        for undone in [false, true] {
            let mut editor = Editor::new(Document::new(crate::authored::PortableId::random(), 256, 256, crate::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }));
            let target = editor.document().working.target.unwrap();
            let revision = RasterRevision::pending();
            editor.perform(Edit::SetRaster { target, revision: revision.clone() }).unwrap();
            if undone { editor.undo().unwrap(); }
            assert_eq!((editor.has_unpublished_rasters(), editor.has_arriving_rasters()), (true, true), "undone={undone}");
            revision.fail(RasterFailure::Failed("Raster mapping timed out".into())).unwrap();
            assert_eq!((editor.has_unpublished_rasters(), editor.has_arriving_rasters()), (true, false), "undone={undone}");
        }
    }

    #[test]
    fn a_failed_amend_is_withdrawn_to_the_revision_it_replaced() {
        use crate::{Document, Edit, Editor};
        let mut editor = Editor::new(Document::new(crate::authored::PortableId::random(), 256, 256, crate::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }));
        let target = editor.document().working.target.unwrap();
        let amend = |editor: &mut Editor| { let revision = RasterRevision::pending(); editor.amend(Edit::SetRaster { target, revision: revision.clone() }).unwrap(); revision };
        let first = RasterRevision::backed(RasterData::default());
        editor.perform(Edit::SetRaster { target, revision: first.clone() }).unwrap();
        let checkpoint = editor.checkpoint();
        for chain in [1, 2] {
            let pending = (0..chain).map(|_| amend(&mut editor)).last().unwrap();
            assert_eq!((editor.recover_failed_rasters().unwrap(), editor.document().target_raster(target).unwrap()), (0, &pending), "pending is not failed");
            pending.publish(Err("refused".into())).unwrap();
            assert_eq!(editor.recover_failed_rasters().unwrap(), 0, "the amended entry stays in history");
            assert_eq!((editor.document().target_raster(target).unwrap(), editor.checkpoint()), (&first, checkpoint), "{chain} unsubmitted amends return to the revision they replaced");
        }
        let second = amend(&mut editor);
        second.publish(Ok(RasterData::default())).unwrap();
        editor.finish_raster_submission();
        let submitted = editor.checkpoint();
        amend(&mut editor).publish(Err("refused".into())).unwrap();
        assert_eq!(editor.recover_failed_rasters().unwrap(), 0);
        assert_eq!((editor.document().target_raster(target).unwrap(), editor.checkpoint()), (&second, submitted), "a submitted amend is the revision a later one returns to");
        assert!(editor.undo().unwrap() && editor.document().target_raster(target).unwrap().is_empty() && !editor.undo().unwrap(), "the amended entry is still one Undo step");
    }
    #[test]
    fn a_refresh_replaces_the_root_outside_history_and_rolls_back_only_while_current() {
        use crate::{Document, Edit, Editor};
        let mut editor = Editor::new(Document::new(crate::authored::PortableId::random(), 256, 256, crate::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }));
        let target = editor.document().working.target.unwrap();
        let root = |editor: &Editor| editor.document().target_raster(target).unwrap().identity();
        let before = root(&editor);
        let stroke = RasterRevision::backed(RasterData::default());
        editor.perform(Edit::SetRaster { target, revision: stroke.clone() }).unwrap();
        let (checkpoint, revision) = (editor.checkpoint(), editor.document().revision);
        assert!(editor.refresh_raster(target, before, RasterRevision::pending()).is_err());
        assert_eq!((root(&editor), editor.document().revision), (stroke.identity(), revision), "a stale expectation leaves the root");

        let failed = RasterRevision::pending();
        editor.refresh_raster(target, stroke.identity(), failed.clone()).unwrap();
        assert_eq!((root(&editor), editor.checkpoint(), editor.document().revision), (failed.identity(), checkpoint, revision + 1));
        assert!(editor.refresh_raster(target, failed.identity(), RasterRevision::pending()).is_err(), "one refresh of a layer at a time");
        failed.publish(Err("refused".into())).unwrap();
        assert_eq!(editor.recover_failed_rasters().unwrap(), 0);
        assert_eq!((root(&editor), editor.checkpoint()), (stroke.identity(), checkpoint), "a refresh that fails while current restores its predecessor");

        let refreshed = RasterRevision::pending();
        editor.refresh_raster(target, stroke.identity(), refreshed.clone()).unwrap();
        refreshed.publish(Ok(RasterData::default())).unwrap();
        editor.settle_refreshes().unwrap();
        assert!(editor.undo().unwrap() && root(&editor) == before && !editor.can_undo(), "a refresh adds no Undo step");
        assert!(editor.redo().unwrap() && root(&editor) == refreshed.identity() && editor.checkpoint() == checkpoint, "Redo returns to the refreshed root");

        let late = RasterRevision::pending();
        editor.refresh_raster(target, refreshed.identity(), late.clone()).unwrap();
        assert!(editor.undo().unwrap() && root(&editor) == before);
        late.publish(Err("refused".into())).unwrap();
        assert_eq!(editor.recover_failed_rasters().unwrap(), 0);
        assert_eq!(root(&editor), before, "a refresh that fails after Undo leaves the Undo result");
        assert!(!editor.can_redo(), "ordinary failed-root handling drops the Redo step that held it");
    }
    #[test]
    fn a_failed_pen_down_capture_keeps_both_strokes_in_history() {
        use crate::{Document, Edit, Editor};
        for failed_stroke in [false, true] {
            let mut editor = Editor::new(Document::new(crate::authored::PortableId::random(), 256, 256, crate::DocumentNames { paint: "Ink".into(), paper: "Paper".into() }));
            let target = editor.document().working.target.unwrap();
            let prior = RasterRevision::backed(RasterData::default());
            editor.perform(Edit::SetRaster { target, revision: prior.clone() }).unwrap();
            let checkpoint = editor.checkpoint();
            let saved = RasterRevision::pending();
            editor.refresh_raster(target, prior.identity(), saved.clone()).unwrap();
            let boundary = RasterRevision::pending();
            editor.refresh_submitted_wash(target, saved.identity(), boundary.clone()).unwrap();
            let next = RasterRevision::pending();
            editor.perform(Edit::SetRaster { target, revision: next.clone() }).unwrap();
            boundary.publish(Err("capture refused".into())).unwrap();
            editor.settle_refreshes().unwrap();
            saved.publish(Err("save capture refused".into())).unwrap();
            next.publish(if failed_stroke { Err("stroke refused".into()) } else { Ok(RasterData::default()) }).unwrap();
            assert_eq!(editor.recover_failed_rasters().unwrap(), usize::from(failed_stroke));
            if !failed_stroke { assert!(editor.undo().unwrap()); }
            assert_eq!((editor.checkpoint(), editor.document().target_raster(target)), (checkpoint, Some(&prior)));
            assert!(editor.undo().unwrap());
        }
    }
    #[test]
    fn a_refresh_needs_a_backed_predecessor_and_history_shares_its_held_tiles() {
        use crate::{Document, Edit, Editor, RecordChange};
        let mut editor = Editor::new(Document::new(crate::authored::PortableId::random(), 512, 512, crate::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }));
        let target = editor.document().working.target.unwrap();
        let descriptor = RasterPlane::Color.descriptor(editor.document().composition().color);
        let size = descriptor.byte_len([TILE_SIZE; 2]).unwrap();
        let tile = |seed: u64| RasterTile::backed(TileBlob::encode(descriptor, &(0..size as u64).map(|i| (i.wrapping_add(seed).wrapping_mul(2654435761) >> 13) as u8).collect::<Vec<_>>()).unwrap());
        let key = |coordinate| TileKey { plane: RasterPlane::Color, coordinate };
        let raster = |tiles: Vec<([u32; 2], RasterTile)>| RasterRevision::backed(RasterData { tiles: tiles.into_iter().map(|(at, tile)| (key(at), tile)).collect(), watercolor: None });

        let unbacked = raster(vec![([0, 0], RasterTile::pending(descriptor))]);
        editor.perform(Edit::SetRaster { target, revision: unbacked.clone() }).unwrap();
        assert!(editor.refresh_raster(target, unbacked.identity(), RasterRevision::pending()).is_err(), "a predecessor still awaiting backing cannot be restored");
        assert!(editor.undo().unwrap());

        let (first, second) = (tile(1), tile(2));
        editor.perform(Edit::SetRaster { target, revision: raster(vec![([0, 0], first.clone()), ([1, 0], second.clone())]) }).unwrap();
        let stroke = raster(vec![([0, 0], first.clone()), ([1, 0], second.clone()), ([0, 1], tile(3))]);
        editor.perform(Edit::SetRaster { target, revision: stroke.clone() }).unwrap();
        let refreshed = RasterRevision::pending();
        editor.refresh_raster(target, stroke.identity(), refreshed.clone()).unwrap();
        let shared = [&first, &second].map(|tile| tile.try_backing().unwrap().unwrap().resident_bytes()).iter().sum::<usize>();
        let occurrence = editor.document().working.occurrence.unwrap();
        let mut layer = editor.document().artwork.occurrences.get(occurrence).unwrap().clone();
        layer.opacity = 0.5;
        let edit = Edit::Occurrence(RecordChange::replace(&editor.document().artwork.occurrences, occurrence, Some(layer)).unwrap());
        editor.perform_with_history_budget(edit, shared / 2).unwrap();
        assert_eq!(editor.undo.len(), 3, "history keeps the tiles it shares with the root the pending refresh may restore");
        refreshed.publish(Ok(RasterData { tiles: [(key([0, 0]), first), (key([1, 0]), second), (key([0, 1]), tile(4))].into_iter().collect(), watercolor: None })).unwrap();
        editor.settle_refreshes().unwrap();
        assert!(editor.refreshes.is_empty());
        assert_eq!(editor.undo.len(), 3, "settlement charges history against the backed refresh");
    }
    #[test]
    fn exact_backing_reuses_unchanged_tiles_and_preserves_snapshot() {
        let descriptor = RasterPlane::Color.descriptor(Default::default());
        let size = descriptor.byte_len([TILE_SIZE; 2]).unwrap();
        let bytes: Vec<_> = (0..size).map(|i| (i % 251) as u8).collect();
        let tile = RasterTile::backed(TileBlob::encode(descriptor, &bytes).unwrap());
        let key = TileKey {
            plane: RasterPlane::Color,
            coordinate: [0, 0],
        };
        let original = RasterData {
            tiles: RasterTiles::from([(key, tile.clone())]),
            watercolor: None,
        };
        let revision = RasterRevision::backed(original.clone());
        let mut next = original;
        let changed = TileKey {
            coordinate: [1, 0],
            ..key
        };
        next.tiles.insert(changed, RasterTile::pending(descriptor));
        assert!(next.tiles[&key].same_capture(&revision.wait_data().unwrap().tiles[&key]));
        assert!(!next.host_backed());
        assert!(revision.host_backed());
        assert_eq!(tile.wait_backing().unwrap().decode_on_worker().unwrap(), bytes);
        assert_eq!(revision.wait_data().unwrap().tiles.len(), 1);
    }
    #[test]
    fn capture_failure_is_shared_and_publication_is_single_assignment() {
        let tile = RasterTile::pending(RasterPlane::Color.descriptor(Default::default()));
        let snapshot = tile.clone();
        tile.publish(Err("Device lost before capture".into()))
            .unwrap();
        assert_eq!(
            snapshot.wait_backing().unwrap_err(),
            "Device lost before capture"
        );
        assert!(tile.publish(Err("overwrite".into())).is_err());
        let revision = RasterRevision::pending();
        assert!(!revision.host_backed());
        revision
            .publish(Err("cancelled before submission".into()))
            .unwrap();
        assert!(revision.wait_data().is_err());
    }
    #[test]
    fn a_sound_revision_is_checked_again_only_after_a_failure() {
        let descriptor = RasterPlane::Color.descriptor(Default::default());
        let tiles: Vec<_> = (0..2).map(|_| RasterTile::pending(descriptor)).collect();
        let revision = RasterRevision::backed(RasterData {
            tiles: (0u32..).zip(&tiles).map(|(x, tile)| (TileKey { plane: RasterPlane::Color, coordinate: [x, 0] }, tile.clone())).collect(),
            ..Default::default()
        });
        loop {
            assert!(!revision.failed());
            let failures = super::FAILURES.load(std::sync::atomic::Ordering::Acquire);
            let reading = tiles[0].0.data.value.lock().unwrap();
            let (done, checked) = std::sync::mpsc::channel();
            let again = revision.clone();
            let check = std::thread::spawn(move || done.send(again.failed()).unwrap());
            let answer = checked.recv_timeout(std::time::Duration::from_secs(5));
            drop(reading);
            check.join().unwrap();
            if failures == super::FAILURES.load(std::sync::atomic::Ordering::Acquire) {
                assert_eq!(answer, Ok(false), "a sound revision read its tiles again");
                break;
            }
        }
        tiles[1].publish(Err("Device lost before capture".into())).unwrap();
        assert!(revision.failed());
        assert!(revision.clone().failed());
    }
    #[test]
    fn independently_compressed_tiles_reject_corruption_and_expansion() {
        let blob = TileBlob::encode(PixelDescriptor::COVERAGE8, &vec![17; 65536]).unwrap();
        assert_eq!(blob.decode_on_worker().unwrap(), vec![17; 65536]);
        let mut compressed = blob.compressed_on_worker().map(|range| range.into_arc()).unwrap().to_vec();
        compressed[4] ^= 1;
        assert!(
            TileBlob::from_compressed(blob.descriptor, blob.content_digest().unwrap(), compressed.into()).is_err()
        );
        assert!(
            TileBlob::from_compressed(
                crate::color::SRGB8_PAINT,
                blob.content_digest().unwrap(),
                blob.compressed_on_worker().map(|range| range.into_arc()).unwrap()
            )
            .is_err()
        );
        let mut tail = blob.compressed_on_worker().map(|range| range.into_arc()).unwrap().to_vec();
        tail.push(0);
        assert!(TileBlob::from_compressed(blob.descriptor, blob.content_digest().unwrap(), tail.into()).is_err());
    }
    #[test]
    fn await_backing_and_data_yield_until_published_or_cancelled() {
        use std::future::Future;
        use std::sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}};
        use std::task::{Context, Poll, Wake, Waker};

        struct CountWake(AtomicUsize);
        impl Wake for CountWake {
            fn wake(self: Arc<Self>) { self.0.fetch_add(1, Ordering::AcqRel); }
            fn wake_by_ref(self: &Arc<Self>) { self.0.fetch_add(1, Ordering::AcqRel); }
        }

        let descriptor = RasterPlane::Color.descriptor(Default::default());
        let bytes = vec![64u8; descriptor.byte_len([TILE_SIZE; 2]).unwrap()];
        let blob = TileBlob::encode(descriptor, &bytes).unwrap();
        let revision = RasterRevision::pending();
        let tile = RasterTile::pending(descriptor);
        let cancelled = AtomicBool::new(false);

        let rev_waker_count = Arc::new(CountWake(AtomicUsize::new(0)));
        let rev_waker = Waker::from(rev_waker_count.clone());
        let mut rev_cx = Context::from_waker(&rev_waker);
        let mut rev_fut = std::pin::pin!(revision.await_data_cancellable(&cancelled));
        assert!(matches!(rev_fut.as_mut().poll(&mut rev_cx), Poll::Pending));
        assert_eq!(rev_waker_count.0.load(Ordering::Acquire), 0);

        let key = TileKey { plane: RasterPlane::Color, coordinate: [0, 0] };
        let data = RasterData { tiles: RasterTiles::from([(key, tile.clone())]), watercolor: None };
        revision.publish(Ok(data)).unwrap();
        assert_eq!(rev_waker_count.0.load(Ordering::Acquire), 1);
        let resolved = match rev_fut.as_mut().poll(&mut rev_cx) {
            Poll::Ready(Ok(data)) => data,
            other => panic!("expected published RasterData, got {other:?}"),
        };
        assert_eq!(resolved.tiles.len(), 1);

        let tile_waker_count = Arc::new(CountWake(AtomicUsize::new(0)));
        let tile_waker = Waker::from(tile_waker_count.clone());
        let mut tile_cx = Context::from_waker(&tile_waker);
        let mut tile_fut = std::pin::pin!(tile.await_backing_cancellable(&cancelled));
        assert!(matches!(tile_fut.as_mut().poll(&mut tile_cx), Poll::Pending));
        assert_eq!(tile_waker_count.0.load(Ordering::Acquire), 0);

        tile.publish(Ok(blob)).unwrap();
        assert_eq!(tile_waker_count.0.load(Ordering::Acquire), 1);
        match tile_fut.as_mut().poll(&mut tile_cx) {
            Poll::Ready(Ok(ready_blob)) => assert_eq!(ready_blob.descriptor, descriptor),
            other => panic!("expected published TileBlob, got {other:?}"),
        }

        let cancel_flag = AtomicBool::new(false);
        let rev_cancel_count = Arc::new(CountWake(AtomicUsize::new(0)));
        let rev_cancel_waker = Waker::from(rev_cancel_count.clone());
        let mut rev_cancel_cx = Context::from_waker(&rev_cancel_waker);
        let tile_cancel_count = Arc::new(CountWake(AtomicUsize::new(0)));
        let tile_cancel_waker = Waker::from(tile_cancel_count.clone());
        let mut tile_cancel_cx = Context::from_waker(&tile_cancel_waker);
        let pending_rev = RasterRevision::pending();
        let pending_tile = RasterTile::pending(descriptor);
        let mut rev_cancel_fut = std::pin::pin!(pending_rev.await_data_cancellable(&cancel_flag));
        let mut tile_cancel_fut = std::pin::pin!(pending_tile.await_backing_cancellable(&cancel_flag));
        assert!(matches!(rev_cancel_fut.as_mut().poll(&mut rev_cancel_cx), Poll::Pending));
        assert!(matches!(tile_cancel_fut.as_mut().poll(&mut tile_cancel_cx), Poll::Pending));
        assert!(matches!(
            std::pin::pin!(revision.await_data_cancellable(&cancel_flag)).as_mut().poll(&mut rev_cancel_cx),
            Poll::Ready(Ok(_))
        ));
        crate::cancel(&cancel_flag);
        assert_eq!(rev_cancel_count.0.load(Ordering::Acquire), 1);
        assert_eq!(tile_cancel_count.0.load(Ordering::Acquire), 1);
        assert!(matches!(rev_cancel_fut.as_mut().poll(&mut rev_cancel_cx), Poll::Ready(Err(_))));
        assert!(matches!(tile_cancel_fut.as_mut().poll(&mut tile_cancel_cx), Poll::Ready(Err(_))));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn native_async_waits_expire_without_cancellation_or_manual_repolling() {
        use std::sync::{Arc, atomic::AtomicBool, mpsc};
        use std::time::{Duration, Instant};

        let descriptor = RasterPlane::Color.descriptor(Default::default());
        let timeout = Duration::from_millis(40);

        let root_cancelled = Arc::new(AtomicBool::new(false));
        let unpublished_root = RasterRevision::pending();
        let (root_tx, root_rx) = mpsc::channel();
        let root_flag = Arc::clone(&root_cancelled);
        let root_clone = unpublished_root.clone();
        let root_started = Instant::now();
        let root_thread = std::thread::spawn(move || {
            let res = pollster::block_on(
                root_clone.0.data.wait_async_with_timeout(Some(&root_flag), timeout),
            );
            let _ = root_tx.send(res);
        });
        let root_result = match root_rx.recv_timeout(Duration::from_secs(2)) {
            Ok(res) => res,
            Err(_) => {
                let _ = unpublished_root.publish(Err("test timeout".into()));
                let _ = root_thread.join();
                panic!("unpublished native root wait hung past its deadline without waking");
            }
        };
        let root_elapsed = root_started.elapsed();
        root_thread.join().unwrap();
        assert_eq!(
            root_result.unwrap_err(),
            "Raster capture did not complete",
            "unpublished native root wait must time out cleanly without cancellation or manual repolling"
        );
        assert!(root_elapsed >= Duration::from_millis(25) && root_elapsed < Duration::from_secs(2), "unexpected root timeout duration: {root_elapsed:?}");
        assert!(!root_cancelled.load(Ordering::Acquire));

        let tile_cancelled = Arc::new(AtomicBool::new(false));
        let unpublished_tile = RasterTile::pending(descriptor);
        let (tile_tx, tile_rx) = mpsc::channel();
        let tile_flag = Arc::clone(&tile_cancelled);
        let tile_clone = unpublished_tile.clone();
        let tile_started = Instant::now();
        let tile_thread = std::thread::spawn(move || {
            let res = pollster::block_on(
                tile_clone.0.data.wait_async_with_timeout(Some(&tile_flag), timeout),
            );
            let _ = tile_tx.send(res);
        });
        let tile_result = match tile_rx.recv_timeout(Duration::from_secs(2)) {
            Ok(res) => res,
            Err(_) => {
                let _ = unpublished_tile.publish(Err("test timeout".into()));
                let _ = tile_thread.join();
                panic!("unpublished native tile wait hung past its deadline without waking");
            }
        };
        let tile_elapsed = tile_started.elapsed();
        tile_thread.join().unwrap();
        assert_eq!(
            tile_result.unwrap_err(),
            "Raster capture did not complete",
            "unpublished native tile wait must time out cleanly without cancellation or manual repolling"
        );
        assert!(tile_elapsed >= Duration::from_millis(25) && tile_elapsed < Duration::from_secs(2), "unexpected tile timeout duration: {tile_elapsed:?}");
        assert!(!tile_cancelled.load(Ordering::Acquire));
    }

    #[test]
    fn abandoned_waits_on_a_stalled_raster_release_their_wakers() {
        use std::future::Future;
        use std::sync::atomic::AtomicUsize;
        use std::task::{Context, Wake, Waker};

        struct Woken(AtomicUsize);
        impl Wake for Woken {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::AcqRel);
            }
        }

        let revision = RasterRevision::pending();
        let tile = RasterTile::pending(RasterPlane::Color.descriptor(Default::default()));
        for cancel in [false, true, false, true] {
            let woken = Arc::new(Woken(AtomicUsize::new(0)));
            {
                let cancelled = AtomicBool::new(false);
                let waker = Waker::from(Arc::clone(&woken));
                let mut context = Context::from_waker(&waker);
                let mut data = std::pin::pin!(revision.await_data_cancellable(&cancelled));
                let mut backing = std::pin::pin!(tile.await_backing_cancellable(&cancelled));
                assert!(data.as_mut().poll(&mut context).is_pending());
                assert!(backing.as_mut().poll(&mut context).is_pending());
                if cancel {
                    crate::cancel(&cancelled);
                    assert!(data.as_mut().poll(&mut context).is_ready());
                    assert!(backing.as_mut().poll(&mut context).is_ready());
                }
            }
            assert_eq!(woken.0.load(Ordering::Acquire), if cancel { 2 } else { 0 });
            assert_eq!(Arc::strong_count(&woken), 1, "a stalled raster kept the waker of an abandoned wait (cancelled: {cancel})");
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn repoll_overtaken_by_the_deadline_timer_expires() {
        use std::future::Future;
        use std::sync::mpsc;
        use std::task::{Context, Poll, RawWaker, RawWakerVTable, Wake, Waker};

        struct Fired(Mutex<mpsc::Sender<()>>);
        impl Wake for Fired {
            fn wake(self: Arc<Self>) {
                let _ = self.0.lock().unwrap().send(());
            }
        }
        struct ClonesAfterFiring(Mutex<Option<mpsc::Receiver<()>>>);
        const CLONES_AFTER_FIRING: RawWakerVTable = RawWakerVTable::new(
            |data| {
                let racer = unsafe { &*data.cast::<ClonesAfterFiring>() };
                if let Some(fired) = racer.0.lock().unwrap().take() {
                    fired.recv_timeout(Duration::from_secs(5)).expect("deadline timer never fired");
                }
                RawWaker::new(data, &CLONES_AFTER_FIRING)
            },
            |_| {},
            |_| {},
            |_| {},
        );

        let (fired_sender, fired) = mpsc::channel();
        let racer = ClonesAfterFiring(Mutex::new(Some(fired)));
        let first = Waker::from(Arc::new(Fired(Mutex::new(fired_sender))));
        let second = unsafe { Waker::from_raw(RawWaker::new(std::ptr::from_ref(&racer).cast(), &CLONES_AFTER_FIRING)) };
        let revision = RasterRevision::pending();
        let mut wait = std::pin::pin!(revision.0.data.wait_async_with_timeout(None, Duration::from_millis(50)));
        assert!(wait.as_mut().poll(&mut Context::from_waker(&first)).is_pending());
        match wait.as_mut().poll(&mut Context::from_waker(&second)) {
            Poll::Ready(Err(error)) => assert_eq!(error, "Raster capture did not complete"),
            other => panic!("a repoll overtaken by the deadline timer must expire, got {other:?}"),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_panicking_deadline_wake_leaves_later_waits_expiring() {
        use std::sync::mpsc;

        fn panics() {
            panic!("deadline wake panicked");
        }
        let panicking: Arc<dyn Fn() + Send + Sync> = Arc::new(panics);
        let _first = deadline_timer::ScheduledWake::schedule(std::time::Instant::now(), &panicking).unwrap();
        let waiting = RasterRevision::pending();
        let (sender, expired) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(pollster::block_on(waiting.0.data.wait_async_with_timeout(None, Duration::from_millis(20))));
        });
        match expired.recv_timeout(Duration::from_secs(5)) {
            Ok(result) => assert_eq!(result.unwrap_err(), "Raster capture did not complete"),
            Err(_) => panic!("a wait queued behind a panicking deadline wake never expired"),
        }
    }

    #[test]
    fn repoll_drops_a_replaced_waker_that_cancels_its_wait_outside_the_locks() {
        use std::future::Future;
        use std::sync::{atomic::AtomicUsize, mpsc};
        use std::task::{Context, Poll, Wake, Waker};

        struct Woken(AtomicUsize);
        impl Wake for Woken {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::AcqRel);
            }
        }
        struct CancelsOnDrop(Arc<AtomicBool>, Woken);
        impl Wake for CancelsOnDrop {
            fn wake(self: Arc<Self>) {
                self.1.0.fetch_add(1, Ordering::AcqRel);
            }
        }
        impl Drop for CancelsOnDrop {
            fn drop(&mut self) {
                crate::cancel(&self.0);
            }
        }

        let (sender, finished) = mpsc::channel();
        std::thread::spawn(move || {
            let revision = RasterRevision::pending();
            let cancelled = Arc::new(AtomicBool::new(false));
            let first = Waker::from(Arc::new(CancelsOnDrop(Arc::clone(&cancelled), Woken(AtomicUsize::new(0)))));
            let woken = Arc::new(Woken(AtomicUsize::new(0)));
            let second = Waker::from(Arc::clone(&woken));
            let mut wait = std::pin::pin!(revision.await_data_cancellable(&cancelled));
            assert!(wait.as_mut().poll(&mut Context::from_waker(&first)).is_pending());
            drop(first);
            let repolled = wait.as_mut().poll(&mut Context::from_waker(&second)).map(|result| result.map(drop));
            let woken = woken.0.load(Ordering::Acquire);
            let ended = repolled.is_pending().then(|| wait.as_mut().poll(&mut Context::from_waker(&second)).map(|result| result.map(drop)));
            let _ = sender.send((repolled, woken, ended));
        });
        let finished = finished
            .recv_timeout(Duration::from_secs(5))
            .expect("repoll deadlocked dropping a replaced waker that cancels its own wait");
        assert_eq!(finished, (Poll::Pending, 1, Some(Poll::Ready(Err("Raster capture cancelled".into())))));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_value_published_while_a_repoll_drops_its_replaced_waker_wins_over_the_deadline() {
        use std::future::Future;
        use std::sync::{atomic::AtomicUsize, mpsc};
        use std::task::{Context, Poll, Wake, Waker};

        struct Woken(AtomicUsize);
        impl Wake for Woken {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::AcqRel);
            }
        }
        struct PublishesOnDrop {
            revision: RasterRevision,
            deadline_passed: Mutex<mpsc::Receiver<()>>,
            woken: Woken,
        }
        impl Wake for PublishesOnDrop {
            fn wake(self: Arc<Self>) {
                self.woken.0.fetch_add(1, Ordering::AcqRel);
            }
        }
        impl Drop for PublishesOnDrop {
            fn drop(&mut self) {
                self.revision.publish(Ok(RasterData::default())).unwrap();
                self.deadline_passed.lock().unwrap().recv_timeout(Duration::from_secs(5)).expect("deadline timer never passed the wait's deadline");
            }
        }

        let timeout = Duration::from_millis(500);
        let revision = RasterRevision::pending();
        let (passed, deadline_passed) = mpsc::channel();
        let first = Waker::from(Arc::new(PublishesOnDrop {
            revision: revision.clone(),
            deadline_passed: Mutex::new(deadline_passed),
            woken: Woken(AtomicUsize::new(0)),
        }));
        let woken = Arc::new(Woken(AtomicUsize::new(0)));
        let second = Waker::from(Arc::clone(&woken));
        let mut wait = std::pin::pin!(revision.0.data.wait_async_with_timeout(None, timeout));
        assert!(wait.as_mut().poll(&mut Context::from_waker(&first)).is_pending());
        let signal: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = passed.send(());
        });
        let _after_deadline = deadline_timer::ScheduledWake::schedule(std::time::Instant::now() + timeout, &signal).unwrap();
        drop(first);
        let repolled = wait.as_mut().poll(&mut Context::from_waker(&second)).map(|result| result.map(drop));
        let woken = woken.0.load(Ordering::Acquire);
        let ended = repolled.is_pending().then(|| wait.as_mut().poll(&mut Context::from_waker(&second)).map(|result| result.map(drop)));
        assert_eq!((repolled, woken, ended), (Poll::Pending, 1, Some(Poll::Ready(Ok(())))), "a value published before the deadline must win over it");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_wait_cancelled_before_its_value_is_published_returns_the_cancellation() {
        use std::future::Future;
        use std::sync::mpsc;
        use std::task::{Context, Poll, Waker};

        let revision = RasterRevision::pending();
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut held = revision.0.data.value.lock().unwrap();
        let (sender, polled) = mpsc::channel();
        let poller = {
            let revision = revision.clone();
            let cancelled = Arc::clone(&cancelled);
            std::thread::spawn(move || {
                let mut wait = std::pin::pin!(revision.0.data.wait_async_cancellable(Some(&cancelled)));
                let _ = sender.send(wait.as_mut().poll(&mut Context::from_waker(Waker::noop())).map(|result| result.map(drop)));
            })
        };
        std::thread::sleep(Duration::from_millis(50));
        cancelled.store(true, Ordering::Release);
        *held = Some(Ok(Arc::new(RasterData::default())));
        drop(held);
        let polled = polled.recv_timeout(Duration::from_secs(5)).expect("the poll finished");
        poller.join().unwrap();
        assert_eq!(polled, Poll::Ready(Err("Raster capture cancelled".into())), "a cancel that precedes publication wins over the value");
    }
}
