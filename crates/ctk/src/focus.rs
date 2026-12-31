use std::hash::Hash;

use accesskit::NodeId;

use ctk_scene::Rect;

use crate::mount::{MountId, MountRegistry};
use crate::text_edit::{
    activation_key, KeyPress, KEYSYM_DOWN, KEYSYM_ISO_LEFT_TAB, KEYSYM_LEFT, KEYSYM_RIGHT,
    KEYSYM_TAB, KEYSYM_UP,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusDirection {
    Left,
    Right,
    Up,
    Down,
}

pub fn step_direction(key: &KeyPress) -> Option<FocusDirection> {
    if key.modifiers.chorded() {
        return None;
    }
    match key.keysym {
        KEYSYM_LEFT => Some(FocusDirection::Left),
        KEYSYM_RIGHT => Some(FocusDirection::Right),
        KEYSYM_UP => Some(FocusDirection::Up),
        KEYSYM_DOWN => Some(FocusDirection::Down),
        _ => None,
    }
}

pub fn step_directional(
    entries: &[(NodeId, Option<Rect>)],
    current: Option<NodeId>,
    direction: FocusDirection,
) -> Option<NodeId> {
    if entries.is_empty() {
        return None;
    }
    let Some(idx) = current.and_then(|node| entries.iter().position(|(id, _)| *id == node)) else {
        return Some(entries[0].0);
    };
    let next = || entries[(idx + 1) % entries.len()].0;
    let prev = || entries[(idx + entries.len() - 1) % entries.len()].0;
    match direction {
        FocusDirection::Right => Some(next()),
        FocusDirection::Left => Some(prev()),
        FocusDirection::Down | FocusDirection::Up => {
            let down = direction == FocusDirection::Down;
            let center = |rect: Rect| [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
            let found = entries[idx].1.map(center).and_then(|cur| {
                entries
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != idx)
                    .filter_map(|(_, &(node, rect))| {
                        let c = center(rect?);
                        let dy = if down { c[1] - cur[1] } else { cur[1] - c[1] };
                        (dy > 4.0).then_some((node, dy, (c[0] - cur[0]).abs()))
                    })
                    .min_by(|a, b| (a.1 * 4.0 + a.2).total_cmp(&(b.1 * 4.0 + b.2)))
                    .map(|(node, _, _)| node)
            });
            Some(found.unwrap_or_else(|| if down { next() } else { prev() }))
        }
    }
}

pub fn traversal_direction(key: &KeyPress) -> Option<bool> {
    let plain = !key.modifiers.chorded();
    (plain && matches!(key.keysym, KEYSYM_TAB | KEYSYM_ISO_LEFT_TAB))
        .then_some(key.modifiers.shift || key.keysym == KEYSYM_ISO_LEFT_TAB)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FocusScopeId(pub u64);

impl FocusScopeId {
    pub const ROOT: Self = Self(0);
    pub fn modal(dialog: NodeId) -> Self { Self(crate::hash_key(("modal-dialog", dialog.0))) }
    pub fn popover(generation: u64) -> Self { Self(crate::hash_key(("popover-scope", generation))) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModalFocus {
    pub scope: FocusScopeId,
    pub initial: NodeId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FocusScopeKind {
    Root,
    Drawer,
    Popover,
    MenuCascade,
    ModalDialog,
    InlineEditor,
}

impl FocusScopeKind {
    pub const fn traps_traversal(self) -> bool {
        matches!(self, Self::ModalDialog | Self::MenuCascade | Self::InlineEditor)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FocusModality {
    #[default]
    Programmatic,
    Pointer,
    Keyboard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FocusEntry {
    pub node: NodeId,
    pub mount: MountId,
    pub part_key: u64,
    pub scope: FocusScopeId,
    pub takes_text: bool,
    pub takes_space: bool,
    pub scroll_reveal: Option<(ctk_scene::TransformId, i32, i32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EscapeAction {
    ImePreedit,
    InlineEditor,
    MenuCascade,
    ModalDialog,
    Popover,
    ClearFocus,
    Unhandled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FocusScope {
    id: FocusScopeId,
    kind: FocusScopeKind,
    opener: Option<(MountId, NodeId)>,
}

#[derive(Clone, Debug)]
pub struct FocusManager {
    scopes: Vec<FocusScope>,
    entries: Vec<FocusEntry>,
    focused: Option<NodeId>,
    focused_mount: Option<MountId>,
    focused_takes_text: bool,
    modality: FocusModality,
    primary_input: crate::PrimaryInput,
    on_screen_keyboard: bool,
    ime_composing: bool,
    blurred_scope: Option<FocusScopeId>,
    next_scope_id: u64,
}

impl Default for FocusManager {
    fn default() -> Self {
        Self::new()
    }
}

impl FocusManager {
    pub fn new() -> Self {
        Self {
            scopes: vec![FocusScope {
                id: FocusScopeId::ROOT,
                kind: FocusScopeKind::Root,
                opener: None,
            }],
            entries: Vec::new(),
            focused: None,
            focused_mount: None,
            focused_takes_text: false,
            modality: FocusModality::Programmatic,
            primary_input: crate::PrimaryInput::Mouse,
            on_screen_keyboard: false,
            ime_composing: false,
            blurred_scope: None,
            next_scope_id: 1,
        }
    }

    pub fn set_primary_input(&mut self, input: crate::PrimaryInput) { self.primary_input = input; }
    pub fn primary_input(&self) -> crate::PrimaryInput { self.primary_input }
    pub fn set_on_screen_keyboard(&mut self, shown: bool) { self.on_screen_keyboard = shown; }
    pub fn on_screen_keyboard(&self) -> bool { self.on_screen_keyboard }
    pub fn suppress_modal_refocus(&mut self) { self.blurred_scope = Some(self.active_scope()); }

    pub fn begin_frame(&mut self) {
        self.entries.clear();
    }

    pub fn register(&mut self, entry: FocusEntry) {
        if self.focused == Some(entry.node) {
            self.focused_mount = Some(entry.mount);
        }
        if !self.entries.iter().any(|existing| existing.node == entry.node) {
            self.entries.push(entry);
        }
    }

    pub fn entries(&self) -> &[FocusEntry] {
        &self.entries
    }

    pub fn focused(&self) -> Option<NodeId> {
        self.focused
    }

    pub fn focused_entry(&self) -> Option<&FocusEntry> {
        let node = self.focused?;
        self.entries.iter().find(|entry| entry.node == node)
    }

    pub fn contains_entry(&self, node: NodeId) -> bool {
        self.entries.iter().any(|entry| entry.node == node)
    }

    pub fn mount_of(&self, node: NodeId) -> Option<MountId> {
        self.entries
            .iter()
            .find(|entry| entry.node == node)
            .map(|entry| entry.mount)
            .or_else(|| (self.focused == Some(node)).then_some(self.focused_mount).flatten())
    }

    pub fn hit_of(&self, node: NodeId) -> Option<crate::LocalHit> {
        self.admits(node)
            .then(|| self.entries.iter().find(|entry| entry.node == node))
            .flatten()
            .map(|entry| crate::LocalHit::probe(entry.mount, entry.part_key))
    }

    pub fn focus_visible(&self) -> bool {
        self.focused.is_some() && self.modality == FocusModality::Keyboard
    }

    pub fn modality(&self) -> FocusModality {
        self.modality
    }

    pub fn active_scope(&self) -> FocusScopeId {
        self.scopes.last().map_or(FocusScopeId::ROOT, |scope| scope.id)
    }

    pub fn active_scope_kind(&self) -> FocusScopeKind {
        self.scopes.last().map_or(FocusScopeKind::Root, |scope| scope.kind)
    }

    pub fn set_ime_composing(&mut self, composing: bool) {
        self.ime_composing = composing;
    }

    pub fn is_ime_composing(&self) -> bool {
        self.ime_composing
    }

    pub fn focused_takes_text(&self) -> bool {
        self.focused_entry().map_or(self.focused_takes_text, |e| e.takes_text)
    }

    pub fn set_focused_takes_text(&mut self, takes_text: bool) {
        self.focused_takes_text = takes_text;
    }

    pub fn set_focus(&mut self, node: Option<NodeId>, modality: FocusModality) -> bool {
        if node.is_some_and(|node| !self.admits(node)) {
            return false;
        }
        let next_modality = if node.is_some() { modality } else { FocusModality::Programmatic };
        if node.is_some() {
            self.blurred_scope = None;
        }
        if self.focused == node && self.modality == next_modality {
            return false;
        }
        self.focused = node;
        let entry = node.and_then(|id| self.entries.iter().find(|entry| entry.node == id));
        self.focused_mount = entry.map(|e| e.mount);
        self.focused_takes_text = entry.is_some_and(|e| e.takes_text);
        self.modality = next_modality;
        true
    }

    pub fn push_scope(
        &mut self,
        kind: FocusScopeKind,
        opener: Option<(MountId, NodeId)>,
    ) -> FocusScopeId {
        let id = FocusScopeId(self.next_scope_id);
        self.next_scope_id += 1;
        self.scopes.push(FocusScope { id, kind, opener });
        id
    }

    fn modal_scope(&self) -> Option<usize> {
        self.scopes.iter().rposition(|scope| scope.kind == FocusScopeKind::ModalDialog)
    }

    fn in_scope(&self, node: NodeId, scope: FocusScopeId) -> bool {
        self.entries.iter().any(|entry| entry.node == node && entry.scope == scope)
    }

    fn admits(&self, node: NodeId) -> bool {
        self.modal_scope().is_none_or(|index| self.in_scope(node, self.scopes[index].id))
    }

    pub fn sync_modal<K: Eq + Hash + Clone>(
        &mut self,
        modal: Option<ModalFocus>,
        mounts: &MountRegistry<K>,
    ) -> bool {
        let prev = self.focused;
        let current = self.modal_scope();
        let Some(modal) = modal else {
            self.blurred_scope = None;
            let Some(index) = current else { return false };
            let opener = self.scopes.remove(index).opener;
            let restore = opener
                .filter(|&(mount, node)| mounts.is_live(mount) && self.contains_entry(node))
                .map(|(_, node)| node);
            self.set_focus(restore, self.modality);
            return self.focused != prev;
        };
        if current.is_none_or(|index| self.scopes[index].id != modal.scope) {
            self.blurred_scope = None;
            let opener = match current {
                Some(index) => self.scopes.remove(index).opener,
                None => self.focused.zip(self.focused_mount).map(|(node, mount)| (mount, node)),
            };
            self.scopes.push(FocusScope { id: modal.scope, kind: FocusScopeKind::ModalDialog, opener });
        }
        if self.focused.is_none_or(|node| !self.in_scope(node, modal.scope))
            && !(self.focused.is_none() && self.blurred_scope == Some(modal.scope))
        {
            let initial = if self.primary_input == crate::PrimaryInput::Touch
                && self.entries.iter().any(|entry| entry.node == modal.initial && entry.takes_text)
            {
                self.entries.iter().find(|entry| entry.scope == modal.scope && !entry.takes_text).map(|entry| entry.node)
            } else { Some(modal.initial) };
            self.set_focus(initial, self.modality);
        }
        self.focused != prev
    }

    pub fn replace_scope_opener(&mut self, kind: FocusScopeKind, opener: Option<(MountId, NodeId)>) {
        if let Some(scope) = self.scopes.iter_mut().rev().find(|scope| scope.kind == kind) {
            scope.opener = opener;
        }
    }

    pub fn menu_opener(&self) -> Option<(MountId, NodeId)> {
        self.scopes.iter().rev().find(|scope| scope.kind == FocusScopeKind::MenuCascade)?.opener
    }

    pub fn pop_scope<K: Eq + Hash + Clone>(
        &mut self,
        kind: FocusScopeKind,
        mounts: &MountRegistry<K>,
    ) -> Option<NodeId> {
        let (target, _) = self.pop_scope_target(kind, mounts);
        if let Some(node) = target {
            self.focused = Some(node);
            self.focused_mount = self.mount_of(node);
            return Some(node);
        }
        self.focused
    }

    pub fn pop_scope_target<K: Eq + Hash + Clone>(
        &mut self,
        kind: FocusScopeKind,
        mounts: &MountRegistry<K>,
    ) -> (Option<NodeId>, bool) {
        let Some(pos) = self
            .scopes
            .iter()
            .rposition(|scope| scope.kind == kind && scope.id != FocusScopeId::ROOT)
        else {
            return (None, false);
        };
        let popped = self.scopes.remove(pos);
        if self.blurred_scope == Some(popped.id) {
            self.blurred_scope = None;
        }
        if let Some((mount, node)) = popped.opener
            && mounts.is_live(mount)
            && (self.entries.is_empty() || self.contains_entry(node))
        {
            return (Some(node), true);
        }
        if self.focused_entry().is_some_and(|e| e.scope == popped.id) {
            self.focused = None;
            self.focused_mount = None;
        }
        (None, true)
    }

    pub fn reconcile_mounts<K: Eq + Hash + Clone>(&mut self, mounts: &MountRegistry<K>) -> bool {
        let prev = self.focused;
        if let Some(focused) = self.focused {
            if let Some(entry) = self.entries.iter().find(|entry| entry.node == focused) {
                self.focused_mount = Some(entry.mount);
                if !mounts.is_live(entry.mount) {
                    self.focused = None;
                    self.focused_mount = None;
                }
            } else if let Some(mount) = self.focused_mount
                && (!mounts.is_live(mount) || !self.entries.is_empty())
            {
                self.focused = None;
                self.focused_mount = None;
            }
        }
        let entries = &self.entries;
        for scope in &mut self.scopes {
            if let Some((mount, node)) = scope.opener
                && (!mounts.is_live(mount)
                    || (!entries.is_empty() && !entries.iter().any(|e| e.node == node)))
            {
                scope.opener = None;
            }
        }
        self.focused != prev
    }

    pub fn peek_traverse(&self, backwards: bool) -> Option<NodeId> {
        self.peek_traverse_in(None, backwards)
    }

    pub fn peek_traverse_in(&self, scope: Option<FocusScopeId>, backwards: bool) -> Option<NodeId> {
        let trap_scope = self
            .scopes
            .iter()
            .rev()
            .find(|scope| scope.kind.traps_traversal())
            .map(|scope| scope.id)
            .or(scope);
        let candidates: Vec<NodeId> = self
            .entries
            .iter()
            .filter(|entry| trap_scope.is_none_or(|scope_id| entry.scope == scope_id))
            .map(|entry| entry.node)
            .collect();
        let current = self.focused.and_then(|cur| candidates.iter().position(|&id| id == cur));
        if candidates.is_empty() || (current.is_none() && trap_scope.is_none()) {
            return None;
        }
        let next = match current {
            Some(idx) if backwards => candidates[(idx + candidates.len() - 1) % candidates.len()],
            Some(idx) => candidates[(idx + 1) % candidates.len()],
            None if backwards => *candidates.last().unwrap(),
            None => candidates[0],
        };
        Some(next)
    }

    pub fn traverse(&mut self, backwards: bool) -> Option<NodeId> {
        let next = self.peek_traverse_in(None, backwards)?;
        let mount = self.mount_of(next);
        self.focused = Some(next);
        self.focused_mount = mount;
        self.modality = FocusModality::Keyboard;
        Some(next)
    }

    pub fn control_takes_key(&self, key: &KeyPress) -> bool {
        if self.ime_composing && !key.modifiers.primary() {
            return true;
        }
        let active = self.active_scope_kind();
        if matches!(
            active,
            FocusScopeKind::InlineEditor | FocusScopeKind::MenuCascade | FocusScopeKind::ModalDialog
        ) {
            return true;
        }
        let Some(entry) = self.focused_entry() else {
            return false;
        };
        if entry.takes_text {
            return true;
        }
        entry.takes_space && activation_key(key)
    }

    pub fn unwind_escape(&mut self) -> EscapeAction {
        if self.ime_composing {
            return EscapeAction::ImePreedit;
        }
        match self.active_scope_kind() {
            FocusScopeKind::InlineEditor => EscapeAction::InlineEditor,
            FocusScopeKind::MenuCascade => EscapeAction::MenuCascade,
            FocusScopeKind::ModalDialog => EscapeAction::ModalDialog,
            FocusScopeKind::Popover => EscapeAction::Popover,
            FocusScopeKind::Root | FocusScopeKind::Drawer => {
                if self.focused.take().is_some() {
                    self.modality = FocusModality::Programmatic;
                    EscapeAction::ClearFocus
                } else {
                    EscapeAction::Unhandled
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_edit::{KeyModifiers, KEYSYM_SPACE};

    #[test]
    fn ime_composing_takes_plain_keys_but_allows_primary_shortcuts() {
        let mut focus = FocusManager::new();
        focus.set_ime_composing(true);
        let plain = KeyModifiers::default();
        let ctrl = KeyModifiers { ctrl: true, ..plain };
        let press = |keysym, modifiers| KeyPress { keysym, utf8: String::new(), modifiers };
        assert!(focus.control_takes_key(&press(u32::from(b'b'), plain)));
        assert!(focus.control_takes_key(&press(KEYSYM_SPACE, plain)));
        assert!(!focus.control_takes_key(&press(u32::from(b'z'), ctrl)));
        assert!(!focus.control_takes_key(&press(u32::from(b's'), ctrl)));
    }

    #[test]
    fn touch_modal_does_not_focus_its_initial_text_field_until_selected() {
        let mut mounts = MountRegistry::new();
        let mount = mounts.mount(&"dialog");
        let field = NodeId(20);
        let close = NodeId(21);
        let scope = FocusScopeId::modal(NodeId(10));
        for (input, expected) in [(crate::PrimaryInput::Touch, close), (crate::PrimaryInput::Mouse, field)] {
            let mut focus = FocusManager::new();
            focus.set_primary_input(input);
            for (node, takes_text) in [(field, true), (close, false)] {
                focus.register(FocusEntry { node, mount, part_key: node.0, scope, takes_text, takes_space: !takes_text, scroll_reveal: None });
            }
            assert!(focus.sync_modal(Some(ModalFocus { scope, initial: field }), &mounts));
            assert_eq!(focus.focused(), Some(expected));
            focus.set_focus(Some(field), FocusModality::Pointer);
            assert!(focus.focused_takes_text());
            assert!(!focus.sync_modal(Some(ModalFocus { scope, initial: field }), &mounts));
            assert_eq!(focus.focused(), Some(field));
        }
    }

    #[test]
    fn blurred_modal_scope_does_not_refocus_initial_field_until_reselected_or_reopened() {
        let mut mounts = MountRegistry::new();
        let mount = mounts.mount(&"dialog");
        let field = NodeId(20);
        let scope = FocusScopeId::modal(NodeId(10));
        let mut focus = FocusManager::new();
        focus.set_primary_input(crate::PrimaryInput::Mouse);
        focus.register(FocusEntry {
            node: field,
            mount,
            part_key: field.0,
            scope,
            takes_text: true,
            takes_space: false,
            scroll_reveal: None,
        });
        assert!(focus.sync_modal(Some(ModalFocus { scope, initial: field }), &mounts));
        assert_eq!(focus.focused(), Some(field));

        focus.set_focus(None, FocusModality::Programmatic);
        focus.suppress_modal_refocus();
        assert!(!focus.sync_modal(Some(ModalFocus { scope, initial: field }), &mounts));
        assert_eq!(focus.focused(), None);

        assert!(focus.set_focus(Some(field), FocusModality::Pointer));
        assert_eq!(focus.focused(), Some(field));

        focus.set_focus(None, FocusModality::Programmatic);
        focus.suppress_modal_refocus();
        assert!(!focus.sync_modal(None, &mounts));
        assert!(focus.sync_modal(Some(ModalFocus { scope, initial: field }), &mounts));
        assert_eq!(focus.focused(), Some(field));
    }

    #[test]
    fn focus_traversal_traps_modal_and_restores_opener_on_pop() {
        let mut mounts = MountRegistry::new();
        let opener_mount = mounts.mount(&"layers");
        let menu_mount = mounts.mount(&"menu");

        let mut fm = FocusManager::new();
        let opener_node = NodeId(10);
        let item_a = NodeId(20);
        let item_b = NodeId(21);

        fm.register(FocusEntry {
            node: opener_node,
            mount: opener_mount,
            part_key: 1,
            scope: FocusScopeId::ROOT,
            takes_text: false,
            takes_space: true,
            scroll_reveal: None,
        });
        fm.set_focus(Some(opener_node), FocusModality::Keyboard);
        assert!(fm.focus_visible());
        assert!(fm.control_takes_key(&KeyPress {
            keysym: KEYSYM_SPACE,
            utf8: " ".into(),
            modifiers: KeyModifiers::default(),
        }));

        let menu_scope = fm.push_scope(FocusScopeKind::MenuCascade, Some((opener_mount, opener_node)));
        fm.register(FocusEntry {
            node: item_a,
            mount: menu_mount,
            part_key: 2,
            scope: menu_scope,
            takes_text: false,
            takes_space: true,
            scroll_reveal: None,
        });
        fm.register(FocusEntry {
            node: item_b,
            mount: menu_mount,
            part_key: 3,
            scope: menu_scope,
            takes_text: false,
            takes_space: true,
            scroll_reveal: None,
        });

        assert_eq!(fm.traverse(false), Some(item_a));
        assert_eq!(fm.traverse(false), Some(item_b));
        assert_eq!(fm.traverse(false), Some(item_a));
        assert_eq!(fm.unwind_escape(), EscapeAction::MenuCascade);

        let restored = fm.pop_scope(FocusScopeKind::MenuCascade, &mounts);
        assert_eq!(restored, Some(opener_node));
        assert_eq!(fm.focused(), Some(opener_node));
    }

    #[test]
    fn tab_moves_focus_from_a_focused_control_or_inside_a_dialog_and_otherwise_stays_a_shortcut() {
        let mut mounts = MountRegistry::new();
        let (panel, dialog) = (mounts.mount(&"panel"), mounts.mount(&"dialog"));
        let entry = |node, mount, scope, takes_text| FocusEntry { node: NodeId(node), mount, part_key: node, scope, takes_text, takes_space: !takes_text, scroll_reveal: None };
        let mut fm = FocusManager::new();
        for node in [10, 11] { fm.register(entry(node, panel, FocusScopeId::ROOT, false)); }
        let tab = KeyPress { keysym: KEYSYM_TAB, utf8: String::new(), modifiers: KeyModifiers::default() };
        let shift_tab = KeyPress { modifiers: KeyModifiers { shift: true, ..Default::default() }, ..tab.clone() };
        let ctrl_tab = KeyPress { modifiers: KeyModifiers { ctrl: true, ..Default::default() }, ..tab.clone() };
        assert_eq!([&tab, &shift_tab, &ctrl_tab].map(traversal_direction), [Some(false), Some(true), None]);

        let canvas = NodeId(8);
        for focus in [None, Some(canvas)] {
            fm.set_focus(focus, FocusModality::Pointer);
            assert_eq!(fm.peek_traverse(false), None, "Tab from {focus:?} belongs to the shortcut map");
        }
        fm.set_focus(Some(NodeId(10)), FocusModality::Keyboard);
        assert_eq!(fm.traverse(false), Some(NodeId(11)));

        let scope = fm.push_scope(FocusScopeKind::ModalDialog, Some((panel, NodeId(11))));
        for node in [20, 21] { fm.register(entry(node, dialog, scope, true)); }
        fm.set_focus(Some(canvas), FocusModality::Pointer);
        assert_eq!(fm.traverse(false), Some(NodeId(20)), "a dialog takes Tab even before a field has focus");
        assert_eq!(fm.traverse(false), Some(NodeId(21)));
        assert_eq!(fm.traverse(true), Some(NodeId(20)));
    }

    #[test]
    fn ime_preedit_owns_escape_and_stale_opener_is_ignored() {
        let mut mounts = MountRegistry::new();
        let opener_mount = mounts.mount(&"row-1");
        let mut fm = FocusManager::new();
        let _ = fm.push_scope(FocusScopeKind::InlineEditor, Some((opener_mount, NodeId(50))));
        fm.set_ime_composing(true);
        assert_eq!(fm.unwind_escape(), EscapeAction::ImePreedit);

        fm.set_ime_composing(false);
        assert_eq!(fm.unwind_escape(), EscapeAction::InlineEditor);

        mounts.unmount(&"row-1");
        let restored = fm.pop_scope(FocusScopeKind::InlineEditor, &mounts);
        assert_eq!(restored, None);
    }

    #[test]
    fn directional_step_moves_across_rows_wraps_horizontally_and_handles_missing_rects() {
        let key = |keysym| KeyPress { keysym, utf8: String::new(), modifiers: KeyModifiers::default() };
        assert_eq!(step_direction(&key(KEYSYM_LEFT)), Some(FocusDirection::Left));
        assert_eq!(step_direction(&key(KEYSYM_RIGHT)), Some(FocusDirection::Right));
        assert_eq!(step_direction(&key(KEYSYM_UP)), Some(FocusDirection::Up));
        assert_eq!(step_direction(&key(KEYSYM_DOWN)), Some(FocusDirection::Down));
        let chorded = KeyPress { modifiers: KeyModifiers { ctrl: true, ..Default::default() }, ..key(KEYSYM_DOWN) };
        assert_eq!(step_direction(&chorded), None);

        assert_eq!(step_directional(&[], None, FocusDirection::Down), None);

        let grid = [
            (NodeId(1), Some(Rect::new(0.0, 0.0, 40.0, 40.0))),
            (NodeId(2), Some(Rect::new(50.0, 0.0, 40.0, 40.0))),
            (NodeId(3), Some(Rect::new(0.0, 50.0, 40.0, 40.0))),
            (NodeId(4), Some(Rect::new(50.0, 50.0, 40.0, 40.0))),
        ];
        assert_eq!(step_directional(&grid, None, FocusDirection::Right), Some(NodeId(1)));
        assert_eq!(step_directional(&grid, Some(NodeId(1)), FocusDirection::Right), Some(NodeId(2)));
        assert_eq!(step_directional(&grid, Some(NodeId(4)), FocusDirection::Right), Some(NodeId(1)));
        assert_eq!(step_directional(&grid, Some(NodeId(1)), FocusDirection::Left), Some(NodeId(4)));
        assert_eq!(step_directional(&grid, Some(NodeId(1)), FocusDirection::Down), Some(NodeId(3)));
        assert_eq!(step_directional(&grid, Some(NodeId(2)), FocusDirection::Down), Some(NodeId(4)));
        assert_eq!(step_directional(&grid, Some(NodeId(4)), FocusDirection::Up), Some(NodeId(2)));
        assert_eq!(step_directional(&grid, Some(NodeId(3)), FocusDirection::Up), Some(NodeId(1)));
        assert_eq!(step_directional(&grid, Some(NodeId(3)), FocusDirection::Down), Some(NodeId(4)));
        assert_eq!(step_directional(&grid, Some(NodeId(1)), FocusDirection::Up), Some(NodeId(4)));

        let unmeasured = [(NodeId(10), None), (NodeId(11), None)];
        assert_eq!(step_directional(&unmeasured, Some(NodeId(10)), FocusDirection::Down), Some(NodeId(11)));
        assert_eq!(step_directional(&unmeasured, Some(NodeId(10)), FocusDirection::Up), Some(NodeId(11)));
    }

    #[test]
    fn hit_of_resolves_registered_entries_and_respects_modal_scope() {
        let mut mounts = MountRegistry::new();
        let root_mount = mounts.mount(&"root");
        let dialog_mount = mounts.mount(&"dialog");
        let mut fm = FocusManager::new();
        fm.register(FocusEntry {
            node: NodeId(10),
            mount: root_mount,
            part_key: 101,
            scope: FocusScopeId::ROOT,
            takes_text: false,
            takes_space: false,
            scroll_reveal: None,
        });
        assert_eq!(fm.hit_of(NodeId(10)), Some(crate::LocalHit::probe(root_mount, 101)));
        assert_eq!(fm.hit_of(NodeId(99)), None);

        let modal = fm.push_scope(FocusScopeKind::ModalDialog, None);
        fm.register(FocusEntry {
            node: NodeId(20),
            mount: dialog_mount,
            part_key: 202,
            scope: modal,
            takes_text: false,
            takes_space: false,
            scroll_reveal: None,
        });
        assert_eq!(fm.hit_of(NodeId(20)), Some(crate::LocalHit::probe(dialog_mount, 202)));
        assert_eq!(fm.hit_of(NodeId(10)), None);
    }
}
