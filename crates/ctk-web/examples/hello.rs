#![cfg(target_arch = "wasm32")]

use ctk::style::text_measure::{BundledFontFamily, shared_resident_fonts};
use ctk::{BuildInputs, Button, Component, ComponentInput, DefaultButtonClass, DefaultTheme, PaintCtx, PointerPhase, RoutedHit, Update};
use ctk_runtime::component_app::ComponentApp;
use ctk_scene::{Rect, TextAlign};
use wasm_bindgen::prelude::*;

static SANS: BundledFontFamily = BundledFontFamily {
    name: "Adwaita Sans",
    faces: &[include_bytes!("../../layer-ui-kit/fonts/adwaita-sans/AdwaitaSans-Regular.ttf")],
};

const BUTTON: u8 = 1;

#[derive(Default)]
struct Hello {
    clicks: u32,
}

impl Component for Hello {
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
        let theme = DefaultTheme::default();
        let tokens = &theme.tokens;
        out.declare(Rect::new(0.0, 0.0, 4096.0, 4096.0)).fill(tokens.color.surface).finish();
        let button = Rect::new(32.0, 32.0, 160.0, 36.0);
        let state = out.interaction_for(&BUTTON, None);
        Button::new(DefaultButtonClass::Accent, button).label("Count").state(state).paint(out, &theme);
        out.hit(button, BUTTON);
        let label = format!("Clicked {} times", self.clicks);
        out.declare(Rect::new(32.0, 88.0, 320.0, 24.0))
            .text(label, tokens.typography.body, tokens.color.text, TextAlign::Start)
            .finish();
    }

    fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<()> {
        let ComponentInput::Pointer(event, _) = input else { return Update::ignored() };
        let on_button = hit.is_some_and(|hit| hit.target == BUTTON);
        match event.phase {
            PointerPhase::Down if on_button => Update::consumed().with_capture(),
            PointerPhase::Up if on_button => {
                self.clicks += 1;
                Update::intent(()).with_release()
            }
            PointerPhase::Up | PointerPhase::Cancel => Update::consumed().with_release(),
            _ => Update::ignored(),
        }
    }
}

#[wasm_bindgen(start)]
async fn start() -> Result<(), JsValue> {
    SANS.install_as_sans(shared_resident_fonts());
    let gpu = ctk_web::WebGpu::request(|_| wgpu::DeviceDescriptor::default()).await?;
    let app = ComponentApp::new([Hello::default()], Box::new(|_, ()| {}));
    ctk_web::launch("app", "Hello ctk", app, gpu)?;
    web_sys::window().map(|window| js_sys::Reflect::set(&window, &"ctkReady".into(), &true.into()));
    Ok(())
}
