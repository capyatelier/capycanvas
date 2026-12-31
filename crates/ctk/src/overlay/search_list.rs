use accesskit::NodeId;
use ctk_scene::{Rect, SurfaceEntry, SurfaceId, SurfacePreset};

use super::dialog::{SearchDialogState, SearchKeyAction};
use super::popover::Popover;
use super::stack::step_among;
use crate::{ImeEvent, KeyPress, PointerEvent, ScrollAreaKey, TextFieldEvent, Update};

#[derive(Clone, Debug, PartialEq)]
pub enum SearchListEvent<K> { Query(String), Pick(K), Close }

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SearchListPlace { pub anchor: Rect, pub opener: Option<NodeId>, pub surface: Option<SurfaceId> }

pub struct SearchList<K> {
    search: SearchDialogState,
    popover: Popover<Rect>,
    place: SearchListPlace,
    query: Option<String>,
    cursor: Option<K>,
    pointer: Option<[f32; 2]>,
}

impl<K: Copy + PartialEq> SearchList<K> {
    pub fn new(results: ScrollAreaKey) -> Self {
        Self { search: SearchDialogState::new(results), popover: Popover::default(), place: SearchListPlace::default(), query: None, cursor: None, pointer: None }
    }

    pub fn search(&self) -> &SearchDialogState { &self.search }
    pub fn search_mut(&mut self) -> &mut SearchDialogState { &mut self.search }
    pub fn anchor(&self) -> Option<Rect> { self.popover.open_key() }
    pub fn is_open(&self) -> bool { self.anchor().is_some() }
    pub fn opener(&self) -> Option<NodeId> { self.place.opener }
    pub fn generation(&self) -> Option<u64> { self.popover.generation() }
    pub fn surface_entry(&self) -> Option<SurfaceEntry> {
        Some(SurfaceEntry { parent: self.place.surface, ..SurfaceEntry::new(self.popover.surface_id()?, SurfacePreset::POPUP_MODAL) })
    }
    pub fn revision(&self) -> (u64, u64, u64) { (self.popover.revision(), self.search.field().revision(), self.search.results().revision()) }
    pub fn cursor(&self) -> Option<K> { self.cursor }
    pub fn open_next_at(&mut self, place: SearchListPlace) { self.place = place; }

    pub fn sync(&mut self, query: Option<&str>, rows: &[K], start: Option<K>, pointer: Option<[f32; 2]>, font_size: f32) -> Option<bool> {
        let was = std::mem::replace(&mut self.query, query.map(str::to_owned));
        match (was, query) {
            (None, Some(query)) => {
                self.popover.open(self.place.anchor);
                self.search.sync(true, None, query, font_size);
                self.pointer = pointer;
                self.show(start);
                Some(true)
            }
            (Some(_), None) => {
                self.popover.close();
                self.pointer = None;
                self.cursor = None;
                self.search.sync(false, None, "", font_size).map(|_| false)
            }
            (Some(was), Some(query)) => {
                if was != query { self.show(start); }
                self.cursor = self.cursor.filter(|key| rows.contains(key));
                None
            }
            (None, None) => None,
        }
    }

    pub fn dismiss(&mut self, generation: Option<u64>) -> bool {
        let closed = self.popover.dismiss(generation);
        if closed {
            self.pointer = None;
            self.cursor = None;
            self.search.sync(false, None, "", 0.0);
        }
        closed
    }

    pub fn hover(&mut self, pos: Option<[f32; 2]>, over: Option<K>, rows: &[K]) -> bool {
        if pos == self.pointer { return false; }
        self.pointer = pos;
        let next = pos.and(over).filter(|key| rows.contains(key));
        if next == self.cursor { return false; }
        self.cursor = next;
        true
    }

    pub fn focus(&mut self, key: K, rows: &[K]) -> bool {
        if !rows.contains(&key) { return false; }
        self.show(Some(key));
        true
    }

    pub fn key(&mut self, key: &KeyPress, rows: &[K]) -> Update<SearchListEvent<K>> {
        let update = self.search.handle_key(key, true);
        self.events(update, rows)
    }

    pub fn ime(&mut self, ime: &ImeEvent, rows: &[K]) -> Update<SearchListEvent<K>> {
        let update = self.search.handle_ime(ime);
        self.events(update, rows)
    }

    pub fn pointer(&mut self, event: &PointerEvent, over_field: bool, over: Option<K>) -> Update<SearchListEvent<K>> {
        self.pointer = Some(event.pos);
        let update = self.search.field_mut().pointer(event, over_field).flat_map(|event| match event {
            TextFieldEvent::Edited(text) => Update::intent(SearchListEvent::Query(text)),
            _ => Update::ignored(),
        });
        if update.consumed || over_field {
            return if self.cursor.take().is_some() { update.with_rebuild() } else { update };
        }
        let changed = self.cursor != over;
        self.cursor = over;
        let out = over.map_or_else(Update::consumed, |key| crate::button_pointer_update(event, || Update::intent(SearchListEvent::Pick(key))));
        if changed { out.with_rebuild() } else { out }
    }

    fn show(&mut self, key: Option<K>) {
        self.cursor = key;
        self.search.reveal_selection();
    }

    fn events(&mut self, update: Option<Update<SearchKeyAction>>, rows: &[K]) -> Update<SearchListEvent<K>> {
        let Some(update) = update else { return Update::ignored() };
        update.flat_map(|action| match action {
            SearchKeyAction::Back => Update::intent(SearchListEvent::Close),
            SearchKeyAction::Commit => self.cursor.map_or_else(Update::consumed, |key| Update::intent(SearchListEvent::Pick(key))),
            SearchKeyAction::Move(delta) => {
                let at = self.cursor.and_then(|key| rows.iter().position(|row| *row == key));
                self.show(step_among(|| 0..rows.len(), at, delta > 0).map(|row| rows[row]));
                Update::consumed().with_rebuild()
            }
            SearchKeyAction::QueryEdited => Update::intent(SearchListEvent::Query(self.search.query_text())),
            SearchKeyAction::Editing => Update::consumed(),
        }).with_ime_changed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_edit::{KEYSYM_DOWN, KEYSYM_ESCAPE, KEYSYM_RETURN, KEYSYM_UP};

    fn press(keysym: u32) -> KeyPress { KeyPress { keysym, utf8: String::new(), modifiers: Default::default() } }

    fn one(update: Update<SearchListEvent<u8>>) -> Option<SearchListEvent<u8>> { update.intents_iter().next().cloned() }

    fn open(rows: &[u8], chosen: Option<u8>) -> SearchList<u8> {
        let mut list = SearchList::new(ScrollAreaKey(9));
        list.open_next_at(SearchListPlace { anchor: Rect::new(10.0, 20.0, 30.0, 40.0), ..Default::default() });
        assert_eq!(list.sync(Some(""), rows, chosen, None, 14.0), Some(true));
        list
    }

    #[test]
    fn arrows_walk_the_rows_and_enter_picks_the_one_under_the_cursor() {
        let rows = [3, 5, 8];
        let mut list = open(&rows, None);
        assert_eq!(one(list.key(&press(KEYSYM_RETURN), &rows)), None, "nothing is picked before the cursor is on a row");
        let _ = list.key(&press(KEYSYM_UP), &rows);
        assert_eq!(list.cursor(), Some(8), "up from the field reaches the last row");
        let _ = list.key(&press(KEYSYM_DOWN), &rows);
        assert_eq!(list.cursor(), Some(3));
        let _ = list.key(&press(KEYSYM_DOWN), &rows);
        assert_eq!(one(list.key(&press(KEYSYM_RETURN), &rows)), Some(SearchListEvent::Pick(5)));
    }

    #[test]
    fn a_new_query_moves_the_cursor_to_its_start_and_a_row_that_is_gone_loses_it() {
        let mut list = open(&[3, 5, 8], Some(5));
        assert_eq!(list.cursor(), Some(5));
        assert_eq!(list.sync(Some("b"), &[3, 8], Some(8), None, 14.0), None);
        assert_eq!(list.cursor(), Some(8));
        list.sync(Some("b"), &[], Some(8), None, 14.0);
        assert_eq!(list.cursor(), None);
        list.sync(Some(""), &[3, 5, 8], Some(5), None, 14.0);
        assert_eq!(list.cursor(), Some(5), "without a query the chosen row is shown again");
    }

    #[test]
    fn a_dismissed_list_stays_closed_until_its_owner_has_closed_and_opened_it_again() {
        let mut list = open(&[3], None);
        let generation = list.generation().unwrap();
        assert!(!list.dismiss(Some(generation ^ 1)) && list.is_open());
        assert_eq!(one(list.key(&press(KEYSYM_ESCAPE), &[3])), Some(SearchListEvent::Close));
        assert!(list.dismiss(Some(generation)) && !list.is_open() && !list.search().field().is_open());
        assert_eq!(list.sync(Some(""), &[3], None, None, 14.0), None, "a snapshot from before the dismissal does not open it");
        assert!(!list.is_open());
        assert_eq!(list.sync(None, &[], None, None, 14.0), None);
        list.open_next_at(SearchListPlace { anchor: Rect::new(1.0, 2.0, 3.0, 4.0), ..Default::default() });
        assert_eq!(list.sync(Some(""), &[3], None, None, 14.0), Some(true));
        assert_eq!(list.anchor(), Some(Rect::new(1.0, 2.0, 3.0, 4.0)));
        assert_ne!(list.generation(), Some(generation));
    }

    #[test]
    fn pointer_focus_and_arrows_share_one_cursor_and_resting_pointer_does_not_steal_it() {
        let rows = [3, 5, 8];
        let mut list = SearchList::new(ScrollAreaKey(9));
        list.open_next_at(SearchListPlace { anchor: Rect::new(10.0, 20.0, 30.0, 40.0), ..Default::default() });
        assert_eq!(list.sync(Some(""), &rows, Some(3), Some([20.0, 20.0]), 14.0), Some(true));
        assert!(!list.hover(Some([20.0, 20.0]), None, &rows));
        assert_eq!(list.cursor(), Some(3), "resting pointer on open keeps the starting cursor");

        assert!(list.hover(Some([40.0, 90.0]), Some(5), &rows));
        assert_eq!(list.cursor(), Some(5));
        assert_eq!(one(list.key(&press(KEYSYM_RETURN), &rows)), Some(SearchListEvent::Pick(5)));

        let _ = list.key(&press(KEYSYM_DOWN), &rows);
        assert_eq!(list.cursor(), Some(8));
        assert!(!list.hover(Some([40.0, 90.0]), Some(5), &rows), "resting pointer does not steal the cursor after an arrow key");
        assert_eq!(list.cursor(), Some(8));

        assert!(list.hover(Some([41.0, 90.0]), None, &rows));
        assert_eq!(list.cursor(), None, "moving off every row clears the cursor");
        assert_eq!(one(list.key(&press(KEYSYM_RETURN), &rows)), None);

        assert!(list.focus(3, &rows));
        assert_eq!(list.cursor(), Some(3));
        assert!(!list.focus(99, &rows));
        assert_eq!(list.cursor(), Some(3));
        let _ = list.key(&press(KEYSYM_DOWN), &rows);
        assert_eq!(one(list.key(&press(KEYSYM_RETURN), &rows)), Some(SearchListEvent::Pick(5)));

        assert!(list.hover(None, None, &rows));
        assert_eq!(list.cursor(), None, "leaving clears the cursor");
    }
}
