use crate::surface::PopupSlot;

pub const KEYSYM_ESCAPE: u32 = 0xff1b;
pub const KEYSYM_RETURN: u32 = 0xff0d;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputPhase {
    Down,
    Move,
    Up,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Primary,
    Secondary,
    Middle,
    Other(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PenPhase {
    Hover,
    Down,
    Move,
    Up,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PenTool {
    Pen,
    Eraser,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinchPhase {
    Begin,
    Update,
    End,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyModifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub logo: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub keysym: u32,
    pub utf8: String,
    pub modifiers: KeyModifiers,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImeEvent {
    pub delete_before: u32,
    pub delete_after: u32,
    pub commit: Option<String>,
    pub preedit: Option<String>,
    pub preedit_cursor: Option<(i32, i32)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImeState {
    pub enabled: bool,
    pub(crate) cursor_rect: [f32; 4],
    pub(crate) surrounding_text: String,
    pub(crate) cursor_byte: usize,
    pub(crate) anchor_byte: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum HeadlessEvent {
    PointerMove {
        position_logical: [f32; 2],
    },
    PointerButton {
        button: MouseButton,
        pressed: bool,
    },
    PointerLeave,
    PopupPointerMove {
        slot: PopupSlot,
        position_logical: [f32; 2],
    },
    PopupPointerClick {
        slot: PopupSlot,
        position_logical: [f32; 2],
    },
    PopupPen {
        slot: PopupSlot,
        phase: PenPhase,
        position_logical: [f32; 2],
    },
    PopupConfigure {
        slot: PopupSlot,
        logical_size: [u32; 2],
    },
    PopupDismiss {
        slot: PopupSlot,
    },
    Touch {
        slot: i32,
        phase: InputPhase,
        position_logical: [f32; 2],
    },
    Pen {
        phase: PenPhase,
        position_logical: [f32; 2],
        pressure: f32,
        tilt_radians: [f32; 2],
        twist_radians: f32,
        distance: f32,
        tool: PenTool,
    },
    PenLeave,
    Contact(Box<content_input::ContentBatch>),
    Delayed {
        by_ns: u64,
        event: Box<HeadlessEvent>,
    },
    Scroll {
        position_logical: [f32; 2],
        delta_logical: [f32; 2],
    },
    Pinch {
        phase: PinchPhase,
        origin_logical: [f32; 2],
        delta_logical: [f32; 2],
        scale: f32,
        rotation: f32,
    },
    Key {
        key: KeyEvent,
    },
    Modifiers(KeyModifiers),
    Ime {
        ime: ImeEvent,
    },
    WindowConfigure {
        logical_size: [u32; 2],
        scale: f64,
        resizing: bool,
        maximized: bool,
        activated: bool,
    },
    WindowFocus(bool),
    Insets {
        insets: ctk::WindowInsets,
        rotation: ctk_runtime::state::DisplayRotation,
    },
    Platform(ctk_runtime::lifecycle::PlatformEvent),
    Drop(ctk_runtime::services::DropInput),
    CloseWindow,
}
