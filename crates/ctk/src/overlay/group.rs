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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerPress { Close, Switch }

impl PopupTrigger {
    pub(crate) fn translated(self, [x, y]: [f32; 2]) -> Self { Self { rect: self.rect.translate(x, y), ..self } }

    pub fn press_while_open(owner: Option<Self>, pressed: Option<Self>) -> TriggerPress {
        match (owner, pressed) {
            (Some(owner), Some(pressed)) if owner.group == pressed.group && owner.node != pressed.node => TriggerPress::Switch,
            _ => TriggerPress::Close,
        }
    }

    pub fn hover_switches(owner: Self, hovered: Self) -> bool {
        owner.group.switch_on_hover && owner.group == hovered.group && owner.node != hovered.node
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_on_the_menu_owner_closes_it_however_it_was_opened_and_a_sibling_switches() {
        let bar = PopupGroup::menu_bar("bar");
        let pair = PopupGroup::siblings("pair");
        let trigger = |group, node| PopupTrigger { group, node: NodeId(node), rect: Rect::new(0.0, 0.0, 1.0, 1.0) };
        let (file, edit, blend) = (trigger(bar, 1), trigger(bar, 2), trigger(pair, 3));
        let mut owner = Some(file);
        let mut transitions = Vec::new();
        for (event, pressed, hovered) in [("hover Edit", None, Some(edit)), ("press Edit", Some(edit), None),
            ("press File", Some(file), None), ("press File", Some(file), None), ("press outside", None, None)] {
            let next = match (owner, pressed, hovered) {
                (Some(open), None, Some(hovered)) => Some(if PopupTrigger::hover_switches(open, hovered) { hovered } else { open }),
                (Some(_), pressed, None) => match PopupTrigger::press_while_open(owner, pressed) {
                    TriggerPress::Switch => pressed,
                    TriggerPress::Close => None,
                },
                (None, pressed, _) => pressed,
                _ => owner,
            };
            transitions.push((event, next.map(|t| t.node.0)));
            owner = next;
        }
        assert_eq!(transitions, [("hover Edit", Some(2)), ("press Edit", None), ("press File", Some(1)), ("press File", None), ("press outside", None)],
            "the owner's sequence: File open, hover switches to Edit, one press on Edit closes it");
        assert_eq!(PopupTrigger::press_while_open(Some(file), Some(edit)), TriggerPress::Switch);
        assert_eq!(PopupTrigger::press_while_open(Some(file), Some(blend)), TriggerPress::Close, "another group's trigger closes");
        assert_eq!(PopupTrigger::press_while_open(None, Some(file)), TriggerPress::Close, "a menu without a trigger closes");
        assert!(!PopupTrigger::hover_switches(blend, trigger(pair, 4)), "sibling groups switch on press only");
        assert!(!PopupTrigger::hover_switches(file, file));
    }
}
