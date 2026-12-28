use crate::formats::{app_media_type, clipboard_format};
use crate::media_preferences::{ApplyPreference, MEDIA_PREFERENCES};
use ctk_runtime::services::{
    AppData, ClipboardSource, Completion, DataKinds, DataPayload, FileChoice, FileChooserRequest,
    Pending, PlatformServices, ServiceError, SystemSettings, SystemSettingsSource,
};
use std::sync::{Arc, Mutex};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

pub struct WebServices {
    settings: Arc<SystemSettingsSource>,
    app_types: Mutex<Vec<&'static str>>,
}

impl WebServices {
    pub fn new(languages: Vec<String>) -> Self {
        let window = web_sys::window();
        let queries: Vec<_> = MEDIA_PREFERENCES.into_iter()
            .filter_map(|(media, apply)| Some((window.as_ref()?.match_media(media).ok()??, apply)))
            .collect();
        let mut initial = SystemSettings { languages, ..SystemSettings::default() };
        for (query, apply) in &queries { apply(&mut initial, query.matches()); }
        #[expect(clippy::arc_with_non_send_sync, reason = "The browser runs the app, its loops and its GPU on one thread")]
        let settings = Arc::new(SystemSettingsSource::new(initial));
        for (query, apply) in queries { follow_media_preference(query, apply, &settings); }
        Self { settings, app_types: Mutex::default() }
    }
}

fn follow_media_preference(query: web_sys::MediaQueryList, apply: ApplyPreference, settings: &Arc<SystemSettingsSource>) {
    let (watched, source) = (query.clone(), settings.clone());
    let changed = Closure::<dyn FnMut()>::new(move || {
        let mut next = SystemSettings::clone(&source.current());
        apply(&mut next, watched.matches());
        source.publish(next);
    });
    query.set_onchange(Some(changed.as_ref().unchecked_ref()));
    changed.forget();
}

fn clipboard() -> Result<JsValue, ServiceError> {
    let navigator = web_sys::window().ok_or(ServiceError::Unsupported)?.navigator();
    js_sys::Reflect::get(&navigator, &"clipboard".into()).ok().filter(|clipboard| !clipboard.is_undefined()).ok_or(ServiceError::Unsupported)
}

fn failed(error: JsValue) -> ServiceError {
    let name = js_sys::Reflect::get(&error, &"name".into()).ok().and_then(|name| name.as_string()).unwrap_or_default();
    match name.as_str() {
        "NotAllowedError" | "SecurityError" => ServiceError::Denied,
        _ => ServiceError::Failed(js_sys::Reflect::get(&error, &"message".into()).ok().and_then(|m| m.as_string()).unwrap_or(name)),
    }
}

async fn promised(target: &JsValue, name: &str, args: &[&JsValue]) -> Result<JsValue, JsValue> {
    let function: js_sys::Function = js_sys::Reflect::get(target, &name.into())?.dyn_into()?;
    let result = match args {
        [] => function.call0(target)?,
        [first, ..] => function.call1(target, first)?,
    };
    JsFuture::from(result.dyn_into::<js_sys::Promise>()?).await
}

async fn blob_bytes(blob: JsValue) -> Result<Vec<u8>, JsValue> {
    let blob: web_sys::Blob = blob.dyn_into()?;
    let buffer = JsFuture::from(blob.array_buffer()).await?;
    Ok(js_sys::Uint8Array::new(&buffer).to_vec())
}

async fn read(accept: DataKinds, app_types: Vec<&'static str>) -> Result<Option<DataPayload>, ServiceError> {
    let items = js_sys::Array::from(&promised(&clipboard()?, "read", &[]).await.map_err(failed)?);
    let mut payload = DataPayload::default();
    for item in items.iter() {
        let types = js_sys::Array::from(&js_sys::Reflect::get(&item, &"types".into()).unwrap_or_default());
        for kind in types.iter().filter_map(|kind| kind.as_string()) {
            let app = app_media_type(&kind, &app_types).filter(|_| accept.contains(DataKinds::APP) && payload.app.is_none());
            let png = accept.contains(DataKinds::PNG) && kind == "image/png" && payload.png.is_none();
            let svg = accept.contains(DataKinds::SVG) && kind == "image/svg+xml" && payload.svg.is_none();
            let text = accept.contains(DataKinds::TEXT) && kind == "text/plain" && payload.text.is_none();
            if app.is_none() && !png && !svg && !text { continue; }
            let bytes = blob_bytes(promised(&item, "getType", &[&JsValue::from_str(&kind)]).await.map_err(failed)?).await.map_err(failed)?;
            match app {
                Some(media_type) => payload.app = Some(AppData { media_type, bytes: bytes.into() }),
                None if png => payload.png = Some(bytes.into()),
                None if svg => payload.svg = Some(bytes.into()),
                None => payload.text = String::from_utf8(bytes).ok(),
            }
        }
    }
    Ok((!payload.kinds().is_empty()).then_some(payload))
}

fn blob(bytes: &[u8], media_type: &str) -> Result<web_sys::Blob, JsValue> {
    let options = web_sys::BlobPropertyBag::new();
    options.set_type(media_type);
    web_sys::Blob::new_with_u8_array_sequence_and_options(&js_sys::Array::of1(&js_sys::Uint8Array::from(bytes)), &options)
}

async fn write(payload: DataPayload) -> Result<(), ServiceError> {
    let entries = js_sys::Object::new();
    let put = |format: String, bytes: &[u8], media_type: &str| -> Result<(), ServiceError> {
        js_sys::Reflect::set(&entries, &format.into(), &blob(bytes, media_type).map_err(failed)?.into()).map(drop).map_err(failed)
    };
    if let Some(png) = &payload.png { put("image/png".into(), png, "image/png")?; }
    if let Some(text) = &payload.text { put("text/plain".into(), text.as_bytes(), "text/plain")?; }
    if let Some(app) = &payload.app { put(clipboard_format(app.media_type), &app.bytes, app.media_type)?; }
    let constructor: js_sys::Function = js_sys::Reflect::get(&js_sys::global(), &"ClipboardItem".into())
        .ok().and_then(|value| value.dyn_into().ok()).ok_or(ServiceError::Unsupported)?;
    let item = js_sys::Reflect::construct(&constructor, &js_sys::Array::of1(&entries)).map_err(failed)?;
    promised(&clipboard()?, "write", &[&js_sys::Array::of1(&item).into()]).await.map(drop).map_err(failed)
}

fn open_link(uri: &str) -> Result<(), ServiceError> {
    let window = web_sys::window().ok_or(ServiceError::Unsupported)?;
    window.open_with_url_and_target_and_features(uri, "_blank", "noopener,noreferrer").map(drop).map_err(failed)
}

impl PlatformServices for WebServices {
    fn choose_files(&self, request: FileChooserRequest, done: Completion<FileChoice>) -> Pending {
        crate::files::choose(request, done);
        Pending::done()
    }

    fn clipboard_kinds(&self, source: ClipboardSource) -> DataKinds {
        match source {
            ClipboardSource::Clipboard => DataKinds::PNG | DataKinds::SVG | DataKinds::TEXT | DataKinds::APP,
            ClipboardSource::Primary => DataKinds::empty(),
        }
    }

    fn read_clipboard(&self, source: ClipboardSource, accept: DataKinds, done: Completion<Option<DataPayload>>) -> Pending {
        let app_types = self.app_types.lock().unwrap().clone();
        wasm_bindgen_futures::spawn_local(async move {
            done(match source {
                ClipboardSource::Clipboard => read(accept, app_types).await,
                ClipboardSource::Primary => Err(ServiceError::Unsupported),
            });
        });
        Pending::done()
    }

    fn write_clipboard(&self, source: ClipboardSource, payload: DataPayload, done: Completion<()>) {
        if let Some(app) = &payload.app {
            let mut known = self.app_types.lock().unwrap();
            if !known.contains(&app.media_type) { known.push(app.media_type); }
        }
        wasm_bindgen_futures::spawn_local(async move {
            done(match source {
                ClipboardSource::Clipboard => write(payload).await,
                ClipboardSource::Primary => Err(ServiceError::Unsupported),
            });
        });
    }

    fn open_uri(&self, uri: &str, done: Completion<()>) { done(open_link(uri)); }

    fn capabilities(&self) -> ctk_runtime::services::ServiceCapabilities {
        let share_files = web_sys::window().is_some_and(|w| {
            let nav: JsValue = w.navigator().into();
            js_sys::Reflect::get(&nav, &"share".into()).ok().is_some_and(|v| v.is_function())
                && js_sys::Reflect::get(&nav, &"canShare".into()).ok().is_some_and(|v| v.is_function())
        });
        let picker = |name: &str| web_sys::window().is_some_and(|w| {
            let win: JsValue = w.into();
            js_sys::Reflect::get(&win, &name.into()).ok().is_some_and(|v| v.is_function())
        });
        let save_picker = picker("showSaveFilePicker");
        ctk_runtime::services::ServiceCapabilities {
            share_files, folder_picker: picker("showDirectoryPicker"), save_picker_empties_file: save_picker, saves_download: !save_picker, ..Default::default()
        }
    }

    fn has_user_activation(&self) -> bool {
        let Some(window) = web_sys::window() else { return true };
        let activation = js_sys::Reflect::get(&window.navigator(), &"userActivation".into()).unwrap_or(JsValue::UNDEFINED);
        activation.is_undefined() || js_sys::Reflect::get(&activation, &"isActive".into()).ok().and_then(|active| active.as_bool()).unwrap_or(true)
    }

    fn download_target(&self, name: &str) -> Option<ctk_runtime::services::FileHandle> { Some(crate::files::download_target(name.to_owned())) }

    fn share_files(&self, files: Vec<ctk_runtime::services::FileHandle>, done: Completion<()>) {
        crate::files::share(files, done);
    }

    fn reconnect_folder_token(&self, token: &str, done: Completion<bool>) {
        crate::files::reconnect_directory(token.to_owned(), done);
    }

    fn release_folder_access(&self, token: &str) {
        crate::files::forget_directory(token.to_owned());
    }

    fn system_settings(&self) -> &SystemSettingsSource { &self.settings }
}
