use std::cell::RefCell;
use std::collections::HashMap;

use ctk::{ScrollAreaKey, ScrollBinding, StableTransformPool};
use ctk_scene::{Rect, TransformId, TransformTree};
use layer_ui::Panel;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SliderId {
    ToolbarSize(u32),
    ToolbarStrength(u32),
    ToolSetting(&'static str),
    LayerOpacity(u64),
    LayerProperty { layer: u64, key: String },
    ProofNumber(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PropertyTarget {
    Group(u32),
    CollapsedColumn(u32),
    Drawer(u32),
    Bubble(u32),
    Scroll(ScrollAreaKey),
    SliderThumb(Panel, SliderId),
    LayerRow(u64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderTransformBinding {
    pub transform_id: TransformId,
    pub track: Rect,
    pub vertical: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScenePropertyNodes {
    pub groups: HashMap<u32, TransformId>,
    pub collapsed_columns: HashMap<u32, TransformId>,
    pub drawers: HashMap<u32, TransformId>,
    pub bubbles: HashMap<u32, TransformId>,
    pub scrolls: HashMap<ScrollAreaKey, ScrollBinding>,
    pub sliders: HashMap<SliderId, SliderTransformBinding>,
    pub panel_sliders: HashMap<(Panel, SliderId), SliderTransformBinding>,
    pub layer_rows: HashMap<u64, TransformId>,
}

impl ScenePropertyNodes {
    pub fn group_transform(&self, group_id: u32) -> Option<TransformId> {
        self.groups.get(&group_id).copied()
    }

    pub fn collapsed_column_transform(&self, column_id: u32) -> Option<TransformId> {
        self.collapsed_columns.get(&column_id).copied()
    }

    pub fn drawer_transform(&self, drawer_key: u32) -> Option<TransformId> {
        self.drawers.get(&drawer_key).copied()
    }

    pub fn bubble_transform(&self, bubble_id: u32) -> Option<TransformId> {
        self.bubbles.get(&bubble_id).copied()
    }

    pub fn scroll_binding(&self, key: ScrollAreaKey) -> Option<ScrollBinding> {
        self.scrolls.get(&key).copied()
    }

    pub fn scroll_transform(&self, key: ScrollAreaKey) -> Option<TransformId> {
        self.scrolls.get(&key).map(|b| b.transform_id)
    }

    pub fn slider_binding(&self, id: &SliderId) -> Option<SliderTransformBinding> {
        self.sliders.get(id).copied()
    }

    pub fn slider_transform(&self, id: &SliderId) -> Option<TransformId> {
        self.sliders.get(id).map(|b| b.transform_id)
    }

    pub fn panel_slider_binding(&self, panel: Panel, id: &SliderId) -> Option<SliderTransformBinding> {
        self.panel_sliders.get(&(panel, id.clone())).copied()
    }

    pub fn panel_slider_transform(&self, panel: Panel, id: &SliderId) -> Option<TransformId> {
        self.panel_sliders.get(&(panel, id.clone())).map(|b| b.transform_id)
    }

    pub fn layer_row_transform(&self, layer_id: u64) -> Option<TransformId> {
        self.layer_rows.get(&layer_id).copied()
    }
}

#[derive(Clone, Debug, Default)]
pub struct PropertyNodeAllocator {
    pool: RefCell<StableTransformPool<PropertyTarget>>,
}

impl PropertyNodeAllocator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn id_for(&self, target: PropertyTarget) -> TransformId {
        self.pool.borrow_mut().id_for(target)
    }

    pub fn lookup(&self, target: &PropertyTarget) -> Option<TransformId> {
        self.pool.borrow().lookup(target)
    }

    pub fn slot_count(&self) -> usize {
        self.pool.borrow().slot_count()
    }

    pub fn build_tree(&self) -> TransformTree {
        let mut tree = TransformTree::new();
        self.pool.borrow().seed_tree(&mut tree);
        tree
    }
}
