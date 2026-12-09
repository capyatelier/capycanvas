use ctk::PartTable;
use layer_ui_kit::components::launch::LaunchCover;

use crate::hit::ComponentKey;
use crate::host::CapyCtx;
use crate::overlays::OverlayPart;
use crate::retained::CapyPaintCtx;
use crate::scene::BuildInputs;
use crate::targets::MountedParts;

pub(crate) fn launch_cover_visible(ctx: &CapyCtx<'_>) -> bool { ctx.frame().launch.is_some() }

pub(crate) fn build_launch_cover(inputs: &mut BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
    let Some(mount) = out.mount_id(&ComponentKey::Launch) else { return };
    let theme = inputs.read(|ctx| ctx.frame().theme);
    let viewport = inputs.read(|ctx| ctx.frame().viewport);
    let Some((effect, takes_input)) = inputs.read(|ctx| ctx.frame().launch.map(|(effect, frame)| (effect, frame.takes_input))) else { return };
    let mark = inputs.read(|ctx| ctx.frame().snapshot.map(|s| s.settings.settings.zen_icon.launch_mark()));
    let progress = inputs.read(|ctx| ctx.frame().snapshot.map_or(0.0, |s| layer_ui::launch_bar_fraction(s.settings.platform, s.launch.progress)));
    let screen = inputs.read(|ctx| ctx.frame().snapshot.map_or(layer_ui::gallery::ScreenMode::Canvas, |s| s.gallery.screen));
    let mut parts = PartTable::new();
    let part = OverlayPart::LaunchCover;
    let input = takes_input.then(|| parts.register_hit(mount, part.part_key(), part));
    let cover = LaunchCover { mark, progress, input, background: theme.launch_background(screen) };
    out.with_effect(effect, |out| { cover.paint(out, &theme, viewport); });
    inputs.publish((mount, parts), |ctx, (mount, parts)| ctx.state().parts_builder.publish(mount, MountedParts::Overlay(parts)));
}
