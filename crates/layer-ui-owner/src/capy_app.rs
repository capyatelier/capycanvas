use crate::owner::OwnerSender;
use crate::owner_state::{FilterPreviewDemand, OwnerMsg, dark_theme_override_from_env};
use arc_swap::ArcSwap;
use ctk::{ImeCursorState, KeyPress, MouseButton, PointerEvent, PointerPhase, StillBackdropRect};
use ctk_render::UiRenderer;
use ctk_runtime::compositor::upload_rgba_texture;
use ctk_runtime::pacing::PresentationClock;
use ctk_runtime::platform::{BackdropFrame, BackdropSource, GpuBackendFactory, GpuContext};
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
use ctk_scene::{CursorIcon, Rect, SceneTransaction, ShapeKind};
use layer_canvas_host::frame_clock::FrameClock;
use layer_canvas_host::render_thread::PublishedBackdrop;
use layer_core::{Point, TiltAxes};
use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};
use layer_render_wgpu::BackdropRegion;
use layer_ui::{
    CommandId, ContactPhase, KeyChord, Localizer, PenDeviceInfo,
    Platform, PointerButton, Settings, UiAction, UiLanguage, UiSnapshot, shortcut_key,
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

pub fn brush_swatch_key(brush_id: u32, width: u32, height: u32, rev: u64) -> TextureKey {
    TextureKey {
        namespace: TextureNamespace::BrushSwatch.id(),
        id: u64::from(brush_id),
        sub_id: (u64::from(width) << 32) | u64::from(height),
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
        revision: (u64::from(stamp.width) << 32) | u64::from(stamp.height),
    }
}

pub fn brush_stamp_pool(pad: bool) -> TexturePoolSpec {
    let namespace = if pad { TextureNamespace::StrokePad } else { TextureNamespace::BrushStamp };
    TexturePoolSpec::Direct { texture_id: namespace.texture_base() }
}

pub fn layer_thumb_key(layer_id: u64, mask: bool, revision: u64) -> TextureKey {
    TextureKey {
        namespace: TextureNamespace::LayerThumb.id(),
        id: layer_id,
        sub_id: u64::from(mask),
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
    GalleryLiveTexture { key: u64, texture: Option<u64> },
    TransitionHeroPresented(Option<(u64, [f32; 4])>),
    TransitionHeroWhole(Option<u64>),
    TransitionHeroPending(bool),
    CanvasReady,
    SnapScreenSwitch,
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

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScaledStillBackdrops {
    pub scale: f32,
    pub rects: Vec<StillBackdropRect>,
    triangles: Vec<ctk_render::BackdropMask>,
}

impl ScaledStillBackdrops {
    fn from_scene(scale: f32, rects: Vec<StillBackdropRect>, scene: &SceneTransaction) -> Self {
        let triangles = scene.display_list.commands.iter().flat_map(|command| match command {
            ctk_scene::DrawCmd::GlassPath { origin, backdrop: Some(mesh), contrast, transform, effect, .. }
                if scene.effects.effective_opacity(*effect) > 0. =>
                    ctk_render::glass_path_triangles(scene, scale, *origin, *transform, mesh)
                        .map(|shape| ctk_render::BackdropMask { shape, contrast: *contrast }).collect::<Vec<_>>(),
            _ => Vec::new(),
        }).collect();
        Self { scale, rects, triangles }
    }

    fn to_masks(&self) -> Vec<ctk_render::BackdropMask> {
        let scale = self.scale.max(0.5);
        self.triangles.iter().copied().chain(self.rects.iter().map(|entry| {
            let px = entry.rect.scale(scale);
            ctk_render::BackdropMask {
                shape: ctk_render::BackdropMaskShape::Rounded {
                    bounds: [px.x, px.y, px.width, px.height], radii: entry.radii.scale(scale).0, circle: entry.shape == ShapeKind::Circle,
                },
                contrast: entry.contrast,
            }
        })).collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ChromePixels {
    pub backdrops: ScaledStillBackdrops,
    pub full_cache: bool,
    pub surround: [f32; 4],
    pub blur: layer_ui::BlurStyle,
}

impl ChromePixels {
    fn is_reposition(&self, next: &Self) -> bool {
        let same_size = |a: Rect, b: Rect| a.width == b.width && a.height == b.height;
        self.surround == next.surround && self.blur == next.blur && self.full_cache == next.full_cache
            && self.backdrops.triangles == next.backdrops.triangles
            && self.backdrops.scale == next.backdrops.scale && self.backdrops.rects.len() == next.backdrops.rects.len()
            && self.backdrops.rects.iter().zip(&next.backdrops.rects).all(|(a, b)| same_size(a.rect, b.rect) && a.radii == b.radii && a.contrast == b.contrast)
    }
}

#[derive(Default)]
pub(crate) struct ChromeRequest {
    pub revision: u64,
    pub pixels: Option<ChromePixels>,
    pub composed: Option<Arc<ctk_render::ChromeBackdrop>>,
}

#[derive(Default)]
struct ChromeRequests {
    latest: Arc<ChromeRequest>,
    pairable: Vec<Arc<ChromeRequest>>,
}

#[derive(Default)]
pub struct CapyChrome {
    requests: ArcSwap<ChromeRequests>,
    gate: std::sync::OnceLock<Arc<ctk_runtime::state::CanvasGeometryGate>>,
    composed: std::sync::OnceLock<Arc<ctk_render::ComposedChrome>>,
}

impl CapyChrome {
    fn latest(&self) -> Arc<ChromeRequest> { self.requests.load().latest.clone() }

    pub(crate) fn for_canvas(&self) -> Arc<ChromeRequest> {
        let requests = self.requests.load();
        self.gate.get().and_then(|gate| gate.canvas_chromes().into_iter().flatten().next())
            .and_then(|revision| requests.pairable.iter().find(|request| request.revision == revision))
            .unwrap_or(&requests.latest)
            .clone()
    }

    pub(crate) fn bind_gate(&self, gate: Arc<ctk_runtime::state::CanvasGeometryGate>) {
        let _ = self.gate.set(gate.clone());
        gate.request_chrome(self.latest().revision);
    }

    pub(crate) fn bind_composed(&self, composed: Arc<ctk_render::ComposedChrome>) {
        let _ = self.composed.set(composed);
    }
}

struct ChromePublisher {
    chrome: Arc<CapyChrome>,
    owner: OwnerSender,
}

impl ChromePublisher {
    fn publish(&mut self, pixels: ChromePixels, document: [u8; 16]) -> (u64, Option<Arc<ctk_render::ChromeBackdrop>>) {
        let requests = self.chrome.requests.load();
        let latest = &requests.latest;
        if latest.pixels.as_ref() == Some(&pixels) && latest.composed.as_ref().is_some_and(|c| c.document == document) {
            return (latest.revision, latest.composed.clone());
        }
        let revision = latest.revision.wrapping_add(1).max(1);
        let reposition = latest.pixels.as_ref().is_some_and(|old| old.is_reposition(&pixels));
        let composed = Arc::new(ctk_render::ChromeBackdrop {
            revision,
            document,
            surround: pixels.surround,
            blur_levels: pixels.blur.levels,
            blur_offset: pixels.blur.offset,
            regions: pixels.backdrops.to_masks(),
        });
        let paired = self.chrome.gate.get().map_or([None; 2], |gate| gate.canvas_chromes());
        let pairable = std::iter::once(latest)
            .chain(requests.pairable.iter().filter(|request| request.revision != latest.revision && paired.contains(&Some(request.revision))))
            .cloned()
            .collect();
        self.chrome.requests.store(Arc::new(ChromeRequests {
            latest: Arc::new(ChromeRequest {
                revision,
                pixels: Some(pixels),
                composed: Some(Arc::clone(&composed)),
            }),
            pairable,
        }));
        let composed_owns = self.chrome.composed.get().is_some_and(|c| c.composes());
        if !composed_owns {
            let retained = self.chrome.gate.get().and_then(|gate| {
                if reposition { gate.reposition_chrome(revision) } else { gate.request_chrome(revision); None }
            });
            if retained.is_none() { self.owner.send(OwnerMsg::ChromeChanged); }
        }
        (revision, Some(composed))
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
    fn system_status(&self) -> Option<(SystemStatus, std::time::Duration)> { None }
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
    fn wants_launch_probe(&self) -> bool {
        false
    }
    fn on_launch_probe(&self, _probe: LaunchProbeInfo) {}
    fn remember_theme(&self, _theme: layer_ui::Theme) {}
    fn on_latency_trace(&self, _trace: &layer_canvas_host::latency_trace::LatencyTrace) {}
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

#[derive(Default)]
struct NavigatorStandIn {
    document: Option<layer_core::PortableId>,
    published: Option<layer_canvas_host::render_thread::PublishedNavigator>,
}

pub struct SharedHostTextures {
    navigator: Mutex<layer_canvas_host::render_thread::NavigatorSlot>,
    navigator_stand_in: Mutex<NavigatorStandIn>,
    extras: Mutex<std::collections::HashMap<u64, (wgpu::Texture, u64)>>,
}

impl SharedHostTextures {
    pub fn new(navigator: layer_canvas_host::render_thread::NavigatorSlot) -> Self {
        Self {
            navigator: Mutex::new(navigator),
            navigator_stand_in: Mutex::new(NavigatorStandIn::default()),
            extras: Mutex::new(std::collections::HashMap::new()),
        }
    }

    pub fn set_navigator(&self, navigator: layer_canvas_host::render_thread::NavigatorSlot) {
        if let Ok(mut guard) = self.navigator.lock() {
            *guard = navigator;
        }
        if let Ok(mut stand_in) = self.navigator_stand_in.lock() {
            stand_in.published = None;
        }
    }

    pub fn set_active_document(&self, document: layer_core::PortableId) -> bool {
        let switched = if let Ok(mut stand_in) = self.navigator_stand_in.lock() {
            if stand_in.document == Some(document) {
                return false;
            }
            let had_doc = stand_in.document.is_some();
            *stand_in = NavigatorStandIn { document: Some(document), published: None };
            had_doc
        } else {
            return false;
        };
        if switched && let Ok(slot) = self.navigator.lock() && let Ok(mut nav) = slot.lock() {
            *nav = None;
        }
        true
    }

    pub fn set_extra(&self, id: u64, texture: wgpu::Texture) {
        if let Ok(mut extras) = self.extras.lock() {
            let revision = extras.get(&id).map_or(1, |(_, rev)| rev.wrapping_add(1).max(1));
            extras.insert(id, (texture, revision));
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
        if let Ok(slot_guard) = self.navigator.lock()
            && let Ok(nav_guard) = slot_guard.lock()
            && let Some(navigator) = nav_guard.clone()
        {
            if let Ok(mut stand_in) = self.navigator_stand_in.lock() {
                stand_in.published = Some(navigator.clone());
            }
            out.push(ctk_runtime::platform::HostTexture {
                id: layer_ui_kit::components::charts::NAVIGATOR_TEXTURE_ID,
                texture: navigator.texture,
                revision: navigator.revision,
            });
        }
        if let Ok(stand_in) = self.navigator_stand_in.lock()
            && let Some(published) = stand_in.published.as_ref()
        {
            out.push(ctk_runtime::platform::HostTexture {
                id: layer_ui_kit::components::charts::NAVIGATOR_STAND_IN_TEXTURE_ID,
                texture: published.texture.clone(),
                revision: published.revision,
            });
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
}

pub struct PublishedBackdropSource(pub Arc<Mutex<Option<PublishedBackdrop>>>);

impl BackdropSource for PublishedBackdropSource {
    fn latest(&self) -> Option<BackdropFrame> {
        let mut guard = self.0.lock().ok()?;
        let b = guard.as_mut()?;
        let px = |&[x, y, width, height]: &[u32; 4]| ctk_scene::PixelRect { x, y, width, height };
        Some(BackdropFrame {
            texture: b.texture.clone(), color_space: chrome_space(b.color_space), extent: b.extent,
            logical_extent: b.logical_extent, cache_extent: b.cache_extent, document: b.document,
            geometry_epoch: b.geometry_epoch, blur_levels: b.style.levels, blur_offset: b.style.offset,
            valid: b.valid.iter().map(px).collect(), reprojection: b.reprojection.0, revision: b.revision,
            damage: b.damage.drain(..).map(|r| px(&r)).collect(),
        })
    }
    fn revision(&self) -> u64 { self.0.lock().ok().and_then(|g| g.as_ref().map(|b| b.revision)).unwrap_or(0) }
}

fn chrome_space(color: layer_render_wgpu::SdrSurfaceColor) -> ctk_render::SurfaceColorSpace {
    use ctk_render::SurfaceColorSpace as Chrome;
    use layer_render_wgpu::SdrSurfaceColor as Canvas;
    match color {
        Canvas::Srgb => Chrome::Srgb,
        Canvas::DisplayP3 => Chrome::DisplayP3,
        Canvas::ExtendedLinearSrgb => Chrome::ExtendedLinearSrgb,
        Canvas::ExtendedSrgb => Chrome::ExtendedSrgb,
        Canvas::WindowsScrgb => Chrome::WindowsScrgb,
        Canvas::Bt2100Pq => Chrome::Bt2100Pq,
    }
}

fn pixel_rects(rects: &[ctk_scene::PixelRect]) -> Vec<[u32; 4]> {
    rects.iter().map(|rect| [rect.x, rect.y, rect.width, rect.height]).collect()
}

struct CachedComposedChrome {
    backdrop: Arc<ctk_render::ChromeBackdrop>,
    full_cache: bool,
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
    fn composes(&self) -> bool { self.chrome.composes() }
    fn owns_chrome(&self) -> bool { true }
    fn canvas_idle(&self) -> bool { self.chrome.canvas_idle() }
    fn canvas_hidden(&self) -> bool { self.chrome.canvas_hidden() }
    fn wake_ui(&self) { self.chrome.wake_ui(); }

    fn latest(&self) -> Option<layer_canvas_host::composed::ComposedFrame> {
        self.chrome.latest().map(|frame| {
            let full_cache = !frame.backdrop_demand.is_empty();
            let chrome = frame.backdrop.as_ref().map(|b| {
                let mut guard = self.cached.lock().unwrap();
                if let Some(cached) = guard.as_ref()
                    && Arc::ptr_eq(&cached.backdrop, b)
                    && cached.full_cache == full_cache
                {
                    return Arc::clone(&cached.state);
                }
                let state = Arc::new(layer_canvas_host::composed::ComposedChromeState {
                    revision: b.revision,
                    surround: b.surround,
                    backdrops: b.regions.iter().map(mask_to_region).collect(),
                    style: layer_render_wgpu::BackdropBlurStyle {
                        levels: b.blur_levels,
                        offset: b.blur_offset,
                    },
                    full_cache,
                });
                *guard = Some(CachedComposedChrome {
                    backdrop: Arc::clone(b),
                    full_cache,
                    state: Arc::clone(&state),
                });
                state
            });
            layer_canvas_host::composed::ComposedFrame {
                coverage: pixel_rects(&frame.coverage),
                glass_fallbacks: frame.glass_fallbacks.iter().map(|f| (mask_shape_to_region(f.shape), f.color)).collect(),
                chrome,
                sampled_document: frame.sampled_document,
                texture: frame.texture.clone(),
                geometry: frame.geometry,
                physical: frame.physical,
                scale: frame.scale,
                corner_radius: frame.corner_radius,
                revision: frame.revision,
                feedback: frame.feedback,
                lease: Some(Arc::new(frame)),
            }
        })
    }

    fn damage_since(&self, shown: u64, frame: &layer_canvas_host::composed::ComposedFrame) -> Vec<[u32; 4]> {
        pixel_rects(&self.chrome.damage_since(shown, frame.revision, [frame.texture.width(), frame.texture.height()]))
    }

    fn commit(&self, frame: &layer_canvas_host::composed::ComposedFrame, physical: [u32; 2]) {
        self.chrome.commit_configure(frame.geometry, physical);
        self.chrome.request_feedback(frame.feedback);
    }

    fn present_with(&self, present: Arc<dyn layer_canvas_host::composed::PresentLayer>) {
        self.chrome.present_with(Arc::new(move || present()));
    }

    fn overlay(&self, device: &wgpu::Device, format: wgpu::TextureFormat, color: layer_render_wgpu::SdrSurfaceColor, quarter_turns: u32)
        -> Box<dyn layer_canvas_host::composed::ComposedOverlay> {
        Box::new(UiOverlay(ctk_render::ChromeOverlay::new(device, format, chrome_space(color), quarter_turns)))
    }

    fn canvas_gpu_opened(&self, adapter: &wgpu::Adapter, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.chrome.open_canvas_gpu(Ok(ctk_render::CanvasGpu { adapter: adapter.clone(), device: device.clone(), queue: queue.clone() }));
    }

    fn canvas_gpu_failed(&self, error: &str) { self.chrome.open_canvas_gpu(Err(error.to_owned())); }
}

struct UiOverlay(ctk_render::ChromeOverlay);

impl layer_canvas_host::composed::ComposedOverlay for UiOverlay {
    fn targets(&self, format: wgpu::TextureFormat, color: layer_render_wgpu::SdrSurfaceColor, quarter_turns: u32) -> bool {
        self.0.targets(format, chrome_space(color), quarter_turns)
    }

    fn bind(&mut self, device: &wgpu::Device, texture: &wgpu::Texture) -> Option<(wgpu::RenderPipeline, wgpu::BindGroup)> {
        self.0.bind(device, texture)
    }

    fn to_buffer(&self, [x, y, width, height]: [u32; 4], texture: &wgpu::Texture) -> [u32; 4] {
        let rect = self.0.to_buffer(ctk_scene::PixelRect { x, y, width, height }, texture);
        [rect.x, rect.y, rect.width, rect.height]
    }
}

fn mask_shape_to_region(shape: ctk_render::BackdropMaskShape) -> BackdropRegion {
    match shape {
        ctk_render::BackdropMaskShape::Rounded { bounds, radii, circle } => BackdropRegion::rounded(bounds, radii, if circle { BackdropRegion::CIRCULAR } else { BackdropRegion::SQUIRCLE }),
        ctk_render::BackdropMaskShape::Triangle { points, exterior } => BackdropRegion::triangle(points, exterior),
    }
}

fn mask_to_region(mask: &ctk_render::BackdropMask) -> BackdropRegion {
    let r = mask_shape_to_region(mask.shape);
    mask.contrast.map_or(r, |c| r.with_contrast(c.rule(), c.options()))
}

pub fn to_backdrop_regions(backdrops: &ScaledStillBackdrops) -> Vec<BackdropRegion> { backdrops.to_masks().iter().map(mask_to_region).collect() }

pub struct CapyGpuFactory(pub layer_canvas_host::platform::CanvasPlatform);

impl GpuBackendFactory for CapyGpuFactory {
    fn create_instance(&self) -> wgpu::Instance {
        self.0.create_instance()
    }

    fn create_headless(&self, instance: &wgpu::Instance) -> Result<GpuContext, String> {
        let localization = Localizer::shared(UiLanguage::English);
        #[cfg(not(target_arch = "wasm32"))]
        let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
            instance,
            &localization,
            wgpu::PowerPreference::HighPerformance,
        ))?;
        #[cfg(target_arch = "wasm32")]
        let gpu = { let _ = instance; layer_host::gpu::resident_process_gpu(None, &localization)? };
        Ok(GpuContext {
            adapter: gpu.factory.adapter().clone(),
            device: gpu.factory.device().clone(),
            queue: gpu.factory.queue().clone(),
        })
    }

    fn create_for_surface(
        &self,
        instance: &wgpu::Instance,
        surface: &wgpu::Surface<'static>,
    ) -> Result<GpuContext, String> {
        let localization = Localizer::shared(UiLanguage::English);
        #[cfg(not(target_arch = "wasm32"))]
        let gpu = pollster::block_on(layer_host::gpu::process_gpu(
            instance,
            surface,
            &localization,
            wgpu::PowerPreference::HighPerformance,
            &|_| None,
        ))?;
        #[cfg(target_arch = "wasm32")]
        let gpu = { let _ = instance; layer_host::gpu::resident_process_gpu(Some(surface), &localization)? };
        Ok(GpuContext {
            adapter: gpu.factory.adapter().clone(),
            device: gpu.factory.device().clone(),
            queue: gpu.factory.queue().clone(),
        })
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

fn to_pointer_button(button: MouseButton) -> PointerButton {
    match button {
        MouseButton::Primary => PointerButton::Primary,
        MouseButton::Secondary | MouseButton::Middle => PointerButton::Pan,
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
    Some(layer_ui::UiInput::Key {
        key: name,
        latin,
        pressed,
        repeat: false,
        modifiers,
        editing: false,
        divider,
    })
}

fn input_geometry(presentation: Option<&ctk_runtime::state::PresentedHitSnapshot>) -> (u64, Option<&[(ctk::ScrollAreaKey, f32)]>) {
    presentation.map_or((0, None), |receipt| (receipt.scene_seq, Some(receipt.scroll_offsets.as_ref())))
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
                time_ns,
            } => {
                self.owner.send(OwnerMsg::Pointer {
                    id,
                    phase: to_contact_phase(phase),
                    button: to_pointer_button(button),
                    position_physical,
                    time_ns,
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
                }).collect()));
            }
            RoutedContentEvent::Pinch {
                phase,
                origin_physical,
                delta_physical,
                scale,
                rotation,
            } => {
                self.owner.send(OwnerMsg::Pinch {
                    phase,
                    origin_physical,
                    delta_physical,
                    scale,
                    rotation,
                });
            }
            RoutedContentEvent::Scroll(scroll) => self.owner.send(OwnerMsg::Scroll(scroll)),
            RoutedContentEvent::Contact { batch, .. } => {
                let info = self.resolve_pen_info(batch.device());
                self.owner.send(OwnerMsg::Contact { batch, info });
            }
            RoutedContentEvent::PenSurfaceContact { batch } => {
                let info = self.resolve_pen_info(batch.device());
                self.owner.send(OwnerMsg::PenSurfaceContact { batch, info });
            }
            RoutedContentEvent::ContentGeometry { layout } => {
                self.owner.send(OwnerMsg::CanvasGeometry { layout });
            }
            RoutedContentEvent::RequestClose => {
                self.owner.send(OwnerMsg::WindowCloseRequested);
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
    waveform_revision: Option<u64>,
    navigator: Option<NavigatorOverviewSpec>,
    filter_preview_demand: FilterPreviewDemand,
    filter_preview_dirty: bool,
    chrome: ChromePublisher,
    env_dark_override: Option<bool>,
    owner_keys: Vec<KeyPress>,
    owner_repeat: Option<ctk::HeldKey>,
    key_modifiers: ctk::KeyModifiers,
}

impl CapyCtkApp {
    pub fn new(non_canvas_focus: Arc<AtomicBool>, owner: OwnerSender, chrome: Arc<CapyChrome>) -> Self {
        Self {
            host: WorkspaceHost::new(),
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
            waveform_revision: None,
            navigator: None,
            filter_preview_demand: FilterPreviewDemand::default(),
            filter_preview_dirty: false,
            chrome: ChromePublisher {
                chrome,
                owner,
            },
            env_dark_override: dark_theme_override_from_env(),
            owner_keys: Vec::new(),
            owner_repeat: None,
            key_modifiers: ctk::KeyModifiers::default(),
        }
    }

    fn release_owner_key(&mut self, end: ctk::KeyEnd, input_ns: u64, outcome: &mut InputOutcome<CapyAction>) {
        self.owner_repeat.take_if(|held| end == ctk::KeyEnd::Cancel || end == ctk::KeyEnd::Released(held.press.keysym));
        match end {
            ctk::KeyEnd::Released(keysym) => {
                if let Some(index) = self.owner_keys.iter().position(|key| key.keysym == keysym) {
                    let key = KeyPress { modifiers: self.key_modifiers, ..self.owner_keys.swap_remove(index) };
                    outcome.push_action(CapyAction(OwnerMsg::Key { key, pressed: false, input_ns, divider: None }));
                }
            }
            ctk::KeyEnd::Cancel => {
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
            self.chrome.owner.send(OwnerMsg::SystemStatusVisible(visible));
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
        let dirty = AppDirty { rebuild: out.needs_rebuild || out.glass_changed, a11y: out.a11y_changed };
        let consumed = out.consumed;
        let ops = out.ops.into_iter().map(|op| op.map_action(|command| CapyAction(match command {
            SessionCommand::Ui(action) => OwnerMsg::DispatchAsync { action, seq: self.host.next_action_seq(), accepted_ns },
            SessionCommand::Proof(action) => OwnerMsg::DispatchProofAsync { action, seq: self.host.next_action_seq(), accepted_ns },
            SessionCommand::SelectDrawingTab(id) => OwnerMsg::SelectDrawingTab(id),
            SessionCommand::CloseDrawingTab(id) => OwnerMsg::CloseDrawingTab(id),
            SessionCommand::ReorderDrawingTab { id, before_id } => OwnerMsg::ReorderDrawingTab { id, before_id },
            SessionCommand::DrawingTabOrderHistory { redo } => OwnerMsg::DrawingTabOrderHistory { redo },
            SessionCommand::StrokeRecording => OwnerMsg::StrokeRecording,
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
                input_ns,
                now_ns,
            } => {
                let ev = PointerEvent::from_source(source, phase, pos, viewport, now_ns)
                    .with_device_ns(input_ns)
                    .with_modifiers(modifiers)
                    .with_press_grant(press_grant);
                let (scene_seq, captured) = input_geometry(presentation.as_deref());
                let out = self.host.dispatch_pointer_for_scene(ev, scene_seq, captured);
                self.convert_outcome(out, now_ns)
            }
            AppInput::PointerSecondary {
                source,
                pos,
                modifiers,
                presentation,
                input_ns: _,
                now_ns,
            } => {
                let (scene_seq, captured) = input_geometry(presentation.as_deref());
                let out = self.host.secondary_click_for_scene(
                    ctk::SecondaryClickEvent {
                        source,
                        pos,
                        modifiers,
                        now_ns,
                    },
                    scene_seq,
                    captured,
                );
                self.convert_outcome(out, now_ns)
            }
            AppInput::PointerHover { pos, source, modifiers, input_ns: _, now_ns } => {
                let out = self.host.pointer_hover_with(pos, source, modifiers, now_ns);
                self.convert_outcome(out, now_ns)
            }
            AppInput::Scroll { pos, delta, gesture, modifiers, presentation, input_ns, now_ns } => {
                let (scene_seq, captured) = input_geometry(presentation.as_deref());
                let scroll = ctk::ScrollInput::new(pos, delta, now_ns).with_modifiers(modifiers).with_gesture(gesture, input_ns);
                let out = self.host.scroll_event_for_scene(scroll, scene_seq, captured);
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
                self.release_owner_key(end, input_ns, &mut outcome);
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
                        if !self.owner_keys.iter().any(|held| held.keysym == key.keysym) { self.owner_keys.push(key.clone()); }
                        if let ctk::KeyPhase::Down(repeat) = phase { self.owner_repeat = repeat.map(|repeat| ctk::HeldKey::new(&key, Some(repeat), now_ns)); }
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
            AppInput::PopupGesture { surface, gesture, input_ns, now_ns } if surface.slot == PopupSlot::Menu => {
                match gesture {
                    ctk_runtime::state::PopupGesture::Scroll { pos, delta_y } =>
                        AppDirty { a11y: self.host.popup_scroll(pos, delta_y), ..Default::default() }.into(),
                    ctk_runtime::state::PopupGesture::Touch { id, phase, pos } => {
                        let out = self.host.popup_touch(id, phase, pos, input_ns);
                        self.convert_outcome(out, now_ns)
                    }
                }
            }
            AppInput::PopupGesture { .. } => InputOutcome::default(),
            AppInput::PopupMotion { slot, pos, .. } => {
                let a11y = slot == PopupSlot::Menu && self.host.popup_pointer_motion(pos);
                AppDirty { a11y, ..Default::default() }.into()
            }
            AppInput::PopupClick { slot, pos, now_ns, .. } => {
                if slot == PopupSlot::Menu {
                    let out = self.host.popup_pointer_click(pos);
                    self.convert_outcome(out, now_ns)
                } else {
                    InputOutcome::default()
                }
            }
            AppInput::PopupDismissed { slot: PopupSlot::Menu, generation } => {
                let result = self.host.dismiss_native_menu(generation);
                self.convert_outcome(result, 0)
            }
            AppInput::PopupDismissed { slot: PopupSlot::Tooltip, .. } => {
                AppDirty { a11y: self.host.close_tooltip_popup(), ..Default::default() }.into()
            }
            AppInput::TransientDismissed { generation, now_ns } => {
                let out = self.host.dismiss_transient(Some(generation));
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
                let (scene_seq, captured) = input_geometry(presentation.as_deref());
                let (out, hint) = self.host.file_drag(drag, position_logical, names.as_deref(), presentation.is_some().then_some((scene_seq, captured)));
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
                self.convert_outcome(out, now_ns)
            }
            AppInput::WindowFocus { focused, now_ns } => {
                let mut out = if focused { UiEventOutcome::default() } else { self.host.end_key(ctk::KeyEnd::Cancel, now_ns) };
                if !focused { self.host.dismiss_all_popups(&mut out); }
                out.needs_rebuild |= self.host.set_window_active(focused);
                let mut outcome = self.convert_outcome(out, now_ns);
                if focused {
                    outcome.push_action(CapyAction(OwnerMsg::GalleryWatched));
                } else {
                    self.owner_keys.clear();
                    self.owner_repeat = None;
                    outcome.push_action(CapyAction(OwnerMsg::Blur));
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
                let rebuild = self.host.update_snapshot(snapshot, now_ns);
                self.sync_pad_preset();
                self.tile_image_inflight.clear();
                let ime = self.host.text_input_active() != was_editing;
                if status_changed { self.sync_status_subscription(); }
                AppDirty { rebuild, a11y: rebuild || ime }.into()
            }
            AppEvent::WindowChrome(chrome) => {
                let changed = self.host.set_window_chrome(chrome);
                if changed { self.sync_status_subscription(); }
                AppDirty { rebuild: changed, a11y: changed }.into()
            }
            AppEvent::TextureReleased { texture_id } => {
                self.host.release_gallery_thumb(texture_id);
                NotifyOutcome::default()
            }
            AppEvent::TextureReady { key, texture_id } => {
                let changed = match TextureNamespace::of(key.namespace) {
                    Some(TextureNamespace::GalleryThumb) => self.host.set_gallery_thumb(
                        key.id, key.revision, texture_id, [(key.sub_id >> 32) as u32, key.sub_id as u32],
                    ),
                    Some(TextureNamespace::BrushStamp) if key.id == self.preview_token => {
                        let extent = f32::from_bits((key.sub_id >> 32) as u32);
                        let view_scale = f32::from_bits(key.sub_id as u32);
                        let mut changed = false;
                        if self.preview_targets.0 {
                            changed |= self.host.set_toolbar_stamp(Some((texture_id, (key.revision >> 32) as u32, key.revision as u32, extent, view_scale)));
                        }
                        if let Some(id) = self.preview_targets.1 {
                            changed |= self.host.set_stamp_preview(id, Some((texture_id, extent)));
                        }
                        changed
                    }
                    Some(TextureNamespace::BrushStamp) => false,
                    Some(TextureNamespace::StrokePad) if Some(key.id) == self.pad_token => self.host.set_brush_pad(Some(texture_id)),
                    Some(TextureNamespace::StrokePad) => false,
                    Some(TextureNamespace::FilterPreview) => {
                        let changed = self.host.set_filter_preview_texture(key.id, texture_id);
                        self.filter_preview_dirty |= changed;
                        changed
                    }
                    Some(TextureNamespace::LayerThumb) => self.host.set_layer_thumbnail(
                        key.id,
                        key.sub_id != 0,
                        key.revision,
                        texture_id,
                    ),
                    Some(TextureNamespace::ProofDial) => self.host.set_proof_texture_ready(true),
                    Some(TextureNamespace::TileImage) => {
                        self.tile_image_inflight.remove(&key.id);
                        self.host.set_tile_image(key.id, texture_id)
                    }
                    Some(TextureNamespace::BrushSwatch) => self.host.set_brush_swatch(
                        key.id as u32, key.revision, texture_id, (key.sub_id >> 32) as u32, key.sub_id as u32,
                    ),
                    Some(TextureNamespace::Waveform) => self.host.set_waveform_texture(
                        key.revision,
                        texture_id,
                        (key.sub_id >> 32) as u32,
                        key.sub_id as u32,
                    ),
                    _ => false,
                };
                NotifyOutcome::rebuild(changed)
            }
            AppEvent::ScrollOffsetSync { key, offset_y } => {
                let changed = self.host.sync_scroll_offset(key, offset_y);
                NotifyOutcome {
                    dirty: AppDirty { rebuild: changed, ..Default::default() },
                    scroll_sync: Some((key, self.host.scroll_offset(key))),
                    ..Default::default()
                }
            }
            AppEvent::ScenePresented { scene_seq, retain_from, scroll_offsets, pointer, now_ns } => {
                self.host.note_frame_presented(scene_seq);
                let popup_changed = self.host.ack_scene_presented_retaining(scene_seq, retain_from);
                let scroll_changed = self.host.ack_presented_scrolls(scene_seq, scroll_offsets);
                let hover = self.host.presented_hover(
                    pointer.map(|sample| (sample.pos, sample.source, sample.modifiers)),
                    now_ns,
                );
                let popup_changed = popup_changed || hover.popup_changed;
                let mut out = NotifyOutcome::from(self.convert_outcome(hover, now_ns));
                out.dirty.rebuild |= popup_changed;
                out.dirty.a11y |= popup_changed || scroll_changed;
                out
            }
            AppEvent::CompositorSettled { now_ns } => {
                let changed = self.host.on_compositor_settled(now_ns);
                AppDirty { rebuild: changed, a11y: changed }.into()
            }
            AppEvent::AnimationTick => NotifyOutcome::rebuild(self.host.has_active_transitions()),
            AppEvent::Platform(event) => {
                self.chrome.owner.send(OwnerMsg::Platform(event));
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
                        let changed = self.host.set_window_control_order(order);
                        AppDirty { rebuild: changed, a11y: changed }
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
                        let opened = self.host.open_drawing_selector(now_ns);
                        AppDirty { rebuild: opened, a11y: opened }
                    }
                    CapyUiEvent::GalleryLiveTexture { key, texture } => AppDirty {
                        rebuild: self.host.set_gallery_live_texture(key, texture),
                        ..Default::default()
                    },
                    CapyUiEvent::TransitionHeroPresented(presented) => AppDirty {
                        rebuild: self.host.set_transition_hero_presented(presented),
                        ..Default::default()
                    },
                    CapyUiEvent::TransitionHeroWhole(whole) => AppDirty {
                        rebuild: self.host.set_transition_hero_whole(whole),
                        ..Default::default()
                    },
                    CapyUiEvent::TransitionHeroPending(pending) => AppDirty {
                        rebuild: self.host.set_transition_hero_pending(pending, now_ns),
                        ..Default::default()
                    },
                    CapyUiEvent::CanvasReady => AppDirty {
                        rebuild: self.host.note_canvas_ready(now_ns),
                        ..Default::default()
                    },
                    CapyUiEvent::SnapScreenSwitch => AppDirty {
                        rebuild: self.host.snap_screen_switch_for_input(),
                        ..Default::default()
                    },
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
                        AppDirty {
                            rebuild: settled_transition || built.a11y_changed,
                            a11y: built.a11y_changed,
                        }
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
            .build_native_scene(vp, scale, self.env_dark_override, now_ns);
        let chrome = built.chrome.map(|(event, facts, viewport)| CapyAction(OwnerMsg::Chrome { event, facts, viewport }));
        let mut actions: Vec<CapyAction> = chrome.into_iter().chain(built
            .actions
            .into_iter()
            .map(|action| {
                let seq = self.host.next_action_seq();
                CapyAction(OwnerMsg::DispatchAsync { action, seq, accepted_ns: now_ns })
            }))
            .collect();
        if !built.panels.requested_thumbnails.is_empty() {
            actions.push(CapyAction(OwnerMsg::RequestThumbnails(built.panels.requested_thumbnails)));
        }
        let mut thumbs = built.panels.gallery_thumbs;
        if let Some(key) = self.host.gallery_transition_key() {
            let is_hero = |thumb: &layer_ui::gallery::GalleryThumb| layer_ui_app::gallery_thumb_key(&thumb.id) == key;
            if !thumbs.iter().any(is_hero) && let Some(hero) = self.gallery_thumbs.iter().find(|t| is_hero(t)) {
                thumbs = std::iter::once(hero).chain(thumbs.iter()).cloned().collect();
            }
        }
        if self.gallery_thumbs != thumbs {
            self.gallery_thumbs = thumbs;
            actions.push(CapyAction(OwnerMsg::RequestGalleryThumbs(self.gallery_thumbs.clone())));
        }
        if !built.panels.requested_brush_swatches.is_empty() {
            let requests = built.panels
                .requested_brush_swatches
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
                cached: visible.iter().filter(|id| self.host.filter_preview_texture(id).is_some()).cloned().collect(),
                visible,
            };
            if demand != self.filter_preview_demand {
                self.filter_preview_demand = demand.clone();
                actions.push(CapyAction(OwnerMsg::SetFilterPreviewDemand(demand)));
            }
        }
        match built.panels.navigator_overviews.first().copied() {
            None => if self.navigator.take().is_some() {
                actions.push(CapyAction(OwnerMsg::SetNavigator(None)));
            },
            Some(demand) => if let Some(spec) = demand.into_live() && self.navigator != Some(spec) {
                self.navigator = Some(spec);
                actions.push(CapyAction(OwnerMsg::SetNavigator(Some(spec))));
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
        let (canvas_chrome_revision, chrome_backdrop) = self.host.snapshot().map_or((0, None), |snap| {
            let dark = self.env_dark_override.unwrap_or(snap.settings.theme == layer_ui::Theme::Dark);
            let palette = snap.settings.palette_for(if dark { layer_ui::Theme::Dark } else { layer_ui::Theme::Light });
            self.chrome.publish(ChromePixels {
                backdrops: ScaledStillBackdrops::from_scene(scale, built.still_backdrops, &built.scene),
                full_cache: built.need_full_cache,
                surround: palette.surround_linear,
                blur: palette.glass.blur,
            }, snap.document_id)
        });
        BuiltAppScene {
            content_gesture: self.host.content_gesture_region(),
            canvas_chrome_revision,
            chrome_backdrop,
            scene: built.scene,
            motion: built.motion,
            actions,
            effects: built.effects,
            direct_scroll_targets: self.host.direct_scroll_targets(),
            animating: built.animating,
            hides_content: built.hides_live_canvas,
            ime_active: self.host.text_input_active(),
            a11y_changed: built.a11y_changed,
        }
    }

    fn on_scene_submitted(&mut self, scene_seq: u64) {
        self.host.record_submitted_scene(scene_seq);
        self.host.note_frame_submitted(scene_seq);
    }

    fn active_popup(&self, slot: PopupSlot, scale: f32) -> Option<ctk::PopupSurfaceSpec> {
        self.host.popup_surface(slot, self.env_dark_override, scale)
    }

    fn menu_takes_input(&self) -> bool {
        self.host.menu_takes_input()
    }

    fn build_popup_scene(&mut self, slot: PopupSlot, scale: f32) -> Option<SceneTransaction> {
        self.host.popup_scene(slot, self.env_dark_override, scale)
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
}

#[cfg(test)]
mod tests {
    mod surface_pro { include!("tests/surface_pro.rs"); }
    mod native_panel_popup { include!("tests/native_panel_popup.rs"); }
    use ctk_runtime::state::SurfaceSize;
    use ctk_runtime::ui::OutcomeOp;
    use layer_ui::CloseDecision;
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
            tint: [1.; 4], contrast: None, mode: GlassMode::StillContentBlur, transform, clip: None, effect: EffectId::ROOT,
        });
        let frame = SceneTransaction { display_list: Arc::new(list), transforms, clips: Default::default(),
            effects: Default::default(), scrolls: Default::default(), hit_regions: Default::default(),
            dirty_rects: vec![], full_redraw: true };
        let regions = to_backdrop_regions(&ScaledStillBackdrops::from_scene(1.25, vec![], &frame));
        assert_eq!(regions, [
            BackdropRegion::triangle([12.8125, 9.375, 27.8125, 9.375, 12.8125, 12.5], 5),
            BackdropRegion::triangle([12.8125, 21.875, 27.8125, 25., 12.8125, 25.], 3),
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
        let contrast = ctk_scene::GlassContrast { ink: 0.3, side: ctk_scene::ContrastSide::Lighter, gap: 0.32, floor: 0.32, headroom: 0.0, chroma_falloff: 0.6, chroma_cut: 0.0,
            step: Some(ctk_scene::ContrastStep { magnitude: 0.06, prefer: ctk_scene::StepDirection::AwayFromInk, fixed: false }) };
        let backdrop = |shape, contrast| StillBackdropRect { rect: Rect::new(2., 4., 20., 20.), radii: ctk_scene::Radii::uniform(10.), shape, contrast };
        let backdrops = ScaledStillBackdrops { scale: 2., rects: vec![backdrop(ShapeKind::Circle, None), backdrop(ShapeKind::Squircle, Some(contrast))], triangles: vec![] };
        let regions: Vec<_> = to_backdrop_regions(&backdrops).iter().map(|region| (region.shape, region.contrast, region.contrast_options)).collect();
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
        app.build_scene(vp, 1., 1);
        let regions = to_backdrop_regions(&chrome.latest().pixels.as_ref().unwrap().backdrops);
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
            sink.on_content_event(RoutedContentEvent::Contact { batch, route: ctk_runtime::router::ContactRoute::Direct });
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
    fn layers_blend_end_to_end_mouse_pen_keyboard_a11y_undo_and_outside_press() {
        use ctk::{KeyModifiers, MouseButton};
        use ctk_runtime::platform::{AccessibilityPlatform, LoopWaker, ShellHandle};
        use ctk_runtime::router::{ContactInput, InputRouter, InputTimestamp, PenPhase, RouterAction, RouterInput, TouchInput};
        use ctk_runtime::state::{
            CompSender, Delivery, PopupOpenSpec, PopupSlot, PopupSurface, SharedState, ShellCmd,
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
        use std::sync::Mutex;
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
        struct TestShell {
            opened: Mutex<Vec<PopupOpenSpec>>,
            closed: Mutex<Vec<(PopupSlot, u64)>>,
        }
        impl ShellHandle for TestShell {
            fn send(&self, cmd: ShellCmd) {
                match cmd {
                    ShellCmd::OpenPopup(spec) => self.opened.lock().unwrap().push(spec),
                    ShellCmd::ClosePopup { slot, generation } => {
                        self.closed.lock().unwrap().push((slot, generation));
                    }
                    _ => {}
                }
            }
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
        let mut session = UiSession::blank_localized(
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
            .filter_map(|(idx, item)| match &item.action {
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
        let shell = Arc::new(TestShell::default());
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

        let menu_scene = std::cell::RefCell::new(None);
        let sync_ui = |tx: &CapyUiSender| {
            loop {
                let (reply_tx, reply_rx) = mpsc::channel();
                tx.send(UiMsg::App(CapyUiEvent::Sync(reply_tx), Delivery::AfterRender)).unwrap();
                reply_rx.recv_timeout(Duration::from_secs(2)).expect("ui sync");
                let mut presented = None;
                for msg in comp_rx.try_iter() {
                    match msg {
                        ctk_runtime::state::CompMsg::Scene { frame, .. } => {
                            shared.ui.present_frame(&frame);
                            presented = Some(frame.scene_seq);
                        }
                        ctk_runtime::state::CompMsg::PopupScene { slot: PopupSlot::Menu, generation, scene, .. } =>
                            *menu_scene.borrow_mut() = Some((generation, scene)),
                        _ => {}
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

        let row_point = |generation: u64, label: &str| -> Option<[f32; 2]> {
            let scene = menu_scene.borrow();
            let (id, scene) = scene.as_ref()?;
            if *id != generation { return None; }
            scene.display_list.commands.iter().find_map(|c| match c {
                ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == label =>
                    Some([run.rect.x + run.rect.width * 0.5, run.rect.y + run.rect.height * 0.5]),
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
        let spec_m = shell.opened.lock().unwrap().last().cloned().expect("mouse opened blend menu");
        router.set_popup_generation(PopupSlot::Menu, Some(spec_m.generation));
        let pop_m = PopupSurface { slot: PopupSlot::Menu, generation: spec_m.generation };
        let click_m = row_point(spec_m.generation, label_m).expect("first available painted blend row");
        router.handle(
            RouterInput::PopupPointerClick {
                slot: pop_m.slot, generation: pop_m.generation,
                source: ctk::PointerSource::Mouse { button: MouseButton::Primary },
                position_logical: click_m, time_ns: 30,
            },
            |_| {},
        );
        sync_ui(&ui_tx);
        let acts_m = apply_emitted_ui_actions(&mut session, &mut snap, &mut seq, &action_rx, &ui_tx);
        assert!(acts_m.iter().any(|a| matches!(
            a, UiAction::Layer { action: LayerAction::Blend { id, value } }
            if *id == target_layer && *value != initial_blend
        )));
        let accepted_m = session.state().layers.iter().find(|l| l.id == target_layer).unwrap().blend;
        assert_ne!(accepted_m, initial_blend);
        let _ = val_m;
        let c_undo = session.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c_undo, seq);
        assert_eq!(session.state().layers.iter().find(|l| l.id == target_layer).unwrap().blend, initial_blend);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        sync_ui(&ui_tx);
        router.set_popup_generation(PopupSlot::Menu, None);

        let (_, label_p, _) = &blend_choices[1];
        let pen_device = Arc::new(test_pen_device(7, 0, 0, "Pen", 0, 0));
        let mut normalizer = content_input::ContactNormalizer::new();
        let mut pen = |router: &mut InputRouter, surface: Option<PopupSurface>, phase, position: [f32; 2], time_ns| {
            let sample = content_input::Sample { position, pressure: 0.5, tilt: [0.; 2], twist: 0., distance: 0., time_ns, phase, estimate: None };
            let meta = content_input::BatchMeta::new(Arc::clone(&pen_device), 7, content_input::ToolKind::Pen, content_input::SampleFlags::NONE, time_ns);
            let batch = normalizer.normalize_real(meta, &[sample]).pop().unwrap();
            let mut to_content = false;
            router.handle(RouterInput::Contact(ContactInput { surface, batch, scale: 1., modifiers: mods, press_grant: None }), |action| {
                to_content |= matches!(action, RouterAction::ContentContact { .. });
            });
            to_content
        };
        assert!(!pen(&mut router, None, PenPhase::Down, bc, 100));
        assert!(!pen(&mut router, None, PenPhase::Up, bc, 110));
        sync_ui(&ui_tx);
        let spec_p = shell.opened.lock().unwrap().last().cloned().expect("pen opened blend menu");
        router.set_popup_generation(PopupSlot::Menu, Some(spec_p.generation));
        let pop_p = PopupSurface { slot: PopupSlot::Menu, generation: spec_p.generation };
        let click_p = row_point(spec_p.generation, label_p).expect("second available painted blend row");
        assert!(!pen(&mut router, Some(pop_p), PenPhase::Down, click_p, 120));
        assert!(!pen(&mut router, Some(pop_p), PenPhase::Up, click_p, 130));
        sync_ui(&ui_tx);
        let acts_p = apply_emitted_ui_actions(&mut session, &mut snap, &mut seq, &action_rx, &ui_tx);
        assert!(acts_p.iter().any(|a| matches!(
            a, UiAction::Layer { action: LayerAction::Blend { id, value } }
            if *id == target_layer && *value != initial_blend
        )));
        let c_undo = session.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c_undo, seq);
        assert_eq!(session.state().layers.iter().find(|l| l.id == target_layer).unwrap().blend, initial_blend);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        sync_ui(&ui_tx);
        router.set_popup_generation(PopupSlot::Menu, None);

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
        let spec_k = shell.opened.lock().unwrap().last().cloned().expect("keyboard opened blend menu");
        router.set_popup_generation(PopupSlot::Menu, Some(spec_k.generation));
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
            a, UiAction::Layer { action: LayerAction::Blend { id, value } }
            if *id == target_layer && *value != initial_blend
        )));
        let c_undo = session.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, c_undo, seq);
        assert_eq!(session.state().layers.iter().find(|l| l.id == target_layer).unwrap().blend, initial_blend);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        sync_ui(&ui_tx);
        router.set_popup_generation(PopupSlot::Menu, None);

        ui_tx
            .send(UiMsg::AccessibilityAction(accesskit::ActionRequest {
                action: accesskit::Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: layer_ui_app::LAYER_BLEND_NODE_ID,
                data: None,
            }))
            .unwrap();
        sync_ui(&ui_tx);
        let spec_a = shell.opened.lock().unwrap().last().cloned().expect("a11y opened blend menu");
        assert_ne!(spec_a.generation, spec_k.generation, "AT must open a fresh native menu");
        router.set_popup_generation(PopupSlot::Menu, Some(spec_a.generation));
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
            vec![RouterAction::DismissPopup { slot: PopupSlot::Menu, generation: spec_a.generation },
                RouterAction::ContentPointerHover(Some(([800.0, 500.0], 320)))],
            "a click outside only closes the menu, and its release hands the canvas its hover and cursor back"
        );
        sync_ui(&ui_tx);
        assert!(shell.closed.lock().unwrap().contains(&(PopupSlot::Menu, spec_a.generation)));
        assert!(
            !action_rx.try_iter().any(|a| matches!(a, CapyAction(OwnerMsg::DispatchAsync { .. }) | CapyAction(OwnerMsg::DispatchProofAsync { .. }))),
            "outside press must emit zero UI or paint actions"
        );

        router.set_popup_generation(PopupSlot::Menu, None);
        let menu = layer_ui::ApplicationMenu::Edit;
        let edit = query_rect(&ui_tx, TargetQuery::Menu(menu));
        let opener = [edit.x + edit.width * 0.5, edit.y + edit.height * 0.5];
        router.handle(RouterInput::PointerEnter { surface: None, position_logical: opener }, |_| {});
        for pressed in [true, false] {
            router.handle(RouterInput::PointerButton {
                button: MouseButton::Primary, pressed, scale: 1.0, modifiers: mods,
                press_grant: None, time: InputTimestamp::same(325),
            }, |_| {});
        }
        sync_ui(&ui_tx);
        let before_resize = shell.opened.lock().unwrap().last().cloned().unwrap();
        assert_ne!(before_resize.generation, spec_a.generation);
        ui_tx.send(UiMsg::Viewport(ctk_runtime::state::SurfaceConfigure { generation: 1, serial: 1, size: SurfaceSize::Logical([viewport[0] as u32, 480]), scale: 1.0, resizing: false, input_ns: 0, chrome: ctk::WindowChromeState::default() })).unwrap();
        sync_ui(&ui_tx);
        let resize_actions = apply_emitted_ui_actions(&mut session, &mut snap, &mut seq, &action_rx, &ui_tx);
        assert!(resize_actions.iter().all(|a| matches!(a, UiAction::MeasureHeader { .. } | UiAction::MeasureCanvasBar { .. })), "resize emitted {resize_actions:?}");
        let short = shell.opened.lock().unwrap().last().cloned().unwrap();
        assert_eq!(short.generation, before_resize.generation);
        assert!(short.logical_size[1] <= 480, "native bounds {short:?} after resizing {before_resize:?}");
        let surface = PopupSurface { slot: short.slot, generation: short.generation };
        router.set_popup_generation(short.slot, Some(short.generation));
        let menu_item = snap.application_menu(menu).unwrap().sections.iter().flatten()
            .rfind(|item| item.enabled && item.action.is_some()).unwrap();
        let last_label = menu_item.label.to_string();
        let last_action = menu_item.action.clone().unwrap();
        let point = [short.logical_size[0] as f32 * 0.5, short.logical_size[1] as f32 * 0.5];
        let wheel = |dy| RouterInput::Scroll { surface: Some(surface), position_logical: Some(point), scale: 1.0,
            motion: ctk_runtime::router::ScrollMotion::pixels(ctk_runtime::router::ScrollSource::Wheel, [0.0, dy]),
            modifiers: mods, time_ns: 330 };
        assert!(row_point(short.generation, &last_label).is_none());
        router.handle(wheel(10_000.0), |_| {});
        sync_ui(&ui_tx);
        assert!(row_point(short.generation, &last_label).is_some());
        router.handle(wheel(-10_000.0), |_| {});
        sync_ui(&ui_tx);
        let touch = |phase, pos: [f32; 2], time_ns| RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 7, surface: (phase == ctk::PointerPhase::Down).then_some(surface), phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(time_ns) }] };
        router.handle(touch(ctk::PointerPhase::Down, point, 340), |_| {});
        let outside = [point[0], -1000.0];
        router.handle(touch(ctk::PointerPhase::Move, outside, 350), |_| {});
        router.handle(touch(ctk::PointerPhase::Up, outside, 360), |_| {});
        sync_ui(&ui_tx);
        assert!(!action_rx.try_iter().any(|a| matches!(a, CapyAction(OwnerMsg::DispatchAsync { .. }))));
        let bottom = row_point(short.generation, &last_label).expect("drag reveals the last enabled menu row");
        router.handle(touch(ctk::PointerPhase::Down, bottom, 370), |_| {});
        sync_ui(&ui_tx);
        assert!(!action_rx.try_iter().any(|a| matches!(a, CapyAction(OwnerMsg::DispatchAsync { .. }))));
        router.handle(touch(ctk::PointerPhase::Up, bottom, 380), |_| {});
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
            CommandId, PreparedWorkspace, UiAction, UiChange, UiSession, UiSnapshot,
            WorkspaceCapture, regions,
        };
        use layer_ui_app::{
            measure_column_drawers_action, measure_header_action, measure_panel_batch,
        };

        let mut session = UiSession::blank_localized(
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
                input_ns: now_ns,
                now_ns,
            }));
        }
        render(&mut app, 4);
        let generation = app
            .active_popup(PopupSlot::Menu, 1.)
            .expect("the tapped menu is open")
            .id;
        deliver(app.handle_input(AppInput::PopupDismissed {
            slot: PopupSlot::Menu,
            generation,
        }));
        render(&mut app, 5);
        render(&mut app, 6);
        let popup_open = inbox
            .try_iter()
            .filter_map(|msg| match msg {
                OwnerMsg::Chrome { facts, .. } => Some(facts.popup_open),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            popup_open.first(),
            Some(&true),
            "opening the menu tells the owner a popup is open"
        );
        assert_eq!(
            popup_open.last(),
            Some(&false),
            "the owner learns the menu closed, so it stops treating canvas contacts as dismissals: {popup_open:?}"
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
            glass_changed: true,
            a11y_changed: true,
            ops: vec![
                OutcomeOp::Action(SessionCommand::Ui(UiAction::Invoke { command: CommandId::Undo })),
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
        let OwnerMsg::DispatchAsync { action: UiAction::Invoke { command: CommandId::Undo }, seq, accepted_ns: 77 } = inbox.try_recv().unwrap() else {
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
        app.notify(AppEvent::ScenePresented { scene_seq: 1, retain_from: 1, scroll_offsets: Arc::from([]), pointer: None, now_ns: 1 });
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
        app.notify(AppEvent::ScenePresented { scene_seq: 1, retain_from: 1, scroll_offsets: Arc::from([(target.key, 40.)]), pointer: None, now_ns: 3 });
        let after = row(&mut app);
        assert_eq!(after.y0, before.y0 - 40., "actual direct-scroll offset must move the retained semantic row");
        let offsets = future.direct_scroll_targets.iter().map(|target| (target.key, future.scene.scrolls.get(target.scroll_id).unwrap().offset.current()[1])).collect::<Arc<[_]>>();
        assert_eq!(offsets.iter().find(|(key, _)| *key == target.key).map(|(_, offset)| *offset), Some(40.), "replacement scene preserves the subthreshold offset of retained commands");
        app.notify(AppEvent::ScenePresented { scene_seq: 2, retain_from: 1, scroll_offsets: offsets, pointer: None, now_ns: 4 });
        let second = row(&mut app);
        assert_eq!(second, after, "newly presented retained scene keeps actual scrolled geometry");
        app.notify(AppEvent::ScenePresented { scene_seq: 1, retain_from: 1, scroll_offsets: Arc::from([(target.key, 0.)]), pointer: None, now_ns: 5 });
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
            router.handle(RouterInput::Touch { scale: 1., contacts: vec![TouchInput { slot, surface: None, phase, press_grant: None, position_logical: (phase == Down).then_some([750. + 100. * slot as f32, 500.]), time: InputTimestamp::new(event_ms * 1_000_000, receipt_ms * 1_000_000) }] }, |a| { dispatch_content_action(Some(&sink), a); });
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
        let mut chrome = ctk_scene::HitRegionBuilder::new();
        chrome.push(ctk_scene::Rect::new(0., 0., 300., 1000.), true, None);
        shared.ui.set_hit_regions(chrome.build());
        let (ui_tx, ui_rx) = mpsc::channel();
        let mut router = InputRouter::new(shared, CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)),
            ShellUiSender::from_channel(ui_tx));
        let (owner, inbox) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let sink: Arc<dyn ContentEventSink> = Arc::new(CapyContentSink::new(owner, Arc::new(wayland_pen_device_info)));
        let scroll = |pos, motion, modifiers| RouterInput::Scroll {
            surface: None, position_logical: Some(pos), scale, motion, modifiers, time_ns: 40 };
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
            let momentum = ScrollMotion { source: ScrollSource::Touchpad, delta: ScrollDelta::Pixels([12., -30.]), phase };
            router.handle(scroll([800., 500.], momentum, plain), |a| { dispatch_content_action(Some(&sink), a); });
            let OwnerMsg::Scroll(content) = inbox.try_recv().unwrap() else { panic!("expected canvas scroll") };
            crate::owner_state::scroll_canvas(&mut routed, content, scale).unwrap();
            assert_eq!((routed.state().camera.zoom, routed.state().camera.translation), before,
                "{phase:?}: the canvas stops with the fingers, so a pen that lands next draws on a still canvas");
        }
        router.handle(scroll([100., 500.], ScrollMotion::wheel([0, 120]), plain), |_| panic!("chrome wheel reached the canvas"));
        assert!(matches!(ui_rx.try_recv(), Ok(ShellUiMsg::Scroll { delta_logical: [0., 48.], .. })));
        assert!(inbox.try_recv().is_err());
    }

    fn mounted_edge_gesture(router: &mut ctk_runtime::router::InputRouter, session: &mut layer_ui::UiSession<TestDummyRenderer>,
        viewport: [f32; 2], start: [f32; 2]) -> Vec<(crate::owner_state::CanvasTouch, layer_ui::InputReply)> {
        use ctk_runtime::router::{dispatch_content_action, ContentEventSink, InputTimestamp, RouterInput, TouchInput};
        let (owner, inbox) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let sink: Arc<dyn ContentEventSink> = Arc::new(CapyContentSink::new(owner, Arc::new(wayland_pen_device_info)));
        let mut samples = Vec::new();
        for (phase, dx, ms) in [(ctk::PointerPhase::Down, 0., 1), (ctk::PointerPhase::Move, 48., 20), (ctk::PointerPhase::Up, 64., 180)] {
            router.handle(RouterInput::Touch { scale: 1., contacts: vec![TouchInput { slot: 0, surface: None, phase, position_logical: Some([start[0] + dx, start[1]]), press_grant: None, time: InputTimestamp::same(ms * 1_000_000) }] }, |a| { dispatch_content_action(Some(&sink), a); });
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
            before_ack.iter().any(|a| matches!(a, UiAction::Layer { action: LayerAction::SelectRow { id, extend: false, toggle: false } } if *id == layer_a)),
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
            after_ack.iter().any(|a| matches!(a, UiAction::Layer { action: LayerAction::SelectRow { id, extend: false, toggle: false } } if *id == layer_b)),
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
        let post_zen = click(blend_pixel, 400);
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
        let mut content = Vec::new();
        router.handle(RouterInput::PointerMove { buttons: None, position_logical: wedge, scale: 1.0, modifiers: mods, time: InputTimestamp::same(500) },
            |a| content.push(a));
        router.handle(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0,
            modifiers: mods, press_grant: None, time: InputTimestamp::same(505) }, |a| content.push(a));
        router.handle(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0,
            modifiers: mods, press_grant: None, time: InputTimestamp::same(510) }, |a| content.push(a));
        sync_only();
        let (_seq_preview, hits_preview) = take_latest_scene();
        let transient = hits_preview.scene.hit_regions.1.expect("actual stationary wedge opens the nonmodal preview");
        let canvas = [viewport[0] * 0.5, viewport[1] * 0.5];
        assert!(!transient.contains(canvas) && !hits_preview.scene.hit_regions.opaque_at(canvas));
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
        assert!(hits_dismissed.scene.hit_regions.1.is_none(), "the actual app closed the preview on the outside Down");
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

        router.handle(RouterInput::Scroll { surface: None, position_logical: Some(pos), scale: 1.,
            motion: ctk_runtime::router::ScrollMotion::pixels(ctk_runtime::router::ScrollSource::Touchpad, [0., delta]),
            modifiers: mods, time_ns: 20 }, |_| {});
        for msg in staged_rx.try_iter() { ui_tx.send(UiMsg::from(msg)).unwrap(); }
        sync();
        let (scroll_id, offset) = router_comp_rx.try_iter().find_map(|msg| match msg {
            CompMsg::ScrollTo { scene_seq, id, offset_y, .. } if scene_seq == seq_a => Some((id, offset_y)),
            _ => None,
        }).expect("actual input router direct-scroll request");
        assert_eq!(offset, delta);
        assert_eq!(shared.ui.presented_hits().scroll_offsets.iter().find_map(|(key, offset)| frame.direct_scroll_targets.iter().any(|target| target.scroll_id == scroll_id && target.key == *key).then_some(*offset)), Some(0.));

        let mut routed = Vec::new();
        for pressed in [true, false] {
            router.handle(RouterInput::PointerButton { button: MouseButton::Primary, pressed, scale: 1., modifiers: mods, press_grant: None, time: InputTimestamp::same(if pressed { 30 } else { 31 }) }, |a| routed.push(a));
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
            CapyAction(OwnerMsg::DispatchAsync { action: UiAction::Layer { action: LayerAction::SelectRow { id, extend: false, toggle: false } }, .. }) => Some(id),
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
            delivered.iter().any(|a| matches!(a, UiAction::Layer { action: LayerAction::SelectRow { id, extend: false, toggle: false } } if *id == layer_a)),
            "queued Down(A) overtaken by ScenePresented(B) must select layer A ({layer_a}), got {delivered:?}"
        );
        assert!(
            !delivered.iter().any(|a| matches!(a, UiAction::Layer { action: LayerAction::SelectRow { id, extend: false, toggle: false } } if *id == layer_b)),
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

        let post_zen_actions = stage_click(blend_pixel, 600);
        assert!(
            post_zen_actions.iter().any(|a| matches!(a, RouterAction::ContentPointer { phase: PointerPhase::Down, .. })),
            "fresh Down after Zen presentation must route to canvas content"
        );

        ui_tx.send(UiMsg::Shutdown).unwrap();
        ui_handle.join();
    }

    fn make_test_session_and_snap() -> (layer_ui::UiSession<TestDummyRenderer>, UiSnapshot) {
        let mut session = layer_ui::UiSession::blank_localized(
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

        let mut session = layer_ui::UiSession::blank_localized(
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
        let (owner, rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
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
                pos: at(step), viewport: vp, modifiers: Default::default(), press_grant: None, presentation: None, input_ns: t, now_ns: t });
            app.build_scene(vp, 1., t)
        };
        for step in 0..3 { drag(if step == 0 { PointerPhase::Down } else { PointerPhase::Move }, step); }
        rx.try_iter().for_each(drop);
        let revision = chrome.latest().revision;
        for step in 3..9 {
            let overview = resized(drag(PointerPhase::Move, step));
            assert!(overview.is_none() && chrome.latest().revision == revision && !rx.try_iter().any(|m| matches!(m, OwnerMsg::ChromeChanged)),
                "moving the Navigator must neither wait on a canvas frame nor re-render its overview (step {step})");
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
            modifiers: Default::default(), press_grant: None, presentation: None, input_ns: t_sw, now_ns: t_sw,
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
                modifiers: Default::default(), press_grant: None, presentation: None, input_ns: t, now_ns: t,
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
            modifiers: Default::default(), press_grant: None, presentation: None, input_ns: t_rel, now_ns: t_rel,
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
        let mut max_anim_build_ms = 0.0f64;
        for step in 0..80u64 {
            let t = t0 + step * 8_000_000;
            let frame_start = std::time::Instant::now();
            let built = app.build_scene(vp, scale, t);
            let build_ms = frame_start.elapsed().as_secs_f64() * 1000.0;
            let nav = set_nav(&built);
            if built.animating {
                saw_animating = true;
                max_anim_build_ms = max_anim_build_ms.max(build_ms);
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
        assert!(max_anim_build_ms < 25.0, "animated drawer frame build exceeded debug budget: {max_anim_build_ms:.2} ms");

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
            pos: start, viewport: vp, modifiers: Default::default(), press_grant: None, presentation: None,
            input_ns: t_drag, now_ns: t_drag,
        });
        let _ = app.build_scene(vp, scale, t_drag);
        for step in 1..=20u64 {
            let t = t_drag + step * 16_000_000;
            app.handle_input(AppInput::Pointer {
                phase: PointerPhase::Move, source: ctk::PointerSource::Mouse { button: MouseButton::Primary },
                pos: [start[0], start[1] - step as f32 * 3.0], viewport: vp, modifiers: Default::default(),
                press_grant: None, presentation: None, input_ns: t, now_ns: t,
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
            press_grant: None, presentation: None, input_ns: t_up, now_ns: t_up,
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
            let input = DropInput { phase, surface: None, position_logical: at, kinds: DataKinds::FILES, payload, feedback: feedback.clone(), time_ns: t as u64 };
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
        let (owner, rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let chrome = Arc::new(CapyChrome::default());
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, chrome.clone());
        let (vp, scale) = ([1129., 706.], 1.7);
        let change = session.set_viewport(vp, [1920, 1200]).unwrap();
        let mut snap = Arc::new(snap.publish_session(&mut session, change, 0));
        app.notify(AppEvent::Snapshot { snapshot: snap.clone(), now_ns: 1 });
        app.build_scene(vp, scale, 1);
        let bridged = |chrome: &CapyChrome| !chrome.latest().pixels.as_ref().unwrap().backdrops.triangles.is_empty();
        assert!(bridged(&chrome), "the open right column joins its rail with still glass");
        let layout = app.host.resolved_layout().unwrap();
        let edge = layout.work_area.x + layout.work_area.width;
        let divider = layout.dividers.iter().filter(|d| d.band)
            .min_by(|a, b| (a.bounds.x - edge).abs().total_cmp(&(b.bounds.x - edge).abs())).unwrap().bounds;
        let start = [divider.x + divider.width * 0.5, divider.y + divider.height * 0.5];
        let mut drag = |phase, step: u64| {
            let t = (step + 1) * 8_000_000;
            let outcome = app.handle_input(AppInput::Pointer { phase, source: ctk::PointerSource::Mouse { button: MouseButton::Primary },
                pos: [start[0] - 7.3 * step as f32, start[1]], viewport: vp, modifiers: Default::default(), press_grant: None,
                presentation: None, input_ns: t, now_ns: t });
            for op in outcome.ops {
                let OutcomeOp::Action(CapyAction(OwnerMsg::DispatchAsync { action, seq, .. })) = op else { continue };
                let change = session.dispatch(action).unwrap();
                snap = Arc::new(snap.publish_session(&mut session, change, seq));
                app.notify(AppEvent::Snapshot { snapshot: snap.clone(), now_ns: t });
            }
            app.build_scene(vp, scale, t);
            app.build_scene(vp, scale, t + 4_000_000);
            app.host.resolved_layout().unwrap().work_area.width
        };
        let mut width = drag(PointerPhase::Down, 0);
        for step in 1..3 { width = drag(PointerPhase::Move, step); }
        rx.try_iter().for_each(drop);
        let revision = chrome.latest().revision;
        for step in 3..12 {
            let resized = drag(PointerPhase::Move, step);
            assert!(resized < width, "the column follows the contact (step {step})");
            width = resized;
            assert!(chrome.latest().revision == revision && !rx.try_iter().any(|m| matches!(m, OwnerMsg::ChromeChanged)),
                "resizing the column must not wait on a canvas frame (step {step})");
        }
        drag(PointerPhase::Up, 12);
        assert!(chrome.latest().revision > revision && bridged(&chrome), "the settled column hands its still glass back to the canvas");
    }

    #[test]
    fn real_workspace_scene_publishes_the_exact_theme_and_scale_epoch() {
        let (_session, mut snap) = make_test_session_and_snap();
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let chrome = Arc::new(CapyChrome::default());
        let gate = Arc::new(ctk_runtime::state::CanvasGeometryGate::default());
        chrome.bind_gate(gate.clone());
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, chrome.clone());
        app.env_dark_override = None;
        let settings = Arc::make_mut(&mut snap.settings);
        settings.palette = settings.palette_for(layer_ui::Theme::Light);
        settings.theme = layer_ui::Theme::Light;
        let viewport = [1400.0, 900.0];
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 1 });
        let first = app.build_scene(viewport, 1.0, 1).canvas_chrome_revision;
        assert_ne!(first, 0);
        assert_eq!(gate.requested().chrome, first);
        assert_eq!(chrome.latest().pixels.as_ref().unwrap().surround, snap.settings.palette.surround_linear);
        assert_eq!(app.build_scene(viewport, 1.0, 1).canvas_chrome_revision, first);
        let settings = Arc::make_mut(&mut snap.settings);
        settings.palette = settings.palette_for(layer_ui::Theme::Dark);
        settings.theme = layer_ui::Theme::Dark;
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 2 });
        let dark = app.build_scene(viewport, 1.0, 2).canvas_chrome_revision;
        assert!(dark > first);
        assert_eq!(chrome.latest().pixels.as_ref().unwrap().surround, snap.settings.palette.surround_linear);
        let scaled = app.build_scene(viewport, 2.0, 3).canvas_chrome_revision;
        assert!(scaled > dark);
        let published = chrome.latest();
        assert_eq!(published.revision, scaled);
        assert_eq!(published.pixels.as_ref().unwrap().backdrops.scale, 2.0);
        assert_eq!(gate.requested().chrome, scaled);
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
                presentation: None, input_ns: now_ns, now_ns,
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
            action: UiAction::SetToolSetting { id, value }, ..
        })) if id == "size" && *value == 38.0)));
        assert!(!app.ime_state().enabled && !focus.load(Ordering::Acquire));
        assert!(app.handle_input(AppInput::ContentFocus { now_ns: 6 }).ops.is_empty());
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
        let _ = app.build_scene([1400.0, 900.0], 1.0, 0);

        let first = app.notify(AppEvent::TextureReady {
            key: brush_swatch_key(1, 128, 32, 10),
            texture_id: TextureNamespace::BrushSwatch.texture_base(),
        });
        assert!(first.dirty.rebuild);
        let same = app.notify(AppEvent::TextureReady {
            key: brush_swatch_key(1, 128, 32, 10),
            texture_id: TextureNamespace::BrushSwatch.texture_base(),
        });
        assert!(!same.dirty.rebuild);
        let edited_same_size = app.notify(AppEvent::TextureReady {
            key: brush_swatch_key(1, 128, 32, 11),
            texture_id: TextureNamespace::BrushSwatch.texture_base(),
        });
        assert!(edited_same_size.dirty.rebuild);
        let reused_slot = app.notify(AppEvent::TextureReady {
            key: brush_swatch_key(2, 128, 32, 12),
            texture_id: TextureNamespace::BrushSwatch.texture_base(),
        });
        assert!(reused_slot.dirty.rebuild);
        let reuploaded_evicted = app.notify(AppEvent::TextureReady {
            key: brush_swatch_key(1, 128, 32, 11),
            texture_id: TextureNamespace::BrushSwatch.texture_base() + 1,
        });
        assert!(reuploaded_evicted.dirty.rebuild);

        let wf_without_panel = app.notify(AppEvent::TextureReady {
            key: waveform_key(256, 256, k_data),
            texture_id: TextureNamespace::Waveform.texture_base(),
        });
        assert!(!wf_without_panel.dirty.rebuild);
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
        let ready_a = app.notify(AppEvent::TextureReady {
            key: TextureKey { namespace: TextureNamespace::StrokePad.id(), id: token_a, sub_id: 0, revision: 0 },
            texture_id: tex_a,
        });
        assert!(ready_a.dirty.rebuild);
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

        let stale = app.notify(AppEvent::TextureReady {
            key: TextureKey { namespace: TextureNamespace::StrokePad.id(), id: token_a, sub_id: 0, revision: 0 },
            texture_id: tex_a,
        });
        assert!(!stale.dirty.rebuild, "brush A's in-flight stroke mask must not land under brush B");

        let fresh = app.notify(AppEvent::TextureReady {
            key: TextureKey { namespace: TextureNamespace::StrokePad.id(), id: token_b, sub_id: 0, revision: 0 },
            texture_id: tex_a + 1,
        });
        assert!(fresh.dirty.rebuild, "brush B's stroke mask lands under brush B");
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
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 1 });
        let first = app.build_scene(viewport, 1.0, 1);
        for CapyAction(msg) in first.actions {
            if let OwnerMsg::DispatchAsync { action: action @ UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Measure { .. } }, .. } = msg {
                let c = session.dispatch(action).unwrap();
                seq += 1;
                snap = snap.publish_session(&mut session, c, seq);
                let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 2 });
            }
        }

        let tile_requests = |actions: &[CapyAction]| -> Vec<layer_ui_app::TileImageRequest> {
            actions.iter().flat_map(|CapyAction(msg)| match msg {
                OwnerMsg::RequestTileImages(reqs) => reqs.clone(),
                _ => Vec::new(),
            }).collect()
        };

        let frame = app.build_scene(viewport, 1.0, 3);
        let visible = tile_requests(&frame.actions);
        assert!(!visible.is_empty(), "visible tip tiles must be requested");
        assert!(visible.len() < 150, "offscreen tip tiles must not be requested (requested {})", visible.len());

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
        let offscreen_id = &snap.brush_settings.as_ref().unwrap().tip_well.as_ref().unwrap().tiles.last().unwrap().id;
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
        snap.gallery = Arc::new(layer_ui::gallery::GalleryView {
            screen,
            path: vec![layer_ui::gallery::GalleryPathSegment { label: "Drawings".into(), link: None }],
            items: vec![item],
            active_drawing: Some(entry),
            active_canvas_size: Some([1920, 1080]),
            can_return_to_canvas: true,
            ..Default::default()
        });

        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 1_000_000_000 });
        let _ = app.build_scene(viewport, 1.0, 1_000_000_000);
        (app, snap)
    }

    #[test]
    fn the_opening_picture_stays_resident_until_the_canvas_takes_over() {
        use layer_ui::gallery::ScreenMode;
        let viewport = [1280.0, 860.0];
        let (mut app, mut snap) = single_drawing_app(viewport, ScreenMode::Gallery);
        let grid = app.gallery_thumbs.clone();
        assert_eq!(grid.len(), 1);
        Arc::make_mut(&mut snap.gallery).screen = ScreenMode::Canvas;
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 2_000_000_000 });
        let held = app.build_scene(viewport, 1.0, 3_000_000_000);
        assert!(held.animating);
        assert_eq!(app.gallery_thumbs, grid);
        app.host.note_canvas_ready(3_000_000_000);
        app.build_scene(viewport, 1.0, 4_000_000_000);
        assert!(app.gallery_thumbs.is_empty());
    }

    #[test]
    fn query_inventory_crossing_screen_switch_settle_requests_rebuild() {
        let viewport = [1280.0_f32, 860.0_f32];
        let (mut app, mut snap) = single_drawing_app(viewport, layer_ui::gallery::ScreenMode::Canvas);
        let close_start = 2_000_000_000u64;
        let close_end = close_start + layer_ui_kit::CAPY_METRICS.motion.shared_element().close.as_nanos() as u64;
        Arc::make_mut(&mut snap.gallery).screen = layer_ui::gallery::ScreenMode::Gallery;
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
        let mut session = layer_ui::UiSession::blank_localized(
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
            None => UiSnapshot::from_state(session.state(), change, seq),
        };
        Arc::new(snap)
    }

    fn outcome_ui_actions(outcome: layer_ui_app::UiEventOutcome) -> Vec<UiAction> {
        outcome.ops.into_iter().filter_map(|op| match op {
            layer_ui_app::AppOutputOp::Action(layer_ui_app::SessionCommand::Ui(action)) => Some(action),
            _ => None,
        }).collect()
    }

    #[test]
    fn liquify_amount_slider_previews_cancels_and_commits_once_with_focus_before_contact() {
        use layer_ui::{BrushSettingsAction, CommandId, ContactPhase};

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
        let contact_idx = down_actions.iter().position(|a| matches!(a, UiAction::ToolbarEdit { action, .. } if matches!(action.as_ref(), UiAction::ToolSettingContact { id, phase: ContactPhase::Down, .. } if id == "liquify_amount")));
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
                UiAction::ToolbarEdit { context, action }
                if context.layer == Some(layer_a) && matches!(action.as_ref(), UiAction::Invoke { command: CommandId::LiquifyReset })
            )),
            "clicking Reset Liquify on layer A's presented frame must carry layer A's ToolbarContext: {stale_actions:?}"
        );
        for action in stale_actions {
            if matches!(action, UiAction::ToolbarEdit { .. }) {
                assert!(session.dispatch(action).is_err(), "stale layer A Reset Liquify must be rejected while layer B is selected");
            } else {
                session.dispatch(action).unwrap();
            }
        }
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
        use ctk_scene::{DisplayList, DrawCmd, EffectId, GlassMode, PixelRect, Radii, Size, TransformId, TransformTree};
        use layer_canvas_host::composed::ComposedLayer;

        let gpu = CapyGpuFactory(layer_canvas_host::platform::CanvasPlatform::test())
            .create_headless(&layer_canvas_host::platform::CanvasPlatform::test().create_instance())
            .expect("headless gpu");
        let make_tex = |w: u32, h: u32| gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("composed adapter test"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format: ctk_render::CHROME_FORMAT, usage: ctk_render::CHROME_USAGE, view_formats: &[],
        });
        let tex0 = make_tex(128, 64);
        let tex1 = make_tex(128, 64);

        let chrome = Arc::new(CapyChrome::default());
        let (_ui_slot, _, _) = test_ui_channel();
        let (owner_tx, owner_rx) = crate::owner::owner_channel(_ui_slot.waker.clone());
        let mut publisher = ChromePublisher { chrome: Arc::clone(&chrome), owner: owner_tx };

        let mut list = DisplayList::new(Size::new(128., 64.), 1.);
        list.push(DrawCmd::GlassPath {
            rect: Rect::new(40., 8., 16., 16.), origin: [40., 8.],
            path: Arc::new(PathMask { fill: Vec::new(), subtract: Vec::new() }),
            backdrop: Some(Arc::from([MaskTriangle { points: [0., 0., 16., 0., 16., 16.], exterior: 7 }])),
            tint: [0.9, 0.9, 0.9, 1.0], contrast: None, mode: GlassMode::StillContentBlur,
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
        let rect_a = StillBackdropRect { rect: Rect::new(4., 4., 32., 48.), radii: Radii::uniform(8.), shape: ShapeKind::Squircle, contrast: None };
        let (rev1, backdrop1) = publisher.publish(ChromePixels {
            backdrops: ScaledStillBackdrops::from_scene(1., vec![rect_a], &scene),
            full_cache: false, surround: [0.1, 0.2, 0.3, 1.0], blur,
        }, doc_a);
        assert_eq!(rev1, 1);

        let composed = Arc::new(ctk_render::ComposedChrome::default());
        composed.compose(Arc::new(|| {}));
        chrome.bind_composed(Arc::clone(&composed));
        owner_rx.try_iter().for_each(drop);
        composed.set_textures([tex0.clone(), tex1.clone()]);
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
            &tex0, 1, [128, 64], 1.0, 0.0, None, &[], Vec::new(), fallbacks,
            backdrop1, vec![PixelRect { x: 4, y: 4, width: 32, height: 48 }], doc_a,
        );

        let mut last_backdrop = None;
        for i in 0..36u32 {
            let next_rect = StillBackdropRect { rect: Rect::new(i as f32, 0., 20., 20.), radii: Radii::uniform(4.), shape: ShapeKind::Squircle, contrast: None };
            let (_, next_bd) = publisher.publish(ChromePixels {
                backdrops: ScaledStillBackdrops { scale: 1., rects: vec![next_rect], triangles: Vec::new() },
                full_cache: false, surround: [0.9, 0.9, 0.9, 1.0], blur,
            }, doc_b);
            last_backdrop = next_bd;
        }
        assert!(
            !owner_rx.try_iter().any(|m| matches!(m, OwnerMsg::ChromeChanged)),
            "composed mode must deliver chrome changes via ComposedChrome without waking owner with ChromeChanged"
        );

        let held = adapter.latest().expect("frame 1 from ComposedUi after 36 newer publisher requests");
        let held_again = adapter.latest().expect("second poll of unchanged frame 1");
        let held_state = held.chrome.as_ref().expect("held frame 1 must keep its strong ComposedChromeState after 36 newer publishes");
        assert!(
            Arc::ptr_eq(held_state, held_again.chrome.as_ref().unwrap()),
            "repeated latest() polls on an unchanged frame must reuse the cached ComposedChromeState instead of rebuilding masks"
        );
        assert_eq!(held_state.revision, 1);
        assert_eq!(held.sampled_document, doc_a);
        assert_eq!(held_state.surround, [0.1, 0.2, 0.3, 1.0]);
        assert_eq!(held_state.backdrops.len(), 2, "frame 1 keeps both triangle bridge and rounded panel masks");
        assert!(held_state.full_cache, "non-empty backdrop_demand requests full_cache");
        assert_eq!(held.glass_fallbacks.len(), 2, "ComposedUi maps both rounded and triangle fallbacks");

        composed.publish(&tex1, 1, [128, 64], 1.0, 0.0, None, &[], Vec::new(), Vec::new(), last_backdrop, Vec::new(), doc_b);
        let newest = adapter.latest().expect("latest frame after publishing rev 37");
        let newest_state = newest.chrome.as_ref().unwrap();
        assert_eq!(newest_state.revision, 37);
        assert_eq!(newest.sampled_document, doc_b);
        assert!(!newest_state.full_cache, "empty backdrop_demand clears full_cache");

        let slot = Arc::new(Mutex::new(None));
        let source = PublishedBackdropSource(Arc::clone(&slot));
        assert_eq!(source.revision(), 0);
        assert!(source.latest().is_none());

        *slot.lock().unwrap() = Some(PublishedBackdrop {
            texture: make_tex(32, 16),
            color_space: layer_render_wgpu::SdrSurfaceColor::Srgb,
            reprojection: layer_core::Affine::IDENTITY,
            extent: [32, 16], logical_extent: [128, 64], cache_extent: [128, 64],
            document: doc_a, geometry_epoch: 4,
            style: layer_render_wgpu::BackdropBlurStyle { levels: 3, offset: 2.9 },
            valid: vec![[0, 0, 64, 64]], revision: 9, damage: vec![[4, 4, 16, 16]],
        });
        assert_eq!(source.revision(), 9);
        let frame = source.latest().expect("published backdrop frame");
        assert!(frame.compatible(doc_a, [128, 64], 4, 3, 2.9));
        assert!(!frame.compatible(doc_b, [128, 64], 4, 3, 2.9), "wrong document must be rejected");
        assert!(!frame.compatible(doc_a, [160, 64], 4, 3, 2.9), "wrong geometry extent must be rejected");
        assert!(!frame.compatible(doc_a, [128, 64], 5, 3, 2.9), "wrong geometry epoch must be rejected");
        assert!(!frame.compatible(doc_a, [128, 64], 4, 4, 2.9), "wrong blur levels must be rejected");
        assert!(!frame.compatible(doc_a, [128, 64], 4, 3, 3.5), "wrong blur offset must be rejected");
        assert!(frame.covers(PixelRect { x: 4, y: 4, width: 32, height: 48 }));
        assert!(!frame.covers(PixelRect { x: 72, y: 4, width: 32, height: 48 }), "uncovered mask must not pass covers()");
    }

    #[test]
    fn split_mode_active_gate_retains_predecessor_for_offered_reposition_race() {
        use ctk_runtime::state::{CanvasEpoch, CanvasGeometryGate, SurfaceConfigure, test_support};
        use ctk_scene::{Radii, Rect, SceneTransaction, ShapeKind, Size};

        let chrome = Arc::new(CapyChrome::default());
        let gate = Arc::new(CanvasGeometryGate::default());
        gate.register_owner(1);
        gate.set_active(1, true);
        gate.request_geometry(1, [128, 64]);
        chrome.bind_gate(Arc::clone(&gate));

        let (slot, _, _) = test_ui_channel();
        let (owner_tx, _owner_rx) = crate::owner::owner_channel(slot.waker.clone());
        let mut publisher = ChromePublisher { chrome: Arc::clone(&chrome), owner: owner_tx };
        let doc = [7u8; 16];
        let blur = layer_ui::BlurStyle { levels: 3, offset: 2.9 };
        let pixels = |x: f32, w: f32| ChromePixels {
            backdrops: ScaledStillBackdrops {
                scale: 1.,
                rects: vec![StillBackdropRect { rect: Rect::new(x, 4., w, 40.), radii: Radii::uniform(6.), shape: ShapeKind::Squircle, contrast: None }],
                triangles: Vec::new(),
            },
            full_cache: false, surround: [0.1, 0.1, 0.1, 1.0], blur,
        };
        let cfg = SurfaceConfigure {
            generation: 1, serial: 1, size: ctk_runtime::state::SurfaceSize::Logical([128, 64]),
            scale: 1.0, resizing: false, input_ns: 0, chrome: Default::default(),
        };
        let empty = || SceneTransaction::empty(Size::new(128., 64.), 1.);

        let (rev1, _) = publisher.publish(pixels(4., 32.), doc);
        assert_eq!(rev1, 1);
        let ep1 = CanvasEpoch { geometry: 1, chrome: rev1 };
        test_support::offer_scene(&gate, cfg, ep1, 1, empty());
        assert!(gate.publish_canvas_epoch(1, ep1, [128, 64], || Ok(true)).unwrap());
        assert!(test_support::present_published(&gate).is_some());

        let (rev2, _) = publisher.publish(pixels(4., 44.), doc);
        assert_eq!(rev2, 2);
        let (rev3, _) = publisher.publish(pixels(12., 44.), doc);
        assert_eq!(rev3, 3);
        assert!(
            chrome.requests.load().pairable.iter().any(|r| r.revision == rev2),
            "reposition publish must retain its immediate predecessor even when not yet in gate.canvas_chromes()"
        );

        let (rev4, _) = publisher.publish(pixels(4., 52.), doc);
        assert_eq!(rev4, 4);
        let ep4 = CanvasEpoch { geometry: 1, chrome: rev4 };
        test_support::offer_scene(&gate, cfg, ep4, 2, empty());
        let (rev5, _) = publisher.publish(pixels(16., 52.), doc);
        assert_eq!(rev5, 5);
        assert_eq!(gate.offered_chrome(), Some(rev4), "active gate preserves offered candidate rev 4 across reposition rev 5");
        assert_eq!(chrome.for_canvas().revision, rev4, "for_canvas must serve offered rev 4 instead of falling back to latest rev 5");
        assert!(
            gate.publish_canvas_epoch(1, ep4, [128, 64], || Ok(true)).unwrap(),
            "active gate must admit offered rev 4 served by for_canvas"
        );
        assert!(test_support::present_published(&gate).is_some());

        let ep5 = CanvasEpoch { geometry: 1, chrome: rev5 };
        test_support::offer_scene(&gate, cfg, ep5, 3, empty());
        assert_eq!(chrome.for_canvas().revision, rev5);
        assert!(gate.publish_canvas_epoch(1, ep5, [128, 64], || Ok(true)).unwrap());
        assert!(test_support::present_published(&gate).is_some());
    }

    #[test]
    fn backdrop_source_replacement_invalidates_masks_and_wakes_on_same_revision_one() {
        use ctk_headless::{HeadlessRuntimePlatform, HeadlessWindowConfig, PresentationMode};
        use ctk_runtime::app::CtkAppHost;
        use ctk_runtime::pacing::NullPresentationClock;
        use ctk_runtime::platform::{BackdropSource, ShellLaunchConfig};
        use ctk_runtime::state::{ActionSink, CompMsg};
        use ctk_runtime::ui::{AppEvent, AppInput, BuiltAppScene, CtkApp, InputOutcome, NotifyOutcome};
        use ctk_scene::{ClipTree, ContrastSide, DisplayList, DrawCmd, EffectId, EffectTree, GlassContrast, GlassMode, Radii, Rect, SceneTransaction, ShapeKind, Size, TransformId, TransformTree};
        use std::time::Duration;

        struct OneMovingGlassApp {
            doc: [u8; 16],
        }
        impl CtkApp for OneMovingGlassApp {
            type Snapshot = ();
            type Query = ();
            type Action = ();
            fn initial_accessibility_tree(&self) -> accesskit::TreeUpdate {
                accesskit::TreeUpdate {
                    nodes: vec![(accesskit::NodeId(1), accesskit::Node::new(accesskit::Role::Window))],
                    tree: Some(accesskit::TreeInfo::new(accesskit::NodeId(1))),
                    tree_id: accesskit::TreeId::ROOT,
                    focus: accesskit::NodeId(1),
                }
            }
            fn handle_input(&mut self, _: AppInput) -> InputOutcome<Self::Action> { InputOutcome::default() }
            fn notify(&mut self, _: AppEvent<Self::Snapshot, Self::Query>) -> NotifyOutcome<Self::Action> {
                NotifyOutcome::default()
            }
            fn build_a11y_tree(&mut self) -> accesskit::TreeUpdate { self.initial_accessibility_tree() }
            fn build_scene(&mut self, viewport: [f32; 2], scale: f32, _: u64) -> BuiltAppScene<Self::Action> {
                let mut list = DisplayList::new(Size::new(viewport[0], viewport[1]), scale);
                list.blur_levels = 3;
                list.blur_offset = 2.9;
                list.push(DrawCmd::GlassPanel {
                    rect: Rect::new(16., 16., 96., 96.),
                    radii: Radii::uniform(8.),
                    shape: ShapeKind::Squircle,
                    tint: [0.9, 0.9, 0.9, 1.0],
                    border_color: [0.; 4],
                    border_width: 0.,
                    mode: GlassMode::MovingOwnsBlur,
                    contrast: Some(GlassContrast {
                        ink: 0.302748, side: ContrastSide::Lighter, gap: 0.475, floor: 0.04,
                        headroom: 0.6, chroma_falloff: 2.0, chroma_cut: 0.0, step: None,
                    }),
                    transform: TransformId::ROOT,
                    clip: None,
                    effect: EffectId::ROOT,
                });
                let mut transforms = TransformTree::new();
                transforms.resolve();
                let scene = SceneTransaction {
                    display_list: Arc::new(list),
                    transforms,
                    clips: ClipTree::new(),
                    effects: EffectTree::new(),
                    scrolls: ctk_scene::ScrollTree::new(),
                    hit_regions: ctk_scene::HitTestRegions::default(),
                    dirty_rects: vec![Rect::new(0., 0., viewport[0], viewport[1])],
                    full_redraw: true,
                };
                BuiltAppScene {
                    content_gesture: None,
                    scene,
                    motion: Default::default(),
                    animating: false,
                    canvas_chrome_revision: 1,
                    chrome_backdrop: Some(Arc::new(ctk_render::ChromeBackdrop {
                        revision: 1, document: self.doc, surround: [0.; 4], blur_levels: 3, blur_offset: 2.9, regions: Vec::new(),
                    })),
                    hides_content: false,
                    effects: Vec::new(),
                    ime_active: false,
                    a11y_changed: false,
                    direct_scroll_targets: Vec::new(),
                    actions: Vec::new(),
                }
            }
        }
        struct NoopSink;
        impl ActionSink<()> for NoopSink {
            fn send_action(&self, _: ()) {}
            fn on_request_close(&self) {}
        }

        struct NoopContentSink;
        impl ctk_runtime::router::ContentEventSink for NoopContentSink {
            fn on_content_event(&self, _: ctk_runtime::router::RoutedContentEvent) {}
        }

        let doc_a = [0xAA; 16];
        let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let canvas_platform = layer_canvas_host::platform::CanvasPlatform::test();
        let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
            &canvas_platform.create_instance(), &localization,
            layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance),
        )).unwrap();
        let device = gpu.factory.device().clone();
        let queue = gpu.factory.queue().clone();

        let (platform, ctrl_rx) = HeadlessRuntimePlatform::new(
            HeadlessWindowConfig::default()
                .with_initial_size([280, 280])
                .with_refresh_hz(60.0)
                .with_presentation_mode(PresentationMode::Auto)
                .with_composed_chrome(true),
        );
        let (mut host, _) = CtkAppHost::launch(
            ShellLaunchConfig { app_id: "test".into(), title: "test".into(), initial_size: [280, 280], min_size: [280, 280] },
            OneMovingGlassApp { doc: doc_a },
            Arc::new(NoopSink),
            Arc::new(CapyGpuFactory(canvas_platform)),
            Arc::new(NullPresentationClock),
            Arc::new(|| 0.0),
            platform,
        ).unwrap();
        host.bind_content_sink(Arc::new(NoopContentSink));
        let ctrl = ctrl_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let chrome_for_present = Arc::clone(&host.shared.composed_chrome);
        host.shared.composed_chrome.present_with(Arc::new(move || {
            if let Some(frame) = chrome_for_present.latest() {
                chrome_for_present.commit_configure(frame.geometry, frame.physical);
                chrome_for_present.request_feedback(frame.feedback);
            }
        }));
        host.shared.composed_chrome.open_canvas_gpu(Ok(ctk_render::CanvasGpu {
            adapter: gpu.factory.adapter().clone(), device: device.clone(), queue: queue.clone(),
        }));
        let wait_rev = |after: u64| -> u64 {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                ctrl.clock().advance_ms(17);
                ctrl.wake_wakers();
                ctrl.sync_shell();
                if let Some(f) = host.shared.composed_chrome.latest() && f.revision > after { return f.revision; }
                assert!(std::time::Instant::now() < deadline, "compositor did not publish a frame after rev {after}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let rev0 = wait_rev(0);
        let _ = host.sync_compositor(Duration::from_secs(5));
        let rev0 = host.shared.composed_chrome.latest().map_or(rev0, |f| f.revision);

        let make_backdrop = |rgba: [u8; 4], revision: u64| {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("source swap backdrop"),
                size: wgpu::Extent3d { width: 32, height: 32, depth_or_array_layers: 1 },
                mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let data: Vec<u8> = std::iter::repeat_n(rgba, 32 * 32).flatten().collect();
            queue.write_texture(
                tex.as_image_copy(), &data,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(32 * 4), rows_per_image: None },
                tex.size(),
            );
            PublishedBackdrop {
                texture: tex,
                color_space: layer_render_wgpu::SdrSurfaceColor::Srgb,
                reprojection: layer_core::Affine::IDENTITY,
                extent: [32, 32], logical_extent: [280, 280], cache_extent: [280, 280],
                document: doc_a, geometry_epoch: host.layout().geometry_epoch,
                style: layer_render_wgpu::BackdropBlurStyle { levels: 3, offset: 2.9 },
                valid: vec![[0, 0, 280, 280]], revision, damage: vec![[0, 0, 280, 280]],
            }
        };
        let read_center = |chrome: &ctk_render::ComposedChrome| -> [u8; 4] {
            let frame = chrome.latest().expect("published composed frame");
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("center readback"), size: 256, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false,
            });
            let mut enc = device.create_command_encoder(&Default::default());
            enc.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo { texture: &frame.texture, mip_level: 0, origin: wgpu::Origin3d { x: 64, y: 64, z: 0 }, aspect: wgpu::TextureAspect::All },
                wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: None } },
                wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            );
            queue.submit(Some(enc.finish()));
            let slice = buf.slice(..4);
            let (tx, rx) = mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |res| { let _ = tx.send(res); });
            let _ = device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
            rx.recv().unwrap().unwrap();
            let mapped = slice.get_mapped_range().unwrap();
            let raw: [u8; 4] = mapped[..4].try_into().unwrap();
            drop(mapped);
            buf.unmap();
            if matches!(frame.texture.format(), wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb) {
                [raw[2], raw[1], raw[0], raw[3]]
            } else {
                raw
            }
        };

        let slot_a = Arc::new(Mutex::new(Some(make_backdrop([235, 140, 26, 255], 1))));
        let src_a: Arc<dyn BackdropSource> = Arc::new(PublishedBackdropSource(Arc::clone(&slot_a)));
        let _ = host.comp_tx.send(CompMsg::SetBackdropSource(src_a));
        let rev_a = wait_rev(rev0);
        let _ = host.sync_compositor(Duration::from_secs(5));
        let rev_a = host.shared.composed_chrome.latest().map_or(rev_a, |f| f.revision);
        let px_a = read_center(&host.shared.composed_chrome);
        assert!(
            px_a[0] > px_a[2] + 15,
            "source A orange backdrop must tint moving glass warm (RGBA={px_a:?}, rev0={rev0}, rev_a={rev_a}, epoch={})",
            host.layout().geometry_epoch,
        );

        let slot_b = Arc::new(Mutex::new(None));
        let src_b: Arc<dyn BackdropSource> = Arc::new(PublishedBackdropSource(Arc::clone(&slot_b)));
        let _ = host.comp_tx.send(CompMsg::SetBackdropSource(src_b));
        let rev_empty = wait_rev(rev_a);
        let _ = host.sync_compositor(Duration::from_secs(5));
        let rev_empty = host.shared.composed_chrome.latest().map_or(rev_empty, |f| f.revision);
        let px_empty = read_center(&host.shared.composed_chrome);
        assert!(
            px_empty[0].abs_diff(px_empty[2]) <= 6,
            "replacing backdrop source while empty must invalidate A's sampled glass to neutral fallback (RGBA={px_empty:?}, rev_a={rev_a}, rev_empty={rev_empty})"
        );

        *slot_b.lock().unwrap() = Some(make_backdrop([30, 80, 235, 255], 1));
        host.shared.composed_chrome.wake_ui();
        let rev_b = wait_rev(rev_empty);
        let _ = host.sync_compositor(Duration::from_secs(5));
        let px_b = read_center(&host.shared.composed_chrome);
        assert!(
            px_b[2] > px_b[0] + 15,
            "source B starting at revision 1 must wake compositor and sample blue glass (RGBA={px_b:?}, rev_empty={rev_empty}, rev_b={rev_b})"
        );

        drop(ctrl);
        host.finish_shutdown();
    }
}
