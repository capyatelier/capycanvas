use ctk_scene::{Color, GlassMode, Radii, Rect, ShapeKind};

use crate::paint::PaintCtx;

pub struct SignedGlass {
    pub rect: Rect,
    pub radii: Radii,
    pub tint: Color,
    pub mode: GlassMode,
}

impl SignedGlass {
    pub fn draw<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>) {
        if self.rect.is_empty() {
            return;
        }
        ctx.record_damage(self.rect);
        ctx.declare(self.rect)
            .radii(self.radii)
            .shape(ShapeKind::Squircle)
            .glass(self.tint, self.mode)
            .finish();
    }
}

pub struct ConcaveFillet {
    pub rect: Rect,
    pub radii: Radii,
    pub fill: Color,
}

impl ConcaveFillet {
    pub fn draw<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>) {
        if self.rect.is_empty() || self.fill.0[3] <= 0.0 {
            return;
        }
        ctx.declare(self.rect)
            .radii(self.radii)
            .shape(ShapeKind::Squircle)
            .fill(self.fill)
            .concave_fillet()
            .finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_glass_and_concave_fillet_emit_expected_commands() {
        use crate::retained::SubtreeBuilder;
        use ctk_scene::DrawCmd;

        let mut builder: SubtreeBuilder<u32, u32> =
            SubtreeBuilder::new([200.0, 200.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        {
            let mut ctx = crate::paint::PaintCtx::from_builder(&mut builder);
            SignedGlass {
                rect: Rect::new(10.0, 20.0, 6.0, 48.0),
                radii: Radii::new(-6.0, 0.0, 0.0, -6.0),
                tint: Color::rgba(0.2, 0.2, 0.2, 0.8),
                mode: GlassMode::CanvasBlur,
            }
            .draw(&mut ctx);
            ConcaveFillet {
                rect: Rect::new(10.0, 14.0, 6.0, 6.0),
                radii: Radii::new(6.0, 0.0, 0.0, 0.0),
                fill: Color::rgba(0.2, 0.2, 0.2, 0.8),
            }
            .draw(&mut ctx);
        }
        assert!(matches!(
            builder.list.commands[0],
            DrawCmd::GlassPanel { radii, mode: GlassMode::CanvasBlur, .. } if radii.0 == [-6.0, 0.0, 0.0, -6.0]
        ));
        assert!(matches!(
            builder.list.commands[1],
            DrawCmd::ConcaveFillet { radii, .. } if radii.0 == [6.0, 0.0, 0.0, 0.0]
        ));
    }
}
