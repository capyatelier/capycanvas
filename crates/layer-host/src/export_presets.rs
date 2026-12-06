use layer_ui::{ColorFeatureError, ExportPresets};

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug)]
pub struct ExportPresetStore(std::path::PathBuf);

#[cfg(not(target_arch = "wasm32"))]
impl ExportPresetStore {
    pub fn file(path: std::path::PathBuf) -> Self {
        Self(path)
    }

    pub fn in_roots(roots: Option<crate::StorageRoots>) -> Option<Self> {
        roots.map(|roots| Self::file(roots.export_presets()))
    }

    pub async fn read(&self) -> Result<ExportPresets, String> {
        crate::export::read_presets(&self.0)
    }

    pub async fn replace(&self, expected: &ExportPresets, next: &ExportPresets) -> Result<(), ColorFeatureError> {
        crate::export::write_presets(&self.0, expected, next)
    }
}

#[cfg(target_arch = "wasm32")]
#[derive(Clone, Debug)]
pub struct ExportPresetStore;

#[cfg(target_arch = "wasm32")]
impl ExportPresetStore {
    const DATABASE: &str = "capy-color-preferences";
    const VERSION: u32 = 2;
    const STORES: [&str; 2] = ["values", "profiles"];
    const KEY: &str = "export-presets";

    pub fn browser() -> Self {
        Self
    }

    pub fn in_roots(_roots: Option<crate::StorageRoots>) -> Option<Self> {
        None
    }

    pub async fn read(&self) -> Result<ExportPresets, String> {
        let stored = browser::transaction(Self::DATABASE, Self::VERSION, &Self::STORES, "readonly", |store, _| {
            let request = store.get(&Self::KEY.into())?;
            let read = request.clone();
            let finish: browser::Finish<Vec<u8>> = Box::new(move || Ok(browser::bytes(read.result().ok())));
            Ok((request, finish))
        })
        .await?;
        Ok(ExportPresets::restore(&stored))
    }

    pub async fn replace(&self, expected: &ExportPresets, next: &ExportPresets) -> Result<(), ColorFeatureError> {
        let (expected, next) = (expected.encode()?, next.encode()?);
        let refused = std::rc::Rc::new(std::cell::RefCell::new(None));
        let failure = refused.clone();
        let written = browser::transaction(Self::DATABASE, Self::VERSION, &Self::STORES, "readwrite", move |store, transaction| {
            let request = store.get(&Self::KEY.into())?;
            let read = request.clone();
            let store = store.clone();
            let transaction = transaction.clone();
            let finish: browser::Finish<()> = Box::new(move || {
                let current = browser::bytes(read.result().ok());
                match ExportPresets::replace_encoded(&current, &expected, &next) {
                    Ok(next) => store.put_with_key(&js_sys::Uint8Array::from(next), &Self::KEY.into()).map(drop),
                    Err(error) => {
                        *failure.borrow_mut() = Some(error);
                        transaction.abort()
                    }
                }
            });
            Ok((request, finish))
        })
        .await;
        match (written, refused.borrow_mut().take()) {
            (_, Some(error)) => Err(error),
            (written, None) => written.map_err(ColorFeatureError::from),
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use wasm_bindgen::JsCast;
    use wasm_bindgen::prelude::*;

    pub(super) type Finish<T> = Box<dyn FnOnce() -> Result<T, JsValue>>;

    fn describe(error: JsValue) -> String {
        error
            .dyn_ref::<js_sys::Error>()
            .map(|error| String::from(error.message()))
            .or_else(|| error.as_string())
            .unwrap_or_else(|| "Browser storage is unavailable".into())
    }

    pub(super) fn bytes(value: Option<JsValue>) -> Vec<u8> {
        value.and_then(|value| value.dyn_into::<js_sys::Uint8Array>().ok()).map(|bytes| bytes.to_vec()).unwrap_or_default()
    }

    async fn settle(target: &web_sys::EventTarget, done: &str, failed: &[&str]) -> Result<(), String> {
        let promise = js_sys::Promise::new(&mut |resolve, reject| {
            let _ = js_sys::Reflect::set(target, &format!("on{done}").into(), &resolve);
            for failed in failed {
                let _ = js_sys::Reflect::set(target, &format!("on{failed}").into(), &reject);
            }
        });
        wasm_bindgen_futures::JsFuture::from(promise).await.map(drop).map_err(|_| "Browser storage is unavailable".to_owned())
    }

    async fn open(name: &str, version: u32, stores: &'static [&'static str]) -> Result<web_sys::IdbDatabase, String> {
        let factory = web_sys::window().ok_or("No browser window")?.indexed_db().map_err(describe)?.ok_or("Browser storage is unavailable")?;
        let request = factory.open_with_u32(name, version).map_err(describe)?;
        let upgrading = request.clone();
        let upgrade = Closure::once(move || {
            let Ok(database) = upgrading.result().and_then(JsCast::dyn_into::<web_sys::IdbDatabase>) else { return };
            for store in stores {
                if !database.object_store_names().contains(store) {
                    let _ = database.create_object_store(store);
                }
            }
        });
        request.set_onupgradeneeded(Some(upgrade.as_ref().unchecked_ref()));
        let opened = settle(&request, "success", &["error", "blocked"]).await;
        request.set_onupgradeneeded(None);
        drop(upgrade);
        opened?;
        request.result().and_then(JsCast::dyn_into).map_err(describe)
    }

    pub(super) async fn transaction<T: 'static>(
        name: &str,
        version: u32,
        stores: &'static [&'static str],
        mode: &str,
        operation: impl FnOnce(&web_sys::IdbObjectStore, &web_sys::IdbTransaction) -> Result<(web_sys::IdbRequest, Finish<T>), JsValue>,
    ) -> Result<T, String> {
        let database = open(name, version, stores).await?;
        let result = async {
            let options = js_sys::Object::new();
            js_sys::Reflect::set(&options, &"durability".into(), &"strict".into()).map_err(describe)?;
            let begin: js_sys::Function = js_sys::Reflect::get(&database, &"transaction".into()).and_then(JsCast::dyn_into).map_err(describe)?;
            let transaction: web_sys::IdbTransaction =
                begin.call3(&database, &stores[0].into(), &mode.into(), &options).and_then(JsCast::dyn_into).map_err(describe)?;
            let store = transaction.object_store(stores[0]).map_err(describe)?;
            let (request, finish) = operation(&store, &transaction).map_err(describe)?;
            let outcome = std::rc::Rc::new(std::cell::RefCell::new(None));
            let landed = outcome.clone();
            let on_success = Closure::once(move || *landed.borrow_mut() = Some(finish()));
            request.set_onsuccess(Some(on_success.as_ref().unchecked_ref()));
            let settled = settle(&transaction, "complete", &["abort", "error"]).await;
            drop(on_success);
            settled?;
            let finished = outcome.borrow_mut().take();
            finished.ok_or("Browser storage did not answer")?.map_err(describe)
        }
        .await;
        database.close();
        result
    }
}
