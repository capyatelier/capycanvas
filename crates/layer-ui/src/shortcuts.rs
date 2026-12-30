//! One configurable keymap routes to the same typed actions as native controls.
//! Raw pen samples and gesture records are deliberately not keyboard commands.
use crate::*;
use crate::localization::{Localizer, MessageId, UiLanguage, FluentArgs};

use serde::{Deserialize, Serialize};
pub(crate) const MAX_SHORTCUTS: usize = 4;
pub const RIGHT_MOUSE_BUTTON: &str = "mouse_right";

/// Native text editing is not the canvas keymap. Hosts execute these through
/// their text editor; shared copy and standard shortcut hints live here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextEditAction {
    Cut,
    Copy,
    Paste,
    SelectAll,
}
impl TextEditAction {
    pub fn letter(self) -> &'static str {
        match self {
            Self::Cut => "x",
            Self::Copy => "c",
            Self::Paste => "v",
            Self::SelectAll => "a",
        }
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct TextEditMenuItem {
    pub action: TextEditAction,
    pub label: std::sync::Arc<str>,
    pub key: KeyChord,
    pub shortcut: String,
}
pub fn text_edit_menu(platform: Platform) -> Vec<TextEditMenuItem> { text_edit_menu_localized(platform, &Localizer::shared(UiLanguage::English)) }
pub fn text_edit_menu_localized(platform: Platform, l: &Localizer) -> Vec<TextEditMenuItem> {
    [
        (TextEditAction::Cut, MessageId::COMMAND_CUT),
        (TextEditAction::Copy, MessageId::COMMAND_COPY),
        (TextEditAction::Paste, MessageId::SHORTCUT_PASTE),
        (TextEditAction::SelectAll, MessageId::SHORTCUT_SELECT_ALL),
    ]
    .into_iter()
    .map(|(action, label)| {
        let key = key(action.letter(), true, false);
        TextEditMenuItem {
            action,
            label: l.text(label),
            shortcut: key.localized_label(platform, l),
            key,
        }
    })
    .collect()
}
pub fn text_edit_context_menu(platform: Platform, l: &Localizer) -> ContextMenu {
    let items = text_edit_menu_localized(platform, l).into_iter()
        .map(|item| ContextMenuItem::command(item.label.as_ref(), UiAction::TextEdit { action: item.action }))
        .collect();
    ContextMenu { title: String::new(), sections: vec![items] }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct KeyChord {
    pub key: String,
    #[serde(default)]
    pub command: bool,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub alt: bool,
}
pub const DEAD_KEY: &str = "Dead";
pub fn shortcut_key<'a>(key: &'a str, latin: Option<&'a str>) -> &'a str {
    if key.is_ascii() && key != DEAD_KEY { key } else { latin.unwrap_or(key) }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutKeyInput {
    #[serde(flatten)]
    pub chord: KeyChord,
    #[serde(default)]
    pub latin: Option<String>,
}
impl From<KeyChord> for ShortcutKeyInput {
    fn from(chord: KeyChord) -> Self { Self { chord, latin: None } }
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NativeKeyBinding {
    #[serde(flatten)]
    pub chord: KeyChord,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub control: bool,
}
impl NativeKeyBinding {
    pub fn localized_label(&self, platform: Platform, localization: &Localizer) -> String {
        let mut chord = self.chord.clone();
        chord.command |= self.control;
        chord.localized_label(platform, localization)
    }
}
impl KeyChord {
    fn apple_control(&self, platform: Platform) -> bool {
        platform.apple() && self.command && self.key == "tab"
    }
    pub fn native_binding(&self, platform: Platform) -> NativeKeyBinding {
        let control = self.apple_control(platform);
        let mut chord = self.clone();
        chord.command &= !control;
        NativeKeyBinding { chord, control }
    }
    pub fn new(key: &str, modifiers: Modifiers) -> Self {
        let key = key.to_lowercase();
        let key = match key.as_str() {
            "kp_add" | "keypadadd" | "add" => "+".to_string(),
            "kp_subtract" | "keypadsubtract" | "subtract" => "-".to_string(),
            "iso_left_tab" => "tab".to_string(),
            key => key.to_string(),
        };
        let key = Self::device_key(&key).map_or(key, str::to_owned);
        match Self::modifier_name(&key) {
            Some(name) => Self {
                key: name.into(),
                command: modifiers.command && name != "control" && name != "meta",
                shift: modifiers.shift && name != "shift",
                alt: modifiers.alt && name != "alt",
            },
            None => Self {
                key,
                command: modifiers.command,
                shift: modifiers.shift,
                alt: modifiers.alt,
            },
        }
    }
    pub fn modifier_name(key: &str) -> Option<&'static str> {
        Some(match key {
            "shift" | "shift_l" | "shift_r" => "shift",
            "control" | "control_l" | "control_r" | "ctrl" => "control",
            "alt" | "alt_l" | "alt_r" => "alt",
            "meta" | "meta_l" | "meta_r" | "super" | "super_l" | "super_r" => "meta",
            _ => return None,
        })
    }
    pub fn device_key(key: &str) -> Option<&'static str> {
        Some(match key.strip_prefix("xf86").unwrap_or(key) {
            "volumeup" | "audiovolumeup" | "audioraisevolume" => "volumeup",
            "volumedown" | "audiovolumedown" | "audiolowervolume" => "volumedown",
            "volumemute" | "audiovolumemute" | "audiomute" => "volumemute",
            "mediaplaypause" | "audioplay" | "audiopause" => "mediaplaypause",
            "mediatracknext" | "audionext" => "mediatracknext",
            "mediatrackprevious" | "audioprev" => "mediatrackprevious",
            _ => return None,
        })
    }
    fn device_label_localized(key: &str, l: &Localizer) -> Option<String> {
        if let Some(button) = key.strip_prefix("pad_button_") {
            return Some(shortcut_pad_button(l, button.into()));
        }
        if let Some(name) = key.strip_prefix("xf86").filter(|name| !name.is_empty()) {
            return Some(name[..1].to_uppercase() + &name[1..]);
        }
        if let Some(button) = key.strip_prefix("gamepad_") {
            return GAMEPAD_BUTTONS
                .contains(&key)
                .then(|| shortcut_gamepad_button(l, match button {
                    "up" => "↑".into(),
                    "down" => "↓".into(),
                    "left" => "←".into(),
                    "right" => "→".into(),
                    "select" => l.text(MessageId::SHORTCUT_GAMEPAD_SELECT).to_string(),
                    "start" => l.text(MessageId::SHORTCUT_GAMEPAD_START).to_string(),
                    "home" => l.text(MessageId::SHORTCUT_GAMEPAD_HOME).to_string(),
                    _ => button.to_uppercase(),
                }));
        }
        Some(l.text(match key {
            RIGHT_MOUSE_BUTTON => MessageId::SHORTCUT_RIGHT_MOUSE_BUTTON,
            "volumeup" => MessageId::SHORTCUT_VOLUME_UP,
            "volumedown" => MessageId::SHORTCUT_VOLUME_DOWN,
            "volumemute" => MessageId::SHORTCUT_MUTE,
            "mediaplaypause" => MessageId::SHORTCUT_PLAY_PAUSE,
            "mediatracknext" => MessageId::SHORTCUT_NEXT_TRACK,
            "mediatrackprevious" => MessageId::SHORTCUT_PREVIOUS_TRACK,
            _ => return None,
        }).to_string())
    }
    /// Any key or button, alone or combined; Escape stays free to cancel.
    pub fn holdable(&self) -> bool {
        match self.key.as_str() {
            "shift" => !self.shift,
            "alt" => !self.alt,
            "control" => !self.command,
            "meta" | RIGHT_MOUSE_BUTTON => true,
            _ => self.validate().is_ok(),
        }
    }
    pub fn validate_for_localized(&self, held: bool, l: &Localizer) -> Result<(), String> {
        if held && self.holdable() {
            return Ok(());
        }
        self.validate_localized(l)
    }
    pub fn validate_localized(&self, l: &Localizer) -> Result<(), String> {
        let printable = self.key.chars().count() == 1 && !self.key.chars().any(char::is_control);
        let named = matches!(
            self.key.as_str(),
            "enter"
                | "tab"
                | "backspace"
                | "delete"
                | "insert"
                | "home"
                | "end"
                | "pageup"
                | "pagedown"
                | "arrowleft"
                | "arrowright"
                | "arrowup"
                | "arrowdown"
        ) || Self::device_key(&self.key).is_some()
            || self.key.starts_with("pad_button_")
            || self.key.strip_prefix("xf86").is_some_and(|name| !name.is_empty())
            || GAMEPAD_BUTTONS.contains(&self.key.as_str())
            || (self.key.len() > 1
                && !self.key.starts_with("gamepad_")
                && self.key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
            || self
            .key
            .strip_prefix('f')
            .and_then(|n| n.parse::<u8>().ok())
            .is_some_and(|n| (1..=24).contains(&n));
        if !(printable || named)
            || self.key.len() > 32
            || self.key != self.key.to_lowercase()
            || Self::modifier(&self.key)
            || self.key == RIGHT_MOUSE_BUTTON
            || self.key == "escape"
        {
            return Err(l.text(MessageId::SHORTCUT_KEY_UNAVAILABLE).to_string());
        }
        Ok(())
    }
    pub fn validate(&self) -> Result<(), String> { self.validate_localized(&Localizer::shared(UiLanguage::English)) }
    pub fn validate_for(&self, held: bool) -> Result<(), String> { self.validate_for_localized(held, &Localizer::shared(UiLanguage::English)) }
    pub fn modifier(key: &str) -> bool {
        matches!(
            key,
            "shift"
                | "control"
                | "alt"
                | "meta"
                | "super"
                | "shift_l"
                | "shift_r"
                | "control_l"
                | "control_r"
                | "alt_l"
                | "alt_r"
                | "meta_l"
                | "meta_r"
                | "super_l"
                | "super_r"
                | "capslock"
                | "caps_lock"
                | "altgraph"
                | "iso_level3_shift"
        )
    }
    pub fn available(&self, platform: Platform) -> bool {
        !(platform.web()
            && (matches!(self.key.as_str(), "f5" | "f11" | "f12")
                || self.command
                    && !self.alt
                    && (matches!(self.key.as_str(), "w" | "t" | "n" | "r" | "l" | "q" | "p" | "tab" | "pageup" | "pagedown")
                        || self.shift && self.key == "a")))
    }
    pub fn label(&self, platform: Platform) -> String { self.localized_label(platform, &Localizer::shared(UiLanguage::English)) }
    pub fn localized_label(&self, platform: Platform, l: &Localizer) -> String { self.localized_label_parts(platform, l).join("+") }
    pub fn label_parts(&self, platform: Platform) -> Vec<String> { self.localized_label_parts(platform, &Localizer::shared(UiLanguage::English)) }
    pub fn localized_label_parts(&self, platform: Platform, l: &Localizer) -> Vec<String> {
        let mut parts = Vec::new();
        let shift_first = matches!(platform, Platform::Gtk | Platform::Web);
        if self.shift && shift_first {
            parts.push(l.text(MessageId::SHORTCUT_SHIFT).to_string());
        }
        if self.command {
            parts.push(if self.apple_control(platform) { "⌃".to_string() } else if platform.apple() { "⌘".to_string() } else { l.text(MessageId::SHORTCUT_CTRL).to_string() });
        }
        if self.alt {
            parts.push(l.text(MessageId::SHORTCUT_ALT).to_string());
        }
        if self.shift && !shift_first {
            parts.push(l.text(MessageId::SHORTCUT_SHIFT).to_string());
        }
        parts.push(match self.key.as_str() {
            " " => l.text(MessageId::SHORTCUT_SPACE).to_string(),
            "control" => if platform.apple() { "⌃".to_string() } else { l.text(MessageId::SHORTCUT_CTRL).to_string() },
            "alt" => if platform.apple() { "⌥".to_string() } else { l.text(MessageId::SHORTCUT_ALT).to_string() },
            "enter" => l.text(MessageId::SHORTCUT_KEY_ENTER).to_string(),
            "tab" => l.text(MessageId::SHORTCUT_KEY_TAB).to_string(),
            "backspace" => l.text(MessageId::SHORTCUT_KEY_BACKSPACE).to_string(),
            "delete" => l.text(MessageId::SHORTCUT_KEY_DELETE).to_string(),
            "insert" => l.text(MessageId::SHORTCUT_KEY_INSERT).to_string(),
            "home" => l.text(MessageId::SHORTCUT_KEY_HOME).to_string(),
            "end" => l.text(MessageId::SHORTCUT_KEY_END).to_string(),
            "pageup" => l.text(MessageId::SHORTCUT_KEY_PAGEUP).to_string(),
            "pagedown" => l.text(MessageId::SHORTCUT_KEY_PAGEDOWN).to_string(),
            "shift" => l.text(MessageId::SHORTCUT_KEY_SHIFT).to_string(),
            "meta" => l.text(MessageId::SHORTCUT_KEY_META).to_string(),
            "arrowleft" => "←".into(),
            "arrowright" => "→".into(),
            "arrowup" => "↑".into(),
            "arrowdown" => "↓".into(),
            key if key.len() == 1 => key.to_uppercase(),
            key if let Some(label) = Self::device_label_localized(key, l) => label,
            key => {
                let mut chars = key.chars();
                chars.next().map_or_else(String::new, |c| {
                    c.to_uppercase().collect::<String>() + chars.as_str()
                })
            }
        });
        parts
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ShortcutAction {
    Action {
        action: Box<UiAction>,
    },
    /// A momentary input mode: release its recorded key to leave it.
    Navigate { mode: crate::NavigationMode },
    /// Use a tool or brush until release, then return to the previous one.
    Hold {
        action: Box<UiAction>,
    },
    /// Turn a mode on until release, then restore what it replaced.
    Momentary {
        action: Box<UiAction>,
    },
    Gallery { key: GalleryKey },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GalleryKey { Open, Back, NewFolder, Rename, Delete, SelectAll }
impl GalleryKey {
    pub const ALL: [Self; 6] = [Self::Open, Self::Back, Self::NewFolder, Self::Rename, Self::Delete, Self::SelectAll];
    fn id(self) -> &'static str {
        match self {
            Self::Open => "gallery.open",
            Self::Back => "gallery.back",
            Self::NewFolder => "gallery.new_folder",
            Self::Rename => "gallery.rename",
            Self::Delete => "gallery.delete",
            Self::SelectAll => "gallery.select_all",
        }
    }
    fn label(self) -> ShortcutLabel {
        match self {
            Self::Open => ShortcutLabel::Message(MessageId::GALLERY_ACTION_OPEN),
            Self::Back => ShortcutLabel::Message(MessageId::COMMON_BACK),
            Self::NewFolder => ShortcutLabel::Message(MessageId::GALLERY_ACTION_NEW_FOLDER),
            Self::Rename => ShortcutLabel::Message(MessageId::GALLERY_ACTION_RENAME),
            Self::Delete => ShortcutLabel::Message(MessageId::GALLERY_ACTION_DELETE),
            Self::SelectAll => ShortcutLabel::Command(CommandId::SelectAll),
        }
    }
}
impl ShortcutAction {
    pub fn held(&self) -> bool {
        matches!(self, Self::Navigate { .. } | Self::Hold { .. } | Self::Momentary { .. })
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum BindingScope {
    #[default]
    Application,
    Canvas,
    Gallery,
    Tools {
        categories: Vec<ToolCategory>,
    },
}
impl BindingScope {
    pub fn specificity(&self) -> u8 {
        match self {
            Self::Application => 0,
            Self::Canvas | Self::Gallery => 1,
            Self::Tools { .. } => 2,
        }
    }
    pub fn applies(&self, canvas: Option<ToolCategory>) -> bool {
        match self {
            Self::Application => true,
            Self::Canvas => canvas.is_some(),
            Self::Gallery => false,
            Self::Tools { categories } => canvas.is_some_and(|c| categories.contains(&c)),
        }
    }
    pub fn overlaps(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Tools { categories: a }, Self::Tools { categories: b }) => a.iter().any(|c| b.contains(c)),
            (Self::Gallery, Self::Canvas | Self::Tools { .. }) | (Self::Canvas | Self::Tools { .. }, Self::Gallery) => false,
            _ => true,
        }
    }
}
pub const GAMEPAD_BUTTONS: [&str; 17] = [
    "gamepad_a",
    "gamepad_b",
    "gamepad_x",
    "gamepad_y",
    "gamepad_l1",
    "gamepad_r1",
    "gamepad_l2",
    "gamepad_r2",
    "gamepad_select",
    "gamepad_start",
    "gamepad_l3",
    "gamepad_r3",
    "gamepad_up",
    "gamepad_down",
    "gamepad_left",
    "gamepad_right",
    "gamepad_home",
];
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GestureTrigger {
    pub id: &'static str,
    pub label: MessageId,
    pub default: &'static str,
    pub held: bool,
}
pub const PENCIL_DOUBLE_TAP_TRIGGER: &str = "pencil.double_tap";
pub const PENCIL_SQUEEZE_TRIGGER: &str = "pencil.squeeze";
pub const PENCIL_IPAD_SETTING_ACTION: &str = "pencil.ipad_setting";

pub(crate) fn pencil_trigger(gesture: PencilGesture) -> &'static str {
    match gesture {
        PencilGesture::DoubleTap => PENCIL_DOUBLE_TAP_TRIGGER,
        PencilGesture::Squeeze => PENCIL_SQUEEZE_TRIGGER,
    }
}

pub(crate) fn pencil_gesture_for_trigger(trigger: &str) -> Option<PencilGesture> {
    match trigger {
        PENCIL_DOUBLE_TAP_TRIGGER => Some(PencilGesture::DoubleTap),
        PENCIL_SQUEEZE_TRIGGER => Some(PencilGesture::Squeeze),
        _ => None,
    }
}

pub const GESTURE_TRIGGERS: [GestureTrigger; 8] = [
    GestureTrigger { id: "touch.tap.2", label: MessageId::SHORTCUT_TWO_FINGER_TAP, default: "command.Undo", held: false },
    GestureTrigger { id: "touch.tap.3", label: MessageId::SHORTCUT_THREE_FINGER_TAP, default: "command.Redo", held: false },
    GestureTrigger { id: "touch.tap.4", label: MessageId::SHORTCUT_FOUR_FINGER_TAP, default: "command.ZenMode", held: false },
    GestureTrigger { id: "pen.button.primary", label: MessageId::SHORTCUT_LOWER_SIDE_BUTTON, default: "hold.eyedropper", held: true },
    GestureTrigger { id: "pen.button.secondary", label: MessageId::SHORTCUT_UPPER_SIDE_BUTTON, default: "", held: true },
    GestureTrigger { id: "pen.button.tertiary", label: MessageId::SHORTCUT_THIRD_SIDE_BUTTON, default: "", held: true },
    GestureTrigger { id: PENCIL_DOUBLE_TAP_TRIGGER, label: MessageId::SHORTCUT_PENCIL_DOUBLE_TAP, default: "", held: false },
    GestureTrigger { id: PENCIL_SQUEEZE_TRIGGER, label: MessageId::SHORTCUT_PENCIL_SQUEEZE, default: "", held: false },
];
pub const MODIFIER_CAPTURE: &str = "modifier";
pub(crate) const MODIFIER_PREFIX: &str = "modifier:";
/// Holding the key uses an action until it's released, chosen per kind of tool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoldKey {
    pub key: KeyChord,
    #[serde(default)]
    pub actions: std::collections::BTreeMap<ToolCategory, String>,
}
const BRUSH_SIZE_DRAG: &str = "canvas.brush_size";
pub(crate) const PICK_LAYER: &str = "canvas.pick_layer";
pub(crate) const STRAIGHT_LINE: &str = "canvas.straight_line";
pub(crate) struct BrushSizeDragAction {
    id: &'static str,
    mode: crate::NavigationMode,
    label: MessageId,
    pub similar_apps: MessageId,
}
static BRUSH_SIZE_DRAGS: [BrushSizeDragAction; 4] = [
    BrushSizeDragAction { id: BRUSH_SIZE_DRAG, mode: crate::NavigationMode::BrushSize, label: MessageId::SHORTCUT_BRUSH_RADIUS, similar_apps: MessageId::SHORTCUT_BRUSH_RADIUS_APPS },
    BrushSizeDragAction { id: "canvas.brush_diameter", mode: crate::NavigationMode::BrushDiameter, label: MessageId::SHORTCUT_BRUSH_DIAMETER, similar_apps: MessageId::SHORTCUT_BRUSH_DIAMETER_APPS },
    BrushSizeDragAction { id: "canvas.brush_size_from_smallest", mode: crate::NavigationMode::BrushSizeFromSmallest, label: MessageId::SHORTCUT_BRUSH_RADIUS_FROM_SMALLEST, similar_apps: MessageId::SHORTCUT_BRUSH_RADIUS_FROM_SMALLEST_APPS },
    BrushSizeDragAction { id: "canvas.brush_diameter_from_smallest", mode: crate::NavigationMode::BrushDiameterFromSmallest, label: MessageId::SHORTCUT_BRUSH_DIAMETER_FROM_SMALLEST, similar_apps: MessageId::SHORTCUT_BRUSH_DIAMETER_FROM_SMALLEST_APPS },
];
pub(crate) fn brush_size_drag(id: &str) -> Option<&'static BrushSizeDragAction> {
    BRUSH_SIZE_DRAGS.iter().find(|drag| drag.id == id)
}
pub(crate) const BRUSH_SHIFT_CONTEXTS: [ToolCategory; 6] = [
    ToolCategory::Drawing,
    ToolCategory::Erasing,
    ToolCategory::Blending,
    ToolCategory::Warping,
    ToolCategory::Retouching,
    ToolCategory::FillGradient,
];
fn hold_key_contexts<'a>(definition: &'a ShortcutDefinition, key: &KeyChord) -> (&'a [ToolCategory], Option<&'static str>) {
    let bare = !key.command && !key.shift && !key.alt;
    match (definition.id.as_str(), key.key.as_str(), bare) {
        ("hold.eyedropper", RIGHT_MOUSE_BUTTON, _) => (&crate::shortcut_page::CONTEXTS, None),
        (id, "shift", true) if id == STRAIGHT_LINE || brush_size_drag(id).is_some() => (&BRUSH_SHIFT_CONTEXTS, None),
        (PICK_LAYER, "control", true) => (&[ToolCategory::MoveTransform], Some("command.Move")),
        _ => match &definition.scope {
            BindingScope::Tools { categories } => (categories.as_slice(), None),
            _ => (&crate::shortcut_page::CONTEXTS, None),
        },
    }
}
/// Commands that can be switched on only while a key or button is held.
pub const MOMENTARY_COMMANDS: [CommandId; 8] = [
    CommandId::CloneSourceArm,
    CommandId::SnapRulers,
    CommandId::ShowRulers,
    CommandId::FlipHorizontal,
    CommandId::FlipVertical,
    CommandId::ZenMode,
    CommandId::SoftProof,
    CommandId::PreviewSdr,
];
/// Tools the pen's eraser end can use in place of the current one.
pub const ERASER_END_TOOLS: [CommandId; 6] =
    [CommandId::Eraser, CommandId::Pen, CommandId::Pencil, CommandId::Brush, CommandId::Airbrush, CommandId::Blend];
/// The held variant of a press action, if it has one.
pub fn hold_id(target: &str) -> Option<String> {
    match target {
        PICK_LAYER | STRAIGHT_LINE => Some(target.into()),
        _ if brush_size_drag(target).is_some() => Some(target.into()),
        "command.Eyedropper" => Some("hold.eyedropper".into()),
        "command.Eraser" => Some("hold.eraser".into()),
        "command.Move" => Some("hold.move".into()),
        "command.Hand" => Some("canvas.pan".into()),
        "command.Zoom" => Some("canvas.zoom".into()),
        "command.ZoomOut" => Some("canvas.zoom_out".into()),
        "command.RotateView" => Some("canvas.rotate".into()),
        _ => holdable(target).then(|| format!("hold.{target}")),
    }
}
/// The press action a held binding belongs to.
pub fn hold_target(id: &str) -> Option<String> {
    match id {
        PICK_LAYER | STRAIGHT_LINE => Some(id.into()),
        _ if brush_size_drag(id).is_some() => Some(id.into()),
        "hold.eyedropper" => Some("command.Eyedropper".into()),
        "hold.eraser" => Some("command.Eraser".into()),
        "hold.move" => Some("command.Move".into()),
        "canvas.pan" => Some("command.Hand".into()),
        "canvas.zoom" => Some("command.Zoom".into()),
        "canvas.zoom_out" => Some("command.ZoomOut".into()),
        "canvas.rotate" => Some("command.RotateView".into()),
        _ => id.strip_prefix("hold.").filter(|target| holdable(target)).map(String::from),
    }
}
fn holdable(target: &str) -> bool {
    let command = |id: &str| CommandId::ALL.into_iter().find(|c| c.shortcut_id() == id);
    target == "color.transparent"
        || target.strip_prefix("brush.").is_some_and(|id| id.parse::<u32>().ok().is_some_and(|id| preset(id).is_ok()))
        || command(target).is_some_and(|c| CommandId::TOOLS.contains(&c) || MOMENTARY_COMMANDS.contains(&c))
}
#[derive(Clone, Debug, PartialEq)]
pub enum ShortcutLabel {
 Message(MessageId), Command(CommandId), Family(ToolFamily), Brush(u32), Size(f32), Opacity(u8), Held(Box<ShortcutLabel>), Modifier(KeyChord, Platform), Literal(String),
}
impl ShortcutLabel {
 pub(crate) fn named_tool(&self) -> Option<CommandId> {
  match self {
   Self::Command(command) => command.paint_tool().map(|_| *command),
   Self::Brush(id) => match crate::tools::preset(*id).ok()? {
    layer_core::DefaultBrushPreset::Pencil => Some(CommandId::Pencil),
    layer_core::DefaultBrushPreset::Eraser => Some(CommandId::Eraser),
    layer_core::DefaultBrushPreset::Airbrush => Some(CommandId::Airbrush),
    layer_core::DefaultBrushPreset::CloneStamp => Some(CommandId::Clone),
    layer_core::DefaultBrushPreset::HealingBrush => Some(CommandId::Heal),
    layer_core::DefaultBrushPreset::SpotHealingBrush => Some(CommandId::SpotHeal),
    _ => None,
   },
   _ => None,
  }
 }
 pub fn resolve(&self, l: &Localizer) -> String {
  match self {
   Self::Message(id) => l.text(*id).to_string(),
   Self::Command(c) => c.localized_label(l).to_string(),
   Self::Family(f) => f.localized_label(l).to_string(),
   Self::Brush(id) => crate::tools::brush_label_localized(*id, l).map_or_else(String::new, |label| label.to_string()),
   Self::Size(value) => shortcut_brush_size(l, value.to_string()),
   Self::Opacity(value) => shortcut_brush_opacity(l, value.to_string()),
   Self::Held(label) => shortcut_while_held(l, label.resolve(l)),
   Self::Modifier(key, platform) => shortcut_modifier_key(l, key.localized_label(*platform, l)),
   Self::Literal(text) => text.clone(),
  }
 }
}
fn shortcut_format(l: &Localizer, id: MessageId, values: &[(&str, String)]) -> String {
 let mut args = FluentArgs::new();
 for (key, value) in values { args.set(*key, value.as_str()); }
 l.format(id, &args)
}
#[derive(Clone, Debug, PartialEq)]
pub struct ShortcutDefinition {
    pub id: String,
    pub label: ShortcutLabel,
    pub action: ShortcutAction,
    pub repeat: bool,
    pub scope: BindingScope,
    /// Held variants name the press action they belong to.
    pub target: Option<String>,
}
impl ShortcutDefinition {
    pub(crate) fn assignable(&self) -> bool {
        self.target.as_ref().is_none_or(|target| *target == self.id)
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct ShortcutRow {
    pub id: String,
    pub label: String,
    pub group: String,
    pub subgroup: String,
    pub detail: String,
    pub scope: String,
    pub scope_caption: String,
    pub subtitle: String,
    pub bindings: Vec<Vec<String>>,
    pub gestures: Vec<String>,
    pub shortcut: String,
    /// Whether the current binding set differs from the defaults, not merely
    /// whether a saved override exists. The order of alternatives is immaterial.
    pub modified: bool,
    pub visible: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShownConflict {
    pub shortcut: String,
    pub owner: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShortcutCapture {
    pub id: String,
    pub label: String,
    pub chord: Option<KeyChord>,
    pub shortcut: String,
    #[serde(default)]
    pub keys: Vec<String>,
    pub conflict: Option<String>,
    pub error: Option<String>,
    /// A new modifier key that already exists opens it instead.
    #[serde(default)]
    pub existing: bool,
    /// Authored in the core; hosts display this without composing messages.
    #[serde(default)]
    pub notice: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutCaptureIcon { Information, Keyboard, Warning }

impl ShortcutCaptureIcon {
    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Information => "dialog-information-symbolic",
            Self::Keyboard => "input-keyboard-symbolic",
            Self::Warning => "dialog-warning-symbolic",
        }
    }
}
impl ShortcutCapture {
    pub(crate) fn listening(id: String, label: String, prompt: String) -> Self {
        Self {
            id,
            label,
            chord: None,
            shortcut: prompt,
            keys: Vec::new(),
            conflict: None,
            error: None,
            existing: false,
            notice: String::new(),
        }
    }
    pub(crate) fn reset_listening(&mut self, prompt: String) {
        self.chord = None;
        self.keys.clear();
        self.conflict = None;
        self.error = None;
        self.existing = false;
        self.notice.clear();
        self.shortcut = prompt;
    }
    pub fn accepts_secondary_click(&self) -> bool {
        self.id == MODIFIER_CAPTURE || crate::parse_quick_menu_action_id(&self.id).is_some()
    }
    pub fn shown_conflict(&self) -> Option<ShownConflict> {
        self.conflict.as_ref().map(|owner| ShownConflict {
            shortcut: self.shortcut.clone(),
            owner: owner.clone(),
        })
    }
    pub fn confirm_action(&self) -> crate::PreferenceAction {
        let shown = self.shown_conflict();
        crate::PreferenceAction::ConfirmShortcut { replace: shown.is_some(), shown }
    }
    pub fn confirm_message(&self) -> crate::MessageId {
        match (self.existing, self.conflict.is_some()) {
            (true, _) => crate::MessageId::NATIVE_SHORTCUTS_OPEN,
            (false, true) => crate::MessageId::NATIVE_SHORTCUTS_REASSIGN,
            (false, false) => crate::MessageId::NATIVE_SHORTCUTS_ADD,
        }
    }
    pub fn icon(&self) -> ShortcutCaptureIcon {
        if self.existing { ShortcutCaptureIcon::Information }
        else if self.notice.is_empty() { ShortcutCaptureIcon::Keyboard }
        else { ShortcutCaptureIcon::Warning }
    }
}

/// Exact semantic aliases, shared by binding hints and command discovery.
/// Tool variants with parameters only share hints; they are not aliases here.
pub(crate) fn action_command(action: &UiAction) -> Option<CommandId> {
    match action.unscoped() {
        UiAction::Invoke { command } => Some(*command),
        UiAction::Layer { action: LayerAction::FillSelection } => Some(CommandId::FillSelection),
        UiAction::Layer { action: LayerAction::Deselect } => Some(CommandId::Deselect),
        UiAction::Layer { action: LayerAction::InvertSelection } => Some(CommandId::InvertSelection),
        UiAction::Layer { action: LayerAction::New { group: false, clipped: false } } => Some(CommandId::AddLayer),
        UiAction::Layer { action: LayerAction::NewVector } => Some(CommandId::NewVectorLayer),
        _ => None,
    }
}

pub(crate) fn tool_command(action: &UiAction) -> Option<CommandId> {
    let UiAction::Layer { action: LayerAction::Tool { tool } } = action.unscoped() else {
        return None;
    };
    Some(match tool {
        LayerCanvasTool::Region { fill: true, .. } => CommandId::Fill,
        LayerCanvasTool::Region { fill: false, .. } => CommandId::AutoSelect,
        LayerCanvasTool::Gradient { .. } => CommandId::Gradient,
        LayerCanvasTool::Figure { .. } => CommandId::Figure,
        LayerCanvasTool::Ruler { .. } => CommandId::Ruler,
        LayerCanvasTool::Hand => CommandId::Hand,
        LayerCanvasTool::Zoom => CommandId::Zoom,
        LayerCanvasTool::RotateView => CommandId::RotateView,
        tool if tool.picks_color() => CommandId::Eyedropper,
        LayerCanvasTool::Select => CommandId::Lasso,
        LayerCanvasTool::LassoFill => CommandId::LassoFill,
        LayerCanvasTool::EncloseFill { .. } => CommandId::EncloseFill,
        LayerCanvasTool::PaintUnfilled {..} => CommandId::PaintUnfilled,
        LayerCanvasTool::Move => CommandId::Move,
        LayerCanvasTool::EditPoints => CommandId::EditPoints,
        LayerCanvasTool::CorrectLine => CommandId::CorrectLine,
        LayerCanvasTool::Text => CommandId::Text,
        LayerCanvasTool::Balloon => CommandId::Balloon,
        _ => return None,
    })
}

impl CommandId {
    pub fn shortcut_id(self) -> String {
        format!("command.{self:?}")
    }
}
fn key(key: &str, command: bool, shift: bool) -> KeyChord {
    KeyChord {
        key: key.into(),
        command,
        shift,
        alt: false,
    }
}
pub(crate) fn defaults(id: &str) -> Vec<KeyChord> {
    // Primary+K is also usable in browsers, which reserve Primary+Shift+P.
    if id == "command.SearchCommands" { return vec![key("p", true, true), key("k", true, false)]; }
    if matches!(id, "command.ClearSelected" | "command.DeleteRuler") {
        return vec![key("delete", false, false), key("backspace", false, false)];
    }
    match id {
        "gallery.back" => return vec![KeyChord { key: "arrowup".into(), command: false, shift: false, alt: true }, key("arrowup", true, false)],
        "gallery.delete" => return vec![key("delete", false, false), key("backspace", false, false), key("backspace", true, false)],
        _ => {}
    }
    let chord = match id {
        "command.SoftProof" => KeyChord { key: "p".into(), command: true, shift: false, alt: true },
        "command.GamutWarning" => KeyChord { key: "y".into(), command: true, shift: true, alt: false },
        "tools.ink" => key("p", false, false),
        "tools.paint" => key("b", false, false),
        "tools.blend" => key("j", false, false),
        "tools.retouch" => key("s", false, false),
        "tools.previous" => key("/", false, false),
        "command.Eraser" => key("e", false, false),
        "command.Lasso" => key("m", false, false),
        "command.Move" => key("o", false, false),
        "command.EditPoints" => key("a", false, false),
        "command.Text" => key("t", false, false),
        "command.ScaleRotate" => key("t", true, false),
        "command.Crop" => key("c", false, false),
        "command.CropCycleOverlay" => key("o", false, false),
        "command.ApplyTransform" => key("enter", false, false),
        "command.CancelTransform" => key("escape", false, false),
        "command.Hand" => key("h", false, false),
        "command.Zoom" => key("z", false, false),
        "command.RotateView" => key("r", false, false),
        "command.ResetRotation" => key("5", false, false),
        "command.ResetView" => return vec![key("@", true, false), key("@", true, true)],
        "command.RotateLeft" => key("-", false, false),
        "command.RotateRight" => return vec![key("^", false, false), key("^", false, true)],
        "command.FlipHorizontal" => key("h", false, true),
        "command.Drawings" => key("a", true, true),
        "command.Gallery" => key("g", true, true),
        "command.NextDrawing" => return vec![key("tab", true, false), key("pagedown", true, false), KeyChord { key: "pagedown".into(), command: false, shift: false, alt: true }],
        "command.PreviousDrawing" => return vec![key("tab", true, true), key("pageup", true, false), KeyChord { key: "pageup".into(), command: false, shift: false, alt: true }],
        "command.Eyedropper" => key("i", false, false),
        "command.Gradient" => key("g", false, false),
        "command.Figure" => key("u", false, false),
        "command.Ruler" => key("u", false, true),
        "command.SnapRulers" => key(";", false, false),
        "command.AutoSelect" => key("w", false, false),
        "tools.fill" => key("f", false, false),
        "command.FitCanvas" => key("0", true, false),
        "command.ActualPixels" => {
            return vec![KeyChord { key: "0".into(), command: true, shift: false, alt: true }, key("1", true, false)];
        }
        "command.ZoomIn" => return vec![key(";", true, false), key("=", true, false), key("+", true, true), key("+", true, false)],
        "command.ZoomOut" => key("-", true, false),
        "command.ZenMode" => key("tab", false, false),
        // Browser-owned F11 is already excluded by KeyChord::available(Web).
        "command.Fullscreen" => key("f11", false, false),
        "command.EditBrush" => key("f5", false, false),
        "command.BrushLibrary" => key("f5", false, true),
        "command.Undo" => key("z", true, false),
        "command.Redo" => return vec![key("z", true, true), key("y", true, false)],
        "command.FillSelection" => key("backspace", false, true),
        "command.CopySelectionToLayer" => key("j", true, false),
        "command.CutSelectionToLayer" => key("j", true, true),
        "command.MergeDown" => key("e", true, false),
        "command.QuickMask" => key("q", false, false),
        "command.Reselect" => key("d", true, true),
        "color.swap" => key("x", false, false),
        "color.reset" => key("d", false, false),
        "command.SelectAll" => key("a", true, false),
        "command.Deselect" => key("d", true, false),
        "command.InvertSelection" => key("i", true, true),
        "command.UndoWorkspace" | "command.RedoWorkspace" => {
            return vec![KeyChord {
                key: "z".into(),
                command: true,
                alt: true,
                shift: id == "command.RedoWorkspace",
            }];
        }
        "command.Settings" => key(",", true, false),
        "command.KeyboardShortcuts" => key("?", true, true),
        "command.NewDocument" => key("n", true, false),
        "gallery.open" => key("arrowdown", true, false),
        "gallery.new_folder" => key("n", true, true),
        "gallery.rename" => key("f2", false, false),
        "gallery.select_all" => key("a", true, false),
        "command.AddLayer" => key("n", true, true),
        "command.NewVectorLayer" => KeyChord { key: "n".into(), command: true, shift: true, alt: true },
        "layer.group" => key("g", true, false),
        "layer.clip" => KeyChord { key: "g".into(), command: true, shift: false, alt: true },
        "layer.select_above" => KeyChord { key: "]".into(), command: false, shift: false, alt: true },
        "layer.select_below" => KeyChord { key: "[".into(), command: false, shift: false, alt: true },
        "command.MakeCompoundPath" => key("8", true, false),
        "command.BringForward" => key("]", true, false),
        "command.SendBackward" => key("[", true, false),
        "command.BringToFront" => return vec![key("]", true, true), key("}", true, true)],
        "command.SendToBack" => return vec![key("[", true, true), key("{", true, true)],
        "command.OpenDocument" => key("o", true, false),
        "command.ImportImage" => key("o", true, true),
        "command.Copy" => return vec![key("c", true, false), key("insert", true, false)],
        "command.Cut" => return vec![key("x", true, false), key("delete", false, true)],
        "command.CopyMerged" => key("c", true, true),
        "command.PasteImage" => return vec![key("v", true, false), key("insert", false, true)],
        "command.PasteAtView" => key("v", true, true),
        "command.PasteAtCursor" => KeyChord { key: "v".into(), command: true, shift: false, alt: true },
        "command.PasteInto" => KeyChord { key: "v".into(), command: true, shift: true, alt: true },
        "command.PasteAsNewImage" => KeyChord { key: "n".into(), command: true, shift: false, alt: true },
        "command.SaveDocument" => key("s", true, false),
        "command.SaveDocumentAs" => key("s", true, true),
        "command.ExportDocument" => key("e", true, true),
        "command.CloseDocument" => key("w", true, false),
        "command.CloseWindow" => return vec![key("w", true, true), key("q", true, false)],
        "canvas.pan" => return vec![key(" ", false, false), key(RIGHT_MOUSE_BUTTON, false, false)],
        "canvas.zoom" => key(" ", true, false),
        "canvas.rotate" => key(" ", false, true),
        "canvas.zoom_out" => return vec![KeyChord { key: " ".into(), command: false, shift: false, alt: true }, KeyChord { key: " ".into(), command: true, shift: false, alt: true }],
        "hold.eyedropper" | "hold.command.CloneSourceArm" => key("alt", false, false),
        BRUSH_SIZE_DRAG => KeyChord { key: "alt".into(), command: true, shift: false, alt: false },
        PICK_LAYER => KeyChord { key: "shift".into(), command: true, shift: false, alt: false },
        STRAIGHT_LINE => KeyChord { key: "shift".into(), command: false, shift: false, alt: false },
        "tool_setting.size.decrease" => key("[", false, false),
        "tool_setting.size.increase" => key("]", false, false),
        "tool_setting.hardness.decrease" => return vec![key("[", false, true), key("{", false, true)],
        "tool_setting.hardness.increase" => return vec![key("]", false, true), key("}", false, true)],
        _ => return Vec::new(),
    };
    vec![chord]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutSection { Tools, Painting, Edit, Select, Transform, Layer, View, Color, File, Gallery, Window, Help, BrushPresets, BrushSizes }
impl ShortcutSection {
 pub fn id(self) -> &'static str { match self { Self::Tools => "Tools", Self::Painting => "Painting", Self::Edit => "Edit", Self::Select => "Select", Self::Transform => "Transform", Self::Layer => "Layer", Self::View => "View", Self::Color => "Color", Self::File => "File", Self::Gallery => "Gallery", Self::Window => "Window", Self::Help => "Help", Self::BrushPresets => "Brush presets", Self::BrushSizes => "Brush sizes" } }
 pub fn localized_label(self, l: &Localizer) -> String { l.text(match self { Self::Tools => MessageId::SHORTCUT_TOOLS, Self::Painting => MessageId::SHORTCUT_PAINTING, Self::Edit => MessageId::SHORTCUT_EDIT, Self::Select => MessageId::SHORTCUT_SELECT, Self::Transform => MessageId::SHORTCUT_TRANSFORM, Self::Layer => MessageId::SHORTCUT_LAYER, Self::View => MessageId::SHORTCUT_VIEW, Self::Color => MessageId::SHORTCUT_COLOR, Self::File => MessageId::SHORTCUT_FILE, Self::Gallery => MessageId::COMMAND_GALLERY, Self::Window => MessageId::SHORTCUT_WINDOW, Self::Help => MessageId::SHORTCUT_HELP, Self::BrushPresets => MessageId::SHORTCUT_BRUSH_PRESETS, Self::BrushSizes => MessageId::SHORTCUT_BRUSH_SIZES }).to_string() }
}
pub const SHORTCUT_SECTIONS: [ShortcutSection; 14] = [
    ShortcutSection::Tools, ShortcutSection::Painting, ShortcutSection::Edit, ShortcutSection::Select, ShortcutSection::Transform, ShortcutSection::Layer, ShortcutSection::View, ShortcutSection::Color, ShortcutSection::File, ShortcutSection::Gallery, ShortcutSection::Window, ShortcutSection::Help,
    ShortcutSection::BrushPresets, ShortcutSection::BrushSizes,
];

pub(crate) fn command_section(command: CommandId) -> ShortcutSection {
    use CommandId as C;
    match command {
        C::Undo | C::Redo | C::UndoWorkspace | C::RedoWorkspace | C::Copy | C::Cut | C::CopyMerged | C::CopyPixels | C::PasteImage
        | C::PasteAsNewImage | C::PasteInPlace | C::PasteAtView | C::PasteAtCursor | C::PasteInto | C::ClearLayer | C::FillSelection | C::FlatAllAreas
        | C::ClearSelected | C::ClearOutside | C::CanvasSize | C::CropCanvasToSelection | C::ImageSize
        | C::RotateImageLeft | C::RotateImageRight | C::RotateImage180 | C::FlipImageHorizontal
        | C::FlipImageVertical | C::Trim | C::RevealAll
        | C::AlignLeft | C::AlignCenter | C::AlignRight | C::AlignTop | C::AlignMiddle | C::AlignBottom
        | C::SpaceEvenlyAcross | C::SpaceEvenlyDown | C::AlignToCanvas => ShortcutSection::Edit,
        C::CropRatioFree | C::CropRatioOriginal | C::CropRatioSquare | C::CropRatioFourFive | C::CropRatioTwoThree
        | C::CropRatioFiveSeven | C::CropRatioSixteenNine | C::CropSwapOrientation | C::CropOverlayThirds
        | C::CropOverlayGrid | C::CropOverlayDiagonal | C::CropOverlayGolden | C::CropCycleOverlay | C::CropStraighten
        | C::CropDeleteCroppedPixels | C::StraightenToGuide => ShortcutSection::Transform,
        C::WarpSplitVertical | C::WarpSplitHorizontal | C::WarpSplitCross | C::WarpSelectPoints | C::WarpResetGrid
        | C::TransformAgain | C::TransformSnapping | C::ApplyTransform | C::CancelTransform | C::PlacementOriginalSize | C::ResetTransform
        | C::TransformFlipHorizontal | C::TransformFlipVertical | C::TransformRotateLeft | C::TransformRotateRight
        | C::TransformFree | C::TransformUniform | C::TransformDistort | C::TransformPerspective | C::TransformNearest
        | C::TransformBilinear | C::TransformBicubic | C::TransformLanczos | C::CropFitContent | C::MoveLeaveCopy | C::ObjectAllLayers => ShortcutSection::Transform,
        C::FillConnected | C::FillEverywhere | C::SmoothRegionEdges | C::StopAtColors | C::CloseGapsAuto | C::CloseGapsOff | C::EdgesLineMiddle | C::EdgesExact | C::EdgesGrowShrink | C::ColorMixOklab | C::ColorMixLinear | C::ColorMixClassic | C::ColorMixPaint
        | C::TaperAuto | C::TaperOff | C::TaperFixed | C::TaperProportional
        | C::EraseTouchedPart | C::EraseWholePaths | C::EraseToIntersection | C::ScaleOutlineWidths
        | C::EditLastStroke => ShortcutSection::Painting,
        command if CommandId::TOOLS.contains(&command) => ShortcutSection::Tools,
        C::CloneSourceArm | C::CloneAligned | C::CloneFlipHorizontal | C::CloneFlipVertical | C::CloneResetOffset | C::FigureSquare => {
            ShortcutSection::Painting
        }
        C::TonalSelect | C::QuickMask | C::ReturnToArtwork | C::NewSelectionLayer | C::SaveSelectionLayer | C::Reselect
        | C::SelectionOutline | C::MaskOverlay | C::MaskOverlayProtected | C::ResetMaskColors | C::SwapMaskColors
        | C::FillSelectionMask | C::ClearSelectionMask | C::SelectionBrushPressure | C::SelectionSnap | C::SelectionNew | C::SelectionAdd
        | C::SelectionSubtract | C::SelectionIntersect | C::SelectionAntialias | C::SelectionConstrainAngles
        | C::SelectionFixedRatio | C::SelectionFixedSize | C::SelectionFromCenter | C::CompleteSelection
        | C::CancelSelection | C::FinishPath | C::CancelPath | C::SelectionVisible | C::SelectionEditing | C::SelectionReference | C::SelectAll
        | C::Deselect | C::InvertSelection | C::RemoveSelectionPoint | C::MaskSelection | C::LoadSelectionLayer
        | C::InvertSelectionLayer | C::GrowSelection | C::ShrinkSelection | C::FeatherSelection | C::BorderSelection
        | C::SmoothSelection | C::TransformSelectionOutline | C::RefineEdge | C::EdgeRefine | C::EdgeKeep | C::EdgeRemove
        | C::EdgeViewOriginal | C::EdgeViewOverlay | C::EdgeViewBelow | C::EdgeViewBlack | C::EdgeViewWhite | C::EdgeViewMask
        | C::EdgeRemoveFringe => ShortcutSection::Select,
        C::JoinPaths | C::ClosePath | C::SplitPath | C::ReversePath | C::MakeCompoundPath | C::ReleaseCompoundPath
        | C::GroupObjects | C::UngroupObjects
        | C::SimplifyPaths | C::BendText | C::DistortText | C::TextOnPath | C::FlipTextSide | C::ConvertToPointText | C::ConvertToTextBox | C::ConvertToPaths | C::DuplicateVectorPaths | C::SmoothPoints | C::CornerPoints | C::AdjustLetters
        | C::AddLayer | C::NewVectorLayer | C::NewText | C::DeleteLayer | C::RaiseLayer | C::LowerLayer | C::BringToFront | C::BringForward | C::SendBackward | C::SendToBack | C::RasterizeSource | C::RasterizeLayer | C::ConvertToObject | C::RepairSourceProfile
        | C::UseReferenceBelow | C::CopySelectionToLayer | C::CutSelectionToLayer | C::DiscardPaintEdits | C::InvertLayerMask
        | C::LayerMaskEnabled | C::ApplyLayerMask | C::EditLayerMask | C::EditLayerContent | C::MergeDown | C::MergeGroup
        | C::MergeVisible | C::FlattenImage | C::StampVisible | C::NewDodgeBurnLayer | C::FrequencySeparation => ShortcutSection::Layer,
        C::FitWidth | C::FillView | C::ZoomSelection | C::ResetRotation | C::KeepCanvasUpright | C::ResetView | C::PreviousView | C::SaveView | C::RestoreView | C::FitCanvas | C::ActualPixels | C::ZoomIn | C::ZoomOut | C::RotateLeft | C::RotateRight | C::FlipHorizontal | C::FlipVertical
        | C::ZenMode | C::OneFingerDrag | C::Fullscreen | C::ShowRulers | C::SnapRulers | C::PauseRuler | C::CenterRuler | C::NewSymmetryRuler | C::NewPerspectiveRuler | C::DeleteRuler | C::ShowCanvasActionBar | C::ShowToolSettingsBar
        | C::ToggleTheme => ShortcutSection::View,
        C::SdrRendition | C::PreviewSdr | C::SoftProofSetup | C::SoftProof | C::GamutWarning | C::Histogram
        | C::AssignProfile | C::ConvertColorSpace | C::ChangeBitDepth | C::BlendPerceptual | C::BlendLinear => ShortcutSection::Color,
        C::NewDocument | C::OpenDocument | C::SaveDocument | C::SaveDocumentAs | C::ExportDocument | C::ExportAgain | C::CloseDocument
        | C::ImportImage | C::DocumentProperties | C::ImportReport | C::NewWindow | C::CloseWindow | C::NextDrawing | C::PreviousDrawing | C::Drawings | C::Gallery => ShortcutSection::File,
        C::About | C::Website | C::SourceCode => ShortcutSection::Help,
        _ => ShortcutSection::Window,
    }
}

/// Where a command's keys apply; a more specific scope wins where it is enabled.
fn command_scope(command: CommandId) -> BindingScope {
    match command {
        CommandId::DeleteRuler => BindingScope::Tools {
            categories: vec![ToolCategory::ShapesRulers, ToolCategory::MoveTransform],
        },
        CommandId::CropCycleOverlay => BindingScope::Tools { categories: vec![ToolCategory::MoveTransform] },
        CommandId::CloneSourceArm => BindingScope::Tools { categories: vec![ToolCategory::Retouching] },
        _ => BindingScope::Application,
    }
}

pub fn shortcut_definitions(platform: Platform) -> impl Iterator<Item = &'static ShortcutDefinition> {
    definitions(platform).iter().map(|(definition, _)| definition)
}
pub(crate) fn definitions(platform: Platform) -> &'static [(ShortcutDefinition, ShortcutSection)] {
    static TABLES: [std::sync::OnceLock<Vec<(ShortcutDefinition, ShortcutSection)>>; Platform::ALL.len()] =
        [const { std::sync::OnceLock::new() }; Platform::ALL.len()];
    TABLES[platform as usize].get_or_init(|| build_definitions(platform))
}
const STEP_SETTINGS: [(&str, f32, MessageId, MessageId); 4] = [
    ("size", 1., MessageId::SHORTCUT_DECREASE_BRUSH_SIZE, MessageId::SHORTCUT_INCREASE_BRUSH_SIZE),
    ("opacity", 10., MessageId::SHORTCUT_DECREASE_BRUSH_OPACITY, MessageId::SHORTCUT_INCREASE_BRUSH_OPACITY),
    ("strength", 10., MessageId::SHORTCUT_DECREASE_BRUSH_STRENGTH, MessageId::SHORTCUT_INCREASE_BRUSH_STRENGTH),
    ("hardness", 10., MessageId::SHORTCUT_DECREASE_BRUSH_HARDNESS, MessageId::SHORTCUT_INCREASE_BRUSH_HARDNESS),
];

fn build_definitions(platform: Platform) -> Vec<(ShortcutDefinition, ShortcutSection)> {
    let mut rows: Vec<_> = CommandId::ALL
        .into_iter()
        .filter(|c| c.available_on(platform))
        .map(|command| {
            (
                ShortcutDefinition {
                    id: command.shortcut_id(),
                    label: ShortcutLabel::Command(command),
                    action: ShortcutAction::Action {
                        action: Box::new(UiAction::Invoke { command }),
                    },
                    repeat: matches!(command, CommandId::Undo | CommandId::Redo),
                    scope: command_scope(command),
                    target: None,
                },
                command_section(command),
            )
        })
        .collect();
    rows.extend(ToolFamily::ALL.into_iter().map(|family| {
        (
            ShortcutDefinition {
                id: family.shortcut_id().into(),
                label: ShortcutLabel::Family(family),
                action: ShortcutAction::Action {
                    action: Box::new(UiAction::CycleTool { family }),
                },
                repeat: false,
                scope: BindingScope::Application,
                target: None,
            },
            ShortcutSection::Tools,
        )
    }));
    rows.push((
        ShortcutDefinition {
            id: "tools.previous".into(),
            label: ShortcutLabel::Message(MessageId::SHORTCUT_PREVIOUS_TOOL),
            action: ShortcutAction::Action {
                action: Box::new(UiAction::PreviousTool),
            },
            repeat: false,
            scope: BindingScope::Canvas,
            target: None,
        },
        ShortcutSection::Tools,
    ));
    for (setting, step, decrease, increase) in STEP_SETTINGS {
        for (direction, steps, label) in [("decrease", -step, decrease), ("increase", step, increase)] {
            rows.push((
                ShortcutDefinition {
                    id: format!("tool_setting.{setting}.{direction}"),
                    label: ShortcutLabel::Message(label),
                    action: ShortcutAction::Action {
                        action: Box::new(UiAction::StepToolSetting { id: setting.into(), steps }),
                    },
                    repeat: true,
                    scope: BindingScope::Canvas,
                    target: None,
                },
                ShortcutSection::Painting,
            ));
        }
    }
    rows.extend((1..=10u8).map(|tenth| {
        let percent = tenth * 10;
        (
            ShortcutDefinition {
                id: format!("opacity.{percent}"),
                label: ShortcutLabel::Opacity(percent),
                action: ShortcutAction::Action {
                    action: Box::new(UiAction::SetToolSetting { id: "opacity".into(), value: f32::from(percent) / 100. }),
                },
                repeat: false,
                scope: BindingScope::Canvas,
                target: None,
            },
            ShortcutSection::Painting,
        )
    }));
    for (id, label, action, group) in [
        ("color.swap", MessageId::SHORTCUT_SWAP_COLORS, UiAction::Color { action: ColorAction::Swap }, ShortcutSection::Painting),
        ("color.reset", MessageId::SHORTCUT_RESET_COLORS, UiAction::Color { action: ColorAction::Reset }, ShortcutSection::Painting),
        ("color.transparent", MessageId::SHORTCUT_PAINT_WITH_TRANSPARENCY, UiAction::Color { action: ColorAction::ToggleTransparent }, ShortcutSection::Painting),
        ("layer.duplicate", MessageId::SHORTCUT_DUPLICATE_LAYER, UiAction::Layer { action: LayerAction::DuplicateSelected }, ShortcutSection::Layer),
        ("layer.group", MessageId::SHORTCUT_GROUP_LAYERS, UiAction::Layer { action: LayerAction::GroupSelected }, ShortcutSection::Layer),
        ("layer.alpha_lock", MessageId::RESOURCES_LAYER_MENU_ALPHA_LOCK, UiAction::Layer { action: LayerAction::ToggleActiveAlphaLock }, ShortcutSection::Layer),
        ("layer.position_lock", MessageId::RESOURCES_LAYER_MENU_LOCK_POSITION, UiAction::Layer { action: LayerAction::ToggleActivePositionLock }, ShortcutSection::Layer),
        ("layer.pixels_lock", MessageId::RESOURCES_LAYER_MENU_LOCK_PIXELS, UiAction::Layer { action: LayerAction::ToggleActivePixelsLock }, ShortcutSection::Layer),
        ("layer.clip", MessageId::RESOURCES_LAYER_MENU_CLIP_TO_LAYER_BELOW, UiAction::Layer { action: LayerAction::ToggleActiveClip }, ShortcutSection::Layer),
        ("layer.select_above", MessageId::SHORTCUT_SELECT_LAYER_ABOVE, UiAction::Layer { action: LayerAction::SelectAdjacent { above: true } }, ShortcutSection::Layer),
        ("layer.select_below", MessageId::SHORTCUT_SELECT_LAYER_BELOW, UiAction::Layer { action: LayerAction::SelectAdjacent { above: false } }, ShortcutSection::Layer),
    ] {
        rows.push((
            ShortcutDefinition {
                id: id.into(),
                label: ShortcutLabel::Message(label),
                action: ShortcutAction::Action { action: Box::new(action) },
                repeat: false,
                scope: BindingScope::Application,
                target: None,
            },
            group,
        ));
    }
    rows.extend(brush_catalog().map(|brush| {
        (
            ShortcutDefinition {
                id: format!("brush.{}", brush.id),
                label: ShortcutLabel::Brush(brush.id),
                action: ShortcutAction::Action {
                    action: Box::new(UiAction::SelectBrush { id: brush.id }),
                },
                repeat: false,
                scope: BindingScope::Application,
                target: None,
            },
            ShortcutSection::BrushPresets,
        )
    }));
    rows.extend(BRUSH_SIZES.iter().map(|&value| {
        (
            ShortcutDefinition {
                id: format!("size.{value}"),
                label: ShortcutLabel::Size(value),
                action: ShortcutAction::Action {
                    action: Box::new(UiAction::SetBrushSize { value }),
                },
                repeat: false,
                scope: BindingScope::Application,
                target: None,
            },
            ShortcutSection::BrushSizes,
        )
    }));
    let held: Vec<_> = rows.iter().filter_map(|(definition, section)| held(definition, section)).collect();
    rows.extend(held);
    rows.extend(BRUSH_SIZE_DRAGS.iter().map(|drag| (drag.id, ShortcutLabel::Message(drag.label), drag.mode, ShortcutSection::Painting)).chain([
        (PICK_LAYER, MessageId::SHORTCUT_SELECT_LAYER, crate::NavigationMode::PickLayer, ShortcutSection::Layer),
        (STRAIGHT_LINE, MessageId::SHORTCUT_STRAIGHT_LINE, crate::NavigationMode::StraightLine, ShortcutSection::Painting),
    ].map(|(id, label, mode, section)| (id, ShortcutLabel::Held(Box::new(ShortcutLabel::Message(label))), mode, section))).map(|(id, label, mode, section)| (
        ShortcutDefinition {
            id: id.into(),
            label,
            action: ShortcutAction::Navigate { mode },
            repeat: false,
            scope: BindingScope::Canvas,
            target: Some(id.into()),
        },
        section,
    )));
    rows.extend(GalleryKey::ALL.map(|key| {
        (
            ShortcutDefinition { id: key.id().into(), label: key.label(), action: ShortcutAction::Gallery { key }, repeat: false, scope: BindingScope::Gallery, target: None },
            ShortcutSection::Gallery,
        )
    }));
    rows
}
fn held(target: &ShortcutDefinition, section: &ShortcutSection) -> Option<(ShortcutDefinition, ShortcutSection)> {
    use ToolCategory as C;
    let id = hold_id(&target.id)?;
    let ShortcutAction::Action { action } = &target.action else {
        return None;
    };
    let (label, action, scope) = match id.as_str() {
        "canvas.pan" => (ShortcutLabel::Held(Box::new(ShortcutLabel::Message(MessageId::SHORTCUT_PAN))), ShortcutAction::Navigate { mode: crate::NavigationMode::Pan }, BindingScope::Canvas),
        "canvas.zoom" | "canvas.zoom_out" | "canvas.rotate" => (
            ShortcutLabel::Held(Box::new(target.label.clone())),
            ShortcutAction::Navigate { mode: match id.as_str() {
                "canvas.zoom" => crate::NavigationMode::Zoom,
                "canvas.zoom_out" => crate::NavigationMode::ZoomOut,
                _ => crate::NavigationMode::Rotate,
            } },
            BindingScope::Canvas,
        ),
        "hold.eyedropper" => (
            ShortcutLabel::Held(Box::new(ShortcutLabel::Message(MessageId::SHORTCUT_SAMPLE_COLOR))),
            ShortcutAction::Hold { action: action.clone() },
            BindingScope::Tools { categories: vec![C::Drawing, C::Blending, C::FillGradient] },
        ),
        "hold.eraser" => (
            ShortcutLabel::Held(Box::new(ShortcutLabel::Message(MessageId::SHORTCUT_ERASE))),
            ShortcutAction::Hold { action: action.clone() },
            BindingScope::Tools { categories: vec![C::Drawing, C::Blending] },
        ),
        "hold.move" => (ShortcutLabel::Held(Box::new(ShortcutLabel::Message(MessageId::SHORTCUT_MOVE))), ShortcutAction::Hold { action: action.clone() }, BindingScope::Canvas),
        "hold.command.CloneSourceArm" => (
            ShortcutLabel::Held(Box::new(ShortcutLabel::Message(MessageId::SHORTCUT_SET_SOURCE))),
            ShortcutAction::Momentary { action: action.clone() },
            command_scope(CommandId::CloneSourceArm),
        ),
        _ => {
            let momentary = match **action {
                UiAction::Color { action: ColorAction::ToggleTransparent } => {
                    Some(UiAction::Color { action: ColorAction::Select { slot: crate::ColorSlot::Transparent } })
                }
                UiAction::Invoke { command } if MOMENTARY_COMMANDS.contains(&command) => Some(UiAction::Invoke { command }),
                _ => None,
            };
            (
                ShortcutLabel::Held(Box::new(target.label.clone())),
                match momentary {
                    Some(action) => ShortcutAction::Momentary { action: Box::new(action) },
                    None => ShortcutAction::Hold { action: action.clone() },
                },
                if target.id == "command.ZenMode" { BindingScope::Application } else { BindingScope::Canvas },
            )
        }
    };
    Some((ShortcutDefinition { id, label, action, repeat: false, scope, target: Some(target.id.clone()) }, *section))
}
impl GestureTrigger { pub fn localized_label(&self, l: &Localizer) -> String { l.text(self.label).to_string() } }
impl Settings {
    /// Resolve action identity, not translated labels or widget names.
    pub fn action_shortcut(&self, action: &UiAction, platform: Platform) -> String { self.action_shortcut_localized(action, platform, &Localizer::shared(UiLanguage::English)) }
    pub fn action_shortcut_localized(&self, action: &UiAction, platform: Platform, l: &Localizer) -> String {
        self.action_keys(action, platform)
            .iter()
            .map(|key| key.localized_label(platform, l))
            .collect::<Vec<_>>()
            .join(" / ")
    }
    /// Native menu equivalents use typed chords, never parsed display labels.
    pub fn action_keys(&self, action: &UiAction, platform: Platform) -> Vec<KeyChord> {
        fn canonical(action: &UiAction) -> UiAction {
            let action = action.unscoped();
            action_command(action)
                .or_else(|| tool_command(action))
                .or_else(|| match action { UiAction::ChooseToolVariant { variant, .. } => Some(variant.command()), _ => None })
                .map_or_else(|| action.clone(), |command| UiAction::Invoke { command })
        }
        let action = canonical(action);
        if let UiAction::QuickMenu { action: QuickMenuAction::Toggle { menu, .. } | QuickMenuAction::Open { menu, .. } } = &action {
            let mut keys = self.quick_menu_keys(*menu, platform, &Localizer::shared(UiLanguage::English));
            keys.retain(|key| key.available(platform));
            return keys;
        }
        let builtin = match &action {
            UiAction::Invoke { command } => Some(command.shortcut_id()),
            UiAction::SelectBrush { id } => Some(format!("brush.{id}")),
            UiAction::SetBrushSize { value } => Some(format!("size.{value}")),
            UiAction::PreviousTool => Some("tools.previous".into()),
            UiAction::Color { action: ColorAction::Swap } => Some("color.swap".into()),
            UiAction::Color { action: ColorAction::Reset } => Some("color.reset".into()),
            UiAction::Color { action: ColorAction::ToggleTransparent } => Some("color.transparent".into()),
            UiAction::Layer { action: LayerAction::DuplicateSelected } => Some("layer.duplicate".into()),
            UiAction::Layer { action: LayerAction::GroupSelected } => Some("layer.group".into()),
            UiAction::Layer { action: LayerAction::ToggleActiveAlphaLock } => Some("layer.alpha_lock".into()),
            UiAction::Layer { action: LayerAction::ToggleActivePositionLock | LayerAction::PositionLock { .. } } => Some("layer.position_lock".into()),
            UiAction::Layer { action: LayerAction::ToggleActivePixelsLock | LayerAction::PixelsLock { .. } } => Some("layer.pixels_lock".into()),
            UiAction::Layer { action: LayerAction::ToggleActiveClip } => Some("layer.clip".into()),
            UiAction::Layer { action: LayerAction::SelectAdjacent { above } } => {
                Some(if *above { "layer.select_above" } else { "layer.select_below" }.into())
            }
            UiAction::StepToolSetting { id, steps }
                if STEP_SETTINGS.iter().any(|(setting, step, ..)| *setting == id && steps.abs() == *step) =>
            {
                Some(format!("tool_setting.{id}.{}", if *steps < 0. { "decrease" } else { "increase" }))
            }
            _ => None,
        };
        let mut keys = if let Some(id) = builtin {
            if let UiAction::Invoke { command } = action {
                self.command_keys(command)
            } else {
                self.keys(&id)
            }
        } else {
            Vec::new()
        };
        keys.retain(|key| key.available(platform));
        keys
    }

    #[cfg(test)]
    fn action_tooltip_english(&self, label: &str, action: &UiAction, platform: Platform) -> String { self.action_tooltip_localized(label, action, platform, &Localizer::shared(UiLanguage::English)) }
    pub fn action_tooltip_localized(&self, label: &str, action: &UiAction, platform: Platform, l: &Localizer) -> String {
        let shortcut = self.action_shortcut_localized(action, platform, l);
        if shortcut.is_empty() {
            label.into()
        } else {
            shortcut_tooltip(l, label.into(), shortcut)
        }
    }
    pub(crate) fn keymap_preset(&self) -> Option<&'static crate::keymaps::ParsedPreset> {
        self.keymap.as_ref().and_then(|keymap| crate::keymaps::preset(&keymap.id))
    }
    pub(crate) fn base_keys(&self, id: &str) -> Vec<KeyChord> {
        let preset = self.keymap_preset();
        if let Some(keys) = preset.and_then(|p| p.keys_for(id)) {
            return keys.to_vec();
        }
        defaults(id)
            .into_iter()
            .filter(|key| !preset.is_some_and(|p| p.binds(key)))
            .collect()
    }
    pub fn gallery_key(&self, chord: &KeyChord, platform: Platform) -> Option<GalleryKey> {
        if !chord.available(platform) {
            return None;
        }
        GalleryKey::ALL.into_iter().find(|key| self.keys(key.id()).contains(chord))
    }
    pub(crate) fn keys(&self, id: &str) -> Vec<KeyChord> {
        if let Some(keys) = self.shortcuts.get(id) {
            return keys.clone();
        }
        // An upgrade may add defaults on keys the artist already assigned.
        // Explicit saved bindings win; two explicit bindings still conflict.
        let scope = self.scope_of(id);
        self.base_keys(id)
            .into_iter()
            .filter(|key| {
                !self.shortcuts.iter().any(|(other, keys)| keys.contains(key) && self.scope_of(other).overlaps(&scope))
            })
            .collect()
    }
    pub(crate) fn scope_of(&self, id: &str) -> BindingScope {
        static DEFAULTS: std::sync::LazyLock<std::collections::HashMap<String, BindingScope>> = std::sync::LazyLock::new(|| {
            Platform::ALL
                .into_iter()
                .flat_map(definitions)
                .map(|(definition, _)| (definition.id.clone(), definition.scope.clone()))
                .collect()
        });
        DEFAULTS.get(id).cloned().unwrap_or_default()
    }
    pub fn command_keys(&self, command: CommandId) -> Vec<KeyChord> {
        let mut keys = self.keys(&command.shortcut_id());
        if let Some(family) = ToolFamily::for_command(command) {
            for key in self.keys(family.shortcut_id()) {
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
        keys
    }
    pub(crate) fn shortcut_label_localized(&self, id: &str, platform: Platform, l: &Localizer) -> String {
        self.keys(id)
            .iter()
            .filter(|c| c.available(platform))
            .map(|c| c.localized_label(platform, l))
            .collect::<Vec<_>>()
            .join(" / ")
    }
    pub(crate) fn shortcut_modified(&self, id: &str) -> bool {
        let keys = self.keys(id);
        let defaults = self.base_keys(id);
        keys.len() != defaults.len() || keys.iter().any(|key| !defaults.contains(key))
    }
    pub fn shortcut_match(
        &self,
        chord: &KeyChord,
        platform: Platform,
        canvas: Option<ToolCategory>,
    ) -> Option<ShortcutDefinition> {
        self.shortcut_matches(chord, platform, canvas).into_iter().next()
    }
    /// Every binding of `chord` that applies here, most specific scope first.
    /// Dispatch runs the first one that is enabled.
    pub(crate) fn shortcut_matches(
        &self,
        chord: &KeyChord,
        platform: Platform,
        canvas: Option<ToolCategory>,
    ) -> Vec<ShortcutDefinition> {
        if !chord.available(platform) {
            return Vec::new();
        }
        let mut matches: Vec<_> = definitions(platform)
            .iter()
            .map(|(definition, _)| definition)
            .filter(|definition| definition.target.is_none())
            .filter(|definition| definition.scope.applies(canvas) && self.keys(&definition.id).contains(chord))
            .cloned()
            .collect();
        if canvas.is_some() {
            let english = Localizer::shared(UiLanguage::English);
            let menus = self.effective_quick_menus(&english);
            if let Some(menu) = menus
                .iter()
                .find(|m| self.quick_menu_openers(m, platform).contains(&QuickMenuOpener::Key { chord: chord.clone() }))
            {
                matches.push(self.quick_menu_definition(menu, &english));
            }
        }
        matches.reverse();
        matches.sort_by_key(|definition| std::cmp::Reverse(definition.scope.specificity()));
        matches
    }
    pub(crate) fn shortcut_scope_localized(&self, id: &str, platform: Platform, l: &Localizer) -> (String, Vec<String>) {
        let all = self.shortcut_definitions(platform, l);
        let Some((definition, _)) = all.iter().find(|(d, _)| d.id == id) else { return (String::new(), Vec::new()); };
        let describe = |scope: &BindingScope| match scope {
            BindingScope::Application => l.text(MessageId::SHORTCUT_EVERYWHERE).to_string(),
            BindingScope::Canvas => l.text(MessageId::SHORTCUT_ON_CANVAS).to_string(),
            BindingScope::Gallery => l.text(MessageId::SHORTCUT_IN_GALLERY).to_string(),
            BindingScope::Tools { categories } => shortcut_with_tools(l, categories.iter().map(|c| c.localized_label(l).to_string()).collect::<Vec<_>>().join(", ")),
        };
        let keys_of = |action_id: &str| match crate::parse_quick_menu_action_id(action_id) {
            Some(menu_id) => self.quick_menu_keys(menu_id, platform, l),
            None => self.keys(action_id),
        };
        let mut overlaps = Vec::new();
        for chord in keys_of(id) {
            for (other, _) in &all {
                if other.id != definition.id && other.scope.overlaps(&definition.scope)
                    && other.scope.specificity() != definition.scope.specificity() && keys_of(&other.id).contains(&chord) {
                    overlaps.push(shortcut_scope_overlap(l, chord.localized_label(platform, l), other.label.resolve(l), &other.scope, other.scope.specificity() > definition.scope.specificity()));
                }
            }
        }
        (describe(&definition.scope), overlaps)
    }
    pub(crate) fn held_shortcut(&self, id: &str, platform: Platform) -> bool {
        definitions(platform).iter().any(|(definition, _)| definition.id == id && definition.action.held())
    }
    /// Every other action this chord would also trigger in a shared context.
    pub(crate) fn conflicts(&self, id: &str, chord: &KeyChord, platform: Platform) -> Vec<ShortcutDefinition> {
        self.conflicts_localized(id, chord, platform, &Localizer::shared(UiLanguage::English))
    }
    pub(crate) fn conflicts_localized(&self, id: &str, chord: &KeyChord, platform: Platform, l: &Localizer) -> Vec<ShortcutDefinition> {
        let all = definitions(platform);
        let is_quick_menu = crate::parse_quick_menu_action_id(id).is_some();
        let scope = if is_quick_menu {
            BindingScope::Canvas
        } else {
            all.iter().find(|(d, _)| d.id == id).map(|(d, _)| d.scope.clone()).unwrap_or_default()
        };
        let mut conflicts: Vec<_> = all
            .iter()
            .map(|(definition, _)| definition)
            .filter(|definition| {
                definition.target.is_none()
                    && definition.id != id
                    && definition.scope.overlaps(&scope)
                    && self.keys(&definition.id).contains(chord)
            })
            .cloned()
            .collect();
        if scope.overlaps(&BindingScope::Canvas) {
            let needle = QuickMenuOpener::Key { chord: chord.clone() };
            for menu in self.effective_quick_menus(l).iter() {
                let menu_action = crate::quick_menu_action_id(menu.id);
                if menu_action != id && self.quick_menu_openers(menu, platform).contains(&needle) {
                    conflicts.push(self.quick_menu_definition(menu, l));
                }
            }
        }
        let press = is_quick_menu || all.iter().any(|(d, _)| d.id == id && d.target.is_none());
        if press && self.hold_keys(platform).iter().any(|h| h.key == *chord && !h.actions.is_empty()) {
            conflicts.push(ShortcutDefinition {
                id: format!("{MODIFIER_PREFIX}{}", chord.label(platform)),
                label: ShortcutLabel::Modifier(chord.clone(), platform),
                action: ShortcutAction::Navigate { mode: crate::NavigationMode::Pan },
                repeat: false,
                scope: BindingScope::Canvas,
                target: None,
            });
        }
        conflicts
    }
    /// Modifier keys, from the artist's table or derived from the keymap.
    pub(crate) fn hold_keys(&self, platform: Platform) -> Vec<HoldKey> {
        self.hold_keys.clone().unwrap_or_else(|| self.default_hold_keys(platform))
    }
    pub(crate) fn default_hold_keys(&self, platform: Platform) -> Vec<HoldKey> {
        let mut table: Vec<HoldKey> = Vec::new();
        for (definition, _) in definitions(platform) {
            let Some(target) = &definition.target else {
                continue;
            };
            for key in self.keys(&definition.id).into_iter().filter(KeyChord::holdable) {
                let (categories, replaces) = hold_key_contexts(definition, &key);
                let index = table.iter().position(|h| h.key == key).unwrap_or_else(|| {
                    table.push(HoldKey { key, actions: Default::default() });
                    table.len() - 1
                });
                for category in categories {
                    if replaces.is_some_and(|old| table[index].actions.get(category).is_some_and(|a| a == old)) {
                        table[index].actions.insert(*category, target.clone());
                    } else {
                        table[index].actions.entry(*category).or_insert_with(|| target.clone());
                    }
                }
            }
        }
        table
    }
    pub(crate) fn conflict_localized(&self, id: &str, chord: &KeyChord, platform: Platform, l: &Localizer) -> Option<ShortcutDefinition> {
        self.conflicts_localized(id, chord, platform, l).into_iter().next()
    }
    fn ambiguous(&self, id: &str, chord: &KeyChord, platform: Platform) -> bool {
        let scope = definitions(platform).iter().find(|(d, _)| d.id == id).map(|(d, _)| &d.scope);
        self.conflicts(id, chord, platform).iter().any(|other| {
            !other.id.starts_with(MODIFIER_PREFIX)
                && !other.id.starts_with(crate::QUICK_MENU_ACTION_PREFIX)
                && scope.is_some_and(|s| s.specificity() == other.scope.specificity())
        })
    }
    pub(crate) fn gesture_default(&self, trigger: &str) -> &'static str {
        self.keymap_preset()
            .and_then(|p| p.preset.gestures.iter().find(|(t, _)| *t == trigger))
            .map(|(_, id)| *id)
            .or_else(|| GESTURE_TRIGGERS.iter().find(|t| t.id == trigger).map(|t| t.default))
            .unwrap_or("")
    }
    pub(crate) fn gesture_binding(&self, trigger: &str) -> &str {
        self.gestures.get(trigger).map_or_else(|| self.gesture_default(trigger), String::as_str)
    }
    /// What a pen button does with each kind of tool, by press action id.
    pub(crate) fn pen_actions(&self, trigger: &str) -> std::collections::BTreeMap<ToolCategory, String> {
        if let Some(actions) = self.pen_buttons.get(trigger) {
            return actions.clone();
        }
        let bound = self.gesture_binding(trigger);
        let target = hold_target(bound).unwrap_or_else(|| bound.to_string());
        if target.is_empty() {
            return Default::default();
        }
        crate::shortcut_page::CONTEXTS.into_iter().map(|c| (c, target.clone())).collect()
    }
    fn validate_gestures(&self, l: &Localizer) -> Result<(), String> {
        if self.keymap.as_ref().is_some_and(|k| crate::keymaps::preset(&k.id).is_none()) {
            return Err(l.text(MessageId::SHORTCUT_UNKNOWN_KEYMAP).to_string());
        }
        let all = definitions(Platform::Gtk);
        for (trigger, id) in &self.gestures {
            let trigger = GESTURE_TRIGGERS
                .iter()
                .find(|t| t.id == trigger)
                .ok_or_else(|| l.text(MessageId::SHORTCUT_UNKNOWN_GESTURE_OR_PEN_BUTTON).to_string())?;
            if id.is_empty() {
                continue;
            }
            let definition = all
                .iter()
                .find(|(d, _)| d.id == *id)
                .ok_or_else(|| l.text(MessageId::SHORTCUT_UNKNOWN_GESTURE_ACTION).to_string())?;
            if definition.0.action.held() && !trigger.held {
                return Err(shortcut_cannot_hold(l, trigger.localized_label(l)));
            }
        }
        for (trigger, actions) in &self.pen_buttons {
            if !GESTURE_TRIGGERS.iter().any(|t| t.id == trigger && t.held) {
                return Err(l.text(MessageId::SHORTCUT_UNKNOWN_PEN_BUTTON).to_string());
            }
            if actions.values().any(|id| !all.iter().any(|(d, _)| d.id == *id && d.assignable())) {
                return Err(l.text(MessageId::SHORTCUT_UNKNOWN_PEN_BUTTON_ACTION).to_string());
            }
        }
        Ok(())
    }
    pub(crate) fn validate_shortcuts(&self) -> Result<(), String> { self.validate_shortcuts_localized(&Localizer::shared(UiLanguage::English)) }
    pub(crate) fn validate_shortcuts_localized(&self, l: &Localizer) -> Result<(), String> {
        self.validate_gestures(l)?;
        let all = definitions(Platform::Gtk);
        for (index, hold) in self.hold_keys.iter().flatten().enumerate() {
            if !hold.key.holdable() {
                return Err(l.text(MessageId::SHORTCUT_MODIFIER_UNSUPPORTED).to_string());
            }
            if self.hold_keys.iter().flatten().take(index).any(|other| other.key == hold.key) {
                return Err(l.text(MessageId::SHORTCUT_MODIFIER_DUPLICATE).to_string());
            }
            if hold.actions.values().any(|target| hold_id(target).is_none()) {
                return Err(l.text(MessageId::SHORTCUT_HELD_ACTION_INVALID).to_string());
            }
        }
        for (id, keys) in &self.shortcuts {
            if !all.iter().any(|(a, _)| a.id == *id) || keys.len() > MAX_SHORTCUTS {
                return Err(l.text(MessageId::SHORTCUT_BINDING_INVALID).to_string());
            }
            let held = all.iter().any(|(a, _)| a.id == *id && a.action.held());
            for (index, chord) in keys.iter().enumerate() {
                chord.validate_for_localized(held, l)?;
                if keys[..index].contains(chord) {
                    return Err(l.text(MessageId::SHORTCUT_ALTERNATIVE_DUPLICATE).to_string());
                }
                if self.ambiguous(id, chord, Platform::Gtk) {
                    return Err(l.text(MessageId::SHORTCUT_BINDING_CONFLICT).to_string());
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn shortcut_cannot_hold(l: &Localizer, trigger: String) -> String { shortcut_format(l, MessageId::SHORTCUT_CANNOT_HOLD, &[("trigger", trigger)]) }

pub(crate) fn shortcut_with_tools(l: &Localizer, tools: String) -> String { shortcut_format(l, MessageId::SHORTCUT_WITH_TOOLS, &[("tools", tools)]) }

pub(crate) fn shortcut_tooltip(l: &Localizer, label: String, shortcut: String) -> String { shortcut_format(l, MessageId::SHORTCUT_TOOLTIP, &[("label", label), ("shortcut", shortcut)]) }

pub(crate) fn shortcut_modifier_key(l: &Localizer, key: String) -> String { shortcut_format(l, MessageId::SHORTCUT_MODIFIER_KEY, &[("key", key)]) }

pub(crate) fn shortcut_while_held(l: &Localizer, action: String) -> String { shortcut_format(l, MessageId::SHORTCUT_WHILE_HELD, &[("action", action)]) }

pub(crate) fn shortcut_brush_size(l: &Localizer, value: String) -> String { shortcut_format(l, MessageId::SHORTCUT_BRUSH_SIZE, &[("value", value)]) }

pub(crate) fn shortcut_brush_opacity(l: &Localizer, value: String) -> String { shortcut_format(l, MessageId::SHORTCUT_BRUSH_OPACITY, &[("value", value)]) }

pub(crate) fn shortcut_gamepad_button(l: &Localizer, button: String) -> String { shortcut_format(l, MessageId::SHORTCUT_GAMEPAD_BUTTON, &[("button", button)]) }

pub(crate) fn shortcut_pad_button(l: &Localizer, button: String) -> String { shortcut_format(l, MessageId::SHORTCUT_PAD_BUTTON, &[("button", button)]) }

pub(crate) fn shortcut_context_choice(l: &Localizer, tools: String) -> String { shortcut_format(l, MessageId::SHORTCUT_CONTEXT_CHOICE, &[("tools", tools)]) }

pub(crate) fn shortcut_hold_help(l: &Localizer, key: String) -> String { shortcut_format(l, MessageId::SHORTCUT_HOLD_HELP, &[("key", key)]) }

pub(crate) fn shortcut_key_context(l: &Localizer, key: String, tools: String) -> String { shortcut_format(l, MessageId::SHORTCUT_KEY_CONTEXT, &[("key", key), ("tools", tools)]) }

pub(crate) fn shortcut_brush_detail(l: &Localizer, tool: String) -> String { shortcut_format(l, MessageId::SHORTCUT_BRUSH_DETAIL, &[("tool", tool)]) }

pub(crate) fn shortcut_context_empty(l: &Localizer, tools: String) -> String { shortcut_format(l, MessageId::SHORTCUT_CONTEXT_EMPTY, &[("tools", tools)]) }

pub(crate) fn shortcut_key_unassigned(l: &Localizer, key: String) -> String { shortcut_format(l, MessageId::SHORTCUT_KEY_UNASSIGNED, &[("key", key)]) }

pub(crate) fn shortcut_context_summary(l: &Localizer, tools: String) -> String { shortcut_format(l, MessageId::SHORTCUT_CONTEXT_SUMMARY, &[("tools", tools)]) }

pub(crate) fn shortcut_list_and(l: &Localizer, rest: String, last: String) -> String { shortcut_format(l, MessageId::SHORTCUT_LIST_AND, &[("rest", rest), ("last", last)]) }

fn shortcut_scope_overlap(l: &Localizer, key: String, action: String, scope: &BindingScope, instead: bool) -> String {
    let (scope, tools) = match scope {
        BindingScope::Application => ("application", String::new()),
        BindingScope::Canvas => ("canvas", String::new()),
        BindingScope::Gallery => ("gallery", String::new()),
        BindingScope::Tools { categories } => ("tools", categories.iter().map(|category| category.localized_label(l).to_string()).collect::<Vec<_>>().join(", ")),
    };
    shortcut_format(l, if instead { MessageId::SHORTCUT_SCOPE_INSTEAD } else { MessageId::SHORTCUT_SCOPE_ELSEWHERE }, &[("key", key), ("action", action), ("scope", scope.into()), ("tools", tools)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_capture_distinguishes_existing_keys_from_conflicts_and_errors() {
        let mut capture = ShortcutCapture { id: String::new(), label: String::new(), chord: None,
            shortcut: String::new(), keys: vec![], conflict: None, error: None, existing: false, notice: String::new() };
        assert_eq!(capture.icon(), ShortcutCaptureIcon::Keyboard);
        capture.notice = "Already assigned".into();
        assert_eq!(capture.icon(), ShortcutCaptureIcon::Warning);
        assert_eq!(serde_json::to_value(capture.icon()).unwrap(), "warning");
        capture.existing = true;
        assert_eq!(capture.icon(), ShortcutCaptureIcon::Information);
        capture.notice.clear();
        assert_eq!(capture.icon(), ShortcutCaptureIcon::Information);
    }

    #[test]
    fn each_platform_builds_its_shortcut_table_once() {
        for platform in Platform::ALL {
            let first = definitions(platform);
            let second = definitions(platform);
            assert!(std::ptr::eq(first.as_ptr(), second.as_ptr()), "{platform:?}");
        }
    }

    #[test]
    fn accelerator_labels_share_modifier_order_and_canonical_key_names() {
        for platform in [Platform::Gtk, Platform::Web] {
            let chord = KeyChord { key: "z".into(), command: true, shift: true, alt: true };
            assert_eq!(chord.label(platform), "Shift+Ctrl+Alt+Z");
            assert_eq!(chord.label_parts(platform), ["Shift", "Ctrl", "Alt", "Z"]);
            let backspace = KeyChord { key: "backspace".into(), ..chord };
            assert_eq!(backspace.label(platform), "Shift+Ctrl+Alt+Backspace");
        }
    }

    #[test]
    fn apple_browsers_label_and_tooltip_shortcuts_like_the_apple_hosts() {
        let undo = UiAction::Invoke { command: CommandId::Undo };
        let redo = KeyChord { key: "z".into(), command: true, shift: true, alt: false };
        let settings = Settings::default();
        for (platform, undo_label, redo_label) in [
            (Platform::Web, "Ctrl+Z", "Shift+Ctrl+Z"),
            (Platform::WebApple, "⌘+Z", "⌘+Shift+Z"),
            (Platform::Mac, "⌘+Z", "⌘+Shift+Z"),
        ] {
            assert_eq!(settings.action_shortcut(&undo, platform), undo_label, "{platform:?}");
            assert_eq!(redo.label(platform), redo_label, "{platform:?}");
            assert!(settings.action_tooltip_english("Undo", &undo, platform).ends_with(&format!("({undo_label})")), "{platform:?}");
        }
        assert!(Platform::WebApple.web() && Platform::WebApple.apple() && !Platform::Web.apple());
        let reserved = KeyChord { key: "w".into(), command: true, shift: false, alt: false };
        assert!(!reserved.available(Platform::Web) && !reserved.available(Platform::WebApple) && reserved.available(Platform::Mac));
    }

    #[test]
    fn new_default_keys_do_not_break_saved_custom_bindings() {
        let mut settings = Settings::default();
        let brush = CommandId::Brush.shortcut_id();
        settings.shortcuts.insert(
            brush.clone(),
            vec![key("b", false, false), key("j", false, false)],
        );
        settings.validate().unwrap();
        for family in [ToolFamily::Paint, ToolFamily::Blend] {
            assert!(settings.keys(family.shortcut_id()).is_empty());
            assert!(settings.shortcut_modified(family.shortcut_id()));
        }
        assert_eq!(
            settings
                .shortcut_match(&key("j", false, false), Platform::Gtk, None)
                .unwrap()
                .id,
            brush
        );
        settings
            .shortcuts
            .insert(CommandId::Pen.shortcut_id(), vec![key("j", false, false)]);
        assert!(
            settings.validate().is_err(),
            "two explicit overrides remain a conflict"
        );
        settings.shortcuts.clear();
        assert_eq!(
            settings.keys(ToolFamily::Paint.shortcut_id()),
            [key("b", false, false)]
        );
        assert!(!settings.shortcut_modified(ToolFamily::Paint.shortcut_id()));
    }

    #[test]
    fn tool_variant_tooltips_follow_command_bindings() {
        let mut settings = Settings::default();
        let anchor = DrawerAnchor::Tile { panel: Panel::Toolbar, tile: 1 };
        let variants = [
            ToolVariant::Command { command: CommandId::Move },
            ToolVariant::BrushGroup { group: ToolGroup::Pen },
            ToolVariant::BrushPreset { id: layer_core::DefaultBrushPreset::Pencil as u32 },
            ToolVariant::Figure { shape: FigureShape::Rectangle },
            ToolVariant::Balloon { shape: BalloonShape::Oval },
            ToolVariant::Ruler { kind: RulerKind::Straight },
            ToolVariant::Gradient { shape: layer_core::GradientShape::Linear },
        ];
        let move_action = UiAction::ChooseToolVariant { anchor, variant: variants[0] };
        assert_eq!(settings.action_tooltip_english("Operation", &move_action, Platform::Windows), "Operation (O)");
        for variant in variants {
            let action = UiAction::ChooseToolVariant { anchor, variant };
            let command = UiAction::Invoke { command: variant.command() };
            for platform in [Platform::Gtk, Platform::Web, Platform::Android, Platform::Windows, Platform::Mac, Platform::Ios] {
                assert_eq!(settings.action_keys(&action, platform), settings.action_keys(&command, platform), "{variant:?} {platform:?}");
            }
        }
        settings.shortcuts.insert(CommandId::Move.shortcut_id(), vec![key("j", true, false)]);
        assert_eq!(settings.action_tooltip_english("Operation", &move_action, Platform::Gtk), "Operation (Ctrl+J)");
        settings.shortcuts.insert(CommandId::Move.shortcut_id(), Vec::new());
        assert_eq!(settings.action_tooltip_english("Operation", &move_action, Platform::Gtk), "Operation");
    }

    #[test]
    fn tooltips_follow_rebindings_and_platform_without_matching_copy() {
        let mut settings = Settings::default();
        let zen = UiAction::Invoke {
            command: CommandId::ZenMode,
        };
        assert_eq!(
            settings.action_tooltip_english("Zen mode", &zen, Platform::Gtk),
            "Zen mode (Tab)"
        );
        settings.shortcuts.insert(
            CommandId::ZenMode.shortcut_id(),
            vec![key("j", true, false), key("k", true, true)],
        );
        assert_eq!(
            settings.action_tooltip_english("Translated label", &zen, Platform::Web),
            "Translated label (Ctrl+J / Shift+Ctrl+K)"
        );
        assert_eq!(
            settings.action_shortcut(&zen, Platform::Mac),
            "⌘+J / ⌘+Shift+K"
        );
        settings
            .shortcuts
            .insert(CommandId::ZenMode.shortcut_id(), Vec::new());
        assert_eq!(
            settings.action_tooltip_english("Zen mode", &zen, Platform::Gtk),
            "Zen mode"
        );
        let new = UiAction::Layer {
            action: LayerAction::New {
                group: false,
                clipped: false,
            },
        };
        settings.shortcuts.insert(
            CommandId::AddLayer.shortcut_id(),
            vec![key("n", true, true)],
        );
        assert_eq!(
            settings.action_shortcut(&new, Platform::Gtk),
            "Shift+Ctrl+N"
        );
    }

    #[test]
    fn nested_context_menus_preserve_hints_and_keys() {
        let mut settings = Settings::default();
        let action = UiAction::SetBrushSize { value: 1.5 };
        settings
            .shortcuts
            .insert("size.1.5".into(), vec![key("i", true, true)]);
        let item = ContextMenuItem { hint: "Default icon".into(), ..ContextMenuItem::command("Translated size", action).radio(false) };
        let menu = ContextMenu {
            title: "Context".into(),
            sections: vec![vec![ContextMenuItem::submenu("Submenu", vec![vec![item]])]],
        }
        .with_shortcuts(&settings, Platform::Android);
        let wire = serde_json::to_value(&menu).unwrap();
        let submenu = &wire["sections"][0][0];
        assert!(submenu["selected"].is_null() && submenu.get("exclusive").is_none());
        let choice = &submenu["sections"][0][0];
        assert_eq!((choice["selected"].as_bool(), choice["exclusive"].as_bool()), (Some(false), Some(true)));
        assert_eq!(
            menu.sections[0][0].sections[0][0].hint,
            "Default icon · Ctrl+Shift+I"
        );
        assert_eq!(
            menu.sections[0][0].sections[0][0].bindings,
            [key("i", true, true).native_binding(Platform::Android)]
        );
    }
}
