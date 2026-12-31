pub mod breadcrumb;
pub mod brush_library;
pub mod brush_slider;
pub mod bubble;
pub mod card_grid;
pub mod charts;
pub mod controls;
pub mod curve;
pub mod dock;
pub mod field;
pub mod form;
pub mod gallery;
pub mod header;
pub mod launch;
pub mod layer_row;
pub mod list_reveal;
pub mod list_row;
pub mod menu;
pub mod number_row;
pub mod panel_configuration;
mod panel_drawings;
pub mod panel_layout;
pub mod phone_sheet;
pub mod progress;
mod quick_menu_picture;
pub mod reading_popover;
pub mod row_drag;
pub mod set_list;
pub mod settings_bar_popover;
pub mod surface;
pub mod swipe;
pub mod tooltip;

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ElementKind {
    TextRun, Slider, Toggle, Segmented, MenuButton, Icon, ListRow, Button, CustomDrawing, Separator,
}

#[cfg(test)]
pub(crate) struct PaintComp<B, T, F>(Option<F>, std::marker::PhantomData<fn(&B, T)>);

#[cfg(test)]
impl<B, T, F> PaintComp<B, T, F> {
    pub(crate) fn new(f: F) -> Self { Self(Some(f), std::marker::PhantomData) }
}

#[cfg(test)]
impl<B: 'static, T, F: FnOnce(&mut ctk::PaintCtx<'_, T, u8>, &B)> ctk::Component for PaintComp<B, T, F> {
    type Key = u8;
    type BuildCtx<'a> = B;
    type EventCtx<'a> = ();
    type Target = T;
    type Msg = ();
    fn key(&self) -> u8 { 0 }

    fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, ctx: &mut ctk::PaintCtx<'_, T, u8>) {
        if let Some(f) = self.0.take() { f(ctx, inputs.current_frame()); }
    }
}

#[cfg(test)]
pub(crate) fn paint_scene<B: 'static, T: Clone + PartialEq + std::hash::Hash>(
    ctx: &B,
    size: [f32; 2],
    f: impl FnOnce(&mut ctk::PaintCtx<'_, T, u8>, &B),
) -> ctk::SceneAssembly<T, u8> {
    let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    comps.push(PaintComp::new(f));
    let mut asm = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), size, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
    let mut splice = asm.splice_target();
    comps.build_scene(ctx, size, 1.0, &mut splice);
    asm
}

#[cfg(test)]
pub(crate) fn fitted_text_width(cmds: &[ctk_scene::DrawCmd], text: &str) -> f32 {
    let run = cmds.iter().find_map(|cmd| match cmd { ctk_scene::DrawCmd::TextRun(run) if *run.text == *text => Some(run), _ => None }).unwrap();
    let style = ctk_scene::TextStyle::new(run.font_size).with_weight(run.font_weight).with_tabular_nums(run.tabular_nums);
    let drawn = ctk::with_shared_measurer(|measurer| measurer.measure(ctk_scene::TextMeasureRequest::new(text, style))).width;
    assert!(drawn <= run.rect.width, "{text:?} is {drawn} wide in {}", run.rect.width);
    run.rect.width
}

#[cfg(test)]
pub(crate) fn capture<R>(size: [f32; 2], f: impl FnOnce(&mut ctk::PaintCtx<'_, (), u8>) -> R) -> (R, Vec<ctk_scene::DrawCmd>) {
    let mut out = None;
    let asm = paint_scene(&(), size, |ctx, ()| { out = Some(f(ctx)); });
    (out.unwrap(), asm.list.commands)
}
