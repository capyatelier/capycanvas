use super::*;
use layer_workspace::*;

#[wasm_bindgen]
impl WebApp {
    pub fn workspace_start(
        &mut self,
        execute: js_sys::Function,
        owner: String,
    ) -> Result<(), JsValue> {
        if self.workspaces.is_some() {
            return Ok(());
        }
        self.session.set_workspace_read_only(true);
        self.workspaces = Some(WorkspaceController::new_owned_localized(
            BrowserStore::new(execute),
            layer_ui::Platform::Web,
            serde_json::from_str(&owner).map_err(js)?,
            js_sys::Date::now() as u64,
            self.session.localization().clone(),
            std::sync::Arc::new(|| {}),
        ).with_mobile_browser(self.mobile_browser));
        Ok(())
    }
    pub fn workspace_observe(&mut self) {
        if let Some(c) = &mut self.workspaces {
            c.observe(&mut self.session, js_sys::Date::now() as u64);
        }
    }
    pub fn workspace_tick(&mut self) -> Result<JsValue, JsValue> {
        let change = self
            .workspaces
            .as_mut()
            .map(|c| c.tick(&mut self.session, js_sys::Date::now() as u64))
            .unwrap_or_default();
        serialize(&change)
    }
    pub fn workspace_view(&self) -> Result<String, JsValue> {
        serde_json::to_string(&self.workspaces.as_ref().map(|c| &c.view)).map_err(js)
    }
    pub fn workspace_dialog_layout(&self, viewport: JsValue) -> Result<JsValue, JsValue> {
        let viewport=serde_wasm_bindgen::from_value(viewport).map_err(js)?;
        let page=self.session.state().dialog_presentation(layer_ui::DialogRole::Editor,viewport).single_pane();
        serialize(&self.workspaces.as_ref().map(|controller| controller.view.dialog_layout(page)))
    }
    pub fn workspace_input(&mut self, input: String) -> Result<JsValue, JsValue> {
        let input: WorkspaceInput = serde_json::from_str(&input).map_err(js)?;
        let c = self
            .workspaces
            .as_mut()
            .ok_or_else(|| js("Workspace storage is not ready."))?;
        match c.input(&mut self.session, input, js_sys::Date::now() as u64) {
            Ok(change) => serialize(&change),
            Err(error) => {
                c.set_error(error);
                serialize(&layer_ui::UiChange::default())
            }
        }
    }
    pub fn editing_state(&self) -> Result<String, JsValue> {
        serde_json::to_string(&self.session.editing_state()).map_err(js)
    }
    pub fn workspace_capture(&mut self) -> Result<String, JsValue> {
        serde_json::to_string(&self.session.capture_workspace().map_err(js)?).map_err(js)
    }
}
