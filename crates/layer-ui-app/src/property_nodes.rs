use std::cell::RefCell;
use std::collections::HashMap;

use layer_ui::Panel;
use ctk_scene::{Rect, TransformId, TransformTree};
use ctk::{ScrollAreaKey, ScrollBinding, SliderId};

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

    pub fn panel_slider_binding(
        &self,
        panel: Panel,
        id: &SliderId,
    ) -> Option<SliderTransformBinding> {
        self.panel_sliders.get(&(panel, id.clone())).copied()
    }

    pub fn panel_slider_transform(&self, panel: Panel, id: &SliderId) -> Option<TransformId> {
        self.panel_sliders
            .get(&(panel, id.clone()))
            .map(|b| b.transform_id)
    }

    pub fn layer_row_transform(&self, layer_id: u64) -> Option<TransformId> {
        self.layer_rows.get(&layer_id).copied()
    }
}

#[derive(Clone, Debug)]
pub struct PropertyNodeAllocator {
    inner: RefCell<(HashMap<PropertyTarget, TransformId>, TransformTree)>,
}

impl Default for PropertyNodeAllocator {
    fn default() -> Self {
        Self::new()
    }
}

impl PropertyNodeAllocator {
    pub fn new() -> Self {
        Self {
            inner: RefCell::new((HashMap::new(), TransformTree::new())),
        }
    }

    pub fn id_for(&self, target: PropertyTarget) -> TransformId {
        let mut inner = self.inner.borrow_mut();
        if let Some(&id) = inner.0.get(&target) {
            return id;
        }
        let id = inner.1.push(None, [0.0, 0.0], [1.0, 1.0]);
        inner.0.insert(target, id);
        id
    }

    pub fn lookup(&self, target: &PropertyTarget) -> Option<TransformId> {
        self.inner.borrow().0.get(target).copied()
    }

    pub fn slot_count(&self) -> usize {
        self.inner.borrow().1.len()
    }

    pub fn build_tree(&self) -> TransformTree {
        self.inner.borrow().1.clone()
    }
}
