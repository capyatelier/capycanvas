#![cfg(target_arch = "wasm32")]

use ctk::{BuildInputs, Component, ComponentInput, DefaultTheme, PaintCtx, RoutedHit, Update};
use ctk_runtime::component_app::ComponentApp;
use ctk_scene::Rect;
use wasm_bindgen::prelude::*;

struct Blank;

impl Component for Blank {
    type Key = u8;
    type Target = u8;
    type Msg = ();
    type BuildCtx<'a> = ();
    type EventCtx<'a> = ();

    fn key(&self) -> u8 {
        0
    }

    fn can_reuse(&self) -> bool {
        false
    }

    fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u8, u8>) {
        out.declare(Rect::new(0.0, 0.0, 4096.0, 4096.0)).fill(DefaultTheme::default().tokens.color.surface).finish();
    }

    fn handle(&mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect, _: ComponentInput<'_, u8, u8>) -> Update<()> {
        Update::ignored()
    }
}

fn canvases() -> u32 {
    let document = web_sys::window().and_then(|window| window.document());
    document.and_then(|document| document.query_selector_all("#app canvas").ok()).map_or(0, |canvases| canvases.length())
}

#[wasm_bindgen]
pub async fn close_after_launch() -> Result<js_sys::Array, JsValue> {
    let gpu = ctk_web::WebGpu::request(|_| wgpu::DeviceDescriptor::default()).await?;
    let mut host = ctk_web::launch("app", "Teardown", ComponentApp::new([Blank], Box::new(|_, ()| {})), gpu)?;
    let launched = canvases();
    let settled = js_sys::Promise::new(&mut |resolve, _| {
        let _ = web_sys::window().map(|window| window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 300));
    });
    wasm_bindgen_futures::JsFuture::from(settled).await?;
    let closed = js_sys::Promise::new(&mut |resolve, _| {
        host.teardown().start(Box::new(move || {
            let _ = resolve.call1(&JsValue::NULL, &canvases().into());
        }));
    });
    let remaining = wasm_bindgen_futures::JsFuture::from(closed).await?;
    Ok(js_sys::Array::of2(&launched.into(), &remaining))
}
