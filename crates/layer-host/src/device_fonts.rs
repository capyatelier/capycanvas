use layer_ui::device_fonts::DeviceFace;

pub enum DeviceList { Fonts(Vec<DeviceFace>), MustAsk }

#[derive(Clone, Copy, Debug)]
pub struct DeviceFonts;

#[cfg(not(target_arch = "wasm32"))]
impl DeviceFonts {
    pub async fn list(self, _ask: bool) -> DeviceList {
        use fontique::{Collection, CollectionOptions, SourceKind};
        let mut collection = Collection::new(CollectionOptions { shared: false, system_fonts: true });
        let names: Vec<String> = collection.family_names().map(str::to_owned).collect();
        let families: Vec<_> = names.iter().filter_map(|name| collection.family_by_name(name)).collect();
        let mut seen = std::collections::HashSet::new();
        DeviceList::Fonts(families.iter().flat_map(|family| family.fonts()).filter_map(|font| {
            let SourceKind::Path(path) = font.source().kind() else { return None };
            if !seen.insert((path.clone(), font.index())) { return None; }
            DeviceFace::read(path.to_str()?, font.load(None)?, font.index())
        }).collect())
    }
    pub async fn read(self, file: &str) -> Option<Vec<u8>> { std::fs::read(file).ok() }
}

#[cfg(target_arch = "wasm32")]
impl DeviceFonts {
    pub async fn list(self, ask: bool) -> DeviceList {
        let offered = web_sys::window().is_some_and(|window| browser::get(&window, "queryLocalFonts").is_some_and(|query| query.is_function()));
        if !offered { return DeviceList::Fonts(Vec::new()); }
        let allowed = if ask { None } else { browser::permission().await };
        if allowed.as_deref() == Some("denied") { return DeviceList::Fonts(Vec::new()); }
        if !ask && allowed.as_deref() != Some("granted") { return DeviceList::MustAsk; }
        match browser::fonts(&wasm_bindgen::JsValue::UNDEFINED).await {
            Some(fonts) => DeviceList::Fonts(fonts.iter().filter_map(|font| {
                let text = |name| browser::get(&font, name)?.as_string();
                let postscript = text("postscriptName")?;
                DeviceFace::named(&postscript, &text("family")?, &text("style").unwrap_or_default(), &postscript)
            }).collect()),
            None if ask => DeviceList::Fonts(Vec::new()),
            None => DeviceList::MustAsk,
        }
    }
    pub async fn read(self, file: &str) -> Option<Vec<u8>> {
        let wanted = js_sys::Object::new();
        js_sys::Reflect::set(&wanted, &"postscriptNames".into(), &js_sys::Array::of1(&file.into())).ok()?;
        let font = browser::fonts(&wanted).await?.get(0);
        let blob = browser::call(&font, "blob", None).await?;
        Some(js_sys::Uint8Array::new(&browser::call(&blob, "arrayBuffer", None).await?).to_vec())
    }
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use wasm_bindgen::{JsCast, JsValue};

    pub fn get(target: &JsValue, name: &str) -> Option<JsValue> { js_sys::Reflect::get(target, &name.into()).ok() }
    pub async fn call(target: &JsValue, name: &str, argument: Option<&JsValue>) -> Option<JsValue> {
        let method: js_sys::Function = get(target, name)?.dyn_into().ok()?;
        let promise = match argument { Some(argument) => method.call1(target, argument), None => method.call0(target) };
        wasm_bindgen_futures::JsFuture::from(promise.ok()?.dyn_into::<js_sys::Promise>().ok()?).await.ok()
    }
    pub async fn permission() -> Option<String> {
        let permissions = get(&web_sys::window()?.navigator(), "permissions")?;
        let wanted = js_sys::Object::new();
        js_sys::Reflect::set(&wanted, &"name".into(), &"local-fonts".into()).ok()?;
        get(&call(&permissions, "query", Some(&wanted)).await?, "state")?.as_string()
    }
    pub async fn fonts(wanted: &JsValue) -> Option<js_sys::Array> {
        let window = web_sys::window()?;
        call(&window, "queryLocalFonts", Some(wanted).filter(|wanted| !wanted.is_undefined())).await?.dyn_into().ok()
    }
}
