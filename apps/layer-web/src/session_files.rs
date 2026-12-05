use super::*;
use layer_core::package::session_store::{check_store_key,MetadataStore};
use layer_host::session_stores::StoreResult;
use layer_ui::session_recovery::{RecoveryStep,RestoreCause,RestoreChoice,RestoreTicket,SessionDrawing,SessionManifest,SessionRecovery};
use std::{cell::RefCell,collections::BTreeMap,rc::Rc,sync::{Arc,atomic::{AtomicBool,Ordering}}};
use wasm_bindgen_futures::{future_to_promise,JsFuture};

const WINDOW_BYTES:u64=1024*1024;

#[derive(Clone)]
struct Publisher {store:Arc<MetadataStore>,tail:Rc<RefCell<js_sys::Promise>>,published:Rc<RefCell<Option<SessionManifest>>>}
impl Publisher {
    fn publish(&self,snapshot:SessionManifest)->js_sys::Promise {
        if self.published.borrow().as_ref()==Some(&snapshot) {return js_sys::Promise::resolve(&JsValue::UNDEFINED);}
        let (store,previous,published)=(self.store.clone(),self.tail.borrow().clone(),self.published.clone());
        let next=future_to_promise(async move {
            let _=JsFuture::from(previous).await;
            snapshot.publish_index(&store).await.map_err(js)?;
            *published.borrow_mut()=Some(snapshot);Ok(JsValue::UNDEFINED)
        });
        *self.tail.borrow_mut()=next.clone();next
    }
}

#[derive(Serialize)]
#[serde(tag="type",rename_all="snake_case")]
enum Step {Busy,Attempt {drawing:SessionDrawing},Choose {choices:Vec<Choice>},Done}
#[derive(Serialize)]
struct Choice {drawing:SessionDrawing,cause:Option<String>}

#[wasm_bindgen]
pub struct WebRestoreTicket(RestoreTicket);

#[wasm_bindgen]
pub struct WebSessionWindow {key:String,owner:Rc<RefCell<SessionRecovery>>,publisher:Publisher}
#[wasm_bindgen]
impl WebSessionWindow {
    #[wasm_bindgen(getter)]
    pub fn key(&self)->String {self.key.clone()}
    pub fn claim(&self,placeholder:Option<u64>)->js_sys::Promise {
        let (name,owner,publisher)=(format!("windows/{}",self.key),self.owner.clone(),self.publisher.clone());
        future_to_promise(async move {
            let transient=Arc::new(AtomicBool::new(false));
            let io=store_transport::observed_transport(&name,Some(transient.clone())).await.map_err(js)?.ok_or_else(||js("Session storage is already open"))?;
            let saved=match SessionManifest::read_index(&MetadataStore::new(io,WINDOW_BYTES)).await {
                Ok(saved)=>saved,
                Err(error) if transient.load(Ordering::Relaxed)=>return Err(js(error)),
                Err(error)=>{publisher.store.set_aside().await.map_err(js)?;return serialize(&serde_json::json!({"set_aside":error}));},
            };
            let claimed=SessionRecovery::claim(saved.clone().unwrap_or_default(),BTreeMap::new(),placeholder).map_err(js)?;
            let manifest=claimed.manifest().clone();*owner.borrow_mut()=claimed;
            if saved.is_some() {JsFuture::from(publisher.publish(manifest.clone())).await?;}
            serialize(&manifest)
        })
    }
    pub fn members(&self)->Result<JsValue,JsValue> {serialize(&self.owner.borrow().manifest().drawings)}
    pub fn published(&self)->Result<JsValue,JsValue> {serialize(&*self.publisher.published.borrow())}
    pub fn replaceable(&self,id:u64)->bool {self.owner.borrow().replaceable(id)}
    pub fn next(&self,live:JsValue)->Result<JsValue,JsValue> {
        let live:Vec<String>=serde_wasm_bindgen::from_value(live).map_err(js)?;
        serialize(&match self.owner.borrow().next(&live.iter().map(String::as_str).collect::<Vec<_>>()) {
            RecoveryStep::Busy=>Step::Busy,
            RecoveryStep::Done=>Step::Done,
            RecoveryStep::Attempt(drawing)=>Step::Attempt {drawing},
            RecoveryStep::Choose(choices)=>Step::Choose {choices:choices.into_iter().map(|(drawing,cause)|Choice {drawing,cause:match cause {
                RestoreCause::Failed(cause)=>Some(cause),
                RestoreCause::Interrupted {previous}=>previous,
            }}).collect()},
        })
    }
    pub fn begin(&self,key:String)->js_sys::Promise {
        let (owner,publisher)=(self.owner.clone(),self.publisher.clone());
        future_to_promise(async move {
            let (ticket,snapshot)=owner.borrow_mut().begin(&key).map_err(js)?;
            match JsFuture::from(publisher.publish(snapshot)).await {
                Ok(_)=>{owner.borrow_mut().arm(&ticket).map_err(js)?;Ok(WebRestoreTicket(ticket).into())},
                Err(error)=>{
                    let ended=owner.borrow_mut().end(&ticket,Err(error.as_string().unwrap_or_default())).map_err(js)?;
                    JsFuture::from(publisher.publish(ended)).await?;Ok(JsValue::NULL)
                },
            }
        })
    }
    pub fn end(&self,ticket:&WebRestoreTicket,id:Option<u64>,cause:Option<String>)->Result<js_sys::Promise,JsValue> {
        let snapshot=self.owner.borrow_mut().end(&ticket.0,id.ok_or_else(||cause.unwrap_or_default())).map_err(js)?;
        Ok(self.publisher.publish(snapshot))
    }
    pub fn choose(&self,key:&str,choice:&str)->Result<js_sys::Promise,JsValue> {
        let choice=match choice {"retry"=>RestoreChoice::Retry,"discard"=>RestoreChoice::Discard,_=>RestoreChoice::Later};
        let snapshot=self.owner.borrow_mut().choose(key,choice).map_err(js)?;
        Ok(snapshot.map_or_else(||js_sys::Promise::resolve(&JsValue::UNDEFINED),|snapshot|self.publisher.publish(snapshot)))
    }
    pub fn close(&self,key:&str)->Result<js_sys::Promise,JsValue> {
        let snapshot=self.owner.borrow_mut().close(key).map_err(js)?;Ok(self.publisher.publish(snapshot))
    }
    pub fn stage(&self,live:JsValue,active:u64)->Result<js_sys::Promise,JsValue> {
        let snapshot=self.owner.borrow_mut().stage(serde_wasm_bindgen::from_value(live).map_err(js)?,active).map_err(js)?;
        Ok(self.publisher.publish(snapshot))
    }
    pub fn checkpoint(&self,live:JsValue,active:u64,clean_exit:bool)->Result<js_sys::Promise,JsValue> {
        let snapshot=self.owner.borrow_mut().checkpoint(serde_wasm_bindgen::from_value(live).map_err(js)?,active,clean_exit).map_err(js)?;
        Ok(self.publisher.publish(snapshot))
    }
}
#[wasm_bindgen]
impl WebApp {
    pub fn import_legacy_sessions(&self)->js_sys::Promise {
        let stores=self.stores.clone();future_to_promise(async move {
            let warnings=legacy_import::import_all(&stores).await.map_err(js)?;
            collect_unreferenced(&stores).await;serialize(&warnings)
        })
    }
    pub fn collect_session_stores(&self)->js_sys::Promise {
        let stores=self.stores.clone();future_to_promise(async move {collect_unreferenced(&stores).await;Ok(JsValue::UNDEFINED)})
    }
    pub fn session_windows(&self)->js_sys::Promise {
        future_to_promise(async move {serialize(&store_transport::directories("windows").await.map_err(js)?)})
    }
    pub fn open_session_window(&self,key:Option<String>)->Result<js_sys::Promise,JsValue> {
        let key=key.unwrap_or_else(||layer_core::PortableId::random().to_string());check_store_key(&key).map_err(js)?;
        Ok(future_to_promise(async move {
            let Some(io)=store_transport::transport(&format!("windows/{key}")).await.map_err(js)? else {return Ok(JsValue::NULL);};
            let publisher=Publisher {store:Arc::new(MetadataStore::new(io,WINDOW_BYTES)),tail:Rc::new(RefCell::new(js_sys::Promise::resolve(&JsValue::UNDEFINED))),published:Default::default()};
            Ok(WebSessionWindow {key,owner:Default::default(),publisher}.into())
        }))
    }
    pub fn session_binding(&self,id:u64,key:Option<String>)->Result<String,JsValue> {
        let session=self.document_session(id)?;
        if let Some(binding)=session.engine().document().memory().storage() {
            self.stores.adopt_binding(id,binding.clone()).map_err(js)?;
            self.stores.install_storage(id,session).map_err(js)?;return Ok(binding.key().to_owned());
        }
        self.stores.bind(id,key.as_deref()).map_err(js)?;
        self.stores.install_storage(id,session).map(|binding|binding.key().to_owned()).map_err(js)
    }
    pub fn session_live_drawings(&self)->Result<JsValue,JsValue> {
        let order=self.documents.order();
        serialize(&self.stores.bindings().into_iter().filter(|(id,_)|order.contains(id)).map(|(id,binding)|SessionDrawing {id,key:binding.key().to_owned()}).collect::<Vec<_>>())
    }
    pub fn session_current(&self,id:u64)->Result<bool,JsValue> {
        Ok(self.stores.is_current(id,&self.document_session(id)?.session_stamp()))
    }
    pub fn session_durable(&self,id:u64)->Result<bool,JsValue> {
        let session=self.document_session(id)?;
        Ok(session.recovery_settled()&&self.stores.is_current(id,&session.session_stamp()))
    }
    pub fn session_wet(&self,id:u64)->Result<bool,JsValue> {
        let session=self.document_session(id)?;
        Ok(session.session_stamp().wet||session.capture_waiting())
    }
    pub fn finish_session_package(&self,id:u64)->Result<js_sys::Promise,JsValue> {
        let reply=self.stores.finish_package(id).map_err(js)?;
        Ok(future_to_promise(async move {reply.await.map_err(js)?;Ok(JsValue::UNDEFINED)}))
    }
    pub fn checkpoint_session(&self,id:u64,forced:bool)->Result<js_sys::Promise,JsValue> {
        let session=self.document_session(id)?;let stamp=session.session_stamp();
        if !self.stores.checkpoint_due(id,stamp.clone(),forced).map_err(js)? {return Ok(js_sys::Promise::resolve(&JsValue::FALSE));}
        let capture=session.capture_session().map_err(js)?;
        let reply=self.stores.checkpoint(id,capture,stamp,forced).map_err(js)?;
        Ok(future_to_promise(async move {
            match reply.await.map_err(js)? {StoreResult::Checkpoint(_)=>Ok(JsValue::TRUE),StoreResult::Superseded=>Ok(JsValue::FALSE),_=>Err(js("Invalid checkpoint completion"))}
        }))
    }
    pub fn prepare_session_retirement(&self,key:String)->Result<js_sys::Promise,JsValue> {
        let reply=self.stores.prepare_retirement(&key).map_err(js)?;
        Ok(future_to_promise(async move {reply.await.map_err(js)?;Ok(JsValue::UNDEFINED)}))
    }
}

async fn collect_unreferenced(stores:&layer_host::session_stores::SessionStores) {
    let mut roots:std::collections::BTreeSet<_>=stores.bindings().into_iter().map(|(_,binding)|binding.key().to_owned()).collect();
    let (Ok(windows),Ok(drawings))=(store_transport::directories("windows").await,store_transport::directories("drawings").await) else {return};
    for key in windows {
        let Ok(Some(io))=store_transport::transport(&format!("windows/{key}")).await else {return};
        let Ok(manifest)=SessionManifest::read_index(&MetadataStore::new(io,WINDOW_BYTES)).await else {return};
        roots.extend(manifest.into_iter().flat_map(|manifest|manifest.drawings).map(|drawing|drawing.key));
    }
    for key in drawings.into_iter().filter(|key|!roots.contains(key)) {store_transport::collect_unreferenced(&format!("drawings/{key}")).await;}
}
