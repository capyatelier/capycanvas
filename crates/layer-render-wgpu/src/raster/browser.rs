//! GPU objects stay on their browser event loop; only packed bytes cross to the
//! host's compression worker. One consumer bounds cached scratch per renderer.
use super::*;
use std::{cell::RefCell, future::Future, pin::Pin, rc::Rc, task::Waker};
use wasm_bindgen_futures::js_sys;

pub type BrowserRasterEncoder = Rc<
    dyn Fn(
        js_sys::Uint8Array,
        Vec<layer_core::color::PixelDescriptor>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<TileBlob>, String>>>>,
>;

pub(super) struct CaptureWorker {
    sender: Option<mpsc::SyncSender<(crate::residency::Hold,NativeCapture,[crate::residency::Charge;2])>>,
    pending: Arc<crate::residency::Tier>,
    landed: std::sync::Mutex<Option<crate::residency::Batch>>,
    pub(super) staging: Arc<crate::residency::Tier>,
    pub(super) error: Arc<std::sync::Mutex<Option<layer_core::raster::RasterFailure>>>,
    wake: Rc<RefCell<Option<Waker>>>,
}
impl CaptureWorker {
    pub(super) fn new(
        encoder: BrowserRasterEncoder,
        completion:Arc<PreparationWake>,
    ) -> Result<Self, GpuRasterError> {
        let (sender, receiver) = mpsc::sync_channel::<(crate::residency::Hold,NativeCapture,[crate::residency::Charge;2])>(16);
        let error = Arc::new(std::sync::Mutex::new(None));
        let wake: Rc<RefCell<Option<Waker>>> = Rc::default();
        let (failure, signal) = (error.clone(), wake.clone());
        wasm_bindgen_futures::spawn_local(async move {
            loop {
                let captures = std::future::poll_fn(|cx| match receiver.try_recv() {
                    Ok(job) => std::task::Poll::Ready(Some(job)),
                    Err(mpsc::TryRecvError::Disconnected) => std::task::Poll::Ready(None),
                    Err(mpsc::TryRecvError::Empty) => {
                        *signal.borrow_mut() = Some(cx.waker().clone());
                        std::task::Poll::Pending
                    }
                })
                .await;
                let Some((_landed, captures, charges)) = captures else { break };
                let stored = failure.lock().unwrap().clone();
                match stored {
                    Some(failed) => captures.fail(&failed),
                    None => if let Err(failed) = captures.finish_browser(&encoder).await { *failure.lock().unwrap() = Some(failed); },
                }
                drop(charges);
                std::task::Wake::wake_by_ref(&completion);
            }
        });
        Ok(Self {
            sender: Some(sender),
            pending: Arc::default(),
            landed: Default::default(),
            staging: Arc::default(),
            error,
            wake,
        })
    }
    pub(super) fn ready(&self) -> bool {
        self.pending.used() < 16
            && self.staging.used() <= MAX_CAPTURE_BYTES - CAPTURE_CHUNK
    }
    pub(super) fn can_accept(&self, bytes: u64) -> bool {
        self.pending.used().saturating_add(1) < 16
            && self.staging.used().saturating_add(bytes) <= MAX_CAPTURE_BYTES - CAPTURE_CHUNK
    }
    pub(super) fn landed(&self) -> Option<crate::residency::Batch> { self.landed.lock().unwrap().clone().filter(|batch| !batch.settled()) }
    pub(super) fn submit_batch(&self, captures: NativeCapture) -> Result<(), GpuRasterError> {
        let charges = [self.staging.charge(captures.storage_bytes()), self.pending.charge(1)];
        let hold = { let mut landed = self.landed.lock().unwrap(); let search = crate::residency::Search::open(landed.take()); let hold = search.hold(); *landed = Some(search.seal()); hold };
        if self.sender.as_ref().unwrap().try_send((hold, captures, charges)).is_err() {
            return Err(GpuRasterError::Effect(
                "Browser raster queue is full or stopped".into(),
            ));
        }
        if let Some(waker) = self.wake.borrow_mut().take() {
            waker.wake();
        }
        Ok(())
    }
}
impl Drop for CaptureWorker {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(waker) = self.wake.borrow_mut().take() {
            waker.wake();
        }
    }
}

impl RasterCapture {
    #[cfg(test)]
    pub(super) async fn finish_browser(self,encoder:&BrowserRasterEncoder)->Result<(),String> {
        let pool=self.pool.clone();self.finish_browser_recycling(encoder,move|buffer|pool.put(buffer)).await.map_err(|failure|failure.to_string())
    }
    pub(super) async fn finish_browser_recycling(mut self,encoder:&BrowserRasterEncoder,recycle:impl Fn(wgpu::Buffer))->Result<(),layer_core::raster::RasterFailure> {
        let result: Result<(), layer_core::raster::RasterFailure> = async {
            for chunk in &mut self.chunks {
                (&mut chunk.ready)
                    .await
                    .unwrap_or_else(|_| Err(super::cause_of(&chunk.loss, "Raster mapping was abandoned".into())))?;
                if chunk.used == 0 {
                    recycle(chunk.buffer.clone());
                    continue;
                }
                let extracted: Result<(u64, js_sys::Uint8Array), String> = (|| {
                    let size = super::Chunk::pixel_bytes(&chunk.entries)?;
                    if chunk.entries.iter().any(|entry| entry.comparison.is_some()) {
                        if size >= chunk.used {
                            return Err("Invalid canonical comparison range".into());
                        }
                        let comparisons = chunk
                            .buffer
                            .get_mapped_range(size..chunk.used)
                            .map_err(|e| e.to_string())?;
                        super::Chunk::resolve_comparisons(&mut chunk.entries, size, &comparisons)?;
                    }
                    if size == 0 {
                        return Ok((0, js_sys::Uint8Array::new_with_length(0)));
                    }
                    let byte_len = u32::try_from(size).map_err(|_| "Raster capture exceeds browser buffer limit")?;
                    let mapped = chunk
                        .buffer
                        .get_mapped_range(0..size)
                        .map_err(|e| e.to_string())?;
                    Ok((size, mapped.as_uint8array().slice(0, byte_len)))
                })();
                chunk.buffer.unmap();
                let (size, bytes) = extracted?;
                recycle(chunk.buffer.clone());
                let _scratch = self.pool.working.charge(size);
                let descriptors = chunk.entries.iter().map(|e| e.descriptor).collect();
                let blobs = encoder(bytes, descriptors).await?;
                if blobs.len() != chunk.entries.len() {
                    return Err("Raster worker returned the wrong tile count".into());
                }
                for (entry, blob) in chunk.entries.iter().zip(blobs) {
                    if blob.descriptor != entry.descriptor {
                        return Err("Raster worker changed the pixel representation".into());
                    }
                    entry.tile.publish(Ok(blob))?;
                }
            }
            Ok(())
        }
        .await;
        if let Err(failure) = &result {
            self.fail(failure);
        }
        self.chunks.clear();
        result
    }
}
