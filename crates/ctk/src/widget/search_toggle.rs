use accesskit::NodeId;

use super::text_field::{TextField, TextFieldKind};

pub struct SearchToggle { field: TextField, shown: bool }

impl Default for SearchToggle {
    fn default() -> Self { Self { field: TextField::new(TextFieldKind::Search), shown: false } }
}

impl SearchToggle {
    pub fn is_shown(&self) -> bool { self.shown }
    pub fn field(&self) -> &TextField { &self.field }
    pub fn field_mut(&mut self) -> &mut TextField { &mut self.field }

    pub fn sync(&mut self, query: &str, entered: bool, (node, focused): (NodeId, bool), font_size: f32, scale: f32) {
        if entered { self.shown = !query.is_empty(); }
        if !self.field.is_open() || (!focused && self.field.value() != query) { self.field.open(query, font_size, scale); }
        self.field.set_node(node);
        self.field.set_scale(scale);
    }

    pub fn show(&mut self, query: &str, font_size: f32, scale: f32) {
        self.shown = true;
        if !self.field.is_open() { self.field.open(query, font_size, scale); } else if self.field.value() != query { let _ = self.field.set_text(query); }
    }

    pub fn hide(&mut self) {
        self.shown = false;
        let _ = self.field.set_text("");
    }

    pub fn close(&mut self) {
        self.shown = false;
        self.field.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_shows_what_is_searched_and_keeps_what_is_being_typed() {
        let mut search = SearchToggle::default();
        let sync = |search: &mut SearchToggle, query: &str, entered, focused| {
            search.sync(query, entered, (NodeId(7), focused), 14.0, 1.0);
            (search.is_shown(), search.field().value())
        };
        assert_eq!(sync(&mut search, "", true, false), (false, String::new()));
        search.show("w", 14.0, 1.0);
        assert_eq!(sync(&mut search, "", false, true), (true, "w".into()), "the owner's query comes later than the letter");
        assert_eq!(sync(&mut search, "wash", false, false), (true, "wash".into()));
        search.hide();
        assert_eq!((search.is_shown(), search.field().value()), (false, String::new()));
        assert_eq!(sync(&mut search, "ink", true, false), (true, "ink".into()), "another drawer brings its own query");
        search.close();
        assert!(!search.is_shown() && !search.field().is_open());
    }
}
