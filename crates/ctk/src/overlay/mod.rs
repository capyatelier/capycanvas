pub mod dialog;
pub mod menu;
pub mod stack;
pub mod toast;
pub mod tooltip;

use std::sync::Arc;
use ctk_scene::{EffectTree, HitRegionBuilder, Rect, SceneTransaction, ScrollTree, TransformTree};
use crate::interaction::InteractionSnapshot;
use crate::paint::PaintCtx;
use crate::retained::SubtreeBuilder;
use crate::style::{MenuCatalog, TooltipCatalog};

pub use dialog::{
    ModalDialog, ModalDialogButton, ModalKeyAction, SearchDialog,
    SearchDialogIds, SearchDialogState, SearchKeyAction, classify_modal_key,
};
pub use menu::MenuPopup;
pub use stack::{
    MenuKeyOutcome, PopupA11yIds, PopupItemLayout, PopupItemSpec, PopupKind, PopupModel,
    PopupStack, TOOLTIP_DELAY_NS, TooltipPhase,
};
pub use toast::{ToastBanner, toast_banner_rect};
pub use tooltip::TooltipPopup;

pub fn pointer_anchor([x, y]: [f32; 2]) -> Rect { Rect::new(x, y, 1.0, 1.0) }

pub fn build_popup_scene<K, A, MC, TC, Th>(
    popup: &PopupModel<K, A>, menu_class: MC, tooltip_class: TC,
    hovered_item: Option<usize>, scale: f32, theme: &Th,
) -> SceneTransaction
where
    MC: Copy,
    TC: Copy,
    Th: MenuCatalog<Class = MC> + TooltipCatalog<Class = TC>,
{
    match popup.kind {
        PopupKind::Menu { .. } => {
            MenuPopup { class: menu_class, popup, hovered_item, scale }.scene(theme)
        }
        PopupKind::Tooltip { .. } => TooltipPopup { class: tooltip_class, popup, scale }.scene(theme),
    }
}

pub(crate) fn popup_scene(logical_size: [u32; 2], scale: f32, paint: impl FnOnce(&mut PaintCtx<'_, (), ()>)) -> SceneTransaction {
    let (w, h) = (logical_size[0].max(1) as f32, logical_size[1].max(1) as f32);
    let mut builder: SubtreeBuilder<(), ()> = SubtreeBuilder::new([w, h], scale.max(0.5), false, InteractionSnapshot::empty());
    paint(&mut PaintCtx::from_builder(&mut builder));
    let (mut transforms, mut effects) = (TransformTree::new(), EffectTree::new());
    transforms.resolve();
    effects.resolve();
    let mut hits = HitRegionBuilder::new();
    hits.push(Rect::new(0.0, 0.0, w, h), true, None);
    SceneTransaction {
        display_list: Arc::new(builder.list), transforms, clips: builder.clips, effects,
        scrolls: ScrollTree::new(), hit_regions: hits.build(), dirty_rects: Vec::new(), full_redraw: true,
    }
}
