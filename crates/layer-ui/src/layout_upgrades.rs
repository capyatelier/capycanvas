use super::*;
use crate::{CommandId, HeaderItem, HeaderZone, ToolSlotId};

pub struct LayoutOrigin<'a> {
    pub preset: WorkspacePreset,
    pub platform: crate::Platform,
    pub included: Option<&'a DockLayout>,
}

type Upgrade = fn(&mut DockLayout, &LayoutOrigin) -> Result<(), String>;
const UPGRADES: &[Upgrade] = &[gallery_button, sketch_fill_button, paint_one_finger_drag, paint_brush_controls, text_tool, balloon_tool_slot];
pub(super) const CURRENT: u32 = UPGRADES.len() as u32;
pub(super) fn none(upgrades: &u32) -> bool {
    *upgrades == 0
}

impl DockLayout {
    pub fn upgrade(&mut self, origin: &LayoutOrigin) {
        self.resolve_settings_defaults(origin.preset);
        for step in UPGRADES.iter().skip(self.upgrades as usize) {
            let mut next = self.clone();
            if step(&mut next, origin).and_then(|()| next.validate()).is_ok() {
                *self = next;
            }
        }
        self.upgrades = self.upgrades.max(CURRENT);
    }
}

impl LayoutOrigin<'_> {
    fn predates(&self, layout: &DockLayout, has: impl Fn(&DockLayout) -> bool) -> bool {
        self.included.is_some_and(|starting| !has(starting)) && !has(layout)
    }
}

const fn command(command: CommandId) -> ToolbarControl {
    ToolbarControl::Command { command }
}

fn gallery_button(layout: &mut DockLayout, origin: &LayoutOrigin) -> Result<(), String> {
    let gallery = command(CommandId::Gallery);
    if std::mem::replace(&mut layout.gallery_placed, true) || layout.has_tool(gallery) {
        return Ok(());
    }
    if origin.preset == WorkspacePreset::Painter {
        let left = &layout.header.zones[HeaderZone::Left.index()];
        let position = |item| left.iter().position(|entry| entry.item == item);
        let after_capy = position(HeaderItem::Capy).map(|index| index + 1).filter(|index| *index < left.len());
        let before = left.get(position(HeaderItem::Menu).or(after_capy).unwrap_or(0)).map(|entry| entry.id);
        return layout.header.add(HeaderZone::Left, before, &[HeaderItem::Tool { control: gallery }]);
    }
    let Ok(commands) = layout.panel(Panel::Commands) else { return Ok(()) };
    let tile = |control| commands.tiles().iter().find(|tile| tile.control == control).map(|tile| tile.id);
    let first = commands.tiles().first().map(|tile| tile.id);
    let new = tile(command(CommandId::NewDocument));
    let paint = origin.preset == WorkspacePreset::Illustrator;
    let drag = tile(command(CommandId::OneFingerDrag)).filter(|_| paint);
    let tools = if paint && drag.is_none() && new.is_some() { &[gallery, ToolbarControl::Divider][..] } else { &[gallery] };
    layout.insert_tools(Panel::Commands, drag.or(new).or(first), tools)
}

fn sketch_fill_button(layout: &mut DockLayout, origin: &LayoutOrigin) -> Result<(), String> {
    let fill = ToolbarControl::ToolSlot { slot: ToolSlotId::Fill };
    if origin.preset != WorkspacePreset::Painter || !origin.predates(layout, |layout| layout.header.has_tool(fill)) {
        return Ok(());
    }
    let eraser = HeaderItem::Tool { control: command(CommandId::Eraser) };
    for zone in HeaderZone::ALL {
        let entries = &layout.header.zones[zone.index()];
        if let Some(index) = entries.iter().position(|entry| entry.item == eraser) {
            let before = entries.get(index + 1).map(|entry| entry.id);
            return layout.header.add(zone, before, &[HeaderItem::Tool { control: fill }]);
        }
    }
    Ok(())
}

fn paint_one_finger_drag(layout: &mut DockLayout, origin: &LayoutOrigin) -> Result<(), String> {
    let drag = command(CommandId::OneFingerDrag);
    if origin.preset != WorkspacePreset::Illustrator
        || !CommandId::OneFingerDrag.available_on(origin.platform)
        || !origin.predates(layout, |layout| layout.has_tool(drag))
    {
        return Ok(());
    }
    let Ok(commands) = layout.panel(Panel::Commands) else { return Ok(()) };
    let tiles = commands.tiles();
    let Some(new) = tiles.iter().position(|tile| tile.control == command(CommandId::NewDocument)) else { return Ok(()) };
    let divider = tiles[..new].last().filter(|tile| tile.control == ToolbarControl::Divider).map(|tile| tile.id);
    let tools = if divider.is_some() { &[drag][..] } else { &[drag, ToolbarControl::Divider] };
    layout.insert_tools(Panel::Commands, divider.or(Some(tiles[new].id)), tools)
}

fn paint_brush_controls(layout: &mut DockLayout, origin: &LayoutOrigin) -> Result<(), String> {
    let one_column = layout.bands.iter().any(|band| {
        matches!(band.edge, Edge::Left | Edge::Right)
            && band.extent <= TILE_SIZE + WORKSPACE_SPACING
            && matches!(&band.root, DockNode::Tabs { panels, .. } if panels == &[Panel::Toolbar])
    });
    if origin.preset != WorkspacePreset::Illustrator || origin.platform.touch_primary() || !one_column {
        return Ok(());
    }
    let sliders = |panel: &PanelConfig| {
        panel.tiles().iter().map(|tile| tile.control).eq([ToolbarControl::BrushSizeSlider, ToolbarControl::BrushStrengthSlider])
    };
    let starting = origin.preset.layout(origin.platform);
    let Some(id) = starting.panels.iter().find(|panel| sliders(panel)).map(|panel| panel.id) else { return Ok(()) };
    if layout.panel_group(id).is_some() || !layout.panel(id).is_ok_and(sliders) {
        return Ok(());
    }
    layout.set_panel_visible(id, true)?;
    WorkspacePreset::stack_paint_sliders(layout, id)
}

fn text_tool(layout: &mut DockLayout, origin: &LayoutOrigin) -> Result<(), String> {
    let text = command(CommandId::Text);
    let after = ToolbarControl::ToolSlot {
        slot: match origin.preset {
            WorkspacePreset::Illustrator => ToolSlotId::Figure,
            WorkspacePreset::Photographer => ToolSlotId::PhotoFill,
            WorkspacePreset::Painter => return Ok(()),
        },
    };
    if layout.has_tool(text) {
        return Ok(());
    }
    let Ok(tools) = layout.panel(Panel::Toolbar) else { return Ok(()) };
    let Some(at) = tools.tiles().iter().position(|tile| tile.control == after) else { return Ok(()) };
    let before = tools.tiles().get(at + 1).map(|tile| tile.id);
    layout.insert_tools(Panel::Toolbar, before, &[text])
}

fn balloon_tool_slot(layout: &mut DockLayout, _origin: &LayoutOrigin) -> Result<(), String> {
    let slot = ToolbarControl::ToolSlot { slot: ToolSlotId::Text };
    if layout.has_tool(slot) {
        return Ok(());
    }
    let text = command(CommandId::Text);
    let Ok(tools) = layout.panel_mut(Panel::Toolbar) else { return Ok(()) };
    if let Ok(tiles) = tools.tiles_mut()
        && let Some(tile) = tiles.iter_mut().find(|tile| tile.control == text)
    {
        tile.control = slot;
    }
    Ok(())
}
