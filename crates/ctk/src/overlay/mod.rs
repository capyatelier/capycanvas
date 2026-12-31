pub mod dialog;
mod fade;
pub mod group;
pub mod inline_nav;
pub mod menu;
pub mod popover;
pub mod search_list;
pub mod shared_element;
pub mod stack;
mod surface_morph;
pub mod toast;
pub mod tooltip;

use std::sync::Arc;
use ctk_scene::{CornerCurve, EffectTree, HitRegionBuilder, Rect, SceneTransaction, ScrollTree, TransformTree};
use crate::interaction::InteractionSnapshot;
use crate::paint::PaintCtx;
use crate::retained::SubtreeBuilder;

pub use dialog::{
    AlertContent, AlertSpacing, AlertWidths, DialogAlign, DialogFooter, DialogFrame, DialogHeaderBar, DialogHeaderButton, DialogKey,
    DialogLayout, DialogMotion, DialogPage, DialogPull, DialogResponse, PageScope, PageSlideClock, PageStack, PageSwipe, Presented, StackCover, StackLook, StackTransition, DialogScrollArea, DialogSlot, DialogSurface, SearchDialog, SearchDialogIds, SearchDialogState, SearchKeyAction, SearchResult, SearchResultsScroll,
    dialog_key,
};
pub use surface_morph::{MorphFace, MorphSample, RectMorph, SurfaceMorph};
pub use fade::PopupFade;
pub use group::{PopupGroup, PopupTrigger, TriggerPress};
pub use inline_nav::{InlineMenuKey, InlineMenuNav};
pub use menu::MenuPopup;
pub use popover::{InlineMenu, Popover, PopoverBlock, PopoverMenu, next_popover_id};
pub use search_list::{SearchList, SearchListEvent, SearchListPlace};
pub use shared_element::{HeroPose, ScreenSwitch, ScreenSwitchSample, ScreenTarget, ScrubSample};
pub use stack::{
    MenuKeyOutcome, MenuTouchAction, PopupA11yIds, PopupItemLayout, PopupItemSpec, PopupPicture, ChoiceIndicator, PopupAnchor, PopupKind, PopupModel,
    PopoverSurface, PopupStack, TOOLTIP_DELAY_NS, TooltipPhase,
};
pub use toast::{TimedOutcome, TimedSurface, ToastBanner, toast_banner_rect};
pub use tooltip::{TooltipContent, TooltipPopup, TooltipRow};

pub fn pointer_anchor([x, y]: [f32; 2]) -> Rect { Rect::new(x, y, 1.0, 1.0) }

pub(crate) fn popup_scene(logical_size: [u32; 2], scale: f32, curve: CornerCurve, paint: impl FnOnce(&mut PaintCtx<'_, (), ()>, &mut HitRegionBuilder)) -> SceneTransaction {
    let (w, h) = (logical_size[0].max(1) as f32, logical_size[1].max(1) as f32);
    let mut builder: SubtreeBuilder<(), ()> = SubtreeBuilder::new([w, h], scale.max(0.5), false, InteractionSnapshot::empty(), curve);
    let mut hits = HitRegionBuilder::new(curve);
    paint(&mut PaintCtx::from_builder(&mut builder), &mut hits);
    let (mut transforms, mut effects) = (TransformTree::new(), EffectTree::new());
    transforms.resolve();
    effects.resolve();
    SceneTransaction {
        display_list: Arc::new(builder.list), transforms, clips: builder.clips, effects,
        scrolls: ScrollTree::new(), hit_regions: hits.build(), dirty_rects: Vec::new(), full_redraw: true,
    }
}
