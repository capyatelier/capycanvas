use crate::*;
use serde::Serialize;
use wasm_bindgen::prelude::*;

fn serialize(value: &impl Serialize) -> Result<JsValue, JsValue> {
    value
        .serialize(
            &serde_wasm_bindgen::Serializer::new()
                .serialize_large_number_types_as_bigints(true)
                .serialize_maps_as_objects(true),
        )
        .map_err(Into::into)
}

#[derive(Default)]
struct BrowserSignals { channel: Option<JsValue>, queue: Vec<OwnerSignal>, _cb: Option<Closure<dyn FnMut(JsValue)>> }
impl Drop for BrowserSignals {
    fn drop(&mut self) {
        if let Some(ch) = self.channel.take() {
            let _ = (js_sys::Reflect::set(&ch, &"onmessage".into(), &JsValue::NULL), js_fn(&ch, "close").map(|f| f.call0(&ch)));
        }
    }
}
fn js_fn(obj: &JsValue, name: &str) -> Option<js_sys::Function> { js_sys::Reflect::get(obj, &name.into()).ok()?.dyn_into().ok() }
struct AbortOnDrop(web_sys::AbortController);
impl Drop for AbortOnDrop {
    fn drop(&mut self) { self.0.abort(); }
}
#[derive(Clone)]
pub struct BrowserStore(js_sys::Function, std::rc::Rc<std::cell::RefCell<BrowserSignals>>, js_sys::Function);
impl BrowserStore {
    pub fn new(execute: js_sys::Function, observe_owner: js_sys::Function) -> Self { Self(execute, Default::default(), observe_owner) }
    fn channel(s: &mut BrowserSignals) -> Option<JsValue> {
        if s.channel.is_none() { s.channel = js_sys::Reflect::construct(&js_fn(&js_sys::global(), "BroadcastChannel")?, &js_sys::Array::of1(&"capy-workspace-signals".into())).ok(); }
        s.channel.clone()
    }
}
impl WorkspaceStore for BrowserStore {
    fn watch_signals(&self, _: &Owner, wake: std::sync::Arc<dyn Fn() + Send + Sync>) {
        let mut s = self.1.borrow_mut();
        let Some(ch) = s._cb.is_none().then(|| Self::channel(&mut s)).flatten() else { return; };
        let sink = std::rc::Rc::downgrade(&self.1);
        let cb = Closure::<dyn FnMut(JsValue)>::new(move |ev: JsValue| {
            if let Ok(d) = js_sys::Reflect::get(&ev, &"data".into()) && let Ok(t) = js_sys::JSON::stringify(&d)
                && let Some(j) = t.as_string() && let Ok(sig) = serde_json::from_str::<OwnerSignal>(&j)
                && let Some(sink) = sink.upgrade() { sink.borrow_mut().queue.push(sig); wake(); }
        });
        if js_sys::Reflect::set(&ch, &"onmessage".into(), cb.as_ref().unchecked_ref()).is_ok() { s._cb = Some(cb); }
    }
    fn drain_signals(&self, _: &Owner) -> Vec<OwnerSignal> { std::mem::take(&mut self.1.borrow_mut().queue) }
    fn send_signal(&self, _: &Owner, signal: OwnerSignal) {
        if let Some(ch) = Self::channel(&mut self.1.borrow_mut()) && let Ok(j) = serde_json::to_string(&signal)
            && let Ok(v) = js_sys::JSON::parse(&j) && let Some(f) = js_fn(&ch, "postMessage") { let _ = f.call1(&ch, &v); }
    }
    async fn holder_changed(&self, _: String, holder: Claim) -> Result<(), StoreError> {
        let abort = AbortOnDrop(web_sys::AbortController::new().map_err(store_error)?);
        let observed = self.2.call2(&JsValue::NULL, &holder.owner.id.as_str().into(), &abort.0.signal()).map_err(store_error)?;
        wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(&observed)).await.map(drop).map_err(store_error)
    }
    async fn execute(&self, request: StoreRequest) -> Result<StoreResponse, StoreError> {
        let payload = match request {
            StoreRequest::ImportPackage {
                operation_id, owner, payload: ImportPayload::JsFile(file),
                expected, now, language, bind_window,
            } => {
                let header = serde_json::to_string(&StoreRequest::ImportPackage {
                    operation_id, owner, payload: ImportPayload::Detached, expected, now, language, bind_window,
                })?;
                let obj = js_sys::Object::new();
                js_sys::Reflect::set(&obj, &"header".into(), &JsValue::from_str(&header)).map_err(store_error)?;
                js_sys::Reflect::set(&obj, &"file".into(), &file).map_err(store_error)?;
                obj.into()
            }
            other => JsValue::from_str(&serde_json::to_string(&other)?),
        };
        let promise = self
            .0
            .call1(&JsValue::NULL, &payload)
            .map_err(store_error)?;
        let value = wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(&promise))
            .await
            .map_err(store_error)?;
        if let Some(text) = value.as_string() {
            serde_json::from_str(&text).map_err(Into::into)
        } else {
            serde_wasm_bindgen::from_value(value).map_err(|e| StoreError::invalid(e.to_string()))
        }
    }
}
const OWNER_KEY: &str = "capy.workspace.owner";

pub fn browser_owner() -> Owner {
    let window = web_sys::window();
    let session = window.as_ref().and_then(|window| window.session_storage().ok().flatten());
    let navigation = window.as_ref().and_then(web_sys::Window::performance).map(|performance| performance.get_entries_by_type("navigation").get(0));
    let reloaded = navigation.and_then(|entry| js_sys::Reflect::get(&entry, &"type".into()).ok()).and_then(|kind| kind.as_string()).is_some_and(|kind| kind == "reload");
    let saved = session.as_ref().and_then(|session| session.get_item(OWNER_KEY).ok().flatten());
    let owner = Owner::reloaded(reloaded, saved.as_deref());
    if let (Some(session), Ok(saved)) = (&session, serde_json::to_string(&owner)) {
        let _ = session.set_item(OWNER_KEY, &saved);
    }
    owner
}

fn store_error(value: JsValue) -> StoreError {
    web_sys::console::info_1(&value);
    let text = value.as_string().unwrap_or_else(|| format!("{value:?}"));
    serde_json::from_str(&text).unwrap_or_else(|_| StoreError::new(ErrorKind::Unavailable, text))
}
// Keep one decoded database, keyed by the exact bytes read inside the current
// IndexedDB transaction. Compare JS strings before copying UTF-8 into Wasm.
// External writes and aborted writes change the key; reducer errors drop it.
struct CachedDatabase {
    source: JsValue,
    bytes: usize,
    database: BrowserDatabase,
    list: Option<Vec<ItemSummary>>,
}
thread_local! {
    static DATABASE_CACHE: std::cell::RefCell<Option<CachedDatabase>> =
        const { std::cell::RefCell::new(None) };
}
#[derive(Serialize)]
#[serde(untagged)]
enum ReplyPayload {
    Text(String),
    Decoded(StoreResponse),
}
#[derive(Serialize)]
struct DatabaseReply<'a> {
    snapshot: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response: Option<ReplyPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    refused: Option<String>,
    compatibility: Option<snapshots::SnapshotPlan>,
}

#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn workspace_database(
    snapshot: JsValue,
    request: String,
    pending: bool,
    now: f64,
    live_owners: Option<Vec<String>>,
    owners_at: f64,
    compatibility: JsValue,
    decoded: Option<bool>,
    import_bytes: Option<js_sys::Uint8Array>,
) -> Result<JsValue, JsValue> {
    let result = (|| -> Result<JsValue, StoreError> {
        let request: StoreRequest = serde_json::from_str(&request)?;
        let import_slice = match import_bytes {
            Some(bytes) => {
                if bytes.byte_length() as usize > MAX_PACKAGE_BYTES {
                    return Err(StoreError::invalid("The package exceeds the supported size."));
                }
                Some(bytes.to_vec())
            }
            None => None,
        };
        let protection = if compatibility.is_null() || compatibility.is_undefined() {None} else {
            let environment: snapshots::SnapshotEnvironment = serde_wasm_bindgen::from_value(compatibility).map_err(|error|StoreError::invalid(error.to_string()))?;
            Some(snapshots::protect(snapshot.as_string().as_deref(),environment,&request)?)
        };
        if protection.is_none() && request.needs_snapshots() { return Err(StoreError::invalid("Workspace restoration requires a version copy.")); }
        let (compatibility,restored,protected) = protection.map_or((None,None,None),|protection|(Some(protection.plan),protection.restored,protection.response));
        let cached = DATABASE_CACHE.with(|cache| cache.borrow_mut().take());
        let mut cached = match (cached,restored) {
            (_,Some(database)) => CachedDatabase {source:snapshot,database,bytes:0,list:None},
            (Some(cached),None) if js_sys::Object::is(&cached.source, &snapshot) => cached,
            _ => {
                let source = snapshot.as_string();
                if source.is_none() && !snapshot.is_null() && !snapshot.is_undefined() {
                    return Err(StoreError::invalid("Invalid workspace database snapshot."));
                }
                CachedDatabase {
                    database: source
                        .as_deref()
                        .map(BrowserDatabase::decode)
                        .transpose()?
                        .unwrap_or_default(),
                    bytes: source.as_ref().map_or(0, String::len),
                    source: snapshot,
                    list: None,
                }
            }
        };
        if let Some(live) = &live_owners
            && cached
                .database
                .release_unlocked(live, owners_at.max(0.) as u64)
        {
            cached.list = None;
        }
        let read_only = !pending && request.is_browser_read_only();
        let listing = !pending && matches!(&request, StoreRequest::List);
        let mut refused = None;
        let response = if listing && let Some(items) = &cached.list {
            Some(StoreResponse::List(items.clone()))
        } else if pending {
            match request {
                StoreRequest::Commit { batch } => {
                    cached.database.prepare_delivery(&batch)?;
                    Some(StoreResponse::Done)
                }
                StoreRequest::ApplyOp { operation_id, owner, op, now } => {
                    cached.database.prepare_op_delivery(&operation_id, &owner, &op, now)?;
                    Some(StoreResponse::Done)
                }
                _ => return Err(StoreError::invalid("Expected a workspace delivery.")),
            }
        } else if let Some(response) = protected {
            Some(response)
        } else {
            match cached.database.execute_with_import(
                request,
                now.max(0.) as u64,
                import_slice.as_deref(),
            ) {
                (_, Ok(response)) => Some(response),
                (true, Err(error)) => {
                    refused = Some(serde_json::to_string(&error)?);
                    None
                }
                (false, Err(error)) => return Err(error),
            }
        };
        if listing && let Some(StoreResponse::List(items)) = &response {
            cached.list = Some(items.clone());
        }
        let encoded = if read_only { None } else {
            cached.list = None;
            Some(cached.database.encoded()?)
        };
        let payload = match response {
            Some(response) if decoded == Some(true) => Some(ReplyPayload::Decoded(response)),
            Some(response) => Some(ReplyPayload::Text(serde_json::to_string(&response)?)),
            None => None,
        };
        let result = serialize(&DatabaseReply { snapshot: encoded.as_deref(), response: payload, refused, compatibility }).map_err(store_error)?;
        if let Some(encoded) = encoded {
            cached.bytes = encoded.len();
            cached.source = js_sys::Reflect::get(&result, &JsValue::from_str("snapshot")).map_err(store_error)?;
        }
        if cached.bytes <= 8 * 1024 * 1024 {
            DATABASE_CACHE.with(|cache| *cache.borrow_mut() = Some(cached));
        }
        Ok(result)
    })();
    result.map_err(|e| JsValue::from_str(&serde_json::to_string(&e).unwrap()))
}
