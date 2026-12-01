use std::collections::BTreeMap;

use ctk_scene::Rect;

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ElementKind {
    TextRun,
    Slider,
    Toggle,
    Segmented,
    MenuButton,
    Icon,
    ListRow,
    Button,
    CustomDrawing,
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
    pub counts: BTreeMap<ElementKind, usize>,
    pub texts: Vec<String>,
    pub elements: Vec<InventoryElement>,
}

impl PanelInventory {
    pub fn new(panel: impl Into<String>, rect: Rect) -> Self {
        Self {
            panel: panel.into(),
            rect: rect.to_array(),
            counts: BTreeMap::new(),
            texts: Vec::new(),
            elements: Vec::new(),
        }
    }

    pub fn translated(&self, dx: f32, dy: f32) -> Self {
        if dx == 0.0 && dy == 0.0 {
            return self.clone();
        }
        let mut copy = self.clone();
        copy.rect[0] += dx;
        copy.rect[1] += dy;
        for el in &mut copy.elements {
            el.rect[0] += dx;
            el.rect[1] += dy;
        }
        copy
    }

    pub fn record(&mut self, kind: ElementKind, rect: Rect, text: Option<&str>) {
        *self.counts.entry(kind).or_insert(0) += 1;
        let owned = text.filter(|t| !t.is_empty()).map(str::to_owned);
        if let Some(t) = &owned {
            self.texts.push(t.clone());
        }
        self.elements.push(InventoryElement {
            kind,
            rect: rect.to_array(),
            text: owned,
        });
    }

    pub fn count(&self, kind: ElementKind) -> usize {
        self.counts.get(&kind).copied().unwrap_or(0)
    }

    pub fn total_elements(&self) -> usize {
        self.elements.len()
    }
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WorkspaceInventory {
    pub viewport: [f32; 2],
    pub scale: f32,
    pub work_area: [f32; 4],
    pub panels: BTreeMap<String, PanelInventory>,
}

impl WorkspaceInventory {
    pub fn new(viewport: [f32; 2], scale: f32, work_area: [f32; 4]) -> Self {
        Self {
            viewport,
            scale,
            work_area,
            panels: BTreeMap::new(),
        }
    }

    pub fn insert(&mut self, panel: PanelInventory) {
        self.panels.insert(panel.panel.clone(), panel);
    }
}
