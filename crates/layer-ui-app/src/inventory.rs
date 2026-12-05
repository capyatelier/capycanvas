use std::collections::BTreeMap;

use ctk_scene::Rect;

pub use layer_ui_kit::components::ElementKind;

impl crate::panel_ctx::PanelContentContext<'_> {
    pub(crate) fn with_inventory<R>(&mut self, draw: impl FnOnce(
        &mut crate::retained::CapyPaintCtx<'_>, &layer_ui_kit::CapyTheme,
        &mut dyn FnMut(ElementKind, Rect, Option<&str>),
    ) -> R) -> R {
        let clip = self.visible_clip();
        let mut record = PanelInventory::recorder(self.output.inventory.last_mut(), self.paint.scroll_y(), clip);
        draw(&mut self.paint, self.theme, &mut record)
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct InventoryElement {
    pub kind: ElementKind,
    pub rect: [f32; 4],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PanelInventory {
    pub panel: String,
    pub rect: [f32; 4],
    pub elements: Vec<InventoryElement>,
}

impl PanelInventory {
    pub fn new(panel: impl Into<String>, rect: Rect) -> Self {
        Self { panel: panel.into(), rect: rect.to_array(), ..Default::default() }
    }

    pub fn translated(&self, dx: f32, dy: f32) -> Self {
        let mut copy = self.clone();
        if dx == 0.0 && dy == 0.0 { return copy; }
        copy.rect[0] += dx;
        copy.rect[1] += dy;
        for el in &mut copy.elements { el.rect[0] += dx; el.rect[1] += dy; }
        copy
    }

    pub fn record(&mut self, kind: ElementKind, rect: Rect, text: Option<&str>) {
        let owned = text.filter(|t| !t.is_empty()).map(str::to_owned);
        self.elements.push(InventoryElement { kind, rect: rect.to_array(), text: owned });
    }

    pub(crate) fn recorder(inventory: Option<&mut Self>, scroll_y: f32, clip: Rect) -> impl FnMut(ElementKind, Rect, Option<&str>) + '_ {
        let mut inventory = inventory;
        move |kind, rect, text| {
            if let Some(panel) = inventory.as_deref_mut() { panel.record_visible(kind, rect, text, scroll_y, clip); }
        }
    }

    pub(crate) fn record_visible(&mut self, kind: ElementKind, rect: Rect, text: Option<&str>, scroll_y: f32, clip: Rect) {
        let r = rect.translate(0.0, -scroll_y);
        if r.width >= 1.0 && r.height >= 1.0 && !r.intersect(clip).is_empty() { self.record(kind, r, text); }
    }
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HeaderInventory {
    pub rect: [f32; 4],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_switcher: Option<[f32; 4]>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PaintedTextRun {
    pub text: String,
    pub rect: [f32; 4],
    pub font_family: String,
    pub font_size: f32,
    pub font_weight: f32,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WorkspaceInventory {
    #[serde(default)]
    pub header: HeaderInventory,
    #[serde(default)]
    pub text_runs: Vec<PaintedTextRun>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rail_separators: Vec<[f32; 4]>,
    pub viewport: [f32; 2],
    pub scale: f32,
    pub work_area: [f32; 4],
    pub panels: BTreeMap<String, PanelInventory>,
}

impl WorkspaceInventory {
    pub fn new(viewport: [f32; 2], scale: f32, work_area: [f32; 4]) -> Self {
        Self { viewport, scale, work_area, ..Default::default() }
    }
    pub(crate) fn record_text_runs(&mut self, scene: &ctk_scene::SceneTransaction) {
        use ctk_scene::FontFamilyKind;
        for (run, rect) in scene.text_runs_in_view().filter(|(run, _)| !run.glyph_fragment) {
            let family = match run.family {
                FontFamilyKind::SansSerif => "sans-serif",
                FontFamilyKind::Serif => "serif",
                FontFamilyKind::Monospace => "monospace",
            };
            self.text_runs.push(PaintedTextRun { text: run.text.to_string(), rect: rect.to_array(), font_family: family.into(),
                font_size: run.font_size, font_weight: run.font_weight });
        }
    }
    pub fn insert(&mut self, panel: PanelInventory) { self.panels.insert(panel.panel.clone(), panel); }
}
