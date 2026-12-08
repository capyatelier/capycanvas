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

pub struct BrowserStore(js_sys::Function);
impl BrowserStore {
    pub fn new(execute: js_sys::Function) -> Self {
        Self(execute)
    }
}
impl WorkspaceStore for BrowserStore {
    async fn execute(&self, request: StoreRequest) -> Result<StoreResponse, StoreError> {
        let payload = match request {
            StoreRequest::ImportPackage {
                operation_id, owner, payload: payload @ (ImportPayload::Bytes(_) | ImportPayload::JsBytes(_)),
                expected, now, language, bind_window,
            } => {
                let header = serde_json::to_string(&StoreRequest::ImportPackage {
                    operation_id, owner, payload: ImportPayload::Detached, expected, now, language, bind_window,
                })?;
                let array = match payload {
                    ImportPayload::Bytes(bytes) => js_sys::Uint8Array::from(bytes.as_slice()),
                    ImportPayload::JsBytes(array) => array,
                    _ => unreachable!(),
                };
                let obj = js_sys::Object::new();
                js_sys::Reflect::set(&obj, &"header".into(), &JsValue::from_str(&header)).map_err(store_error)?;
                js_sys::Reflect::set(&obj, &"bytes".into(), &array).map_err(store_error)?;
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
    response: ReplyPayload,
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
        let mut request: StoreRequest = serde_json::from_str(&request)?;
        if let StoreRequest::ImportPackage { payload, .. } = &mut request
            && let Some(bytes) = import_bytes
        {
            if bytes.byte_length() as usize > MAX_PACKAGE_BYTES {
                return Err(StoreError::invalid("The package exceeds the supported size."));
            }
            *payload = ImportPayload::Bytes(bytes.to_vec());
        }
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
        let read_only = !pending && matches!(&request,
            StoreRequest::Editing { .. } | StoreRequest::Tools { .. } | StoreRequest::List | StoreRequest::Load { .. }
            | StoreRequest::Item { .. } | StoreRequest::Revision { .. } | StoreRequest::Versions { .. }
            | StoreRequest::Receipt { .. } | StoreRequest::Binding { .. }
            | StoreRequest::Pending | StoreRequest::PendingOps | StoreRequest::Reopen | StoreRequest::Adopted
            | StoreRequest::Switcher | StoreRequest::WorkspaceOrder);
        let listing = !pending && matches!(&request, StoreRequest::List);
        let response = if listing && let Some(items) = &cached.list {
            StoreResponse::List(items.clone())
        } else if pending {
            match request {
                StoreRequest::Commit { batch } => {
                    cached.database.prepare_delivery(&batch)?;
                    StoreResponse::Done
                }
                StoreRequest::ApplyOp { operation_id, owner, op, now } => {
                    cached.database.prepare_op_delivery(&operation_id, &owner, &op, now)?;
                    StoreResponse::Done
                }
                _ => return Err(StoreError::invalid("Expected a workspace delivery.")),
            }
        } else if let Some(response) = protected {
            response
        } else {
            let (database, response) = cached.database.execute_owned(request, now.max(0.) as u64)?;
            cached.database = database;
            response
        };
        if listing && let StoreResponse::List(items) = &response {
            cached.list = Some(items.clone());
        }
        let encoded = if read_only { None } else {
            cached.list = None;
            Some(cached.database.encoded()?)
        };
        let payload = if decoded == Some(true) {
            ReplyPayload::Decoded(response)
        } else {
            ReplyPayload::Text(serde_json::to_string(&response)?)
        };
        let result = serialize(&DatabaseReply { snapshot: encoded.as_deref(), response: payload, compatibility }).map_err(store_error)?;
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
