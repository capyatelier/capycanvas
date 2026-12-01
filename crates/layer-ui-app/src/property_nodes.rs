use std::collections::HashMap;

use layer_ui::Panel;
use ctk_scene::{Rect, TransformId, TransformTree};
use ctk::{ScrollBinding, ScrollKey, SliderId};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PropertyTarget {
    Group(u32),
    CollapsedColumn(u32),
    Drawer(u32),
    Bubble(u32),
    Scroll(ScrollKey),
    SliderThumb(Panel, SliderId),
    LayerRow(u64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderTransformBinding {
    pub transform_id: TransformId,
    pub track: Rect,
    pub vertical: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SubtreeTransform {
    pub id: TransformId,
    pub parent: Option<TransformId>,
    pub translation: [f32; 2],
    pub scale: [f32; 2],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScenePropertyNodes {
    pub groups: HashMap<u32, TransformId>,
    pub collapsed_columns: HashMap<u32, TransformId>,
    pub drawers: HashMap<u32, TransformId>,
    pub bubbles: HashMap<u32, TransformId>,
    pub scrolls: HashMap<ScrollKey, ScrollBinding>,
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

    pub fn scroll_binding(&self, key: ScrollKey) -> Option<ScrollBinding> {
        self.scrolls.get(&key).copied()
    }

    pub fn scroll_transform(&self, key: ScrollKey) -> Option<TransformId> {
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
    ids: HashMap<PropertyTarget, TransformId>,
    next_id: u32,
}

impl Default for PropertyNodeAllocator {
    fn default() -> Self {
        Self::new()
    }
}

impl PropertyNodeAllocator {
    pub fn new() -> Self {
        Self {
            ids: HashMap::new(),
            next_id: 1,
        }
    }

    pub fn id_for(&mut self, target: PropertyTarget) -> TransformId {
        if let Some(&id) = self.ids.get(&target) {
            return id;
        }
        let id = TransformId(self.next_id);
        self.next_id += 1;
        self.ids.insert(target, id);
        id
    }

    pub fn lookup(&self, target: &PropertyTarget) -> Option<TransformId> {
        self.ids.get(target).copied()
    }

    pub fn slot_count(&self) -> usize {
        self.next_id as usize
    }

    pub fn build_tree(&self) -> TransformTree {
        let mut tree = TransformTree::new();
        while tree.len() < self.slot_count() {
            tree.push(None, [0.0, 0.0], [1.0, 1.0]);
        }
        tree
    }
}

pub fn write_transform_node(
    tree: &mut TransformTree,
    id: TransformId,
    parent: Option<TransformId>,
    translation: [f32; 2],
    scale: [f32; 2],
) {
    while tree.len() <= id.0 as usize {
        tree.push(None, [0.0, 0.0], [1.0, 1.0]);
    }
    if let Some(node) = tree.get_mut(id) {
        node.parent = parent;
        node.translation = translation;
        node.scale = scale;
    }
}
