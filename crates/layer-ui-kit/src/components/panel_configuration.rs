use std::sync::Arc;

use ctk::{AnimProp, Button, Checkbox, Interaction, LocalHit, PaintCtx, StyleTweens, Transition, TypeStyle};
use ctk_scene::{Radii, Rect, TextAlign, TextMeasureRequest};
use layer_ui::{DockLayout, Panel, PanelControl, PanelExpansion, PanelView};

use super::controls::{TextRole, paint_text_styled};
use super::form::paint_card;
use crate::metrics::configuration::{BUTTON_ROW_HEIGHT, CHECK_MARGIN, COMMAND_COLUMNS, COMMAND_GAP, GAP, JOIN, MARGIN, ROW_SPACING};
use crate::{CAPY_METRICS, CapyButton, CapyCheckbox, CapyTheme};

pub struct ConfigurationOption<'a> {
    pub label: &'a str,
    pub hint: &'a str,
    pub selected: Option<bool>,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigurationField { Slider, Color, Menu, SizePresets, Commands }

impl ConfigurationField {
    pub fn of(control: PanelControl) -> Option<Self> {
        Some(match control {
            PanelControl::BrushSize | PanelControl::BrushOpacity | PanelControl::LayerOpacity => Self::Slider,
            PanelControl::BrushColor => Self::Color,
            PanelControl::Brushes | PanelControl::Layers => Self::Menu,
            PanelControl::SizePresets => Self::SizePresets,
            PanelControl::LayerActions => Self::Commands,
            _ => return None,
        })
    }

    fn height(self, theme: &CapyTheme, width: f32) -> f32 {
        match self {
            Self::Slider => crate::metrics::sizes::SLIDER_HEIGHT,
            Self::Color | Self::Menu => theme.metrics.control_height,
            Self::SizePresets => super::charts::BrushSizeGrid::new(width, false, true, &theme.metrics).height(),
            Self::Commands => 0.0,
        }
    }
}

fn command_cells(theme: &CapyTheme, width: f32, naturals: &[f32]) -> Vec<Rect> {
    let fits = |columns: usize| {
        let widths: Vec<f32> = (0..columns).map(|column| naturals.iter().skip(column).step_by(columns).fold(0.0, |a: f32, b| a.max(*b))).collect();
        (widths.iter().sum::<f32>() + COMMAND_GAP * (columns - 1) as f32 <= width).then_some(widths)
    };
    let most = COMMAND_COLUMNS[1].min(naturals.len()).max(COMMAND_COLUMNS[0]);
    let (columns, widths) = (COMMAND_COLUMNS[0]..=most).rev().find_map(|columns| fits(columns).map(|widths| (columns, widths)))
        .unwrap_or_else(|| (COMMAND_COLUMNS[0], vec![0.0; COMMAND_COLUMNS[0]]));
    let extra = ((width - widths.iter().sum::<f32>() - COMMAND_GAP * (columns - 1) as f32) / columns as f32).max(0.0);
    let height = theme.metrics.control_height;
    naturals.iter().enumerate().map(|(index, _)| {
        let column = index % columns;
        let x = widths[..column].iter().map(|w| w + extra + COMMAND_GAP).sum::<f32>();
        Rect::new(x, (index / columns) as f32 * (height + COMMAND_GAP), widths[column] + extra, height)
    }).collect()
}

pub struct PanelConfiguration<'a> {
    pub title: &'a str,
    pub hint: &'a str,
    pub checks: Vec<(&'a str, bool, Option<ConfigurationField>, Vec<&'a str>)>,
    pub sections: Vec<Vec<ConfigurationOption<'a>>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PanelConfigurationLayout {
    pub title: Rect,
    pub hint: Rect,
    pub checks: Vec<Rect>,
    pub fields: Vec<Option<Rect>>,
    pub commands: Vec<Rect>,
    pub cards: Vec<Rect>,
    pub options: Vec<Vec<Rect>>,
    pub height: f32,
}

fn check_height(theme: &CapyTheme) -> f32 {
    let f = &theme.metrics.form;
    f.check_box[0].max(theme.metrics.typography.body.line_height) + f.check_pad * 2.0
}

impl<'a> PanelConfiguration<'a> {
    pub fn of(view: &'a PanelView) -> Self {
        Self {
            title: &view.configuration_title,
            hint: &view.configuration_hint,
            checks: view.controls.iter().map(|control| (control.label.as_ref(), control.visible_in_panel, ConfigurationField::of(control.control),
                control.commands.iter().map(|(_, label)| label.as_ref()).collect())).collect(),
            sections: view.toolbar_options.iter().map(|section| section.iter().filter(|item| item.action.is_some()).map(|item| ConfigurationOption {
                label: &item.label, hint: &item.hint, selected: item.selected, enabled: item.enabled,
            }).collect()).collect(),
        }
    }

    pub fn measured_layout(&self, theme: &CapyTheme, area: Rect) -> PanelConfigurationLayout {
        self.layout(theme, area, |text, style, width| ctk::with_shared_measurer(|m| {
            let size = m.measure(TextMeasureRequest::new(text, style.into()).with_max_width(width));
            [size.width, size.height]
        }))
    }

    pub fn layout(&self, theme: &CapyTheme, area: Rect, measure: impl Fn(&str, TypeStyle, Option<f32>) -> [f32; 2]) -> PanelConfigurationLayout {
        let t = &theme.metrics.typography;
        let (x, width) = (area.x + MARGIN, (area.width - MARGIN * 2.0).max(0.0));
        let mut y = area.y + MARGIN;
        let mut place = |height: f32| {
            let rect = Rect::new(x, y, width, height);
            y += height + GAP;
            rect
        };
        let title = place(t.header.line_height);
        let hint = place(measure(self.hint, t.body, Some(width))[1].max(t.body.line_height));
        let check = check_height(theme);
        let mut commands = Vec::new();
        let (checks, fields) = self.checks.iter().map(|(_, _, kind, labels)| {
            let naturals: Vec<f32> = labels.iter().map(|label| theme.button_natural_width(CapyButton::Raised, ctk::SurfaceTone::Opaque, |style| measure(label, style, None)[0].ceil())).collect();
            let cells = command_cells(theme, width, &naturals);
            let field = kind.map(|kind| if kind == ConfigurationField::Commands { cells.iter().map(|cell| cell.max_y()).fold(0.0, f32::max) } else { kind.height(theme, width) });
            let row = place(check + ROW_SPACING + field.map_or(0.0, |height| height + ROW_SPACING));
            commands.extend(cells.into_iter().map(|cell| cell.translate(row.x, row.y + check + ROW_SPACING)));
            let field_width = if *kind == Some(ConfigurationField::Color) { theme.metrics.control_height * 2.0 } else { row.width };
            (Rect::new(row.x, row.y, row.width, check), field.map(|height| Rect::new(row.x, row.y + check + ROW_SPACING, field_width, height)))
        }).unzip();
        let separator = theme.metrics.boxed_list.separator;
        let (mut cards, mut options) = (Vec::new(), Vec::new());
        for section in self.sections.iter().filter(|section| !section.is_empty()) {
            let heights: Vec<f32> = section.iter().map(|o| if o.selected.is_some() { check + CHECK_MARGIN * 2.0 } else { BUTTON_ROW_HEIGHT }).collect();
            let card = place(heights.iter().sum::<f32>() + separator * heights.len().saturating_sub(1) as f32);
            let mut top = card.y;
            options.push(heights.iter().map(|&h| {
                let row = Rect::new(card.x, top, card.width, h);
                top += h + separator;
                row
            }).collect());
            cards.push(card);
        }
        let height = (y - GAP + MARGIN - area.y).max(0.0);
        PanelConfigurationLayout { title, hint, checks, fields, commands, cards, options, height }
    }

    pub fn paint_frame<O>(&self, ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, layout: &PanelConfigurationLayout) {
        let (heading, ink) = TextRole::SectionHeadingBody.resolve(theme);
        paint_text_styled(ctx, layout.title, self.title, heading, ink, TextAlign::Start, Some(1));
        let (body, dim) = TextRole::BodySecondary.resolve(theme);
        paint_text_styled(ctx, layout.hint, self.hint, body, dim, TextAlign::Start, None);
        let separator = theme.metrics.boxed_list.separator;
        for (card, rows) in layout.cards.iter().zip(&layout.options) {
            paint_card(ctx, theme, *card, theme.metrics.form.list_radius);
            for row in rows.iter().skip(1) {
                ctx.declare(Rect::new(row.x, row.y - separator, row.width, separator)).fill(theme.palette.card_shade).finish();
            }
        }
    }

    pub fn paint_command<O>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, rect: Rect, label: &str, state: Interaction) {
        Button::new(CapyButton::Raised, rect).label(label).state(state).paint(ctx, theme);
    }

    pub fn paint_check<O>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, rect: Rect, label: &str, on: bool, state: Interaction) {
        Checkbox { class: CapyCheckbox::Dialog, rect, checked: on, label: Some(label), state }.paint(ctx, theme);
    }

    pub fn paint_option<O>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, rect: Rect, option: &ConfigurationOption<'_>, state: Interaction) {
        let state = state.with(Interaction::DISABLED, !option.enabled);
        if let Some(on) = option.selected {
            let inner = Rect::new(rect.x + CHECK_MARGIN, rect.y + CHECK_MARGIN, (rect.width - CHECK_MARGIN * 2.0).max(0.0), (rect.height - CHECK_MARGIN * 2.0).max(0.0));
            Checkbox { class: CapyCheckbox::Radio, rect: inner, checked: on, label: Some(option.label), state }.paint(ctx, theme);
            return;
        }
        if option.hint.is_empty() {
            Button::new(CapyButton::Ghost, rect).label(option.label).state(state).paint(ctx, theme);
            return;
        }
        Button::new(CapyButton::Ghost, rect).state(state).paint(ctx, theme);
        let pad = theme.metrics.spacing.xl;
        let (body, ink) = TextRole::Body.resolve(theme);
        let (_, dim) = TextRole::BodySecondary.resolve(theme);
        let line = Rect::new(rect.x + pad, rect.y + (rect.height - body.line_height) * 0.5, (rect.width - pad * 2.0).max(0.0), body.line_height);
        paint_text_styled(ctx, line, option.label, body, ink, TextAlign::Start, Some(1));
        paint_text_styled(ctx, line, option.hint, body, dim, TextAlign::End, Some(1));
    }
}

pub fn joined_radii(theme: &CapyTheme, expansion: &PanelExpansion) -> (Radii, [bool; 4]) {
    let (left, flush) = (expansion.configuration.x < expansion.preview.x, expansion.configuration.y == 0.0);
    let config = Radii::uniform(theme.metrics.radius.surface)
        .squared(if left { [false, true, true, false] } else { [true, false, false, true] });
    let preview_square = if left { [flush, false, false, true] } else { [false, flush, true, false] };
    (config, preview_square)
}

pub fn paint_join<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, preview: Rect, configuration: Rect) {
    let left = configuration.x < preview.x;
    let (x, radii) = if left { (preview.x - JOIN, Radii::new(JOIN, 0.0, 0.0, 0.0)) } else { (preview.max_x(), Radii::new(0.0, JOIN, 0.0, 0.0)) };
    ctk::glass::ConcaveFillet { rect: Rect::new(x, configuration.y - JOIN, JOIN, JOIN), radii, fill: theme.palette.panel_opaque }.draw(ctx);
}

pub type PresentedExpansion = (PanelExpansion, Arc<PanelView>);

#[derive(Default)]
pub struct ExpansionMotion {
    view: Option<Arc<PanelView>>,
    target: f32,
    tween: StyleTweens<(), f32>,
}

impl ExpansionMotion {
    fn transition() -> Transition {
        Transition::new(AnimProp::Scale, CAPY_METRICS.motion.ease_out, CAPY_METRICS.motion.emphasized)
    }

    pub fn sync(&mut self, next: Option<&Arc<PanelView>>, layout: &DockLayout, now_ns: u64, reduced: bool) {
        let current = self.tween.sample(&(), self.target, now_ns);
        match next {
            Some(view) => {
                let shown = self.view.as_ref().map(|shown| shown.id);
                let joined = shown.is_some_and(|id| id == view.id || layout.panel_group(id) == layout.panel_group(view.id));
                if shown != Some(view.id) || self.target < 1.0 {
                    self.tween.start((), if joined { current } else { 0.0 }, 1.0, Self::transition(), now_ns, reduced);
                }
                (self.view, self.target) = (Some(view.clone()), 1.0);
            }
            None if self.view.is_some() && self.target > 0.0 => {
                self.tween.start((), current, 0.0, Self::transition(), now_ns, reduced);
                self.target = 0.0;
                if self.tween.is_empty() { self.view = None; }
            }
            None => {}
        }
    }

    pub fn settle(&mut self, now_ns: u64) -> bool {
        let moving = !self.tween.is_empty();
        self.tween.step(now_ns);
        let settled = moving && self.tween.is_empty();
        if settled && self.target == 0.0 { self.view = None; }
        settled
    }

    pub fn moving(&self) -> bool { !self.tween.is_empty() }
    pub fn panel(&self) -> Option<Panel> { self.view.as_ref().map(|view| view.id) }

    pub fn presented(&self, layout: &DockLayout, theme: &CapyTheme, viewport: [f32; 2], now_ns: u64) -> Option<PresentedExpansion> {
        let view = self.view.clone()?;
        let sizing = layout.expanded_panel(viewport, view.id, [0.0; 2], 1.0)?;
        let content = PanelConfiguration::of(&view).measured_layout(theme, Rect::new(0.0, 0.0, sizing.configuration.width, 0.0)).height;
        let progress = self.tween.sample(&(), self.target, now_ns);
        layout.expanded_panel(viewport, view.id, [0.0, content], progress).map(|expansion| (expansion, view))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_actions_wrap_at_their_natural_widths_like_gtk_flow_box() {
        let theme = CapyTheme::light_default();
        let naturals = [104.0, 156.0, 110.0, 98.0, 102.0];
        let cells = command_cells(&theme, 400.0, &naturals);
        let columns = cells.iter().filter(|cell| cell.y == 0.0).count();
        assert_eq!(columns, 3, "as many columns as the natural widths fit: {cells:?}");
        assert!(cells.iter().zip(&naturals).all(|(cell, natural)| cell.width >= *natural - 0.5), "no button is narrower than its label: {cells:?}");
        assert!(cells[1].width > cells[0].width, "a column takes its widest label's width: {cells:?}");
        assert!(cells.iter().all(|cell| cell.max_x() <= 400.0 + 0.5) && command_cells(&theme, 360.0, &naturals).iter().filter(|cell| cell.y == 0.0).count() == 2, "the rows fill the field and wrap when the widths do not fit: {cells:?}");
        assert_eq!(command_cells(&theme, 356.0, &[300.0; 5]).iter().filter(|cell| cell.y == 0.0).count(), COMMAND_COLUMNS[0], "a line holds at least two buttons");
        assert_eq!(command_cells(&theme, 2000.0, &[60.0; 8]).iter().filter(|cell| cell.y == 0.0).count(), COMMAND_COLUMNS[1], "a line holds at most six buttons");
    }
}
