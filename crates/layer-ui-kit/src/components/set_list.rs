use std::hash::Hash;

use accesskit::{NodeId, Role};
use ctk::a11y::{ak_rect, container_node, labeled_node, set_click_enabled};
use ctk::{
    DialogScrollArea, FocusScopeId, FocusScopeKind, Interaction, LocalHit, PaintCtx, PopoverSurface, ScrollbarReveal, SearchList,
    StableTransformPool, TextFieldView, VirtualList,
};
use ctk_scene::{Rect, Size, SurfaceEntry, TextAlign, TransformId};
use layer_ui::{RowMark, SetListKey, SetListRow, SetListView};

use super::brush_library::{LibraryRow, RowLead, RowTrailing};
use super::field::FieldMount;
use crate::{CapyClass, CapyMenu, CapyTextInput, CapyTheme};

const WIDTH: f32 = 260.0;
const VISIBLE_ROWS: f32 = 9.5;
const READ_ALOUD_ROWS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SetListPart { Surface, Search, Results, Row(SetListKey) }

pub struct SetListPopover<'a, O, K> {
    pub view: &'a SetListView,
    pub list: &'a SearchList<SetListKey>,
    pub entry: SurfaceEntry,
    pub viewport: Rect,
    pub transform: TransformId,
    pub owner: O,
    pub parent: NodeId,
    pub pool: &'a StableTransformPool<K>,
    pub scroll_key: K,
    pub scrollbars: &'a ScrollbarReveal,
}

impl<'a, O: Copy + Eq + Hash, K: Clone + Eq + Hash> SetListPopover<'a, O, K> {
    pub fn paint(&self, out: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, mut part: impl FnMut(SetListPart) -> (LocalHit, NodeId)) -> Vec<&'a SetListRow> {
        let mut cut = Vec::new();
        let Some(anchor) = self.list.anchor() else { return cut };
        let (m, generation) = (&theme.metrics, self.entry.id.value);
        let style = theme.popup_menu_style(CapyMenu::ChoiceList, None);
        let (field_h, gap) = (m.control_height, m.spacing.sm);
        let step = m.drawer.set_row_height + m.drawer.set_row_gap;
        let content_height = self.view.rows.len().max(1) as f32 * step - m.drawer.set_row_gap;
        let height = style.pad_y * 2.0 + field_h + gap + content_height.min(VISIBLE_ROWS * step);
        let surface = PopoverSurface::place(anchor, Size::new(WIDTH, height), self.viewport, m.spacing.panel_inset, &style);
        let pane = surface.outline.rect;
        let body = Rect::new(pane.x + style.pad_x, pane.y + style.pad_y, pane.width - style.pad_x * 2.0, (pane.height - style.pad_y * 2.0).max(0.0));
        let field = Rect::new(body.x, body.y, body.width, field_h);
        let results = Rect::new(body.x, field.max_y() + gap, body.width, (body.max_y() - field.max_y() - gap).max(0.0));
        let pivot = [(anchor.x + anchor.width * 0.5).clamp(pane.x, pane.max_x()), if pane.y >= anchor.y { pane.y } else { pane.max_y() }];
        out.with_menu_layer(|out| out.popover_surface(("set-list", generation), m.motion.menu(), self.transform, pivot, |out| {
            out.with_focus_scope(FocusScopeId::popover(generation), FocusScopeKind::Popover, |out| out.in_popup(self.entry, |out| {
                out.record_damage(surface.ink_bounds(&style));
                surface.paint(out, &style);
                let (hit, node) = part(SetListPart::Surface);
                out.hit_popup_outline(surface.outline, hit);
                out.a11y_owned(Some(self.parent), node, self.owner, || container_node(Role::Dialog, "set-list", &*self.view.title, ak_rect(pane), Vec::new()));
                self.paint_field(out, theme, field, pane, node, part(SetListPart::Search));
                self.paint_results(out, theme, results, (content_height, step), node, &mut part, &mut cut);
            }));
        }));
        cut
    }

    fn paint_field(&self, out: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, rect: Rect, clip: Rect, parent: NodeId, (hit, node): (LocalHit, NodeId)) {
        let field = self.list.search().field();
        let mount = FieldMount { hit, node, owner: self.owner, parent, rect, clip };
        let state = mount.bind(out, Some(field), true);
        TextFieldView { class: CapyTextInput::Field, field, rect, state, placeholder: Some(&self.view.placeholder), invalid: false }.paint(out, theme);
        mount.declare(out, field, "set-list-search", &self.view.placeholder, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_results(&self, out: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, viewport: Rect, (content_height, step): (f32, f32), parent: NodeId,
        part: &mut impl FnMut(SetListPart) -> (LocalHit, NodeId), cut: &mut Vec<&'a SetListRow>) {
        let m = &theme.metrics;
        if let Some(empty) = &self.view.empty {
            let line = m.typography.body.line_height;
            out.declare(Rect::new(viewport.x, viewport.y + (m.drawer.set_row_height - line) * 0.5, viewport.width, line))
                .text(&**empty, m.typography.body, theme.palette.secondary_text, TextAlign::Center).max_lines(Some(1)).finish();
        }
        let (hit, list_node) = part(SetListPart::Results);
        out.a11y_owned(Some(parent), list_node, self.owner, || container_node(Role::List, "set-list-rows", &*self.view.title, ak_rect(viewport), Vec::new()));
        let cursor = self.list.cursor();
        let at = |key| self.view.rows.iter().position(|row| Some(row.key) == key).map(|index| (index as f32 * step, m.drawer.set_row_height));
        let area = DialogScrollArea { pool: self.pool, key: self.scroll_key.clone(), class: CapyClass, viewport, content_height, scrollbars: self.scrollbars };
        let nested = self.view.rows.iter().any(|row| matches!(row.key, SetListKey::Library(_)));
        self.list.search().paint_results(out, theme, area, at(cursor), hit, |out, content, offset| {
            let rows = VirtualList::new(self.view.rows.len(), step, m.drawer.set_row_height);
            let shown = rows.rows(-offset, viewport.height);
            for (index, row) in self.view.rows.iter().enumerate().filter(|(index, _)| *index < READ_ALOUD_ROWS || shown.contains(index)) {
                let rect = rows.row(content.width, index).translate(content.x, content.y);
                let (hit, node) = part(SetListPart::Row(row.key));
                let look = self.mount_row(out, rect, viewport, row, nested, list_node, (hit, node));
                if shown.contains(&index) {
                    if row.key == SetListKey::NewSet && index + 1 < self.view.rows.len() {
                        let y = rect.max_y() + m.drawer.set_row_gap * 0.5;
                        out.declare(Rect::new(rect.x + m.spacing.sm, y, (rect.width - m.spacing.sm * 2.0).max(0.0), m.spacing.separator))
                            .fill(theme.palette.sidebar_border).finish();
                    }
                    if look.cuts_label(out, theme) {
                        if row.action.is_none() { out.hit(rect, hit); }
                        cut.push(row);
                    }
                    look.paint(out, theme, node);
                }
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn mount_row<'r>(&self, out: &mut PaintCtx<'_, LocalHit, O>, rect: Rect, viewport: Rect, row: &'r SetListRow, nested: bool, list: NodeId, (hit, node): (LocalHit, NodeId)) -> LibraryRow<'r> {
        let heading = matches!(row.key, SetListKey::Library(_));
        let clickable = row.enabled && row.action.is_some();
        let state = if row.action.is_some() {
            out.with_hit_owner(self.owner, |out| { out.hit(rect, hit); });
            out.interaction_for_owned(&self.owner, &hit, None)
        } else {
            Interaction::default()
        };
        out.a11y_owned_scrolled(Some(list), node, self.owner, rect, viewport, || {
            let mut node = labeled_node(if heading { Role::Heading } else { Role::ListItem }, format!("set-list-{:?}", row.key), &*row.label, Some(rect));
            if let Some(place) = &row.place { node.set_description(&*place.full); }
            if row.mark == RowMark::Accent { node.set_selected(true); }
            if !heading || row.action.is_some() { set_click_enabled(&mut node, clickable); }
            node
        });
        let lit = row.enabled && self.list.cursor() == Some(row.key);
        let state = state.with(Interaction::HOVER, lit).with(Interaction::FOCUS_VISIBLE, false).with(Interaction::SELECTED, row.mark == RowMark::Accent).with(Interaction::DISABLED, !row.enabled);
        match (row.icon, &row.place) {
            (None, _) => LibraryRow::heading(rect, None, &row.label, state),
            (Some(icon), None) => LibraryRow { inner: nested && row.key != SetListKey::NewSet, ..LibraryRow::new(rect, RowLead::Icon(icon), &row.label, state) },
            (Some(icon), Some(place)) => LibraryRow { trailing: RowTrailing::Place(place.shown()), ..LibraryRow::new(rect, RowLead::Icon(icon), &row.label, state) },
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ctk::{SceneAssembly, ScrollAreaKey, SearchListPlace};
    use ctk_scene::DrawCmd;
    use layer_ui::{BrushLibraryAction, LibraryKey, SetKey, UiAction};

    use super::*;

    fn row(key: SetListKey, label: &str, icon: Option<&'static str>, mark: RowMark) -> SetListRow {
        let action = icon.map(|_| UiAction::BrushLibrary { action: BrushLibraryAction::CloseSetList });
        SetListRow { key, label: Arc::from(label), place: None, icon, mark, enabled: true, action }
    }

    fn paint_popover(view: &SetListView, list: &SearchList<SetListKey>) -> (SceneAssembly<LocalHit, u8>, CapyTheme) {
        let theme = CapyTheme::light_default();
        let viewport = Rect::new(0.0, 0.0, 800.0, 600.0);
        let pool = StableTransformPool::new();
        let scrollbars = ScrollbarReveal::default();
        let entry = list.surface_entry().unwrap();
        let mut next = 1u32;
        let asm = super::super::paint_scene(&theme, [800.0, 600.0], |ctx, theme| {
            let mount = ctx.mount_id(&0u8).unwrap();
            SetListPopover {
                view, list, entry, viewport, transform: pool.id_for(1u8), owner: 0, parent: NodeId(1),
                pool: &pool, scroll_key: 2u8, scrollbars: &scrollbars,
            }.paint(ctx, theme, |_| {
                let id = next;
                next += 1;
                (LocalHit { mount, local: ctk::LocalHitId(id), part_key: id as u64 }, NodeId(id as u64 + 10))
            });
        });
        (asm, theme)
    }

    #[test]
    fn new_set_sits_first_with_separator_below_and_stays_in_view_without_highlight() {
        let mut rows = vec![
            row(SetListKey::NewSet, "New Set", Some("layer-plus-symbolic"), RowMark::Plain),
            row(SetListKey::Library(LibraryKey::Main), "Capy Library", None, RowMark::Plain),
        ];
        for i in 1..=14 {
            rows.push(row(SetListKey::Set(SetKey::Own(i)), &format!("Set {i}"), Some("brush"), RowMark::Plain));
        }
        let view = SetListView { title: Arc::from("Move to Set…"), placeholder: Arc::from("Search sets"), query: String::new(), rows, empty: None };
        let mut list = SearchList::new(ScrollAreaKey(1));
        list.open_next_at(SearchListPlace { anchor: Rect::new(40.0, 40.0, 120.0, 32.0), ..Default::default() });
        assert_eq!(list.sync(Some(""), &view.choices(), view.start(), None, 14.0), Some(true));
        assert_eq!(list.cursor(), None);

        let (asm, theme) = paint_popover(&view, &list);
        assert_eq!(list.search().results().offset_y(), 0.0);
        let sep_color = theme.palette.sidebar_border.0;
        let sep_h = theme.metrics.spacing.separator;
        let seps: Vec<Rect> = asm.list.commands.iter().filter_map(|cmd| match cmd {
            DrawCmd::QuadSdf { rect, fill, .. } if *fill == sep_color && (rect.height - sep_h).abs() < 0.01 => Some(*rect),
            _ => None,
        }).collect();
        let text_rect = |label: &str| asm.list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::TextRun(run) if &*run.text == label => Some(run.rect),
            _ => None,
        }).unwrap_or_else(|| panic!("missing text {label}"));
        let new_r = text_rect("New Set");
        let head_r = text_rect("Capy Library");
        let set_r = text_rect("Set 1");
        assert_eq!(seps.len(), 1, "one hairline below New Set");
        assert!(seps[0].y >= new_r.max_y() && seps[0].y <= head_r.y, "separator sits below New Set ({new_r:?}) and above next row ({head_r:?}): {:?}", seps[0]);
        assert!(new_r.x < set_r.x, "New Set stays unindented ({}) compared to nested sets ({})", new_r.x, set_r.x);

        let only = SetListView {
            title: Arc::from("Move to Set…"), placeholder: Arc::from("Search sets"), query: "zzz".into(),
            rows: vec![row(SetListKey::NewSet, "New Set", Some("layer-plus-symbolic"), RowMark::Plain)],
            empty: None,
        };
        let _ = list.sync(Some("zzz"), &only.choices(), only.start(), None, 14.0);
        assert_eq!(list.cursor(), Some(SetListKey::NewSet));
        let (asm_only, theme_only) = paint_popover(&only, &list);
        assert!(
            !asm_only.list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::QuadSdf { rect, fill, .. } if *fill == theme_only.palette.sidebar_border.0 && (rect.height - sep_h).abs() < 0.01)),
            "no separator when New Set is the only row"
        );
    }
}
