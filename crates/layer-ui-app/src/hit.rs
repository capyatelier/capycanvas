use ctk::{LocalHit, OwnedHits, SurfaceSlot};
use ctk::WindowControlButton;
use layer_ui::{ApplicationMenu, CloseDecision, ColorSlot, DrawerAnchor, Panel, ToolbarControl};

pub(crate) const SURFACE_SLOT_PRIMARY: SurfaceSlot = SurfaceSlot(0);
pub(crate) const SURFACE_SLOT_EXPANDED: SurfaceSlot = SurfaceSlot(1);
pub(crate) const BUBBLE_SLOT_CHOOSER: SurfaceSlot = SurfaceSlot(0);
pub(crate) const BUBBLE_SLOT_PILL: SurfaceSlot = SurfaceSlot(1);
pub(crate) const BUBBLE_SLOT_CARD: SurfaceSlot = SurfaceSlot(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DrawerId {
    Header(u32),
    Tile { panel: Panel, tile: u32 },
    Column { column: u32, group: u32 },
    Phone,
    Button,
    QuickMenu,
}

impl DrawerId {
    pub const fn from_anchor(anchor: DrawerAnchor) -> Self {
        match anchor {
            DrawerAnchor::Header { id } => Self::Header(id),
            DrawerAnchor::Tile { panel, tile } => Self::Tile { panel, tile },
            DrawerAnchor::Column { column, group, .. } => Self::Column { column, group },
            DrawerAnchor::Phone { .. } => Self::Phone,
            DrawerAnchor::Button { .. } => Self::Button,
            DrawerAnchor::QuickMenu { .. } => Self::QuickMenu,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetQuery {
    LaunchCover,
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
    PopupRow(&'static str),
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
    HeaderTool(ToolbarControl),
    GalleryNew,
    GalleryImport,
    GallerySelect,
    GalleryBack,
    GalleryItem(usize),
    GalleryRenameField,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PanelSlot {
    Group(u32),
    Drawer(DrawerId),
    Bubble(u32),
    SettingsBar,
    SettingsBarPopover,
}

impl PanelSlot {
    pub(crate) fn is_settings_bar(self) -> bool {
        matches!(self, Self::SettingsBar | Self::SettingsBarPopover)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ComponentKey {
    TransitionBackdrop,
    Header,
    Phone,
    PhoneSliders,
    PhoneScrim,
    PhoneMenuShell,
    PhoneMenuFocus,
    PhoneMenu,
    Bridges,
    CollapsedColumn(u32),
    Group(u32),
    Workspace,
    DropHint,
    Drawer(DrawerId),
    Bubble(u32),
    Canvas,
    BrushSettings,
    Calibration,
    Reading,
    SetList,
    Popups,
    Panel(PanelSlot, Panel),
    Gallery,
    TransitionHero,
    Launch,
    WindowOutline,
}

pub(crate) type SceneHits = OwnedHits<LocalHit, ComponentKey>;
