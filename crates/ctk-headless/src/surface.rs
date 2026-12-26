use crate::clock::SyntheticClock;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

pub use ctk::PopupSlot;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PresentationMode {
    Auto = 0,
    Manual = 1,
}

impl PresentationMode {
    fn from_u8(raw: u8) -> Self {
        if raw == Self::Manual as u8 {
            Self::Manual
        } else {
            Self::Auto
        }
    }
}

#[derive(Clone)]
pub struct OffscreenFrameSnapshot {
    device: wgpu::Device,
    queue: wgpu::Queue,
    texture: wgpu::Texture,
    pub extent: [u32; 2],
    pub damage: Vec<wgpu::SurfaceDamageRect>,
}

impl OffscreenFrameSnapshot {
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        texture: wgpu::Texture,
        extent: [u32; 2],
        damage: Vec<wgpu::SurfaceDamageRect>,
    ) -> Self {
        Self {
            device,
            queue,
            texture,
            extent,
            damage,
        }
    }

    pub fn format(&self) -> wgpu::TextureFormat { self.texture.format() }

    pub fn readback_bgra8(&self) -> Vec<u8> {
        let mut pixels = self.readback();
        if matches!(self.format(), wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb) {
            for px in pixels.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
            }
        }
        pixels
    }

    pub fn readback(&self) -> Vec<u8> {
        let [width, height] = self.extent;
        let row_bytes = width * self.format().block_copy_size(None).expect("a color texture");
        if width == 0 || height == 0 {
            return Vec::new();
        }
        let bytes_per_row = row_bytes.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("headless offscreen readback"),
            size: u64::from(bytes_per_row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("headless readback encoder"),
            });
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(Some(encoder.finish()));

        let slice = buffer.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = self.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(10)),
        });
        if rx.recv().ok().and_then(Result::ok).is_none() {
            return Vec::new();
        }
        let mapped = slice.get_mapped_range().unwrap();
        let row_len = row_bytes as usize;
        let mut out = vec![0u8; row_len * height as usize];
        for y in 0..height as usize {
            let src = y * bytes_per_row as usize;
            let dst = y * row_len;
            out[dst..dst + row_len].copy_from_slice(&mapped[src..src + row_len]);
        }
        drop(mapped);
        buffer.unmap();
        out
    }
}

pub struct OffscreenSurface {
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
    extent: [u32; 2],
    texture: Option<wgpu::Texture>,
}

impl OffscreenSurface {
    pub fn new(format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> Self {
        Self {
            format,
            usage: usage | wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            extent: [0, 0],
            texture: None,
        }
    }

    pub fn configure(&mut self, device: &wgpu::Device, extent: [u32; 2]) -> &wgpu::Texture {
        let clamped = [extent[0].max(1), extent[1].max(1)];
        if self.texture.is_none() || self.extent != clamped {
            self.extent = clamped;
            self.texture = Some(device.create_texture(&wgpu::TextureDescriptor {
                label: Some("headless offscreen surface"),
                size: wgpu::Extent3d {
                    width: clamped[0],
                    height: clamped[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format,
                usage: self.usage,
                view_formats: &[],
            }));
        }
        self.texture.as_ref().unwrap()
    }

    pub fn snapshot(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        damage: Vec<wgpu::SurfaceDamageRect>,
    ) -> Option<OffscreenFrameSnapshot> {
        let texture = self.texture.as_ref()?;
        Some(OffscreenFrameSnapshot::new(
            device.clone(),
            queue.clone(),
            texture.clone(),
            self.extent,
            damage,
        ))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PresentationCompletion {
    pub(crate) presented_ns: u64,
    pub(crate) main_feedback_seqs: Vec<u64>,
    pub(crate) popup_feedback_seqs: Vec<(PopupSlot, u64)>,
    pub(crate) fire_frame_callback: bool,
}

type Viewport = ((f64, f64, f64, f64), (i32, i32));

#[derive(Default)]
struct CanvasFeedback {
    pending: Vec<u64>,
    presented: Vec<(u64, u64)>,
}

#[derive(Default)]
struct NextPresentRequests {
    main_frame_callback: bool,
    main_feedback: Vec<u64>,
    popup_feedback: Vec<(PopupSlot, u64)>,
}

struct PresentationDriverInner {
    clock: Arc<SyntheticClock>,
    mode: AtomicU8,
    format: wgpu::TextureFormat,
    vblank_epoch: AtomicU64,
    next_present: Mutex<NextPresentRequests>,
    pending_main_feedback: Mutex<VecDeque<u64>>,
    pending_popup_feedback: Mutex<VecDeque<(PopupSlot, u64)>>,
    canvas_feedback: Mutex<CanvasFeedback>,
    canvas_tokens: AtomicU64,
    main_frame_callback_pending: AtomicBool,
    committed_main_feedback: AtomicU64,
    main_presents: AtomicU64,
    popup_presents: AtomicU64,
    popup_viewports: Mutex<HashMap<PopupSlot, Viewport>>,
    acked_main_configure: Mutex<Option<(u32, [u32; 2])>>,
    acked_popup_configures: Mutex<Vec<(PopupSlot, u32, [u32; 2])>>,
    last_popup_frames: Mutex<HashMap<PopupSlot, OffscreenFrameSnapshot>>,
}

#[derive(Clone)]
pub struct HeadlessPresentationDriver {
    inner: Arc<PresentationDriverInner>,
}

impl HeadlessPresentationDriver {
    pub(crate) fn new(
        clock: Arc<SyntheticClock>,
        mode: PresentationMode,
        format: wgpu::TextureFormat,
    ) -> Self {
        Self {
            inner: Arc::new(PresentationDriverInner {
                clock,
                mode: AtomicU8::new(mode as u8),
                format,
                vblank_epoch: AtomicU64::new(0),
                next_present: Mutex::default(),
                pending_main_feedback: Mutex::new(VecDeque::new()),
                pending_popup_feedback: Mutex::new(VecDeque::new()),
                canvas_feedback: Mutex::default(),
                canvas_tokens: AtomicU64::new(0),
                main_frame_callback_pending: AtomicBool::new(false),
                committed_main_feedback: AtomicU64::new(0),
                main_presents: AtomicU64::new(0),
                popup_presents: AtomicU64::new(0),
                popup_viewports: Mutex::new(HashMap::new()),
                acked_main_configure: Mutex::new(None),
                acked_popup_configures: Mutex::new(Vec::new()),
                last_popup_frames: Mutex::new(HashMap::new()),
            }),
        }
    }

    pub fn clock(&self) -> &Arc<SyntheticClock> {
        &self.inner.clock
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.inner.format
    }

    pub fn mode(&self) -> PresentationMode {
        PresentationMode::from_u8(self.inner.mode.load(Ordering::Acquire))
    }

    pub fn set_mode(&self, mode: PresentationMode) {
        self.inner.mode.store(mode as u8, Ordering::Release);
    }

    pub fn vblank_epoch(&self) -> u64 {
        self.inner.vblank_epoch.load(Ordering::Acquire)
    }

    pub fn main_presents(&self) -> u64 {
        self.inner.main_presents.load(Ordering::Acquire)
    }

    pub fn committed_main_feedback(&self) -> u64 {
        self.inner.committed_main_feedback.load(Ordering::Acquire)
    }

    pub fn popup_presents(&self) -> u64 {
        self.inner.popup_presents.load(Ordering::Acquire)
    }

    pub fn pending_main_feedback(&self) -> Vec<u64> {
        self.inner.pending_main_feedback.lock().unwrap().iter().copied().collect()
    }

    pub fn main_frame_callback_pending(&self) -> bool {
        self.inner
            .main_frame_callback_pending
            .load(Ordering::Acquire)
    }

    pub(crate) fn request_main_frame_callback(&self) {
        self.inner.next_present.lock().unwrap().main_frame_callback = true;
    }

    pub(crate) fn request_main_feedback(&self, seq: u64) {
        self.inner.next_present.lock().unwrap().main_feedback.push(seq);
    }

    pub(crate) fn request_popup_feedback(&self, slot: PopupSlot, seq: u64) {
        self.inner.next_present.lock().unwrap().popup_feedback.push((slot, seq));
    }

    fn commit_requests(&self, slot: Option<PopupSlot>) {
        let mut next = self.inner.next_present.lock().unwrap();
        match slot {
            None => {
                self.inner.pending_main_feedback.lock().unwrap().extend(next.main_feedback.drain(..));
                if std::mem::take(&mut next.main_frame_callback) {
                    self.inner.main_frame_callback_pending.store(true, Ordering::Release);
                }
            }
            Some(popup_slot) => {
                let (committed, later) = std::mem::take(&mut next.popup_feedback)
                    .into_iter()
                    .partition::<Vec<_>, _>(|request| request.0 == popup_slot);
                next.popup_feedback = later;
                self.inner.pending_popup_feedback.lock().unwrap().extend(committed);
            }
        }
    }

    pub(crate) fn set_popup_viewport(
        &self,
        slot: PopupSlot,
        source: (f64, f64, f64, f64),
        dest: (i32, i32),
    ) {
        self.inner
            .popup_viewports
            .lock()
            .unwrap()
            .insert(slot, (source, dest));
    }

    pub(crate) fn ack_main_configure(&self, serial: u32, logical: [u32; 2]) {
        *self.inner.acked_main_configure.lock().unwrap() = Some((serial, logical));
    }

    pub(crate) fn ack_popup_configure(&self, slot: PopupSlot, serial: u32, logical: [u32; 2]) {
        self.inner
            .acked_popup_configures
            .lock()
            .unwrap()
            .push((slot, serial, logical));
    }

    pub fn acked_popup_configures(&self) -> Vec<(PopupSlot, u32, [u32; 2])> {
        self.inner.acked_popup_configures.lock().unwrap().clone()
    }

    pub fn last_popup_frame(&self, slot: PopupSlot) -> Option<OffscreenFrameSnapshot> {
        self.inner.last_popup_frames.lock().unwrap().get(&slot).cloned()
    }

    pub(crate) fn record_popup_present(
        &self,
        slot: PopupSlot,
        snapshot: OffscreenFrameSnapshot,
    ) -> Option<PresentationCompletion> {
        self.inner
            .last_popup_frames
            .lock()
            .unwrap()
            .insert(slot, snapshot);
        self.inner.popup_presents.fetch_add(1, Ordering::AcqRel);
        self.commit_requests(Some(slot));
        self.record_commit()
    }

    pub(crate) fn record_commit(&self) -> Option<PresentationCompletion> {
        (self.mode() == PresentationMode::Auto).then(|| self.tick_vblank())
    }

    pub(crate) fn record_composed_commit(&self, seq: u64) -> Option<PresentationCompletion> {
        if self.inner.committed_main_feedback.fetch_max(seq, Ordering::AcqRel) < seq {
            self.inner.main_presents.fetch_add(1, Ordering::AcqRel);
        }
        self.commit_requests(None);
        self.record_commit()
    }

    pub(crate) fn tick_vblank(&self) -> PresentationCompletion {
        self.vblank_at(self.inner.clock.advance_frame())
    }

    pub(crate) fn tick_vblank_at(&self, target_ns: u64) -> PresentationCompletion {
        self.vblank_at(self.inner.clock.advance_to(target_ns))
    }

    pub fn request_canvas_feedback(&self) -> u64 {
        let token = self.inner.canvas_tokens.fetch_add(1, Ordering::AcqRel) + 1;
        self.inner.canvas_feedback.lock().unwrap().pending.push(token);
        token
    }

    pub fn take_canvas_presented(&self, owned: impl Fn(u64) -> bool) -> Vec<(u64, u64)> {
        let mut canvas = self.inner.canvas_feedback.lock().unwrap();
        let (taken, kept) = std::mem::take(&mut canvas.presented).into_iter().partition(|&(token, _)| owned(token));
        canvas.presented = kept;
        taken
    }

    fn vblank_at(&self, presented_ns: u64) -> PresentationCompletion {
        {
            let mut canvas = self.inner.canvas_feedback.lock().unwrap();
            let CanvasFeedback { pending, presented } = &mut *canvas;
            presented.extend(pending.drain(..).map(|token| (token, presented_ns)));
        }
        self.inner.vblank_epoch.fetch_add(1, Ordering::AcqRel);
        let main_feedback_seqs = self
            .inner
            .pending_main_feedback
            .lock()
            .unwrap()
            .drain(..)
            .collect();
        let popup_feedback_seqs = self
            .inner
            .pending_popup_feedback
            .lock()
            .unwrap()
            .drain(..)
            .collect();
        let fire_frame_callback = self
            .inner
            .main_frame_callback_pending
            .swap(false, Ordering::AcqRel);
        PresentationCompletion {
            presented_ns,
            main_feedback_seqs,
            popup_feedback_seqs,
            fire_frame_callback,
        }
    }
}
