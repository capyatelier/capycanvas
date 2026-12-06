use accesskit::NodeId;
use ctk_scene::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PopupGroup { pub id: u64, pub switch_on_hover: bool }

impl PopupGroup {
    pub fn menu_bar(name: &str) -> Self { Self { id: crate::hash_key(name), switch_on_hover: true } }
    pub fn siblings(name: &str) -> Self { Self { id: crate::hash_key(name), switch_on_hover: false } }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupTrigger { pub group: PopupGroup, pub node: NodeId, pub rect: Rect }

impl PopupTrigger {
    pub(crate) fn translated(self, [x, y]: [f32; 2]) -> Self { Self { rect: self.rect.translate(x, y), ..self } }
}
