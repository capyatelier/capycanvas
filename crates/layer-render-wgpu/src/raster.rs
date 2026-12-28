//! Queue-ordered exact tile capture; mapping/compression runs on a worker.
use super::*;
use layer_core::color::{AlphaAssociation, PixelDescriptor, TransferEncoding};
use layer_core::raster::{
    RasterData, RasterFailure, RasterPlane, RasterRevision, RasterTile, RasterWatercolor, TileBlob, TileKey,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    Arc,
    atomic::Ordering,
};

const CAPTURE_CHUNK: u64 = 16 * 1024 * 1024;
use layer_core::raster::MAX_CAPTURE_BYTES;

#[cfg(target_arch = "wasm32")]
mod browser;
#[cfg(target_arch = "wasm32")]
pub use browser::BrowserRasterEncoder;
#[cfg(target_arch = "wasm32")]
use browser::CaptureWorker;

pub(crate) mod pool;
pub(super) use pool::BufferPool;
mod deferred;
pub(crate) mod contents;
pub(crate) use deferred::NativeCapture;
use deferred::NativeOutput;

pub(crate) struct Target {
    pub(crate) revision: RasterRevision,
    pub(crate) contents: contents::Contents,
}



#[derive(Default)]
struct PreparationWake {
    callback: std::sync::Mutex<Option<Arc<dyn Fn()+Send+Sync>>>,
    published: std::sync::atomic::AtomicU64,
}
impl std::task::Wake for PreparationWake {
    fn wake(self:Arc<Self>) {self.wake_by_ref();}
    fn wake_by_ref(self:&Arc<Self>) {
        self.published.fetch_add(1,std::sync::atomic::Ordering::AcqRel);
        let callback=self.callback.lock().unwrap().clone();
        if let Some(callback)=callback {callback();}
    }
}

#[derive(Default)]
pub(super) struct RasterRuntime {
    pub(crate) targets: BTreeMap<SourceTarget, Target>,
    generation: u64,
    worker: Option<CaptureWorker>,
    preparation_wake: Arc<PreparationWake>,
    #[cfg(target_arch = "wasm32")]
    encoder: Option<BrowserRasterEncoder>,
}
impl RasterRuntime {
    fn ensure_worker(&mut self) -> Result<(), GpuRasterError> {
        if self.worker.is_none() {
            self.worker = Some(CaptureWorker::new(
                #[cfg(target_arch = "wasm32")]
                self.encoder.clone().ok_or_else(|| GpuRasterError::Effect("Browser raster worker is unavailable".into()))?,
                self.preparation_wake.clone(),
            )?);
        }
        Ok(())
    }
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn set_backing_error(&self, error: Option<String>) {
        if let Some(worker) = self.worker.as_ref() {
            *worker.error.lock().unwrap() = error.map(RasterFailure::Failed);
        }
    }
}
#[cfg(not(target_arch = "wasm32"))]
struct CaptureWorker {
    sender: Option<mpsc::SyncSender<(crate::residency::Hold,NativeCapture,[crate::residency::Charge;2])>>,
    pending: Arc<crate::residency::Tier>,
    landed: std::sync::Mutex<Option<crate::residency::Batch>>,
    thread: Option<std::thread::JoinHandle<()>>,
    staging: Arc<crate::residency::Tier>,
    error: Arc<std::sync::Mutex<Option<RasterFailure>>>,
}
#[cfg(not(target_arch = "wasm32"))]
impl CaptureWorker {
    fn new(wake:Arc<PreparationWake>)->Result<Self,GpuRasterError> {
        let (sender, receiver) = mpsc::sync_channel::<(crate::residency::Hold,NativeCapture,[crate::residency::Charge;2])>(16);
        let pending = Arc::default();
        let staging = Arc::default();
        let error = Arc::new(std::sync::Mutex::new(None));
        let failure = error.clone();
        let thread = std::thread::Builder::new()
            .name("capy-raster-backing".into())
            .spawn(move || {
                while let Ok((_landed,captures,charges)) = receiver.recv() {
                    // Dropped tickets publish failures even if a driver callback or
                    // compression panics; never leave backpressure permanently set.
                    let stored = failure.lock().unwrap().clone();
                    let result = match stored {
                        Some(failed) => {
                            captures.fail(&failed);
                            Ok(())
                        }
                        None => std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            captures.finish()
                        }))
                        .unwrap_or_else(|_| Err("Raster backing worker panicked".into())),
                    };
                    if let Err(failed) = result {
                        *failure.lock().unwrap() = Some(failed);
                    }
                    drop(charges);
                    std::task::Wake::wake_by_ref(&wake);
                }
            })
            .map_err(|e| GpuRasterError::Effect(e.to_string()))?;
        Ok(Self {
            sender: Some(sender),
            pending,
            landed: Default::default(),
            staging,
            error,
            thread: Some(thread),
        })
    }
    fn ready(&self) -> bool {
        // Backpressure keeps earlier outputs below 240 MiB before admitting
        // another publication. Including the next native output (<= 1 GiB)
        // and one active 16 MiB transfer, live pending storage is <= 1.25 GiB.
        // The mapped-only path retains its 512 MiB ceiling. Spare pool memory
        // is accounted separately; these limits allocate nothing eagerly.
        self.pending.used() < 16
            && self.staging.used() <= MAX_CAPTURE_BYTES - CAPTURE_CHUNK
    }
    fn can_accept(&self, bytes: u64) -> bool {
        self.pending.used().saturating_add(1) < 16
            && self.staging.used().saturating_add(bytes) <= MAX_CAPTURE_BYTES - CAPTURE_CHUNK
    }
    fn landed(&self) -> Option<crate::residency::Batch> { self.landed.lock().unwrap().clone().filter(|batch| !batch.settled()) }
    fn submit_batch(&self, captures: NativeCapture) -> Result<(), GpuRasterError> {
        let charges = [self.staging.charge(captures.storage_bytes()), self.pending.charge(1)];
        let hold = { let mut landed = self.landed.lock().unwrap(); let search = crate::residency::Search::open(landed.take()); let hold = search.hold(); *landed = Some(search.seal()); hold };
        if self.sender.as_ref().unwrap().try_send((hold, captures, charges)).is_err() {
            return Err(GpuRasterError::Effect(
                "Raster backing queue is full or stopped".into(),
            ));
        }
        Ok(())
    }
    fn retire_async(mut self) {
        self.sender.take();
        self.thread.take();
    }
}
#[cfg(not(target_arch = "wasm32"))]
impl Drop for CaptureWorker {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Entry {
    offset: u64,
    size: u64,
    descriptor: PixelDescriptor,
    tile: RasterTile,
    comparison: Option<(u64, crate::native_tiles::comparison::CanonicalReadback)>,
}
struct Chunk {
    buffer: wgpu::Buffer,
    used: u64,
    entries: Vec<Entry>,
    loss: std::sync::Arc<crate::pipeline_device::DeviceLoss>,
    #[cfg(not(target_arch = "wasm32"))]
    ready: mpsc::Receiver<Result<(), RasterFailure>>,
    #[cfg(target_arch = "wasm32")]
    ready: futures_channel::oneshot::Receiver<Result<(), RasterFailure>>,
}
impl Chunk {
    fn used_bytes(entries: &[Entry]) -> u64 {
        entries
            .iter()
            .fold(0u64, |used, entry| {
                let pixel_end = entry.offset.saturating_add(entry.size);
                let comparison_end = entry.comparison.as_ref().map_or(0, |(offset, _)| {
                    offset.saturating_add(crate::native_tiles::comparison::RESULT_BYTES)
                });
                used.max(pixel_end).max(comparison_end)
            })
            .next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT)
    }
    #[cfg(any(test, target_arch = "wasm32"))]
    fn pixel_bytes(entries: &[Entry]) -> Result<u64, String> {
        let mut offset = 0u64;
        for entry in entries {
            if entry.offset != offset {
                return Err("Raster capture entries are not contiguous".into());
            }
            offset = offset.checked_add(entry.size).ok_or("Raster capture size overflow")?;
        }
        Ok(offset)
    }
    fn map(device: &PipelineDevice, buffer: wgpu::Buffer, entries: Vec<Entry>) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let (tx, ready) = mpsc::channel();
        #[cfg(target_arch = "wasm32")]
        let (tx, ready) = futures_channel::oneshot::channel();
        let loss = device.loss().clone();
        let used = Self::used_bytes(&entries);
        if used == 0 {
            let _ = tx.send(Ok(()));
        } else {
            buffer.slice(..used).map_async(wgpu::MapMode::Read, {
                let loss = loss.clone();
                let callback = move |result: Result<(), wgpu::BufferAsyncError>| {
                    let _ = tx.send(result.map_err(|e| cause_of(&loss, e.to_string())));
                };
                device.callback(callback)
            });
            device.request_poll();
        }
        Self { buffer, used, entries, loss, ready }
    }
    fn resolve_comparisons(entries: &mut [Entry], base: u64, bytes: &[u8]) -> Result<(), String> {
        let outcomes = entries
            .iter()
            .filter_map(|entry| entry.comparison.as_ref())
            .map(|(offset, comparison)| {
                let start = offset
                    .checked_sub(base)
                    .and_then(|start| usize::try_from(start).ok())
                    .ok_or_else(|| "Invalid canonical comparison offset".to_owned())?;
                let end = start
                    .checked_add(crate::native_tiles::comparison::RESULT_BYTES as usize)
                    .ok_or_else(|| "Invalid canonical comparison offset".to_owned())?;
                let slice = bytes
                    .get(start..end)
                    .ok_or_else(|| "Invalid canonical comparison size".to_owned())?;
                comparison.changed(slice)
            })
            .collect::<Result<Vec<_>, _>>()?;
        entries
            .iter_mut()
            .filter_map(|entry| entry.comparison.take())
            .zip(outcomes)
            .try_for_each(|((_, comparison), changed)| comparison.resolve(changed))
    }
}

#[derive(Clone, Copy)]
pub enum CaptureSource<'a> {
    /// Exact encoded color or coverage samples in a validated native format.
    Texture(&'a wgpu::Texture),
    /// One tile of little-endian coverage or gray-alpha samples.
    Packed(&'a wgpu::Buffer),
}

/// One unpublished backing ticket and its queue-ordered native samples. The
/// descriptor is validated against the source before any copies are recorded.
pub struct TileCapture<'a> {
    pub source: CaptureSource<'a>,
    pub tile: RasterTile,
}
impl TileCapture<'_> {
    fn byte_len(&self) -> Result<u64, GpuRasterError> {
        let d = self.tile.descriptor();
        let t = match self.source {
            CaptureSource::Texture(t) => t,
            CaptureSource::Packed(buffer) => {
                let size = d.byte_len([PAGE_SIZE; 2]);
                if !(d.channels == 1 && d.encoding == TransferEncoding::Linear && d.alpha == AlphaAssociation::None)
                    || size.is_none_or(|n| n as u64 != buffer.size())
                    || !buffer.usage().contains(wgpu::BufferUsages::COPY_SRC)
                {
                    return Err(GpuRasterError::Color(
                        "Invalid packed raster capture representation".into(),
                    ));
                }
                return Ok(size.unwrap() as u64);
            }
        };
        let rgba = d.channels == 4
            && matches!(
                d.alpha,
                AlphaAssociation::Straight | AlphaAssociation::PremultipliedLinear
            );
        let valid_format = match t.format() {
            wgpu::TextureFormat::Rgba8Uint | wgpu::TextureFormat::Rgba16Uint | wgpu::TextureFormat::Rgba32Uint => {
                rgba && d.bits_per_channel
                    == if t.format() == wgpu::TextureFormat::Rgba8Uint {
                        8
                    } else if t.format() == wgpu::TextureFormat::Rgba32Uint {
                        32
                    } else {
                        16
                    }
                    && matches!(
                        d.encoding,
                        TransferEncoding::Srgb | TransferEncoding::Profile | TransferEncoding::Linear
                    )
            }
            _ => false,
        };
        if !valid_format
            || t.width() != PAGE_SIZE
            || t.height() != PAGE_SIZE
            || t.depth_or_array_layers() != 1
            || t.mip_level_count() != 1
            || t.sample_count() != 1
            || t.dimension() != wgpu::TextureDimension::D2
            || !t.usage().contains(wgpu::TextureUsages::COPY_SRC)
        {
            return Err(GpuRasterError::Color(
                "Invalid raster capture representation".into(),
            ));
        }
        Ok(d.byte_len([PAGE_SIZE; 2]).unwrap() as u64)
    }
}

/// Copies recorded in an owner's command stream. Mapping starts only after
/// that stream has been submitted; dropping an unsubmitted frame wakes waiters.
pub(super) struct PreparedCapture {
    chunks: Vec<(wgpu::Buffer, Vec<Entry>)>,
    pool: Arc<BufferPool>,
}
impl PreparedCapture {
    fn submitted_device(mut self, _device: &PipelineDevice) -> RasterCapture {
        RasterCapture {
            #[cfg(not(target_arch = "wasm32"))]
            device: _device.for_resource(),
            chunks: self
                .chunks
                .drain(..)
                .map(|(b, e)| Chunk::map(_device,b,e))
                .collect(),
            pool: self.pool.clone(),
        }
    }
}
impl Drop for PreparedCapture {
    fn drop(&mut self) {
        for (_, entries) in &self.chunks {
            for entry in entries {
                let _ = entry
                    .tile
                    .publish(Err("Raster frame was abandoned before submission".into()));
            }
        }
    }
}

pub(crate) async fn read_mapped(device: &PipelineDevice, buffer: &wgpu::Buffer) -> Result<Vec<u8>, String> {
    #[cfg(not(target_arch = "wasm32"))]
    let (tx, rx) = mpsc::channel();
    #[cfg(target_arch = "wasm32")]
    let (tx, rx) = futures_channel::oneshot::channel();
    buffer.slice(..).map_async(wgpu::MapMode::Read, {let callback = move |r: Result<(), wgpu::BufferAsyncError>| {
        let _ = tx.send(r.map_err(|e| e.to_string()));
    }; device.callback(callback)});
    device.request_poll();
    #[cfg(not(target_arch = "wasm32"))]
    wait_mapping(device, &rx)?;
    #[cfg(target_arch = "wasm32")]
    rx.await.map_err(|e| e.to_string())??;
    let bytes = buffer.slice(..).get_mapped_range().map_err(|e| e.to_string())?.to_vec();
    buffer.unmap();
    Ok(bytes)
}
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn wait_mapping(device:&PipelineDevice,ready:&mpsc::Receiver<Result<(),String>>)->Result<(),String> {
    wait_reply(device,ready,|cause|cause)
}
#[cfg(not(target_arch = "wasm32"))]
fn wait_reply<E>(device:&PipelineDevice,ready:&mpsc::Receiver<Result<(),E>>,unanswered:impl FnOnce(String)->E)->Result<(),E> {
    let deadline=std::time::Instant::now()+READBACK_TIMEOUT;
    device.request_poll();
    ready.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).map_err(|error|unanswered(match error {
        mpsc::RecvTimeoutError::Disconnected=>"Raster mapping was abandoned".to_owned(),
        mpsc::RecvTimeoutError::Timeout=>"Raster mapping timed out".to_owned(),
    }))?
}
fn cause_of(loss:&crate::pipeline_device::DeviceLoss,cause:String)->RasterFailure {
    if loss.error().is_some() {RasterFailure::Stopped(cause)} else {RasterFailure::Failed(cause)}
}

pub(crate) fn map_async_with<T: 'static>(
    device: &PipelineDevice,
    encoder: Option<&wgpu::CommandEncoder>,
    buffer: &wgpu::Buffer,
    size: wgpu::BufferAddress,
    parse: impl FnOnce(&wgpu::Buffer) -> Result<T, GpuRasterError> + Send + 'static,
    reply: impl FnOnce(Result<T, GpuRasterError>) + Send + 'static,
) {
    let ready = buffer.clone();
    let reply = Reply(Some(reply), std::marker::PhantomData);
    let mapped = move |result: Result<(), wgpu::BufferAsyncError>| {
        reply.send(result.map_err(|e| GpuRasterError::MapFailed(e.to_string())).and_then(|()| parse(&ready)));
    };
    #[cfg(not(target_arch="wasm32"))]
    let mapped = device.callback(mapped);
    #[cfg(target_arch="wasm32")]
    let mapped = move |result| { mapped(result); crate::pipeline_device::post_completion(); };
    if let Some(encoder) = encoder { encoder.map_buffer_on_submit(buffer, wgpu::MapMode::Read, ..size, mapped); }
    else { buffer.slice(..size).map_async(wgpu::MapMode::Read, mapped); device.request_poll(); }
}

/// Maps the first `size` bytes, parses them and unmaps before replying, so a
/// persistent staging buffer stays reusable after a failed mapped-range access.
pub(crate) fn map_then<T: 'static>(
    device:&PipelineDevice,
    encoder: Option<&wgpu::CommandEncoder>,
    buffer: &wgpu::Buffer,
    size: wgpu::BufferAddress,
    parse: impl FnOnce(&[u8]) -> Result<T, GpuRasterError> + Send + 'static,
    reply: impl FnOnce(Result<T, GpuRasterError>) + Send + 'static,
) {
    map_async_with(device, encoder, buffer, size, move |ready| {
        let parsed = ready.slice(..size).get_mapped_range()
            .map_err(|e| GpuRasterError::MapFailed(e.to_string()))
            .and_then(|data| parse(&data));
        ready.unmap();
        parsed
    }, reply);
}

struct Reply<T,F:FnOnce(Result<T,GpuRasterError>)>(Option<F>,std::marker::PhantomData<fn(T)>);
impl<T,F:FnOnce(Result<T,GpuRasterError>)> Reply<T,F> {
    fn send(mut self,result:Result<T,GpuRasterError>) {if let Some(reply)=self.0.take() {reply(result);}}
}
impl<T,F:FnOnce(Result<T,GpuRasterError>)> Drop for Reply<T,F> {
    fn drop(&mut self) {if let Some(reply)=self.0.take() {reply(Err(GpuRasterError::WaitFailed("GPU device service retired".into())));}}
}

pub(crate) fn unpadded_rows(bytes: &[u8], stride: u32, row_bytes: u32) -> Vec<u8> {
    bytes
        .chunks_exact(stride as usize)
        .flat_map(|row| &row[..row_bytes as usize])
        .copied()
        .collect()
}

#[cfg(not(target_arch="wasm32"))]
const MAX_ACTIVE_CAPTURE_CHUNKS: usize = 4;
#[cfg(not(target_arch="wasm32"))]
const MAX_CAPTURE_LANES: usize = 16;

#[cfg(not(target_arch="wasm32"))]
fn capture_lanes(parallelism: usize) -> usize {
    (parallelism / 2).clamp(4, MAX_CAPTURE_LANES)
}

#[cfg(not(target_arch="wasm32"))]
type CapturePart = Vec<(usize, std::ops::Range<usize>)>;

#[cfg(not(target_arch="wasm32"))]
fn plan_capture_waves(lanes: usize, chunk_tiles: &[usize]) -> Vec<Vec<CapturePart>> {
    let lanes = lanes.max(1);
    chunk_tiles.chunks(MAX_ACTIVE_CAPTURE_CHUNKS).enumerate().map(|(wave, sizes)| {
        let base = wave * MAX_ACTIVE_CAPTURE_CHUNKS;
        let total: usize = sizes.iter().sum();
        let parts = if lanes > 1 && total >= 8 { lanes.min(total) } else { usize::from(total > 0) };
        let (q, r) = total.checked_div(parts).map_or((0, 0), |q| (q, total % parts));
        (0..parts).map(|i| {
            let (start, end) = (i * q + i.min(r), (i + 1) * q + (i + 1).min(r));
            let mut offset = 0;
            sizes.iter().enumerate().filter_map(|(local, &count)| {
                let prev = offset;
                offset += count;
                let (lo, hi) = (start.max(prev), end.min(offset));
                (lo < hi).then(|| (base + local, lo - prev..hi - prev))
            }).collect()
        }).collect()
    }).collect()
}

pub struct RasterCapture {
    #[cfg(not(target_arch = "wasm32"))]
    device: PipelineDevice,
    chunks: Vec<Chunk>,
    pool: Arc<BufferPool>,
}
impl RasterCapture {
    /// Worker only. Cached readback scratch is bounded to four 16 MiB chunks.
    #[cfg(all(test,not(target_arch="wasm32")))]
    pub fn finish(self) -> Result<(), String> {
        let pool=self.pool.clone();self.finish_recycling(move|buffer|pool.put(buffer)).map_err(|failure|failure.to_string())
    }
    #[cfg(not(target_arch="wasm32"))]
    fn finish_recycling(mut self,recycle:impl Fn(wgpu::Buffer)+Sync)->Result<(),RasterFailure> {
        let result: Result<(), RasterFailure> = (|| {
            let lanes = std::thread::available_parallelism().map_or(4, |n| capture_lanes(n.get()));
            let counts: Vec<usize> = self.chunks.iter().map(|chunk| chunk.entries.len()).collect();
            let waves = plan_capture_waves(lanes, &counts);
            let map_chunk = |chunk: &mut Chunk| -> Result<Option<(Vec<u8>, crate::residency::Charge)>, RasterFailure> {
                wait_reply(&self.device, &chunk.ready, |cause| cause_of(&chunk.loss, cause))?;
                if chunk.used == 0 {
                    recycle(chunk.buffer.clone());
                    return Ok(None);
                }
                let mapped = chunk.buffer.slice(..chunk.used).get_mapped_range().map_err(|e| e.to_string())?;
                let bytes = mapped.to_vec();
                let scratch = self.pool.working.charge(bytes.len() as u64);
                drop(mapped);
                chunk.buffer.unmap();
                recycle(chunk.buffer.clone());
                Chunk::resolve_comparisons(&mut chunk.entries, 0, &bytes)?;
                Ok(Some((bytes, scratch)))
            };
            for (wave_index, (wave_chunks, parts)) in self.chunks.chunks_mut(MAX_ACTIVE_CAPTURE_CHUNKS).zip(waves).enumerate() {
                let cached: Vec<_> = if wave_chunks.len() == 1 {
                    vec![map_chunk(&mut wave_chunks[0])?]
                } else {
                    std::thread::scope(|scope| {
                        let jobs: Vec<_> = wave_chunks.iter_mut().map(|chunk| scope.spawn(|| map_chunk(chunk))).collect();
                        jobs.into_iter()
                            .map(|job| job.join().map_err(|_| RasterFailure::from("Raster compression worker panicked"))?)
                            .collect::<Result<Vec<_>, _>>()
                    })?
                };
                let entries: Vec<&[Entry]> = wave_chunks.iter().map(|chunk| chunk.entries.as_slice()).collect();
                let base = wave_index * MAX_ACTIVE_CAPTURE_CHUNKS;
                let encode = |part: &[(usize, std::ops::Range<usize>)]| -> Result<(), String> {
                    for (chunk_index, range) in part {
                        let local = *chunk_index - base;
                        let Some((bytes, _)) = cached[local].as_ref() else { continue };
                        for entry in &entries[local][range.clone()] {
                            let begin = entry.offset as usize;
                            entry.tile.publish(TileBlob::encode(entry.descriptor, &bytes[begin..begin + entry.size as usize]))?;
                        }
                    }
                    Ok(())
                };
                if parts.len() <= 1 {
                    if let Some(part) = parts.first() { encode(part)?; }
                } else {
                    std::thread::scope(|scope| {
                        let jobs: Vec<_> = parts[1..].iter().map(|part| scope.spawn(|| encode(part))).collect();
                        let mut out = encode(&parts[0]);
                        for job in jobs {
                            out = out.and(job.join().map_err(|_| "Raster compression worker panicked".to_owned())?);
                        }
                        out
                    })?;
                }
            }
            Ok(())
        })();
        if let Err(failure) = &result {
            self.fail(failure);
        }
        result
    }
    fn fail(&self, failure: &RasterFailure) {
        for chunk in &self.chunks {
            for entry in &chunk.entries {
                if entry.tile.try_backing().is_none() {
                    let _ = entry.tile.fail(failure.clone());
                }
            }
        }
    }
}
impl Drop for RasterCapture {
    fn drop(&mut self) {
        self.fail(&"Raster capture was abandoned before host backing completed".into());
    }
}

fn refused_root(root: &RasterRevision) -> bool {
    matches!(root.try_data(), Some(Err(_)))
}

#[derive(Default)]
pub(crate) struct ResidentRoots(Option<(layer_core::SceneSnapshot, Vec<(SourceTarget, RasterRevision)>)>);
impl ResidentRoots {
    pub(crate) fn packet<'a>(&'a self, packet: FramePacket<'a>) -> FramePacket<'a> {
        self.0.as_ref().map_or(packet, |(scene, restore)| FramePacket { scene: scene.view(), restore_rasters: restore, ..packet })
    }
}

impl WgpuRasterizer {
    pub(crate) fn resident_root(&mut self, target: SourceTarget) -> RasterRevision {
        let Some(runtime) = self.raster.as_mut() else { return self.empty_root.clone() };
        let Some(current) = runtime.targets.get_mut(&target) else { return self.empty_root.clone() };
        if refused_root(&current.revision) {
            current.revision = RasterRevision::backed(current.contents.data().as_ref().clone());
            runtime.generation += 1;
        }
        current.revision.clone()
    }

    pub(crate) fn resident_roots(&mut self, packet: FramePacket<'_>) -> ResidentRoots {
        let refused: Vec<SourceTarget> = packet.scene.targets().filter(|target| packet.scene.raster(*target).is_some_and(refused_root)).collect();
        if refused.is_empty() && !packet.restore_rasters.iter().any(|(_, root)| refused_root(root)) {
            return ResidentRoots::default();
        }
        let mut scene = packet.scene.snapshot();
        for target in refused {
            let root = self.resident_root(target);
            match target {
                SourceTarget::Paint(handle) => if let Some(source) = scene.artwork.paint.get_mut(handle) { source.raster = root; },
                SourceTarget::Coverage(handle) => if let Some(source) = scene.artwork.coverage.get_mut(handle) { source.raster = root; },
                SourceTarget::Selection(_) => {}
            }
        }
        let restore = packet.restore_rasters.iter()
            .map(|(target, root)| (*target, if refused_root(root) { self.resident_root(*target) } else { root.clone() }))
            .collect();
        ResidentRoots(Some((scene, restore)))
    }

    pub(crate) fn matches_target_revision(
        &self,
        target: SourceTarget,
        revision: &RasterRevision,
        current: &Target,
    ) -> bool {
        current.revision == *revision
            || (!current.revision.failed()
                && self
                    .stamp
                    .matches_pending_predecessor(target, revision, &current.revision))
    }

    pub(super) fn raster_restore_backing_ready(&self, packet: FramePacket<'_>) -> bool {
        let runtime = self.raster.as_ref();
        let ready = |current: Option<&Target>, data: &RasterData| {
            data.tiles.iter().all(|(key, tile)| {
                let retained = !packet.reset_layers
                    && current.is_some_and(|t| {
                        !t.contents.modified(key.coordinate)
                            && t.contents.data()
                                .tiles
                                .get(key)
                                .is_some_and(|old| old.same_capture(tile))
                    });
                retained || match tile.try_backing() {
                    None => false,
                    Some(Ok(blob)) => !cfg!(target_arch="wasm32") || !matches!(blob.poll_compressed(),Ok(layer_core::package::RangeState::Pending)),
                    // Submit reports concrete capture/storage errors.
                    Some(Err(_)) => true,
                }
            })
        };
        for (id, root) in packet.restore_rasters {
            let current = runtime.and_then(|r| r.targets.get(id));
            match root.try_data() {
                None => return false,
                Some(Ok(data)) if !ready(current, &data) => return false,
                _ => {}
            }
        }
        for target in source_access::placed_targets(packet.scene).filter(|t| packet.scene.raster(*t).is_some()) {
            if cfg!(target_arch="wasm32") && packet.scene.original(target).is_some_and(|source| source.tiles.values().any(|tile| matches!(tile.poll_compressed(),Ok(layer_core::package::RangeState::Pending)))) {
                return false;
            }
            for (id, root) in std::iter::once((target, packet.scene.raster(target).unwrap()))
            {
                let current = runtime.and_then(|r| r.targets.get(&id));
                match root.try_data() {
                    Some(Ok(data))
                        if packet.reset_layers
                            || current.is_none_or(|t| !self.matches_target_revision(id, root, t)) =>
                    {
                        if !ready(current, &data) {
                            return false;
                        }
                    }
                    None if packet.reset_layers => {
                        if let Some(current) = current
                            && !ready(Some(current), current.contents.data())
                        {
                            return false;
                        }
                    }
                    _ => {}
                }
            }
        }
        true
    }

    /// Browser hosts supply a worker encoder; GPU mappings remain asynchronous
    /// on their owning event loop. All candidates must retain this transport.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn browser_raster_encoder(&self) -> Option<BrowserRasterEncoder> {
        self.raster.as_ref().and_then(|r| r.encoder.clone())
    }
    #[cfg(target_arch = "wasm32")]
    pub fn set_browser_raster_encoder(&mut self, encoder: BrowserRasterEncoder) {
        self.raster.get_or_insert_with(Default::default).encoder = Some(encoder);
    }

    pub fn set_raster_preparation_wake(&mut self,wake:Arc<dyn Fn()+Send+Sync>) {
        *self.raster.get_or_insert_with(Default::default).preparation_wake.callback.lock().unwrap()=Some(wake);
    }
    #[cfg(test)]
    pub(crate) fn raster_declaration_waker(&self)->Option<std::task::Waker> {
        self.raster.as_ref().map(|runtime|std::task::Waker::from(runtime.preparation_wake.clone()))
    }
    pub(crate) fn raster_declarations(&self)->u64 {
        self.raster.as_ref().map_or(0,|runtime|runtime.preparation_wake.published.load(std::sync::atomic::Ordering::Acquire))
    }
    #[cfg(not(target_arch="wasm32"))]
    pub(crate) fn adopt_raster_preparation_wake(&mut self,previous:&Self) {
        if let Some(previous)=&previous.raster {
            self.raster.get_or_insert_with(Default::default).preparation_wake=previous.preparation_wake.clone();
        }
    }
    pub fn raster_ready(&self) -> bool {
        self.raster
            .as_ref()
            .and_then(|r| r.worker.as_ref())
            .is_none_or(CaptureWorker::ready)
    }
    pub(crate) fn raster_can_accept(&self, bytes: u64) -> bool {
        self.raster
            .as_ref()
            .and_then(|r| r.worker.as_ref())
            .is_none_or(|worker| worker.can_accept(bytes))
    }
    pub(crate) fn raster_worker_failure(&self) -> Option<RasterFailure> {
        self.raster.as_ref()?.worker.as_ref()?.error.lock().unwrap().clone()
    }
    pub(crate) fn retire_failed_raster_worker(&mut self) {
        if let Some(r) = self.raster.as_mut()
            && r.worker.as_ref().is_some_and(|w| {
                w.error.lock().unwrap().as_ref().is_some_and(|f| !f.stopped())
            })
            && let Some(worker) = r.worker.take()
        {
            #[cfg(not(target_arch = "wasm32"))]
            worker.retire_async();
            #[cfg(target_arch = "wasm32")]
            drop(worker);
        }
    }
    pub(crate) fn raster_backing_landed(&self) -> Option<crate::residency::Batch> {
        self.raster.as_ref().and_then(|r| r.worker.as_ref()).and_then(CaptureWorker::landed)
    }

    pub(super) fn prepare_source_backing(&mut self) -> Result<(), GpuRasterError> {
        self.raster.get_or_insert_with(Default::default).ensure_worker()
    }

    fn restore_target(
        &mut self,
        id: SourceTarget,
        current: &mut Target,
        data: Arc<RasterData>,
        reset: bool,
        damage: &mut Vec<(SourceTarget, PixelRect)>,
    ) -> Result<(), GpuRasterError> {
        let extent = self.target_extent(id);
        damage.extend(current.contents.selection_regions(&data,extent).into_iter().map(|rect|(id,rect)));
        let before=if reset {RasterData::default()}else {current.contents.restorable_data()};
        self.restore_live_raster(id, &before, &data)?;
        current.contents.select(data);
        Ok(())
    }

    pub(crate) fn root_changed(&self, scene: SceneView<'_>, target: SourceTarget) -> bool {
        let Some(root) = scene.raster(target).filter(|root| root.try_data().is_some()) else { return false };
        self.raster
            .as_ref()
            .and_then(|runtime| runtime.targets.get(&target))
            .is_some_and(|current| !self.matches_target_revision(target, root, current))
    }

    pub(crate) fn installed_raster(&self, packet: FramePacket<'_>, target: SourceTarget) -> Option<Arc<RasterData>> {
        let root = packet.scene.raster(target)?;
        let explicit = packet.restore_rasters.iter().find(|(id, _)| *id == target).map(|(_, root)| root);
        let wanted = root.try_data().and_then(Result::ok).or_else(|| explicit?.try_data()?.ok());
        let reset = packet.reset_layers || packet.document_extent != self.document_extent;
        match self.raster.as_ref().and_then(|runtime| runtime.targets.get(&target)) {
            Some(current) => (reset
                || explicit.is_some()
                || wanted.is_some() && !self.matches_target_revision(target, root, current))
                .then(|| wanted.unwrap_or_else(|| current.contents.data().clone())),
            None => Some(wanted.unwrap_or_default()),
        }
    }

    pub(super) fn reconcile_rasters(
        &mut self,
        packet: FramePacket<'_>,
        reset: bool,
        tiles: &[Vec<BrushTile>],
    ) -> Result<Vec<(SourceTarget, PixelRect)>, GpuRasterError> {
        self.reconcile_rasters_skipping(packet, reset, tiles, None)
    }

    pub(super) fn reconcile_rasters_skipping(
        &mut self,
        packet: FramePacket<'_>,
        reset: bool,
        _tiles: &[Vec<BrushTile>],
        skip_target: Option<SourceTarget>,
    ) -> Result<Vec<(SourceTarget, PixelRect)>, GpuRasterError> {
        if let Some(error)=self.take_restore_failure() {return Err(error);}
        self.validate_restore_publication()?;
        self.publish_warm_restore_pages()?;
        let mut runtime = self.raster.take().unwrap_or_default();
        let result = (|| {
            let mut damage = Vec::new();
            if let Some(error) = runtime
                .worker
                .as_ref()
                .and_then(|w| w.error.lock().unwrap().as_ref().map(ToString::to_string))
            {
                return Err(GpuRasterError::Effect(error));
            }
            let retained = source_access::retained_targets(packet.scene);
            let count=runtime.targets.len();
            runtime.targets.retain(|id, _| retained.contains_key(id));
            if runtime.targets.len()!=count {runtime.generation+=1;}
            for (&target, scene) in retained.iter().filter(|(t, scene)| scene.raster(**t).is_some()) {
                for (id, revision) in std::iter::once((target, scene.raster(target).unwrap()))
                {
                    if skip_target == Some(id) {
                        continue;
                    }
                    // Backgrounds, groups and generators have no editable color pages.
                    if matches!(id, SourceTarget::Paint(_)) && !self.paint_layers.iter().any(|l| l.id == id) {
                        continue;
                    }
                    let wanted = match revision.try_data() {
                        Some(Ok(data)) => Some(data),
                        Some(Err(error)) => return Err(GpuRasterError::Effect(error)),
                        None => None,
                    };
                    let wanted = if wanted.is_none()
                        && let Some((_, restored)) = packet.restore_rasters.iter().find(|(target, _)| *target == id) {
                        Some(restored.try_data().ok_or(GpuRasterError::NotReady)?.map_err(GpuRasterError::Effect)?)
                    } else { wanted };
                    if let Some(current) = runtime.targets.get_mut(&id) {
                        let explicit = packet.restore_rasters.iter().any(|(target, _)| *target == id);
                        let pending_pub = !reset
                            && !explicit
                            && !current.revision.failed()
                            && self
                                .stamp
                                .matches_pending_predecessor(id, revision, &current.revision);
                        if wanted.is_none() && current.revision != *revision {
                            current.revision = revision.clone();
                            runtime.generation += 1;
                        }
                        if reset || (wanted.is_some() && ((current.revision != *revision && !pending_pub) || explicit)) {
                            let data = wanted.unwrap_or_else(|| current.contents.data().clone());
                            self.restore_target(id, current, data, reset, &mut damage)?;
                            current.revision = revision.clone();
                            self.stamp.clear_unadopted_publications(id);
                            runtime.generation += 1;
                        } else if current.revision == *revision {
                            self.stamp.mark_publication_adopted(id, revision);
                        }
                    } else {
                        // A target inserted with pending pixels, such as a
                        // layer copy with an operation, starts from its source.
                        let data = wanted.unwrap_or_default();
                        if !data.tiles.is_empty() {
                            damage.extend(contents::Contents::new(Arc::new(RasterData::default()))
                                .selection_regions(&data,self.target_extent(id)).into_iter().map(|rect|(id,rect)));
                            self.restore_live_raster(id, &RasterData::default(), &data)?;
                        }
                        runtime.generation+=1;
                        runtime.targets.insert(
                            id,
                            Target {
                                revision: revision.clone(),
                                contents: contents::Contents::new(data),
                            },
                        );
                    }
                    runtime.targets.get_mut(&id).unwrap().contents.configure(*scene, id);
                }
            }
            Ok(damage)
        })();
        self.raster = Some(runtime);
        if result.is_ok() {
            self.stamp.prune_predecessors(self.settling.is_some());
            self.consume_restore_preflight();
        }
        result
    }

    pub(super) fn raster_staging_bytes(&self) -> u64 {
        self.raster_buffers.retained.used()
            + self.raster_buffers.working.used()
            + self.raster_buffers.transfer.used()
    }

    fn alias_resident<T:crate::resident::TextureStorage>(read:crate::resident::Read<'_,T>)
        ->Result<crate::resident::Resident<source_access::RawTile>,GpuRasterError> {
        let pixels=source_access::RawTile {texture:read.value().texture().clone().into(),view:read.value().view().clone()};
        read.alias(pixels).ok_or(GpuRasterError::Invariant("snapshot aliases different physical storage"))
    }
    pub(super) fn raster_input(
        &self,target:SourceTarget,key:TileKey,expected:&layer_core::raster::ContentVersion,submission:Option<&submission::Submission>,
    )->Result<crate::resident::Resident<source_access::RawTile>,GpuRasterError> {
        match key.plane {
            RasterPlane::Color=>{
                let page=self.paint_layers.iter().find(|layer|layer.id==target)
                    .and_then(|layer|layer.pages.iter().find(|page|page.coordinate==key.coordinate))
                    .ok_or(GpuRasterError::Invariant("accepted input is missing"))?;
                Self::alias_resident(page.active().read(expected,submission).ok_or(GpuRasterError::Invariant("accepted input is not readable"))?)
            }
            RasterPlane::WatercolorWetness=>{
                let page=self.paint_layers.iter().find(|layer|layer.id==target)
                    .and_then(|layer|layer.watercolor_wetness_pages.iter().find(|page|page.coordinate==key.coordinate))
                    .ok_or(GpuRasterError::Invariant("accepted input is missing"))?;
                Self::alias_resident(page.surface.read(expected,submission).ok_or(GpuRasterError::Invariant("accepted input is not readable"))?)
            }
            RasterPlane::Mask=>{
                let page=self.layer_masks.pages.get(&(target,key.coordinate))
                    .ok_or(GpuRasterError::Invariant("accepted input is missing"))?;
                Self::alias_resident(page.read(expected,submission)?)
            }
        }
    }
    #[allow(clippy::type_complexity)]
    fn raster_inputs(
        &self,target:SourceTarget,submission:Option<&submission::Submission>,include:impl Fn(TileKey)->bool,
    )->Result<(BTreeMap<TileKey,crate::resident::Resident<source_access::RawTile>>,Option<RasterWatercolor>),GpuRasterError> {
        let mut inputs=BTreeMap::new();let mut watercolor=None;
        if let Some(layer)=self.paint_layers.iter().find(|layer|layer.id==target) {
            for page in &layer.pages {
                let key=TileKey {plane:RasterPlane::Color,coordinate:page.coordinate};if !include(key) {continue;}
                let expected=self.current_raster_version(target,key.plane,key.coordinate)?;
                let read=page.active().read(expected,submission).ok_or(GpuRasterError::NotReady)?;
                inputs.insert(key,Self::alias_resident(read)?);
            }
            for page in &layer.watercolor_wetness_pages {
                let key=TileKey {plane:RasterPlane::WatercolorWetness,coordinate:page.coordinate};if !include(key) {continue;}
                inputs.insert(key,Self::alias_resident(self.read_wetness(target,page,submission)?)?);
            }
            watercolor=layer.watercolor.map(|w|RasterWatercolor {wet_edge:w.wet_edge,burnt_edge:w.burnt_edge,edge_width:w.edge_width});
        }else {
            for ((id,coordinate),page) in &self.layer_masks.pages {
                let key=TileKey {plane:RasterPlane::Mask,coordinate:*coordinate};if *id!=target || !include(key) {continue;}
                let expected=self.current_raster_version(target,key.plane,key.coordinate)?;
                inputs.insert(key,Self::alias_resident(page.read(expected,submission)?)?);
            }
        }
        Ok((inputs,watercolor))
    }

    /// Capture already queue-ordered native candidates through the same bounded
    /// worker as ordinary paint. Validate every input and the actual rounded
    /// staging allocation before recording copies.
    #[cfg(test)]
    pub fn capture_tiles(
        &self,
        copies: &[TileCapture<'_>],
    ) -> Result<RasterCapture, GpuRasterError> {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("immutable raster revision capture"),
            });
        let capture=prepare_capture_compared(&self.raster_buffers,&mut encoder,copies,Vec::new(),|bytes|self.raster_buffers.take(&self.device,bytes))?;
        self.queue.submit([encoder.finish()]);
        Ok(capture.submitted_device(&self.device))
    }

    #[cfg(not(target_arch="wasm32"))]
    fn restore_colour_batch(&mut self,batch:&mut Vec<(Arc<TileBlob>,layer_core::raster::ContentVersion,LayerPage)>,colors:&mut Vec<LayerPage>)->Result<(),GpuRasterError> {
        if batch.is_empty() {return Ok(());}
        let space=self.document_color().space;
        let inputs=self.prepare_raster_uploads(&batch.iter().map(|(blob,_,_)|(blob.clone(),space,space)).collect::<Vec<_>>())?;
        self.submit_restore(|r,scene,encoder| {
            let receipt=encoder.submission();let mut outputs=Vec::with_capacity(batch.len());
            for (_,name,page) in batch.iter_mut() {
                let write=page.primary.initialize(&receipt).ok_or(GpuRasterError::Invariant("prepared output was already initialized"))?;
                outputs.push((write.value().texture.clone(),write.encoded(name.clone())));
            }
            let requests:[_;crate::native_tiles::MAX_BATCH_TILES]=std::array::from_fn(|index| {
                let index=index.min(batch.len()-1);
                crate::native_tiles::NativeTileRestore {blob:&batch[index].0,space,destination:space,working:&outputs[index].0}
            });
            scene.restore_native_tiles(r,&requests[..batch.len()],&inputs,encoder)?;
            inputs.track(encoder);
            let receipt=encoder.submission();
            for (_,output) in outputs {output.publish(&receipt);}
            Ok(())
        })?;
        colors.extend(batch.drain(..).map(|(_,_,page)|page));Ok(())
    }

    /// Restore changed pages only, from exact backing. Called on the GPU owner
    /// after backing is ready; no historical dabs are generated.
    pub fn restore_raster(
        &mut self,
        target: SourceTarget,
        previous: &RasterData,
        data: &RasterData,
    ) -> Result<(), GpuRasterError> {
        #[cfg(target_arch="wasm32")]
        {self.restore_direct(target,previous,data)}
        #[cfg(not(target_arch="wasm32"))]
        {
        if !self.snapshot_worker {return self.restore_direct(target,previous,data);}
        let _trace = crate::performance_trace::Span::new(c"capy.restore");
        let index = self.paint_layers.iter().position(|l| l.id == target);
        let mask = index.is_none();
        data.validate_index(self.target_extent(target), mask, self.document_color())
            .map_err(GpuRasterError::Effect)?;
        // Stage GPU pages before publishing the revision. Keep only one decoded
        // tile on the CPU, rather than a second full decoded document. A failed
        // tile still leaves every live page (including removed pages) intact.
        let (mut colors, mut masks, mut wetness) = (Vec::new(), Vec::new(), Vec::new());
        let mut native_batch=Vec::new();
        for (key,tile) in &data.tiles {
            if previous.tiles.get(key).is_some_and(|old|old.same_capture(tile)) {continue;}
            let blob=tile.wait_backing().map_err(GpuRasterError::Effect)?;
            if blob.descriptor!=tile.descriptor() {return Err(GpuRasterError::Effect("Raster plane has the wrong pixel representation".into()));}
            match key.plane {
                RasterPlane::Color=> {
                    let space=self.document_color().space;
                    let cached=self.source_tiles.borrow().prepared_raster_view(&blob,space,space).is_some();
                    if !cached {self.restore_colour_batch(&mut native_batch,&mut colors)?;}
                    let mut page=self.create_page(key.coordinate,"restored raster tile");page.primary_needs_clear=false;
                    native_batch.push((blob,tile.content_version(),page));
                    if !cached || native_batch.len()==crate::native_tiles::MAX_BATCH_TILES {self.restore_colour_batch(&mut native_batch,&mut colors)?;}
                },
                RasterPlane::Mask=> {
                    self.restore_colour_batch(&mut native_batch,&mut colors)?;
                    masks.push((key.coordinate,self.restore_mask_page(&blob,tile.content_version())?));
                },
                RasterPlane::WatercolorWetness=> {
                    self.restore_colour_batch(&mut native_batch,&mut colors)?;
                    let mut surface=resident::Resident::unwritten(self.create_scalar_page_surface(&self.raster_tiers.paint,"restored watercolor wetness"));
                    self.submit_restore(|r,scene,encoder| {
                        let receipt=encoder.submission();let write=surface.initialize(&receipt).ok_or(GpuRasterError::Invariant("prepared output was already initialized"))?;
                        scene.restore_native_scalars(r,&[crate::native_tiles::scalar::NativeScalarRestore {blob:&blob,working:&write.value().texture}],encoder)?;
                        write.publish(tile.content_version());Ok(())
                    })?;
                    wetness.push(WatercolorWetnessPage {coordinate:key.coordinate,surface,needs_clear:false});
                },
            }
        }
        self.restore_colour_batch(&mut native_batch,&mut colors)?;
        self.publish_restored_pages(target,data,staging::PreparedPages {colors,masks,wetness,..Default::default()})
        }
    }

    pub(super) fn publish_restored_pages(&mut self,target:SourceTarget,data:&RasterData,pages:staging::PreparedPages)->Result<(),GpuRasterError> {
        let index=self.paint_layers.iter().position(|layer|layer.id==target);
        if index.is_none() && (!pages.colors.is_empty() || !pages.wetness.is_empty()) {return Err(GpuRasterError::MissingPaintLayer(target));}
        if let Some(index) = index {
            let layer = &mut self.paint_layers[index];
            layer.pages.retain(|p| {
                data.tiles.contains_key(&TileKey {
                    plane: RasterPlane::Color,
                    coordinate: p.coordinate,
                })
            });
            layer.watercolor_wetness_pages.retain(|p| {
                data.tiles.contains_key(&TileKey {
                    plane: RasterPlane::WatercolorWetness,
                    coordinate: p.coordinate,
                })
            });
            layer.coverage_pages.clear();
            layer.watercolor = data.watercolor.map(|w| WatercolorLayerStyle {
                wet_edge: w.wet_edge,
                burnt_edge: w.burnt_edge,
                edge_width: w.edge_width,
            });
        } else {
            self.layer_masks.pages.retain(|(id, coordinate), _| {
                *id != target
                    || data.tiles.contains_key(&TileKey {
                        plane: RasterPlane::Mask,
                        coordinate: *coordinate,
                    })
            });
        }
        self.append_prepared_pages(target,pages)?;
        self.clear_preview_pages();
        if let Some(native) = &mut self.native_edit {
            native.backing.insert(target, Arc::new(data.clone()));
        }
        if let Some(scene) = &mut self.scene {
            scene.begin_frame();
        }
        Ok(())
    }
}

#[cfg(test)]
mod native_tests;

#[cfg(test)]
mod restore_tests;
#[cfg(test)]
mod failed_commit_tests;

pub(super) mod native_edit;
mod residency;
pub(super) mod staging;

fn prepare_capture_compared(
    pool:&Arc<BufferPool>,encoder:&mut wgpu::CommandEncoder,copies:&[TileCapture<'_>],
    comparisons:Vec<Option<crate::native_tiles::comparison::CanonicalReadback>>,
    mut buffer:impl FnMut(u64)->wgpu::Buffer,
)->Result<PreparedCapture,GpuRasterError> {
    if !comparisons.is_empty() && comparisons.len()!=copies.len() {return Err(GpuRasterError::InvalidExtent);}
    if copies.is_empty() || copies.len() as u64 > MAX_CAPTURE_BYTES / SCALAR_PAGE_BYTES {
        return Err(GpuRasterError::Color(
            "Invalid raster capture tile count".into(),
        ));
    }
    let mut identities = std::collections::HashSet::new();
    let sizes: Vec<_> = copies
        .iter()
        .map(|copy| {
            if !identities.insert(copy.tile.identity()) || copy.tile.try_backing().is_some() {
                return Err(GpuRasterError::Color(
                    "Raster capture reuses a publication ticket".into(),
                ));
            }
            copy.byte_len()
        })
        .collect::<Result<_, _>>()?;
    let mut ranges = Vec::new();
    let mut start = 0;
    let mut staging_bytes = 0;
    while start < copies.len() {
        let mut end = start;
        let mut bytes = 0;
        while end < copies.len() && bytes + sizes[end] + crate::native_tiles::comparison::RESULT_BYTES*u64::from(comparisons.get(end).is_some_and(Option::is_some)) <= CAPTURE_CHUNK {
            bytes += sizes[end]+crate::native_tiles::comparison::RESULT_BYTES*u64::from(comparisons.get(end).is_some_and(Option::is_some));
            end += 1;
        }
        let allocation = bytes.next_power_of_two();
        staging_bytes += allocation;
        if staging_bytes > MAX_CAPTURE_BYTES {
            return Err(GpuRasterError::Effect(
                "Raster capture exceeds the 256 MiB staging budget".into(),
            ));
        }
        ranges.push((start..end, allocation));
        start = end;
    }
    let mut comparisons=comparisons.into_iter();
    let mut chunks = Vec::with_capacity(ranges.len());
    for (range, allocation) in ranges {
        let buffer=buffer(allocation);
        let mut entries = Vec::with_capacity(range.len());
        let mut offset = 0;
        let mut status_offset=range.clone().map(|i|sizes[i]).sum::<u64>();
        for index in range {
            let copy = &copies[index];
            let size = sizes[index];
            match copy.source {
                CaptureSource::Texture(texture) => encoder.copy_texture_to_buffer(
                    texture.as_image_copy(),
                    wgpu::TexelCopyBufferInfo {
                        buffer: &buffer,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset,
                            bytes_per_row: Some((size / u64::from(PAGE_SIZE)) as u32),
                            rows_per_image: Some(PAGE_SIZE),
                        },
                    },
                    texture.size(),
                ),
                CaptureSource::Packed(source) => {
                    encoder.copy_buffer_to_buffer(source, 0, &buffer, offset, size)
                }
            }
            let comparison=comparisons.next().flatten().map(|comparison| {
                let offset=status_offset;comparison.copy(encoder,&buffer,offset);status_offset+=crate::native_tiles::comparison::RESULT_BYTES;(offset,comparison)
            });
            entries.push(Entry {
                offset,
                size,
                descriptor: copy.tile.descriptor(),
                tile: copy.tile.clone(),
                comparison,
            });
            offset += size;
        }
        chunks.push((buffer, entries));
    }
    Ok(PreparedCapture {
        chunks,
        pool: pool.clone(),
    })
}

#[cfg(all(test,not(target_arch="wasm32")))]
mod terminal_mapping_tests {
    use super::*;
    #[test]
    fn retirement_abandons_a_registered_map_on_a_valid_device() {
        let r=crate::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let binding=crate::pipeline_device::DeviceRecipes::from(&r.device).poll_binding();
        r.device.initialize_poll_owner().unwrap();
        let buffer=r.device.create_buffer(&wgpu::BufferDescriptor {label:None,size:4,usage:wgpu::BufferUsages::MAP_READ|wgpu::BufferUsages::COPY_DST,mapped_at_creation:false});
        let encoder=r.device.create_command_encoder(&Default::default());
        let (send,ready)=mpsc::channel();
        let callback=move|result:Result<(),wgpu::BufferAsyncError>| {let _=send.send(result.map_err(|error|error.to_string()));};
        let callback=r.device.callback(callback);
        encoder.map_buffer_on_submit(&buffer,wgpu::MapMode::Read,..,callback);
        binding.retire_lost(||{});
        let outcome=ready.recv_timeout(std::time::Duration::from_secs(1));
        drop(encoder);
        assert!(matches!(outcome,Err(mpsc::RecvTimeoutError::Disconnected)),"registered map was not abandoned: {outcome:?}");
    }
    #[test]
    fn an_abandoned_readback_delivers_a_terminal_error_to_a_receiver_its_owner_keeps() {
        let r=crate::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let binding=crate::pipeline_device::DeviceRecipes::from(&r.device).poll_binding();
        r.device.initialize_poll_owner().unwrap();
        let buffer=r.device.create_buffer(&wgpu::BufferDescriptor {label:None,size:4,usage:wgpu::BufferUsages::MAP_READ|wgpu::BufferUsages::COPY_DST,mapped_at_creation:false});
        let encoder=r.device.create_command_encoder(&Default::default());
        let (send,ready)=mpsc::channel();let retained=send.clone();
        map_then(&r.device,Some(&encoder),&buffer,4,|_|Ok(()),move|result|{let _=send.send(result);});
        binding.retire_lost(||{});
        let outcome=ready.recv_timeout(std::time::Duration::from_secs(1));
        drop(encoder);drop(retained);
        assert!(matches!(outcome,Ok(Err(GpuRasterError::WaitFailed(_)))),"abandoned readback left its request pending: {outcome:?}");
    }
    #[test]
    fn a_readback_completing_while_the_host_waits_wakes_the_host() {
        let r=crate::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let (wake,woken)=mpsc::channel();
        let buffer=r.device.create_buffer(&wgpu::BufferDescriptor {label:None,size:4,usage:wgpu::BufferUsages::MAP_READ|wgpu::BufferUsages::COPY_DST,mapped_at_creation:false});
        let mut encoder=r.device.create_command_encoder(&Default::default());encoder.clear_buffer(&buffer,0,None);
        let (send,ready)=mpsc::channel();
        map_then(&r.device,Some(&encoder),&buffer,4,|_|Ok(()),move|result|{let _=send.send(result);});
        r.device.submit(&r.queue,[encoder.finish()]).unwrap();
        let wake:Arc<dyn Fn()+Send+Sync>=Arc::new(move||{let _=wake.send(());});
        loop {
            r.device.retirement_handle().on_next_completion(&wake);
            if let Ok(result)=ready.try_recv() {result.unwrap();break;}
            woken.recv_timeout(std::time::Duration::from_secs(5)).expect("the completed readback never woke the waiting host");
        }
    }
    #[test]
    fn callback_registered_after_retirement_is_dropped_without_running() {
        struct Abandoned(mpsc::Sender<()>);
        impl Drop for Abandoned {fn drop(&mut self) {let _=self.0.send(());}}
        let r=crate::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let binding=crate::pipeline_device::DeviceRecipes::from(&r.device).poll_binding();
        r.device.initialize_poll_owner().unwrap();binding.retire_lost(||{});
        let (send,ready)=mpsc::channel();let guard=Abandoned(send);
        let (ran,executed)=mpsc::channel();
        let callback=r.device.callback(move|()| {let _=ran.send(());drop(guard);});
        let abandoned=ready.recv_timeout(std::time::Duration::from_secs(1));
        drop(callback);
        assert!(abandoned.is_ok(),"retired callback retained its publisher: {abandoned:?}");
        assert!(executed.try_recv().is_err(),"retired callback ran instead of being abandoned");
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod chunk_mapping_tests {
    use super::*;
    use crate::native_tiles::comparison::{CanonicalComparisons, RESULT_BYTES};
    use layer_core::color::{DocumentColor, RgbSpace, SampleDepth};

    fn entry(offset: u64, size: u64, descriptor: PixelDescriptor) -> Entry {
        Entry {
            offset,
            size,
            descriptor,
            tile: RasterTile::pending(descriptor),
            comparison: None,
        }
    }

    #[test]
    fn chunk_used_bytes_tracks_exact_pixels_alignment_and_contiguity() {
        let u8_desc = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 }.paint_descriptor();
        let u16_desc = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U16 }.paint_descriptor();
        let u8_len = u8_desc.byte_len([PAGE_SIZE; 2]).unwrap() as u64;
        let u16_len = u16_desc.byte_len([PAGE_SIZE; 2]).unwrap() as u64;

        assert_eq!(Chunk::used_bytes(&[]), 0);
        assert_eq!(Chunk::pixel_bytes(&[]), Ok(0));

        let entries = [entry(0, u8_len, u8_desc), entry(u8_len, u16_len, u16_desc)];
        assert_eq!(Chunk::used_bytes(&entries), u8_len + u16_len);
        assert_eq!(Chunk::pixel_bytes(&entries), Ok(u8_len + u16_len));

        let unaligned = [entry(0, 5, u8_desc)];
        assert_eq!(Chunk::used_bytes(&unaligned), 8);

        let gapped = [entry(0, u8_len, u8_desc), entry(u8_len + 4, u8_len, u8_desc)];
        assert!(Chunk::pixel_bytes(&gapped).is_err());
    }

    #[test]
    fn browser_capture_eliminates_main_thread_wasm_pixel_copies_by_construction() {
        let source = include_str!("raster/browser.rs");
        assert!(source.contains("js_sys::Uint8Array"));
        assert!(source.contains("as_uint8array().slice("));
        assert!(!source.contains("Vec::with_capacity"));
        assert!(!source.contains("extend_from_slice"));
        assert!(!source.contains("get_mapped_range(..)"));
    }

    #[test]
    fn chunk_maps_only_used_bytes_inside_larger_pooled_buffer_with_and_without_comparisons() {
        let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let descriptor = RasterPlane::Mask.descriptor(color);
        let tile_bytes = descriptor.byte_len([PAGE_SIZE; 2]).unwrap() as u64;
        let packed = r.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("chunk range test source"),
            size: tile_bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let pooled_capacity = 1024 * 1024;
        let pool_buffer = |device: &wgpu::Device| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("chunk range test staging"),
                size: pooled_capacity,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            })
        };

        let tiles: Vec<_> = (0..3).map(|_| RasterTile::pending(descriptor)).collect();
        let copies: Vec<_> = tiles
            .iter()
            .map(|tile| TileCapture { source: CaptureSource::Packed(&packed), tile: tile.clone() })
            .collect();
        let mut commands = r.device.create_command_encoder(&Default::default());
        let prepared = prepare_capture_compared(&r.raster_buffers, &mut commands, &copies, Vec::new(), |_| pool_buffer(&r.device)).unwrap();
        r.queue.submit([commands.finish()]);
        let mut capture = prepared.submitted_device(&r.device);
        let chunk = &mut capture.chunks[0];
        let expected_pixels = 3 * tile_bytes;
        assert_eq!(chunk.used, expected_pixels);
        assert!(chunk.used < chunk.buffer.size());
        wait_reply(&r.device, &chunk.ready, |cause| cause_of(&chunk.loss, cause)).unwrap();
        assert!(chunk.buffer.slice(..).get_mapped_range().is_err());
        let view = chunk.buffer.slice(..chunk.used).get_mapped_range().unwrap();
        assert_eq!(view.len() as u64, expected_pixels);
        drop(view);
        chunk.buffer.unmap();
        drop(capture);

        let mut allocation = r
            .admit_raster_working(CanonicalComparisons::bytes(3).unwrap(), crate::frame_demand::Allowance::Fresh)
            .unwrap();
        let comparisons = CanonicalComparisons::reserved(&r, 3, &mut allocation).unwrap();
        let mut compared_tiles = Vec::new();
        let mut results = Vec::new();
        let mut predecessors = Vec::new();
        for index in 0..3 {
            let before = layer_core::raster::ContentName::fresh();
            let (tile, writer) = RasterTile::pending_from_live(descriptor, before.into());
            predecessors.push(before);
            compared_tiles.push(tile);
            results.push(Some(comparisons.result(index, writer)));
        }
        let compared_copies: Vec<_> = compared_tiles
            .iter()
            .map(|tile| TileCapture { source: CaptureSource::Packed(&packed), tile: tile.clone() })
            .collect();
        let mut commands = r.device.create_command_encoder(&Default::default());
        let prepared = prepare_capture_compared(&r.raster_buffers, &mut commands, &compared_copies, results, |_| pool_buffer(&r.device)).unwrap();
        r.queue.submit([commands.finish()]);
        let mut capture = prepared.submitted_device(&r.device);
        let chunk = &mut capture.chunks[0];
        let expected_used = expected_pixels + 3 * RESULT_BYTES;
        assert_eq!(Chunk::pixel_bytes(&chunk.entries).unwrap(), expected_pixels);
        assert_eq!(chunk.used, expected_used);
        assert!(chunk.used < chunk.buffer.size());
        wait_reply(&r.device, &chunk.ready, |cause| cause_of(&chunk.loss, cause)).unwrap();
        assert!(chunk.buffer.slice(..).get_mapped_range().is_err());
        let tail = chunk.buffer.slice(expected_pixels..chunk.used).get_mapped_range().unwrap();
        Chunk::resolve_comparisons(&mut chunk.entries, expected_pixels, &tail).unwrap();
        drop(tail);
        chunk.buffer.unmap();
        for (tile, before) in compared_tiles.iter().zip(predecessors) {
            assert_eq!(tile.content_version().matches(&before.into()), Some(true));
        }
    }

    #[test]
    fn capture_lanes_scales_with_parallelism_and_clamps_bounds() {
        for (threads, expected) in [(1, 4), (2, 4), (4, 4), (8, 4), (10, 5), (12, 6), (16, 8), (24, 12), (32, 16), (64, 16), (192, 16)] {
            assert_eq!(capture_lanes(threads), expected, "threads={threads}");
        }
    }

    #[test]
    fn capture_split_covers_every_tile_once_within_four_live_chunks() {
        for lanes in [4usize, 6, 8, 12, 16] {
            for chunks in 1..=5usize {
                for tiles in [1usize, 7, 8, 15, 63, 64] {
                    let counts = vec![tiles; chunks];
                    let waves = plan_capture_waves(lanes, &counts);
                    let mut seen = BTreeSet::new();
                    for (wave_index, parts) in waves.iter().enumerate() {
                        let mut wave_chunks = BTreeSet::new();
                        let mut part_lens = Vec::new();
                        for part in parts {
                            let mut part_tiles = 0usize;
                            for (chunk, range) in part {
                                assert!(!range.is_empty(), "empty range lanes={lanes} chunks={chunks} tiles={tiles}");
                                assert!(*chunk < chunks);
                                assert!(range.end <= tiles);
                                wave_chunks.insert(*chunk);
                                for tile in range.clone() {
                                    assert!(seen.insert((*chunk, tile)), "duplicate tile ({chunk}, {tile})");
                                }
                                part_tiles += range.len();
                            }
                            part_lens.push(part_tiles);
                        }
                        assert!(wave_chunks.len() <= MAX_ACTIVE_CAPTURE_CHUNKS, "live chunks exceeded 4: {wave_chunks:?}");
                        let wave_total: usize = counts[wave_index * MAX_ACTIVE_CAPTURE_CHUNKS..((wave_index + 1) * MAX_ACTIVE_CAPTURE_CHUNKS).min(chunks)].iter().sum();
                        let expected_parts = if wave_total >= 8 { lanes.min(wave_total) } else { 1 };
                        assert_eq!(parts.len(), expected_parts, "lanes={lanes} chunks={chunks} tiles={tiles} wave={wave_index}");
                        let min_len = *part_lens.iter().min().unwrap();
                        let max_len = *part_lens.iter().max().unwrap();
                        assert!(max_len - min_len <= 1, "unbalanced parts {part_lens:?}");
                    }
                    assert_eq!(seen.len(), chunks * tiles, "lanes={lanes} chunks={chunks} tiles={tiles}");
                }
            }
        }
        let six_over_four = plan_capture_waves(6, &[64, 64, 64, 64]);
        assert_eq!(six_over_four.len(), 1);
        assert_eq!(six_over_four[0].len(), 6);
        let lens: Vec<usize> = six_over_four[0].iter().map(|p| p.iter().map(|(_, r)| r.len()).sum()).collect();
        assert_eq!(lens, vec![43, 43, 43, 43, 42, 42]);

        let ragged = plan_capture_waves(12, &[64, 0, 17, 64, 3]);
        assert_eq!(ragged.len(), 2);
        assert_eq!(ragged[0].len(), 12);
        assert_eq!(ragged[1].len(), 1);
        let ragged_total: usize = ragged.iter().flat_map(|w| w.iter()).flat_map(|p| p.iter()).map(|(_, r)| r.len()).sum();
        assert_eq!(ragged_total, 148);
    }
}
