use super::{Opened, OpenedDrawing, OpenedPsd};
use ctk_runtime::platform::{
    Outcome, TurnYielder, WorkerBlob, WorkerBuffer, WorkerFileOutput, WorkerInputFile, WorkerLane, WorkerReadAt,
};
use ctk_runtime::services::{FileHandle, ReadSeek};
use layer_core::{
    BlendSpace, Document, Editor, ImageResolution, MemoryBudget, MemoryReservation, PortableId,
    ProjectLimits,
    color::{
        ColorProfile, DocumentColor, RgbSpace, SampleDepth,
        source::{SourceChannels, SourceImage, SourceInterpretation},
    },
    package::{
        ByteRange, ByteSource, ImmutableBacking, MAX_RANGE_BYTES, PackageLease, RangeState,
        codec::{
            CapturedPreview, OpenOutcome, PreparedPackage, open as open_package, open_artwork_async,
            read_summary_metadata,
        },
        storage_budget::{RESERVE_HEADROOM, STORAGE_UNAVAILABLE},
        store_io::FileFuture,
    },
    raster::TileBlob,
    tile_io,
};
use layer_host::brush_files::{BrushJobBudget, PrefixClass, ReadBrushes, classify_prefix, is_procreate_zip, read_brush_file, sqlite_schema_prefix_len};
use layer_host::gallery::{GalleryDecodedThumb, premultiply_rgba};
use layer_psd::{PsdError, PsdImportLimits, ReadAt, SavedComposite, Source};
use layer_render_wgpu::snapshot::CaptureControl;
use layer_ui::{DestinationFingerprint, FingerprintWriter, Localizer};
use std::{
    collections::BTreeMap,
    io::{self, Read, Seek, SeekFrom, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

const COMPOSITE_YIELD_INTERVAL: usize = 64;
const WORKER_STAGE_STEP_BYTES: usize = 256 * 1024;
pub(in crate::owner) const LAYERED_TIFF_FALLBACK: &str = "capy:psd:fallback-photo";

type SavedCompositeWireHeader = (
    [u32; 2],
    Option<ImageResolution>,
    DocumentColor,
    BlendSpace,
    SourceChannels,
    SampleDepth,
    bool,
    Option<RgbSpace>,
);

struct SeekableHandleReader {
    inner: Mutex<Box<dyn ReadSeek>>,
    len: u64,
}

impl SeekableHandleReader {
    fn open(file: &FileHandle) -> io::Result<Self> {
        let mut reader = file.read()?;
        let len = reader.seek(SeekFrom::End(0))?;
        reader.seek(SeekFrom::Start(0))?;
        Ok(Self {
            inner: Mutex::new(reader),
            len,
        })
    }
}

impl Read for SeekableHandleReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.get_mut().map_err(|_| io::Error::other("Reader poisoned"))?.read(buf)
    }
}

impl Seek for SeekableHandleReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.get_mut().map_err(|_| io::Error::other("Reader poisoned"))?.seek(pos)
    }
}

impl WorkerReadAt for SeekableHandleReader {
    fn byte_len(&self) -> u64 {
        self.len
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        if offset.checked_add(buf.len() as u64).is_none_or(|end| end > self.len) {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "Read past end of file"));
        }
        let mut guard = self.inner.lock().map_err(|_| io::Error::other("Reader poisoned"))?;
        guard.seek(SeekFrom::Start(offset))?;
        guard.read_exact(buf)
    }
}

struct WorkerSource(Box<dyn WorkerReadAt>);

impl ReadAt for WorkerSource {
    fn len(&self) -> u64 {
        self.0.byte_len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), PsdError> {
        self.0.read_exact_at(offset, buf).map_err(|error| {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                PsdError::UnexpectedEof {
                    offset: usize::try_from(offset).unwrap_or(usize::MAX),
                    needed: buf.len(),
                }
            } else {
                PsdError::Read(error.to_string())
            }
        })
    }
}

pub(in crate::owner) struct ChunkedBufferWriter {
    chunks: Vec<WorkerBuffer>,
    current: Vec<u8>,
    total: u64,
}

impl ChunkedBufferWriter {
    pub(in crate::owner) fn new() -> Self {
        Self {
            chunks: Vec::new(),
            current: Vec::new(),
            total: 0,
        }
    }

    fn position(&self) -> u64 {
        self.total
    }

    pub(in crate::owner) fn finish(mut self) -> Vec<WorkerBuffer> {
        if !self.current.is_empty() {
            self.chunks.push(WorkerBuffer::from_vec(self.current));
        }
        self.chunks
    }
}

impl Write for ChunkedBufferWriter {
    fn write(&mut self, mut buf: &[u8]) -> io::Result<usize> {
        let written = buf.len();
        while !buf.is_empty() {
            let room = MAX_RANGE_BYTES - self.current.len();
            let take = buf.len().min(room);
            self.current.extend_from_slice(&buf[..take]);
            self.total = self
                .total
                .checked_add(take as u64)
                .ok_or_else(|| io::Error::other("Worker output length overflow"))?;
            buf = &buf[take..];
            if self.current.len() == MAX_RANGE_BYTES {
                let full = std::mem::take(&mut self.current);
                self.chunks.push(WorkerBuffer::from_vec(full));
            }
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Clone)]
enum CancelSource {
    Control(CaptureControl),
    Flag(Arc<AtomicBool>),
}

impl CancelSource {
    fn is_cancelled(&self) -> bool {
        match self {
            Self::Control(control) => control.is_cancelled(),
            Self::Flag(flag) => flag.load(Ordering::Acquire),
        }
    }

    fn flag(&self) -> &AtomicBool {
        match self {
            Self::Control(control) => control.cancellation_flag(),
            Self::Flag(flag) => flag.as_ref(),
        }
    }
}

pub(in crate::owner) struct WorkerChunkedSource {
    chunks: Vec<WorkerBuffer>,
    length: u64,
    step_open: AtomicBool,
    cancel: Option<CancelSource>,
    yielder: Option<TurnYielder>,
}

impl WorkerChunkedSource {
    pub(in crate::owner) fn new(chunks: Vec<WorkerBuffer>) -> Result<Self, String> {
        let mut length = 0u64;
        for (index, chunk) in chunks.iter().enumerate() {
            let len = chunk.byte_len();
            if len == 0
                || len > MAX_RANGE_BYTES as u64
                || (index + 1 < chunks.len() && len != MAX_RANGE_BYTES as u64)
            {
                return Err("Invalid worker transfer chunk".into());
            }
            length = length
                .checked_add(len)
                .ok_or_else(|| "Worker transfer length overflow".to_owned())?;
        }
        Ok(Self {
            chunks,
            length,
            step_open: AtomicBool::new(false),
            cancel: None,
            yielder: None,
        })
    }

    fn new_stepped(
        chunks: Vec<WorkerBuffer>,
        cancel: CancelSource,
        yielder: TurnYielder,
    ) -> Result<Self, String> {
        let mut source = Self::new(chunks)?;
        source.step_open = AtomicBool::new(true);
        source.cancel = Some(cancel);
        source.yielder = Some(yielder);
        Ok(source)
    }

    fn finish_open(&self) {
        self.step_open.store(false, Ordering::Relaxed);
    }

    fn read_slice(&self, offset: u64, len: usize) -> Result<ByteRange, String> {
        let end = offset
            .checked_add(len as u64)
            .ok_or_else(|| "Worker buffer range overflow".to_owned())?;
        if len > MAX_RANGE_BYTES || end > self.length {
            return Err("Worker buffer range exceeds backing".into());
        }
        if len == 0 {
            return ByteRange::new(Arc::from([]), 0..0).map_err(str::to_string);
        }
        let chunk_size = MAX_RANGE_BYTES as u64;
        let index = usize::try_from(offset / chunk_size)
            .map_err(|_| "Worker buffer offset overflow".to_owned())?;
        let start = (offset % chunk_size) as usize;
        let chunk = &self.chunks[index];
        let chunk_len = chunk.byte_len() as usize;
        if start + len <= chunk_len {
            if let Some(arc) = chunk.shared_arc() {
                return ByteRange::new(arc, start..start + len).map_err(str::to_string);
            }
            let bytes = chunk.read_range(start as u64, len)?;
            return ByteRange::new(bytes, 0..len).map_err(str::to_string);
        }
        let first_len = chunk_len - start;
        let second_len = len - first_len;
        let first = chunk.read_range(start as u64, first_len)?;
        let second = self.chunks[index + 1].read_range(0, second_len)?;
        let mut combined = Vec::with_capacity(len);
        combined.extend_from_slice(&first);
        combined.extend_from_slice(&second);
        ByteRange::new(Arc::from(combined), 0..len).map_err(str::to_string)
    }
}

impl ByteSource for WorkerChunkedSource {
    fn byte_len(&self) -> u64 {
        self.length
    }

    fn poll(&self, offset: u64, len: usize) -> Result<RangeState, String> {
        self.read_slice(offset, len).map(RangeState::Ready)
    }

    fn wait(&self, offset: u64, len: usize) -> FileFuture<'_, ByteRange> {
        Box::pin(async move {
            if self.step_open.load(Ordering::Relaxed) {
                if self.cancel.as_ref().is_some_and(CancelSource::is_cancelled) {
                    return Err("Package operation cancelled".into());
                }
                if let Some(yielder) = self.yielder {
                    yielder.yield_turn().await;
                }
                if self.cancel.as_ref().is_some_and(CancelSource::is_cancelled) {
                    return Err("Package operation cancelled".into());
                }
            }
            self.read_slice(offset, len)
        })
    }
}

fn push_slice(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), String> {
    let len = u32::try_from(bytes.len()).map_err(|_| "Worker payload exceeds transfer limit".to_owned())?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

fn take_slice<'a>(input: &mut &'a [u8]) -> Result<&'a [u8], String> {
    if input.len() < 4 {
        return Err("Truncated worker payload".into());
    }
    let len = u32::from_le_bytes([input[0], input[1], input[2], input[3]]) as usize;
    *input = &input[4..];
    if input.len() < len {
        return Err("Truncated worker payload".into());
    }
    let (head, tail) = input.split_at(len);
    *input = tail;
    Ok(head)
}

fn take_u8(input: &mut &[u8]) -> Result<u8, String> {
    let value = *input
        .first()
        .ok_or_else(|| "Truncated worker payload".to_owned())?;
    *input = &input[1..];
    Ok(value)
}

fn take_u32(input: &mut &[u8]) -> Result<u32, String> {
    if input.len() < 4 {
        return Err("Truncated worker payload".into());
    }
    let value = u32::from_le_bytes([input[0], input[1], input[2], input[3]]);
    *input = &input[4..];
    Ok(value)
}

fn take_u64(input: &mut &[u8]) -> Result<u64, String> {
    if input.len() < 8 {
        return Err("Truncated worker payload".into());
    }
    let value = u64::from_le_bytes([
        input[0], input[1], input[2], input[3], input[4], input[5], input[6], input[7],
    ]);
    *input = &input[8..];
    Ok(value)
}

fn take_fixed<const N: usize>(input: &mut &[u8]) -> Result<[u8; N], String> {
    if input.len() < N {
        return Err("Truncated worker payload".into());
    }
    let mut out = [0u8; N];
    out.copy_from_slice(&input[..N]);
    *input = &input[N..];
    Ok(out)
}

fn take_buffers(
    iter: &mut std::vec::IntoIter<WorkerBuffer>,
    count: usize,
) -> Result<Vec<WorkerBuffer>, String> {
    let mut taken = Vec::with_capacity(count);
    for _ in 0..count {
        taken.push(
            iter.next()
                .ok_or_else(|| "Truncated worker transfer buffers".to_owned())?,
        );
    }
    Ok(taken)
}

fn encode_saved_composite(
    meta: &mut Vec<u8>,
    buffers: &mut Vec<WorkerBuffer>,
    composite: &SavedComposite,
) -> Result<(), String> {
    let interp = &composite.image.interpretation;
    let (builtin_profile, icc): (Option<RgbSpace>, &[u8]) = match &interp.profile {
        ColorProfile::Builtin(space) => (Some(*space), &[]),
        ColorProfile::Icc(bytes) => (None, &bytes[..]),
    };
    let header: SavedCompositeWireHeader = (
        composite.image.extent,
        composite.image.resolution,
        composite.color,
        composite.blend,
        interp.channels,
        interp.depth,
        interp.profile_assumed,
        builtin_profile,
    );
    let header_bytes = serde_json::to_vec(&header).map_err(|e| e.to_string())?;
    push_slice(meta, &header_bytes)?;
    push_slice(meta, icc)?;
    let tile_count = u32::try_from(composite.image.tiles.len())
        .map_err(|_| "Saved composite exceeds tile transfer limit".to_owned())?;
    meta.extend_from_slice(&tile_count.to_le_bytes());

    let mut tile_writer = ChunkedBufferWriter::new();
    let mut tile_records = Vec::with_capacity(composite.image.tiles.len() * 68);
    for (&[tx, ty], tile) in &composite.image.tiles {
        #[cfg(not(target_arch = "wasm32"))]
        let compressed = match tile.memory_compressed()? {
            Some(bytes) => bytes,
            None => Arc::from(&*tile.compressed_on_worker()?),
        };
        #[cfg(target_arch = "wasm32")]
        let compressed = tile
            .ready_compressed()?
            .ok_or_else(|| "Saved composite tile is unavailable in worker memory".to_owned())?;
        let offset = tile_writer.position();
        let len = u32::try_from(compressed.len())
            .map_err(|_| "Saved composite tile exceeds transfer limit".to_owned())?;
        let crc = tile_io::crc32(&compressed);
        tile_writer
            .write_all(&compressed)
            .map_err(|e| e.to_string())?;
        tile_records.extend_from_slice(&tx.to_le_bytes());
        tile_records.extend_from_slice(&ty.to_le_bytes());
        tile_records.extend_from_slice(&tile.resource_id().bytes());
        match tile.encoded_fingerprint() {
            Some(digest) => {
                tile_records.push(1);
                tile_records.extend_from_slice(&digest);
            }
            None => tile_records.push(0),
        }
        tile_records.extend_from_slice(&offset.to_le_bytes());
        tile_records.extend_from_slice(&len.to_le_bytes());
        tile_records.extend_from_slice(&crc.to_le_bytes());
    }
    let tile_chunks = tile_writer.finish();
    let chunk_count = u32::try_from(tile_chunks.len())
        .map_err(|_| "Saved composite exceeds transfer chunk limit".to_owned())?;
    meta.extend_from_slice(&chunk_count.to_le_bytes());
    meta.extend_from_slice(&tile_records);
    buffers.extend(tile_chunks);
    Ok(())
}

async fn decode_saved_composite_async(
    meta: &mut &[u8],
    buffers: &mut std::vec::IntoIter<WorkerBuffer>,
    cancelled: &AtomicBool,
    yielder: TurnYielder,
    cancel_message: &str,
) -> Result<SavedComposite, String> {
    if cancelled.load(Ordering::Acquire) {
        return Err(cancel_message.into());
    }
    let header_bytes = take_slice(meta)?;
    let (
        extent,
        resolution,
        color,
        blend,
        channels,
        depth,
        profile_assumed,
        builtin_profile,
    ): SavedCompositeWireHeader = serde_json::from_slice(header_bytes).map_err(|e| e.to_string())?;
    let icc_bytes = take_slice(meta)?;
    let profile = match builtin_profile {
        Some(space) => ColorProfile::Builtin(space),
        None => ColorProfile::Icc(icc_bytes.to_vec().into()),
    };
    let interpretation = SourceInterpretation {
        channels,
        depth,
        profile,
        profile_assumed,
    };
    let descriptor = interpretation.descriptor();
    let tile_count = take_u32(meta)? as usize;
    let chunk_count = take_u32(meta)? as usize;
    let tile_chunks = take_buffers(buffers, chunk_count)?;
    let backing = ImmutableBacking::new(Arc::new(WorkerChunkedSource::new(tile_chunks)?))
        .map_err(str::to_string)?;
    let lease = PackageLease::new(backing);
    let max_bytes = usize::try_from(ProjectLimits::default().asset_bytes).unwrap_or(usize::MAX);
    let mut total_compressed = 0usize;
    let mut tiles = BTreeMap::new();
    for index in 0..tile_count {
        if index > 0 && index % COMPOSITE_YIELD_INTERVAL == 0 {
            if cancelled.load(Ordering::Acquire) {
                return Err(cancel_message.into());
            }
            yielder.yield_turn().await;
            if cancelled.load(Ordering::Acquire) {
                return Err(cancel_message.into());
            }
        }
        let tx = take_u32(meta)?;
        let ty = take_u32(meta)?;
        let resource_id = PortableId::from_bytes(take_fixed::<16>(meta)?);
        let has_fingerprint = take_fixed::<1>(meta)?[0];
        let fingerprint = if has_fingerprint != 0 {
            Some(take_fixed::<32>(meta)?)
        } else {
            None
        };
        let offset = take_u64(meta)?;
        let len = take_u32(meta)?;
        let crc = take_u32(meta)?;
        total_compressed = total_compressed
            .checked_add(len as usize)
            .filter(|bytes| *bytes <= max_bytes)
            .ok_or_else(|| "Saved composite exceeds asset limit".to_owned())?;
        let blob = TileBlob::from_backed_range(
            resource_id,
            descriptor,
            &lease,
            offset,
            u64::from(len),
            crc,
            fingerprint,
        )?;
        if tiles.insert([tx, ty], Arc::new(blob)).is_some() {
            return Err("Duplicate tile in saved composite".into());
        }
    }
    let image = SourceImage {
        extent,
        resolution,
        interpretation,
        tiles,
    };
    image.validate()?;
    Ok(SavedComposite {
        image: Arc::new(image),
        color,
        blend,
    })
}

pub(in crate::owner) async fn is_psd_file_async(file: &FileHandle, lane: Option<&WorkerLane>) -> Result<bool, String> {
    let prefix = file.read_prefix(layer_psd::procreate::SNIFF_PREFIX_BYTES).await.map_err(|e| e.to_string())?;
    if prefix.starts_with(b"8BPS") || prefix.starts_with(b"CSFCHUNK") {
        return Ok(true);
    }
    match is_procreate_file_async(file, &prefix, lane).await {
        Outcome::Done(procreate) => Ok(procreate),
        Outcome::Cancelled => Err("Image import cancelled".into()),
        Outcome::Failed(error) => Err(error),
    }
}

pub(in crate::owner) async fn is_procreate_file_async(file: &FileHandle, prefix: &[u8], lane: Option<&WorkerLane>) -> Outcome<bool> {
    if !layer_psd::may_be_procreate(prefix) {
        return Outcome::Done(false);
    }
    let Some(lane) = lane else { return Outcome::Done(true) };
    match lane.call_file(procreate_probe_file_worker_job, Vec::new(), worker_input_file(file)).await {
        Outcome::Done(output) => Outcome::Done(output.meta == [1]),
        Outcome::Cancelled => Outcome::Cancelled,
        Outcome::Failed(error) => Outcome::Failed(error),
    }
}

fn procreate_probe_file_worker_job(_input: Vec<u8>, mut file: Box<dyn WorkerReadAt>) -> Result<WorkerFileOutput, String> {
    Ok(WorkerFileOutput { meta: vec![u8::from(layer_psd::is_procreate(&mut file))], buffers: Vec::new() })
}

pub(in crate::owner) async fn is_layered_tiff_file_async(
    file: &FileHandle,
    prefix: &[u8],
    lane: Option<&WorkerLane>,
    cancelled: &AtomicBool,
) -> Outcome<bool> {
    if cancelled.load(Ordering::Acquire) {
        return Outcome::Cancelled;
    }
    if !layer_psd::sniff_tiff(prefix) {
        return Outcome::Done(false);
    }
    let Some(lane) = lane else {
        if file.worker_blob_id().is_some() {
            return Outcome::Done(false);
        }
        let layered = file.read().is_ok_and(|mut input| layer_psd::is_layered_tiff(&mut input, cancelled));
        if cancelled.load(Ordering::Acquire) {
            return Outcome::Cancelled;
        }
        return Outcome::Done(layered);
    };
    match lane.call_file(layered_tiff_probe_file_worker_job, Vec::new(), worker_input_file(file)).await {
        Outcome::Done(_) if cancelled.load(Ordering::Acquire) => Outcome::Cancelled,
        Outcome::Done(output) => Outcome::Done(output.meta == [1]),
        Outcome::Cancelled => Outcome::Cancelled,
        Outcome::Failed(_) if cancelled.load(Ordering::Acquire) => Outcome::Cancelled,
        Outcome::Failed(error) => Outcome::Failed(error),
    }
}

fn layered_tiff_probe_file_worker_job(_input: Vec<u8>, mut file: Box<dyn WorkerReadAt>) -> Result<WorkerFileOutput, String> {
    Ok(WorkerFileOutput { meta: vec![u8::from(layer_psd::is_layered_tiff(&mut file, &AtomicBool::new(false)))], buffers: Vec::new() })
}

pub(in crate::owner) async fn classify_files(files: Vec<FileHandle>, zip_probe: Option<&WorkerLane>) -> Option<Vec<(FileHandle, PrefixClass, layer_ui::GalleryImportFileKind)>> {
    let mut out = Vec::with_capacity(files.len());
    for file in files {
        let (class, gallery_kind) = classify_file(&file, zip_probe).await?;
        out.push((file, class, gallery_kind));
    }
    Some(out)
}

async fn classify_file(file: &FileHandle, zip_probe: Option<&WorkerLane>) -> Option<(PrefixClass, layer_ui::GalleryImportFileKind)> {
    let mut prefix = file.read_prefix(8192).await.unwrap_or_default();
    let mut class = classify_prefix(&prefix, file.name());
    if class == PrefixClass::Other && let Some(page_size) = sqlite_schema_prefix_len(&prefix) {
        prefix = file.read_prefix(page_size).await.unwrap_or(prefix);
        class = classify_prefix(&prefix, file.name());
    }
    if class == PrefixClass::Other && prefix.starts_with(b"PK\x03\x04") {
        class = match zip_class(file, zip_probe).await {
            Outcome::Done(zip) => zip,
            Outcome::Cancelled => return None,
            Outcome::Failed(_) => PrefixClass::Other,
        };
        if class == PrefixClass::BrushArchive && file.byte_len().is_some_and(|len| len > BrushJobBudget::for_process().max_bytes) {
            class = PrefixClass::Other;
        }
    }
    let mut gallery_kind = crate::owner::gallery::gallery_import_kind(class, file.name(), &prefix);
    if class == PrefixClass::Image && layer_psd::sniff_tiff(&prefix) {
        let never = AtomicBool::new(false);
        match is_layered_tiff_file_async(file, &prefix, zip_probe, &never).await {
            Outcome::Done(true) => gallery_kind = layer_ui::GalleryImportFileKind::Psd,
            Outcome::Done(false) | Outcome::Failed(_) => {}
            Outcome::Cancelled => return None,
        }
    }
    Some((class, gallery_kind))
}

pub(in crate::owner) async fn zip_class(file: &FileHandle, lane: Option<&WorkerLane>) -> Outcome<PrefixClass> {
    let Some(lane) = lane else {
        return Outcome::Done(file.read().map_or(PrefixClass::Other, |mut input| zip_class_of(&mut input)));
    };
    match lane.call_file(zip_probe_file_worker_job, Vec::new(), worker_input_file(file)).await {
        Outcome::Done(output) => Outcome::Done(match output.meta[..] {
            [1] => PrefixClass::BrushArchive,
            [2] => PrefixClass::LayeredDrawing,
            _ => PrefixClass::Other,
        }),
        Outcome::Cancelled => Outcome::Cancelled,
        Outcome::Failed(error) => Outcome::Failed(error),
    }
}

pub(in crate::owner) fn zip_class_of(input: &mut (impl Read + Seek)) -> PrefixClass {
    let Ok(at) = input.stream_position() else { return PrefixClass::Other };
    let class = if is_procreate_zip(input) {
        PrefixClass::BrushArchive
    } else if layer_psd::is_procreate(input) {
        PrefixClass::LayeredDrawing
    } else {
        PrefixClass::Other
    };
    if input.seek(SeekFrom::Start(at)).is_ok() { class } else { PrefixClass::Other }
}

#[cfg(not(target_arch = "wasm32"))]
pub(in crate::owner) fn spool_pipe(
    prefix: &[u8],
    rest: Box<dyn ReadSeek>,
    limit: u64,
    sample_facts: impl FnOnce(&std::path::Path) -> Result<layer_core::package::storage_budget::StorageFacts, String>,
    cancelled: &AtomicBool,
) -> Result<Box<dyn ReadSeek>, layer_core::package::spool::SpoolError> {
    use layer_core::package::spool::{BoundedSpool, SpoolDestination, SpoolError, SPOOL_CHUNK_BYTES};
    let directory = layer_core::temp_files::directory().map_err(|_| SpoolError::StorageUnavailable)?;
    let mut spooled = BoundedSpool::new(
        SpoolDestination::Temporary { directory, prefix: "pipe" },
        limit,
        SPOOL_CHUNK_BYTES,
        layer_core::package::storage_budget::StorageBudget::process(),
        sample_facts,
    )?
    .copy(&mut Read::chain(prefix, rest), cancelled)?;
    spooled.seek(SeekFrom::Start(prefix.len() as u64)).map_err(SpoolError::Read)?;
    Ok(Box::new(spooled))
}

fn zip_probe_file_worker_job(_input: Vec<u8>, mut file: Box<dyn WorkerReadAt>) -> Result<WorkerFileOutput, String> {
    let kind = match zip_class_of(&mut file) {
        PrefixClass::BrushArchive => 1,
        PrefixClass::LayeredDrawing => 2,
        _ => 0,
    };
    Ok(WorkerFileOutput { meta: vec![kind], buffers: Vec::new() })
}

pub(in crate::owner) fn worker_input_file(file: &FileHandle) -> WorkerInputFile {
    if let Some(blob_id) = file.worker_blob_id() {
        return WorkerInputFile::PlatformBlob(WorkerBlob::new(blob_id, file.clone()));
    }
    let file = file.clone();
    WorkerInputFile::Reader(Box::new(move || {
        Ok(Box::new(SeekableHandleReader::open(&file)?) as Box<dyn WorkerReadAt>)
    }))
}

pub(in crate::owner) fn encode_open_request(source_name: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(4 + source_name.len());
    push_slice(&mut out, source_name.as_bytes())?;
    Ok(out)
}

pub(in crate::owner) fn source_preview(capture: &layer_core::ArtworkCapture, image: &layer_core::color::source::SourceImage, cancel: &AtomicBool) -> Option<CapturedPreview> {
    let output = capture.artwork.outputs.get(capture.artwork.default_output)?;
    let preview = layer_host::photo_reader::preview(image, cancel).ok()?;
    Some(CapturedPreview { checkpoint: capture.checkpoint, context: output.context.clone(), preview })
}

pub(in crate::owner) fn psd_open_file_worker_job(
    input: Vec<u8>,
    file: Box<dyn WorkerReadAt>,
) -> Result<WorkerFileOutput, String> {
    let mut slice = input.as_slice();
    let name_bytes = take_slice(&mut slice)?;
    let source_name = std::str::from_utf8(name_bytes).map_err(|e| e.to_string())?;
    let limits = PsdImportLimits {
        memory_budget: Some(MemoryBudget::process()),
        ..PsdImportLimits::default()
    };
    let cancel = AtomicBool::new(false);
    let mut magic = [0u8; 4];
    let is_tiff = file.byte_len() >= 4
        && file.read_exact_at(0, &mut magic).is_ok()
        && layer_psd::sniff_tiff(&magic);
    let source = Source::new(WorkerSource(file));
    let outcome = layer_psd::import_psd_source(source, source_name, &limits, &cancel).map_err(|err| {
        if is_tiff && matches!(err, layer_psd::PsdImportError::NotPsd) {
            LAYERED_TIFF_FALLBACK.to_owned()
        } else {
            layer_ui::encode_psd_import_error(&err, false)
        }
    })?;
    let editor = Editor::new(outcome.document);
    let capture = editor.capture(1, Default::default()).map_err(|e| e.to_string())?;
    let preview = outcome.saved_composite.as_ref().and_then(|composite| source_preview(&capture, &composite.image, &cancel));
    let prepared = PreparedPackage::prepare(&capture, preview, &cancel)?;
    let mut package_writer = ChunkedBufferWriter::new();
    let mut fp = FingerprintWriter::new(&mut package_writer);
    prepared.write(&mut fp, &cancel)?;
    let fingerprint = fp.finish();
    let mut buffers = package_writer.finish();
    let package_chunk_count = u32::try_from(buffers.len())
        .map_err(|_| "Package output exceeds transfer chunk limit".to_owned())?;
    let mut meta = Vec::with_capacity(128);
    meta.extend_from_slice(&package_chunk_count.to_le_bytes());
    meta.extend_from_slice(&fingerprint.bytes.to_le_bytes());
    push_slice(&mut meta, fingerprint.sha256.as_bytes())?;
    match outcome.saved_composite.as_ref() {
        Some(composite) => {
            meta.push(1);
            encode_saved_composite(&mut meta, &mut buffers, composite)?;
        }
        None => meta.push(0),
    }
    Ok(WorkerFileOutput { meta, buffers })
}

async fn decode_open_reply_inner(
    output: WorkerFileOutput,
    need_composite: bool,
    cancel: CancelSource,
    yielder: TurnYielder,
    cancel_message: &str,
) -> Result<(Document, Option<SavedComposite>, Vec<WorkerBuffer>, DestinationFingerprint), String> {
    if cancel.is_cancelled() { return Err(cancel_message.into()); }
    let mut meta = output.meta.as_slice();
    let package_chunk_count = take_u32(&mut meta)? as usize;
    let fingerprint = DestinationFingerprint {
        bytes: take_u64(&mut meta)?,
        sha256: std::str::from_utf8(take_slice(&mut meta)?).map_err(|e| e.to_string())?.to_owned(),
    };
    let has_composite = take_u8(&mut meta)?;
    let mut buffer_iter = output.buffers.into_iter();
    let package_chunks = take_buffers(&mut buffer_iter, package_chunk_count)?;
    let retained_chunks = package_chunks.clone();
    let saved_composite = if need_composite && has_composite != 0 {
        Some(
            decode_saved_composite_async(
                &mut meta,
                &mut buffer_iter,
                cancel.flag(),
                yielder,
                cancel_message,
            )
            .await?,
        )
    } else {
        drop(buffer_iter);
        None
    };

    let project = open_worker_package_async(package_chunks, cancel, yielder, cancel_message).await?;
    Ok((project, saved_composite, retained_chunks, fingerprint))
}

async fn open_worker_package_async(
    package_chunks: Vec<WorkerBuffer>,
    cancel: CancelSource,
    yielder: TurnYielder,
    cancel_message: &str,
) -> Result<Document, String> {
    yielder.yield_turn().await;
    if cancel.is_cancelled() {
        return Err(cancel_message.into());
    }

    let package_source = Arc::new(WorkerChunkedSource::new_stepped(
        package_chunks,
        cancel.clone(),
        yielder,
    )?);
    let backing = ImmutableBacking::new(package_source.clone()).map_err(str::to_string)?;
    let open_outcome = open_artwork_async(backing, ProjectLimits::for_import(), cancel.flag()).await;
    package_source.finish_open();
    if cancel.is_cancelled() {
        return Err(cancel_message.into());
    }
    let project = match open_outcome? {
        OpenOutcome::Candidate {
            artwork, memory, ..
        } => Document::from_artwork(artwork)
            .map_err(|e| e.to_string())?
            .with_memory(memory),
        OpenOutcome::Preserved { reason, .. }
        | OpenOutcome::Failure { reason, .. }
        | OpenOutcome::RecoveredView { reason, .. } => {
            return Err(reason);
        }
    };

    yielder.yield_turn().await;
    if cancel.is_cancelled() {
        return Err(cancel_message.into());
    }
    project.admit(ProjectLimits::for_import())?;

    yielder.yield_turn().await;
    if cancel.is_cancelled() {
        return Err(cancel_message.into());
    }
    layer_color::validate_document_color(&project)?;
    if cancel.is_cancelled() {
        return Err(cancel_message.into());
    }
    Ok(project)
}

pub(super) async fn decode_open_response_async(
    output: WorkerFileOutput,
    source_name: String,
    cancel: CaptureControl,
    yielder: TurnYielder,
) -> Result<OpenedDrawing, String> {
    const CANCELLED: &str = "The file was not opened";
    let (project, saved_composite, _, _) = decode_open_reply_inner(
        output,
        true,
        CancelSource::Control(cancel),
        yielder,
        CANCELLED,
    )
    .await?;
    Ok(OpenedDrawing {
        project,
        location: None,
        fingerprint: None,
        psd: Some(OpenedPsd {
            source_name,
            saved_composite,
        }),
        kind: super::OpenedKind::Import(layer_ui::ImportSource::Psd),
    })
}

pub(super) fn psd_place_file_worker_job(
    _input: Vec<u8>,
    mut file: Box<dyn WorkerReadAt>,
) -> Result<WorkerFileOutput, String> {
    let limits = PsdImportLimits {
        memory_budget: Some(MemoryBudget::process()),
        ..PsdImportLimits::default()
    };
    let cancel = AtomicBool::new(false);
    let composite = layer_psd::import_psd_flattened_image_from_reader(&mut file, &limits, &cancel)
        .map_err(|err| layer_ui::encode_psd_import_error(&err, true))?;
    let mut meta = Vec::new();
    let mut buffers = Vec::new();
    encode_saved_composite(&mut meta, &mut buffers, &composite)?;
    Ok(WorkerFileOutput { meta, buffers })
}

pub(super) async fn decode_place_response_async(
    output: WorkerFileOutput,
    cancel: &CaptureControl,
    yielder: TurnYielder,
) -> Result<SavedComposite, String> {
    let mut meta = output.meta.as_slice();
    let mut buffers = output.buffers.into_iter();
    decode_saved_composite_async(
        &mut meta,
        &mut buffers,
        cancel.cancellation_flag(),
        yielder,
        "Image import cancelled",
    )
    .await
}

pub(in crate::owner) enum WorkerStageError {
    Cancelled,
    StorageUnavailable,
    TooLarge,
    Failed(String),
}

impl WorkerStageError {
    fn into_worker_message(self) -> String {
        match self {
            Self::Cancelled => "Image import cancelled".into(),
            Self::StorageUnavailable => STORAGE_UNAVAILABLE.into(),
            Self::TooLarge => layer_ui::PSD_ERROR_TOO_LARGE.into(),
            Self::Failed(reason) => reason,
        }
    }
}

pub(in crate::owner) struct ValidatedCapyMeta {
    pub(in crate::owner) canvas_size: Option<[u32; 2]>,
    pub(in crate::owner) preview_thumb: Option<GalleryDecodedThumb>,
    pub(in crate::owner) has_import_report: bool,
    pub(in crate::owner) has_import_notes: bool,
}

fn preview_to_thumb(preview: &layer_core::package::preview::Preview) -> GalleryDecodedThumb {
    let [width, height] = preview.size();
    GalleryDecodedThumb { width, height, rgba: premultiply_rgba(preview.pixels()) }
}

pub(in crate::owner) fn validate_capy_backing(
    backing: ImmutableBacking,
    project_limits: ProjectLimits,
    cancelled: &AtomicBool,
) -> Result<ValidatedCapyMeta, WorkerStageError> {
    let damaged = || WorkerStageError::Failed(layer_ui::import_report::PSD_ERROR_DAMAGED.into());
    let outcome = open_package(backing.clone(), project_limits, cancelled).map_err(|err| {
        if cancelled.load(Ordering::Acquire) {
            WorkerStageError::Cancelled
        } else if err == layer_core::MEMORY_BUDGET_EXCEEDED {
            WorkerStageError::TooLarge
        } else {
            damaged()
        }
    })?;
    match outcome {
        OpenOutcome::Candidate { artwork, preview, .. } => {
            let document = Document::from_artwork(artwork).map_err(|_| damaged())?;
            if document.validate_integrity().is_err() {
                return Err(damaged());
            }
            Ok(ValidatedCapyMeta {
                canvas_size: Some(document.composition().size),
                preview_thumb: preview.as_ref().map(preview_to_thumb),
                has_import_report: document.import_report().is_some(),
                has_import_notes: document.has_import_notes(),
            })
        }
        OpenOutcome::Preserved { preview, .. } => {
            let summary = read_summary_metadata(&backing, project_limits, cancelled).ok();
            let has_import_notes = summary
                .as_ref()
                .and_then(|s| s.import_report.as_ref())
                .is_some_and(|report| report.active_note_count > 0);
            Ok(ValidatedCapyMeta {
                canvas_size: summary.as_ref().and_then(|s| s.canvas_size),
                preview_thumb: preview.as_ref().map(preview_to_thumb),
                has_import_report: summary.as_ref().is_some_and(|s| s.import_report.is_some()),
                has_import_notes,
            })
        }
        OpenOutcome::Failure { .. } | OpenOutcome::RecoveredView { .. } => Err(damaged()),
    }
}

struct WorkerReadAtByteSource(Arc<dyn WorkerReadAt>);

impl WorkerReadAtByteSource {
    fn read_slice(&self, offset: u64, len: usize) -> Result<ByteRange, String> {
        let end = offset.checked_add(len as u64).ok_or_else(|| "Package range overflow".to_owned())?;
        if len > MAX_RANGE_BYTES || end > self.0.byte_len() {
            return Err("Package range exceeds backing limit".into());
        }
        if len == 0 {
            return ByteRange::new(Arc::from([]), 0..0).map_err(str::to_string);
        }
        let mut buf = vec![0u8; len];
        self.0.read_exact_at(offset, &mut buf).map_err(|e| e.to_string())?;
        ByteRange::new(Arc::from(buf), 0..len).map_err(str::to_string)
    }
}

impl ByteSource for WorkerReadAtByteSource {
    fn byte_len(&self) -> u64 { self.0.byte_len() }
    fn poll(&self, offset: u64, len: usize) -> Result<RangeState, String> { self.read_slice(offset, len).map(RangeState::Ready) }
    fn wait(&self, offset: u64, len: usize) -> FileFuture<'_, ByteRange> { Box::pin(std::future::ready(self.read_slice(offset, len))) }
}

fn total_worker_buffer_len(buffers: &[WorkerBuffer]) -> Result<u64, WorkerStageError> {
    buffers.iter().try_fold(0u64, |acc, b| acc.checked_add(b.byte_len()).ok_or(WorkerStageError::TooLarge))
}

fn check_stage_limits(len: u64, max_bytes: u64, storage_available: Option<u64>) -> Result<(), WorkerStageError> {
    if storage_available.is_some_and(|avail| len.checked_add(RESERVE_HEADROOM).is_none_or(|need| need > avail)) {
        return Err(WorkerStageError::StorageUnavailable);
    }
    if len > max_bytes {
        return Err(WorkerStageError::TooLarge);
    }
    Ok(())
}

pub(in crate::owner) fn write_worker_buffers(buffers: &[WorkerBuffer], out: &mut dyn Write) -> Result<(), String> {
    for buffer in buffers {
        if let Some(slice) = buffer.as_slice() {
            out.write_all(slice).map_err(|err| err.to_string())?;
        } else {
            let len = buffer.byte_len();
            let mut offset = 0u64;
            while offset < len {
                let step = (len - offset).min(WORKER_STAGE_STEP_BYTES as u64) as usize;
                let chunk = buffer.read_range(offset, step)?;
                out.write_all(&chunk).map_err(|err| err.to_string())?;
                offset += step as u64;
            }
        }
    }
    Ok(())
}

pub(in crate::owner) struct WorkerGalleryPsd {
    pub(in crate::owner) document: Option<Document>,
    pub(in crate::owner) saved_composite: Option<SavedComposite>,
    pub(in crate::owner) package_chunks: Vec<WorkerBuffer>,
    pub(in crate::owner) package_len: u64,
    pub(in crate::owner) fingerprint: DestinationFingerprint,
    pub(in crate::owner) canvas_size: [u32; 2],
    pub(in crate::owner) has_import_report: bool,
    pub(in crate::owner) has_import_notes: bool,
    pub(in crate::owner) short_summary: Option<String>,
    pub(in crate::owner) _memory_reservation: MemoryReservation,
}

#[allow(clippy::too_many_arguments)]
pub(in crate::owner) async fn decode_gallery_psd_response_async(
    output: WorkerFileOutput,
    need_document: bool,
    max_bytes: u64,
    storage_available: Option<u64>,
    memory_budget: &MemoryBudget,
    localization: &Localizer,
    cancelled: &Arc<AtomicBool>,
    yielder: TurnYielder,
) -> Result<WorkerGalleryPsd, WorkerStageError> {
    let (document, saved_composite, package_chunks, fingerprint) = decode_open_reply_inner(
        output,
        need_document,
        CancelSource::Flag(Arc::clone(cancelled)),
        yielder,
        "Image import cancelled",
    )
    .await
    .map_err(|err| {
        if cancelled.load(Ordering::Acquire) { WorkerStageError::Cancelled }
        else if err == layer_core::MEMORY_BUDGET_EXCEEDED { WorkerStageError::TooLarge }
        else { WorkerStageError::Failed(err) }
    })?;
    let canvas_size = document.composition().size;
    let has_import_report = document.import_report().is_some();
    let has_import_notes = document.has_import_notes();
    let short_summary = document
        .import_report()
        .map(|report| layer_ui::format_import_report_short_summary(report, localization));
    let document = need_document.then_some(document);
    let package_len = total_worker_buffer_len(&package_chunks)?;
    if package_len != fingerprint.bytes {
        return Err(WorkerStageError::Failed(layer_ui::import_report::PSD_ERROR_DAMAGED.into()));
    }
    check_stage_limits(package_len, max_bytes, storage_available)?;
    let _memory_reservation = memory_budget.admit_import(package_len).ok_or(WorkerStageError::TooLarge)?;
    Ok(WorkerGalleryPsd {
        document, saved_composite, package_chunks, package_len, fingerprint,
        canvas_size, has_import_report, has_import_notes, short_summary, _memory_reservation,
    })
}

pub(in crate::owner) fn encode_capy_stage_request(max_bytes: u64, storage_available: Option<u64>) -> Vec<u8> {
    let mut out = Vec::with_capacity(17);
    out.extend_from_slice(&max_bytes.to_le_bytes());
    out.push(u8::from(storage_available.is_some()));
    if let Some(avail) = storage_available {
        out.extend_from_slice(&avail.to_le_bytes());
    }
    out
}

pub(in crate::owner) fn capy_stage_file_worker_job(
    input: Vec<u8>,
    file: Box<dyn WorkerReadAt>,
) -> Result<WorkerFileOutput, String> {
    let mut slice = input.as_slice();
    let max_bytes = take_u64(&mut slice)?;
    let storage_available = (take_u8(&mut slice)? != 0).then(|| take_u64(&mut slice)).transpose()?;
    let len = file.byte_len();
    check_stage_limits(len, max_bytes, storage_available).map_err(WorkerStageError::into_worker_message)?;
    let mut magic = [0u8; 4];
    if len < 4 || file.read_exact_at(0, &mut magic).is_err() || &magic != b"PK\x03\x04" {
        return Err(layer_ui::import_report::PSD_ERROR_DAMAGED.into());
    }

    let file: Arc<dyn WorkerReadAt> = Arc::from(file);
    let backing = ImmutableBacking::new(Arc::new(WorkerReadAtByteSource(Arc::clone(&file))))
        .map_err(|_| layer_ui::import_report::PSD_ERROR_DAMAGED.to_owned())?;
    let validated = validate_capy_backing(backing, ProjectLimits::for_import(), &AtomicBool::new(false))
        .map_err(WorkerStageError::into_worker_message)?;

    let mut chunk_writer = ChunkedBufferWriter::new();
    let mut fp = FingerprintWriter::new(std::io::sink());
    let mut read_buf = vec![0u8; WORKER_STAGE_STEP_BYTES];
    let mut offset = 0u64;
    while offset < len {
        let step = (len - offset).min(read_buf.len() as u64) as usize;
        file.read_exact_at(offset, &mut read_buf[..step]).map_err(|e| e.to_string())?;
        chunk_writer.write_all(&read_buf[..step]).map_err(|e| e.to_string())?;
        fp.write_all(&read_buf[..step]).map_err(|e| e.to_string())?;
        offset += step as u64;
    }
    encode_staged_package(chunk_writer.finish(), fp.finish(), validated)
}

pub(in crate::owner) fn encode_picture_request(name: &str, policy: layer_ui::PhotoOpenPolicy) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    push_slice(&mut out, name.as_bytes())?;
    push_slice(&mut out, &serde_json::to_vec(&policy).map_err(|e| e.to_string())?)?;
    Ok(out)
}

pub(in crate::owner) fn picture_package_file_worker_job(
    input: Vec<u8>,
    file: Box<dyn WorkerReadAt>,
) -> Result<WorkerFileOutput, String> {
    let mut slice = input.as_slice();
    let name = std::str::from_utf8(take_slice(&mut slice)?).map_err(|e| e.to_string())?;
    let policy = serde_json::from_slice(take_slice(&mut slice)?).map_err(|e| e.to_string())?;
    let cancel = AtomicBool::new(false);
    let outcome = layer_ui::read_import_with_decoder(file, layer_ui::ImportIntent::Open, policy, name.into(), ProjectLimits::default(),
        layer_ui::photo_decode_limits(), &cancel, |mut input, limits, cancelled| layer_host::photo_reader::local(&mut input, limits, cancelled))?;
    let layer_ui::ImportOutcome::Editable(imported) = outcome else {
        return Err(layer_ui::import_report::PSD_ERROR_DAMAGED.into());
    };
    let canvas_size = imported.project.composition().size;
    let capture = Editor::new(imported.project).capture(1, Default::default()).map_err(|e| format!("{e:?}"))?;
    let preview = capture.artwork.paint.iter().find_map(|(_, _, paint)| paint.base.as_ref())
        .and_then(|photo| source_preview(&capture, photo.image.as_ref(), &cancel));
    let preview_thumb = preview.as_ref().map(|preview| preview_to_thumb(&preview.preview));
    let prepared = PreparedPackage::prepare(&capture, preview, &cancel)?;
    let mut package_writer = ChunkedBufferWriter::new();
    let mut fp = FingerprintWriter::new(&mut package_writer);
    prepared.write(&mut fp, &cancel)?;
    let fingerprint = fp.finish();
    let meta = ValidatedCapyMeta { canvas_size: Some(canvas_size), preview_thumb, has_import_report: false, has_import_notes: false };
    encode_staged_package(package_writer.finish(), fingerprint, meta)
}

pub(super) async fn decode_picture_open_response_async(
    output: WorkerFileOutput,
    policy: layer_ui::PhotoOpenPolicy,
    ask: bool,
    cancel: CaptureControl,
    yielder: TurnYielder,
) -> Result<Opened, String> {
    let (chunks, ..) = parse_staged_package(output)?;
    let project = open_worker_package_async(chunks, CancelSource::Control(cancel), yielder, "The file was not opened").await?;
    let imported = layer_ui::ImportedDocument::new(project, layer_ui::ImportSource::Photo);
    if ask && imported.interpretation_required(policy).is_some() {
        return Ok(Opened::Interpret(Box::new(imported), None));
    }
    Ok(Opened::Drawing(Box::new(OpenedDrawing::imported(imported, None, None))))
}

type BrushWorkerMeta = (layer_ui::brush_pack::BrushPack, Vec<layer_ui::brush_pack::BrushImportNote>, Vec<(String, layer_ui::brush_pack::BrushImportRefusal)>, Vec<String>);
type BrushWorkerReply = (BrushJobBudget, Result<BrushWorkerMeta, layer_ui::brush_pack::BrushImportRefusal>);

pub(in crate::owner) fn brush_read_file_worker_job(input: Vec<u8>, mut file: Box<dyn WorkerReadAt>) -> Result<WorkerFileOutput, String> {
    let (name, ppi, mut budget): (String, Option<f64>, BrushJobBudget) = serde_json::from_slice(&input).map_err(|e| e.to_string())?;
    let mut buffers = Vec::new();
    let result = read_brush_file(&mut file, &name, ppi, &mut budget, &AtomicBool::new(false)).map(|read| {
        let names = read.pictures.into_iter().map(|(k, v)| { buffers.push(WorkerBuffer::from_vec(v)); k }).collect();
        (read.pack, read.notes, read.skipped, names)
    });
    let meta = serde_json::to_vec::<BrushWorkerReply>(&(budget, result)).map_err(|e| e.to_string())?;
    Ok(WorkerFileOutput { meta, buffers })
}

pub(in crate::owner) async fn read_brush_file_in_worker(
    lane: &WorkerLane, file: &FileHandle, source_name: &str, document_ppi: Option<f64>,
    budget: &mut BrushJobBudget, cancelled: &AtomicBool, yielder: TurnYielder,
) -> Outcome<Result<ReadBrushes, layer_ui::brush_pack::BrushImportRefusal>> {
    let input = match serde_json::to_vec(&(source_name, document_ppi, &*budget)) { Ok(v) => v, Err(e) => return Outcome::Failed(e.to_string()) };
    let output = match lane.call_file(brush_read_file_worker_job, input, worker_input_file(file)).await {
        Outcome::Done(output) => output,
        Outcome::Cancelled => return Outcome::Cancelled,
        Outcome::Failed(error) => return Outcome::Failed(error),
    };
    if cancelled.load(Ordering::Acquire) { return Outcome::Cancelled; }
    let (next_budget, result): BrushWorkerReply = match serde_json::from_slice(&output.meta) { Ok(v) => v, Err(e) => return Outcome::Failed(e.to_string()) };
    *budget = next_budget;
    let (pack, notes, skipped, names) = match result { Ok(meta) => meta, Err(refusal) => return Outcome::Done(Err(refusal)) };
    if names.len() != output.buffers.len() { return Outcome::Failed("Mismatched brush worker picture count".into()); }
    let (mut pictures, mut copied, mut count) = (BTreeMap::new(), 0usize, 0usize);
    for (name, buffer) in names.into_iter().zip(output.buffers) {
        if copied >= layer_host::papers::BRUSH_PICTURE_STEP_BYTES || count >= layer_host::papers::BRUSH_PICTURE_STEP_COUNT { (copied, count) = (0, 0); yielder.yield_turn().await; }
        if cancelled.load(Ordering::Acquire) { return Outcome::Cancelled; }
        let bytes = match buffer.into_vec() { Ok(bytes) => bytes, Err(error) => return Outcome::Failed(error) };
        copied = copied.saturating_add(bytes.len());
        count += 1;
        pictures.insert(name, bytes);
    }
    Outcome::Done(Ok(ReadBrushes { pack, pictures, notes, skipped }))
}

pub fn fingerprint_file_worker_job(input: Vec<u8>, file: Box<dyn WorkerReadAt>) -> Result<WorkerFileOutput, String> {
    let limit = (input.len() == 8).then(|| u64::from_le_bytes(input.try_into().unwrap()));
    let to_read = limit.map_or(file.byte_len(), |max| file.byte_len().min(max));
    let mut writer = FingerprintWriter::new(io::sink());
    let mut buf = vec![0u8; WORKER_STAGE_STEP_BYTES];
    let mut offset = 0u64;
    while offset < to_read {
        let len = (to_read - offset).min(buf.len() as u64) as usize;
        file.read_exact_at(offset, &mut buf[..len]).map_err(|e| e.to_string())?;
        writer.write_all(&buf[..len]).map_err(|e| e.to_string())?;
        offset += len as u64;
    }
    Ok(WorkerFileOutput { meta: serde_json::to_vec(&writer.finish()).map_err(|e| e.to_string())?, buffers: Vec::new() })
}

pub async fn observe_file_in_worker(lane: &WorkerLane, file: &FileHandle, limit: Option<u64>) -> layer_ui::FileObservation {
    let req = limit.map_or_else(Vec::new, |max| max.to_le_bytes().to_vec());
    match lane.call_file(fingerprint_file_worker_job, req, worker_input_file(file)).await {
        Outcome::Done(output) => serde_json::from_slice::<DestinationFingerprint>(&output.meta)
            .map_or(layer_ui::FileObservation::Unreadable, layer_ui::FileObservation::Present),
        Outcome::Cancelled | Outcome::Failed(_) => layer_ui::FileObservation::Unreadable,
    }
}

pub(in crate::owner) fn encode_drawing_open_request() -> Vec<u8> {
    let limit = layer_ui::ImportSource::Master.input_bytes_limit(ProjectLimits::default(), layer_ui::photo_decode_limits());
    encode_capy_stage_request(limit, None)
}

pub(in crate::owner) async fn decode_drawing_open_response_async(
    output: WorkerFileOutput,
    yielder: TurnYielder,
) -> Result<(Document, DestinationFingerprint), String> {
    let (chunks, _, fingerprint, _) = parse_staged_package(output)?;
    let cancel = CancelSource::Control(CaptureControl::default());
    let document = open_worker_package_async(chunks, cancel, yielder, "The file was not opened").await?;
    Ok((document, fingerprint))
}

fn encode_staged_package(
    buffers: Vec<WorkerBuffer>,
    fingerprint: DestinationFingerprint,
    validated: ValidatedCapyMeta,
) -> Result<WorkerFileOutput, String> {
    let chunk_count = u32::try_from(buffers.len())
        .map_err(|_| "Package output exceeds transfer chunk limit".to_owned())?;

    let mut meta = Vec::with_capacity(64);
    meta.extend_from_slice(&chunk_count.to_le_bytes());
    meta.extend_from_slice(&fingerprint.bytes.to_le_bytes());
    push_slice(&mut meta, fingerprint.sha256.as_bytes())?;
    meta.push(u8::from(validated.canvas_size.is_some()));
    if let Some([w, h]) = validated.canvas_size {
        meta.extend_from_slice(&w.to_le_bytes());
        meta.extend_from_slice(&h.to_le_bytes());
    }
    meta.push(u8::from(validated.has_import_report));
    meta.push(u8::from(validated.has_import_notes));
    meta.push(u8::from(validated.preview_thumb.is_some()));
    if let Some(thumb) = validated.preview_thumb {
        meta.extend_from_slice(&thumb.width.to_le_bytes());
        meta.extend_from_slice(&thumb.height.to_le_bytes());
        push_slice(&mut meta, &thumb.rgba)?;
    }
    Ok(WorkerFileOutput { meta, buffers })
}

fn parse_staged_package(
    output: WorkerFileOutput,
) -> Result<(Vec<WorkerBuffer>, u64, DestinationFingerprint, ValidatedCapyMeta), String> {
    let mut s = output.meta.as_slice();
    let chunk_count = take_u32(&mut s)? as usize;
    let bytes = take_u64(&mut s)?;
    let sha256 = std::str::from_utf8(take_slice(&mut s)?).map_err(|e| e.to_string())?.to_owned();
    let canvas_size = if take_u8(&mut s)? != 0 { Some([take_u32(&mut s)?, take_u32(&mut s)?]) } else { None };
    let has_import_report = take_u8(&mut s)? != 0;
    let has_import_notes = take_u8(&mut s)? != 0;
    let preview_thumb = if take_u8(&mut s)? != 0 {
        Some(GalleryDecodedThumb { width: take_u32(&mut s)?, height: take_u32(&mut s)?, rgba: take_slice(&mut s)?.to_vec() })
    } else {
        None
    };
    let mut buffer_iter = output.buffers.into_iter();
    let chunks = take_buffers(&mut buffer_iter, chunk_count)?;
    let len = total_worker_buffer_len(&chunks).map_err(WorkerStageError::into_worker_message)?;
    if len != bytes {
        return Err(layer_ui::import_report::PSD_ERROR_DAMAGED.into());
    }
    let meta = ValidatedCapyMeta { canvas_size, preview_thumb, has_import_report, has_import_notes };
    Ok((chunks, len, DestinationFingerprint { bytes, sha256 }, meta))
}

pub(in crate::owner) struct WorkerStagedCapy {
    pub(in crate::owner) chunks: Vec<WorkerBuffer>,
    pub(in crate::owner) len: u64,
    pub(in crate::owner) fingerprint: DestinationFingerprint,
    pub(in crate::owner) meta: ValidatedCapyMeta,
    pub(in crate::owner) _memory_reservation: MemoryReservation,
}

#[allow(clippy::too_many_arguments)]
pub(in crate::owner) async fn decode_capy_stage_response_async(
    output: WorkerFileOutput,
    max_bytes: u64,
    storage_available: Option<u64>,
    memory_budget: &MemoryBudget,
    pre_reserved: Option<MemoryReservation>,
    cancelled: &AtomicBool,
    yielder: TurnYielder,
) -> Result<WorkerStagedCapy, WorkerStageError> {
    if cancelled.load(Ordering::Acquire) { return Err(WorkerStageError::Cancelled); }
    let (chunks, len, fingerprint, meta) = parse_staged_package(output).map_err(WorkerStageError::Failed)?;
    check_stage_limits(len, max_bytes, storage_available)?;
    let _memory_reservation = match pre_reserved {
        Some(reservation) if reservation.reserved_bytes() >= len => reservation,
        other => {
            drop(other);
            memory_budget.admit_import(len).ok_or(WorkerStageError::TooLarge)?
        }
    };
    yielder.yield_turn().await;
    if cancelled.load(Ordering::Acquire) { return Err(WorkerStageError::Cancelled); }
    Ok(WorkerStagedCapy { chunks, len, fingerprint, meta, _memory_reservation })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::owner::requests::clipboard::{ImageSource, Imported, read_images_async};
    use ctk_runtime::platform::{
        LoopHost, Outcome, ThreadLoopHost, WorkerByteSource, WorkerFileDone, WorkerFileJob,
        WorkerJob, WorkerRunner,
    };
    use ctk_runtime::services::{PlatformFile, ReadSeek};
    use layer_render_wgpu::snapshot::CaptureControl;
    use psd_format::{BlendMode, LayerSpec, PixelData, PsdBuilder, TaggedBlock};
    use std::collections::BTreeSet;
    use std::future::Future;
    use std::io::Cursor;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll, Waker};

    struct BytesFile {
        name: String,
        bytes: Vec<u8>,
        read_calls: Arc<AtomicUsize>,
    }

    impl BytesFile {
        fn new(name: impl Into<String>, bytes: Vec<u8>) -> (Self, Arc<AtomicUsize>) {
            let read_calls = Arc::new(AtomicUsize::new(0));
            (
                Self {
                    name: name.into(),
                    bytes,
                    read_calls: Arc::clone(&read_calls),
                },
                read_calls,
            )
        }
    }

    impl PlatformFile for BytesFile {
        fn name(&self) -> &str { &self.name }
        fn uri(&self) -> &str { &self.name }
        fn local_path(&self) -> Option<&std::path::Path> { None }
        fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> {
            self.read_calls.fetch_add(1, Ordering::Relaxed);
            Ok(Box::new(Cursor::new(self.bytes.clone())))
        }
        fn read_prefix(
            &self,
            max_bytes: usize,
            done: ctk_runtime::services::Completion<Vec<u8>>,
        ) {
            let take = max_bytes.min(self.bytes.len());
            done(Ok(self.bytes[..take].to_vec()));
        }
        fn write(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> {
            Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "read-only"))
        }
    }

    fn sample_psd(with_composite: bool) -> Vec<u8> {
        let mut builder = PsdBuilder::new(8, 8);
        let mut layer = LayerSpec::new(
            "FX",
            0,
            0,
            8,
            8,
            PixelData::Rgba8([200, 40, 40, 255].repeat(64)),
        );
        layer.blend_mode = BlendMode::Dissolve;
        layer.extra_blocks.push(TaggedBlock::knockout(1));
        builder.push_layer(layer);
        if with_composite {
            builder.composite(PixelData::Rgba8([10, 200, 180, 255].repeat(64)));
        }
        builder.to_bytes().unwrap()
    }

    fn multi_tile_psd() -> Vec<u8> {
        let (w, h) = (512u32, 512u32);
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                pixels.push(((x.wrapping_mul(37) ^ y.wrapping_mul(17)) & 0xff) as u8);
                pixels.push(((x.wrapping_mul(13) + y.wrapping_mul(53)) & 0xff) as u8);
                pixels.push(((x ^ y.wrapping_mul(29)) & 0xff) as u8);
                pixels.push(255);
            }
        }
        let mut builder = PsdBuilder::new(w, h);
        builder.push_layer(LayerSpec::new("Paint", 0, 0, w, h, PixelData::Rgba8(pixels.clone())));
        builder.composite(PixelData::Rgba8(pixels));
        builder.to_bytes().unwrap()
    }

    #[test]
    fn psd_open_worker_job_round_trips_document_report_notes_and_saved_composite() {
        let (file, read_calls) = BytesFile::new("Poster.psd", sample_psd(true));
        let handle = FileHandle::new(file);
        assert!(pollster::block_on(is_psd_file_async(&handle, None)).unwrap());
        assert_eq!(read_calls.load(Ordering::Relaxed), 0);
        let req = encode_open_request("Poster.psd").unwrap();
        let lane = ThreadLoopHost::default().worker_lane("test-psd-open").unwrap();
        let out = match pollster::block_on(lane.call_file(
            psd_open_file_worker_job,
            req,
            worker_input_file(&handle),
        )) {
            Outcome::Done(output) => output,
            Outcome::Cancelled => panic!("unexpected cancel"),
            Outcome::Failed(err) => panic!("worker open failed: {err}"),
        };
        assert_eq!(read_calls.load(Ordering::Relaxed), 1);
        let opened = pollster::block_on(decode_open_response_async(
            out,
            "Poster.psd".into(),
            CaptureControl::default(),
            TurnYielder::immediate(),
        ))
        .unwrap();
        let report = opened.project.import_report().expect("import report preserved");
        assert_eq!(report.source_name, "Poster.psd");
        assert!(opened.project.has_import_notes());
        let composite = opened.psd.unwrap().saved_composite.expect("saved composite preserved");
        assert_eq!(composite.image.extent, [8, 8]);
        assert_eq!(composite.image.tiles.len(), 1);
        let mut row = vec![0u8; composite.image.row_bytes()];
        composite.image.rows().read(0, &mut row).unwrap();
        assert_eq!(&row[..4], &[10, 200, 180, 255]);
    }

    #[test]
    fn psd_open_worker_job_writes_the_saved_composite_as_a_preview_the_native_size() {
        let package_preview = |psd: Vec<u8>| {
            let (file, _) = BytesFile::new("Wide.psd", psd);
            let lane = ThreadLoopHost::default().worker_lane("test-psd-preview").unwrap();
            let Outcome::Done(out) = pollster::block_on(lane.call_file(
                psd_open_file_worker_job,
                encode_open_request("Wide.psd").unwrap(),
                worker_input_file(&FileHandle::new(file)),
            )) else { panic!("worker open failed") };
            let chunks = u32::from_le_bytes(out.meta[..4].try_into().unwrap()) as usize;
            let package: Vec<u8> = out.buffers[..chunks].iter().flat_map(|chunk| chunk.as_slice().unwrap().to_vec()).collect();
            let backing = ImmutableBacking::new(Arc::new(Arc::from(package))).unwrap();
            layer_core::package::codec::read_summary(&backing, Default::default(), &AtomicBool::new(false)).unwrap().preview
        };
        let (width, height) = (1024u32, 256u32);
        let wide = |with_composite: bool| {
            let mut builder = PsdBuilder::new(width, height);
            builder.push_layer(LayerSpec::new("Paint", 0, 0, width, height, PixelData::Rgba8([200, 40, 40, 255].repeat((width * height) as usize))));
            if with_composite {
                builder.composite(PixelData::Rgba8([10, 200, 180, 255].repeat((width * height) as usize)));
            }
            builder.to_bytes().unwrap()
        };
        let preview = package_preview(wide(true)).expect("the saved composite becomes the preview");
        let bound = layer_core::package::preview::MAX_PREVIEW_DIMENSION;
        assert_eq!(preview.size(), [bound, bound * height / width]);
        assert_eq!(&preview.pixels()[..4], &[10, 200, 180, 255]);
        assert!(package_preview(wide(false)).is_none());
    }

    #[test]
    fn psd_place_worker_job_round_trips_composite_preserves_dotted_name_and_cancels() {
        let lane = ThreadLoopHost::default().worker_lane("test-psd-place").unwrap();
        let (file, read_calls) = BytesFile::new("cover.final.psd", sample_psd(true));
        let handle = FileHandle::new(file);
        let batch = layer_ui::ImageImportBatch::new(
            Default::default(),
            RgbSpace::Srgb,
            layer_ui::photo_decode_limits(),
        );
        let imported = pollster::block_on(read_images_async(
            batch,
            vec![ImageSource::File(handle)],
            Some(lane.clone()),
            false,
            Localizer::shared(layer_ui::UiLanguage::English),
            CaptureControl::default(),
            TurnYielder::immediate(),
        ))
        .unwrap();
        assert_eq!(read_calls.load(Ordering::Relaxed), 1);
        let Imported::Ready(prepared) = imported else {
            panic!("expected ready image");
        };
        assert_eq!(prepared.len(), 1);
        assert_eq!(prepared[0].0, "cover.final");

        let (no_comp_file, _) = BytesFile::new("no-comp.psd", sample_psd(false));
        let no_comp_handle = FileHandle::new(no_comp_file);
        match pollster::block_on(lane.call_file(
            psd_place_file_worker_job,
            Vec::new(),
            worker_input_file(&no_comp_handle),
        )) {
            Outcome::Failed(err) => assert_eq!(err, layer_ui::PSD_ERROR_PLACE_NO_IMAGE),
            other => panic!("expected missing composite error, got {other:?}"),
        }

        struct CancelRunner;
        impl WorkerRunner for CancelRunner {
            fn submit(&self, _: WorkerJob, _: Vec<u8>, done: Box<dyn FnOnce(Outcome<Vec<u8>>) + Send>) {
                done(Outcome::Cancelled);
            }
            fn submit_file(
                &self,
                _: WorkerFileJob,
                _: Vec<u8>,
                _: WorkerInputFile,
                done: WorkerFileDone,
            ) {
                done(Outcome::Cancelled);
            }
        }
        let (cancel_file, cancel_reads) = BytesFile::new("cancel.psd", sample_psd(true));
        let cancel_handle = FileHandle::new(cancel_file);
        let batch = layer_ui::ImageImportBatch::new(
            Default::default(),
            RgbSpace::Srgb,
            layer_ui::photo_decode_limits(),
        );
        let err = match pollster::block_on(read_images_async(
            batch,
            vec![ImageSource::File(cancel_handle)],
            Some(Arc::new(CancelRunner)),
            false,
            Localizer::shared(layer_ui::UiLanguage::English),
            CaptureControl::default(),
            TurnYielder::immediate(),
        )) {
            Ok(_) => panic!("expected cancellation"),
            Err(err) => err,
        };
        assert_eq!(err, "Image import cancelled");
        assert_eq!(cancel_reads.load(Ordering::Relaxed), 0);
    }

    pub(in super::super) struct DroppedFile {
        name: String,
        bytes: Vec<u8>,
        caller: std::thread::ThreadId,
        whole_reads_on_caller: Arc<AtomicUsize>,
    }
    impl DroppedFile {
        pub(in super::super) fn new(name: impl Into<String>, bytes: Vec<u8>) -> (Self, Arc<AtomicUsize>) {
            let reads = Arc::new(AtomicUsize::new(0));
            (Self { name: name.into(), bytes, caller: std::thread::current().id(), whole_reads_on_caller: Arc::clone(&reads) }, reads)
        }
    }
    impl PlatformFile for DroppedFile {
        fn name(&self) -> &str { &self.name }
        fn uri(&self) -> &str { &self.name }
        fn local_path(&self) -> Option<&std::path::Path> { None }
        fn byte_len(&self) -> Option<u64> { Some(self.bytes.len() as u64) }
        fn read(&self) -> io::Result<Box<dyn ReadSeek>> {
            if std::thread::current().id() == self.caller {
                self.whole_reads_on_caller.fetch_add(1, Ordering::Relaxed);
            }
            Ok(Box::new(Cursor::new(self.bytes.clone())))
        }
        fn read_prefix(&self, max_bytes: usize, done: ctk_runtime::services::Completion<Vec<u8>>) {
            done(Ok(self.bytes[..max_bytes.min(self.bytes.len())].to_vec()));
        }
        fn ensure_readable(&self, done: ctk_runtime::services::Completion<()>) {
            self.whole_reads_on_caller.fetch_add(1, Ordering::Relaxed);
            done(Ok(()));
        }
        fn write(&self) -> io::Result<Box<dyn io::Write + Send>> {
            Err(io::Error::new(io::ErrorKind::Unsupported, "read-only"))
        }
    }

    #[test]
    fn a_renamed_brush_zip_is_recognised_off_the_calling_lane_and_its_drop_is_abandoned_when_an_open_cancel_stops_the_check() {
        use layer_core::package::archive::{InputMember, crc32, write_archive};
        let (thumbnail, archive) = (vec![0u8; 9000], b"bplist00".to_vec());
        let (mut thumbnail_reader, mut archive_reader) = (thumbnail.as_slice(), archive.as_slice());
        let mut members = [
            InputMember { name: "QuickLook/Thumbnail.png", length: thumbnail.len() as u64, crc32: crc32(&thumbnail), input: &mut thumbnail_reader },
            InputMember { name: "Brush.archive", length: archive.len() as u64, crc32: crc32(&archive), input: &mut archive_reader },
        ];
        let mut bytes = Vec::new();
        write_archive(&mut bytes, &mut members, 1 << 20).unwrap();
        let (dropped, whole_reads_on_caller) = DroppedFile::new("stamp.bin", bytes);
        let file = FileHandle::new(dropped);
        let lane = ThreadLoopHost::default().worker_lane("test-brush-zip-probe").unwrap();
        let (class, _) = pollster::block_on(classify_file(&file, Some(&lane))).unwrap();
        assert_eq!(class, PrefixClass::BrushArchive);
        assert_eq!(whole_reads_on_caller.load(Ordering::Relaxed), 0);

        #[derive(Default)]
        struct QueuedLane(Mutex<Vec<WorkerFileDone>>);
        impl WorkerRunner for QueuedLane {
            fn submit(&self, _: WorkerJob, _: Vec<u8>, done: Box<dyn FnOnce(Outcome<Vec<u8>>) + Send>) {
                done(Outcome::Failed("unused".into()));
            }
            fn submit_file(&self, _: WorkerFileJob, _: Vec<u8>, _: WorkerInputFile, done: WorkerFileDone) {
                self.0.lock().unwrap().push(done);
            }
            fn cancel(&self) {
                for done in std::mem::take(&mut *self.0.lock().unwrap()) {
                    done(Outcome::Cancelled);
                }
            }
        }
        let lane: WorkerLane = Arc::new(QueuedLane::default());
        let mut opening = std::pin::pin!(lane.call_file(zip_probe_file_worker_job, Vec::new(), worker_input_file(&file)));
        let mut dropped = std::pin::pin!(classify_files(vec![file], Some(&lane)));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(opening.as_mut().poll(&mut cx).is_pending());
        assert!(dropped.as_mut().poll(&mut cx).is_pending());
        lane.cancel();
        assert!(matches!(opening.as_mut().poll(&mut cx), Poll::Ready(Outcome::Cancelled)));
        let Poll::Ready(dropped) = dropped.as_mut().poll(&mut cx) else { panic!("the drop is still waiting") };
        assert_eq!(dropped.map(|files| files.into_iter().map(|(_, class, kind)| (class, kind)).collect::<Vec<_>>()), None);
    }

    #[test]
    fn a_renamed_procreate_drawing_drop_is_a_layered_drawing_with_or_without_a_worker() {
        let worker = ThreadLoopHost::default().worker_lane("test-zip-probe").unwrap();
        for lane in [None, Some(&worker)] {
            let (file, _) = BytesFile::new("frame.bin", layer_psd::procreate::test_support::test_procreate_sample());
            let classified = pollster::block_on(classify_file(&FileHandle::new(file), lane));
            assert_eq!(classified, Some((PrefixClass::LayeredDrawing, layer_ui::GalleryImportFileKind::Psd)), "worker {}", lane.is_some());
        }
    }

    struct CountedPipe(Cursor<Vec<u8>>, Arc<AtomicUsize>);
    impl Read for CountedPipe {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.0.read(buf)?;
            self.1.fetch_add(n, Ordering::Relaxed);
            Ok(n)
        }
    }
    impl Seek for CountedPipe {
        fn seek(&mut self, _: SeekFrom) -> io::Result<u64> { Err(io::ErrorKind::Unsupported.into()) }
    }

    #[test]
    fn a_dropped_pipe_is_not_read_through_for_its_zip_check() {
        struct ProviderPipe(Vec<u8>, Arc<Mutex<Vec<Arc<AtomicUsize>>>>);
        impl PlatformFile for ProviderPipe {
            fn name(&self) -> &str { "frame.bin" }
            fn uri(&self) -> &str { "content://provider/frame" }
            fn local_path(&self) -> Option<&std::path::Path> { None }
            fn read(&self) -> io::Result<Box<dyn ReadSeek>> {
                let read = Arc::new(AtomicUsize::new(0));
                self.1.lock().unwrap().push(Arc::clone(&read));
                Ok(Box::new(CountedPipe(Cursor::new(self.0.clone()), read)))
            }
            fn write(&self) -> io::Result<Box<dyn io::Write + Send>> { Err(io::ErrorKind::Unsupported.into()) }
        }
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let mut source = layer_psd::procreate::test_support::test_procreate_sample();
        source.resize(4 * 8192, 0);
        let opens = Arc::new(Mutex::new(Vec::new()));
        pollster::block_on(classify_file(&FileHandle::new(ProviderPipe(source, Arc::clone(&opens))), None)).unwrap();
        let read: Vec<usize> = opens.lock().unwrap().iter().map(|read| read.load(Ordering::Relaxed)).collect();
        assert_eq!(read[1..], [0]);
    }

    #[test]
    fn a_pipe_copied_for_its_zip_check_stops_one_byte_past_its_limit() {
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let prefix = b"PK\x03\x04";
        let limit = 64 * 1024;
        let consumed = Arc::new(AtomicUsize::new(0));
        let pipe = CountedPipe(Cursor::new(vec![7; 2 * limit as usize]), Arc::clone(&consumed));
        let spooled = spool_pipe(prefix, Box::new(pipe), limit, layer_core::package::storage_budget::storage_facts_for_path, &AtomicBool::new(false));
        assert!(matches!(spooled, Err(layer_core::package::spool::SpoolError::LimitExceeded)));
        assert_eq!(consumed.load(Ordering::Relaxed) as u64, limit + 1 - prefix.len() as u64);
    }

    #[test]
    fn web_open_worker_input_keeps_platform_blob_alive_after_caller_drops_handle() {
        struct BlobRegistryFile {
            id: u64,
            registry: Arc<Mutex<BTreeSet<u64>>>,
        }
        impl Drop for BlobRegistryFile {
            fn drop(&mut self) {
                self.registry.lock().unwrap().remove(&self.id);
            }
        }
        impl PlatformFile for BlobRegistryFile {
            fn name(&self) -> &str { "web.psd" }
            fn uri(&self) -> &str { "web-file:1/web.psd" }
            fn local_path(&self) -> Option<&std::path::Path> { None }
            fn read(&self) -> io::Result<Box<dyn ReadSeek>> {
                Err(io::Error::new(io::ErrorKind::Unsupported, "worker-only"))
            }
            fn write(&self) -> io::Result<Box<dyn io::Write + Send>> {
                Err(io::Error::new(io::ErrorKind::Unsupported, "read-only"))
            }
            fn worker_blob_id(&self) -> Option<u64> {
                Some(self.id)
            }
        }
        struct RegistryCheckingRunner {
            registry: Arc<Mutex<BTreeSet<u64>>>,
        }
        impl WorkerRunner for RegistryCheckingRunner {
            fn submit(&self, _: WorkerJob, _: Vec<u8>, done: Box<dyn FnOnce(Outcome<Vec<u8>>) + Send>) {
                done(Outcome::Failed("unused".into()));
            }
            fn submit_file(
                &self,
                _: WorkerFileJob,
                _: Vec<u8>,
                file: WorkerInputFile,
                done: WorkerFileDone,
            ) {
                match file {
                    WorkerInputFile::PlatformBlob(blob) => {
                        let present = self.registry.lock().unwrap().contains(&blob.id());
                        if present {
                            done(Outcome::Done(WorkerFileOutput {
                                meta: vec![1],
                                buffers: Vec::new(),
                            }));
                        } else {
                            done(Outcome::Failed(
                                "The selected file is no longer available".into(),
                            ));
                        }
                    }
                    WorkerInputFile::Reader(_) => {
                        done(Outcome::Failed("expected platform blob".into()));
                    }
                }
            }
        }

        let registry = Arc::new(Mutex::new(BTreeSet::from([42u64])));
        let handle = FileHandle::new(BlobRegistryFile {
            id: 42,
            registry: Arc::clone(&registry),
        });
        let input_file = worker_input_file(&handle);
        drop(handle);
        assert!(
            registry.lock().unwrap().contains(&42),
            "WorkerInputFile must retain the FileHandle after the caller drops its handle"
        );
        let runner: Arc<dyn WorkerRunner> = Arc::new(RegistryCheckingRunner {
            registry: Arc::clone(&registry),
        });
        let outcome = pollster::block_on(runner.call_file(
            psd_open_file_worker_job,
            Vec::new(),
            input_file,
        ));
        assert!(matches!(outcome, Outcome::Done(_)));
        assert!(
            !registry.lock().unwrap().contains(&42),
            "blob entry must be released once submission completes and WorkerInputFile drops"
        );
    }

    #[test]
    fn worker_decode_hands_over_composite_tiles_and_package_without_full_buffer_copies() {
        struct SpyBuffer {
            bytes: Vec<u8>,
            bytes_read: Arc<AtomicUsize>,
        }
        impl WorkerByteSource for SpyBuffer {
            fn byte_len(&self) -> u64 {
                self.bytes.len() as u64
            }
            fn read_range(&self, offset: u64, len: usize) -> Result<Arc<[u8]>, String> {
                let start = offset as usize;
                self.bytes_read.fetch_add(len, Ordering::Relaxed);
                Ok(Arc::from(&self.bytes[start..start + len]))
            }
        }

        let wrap_external = |buffers: Vec<WorkerBuffer>| -> (Vec<WorkerBuffer>, Arc<AtomicUsize>, usize) {
            let bytes_read = Arc::new(AtomicUsize::new(0));
            let mut total = 0usize;
            let wrapped = buffers
                .into_iter()
                .map(|buf| {
                    let bytes = buf.as_slice().unwrap().to_vec();
                    total += bytes.len();
                    WorkerBuffer::from_external(Arc::new(SpyBuffer {
                        bytes,
                        bytes_read: Arc::clone(&bytes_read),
                    }))
                })
                .collect();
            (wrapped, bytes_read, total)
        };

        let lane = ThreadLoopHost::default().worker_lane("test-psd-zero-copy").unwrap();
        let (place_file, _) = BytesFile::new("big.psd", multi_tile_psd());
        let place_handle = FileHandle::new(place_file);
        let Outcome::Done(place_out) = pollster::block_on(lane.call_file(
            psd_place_file_worker_job,
            Vec::new(),
            worker_input_file(&place_handle),
        )) else {
            panic!("expected place output");
        };
        let (place_buffers, place_read, place_total) = wrap_external(place_out.buffers);
        assert!(place_total > 100_000, "fixture should carry substantial compressed tile data");
        let place_composite = pollster::block_on(decode_place_response_async(
            WorkerFileOutput {
                meta: place_out.meta,
                buffers: place_buffers,
            },
            &CaptureControl::default(),
            TurnYielder::immediate(),
        ))
        .unwrap();
        assert_eq!(
            place_read.load(Ordering::Relaxed),
            0,
            "decoding placed composite must hand over tiles lazily without per-tile copies"
        );
        let mut row = vec![0u8; place_composite.image.row_bytes()];
        place_composite.image.rows().read(0, &mut row).unwrap();
        assert_eq!(&row[..4], &[0, 0, 0, 255]);
        assert!(place_read.load(Ordering::Relaxed) > 0);

        let (open_file, _) = BytesFile::new("big.psd", multi_tile_psd());
        let open_handle = FileHandle::new(open_file);
        let req = encode_open_request("big.psd").unwrap();
        let Outcome::Done(open_out) = pollster::block_on(lane.call_file(
            psd_open_file_worker_job,
            req,
            worker_input_file(&open_handle),
        )) else {
            panic!("expected open output");
        };
        let mut meta_peek = open_out.meta.as_slice();
        let pkg_chunks = take_u32(&mut meta_peek).unwrap() as usize;
        let mut open_iter = open_out.buffers.into_iter();
        let pkg_raw = take_buffers(&mut open_iter, pkg_chunks).unwrap();
        let comp_raw: Vec<_> = open_iter.collect();
        let (pkg_wrapped, pkg_read, pkg_total) = wrap_external(pkg_raw);
        let (comp_wrapped, comp_read, comp_total) = wrap_external(comp_raw);
        assert!(pkg_total > 100_000);
        assert!(comp_total > 100_000);
        let mut all_wrapped = pkg_wrapped;
        all_wrapped.extend(comp_wrapped);

        let opened = pollster::block_on(decode_open_response_async(
            WorkerFileOutput {
                meta: open_out.meta,
                buffers: all_wrapped,
            },
            "big.psd".into(),
            CaptureControl::default(),
            TurnYielder::immediate(),
        ))
        .unwrap();
        assert_eq!(
            comp_read.load(Ordering::Relaxed),
            0,
            "saved composite tiles must not be copied during worker open decode"
        );
        assert!(
            pkg_read.load(Ordering::Relaxed) < pkg_total / 4,
            "opening package must read metadata only without copying full package ({} of {} bytes read)",
            pkg_read.load(Ordering::Relaxed),
            pkg_total
        );
        let paint = opened.project.artwork.paint.iter().next().unwrap().2;
        let raster = paint.raster.wait_data().unwrap();
        let first_tile = raster.tiles.values().next().unwrap().wait_backing().unwrap();
        assert!(!first_tile.decode_on_worker().unwrap().is_empty());
    }

    #[test]
    fn decode_open_response_async_yields_across_steps_and_honors_mid_open_cancel() {
        let lane = ThreadLoopHost::default().worker_lane("test-psd-cancel-steps").unwrap();
        let (file, _) = BytesFile::new("big.psd", multi_tile_psd());
        let handle = FileHandle::new(file);
        let req = encode_open_request("big.psd").unwrap();
        let Outcome::Done(out) = pollster::block_on(lane.call_file(
            psd_open_file_worker_job,
            req,
            worker_input_file(&handle),
        )) else {
            panic!("expected open output");
        };
        let cancel = CaptureControl::default();
        let mut fut = std::pin::pin!(decode_open_response_async(
            out,
            "big.psd".into(),
            cancel.clone(),
            TurnYielder::immediate(),
        ));
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        assert!(
            matches!(fut.as_mut().poll(&mut cx), Poll::Pending),
            "package open must yield between steps so Cancel and UI input can run"
        );
        cancel.cancel();
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(Err(err)) => assert_eq!(err, "The file was not opened"),
            Poll::Ready(Ok(_)) => panic!("cancelled open must not complete"),
            Poll::Pending => panic!("cancelled open should stop on the next step"),
        }
    }

    #[test]
    fn psd_open_worker_rejects_oversized_header_without_reading_bulk_pixels() {
        let mut fake = vec![0u8; 4 * 1024 * 1024];
        fake[0..4].copy_from_slice(b"8BPS");
        fake[4..6].copy_from_slice(&2u16.to_be_bytes());
        fake[12..14].copy_from_slice(&4u16.to_be_bytes());
        let oversized = layer_core::MAX_EXTENT + 1;
        fake[14..18].copy_from_slice(&oversized.to_be_bytes());
        fake[18..22].copy_from_slice(&oversized.to_be_bytes());
        fake[22..24].copy_from_slice(&8u16.to_be_bytes());
        fake[24..26].copy_from_slice(&3u16.to_be_bytes());

        struct CountingReader {
            data: Vec<u8>,
            pos: u64,
            bytes_read: Arc<AtomicUsize>,
        }
        impl Read for CountingReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let start = usize::try_from(self.pos).unwrap_or(self.data.len()).min(self.data.len());
                let avail = (self.data.len() - start).min(buf.len());
                buf[..avail].copy_from_slice(&self.data[start..start + avail]);
                self.pos += avail as u64;
                self.bytes_read.fetch_add(avail, Ordering::Relaxed);
                Ok(avail)
            }
        }
        impl Seek for CountingReader {
            fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
                let next = match pos {
                    SeekFrom::Start(offset) => Some(offset),
                    SeekFrom::End(delta) => (self.data.len() as u64).checked_add_signed(delta),
                    SeekFrom::Current(delta) => self.pos.checked_add_signed(delta),
                }
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid seek"))?;
                self.pos = next;
                Ok(next)
            }
        }
        struct CountingFile {
            data: Vec<u8>,
            bytes_read: Arc<AtomicUsize>,
        }
        impl PlatformFile for CountingFile {
            fn name(&self) -> &str { "huge.psb" }
            fn uri(&self) -> &str { "huge.psb" }
            fn local_path(&self) -> Option<&std::path::Path> { None }
            fn read(&self) -> io::Result<Box<dyn ReadSeek>> {
                Ok(Box::new(CountingReader {
                    data: self.data.clone(),
                    pos: 0,
                    bytes_read: Arc::clone(&self.bytes_read),
                }))
            }
            fn read_prefix(
                &self,
                max_bytes: usize,
                done: ctk_runtime::services::Completion<Vec<u8>>,
            ) {
                done(Ok(self.data[..max_bytes.min(self.data.len())].to_vec()));
            }
            fn write(&self) -> io::Result<Box<dyn std::io::Write + Send>> {
                Err(io::Error::new(io::ErrorKind::Unsupported, "read-only"))
            }
        }

        let bytes_read = Arc::new(AtomicUsize::new(0));
        let handle = FileHandle::new(CountingFile {
            data: fake,
            bytes_read: Arc::clone(&bytes_read),
        });
        let lane = ThreadLoopHost::default().worker_lane("test-psd-huge").unwrap();
        let req = encode_open_request("huge.psb").unwrap();
        let outcome = pollster::block_on(lane.call_file(
            psd_open_file_worker_job,
            req,
            worker_input_file(&handle),
        ));
        assert!(matches!(outcome, Outcome::Failed(_)));
        assert!(
            bytes_read.load(Ordering::Relaxed) < 64 * 1024,
            "preflight should stop after header/resources without reading the 4 MiB body, read {}",
            bytes_read.load(Ordering::Relaxed)
        );
    }

    #[test]
    fn clip_studio_and_procreate_open_and_place_worker_jobs_route_by_signature() {
        let lane = ThreadLoopHost::default().worker_lane("test-layered-open").unwrap();
        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let open = |name: &str, bytes: Vec<u8>, lane: Option<WorkerLane>| {
            let (file, _) = BytesFile::new(name, bytes);
            pollster::block_on(crate::owner::requests::open_file_async(FileHandle::new(file), layer_host::photo_reader::local_layers,
                layer_ui::PhotoOpenPolicy::default(), &loc, CaptureControl::default(), false, lane, false, TurnYielder::immediate(), None)).err()
        };
        let (sut_file, _) = BytesFile::new("real.sut", b"SQLite format 3\0".to_vec());
        assert!(!pollster::block_on(is_psd_file_async(&FileHandle::new(sut_file), Some(&lane))).unwrap());
        let zip = layer_psd::procreate::test_support::stored_zip;
        for (name, bytes) in [
            ("misnamed.procreate", zip(&[("mimetype".into(), layer_core::package::archive::MIMETYPE.to_vec())])),
            ("Painting.kra", zip(&[("mimetype".into(), b"application/x-krita".to_vec()), ("maindoc.xml".into(), b"<DOC/>".to_vec())])),
            ("Notes.zip", zip(&[("notes.txt".into(), b"hello".to_vec())])),
        ] {
            let (file, _) = BytesFile::new(name, bytes.clone());
            assert!(!pollster::block_on(is_psd_file_async(&FileHandle::new(file), Some(&lane))).unwrap(), "{name}");
            let refusal = open(name, bytes.clone(), Some(lane.clone())).expect("refused");
            assert_ne!(refusal, layer_ui::encode_psd_import_error(&layer_psd::PsdImportError::NotPsd, false), "{name}");
            assert_eq!(Some(refusal), open(name, bytes, None), "{name}");
        }

        for (bytes, name, place_name) in [
            (layer_psd::clip::test_clip_sample(), "Comic.clip", "panel.clip"),
            (layer_psd::procreate::test_support::test_procreate_sample(), "Sketch.procreate", "panel.procreate"),
        ] {
            let (file, _) = BytesFile::new("misnamed.sut", bytes.clone());
            let handle = FileHandle::new(file);
            assert!(pollster::block_on(is_psd_file_async(&handle, Some(&lane))).unwrap(), "{name}");

            let req = encode_open_request(name).unwrap();
            let out = match pollster::block_on(lane.call_file(
                psd_open_file_worker_job,
                req,
                worker_input_file(&handle),
            )) {
                Outcome::Done(output) => output,
                other => panic!("expected {name} worker open success, got {other:?}"),
            };
            let opened = pollster::block_on(decode_open_response_async(
                out,
                name.into(),
                CaptureControl::default(),
                TurnYielder::immediate(),
            ))
            .unwrap();
            assert_eq!(opened.project.composition().size, [16, 16]);
            let report = opened.project.import_report().expect("report preserved");
            assert_eq!(report.source_name, name);
            assert!(opened.project.has_import_notes(), "{name}");
            let composite = opened.psd.unwrap().saved_composite.expect("preview preserved");
            assert_eq!(composite.image.extent, [16, 16]);

            let (place_file, _) = BytesFile::new(place_name, bytes);
            let place_handle = FileHandle::new(place_file);
            let batch = layer_ui::ImageImportBatch::new(
                Default::default(),
                RgbSpace::Srgb,
                layer_ui::photo_decode_limits(),
            );
            let placed = pollster::block_on(read_images_async(
                batch,
                vec![ImageSource::File(place_handle)],
                Some(lane.clone()),
                false,
                Localizer::shared(layer_ui::UiLanguage::English),
                CaptureControl::default(),
                TurnYielder::immediate(),
            ))
            .unwrap();
            let Imported::Ready(prepared) = placed else {
                panic!("expected ready placed {name} preview");
            };
            assert_eq!(prepared.len(), 1);
            assert_eq!(prepared[0].0, "panel");
            assert_eq!(prepared[0].1.extent, [16, 16]);
        }
    }

    #[test]
    fn web_open_and_place_refuse_psd_and_clip_when_worker_unavailable() {
        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let expected = loc.text(layer_ui::MessageId::DOCUMENTS_IMPORT_ERROR_WORKER_UNAVAILABLE).to_string();

        for (name, bytes) in [
            ("Poster.psd", sample_psd(true)),
            ("Comic.clip", layer_psd::clip::test_clip_sample()),
            ("Sketch.procreate", layer_psd::procreate::test_support::test_procreate_sample()),
        ] {
            let (open_file, open_reads) = BytesFile::new(name, bytes.clone());
            let open_err = match pollster::block_on(crate::owner::requests::open_file_async(
                FileHandle::new(open_file),
                layer_host::photo_reader::local_layers,
                layer_ui::PhotoOpenPolicy::default(),
                &loc,
                CaptureControl::default(),
                false,
                None,
                true,
                TurnYielder::immediate(),
                None,
            )) {
                Err(err) => err,
                Ok(_) => panic!("{name}: expected worker-unavailable refusal on Web Open"),
            };
            assert_eq!(open_err, expected);
            assert_eq!(open_reads.load(Ordering::Relaxed), 0, "{name}: must not call sync read()");

            let (place_file, place_reads) = BytesFile::new(name, bytes);
            let batch = layer_ui::ImageImportBatch::new(
                Default::default(),
                RgbSpace::Srgb,
                layer_ui::photo_decode_limits(),
            );
            let place_err = match pollster::block_on(read_images_async(
                batch,
                vec![ImageSource::File(FileHandle::new(place_file))],
                None,
                true,
                loc.clone(),
                CaptureControl::default(),
                TurnYielder::immediate(),
            )) {
                Err(err) => err,
                Ok(_) => panic!("{name}: expected worker-unavailable refusal on Web Place"),
            };
            assert_eq!(place_err, expected);
            assert_eq!(place_reads.load(Ordering::Relaxed), 0, "{name}: must not call sync read() on Place");
        }
    }

    #[test]
    fn layered_tiff_worker_and_native_routing_fallback_and_place() {
        use layer_psd::tiff_layered::test_support::{
            test_corrupt_layered_tiff_sample, test_dng_with_isd_sample, test_layered_tiff_sample,
            test_plain_tiff_sample,
        };

        let lane = ThreadLoopHost::default().worker_lane("layered-tiff-worker").unwrap();
        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let layered = test_layered_tiff_sample();
        let corrupt = test_corrupt_layered_tiff_sample();
        let plain = test_plain_tiff_sample();
        let dng = test_dng_with_isd_sample();

        for lane_opt in [None, Some(lane.clone())] {
            let (layered_file, _) = BytesFile::new("Scene.tiff", layered.clone());
            let layered_handle = FileHandle::new(layered_file);
            assert!(!pollster::block_on(is_psd_file_async(&layered_handle, lane_opt.as_ref())).unwrap());
            let never = AtomicBool::new(false);
            assert_eq!(
                pollster::block_on(is_layered_tiff_file_async(&layered_handle, &layered[..4], lane_opt.as_ref(), &never)),
                Outcome::Done(true)
            );
            let (plain_file, _) = BytesFile::new("Plain.tiff", plain.clone());
            assert_eq!(
                pollster::block_on(is_layered_tiff_file_async(&FileHandle::new(plain_file), &plain[..4], lane_opt.as_ref(), &never)),
                Outcome::Done(false)
            );
            let (dng_file, _) = BytesFile::new("Shot.dng", dng.clone());
            assert_eq!(
                pollster::block_on(is_layered_tiff_file_async(&FileHandle::new(dng_file), &dng[..4], lane_opt.as_ref(), &never)),
                Outcome::Done(false)
            );

            let (drop_layered, _) = BytesFile::new("Scene.tiff", layered.clone());
            let (drop_plain, _) = BytesFile::new("Plain.tiff", plain.clone());
            let classified = pollster::block_on(classify_files(
                vec![FileHandle::new(drop_layered), FileHandle::new(drop_plain)],
                lane_opt.as_ref(),
            ))
            .unwrap();
            assert_eq!(classified[0].1, PrefixClass::Image);
            assert_eq!(classified[0].2, layer_ui::GalleryImportFileKind::Psd);
            assert_eq!(classified[1].1, PrefixClass::Image);
            assert_eq!(classified[1].2, layer_ui::GalleryImportFileKind::Image);

            let (open_file, _) = BytesFile::new("Scene.tiff", layered.clone());
            let opened = pollster::block_on(crate::owner::requests::open_file_async(
                FileHandle::new(open_file),
                layer_host::photo_reader::local_layers,
                layer_ui::PhotoOpenPolicy::default(),
                &loc,
                CaptureControl::default(),
                false,
                lane_opt.clone(),
                false,
                TurnYielder::immediate(),
                None,
            ))
            .unwrap();
            let Opened::Drawing(drawing) = opened else {
                panic!("expected layered TIFF drawing");
            };
            assert_eq!(drawing.kind, crate::owner::requests::OpenedKind::Import(layer_ui::ImportSource::Psd));
            assert!(drawing.psd.is_some());
            assert_eq!(drawing.project.scene().order().len(), 2);

            let (corrupt_file, _) = BytesFile::new("Corrupt.tiff", corrupt.clone());
            let fallback = pollster::block_on(crate::owner::requests::open_file_async(
                FileHandle::new(corrupt_file),
                layer_host::photo_reader::local_layers,
                layer_ui::PhotoOpenPolicy::default(),
                &loc,
                CaptureControl::default(),
                false,
                lane_opt.clone(),
                false,
                TurnYielder::immediate(),
                None,
            ))
            .unwrap();
            let Opened::Drawing(flat) = fallback else {
                panic!("expected flat photo fallback");
            };
            assert_eq!(flat.kind, crate::owner::requests::OpenedKind::Import(layer_ui::ImportSource::Photo));
            assert!(flat.psd.is_none());
            assert_eq!(flat.project.scene().order().len(), 1);

            let (place_file, _) = BytesFile::new("Scene.tiff", layered.clone());
            let batch = layer_ui::ImageImportBatch::new(
                Default::default(),
                RgbSpace::Srgb,
                layer_ui::photo_decode_limits(),
            );
            let placed = pollster::block_on(read_images_async(
                batch,
                vec![ImageSource::File(FileHandle::new(place_file))],
                lane_opt,
                false,
                loc.clone(),
                CaptureControl::default(),
                TurnYielder::immediate(),
            ))
            .unwrap();
            let Imported::Ready(prepared) = placed else {
                panic!("expected ready placed composite");
            };
            assert_eq!(prepared.len(), 1);
            assert_eq!(prepared[0].1.extent, [8, 6]);
        }
    }

    #[test]
    fn brush_worker_job_matches_read_brush_file_across_all_formats_budgets_refusals_and_skips() {
        use layer_core::package::archive::{InputMember, crc32, write_archive};
        use layer_core::tip_masks::{encode_tip_png, tip_asset_id, tip_identity};
        use layer_host::brush_files::{export_abr, write_capybrushes};
        use layer_psd::plist::{Value as PVal, writer::ArchiveBuilder};
        use layer_psd::sqlite::{Value as SqlVal, test_database};
        use layer_ui::brush_pack::{
            BrushArchiveKind, BrushArchiveManifest, BrushImportRefusal, PackBrush, PortableBrushRef,
        };

        let tip_pixels: Vec<u8> = (0..16 * 16).map(|i| ((i * 13 + 29) % 256) as u8).collect();
        let tip_png = encode_tip_png(16, 16, &tip_pixels).unwrap();
        let grain_pixels: Vec<u8> = (0..8 * 8).map(|i| ((i * 17 + 41) % 256) as u8).collect();
        let grain_png = encode_tip_png(8, 8, &grain_pixels).unwrap();

        let make_pack_bytes = |name: &str| {
            let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
            manifest.name = Some(name.into());
            manifest.brushes.push(PackBrush {
                uid: PortableId::random(),
                base: PortableBrushRef::Builtin(layer_core::DefaultBrushPreset::Paintbrush),
                name: format!("{name} Tip"),
                set: None,
                settings: Default::default(),
                colors: Default::default(),
                curves: Default::default(),
                tip: Some(layer_ui::SavedBrushTip::image(tip_asset_id(&tip_identity(16, 16, &tip_pixels)))),
                second_tip: None,
                texture: None,
                brush_type: None,
                options: None,
                meta: None,
            });
            let pack = manifest.into_pack().unwrap();
            let mut bytes = Vec::new();
            write_capybrushes(&mut bytes, &pack, |_, _| Ok(tip_png.clone())).unwrap();
            (bytes, pack)
        };
        let (capy_bytes, capy_pack) = make_pack_bytes("Roundtrip");

        let abr_bytes = export_abr(&capy_pack, |_, _| Ok(tip_png.clone())).unwrap();

        let make_sut_db = |group: bool| {
            let u_root = vec![1, 1, 1, 1];
            let u_folder = vec![2, 2, 2, 2];
            let u_b1 = vec![3, 3, 3, 3];
            let u_fill = vec![4, 4, 4, 4];
            let nodes = if group {
                vec![
                    vec![SqlVal::Blob(u_root.clone()), SqlVal::Text("Root".into()), SqlVal::Int(0), SqlVal::Blob(u_folder.clone()), SqlVal::Blob(vec![0])],
                    vec![SqlVal::Blob(u_folder), SqlVal::Text("Inks".into()), SqlVal::Int(0), SqlVal::Blob(u_b1.clone()), SqlVal::Blob(vec![0])],
                    vec![SqlVal::Blob(u_b1), SqlVal::Text("Pen".into()), SqlVal::Int(10), SqlVal::Blob(vec![0]), SqlVal::Blob(u_fill.clone())],
                    vec![SqlVal::Blob(u_fill), SqlVal::Text("Bucket".into()), SqlVal::Int(12), SqlVal::Blob(vec![0]), SqlVal::Blob(vec![0])],
                ]
            } else {
                vec![
                    vec![SqlVal::Blob(u_root.clone()), SqlVal::Text("Root".into()), SqlVal::Int(0), SqlVal::Blob(u_b1.clone()), SqlVal::Blob(vec![0])],
                    vec![SqlVal::Blob(u_b1), SqlVal::Text("Single".into()), SqlVal::Int(10), SqlVal::Blob(vec![0]), SqlVal::Blob(vec![0])],
                ]
            };
            let variants = if group {
                vec![
                    vec![SqlVal::Int(10), SqlVal::Real(12.0), SqlVal::Int(0), SqlVal::Real(80.0), SqlVal::Real(15.0)],
                    vec![SqlVal::Int(12), SqlVal::Null, SqlVal::Null, SqlVal::Null, SqlVal::Null],
                ]
            } else {
                vec![vec![SqlVal::Int(10), SqlVal::Real(12.0), SqlVal::Int(0), SqlVal::Real(80.0), SqlVal::Real(15.0)]]
            };
            test_database(&[
                ("Manager", "CREATE TABLE Manager(RootUuid BLOB)", vec![vec![SqlVal::Blob(u_root)]]),
                ("Node", "CREATE TABLE Node(NodeUuid BLOB, NodeName TEXT, NodeVariantID INTEGER, NodeFirstChildUuid BLOB, NodeNextUuid BLOB)", nodes),
                ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSizeUnit INTEGER, BrushHardness REAL, BrushInterval REAL)", variants),
            ])
        };
        let sut_bytes = make_sut_db(false);
        let sutg_bytes = make_sut_db(true);

        let build_zip = |entries: &[(&str, &[u8])]| {
            let mut cursors: Vec<Cursor<&[u8]>> = entries.iter().map(|(_, data)| Cursor::new(*data)).collect();
            let mut members: Vec<_> = entries
                .iter()
                .zip(cursors.iter_mut())
                .map(|((name, data), cursor)| InputMember {
                    name,
                    length: data.len() as u64,
                    crc32: crc32(data),
                    input: cursor,
                })
                .collect();
            let mut out = Vec::new();
            write_archive(&mut out, &mut members, 4 << 20).unwrap();
            out
        };
        let mut ab = ArchiveBuilder::new();
        let pname = ab.string("Pro Tip");
        let root = ab.object(&["SilicaBrush", "NSObject"], vec![("name", pname), ("paintSize", PVal::Real(0.3))]);
        let pro_archive = ab.finish_version(root, 100_000);
        let brush_bytes = build_zip(&[
            ("Brush.archive", &pro_archive),
            ("Shape.png", &tip_png),
            ("Grain.png", &grain_png),
        ]);
        let brushset_plist = br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>name</key><string>Pro Set</string><key>brushes</key><array><string>b1</string></array></dict></plist>"#;
        let brushset_bytes = build_zip(&[
            ("brushset.plist", brushset_plist),
            ("b1/Brush.archive", &pro_archive),
            ("b1/Shape.png", &tip_png),
        ]);

        let written_capy = read_brush_file(
            &mut Cursor::new(capy_bytes.as_slice()),
            "pack.capybrushes",
            None,
            &mut BrushJobBudget::for_process(),
            &AtomicBool::new(false),
        )
        .unwrap();
        let good_id = written_capy.pack.brushes[0].recipe.id().unwrap();
        let bad_id = PortableId::random();
        let good_recipe = written_capy.pack.brushes[0].recipe.text().as_bytes().to_vec();
        let tip_sha = layer_ui::paper_library::sha256_hex(&tip_png);
        let tip_path = format!("images/{tip_sha}.png");
        let skip_manifest = serde_json::json!({
            "format": "capy.brushes",
            "version": 5,
            "kind": "pack",
            "name": "With Skip",
            "sets": [{
                "id": PortableId::random(),
                "name": "With Skip",
                "tool": "brush",
                "brushes": [good_id, bad_id]
            }]
        });
        let skip_manifest_bytes = serde_json::to_vec(&skip_manifest).unwrap();
        let good_path = format!("brushes/{good_id}.json");
        let bad_path = format!("brushes/{bad_id}.json");
        let skipped_pack_bytes = build_zip(&[
            ("mimetype", layer_core::package::archive::BRUSHES_MIMETYPE),
            ("manifest.json", &skip_manifest_bytes),
            (&tip_path, &tip_png),
            (&good_path, &good_recipe),
            (&bad_path, br#"{"name":"Broken Brush","bad":true}"#),
        ]);

        let lane = ThreadLoopHost::default().worker_lane("test-brush-worker").unwrap();
        let cases: &[(&str, Vec<u8>, Option<f64>)] = &[
            ("pack.capybrushes", capy_bytes.clone(), None),
            ("set.abr", abr_bytes, None),
            ("single.sut", sut_bytes, Some(300.0)),
            ("group.sutg", sutg_bytes, Some(300.0)),
            ("one.brush", brush_bytes, None),
            ("set.brushset", brushset_bytes, None),
            ("skipped.capybrushes", skipped_pack_bytes, None),
            ("damaged.capybrushes", b"PK\x03\x04broken".to_vec(), None),
        ];

        let normalize_random_ids = |res: &Result<ReadBrushes, BrushImportRefusal>| {
            let mut res = res.clone();
            if let Ok(read) = &mut res {
                let zero = PortableId::from_bytes([0; 16]);
                for set in &mut read.pack.sets {
                    set.id = zero;
                }
                for brush in &mut read.pack.brushes {
                    brush.recipe = brush.recipe.with_id(zero).unwrap_or_else(|| brush.recipe.clone());
                }
            }
            res
        };

        for (name, bytes, ppi) in cases {
            let mut direct_budget = BrushJobBudget::for_process();
            let direct = read_brush_file(
                &mut Cursor::new(bytes.as_slice()),
                name,
                *ppi,
                &mut direct_budget,
                &AtomicBool::new(false),
            );
            let mut worker_budget = BrushJobBudget::for_process();
            let (file, _) = BytesFile::new(*name, bytes.clone());
            let Outcome::Done(via_worker) = pollster::block_on(read_brush_file_in_worker(
                &lane,
                &FileHandle::new(file),
                name,
                *ppi,
                &mut worker_budget,
                &AtomicBool::new(false),
                TurnYielder::immediate(),
            )) else {
                panic!("{name}: expected worker Outcome::Done");
            };
            if name.ends_with(".capybrushes") {
                assert_eq!(via_worker, direct, "{name}: decoded result must equal read_brush_file");
            } else {
                assert_eq!(
                    normalize_random_ids(&via_worker),
                    normalize_random_ids(&direct),
                    "{name}: decoded result must equal read_brush_file",
                );
            }
            assert_eq!(worker_budget, direct_budget, "{name}: post-read budget must equal read_brush_file");
            if *name == "damaged.capybrushes" {
                assert_eq!(via_worker, Err(BrushImportRefusal::Unreadable));
            } else {
                let read = via_worker.as_ref().unwrap_or_else(|e| panic!("{name}: expected Ok, got {e:?}"));
                assert!(!read.pack.brushes.is_empty(), "{name}: expected imported brushes");
                if *name == "skipped.capybrushes" {
                    assert_eq!(read.pack.brushes.len(), 1);
                    assert_eq!(read.skipped.len(), 1);
                    assert_eq!(read.skipped[0].0, "Broken Brush");
                }
            }
        }

        let (pack_a, _) = make_pack_bytes("First");
        let (pack_b, _) = make_pack_bytes("Second");
        let stage_pair = |budget: &mut BrushJobBudget, worker: Option<&WorkerLane>| {
            let (fa, _) = BytesFile::new("a.capybrushes", pack_a.clone());
            let (fb, _) = BytesFile::new("b.capybrushes", pack_b.clone());
            let Outcome::Done(res) = pollster::block_on(crate::owner::requests::stage_brush_handles(
                vec![FileHandle::new(fa), FileHandle::new(fb)], None, budget, &AtomicBool::new(false), worker, TurnYielder::immediate(),
            )) else { panic!("two-file import failed"); };
            res
        };
        let (mut direct_pair_budget, mut worker_pair_budget) = (BrushJobBudget::for_process(), BrushJobBudget::for_process());
        let direct_pair = stage_pair(&mut direct_pair_budget, None);
        let worker_pair = stage_pair(&mut worker_pair_budget, Some(&lane));
        assert_eq!(worker_pair, direct_pair);
        assert_eq!(worker_pair_budget, direct_pair_budget);
        assert_eq!(worker_pair_budget.used_files, 2);

        let tight_limit = direct_pair_budget.used_bytes.saturating_sub(1);
        let mut tight_direct = BrushJobBudget::for_process().with_max_bytes(tight_limit);
        let mut tight_worker = BrushJobBudget::for_process().with_max_bytes(tight_limit);
        let tight_direct_res = stage_pair(&mut tight_direct, None);
        let tight_worker_res = stage_pair(&mut tight_worker, Some(&lane));
        assert_eq!(tight_worker_res, tight_direct_res);
        assert_eq!(tight_worker, tight_direct);
        assert!(tight_worker_res[0].1.is_ok());
        assert_eq!(tight_worker_res[1].1, Err(BrushImportRefusal::MemoryBudget));
    }

    #[test]
    fn open_file_async_lays_out_svg_text_with_app_fonts_and_non_empty_saved_picture() {
        use layer_core::authored::text::{ResultMode, TextState};
        use layer_core::authored::vector::Record;

        let dir = std::env::temp_dir().join(format!(
            "capy-svg-open-fonts-{}",
            layer_core::PortableId::random()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let svg_path = dir.join("astra02.svg");
        std::fs::write(
            &svg_path,
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="60"><text x="10" y="35" font-family="Arimo" textLength="120">ABC</text></svg>"#,
        )
        .unwrap();

        let shop = crate::fonts::FontShop::for_tests();
        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let opened = pollster::block_on(crate::owner::requests::open_file_async(
            FileHandle::local(&svg_path),
            layer_host::photo_reader::local_layers,
            layer_ui::PhotoOpenPolicy::default(),
            &loc,
            Default::default(),
            false,
            None,
            false,
            TurnYielder::immediate(),
            Some(&shop),
        ))
        .expect("SVG open with FontShop must succeed");
        let Opened::Drawing(drawing) = opened else {
            panic!("expected editable drawing");
        };
        let mut found = false;
        for (_, _, vo) in drawing.project.artwork.vectors.iter() {
            for (_, rec) in vo.records() {
                if let Record::Text(ti) = rec {
                    let TextState::Editable { story, result, .. } = ti.state() else {
                        panic!("expected editable text");
                    };
                    assert_eq!(story.text.as_ref(), "ABC");
                    let res = result.as_ref().expect("composed result must be present");
                    assert_eq!(res.mode(), ResultMode::SourceOutlines);
                    assert!(!res.playback.ink.is_empty(), "saved picture ink must not be empty");
                    assert!(!res.playback.outlines.is_empty(), "saved picture outlines must not be empty");
                    found = true;
                }
            }
        }
        assert!(found, "expected live TextItem from open_file_async");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
