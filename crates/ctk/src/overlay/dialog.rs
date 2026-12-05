use accesskit::{Action, NodeId, Role};
use ctk_scene::{Color, Rect, TextAlign};

use crate::a11y::{
    FocusPriority, action_button, ak_rect, container_node, labeled_button, labeled_node,
    set_click_enabled, text_run_node, toggled,
};
use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::{ActionBarCatalog, DialogCatalog, TypeStyle};
use crate::text_edit::{
    KEYSYM_DOWN, KEYSYM_ESCAPE, KEYSYM_KP_ENTER, KEYSYM_RETURN, KEYSYM_UP,
    ImeEvent, InlineEditResult, InlineTextEditor, KeyPress,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModalKeyAction {
    Confirm,
    Cancel,
}

pub fn classify_modal_key(key: &KeyPress) -> Option<ModalKeyAction> {
    match key.keysym {
        KEYSYM_ESCAPE => Some(ModalKeyAction::Cancel),
        KEYSYM_RETURN | KEYSYM_KP_ENTER => Some(ModalKeyAction::Confirm),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchKeyAction {
    Back,
    Commit,
    Move(i32),
    QueryEdited,
    Editing,
}

#[derive(Default)]
pub struct SearchDialogState {
    editor: Option<InlineTextEditor>,
    param_key: Option<String>,
}

impl SearchDialogState {
    pub fn sync(&mut self, open: bool, param: Option<&str>, initial: &str, font_size: f32) -> Option<bool> {
        if self.editor.is_some() == open && (!open || self.param_key.as_deref() == param) { return None; }
        self.param_key = param.map(str::to_owned);
        self.editor = open.then(|| {
            let mut editor = InlineTextEditor::new(initial, font_size, 1.0);
            editor.set_text_and_select_end(initial);
            editor
        });
        Some(open)
    }

    pub fn query(&self) -> &str { self.editor.as_ref().map_or("", InlineTextEditor::raw_text) }
    pub fn editor_mut(&mut self) -> Option<&mut InlineTextEditor> { self.editor.as_mut() }
    pub fn is_composing(&self) -> bool { self.editor.as_ref().is_some_and(InlineTextEditor::is_composing) }

    pub fn handle_key(&mut self, key: &KeyPress, allow_move: bool) -> Option<SearchKeyAction> {
        let editor = self.editor.as_mut()?;
        if !editor.is_composing() && matches!(key.keysym, KEYSYM_UP | KEYSYM_DOWN) {
            return allow_move.then_some(SearchKeyAction::Move(if key.keysym == KEYSYM_UP { -1 } else { 1 }));
        }
        let before = editor.committed_text();
        Some(match editor.handle_key(key) {
            InlineEditResult::Cancel => SearchKeyAction::Back,
            InlineEditResult::Commit(_) => SearchKeyAction::Commit,
            InlineEditResult::Continue if editor.committed_text() != before => SearchKeyAction::QueryEdited,
            InlineEditResult::Continue => SearchKeyAction::Editing,
        })
    }

    pub fn handle_ime(&mut self, ime: &ImeEvent) -> Option<SearchKeyAction> {
        let editor = self.editor.as_mut()?;
        let before = editor.committed_text();
        editor.apply_ime(ime);
        Some(if editor.committed_text() != before { SearchKeyAction::QueryEdited } else { SearchKeyAction::Editing })
    }

    pub fn committed_text(&self) -> String { self.editor.as_ref().map_or_else(String::new, InlineTextEditor::committed_text) }
}

fn centered_line_rect(rect: Rect, pad_x: f32, min_w: Option<f32>, line_h: f32) -> Rect {
    let width = rect.width - pad_x * 2.0;
    Rect::new(
        rect.x + pad_x,
        rect.y + (rect.height - line_h) * 0.5,
        min_w.map_or(width, |m| width.max(m)),
        line_h,
    )
}

fn paint_line<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, rect: Rect, text: &str,
    style: TypeStyle, color: Color, align: TextAlign,
) {
    ctx.declare(rect).text(text, style, color, align).max_lines(Some(1)).finish();
}

fn union_rect(acc: Rect, rect: Rect) -> Rect {
    if acc.is_empty() { rect } else { acc.union(rect) }
}

pub struct ModalDialogButton<'a, T> {
    pub label: &'a str,
    pub fill: Color,
    pub text_color: Color,
    pub target: T,
    pub a11y_id: NodeId,
}

impl<'a, T> ModalDialogButton<'a, T> {
    pub const fn new(
        label: &'a str, fill: Color, text_color: Color, target: T, a11y_id: NodeId,
    ) -> Self {
        Self { label, fill, text_color, target, a11y_id }
    }
}

pub struct ModalDialog<'a, C, T, O> {
    pub class: C,
    pub viewport: [f32; 2],
    pub card_w: f32,
    pub heading: &'a str,
    pub description: &'a str,
    pub backdrop: T,
    pub buttons: &'a [ModalDialogButton<'a, T>],
    pub btn_gap: f32,
    pub root_id: NodeId,
    pub dialog_id: NodeId,
    pub focus_id: NodeId,
    pub owner: O,
}

impl<C: Copy, T: Clone, O: Copy> ModalDialog<'_, C, T, O> {
    pub fn paint<Th: DialogCatalog<Class = C>>(self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th) {
        let style = theme.dialog_style(self.class, ctx.tone, Interaction::NONE);
        let vp_rect = Rect::new(0.0, 0.0, self.viewport[0], self.viewport[1]);
        ctx.declare(vp_rect).fill(style.scrim).finish();
        ctx.hit_unconditional(vp_rect, self.backdrop);

        let card_w = self.card_w.min((self.viewport[0] - 32.0).max(260.0));
        let card = Rect::new(
            ((self.viewport[0] - card_w) * 0.5).round(),
            ((self.viewport[1] - 172.0) * 0.5).round(),
            card_w,
            172.0,
        );
        ctx.declare(card)
            .radius(style.radius).fill(style.surface_fill).border(style.surface_border)
            .finish();
        let heading_rect =
            Rect::new(card.x + 20.0, card.y + 20.0, card.width - 40.0, style.heading.line_height);
        paint_line(ctx, heading_rect, self.heading, style.heading, style.heading_color, TextAlign::Start);
        ctx.declare(Rect::new(card.x + 20.0, card.y + 52.0, card.width - 40.0, 48.0))
            .text(self.description, style.body, style.body_color, TextAlign::Start)
            .max_lines(Some(3))
            .finish();

        let count = self.buttons.len().max(1) as f32;
        let btn_w = (card.width - 40.0 - self.btn_gap * (count - 1.0)) / count;
        let btn_y = card.max_y() - 34.0 - 18.0;
        let declare = ctx.declares_a11y();
        let mut children =
            if declare { Vec::with_capacity(self.buttons.len()) } else { Vec::new() };
        for (idx, btn) in self.buttons.iter().enumerate() {
            let r = Rect::new(
                card.x + 20.0 + idx as f32 * (btn_w + self.btn_gap), btn_y, btn_w, 34.0,
            );
            ctx.declare(r).radius(10.0).fill(btn.fill).border(style.surface_border).finish();
            let tr = centered_line_rect(r, 8.0, None, style.button_text.line_height);
            paint_line(ctx, tr, btn.label, style.button_text, btn.text_color, TextAlign::Center);
            ctx.hit_unconditional(r, btn.target.clone());
            if declare {
                ctx.a11y_owned(None, btn.a11y_id, self.owner, || action_button(btn.label, r));
                children.push(btn.a11y_id);
            }
        }
        if !children.is_empty() {
            ctx.a11y_owned(Some(self.root_id), self.dialog_id, self.owner, || {
                let mut d =
                    container_node(Role::AlertDialog, "", self.heading, ak_rect(vp_rect), children);
                d.set_description(self.description);
                d
            });
            ctx.request_focus(FocusPriority::MODAL, self.focus_id);
        }
    }
}

pub struct SearchDialogIds<'a> {
    pub parent: NodeId,
    pub dialog: NodeId,
    pub input: NodeId,
    pub run: NodeId,
    pub close: NodeId,
    pub results: NodeId,
    pub dialog_author: &'a str,
    pub input_author: &'a str,
    pub close_author: &'a str,
    pub results_author: &'a str,
    pub result_prefix: &'a str,
}

pub struct SearchDialog<'a, C, T> {
    pub class: C,
    pub viewport: [f32; 2],
    pub card_w: f32,
    pub card_y: f32,
    pub radius: f32,
    pub inset: f32,
    pub gap: f32,
    pub row_h: f32,
    pub query: &'a str,
    pub dialog_title: &'a str,
    pub input_label: &'a str,
    pub close_label: &'a str,
    pub results_label: &'a str,
    pub selected: usize,
    pub show_results: bool,
    pub result_count: usize,
    pub backdrop: T,
    pub input_hit: T,
    pub close_hit: T,
    pub ids: SearchDialogIds<'a>,
}

impl<C: Copy, T> SearchDialog<'_, C, T> {
    pub fn paint<O, S: AsRef<str>, Th: DialogCatalog<Class = C>>(
        self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        mut result_item: impl FnMut(usize) -> (S, bool, T, NodeId),
    ) {
        let style = theme.dialog_style(self.class, ctx.tone, Interaction::NONE);
        ctx.hit_unconditional(
            Rect::new(0.0, 0.0, self.viewport[0], self.viewport[1]), self.backdrop,
        );
        let row_gap = 2.0;
        let card_w = self.card_w.max(240.0).min((self.viewport[0] - 16.0).max(240.0));
        let card_x = ((self.viewport[0] - card_w) * 0.5).max(8.0).round();
        let card_y = self.card_y.max(16.0).round();
        let max_rows =
            (((self.viewport[1] - card_y - 104.0) / (self.row_h + row_gap)).floor() as usize)
                .clamp(1, 10);
        let visible_rows = if self.show_results { self.result_count.min(max_rows) } else { 0 };
        let rows_h = if visible_rows > 0 {
            self.gap
                + visible_rows as f32 * self.row_h
                + visible_rows.saturating_sub(1) as f32 * row_gap
        } else {
            0.0
        };
        let card_h = (self.inset * 2.0 + 32.0 + rows_h + 24.0)
            .min((self.viewport[1] - card_y - 8.0).max(96.0));
        let card = Rect::new(card_x, card_y, card_w, card_h);
        ctx.declare(card)
            .radius(self.radius).fill(style.surface_fill).border(style.surface_border)
            .finish();

        let input_w = (card.width - self.inset * 2.0 - 32.0 - self.gap).max(80.0);
        let input_rect = Rect::new(card.x + self.inset, card.y + self.inset, input_w, 32.0);
        let close_rect = Rect::new(card.max_x() - self.inset - 32.0, card.y + self.inset, 32.0, 32.0);
        ctx.declare(input_rect)
            .radius(8.0).fill(style.input_fill).border(style.input_border)
            .finish();
        let input_tr =
            centered_line_rect(input_rect, 10.0, Some(8.0), style.input_text.line_height);
        paint_line(ctx, input_tr, self.query, style.input_text, style.row_text_color, TextAlign::Start);
        ctx.hit_unconditional(input_rect, self.input_hit);

        let (declare, ids) = (ctx.declares_a11y(), &self.ids);
        if declare {
            ctx.a11y(None, ids.run, || text_run_node(self.query.to_owned(), input_rect));
            ctx.a11y(None, ids.input, || {
                let mut n = container_node(
                    Role::SearchInput, ids.input_author, self.input_label,
                    ak_rect(input_rect), vec![ids.run],
                );
                n.set_value(self.query);
                n.add_action(Action::SetValue);
                n.add_action(Action::Focus);
                n
            });
        }
        ctx.declare(close_rect)
            .radius(8.0).fill(style.close_fill).border(style.close_border)
            .icon(style.close_icon, style.close_icon_color, Some(16.0))
            .finish();
        ctx.hit_unconditional(close_rect, self.close_hit);
        if declare {
            ctx.a11y(None, ids.close, || {
                labeled_button(ids.close_author, self.close_label, close_rect)
            });
        }

        let mut bar_children = if declare { vec![ids.input, ids.close] } else { Vec::new() };
        let mut bar_bounds = input_rect.union(close_rect);
        if visible_rows > 0 {
            let mut ry = input_rect.max_y() + self.gap;
            let mut result_ids =
                if declare { Vec::with_capacity(visible_rows) } else { Vec::new() };
            let mut results_bounds = Rect::ZERO;
            for idx in 0..visible_rows {
                let (label, enabled, target, rid) = result_item(idx);
                let row_rect =
                    Rect::new(card.x + self.inset, ry, card.width - self.inset * 2.0, self.row_h);
                if idx == self.selected {
                    ctx.declare(row_rect)
                        .radius(8.0)
                        .fill(style.row_selected_fill)
                        .border(style.row_selected_border)
                        .finish();
                }
                let fg = if enabled { style.row_text_color } else { style.row_disabled_color };
                let row_tr =
                    centered_line_rect(row_rect, 12.0, Some(8.0), style.row_text.line_height);
                paint_line(ctx, row_tr, label.as_ref(), style.row_text, fg, TextAlign::Start);
                ctx.hit_unconditional(row_rect, target);
                if declare {
                    ctx.a11y(None, rid, || {
                        let author = format!("{}{idx}", ids.result_prefix);
                        let mut row =
                            labeled_node(Role::Button, author, label.as_ref(), Some(row_rect));
                        set_click_enabled(&mut row, enabled);
                        row
                    });
                    result_ids.push(rid);
                    results_bounds = union_rect(results_bounds, row_rect);
                }
                ry += self.row_h + row_gap;
            }
            if !result_ids.is_empty() {
                ctx.a11y(None, ids.results, || {
                    container_node(
                        Role::Group, ids.results_author, self.results_label,
                        ak_rect(results_bounds), result_ids,
                    )
                });
                bar_children.push(ids.results);
                bar_bounds = bar_bounds.union(results_bounds);
            }
        }
        if declare {
            ctx.a11y(Some(ids.parent), ids.dialog, || {
                container_node(
                    Role::Dialog, ids.dialog_author, self.dialog_title,
                    ak_rect(bar_bounds), bar_children,
                )
            });
            ctx.request_focus(FocusPriority::SEARCH, ids.input);
        }
    }
}

pub struct ActionBarItem<T> {
    pub author_id: String,
    pub label: String,
    pub display: String,
    pub target: T,
    pub enabled: bool,
    pub accent: bool,
    pub checkable: bool,
    pub selected: bool,
}

pub struct ActionBar<'a, C, T, O> {
    pub class_standard: C,
    pub class_accent: C,
    pub items: Vec<ActionBarItem<T>>,
    pub viewport: [f32; 2],
    pub parent_id: NodeId,
    pub bar_id: NodeId,
    pub item_base: u64,
    pub bar_author_id: &'a str,
    pub bar_label: &'a str,
    pub owner: O,
}

impl<C: Copy, T, O: Copy> ActionBar<'_, C, T, O> {
    pub fn paint<Th: ActionBarCatalog<Class = C>>(
        self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th,
    ) -> Option<Rect> {
        if self.items.is_empty() { return None; }
        let base = theme.action_bar_style(self.class_standard, ctx.tone, Interaction::NONE);
        let widths: Vec<f32> = self.items.iter()
            .map(|b| (ctx.measure_text(b.display.as_str(), base.text, None).width + 20.0).clamp(36.0, 148.0))
            .collect();
        let raw_sum = widths.iter().sum::<f32>().max(1.0);
        let gap_sum = 6.0 * widths.len().saturating_sub(1) as f32;
        let total_w = (raw_sum + gap_sum + 12.0).min((self.viewport[0] - 24.0).max(120.0));
        let bar_h = 44.0;
        let bar_rect = Rect::new(
            ((self.viewport[0] - total_w) * 0.5).round(),
            (self.viewport[1] - bar_h - 60.0).max(52.0).round(),
            total_w,
            bar_h,
        );
        ctx.declare(bar_rect).radius(base.radius).fill(base.fill).border(base.border).finish();

        let scale = ((bar_rect.width - 12.0 - gap_sum).max(32.0) / raw_sum).min(1.0);
        let declare = ctx.declares_a11y();
        let mut bar_children =
            if declare { Vec::with_capacity(self.items.len()) } else { Vec::new() };
        let mut bar_a11y_bounds = Rect::ZERO;
        let mut x = bar_rect.x + 6.0;
        for (idx, (btn, raw_w)) in self.items.into_iter().zip(widths).enumerate() {
            let w = (raw_w * scale).max(24.0);
            let r = Rect::new(x, bar_rect.y + 6.0, w, 32.0);
            let class = if btn.accent { self.class_accent } else { self.class_standard };
            let state = Interaction::NONE
                .with(Interaction::SELECTED, btn.selected)
                .with(Interaction::DISABLED, !btn.enabled);
            let st = theme.action_bar_style(class, ctx.tone, state);
            ctx.declare(r).radius(8.0).fill(st.button_fill).border(st.button_border).finish();
            let tr = centered_line_rect(r, 6.0, Some(8.0), st.text.line_height);
            paint_line(ctx, tr, btn.display.as_str(), st.text, st.button_text_color, TextAlign::Center);
            ctx.hit_unconditional(r, btn.target);
            if declare {
                let bid = NodeId(self.item_base + idx as u64);
                ctx.a11y_owned(None, bid, self.owner, || {
                    let mut node = labeled_node(Role::Button, btn.author_id, btn.label, Some(r));
                    if btn.checkable { node.set_toggled(toggled(btn.selected)); }
                    set_click_enabled(&mut node, btn.enabled);
                    node
                });
                bar_children.push(bid);
                bar_a11y_bounds = union_rect(bar_a11y_bounds, r);
            }
            x += w + 6.0;
        }
        if !bar_children.is_empty() {
            ctx.a11y_owned(Some(self.parent_id), self.bar_id, self.owner, || {
                container_node(
                    Role::Toolbar, self.bar_author_id, self.bar_label,
                    ak_rect(bar_a11y_bounds), bar_children,
                )
            });
        }
        Some(bar_rect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interaction::InteractionSnapshot;
    use crate::retained::SubtreeBuilder;
    use crate::style::{DefaultActionBarClass, DefaultDialogClass, DefaultTheme};

    #[test]
    fn modal_dialog_search_and_action_bar_emit_hits_and_a11y() {
        let theme = DefaultTheme::dark();
        let mut out: SubtreeBuilder<u32, u8> =
            SubtreeBuilder::new([800.0, 600.0], 1.0, true, InteractionSnapshot::empty());
        let buttons = [
            ModalDialogButton {
                label: "Cancel", fill: theme.tokens.color.control_fill,
                text_color: theme.tokens.color.text, target: 1, a11y_id: NodeId(11),
            },
            ModalDialogButton {
                label: "Save", fill: theme.tokens.color.accent,
                text_color: theme.tokens.color.accent_fg, target: 2, a11y_id: NodeId(12),
            },
        ];
        ModalDialog {
            class: DefaultDialogClass::Modal, viewport: [800.0, 600.0], card_w: 400.0,
            heading: "Save?", description: "Unsaved changes", backdrop: 0, buttons: &buttons,
            btn_gap: 8.0, root_id: NodeId(1), dialog_id: NodeId(10), focus_id: NodeId(12), owner: 7,
        }
        .paint(&mut PaintCtx::from_builder(&mut out), &theme);
        assert_eq!(out.hits.iter().count(), 3);
        assert!(out.finish_owned(1, 7).has_declared_a11y());

        let mut bar_out: SubtreeBuilder<u32, u8> =
            SubtreeBuilder::new([800.0, 600.0], 1.0, true, InteractionSnapshot::empty());
        let bar_rect = ActionBar {
            class_standard: DefaultActionBarClass::Standard,
            class_accent: DefaultActionBarClass::Accent,
            items: vec![ActionBarItem {
                author_id: "a".into(), label: "Apply".into(), display: "Apply".into(),
                target: 10, enabled: true, accent: true, checkable: false, selected: false,
            }],
            viewport: [800.0, 600.0], parent_id: NodeId(1), bar_id: NodeId(20), item_base: 200,
            bar_author_id: "bar", bar_label: "Actions", owner: 7,
        }
        .paint(&mut PaintCtx::from_builder(&mut bar_out), &theme);
        assert!(bar_rect.is_some());
        assert_eq!(bar_out.hits.iter().count(), 1);

        let mut search_out: SubtreeBuilder<u32, u8> =
            SubtreeBuilder::new([800.0, 600.0], 1.0, true, InteractionSnapshot::empty());
        SearchDialog {
            class: DefaultDialogClass::Search, viewport: [800.0, 600.0],
            card_w: 360.0, card_y: 48.0, radius: 12.0, inset: 12.0, gap: 8.0, row_h: 32.0,
            query: "zoom", dialog_title: "Search", input_label: "Query",
            close_label: "Close", results_label: "Results",
            selected: 0, show_results: true, result_count: 1,
            backdrop: 0, input_hit: 1, close_hit: 2,
            ids: SearchDialogIds {
                parent: NodeId(1), dialog: NodeId(30), input: NodeId(31), run: NodeId(32),
                close: NodeId(33), results: NodeId(34),
                dialog_author: "dlg", input_author: "inp", close_author: "cls",
                results_author: "res", result_prefix: "row-",
            },
        }
        .paint(&mut PaintCtx::from_builder(&mut search_out), &theme, |_| ("Zoom In", true, 3, NodeId(300)));
        assert_eq!(search_out.hits.iter().count(), 4);
        assert!(search_out.finish_owned(1, 7).has_declared_a11y());
    }

    #[test]
    fn modal_and_search_key_helpers_route_standard_keys() {
        use crate::text_edit::KeyModifiers;
        let press = |keysym: u32, utf8: &str| KeyPress {
            keysym, utf8: utf8.to_owned(), modifiers: KeyModifiers::default(),
        };
        assert_eq!(classify_modal_key(&press(KEYSYM_ESCAPE, "")), Some(ModalKeyAction::Cancel));
        assert_eq!(classify_modal_key(&press(KEYSYM_RETURN, "")), Some(ModalKeyAction::Confirm));
        assert_eq!(classify_modal_key(&press(0x61, "a")), None);

        let mut search = SearchDialogState::default();
        assert_eq!(search.sync(true, None, "zoom", 13.0), Some(true));
        assert_eq!(search.query(), "zoom");
        assert_eq!(search.sync(true, None, "ignored", 13.0), None);
        assert_eq!(search.handle_key(&press(KEYSYM_DOWN, ""), true), Some(SearchKeyAction::Move(1)));
        assert_eq!(search.handle_key(&press(KEYSYM_UP, ""), false), None);
        assert_eq!(search.handle_key(&press(0x20, " "), true), Some(SearchKeyAction::QueryEdited));
        assert_eq!(search.query(), "zoom ");
        assert_eq!(
            search.handle_key(&press(crate::text_edit::KEYSYM_BACKSPACE, ""), true),
            Some(SearchKeyAction::QueryEdited),
        );
        assert_eq!(search.query(), "zoom");
        assert_eq!(search.sync(false, None, "", 13.0), Some(false));
        assert!(search.query().is_empty());
        assert_eq!(search.sync(false, None, "", 13.0), None);
    }

    #[test]
    fn action_bar_measures_label_widths_instead_of_char_count() {
        use std::cell::RefCell;
        use crate::style::CachedTextMeasurer;
        let theme = DefaultTheme::dark();
        let mut cached = CachedTextMeasurer::new();
        cached.fonts().wait_until_ready();
        cached.sync_fonts();
        let measurer = RefCell::new(cached);
        let mut out: SubtreeBuilder<u32, u8> =
            SubtreeBuilder::new([800.0, 600.0], 1.0, true, InteractionSnapshot::empty());
        let rect = ActionBar {
            class_standard: DefaultActionBarClass::Standard,
            class_accent: DefaultActionBarClass::Accent,
            items: vec![
                ActionBarItem {
                    author_id: "narrow".into(),
                    label: "OK".into(),
                    display: "OK".into(),
                    target: 1,
                    enabled: true,
                    accent: false,
                    checkable: false,
                    selected: false,
                },
                ActionBarItem {
                    author_id: "wide".into(),
                    label: "Apply Transform".into(),
                    display: "Apply Transform".into(),
                    target: 2,
                    enabled: true,
                    accent: false,
                    checkable: false,
                    selected: false,
                },
            ],
            viewport: [800.0, 600.0],
            parent_id: NodeId(1),
            bar_id: NodeId(20),
            item_base: 200,
            bar_author_id: "bar",
            bar_label: "Actions",
            owner: 7,
        }
        .paint(&mut PaintCtx::from_builder(&mut out).with_measurer(&measurer), &theme);
        assert!(rect.is_some());
        let hits: Vec<Rect> = out.hits.iter().map(|(r, _)| *r).collect();
        assert_eq!(hits.len(), 2);
        assert!(hits[1].width > hits[0].width);
    }
}
