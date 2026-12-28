#[cfg(test)]
mod cases {
use std::sync::Arc;

use ctk::PointerPhase;
use ctk_scene::{DrawCmd, Rect, SceneTransaction, TransformId};
use layer_core::{DefaultBrushPreset, EffectValue};
use layer_ui::parameter_pad::ParameterDialGeometry;
use layer_ui::proof_panel::ProofAction;
use layer_ui::{
    BrushSettingsAction, BrushSettingsSection, CommandId, CustomizationAction, DockTarget,
    EffectAction, LayerGesture, NumericControl, NumericKind, NumericOperation, Panel,
    PanelControl, Platform, PreferenceId, ProofMode, SettingsPage, TonalAction,
    ToolbarNumericBinding, UiAction, UiSnapshot, WorkspacePreset,
};
use layer_ui_kit::components::form::FormTarget;
use layer_ui_kit::components::header::phone::PhonePart;

use crate::brush_settings::BrushItem;
use crate::dialogs::DialogItem;
use crate::panels::PanelPart;
use crate::workspace::WorkspacePart;
use crate::zoom::CameraField;
use crate::{SliderId, TargetQuery, WorkspaceHost};

use super::super::lock_font_epoch;
use super::super::stale_controls::ReproHarness;

fn world_tx(scene: &SceneTransaction, mut id: TransformId) -> [f32; 2] {
    let mut sum = [0.0f32; 2];
    while id != TransformId::ROOT {
        let Some(n) = scene.transforms.get(id) else { break };
        sum[0] += n.translation[0];
        sum[1] += n.translation[1];
        id = n.parent.unwrap_or(TransformId::ROOT);
    }
    sum
}

fn texts_in(scene: &SceneTransaction, area: Rect) -> Vec<String> {
    scene.display_list.commands.iter().filter_map(|cmd| match cmd {
        DrawCmd::TextRun(run) => {
            let t = world_tx(scene, run.transform);
            (!run.rect.translate(t[0], t[1]).intersect(area).is_empty()).then(|| run.text.to_string())
        }
        _ => None,
    }).collect()
}

fn fill_x_in(scene: &SceneTransaction, area: Rect) -> Option<f32> {
    scene.display_list.commands.iter().filter_map(|cmd| match cmd {
        DrawCmd::QuadSdf { rect, transform, clip: Some(_), .. } if *transform != TransformId::ROOT && rect.width > 8.0 => {
            let t = world_tx(scene, *transform);
            let wr = rect.translate(t[0], t[1]);
            (!wr.intersect(area.expand(6.0)).is_empty()).then_some(wr.max_x() - area.x)
        }
        _ => None,
    }).next_back()
}

fn phone_thumb_y(scene: &SceneTransaction, index: usize) -> Option<f32> {
    let mut rails: Vec<_> = scene.display_list.commands.iter().filter_map(|cmd| match cmd {
        DrawCmd::GlassRail { rect, thumb_transform, .. } => {
            let dy = scene.transforms.get(*thumb_transform).map_or(0.0, |n| n.translation[1]);
            Some((rect.y, dy))
        }
        _ => None,
    }).collect();
    rails.sort_by(|a, b| a.0.total_cmp(&b.0));
    rails.get(index).map(|(_, dy)| *dy)
}

fn phone_a11y_value(host: &WorkspaceHost, index: usize) -> Option<String> {
    let author = format!("phone-slider-{index}");
    host.build_accessibility_tree().nodes.into_iter()
        .find_map(|(_, n)| (n.author_id() == Some(author.as_str())).then(|| n.value().map(str::to_owned)).flatten())
}

fn fmt_variants(numeric: &NumericControl, value: f32) -> Vec<String> {
    let full = numeric.resolve(f64::from(value), NumericOperation::Format).unwrap().text;
    vec![full, numeric.compact_text(f64::from(value)), numeric.compact_value(f64::from(value))]
}

fn find_panel_slider(host: &WorkspaceHost, panel: Panel, id: &SliderId) -> Option<(Rect, Rect)> {
    let l = host.latest_layout();
    l.hits.iter().filter_map(|(r, h)| match l.parts.panel(*h)? {
        (p, PanelPart::Slider { id: sid, track_offset, .. }) if p == panel && sid == *id => Some((*r, track_offset.translate(r.x, r.y))),
        _ => None,
    }).last()
}

fn find_panel_readout(host: &WorkspaceHost, panel: Panel, id: &SliderId) -> Option<(Rect, NumericControl, f32)> {
    let l = host.latest_layout();
    l.hits.iter().filter_map(|(r, h)| match l.parts.panel(*h)? {
        (p, PanelPart::NumericReadout { id: sid, numeric, value, .. }) if p == panel && sid == *id => Some((*r, numeric, value)),
        _ => None,
    }).last()
}

fn find_form(host: &WorkspaceHost, item: DialogItem, target: FormTarget) -> Option<Rect> {
    let l = host.latest_layout();
    l.hits.iter().find_map(|(r, h)| l.parts.form_part(*h).filter(|p| p.item == item && p.target == target).map(|_| *r))
}

fn find_ws(host: &WorkspaceHost, part: WorkspacePart) -> Option<Rect> {
    let l = host.latest_layout();
    l.hits.iter().find_map(|(r, h)| (l.parts.workspace(*h) == Some(part)).then_some(*r))
}

#[derive(Clone, Copy)]
enum Drag {
    Mouse([f32; 2], [f32; 2], [f32; 2]),
    Touch(u64, [f32; 2], [f32; 2], [f32; 2]),
    TouchTap(u64, [f32; 2]),
}

#[derive(Clone, Copy)]
enum Visual { None, PhoneRail(usize), Fill(Rect) }

struct Located { drag: Drag, text_area: Rect, phone_a11y: Option<usize>, visual: Visual }

#[derive(Clone, Copy)]
enum Setup {
    Illus, Phone, Zoom, Brush, BrushPenPop, BrushPenSec, TsPenPop, Tonal,
    SettingsBar, LayersPop, Sizes, Config(Panel), PropsEffect, PropsPaper, Gradient, Proof, Prefs,
}

fn horiz(tr: Rect, a: f32, b: f32) -> Drag {
    let y = tr.y + tr.height * 0.5;
    Drag::Mouse([tr.x + tr.width * a, y], [tr.x + tr.width * ((a + b) * 0.5), y], [tr.x + tr.width * b, y])
}

fn scrub(r: Rect, dy: f32) -> Drag {
    let c = [r.x + r.width * 0.5, r.y + r.height * 0.5];
    Drag::Mouse(c, [c[0], c[1] + dy * 0.5], [c[0], c[1] + dy])
}

fn click_center(h: &mut ReproHarness, r: Rect) {
    let c = [r.x + r.width * 0.5, r.y + r.height * 0.5];
    let _ = h.send_mouse(PointerPhase::Down, c, 2);
    let _ = h.send_mouse(PointerPhase::Up, c, 10);
}

fn make_harness(kind: Setup) -> ReproHarness {
    let mut h = match kind {
        Setup::Phone => ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator),
        Setup::Zoom | Setup::Brush | Setup::BrushPenPop | Setup::BrushPenSec | Setup::Prefs =>
            ReproHarness::new(Platform::Gtk, [1440.0, 900.0], WorkspacePreset::Illustrator),
        Setup::SettingsBar => ReproHarness::new(Platform::Gtk, [1440.0, 900.0], WorkspacePreset::Painter),
        Setup::Proof => ReproHarness::new_float(Platform::Gtk, [1600.0, 1000.0], WorkspacePreset::Illustrator),
        _ => ReproHarness::new(Platform::Gtk, [1600.0, 1000.0], WorkspacePreset::Illustrator),
    };
    h.acked_seq = Some(0);
    match kind {
        Setup::Illus => {}
        Setup::Phone => h.dispatch_and_publish(UiAction::SetToolSetting { id: "size".into(), value: 20.0 }),
        Setup::Zoom => { let _ = h.build(); let op = h.host.target_rect(TargetQuery::CanvasViewInfo).unwrap(); click_center(&mut h, op); h.pending.clear(); }
        Setup::Brush | Setup::BrushPenPop | Setup::BrushPenSec => {
            h.dispatch_and_publish(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 });
            h.dispatch_and_publish(UiAction::Invoke { command: CommandId::EditBrush });
            if matches!(kind, Setup::BrushPenPop) {
                let _ = h.build();
                let r = find_form(&h.host, DialogItem::Brush(BrushItem::Setting("size")), FormTarget::Pen).unwrap();
                click_center(&mut h, r);
                let _ = h.apply_pending_up_to(None);
            } else if matches!(kind, Setup::BrushPenSec) {
                h.dispatch_and_publish(UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Pen } });
                if let Some(input) = h.snap.brush_settings.as_deref().and_then(|v| v.pen.active.first().filter(|i| !i.expanded).map(|i| i.input)) {
                    h.dispatch_and_publish(UiAction::BrushSettings { action: BrushSettingsAction::TogglePenInput { input } });
                }
            }
        }
        Setup::TsPenPop => {
            let _ = h.build();
            let key = ctk::hash_key(("tool-setting-inputs", SliderId::ToolSetting("size")));
            let r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                matches!(h.host.latest_layout().parts.panel(*hit), Some((Panel::ToolSettings, PanelPart::LocalButton { key: k })) if k == key).then_some(*r)
            }).unwrap();
            click_center(&mut h, r);
            h.pending.clear();
        }
        Setup::Tonal => {
            h.dispatch_and_publish(UiAction::Invoke { command: CommandId::TonalSelect });
            h.dispatch_and_publish(UiAction::Tonal { action: TonalAction::Preset { index: 7 } });
        }
        Setup::SettingsBar => if !h.snap.layout.workspace.layout.tool_settings_bar {
            h.dispatch_and_publish(UiAction::Invoke { command: CommandId::ShowToolSettingsBar });
        },
        Setup::LayersPop => {
            let _ = h.build();
            let layer = h.snap.document.layer_tools.editing_layer.as_ref().unwrap().id;
            let mount = h.host.latest_layout().hits.iter().find_map(|(_, hit)| {
                (h.host.latest_layout().parts.panel(*hit).map(|(p, _)| p) == Some(Panel::Layers)).then_some(hit.mount)
            }).unwrap();
            h.dispatch_and_publish(UiAction::LayerGesture {
                document_epoch: h.snap.document.document_file.epoch, document_revision: None, surface: ctk::hash_key(mount), gesture: LayerGesture::Opacity(layer),
            });
        }
        Setup::Sizes => {
            h.dispatch_and_publish(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::Sizes, visible: true } });
            if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::Sizes) {
                h.dispatch_and_publish(UiAction::SelectPanelTab { group, panel: Panel::Sizes });
            }
            h.dispatch_and_publish(UiAction::Customize { action: CustomizationAction::SetControlVisible { panel: Panel::Sizes, control: PanelControl::BrushSize, visible: true } });
        }
        Setup::Config(panel) => h.dispatch_and_publish(UiAction::Customize { action: CustomizationAction::ShowAllControls { panel } }),
        Setup::PropsEffect | Setup::PropsPaper => {
            if matches!(kind, Setup::PropsEffect) {
                h.dispatch_and_publish(UiAction::Effect { action: EffectAction::Insert { effect: "gaussian_blur".into() } });
            } else {
                let paper = h.snap.document.layers.iter().find(|l| l.label == "Paper").unwrap().id;
                h.dispatch_and_publish(UiAction::SelectLayer { id: paper });
            }
            h.dispatch_and_publish(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::Properties, visible: true } });
            if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::Properties) {
                h.dispatch_and_publish(UiAction::SelectPanelTab { group, panel: Panel::Properties });
            }
        }
        Setup::Gradient => {
            h.dispatch_and_publish(UiAction::Invoke { command: CommandId::Gradient });
            let _ = h.build();
            let bar = h.host.latest_layout().hits.iter().find_map(|(r, hit)| matches!(h.host.latest_layout().parts.panel(*hit), Some((Panel::ToolSettings, PanelPart::GradientBar { .. }))).then_some(*r)).unwrap();
            click_center(&mut h, bar);
            let _ = h.apply_pending_up_to(None);
        }
        Setup::Proof => {
            let group = h.session.state().workspace.layout.panel_group(Panel::Layers).unwrap();
            h.dispatch_and_publish(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::Proof, visible: true } });
            h.dispatch_and_publish(UiAction::MovePanel { panel: Panel::Proof, target: DockTarget::Tab { group, index: None }, viewport: [1600.0, 1000.0] });
            h.dispatch_and_publish(UiAction::SelectPanelTab { group, panel: Panel::Proof });
            for p in [Panel::Color, Panel::Properties, Panel::Brushes] {
                h.dispatch_and_publish(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: p, visible: false } });
            }
            h.host.set_proof_texture_ready();
            let epoch = h.snap.document.document_file.epoch;
            layer_ui::proof_panel::apply(&mut h.session, ProofAction::Mode { mode: ProofMode::Sdr, document_epoch: Some(epoch) }).unwrap();
            h.publish();
            h.settle();
        }
        Setup::Prefs => h.dispatch_and_publish(UiAction::OpenSettings { page: SettingsPage::Input }),
    }
    h
}

fn loc_form(h: &ReproHarness, item: DialogItem, via_readout: bool) -> Located {
    let sr = find_form(&h.host, item, FormTarget::Slider).unwrap();
    let rr = find_form(&h.host, item, FormTarget::Readout).unwrap_or_else(|| find_form(&h.host, item, FormTarget::Field).unwrap_or(sr));
    Located { drag: if via_readout { scrub(rr, -36.0) } else { horiz(sr, 0.25, 0.72) }, text_area: sr.union(rr).expand(16.0), phone_a11y: None, visual: if via_readout { Visual::Fill(sr) } else { Visual::None } }
}

fn loc_panel(h: &ReproHarness, panel: Panel, id: &SliderId, via_readout: bool) -> Located {
    let (hr, tr) = find_panel_slider(&h.host, panel, id).unwrap();
    let rr = find_panel_readout(&h.host, panel, id).map(|(r, ..)| r);
    Located { drag: if via_readout { scrub(rr.unwrap(), -36.0) } else { horiz(tr, 0.25, 0.72) }, text_area: rr.map_or_else(|| hr.union(tr), |r| hr.union(tr).union(r)).expand(20.0), phone_a11y: None, visual: if via_readout { Visual::Fill(tr) } else { Visual::None } }
}

fn run_drag(h: &mut ReproHarness, drag: Drag) {
    match drag {
        Drag::Mouse(a, b, c) => { let _ = h.send_mouse(PointerPhase::Down, a, 2); let _ = h.send_mouse(PointerPhase::Move, b, 16); let _ = h.send_mouse(PointerPhase::Move, c, 16); let _ = h.send_mouse(PointerPhase::Up, c, 16); }
        Drag::Touch(id, a, b, c) => { let _ = h.send_touch(id, PointerPhase::Down, a, 2); let _ = h.send_touch(id, PointerPhase::Move, b, 16); let _ = h.send_touch(id, PointerPhase::Move, c, 16); let _ = h.send_touch(id, PointerPhase::Up, c, 16); }
        Drag::TouchTap(id, p) => { let _ = h.send_touch(id, PointerPhase::Down, p, 2); let _ = h.send_touch(id, PointerPhase::Up, p, 16); }
    }
}

fn brush_val(s: &UiSnapshot, id: &str) -> Vec<String> { let st = s.brush.setting(id).unwrap(); fmt_variants(&st.numeric, st.value) }
fn first_bs_item(h: &ReproHarness, sec: bool) -> DialogItem { h.host.latest_layout().hits.iter().find_map(|(_, hit)| match h.host.latest_layout().parts.form_part(*hit)?.item { i @ DialogItem::Brush(BrushItem::PenAmount(_)) if sec => Some(i), i @ DialogItem::Brush(BrushItem::Dynamic(_)) if !sec => Some(i), _ => None }).unwrap() }
fn first_ts_dyn(h: &ReproHarness) -> SliderId { h.host.latest_layout().hits.iter().find_map(|(_, hit)| match h.host.latest_layout().parts.panel(*hit)? { (Panel::ToolSettings, PanelPart::Slider { id: id @ SliderId::ToolSetting(n), .. }) if n.contains("pressure") || n.contains("tilt") || n.contains("speed") => Some(id), _ => None }).unwrap() }

struct Case { name: &'static str, setup: Setup, locate: fn(&ReproHarness) -> Located, expected: fn(&ReproHarness) -> Vec<String> }

fn number_drags() -> &'static [Case] {
    &[
        Case { name: "phone_size", setup: Setup::Phone, locate: |h| { let r = h.phone_part_rect(PhonePart::Slider(0)).unwrap(); let s = [r.x + r.width * 0.5, r.y + r.height * 0.5]; Located { drag: Drag::Touch(10, s, [s[0], s[1] - 40.0], [s[0], s[1] - 90.0]), text_area: Rect::ZERO, phone_a11y: Some(0), visual: Visual::PhoneRail(0) } }, expected: |h| { let b = h.snap.controls.resolve_phone_slider(0).unwrap(); fmt_variants(&b.field.numeric, b.field.value) } },
        Case { name: "phone_strength", setup: Setup::Phone, locate: |h| { let r = h.phone_part_rect(PhonePart::Slider(1)).unwrap(); let s = [r.x + r.width * 0.5, r.y + r.height * 0.5]; Located { drag: Drag::Touch(11, s, [s[0], s[1] - 40.0], [s[0], s[1] - 90.0]), text_area: Rect::ZERO, phone_a11y: Some(1), visual: Visual::PhoneRail(1) } }, expected: |h| { let b = h.snap.controls.resolve_phone_slider(1).unwrap(); fmt_variants(&b.field.numeric, b.field.value) } },
        Case { name: "phone_preview", setup: Setup::Phone, locate: |h| { let tr = h.phone_part_rect(PhonePart::SliderTrack(0)).unwrap(); Located { drag: Drag::TouchTap(25, [tr.x + tr.width * 0.5, tr.y + tr.height * 0.2]), text_area: h.phone_part_rect(PhonePart::SliderPreview).unwrap_or(Rect::ZERO).expand(4.0), phone_a11y: None, visual: Visual::PhoneRail(0) } }, expected: |h| { let b = h.snap.controls.resolve_phone_slider(0).unwrap(); fmt_variants(&b.field.numeric, b.field.value) } },
        Case { name: "zoom_popover_zoom", setup: Setup::Zoom, locate: |h| { let r = find_ws(&h.host, WorkspacePart::ZoomField(CameraField::Zoom)).unwrap(); Located { drag: horiz(r, 0.3, 0.72), text_area: Rect::new(r.x, r.y - 4.0, r.width + 120.0, r.height + 8.0), phone_a11y: None, visual: Visual::None } }, expected: |h| fmt_variants(&NumericControl::zoom(h.snap.max_zoom), h.snap.camera.zoom) },
        Case { name: "zoom_popover_rotation", setup: Setup::Zoom, locate: |h| { let r = find_ws(&h.host, WorkspacePart::ZoomField(CameraField::Rotation)).unwrap(); Located { drag: horiz(r, 0.3, 0.78), text_area: Rect::new(r.x, r.y - 4.0, r.width + 120.0, r.height + 8.0), phone_a11y: None, visual: Visual::None } }, expected: |h| fmt_variants(&NumericControl::rotation(), h.snap.camera.rotation) },
        Case { name: "brush_settings_track", setup: Setup::Brush, locate: |h| loc_form(h, DialogItem::Brush(BrushItem::Setting("size")), false), expected: |h| { let r = h.snap.brush_settings.as_deref().unwrap().row("size").unwrap(); fmt_variants(&r.setting.numeric, r.setting.value) } },
        Case { name: "brush_settings_readout_scrub", setup: Setup::Brush, locate: |h| loc_form(h, DialogItem::Brush(BrushItem::Setting("size")), true), expected: |h| { let r = h.snap.brush_settings.as_deref().unwrap().row("size").unwrap(); fmt_variants(&r.setting.numeric, r.setting.value) } },
        Case { name: "brush_pen_popover_track", setup: Setup::BrushPenPop, locate: |h| loc_form(h, first_bs_item(h, false), false), expected: |h| { let d = &h.snap.brush_settings.as_deref().unwrap().row("size").unwrap().setting.details.dynamics[0]; fmt_variants(&d.setting.numeric, d.setting.value) } },
        Case { name: "brush_pen_popover_readout_scrub", setup: Setup::BrushPenPop, locate: |h| loc_form(h, first_bs_item(h, false), true), expected: |h| { let d = &h.snap.brush_settings.as_deref().unwrap().row("size").unwrap().setting.details.dynamics[0]; fmt_variants(&d.setting.numeric, d.setting.value) } },
        Case { name: "brush_pen_section_track", setup: Setup::BrushPenSec, locate: |h| loc_form(h, first_bs_item(h, true), false), expected: |h| { let b = &h.snap.brush_settings.as_deref().unwrap().pen.active[0].bindings[0]; fmt_variants(&b.amount.numeric, b.amount.value) } },
        Case { name: "brush_pen_section_readout_scrub", setup: Setup::BrushPenSec, locate: |h| loc_form(h, first_bs_item(h, true), true), expected: |h| { let b = &h.snap.brush_settings.as_deref().unwrap().pen.active[0].bindings[0]; fmt_variants(&b.amount.numeric, b.amount.value) } },
        Case { name: "tool_settings_track", setup: Setup::Illus, locate: |h| loc_panel(h, Panel::ToolSettings, &SliderId::ToolSetting("size"), false), expected: |h| brush_val(&h.snap, "size") },
        Case { name: "tool_settings_readout_scrub", setup: Setup::Illus, locate: |h| loc_panel(h, Panel::ToolSettings, &SliderId::ToolSetting("size"), true), expected: |h| brush_val(&h.snap, "size") },
        Case { name: "tool_settings_pen_popover_track", setup: Setup::TsPenPop, locate: |h| { let id = first_ts_dyn(h); loc_panel(h, Panel::ToolSettings, &id, false) }, expected: |h| { let d = &h.snap.brush.setting("size").unwrap().details.dynamics[0]; fmt_variants(&d.setting.numeric, d.setting.value) } },
        Case { name: "tool_settings_pen_popover_readout_scrub", setup: Setup::TsPenPop, locate: |h| { let id = first_ts_dyn(h); loc_panel(h, Panel::ToolSettings, &id, true) }, expected: |h| { let d = &h.snap.brush.setting("size").unwrap().details.dynamics[0]; fmt_variants(&d.setting.numeric, d.setting.value) } },
        Case { name: "tool_settings_paired_range", setup: Setup::Tonal, locate: |h| { let r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| matches!(h.host.latest_layout().parts.panel(*hit), Some((Panel::ToolSettings, PanelPart::NumericRange { .. }))).then_some(*r)).unwrap(); Located { drag: horiz(r, 0.25, 0.38), text_area: r.expand(36.0), phone_a11y: None, visual: Visual::None } }, expected: |h| { let (lo, hi) = (h.snap.brush.setting("tonal_lower").unwrap(), h.snap.brush.setting("tonal_upper").unwrap()); vec![format!("{} – {}", fmt_variants(&lo.numeric, lo.value)[0], fmt_variants(&hi.numeric, hi.value)[0])] } },
        Case { name: "settings_bar_slider", setup: Setup::SettingsBar, locate: |h| { let (r, tr) = h.host.latest_layout().hits.iter().find_map(|(r, hit)| match h.host.latest_layout().parts.panel(*hit)? { (Panel::ToolSettings, PanelPart::NumericReadout { id: SliderId::ToolSetting(_), bar_track: Some(off), .. }) => Some((*r, off.translate(r.x, r.y))), _ => None }).unwrap(); Located { drag: horiz(tr, 0.25, 0.74), text_area: r.union(tr).expand(8.0), phone_a11y: None, visual: Visual::None } }, expected: |h| { let id = h.snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap().items.iter().find_map(|i| match &i.option { layer_ui::ToolOption::Numeric(n) => Some(n.id), _ => None }).unwrap(); brush_val(&h.snap, id) } },
        Case { name: "layers_opacity_track", setup: Setup::Illus, locate: |h| loc_panel(h, Panel::Layers, &SliderId::LayerOpacity(h.snap.document.layer_tools.editing_layer.as_ref().unwrap().id), false), expected: |h| fmt_variants(&NumericControl::layer_opacity(), h.snap.document.layer_tools.editing_layer.as_ref().unwrap().opacity) },
        Case { name: "layers_opacity_readout_scrub", setup: Setup::Illus, locate: |h| loc_panel(h, Panel::Layers, &SliderId::LayerOpacity(h.snap.document.layer_tools.editing_layer.as_ref().unwrap().id), true), expected: |h| fmt_variants(&NumericControl::layer_opacity(), h.snap.document.layer_tools.editing_layer.as_ref().unwrap().opacity) },
        Case { name: "layers_opacity_popup", setup: Setup::LayersPop, locate: |h| loc_panel(h, Panel::Layers, &SliderId::LayerOpacity(h.snap.document.layer_tools.editing_layer.as_ref().unwrap().id), false), expected: |h| fmt_variants(&NumericControl::layer_opacity(), h.snap.document.layer_tools.editing_layer.as_ref().unwrap().opacity) },
        Case { name: "sizes_brush_size", setup: Setup::Sizes, locate: |h| loc_panel(h, Panel::Sizes, &SliderId::ToolSetting("size"), false), expected: |h| brush_val(&h.snap, "size") },
        Case { name: "toolbar_brush_size", setup: Setup::Illus, locate: |h| { let (hr, tr) = h.host.latest_layout().hits.iter().find_map(|(r, hit)| match h.host.latest_layout().parts.panel(*hit)? { (_, PanelPart::Slider { id: SliderId::ToolbarSize(_), track_offset, .. }) => Some((*r, track_offset.translate(r.x, r.y))), _ => None }).unwrap(); Located { drag: if tr.height > tr.width { let cx = hr.x + hr.width * 0.5; Drag::Mouse([cx, tr.max_y() - tr.height * 0.3], [cx, tr.max_y() - tr.height * 0.55], [cx, tr.max_y() - tr.height * 0.78]) } else { horiz(tr, 0.3, 0.78) }, text_area: hr.expand(36.0), phone_a11y: None, visual: Visual::None } }, expected: |h| { let b = h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap(); fmt_variants(&b.field.numeric, b.field.value) } },
        Case { name: "toolbar_brush_strength", setup: Setup::Illus, locate: |h| { let (hr, tr) = h.host.latest_layout().hits.iter().find_map(|(r, hit)| match h.host.latest_layout().parts.panel(*hit)? { (_, PanelPart::Slider { id: SliderId::ToolbarStrength(_), track_offset, .. }) => Some((*r, track_offset.translate(r.x, r.y))), _ => None }).unwrap(); Located { drag: if tr.height > tr.width { let cx = hr.x + hr.width * 0.5; Drag::Mouse([cx, tr.max_y() - tr.height * 0.3], [cx, tr.max_y() - tr.height * 0.55], [cx, tr.max_y() - tr.height * 0.78]) } else { horiz(tr, 0.3, 0.78) }, text_area: hr.expand(36.0), phone_a11y: None, visual: Visual::None } }, expected: |h| { let b = h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).unwrap(); fmt_variants(&b.field.numeric, b.field.value) } },
        Case { name: "config_brush_size", setup: Setup::Config(Panel::Brushes), locate: |h| loc_panel(h, Panel::Brushes, &SliderId::Configuration(PanelControl::BrushSize), false), expected: |h| brush_val(&h.snap, "size") },
        Case { name: "config_brush_opacity", setup: Setup::Config(Panel::Brushes), locate: |h| loc_panel(h, Panel::Brushes, &SliderId::Configuration(PanelControl::BrushOpacity), false), expected: |h| brush_val(&h.snap, "opacity") },
        Case { name: "config_layer_opacity", setup: Setup::Config(Panel::Layers), locate: |h| loc_panel(h, Panel::Layers, &SliderId::Configuration(PanelControl::LayerOpacity), false), expected: |h| fmt_variants(&NumericControl::percent(), h.snap.document.layers.iter().find(|l| l.editing).unwrap().opacity) },
        Case { name: "properties_track", setup: Setup::PropsEffect, locate: |h| loc_panel(h, Panel::Properties, &SliderId::LayerProperty { layer: h.snap.document.layer_properties.layer.unwrap(), key: "sigma".into() }, false), expected: |h| { let (_, n, v) = find_panel_readout(&h.host, Panel::Properties, &SliderId::LayerProperty { layer: h.snap.document.layer_properties.layer.unwrap(), key: "sigma".into() }).unwrap(); fmt_variants(&n, v) } },
        Case { name: "properties_readout_scrub", setup: Setup::PropsEffect, locate: |h| loc_panel(h, Panel::Properties, &SliderId::LayerProperty { layer: h.snap.document.layer_properties.layer.unwrap(), key: "sigma".into() }, true), expected: |h| { let (_, n, v) = find_panel_readout(&h.host, Panel::Properties, &SliderId::LayerProperty { layer: h.snap.document.layer_properties.layer.unwrap(), key: "sigma".into() }).unwrap(); fmt_variants(&n, v) } },
        Case { name: "properties_dial", setup: Setup::PropsPaper, locate: |h| { let r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| matches!(h.host.latest_layout().parts.panel(*hit), Some((Panel::Properties, PanelPart::NumericDial { .. }))).then_some(*r)).unwrap(); let c = [r.x + r.width * 0.5, r.y + r.height * 0.5]; let rad = r.width.min(r.height) * 0.35; Located { drag: Drag::Mouse([c[0] + rad, c[1]], [c[0], c[1] + rad], [c[0] - rad, c[1]]), text_area: r.expand(64.0), phone_a11y: None, visual: Visual::None } }, expected: |h| { let (id, n) = h.host.latest_layout().hits.iter().find_map(|(_, hit)| match h.host.latest_layout().parts.panel(*hit)? { (Panel::Properties, PanelPart::NumericDial { id, numeric, .. }) => Some((id, numeric)), _ => None }).unwrap(); let SliderId::LayerProperty { key, .. } = id else { unreachable!() }; let v = h.snap.document.layer_properties.controls.iter().find_map(|c| (c.key == key).then_some(match c.value { EffectValue::Number(v) => Some(v), _ => None }).flatten()).unwrap(); fmt_variants(&n, v) } },
        Case { name: "gradient_stop_position", setup: Setup::Gradient, locate: |h| { let r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| matches!(h.host.latest_layout().parts.panel(*hit), Some((Panel::ToolSettings, PanelPart::NumericReadout { id: SliderId::GradientPosition { .. }, .. }))).then_some(*r)).unwrap(); Located { drag: scrub(r, -36.0), text_area: r.expand(24.0), phone_a11y: None, visual: Visual::None } }, expected: |h| { let (n, v) = h.host.latest_layout().hits.iter().find_map(|(_, hit)| match h.host.latest_layout().parts.panel(*hit)? { (Panel::ToolSettings, PanelPart::NumericReadout { id: SliderId::GradientPosition { .. }, numeric, value, .. }) => Some((numeric, value)), _ => None }).unwrap(); fmt_variants(&n, v) } },
        Case { name: "proof_exposure", setup: Setup::Proof, locate: |h| loc_panel(h, Panel::Proof, &SliderId::ProofNumber { key: "exposure", document_epoch: h.snap.document.document_file.epoch }, false), expected: |h| fmt_variants(&layer_ui::proof_panel::localized_number_controls(&h.snap.settings.localization)[0].0.numeric, h.snap.sdr_rendition.exposure) },
        Case { name: "proof_highlight_color", setup: Setup::Proof, locate: |h| loc_panel(h, Panel::Proof, &SliderId::ProofNumber { key: "highlight_color", document_epoch: h.snap.document.document_file.epoch }, false), expected: |h| fmt_variants(&layer_ui::proof_panel::localized_number_controls(&h.snap.settings.localization)[1].0.numeric, h.snap.sdr_rendition.highlight_color) },
        Case { name: "proof_sdr_dial", setup: Setup::Proof, locate: |h| { let (dr, sz) = h.host.latest_layout().hits.iter().find_map(|(r, hit)| match h.host.latest_layout().parts.panel(*hit)? { (Panel::Proof, PanelPart::ProofDial { size, .. }) => Some((*r, size)), _ => None }).unwrap(); let g = ParameterDialGeometry::new(sz).unwrap(); let w = |p: [f32; 2]| [dr.x + p[0], dr.y + p[1]]; let exp = find_panel_slider(&h.host, Panel::Proof, &SliderId::ProofNumber { key: "exposure", document_epoch: h.snap.document.document_file.epoch }).unwrap().0; Located { drag: Drag::Mouse(w(g.arcs[0].point(0.5)), w(g.arcs[0].point(0.62)), w(g.arcs[0].point(0.75))), text_area: exp.expand(24.0), phone_a11y: None, visual: Visual::None } }, expected: |h| fmt_variants(&layer_ui::proof_panel::localized_number_controls(&h.snap.settings.localization)[0].0.numeric, h.snap.sdr_rendition.exposure) },
        Case { name: "preferences_prediction_horizon", setup: Setup::Prefs, locate: |h| loc_form(h, DialogItem::Preference(PreferenceId::PredictionHorizon), false), expected: |h| fmt_variants(&NumericControl { kind: NumericKind::Slider, ..NumericControl::number(0.0, 64.0, 1.0, 0).unit("ms") }, h.snap.settings.settings.prediction_ms) },
    ]
}

#[test]
fn a_finger_drag_that_is_interrupted_leaves_every_number_where_it_was_dragged() {
    let _font_lock = lock_font_epoch();
    let mut failures = Vec::new();
    for case in number_drags() {
        let mut h = make_harness(case.setup);
        let _ = h.build();
        let (Drag::Mouse(from, via, to) | Drag::Touch(_, from, via, to)) = (case.locate)(&h).drag else { continue };
        let mut send = |phase, pos| {
            let _ = h.send_touch(41, phase, pos, 16);
            let _ = h.apply_pending_up_to(None);
            let _ = h.build();
            ((case.expected)(&h), h.host.has_pointer_capture())
        };
        let (start, _) = send(PointerPhase::Cancel, from);
        let _ = send(PointerPhase::Down, from);
        let rested = send(PointerPhase::Cancel, from);
        if rested != (start.clone(), false) { failures.push(format!("{} at rest: {rested:?} want {start:?}", case.name)); }
        let _ = send(PointerPhase::Down, from);
        let _ = send(PointerPhase::Move, via);
        let mut end = to;
        let (mut dragged, _) = send(PointerPhase::Move, end);
        if dragged == start {
            end = [from[0] * 2.0 - to[0], from[1] * 2.0 - to[1]];
            dragged = send(PointerPhase::Move, end).0;
        }
        let kept = send(PointerPhase::Cancel, end);
        if dragged == start || kept != (dragged.clone(), false) {
            failures.push(format!("{} dragged: {start:?} -> {dragged:?}, interrupted {kept:?}", case.name));
        }
    }
    assert!(failures.is_empty(), "interrupted drags ({}):\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn every_number_dragging_control_holds_value_until_acknowledged() {
    let _font_lock = lock_font_epoch();
    let mut failures = Vec::new();
    for case in number_drags() {
        let mut h = make_harness(case.setup);
        let _ = h.build();
        let drag = (case.locate)(&h).drag;
        run_drag(&mut h, drag);
        let (last_seq, lag_ack) = (h.last_pending_seq(), h.lagging_ack());
        let sample = |h: &mut ReproHarness| {
            let built = h.build();
            let loc = (case.locate)(h);
            let texts = match loc.phone_a11y { Some(i) => phone_a11y_value(&h.host, i).into_iter().collect(), None => texts_in(&built.scene, loc.text_area) };
            let vis = match loc.visual { Visual::None => None, Visual::PhoneRail(i) => phone_thumb_y(&built.scene, i), Visual::Fill(a) => fill_x_in(&built.scene, a) };
            (texts, vis)
        };
        let (imm_t, imm_v) = sample(&mut h);
        h.publish_ack(lag_ack);
        let (lag_t, lag_v) = sample(&mut h);
        let acked = h.apply_pending_up_to(None);
        let (ack_t, ack_v) = sample(&mut h);
        let want = (case.expected)(&h);
        for (stage, texts, vis) in [("immediate", imm_t, imm_v), (&format!("lagging {lag_ack}<{last_seq}"), lag_t, lag_v), (&format!("acked {acked}"), ack_t, ack_v)] {
            let text_ok = texts.iter().any(|t| want.iter().any(|w| t == w || (case.name == "phone_preview" && t.contains(w))));
            let vis_ok = match (vis, ack_v) { (None, None) => true, (Some(a), Some(b)) => (a - b).abs() <= 1.5, _ => false };
            if !text_ok || !vis_ok { failures.push(format!("{} [{stage}]: texts={texts:?} want={want:?}, vis={vis:?} want={ack_v:?}", case.name)); }
        }
    }
    assert!(failures.is_empty(), "slider handoff failures ({}):\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn slider_handoff_edge_cases() {
    let _font_lock = lock_font_epoch();
    let mut failures = Vec::new();

    {
        let mut h = make_harness(Setup::Phone);
        let _ = h.build();
        let r = h.phone_part_rect(PhonePart::Slider(0)).unwrap();
        let s = [r.x + r.width * 0.5, r.y + r.height * 0.5];
        run_drag(&mut h, Drag::Touch(1, s, [s[0], s[1] - 30.0], [s[0], s[1] - 60.0]));
        let first = h.last_pending_seq();
        let _ = h.build();
        let after1 = phone_a11y_value(&h.host, 0);
        let r2 = h.phone_part_rect(PhonePart::Slider(0)).unwrap();
        let s2 = [r2.x + r2.width * 0.5, r2.y + r2.height * 0.5];
        run_drag(&mut h, Drag::Touch(2, s2, [s2[0], s2[1] - 20.0], [s2[0], s2[1] - 40.0]));
        let _ = h.apply_pending_up_to(Some(first));
        let _ = h.build();
        let mid = phone_a11y_value(&h.host, 0);
        let _ = h.apply_pending_up_to(None);
        let _ = h.build();
        let end = phone_a11y_value(&h.host, 0);
        if after1.as_deref() == Some("20 px") || mid != end { failures.push(format!("phone new_drag: after1={after1:?}, mid={mid:?}, end={end:?}")); }
        for (phase, dx, dy) in [(PointerPhase::Down, 0.0, 0.0), (PointerPhase::Move, 60.0, -6.0), (PointerPhase::Cancel, 60.0, -6.0)] {
            let _ = h.send_touch(3, phase, [s2[0] + dx, s2[1] + dy], 16);
        }
        let _ = h.apply_pending_up_to(None);
        let _ = h.build();
        if phone_a11y_value(&h.host, 0) != end { failures.push(format!("phone sideways swipe: {:?} want {end:?}", phone_a11y_value(&h.host, 0))); }
    }

    {
        let mut h = make_harness(Setup::Zoom);
        let _ = h.build();
        let r = find_ws(&h.host, WorkspacePart::ZoomField(CameraField::Zoom)).unwrap();
        let area = Rect::new(r.x, r.y - 4.0, r.width + 120.0, r.height + 8.0);
        run_drag(&mut h, horiz(r, 0.3, 0.65));
        let first = h.last_pending_seq();
        run_drag(&mut h, horiz(r, 0.65, 0.82));
        let _ = h.apply_pending_up_to(Some(first));
        let mid = texts_in(&h.build().scene, area);
        let _ = h.apply_pending_up_to(None);
        let _ = h.build();
        let want = fmt_variants(&NumericControl::zoom(h.snap.max_zoom), h.snap.camera.zoom)[0].clone();
        if !mid.iter().any(|t| t == &want) { failures.push(format!("zoom new_drag: mid={mid:?}, want={want:?}")); }
        let _ = h.send_mouse(PointerPhase::Down, [r.x + r.width * 0.5, r.y + r.height * 0.5], 2);
        let _ = h.send_mouse(PointerPhase::Move, [r.x + r.width * 0.2, r.y + r.height * 0.5], 16);
        let _ = h.send_mouse(PointerPhase::Cancel, [r.x + r.width * 0.2, r.y + r.height * 0.5], 16);
        if !texts_in(&h.build().scene, area).iter().any(|t| t == &want) { failures.push("zoom cancel failed".into()); }
        let _ = h.apply_pending_up_to(None);
        let rot = find_ws(&h.host, WorkspacePart::ZoomField(CameraField::Rotation)).unwrap();
        let rot_area = Rect::new(rot.x, rot.y - 4.0, rot.width + 120.0, rot.height + 8.0);
        run_drag(&mut h, horiz(rot, 0.5, 0.62));
        let rot_seq = h.last_pending_seq();
        h.pending.clear();
        let mut snapped = (*h.snap).clone();
        snapped.acked_action_seq = rot_seq;
        Arc::make_mut(&mut snapped.camera).rotation = 0.0;
        h.snap = Arc::new(snapped);
        h.host.update_snapshot(h.snap.clone(), h.now);
        let zero = fmt_variants(&NumericControl::rotation(), 0.0)[0].clone();
        if !texts_in(&h.build().scene, rot_area).iter().any(|t| t == &zero) { failures.push("zoom app_corrected failed".into()); }
    }

    {
        let mut h = make_harness(Setup::Brush);
        let _ = h.build();
        let loc = loc_form(&h, DialogItem::Brush(BrushItem::Setting("size")), true);
        run_drag(&mut h, loc.drag);
        let first = h.last_pending_seq();
        let rr = find_form(&h.host, DialogItem::Brush(BrushItem::Setting("size")), FormTarget::Readout).unwrap();
        run_drag(&mut h, scrub(rr, -48.0));
        let _ = h.apply_pending_up_to(Some(first));
        let mid = texts_in(&h.build().scene, loc.text_area);
        let _ = h.apply_pending_up_to(None);
        let _ = h.build();
        let row = h.snap.brush_settings.as_deref().unwrap().row("size").unwrap();
        let want = fmt_variants(&row.setting.numeric, row.setting.value)[0].clone();
        if !mid.iter().any(|t| t == &want) { failures.push(format!("brush_settings new_drag: mid={mid:?}, want={want:?}")); }
    }

    {
        let mut h = make_harness(Setup::Illus);
        h.dispatch_and_publish(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 });
        let _ = h.build();
        let loc = loc_panel(&h, Panel::ToolSettings, &SliderId::ToolSetting("size"), false);
        run_drag(&mut h, loc.drag);
        h.pending.clear();
        h.dispatch_and_publish(UiAction::SelectBrush { id: DefaultBrushPreset::Pencil as u32 });
        let sw = texts_in(&h.build().scene, loc.text_area);
        let want = brush_val(&h.snap, "size")[0].clone();
        if !sw.iter().any(|t| t == &want) { failures.push(format!("tool_settings changed_brush: got={sw:?}, want={want:?}")); }
    }

    {
        let mut h = make_harness(Setup::Proof);
        let epoch = h.snap.document.document_file.epoch;
        layer_ui::proof_panel::apply(&mut h.session, ProofAction::Number { key: "exposure".into(), value: 1.5, phase: None, document_epoch: Some(epoch) }).unwrap();
        h.publish();
        h.settle();
        let _ = h.build();
        let (dr, sz) = h.host.latest_layout().hits.iter().find_map(|(r, hit)| match h.host.latest_layout().parts.panel(*hit)? { (Panel::Proof, PanelPart::ProofDial { size, .. }) => Some((*r, size)), _ => None }).unwrap();
        let pt = ParameterDialGeometry::new(sz).unwrap().arcs[0].point(0.75);
        let wp = [dr.x + pt[0], dr.y + pt[1]];
        let _ = h.send_mouse(PointerPhase::Down, wp, 2);
        let _ = h.send_mouse(PointerPhase::Up, wp, 10);
        let _ = h.apply_pending_up_to(None);
        let _ = h.send_mouse(PointerPhase::Down, wp, 50);
        let emitted = h.send_mouse(PointerPhase::Up, wp, 10);
        assert!(emitted >= 2);
        let first_cmd = h.pending[h.pending.len() - emitted].0;
        let _ = h.apply_pending_up_to(Some(first_cmd));
        let built_mid = h.build();
        let exp = find_panel_slider(&h.host, Panel::Proof, &SliderId::ProofNumber { key: "exposure", document_epoch: epoch }).unwrap().0.expand(24.0);
        let mid = texts_in(&built_mid.scene, exp);
        let _ = h.apply_pending_up_to(None);
        let want = fmt_variants(&layer_ui::proof_panel::localized_number_controls(&h.snap.settings.localization)[0].0.numeric, h.snap.sdr_rendition.exposure)[0].clone();
        if !mid.iter().any(|t| t == &want) { failures.push(format!("proof_dial double_click: mid={mid:?}, want={want:?}")); }
    }

    assert!(failures.is_empty(), "slider handoff edge-case failures ({}):\n{}", failures.len(), failures.join("\n"));
}
}
