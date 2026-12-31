use crate::owner::OwnerSender;
use crate::owner_state::{FilterPreviewDemand, OwnerMsg, dark_theme_override_from_env};
use arc_swap::ArcSwap;
use ctk::{ImeCursorState, KeyPress, MouseButton, PointerEvent, PointerPhase};
use ctk_render::UiRenderer;
use ctk_runtime::compositor::upload_rgba_texture;
use ctk_runtime::pacing::PresentationClock;
use ctk_runtime::platform::GpuBackendFactory;
use ctk_runtime::router::{ContentEventSink, InputDevice, RoutedContentEvent};
use ctk_runtime::services::{DataKinds, DropInput, DropPhase};
use layer_ui_app::FileDrag;
use ctk_runtime::state::{
    ActionSink, PopupSlot, SharedState, TextureKey, TexturePoolSpec, UiMsg,
};
use ctk_runtime::ui::{
    AppDirty, AppEvent, AppInput, BuiltAppScene, CtkApp,
    InputOutcome, NotifyOutcome, OutcomeOp,
};
use ctk_scene::{CursorIcon, Rect, SceneTransaction};
use layer_canvas_host::frame_clock::FrameClock;
use layer_core::{Point, TiltAxes};
use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};
use layer_render_wgpu::BackdropRegion;
use layer_ui::{
    CommandId, ContactPhase, KeyChord, PenDeviceInfo,
    Platform, PointerButton, Settings, UiAction, UiSnapshot, shortcut_key,
};
use layer_ui_kit::components::{charts::NavigatorOverviewSpec, header::{SystemStatus, ids::{DRAWING_TABS_NODE_ID, ROOT_NODE_ID, drawing_tab_node_id}}};
use layer_ui_app::{
    LAYER_THUMB_POOL_CAPACITY, PROOF_DIAL_TEXTURE_EDGE, DRAWING_CANVAS_NODE_ID,
    TargetQuery, TextureNamespace, UiEventOutcome, WorkspaceHost,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

pub fn tile_image_key(id: u64) -> TextureKey {
    TextureKey { namespace: TextureNamespace::TileImage.id(), id, sub_id: 0, revision: 0 }
}

pub fn tile_image_pool() -> TexturePoolSpec {
    TexturePoolSpec::LruPool { pool_id: TextureNamespace::TileImage.id(), base_texture_id: TextureNamespace::TileImage.texture_base(), capacity: 128 }
}

pub fn filter_preview_key(id: &str) -> TextureKey {
    TextureKey { namespace: TextureNamespace::FilterPreview.id(), id: ctk::hash_key(id), sub_id: 0, revision: 0 }
}

pub fn filter_preview_pool() -> TexturePoolSpec {
    TexturePoolSpec::LruPool { pool_id: TextureNamespace::FilterPreview.id(), base_texture_id: TextureNamespace::FilterPreview.texture_base(), capacity: 64 }
}

pub fn font_picture_key(preview: &layer_ui::fonts::FontPreview, sample: u64, [width, height]: [u32; 2]) -> TextureKey {
    TextureKey { namespace: TextureNamespace::FontPicture.id(), id: ctk::hash_key(preview), sub_id: 0, revision: sample << 32 | u64::from(width) << 16 | u64::from(height) }
}

pub fn font_picture_pool() -> TexturePoolSpec {
    TexturePoolSpec::LruPool { pool_id: TextureNamespace::FontPicture.id(), base_texture_id: TextureNamespace::FontPicture.texture_base(), capacity: 48 }
}

const TEXTURE_UNTINTED_BIT: u64 = 1 << 63;

pub fn brush_swatch_key(brush_id: u32, width: u32, height: u32, rev: u64, untinted: bool) -> TextureKey {
    TextureKey {
        namespace: TextureNamespace::BrushSwatch.id(),
        id: u64::from(brush_id),
        sub_id: (u64::from(untinted) << 63) | ((u64::from(width) & 0x7fff_ffff) << 32) | u64::from(height),
        revision: rev,
    }
}

pub const BRUSH_SWATCH_POOL_CAPACITY: usize = 64;

pub fn brush_swatch_pool() -> TexturePoolSpec {
    TexturePoolSpec::LruPool {
        pool_id: TextureNamespace::BrushSwatch.id(),
        base_texture_id: TextureNamespace::BrushSwatch.texture_base(),
        capacity: BRUSH_SWATCH_POOL_CAPACITY,
    }
}

pub fn waveform_key(width: u32, height: u32, rev: u64) -> TextureKey {
    TextureKey {
        namespace: TextureNamespace::Waveform.id(),
        id: 0,
        sub_id: (u64::from(width) << 32) | u64::from(height),
        revision: rev,
    }
}

pub fn waveform_pool() -> TexturePoolSpec {
    TexturePoolSpec::Direct {
        texture_id: TextureNamespace::Waveform.texture_base(),
    }
}

pub const PROOF_TEXTURE_KEY: TextureKey = TextureKey {
    namespace: TextureNamespace::ProofDial.id(),
    id: 0,
    sub_id: 0,
    revision: 0,
};

pub fn brush_stamp_key(namespace: u32, token: u64, stamp: &layer_ui::BrushStamp) -> TextureKey {
    TextureKey {
        namespace, id: token,
        sub_id: (u64::from(stamp.extent.to_bits()) << 32) | u64::from(stamp.view_scale.to_bits()),
        revision: (u64::from(stamp.rgba) << 63) | ((u64::from(stamp.width) & 0x7fff_ffff) << 32) | u64::from(stamp.height),
    }
}

pub fn brush_stamp_pool(pad: bool) -> TexturePoolSpec {
    let namespace = if pad { TextureNamespace::StrokePad } else { TextureNamespace::BrushStamp };
    TexturePoolSpec::Direct { texture_id: namespace.texture_base() }
}

pub fn layer_thumb_key(drawing: u64, layer_id: u64, mask: bool, revision: u64) -> TextureKey {
    TextureKey {
        namespace: TextureNamespace::LayerThumb.id(),
        id: layer_id,
        sub_id: drawing << 1 | u64::from(mask),
        revision,
    }
}

pub fn layer_thumb_pool() -> TexturePoolSpec {
    TexturePoolSpec::LruPool {
        pool_id: TextureNamespace::LayerThumb.id(),
        base_texture_id: TextureNamespace::LayerThumb.texture_base(),
        capacity: LAYER_THUMB_POOL_CAPACITY,
    }
}

pub struct CapyAction(OwnerMsg);

#[derive(Clone, Debug, PartialEq)]
pub struct LaunchProbeInfo {
    pub process_id: u32,
    pub ready_qpc_ns: u64,
    pub viewport: [f32; 2],
    pub density: f32,
    pub backend: String,
    pub adapter: String,
    pub format: String,
    pub present_mode: String,
    pub buffer_extent: [u32; 2],
    pub maximum_frame_latency: u32,
    pub swap_chain_addresses: Vec<String>,
}

pub enum CapyUiEvent {
    RendererStats(layer_ui::snapshot::RendererStatsUpdate),
    CanvasCursorHint(CursorIcon),
    SystemStatus(SystemStatus),
    WindowControlOrder(ctk::WindowControlOrder),
    GesturePolicy(ctk::GesturePolicy),
    WorkspaceCloseRecovery(bool),
    SessionRecovery(Option<Arc<layer_ui_kit::components::header::overlays::RecoveryPrompt>>),
    ShowDrawings,
    MenuAction(UiAction),
    NavigatorReady { generation: u64, ready: bool },
    UploadsCancelled(Vec<TextureKey>),
    QueryTarget(TargetQuery, mpsc::Sender<Option<Rect>>),
    Sync(mpsc::Sender<()>),
    #[cfg(any(test, feature = "test-support"))]
    QueryInventory(mpsc::Sender<layer_ui_app::WorkspaceInventory>),
    #[cfg(any(test, feature = "test-support"))]
    QueryRenameText(mpsc::Sender<Option<String>>),
    #[cfg(any(test, feature = "test-support"))]
    QueryHits(Vec<[f32; 2]>, mpsc::Sender<Vec<Option<String>>>),
}

pub type CapySharedState = SharedState<UiSnapshot>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ChromeStyle {
    pub surround: [f32; 4],
    pub blur: layer_ui::BlurStyle,
    pub document: [u8; 16],
    pub blurs_artwork: bool,
}

#[derive(Default)]
pub(crate) struct ChromeRequest {
    pub revision: u64,
    pub style: Option<ChromeStyle>,
    pub composed: Option<Arc<ctk_render::ChromeBackdrop>>,
}

#[derive(Default)]
pub struct CapyChrome {
    latest: ArcSwap<ChromeRequest>,
}

impl CapyChrome {
    pub(crate) fn latest(&self) -> Arc<ChromeRequest> { self.latest.load_full() }

    fn publish(&self, style: ChromeStyle) -> Option<Arc<ctk_render::ChromeBackdrop>> {
        let latest = self.latest.load();
        if latest.style == Some(style) {
            return latest.composed.clone();
        }
        let revision = latest.revision.wrapping_add(1).max(1);
        #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "ChromeBackdrop uses Arc across native threads while Wasm textures are single-threaded"))]
        let composed = Arc::new(ctk_render::ChromeBackdrop {
            revision,
            document: style.document,
            surround: style.surround,
            blur_levels: style.blur.levels,
            blur_offset: style.blur.offset,
            regions: Vec::new(),
            elevated: Vec::new(),
            still: None,
            blurs_artwork: style.blurs_artwork,
        });
        #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "ChromeRequest uses Arc across native threads while Wasm textures are single-threaded"))]
        let request = Arc::new(ChromeRequest {
            revision,
            style: Some(style),
            composed: Some(Arc::clone(&composed)),
        });
        self.latest.store(request);
        Some(composed)
    }
}
pub type CapyUiMsg = UiMsg<UiSnapshot, CapyUiEvent>;
pub type CapyUiSender = ctk_runtime::state::UiSender<UiSnapshot, CapyUiEvent>;

#[cfg(test)]
pub(crate) fn test_ui_channel() -> (ctk_runtime::platform::LoopSlot, CapyUiSender, mpsc::Receiver<CapyUiMsg>) {
    use ctk_runtime::platform::{LoopHost, ThreadLoopHost, UI_STAGE};
    let slot = ThreadLoopHost::default().register(UI_STAGE, "ctk-ui").unwrap();
    let (tx, rx) = ctk_runtime::state::channel(slot.waker.clone());
    (slot, tx, rx)
}

pub type GalleryFileHandle = fn(&mut layer_host::gallery::OpenedGalleryFile) -> Option<ctk_runtime::services::FileHandle>;

pub trait HostServices: Send + Sync + 'static {
    fn init_process(&self) {}
    fn platform(&self) -> layer_ui::Platform {
        layer_ui::Platform::Gtk
    }
    fn canvas_platform(&self) -> layer_canvas_host::platform::CanvasPlatform;
    fn workspace_store(&self) -> Option<layer_workspace::HostStore>;
    fn workspace_import_payload(&self, file: &ctk_runtime::services::FileHandle) -> layer_workspace::ImportPayload {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(path) = file.local_path() {
                return layer_workspace::ImportPayload::Path(path.to_string_lossy().into_owned());
            }
            #[derive(Debug)]
            struct HandleImportSource(ctk_runtime::services::FileHandle);
            impl layer_workspace::ImportSource for HandleImportSource {
                fn read_bounded(&self, limit: usize) -> Result<Vec<u8>, layer_workspace::StoreError> {
                    use std::io::Read;
                    let mut buf = Vec::new();
                    let reader = self
                        .0
                        .read()
                        .map_err(|e| layer_workspace::StoreError::new(layer_workspace::ErrorKind::Unavailable, e.to_string()))?;
                    let read = reader
                        .take(limit as u64 + 1)
                        .read_to_end(&mut buf)
                        .map_err(|e| layer_workspace::StoreError::new(layer_workspace::ErrorKind::Unavailable, e.to_string()))?;
                    if read > limit {
                        return Err(layer_workspace::StoreError::invalid("The package exceeds the supported size."));
                    }
                    Ok(buf)
                }
            }
            layer_workspace::ImportPayload::Handle(Arc::new(HandleImportSource(file.clone())))
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = file;
            layer_workspace::ImportPayload::Detached
        }
    }
    fn workspace_owner(&self) -> layer_workspace::Owner {
        layer_workspace::Owner::fresh()
    }
    fn system_status(&self) -> Option<SystemStatus>;
    fn crash_facts(&self) -> Option<fn() -> layer_host::crash_report::System> { None }
    fn window_control_order(&self) -> Option<ctk::WindowControlOrder> { None }
    fn storage_roots(&self) -> Result<Option<layer_host::StorageRoots>, String> {
        Ok(None)
    }
    fn settings_store(&self) -> Result<Option<layer_host::SettingsStore>, String> {
        Ok(None)
    }
    fn export_presets(&self) -> Result<Option<layer_host::ExportPresetStore>, String> {
        self.storage_roots().map(layer_host::ExportPresetStore::in_roots)
    }
    fn paper_store(&self) -> Result<Option<layer_host::PaperStore>, String> {
        self.storage_roots().map(layer_host::PaperStore::in_roots)
    }
    fn font_store(&self) -> Result<Option<layer_host::FontStore>, String> {
        self.storage_roots().map(layer_host::FontStore::in_roots)
    }
    fn device_fonts(&self) -> Option<layer_host::DeviceFonts> {
        None
    }
    fn packaged_files(&self) -> Option<layer_host::PackagedFiles> {
        None
    }
    fn wants_launch_probe(&self) -> bool {
        false
    }
    fn on_launch_probe(&self, _probe: LaunchProbeInfo) {}
    fn remember_theme(&self, _theme: layer_ui::Theme) {}
    fn on_latency_trace(&self, _trace: &layer_canvas_host::frame_record::FrameRecorder) {}
    fn photo_decoder(&self) -> layer_host::photo_reader::Decoder { layer_host::photo_reader::local }
    fn photo_layers_decoder(&self) -> layer_host::photo_reader::LayeredDecoder { layer_host::photo_reader::local_layers }
    fn photo_preview_decoder(&self) -> layer_host::photo_reader::PreviewDecoder { layer_host::photo_reader::local_preview }
    fn gallery_file_handle(&self) -> GalleryFileHandle { |_| None }
    fn starter_drawings(&self) -> &'static [layer_ui::gallery::StarterDrawing] { &layer_ui::gallery::STARTER_DRAWINGS }
    fn downloads_dir(&self) -> Option<PathBuf> { None }
    fn gallery_backend(&self, roots: Option<&layer_host::StorageRoots>) -> Option<Arc<dyn layer_host::gallery::GalleryBackend>> {
        roots.and_then(default_gallery_backend)
    }
    fn watch_gallery(
        &self,
        _roots: &[PathBuf],
        _wake: GalleryWatchWake,
    ) -> Option<GalleryWatchGuard> {
        None
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub type GalleryWatchWake = Arc<dyn Fn() + Send + Sync>;
#[cfg(target_arch = "wasm32")]
pub type GalleryWatchWake = Arc<dyn Fn()>;

#[cfg(not(target_arch = "wasm32"))]
pub type GalleryWatchGuard = Box<dyn Send + Sync>;
#[cfg(target_arch = "wasm32")]
pub type GalleryWatchGuard = Box<dyn std::any::Any>;

pub(crate) fn default_gallery_backend(
    roots: &layer_host::StorageRoots,
) -> Option<Arc<dyn layer_host::gallery::GalleryBackend>> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let fallback_path = roots.fallback_gallery();
        let primary_path = roots
            .test_gallery_override()
            .unwrap_or_else(|| fallback_path.clone());
        let mut folders = vec![layer_host::gallery::GalleryFolderRoot {
            id: layer_ui::gallery::FolderId::primary(),
            role: layer_ui::gallery::FolderRole::Primary,
            kind: layer_ui::gallery::GalleryFolderKind::OnDevice,
            path: primary_path.clone(),
            access_override: None,
        }];
        if fallback_path != primary_path {
            folders.push(layer_host::gallery::GalleryFolderRoot {
                id: layer_ui::gallery::FolderId::fallback(),
                role: layer_ui::gallery::FolderRole::Fallback,
                kind: layer_ui::gallery::GalleryFolderKind::OnDevice,
                path: fallback_path,
                access_override: None,
            });
        }
        let cache = layer_host::gallery::ThumbnailCache::new(roots.thumbnails());
        Some(Arc::new(layer_host::gallery::NativeGalleryBackend::new(folders, cache).with_trash_root(roots.gallery_trash())))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = roots;
        None
    }
}

pub struct FrameClockAdapter(pub Arc<FrameClock>);

impl PresentationClock for FrameClockAdapter {
    fn refresh(&self) -> Option<u64> {
        self.0.refresh()
    }

    fn next_presentation(&self, now_ns: u64) -> Option<u64> {
        self.0.next_presentation(now_ns)
    }

    fn observe(&self, presented_ns: u64, refresh_ns: u64) {
        self.0.observe(presented_ns, refresh_ns);
    }

    fn observe_target(&self, target: ctk_runtime::pacing::FrameTarget) {
        self.0.observe_target(target.expected_present_ns, target.deadline_ns, target.period_ns);
    }
}

struct NavigatorHostState {
    slot: layer_canvas_host::render_thread::NavigatorSlot,
    generation: u64,
    demand: bool,
    published: Option<layer_canvas_host::render_thread::PublishedNavigator>,
    published_revision: u64,
    handoff: Option<layer_canvas_host::render_thread::PublishedNavigator>,
    handoff_revision: u64,
}

impl NavigatorHostState {
    fn new(slot: layer_canvas_host::render_thread::NavigatorSlot) -> Self {
        Self {
            slot,
            generation: 1,
            demand: false,
            published: None,
            published_revision: 0,
            handoff: None,
            handoff_revision: 0,
        }
    }

    fn live_changed(&self, live: &layer_canvas_host::render_thread::PublishedNavigator) -> bool {
        self.published.as_ref().is_none_or(|prev| {
            prev.generation != live.generation
                || prev.revision != live.revision
                || prev.texture != live.texture
                || prev.document_extent != live.document_extent
        })
    }

    fn peek_live(&self) -> Option<layer_canvas_host::render_thread::PublishedNavigator> {
        let generation = self.generation;
        self.slot
            .lock()
            .ok()
            .and_then(|nav| nav.clone())
            .filter(|nav| nav.generation == generation)
    }

    fn consume_live(&mut self) -> Option<layer_canvas_host::render_thread::PublishedNavigator> {
        let live = self.peek_live()?;
        if self.live_changed(&live) {
            self.published_revision = self.published_revision.wrapping_add(1).max(1);
            self.published = Some(live.clone());
        }
        self.handoff = None;
        Some(live)
    }

    fn reset(&mut self, clear_demand: bool) -> u64 {
        if clear_demand {
            self.demand = false;
        }
        self.published = None;
        self.handoff = None;
        if let Ok(mut nav) = self.slot.lock() {
            *nav = None;
        }
        self.generation = self.generation.wrapping_add(1).max(1);
        self.generation
    }
}

pub struct SharedHostTextures {
    navigator: Mutex<NavigatorHostState>,
    extras: Mutex<std::collections::HashMap<u64, (wgpu::Texture, u64)>>,
}

impl SharedHostTextures {
    pub fn new(navigator: layer_canvas_host::render_thread::NavigatorSlot) -> Self {
        Self {
            navigator: Mutex::new(NavigatorHostState::new(navigator)),
            extras: Mutex::new(std::collections::HashMap::new()),
        }
    }

    pub fn navigator_generation(&self) -> u64 {
        self.navigator.lock().map_or(0, |state| state.generation)
    }

    pub fn navigator_snapshot_state(&self) -> (u64, Option<layer_ui::NavigatorHandoff>) {
        self.navigator.lock().map_or((0, None), |state| {
            (
                state.generation,
                state
                    .handoff
                    .as_ref()
                    .filter(|h| !h.document_extent.contains(&0))
                    .map(|h| layer_ui::NavigatorHandoff {
                        texture_id: layer_ui_kit::components::charts::navigator_stand_in_texture_id(h.generation),
                        document_size: h.document_extent,
                    }),
            )
        })
    }

    pub fn has_navigator_image(&self) -> bool {
        self.navigator
            .lock()
            .is_ok_and(|state| state.published.is_some() || state.handoff.is_some())
    }

    pub fn set_navigator_demand(&self, active: bool) -> u64 {
        if !active {
            return self.reset_navigator(true);
        }
        let Ok(mut state) = self.navigator.lock() else {
            return 0;
        };
        state.demand = true;
        state.generation
    }

    pub fn reset_navigator(&self, clear_demand: bool) -> u64 {
        let Ok(mut state) = self.navigator.lock() else {
            return 0;
        };
        state.reset(clear_demand)
    }

    pub fn replace_navigator(
        &self,
        slot: layer_canvas_host::render_thread::NavigatorSlot,
        retain_handoff: bool,
    ) -> (u64, bool) {
        let Ok(mut state) = self.navigator.lock() else {
            return (0, false);
        };
        let generation = state.generation;
        let previous = state.published.take().filter(|nav| nav.generation == generation);
        state.slot = slot;
        state.generation = generation.wrapping_add(1).max(1);
        if retain_handoff && state.demand {
            if let Some(previous) = previous {
                state.handoff_revision = state.published_revision;
                state.handoff = Some(previous);
            }
        } else {
            state.handoff = None;
        }
        (state.generation, state.handoff.is_some())
    }

    pub fn published_navigator_revision(&self) -> Option<(u64, u64)> {
        let state = self.navigator.lock().ok()?;
        let generation = state.generation;
        let nav = state.slot.lock().ok()?;
        let nav = nav.as_ref().filter(|nav| nav.generation == generation)?;
        Some((nav.generation, nav.revision))
    }

    pub fn set_extra(&self, id: u64, texture: wgpu::Texture) {
        if let Ok(mut extras) = self.extras.lock() {
            let revision = extras.get(&id).map_or(1, |(_, rev)| rev.wrapping_add(1).max(1));
            extras.insert(id, (texture, revision));
        }
    }

    pub fn clear_extras(&self) {
        if let Ok(mut extras) = self.extras.lock() {
            extras.clear();
        }
    }

    pub fn remove_extra(&self, id: u64) {
        if let Ok(mut extras) = self.extras.lock() {
            extras.remove(&id);
        }
    }
}

impl ctk_runtime::platform::HostTextureSource for SharedHostTextures {
    fn latest(&self) -> Vec<ctk_runtime::platform::HostTexture> {
        let mut out = Vec::new();
        if let Ok(mut state) = self.navigator.lock() {
            if let Some(navigator) = state.consume_live() {
                out.push(ctk_runtime::platform::HostTexture {
                    id: layer_ui_kit::components::charts::navigator_live_texture_id(navigator.generation),
                    texture: navigator.texture,
                    revision: state.published_revision,
                });
            }
            if let Some(published) = state.published.as_ref() {
                out.push(ctk_runtime::platform::HostTexture {
                    id: layer_ui_kit::components::charts::navigator_stand_in_texture_id(published.generation),
                    texture: published.texture.clone(),
                    revision: state.published_revision,
                });
            } else if let Some(handoff) = state.handoff.as_ref() {
                out.push(ctk_runtime::platform::HostTexture {
                    id: layer_ui_kit::components::charts::navigator_stand_in_texture_id(handoff.generation),
                    texture: handoff.texture.clone(),
                    revision: state.handoff_revision,
                });
            }
        }
        if let Ok(extras) = self.extras.lock() {
            for (&id, (texture, revision)) in extras.iter() {
                out.push(ctk_runtime::platform::HostTexture {
                    id,
                    texture: texture.clone(),
                    revision: *revision,
                });
            }
        }
        out
    }

    fn revisions(&self) -> Vec<(u64, u64)> {
        let mut out = Vec::new();
        if let Ok(state) = self.navigator.lock() {
            if let Some(live) = state.peek_live() {
                let revision = if state.live_changed(&live) {
                    state.published_revision.wrapping_add(1).max(1)
                } else {
                    state.published_revision
                };
                out.push((
                    layer_ui_kit::components::charts::navigator_live_texture_id(live.generation),
                    revision,
                ));
                out.push((
                    layer_ui_kit::components::charts::navigator_stand_in_texture_id(live.generation),
                    revision,
                ));
            } else if let Some(published) = state.published.as_ref() {
                out.push((
                    layer_ui_kit::components::charts::navigator_stand_in_texture_id(published.generation),
                    state.published_revision,
                ));
            } else if let Some(handoff) = state.handoff.as_ref() {
                out.push((
                    layer_ui_kit::components::charts::navigator_stand_in_texture_id(handoff.generation),
                    state.handoff_revision,
                ));
            }
        }
        if let Ok(extras) = self.extras.lock() {
            for (&id, (_, revision)) in extras.iter() {
                out.push((id, *revision));
            }
        }
        out
    }
}

fn pixel_rects(rects: &[ctk_scene::PixelRect]) -> Vec<[u32; 4]> {
    rects.iter().map(|rect| [rect.x, rect.y, rect.width, rect.height]).collect()
}

struct CachedComposedChrome {
    backdrop: Arc<ctk_render::ChromeBackdrop>,
    state: Arc<layer_canvas_host::composed::ComposedChromeState>,
}

pub struct ComposedUi {
    chrome: Arc<ctk_render::ComposedChrome>,
    cached: Mutex<Option<CachedComposedChrome>>,
}

impl ComposedUi {
    pub fn new(chrome: Arc<ctk_render::ComposedChrome>) -> Self {
        Self {
            chrome,
            cached: Mutex::new(None),
        }
    }
}

impl layer_canvas_host::composed::ComposedLayer for ComposedUi {
    fn composes(&self) -> bool { true }
    fn owns_chrome(&self) -> bool { true }
    fn canvas_idle(&self) -> bool { self.chrome.canvas_idle() }
    fn canvas_hidden(&self) -> bool { self.chrome.canvas_hidden() }
    fn uses_glass(&self) -> bool { self.chrome.uses_glass() }
    fn wake_ui(&self) { self.chrome.wake_ui(); }

    fn latest(&self) -> Option<layer_canvas_host::composed::ComposedFrame> {
        self.chrome.latest().map(|frame| {
            let chrome = frame.backdrop.as_ref().map(|b| {
                let mut guard = self.cached.lock().unwrap();
                if let Some(cached) = guard.as_ref() && Arc::ptr_eq(&cached.backdrop, b) {
                    return Arc::clone(&cached.state);
                }
                #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "ComposedChromeState uses Arc across native threads while Wasm textures are single-threaded"))]
                let state = Arc::new(layer_canvas_host::composed::ComposedChromeState {
                    revision: b.revision,
                    surround: b.surround,
                    backdrops: b.regions.iter().map(mask_to_region).collect(),
                    elevated_backdrops: b.elevated.iter()
                        .map(|layer| layer.iter().map(mask_to_region).collect())
                        .collect(),
                    style: layer_render_wgpu::BackdropBlurStyle {
                        levels: b.blur_levels,
                        offset: b.blur_offset,
                    },
                    still: b.still.clone(),
                    blurs_artwork: b.blurs_artwork,
                });
                *guard = Some(CachedComposedChrome {
                    backdrop: Arc::clone(b),
                    state: Arc::clone(&state),
                });
                state
            });
            let elevated = frame.elevated.iter()
                .map(|layer| layer_canvas_host::composed::ElevatedComposedLayer {
                    texture: layer.texture.clone(),
                    coverage: pixel_rects(&layer.coverage),
                })
                .collect();
            layer_canvas_host::composed::ComposedFrame {
                coverage: pixel_rects(&frame.coverage),
                elevated,
                glass_fallbacks: frame.glass_fallbacks.iter().map(|f| (mask_shape_to_region(f.shape), f.color)).collect(),
                chrome,
                covers_canvas: frame.covers_canvas,
                hides_content: frame.hides_content,
                texture: frame.texture.clone(),
                geometry: frame.geometry,
                turned_at: frame.turned_at,
                physical: frame.physical,
                scale: frame.scale,
                corner_radius: frame.corner_radius,
                revision: frame.revision,
                feedback: frame.feedback,
                #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "Composed frame leases use Arc across native threads while Wasm textures are single-threaded"))]
                lease: Some(Arc::new(ChromeFrameLease(frame))),
            }
        })
    }

    fn damage_since(&self, shown: u64, frame: &layer_canvas_host::composed::ComposedFrame) -> layer_canvas_host::composed::ComposedDamage {
        let dmg = self.chrome.damage_since(shown, frame.revision, [frame.texture.width(), frame.texture.height()], frame.elevated.len());
        layer_canvas_host::composed::ComposedDamage {
            base: pixel_rects(&dmg.base),
            elevated: dmg.elevated.iter().map(|layer| pixel_rects(layer)).collect(),
        }
    }

    fn commit(&self, frame: &layer_canvas_host::composed::ComposedFrame, physical: [u32; 2]) {
        if self.chrome.mark_committed(frame.revision)
            && let Some(lease) = &frame.lease
        {
            lease.commit();
        }
        self.chrome.commit_configure(frame.geometry, physical);
        self.chrome.request_feedback(frame.feedback);
    }

    #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "Present callbacks use Arc across native threads while Wasm callbacks are single-threaded"))]
    fn present_with(&self, present: Arc<dyn layer_canvas_host::composed::PresentLayer>) {
        self.chrome.present_with(Arc::new(move || present()));
    }

    fn overlay(&self, device: &wgpu::Device, format: wgpu::TextureFormat, color: layer_render_wgpu::SdrSurfaceColor, quarter_turns: u32)
        -> Box<dyn layer_canvas_host::composed::ComposedOverlay> {
        Box::new(UiOverlay(self.chrome.overlay(device, format, chrome_space(color), quarter_turns)))
    }

    fn canvas_gpu_opened(&self, adapter: &wgpu::Adapter, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.chrome.open_canvas_gpu(Ok(ctk_render::CanvasGpu { adapter: adapter.clone(), device: device.clone(), queue: queue.clone() }));
    }

    fn canvas_gpu_failed(&self, error: &str) { self.chrome.open_canvas_gpu(Err(error.to_owned())); }

    fn canvas_gpu_lost(&self) { self.chrome.canvas_gpu_lost(); }
}

struct ChromeFrameLease(ctk_render::ChromeFrame);

impl layer_canvas_host::composed::FrameLease for ChromeFrameLease {
    fn commit(&self) {
        self.0.commit();
    }
}

struct UiOverlay(ctk_render::ChromeOverlay);

fn chrome_space(color: layer_render_wgpu::SdrSurfaceColor) -> ctk_render::SurfaceColorSpace {
    use ctk_render::SurfaceColorSpace as Out;
    use layer_render_wgpu::SdrSurfaceColor as In;
    match color {
        In::Srgb => Out::Srgb,
        In::DisplayP3 => Out::DisplayP3,
        In::ExtendedLinearSrgb => Out::ExtendedLinearSrgb,
        In::ExtendedSrgb => Out::ExtendedSrgb,
        In::WindowsScrgb => Out::WindowsScrgb,
        In::Bt2100Pq => Out::Bt2100Pq,
    }
}

impl layer_canvas_host::composed::ComposedOverlay for UiOverlay {
    fn targets(&self, format: wgpu::TextureFormat, color: layer_render_wgpu::SdrSurfaceColor, quarter_turns: u32) -> bool {
        self.0.targets(format, chrome_space(color), quarter_turns)
    }

    fn bind(&mut self, device: &wgpu::Device, texture: &wgpu::Texture) -> Option<(wgpu::RenderPipeline, wgpu::BindGroup)> {
        self.0.bind(device, texture)
    }

    fn bind_elevated(&mut self, device: &wgpu::Device, layer: usize, texture: &wgpu::Texture) -> Option<(wgpu::RenderPipeline, wgpu::BindGroup)> {
        self.0.bind_elevated(device, layer, texture)
    }

    fn retain_elevated(&mut self, count: usize) {
        self.0.retain_elevated(count);
    }

    fn to_buffer(&self, [x, y, width, height]: [u32; 4], texture: &wgpu::Texture) -> [u32; 4] {
        let rect = self.0.to_buffer(ctk_scene::PixelRect { x, y, width, height }, texture);
        [rect.x, rect.y, rect.width, rect.height]
    }
}

fn mask_shape_to_region(shape: ctk_render::BackdropMaskShape) -> BackdropRegion {
    match shape {
        ctk_render::BackdropMaskShape::Rounded { bounds, radii, circle } => BackdropRegion::rounded(bounds, radii, if circle { BackdropRegion::CIRCULAR } else { BackdropRegion::SQUIRCLE }),
        ctk_render::BackdropMaskShape::Superellipse { bounds } => BackdropRegion::superellipse(bounds),
        ctk_render::BackdropMaskShape::Triangle { points, exterior } => BackdropRegion::triangle(points, exterior),
        ctk_render::BackdropMaskShape::Arc { center, radius, band, start, sweep, round_caps } => BackdropRegion::arc(center, radius, band, start, sweep).with_round_caps(round_caps),
        ctk_render::BackdropMaskShape::Rail { bounds, center_x_dp, travel_y_dp, thumb_y_dp, rail_scale, px_per_dp, tapered } => {
            BackdropRegion::rail(bounds, center_x_dp, travel_y_dp, thumb_y_dp, rail_scale, px_per_dp, tapered)
        }
    }
}

pub(crate) fn mask_to_region(mask: &ctk_render::BackdropMask) -> BackdropRegion {
    let mut r = mask_shape_to_region(mask.shape)
        .with_strength(mask.strength)
        .with_probe(mask.probe)
        .with_mesh_id(mask.mesh_id);
    if mask.clip_rect[2] > 0.0 && mask.clip_rect[3] > 0.0 {
        let clip_shape = match mask.clip_shape {
            ctk_scene::ShapeKind::Superellipse => BackdropRegion::CLIP_SUPERELLIPSE,
            ctk_scene::ShapeKind::Squircle | ctk_scene::ShapeKind::Circle => BackdropRegion::CLIP_SQUIRCLE,
        };
        r = r.with_clip(mask.clip_rect, mask.clip_radii).with_clip_shape(clip_shape);
    }
    mask.contrast.map_or(r, |c| r.with_contrast(c.rule(), c.options()))
}

pub struct CapyGpuFactory(pub layer_canvas_host::platform::CanvasPlatform);

impl GpuBackendFactory for CapyGpuFactory {
    fn create_instance(&self) -> wgpu::Instance {
        self.0.create_instance()
    }
}

pub struct CapyActionSink {
    owner: OwnerSender,
}

impl CapyActionSink {
    pub fn new(owner: OwnerSender) -> Self {
        Self { owner }
    }
}

impl ActionSink<CapyAction> for CapyActionSink {
    fn send_action(&self, action: CapyAction) {
        self.owner.send(action.0);
    }

    fn on_request_close(&self) {
        self.owner.send(OwnerMsg::WindowCloseRequested);
    }
}

fn to_contact_phase(phase: PointerPhase) -> ContactPhase {
    match phase {
        PointerPhase::Down => ContactPhase::Down,
        PointerPhase::Move => ContactPhase::Move,
        PointerPhase::Up => ContactPhase::Up,
        PointerPhase::Cancel | PointerPhase::Leave => ContactPhase::Cancel,
    }
}

fn to_touch_cancel_reason(reason: ctk_runtime::router::TouchCancelReason) -> layer_ui::TouchCancelReason {
    match reason {
        ctk_runtime::router::TouchCancelReason::Rollback => layer_ui::TouchCancelReason::Rollback,
        ctk_runtime::router::TouchCancelReason::KeepView => layer_ui::TouchCancelReason::KeepView,
        ctk_runtime::router::TouchCancelReason::Turn => layer_ui::TouchCancelReason::Turn,
    }
}

fn to_pointer_button(button: MouseButton) -> PointerButton {
    match button {
        MouseButton::Primary => PointerButton::Primary,
        MouseButton::Secondary => PointerButton::Secondary,
        MouseButton::Middle => PointerButton::Pan,
        MouseButton::Other => PointerButton::Other,
    }
}

fn hex_id(id: Option<u16>) -> Option<String> {
    id.map(|id| format!("{id:04x}"))
}

pub fn wayland_pen_device_info(device: &InputDevice) -> Arc<PenDeviceInfo> {
    let identity = &device.identity;
    let name = if identity.name.is_empty() { "Wayland Tablet" } else { &identity.name };
    let key = serde_json::json!([hex_id(identity.vendor), hex_id(identity.product), name, identity.serial, identity.hardware_id]);
    Arc::new(PenDeviceInfo {
        id: device.id,
        key: format!("gtk:{key}"),
        label: name.to_owned(),
        native_to_surface: TiltAxes::default(),
    })
}

pub fn headless_pen_device_info(device: &InputDevice) -> Arc<PenDeviceInfo> {
    Arc::new(PenDeviceInfo {
        id: device.id,
        key: "headless:pen".into(),
        label: if device.identity.name.is_empty() {
            "Headless Pen".into()
        } else {
            device.identity.name.to_string()
        },
        native_to_surface: TiltAxes::default(),
    })
}

pub fn screen_info(screen: ctk_runtime::state::ScreenMetrics) -> layer_ui::ScreenInfo {
    layer_ui::ScreenInfo { extent: screen.extent, ppi: screen.ppi.map(|ppi| ppi.round().max(1.0) as u32) }
}

pub fn win32_pen_device_info(device: &InputDevice) -> Arc<PenDeviceInfo> {
    Arc::new(PenDeviceInfo {
        id: device.id,
        key: device.identity.os_key.as_deref().map_or_else(|| "windows:pen".to_owned(), |pen_id| format!("windows:pen:{pen_id}")),
        label: String::new(),
        native_to_surface: TiltAxes::default(),
    })
}

pub(crate) use layer_ui_app::command_modifiers;

pub(crate) fn key_press_to_ui_input(
    key: &KeyPress,
    pressed: bool,
    modifiers: layer_ui::Modifiers,
    divider: Option<u32>,
) -> Option<layer_ui::UiInput> {
    let ctk::KeyName { name, latin } = key.name()?;
    let types_nothing = pressed && key.utf8.is_empty() && !key.modifiers.chorded() && name.chars().count() == 1;
    let (key, latin) = if types_nothing { (layer_ui::DEAD_KEY.into(), Some(name)) } else { (name, latin) };
    Some(layer_ui::UiInput::Key {
        key,
        latin,
        pressed,
        repeat: false,
        modifiers,
        editing: false,
        divider,
    })
}

fn input_geometry(presentation: Option<&ctk_runtime::state::PresentedHitSnapshot>) -> layer_ui_app::PresentedScene<'_> {
    presentation.map_or((0, None, None), |receipt| (
        receipt.scene_seq,
        Some(receipt.scroll_offsets.as_ref()),
        Some(receipt.transform_offsets.as_ref()),
    ))
}

pub(crate) fn undo_redo_shortcut(
    key: &KeyPress,
    settings: &Settings,
    platform: Platform,
) -> Option<bool> {
    let modifiers = command_modifiers(key.modifiers);
    let Some(layer_ui::UiInput::Key { key: name, latin, .. }) =
        key_press_to_ui_input(key, true, modifiers, None)
    else {
        return None;
    };
    let chord = KeyChord::new(shortcut_key(&name, latin.as_deref()), modifiers);
    for (command, redo) in [(CommandId::Undo, false), (CommandId::Redo, true)] {
        if settings
            .action_keys(&UiAction::Invoke { command }, platform)
            .contains(&chord)
        {
            return Some(redo);
        }
    }
    None
}

pub(crate) fn capture_language_shortcut(key: &KeyPress) -> bool {
    let modifiers = command_modifiers(key.modifiers);
    let Some(layer_ui::UiInput::Key { key: name, latin, .. }) = key_press_to_ui_input(key, true, modifiers, None) else {
        return false;
    };
    key.modifiers.primary() && key.modifiers.alt && key.modifiers.shift && shortcut_key(&name, latin.as_deref()).eq_ignore_ascii_case("l")
}

pub(crate) fn next_shipped_language(current: layer_ui::UiLanguage) -> layer_ui::UiLanguage {
    let shipped = layer_ui::localization::SHIPPED_LANGUAGES;
    let index = shipped.iter().position(|language| *language == current).map_or(0, |index| (index + 1) % shipped.len());
    shipped[index]
}

pub type PenInfoResolver = Arc<dyn Fn(&InputDevice) -> Arc<PenDeviceInfo> + Send + Sync>;
type ResolvedPen = (Arc<InputDevice>, Arc<PenDeviceInfo>);

pub struct CapyContentSink {
    owner: OwnerSender,
    pen_info_fn: PenInfoResolver,
    pen_info_cache: Mutex<std::collections::HashMap<u64, ResolvedPen>>,
}

impl CapyContentSink {
    pub fn new(
        owner: OwnerSender,
        pen_info_fn: PenInfoResolver,
    ) -> Self {
        Self {
            owner,
            pen_info_fn,
            pen_info_cache: Mutex::new(std::collections::HashMap::new()),
        }
    }

    fn resolve_pen_info(&self, device: &Arc<InputDevice>) -> Arc<PenDeviceInfo> {
        let mut cache = self.pen_info_cache.lock().unwrap();
        match cache.get(&device.id) {
            Some((known, info)) if known == device => Arc::clone(info),
            _ => {
                let info = (self.pen_info_fn)(device);
                cache.insert(device.id, (Arc::clone(device), Arc::clone(&info)));
                info
            }
        }
    }
}

impl ContentEventSink for CapyContentSink {
    fn on_content_event(&self, event: RoutedContentEvent) {
        match event {
            RoutedContentEvent::Pointer {
                id,
                phase,
                button,
                position_physical,
                time,
                dismiss_surfaces,
            } => {
                self.owner.send(OwnerMsg::Pointer {
                    id,
                    phase: to_contact_phase(phase),
                    button: to_pointer_button(button),
                    position_physical,
                    time,
                    dismiss_surfaces,
                });
            }
            RoutedContentEvent::PointerHover(hover) => {
                self.owner.send(OwnerMsg::PointerHover(hover.map(
                    |(pos, timestamp_ns)| PenEvent {
                        device_id: 1,
                        sequence: 0,
                        timestamp_ns,
                        view_revision: 0,
                        surface_position: Point {
                            x: pos[0],
                            y: pos[1],
                        },
                        pressure: 0.0,
                        tilt_radians: [0.0; 2],
                        twist_radians: 0.0,
                        distance: 0.0,
                        phase: PenPhase::Hover,
                        tool: ToolKind::Mouse,
                        flags: SampleFlags::PRIMARY,
                    },
                )));
            }
            RoutedContentEvent::Touch(contacts) => {
                self.owner.send(OwnerMsg::Touch(contacts.into_iter().map(|contact| crate::owner_state::CanvasTouch {
                    route: contact.route,
                    id: contact.id,
                    phase: to_contact_phase(contact.phase),
                    position_physical: contact.position_physical,
                    time: contact.time,
                    cancel_reason: to_touch_cancel_reason(contact.cancel_reason),
                    navigation_only: contact.navigation_only,
                    dismiss_surfaces: contact.dismiss_surfaces,
                }).collect()));
            }
            RoutedContentEvent::Pinch {
                phase,
                origin_physical,
                delta_physical,
                scale,
                rotation,
                time_ns,
                explicit_end,
            } => {
                self.owner.send(OwnerMsg::Pinch {
                    phase,
                    origin_physical,
                    delta_physical,
                    scale,
                    rotation,
                    time_ns,
                    explicit_end,
                });
            }
            RoutedContentEvent::TrackpadTouch { id, phase, position_physical, time_ns } => {
                self.owner.send(OwnerMsg::TrackpadTouch { id, phase: to_contact_phase(phase), position_physical, time_ns });
            }
            RoutedContentEvent::Scroll(scroll) => self.owner.send(OwnerMsg::Scroll(scroll)),
            RoutedContentEvent::StopScroll => self.owner.send(OwnerMsg::StopScroll),
            RoutedContentEvent::Contact { batch, dismiss_surfaces, .. } => {
                let info = self.resolve_pen_info(batch.device());
                self.owner.send(OwnerMsg::Contact { batch, info, dismiss_surfaces });
            }
            RoutedContentEvent::PenSurfaceContact { batch } => {
                let info = self.resolve_pen_info(batch.device());
                self.owner.send(OwnerMsg::PenSurfaceContact { batch, info });
            }
            RoutedContentEvent::PencilSettings(settings) => {
                self.owner.send(OwnerMsg::PencilSettings(settings));
            }
            RoutedContentEvent::PencilGesture { gesture, position_logical } => {
                self.owner.send(OwnerMsg::PencilGesture { gesture, position_logical });
            }
            RoutedContentEvent::Blur => {
                self.owner.send(OwnerMsg::Blur);
            }
            RoutedContentEvent::EndHeldPens => {
                self.owner.send(OwnerMsg::EndHeldPens);
            }
            RoutedContentEvent::ContentGeometry { layout } => {
                self.owner.send(OwnerMsg::CanvasGeometry { layout });
            }
            RoutedContentEvent::RequestClose(ctk_runtime::router::CloseKind::Request) => {
                self.owner.send(OwnerMsg::WindowCloseRequested);
            }
            RoutedContentEvent::RequestClose(ctk_runtime::router::CloseKind::Shutdown) => {
                self.owner.send(OwnerMsg::SessionShutdown);
            }
        }
    }
}

pub struct CapyCtkApp {
    host: WorkspaceHost,
    non_canvas_focus: Arc<AtomicBool>,
    status_visible: bool,
    preview_token: u64,
    preview_targets: (bool, Option<u32>, u64),
    pad_token: Option<u64>,
    pad_preset: Option<u32>,
    pad_serial: u64,
    pad_pending_notify: bool,
    tile_image_inflight: std::collections::HashSet<u64>,
    gallery_thumbs: Arc<[layer_ui::gallery::GalleryThumb]>,
    released_gallery_texture_gen: u64,
    waveform_revision: Option<u64>,
    navigator: Option<(u64, NavigatorOverviewSpec)>,
    filter_preview_demand: FilterPreviewDemand,
    filter_preview_dirty: bool,
    font_picture_demand: layer_ui_app::FontPictureDemand,
    chrome: Arc<CapyChrome>,
    owner: OwnerSender,
    env_dark_override: Option<bool>,
    owner_keys: Vec<KeyPress>,
    owner_repeat: Option<ctk::HeldKey>,
    key_modifiers: ctk::KeyModifiers,
    last_pointer: Option<([f32; 2], Option<ctk::PointerSource>)>,
    quick_menu_key_presses: Vec<(u32, String, [f32; 2], u64)>,
    quick_menu_pen_press: Option<(layer_ui::PenButton, [f32; 2], u64)>,
}

pub(crate) fn press_button_to_pen(button: content_input::PressButton) -> Option<layer_ui::PenButton> {
    match button {
        content_input::PressButton::Primary => None,
        content_input::PressButton::Middle => Some(layer_ui::PenButton::Primary),
        content_input::PressButton::Secondary => Some(layer_ui::PenButton::Secondary),
        content_input::PressButton::Other => Some(layer_ui::PenButton::Tertiary),
    }
}

impl CapyCtkApp {
    pub fn menu_live(&self) -> bool {
        self.host.menu_live()
    }

    pub fn new(non_canvas_focus: Arc<AtomicBool>, owner: OwnerSender, chrome: Arc<CapyChrome>) -> Self {
        let host = WorkspaceHost::new();
        Self {
            host,
            non_canvas_focus,
            status_visible: false,
            preview_token: 0,
            preview_targets: (false, None, 0),
            pad_token: None,
            pad_preset: None,
            pad_serial: 0,
            pad_pending_notify: false,
            tile_image_inflight: std::collections::HashSet::new(),
            gallery_thumbs: Arc::default(),
            released_gallery_texture_gen: 0,
            waveform_revision: None,
            navigator: None,
            filter_preview_demand: FilterPreviewDemand::default(),
            filter_preview_dirty: false,
            font_picture_demand: layer_ui_app::FontPictureDemand::default(),
            chrome,
            owner,
            env_dark_override: dark_theme_override_from_env(),
            owner_keys: Vec::new(),
            owner_repeat: None,
            key_modifiers: ctk::KeyModifiers::default(),
            last_pointer: None,
            quick_menu_key_presses: Vec::new(),
            quick_menu_pen_press: None,
        }
    }

    fn finish_quick_menu_hold(
        &mut self,
        source: layer_ui::QuickMenuHoldSource,
        start: [f32; 2],
        start_ns: u64,
        (current, pointer_source): ([f32; 2], Option<ctk::PointerSource>),
        now_ns: u64,
        outcome: &mut InputOutcome<CapyAction>,
    ) {
        if self.host.snapshot().is_none_or(|s| s.customization.quick_menu.is_none()) {
            return;
        }
        let busy = self.host.is_quick_menu_dragging_or_resizing();
        let policy = self.host.gesture_policy();
        let moved = !busy && policy.moved_past(start, current);
        let held_long = !busy && now_ns.saturating_sub(start_ns) >= policy.hold_ns();
        let pick = moved.then(|| self.host.quick_menu_pick_at(current, pointer_source)).flatten();
        let seq = self.host.next_action_seq();
        outcome.push_action(CapyAction(OwnerMsg::DispatchAsync {
            action: UiAction::QuickMenu {
                action: layer_ui::QuickMenuAction::ReleaseHold {
                    source,
                    pick: pick.map(Box::new),
                    moved,
                    held_long,
                },
            },
            seq,
            accepted_ns: now_ns,
            surface: None,
        }));
    }

    fn release_owner_key(&mut self, end: ctk::KeyEnd, input_ns: u64, now_ns: u64, outcome: &mut InputOutcome<CapyAction>) {
        self.owner_repeat.take_if(|held| {
            end == ctk::KeyEnd::Cancel
                || matches!(end, ctk::KeyEnd::Released(keysym) if ctk::keysym_eq_ignore_case(held.press.keysym, keysym))
        });
        match end {
            ctk::KeyEnd::Released(keysym) => {
                if let Some(pos) = self.quick_menu_key_presses.iter().position(|(sym, ..)| ctk::keysym_eq_ignore_case(*sym, keysym)) {
                    let (_, key, start, start_ns) = self.quick_menu_key_presses.swap_remove(pos);
                    let current = self.last_pointer.unwrap_or((start, None));
                    self.finish_quick_menu_hold(
                        layer_ui::QuickMenuHoldSource::Key { key },
                        start,
                        start_ns,
                        current,
                        now_ns,
                        outcome,
                    );
                }
                if let Some(index) = self.owner_keys.iter().position(|key| ctk::keysym_eq_ignore_case(key.keysym, keysym)) {
                    let key = KeyPress { modifiers: self.key_modifiers, ..self.owner_keys.swap_remove(index) };
                    outcome.push_action(CapyAction(OwnerMsg::Key { key, pressed: false, input_ns, divider: None }));
                }
            }
            ctk::KeyEnd::Cancel => {
                self.quick_menu_key_presses.clear();
                if !std::mem::take(&mut self.owner_keys).is_empty() {
                    outcome.push_action(CapyAction(OwnerMsg::ReleaseKeys));
                }
            }
        }
    }

    fn sync_pad_preset(&mut self) {
        let pad_preset = self.host.snapshot().and_then(|snap| snap.brush_settings.as_ref().filter(|view| view.available).map(|view| view.preset));
        if pad_preset != self.pad_preset {
            self.pad_preset = pad_preset;
            self.pad_serial = self.pad_serial.wrapping_add(1).max(1);
            self.pad_token = pad_preset.map(|preset| ctk::hash_key(("brush-pad", preset, self.pad_serial)).max(1));
            self.host.set_brush_pad(None);
            self.pad_pending_notify = true;
        }
    }

    fn sync_status_subscription(&mut self) {
        let visible = self.host.system_status_visible();
        if visible != self.status_visible {
            self.status_visible = visible;
            self.owner.send(OwnerMsg::SystemStatusVisible(visible));
        }
    }

    fn is_drawing_tab_focused(&self) -> bool {
        self.host.focused_a11y_node().is_some_and(|node| {
            node == DRAWING_TABS_NODE_ID
                || self.host.snapshot().is_some_and(|s| s.document.tabs.iter()
                    .any(|tab| drawing_tab_node_id(&tab.id) == node))
        })
    }

    #[cfg(test)]
    pub(crate) fn resident_brush_swatch_rev(&self, id: u32) -> Option<u64> {
        self.host.resident_brush_swatch_rev(id)
    }

    fn sync_content_focus(&self) {
        self.non_canvas_focus.store(self.host.focused_a11y_node().is_some_and(|node| node != DRAWING_CANVAS_NODE_ID), Ordering::Release);
    }

    fn convert_outcome(
        &mut self,
        out: UiEventOutcome,
        accepted_ns: u64,
    ) -> InputOutcome<CapyAction> {
        use layer_ui_app::SessionCommand;
        let dirty = AppDirty { rebuild: out.needs_rebuild, a11y: out.a11y_changed };
        let consumed = out.consumed;
        let ops = out.ops.into_iter().map(|op| op.map_action(|command| CapyAction(match command {
            SessionCommand::Ui { action, surface } => { let seq = self.host.next_action_seq(); self.host.bind_gallery_dispatch_seq(&action, seq); OwnerMsg::DispatchAsync { action, seq, accepted_ns, surface } }
            SessionCommand::Proof(action) => OwnerMsg::DispatchProofAsync { action, seq: self.host.next_action_seq(), accepted_ns },
            SessionCommand::SelectDrawingTab(id) => OwnerMsg::SelectDrawingTab(id),
            SessionCommand::CloseDrawingTab(id) => OwnerMsg::CloseDrawingTab(id),
            SessionCommand::ReorderDrawingTab { id, before_id } => OwnerMsg::ReorderDrawingTab { id, before_id },
            SessionCommand::DrawingTabOrderHistory { redo } => OwnerMsg::DrawingTabOrderHistory { redo },
            SessionCommand::StrokeRecording => OwnerMsg::StrokeRecording,
            SessionCommand::CrashReport => OwnerMsg::CrashReport,
            SessionCommand::RestartCanvas => OwnerMsg::RestartCanvas,
            SessionCommand::CloseConfirm(id, decision) => OwnerMsg::RespondDocumentClose { id, decision, reply: None },
            SessionCommand::WorkspaceCloseRecovery(discard) => OwnerMsg::RespondWorkspaceCloseRecovery { discard },
            SessionCommand::SessionRecovery(serial, choice) => OwnerMsg::RespondSessionRecovery { serial, choice },
            SessionCommand::CancelRequest(id) => OwnerMsg::CancelRequest(id),
            SessionCommand::Chrome { event, facts, viewport } => OwnerMsg::Chrome { event, facts, viewport },
        }))).collect();
        self.sync_content_focus();
        InputOutcome { ops, dirty, consumed }
    }
}

impl CtkApp for CapyCtkApp {
    type Snapshot = UiSnapshot;
    type Action = CapyAction;
    type Query = CapyUiEvent;

    fn ui_font(&self) -> Option<&'static ctk::style::text_measure::BundledFontFamily> {
        Some(&layer_ui_kit::UI_FONT)
    }

    fn corner_curve() -> ctk_scene::CornerCurve {
        layer_ui::CAPY_CORNER_CURVE
    }

    fn palm_config(&self) -> ctk_runtime::state::PresentedPalm {
        ctk_runtime::state::PresentedPalm {
            policy: self.host.palm_policy(),
            pen_seen: self.host.pen_seen(),
        }
    }

    fn initial_accessibility_tree(&self) -> accesskit::TreeUpdate {
        let mut root = accesskit::Node::new(accesskit::Role::Window);
        root.set_label("Capy Canvas");
        accesskit::TreeUpdate {
            nodes: vec![(ROOT_NODE_ID, root)],
            tree: Some(accesskit::TreeInfo::new(ROOT_NODE_ID)),
            tree_id: accesskit::TreeId::ROOT,
            focus: ROOT_NODE_ID,
        }
    }

    fn register_render_nodes(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &mut UiRenderer,
        ui_tx: &CapyUiSender,
    ) -> Vec<wgpu::Texture> {
        layer_ui_kit::color_shaders::register_capy_render_nodes(renderer);
        let proof_rgba = layer_ui::proof_panel::sdr_direction_texture(PROOF_DIAL_TEXTURE_EDGE);
        let proof_texture = upload_rgba_texture(
            device,
            queue,
            "ui proof dial",
            PROOF_DIAL_TEXTURE_EDGE,
            PROOF_DIAL_TEXTURE_EDGE,
            &proof_rgba,
        );
        let proof_view = proof_texture.create_view(&wgpu::TextureViewDescriptor::default());
        renderer.register_texture(device, TextureNamespace::ProofDial.texture_base(), &proof_view);
        let _ = ui_tx.send(UiMsg::TextureReady {
            key: PROOF_TEXTURE_KEY,
            texture_id: TextureNamespace::ProofDial.texture_base(),
        });
        vec![proof_texture]
    }

    fn handle_input(&mut self, input: AppInput) -> InputOutcome<CapyAction> {
        match input {
            AppInput::Pointer {
                phase,
                source,
                pos,
                viewport,
                modifiers,
                press_grant,
                presentation,
                popup_state,
                input_ns,
                now_ns,
                window_leave,
                palm,
            } => {
                if window_leave || phase == ctk::PointerPhase::Leave {
                    self.last_pointer = None;
                } else if pos.iter().all(|v| v.is_finite()) {
                    self.last_pointer = Some((pos, Some(source)));
                }
                let ev = PointerEvent::from_source(source, phase, pos, viewport, now_ns)
                    .with_device_ns(input_ns)
                    .with_window_leave(window_leave)
                    .with_palm(palm)
                    .with_modifiers(modifiers)
                    .with_press_grant(press_grant);
                let out = self.host.dispatch_pointer_routed(ev, input_geometry(presentation.as_deref()), popup_state);
                self.convert_outcome(out, now_ns)
            }
            AppInput::PointerSecondary {
                source,
                pos,
                modifiers,
                presentation,
                popup_state,
                input_ns: _,
                now_ns,
            } => {
                let out = self.host.secondary_click_routed(
                    ctk::SecondaryClickEvent { source, pos, modifiers, now_ns },
                    input_geometry(presentation.as_deref()),
                    popup_state,
                );
                self.convert_outcome(out, now_ns)
            }
            AppInput::PointerHover { pos, source, modifiers, input_ns: _, now_ns } => {
                self.last_pointer = pos.filter(|p| p.iter().all(|v| v.is_finite())).map(|p| (p, source));
                let out = self.host.pointer_hover_with(pos, source, modifiers, now_ns);
                self.convert_outcome(out, now_ns)
            }
            AppInput::PenButton { button, pos, canceled, now_ns, .. } => {
                let pen_source = Some(ctk::PointerSource::Pen { tool_id: 0 });
                let finite = pos.iter().all(|v| v.is_finite());
                let over_canvas = !canceled && finite && !self.host.pointer_hits_chrome(pos, pen_source);
                if finite && !canceled {
                    self.last_pointer = Some((pos, pen_source));
                }
                let mut outcome = InputOutcome::default();
                let held = (!canceled).then(|| press_button_to_pen(button)).flatten();
                if canceled {
                    self.quick_menu_pen_press = None;
                } else {
                    if let Some((prev_pen, start, start_ns)) = self.quick_menu_pen_press
                        && Some(prev_pen) != held
                    {
                        self.quick_menu_pen_press = None;
                        let current = if finite { pos } else { self.last_pointer.map_or(start, |(p, _)| p) };
                        self.finish_quick_menu_hold(
                            layer_ui::QuickMenuHoldSource::PenButton { button: prev_pen },
                            start,
                            start_ns,
                            (current, pen_source),
                            now_ns,
                            &mut outcome,
                        );
                    }
                    if let Some(pen_btn) = held && self.quick_menu_pen_press.is_none() {
                        let start = if finite { pos } else { self.last_pointer.map_or([0.0, 0.0], |(p, _)| p) };
                        self.quick_menu_pen_press = Some((pen_btn, start, now_ns));
                    }
                }
                outcome.push_action(CapyAction(OwnerMsg::PenButton {
                    held,
                    origin: over_canvas.then_some(pos),
                }));
                outcome
            }
            AppInput::Scroll { pos, delta, gesture, modifiers, presentation, input_ns, now_ns } => {
                let scroll = ctk::ScrollInput::new(pos, delta, now_ns).with_modifiers(modifiers).with_gesture(gesture, input_ns);
                let out = self.host.scroll_event_for_sample(scroll, input_geometry(presentation.as_deref()));
                self.convert_outcome(out, now_ns)
            }
            AppInput::Key { key: ctk::KeyEvent::Modifiers(modifiers), .. } => {
                self.key_modifiers = modifiers;
                self.host.update_key_modifiers(modifiers);
                InputOutcome::default()
            }
            AppInput::Key { key: ctk::KeyEvent::End(end), input_ns, now_ns } => {
                let out = self.host.end_key(end, now_ns);
                let mut outcome = self.convert_outcome(out, now_ns);
                self.release_owner_key(end, input_ns, now_ns, &mut outcome);
                outcome
            }
            AppInput::Key { key: ctk::KeyEvent::Press { key, phase }, input_ns, now_ns } => {
                let taken = self.host.control_takes_key(&key);
                let out = self.host.key_press(&key, phase, now_ns);
                let consumed = out.consumed;
                let mut outcome = self.convert_outcome(out, now_ns);
                if !consumed && !taken {
                    let tab_history = self.is_drawing_tab_focused().then(|| {
                        let platform = self.host.platform();
                        match self.host.snapshot() {
                            Some(snap) => {
                                undo_redo_shortcut(&key, &snap.settings.settings, snap.settings.platform)
                            }
                            None => undo_redo_shortcut(&key, &Settings::default(), platform),
                        }
                    }).flatten();
                    if let Some(redo) = tab_history {
                        outcome.push_action(CapyAction(OwnerMsg::DrawingTabOrderHistory { redo }));
                        outcome.consumed = true;
                    } else {
                        if !self.owner_keys.iter().any(|held| ctk::keysym_eq_ignore_case(held.keysym, key.keysym)) {
                            if phase == ctk::KeyPhase::Repeat { return outcome; }
                            self.owner_keys.push(key.clone());
                        }
                        if let ctk::KeyPhase::Down(repeat) = phase {
                            self.owner_repeat = repeat.map(|repeat| ctk::HeldKey::new(&key, Some(repeat), now_ns));
                            if let Some(ctk::KeyName { name, latin }) = key.name() {
                                let k = layer_ui::shortcut_key(&name, latin.as_deref()).to_ascii_lowercase();
                                let canonical = layer_ui::KeyChord::new(&k, layer_ui::Modifiers::default()).key;
                                let start = self.last_pointer.map_or([0.0, 0.0], |(p, _)| p);
                                if let Some(existing) = self.quick_menu_key_presses.iter_mut().find(|(sym, ..)| ctk::keysym_eq_ignore_case(*sym, key.keysym)) {
                                    *existing = (key.keysym, canonical, start, now_ns);
                                } else {
                                    self.quick_menu_key_presses.push((key.keysym, canonical, start, now_ns));
                                }
                            }
                        }
                        outcome.push_action(CapyAction(OwnerMsg::Key { key, pressed: true, input_ns, divider: self.host.focused_divider() }));
                    }
                }
                outcome
            }
            AppInput::Ime { ime, input_ns: _, now_ns } => {
                let out = self.host.ime_event(&ime, now_ns);
                self.convert_outcome(out, now_ns)
            }
            AppInput::PasteText { node, text, now_ns } => {
                let out = self.host.paste_text(node, text, now_ns);
                self.convert_outcome(out, now_ns)
            }
            AppInput::MenuGesture { generation, rows_id, gesture, input_ns, now_ns } => {
                match gesture {
                    ctk_runtime::state::PopupGesture::Scroll { pos, delta_y } => {
                        let changed = self.host.menu_scroll(generation, rows_id, pos, delta_y);
                        AppDirty { rebuild: changed, a11y: changed }.into()
                    }
                    ctk_runtime::state::PopupGesture::Touch { source, phase, row, pos, palm } => {
                        let out = self.host.menu_touch((generation, rows_id, row), source, phase, pos, [input_ns, now_ns], palm);
                        self.convert_outcome(out, now_ns)
                    }
                }
            }
            AppInput::MenuMotion { generation, pos, now_ns } => {
                let changed = self.host.menu_pointer_motion(generation, pos, now_ns);
                AppDirty { rebuild: changed, a11y: changed }.into()
            }
            AppInput::MenuClick { generation, rows_id, row, pos, now_ns, .. } => {
                let out = self.host.menu_pointer_click(generation, rows_id, row, pos);
                self.convert_outcome(out, now_ns)
            }
            AppInput::SurfacesDismissed { ids, now_ns } => {
                let out = self.host.dismiss_surfaces(&ids, now_ns);
                self.convert_outcome(out, now_ns)
            }
            AppInput::PopupDismissed { slot: PopupSlot::Tooltip, .. } => {
                AppDirty { a11y: self.host.close_tooltip_popup(), ..Default::default() }.into()
            }
            AppInput::EdgeClaimBegin { claim, viewport, presentation, now_ns } => {
                let (scene_seq, captured, _) = input_geometry(Some(presentation.as_ref()));
                let out = self.host.begin_edge_claim(claim, viewport, scene_seq, captured, now_ns);
                self.convert_outcome(out, now_ns)
            }
            AppInput::Drop { input: DropInput { phase, position_logical, kinds, payload, feedback, .. }, presentation, now_ns } => {
                let drag = match phase {
                    _ if !kinds.contains(DataKinds::FILES) => FileDrag::Leave,
                    DropPhase::Enter | DropPhase::Move => FileDrag::Hover,
                    DropPhase::Leave => FileDrag::Leave,
                    DropPhase::Drop => FileDrag::Drop,
                };
                let files = payload.map(|payload| payload.files);
                let names = files.as_ref().map(|files| files.iter().map(|file| file.name()).collect::<Vec<_>>());
                let scene = input_geometry(presentation.as_deref());
                let (out, hint) = self.host.file_drag(drag, position_logical, names.as_deref(), presentation.is_some().then_some(scene));
                if matches!(phase, DropPhase::Enter | DropPhase::Move) { feedback.decide(hint.as_ref().is_some_and(|hint| hint.accepted)); }
                let mut outcome = self.convert_outcome(out, now_ns);
                if let (FileDrag::Drop, Some(hint), Some(files)) = (drag, hint, files.filter(|files| !files.is_empty())) {
                    outcome.ops.push(OutcomeOp::Action(CapyAction(OwnerMsg::FileDrop { files, target: hint.target, position_logical })));
                    outcome.consumed = true;
                }
                outcome
            }
            AppInput::ContentFocus { now_ns } => {
                let out = self.host.focus_canvas(now_ns);
                let mut outcome = self.convert_outcome(out, now_ns);
                outcome.push_action(CapyAction(OwnerMsg::ContentFocusSettled));
                outcome
            }
            AppInput::WindowFocus { focused, now_ns } => {
                let mut out = if focused { UiEventOutcome::default() } else { self.host.end_key(ctk::KeyEnd::Cancel, now_ns) };
                if !focused {
                    self.host.dismiss_all_popups(&mut out);
                    if let Some(finish) = self.host.finish_canvas_text_word(now_ns) {
                        out.ops.extend(finish.ops);
                        out.consumed |= finish.consumed;
                        out.needs_rebuild |= finish.needs_rebuild;
                        out.ime_changed |= finish.ime_changed;
                    }
                }
                out.needs_rebuild |= self.host.set_window_active(focused);
                let mut outcome = self.convert_outcome(out, now_ns);
                if focused {
                    outcome.push_action(CapyAction(OwnerMsg::WindowActivated));
                } else {
                    self.owner_keys.clear();
                    self.owner_repeat = None;
                    self.quick_menu_key_presses.clear();
                    self.quick_menu_pen_press = None;
                }
                outcome
            }
            AppInput::AccessibilityAction { request, now_ns } => {
                let out = self.host.apply_accessibility_action(request, now_ns);
                self.convert_outcome(out, now_ns)
            }
            AppInput::BackGesture { phase, now_ns, .. } => {
                let gesture = match phase {
                    ctk_runtime::router::BackGesturePhase::Started => layer_ui_app::BackGesture::Started,
                    ctk_runtime::router::BackGesturePhase::Progress(progress) => layer_ui_app::BackGesture::Progress(progress),
                    ctk_runtime::router::BackGesturePhase::Committed => layer_ui_app::BackGesture::Committed,
                    ctk_runtime::router::BackGesturePhase::CommittedImmediate => layer_ui_app::BackGesture::CommittedImmediate,
                    ctk_runtime::router::BackGesturePhase::Cancelled => layer_ui_app::BackGesture::Cancelled,
                };
                let out = self.host.handle_back_gesture(gesture, now_ns);
                self.convert_outcome(out, now_ns)
            }
            AppInput::TimerTick { now_ns } => {
                let out = self.host.tick_timers(now_ns);
                let mut outcome = self.convert_outcome(out, now_ns);
                if let Some(held) = self.owner_repeat.as_mut().filter(|held| held.deadline().is_some_and(|due| now_ns >= due)) {
                    held.advance(now_ns);
                    let key = KeyPress { modifiers: self.key_modifiers, ..held.press.clone() };
                    outcome.push_action(CapyAction(OwnerMsg::Key { key, pressed: true, input_ns: now_ns, divider: self.host.focused_divider() }));
                }
                outcome
            }
        }
    }

    fn notify(&mut self, event: AppEvent<UiSnapshot, CapyUiEvent>) -> NotifyOutcome<CapyAction> {
        match event {
            AppEvent::Snapshot { snapshot, now_ns } => {
                let status_changed = self.host.snapshot().is_none_or(|prev| {
                    !Arc::ptr_eq(&prev.layout, &snapshot.layout)
                        || prev.customization.header_editing != snapshot.customization.header_editing
                        || prev.settings.platform != snapshot.settings.platform
                });
                let was_editing = self.host.text_input_active();
                let out = self.host.update_snapshot(snapshot, now_ns);
                let rebuild = out.needs_rebuild;
                self.sync_pad_preset();
                let mut notify = NotifyOutcome::from(self.convert_outcome(out, now_ns));
                let ime = self.host.text_input_active() != was_editing;
                if status_changed { self.sync_status_subscription(); }
                notify.dirty.rebuild |= rebuild;
                notify.dirty.a11y |= rebuild || ime;
                notify
            }
            AppEvent::WindowChrome(chrome) => {
                let changed = self.host.set_window_chrome(chrome);
                if changed { self.sync_status_subscription(); }
                AppDirty { rebuild: changed, a11y: changed }.into()
            }
            AppEvent::TextureReleased { texture_id } => {
                self.host.release_gallery_thumb(texture_id);
                self.host.release_layer_thumbnail(texture_id);
                self.host.release_font_picture(texture_id);
                NotifyOutcome::default()
            }
            AppEvent::TextureReady { key, texture_id } => {
                match TextureNamespace::of(key.namespace) {
                    Some(TextureNamespace::GalleryThumb) => self.host.set_gallery_thumb(
                        key.id, key.revision, texture_id, [(key.sub_id >> 32) as u32, key.sub_id as u32],
                    ),
                    Some(TextureNamespace::BrushStamp) if key.id == self.preview_token => {
                        let extent = f32::from_bits((key.sub_id >> 32) as u32);
                        let view_scale = f32::from_bits(key.sub_id as u32);
                        let untinted = key.revision & TEXTURE_UNTINTED_BIT != 0;
                        let width = ((key.revision >> 32) & 0x7fff_ffff) as u32;
                        let height = key.revision as u32;
                        if self.preview_targets.0 {
                            self.host.set_toolbar_stamp(Some((texture_id, width, height, extent, view_scale, untinted)));
                        }
                        if let Some(id) = self.preview_targets.1 {
                            self.host.set_stamp_preview(id, Some((texture_id, extent, untinted)));
                        }
                    }
                    Some(TextureNamespace::StrokePad) if Some(key.id) == self.pad_token => self.host.set_brush_pad(Some(texture_id)),
                    Some(TextureNamespace::FilterPreview) => {
                        self.filter_preview_dirty |= self.host.set_filter_preview_texture(key.id, texture_id);
                    }
                    Some(TextureNamespace::FontPicture) => {
                        let side = |shift: u32| (key.revision >> shift & 0xFFFF) as f32 / layer_ui::font_pictures::FONT_PICTURE_SCALE;
                        self.host.set_font_picture(key.id, layer_ui_app::FontPictureTexture { sample: key.revision >> 32, texture: texture_id, size: [side(16), side(0)] });
                    }
                    Some(TextureNamespace::LayerThumb) => self.host.set_layer_thumbnail(
                        key.sub_id >> 1,
                        key.id,
                        key.sub_id & 1 != 0,
                        key.revision,
                        texture_id,
                    ),
                    Some(TextureNamespace::ProofDial) => self.host.set_proof_texture_ready(),
                    Some(TextureNamespace::TileImage) => {
                        self.tile_image_inflight.remove(&key.id);
                        self.host.set_tile_image(key.id, texture_id);
                    }
                    Some(TextureNamespace::BrushSwatch) => {
                        let untinted = key.sub_id & TEXTURE_UNTINTED_BIT != 0;
                        let width = ((key.sub_id >> 32) & 0x7fff_ffff) as u32;
                        let height = key.sub_id as u32;
                        self.host.set_brush_swatch(key.id as u32, key.revision, texture_id, width, height, untinted);
                    }
                    Some(TextureNamespace::Waveform) => self.host.set_waveform_texture(
                        key.revision,
                        texture_id,
                        (key.sub_id >> 32) as u32,
                        key.sub_id as u32,
                    ),
                    _ => {}
                }
                NotifyOutcome::default()
            }
            AppEvent::ScrollOffsetSync { key, offset_y } => {
                let changed = self.host.sync_scroll_offset(key, offset_y);
                NotifyOutcome {
                    dirty: AppDirty { rebuild: changed, ..Default::default() },
                    scroll_sync: Some((key, self.host.scroll_offset(key))),
                    ..Default::default()
                }
            }
            AppEvent::ScenePresented { scene_seq, retain_from, scroll_offsets, transform_offsets, pointer, now_ns } => {
                let popup_changed = self.host.ack_scene_presented_retaining(scene_seq, retain_from);
                let scroll_changed = self.host.ack_presented_scrolls(scene_seq, scroll_offsets);
                let transform_changed = self.host.ack_presented_transforms(scene_seq, transform_offsets);
                if let Some(before_gen) = self.host.gallery_texture_retention_gen()
                    && before_gen > self.released_gallery_texture_gen
                {
                    self.released_gallery_texture_gen = before_gen;
                    self.owner.send(OwnerMsg::ReleaseGalleryTexturesBefore(before_gen));
                }
                let hover = self.host.presented_hover(
                    pointer.map(|sample| (sample.pos, sample.source, sample.modifiers)),
                    now_ns,
                );
                let popup_changed = popup_changed || hover.popup_changed;
                let mut out = NotifyOutcome::from(self.convert_outcome(hover, now_ns));
                out.dirty.rebuild |= popup_changed;
                out.dirty.a11y |= popup_changed || scroll_changed || transform_changed;
                out
            }
            AppEvent::CompositorSettled { now_ns } => {
                let changed = self.host.on_compositor_settled(now_ns);
                AppDirty { rebuild: changed, a11y: changed }.into()
            }
            AppEvent::AnimationTick => {
                self.host.note_animation_tick();
                NotifyOutcome::rebuild(self.host.has_active_transitions())
            }
            AppEvent::Platform(event) => {
                self.owner.send(OwnerMsg::Platform(event));
                NotifyOutcome::default()
            }
            AppEvent::Custom { query, viewport, scale, now_ns } => {
                #[cfg(not(any(test, feature = "test-support")))]
                let _ = (viewport, scale);
                let dirty = match query {
                    CapyUiEvent::RendererStats(sample) => {
                        let repaint = self.host.update_renderer_stats(&sample);
                        return NotifyOutcome { repaint, dirty: AppDirty { a11y: repaint, ..Default::default() }, ..Default::default() };
                    }
                    CapyUiEvent::CanvasCursorHint(cursor) => {
                        self.host.set_canvas_cursor_hint(cursor);
                        AppDirty::default()
                    }
                    CapyUiEvent::SystemStatus(status) => {
                        let changed = self.host.set_system_status(status);
                        AppDirty { rebuild: changed, a11y: changed }
                    }
                    CapyUiEvent::WindowControlOrder(order) => {
                        let out = self.host.set_window_control_order(order);
                        let changed = out.needs_rebuild;
                        let mut notify = NotifyOutcome::from(self.convert_outcome(out, now_ns));
                        notify.dirty.rebuild |= changed;
                        notify.dirty.a11y |= changed;
                        return notify;
                    }
                    CapyUiEvent::GesturePolicy(policy) => {
                        self.host.set_gesture_policy(policy);
                        AppDirty::default()
                    }
                    CapyUiEvent::WorkspaceCloseRecovery(open) => {
                        let changed = self.host.set_workspace_close_recovery(open);
                        AppDirty { rebuild: changed, a11y: changed }
                    }
                    CapyUiEvent::SessionRecovery(prompt) => {
                        let changed = self.host.set_session_recovery(prompt);
                        AppDirty { rebuild: changed, a11y: changed }
                    }
                    CapyUiEvent::ShowDrawings => {
                        let out = self.host.open_drawing_selector(now_ns);
                        let opened = out.needs_rebuild;
                        let mut notify = NotifyOutcome::from(self.convert_outcome(out, now_ns));
                        notify.dirty.rebuild |= opened;
                        notify.dirty.a11y |= opened;
                        return notify;
                    }
                    CapyUiEvent::MenuAction(action) => {
                        let out = self.host.dispatch_menu_action(action, now_ns);
                        return NotifyOutcome::from(self.convert_outcome(out, now_ns));
                    }
                    CapyUiEvent::NavigatorReady { generation, ready } => AppDirty {
                        rebuild: self.host.set_navigator_ready(generation, ready),
                        ..Default::default()
                    },
                    CapyUiEvent::UploadsCancelled(keys) => {
                        for key in keys {
                            match TextureNamespace::of(key.namespace) {
                                Some(TextureNamespace::BrushSwatch) => self.host.release_brush_swatch_claim(key.id as u32),
                                Some(TextureNamespace::TileImage) => { self.tile_image_inflight.remove(&key.id); }
                                _ => {}
                            }
                        }
                        AppDirty { rebuild: true, ..Default::default() }
                    }
                    CapyUiEvent::QueryTarget(target, reply) => {
                        let _ = reply.send(self.host.target_rect(target));
                        AppDirty::default()
                    }
                    CapyUiEvent::Sync(reply) => {
                        let _ = reply.send(());
                        AppDirty::default()
                    }
                    #[cfg(any(test, feature = "test-support"))]
                    CapyUiEvent::QueryInventory(reply) => {
                        let was_animating = self.host.has_active_transitions();
                        let (built, inv) = self.host.build_scene_with_inventory(
                            viewport,
                            scale,
                            self.env_dark_override,
                            now_ns,
                        );
                        let settled_transition = was_animating && !built.animating;
                        if built.scene.full_redraw || was_animating {
                            self.host.request_full_redraw();
                        }
                        let _ = reply.send(inv);
                        let mut out = UiEventOutcome {
                            needs_rebuild: settled_transition || built.a11y_changed,
                            a11y_changed: built.a11y_changed,
                            ..Default::default()
                        };
                        out.ops.extend(built.actions.into_iter().map(|a| layer_ui_app::AppOutputOp::Action(layer_ui_app::SessionCommand::ui(a))));
                        out.ops.extend(built.proof_actions.into_iter().map(|p| layer_ui_app::AppOutputOp::Action(layer_ui_app::SessionCommand::Proof(p))));
                        out.ops.extend(built.effects.into_iter().map(layer_ui_app::AppOutputOp::Effect));
                        return NotifyOutcome::from(self.convert_outcome(out, now_ns));
                    }
                    #[cfg(any(test, feature = "test-support"))]
                    CapyUiEvent::QueryRenameText(reply) => {
                        let _ = reply
                            .send(self.host.layer_rename_text());
                        AppDirty::default()
                    }
                    #[cfg(any(test, feature = "test-support"))]
                    CapyUiEvent::QueryHits(points, reply) => {
                        let _ = reply.send(self.host.hit_probe(&points));
                        AppDirty::default()
                    }
                };
                NotifyOutcome::from(dirty)
            }
        }
    }

    fn set_accessibility_active(&mut self, active: bool) -> bool {
        self.host.set_accessibility_active(active)
    }

    fn build_a11y_tree(&mut self) -> accesskit::TreeUpdate {
        self.host.build_accessibility_tree()
    }
    fn native_popup_a11y(&self) -> Option<accesskit::TreeUpdate> {
        self.host.native_popup_a11y()
    }
    fn build_frame_a11y(&mut self, popup: Option<&accesskit::TreeUpdate>) -> accesskit::TreeUpdate {
        self.host.build_frame_a11y(popup)
    }


    fn prepare_repaint(&mut self) { self.host.repaint_panel(layer_ui::Panel::Stats); }

    fn geometry_ready(&self, turned_at: u64) -> bool {
        turned_at == 0 || self.host.snapshot().is_none_or(|snap| snap.geometry_epoch >= turned_at)
    }

    fn build_scene(&mut self, vp: [f32; 2], scale: f32, now_ns: u64) -> BuiltAppScene<CapyAction> {
        self.sync_pad_preset();
        let preview_context = self.host.snapshot().map_or(0, |snap| {
            let active = snap.document.tabs.iter().find(|tab| tab.active).map_or("", |tab| tab.id.as_str());
            ctk::hash_key((active, snap.document.document_file.epoch, snap.toolbar_context_generation))
        });
        if preview_context != self.preview_targets.2 {
            self.host.set_toolbar_stamp(None);
            if let Some(id) = self.preview_targets.1 { self.host.set_stamp_preview(id, None); }
        }
        let built = self
            .host
            .build_scene(vp, scale, self.env_dark_override, now_ns);
        let chrome = built.chrome.map(|(event, facts, viewport)| CapyAction(OwnerMsg::Chrome { event, facts, viewport }));
        let mut actions: Vec<CapyAction> = chrome.into_iter().collect();
        for action in built.actions {
            let seq = self.host.next_action_seq();
            actions.push(CapyAction(OwnerMsg::DispatchAsync { action, seq, accepted_ns: now_ns, surface: None }));
        }
        for action in built.proof_actions {
            let seq = self.host.next_action_seq();
            actions.push(CapyAction(OwnerMsg::DispatchProofAsync { action, seq, accepted_ns: now_ns }));
        }
        if let Some(drawing) = self.host.snapshot().map(|snap| snap.document.document_file.drawing) {
            let released = self.host.take_released_layer_thumbnails(drawing);
            if !built.panels.requested_thumbnails.is_empty() || !released.is_empty() {
                actions.push(CapyAction(OwnerMsg::RequestThumbnails { drawing, layers: built.panels.requested_thumbnails, released }));
            }
        }
        let mut thumbs = built.panels.gallery_thumbs;
        if let Some(hero) = self.host.gallery_transition_thumb() && !thumbs.contains(hero) {
            thumbs = std::iter::once(hero).chain(thumbs.iter()).cloned().collect();
        }
        if self.gallery_thumbs != thumbs {
            self.gallery_thumbs = thumbs;
            actions.push(CapyAction(OwnerMsg::RequestGalleryThumbs(self.gallery_thumbs.clone())));
        }
        let mut swatches = built.panels.requested_brush_swatches;
        self.host.claim_brush_swatch_requests(&mut swatches);
        if !swatches.is_empty() {
            let requests = swatches
                .into_iter()
                .map(|id| (id, self.host.resident_brush_swatch_rev(id)))
                .collect();
            actions.push(CapyAction(OwnerMsg::RequestBrushSwatches(requests)));
        }
        let preview_targets = self.host.snapshot().map_or((false, None, 0), |s| (
            built.panels.requested_toolbar_stamp,
            s.bubbles.iter().find(|b| b.view.stamp.is_some()).map(|b| b.view.id),
            preview_context,
        ));
        if preview_targets != self.preview_targets {
            let was_visible = self.preview_targets.0 || self.preview_targets.1.is_some();
            let visible = preview_targets.0 || preview_targets.1.is_some();
            if visible || was_visible {
                self.preview_token = self.preview_token.wrapping_add(1).max(1);
                actions.push(CapyAction(OwnerMsg::SetBrushPreview(visible.then_some(self.preview_token))));
                if !preview_targets.0 { self.host.set_toolbar_stamp(None); }
                if let Some(id) = self.preview_targets.1
                    && preview_targets.1 != Some(id)
                { self.host.set_stamp_preview(id, None); }
            }
            self.preview_targets = preview_targets;
        }
        if std::mem::take(&mut self.pad_pending_notify) {
            actions.push(CapyAction(OwnerMsg::SetBrushPad(self.pad_token)));
        }
        let missing_tiles: Vec<_> = built.panels.requested_tile_images.into_iter()
            .filter(|req| self.tile_image_inflight.insert(req.key()))
            .collect();
        if !missing_tiles.is_empty() {
            actions.push(CapyAction(OwnerMsg::RequestTileImages(missing_tiles)));
        }
        let mut visible = built.panels.requested_filter_previews;
        visible.truncate(64);
        if self.filter_preview_dirty || self.filter_preview_demand.visible != visible {
            self.filter_preview_dirty = false;
            let demand = FilterPreviewDemand {
                cached: visible.iter().filter(|id| self.host.has_filter_preview_texture(id)).cloned().collect(),
                visible,
            };
            if demand != self.filter_preview_demand {
                self.filter_preview_demand = demand.clone();
                actions.push(CapyAction(OwnerMsg::SetFilterPreviewDemand(demand)));
            }
        }
        if self.font_picture_demand != built.panels.requested_font_pictures {
            if built.panels.requested_font_pictures.rows.is_empty() { self.host.forget_font_pictures(); }
            self.font_picture_demand = built.panels.requested_font_pictures;
            actions.push(CapyAction(OwnerMsg::SetFontPictureDemand(self.font_picture_demand.clone())));
        }
        match built.panels.navigator_overviews.first().copied() {
            None => if self.navigator.take().is_some() {
                self.host.clear_navigator_handoff();
                actions.push(CapyAction(OwnerMsg::SetNavigator(None)));
            },
            Some(demand) => if let Some(spec) = demand.into_live() {
                let key = (self.host.navigator_generation(), spec);
                if self.navigator != Some(key) {
                    self.navigator = Some(key);
                    actions.push(CapyAction(OwnerMsg::SetNavigator(Some(spec))));
                }
            },
        }
        match built.panels.waveform_request {
            None => if self.waveform_revision.take().is_some() {
                actions.push(CapyAction(OwnerMsg::SetWaveform(None)));
            },
            Some(demand) => if let Some(request) = demand.into_live()
                && self.waveform_revision != Some(request.revision)
            {
                self.waveform_revision = Some(request.revision);
                actions.push(CapyAction(OwnerMsg::SetWaveform(Some(request))));
            },
        }
        let chrome_backdrop = self.host.snapshot().and_then(|snap| {
            let dark = self.env_dark_override.unwrap_or(snap.settings.theme == layer_ui::Theme::Dark);
            let palette = snap.settings.palette_for(if dark { layer_ui::Theme::Dark } else { layer_ui::Theme::Light });
            self.chrome.publish(ChromeStyle {
                surround: palette.surround_linear,
                blur: palette.glass.blur,
                document: snap.document_id,
                blurs_artwork: built.blurs_artwork,
            })
        });
        BuiltAppScene {
            content_gesture: self.host.content_gesture_region(),
            chrome_backdrop,
            scene: built.scene,
            motion: built.motion,
            actions,
            effects: built.effects,
            direct_scroll_targets: self.host.direct_scroll_targets(),
            animating: built.animating,
            glass_still: built.glass_still,
            hides_content: built.hides_live_canvas,
            covers_canvas: self.host.is_gallery_settled(),
            ime_active: self.host.text_input_active(),
            a11y_changed: built.a11y_changed,
        }
    }

    fn on_scene_submitted(&mut self, scene_seq: u64) {
        self.host.record_submitted_scene(scene_seq);
    }

    fn active_popup(&self, slot: PopupSlot, scale: f32) -> Option<ctk::PopupSurfaceSpec> {
        self.host.popup_surface(slot, self.env_dark_override, scale)
    }

    fn live_surface_ids(&self) -> Option<Vec<ctk_scene::SurfaceId>> {
        Some(self.host.live_surfaces().into_iter().map(|entry| entry.id).collect())
    }

    fn build_popup_scene(&mut self, slot: PopupSlot, scale: f32) -> Option<SceneTransaction> {
        self.host.popup_scene(slot, self.env_dark_override, scale)
    }

    fn ime_keyboard_request(&self) -> Option<u64> {
        self.host.ime_keyboard_request()
    }

    fn ime_state(&mut self) -> ImeCursorState {
        self.sync_content_focus();
        self.host.ime_state()
    }

    fn cursor_decision(&self) -> ctk::CursorDecision {
        self.host.cursor_decision()
    }

    fn next_timer_ns(&self) -> Option<u64> {
        self.host.next_timer_ns().into_iter().chain(self.owner_repeat.as_ref().and_then(ctk::HeldKey::deadline)).min()
    }

    fn back_navigable(&self) -> bool {
        self.host.back_navigable()
    }

    fn system_gesture_exclusions(&self) -> Vec<ctk_scene::Rect> {
        self.host.system_gesture_exclusions()
    }

    fn editor_edge_back(&self) -> Option<ctk_runtime::EditorEdgeBack> {
        self.host.editor_edge_back().map(|(insets, blocked)| ctk_runtime::EditorEdgeBack { insets, blocked, policy: self.host.gesture_policy() })
    }

    fn system_bars(&self) -> Option<ctk_runtime::SystemBars> {
        self.host.system_bars(self.env_dark_override).map(|bars| ctk_runtime::SystemBars {
            status_visible: bars.status_visible,
            light_icons: bars.light_icons,
        })
    }
}

#[cfg(test)]
mod tests {
    mod surface_pro { include!("tests/surface_pro.rs"); }
    mod native_panel_popup { include!("tests/native_panel_popup.rs"); }
    use ctk_runtime::state::SurfaceSize;
    use ctk_runtime::ui::OutcomeOp;
    use layer_ui::{CloseDecision, Localizer, UiLanguage};
    use super::*;

    #[test]
    fn baked_glass_path_keeps_the_gap_after_fractional_presentation() {
        use ctk_scene::{DisplayList, DrawCmd, EffectId, GlassMode, Size, TransformId, TransformTree};
        use ctk_scene::display::{MaskTriangle, PathMask};
        let mut transforms = TransformTree::new();
        let transform = transforms.push(Some(TransformId::ROOT), [7.25, 2.5], [1.5, 1.25]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(40., 40.), 1.25);
        list.push(DrawCmd::GlassPath {
            rect: Rect::new(2., 4., 8., 10.), origin: [2., 4.],
            path: Arc::new(PathMask { fill: vec![], subtract: vec![] }),
            backdrop: Some(Arc::from([
                MaskTriangle { points: [0., 0., 8., 0., 0., 2.], exterior: 5 },
                MaskTriangle { points: [0., 8., 8., 10., 0., 10.], exterior: 3 },
            ])),
            tint: [1.; 4], contrast: None, mode: GlassMode::CanvasBlur, transform, clip: None, effect: EffectId::ROOT,
        });
        let frame = SceneTransaction { display_list: Arc::new(list), transforms, clips: Default::default(),
            effects: Default::default(), scrolls: Default::default(), hit_regions: Default::default(),
            dirty_rects: vec![], full_redraw: true };
        let regions: Vec<_> = ctk_render::classify_glass(&frame, [50, 50]).masks.iter().map(mask_to_region).collect();
        let probe = [12.8125, 9.375, 15., 15.625];
        assert_eq!(regions, [
            BackdropRegion::triangle([12.8125, 9.375, 27.8125, 9.375, 12.8125, 12.5], 5).with_probe(probe).with_mesh_id(1),
            BackdropRegion::triangle([12.8125, 21.875, 27.8125, 25., 12.8125, 25.], 3).with_probe(probe).with_mesh_id(1),
        ]);
    }

    fn test_pen_device(id: u64, vendor: u16, product: u16, name: &str, serial: u64, hardware_id: u64) -> InputDevice {
        InputDevice {
            id,
            class: content_input::DeviceClass::Pen,
            identity: content_input::DeviceIdentity { vendor: Some(vendor), product: Some(product), name: name.into(), serial, hardware_id, os_key: None },
            axes: content_input::Axes::PRESSURE,
            features: content_input::DeviceFeatures::HOVER,
            buttons: 1,
            tilt_frame: InputDevice::UPRIGHT_TILT,
        }
    }

    #[test]
    fn still_backdrop_regions_keep_the_glass_corner_shape_and_contrast() {
        use ctk_scene::{DisplayList, DrawCmd, EffectId, GlassMode, Radii, Rect, SceneTransaction, ShapeKind, Size, TransformId, TransformTree};
        let contrast = ctk_scene::GlassContrast { ink: 0.3, side: ctk_scene::ContrastSide::Lighter, gap: 0.32, floor: 0.32, headroom: 0.0, chroma_falloff: 0.6, chroma_cut: 0.0,
            step: Some(ctk_scene::ContrastStep { magnitude: 0.06, prefer: ctk_scene::StepDirection::AwayFromInk, mode: ctk_scene::StepMode::Probed }) };
        let mut list = DisplayList::new(Size::new(60., 60.), 2.);
        for (shape, contrast) in [(ShapeKind::Circle, None), (ShapeKind::Squircle, Some(contrast))] {
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(2., 4., 20., 20.), radii: Radii::uniform(10.), shape, tint: [1.; 4],
                border_color: [0.; 4], border_width: 0., mode: GlassMode::CanvasBlur, contrast,
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
        }
        let mut transforms = TransformTree::new();
        transforms.resolve();
        let frame = SceneTransaction { display_list: Arc::new(list), transforms, clips: Default::default(),
            effects: Default::default(), scrolls: Default::default(), hit_regions: Default::default(),
            dirty_rects: vec![], full_redraw: true };
        let regions: Vec<_> = ctk_render::classify_glass(&frame, [120, 120]).masks.iter()
            .map(mask_to_region)
            .map(|region| (region.shape, region.contrast, region.contrast_options)).collect();
        assert_eq!(regions, [(BackdropRegion::CIRCULAR, [0.; 4], [0.; 4]), (BackdropRegion::SQUIRCLE, [0.3, 0.32, 0.32, -0.06], [0.6, 1., 0., 0.])]);
    }

    #[test]
    fn panel_bridges_lie_under_the_docked_glass_they_join() {
        ctk::with_shared_measurer(|m| m.fonts().wait_until_ready());
        let (mut session, snap) = make_test_session_and_snap();
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let chrome = Arc::new(CapyChrome::default());
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, chrome.clone());
        let vp = [1600., 1000.];
        let change = session.set_viewport(vp, [1600, 1000]).unwrap();
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.publish_session(&mut session, change, 0)), now_ns: 1 });
        let built = app.build_scene(vp, 1., 1);
        let regions: Vec<_> = ctk_render::classify_glass(&built.scene, [1600, 1000]).masks.iter().map(mask_to_region).collect();
        let overlap = |a: &BackdropRegion, b: &BackdropRegion| (0..2).all(|i|
            a.bounds[i] < b.bounds[i] + b.bounds[i + 2] && b.bounds[i] < a.bounds[i] + a.bounds[i + 2]);
        let bridges: Vec<_> = regions.iter().enumerate().filter(|(_, r)| r.shape[0] <= -2.).collect();
        let joined: Vec<_> = regions.iter().enumerate()
            .filter(|(_, body)| body.shape[0] > 0. && body.contrast_options[1] > 0.)
            .flat_map(|(j, body)| bridges.iter().filter(move |(_, bridge)| overlap(bridge, body)).map(move |(i, _)| (*i, j)))
            .collect();
        assert!(!joined.is_empty(), "the open column's bridge reaches into contrast glass");
        assert!(joined.iter().all(|(bridge, body)| bridge < body), "a bridge is drawn over the glass it joins: {joined:?}");
    }

    #[test]
    fn tool_key_matches_gtk_identity_format() {
        let desc = test_pen_device(2, 0x056a, 0x1234, "CapyCanvas test tablet", 42, 7);
        let info = wayland_pen_device_info(&desc);
        assert_eq!(info.key, r#"gtk:["056a","1234","CapyCanvas test tablet",42,7]"#);
    }

    #[test]
    fn win1_windows_pens_keep_the_keys_and_calibration_the_shipped_app_saved() {
        let pen_id = "{4b1e7c5a-09d2-4f6e-8a3b-1c2d3e4f5a6b}";
        let keyed = InputDevice { identity: content_input::DeviceIdentity { os_key: Some(pen_id.into()), ..Default::default() },
            ..test_pen_device(3, 0x045e, 0x0999, "Windows Pen", 0, 0) };
        let unkeyed = test_pen_device(4, 0, 0, "Windows Pen", 0, 0);
        let (keyed, unkeyed) = (win32_pen_device_info(&keyed), win32_pen_device_info(&unkeyed));
        assert_eq!((keyed.key.as_str(), keyed.label.as_str()), ("windows:pen:{4b1e7c5a-09d2-4f6e-8a3b-1c2d3e4f5a6b}", ""));
        assert_eq!(unkeyed.key, "windows:pen");

        let released = concat!(env!("CARGO_MANIFEST_DIR"), "/../layer-ui/tests/compat/1.1.0/settings.json");
        let mut saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(released).unwrap()).unwrap();
        let calibration = saved["tilt_calibrations"]["coverage"].clone();
        saved["tilt_calibrations"][&keyed.key] = calibration.clone();
        let settings = layer_ui::Settings::restore(&saved.to_string());
        assert_eq!(settings.tilt_calibrations.get(&keyed.key), Some(&serde_json::from_value(calibration).unwrap()));
    }

    #[test]
    fn a_turned_pen_device_reaches_the_owner_with_its_new_tilt_frame() {
        let (owner, inbox) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let sink = CapyContentSink::new(owner, Arc::new(|device: &InputDevice| Arc::new(PenDeviceInfo {
            native_to_surface: TiltAxes::aligned(device.tilt_frame), ..(*headless_pen_device_info(device)).clone() })));
        let upright = Arc::new(test_pen_device(4, 0, 0, "Pencil", 0, 0));
        let turned = Arc::new(InputDevice { tilt_frame: [[0., 1.], [-1., 0.]], ..InputDevice::clone(&upright) });
        let sample = content_input::Sample { position: [1., 1.], pressure: 0.5, tilt: [0.; 2], twist: 0., distance: 0., time_ns: 1,
            phase: PenPhase::Hover, estimate: None };
        let mut normalizer = content_input::ContactNormalizer::new();
        for (device, swap) in [(&upright, false), (&upright, false), (&turned, true)] {
            let meta = content_input::BatchMeta::new(Arc::clone(device), 4, content_input::ToolKind::Pen, content_input::SampleFlags::NONE, 1);
            let batch = normalizer.normalize_real(meta, &[sample]).pop().unwrap();
            sink.on_content_event(RoutedContentEvent::Contact {
                batch,
                route: ctk_runtime::router::ContactRoute::Direct,
                dismiss_surfaces: Arc::from([]),
            });
            let Ok(OwnerMsg::Contact { info, .. }) = inbox.try_recv() else { panic!("expected a pen contact") };
            assert_eq!(info.native_to_surface.swap, swap);
        }
    }

    #[test]
    fn key_press_maps_windows_shortcuts_and_names_lone_modifiers() {
        let ctrl = ctk::KeyModifiers {
            ctrl: true,
            ..Default::default()
        };
        let ctrl_shift = ctk::KeyModifiers {
            ctrl: true,
            shift: true,
            ..Default::default()
        };
        let none = ctk::KeyModifiers::default();

        let cases = [
            (b'0' as u32, ctrl, "0", true, false),
            (b'1' as u32, ctrl, "1", true, false),
            (b'a' as u32, ctrl, "a", true, false),
            (b't' as u32, ctrl, "t", true, false),
            (b'w' as u32, ctrl, "w", true, false),
            (b'N' as u32, ctrl_shift, "N", true, true),
            (b'z' as u32, ctrl, "z", true, false),
            (b'y' as u32, ctrl, "y", true, false),
            (0xff1b, none, "Escape", false, false),
            (0xff0d, none, "Enter", false, false),
            (0xff8d, none, "Enter", false, false),
            (0xff51, none, "ArrowLeft", false, false),
            (0xffbe, none, "F1", false, false),
        ];

        for (keysym, mods, expected_key, expected_cmd, expected_shift) in cases {
            let press = KeyPress {
                keysym,
                utf8: String::new(),
                modifiers: mods,
            };
            let mapped_mods = command_modifiers(mods);
            let input = key_press_to_ui_input(&press, true, mapped_mods, None).unwrap();
            match input {
                layer_ui::UiInput::Key {
                    key,
                    pressed,
                    modifiers,
                    ..
                } => {
                    assert_eq!(key, expected_key);
                    assert!(pressed);
                    assert_eq!(modifiers.command, expected_cmd);
                    assert_eq!(modifiers.shift, expected_shift);
                }
                _ => panic!("expected UiInput::Key"),
            }
        }

        let pressed_key = |utf8: &str, pressed| {
            let press = KeyPress { keysym: b'\'' as u32, utf8: utf8.into(), modifiers: none };
            let Some(layer_ui::UiInput::Key { key, latin, .. }) = key_press_to_ui_input(&press, pressed, Default::default(), None) else { panic!() };
            (key.clone(), shortcut_key(&key, latin.as_deref()).to_owned())
        };
        assert_eq!(pressed_key("", true), (layer_ui::DEAD_KEY.into(), "'".into()), "an accent key types nothing and stays a shortcut");
        assert_eq!(pressed_key("'", true), ("'".into(), "'".into()));
        assert_eq!(pressed_key("", false), ("'".into(), "'".into()));

        let shift_only = KeyPress {
            keysym: 0xffe1,
            utf8: String::new(),
            modifiers: ctk::KeyModifiers {
                shift: true,
                ..Default::default()
            },
        };
        assert!(matches!(key_press_to_ui_input(&shift_only, true, layer_ui::Modifiers::default(), None),
            Some(layer_ui::UiInput::Key { key, .. }) if key == "Shift_L"));
    }

    #[test]
    fn the_capture_language_key_is_primary_alt_shift_l_on_every_platform() {
        let press = |keysym: u32, modifiers: ctk::KeyModifiers| KeyPress { keysym, utf8: String::new(), modifiers };
        let chord = |primary_modifier| ctk::KeyModifiers {
            ctrl: primary_modifier == ctk::PrimaryModifier::Control,
            logo: primary_modifier == ctk::PrimaryModifier::Command,
            alt: true,
            shift: true,
            primary_modifier,
        };
        for primary in [ctk::PrimaryModifier::Control, ctk::PrimaryModifier::Command] {
            assert!(capture_language_shortcut(&press(0x4c, chord(primary))), "{primary:?}");
            assert!(capture_language_shortcut(&press(0x6c, chord(primary))), "{primary:?}");
            assert!(!capture_language_shortcut(&press(0x6b, chord(primary))), "{primary:?}");
            for without in [
                ctk::KeyModifiers { alt: false, ..chord(primary) },
                ctk::KeyModifiers { shift: false, ..chord(primary) },
                ctk::KeyModifiers { ctrl: false, logo: false, ..chord(primary) },
            ] {
                assert!(!capture_language_shortcut(&press(0x6c, without)), "{without:?}");
            }
        }
        assert!(!capture_language_shortcut(&press(0x6c, ctk::KeyModifiers::default())));
    }

    #[test]
    fn the_capture_language_key_visits_every_shipped_language_once_per_cycle() {
        let shipped = layer_ui::localization::SHIPPED_LANGUAGES;
        let mut language = layer_ui::UiLanguage::English;
        let mut seen = Vec::new();
        for _ in shipped {
            language = next_shipped_language(language);
            seen.push(language);
        }
        assert_eq!(language, layer_ui::UiLanguage::English);
        let mut unique = seen.clone();
        unique.sort_by_key(|language| language.tag());
        unique.dedup();
        assert_eq!(unique.len(), shipped.len());
    }

    #[test]
    fn layers_blend_end_to_end_mouse_pen_keyboard_a11y_undo_and_outside_press() {
        use ctk::{KeyModifiers, MouseButton};
        use ctk_runtime::platform::{AccessibilityPlatform, LoopWaker, ShellHandle};
        use ctk_runtime::router::{ContactInput, InputRouter, InputTimestamp, PenPhase, RouterAction, RouterInput, TouchInput};
        use ctk_runtime::state::{
            CompSender, Delivery, SharedState, ShellCmd,
            ShellUiSender, UiMsg,
        };
        use ctk_runtime::ui::start_ui_loop;
        use layer_ui::{
            CommandId, LayerAction, Platform, PreparedWorkspace, UiAction, UiChange, UiSession,
            UiSnapshot, WorkspaceCapture, WorkspacePreset, regions,
        };
        use layer_ui_app::{
            TargetQuery, measure_column_drawers_action, measure_header_action,
            measure_panel_batch,
        };
        use std::time::Duration;

        #[derive(Default)]
        struct DummyRenderer;
        impl layer_render::CanvasRenderer for DummyRenderer {
            type Error = std::io::Error;
            fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
            fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
            fn set_display_rate(&mut self, _: u32) {}
            fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
            fn prepare_asset(
                &mut self,
                _: &layer_core::AssetId,
                _: layer_render::HostImage<'_>,
            ) -> Result<(), Self::Error> {
                Ok(())
            }
            fn release_asset(&mut self, _: &layer_core::AssetId) {}
            fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
        }

        #[derive(Default)]
        struct NoopWaker;
        impl LoopWaker for NoopWaker {
            fn wake(&self) {}
            fn wait_until(&self, _: Option<u64>) {}
        }

        struct NoopA11y;
        impl AccessibilityPlatform for NoopA11y {
            fn is_active(&self) -> bool { true }
            fn set_focused(&mut self, _: bool) {}
            fn set_root_bounds(&mut self, _: f64, _: f64) {}
            fn update_tree(&mut self, _: accesskit::TreeUpdate) {}
        }

        #[derive(Default)]
        struct TestShell;
        impl ShellHandle for TestShell {
            fn send(&self, _: ShellCmd) {}
            fn stop(&self) {}
        }

        struct TestSink {
            tx: mpsc::Sender<CapyAction>,
        }
        impl ctk_runtime::state::ActionSink<CapyAction> for TestSink {
            fn send_action(&self, action: CapyAction) {
                let _ = self.tx.send(action);
            }
            fn on_request_close(&self) {}
        }

        let viewport = [1600.0_f32, 1000.0_f32];
        let mut session = crate::blank_test_session(
            DummyRenderer,
            [1600, 1000],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        session.set_host_attention(true);
        let layout = WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let capture = WorkspaceCapture::from_template(&layout).unwrap();
        let prepared = PreparedWorkspace::new(capture).unwrap();
        let _ = session.adopt_workspace(prepared).unwrap();
        let _ = session.finish_workspace_startup();
        let _ = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        let mut seq = 1u64;
        let all_change = UiChange {
            revision: session.state().revision,
            regions: regions::ALL,
            ..Default::default()
        };
        let mut snap = UiSnapshot::from_state(session.state(), all_change, 0)
            .publish_session(&mut session, all_change, seq);
        if let Ok(c) = session.dispatch(measure_header_action(&snap, 1.0)) {
            seq += 1;
            snap = snap.publish_session(&mut session, c, seq);
        }
        if let Ok(c) = session.dispatch(UiAction::MeasurePanels {
            measurements: measure_panel_batch(&snap, viewport, 1.0, true, 1),
        }) {
            seq += 1;
            snap = snap.publish_session(&mut session, c, seq);
        }
        if let Ok(c) = session.dispatch(measure_column_drawers_action(&snap, viewport)) {
            seq += 1;
            snap = snap.publish_session(&mut session, c, seq);
        }

        let target_layer = snap.document.layer_tools.editing_layer.as_ref().unwrap().id;
        let initial_blend = snap.document.layers.iter().find(|l| l.id == target_layer).unwrap().blend;
        let blend_choices: Vec<(usize, String, u32)> = snap
            .document
            .layer_tools
            .blend_menu
            .as_ref()
            .unwrap()
            .sections
            .iter()
            .flatten()
            .enumerate()
            .filter_map(|(idx, item)| match item.action.as_ref().map(UiAction::unscoped) {
                Some(UiAction::Layer { action: LayerAction::Blend { value, .. } })
                    if *value != initial_blend && item.enabled =>
                {
                    Some((idx, item.label.to_string(), *value))
                }
                _ => None,
            })
            .collect();
        assert!(blend_choices.len() >= 4, "need at least 4 non-initial blend modes");

        let shared = Arc::new(SharedState::<UiSnapshot>::default());
        shared.shell.layout.store(Arc::new(ctk_runtime::state::ShellLayout {
            size: SurfaceSize::Logical([viewport[0] as u32, viewport[1] as u32]),
            configured: true,
            ..ctk_runtime::state::ShellLayout::default()
        }));
        let (ui_slot, ui_tx, ui_rx) = crate::capy_app::test_ui_channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let (action_tx, action_rx) = mpsc::channel();
        let (owner, _owner_rx) = crate::owner::owner_channel(Arc::new(NoopWaker));
        let shell = Arc::new(TestShell);
        let non_canvas = Arc::new(AtomicBool::new(false));
        let chrome = Arc::new(CapyChrome::default());
        let app = CapyCtkApp::new(non_canvas, owner, chrome);
        let ui_handle = start_ui_loop(ui_slot, 
            app,
            Arc::clone(&shared),
            ui_tx.clone(),
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(NoopWaker)),
            Box::new(|_, _, _| Box::new(NoopA11y)),
            Arc::new(TestSink { tx: action_tx }),
            shell.clone(),
            Arc::new(ctk_runtime::services::UnsupportedServices::default()),
        ).unwrap();
        let mut router = InputRouter::new(
            shared.runtime_core(),
            CompSender::new(mpsc::channel().0, Arc::new(NoopWaker)),
            ShellUiSender::from_ui_tx(ui_tx.clone()),
        );

        let latest_scene: std::cell::RefCell<Option<ctk_scene::SceneTransaction>> = std::cell::RefCell::new(None);
        let sync_ui = |tx: &CapyUiSender| {
            loop {
                let (reply_tx, reply_rx) = mpsc::channel();
                tx.send(UiMsg::App(CapyUiEvent::Sync(reply_tx), Delivery::AfterRender)).unwrap();
                reply_rx.recv_timeout(Duration::from_secs(2)).expect("ui sync");
                let mut presented = None;
                for msg in comp_rx.try_iter() {
                    if let ctk_runtime::state::CompMsg::Scene { frame, .. } = msg {
                        *latest_scene.borrow_mut() = Some(frame.scene.clone());
                        shared.ui.present_frame(&frame);
                        presented = Some(frame.scene_seq);
                    }
                }
                let Some(scene_seq) = presented else { break };
                tx.send(UiMsg::ScenePresented { scene_seq }).unwrap();
            }
        };
        let query_rect = |tx: &CapyUiSender, target: TargetQuery| {
            let (reply_tx, reply_rx) = mpsc::channel();
            tx.send(UiMsg::App(
                CapyUiEvent::QueryTarget(target, reply_tx),
                Delivery::Inline,
            ))
            .unwrap();
            reply_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("query target rect")
                .expect("target rect present")
        };

        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        sync_ui(&ui_tx);
        let _ = action_rx.try_iter().count();
        let blend_r = query_rect(&ui_tx, TargetQuery::LayerBlend);
        let bc = [blend_r.x + blend_r.width * 0.5, blend_r.y + blend_r.height * 0.5];

        let apply_emitted_ui_actions = |session: &mut UiSession<DummyRenderer>,
                                        snap: &mut UiSnapshot,
                                        seq: &mut u64,
                                        action_rx: &mpsc::Receiver<CapyAction>,
                                        ui_tx: &CapyUiSender|
         -> Vec<UiAction> {
            let mut ui_actions = Vec::new();
            for act in action_rx.try_iter() {
                if let CapyAction(OwnerMsg::DispatchAsync { action, .. }) = act {
                    if let Ok(change) = session.dispatch(action.clone()) {
                        *seq += 1;
                        *snap = snap.publish_session(session, change, *seq);
                    }
                    ui_actions.push(action);
                }
            }
            ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
            sync_ui(ui_tx);
            ui_actions
        };

        let presented_menu = || -> Option<ctk_scene::PresentedMenu> {
            latest_scene.borrow().as_ref()?.hit_regions.menu().cloned()
        };
        let row_point = |label: &str| -> Option<[f32; 2]> {
            let scene = latest_scene.borrow();
            let scene = scene.as_ref()?;
            let menu = scene.hit_regions.menu()?;
            let layer = scene.display_list.layers.iter().rev().find(|l| l.reserved_elevated)?;
            scene.display_list.commands[layer.start..layer.end].iter().find_map(|c| match c {
                ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == label => {
                    let rect = scene.transforms.transform_rect(run.transform, run.rect);
                    let pt = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
                    menu.contains(pt, scene.hit_regions.corner_curve()).then_some(pt)
                }
                _ => None,
            })
        };

        let mods = KeyModifiers::default();
        let (_, label_m, val_m) = &blend_choices[0];
        router.handle(
            RouterInput::PointerMove { buttons: None, position_logical: bc, scale: 1.0, modifiers: mods, time: InputTimestamp::same(10) },
            |_| {},
        );
        router.handle(
            RouterInput::PointerButton {
                button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods,
                press_grant: None, time: InputTimestamp::same(20),
            },
            |_| {},
        );
        router.handle(
            RouterInput::PointerButton {
                button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods,
                press_grant: None, time: InputTimestamp::same(25),
            },
            |_| {},
        );
        sync_ui(&ui_tx);
        let menu_m = presented_menu().expect("mouse opened blend menu");
        let click_m = row_point(label_m).expect("first available painted blend row");
        router.handle(
            RouterInput::PointerMove { buttons: None, position_logical: click_m, scale: 1.0, modifiers: mods, time: InputTimestamp::same(28) },
            |_| {},
        );
        router.handle(
            RouterInput::PointerButton {
                button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods,
                press_grant: None, time: InputTimestamp::same(30),
            },
            |_| {},
        );
        router.handle(
            RouterInput::PointerButton {
                button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods,
                press_grant: None, time: InputTimestamp::same(35),
            },
            |_| {},
        );
        sync_ui(&ui_tx);
        let acts_m = apply_emitted_ui_actions(&mut session, &mut snap, &mut seq, &action_rx, &ui_tx);
        assert!(acts_m.iter().any(|a| matches!(
            a.unscoped(), UiAction::Layer { action: LayerAction::Blend { id, value } }
            if *id == target_layer && *value != initial_blend
        )));
        let accepted_m = session.state().layers.iter().find(|l| l.id == target_layer).unwrap().blend;
        assert_ne!(accepted_m, initial_blend);
        let _ = (val_m, menu_m);
        let c_undo = session.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c_undo, seq);
        assert_eq!(session.state().layers.iter().find(|l| l.id == target_layer).unwrap().blend, initial_blend);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        sync_ui(&ui_tx);

        let (_, label_p, _) = &blend_choices[1];
        let pen_device = Arc::new(test_pen_device(7, 0, 0, "Pen", 0, 0));
        let mut normalizer = content_input::ContactNormalizer::new();
        let mut pen = |router: &mut InputRouter, phase, position: [f32; 2], time_ns| {
            let sample = content_input::Sample { position, pressure: 0.5, tilt: [0.; 2], twist: 0., distance: 0., time_ns, phase, estimate: None };
            let meta = content_input::BatchMeta::new(Arc::clone(&pen_device), 7, content_input::ToolKind::Pen, content_input::SampleFlags::NONE, time_ns);
            let batch = normalizer.normalize_real(meta, &[sample]).pop().unwrap();
            let mut to_content = false;
            router.handle(RouterInput::Contact(ContactInput { batch, scale: 1., modifiers: mods, press_grant: None }), |action| {
                to_content |= matches!(action, RouterAction::ContentContact { .. });
            });
            to_content
        };
        assert!(!pen(&mut router, PenPhase::Down, bc, 100));
        assert!(!pen(&mut router, PenPhase::Up, bc, 110));
        sync_ui(&ui_tx);
        let _menu_p = presented_menu().expect("pen opened blend menu");
        let click_p = row_point(label_p).expect("second available painted blend row");
        assert!(!pen(&mut router, PenPhase::Down, click_p, 120));
        assert!(!pen(&mut router, PenPhase::Up, click_p, 130));
        sync_ui(&ui_tx);
        let acts_p = apply_emitted_ui_actions(&mut session, &mut snap, &mut seq, &action_rx, &ui_tx);
        assert!(acts_p.iter().any(|a| matches!(
            a.unscoped(), UiAction::Layer { action: LayerAction::Blend { id, value } }
            if *id == target_layer && *value != initial_blend
        )));
        let c_undo = session.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c_undo, seq);
        assert_eq!(session.state().layers.iter().find(|l| l.id == target_layer).unwrap().blend, initial_blend);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        sync_ui(&ui_tx);

        ui_tx
            .send(UiMsg::AccessibilityAction(accesskit::ActionRequest {
                action: accesskit::Action::Focus,
                target_tree: accesskit::TreeId::ROOT,
                target_node: layer_ui_app::LAYER_BLEND_NODE_ID,
                data: None,
            }))
            .unwrap();
        sync_ui(&ui_tx);
        router.handle(
            RouterInput::Key {
                key: KeyPress { keysym: ctk::text_edit::KEYSYM_SPACE, utf8: " ".into(), modifiers: mods }.into(),
                time_ns: 200,
            },
            |_| {},
        );
        sync_ui(&ui_tx);
        let menu_k = presented_menu().expect("keyboard opened blend menu");
        for step in 0..2 {
            router.handle(
                RouterInput::Key {
                    key: KeyPress { keysym: ctk::text_edit::KEYSYM_DOWN, utf8: String::new(), modifiers: mods }.into(),
                    time_ns: 210 + step * 5,
                },
                |_| {},
            );
        }
        router.handle(
            RouterInput::Key {
                key: KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: mods }.into(),
                time_ns: 230,
            },
            |_| {},
        );
        sync_ui(&ui_tx);
        let acts_k = apply_emitted_ui_actions(&mut session, &mut snap, &mut seq, &action_rx, &ui_tx);
        assert!(acts_k.iter().any(|a| matches!(
            a.unscoped(), UiAction::Layer { action: LayerAction::Blend { id, value } }
            if *id == target_layer && *value != initial_blend
        )));
        let c_undo = session.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c_undo, seq);
        assert_eq!(session.state().layers.iter().find(|l| l.id == target_layer).unwrap().blend, initial_blend);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        sync_ui(&ui_tx);

        ui_tx
            .send(UiMsg::AccessibilityAction(accesskit::ActionRequest {
                action: accesskit::Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: layer_ui_app::LAYER_BLEND_NODE_ID,
                data: None,
            }))
            .unwrap();
        sync_ui(&ui_tx);
        let menu_a = presented_menu().expect("a11y opened blend menu");
        assert_ne!(menu_a.generation, menu_k.generation, "AT must open a fresh menu");
        let _ = action_rx.try_iter().count();
        let mut outside_actions = Vec::new();
        router.handle(
            RouterInput::PointerMove {
                buttons: None,
                position_logical: [800.0, 500.0], scale: 1.0, modifiers: mods, time: InputTimestamp::same(300),
            },
            |_| {},
        );
        router.handle(
            RouterInput::PointerButton {
                button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods,
                press_grant: None, time: InputTimestamp::same(310),
            },
            |act| outside_actions.push(act),
        );
        router.handle(
            RouterInput::PointerButton {
                button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods,
                press_grant: None, time: InputTimestamp::same(320),
            },
            |act| outside_actions.push(act),
        );
        assert_eq!(
            outside_actions,
            vec![
                RouterAction::ContentPointerHover(None),
                RouterAction::ContentPointerHover(Some(([800.0, 500.0], 320))),
            ],
            "a click outside only closes the menu, and its release hands the canvas its hover and cursor back"
        );
        sync_ui(&ui_tx);
        assert!(presented_menu().is_none());
        assert!(
            !action_rx.try_iter().any(|a| matches!(a, CapyAction(OwnerMsg::DispatchAsync { .. }) | CapyAction(OwnerMsg::DispatchProofAsync { .. }))),
            "outside press must emit zero UI or paint actions"
        );

        let menu = layer_ui::ApplicationMenu::Edit;
        let edit = query_rect(&ui_tx, TargetQuery::Menu(menu));
        let opener = [edit.x + edit.width * 0.5, edit.y + edit.height * 0.5];
        router.handle(RouterInput::PointerEnter { position_logical: opener, scale: 1.0, modifiers: mods, time: InputTimestamp::same(325) }, |_| {});
        for pressed in [true, false] {
            router.handle(RouterInput::PointerButton {
                button: MouseButton::Primary, pressed, scale: 1.0, modifiers: mods,
                press_grant: None, time: InputTimestamp::same(325),
            }, |_| {});
        }
        sync_ui(&ui_tx);
        let before_resize = presented_menu().unwrap();
        assert_ne!(before_resize.generation, menu_a.generation);
        ui_tx.send(UiMsg::Viewport(ctk_runtime::state::SurfaceConfigure { generation: 1, serial: 1, size: SurfaceSize::Logical([viewport[0] as u32, 480]), scale: 1.0, resizing: false, input_ns: 0, chrome: ctk::WindowChromeState::default(), rotation: Some(ctk_runtime::state::DisplayRotation::R0) })).unwrap();
        sync_ui(&ui_tx);
        let resize_actions = apply_emitted_ui_actions(&mut session, &mut snap, &mut seq, &action_rx, &ui_tx);
        assert!(resize_actions.iter().all(|a| matches!(a, UiAction::MeasureHeader { .. } | UiAction::MeasureCanvasBar { .. })), "resize emitted {resize_actions:?}");
        let short = presented_menu().unwrap();
        assert_eq!(short.generation, before_resize.generation);
        let pane_rect = short.panes[0].outline.rect;
        assert!(pane_rect.max_y() <= 480.0, "menu bounds {pane_rect:?} after resizing");
        let menu_item = snap.application_menu(menu).unwrap().sections.iter().flatten()
            .rfind(|item| item.enabled && item.action.is_some()).unwrap();
        let last_label = menu_item.label.to_string();
        let last_action = menu_item.action.clone().unwrap();
        let point = [pane_rect.x + pane_rect.width * 0.5, pane_rect.y + pane_rect.height * 0.5];
        let wheel = |dy| RouterInput::Scroll { position_logical: Some(point), scale: 1.0,
            motion: ctk_runtime::router::ScrollMotion::pixels(ctk_runtime::router::ScrollSource::Wheel, [0.0, dy]),
            modifiers: mods, time_ns: 330 };
        assert!(row_point(&last_label).is_none());
        router.handle(wheel(10_000.0), |_| {});
        sync_ui(&ui_tx);
        assert!(row_point(&last_label).is_some());
        router.handle(wheel(-10_000.0), |_| {});
        sync_ui(&ui_tx);
        let touch_t = 340u64;
        let touch = |phase, pos: [f32; 2], dt| RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 7, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(touch_t + dt) }] };
        router.handle(touch(ctk::PointerPhase::Down, point, 0), |_| {});
        let outside = [point[0], -1000.0];
        router.handle(touch(ctk::PointerPhase::Move, outside, 10), |_| {});
        router.handle(touch(ctk::PointerPhase::Up, outside, 20), |_| {});
        sync_ui(&ui_tx);
        assert!(!action_rx.try_iter().any(|a| matches!(a, CapyAction(OwnerMsg::DispatchAsync { .. }))));
        let bottom = row_point(&last_label).expect("drag reveals the last enabled menu row");
        router.handle(touch(ctk::PointerPhase::Down, bottom, 30), |_| {});
        sync_ui(&ui_tx);
        assert!(!action_rx.try_iter().any(|a| matches!(a, CapyAction(OwnerMsg::DispatchAsync { .. }))));
        router.handle(touch(ctk::PointerPhase::Up, bottom, 40), |_| {});
        sync_ui(&ui_tx);
        let actions = apply_emitted_ui_actions(&mut session, &mut snap, &mut seq, &action_rx, &ui_tx);
        assert!(actions.contains(&last_action));

        ui_tx.send(UiMsg::Shutdown).unwrap();
        ui_handle.join();
    }

    #[derive(Default)]
    struct TestDummyRenderer;
    impl layer_render::CanvasRenderer for TestDummyRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(
            &mut self,
            _: &layer_core::AssetId,
            _: layer_render::HostImage<'_>,
        ) -> Result<(), Self::Error> {
            Ok(())
        }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
    }

    #[derive(Default)]
    struct TestNoopWaker;
    impl ctk_runtime::platform::LoopWaker for TestNoopWaker {
        fn wake(&self) {}
        fn wait_until(&self, _: Option<u64>) {}
    }

    struct TestNoopA11y;
    impl ctk_runtime::platform::AccessibilityPlatform for TestNoopA11y {
        fn is_active(&self) -> bool { false }
        fn set_focused(&mut self, _: bool) {}
        fn set_root_bounds(&mut self, _: f64, _: f64) {}
        fn update_tree(&mut self, _: accesskit::TreeUpdate) {}
    }

    #[derive(Default)]
    struct TestNoopShell;
    impl ctk_runtime::platform::ShellHandle for TestNoopShell {
        fn send(&self, _: ctk_runtime::state::ShellCmd) {}
        fn stop(&self) {}
    }

    struct TestActionSink(mpsc::Sender<CapyAction>);
    impl ctk_runtime::state::ActionSink<CapyAction> for TestActionSink {
        fn send_action(&self, action: CapyAction) { let _ = self.0.send(action); }
        fn on_request_close(&self) {}
    }

    fn measured_presentation_session(
        viewport: [f32; 2],
    ) -> (layer_ui::UiSession<TestDummyRenderer>, layer_ui::UiSnapshot, u64) {
        let platform = Platform::Gtk;
        measured_preset(viewport, platform, layer_ui::WorkspacePreset::initial(platform, false), 1.)
    }

    fn measured_preset(viewport: [f32; 2], platform: Platform, preset: layer_ui::WorkspacePreset, scale: f32)
        -> (layer_ui::UiSession<TestDummyRenderer>, layer_ui::UiSnapshot, u64) {
        use layer_ui::{
            CommandId, PreparedWorkspace, UiAction, UiChange, UiSnapshot,
            WorkspaceCapture, regions,
        };
        use layer_ui_app::{
            measure_column_drawers_action, measure_header_action, measure_panel_batch,
        };

        let mut session = crate::blank_test_session(
            TestDummyRenderer,
            [viewport[0] as u32, viewport[1] as u32],
            platform,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        session.set_host_attention(true);
        let layout = preset.layout(platform);
        let prepared = PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap();
        let _ = session.adopt_workspace(prepared).unwrap();
        let _ = session.finish_workspace_startup();
        let _ = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        let mut seq = 1u64;
        let all_change = UiChange {
            revision: session.state().revision,
            regions: regions::ALL,
            ..Default::default()
        };
        let mut snap = UiSnapshot::from_state(session.state(), all_change, 0)
            .publish_session(&mut session, all_change, seq);
        if let Ok(c) = session.dispatch(measure_header_action(&snap, scale)) {
            seq += 1;
            snap = snap.publish_session(&mut session, c, seq);
        }
        if let Ok(c) = session.dispatch(UiAction::MeasurePanels {
            measurements: measure_panel_batch(&snap, viewport, scale, true, 1),
        }) {
            seq += 1;
            snap = snap.publish_session(&mut session, c, seq);
        }
        if let Ok(c) = session.dispatch(measure_column_drawers_action(&snap, viewport)) {
            seq += 1;
            snap = snap.publish_session(&mut session, c, seq);
        }
        snap.glass_prepared = true;
        (session, snap, seq)
    }

    #[test]
    fn k11_a_held_canvas_shortcut_key_repeats_until_release() {
        use ctk_runtime::ui::{AppInput, CtkApp};
        let (owner, _inbox) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let key = KeyPress { keysym: u32::from(']'), utf8: "]".into(), modifiers: Default::default() };
        let mut owner_keys = |input| app.handle_input(input).ops.into_iter().filter_map(|op| match op {
            OutcomeOp::Action(CapyAction(OwnerMsg::Key { pressed, .. })) => Some(pressed),
            _ => None,
        }).collect::<Vec<_>>();
        let phase = ctk::KeyPhase::Down(ctk::KeyRepeat::from_rate(25, 500));
        assert_eq!(owner_keys(AppInput::Key { key: ctk::KeyEvent::Press { key: key.clone(), phase }, input_ns: 0, now_ns: 0 }), [true]);
        assert_eq!(owner_keys(AppInput::TimerTick { now_ns: 400_000_000 }), [] as [bool; 0]);
        assert_eq!(owner_keys(AppInput::TimerTick { now_ns: 500_000_000 }), [true], "the held key repeats after the delay");
        assert_eq!(owner_keys(AppInput::TimerTick { now_ns: 540_000_000 }), [true], "then at the repeat rate");
        assert_eq!(owner_keys(AppInput::Key { key: ctk::KeyEvent::End(ctk::KeyEnd::Released(key.keysym)), input_ns: 0, now_ns: 550_000_000 }), [false]);
        assert_eq!(owner_keys(AppInput::TimerTick { now_ns: 600_000_000 }), [] as [bool; 0]);
        let repeat = AppInput::Key { key: ctk::KeyEvent::Press { key, phase: ctk::KeyPhase::Repeat }, input_ns: 0, now_ns: 700_000_000 };
        assert_eq!(owner_keys(repeat), [] as [bool; 0], "a repeat of a press the window already used starts nothing on the canvas");
    }

    #[test]
    fn held_key_release_reaches_owner_when_shift_changed_in_between() {
        use ctk_runtime::ui::{AppInput, CtkApp};
        let (owner, _inbox) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let mut owner_keys = |input| app.handle_input(input).ops.into_iter().filter_map(|op| match op {
            OutcomeOp::Action(CapyAction(OwnerMsg::Key { key, pressed, .. })) => Some((key.keysym, pressed)),
            _ => None,
        }).collect::<Vec<_>>();
        let repeat = ctk::KeyPhase::Down(ctk::KeyRepeat::from_rate(25, 500));
        let plain = ctk::KeyModifiers::default();
        let shifted = ctk::KeyModifiers { shift: true, ..plain };

        let y = KeyPress { keysym: u32::from('y'), utf8: "y".into(), modifiers: plain };
        let shift_down = KeyPress { keysym: ctk::text_edit::KEYSYM_SHIFT_L, utf8: String::new(), modifiers: shifted };
        assert_eq!(owner_keys(AppInput::Key { key: ctk::KeyEvent::Press { key: y.clone(), phase: repeat }, input_ns: 0, now_ns: 0 }), [(y.keysym, true)]);
        let _ = owner_keys(AppInput::Key { key: ctk::KeyEvent::Press { key: shift_down, phase: ctk::KeyPhase::Down(None) }, input_ns: 10, now_ns: 10 });
        assert_eq!(
            owner_keys(AppInput::Key { key: ctk::KeyEvent::End(ctk::KeyEnd::Released(u32::from('Y'))), input_ns: 20, now_ns: 20 }),
            [(y.keysym, false)],
            "releasing Y after pressing Shift releases held y"
        );
        assert_eq!(owner_keys(AppInput::TimerTick { now_ns: 600_000_000 }), [], "repeat stops when Y releases y");
        let _ = owner_keys(AppInput::Key { key: ctk::KeyEvent::End(ctk::KeyEnd::Released(ctk::text_edit::KEYSYM_SHIFT_L)), input_ns: 30, now_ns: 30 });

        let big_k = KeyPress { keysym: u32::from('K'), utf8: "K".into(), modifiers: shifted };
        let shift_down = KeyPress { keysym: ctk::text_edit::KEYSYM_SHIFT_L, utf8: String::new(), modifiers: shifted };
        let _ = owner_keys(AppInput::Key { key: ctk::KeyEvent::Press { key: shift_down, phase: ctk::KeyPhase::Down(None) }, input_ns: 40, now_ns: 40 });
        assert_eq!(owner_keys(AppInput::Key { key: ctk::KeyEvent::Press { key: big_k.clone(), phase: repeat }, input_ns: 50, now_ns: 50 }), [(big_k.keysym, true)]);
        let _ = owner_keys(AppInput::Key { key: ctk::KeyEvent::End(ctk::KeyEnd::Released(ctk::text_edit::KEYSYM_SHIFT_L)), input_ns: 60, now_ns: 60 });
        assert_eq!(
            owner_keys(AppInput::Key { key: ctk::KeyEvent::End(ctk::KeyEnd::Released(u32::from('k'))), input_ns: 70, now_ns: 70 }),
            [(big_k.keysym, false)],
            "releasing k after letting go of Shift releases held K"
        );
        assert_eq!(owner_keys(AppInput::TimerTick { now_ns: 1_200_000_000 }), [], "repeat stops when k releases K");

        let cyr_low = 0x0100_0000 | u32::from('ж');
        let cyr_up = 0x0100_0000 | u32::from('Ж');
        let zhe = KeyPress { keysym: cyr_low, utf8: "ж".into(), modifiers: plain };
        assert_eq!(owner_keys(AppInput::Key { key: ctk::KeyEvent::Press { key: zhe, phase: repeat }, input_ns: 80, now_ns: 80 }), [(cyr_low, true)]);
        assert_eq!(
            owner_keys(AppInput::Key { key: ctk::KeyEvent::End(ctk::KeyEnd::Released(cyr_up)), input_ns: 90, now_ns: 90 }),
            [(cyr_low, false)],
            "non-ASCII case-folded keysym release matches held key"
        );
    }

    #[test]
    fn a_menu_dismissed_outside_reaches_the_owner_closed_so_the_next_canvas_contact_draws() {
        use ctk::{PointerPhase, PointerSource};
        use ctk_runtime::ui::{AppInput, CtkApp};
        let viewport = [1600., 1000.];
        let (_, snap, _) = measured_presentation_session(viewport);
        let (owner, inbox) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let sink = CapyActionSink::new(owner.clone());
        let mut app = CapyCtkApp::new(
            Arc::new(AtomicBool::new(false)),
            owner,
            Arc::new(CapyChrome::default()),
        );
        let mut seq = 0;
        let mut render = |app: &mut CapyCtkApp, now_ns| {
            if seq != 0 {
                let out = app.notify(AppEvent::ScenePresented {
                    scene_seq: seq,
                    retain_from: seq,
                    scroll_offsets: Arc::from([]),
                    transform_offsets: Arc::from([]),
                    pointer: None,
                    now_ns,
                });
                for op in out.ops {
                    if let OutcomeOp::Action(action) = op {
                        sink.send_action(action);
                    }
                }
            }
            for action in app.build_scene(viewport, 1., now_ns).actions {
                sink.send_action(action);
            }
            seq += 1;
            app.on_scene_submitted(seq);
        };
        let deliver = |out: ctk_runtime::ui::InputOutcome<CapyAction>| {
            for op in out.ops {
                if let OutcomeOp::Action(action) = op {
                    sink.send_action(action);
                }
            }
        };
        app.notify(AppEvent::Snapshot {
            snapshot: Arc::new(snap),
            now_ns: 0,
        });
        render(&mut app, 1);
        let menu = app
            .host
            .target_rect(TargetQuery::MainMenu)
            .expect("the main menu button");
        let pos = [menu.x + menu.width * 0.5, menu.y + menu.height * 0.5];
        for (phase, now_ns) in [(PointerPhase::Down, 2), (PointerPhase::Up, 3)] {
            deliver(app.handle_input(AppInput::Pointer {
                phase,
                source: PointerSource::Touch { id: 1 },
                pos,
                viewport,
                modifiers: Default::default(),
                press_grant: None,
                presentation: None,
                popup_state: Default::default(),
                input_ns: now_ns,
                now_ns,
                window_leave: false,
                palm: ctk::PalmTouch::NONE,
            }));
        }
        let last_popup_open = || {
            inbox
                .try_iter()
                .filter_map(|msg| match msg {
                    OwnerMsg::Chrome { facts, .. } => Some(facts.popup_open),
                    _ => None,
                })
                .last()
        };
        render(&mut app, 4);
        assert_eq!(
            last_popup_open(),
            Some(true),
            "opening the menu tells the owner a popup is open"
        );
        let generation = app
            .build_scene(viewport, 1., 4)
            .scene
            .hit_regions
            .menu()
            .expect("the tapped menu is open")
            .generation;
        deliver(app.handle_input(AppInput::SurfacesDismissed { ids: Arc::from([ctk_scene::SurfaceId::menu(generation)]), now_ns: 5 }));
        render(&mut app, 5);
        render(&mut app, 6);
        assert_eq!(
            last_popup_open(),
            Some(false),
            "the owner learns the menu closed, so it stops treating canvas contacts as dismissals"
        );
    }

    #[test]
    fn every_platform_event_reaches_the_owner() {
        let (owner, inbox) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        use ctk_runtime::lifecycle::{Lifecycle, MemoryPressure, PlatformEvent};
        for event in [Lifecycle::Inactive, Lifecycle::Hidden, Lifecycle::Suspended, Lifecycle::Active].map(PlatformEvent::Lifecycle)
            .into_iter().chain([PlatformEvent::MemoryPressure(MemoryPressure::Critical)]) {
            app.notify(AppEvent::Platform(event));
            assert!(matches!(inbox.try_recv(), Ok(OwnerMsg::Platform(sent)) if sent == event), "{event:?}");
        }
    }

    #[test]
    fn runtime_preserves_interleaved_window_effect_and_owner_commands() {
        use layer_ui::proof_panel::ProofAction;
        use layer_ui_app::SessionCommand;
        let (owner, inbox) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let sink = CapyActionSink::new(owner.clone());
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let input = UiEventOutcome {
            consumed: true,
            needs_rebuild: true,
            a11y_changed: true,
            ops: vec![
                OutcomeOp::Action(SessionCommand::ui(UiAction::Invoke { command: CommandId::Undo })),
                OutcomeOp::Effect(ctk::Effect::CancelFling(ctk::ScrollAreaKey(42))),
                OutcomeOp::Action(SessionCommand::SelectDrawingTab("7".into())),
                OutcomeOp::WindowCommand(ctk::WindowCommand::Close),
                OutcomeOp::Action(SessionCommand::Proof(ProofAction::Reveal)),
            ],
            ..UiEventOutcome::default()
        };
        let output = app.convert_outcome(input, 77);
        assert!(output.consumed && output.dirty.rebuild && output.dirty.a11y);
        assert!(matches!(output.ops.as_slice(), [
            OutcomeOp::Action(_), OutcomeOp::Effect(ctk::Effect::CancelFling(ctk::ScrollAreaKey(42))),
            OutcomeOp::Action(_), OutcomeOp::WindowCommand(ctk::WindowCommand::Close), OutcomeOp::Action(_),
        ]));
        for op in output.ops {
            if let OutcomeOp::Action(action) = op { sink.send_action(action); }
        }
        let OwnerMsg::DispatchAsync { action: UiAction::Invoke { command: CommandId::Undo }, seq, accepted_ns: 77, .. } = inbox.try_recv().unwrap() else {
            panic!("expected asynchronous Undo");
        };
        assert!(matches!(inbox.try_recv(), Ok(OwnerMsg::SelectDrawingTab(id)) if id == "7"));
        assert!(matches!(inbox.try_recv(), Ok(OwnerMsg::DispatchProofAsync { action: ProofAction::Reveal, seq: next, accepted_ns: 77 }) if next == seq + 1));
        assert!(inbox.try_recv().is_err());
    }

    #[test]
    fn zen_chrome_remains_opaque_until_the_sampled_fade_finishes() {
        use layer_ui::{CommandId, UiAction};
        use layer_ui_app::TargetQuery;
        let viewport = [1600.0, 1000.0];
        let (mut session, mut snap, mut seq) = measured_presentation_session(viewport);
        let motion = session.dispatch(UiAction::SystemMotionChanged { reduced: false }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, motion, seq);
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 0 });
        let initial = app.build_scene(viewport, 1.0, 0);
        let blend = app.host.target_rect(TargetQuery::LayerBlend).unwrap();
        let point = [blend.x + blend.width * 0.5, blend.y + blend.height * 0.5];
        assert!(initial.scene.hit_regions.opaque_at(point));

        let zen = session.dispatch(UiAction::Invoke { command: CommandId::ZenMode }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, zen, seq);
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 1_000_000 });
        let first = app.build_scene(viewport, 1.0, 1_000_000);
        assert!(first.scene.hit_regions.opaque_at(point));
        let middle = app.build_scene(viewport, 1.0, 91_000_000);
        assert!(middle.scene.hit_regions.opaque_at(point));
        assert!(app.host.target_rect(TargetQuery::LayerBlend).is_some());
        let end = app.build_scene(viewport, 1.0, 201_000_000);
        assert!(!end.scene.hit_regions.opaque_at(point));
        assert!(app.host.target_rect(TargetQuery::LayerBlend).is_none());
    }

    #[test]
    fn presented_direct_scroll_moves_tool_rows_in_accessibility_without_scene_rebuild() {
        use layer_ui::{CustomizationAction, Panel};
        let viewport = [1440., 900.];
        let (mut session, mut snap, mut seq) = measured_presentation_session(viewport);
        let changed = session.dispatch(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::Brushes, visible: true } }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, changed, seq);
        if let Some(group) = session.state().workspace.layout.panel_group(Panel::Brushes) {
            let changed = session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Brushes }).unwrap();
            seq += 1;
            snap = snap.publish_session(&mut session, changed, seq);
        }
        let changed = session.dispatch(UiAction::MeasurePanels { measurements: layer_ui_app::measure_panel_batch(&snap, viewport, 1., true, seq) }).unwrap();
        snap = snap.publish_session(&mut session, changed, seq + 1);
        let tools = &mut Arc::make_mut(&mut snap.brush).tool_set;
        let first = tools.subtools.first().expect("actual first tool choice").clone();
        tools.subtools = (0..20).map(|index| {
            let mut choice = first.clone();
            choice.label = format!("Tool choice {index}").into();
            choice
        }).collect();
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        app.set_accessibility_active(true);
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 0 });
        let frame = app.build_scene(viewport, 1., 0);
        app.on_scene_submitted(1);
        app.notify(AppEvent::ScenePresented { scene_seq: 1, retain_from: 1, scroll_offsets: Arc::from([]), transform_offsets: Arc::from([]), pointer: None, now_ns: 1 });
        let row = |app: &mut CapyCtkApp| app.build_a11y_tree().nodes.into_iter().find_map(|(_, node)| {
            (node.author_id() == Some("tool-subtool-1")).then(|| node.bounds()).flatten()
        }).expect("mounted second tool accessibility row");
        let before = row(&mut app);
        let point = [((before.x0 + before.x1) * 0.5) as f32, ((before.y0 + before.y1) * 0.5) as f32];
        let target = frame.direct_scroll_targets.iter().find(|target| target.viewport_rect.contains(point) && target.max_scroll_y >= 40.).expect("mounted tool scroll");
        let mut receipt = ctk_runtime::state::PresentedHitSnapshot::default();
        receipt.scene_seq = 1;
        let out = app.handle_input(AppInput::Scroll { presentation: Some(Arc::new(receipt)), pos: point, delta: [0., 40.], gesture: ctk::ScrollGesture::Detent, modifiers: Default::default(), input_ns: 2, now_ns: 2 });
        assert!(out.consumed && !out.dirty.rebuild);
        app.notify(AppEvent::ScrollOffsetSync { key: target.key, offset_y: 40. });
        let future = app.build_scene(viewport, 1., 3);
        app.on_scene_submitted(2);
        assert_eq!(row(&mut app), before, "unpresented compositor offset and future scene do not move semantics");
        app.notify(AppEvent::ScenePresented { scene_seq: 1, retain_from: 1, scroll_offsets: Arc::from([ctk::PresentedScroll { key: target.key, offset_y: 40., coasting: false }]), transform_offsets: Arc::from([]), pointer: None, now_ns: 3 });
        let after = row(&mut app);
        assert_eq!(after.y0, before.y0 - 40., "actual direct-scroll offset must move the retained semantic row");
        let offsets = future.direct_scroll_targets.iter().map(|target| ctk::PresentedScroll { key: target.key, offset_y: future.scene.scrolls.get(target.scroll_id).unwrap().offset.current()[1], coasting: false }).collect::<Arc<[_]>>();
        assert_eq!(offsets.iter().find(|s| s.key == target.key).map(|s| s.offset_y), Some(40.), "replacement scene preserves the subthreshold offset of retained commands");
        app.notify(AppEvent::ScenePresented { scene_seq: 2, retain_from: 1, scroll_offsets: offsets, transform_offsets: Arc::from([]), pointer: None, now_ns: 4 });
        let second = row(&mut app);
        assert_eq!(second, after, "newly presented retained scene keeps actual scrolled geometry");
        app.notify(AppEvent::ScenePresented { scene_seq: 1, retain_from: 1, scroll_offsets: Arc::from([ctk::PresentedScroll { key: target.key, offset_y: 0., coasting: false }]), transform_offsets: Arc::from([]), pointer: None, now_ns: 5 });
        assert_eq!(row(&mut app), second, "stale prior scene receipt cannot overwrite the currently presented bounds");
    }

    #[test]
    fn routed_two_finger_undo_uses_device_time_when_the_last_release_is_delayed() {
        use ctk::PointerPhase::{Down, Up};
        use ctk_runtime::router::{ContentEventSink, InputRouter, InputTimestamp, RouterInput, TouchInput, dispatch_content_action};
        use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiSender};

        let viewport = [1600., 1000.];
        let (mut session, _, _) = measured_presentation_session(viewport);
        let initial = session.state().layers.len();
        let mut router = InputRouter::new(Arc::new(RuntimeCore::default()),
            CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)), ShellUiSender::from_channel(mpsc::channel().0));
        let (owner, inbox) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let sink: Arc<dyn ContentEventSink> = Arc::new(CapyContentSink::new(owner, Arc::new(wayland_pen_device_info)));
        for (slot, phase, event_ms, receipt_ms) in [(0, Down, 1000, 1000), (1, Down, 1010, 1010),
            (0, Up, 1075, 1075), (1, Up, 1090, 1540)] {
            assert_eq!(session.state().layers.len(), initial);
            router.handle(RouterInput::Touch { scale: 1., contacts: vec![TouchInput { slot, phase, press_grant: None, position_logical: (phase == Down).then_some([750. + 100. * slot as f32, 500.]), time: InputTimestamp::new(event_ms * 1_000_000, receipt_ms * 1_000_000) }] }, |a| { dispatch_content_action(Some(&sink), a); });
            let OwnerMsg::Touch(contacts) = inbox.try_recv().unwrap() else { panic!("expected canvas contact") };
            for contact in contacts { contact.apply(&mut session, viewport, 1.).unwrap(); }
        }
        assert_eq!(session.state().layers.len(), initial - 1, "the 90 ms chord undoes the last layer");
    }

    #[test]
    fn routed_canvas_wheel_and_touchpad_scroll_drive_the_shared_camera_mapping_and_platform_momentum_never_pans_it() {
        use ctk::KeyModifiers;
        use ctk_runtime::router::{ContentEventSink, InputRouter, RouterInput, ScrollDelta, ScrollMotion, ScrollPhase, ScrollSource, dispatch_content_action};
        use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiMsg, ShellUiSender};
        use layer_ui::ScrollAmount::{Detents, Pixels};

        let (viewport, scale) = ([1600., 1000.], 2.);
        let shared = Arc::new(RuntimeCore::default());
        let mut chrome = ctk_scene::HitRegionBuilder::new(CapyCtkApp::corner_curve());
        chrome.push(ctk_scene::Rect::new(0., 0., 300., 1000.), true, None);
        shared.ui.set_hit_regions(chrome.build());
        let (ui_tx, ui_rx) = mpsc::channel();
        let mut router = InputRouter::new(shared, CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)),
            ShellUiSender::from_channel(ui_tx));
        let (owner, inbox) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let sink: Arc<dyn ContentEventSink> = Arc::new(CapyContentSink::new(owner, Arc::new(wayland_pen_device_info)));
        let scroll = |pos, motion, modifiers| RouterInput::Scroll {
            position_logical: Some(pos), scale, motion, modifiers, time_ns: 40 };
        let (plain, ctrl, shift) = (KeyModifiers::default(), KeyModifiers { ctrl: true, ..Default::default() },
            KeyModifiers { shift: true, ..Default::default() });
        for (motion, modifiers, gtk_amount) in [
            (ScrollMotion::wheel([0, -120]), ctrl, Detents([0., -1.])),
            (ScrollMotion::wheel([0, 60]), plain, Detents([0., 0.5])),
            (ScrollMotion::wheel([0, 240]), shift, Detents([0., 2.])),
            (ScrollMotion::pixels(ScrollSource::Touchpad, [12., -30.]), plain, Pixels([12., -30.])),
        ] {
            let routed_session = || measured_preset(viewport, Platform::Gtk, layer_ui::WorkspacePreset::initial(Platform::Gtk, false), scale).0;
            let (mut routed, mut reference) = (routed_session(), routed_session());
            let before = (routed.state().camera.zoom, routed.state().camera.translation);
            router.handle(scroll([800., 500.], motion, modifiers), |a| { dispatch_content_action(Some(&sink), a); });
            let OwnerMsg::Scroll(content) = inbox.try_recv().unwrap() else { panic!("expected canvas scroll") };
            assert_eq!(content.position_physical, [1600., 1000.]);
            crate::owner_state::scroll_canvas(&mut routed, content, scale).unwrap();
            reference.scroll([1600., 1000.], gtk_amount.logical_pixels(), scale, modifiers.ctrl, modifiers.shift).unwrap();
            let camera = (routed.state().camera.zoom, routed.state().camera.translation);
            assert_ne!(camera, before, "{motion:?} must move the camera");
            assert_eq!(camera, (reference.state().camera.zoom, reference.state().camera.translation), "{motion:?}");
        }
        for phase in [ScrollPhase::Momentum, ScrollPhase::MomentumEnd] {
            let mut routed = measured_preset(viewport, Platform::Gtk, layer_ui::WorkspacePreset::initial(Platform::Gtk, false), scale).0;
            let before = (routed.state().camera.zoom, routed.state().camera.translation);
            let momentum = ScrollMotion { source: ScrollSource::Touchpad, delta: ScrollDelta::Pixels([12., -30.]), phase, host_momentum: true };
            router.handle(scroll([800., 500.], momentum, plain), |a| { dispatch_content_action(Some(&sink), a); });
            let OwnerMsg::Scroll(content) = inbox.try_recv().unwrap() else { panic!("expected canvas scroll") };
            crate::owner_state::scroll_canvas(&mut routed, content, scale).unwrap();
            assert_eq!((routed.state().camera.zoom, routed.state().camera.translation), before,
                "{phase:?}: an orphan momentum packet without a live pan leaves the canvas still");
        }
        let mut routed = measured_preset(viewport, Platform::Gtk, layer_ui::WorkspacePreset::initial(Platform::Gtk, false), scale).0;
        let mut momentum_state = crate::owner_state::CanvasPanMomentum::default();
        let before = routed.state().camera.translation;
        let ms = 1_000_000;
        let seq = [
            (ScrollMotion { source: ScrollSource::Touchpad, delta: ScrollDelta::Pixels([6., -10.]), phase: ScrollPhase::Update, host_momentum: true }, 10 * ms),
            (ScrollMotion { source: ScrollSource::Touchpad, delta: ScrollDelta::Pixels([0., 0.]), phase: ScrollPhase::End, host_momentum: true }, 18 * ms),
            (ScrollMotion { source: ScrollSource::Touchpad, delta: ScrollDelta::Pixels([12., -20.]), phase: ScrollPhase::Momentum, host_momentum: true }, 26 * ms),
            (ScrollMotion { source: ScrollSource::Touchpad, delta: ScrollDelta::Pixels([6., -10.]), phase: ScrollPhase::Momentum, host_momentum: true }, 34 * ms),
            (ScrollMotion { source: ScrollSource::Touchpad, delta: ScrollDelta::Pixels([0., 0.]), phase: ScrollPhase::MomentumEnd, host_momentum: true }, 42 * ms),
        ];
        for (motion, at) in seq {
            router.handle(RouterInput::Scroll { position_logical: Some([800., 500.]), scale, motion, modifiers: plain, time_ns: at },
                |a| { dispatch_content_action(Some(&sink), a); });
            let OwnerMsg::Scroll(content) = inbox.try_recv().unwrap() else { panic!("expected canvas scroll") };
            momentum_state.scroll(&mut routed, content, scale, at).unwrap();
        }
        for (axis, (&start, delta)) in before.iter().zip([-24., 40.]).enumerate() {
            assert!((routed.state().camera.translation[axis] - (start + delta * scale)).abs() < 1e-3, "axis {axis}");
        }
        assert!(!momentum_state.is_coasting());
        assert_eq!(momentum_state.next_deadline_ns(), None);
        router.handle(scroll([100., 500.], ScrollMotion::wheel([0, 120]), plain), |_| panic!("chrome wheel reached the canvas"));
        assert!(matches!(ui_rx.try_recv(), Ok(ShellUiMsg::Scroll { delta_logical: [0., 48.], .. })));
        assert!(inbox.try_recv().is_err());
    }

    #[test]
    fn wheel_zoom_keeps_its_speed_curve_while_pinch_matches_exact_scale_at_every_speed() {
        use ctk::KeyModifiers;
        use ctk_runtime::router::{ContentEventSink, InputRouter, RouterInput, ScrollMotion, ScrollSource, dispatch_content_action};
        use ctk_runtime::state::{CompSender, GesturePhase, RuntimeCore, ShellUiSender};

        let (viewport, scale) = ([1600., 1000.], 2.);
        let anchor_logical = [700., 450.];
        let anchor_physical = [1400., 900.];
        let ctrl = KeyModifiers { ctrl: true, ..Default::default() };

        for zoom_speed in [0.25_f32, 1.0, 4.0] {
            let mut session = measured_preset(viewport, Platform::Gtk, layer_ui::WorkspacePreset::initial(Platform::Gtk, false), scale).0;
            session.dispatch(layer_ui::UiAction::Preferences {
                action: layer_ui::PreferenceAction::Edit {
                    id: layer_ui::PreferenceId::ZoomSpeed,
                    value: layer_ui::PreferenceValue::Number(zoom_speed),
                },
            }).unwrap();

            let shared = Arc::new(RuntimeCore::default());
            let mut router = InputRouter::new(
                shared,
                CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)),
                ShellUiSender::from_channel(mpsc::channel().0),
            );
            let (owner, inbox) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
            let sink: Arc<dyn ContentEventSink> = Arc::new(CapyContentSink::new(owner, Arc::new(wayland_pen_device_info)));

            let before_wheel = session.state().camera.zoom;
            router.handle(
                RouterInput::Scroll {
                    position_logical: Some(anchor_logical),
                    scale,
                    motion: ScrollMotion::pixels(ScrollSource::Unknown, [0.0, -100.0]),
                    modifiers: ctrl,
                    time_ns: 10,
                },
                |action| { dispatch_content_action(Some(&sink), action); },
            );
            let OwnerMsg::Scroll(content) = inbox.try_recv().unwrap() else { panic!("expected canvas scroll") };
            crate::owner_state::scroll_canvas(&mut session, content, scale).unwrap();
            let expected_wheel = before_wheel * (100.0 * 0.0015 * zoom_speed).exp();
            assert!((session.state().camera.zoom - expected_wheel).abs() < 1e-4, "zoom_speed={zoom_speed}");

            let before_pinch = session.state().camera.clone();
            let doc_under_anchor = [
                (anchor_physical[0] - before_pinch.translation[0]) / before_pinch.zoom,
                (anchor_physical[1] - before_pinch.translation[1]) / before_pinch.zoom,
            ];
            let mut pinch_anchor = None;
            let mut run_pinch = |session: &mut layer_ui::UiSession<TestDummyRenderer>, phase, gesture_scale| {
                router.handle(
                    RouterInput::Pinch {
                        phase,
                        origin_logical: Some(anchor_logical),
                        delta_logical: [0.0, 0.0],
                        scale_factor: scale,
                        gesture_scale: Some(gesture_scale),
                        rotation_radians: 0.0,
                        time_ns: 100,
                        explicit_end: false,
                    },
                    |action| { dispatch_content_action(Some(&sink), action); },
                );
                let OwnerMsg::Pinch { phase, origin_physical, delta_physical, scale: s, rotation, .. } = inbox.try_recv().unwrap() else {
                    panic!("expected pinch");
                };
                match phase {
                    GesturePhase::Begin => {
                        pinch_anchor = Some((origin_physical, 1.0_f32));
                        session.begin_view_gesture();
                    }
                    GesturePhase::Update => {
                        let (from, prev) = pinch_anchor.unwrap();
                        let to = [from[0] + delta_physical[0], from[1] + delta_physical[1]];
                        session.multi_touch_gesture(from, to, s / prev, rotation).unwrap();
                        pinch_anchor = Some((to, s));
                    }
                    GesturePhase::End | GesturePhase::Cancel => pinch_anchor = None,
                }
            };
            run_pinch(&mut session, GesturePhase::Begin, 1.0);
            run_pinch(&mut session, GesturePhase::Update, 1.5);
            run_pinch(&mut session, GesturePhase::Update, 2.0);
            let after_double = session.state().camera.clone();
            assert!((after_double.zoom / before_pinch.zoom - 2.0).abs() < 1e-4, "zoom_speed={zoom_speed}");
            for axis in 0..2 {
                let doc_after = (anchor_physical[axis] - after_double.translation[axis]) / after_double.zoom;
                assert!((doc_after - doc_under_anchor[axis]).abs() < 1e-2, "anchor drifted on axis {axis}");
            }
            run_pinch(&mut session, GesturePhase::Update, 1.0);
            run_pinch(&mut session, GesturePhase::End, 1.0);
            assert!((session.state().camera.zoom / before_pinch.zoom - 1.0).abs() < 1e-4, "zoom_speed={zoom_speed}");
        }
    }

    #[test]
    fn canvas_pan_momentum_respects_decay_host_momentum_cancel_modifiers_and_quiet_timing() {
        use ctk::{GlideSource::{App, Platform as System}, KeyModifiers, ScrollGesture::{Detent, End, Held, Lift, Momentum, Stream}};
        use ctk_runtime::router::{ContentScroll, ScrollDelta};

        let (plain, ctrl, ms) = (KeyModifiers::default(), KeyModifiers { ctrl: true, ..Default::default() }, 1_000_000);
        let canvas = || (measured_preset([1600., 1000.], Platform::Gtk, layer_ui::WorkspacePreset::initial(Platform::Gtk, false), 1.).0, crate::owner_state::CanvasPanMomentum::default());
        let send = |(session, momentum): &mut (layer_ui::UiSession<TestDummyRenderer>, crate::owner_state::CanvasPanMomentum), delta, gesture, modifiers, at_ms: u64| {
            let scroll = ContentScroll { position_physical: [800., 500.], delta: ScrollDelta::Pixels(delta), gesture, modifiers, time_ns: at_ms * ms };
            momentum.scroll(session, scroll, 1., at_ms * ms).unwrap();
        };

        let mut decayed = canvas();
        for (i, d) in [4.0, 9.0, 12.0, 12.0].into_iter().chain((1..=40).map(|k| 12.0 * 0.92_f32.powi(k))).enumerate() {
            send(&mut decayed, [0., d], Stream(App), plain, i as u64 * 16);
        }
        let due = decayed.1.next_deadline_ns().unwrap();
        assert!(!decayed.1.poll_release(due), "momentum that the platform already sent is not extended");

        let mut cancelled = canvas();
        send(&mut cancelled, [0., 12.], Held, plain, 10);
        send(&mut cancelled, [0., 0.], End, plain, 18);
        let after_cancel = cancelled.0.state().camera.translation;
        send(&mut cancelled, [0., 12.], Momentum, plain, 26);
        assert_eq!((cancelled.0.state().camera.translation, cancelled.1.is_coasting()), (after_cancel, false));

        let mut ctrl_tail = canvas();
        let zoom = ctrl_tail.0.state().camera.zoom;
        send(&mut ctrl_tail, [0., 12.], Held, plain, 10);
        let panned = ctrl_tail.0.state().camera.translation;
        send(&mut ctrl_tail, [0., 12.], Momentum, ctrl, 18);
        assert_eq!(ctrl_tail.0.state().camera.zoom, zoom, "a pan's momentum never turns into a zoom");
        assert_ne!(ctrl_tail.0.state().camera.translation, panned);

        let mut zoomed = canvas();
        send(&mut zoomed, [0., 12.], Held, ctrl, 10);
        send(&mut zoomed, [0., 0.], Lift(System), plain, 18);
        let after_zoom = zoomed.0.state().camera.clone();
        send(&mut zoomed, [0., 12.], Momentum, plain, 26);
        assert_eq!((zoomed.0.state().camera.zoom, zoomed.0.state().camera.translation), (after_zoom.zoom, after_zoom.translation), "a zoom's momentum never turns into a pan");

        let mut late = canvas();
        for i in 0..6 { send(&mut late, [0., 12.], Held, plain, i * 8); }
        send(&mut late, [0., 0.], Lift(System), plain, 48);
        let due = late.1.next_deadline_ns().unwrap();
        assert!(!late.1.poll_release(due) && late.1.next_deadline_ns().is_none());
        let before = late.0.state().camera.translation;
        send(&mut late, [0., 12.], Momentum, plain, 200);
        assert_ne!(late.0.state().camera.translation, before, "momentum that comes late still moves the canvas");

        let mut stopped = canvas();
        for i in 0..6 { send(&mut stopped, [0., 12.], Stream(System), plain, i * 8); }
        stopped.1.stop();
        let before = stopped.0.state().camera.translation;
        for i in 6..12 { send(&mut stopped, [0., 11.], Stream(System), plain, i * 8); }
        assert_eq!(stopped.0.state().camera.translation, before, "the rest of a stopped swipe is ignored");
        send(&mut stopped, [0., -11.], Stream(System), plain, 96);
        assert_ne!(stopped.0.state().camera.translation, before, "a swipe the other way moves the canvas again");

        let mut quiet = canvas();
        for (i, d) in [4.0, 9.0, 12.0, 13.0, 14.0, 14.0].into_iter().enumerate() { send(&mut quiet, [d, 0.], Stream(App), plain, i as u64 * 8); }
        assert!(!quiet.1.poll_release(79 * ms));
        assert!(quiet.1.poll_release(95 * ms) && quiet.1.is_coasting());
        send(&mut quiet, [0., 0.], Lift(App), plain, 120);
        assert!(quiet.1.is_coasting());

        let mut no_glide = canvas();
        for i in 0..6 {
            send(&mut no_glide, [0., 48.], Detent, plain, i * 8);
            send(&mut no_glide, [0., -10.], Held, ctrl, i * 8);
        }
        assert_eq!((no_glide.1.next_deadline_ns(), no_glide.1.is_coasting()), (None, false));
    }

    #[test]
    fn a_trackpad_swipe_glides_the_same_way_on_the_canvas_and_in_a_panel_on_every_platform() {
        use ctk::KeyModifiers;
        use ctk_runtime::router::{ContentEventSink, InputRouter, RouterInput, ScrollDelta, ScrollMotion, ScrollPhase::{self, Cancel, End, Momentum, MomentumEnd, Unknown, Update}, ScrollSource::{self, Touchpad}, dispatch_content_action};
        use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiSender};

        #[derive(Debug, PartialEq)]
        enum After { Glides, FollowsThePlatform, Stays }
        let ms = 1_000_000u64;
        let started = |update: ctk::Update<()>| update.effects_iter().find_map(|effect| match effect { ctk::Effect::StartFling(fling) => Some(*fling), _ => None });
        let tail = |phase| (1..=24).map(move |i| (15.0 * 0.86_f32.powi(i), phase, 72 + 8 * i as u64)).collect::<Vec<_>>();
        type Packets = Vec<(f32, ScrollPhase, u64)>;
        let platforms: [(&str, ScrollSource, bool, ScrollPhase, Packets, After); 9] = [
            ("Linux, iPad or Android trackpad", Touchpad, false, Update, vec![(0., End, 80)], After::Glides),
            ("Linux, iPad or Android trackpad, fingers rest first", Touchpad, false, Update, vec![(0., End, 200)], After::Stays),
            ("Android or iPad, cancelled by the system", Touchpad, false, Update, vec![(0., Cancel, 80)], After::Stays),
            ("Mac", Touchpad, true, Update, [vec![(0., End, 76)], tail(Momentum), vec![(0., MomentumEnd, 272)]].concat(), After::FollowsThePlatform),
            ("Mac with scroll inertia off", Touchpad, true, Update, vec![(0., End, 80)], After::Stays),
            ("Mac or Windows browser", ScrollSource::Unknown, true, Unknown, tail(Unknown), After::FollowsThePlatform),
            ("Mac or Windows browser, fingers stop dead", ScrollSource::Unknown, true, Unknown, vec![], After::Stays),
            ("Linux browser", ScrollSource::Unknown, false, Unknown, vec![], After::Glides),
            ("Linux browser with momentum of its own", ScrollSource::Unknown, false, Unknown, tail(Unknown), After::FollowsThePlatform),
        ];
        for (platform, source, host_momentum, fingers, rest, after) in platforms {
            let mut router = InputRouter::new(Arc::new(RuntimeCore::default()), CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)), ShellUiSender::from_channel(mpsc::channel().0));
            let (owner, inbox) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
            let sink: Arc<dyn ContentEventSink> = Arc::new(CapyContentSink::new(owner, Arc::new(wayland_pen_device_info)));
            let mut session = measured_preset([1600., 1000.], Platform::Gtk, layer_ui::WorkspacePreset::initial(Platform::Gtk, false), 1.).0;
            let start = session.state().camera.translation[1];
            let mut canvas = crate::owner_state::CanvasPanMomentum::default();
            let mut scene = ctk_scene::SceneTransaction::empty(ctk_scene::Size::new(200.0, 400.0), 1.0);
            let transform_id = scene.transforms.push(Some(ctk_scene::TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
            let scroll_id = scene.scrolls.push(ctk_scene::ScrollNode { offset: Default::default(), content_size: ctk_scene::Size::new(200.0, 9400.0), viewport_size: ctk_scene::Size::new(200.0, 400.0), transform: transform_id });
            let binding = ctk::ScrollBinding { built_offset_y: 0.0, scroll_id, transform_id, viewport_rect: ctk_scene::Rect::new(0.0, 0.0, 200.0, 400.0), max_scroll_y: 9000.0, axis: ctk::GestureAxis::Vertical };
            let mut panel = ctk::ScrollView::new(ctk::ScrollAreaKey(9));
            panel.on_binding(binding, ctk::LayoutPhase::Stable);

            let packets: Packets = (0..10).map(|i| (12.0 + 0.3 * i as f32, fingers, 8 * i as u64)).chain(rest).collect();
            let mut glide = None;
            let mut last = 0;
            for (delta, phase, at) in &packets {
                last = at * ms;
                let motion = ScrollMotion { source, delta: ScrollDelta::Pixels([0., *delta]), phase: *phase, host_momentum };
                router.handle(RouterInput::Scroll { position_logical: Some([800., 500.]), scale: 1., motion, modifiers: KeyModifiers::default(), time_ns: last },
                    |a| { dispatch_content_action(Some(&sink), a); });
                let OwnerMsg::Scroll(scroll) = inbox.try_recv().unwrap() else { panic!("expected canvas scroll") };
                canvas.scroll(&mut session, scroll, 1., last).unwrap();
                let input = ctk::ScrollInput::new([100.0, 200.0], [0.0, *delta], last).with_gesture(scroll.gesture, last);
                glide = glide.or(started(panel.handle_scroll(&input, binding)));
            }
            assert_eq!(canvas.next_deadline_ns(), panel.scroll_release_due(), "{platform}: both wait equally long for the fingers");
            if let Some(due) = canvas.next_deadline_ns() {
                last = due;
                canvas.poll_release(due);
                glide = glide.or(started(panel.release_scroll(due)));
            }
            let sent: f32 = packets.iter().map(|packet| packet.0).sum();
            assert_eq!((canvas.is_coasting(), glide.is_some()), (after == After::Glides, after == After::Glides), "{platform}: canvas and panel");
            for frame in 1..=300 {
                let _ = canvas.step_coast(&mut session, 1., last + frame * 8_333_333).unwrap();
            }
            let moved = start - session.state().camera.translation[1];
            let panel_at = glide.map_or(panel.shown_offset_y(), |f| f.settle.target());
            assert!((moved - panel_at).abs() < 0.05, "{platform}: the canvas moved {moved} and the panel {panel_at}");
            assert!(if after == After::Glides { moved > 1.5 * sent } else { (moved - sent).abs() < 1e-2 }, "{platform}: {moved} px for {sent} px of input");
        }
    }

    fn mounted_edge_gesture(router: &mut ctk_runtime::router::InputRouter, session: &mut layer_ui::UiSession<TestDummyRenderer>,
        viewport: [f32; 2], start: [f32; 2]) -> Vec<(crate::owner_state::CanvasTouch, layer_ui::InputReply)> {
        use ctk_runtime::router::{dispatch_content_action, ContentEventSink, InputTimestamp, RouterInput, TouchInput};
        let (owner, inbox) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let sink: Arc<dyn ContentEventSink> = Arc::new(CapyContentSink::new(owner, Arc::new(wayland_pen_device_info)));
        let mut samples = Vec::new();
        for (phase, dx, ms) in [(ctk::PointerPhase::Down, 0., 1), (ctk::PointerPhase::Move, 48., 20), (ctk::PointerPhase::Up, 64., 180)] {
            router.handle(RouterInput::Touch { scale: 1., contacts: vec![TouchInput { slot: 0, phase, position_logical: Some([start[0] + dx, start[1]]), press_grant: None, time: InputTimestamp::same(ms * 1_000_000) }] }, |a| { dispatch_content_action(Some(&sink), a); });
            for message in inbox.try_iter() {
                let OwnerMsg::Touch(contacts) = message else { panic!("unexpected touch owner") };
                for contact in contacts {
                    let reply = contact.clone().apply(session, viewport, 1.).unwrap();
                    samples.push((contact, reply));
                }
            }
        }
        samples
    }

    #[test]
    fn delayed_scene_presentation_routes_down_to_visible_owner_and_part() {
        use ctk::{KeyModifiers, MouseButton};
        use ctk_runtime::router::{InputRouter, InputTimestamp, RouterAction, RouterInput};
        use ctk_runtime::state::{
            CompMsg, CompSender, Delivery, SharedState, ShellUiSender, UiMsg,
        };
        use ctk_runtime::ui::start_ui_loop;
        use layer_ui::{CommandId, LayerAction, UiAction, UiSnapshot};
        use layer_ui_app::TargetQuery;
        use std::time::Duration;

        let viewport = [1600.0_f32, 1000.0_f32];
        let (mut session, mut snap, mut seq) = measured_presentation_session(viewport);
        let motion = session.dispatch(UiAction::SystemMotionChanged { reduced: true }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, motion, seq);
        assert!(snap.settings.reduced_motion);
        let layer_a = snap.document.layers[0].id;

        let shared = Arc::new(SharedState::<UiSnapshot>::default());
        shared.shell.layout.store(Arc::new(ctk_runtime::state::ShellLayout {
            geometry_epoch: 1,
            size: SurfaceSize::Logical([viewport[0] as u32, viewport[1] as u32]),
            configured: true,
            ..ctk_runtime::state::ShellLayout::default()
        }));
        let (ui_slot, ui_tx, ui_rx) = crate::capy_app::test_ui_channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let (action_tx, action_rx) = mpsc::channel();
        let (owner, _owner_rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let ui_handle = start_ui_loop(ui_slot, 
            CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default())),
            Arc::clone(&shared),
            ui_tx.clone(),
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(TestNoopWaker)),
            Box::new(|_, _, _| Box::new(TestNoopA11y)),
            Arc::new(TestActionSink(action_tx)),
            Arc::new(TestNoopShell),
            Arc::new(ctk_runtime::services::UnsupportedServices::default()),
        ).unwrap();
        let mut router = InputRouter::new(
            shared.runtime_core(),
            CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)),
            ShellUiSender::from_ui_tx(ui_tx.clone()),
        );
        let sync_only = || {
            let (tx, rx) = mpsc::channel();
            ui_tx.send(UiMsg::App(CapyUiEvent::Sync(tx), Delivery::AfterRender)).unwrap();
            rx.recv_timeout(Duration::from_secs(2)).expect("ui sync");
        };
        let query_target = |q: TargetQuery| {
            let (tx, rx) = mpsc::channel();
            ui_tx.send(UiMsg::App(CapyUiEvent::QueryTarget(q, tx), Delivery::Inline)).unwrap();
            rx.recv_timeout(Duration::from_secs(2)).expect("query").expect("rect")
        };
        let take_latest_scene = || {
            let mut latest = None;
            for msg in comp_rx.try_iter() {
                if let CompMsg::Scene { frame, .. } = msg {
                    latest = Some((frame.scene_seq, frame));
                }
            }
            latest.expect("submitted scene")
        };

        ui_tx.send(UiMsg::Viewport(ctk_runtime::state::SurfaceConfigure::from_layout(&shared.shell.layout.load(), 1, false, 0))).unwrap();
        let all = layer_ui::UiChange { revision: session.state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
        snap = snap.publish_session(&mut session, all, seq);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        sync_only();
        assert_eq!(shared.ui.presented_scene_seq(), 0, "unpresented scene must not publish hits");
        let (_, hits_a) = take_latest_scene();
        shared.ui.present_frame(&hits_a);
        sync_only();
        let canvas = session.layout(viewport).work_area;
        let ink = [canvas.x + 16., canvas.y + canvas.height * 0.5];
        let panel = [canvas.x - 24., canvas.y + 40.];
        assert!(shared.ui.presented_hits().regions.opaque_at(panel));
        let from_chrome = mounted_edge_gesture(&mut router, &mut session, viewport, panel);
        assert!(from_chrome.is_empty(), "panel contact escaped to the canvas channel");
        assert_eq!(session.layout(viewport).work_area, canvas);
        let samples = mounted_edge_gesture(&mut router, &mut session, viewport, ink);
        assert_eq!(samples.iter().map(|(contact, _)| contact.phase).collect::<Vec<_>>(), [ContactPhase::Down, ContactPhase::Move, ContactPhase::Up]);
        assert_eq!(samples[1].1.edge_cursor, Some("col-resize"));
        assert!(session.layout(viewport).work_area.x > canvas.x + 20.);
        session.dispatch(UiAction::Invoke { command: CommandId::UndoWorkspace }).unwrap();
        let stale = mounted_edge_gesture(&mut router, &mut session, viewport, ink);
        assert!(stale.iter().all(|(_, reply)| reply.edge_cursor.is_none() && !reply.edge_pending));
        assert_eq!(session.layout(viewport).work_area, canvas);
        seq += 1;
        let all = layer_ui::UiChange { revision: session.state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
        snap = snap.publish_session(&mut session, all, seq);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        sync_only();
        let (seq_a, hits_a) = take_latest_scene();
        shared.ui.present_frame(&hits_a);
        sync_only();
        let samples = mounted_edge_gesture(&mut router, &mut session, viewport, ink);
        assert!(samples.iter().all(|(c, _)| matches!(c.route, ctk_runtime::router::ContactRoute::SingleGesture(_))));
        assert_eq!(samples[1].1.edge_cursor, Some("col-resize"));
        assert!(session.layout(viewport).work_area.x > canvas.x + 32.);
        session.dispatch(UiAction::Invoke { command: CommandId::UndoWorkspace }).unwrap();
        let row_a_rect = query_target(TargetQuery::LayerRow(layer_a));
        let row_pixel = [row_a_rect.x + row_a_rect.width * 0.5, row_a_rect.y + row_a_rect.height * 0.5];
        let blend_rect = query_target(TargetQuery::LayerBlend);
        let blend_pixel = [blend_rect.x + blend_rect.width * 0.5, blend_rect.y + blend_rect.height * 0.5];

        let c_add = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c_add, seq);
        let layer_b = snap.document.layers[0].id;
        assert_ne!(layer_a, layer_b);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        sync_only();
        let (seq_b, hits_b) = take_latest_scene();
        assert!(seq_b > seq_a);
        assert_eq!(shared.ui.presented_scene_seq(), seq_a, "delayed B must keep A presented");

        let _ = action_rx.try_iter().count();
        let mods = KeyModifiers::default();
        let base = shared.now_ns();
        let mut click = |pt: [f32; 2], t: u64| -> Vec<RouterAction> {
            let t = base + t;
            let mut out = Vec::new();
            router.handle(
                RouterInput::PointerMove { buttons: None, position_logical: pt, scale: 1.0, modifiers: mods, time: InputTimestamp::same(t) },
                |a| out.push(a),
            );
            router.handle(
                RouterInput::PointerButton {
                    button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods,
                    press_grant: None, time: InputTimestamp::same(t + 5),
                },
                |a| out.push(a),
            );
            router.handle(
                RouterInput::PointerButton {
                    button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods,
                    press_grant: None, time: InputTimestamp::same(t + 10),
                },
                |a| out.push(a),
            );
            out
        };

        let _ = click(row_pixel, 100);
        sync_only();
        let before_ack: Vec<UiAction> = action_rx
            .try_iter()
            .filter_map(|a| match a { CapyAction(OwnerMsg::DispatchAsync { action, .. }) => Some(action), _ => None })
            .collect();
        assert!(
            before_ack.iter().any(|a| matches!(a.unscoped(), UiAction::Layer { action: LayerAction::SelectRow { id, extend: false, toggle: false } } if *id == layer_a)),
            "click before B presentation must select visible layer A ({layer_a}), got {before_ack:?}"
        );

        shared.ui.present_frame(&hits_b);
        sync_only();
        let _ = action_rx.try_iter().count();
        let _ = click(row_pixel, 200);
        sync_only();
        let after_ack: Vec<UiAction> = action_rx
            .try_iter()
            .filter_map(|a| match a { CapyAction(OwnerMsg::DispatchAsync { action, .. }) => Some(action), _ => None })
            .collect();
        assert!(
            after_ack.iter().any(|a| matches!(a.unscoped(), UiAction::Layer { action: LayerAction::SelectRow { id, extend: false, toggle: false } } if *id == layer_b)),
            "click after B presentation must select layer B ({layer_b}), got {after_ack:?}"
        );

        let c_zen = session
            .dispatch(UiAction::Invoke { command: CommandId::ZenMode })
            .unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c_zen, seq);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        sync_only();
        let (seq_c, hits_c) = take_latest_scene();
        assert!(seq_c > seq_b);

        let pre_zen = click(blend_pixel, 300);
        assert!(
            !pre_zen.iter().any(|a| matches!(a, RouterAction::ContentPointer { .. })),
            "before Zen scene C is presented, blend pixel must still hit UI chrome"
        );
        shared.ui.present_frame(&hits_c);
        sync_only();
        let post_zen = click(blend_pixel, 400 + 2 * ctk::DEFAULT_DOUBLE_CLICK_NS);
        assert!(
            post_zen.iter().any(|a| matches!(a, RouterAction::ContentPointer { phase: PointerPhase::Down, .. })),
            "after Zen scene C is presented, blend pixel must route to canvas content"
        );

        let c_unzen = session.dispatch(UiAction::Invoke { command: CommandId::ZenMode }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c_unzen, seq);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        sync_only();
        let (_seq_d, hits_d) = take_latest_scene();
        shared.ui.present_frame(&hits_d);
        sync_only();
        let candidates: Vec<_> = hits_d.scene.hit_regions.0.iter().map(|hit| [
            hit.rect.x + hit.rect.width * 0.5, hit.rect.y + hit.rect.height * 0.5,
        ]).collect();
        let (probe_tx, probe_rx) = mpsc::channel();
        ui_tx.send(UiMsg::App(CapyUiEvent::QueryHits(candidates.clone(), probe_tx), Delivery::Inline)).unwrap();
        let hits = probe_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let wedge = candidates.into_iter().zip(hits).find_map(|(pos, hit)|
            hit.is_some_and(|h| h.contains("ToolbarSize(")).then_some(pos)
        ).expect("real mounted brush wedge hit");
        let _ = action_rx.try_iter().count();
        let _ = click(wedge, 500 + 2 * ctk::DEFAULT_DOUBLE_CLICK_NS);
        sync_only();
        for msg in action_rx.try_iter() {
            if let CapyAction(OwnerMsg::DispatchAsync { action, .. }) = msg {
                let change = session.dispatch(action).unwrap();
                seq += 1;
                snap = snap.publish_session(&mut session, change, seq);
            }
        }
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        sync_only();
        let (_seq_moved, hits_moved) = take_latest_scene();
        assert!(hits_moved.scene.hit_regions.popover().is_none(), "a track click moves the knob without the preview");
        shared.ui.present_frame(&hits_moved);
        sync_only();
        let mut content = click(wedge, 500 + 4 * ctk::DEFAULT_DOUBLE_CLICK_NS);
        sync_only();
        let (_seq_preview, hits_preview) = take_latest_scene();
        let transient = hits_preview.scene.hit_regions.popover().expect("actual stationary wedge opens the nonmodal preview");
        let canvas = [viewport[0] * 0.5, viewport[1] * 0.5];
        assert!(hits_preview.scene.hit_regions.hit_test(canvas).is_none_or(|r| r.surface != Some(transient.id)) && !hits_preview.scene.hit_regions.opaque_at(canvas));
        shared.ui.present_frame(&hits_preview);
        sync_only();

        content.clear();
        router.handle(RouterInput::PointerMove { buttons: None, position_logical: canvas, scale: 1.0, modifiers: mods, time: InputTimestamp::same(515) },
            |a| content.push(a));
        router.handle(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0,
            modifiers: mods, press_grant: None, time: InputTimestamp::same(520) }, |a| content.push(a));
        assert!(matches!(content.last(), Some(RouterAction::ContentPointer { phase: PointerPhase::Down, .. })));
        assert!(!router.pointer_captured_by_ui(), "the same outside press begins the canvas contact");
        sync_only();
        let (_seq_dismissed, hits_dismissed) = take_latest_scene();
        assert!(hits_dismissed.scene.hit_regions.popover().is_none(), "the actual app closed the preview on the outside Down");
        shared.ui.present_frame(&hits_dismissed);
        let ui_receipt = shared.telemetry.newest_ui_input_ns.load(Ordering::Acquire);
        assert_eq!(ui_receipt, 520, "only the outside Down delivers a transient dismissal");
        let before = content.len();
        for i in 0..8 {
            router.handle(RouterInput::PointerMove { buttons: None, position_logical: [wedge[0], wedge[1] + i as f32],
                scale: 1.0, modifiers: mods, time: InputTimestamp::same(530 + i) }, |a| content.push(a));
        }
        router.handle(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0,
            modifiers: mods, press_grant: None, time: InputTimestamp::same(540) }, |a| content.push(a));
        sync_only();
        assert_eq!(content[before..].iter().filter(|a| matches!(a, RouterAction::ContentPointer { .. })).count(), 9);
        assert_eq!(shared.telemetry.newest_ui_input_ns.load(Ordering::Acquire), ui_receipt,
            "crossing the toolbar during canvas capture must do zero per-sample UI work");

        ui_tx.send(UiMsg::Shutdown).unwrap();
        ui_handle.join();
    }

    #[test]
    fn queued_down_keeps_its_presented_scroll_sample_within_same_scene() {
        use ctk::{KeyModifiers, MouseButton};
        use ctk_runtime::router::{InputRouter, InputTimestamp, RouterAction, RouterInput};
        use ctk_runtime::state::{CompMsg, CompSender, Delivery, SharedState, ShellUiSender, UiMsg};
        use ctk_runtime::ui::start_ui_loop;
        use layer_ui::{CommandId, LayerAction, UiAction, UiSnapshot};
        use layer_ui_app::TargetQuery;
        use std::time::Duration;

        let viewport = [1600., 1000.];
        let (mut session, mut snap, mut seq) = measured_presentation_session(viewport);
        for _ in 0..24 {
            let change = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
            seq += 1;
            snap = snap.publish_session(&mut session, change, seq);
        }
        let change = session.dispatch(UiAction::MeasurePanels { measurements: layer_ui_app::measure_panel_batch(&snap, viewport, 1., true, seq) }).unwrap();
        snap = snap.publish_session(&mut session, change, seq + 1);
        let ids = [snap.document.layers[0].id, snap.document.layers[1].id];

        let shared = Arc::new(SharedState::<UiSnapshot>::default());
        shared.shell.layout.store(Arc::new(ctk_runtime::state::ShellLayout {
            size: SurfaceSize::Logical([viewport[0] as u32, viewport[1] as u32]), configured: true,
            ..Default::default()
        }));
        let (ui_slot, ui_tx, ui_rx) = crate::capy_app::test_ui_channel();
        let (staged_tx, staged_rx) = mpsc::channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let (router_comp_tx, router_comp_rx) = mpsc::channel();
        let (action_tx, action_rx) = mpsc::channel();
        let (owner, _owner_rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let handle = start_ui_loop(ui_slot, 
            CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default())),
            shared.clone(), ui_tx.clone(), ui_rx, CompSender::new(raw_comp_tx, Arc::new(TestNoopWaker)),
            Box::new(|_, _, _| Box::new(TestNoopA11y)), Arc::new(TestActionSink(action_tx)), Arc::new(TestNoopShell),
            Arc::new(ctk_runtime::services::UnsupportedServices::default()),
        ).unwrap();
        let mut router = InputRouter::new(shared.runtime_core(), CompSender::new(router_comp_tx, Arc::new(TestNoopWaker)), ShellUiSender::from_channel(staged_tx));
        let sync = || {
            let (tx, rx) = mpsc::channel();
            ui_tx.send(UiMsg::App(CapyUiEvent::Sync(tx), Delivery::AfterRender)).unwrap();
            rx.recv_timeout(Duration::from_secs(3)).unwrap();
        };
        let target = |id| {
            let (tx, rx) = mpsc::channel();
            ui_tx.send(UiMsg::App(CapyUiEvent::QueryTarget(TargetQuery::LayerRow(id), tx), Delivery::Inline)).unwrap();
            rx.recv_timeout(Duration::from_secs(3)).unwrap().unwrap()
        };

        ui_tx.send(UiMsg::Snapshot(Arc::new(snap))).unwrap();
        sync();
        let mut frame = comp_rx.try_iter().filter_map(|msg| match msg { CompMsg::Scene { frame, .. } => Some(frame), _ => None }).last().expect("actual submitted scene");
        let seq_a = frame.scene_seq;
        shared.ui.present_frame(&frame);
        ui_tx.send(UiMsg::ScenePresented { scene_seq: seq_a }).unwrap();
        sync();
        let [a,b] = ids.map(target);
        let delta = 30.;
        let lo = a.y.max(b.y - delta);
        let hi = a.max_y().min(b.max_y() - delta);
        assert!(hi > lo, "old row A and new row B overlap at scroll sample: {a:?} {b:?}");
        let pos = [a.x + a.width * 0.5, (hi + lo) * 0.5];
        let mods = KeyModifiers::default();
        router.handle(RouterInput::PointerMove { buttons: None, position_logical: pos, scale: 1., modifiers: mods, time: InputTimestamp::same(10) }, |_| {});
        for msg in staged_rx.try_iter() { ui_tx.send(UiMsg::from(msg)).unwrap(); }
        sync();
        let _ = action_rx.try_iter().count();

        router.handle(RouterInput::Scroll { position_logical: Some(pos), scale: 1.,
            motion: ctk_runtime::router::ScrollMotion::pixels(ctk_runtime::router::ScrollSource::Touchpad, [0., delta]),
            modifiers: mods, time_ns: 20 }, |_| {});
        for msg in staged_rx.try_iter() { ui_tx.send(UiMsg::from(msg)).unwrap(); }
        sync();
        let (scroll_id, offset) = router_comp_rx.try_iter().find_map(|msg| match msg {
            CompMsg::ScrollTo { scene_seq, id, offset_y, .. } if scene_seq == seq_a => Some((id, offset_y)),
            _ => None,
        }).expect("actual input router direct-scroll request");
        assert_eq!(offset, delta);
        assert_eq!(shared.ui.presented_hits().scroll_offsets.iter().find_map(|s| frame.direct_scroll_targets.iter().any(|target| target.scroll_id == scroll_id && target.key == s.key).then_some(s.offset_y)), Some(0.));

        let mut routed = Vec::new();
        for pressed in [true, false] {
            router.handle(RouterInput::PointerButton { button: MouseButton::Primary, pressed, scale: 1., modifiers: mods, press_grant: None, time: InputTimestamp::same(shared.now_ns()) }, |a| routed.push(a));
        }
        assert!(!routed.iter().any(|a| matches!(a, RouterAction::ContentPointer { .. })));
        let staged: Vec<_> = staged_rx.try_iter().collect();
        assert!(staged.iter().any(|msg| matches!(msg, ctk_runtime::state::ShellUiMsg::Pointer { phase: ctk::PointerPhase::Down, presentation: Some(receipt), .. } if receipt.scene_seq == seq_a)));

        let mut motion = ctk::CompositorMotionState::new();
        motion.set_scroll_offset(scroll_id, offset);
        let unique = Arc::get_mut(&mut frame).expect("test compositor is sole frame owner");
        motion.apply_and_step(40, &mut unique.scene);
        shared.ui.present_frame(&frame);
        assert_eq!(shared.ui.presented_scene_seq(), seq_a);
        ui_tx.send(UiMsg::ScenePresented { scene_seq: seq_a }).unwrap();
        sync();

        let _ = action_rx.try_iter().count();
        for msg in staged { ui_tx.send(UiMsg::from(msg)).unwrap(); }
        sync();
        let selected: Vec<_> = action_rx.try_iter().filter_map(|a| match a {
            CapyAction(OwnerMsg::DispatchAsync { action, .. }) => match action.unscoped() {
                UiAction::Layer { action: LayerAction::SelectRow { id, extend: false, toggle: false } } => Some(*id),
                _ => None,
            },
            _ => None,
        }).collect();
        ui_tx.send(UiMsg::Shutdown).unwrap(); handle.join();
        assert!(selected.contains(&ids[0]), "pinned old visible row {} retargeted after same-scene scroll to {:?}; row B={}", ids[0], selected, ids[1]);
    }

    #[test]
    fn queued_down_overtaken_by_scene_b_presentation_resolves_strictly_against_scene_a() {
        use ctk::{KeyModifiers, MouseButton, PointerPhase};
        use ctk_runtime::router::{InputRouter, InputTimestamp, RouterAction, RouterInput};
        use ctk_runtime::state::{
            CompMsg, CompSender, Delivery, SharedState, ShellUiSender, UiMsg,
        };
        use ctk_runtime::ui::start_ui_loop;
        use layer_ui::{CommandId, LayerAction, UiAction, UiSnapshot};
        use layer_ui_app::TargetQuery;
        use std::time::Duration;

        let viewport = [1600.0_f32, 1000.0_f32];
        let (mut session, mut snap, mut seq) = measured_presentation_session(viewport);
        let motion = session.dispatch(UiAction::SystemMotionChanged { reduced: true }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, motion, seq);
        assert!(snap.settings.reduced_motion);
        let layer_a = snap.document.layers[0].id;

        let shared = Arc::new(SharedState::<UiSnapshot>::default());
        shared.shell.layout.store(Arc::new(ctk_runtime::state::ShellLayout {
            size: SurfaceSize::Logical([viewport[0] as u32, viewport[1] as u32]),
            configured: true,
            ..ctk_runtime::state::ShellLayout::default()
        }));
        let (ui_slot, ui_tx, ui_rx) = crate::capy_app::test_ui_channel();
        let (staged_tx, staged_rx) = mpsc::channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let (action_tx, action_rx) = mpsc::channel();
        let (owner, _owner_rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let ui_handle = start_ui_loop(ui_slot, 
            CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default())),
            Arc::clone(&shared),
            ui_tx.clone(),
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(TestNoopWaker)),
            Box::new(|_, _, _| Box::new(TestNoopA11y)),
            Arc::new(TestActionSink(action_tx)),
            Arc::new(TestNoopShell),
            Arc::new(ctk_runtime::services::UnsupportedServices::default()),
        ).unwrap();
        let mut router = InputRouter::new(
            shared.runtime_core(),
            CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)),
            ShellUiSender::from_channel(staged_tx),
        );
        let sync_only = || {
            let (tx, rx) = mpsc::channel();
            ui_tx.send(UiMsg::App(CapyUiEvent::Sync(tx), Delivery::AfterRender)).unwrap();
            rx.recv_timeout(Duration::from_secs(2)).expect("ui sync");
        };
        let query_target = |q: TargetQuery| {
            let (tx, rx) = mpsc::channel();
            ui_tx.send(UiMsg::App(CapyUiEvent::QueryTarget(q, tx), Delivery::Inline)).unwrap();
            rx.recv_timeout(Duration::from_secs(2)).expect("query").expect("rect")
        };
        let take_latest_scene = || {
            let mut latest = None;
            for msg in comp_rx.try_iter() {
                if let CompMsg::Scene { frame, .. } = msg {
                    latest = Some((frame.scene_seq, frame));
                }
            }
            latest.expect("submitted scene")
        };

        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        sync_only();
        let (seq_a, hits_a) = take_latest_scene();
        shared.ui.present_frame(&hits_a);
        sync_only();
        let row_a_rect = query_target(TargetQuery::LayerRow(layer_a));
        let row_pixel = [row_a_rect.x + row_a_rect.width * 0.5, row_a_rect.y + row_a_rect.height * 0.5];
        let blend_rect = query_target(TargetQuery::LayerBlend);
        let blend_pixel = [blend_rect.x + blend_rect.width * 0.5, blend_rect.y + blend_rect.height * 0.5];

        let c_add = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c_add, seq);
        let layer_b = snap.document.layers[0].id;
        assert_ne!(layer_a, layer_b);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        sync_only();
        let (seq_b, hits_b) = take_latest_scene();
        assert!(seq_b > seq_a);

        let mods = KeyModifiers::default();
        let mut stage_click = |pt: [f32; 2], t: u64| -> Vec<RouterAction> {
            let t = shared.now_ns() + t;
            let mut out = Vec::new();
            router.handle(
                RouterInput::PointerMove { buttons: None, position_logical: pt, scale: 1.0, modifiers: mods, time: InputTimestamp::same(t) },
                |a| out.push(a),
            );
            router.handle(
                RouterInput::PointerButton {
                    button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods,
                    press_grant: None, time: InputTimestamp::same(t + 5),
                },
                |a| out.push(a),
            );
            router.handle(
                RouterInput::PointerButton {
                    button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods,
                    press_grant: None, time: InputTimestamp::same(t + 10),
                },
                |a| out.push(a),
            );
            out
        };

        let row_actions = stage_click(row_pixel, 100);
        assert!(row_actions.is_empty(), "chrome hit must not emit content pointer");

        shared.ui.present_frame(&hits_b);
        ui_tx.send(UiMsg::ScenePresented { scene_seq: seq_b }).unwrap();
        sync_only();

        let mut latest_seq = seq_b;
        for _ in 0..10u32 {
            let c_extra = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
            seq += 1;
            snap = snap.publish_session(&mut session, c_extra, seq);
            ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
            sync_only();
            let (seq_n, hits_n) = take_latest_scene();
            latest_seq = seq_n;
            shared.ui.present_frame(&hits_n);
            ui_tx.send(UiMsg::ScenePresented { scene_seq: seq_n }).unwrap();
            sync_only();
        }
        assert!(latest_seq >= seq_a + 10);

        let _ = action_rx.try_iter().count();
        for msg in staged_rx.try_iter() {
            ui_tx.send(UiMsg::from(msg)).unwrap();
        }
        sync_only();

        let delivered: Vec<UiAction> = action_rx
            .try_iter()
            .filter_map(|a| match a { CapyAction(OwnerMsg::DispatchAsync { action, .. }) => Some(action), _ => None })
            .collect();
        assert!(
            delivered.iter().any(|a| matches!(a.unscoped(), UiAction::Layer { action: LayerAction::SelectRow { id, extend: false, toggle: false } } if *id == layer_a)),
            "queued Down(A) overtaken by ScenePresented(B) must select layer A ({layer_a}), got {delivered:?}"
        );
        assert!(
            !delivered.iter().any(|a| matches!(a.unscoped(), UiAction::Layer { action: LayerAction::SelectRow { id, extend: false, toggle: false } } if *id == layer_b)),
            "queued Down(A) must never select scene B's occupant ({layer_b}), got {delivered:?}"
        );

        let chrome_actions = stage_click(blend_pixel, 500);
        assert!(
            !chrome_actions.iter().any(|a| matches!(a, RouterAction::ContentPointer { .. })),
            "Down before Zen presentation must be owned by chrome"
        );
        let c_zen = session.dispatch(UiAction::Invoke { command: CommandId::ZenMode }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c_zen, seq);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        sync_only();
        let (seq_zen, hits_zen) = take_latest_scene();
        shared.ui.present_frame(&hits_zen);
        ui_tx.send(UiMsg::ScenePresented { scene_seq: seq_zen }).unwrap();
        sync_only();
        for msg in staged_rx.try_iter() {
            ui_tx.send(UiMsg::from(msg)).unwrap();
        }
        sync_only();

        let post_zen_actions = stage_click(blend_pixel, 600 + 2 * ctk::DEFAULT_DOUBLE_CLICK_NS);
        assert!(
            post_zen_actions.iter().any(|a| matches!(a, RouterAction::ContentPointer { phase: PointerPhase::Down, .. })),
            "fresh Down after Zen presentation must route to canvas content"
        );

        ui_tx.send(UiMsg::Shutdown).unwrap();
        ui_handle.join();
    }

    fn make_test_session_and_snap() -> (layer_ui::UiSession<TestDummyRenderer>, UiSnapshot) {
        let mut session = crate::blank_test_session(
            TestDummyRenderer,
            [1400, 900],
            layer_ui::Platform::Gtk,
            layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
        )
        .unwrap();
        session.set_host_attention(true);
        let layout = layer_ui::WorkspacePreset::initial(layer_ui::Platform::Gtk, false)
            .layout(layer_ui::Platform::Gtk);
        let prepared = layer_ui::PreparedWorkspace::new(
            layer_ui::WorkspaceCapture::from_template(&layout).unwrap(),
        )
        .unwrap();
        let _ = session.adopt_workspace(prepared).unwrap();
        let _ = session.finish_workspace_startup();
        let change = layer_ui::UiChange {
            revision: session.state().revision,
            regions: layer_ui::regions::ALL,
            ..Default::default()
        };
        let snap = UiSnapshot::from_state(session.state(), change, 0)
            .publish_session(&mut session, change, 0);
        (session, snap)
    }

    #[test]
    fn document_close_decisions_and_stable_tab_reorder_undo_match_shared_model() {
        let mut tabs = layer_ui::DocumentTabs::default();
        let id_a = tabs.selected();
        let id_b = tabs.add();
        let id_c = tabs.add();
        assert_eq!(tabs.order(), &[id_a, id_b, id_c]);

        assert!(tabs.reorder(id_c, Some(id_a)));
        assert_eq!(tabs.order(), &[id_c, id_a, id_b]);
        assert!(!tabs.reorder(id_a, Some(999)));
        assert!(tabs.can_undo());
        tabs.undo();
        assert_eq!(tabs.order(), &[id_a, id_b, id_c]);
        assert_eq!(tabs.selected(), id_c);
        tabs.redo();
        assert_eq!(tabs.order(), &[id_c, id_a, id_b]);

        let mut session = crate::blank_test_session(
            TestDummyRenderer,
            [1024, 768],
            layer_ui::Platform::Gtk,
            layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
        )
        .unwrap();
        session.set_host_attention(true);
        let _ = session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::AddLayer }).unwrap();
        assert!(session.state().document_file.modified);

        let _ = session.request_document_close().unwrap();
        assert!(!session.state().document_file.close_ready);
        let (confirm_id, _) = layer_ui::pending_close_confirm(&session.state().requests).unwrap();
        let _ = session.respond_document_close(confirm_id, CloseDecision::Cancel).unwrap();
        assert!(!session.state().document_file.close_ready);

        let _ = session.request_document_close().unwrap();
        let (confirm_id, _) = layer_ui::pending_close_confirm(&session.state().requests).unwrap();
        let _ = session.respond_document_close(confirm_id, CloseDecision::Save).unwrap();
        let save_id = session.state().requests.iter().find_map(|r| match &r.kind {
            layer_ui::HostRequestKind::Document { request: layer_ui::DocumentRequest::Save { .. } } => Some(r.id),
            _ => None,
        }).unwrap();
        let _ = session.complete_document_request(save_id, Err("disk full".into())).unwrap();
        assert!(!session.state().document_file.close_ready);

        let _ = session.request_document_close().unwrap();
        let (confirm_id, _) = layer_ui::pending_close_confirm(&session.state().requests).unwrap();
        let _ = session.respond_document_close(confirm_id, CloseDecision::Save).unwrap();
        let save_id = session.state().requests.iter().find_map(|r| match &r.kind {
            layer_ui::HostRequestKind::Document { request: layer_ui::DocumentRequest::Save { .. } } => Some(r.id),
            _ => None,
        }).unwrap();
        let _ = session
            .capture_project_save(
                save_id,
                layer_ui::DocumentLocation {
                    uri: "file:///tmp/pc2-test.capy".into(),
                    name: "pc2-test.capy".into(),
                },
            )
            .unwrap();
        let _ = session.complete_document_request(save_id, Ok(true)).unwrap();
        assert!(session.state().document_file.close_ready);
        session.reset_document_close();

        let _ = session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::AddLayer }).unwrap();
        let _ = session.request_document_close().unwrap();
        let (confirm_id, _) = layer_ui::pending_close_confirm(&session.state().requests).unwrap();
        let _ = session.respond_document_close(confirm_id, CloseDecision::Discard).unwrap();
        assert!(session.state().document_file.close_ready);

        assert!(tabs.close(id_c));
        assert!(!tabs.can_undo());
        assert_eq!(tabs.order(), &[id_a, id_b]);
        assert!(tabs.close(id_a));
        assert_eq!(tabs.order(), &[id_b]);
    }

    #[test]
    fn dragging_the_navigator_requests_no_canvas_frame_and_keeps_its_overview() {
        ctk::with_shared_measurer(|m| m.fonts().wait_until_ready());
        let (_session, snap) = make_test_session_and_snap();
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let chrome = Arc::new(CapyChrome::default());
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, chrome.clone());
        let vp = [1400., 900.];
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 1 });
        let resized = |built: BuiltAppScene<CapyAction>| built.actions.into_iter().find_map(|CapyAction(m)| match m { OwnerMsg::SetNavigator(spec) => Some(spec), _ => None });
        let navigator = resized(app.build_scene(vp, 1., 1)).flatten();
        assert!(navigator.is_some_and(|spec| spec.extent[0] > 0 && spec.extent[1] > 0), "the shown Navigator requests its overview");
        let grip = app.host.target_rect(TargetQuery::GroupGrip(layer_ui::Panel::Navigator)).unwrap();
        let at = |step: u64| [grip.x + grip.width * 0.5 + 20. * step as f32, grip.y + grip.height * 0.5 + 6. * step as f32];
        let mut drag = |phase, step: u64| {
            let t = (step + 1) * 8_000_000;
            app.handle_input(AppInput::Pointer { phase, source: ctk::PointerSource::Mouse { button: MouseButton::Primary },
                pos: at(step), viewport: vp, modifiers: Default::default(), press_grant: None, presentation: None, popup_state: Default::default(), input_ns: t, now_ns: t, window_leave: false, palm: ctk::PalmTouch::NONE });
            app.build_scene(vp, 1., t)
        };
        for step in 0..3 { drag(if step == 0 { PointerPhase::Down } else { PointerPhase::Move }, step); }
        let revision = chrome.latest().revision;
        for step in 3..9 {
            let overview = resized(drag(PointerPhase::Move, step));
            assert!(overview.is_none() && chrome.latest().revision == revision,
                "moving the Navigator must neither change canvas chrome nor re-render its overview (step {step})");
        }
    }

    #[test]
    fn navigator_in_column_issues_no_bake_work_during_swipe_open_expand_or_resize() {
        ctk::with_shared_measurer(|m| m.fonts().wait_until_ready());
        let vp = [1376.0, 1032.0];
        let scale = 2.0;
        let (mut session, snap0, _) = measured_preset(vp, Platform::Ios, layer_ui::WorkspacePreset::Illustrator, scale);
        let pub_snap = |session: &mut layer_ui::UiSession<TestDummyRenderer>, prev: &layer_ui::UiSnapshot, seq: u64| {
            let change = layer_ui::UiChange { revision: session.state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
            prev.publish_session(session, change, seq)
        };
        let group = session.state().workspace.layout.panel_group(layer_ui::Panel::Navigator).unwrap();
        let _ = session.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::SetColumnCollapsed { group, collapsed: true } }).unwrap();
        let column = session.state().workspace.layout.collapsed_column_for_group(group).unwrap();
        let _ = session.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::SetColumnDrawers { column, drawers: true } }).unwrap();
        let collapsed_snap = pub_snap(&mut session, &snap0, 2);

        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let set_nav = |built: &BuiltAppScene<CapyAction>| built.actions.iter().find_map(|CapyAction(m)| match m {
            OwnerMsg::SetNavigator(spec) => Some(*spec),
            _ => None,
        });
        let has_tex = |built: &BuiltAppScene<CapyAction>, target: u64| built.scene.display_list.commands.iter().any(|cmd| matches!(
            cmd,
            ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == target
        ));

        app.notify(AppEvent::Snapshot { snapshot: Arc::new(collapsed_snap.clone()), now_ns: 1_000_000 });
        let idle = app.build_scene(vp, scale, 1_000_000);
        assert!(set_nav(&idle).flatten().is_none());

        let rail = app.host.target_rect(TargetQuery::Collapsed(layer_ui::Panel::Navigator)).expect("collapsed Navigator rail icon");
        let swipe_start = [rail.x + rail.width * 0.5, rail.y + rail.height * 0.5];
        let touch = ctk::PointerSource::Touch { id: 1 };
        let mut swipe_bakes = Vec::new();
        let t_sw = 5_000_000u64;
        app.handle_input(AppInput::Pointer {
            phase: PointerPhase::Down, source: touch, pos: swipe_start, viewport: vp,
            modifiers: Default::default(), press_grant: None, presentation: None, popup_state: Default::default(), input_ns: t_sw, now_ns: t_sw, window_leave: false, palm: ctk::PalmTouch::NONE,
        });
        let _ = app.build_scene(vp, scale, t_sw);
        let mut swiped_open = false;
        let mut swipe_snap = collapsed_snap.clone();
        let mut seq = 3u64;
        for step in 1..=14u64 {
            let t = t_sw + step * 8_000_000;
            let pos = [swipe_start[0] - step as f32 * 14.0, swipe_start[1]];
            let outcome = app.handle_input(AppInput::Pointer {
                phase: PointerPhase::Move, source: touch, pos, viewport: vp,
                modifiers: Default::default(), press_grant: None, presentation: None, popup_state: Default::default(), input_ns: t, now_ns: t, window_leave: false, palm: ctk::PalmTouch::NONE,
            });
            for op in outcome.ops {
                if let ctk::OutcomeOp::Action(CapyAction(OwnerMsg::DispatchAsync { action, .. })) = op {
                    let _ = session.dispatch(action).unwrap();
                    swipe_snap = pub_snap(&mut session, &swipe_snap, seq);
                    seq += 1;
                    let _ = session.dispatch(layer_ui_app::measure_column_drawers_action(&swipe_snap, vp)).unwrap();
                    swipe_snap = pub_snap(&mut session, &swipe_snap, seq);
                    seq += 1;
                    app.notify(AppEvent::Snapshot { snapshot: Arc::new(swipe_snap.clone()), now_ns: t });
                    swiped_open = true;
                }
            }
            let built = app.build_scene(vp, scale, t);
            if swiped_open {
                assert!(!has_tex(&built, layer_ui_kit::components::charts::NAVIGATOR_TEXTURE_ID),
                    "touch swipe drag frame {step} must use stand-in, not live Navigator texture");
                if let Some(Some(spec)) = set_nav(&built) {
                    swipe_bakes.push((step, spec.extent));
                }
            }
        }
        assert!(swiped_open, "inward touch swipe on collapsed Navigator icon must open drawer");
        let t_rel = t_sw + 15 * 8_000_000;
        app.handle_input(AppInput::Pointer {
            phase: PointerPhase::Up, source: touch, pos: [swipe_start[0] - 196.0, swipe_start[1]], viewport: vp,
            modifiers: Default::default(), press_grant: None, presentation: None, popup_state: Default::default(), input_ns: t_rel, now_ns: t_rel, window_leave: false, palm: ctk::PalmTouch::NONE,
        });
        let mut swipe_settled = None;
        for step in 0..80u64 {
            let t = t_rel + step * 8_000_000;
            let built = app.build_scene(vp, scale, t);
            let nav = set_nav(&built);
            if built.animating {
                if let Some(Some(spec)) = nav {
                    swipe_bakes.push((100 + step, spec.extent));
                }
            } else {
                swipe_settled = nav.flatten();
                break;
            }
        }
        assert!(swipe_bakes.is_empty(), "touch swipe-open issued Navigator bake work during swipe/spring: {swipe_bakes:?}");
        assert!(swipe_settled.is_some(), "Navigator must request live bake once touch swipe settles");

        let _ = session.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::ToggleColumnDrawer { group, panel: layer_ui::Panel::Navigator } }).unwrap();
        let closed_after_swipe = pub_snap(&mut session, &swipe_snap, seq);
        seq += 1;
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(closed_after_swipe.clone()), now_ns: 900_000_000 });
        for step in 0..80u64 {
            if !app.build_scene(vp, scale, 900_000_000 + step * 8_000_000).animating { break; }
        }

        let _ = session.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::ToggleColumnDrawer { group, panel: layer_ui::Panel::Navigator } }).unwrap();
        let drawer_snap = pub_snap(&mut session, &closed_after_swipe, seq);
        seq += 1;
        let _ = session.dispatch(layer_ui_app::measure_column_drawers_action(&drawer_snap, vp)).unwrap();
        let drawer_snap = pub_snap(&mut session, &drawer_snap, seq);
        let t0 = 1_700_000_000u64;
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(drawer_snap.clone()), now_ns: t0 });

        let mut drawer_anim_bakes = Vec::new();
        let mut drawer_settled_bake = None;
        let mut saw_animating = false;
        let mut saw_stand_in_quad = false;
        for step in 0..80u64 {
            let t = t0 + step * 8_000_000;
            let built = app.build_scene(vp, scale, t);
            let nav = set_nav(&built);
            if built.animating {
                saw_animating = true;
                assert!(!has_tex(&built, layer_ui_kit::components::charts::NAVIGATOR_TEXTURE_ID),
                    "animated drawer frame {step} must not draw live Navigator texture");
                if has_tex(&built, layer_ui_kit::components::charts::NAVIGATOR_STAND_IN_TEXTURE_ID) {
                    saw_stand_in_quad = true;
                }
                if let Some(Some(spec)) = nav {
                    drawer_anim_bakes.push((step, spec.extent));
                }
            } else {
                if let Some(Some(spec)) = nav {
                    drawer_settled_bake = Some((step, spec.extent));
                }
                assert!(has_tex(&built, layer_ui_kit::components::charts::NAVIGATOR_TEXTURE_ID),
                    "settled drawer must draw live Navigator image");
                break;
            }
        }
        assert!(saw_animating && saw_stand_in_quad, "drawer swipe-open must animate using the scaled stand-in texture");
        assert!(drawer_anim_bakes.is_empty(), "drawer swipe-open issued Navigator bake work on animated frames: {drawer_anim_bakes:?}");
        assert!(drawer_settled_bake.is_some(), "Navigator must request its live bake once drawer motion settles");

        let _ = session.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::ToggleColumnDrawer { group, panel: layer_ui::Panel::Navigator } }).unwrap();
        let closed_snap = pub_snap(&mut session, &drawer_snap, seq + 1);
        let t_close = 2_500_000_000u64;
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(closed_snap.clone()), now_ns: t_close });
        for step in 0..80u64 {
            let built = app.build_scene(vp, scale, t_close + step * 8_000_000);
            if !built.animating { break; }
        }

        let _ = session.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::SetColumnCollapsed { group, collapsed: false } }).unwrap();
        let expanded_snap = pub_snap(&mut session, &closed_snap, seq + 2);
        let t_exp = 3_300_000_000u64;
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(expanded_snap), now_ns: t_exp });
        let mut expand_anim_bakes = Vec::new();
        let mut expand_settled_bake = None;
        let mut expand_saw_anim = false;
        for step in 0..80u64 {
            let t = t_exp + step * 8_000_000;
            let built = app.build_scene(vp, scale, t);
            let nav = set_nav(&built);
            if built.animating {
                expand_saw_anim = true;
                if let Some(Some(spec)) = nav {
                    expand_anim_bakes.push((step, spec.extent));
                }
            } else {
                if let Some(Some(spec)) = nav {
                    expand_settled_bake = Some((step, spec.extent));
                }
                break;
            }
        }
        assert!(expand_saw_anim, "column expand must animate");
        assert!(expand_anim_bakes.is_empty(), "column expand issued Navigator bake work on animated frames: {expand_anim_bakes:?}");
        let initial_extent = expand_settled_bake.expect("Navigator must request its live bake once column expand settles").1;

        let nav_group_bounds = app.host.resolved_layout().unwrap().groups.iter()
            .find(|g| g.panels.contains(&layer_ui::Panel::Navigator)).unwrap().bounds;
        let split = app.host.resolved_layout().unwrap().dividers.iter()
            .find(|d| !d.band && d.axis == layer_ui::Axis::Vertical
                && (d.bounds.y - (nav_group_bounds.y + nav_group_bounds.height)).abs() <= 4.0)
            .expect("horizontal divider below Navigator")
            .bounds;
        let start = [split.x + split.width * 0.5, split.y + split.height * 0.5];
        let mut resize_bakes = Vec::new();
        let t_drag = 4_100_000_000u64;
        app.handle_input(AppInput::Pointer {
            phase: PointerPhase::Down, source: ctk::PointerSource::Mouse { button: MouseButton::Primary },
            pos: start, viewport: vp, modifiers: Default::default(), press_grant: None, presentation: None, popup_state: Default::default(),
            input_ns: t_drag, now_ns: t_drag, window_leave: false, palm: ctk::PalmTouch::NONE,
        });
        let _ = app.build_scene(vp, scale, t_drag);
        for step in 1..=20u64 {
            let t = t_drag + step * 16_000_000;
            app.handle_input(AppInput::Pointer {
                phase: PointerPhase::Move, source: ctk::PointerSource::Mouse { button: MouseButton::Primary },
                pos: [start[0], start[1] - step as f32 * 3.0], viewport: vp, modifiers: Default::default(),
                press_grant: None, presentation: None, popup_state: Default::default(), input_ns: t, now_ns: t, window_leave: false, palm: ctk::PalmTouch::NONE,
            });
            let built = app.build_scene(vp, scale, t);
            assert!(!has_tex(&built, layer_ui_kit::components::charts::NAVIGATOR_TEXTURE_ID),
                "resize drag frame {step} must draw stand-in, not live Navigator texture");
            assert!(has_tex(&built, layer_ui_kit::components::charts::NAVIGATOR_STAND_IN_TEXTURE_ID),
                "resize drag frame {step} must keep drawing the stand-in texture");
            if let Some(Some(spec)) = set_nav(&built) {
                resize_bakes.push((step, spec.extent));
            }
        }
        assert!(resize_bakes.is_empty(), "column divider resize issued Navigator bake work during drag: {resize_bakes:?}");
        let t_up = t_drag + 21 * 16_000_000;
        app.handle_input(AppInput::Pointer {
            phase: PointerPhase::Up, source: ctk::PointerSource::Mouse { button: MouseButton::Primary },
            pos: [start[0], start[1] - 60.0], viewport: vp, modifiers: Default::default(),
            press_grant: None, presentation: None, popup_state: Default::default(), input_ns: t_up, now_ns: t_up, window_leave: false, palm: ctk::PalmTouch::NONE,
        });
        let mut final_resize_bake = None;
        for step in 0..40u64 {
            let built = app.build_scene(vp, scale, t_up + step * 8_000_000);
            if let Some(Some(spec)) = set_nav(&built) {
                final_resize_bake = Some(spec.extent);
            }
            if !built.animating && final_resize_bake.is_some() { break; }
        }
        let final_extent = final_resize_bake.expect("Navigator must request re-bake at final size once resize settles");
        assert_ne!(final_extent, initial_extent, "column resize must actually change Navigator extent");
    }

    #[test]
    fn waveform_panel_also_defers_bake_work_during_column_animation() {
        ctk::with_shared_measurer(|m| m.fonts().wait_until_ready());
        let vp = [1376.0, 1032.0];
        let scale = 2.0;
        let (mut session, snap0, _) = measured_preset(vp, Platform::Ios, layer_ui::WorkspacePreset::Photographer, scale);
        let pub_snap = |session: &mut layer_ui::UiSession<TestDummyRenderer>, prev: &layer_ui::UiSnapshot, seq: u64| {
            let change = layer_ui::UiChange { revision: session.state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
            let mut next = prev.publish_session(session, change, seq);
            Arc::make_mut(&mut next.histograms).waveform.data = Some(Arc::new(sample_waveform()));
            next
        };
        let group = session.state().workspace.layout.panel_group(layer_ui::Panel::Waveform).unwrap();
        let _ = session.dispatch(UiAction::SelectPanelTab { group, panel: layer_ui::Panel::Waveform }).unwrap();
        let _ = session.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::SetColumnCollapsed { group, collapsed: true } }).unwrap();
        let column = session.state().workspace.layout.collapsed_column_for_group(group).unwrap();
        let _ = session.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::SetColumnDrawers { column, drawers: true } }).unwrap();
        let collapsed = pub_snap(&mut session, &snap0, 2);

        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let set_wave = |built: &BuiltAppScene<CapyAction>| built.actions.iter().find_map(|CapyAction(m)| match m {
            OwnerMsg::SetWaveform(req) => Some(req.is_some()),
            _ => None,
        });
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(collapsed.clone()), now_ns: 1_000_000 });
        let _ = app.build_scene(vp, scale, 1_000_000);

        let _ = session.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::ToggleColumnDrawer { group, panel: layer_ui::Panel::Waveform } }).unwrap();
        let opened = pub_snap(&mut session, &collapsed, 3);
        let _ = session.dispatch(layer_ui_app::measure_column_drawers_action(&opened, vp)).unwrap();
        let opened = pub_snap(&mut session, &opened, 4);
        let t0 = 10_000_000u64;
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(opened), now_ns: t0 });
        let mut anim_bakes = 0usize;
        let mut settled_bake = false;
        let mut saw_anim = false;
        for step in 0..80u64 {
            let built = app.build_scene(vp, scale, t0 + step * 8_000_000);
            if built.animating {
                saw_anim = true;
                if set_wave(&built) == Some(true) { anim_bakes += 1; }
            } else {
                settled_bake |= set_wave(&built) == Some(true);
                break;
            }
        }
        assert!(saw_anim && anim_bakes == 0 && settled_bake,
            "Waveform panel must defer bake during column animation and request once settled: saw_anim={saw_anim} anim_bakes={anim_bakes} settled_bake={settled_bake}");
    }

    #[test]
    fn a_file_dropped_on_the_canvas_imports_at_the_drop_point() {
        use ctk_runtime::services::{DataPayload, DropFeedback, FileHandle};
        let vp = [1600., 1000.];
        let (_session, snap, _) = measured_preset(vp, Platform::Gtk, layer_ui::WorkspacePreset::initial(Platform::Gtk, false), 1.);
        let (owner, rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let sink = CapyActionSink::new(owner.clone());
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 1 });
        app.build_scene(vp, 1., 1);
        let work = app.host.resolved_layout().unwrap().work_area;
        let at = [work.x + work.width * 0.5, work.y + work.height * 0.5];
        let file = FileHandle::local("/nonexistent/photo.png");
        rx.try_iter().for_each(drop);
        let mut accepted = Vec::new();
        for (t, phase) in [DropPhase::Enter, DropPhase::Move, DropPhase::Drop].into_iter().enumerate() {
            let feedback = DropFeedback::default();
            let payload = (phase == DropPhase::Drop).then(|| DataPayload { files: vec![file.clone()], ..Default::default() });
            let input = DropInput { phase, position_logical: at, kinds: DataKinds::FILES, payload, feedback: feedback.clone(), time_ns: t as u64 };
            for op in app.handle_input(AppInput::Drop { input, presentation: None, now_ns: 2 + t as u64 }).ops {
                if let OutcomeOp::Action(action) = op { ctk_runtime::state::ActionSink::send_action(&sink, action); }
            }
            accepted.push(feedback.accepts());
        }
        assert_eq!(accepted[..2], [Some(true), Some(true)], "hovering files over the canvas accepts them");
        let drops: Vec<_> = rx.try_iter().filter_map(|m| match m { OwnerMsg::FileDrop { target, position_logical, files } => Some((target, position_logical, files.len())), _ => None }).collect();
        assert_eq!(drops, [(layer_ui::FileDropTarget::Canvas, at, 1)], "the drop opens the file on the canvas at the drop point");
    }

    #[test]
    fn arrow_keys_on_a_focused_column_divider_nudge_it_as_gtk_divider_handles_do() {
        let vp = [1600., 1000.];
        let (mut session, snap, _) = measured_preset(vp, Platform::Gtk, layer_ui::WorkspacePreset::initial(Platform::Gtk, false), 1.);
        session.set_viewport(vp, [1600, 1000]).unwrap();
        let (owner, rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 1 });
        app.build_scene(vp, 1., 1);
        let layout = app.host.resolved_layout().unwrap();
        let divider = layout.dividers.iter().find(|d| d.band && !d.fixed && d.axis == layer_ui::Axis::Horizontal).unwrap().id;
        let width = |session: &layer_ui::UiSession<TestDummyRenderer>| session.layout(vp).work_area.width;
        let before = width(&session);
        let right = KeyPress { keysym: 0xff53, utf8: String::new(), modifiers: Default::default() };
        let tab = KeyPress { keysym: 0xff09, utf8: String::new(), modifiers: Default::default() };
        for (step, expect) in [None, Some(divider)].into_iter().enumerate() {
            if step == 1 {
                app.host.set_focused_a11y_node_keyboard(Some(layer_ui_app::ZEN_NODE_ID));
                for _ in 0..400 {
                    if app.host.focused_divider() == Some(divider) { break; }
                    let _ = app.handle_input(AppInput::Key { key: ctk::KeyEvent::Press { key: tab.clone(), phase: ctk::KeyPhase::Down(None) }, input_ns: 2, now_ns: 2 });
                    let _ = app.handle_input(AppInput::Key { key: ctk::KeyEvent::End(ctk::KeyEnd::Released(tab.keysym)), input_ns: 2, now_ns: 2 });
                    app.build_scene(vp, 1., 2);
                }
                assert_eq!(app.host.focused_divider(), Some(divider), "Tab reaches the column divider");
            }
            rx.try_iter().for_each(drop);
            for op in app.handle_input(AppInput::Key { key: ctk::KeyEvent::Press { key: right.clone(), phase: ctk::KeyPhase::Down(None) }, input_ns: 2, now_ns: 2 }).ops {
                let OutcomeOp::Action(CapyAction(OwnerMsg::Key { key, pressed, divider, .. })) = op else { continue };
                assert_eq!(divider, expect, "the key carries the focused divider");
                let input = key_press_to_ui_input(&key, pressed, Default::default(), divider).unwrap();
                session.input(input).unwrap();
            }
            let _ = app.handle_input(AppInput::Key { key: ctk::KeyEvent::End(ctk::KeyEnd::Released(right.keysym)), input_ns: 3, now_ns: 3 });
        }
        assert_ne!(width(&session), before, "Right on the focused divider moves it");
    }

    #[test]
    fn resizing_the_open_right_column_at_a_fractional_scale_requests_canvas_chrome_only_when_it_settles() {
        ctk::with_shared_measurer(|m| m.fonts().wait_until_ready());
        let (mut session, snap) = make_test_session_and_snap();
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let chrome = Arc::new(CapyChrome::default());
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, chrome.clone());
        let (vp, scale) = ([1129., 706.], 1.7);
        let change = session.set_viewport(vp, [1920, 1200]).unwrap();
        let mut snap = Arc::new(snap.publish_session(&mut session, change, 0));
        app.notify(AppEvent::Snapshot { snapshot: snap.clone(), now_ns: 1 });
        let initial = app.build_scene(vp, scale, 1);
        let bridged = |scene: &ctk_scene::SceneTransaction| ctk_render::classify_glass(scene, [1920, 1200]).masks.iter()
            .any(|m| matches!(m.shape, ctk_render::BackdropMaskShape::Triangle { .. }));
        assert!(bridged(&initial.scene), "the open right column joins its rail with presenter glass");
        let layout = app.host.resolved_layout().unwrap();
        let edge = layout.work_area.x + layout.work_area.width;
        let divider = layout.dividers.iter().filter(|d| d.band)
            .min_by(|a, b| (a.bounds.x - edge).abs().total_cmp(&(b.bounds.x - edge).abs())).unwrap().bounds;
        let start = [divider.x + divider.width * 0.5, divider.y + divider.height * 0.5];
        let mut drag = |phase, step: u64| {
            let t = (step + 1) * 8_000_000;
            let outcome = app.handle_input(AppInput::Pointer { phase, source: ctk::PointerSource::Mouse { button: MouseButton::Primary },
                pos: [start[0] - 7.3 * step as f32, start[1]], viewport: vp, modifiers: Default::default(), press_grant: None,
                presentation: None, popup_state: Default::default(), input_ns: t, now_ns: t, window_leave: false, palm: ctk::PalmTouch::NONE });
            for op in outcome.ops {
                let OutcomeOp::Action(CapyAction(OwnerMsg::DispatchAsync { action, seq, .. })) = op else { continue };
                let change = session.dispatch(action).unwrap();
                snap = Arc::new(snap.publish_session(&mut session, change, seq));
                app.notify(AppEvent::Snapshot { snapshot: snap.clone(), now_ns: t });
            }
            app.build_scene(vp, scale, t);
            let built = app.build_scene(vp, scale, t + 4_000_000);
            (app.host.resolved_layout().unwrap().work_area.width, built.scene)
        };
        let (mut width, _) = drag(PointerPhase::Down, 0);
        for step in 1..3 { width = drag(PointerPhase::Move, step).0; }
        let revision = chrome.latest().revision;
        for step in 3..12 {
            let (resized, moving_scene) = drag(PointerPhase::Move, step);
            assert!(resized < width, "the column follows the contact (step {step})");
            assert!(bridged(&moving_scene), "the resizing column keeps presenter bridge masks (step {step})");
            width = resized;
            assert_eq!(chrome.latest().revision, revision,
                "resizing the column must not bump style chrome revision (step {step})");
        }
        let (_, settled_scene) = drag(PointerPhase::Up, 12);
        assert_eq!(chrome.latest().revision, revision, "settling without style change keeps style revision stable");
        assert!(bridged(&settled_scene), "the settled column keeps its presenter bridge glass");
    }

    #[test]
    fn real_workspace_scene_publishes_the_exact_theme_and_scale_epoch() {
        let (_session, mut snap) = make_test_session_and_snap();
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let chrome = Arc::new(CapyChrome::default());
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, chrome.clone());
        app.env_dark_override = None;
        let settings = Arc::make_mut(&mut snap.settings);
        settings.palette = settings.palette_for(layer_ui::Theme::Light);
        settings.theme = layer_ui::Theme::Light;
        let viewport = [1400.0, 900.0];
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 1 });
        let first = app.build_scene(viewport, 1.0, 1).chrome_backdrop.unwrap().revision;
        assert_ne!(first, 0);
        assert_eq!(chrome.latest().revision, first);
        assert_eq!(chrome.latest().style.as_ref().unwrap().surround, snap.settings.palette.surround_linear);
        assert_eq!(app.build_scene(viewport, 1.0, 1).chrome_backdrop.unwrap().revision, first);
        let settings = Arc::make_mut(&mut snap.settings);
        settings.palette = settings.palette_for(layer_ui::Theme::Dark);
        settings.theme = layer_ui::Theme::Dark;
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 2 });
        let dark_built = app.build_scene(viewport, 1.0, 2);
        let dark = dark_built.chrome_backdrop.unwrap().revision;
        assert!(dark > first);
        assert_eq!(chrome.latest().style.as_ref().unwrap().surround, snap.settings.palette.surround_linear);
        let scaled_built = app.build_scene(viewport, 2.0, 3);
        assert_eq!(scaled_built.chrome_backdrop.unwrap().revision, dark);
        let masks_1x = ctk_render::classify_glass(&dark_built.scene, [1400, 900]).masks;
        let masks_2x = ctk_render::classify_glass(&scaled_built.scene, [2800, 1800]).masks;
        assert!(!masks_1x.is_empty() && masks_1x.len() == masks_2x.len());
        let max_w = |masks: &[ctk_render::BackdropMask]| masks.iter().filter_map(|m| match m.shape {
            ctk_render::BackdropMaskShape::Rounded { bounds, .. } => Some(bounds[2]),
            _ => None,
        }).fold(0f32, f32::max);
        assert!((max_w(&masks_2x) - max_w(&masks_1x) * 2.0).abs() <= 2.0);
    }

    #[test]
    fn native_command_search_scene_enables_ime_until_the_editor_closes() {
        let (mut session, initial) = make_test_session_and_snap();
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let mut snap = Arc::new(initial);
        let viewport = [1400.0, 900.0];
        app.notify(AppEvent::Snapshot { snapshot: Arc::clone(&snap), now_ns: 0 });
        assert!(!app.build_scene(viewport, 1.0, 0).ime_active);
        for (seq, action, active) in [
            (1, UiAction::Invoke { command: layer_ui::CommandId::SearchCommands }, true),
            (2, UiAction::CommandSearch { action: layer_ui::CommandSearchAction::Close }, false),
        ] {
            let changed = session.dispatch(action).unwrap();
            snap = Arc::new(snap.publish_session(&mut session, changed, seq));
            app.notify(AppEvent::Snapshot { snapshot: Arc::clone(&snap), now_ns: seq });
            assert_eq!(app.build_scene(viewport, 1.0, seq).ime_active, active);
            assert_eq!(app.ime_state().enabled, active);
        }
    }

    #[test]
    fn content_focus_blurs_numeric_editor_and_commits_with_accessibility_off() {
        let (_session, snap) = make_test_session_and_snap();
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let focus = Arc::new(AtomicBool::new(false));
        let mut app = CapyCtkApp::new(Arc::clone(&focus), owner, Arc::new(CapyChrome::default()));
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 0 });
        let viewport = [1400.0, 900.0];
        app.build_scene(viewport, 1.0, 1);
        let (_, inventory) = app.host.build_scene_with_inventory(viewport, 1.0, Some(true), 1);
        let points: Vec<_> = inventory.panels["ToolSettings"].elements.iter().map(|el| {
            let [x, y, width, height] = el.rect;
            [x + width * 0.5, y + height * 0.5]
        }).collect();
        let probes = app.host.hit_probe(&points);
        let pos = points.into_iter().zip(probes).find_map(|(pos, hit)| {
            hit.is_some_and(|h| h.contains("NumericReadout") && h.contains("ToolSetting(\"size\")")).then_some(pos)
        }).expect("mounted size readout");
        for (phase, now_ns) in [(ctk::PointerPhase::Down, 2), (ctk::PointerPhase::Up, 3)] {
            app.handle_input(AppInput::Pointer {
                phase, source: ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary },
                pos, viewport, modifiers: ctk::KeyModifiers::default(), press_grant: None,
                presentation: None, popup_state: Default::default(), input_ns: now_ns, now_ns, window_leave: false, palm: ctk::PalmTouch::NONE,
            });
        }
        assert!(app.ime_state().enabled);
        assert!(focus.load(Ordering::Acquire), "focus receipt must update without AT tree publication");
        let text = app.handle_input(AppInput::Ime {
            ime: ctk::ImeEvent { commit: Some("38".into()), ..Default::default() }, input_ns: 4, now_ns: 4,
        });
        assert!(text.consumed);
        let blur = app.handle_input(AppInput::ContentFocus { now_ns: 5 });
        assert!(blur.ops.iter().any(|op| matches!(op, OutcomeOp::Action(CapyAction(OwnerMsg::DispatchAsync {
            action, ..
        })) if matches!(
            match action { UiAction::Control { input } => input.inner_action().unwrap_or(action), other => other },
            UiAction::SetToolSetting { id, value } if id == "size" && *value == 38.0
        ))));
        assert!(!app.ime_state().enabled && !focus.load(Ordering::Acquire));
        let second = app.handle_input(AppInput::ContentFocus { now_ns: 6 });
        assert!(matches!(second.ops.as_slice(), [OutcomeOp::Action(CapyAction(OwnerMsg::ContentFocusSettled))]));
    }

    #[test]
    fn native_control_order_event_applies_real_header_hits_and_is_idempotent() {
        let (_session, snap) = make_test_session_and_snap();
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 0 });
        let order = ctk::WindowControlOrder::from_decoration_layout("close:").unwrap();
        let event = || AppEvent::Custom {
            query: CapyUiEvent::WindowControlOrder(order), viewport: [1400.0, 900.0], scale: 1.0, now_ns: 1_000,
        };
        let changed = app.notify(event());
        assert!(changed.dirty.rebuild && changed.dirty.a11y);
        let _ = app.build_scene([1400.0, 900.0], 1.0, 2_000);
        assert!(app.host.target_rect(TargetQuery::WindowControl(ctk::WindowControlButton::Close)).unwrap().x < 100.0);
        assert!(app.host.target_rect(TargetQuery::WindowControl(ctk::WindowControlButton::Minimize)).is_none());
        let unchanged = app.notify(event());
        assert!(!unchanged.dirty.rebuild && !unchanged.dirty.a11y);
    }

    #[test]
    fn system_status_minute_tick_rebuilds_only_when_header_status_is_visible() {
        let (_session, mut snap) = make_test_session_and_snap();
        let _ = Arc::make_mut(&mut snap.layout).workspace.layout.header.add(
            layer_ui::HeaderZone::Right,
            None,
            &[layer_ui::HeaderItem::Clock, layer_ui::HeaderItem::Battery],
        );
        let (owner, owner_rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let status_rx = || owner_rx.try_iter().find_map(|msg| match msg { OwnerMsg::SystemStatusVisible(visible) => Some(visible), _ => None });
        let mut app = CapyCtkApp::new(
            Arc::new(AtomicBool::new(false)),
            owner,
            Arc::new(CapyChrome::default()),
        );
        app.set_accessibility_active(true);
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 0 });
        let _ = app.build_scene([1400.0, 900.0], 1.0, 0);

        assert_eq!(status_rx(), None);
        let hidden_out = app.notify(AppEvent::Custom {
            query: CapyUiEvent::SystemStatus(SystemStatus {
                clock_text: Some("09:41".into()),
                battery: None,
            }),
            viewport: [1400.0, 900.0],
            scale: 1.0,
            now_ns: 1_000,
        });
        assert!(!hidden_out.dirty.rebuild);
        assert!(!hidden_out.dirty.a11y);

        let fs = ctk::WindowChromeState::from_flags(
            false,
            true,
            ctk::TiledEdges::default(),
            ctk::WindowCapabilities::default(),
        );
        let _ = app.notify(AppEvent::WindowChrome(fs));
        assert_eq!(status_rx(), Some(true));
        let _ = app.build_scene([1400.0, 900.0], 1.0, 2_000);

        let visible_out = app.notify(AppEvent::Custom {
            query: CapyUiEvent::SystemStatus(SystemStatus {
                clock_text: Some("09:42".into()),
                battery: None,
            }),
            viewport: [1400.0, 900.0],
            scale: 1.0,
            now_ns: 3_000,
        });
        assert!(visible_out.dirty.rebuild);
        assert_eq!(status_rx(), None);
        let _ = app.notify(AppEvent::WindowChrome(ctk::WindowChromeState::default()));
        assert_eq!(status_rx(), Some(false));
    }

    fn sample_waveform() -> layer_core::color::histogram::Histogram {
        layer_core::color::histogram::Histogram {
            waveform: Some(layer_core::color::histogram::Waveform {
                counts: vec![1; layer_core::color::histogram::Waveform::WORDS],
            }),
            color: layer_core::color::DocumentColor::default(),
            domain: layer_core::color::histogram::HistogramDomain::Encoded,
            channels: std::array::from_fn(|_| layer_core::color::histogram::Channel {
                bins: vec![0; 256],
                black: 0,
                white: 0,
                below: 0,
                above: 0,
            }),
            pixels: 100,
            transparent: 0,
        }
    }

    #[test]
    fn mounted_waveform_defers_upload_during_ink_and_discards_a_superseded_render() {
        use layer_ui::{CustomizationAction, Panel};
        let (mut session, snapshot) = make_test_session_and_snap();
        session.dispatch(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::Waveform, visible: true } }).unwrap();
        let group = session.state().workspace.layout.panel_group(Panel::Waveform).unwrap();
        session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Waveform }).unwrap();
        let change = layer_ui::UiChange { revision: session.state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
        let mut snapshot = snapshot.publish_session(&mut session, change, 1);
        Arc::make_mut(&mut snapshot.histograms).waveform.data = Some(Arc::new(sample_waveform()));
        let (owner, inbox) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let sink = CapyActionSink::new(owner.clone());
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner.clone(), Arc::new(CapyChrome::default()));
        let mut upload = crate::waveform::WaveformUpload::new(owner);
        let worker = crate::test_job_lane();
        let mut show = |snapshot: &UiSnapshot| {
            let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snapshot.clone()), now_ns: 0 });
            for action in app.build_scene([1400., 900.], 1., 0).actions {
                if matches!(action, CapyAction(OwnerMsg::SetWaveform(_))) { sink.send_action(action); }
            }
            inbox.try_iter().filter_map(|message| match message {
                OwnerMsg::SetWaveform(source) => source,
                _ => None,
            }).last().expect("visible waveform should publish its source")
        };
        let first = show(&snapshot);
        let previous = first.revision;
        upload.set(Some(first));
        assert!(upload.poll(false, &worker).is_none());
        assert!(inbox.try_recv().is_err());
        assert!(upload.poll(true, &worker).is_none());
        let OwnerMsg::WaveformPrepared { revision, pixels } = inbox.recv_timeout(std::time::Duration::from_secs(3)).unwrap() else { panic!("waveform result") };
        assert_eq!(revision, previous);
        Arc::make_mut(&mut snapshot.histograms).waveform.channel = 1;
        snapshot.revision += 1;
        let second = show(&snapshot);
        let current = second.revision;
        let expected = second.pixels().unwrap();
        assert_ne!(current, previous);
        upload.set(Some(second));
        upload.prepared(previous, pixels);
        assert!(upload.poll(true, &worker).is_none());
        let OwnerMsg::WaveformPrepared { revision, pixels } = inbox.recv_timeout(std::time::Duration::from_secs(3)).unwrap() else { panic!("updated waveform result") };
        assert_eq!(revision, current);
        upload.prepared(current, pixels);
        assert!(upload.poll(false, &worker).is_none());
        match upload.poll(true, &worker).unwrap() {
            ctk_runtime::state::CompMsg::UploadTexture { key, rgba, width, height, .. } => {
                assert_eq!(key, waveform_key(width, height, current));
                assert_eq!(([width, height], rgba), expected);
            }
            _ => panic!("waveform texture upload"),
        }
        assert!(upload.poll(true, &worker).is_none());
    }

    #[test]
    fn waveform_key_and_brush_swatch_revisions_scope_invalidation_and_lru_eviction() {
        let (_session, mut snap) = make_test_session_and_snap();
        let mut hist = sample_waveform();
        Arc::make_mut(&mut snap.histograms).waveform.data = Some(Arc::new(hist.clone()));

        let k_dark = snap.waveform_request(true).unwrap().revision;
        let k_light = snap.waveform_request(false).unwrap().revision;
        assert_ne!(k_dark, k_light);

        Arc::make_mut(&mut snap.histograms).waveform.channel = 1;
        let k_chan = snap.waveform_request(true).unwrap().revision;
        assert_ne!(k_dark, k_chan);

        let prev_log = snap.histograms.waveform.logarithmic;
        Arc::make_mut(&mut snap.histograms).waveform.logarithmic = !prev_log;
        let k_log = snap.waveform_request(true).unwrap().revision;
        assert_ne!(k_chan, k_log);

        Arc::make_mut(&mut snap.document).tabs = vec![layer_ui::DocumentTab {
            id: "2".into(),
            title: "Other".into(),
            width: 100,
            height: 100,
            active: true, modified: false, location: String::new(),
        }];
        let k_doc = snap.waveform_request(true).unwrap().revision;
        assert_ne!(k_log, k_doc);

        hist.pixels = 200;
        Arc::make_mut(&mut snap.histograms).waveform.data = Some(Arc::new(hist));
        let k_data = snap.waveform_request(true).unwrap().revision;
        assert_ne!(k_doc, k_data);

        assert!(matches!(
            brush_swatch_pool(),
            TexturePoolSpec::LruPool { capacity: BRUSH_SWATCH_POOL_CAPACITY, .. }
        ));

        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(
            Arc::new(AtomicBool::new(false)),
            owner,
            Arc::new(CapyChrome::default()),
        );
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 0 });
        let shown = requested_swatches(app.build_scene([1400.0, 900.0], 1.0, 0));
        let [a, b, ..] = shown[..] else { panic!("the scene shows two brush swatches: {shown:?}") };

        let _ = ctk::async_results::take_invalidation();
        let _ = app.notify(AppEvent::TextureReady {
            key: brush_swatch_key(a, 128, 32, 10, false),
            texture_id: TextureNamespace::BrushSwatch.texture_base(),
        });
        assert!(ctk::async_results::take_invalidation(), "first");
        let _ = app.build_scene([1400.0, 900.0], 1.0, 0);
        let _ = ctk::async_results::take_invalidation();
        let _ = app.notify(AppEvent::TextureReady {
            key: brush_swatch_key(a, 128, 32, 10, false),
            texture_id: TextureNamespace::BrushSwatch.texture_base(),
        });
        assert!(!ctk::async_results::take_invalidation(), "same");
        let _ = app.build_scene([1400.0, 900.0], 1.0, 0);
        let _ = ctk::async_results::take_invalidation();
        let _ = app.notify(AppEvent::TextureReady {
            key: brush_swatch_key(a, 128, 32, 11, false),
            texture_id: TextureNamespace::BrushSwatch.texture_base(),
        });
        assert!(ctk::async_results::take_invalidation(), "edited_same_size");
        let _ = app.build_scene([1400.0, 900.0], 1.0, 0);
        let _ = ctk::async_results::take_invalidation();
        let _ = app.notify(AppEvent::TextureReady {
            key: brush_swatch_key(b, 128, 32, 12, false),
            texture_id: TextureNamespace::BrushSwatch.texture_base(),
        });
        assert!(ctk::async_results::take_invalidation(), "reused_slot");
        let _ = app.build_scene([1400.0, 900.0], 1.0, 0);
        let _ = ctk::async_results::take_invalidation();
        let _ = app.notify(AppEvent::TextureReady {
            key: brush_swatch_key(a, 128, 32, 11, false),
            texture_id: TextureNamespace::BrushSwatch.texture_base() + 1,
        });
        assert!(ctk::async_results::take_invalidation(), "reuploaded_evicted");
        let _ = app.build_scene([1400.0, 900.0], 1.0, 0);

        let _ = ctk::async_results::take_invalidation();
        let _ = app.notify(AppEvent::TextureReady {
            key: waveform_key(256, 256, k_data),
            texture_id: TextureNamespace::Waveform.texture_base(),
        });
        assert!(!ctk::async_results::take_invalidation(), "wf_without_panel");
        let _ = app.build_scene([1400.0, 900.0], 1.0, 0);
    }

    #[test]
    fn phone_drawer_previews_delivered_through_notify_paint_on_the_next_frame() {
        use layer_ui::{CommandId, DrawerPicker, Panel, PhoneAction, PhoneTileKind, ToolbarControl, UiAction, WorkspacePreset};
        let viewport = [390.0, 844.0];
        let (mut session, mut snap, mut seq) = measured_preset(viewport, Platform::Android, WorkspacePreset::Painter, 1.0);
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let tile = snap.phone_bar.as_deref().expect("phone bar").tiles.iter()
            .find(|t| t.kind == PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::DrawingBrush }))
            .map(|t| t.id).expect("brushes tile");
        type Requested = fn(OwnerMsg) -> Vec<TextureKey>;
        let journeys: [(&str, UiAction, Requested, u64); 3] = [
            ("Brushes", UiAction::Phone { action: PhoneAction::ActivateTile { id: tile } }, |msg| match msg {
                OwnerMsg::RequestBrushSwatches(requests) => requests.into_iter()
                    .map(|(id, _)| brush_swatch_key(id, layer_ui_kit::components::controls::BrushSwatchTexture::BUNDLED_SIZE[0],
                        layer_ui_kit::components::controls::BrushSwatchTexture::BUNDLED_SIZE[1], 1, false)).collect(),
                _ => Vec::new(),
            }, TextureNamespace::BrushSwatch.texture_base() + 3),
            ("Filters", UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }, |msg| match msg {
                OwnerMsg::SetFilterPreviewDemand(demand) => demand.visible.iter().map(|id| filter_preview_key(id)).collect(),
                _ => Vec::new(),
            }, TextureNamespace::FilterPreview.texture_base() + 3),
            ("Layers", UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }, |msg| match msg {
                OwnerMsg::RequestThumbnails { drawing, layers, .. } => layers.into_iter().map(|(id, rev, mask)| layer_thumb_key(drawing, id, mask, rev)).collect(),
                _ => Vec::new(),
            }, TextureNamespace::LayerThumb.texture_base() + 3),
        ];
        let now = std::cell::Cell::new(1);
        let frame = |app: &mut CapyCtkApp| { now.set(now.get() + 16_000_000); app.build_scene(viewport, 1.0, now.get()) };
        for (journey, open, requested, texture) in journeys {
            let c = session.dispatch(UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }).unwrap();
            seq += 1;
            snap = snap.publish_session(&mut session, c, seq);
            let c = session.dispatch(open).unwrap();
            seq += 1;
            snap = snap.publish_session(&mut session, c, seq);
            let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: now.get() });
            let wanted: Vec<TextureKey> = frame(&mut app).actions.into_iter().flat_map(|CapyAction(msg)| requested(msg)).collect();
            assert!(!wanted.is_empty(), "{journey}: the open drawer asks for its previews");
            let again: Vec<TextureKey> = frame(&mut app).actions.into_iter().flat_map(|CapyAction(msg)| requested(msg)).collect();
            assert!(journey == "Layers" || !again.contains(&wanted[0]), "{journey}: a preview already asked for is not produced twice before it arrives");
            let _ = ctk::async_results::take_invalidation();
            let _ = app.notify(AppEvent::TextureReady { key: wanted[0], texture_id: texture });
            assert!(ctk::async_results::take_invalidation(), "{journey}: the arriving preview asks for a frame");
            let built = frame(&mut app);
            assert!(built.scene.display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == texture)),
                "{journey}: the preview delivered through notify paints on the next frame without input");
        }
    }

    #[test]
    fn a_device_reopen_never_leaves_a_layer_row_showing_another_drawings_picture() {
        let viewport = [1600.0, 1000.0];
        let (_session, snap, _) = measured_presentation_session(viewport);
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let requested = |built: BuiltAppScene<CapyAction>| built.actions.into_iter().find_map(|CapyAction(msg)| match msg {
            OwnerMsg::RequestThumbnails { drawing, layers, .. } => Some((drawing, layers)),
            _ => None,
        });
        let slot = TextureNamespace::LayerThumb.texture_base();
        let paints = |built: &BuiltAppScene<CapyAction>| built.scene.display_list.commands.iter()
            .any(|cmd| matches!(cmd, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == slot));
        let activation = |epoch: u64, drawing: u64| {
            let mut next = snap.clone();
            let file = &mut Arc::make_mut(&mut next.document).document_file;
            (file.epoch, file.drawing) = (epoch, drawing);
            Arc::new(next)
        };
        let (epoch, a) = (snap.document.document_file.epoch, snap.document.document_file.drawing);
        let _ = app.notify(AppEvent::Snapshot { snapshot: activation(epoch, a), now_ns: 1 });
        let (drawing, layers) = requested(app.build_scene(viewport, 1.0, 1)).expect("the Layers panel asks for its thumbnails");
        let (layer, revision, mask) = layers[0];
        assert_eq!(drawing, a);
        let _ = app.notify(AppEvent::TextureReady { key: layer_thumb_key(a, layer, mask, revision), texture_id: slot });
        assert!(paints(&app.build_scene(viewport, 1.0, 2)));
        let _ = app.notify(AppEvent::Snapshot { snapshot: activation(epoch + 1, a + 1), now_ns: 3 });
        let _ = app.build_scene(viewport, 1.0, 3);
        let _ = app.notify(AppEvent::TextureReleased { texture_id: slot });
        let _ = app.notify(AppEvent::TextureReady { key: layer_thumb_key(a + 1, layer, mask, revision + 1), texture_id: slot });
        assert!(paints(&app.build_scene(viewport, 1.0, 4)), "the new device gives the other drawing's row the first slot");
        let _ = app.notify(AppEvent::Snapshot { snapshot: activation(epoch + 2, a), now_ns: 5 });
        let built = app.build_scene(viewport, 1.0, 5);
        assert!(!paints(&built), "back in the first drawing its row shows its placeholder, never the other drawing's picture");
        assert!(requested(built).is_some_and(|(drawing, layers)| drawing == a && layers.contains(&(layer, revision, mask))), "and asks again for its own");
    }

    #[test]
    fn brush_pad_token_bumps_on_preset_switch_and_drops_stale_stroke_mask() {
        let (mut session, mut snap, mut seq) = measured_presentation_session([1400.0, 900.0]);
        let c = session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c, seq);
        let c = session.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Open }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c, seq);
        assert!(snap.brush_settings.as_ref().is_some_and(|v| v.available));
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 1 });
        let _ = app.build_scene([1400.0, 900.0], 1.0, 1);
        let token_a = app.pad_token.expect("pad token allocated for brush A");
        let tex_a = TextureNamespace::StrokePad.texture_base();
        let _ = ctk::async_results::take_invalidation();
        let _ = app.notify(AppEvent::TextureReady {
            key: TextureKey { namespace: TextureNamespace::StrokePad.id(), id: token_a, sub_id: 0, revision: 0 },
            texture_id: tex_a,
        });
        assert!(ctk::async_results::take_invalidation());
        let scene_a = app.build_scene([1400.0, 900.0], 1.0, 2);
        assert!(
            scene_a.scene.display_list.commands.iter().any(|cmd| matches!(cmd, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == tex_a)),
            "brush A's scene must paint its stroke pad texture"
        );

        let c = session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Pencil as u32 }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c, seq);
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 3 });
        let first_scene_b = app.build_scene([1400.0, 900.0], 1.0, 3);
        assert!(
            !first_scene_b.scene.display_list.commands.iter().any(|cmd| matches!(cmd, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == tex_a)),
            "brush B's first frame must not paint brush A's stroke pad texture"
        );
        let token_b = app.pad_token.expect("pad token allocated for brush B");
        assert_ne!(token_a, token_b);

        let _ = ctk::async_results::take_invalidation();
        let _ = app.notify(AppEvent::TextureReady {
            key: TextureKey { namespace: TextureNamespace::StrokePad.id(), id: token_a, sub_id: 0, revision: 0 },
            texture_id: tex_a,
        });
        assert!(!ctk::async_results::take_invalidation(), "brush A's in-flight stroke mask must not land under brush B");

        let _ = ctk::async_results::take_invalidation();
        let _ = app.notify(AppEvent::TextureReady {
            key: TextureKey { namespace: TextureNamespace::StrokePad.id(), id: token_b, sub_id: 0, revision: 0 },
            texture_id: tex_a + 1,
        });
        assert!(ctk::async_results::take_invalidation(), "brush B's stroke mask lands under brush B");
    }

    #[test]
    fn idle_brush_settings_with_over_128_tile_previews_does_zero_uploads_and_owner_wakes() {
        let viewport = [1400.0, 900.0];
        let (mut session, mut snap, mut seq) = measured_presentation_session(viewport);
        let preview: Arc<[u8]> = vec![128; (layer_core::tip_masks::TIP_PREVIEW_SIZE * layer_core::tip_masks::TIP_PREVIEW_SIZE) as usize].into();
        let entries: Vec<_> = (0..150u32).map(|index| layer_ui::paper_library::PaperEntry {
            id: format!("tip-{index:060}"),
            name: format!("Tip {index}"),
            bytes: 256,
            preview: preview.clone(),
        }).collect();
        let c = session.set_tip_library(entries).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c, seq);
        let c = session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c, seq);
        let c = session.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Open }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c, seq);
        let c = session.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Section { section: layer_ui::BrushSettingsSection::Tip } }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c, seq);
        let c = session.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::SetTipShape { target: layer_ui::TipTarget::Primary, shape: layer_ui::BrushTipShape::Image } }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c, seq);

        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let tile_requests = |actions: &[CapyAction]| -> Vec<layer_ui_app::TileImageRequest> {
            actions.iter().flat_map(|CapyAction(msg)| match msg {
                OwnerMsg::RequestTileImages(reqs) => reqs.clone(),
                _ => Vec::new(),
            }).collect()
        };
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 1 });
        let first = app.build_scene(viewport, 1.0, 1);
        let mut visible = tile_requests(&first.actions);
        for CapyAction(msg) in first.actions {
            if let OwnerMsg::DispatchAsync { action: action @ UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Measure { .. } }, .. } = msg {
                let c = session.dispatch(action).unwrap();
                seq += 1;
                snap = snap.publish_session(&mut session, c, seq);
                let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 2 });
            }
        }

        let frame = app.build_scene(viewport, 1.0, 3);
        visible.extend(tile_requests(&frame.actions));
        assert!(!visible.is_empty(), "visible tip tiles must be requested");
        assert!(visible.len() < 150, "offscreen tip tiles must not be requested (requested {})", visible.len());
        let c = session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c, seq);
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 4 });
        assert!(tile_requests(&app.build_scene(viewport, 1.0, 4).actions).is_empty(), "a new snapshot does not ask again for tiles the owner still holds");
        let dropped = TextureKey { namespace: TextureNamespace::TileImage.id(), id: visible[0].key(), sub_id: 0, revision: 0 };
        let cancelled = app.notify(AppEvent::Custom { query: CapyUiEvent::UploadsCancelled(vec![dropped]), viewport, scale: 1.0, now_ns: 5 });
        assert!(cancelled.dirty.rebuild);
        assert_eq!(tile_requests(&app.build_scene(viewport, 1.0, 5).actions), visible[..1], "a tile the owner hands back is asked for again");

        let base = TextureNamespace::TileImage.texture_base();
        for (slot, req) in visible.iter().enumerate() {
            let _ = app.notify(AppEvent::TextureReady {
                key: TextureKey { namespace: TextureNamespace::TileImage.id(), id: req.key(), sub_id: 0, revision: 0 },
                texture_id: base + slot as u64,
            });
        }
        for tick in 0..6u64 {
            let idle = app.build_scene(viewport, 1.0, 10 + tick);
            assert!(tile_requests(&idle.actions).is_empty(), "idle frame {tick} must not request tile images");
        }

        let evicted = visible[0].key();
        let offscreen_id = &snap.brush_settings.as_ref().unwrap().pictures(layer_ui::BrushPictureLibrary::Tip).unwrap().tiles.last().unwrap().id;
        let offscreen_key = layer_ui_app::TileImage::BrushTip.key(offscreen_id);
        let _ = app.notify(AppEvent::TextureReady {
            key: TextureKey { namespace: TextureNamespace::TileImage.id(), id: offscreen_key, sub_id: 0, revision: 0 },
            texture_id: base,
        });
        let after_eviction = app.build_scene(viewport, 1.0, 20);
        let re_requested = tile_requests(&after_eviction.actions);
        assert_eq!(re_requested.iter().map(|r| r.key()).collect::<Vec<_>>(), vec![evicted]);
        let _ = app.notify(AppEvent::TextureReady {
            key: TextureKey { namespace: TextureNamespace::TileImage.id(), id: evicted, sub_id: 0, revision: 0 },
            texture_id: base + 127,
        });
        for tick in 0..4u64 {
            let idle = app.build_scene(viewport, 1.0, 30 + tick);
            assert!(tile_requests(&idle.actions).is_empty(), "settled frame {tick} after eviction must stay idle");
        }
    }

    fn single_drawing_app(viewport: [f32; 2], screen: layer_ui::gallery::ScreenMode) -> (CapyCtkApp, UiSnapshot) {
        let (_session, mut snap, _seq) = measured_presentation_session(viewport);
        let folder = layer_ui::gallery::FolderId::primary();
        let entry = layer_ui::gallery::GalleryRef {
            folder,
            entry: layer_ui::gallery::GalleryEntryId::new("Untitled 1.capy").unwrap(),
        };
        let item = layer_ui::gallery::GalleryItem::Drawing(layer_ui::gallery::GalleryDrawing {
            id: entry.clone(),
            name: "Untitled 1".into(),
            stack: None,
            canvas_size: Some([1920, 1080]),
            modified_ms: 1,
            bytes: 1024,
            cloud: layer_ui::gallery::CloudState::Local,
            on_this_device: false,
            open_tab: Some(1),
            deleted_ms: None,
            original_stack: None,
            has_import_report: false,
            has_import_notes: false,
            importing: false,
        });
        let key = layer_ui::gallery::DrawingKey::new(1).unwrap();
        let mut ref_keys = std::collections::BTreeMap::new();
        ref_keys.insert(entry.clone(), key);
        let flight = Some(layer_ui::gallery::GalleryFlight {
            serial: 1,
            dispatch_seq: None,
            direction: if screen == layer_ui::gallery::ScreenMode::Canvas {
                layer_ui::gallery::GalleryFlightDirection::Open
            } else {
                layer_ui::gallery::GalleryFlightDirection::Close
            },
            target: layer_ui::gallery::GalleryFlightTarget::Card(key),
            phase: layer_ui::gallery::GalleryFlightPhase::Adopted,
            whole: None,
            capture_pending: false,
            canvas_size: Some([1920, 1080]),
            paper_color: None,
            instance: (screen == layer_ui::gallery::ScreenMode::Canvas).then_some(1),
            ready: false,
            interrupted: false,
        });
        snap.gallery = Arc::new(layer_ui::gallery::GalleryView {
            screen,
            path: vec![layer_ui::gallery::GalleryPathSegment { label: "Drawings".into(), link: None }],
            items: vec![item],
            active_drawing: Some(entry),
            active_canvas_size: Some([1920, 1080]),
            can_return_to_canvas: true,
            ref_keys: Arc::new(ref_keys),
            flight,
            ..Default::default()
        });

        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 1_000_000_000 });
        let _ = app.build_scene(viewport, 1.0, 1_000_000_000);
        (app, snap)
    }

    fn requested_swatches(built: BuiltAppScene<CapyAction>) -> Vec<u32> {
        built.actions.into_iter().flat_map(|CapyAction(msg)| match msg {
            OwnerMsg::RequestBrushSwatches(requests) => requests.into_iter().map(|(id, _)| id).collect(),
            _ => Vec::new(),
        }).collect()
    }

    fn paints(built: &BuiltAppScene<CapyAction>, texture: u64) -> bool {
        built.scene.display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == texture))
    }

    fn bundled_swatch(id: u32) -> TextureKey {
        let [w, h] = layer_ui_kit::components::controls::BrushSwatchTexture::BUNDLED_SIZE;
        brush_swatch_key(id, w, h, 1, false)
    }

    #[test]
    fn swatches_first_shown_by_a_frame_snapped_for_a_press_are_asked_for_once_and_paint() {
        use layer_ui::{ToolGroup, UiAction, gallery::ScreenMode};
        let viewport = [1280.0, 860.0];
        let (mut app, gallery) = single_drawing_app(viewport, ScreenMode::Gallery);
        let (mut session, mut snap, seq) = measured_presentation_session(viewport);
        let key = gallery.gallery.active_key().expect("drawing key");
        let open_flight = Some(layer_ui::gallery::GalleryFlight {
            instance: Some(1),
            canvas_size: Some([1920, 1080]),
            ..layer_ui::gallery::GalleryFlight::new(
                2,
                None,
                layer_ui::gallery::GalleryFlightDirection::Open,
                layer_ui::gallery::GalleryFlightTarget::Card(key),
                layer_ui::gallery::GalleryFlightPhase::Adopted,
            )
        });
        snap.gallery = Arc::new(layer_ui::gallery::GalleryView { screen: ScreenMode::Canvas, flight: open_flight, ..(*gallery.gallery).clone() });
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 2_000_000_000 });
        let opening = app.build_scene(viewport, 1.0, 2_000_000_000);
        assert!(opening.animating);
        let mut asked = requested_swatches(opening);
        let tool = session.state().brush.tool;
        let c = ToolGroup::ALL.into_iter().rev().filter(|group| group.tool() == tool)
            .find_map(|group| session.dispatch(UiAction::SelectToolGroup { group }).ok()).expect("another group of the active tool");
        let mut watercolor = snap.publish_session(&mut session, c, seq + 1);
        watercolor.gallery = snap.gallery.clone();
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(watercolor), now_ns: 2_005_000_000 });
        let _ = app.handle_input(AppInput::Pointer { phase: PointerPhase::Down, source: ctk::PointerSource::Mouse { button: MouseButton::Primary },
            pos: [640.0, 430.0], viewport, modifiers: Default::default(), press_grant: None, presentation: None, popup_state: Default::default(),
            input_ns: 2_010_000_000, now_ns: 2_010_000_000, window_leave: false, palm: ctk::PalmTouch::NONE });
        let next = requested_swatches(app.build_scene(viewport, 1.0, 2_020_000_000));
        let shown = *next.iter().find(|id| !asked.contains(id)).expect("the frame after the snapped one asks for the swatches the snapped frame showed first");
        asked.extend(next);
        let texture = TextureNamespace::BrushSwatch.texture_base() + 7;
        let _ = app.notify(AppEvent::TextureReady { key: bundled_swatch(shown), texture_id: texture });
        let painted = app.build_scene(viewport, 1.0, 2_030_000_000);
        assert!(paints(&painted, texture));
        asked.extend(requested_swatches(painted));
        asked.extend(requested_swatches(app.build_scene(viewport, 1.0, 2_040_000_000)));
        assert_eq!(asked.iter().filter(|&&id| id == shown).count(), 1);
    }

    #[test]
    fn a_shown_swatch_the_owner_drops_on_a_tab_change_is_asked_for_again_and_paints() {
        let viewport = [1400.0, 900.0];
        let (_session, snap, _) = measured_presentation_session(viewport);
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 0 });
        let asked = requested_swatches(app.build_scene(viewport, 1.0, 1));
        let shown = *asked.first().expect("the canvas shows brush swatches");
        assert!(requested_swatches(app.build_scene(viewport, 1.0, 2)).is_empty());
        let dropped = app.notify(AppEvent::Custom { query: CapyUiEvent::UploadsCancelled(asked.iter().copied().map(bundled_swatch).collect()), viewport, scale: 1.0, now_ns: 3 });
        assert!(dropped.dirty.rebuild);
        assert_eq!(requested_swatches(app.build_scene(viewport, 1.0, 4)), asked);
        let texture = TextureNamespace::BrushSwatch.texture_base() + 7;
        let _ = app.notify(AppEvent::TextureReady { key: bundled_swatch(shown), texture_id: texture });
        let painted = app.build_scene(viewport, 1.0, 5);
        assert!(paints(&painted, texture));
        assert!(!requested_swatches(painted).contains(&shown));
    }

    #[test]
    fn the_opening_picture_stays_resident_until_the_canvas_takes_over() {
        use layer_ui::gallery::ScreenMode;
        let viewport = [1280.0, 860.0];
        let (mut app, snap) = single_drawing_app(viewport, ScreenMode::Gallery);
        let grid = app.gallery_thumbs.clone();
        assert_eq!(grid.len(), 1);
        let mut ready_snap = snap;
        let g = Arc::make_mut(&mut ready_snap.gallery);
        g.screen = ScreenMode::Canvas;
        if let Some(f) = g.flight.as_mut() {
            f.serial = 2;
            f.direction = layer_ui::gallery::GalleryFlightDirection::Open;
            f.instance = Some(1);
            f.ready = false;
        }
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(ready_snap.clone()), now_ns: 2_000_000_000 });
        let held = app.build_scene(viewport, 1.0, 3_000_000_000);
        assert!(held.hides_content && !held.animating);
        assert_eq!(app.gallery_thumbs, grid);
        if let Some(f) = Arc::make_mut(&mut ready_snap.gallery).flight.as_mut() {
            f.ready = true;
        }
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(ready_snap), now_ns: 3_000_000_000 });
        app.build_scene(viewport, 1.0, 3_016_000_000);
        app.build_scene(viewport, 1.0, 4_000_000_000);
        assert!(app.gallery_thumbs.is_empty());
    }

    #[test]
    fn query_inventory_crossing_screen_switch_settle_requests_rebuild() {
        let viewport = [1280.0_f32, 860.0_f32];
        let (mut app, mut snap) = single_drawing_app(viewport, layer_ui::gallery::ScreenMode::Canvas);
        let close_start = 2_000_000_000u64;
        let close_end = close_start + layer_ui_kit::CAPY_METRICS.motion.shared_element().close.as_nanos() as u64;
        let g = Arc::make_mut(&mut snap.gallery);
        g.screen = layer_ui::gallery::ScreenMode::Gallery;
        if let Some(f) = g.flight.as_mut() {
            f.serial = 2;
            f.direction = layer_ui::gallery::GalleryFlightDirection::Close;
            f.instance = None;
        }
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: close_start });
        let mid = app.build_scene(viewport, 1.0, close_start + 120_000_000);
        assert!(mid.animating);

        let (tx, rx) = std::sync::mpsc::channel();
        let settled_query = app.notify(AppEvent::Custom {
            query: CapyUiEvent::QueryInventory(tx),
            viewport,
            scale: 1.0,
            now_ns: close_end + 1_000_000,
        });
        let _inv = rx.recv().expect("inventory reply");
        assert!(
            settled_query.dirty.rebuild,
            "QueryInventory that settles a screen switch must schedule a rebuild so the compositor receives the settled frame"
        );
        let settled = app.build_scene(viewport, 1.0, close_end + 2_000_000);
        assert!(!settled.animating);
        assert!(settled.scene.full_redraw);

        let (tx2, rx2) = std::sync::mpsc::channel();
        let steady_query = app.notify(AppEvent::Custom {
            query: CapyUiEvent::QueryInventory(tx2),
            viewport,
            scale: 1.0,
            now_ns: close_end + 100_000_000,
        });
        let _inv2 = rx2.recv().expect("steady inventory reply");
        assert!(!steady_query.dirty.rebuild);
    }

    #[test]
    fn screen_switch_advances_every_ticked_frame_when_presented_acks_lag() {
        use layer_ui::gallery::ScreenMode;
        let viewport = [1280.0_f32, 860.0_f32];
        let step_ns = 17_000_000u64;
        for ack_lag in [1usize, 2, 3] {
            let (mut app, mut snap) = single_drawing_app(viewport, ScreenMode::Gallery);
            let active = snap.gallery.active_drawing.clone().expect("active drawing");
            let key_id = layer_ui_app::gallery_thumb_key(&active);
            let thumb_tex = TextureNamespace::GalleryThumb.texture(1);
            let _ = app.notify(AppEvent::TextureReady {
                key: TextureKey {
                    namespace: TextureNamespace::GalleryThumb.id(),
                    id: key_id,
                    sub_id: (1920u64 << 32) | 1080,
                    revision: ctk::hash_key((1u64, 1024u64)),
                },
                texture_id: thumb_tex,
            });
            let mut seq = 1u64;
            let _ = app.build_scene(viewport, 1.0, 1_000_000_000);
            app.on_scene_submitted(seq);
            let _ = app.notify(AppEvent::ScenePresented {
                scene_seq: seq,
                retain_from: seq,
                scroll_offsets: Arc::from([]),
                transform_offsets: Arc::from([]),
                pointer: None,
                now_ns: 1_000_000_000,
            });
            let _ = app.notify(AppEvent::AnimationTick);

            let t0 = 2_000_000_000u64;
            let g = Arc::make_mut(&mut snap.gallery);
            g.screen = ScreenMode::Canvas;
            if let Some(f) = g.flight.as_mut() {
                f.serial = 2;
                f.direction = layer_ui::gallery::GalleryFlightDirection::Open;
                f.instance = Some(1);
                f.ready = false;
            }
            let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: t0 });
            let mut pending = std::collections::VecDeque::new();
            let hero_rect = |scene: &ctk_scene::SceneTransaction| {
                scene
                    .display_list
                    .commands
                    .iter()
                    .filter_map(|cmd| match cmd {
                        ctk_scene::DrawCmd::Image { texture_id, rect, .. } if *texture_id == thumb_tex => Some(*rect),
                        _ => None,
                    })
                    .max_by(|a, b| (a.width * a.height).total_cmp(&(b.width * b.height)))
            };

            let first = app.build_scene(viewport, 1.0, t0);
            seq += 1;
            app.on_scene_submitted(seq);
            pending.push_back(seq);
            let _dup = app.build_scene(viewport, 1.0, t0);
            seq += 1;
            app.on_scene_submitted(seq);
            pending.push_back(seq);

            if let Some(f) = Arc::make_mut(&mut snap.gallery).flight.as_mut() {
                f.ready = true;
            }
            let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: t0 });

            let first_rect = hero_rect(&first.scene).expect("initial hero rect");
            let mut prev_rect = first_rect;
            let mut growing_steps = 0usize;
            let mut settled_step = None;
            for step in 1..=120u64 {
                let now_ns = t0 + step * step_ns;
                let _ = app.notify(AppEvent::AnimationTick);
                let built = app.build_scene(viewport, 1.0, now_ns);
                seq += 1;
                app.on_scene_submitted(seq);
                pending.push_back(seq);
                if pending.len() > ack_lag {
                    let ack = pending.pop_front().unwrap();
                    let _ = app.notify(AppEvent::ScenePresented {
                        scene_seq: ack,
                        retain_from: ack,
                        scroll_offsets: Arc::from([]),
                        transform_offsets: Arc::from([]),
                        pointer: None,
                        now_ns,
                    });
                }
                if !built.animating {
                    settled_step = Some(step);
                    break;
                }
                assert!(
                    built.scene.full_redraw,
                    "ack_lag={ack_lag} step={step}: ticked switch frame repeated the previous pose"
                );
                if let Some(rect) = hero_rect(&built.scene) {
                    if rect.width > prev_rect.width + 0.01 {
                        growing_steps += 1;
                    }
                    assert!(
                        rect.width >= prev_rect.width - 0.01,
                        "ack_lag={ack_lag} step={step}: hero shrank backwards from {prev_rect:?} to {rect:?}"
                    );
                    prev_rect = rect;
                }
            }
            assert!(
                growing_steps >= 10,
                "ack_lag={ack_lag}: expected smooth flight frames, got {growing_steps} (first={first_rect:?}, last={prev_rect:?}, settled={settled_step:?})"
            );
            let settled_step = settled_step.expect("switch must settle");
            assert!(
                settled_step <= 80,
                "ack_lag={ack_lag}: switch took {settled_step} frames (~{} ms), stretched by lagged acks",
                settled_step * 17
            );
        }
    }

    #[derive(Default)]
    struct LiquifyStubRenderer;

    impl layer_render::CanvasRenderer for LiquifyStubRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(&mut self, _: &layer_core::AssetId, _: layer_render::HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, packet: layer_render::FramePacket<'_>) -> Result<(), Self::Error> {
            for batch in packet.dab_batches {
                if let (layer_core::SourceTarget::Paint(handle), Some(context)) = (batch.target, batch.style.liquify.as_ref())
                    && let Some(source) = packet.scene.paint(handle)
                {
                    if context.amount.is_some_and(|amount| amount > 0.)
                        && let Some(field) = &context.field
                    {
                        source.raster.set_liquify(Arc::new(layer_core::liquify::State::new(
                            context.original.clone(), field.clone(), source, batch.style.alpha_locked)));
                    } else if context.amount.is_none()
                        && batch.kind == layer_render::DabBatchKind::Persistent
                        && batch.stroke_end
                        && source.raster.liquify().is_none()
                    {
                        #[derive(Debug)]
                        struct StubField;
                        impl layer_core::liquify::Field for StubField {
                            fn content_version(&self) -> layer_core::raster::ContentVersion {
                                layer_core::raster::ContentVersion::derive(0, &[])
                            }
                            fn as_any(&self) -> &dyn std::any::Any { self }
                            fn resources(&self, visit: &mut dyn FnMut(u64, usize)) { visit(988, 4096); }
                            fn tiles(&self) -> Vec<[u32; 2]> { vec![[0, 0]] }
                        }
                        let field = context.field.clone().unwrap_or_else(|| Arc::new(StubField));
                        source.raster.set_liquify(Arc::new(layer_core::liquify::State::new(
                            context.original.clone(), field, source, batch.style.alpha_locked)));
                    }
                }
            }
            Ok(())
        }
    }

    fn liquify_test_session(viewport: [f32; 2]) -> layer_ui::UiSession<LiquifyStubRenderer> {
        let loc = Localizer::shared(UiLanguage::English);
        let mut session = crate::blank_test_session(
            LiquifyStubRenderer,
            [viewport[0] as u32, viewport[1] as u32],
            Platform::Gtk,
            loc,
        ).unwrap();
        let layout = layer_ui::WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let prepared = layer_ui::PreparedWorkspace::new(
            layer_ui::WorkspaceCapture::from_template(&layout).unwrap(),
        ).unwrap();
        let _ = session.adopt_workspace(prepared).unwrap();
        let _ = session.finish_workspace_startup();
        session.set_host_attention(true);
        session.set_viewport(viewport, [viewport[0] as u32, viewport[1] as u32]).unwrap();
        session
    }

    fn stroke_liquify(session: &mut layer_ui::UiSession<LiquifyStubRenderer>, start_step: u64) -> u64 {
        use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};
        for (i, &[x, y]) in [[600.0f32, 400.0], [660.0, 400.0], [720.0, 400.0]].iter().enumerate() {
            let step = start_step + i as u64;
            let t = step * 16_000_000;
            let phase = match i { 0 => PenPhase::Down, 2 => PenPhase::Up, _ => PenPhase::Move };
            session.pen(PenEvent {
                device_id: 1,
                sequence: step,
                timestamp_ns: t,
                view_revision: session.state().camera.revision,
                surface_position: layer_core::Point { x, y },
                pressure: 0.8,
                tilt_radians: [0.0, 0.0],
                twist_radians: 0.0,
                distance: 0.0,
                phase,
                tool: ToolKind::Pen,
                flags: SampleFlags::PRIMARY,
            });
            session.frame(t, t).unwrap();
        }
        for offset in 3..50u64 {
            let t = (start_step + offset) * 16_000_000;
            session.frame(t, t).unwrap();
        }
        start_step + 50
    }

    fn a11y_bounds(host: &WorkspaceHost, within: layer_ui::Bounds, role: accesskit::Role, label: &str) -> ctk_scene::Rect {
        let tree = host.build_accessibility_tree();
        tree.nodes.iter().find_map(|(_, node)| {
            (node.role() == role && node.label() == Some(label))
                .then(|| node.bounds().map(|b| ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32)))
                .flatten()
                .filter(|r| within.contains(r.x + r.width * 0.5, r.y + r.height * 0.5))
        }).unwrap_or_else(|| panic!("missing a11y node role={role:?} label={label:?} inside {within:?}"))
    }

    fn publish_full(session: &mut layer_ui::UiSession<LiquifyStubRenderer>, prev: Option<&UiSnapshot>, seq: u64) -> Arc<UiSnapshot> {
        let change = layer_ui::UiChange {
            revision: session.state().revision,
            regions: layer_ui::regions::ALL,
            ..Default::default()
        };
        let snap = match prev {
            Some(prev) => prev.publish_session(session, change, seq),
            None => UiSnapshot::from_state(session.state(), change, seq).publish_session(session, change, seq),
        };
        Arc::new(snap)
    }

    fn outcome_ui_actions(outcome: layer_ui_app::UiEventOutcome) -> Vec<UiAction> {
        outcome.ops.into_iter().filter_map(|op| match op {
            layer_ui_app::AppOutputOp::Action(layer_ui_app::SessionCommand::Ui { action, .. }) => Some(action),
            _ => None,
        }).collect()
    }

    #[test]
    fn liquify_amount_slider_previews_cancels_and_commits_once_with_focus_before_contact() {
        use layer_ui::{BrushSettingsAction, CommandId};

        let viewport = [1400.0, 900.0];
        let mut session = liquify_test_session(viewport);
        session.dispatch(UiAction::Invoke { command: CommandId::Liquify }).unwrap();
        stroke_liquify(&mut session, 1);
        session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();

        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        let mut now = 100_000_000u64;
        let mut snap = publish_full(&mut session, None, 1);
        host.update_snapshot(snap.clone(), now);
        let built = host.build_scene(viewport, 1.0, Some(true), now);
        for action in built.actions {
            if matches!(action, UiAction::BrushSettings { action: BrushSettingsAction::Measure { .. } }) {
                session.dispatch(action).unwrap();
            }
        }
        snap = publish_full(&mut session, Some(&snap), 2);
        now += 10_000_000;
        host.update_snapshot(snap.clone(), now);
        let _ = host.build_scene(viewport, 1.0, Some(true), now);

        let bs_bounds = snap.brush_settings.as_ref().unwrap().bounds;
        let adjust_label = CommandId::LiquifyAdjust.localized_label(session.localization());
        let adjust_r = a11y_bounds(&host, bs_bounds, accesskit::Role::Switch, &adjust_label);
        let center = [adjust_r.x + adjust_r.width * 0.5, adjust_r.y + adjust_r.height * 0.5];
        let mouse = |phase, pos, t| ctk::PointerEvent::mouse(ctk::MouseButton::Primary, phase, pos, viewport, t);
        let click_down = host.dispatch_pointer(mouse(ctk::PointerPhase::Down, center, now + 10_000_000));
        let click_up = host.dispatch_pointer(mouse(ctk::PointerPhase::Up, center, now + 12_000_000));
        for a in outcome_ui_actions(click_down).into_iter().chain(outcome_ui_actions(click_up)) {
            session.dispatch(a).unwrap();
        }
        assert!(session.state().brush_settings.as_ref().unwrap().row("liquify_amount").is_some());
        snap = publish_full(&mut session, Some(&snap), 2);
        now += 30_000_000;
        host.update_snapshot(snap.clone(), now);
        let _ = host.build_scene(viewport, 1.0, Some(true), now);

        let amount_label = session.state().brush_settings.as_ref().unwrap().row("liquify_amount").unwrap().setting.label.clone();
        let rect = a11y_bounds(&host, snap.brush_settings.as_ref().unwrap().bounds, accesskit::Role::Slider, &amount_label);
        let y = rect.y + rect.height * 0.5;
        let checkpoint_before = session.engine().checkpoint();

        let down = host.dispatch_pointer(mouse(ctk::PointerPhase::Down, [rect.x + rect.width * 0.8, y], now + 10_000_000));
        let down_actions = outcome_ui_actions(down);
        let focus_idx = down_actions.iter().position(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Focus { focused: true } }));
        let contact_idx = down_actions.iter().position(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Down { .. } }));
        assert!(focus_idx.zip(contact_idx).is_some_and(|(f, c)| f < c), "Focus must precede ToolSettingContact::Down: {down_actions:?}");
        for a in down_actions {
            let ch = session.dispatch(a).unwrap();
            assert_eq!(ch.regions & layer_ui::regions::DOCUMENT, 0, "Down must not commit document edit");
        }

        let mv = host.dispatch_pointer(mouse(ctk::PointerPhase::Move, [rect.x + rect.width * 0.4, y], now + 20_000_000));
        for a in outcome_ui_actions(mv) {
            let ch = session.dispatch(a).unwrap();
            assert_eq!(ch.regions & layer_ui::regions::DOCUMENT, 0, "Move must preview without committing document edit");
        }
        let previewed = session.state().brush_settings.as_ref().unwrap().row("liquify_amount").unwrap().setting.value;
        assert!((previewed - 0.4).abs() < 0.15, "Move must preview live liquify amount, got {previewed}");

        let esc = host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: ctk::KeyModifiers::default() }, now + 30_000_000);
        for a in outcome_ui_actions(esc) { session.dispatch(a).unwrap(); }
        let restored = session.state().brush_settings.as_ref().unwrap().row("liquify_amount").unwrap().setting.value;
        assert!((restored - 1.0).abs() < 0.01, "Cancel must restore liquify amount to 1.0, got {restored}");
        assert_eq!(session.engine().checkpoint(), checkpoint_before);

        let down2 = host.dispatch_pointer(mouse(ctk::PointerPhase::Down, [rect.x + rect.width * 0.7, y], now + 40_000_000));
        for a in outcome_ui_actions(down2) { session.dispatch(a).unwrap(); }
        let mv2 = host.dispatch_pointer(mouse(ctk::PointerPhase::Move, [rect.x + rect.width * 0.4, y], now + 50_000_000));
        for a in outcome_ui_actions(mv2) { session.dispatch(a).unwrap(); }
        let up2 = host.dispatch_pointer(mouse(ctk::PointerPhase::Up, [rect.x + rect.width * 0.4, y], now + 60_000_000));
        let mut commits = 0usize;
        for a in outcome_ui_actions(up2) {
            let ch = session.dispatch(a).unwrap();
            if ch.regions & layer_ui::regions::DOCUMENT != 0 {
                commits += 1;
            }
        }
        assert_eq!(commits, 1, "Releasing Liquify Amount must commit document edit exactly once");
        assert_eq!(session.engine().checkpoint(), checkpoint_before + 1, "Releasing Liquify Amount must create exactly one history entry");
        let final_amount = session.state().brush_settings.as_ref().unwrap().row("liquify_amount").unwrap().setting.value;
        assert!((final_amount - 0.4).abs() < 0.15, "Release must commit dragged liquify amount, got {final_amount}");
        session.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        for step in 1..=3u64 {
            let t = now + (70 + step * 16) * 1_000_000;
            session.frame(t, t).unwrap();
        }
        assert_eq!(session.engine().checkpoint(), checkpoint_before, "One undo must revert the entire drag commit");
    }

    #[test]
    fn stale_liquify_reset_on_layer_a_frame_cannot_reset_layer_b() {
        use layer_ui::{BrushSettingsAction, CommandId, LayerAction};

        let viewport = [1400.0, 900.0];
        let mut session = liquify_test_session(viewport);
        let layer_a = session.state().layer_tools.editing_layer.as_ref().unwrap().id;
        session.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
        let layer_b = session.state().layer_tools.editing_layer.as_ref().unwrap().id;
        assert_ne!(layer_a, layer_b);

        session.dispatch(UiAction::Invoke { command: CommandId::Liquify }).unwrap();
        let next_step = stroke_liquify(&mut session, 1);
        assert!(!session.engine().liquify_contexts().is_empty(), "layer B must have a live liquify context");
        let b_target = session.engine().document().working.target.unwrap();
        let b_raster_before = session.engine().document().target_raster(b_target).unwrap().identity();

        session.dispatch(UiAction::Layer { action: LayerAction::Select { id: layer_a, mask: false } }).unwrap();
        stroke_liquify(&mut session, next_step);
        assert!(!session.engine().liquify_contexts().is_empty(), "layer A must have a live liquify context");

        session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();

        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        let mut snap_a = publish_full(&mut session, None, 1);
        host.update_snapshot(snap_a.clone(), 0);
        let built = host.build_scene(viewport, 1.0, Some(true), 0);
        for action in built.actions {
            if matches!(action, UiAction::BrushSettings { action: BrushSettingsAction::Measure { .. } }) {
                session.dispatch(action).unwrap();
            }
        }
        snap_a = publish_full(&mut session, Some(&snap_a), 2);
        host.update_snapshot(snap_a.clone(), 1_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);

        let reset_label = CommandId::LiquifyReset.localized_label(session.localization());
        let reset_r = a11y_bounds(&host, snap_a.brush_settings.as_ref().unwrap().bounds, accesskit::Role::Button, &reset_label);
        let reset_pt = [reset_r.x + reset_r.width * 0.5, reset_r.y + reset_r.height * 0.5];

        session.dispatch(UiAction::Layer { action: LayerAction::Select { id: layer_b, mask: false } }).unwrap();
        assert!(!session.engine().liquify_contexts().is_empty(), "layer B must still have its liquify context");
        let b_checkpoint = session.engine().checkpoint();
        let snap_b = publish_full(&mut session, Some(&snap_a), 3);
        host.update_snapshot(snap_b.clone(), 2_000_000);

        let mouse = |phase, t| ctk::PointerEvent::mouse(ctk::MouseButton::Primary, phase, reset_pt, viewport, t);
        let stale_down = host.dispatch_pointer_for_scene(mouse(ctk::PointerPhase::Down, 2_100_000), 1, None);
        let stale_up = host.dispatch_pointer_for_scene(mouse(ctk::PointerPhase::Up, 2_200_000), 1, None);
        let stale_actions: Vec<_> = outcome_ui_actions(stale_down).into_iter().chain(outcome_ui_actions(stale_up)).collect();
        assert!(
            stale_actions.iter().any(|a| matches!(
                a,
                UiAction::Control { input: layer_ui::ControlInput::Activate { source, .. } }
                if snap_a.controls.find_action(layer_ui::ControlSurface::BrushSettings, &UiAction::Invoke { command: CommandId::LiquifyReset }) == Some(*source)
            )),
            "clicking Reset Liquify on layer A's presented frame must carry layer A's ControlRef: {stale_actions:?}"
        );
        for action in stale_actions {
            let ch = session.dispatch(action).unwrap();
            assert_eq!(ch.regions & layer_ui::regions::DOCUMENT, 0);
        }
        assert!(session.state().notice.is_none());
        assert_eq!(session.engine().checkpoint(), b_checkpoint, "stale Reset Liquify must not edit layer B");
        assert_eq!(session.engine().document().target_raster(b_target).unwrap().identity(), b_raster_before);
        assert!(!session.engine().liquify_contexts().is_empty(), "layer B's liquify context must remain intact");

        let _ = host.build_scene(viewport, 1.0, Some(true), 3_000_000);
        host.record_submitted_scene(2);
        host.ack_scene_presented(2);
        let fresh_down = host.dispatch_pointer_for_scene(mouse(ctk::PointerPhase::Down, 3_100_000), 2, None);
        let fresh_up = host.dispatch_pointer_for_scene(mouse(ctk::PointerPhase::Up, 3_200_000), 2, None);
        let fresh_actions: Vec<_> = outcome_ui_actions(fresh_down).into_iter().chain(outcome_ui_actions(fresh_up)).collect();
        assert!(!fresh_actions.is_empty());
        for action in fresh_actions {
            session.dispatch(action).unwrap();
        }
        assert!(session.engine().liquify_contexts().is_empty(), "clicking Reset Liquify on layer B's presented frame must reset layer B");
    }

    #[test]
    fn composed_ui_adapter_pairs_strong_backdrops_across_35_publishes_and_validates_backdrop_source() {
        use ctk_scene::display::{MaskTriangle, PathMask};
        use ctk_scene::{DisplayList, DrawCmd, EffectId, GlassMode, Radii, Size, TransformId, TransformTree};
        use layer_canvas_host::composed::ComposedLayer;

        let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
            &layer_canvas_host::platform::CanvasPlatform::test().create_instance(),
            &localization,
            layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance),
        ))
        .expect("headless gpu");
        let make_tex = |w: u32, h: u32| gpu.factory.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("composed adapter test"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format: ctk_render::CHROME_FORMAT, usage: ctk_render::CHROME_USAGE, view_formats: &[],
        });
        let tex0 = make_tex(128, 64);
        let tex1 = make_tex(128, 64);

        let chrome = Arc::new(CapyChrome::default());

        let mut list = DisplayList::new(Size::new(128., 64.), 1.);
        list.push(DrawCmd::GlassPath {
            rect: Rect::new(40., 8., 16., 16.), origin: [40., 8.],
            path: Arc::new(PathMask { fill: Vec::new(), subtract: Vec::new() }),
            backdrop: Some(Arc::from([MaskTriangle { points: [0., 0., 16., 0., 16., 16.], exterior: 7 }])),
            tint: [0.9, 0.9, 0.9, 1.0], contrast: None, mode: GlassMode::CanvasBlur,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(4., 4., 32., 48.), radii: Radii::uniform(8.), shape: ctk_scene::ShapeKind::Squircle,
            tint: [0.9, 0.9, 0.9, 1.0], border_color: [0.; 4], border_width: 0.,
            mode: GlassMode::CanvasBlur, contrast: None,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        let mut transforms = TransformTree::new();
        transforms.resolve();
        let scene = SceneTransaction {
            display_list: Arc::new(list), transforms, clips: Default::default(),
            effects: ctk_scene::EffectTree::new(), scrolls: ctk_scene::ScrollTree::new(),
            hit_regions: ctk_scene::HitTestRegions::default(), dirty_rects: Vec::new(), full_redraw: true,
        };
        let doc_a = [0xAA; 16];
        let doc_b = [0xBB; 16];
        let blur = layer_ui::BlurStyle { levels: 3, offset: 2.9 };
        let style1 = chrome.publish(ChromeStyle { surround: [0.1, 0.2, 0.3, 1.0], blur, document: doc_a, blurs_artwork: false });
        let classified = ctk_render::classify_glass(&scene, [128, 64]);
        let backdrop1 = style1.map(|s| Arc::new(ctk_render::ChromeBackdrop {
            regions: classified.masks,
            elevated: classified.elevated.into_iter().map(|e| e.masks).collect(),
            ..(*s).clone()
        }));
        assert_eq!(backdrop1.as_ref().unwrap().revision, 1);

        let composed = Arc::new(ctk_render::ComposedChrome::default());
        composed.compose(Arc::new(|| {}));
        composed.set_textures(gpu.factory.device(), [tex0.clone(), tex1.clone()]);
        let adapter = ComposedUi::new(Arc::clone(&composed));
        let fallbacks = vec![
            ctk_render::GlassFallback {
                shape: ctk_render::BackdropMaskShape::Rounded { bounds: [4., 4., 32., 48.], radii: [8.; 4], circle: false },
                color: [0.9, 0.9, 0.9, 1.0],
            },
            ctk_render::GlassFallback {
                shape: ctk_render::BackdropMaskShape::Triangle { points: [40., 8., 56., 8., 56., 24.], exterior: 7 },
                color: [0.9, 0.9, 0.9, 1.0],
            },
        ];
        composed.publish(
            &tex0, Vec::new(), 1, 0, [128, 64], 1.0, 0.0, None, &[], &[], Vec::new(), fallbacks, backdrop1, false, false, None,
        );

        let mut last_backdrop = None;
        for i in 0..36u32 {
            let next_bd = chrome.publish(ChromeStyle {
                surround: [0.5 + i as f32 * 0.01, 0.9, 0.9, 1.0], blur, document: doc_b, blurs_artwork: false,
            });
            last_backdrop = next_bd;
        }

        let held = adapter.latest().expect("frame 1 from ComposedUi after 36 newer publisher requests");
        let held_again = adapter.latest().expect("second poll of unchanged frame 1");
        let held_state = held.chrome.as_ref().expect("held frame 1 must keep its strong ComposedChromeState after 36 newer publishes");
        assert!(
            Arc::ptr_eq(held_state, held_again.chrome.as_ref().unwrap()),
            "repeated latest() polls on an unchanged frame must reuse the cached ComposedChromeState instead of rebuilding masks"
        );
        assert_eq!(held_state.revision, 1);
        assert_eq!(held_state.surround, [0.1, 0.2, 0.3, 1.0]);
        assert_eq!(held_state.backdrops.len(), 2, "frame 1 keeps both triangle bridge and rounded panel masks");
        assert_eq!(held.glass_fallbacks.len(), 2, "ComposedUi maps both rounded and triangle fallbacks");

        composed.publish(&tex1, Vec::new(), 1, 0, [128, 64], 1.0, 0.0, None, &[], &[], Vec::new(), Vec::new(), last_backdrop, false, false, None);
        let newest = adapter.latest().expect("latest frame after publishing rev 37");
        let newest_state = newest.chrome.as_ref().unwrap();
        assert_eq!(newest_state.revision, 37);
    }

    #[test]
    fn android_legacy_back_dismisses_sheet_returns_to_gallery_and_leaves_only_from_gallery_root() {
        use ctk_runtime::platform::ShellHandle;
        use ctk_runtime::state::{CompSender, Delivery, SharedState, ShellCmd, ShellLayout, UiMsg};
        use ctk_runtime::ui::start_ui_loop;
        use layer_ui::gallery::GalleryAction;
        use layer_ui::{Panel, PhoneAction, Platform, ScreenMode, UiAction, UiSnapshot, WorkspacePreset};
        use std::sync::atomic::AtomicUsize;
        use std::time::{Duration, Instant};

        struct BackShell {
            unhandled: AtomicUsize,
            back_navigable: AtomicBool,
        }
        impl Default for BackShell {
            fn default() -> Self {
                Self {
                    unhandled: AtomicUsize::new(0),
                    back_navigable: AtomicBool::new(true),
                }
            }
        }
        impl ShellHandle for BackShell {
            fn send(&self, cmd: ShellCmd) {
                match cmd {
                    ShellCmd::BackUnhandled => {
                        self.unhandled.fetch_add(1, Ordering::SeqCst);
                    }
                    ShellCmd::SetBackNavigable(navigable) => {
                        self.back_navigable.store(navigable, Ordering::SeqCst);
                    }
                    _ => {}
                }
            }
            fn stop(&self) {}
        }

        let viewport = [390.0_f32, 844.0_f32];
        let (mut session, mut snap, mut seq) =
            measured_preset(viewport, Platform::Android, WorkspacePreset::initial(Platform::Android, true), 1.0);
        let shared = Arc::new(SharedState::<UiSnapshot>::default());
        shared.shell.layout.store(Arc::new(ShellLayout {
            geometry_epoch: 1,
            size: SurfaceSize::Logical([viewport[0] as u32, viewport[1] as u32]),
            configured: true,
            ..ShellLayout::default()
        }));
        let (ui_slot, ui_tx, ui_rx) = crate::capy_app::test_ui_channel();
        let (raw_comp_tx, _comp_rx) = mpsc::channel();
        let (action_tx, action_rx) = mpsc::channel();
        let (owner, _owner_rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let shell = Arc::new(BackShell::default());
        let handle = start_ui_loop(
            ui_slot,
            CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default())),
            Arc::clone(&shared),
            ui_tx.clone(),
            ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(TestNoopWaker)),
            Box::new(|_, _, _| Box::new(TestNoopA11y)),
            Arc::new(TestActionSink(action_tx)),
            Arc::clone(&shell) as Arc<dyn ShellHandle>,
            Arc::new(ctk_runtime::services::UnsupportedServices::default()),
        )
        .unwrap();
        ui_tx.send(UiMsg::Viewport(ctk_runtime::state::SurfaceConfigure::from_layout(&shared.shell.layout.load(), 1, false, 0))).unwrap();

        let sync = || {
            let (tx, rx) = mpsc::channel();
            ui_tx.send(UiMsg::App(CapyUiEvent::Sync(tx), Delivery::AfterRender)).unwrap();
            rx.recv_timeout(Duration::from_secs(3)).unwrap();
        };
        let apply_actions = |session: &mut layer_ui::UiSession<TestDummyRenderer>, snap: &mut UiSnapshot, seq: &mut u64| -> Vec<UiAction> {
            let mut dispatched = Vec::new();
            for CapyAction(msg) in action_rx.try_iter() {
                if let OwnerMsg::DispatchAsync { action, .. } = msg {
                    dispatched.push(action.clone());
                    if matches!(action, UiAction::Gallery { action: GalleryAction::OpenScreen }) {
                        Arc::make_mut(&mut snap.gallery).screen = ScreenMode::Gallery;
                        *seq += 1;
                    } else if let Ok(change) = session.dispatch(action) {
                        *seq += 1;
                        *snap = snap.clone().publish_session(session, change, *seq);
                    }
                }
            }
            if !dispatched.is_empty() {
                ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
                sync();
            }
            dispatched
        };

        let open_layers = session.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, open_layers, seq);
        assert!(snap.active_phone_sheet.is_some() && snap.gallery.screen == ScreenMode::Canvas);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        sync();
        let _ = apply_actions(&mut session, &mut snap, &mut seq);

        ui_tx.send(UiMsg::Back { input_ns: 100 }).unwrap();
        sync();
        let sheet_actions = apply_actions(&mut session, &mut snap, &mut seq);
        assert!(sheet_actions.contains(&UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }));
        assert!(snap.active_phone_sheet.is_none() && snap.gallery.screen == ScreenMode::Canvas);
        assert_eq!(shell.unhandled.load(Ordering::SeqCst), 0);

        let open_menu = session.dispatch(UiAction::Phone { action: PhoneAction::Menu }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, open_menu, seq);
        assert!(snap.layout.phone.menu && snap.gallery.screen == ScreenMode::Canvas);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        sync();
        let _ = apply_actions(&mut session, &mut snap, &mut seq);

        ui_tx.send(UiMsg::Back { input_ns: 200 }).unwrap();
        sync();
        let menu_actions = apply_actions(&mut session, &mut snap, &mut seq);
        assert!(menu_actions.contains(&UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }));
        assert!(!snap.layout.phone.menu && snap.active_phone_sheet.is_none() && snap.gallery.screen == ScreenMode::Canvas);
        assert_eq!(shell.unhandled.load(Ordering::SeqCst), 0);
        assert!(shell.back_navigable.load(Ordering::SeqCst));

        ui_tx.send(UiMsg::Back { input_ns: 300 }).unwrap();
        sync();
        let editor_actions = apply_actions(&mut session, &mut snap, &mut seq);
        assert!(editor_actions.contains(&UiAction::Gallery { action: GalleryAction::OpenScreen }));
        assert_eq!(snap.gallery.screen, ScreenMode::Gallery);
        assert_eq!(shell.unhandled.load(Ordering::SeqCst), 0);

        let deadline = Instant::now() + Duration::from_secs(3);
        while shell.back_navigable.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
            ui_tx.send(UiMsg::AnimationTick { scene_seq: 0 }).unwrap();
            sync();
        }
        assert!(!shell.back_navigable.load(Ordering::SeqCst));

        ui_tx.send(UiMsg::Back { input_ns: 400 }).unwrap();
        sync();
        assert_eq!(shell.unhandled.load(Ordering::SeqCst), 1);

        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }

    #[test]
    fn iphone_pager_round_trip_then_short_fast_flick_reaches_paint() {
        use ctk::{EdgeInsets, PointerPhase, WindowChromeState, WindowInsets};
        use ctk_runtime::router::{InputRouter, InputTimestamp, RouterInput, TouchInput};
        use ctk_runtime::state::{
            CompSender, RuntimeCore, ShellLayout, ShellUiMsg, ShellUiSender, SurfaceSize,
        };
        use layer_ui::{Platform, UiChange, UiSession, UiSnapshot, regions};
        use layer_workspace::{BrowserDatabase, StoreError, StoreRequest, StoreResponse, WorkspaceController, WorkspaceStore};
        use std::cell::RefCell;
        use std::rc::Rc;

        #[derive(Clone, Default)]
        struct MemWorkspaceStore(Rc<RefCell<BrowserDatabase>>);
        impl WorkspaceStore for MemWorkspaceStore {
            async fn execute(&self, request: StoreRequest) -> Result<StoreResponse, StoreError> {
                self.0.borrow_mut().execute(request, 1_000)
            }
        }

        const MS: u64 = 1_000_000;
        let viewport = [402.0_f32, 874.0_f32];
        let scale = 3.0_f32;
        let loc = Localizer::shared(UiLanguage::English);
        let mut session = crate::blank_test_session(
            TestDummyRenderer,
            [viewport[0] as u32, viewport[1] as u32],
            Platform::Ios,
            loc.clone(),
        )
        .unwrap();
        session.set_host_attention(true);
        let mut controller = WorkspaceController::new_localized(
            MemWorkspaceStore::default(),
            Platform::Ios,
            1_000,
            loc,
            Arc::new(|| {}),
        );
        let mut ws_clock = 1_001u64;
        for _ in 0..16 {
            let _ = controller.tick(&mut session, ws_clock);
            ws_clock += 10;
        }
        assert!(controller.view.ready);
        let mut seq = 1u64;
        let all0 = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
        let mut snap = UiSnapshot::from_state(session.state(), all0, seq);
        let all1 = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
        seq += 1;
        snap = snap.publish_session(&mut session, all1, seq);

        let mut chrome_state = WindowChromeState::from_flags(false, false, Default::default(), Default::default());
        chrome_state.capabilities = ctk::WindowCapabilities { window_menu: false, maximize: false, minimize: false, close: false };
        chrome_state.insets = WindowInsets {
            safe_area: EdgeInsets { top: 62.0, bottom: 34.0, left: 0.0, right: 0.0 },
            ..WindowInsets::default()
        };
        let (owner, _owner_rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        app.host = WorkspaceHost::with_platform(Platform::Ios);
        app.host.set_reduced_motion(false);
        let _ = app.notify(AppEvent::WindowChrome(chrome_state));
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 1_000 * MS });

        let core = Arc::new(RuntimeCore::default());
        core.shell.layout.store(Arc::new(ShellLayout {
            geometry_epoch: 1,
            size: SurfaceSize::Logical([viewport[0] as u32, viewport[1] as u32]),
            scale: f64::from(scale),
            configured: true,
            ..ShellLayout::default()
        }));
        let (comp_tx, _comp_rx) = mpsc::channel();
        let (ui_tx, ui_rx) = mpsc::channel();
        let mut router = InputRouter::new(
            Arc::clone(&core),
            CompSender::new(comp_tx, Arc::new(TestNoopWaker)),
            ShellUiSender::from_channel(ui_tx),
        );

        let mut scene_seq = 0u64;
        let mut now_ns = 2_000 * MS;
        let present = |app: &mut CapyCtkApp, core: &Arc<RuntimeCore>, now_ns: u64, scene_seq: &mut u64| {
            let built = app.build_scene(viewport, scale, now_ns);
            *scene_seq += 1;
            app.on_scene_submitted(*scene_seq);
            core.ui.publish_presented_hits(*scene_seq, built.scene.hit_regions);
            let _ = app.notify(AppEvent::ScenePresented {
                scene_seq: *scene_seq,
                retain_from: *scene_seq,
                scroll_offsets: Arc::from([]),
                transform_offsets: Arc::from([]),
                pointer: None,
                now_ns,
            });
            built.actions
        };
        let drain_owner = |session: &mut UiSession<TestDummyRenderer>,
                               controller: &mut WorkspaceController<MemWorkspaceStore>,
                               snap: &mut UiSnapshot,
                               seq: &mut u64,
                               ws_clock: &mut u64,
                               app: &mut CapyCtkApp,
                               actions: Vec<CapyAction>,
                               now_ns: u64| {
            let mut merged = UiChange::default();
            for CapyAction(msg) in actions {
                if let OwnerMsg::DispatchAsync { action, .. } = msg
                    && let Ok(c) = session.dispatch(action)
                {
                    merged.revision = merged.revision.max(c.revision);
                    merged.regions |= c.regions;
                }
            }
            for _ in 0..16 {
                let c = controller.tick(session, *ws_clock);
                *ws_clock += 10;
                merged.revision = merged.revision.max(c.revision);
                merged.regions |= c.regions;
            }
            if merged.regions != 0 {
                *seq += 1;
                *snap = snap.clone().publish_session(session, merged, *seq);
                let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns });
            }
        };

        for _ in 0..6 {
            let acts = present(&mut app, &core, now_ns, &mut scene_seq);
            if acts.is_empty() { break; }
            drain_owner(&mut session, &mut controller, &mut snap, &mut seq, &mut ws_clock, &mut app, acts, now_ns);
            now_ns += 16 * MS;
        }
        let change_all = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
        seq += 1;
        snap = snap.publish_session(&mut session, change_all, seq);
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns });
        let _ = present(&mut app, &core, now_ns, &mut scene_seq);

        assert_eq!(snap.layout.workspace_id.as_deref(), Some("builtin:workspace:painter"));
        assert_eq!(snap.phone_workspace_pages.len(), 3);
        let init_grid = app.host.resolved_layout().and_then(|r| r.phone.as_ref()).map(|p| p.grid).expect("phone grid");
        assert!(init_grid.contains(286.0, 94.0), "init_grid={init_grid:?}");

        let run_samples = |slot: i32,
                           samples: &[(u64, [f32; 2])],
                           lift: (u64, [f32; 2]),
                           now_ns: &mut u64,
                           session: &mut UiSession<TestDummyRenderer>,
                           controller: &mut WorkspaceController<MemWorkspaceStore>,
                           snap: &mut UiSnapshot,
                           seq: &mut u64,
                           ws_clock: &mut u64,
                           app: &mut CapyCtkApp,
                           router: &mut InputRouter,
                           scene_seq: &mut u64| {
            let t0 = *now_ns;
            let dispatch_ui = |app: &mut CapyCtkApp,
                               session: &mut UiSession<TestDummyRenderer>,
                               controller: &mut WorkspaceController<MemWorkspaceStore>,
                               snap: &mut UiSnapshot,
                               seq: &mut u64,
                               ws_clock: &mut u64,
                               t: u64| {
                let mut actions = Vec::new();
                for msg in ui_rx.try_iter() {
                    if let ShellUiMsg::Pointer {
                        phase, source, position_logical, modifiers, press_grant, presentation, popup_state, input_ns, window_leave, palm, ..
                    } = msg
                    {
                        let out = app.handle_input(AppInput::Pointer {
                            phase,
                            source,
                            pos: position_logical,
                            viewport,
                            modifiers,
                            press_grant,
                            presentation,
                            popup_state,
                            input_ns,
                            now_ns: t,
                            window_leave,
                            palm,
                        });
                        for op in out.ops {
                            if let OutcomeOp::Action(act) = op {
                                actions.push(act);
                            }
                        }
                    }
                }
                if !actions.is_empty() {
                    drain_owner(session, controller, snap, seq, ws_clock, app, actions, t);
                }
            };
            let (down_ms, down_pos) = samples[0];
            router.handle(
                RouterInput::Touch {
                    scale,
                    contacts: vec![TouchInput {
                        slot,
                        phase: PointerPhase::Down,
                        position_logical: Some(down_pos),
                        press_grant: None,
                        time: InputTimestamp::same(t0 + down_ms * MS),
                    }],
                },
                |_| {},
            );
            dispatch_ui(app, session, controller, snap, seq, ws_clock, t0 + down_ms * MS);
            for &(ms, pos) in &samples[1..] {
                let t = t0 + ms * MS;
                router.handle(
                    RouterInput::Touch {
                        scale,
                        contacts: vec![TouchInput {
                            slot,
                            phase: PointerPhase::Move,
                            position_logical: Some(pos),
                            press_grant: None,
                            time: InputTimestamp::same(t),
                        }],
                    },
                    |_| {},
                );
                dispatch_ui(app, session, controller, snap, seq, ws_clock, t);
                let _ = present(app, &core, t, scene_seq);
            }
            let lift_t = t0 + lift.0 * MS;
            router.handle(
                RouterInput::Touch {
                    scale,
                    contacts: vec![TouchInput {
                        slot,
                        phase: PointerPhase::Up,
                        position_logical: Some(lift.1),
                        press_grant: None,
                        time: InputTimestamp::same(lift_t),
                    }],
                },
                |_| {},
            );
            dispatch_ui(app, session, controller, snap, seq, ws_clock, lift_t);
            let mut t = lift_t;
            for _ in 0..80 {
                t += 16 * MS;
                let _ = app.handle_input(AppInput::TimerTick { now_ns: t });
                let acts = present(app, &core, t, scene_seq);
                if !acts.is_empty() {
                    drain_owner(session, controller, snap, seq, ws_clock, app, acts, t);
                }
            }
            *now_ns = t + 200 * MS;
        };
        let linear = |from: [f32; 2], to: [f32; 2], motion_ms: u64, steps: u64| -> Vec<(u64, [f32; 2])> {
            (0..=steps)
                .map(|i| {
                    let frac = i as f32 / steps as f32;
                    (motion_ms * i / steps, [from[0] + (to[0] - from[0]) * frac, from[1] + (to[1] - from[1]) * frac])
                })
                .collect()
        };

        let fwd_wide = linear([295.0, 94.0], [26.0, 94.0], 340, 20);
        let fwd_paint = linear([245.0, 94.0], [26.0, 94.0], 340, 20);
        let back_wide = linear([50.0, 94.0], [275.0, 94.0], 250, 15);
        run_samples(1, &fwd_wide, (350, [26.0, 94.0]), &mut now_ns, &mut session, &mut controller, &mut snap, &mut seq, &mut ws_clock, &mut app, &mut router, &mut scene_seq);
        assert_eq!(snap.layout.workspace_id.as_deref(), Some("builtin:workspace:illustrator"));

        run_samples(2, &fwd_paint, (350, [26.0, 94.0]), &mut now_ns, &mut session, &mut controller, &mut snap, &mut seq, &mut ws_clock, &mut app, &mut router, &mut scene_seq);
        assert_eq!(snap.layout.workspace_id.as_deref(), Some("builtin:workspace:photographer"));

        run_samples(3, &back_wide, (260, [275.0, 94.0]), &mut now_ns, &mut session, &mut controller, &mut snap, &mut seq, &mut ws_clock, &mut app, &mut router, &mut scene_seq);
        assert_eq!(snap.layout.workspace_id.as_deref(), Some("builtin:workspace:illustrator"));

        run_samples(4, &back_wide, (260, [275.0, 94.0]), &mut now_ns, &mut session, &mut controller, &mut snap, &mut seq, &mut ws_clock, &mut app, &mut router, &mut scene_seq);
        assert_eq!(snap.layout.workspace_id.as_deref(), Some("builtin:workspace:painter"));

        let short_linear = linear([286.0, 94.0], [156.0, 94.0], 240, 14);
        run_samples(5, &short_linear, (265, [156.0, 94.0]), &mut now_ns, &mut session, &mut controller, &mut snap, &mut seq, &mut ws_clock, &mut app, &mut router, &mut scene_seq);
        assert_eq!(snap.layout.workspace_id.as_deref(), Some("builtin:workspace:illustrator"));

        run_samples(6, &back_wide, (260, [275.0, 94.0]), &mut now_ns, &mut session, &mut controller, &mut snap, &mut seq, &mut ws_clock, &mut app, &mut router, &mut scene_seq);
        assert_eq!(snap.layout.workspace_id.as_deref(), Some("builtin:workspace:painter"));

        let slow_samples = linear([286.0, 94.0], [196.0, 94.0], 500, 30);
        run_samples(7, &slow_samples, (520, [196.0, 94.0]), &mut now_ns, &mut session, &mut controller, &mut snap, &mut seq, &mut ws_clock, &mut app, &mut router, &mut scene_seq);
        assert_eq!(snap.layout.workspace_id.as_deref(), Some("builtin:workspace:painter"));
    }

    struct PhoneGalleryHarness {
        clock_ns: Arc<std::sync::atomic::AtomicU64>,
        scheduler: ctk_runtime::platform::FrameScheduler,
        requests: ctk_runtime::platform::FrameRequests,
        router: ctk_runtime::router::InputRouter,
        action_rx: mpsc::Receiver<CapyAction>,
        tile_center: [f32; 2],
        tile_height: f32,
        expected_item: layer_ui::gallery::GalleryItemKey,
        _handle: Box<dyn ctk_runtime::platform::ShellJoin>,
    }

    impl PhoneGalleryHarness {
        const PERIOD_NS: u64 = 16_666_667;

        fn web_ts(time_ms: f64) -> u64 {
            ((time_ms + 1_000.0) * 1_000_000.0).round() as u64
        }

        fn new(platform: layer_ui::Platform, t0: u64) -> Self {
            use ctk_runtime::platform::{FrameRequests, FrameScheduler, LoopSlot, RuntimeClock, ShellJoin, UI_STAGE};
            use ctk_runtime::router::InputRouter;
            use ctk_runtime::state::{
                CompMsg, CompSender, Delivery, SharedState, ShellLayout, ShellUiSender, SurfaceSize, UiMsg, UiSender,
            };
            use ctk_runtime::ui::start_ui_loop;
            use layer_ui::gallery::{
                CloudState, FolderId, GalleryDrawing, GalleryEntryId, GalleryItem, GalleryItemKey, GalleryPathSegment,
                GalleryRef, GalleryView, ScreenMode,
            };
            use layer_ui::{UiSnapshot, WorkspacePreset};
            use layer_ui_app::TargetQuery;
            use std::sync::atomic::AtomicU64;

            struct StepClock(Arc<AtomicU64>);
            impl RuntimeClock for StepClock {
                fn now_ns(&self) -> u64 {
                    self.0.load(Ordering::Acquire)
                }
            }
            struct DetachedJoin;
            impl ShellJoin for DetachedJoin {
                fn join(self: Box<Self>) {}
            }

            let viewport = [390.0_f32, 844.0_f32];
            let (_session, mut snap, _seq) =
                measured_preset(viewport, platform, WorkspacePreset::initial(platform, true), 2.0);
            let entry = GalleryRef {
                folder: FolderId::primary(),
                entry: GalleryEntryId::new("Sketch 1.capy").unwrap(),
            };
            let item = GalleryItem::Drawing(GalleryDrawing {
                id: entry.clone(),
                name: "Sketch 1".into(),
                stack: None,
                canvas_size: Some([1920, 1080]),
                modified_ms: 1,
                bytes: 1024,
                cloud: CloudState::Local,
                on_this_device: false,
                open_tab: None,
                deleted_ms: None,
                original_stack: None,
                has_import_report: false,
                has_import_notes: false,
                importing: false,
            });
            snap.gallery = Arc::new(GalleryView {
                screen: ScreenMode::Gallery,
                path: vec![GalleryPathSegment { label: "Drawings".into(), link: None }],
                items: vec![item],
                ref_keys: Arc::new([(entry.clone(), layer_ui::gallery::DrawingKey::new(1).unwrap())].into()),
                ..Default::default()
            });
            let expected_item = GalleryItemKey::Drawing { target: entry };
            let clock_ns = Arc::new(AtomicU64::new(t0));
            let shared = Arc::new(SharedState::<UiSnapshot>::with_clock(Arc::new(StepClock(
                Arc::clone(&clock_ns),
            ))));
            let layout = ShellLayout {
                geometry_epoch: 1,
                size: SurfaceSize::Logical([viewport[0] as u32, viewport[1] as u32]),
                scale: 2.0,
                configured: true,
                activated: true,
                ..ShellLayout::default()
            };
            shared.shell.layout.store(Arc::new(layout.clone()));

            let scheduler = FrameScheduler::new(Arc::new(|| {}));
            let (id, waker) = scheduler.register(UI_STAGE);
            let (raw_ui_tx, ui_rx) = mpsc::channel();
            let ui_tx = UiSender::new(raw_ui_tx, waker.clone());
            let pending_start = Arc::new(std::sync::Mutex::new(None));
            let pending_start_slot = Arc::clone(&pending_start);
            let ui_slot = LoopSlot::new(waker, move |start| {
                *pending_start_slot.lock().unwrap() = Some(start);
                Ok(Box::new(DetachedJoin) as Box<dyn ShellJoin>)
            });
            let (raw_comp_tx, comp_rx) = mpsc::channel();
            let (action_tx, action_rx) = mpsc::channel();
            let (owner, _owner_rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
            let handle = start_ui_loop(
                ui_slot,
                CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default())),
                Arc::clone(&shared),
                ui_tx.clone(),
                ui_rx,
                CompSender::new(raw_comp_tx.clone(), Arc::new(TestNoopWaker)),
                Box::new(|_, _, _| Box::new(TestNoopA11y)),
                Arc::new(TestActionSink(action_tx)),
                Arc::new(TestNoopShell),
                Arc::new(ctk_runtime::services::UnsupportedServices::default()),
            )
            .unwrap();
            scheduler.start(id, pending_start.lock().unwrap().take().unwrap());

            let router = InputRouter::new(
                shared.runtime_core(),
                CompSender::new(raw_comp_tx, Arc::new(TestNoopWaker)),
                ShellUiSender::from_ui_tx(ui_tx.clone()),
            );
            let requests = FrameRequests::default();

            ui_tx
                .send(UiMsg::Viewport(ctk_runtime::state::SurfaceConfigure::from_layout(&layout, 1, false, t0)))
                .unwrap();
            ui_tx.send(UiMsg::Snapshot(Arc::new(snap))).unwrap();
            assert!(scheduler.deliver());
            let _ = scheduler.frame(requests.due_by(t0, Self::PERIOD_NS));

            let frame = comp_rx
                .try_iter()
                .filter_map(|msg| match msg {
                    CompMsg::Scene { frame, .. } => Some(frame),
                    _ => None,
                })
                .last()
                .expect("initial gallery frame");
            shared.ui.present_frame(&frame);
            ui_tx.send(UiMsg::ScenePresented { scene_seq: frame.scene_seq }).unwrap();

            let (reply_tx, reply_rx) = mpsc::channel();
            ui_tx
                .send(UiMsg::App(CapyUiEvent::QueryTarget(TargetQuery::GalleryItem(0), reply_tx), Delivery::AfterRender))
                .unwrap();
            assert!(scheduler.deliver());
            let _ = scheduler.frame(requests.due_by(t0, Self::PERIOD_NS));
            let tile_rect = reply_rx.recv().unwrap().expect("gallery tile rect");
            let tile_center = [tile_rect.x + tile_rect.width * 0.5, tile_rect.y + tile_rect.height * 0.5];
            action_rx.try_iter().for_each(drop);

            Self {
                clock_ns,
                scheduler,
                requests,
                router,
                action_rx,
                tile_center,
                tile_height: tile_rect.height,
                expected_item,
                _handle: handle,
            }
        }

        fn send_touch(&mut self, phase: PointerPhase, pos: [f32; 2], event_ns: u64, receipt_ns: u64) {
            use ctk_runtime::router::{InputTimestamp, RouterInput, TouchInput};
            self.clock_ns.store(receipt_ns, Ordering::Release);
            self.router.handle(
                RouterInput::TouchSample {
                    scale: 2.0,
                    contact: TouchInput {
                        slot: 1,
                        phase,
                        position_logical: Some(pos),
                        press_grant: None,
                        time: InputTimestamp::new(event_ns, receipt_ns),
                    },
                },
                |_| {},
            );
            self.router.handle(RouterInput::TouchFrame, |_| {});
            assert!(self.scheduler.deliver());
        }

        fn take_start_select(&self) -> Vec<layer_ui::gallery::GalleryItemKey> {
            use layer_ui::gallery::GalleryAction;
            self.action_rx
                .try_iter()
                .filter_map(|CapyAction(msg)| match msg {
                    OwnerMsg::DispatchAsync {
                        action: UiAction::Gallery { action: GalleryAction::StartSelecting { item } },
                        ..
                    } => Some(item),
                    _ => None,
                })
                .collect()
        }
    }

    #[test]
    fn phone_gallery_touch_hold_starts_selecting_through_web_frame_scheduler_and_native_hosts() {
        use ctk_runtime::platform::Trigger;
        use layer_ui::Platform;

        let ms = 1_000_000u64;
        for (platform, send_late_jitter) in [
            (Platform::Web, false),
            (Platform::Web, true),
            (Platform::Android, false),
            (Platform::Ios, false),
        ] {
            let mut h = PhoneGalleryHarness::new(platform, PhoneGalleryHarness::web_ts(10_000.0));
            let down_receipt_ns = PhoneGalleryHarness::web_ts(10_100.0);
            let down_event_ns = PhoneGalleryHarness::web_ts(10_098.0);
            h.send_touch(PointerPhase::Down, h.tile_center, down_event_ns, down_receipt_ns);
            assert!(h.take_start_select().is_empty());

            let raf1 = down_receipt_ns + PhoneGalleryHarness::PERIOD_NS;
            h.clock_ns.store(raf1, Ordering::Release);
            let due1 = h.requests.due_by(raf1, PhoneGalleryHarness::PERIOD_NS);
            let next = h.scheduler.frame(due1);
            let hold_deadline = down_event_ns + ctk::LONG_PRESS_NS;
            assert_eq!(next, Some(hold_deadline));
            let triggers = h.requests.arm(next, due1, PhoneGalleryHarness::PERIOD_NS);
            let wake_at = triggers
                .iter()
                .find_map(|t| match *t {
                    Trigger::Timer(at) => Some(at),
                    _ => None,
                })
                .expect("hold wake timer");
            assert_eq!(wake_at, hold_deadline - PhoneGalleryHarness::PERIOD_NS);

            if send_late_jitter {
                let jitter_ns = hold_deadline + 2 * ms;
                h.send_touch(PointerPhase::Move, [h.tile_center[0] + 0.2, h.tile_center[1] + 0.1], jitter_ns, jitter_ns);
                assert_eq!(h.take_start_select(), vec![h.expected_item.clone()]);
            } else {
                let early_wake = wake_at + ms;
                h.clock_ns.store(early_wake, Ordering::Release);
                h.requests.timer_fired();
                assert!(h.scheduler.handle_due(h.requests.due_by(early_wake, PhoneGalleryHarness::PERIOD_NS)));
                assert!(h.take_start_select().is_empty());

                h.clock_ns.store(hold_deadline, Ordering::Release);
                let _ = h.scheduler.frame(h.requests.due_by(hold_deadline, PhoneGalleryHarness::PERIOD_NS));
                assert_eq!(h.take_start_select(), vec![h.expected_item.clone()]);
            }
        }
    }

    #[test]
    fn web_touch_lag_repros_preserve_event_time_in_gallery_hold_recognition() {
        use layer_ui::Platform;

        let run_case = |events: &[(PointerPhase, [f32; 2], f64, f64)]| {
            let mut h = PhoneGalleryHarness::new(Platform::Web, PhoneGalleryHarness::web_ts(9_000.0));
            let origin = h.tile_center;
            for &(phase, delta, event_ms, receipt_ms) in events {
                h.send_touch(
                    phase,
                    [origin[0] + delta[0], origin[1] + delta[1]],
                    PhoneGalleryHarness::web_ts(event_ms),
                    PhoneGalleryHarness::web_ts(receipt_ms),
                );
            }
            (h.take_start_select(), h.expected_item)
        };

        let (selected, _) = run_case(&[
            (PointerPhase::Down, [0.0, 0.0], 10_000.0, 10_000.0),
            (PointerPhase::Up, [0.0, 0.0], 10_200.0, 10_510.0),
        ]);
        assert!(selected.is_empty());

        let tile_height = PhoneGalleryHarness::new(Platform::Web, PhoneGalleryHarness::web_ts(9_000.0)).tile_height;
        let (selected, _) = run_case(&[
            (PointerPhase::Down, [0.0, 0.0], 10_000.0, 10_000.0),
            (PointerPhase::Move, [0.0, tile_height * 0.5 + 16.0], 10_200.0, 10_510.0),
        ]);
        assert!(selected.is_empty());

        let (selected, expected) = run_case(&[
            (PointerPhase::Down, [0.0, 0.0], 10_000.0, 10_300.0),
            (PointerPhase::Up, [0.0, 0.0], 10_501.0, 10_501.0),
        ]);
        assert_eq!(selected, vec![expected]);
    }

    #[test]
    fn mask_to_region_maps_glass_rail_and_preserves_clip_and_strength() {
        let sc = 40.0 / 36.0;
        let mask = ctk_render::BackdropMask {
            shape: ctk_render::BackdropMaskShape::Rail {
                bounds: [0.0, 350.0, 145.0, 480.0],
                center_x_dp: 28.0,
                travel_y_dp: [206.667, 385.333],
                thumb_y_dp: 296.0,
                rail_scale: sc,
                px_per_dp: 2.0,
                tapered: true,
            },
            strength: 0.75,
            contrast: None,
            probe: [0.0, 350.0, 145.0, 480.0],
            clip_rect: [0.0, 100.0, 780.0, 1400.0],
            clip_radii: [0.0; 4],
            clip_shape: ctk_scene::ShapeKind::Squircle,
            mesh_id: 0,
        };
        let region = mask_to_region(&mask);
        assert_eq!(region.bounds, [0.0, 350.0, 145.0, 480.0]);
        assert_eq!(region.radii, [28.0, 206.667, 385.333, 296.0]);
        assert_eq!(region.shape, [BackdropRegion::RAIL_KIND, 0.75, sc, 2.0]);
        assert_eq!(region.contrast, [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(region.clip_rect, [0.0, 100.0, 780.0, 1400.0]);
    }

    #[test]
    fn native_phone_system_bars_forward_through_ui_loop_and_gallery_clears_status_bar() {
        use ctk::{EdgeInsets, WindowInsets};
        use ctk_runtime::platform::ShellHandle;
        use ctk_runtime::state::{CompSender, Delivery, SharedState, ShellCmd, ShellLayout, SystemBars, UiMsg};
        use ctk_runtime::ui::start_ui_loop;
        use layer_ui::gallery::ScreenMode;
        use layer_ui::{DeviceClass, PhoneAction, Platform, Theme, UiAction, UiSnapshot, WorkspacePreset};
        use std::sync::Mutex;
        use std::time::Duration;

        #[derive(Default)]
        struct BarsShell {
            commands: Mutex<Vec<SystemBars>>,
        }
        impl BarsShell {
            fn take(&self) -> Vec<SystemBars> {
                std::mem::take(&mut *self.commands.lock().unwrap())
            }
        }
        impl ShellHandle for BarsShell {
            fn send(&self, cmd: ShellCmd) {
                if let ShellCmd::SetSystemBars(bars) = cmd {
                    self.commands.lock().unwrap().push(bars);
                }
            }
            fn stop(&self) {}
        }

        let run_host = |platform: Platform, device: DeviceClass, initial_vp: [f32; 2], status_bar_top: f32| {
            let (mut session, mut snap, mut seq) =
                measured_preset(initial_vp, platform, WorkspacePreset::initial(platform, true), 1.0);
            let ch_dev = session.set_device_class(device);
            let ch = ch_dev.merged(session.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap());
            seq += 1;
            snap = snap.publish_session(&mut session, ch, seq);

            let shared = Arc::new(SharedState::<UiSnapshot>::default());
            let mut layout = ShellLayout {
                geometry_epoch: 1,
                size: SurfaceSize::Logical([initial_vp[0] as u32, initial_vp[1] as u32]),
                configured: true,
                insets: WindowInsets {
                    safe_area: EdgeInsets { top: status_bar_top, bottom: 24.0, ..Default::default() },
                    system_bars: EdgeInsets { top: status_bar_top, ..Default::default() },
                    status_bar_top,
                    system_bars_visible: status_bar_top > 0.0,
                    ..Default::default()
                },
                ..ShellLayout::default()
            };
            shared.shell.layout.store(Arc::new(layout.clone()));
            let (ui_slot, ui_tx, ui_rx) = crate::capy_app::test_ui_channel();
            let (raw_comp_tx, _comp_rx) = mpsc::channel();
            let (action_tx, _action_rx) = mpsc::channel();
            let (owner, _owner_rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
            let shell = Arc::new(BarsShell::default());
            let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
            app.env_dark_override = None;
            let handle = start_ui_loop(
                ui_slot,
                app,
                Arc::clone(&shared),
                ui_tx.clone(),
                ui_rx,
                CompSender::new(raw_comp_tx, Arc::new(TestNoopWaker)),
                Box::new(|_, _, _| Box::new(TestNoopA11y)),
                Arc::new(TestActionSink(action_tx)),
                Arc::clone(&shell) as Arc<dyn ShellHandle>,
                Arc::new(ctk_runtime::services::UnsupportedServices::default()),
            )
            .unwrap();
            let sync = || {
                let (tx, rx) = mpsc::channel();
                ui_tx.send(UiMsg::App(CapyUiEvent::Sync(tx), Delivery::AfterRender)).unwrap();
                rx.recv_timeout(Duration::from_secs(3)).unwrap();
            };
            ui_tx
                .send(UiMsg::Viewport(ctk_runtime::state::SurfaceConfigure::from_layout(&layout, 1, false, 0)))
                .unwrap();
            sync();
            assert!(shell.take().is_empty(), "no SetSystemBars before snapshot");

            ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
            sync();
            let initial = shell.take();

            let dispatch_and_sync = |session: &mut layer_ui::UiSession<TestDummyRenderer>,
                                     snap: &mut UiSnapshot,
                                     seq: &mut u64,
                                     action: UiAction| {
                let ch = session.dispatch(action).unwrap();
                *seq += 1;
                *snap = snap.clone().publish_session(session, ch, *seq);
                ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
                sync();
                shell.take()
            };

            let mut step_events = vec![initial];
            if platform.native_phone_system_bars() && device == DeviceClass::Phone && initial_vp[0] < 480.0 {
                step_events.push(dispatch_and_sync(&mut session, &mut snap, &mut seq, UiAction::SetTheme { theme: Some(Theme::Light) }));
                step_events.push(dispatch_and_sync(&mut session, &mut snap, &mut seq, UiAction::Phone { action: PhoneAction::Capy }));

                session.set_gallery_shown(true);
                Arc::make_mut(&mut snap.gallery).screen = ScreenMode::Gallery;
                seq += 1;
                snap = snap.clone().publish_session(&mut session, layer_ui::UiChange { regions: layer_ui::regions::ALL, ..Default::default() }, seq);
                ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
                sync();
                step_events.push(shell.take());

                layout.geometry_epoch += 1;
                layout.size = SurfaceSize::Logical([initial_vp[1] as u32, initial_vp[0] as u32]);
                shared.shell.layout.store(Arc::new(layout.clone()));
                session.set_viewport([initial_vp[1], initial_vp[0]], [initial_vp[1] as u32, initial_vp[0] as u32]).unwrap();
                seq += 1;
                snap = snap.clone().publish_session(&mut session, layer_ui::UiChange { regions: layer_ui::regions::ALL, ..Default::default() }, seq);
                ui_tx
                    .send(UiMsg::Viewport(ctk_runtime::state::SurfaceConfigure::from_layout(&layout, 2, false, 0)))
                    .unwrap();
                ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
                sync();
                step_events.push(shell.take());

                session.set_gallery_shown(false);
                Arc::make_mut(&mut snap.gallery).screen = ScreenMode::Canvas;
                seq += 1;
                snap = snap.clone().publish_session(&mut session, layer_ui::UiChange { regions: layer_ui::regions::ALL, ..Default::default() }, seq);
                ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
                sync();
                step_events.push(shell.take());

                step_events.push(dispatch_and_sync(&mut session, &mut snap, &mut seq, UiAction::Phone { action: PhoneAction::Capy }));

                layout.geometry_epoch += 1;
                layout.size = SurfaceSize::Logical([initial_vp[0] as u32, initial_vp[1] as u32]);
                shared.shell.layout.store(Arc::new(layout.clone()));
                session.set_viewport(initial_vp, [initial_vp[0] as u32, initial_vp[1] as u32]).unwrap();
                seq += 1;
                snap = snap.clone().publish_session(&mut session, layer_ui::UiChange { regions: layer_ui::regions::ALL, ..Default::default() }, seq);
                ui_tx
                    .send(UiMsg::Viewport(ctk_runtime::state::SurfaceConfigure::from_layout(&layout, 3, false, 0)))
                    .unwrap();
                ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
                sync();
                step_events.push(shell.take());
            }

            let _ = ui_tx.send(UiMsg::Shutdown);
            handle.join();
            step_events
        };

        for platform in [Platform::Android, Platform::Ios] {
            let steps = run_host(platform, DeviceClass::Phone, [390.0, 844.0], 36.0);
            assert_eq!(steps[0], vec![SystemBars { status_visible: true, light_icons: true }], "{platform:?} initial dark portrait");
            assert_eq!(steps[1], vec![SystemBars { status_visible: true, light_icons: false }], "{platform:?} light portrait");
            assert_eq!(steps[2], vec![SystemBars { status_visible: false, light_icons: false }], "{platform:?} zen portrait");
            assert_eq!(steps[3], vec![SystemBars { status_visible: true, light_icons: false }], "{platform:?} gallery portrait");
            assert_eq!(steps[4], vec![SystemBars { status_visible: false, light_icons: false }], "{platform:?} gallery landscape");
            assert!(steps[5].is_empty(), "{platform:?} close gallery in landscape keeps hidden");
            assert!(steps[6].is_empty(), "{platform:?} leave zen in landscape keeps hidden");
            assert_eq!(steps[7], vec![SystemBars { status_visible: true, light_icons: false }], "{platform:?} rotate back to portrait");
        }

        for (platform, device, vp) in [
            (Platform::Web, DeviceClass::Phone, [390.0, 844.0]),
            (Platform::Android, DeviceClass::Tablet, [1024.0, 768.0]),
            (Platform::Android, DeviceClass::Tablet, [375.0, 1024.0]),
            (Platform::Ios, DeviceClass::Tablet, [768.0, 1024.0]),
            (Platform::Ios, DeviceClass::Tablet, [375.0, 1024.0]),
            (Platform::Gtk, DeviceClass::Desktop, [390.0, 844.0]),
        ] {
            let steps = run_host(platform, device, vp, 0.0);
            assert_eq!(steps[0], vec![SystemBars { status_visible: false, light_icons: true }], "{platform:?} {device:?} {vp:?}");
        }

        let mut gallery_host = WorkspaceHost::with_platform(Platform::Android);
        let (mut session, mut snap, mut seq) =
            measured_preset([390.0, 844.0], Platform::Android, WorkspacePreset::Painter, 1.0);
        let _ = session.set_device_class(DeviceClass::Phone);
        session.set_gallery_shown(true);
        Arc::make_mut(&mut snap.gallery).screen = ScreenMode::Gallery;
        seq += 1;
        snap = snap.publish_session(&mut session, layer_ui::UiChange { regions: layer_ui::regions::ALL, ..Default::default() }, seq);
        let chrome = ctk::WindowChromeState {
            insets: WindowInsets {
                safe_area: EdgeInsets { top: 0.0, bottom: 24.0, ..Default::default() },
                status_bar_top: 36.0,
                system_bars_visible: false,
                ..Default::default()
            },
            ..Default::default()
        };
        gallery_host.set_window_chrome(chrome);
        gallery_host.update_snapshot(Arc::new(snap), 1_000);
        let built = gallery_host.build_scene([390.0, 844.0], 1.0, Some(true), 2_000);
        let mut top_controls = 0usize;
        for hit in built.scene.hit_regions.0.iter() {
            if hit.rect.height > 0.0 && hit.rect.height <= 64.0 && hit.rect.y < 120.0 {
                top_controls += 1;
                assert!(hit.rect.y >= 36.0 - 0.01, "gallery top control {:?} overlaps 36px status bar", hit.rect);
            }
        }
        assert!(top_controls >= 3, "expected gallery top bar controls below status bar, got {top_controls}");
    }

    #[test]
    fn menu_action_event_routes_mac_text_commands_to_focused_fields_and_gallery_not_canvas() {
        use ctk_runtime::ui::{AppEvent, AppInput, CtkApp, OutcomeOp};
        use layer_ui::{ColorEditorDialogAction, ColorSlot, CommandId, HostRequestKind, Platform, UiAction, WorkspacePreset};
        use layer_ui::gallery::{CloudState, FolderId, GalleryAction, GalleryDrawing, GalleryEntryId, GalleryItem, GalleryRef, GalleryRoute, ScreenMode};

        let vp = [1440.0, 900.0];
        let (mut session, mut snap, mut seq) = measured_preset(vp, Platform::Mac, WorkspacePreset::Illustrator, 1.0);
        let (owner, _owner_rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        app.set_accessibility_active(true);
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 1_000 });
        let _ = app.build_scene(vp, 1.0, 1_000);
        let _ = app.notify(AppEvent::ScenePresented { scene_seq: 1, retain_from: 1, scroll_offsets: Arc::from([]), transform_offsets: Arc::from([]), pointer: None, now_ns: 1_500 });

        let size_node = app.build_a11y_tree().nodes.iter().find_map(|(id, node)| {
            (node.author_id() == Some("tool-setting-size")).then_some((*id, node.bounds()?))
        }).expect("Brush size readout node");
        let center = [(size_node.1.x0 + size_node.1.x1) as f32 * 0.5, (size_node.1.y0 + size_node.1.y1) as f32 * 0.5];
        let _ = app.handle_input(AppInput::Pointer {
            phase: ctk::PointerPhase::Down,
            source: ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary },
            pos: center, viewport: vp, modifiers: Default::default(), press_grant: None,
            presentation: None, popup_state: Default::default(), input_ns: 2_000, now_ns: 2_000, window_leave: false, palm: ctk::PalmTouch::NONE,
        });
        let _ = app.handle_input(AppInput::Pointer {
            phase: ctk::PointerPhase::Up,
            source: ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary },
            pos: center, viewport: vp, modifiers: Default::default(), press_grant: None,
            presentation: None, popup_state: Default::default(), input_ns: 2_100, now_ns: 2_100, window_leave: false, palm: ctk::PalmTouch::NONE,
        });
        assert!(app.host.text_input_active());
        let _ = app.handle_input(AppInput::Key {
            key: ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_RIGHT, utf8: String::new(), modifiers: Default::default() }.into(),
            input_ns: 2_200, now_ns: 2_200,
        });
        let orig = app.ime_state().surrounding_text.clone();
        assert_eq!(app.ime_state().anchor_byte, app.ime_state().cursor_byte);

        let menu = |app: &mut CapyCtkApp, command: CommandId, now_ns: u64| {
            app.notify(AppEvent::Custom {
                query: CapyUiEvent::MenuAction(UiAction::Invoke { command }),
                viewport: vp, scale: 1.0, now_ns,
            })
        };
        let ui_actions = |ops: &[OutcomeOp<CapyAction>]| -> Vec<UiAction> {
            ops.iter().filter_map(|op| match op {
                OutcomeOp::Action(CapyAction(OwnerMsg::DispatchAsync { action, .. })) => Some(action.clone()),
                _ => None,
            }).collect()
        };

        let sel = menu(&mut app, CommandId::SelectAll, 3_000);
        assert!(ui_actions(&sel.ops).is_empty(), "Mac menu SelectAll in Brush size must not dispatch to canvas: {:?}", ui_actions(&sel.ops));
        let ime = app.ime_state();
        assert_eq!((ime.anchor_byte.min(ime.cursor_byte), ime.anchor_byte.max(ime.cursor_byte)), (0, orig.len() as u32));

        let copy = menu(&mut app, CommandId::Copy, 3_100);
        assert!(ui_actions(&copy.ops).is_empty());
        assert!(copy.ops.iter().any(|op| matches!(op, OutcomeOp::Effect(ctk::Effect::WriteClipboardText(t)) if *t == orig)));

        let _ = app.handle_input(AppInput::Key {
            key: ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: Default::default() }.into(),
            input_ns: 3_200, now_ns: 3_200,
        });
        assert!(!app.host.text_input_active());
        let canvas_sel = menu(&mut app, CommandId::SelectAll, 3_300);
        assert_eq!(ui_actions(&canvas_sel.ops), vec![UiAction::Invoke { command: CommandId::SelectAll }]);
        let canvas_undo = menu(&mut app, CommandId::Undo, 3_400);
        assert_eq!(ui_actions(&canvas_undo.ops), vec![UiAction::Invoke { command: CommandId::Undo }]);

        session.dispatch(UiAction::ColorSlotMenu { slot: ColorSlot::Foreground, library: false }).unwrap();
        let request = session.state().requests.iter().find(|r| matches!(r.kind, HostRequestKind::ColorSlot { .. })).unwrap().id;
        let change = session.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Open { request } }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, change, seq);
        let hex = snap.color_editor.as_ref().unwrap().form.editor.hex.clone();
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 4_000 });
        let _ = app.build_scene(vp, 1.0, 4_000);
        let _ = app.notify(AppEvent::ScenePresented { scene_seq: 2, retain_from: 2, scroll_offsets: Arc::from([]), transform_offsets: Arc::from([]), pointer: None, now_ns: 4_050 });
        let hex_node = app.build_a11y_tree().nodes.iter().find_map(|(id, node)| {
            (node.role() == accesskit::Role::TextInput && node.value() == Some(hex.as_str())).then_some(*id)
        }).expect("ColorEditor hex input node");
        let _ = app.handle_input(AppInput::AccessibilityAction {
            request: accesskit::ActionRequest { action: accesskit::Action::Focus, target_tree: accesskit::TreeId::ROOT, target_node: hex_node, data: None },
            now_ns: 4_100,
        });
        assert!(app.host.text_input_active());
        let _ = app.handle_input(AppInput::Key {
            key: ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_RIGHT, utf8: String::new(), modifiers: Default::default() }.into(),
            input_ns: 4_200, now_ns: 4_200,
        });
        assert_eq!(app.ime_state().anchor_byte, app.ime_state().cursor_byte);
        let hex_sel = menu(&mut app, CommandId::SelectAll, 4_300);
        assert!(ui_actions(&hex_sel.ops).is_empty(), "Mac menu SelectAll in Color hex must not dispatch to canvas");
        let hex_ime = app.ime_state();
        assert_eq!((hex_ime.anchor_byte.min(hex_ime.cursor_byte), hex_ime.anchor_byte.max(hex_ime.cursor_byte)), (0, hex.len() as u32));
        let hex_cut = menu(&mut app, CommandId::Cut, 4_400);
        assert!(ui_actions(&hex_cut.ops).is_empty());
        assert!(hex_cut.ops.iter().any(|op| matches!(op, OutcomeOp::Effect(ctk::Effect::WriteClipboardText(t)) if *t == hex)));
        assert_eq!(app.ime_state().surrounding_text, "");

        let (mut gal_session, mut gal_snap, _) = measured_preset(vp, Platform::Mac, WorkspacePreset::Illustrator, 1.0);
        gal_session.set_gallery_shown(true);
        let gallery = Arc::make_mut(&mut gal_snap.gallery);
        gallery.screen = ScreenMode::Gallery;
        gallery.route = GalleryRoute::Root;
        let study_ref = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId("study.capy".into()) };
        gallery.items = vec![GalleryItem::Drawing(GalleryDrawing {
            id: study_ref.clone(),
            name: "Study".into(),
            stack: None,
            canvas_size: Some([1024, 768]),
            modified_ms: 1,
            bytes: 100,
            open_tab: Some(1),
            on_this_device: true,
            cloud: CloudState::Local,
            deleted_ms: None,
            original_stack: None,
            has_import_report: false,
            has_import_notes: false,
            importing: false,
        })];
        gallery.ref_keys = Arc::new([(study_ref, layer_ui::gallery::DrawingKey::new(1).unwrap())].into());
        let (gal_owner, _gal_rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut gal_app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), gal_owner, Arc::new(CapyChrome::default()));
        let _ = gal_app.notify(AppEvent::Snapshot { snapshot: Arc::new(gal_snap), now_ns: 5_000 });
        let _ = gal_app.build_scene(vp, 1.0, 5_000);
        let gal_sel = menu(&mut gal_app, CommandId::SelectAll, 5_200);
        assert_eq!(ui_actions(&gal_sel.ops), vec![UiAction::Gallery { action: GalleryAction::SelectAll }]);
    }

    #[test]
    fn navigator_tab_switch_holds_previous_texture_through_ordinary_and_rapid_switches_until_incoming_publishes() {
        use ctk_runtime::platform::HostTextureSource;
        use layer_canvas_host::render_thread::{NavigatorSlot, PublishedNavigator};
        use layer_ui::NavigatorHandoff;
        use layer_ui_kit::components::charts::{
            navigator_live_texture_id, navigator_stand_in_texture_id,
        };

        ctk::with_shared_measurer(|m| m.fonts().wait_until_ready());
        let rasterizer = layer_render_wgpu::WgpuRasterizer::new_native_headless(Default::default())
            .expect("physical GPU required");
        let make_tex = |label: &str, w: u32, h: u32| {
            rasterizer.device().create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
        };
        let tex_a = make_tex("nav-a", 160, 80);
        let tex_b = make_tex("nav-b", 80, 160);
        let tex_c = make_tex("nav-c", 100, 100);

        let slot_a: NavigatorSlot = Arc::new(Mutex::new(None));
        let host_textures = SharedHostTextures::new(slot_a.clone());
        let gen_a = host_textures.set_navigator_demand(true);
        assert_eq!(gen_a, 1);
        *slot_a.lock().unwrap() = Some(PublishedNavigator {
            generation: gen_a, texture: tex_a.clone(), revision: 1, document_extent: [1600, 800],
        });

        let ids_of = |textures: &[ctk_runtime::platform::HostTexture]| -> Vec<u64> {
            let mut out: Vec<_> = textures.iter().map(|t| t.id).collect();
            out.sort_unstable();
            out
        };
        let settled_a = host_textures.latest();
        assert_eq!(ids_of(&settled_a), vec![navigator_live_texture_id(gen_a), navigator_stand_in_texture_id(gen_a)]);
        assert!(settled_a.iter().all(|t| t.texture == tex_a));

        let slot_b: NavigatorSlot = Arc::new(Mutex::new(None));
        let (gen_b, retained_b) = host_textures.replace_navigator(slot_b.clone(), true);
        assert!(retained_b && gen_b > gen_a);
        let handoff_a = NavigatorHandoff {
            texture_id: navigator_stand_in_texture_id(gen_a),
            document_size: [1600, 800],
        };
        assert_eq!(host_textures.navigator_snapshot_state(), (gen_b, Some(handoff_a)));
        let during_ab = host_textures.latest();
        assert_eq!(ids_of(&during_ab), vec![navigator_stand_in_texture_id(gen_a)]);
        assert_eq!(during_ab[0].texture, tex_a, "A -> B must hold A's texture until B publishes");

        let slot_c: NavigatorSlot = Arc::new(Mutex::new(None));
        let (gen_c, retained_c) = host_textures.replace_navigator(slot_c.clone(), true);
        assert!(retained_c && gen_c > gen_b);
        assert_eq!(host_textures.navigator_snapshot_state(), (gen_c, Some(handoff_a)));
        *slot_b.lock().unwrap() = Some(PublishedNavigator {
            generation: gen_b, texture: tex_b.clone(), revision: 1, document_extent: [800, 1600],
        });
        *slot_c.lock().unwrap() = Some(PublishedNavigator {
            generation: gen_b, texture: tex_b.clone(), revision: 1, document_extent: [800, 1600],
        });
        assert_eq!(
            host_textures.published_navigator_revision(),
            None,
            "stale generation B overview in C's slot must be ignored"
        );
        let during_abc = host_textures.latest();
        assert_eq!(ids_of(&during_abc), vec![navigator_stand_in_texture_id(gen_a)]);
        assert_eq!(during_abc[0].texture, tex_a, "rapid A -> B -> C must hold A until a matching generation arrives");

        *slot_c.lock().unwrap() = Some(PublishedNavigator {
            generation: gen_c, texture: tex_c.clone(), revision: 1, document_extent: [800, 800],
        });
        assert_eq!(host_textures.published_navigator_revision(), Some((gen_c, 1)));
        let after_c = host_textures.latest();
        assert_eq!(ids_of(&after_c), vec![navigator_live_texture_id(gen_c), navigator_stand_in_texture_id(gen_c)]);
        assert!(after_c.iter().all(|t| t.texture == tex_c));

        let slot_surface_only: NavigatorSlot = Arc::new(Mutex::new(None));
        let (gen_so, retained_so) = host_textures.replace_navigator(slot_surface_only, false);
        assert!(!retained_so && gen_so > gen_c);
        assert_eq!(host_textures.navigator_snapshot_state(), (gen_so, None));
        assert!(
            host_textures.latest().is_empty(),
            "SurfaceOnly switch must clear both cached Navigator images"
        );

        let vp = [1440.0, 900.0];
        let (mut session, mut snap_a, _) = measured_preset(vp, Platform::Gtk, layer_ui::WorkspacePreset::Illustrator, 1.0);
        let group = session.state().workspace.layout.panel_group(layer_ui::Panel::Navigator).unwrap();
        let _ = session.dispatch(UiAction::SelectPanelTab { group, panel: layer_ui::Panel::Navigator }).unwrap();
        let change = layer_ui::UiChange { revision: session.state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
        snap_a = snap_a.publish_session(&mut session, change, 2);
        snap_a.launch = layer_ui::LaunchView::SETTLED;
        snap_a.navigator_generation = gen_a;
        snap_a.navigator_handoff = None;
        let tabs_for = |active: usize| {
            vec![
                layer_ui::DocumentTab { id: "1".into(), title: "Wide".into(), width: 1600, height: 800, active: active == 0, modified: false, location: String::new() },
                layer_ui::DocumentTab { id: "2".into(), title: "Tall".into(), width: 800, height: 1600, active: active == 1, modified: false, location: String::new() },
                layer_ui::DocumentTab { id: "3".into(), title: "Square".into(), width: 800, height: 800, active: active == 2, modified: false, location: String::new() },
            ]
        };
        Arc::make_mut(&mut snap_a.document).tabs = tabs_for(0);
        let mut snap_b = snap_a.clone();
        snap_b.revision += 1;
        snap_b.navigator_generation = gen_b;
        snap_b.navigator_handoff = Some(handoff_a);
        Arc::make_mut(&mut snap_b.document).tabs = tabs_for(1);
        let mut snap_c = snap_b.clone();
        snap_c.revision += 1;
        snap_c.navigator_generation = gen_c;
        snap_c.navigator_handoff = Some(handoff_a);
        Arc::make_mut(&mut snap_c.document).tabs = tabs_for(2);

        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let tex_rect = |built: &BuiltAppScene<CapyAction>, target: u64| {
            built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                ctk_scene::DrawCmd::Image { rect, texture_id, .. } if *texture_id == target => Some(*rect),
                _ => None,
            })
        };
        let nav_spec = |built: &BuiltAppScene<CapyAction>| {
            built.actions.iter().find_map(|CapyAction(m)| match m {
                OwnerMsg::SetNavigator(Some(spec)) => Some(*spec),
                _ => None,
            })
        };

        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap_a), now_ns: 1_000_000_000 });
        let _ = app.notify(AppEvent::Custom {
            query: CapyUiEvent::NavigatorReady { generation: gen_a, ready: true },
            viewport: vp, scale: 1.0, now_ns: 1_000_000_000,
        });
        let built_a = app.build_scene(vp, 1.0, 1_000_000_000);
        let rect_a = tex_rect(&built_a, navigator_live_texture_id(gen_a)).expect("settled A draws live Navigator");
        assert_eq!(tex_rect(&built_a, navigator_stand_in_texture_id(gen_a)), Some(rect_a));
        assert!((rect_a.width / rect_a.height - 2.0).abs() < 0.08, "A rect must be 2:1 landscape: {rect_a:?}");

        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap_b), now_ns: 1_016_000_000 });
        let built_b = app.build_scene(vp, 1.0, 1_016_000_000);
        let rect_handoff_b = tex_rect(&built_b, handoff_a.texture_id).expect("waiting B draws A handoff");
        assert!((rect_handoff_b.width / rect_handoff_b.height - 2.0).abs() < 0.08, "B must hold A's 2:1 aspect: {rect_handoff_b:?}");
        let spec_b = nav_spec(&built_b).expect("waiting B requests B's extent");
        assert!(spec_b.extent[1] > spec_b.extent[0], "B request must be portrait: {spec_b:?}");

        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap_c), now_ns: 1_032_000_000 });
        let stale_outcome = app.notify(AppEvent::Custom {
            query: CapyUiEvent::NavigatorReady { generation: gen_b, ready: true },
            viewport: vp, scale: 1.0, now_ns: 1_040_000_000,
        });
        assert!(!stale_outcome.dirty.rebuild, "stale generation B NavigatorReady must be ignored on C");
        let built_c_waiting = app.build_scene(vp, 1.0, 1_048_000_000);
        let rect_handoff_c = tex_rect(&built_c_waiting, handoff_a.texture_id)
            .expect("rapid A -> B -> C must still hold A's handoff bounds");
        assert!((rect_handoff_c.width / rect_handoff_c.height - 2.0).abs() < 0.08, "C must still hold A's 2:1 aspect: {rect_handoff_c:?}");
        let rect_c_live = tex_rect(&built_c_waiting, navigator_live_texture_id(gen_c)).expect("waiting C prepares C's live bounds");
        assert!((rect_c_live.width / rect_c_live.height - 1.0).abs() < 0.08, "C live rect must be 1:1: {rect_c_live:?}");

        let ready_c = app.notify(AppEvent::Custom {
            query: CapyUiEvent::NavigatorReady { generation: gen_c, ready: true },
            viewport: vp, scale: 1.0, now_ns: 1_120_000_000,
        });
        assert!(ready_c.dirty.rebuild, "matching generation C NavigatorReady must clear handoff bounds");
        let built_c_ready = app.build_scene(vp, 1.0, 1_120_000_000);
        let rect_c_settled = tex_rect(&built_c_ready, navigator_live_texture_id(gen_c)).expect("settled C draws live Navigator");
        assert_eq!(tex_rect(&built_c_ready, navigator_stand_in_texture_id(gen_c)), Some(rect_c_settled));
        assert_eq!(tex_rect(&built_c_ready, handoff_a.texture_id), None);
    }

    #[test]
    fn hidden_navigator_reopened_after_tab_switch_settles_shows_incoming_document_not_stale_stand_in() {
        use ctk_runtime::platform::HostTextureSource;
        use layer_canvas_host::render_thread::{NavigatorSlot, PublishedNavigator};
        use layer_ui_kit::components::charts::{
            navigator_live_texture_id, navigator_stand_in_texture_id,
        };

        ctk::with_shared_measurer(|m| m.fonts().wait_until_ready());
        let rasterizer = layer_render_wgpu::WgpuRasterizer::new_native_headless(Default::default())
            .expect("physical GPU required");
        let make_tex = |label: &str, w: u32, h: u32| {
            rasterizer.device().create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
        };
        let tex_a = make_tex("hidden-nav-a", 160, 80);
        let tex_b = make_tex("hidden-nav-b", 80, 160);

        let slot_a: NavigatorSlot = Arc::new(Mutex::new(None));
        let host_textures = SharedHostTextures::new(slot_a.clone());
        let gen_a = host_textures.set_navigator_demand(true);
        *slot_a.lock().unwrap() = Some(PublishedNavigator {
            generation: gen_a, texture: tex_a.clone(), revision: 1, document_extent: [1600, 800],
        });
        assert!(host_textures.latest().iter().any(|t| t.texture == tex_a));

        let vp = [1440.0, 900.0];
        let (mut session, mut snap_a, _) = measured_preset(vp, Platform::Gtk, layer_ui::WorkspacePreset::Illustrator, 1.0);
        let group = session.state().workspace.layout.panel_group(layer_ui::Panel::Navigator).unwrap();
        let _ = session.dispatch(UiAction::SelectPanelTab { group, panel: layer_ui::Panel::Navigator }).unwrap();
        let change = layer_ui::UiChange { revision: session.state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
        snap_a = snap_a.publish_session(&mut session, change, 2);
        snap_a.launch = layer_ui::LaunchView::SETTLED;
        snap_a.navigator_generation = gen_a;
        let tabs_for = |active: usize| {
            vec![
                layer_ui::DocumentTab { id: "1".into(), title: "Wide".into(), width: 1600, height: 800, active: active == 0, modified: false, location: String::new() },
                layer_ui::DocumentTab { id: "2".into(), title: "Tall".into(), width: 800, height: 1600, active: active == 1, modified: false, location: String::new() },
            ]
        };
        Arc::make_mut(&mut snap_a.document).tabs = tabs_for(0);

        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let set_nav = |built: &BuiltAppScene<CapyAction>| {
            built.actions.iter().find_map(|CapyAction(m)| match m {
                OwnerMsg::SetNavigator(spec) => Some(*spec),
                _ => None,
            })
        };
        let tex_rect = |built: &BuiltAppScene<CapyAction>, target: u64| {
            built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                ctk_scene::DrawCmd::Image { rect, texture_id, .. } if *texture_id == target => Some(*rect),
                _ => None,
            })
        };

        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap_a.clone()), now_ns: 1_000_000_000 });
        let _ = app.notify(AppEvent::Custom {
            query: CapyUiEvent::NavigatorReady { generation: gen_a, ready: true },
            viewport: vp, scale: 1.0, now_ns: 1_000_000_000,
        });
        let built_a = app.build_scene(vp, 1.0, 1_000_000_000);
        assert!(set_nav(&built_a).flatten().is_some());

        let other_panel = app.host.resolved_layout().unwrap().groups.iter()
            .find(|g| g.id == group)
            .and_then(|g| g.panels.iter().copied().find(|&p| p != layer_ui::Panel::Navigator))
            .expect("peer panel in Navigator group");
        let _ = session.dispatch(UiAction::SelectPanelTab { group, panel: other_panel }).unwrap();
        let change = layer_ui::UiChange { revision: session.state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
        let mut snap_a_hidden = snap_a.publish_session(&mut session, change, 3);
        Arc::make_mut(&mut snap_a_hidden.document).tabs = tabs_for(0);
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap_a_hidden.clone()), now_ns: 1_016_000_000 });
        let built_hidden = app.build_scene(vp, 1.0, 1_016_000_000);
        assert_eq!(set_nav(&built_hidden), Some(None), "hiding Navigator must emit SetNavigator(None)");

        let gen_hidden = host_textures.set_navigator_demand(false);
        assert!(host_textures.latest().is_empty(), "SetNavigator(None) must clear both cached Navigator images");
        let _ = app.notify(AppEvent::Custom {
            query: CapyUiEvent::NavigatorReady { generation: gen_hidden, ready: false },
            viewport: vp, scale: 1.0, now_ns: 1_020_000_000,
        });

        let slot_b: NavigatorSlot = Arc::new(Mutex::new(None));
        let (gen_b, retained_b) = host_textures.replace_navigator(slot_b.clone(), true);
        assert!(!retained_b, "tab switch while Navigator is hidden must not promote A's stand-in to handoff");
        assert!(host_textures.latest().is_empty(), "no stale A texture may be registered after hidden switch to B");

        let mut snap_b_hidden = snap_a_hidden.clone();
        snap_b_hidden.revision += 1;
        snap_b_hidden.navigator_generation = gen_b;
        Arc::make_mut(&mut snap_b_hidden.document).tabs = tabs_for(1);
        let _ = app.notify(AppEvent::Custom {
            query: CapyUiEvent::NavigatorReady { generation: gen_b, ready: false },
            viewport: vp, scale: 1.0, now_ns: 1_030_000_000,
        });
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap_b_hidden.clone()), now_ns: 1_032_000_000 });
        let _ = app.build_scene(vp, 1.0, 1_032_000_000);

        let _ = session.dispatch(UiAction::SelectPanelTab { group, panel: layer_ui::Panel::Navigator }).unwrap();
        let change = layer_ui::UiChange { revision: session.state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
        let mut snap_b_reopened = snap_b_hidden.publish_session(&mut session, change, 4);
        snap_b_reopened.navigator_generation = gen_b;
        Arc::make_mut(&mut snap_b_reopened.document).tabs = tabs_for(1);
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap_b_reopened), now_ns: 1_200_000_000 });
        let built_b_reopened = app.build_scene(vp, 1.0, 1_200_000_000);
        let spec_b = set_nav(&built_b_reopened).flatten().expect("reopening Navigator on B must request B's overview");
        assert!(spec_b.extent[1] > spec_b.extent[0], "reopened Navigator on B must request B's portrait extent");
        let rect_b_live = tex_rect(&built_b_reopened, navigator_live_texture_id(gen_b)).expect("reopened B draws live slot at B bounds");
        let rect_b_stand_in = tex_rect(&built_b_reopened, navigator_stand_in_texture_id(gen_b)).expect("reopened B draws stand-in slot at B bounds");
        assert_eq!(rect_b_stand_in, rect_b_live);
        assert_eq!(tex_rect(&built_b_reopened, navigator_stand_in_texture_id(gen_a)), None, "reopened Navigator after B settles must not hold A's handoff");
        assert!(host_textures.latest().iter().all(|t| t.texture != tex_a), "reopened Navigator must never expose A's stand-in");

        assert_eq!(host_textures.set_navigator_demand(true), gen_b);
        *slot_b.lock().unwrap() = Some(PublishedNavigator {
            generation: gen_b, texture: tex_b.clone(), revision: 1, document_extent: [800, 1600],
        });
        let settled_b = host_textures.latest();
        assert!(settled_b.iter().any(|t| t.id == navigator_live_texture_id(gen_b) && t.texture == tex_b));
        assert!(settled_b.iter().any(|t| t.id == navigator_stand_in_texture_id(gen_b) && t.texture == tex_b));
        assert!(settled_b.iter().all(|t| t.texture != tex_a));
    }

    #[test]
    fn navigator_reset_racing_publication_never_reinstalls_stale_clone() {
        use ctk_runtime::platform::HostTextureSource;
        use layer_canvas_host::render_thread::{NavigatorSlot, PublishedNavigator};

        let rasterizer = layer_render_wgpu::WgpuRasterizer::new_native_headless(Default::default())
            .expect("physical GPU required");
        let tex_a = rasterizer.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("race-nav-a"),
            size: wgpu::Extent3d { width: 64, height: 64, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });

        let slot: NavigatorSlot = Arc::new(Mutex::new(None));
        let host_textures = Arc::new(SharedHostTextures::new(slot.clone()));
        let gen1 = host_textures.set_navigator_demand(true);
        *slot.lock().unwrap() = Some(PublishedNavigator {
            generation: gen1, texture: tex_a.clone(), revision: 1, document_extent: [64, 64],
        });
        assert_eq!(host_textures.latest().len(), 2);

        let gen2 = host_textures.reset_navigator(true);
        assert!(gen2 > gen1);
        *slot.lock().unwrap() = Some(PublishedNavigator {
            generation: gen1, texture: tex_a.clone(), revision: 2, document_extent: [64, 64],
        });
        assert!(
            host_textures.latest().is_empty(),
            "a stale-generation write completing after reset must never reinstall the previous Navigator image"
        );
        assert_eq!(host_textures.published_navigator_revision(), None);

        let rounds = 256usize;
        let barrier = Arc::new(std::sync::Barrier::new(2));
        for round in 0..rounds {
            let round_slot: NavigatorSlot = Arc::new(Mutex::new(None));
            let (gen_round, _) = host_textures.replace_navigator(round_slot.clone(), false);
            host_textures.set_navigator_demand(true);
            *round_slot.lock().unwrap() = Some(PublishedNavigator {
                generation: gen_round,
                texture: tex_a.clone(),
                revision: round as u64 + 1,
                document_extent: [64, 64],
            });
            let reader_textures = Arc::clone(&host_textures);
            let reader_barrier = Arc::clone(&barrier);
            let reader = std::thread::spawn(move || {
                reader_barrier.wait();
                let _ = reader_textures.latest();
            });
            barrier.wait();
            if round % 2 == 0 {
                let _ = host_textures.reset_navigator(true);
            } else {
                let empty_slot: NavigatorSlot = Arc::new(Mutex::new(None));
                let _ = host_textures.replace_navigator(empty_slot, false);
            }
            reader.join().unwrap();
            assert!(
                host_textures.latest().is_empty(),
                "round {round}: concurrent latest() racing reset/replacement must never leave a stale clone installed"
            );
        }
    }

    #[test]
    fn navigator_revision_poll_does_not_commit_unseen_image_across_skipped_generation() {
        use ctk_runtime::platform::HostTextureSource;
        use layer_canvas_host::render_thread::{NavigatorSlot, PublishedNavigator};
        use layer_ui::NavigatorHandoff;
        use layer_ui_kit::components::charts::{
            navigator_live_texture_id, navigator_stand_in_texture_id,
        };

        let rasterizer = layer_render_wgpu::WgpuRasterizer::new_native_headless(Default::default())
            .expect("physical GPU required");
        let make_tex = |label: &str, w: u32, h: u32| {
            rasterizer.device().create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
        };
        let tex_a = make_tex("skip-a", 160, 80);
        let tex_b = make_tex("skip-b", 80, 160);

        let slot_a: NavigatorSlot = Arc::new(Mutex::new(None));
        let host_textures = Arc::new(SharedHostTextures::new(slot_a.clone()));
        let gen_a = host_textures.set_navigator_demand(true);
        *slot_a.lock().unwrap() = Some(PublishedNavigator {
            generation: gen_a, texture: tex_a.clone(), revision: 1, document_extent: [1600, 800],
        });
        assert!(host_textures.latest().iter().any(|t| t.texture == tex_a));

        let handoff_a = NavigatorHandoff {
            texture_id: navigator_stand_in_texture_id(gen_a),
            document_size: [1600, 800],
        };
        let slot_b: NavigatorSlot = Arc::new(Mutex::new(None));
        let (gen_b, retained_b) = host_textures.replace_navigator(slot_b.clone(), true);
        assert!(retained_b);
        *slot_b.lock().unwrap() = Some(PublishedNavigator {
            generation: gen_b, texture: tex_b, revision: 1, document_extent: [800, 1600],
        });
        assert_eq!(host_textures.published_navigator_revision(), Some((gen_b, 1)));
        let pending_b_revs = host_textures.revisions();
        assert_eq!(
            pending_b_revs,
            vec![
                (navigator_live_texture_id(gen_b), 2),
                (navigator_stand_in_texture_id(gen_b), 2),
            ],
            "read-only revisions() must report B's pending revisions so ui_settled waits for compositor sync"
        );
        assert_eq!(
            host_textures.navigator_snapshot_state(),
            (gen_b, Some(handoff_a)),
            "polling revision and revisions() must remain read-only and keep A's retained handoff before compositor samples B"
        );

        let slot_c: NavigatorSlot = Arc::new(Mutex::new(None));
        let (gen_c, retained_c) = host_textures.replace_navigator(slot_c, true);
        assert!(retained_c);
        assert_eq!(
            host_textures.navigator_snapshot_state(),
            (gen_c, Some(handoff_a)),
            "switching to C before compositor samples B must preserve A's texture ID and document size"
        );
        let during_c = host_textures.latest();
        assert_eq!(during_c.len(), 1);
        assert_eq!(during_c[0].id, handoff_a.texture_id);
        assert_eq!(
            during_c[0].texture,
            tex_a,
            "switching to C before compositor samples B must preserve A instead of promoting unseen B"
        );
        assert_eq!(host_textures.revisions(), vec![(handoff_a.texture_id, during_c[0].revision)]);
    }

    #[test]
    fn navigator_batched_b_ready_with_c_snapshot_keeps_b_aspect_and_invalidates_phone_drawer() {
        use ctk_runtime::platform::HostTextureSource;
        use layer_canvas_host::render_thread::{NavigatorSlot, PublishedNavigator};
        use layer_ui::{NavigatorHandoff, Panel, PhoneAction, WorkspacePreset};
        use layer_ui_kit::components::charts::{
            navigator_live_texture_id, navigator_stand_in_texture_id,
        };

        ctk::with_shared_measurer(|m| m.fonts().wait_until_ready());
        let rasterizer = layer_render_wgpu::WgpuRasterizer::new_native_headless(Default::default())
            .expect("physical GPU required");
        let make_tex = |label: &str, w: u32, h: u32| {
            rasterizer.device().create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
        };
        let tex_a = make_tex("batch-a", 160, 80);
        let tex_b = make_tex("batch-b", 80, 160);

        let slot_a: NavigatorSlot = Arc::new(Mutex::new(None));
        let host_textures = SharedHostTextures::new(slot_a.clone());
        let gen_a = host_textures.set_navigator_demand(true);
        *slot_a.lock().unwrap() = Some(PublishedNavigator {
            generation: gen_a, texture: tex_a, revision: 1, document_extent: [1600, 800],
        });
        let _ = host_textures.latest();

        let slot_b: NavigatorSlot = Arc::new(Mutex::new(None));
        let (gen_b, retained_b) = host_textures.replace_navigator(slot_b.clone(), true);
        assert!(retained_b);
        let handoff_a = host_textures.navigator_snapshot_state().1.expect("A retained for B");
        assert_eq!(handoff_a, NavigatorHandoff {
            texture_id: navigator_stand_in_texture_id(gen_a),
            document_size: [1600, 800],
        });
        *slot_b.lock().unwrap() = Some(PublishedNavigator {
            generation: gen_b, texture: tex_b.clone(), revision: 1, document_extent: [800, 1600],
        });
        let _ = host_textures.latest();

        let slot_c: NavigatorSlot = Arc::new(Mutex::new(None));
        let (gen_c, retained_c) = host_textures.replace_navigator(slot_c, true);
        assert!(retained_c);
        let handoff_b = NavigatorHandoff {
            texture_id: navigator_stand_in_texture_id(gen_b),
            document_size: [800, 1600],
        };
        assert_eq!(host_textures.navigator_snapshot_state(), (gen_c, Some(handoff_b)));
        let c_bindings = host_textures.latest();
        assert_eq!(c_bindings.len(), 1);
        assert_eq!(c_bindings[0].id, handoff_b.texture_id);
        assert_eq!(c_bindings[0].texture, tex_b);

        let vp = [1440.0, 900.0];
        let (mut session, mut snap_a, _) = measured_preset(vp, Platform::Gtk, WorkspacePreset::Illustrator, 1.0);
        let group = session.state().workspace.layout.panel_group(Panel::Navigator).unwrap();
        let _ = session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Navigator }).unwrap();
        let change = layer_ui::UiChange { revision: session.state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
        snap_a = snap_a.publish_session(&mut session, change, 2);
        snap_a.launch = layer_ui::LaunchView::SETTLED;
        snap_a.navigator_generation = gen_a;
        snap_a.navigator_handoff = None;
        let tabs_for = |active: usize| {
            vec![
                layer_ui::DocumentTab { id: "1".into(), title: "Wide".into(), width: 1600, height: 800, active: active == 0, modified: false, location: String::new() },
                layer_ui::DocumentTab { id: "2".into(), title: "Tall".into(), width: 800, height: 1600, active: active == 1, modified: false, location: String::new() },
                layer_ui::DocumentTab { id: "3".into(), title: "Square".into(), width: 800, height: 800, active: active == 2, modified: false, location: String::new() },
            ]
        };
        Arc::make_mut(&mut snap_a.document).tabs = tabs_for(0);
        let mut snap_b = snap_a.clone();
        snap_b.revision += 1;
        snap_b.navigator_generation = gen_b;
        snap_b.navigator_handoff = Some(handoff_a);
        Arc::make_mut(&mut snap_b.document).tabs = tabs_for(1);
        let mut snap_c = snap_b.clone();
        snap_c.revision += 1;
        (snap_c.navigator_generation, snap_c.navigator_handoff) = host_textures.navigator_snapshot_state();
        Arc::make_mut(&mut snap_c.document).tabs = tabs_for(2);

        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let tex_rect = |built: &BuiltAppScene<CapyAction>, target: u64| {
            built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                ctk_scene::DrawCmd::Image { rect, texture_id, .. } if *texture_id == target => Some(*rect),
                _ => None,
            })
        };
        let resolved_nav_draws = |built: &BuiltAppScene<CapyAction>, bindings: &[ctk_runtime::platform::HostTexture]| {
            built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
                ctk_scene::DrawCmd::Image { rect, texture_id, .. } => bindings
                    .iter()
                    .find(|binding| binding.id == *texture_id)
                    .map(|binding| (*rect, binding.texture.clone())),
                _ => None,
            }).collect::<Vec<_>>()
        };

        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap_a), now_ns: 1_000_000_000 });
        let _ = app.notify(AppEvent::Custom {
            query: CapyUiEvent::NavigatorReady { generation: gen_a, ready: true },
            viewport: vp, scale: 1.0, now_ns: 1_000_000_000,
        });
        let _ = app.build_scene(vp, 1.0, 1_000_000_000);
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap_b), now_ns: 1_016_000_000 });
        let built_b = app.build_scene(vp, 1.0, 1_016_000_000);
        let rect_b_handoff = tex_rect(&built_b, handoff_a.texture_id).expect("B draws A handoff");
        assert!((rect_b_handoff.width / rect_b_handoff.height - 2.0).abs() < 0.08);

        let outgoing_draws = resolved_nav_draws(&built_b, &c_bindings);
        assert!(!outgoing_draws.is_empty(), "C's outgoing capture of B's last scene must draw portrait B");
        for (rect, texture) in &outgoing_draws {
            assert_eq!(*texture, tex_b, "outgoing capture must bind portrait B");
            assert!(
                (rect.width / rect.height - 0.5).abs() < 0.08,
                "outgoing capture of B's last scene against C's bindings must draw B at B's 1:2 portrait rect, not A's 2:1: {rect:?}"
            );
        }

        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap_c), now_ns: 1_032_000_000 });
        let stale_b_ready = app.notify(AppEvent::Custom {
            query: CapyUiEvent::NavigatorReady { generation: gen_b, ready: true },
            viewport: vp, scale: 1.0, now_ns: 1_032_000_000,
        });
        assert!(!stale_b_ready.dirty.rebuild);
        let built_c_waiting = app.build_scene(vp, 1.0, 1_032_000_000);
        let incoming_draws = resolved_nav_draws(&built_c_waiting, &c_bindings);
        assert!(!incoming_draws.is_empty(), "C waiting must draw portrait B");
        for (rect, texture) in &incoming_draws {
            assert_eq!(*texture, tex_b, "C waiting must bind portrait B");
            assert!(
                (rect.width / rect.height - 0.5).abs() < 0.08,
                "C waiting must draw B at B's 1:2 portrait rect: {rect:?}"
            );
        }

        let phone_vp = [390.0, 844.0];
        let (mut phone_session, mut phone_snap, mut phone_seq) = measured_preset(phone_vp, Platform::Android, WorkspacePreset::Painter, 1.0);
        let c = phone_session.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Navigator } }).unwrap();
        phone_seq += 1;
        phone_snap = phone_snap.publish_session(&mut phone_session, c, phone_seq);
        phone_snap.launch = layer_ui::LaunchView::SETTLED;
        phone_snap.navigator_generation = gen_c;
        phone_snap.navigator_handoff = Some(handoff_b);
        Arc::make_mut(&mut phone_snap.document).tabs = tabs_for(2);
        let (phone_owner, _phone_rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut phone_app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), phone_owner, Arc::new(CapyChrome::default()));
        let _ = phone_app.notify(AppEvent::Snapshot { snapshot: Arc::new(phone_snap), now_ns: 2_000_000_000 });
        let mut settled_phone = None;
        for step in 0..80u64 {
            let t = 2_000_000_000 + step * 16_000_000;
            let built = phone_app.build_scene(phone_vp, 1.0, t);
            if !built.animating {
                settled_phone = Some((built, t));
                break;
            }
        }
        let (phone_waiting, settled_t) = settled_phone.expect("phone Navigator drawer settles");
        let phone_handoff = tex_rect(&phone_waiting, handoff_b.texture_id)
            .expect("phone drawer waiting draws B handoff");
        assert!(
            (phone_handoff.width / phone_handoff.height - 0.5).abs() < 0.08,
            "phone drawer waiting must draw B's 1:2 portrait aspect: {phone_handoff:?}"
        );
        let phone_ready = phone_app.notify(AppEvent::Custom {
            query: CapyUiEvent::NavigatorReady { generation: gen_c, ready: true },
            viewport: phone_vp, scale: 1.0, now_ns: settled_t + 16_000_000,
        });
        assert!(phone_ready.dirty.rebuild);
        let phone_after = phone_app.build_scene(phone_vp, 1.0, settled_t + 16_000_000);
        assert!(tex_rect(&phone_after, navigator_live_texture_id(gen_c)).is_some());
        assert_eq!(
            tex_rect(&phone_after, handoff_b.texture_id),
            None,
            "clearing navigator_handoff must invalidate phone drawer cached inputs without a new snapshot revision"
        );
        let next_gen = gen_c + 1;
        let phone_next = phone_app.notify(AppEvent::Custom {
            query: CapyUiEvent::NavigatorReady { generation: next_gen, ready: true },
            viewport: phone_vp, scale: 1.0, now_ns: settled_t + 32_000_000,
        });
        assert!(phone_next.dirty.rebuild, "advancing navigator_generation without a snapshot must rebuild");
        let phone_after_gen = phone_app.build_scene(phone_vp, 1.0, settled_t + 32_000_000);
        assert!(
            tex_rect(&phone_after_gen, navigator_live_texture_id(next_gen)).is_some(),
            "phone drawer must update its live texture ID when navigator_generation advances"
        );
    }

    #[test]
    fn window_focus_emits_window_activated() {
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let outcome = app.handle_input(AppInput::WindowFocus { focused: true, now_ns: 1_000_000 });
        assert!(outcome.ops.iter().any(|op| matches!(op, OutcomeOp::Action(CapyAction(OwnerMsg::WindowActivated)))));
    }

    #[test]
    fn quick_menu_hold_tracks_opener_identity_and_pen_canvas_origin() {
        let vp = [1280.0, 800.0];
        let (mut session, mut snap, mut seq) = measured_preset(vp, Platform::Gtk, layer_ui::WorkspacePreset::initial(Platform::Gtk, false), 1.0);
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        snap.launch = layer_ui::LaunchView::SETTLED;
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 1_000_000 });
        let _ = app.build_scene(vp, 1.0, 2_000_000);

        let y_key = KeyPress { keysym: u32::from(b'y'), utf8: "y".into(), modifiers: ctk::KeyModifiers::default() };
        let q_key = KeyPress { keysym: u32::from(b'q'), utf8: "q".into(), modifiers: ctk::KeyModifiers::default() };
        let _ = app.handle_input(AppInput::PointerHover {
            pos: Some([640.0, 400.0]),
            source: Some(ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }),
            modifiers: ctk::KeyModifiers::default(),
            input_ns: 3_000_000,
            now_ns: 3_000_000,
        });
        let _ = app.handle_input(AppInput::Key {
            key: ctk::KeyEvent::Press { key: y_key.clone(), phase: ctk::KeyPhase::Down(None) },
            input_ns: 4_000_000,
            now_ns: 4_000_000,
        });
        let open_change = session.input(layer_ui::UiInput::Key {
            key: "y".into(),
            latin: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
            editing: false,
            divider: None,
        }).unwrap().change;
        seq += 1;
        snap = snap.publish_session(&mut session, open_change, seq);
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 5_000_000 });
        let _ = app.build_scene(vp, 1.0, 6_000_000);

        let _ = app.handle_input(AppInput::Key {
            key: ctk::KeyEvent::Press { key: q_key.clone(), phase: ctk::KeyPhase::Down(None) },
            input_ns: 7_000_000,
            now_ns: 7_000_000,
        });
        let _ = app.handle_input(AppInput::PointerHover {
            pos: Some([740.0, 460.0]),
            source: Some(ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }),
            modifiers: ctk::KeyModifiers::default(),
            input_ns: 8_000_000,
            now_ns: 8_000_000,
        });
        let q_up = app.handle_input(AppInput::Key {
            key: ctk::KeyEvent::End(ctk::KeyEnd::Released(q_key.keysym)),
            input_ns: 500_000_000,
            now_ns: 500_000_000,
        });
        assert!(q_up.ops.iter().any(|op| matches!(
            op,
            OutcomeOp::Action(CapyAction(OwnerMsg::DispatchAsync {
                action: UiAction::QuickMenu {
                    action: layer_ui::QuickMenuAction::ReleaseHold {
                        source: layer_ui::QuickMenuHoldSource::Key { key },
                        ..
                    }
                },
                ..
            })) if key == "q"
        )), "releasing Q names Q, never Y");
        let y_up = app.handle_input(AppInput::Key {
            key: ctk::KeyEvent::End(ctk::KeyEnd::Released(u32::from('Y'))),
            input_ns: 600_000_000,
            now_ns: 600_000_000,
        });
        assert!(y_up.ops.iter().any(|op| matches!(
            op,
            OutcomeOp::Action(CapyAction(OwnerMsg::DispatchAsync {
                action: UiAction::QuickMenu {
                    action: layer_ui::QuickMenuAction::ReleaseHold {
                        source: layer_ui::QuickMenuHoldSource::Key { key },
                        moved: true,
                        held_long: true,
                        ..
                    }
                },
                ..
            })) if key == "y"
        )), "Y press record survives intervening Q press/release");

        let pen_over_chrome = app.handle_input(AppInput::PenButton {
            button: content_input::PressButton::Secondary,
            pos: [12.0, 12.0],
            canceled: false,
            input_ns: 700_000_000,
            now_ns: 700_000_000,
        });
        assert!(pen_over_chrome.ops.iter().any(|op| matches!(
            op,
            OutcomeOp::Action(CapyAction(OwnerMsg::PenButton {
                held: Some(layer_ui::PenButton::Secondary),
                origin: None,
            }))
        )), "pen button over chrome sends origin=None for canvas center fallback");
        let pen_rel = app.handle_input(AppInput::PenButton {
            button: content_input::PressButton::Primary,
            pos: [740.0, 460.0],
            canceled: false,
            input_ns: 1_300_000_000,
            now_ns: 1_300_000_000,
        });
        assert!(pen_rel.ops.iter().any(|op| matches!(
            op,
            OutcomeOp::Action(CapyAction(OwnerMsg::DispatchAsync {
                action: UiAction::QuickMenu {
                    action: layer_ui::QuickMenuAction::ReleaseHold {
                        source: layer_ui::QuickMenuHoldSource::PenButton { button: layer_ui::PenButton::Secondary },
                        ..
                    }
                },
                ..
            }))
        )), "pen button release names PenButton::Secondary");
        let close_change = session.dispatch(UiAction::QuickMenu { action: layer_ui::QuickMenuAction::Close }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, close_change, seq);
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 1_350_000_000 });
        let _ = app.build_scene(vp, 1.0, 1_360_000_000);
        let pen_over_canvas = app.handle_input(AppInput::PenButton {
            button: content_input::PressButton::Secondary,
            pos: [640.0, 400.0],
            canceled: false,
            input_ns: 1_400_000_000,
            now_ns: 1_400_000_000,
        });
        assert!(pen_over_canvas.ops.iter().any(|op| matches!(
            op,
            OutcomeOp::Action(CapyAction(OwnerMsg::PenButton {
                held: Some(layer_ui::PenButton::Secondary),
                origin: Some([640.0, 400.0]),
            }))
        )), "pen button over canvas forwards logical position");
    }

    #[test]
    fn pen_button_short_press_keeps_quick_menu_open_after_release_during_canvas_stroke() {
        use content_input::{BatchMeta, ContactNormalizer, PressButton, Sample, SampleFlags, ToolKind};
        use ctk_runtime::router::{ContactInput, InputRouter, PenPhase, RouterAction, RouterInput};
        use ctk_runtime::state::{CompSender, SharedState, ShellUiSender, UiMsg, UiSender};
        use std::sync::mpsc;

        let vp = [1280.0, 800.0];
        let (session, mut snap, seq) = measured_preset(vp, Platform::Gtk, layer_ui::WorkspacePreset::initial(Platform::Gtk, false), 1.0);
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        snap.launch = layer_ui::LaunchView::SETTLED;
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 1_000_000 });
        let _ = app.build_scene(vp, 1.0, 2_000_000);

        let shared = Arc::new(SharedState::<UiSnapshot>::default());
        shared.ui.publish_presented_hits(1, ctk_scene::HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE).build());
        let (comp_tx, _comp_rx) = mpsc::channel();
        let (ui_tx, ui_rx) = mpsc::channel::<UiMsg<UiSnapshot, CapyUiEvent>>();
        let router = InputRouter::new(
            shared.runtime_core(),
            CompSender::new(comp_tx, Arc::new(TestNoopWaker)),
            ShellUiSender::from_ui_tx(UiSender::new(ui_tx, Arc::new(TestNoopWaker))),
        );
        struct Harness {
            vp: [f32; 2],
            session: layer_ui::UiSession<TestDummyRenderer>,
            snap: UiSnapshot,
            seq: u64,
            app: CapyCtkApp,
            router: InputRouter,
            ui_rx: mpsc::Receiver<UiMsg<UiSnapshot, CapyUiEvent>>,
            pen_device: Arc<content_input::InputDevice>,
            normalizer: ContactNormalizer,
            owner_pen_button: Option<layer_ui::PenButton>,
        }

        impl Harness {
            fn sync_owner_pen(&mut self, held: Option<layer_ui::PenButton>, origin: Option<[f32; 2]>, now_ns: u64) {
                if held == self.owner_pen_button {
                    return;
                }
                if let Some(prev) = std::mem::replace(&mut self.owner_pen_button, held) {
                    let change = self.session.input(layer_ui::UiInput::PenButton { button: prev, pressed: false }).unwrap().change;
                    self.seq += 1;
                    self.snap = self.snap.publish_session(&mut self.session, change, self.seq);
                }
                if let Some(next) = held {
                    self.session.set_quick_menu_canvas_pointer(origin);
                    let change = self.session.input(layer_ui::UiInput::PenButton { button: next, pressed: true }).unwrap().change;
                    self.seq += 1;
                    self.snap = self.snap.publish_session(&mut self.session, change, self.seq);
                }
                let _ = self.app.notify(AppEvent::Snapshot { snapshot: Arc::new(self.snap.clone()), now_ns });
                let _ = self.app.build_scene(self.vp, 1.0, now_ns);
            }

            fn step(&mut self, phase: PenPhase, pos: [f32; 2], button: PressButton, t_ns: u64) {
                let sample = Sample { position: pos, pressure: if phase == PenPhase::Hover { 0.0 } else { 0.5 }, tilt: [0.0; 2], twist: 0.0, distance: 0.0, time_ns: t_ns, phase, estimate: None };
                let meta = BatchMeta::new(Arc::clone(&self.pen_device), 7, ToolKind::Pen, SampleFlags::NONE, t_ns).with_button(button);
                let batch = self.normalizer.normalize_real(meta, &[sample]).pop().unwrap();
                let mut content_batch = None;
                self.router.handle(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: ctk::KeyModifiers::default(), press_grant: None }), |action| {
                    if let RouterAction::ContentContact { batch, .. } = action {
                        content_batch = Some(batch);
                    }
                });
                if let Some(batch) = content_batch {
                    let origin = batch.samples().first().map(|s| s.position);
                    self.sync_owner_pen(press_button_to_pen(batch.button()), origin, t_ns);
                }
                let msgs: Vec<_> = self.ui_rx.try_iter().collect();
                for msg in msgs {
                    if let UiMsg::PenButton { button, position_logical, canceled, input_ns } = msg {
                        let out = self.app.handle_input(AppInput::PenButton { button, pos: position_logical, canceled, input_ns, now_ns: t_ns });
                        for op in out.ops {
                            match op {
                                OutcomeOp::Action(CapyAction(OwnerMsg::PenButton { held, origin })) => {
                                    self.sync_owner_pen(held, origin, t_ns);
                                }
                                OutcomeOp::Action(CapyAction(OwnerMsg::DispatchAsync { action, surface, .. })) => {
                                    let change = self.session.dispatch_user_action_from_surface(action, 0, surface).unwrap();
                                    self.seq += 1;
                                    self.snap = self.snap.publish_session(&mut self.session, change, self.seq);
                                    let _ = self.app.notify(AppEvent::Snapshot { snapshot: Arc::new(self.snap.clone()), now_ns: t_ns });
                                    let _ = self.app.build_scene(self.vp, 1.0, t_ns);
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        }

        let mut h = Harness {
            vp,
            session,
            snap,
            seq,
            app,
            router,
            ui_rx,
            pen_device: Arc::new(test_pen_device(7, 0, 0, "Pen", 0, 0)),
            normalizer: ContactNormalizer::new(),
            owner_pen_button: None,
        };

        h.step(PenPhase::Hover, [640.0, 400.0], PressButton::Secondary, 10_000_000);
        assert!(h.session.state().customization.quick_menu.is_some());
        let close = h.session.dispatch(UiAction::QuickMenu { action: layer_ui::QuickMenuAction::Close }).unwrap();
        h.seq += 1;
        h.snap = h.snap.publish_session(&mut h.session, close, h.seq);
        let _ = h.app.notify(AppEvent::Snapshot { snapshot: Arc::new(h.snap.clone()), now_ns: 15_000_000 });
        let _ = h.app.build_scene(vp, 1.0, 15_000_000);

        h.step(PenPhase::Down, [640.0, 400.0], PressButton::Secondary, 20_000_000);
        h.step(PenPhase::Move, [680.0, 400.0], PressButton::Primary, 500_000_000);
        h.step(PenPhase::Up, [680.0, 400.0], PressButton::Primary, 550_000_000);
        h.step(PenPhase::Hover, [680.0, 400.0], PressButton::Primary, 600_000_000);
        assert!(h.session.state().customization.quick_menu.is_none());

        h.step(PenPhase::Hover, [680.0, 400.0], PressButton::Secondary, 1_200_000_000);
        assert!(h.session.state().customization.quick_menu.is_some(), "short press opens the quick menu");
        h.step(PenPhase::Hover, [680.0, 400.0], PressButton::Primary, 1_250_000_000);
        assert!(h.session.state().customization.quick_menu.is_some(), "short press after a canvas-stroke release keeps the quick menu open");
    }

    #[test]
    fn ui_loop_lower_bound_allows_keyboard_and_resize_while_fencing_turns() {
        use ctk_runtime::platform::ShellHandle;
        use ctk_runtime::state::{CompMsg, CompSender, Delivery, DisplayRotation, SharedState, ShellCmd, ShellLayout, SurfaceConfigure, SurfaceSize, UiMsg};
        use ctk_runtime::ui::start_ui_loop;
        use layer_ui::{Platform, UiSnapshot, WorkspacePreset};
        use std::time::Duration;

        struct NoopShell;
        impl ShellHandle for NoopShell { fn send(&self, _: ShellCmd) {} fn stop(&self) {} }

        let (mut session, mut snap, _) = measured_preset([400.0, 800.0], Platform::Android, WorkspacePreset::Painter, 1.0);
        snap.geometry_epoch = 1;
        let shared = Arc::new(SharedState::<UiSnapshot>::default());
        let mut layout = ShellLayout { geometry_epoch: 1, turned_at: 0, display_id: 1, rotation: Some(DisplayRotation::R0), size: SurfaceSize::Logical([400, 800]), configured: true, ..ShellLayout::default() };
        shared.shell.layout.store(Arc::new(layout.clone()));
        let (ui_slot, ui_tx, ui_rx) = crate::capy_app::test_ui_channel();
        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let (action_tx, _action_rx) = mpsc::channel();
        let (owner, _owner_rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let handle = start_ui_loop(
            ui_slot, app, Arc::clone(&shared), ui_tx.clone(), ui_rx,
            CompSender::new(raw_comp_tx, Arc::new(TestNoopWaker)),
            Box::new(|_, _, _| Box::new(TestNoopA11y)),
            Arc::new(TestActionSink(action_tx)),
            Arc::new(NoopShell),
            Arc::new(ctk_runtime::services::UnsupportedServices::default()),
        ).unwrap();
        let sync = || {
            let (tx, rx) = mpsc::channel();
            ui_tx.send(UiMsg::App(CapyUiEvent::Sync(tx), Delivery::AfterRender)).unwrap();
            rx.recv_timeout(Duration::from_secs(3)).unwrap();
        };
        let scene_gens = |rx: &mpsc::Receiver<CompMsg>| -> Vec<u64> {
            rx.try_iter().filter_map(|m| match m { CompMsg::Scene { frame, .. } => Some(frame.configure_generation), _ => None }).collect()
        };
        let mut snap_for = |prev: &UiSnapshot, size: [u32; 2], epoch: u64| {
            session.set_viewport(size.map(|v| v as f32), size).unwrap();
            let mut next = prev.clone().publish_session(&mut session, layer_ui::UiChange { regions: layer_ui::regions::CAMERA, ..Default::default() }, epoch);
            next.geometry_epoch = epoch;
            next
        };

        ui_tx.send(UiMsg::Viewport(SurfaceConfigure::from_layout(&layout, 1, false, 0))).unwrap();
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        sync();
        assert_eq!(scene_gens(&comp_rx).last(), Some(&1));

        for step in 1u64..=10 {
            layout.geometry_epoch = 1 + step;
            layout.insets.keyboard.bottom = (step * 24) as f32;
            shared.shell.layout.store(Arc::new(layout.clone()));
            ui_tx.send(UiMsg::Viewport(SurfaceConfigure::from_layout(&layout, (1 + step) as u32, false, step * 10))).unwrap();
            sync();
            assert_eq!(scene_gens(&comp_rx), [1 + step], "owner blocked at epoch 1: keyboard step {step} must build immediately");
        }
        layout.geometry_epoch = 12;
        layout.size = SurfaceSize::Logical([460, 800]);
        shared.shell.layout.store(Arc::new(layout.clone()));
        ui_tx.send(UiMsg::Viewport(SurfaceConfigure::from_layout(&layout, 12, false, 120))).unwrap();
        sync();
        assert_eq!(scene_gens(&comp_rx), [12], "owner blocked at epoch 1: plain resize must build immediately");

        layout.geometry_epoch = 13;
        layout.turned_at = 13;
        layout.rotation = Some(DisplayRotation::R180);
        shared.shell.layout.store(Arc::new(layout.clone()));
        ui_tx.send(UiMsg::Viewport(SurfaceConfigure::from_layout(&layout, 13, false, 130))).unwrap();
        sync();
        assert!(scene_gens(&comp_rx).is_empty(), "180 turn at same extent with late owner must wait");
        let mut epoch0_snap = snap.clone();
        epoch0_snap.geometry_epoch = 0;
        ui_tx.send(UiMsg::Snapshot(Arc::new(epoch0_snap))).unwrap();
        sync();
        assert!(scene_gens(&comp_rx).is_empty(), "epoch-0 snapshot must never bypass turned_at after a turn");
        let snap13 = snap_for(&snap, [460, 800], 13);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap13.clone()))).unwrap();
        sync();
        assert_eq!(scene_gens(&comp_rx), [13], "matching Snapshot(13) unblocks build");

        layout.geometry_epoch = 14;
        layout.turned_at = 14;
        layout.rotation = Some(DisplayRotation::R90);
        layout.size = SurfaceSize::Logical([600, 600]);
        shared.shell.layout.store(Arc::new(layout.clone()));
        let snap14 = snap_for(&snap13, [600, 600], 14);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap14.clone()))).unwrap();
        sync();
        assert!(scene_gens(&comp_rx).is_empty(), "square turn with late viewport must not build on old viewport 13");
        ui_tx.send(UiMsg::Viewport(SurfaceConfigure::from_layout(&layout, 14, false, 140))).unwrap();
        sync();
        assert_eq!(scene_gens(&comp_rx), [14], "square turn builds once viewport reaches 14");

        let mut layout15 = layout.clone();
        layout15.geometry_epoch = 15;
        layout15.turned_at = 15;
        layout15.rotation = Some(DisplayRotation::R180);
        let mut layout16 = layout15.clone();
        layout16.geometry_epoch = 16;
        layout16.turned_at = 16;
        layout16.rotation = Some(DisplayRotation::R90);
        shared.shell.layout.store(Arc::new(layout16.clone()));
        let snap15 = snap_for(&snap14, [600, 600], 15);
        ui_tx.send(UiMsg::Viewport(SurfaceConfigure::from_layout(&layout15, 15, false, 150))).unwrap();
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap15.clone()))).unwrap();
        sync();
        assert!(scene_gens(&comp_rx).is_empty(), "A->B->A before acceptance must not build intermediate epoch 15 under live turned_at 16");
        ui_tx.send(UiMsg::Viewport(SurfaceConfigure::from_layout(&layout16, 16, false, 160))).unwrap();
        sync();
        assert!(scene_gens(&comp_rx).is_empty(), "A->B->A Viewport(16) alone with Snapshot(15) must wait");
        let snap16 = snap_for(&snap15, [600, 600], 16);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap16.clone()))).unwrap();
        sync();
        assert_eq!(scene_gens(&comp_rx), [16], "A->B->A builds once both sides reach 16");

        let mut layout17 = layout16.clone();
        layout17.geometry_epoch = 17;
        layout17.insets.keyboard.bottom = 180.0;
        shared.shell.layout.store(Arc::new(layout17.clone()));
        ui_tx.send(UiMsg::Viewport(SurfaceConfigure::from_layout(&layout17, 17, false, 170))).unwrap();
        sync();
        assert_eq!(scene_gens(&comp_rx), [17], "keyboard step after turn builds without owner");
        let mut layout18 = layout17;
        layout18.geometry_epoch = 18;
        layout18.turned_at = 18;
        layout18.rotation = Some(DisplayRotation::R0);
        shared.shell.layout.store(Arc::new(layout18.clone()));
        ui_tx.send(UiMsg::Viewport(SurfaceConfigure::from_layout(&layout18, 18, false, 180))).unwrap();
        sync();
        assert!(scene_gens(&comp_rx).is_empty(), "keyboard slide running into turn waits for owner");
        let snap18 = snap_for(&snap16, [600, 600], 18);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap18))).unwrap();
        sync();
        assert_eq!(scene_gens(&comp_rx), [18]);

        let _ = ui_tx.send(UiMsg::Shutdown);
        handle.join();
    }

    #[test]
    fn colored_swatches_refresh_on_second_ink_and_paint_untinted_in_both_themes() {
        use crate::brush_textures::{BrushTextureUploads, PreviewSource};
        use ctk_runtime::state::CompMsg;
        use layer_core::color::{RgbColor, RgbSpace};
        use layer_core::tip_masks::{PictureKind, TipPicture};
        use layer_core::{DefaultBrushPreset, PictureColor};
        use layer_ui::brush_pack::{PackBrush, PortableBrushRef};
        use layer_ui::{
            BrushArchiveKind, BrushArchiveManifest, BrushLibraryAction, ColorAction, ColorSlot,
            ImportPackFilePlan, SavedBrushTip, Theme, UiAction, UiChange,
        };
        use std::time::Duration;

        let (mut session, mut snap) = make_test_session_and_snap();
        let mut seq = 1u64;
        let publish = |session: &mut layer_ui::UiSession<TestDummyRenderer>, snap: &mut UiSnapshot, seq: &mut u64, change: UiChange| {
            *seq += 1;
            *snap = snap.publish_session(session, change, *seq);
        };

        let pic = TipPicture { kind: PictureKind::GrayAlpha, width: 8, height: 8, pixels: [128u8, 255].repeat(64) };
        let pic_id = pic.identity();
        let asset = layer_core::tip_masks::tip_asset_id(&pic_id);
        session.tip_picture_loaded(&pic_id, pic.kind, pic.width, pic.height, pic.pixels.clone().into()).unwrap();

        let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
        manifest.name = Some("Step5a".into());
        manifest.brushes.push(PackBrush {
            uid: layer_core::PortableId::random(),
            base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush),
            name: "TwoInkOwn".into(),
            set: None,
            settings: Default::default(),
            colors: Default::default(),
            curves: Default::default(),
            tip: Some(SavedBrushTip::Images {
                assets: vec![asset],
                order: layer_core::BrushTipOrder::Repeat,
                weights: Vec::new(),
                colors: vec![Some(PictureColor::SecondColor)],
                slot_ids: vec![Some("s0".into())],
            }),
            second_tip: None,
            texture: None,
            brush_type: None,
            options: None,
            meta: None,
        });
        manifest.brushes.push(PackBrush {
            uid: layer_core::PortableId::random(),
            base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush),
            name: "PlainOwn".into(),
            set: None,
            settings: Default::default(),
            colors: Default::default(),
            curves: Default::default(),
            tip: Some(SavedBrushTip::Round),
            second_tip: None,
            texture: None,
            brush_type: None,
            options: None,
            meta: None,
        });
        let pack = manifest.into_pack().unwrap();
        let c = session.dispatch(UiAction::BrushLibrary {
            action: BrushLibraryAction::CommitImportPack {
                files: vec![ImportPackFilePlan { source_name: "step5a.capybrushes".into(), pack, notes: Vec::new() }],
                skipped: Vec::new(),
            },
        }).unwrap();
        publish(&mut session, &mut snap, &mut seq, c);
        let c = session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Brush }).unwrap();
        publish(&mut session, &mut snap, &mut seq, c);
        fn brushes_view(snap: &UiSnapshot) -> &layer_ui::ToolSetView {
            snap.brush.tool_panels.view(layer_ui::Panel::Brushes, &snap.brush.tool_set)
        }
        let group_action = brushes_view(&snap).groups.iter()
            .find(|g| g.label.as_ref() == "Step5a")
            .expect("imported set in Brushes panel")
            .action.clone();
        let c = session.dispatch(group_action).unwrap();
        publish(&mut session, &mut snap, &mut seq, c);

        let own = brushes_view(&snap).subtools.iter()
            .find_map(|item| (item.label.as_ref() == "TwoInkOwn").then_some(item.preview).flatten())
            .expect("imported colored own brush visible in Brushes panel");
        let plain = brushes_view(&snap).subtools.iter()
            .find_map(|item| (item.label.as_ref() == "PlainOwn").then_some(item.preview).flatten())
            .expect("imported plain own brush visible in Brushes panel");
        assert!(own >= layer_ui::OWN_BRUSH_FIRST && plain >= layer_ui::OWN_BRUSH_FIRST);

        let (owner, owner_rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut uploads = BrushTextureUploads::new(crate::test_job_lane(), owner.clone());
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 0 });
        let requested = requested_swatches(app.build_scene([1400.0, 900.0], 1.0, 0));
        assert!(requested.contains(&own) && requested.contains(&plain), "both own brushes requested: {requested:?}");

        let red_rgba = [220u8, 20, 20, 255].repeat(8 * 4);
        uploads.queue_swatch(own, layer_ui::BrushStamp {
            request_id: 1, pending: false, width: 8, height: 4, extent: 1.0, view_scale: 1.0, rgba: true, alpha: red_rgba.clone(),
        });
        let OwnerMsg::BrushPixelsReady(ready) = owner_rx.recv_timeout(Duration::from_secs(2)).unwrap() else { panic!("swatch pixels") };
        let CompMsg::UploadTexture { key: key1, rgba, .. } = uploads.accept(ready).expect("upload") else { panic!("upload") };
        assert_eq!(rgba, red_rgba);
        assert_ne!(key1.sub_id & TEXTURE_UNTINTED_BIT, 0);
        assert_eq!(key1.revision, 1);

        let tex_own = TextureNamespace::BrushSwatch.texture_base() + 10;
        let tex_plain = TextureNamespace::BrushSwatch.texture_base() + 11;
        let _ = app.notify(AppEvent::TextureReady { key: key1, texture_id: tex_own });
        let _ = app.notify(AppEvent::TextureReady { key: brush_swatch_key(plain, 8, 4, 1, false), texture_id: tex_plain });
        assert_eq!(app.resident_brush_swatch_rev(own), Some(1));
        assert_eq!(app.resident_brush_swatch_rev(plain), Some(1));

        for theme in [Theme::Light, Theme::Dark] {
            let c = session.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
            publish(&mut session, &mut snap, &mut seq, c);
            let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: seq });
            let built = app.build_scene([1400.0, 900.0], 1.0, seq);
            let own_tint = built.scene.display_list.commands.iter().find_map(|c| match *c {
                ctk_scene::DrawCmd::Image { texture_id, tint, .. } if texture_id == tex_own => Some(tint),
                _ => None,
            }).expect("colored own swatch painted");
            let plain_tint = built.scene.display_list.commands.iter().find_map(|c| match *c {
                ctk_scene::DrawCmd::Image { texture_id, tint, .. } if texture_id == tex_plain => Some(tint),
                _ => None,
            }).expect("plain own swatch painted");
            assert_eq!(own_tint, ctk_scene::Color::WHITE.0, "{theme:?}: colored swatch stays untinted");
            assert_ne!(plain_tint, ctk_scene::Color::WHITE.0, "{theme:?}: plain A8 mask uses theme brush ink");
        }
        assert!(requested_swatches(app.build_scene([1400.0, 900.0], 1.0, seq + 1)).is_empty());

        let c = session.dispatch(UiAction::Color {
            action: ColorAction::SetSlot { slot: ColorSlot::Background, color: RgbColor::new(RgbSpace::Srgb, [0.1, 0.85, 0.2, 1.0]).unwrap() },
        }).unwrap();
        publish(&mut session, &mut snap, &mut seq, c);
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: seq + 2 });
        let refreshed = requested_swatches(app.build_scene([1400.0, 900.0], 1.0, seq + 2));
        assert!(refreshed.contains(&own), "resident colored swatch must refresh on second ink change");
        assert!(!refreshed.contains(&plain), "plain own swatch must not refresh on second ink change");

        let tex_fresh = TextureNamespace::BrushSwatch.texture_base() + 14;
        let _ = ctk::async_results::take_invalidation();
        let _ = app.notify(AppEvent::TextureReady {
            key: brush_swatch_key(own, 8, 4, 2, true),
            texture_id: tex_fresh,
        });
        assert!(ctk::async_results::take_invalidation(), "new picture replaces old one");
        assert_eq!(app.resident_brush_swatch_rev(own), Some(2));
        let built = app.build_scene([1400.0, 900.0], 1.0, seq + 3);
        let replaced = built.scene.display_list.commands.iter().find_map(|c| match *c {
            ctk_scene::DrawCmd::Image { texture_id, tint, .. } if texture_id == tex_fresh => Some(tint),
            _ => None,
        }).expect("replaced colored swatch painted");
        assert_eq!(replaced, ctk_scene::Color::WHITE.0);

        uploads.set_preview_token(PreviewSource::Toolbar, Some(42));
        uploads.queue_preview(PreviewSource::Toolbar, 42, layer_ui::BrushStamp {
            request_id: 9, pending: false, width: 8, height: 8, extent: 1.0, view_scale: 1.0, rgba: true, alpha: [220u8, 20, 20, 255].repeat(64),
        });
        let OwnerMsg::BrushPixelsReady(stamp_ready) = owner_rx.recv_timeout(Duration::from_secs(2)).unwrap() else { panic!("stamp pixels") };
        let CompMsg::UploadTexture { key: stamp_key, rgba: stamp_rgba, .. } = uploads.accept(stamp_ready).expect("stamp upload") else { panic!("stamp upload") };
        assert_ne!(stamp_key.revision & TEXTURE_UNTINTED_BIT, 0);
        assert_eq!(&stamp_rgba[..4], &[220, 20, 20, 255]);
        assert_eq!(((stamp_key.revision >> 32) & 0x7fff_ffff) as u32, 8);
        assert_eq!(stamp_key.revision as u32, 8);
    }
}
