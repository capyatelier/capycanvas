//! Real GTK input on the private Mutter display (including the tablet proxy).
use super::*;

#[test]
#[ignore = "private compositor: --native-test=native_filter_category_footer --native-storage; viewport/theme external"]
fn native_filter_category_footer() {
    let mut d = super::phone_motion::setup("art.capycanvas.FilterCategoryFooter");
    let layout = state(&d.w).workspace.layout;
    let tile = layout.phone.as_ref().unwrap().iter()
        .find(|tile| tile.control == ToolbarControl::Panel { panel: Panel::Adjustments }).unwrap();
    d.click_name(&format!("phone-tool-{}", tile.id));
    until(|| d.w.drawer.placement().is_some() && !d.w.drawer.animation_active(), "filter drawer opens");
    let column = d.named("drawer-panel-FilterTypes");
    let cancel = find_named(&column, "cancel-filter").unwrap();
    let scroll = descendant::<gtk::ScrolledWindow>(&column).unwrap();
    let viewport = scroll.child().unwrap();
    let list = viewport.downcast_ref::<gtk::Viewport>().unwrap().child().unwrap();
    let last = list.last_child().unwrap();
    let initial_clip = scroll.compute_bounds(&column).unwrap();
    let initial_footer = cancel.compute_bounds(&column).unwrap();
    assert!(initial_clip.y() + initial_clip.height() + 1. <= initial_footer.y(), "Cancel starts below the unscrolled category viewport");
    super::phone::capture(&mut d, "filter-category-footer-initial");
    super::histogram::scroll_to(&last);
    let bounds = |widget: &gtk::Widget| widget.compute_bounds(&column).unwrap();
    let row = bounds(&last);
    let footer = bounds(&cancel);
    let clip = bounds(scroll.upcast_ref());
    assert!(row.y() >= clip.y() - 1. && row.y() + row.height() <= clip.y() + clip.height() + 1., "the last category scrolls fully into view");
    assert!(clip.y() + clip.height() + 1. <= footer.y(), "Cancel has its own row below the category viewport");
    assert!(row.y() + row.height() + 1. <= footer.y(), "Cancel never covers the last category");
    super::phone::capture(&mut d, "filter-category-footer");
    d.click(&cancel);
    d.finish();
}

#[test]
#[ignore = "private compositor: --native-test=native_tool_list_alignment --native-storage; phone or desktop viewport/theme external"]
fn native_tool_list_alignment() {
    let mut d = super::phone_motion::setup("art.capycanvas.ToolListAlignment");
    let phone = d.w.surface.width().min(d.w.surface.height()) < 480;
    for (preset, control, tag, desktop) in [
        (WorkspacePreset::Painter, ToolbarControl::Command { command: CommandId::Select }, "sketch-select", true),
        (WorkspacePreset::Illustrator, ToolbarControl::Command { command: CommandId::Select }, "paint-select", false),
        (WorkspacePreset::Photographer, ToolbarControl::Command { command: CommandId::Select }, "photo-select", false),
        (WorkspacePreset::Photographer, ToolbarControl::ToolSlot { slot: ToolSlotId::Healing }, "photo-healing", true),
    ] {
        if !phone && !desktop { continue; }
        restore(&d, preset);
        let layout = state(&d.w).workspace.layout;
        let opener = if phone {
            format!("phone-tool-{}", layout.phone.as_ref().unwrap().iter().find(|tile| tile.control == control).unwrap().id)
        } else {
            layout.header.entries().filter(|entry| entry.item == HeaderItem::Tool { control })
                .map(|entry| format!("header-item-{}", entry.id))
                .chain(layout.panels.iter().flat_map(|panel| panel.tiles()).filter(|tile| tile.control == control)
                    .map(|tile| format!("tile-{}", tile.id)))
                .find(|name| find_named(d.w.window.upcast_ref(), name).is_some_and(|widget| widget.is_mapped())).unwrap()
        };
        d.click_name(&opener);
        new_photo::ready(&d.w);
        if state(&d.w).customization.drawer.is_none() { d.click_name(&opener); }
        until(|| d.w.drawer.placement().is_some() && !d.w.drawer.animation_active(), "tool list opens");
        let tools = d.named("tool-drawer");
        let rows = descendants::<gtk::Button>(&tools).into_iter().filter(|button| button.is_mapped()
            && button.has_css_class("brush-choice") && !button.has_css_class("tool-preview-choice")).collect::<Vec<_>>();
        assert!(!rows.is_empty(), "{tag} presents tool rows");
        for row in rows {
            let content = row.child().unwrap();
            let label = content.last_child().unwrap().downcast::<gtk::Label>().unwrap();
            assert_eq!(label.xalign(), 0., "{tag}: tool text alignment");
            let icon = content.first_child().unwrap().compute_bounds(&row).unwrap();
            let text = label.compute_bounds(&row).unwrap();
            assert!((text.x() - icon.x() - icon.width() - 6.).abs() <= 1., "{tag}: shared icon-to-label spacing");
        }
        super::phone::capture(&mut d, &format!("tool-list-{tag}"));
        d.w.dispatch(UiAction::Customize { action: CustomizationAction::CloseExpanded });
        until(|| d.w.drawer.is_closed(), "tool list closes");
    }
    d.finish();
}

#[test]
#[ignore = "private compositor: --native-test=native_brush_category_word_wrap --native-storage; 280x560 light/dark"]
fn native_brush_category_word_wrap() {
    let mut d = super::phone_motion::setup("art.capycanvas.BrushCategoryWordWrap");
    let tile = state(&d.w).workspace.layout.phone.unwrap().into_iter()
        .find(|tile| tile.control == ToolbarControl::Command { command: CommandId::DrawingBrush }).unwrap();
    d.click_name(&format!("phone-tool-{}", tile.id));
    until(|| d.w.drawer.placement().is_some() && !d.w.drawer.animation_active(), "brush drawer opens");
    super::phone::capture(&mut d, "brush-category-word-wrap");
    let panel = state(&d.w).customization.drawer.as_ref().unwrap().columns[0][0];
    let categories = d.named(&format!("drawer-panel-{panel:?}"));
    let viewport = categories.ancestor(gtk::Viewport::static_type()).unwrap().compute_bounds(&d.w.surface).unwrap();
    let buttons = descendants::<gtk::Button>(&categories).into_iter().filter(|button| button.is_mapped()
        && button.has_css_class("tool-group")).collect::<Vec<_>>();
    assert!(!buttons.is_empty());
    for button in buttons {
        let label = button.child().unwrap().last_child().unwrap().downcast::<gtk::Label>().unwrap();
        let column = categories.compute_bounds(&d.w.surface).unwrap();
        let cell = button.compute_bounds(&d.w.surface).unwrap();
        let text_bounds = label.compute_bounds(&d.w.surface).unwrap();
        assert!(cell.x() >= column.x() && cell.x() + cell.width() <= column.x() + column.width(), "category fits its column");
        assert!(text_bounds.x() >= cell.x() && text_bounds.x() + text_bounds.width() <= cell.x() + cell.width(), "category label fits its cell");
        assert!(cell.x() >= viewport.x() && cell.x() + cell.width() <= viewport.x() + viewport.width(), "category fits its visible viewport");
        let text = label.text();
        let layout = label.layout();
        for line in layout.lines_readonly() {
            let start = line.start_index() as usize;
            assert!(start == 0 || text[..start].chars().last().is_some_and(char::is_whitespace), "category breaks between words: {text}, byte {start}");
        }
        let natural = layout.copy();
        natural.set_width(-1); natural.set_ellipsize(gtk::pango::EllipsizeMode::None);
        if text.split_whitespace().count() == 1 && natural.pixel_size().0 > label.width() {
            assert!(layout.is_ellipsized(), "a long category word ellipsizes: {text}");
        }
        assert!(layout.pixel_size().0 <= label.width() + 1, "category text stays in its column: {text}");
        assert_eq!(button.tooltip_text().as_deref(), Some(text.as_str()), "the full category name remains available");
    }
    d.finish();
}

fn restore(d: &Driver, preset: WorkspacePreset) {
    d.w.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(WorkspaceState {
            layout: preset.layout(Platform::Gtk),
            ..WorkspaceState::default()
        }),
    });
    pump(350);
}
fn component_id(d: &Driver, control: ToolbarControl) -> u32 {
    state(&d.w)
        .workspace
        .layout
        .panels
        .iter()
        .flat_map(|p| p.tiles())
        .find(|t| t.control == control)
        .unwrap()
        .id
}

fn control_anchor(d: &Driver, control: ToolbarControl) -> DrawerAnchor {
    let layout = state(&d.w).workspace.layout;
    let (panel, tile) = layout.panels.iter().find_map(|panel| {
        panel.tiles().iter().find(|tile| tile.control == control)
            .map(|tile| (panel.id, tile.id))
    }).unwrap();
    DrawerAnchor::Tile { panel, tile }
}
fn slot_anchor(d: &Driver, slot: ToolSlotId) -> DrawerAnchor {
    control_anchor(d, ToolbarControl::ToolSlot { slot })
}
fn anchor_widget(d: &Driver, anchor: DrawerAnchor) -> gtk::Widget {
    d.named(&match anchor {
        DrawerAnchor::Tile { tile, .. } => format!("tile-{tile}"),
        DrawerAnchor::Header { id } => format!("header-item-{id}"),
        DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(tile) } => format!("phone-tool-{tile}"),
        DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Capy } => "zen-capy".into(),
        DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::ToolSettings } => "phone-tool-settings".into(),
        DrawerAnchor::Column { .. } => unreachable!(),
    })
}
fn assert_group_marker(widget: &gtk::Widget, expected: bool) {
    let marker = find_named(widget, "layer-tool-group-symbolic");
    assert_eq!(marker.is_some(), expected, "group marker on {}", widget.widget_name());
    if let Some(marker) = marker {
        let image = marker.downcast::<gtk::Image>().unwrap();
        assert!(image.is_mapped() && !image.can_target());
        assert!(image.paintable().is_some_and(|paintable| paintable.is::<gtk::Svg>()));
    }
}
fn assert_toolbar_markers(d: &Driver) {
    for panel in state(&d.w).workspace.layout.panels {
        for tile in panel.tiles().iter().filter(|tile| !tile.control.is_component()
            && tile.control != ToolbarControl::Divider) {
            assert_group_marker(&d.named(&format!("tile-{}", tile.id)), tile.control.has_variants());
        }
    }
}
fn painted_group_point(d: &Driver, button: &gtk::Widget) -> [f32; 2] {
    let marker = find_named(button, "layer-tool-group-symbolic").unwrap();
    let parent = marker.parent().unwrap();
    let bounds = marker.compute_bounds(&parent).unwrap();
    let snapshot = gtk::Snapshot::new();
    parent.snapshot_child(&marker, &snapshot);
    let texture = marker.native().unwrap().renderer().unwrap()
        .render_texture(snapshot.to_node().unwrap(), Some(&bounds));
    let width = texture.width() as usize;
    let height = texture.height() as usize;
    let mut pixels = vec![0; width * height * 4];
    texture.download(&mut pixels, width * 4);
    let painted = pixels.as_chunks::<4>().0.iter().enumerate().filter(|(_, pixel)| pixel[3] > 8)
        .map(|(i, _)| [i % width, i / width]).collect::<Vec<_>>();
    assert!(!painted.is_empty());
    let right = painted.iter().map(|point| point[0]).max().unwrap() + 1;
    let bottom = painted.iter().map(|point| point[1]).max().unwrap() + 1;
    assert!(width - right >= 6 && height - bottom >= 6,
        "painted marker clearance: right {}, bottom {}", width - right, height - bottom);
    let marker_bounds = marker.compute_bounds(button).unwrap();
    let button_bounds = button.compute_bounds(button).unwrap();
    assert!(button_bounds.x() + button_bounds.width() - marker_bounds.x() - right as f32 >= 6.
        && button_bounds.y() + button_bounds.height() - marker_bounds.y() - bottom as f32 >= 6.);
    let center = painted.iter().fold([0., 0.], |sum, point|
        [sum[0] + point[0] as f32 + 0.5, sum[1] + point[1] as f32 + 0.5]);
    screen_point(&marker, &d.w.window,
        [center[0] / painted.len() as f32 / width as f32,
         center[1] / painted.len() as f32 / height as f32])
}

fn secondary_group_click(d: &mut Driver, widget: &gtk::Widget) {
    let point = d.point(widget);
    d.input.perform(serde_json::json!([
        {"point":point},{"button":273,"down":true},{"button":273,"down":false}
    ]));
}
fn assert_triangle_activation(d: &mut Driver, button: &gtk::Widget, anchor: DrawerAnchor) {
    let corner = painted_group_point(d, button);
    d.input.click(corner);
    assert!(!variant_context(d).is_visible(), "decorative marker follows button activation");
    assert!(state(&d.w).customization.drawer.is_none(), "first click selects the inactive group");
    d.input.click(corner);
    assert!(!variant_context(d).is_visible());
    assert_eq!(state(&d.w).customization.drawer.as_ref().unwrap().anchor, anchor);
    d.input.click(corner);
    assert!(state(&d.w).customization.drawer.is_none());
}
fn header_group_variations(d: &mut Driver, theme: Theme) {
    for size in [HeaderSize::Small, HeaderSize::Medium, HeaderSize::Large] {
        d.w.dispatch(HeaderAction::SetSize { size }.action());
        d.w.dispatch(UiAction::Invoke { command: CommandId::Lasso });
        pump(200);
        let control = ToolbarControl::Command { command: CommandId::DrawingBrush };
        let widget = d.named(&d.header_tool(control));
        let button = descendant::<gtk::Button>(&widget).unwrap().upcast::<gtk::Widget>();
        assert_group_marker(&button, true);
        let id = state(&d.w).workspace.layout.header.entries().find(|entry|
            entry.item == HeaderItem::Tool { control }).unwrap().id;
        let anchor = DrawerAnchor::Header { id };
        assert_triangle_activation(d, &button, anchor);
        assert!(ui_session(&d.w).command(CommandId::DrawingBrush).selected);
        d.capture_canvas(&format!("header-group-{size:?}-{theme:?}.png"));
        d.w.dispatch(UiAction::Invoke { command: CommandId::Lasso });
        pump(150);
        let before = (state(&d.w).layer_tools.tool, state(&d.w).brush.preset);
        secondary_group_click(d, &button);
        assert!(variant_context(d).is_mapped());
        assert_eq!((state(&d.w).layer_tools.tool, state(&d.w).brush.preset), before);
        capture_popover(&variant_context(d), d.input.dir.join(
            format!("header-group-menu-{size:?}-{theme:?}.png")).to_str().unwrap());
        let menu = ui_session(&d.w).context_menu(ContextTarget::ToolVariants { anchor }).unwrap();
        let index = menu.sections[0].iter().position(|item| matches!(item.action,
            Some(UiAction::ChooseToolVariant { variant: ToolVariant::BrushGroup { group: layer_ui::ToolGroup::Pastel }, .. }))).unwrap();
        choose_variant(d, anchor, index);
        assert_eq!(state(&d.w).brush.tool, layer_ui::ToolGroup::Pastel.tool());
        assert!(find_named(&widget, "layer-pastel-symbolic").is_some());
        assert!(state(&d.w).customization.drawer.is_none());
        assert!(!variant_context(d).is_mapped());
    }
}
fn choose_group(d: &mut Driver, anchor: DrawerAnchor, group: layer_ui::ToolGroup) {
    let widget = anchor_widget(d, anchor);
    let before = (state(&d.w).layer_tools.tool, state(&d.w).brush.preset);
    secondary_group_click(d, &widget);
    assert!(variant_context(d).is_visible());
    assert_eq!((state(&d.w).layer_tools.tool, state(&d.w).brush.preset), before,
        "opening an inactive group's chooser does not activate it");
    let menu = ui_session(&d.w).context_menu(ContextTarget::ToolVariants { anchor }).unwrap();
    let index = menu.sections.iter().flatten().position(|item|
        item.icon.as_deref() == Some(group.icon())).unwrap();
    choose_variant(d, anchor, index);
    assert_eq!(state(&d.w).brush.tool, group.tool());
    assert!(state(&d.w).customization.drawer.is_none());
    assert!(find_named(&widget, &format!("layer-{}-symbolic", group.icon())).is_some());
}
fn paint_category_variations(d: &mut Driver, theme: Theme) {
    restore(d, WorkspacePreset::Illustrator);
    assert_toolbar_markers(d);
    for (command, group) in [
        (CommandId::Pencil, layer_ui::ToolGroup::Pastel),
        (CommandId::Brush, layer_ui::ToolGroup::Watercolor),
        (CommandId::Brush, layer_ui::ToolGroup::Oil),
    ] {
        d.w.dispatch(UiAction::Invoke { command: CommandId::Lasso });
        pump(150);
        let anchor = control_anchor(d, ToolbarControl::Command { command });
        let widget = anchor_widget(d, anchor);
        let image = descendant::<gtk::Image>(&widget).unwrap();
        choose_group(d, anchor, group);
        let preset = state(&d.w).brush.preset;
        d.w.dispatch(UiAction::Invoke { command: CommandId::Lasso });
        pump(150);
        assert_eq!(descendant::<gtk::Image>(&widget).unwrap(), image);
        assert!(find_named(&widget, &format!("layer-{}-symbolic", group.icon())).is_some(),
            "an inactive category remembers its medium");
        d.click(&widget);
        assert_eq!(state(&d.w).brush.preset, preset);
        assert!(state(&d.w).customization.drawer.is_none(), "first click restores the medium");
        d.capture_canvas(&format!("paint-{group:?}-{theme:?}.png"));
    }
    for command in [CommandId::Pen, CommandId::Airbrush, CommandId::Liquify] {
        let anchor = control_anchor(d, ToolbarControl::Command { command });
        let widget = anchor_widget(d, anchor);
        assert_group_marker(&widget, true);
        secondary_group_click(d, &widget);
        assert!(variant_context(d).is_visible());
        let menu = ui_session(&d.w).context_menu(ContextTarget::ToolVariants { anchor }).unwrap();
        assert!(!menu.sections[0].is_empty());
        assert!(menu.sections[0].iter().all(|item| matches!(item.action,
            Some(UiAction::ChooseToolVariant { variant: ToolVariant::BrushPreset { .. }, .. }))));
        choose_variant(d, anchor, 0);
        assert!(ui_session(&d.w).command(command).selected);
    }
    let DrawerAnchor::Tile { panel, .. } = control_anchor(d,
        ToolbarControl::Command { command: CommandId::Pen }) else { unreachable!() };
    let pinned = ToolbarControl::Brush { id: state(&d.w).brush.preset };
    for action in [CustomizationAction::InsertTools { panel, before: None },
        CustomizationAction::PickerSelect { control: pinned, selected: true },
        CustomizationAction::ConfirmTools] {
        d.w.dispatch(UiAction::Customize { action });
    }
    pump(250);
    let anchor = control_anchor(d, pinned);
    assert_group_marker(&anchor_widget(d, anchor), false);
    assert!(ui_session(&d.w).context_menu(ContextTarget::ToolVariants { anchor }).is_err());
}
fn paint_slot_variations(d: &mut Driver, theme: Theme) {
    restore(d, WorkspacePreset::Illustrator);
    for (slot, commands) in [
        (ToolSlotId::ManualSelection, vec![CommandId::Lasso, CommandId::RectangleSelect,
            CommandId::EllipseSelect, CommandId::PolygonSelect, CommandId::SelectionBrush]),
        (ToolSlotId::AutomaticSelection, vec![CommandId::AutoSelect, CommandId::ColorSelect, CommandId::TonalSelect]),
        (ToolSlotId::Fill, vec![CommandId::Fill, CommandId::LassoFill, CommandId::EncloseFill, CommandId::PaintUnfilled]),
        (ToolSlotId::Operation, vec![CommandId::ScaleRotate, CommandId::Move, CommandId::EditPoints, CommandId::Crop]),
    ] {
        if slot == ToolSlotId::Operation {
            super::phone::inventory_place_checker(d);
            d.w.dispatch(UiAction::Invoke { command: CommandId::ApplyTransform });
            new_photo::ready(&d.w);
            assert!(ui_session(&d.w).command(CommandId::ScaleRotate).enabled);
        }
        let anchor = slot_anchor(d, slot);
        let widget = anchor_widget(d, anchor);
        secondary_group_click(d, &widget);
        choose_variant(d, anchor, 0);
        if slot == ToolSlotId::Operation {
            assert!(ui_session(&d.w).command(CommandId::ScaleRotate).selected);
        }
        let view = state(&d.w).tool_set;
        let actual = view.groups.iter().chain(&view.subtools).filter_map(|item| match item.action {
            UiAction::ChooseToolVariant { variant, anchor: origin } if origin == anchor => Some(variant.command()),
            _ => None,
        }).collect::<Vec<_>>();
        assert_eq!(actual.len(), commands.len());
        assert_eq!(actual, commands);
        let tools = d.w.panel_widget(Panel::Brushes);
        for command in &commands {
            let label = ui_session(&d.w).command(*command).label;
            assert!(mapped_label(&tools, &label).is_some(), "native Tool Set contains {command:?}");
        }
        let last = commands.last().unwrap();
        let label = ui_session(&d.w).command(*last).label;
        d.click(&mapped_label(&tools, &label).unwrap());
        assert!(ui_session(&d.w).command(*last).selected);
        if slot == ToolSlotId::Fill {
            assert!(state(&d.w).tool_set.groups.is_empty());
            assert_eq!(state(&d.w).tool_set.subtools.len(), 4);
            for command in &commands {
                let label = ui_session(&d.w).command(*command).label;
                let caption = mapped_label(&tools, &label).unwrap();
                assert!(!caption.downcast_ref::<gtk::Label>().unwrap().layout().is_ellipsized(),
                    "{command:?}: flat Fill captions fit the default Tool Set");
                d.click(&caption);
                assert!(ui_session(&d.w).command(*command).selected);
            }
        }
        d.capture_canvas(&format!("paint-selection-{slot:?}-{theme:?}.png"));
        if slot == ToolSlotId::Operation {
            if ui_session(&d.w).command(CommandId::CancelTransform).enabled {
                d.w.dispatch(UiAction::Invoke { command: CommandId::CancelTransform });
            }
            d.w.dispatch(UiAction::Invoke { command: CommandId::Undo });
            new_photo::ready(&d.w);
            assert!(!state(&d.w).layers.iter().any(|row| row.label.starts_with("Inventory marks")));
        }
    }
}

fn assert_paint_toolbar_order(d: &Driver) {
    use ToolbarControl::{Command, ToolSlot, Divider, Color};
    use ToolSlotId as S;
    use CommandId as C;
    let controls = state(&d.w).workspace.layout.panel(Panel::Toolbar).unwrap().tiles()
        .iter().map(|tile| tile.control).collect::<Vec<_>>();
    assert_eq!(controls, [Command { command: C::Pen }, Command { command: C::Pencil },
        Command { command: C::Brush }, Command { command: C::Eraser }, Command { command: C::Airbrush },
        ToolSlot { slot: S::Blend }, Command { command: C::Liquify }, ToolSlot { slot: S::Retouch }, Divider,
        ToolSlot { slot: S::ManualSelection }, ToolSlot { slot: S::AutomaticSelection }, ToolSlot { slot: S::Fill },
        ToolSlot { slot: S::Gradient }, Divider, ToolSlot { slot: S::Operation }, ToolSlot { slot: S::Figure },
        ToolSlot { slot: S::Ruler }, Command { command: C::Hand }, Command { command: C::Zoom },
        Command { command: C::Eyedropper }, Color]);
    assert_eq!(controls.iter().filter(|control| !matches!(control, Color | Divider)).count(), 18);
}

fn paint_blend_variations(d: &mut Driver, theme: Theme) {
    restore(d, WorkspacePreset::Illustrator);
    assert_paint_toolbar_order(d);
    let anchor = slot_anchor(d, ToolSlotId::Blend);
    let opener = anchor_widget(d, anchor);
    let groups = [layer_ui::ToolGroup::Blend, layer_ui::ToolGroup::WetPaint,
        layer_ui::ToolGroup::Effects];
    secondary_group_click(d, &opener);
    let menu = ui_session(&d.w).context_menu(ContextTarget::ToolVariants { anchor }).unwrap();
    let variants = menu.sections.iter().flatten().filter_map(|item| match item.action {
        Some(UiAction::ChooseToolVariant { variant, .. }) => Some(variant),
        _ => None,
    }).collect::<Vec<_>>();
    assert_eq!(variants, groups.map(|group| ToolVariant::BrushGroup { group }));
    capture_popover(&variant_context(d), d.input.dir.join(
        format!("paint-blend-menu-{theme:?}.png")).to_str().unwrap());
    choose_variant(d, anchor, 0);
    for drawer in [false, true] {
        if drawer {
            d.click(&opener);
            assert_eq!(state(&d.w).customization.drawer.as_ref().unwrap().anchor, anchor);
        }
        for (group, count) in groups.into_iter().zip([8, 5, 7]) {
            let tools = if drawer { d.named("drawer-panel-Brushes") }
                else { d.w.panel_widget(Panel::Brushes) };
            let categories = widgets(&tools).find(|widget| widget.has_css_class("tool-groups")).unwrap();
            let label = group.label();
            let category = mapped_label(&categories, &label).unwrap();
            super::histogram::scroll_to(&category);
            d.click(&category);
            let presets = layer_ui::brush_catalog().filter(|choice| choice.group == group)
                .map(|choice| choice.id).collect::<Vec<_>>();
            assert_eq!(presets.len(), count);
            assert_eq!(state(&d.w).tool_set.subtools.len(), count);
            for preset in presets {
                let row = find_named(&tools, &format!("brush-{preset}")).unwrap();
                super::histogram::scroll_to(&row);
                if state(&d.w).brush.preset != preset { d.click(&row); }
                assert_eq!(state(&d.w).brush.preset, preset);
                let DrawerAnchor::Tile { panel, tile } = anchor else { unreachable!() };
                let view = ui_session(&d.w).panel_view(panel).unwrap();
                let choice = &view.tiles.iter().find(|view| view.id == Some(tile)).unwrap().choice;
                assert!(choice.selected, "{group:?}/{preset}: Blend stays selected");
                let icon = format!("layer-{}-symbolic", choice.icon);
                assert!(find_named(&opener, &icon).is_some());
                if drawer {
                    assert_eq!(state(&d.w).customization.drawer.as_ref().unwrap().anchor, anchor,
                        "{group:?}/{preset}: choosing a preset retains the drawer");
                }
            }
            d.capture_canvas(&format!("paint-blend-{group:?}-{drawer}-{theme:?}.png"));
        }
        if drawer {
            d.click(&opener);
            assert!(state(&d.w).customization.drawer.is_none());
        }
    }
}

fn paint_direct_presets(d: &mut Driver, theme: Theme) {
    use layer_core::DefaultBrushPreset as P;
    restore(d, WorkspacePreset::Illustrator);
    assert_eq!(layer_ui::brush_catalog().count(), 68);
    assert_eq!(layer_ui::brush_categories().count(), 13);
    for (command, preset, count) in [(CommandId::Pen, P::Marker, 10),
        (CommandId::Airbrush, P::Spray, 2), (CommandId::Brush, P::DualTexture, 8)] {
        let anchor = control_anchor(d, ToolbarControl::Command { command });
        let opener = anchor_widget(d, anchor);
        secondary_group_click(d, &opener);
        let menu = ui_session(&d.w).context_menu(ContextTarget::ToolVariants { anchor }).unwrap();
        let index = if command == CommandId::Brush {
            menu.sections.iter().flatten().position(|item| matches!(item.action,
                Some(UiAction::ChooseToolVariant { variant: ToolVariant::BrushGroup { group: layer_ui::ToolGroup::Paint }, .. }))).unwrap()
        } else {
            let variants = menu.sections.iter().flatten().filter_map(|item| match item.action {
                Some(UiAction::ChooseToolVariant { variant, .. }) => Some(variant), _ => None,
            }).collect::<Vec<_>>();
            assert_eq!(variants.len(), count);
            assert!(variants.iter().all(|variant| matches!(variant, ToolVariant::BrushPreset { .. })));
            variants.iter().position(|variant| *variant == ToolVariant::BrushPreset { id: preset as u32 }).unwrap()
        };
        choose_variant(d, anchor, index);
        if command != CommandId::Brush { assert_eq!(state(&d.w).brush.preset, preset as u32); }
        assert_eq!(state(&d.w).tool_set.subtools.len(), count);
        for drawer in [false, true] {
            if drawer { d.click(&opener); }
            let tools = if drawer { d.named("drawer-panel-Brushes") }
                else { d.w.panel_widget(Panel::Brushes) };
            let row = find_named(&tools, &format!("brush-{}", preset as u32)).unwrap();
            super::histogram::scroll_to(&row);
            if state(&d.w).brush.preset != preset as u32 { d.click(&row); }
            assert_eq!(state(&d.w).brush.preset, preset as u32);
            if drawer {
                assert_eq!(state(&d.w).customization.drawer.as_ref().unwrap().anchor, anchor);
                d.capture_canvas(&format!("direct-preset-{preset:?}-{theme:?}.png"));
                d.click(&opener);
            }
        }
    }
}

fn paint_retouch_variations(d: &mut Driver, theme: Theme) {
    use layer_core::DefaultBrushPreset as P;
    restore(d, WorkspacePreset::Illustrator);
    let anchor = slot_anchor(d, ToolSlotId::Retouch);
    let opener = anchor_widget(d, anchor);
    let presets = [P::CloneStamp, P::HealingBrush, P::SpotHealingBrush];
    secondary_group_click(d, &opener);
    let menu = ui_session(&d.w).context_menu(ContextTarget::ToolVariants { anchor }).unwrap();
    let variants = menu.sections.iter().flatten().filter_map(|item| match item.action {
        Some(UiAction::ChooseToolVariant { variant, .. }) => Some(variant), _ => None,
    }).collect::<Vec<_>>();
    assert_eq!(variants, presets.map(|preset| ToolVariant::BrushPreset { id: preset as u32 }));
    capture_popover(&variant_context(d), d.input.dir.join(format!("retouch-menu-{theme:?}.png")).to_str().unwrap());
    choose_variant(d, anchor, 0);
    for drawer in [false, true] {
        if drawer { d.click(&opener); }
        let tools = if drawer { d.named("drawer-panel-Brushes") } else { d.w.panel_widget(Panel::Brushes) };
        assert!(state(&d.w).tool_set.groups.is_empty());
        assert_eq!(state(&d.w).tool_set.subtools.len(), 3);
        for (preset, command) in presets.into_iter().zip([CommandId::Clone, CommandId::Heal, CommandId::SpotHeal]) {
            let row = find_named(&tools, &format!("brush-{}", preset as u32)).unwrap();
            super::histogram::scroll_to(&row);
            if state(&d.w).brush.preset != preset as u32 { d.click(&row); }
            assert_eq!(state(&d.w).brush.preset, preset as u32);
            assert!(ui_session(&d.w).command(command).selected);
            let DrawerAnchor::Tile { panel, tile } = anchor else { unreachable!() };
            let view = ui_session(&d.w).panel_view(panel).unwrap();
            assert!(view.tiles.iter().find(|view| view.id == Some(tile)).unwrap().choice.selected);
            let icon = format!("layer-{}-symbolic", ui_session(&d.w).command(command).icon.unwrap());
            assert!(find_named(&opener, &icon).is_some());
            if drawer {
                assert_eq!(state(&d.w).customization.drawer.as_ref().unwrap().anchor, anchor);
                d.capture_canvas(&format!("retouch-{preset:?}-{theme:?}.png"));
            }
        }
        if drawer { d.click(&opener); }
    }
    for command in [CommandId::Clone, CommandId::Heal, CommandId::SpotHeal] {
        d.w.dispatch(UiAction::Invoke { command }); pump(100);
        let icon = format!("layer-{}-symbolic", ui_session(&d.w).command(command).icon.unwrap());
        d.w.dispatch(UiAction::Invoke { command: CommandId::Lasso }); pump(100);
        assert!(find_named(&opener, &icon).is_some());
        d.click(&opener);
        assert!(ui_session(&d.w).command(command).selected);
    }
}

fn paint_leaf_tools(d: &mut Driver, theme: Theme) {
    restore(d, WorkspacePreset::Illustrator);
    for command in [CommandId::Eraser, CommandId::Clone, CommandId::Heal, CommandId::SpotHeal] {
        let control = ToolbarControl::Command { command };
        d.w.dispatch(HeaderAction::Add { zone: HeaderZone::Left, before: None,
            item: HeaderItem::Tool { control } }.action());
        pump(150);
        let id = state(&d.w).workspace.layout.header.entries().find(|entry|
            entry.item == HeaderItem::Tool { control }).unwrap().id;
        let anchor = DrawerAnchor::Header { id };
        let opener = anchor_widget(d, anchor);
        assert_group_marker(&opener, false);
        assert!(ui_session(&d.w).context_menu(ContextTarget::ToolVariants { anchor }).is_err());
        d.w.dispatch(UiAction::Invoke { command: CommandId::Lasso }); pump(100);
        d.click(&opener);
        assert!(ui_session(&d.w).command(command).selected);
        assert!(state(&d.w).customization.drawer.is_none());
        d.click(&opener);
        let drawer = state(&d.w).customization.drawer.unwrap();
        assert_eq!(drawer.anchor, anchor);
        assert_eq!(drawer.columns, [vec![Panel::ToolSettings]]);
        d.capture_canvas(&format!("leaf-{command:?}-{theme:?}.png"));
        d.click(&opener);
    }
    d.w.dispatch(UiAction::Layer { action: LayerAction::NewVector }); pump(150);
    let opener = anchor_widget(d, control_anchor(d, ToolbarControl::Command { command: CommandId::Eraser }));
    d.w.dispatch(UiAction::Invoke { command: CommandId::Eraser }); pump(100);
    d.click(&opener);
    assert_eq!(state(&d.w).customization.drawer.as_ref().unwrap().columns,
        [vec![Panel::Tools], vec![Panel::ToolSettings]]);
    let drawer = d.named("drawer-panel-Tools");
    for command in [CommandId::EraseTouchedPart, CommandId::EraseToIntersection, CommandId::EraseWholePaths] {
        let label = ui_session(&d.w).command(command).label;
        d.click(&mapped_label(&drawer, &label).unwrap());
        assert!(ui_session(&d.w).command(command).selected);
    }
    d.capture_canvas(&format!("vector-eraser-{theme:?}.png"));
    d.click(&opener);
    d.w.dispatch(UiAction::Invoke { command: CommandId::Undo }); pump(100);
}

fn painted_divider_length(line: &gtk::Separator, horizontal: bool) -> i32 {
    let parent = line.parent().unwrap();
    let bounds = line.compute_bounds(&parent).unwrap();
    let snapshot = gtk::Snapshot::new();
    parent.snapshot_child(line, &snapshot);
    let texture = line.native().unwrap().renderer().unwrap()
        .render_texture(snapshot.to_node().unwrap(), Some(&bounds));
    let width = texture.width() as usize;
    let mut pixels = vec![0; width * texture.height() as usize * 4];
    texture.download(&mut pixels, width * 4);
    let painted = pixels.as_chunks::<4>().0.iter().enumerate().filter(|(_, pixel)| pixel[3] > 8)
        .map(|(i, _)| if horizontal { i % width } else { i / width }).collect::<Vec<_>>();
    assert!(!painted.is_empty(), "divider paints a visible line");
    (painted.iter().max().unwrap() - painted.iter().min().unwrap() + 1) as i32
}

#[test]
#[ignore = "private Mutter: --native-test=native_paint_toolbar_dividers_input"]
fn native_paint_toolbar_dividers_input() {
    let mut d = Driver::new("art.capycanvas.PaintToolbarDividers");
    for theme in [Theme::Light, Theme::Dark] {
        d.w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        for edge in [Edge::Left, Edge::Top] {
            restore(&d, WorkspacePreset::Illustrator);
            let viewport = [d.w.surface.width() as f32, d.w.surface.height() as f32];
            d.w.dispatch(UiAction::MovePanel { panel: Panel::Toolbar,
                target: DockTarget::Edge { edge, outer: true }, viewport });
            pump(250);
            assert_paint_toolbar_order(&d);
            let layout = state(&d.w).workspace.layout;
            let band = layout.bands.iter().find(|band| matches!(&band.root,
                DockNode::Tabs { panels, .. } if panels.contains(&Panel::Toolbar))).unwrap().id;
            let tiles = layout.panel(Panel::Toolbar).unwrap().tiles().to_vec();
            let dividers = tiles.iter().filter(|tile| tile.control == ToolbarControl::Divider)
                .map(|tile| (tile.id, d.named(&format!("tile-{}", tile.id)))).collect::<Vec<_>>();
            assert_eq!(dividers.len(), 2);
            let lines = dividers.iter().map(|(_, widget)| descendant::<gtk::Separator>(widget).unwrap()).collect::<Vec<_>>();
            let horizontal = edge == Edge::Left;
            for (stage, extent) in [("narrow", 36.), ("wide", 112.), ("restored", 36.)] {
                if stage != "narrow" {
                    let resolved = d.w.resolved();
                    let bounds = resolved.dividers.iter().find(|divider| divider.band && divider.id == band).unwrap().bounds;
                    let start = [bounds.x + bounds.width * 0.5, bounds.y + bounds.height * 0.5];
                    let delta = if stage == "wide" { 76. } else { -76. };
                    let end = if horizontal { [start[0] + delta, start[1]] } else { [start[0], start[1] + delta] };
                    drag(&mut d, "mouse", start, end, false);
                    pump(250);
                }
                assert_paint_toolbar_order(&d);
                assert_eq!(state(&d.w).workspace.layout.panel(Panel::Toolbar).unwrap().tiles(), tiles);
                let resolved = d.w.resolved();
                let group = resolved.groups.iter().find(|group| group.active == Panel::Toolbar).unwrap();
                let placements = &group.tiles.as_ref().unwrap().tiles;
                let mut previous = f32::NEG_INFINITY;
                for (tile, bounds) in tiles.iter().zip(placements) {
                    let widget = d.named(&format!("tile-{}", tile.id));
                    assert!(widget.is_mapped());
                    if stage != "wide" {
                        let native = widget.compute_bounds(&d.w.window).unwrap();
                        let position = if horizontal { native.y() } else { native.x() };
                        assert!(position > previous, "native Paint order follows its shared toolbar");
                        previous = position;
                    }
                    if tile.control != ToolbarControl::Divider { continue; }
                    let button = descendant::<gtk::Button>(&widget).unwrap();
                    let line = descendant::<gtk::Separator>(&button).unwrap();
                    let outer = button.compute_bounds(&button.parent().unwrap()).unwrap();
                    let native = line.compute_bounds(&button).unwrap();
                    let slot_cross = if horizontal { bounds.width } else { bounds.height };
                    assert_eq!(slot_cross, if horizontal { extent } else { 36. }, "top ribbons retain their shared one-row tile cross extent");
                    assert_eq!(if horizontal { outer.width() } else { outer.height() }, slot_cross);
                    assert_eq!(if horizontal { outer.height() } else { outer.width() }, 8., "divider input slot remains8px");
                    assert_eq!(line, lines[dividers.iter().position(|(id, _)| *id == tile.id).unwrap()], "resize retains the actual separator");
                    assert_eq!(line.orientation(), if horizontal { gtk::Orientation::Horizontal } else { gtk::Orientation::Vertical });
                    assert_eq!((line.margin_start(), line.margin_end()), if horizontal { (9, 9) } else { (0, 0) });
                    assert_eq!((line.margin_top(), line.margin_bottom()), if horizontal { (0, 0) } else { (9, 9) });
                    assert_eq!((line.width_request(), line.height_request()), (-1, -1));
                    let length = if horizontal { native.width() } else { native.height() };
                    let inset = if horizontal { native.x() } else { native.y() };
                    assert_eq!(length, slot_cross - 18.);
                    assert!((inset - 9.).abs() <= 1.);
                    assert_eq!(painted_divider_length(&line, horizontal), (slot_cross - 18.) as i32);
                    for at in if horizontal { [[0.05, 0.5], [0.95, 0.5]] } else { [[0.5, 0.05], [0.5, 0.95]] } {
                        let point = screen_point(button.upcast_ref(), &d.w.window, at);
                        let hit = d.w.window.pick(point[0] as f64, point[1] as f64, gtk::PickFlags::DEFAULT).unwrap();
                        assert!(hit == button || hit.is_ancestor(&button), "divider margins remain part of the button input area");
                    }
                    let body = group.body();
                    let hint = resolved.tile_group_drop_hint([body.x + bounds.x + bounds.width * 0.5,
                        body.y + bounds.y + bounds.height * 0.5], &state(&d.w).workspace.layout).unwrap();
                    assert_eq!(hint.target, DockTarget::TileGroup { panel: Panel::Toolbar, divider: tile.id });
                    assert_eq!(if horizontal { hint.bounds.height } else { hint.bounds.width }, 3.);
                    assert_eq!(if horizontal { hint.bounds.width } else { hint.bounds.height }, slot_cross);
                }
                for (id, widget) in &dividers { assert_eq!(d.named(&format!("tile-{id}")), *widget); }
                let before = (state(&d.w).layer_tools.tool, state(&d.w).brush.preset);
                d.click(&dividers[0].1);
                assert_eq!((state(&d.w).layer_tools.tool, state(&d.w).brush.preset), before);
                d.capture_canvas(&format!("paint-divider-{theme:?}-{edge:?}-{stage}.png"));
            }
        }
    }
    d.finish();
}

fn assert_blend_category_cells(buttons: &[gtk::Button], wide: bool, context: &str) {
    assert_eq!(buttons.len(), 3);
    let flow = buttons[0].parent().unwrap().parent().unwrap();
    let bounds = buttons.iter().map(|button| button.compute_bounds(&flow).unwrap()).collect::<Vec<_>>();
    assert_eq!(descendant::<gtk::Label>(&buttons[0]).unwrap().text(), layer_ui::ToolGroup::Blend.label().as_ref());
    assert_eq!(descendant::<gtk::Label>(&buttons[1]).unwrap().text(), layer_ui::ToolGroup::WetPaint.label().as_ref());
    if wide {
        assert!((bounds[0].y() - bounds[1].y()).abs() < 1., "Blend and Paint mixing share the default row");
    } else {
        assert!(bounds.iter().any(|bounds| bounds.y() > 1.), "narrow categories wrap without a fixed column count");
    }
    for (index, button) in buttons.iter().enumerate() {
        assert_eq!(button.height(), 26);
        let label = descendant::<gtk::Label>(button).unwrap();
        assert_eq!(label.layout().line_count(), 1);
        if wide { assert!(!label.layout().is_ellipsized(), "default width retains full category captions"); }
        let cell = button.parent().unwrap();
        let native = button.compute_bounds(&cell).unwrap();
        assert!(native.x().abs() < 1.);
        super::super::phone::assert_group_chip(button, context);
        for previous in &bounds[..index] {
            let current = bounds[index];
            assert!(current.x() >= previous.x() + previous.width() - 1.
                || current.y() >= previous.y() + previous.height() - 1., "category cells do not overlap");
        }
    }
}

#[test]
#[ignore = "isolated native-input.js --native-test=native_tool_set_category_input"]
fn native_tool_set_category_input() {
    let mut d = Driver::new("art.capycanvas.ToolSetCategory");
    restore(&d, WorkspacePreset::Illustrator);
    for floating in [false, true] {
        if floating {
            d.w.dispatch(UiAction::MovePanel {
                panel: Panel::Brushes,
                target: DockTarget::Float { position: [400., 200.] },
                viewport: [1600., 1000.],
            });
        }
        for theme in [Theme::Light, Theme::Dark] {
            d.w.dispatch(UiAction::SetTheme { theme: Some(theme) });
            for command in [CommandId::Brush, CommandId::Fill, CommandId::Blend] {
                d.w.dispatch(UiAction::Invoke { command });
                pump(250);
                let buttons = d.w.tool_set.group_buttons.borrow().clone();
                if command == CommandId::Fill {
                    assert!(buttons.is_empty(), "Fill choices are leaf rows");
                    super::super::phone::assert_leaf_tool_rows(d.w.tool_set.root.upcast_ref(), &state(&d.w).tool_set,
                        &format!("{command:?}/{theme:?}/{floating}"));
                    let rows = d.w.tool_set.buttons.borrow().clone();
                    for (item, button, preview) in rows {
                        assert!(preview.is_none());
                        super::histogram::scroll_to(button.upcast_ref());
                        let scroll = button.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>().unwrap();
                        let viewport = scroll.child().unwrap();
                        let bounds = button.compute_bounds(&viewport).unwrap();
                        assert!(bounds.width() > 0. && bounds.height() > 0. && bounds.x() >= -1. && bounds.y() >= -1.
                            && bounds.x() + bounds.width() <= viewport.width() as f32 + 1.
                            && bounds.y() + bounds.height() <= viewport.height() as f32 + 1., "Fill row is fully visible before input: {bounds:?}");
                        let clip = viewport.compute_bounds(&d.w.window).unwrap();
                        let point = d.point(button.upcast_ref());
                        assert!(point[0] >= clip.x() && point[0] < clip.x() + clip.width()
                            && point[1] >= clip.y() && point[1] < clip.y() + clip.height(), "Fill input center is inside its viewport");
                        d.click(button.upcast_ref());
                        assert!(state(&d.w).tool_set.subtools.iter().any(|choice| choice.action == item.action && choice.selected),
                            "Fill/{theme:?}/floating{floating}/{} becomes selected", item.label.as_ref());
                    }
                } else { assert!(!buttons.is_empty()); }
                if command == CommandId::Blend {
                    let group = d.w.resolved().groups.into_iter().find(|group| group.active == Panel::Brushes).unwrap();
                    assert_eq!(group.bounds.width, 280.);
                    assert_blend_category_cells(&buttons, true, &format!("{theme:?}/floating{floating}/width280"));
                }
                for button in &buttons {
                    super::histogram::scroll_to(button.upcast_ref());
                    assert_eq!(button.height(), 26, "{command:?}/{theme:?}/{floating}: category height");
                    let cell = button.parent().unwrap();
                    let bounds = button.compute_bounds(&cell).unwrap();
                    assert!(bounds.x().abs() < 1., "the chip starts its cell: {bounds:?}");
                    super::super::phone::assert_group_chip(button, &format!("{command:?}/{theme:?}/{floating}"));
                    let point = screen_point(button.upcast_ref(), &d.w.window, [0.85, 0.5]);
                    let hit = d.w.window.pick(point[0] as f64, point[1] as f64, gtk::PickFlags::DEFAULT).unwrap();
                    assert!(hit == *button || hit.is_ancestor(button), "category edge belongs to its button");
                    d.input.perform(serde_json::json!([{"point": point}]));
                    d.capture_canvas(&format!("tool-set-hover-{command:?}-{theme:?}-{floating}.png"));
                    assert!(button.state_flags().contains(gtk::StateFlags::PRELIGHT));
                    d.input.click(point);
                    assert!(button.has_css_class("selected-tool"));
                }
                if command == CommandId::Brush {
                    let button = &buttons[0];
                    let cell = button.parent().unwrap();
                    assert!(cell.compute_bounds(&cell.parent().unwrap()).unwrap().x().abs() < 1., "the edge probe uses the first column");
                    let bounds = cell.compute_bounds(&d.w.window).unwrap();
                    let scroll = button.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>().unwrap();
                    let scrollbar = scroll.vscrollbar().compute_bounds(&d.w.window).unwrap();
                    assert!(bounds.intersection(&scrollbar).is_none(), "the whole edge-probe cell avoids the scrollbar: {bounds:?} {scrollbar:?}");
                    let point = [bounds.x() + bounds.width() - 2., bounds.y() + bounds.height() * 0.5];
                    assert!(!button.has_css_class("selected-tool"));
                    d.input.click(point);
                    assert!(button.has_css_class("selected-tool"), "the cell's trailing edge selects its set");
                }
                d.capture_canvas(&format!("tool-set-{command:?}-{theme:?}-{floating}.png"));
                if command == CommandId::Blend && floating {
                    for width in [128., 280.] {
                        let group = d.w.resolved().groups.into_iter().find(|group| group.active == Panel::Brushes).unwrap();
                        let start = [group.bounds.x + group.bounds.width, group.bounds.y + group.bounds.height * 0.5];
                        for (phase, position) in [(ContactPhase::Down, start),
                            (ContactPhase::Up, [group.bounds.x + width, start[1]])] {
                            d.w.dispatch(UiAction::ResizeFloating { group: group.id, edge: layer_ui::ResizeEdge::Right,
                                phase, position, viewport: [1600., 1000.] });
                        }
                        pump(250);
                        assert_eq!(d.w.resolved().groups.into_iter().find(|view| view.id == group.id).unwrap().bounds.width, width);
                        assert_eq!(*d.w.tool_set.group_buttons.borrow(), buttons, "width changes retain category buttons");
                        d.capture_canvas(&format!("blend-category-{theme:?}-{width}.png"));
                        assert_blend_category_cells(&buttons, width == 280., &format!("{theme:?}/floating{floating}/width{width}"));
                    }
                }
            }
        }
    }
    for theme in [Theme::Light, Theme::Dark] {
        d.w.workspaces.send(&d.w, layer_workspace::WorkspaceInput::Switch { id: "builtin:workspace:illustrator".into() });
        wait_workspaces(&d.w);
        restore(&d, WorkspacePreset::Illustrator);
        d.w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        d.w.dispatch(UiAction::Invoke { command: CommandId::Hand }); pump(150);
        let buttons = d.w.tool_set.buttons.borrow().clone();
        assert!(!buttons.is_empty());
        for (item, button, preview) in buttons {
            assert!(preview.is_none());
            assert_eq!(button.measure(gtk::Orientation::Vertical, button.width()).0, 44, "plain tool rows retain their outer minimum");
            assert_eq!(button.compute_bounds(&button.parent().unwrap()).unwrap().height(), 44.);
            d.click(button.upcast_ref());
            assert!(state(&d.w).tool_set.subtools.iter().any(|choice| choice.action == item.action && choice.selected));
        }
        d.w.workspaces.send(&d.w, layer_workspace::WorkspaceInput::Switch { id: "builtin:workspace:painter".into() });
        wait_workspaces(&d.w);
        new_photo::ready(&d.w);
        assert_eq!(d.w.workspaces.view().id.as_deref(), Some("builtin:workspace:painter"));
        d.w.dispatch(UiAction::Invoke { command: CommandId::Lasso }); pump(100);
        let opener = d.named(&d.header_tool(ToolbarControl::Command { command: CommandId::DrawingBrush }));
        d.click(&opener); d.click(&opener);
        let sets = d.named("drawer-panel-BrushSets");
        let buttons = descendants::<gtk::Button>(&sets).into_iter().filter(|button| button.has_css_class("tool-group")).collect::<Vec<_>>();
        assert!(!buttons.is_empty());
        for button in buttons {
            assert_eq!(button.height(), 44, "media category lists retain their height");
        }
        d.input.perform(serde_json::json!([{ "capture_window": {
            "name": format!("desktop-sketch-brush-{theme:?}").to_lowercase(), "maximized": d.w.window.is_maximized(),
        } }]));
        d.click(&opener);
        d.w.workspaces.send(&d.w, layer_workspace::WorkspaceInput::Switch { id: "builtin:workspace:illustrator".into() });
        wait_workspaces(&d.w);
        restore(&d, WorkspacePreset::Illustrator);
        for (slot, name) in [(ToolSlotId::Fill, "fill"), (ToolSlotId::Gradient, "gradient")] {
            let control = ToolbarControl::ToolSlot { slot };
            let opener = anchor_widget(&d, control_anchor(&d, control));
            d.click(&opener);
            new_photo::ready(&d.w);
            if state(&d.w).customization.drawer.is_none() { d.click(&opener); }
            until(|| d.w.drawer.placement().is_some() && !d.w.drawer.animation_active(), "the Paint tool drawer opens");
            let drawer = state(&d.w).customization.drawer.unwrap();
            let body = d.named(&format!("drawer-panel-{:?}", drawer.columns[0][0]));
            super::super::phone::assert_leaf_tool_rows(&body, drawer.tool_set.as_ref().unwrap(), name);
            d.input.perform(serde_json::json!([{ "capture_window": {
                "name": format!("desktop-paint-{name}-{theme:?}").to_lowercase(), "maximized": d.w.window.is_maximized(),
            } }]));
            d.input.key(0xff1b);
            until(|| state(&d.w).customization.drawer.is_none() && d.w.drawer.is_closed(), "the Paint tool drawer closes");
        }
    }
    d.finish();
}

fn assert_preview_caption_paint(widget: &gtk::Widget) {
    let parent = widget.parent().unwrap();
    let bounds = widget.compute_bounds(&parent).unwrap();
    let snapshot = gtk::Snapshot::new();
    parent.snapshot_child(widget, &snapshot);
    let texture = widget.native().unwrap().renderer().unwrap()
        .render_texture(snapshot.to_node().unwrap(), Some(&bounds));
    let mut pixels = vec![0; texture.width() as usize * texture.height() as usize * 4];
    texture.download(&mut pixels, texture.width() as usize * 4);
    let alpha = pixels.as_chunks::<4>().0.iter().map(|pixel| pixel[3]).collect::<Vec<_>>();
    assert!(alpha.iter().any(|value| (49..=53).contains(value)), "caption background uses20%opacity");
    assert!(alpha.iter().any(|value| *value == 255), "caption glyphs retain opaque paint");
}

fn caption_background_color(node: &gtk::gsk::RenderNode) -> [f32; 4] {
    if let Some(color) = node.downcast_ref::<gtk::gsk::ColorNode>() {
        let color = color.color();
        [color.red(), color.green(), color.blue(), color.alpha()]
    } else if let Some(clip) = node.downcast_ref::<gtk::gsk::RoundedClipNode>() {
        caption_background_color(&clip.child())
    } else if let Some(clip) = node.downcast_ref::<gtk::gsk::ClipNode>() {
        caption_background_color(&clip.child())
    } else if let Some(transform) = node.downcast_ref::<gtk::gsk::TransformNode>() {
        caption_background_color(&transform.child())
    } else if let Some(opacity) = node.downcast_ref::<gtk::gsk::OpacityNode>() {
        let mut color = caption_background_color(&opacity.child()); color[3] *= opacity.opacity(); color
    } else if let Some(container) = node.downcast_ref::<gtk::gsk::ContainerNode>() {
        assert_eq!(container.n_children(), 1, "one flat preview background");
        caption_background_color(&container.child(0))
    } else if let Some(fade) = node.downcast_ref::<gtk::gsk::CrossFadeNode>() {
        let start = caption_background_color(&fade.start_child());
        let end = caption_background_color(&fade.end_child());
        std::array::from_fn(|channel| start[channel] + (end[channel] - start[channel]) * fade.progress())
    } else { panic!("unexpected preview background node: {:?}", node.node_type()); }
}

#[allow(deprecated)]
fn preview_background_node(widget: &gtk::Widget) -> gtk::gsk::RenderNode {
    let snapshot = gtk::Snapshot::new();
    snapshot.render_background(&widget.style_context(), 0., 0., widget.width() as f64, widget.height() as f64);
    snapshot.to_node().expect("preview has a CSS background")
}

#[derive(Clone)]
struct CaptionHoverFrame {
    time: i64,
    phase: &'static str,
    colors: [[f32; 4]; 3],
    changed: bool,
    timing: Option<gdk::FrameTimings>,
    sample_ms: f64,
}

fn caption_settled_pixels(d: &Driver, row: &gtk::Widget, icon: &gtk::Widget, name: &gtk::Widget) -> [[u8; 3]; 3] {
    let texture = super::icons::capture_widget(&d.w.window, row);
    let scale = row.scale_factor() as f32;
    let bounds = row.compute_bounds(&d.w.window).unwrap();
    let mut pixels = vec![0; texture.width() as usize * texture.height() as usize * 4];
    texture.download(&mut pixels, texture.width() as usize * 4);
    let points = [[bounds.x() + 3., bounds.y() + bounds.height() * 0.5],
        { let b = icon.compute_bounds(&d.w.window).unwrap(); [b.x() + b.width() * 0.5, b.y() + b.height() - 3.] },
        { let b = name.compute_bounds(&d.w.window).unwrap(); [b.x() + b.width() * 0.5, b.y() + b.height() - 3.] }];
    points.map(|point| {
        let x = ((point[0] - bounds.x()) * scale).round() as usize;
        let y = ((point[1] - bounds.y()) * scale).round() as usize;
        let pixel = &pixels[(y * texture.width() as usize + x) * 4..][..4];
        [pixel[2], pixel[1], pixel[0]]
    })
}

#[test]
#[ignore = "private Mutter: --native-test=native_tool_caption_hover_input"]
fn native_tool_caption_hover_input() {
    let mut d = Driver::new("art.capycanvas.ToolCaptionHover");
    d.input.settle_ms = 0;
    restore(&d, WorkspacePreset::Illustrator);
    d.w.dispatch(UiAction::Invoke { command: CommandId::Brush });
    d.w.dispatch(UiAction::MovePanel { panel: Panel::Brushes,
        target: DockTarget::Float { position: [400., 180.] }, viewport: [1600., 1000.] }); pump(250);
    let presets = state(&d.w).tool_set.subtools.iter().filter_map(|item| item.preview).take(2).collect::<Vec<_>>();
    assert_eq!(presets.len(), 2);
    let row = d.named(&format!("brush-{}", presets[0]));
    let body = row.clone().downcast::<gtk::Button>().unwrap().child().unwrap();
    let preview = body.first_child().unwrap();
    let caption = body.last_child().unwrap();
    let icon = caption.first_child().unwrap();
    let name = caption.last_child().unwrap();
    let mut reports = Vec::new();
    let mut max_rgb = 0.0f32;
    let mut max_pixels = 0u8;
    let mut max_alpha = 0.0f32;
    let mut max_role = 0.0f32;
    let output = d.input.dir.clone();
    for theme in [Theme::Light, Theme::Dark] {
        d.w.dispatch(UiAction::SetTheme { theme: Some(theme) }); pump(260);
        for level in [layer_ui::Transparency::Off, layer_ui::Transparency::Low,
            layer_ui::Transparency::Medium, layer_ui::Transparency::High] {
            super::use_transparency(&d.w, level);
            for selected in [false, true] {
                for height in [700., 360.] {
                    if height == 700. && (!selected || level != layer_ui::Transparency::High) { continue; }
                    for custom in [false, true] {
                        if custom && (!selected || height != 700. || level != layer_ui::Transparency::High) { continue; }
                        d.w.dispatch(UiAction::Preferences { action: layer_ui::PreferenceAction::Edit {
                            id: layer_ui::PreferenceId::Accent,
                            value: layer_ui::PreferenceValue::Text(if custom { "#c75cdb" } else { "" }.into()),
                        } });
                        let layout = state(&d.w).workspace.layout;
                        let group = layout.panel_group(Panel::Brushes).unwrap();
                        let bounds = layout.workspace(1600., 1000., layer_ui::HEADER_HEIGHT, layer_ui::STATUS_HEIGHT)
                            .groups.into_iter().find(|placement| placement.id == group).unwrap().bounds;
                        let corner = [bounds.x + bounds.width, bounds.y + bounds.height];
                        for (phase, position) in [(ContactPhase::Down, corner), (ContactPhase::Up, [corner[0], bounds.y + height])] {
                            d.w.dispatch(UiAction::ResizeFloating { group, edge: layer_ui::ResizeEdge::BottomRight,
                                phase, position, viewport: [1600., 1000.] });
                        }
                        d.input.perform(serde_json::json!([{"point":[1000.,800.]}]));
                        d.w.dispatch(UiAction::SelectBrush { id: presets[usize::from(!selected)] }); pump(300);
                        assert_eq!(row.has_css_class("selected-tool"), selected);
                        assert_eq!(row.height(), if height == 700. { 66 } else { 54 });
                        assert_eq!(preview.height(), 40);
                        assert_eq!((icon.width(), icon.height(), name.height()), (26, 26, 26));
                        let idle_cpu = [&row, &icon, &name].map(|widget| caption_background_color(&preview_background_node(widget)));
                        let idle_pixels = caption_settled_pixels(&d, &row, &icon, &name);
                        let frames = Rc::new(RefCell::new(Vec::<CaptionHoverFrame>::new()));
                        let phase = Rc::new(Cell::new("enter-row"));
                        let sampled = [row.clone(), icon.clone(), name.clone()];
                        let last = Rc::new(Cell::new(caption_background_color(&preview_background_node(&row))));
                        let clock = row.frame_clock().unwrap();
                        let signal = clock.connect_after_paint({
                            let frames = frames.clone(); let phase = phase.clone();
                            move |clock| {
                                let start = Instant::now();
                                let colors = sampled.each_ref().map(|widget| caption_background_color(&preview_background_node(widget)));
                                let changed = last.replace(colors[0]) != colors[0];
                                frames.borrow_mut().push(CaptionHoverFrame { time: clock.frame_time(), phase: phase.get(),
                                    colors, changed, timing: clock.current_timings(), sample_ms: start.elapsed().as_secs_f64() * 1000. });
                            }
                        });
                        for (label, target, at, wait) in [
                            ("enter-row", Some(&row), [0.5, 0.08], 260),
                            ("leave", None, [0.,0.], 40),
                            ("reenter-icon", Some(&icon), [0.5,0.5], 40),
                            ("move-name", Some(&name), [0.5,0.5], 40),
                            ("reverse-out", None, [0.,0.], 40),
                            ("reverse-in", Some(&name), [0.5,0.5], 260),
                        ] {
                            phase.set(label);
                            let point = target.map_or([1000.,800.], |widget| screen_point(widget, &d.w.window, at));
                            d.input.perform(serde_json::json!([{"point":point}])); pump(wait);
                        }
                        let hover_cpu = [&row, &icon, &name].map(|widget| caption_background_color(&preview_background_node(widget)));
                        let hover_pixels = caption_settled_pixels(&d, &row, &icon, &name);
                        if selected && level == layer_ui::Transparency::High {
                            d.capture_canvas(&format!("caption-hover-{theme:?}-{height}-{custom}.png"));
                        }
                        let mut pressed_cpu = None;
                        if selected && level == layer_ui::Transparency::High && height == 700. && !custom {
                            phase.set("pressed");
                            d.input.perform(serde_json::json!([{ "down":true }])); pump(260);
                            pressed_cpu = Some([&row, &icon, &name].map(|widget| caption_background_color(&preview_background_node(widget))));
                            d.capture_canvas(&format!("caption-pressed-{theme:?}.png"));
                            phase.set("released");
                            d.input.perform(serde_json::json!([{ "down":false }]));
                        }
                        phase.set("settle-out");
                        d.input.perform(serde_json::json!([{"point":[1000.,800.]}])); pump(280);
                        clock.disconnect(signal);
                        let frames = frames.borrow().clone();
                        let mut case_rgb = 0.0f32;
                        let mut case_alpha = 0.0f32;
                        for frame in &frames {
                            for color in &frame.colors[1..] {
                                for channel in 0..3 { case_rgb = case_rgb.max((frame.colors[0][channel] - color[channel]).abs()); }
                                case_alpha = case_alpha.max((color[3] - 0.2).abs());
                            }
                            case_alpha = case_alpha.max((frame.colors[0][3] - 1.).abs());
                        }
                        let palette = d.w.palette.get().unwrap();
                        let base = (if selected { palette.selection } else { palette.panel }).0.map(|channel| channel as f32 / 255.);
                        let foreground = palette.text.0.map(|channel| channel as f32 / 255.);
                        let mut case_role = 0.0f32;
                        for (colors, mix) in [(&idle_cpu, 0.), (&hover_cpu, 0.08)]
                            .into_iter().chain(pressed_cpu.as_ref().map(|colors| (colors, 0.16))) {
                            for color in colors { for channel in 0..3 {
                                case_role = case_role.max((color[channel] - (base[channel] * (1. - mix) + foreground[channel] * mix)).abs());
                            } }
                        }
                        max_role = max_role.max(case_role);
                        max_rgb = max_rgb.max(case_rgb); max_alpha = max_alpha.max(case_alpha);
                        let mut case_pixels = 0u8;
                        for pixels in [idle_pixels, hover_pixels] {
                            for color in &pixels[1..] { for channel in 0..3 { case_pixels = case_pixels.max(pixels[0][channel].abs_diff(color[channel])); } }
                        }
                        max_pixels = max_pixels.max(case_pixels);
                        let mut seen = std::collections::BTreeSet::new();
                        let mut phases = std::collections::BTreeMap::<&str, Vec<i64>>::new();
                        for frame in frames.iter().filter(|frame| frame.changed) {
                            let Some(timing) = frame.timing.as_ref().filter(|timing| timing.is_complete()) else { continue; };
                            let time = timing.presentation_time();
                            if time > 0 && seen.insert(time) { phases.entry(frame.phase).or_default().push(time); }
                        }
                        let intervals = phases.values_mut().flat_map(|times| {
                            times.sort_unstable();
                            times.windows(2).map(|pair| (pair[1] - pair[0]) as f64 / 1000.).collect::<Vec<_>>()
                        }).collect::<Vec<_>>();
                        let moving = seen.len();
                        reports.push(serde_json::json!({"theme":format!("{theme:?}"),"transparency":format!("{level:?}"),
                            "selected":selected,"height":row.height(),"custom_accent":custom,"max_rgb_error":case_rgb,
                            "pixel_error":case_pixels,"alpha_error":case_alpha,"role_error":case_role,"idle_pixels":idle_pixels,"hover_pixels":hover_pixels,
                            "idle_cpu":idle_cpu,"hover_cpu":hover_cpu,"pressed_cpu":pressed_cpu,"base_role_rgb":base,"foreground_role_rgb":foreground,
                            "moving_frames":moving,"moving_interval_ms":intervals,"frames":frames.iter().map(|frame| serde_json::json!({
                                "time":frame.time,"phase":frame.phase,"colors":frame.colors,"changed":frame.changed,"sample_ms":frame.sample_ms,
                                "presentation_time":frame.timing.as_ref().filter(|timing| timing.is_complete()).map(|timing| timing.presentation_time())
                            })).collect::<Vec<_>>() }));
                        std::fs::write(output.join("caption-hover.json"), serde_json::to_vec_pretty(&reports).unwrap()).unwrap();
                        for target in [&preview, &icon, &name, &row] {
                            d.w.dispatch(UiAction::SelectBrush { id: presets[1] }); pump(60);
                            let point = screen_point(target, &d.w.window, if target == &preview { [0.5,0.2] } else { [0.5,0.5] });
                            d.input.click(point);
                            assert_eq!(state(&d.w).brush.preset, presets[0]);
                        }
                    }
                }
            }
        }
    }
    assert!(max_rgb <= 3. / 255., "row/icon/name transient background RGB differ by{max_rgb}; inspect caption-hover.json");
    assert!(reports.iter().all(|report| report["moving_frames"].as_u64().unwrap() >= 4), "native hover records actual transient color motion");
    assert!(max_pixels <= 3, "settled visible row/caption colors differ by{max_pixels}levels");
    assert!(max_role <= 3. / 255., "idle/hover/pressed backgrounds differ from their palette roles:{max_role}");
    assert!(max_alpha <= 0.005, "opaque row/caption0.2alpha mismatch:{max_alpha}");
    assert_preview_caption_paint(&icon); assert_preview_caption_paint(&name);
    d.finish();
}

#[test]
#[ignore = "isolated native-input.js --native-test=native_panel_preview_input"]
fn native_panel_preview_input() {
    let mut d = Driver::new("art.capycanvas.PanelPreview");
    for panel in [Panel::Brushes, Panel::Adjustments] {
        restore(&d, WorkspacePreset::Illustrator);
        d.w.dispatch(UiAction::Invoke { command: CommandId::Brush });
        if panel == Panel::Adjustments {
            d.w.dispatch(UiAction::FilterPicker { action: layer_ui::FilterPickerAction::Category { category: Some("tone".into()) } });
        }
        d.w.dispatch(UiAction::MovePanel {
            panel, target: DockTarget::Float { position: [400., 180.] }, viewport: [1600., 1000.],
        });
        pump(300);
        let preset = state(&d.w).tool_set.subtools[0].preview.unwrap();
        let name = if panel == Panel::Brushes { format!("brush-{preset}") } else { "adjustment-brightness_contrast".into() };
        for theme in [Theme::Light, Theme::Dark] {
            d.w.dispatch(UiAction::SetTheme { theme: Some(theme) });
            let button = d.named(&name).downcast::<gtk::Button>().unwrap();
            let body = button.child().unwrap();
            let preview = body.first_child().unwrap();
            let caption = body.last_child().unwrap();
            for height in [700., 360., 700.] {
                let layout = state(&d.w).workspace.layout;
                let group = layout.panel_group(panel).unwrap();
                let bounds = layout.workspace(1600., 1000., layer_ui::HEADER_HEIGHT, layer_ui::STATUS_HEIGHT)
                    .groups.into_iter().find(|placement| placement.id == group).unwrap().bounds;
                let corner = [bounds.x + bounds.width, bounds.y + bounds.height];
                for (phase, position) in [(ContactPhase::Down, corner), (ContactPhase::Up, [corner[0], bounds.y + height])] {
                    d.w.dispatch(UiAction::ResizeFloating { group, edge: layer_ui::ResizeEdge::BottomRight, phase, position, viewport: [1600., 1000.] });
                }
                pump(250);
                let image = preview.compute_bounds(&body).unwrap();
                let text = caption.compute_bounds(&body).unwrap();
                assert!(text.y() >= 0. && text.y() + text.height() <= body.height() as f32 + 1.);
                if panel == Panel::Brushes {
                    assert_eq!(preview.height(), 40, "Compression preserves the brush preview");
                    assert_eq!(button.measure(gtk::Orientation::Vertical, button.width()).0, 54);
                    assert_eq!(button.measure(gtk::Orientation::Vertical, button.width()).1, 66);
                    assert_eq!(button.height(), if height == 360. { 54 } else { 66 });
                    assert_eq!(caption.height(), 26);
                    let icon = caption.first_child().unwrap();
                    let name = caption.last_child().unwrap();
                    assert_eq!((icon.width(), icon.height()), (26, 26));
                    assert_eq!(name.height(), 26);
                    assert_eq!(caption.opacity(), 1.);
                    assert_eq!(icon.opacity(), 1.);
                    assert_eq!(name.opacity(), 1.);
                    assert_preview_caption_paint(&icon);
                    assert_preview_caption_paint(&name);
                    if height == 360. {
                        assert!((image.y() + image.height() - text.y() - 12.).abs() <= 1.,
                            "compact caption overlaps the intact preview by12px");
                    } else {
                        assert!((text.y() - image.y() - image.height()).abs() <= 1.);
                    }
                    let other = state(&d.w).tool_set.subtools.iter().filter_map(|item| item.preview)
                        .find(|id| *id != preset).unwrap();
                    for target in [&preview, &icon, &name, button.upcast_ref()] {
                        d.w.dispatch(UiAction::SelectBrush { id: other }); pump(80);
                        let point = screen_point(target, &d.w.window, if target == &preview { [0.5, 0.2] } else { [0.5, 0.5] });
                        d.input.click(point);
                        assert_eq!(state(&d.w).brush.preset, preset, "every preview row surface selects its preset");
                    }
                }
                if panel == Panel::Adjustments {
                    assert!(body.is::<gtk::Box>(), "filter previews keep their independent box layout");
                    assert_eq!(preview.downcast_ref::<gtk::Picture>().unwrap().content_fit(), gtk::ContentFit::Contain);
                    assert!((text.y() - image.y() - image.height() - 4.).abs() <= 1.,
                        "filter captions stay4pxbelowpreview");
                }
                assert_eq!(button.upcast_ref::<gtk::Widget>(), &d.named(&name), "Resizing retains the button");
                d.capture_canvas(&format!("preview-{panel:?}-{theme:?}-{height}.png"));
                d.click(button.upcast_ref());
                if panel == Panel::Brushes { assert_eq!(state(&d.w).brush.preset, preset); }
                else { assert_eq!(state(&d.w).filter_picker.selected.as_deref(), Some("brightness_contrast")); }
            }
        }
    }
    d.finish();
}

fn sketch_group_variations(d: &mut Driver, theme: Theme) {
    restore(d, WorkspacePreset::Painter);
    for (command, group) in [
        (CommandId::DrawingBrush, layer_ui::ToolGroup::Pastel),
        (CommandId::Sculpt, layer_ui::ToolGroup::Liquify),
    ] {
        d.w.dispatch(UiAction::Invoke { command: CommandId::Lasso });
        pump(150);
        let id = state(&d.w).workspace.layout.header.entries().find(|entry|
            entry.item == HeaderItem::Tool { control: ToolbarControl::Command { command } }).unwrap().id;
        let anchor = DrawerAnchor::Header { id };
        let widget = anchor_widget(d, anchor);
        assert_group_marker(&widget, true);
        choose_group(d, anchor, group);
        d.click(&widget);
        let drawer = state(&d.w).customization.drawer.unwrap();
        let sets_panel = if command == CommandId::DrawingBrush { Panel::BrushSets } else { Panel::SculptSets };
        assert_eq!(drawer.columns, [vec![sets_panel], vec![Panel::Tools], vec![Panel::ToolSettings]]);
        let sets = d.named(&format!("drawer-panel-{sets_panel:?}"));
        let tools = d.named("drawer-panel-Tools");
        let settings = d.named("drawer-panel-ToolSettings");
        assert!(sets.is_mapped() && tools.is_mapped() && settings.is_mapped());
        assert!(sets.width() < tools.width());
        assert_eq!(tools.width(), settings.width());
        let preset = state(&d.w).tool_panels.tools.subtools.last().unwrap().preview.unwrap();
        d.click(&find_named(&tools, &format!("brush-{preset}")).unwrap());
        assert_eq!(state(&d.w).brush.preset, preset);
        assert_eq!(state(&d.w).customization.drawer.as_ref().unwrap().anchor, anchor);
        d.capture_canvas(&format!("sketch-{command:?}-{theme:?}.png"));
        d.click(&widget);
        assert!(state(&d.w).customization.drawer.is_none());
    }
    d.w.dispatch(UiAction::Invoke { command: CommandId::Brush });
    pump(150);
    let control = ToolbarControl::Command { command: CommandId::Select };
    let id = state(&d.w).workspace.layout.header.entries().find(|entry|
        entry.item == HeaderItem::Tool { control }).unwrap().id;
    let anchor = DrawerAnchor::Header { id };
    let widget = anchor_widget(d, anchor);
    assert_group_marker(&widget, true);
    let before = (state(&d.w).layer_tools.tool, state(&d.w).brush.preset);
    secondary_group_click(d, &widget);
    assert_eq!((state(&d.w).layer_tools.tool, state(&d.w).brush.preset), before);
    let menu = ui_session(&d.w).context_menu(ContextTarget::ToolVariants { anchor }).unwrap();
    let index = menu.sections[0].iter().position(|item| matches!(item.action,
        Some(UiAction::ChooseToolVariant { variant: ToolVariant::Command { command: CommandId::RectangleSelect }, .. }))).unwrap();
    choose_variant(d, anchor, index);
    d.header_icon(CommandId::Select, "rectangle-select");
    d.click(&widget);
    let drawer = state(&d.w).customization.drawer.unwrap();
    assert_eq!(drawer.columns, [vec![Panel::Tools], vec![Panel::ToolSettings]]);
    let tools = d.named("drawer-panel-Tools");
    assert_eq!(state(&d.w).tool_panels.tools.subtools.len(), SelectionTool::ALL.len());
    for item in state(&d.w).tool_panels.tools.subtools {
        assert!(mapped_label(&tools, &item.label).is_some());
    }
    d.capture_canvas(&format!("sketch-Select-{theme:?}.png"));
    d.click(&widget);
    assert!(state(&d.w).customization.drawer.is_none());
}
fn sketch_overflow_variations(d: &mut Driver, theme: Theme) {
    d.w.dispatch(HeaderAction::SetSize { size: HeaderSize::Large }.action());
    for _ in 0..20 {
        d.w.dispatch(HeaderAction::Add {
            zone: HeaderZone::Left, before: None,
            item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } },
        }.action());
    }
    pump(350);
    let model = state(&d.w).workspace.layout.header;
    let hidden = model.entries().find(|entry|
        matches!(entry.item, HeaderItem::Tool { control } if control.has_variants())
            && !d.named(&format!("header-item-{}", entry.id)).is_mapped()).unwrap();
    d.w.dispatch(UiAction::Invoke { command: CommandId::Lasso });
    pump(150);
    let zone = model.location(hidden.id).unwrap().0;
    d.click_name(&format!("header-overflow-{}", zone.index()));
    let row = d.named(&format!("header-overflow-item-{}", hidden.id));
    assert_group_marker(&row, true);
    let overflow = d.named("header-overflow-popup").downcast::<gtk::Popover>().unwrap();
    capture_popover(&overflow, d.input.dir.join(format!("sketch-overflow-{theme:?}.png")).to_str().unwrap());
    let top_left = screen_point(overflow.upcast_ref(), &d.w.window, [0., 0.]);
    let bottom_right = screen_point(overflow.upcast_ref(), &d.w.window, [1., 1.]);
    assert!(top_left[0] >= 0. && top_left[1] >= 0.
        && bottom_right[0] <= d.w.window.width() as f32
        && bottom_right[1] <= d.w.window.height() as f32);
    let marker = find_named(&row, "layer-tool-group-symbolic").unwrap();
    let label = descendant::<gtk::Label>(&row).unwrap();
    let label_bounds = label.compute_bounds(&row).unwrap();
    assert!(label_bounds.x() + label_bounds.width() <= marker.compute_bounds(&row).unwrap().x());
    d.input.click(painted_group_point(d, &row));
    assert!(!variant_context(d).is_visible());
    assert!(!overflow.is_mapped());
    assert!(ui_session(&d.w).command(CommandId::DrawingBrush).selected);
    assert!(state(&d.w).customization.drawer.is_none());
    d.click_name(&format!("header-overflow-{}", zone.index()));
    let row = d.named(&format!("header-overflow-item-{}", hidden.id));
    d.input.click(painted_group_point(d, &row));
    assert_eq!(state(&d.w).customization.drawer.as_ref().unwrap().anchor,
        DrawerAnchor::Header { id: hidden.id });
    assert!(!variant_context(d).is_visible());
    d.input.key(0xff1b);
    assert!(state(&d.w).customization.drawer.is_none());
    d.click_name(&format!("header-overflow-{}", zone.index()));
    let row = d.named(&format!("header-overflow-item-{}", hidden.id));
    let overflow = d.named("header-overflow-popup").downcast::<gtk::Popover>().unwrap();
    let before = (state(&d.w).layer_tools.tool, state(&d.w).brush.preset);
    secondary_group_click(d, &row);
    let context = variant_context(d);
    assert!(context.is_mapped());
    assert!(!overflow.is_mapped());
    assert_eq!((state(&d.w).layer_tools.tool, state(&d.w).brush.preset), before);
    capture_popover(&context, d.input.dir.join(format!("sketch-overflow-variants-{theme:?}.png")).to_str().unwrap());
    let anchor = DrawerAnchor::Header { id: hidden.id };
    let menu = ui_session(&d.w).context_menu(ContextTarget::ToolVariants { anchor }).unwrap();
    let index = menu.sections[0].iter().position(|item| matches!(item.action,
        Some(UiAction::ChooseToolVariant { variant: ToolVariant::BrushGroup { group: layer_ui::ToolGroup::Pastel }, .. }))).unwrap();
    choose_variant(d, anchor, index);
    assert_eq!(state(&d.w).brush.tool, layer_ui::ToolGroup::Pastel.tool());
    assert!(state(&d.w).customization.drawer.is_none());
    assert_eq!(state(&d.w).workspace.layout.header, model);
    assert!(find_named(&anchor_widget(d, anchor), "layer-pastel-symbolic").is_some());
    assert!(!context.is_mapped() && !overflow.is_mapped());
}

#[test]
#[ignore = "private Mutter: --native-test=native_toolbar_variations_overflow_input"]
fn native_toolbar_variations_overflow_input() {
    let mut d = Driver::new("art.capycanvas.ToolVariationsOverflow");
    for theme in [Theme::Light, Theme::Dark] {
        d.w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        restore(&d, WorkspacePreset::Painter);
        header_group_variations(&mut d, theme);
        sketch_overflow_variations(&mut d, theme);
    }
    d.finish();
}

fn variant_context(d: &Driver) -> gtk::Popover {
    d.w.popovers.borrow().iter().filter_map(|popup| popup.upgrade())
        .find(|popup| popup.has_css_class("panel-context-menu"))
        .unwrap()
}

fn choose_variant(d: &mut Driver, anchor: DrawerAnchor, index: usize) {
    let menu = ui_session(&d.w).context_menu(ContextTarget::ToolVariants { anchor }).unwrap();
    let label = menu.sections.iter().flatten().nth(index).unwrap().label.clone();
    let item = find_menu_item(variant_context(d).upcast_ref(), &label).unwrap();
    d.click(&item);
    assert!(!variant_context(d).is_visible());
}

#[test]
#[ignore = "private compositor: --native-test=native_one_finger_drag_tiles --native-storage; desktop viewport and theme external"]
fn native_one_finger_drag_tiles() {
    let mut d = Driver::new("art.capycanvas.OneFingerDragTiles");
    restore(&d, WorkspacePreset::Illustrator);
    let control = ToolbarControl::Command { command: CommandId::OneFingerDrag };
    let commands = state(&d.w).workspace.layout.panel(Panel::Commands).unwrap().tiles().to_vec();
    assert_eq!(commands[..2].iter().map(|tile| tile.control).collect::<Vec<_>>(), [control, ToolbarControl::Divider]);
    let paint = DrawerAnchor::Tile { panel: Panel::Commands, tile: commands[0].id };
    let theme = std::env::var("CAPY_NATIVE_TEST_THEME").unwrap_or_else(|_| "light".into());
    idle_paint(&d.w.window);
    if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
        d.input.perform(serde_json::json!([{ "capture": format!("paint-topbar-{theme}") }]));
    }
    d.click(&anchor_widget(&d, paint));
    until(|| variant_context(&d).is_mapped(), "the factory Paint tile opens its menu");
    idle_paint(&variant_context(&d));
    if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
        d.input.perform(serde_json::json!([{ "capture": format!("paint-finger-menu-{theme}") }]));
    }
    d.click_label("More Touch Settings…");
    until(|| ui_session(&d.w).preferences().is_some_and(|view| view.page == SettingsPage::Touch)
        && d.w.preferences.dialog.is_mapped(), "the Paint tile link opens Touch settings");
    d.w.dispatch(UiAction::CloseSettings);
    until(|| !d.w.preferences.dialog.is_mapped(), "Touch settings closes before customizing the title bar");
    d.edit();
    d.drop_component("tools", HeaderZone::Left);
    let add = |d: &mut Driver| {
        d.named("tool-search").downcast::<gtk::SearchEntry>().unwrap().set_text("One-finger drag");
        pump(250);
        d.click_name(&format!("tool-choice-{}", serde_json::to_string(&control).unwrap()));
        d.click_name("confirm-tools");
    };
    add(&mut d);
    d.click_name("header-edit-done");
    let header = state(&d.w).workspace.layout.header.entries().find(|entry| entry.item == HeaderItem::Tool { control }).unwrap().id;
    let first = state(&d.w).workspace.layout.panels.iter().find(|panel| panel.id == Panel::Toolbar).unwrap().tiles()[0].id;
    let button = d.named(&format!("tile-{first}"));
    secondary_group_click(&mut d, &button);
    d.click_label("Insert Tools…");
    add(&mut d);
    let tile = state(&d.w).workspace.layout.panel(Panel::Toolbar).unwrap().tiles().iter().find(|tile| tile.control == control).unwrap().id;
    let toolbar = DrawerAnchor::Tile { panel: Panel::Toolbar, tile };
    let customization_only = |d: &Driver, name: &str| {
        let popup = variant_context(d);
        idle_paint(&popup);
        for label in ["Auto", "Draw", "Move canvas", "Off", "More Touch Settings…"] {
            assert!(find_menu_item(popup.upcast_ref(), label).is_none(), "{name} customization omits {label}");
        }
        assert!(find_menu_item(popup.upcast_ref(), if name == "header" { "Customize Title Bar…" } else { "Remove Tool" }).is_some());
    };
    for (size, style) in [(HeaderSize::Small, TileStyle::Small), (HeaderSize::Medium, TileStyle::Medium), (HeaderSize::Large, TileStyle::Large)] {
        d.w.dispatch(HeaderAction::SetSize { size }.action());
        d.w.dispatch(UiAction::Customize { action: CustomizationAction::SetTileStyle { panel: Panel::Toolbar, style } });
        pump(250);
        for (name, anchor) in [("header", DrawerAnchor::Header { id: header }), ("toolbar", toolbar)] {
            for (index, mode) in layer_ui::FingerDrawing::ALL.into_iter().enumerate() {
                let widget = anchor_widget(&d, anchor);
                d.click(&widget);
                until(|| variant_context(&d).is_mapped(), "primary press opens the finger menu");
                let popup = variant_context(&d);
                idle_paint(&popup);
                let first = find_menu_item(popup.upcast_ref(), "Auto").unwrap();
                assert!(first.is_mapped() && first.width() > 0 && first.height() > 0, "the painted menu row has an allocation");
                assert!(screen_point(&first, &d.w.window, [0.5, 0.])[1] >= screen_point(&widget, &d.w.window, [0.5, 1.])[1], "primary menu rows open beneath their tile");
                let menu = ui_session(&d.w).context_menu(ContextTarget::ToolVariants { anchor }).unwrap();
                assert_eq!(menu.sections.iter().map(|section| section.iter().map(|item| item.label.as_str()).collect::<Vec<_>>()).collect::<Vec<_>>(),
                    [vec!["Auto", "Draw", "Move canvas", "Off"], vec!["More Touch Settings…"]]);
                assert_eq!(menu.sections[0].iter().filter(|item| item.selected == Some(true)).count(), 1);
                choose_variant(&mut d, anchor, index);
                assert_eq!(state(&d.w).settings.finger_drawing, mode);
                assert!(find_named(&anchor_widget(&d, anchor), "layer-finger-draw-symbolic").is_some(), "{name} keeps one icon in {mode:?}");
                assert!(find_named(&anchor_widget(&d, paint), "layer-finger-draw-symbolic").is_some(), "the factory Paint tile keeps one icon in {mode:?}");
                d.click(&anchor_widget(&d, anchor));
                until(|| variant_context(&d).is_mapped(), "the chosen mode reopens checked");
                idle_paint(&variant_context(&d));
                if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
                    let theme = std::env::var("CAPY_NATIVE_TEST_THEME").unwrap();
                    d.input.perform(serde_json::json!([{ "capture": format!("finger-tiles-{theme}-{size:?}-{name}-{mode:?}").to_lowercase() }]));
                }
                d.input.key(0xff1b);
            }
            let widget = anchor_widget(&d, anchor);
            secondary_group_click(&mut d, &widget);
            customization_only(&d, name);
            if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
                let theme = std::env::var("CAPY_NATIVE_TEST_THEME").unwrap();
                d.input.perform(serde_json::json!([{ "capture": format!("finger-context-{theme}-{size:?}-{name}").to_lowercase() }]));
            }
            d.input.key(0xff1b);
            let point = d.point(&widget);
            let hold = gtk::Settings::default().unwrap().gtk_long_press_time() + 100;
            d.input.perform(serde_json::json!([{"touch":"down","point":point},{"wait_ms":hold},{"touch":"up"}]));
            until(|| variant_context(&d).is_mapped(), "touch hold opens customization");
            customization_only(&d, name);
            if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
                let theme = std::env::var("CAPY_NATIVE_TEST_THEME").unwrap();
                d.input.perform(serde_json::json!([{ "capture": format!("finger-held-context-{theme}-{size:?}-{name}").to_lowercase() }]));
            }
            d.input.key(0xff1b);
        }
        if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
            let theme = std::env::var("CAPY_NATIVE_TEST_THEME").unwrap();
            d.input.perform(serde_json::json!([{ "capture": format!("finger-titlebar-{theme}-{size:?}").to_lowercase() }]));
        }
    }
    d.finish();
}

#[test]
#[ignore = "private Mutter: --native-test=native_toolbar_variations_input"]
fn native_toolbar_variations_input() {
    let mut d = Driver::new("art.capycanvas.ToolVariations");
    for theme in [Theme::Light, Theme::Dark] {
        d.w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        for (preset, slot) in [
            (WorkspacePreset::Photographer, ToolSlotId::Drawing),
            (WorkspacePreset::Illustrator, ToolSlotId::ManualSelection),
        ] {
            restore(&d, preset);
            assert_toolbar_markers(&d);
            let anchor = slot_anchor(&d, slot);
            let DrawerAnchor::Tile { panel, tile } = anchor else { unreachable!() };
            let name = format!("tile-{tile}");
            let button = d.named(&name);
            let panels = state(&d.w).workspace.layout.panels;
            let history = ui_session_mut(&d.w).capture_workspace().unwrap().history.head.generation;
            let revision = ui_session(&d.w).engine().document().revision;
            d.w.dispatch(UiAction::Invoke { command: if slot == ToolSlotId::Drawing {
                CommandId::Lasso
            } else { CommandId::Brush } });
            pump(150);
            assert_triangle_activation(&mut d, &button, anchor);
            secondary_group_click(&mut d, &button);
            assert!(variant_context(&d).is_visible());
            let icons = descendants::<gtk::Image>(variant_context(&d).upcast_ref())
                .into_iter().filter(|image| crate::icons::name(image).is_some_and(|name| name.starts_with("layer-")))
                .collect::<Vec<_>>();
            assert!(!icons.is_empty() && icons.iter().all(|image| image.is_visible() && image.paintable().is_some_and(|paintable| paintable.is::<gtk::Svg>())));
            capture_popover(&variant_context(&d), d.input.dir.join(format!("tool-variations-menu-{preset:?}-{theme:?}.png")).to_str().unwrap());
            let menu = ui_session(&d.w).context_menu(ContextTarget::ToolVariants { anchor }).unwrap();
            assert!(menu.sections.iter().flatten().all(|row| row.icon.is_some()));
            choose_variant(&mut d, anchor, 1);
            assert!(state(&d.w).customization.drawer.is_none());
            assert_eq!(state(&d.w).workspace.layout.panels, panels);
            assert_eq!(ui_session_mut(&d.w).capture_workspace().unwrap().history.head.generation, history);
            assert_eq!(ui_session(&d.w).engine().document().revision, revision);
            assert_eq!(d.named(&name), button, "variant switches retain the native tile");
            let view = ui_session(&d.w).panel_view(panel).unwrap();
            let choice = &view.tiles.iter().find(|view| view.id == Some(tile)).unwrap().choice;
            let icon = descendant::<gtk::Image>(&button).unwrap();
            assert_eq!(crate::icons::name(&icon).as_deref(), Some(format!("layer-{}-symbolic", choice.icon).as_str()));
            assert!(choice.selected);
            d.click(&button);
            assert_eq!(state(&d.w).customization.drawer.as_ref().unwrap().anchor, anchor);
            d.capture_canvas(&format!("tool-variations-drawer-{preset:?}-{theme:?}.png"));
            let drawer = d.named("drawer-panel-Brushes");
            let sibling = mapped_label(&drawer, &menu.sections[0][0].label).unwrap();
            d.click(&sibling);
            assert_eq!(state(&d.w).customization.drawer.as_ref().unwrap().anchor, anchor);
            secondary_group_click(&mut d, &button);
            choose_variant(&mut d, anchor, 0);
            assert_eq!(state(&d.w).customization.drawer.as_ref().unwrap().anchor, anchor);
            d.click(&button);
            assert!(state(&d.w).customization.drawer.is_none());
            pump(350);
            let p = d.point(&button);
            d.input.perform(serde_json::json!([
                {"point":p},{"button":273,"down":true},{"button":273,"down":false}
            ]));
            assert!(variant_context(&d).is_visible());
            assert!(find_menu_item(variant_context(&d).upcast_ref(), "Remove Tool").is_some());
            d.input.key(0xff1b);
            let button = button.clone().downcast::<gtk::Button>().unwrap();
            assert!(button.grab_focus());
            d.input.key(0xff67);
            assert!(variant_context(&d).is_visible(), "keyboard context action");
            d.input.key(0xff1b);
            assert!(button.has_focus(), "context menu restores its invoking button");
            for device in ["mouse", "touch"] {
                d.input.perform(serde_json::json!([
                    contact(device,"down",p),{"wait_ms":800},contact(device,"up",p)
                ]));
                assert_eq!(variant_context(&d).is_visible(), device == "touch");
                assert!(state(&d.w).customization.drawer.is_none(), "hold release must not click");
                if device == "touch" { d.input.key(0xff1b); }
            }
            d.capture_canvas(&format!("tool-variations-{preset:?}-{theme:?}.png"));
            d.w.dispatch(UiAction::Customize { action: CustomizationAction::SetTileStyle {
                panel, style: TileStyle::MediumLabeled,
            }});
            d.w.dispatch(UiAction::MovePanel {
                panel,
                target: DockTarget::Float { position: [250., 180.] },
                viewport: [d.w.surface.width() as f32, d.w.surface.height() as f32],
            });
            pump(350);
            let floating = d.named(&name);
            secondary_group_click(&mut d, &floating);
            assert!(variant_context(&d).is_visible(), "labeled floating variation menu");
            choose_variant(&mut d, anchor, 1);
            d.capture_canvas(&format!("tool-variations-floating-{preset:?}-{theme:?}.png"));
            if preset == WorkspacePreset::Photographer {
                let control = ToolbarControl::ToolSlot { slot: ToolSlotId::Drawing };
                d.w.dispatch(HeaderAction::Add {
                    zone: HeaderZone::Left,
                    before: None,
                    item: HeaderItem::Tool { control },
                }.action());
                pump(250);
                let header = d.named(&d.header_tool(control));
                let id = state(&d.w).workspace.layout.header.entries()
                    .find(|entry| entry.item == HeaderItem::Tool { control }).unwrap().id;
                let anchor = DrawerAnchor::Header { id };
                secondary_group_click(&mut d, &header);
                assert!(variant_context(&d).is_visible());
                choose_variant(&mut d, anchor, 2);
                let view = ui_session(&d.w).header_view_with(None);
                let item = view.items.iter().find(|item| item.id == id).unwrap();
                assert!(item.selected && item.has_variants);
                let icon = descendant::<gtk::Image>(&header).unwrap();
                assert_eq!(crate::icons::name(&icon).as_deref(), Some(format!("layer-{}-symbolic", item.icon).as_str()));
                d.click(&header);
                assert_eq!(state(&d.w).customization.drawer.as_ref().unwrap().anchor, anchor);
                d.click(&header);
                assert!(state(&d.w).customization.drawer.is_none());
                pump(350);
                for (slot, index) in [(ToolSlotId::Healing, 1), (ToolSlotId::PhotoFill, 4)] {
                    let anchor = slot_anchor(&d, slot);
                    let DrawerAnchor::Tile { tile, .. } = anchor else { unreachable!() };
                    let opener = d.named(&format!("tile-{tile}"));
                    d.click(&opener);
                    d.click(&opener);
                    assert_eq!(state(&d.w).customization.drawer.as_ref().unwrap().anchor, anchor);
                    let menu = ui_session(&d.w).context_menu(ContextTarget::ToolVariants { anchor }).unwrap();
                    let tool_set = state(&d.w).tool_set;
                    let docked = if tool_set.groups.is_empty() { &tool_set.subtools } else { &tool_set.groups };
                    assert_eq!(docked.iter().map(|item| item.label.as_ref()).collect::<Vec<_>>(),
                        menu.sections[0].iter()
                            .map(|item| item.label.as_str()).collect::<Vec<_>>());
                    let label = &menu.sections[0][index].label;
                    let drawer = d.named("drawer-panel-Brushes");
                    d.click(&mapped_label(&drawer, label).unwrap());
                    assert_eq!(state(&d.w).customization.drawer.as_ref().unwrap().anchor, anchor);
                    d.click(&opener);
                    assert!(state(&d.w).customization.drawer.is_none());
                    pump(350);
                }
            }
        }
        paint_category_variations(&mut d, theme);
        paint_slot_variations(&mut d, theme);
        sketch_group_variations(&mut d, theme);
    }
    d.finish();
}
#[test]
#[ignore = "private Mutter: --native-test=native_paint_toolbar_variations_input"]
fn native_paint_toolbar_variations_input() {
    let mut d = Driver::new("art.capycanvas.PaintToolVariations");
    for theme in [Theme::Light, Theme::Dark] {
        d.w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        paint_category_variations(&mut d, theme);
        paint_slot_variations(&mut d, theme);
        paint_blend_variations(&mut d, theme);
        paint_direct_presets(&mut d, theme);
        paint_retouch_variations(&mut d, theme);
        paint_leaf_tools(&mut d, theme);
    }
    d.finish();
}

pub(super) fn drag(d: &mut Driver, device: &str, a: [f32; 2], b: [f32; 2], held: bool) {
    if device == "pen" {
        d.input
            .perform(serde_json::json!([contact(device, "move", a)]));
    }
    d.input.perform(serde_json::json!([
        contact(device, "down", a),
        {"wait_ms":if held {800} else {0}},
        contact(device, "move", b),
        contact(device, "up", b)
    ]));
    if device == "pen" {
        d.input.perform(serde_json::json!([{"pen":"leave"}]));
    }
}

fn slider_gestures(d: &mut Driver, devices: &[&str]) {
    let size = component_id(d, ToolbarControl::BrushSizeSlider);
    let strength = component_id(d, ToolbarControl::BrushStrengthSlider);
    let initial = state(&d.w).workspace;
    for &device in devices {
        for (id, action) in [
            (size, UiAction::SetBrushSize { value: 5. }),
            (strength, UiAction::SetBrushStrength { value: 0.1 }),
        ] {
            d.w.dispatch(action);
            pump(50);
            let scale = d.named(&format!("component-slider-{id}"));
            let b = scale.compute_bounds(&d.w.window).unwrap();
            let vertical = scale
                .clone()
                .downcast::<gtk::Scale>()
                .unwrap()
                .orientation()
                == gtk::Orientation::Vertical;
            let (a, z) = if vertical {
                (
                    [b.x() + b.width() / 2., b.y() + b.height() * 0.75],
                    [b.x() + b.width() / 2., b.y() + b.height() * 0.2],
                )
            } else {
                (
                    [b.x() + b.width() * 0.25, b.y() + b.height() / 2.],
                    [b.x() + b.width() * 0.8, b.y() + b.height() / 2.],
                )
            };
            drag(d, device, a, z, false);
            let current = state(&d.w);
            assert_eq!(
                current.workspace, initial,
                "{device}: sliders cannot reorder"
            );
            assert!(
                if id == size {
                    current.brush.diameter > 5.
                } else {
                    current.tool_settings.iter().any(|f| f.id == "flow" && f.value > 0.1)
                },
                "{device}: immediate native slider edit"
            );
            assert_eq!(
                d.named(&format!("component-slider-{id}")),
                scale,
                "retained native slider"
            );
            drag(d, device, z, a, true);
            assert!(
                !d.w.popovers
                    .borrow()
                    .iter()
                    .filter_map(|p| p.upgrade())
                    .any(|p| p.has_css_class("panel-context-menu") && p.is_visible()),
                "{device}: track hold is not a context/reorder gesture"
            );
            assert!(d.w.workspace_drag.borrow().is_none());
        }
        assert_eq!(state(&d.w).workspace, initial);
        // The value cap requires a hold with all three devices.
        let before = state(&d.w).workspace;
        let handle = d.named(&format!("tile-{strength}"));
        let target = d.named(&format!("tile-{size}"));
        let a = d.point(&handle);
        let b = d.point(&target);
        drag(d, device, a, b, false);
        assert_eq!(
            state(&d.w).workspace,
            before,
            "quick cap movement must not reorder"
        );
        drag(d, device, a, b, true);
        assert_ne!(
            state(&d.w).workspace,
            before,
            "{device}: held component cap"
        );
        d.w.dispatch(UiAction::Invoke {
            command: CommandId::UndoWorkspace,
        });
        pump(150);
        assert_eq!(state(&d.w).workspace, before, "one-step undo");
    }
}

#[test]
#[ignore = "private Mutter: --native-test=native_toolbar_added_sliders_input"]
fn native_toolbar_added_sliders_input() {
    let mut d = Driver::new("art.capycanvas.AddedToolbarSliders");
    for theme in [Theme::Light, Theme::Dark] {
        d.w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        restore(&d, WorkspacePreset::Illustrator);
        let before = state(&d.w).workspace.layout.panel(Panel::Toolbar).unwrap().tiles()[0].id;
        d.w.dispatch(UiAction::Customize {
            action: CustomizationAction::InsertTools { panel: Panel::Toolbar, before: Some(before) },
        });
        pump(250);
        d.named("tool-search").downcast::<gtk::SearchEntry>().unwrap().set_text("slider");
        pump(300);
        for control in [ToolbarControl::BrushSizeSlider, ToolbarControl::BrushStrengthSlider] {
            d.click_name(&format!("tool-choice-{}", serde_json::to_string(&control).unwrap()));
        }
        d.click_name("confirm-tools");
        pump(300);
        assert!(state(&d.w).customization.picker.is_none());
        let panels = state(&d.w).workspace.layout.panels;
        let generation = ui_session_mut(&d.w).capture_workspace().unwrap().history.head.generation;
        for device in ["mouse", "touch"] {
            for control in [ToolbarControl::BrushSizeSlider, ToolbarControl::BrushStrengthSlider] {
                let binding = control.slider().unwrap();
                d.w.dispatch(binding.action(if control == ToolbarControl::BrushSizeSlider { 5. } else { 0.1 }));
                pump(50);
                let id = component_id(&d, control);
                let scale = d.named(&format!("component-slider-{id}")).downcast::<gtk::Scale>().unwrap();
                let point = screen_point(scale.upcast_ref(), &d.w.window,
                    if scale.orientation() == gtk::Orientation::Vertical { [0.5, 0.25] } else { [0.75, 0.5] });
                drag(&mut d, device, point, point, false);
                let current = binding.field(&state(&d.w)).unwrap().value;
                assert!(current > if control == ToolbarControl::BrushSizeSlider { 5. } else { 0.1 },
                    "{device}/{control:?}: tapping updates the brush");
                assert!(d.named("brush-slider-preview").is_mapped(), "tap retains the preview");
                d.input.key(0xff1b);
                let end = screen_point(scale.upcast_ref(), &d.w.window,
                    if scale.orientation() == gtk::Orientation::Vertical { [0.5, 0.75] } else { [0.25, 0.5] });
                drag(&mut d, device, point, end, false);
                assert!(binding.field(&state(&d.w)).unwrap().value < current,
                    "{device}/{control:?}: dragging updates the brush");
                assert!(!find_named(d.w.window.upcast_ref(), "brush-slider-preview").is_some_and(|p| p.is_mapped()),
                    "drag release closes the preview");
                assert_eq!(d.named(&format!("component-slider-{id}")), scale.upcast::<gtk::Widget>());
                assert_eq!(state(&d.w).workspace.layout.panels, panels, "value changes preserve the toolbar");
                assert_eq!(ui_session_mut(&d.w).capture_workspace().unwrap().history.head.generation, generation,
                    "value changes preserve workspace history");
            }
        }
        d.capture_canvas(&format!("added-sliders-{theme:?}.png"));
    }
    d.finish();
}

#[test]
#[ignore = "private Mutter: --native-test=native_toolbar_components_input"]
fn native_toolbar_components_input() {
    let mut d = Driver::new("art.capycanvas.ToolbarComponents");
    for theme in [Theme::Light, Theme::Dark] {
        d.w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        restore(&d, WorkspacePreset::Painter);
        let size = component_id(&d, ToolbarControl::BrushSizeSlider);
        slider_gestures(&mut d, &["mouse", "touch"]);
        slider_preview_gestures(&mut d, &["mouse", "touch"]);
        d.capture_canvas(&format!("sketch-{theme:?}.png"));

        // Every size style supports a vertical slider and a floating toolbar.
        for style in [
            TileStyle::Small,
            TileStyle::Medium,
            TileStyle::Large,
            TileStyle::MediumLabeled,
            TileStyle::Labeled,
        ] {
            d.w.dispatch(UiAction::Customize {
                action: CustomizationAction::SetTileStyle {
                    panel: brush_panel(&d),
                    style,
                },
            });
            d.w.dispatch(UiAction::MovePanel {
                panel: brush_panel(&d),
                target: DockTarget::Edge {
                    edge: Edge::Left,
                    outer: false,
                },
                viewport: [d.w.surface.width() as f32, d.w.surface.height() as f32],
            });
            pump(200);
            let scale = d
                .named(&format!("component-slider-{size}"))
                .downcast::<gtk::Scale>()
                .unwrap();
            assert_eq!(scale.orientation(), gtk::Orientation::Vertical);
            assert!(scale.is_inverted());
            d.w.dispatch(UiAction::SetBrushSize { value: 2047.9 });
            pump(80);
            assert!(
                find_named(
                    &d.w.surface.clone().upcast(),
                    &format!("component-value-{size}")
                )
                .is_none()
            );
            let b = scale.compute_bounds(&d.w.window).unwrap();
            drag(
                &mut d,
                "mouse",
                [b.x() + b.width() / 2., b.y() + b.height() * 0.8],
                [b.x() + b.width() / 2., b.y() + b.height() * 0.2],
                false,
            );
            assert!(state(&d.w).brush.diameter > 24.);
        }
        d.w.dispatch(UiAction::MovePanel {
            panel: brush_panel(&d),
            target: DockTarget::Float {
                position: [200., 250.],
            },
            viewport: [d.w.surface.width() as f32, d.w.surface.height() as f32],
        });
        pump(250);
        assert!(d.named(&format!("component-slider-{size}")).is_mapped());
        d.capture_canvas(&format!("floating-sliders-{theme:?}.png"));

        restore(&d, WorkspacePreset::Photographer);
        let options = component_id(&d, ToolbarControl::TOOL_OPTIONS);
        let top = state(&d.w).workspace.layout.workspace(
            d.w.surface.width() as f32,
            d.w.surface.height() as f32,
            0.,
            0.,
        );
        let canvas = top.work_area;
        let root = d
            .named(&format!("tile-{options}"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        assert!(root.width() > 400, "Photo options fill remaining width");
        for command in [
            CommandId::Brush,
            CommandId::Fill,
            CommandId::RectangleSelect,
            CommandId::Gradient,
            CommandId::Move,
        ] {
            d.w.dispatch(UiAction::Invoke { command });
            pump(120);
            assert_eq!(
                root,
                d.named(&format!("tile-{options}"))
                    .parent()
                    .unwrap()
                    .parent()
                    .unwrap()
            );
            let now = state(&d.w).workspace.layout.workspace(
                d.w.surface.width() as f32,
                d.w.surface.height() as f32,
                0.,
                0.,
            );
            assert_eq!(now.work_area, canvas, "tool switches do not resize canvas");
        }
        d.w.dispatch(UiAction::Invoke {
            command: CommandId::Fill,
        });
        pump(150);
        let number = d.named("toolbar-setting-tolerance");
        assert!(number.is_mapped());
        let scale = descendant::<gtk::Scale>(&number).unwrap();
        let bounds = scale.compute_bounds(&d.w.window).unwrap();
        drag(
            &mut d,
            "mouse",
            [
                bounds.x() + bounds.width() * 0.2,
                bounds.y() + bounds.height() / 2.,
            ],
            [
                bounds.x() + bounds.width() * 0.7,
                bounds.y() + bounds.height() / 2.,
            ],
            false,
        );
        assert!(
            state(&d.w)
                .tool_settings
                .iter()
                .find(|f| f.id == "tolerance")
                .unwrap()
                .value
                > 0.4
        );
        d.number(&number, "17");
        assert_eq!(
            state(&d.w)
                .tool_settings
                .iter()
                .find(|f| f.id == "tolerance")
                .unwrap()
                .value,
            0.17
        );
        d.capture_canvas(&format!("photo-fill-{theme:?}.png"));
        d.click_name(&format!("tile-{options}"));
        assert!(state(&d.w).customization.drawer.is_some());
        assert!(d.named("drawer-panel-ToolSettings").is_mapped());
        d.capture_canvas(&format!("photo-overflow-{theme:?}.png"));
        d.click_name(&format!("tile-{options}"));
        assert!(state(&d.w).customization.drawer.is_none());

        // Native choices dispatch through the same contextual action binding.
        d.w.dispatch(UiAction::Invoke {
            command: CommandId::RectangleSelect,
        });
        d.w.dispatch(UiAction::Invoke {
            command: CommandId::SelectionNew,
        });
        pump(150);
        d.click_name("toolbar-segment-selection-mode-1");
        assert!(
            state(&d.w)
                .commands
                .iter()
                .any(|c| c.id == CommandId::SelectionAdd && c.selected)
        );

        d.w.dispatch(UiAction::Invoke {
            command: CommandId::Eyedropper,
        });
        pump(150);
        d.w.dispatch(UiAction::Layer {
            action: LayerAction::Tool {
                tool: LayerCanvasTool::PickVisible,
            },
        });
        d.w.dispatch(UiAction::SetColorSampleSize { width: 1 });
        pump(100);
        d.click_name("toolbar-choice-sample-size");
        d.input.key(0xff54);
        d.input.key(0xff0d);
        let view = state(&d.w);
        assert_eq!(
            (view.color_picker.layer, view.color_picker.sample_width),
            (false, 5),
            "sample source and size are independent"
        );
        d.click_name("toolbar-choice-variant");
        d.input.key(0xff54);
        d.input.key(0xff0d);
        let view = state(&d.w);
        assert_eq!(view.layer_tools.tool, LayerCanvasTool::PickLayer);
        assert_eq!(view.color_picker.sample_width, 5);
        d.click_name("toolbar-choice-variant");
        d.capture_canvas(&format!("eyedropper-menu-{theme:?}.png"));
        d.input.key(0xff1b);
        d.input.key(0xff1b);

        // Actual canvas content enables a transform. Completion actions stay
        // at the start of the bar, and both exit the active operation.
        d.w.dispatch(UiAction::Invoke {
            command: CommandId::Brush,
        });
        d.w.dispatch(UiAction::SetBrushSize { value: 12. });
        let a = d.point(d.w.area.upcast_ref());
        drag(&mut d, "mouse", a, [a[0] + 60., a[1] + 30.], false);
        for command in [CommandId::CancelTransform, CommandId::ApplyTransform] {
            d.w.dispatch(UiAction::Invoke {
                command: CommandId::ScaleRotate,
            });
            pump(200);
            assert!(state(&d.w).toolbar_context().operation);
            d.click_name(&format!("toolbar-action-{command:?}"));
            assert!(!state(&d.w).toolbar_context().operation);
        }

        // Vertical options expose individual controls as well as the full drawer.
        d.w.dispatch(UiAction::Invoke {
            command: CommandId::Brush,
        });
        d.w.dispatch(UiAction::MovePanel {
            panel: Panel::Commands,
            target: DockTarget::Edge {
                edge: Edge::Left,
                outer: false,
            },
            viewport: [d.w.surface.width() as f32, d.w.surface.height() as f32],
        });
        pump(200);
        assert!(d.named("toolbar-setting-size").is_mapped());
        assert!(d.named("toolbar-choice-tool").is_mapped());
        let number = d.named("toolbar-setting-size");
        d.click(&find_css(&number, "number-value").unwrap());
        let popup = descendant::<gtk::Popover>(&number).unwrap();
        d.number(&popup.child().unwrap(), "51");
        d.input.key(0xff1b);
        assert_eq!(state(&d.w).brush.diameter, 51.);
        d.capture_canvas(&format!("vertical-options-{theme:?}.png"));
        d.click_name(&format!("tile-{options}"));
        assert!(state(&d.w).customization.drawer.is_some());
        assert!(d.named("drawer-panel-ToolSettings").is_mapped());
        d.click_name(&format!("tile-{options}"));
    }
    d.finish();
}

#[test]
#[ignore = "private Mutter: --native-test=native_toolbar_components_pen_input --tablet"]
fn native_toolbar_components_pen_input() {
    // The proxy tests real GDK tablet contacts but cannot authorize native
    // popup grabs. Popup/keyboard journeys run separately without the proxy.
    let mut d = Driver::new("art.capycanvas.ToolbarComponentsPen");
    for theme in [Theme::Light, Theme::Dark] {
        d.w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        restore(&d, WorkspacePreset::Painter);
        slider_gestures(&mut d, &["pen"]);
        slider_preview_gestures(&mut d, &["pen"]);
        slider_preview_placement(&mut d, &["pen"]);
    }
    d.finish();
}

#[test]
#[ignore = "680x500 private Mutter: --native-test=native_toolbar_components_narrow_input"]
fn native_toolbar_components_narrow_input() {
    let mut d = Driver::new("art.capycanvas.ToolbarComponentsNarrow");
    restore(&d, WorkspacePreset::Photographer);
    d.w.dispatch(UiAction::Invoke {
        command: CommandId::Fill,
    });
    pump(200);
    let options = component_id(&d, ToolbarControl::TOOL_OPTIONS);
    assert!(d.named(&format!("tile-{options}")).is_mapped());
    assert!(
        !d.named("toolbar-setting-tolerance").is_mapped(),
        "narrow options overflow instead of clipping editors"
    );
    d.click_name(&format!("tile-{options}"));
    assert!(d.named("drawer-panel-ToolSettings").is_mapped());
    crate::capture(
        &d.w,
        d.input.dir.join("narrow-options.png").to_str().unwrap(),
    );
    d.click_name(&format!("tile-{options}"));
    assert!(state(&d.w).customization.drawer.is_none());
    d.finish();
}

#[test]
#[ignore = "private Mutter: --native-test=native_toolbar_components_drawer_input"]
fn native_toolbar_components_drawer_input() {
    let mut d = Driver::new("art.capycanvas.ToolbarComponentsDrawer");
    restore(&d, WorkspacePreset::Painter);
    d.w.dispatch(UiAction::MovePanel {
        panel: brush_panel(&d),
        target: DockTarget::Edge {
            edge: Edge::Right,
            outer: false,
        },
        viewport: [d.w.surface.width() as f32, d.w.surface.height() as f32],
    });
    let group = state(&d.w)
        .workspace
        .layout
        .panel_group(brush_panel(&d))
        .unwrap();
    // Standalone toolbars deliberately cannot collapse. A tab group containing
    // ordinary content exercises the supported retained toolbar drawer path.
    d.w.dispatch(UiAction::Customize {
        action: CustomizationAction::SetPanelVisible {
            panel: Panel::Color,
            visible: true,
        },
    });
    d.w.dispatch(UiAction::MovePanel {
        panel: Panel::Color,
        target: DockTarget::Tab { group, index: None },
        viewport: [d.w.surface.width() as f32, d.w.surface.height() as f32],
    });
    d.w.dispatch(UiAction::SelectPanelTab {
        group,
        panel: brush_panel(&d),
    });
    d.w.dispatch(UiAction::Customize {
        action: CustomizationAction::SetColumnCollapsed {
            group,
            collapsed: true,
        },
    });
    let column = state(&d.w)
        .workspace
        .layout
        .collapsed_column_for_group(group)
        .unwrap();
    d.w.dispatch(UiAction::Customize {
        action: CustomizationAction::SetColumnDrawers {
            column,
            drawers: true,
        },
    });
    pump(200);
    let size = component_id(&d, ToolbarControl::BrushSizeSlider);
    d.click_name(&format!("column-icon-{:?}", brush_panel(&d)));
    let body = d.named(&format!("drawer-panel-{:?}", brush_panel(&d)));
    let scale = find_named(&body, &format!("component-slider-{size}")).unwrap();
    assert!(scale.is_mapped());
    for device in ["mouse", "touch"] {
        d.w.dispatch(UiAction::SetBrushSize { value: 4. });
        pump(100);
        let b = scale.compute_bounds(&d.w.window).unwrap();
        let x = b.x() + b.width() / 2.;
        drag(
            &mut d,
            device,
            [x, b.y() + b.height() * 0.8],
            [x, b.y() + b.height() * 0.2],
            false,
        );
        assert!(state(&d.w).brush.diameter > 4.);
        assert!(d.w.workspace_drag.borrow().is_none());
    }
    d.click_name(&format!("column-icon-{:?}", brush_panel(&d)));
    assert!(state(&d.w).customization.column_drawers.is_empty());
    d.finish();
}

fn brush_panel(d: &Driver) -> Panel {
    state(&d.w)
        .workspace
        .layout
        .panels
        .iter()
        .find(|p| {
            p.tiles()
                .iter()
                .any(|t| t.control == ToolbarControl::BrushSizeSlider)
        })
        .unwrap()
        .id
}

#[test]
#[ignore = "private Mutter: --native-test=native_toolbar_options_presentation_input"]
fn native_toolbar_options_presentation_input() {
    let mut d = Driver::new("art.capycanvas.OptionsPresentation");
    restore(&d, WorkspacePreset::Photographer);
    let options = component_id(&d, ToolbarControl::TOOL_OPTIONS);
    d.w.dispatch(UiAction::Invoke {
        command: CommandId::Ruler,
    });
    pump(150);
    for command in [CommandId::ShowRulers, CommandId::SnapRulers] {
        let tile = d.named(&format!("toolbar-action-{command:?}"));
        assert_eq!(
            [tile.width(), tile.height()],
            [36, 36],
            "action uses toolbar tile dimensions"
        );
    }
    d.capture_canvas("options-action-tiles.png");
    let more = d.named(&format!("tile-{options}"));
    let root = more.parent().unwrap().parent().unwrap();
    let b = root.compute_bounds(&d.w.window).unwrap();
    let a = [b.x() + b.width() - 100., b.y() + b.height() / 2.];
    d.input
        .perform(serde_json::json!([{ "point": a, "down": true },{"wait_ms":800},{"down":false}]));
    assert!(
        !d.w.popovers
            .borrow()
            .iter()
            .filter_map(|p| p.upgrade())
            .any(|p| p.has_css_class("panel-context-menu") && p.is_visible()),
        "mouse holds never open a menu"
    );
    d.input.perform(serde_json::json!([
        {"touch":"down","point":a},{"wait_ms":800},{"touch":"up"}
    ]));
    let menu =
        d.w.popovers
            .borrow()
            .iter()
            .filter_map(|p| p.upgrade())
            .find(|p| p.has_css_class("panel-context-menu") && p.is_visible())
            .expect("empty-space touch hold opens display preferences");
    menu.activate_action("context.item-0-1", None).unwrap();
    pump(120);
    let config = state(&d.w)
        .workspace
        .layout
        .panel(Panel::Commands)
        .unwrap()
        .clone();
    assert!(
        !config
            .tiles()
            .iter()
            .find(|t| t.id == options)
            .unwrap()
            .control
            .options_style()
            .unwrap()
            .text
    );
    d.w.dispatch(UiAction::Customize {
        action: CustomizationAction::SetToolOptionsStyle {
            panel: Panel::Commands,
            tile: options,
            style: ToolOptionsStyle {
                text: false,
                sliders: false,
            },
        },
    });
    d.w.dispatch(UiAction::Invoke {
        command: CommandId::Brush,
    });
    pump(150);
    assert!(
        !descendant::<gtk::Scale>(&d.named("toolbar-setting-size"))
            .unwrap()
            .is_mapped()
    );
    d.capture_canvas("options-icon-values.png");
    d.w.dispatch(UiAction::MovePanel {
        panel: Panel::Commands,
        target: DockTarget::Edge {
            edge: Edge::Left,
            outer: false,
        },
        viewport: [1600., 1000.],
    });
    for style in [
        TileStyle::Small,
        TileStyle::Medium,
        TileStyle::Large,
        TileStyle::MediumLabeled,
        TileStyle::Labeled,
    ] {
        d.w.dispatch(UiAction::Customize {
            action: CustomizationAction::SetTileStyle {
                panel: Panel::Commands,
                style,
            },
        });
        d.w.dispatch(UiAction::SetBrushSize { value: 2048. });
        pump(150);
        let number = d.named("toolbar-setting-size");
        assert!(number.is_mapped(), "size visible at {style:?}");
        let button = find_css(&number, "number-value").unwrap();
        assert!(
            (button.compute_bounds(&number).unwrap().width() - style.size()[0]).abs() < 1.,
            "value box fills {style:?} column"
        );
        let image = descendant::<gtk::Image>(&button).unwrap();
        assert!(image.is_mapped());
        let label = find_css(&button, "number-readout")
            .unwrap()
            .downcast::<gtk::Label>()
            .unwrap();
        assert_eq!(
            label.text(),
            if style.label_lines() > 0 {
                "2048 px"
            } else {
                "2048"
            }
        );
        assert!(
            label.layout().pixel_size().0 <= label.width(),
            "four digits fit {style:?}"
        );
        let choice = d.named("toolbar-choice-tool");
        let image = descendant::<gtk::Image>(&choice).unwrap();
        let b = image.compute_bounds(&choice).unwrap();
        if matches!(
            style,
            TileStyle::Small | TileStyle::Medium | TileStyle::Large
        ) {
            assert!(
                (b.x() + b.width() / 2. - choice.width() as f32 / 2.).abs() < 2.,
                "centered dropdown icon {style:?}"
            );
        }
        d.capture_canvas(&format!("options-{style:?}.png"));
    }
    d.finish();
}

fn toolbar_grip(d: &Driver, panel: Panel) -> [f32; 2] {
    let r = d.w.resolved();
    let g = r.groups.iter().find(|g| g.active == panel).unwrap();
    let grip = g.tiles.as_ref().unwrap().grip.unwrap();
    let point =
        d.w.surface
            .compute_point(
                &d.w.window,
                &gtk::graphene::Point::new(
                    g.bounds.x + grip.x + grip.width / 2.,
                    g.bounds.y + grip.y + grip.height / 2.,
                ),
            )
            .unwrap();
    [point.x(), point.y()]
}
fn compact_edge_gestures(d: &mut Driver, devices: &[&str]) {
    for &device in devices {
        restore(d, WorkspacePreset::Painter);
        let panel = brush_panel(d);
        let viewport = [d.w.surface.width() as f32, d.w.surface.height() as f32];
        let center = (state(&d.w).workspace.layout.header_presentation.height + viewport[1]
            - WORKSPACE_SPACING)
            / 2.;
        for (alignment, y) in [
            (EdgeAlignment::Center, center),
            (EdgeAlignment::Start, 80.),
            (EdgeAlignment::End, viewport[1] - 20.),
        ] {
            let a = toolbar_grip(d, panel);
            // Approach through the broad target and inspect the live preview,
            // instead of teleporting directly into a near-edge target.
            let event = |phase: &str, p: [f32; 2]| contact(device, phase, p);
            if device == "pen" {
                d.input.perform(serde_json::json!([event("move", a)]));
            }
            let mut events = vec![event("down", a)];
            for distance in [140., 70., 38., 28., 20.] {
                events.push(event("move", [viewport[0] - distance, y]));
            }
            d.input.perform(serde_json::Value::Array(events));
            assert!(
                matches!(d.w.drop_hint.borrow().as_ref().map(|h| &h.target),
                Some(DockTarget::CompactEdge { edge: Edge::Right, alignment: a }) if *a == alignment),
                "{device}: near-edge preview at a usable contact distance"
            );
            d.input
                .perform(serde_json::json!([event("up", [viewport[0] - 20., y])]));
            if device == "pen" {
                d.input.perform(serde_json::json!([{"pen":"leave"}]));
            }
            let view = state(&d.w);
            let band = view
                .workspace
                .layout
                .bands
                .iter()
                .find(|b| b.root.id() == view.workspace.layout.panel_group(panel).unwrap())
                .unwrap();
            assert_eq!(
                (band.edge, band.alignment),
                (Edge::Right, Some(alignment)),
                "{device}: near-edge {alignment:?}"
            );
            let resolved = d.w.resolved();
            let group = resolved.groups.iter().find(|g| g.active == panel).unwrap();
            assert!(
                group.bounds.height < viewport[1] * 0.7,
                "content-sized toolbar"
            );
            if alignment == EdgeAlignment::Center {
                assert!((group.bounds.y + group.bounds.height / 2. - center).abs() < 1.);
            }
            d.capture_canvas(&format!("compact-{device}-{alignment:?}.png"));
        }
        let a = toolbar_grip(d, panel);
        drag(d, device, a, [viewport[0] - 28., center], false);
        let view = state(&d.w);
        assert!(
            view.workspace
                .layout
                .bands
                .iter()
                .any(|b| b.edge == Edge::Right && b.alignment.is_none())
        );
        let full =
            d.w.resolved()
                .groups
                .into_iter()
                .find(|g| g.active == panel)
                .unwrap();
        assert!(
            full.bounds.height > viewport[1] * 0.8,
            "farther from edge keeps full-height target"
        );
        let a = toolbar_grip(d, panel);
        drag(d, device, a, [8., center], false);
        let moved = state(&d.w).workspace;
        assert_eq!(
            moved
                .layout
                .bands
                .iter()
                .find(|b| b.root.id() == moved.layout.panel_group(panel).unwrap())
                .unwrap()
                .alignment,
            Some(EdgeAlignment::Center)
        );
        // Dock an independently draggable toolbar at the compact bar's end.
        let mut layout = moved.layout;
        let companion = layout
            .add_toolbar(
                None,
                "Companion",
                &[ToolbarControl::Color, ToolbarControl::Panel { panel: Panel::Sizes }],
            )
            .unwrap();
        layout
            .move_panel(
                viewport,
                companion,
                DockTarget::Float {
                    position: [450., 300.],
                },
            )
            .unwrap();
        d.w.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(WorkspaceState {
                layout,
                ..Default::default()
            }),
        });
        pump(250);
        let r = d.w.resolved();
        let b = r.groups.iter().find(|g| g.active == panel).unwrap().bounds;
        let a = toolbar_grip(d, companion);
        drag(
            d,
            device,
            a,
            [b.x + b.width / 2., b.y + b.height + 2.],
            false,
        );
        if device == "mouse" {
            let before = state(&d.w).workspace;
            let grip = toolbar_grip(d, panel);
            d.input.perform(serde_json::json!([
                {"point":grip,"down":true},{"down":false},
                {"down":true},{"down":false}
            ]));
            assert_eq!(
                state(&d.w).workspace,
                before,
                "double-click keeps compact stack"
            );
        }
        d.capture_canvas(&format!("compact-stack-{device}.png"));
    }
}
#[test]
#[ignore = "private Mutter: --native-test=native_compact_toolbar_edges_input"]
fn native_compact_toolbar_edges_input() {
    let mut d = Driver::new("art.capycanvas.CompactEdges");
    compact_edge_gestures(&mut d, &["mouse", "touch"]);
    d.finish();
}
#[test]
#[ignore = "private Mutter: --native-test=native_compact_toolbar_edges_pen_input --tablet"]
fn native_compact_toolbar_edges_pen_input() {
    let mut d = Driver::new("art.capycanvas.CompactEdgesPen");
    compact_edge_gestures(&mut d, &["pen"]);
    d.finish();
}

#[test]
#[ignore = "private Mutter: --native-test=native_compact_toolbar_presentation_input"]
fn native_compact_toolbar_presentation_input() {
    let d = Driver::new("art.capycanvas.CompactPresentation");
    restore(&d, WorkspacePreset::Painter);
    let panel = brush_panel(&d);
    let undo = state(&d.w)
        .workspace
        .layout
        .panel(panel)
        .unwrap()
        .tiles()
        .iter()
        .find(|t| {
            t.control
                == ToolbarControl::Command {
                    command: CommandId::Undo,
                }
        })
        .unwrap()
        .id;
    d.w.window.unmaximize();
    for (width, height, style) in [
        (960, 600, TileStyle::Small),
        (1400, 950, TileStyle::Medium),
        (960, 600, TileStyle::Small),
        (1400, 950, TileStyle::Medium),
    ] {
        let frames = Rc::new(RefCell::new(Vec::new()));
        let clock = d.w.surface.frame_clock().unwrap();
        let painted = clock.connect_after_paint(glib::clone!(
            #[strong]
            frames,
            #[weak(rename_to = w)]
            d.w,
            move |_| {
                let resolved = w.resolved();
                let group = resolved.groups.iter().find(|g| g.active == panel);
                let button = find_named(w.window.upcast_ref(), &format!("tile-{undo}"));
                frames.borrow_mut().push((
                    group.and_then(|g| g.tiles.as_ref()).map(|t| t.presentation.tile_style),
                    button.as_ref().and_then(|b| b.parent()).map(|p| p.width()),
                    button.as_ref().and_then(descendant::<gtk::Image>).map(|i| i.pixel_size()),
                ));
            }
        ));
        d.w.window.set_default_size(width, height);
        pump(600);
        clock.disconnect(painted);
        let late: Vec<_> = frames
            .borrow()
            .iter()
            .filter(|(resolved, width, icon)| {
                *resolved == Some(style)
                    && (*width != Some(style.size()[0] as i32) || *icon != Some(style.icon_size() as i32))
            })
            .cloned()
            .collect();
        assert!(late.is_empty(), "{width}x{height}: frames painted before the tiles took {style:?}: {late:?}");
        let resolved = d.w.resolved();
        let group = resolved.groups.iter().find(|g| g.active == panel).unwrap();
        assert_eq!(group.tiles.as_ref().unwrap().presentation.tile_style, style);
        assert_eq!(
            group.bounds.width,
            style.size()[0],
            "{width}x{height}: one column"
        );
        assert!(!d.w.customization.presentation_stale(&resolved));
        let button = d.named(&format!("tile-{undo}"));
        assert_eq!(button.parent().unwrap().width(), style.size()[0] as i32);
        assert_eq!(
            descendant::<gtk::Image>(&button).unwrap().pixel_size(),
            style.icon_size() as i32
        );
        assert_eq!(
            state(&d.w)
                .workspace
                .layout
                .panel(panel)
                .unwrap()
                .tile_style,
            TileStyle::Medium,
            "the configured style is unchanged"
        );
    }
    d.finish();
}

#[test]
#[ignore = "private Mutter: --native-test=native_toolbar_value_controls_input"]
fn native_toolbar_value_controls_input() {
    let mut d = Driver::new("art.capycanvas.ToolbarValues");
    restore(&d, WorkspacePreset::Painter);
    slider_preview_gestures(&mut d, &["mouse", "touch"]);
    slider_preview_placement(&mut d, &["mouse", "touch"]);
    restore(&d, WorkspacePreset::Photographer);
    d.w.dispatch(UiAction::Invoke {
        command: CommandId::Brush,
    });
    d.w.dispatch(UiAction::ResetToolSetting { id: "size".into() });
    let default = state(&d.w).brush.diameter;
    d.w.dispatch(UiAction::SetToolSetting {
        id: "size".into(),
        value: 517.,
    });
    pump(100);
    let number = d.named("toolbar-setting-size");
    let label = find_css(&number.parent().unwrap(), "option-label").unwrap();
    let p = d.point(&label);
    d.input.perform(
        serde_json::json!([{"point":p,"down":true},{"down":false},{"down":true},{"down":false}]),
    );
    assert_eq!(
        state(&d.w).brush.diameter,
        default,
        "label double click resets only this field"
    );
    d.w.dispatch(UiAction::MovePanel {
        panel: Panel::Commands,
        target: DockTarget::Edge {
            edge: Edge::Left,
            outer: true,
        },
        viewport: [1600., 1000.],
    });
    d.w.dispatch(UiAction::Customize {
        action: CustomizationAction::SetTileStyle {
            panel: Panel::Commands,
            style: TileStyle::Medium,
        },
    });
    pump(150);
    let number = d.named("toolbar-setting-size");
    let p = d.point(&find_css(&number, "number-value").unwrap());
    drag(&mut d, "touch", p, [p[0], p[1] + 20.], false);
    d.input
        .perform(serde_json::json!([{"touch":"down","point":p},{"touch":"up"}]));
    let popup = descendant::<gtk::Popover>(&number).expect("vertical value opens slider popover");
    assert!(popup.is_visible());
    assert_eq!(
        find_css(popup.upcast_ref(), "number-title")
            .unwrap()
            .downcast::<gtk::Label>()
            .unwrap()
            .text(),
        "Brush size",
        "popup keeps its title after a number drag"
    );
    let scale = descendant::<gtk::Scale>(&popup).unwrap();
    assert!(
        scale.is_mapped(),
        "popover {:?}: mapped {}, size {}x{}, scale visible {}, child visible {}, size {}x{}",
        popup.widget_name(),
        popup.is_mapped(),
        popup.width(),
        popup.height(),
        scale.is_visible(),
        scale.is_child_visible(),
        scale.width(),
        scale.height()
    );
    capture_popover(
        &popup,
        d.input
            .dir
            .join("vertical-options-slider-popover.png")
            .to_str()
            .unwrap(),
    );
    let before = state(&d.w).brush.diameter;
    let center = d.point(scale.upcast_ref());
    let width = scale.width() as f32;
    drag(
        &mut d,
        "touch",
        [center[0] - width * 0.1, center[1]],
        [center[0] + width * 0.15, center[1]],
        false,
    );
    assert_ne!(state(&d.w).brush.diameter, before);
    d.w.dispatch(UiAction::Invoke {
        command: CommandId::Eraser,
    });
    pump(120);
    assert!(
        !popup.is_visible(),
        "tool changes close stale slider popovers"
    );
    d.finish();
}

#[test]
#[ignore = "private Mutter: --native-test=native_toolbar_visual_audit_input"]
fn native_toolbar_visual_audit_input() {
    let mut d = Driver::new("art.capycanvas.ToolbarVisualAudit");
    let styles = [
        TileStyle::Small,
        TileStyle::Medium,
        TileStyle::Large,
        TileStyle::MediumLabeled,
        TileStyle::Labeled,
    ];
    for theme in [Theme::Light, Theme::Dark] {
        d.w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        for edge in [Edge::Top, Edge::Left] {
            restore(&d, WorkspacePreset::Painter);
            let panel = brush_panel(&d);
            let size = component_id(&d, ToolbarControl::BrushSizeSlider);
            d.w.dispatch(UiAction::MovePanel {
                panel,
                target: DockTarget::Edge { edge, outer: true },
                viewport: [1600., 1000.],
            });
            for style in styles {
                d.w.dispatch(UiAction::Customize {
                    action: CustomizationAction::SetTileStyle { panel, style },
                });
                d.w.dispatch(UiAction::SetBrushSize { value: 2048. });
                pump(180);
                d.capture_canvas(&format!("audit-slider-{theme:?}-{edge:?}-{style:?}.png"));
                let slider = d.named(&format!("component-slider-{size}"));
                assert!(slider.is_mapped());
                let cap = d.named(&format!("tile-{size}"));
                assert!(find_css(&cap, "number-readout").is_none());
                d.click(&cap);
                pump(100);
                let caption = d
                    .named("slider-preview-label")
                    .downcast::<gtk::Label>()
                    .unwrap();
                assert!(caption.text().contains("2048 px"));
                assert!(caption.layout().pixel_size().0 <= caption.width());
                capture_popover(
                    &d.named("brush-slider-preview").downcast().unwrap(),
                    d.input.dir
                        .join(format!("audit-slider-preview-{theme:?}-{edge:?}-{style:?}.png"))
                        .to_str()
                        .unwrap(),
                );
                d.input.key(0xff1b);
            }
        }
        restore(&d, WorkspacePreset::Photographer);
        d.w.dispatch(UiAction::Invoke {
            command: CommandId::Brush,
        });
        for edge in [Edge::Top, Edge::Left] {
            d.w.dispatch(UiAction::MovePanel {
                panel: Panel::Commands,
                target: DockTarget::Edge { edge, outer: true },
                viewport: [1600., 1000.],
            });
            let mut prior_font_height = 0;
            for style in styles {
                d.w.dispatch(UiAction::Customize {
                    action: CustomizationAction::SetTileStyle {
                        panel: Panel::Commands,
                        style,
                    },
                });
                d.w.dispatch(UiAction::SetBrushSize { value: 2048. });
                pump(180);
                d.capture_canvas(&format!("audit-options-{theme:?}-{edge:?}-{style:?}.png"));
                let number = d.named("toolbar-setting-size");
                let label = find_css(&number, "number-readout")
                    .unwrap()
                    .downcast::<gtk::Label>()
                    .unwrap();
                let button = find_css(&number, "number-value").unwrap();
                if number.is_mapped() {
                    if edge == Edge::Left {
                        assert_eq!(
                            descendant::<gtk::Image>(&number).unwrap().pixel_size(),
                            16,
                            "form icons leave room for values and labels at {style:?}"
                        );
                        assert!(
                            number.width() as f32 <= style.size()[0],
                            "native number must not grow outside its tile: {style:?}, {}, value {:?}, entry {:?}, label {:?}",
                            number.width(),
                            button.measure(gtk::Orientation::Horizontal, -1),
                            find_css(&number, "number-entry")
                                .unwrap()
                                .measure(gtk::Orientation::Horizontal, -1),
                            label.measure(gtk::Orientation::Horizontal, -1)
                        );
                    }
                    let face = button.first_child().unwrap();
                    let b = button.compute_bounds(&d.w.window).unwrap();
                    let f = face.compute_bounds(&d.w.window).unwrap();
                    assert!(
                        (b.y() + b.height() / 2. - f.y() - f.height() / 2.).abs() < 2.,
                        "numeric face centered: {edge:?} {style:?} {b:?} {f:?}"
                    );
                    assert!(
                        label.layout().pixel_size().0 <= label.width(),
                        "option digits fit {edge:?} {style:?}"
                    );
                    let readout = label.compute_bounds(&number).unwrap();
                    assert!(
                        readout.x() >= 0. && readout.x() + readout.width() <= number.width() as f32,
                        "readout stays inside its field: {edge:?} {style:?} {readout:?} width {}",
                        number.width()
                    );
                    if edge == Edge::Left && style.label_lines() == 0 {
                        let height = label.layout().pixel_size().1;
                        assert!(
                            height >= prior_font_height,
                            "vertical readout retains app typography, except fitting small tiles"
                        );
                        prior_font_height = height;
                    }
                }
            }
        }
        // A compact text edit occupies the same box and a tap on non-focusable
        // toolbar space retires it, just like a tap on another native input.
        restore(&d, WorkspacePreset::Photographer);
        d.w.dispatch(UiAction::Invoke {
            command: CommandId::Brush,
        });
        pump(150);
        let options = component_id(&d, ToolbarControl::TOOL_OPTIONS);
        d.w.dispatch(UiAction::Customize {
            action: CustomizationAction::SetToolOptionsStyle {
                panel: Panel::Commands,
                tile: options,
                style: ToolOptionsStyle {
                    text: false,
                    sliders: true,
                },
            },
        });
        pump(150);
        let number = d.named("toolbar-setting-size");
        let before = number.compute_bounds(&d.w.window).unwrap();
        let button = find_css(&number, "number-value").unwrap();
        let row = number.parent().unwrap();
        let icon = find_css(&row, "option-icon").unwrap();
        let scale = descendant::<gtk::Scale>(&number).unwrap();
        let icon_bounds = icon.compute_bounds(&d.w.window).unwrap();
        let scale_bounds = scale.compute_bounds(&d.w.window).unwrap();
        let value_bounds = button.compute_bounds(&d.w.window).unwrap();
        assert!(icon.is_mapped() && scale.is_mapped());
        assert!(icon_bounds.x() + icon_bounds.width() <= scale_bounds.x());
        assert!(scale_bounds.x() + scale_bounds.width() <= value_bounds.x());
        assert!(!descendant::<gtk::Image>(&button).unwrap().is_mapped());
        d.capture_canvas(&format!("audit-icon-slider-value-{theme:?}.png"));
        let p = d.point(&button);
        d.input
            .perform(serde_json::json!([{"touch":"down","point":p},{"touch":"up"}]));
        let entry = find_css(&number, "number-entry").unwrap();
        assert!(entry.is_mapped());
        assert!(
            descendant::<gtk::Popover>(&number).is_none_or(|p| !p.is_visible()),
            "a value tap edits inline without a popup"
        );
        let after = number.compute_bounds(&d.w.window).unwrap();
        assert!(
            (before.width() - after.width()).abs() < 1.,
            "editing keeps its footprint"
        );
        d.capture_canvas(&format!("audit-edit-{theme:?}.png"));
        let bar = number.parent().unwrap().parent().unwrap();
        let b = bar.compute_bounds(&d.w.window).unwrap();
        let p = [b.x() + b.width() - 80., b.y() + b.height() / 2.];
        d.input
            .perform(serde_json::json!([{"touch":"down","point":p},{"touch":"up"}]));
        assert!(!entry.is_mapped(), "tap outside ends numeric edit");
        assert!(
            !gtk::prelude::GtkWindowExt::focus(&d.w.window)
                .is_some_and(|f| f == entry || f.is_ancestor(&entry))
        );
        d.click_name(&format!("tile-{options}"));
        d.capture_canvas(&format!("audit-drawer-{theme:?}.png"));
    }
    d.finish();
}

#[test]
#[ignore = "private Mutter: --native-test=native_toolbar_rows_input"]
fn native_toolbar_rows_input() {
    let mut d = Driver::new("art.capycanvas.ToolbarRows");
    restore(&d, WorkspacePreset::Photographer);
    d.w.dispatch(UiAction::Invoke {
        command: CommandId::Brush,
    });
    pump(150);
    for (id, values) in [
        ("size", vec![0.5, 31.9, 32., 2048.]),
        ("opacity", vec![0., 0.125, 0.999, 1.]),
    ] {
        let number = d.named(&format!("toolbar-setting-{id}"));
        let button = find_css(&number, "number-value").unwrap();
        let before = button.compute_bounds(&d.w.window).unwrap();
        for value in values {
            d.w.dispatch(UiAction::SetToolSetting {
                id: id.into(),
                value,
            });
            pump(80);
            let after = button.compute_bounds(&d.w.window).unwrap();
            assert_eq!(before, after, "{id} readout must reserve its numeric range");
            let label = find_css(&number, "number-readout")
                .unwrap()
                .downcast::<gtk::Label>()
                .unwrap();
            assert!(
                label.layout().pixel_size().0 <= label.width(),
                "units and digits fit {id}"
            );
        }
    }
    d.capture_canvas("stable-horizontal-values.png");
    for edge in [Edge::Top, Edge::Bottom] {
        for alignment in [
            EdgeAlignment::Start,
            EdgeAlignment::Center,
            EdgeAlignment::End,
        ] {
            d.w.dispatch(UiAction::MovePanel {
                panel: Panel::Commands,
                target: DockTarget::CompactEdge { edge, alignment },
                viewport: [1600., 1000.],
            });
            pump(100);
            assert!(d.named("toolbar-choice-tool").is_mapped());
            assert!(
                d.named("toolbar-setting-size").is_mapped(),
                "compact {edge:?} {alignment:?} shows inline settings"
            );
        }
    }
    d.capture_canvas("compact-horizontal-options.png");
    d.w.dispatch(UiAction::MovePanel {
        panel: Panel::Commands,
        target: DockTarget::Float {
            position: [320., 180.],
        },
        viewport: [1600., 1000.],
    });
    pump(150);
    let mut view = state(&d.w).workspace;
    let group = view.layout.panel_group(Panel::Commands).unwrap();
    let f = view
        .layout
        .floating
        .iter_mut()
        .find(|f| f.root.id() == group)
        .unwrap();
    f.toolbar_layout = FloatingToolbarLayout::Compact;
    f.width = 3. * 38. - 2.;
    f.height = None;
    d.w.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(view),
    });
    pump(180);
    for edge in [None, Some(Edge::Left), Some(Edge::Right)] {
        if let Some(edge) = edge {
            let mut view = state(&d.w).workspace;
            view.layout
                .move_panel(
                    [1600., 1000.],
                    Panel::Commands,
                    DockTarget::Edge { edge, outer: true },
                )
                .unwrap();
            let group = view.layout.panel_group(Panel::Commands).unwrap();
            let band = view
                .layout
                .bands
                .iter_mut()
                .find(|b| b.root.id() == group)
                .unwrap();
            band.extent = 3. * 38. - 2. + WORKSPACE_SPACING;
            d.w.dispatch(UiAction::RestoreWorkspace {
                workspace: Box::new(view),
            });
            pump(150);
        }
        let tool = d.named("toolbar-choice-tool");
        let size = d.named("toolbar-setting-size");
        assert!(tool.is_mapped() && size.is_mapped());
        let a = tool.compute_bounds(&d.w.window).unwrap();
        let b = size.compute_bounds(&d.w.window).unwrap();
        assert!(
            (a.y() - b.y()).abs() < 1. && b.x() > a.x(),
            "options pack across the first row"
        );
        d.click(&find_css(&size, "number-value").unwrap());
        let popup = descendant::<gtk::Popover>(&size).unwrap();
        d.number(&popup.child().unwrap(), "51");
        d.input.key(0xff1b);
        assert_eq!(state(&d.w).brush.diameter, 51.);
        d.capture_canvas(&format!("toolbox-rows-{edge:?}.png"));
    }
    d.finish();
}

fn select_toolbar_segment(d: &mut Driver, device: &str, index: usize, command: CommandId) {
    let button = d.named(&format!("toolbar-segment-selection-mode-{index}"));
    assert!(button.is_mapped());
    let p = d.point(&button);
    drag(d, device, p, p, false);
    let view = state(&d.w);
    assert!(view.commands.iter().any(|c| c.id == command && c.selected));
    for i in 0..4 {
        let b = d.named(&format!("toolbar-segment-selection-mode-{i}"));
        assert_eq!(
            b.downcast_ref::<gtk::ToggleButton>().unwrap().is_active(),
            i == index
        );
    }
    assert_eq!(
        d.named(&format!("toolbar-segment-selection-mode-{index}")),
        button
    );
    assert!(view.customization.drawer.is_none());
}

#[test]
#[ignore = "private Mutter: --native-test=native_toolbar_segments_input"]
fn native_toolbar_segments_input() {
    let mut d = Driver::new("art.capycanvas.ToolbarSegments");
    for theme in [Theme::Light, Theme::Dark] {
        restore(&d, WorkspacePreset::Photographer);
        d.w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        let mut workspace = state(&d.w).workspace;
        let removed: Vec<_> = workspace
            .layout
            .panel(Panel::Commands)
            .unwrap()
            .tiles()
            .iter()
            .filter(|t| t.control.options_style().is_none())
            .map(|t| t.id)
            .collect();
        for tile in removed {
            // Removing an item also collapses neighboring dividers.
            if workspace
                .layout
                .panel(Panel::Commands)
                .unwrap()
                .tiles()
                .iter()
                .any(|t| t.id == tile)
            {
                workspace.layout.remove_tool(Panel::Commands, tile).unwrap();
            }
        }
        d.w.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(workspace),
        });
        d.w.dispatch(UiAction::Invoke {
            command: CommandId::RectangleSelect,
        });
        for edge in [Edge::Top, Edge::Left] {
            d.w.dispatch(UiAction::MovePanel {
                panel: Panel::Commands,
                target: DockTarget::Edge { edge, outer: true },
                viewport: [1600., 1000.],
            });
            for style in [
                TileStyle::Small,
                TileStyle::Medium,
                TileStyle::Large,
                TileStyle::MediumLabeled,
                TileStyle::Labeled,
            ] {
                d.w.dispatch(UiAction::Customize {
                    action: CustomizationAction::SetTileStyle {
                        panel: Panel::Commands,
                        style,
                    },
                });
                pump(120);
                let bar = d.named("toolbar-segments-selection-mode");
                assert!(bar.has_css_class("linked") && bar.is_mapped());
                let a = d
                    .named("toolbar-segment-selection-mode-0")
                    .compute_bounds(&d.w.window)
                    .unwrap();
                let b = d
                    .named("toolbar-segment-selection-mode-3")
                    .compute_bounds(&d.w.window)
                    .unwrap();
                if edge == Edge::Top {
                    assert_eq!(a.y(), b.y());
                    let bar = bar.compute_bounds(&d.w.window).unwrap();
                    assert!((b.x() - a.x() - 3. * a.width()).abs() <= 1.);
                    assert!((bar.width() + 10. - 4. * style.size()[0]).abs() <= 1., "segments fill their tiles inside 5 px margins");
                    let choice = d
                        .named("toolbar-choice-variant")
                        .compute_bounds(&d.w.window)
                        .unwrap();
                    assert_eq!(
                        (bar.y(), bar.height()),
                        (choice.y(), choice.height()),
                        "segments match the dropdown height"
                    );
                } else {
                    assert_eq!(a.x(), b.x());
                    assert!((b.y() - a.y() - 3. * style.size()[1]).abs() <= 1.);
                }
                select_toolbar_segment(&mut d, "mouse", 1, CommandId::SelectionAdd);
                select_toolbar_segment(&mut d, "touch", 2, CommandId::SelectionSubtract);
                select_toolbar_segment(&mut d, "touch", 2, CommandId::SelectionSubtract);
                d.capture_canvas(&format!("segments-{theme:?}-{edge:?}-{style:?}.png"));
            }
        }
        d.w.dispatch(UiAction::Invoke {
            command: CommandId::AutoSelect,
        });
        pump(120);
        assert!(
            d.named("toolbar-choice-selection-source")
                .is::<gtk::DropDown>()
        );
    }
    d.finish();
}

#[test]
#[ignore = "private Mutter: --native-test=native_toolbar_segments_pen_input --tablet"]
fn native_toolbar_segments_pen_input() {
    let mut d = Driver::new("art.capycanvas.ToolbarSegmentsPen");
    restore(&d, WorkspacePreset::Photographer);
    d.w.dispatch(UiAction::Invoke {
        command: CommandId::RectangleSelect,
    });
    pump(150);
    for (i, command) in [
        CommandId::SelectionNew,
        CommandId::SelectionAdd,
        CommandId::SelectionSubtract,
        CommandId::SelectionIntersect,
    ]
    .into_iter()
    .enumerate()
    {
        select_toolbar_segment(&mut d, "pen", i, command);
    }
    d.finish();
}

fn slider_preview_placement(d: &mut Driver, devices: &[&str]) {
    let id = component_id(d, ToolbarControl::BrushSizeSlider);
    for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
        d.w.dispatch(UiAction::MovePanel {
            panel: brush_panel(d),
            target: DockTarget::CompactEdge {
                edge,
                alignment: EdgeAlignment::Center,
            },
            viewport: [d.w.surface.width() as f32, d.w.surface.height() as f32],
        });
        pump(150);
        for &device in devices {
            let scale = d.named(&format!("component-slider-{id}"));
            let toolbar = scale
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .compute_bounds(&d.w.window)
                .unwrap();
            let p = d.point(&scale);
            drag(d, device, p, p, false);
            pump(100);
            let popup = d
                .named("brush-slider-preview")
                .downcast::<gtk::Popover>()
                .unwrap();
            let content = popup.child().unwrap();
            let [x, y] = screen_point(&content, &d.w.window, [0., 0.]);
            let [right, bottom] = screen_point(&content, &d.w.window, [1., 1.]);
            let gap = match edge {
                Edge::Left => x - toolbar.x() - toolbar.width(),
                Edge::Right => toolbar.x() - right,
                Edge::Top => y - toolbar.y() - toolbar.height(),
                Edge::Bottom => toolbar.y() - bottom,
            };
            assert!(
                (7. ..=16.).contains(&gap),
                "{device}/{edge:?}: preview clears the toolbar, gap={gap}"
            );
            capture_popover(
                &popup,
                d.input
                    .dir
                    .join(format!("slider-placement-{edge:?}-{device}.png"))
                    .to_str()
                    .unwrap(),
            );
            // A real drag dismisses the nonmodal preview, including with pen.
            let end = if matches!(edge, Edge::Left | Edge::Right) {
                [p[0], p[1] + 24.]
            } else {
                [p[0] + 24., p[1]]
            };
            drag(d, device, p, end, false);
            assert!(!popup.is_mapped());
        }
    }
}

fn slider_preview_gestures(d: &mut Driver, devices: &[&str]) {
    let id = component_id(d, ToolbarControl::BrushSizeSlider);
    for &device in devices {
        let context = state(&d.w).toolbar_context();
        let scale = d.named(&format!("component-slider-{id}"));
        let center = d.point(&scale);
        let p = [center[0], center[1] - 23.];
        drag(d, device, p, p, false);
        pump(100);
        let popup = find_named(&d.w.window.clone().upcast(), "brush-slider-preview")
            .unwrap_or_else(|| {
                d.capture_canvas("missing-slider-preview.png");
                panic!(
                    "{device}: missing preview at {p:?}, active={}, context={context:?}",
                    d.w.window.is_active()
                );
            });
        assert!(popup.is_mapped(), "{device}: tap retains the stamp");
        let saved = state(&d.w).brush.diameter;
        if device == "pen" {
            // The proxy routes pen events only to the first toplevel surface.
            // Activate the popup button through GTK; its native hit path is
            // covered by mouse/touch here and pen on the Wacom hosts.
            d.named("slider-bookmark")
                .downcast::<gtk::Button>()
                .unwrap()
                .emit_clicked();
            pump(100);
        } else {
            let button = d.point(&d.named("slider-bookmark"));
            drag(d, device, button, button, false);
        }
        assert_eq!(
            state(&d.w)
                .toolbar_component(ToolbarControl::BrushSizeSlider)
                .unwrap()
                .bookmarks
                .len(),
            1
        );
        d.capture_canvas(&format!("slider-preview-{device}.png"));
        capture_popover(
            &popup.clone().downcast::<gtk::Popover>().unwrap(),
            d.input
                .dir
                .join(format!("slider-stamp-{device}.png"))
                .to_str()
                .unwrap(),
        );
        d.w.dispatch(UiAction::SetBrushSize { value: 2048. });
        pump(50);
        capture_popover(
            &popup.clone().downcast::<gtk::Popover>().unwrap(),
            d.input
                .dir
                .join(format!("slider-stamp-large-{device}.png"))
                .to_str()
                .unwrap(),
        );
        d.w.dispatch(UiAction::SetBrushSize { value: 3. });
        pump(50);
        let near = [p[0], p[1] + 16.];
        let far = [p[0], p[1] + 24.];
        drag(d, device, far, far, false);
        assert_ne!(
            state(&d.w).brush.diameter,
            saved,
            "{device}: distant tap does not snap"
        );
        drag(d, device, near, near, false);
        assert_eq!(
            state(&d.w).brush.diameter,
            saved,
            "{device}: nearby tap recalls exact bookmark value"
        );
        drag(d, device, far, near, false);
        assert_ne!(
            state(&d.w).brush.diameter,
            saved,
            "{device}: dragging near bookmark does not snap"
        );
        drag(d, device, near, near, false);
        assert_eq!(state(&d.w).brush.diameter, saved);
        d.capture_canvas(&format!("slider-bookmark-centered-{device}.png"));
        if device == "pen" {
            // The proxy routes pen events only to the first toplevel surface.
            // Activate the popup button through GTK; its native hit path is
            // covered by mouse/touch here and pen on the Wacom hosts.
            d.named("slider-bookmark")
                .downcast::<gtk::Button>()
                .unwrap()
                .emit_clicked();
            pump(100);
        } else {
            let button = d.point(&d.named("slider-bookmark"));
            drag(d, device, button, button, false);
        }
        assert!(
            state(&d.w)
                .toolbar_component(ToolbarControl::BrushSizeSlider)
                .unwrap()
                .bookmarks
                .is_empty()
        );
        d.input.key(0xff1b);
        pump(100);
        assert!(!popup.is_mapped());
        drag(d, device, p, [p[0], p[1] - 20.], false);
        pump(100);
        assert!(
            !find_named(&d.w.window.clone().upcast(), "brush-slider-preview")
                .is_some_and(|w| w.is_mapped()),
            "{device}: dragging dismisses on lift"
        );
    }
}

#[test]
#[ignore = "private Mutter: --native-test=native_tonal_toolbar_input"]
fn native_tonal_toolbar_input() {
    let mut d=Driver::new("art.capycanvas.TonalToolbar");
    restore(&d,WorkspacePreset::Photographer);
    let options=component_id(&d,ToolbarControl::TOOL_OPTIONS);
    // A horizontal lane fits both mode and tone bars. The six-tone group
    // exceeds the narrow vertical component's budget and uses its overflow.
    let mut workspace=state(&d.w).workspace;
    let removed:Vec<_>=workspace.layout.panel(Panel::Commands).unwrap().tiles().iter()
        .filter(|t|t.control.options_style().is_none()).map(|t|t.id).collect();
    for id in removed {
        if workspace.layout.panel(Panel::Commands).unwrap().tiles().iter().any(|t|t.id==id) {
            workspace.layout.remove_tool(Panel::Commands,id).unwrap();
        }
    }
    d.w.dispatch(UiAction::RestoreWorkspace {workspace:Box::new(workspace)});pump(200);
    d.w.dispatch(UiAction::Invoke {command:CommandId::TonalSelect});
    let ready=|d:&Driver| {
        let deadline=Instant::now()+Duration::from_secs(25);
        loop {pump(20);if ui_session(&d.w).require_document_idle().is_ok() {break;}
            assert!(Instant::now()<deadline,"tonal update: {:?}",state(&d.w).host_error);}
    };
    for edge in [Edge::Top,Edge::Left] {
        d.w.dispatch(UiAction::MovePanel {panel:Panel::Commands,target:DockTarget::Edge {edge,outer:true},viewport:[1600.,1000.]});pump(180);
        let choice=d.named("toolbar-segments-tonal-tones");
        if edge==Edge::Top {
            assert!(choice.is_mapped());
            assert_eq!(choice.height(),24,"horizontal presets retain main's partial-height bars");
            d.click_name("toolbar-segment-tonal-tones-4");ready(&d);
            assert_shared_icons(&choice);
        } else {
            assert!(!choice.is_mapped(),"complete tone group uses the narrow bar's overflow");
            d.click_name(&format!("tile-{options}"));pump(150);
            let bar=d.named("tool-choice-bar-tonal-tones");
            assert!(bar.is_mapped() && bar.height()<=36);
            assert_shared_icons(&bar);
            d.click_name("tool-choice-tonal-tones-0");ready(&d);
            d.click_name("tool-choice-tonal-tones-4");ready(&d);
        }
        assert!(state(&d.w).tool_extra.iter().any(|o|matches!(o,layer_ui::ToolOption::Choice {id:"tonal-tones",items,..} if items[4].selected)));
        assert!(ui_session(&d.w).engine().document().working.selection.is_some());
        save_snapshot(&d.w, 120, || d.input.dir.join(format!("tonal-toolbar-{edge:?}.png")));
        if edge==Edge::Left {d.click_name(&format!("tile-{options}"));pump(100);}
    }
    d.click_name(&format!("tile-{options}"));pump(150);
    let drawer=d.named("drawer-panel-ToolSettings");assert!(drawer.is_mapped());
    let custom=find_named(&drawer,"tool-choice-tonal-tones-5").unwrap();d.click(&custom);ready(&d);
    let lower=find_named(&drawer,"tool-setting-tonal_lower").unwrap();d.number(&lower,"1");ready(&d);
    assert_eq!(state(&d.w).tool_settings.iter().find(|f|f.id=="tonal_upper").unwrap().value,-1.5,"crossing bounds stops at the other endpoint");
    let upper=find_named(&drawer,"tool-setting-tonal_upper").unwrap();d.number(&upper,"3");ready(&d);
    let softness=find_named(&drawer,"tool-setting-tonal_softness").unwrap();d.number(&softness,"75");ready(&d);
    assert_eq!(state(&d.w).tool_settings.iter().find(|f|f.id=="tonal_softness").unwrap().value,0.75);
    assert!(state(&d.w).tool_actions.iter().all(|a|a.group().is_some()));
    save_snapshot(&d.w, 120, || d.input.dir.join("tonal-toolbar-overflow.png"));
    assert!(state(&d.w).host_error.is_none(),"{:?}",state(&d.w).host_error);
    // A floating-point document adds Bright HDR, with Custom still last.
    let project=new_drawing_at(2048,1536,layer_core::color::SampleDepth::F16);
    let hdr=Workspace::with_project(&d._app,Some((project,None)));
    hdr.window.maximize();hdr.window.present();pump(1800);
    d.w.window.destroy();d.w=hdr;
    restore(&d,WorkspacePreset::Painter);
    d.w.dispatch(UiAction::Invoke {command:CommandId::TonalSelect});pump(150);
    let opener=d.header_tool(ToolbarControl::Command {command:CommandId::Select});
    d.click_name(&opener);if state(&d.w).customization.drawer.is_none() {d.click_name(&opener);}
    assert!(matches!(state(&d.w).tool_extra.as_slice(),[layer_ui::ToolOption::Choice {items,..}] if items.len()==7 && items[5].icon=="tonal-bright-hdr" && items[6].icon=="tonal-custom"));
    let bar=d.named("tool-choice-bar-tonal-tones");
    assert!(bar.height()<=36);
    d.click_name("tool-choice-tonal-tones-5");ready(&d);
    assert!(d.named("tool-choice-tonal-tones-5").downcast_ref::<gtk::ToggleButton>().unwrap().is_active());
    save_snapshot(&d.w, 120, || d.input.dir.join("tonal-hdr-presets.png"));
    d.click_name("tool-choice-tonal-tones-6");ready(&d);
    assert!(d.named("tool-setting-tonal_lower").is_mapped());
    assert!(state(&d.w).host_error.is_none(),"{:?}",state(&d.w).host_error);
    d.finish();
}

#[test]
#[ignore = "private Mutter: --native-test=native_tonal_toolbar_range_input"]
fn native_tonal_toolbar_range_input() {
    tonal_toolbar_range_input(false);
}
#[test]
#[ignore = "private Mutter: --native-test=native_tonal_toolbar_range_pen_input --tablet"]
fn native_tonal_toolbar_range_pen_input() {
    tonal_toolbar_range_input(true);
}
fn tonal_toolbar_range_input(pen: bool) {
    let mut d = Driver::new("art.capycanvas.TonalToolbarRange");
    restore(&d, WorkspacePreset::Photographer);
    let options = component_id(&d, ToolbarControl::TOOL_OPTIONS);
    d.w.dispatch(UiAction::Invoke { command: CommandId::TonalSelect });
    pump(180);
    d.click_name("toolbar-segment-tonal-tones-5");
    let ready = super::selection_tools::wait_tonal;
    let bounds = super::selection_tools::tonal_bounds;
    ready(&d);
    let range = d.named("tool-range-toolbar-tonal");
    assert!(range.is_mapped(), "the standard Photo toolbar fits the custom interval");
    assert_eq!(range.height(), 28);
    let track = find_named(&range, "range-track-toolbar-tonal").unwrap();
    assert!(track.width() >= 180, "wide inline track: {}", track.width());
    for id in ["tonal_lower", "tonal_upper"] {
        let input = find_named(&range, &format!("toolbar-setting-{id}")).unwrap();
        assert!(input.width() <= 48, "compact one-decimal endpoint");
    }
    assert_eq!(d.named("toolbar-segments-tonal-tones").height(), 24);
    let before_workspace = state(&d.w).workspace;
    super::selection_tools::tonal_range_contacts(&mut d, "tool-range-toolbar-tonal", pen, |d, _| {
        assert_eq!(d.named("tool-range-toolbar-tonal"), range, "retain the captured range");
        assert_eq!(state(&d.w).workspace, before_workspace, "range contacts do not reorder the toolbar");
    });
    if pen { assert!(state(&d.w).host_error.is_none()); d.finish(); return; }
    let range = d.named("tool-range-toolbar-tonal");
    let lower = find_named(&range, "toolbar-setting-tonal_lower").unwrap();
    let upper = find_named(&range, "toolbar-setting-tonal_upper").unwrap();
    d.number(&lower, "-7.2"); ready(&d);
    d.number(&upper, "2.3"); ready(&d);
    assert_eq!(bounds(&d), [-7.2, 2.3], "new context keeps both endpoints live");
    save_snapshot(&d.w, 120, || d.input.dir.join("tonal-toolbar-custom.png"));

    // The complete range is available in the narrow bar's existing overflow.
    d.w.dispatch(UiAction::MovePanel { panel: Panel::Commands, target: DockTarget::Edge { edge: Edge::Left, outer: true }, viewport: [1600., 1000.] }); pump(180);
    assert!(!range.is_mapped());
    d.click_name(&format!("tile-{options}")); pump(150);
    let drawer = d.named("drawer-panel-ToolSettings");
    let lower = find_named(&drawer, "tool-setting-tonal_lower").unwrap();
    d.number(&lower, "-8.5"); ready(&d);
    assert_eq!(bounds(&d), [-8.5, 2.3]);
    d.click_name(&format!("tile-{options}")); pump(100);
    d.w.dispatch(UiAction::MovePanel { panel: Panel::Commands, target: DockTarget::Edge { edge: Edge::Top, outer: true }, viewport: [1600., 1000.] }); pump(180);
    let old = d.named("toolbar-setting-tonal_lower").downcast::<crate::number_control::NumberControl>().unwrap();
    assert!(old.is_mapped());
    assert!((old.value() + 8.5).abs() < 0.001);
    d.w.dispatch(UiAction::Invoke { command: CommandId::Brush }); pump(150);
    old.set_value(-9.); pump(80);
    assert!(state(&d.w).host_error.is_none(), "retired range cannot send stale edits");
    d.finish();
}

#[test]
#[ignore = "private Mutter: --native-test=native_toolbar_strength_preview_input"]
fn native_toolbar_strength_preview_input() {
    let mut d=Driver::new("art.capycanvas.ToolbarStrengthPreview");
    restore(&d,WorkspacePreset::Painter);
    let history=|d:&Driver| {let s=ui_session(&d.w);let e=s.engine();(e.document().revision,e.can_undo(),e.can_redo(),e.metrics().committed_strokes)};
    let before=history(&d);let mut reports=Vec::new();let mut defaults=Vec::new();
    for theme in [Theme::Light,Theme::Dark] {
        d.w.dispatch(UiAction::SetTheme {theme:Some(theme)});
        for (id,name,loading,strength) in [(2,"Pencil",0.7,0.7),(25,"Pointy",0.75,0.7),(26,"ShadingPencil",0.65,0.63),(27,"Charcoal",0.55,0.85),(6,"Chalk",0.15,0.75),(17,"Pastel",0.6,0.85),(43,"Crayon",0.9,0.7)] {
            d.w.dispatch(UiAction::SelectBrush {id});pump(80);let s=state(&d.w);
            let ids=s.tool_settings.iter().map(|f|f.id).collect::<Vec<_>>();assert_eq!(ids,["size","flow","grain_depth","material_hardness","smoothing_strength","angle","opacity"]);
            let smoothing=s.tool_settings.iter().find(|f|f.id=="smoothing_strength").unwrap();assert_eq!(smoothing.group_id,"");assert_eq!(smoothing.label.as_ref(),"Smoothing");assert_eq!((smoothing.numeric.min,smoothing.numeric.max,smoothing.numeric.scale),(0.,1.,100.));
            assert_eq!(s.tool_settings.iter().find(|f|f.id=="flow").unwrap().value,strength,"{name}: authored Strength default");
            let material=s.tool_settings.iter().find(|f|f.id=="material_hardness").unwrap();assert_eq!(material.label.as_ref(),"Material hardness");assert_eq!((material.numeric.max,material.numeric.scale),(1.,100.));assert!((material.value-loading).abs()<1e-6,"{name}: authored Material hardness default");
            defaults.push(serde_json::json!({"theme":format!("{theme:?}"),"brush":name,"preset":id,"fields":s.tool_settings}));
            d.capture_canvas(&format!("default-{name}-{theme:?}.png"));
        }
    }
    for theme in [Theme::Light,Theme::Dark] {
        d.w.dispatch(UiAction::SetTheme {theme:Some(theme)});
        for (id,name) in [(2,"Pencil"),(25,"Pointy"),(43,"Crayon"),(3,"Eraser"),(10,"Smudge")] {
            d.w.dispatch(UiAction::SelectBrush {id});
            for (field,value) in [("size",64.),("opacity",1.),("flow",0.25)] {d.w.dispatch(UiAction::SetToolSetting {id:field.into(),value});}
            d.w.dispatch(UiAction::Customize {action:CustomizationAction::CloseExpanded});pump(250);
            let tile=component_id(&d,ToolbarControl::BrushStrengthSlider);
            d.click_name(&format!("tile-{tile}"));
            let mut popup=descendant::<gtk::Popover>(&d.named(&format!("tile-{tile}")).parent().unwrap())
                .filter(|p|p.widget_name()=="brush-slider-preview")
                .or_else(||find_named(d.w.window.upcast_ref(),"brush-slider-preview").and_then(|p|p.downcast::<gtk::Popover>().ok())).unwrap();
            until(||popup.is_mapped(),"Strength popup mapped");
            let mut area=popup.child().and_downcast::<gtk::Overlay>().unwrap().child().unwrap();
            let mut low=Vec::new();let delivered=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||until(||{low=slider_stamp_pixels(&area);low.iter().any(|&v|v>0)},"GPU Strength stamp delivered")));
            if let Err(failure)=delivered {
                capture_popover(&popup,d.input.dir.join(format!("failed-strength-{name}-{theme:?}.png")).to_str().unwrap());
                let probe={let mut s=ui_session_mut(&d.w);let context=s.state().toolbar_context();s.toolbar_stamp(context,None)};
                let diagnostic=serde_json::json!({"brush":name,"theme":format!("{theme:?}"),"area":[area.width(),area.height()],"mapped":area.is_mapped(),"alpha":low,"published":state(&d.w),"stamp_probe_after_timeout":probe});
                std::fs::write(d.input.dir.join("failed-strength.json"),serde_json::to_vec_pretty(&diagnostic).unwrap()).unwrap();
                std::panic::resume_unwind(failure);
            }
            let low_sum:u64=low.iter().map(|&v|v as u64).sum();
            capture_popover(&popup,d.input.dir.join(format!("strength-{name}-25-{theme:?}.png")).to_str().unwrap());
            d.w.dispatch(UiAction::SetToolSetting {id:"flow".into(),value:1.});
            assert!(slider_stamp_pixels(&area).iter().any(|&alpha| alpha > 0),
                "pending Strength retains the accepted preview");
            capture_popover(&popup,d.input.dir.join(format!("strength-{name}-pending-{theme:?}.png")).to_str().unwrap());
            let mut full=Vec::new();until(||{full=slider_stamp_pixels(&area);full.iter().map(|&v|v as u64).sum::<u64>()>low_sum},"Strength refreshes the existing popup image");
            assert!(popup.is_mapped());assert_eq!(popup.child().and_downcast::<gtk::Overlay>().unwrap().child().unwrap(),area,"value updates retain popup canvas");
            let full_sum:u64=full.iter().map(|&v|v as u64).sum();assert!(full_sum>low_sum,"{name}: Strength changes rendered alpha");
            if id == 2 {
                let track = d.named(&format!("component-slider-{tile}"));
                let vertical = track.height() > track.width();
                let at = |fraction| screen_point(&track, &d.w.window, if vertical { [0.5, 1. - fraction] } else { [fraction, 0.5] });
                let paints = super::preview_freshness::PreviewPaints::start(&area, || None);
                let mut events = vec![serde_json::json!({"point":at(0.25),"down":true})];
                events.extend((0..40).map(|i| serde_json::json!({"point":at(0.25 + 0.75 * i as f32 / 39.)})));
                d.input.perform(serde_json::Value::Array(events));
                paints.assert_nonempty(&format!("{theme:?}: Strength drag"));
                d.input.perform(serde_json::json!([{"down":false}]));
                d.click_name(&format!("tile-{tile}"));
                popup = d.named("brush-slider-preview").downcast::<gtk::Popover>().unwrap();
                area = popup.child().and_downcast::<gtk::Overlay>().unwrap().child().unwrap();
                until(|| slider_stamp_pixels(&area) == full, "released Strength paints the exact final GPU stamp");
            }

            assert!(full.iter().any(|&v|v>0&&v<255),"{name}: textured or soft contact edge");
            capture_popover(&popup,d.input.dir.join(format!("strength-{name}-100-{theme:?}.png")).to_str().unwrap());
            if id==25 {
                let width=area.width() as usize;let points=full.iter().enumerate().filter(|(_,v)|**v>8).map(|(i,_)|[i%width,i/width]).collect::<Vec<_>>();
                let span=|axis|points.iter().map(|p|p[axis]).max().unwrap()-points.iter().map(|p|p[axis]).min().unwrap()+1;
                let x=span(0);let y=span(1);assert!(x.max(y) as f32/x.min(y) as f32>1.1,"default Pointy at45 has an elongated contact: {x}x{y}");
            }
            if id==2 || id==43 {
                let depth=state(&d.w).tool_settings.iter().find(|f|f.id=="grain_depth").unwrap().value;
                d.w.dispatch(UiAction::SetToolSetting {id:"grain_depth".into(),value:0.});
                let mut flat=Vec::new();until(||{flat=slider_stamp_pixels(&area);flat.len()==full.len()&&flat.iter().zip(&full).filter(|(a,b)|a!=b).count()>50},"paper texture changes the open GPU stamp");
                d.w.dispatch(UiAction::SetToolSetting {id:"grain_depth".into(),value:depth});
                until(||slider_stamp_pixels(&area)==full,"restored texture reproduces exact GPU stamp");
            }
            d.w.dispatch(UiAction::SetToolSetting {id:"flow".into(),value:0.});
            until(||{let p=slider_stamp_pixels(&area);!p.is_empty()&&p.iter().all(|&v|v==0)},"Strength zero clears the popup contact");
            assert_eq!(history(&d),before,"popup work leaves artwork and Undo/Redo unchanged");
            capture_popover(&popup,d.input.dir.join(format!("strength-{name}-0-{theme:?}.png")).to_str().unwrap());
            reports.push(serde_json::json!({"theme":format!("{theme:?}"),"brush":name,"preset":id,"low_alpha_sum":low_sum,"full_alpha_sum":full_sum,"zero_empty":true,"history_unchanged":true,"fields":state(&d.w).tool_settings}));
            d.input.key(0xff1b);until(||!popup.is_mapped(),"Escape retires Strength preview");
        }
    }
    let output=std::env::var("LAYER_TEST_ARTIFACTS").unwrap_or_else(|_|d.input.dir.to_string_lossy().into_owned());
    std::fs::create_dir_all(&output).unwrap();std::fs::write(std::path::Path::new(&output).join("dry-defaults.json"),serde_json::to_vec_pretty(&defaults).unwrap()).unwrap();std::fs::write(std::path::Path::new(&output).join("strength-preview-results.json"),serde_json::to_vec_pretty(&reports).unwrap()).unwrap();d.finish();
}

fn slider_stamp_pixels(area:&gtk::Widget)->Vec<u8> {
    let width=area.width() as usize;let height=area.height() as usize;if width==0||height==0{return Vec::new();}
    let snapshot=gtk::Snapshot::new();let parent=area.parent().unwrap();parent.snapshot_child(area,&snapshot);
    let Some(node)=snapshot.to_node() else {return vec![0;width*height];};
    let texture=area.native().unwrap().renderer().unwrap().render_texture(node,Some(&gtk::graphene::Rect::new(0.,0.,width as f32,height as f32)));
    let mut bytes=vec![0;width*height*4];texture.download(&mut bytes,width*4);bytes.as_chunks::<4>().0.iter().map(|p|p[3]).collect()
}

fn slider_display_journey(d: &mut Driver, devices: &[&str], menus: bool) {
    for theme in [Theme::Light, Theme::Dark] {
        d.w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        restore(d, WorkspacePreset::Painter);
        d.w.dispatch(UiAction::SelectBrush { id: 2 });
        let panel = brush_panel(d);
        let size = component_id(d, ToolbarControl::BrushSizeSlider);
        let strength = component_id(d, ToolbarControl::BrushStrengthSlider);
        for tile in [size, strength] {
            if menus {
                for (option, label) in [(0, "Show value"), (1, "Expand to fit")] {
                    if tile == size {
                        secondary_group_click(d, &d.named(&format!("component-slider-{tile}")));
                    } else {
                        let cap = d.named(&format!("tile-{tile}"));
                        let point = d.point(&cap);
                        d.input.perform(serde_json::json!([
                            contact("touch", "down", point), {"wait_ms":800}, contact("touch", "up", point)
                        ]));
                    }
                    let menu = d.w.popovers.borrow().iter().filter_map(|p| p.upgrade())
                        .find(|p| p.has_css_class("panel-context-menu") && p.is_visible())
                        .expect("slider display menu opens from track or cap");
                    let item = find_menu_item(menu.upcast_ref(), label).unwrap();
                    assert!(item.is_mapped());
                    capture_popover(&menu, d.input.dir.join(format!("slider-display-menu-{theme:?}-{tile}-{option}.png")).to_str().unwrap());
                    d.click(&item);
                }
            } else {
                d.w.dispatch(UiAction::Customize { action: CustomizationAction::SetSliderStyle {
                    panel, tile, style: ToolbarSliderStyle { show_value: true, expand: true },
                } });
            }
        }
        d.w.dispatch(UiAction::MovePanel { panel, target: DockTarget::Float { position: [260., 400.] },
            viewport: [1600., 1000.] });
        pump(150);
        let mut workspace = state(&d.w).workspace;
        let extras: Vec<_> = workspace.layout.panel(panel).unwrap().tiles().iter()
            .filter(|tile| tile.control.slider().is_none()).map(|tile| tile.id).collect();
        for tile in extras { workspace.layout.remove_tool(panel, tile).unwrap(); }
        let group = workspace.layout.panel_group(panel).unwrap();
        let config = workspace.layout.panel(panel).unwrap();
        let [width, _] = config.tile_style.size();
        let gap = config.tile_style.gap();
        let floating = workspace.layout.floating.iter_mut().find(|f| f.root.id() == group).unwrap();
        floating.toolbar_layout = FloatingToolbarLayout::Compact;
        floating.width = width * 2. + gap;
        floating.height = Some(420.);
        d.w.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(workspace) });
        d.w.dispatch(UiAction::SetBrushSize { value: 24. });
        d.w.dispatch(UiAction::SetBrushStrength { value: 1. });
        pump(250);
        let scale = d.named(&format!("component-slider-{size}"));
        let strength_scale = d.named(&format!("component-slider-{strength}"));
        let a = scale.compute_bounds(&d.w.window).unwrap();
        let b = strength_scale.compute_bounds(&d.w.window).unwrap();
        d.capture_canvas(&format!("slider-display-layout-{theme:?}.png"));
        assert!(a.x() + a.width() <= b.x(), "Size {a:?}, Strength {b:?}, group {:?}, strip {}x{}, configured {:?}",
            d.w.resolved().groups.iter().find(|g| g.id == group),
            scale.parent().unwrap().parent().unwrap().width(), scale.parent().unwrap().parent().unwrap().height(),
            state(&d.w).workspace.layout.panel(panel).unwrap());
        assert!((a.y() - b.y()).abs() <= 1. && (a.height() - b.height()).abs() <= 1.);
        assert!(a.height() > 300. && b.height() > 300.);
        let label = d.named(&format!("slider-value-{strength}"));
        assert_eq!(label.downcast_ref::<gtk::Label>().unwrap().text(), "100");
        d.w.dispatch(UiAction::SetBrushStrength { value: 0.1 });
        assert_eq!(label, d.named(&format!("slider-value-{strength}")));
        assert_eq!(label.downcast_ref::<gtk::Label>().unwrap().text(), "10");
        d.capture_canvas(&format!("slider-display-{theme:?}.png"));
        let expanded=state(&d.w).workspace;
        let mut compact=expanded.clone();
        compact.layout.floating.iter_mut().find(|f|f.root.id()==group).unwrap().height=Some(100.);
        d.w.dispatch(UiAction::RestoreWorkspace{workspace:Box::new(compact)});pump(250);
        for id in [size,strength] {
            let readout=d.named(&format!("slider-value-{id}"));
            assert!(!readout.is_mapped(),"short slider hides enabled readout");
            let cap=d.named(&format!("tile-{id}"));d.click(&cap);pump(150);
            let preview=d.named("brush-slider-preview").downcast::<gtk::Popover>().unwrap();
            assert!(preview.is_mapped(),"short slider cap still opens its preview");preview.popdown();pump(100);
        }
        assert!(state(&d.w).workspace.layout.panel(panel).unwrap().tiles().iter().all(|tile|tile.slider_style.show_value),"short fitting retains Show value preference");
        d.w.dispatch(UiAction::RestoreWorkspace{workspace:Box::new(expanded)});pump(250);
        for id in [size,strength] {assert!(d.named(&format!("slider-value-{id}")).is_mapped(),"enlarging restores slider readout");}
        let scale=d.named(&format!("component-slider-{size}"));
        let strength_scale=d.named(&format!("component-slider-{strength}"));
        let label=d.named(&format!("slider-value-{strength}"));
        for &device in devices {
            for id in [size, strength] {
                let track = d.named(&format!("component-slider-{id}"));
                let value = |d: &Driver| state(&d.w).toolbar_component(if id == size {
                    ToolbarControl::BrushSizeSlider
                } else { ToolbarControl::BrushStrengthSlider }).unwrap().numeric.unwrap().value;
                let from = screen_point(&track, &d.w.window, [0.5, 0.8]);
                let to = screen_point(&track, &d.w.window, [0.5, 0.2]);
                drag(d, device, from, from, false);
                let low = value(d);
                drag(d, device, from, to, false);
                assert!(value(d) > low, "{device}: expanded slider increases upward");
                assert!(d.w.workspace_drag.borrow().is_none());
            }
        }
        if std::env::var_os("LAYER_SLIDER_DISPLAY_MOTION").is_some() {
            slider_display_motion(d, size, strength, theme);
        }
        d.w.dispatch(UiAction::Invoke { command: CommandId::Eyedropper });
        pump(150);
        assert!(!scale.is_sensitive() && !strength_scale.is_sensitive());
        assert_eq!(label.downcast_ref::<gtk::Label>().unwrap().text(), "");
    }
}

fn slider_display_motion(d: &mut Driver, size: u32, strength: u32, theme: Theme) {
    let clock = d.w.surface.frame_clock().unwrap();
    let mut reports = Vec::new();
    d.input.settle_ms = 0;
    d.input.timeout = Duration::from_secs(30);
    for id in [size, strength] {
        let track = d.named(&format!("component-slider-{id}"));
        let window = d.w.window.clone();
        let point = |position| screen_point(&track, &window, [0.5, position]);
        drag(d, "mouse", point(0.2), point(0.8), false);
        for run in 0..3 {
            d.input.perform(serde_json::json!([contact("mouse", "down", point(0.2))]));
            pump(100);
            let timings = Rc::new(RefCell::new(Vec::new()));
            let value = Rc::new(Cell::new(track.clone().downcast::<gtk::Scale>().unwrap().value()));
            let handler = clock.connect_after_paint(glib::clone!(#[strong] timings, #[strong] value, #[weak] track,
                move |clock| {
                    let current = track.downcast_ref::<gtk::Scale>().unwrap().value();
                    if value.replace(current) != current && let Some(timing) = clock.current_timings() {
                        timings.borrow_mut().push(timing);
                    }
                }));
            let events: Vec<_> = (0..1500).map(|step| {
                let phase = (step as f32 / 1500. * 16.) % 2.;
                contact("mouse", "move", point(if phase < 1. { 0.2 + 0.6 * phase } else { 0.8 - 0.6 * (phase - 1.) }))
            }).collect();
            d.input.perform(serde_json::Value::Array(events));
            clock.disconnect(handler);
            d.input.perform(serde_json::json!([contact("mouse", "up", point(0.2))]));
            pump(100);
            let mut presented: Vec<_> = timings.borrow().iter().filter(|t| t.is_complete() && t.presentation_time() > 0)
                .map(|t| t.presentation_time()).collect();
            presented.sort_unstable(); presented.dedup();
            assert!(presented.len() > 2);
            let seconds = (presented.last().unwrap() - presented[0]) as f64 / 1_000_000.;
            assert!(seconds >= 5.);
            let mut gaps: Vec<_> = presented.windows(2).map(|p| (p[1] - p[0]) as f64 / 1000.).collect();
            gaps.sort_by(f64::total_cmp);
            reports.push(serde_json::json!({"slider":if id == size { "size" } else { "strength" }, "run":run,
                "theme":format!("{theme:?}"), "seconds":seconds, "presentation_hz":(presented.len()-1) as f64 / seconds,
                "gap_p99_ms":gaps[gaps.len()*99/100]}));
        }
    }
    std::fs::write(d.input.dir.join(format!("slider-display-motion-{theme:?}.json")),
        serde_json::to_vec_pretty(&reports).unwrap()).unwrap();
    d.input.settle_ms = 180;
}

#[test]
#[ignore = "private Mutter: --native-test=native_toolbar_slider_display_input"]
fn native_toolbar_slider_display_input() {
    let mut d = Driver::new("art.capycanvas.ToolbarSliderDisplay");
    slider_display_journey(&mut d, &["mouse", "touch"], true);
    d.finish();
}

#[test]
#[ignore = "private Mutter: --native-test=native_toolbar_slider_display_pen_input --tablet"]
fn native_toolbar_slider_display_pen_input() {
    let mut d = Driver::new("art.capycanvas.ToolbarSliderDisplayPen");
    slider_display_journey(&mut d, &["pen"], false);
    d.finish();
}

#[test]
#[ignore = "private Mutter: --native-test=native_toolbar_slider_design_gallery"]
fn native_toolbar_slider_design_gallery() {
    let d = Driver::new("art.capycanvas.ToolbarSliderDesign");
    let css = gtk::CssProvider::new();
    css.load_from_path(concat!(env!("CARGO_MANIFEST_DIR"), "/src/style.css"));
    gtk::style_context_add_provider_for_display(&gdk::Display::default().unwrap(), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
    let styles = [TileStyle::Small, TileStyle::Medium, TileStyle::Large, TileStyle::MediumLabeled, TileStyle::Labeled];
    let mut layout = DockLayout::default();
    layout.bands.clear();
    layout.canvas_info.visible = false;
    layout.canvas_bar = false;
    let mut records = Vec::new();
    let (mut x, mut y) = (40., 500.);
    for axis in [Axis::Vertical, Axis::Horizontal] {
        for style in styles {
            let panel = layout.add_toolbar(None, &format!("{axis:?} {style:?}"), &[
                ToolbarControl::BrushSizeSlider, ToolbarControl::BrushStrengthSlider,
            ]).unwrap();
            let config = layout.panels.iter_mut().find(|p| p.id == panel).unwrap();
            config.tile_style = style;
            let PanelContent::Toolbar { tiles, .. } = &mut config.content else { unreachable!() };
            for tile in tiles.iter_mut() { tile.slider_style = ToolbarSliderStyle { show_value: true, expand: true }; }
            let ids = tiles.iter().map(|t| t.id).collect::<Vec<_>>();
            let [w, h] = style.size();
            let gap = style.gap();
            layout.move_panel([1600., 1000.], panel, DockTarget::Float { position: [40., 70.] }).unwrap();
            let group = layout.panel_group(panel).unwrap();
            let floating = layout.floating.iter_mut().find(|f| f.root.id() == group).unwrap();
            floating.toolbar_layout = if axis == Axis::Vertical { FloatingToolbarLayout::Compact } else { FloatingToolbarLayout::Horizontal };
            floating.width = if axis == Axis::Vertical { w * 2. + gap } else { 1160. };
            floating.height = Some(if axis == Axis::Vertical { 360. } else { h });
            floating.position = if axis == Axis::Vertical { let p = [x, 70.]; x += w * 2. + gap + 24.; p }
                else { let p = [40., y]; y += h + 16.; p };
            records.push((axis, style, ids));
        }
    }
    layout.validate().unwrap();
    d.w.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout, ..WorkspaceState::default() }) });
    d.w.dispatch(UiAction::SelectBrush { id: 2 });
    let output = std::env::var_os("LAYER_TEST_ARTIFACTS").map(std::path::PathBuf::from).unwrap_or_else(|| d.input.dir.clone());
    std::fs::create_dir_all(&output).unwrap();
    for theme in [Theme::Light, Theme::Dark] {
        d.w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        for (name, color, size, strength) in [
            ("red", [0.62, 0.22, 0.16, 1.], 430., 0.95),
            ("blue", [0.16, 0.48, 0.82, 1.], 24., 0.4),
            ("white", [1., 1., 1., 1.], 2048., 1.),
            ("black", [0., 0., 0., 1.], 0.5, 0.1),
        ] {
            d.w.dispatch(UiAction::SetColor { rgba: color });
            d.w.dispatch(UiAction::SetBrushSize { value: size });
            d.w.dispatch(UiAction::SetBrushStrength { value: strength });
            pump(400);
            for (axis, style, ids) in &records {
                for &id in ids {
                    let label = d.named(&format!("slider-value-{id}")).downcast::<gtk::Label>().unwrap();
                    let unit = d.named(&format!("slider-unit-{id}")).downcast::<gtk::Label>().unwrap();
                    assert!(label.is_mapped(), "{axis:?}/{style:?}: visible value");
                    assert!(unit.is_mapped(), "{axis:?}/{style:?}: visible unit");
                    assert_eq!(unit.text(), if id == ids[0] { "px" } else { "%" });
                    let metrics = toolbar_slider_readout_metrics(*style, *axis, &label.text());
                    assert_eq!(label.parent().unwrap().downcast::<gtk::Box>().unwrap().orientation(),
                        if metrics.units_below { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal });
                    if *axis == Axis::Horizontal || matches!(style, TileStyle::Large | TileStyle::MediumLabeled | TileStyle::Labeled)
                        || (*style == TileStyle::Medium && metrics.units_below) {
                        for text in [&label, &unit] {
                            assert_eq!(text.layout().pixel_size().1, text.create_pango_layout(Some(&text.text())).pixel_size().1,
                                "{axis:?}/{style:?}: keep standard font size when it fits");
                        }
                    }
                    assert!(!label.text().contains("px") && !label.text().contains('%'));
                    assert!(find_named(d.w.window.upcast_ref(), &format!("slider-value-preview-{id}")).is_none(), "plain readout has no tip preview");
                    assert!(label.layout().pixel_size().0 <= label.width(), "{axis:?}/{style:?}: shaped number fits its readout");
                    let bounds = label.compute_bounds(&label.parent().unwrap()).unwrap();
                    assert!(bounds.x() >= -0.1 && bounds.x() + bounds.width() <= label.parent().unwrap().width() as f32 + 0.1,
                        "{axis:?}/{style:?}: value fits caption: {bounds:?}");
                    let cap = d.named(&format!("tile-{id}"));
                    let ink_bounds = |label: &gtk::Label| {
                        let bounds = label.compute_bounds(&cap).unwrap();
                        let (x, y) = label.layout_offsets();
                        let ink = label.layout().pixel_extents().0;
                        Bounds { x: bounds.x() + (x + ink.x()) as f32, y: bounds.y() + (y + ink.y()) as f32,
                            width: ink.width() as f32, height: ink.height() as f32 }
                    };
                    let number_ink = ink_bounds(&label);
                    let unit_ink = ink_bounds(&unit);
                    for ink in [number_ink, unit_ink] {
                        assert!(ink.x >= metrics.inset - 0.5 && ink.y >= metrics.inset - 0.5
                            && ink.x + ink.width <= cap.width() as f32 - metrics.inset + 0.5
                            && ink.y + ink.height <= cap.height() as f32 - metrics.inset + 0.5,
                            "{axis:?}/{style:?}: {ink:?} needs {}px margins inside {}x{}", metrics.inset, cap.width(), cap.height());
                    }
                    if metrics.units_below {
                        assert!(unit_ink.y >= number_ink.y + number_ink.height + 1.);
                    } else {
                        assert!(unit_ink.x >= number_ink.x + number_ink.width + 1.);
                    }
                }
            }
            let image = crate::snapshot(&d.w);
            image.save_to_png(output.join(format!("gallery-{theme:?}-{name}.png"))).unwrap();
            if name == "red" {
                for (axis, style, ids) in &records {
                    let root = d.named(&format!("component-slider-{}", ids[0])).parent().unwrap().parent().unwrap();
                    let parent = root.parent().unwrap();
                    let bounds = root.compute_bounds(&parent).unwrap();
                    let snapshot = gtk::Snapshot::new();
                    parent.snapshot_child(&root, &snapshot);
                    let texture = root.native().unwrap().renderer().unwrap().render_texture(snapshot.to_node().unwrap(), Some(&bounds));
                    texture.save_to_png(output.join(format!("detail-{theme:?}-{axis:?}-{style:?}.png"))).unwrap();
                }
            }
        }
    }
    for theme in [Theme::Light, Theme::Dark] {
        d.w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        d.w.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState {
            layout: WorkspacePreset::Illustrator.layout(Platform::Gtk), ..WorkspaceState::default()
        }) });
        d.w.dispatch(UiAction::SetBrushSize { value: 430. });
        pump(350);
        let resolved = d.w.resolved();
        let tools = resolved.groups.iter().find(|group| group.active == Panel::Toolbar).unwrap();
        assert_eq!(tools.bounds.width, 74.);
        assert_eq!(tools.bounds.height, 420.);
        let size = d.named(&format!("component-slider-{}", component_id(&d, ToolbarControl::BrushSizeSlider)));
        assert!(size.is_mapped());
        assert!(size.compute_bounds(&d.w.window).unwrap().y() > tools.bounds.y + tools.bounds.height);
        crate::snapshot(&d.w).save_to_png(output.join(format!("paint-tablet-{theme:?}.png"))).unwrap();
    }
    d.finish();
}
