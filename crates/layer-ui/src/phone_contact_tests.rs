use super::*;
use crate::{Platform, ToolbarTile, WorkspacePreset};
use serde_json::{Value, json};

fn transported(request: Value) -> Value { phone_ui(&request.to_string()).unwrap() }

#[test]
fn phone_ui_roundtrips_bar_contacts_and_projects_menu_geometry() {
    let layout = WorkspacePreset::Painter.layout(Platform::Gtk);
    let tiles = layout.phone.as_ref().unwrap();
    let phone = resolve(&layout, [412.,891.], false);
    let point = center(phone.tools[0]);
    let initial = transported(json!({"kind":"bar_begin","layout":phone,"tiles":tiles,"point":point}));
    assert!(!initial.is_null());
    assert!(transported(json!({"kind":"bar_begin","layout":phone,"tiles":tiles,"point":center(phone.work_area)})).is_null());
    assert_eq!(transported(json!({"kind":"bar_valid","layout":phone,"tiles":tiles,"contact":initial})), true);
    for (drag, hold, kind) in [(false,false,"tap"),(false,true,"pending"),(true,true,"move")] {
        let mut contact = initial.clone();
        let mut direct: PhoneBarContact = serde_json::from_value(contact.clone()).unwrap();
        let mut inputs = Vec::new();
        if hold { inputs.push(json!({"kind":"arm"})); }
        let end = if drag { center(phone.tools[2]) } else { point };
        if drag { inputs.push(json!({"kind":"motion","position":end,"past_slop":true})); }
        inputs.push(json!({"kind":"finish","position":end}));
        for input in inputs {
            let expected = phone_bar_step(&phone, tiles, &mut direct, serde_json::from_value(input.clone()).unwrap());
            let step = transported(json!({"kind":"bar_step","layout":phone,"tiles":tiles,"contact":contact,"input":input}));
            assert_eq!(step["reply"], json!(expected));
            contact = step["contact"].clone();
        }
        assert_eq!(json!(direct.finish(&phone, tiles, end))["kind"], kind);
    }
    let placement = transported(json!({"kind":"menu_placement","layout":phone,"viewport":[412.,891.],"width":280.,"height":400.,"row_height":40.}));
    assert!(!placement.is_null());
    assert!(transported(json!({"kind":"menu_width","layout":phone,"minimum":200.,"natural":280.,"row_height":40.})).as_f64().unwrap() > 200.);
    let geometry = transported(json!({"kind":"menu_geometry","layout":phone,"placement":placement,"row_height":40.}));
    assert_eq!(geometry["buttons"].as_array().unwrap().len(), 6);
    assert_eq!(transported(json!({"kind":"slider_stretch_distance","layout":phone})), json!(2. * phone.tile));
}

#[test]
fn phone_ui_roundtrips_menu_press_and_back_swipe() {
    let route = PhoneMenuRoute { page: Some(crate::MenuPageId::Drawings), path: Vec::new() };
    let mut contact = json!(PhoneMenuContact::default());
    let mut step = |input| {
        let value = transported(json!({"kind":"menu_input","contact":contact,"route":route,"can_back":true,"input":input}));
        contact = value["contact"].clone(); value["reply"].clone()
    };
    let hit = json!({"kind":"row","position":[0,0]});
    step(json!({"kind":"press","hit":hit}));
    assert_eq!(step(json!({"kind":"release","hit":hit,"inside":true}))["accepted"], true);
    step(json!({"kind":"begin_swipe","time_ms":0}));
    step(json!({"kind":"swipe","delta":[40.,0.],"width":100.,"past_slop":true,"rtl":false,"time_ms":100}));
    let end = step(json!({"kind":"end_swipe","width":100.,"rtl":false,"time_ms":300}));
    assert_eq!(end["settle"]["action"]["kind"], "menu_back");
    assert_eq!(end["settle"]["action"]["route"], json!(route));
}

const VIEWPORTS: [[f32; 2]; 4] = [[412., 891.], [891., 412.], [280., 560.], [560., 280.]];

fn resolve(layout: &DockLayout, viewport: [f32; 2], swapped: bool) -> PhoneLayout {
    PhoneLayout::resolve(layout, viewport, [0.; 4], [0.; 2], [0; 2], swapped, false).unwrap()
}

fn center(bounds: Bounds) -> [f32; 2] { [bounds.x + bounds.width * 0.5, bounds.y + bounds.height * 0.5] }

fn begin(phone: &PhoneLayout, tiles: &[ToolbarTile], point: [f32; 2]) -> PhoneBarContact {
    let mut contact = PhoneBarContact::begin(phone, point, false).unwrap();
    contact.set_tools(tiles);
    contact
}

fn near(actual: f32, expected: f32) { assert!((actual - expected).abs() < 0.001, "{actual} != {expected}"); }

#[test]
fn phone_tile_contact_distinguishes_tap_quick_drag_and_hold_release() {
    for preset in WorkspacePreset::ALL {
        let layout = preset.layout(Platform::Gtk);
        let tiles = layout.phone.as_ref().unwrap();
        for viewport in VIEWPORTS {
            for swapped in [false, true] {
                let phone = resolve(&layout, viewport, swapped);
                let origin = center(phone.tools[2]);
                let mut tap = begin(&phone, tiles, origin);
                let slight = origin.map(|value| value + 1.);
                assert_eq!(tap.motion(&phone, tiles, slight, false), PhoneBarOutcome::Pending);
                assert_eq!(tap.finish(&phone, tiles, slight), PhoneBarOutcome::Tap(tiles[2].id));
                let mut quick = begin(&phone, tiles, origin);
                assert_eq!(quick.motion(&phone, tiles, center(phone.tools[4]), true), PhoneBarOutcome::WindowMove);
                let mut held = begin(&phone, tiles, origin);
                assert_eq!(held.arm(), PhoneBarOutcome::Menu(Some(tiles[2].id)));
                assert_eq!(held.lifted(), Some(2));
                assert!(!held.move_window(true));
                let lifted = held.geometry(&phone);
                assert!(lifted[2].width > phone.tools[2].width && lifted[2].height > phone.tools[2].height);
                assert!(lifted.iter().zip(phone.tools).enumerate().all(|(index, (shown, original))| index == 2 || *shown == original));
                assert_eq!(held.motion(&phone, tiles, slight, false), PhoneBarOutcome::Held);
                assert_eq!(held.finish(&phone, tiles, slight), PhoneBarOutcome::Pending);
            }
        }
    }
}

#[test]
fn phone_hold_opens_once_and_preserves_the_contact_for_reordering() {
    let layout = WorkspacePreset::Illustrator.layout(Platform::Gtk);
    let tiles = layout.phone.as_ref().unwrap();
    let phone = PhoneState { platform: Some(Platform::Gtk), movable: true, ..Default::default() }.resolve(&layout, [891.,412.]).unwrap();
    let point = center(phone.tools[0]);
    let mut held = begin(&phone, tiles, point);
    assert_eq!(held.arm(), PhoneBarOutcome::Menu(Some(tiles[0].id)));
    assert_eq!(held.motion(&phone, tiles, point, false), PhoneBarOutcome::Held);
    assert_eq!(held.finish(&phone, tiles, point), PhoneBarOutcome::Pending);
    let mut drag = begin(&phone, tiles, point);
    assert_eq!(drag.arm(), PhoneBarOutcome::Menu(Some(tiles[0].id)));
    let target = center(phone.tools[2]);
    assert_eq!(drag.motion(&phone, tiles, target, true), PhoneBarOutcome::Dragging);
    assert_eq!(drag.finish(&phone, tiles, target), PhoneBarOutcome::Move { tile: tiles[0].id, before: Some(tiles[3].id) });
    for bounds in [phone.capy, phone.settings, phone.title] {
        let mut contact = begin(&phone, tiles, center(bounds));
        assert_eq!(contact.arm(), PhoneBarOutcome::Pending);
    }
}

#[test]
fn phone_title_contacts_move_the_window_without_a_tile_and_cancel_when_not_movable() {
    let layout = WorkspacePreset::Painter.layout(Platform::Gtk);
    let tiles = layout.phone.as_ref().unwrap();
    for viewport in [[891., 412.], [560., 280.]] {
        for swapped in [false, true] {
            for hidden in [false, true] {
                let state = PhoneState { platform: Some(Platform::Gtk), swapped, hidden, movable: true, ..Default::default() };
                let phone = state.resolve(&layout, viewport).unwrap();
                let origin = center(phone.title);
                let mut tap = begin(&phone, tiles, origin);
                assert!(!tap.editable && tap.index.is_none());
                let slight = [origin[0] + 1., origin[1]];
                assert_eq!(tap.motion(&phone, tiles, slight, false), PhoneBarOutcome::Pending);
                assert_eq!(tap.finish(&phone, tiles, slight), PhoneBarOutcome::Pending);
                let mut drag = begin(&phone, tiles, origin);
                let moved = [origin[0] + 20., origin[1]];
                assert_eq!(drag.motion(&phone, tiles, moved, true), PhoneBarOutcome::WindowMove);
                let mut held = begin(&phone, tiles, origin);
                assert_eq!(held.arm(), PhoneBarOutcome::Pending);
                assert_eq!(held.lifted(), None);
                assert_eq!(held.finish(&phone, tiles, origin), PhoneBarOutcome::Pending);
                let fixed = PhoneState { movable: false, ..state }.resolve(&layout, viewport).unwrap();
                assert_eq!(fixed.bars, phone.bars);
                assert_eq!(fixed.work_area, phone.work_area);
                assert!(PhoneBarContact::begin(&fixed, origin, false).is_none());
                assert!(!drag.valid(&fixed, tiles));
                assert_eq!(drag.motion(&fixed, tiles, moved, true), PhoneBarOutcome::Cancel);
                assert_eq!(drag.finish(&fixed, tiles, moved), PhoneBarOutcome::Cancel);
            }
        }
    }
}

#[test]
fn held_phone_tile_moves_in_the_drop_band_and_cancels_outside_it() {
    let layout = WorkspacePreset::Painter.layout(Platform::Gtk);
    let tiles = layout.phone.as_ref().unwrap();
    for viewport in VIEWPORTS {
        for swapped in [false, true] {
            let phone = resolve(&layout, viewport, swapped);
            let cross = usize::from(phone.edge == Edge::Top);
            let bar = phone.bars[0];
            for inside in [false, true] {
                let mut contact = begin(&phone, tiles, center(phone.tools[0]));
                assert_eq!(contact.arm(), PhoneBarOutcome::Menu(Some(tiles[0].id)));
                let mut point = center(phone.tools[3]);
                point[cross] = if cross == 0 { bar.x } else { bar.y } - phone.tile + if inside { 1. } else { -1. };
                assert_eq!(contact.motion(&phone, tiles, point, true), PhoneBarOutcome::Dragging);
                assert_eq!(contact.finish(&phone, tiles, point), if inside {
                    PhoneBarOutcome::Move { tile: tiles[0].id, before: Some(tiles[4].id) }
                } else { PhoneBarOutcome::Cancel });
            }
            let mut cancelled = begin(&phone, tiles, center(phone.tools[0]));
            cancelled.arm();
            cancelled.motion(&phone, tiles, center(phone.tools[3]), true);
            assert_eq!(cancelled.cancel(), PhoneBarOutcome::Cancel);
            assert!(!cancelled.valid(&phone, tiles));
            assert_eq!(cancelled.finish(&phone, tiles, center(phone.tools[3])), PhoneBarOutcome::Cancel);
        }
    }
}

#[test]
fn held_phone_contacts_cancel_after_rotation_resize_or_toolbar_identity_change() {
    let layout = WorkspacePreset::Painter.layout(Platform::Gtk);
    let tiles = layout.phone.as_ref().unwrap();
    let phone = resolve(&layout, VIEWPORTS[0], false);
    let mut contact = begin(&phone, tiles, center(phone.tools[0]));
    contact.arm();
    contact.motion(&phone, tiles, center(phone.tools[3]), true);
    for viewport in [[891., 412.], [413., 891.], [412., 892.]] {
        let changed = resolve(&layout, viewport, false);
        let mut active = contact;
        assert!(!active.valid(&changed, tiles));
        assert_eq!(active.motion(&changed, tiles, center(changed.tools[3]), true), PhoneBarOutcome::Cancel);
        assert_eq!(active.finish(&changed, tiles, center(changed.tools[3])), PhoneBarOutcome::Cancel);
    }
    let mut changed = tiles.clone();
    changed.swap(0, 1);
    assert!(!contact.valid(&phone, &changed));
    assert_eq!(contact.finish(&phone, &changed, center(phone.tools[3])), PhoneBarOutcome::Cancel);
    assert!(PhoneLayout::resolve(&layout, [480., 891.], [0.; 4], [0.; 2], [0; 2], false, false).is_none());
}

#[test]
fn empty_bar_opens_toolbar_menu_while_capy_and_settings_keep_their_native_actions() {
    let mut layout = WorkspacePreset::Illustrator.layout(Platform::Gtk);
    for tile in layout.phone.clone().unwrap().into_iter().skip(3) { layout.remove_phone_tool(tile.id).unwrap(); }
    let tiles = layout.phone.as_ref().unwrap();
    for viewport in VIEWPORTS {
        for swapped in [false, true] {
            let phone = resolve(&layout, viewport, swapped);
            let mut empty = center(phone.bars[0]);
            let axis = usize::from(phone.edge != Edge::Top);
            empty[axis] = if axis == 0 { phone.bars[0].x + phone.bars[0].width } else { phone.bars[0].y + phone.bars[0].height } - 1.;
            let mut contact = begin(&phone, tiles, empty);
            assert_eq!(contact.arm(), PhoneBarOutcome::Menu(None));
            assert_eq!(contact.finish(&phone, tiles, empty), PhoneBarOutcome::Pending);
            for bounds in [phone.capy, phone.settings] {
                let origin = center(bounds);
                let mut contact = begin(&phone, tiles, origin);
                assert_eq!(contact.arm(), PhoneBarOutcome::Pending);
                assert_eq!(contact.motion(&phone, tiles, origin.map(|value| value + 2.), true), PhoneBarOutcome::Pending);
                assert_eq!(contact.geometry(&phone), phone.tools);
                assert_eq!(contact.finish(&phone, tiles, origin), PhoneBarOutcome::Pending);
            }
        }
    }
}

#[test]
fn phone_divider_hold_targets_the_existing_divider_identity() {
    let mut layout = WorkspacePreset::Painter.layout(Platform::Gtk);
    let before = layout.phone.as_ref().unwrap()[2].id;
    layout.insert_phone_tools(Some(before), &[ToolbarControl::Divider]).unwrap();
    let tiles = layout.phone.as_ref().unwrap();
    let index = tiles.iter().position(|tile| tile.control == ToolbarControl::Divider).unwrap();
    for viewport in VIEWPORTS {
        for swapped in [false, true] {
            let phone = resolve(&layout, viewport, swapped);
            let point = center(phone.tools[index]);
            let mut contact = begin(&phone, tiles, point);
            assert_eq!(contact.arm(), PhoneBarOutcome::Menu(Some(tiles[index].id)));
            assert_eq!(contact.finish(&phone, tiles, point), PhoneBarOutcome::Pending);
        }
    }
}

#[test]
fn phone_drag_preview_follows_the_bar_axis_and_the_committed_insertion_slot() {
    let mut layout = WorkspacePreset::Painter.layout(Platform::Gtk);
    let divider_before = layout.phone.as_ref().unwrap()[2].id;
    layout.insert_phone_tools(Some(divider_before), &[ToolbarControl::Divider]).unwrap();
    let tiles = layout.phone.as_ref().unwrap();
    for viewport in VIEWPORTS {
        for swapped in [false, true] {
            let phone = resolve(&layout, viewport, swapped);
            let axis = usize::from(phone.edge != Edge::Top);
            for (source, before) in [(0, Some(tiles[4].id)), (0, None), (tiles.len() - 1, Some(tiles[1].id))] {
                let mut contact = begin(&phone, tiles, center(phone.tools[source]));
                contact.arm();
                let target = before.and_then(|id| tiles.iter().position(|tile| tile.id == id));
                let mut point = center(phone.bars[0]);
                point[axis] = if let Some(target) = target {
                    if axis == 0 { phone.tools[target].x + 1. } else { phone.tools[target].y + 1. }
                } else if axis == 0 { phone.bars[0].x + phone.bars[0].width } else { phone.bars[0].y + phone.bars[0].height };
                point[1 - axis] += phone.tile * 0.25;
                assert_eq!(contact.motion(&phone, tiles, point, true), PhoneBarOutcome::Dragging);
                let geometry = contact.geometry(&phone);
                near(center(geometry[source])[axis], point[axis]);
                near(center(geometry[source])[1 - axis], center(phone.tools[source])[1 - axis]);
                point[1 - axis] -= phone.tile * 0.5;
                contact.motion(&phone, tiles, point, true);
                assert_eq!(contact.geometry(&phone), geometry, "perpendicular motion does not move the pickup or insertion feedback");
                assert_eq!(contact.finish(&phone, tiles, point), PhoneBarOutcome::Move { tile: tiles[source].id, before });
                let mut moved = layout.clone();
                moved.move_phone_tool(tiles[source].id, before).unwrap();
                let expected = resolve(&moved, viewport, swapped);
                for (index, tile) in tiles.iter().enumerate().filter(|(index, _)| *index != source) {
                    let slot = moved.phone.as_ref().unwrap().iter().position(|shown| shown.id == tile.id).unwrap();
                    let (actual, expected) = (geometry[index], expected.tools[slot]);
                    for (actual, expected) in [actual.x, actual.y, actual.width, actual.height].into_iter()
                        .zip([expected.x, expected.y, expected.width, expected.height]) { near(actual, expected); }
                }
            }
        }
    }
}
