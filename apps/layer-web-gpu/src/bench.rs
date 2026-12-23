use js_sys::{Array, Object, Reflect};
use layer_ui_owner::OwnerSender;
use layer_ui_owner::bench::{BenchHost, BenchRunner, DocumentKind, Output, PhotoSource, Thermal, build_profile, measurable, parse_plan};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

pub(crate) fn install(owner: OwnerSender) -> Result<(), JsValue> {
    let window = web_sys::window().ok_or("The page has no window")?;
    let bench = Closure::<dyn Fn(String) -> js_sys::Promise>::new(move |plan: String| {
        let owner = owner.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let (key, value) = match run(&owner, &plan).await {
                Ok(files) => ("files", files),
                Err(error) => ("error", error),
            };
            let result = Object::new();
            Reflect::set(&result, &key.into(), &value)?;
            Ok(result.into())
        })
    });
    Reflect::set(&window, &"capyBench".into(), bench.as_ref())?;
    bench.forget();
    Ok(())
}

async fn fixture(path: &str) -> Result<PhotoSource, JsValue> {
    let window = web_sys::window().ok_or("The page has no window")?;
    let response: web_sys::Response = wasm_bindgen_futures::JsFuture::from(window.fetch_with_str(path)).await?.dyn_into()?;
    if !response.ok() {
        return Err(JsValue::from_str(&format!("Fetching {path} returned {}", response.status())));
    }
    let blob: web_sys::Blob = wasm_bindgen_futures::JsFuture::from(response.blob()?).await?.dyn_into()?;
    let name = path.rsplit('/').next().unwrap_or(path);
    let file = web_sys::File::new_with_blob_sequence(&Array::of1(&blob), name)?;
    Ok(PhotoSource::File(ctk_web::blob_file(file)))
}

async fn sleep_until(wake_at_ns: u64) -> Result<(), JsValue> {
    let window = web_sys::window().ok_or("The page has no window")?;
    let delay_ms = (wake_at_ns.saturating_sub(ctk_web::now_ns()) / 1_000_000).min(i32::MAX as u64) as i32;
    let timer = js_sys::Promise::new(&mut |resolve, _| {
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, delay_ms);
    });
    wasm_bindgen_futures::JsFuture::from(timer).await.map(drop)
}

async fn run(owner: &OwnerSender, text: &str) -> Result<JsValue, JsValue> {
    measurable(build_profile()).map_err(|error| JsValue::from_str(&error))?;
    let plan = parse_plan(text).map_err(|error| JsValue::from_str(&error))?;
    let photo = match (plan.document.kind, plan.document.path.as_deref()) {
        (DocumentKind::Blank, _) | (_, None) => None,
        (_, Some(path)) => Some(fixture(path).await?),
    };
    let run_id = plan.run_id.clone().unwrap_or_else(|| format!("{}-{}", plan.name, js_sys::Date::now() as u64));
    let mut runner = BenchRunner::new(plan, photo, BenchHost { platform: "web", app_id: crate::host::APP_ID.into(), thermal: || Thermal::UNKNOWN }, run_id);
    let mut output = Output::default();
    let finished = loop {
        let step = runner.poll(ctk_web::now_ns());
        for msg in step.send {
            let enqueued = ctk_web::now_ns();
            owner.send(msg);
            runner.sent(enqueued);
        }
        let taken = runner.take_output();
        output.samples.push_str(&taken.samples);
        output.events.push_str(&taken.events);
        output.frames.push_str(&taken.frames);
        if let Some(finished) = runner.finished() {
            break finished;
        }
        sleep_until(step.wake_at_ns).await?;
    };
    let files = Object::new();
    let done = finished.done.to_json();
    for (name, text) in output.streams().into_iter().chain([("meta.json", finished.meta.as_str()), ("done.json", done.as_str())]) {
        Reflect::set(&files, &name.into(), &JsValue::from_str(text))?;
    }
    Ok(files.into())
}
