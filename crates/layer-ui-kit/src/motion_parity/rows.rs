use ctk::{Curve, SpringParams};

use super::{CSS_EASE_IN_OUT, CSS_EASE_OUT, Counterpart as C, Ctk, EASE_OUT_CUBIC, EASE_OUT_QUAD, LINEAR, Pivot, Reduced, Reference as R, Row, Travel as T, Want, have, want};
use crate::theme::CAPY_METRICS;

fn source_number(file: &str, name: &str) -> f32 {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../").to_owned() + file).unwrap();
    let line = text.lines().find(|line| line.contains(&format!("const {name}:"))).unwrap_or_else(|| panic!("{file} has no const {name}"));
    let value = line.split('=').nth(1).unwrap().trim().trim_end_matches(';').replace('_', "");
    value.parse().unwrap_or_else(|_| panic!("{file} {name} = {value} is not a number"))
}

fn ms(duration: std::time::Duration) -> f32 { duration.as_secs_f32() * 1000.0 }
fn tween(curve: Curve, duration: std::time::Duration) -> Ctk { Ctk::Tween(curve, ms(duration)) }
fn spring(params: SpringParams) -> Ctk { Ctk::Spring(params) }
const fn adw(damping: f32, mass: f32, stiffness: f32) -> R { R::Spring { damping, mass, stiffness } }
const fn timed(ms: f32, ease: [f32; 4]) -> R { R::Timed { ms, ease } }
const fn with(base: Want, pivot: Pivot, overshoot: bool, reduced: Reduced) -> Want { Want { pivot, overshoot, reduced, ..base } }

const SHEET_OPEN: Want = with(want(adw(0.62, 1.0, 500.0), T::Scale(0.8)), Pivot::Window, true, Reduced::Fade);
const SHEET_CLOSE: Want = with(want(adw(0.62, 1.0, 500.0), T::Scale(0.8)), Pivot::Window, false, Reduced::Fade);
const BOTTOM_SHEET: Want = with(want(adw(0.8, 1.0, 400.0), T::FullSlide), Pivot::Edge, true, Reduced::Critical);
const NAVIGATION: Want = with(want(adw(1.0, 1.0, 1000.0), T::FullSlide), Pivot::Edge, false, Reduced::Snap);
const STACK_SLIDE: Want = want(timed(200.0, EASE_OUT_CUBIC), T::FullSlide);
const STACK_FADE: Want = want(timed(200.0, EASE_OUT_CUBIC), T::Opacity);
const BUTTON: Want = want(timed(200.0, EASE_OUT_QUAD), T::Color);

fn params(curve: Curve) -> Option<SpringParams> {
    let Curve::Spring { stiffness, damping, mass } = curve else { return None };
    Some(SpringParams::new(damping / (2.0 * (stiffness * mass).sqrt()), mass, stiffness))
}
fn dialog_motion(open: bool, travel_opacity: bool) -> super::Have {
    let (normal, reduced) = (CAPY_METRICS.motion.dialog(false), CAPY_METRICS.motion.dialog(true));
    let transition = if open { normal.enter } else { normal.exit };
    let reduced_motion = if travel_opacity { reduced.faded() } else { reduced };
    let fade_only = reduced_motion.from.scale == 1.0 && reduced_motion.from.opacity < 1.0
        && reduced_motion.enter.reduced && params(reduced_motion.enter.curve).is_some_and(|p| p.damping_ratio >= 1.0);
    let reduced = if fade_only { Reduced::Fade } else { Reduced::Snap };
    let Some(spring_params) = params(transition.curve) else { return have(tween(transition.curve, transition.duration), T::Scale(normal.from.scale)) };
    if travel_opacity { return super::Have { reduced, ..have(spring(spring_params), T::Opacity) } }
    super::Have { curve: spring(spring_params), travel: T::Scale(normal.from.scale), pivot: Pivot::Window, overshoot: open && spring_params.damping_ratio < 1.0, reduced }
}
fn bottom_sheet() -> super::Have {
    let open = CAPY_METRICS.motion.bottom_sheet(100.0, false);
    let reduced = CAPY_METRICS.motion.bottom_sheet(100.0, true);
    let critical = matches!(reduced.enter.curve, Curve::Spring { .. }) && reduced.enter.reduced && open.enter.curve != reduced.enter.curve;
    let Some(params) = params(open.enter.curve) else { return have(tween(open.enter.curve, open.enter.duration), T::Offset(open.from.offset[1])) };
    super::Have { curve: spring(params), travel: if open.from.offset[1] == 100.0 { T::FullSlide } else { T::Offset(open.from.offset[1]) }, pivot: Pivot::Edge,
        overshoot: params.damping_ratio < 1.0, reduced: if critical { Reduced::Critical } else { Reduced::Snap } }
}
fn page_slide() -> super::Have {
    let slide = CAPY_METRICS.motion.page_slide(100.0);
    have(tween(slide.enter.curve, slide.enter.duration), if slide.from.offset[1] == -100.0 && slide.to.offset[1] == -100.0 { T::FullSlide } else { T::Offset(slide.from.offset[1]) })
}
fn sheet_drag() -> super::Have {
    let spec = ctk::SettleSpec::stops(vec![0.0, 100.0], CAPY_METRICS.motion.bottom_sheet, 300.0).overshooting_below(10.0);
    super::Have { overshoot: spec.below != ctk::settle::Zone::Locked, ..bottom_sheet() }
}
fn slide_sheet() -> super::Have { let t = ctk::StackTransition::Sheet.progress(&CAPY_METRICS.motion); have(tween(t.curve, t.duration), T::FullSlide) }
fn stack_slide() -> super::Have { have(tween(CAPY_METRICS.motion.ease_out, CAPY_METRICS.motion.emphasized), T::FullSlide) }
fn page_fade() -> super::Have { let t = CAPY_METRICS.motion.page(std::cmp::Ordering::Equal).enter; have(tween(t.curve, t.duration), T::Opacity) }
fn swipe_back() -> super::Have { super::Have { pivot: Pivot::Edge, ..have(spring(CAPY_METRICS.motion.navigation), T::FullSlide) } }
fn control_state() -> super::Have { let t = CAPY_METRICS.motion.control_state(); have(tween(t.curve, t.duration), T::Color) }
fn tint() -> super::Have { let t = CAPY_METRICS.motion.tint(); have(tween(t.curve, t.duration), T::Color) }
fn tab_state() -> super::Have { let t = CAPY_METRICS.motion.tab_state(); have(tween(t.curve, t.duration), T::Color) }
fn swatch_reveal() -> super::Have { let t = CAPY_METRICS.motion.reveal(); have(tween(t.curve, t.duration), T::Size) }
fn expander_arrow() -> super::Have { let t = CAPY_METRICS.motion.rotation(); have(tween(t.curve, t.duration), T::Position) }
fn toggle() -> super::Have { let t = CAPY_METRICS.motion.toggle(); have(tween(t.curve, t.duration), T::Position) }
fn dock() -> super::Have { have(tween(CAPY_METRICS.motion.ease_out, CAPY_METRICS.motion.emphasized), T::Size) }
fn navigation_settle(travel: T) -> super::Have { have(spring(CAPY_METRICS.motion.navigation), travel) }
fn list_shift() -> super::Have { let t = CAPY_METRICS.motion.list().shift; have(tween(t.curve, t.duration), T::Position) }
fn tab_slide() -> super::Have { let t = CAPY_METRICS.motion.tab_slide(); have(tween(t.curve, t.duration), T::Position) }
fn carousel() -> super::Have { have(spring(ctk::settle::CAROUSEL_SPRING), T::Position) }
fn zen_fade() -> super::Have { have(Ctk::Tween(CAPY_METRICS.motion.css_ease_out, source_number("layer-ui-app/src/host.rs", "ZEN_FADE_DURATION_NS") / 1e6), T::Opacity) }
fn launch_reveal() -> super::Have { have(Ctk::Tween(CAPY_METRICS.motion.ease_out, layer_ui::LAUNCH_REVEAL_MS as f32), T::Opacity) }
fn bubble(name: &'static str) -> super::Have {
    have(Ctk::Tween(Curve::EASE_OUT_CUBIC, source_number("layer-ui-kit/src/components/bubble/motion.rs", name)), T::Opacity)
}
fn scrollbar_slider() -> super::Have { let t = crate::theme::SCROLLBAR_SLIDER; have(tween(t.curve, t.duration), T::Size) }
fn scrollbar_fade() -> super::Have { let t = crate::theme::SCROLLBAR_FADE; have(tween(t.curve, t.duration), T::Opacity) }
fn kinetic() -> super::Have { have(Ctk::Tween(Curve::CubicBezier { x1: 0.175, y1: 0.5, x2: 0.35, y2: 1.0 }, 555.2), T::Position) }
fn overshoot() -> super::Have { have(spring(ctk::settle::CAROUSEL_SPRING), T::Position) }
fn pulse() -> super::Have { have(Ctk::Loop(source_number("layer-ui-kit/src/components/progress.rs", "PULSE_PERIOD_NS") / 1e6), T::Position) }
fn menu_item() -> super::Have {
    use ctk::MenuCatalog;
    match crate::CapyTheme::default().menu_style(crate::CapyMenu::Button, ctk::SurfaceTone::Opaque, ctk::Interaction::HOVER).transition {
        Some(t) => have(tween(t.curve, t.duration), T::Color),
        None => have(Ctk::Tween(Curve::CubicBezier { x1: 0.0, y1: 0.0, x2: 1.0, y2: 1.0 }, 0.0), T::Color),
    }
}

const OWNER_SPRINGS: &str = "owner 12-06: springs where a user expects them (spring-design.md, PAR-8..14)";
const OWNER_SOLID_DIALOGS: &str = "owner 01-01: dialog cards stay opaque in every frame and appear at once under reduced motion";

pub(super) fn all() -> Vec<Row> {
    vec![
        Row { id: "dialog.floating.open", gtk: "adw-floating-sheet.c:34,85,221 (AdwDialog floating sheet, libadwaita 1.9.4)", trigger: "present a dialog on a wide window",
            want: SHEET_OPEN, ctk: C::Deliberate(OWNER_SOLID_DIALOGS, || dialog_motion(true, false)) },
        Row { id: "dialog.floating.close", gtk: "adw-floating-sheet.c:485-489 (clamped close)", trigger: "close a floating dialog",
            want: SHEET_CLOSE, ctk: C::Deliberate(OWNER_SOLID_DIALOGS, || dialog_motion(false, false)) },
        Row { id: "dialog.floating.dimming", gtk: "adw-floating-sheet.c dimming opacity = clamp(progress)", trigger: "dialog open and close",
            want: with(want(adw(0.62, 1.0, 500.0), T::Opacity), Pivot::None, false, Reduced::Fade), ctk: C::Ctk("ctk DialogSurface scrim, MotionTokens::dialog faded", || dialog_motion(true, true)) },
        Row { id: "dialog.bottom.open", gtk: "adw-bottom-sheet.c:33-34,216 (AdwDialog bottom sheet at <= 450 wide or <= 360 tall; preview_dialog.rs:38 Refine and Frequency Separation)",
            trigger: "present a canvas panel (Refine, Frequency Separation)", want: BOTTOM_SHEET, ctk: C::Ctk("ctk MotionTokens::bottom_sheet via Presented::BottomSheet", bottom_sheet) },
        Row { id: "dialog.bottom.alert", gtk: "adw-dialog.c:24-25,464 (AdwAlertDialog presents as a bottom sheet at <= 450 wide or <= 360 tall)", trigger: "present an alert on a narrow window",
            want: BOTTOM_SHEET, ctk: C::Ctk("ctk MotionTokens::bottom_sheet via Presented::BottomSheet (layer-ui dialog_presentation_in: Alert -> CanvasPanel at <= 450 wide or <= 360 tall)", bottom_sheet) },
        Row { id: "dialog.bottom.drag", gtk: "adw-bottom-sheet.c:1250-1254,1350-1380 (swipe tracker, touch only without a drag handle, stops 0 and 1, overshoot past open)",
            trigger: "finger drag down on a bottom sheet", want: BOTTOM_SHEET, ctk: C::Ctk("ctk DirectSwipe on MotionTokens.bottom_sheet, overshooting (kit FormHost, app dialog_swipe_claim)", sheet_drag) },
        Row { id: "nav.push", gtk: "adw-navigation-view.c:22,2152 (pages slide over the previous page, which dims)", trigger: "open a subpage in Preferences, Export, Shortcuts or the workspace manager",
            want: NAVIGATION, ctk: C::Ctk("ctk PageStack StackTransition::Over (remembered page beneath, dimmed)", swipe_back) },
        Row { id: "nav.pop", gtk: "adw-navigation-view.c:22,2152", trigger: "Back on a dialog subpage", want: NAVIGATION, ctk: C::Ctk("ctk PageStack StackTransition::Over (leaving page replayed on top)", swipe_back) },
        Row { id: "nav.swipe", gtk: "adw-navigation-view.c:2152, adw-swipe-tracker.c:21,29,460 (touch swipe back, 300 px/s fling)", trigger: "finger swipe right on a dialog subpage",
            want: NAVIGATION, ctk: C::Ctk("ctk PageStack + DirectSwipe on MotionTokens.navigation", swipe_back) },
        Row { id: "page.phone.open", gtk: "page_dialog.rs:59,195 (Stack SlideDown 200 ms; gtkstack.c ease-out cubic)", trigger: "open a dialog in the phone layout",
            want: STACK_SLIDE, ctk: C::Ctk("ctk MotionTokens::page_slide via Presented::Page", page_slide) },
        Row { id: "page.phone.close", gtk: "page_dialog.rs:214 (Stack SlideUp 200 ms)", trigger: "close a phone page", want: STACK_SLIDE, ctk: C::Ctk("ctk MotionTokens::page_slide exit", page_slide) },
        Row { id: "page.crossfade", gtk: "color_editor.rs:833, new_drawing.rs:614 (Stack Crossfade, 200 ms default, gtkstack.c:2925)", trigger: "switch the colour editor or New Drawing action rows",
            want: STACK_FADE, ctk: C::Ctk("ctk MotionTokens::page(Equal)", page_fade) },
        Row { id: "page.slide_sheet", gtk: "slide_sheet.rs:25-29 (250 ms ease-out cubic slide from the bottom)", trigger: "open the colour editor swatch sheet or a New Drawing drawer",
            want: want(timed(250.0, EASE_OUT_CUBIC), T::FullSlide), ctk: C::Ctk("ctk PageStack StackTransition::Sheet in the New Drawing and colour editor dialogs", slide_sheet) },
        Row { id: "page.swatch_editor", gtk: "swatch_selector.rs:63-69 (Revealer SlideLeft or SlideDown, 250 ms default, gtkrevealer.c:764)", trigger: "choose Custom in a Preferences swatch row",
            want: want(timed(250.0, EASE_OUT_CUBIC), T::Size), ctk: C::Ctk("layer-ui-kit form swatch editor, ctk MotionTokens::reveal", swatch_reveal) },
        Row { id: "phone.menu.page", gtk: "workspace_phone_menu.rs:370 (Stack SlideLeftRight 200 ms)", trigger: "open or leave a phone menu page by tap", want: STACK_SLIDE,
            ctk: C::Ctk("ctk PageStack StackTransition::Slide in mount_phone_menu", stack_slide) },
        Row { id: "phone.menu.swipe", gtk: "phone_menu_swipe.rs:118 (150 ms ease-out cubic settle, layer-ui phone.rs:920)", trigger: "release a phone menu swipe back",
            want: want(timed(150.0, EASE_OUT_CUBIC), T::FullSlide), ctk: C::Deliberate(OWNER_SPRINGS, || navigation_settle(T::FullSlide)) },
        Row { id: "drawer.slide", gtk: "workspace_drawer.rs:1053 (PANEL_EXPANSION_MS 200 ms ease-out cubic)", trigger: "tap a drawer tile", want: want(timed(200.0, EASE_OUT_CUBIC), T::Size),
            ctk: C::CtkOnly("drawers fade and scale in and out like menus (PopupFade, MotionTokens::popup) instead of growing") },
        Row { id: "drawer.swipe", gtk: "workspace_drawer.rs:1053", trigger: "release a drawer pulled from its column icon", want: want(timed(200.0, EASE_OUT_CUBIC), T::Size),
            ctk: C::Deliberate(OWNER_SPRINGS, || navigation_settle(T::Size)) },
        Row { id: "drawer.stack", gtk: "workspace_drawer.rs:181 (Stack SlideUp or SlideDown, PANEL_EXPANSION_MS)", trigger: "switch the page inside a drawer", want: want(timed(200.0, EASE_OUT_CUBIC), T::FullSlide),
            ctk: C::Ctk("ctk PageStack StackTransition::Slide { vertical } in the layer card drawer (panel_ctx sliding_pages)", stack_slide) },
        Row { id: "panel.expand", gtk: "workspace.rs:790, workspace_customization.rs:727 (PANEL_EXPANSION_MS 200 ms ease-out cubic)", trigger: "collapse, expand or move a panel group",
            want: want(timed(200.0, EASE_OUT_CUBIC), T::Size), ctk: C::Ctk("layer-ui-kit dock DOCK_TRANSITION", dock) },
        Row { id: "panel.column_give", gtk: "workspace.rs:790 (column swipe closed animates on PANEL_EXPANSION_MS)", trigger: "drag a column edge past its minimum",
            want: want(timed(200.0, EASE_OUT_CUBIC), T::Size), ctk: C::Deliberate(OWNER_SPRINGS, || have(spring(SpringParams::new(1.0, 1.0, 1000.0)), T::Size)) },
        Row { id: "layer.swipe", gtk: "swipe_row.rs:174 (150 ms, TimedAnimation default ease-out cubic)", trigger: "release a layer row swipe", want: want(timed(150.0, EASE_OUT_CUBIC), T::Position),
            ctk: C::Deliberate(OWNER_SPRINGS, carousel) },
        Row { id: "palette.reorder", gtk: "palette_grid.rs:230 (140 ms ease-out cubic)", trigger: "drop a palette swatch", want: want(timed(140.0, EASE_OUT_CUBIC), T::Position),
            ctk: C::Ctk("ctk ListRows via ListMotion.shift (MotionTokens::list)", list_shift) },
        Row { id: "tab.reorder", gtk: "workspace_tab_drag.rs:72,85 (120 ms)", trigger: "drag a panel tab along its strip", want: want(timed(120.0, EASE_OUT_CUBIC), T::Position),
            ctk: C::Ctk("ctk TabSlideTracker via MotionTokens::tab_slide", tab_slide) },
        Row { id: "header.reorder", gtk: "workspace_header_drag.rs:217,40 (120 ms)", trigger: "drag a header item while editing the header", want: want(timed(120.0, EASE_OUT_CUBIC), T::Position),
            ctk: C::Ctk("layer-ui-kit header/mounted.rs item neighbours, MotionTokens::tab_slide", tab_slide) },
        Row { id: "bubble.unfold", gtk: "workspace_bubbles.rs:14,471 (200 ms, 1 - (1 - t)^3)", trigger: "open a tool bubble", want: want(timed(200.0, EASE_OUT_CUBIC), T::Opacity),
            ctk: C::Ctk("layer-ui-kit bubble/motion.rs UNFOLD_MS", || bubble("UNFOLD_MS")) },
        Row { id: "bubble.fold", gtk: "workspace_bubbles.rs:20 (150 ms)", trigger: "close a tool bubble", want: want(timed(150.0, EASE_OUT_CUBIC), T::Opacity),
            ctk: C::Ctk("layer-ui-kit bubble/motion.rs card target, FOLD_MS", || bubble("FOLD_MS")) },
        Row { id: "bubble.fade", gtk: "workspace_bubbles.rs:13,475,1079 (140 ms smoothstep)", trigger: "a bubble fades away or returns", want: want(R::Smooth { ms: 140.0 }, T::Opacity),
            ctk: C::Ctk("layer-ui-kit bubble.rs bubble_fade_transition", || { let t = crate::components::bubble::bubble_fade_transition(false); have(tween(t.curve, t.duration), T::Opacity) }) },
        Row { id: "bubble.item_in", gtk: "workspace_bubbles.rs:15 (180 ms)", trigger: "bubble items appear", want: want(timed(180.0, EASE_OUT_CUBIC), T::Opacity),
            ctk: C::Ctk("layer-ui-kit bubble/motion.rs ITEM_IN_MS", || bubble("ITEM_IN_MS")) },
        Row { id: "bubble.item_out", gtk: "workspace_bubbles.rs:16 (120 ms)", trigger: "bubble items leave", want: want(timed(120.0, EASE_OUT_CUBIC), T::Opacity),
            ctk: C::Ctk("layer-ui-kit bubble/motion.rs ITEM_OUT_MS", || bubble("ITEM_OUT_MS")) },
        Row { id: "bubble.halo_in", gtk: "workspace_bubbles.rs:17 (160 ms)", trigger: "bubble halo appears", want: want(timed(160.0, EASE_OUT_CUBIC), T::Opacity),
            ctk: C::Ctk("layer-ui-kit bubble/motion.rs HALO_IN_MS", || bubble("HALO_IN_MS")) },
        Row { id: "bubble.halo_out", gtk: "workspace_bubbles.rs:18 (120 ms)", trigger: "bubble halo leaves", want: want(timed(120.0, EASE_OUT_CUBIC), T::Opacity),
            ctk: C::Ctk("layer-ui-kit bubble/motion.rs HALO_OUT_MS", || bubble("HALO_OUT_MS")) },
        Row { id: "bubble.bead", gtk: "workspace_bubbles.rs:19 (220 ms)", trigger: "bubble bead moves", want: want(timed(220.0, EASE_OUT_CUBIC), T::Opacity),
            ctk: C::Ctk("layer-ui-kit bubble/motion.rs BEAD_TWEEN_MS", || bubble("BEAD_TWEEN_MS")) },
        Row { id: "bubble.face_in", gtk: "workspace_bubbles.rs:21 (180 ms)", trigger: "bubble face fades in", want: want(timed(180.0, EASE_OUT_CUBIC), T::Opacity),
            ctk: C::Ctk("layer-ui-kit bubble/motion.rs FACE_IN_MS", || bubble("FACE_IN_MS")) },
        Row { id: "launch.reveal", gtk: "launch.rs:93 (Revealer Crossfade LAUNCH_REVEAL_MS 500 ms, gtkrevealer.c:261 ease-out cubic)", trigger: "the first canvas frame is ready",
            want: want(timed(500.0, EASE_OUT_CUBIC), T::Opacity), ctk: C::Ctk("layer-ui-kit launch.rs frame, motion.ease_out", launch_reveal) },
        Row { id: "launch.caption", gtk: "launch.rs:42-43 (Revealer Crossfade 150 ms)", trigger: "the launch caption appears after LAUNCH_CAPTION_DELAY_MS",
            want: want(timed(150.0, EASE_OUT_CUBIC), T::Opacity),
            ctk: C::Deliberate("owner 12-06: the thin launch progress bar replaces GTK's shader caption", || have(Ctk::Tween(CAPY_METRICS.motion.ease_out, 0.0), T::Opacity)) },
        Row { id: "proof.mode", gtk: "files/proof.rs:446-450 (Stack SlideLeftRight, 200 ms)", trigger: "switch the Proof mode", want: STACK_SLIDE,
            ctk: C::Ctk("ctk PageStack StackTransition::Slide in panels/proof.rs (panel_ctx sliding_pages)", stack_slide) },
        Row { id: "progress.spinner", gtk: "files/proof.rs:504 (GtkSpinner, _spinner.scss:12 spin 1s linear infinite)", trigger: "Proof is working",
            want: want(R::Loop { ms: 1000.0 }, T::Position), ctk: C::Ctk("layer-ui-kit progress PULSE_PERIOD_NS", pulse) },
        Row { id: "scroll.kinetic", gtk: "gtkscrolledwindow.c:182 (DECELERATION_FRICTION 4)", trigger: "fling a list", want: want(R::Decay { per_second: 4.0 }, T::Position),
            ctk: C::Deliberate("owner 12-22: Android OverScroller fling spline, 555 ms at 1000 pt/s", kinetic) },
        Row { id: "scroll.overshoot", gtk: "gtkscrolledwindow.c:181,183, gtkkineticscrolling.c:44-52 (critically damped, k = 20^2 / 4)", trigger: "fling or drag past a list end",
            want: with(want(adw(1.0, 1.0, 100.0), T::Position), Pivot::None, true, Reduced::Snap), ctk: C::Deliberate(OWNER_SPRINGS, || super::Have { overshoot: true, ..overshoot() }) },
        Row { id: "scrollbar.slider", gtk: "_scrolling.scss:4,8,18 (all 200 ms linear: slider grows on hover)", trigger: "hover a scrollbar", want: want(timed(200.0, LINEAR), T::Size),
            ctk: C::Ctk("layer-ui-kit theme SCROLLBAR_SLIDER", scrollbar_slider) },
        Row { id: "scrollbar.fade", gtk: "gtkscrolledwindow.c:192-193,3801,3830 (overlay indicator fades out 2 s after the last scroll over 1 s ease-out cubic)", trigger: "stop scrolling a list",
            want: want(timed(1000.0, EASE_OUT_CUBIC), T::Opacity), ctk: C::Ctk("layer-ui-kit theme SCROLLBAR_FADE after ctk SCROLLBAR_FADE_DELAY_NS", scrollbar_fade) },
        Row { id: "button.background", gtk: "_common.scss:6 $button_transition (background 200 ms ease-out-quad); _buttons.scss:476, _checks.scss:22, _scale.scss:2,13", trigger: "hover or press a button, check or slider",
            want: BUTTON, ctk: C::Ctk("ctk MotionTokens::control_state", control_state) },
        Row { id: "focus.ring", gtk: "_common.scss:3 $focus_transition (outline 200 ms ease-out-quad); _drawing.scss:16", trigger: "keyboard focus moves", want: want(timed(200.0, EASE_OUT_QUAD), T::Outline),
            ctk: C::Ctk("ctk PaintCtx::transition_fill ring with control_state", || super::Have { travel: T::Outline, ..control_state() }) },
        Row { id: "row.background", gtk: "_lists.scss:1 $row_transition (background-color 200 ms ease-out-quad)", trigger: "hover or press a list row", want: BUTTON,
            ctk: C::Ctk("ctk MotionTokens::control_state", control_state) },
        Row { id: "toggle.group", gtk: "_toggle-group.scss:5,142 ($toggle_transition colour, background and shadow 200 ms ease-out-quad; separator opacity 200 ms)", trigger: "choose a segment",
            want: BUTTON, ctk: C::Ctk("ctk MotionTokens::control_state", control_state) },
        Row { id: "expander.arrow", gtk: "_lists.scss:386-392 (AdwExpanderRow arrow rotates over 200 ms ease-out-quad)", trigger: "open or close an expander row",
            want: want(timed(200.0, EASE_OUT_QUAD), T::Position), ctk: C::Ctk("layer-ui-kit form.rs FormControl::Expander, MotionTokens::rotation", expander_arrow) },
        Row { id: "switch.slider", gtk: "gtkswitch.c:186,202,209 (100 ms ease-out cubic)", trigger: "toggle a switch", want: want(timed(100.0, EASE_OUT_CUBIC), T::Position),
            ctk: C::Ctk("ctk MotionTokens::toggle", toggle) },
        Row { id: "app.tile_state", gtk: "style.css:184 (dock tabs, tiles, toolbar buttons: opacity and outline on libadwaita's 200 ms ease-out-quad)", trigger: "hover or select a tile or tab",
            want: BUTTON, ctk: C::Ctk("ctk MotionTokens::control_state", control_state) },
        Row { id: "app.tool_preview", gtk: "style.css:306 (background-color 200 ms ease-out)", trigger: "hover a tool preview choice", want: want(timed(200.0, CSS_EASE_OUT), T::Color),
            ctk: C::Ctk("layer-ui-kit controls.rs paint_brush_preview_row, MotionTokens::tint", tint) },
        Row { id: "app.zen_fade", gtk: "style.css:367 (opacity 180 ms ease-out)", trigger: "enter or leave zen mode", want: want(timed(180.0, CSS_EASE_OUT), T::Opacity),
            ctk: C::Ctk("layer-ui-app scene.rs zen fade, ZEN_FADE_DURATION_NS", zen_fade) },
        Row { id: "app.document_tab", gtk: "style.css:433 (background-color 150 ms ease-in-out)", trigger: "hover a document tab", want: want(timed(150.0, CSS_EASE_IN_OUT), T::Color),
            ctk: C::Ctk("layer-ui-kit CapyTabBar::Document, MotionTokens::tab_state", tab_state) },
        Row { id: "app.picker_none", gtk: "style.css:514 (picker dialog entries and buttons: transition none)", trigger: "hover in the tool picker",
            want: want(timed(0.0, LINEAR), T::Color), ctk: C::CtkOnly("ctk controls keep their 100 ms state fade; GTK has none here") },
        Row { id: "backdrop", gtk: "_header-bar.scss:43,49, _sidebars.scss:7,50, _toolbars.scss:127-302, _window.scss:27 ($backdrop_transition 200 ms ease-out)", trigger: "the window loses or gains focus",
            want: want(timed(200.0, CSS_EASE_OUT), T::Color), ctk: C::Ctk("layer-ui-kit CapyTheme::backdrop_amount, MotionTokens::tint", tint) },
        Row { id: "popover.open", gtk: "gtkpopover.c (no show or hide transition in GTK 4)", trigger: "open a menu or popover", want: want(timed(0.0, LINEAR), T::Opacity),
            ctk: C::CtkOnly("popups fade and scale in over 150 ms (MotionTokens::popup); GTK 4 popovers appear at once") },
        Row { id: "popover.menubar_switch", gtk: "gtkpopovermenubar.c (one popover per menu, swapped at once)", trigger: "hover from one menu bar menu to the next", want: want(timed(0.0, LINEAR), T::Position),
            ctk: C::CtkOnly("one popup surface morphs on menu_switch (1, 1, 2000), MENU-1") },
        Row { id: "menu.item", gtk: "_menus.scss:21 (transition: none)", trigger: "hover a menu item", want: want(timed(0.0, LINEAR), T::Color),
            ctk: C::Ctk("ctk DefaultTheme::menu_style / CapyTheme::menu_style (transition: None)", menu_item) },
        Row { id: "notice.toast", gtk: "none (the GTK app shows canvas notices without AdwToastOverlay or a transition)", trigger: "a canvas notice appears",
            want: want(timed(0.0, LINEAR), T::Opacity), ctk: C::CtkOnly("notices slide 4 px and fade over 150 ms (MotionTokens::toast)") },
    ]
}

