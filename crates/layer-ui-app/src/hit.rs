use ctk::{HitRegistry as GenericHitRegistry, LocalHit, OwnedHits};
pub use ctk::{WindowCommand, WindowControlButton};
use layer_ui::{ApplicationMenu, CloseDecision, ColorSlot, DrawerAnchor, Panel};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DrawerId {
    Header(u32),
    Tile { panel: Panel, tile: u32 },
    Column { column: u32, group: u32 },
    Phone,
}

impl DrawerId {
    pub const fn from_anchor(anchor: DrawerAnchor) -> Self {
        match anchor {
            DrawerAnchor::Header { id } => Self::Header(id),
            DrawerAnchor::Tile { panel, tile } => Self::Tile { panel, tile },
            DrawerAnchor::Column { column, group, .. } => Self::Column { column, group },
            DrawerAnchor::Phone { .. } => Self::Phone,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetQuery {
    WindowControl(WindowControlButton),
    HeaderDrag,
    CloseConfirm(CloseDecision),
    WorkspaceClose { discard: bool },
    CommandSearch,
    CanvasViewInfo,
    Zen,
    MainMenu,
    Menu(ApplicationMenu),
    PopupMenu,
    PopupTooltip,
    LayerBlend,
    LayerRenameInput,
    SizeSlider,
    OpacitySlider,
    LayerOpacitySlider,
    BrushesList,
    LayersList,
    ProofDial,
    ColorWheel,
    ColorHdrArc,
    ColorSlot(ColorSlot),
    ColorSwap,
    NavigatorOverview,
    LayerRow(u64),
    RightColumnEdge,
    Drawer,
    DrawerGrip(Panel),
    GroupGrip(Panel),
    Grip(Panel),
    Tab(Panel),
    Collapsed(Panel),
    Bubble(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PanelSlot {
    Group(u32),
    Drawer(DrawerId),
    Bubble(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComponentKey {
    Header,
    Bridges,
    CollapsedColumn(u32),
    Group(u32),
    Workspace,
    DropHint,
    Drawer(DrawerId),
    Bubble(u32),
    Canvas,
    Popups,
    Panel(PanelSlot, Panel),
}

pub type HitRegistry = GenericHitRegistry<LocalHit>;
pub type SceneHits = OwnedHits<LocalHit, ComponentKey>;
