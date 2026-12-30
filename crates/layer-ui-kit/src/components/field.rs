use std::hash::Hash;

use accesskit::NodeId;
use ctk::paint::{MountedControl, MountedFocus, MountedHitShape};
use ctk::{Interaction, LocalHit, PaintCtx, SurfaceTone, TextField, TextFieldKind, TextInputCatalog, TextInputStyle};
use ctk_scene::{CursorIcon, Radii, Rect};

use crate::{CapyTextInput, CapyTheme};

pub struct FieldMount<O> {
    pub hit: LocalHit,
    pub node: NodeId,
    pub owner: O,
    pub parent: NodeId,
    pub rect: Rect,
    pub clip: Rect,
}

impl<O: Copy + Eq + Hash> FieldMount<O> {
    pub fn bind(&self, ctx: &mut PaintCtx<'_, LocalHit, O>, field: Option<&TextField>, enabled: bool) -> Interaction {
        let control = MountedControl { hit: self.hit, spec: MountedFocus::Text.control(self.node, CursorIcon::Text), shape: MountedHitShape::Rect };
        let shown = enabled.then(|| control.bind(ctx, self.owner, self.rect, self.clip)).flatten();
        if let Some(field) = field {
            field.set_node(self.node);
            field.place(shown);
        }
        ctx.interaction_for_owned(&self.owner, &self.hit, Some(self.node)).with(Interaction::DISABLED, !enabled)
    }

    pub fn declare(&self, ctx: &mut PaintCtx<'_, LocalHit, O>, field: &TextField, author: &str, name: &str, invalid: bool) {
        if !ctx.declares_a11y() { return; }
        ctx.a11y_owned_scrolled(Some(self.parent), self.node, self.owner, self.rect, self.clip, || field.accessibility(author, name, self.rect, invalid));
        ctx.a11y_owned_scrolled(Some(self.node), ctk::a11y::text_run_id(self.node), self.owner, self.rect, self.clip, || field.text_run(self.rect));
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FieldFrame {
    pub class: CapyTextInput,
    pub rect: Rect,
    pub state: Interaction,
}

impl FieldFrame {
    fn style(&self, theme: &CapyTheme, tone: SurfaceTone) -> TextInputStyle {
        theme.text_input_style(self.class, TextFieldKind::Text, tone, self.state)
    }

    pub fn radius(&self, theme: &CapyTheme) -> f32 {
        self.style(theme, SurfaceTone::Opaque).radius
    }

    pub fn paint_fill<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme) {
        let style = self.style(theme, ctx.tone);
        ctx.declare(self.rect).radii(Radii::uniform(style.radius)).fill(style.fill).finish();
    }

    pub fn paint<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme) {
        let style = self.style(theme, ctx.tone);
        ctx.declare(self.rect).radii(Radii::uniform(style.radius)).fill(style.fill).focus_ring(style.focus_ring).finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_share_the_entry_fill_radius_and_ring() {
        let theme = CapyTheme::light_default();
        for class in [CapyTextInput::Field, CapyTextInput::Page, CapyTextInput::Alert] {
            for state in [Interaction::default(), Interaction::FOCUSED, Interaction::DISABLED] {
                let entry = theme.text_input_style(class, TextFieldKind::Text, SurfaceTone::Opaque, state);
                let frame = FieldFrame { class, rect: Rect::new(0.0, 0.0, 80.0, 34.0), state }.style(&theme, SurfaceTone::Opaque);
                assert_eq!((frame.fill, frame.radius, frame.focus_ring), (entry.fill, entry.radius, entry.focus_ring));
            }
        }
        assert_eq!(ctk_scene::Color::TRANSPARENT, theme.text_input_style(CapyTextInput::Spin, TextFieldKind::Text, SurfaceTone::Opaque, Interaction::FOCUSED).fill);
    }
}
