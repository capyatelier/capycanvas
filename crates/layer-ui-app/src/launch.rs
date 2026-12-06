use std::sync::Arc;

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
    let Some((effect, caption_opacity, takes_input)) = inputs.read(|ctx| ctx.frame().launch
        .map(|(effect, frame)| (effect, frame.caption_opacity, frame.takes_input))) else { return };
    let mark = inputs.read(|ctx| ctx.frame().snapshot.map(|s| s.settings.settings.zen_icon.launch_mark()));
    let caption: Option<Arc<str>> = inputs.read(|ctx| ctx.frame().snapshot.map(|s| layer_ui::bootstrap_view(&s.settings.localization).launch_caption));
    let mut parts = PartTable::new();
    let part = OverlayPart::LaunchCover;
    let input = takes_input.then(|| parts.register_hit(mount, part.part_key(), part));
    let cover = LaunchCover { mark, caption: caption.as_deref().unwrap_or_default(), caption_opacity, input };
    out.with_effect(effect, |out| { cover.paint(out, &theme, viewport); });
    inputs.publish((mount, parts), |ctx, (mount, parts)| ctx.state().parts_builder.publish(mount, MountedParts::Overlay(parts)));
}
