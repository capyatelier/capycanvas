//! Workspace-owned window-bar items. No dock panels or native widgets live here.
use crate::*;
use serde::{Deserialize, Serialize};

pub const WORKSPACE_SWITCHER_MAX_CONTENT_WIDTH: u32 = 420;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeaderSize {
    #[default]
    Small,
    Medium,
    Large,
}
impl HeaderSize {
    pub const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];
    pub fn id(self) -> &'static str {
        match self { Self::Small => "small", Self::Medium => "medium", Self::Large => "large" }
    }
    pub fn localized_label(self, localization: &Localizer) -> std::sync::Arc<str> {
        localization.text(match self { Self::Small => MessageId::WORKSPACE_SIZE_SMALL, Self::Medium => MessageId::WORKSPACE_SIZE_MEDIUM, Self::Large => MessageId::WORKSPACE_SIZE_LARGE })
    }
    pub fn canonical_label(self) -> std::sync::Arc<str> { self.localized_label(&Localizer::shared(UiLanguage::English)) }
    pub fn tooltip(self, localization: &Localizer) -> String {
        let mut args = FluentArgs::new(); args.set("size", self.localized_label(localization).to_string());
        localization.format(MessageId::WORKSPACE_HEADER_SIZE_TOOLTIP, &args)
    }
    pub fn tile(self) -> f32 {
        match self {
            Self::Small => 36.,
            Self::Medium => 48.,
            Self::Large => 60.,
        }
    }
    pub fn icon(self) -> i32 {
        match self {
            Self::Small => 20,
            Self::Medium => 28,
            Self::Large => 36,
        }
    }
    pub fn capy_icon(self) -> i32 {
        (self.tile() * 440. / 512.).round() as i32
    }
    pub fn height(self) -> f32 {
        self.tile() + 2. * self.item_gap()
    }
    pub fn item_gap(self) -> f32 {
        self.tile() / 6.
    }
    pub fn native_geometry(self, width: f32, control_widths: [f32; 2], recovery: bool) -> HeaderNativeGeometry {
        let controls = std::array::from_fn(|side| Bounds {
            x: if side == 0 { self.item_gap() } else { width - control_widths[side] - self.item_gap() },
            y: self.item_gap(), width: control_widths[side], height: self.tile(),
        });
        let mut insets = control_widths.map(|w| if w > 0. { w + self.item_gap() } else { 0. });
        let recovery = recovery.then(|| {
            insets[1] += self.recovery_inset();
            self.recovery_bounds(width, insets[1])
        });
        HeaderNativeGeometry { controls, insets, recovery }
    }
    pub fn recovery_inset(self) -> f32 {
        self.tile() + self.item_gap()
    }
    pub fn recovery_bounds(self, width: f32, trailing_inset: f32) -> Bounds {
        Bounds { x: width - trailing_inset, y: self.item_gap(), width: self.tile(), height: self.tile() }
    }
    /// Space between joined tiles and drawing tabs, matching toolbar tiles.
    pub fn gap(self) -> f32 {
        match self {
            Self::Small | Self::Medium => TileStyle::Small.gap(),
            Self::Large => TileStyle::Large.gap(),
        }
    }
}

const HEADER_GRIP: f32 = 20.;
const HEADER_COLLAPSE_ORDER: [HeaderItem; 2] = [HeaderItem::Workspaces, HeaderItem::MenuLabels];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeaderZone {
    Left,
    Center,
    Right,
}
impl HeaderZone {
    pub const ALL: [Self; 3] = [Self::Left, Self::Center, Self::Right];
    pub fn index(self) -> usize {
        match self {
            Self::Left => 0,
            Self::Center => 1,
            Self::Right => 2,
        }
    }
    pub fn id(self) -> &'static str {
        match self { Self::Left => "left", Self::Center => "center", Self::Right => "right" }
    }
    pub fn localized_label(self, localization: &Localizer) -> std::sync::Arc<str> {
        localization.text(match self { Self::Left => MessageId::WORKSPACE_HEADER_ZONE_LEFT, Self::Center => MessageId::WORKSPACE_HEADER_ZONE_CENTER, Self::Right => MessageId::WORKSPACE_HEADER_ZONE_RIGHT })
    }
    pub fn canonical_label(self) -> std::sync::Arc<str> { self.localized_label(&Localizer::shared(UiLanguage::English)) }

    pub fn overflow_label(self, localization: &Localizer) -> std::sync::Arc<str> {
        localization.text(match self { Self::Left => MessageId::WORKSPACE_HEADER_MORE_LEFT, Self::Center => MessageId::WORKSPACE_HEADER_MORE_CENTER, Self::Right => MessageId::WORKSPACE_HEADER_MORE_RIGHT })
    }

}

pub fn capy_icon_menu(localization: &Localizer) -> ContextMenu {
    ContextMenu {
        title: HeaderItem::Capy.localized_label(localization),
        sections: vec![vec![change_icon_item(localization)]],
    }
}

fn change_icon_item(localization: &Localizer) -> ContextMenuItem {
    ContextMenuItem::command(
        localization.text(MessageId::SETTINGS_CHANGE_ICON).as_ref(),
        UiAction::Preferences { action: PreferenceAction::Reveal { id: PreferenceId::ZenIcon } },
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HeaderItem {
    Capy,
    Menu,
    MenuLabels,
    Settings,
    Fullscreen,
    Workspaces,
    DocumentTitle,
    Clock,
    Battery,
    Space,
    Tool { control: ToolbarControl },
}
impl HeaderItem {
    /// Native hosts retain their OS/menu fullscreen actions, not a title-bar tile.
    pub fn available_on(self, platform: Platform) -> bool {
        match self {
            Self::Fullscreen => platform.web(),
            Self::Menu | Self::MenuLabels => platform != Platform::Mac,
            _ => true,
        }
    }

    pub fn available_on_host(self, platform: Platform, gallery_available: bool) -> bool {
        self.available_on(platform)
            && !matches!(
                self,
                Self::Tool { control: ToolbarControl::Command { command: CommandId::Gallery } }
                    if !gallery_available
            )
    }

    pub const COMPONENTS: [Self; 10] = [
        Self::Capy,
        Self::Menu,
        Self::MenuLabels,
        Self::Settings,
        Self::Fullscreen,
        Self::Workspaces,
        Self::DocumentTitle,
        Self::Clock,
        Self::Battery,
        Self::Space,
    ];
    pub fn localized_label(self, localization: &Localizer) -> String {
    use crate::HeaderItem as H;
    localization.text(match self {
        H::Capy => MessageId::WORKSPACE_HEADER_CAPY, H::Menu => MessageId::WORKSPACE_HEADER_MENU,
        H::MenuLabels => MessageId::WORKSPACE_HEADER_MENU_LABELS, H::Settings => MessageId::WORKSPACE_HEADER_SETTINGS,
        H::Fullscreen => MessageId::WORKSPACE_HEADER_FULLSCREEN, H::Workspaces => MessageId::WORKSPACE_HEADER_WORKSPACES,
        H::DocumentTitle => MessageId::WORKSPACE_HEADER_DOCUMENT_TITLE, H::Clock => MessageId::WORKSPACE_HEADER_CLOCK,
        H::Battery => MessageId::WORKSPACE_HEADER_BATTERY, H::Space => MessageId::WORKSPACE_HEADER_SPACE,
        H::Tool { control } => return crate::tool_choice_localized(control, localization).label,
    }).to_string()
}
    pub fn canonical_label(self) -> String { self.localized_label(&Localizer::shared(UiLanguage::English)) }
    pub fn id(self) -> &'static str {
        match self {
            Self::Capy => "capy-(zen-mode)", Self::Menu => "main-menu", Self::MenuLabels => "menu-labels",
            Self::Settings => "settings", Self::Fullscreen => "full-screen", Self::Workspaces => "workspace-switcher",
            Self::DocumentTitle => "document-title", Self::Clock => "clock", Self::Battery => "battery", Self::Space => "space", Self::Tool { .. } => "tool",
        }
    }
    pub fn palette_label(self, localization: &Localizer) -> String {
        match self {
            Self::Capy => localization.text(MessageId::WORKSPACE_HEADER_COMPONENT_CAPY).to_string(),
            Self::Workspaces => localization.text(MessageId::WORKSPACE_WORKSPACES).to_string(),
            _ => self.localized_label(localization),
        }
    }
    pub fn drag_label(self, localization: &Localizer) -> String {
        header_drag_label(&self.palette_label(localization), localization)
    }
    pub fn singleton(self) -> bool {
        !matches!(self, Self::Tool { .. } | Self::Space)
    }
    pub fn slot_width(self, size: HeaderSize, measured: Option<f32>, compact: bool, editing: bool) -> f32 {
        let full = measured.map_or(size.tile(), |w| if w.is_nan() { 1. } else { w.clamp(1., 4096.) });
        let short = match self {
            Self::MenuLabels => size.tile(),
            Self::Workspaces => 144. + (size.tile() - TILE_SIZE).max(0.),
            Self::DocumentTitle => 80.,
            _ => full,
        };
        let content = if compact { short.min(full) } else { full };
        content + if editing { HEADER_GRIP } else { 0. }
    }
    pub fn activation(self, id: u32) -> Option<UiAction> {
        Some(match self {
            Self::Capy => UiAction::Invoke { command: CommandId::ZenMode },
            Self::Settings => UiAction::Invoke { command: CommandId::Settings },
            Self::Fullscreen => UiAction::Invoke { command: CommandId::Fullscreen },
            Self::Tool { control } => control.direct_gallery_action().unwrap_or(UiAction::ActivateHeaderItem { id }),
            _ => return None,
        })
    }
    pub fn title_bar_role(self, documents: usize) -> TitleBarRole {
        match self {
            Self::Clock | Self::Battery | Self::Space => TitleBarRole::TitleBar,
            Self::DocumentTitle if documents > 1 => TitleBarRole::Tabs,
            Self::DocumentTitle => TitleBarRole::TitleBar,
            Self::Tool { control } if crate::BubbleSource::tears_without_hold(control) => TitleBarRole::Tear,
            _ => TitleBarRole::Control,
        }
    }
    pub fn joins_bar(self) -> bool {
        matches!(
            self,
            Self::Menu | Self::Settings | Self::Fullscreen | Self::Tool { .. }
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeaderEntry {
    pub id: u32,
    pub item: HeaderItem,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeaderLayout {
    #[serde(default, deserialize_with = "crate::lenient::or_default")]
    pub size: HeaderSize,
    #[serde(default, deserialize_with = "saved_zones")]
    pub zones: [Vec<HeaderEntry>; 3],
    next_id: u32,
}
fn saved_zones<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<[Vec<HeaderEntry>; 3], D::Error> {
    let mut zones = crate::lenient::items::<serde_json::Value>(serde_json::Value::deserialize(deserializer)?).into_iter().map(crate::lenient::items);
    Ok(std::array::from_fn(|_| zones.next().unwrap_or_default()))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeaderGeometryRequest {
    pub model:HeaderLayout,
    pub editing:bool,
    pub documents:usize,
    pub width:f32,
    pub insets:[f32;2],
    #[serde(default)]
    pub caption_insets:[f32;3],
    pub metrics:Vec<HeaderMetric>,
}
impl HeaderGeometryRequest {
    pub fn resolve(self)->Result<serde_json::Value,String> {
        let Self {model,editing,documents,width,insets,caption_insets,metrics}=self;
        model.validate()?;
        let measured=|value:f32|value.is_finite()&&(0.0..1_000_000.0).contains(&value);
        if !measured(width)||width<=0.||!insets.into_iter().all(measured)||!caption_insets.into_iter().all(measured)||metrics.len()>128
            ||metrics.iter().enumerate().any(|(index,metric)|!measured(metric.width)
                ||metrics[..index].iter().any(|previous|previous.id==metric.id)) {
            return Err("Invalid title-bar measurements".into());
        }
        let mut geometry=model.resolve_documents(width,insets,&metrics,editing,documents);
        let [left,right,caption_height]=caption_insets;
        if !editing && caption_height>0. && caption_height<model.size.height() {
            for (x,span) in [(0.,left.min(width)),((width-right).max(0.),right.min(width))] {
                if span>0. {geometry.native_drag_regions.push(Bounds {x,y:caption_height,width:span,height:model.size.height()-caption_height});}
            }
        }
        serde_json::to_value(geometry).map_err(|error|error.to_string())
    }
}
pub fn header_frame(source:&str)->Result<serde_json::Value,String> {
    #[derive(Deserialize)]
    #[serde(tag="op",rename_all="snake_case")]
    enum Request {Geometry(HeaderGeometryRequest),TabDrag {delta:[f32;2]}}
    match serde_json::from_str(source).map_err(|error|error.to_string())? {
        Request::Geometry(request)=>request.resolve(),
        Request::TabDrag {delta}=>Ok(tab_drag_moves_window(delta).into()),
    }
}

impl Default for HeaderLayout {
    fn default() -> Self {
        Self::from_items(
            HeaderSize::Small,
            [
                vec![HeaderItem::Capy, HeaderItem::MenuLabels],
                vec![HeaderItem::DocumentTitle],
                vec![
                    HeaderItem::Workspaces,
                    HeaderItem::Clock,
                    HeaderItem::Battery,
                    HeaderItem::Settings,
                ],
            ],
        )
    }
}
impl HeaderLayout {
    /// Omit host-inapplicable controls from presentation and editing without
    /// changing the portable, saved arrangement or its stable item identities.
    pub fn projected_for(&self, platform: Platform) -> Self {
        self.projected_for_host(platform, true)
    }

    pub fn projected_for_host(&self, platform: Platform, gallery_available: bool) -> Self {
        let mut header = self.clone();
        for zone in &mut header.zones {
            zone.retain(|entry| entry.item.available_on_host(platform, gallery_available));
        }
        header
    }

    pub fn for_platform(platform: Platform) -> Self {
        Self::default().with_platform_controls(platform)
    }

    pub fn painter_for_platform(platform: Platform) -> Self {
        let mut header = Self::painter();
        header.replace_tool(CommandId::Lasso, CommandId::Select);
        header.with_platform_controls(platform)
    }

    pub(crate) fn replace_tool(&mut self, old: CommandId, new: CommandId) {
        let item = |command| HeaderItem::Tool { control: ToolbarControl::Command { command } };
        for entry in self.zones.iter_mut().flatten() {
            if entry.item == item(old) { entry.item = item(new); }
        }
    }

    pub(crate) fn has_tool(&self, control: ToolbarControl) -> bool {
        self.entries().any(|entry| entry.item == HeaderItem::Tool { control })
    }

    pub(crate) fn clear_ids(&mut self) {
        for entry in self.zones.iter_mut().flatten() {
            entry.id = 0;
        }
        self.next_id = 0;
    }

    fn with_platform_controls(mut self, platform: Platform) -> Self {
        if platform.web() {
            let settings = self.zones[2]
                .iter()
                .find(|entry| entry.item == HeaderItem::Settings)
                .map(|entry| entry.id);
            self.add(HeaderZone::Right, settings, &[HeaderItem::Fullscreen])
                .unwrap();
        }
        self.projected_for(platform)
    }

    pub(crate) fn capy_context_menu(&self, zen: bool, localization: &Localizer) -> Result<ContextMenu, String> {
        let zen = zen || !self.entries().any(|entry| entry.item == HeaderItem::Capy);
        let mut menu = if zen { ContextMenu::default() } else { self.context_menu_localized(None, false, localization)? };
        menu.title = if zen { CommandId::ZenMode.localized_label(localization).to_string() } else { HeaderItem::Capy.localized_label(localization) };
        menu.sections.push(vec![change_icon_item(localization)]);
        Ok(menu)
    }
    pub fn canonical_context_menu(&self, id: Option<u32>, editing: bool) -> Result<ContextMenu, String> {
        self.context_menu_localized(id, editing, &Localizer::shared(UiLanguage::English))
    }
    pub fn context_menu_localized(&self, id: Option<u32>, editing: bool, localization: &Localizer) -> Result<ContextMenu, String> {
        let entry =
            |label: &str, action: HeaderAction| ContextMenuItem::command(label, action.action());
        let mut sections = if editing {
            Vec::new()
        } else {
            vec![vec![ContextMenuItem::command(
                localization.text(MessageId::WORKSPACE_HEADER_CUSTOMIZE_MENU).as_ref(),
                UiAction::Invoke {
                    command: CommandId::CustomizeWorkspaceUi,
                },
            )]]
        };
        let mut title = localization.text(MessageId::WORKSPACE_HEADER_TITLE).to_string();
        if let Some(id) = id {
            let item = self.entry(id)?;
            title = item.item.localized_label(localization);
            if item.item == HeaderItem::Capy && !editing {
                return self.capy_context_menu(false, localization);
            }
            if !editing {
                return Ok(ContextMenu { title, sections });
            }
            let (zone, index) = self.location(id).unwrap();
            sections.push(
                HeaderZone::ALL
                    .into_iter()
                    .map(|destination| {
                        let mut item = entry(
                            &header_move_label(destination, localization),
                            HeaderAction::Move {
                                id,
                                zone: destination,
                                before: None,
                            },
                        );
                        item.enabled = destination != zone;
                        item
                    })
                    .collect(),
            );
            let items = &self.zones[zone.index()];
            let mut earlier = entry(
                &localization.text(MessageId::WORKSPACE_HEADER_MOVE_EARLIER),
                HeaderAction::Move {
                    id,
                    zone,
                    before: index.checked_sub(1).map(|i| items[i].id),
                },
            );
            earlier.enabled = index > 0;
            let mut later = entry(
                &localization.text(MessageId::WORKSPACE_HEADER_MOVE_LATER),
                HeaderAction::Move {
                    id,
                    zone,
                    before: items.get(index + 2).map(|e| e.id),
                },
            );
            later.enabled = index + 1 < items.len();
            sections.push(vec![
                earlier,
                later,
                entry(&localization.text(MessageId::WORKSPACE_HEADER_REMOVE), HeaderAction::Remove { id }),
            ]);
        }
        if editing {
            sections.push(vec![
                entry(&localization.text(MessageId::COMMON_DONE), HeaderAction::Edit { editing: false }),
                entry(&localization.text(MessageId::WORKSPACE_HEADER_CANCEL_CHANGES), HeaderAction::Cancel),
            ]);
        }
        Ok(ContextMenu { title, sections })
    }
    fn from_items(size: HeaderSize, zones: [Vec<HeaderItem>; 3]) -> Self {
        let mut next_id = 1;
        let zones = zones.map(|zone| {
            zone.into_iter()
                .map(|item| {
                    let entry = HeaderEntry { id: next_id, item };
                    next_id += 1;
                    entry
                })
                .collect()
        });
        Self {
            size,
            zones,
            next_id,
        }
    }
    pub fn painter() -> Self {
        use HeaderItem::*;
        let tool = |command| Tool {
            control: ToolbarControl::Command { command },
        };
        Self::from_items(
            HeaderSize::Medium,
            [
                vec![
                    Capy,
                    tool(CommandId::Gallery),
                    Menu,
                    Tool {
                        control: ToolbarControl::Panel {
                            panel: Panel::Adjustments,
                        },
                    },
                    tool(CommandId::Lasso),
                    tool(CommandId::ScaleRotate),
                ],
                vec![Workspaces],
                vec![
                    tool(CommandId::DrawingBrush),
                    tool(CommandId::Sculpt),
                    tool(CommandId::Eraser),
                    Tool { control: ToolbarControl::ToolSlot { slot: crate::ToolSlotId::Fill } },
                    Tool {
                        control: ToolbarControl::Panel {
                            panel: Panel::Layers,
                        },
                    },
                    Tool {
                        control: ToolbarControl::Color,
                    },
                ],
            ],
        )
    }
    pub fn entries(&self) -> impl Iterator<Item = &HeaderEntry> {
        self.zones.iter().flatten()
    }
    pub fn entry(&self, id: u32) -> Result<&HeaderEntry, String> {
        self.entries()
            .find(|e| e.id == id)
            .ok_or_else(|| "The title-bar item no longer exists".into())
    }
    pub fn location(&self, id: u32) -> Option<(HeaderZone, usize)> {
        HeaderZone::ALL.into_iter().find_map(|zone| {
            self.zones[zone.index()]
                .iter()
                .position(|e| e.id == id)
                .map(|i| (zone, i))
        })
    }
    pub(crate) fn retain_admitted(&mut self) {
        for zone in &mut self.zones {
            zone.retain(|entry| match entry.item {
                HeaderItem::Tool { control } => control.validate().is_ok() && !control.is_component(),
                _ => true,
            });
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        let entries: Vec<_> = self.entries().collect();
        if entries.len() > 128 || self.next_id == 0 || self.next_id == u32::MAX {
            return Err("Too many title-bar items".into());
        }
        for (i, e) in entries.iter().enumerate() {
            if e.id == 0
                || e.id >= self.next_id
                || entries[..i]
                    .iter()
                    .any(|p| p.id == e.id || (e.item.singleton() && p.item == e.item))
            {
                return Err("Invalid title-bar item identity".into());
            }
            if let HeaderItem::Tool { control } = e.item {
                control.validate()?;
                if control.is_component() {
                    return Err("Place this component in a toolbar".into());
                }
            }
        }
        Ok(())
    }
    pub fn add(
        &mut self,
        zone: HeaderZone,
        before: Option<u32>,
        items: &[HeaderItem],
    ) -> Result<(), String> {
        let mut next = self.clone();
        let index = next.insertion(zone, before)?;
        let mut entries = Vec::new();
        for item in items {
            entries.push(HeaderEntry {
                id: next.next_id,
                item: *item,
            });
            next.next_id = next
                .next_id
                .checked_add(1)
                .ok_or("Window-bar item IDs exhausted")?;
        }
        next.zones[zone.index()].splice(index..index, entries);
        next.validate()?;
        *self = next;
        Ok(())
    }
    pub(crate) fn insertion(&self, zone: HeaderZone, before: Option<u32>) -> Result<usize, String> {
        let entries = &self.zones[zone.index()];
        before.map_or(Ok(entries.len()), |id| {
            entries
                .iter()
                .position(|e| e.id == id)
                .ok_or_else(|| "The destination item no longer exists".into())
        })
    }
    pub fn move_item(
        &mut self,
        id: u32,
        zone: HeaderZone,
        before: Option<u32>,
    ) -> Result<(), String> {
        let (source, index) = self
            .location(id)
            .ok_or("The title-bar item no longer exists")?;
        self.insertion(zone, before)?;
        if before == Some(id) {
            return Ok(());
        }
        let entry = self.zones[source.index()].remove(index);
        let index = self.insertion(zone, before)?;
        self.zones[zone.index()].insert(index, entry);
        Ok(())
    }
    fn is_drawing_name(&self, id: u32) -> bool {
        self.entry(id).is_ok_and(|entry| entry.item == HeaderItem::DocumentTitle)
    }
    pub fn remove(&mut self, id: u32) -> Result<(), String> {
        let (zone, index) = self
            .location(id)
            .ok_or("The title-bar item no longer exists")?;
        self.zones[zone.index()].remove(index);
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanvasInfoLayout {
    pub visible: bool,
}
impl Default for CanvasInfoLayout {
    fn default() -> Self {
        Self { visible: true }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeaderMenuPresentation {
    None,
    MenuBar,
    MainMenu,
    Overflow { zone: HeaderZone, labels: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnsavedMark { Name, MainMenu, Overflow(HeaderZone), Window }

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HeaderPresentation {
    /// Zero until the host implements this header projection.
    pub height: f32,
    pub items: Vec<HeaderItemBounds>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub menu: Option<HeaderMenuPresentation>,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeaderItemBounds {
    pub id: u32,
    pub bounds: Bounds,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct HeaderMetric {
    pub id: u32,
    pub width: f32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeaderNativeGeometry {
    pub controls: [Bounds; 2],
    pub insets: [f32; 2],
    pub recovery: Option<Bounds>,
}
/// What a primary drag outside customization does. Title-bar areas keep the
/// native caption; controls move the window past slop instead of clicking.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TitleBarRole {
    TitleBar,
    Control,
    Tabs,
    Tear,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct HeaderItemRole {
    pub id: u32,
    pub role: TitleBarRole,
}
pub fn tab_drag_moves_window(delta: [f32; 2]) -> bool {
    delta.into_iter().all(f32::is_finite) && delta[1].abs() > delta[0].abs()
}
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct HeaderGeometry {
    pub size: HeaderSize,
    #[serde(default)]
    pub top_inset: f32,
    pub capy_item: Option<u32>,
    pub zen_button: Bounds,
    pub items: Vec<HeaderItemBounds>,
    pub zones: [Bounds; 3],
    pub overflow: [Option<Bounds>; 3],
    pub hidden: [Vec<u32>; 3],
    pub compact: Vec<u32>,
    pub bars: Vec<HeaderBar>,
    pub native_drag_regions: Vec<Bounds>,
    pub roles: Vec<HeaderItemRole>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery: Option<Bounds>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HeaderBar {
    pub bounds: Bounds,
    pub items: Vec<u32>,
    pub overflow: Option<usize>,
}

impl HeaderGeometry {
    pub fn measured_items<'a>(&'a self, model: &'a HeaderLayout) -> impl Iterator<Item = HeaderItemBounds> + 'a {
        let hidden = self.hidden.iter().zip(self.overflow).flat_map(|(ids, bounds)| {
            bounds.into_iter().flat_map(move |bounds| ids.iter().map(move |&id| HeaderItemBounds { id, bounds }))
        });
        self.items.iter().copied().chain(hidden.filter(|item| !model.is_drawing_name(item.id))).filter(|item| model.entry(item.id).is_ok())
    }

    pub fn menu_presentation(&self, model: &HeaderLayout, compact_threshold: f32) -> HeaderMenuPresentation {
        let item_kind = |id: u32| model.entry(id).ok().map(|e| e.item);
        if self.items.iter().any(|item| {
            item_kind(item.id) == Some(HeaderItem::MenuLabels)
                && !self.compact.contains(&item.id)
                && item.bounds.width >= compact_threshold
        }) {
            return HeaderMenuPresentation::MenuBar;
        }
        if self.items.iter().any(|item| matches!(item_kind(item.id), Some(HeaderItem::Menu | HeaderItem::MenuLabels)))
            || self.recovery.is_some_and(|b| b.width > 0. && b.height > 0.)
        {
            return HeaderMenuPresentation::MainMenu;
        }
        for (zone, hidden) in self.hidden.iter().enumerate() {
            if self.overflow[zone].is_none() { continue; }
            if let Some(item) = hidden.iter().find_map(|&id| match item_kind(id) {
                Some(item @ (HeaderItem::Menu | HeaderItem::MenuLabels)) => Some(item),
                _ => None,
            }) {
                return HeaderMenuPresentation::Overflow {
                    zone: HeaderZone::ALL[zone],
                    labels: item == HeaderItem::MenuLabels,
                };
            }
        }
        HeaderMenuPresentation::None
    }

    pub fn total_height(&self) -> f32 {
        self.size.height() + self.top_inset
    }

    pub fn offset_y(&mut self, top: f32) {
        if !top.is_finite() || top <= 0.0 {
            return;
        }
        self.top_inset += top;
        if self.zen_button.height > 0.0 {
            self.zen_button.y += top;
        }
        for item in &mut self.items {
            item.bounds.y += top;
        }
        for zone in &mut self.zones {
            zone.y += top;
        }
        for overflow in self.overflow.iter_mut().flatten() {
            overflow.y += top;
        }
        for bar in &mut self.bars {
            bar.bounds.y += top;
        }
        for region in &mut self.native_drag_regions {
            region.y += top;
        }
        if let Some(recovery) = &mut self.recovery {
            recovery.y += top;
        }
    }

    pub fn role_at(&self, point: [f32; 2]) -> Option<TitleBarRole> {
        if self.overflow.iter().flatten().any(|b| b.contains(point[0], point[1])) {
            return Some(TitleBarRole::Control);
        }
        let id = self.items.iter().find(|item| item.bounds.contains(point[0], point[1]))?.id;
        self.roles.iter().find(|role| role.id == id).map(|role| role.role)
    }
    fn place_zen_button(&mut self, layout: &HeaderLayout, insets: [f32; 2], editing: bool) {
        let capy = layout.entries().find(|e| e.item == HeaderItem::Capy)
            .and_then(|entry| self.items.iter().find(|item| item.id == entry.id));
        self.capy_item = capy.filter(|_| !editing).map(|item| item.id);
        self.zen_button = capy.map_or(Bounds {
                x: insets[0].max(0.) + layout.size.item_gap(),
                y: layout.size.item_gap(),
                width: layout.size.tile(),
                height: layout.size.tile(),
            }, |item| item.bounds);
    }
    /// Pack neighboring items toward the edges and give the document the space
    /// between them, including in custom side zones. Controls and drag gutters
    /// stay outside this allocation; customization uses the original geometry.
    pub fn expand_document(&mut self, id: u32, width: f32, insets: [f32; 2], size: HeaderSize) {
        let mut slots: Vec<_> = self.items.iter().map(|i| (Some(i.id), None, i.bounds))
            .chain(self.overflow.iter().enumerate().filter_map(|(i, b)| b.map(|b| (None, Some(i), b))))
            .collect();
        slots.sort_by(|a, b| a.2.x.total_cmp(&b.2.x));
        let Some(index) = slots.iter().position(|s| s.0 == Some(id)) else { return; };
        let bar = |slot: &(Option<u32>, Option<usize>, Bounds)| self.bars.iter().position(|b| {
            slot.0.is_some_and(|id| b.items.contains(&id)) || slot.1.is_some() && b.overflow == slot.1
        });
        let gaps: Vec<_> = slots.windows(2)
            .map(|p| if bar(&p[0]).is_some() && bar(&p[0]) == bar(&p[1]) { size.gap() } else { size.item_gap() })
            .collect();
        let mut left = insets[0] + size.item_gap();
        let mut right = width - insets[1] - size.item_gap();
        for (i, slot) in slots[..index].iter_mut().enumerate() {
            slot.2.x = left;
            left += slot.2.width + gaps[i];
        }
        for (i, slot) in slots.iter_mut().enumerate().skip(index + 1).rev() {
            right -= slot.2.width;
            slot.2.x = right;
            right -= gaps[i - 1];
        }
        let left = left + size.item_gap() * if index == 0 { 2. } else { 1. };
        let right = right - size.item_gap() * if index + 1 == slots.len() { 2. } else { 1. };
        if right <= left { return; }
        slots[index].2.x = left;
        slots[index].2.width = right - left;
        for (item, overflow, bounds) in slots {
            if let Some(id) = item {
                self.items.iter_mut().find(|i| i.id == id).unwrap().bounds = bounds;
            } else if let Some(index) = overflow {
                self.overflow[index] = Some(bounds);
            }
        }
        for i in 0..self.bars.len() {
            self.bars[i].bounds = self.bar_bounds(&self.bars[i]);
        }
    }
    fn bar_bounds(&self, bar: &HeaderBar) -> Bounds {
        let members = self
            .items
            .iter()
            .filter(|i| bar.items.contains(&i.id))
            .map(|i| i.bounds)
            .chain(bar.overflow.and_then(|zone| self.overflow[zone]));
        let (mut left, mut right, mut top, mut bottom) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for b in members {
            left = left.min(b.x);
            right = right.max(b.x + b.width);
            top = top.min(b.y);
            bottom = bottom.max(b.y + b.height);
        }
        Bounds {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        }
    }
}

/// Toolkit-independent title-bar content. Hosts supply text measurements and
/// device status; component availability and tool semantics stay in the session.
#[derive(Serialize)]
pub struct HeaderView {
    pub model: HeaderLayout,
    pub editing: bool,
    pub capy: crate::CommandState,
    pub items: Vec<HeaderItemView>,
    pub sizes: Vec<HeaderSizeView>,
    pub components: Vec<HeaderComponentView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_menu: Option<ContextMenu>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HeaderItemView {
    pub menu: bool,
    #[serde(serialize_with = "crate::customization::serialize_double_click_tool")]
    pub double_click: Option<UiAction>,
    pub has_variants: bool,
    pub tears_bubble: bool,
    pub resolved_control: Option<ToolbarControl>,
    pub id: u32,
    pub label: String,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled_reason: Option<std::sync::Arc<str>>,
    pub selected: bool,
    pub icon: &'static str,
}
#[derive(Serialize)]
pub struct HeaderSizeView {
    pub id: HeaderSize,
    pub label: std::sync::Arc<str>,
    pub tile: f32,
    pub icon: i32,
    pub capy_icon: i32,
    pub height: f32,
    pub gap: f32,
    pub item_gap: f32,
}
#[derive(Serialize)]
pub struct HeaderComponentView {
    pub item: HeaderItem,
    pub label: String,
    pub singleton: bool,
}
pub fn format_window_title(
    tabs: &[crate::DocumentTab],
    modified: bool,
    app_name: &str,
) -> String {
    let tab_title = tabs
        .iter()
        .find(|t| t.active)
        .or_else(|| tabs.first())
        .map(|t| t.title.as_str())
        .filter(|title| !title.is_empty());
    match tab_title {
        Some(title) if modified => format!("• {title} — {app_name}"),
        Some(title) => format!("{title} — {app_name}"),
        None => app_name.to_owned(),
    }
}

impl UiSnapshot {
    pub fn unsaved_mark(&self, shown: &[HeaderItemBounds], menu: Option<HeaderMenuPresentation>) -> Option<UnsavedMark> {
        if !crate::DocumentTab::active_or_first(&self.document.tabs)?.modified { return None; }
        if self.phone_bar.is_some() { return Some(UnsavedMark::MainMenu); }
        if shown.iter().any(|item| self.layout.workspace.layout.header.is_drawing_name(item.id)) { return Some(UnsavedMark::Name); }
        match menu? {
            HeaderMenuPresentation::MenuBar => None,
            HeaderMenuPresentation::MainMenu => Some(UnsavedMark::MainMenu),
            HeaderMenuPresentation::Overflow { zone, .. } => Some(UnsavedMark::Overflow(zone)),
            HeaderMenuPresentation::None => Some(UnsavedMark::Window),
        }
    }

    pub fn main_menu(&self) -> Option<ContextMenu> {
        let mut menu = self.application_menu(ApplicationMenu::Primary)?.clone();
        let (mut name, mut save) = (self.drawing_selector_menu.as_deref().and_then(ContextMenu::drawings_row), menu.save_row());
        let header = &self.layout.workspace.layout.header_presentation;
        if self.unsaved_mark(&header.items, header.menu) == Some(UnsavedMark::MainMenu)
            && let (Some(name), Some(save)) = (&mut name, &mut save)
            && let Some(title) = name.label.strip_prefix(crate::document_sessions::UNSAVED_PREFIX) {
            name.label = title.to_owned();
            save.icon_mark = Some(self.settings.localization.text(crate::MessageId::DOCUMENTS_UNSAVED_DRAWING));
        }
        menu.sections.insert(0, name.into_iter().chain(save).collect());
        Some(menu)
    }

    pub fn header_overflow_menu(&self, geometry: &HeaderGeometry, zone: usize) -> Option<ContextMenu> {
        let hidden = geometry.hidden.get(zone)?;
        let header = &self.layout.workspace.layout.header;
        let loc = &self.settings.localization;
        let title = HeaderZone::ALL[zone].overflow_label(loc).to_string();
        let items = hidden.iter().filter_map(|id| {
            let entry = header.entry(*id).ok()?;
            let view = self.header_items.iter().find(|view| view.id == *id);
            let label = view.map_or_else(|| entry.item.localized_label(loc), |v| v.label.clone());
            use HeaderItem as I;
            Some(match entry.item {
                I::Menu | I::MenuLabels => ContextMenuItem::submenu(&label, self.main_menu()?.sections),
                I::Workspaces => ContextMenuItem::submenu(&label, self.workspace_switcher_menu.as_deref()?.sections.clone()),
                I::Clock | I::Battery | I::Space => ContextMenuItem::submenu(&label, Vec::new()),
                I::Capy | I::Settings | I::Fullscreen => ContextMenuItem::command(label, entry.item.activation(*id)?),
                I::Tool { .. } if view.is_some_and(|v| v.menu) =>
                    ContextMenuItem::submenu(&label, self.context_menu(crate::ContextTarget::ToolVariants { anchor: crate::DrawerAnchor::Header { id: *id } })?.sections),
                I::DocumentTitle => ContextMenuItem::submenu(&label, self.drawing_selector_menu.as_deref()?.sections.clone()),
                I::Tool { control } => {
                    let enabled = view.is_some_and(|v| v.enabled || v.has_variants);
                    let wrapped = enabled.then(|| control.direct_gallery_action().or_else(|| {
                        self.controls.wrap_action(crate::ControlSurface::WorkspaceTiles, UiAction::ActivateHeaderItem { id: *id })
                    })).flatten();
                    ContextMenuItem {
                        enabled: enabled && wrapped.is_some(),
                        selected: view.map(|v| v.selected),
                        icon: view.map(|v| std::sync::Arc::from(v.icon)),
                        action: wrapped,
                        ..ContextMenuItem::submenu(&label, Vec::new())
                    }
                }
            })
        }).collect();
        Some(ContextMenu { title, sections: vec![items] })
    }
}

impl<R: layer_render::CanvasRenderer> UiSession<R> {
    pub fn header_item_label(&self, item: HeaderItem) -> String {
        match item { HeaderItem::Tool { control } => self.header_tool_label(control), item => item.localized_label(self.localization()) }
    }
    pub fn header_view(&self) -> HeaderView {
        self.header_view_with(Some(self.application_menu(ApplicationMenu::Primary)))
    }

    pub fn header_view_with(&self, primary_menu: Option<ContextMenu>) -> HeaderView {
        let state = self.state();
        let model = state.workspace.layout.header.projected_for_host(state.platform, state.gallery_available);
        self.retain_header_tool_labels(&model);
        let items = model
            .entries()
            .map(|entry| {
                let (label, enabled, selected, icon, resolved_control, has_variants) = match entry.item {
                    HeaderItem::Tool { control } => {
                        if let Some((choice, enabled, tooltip, resolved)) = state.resolve_group(control, state.workspace.layout.fixed_settings()) {
                            (tooltip, enabled, choice.selected, choice.icon, Some(resolved), control.has_variants())
                        } else {
                            let (enabled, selected) = tool_state(state, control);
                            (self.header_item_label(entry.item), enabled, selected, tool_icon(state, control), Some(control), control.has_variants())
                        }
                    }
                    HeaderItem::Capy => (
                        self.header_item_label(entry.item),
                        tool_state(state, ToolbarControl::Command { command: CommandId::ZenMode }).0,
                        false,
                        "",
                        None,
                        false,
                    ),
                    _ => (self.header_item_label(entry.item), true, false, "", None, false),
                };
                HeaderItemView {
                    menu: resolved_control.is_some_and(ToolbarControl::opens_menu),
                    double_click: resolved_control.and_then(|control| control.double_click_action(DrawerAnchor::Header { id: entry.id })),
                    tears_bubble: matches!(entry.item, HeaderItem::Tool { control } if crate::BubbleSource::tears_without_hold(control)),
                    has_variants,resolved_control,
                    id: entry.id,
                    label,
                    disabled_reason: (!enabled).then(|| resolved_control.and_then(|control| control_disabled_reason(state, control))).flatten(),
                    enabled,
                    selected,
                    icon,
                }
            })
            .collect();
        HeaderView {
            capy: crate::CommandState { selected: false, ..self.published_command(CommandId::ZenMode).into_owned() },
            model,
            items,
            editing: state.customization.header_editing,
            sizes: HeaderSize::ALL
                .into_iter()
                .map(|id| HeaderSizeView {
                    id,
                    label: id.localized_label(self.localization()),
                    tile: id.tile(),
                    icon: id.icon(),
                    capy_icon: id.capy_icon(),
                    height: id.height(),
                    gap: id.gap(),
                    item_gap: id.item_gap(),
                })
                .collect(),
            components: HeaderItem::COMPONENTS
                .into_iter()
                .filter(|item| item.available_on(state.platform))
                .map(|item| HeaderComponentView {
                    item,
                    label: item.localized_label(self.localization()),
                    singleton: item.singleton(),
                })
                .collect(),
            primary_menu,
        }
    }
}
impl HeaderLayout {
    pub fn needs_recovery(&self, editing: bool) -> bool {
        !editing && !self.entries().any(|entry| matches!(entry.item, HeaderItem::Menu | HeaderItem::Capy | HeaderItem::Workspaces | HeaderItem::MenuLabels))
    }
    /// Drawing tabs consume the remaining title interval on every host. The
    /// single-title and customization presentations keep their normal geometry.
    pub fn resolve_documents(
        &self,
        width: f32,
        insets: [f32; 2],
        metrics: &[HeaderMetric],
        editing: bool,
        documents: usize,
    ) -> HeaderGeometry {
        let mut geometry = self.resolve(width, insets, metrics, editing);
        if !editing && documents > 1
            && let Some(entry) = self.entries().find(|e| e.item == HeaderItem::DocumentTitle)
        {
            geometry.expand_document(entry.id, width, insets, self.size);
            geometry.place_zen_button(self, insets, editing);
        }
        geometry.roles = geometry.items.iter().filter_map(|item| self.entry(item.id).ok()
            .map(|entry| HeaderItemRole { id: item.id, role: entry.item.title_bar_role(documents) })).collect();
        geometry
    }

    pub fn resolve_documents_with_top_inset(
        &self,
        width: f32,
        insets: [f32; 2],
        top_inset: f32,
        metrics: &[HeaderMetric],
        editing: bool,
        documents: usize,
    ) -> HeaderGeometry {
        let mut geometry = self.resolve_documents(width, insets, metrics, editing, documents);
        geometry.offset_y(top_inset);
        geometry
    }

    pub fn resolve(
        &self,
        width: f32,
        insets: [f32; 2],
        metrics: &[HeaderMetric],
        editing: bool,
    ) -> HeaderGeometry {
        let mut result = HeaderGeometry { size: self.size, ..Default::default() };
        if !width.is_finite() || width <= 0. {
            return result;
        }
        let size = self.size;
        let tile = size.tile();
        let item_gap = size.item_gap();
        let left = (insets[0].max(0.) + item_gap).min(width);
        let right = (width - insets[1].max(0.) - item_gap).max(left);
        let mid = (width / 2.).floor();
        let gap = 2. * item_gap;
        let bar_gap = size.gap();
        let joins = |e: &HeaderEntry| !editing && e.item.joins_bar();
        let spacing = |a: &HeaderEntry, b: &HeaderEntry| {
            if joins(a) && joins(b) { bar_gap } else { item_gap }
        };
        let measured = |e: &HeaderEntry| metrics.iter().find(|m| m.id == e.id).map(|m| m.width);
        let entries: [Vec<&HeaderEntry>; 3] = std::array::from_fn(|zone| {
            self.zones[zone].iter().filter(|e| measured(e) != Some(0.)).collect()
        });
        let full = |e: &HeaderEntry| e.item.slot_width(size, measured(e), false, editing);
        let short = |e: &HeaderEntry| e.item.slot_width(size, measured(e), true, editing);
        let available = (right - left - 2. * gap).max(0.);
        let drop_target = if editing {
            2. * ((available / 3.).min(2. * (mid - left).min(right - mid)).min(320.) / 2.).floor()
        } else {
            0.
        };
        let widths = |collapsed: usize, title_cut: f32| -> [Vec<f32>; 3] {
            std::array::from_fn(|zone| {
                entries[zone]
                    .iter()
                    .map(|e| {
                        if e.item == HeaderItem::DocumentTitle {
                            (full(e) - title_cut).max(short(e))
                        } else if HEADER_COLLAPSE_ORDER[..collapsed].contains(&e.item) {
                            short(e)
                        } else {
                            full(e)
                        }
                    })
                    .collect()
            })
        };
        let demand = |widths: &[Vec<f32>; 3]| -> [f32; 3] {
            std::array::from_fn(|zone| {
                if zone == 1 && entries[1].is_empty() {
                    return drop_target;
                }
                widths[zone].iter().sum::<f32>()
                    + entries[zone].windows(2).map(|p| spacing(p[0], p[1])).sum::<f32>()
            })
        };
        let need = |widths: &[Vec<f32>; 3]| demand(widths).iter().sum::<f32>();
        let fit = (0..=HEADER_COLLAPSE_ORDER.len())
            .find(|&collapsed| need(&widths(collapsed, f32::INFINITY)) <= available + 0.01);
        let (collapsed, title_cut) = match fit {
            Some(collapsed) => (collapsed, (need(&widths(collapsed, 0.)) - available).max(0.)),
            None => (HEADER_COLLAPSE_ORDER.len(), f32::INFINITY),
        };
        let widths = widths(collapsed, title_cut);
        let demand = demand(&widths);
        let mut share = demand;
        if fit.is_none() {
            let claim = [demand[0] + gap, demand[1], demand[2] + gap];
            let mut order = [0, 1, 2];
            order.sort_by(|a, b| claim[*a].total_cmp(&claim[*b]));
            let mut remaining = (right - left).max(0.);
            for (i, zone) in order.into_iter().enumerate() {
                share[zone] = claim[zone].min((remaining / (3 - i) as f32).floor());
                remaining -= share[zone];
            }
            share[0] = (share[0] - gap).max(0.);
            share[2] = (share[2] - gap).max(0.);
        }
        let mut shown: [Vec<(&HeaderEntry, f32, f32)>; 3] = Default::default();
        let mut used = [0f32; 3];
        let mut overflow = [None; 3];
        for zone in 0..3 {
            if entries[zone].is_empty() {
                used[zone] = share[zone];
                continue;
            }
            let over = demand[zone] > share[zone] + 0.01;
            let overflow_width = tile.min(share[zone]);
            let room = share[zone] - if over { overflow_width + item_gap } else { 0. };
            let mut hiding = false;
            for (entry, &w) in entries[zone].iter().zip(&widths[zone]) {
                let gap = shown[zone].last().map_or(0., |p| spacing(p.0, entry));
                if hiding || used[zone] + gap + w > room + 0.01 {
                    hiding = true;
                    result.hidden[zone].push(entry.id);
                } else {
                    shown[zone].push((*entry, w, gap));
                    used[zone] += gap + w;
                }
            }
            if over && overflow_width > 0. {
                let overflow_gap = match shown[zone].last() {
                    None => 0.,
                    Some(p) if joins(p.0) => bar_gap,
                    Some(_) => item_gap,
                };
                overflow[zone] = Some((overflow_gap, overflow_width));
                used[zone] += overflow_gap + overflow_width;
            }
        }
        let center = (mid - used[1] / 2.)
            .floor()
            .min((right - used[2] - gap - used[1]).floor())
            .max((left + used[0] + gap).ceil());
        let y = item_gap;
        result.zones = [
            Bounds { x: left, y, width: (center - gap - left).max(0.), height: tile },
            Bounds { x: center, y, width: used[1], height: tile },
            Bounds {
                x: center + used[1] + gap,
                y,
                width: (right - center - used[1] - gap).max(0.),
                height: tile,
            },
        ];
        let collapsed = &HEADER_COLLAPSE_ORDER[..collapsed];
        for zone in 0..3 {
            let mut x = [left, center, right - used[2]][zone];
            let mut bar: Option<HeaderBar> = None;
            let mut previous: Option<&HeaderEntry> = None;
            for &(entry, w, gap) in &shown[zone] {
                x += gap;
                result.items.push(HeaderItemBounds {
                    id: entry.id,
                    bounds: Bounds { x, y, width: w, height: tile },
                });
                if collapsed.contains(&entry.item) && w < full(entry) {
                    result.compact.push(entry.id);
                }
                x += w;
                if !previous.is_some_and(|p| joins(p) && joins(entry)) {
                    result.bars.extend(bar.take());
                }
                previous = Some(entry);
                if joins(entry) {
                    bar.get_or_insert_default().items.push(entry.id);
                } else {
                    result.bars.extend(bar.take());
                }
            }
            if let Some((overflow_gap, overflow_width)) = overflow[zone] {
                x += overflow_gap;
                result.overflow[zone] = Some(Bounds { x, y, width: overflow_width, height: tile });
                if !editing {
                    if !previous.is_some_and(joins) {
                        result.bars.extend(bar.take());
                    }
                    bar.get_or_insert_default().overflow = Some(zone);
                }
            }
            result.bars.extend(bar);
        }
        for i in 0..result.bars.len() {
            result.bars[i].bounds = result.bar_bounds(&result.bars[i]);
        }
        result.place_zen_button(self, insets, editing);
        result
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HeaderAction {
    Edit {
        editing: bool,
    },
    Cancel,
    SetSize {
        size: HeaderSize,
    },
    Add {
        zone: HeaderZone,
        before: Option<u32>,
        item: HeaderItem,
    },
    InsertTools {
        zone: HeaderZone,
        before: Option<u32>,
    },
    Move {
        id: u32,
        zone: HeaderZone,
        before: Option<u32>,
    },
    Remove {
        id: u32,
    },
    CanvasInfo {
        visible: bool,
    },
}
impl HeaderAction {
    pub fn action(self) -> UiAction {
        UiAction::Customize {
            action: CustomizationAction::Header { action: self },
        }
    }
}

/// Publish command icons from shared tool memory to every retained projection.
pub(crate) fn command_icon(state: &UiState, command: CommandId) -> Option<&'static str> {
    state.commands.iter().find(|c| c.id == command).and_then(CommandState::resolved_icon).or_else(|| command.icon())
}

pub fn tool_icon(state: &UiState, control: ToolbarControl) -> &'static str {
    match control {
        ToolbarControl::Command { command } => {
            if let Some(icon) = command_icon(state, command) {
                return icon;
            }
        }
        ToolbarControl::Brush { id } => {
            if let Some(face) = state.library_faces.brush_face(id) {
                return face.icon;
            }
        }
        ToolbarControl::BrushSet { set } => {
            if let Some(face) = state.library_faces.sets.get(&set) {
                return face.icon;
            }
        }
        _ => {}
    }
    control.icon()
}

/// The same selected/enabled policy is used by toolbar and window-bar tools.
pub(crate) fn control_disabled_reason(state: &UiState, control: ToolbarControl) -> Option<std::sync::Arc<str>> {
    let ToolbarControl::Command { command } = control else { return None; };
    state.commands.iter().find(|c| c.id == command).and_then(|c| c.disabled_reason.clone())
}
pub fn tool_state(state: &UiState, control: ToolbarControl) -> (bool, bool) {
    match control {
        ToolbarControl::ColorPicker => (
            tool_state(state, ToolbarControl::Command { command: CommandId::Eyedropper }).0,
            state.layer_tools.tool.picks_color() && state.color_picker.style == crate::ColorPickerStyle::Glass,
        ),
        ToolbarControl::Command { command } => state
            .commands
            .iter()
            .find(|c| c.id == command)
            .map_or((false, false), |c| (c.enabled, c.selected)),
        ToolbarControl::Brush { id } => (
            true,
            state.library_faces.fallback_brush(id) == Some(state.brush.preset)
                && state.layer_tools.tool == LayerCanvasTool::Paint
                && !state.is_borrowed_eraser(),
        ),
        ToolbarControl::BrushSet { set } => (
            true,
            state.library_faces.active_set == Some(set)
                && state.layer_tools.tool == LayerCanvasTool::Paint
                && !state.is_borrowed_eraser(),
        ),
        ToolbarControl::Size { tenths } => {
            (true, (state.brush.diameter - tenths as f32 / 10.).abs() < 0.01)
        }
        ToolbarControl::AlphaLock => (
            state.tile_actions.alpha_lock_enabled,
            state.layer_tools.mask_editing.is_none()
                && state.layer_tools.editing_layer.as_ref().is_some_and(|l| l.alpha_locked),
        ),
        ToolbarControl::ClipToLayerBelow => (
            state.tile_actions.clip_enabled,
            state.layer_tools.mask_editing.is_none() && state.layer_tools.attachment.checked,
        ),
        ToolbarControl::SwapColors => (!state.document_file.close_ready, false),
        ToolbarControl::PreviousTool => (state.tile_actions.previous_tool_enabled, false),
        _ => (true, false),
    }
}
impl<R: layer_render::CanvasRenderer> UiSession<R> {
    pub(crate) fn activate_tool(
        &mut self,
        control: ToolbarControl,
        anchor: DrawerAnchor,
    ) -> crate::session_gate::GateResult<UiChange> {
        let fixed_settings = self.state.workspace.layout.fixed_settings_at(anchor);
        if let Some(group) = control.tool_group_in(fixed_settings) { return self.activate_tool_group(group, anchor); }
        if control == ToolbarControl::Divider {
            return Ok(UiChange::default());
        }
        if control.opens_menu() && matches!(anchor, DrawerAnchor::Phone { .. }) {
            return Ok(self.dispatch(UiAction::Phone { action: crate::PhoneAction::MenuOpen { page: crate::MenuPageId::OneFingerDrag, menu: None } })?);
        }
        if control == ToolbarControl::ColorPicker {
            return Ok(self.dispatch(control.action().unwrap())?);
        }
        if control == (ToolbarControl::Command { command: CommandId::Eyedropper })
            || (control.selectable() && self.state().layer_tools.tool.picks_color())
        {
            return Ok(self.dispatch(UiAction::Invoke { command: CommandId::Eyedropper })?);
        }
        let (enabled, selected) = tool_state(self.state(), control);
        if !enabled {
            return Err("This tool is unavailable".into());
        }
        if fixed_settings
            && control == (ToolbarControl::Command { command: CommandId::ScaleRotate })
            && self.transforming_or_placing()
        {
            return Ok(self.dispatch(UiAction::Invoke { command: CommandId::ApplyTransform })?);
        }
        let open = self.state().customization.drawer.as_ref().map(|d| d.anchor);
        let has_drawer = control.has_drawer_in(fixed_settings);
        let activate = control.selectable() && !selected;
        let switching = match anchor {
            DrawerAnchor::Header { id } => {
                open.is_some_and(|old| matches!(old, DrawerAnchor::Header { id: old } if old != id))
            }
            DrawerAnchor::Tile { panel, tile } => {
                self.switches_toolbar_drawer(TileAnchor { panel, tile })
            }
            DrawerAnchor::Phone { .. } => open.is_some_and(|old| old != anchor),
            _ => false,
        };
        let mut change = if activate || !has_drawer {
            self.dispatch(control.action().ok_or("This tool is unavailable")?)?
        } else {
            UiChange::default()
        };
        if has_drawer && (!activate || switching || open == Some(anchor)) {
            let update = self.toggle_anchor_drawer(control, anchor)?;
            change.regions |= update.regions;
            change.canvas_wake |= update.canvas_wake;
            change.presentation_wake |= update.presentation_wake;
        }
        if self.update_slot_drawer() { change.regions |= regions::CUSTOMIZATION; }
        Ok(change)
    }
    pub(crate) fn toggle_anchor_drawer(&mut self, control: ToolbarControl, anchor: DrawerAnchor) -> Result<UiChange, String> {
        let action = match anchor {
            DrawerAnchor::Phone { anchor } => return self.toggle_phone_drawer(control, anchor),
            DrawerAnchor::Header { id } => CustomizationAction::ToggleHeaderDrawer { id },
            DrawerAnchor::Tile { panel, tile } => CustomizationAction::ToggleToolDrawer { anchor: TileAnchor { panel, tile } },
            _ => return Err("Not a tool origin".into()),
        };
        self.dispatch(UiAction::Customize { action })
    }
}

fn header_move_label(zone: HeaderZone, localization: &Localizer) -> String {
    let mut args = FluentArgs::new();
    args.set("zone", zone.localized_label(localization).to_string());
    localization.format(MessageId::WORKSPACE_HEADER_MOVE_TO, &args)
}

pub fn header_drag_label(item: &str, localization: &Localizer) -> String {
    let mut args = FluentArgs::new(); args.set("item", item);
    localization.format(MessageId::WORKSPACE_HEADER_DRAG_COMPONENT, &args)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_caption_remainder_stays_draggable_at_every_header_size() {
        for (size,height) in [(HeaderSize::Small,16.),(HeaderSize::Medium,32.),(HeaderSize::Large,48.)] {
            let model=HeaderLayout {size,..Default::default()};
            let mut request=serde_json::json!({"op":"geometry","model":model,"editing":false,"documents":1,
                "width":960.,"insets":[42.,138.],"caption_insets":[0.,138.,32.],"metrics":[]});
            let resolve=|request:&serde_json::Value|header_frame(&request.to_string()).unwrap()["native_drag_regions"].clone();
            let right=serde_json::json!({"x":822.,"y":32.,"width":138.,"height":height});
            assert_eq!(resolve(&request),serde_json::json!([right]),"{size:?}");
            request["caption_insets"]=serde_json::json!([54.,138.,32.]);
            assert_eq!(resolve(&request),serde_json::json!([
                {"x":0.,"y":32.,"width":54.,"height":height},right]),"{size:?}");
            for caption_insets in [[0.,138.,0.],[0.,138.,80.],[0.,0.,32.]] {
                request["caption_insets"]=serde_json::json!(caption_insets);
                assert_eq!(resolve(&request),serde_json::json!([]),"{size:?} {caption_insets:?}");
            }
            request["caption_insets"]=serde_json::json!([0.,138.,32.]);request["editing"]=serde_json::json!(true);
            assert_eq!(resolve(&request),serde_json::json!([]),"{size:?} editing");
        }
    }
    #[test]
    fn supplied_header_frame_rejects_ambiguous_or_invalid_native_measurements() {
        let layout=HeaderLayout::default();let id=layout.zones[1][0].id;
        let request=serde_json::json!({"op":"geometry","model":layout,"editing":false,"documents":1,
            "width":960.,"insets":[0.,168.],"caption_insets":[0.,168.,32.],"metrics":[{"id":id,"width":180.,"compact":80.}]});
        assert!(header_frame(&request.to_string()).is_ok());
        for field in ["width","insets","caption_insets","metrics"] {
            let mut invalid=request.clone();
            invalid[field]=match field {
                "width"=>serde_json::json!(0.),"insets"=>serde_json::json!([-1.,168.]),"caption_insets"=>serde_json::json!([0.,168.,-1.]),
                _=>serde_json::json!([request["metrics"][0],request["metrics"][0]]),
            };
            assert!(header_frame(&invalid.to_string()).is_err(),"{invalid}");
        }
    }
    #[test]
    fn title_bar_roles_follow_items_and_drawing_count() {
        use TitleBarRole::*;
        let brush = HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } };
        let adjustments = HeaderItem::Tool { control: ToolbarControl::Panel { panel: Panel::Adjustments } };
        for (item, single, several) in [
            (HeaderItem::Clock, TitleBar, TitleBar), (HeaderItem::Battery, TitleBar, TitleBar), (HeaderItem::Space, TitleBar, TitleBar),
            (HeaderItem::DocumentTitle, TitleBar, Tabs), (HeaderItem::Capy, Control, Control), (HeaderItem::Menu, Control, Control),
            (HeaderItem::MenuLabels, Control, Control), (HeaderItem::Workspaces, Control, Control), (HeaderItem::Settings, Control, Control),
            (HeaderItem::Fullscreen, Control, Control), (brush, Tear, Tear), (adjustments, Control, Control),
        ] {
            assert_eq!([item.title_bar_role(1), item.title_bar_role(3)], [single, several], "{item:?}");
        }
        for preset in WorkspacePreset::ALL {
            let header = preset.layout(Platform::Gtk).header;
            for documents in [1, 3] {
                let geometry = header.resolve_documents(1600., [80., 120.], &[], false, documents);
                assert_eq!(geometry.roles.len(), geometry.items.len());
                for item in &geometry.items {
                    let entry = header.entry(item.id).unwrap();
                    let role = entry.item.title_bar_role(documents);
                    let center = [item.bounds.x + item.bounds.width / 2., item.bounds.y + item.bounds.height / 2.];
                    assert_eq!(geometry.role_at(center), Some(role), "{preset:?}/{documents}/{entry:?}");
                    assert_eq!(role == Tear, matches!(entry.item, HeaderItem::Tool { control } if crate::BubbleSource::tears_without_hold(control)));
                }
                assert_eq!(geometry.role_at([1., 1.]), None, "native control and gutter areas stay with the window");
            }
        }
        let mut crowded = HeaderLayout::painter();
        crowded.size = HeaderSize::Large;
        let metrics = crowded.entries().map(|e| HeaderMetric { id: e.id, width: 200. }).collect::<Vec<_>>();
        let geometry = crowded.resolve_documents(880., [0.; 2], &metrics, false, 1);
        let overflow = geometry.overflow.iter().flatten().next().unwrap();
        assert_eq!(geometry.role_at([overflow.x + 1., overflow.y + 1.]), Some(Control));
    }
    #[test]
    fn tab_drags_move_the_window_only_from_a_steeper_than_diagonal_start() {
        for (delta, moves) in [([12., 0.], false), ([0., 12.], true), ([9., 9.], false), ([-9., -9.], false),
            ([9., 10.], true), ([-9., -10.], true), ([10., -9.], false), ([f32::NAN, 9.], false), ([0., f32::INFINITY], false)] {
            assert_eq!(tab_drag_moves_window(delta), moves, "{delta:?}");
            let reply = header_frame(&serde_json::json!({"op":"tab_drag","delta":delta}).to_string());
            if delta.into_iter().all(f32::is_finite) { assert_eq!(reply, Ok(moves.into()), "{delta:?}"); }
        }
    }
    #[test]
    fn zen_button_retains_header_bounds_and_fallback_clears_native_controls() {
        for platform in Platform::ALL {
            for preset in WorkspacePreset::ALL {
                for (size, gap, tile, icon) in [(HeaderSize::Small, 6., 36., 31), (HeaderSize::Medium, 8., 48., 41), (HeaderSize::Large, 10., 60., 52)] {
                    assert_eq!(size.capy_icon(), icon);
                    let mut header = preset.layout(platform).header;
                    header.size = size;
                    let capy = header.entries().find(|e| e.item == HeaderItem::Capy).unwrap().id;
                    for zone in HeaderZone::ALL {
                        header.move_item(capy, zone, None).unwrap();
                        for width in [640., 1600.] {
                            for insets in [[0.; 2], [80., 120.]] {
                                for documents in [1, 3] {
                                    let geometry = header.resolve_documents(width, insets, &[], false, documents);
                                    assert_eq!(geometry.size, size);
                                    assert!(geometry.bars.iter().all(|bar| !bar.items.contains(&capy)), "Capy's surface must not belong to fading chrome: {platform:?}/{preset:?}/{size:?}/{zone:?}/{width}/{documents}");
                                    if let Some(item) = geometry.items.iter().find(|item| item.id == capy) {
                                        assert_eq!(geometry.capy_item, Some(capy));
                                        assert_eq!(geometry.zen_button, item.bounds, "{platform:?}/{preset:?}/{size:?}/{zone:?}/{width}/{documents}");
                                    } else {
                                        assert_eq!(geometry.capy_item, None);
                                        assert_eq!(geometry.zen_button, Bounds { x: insets[0] + gap, y: gap, width: tile, height: tile });
                                    }
                                }
                            }
                        }
                    }
                    assert_eq!(header.resolve_documents(1600., [0.; 2], &[], true, 3).capy_item, None);
                    for removed in [false, true] {
                        let mut fallback = header.clone();
                        if removed { fallback.remove(capy).unwrap(); }
                        else {
                            for _ in 0..20 { fallback.add(HeaderZone::Left, None, &[HeaderItem::Space]).unwrap(); }
                            fallback.move_item(capy, HeaderZone::Left, None).unwrap();
                        }
                        let native = size.native_geometry(640., [80., 120.], removed);
                        let geometry = fallback.resolve_documents(640., native.insets, &[], false, 3);
                        assert!(geometry.items.iter().all(|item| item.id != capy));
                        assert_eq!(geometry.zen_button, Bounds { x: native.insets[0] + gap, y: gap, width: tile, height: tile });
                        assert!(geometry.zen_button.x >= native.controls[0].x + native.controls[0].width);
                        assert!(geometry.zen_button.x + tile <= native.controls[1].x);
                    }
                }
            }
        }
    }
    #[test]
    fn native_controls_keep_one_gap_at_each_header_boundary() {
        for (size, gap, height) in [(HeaderSize::Small, 6., 48.), (HeaderSize::Medium, 8., 64.), (HeaderSize::Large, 10., 80.)] {
            assert_eq!(size.item_gap(), gap);
            assert_eq!(size.height(), height);
            let mut layout = HeaderLayout::for_platform(Platform::Gtk);
            layout.size = size;
            for control_widths in [[0.; 2], [0., size.tile()], [size.tile(), 0.], [2. * size.tile() + 3., 3. * size.tile() + 6.]] {
                for recovery in [false, true] {
                    let native = size.native_geometry(1600., control_widths, recovery);
                    let geometry = layout.resolve_documents(1600., native.insets, &[], false, 2);
                    let left = geometry.items.iter().map(|i| i.bounds.x).fold(f32::INFINITY, f32::min);
                    let right = geometry.items.iter().map(|i| i.bounds.x + i.bounds.width).fold(0., f32::max);
                    assert_eq!(left, if control_widths[0] > 0. {
                        native.controls[0].x + native.controls[0].width + gap
                    } else { gap });
                    let edge = if let Some(menu) = native.recovery {
                        assert_eq!(menu.x + menu.width + gap, if control_widths[1] > 0. {
                            native.controls[1].x
                        } else { 1600. });
                        menu.x
                    } else if control_widths[1] > 0. { native.controls[1].x } else { 1600. };
                    assert_eq!(right + gap, edge);
                    assert_eq!(native.controls[0].x, gap);
                    assert_eq!(native.controls[1].x + native.controls[1].width, 1600. - gap);
                    for controls in native.controls {
                        assert_eq!(controls.y, gap);
                        assert_eq!(controls.height, size.tile());
                    }
                }
            }
        }
    }

    #[test]
    fn active_header_copy_preserves_canonical_aliases_and_typed_context_actions() {
        let japanese = Localizer::shared(UiLanguage::Japanese);
        assert_eq!(HeaderItem::Settings.localized_label(&japanese), "設定");
        assert_eq!(HeaderItem::Settings.canonical_label(), "Settings");
        assert_eq!(HeaderSize::Small.localized_label(&japanese).as_ref(), "小");
        assert_eq!(HeaderSize::Small.canonical_label().as_ref(), "Small");
        assert_eq!(HeaderZone::Center.id(), "center");
        assert_eq!(HeaderZone::Center.canonical_label().as_ref(), "Center");
        assert!(std::sync::Arc::ptr_eq(&HeaderSize::Small.localized_label(&japanese), &HeaderSize::Small.localized_label(&japanese)));
        let layout = HeaderLayout::painter();
        let id = layout.zones[0][0].id;
        let menu = layout.context_menu_localized(Some(id), true, &japanese).unwrap();
        let move_center = menu.sections.iter().flatten().find(|item| matches!(&item.action,
            Some(UiAction::Customize { action: CustomizationAction::Header { action: HeaderAction::Move { zone: HeaderZone::Center, .. } } }))).unwrap();
        assert_eq!(move_center.label, "中央に移動");
        assert_eq!(layout.canonical_context_menu(Some(id), true).unwrap().sections[0][1].label, "Move to Center");
    }

    #[test]
    fn native_measurement_limits_keep_geometry_finite_and_zero_width_hidden() {
        let layout = HeaderLayout::painter();
        let id = layout.zones[0][0].id;
        for (input, bounded) in [
            (f32::NAN, 1.),
            (f32::NEG_INFINITY, 1.),
            (f32::INFINITY, 4096.),
            (-20., 1.),
            (0., 0.),
            (0.5, 1.),
            (48., 48.),
            (8192., 4096.),
        ] {
            for width in [320., 1600., 24000.] {
                for editing in [false, true] {
                    let resolve = |value| {
                        layout.resolve(
                            width,
                            [0., 72.],
                            &[HeaderMetric {
                                id,
                                width: value,
                            }],
                            editing,
                        )
                    };
                    let actual = resolve(input);
                    let expected = resolve(bounded);
                    assert_eq!(actual.items, expected.items);
                    assert_eq!(actual.zones, expected.zones);
                    assert_eq!(actual.overflow, expected.overflow);
                    assert_eq!(actual.hidden, expected.hidden);
                    if input == 0. {
                        assert!(!actual.items.iter().any(|m| m.id == id));
                        assert!(!actual.hidden.iter().flatten().any(|m| *m == id));
                    }
                }
            }
        }
    }

    #[test]
    fn unavailable_items_take_no_space_even_when_customizing() {
        let mut h = HeaderLayout::for_platform(Platform::Web);
        let id = h
            .entries()
            .find(|e| e.item == HeaderItem::Fullscreen)
            .unwrap()
            .id;
        let metrics = [HeaderMetric {
            id,
            width: 0.,
        }];
        let hidden = h.resolve(1600., [0.; 2], &metrics, false);
        h.remove(id).unwrap();
        let web = HeaderLayout::for_platform(Platform::Web);
        assert_eq!(web.projected_for(Platform::Gtk), h);
        assert_eq!(web.projected_for(Platform::Web), web);
        let battery = h
            .entries()
            .find(|e| e.item == HeaderItem::Battery)
            .unwrap()
            .id;
        assert_eq!(
            web.projected_for(Platform::Gtk).step(battery, true),
            h.step(battery, true)
        );
        assert_eq!(hidden.items, h.resolve(1600., [0.; 2], &[], false).items);
        for editing in [false, true] {
            for width in [320., 1600.] {
                let portable = HeaderLayout::for_platform(Platform::Web);
                let g = portable.resolve(width, [0.; 2], &metrics, editing);
                assert!(!g.items.iter().any(|item| item.id == id));
                let removed = h.resolve(width, [0.; 2], &[], editing);
                assert_eq!(g.items, removed.items);
                assert_eq!(g.zones, removed.zones);
                assert_eq!(g.overflow, removed.overflow);
                assert_eq!(g.hidden, removed.hidden);
            }
        }
    }

    #[test]
    fn context_actions_match_editing_state_and_actual_region() {
        let h = HeaderLayout::painter();
        let capy = h.zones[0][0].id;
        let normal = h.canonical_context_menu(Some(capy), false).unwrap();
        let labels = normal
            .sections
            .iter()
            .flatten()
            .map(|i| i.label.as_str())
            .collect::<Vec<_>>();
        assert_eq!(labels, ["Customize Title Bar…", "Change icon…"]);
        for id in [None, Some(capy), Some(h.zones[2][0].id)] {
            let menu = h.canonical_context_menu(id, true).unwrap();
            let items = menu.sections.iter().flatten().collect::<Vec<_>>();
            assert!(items.iter().any(|i| i.label == "Done"));
            assert!(items.iter().any(|i| i.label == "Cancel Changes"));
            assert!(
                !items
                    .iter()
                    .any(|i| i.label.contains("Customize") || i.label.contains("icon"))
            );
            if let Some(id) = id {
                let (zone, index) = h.location(id).unwrap();
                for destination in HeaderZone::ALL {
                    let item = items
                        .iter()
                        .find(|i| i.label == format!("Move to {}", destination.canonical_label()))
                        .unwrap();
                    assert_eq!(item.enabled, destination != zone);
                }
                assert_eq!(
                    items
                        .iter()
                        .find(|i| i.label == "Move Earlier")
                        .unwrap()
                        .enabled,
                    index > 0
                );
            } else {
                assert!(
                    !items
                        .iter()
                        .any(|i| i.label.starts_with("Move") || i.label.starts_with("Remove"))
                );
            }
        }
        assert!(h.canonical_context_menu(Some(u32::MAX), true).is_err());
    }
    #[test]
    fn edits_are_atomic_and_ids_are_not_reused() {
        let mut h = HeaderLayout::painter();
        let original = h.clone();
        assert!(h.add(HeaderZone::Left, None, &[HeaderItem::Menu]).is_err());
        assert_eq!(h, original);
        assert!(h.move_item(1, HeaderZone::Right, Some(1)).is_err());
        assert_eq!(h, original);
        assert!(h.move_item(99, HeaderZone::Right, None).is_err());
        assert_eq!(h, original);
        let menu_id = h.entries().find(|e| e.item == HeaderItem::Menu).unwrap().id;
        let max_id = h.entries().map(|e| e.id).max().unwrap();
        h.move_item(menu_id, HeaderZone::Center, None).unwrap();
        assert_eq!(h.location(menu_id), Some((HeaderZone::Center, 1)));
        h.remove(menu_id).unwrap();
        h.add(HeaderZone::Left, None, &[HeaderItem::Menu]).unwrap();
        assert!(h.entries().find(|e| e.item == HeaderItem::Menu).unwrap().id > max_id);
        h.validate().unwrap();
        let saved = serde_json::to_string(&h).unwrap();
        assert_eq!(serde_json::from_str::<HeaderLayout>(&saved).unwrap(), h);
    }
    #[test]
    fn menu_labels_are_present_or_absent_not_separately_hidden() {
        let mut h = HeaderLayout::default();
        let id = h
            .entries()
            .find(|e| e.item == HeaderItem::MenuLabels)
            .unwrap()
            .id;
        h.remove(id).unwrap();
        assert!(!h.entries().any(|e| e.item == HeaderItem::MenuLabels));
        h.add(HeaderZone::Right, None, &[HeaderItem::MenuLabels])
            .unwrap();
        assert!(h.entries().any(|e| e.item == HeaderItem::MenuLabels));
    }
    fn measured(h: &HeaderLayout) -> Vec<HeaderMetric> {
        h.entries()
            .filter_map(|e| {
                let width = match e.item {
                    HeaderItem::MenuLabels => 455.,
                    HeaderItem::Workspaces => 300.,
                    HeaderItem::DocumentTitle => 180.,
                    HeaderItem::Clock | HeaderItem::Battery => 0.,
                    _ => return None,
                };
                Some(HeaderMetric { id: e.id, width })
            })
            .collect()
    }
    fn content_edges(g: &HeaderGeometry, h: &HeaderLayout, zone: usize) -> Option<(f32, f32)> {
        g.items
            .iter()
            .filter(|m| h.zones[zone].iter().any(|e| e.id == m.id))
            .map(|m| m.bounds)
            .chain(g.overflow[zone])
            .map(|b| (b.x, b.x + b.width))
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }
    #[test]
    fn every_item_has_one_visible_or_overflow_destination_at_every_size() {
        for layout in [HeaderLayout::painter(), HeaderLayout::default()] {
            for size in HeaderSize::ALL {
                for width in (320..=3200).step_by(40).map(|w| w as f32) {
                    for insets in [[0., 36.], [96., 0.], [80., 120.]] {
                        for editing in [false, true] {
                            let mut h = layout.clone();
                            h.size = size;
                            let g = h.resolve(width, insets, &measured(&h), editing);
                            for e in h.entries().filter(|e| !matches!(e.item, HeaderItem::Clock | HeaderItem::Battery)) {
                                assert_eq!(
                                    g.items.iter().filter(|m| m.id == e.id).count()
                                        + g.hidden.iter().flatten().filter(|id| **id == e.id).count(),
                                    1
                                );
                            }
                            let rects: Vec<_> = g
                                .items
                                .iter()
                                .map(|m| m.bounds)
                                .chain(g.overflow.into_iter().flatten())
                                .collect();
                            for (i, b) in rects.iter().enumerate() {
                                assert!(
                                    b.x >= insets[0] && b.x + b.width <= width - insets[1] + 0.01,
                                    "{b:?}"
                                );
                                for other in &rects[..i] {
                                    assert!(b.intersection(*other).is_none(), "overlap {b:?} {other:?}");
                                }
                                assert_eq!(b.x.fract(), 0., "whole-pixel item {b:?}");
                            }
                            let middle = g.zones[1];
                            let centered = (width / 2. - middle.width / 2.).floor();
                            if middle.x != centered {
                                let gap = 2. * size.item_gap();
                                let left = content_edges(&g, &h, 0).map_or(insets[0] + size.item_gap(), |e| e.1);
                                let right = content_edges(&g, &h, 2).map_or(width - insets[1] - size.item_gap(), |e| e.0);
                                assert!(
                                    (middle.x - left - gap).abs() <= 1. || (right - gap - middle.x - middle.width).abs() <= 1.,
                                    "an off-centre middle touches the side it moved away from: {middle:?} {left} {right}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn narrowing_shrinks_items_in_order_before_hiding_any() {
        for layout in [HeaderLayout::painter(), HeaderLayout::default()] {
            for size in HeaderSize::ALL {
                let mut h = layout.clone();
                h.size = size;
                let metrics = measured(&h);
                let id = |item| h.entries().find(|e| e.item == item).map(|e| e.id);
                let mut previous: Option<HeaderGeometry> = None;
                for width in (300..=3200).rev().map(|w| w as f32) {
                    let g = h.resolve(width, [0., 42.], &metrics, false);
                    let compact = |item| id(item).is_some_and(|id| g.compact.contains(&id));
                    if compact(HeaderItem::MenuLabels) {
                        assert!(id(HeaderItem::Workspaces).is_none_or(|w| g.compact.contains(&w) || g.hidden.iter().flatten().any(|h| *h == w)));
                    }
                    if g.hidden.iter().any(|zone| !zone.is_empty()) {
                        for item in [HeaderItem::Workspaces, HeaderItem::MenuLabels] {
                            assert!(id(item).is_none_or(|i| g.compact.contains(&i) || g.hidden.iter().flatten().any(|h| *h == i)),
                                "{item:?} shrinks before anything hides at {width}");
                        }
                    }
                    if let Some(p) = &previous {
                        for id in &p.compact {
                            assert!(g.compact.contains(id) || g.hidden.iter().flatten().any(|h| h == id), "{id} expands while narrowing to {width}");
                        }
                        for (zone, ids) in p.hidden.iter().enumerate() {
                            assert!(ids.iter().all(|id| g.hidden[zone].contains(id)), "an item returns while narrowing to {width}");
                        }
                    }
                    previous = Some(g);
                }
            }
        }
    }
    #[test]
    fn the_middle_slides_before_the_menu_labels_collapse() {
        let h = HeaderLayout::default();
        let metrics = measured(&h);
        let id = |item| h.entries().find(|e| e.item == item).unwrap().id;
        let (labels, title, workspaces) = (id(HeaderItem::MenuLabels), id(HeaderItem::DocumentTitle), id(HeaderItem::Workspaces));
        let title_at = |g: &HeaderGeometry| g.items.iter().find(|m| m.id == title).unwrap().bounds;
        let g = h.resolve(1100., [0., 42.], &metrics, false);
        assert!(g.compact.is_empty());
        assert_eq!(title_at(&g).width, 180.);
        assert!(title_at(&g).x > 550. - 90., "the title moves right to make room: {:?}", title_at(&g));
        let g = h.resolve(1000., [0., 42.], &metrics, false);
        assert!(g.compact.is_empty());
        assert!(title_at(&g).width < 180. && title_at(&g).width > 80., "the title shortens first");
        let g = h.resolve(900., [0., 42.], &metrics, false);
        assert_eq!(g.compact, vec![workspaces], "the switcher collapses before the menu labels");
        let g = h.resolve(700., [0., 42.], &metrics, false);
        assert!(g.compact.contains(&labels) && g.compact.contains(&workspaces));
        assert!(g.hidden.iter().all(Vec::is_empty));
    }
    #[test]
    fn a_crowded_middle_keeps_a_third_of_the_bar() {
        use HeaderItem::*;
        let tool = Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } };
        for (size, width, expected) in [(HeaderSize::Small, 480., 144.), (HeaderSize::Large, 528., 168.)] {
            let h = HeaderLayout::from_items(size, [vec![Capy, tool, tool, tool, tool], vec![Workspaces], vec![tool; 8]]);
            let workspaces = h.zones[1][0].id;
            let g = h.resolve(width, [0., 0.], &[HeaderMetric { id: workspaces, width: 300. }], false);
            assert_eq!(g.compact, vec![workspaces], "{size:?}");
            assert_eq!(g.items.iter().find(|m| m.id == workspaces).unwrap().bounds.width, expected, "{size:?}");
        }
    }
    #[test]
    fn a_crowded_region_borrows_space_its_neighbours_do_not_need() {
        use HeaderItem::*;
        let tool = Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } };
        let h = HeaderLayout::from_items(HeaderSize::Small, [vec![Capy], vec![], vec![tool; 40]]);
        let g = h.resolve(800., [0., 0.], &[], false);
        let right = content_edges(&g, &h, 2).unwrap();
        assert!(right.0 < 400. - 100., "the tools use most of the empty left half: {right:?}");
        assert!(!g.hidden[2].is_empty() && g.overflow[2].is_some());
        assert!(g.hidden[0].is_empty());
    }

    #[test]
    fn adjacent_icon_controls_share_bars_outside_customization() {
        use HeaderItem::*;
        let tool = |command| Tool {
            control: ToolbarControl::Command { command },
        };
        let h = HeaderLayout::from_items(
            HeaderSize::Small,
            [
                vec![
                    Capy,
                    Menu,
                    tool(CommandId::Lasso),
                    Space,
                    tool(CommandId::ScaleRotate),
                ],
                vec![DocumentTitle],
                vec![
                    tool(CommandId::DrawingBrush),
                    tool(CommandId::Eraser),
                    Workspaces,
                    Settings,
                ],
            ],
        );
        let id = |zone: usize, i: usize| h.zones[zone][i].id;
        let at = |g: &HeaderGeometry, id| g.items.iter().find(|i| i.id == id).unwrap().bounds;
        let joined = |g: &HeaderGeometry, gap: f32| {
            for bar in &g.bars {
                let mut members: Vec<_> = bar
                    .items
                    .iter()
                    .map(|id| at(g, *id))
                    .chain(bar.overflow.and_then(|zone| g.overflow[zone]))
                    .collect();
                members.sort_by(|a, b| a.x.total_cmp(&b.x));
                for pair in members.windows(2) {
                    assert_eq!(pair[0].x + pair[0].width + gap, pair[1].x, "{bar:?}");
                }
                let (first, last) = (members[0], members[members.len() - 1]);
                assert_eq!(
                    bar.bounds,
                    Bounds {
                        x: first.x,
                        y: first.y,
                        width: last.x + last.width - first.x,
                        height: first.height,
                    }
                );
            }
        };
        let contiguous = |g: &HeaderGeometry| joined(g, TILE_GAP);
        let g = h.resolve(1600., [0.; 2], &[], false);
        assert_eq!(
            g.bars.iter().map(|b| b.items.clone()).collect::<Vec<_>>(),
            vec![
                vec![id(0, 1), id(0, 2)],
                vec![id(0, 4)],
                vec![id(2, 0), id(2, 1)],
                vec![id(2, 3)]
            ]
        );
        assert_eq!(
            g.bars[0].bounds.height, TILE_SIZE,
            "matches a small toolbar tile"
        );
        assert_eq!(
            at(&g, id(0, 1)).x,
            at(&g, id(0, 0)).x + 42.,
            "Capy stays separate"
        );
        assert_eq!(
            at(&g, id(0, 3)).x,
            at(&g, id(0, 2)).x + 42.,
            "Space separates bars"
        );
        contiguous(&g);
        contiguous(&h.resolve_documents(1600., [0.; 2], &[], false, 3));
        let mut large = h.clone();
        large.size = HeaderSize::Large;
        joined(&large.resolve(1600., [0.; 2], &[], false), 2. * TILE_GAP);
        joined(&large.resolve_documents(1600., [0.; 2], &[], false, 3), 2. * TILE_GAP);

        let editing = h.resolve(1600., [0.; 2], &[], true);
        assert!(editing.bars.is_empty());
        assert_eq!(at(&editing, id(0, 2)).x, at(&editing, id(0, 1)).x + 42. + HEADER_GRIP);

        let mut overflow_joined = false;
        for width in (300..900).step_by(12) {
            let g = h.resolve(width as f32, [0.; 2], &[], false);
            contiguous(&g);
            if let Some(overflow) = g.overflow[2] {
                let bar = g
                    .bars
                    .iter()
                    .find(|b| b.overflow == Some(2))
                    .expect("overflow joins a bar");
                if let Some(last) = bar.items.last() {
                    overflow_joined = true;
                    assert_eq!(at(&g, *last).x + at(&g, *last).width + TILE_GAP, overflow.x);
                }
            }
        }
        assert!(
            overflow_joined,
            "a partly hidden tool bar ends with its overflow button"
        );
    }
    #[test]
    fn empty_center_drop_target_scales_with_width_without_covering_native_controls() {
        for size in HeaderSize::ALL {
            for width in [320., 640., 800., 1600., 3200.] {
                for insets in [[0., 72.], [96., 0.], [80., 120.]] {
                    let mut h = HeaderLayout::painter();
                    h.size = size;
                    h.zones[1].clear();
                    let g = h.resolve(width, insets, &[], true);
                    let b = g.zones[1];
                    if (b.x + b.width / 2. - width / 2.).abs() > 0.5 {
                        let gap = 2. * size.item_gap();
                        let left = content_edges(&g, &h, 0).map_or(0., |e| e.1);
                        let right = content_edges(&g, &h, 2).map_or(width, |e| e.0);
                        assert!((b.x - left - gap).abs() <= 1. || (right - gap - b.x - b.width).abs() <= 1., "{b:?}");
                    }
                    assert_eq!(b.x.fract(), 0.);
                    let usable = width - insets[0] - insets[1] - 6. * size.item_gap();
                    let centered =
                        2. * (width / 2. - insets[0] - size.item_gap()).min(width / 2. - insets[1] - size.item_gap());
                    let expected = (usable / 3.).min(centered).min(320.);
                    assert!(b.width <= expected && b.width > expected - 2., "{b:?}");
                    for x in [b.x + 1., b.x + b.width / 2., b.x + b.width - 1.] {
                        assert_eq!(
                            g.destination([x, size.height() / 2.], size.height()),
                            Some((HeaderZone::Center, None))
                        );
                    }
                    for rect in g
                        .items
                        .iter()
                        .map(|i| i.bounds)
                        .chain(g.overflow.into_iter().flatten())
                    {
                        assert!(rect.intersection(b).is_none());
                        assert!(
                            rect.x >= insets[0] && rect.x + rect.width <= width - insets[1] + 0.01
                        );
                    }
                    let normal = h.resolve(width, insets, &[], false);
                    assert_eq!(normal.zones[1].width, 0., "extra space is only reserved while editing");
                }
            }
        }
    }
    #[test]
    fn native_measurements_are_not_portable_workspace_content() {
        let mut layout = DockLayout::default();
        layout.header_presentation = HeaderPresentation {
            height: 60.,
            items: vec![HeaderItemBounds {
                id: 1,
                bounds: Bounds {
                    x: 6.,
                    y: 6.,
                    width: 48.,
                    height: 48.,
                },
            }], menu: None,
        };
        let history = LayoutHistory::new(&layout);
        history.validate().unwrap();
        assert_eq!(
            history.layout().header_presentation,
            HeaderPresentation::default()
        );
        assert!(
            !serde_json::to_string(&layout)
                .unwrap()
                .contains("header_presentation")
        );
    }
}
