//! Portable preferences, editor state and host requests. Hosts render this model
//! and perform storage/window services; they do not decide settings policy.
use crate::*;
use crate::localization::{LanguagePreference, Localizer, MessageId, UiLanguage, SHIPPED_LANGUAGES};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[path = "settings_color.rs"]
mod color;
pub use color::{MissingProfilePolicy, PhotoOpenPolicy};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Gtk,
    Web,
    WebApple,
    Windows,
    Mac,
    Ios,
    Android,
}
impl Platform {
    pub const ALL: [Self; 7] = [Self::Gtk, Self::Web, Self::WebApple, Self::Windows, Self::Mac, Self::Ios, Self::Android];
    pub const fn web(self) -> bool { matches!(self, Self::Web | Self::WebApple) }
    pub const fn presents_phone_layout(self) -> bool { matches!(self, Self::Gtk | Self::Android | Self::Ios) || self.web() }
    pub const fn native_phone_system_bars(self) -> bool { matches!(self, Self::Android | Self::Ios) }
    pub const fn presents_editor_edge_back(self) -> bool { matches!(self, Self::Ios) }
    pub const fn reports_system_gesture_exclusions(self) -> bool { matches!(self, Self::Android) }
    pub fn apple(self) -> bool {
        matches!(self, Self::Mac | Self::Ios | Self::WebApple)
    }
    pub fn native_windows(self) -> bool {
        // The iOS host is an iPad app with independent native editor scenes.
        matches!(self, Self::Gtk | Self::Windows | Self::Mac | Self::Ios)
    }
    pub fn touch_gestures(self) -> bool {
        matches!(self, Self::Gtk | Self::Windows | Self::Android | Self::Ios) || self.web()
    }
    pub fn pen_buttons(self) -> bool {
        matches!(self, Self::Gtk | Self::Windows | Self::Android | Self::Mac) || self.web()
    }
    pub fn apple_pencil(self) -> bool {
        matches!(self, Self::Ios)
    }
    pub fn prefers_share(self) -> bool { matches!(self, Self::Android | Self::Ios) }
    pub fn touch_primary(self) -> bool {
        matches!(self, Self::Ios | Self::Android)
    }
    pub fn system_accent(self) -> bool {
        matches!(self, Self::Gtk | Self::Android | Self::Windows | Self::Mac)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceClass { #[default] Desktop, Phone, Tablet }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FingerDrawing { #[default] Auto, On, Object, MoveCanvas, Eraser, Lasso, Blend, Off }
impl FingerDrawing {
    pub const ALL: [Self; 8] = [Self::Auto, Self::On, Self::Object, Self::MoveCanvas, Self::Eraser, Self::Lasso, Self::Blend, Self::Off];
    pub fn effective(self, device: DeviceClass, pen_seen: bool) -> Self {
        match self {
            Self::Auto if device != DeviceClass::Desktop && !pen_seen => Self::On,
            Self::Auto => Self::Object,
            mode => mode,
        }
    }
    pub const fn tool_command(self) -> Option<CommandId> {
        match self {
            Self::Eraser => Some(CommandId::Eraser),
            Self::Lasso => Some(CommandId::Lasso),
            Self::Blend => Some(CommandId::Blend),
            _ => None,
        }
    }
    pub const fn icon(self) -> &'static str {
        match self {
            Self::Auto => "taper-auto",
            Self::On => "brush",
            Self::Object => "move",
            Self::MoveCanvas => "hand",
            Self::Eraser => "eraser",
            Self::Lasso => "lasso",
            Self::Blend => "blend",
            Self::Off => "none",
        }
    }
    pub fn localized_label(self, localizer: &Localizer) -> std::sync::Arc<str> {
        localizer.text(match self {
            Self::Auto => MessageId::SETTINGS_AUTO,
            Self::On => MessageId::SETTINGS_FINGER_DRAW,
            Self::Object => MessageId::TOOL_OPERATION_OBJECT,
            Self::MoveCanvas => MessageId::TOOL_MODE_HAND,
            Self::Eraser => MessageId::TOOL_GROUP_ERASER,
            Self::Lasso => MessageId::TOOL_MODE_LASSO,
            Self::Blend => MessageId::TOOL_GROUP_BLEND,
            Self::Off => MessageId::SETTINGS_OFF,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DrawingHand { #[default] Auto, Left, Right }
impl DrawingHand {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Left, Self::Right];
    pub fn is_default(&self) -> bool { *self == Self::Auto }
    pub fn localized_label(self, localizer: &Localizer) -> std::sync::Arc<str> {
        localizer.text(match self {
            Self::Auto => MessageId::SETTINGS_AUTO,
            Self::Left => MessageId::SETTINGS_HAND_LEFT,
            Self::Right => MessageId::SETTINGS_HAND_RIGHT,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZenIcon {
    #[default]
    LookingUp,
    FacingForward,
    Bathing,
    Sleeping,
}
impl ZenIcon {
    pub const CHOICES: [(Self, &'static str); 4] = [
        (Self::LookingUp, "Looking up"),
        (Self::FacingForward, "Facing forward"),
        (Self::Bathing, "Bathing"),
        (Self::Sleeping, "Sleeping"),
    ];
    pub const fn icon(self) -> &'static str {
        match self {
            Self::LookingUp => "zen-looking-up",
            Self::FacingForward => "zen-facing-forward",
            Self::Bathing => "zen-bathing",
            Self::Sleeping => "zen-sleeping",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, remote = "Self")]
pub struct Settings {
    pub version: u32,
    pub new_document: NewDocumentSettings,
    pub photo_open: PhotoOpenPolicy,
    pub language: LanguagePreference,
    pub theme: Option<Theme>,
    pub transparency: crate::Transparency,
    pub dark_base: HexColor,
    pub light_base: HexColor,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent: Option<HexColor>,
    pub zen_icon: ZenIcon,
    pub zen_show_capy: bool,
    pub phone_swap_sides: bool,
    pub finger_drawing: FingerDrawing,
    #[serde(skip_serializing_if = "DrawingHand::is_default")]
    pub drawing_hand: DrawingHand,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ignore_fingers_on_controls: bool,
    pub pen_seen: bool,
    /// Shared by Quick Mask and every saved selection, across documents.
    pub selection_painting: layer_core::SelectionPaintBehavior,
    pub pressure_curve: layer_core::PressureResponse,
    #[serde(deserialize_with = "crate::lenient::map")]
    pub tilt_calibrations: BTreeMap<String,layer_core::TiltCalibration>,
    pub cursor_shape: CursorShape,
    pub brush_outline: BrushOutline,
    pub pan_speed: f32,
    pub zoom_speed: f32,
    pub zoom_tool: ZoomToolSettings,
    pub wheel_zoom: bool,
    pub rotate_with_two_fingers: bool,
    pub quick_pinch_fit: bool,
    pub quick_pinch_restore: bool,
    pub snap_rotation: bool,
    /// New groups blend Pass Through instead of Normal.
    pub pass_through_groups: bool,
    pub feedback: bool,
    pub platform_prediction: bool,
    pub prediction_ms: f32,
    /// Only overrides are stored. Empty keys disable an action's shortcut.
    #[serde(deserialize_with = "crate::lenient::map")]
    pub shortcuts: BTreeMap<String, Vec<KeyChord>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "crate::lenient::map")]
    pub gestures: BTreeMap<String, String>,
    /// What each pen button does per kind of tool, when set that way.
    #[serde(skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "crate::lenient::map")]
    pub pen_buttons: BTreeMap<String, BTreeMap<ToolCategory, String>>,
    /// The artist's modifier keys; `None` follows the keymap.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::optional_vec")]
    pub hold_keys: Option<Vec<crate::shortcuts::HoldKey>>,
    #[serde(skip_serializing_if = "EraserEnd::is_default")]
    pub eraser_end: EraserEnd,
    #[serde(skip_serializing_if = "VectorEraser::is_default")]
    pub vector_eraser: VectorEraser,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub keep_outline_widths: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub object_current_layer_only: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub gallery_sidebar_hidden: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gallery_sidebar_width: Option<f32>,
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::lenient::vec")]
    pub gallery_added_folders: Vec<SavedAddedFolder>,
    #[serde(skip_serializing_if = "crate::gallery::LastView::is_default")]
    pub last_view: crate::gallery::LastView,
    #[serde(skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "crate::lenient::map")]
    pub gallery_order: BTreeMap<String, Vec<String>>,
    #[serde(skip_serializing_if = "crate::gallery::GalleryFiles::is_default")]
    pub gallery_files: crate::gallery::GalleryFiles,
    #[serde(skip_serializing_if = "WatercolorDrying::is_default")]
    pub watercolor_drying: WatercolorDrying,
    #[serde(skip_serializing_if = "crate::GuideLook::is_default")]
    pub guide_look: crate::GuideLook,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keymap: Option<crate::keymaps::KeymapRef>,
    /// Per-preset slider values, shared by every placement of that slider.
    #[serde(deserialize_with = "crate::lenient::map")]
    pub slider_bookmarks: BTreeMap<String, SliderBookmarks>,
    #[serde(skip_serializing_if = "crate::fonts::FontMemory::is_default")]
    pub fonts: crate::fonts::FontMemory,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::quick_menus::deserialize_quick_menus")]
    pub quick_menus: Option<Vec<crate::QuickMenu>>,
    #[serde(default, serialize_with = "crate::lenient::u32_map_ser", deserialize_with = "crate::quick_menus::deserialize_quick_menu_tabs", skip_serializing_if = "BTreeMap::is_empty")]
    pub quick_menu_tabs: BTreeMap<u32, crate::QuickMenuTabKey>,
}

pub const SAVED_ADDED_FOLDER_MAX_TOKEN_LEN: usize = 32_768;
pub const BROWSER_SETTINGS_KEY: &str = "layer.preferences.v1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawSavedAddedFolder")]
pub struct SavedAddedFolder {
    pub id: crate::gallery::FolderId,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    pub token: String,
}

impl SavedAddedFolder {
    pub fn new(
        id: crate::gallery::FolderId,
        label: String,
        place: Option<String>,
        token: String,
    ) -> Result<Self, String> {
        id.validate()?;
        let label = label.trim().to_owned();
        if label.is_empty() || label.len() > 256 || label.chars().any(char::is_control) {
            return Err("Invalid added folder label".into());
        }
        if token.is_empty()
            || token.len() > SAVED_ADDED_FOLDER_MAX_TOKEN_LEN
            || token.chars().any(char::is_control)
        {
            return Err("Invalid added folder token".into());
        }
        let place = place
            .map(|p| p.trim().to_owned())
            .filter(|p| !p.is_empty() && p.len() <= 256 && !p.chars().any(char::is_control));
        Ok(Self { id, label, place, token })
    }
}

#[derive(Deserialize)]
struct RawSavedAddedFolder {
    id: crate::gallery::FolderId,
    label: String,
    #[serde(default)]
    place: Option<String>,
    token: String,
}

impl TryFrom<RawSavedAddedFolder> for SavedAddedFolder {
    type Error = String;
    fn try_from(raw: RawSavedAddedFolder) -> Result<Self, Self::Error> {
        Self::new(raw.id, raw.label, raw.place, raw.token)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorEraser {
    #[default]
    TouchedPart,
    WholePaths,
    ToIntersection,
}
impl VectorEraser {
    pub fn is_default(&self) -> bool { *self == Self::default() }
    pub fn mode(self) -> layer_core::authored::vector::EraseMode {
        match self {
            Self::TouchedPart => layer_core::authored::vector::EraseMode::Touched,
            Self::WholePaths => layer_core::authored::vector::EraseMode::Whole,
            Self::ToIntersection => layer_core::authored::vector::EraseMode::ToIntersection,
        }
    }
}
impl Serialize for Settings {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Saved<'a> {
            #[serde(flatten, serialize_with = "Settings::serialize")]
            settings: &'a Settings,
            cursor: crate::cursor::LegacyCursor,
            hide_cursor_while_drawing: bool,
        }
        let (cursor, hide_cursor_while_drawing) = crate::cursor::LegacyCursor::mirror(self.cursor_shape, self.brush_outline);
        Saved { settings: self, cursor, hide_cursor_while_drawing }.serialize(serializer)
    }
}
impl<'de> Deserialize<'de> for Settings {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Settings::deserialize(deserializer)
    }
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            version: 1,
            new_document: NewDocumentSettings::default(),
            photo_open: PhotoOpenPolicy::default(),
            language: LanguagePreference::System,
            theme: None,
            transparency: crate::Transparency::default(),
            dark_base: Theme::Dark.default_base(),
            light_base: Theme::Light.default_base(),
            accent: None,
            zen_icon: ZenIcon::default(),
            zen_show_capy: true,
            phone_swap_sides: false,
            finger_drawing: FingerDrawing::Auto,
            drawing_hand: DrawingHand::Auto,
            ignore_fingers_on_controls: false,
            pen_seen: false,
            selection_painting: Default::default(),
            pressure_curve: layer_core::PressureResponse::default(),
            tilt_calibrations: BTreeMap::new(),
            cursor_shape: CursorShape::default(),
            brush_outline: BrushOutline::default(),
            pan_speed: 1.0,
            zoom_speed: 1.0,
            zoom_tool: ZoomToolSettings::default(),
            wheel_zoom: false,
            rotate_with_two_fingers: true,
            quick_pinch_fit: true,
            quick_pinch_restore: true,
            snap_rotation: true,
            pass_through_groups: false,
            feedback: true,
            platform_prediction: true,
            prediction_ms: 16.0,
            shortcuts: BTreeMap::new(),
            gestures: BTreeMap::new(),
            hold_keys: None,
            pen_buttons: BTreeMap::new(),
            eraser_end: EraserEnd::default(),
            vector_eraser: VectorEraser::default(),
            keep_outline_widths: false,
            object_current_layer_only: false,
            gallery_sidebar_hidden: false,
            gallery_sidebar_width: None,
            gallery_added_folders: Vec::new(),
            last_view: crate::gallery::LastView::default(),
            gallery_order: BTreeMap::new(),
            gallery_files: crate::gallery::GalleryFiles::default(),
            watercolor_drying: WatercolorDrying::default(),
            guide_look: Default::default(),
            keymap: None,
            slider_bookmarks: BTreeMap::new(),
            fonts: Default::default(),
            quick_menus: None,
            quick_menu_tabs: BTreeMap::new(),
        }
    }
}
/// What the pen's eraser end does, beside the keyboard and button bindings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EraserEnd {
    /// `None` keeps the current tool.
    pub tool: Option<CommandId>,
    /// Paint with transparency, erasing with the tool's brush.
    pub erase: bool,
}
impl Default for EraserEnd {
    fn default() -> Self {
        Self { tool: None, erase: true }
    }
}
impl EraserEnd {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn erases(&self) -> bool {
        self.erase || self.tool == Some(CommandId::Eraser)
    }
}
impl Settings {
    pub const MAX_FILE_BYTES: usize = 1024 * 1024;
    pub fn defaults_for(platform: Platform) -> Self {
        Self { platform_prediction: !platform.web(), ..Self::default() }
    }
    pub fn language_preference(saved: &str) -> crate::LanguagePreference {
        if saved.len() > Self::MAX_FILE_BYTES { return Default::default(); }
        let value = serde_json::from_str::<serde_json::Value>(saved).ok();
        let preference = value.as_ref().and_then(|value| value.as_object())
            .and_then(|object| object.get("language"))
            .and_then(|value| serde_json::from_value::<crate::LanguagePreference>(value.clone()).ok())
            .unwrap_or_default();
        match preference {
            crate::LanguagePreference::Explicit(language) if !crate::localization::SHIPPED_LANGUAGES.contains(&language) => crate::LanguagePreference::System,
            _ => preference,
        }
    }
    pub fn launch_icon(saved: &str) -> ZenIcon {
        if saved.len() > Self::MAX_FILE_BYTES { return ZenIcon::default(); }
        serde_json::from_str::<serde_json::Value>(saved).ok()
            .and_then(|value| value.get("zen_icon").and_then(|icon| ZenIcon::deserialize(icon).ok()))
            .unwrap_or_default()
    }
    /// Read settings saved by any build. Each field this build cannot read or
    /// validate keeps its default; the next save replaces the saved copy.
    pub fn restore(saved: &str) -> Self {
        Self::restore_localized(saved, &Localizer::shared(UiLanguage::English))
    }
    pub fn restore_localized(saved: &str, localization: &Localizer) -> Self {
        Self::restore_for(Platform::Gtk, saved, localization)
    }
    pub fn restore_for(platform: Platform, saved: &str, localization: &Localizer) -> Self {
        let defaults = Self::defaults_for(platform);
        if saved.len() > Self::MAX_FILE_BYTES { return defaults; }
        let mut value = serde_json::from_str(saved).unwrap_or_default();
        crate::cursor::LegacyCursor::adopt(&mut value);
        if let serde_json::Value::Object(fields) = &mut value {
            fields.entry("platform_prediction").or_insert(defaults.platform_prediction.into());
        }
        let mut restored = crate::saved_state::restore_fields(
            value, || defaults,
            |settings| settings.validate_localized(localization).is_ok(),
        );
        restored.version = 1;
        restored
    }
    #[cfg(test)]
    pub(crate) fn validate(&self) -> Result<(), String> {
        self.validate_localized(&Localizer::shared(UiLanguage::English))
    }
    pub fn validate_localized(&self, localization: &Localizer) -> Result<(), String> {
        if let LanguagePreference::Explicit(language) = self.language
            && !SHIPPED_LANGUAGES.contains(&language) {
                return Err("This language isn't available in this build.".into());
            }
        if self.eraser_end.tool.is_some_and(|t| !crate::shortcuts::ERASER_END_TOOLS.contains(&t)) {
            return Err("The eraser end can't use this tool".into());
        }
        for marks in self.slider_bookmarks.values() {
            marks.validate().map_err(|reason| reason.message(localization))?;
        }
        self.new_document.validate().map_err(|error| error.message(localization))?;
        self.guide_look.validate().map_err(|reason| reason.message(localization))?;
        for id in [PreferenceId::PanSpeed, PreferenceId::ZoomSpeed, PreferenceId::PredictionHorizon] {
            let (control, value, label) = self.numeric_field(id).unwrap();
            control.validate(value, label).map_err(|reason| reason.message(localization))?;
        }
        NumericControl::watercolor_drying()
            .validate(self.watercolor_drying.seconds(), MessageId::TOOL_SETTING_DRYING_TIME)
            .map_err(|reason| reason.message(localization))?;
        self.feedback_config().validate().map_err(|e| e.to_string())?;
        self.last_view.validate()?;
        self.validate_shortcuts()
    }
    pub(crate) fn feedback_config(&self) -> layer_engine::InstantFeedbackConfig {
        layer_engine::InstantFeedbackConfig {
            enabled: self.feedback,
            use_platform_prediction: self.platform_prediction,
            prediction_horizon_micros: (self.prediction_ms * 1000.0).round() as u32,
            ..Default::default()
        }
    }
    pub(crate) fn feedback_config_for(
        &self,
        platform: Platform,
        native_available: bool,
    ) -> layer_engine::InstantFeedbackConfig {
        let mut config = self.feedback_config();
        if platform == Platform::Gtk || platform.web() {
            config.timestamp_resolution_micros = 1_000;
        }
        config.use_platform_prediction &= native_available;
        if config.use_platform_prediction {
            // Native samples carry their own lookahead. The fallback uses
            // automatic timing, never the disabled, saved prediction time.
            let defaults = layer_engine::InstantFeedbackConfig::default();
            config.prediction_horizon_micros = defaults.prediction_horizon_micros;
        }
        config
    }
    pub(crate) fn feedback_config_for_input(
        &self,
        platform: Platform,
        native_available: bool,
        event: layer_engine::PenEvent,
    ) -> layer_engine::InstantFeedbackConfig {
        let mut config = self.feedback_config_for(platform, native_available);
        if event.tool == layer_engine::ToolKind::Mouse
            || event.flags.contains(layer_engine::SampleFlags::INDIRECT_POINTER)
        {
            config.prediction_horizon_micros = 0;
            config.use_platform_prediction = false;
        }
        if platform == Platform::Ios && event.tool.is_pen() {
            config.timestamp_resolution_micros = 1_000;
        }
        config
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsPage {
    #[default]
    Appearance,
    Color,
    Touch,
    Input,
    QuickMenus,
    Shortcuts,
    About,
}
impl SettingsPage {
    pub const ALL: [Self; 7] = [
        Self::Appearance,
        Self::Color,
        Self::Touch,
        Self::Input,
        Self::QuickMenus,
        Self::Shortcuts,
        Self::About,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Self::Appearance => "appearance",
            Self::Touch => "touch",
            Self::Color => "color",
            Self::Input => "input",
            Self::QuickMenus => "quick_menus",
            Self::Shortcuts => "shortcuts",
            Self::About => "about",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Touch => "Touch",
            Self::Color => "Color",
            Self::Input => "Pen & Mouse",
            Self::QuickMenus => "Quick Menus",
            Self::Shortcuts => "Keyboard",
            Self::About => "About",
        }
    }
    pub fn localized_title(self, localizer: &Localizer) -> String {
        localizer.text(match self {
            Self::Appearance => MessageId::SETTINGS_PAGE_APPEARANCE,
            Self::Touch => MessageId::SETTINGS_PAGE_TOUCH,
            Self::Color => MessageId::SETTINGS_PAGE_COLOR,
            Self::Input => MessageId::SETTINGS_PAGE_INPUT,
            Self::QuickMenus => MessageId::SETTINGS_PAGE_QUICK_MENUS,
            Self::Shortcuts => MessageId::SETTINGS_PAGE_SHORTCUTS,
            Self::About => MessageId::SETTINGS_PAGE_ABOUT,
        }).to_string()
    }
    pub fn icon(self) -> &'static str {
        match self {
            Self::Appearance => "appearance",
            Self::Touch => "finger-draw",
            Self::Color => "color",
            Self::Input => "brush",
            Self::QuickMenus => "toolbar",
            Self::Shortcuts => "keyboard",
            Self::About => "info",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreferenceId {
    Language,
    PhotoDepth,
    MissingProfile,
    Theme,
    Transparency,
    ZenIcon,
    ZenShowCapy,
    DarkBase,
    LightBase,
    Accent,
    Cursor,
    BrushOutline,
    FingerDrawing,
    IgnoreFingersOnControls,
    DrawingHand,
    PanSpeed,
    ZoomSpeed,
    WheelBehavior,
    RotateWithTwoFingers,
    QuickPinchFit,
    QuickPinchRestore,
    PassThroughGroups,
    PenPressure,
    PenTilt,
    Feedback,
    PlatformPrediction,
    PredictionHorizon,
    EraserTool,
    EraserErase,
    Version,
    License,
    Renderer,
    Website,
    SourceCode,
    Credits,
    Dedication,
}
impl PreferenceId {
    pub(crate) fn palette_only(self) -> bool {
        matches!(self, Self::Theme | Self::Transparency | Self::DarkBase | Self::LightBase | Self::Accent)
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::PhotoDepth => "photo-depth",
            Self::MissingProfile => "missing-profile",
            Self::Language => "language",
            Self::Theme => "theme",
            Self::Transparency => "transparency",
            Self::ZenIcon => "zen-icon",
            Self::ZenShowCapy => "zen-show-capy",
            Self::DarkBase => "dark-base",
            Self::LightBase => "light-base",
            Self::Accent => "accent",
            Self::Cursor => "cursor",
            Self::BrushOutline => "brush-outline",
            Self::FingerDrawing => "finger-drawing",
            Self::IgnoreFingersOnControls => "ignore-fingers-on-controls",
            Self::DrawingHand => "drawing-hand",
            Self::PanSpeed => "pan-speed",
            Self::ZoomSpeed => "zoom-speed",
            Self::WheelBehavior => "wheel-behavior",
            Self::RotateWithTwoFingers => "rotate-with-two-fingers",
            Self::QuickPinchFit => "quick-pinch-fit",
            Self::QuickPinchRestore => "quick-pinch-restore",
            Self::PassThroughGroups => "pass-through-groups",
            Self::PenPressure => "pen-pressure",
            Self::PenTilt => "pen-tilt",
            Self::Feedback => "feedback",
            Self::PlatformPrediction => "platform-prediction",
            Self::PredictionHorizon => "prediction-horizon",
            Self::EraserTool => "eraser-tool",
            Self::EraserErase => "eraser-erase",
            Self::Version => "version",
            Self::License => "license",
            Self::Renderer => "renderer",
            Self::Website => "website",
            Self::SourceCode => "source-code",
            Self::Credits => "credits",
            Self::Dedication => "dedication",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PreferenceValue {
    Bool(bool),
    Number(f32),
    Choice(u32),
    /// Native numeric editors submit text when editing completes. Parsing and
    /// range validation stay in the core; incomplete IME text is not persisted.
    Text(String),
}
// Choice indices and numbers have distinct Rust types; JSON numbers are decoded
// according to the destination field below, so clients need no tagged wrappers.
impl PreferenceValue {
    fn number(&self) -> Option<f32> {
        match self {
            Self::Number(v) => Some(*v),
            Self::Choice(v) => Some(*v as f32),
            Self::Text(v) => v.trim().parse().ok(),
            _ => None,
        }
    }
    fn choice(&self) -> Option<u32> {
        self.number()
            .filter(|v| v.is_finite() && *v >= 0.0 && v.fract() == 0.0)
            .map(|v| v as u32)
    }
}
/// Presentation only; both styles share choice validation, persistence and reset.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChoicePresentation {
    Dropdown,
    IconDropdown,
    ImageTiles { columns: u32 },
    Circles { alphas: [[f32; 2]; 4] },
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PreferenceKind {
    Choice {
        options: Vec<String>,
        selected: u32,
        icons: Vec<String>,
        presentation: ChoicePresentation,
    },
    Swatches {
        swatches: Vec<Swatch>,
        selected: u32,
        value: String,
        custom: String,
        placeholder: String,
        inline: bool,
        editing: bool,
    },
    Number {
        control: NumericControl,
        value: f32,
    },
    Switch {
        active: bool,
    },
    Info {
        value: String,
    },
    Link {
        label: String,
        url: String,
        link: crate::ApplicationLink,
    },
    Action {
        label: String,
        action: Box<UiAction>,
    },
    Next {
        action: Box<UiAction>,
    },
}

impl PreferenceKind {
    fn value(&self) -> Option<PreferenceValue> {
        Some(match self {
            Self::Number { value, .. } => PreferenceValue::Number(*value),
            Self::Choice { selected, .. } => PreferenceValue::Choice(*selected),
            Self::Swatches { value, .. } => PreferenceValue::Text(value.clone()),
            Self::Switch { active } => PreferenceValue::Bool(*active),
            Self::Info { .. } | Self::Link { .. } | Self::Action { .. } | Self::Next { .. } => return None,
        })
    }

    fn display_value(&self, localizer: &Localizer) -> String {
        match self {
            Self::Number { value, control } => {
                control
                    .resolve(*value as f64, NumericOperation::Format)
                    .expect("valid setting default")
                    .text
            }
            Self::Choice {
                options, selected, ..
            } => options[*selected as usize].clone(),
            Self::Swatches {
                swatches,
                selected,
                custom,
                ..
            } => match &swatches[*selected as usize] {
                swatch if swatch.custom => custom.clone(),
                swatch => swatch.label.clone(),
            },
            Self::Switch { active } => localizer.text(if *active { MessageId::SETTINGS_ON } else { MessageId::SETTINGS_OFF }).to_string(),
            Self::Info { .. } | Self::Link { .. } | Self::Action { .. } | Self::Next { .. } => String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Swatch {
    pub label: String,
    pub value: String,
    pub color: Option<HexColor>,
    pub foreground: Option<HexColor>,
    pub icon: Option<String>,
    pub custom: bool,
}
impl Swatch {
    fn new(label: &str, value: String, color: Option<HexColor>, icon: Option<&str>) -> Self {
        Self {
            label: label.into(),
            value,
            color,
            foreground: color.map(HexColor::contrasting),
            icon: icon.map(Into::into),
            custom: false,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct PreferenceReset {
    pub label: String,
    pub value: String,
    pub hint: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct PreferenceRow {
    pub id: PreferenceId,
    pub title: String,
    pub description: String,
    pub kind: PreferenceKind,
    pub enabled: bool,
    pub visible: bool,
    pub reset: Option<PreferenceReset>,
}
#[derive(Clone, Debug, Serialize)]
pub struct PreferenceGroup {
    pub title: String,
    pub rows: Vec<PreferenceRow>,
}
#[derive(Clone, Debug, Serialize)]
pub struct PreferencePage {
    pub id: SettingsPage,
    pub title: String,
    pub icon: String,
    pub groups: Vec<PreferenceGroup>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct PreferencesState {
    pub page: SettingsPage,
    pub page_requested: bool,
    pub reveal: Option<PreferenceId>,
    pub query: String,
    pub searching: bool,
    pub search_choice: Option<usize>,
    pub shortcut_query: String,
    pub editing_shortcut: Option<String>,
    #[serde(skip)]
    pub(crate) custom_swatch: Option<PreferenceId>,
    pub capture: Option<ShortcutCapture>,
    pub error: Option<String>,
    #[serde(skip)]
    error_source: Option<PreferenceErrorSource>,
    #[serde(skip)]
    capture_key: Option<KeyChord>,
    #[serde(skip)]
    pub(crate) keymap_import: Option<crate::keymaps::KeymapImport>,
    #[serde(skip)]
    pub(crate) keymap_details: bool,
    #[serde(skip)]
    pub(crate) shortcut_page: crate::shortcut_page::ShortcutPageState,
    /// The open modifier key and whether it lists every kind of tool.
    #[serde(skip)]
    pub(crate) modifier_editor: Option<(KeyChord, bool)>,
    /// The open pen button and whether it lists every kind of tool.
    #[serde(skip)]
    pub(crate) pen_editor: Option<(String, bool)>,
    #[serde(skip)]
    pub(crate) credits_open: bool,
    #[serde(skip)]
    pub(crate) credits_query: String,
    #[serde(skip)]
    pub(crate) credits_selected: Option<(crate::CreditSection, usize, std::sync::Arc<str>)>,
    #[serde(skip)]
    pub(crate) credits: crate::CreditsStatus,
    #[serde(skip)]
    pub(crate) quick_menu_editor: Option<u32>,
    #[serde(skip)]
    pub(crate) quick_menu_picker: Option<crate::QuickMenuPickerMode>,
    #[serde(skip)]
    pub(crate) pending_quick_menu_opener: Option<crate::QuickMenuOpener>,
    #[serde(skip)]
    pub(crate) replacing_quick_menu_opener: Option<crate::QuickMenuOpener>,
    #[serde(skip)]
    pub(crate) quick_menu_opener_message: Option<String>,
    #[serde(skip)]
    pub(crate) quick_menu_opener_while_held: bool,
    #[serde(skip)]
    pub(crate) quick_menu_highlight: Option<(u64, crate::QuickMenuHighlightTarget)>,
    #[serde(skip)]
    next_highlight_token: u64,
    #[serde(skip)]
    pub(crate) pencil_settings: Option<PencilSettings>,
}
#[derive(Clone, Debug)]
enum PreferenceErrorSource {
    Message(MessageId),
    KeymapImport(crate::keymaps::KeymapImportError),
    Action(Box<PreferenceErrorAction>),
}
enum PreferenceEditError {
    Localized(String),
    KeymapImport(crate::keymaps::KeymapImportError),
}
impl From<String> for PreferenceEditError {
    fn from(message: String) -> Self { Self::Localized(message) }
}
impl PreferenceEditError {
    fn message(&self, localizer: &Localizer) -> String {
        match self {
            Self::Localized(message) => message.clone(),
            Self::KeymapImport(reason) => reason.message(localizer),
        }
    }
}
#[derive(Clone, Debug)]
struct PreferenceErrorAction {
    action: PreferenceAction,
    settings: Settings,
    capture: Option<ShortcutCapture>,
    editing_shortcut: Option<String>,
    shortcut_page: crate::shortcut_page::ShortcutPageState,
    pencil_settings: Option<PencilSettings>,
}
impl PreferenceErrorSource {
    fn message(&self, platform: Platform, localizer: &Localizer) -> Option<String> {
        let source = match self {
            Self::Message(id) => return Some(localizer.text(*id).to_string()),
            Self::KeymapImport(reason) => return Some(reason.message(localizer)),
            Self::Action(source) => source,
        };
        PreferencesState {
            capture: source.capture.clone(),
            editing_shortcut: source.editing_shortcut.clone(),
            shortcut_page: source.shortcut_page.clone(),
            pencil_settings: source.pencil_settings,
            ..Default::default()
        }.try_edit(&mut source.settings.clone(), source.action.clone(), platform, localizer).err().map(|error| error.message(localizer))
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct PreferencesView {
    pub dialog: crate::DialogIntent,
    pub navigation: PreferencesNavigation,
    pub title: String,
    pub close_label: String,
    pub copy_label: String,
    pub copied_label: String,
    pub search_label: String,
    pub search_placeholder: String,
    pub clear_search_label: String,
    pub no_results: String,
    pub results_title: String,
    pub text_edit_menu: Vec<crate::shortcuts::TextEditMenuItem>,
    pub pages: Vec<PreferencePage>,
    pub page: SettingsPage,
    pub page_requested: bool,
    /// Bring this row into view after opening or navigating preferences.
    pub reveal: Option<PreferenceId>,
    pub query: String,
    pub searching: bool,
    pub showing_results: bool,
    pub search_choice: Option<usize>,
    pub search_results: Vec<PreferenceSearchResult>,
    pub custom_swatch: Option<PreferenceId>,
    pub shortcut_query: String,
    pub shortcut_editor: Option<ShortcutEditor>,
    pub modifier_editor: Option<ModifierKeyEditor>,
    pub pen_button_editor: Option<crate::shortcut_page::PenButtonEditor>,
    pub shortcut_page: crate::shortcut_page::ShortcutPageView,
    pub quick_menus: crate::QuickMenusPageView,
    pub shortcuts: Vec<ShortcutRow>,
    pub keymap: crate::keymaps::KeymapView,
    pub shortcut_copy: crate::native_copy::ShortcutCopy,
    pub capture: Option<ShortcutCapture>,
    pub capture_icon: Option<crate::ShortcutCaptureIcon>,
    pub error: Option<String>,
    pub empty: bool,
    pub profile_library: Option<[String; 3]>,
    pub credits: Option<crate::CreditsPageView>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PreferencesRoute {
    Root,
    Category,
    Modifier,
    Pen,
    QuickMenu,
    QuickMenuPicker,
    QuickMenuOpener,
    Credits,
    CreditDetail,
}

#[derive(Clone, Debug, Serialize)]
pub struct PreferencesNavigation {
    pub subpage: bool,
    pub shortcuts: Vec<PreferencesRoute>,
    pub input: Vec<PreferencesRoute>,
    pub quick_menus: Vec<PreferencesRoute>,
    pub about: Vec<PreferencesRoute>,
    pub title: Option<String>,
    pub back: Option<PreferenceAction>,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct PreferencesLayout { pub single_pane: bool, pub subpage: bool }

impl PreferencesLayout {
    pub fn in_panes(single_pane: bool, subpage: bool, page_requested: bool) -> Self {
        Self { single_pane, subpage: subpage || single_pane && page_requested }
    }
}

impl PreferencesView {
    pub fn row_menu(&self, id: PreferenceId) -> Option<crate::ContextMenu> {
        let row = self.pages.iter().flat_map(|page| &page.groups).flat_map(|group| &group.rows).find(|row| row.id == id && row.visible)?;
        let reset = row.reset.as_ref()?;
        let mut item = crate::ContextMenuItem::command(format!("{} ({})", reset.label, reset.value), UiAction::Preferences { action: PreferenceAction::Reset { id } });
        item.enabled = reset.enabled;
        item.hint = reset.hint.clone();
        Some(crate::ContextMenu { title: row.title.clone(), sections: vec![vec![item]] })
    }
}

impl crate::UiState {
    pub fn preferences_layout(&self, viewport: [f32; 2], width: f32, minimum: [f32; 2]) -> PreferencesLayout {
        PreferencesLayout::in_panes(self.editor_single_pane(viewport, width, minimum), self.preferences.subpage(), self.preferences.page_requested)
    }
}

impl PreferencesState {
    fn has_query(&self) -> bool { self.searching && !self.query.trim().is_empty() }
    fn clear_credits(&mut self) {
        self.credits_open = false;
        self.credits_selected = None;
        self.credits_query.clear();
        self.credits = crate::CreditsStatus::Idle;
    }
    fn subpage(&self) -> bool {
        self.page_requested && self.has_query() || match self.page {
            SettingsPage::Shortcuts => self.modifier_editor.is_some() || self.shortcut_page.category.is_some(),
            SettingsPage::Input => self.pen_editor.is_some(),
            SettingsPage::About => self.credits_open,
            SettingsPage::QuickMenus => self.quick_menu_editor.is_some() || self.quick_menu_picker.is_some(),
            _ => false,
        }
    }
    pub(crate) fn quick_menu_capture_id(&self) -> Option<u32> {
        if self.page != SettingsPage::QuickMenus || self.editing_shortcut.is_some() {
            return None;
        }
        let menu = self.quick_menu_editor?;
        self.capture
            .as_ref()
            .filter(|c| c.id == crate::quick_menu_action_id(menu))
            .map(|_| menu)
    }
    pub(crate) fn close(&mut self) {
        let next_highlight_token = self.next_highlight_token;
        let pencil_settings = self.pencil_settings;
        *self = Self { next_highlight_token, pencil_settings, ..Self::default() };
    }
    pub(crate) fn close_quick_menu_picker(&mut self) {
        self.quick_menu_picker = None;
    }
    pub(crate) fn highlight_quick_menu(&mut self, target: crate::QuickMenuHighlightTarget) {
        self.next_highlight_token = self.next_highlight_token.wrapping_add(1).max(1);
        self.quick_menu_highlight = Some((self.next_highlight_token, target));
    }
    fn clear_quick_menu_opener_capture(&mut self) {
        self.capture = None;
        self.capture_key = None;
        self.pending_quick_menu_opener = None;
        self.replacing_quick_menu_opener = None;
        self.quick_menu_opener_message = None;
        self.quick_menu_opener_while_held = false;
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct PreferenceSearchResult {
    pub title: String,
    pub description: String,
    pub action: PreferenceAction,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ModifierKeyAction {
    /// `None` sets every kind of tool at once.
    pub category: Option<ToolCategory>,
    pub label: String,
    pub action: String,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ModifierKeyEditor {
    pub dialog: crate::DialogIntent,
    pub key: KeyChord,
    pub label: String,
    pub summary: String,
    pub per_tool: bool,
    pub actions: Vec<ModifierKeyAction>,
    pub modified: bool,
}
#[derive(Clone, Debug, Serialize)]
pub struct ShortcutEditor {
    pub dialog: crate::DialogIntent,
    pub id: String,
    pub label: String,
    pub description: String,
    pub group: String,
    pub scope: String,
    pub source: String,
    pub overlaps: Vec<String>,
    pub bindings: Vec<String>,
    pub keys: Vec<Vec<String>>,
    pub gestures: Vec<String>,
    pub defaults: Vec<String>,
    pub caption: String,
    pub modified: bool,
    pub can_add: bool,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PreferenceAction {
    PageList,
    OpenResult {
        index: usize,
        action: Box<PreferenceAction>,
    },
    Reveal {
        id: PreferenceId,
    },
    Page {
        page: SettingsPage,
    },
    Search {
        query: String,
    },
    ToggleSearch {
        open: bool,
    },
    SearchShortcuts {
        query: String,
    },
    Edit {
        id: PreferenceId,
        value: PreferenceValue,
    },
    EditCustom {
        id: PreferenceId,
    },
    Reset {
        id: PreferenceId,
    },
    BeginShortcut {
        id: String,
    },
    EditShortcut {
        id: String,
    },
    CloseShortcutEditor,
    RemoveShortcut {
        id: String,
        index: usize,
    },
    ConfirmShortcut {
        replace: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shown: Option<crate::ShownConflict>,
    },
    RecordShortcut {
        chord: KeyChord,
    },
    CaptureButton {
        chord: KeyChord,
        pressed: bool,
    },
    CancelShortcut,
    ResetShortcut {
        id: String,
    },
    ResetAllShortcuts,
    EditModifierKey {
        key: KeyChord,
    },
    CloseModifierKey,
    AddModifierKey,
    ModifierKeyPerTool {
        key: KeyChord,
        per_tool: bool,
    },
    OpenModifierPicker {
        key: KeyChord,
        category: Option<ToolCategory>,
    },
    RemoveModifierKey {
        key: KeyChord,
    },
    ResetModifierKey {
        key: KeyChord,
    },
    EditPenButton {
        trigger: String,
    },
    ClosePenButton,
    PenButtonPerTool {
        trigger: String,
        per_tool: bool,
    },
    OpenPenButtonPicker {
        trigger: String,
        category: Option<ToolCategory>,
    },
    SelectKeymap {
        id: String,
    },
    ExportKeymap,
    ChooseKeymapFile,
    ImportKeymap {
        text: String,
    },
    ConfirmKeymapImport,
    CancelKeymapImport,
    KeymapDetails {
        open: bool,
    },
    ShortcutCategory {
        id: Option<String>,
    },
    SearchShortcutKey {
        chord: crate::ShortcutKeyInput,
    },
    ShortcutContext {
        category: Option<crate::ToolCategory>,
    },
    ShortcutShow {
        show: crate::ShortcutShow,
    },
    OpenActionPicker {
        trigger: String,
    },
    SearchActionPicker {
        query: String,
    },
    ChooseAction {
        id: String,
    },
    ResetTrigger {
        trigger: String,
    },
    CloseActionPicker,
    OpenCredits,
    CloseCredits,
    SearchCredits {
        query: String,
    },
    OpenCredit {
        section: crate::CreditSection,
        index: usize,
    },
    CloseCredit,
    EditQuickMenu {
        menu: u32,
    },
    CloseQuickMenu,
    OpenQuickMenuPicker {
        menu: Option<u32>,
    },
    CloseQuickMenuPicker,
    BeginQuickMenuOpener {
        menu: u32,
        #[serde(default)]
        replace: Option<crate::QuickMenuOpener>,
    },
    DismissQuickMenuOpenerConflict,
    PickQuickMenuOpener {
        menu: u32,
        opener: crate::QuickMenuOpener,
    },
    SetQuickMenuOpenerWhileHeld {
        menu: u32,
        while_held: bool,
    },
}

#[derive(Clone, Debug, Serialize)]
pub struct HostRequest {
    pub id: u32,
    pub kind: HostRequestKind,
}
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostRequestKind {
    ColorSlot { slot: crate::ColorSlot, library: bool },
    PropertyColor { target: crate::PropertyColorTarget, color: layer_core::color::RgbColor, opaque: bool },
    GradientColor { target: crate::GradientColorTarget, color: layer_core::color::RgbColor },
    PaletteCommand { command: crate::PaletteCommand },
    AdjacentDrawing { forward: bool },
    Drawings,
    Gallery { action: crate::GalleryAction, #[serde(skip)] dispatch_seq: Option<u64> },
    SelectDrawing { id: u64, close: bool },
    SdrRendition,
    SoftProofSetup,
    Histogram,
    Workspace { command: crate::WorkspaceCommand },
    SetFullscreen { fullscreen: bool },
    NewWindow,
    CloseWindow,
    OpenLink { link: crate::ApplicationLink },
    Document { request: crate::DocumentRequest },
    SaveSettings { settings: Box<Settings> },
    ExportKeymap { name: String, text: String },
    ImportKeymap,
    AddFont,
    UseDeviceFonts,
    LoadCredits,
    LoadSelectionModel,
    Paper { request: crate::paper_library::PaperRequest },
    BrushLibrary { request: crate::brush_pack::BrushLibraryHostRequest },
}

fn cursor_label(value: CursorShape, localizer: &Localizer) -> String {
    localizer.text(match value {
        CursorShape::Automatic => MessageId::SETTINGS_CURSOR_AUTOMATIC,
        CursorShape::None => MessageId::SETTINGS_NONE,
        CursorShape::Cross => MessageId::SETTINGS_CROSS,
        CursorShape::Triangle => MessageId::SETTINGS_TRIANGLE,
        CursorShape::Dot => MessageId::SETTINGS_DOT,
        CursorShape::SinglePixelDot => MessageId::SETTINGS_SINGLE_PIXEL_DOT,
        CursorShape::Sight => MessageId::SETTINGS_SIGHT,
        CursorShape::Tool => MessageId::SETTINGS_TOOL,
    }).to_string()
}
fn outline_label(value: BrushOutline, localizer: &Localizer) -> String {
    localizer.text(match value {
        BrushOutline::Always => MessageId::SETTINGS_BRUSH_OUTLINE_ALWAYS,
        BrushOutline::HideWhilePainting => MessageId::SETTINGS_BRUSH_OUTLINE_HIDE_WHILE_PAINTING,
        BrushOutline::Never => MessageId::SETTINGS_BRUSH_OUTLINE_NEVER,
    }).to_string()
}
fn zen_label(value: ZenIcon, localizer: &Localizer) -> String {
    localizer.text(match value {
        ZenIcon::LookingUp => MessageId::SETTINGS_LOOKING_UP,
        ZenIcon::FacingForward => MessageId::SETTINGS_FACING_FORWARD,
        ZenIcon::Bathing => MessageId::SETTINGS_BATHING,
        ZenIcon::Sleeping => MessageId::SETTINGS_SLEEPING,
    }).to_string()
}
pub(crate) fn accent_label(index: usize, localizer: &Localizer) -> String {
    localizer.text([MessageId::SETTINGS_BLUE, MessageId::SETTINGS_TEAL, MessageId::SETTINGS_GREEN, MessageId::SETTINGS_YELLOW, MessageId::SETTINGS_ORANGE, MessageId::SETTINGS_RED, MessageId::SETTINGS_PINK, MessageId::SETTINGS_PURPLE, MessageId::SETTINGS_SLATE][index]).to_string()
}
fn transparency_label(value: crate::Transparency, localizer: &Localizer) -> String {
    let index = crate::Transparency::CHOICES.iter().position(|choice| choice.0 == value).unwrap();
    localizer.text([MessageId::SETTINGS_OFF, MessageId::SETTINGS_LOW, MessageId::SETTINGS_MEDIUM, MessageId::SETTINGS_HIGH][index]).to_string()
}
pub fn build_version() -> String {
    version_label(layer_build_info::beta_version(), layer_build_info::revision(), cfg!(debug_assertions))
}
fn version_label(beta: &str, revision: &str, unoptimized: bool) -> String {
    layer_build_info::display_version(env!("CARGO_PKG_VERSION"), beta, revision, unoptimized)
}

fn preference_choice_search(kind: &PreferenceKind) -> String {
    match kind {
        PreferenceKind::Choice { options, .. } => options.join(" "),
        PreferenceKind::Swatches { swatches, .. } => swatches.iter().map(|swatch| swatch.label.as_str()).collect::<Vec<_>>().join(" "),
        _ => String::new(),
    }
}

fn row(id: PreferenceId, title: &str, description: &str, kind: PreferenceKind) -> PreferenceRow {
    PreferenceRow {
        id,
        title: title.into(),
        description: description.into(),
        kind,
        enabled: true,
        visible: true,
        reset: None,
    }
}
fn swatch_row(
    id: PreferenceId,
    title: &str,
    mut swatches: Vec<Swatch>,
    value: Option<HexColor>,
    placeholder: HexColor,
    inline: bool,
    localizer: &Localizer,
) -> PreferenceRow {
    let preset = value.and_then(|value| {
        swatches
            .iter()
            .position(|s| !s.value.is_empty() && s.color == Some(value))
    });
    swatches.push(Swatch {
        custom: true,
        ..Swatch::new(&localizer.text(MessageId::SETTINGS_CUSTOM), String::new(), value.filter(|_| preset.is_none()), Some("pencil"))
    });
    let selected = match (value, preset) {
        (None, _) => 0,
        (Some(_), Some(index)) => index,
        (Some(_), None) => swatches.len() - 1,
    };
    row(
        id,
        title,
        "",
        PreferenceKind::Swatches {
            selected: selected as u32,
            value: value.map(|c| c.to_string()).unwrap_or_default(),
            custom: value.unwrap_or(placeholder).to_string(),
            placeholder: placeholder.to_string(),
            inline,
            editing: swatches[selected].custom,
            swatches,
        },
    )
}
fn number(id: PreferenceId, title: &str, description: &str, settings: &Settings) -> PreferenceRow {
    let (control, value, _) = settings.numeric_field(id).unwrap();
    row(id, title, description, PreferenceKind::Number { value, control })
}
impl Settings {
    fn scroll_speed_control() -> NumericControl {
        NumericControl { mapping: crate::NumericMapping::Log, ..NumericControl::number(0.25, 4., 0.05, 2).unit("×") }
    }
    fn numeric_field(&self, id: PreferenceId) -> Option<(NumericControl, f32, MessageId)> {
        use PreferenceId::*;
        Some(match id {
            PanSpeed => (Self::scroll_speed_control(), self.pan_speed, MessageId::SETTINGS_SCROLL_PAN_SPEED),
            ZoomSpeed => (Self::scroll_speed_control(), self.zoom_speed, MessageId::SETTINGS_SCROLL_ZOOM_SPEED),
            PredictionHorizon => (NumericControl { kind: NumericKind::Slider, ..NumericControl::number(0., 64., 1., 0).unit("ms") }, self.prediction_ms, MessageId::SETTINGS_PREDICTION_AMOUNT),
            _ => return None,
        })
    }
    pub(crate) fn pages(&self, platform: Platform) -> Vec<PreferencePage> {
        self.localized_pages(platform, &Localizer::shared(UiLanguage::English))
    }
    pub(crate) fn localized_pages(&self, platform: Platform, localizer: &Localizer) -> Vec<PreferencePage> {
        let mut pages = self.raw_pages(platform, localizer);
        let defaults = Self::defaults_for(platform).raw_pages(platform, localizer);
        let rows = |pages: Vec<PreferencePage>| {
            pages
                .into_iter()
                .flat_map(|p| p.groups)
                .flat_map(|g| g.rows)
        };
        for (row, default) in pages
            .iter_mut()
            .flat_map(|p| &mut p.groups)
            .flat_map(|g| &mut g.rows)
            .zip(rows(defaults))
        {
            let Some(default_value) = default.kind.value() else {
                continue;
            };
            let value = default.kind.display_value(localizer);
            let shortcut = self.action_shortcut_localized(
                &UiAction::Preferences {
                    action: PreferenceAction::Reset { id: row.id },
                },
                platform,
                localizer,
            );
            row.reset = Some(PreferenceReset {
                label: localizer.text(MessageId::SETTINGS_RESET_TO_DEFAULT).to_string(),
                hint: if shortcut.is_empty() {
                    value.clone()
                } else {
                    let mut args = crate::localization::FluentArgs::new();
                    args.set("value", value.as_str());
                    args.set("shortcut", shortcut.as_str());
                    localizer.format(MessageId::SETTINGS_RESET_HINT, &args)
                },
                value,
                enabled: row.enabled && row.kind.value().as_ref() != Some(&default_value),
            });
            if let (PreferenceKind::Number { control, .. }, PreferenceValue::Number(value)) =
                (&mut row.kind, default_value)
            {
                control.default_value = Some(value as f64);
            }
        }
        pages
    }

    fn raw_pages(&self, platform: Platform, localizer: &Localizer) -> Vec<PreferencePage> {
        use PreferenceId::*;
        let mut input = vec![
            row(PenPressure, &localizer.text(MessageId::PRESSURE_TITLE), "", PreferenceKind::Action {
                label: localizer.text(MessageId::COMMON_ADJUST).to_string(),
                action: Box::new(UiAction::Invoke { command: CommandId::PenPressure }),
            }),
            row(PenTilt, &localizer.text(MessageId::TILT_TITLE), "", PreferenceKind::Action {
                label:localizer.text(MessageId::COMMON_ADJUST).to_string(),
                action:Box::new(UiAction::Invoke{command:CommandId::PenTilt}),
            }),
            row(
                Feedback,
                &localizer.text(MessageId::SETTINGS_ENABLE_STROKE_PREDICTION),
                &localizer.text(MessageId::SETTINGS_REDUCE_THE_GAP_BETWEEN_YOUR_PEN_AND_THE_STROKE),
                PreferenceKind::Switch {
                    active: self.feedback,
                },
            ),
            row(
                PlatformPrediction,
                &localizer.text(match platform {
                    Platform::Android => MessageId::SETTINGS_USE_ANDROID_STROKE_PREDICTION,
                    Platform::Ios => MessageId::SETTINGS_USE_IPADOS_STROKE_PREDICTION,
                    Platform::Web | Platform::WebApple => MessageId::SETTINGS_USE_BROWSER_STROKE_PREDICTION,
                    Platform::Windows => MessageId::SETTINGS_USE_WINDOWS_STROKE_PREDICTION,
                    Platform::Mac => MessageId::SETTINGS_USE_MACOS_STROKE_PREDICTION,
                    Platform::Gtk => MessageId::SETTINGS_USE_LINUX_STROKE_PREDICTION,
                }),
                "",
                PreferenceKind::Switch {
                    active: self.platform_prediction,
                },
            ),
            number(
                PredictionHorizon,
                &localizer.text(MessageId::SETTINGS_PREDICTION_AMOUNT),
                "",
                self,
            ),
        ];
        for r in &mut input {
            if matches!(r.id, PredictionHorizon | PlatformPrediction) {
                r.enabled = self.feedback;
            }
        }
        let mut groups = vec![
            vec![PreferenceGroup {
                title: localizer.text(MessageId::SETTINGS_INTERFACE).to_string(),
                rows: vec![
                    row(
                        Language,
                        &localizer.text(MessageId::SETTINGS_LANGUAGE),
                        "",
                        PreferenceKind::Choice {
                            presentation: ChoicePresentation::Dropdown,
                            icons: Vec::new(),
                            options: std::iter::once(localizer.text(MessageId::SETTINGS_LANGUAGE_SYSTEM).to_string())
                                .chain(SHIPPED_LANGUAGES.iter().map(|language| language.native_name().to_string())).collect(),
                            selected: match self.language {
                                LanguagePreference::System => 0,
                                LanguagePreference::Explicit(language) => SHIPPED_LANGUAGES.iter().position(|&candidate| candidate == language).map_or(0, |index| index as u32 + 1),
                            },
                        },
                    ),
                    row(
                        Theme,
                        &localizer.text(MessageId::SETTINGS_COLOR_THEME),
                        "",
                        PreferenceKind::Choice {
                            presentation: ChoicePresentation::Dropdown,
                            icons: Vec::new(),
                            options: vec![localizer.text(MessageId::SETTINGS_SYSTEM).to_string(), localizer.text(MessageId::SETTINGS_LIGHT).to_string(), localizer.text(MessageId::SETTINGS_DARK).to_string()],
                            selected: match self.theme {
                                None => 0,
                                Some(crate::Theme::Light) => 1,
                                Some(crate::Theme::Dark) => 2,
                            },
                        },
                    ),
                    row(
                        Transparency,
                        &localizer.text(MessageId::SETTINGS_PANEL_TRANSPARENCY),
                        "",
                        PreferenceKind::Choice {
                            presentation: ChoicePresentation::Circles {
                                alphas: crate::Transparency::CHOICES
                                    .map(|c| [false, true].map(|dark| c.0.surface_alpha(dark))),
                            },
                            options: crate::Transparency::CHOICES
                                .iter()
                                .map(|c| transparency_label(c.0, localizer))
                                .collect(),
                            icons: Vec::new(),
                            selected: crate::Transparency::CHOICES
                                .iter()
                                .position(|c| c.0 == self.transparency)
                                .unwrap() as u32,
                        },
                    ),
                    self.base_row(crate::Theme::Dark, localizer),
                    self.base_row(crate::Theme::Light, localizer),
                    self.accent_row(platform, localizer),
                ],
            }],
            vec![PreferenceGroup {
                title: localizer.text(MessageId::SHORTCUT_TOUCH_GESTURES).to_string(),
                rows: vec![
                    row(FingerDrawing, &localizer.text(MessageId::SETTINGS_FINGER_TOOL), "", PreferenceKind::Choice {
                        presentation: ChoicePresentation::IconDropdown,
                        options: crate::FingerDrawing::ALL.iter().map(|mode| mode.localized_label(localizer).to_string()).collect(),
                        icons: crate::FingerDrawing::ALL.iter().map(|mode| mode.icon().into()).collect(),
                        selected: crate::FingerDrawing::ALL.iter().position(|mode| *mode == self.finger_drawing).unwrap() as u32,
                    }),
                ],
            }, PreferenceGroup {
                title: localizer.text(MessageId::SETTINGS_PALM_REJECTION).to_string(),
                rows: vec![
                    row(IgnoreFingersOnControls, &localizer.text(MessageId::SETTINGS_IGNORE_FINGERS_ON_CONTROLS), "", PreferenceKind::Switch { active: self.ignore_fingers_on_controls }),
                    row(DrawingHand, &localizer.text(MessageId::SETTINGS_DRAWING_HAND), "", PreferenceKind::Choice {
                        presentation: ChoicePresentation::Dropdown,
                        options: crate::DrawingHand::ALL.iter().map(|hand| hand.localized_label(localizer).to_string()).collect(),
                        icons: Vec::new(),
                        selected: crate::DrawingHand::ALL.iter().position(|hand| *hand == self.drawing_hand).unwrap() as u32,
                    }),
                ],
            }, PreferenceGroup {
                title: localizer.text(MessageId::SETTINGS_NAVIGATION).to_string(),
                rows: vec![
                    row(RotateWithTwoFingers, &localizer.text(MessageId::SETTINGS_ROTATE_WITH_TWO_FINGERS), "", PreferenceKind::Switch { active: self.rotate_with_two_fingers }),
                    row(QuickPinchFit, &localizer.text(MessageId::SETTINGS_QUICK_PINCH_FIT), "", PreferenceKind::Switch { active: self.quick_pinch_fit }),
                    row(QuickPinchRestore, &localizer.text(MessageId::SETTINGS_QUICK_PINCH_RESTORE), "", PreferenceKind::Switch { active: self.quick_pinch_restore }),
                ],
            }],
            vec![
                PreferenceGroup {
                    title: localizer.text(MessageId::SETTINGS_POINTER).to_string(),
                    rows: vec![
                        row(
                            Cursor,
                            &localizer.text(MessageId::SETTINGS_CURSOR_SHAPE),
                            "",
                            PreferenceKind::Choice {
                                presentation: ChoicePresentation::IconDropdown,
                                options: CursorShape::CHOICES.iter().map(|&shape| cursor_label(shape, localizer)).collect(),
                                icons: CursorShape::CHOICES.iter().map(|shape| shape.icon().into()).collect(),
                                selected: CursorShape::CHOICES.iter().position(|&shape| shape == self.cursor_shape).unwrap() as u32,
                            },
                        ),
                        row(
                            BrushOutline,
                            &localizer.text(MessageId::SETTINGS_BRUSH_OUTLINE),
                            "",
                            PreferenceKind::Choice {
                                presentation: ChoicePresentation::IconDropdown,
                                options: crate::BrushOutline::CHOICES.iter().map(|&outline| outline_label(outline, localizer)).collect(),
                                icons: crate::BrushOutline::CHOICES.iter().map(|outline| outline.icon().into()).collect(),
                                selected: crate::BrushOutline::CHOICES.iter().position(|&outline| outline == self.brush_outline).unwrap() as u32,
                            },
                        ),
                    ],
                },
                PreferenceGroup {
                    title: localizer.text(MessageId::SETTINGS_PEN_RESPONSE).to_string(),
                    rows: input,
                },
                PreferenceGroup {
                    title: localizer.text(MessageId::SETTINGS_ERASER_END).to_string(),
                    rows: vec![
                        PreferenceRow {
                            visible: platform.pen_buttons(),
                            ..row(
                                EraserTool,
                                &localizer.text(MessageId::SETTINGS_TOOL),
                                &localizer.text(MessageId::SETTINGS_FLIP_THE_PEN_TO_USE_THIS_TOOL),
                                PreferenceKind::Choice {
                                    presentation: ChoicePresentation::Dropdown,
                                    options: std::iter::once(localizer.text(MessageId::SETTINGS_CURRENT_TOOL).to_string())
                                        .chain(crate::shortcuts::ERASER_END_TOOLS.iter().map(|c| c.localized_label(localizer).to_string()))
                                        .collect(),
                                    icons: Vec::new(),
                                    selected: self.eraser_end.tool.map_or(0, |tool| {
                                        1 + crate::shortcuts::ERASER_END_TOOLS.iter().position(|c| *c == tool).unwrap_or(0) as u32
                                    }),
                                },
                            )
                        },
                        PreferenceRow {
                            visible: platform.pen_buttons() && self.eraser_end.tool != Some(CommandId::Eraser),
                            ..row(
                                EraserErase,
                                &localizer.text(MessageId::SETTINGS_PAINT_WITH_TRANSPARENCY),
                                &localizer.text(MessageId::SETTINGS_ERASE_WITH_THE_TOOL_S_BRUSH),
                                PreferenceKind::Switch { active: self.eraser_end.erase },
                            )
                        },
                    ],
                },
                PreferenceGroup {
                    title: localizer.text(MessageId::SETTINGS_NAVIGATION).to_string(),
                    rows: vec![
                        row(WheelBehavior, &localizer.text(MessageId::SETTINGS_MOUSE_WHEEL), "", PreferenceKind::Choice {
                            options: [MessageId::SETTINGS_WHEEL_PAN, MessageId::SETTINGS_WHEEL_ZOOM].into_iter().map(|id| localizer.text(id).to_string()).collect(),
                            selected: u32::from(self.wheel_zoom), icons: Vec::new(), presentation: ChoicePresentation::Dropdown,
                        }),
                        number(PanSpeed, &localizer.text(MessageId::SETTINGS_SCROLL_PAN_SPEED), "", self),
                        number(ZoomSpeed, &localizer.text(MessageId::SETTINGS_SCROLL_ZOOM_SPEED), "", self),
                    ],
                },
            ],
            Vec::new(),
            Vec::new(),
            vec![PreferenceGroup {
                title: localizer.text(MessageId::COMMON_APP_NAME).to_string(),
                rows: vec![
                    row(
                        Version,
                        &localizer.text(MessageId::SETTINGS_VERSION),
                        "",
                        PreferenceKind::Info {
                            value: build_version(),
                        },
                    ),
                    row(
                        License,
                        &localizer.text(MessageId::SETTINGS_APPLICATION_LICENSE),
                        "",
                        PreferenceKind::Info {
                            value: env!("CARGO_PKG_LICENSE").into(),
                        },
                    ),
                    row(
                        Renderer,
                        &localizer.text(MessageId::SETTINGS_CANVAS_RENDERING),
                        "",
                        PreferenceKind::Info {
                            value: localizer.text(match platform {
                                Platform::Gtk => MessageId::SETTINGS_VULKAN_WAYLAND,
                                Platform::Web | Platform::WebApple => MessageId::SETTINGS_WEBGPU,
                                Platform::Windows => MessageId::SETTINGS_DIRECT3D_12,
                                _ => MessageId::SETTINGS_NATIVE_GPU,
                })
                            .to_string(),
                        },
                    ),
                    row(
                        Website,
                        &localizer.text(MessageId::SETTINGS_WEBSITE),
                        "",
                        PreferenceKind::Link {
                            label: crate::ApplicationLink::Website.display().into(),
                            url: crate::ApplicationLink::Website.url().into(),
                            link: crate::ApplicationLink::Website,
                        },
                    ),
                    row(
                        SourceCode,
                        &localizer.text(MessageId::SETTINGS_SOURCE_CODE),
                        "",
                        PreferenceKind::Link {
                            label: crate::ApplicationLink::SourceCode.display().into(),
                            url: crate::ApplicationLink::SourceCode.url().into(),
                            link: crate::ApplicationLink::SourceCode,
                        },
                    ),
                    row(
                        Dedication,
                        &localizer.text(MessageId::SETTINGS_INSPIRED_BY),
                        "",
                        PreferenceKind::Info {
                            value: "Nagu".into(),
                        },
                    ),
                    row(
                        Credits,
                        &localizer.text(MessageId::SETTINGS_CREDITS),
                        "",
                        PreferenceKind::Next {
                            action: Box::new(UiAction::Preferences {
                                action: PreferenceAction::OpenCredits,
                            }),
                        },
                    ),
                ],
            }],
        ];
        groups[0].push(PreferenceGroup {
            title: CommandId::ZenMode.localized_label(localizer).to_string(),
            rows: vec![
                row(
                    PreferenceId::ZenShowCapy,
                    &localizer.text(MessageId::SETTINGS_SHOW_CAPY_IN_ZEN_MODE),
                    "",
                    PreferenceKind::Switch {
                        active: self.zen_show_capy,
                    },
                ),
                row(
                    PreferenceId::ZenIcon,
                    &localizer.text(MessageId::SETTINGS_BUTTON_ICON),
                    "",
                    PreferenceKind::Choice {
                        presentation: ChoicePresentation::ImageTiles { columns: 4 },
                        options: crate::ZenIcon::CHOICES.iter().map(|c| zen_label(c.0, localizer)).collect(),
                        icons: crate::ZenIcon::CHOICES
                            .iter()
                            .map(|c| c.0.icon().into())
                            .collect(),
                        selected: crate::ZenIcon::CHOICES
                            .iter()
                            .position(|c| c.0 == self.zen_icon)
                            .unwrap() as u32,
                    },
                ),
            ],
        });
        let mut color = self.color_groups(localizer);
        color.push(PreferenceGroup {
            title: localizer.text(MessageId::SETTINGS_LAYERS).to_string(),
            rows: vec![row(
                PassThroughGroups,
                &localizer.text(MessageId::SETTINGS_USE_PASS_THROUGH_FOR_NEW_GROUPS),
                &localizer.text(MessageId::SETTINGS_GROUPED_LAYERS_BLEND_WITH_THE_LAYERS_BELOW_THE_GROUP),
                PreferenceKind::Switch { active: self.pass_through_groups },
            )],
        });
        groups.insert(1, color);
        SettingsPage::ALL
            .into_iter()
            .zip(groups)
            .map(|(id, mut groups)| {
                if !platform.touch_gestures() {
                    for group in &mut groups {
                        group.rows.retain(|row| !matches!(row.id, PreferenceId::FingerDrawing | PreferenceId::IgnoreFingersOnControls | PreferenceId::DrawingHand));
                    }
                    groups.retain(|group| !group.rows.is_empty());
                }
                if id == SettingsPage::Input && platform.pen_buttons() {
                    groups.insert(groups.len() - 1, PreferenceGroup {
                        title: localizer.text(MessageId::SHORTCUT_PEN_BUTTONS).to_string(),
                        rows: Vec::new(),
                    });
                }
                PreferencePage { id, title: id.localized_title(localizer), icon: id.icon().into(), groups }
            })
            .collect()
    }
    fn accent_row(&self, platform: Platform, localizer: &Localizer) -> PreferenceRow {
        let presets = platform
            .system_accent()
            .then(|| Swatch::new(&localizer.text(MessageId::SETTINGS_SYSTEM), String::new(), Some(DEFAULT_ACCENT), Some("appearance")))
            .into_iter()
            .chain(ACCENTS.iter().enumerate().map(|(index, &(_, color))| {
                Swatch::new(&accent_label(index, localizer), color.to_string(), Some(color), None)
            }))
            .collect();
        swatch_row(
            PreferenceId::Accent,
            &localizer.text(MessageId::SETTINGS_ACCENT_COLOR),
            presets,
            self.accent,
            DEFAULT_ACCENT,
            false,
            localizer,
        )
    }
    fn base_row(&self, theme: crate::Theme, localizer: &Localizer) -> PreferenceRow {
        let (id, title, value) = match theme {
            crate::Theme::Dark => (PreferenceId::DarkBase, localizer.text(MessageId::SETTINGS_DARK_THEME_BASE_COLOR), self.dark_base),
            crate::Theme::Light => (PreferenceId::LightBase, localizer.text(MessageId::SETTINGS_LIGHT_THEME_BASE_COLOR), self.light_base),
        };
        let presets = theme
            .base_choices()
            .iter()
            .map(|&c| Swatch::new(&c.to_string(), c.to_string(), Some(c), None))
            .collect();
        swatch_row(id, &title, presets, Some(value), theme.default_base(), true, localizer)
    }
    #[cfg(test)]
    pub(crate) fn field(&self, id: PreferenceId, platform: Platform) -> Result<PreferenceRow, String> {
        self.localized_field(id, platform, &Localizer::shared(UiLanguage::English))
    }
    pub(crate) fn localized_field(&self, id: PreferenceId, platform: Platform, localizer: &Localizer) -> Result<PreferenceRow, String> {
        self.localized_pages(platform, localizer)
            .into_iter()
            .flat_map(|p| p.groups)
            .flat_map(|g| g.rows)
            .find(|r| r.id == id)
            .ok_or_else(|| localizer.text(MessageId::SETTINGS_THIS_SETTING_ISN_T_AVAILABLE_ON_THIS_DEVICE).to_string())
    }
    #[cfg(test)]
    fn edit(
        &mut self,
        id: PreferenceId,
        value: PreferenceValue,
        platform: Platform,
    ) -> Result<(), String> {
        self.localized_edit(id, value, platform, &Localizer::shared(UiLanguage::English))
    }
    fn localized_edit(&mut self, id: PreferenceId, value: PreferenceValue, platform: Platform, localizer: &Localizer) -> Result<(), String> {
        let field = self.localized_field(id, platform, localizer)?;
        if !field.enabled {
            return Err(localizer.text(MessageId::SETTINGS_ENABLE_STROKE_PREDICTION_TO_CHANGE_THIS_SETTING).to_string());
        }
        let value = match (&field.kind, value) {
            (PreferenceKind::Number { .. }, PreferenceValue::Text(text))
                if text.trim().is_empty() =>
            {
                self.default_value(id, platform)?
            }
            (PreferenceKind::Swatches { .. }, PreferenceValue::Text(text))
                if text.trim().is_empty() =>
            {
                self.default_value(id, platform)?
            }
            (PreferenceKind::Number { .. }, PreferenceValue::Text(text)) => PreferenceValue::Number(crate::numeric::parse_numeric_text(&text).map_err(|reason| reason.message(localizer))?),
            (_, value) => value,
        };
        use PreferenceId::*;
        match (&field.kind, &value) {
            (PreferenceKind::Number { control, .. }, _) => {
                control.validate(value.number().ok_or_else(|| localizer.text(MessageId::SETTINGS_EXPECTED_A_NUMBER).to_string())?, self.numeric_field(id).unwrap().2)
                    .map_err(|reason| reason.message(localizer))?
            }
            (PreferenceKind::Choice { options, .. }, _)
                if value.choice().is_some_and(|v| (v as usize) < options.len()) => {}
            (PreferenceKind::Switch { .. }, PreferenceValue::Bool(_)) => {}
            (PreferenceKind::Swatches { .. }, PreferenceValue::Text(text)) => {
                if !text.trim().is_empty() {
                    HexColor::try_from(text.trim().to_owned()).map_err(|_| localizer.text(MessageId::SETTINGS_INVALID_COLOR).to_string())?;
                }
            }
            _ => return Err(localizer.text(MessageId::SETTINGS_INVALID_SETTING_VALUE).to_string()),
        }
        let n = value.number().unwrap_or(0.0);
        match id {
            PhotoDepth | MissingProfile => self.edit_color(id, value.choice().unwrap()),
            Language => {
                self.language = match value.choice().unwrap() {
                    0 => LanguagePreference::System,
                    index => LanguagePreference::Explicit(SHIPPED_LANGUAGES[index as usize - 1]),
                }
            }
            Theme => {
                self.theme = match value.choice().unwrap() {
                    1 => Some(crate::Theme::Light),
                    2 => Some(crate::Theme::Dark),
                    _ => None,
                }
            }
            Transparency => {
                self.transparency = crate::Transparency::CHOICES[value.choice().unwrap() as usize].0
            }
            Cursor => self.cursor_shape = CursorShape::CHOICES[value.choice().unwrap() as usize],
            BrushOutline => self.brush_outline = crate::BrushOutline::CHOICES[value.choice().unwrap() as usize],
            FingerDrawing => self.finger_drawing = crate::FingerDrawing::ALL[value.choice().unwrap() as usize],
            IgnoreFingersOnControls => self.ignore_fingers_on_controls = matches!(value, PreferenceValue::Bool(true)),
            DrawingHand => self.drawing_hand = crate::DrawingHand::ALL[value.choice().unwrap() as usize],
            ZenIcon => self.zen_icon = crate::ZenIcon::CHOICES[value.choice().unwrap() as usize].0,
            ZenShowCapy => self.zen_show_capy = matches!(value, PreferenceValue::Bool(true)),
            DarkBase | LightBase => {
                let PreferenceValue::Text(text) = value else {
                    unreachable!()
                };
                let color = HexColor::try_from(text.trim().to_owned()).map_err(|_| localizer.text(MessageId::SETTINGS_INVALID_COLOR).to_string())?;
                if id == DarkBase {
                    self.dark_base = color;
                } else {
                    self.light_base = color;
                }
            }
            Accent => {
                let PreferenceValue::Text(text) = value else {
                    unreachable!()
                };
                self.accent = match text.trim() {
                    "" => None,
                    text => Some(HexColor::try_from(text.to_owned())?),
                }
                .filter(|color| platform.system_accent() || *color != DEFAULT_ACCENT);
            }
            PanSpeed => self.pan_speed = n,
            ZoomSpeed => self.zoom_speed = n,
            WheelBehavior => self.wheel_zoom = value.choice().unwrap() == 1,
            RotateWithTwoFingers => self.rotate_with_two_fingers = matches!(value, PreferenceValue::Bool(true)),
            QuickPinchFit => self.quick_pinch_fit = matches!(value, PreferenceValue::Bool(true)),
            QuickPinchRestore => self.quick_pinch_restore = matches!(value, PreferenceValue::Bool(true)),
            PassThroughGroups => {
                self.pass_through_groups = matches!(value, PreferenceValue::Bool(true))
            }
            PredictionHorizon => self.prediction_ms = n,
            Feedback => self.feedback = matches!(value, PreferenceValue::Bool(true)),
            PlatformPrediction => {
                self.platform_prediction = matches!(value, PreferenceValue::Bool(true))
            }
            EraserTool => {
                self.eraser_end.tool = match value.choice().unwrap() {
                    0 => None,
                    index => Some(crate::shortcuts::ERASER_END_TOOLS[index as usize - 1]),
                }
            }
            EraserErase => self.eraser_end.erase = matches!(value, PreferenceValue::Bool(true)),
            PenPressure | PenTilt | Version | License | Renderer | Website | SourceCode | Dedication | Credits => {
                return Err(localizer.text(MessageId::SETTINGS_THIS_INFORMATION_IS_READ_ONLY).to_string());
            }
        }
        Ok(())
    }

    fn default_value(
        &self,
        id: PreferenceId,
        platform: Platform,
    ) -> Result<PreferenceValue, String> {
        Self::defaults_for(platform)
            .raw_pages(platform, &Localizer::shared(UiLanguage::English))
            .into_iter()
            .flat_map(|p| p.groups)
            .flat_map(|g| g.rows)
            .find(|r| r.id == id)
            .and_then(|r| r.kind.value())
            .ok_or_else(|| "This setting cannot be reset.".into())
    }
}
fn reset_binding(settings: &mut Settings, id: &str, platform: Platform, localizer: &Localizer) -> Result<(), String> {
    if let Some(menu_id) = crate::parse_quick_menu_action_id(id) {
        if !settings.effective_quick_menus().iter().any(|m| m.id == menu_id) {
            return Err(localizer.text(MessageId::SETTINGS_UNKNOWN_SHORTCUT_ACTION).to_string());
        }
        let defaults = settings.quick_menu_default_keys(menu_id, platform);
        let mut candidate = settings.clone();
        candidate.edit_quick_menu_openers(menu_id, platform, |openers| {
            openers.retain(|o| !matches!(o, crate::QuickMenuOpener::Key { .. }));
            for chord in &defaults {
                let opener = crate::QuickMenuOpener::Key { chord: chord.clone() };
                if !openers.contains(&opener) {
                    openers.insert(0, opener);
                }
            }
            true
        })?;
        for chord in &defaults {
            if let Some(conflict) = candidate.conflict_localized(id, chord, platform, localizer) {
                let mut args = crate::localization::FluentArgs::new();
                args.set("action", conflict.label.resolve(localizer));
                return Err(localizer.format(MessageId::SETTINGS_REMOVE_SHORTCUT_FIRST, &args));
            }
        }
        *settings = candidate;
        return Ok(());
    }
    if !crate::shortcuts::definitions(platform).iter().any(|(d, _)| d.id == id) {
        return Err(localizer.text(MessageId::SETTINGS_UNKNOWN_SHORTCUT_ACTION).to_string());
    }
    let mut candidate = settings.clone();
    candidate.shortcuts.remove(id);
    for chord in candidate.base_keys(id) {
        if let Some(conflict) = candidate
            .conflict_localized(id, &chord, platform, localizer)
            .filter(|c| settings.shortcuts.contains_key(&c.id) || crate::parse_quick_menu_action_id(&c.id).is_some())
        {
            return Err({ let mut args = crate::localization::FluentArgs::new(); args.set("action", conflict.label.resolve(localizer)); localizer.format(MessageId::SETTINGS_REMOVE_SHORTCUT_FIRST, &args) });
        }
    }
    *settings = candidate;
    Ok(())
}
impl PreferencesState {
    pub(crate) fn set_error(&mut self, id: MessageId, localizer: &Localizer) {
        self.error_source = Some(PreferenceErrorSource::Message(id));
        self.error = Some(localizer.text(id).to_string());
    }
    pub(crate) fn set_localization(&mut self, settings: &Settings, platform: Platform, localizer: &Localizer) {
        if let Some(source) = &self.error_source {
            self.error = source.message(platform, localizer);
        }
        self.refresh_capture(settings, platform, localizer);
        if let Some(key) = &self.shortcut_page.key {
            self.shortcut_query = key.localized_label(platform, localizer);
        }
        if let Some(import) = &mut self.keymap_import {
            import.set_localization(localizer);
        }
    }
    pub(crate) fn reconcile_quick_menu(&mut self, settings: &Settings) {
        let menus = settings.effective_quick_menus();
        if let Some(crate::QuickMenuPickerMode::AddTab { menu }) = self.quick_menu_picker
            && !menus.iter().any(|m| m.id == menu)
        {
            self.quick_menu_picker = None;
        }
        if let Some(id) = self.quick_menu_editor
            && !menus.iter().any(|m| m.id == id)
        {
            self.quick_menu_editor = None;
            if self.capture.as_ref().is_some_and(|c| c.id == crate::quick_menu_action_id(id)) {
                self.clear_quick_menu_opener_capture();
            } else {
                self.pending_quick_menu_opener = None;
                self.replacing_quick_menu_opener = None;
                self.quick_menu_opener_message = None;
                self.quick_menu_opener_while_held = false;
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn view(
        &self,
        settings: &Settings,
        layout: &crate::DockLayout,
        platform: Platform,
        platform_prediction_available: bool,
        system_accent: Option<HexColor>,
        drawing_open: bool,
        localizer: &Localizer,
    ) -> PreferencesView {
        let query = crate::search::normalize(self.query.trim());
        let mut pages = settings.localized_pages(platform, localizer);
        if self.pencil_settings.is_some()
            && let Some(input) = pages.iter_mut().find(|page| page.id == SettingsPage::Input)
        {
            let at = input.groups.len().saturating_sub(1);
            input.groups.insert(at, PreferenceGroup {
                title: localizer.text(MessageId::SHORTCUT_APPLE_PENCIL).to_string(),
                rows: Vec::new(),
            });
        }
        let canonical_pages = settings.pages(platform);
        for row in pages
            .iter_mut()
            .flat_map(|p| &mut p.groups)
            .flat_map(|g| &mut g.rows)
        {
            if row.id == PreferenceId::PlatformPrediction && !platform_prediction_available {
                row.enabled = false;
                row.kind = PreferenceKind::Switch { active: false };
            }
            if row.id == PreferenceId::PredictionHorizon
                && platform_prediction_available
                && settings.platform_prediction
            {
                row.enabled = false;
                row.visible = platform != Platform::Ios;
            }
            if !row.enabled
                && let Some(reset) = &mut row.reset
            {
                reset.enabled = false;
            }
            if let PreferenceKind::Swatches {
                swatches,
                value,
                custom,
                editing,
                ..
            } = &mut row.kind
            {
                *editing |= self.custom_swatch == Some(row.id);
                let system = system_accent.unwrap_or(DEFAULT_ACCENT);
                for swatch in swatches.iter_mut().filter(|s| !s.custom && s.value.is_empty()) {
                    swatch.color = Some(system);
                    swatch.foreground = Some(system.contrasting());
                }
                if value.is_empty() {
                    *custom = system.to_string();
                }
            }
        }
        let mut search_results = Vec::new();
        for page in &pages {
            for group in &page.groups {
                for row in &group.rows {
                    let value = match &row.kind {
                        PreferenceKind::Info { value } => value.as_str(),
                        PreferenceKind::Link { url, .. } => url.as_str(),
                        _ => "",
                    };
                    let (canonical_group, canonical) = canonical_pages.iter().flat_map(|page| &page.groups)
                        .find_map(|group| group.rows.iter().find(|candidate| candidate.id == row.id).map(|row| (group, row))).unwrap();
                    if row.visible
                        && !query.is_empty()
                        && crate::search::normalize(&format!(
                            "{} {} {} {} {} {} {} {} {} {} {}",
                            page.title, group.title, row.title, row.description, value,
                            page.id.title(), canonical_group.title, canonical.title, canonical.description,
                            preference_choice_search(&row.kind), preference_choice_search(&canonical.kind)
                        ))
                        .contains(&query)
                    {
                        search_results.push(PreferenceSearchResult {
                            title: row.title.clone(),
                            description: page.title.clone(),
                            action: PreferenceAction::Reveal { id: row.id },
                        });
                    }
                }
            }
        }
        let shortcuts = crate::shortcut_page::rows_localized(settings, platform, self.pencil_settings, &self.shortcut_page, &self.shortcut_query, localizer);
        let shortcut_page = crate::shortcut_page::view_localized(settings, platform, self.pencil_settings, &self.shortcut_page, &self.shortcut_query, &shortcuts, localizer);
        let english = Localizer::shared(UiLanguage::English);
        let canonical_shortcuts = if query.is_empty() || localizer.language() == UiLanguage::English { Vec::new() } else {
            crate::shortcut_page::rows_localized(settings, platform, self.pencil_settings, &self.shortcut_page, &self.shortcut_query, &english)
        };
        let canonical_by_id: std::collections::BTreeMap<_, _> = canonical_shortcuts.iter().map(|row| (row.id.as_str(), row)).collect();
        let canonical_triggers = if query.is_empty() || localizer.language() == UiLanguage::English { Vec::new() } else {
            crate::shortcut_page::trigger_rows(settings, platform, self.pencil_settings, &english)
        };
        let qm_page_title = SettingsPage::QuickMenus.localized_title(localizer);
        let qm_english_title = SettingsPage::QuickMenus.title();
        let qm_menus = settings.effective_quick_menus();
        let english_qm_menus = if query.is_empty() || localizer.language() == UiLanguage::English {
            std::borrow::Cow::Borrowed(&[][..])
        } else {
            settings.effective_quick_menus()
        };
        if !query.is_empty() {
            for menu in qm_menus.iter() {
                let english_menu = english_qm_menus.iter().find(|m| m.id == menu.id).unwrap_or(menu);
                let openers = settings.format_quick_menu_openers(menu, platform, localizer);
                let hay = format!(
                    "{qm_page_title} {qm_english_title} {} {} {openers}",
                    menu.row_title(localizer),
                    english_menu.row_title(&english),
                );
                if crate::search::normalize(&hay).contains(&query) {
                    search_results.push(PreferenceSearchResult {
                        title: menu.row_title(localizer),
                        description: qm_page_title.clone(),
                        action: PreferenceAction::EditQuickMenu { menu: menu.id },
                    });
                }
            }
        }
        let editing_qm = self
            .quick_menu_editor
            .filter(|id| qm_menus.iter().any(|m| m.id == *id));
        let picker_mode = self.quick_menu_picker.filter(|mode| match mode {
            crate::QuickMenuPickerMode::NewMenu => true,
            crate::QuickMenuPickerMode::AddTab { menu } => qm_menus.iter().any(|m| m.id == *menu),
        });
        let adding_qm_opener = editing_qm.is_some_and(|id| {
            self.editing_shortcut.is_none()
                && self.capture.as_ref().is_some_and(|c| c.id == crate::quick_menu_action_id(id))
        });
        let opener_capture = adding_qm_opener.then_some(crate::quick_menus::QuickMenuOpenerCapture {
            replacing: self.replacing_quick_menu_opener.as_ref(),
            pending: self.pending_quick_menu_opener.as_ref(),
            message: self.quick_menu_opener_message.as_deref(),
            while_held: self.quick_menu_opener_while_held,
        });
        let highlight = self
            .quick_menu_highlight
            .as_ref()
            .map(|(token, target)| (*token, target));
        let quick_menus = settings.quick_menus_page_view(
            layout,
            editing_qm,
            picker_mode,
            opener_capture,
            highlight,
            drawing_open,
            platform,
            self.pencil_settings,
            localizer,
        );
        let shortcuts_name = format!("{} {} keyboard shortcuts", SettingsPage::Shortcuts.localized_title(localizer), localizer.text(MessageId::COMMAND_KEYBOARD_SHORTCUTS));
        for trigger in &shortcut_page.triggers {
            let canonical = canonical_triggers.iter().find(|row| row.id == trigger.id).unwrap_or(trigger);
            if !query.is_empty() && crate::search::normalize(&format!("{shortcuts_name} {} {} {} {} {} {} {} {}", trigger.section, trigger.label, trigger.action, trigger.detail,
                canonical.section, canonical.label, canonical.action, canonical.detail)).contains(&query) {
                search_results.push(PreferenceSearchResult {
                    title: trigger.label.clone(),
                    description: trigger.page.localized_title(localizer),
                    action: PreferenceAction::Page { page: trigger.page },
                });
            }
        }
        for row in &shortcuts {
            let canonical = canonical_by_id.get(row.id.as_str()).copied().unwrap_or(row);
            if !query.is_empty()
                && crate::search::normalize(&format!(
                    "{shortcuts_name} {} {} {} {} {} {} {} {} {}",
                    row.group, row.label, row.shortcut, row.detail,
                    canonical.group, canonical.label, canonical.shortcut, canonical.subgroup, canonical.detail
                ))
                .contains(&query)
            {
                search_results.push(PreferenceSearchResult {
                    title: row.label.clone(),
                    description: SettingsPage::Shortcuts.localized_title(localizer),
                    action: PreferenceAction::EditShortcut { id: row.id.clone() },
                });
            }
        }
        let shortcut_editor = self.editing_shortcut.as_ref().and_then(|id| {
            let row = shortcuts.iter().find(|r| &r.id == id)?;
            let quick_menu = crate::parse_quick_menu_action_id(id);
            let current_keys = match quick_menu {
                Some(menu_id) => settings.quick_menu_keys(menu_id, platform),
                None => settings.keys(id),
            };
            let bindings: Vec<_> = current_keys
                .iter()
                .map(|k| k.localized_label(platform, localizer))
                .collect();
            let (scope, overlaps) = settings.shortcut_scope_localized(id, platform, localizer);
            let default_keys = match quick_menu {
                Some(menu_id) => settings.quick_menu_default_keys(menu_id, platform),
                None => settings.base_keys(id),
            };
            let defaults: Vec<_> = default_keys.iter().map(|k| k.localized_label(platform, localizer)).collect();
            let caption = std::iter::once(crate::keymaps::shortcut_default_caption(localizer, &defaults)).chain(overlaps.iter().cloned())
                .collect::<Vec<_>>().join("\n");
            let source = if quick_menu.is_some() {
                if row.modified {
                    localizer.text(MessageId::SETTINGS_CUSTOM).to_string()
                } else {
                    localizer.text(MessageId::SETTINGS_CAPYCANVAS_DEFAULT).to_string()
                }
            } else if settings.shortcuts.contains_key(id) {
                localizer.text(MessageId::SETTINGS_CUSTOM).to_string()
            } else if settings.keymap_preset().is_some_and(|p| p.keys_for(id).is_some()) {
                settings.keymap_preset().unwrap().preset.title.into()
            } else {
                localizer.text(MessageId::SETTINGS_CAPYCANVAS_DEFAULT).to_string()
            };
            Some(ShortcutEditor {
                dialog: crate::DialogIntent::editor(Some(crate::DialogPrimary::Close)),
                id: id.clone(),
                label: row.label.clone(),
                description: CommandId::ALL
                    .into_iter()
                    .find(|c| c.shortcut_id() == *id)
                    .map(|command| crate::customization::tool_choice_localized(crate::ToolbarControl::Command { command }, localizer).description)
                    .or_else(|| (!row.subgroup.is_empty()).then(|| { let mut args = crate::localization::FluentArgs::new(); args.set("tool", row.subgroup.as_str()); localizer.format(MessageId::SETTINGS_BRUSH_FOR_TOOL, &args) }))
                    .or_else(|| (!row.detail.is_empty()).then(|| row.detail.clone()))
                    .unwrap_or_else(|| row.group.clone()),
                group: row.group.clone(),
                scope,
                source,
                overlaps,
                can_add: bindings.len() < crate::shortcuts::MAX_SHORTCUTS,
                bindings,
                keys: current_keys.iter().map(|k| k.localized_label_parts(platform, localizer)).collect(),
                gestures: row.gestures.clone(),
                defaults,
                caption,
                modified: row.modified,
            })
        });
        let modifier_editor = self.modifier_editor.as_ref().map(|(key, per_tool)|
            crate::shortcut_page::modifier_editor_localized(settings, platform, key, *per_tool, localizer));
        let pen_button_editor = self.pen_editor.as_ref().and_then(|(trigger, per_tool)|
            crate::shortcut_page::pen_editor_localized(settings, platform, trigger, *per_tool, localizer));
        let credits = (self.page == SettingsPage::About && self.credits_open && !(self.has_query() && !self.page_requested))
            .then(|| crate::CreditsPageView::build(&self.credits, &self.credits_query, self.credits_selected.as_ref(), localizer));
        let mut navigation = PreferencesNavigation { subpage: self.subpage(), shortcuts: vec![PreferencesRoute::Root], input: vec![PreferencesRoute::Root],
            quick_menus: vec![PreferencesRoute::Root], about: vec![PreferencesRoute::Root],
            title: None, back: self.page_requested.then_some(PreferenceAction::PageList) };
        if shortcut_page.category.is_some() { navigation.shortcuts.push(PreferencesRoute::Category); }
        if modifier_editor.is_some() { navigation.shortcuts.push(PreferencesRoute::Modifier); }
        if pen_button_editor.is_some() { navigation.input.push(PreferencesRoute::Pen); }
        if quick_menus.detail.is_some() { navigation.quick_menus.push(PreferencesRoute::QuickMenu); }
        if quick_menus.picker.is_some() { navigation.quick_menus.push(PreferencesRoute::QuickMenuPicker); }
        if quick_menus.opener_page.is_some() { navigation.quick_menus.push(PreferencesRoute::QuickMenuOpener); }
        if self.credits_open { navigation.about.push(PreferencesRoute::Credits); }
        if credits.as_ref().is_some_and(|c| c.detail.is_some()) { navigation.about.push(PreferencesRoute::CreditDetail); }
        match self.page {
            SettingsPage::Shortcuts => {
                if let Some(editor) = &modifier_editor { navigation.title = Some(editor.label.clone()); navigation.back = Some(PreferenceAction::CloseModifierKey); }
                else if let Some(category) = &shortcut_page.category {
                    navigation.title = shortcut_page.categories.iter().find(|c| &c.id == category).map(|c| c.label.clone());
                    navigation.back = Some(PreferenceAction::ShortcutCategory { id: None });
                }
            }
            SettingsPage::Input => if let Some(editor) = &pen_button_editor { navigation.title = Some(editor.label.clone()); navigation.back = Some(PreferenceAction::ClosePenButton); },
            SettingsPage::QuickMenus => {
                if let Some(opener) = &quick_menus.opener_page {
                    navigation.title = Some(opener.title.clone());
                    navigation.back = Some(PreferenceAction::CancelShortcut);
                } else if let Some(picker) = &quick_menus.picker {
                    navigation.title = Some(picker.title.clone());
                    navigation.back = Some(PreferenceAction::CloseQuickMenuPicker);
                } else if let Some(detail) = &quick_menus.detail {
                    navigation.title = Some(detail.title.clone());
                    navigation.back = Some(PreferenceAction::CloseQuickMenu);
                }
            }
            SettingsPage::About => if let Some(credits_view) = &credits {
                if let Some(detail) = &credits_view.detail {
                    navigation.title = Some(detail.title.clone());
                    navigation.back = Some(PreferenceAction::CloseCredit);
                } else {
                    navigation.title = Some(credits_view.title.clone());
                    navigation.back = Some(PreferenceAction::CloseCredits);
                }
            },
            _ => {}
        }
        let capture = self.capture.clone().map(|mut c| {
            if self.error.is_some() {
                c.error = self.error.clone();
            }
            c.notice = c.error.clone().unwrap_or_else(|| {
                if c.existing {
                    return localizer.text(MessageId::SETTINGS_ALREADY_A_MODIFIER_KEY).to_string();
                }
                c.conflict.as_ref().map_or_else(String::new, |label| {
                    { let mut args = crate::localization::FluentArgs::new(); args.set("action", label.as_str()); localizer.format(MessageId::SETTINGS_USED_BY, &args) }
                })
            });
            c
        });
        PreferencesView {
            dialog: crate::DialogIntent::editor(Some(crate::DialogPrimary::Close)),
            navigation,
            title: localizer.text(MessageId::SETTINGS_TITLE).to_string(),
            close_label: localizer.text(MessageId::SETTINGS_CLOSE).to_string(),
            copy_label: localizer.text(MessageId::COMMAND_COPY).to_string(),
            copied_label: localizer.text(MessageId::NATIVE_COLOR_COPIED).to_string(),
            search_label: localizer.text(MessageId::SETTINGS_SEARCH).to_string(),
            search_placeholder: localizer.text(MessageId::SETTINGS_SEARCH_PLACEHOLDER).to_string(),
            clear_search_label: localizer.text(MessageId::SETTINGS_CLEAR_SEARCH).to_string(),
            no_results: localizer.text(MessageId::SETTINGS_NO_RESULTS).to_string(),
            results_title: localizer.text(MessageId::SETTINGS_SEARCH_RESULTS).to_string(),
            text_edit_menu: crate::shortcuts::text_edit_menu_localized(platform, localizer),
            empty: !query.is_empty() && search_results.is_empty(),
            pages,
            page: self.page,
            page_requested: self.page_requested,
            reveal: self.reveal,
            query: self.query.clone(),
            searching: self.searching,
            showing_results: self.has_query() && !self.page_requested,
            search_choice: self.search_choice,
            search_results: search_results.into_iter().enumerate().map(|(index, result)| PreferenceSearchResult {
                action: PreferenceAction::OpenResult { index, action: Box::new(result.action) }, ..result
            }).collect(),
            custom_swatch: self.custom_swatch,
            shortcut_query: self.shortcut_query.clone(),
            shortcut_editor,
            modifier_editor,
            pen_button_editor,
            shortcut_page,
            quick_menus,
            keymap: crate::keymaps::view(settings, self.keymap_import.as_ref(), self.keymap_details),
            shortcut_copy: crate::native_copy::ShortcutCopy::new(localizer),
            shortcuts,
            capture_icon: capture.as_ref().map(ShortcutCapture::icon),
            capture,
            error: self.error.clone(),
            profile_library: (self.page == SettingsPage::Color).then(|| {
                let copy = crate::color_feature_copy::ProfileCopy::new(localizer);
                [copy.library_title.to_string(), copy.menu_help.to_string(), copy.manage.to_string()]
            }),
            credits,
        }
    }
    pub(crate) fn edit(
        &mut self,
        settings: &mut Settings,
        action: PreferenceAction,
        platform: Platform,
        localizer: &Localizer,
    ) -> bool {
        let language = matches!(action, PreferenceAction::Edit { id: PreferenceId::Language, .. } | PreferenceAction::Reset { id: PreferenceId::Language });
        let error = self.try_edit(settings, action.clone(), platform, localizer).err();
        let accepted = error.is_none();
        if error.is_some() || !language {
            self.error_source = error.as_ref().map(|reason| match reason {
                PreferenceEditError::KeymapImport(reason) => PreferenceErrorSource::KeymapImport(reason.clone()),
                PreferenceEditError::Localized(_) => match action {
                    PreferenceAction::Search { .. } | PreferenceAction::SearchShortcuts { .. } | PreferenceAction::SearchActionPicker { .. } => PreferenceErrorSource::Message(MessageId::SETTINGS_SEARCH_IS_TOO_LONG),
                    PreferenceAction::Reveal { .. } => PreferenceErrorSource::Message(MessageId::SETTINGS_THIS_SETTING_ISN_T_AVAILABLE_ON_THIS_DEVICE),
                    PreferenceAction::ShortcutCategory { .. } => PreferenceErrorSource::Message(MessageId::SETTINGS_UNKNOWN_SHORTCUT_CATEGORY),
                    PreferenceAction::OpenActionPicker { .. } | PreferenceAction::ResetTrigger { .. } => PreferenceErrorSource::Message(MessageId::SETTINGS_UNKNOWN_GESTURE_OR_PEN_BUTTON),
                    PreferenceAction::EditPenButton { .. } | PreferenceAction::OpenPenButtonPicker { .. } => PreferenceErrorSource::Message(MessageId::SETTINGS_UNKNOWN_PEN_BUTTON),
                    PreferenceAction::EditModifierKey { .. } | PreferenceAction::OpenModifierPicker { .. } | PreferenceAction::ResetModifierKey { .. } => PreferenceErrorSource::Message(MessageId::SETTINGS_UNKNOWN_MODIFIER_KEY),
                    PreferenceAction::ConfirmKeymapImport => PreferenceErrorSource::Message(MessageId::SETTINGS_CHOOSE_A_KEYMAP_FILE_FIRST),
                    PreferenceAction::ExportKeymap | PreferenceAction::ChooseKeymapFile => PreferenceErrorSource::Message(MessageId::SETTINGS_KEYMAP_FILES_NEED_THE_APP_S_FILE_CHOOSER),
                    action => PreferenceErrorSource::Action(Box::new(PreferenceErrorAction {
                        action,
                        settings: settings.clone(),
                        capture: self.capture.clone(),
                        editing_shortcut: self.editing_shortcut.clone(),
                        shortcut_page: self.shortcut_page.clone(),
                        pencil_settings: self.pencil_settings,
                    })),
                },
            });
            self.error = error.map(|reason| reason.message(localizer));
        }
        if self.capture.is_none() {
            self.capture_key = None;
            self.pending_quick_menu_opener = None;
            self.replacing_quick_menu_opener = None;
            self.quick_menu_opener_message = None;
        }
        accepted
    }
    pub(crate) fn open_quick_menu_editor(
        &mut self,
        menu: u32,
        begin_opener: bool,
        settings: &Settings,
        platform: Platform,
        localizer: &Localizer,
    ) {
        self.page = SettingsPage::QuickMenus;
        self.page_requested = true;
        self.custom_swatch = None;
        self.shortcut_page.category = None;
        self.modifier_editor = None;
        self.pen_editor = None;
        self.reveal = None;
        self.query.clear();
        self.searching = false;
        self.search_choice = None;
        self.editing_shortcut = None;
        self.clear_credits();
        self.quick_menu_editor = Some(menu);
        self.quick_menu_picker = None;
        self.clear_quick_menu_opener_capture();
        if begin_opener {
            let _ = self.try_edit(
                &mut settings.clone(),
                PreferenceAction::BeginQuickMenuOpener { menu, replace: None },
                platform,
                localizer,
            );
        }
    }
    fn open_shortcut_editor(
        &mut self,
        settings: &Settings,
        id: String,
        platform: Platform,
        localizer: &Localizer,
    ) -> Result<(), PreferenceEditError> {
        let id = crate::shortcuts::hold_target(&id).unwrap_or(id);
        let is_quick_menu = crate::parse_quick_menu_action_id(&id)
            .is_some_and(|menu| settings.effective_quick_menus().iter().any(|m| m.id == menu));
        if !is_quick_menu
            && !crate::shortcuts::definitions(platform)
                .iter()
                .any(|(d, _)| d.id == id)
        {
            return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_UNKNOWN_SHORTCUT_ACTION).to_string()));
        }
        self.page = SettingsPage::Shortcuts;
        self.page_requested = true;
        self.query.clear();
        self.searching = false;
        self.editing_shortcut = Some(id);
        self.capture = None;
        Ok(())
    }
    fn try_edit(
        &mut self,
        settings: &mut Settings,
        action: PreferenceAction,
        platform: Platform,
        localizer: &Localizer,
    ) -> Result<(), PreferenceEditError> {
        match action {
            PreferenceAction::PageList => {
                self.page_requested = false;
                self.clear_credits();
            }
            PreferenceAction::OpenResult { index, action } => {
                let query = self.query.clone();
                self.try_edit(settings, *action, platform, localizer)?;
                self.query = query;
                self.searching = true;
                self.page_requested = true;
                self.search_choice = Some(index);
            }
            PreferenceAction::Reveal { id } => {
                let page = settings
                    .pages(platform)
                    .into_iter()
                    .find(|p| p.groups.iter().flat_map(|g| &g.rows).any(|r| r.id == id))
                    .ok_or(localizer.text(MessageId::SETTINGS_THIS_SETTING_ISN_T_AVAILABLE_ON_THIS_DEVICE).to_string())?
                    .id;
                self.try_edit(settings, PreferenceAction::Page { page }, platform, localizer)?;
                self.reveal = Some(id);
            }
            PreferenceAction::Page { page } => {
                self.page = page;
                self.page_requested = true;
                self.custom_swatch = None;
                self.shortcut_page.category = None;
                self.modifier_editor = None;
                self.pen_editor = None;
                self.quick_menu_editor = None;
                self.quick_menu_picker = None;
                self.clear_quick_menu_opener_capture();
                self.reveal = None;
                self.query.clear();
                self.searching = false;
                self.search_choice = None;
                self.editing_shortcut = None;
                self.capture = None;
                self.clear_credits();
            }
            PreferenceAction::Search { query } => {
                if query.len() > 256 {
                    return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_SEARCH_IS_TOO_LONG).to_string()));
                }
                self.query = query;
                self.searching = true;
                self.search_choice = None;
                self.page_requested = false;
                self.clear_credits();
            }
            PreferenceAction::ToggleSearch { open } => {
                self.searching = open;
                self.search_choice = None;
                if open { self.page_requested = false; }
                if !open {
                    self.query.clear();
                }
            }
            PreferenceAction::SearchShortcuts { query } => {
                if query.len() > 256 {
                    return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_SEARCH_IS_TOO_LONG).to_string()));
                }
                if query != self.shortcut_query {
                    self.shortcut_page.key = None;
                }
                self.shortcut_query = query;
            }
            PreferenceAction::Edit { id, value } => {
                self.custom_swatch = None;
                settings.localized_edit(id, value, platform, localizer)?
            }
            PreferenceAction::EditCustom { id } => {
                let swatches = settings.pages(platform).into_iter().flat_map(|p| p.groups).flat_map(|g| g.rows)
                    .any(|row| row.id == id && matches!(row.kind, PreferenceKind::Swatches { .. }));
                if !swatches { return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_THIS_SETTING_ISN_T_AVAILABLE_ON_THIS_DEVICE).to_string())); }
                self.custom_swatch = Some(id);
            }
            PreferenceAction::Reset { id } => {
                self.custom_swatch = None;
                settings.localized_edit(id, settings.default_value(id, platform)?, platform, localizer)?;
            }
            PreferenceAction::EditShortcut { id } => self.open_shortcut_editor(settings, id, platform, localizer)?,
            PreferenceAction::CloseShortcutEditor => {
                self.editing_shortcut = None;
                self.capture = None;
            }
            PreferenceAction::RemoveShortcut { id, index } => {
                let target = crate::shortcuts::hold_target(&id).unwrap_or_else(|| id.clone());
                if self.editing_shortcut.as_ref() != Some(&target) {
                    return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_SHORTCUT_EDITOR_IS_NOT_OPEN).to_string()));
                }
                if let Some(menu_id) = crate::parse_quick_menu_action_id(&id) {
                    let keys = settings.quick_menu_keys(menu_id, platform);
                    let Some(chord) = keys.get(index).cloned() else {
                        return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_UNKNOWN_SHORTCUT_BINDING).to_string()));
                    };
                    let _ = settings.edit_quick_menu_openers(menu_id, platform, |openers| {
                        let before = openers.len();
                        openers.retain(|o| *o != crate::QuickMenuOpener::Key { chord: chord.clone() });
                        openers.len() != before
                    });
                    return Ok(());
                }
                let mut keys = settings.keys(&id);
                if index >= keys.len() {
                    return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_UNKNOWN_SHORTCUT_BINDING).to_string()));
                }
                keys.remove(index);
                settings.shortcuts.insert(id, keys);
            }
            PreferenceAction::BeginShortcut { id } => {
                let label = if let Some(menu_id) = crate::parse_quick_menu_action_id(&id) {
                    let menus = settings.effective_quick_menus();
                    let menu = menus
                        .iter()
                        .find(|m| m.id == menu_id)
                        .ok_or(localizer.text(MessageId::SETTINGS_UNKNOWN_SHORTCUT_ACTION).to_string())?;
                    if settings.quick_menu_keys(menu_id, platform).len() >= crate::shortcuts::MAX_SHORTCUTS {
                        return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_REMOVE_A_SHORTCUT_BEFORE_ADDING_ANOTHER).to_string()));
                    }
                    menu.first_tab_name(localizer)
                } else {
                    let (definition, _) = crate::shortcuts::definitions(platform)
                        .iter()
                        .find(|(d, _)| d.id == id)
                        .ok_or(localizer.text(MessageId::SETTINGS_UNKNOWN_SHORTCUT_ACTION).to_string())?;
                    if settings.keys(&id).len() >= crate::shortcuts::MAX_SHORTCUTS {
                        return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_REMOVE_A_SHORTCUT_BEFORE_ADDING_ANOTHER).to_string()));
                    }
                    definition.label.resolve(localizer)
                };
                self.editing_shortcut = Some(crate::shortcuts::hold_target(&id).unwrap_or_else(|| id.clone()));
                self.capture_key = None;
                self.capture = Some(ShortcutCapture::listening(
                    id,
                    label,
                    localizer.text(MessageId::SETTINGS_PRESS_A_NEW_KEY_COMBINATION).to_string(),
                ));
            }
            PreferenceAction::RecordShortcut { chord } | PreferenceAction::CaptureButton { chord, pressed: true } => {
                self.record(settings, chord, platform, localizer);
            }
            PreferenceAction::CaptureButton { pressed: false, .. } => {}
            PreferenceAction::CancelShortcut => {
                self.clear_quick_menu_opener_capture();
            }
            PreferenceAction::ConfirmShortcut { replace, shown } => {
                if self.capture.is_none() {
                    return Err(localizer.text(MessageId::SETTINGS_NO_SHORTCUT_IS_BEING_RECORDED).to_string().into());
                }
                if replace {
                    self.refresh_capture(settings, platform, localizer);
                    let capture = self.capture.as_ref().unwrap();
                    let current = capture.shown_conflict();
                    if (current.is_some() && current != shown)
                        || shown.as_ref().is_some_and(|s| s.shortcut != capture.shortcut)
                    {
                        return Ok(());
                    }
                }
                let capture = self.capture.as_ref().unwrap();
                if let Some(opener) = self.pending_quick_menu_opener.clone()
                    && let Some(menu_id) = crate::parse_quick_menu_action_id(&capture.id)
                {
                    let replacing = self.replacing_quick_menu_opener.clone();
                    let while_held = self.quick_menu_opener_while_held;
                    settings
                        .set_quick_menu_opener(menu_id, opener.clone(), replacing.as_ref(), replace, platform, self.pencil_settings, localizer)
                        .map_err(PreferenceEditError::Localized)?;
                    if opener.can_hold() {
                        let _ = settings.set_quick_menu_opener_while_held(menu_id, &opener, while_held, platform);
                    }
                    self.highlight_quick_menu(crate::QuickMenuHighlightTarget::Opener(menu_id, opener));
                    self.clear_quick_menu_opener_capture();
                    return Ok(());
                }
                let chord = capture
                    .chord
                    .clone()
                    .ok_or(localizer.text(MessageId::SETTINGS_PRESS_A_KEY_COMBINATION_FIRST).to_string())?;
                let modifier = capture.id == crate::shortcuts::MODIFIER_CAPTURE;
                settings
                    .transfer_key_binding(&capture.id, chord.clone(), None, replace, platform, localizer)
                    .map_err(|err| PreferenceEditError::Localized(err.into_message(localizer)))?;
                if modifier {
                    self.modifier_editor = Some((chord, false));
                }
                self.capture = None;
            }
            PreferenceAction::ResetShortcut { id } => {
                if let Err(err) = reset_binding(settings, &id, platform, localizer) {
                    let _ = self.open_shortcut_editor(settings, id, platform, localizer);
                    return Err(PreferenceEditError::Localized(err));
                }
            }
            PreferenceAction::ResetAllShortcuts => {
                settings.shortcuts.clear();
                settings.hold_keys = None;
                settings.gestures.clear();
                settings.pen_buttons.clear();
                if let Some(mut menus) = settings.quick_menus.take() {
                    if let Some(starter) = menus.iter_mut().find(|m| m.id == crate::STARTER_QUICK_MENU_ID) {
                        starter.openers = None;
                        starter.while_held.clear();
                    }
                    let mut claimed = settings.clone();
                    claimed.quick_menus = Some(menus.iter().filter(|m| m.id == crate::STARTER_QUICK_MENU_ID).cloned().collect());
                    for menu in menus.iter_mut().filter(|m| m.id != crate::STARTER_QUICK_MENU_ID) {
                        if let Some(openers) = &mut menu.openers {
                            openers.retain(|o| !o.is_pencil() && !claimed.opener_claimed_by_other(menu.id, o, platform, self.pencil_settings, localizer));
                            menu.while_held.retain(|o| openers.contains(o));
                        }
                    }
                    settings.quick_menus = Some(menus);
                }
                self.capture = None;
                self.pending_quick_menu_opener = None;
            }
            PreferenceAction::EditModifierKey { key } => {
                if !settings.hold_keys(platform).iter().any(|h| h.key == key) {
                    return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_UNKNOWN_MODIFIER_KEY).to_string()));
                }
                self.page = SettingsPage::Shortcuts;
                self.page_requested = true;
                self.capture = None;
                self.modifier_editor = Some((key, false));
            }
            PreferenceAction::CloseModifierKey => {
                self.modifier_editor = None;
                self.shortcut_page.modifier_picker = None;
                if self.capture.as_ref().is_some_and(|c| c.id == crate::shortcuts::MODIFIER_CAPTURE) {
                    self.capture = None;
                }
            }
            PreferenceAction::AddModifierKey => {
                self.editing_shortcut = None;
                self.modifier_editor = None;
                self.capture_key = None;
                self.capture = Some(ShortcutCapture::listening(
                    crate::shortcuts::MODIFIER_CAPTURE.into(),
                    localizer.text(MessageId::SETTINGS_NEW_MODIFIER_KEY).to_string(),
                    localizer.text(MessageId::SETTINGS_PRESS_A_KEY_OR_BUTTON).to_string(),
                ));
            }
            PreferenceAction::ModifierKeyPerTool { key, per_tool } => {
                if !per_tool {
                    crate::shortcut_page::unify_modifier_localized(settings, platform, &key, localizer)?;
                }
                self.modifier_editor = Some((key, per_tool));
            }
            PreferenceAction::OpenModifierPicker { key, category } => {
                if !settings.hold_keys(platform).iter().any(|h| h.key == key) {
                    return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_UNKNOWN_MODIFIER_KEY).to_string()));
                }
                self.shortcut_page.modifier_picker = Some((key, category));
                self.shortcut_page.picker = Some((crate::shortcuts::MODIFIER_CAPTURE.into(), String::new()));
            }
            PreferenceAction::RemoveModifierKey { key } => {
                let mut table = settings.hold_keys(platform);
                table.retain(|h| h.key != key);
                crate::shortcut_page::store_modifiers(settings, platform, table);
                self.modifier_editor = None;
            }
            PreferenceAction::ResetModifierKey { key } => {
                let default = settings.default_hold_keys(platform).into_iter().find(|h| h.key == key);
                let mut table = settings.hold_keys(platform);
                match (table.iter().position(|h| h.key == key), default) {
                    (Some(index), Some(default)) => table[index] = default,
                    (Some(index), None) => {
                        table.remove(index);
                        self.modifier_editor = None;
                    }
                    (None, _) => return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_UNKNOWN_MODIFIER_KEY).to_string())),
                }
                crate::shortcut_page::store_modifiers(settings, platform, table);
            }
            PreferenceAction::SelectKeymap { id } => crate::keymaps::select(settings, &id)?,
            PreferenceAction::ImportKeymap { text } => {
                self.keymap_import = Some(crate::keymaps::import_typed(settings, &text, platform, localizer).map_err(PreferenceEditError::KeymapImport)?);
            }
            PreferenceAction::ConfirmKeymapImport => {
                let imported = self.keymap_import.take().ok_or(localizer.text(MessageId::SETTINGS_CHOOSE_A_KEYMAP_FILE_FIRST).to_string())?;
                imported.apply(settings, platform);
                self.reconcile_quick_menu(settings);
                self.capture = None;
            }
            PreferenceAction::CancelKeymapImport => self.keymap_import = None,
            PreferenceAction::KeymapDetails { open } => self.keymap_details = open,
            PreferenceAction::ShortcutCategory { id } => {
                if id.as_deref().is_some_and(|id| {
                    id != crate::shortcut_page::MODIFIER_SECTION && !crate::shortcuts::SHORTCUT_SECTIONS.iter().any(|section| section.id() == id)
                }) {
                    return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_UNKNOWN_SHORTCUT_CATEGORY).to_string()));
                }
                if id.as_deref() != Some(crate::shortcut_page::MODIFIER_SECTION) && self.capture.as_ref().is_some_and(|c| c.id == crate::shortcuts::MODIFIER_CAPTURE) {
                    self.capture = None;
                }
                self.shortcut_page.category = id;
            }
            PreferenceAction::SearchShortcutKey { chord } => {
                let crate::ShortcutKeyInput { chord, latin } = chord;
                let modifiers = crate::Modifiers { command: chord.command, shift: chord.shift, alt: chord.alt };
                let chord = KeyChord::new(crate::shortcut_key(&chord.key, latin.as_deref()), modifiers);
                self.shortcut_query = chord.localized_label(platform, localizer);
                self.shortcut_page.key = Some(chord);
            }
            PreferenceAction::ShortcutContext { category } => self.shortcut_page.context = category,
            PreferenceAction::ShortcutShow { show } => self.shortcut_page.show = show,
            PreferenceAction::OpenActionPicker { trigger } => {
                if !crate::GESTURE_TRIGGERS.iter().any(|t| t.id == trigger) {
                    return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_UNKNOWN_GESTURE_OR_PEN_BUTTON).to_string()));
                }
                self.shortcut_page.picker = Some((trigger, String::new()));
            }
            PreferenceAction::SearchActionPicker { query } => {
                if query.len() > 256 {
                    return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_SEARCH_IS_TOO_LONG).to_string()));
                }
                if let Some((_, current)) = &mut self.shortcut_page.picker {
                    *current = query;
                }
            }
            PreferenceAction::ChooseAction { id } => {
                if let Some((trigger, category)) = self.shortcut_page.pen_picker.clone() {
                    crate::shortcut_page::set_pen_button_localized(settings, platform, &trigger, category, &id, localizer)?;
                    self.shortcut_page.pen_picker = None;
                    self.shortcut_page.picker = None;
                    return Ok(());
                }
                if let Some((key, category)) = self.shortcut_page.modifier_picker.clone() {
                    crate::shortcut_page::set_modifier_localized(settings, platform, &key, category, &id, localizer)?;
                    self.shortcut_page.modifier_picker = None;
                    self.shortcut_page.picker = None;
                    return Ok(());
                }
                let (trigger, _) = self.shortcut_page.picker.clone().ok_or(localizer.text(MessageId::SETTINGS_CHOOSE_A_GESTURE_OR_PEN_BUTTON_FIRST).to_string())?;
                crate::shortcut_page::choose_localized(settings, platform, self.pencil_settings, &trigger, &id, localizer)?;
                self.shortcut_page.picker = None;
            }
            PreferenceAction::ResetTrigger { trigger } => {
                let Some(def) = crate::GESTURE_TRIGGERS.iter().find(|t| t.id == trigger) else {
                    return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_UNKNOWN_GESTURE_OR_PEN_BUTTON).to_string()));
                };
                settings.gestures.remove(&trigger);
                settings.pen_buttons.remove(&trigger);
                if !def.held {
                    settings.steal_quick_menu_opener(&crate::QuickMenuOpener::Gesture { trigger: trigger.clone() }, platform);
                }
                self.shortcut_page.picker = None;
            }
            PreferenceAction::CloseActionPicker => {
                self.shortcut_page.picker = None;
                self.shortcut_page.modifier_picker = None;
                self.shortcut_page.pen_picker = None;
            }
            PreferenceAction::EditPenButton { trigger } => {
                if !GESTURE_TRIGGERS.iter().any(|t| t.id == trigger && t.held) {
                    return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_UNKNOWN_PEN_BUTTON).to_string()));
                }
                self.page = SettingsPage::Input;
                self.page_requested = true;
                self.pen_editor = Some((trigger, false));
            }
            PreferenceAction::ClosePenButton => {
                self.pen_editor = None;
                self.shortcut_page.pen_picker = None;
            }
            PreferenceAction::PenButtonPerTool { trigger, per_tool } => {
                if !per_tool {
                    crate::shortcut_page::unify_pen_button_localized(settings, platform, &trigger, localizer)?;
                }
                self.pen_editor = Some((trigger, per_tool));
            }
            PreferenceAction::OpenPenButtonPicker { trigger, category } => {
                if !GESTURE_TRIGGERS.iter().any(|t| t.id == trigger && t.held) {
                    return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_UNKNOWN_PEN_BUTTON).to_string()));
                }
                self.shortcut_page.pen_picker = Some((trigger.clone(), category));
                self.shortcut_page.modifier_picker = None;
                self.shortcut_page.picker = Some((trigger, String::new()));
            }
            PreferenceAction::ExportKeymap | PreferenceAction::ChooseKeymapFile => {
                return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_KEYMAP_FILES_NEED_THE_APP_S_FILE_CHOOSER).to_string()));
            }
            PreferenceAction::OpenCredits => {
                self.page = SettingsPage::About;
                self.page_requested = true;
                self.query.clear();
                self.searching = false;
                self.search_choice = None;
                self.quick_menu_editor = None;
                self.quick_menu_picker = None;
                self.clear_quick_menu_opener_capture();
                self.credits_open = true;
                self.credits_selected = None;
                self.credits_query.clear();
                if matches!(self.credits, crate::CreditsStatus::Idle) {
                    self.credits = crate::CreditsStatus::Loading;
                }
            }
            PreferenceAction::CloseCredits => {
                self.clear_credits();
            }
            PreferenceAction::SearchCredits { query } => {
                if query.len() > 256 {
                    return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_SEARCH_IS_TOO_LONG).to_string()));
                }
                self.credits_query = query;
            }
            PreferenceAction::OpenCredit { section, index } => {
                if let crate::CreditsStatus::Loaded(doc) = &self.credits
                    && let Some(entry) = doc.entry(section, index)
                {
                    let full_text = doc.assemble_full_text(entry);
                    self.page = SettingsPage::About;
                    self.page_requested = true;
                    self.credits_open = true;
                    self.credits_selected = Some((section, index, full_text));
                }
            }
            PreferenceAction::CloseCredit => {
                self.credits_selected = None;
            }
            PreferenceAction::EditQuickMenu { menu } => {
                if !settings.effective_quick_menus().iter().any(|m| m.id == menu) {
                    return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_UNKNOWN_SHORTCUT_ACTION).to_string()));
                }
                self.page = SettingsPage::QuickMenus;
                self.page_requested = true;
                self.query.clear();
                self.searching = false;
                self.clear_credits();
                self.quick_menu_editor = Some(menu);
                self.quick_menu_picker = None;
                self.clear_quick_menu_opener_capture();
            }
            PreferenceAction::CloseQuickMenu => {
                self.quick_menu_editor = None;
                self.quick_menu_picker = None;
                self.clear_quick_menu_opener_capture();
            }
            PreferenceAction::OpenQuickMenuPicker { menu } => {
                if let Some(id) = menu
                    && !settings.effective_quick_menus().iter().any(|m| m.id == id)
                {
                    return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_UNKNOWN_SHORTCUT_ACTION).to_string()));
                }
                self.page = SettingsPage::QuickMenus;
                self.page_requested = true;
                self.query.clear();
                self.searching = false;
                self.editing_shortcut = None;
                self.clear_credits();
                self.clear_quick_menu_opener_capture();
                self.quick_menu_editor = menu;
                self.quick_menu_picker = Some(match menu {
                    None => crate::QuickMenuPickerMode::NewMenu,
                    Some(id) => crate::QuickMenuPickerMode::AddTab { menu: id },
                });
            }
            PreferenceAction::CloseQuickMenuPicker => {
                self.quick_menu_picker = None;
            }
            PreferenceAction::BeginQuickMenuOpener { menu, replace } => {
                let menus = settings.effective_quick_menus();
                let found = menus
                    .iter()
                    .find(|m| m.id == menu)
                    .ok_or(localizer.text(MessageId::SETTINGS_UNKNOWN_SHORTCUT_ACTION).to_string())?;
                self.page = SettingsPage::QuickMenus;
                self.page_requested = true;
                self.quick_menu_editor = Some(menu);
                self.quick_menu_picker = None;
                self.editing_shortcut = None;
                self.clear_quick_menu_opener_capture();
                self.quick_menu_opener_while_held = replace
                    .as_ref()
                    .is_some_and(|o| o.can_hold() && settings.quick_menu_opener_while_held(menu, o, platform));
                self.replacing_quick_menu_opener = replace;
                self.capture = Some(ShortcutCapture::listening(
                    crate::quick_menu_action_id(menu),
                    found.first_tab_name(localizer),
                    localizer.text(MessageId::SETTINGS_PRESS_A_KEY_OR_BUTTON).to_string(),
                ));
            }
            PreferenceAction::DismissQuickMenuOpenerConflict => {
                if let Some(menu) = self.quick_menu_capture_id()
                    && let Some(old) = self.replacing_quick_menu_opener.as_ref()
                {
                    self.quick_menu_opener_while_held = old.can_hold()
                        && settings.quick_menu_opener_while_held(menu, old, platform);
                }
                self.reset_quick_menu_opener_listening(None, localizer);
            }
            PreferenceAction::SetQuickMenuOpenerWhileHeld { menu, while_held } => {
                if self.quick_menu_capture_id() != Some(menu) {
                    return Ok(());
                }
                let target = self
                    .pending_quick_menu_opener
                    .as_ref()
                    .or(self.replacing_quick_menu_opener.as_ref());
                if !target.is_none_or(crate::QuickMenuOpener::can_hold) {
                    return Ok(());
                }
                self.quick_menu_opener_while_held = while_held;
                if self.pending_quick_menu_opener.is_none()
                    && let Some(existing) = self.replacing_quick_menu_opener.clone()
                    && existing.can_hold()
                {
                    settings
                        .set_quick_menu_opener_while_held(menu, &existing, while_held, platform)
                        .map_err(PreferenceEditError::Localized)?;
                }
            }
            PreferenceAction::PickQuickMenuOpener { menu, opener } => {
                if matches!(opener, crate::QuickMenuOpener::Key { .. }) || !opener.is_valid() {
                    return Err(PreferenceEditError::Localized(localizer.text(MessageId::SETTINGS_UNKNOWN_GESTURE_OR_PEN_BUTTON).to_string()));
                }
                let menus = settings.effective_quick_menus();
                let found = menus
                    .iter()
                    .find(|m| m.id == menu)
                    .ok_or(localizer.text(MessageId::SETTINGS_UNKNOWN_SHORTCUT_ACTION).to_string())?;
                let title = found.first_tab_name(localizer);
                drop(menus);
                if self.quick_menu_capture_id() != Some(menu) {
                    self.page = SettingsPage::QuickMenus;
                    self.page_requested = true;
                    self.quick_menu_editor = Some(menu);
                    self.editing_shortcut = None;
                    self.capture = Some(ShortcutCapture::listening(
                        crate::quick_menu_action_id(menu),
                        title,
                        localizer.text(MessageId::SETTINGS_PRESS_A_KEY_OR_BUTTON).to_string(),
                    ));
                }
                self.record_quick_menu_opener(settings, menu, opener, platform, localizer);
            }
        }
        Ok(())
    }
    fn reset_quick_menu_opener_listening(&mut self, message: Option<String>, localizer: &Localizer) {
        self.pending_quick_menu_opener = None;
        self.capture_key = None;
        self.quick_menu_opener_message = message;
        if let Some(capture) = &mut self.capture {
            capture.reset_listening(localizer.text(MessageId::SETTINGS_PRESS_A_KEY_OR_BUTTON).to_string());
        }
    }
    fn record_quick_menu_opener(
        &mut self,
        settings: &mut Settings,
        menu: u32,
        opener: crate::QuickMenuOpener,
        platform: Platform,
        localizer: &Localizer,
    ) {
        let replacing = self.replacing_quick_menu_opener.clone();
        let while_held = self.quick_menu_opener_while_held;
        match settings.try_set_quick_menu_opener(menu, opener.clone(), replacing.as_ref(), false, platform, self.pencil_settings, localizer) {
            Ok(crate::quick_menus::SetOpenerOutcome::Saved(_)) => {
                if opener.can_hold() {
                    let _ = settings.set_quick_menu_opener_while_held(menu, &opener, while_held, platform);
                }
                self.highlight_quick_menu(crate::QuickMenuHighlightTarget::Opener(menu, opener));
                self.clear_quick_menu_opener_capture();
            }
            Ok(crate::quick_menus::SetOpenerOutcome::SameMenu) => {
                let mut args = crate::localization::FluentArgs::new();
                args.set("key", opener.localized_label(platform, localizer));
                self.reset_quick_menu_opener_listening(
                    Some(localizer.format(MessageId::QUICK_MENU_ALREADY_OPENS, &args)),
                    localizer,
                );
            }
            Ok(crate::quick_menus::SetOpenerOutcome::Conflict(owner)) => {
                self.capture_key = None;
                self.quick_menu_opener_message = None;
                self.pending_quick_menu_opener = Some(opener.clone());
                let label = settings
                    .effective_quick_menus()
                    .iter()
                    .find(|m| m.id == menu)
                    .map_or_else(String::new, |m| m.first_tab_name(localizer));
                let mut capture = ShortcutCapture::listening(
                    crate::quick_menu_action_id(menu),
                    label,
                    opener.localized_label(platform, localizer),
                );
                capture.keys = opener.key_parts(platform, localizer);
                capture.conflict = owner.detail(localizer);
                self.capture = Some(capture);
            }
            Err(message) => self.reset_quick_menu_opener_listening(Some(message), localizer),
        }
    }
    pub(crate) fn record(&mut self, settings: &mut Settings, chord: KeyChord, platform: Platform, localizer: &Localizer) {
        self.error = None;
        self.error_source = None;
        if chord.key == "escape" {
            self.clear_quick_menu_opener_capture();
            return;
        }
        if let Some(menu) = self.quick_menu_capture_id() {
            if KeyChord::modifier(&chord.key) {
                return;
            }
            let opener = if chord.key == crate::shortcuts::RIGHT_MOUSE_BUTTON
                && !chord.command
                && !chord.shift
                && !chord.alt
            {
                crate::QuickMenuOpener::RightClick
            } else {
                crate::QuickMenuOpener::Key { chord }
            };
            self.record_quick_menu_opener(settings, menu, opener, platform, localizer);
            return;
        }
        let modifier = self.capture.as_ref().is_some_and(|c| c.id == crate::shortcuts::MODIFIER_CAPTURE);
        let held = self.capture.as_ref().is_some_and(|c| settings.held_shortcut(&c.id, platform));
        if KeyChord::modifier(&chord.key)
            && !(modifier && chord.holdable())
            && !(held && chord.validate_for(true).is_ok())
        {
            return;
        }
        self.pending_quick_menu_opener = None;
        self.capture_key = Some(chord);
        self.refresh_capture(settings, platform, localizer);
    }
    pub(crate) fn refresh_capture(&mut self, settings: &Settings, platform: Platform, localizer: &Localizer) {
        if let Some(capture) = &mut self.capture {
            let modifier = capture.id == crate::shortcuts::MODIFIER_CAPTURE;
            capture.label = if modifier {
                localizer.text(MessageId::SETTINGS_NEW_MODIFIER_KEY).to_string()
            } else if let Some(menu_id) = crate::parse_quick_menu_action_id(&capture.id) {
                settings
                    .effective_quick_menus()
                    .iter()
                    .find(|m| m.id == menu_id)
                    .map_or_else(|| capture.label.clone(), |m| m.first_tab_name(localizer))
            } else {
                crate::shortcuts::definitions(platform).iter().find(|(d, _)| d.id == capture.id)
                    .map_or_else(|| capture.label.clone(), |(d, _)| d.label.resolve(localizer))
            };
            if let Some(opener) = &self.pending_quick_menu_opener
                && let Some(menu_id) = crate::parse_quick_menu_action_id(&capture.id)
            {
                capture.shortcut = opener.localized_label(platform, localizer);
                capture.conflict = settings
                    .opener_owner(menu_id, opener, platform, self.pencil_settings, localizer)
                    .and_then(|owner| owner.detail(localizer));
                capture.chord = None;
                capture.error = None;
                capture.existing = false;
                return;
            }
            let Some(chord) = self.capture_key.as_ref().or(capture.chord.as_ref()).cloned() else {
                capture.shortcut = localizer.text(if modifier { MessageId::SETTINGS_PRESS_A_KEY_OR_BUTTON } else { MessageId::SETTINGS_PRESS_A_NEW_KEY_COMBINATION }).to_string();
                return;
            };
            let held = settings.held_shortcut(&capture.id, platform);
            let valid = if modifier {
                (!chord.holdable()).then(|| localizer.text(MessageId::SETTINGS_CHOOSE_ANOTHER_KEY_FOR_THIS_MODIFIER_KEY).to_string())
            } else {
                chord.validate_for_localized(held, localizer).err()
            };
            capture.error = valid.or_else(|| {
                (!chord.available(platform))
                    .then(|| localizer.text(MessageId::SETTINGS_THIS_SHORTCUT_IS_RESERVED_BY_THE_BROWSER).to_string())
            });
            capture.existing = modifier && settings.hold_keys(platform).iter().any(|h| h.key == chord);
            capture.conflict = settings
                .conflict_localized(&capture.id, &chord, platform, localizer)
                .map(|d| d.label.resolve(localizer))
                .filter(|_| !capture.existing);
            capture.shortcut = chord.localized_label(platform, localizer);
            capture.keys = chord.localized_label_parts(platform, localizer);
            capture.chord = capture.error.is_none().then_some(chord);
        }
    }
}

#[cfg(test)]
mod feedback_input_tests {
    use super::*;
    use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};

    #[test]
    fn ios_pencil_strokes_declare_millisecond_timestamps() {
        for (platform, tool, quantum) in [
            (Platform::Ios, ToolKind::Pen, 1_000),
            (Platform::Ios, ToolKind::Finger, 1),
            (Platform::Gtk, ToolKind::Pen, 1_000),
            (Platform::Android, ToolKind::Pen, 1),
            (Platform::Mac, ToolKind::Pen, 1),
        ] {
            let event = PenEvent {
                device_id: 1,
                sequence: 1,
                timestamp_ns: 0,
                view_revision: 1,
                surface_position: layer_core::Point { x: 0., y: 0. },
                pressure: 0.5,
                tilt_radians: [0.; 2],
                twist_radians: 0.,
                distance: 0.,
                phase: PenPhase::Down,
                tool,
                flags: SampleFlags::PRIMARY,
            };
            let config = Settings::default().feedback_config_for_input(platform, true, event);
            assert_eq!(config.timestamp_resolution_micros, quantum, "{platform:?} {tool:?}");
        }
    }
}

#[cfg(test)]
mod copy_tests {
    use super::*;

    #[test]
    fn about_version_names_the_source_revision_outside_public_releases() {
        let version = env!("CARGO_PKG_VERSION");
        assert_eq!(version_label(&format!("{version}-beta.37"), "12ae790db", true), format!("{version}-beta.37"));
        assert_eq!(version_label("", "", true), version);
        assert_eq!(version_label("", "12ae790db", false), format!("{version}-dev+12ae790db"));
        assert_eq!(version_label("", "12ae790db*", true), format!("{version}-dev+12ae790db*\u{a0}dbg"));
        let shown = Settings::default().pages(Platform::Gtk).into_iter().flat_map(|page| page.groups).flat_map(|group| group.rows)
            .find_map(|row| match (row.id, row.kind) { (PreferenceId::Version, PreferenceKind::Info { value }) => Some(value), _ => None });
        assert_eq!(shown.unwrap(), version_label(layer_build_info::beta_version(), layer_build_info::revision(), cfg!(debug_assertions)));
    }

    fn accent_row(settings: &Settings, system: Option<HexColor>) -> (Vec<Swatch>, u32, String) {
        let row = PreferencesState::default()
            .view(settings, &crate::DockLayout::default(), Platform::Gtk, false, system, true, &Localizer::shared(UiLanguage::English))
            .pages
            .into_iter()
            .flat_map(|p| p.groups)
            .flat_map(|g| g.rows)
            .find(|r| r.id == PreferenceId::Accent)
            .unwrap();
        let PreferenceKind::Swatches { swatches, selected, custom, .. } = row.kind else {
            panic!("accent row is swatches");
        };
        (swatches, selected, custom)
    }

    #[test]
    fn accent_swatches_follow_system_presets_and_custom_hex() {
        let teal = ACCENTS[1].1;
        let mut state = PreferencesState::default();
        let mut settings = Settings::default();
        let (swatches, selected, custom) = accent_row(&settings, Some(teal));
        assert_eq!(swatches.len(), ACCENTS.len() + 2);
        assert_eq!((swatches[0].label.as_str(), swatches[0].color, selected), ("System", Some(teal), 0));
        assert_eq!(custom, teal.to_string());
        let custom_swatch = swatches.last().unwrap();
        assert!(custom_swatch.custom && custom_swatch.color.is_none());
        let mut apply = |settings: &mut Settings, action| {
            state.edit(settings, action, Platform::Gtk, &Localizer::shared(UiLanguage::English));
            state.error.clone()
        };
        let edit = |text: &str| PreferenceAction::Edit {
            id: PreferenceId::Accent,
            value: PreferenceValue::Text(text.into()),
        };
        assert_eq!(apply(&mut settings, edit(&ACCENTS[5].1.to_string())), None);
        assert_eq!(settings.accent, Some(ACCENTS[5].1));
        assert_eq!(accent_row(&settings, Some(teal)).1, 6);
        assert_eq!(apply(&mut settings, edit(&ACCENTS[0].1.to_string())), None);
        assert_eq!(settings.accent, Some(DEFAULT_ACCENT), "Blue differs from System here");
        assert_eq!(apply(&mut settings, edit(" #12AB56 ")), None);
        let (swatches, selected, custom) = accent_row(&settings, Some(teal));
        assert_eq!(selected as usize, swatches.len() - 1);
        assert_eq!(swatches[selected as usize].color, Some(HexColor([0x12, 0xab, 0x56])));
        assert_eq!(custom, "#12ab56");
        assert!(apply(&mut settings, edit("#12")).is_some());
        assert_eq!(settings.accent, Some(HexColor([0x12, 0xab, 0x56])));
        let field = settings.field(PreferenceId::Accent, Platform::Gtk).unwrap();
        assert!(field.reset.as_ref().unwrap().enabled);
        assert_eq!(field.reset.unwrap().value, "System");
        let reset = PreferenceAction::Reset { id: PreferenceId::Accent };
        assert_eq!(apply(&mut settings, reset), None);
        assert_eq!(settings.accent, None);
        assert_eq!(apply(&mut settings, edit(&ACCENTS[2].1.to_string())), None);
        assert_eq!(apply(&mut settings, edit("")), None);
        assert_eq!(settings.accent, None);
        for (platform, system) in [(Platform::Mac, true), (Platform::Ios, false)] {
            let PreferenceKind::Swatches { swatches, .. } = settings.field(PreferenceId::Accent, platform).unwrap().kind else {
                unreachable!()
            };
            assert_eq!(swatches[0].label == "System", system, "{platform:?}");
        }
        let PreferenceKind::Swatches { swatches, selected, .. } =
            settings.field(PreferenceId::Accent, Platform::Web).unwrap().kind
        else {
            unreachable!()
        };
        assert_eq!((swatches[0].label.as_str(), selected), ("Blue", 0), "the web has no system accent");
        let mut web = Settings::default();
        let blue = PreferenceValue::Text(DEFAULT_ACCENT.to_string());
        let mut state = PreferencesState::default();
        state.edit(&mut web, PreferenceAction::Edit { id: PreferenceId::Accent, value: blue }, Platform::Web, &Localizer::shared(UiLanguage::English));
        assert_eq!(web.accent, None, "Blue is the web default");
    }

    #[test]
    fn base_colors_are_inline_grey_swatches_above_the_accent() {
        let rows = |settings: &Settings, platform| -> Vec<PreferenceRow> {
            settings.pages(platform)[0].groups[0].rows.clone()
        };
        for platform in [Platform::Gtk, Platform::Web, Platform::Android, Platform::Mac, Platform::Ios] {
            let ids: Vec<_> = rows(&Settings::default(), platform).iter().map(|r| r.id).collect();
            assert_eq!(&ids[ids.len() - 3..], [PreferenceId::DarkBase, PreferenceId::LightBase, PreferenceId::Accent]);
        }
        let mut state = PreferencesState::default();
        let mut settings = Settings::default();
        for theme in [crate::Theme::Dark, crate::Theme::Light] {
            let id = if theme == crate::Theme::Dark { PreferenceId::DarkBase } else { PreferenceId::LightBase };
            let base = |settings: &Settings| {
                if theme == crate::Theme::Dark { settings.dark_base } else { settings.light_base }
            };
            let kind = |settings: &Settings| rows(settings, Platform::Gtk).into_iter().find(|r| r.id == id).unwrap().kind;
            let PreferenceKind::Swatches { swatches, selected, inline, .. } = kind(&settings) else {
                panic!("GTK base colors are swatches");
            };
            assert!(inline);
            assert_eq!(swatches.len(), 5);
            assert_eq!(swatches[selected as usize].color, Some(theme.default_base()));
            let mut edit = |settings: &mut Settings, text: &str| {
                let value = PreferenceValue::Text(text.into());
                state.edit(settings, PreferenceAction::Edit { id, value }, Platform::Gtk, &Localizer::shared(UiLanguage::English));
                state.error.clone()
            };
            assert_eq!(edit(&mut settings, &swatches[0].value), None);
            assert_eq!(base(&settings), theme.base_choices()[0]);
            assert_eq!(edit(&mut settings, " #445566 "), None);
            let PreferenceKind::Swatches { swatches, selected, custom, .. } = kind(&settings) else { unreachable!() };
            assert!(swatches[selected as usize].custom);
            assert_eq!(custom, "#445566");
            assert!(edit(&mut settings, "#4455").is_some());
            assert_eq!(edit(&mut settings, ""), None);
            assert_eq!(base(&settings), theme.default_base());
        }
    }

    #[test]
    fn panel_transparency_rows_follow_the_presenting_hosts() {
        for platform in Platform::ALL {
            let row = Settings::default().pages(platform)[0].groups.iter()
                .flat_map(|g| g.rows.clone()).find(|r| r.id == PreferenceId::Transparency).unwrap();
            let json = serde_json::to_value(&row.kind).unwrap();
            assert_eq!(json["presentation"]["type"], "circles");
            assert_eq!(json["presentation"]["alphas"].as_array().unwrap().len(), 4);
            assert_eq!(json["selected"], 2, "Medium is the default");
        }
    }

    #[test]
    fn settings_bytes_are_admitted_before_restoration() {
        let mut saved = serde_json::json!({"feedback":false,"language":LanguagePreference::Explicit(UiLanguage::Japanese)}).to_string();
        saved.extend(std::iter::repeat_n(' ', Settings::MAX_FILE_BYTES - saved.len()));
        assert!(!Settings::restore(&saved).feedback);
        assert_ne!(Settings::language_preference(&saved), LanguagePreference::System);
        saved.push(' ');
        assert_eq!(Settings::restore(&saved), Settings::default());
        assert_eq!(Settings::language_preference(&saved), LanguagePreference::System);
    }

    #[test]
    fn accent_setting_is_omitted_until_chosen() {
        let json = serde_json::to_value(Settings::default()).unwrap();
        assert!(json.get("accent").is_none());
        let saved = Settings { accent: Some(ACCENTS[3].1), ..Settings::default() };
        let json = serde_json::to_string(&saved).unwrap();
        assert!(json.contains("\"accent\":\"#c88800\""));
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), saved);
    }

    #[test]
    fn saved_cursor_settings_convert_released_keys_and_mirror_them_for_older_builds() {
        use serde_json::json;
        let released = [
            ("brush_size", CursorShape::None, true),
            ("brush_size_cross", CursorShape::Cross, true),
            ("cross", CursorShape::Cross, false),
            ("dot", CursorShape::Dot, false),
            ("none", CursorShape::None, false),
            ("triangle", CursorShape::Triangle, false),
            ("single_pixel_dot", CursorShape::SinglePixelDot, false),
            ("sight", CursorShape::Sight, false),
            ("brush_size_dot", CursorShape::Dot, true),
            ("brush_size_single_pixel_dot", CursorShape::SinglePixelDot, true),
            ("tool", CursorShape::Tool, false),
            ("tool_brush_size", CursorShape::Tool, true),
        ];
        let restored = |saved: serde_json::Value| {
            let settings = Settings::restore(&saved.to_string());
            (settings.cursor_shape, settings.brush_outline)
        };
        for (cursor, shape, brush_size) in released {
            for (hide, hidden) in [(json!(true), true), (json!(false), false), (json!("unreadable"), true)] {
                let outline = match (brush_size, hidden) {
                    (false, _) => BrushOutline::Never,
                    (true, true) => BrushOutline::HideWhilePainting,
                    (true, false) => BrushOutline::Always,
                };
                let saved = json!({"cursor": cursor, "hide_cursor_while_drawing": hide});
                assert_eq!(restored(saved.clone()), (shape, outline), "{saved}");
                let mut unreadable = saved.clone();
                unreadable["zoom_speed"] = json!(-1.0);
                unreadable["theme"] = json!(17);
                assert_eq!(restored(unreadable.clone()), (shape, outline), "{unreadable}");
                let mut newer = saved.clone();
                newer["cursor_shape"] = json!("future");
                newer["brush_outline"] = json!({"future": true});
                assert_eq!(restored(newer.clone()), (shape, outline), "{newer}");
                newer["cursor_shape"] = json!("sight");
                assert_eq!(restored(newer.clone()), (CursorShape::Sight, outline), "{newer}");
                newer["brush_outline"] = json!("never");
                assert_eq!(restored(newer.clone()), (CursorShape::Sight, BrushOutline::Never), "{newer}");
            }
            let missing = json!({"cursor": cursor});
            assert_eq!(restored(missing.clone()).1, if brush_size { BrushOutline::HideWhilePainting } else { BrushOutline::Never }, "{missing}");
        }
        let defaults = (CursorShape::Automatic, BrushOutline::HideWhilePainting);
        for saved in [json!({}), json!({"hide_cursor_while_drawing": false}), json!({"cursor": "future"}),
            json!({"cursor_shape": "future", "brush_outline": "future"}), json!({"cursor": 3, "theme": 17})] {
            assert_eq!(restored(saved.clone()), defaults, "{saved}");
        }
        assert_eq!(restored(json!({"brush_outline": "always", "cursor": "cross"})), (CursorShape::Cross, BrushOutline::Always));
        assert_eq!(restored(json!({"cursor_shape": "automatic", "cursor": "tool"})), (CursorShape::Automatic, BrushOutline::Never));

        let mirrored = [
            (CursorShape::Automatic, "automatic", "brush_size", "none"),
            (CursorShape::None, "none", "brush_size", "none"),
            (CursorShape::Cross, "cross", "brush_size_cross", "cross"),
            (CursorShape::Triangle, "triangle", "brush_size", "triangle"),
            (CursorShape::Dot, "dot", "brush_size_dot", "dot"),
            (CursorShape::SinglePixelDot, "single_pixel_dot", "brush_size_single_pixel_dot", "single_pixel_dot"),
            (CursorShape::Sight, "sight", "brush_size_cross", "sight"),
            (CursorShape::Tool, "tool", "tool_brush_size", "tool"),
        ];
        assert_eq!(mirrored.map(|row| row.0), CursorShape::CHOICES);
        for (shape, name, outlined, plain) in mirrored {
            for (outline, outline_name, cursor, hide) in [
                (BrushOutline::Always, "always", outlined, false),
                (BrushOutline::HideWhilePainting, "hide_while_painting", outlined, true),
                (BrushOutline::Never, "never", plain, false),
            ] {
                let settings = Settings { cursor_shape: shape, brush_outline: outline, ..Settings::default() };
                let saved = serde_json::to_value(&settings).unwrap();
                assert_eq!(
                    [&saved["cursor_shape"], &saved["brush_outline"], &saved["cursor"], &saved["hide_cursor_while_drawing"]],
                    [&json!(name), &json!(outline_name), &json!(cursor), &json!(hide)],
                );
                assert_eq!(Settings::restore(&saved.to_string()), settings);
                assert_eq!(serde_json::from_value::<Settings>(saved.clone()).unwrap(), settings);
                let mut older = saved.clone();
                older.as_object_mut().unwrap().retain(|key, _| key != "cursor_shape" && key != "brush_outline");
                assert_eq!(restored(older).1, outline, "{shape:?} {outline:?}");
            }
        }
    }

    #[test]
    fn pointer_preferences_offer_cursor_shape_and_brush_outline_on_every_platform() {
        for platform in Platform::ALL {
            let mut settings = Settings::default();
            let page = settings.pages(platform).into_iter().find(|page| page.id == SettingsPage::Input).unwrap();
            let mut titles = vec!["Pointer", "Pen response", "Eraser end"];
            if platform.pen_buttons() { titles.push("Pen buttons"); }
            titles.push("Navigation");
            assert_eq!(page.groups.iter().map(|group| group.title.as_str()).collect::<Vec<_>>(), titles, "{platform:?}");
            for (title, ids) in [
                ("Pointer", vec![PreferenceId::Cursor, PreferenceId::BrushOutline]),
                ("Navigation", vec![PreferenceId::WheelBehavior, PreferenceId::PanSpeed, PreferenceId::ZoomSpeed]),
            ] {
                let group = page.groups.iter().find(|group| group.title == title).unwrap();
                assert_eq!(group.rows.iter().map(|row| row.id).collect::<Vec<_>>(), ids);
            }
            for (id, title, labels, icons, selected) in [
                (PreferenceId::Cursor, "Cursor shape",
                    vec!["Automatic", "None", "Cross", "Triangle", "Dot", "Single-pixel dot", "Sight", "Tool"],
                    vec!["taper-auto", "cursor-none", "cursor-cross", "cursor-triangle", "cursor-dot", "cursor-single-pixel-dot", "cursor-sight", "cursor-tool"], 0),
                (PreferenceId::BrushOutline, "Brush outline", vec!["Always", "Hide while painting", "Never"],
                    vec!["brush-outline-always", "brush-outline-hide-while-painting", "brush-outline-never"], 1),
            ] {
                let row = settings.field(id, platform).unwrap();
                assert_eq!(row.title, title);
                assert!(row.description.is_empty());
                let PreferenceKind::Choice { presentation, options, icons: row_icons, selected: row_selected } = row.kind else { panic!("{id:?}") };
                assert_eq!(presentation, ChoicePresentation::IconDropdown);
                assert_eq!((options, row_icons, row_selected), (labels.iter().map(|label| label.to_string()).collect(), icons.iter().map(|icon| icon.to_string()).collect(), selected));
                assert!(settings.edit(id, PreferenceValue::Bool(false), platform).is_err());
                assert!(settings.edit(id, PreferenceValue::Choice(labels.len() as u32), platform).is_err());
                assert!(!settings.field(id, platform).unwrap().reset.unwrap().enabled);
            }
            for row in settings.pages(platform).into_iter().flat_map(|page| page.groups).flat_map(|group| group.rows) {
                if let PreferenceKind::Choice { presentation: ChoicePresentation::Dropdown, icons, .. } = row.kind {
                    assert!(icons.is_empty(), "{:?} has icons that its list never shows", row.id);
                }
            }
            for (index, shape) in CursorShape::CHOICES.into_iter().enumerate() {
                settings.edit(PreferenceId::Cursor, PreferenceValue::Choice(index as u32), platform).unwrap();
                assert_eq!(settings.cursor_shape, shape);
            }
            for (index, outline) in BrushOutline::CHOICES.into_iter().enumerate() {
                settings.edit(PreferenceId::BrushOutline, PreferenceValue::Choice(index as u32), platform).unwrap();
                assert_eq!(settings.brush_outline, outline);
            }
            assert_eq!(Settings::restore(&serde_json::to_string(&settings).unwrap()), settings);
            for id in [PreferenceId::Cursor, PreferenceId::BrushOutline] {
                assert!(settings.field(id, platform).unwrap().reset.unwrap().enabled);
                PreferencesState::default().edit(&mut settings, PreferenceAction::Reset { id }, platform, &Localizer::shared(UiLanguage::English));
            }
            assert_eq!((settings.cursor_shape, settings.brush_outline), (CursorShape::Automatic, BrushOutline::HideWhilePainting));
            assert_eq!(settings, Settings::default());
        }
    }

    #[test]
    fn quick_pinch_preferences_are_independent_persisted_and_resettable() {
        for platform in Platform::ALL {
            let mut settings = Settings::default();
            let ids = [PreferenceId::QuickPinchFit, PreferenceId::QuickPinchRestore];
            for id in ids {
                let page = settings.pages(platform).into_iter().find(|page| page.groups.iter().any(|group| group.rows.iter().any(|row| row.id == id))).unwrap();
                assert_eq!(page.id, SettingsPage::Touch);
                assert!(matches!(settings.field(id, platform).unwrap().kind, PreferenceKind::Switch { active: true }));
                assert!(settings.edit(id, PreferenceValue::Number(0.), platform).is_err());
                settings.edit(id, PreferenceValue::Bool(false), platform).unwrap();
                assert!(settings.field(id, platform).unwrap().reset.unwrap().enabled);
            }
            let restored = Settings::restore(&serde_json::to_string(&settings).unwrap());
            assert_eq!(restored, settings);
            settings.edit(ids[0], settings.default_value(ids[0], platform).unwrap(), platform).unwrap();
            assert!(settings.quick_pinch_fit);
            assert!(!settings.quick_pinch_restore);
            settings.edit(ids[1], settings.default_value(ids[1], platform).unwrap(), platform).unwrap();
            assert_eq!(settings, Settings::default());
        }
        let settings = Settings::restore(r#"{"quick_pinch_fit":"invalid","quick_pinch_restore":false}"#);
        assert!(settings.quick_pinch_fit);
        assert!(!settings.quick_pinch_restore);
    }

    #[test]
    fn zen_preferences_roundtrip_and_reset() {
        for platform in Platform::ALL {
            let mut settings = Settings::default();
            let group = settings
                .pages(platform)
                .into_iter()
                .flat_map(|p| p.groups)
                .find(|g| g.title == "Zen mode")
                .unwrap();
            assert_eq!(
                group.rows.iter().map(|r| r.id).collect::<Vec<_>>(),
                [
                    PreferenceId::ZenShowCapy,
                    PreferenceId::ZenIcon
                ]
            );
            assert!(settings.zen_show_capy);
            let row = settings.field(PreferenceId::ZenIcon, platform).unwrap();
            assert!(matches!(row.kind, PreferenceKind::Choice { presentation: ChoicePresentation::ImageTiles { columns: 4 }, selected: 0, ref options, ref icons } if options.len() == 4 && icons.len() == 4));
            assert_eq!(row.reset.unwrap().value, "Looking up");
            assert!(settings.edit(PreferenceId::ZenIcon, PreferenceValue::Choice(4), platform).is_err());
            assert_eq!(settings.zen_icon, ZenIcon::LookingUp);
            for (id, value) in [(PreferenceId::ZenShowCapy, PreferenceValue::Bool(false)),
                (PreferenceId::ZenIcon, PreferenceValue::Choice(3))] {
                settings.edit(id, value, platform).unwrap();
                let saved = serde_json::to_string(&settings).unwrap();
                assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), settings);
                let mut preferences = PreferencesState::default();
                preferences.edit(&mut settings, PreferenceAction::Reset { id }, platform, &Localizer::shared(UiLanguage::English));
                assert!(preferences.error.is_none());
                assert_eq!(settings, Settings::default());
                assert!(!settings.field(id, platform).unwrap().reset.unwrap().enabled);
            }
        }
    }

    #[test]
    fn the_new_group_preference_sits_with_layers_on_the_color_page_and_resets() {
        for platform in Platform::ALL {
            let mut settings = Settings::default();
            let page = settings.pages(platform).into_iter().find(|p| p.id == SettingsPage::Color).unwrap();
            let group = page.groups.iter().find(|g| g.title == "Layers").unwrap();
            assert_eq!(group.rows.iter().map(|r| r.id).collect::<Vec<_>>(), [PreferenceId::PassThroughGroups]);
            assert_eq!(group.rows[0].title, "Use Pass Through for new groups");
            assert!(!settings.pass_through_groups);
            settings.edit(PreferenceId::PassThroughGroups, PreferenceValue::Bool(true), platform).unwrap();
            assert!(settings.pass_through_groups);
            let restored = serde_json::from_str::<Settings>(&serde_json::to_string(&settings).unwrap()).unwrap();
            assert_eq!(restored, settings);
            let mut preferences = PreferencesState::default();
            preferences.edit(&mut settings, PreferenceAction::Reset { id: PreferenceId::PassThroughGroups }, platform, &Localizer::shared(UiLanguage::English));
            assert!(preferences.error.is_none());
            assert_eq!(settings, Settings::default());
        }
    }

    #[test]
    fn reset_metadata_and_empty_commits_share_schema_defaults() {
        for platform in Platform::ALL {
            let mut settings = Settings::defaults_for(platform);
            for row in settings
                .pages(platform)
                .into_iter()
                .flat_map(|p| p.groups)
                .flat_map(|g| g.rows)
            {
                assert_eq!(row.reset.is_some(), row.kind.value().is_some());
                let Some(reset) = row.reset else { continue };
                assert!(!reset.enabled);
                assert!(!reset.value.is_empty());
                if !row.visible || !row.enabled {
                    continue;
                }
                let value = match &row.kind {
                    PreferenceKind::Switch { active } => PreferenceValue::Bool(!active),
                    PreferenceKind::Choice { options, selected, .. } => {
                        PreferenceValue::Choice((selected + 1) % options.len() as u32)
                    }
                    PreferenceKind::Number { control, .. } => PreferenceValue::Number(control.max as f32),
                    PreferenceKind::Swatches { .. } => PreferenceValue::Text("#123456".into()),
                    PreferenceKind::Info { .. } | PreferenceKind::Link { .. } | PreferenceKind::Action { .. } | PreferenceKind::Next { .. } => unreachable!(),
                };
                settings.edit(row.id, value, platform).unwrap();
                let edited = settings.field(row.id, platform).unwrap().reset.unwrap();
                assert!(edited.enabled, "{platform:?} {:?}", row.id);
                let mut state = PreferencesState::default();
                state.edit(&mut settings, PreferenceAction::Reset { id: row.id }, platform, &Localizer::shared(UiLanguage::English));
                assert!(state.error.is_none());
                assert_eq!(settings, Settings::defaults_for(platform), "{platform:?} {:?}", row.id);
            }
            for (id, value) in [
                (
                    PreferenceId::DarkBase,
                    PreferenceValue::Text("#ABCDEF".into()),
                ),
                (PreferenceId::PanSpeed, PreferenceValue::Number(2.0)),
                (
                    PreferenceId::PredictionHorizon,
                    PreferenceValue::Number(32.0),
                ),
            ] {
                settings.edit(id, value.clone(), platform).unwrap();
                assert!(settings.field(id, platform).unwrap().reset.unwrap().enabled);
                settings
                    .edit(id, PreferenceValue::Text(String::new()), platform)
                    .unwrap();
                assert!(!settings.field(id, platform).unwrap().reset.unwrap().enabled);
                settings.edit(id, value, platform).unwrap();
                let mut state = PreferencesState::default();
                state.edit(&mut settings, PreferenceAction::Reset { id }, platform, &Localizer::shared(UiLanguage::English));
                assert!(state.error.is_none());
                assert!(!settings.field(id, platform).unwrap().reset.unwrap().enabled);
            }
            let mut state = PreferencesState::default();
            for (id, value) in [
                (PreferenceId::Theme, PreferenceValue::Choice(2)),
                (PreferenceId::Feedback, PreferenceValue::Bool(false)),
            ] {
                settings.edit(id, value, platform).unwrap();
                state.edit(&mut settings, PreferenceAction::Reset { id }, platform, &Localizer::shared(UiLanguage::English));
                assert!(state.error.is_none());
            }
            assert_eq!(settings, Settings::defaults_for(platform));
            state.edit(
                &mut settings,
                PreferenceAction::Reset {
                    id: PreferenceId::Version,
                },
                platform,
             &Localizer::shared(UiLanguage::English));
            assert!(state.error.is_some());
            settings
                .edit(
                    PreferenceId::Feedback,
                    PreferenceValue::Bool(false),
                    platform,
                )
                .unwrap();
            assert!(
                settings
                    .edit(
                        PreferenceId::PredictionHorizon,
                        PreferenceValue::Text(String::new()),
                        platform
                    )
                    .is_err()
            );
            assert!(
                settings
                    .edit(
                        PreferenceId::DarkBase,
                        PreferenceValue::Text("#invalid".into()),
                        platform
                    )
                    .is_err()
            );
            settings.validate().unwrap();
        }
    }

    fn check(text: &str) {
        assert!(
            text.chars().count() <= 54,
            "Preferences copy exceeds 54 characters: {text}"
        );
        assert_eq!(text, text.trim());
        assert!(!text.contains(['\n', '\r', '\t']));
    }

    #[test]
    fn obvious_settings_do_not_repeat_the_title_or_visible_choices() {
        for platform in [Platform::Gtk, Platform::Web, Platform::Android] {
            let settings = Settings::default();
            for id in [
                PreferenceId::Language,
                PreferenceId::Theme,
                PreferenceId::DarkBase,
                PreferenceId::LightBase,
                PreferenceId::Cursor,
                PreferenceId::BrushOutline,
                PreferenceId::PanSpeed,
                PreferenceId::ZoomSpeed,
                PreferenceId::PredictionHorizon,
                PreferenceId::Renderer,
                PreferenceId::License,
                PreferenceId::ZenIcon,
                PreferenceId::ZenShowCapy,
            ] {
                assert!(settings.field(id, platform).unwrap().description.is_empty());
            }
            assert_eq!(
                settings
                    .field(PreferenceId::DarkBase, platform)
                    .unwrap()
                    .title,
                "Dark theme base color"
            );
            assert_eq!(
                settings
                    .field(PreferenceId::LightBase, platform)
                    .unwrap()
                    .title,
                "Light theme base color"
            );
            assert!(!settings.field(PreferenceId::Feedback, platform).unwrap().description.is_empty());
        }
    }

    #[test]
    fn settings_copy_is_short_on_every_platform() {
        let settings = Settings::default();
        for platform in Platform::ALL {
            for page in settings.pages(platform) {
                check(&page.title);
                for group in page.groups {
                    check(&group.title);
                    for row in group.rows {
                        check(&row.title);
                        check(&row.description);
                        if !row.description.is_empty() {
                            assert!(
                                row.description.ends_with('.'),
                                "Use a complete sentence: {}",
                                row.description
                            );
                        }
                        if let PreferenceKind::Choice { options, .. } = row.kind {
                            for option in options {
                                check(&option);
                            }
                        }
                    }
                }
            }
            for (definition, group) in crate::shortcuts::definitions(platform) {
                check(&definition.label.resolve(&Localizer::shared(UiLanguage::English)));
                check(&group.localized_label(&Localizer::shared(UiLanguage::English)));
                let mut capture_settings = settings.clone();
                let mut keys = capture_settings.keys(&definition.id);
                if keys.len() == crate::shortcuts::MAX_SHORTCUTS {
                    keys.pop();
                    capture_settings.shortcuts.insert(definition.id.clone(), keys);
                }
                let mut state = PreferencesState::default();
                state.edit(
                    &mut capture_settings,
                    PreferenceAction::BeginShortcut { id: definition.id.clone() },
                    platform,
                 &Localizer::shared(UiLanguage::English));
                check(&state.capture.as_ref().unwrap().shortcut);
                state.capture.as_mut().unwrap().conflict = Some(definition.label.resolve(&Localizer::shared(UiLanguage::English)));
                check(
                    &state
                        .view(&capture_settings, &crate::DockLayout::default(), platform, true, None, true, &Localizer::shared(UiLanguage::English))
                        .capture
                        .unwrap()
                        .notice,
                );
                state.error = Some("Choose another key for this shortcut.".into());
                assert_eq!(
                    state
                        .view(&capture_settings, &crate::DockLayout::default(), platform, true, None, true, &Localizer::shared(UiLanguage::English))
                        .capture
                        .unwrap()
                        .notice,
                    state.error.unwrap()
                );
            }
        }
    }
}

#[cfg(test)]
mod restore_tests {
    use super::*;

    #[test]
    fn localized_restore_preserves_fieldwise_salvage_and_launch_context() {
        let localization = Localizer::shared(UiLanguage::Japanese);
        let saved = r#"{"language":{"Explicit":"en"},"theme":"dark","pan_speed":-1,"new_document":null,"version":37}"#;
        let settings = Settings::restore_localized(saved, &localization);
        assert_eq!(settings.language, LanguagePreference::Explicit(UiLanguage::English));
        assert_eq!(settings.theme, Some(crate::Theme::Dark));
        assert_eq!(settings.pan_speed, Settings::default().pan_speed);
        assert_eq!(settings.new_document, Settings::default().new_document);
        assert_eq!(settings.version, Settings::default().version);
        assert_eq!(localization.language(), UiLanguage::Japanese);
        assert_eq!(settings, Settings::restore(saved));
    }

    #[test]
    fn only_the_browser_starts_without_its_own_stroke_prediction() {
        for platform in Platform::ALL {
            let expected = Settings { platform_prediction: !platform.web(), ..Default::default() };
            assert_eq!(Settings::defaults_for(platform), expected, "{platform:?}");
            for saved in ["", "{}", r#"{"theme":"dark"}"#] {
                let restored = Settings::restore_for(platform, saved, &Localizer::shared(UiLanguage::English));
                assert_eq!(restored.platform_prediction, expected.platform_prediction, "{platform:?} {saved:?}");
            }
        }
    }

    #[test]
    fn a_saved_stroke_prediction_choice_survives_on_every_platform() {
        let english = Localizer::shared(UiLanguage::English);
        for platform in Platform::ALL {
            for chosen in [false, true] {
                let saved = serde_json::json!({ "platform_prediction": chosen }).to_string();
                assert_eq!(Settings::restore_for(platform, &saved, &english).platform_prediction, chosen, "{platform:?}");
            }
        }
    }

    #[test]
    fn resetting_stroke_prediction_returns_the_platform_default() {
        let english = Localizer::shared(UiLanguage::English);
        for platform in Platform::ALL {
            let mut settings = Settings { platform_prediction: platform.web(), ..Default::default() };
            let mut state = PreferencesState::default();
            state.edit(&mut settings, PreferenceAction::Reset { id: PreferenceId::PlatformPrediction }, platform, &english);
            assert_eq!(settings.platform_prediction, !platform.web(), "{platform:?}");
        }
    }

    #[test]
    fn saved_settings_keep_every_field_this_build_reads() {
        let chosen = Settings {
            theme: Some(Theme::Dark),
            zoom_speed: 2.0,
            snap_rotation: false,
            zen_show_capy: false,
            pan_speed: 1.5,
            ..Default::default()
        };
        let mut saved = serde_json::to_value(&chosen).unwrap();
        assert_eq!(Settings::restore(&saved.to_string()), chosen);
        saved["retired_setting"] = serde_json::json!(true);
        saved["pan_speed"] = serde_json::json!(-1.0);
        assert_eq!(
            Settings::restore(&saved.to_string()),
            Settings {
                pan_speed: 1.0,
                ..chosen
            }
        );
        for saved in ["", "not json", "null", "[]", r#"{"version":2}"#, r#"{"shortcuts":7}"#] {
            assert_eq!(Settings::restore(saved), Settings::default(), "{saved}");
        }
    }
}

#[cfg(test)]
mod localization_tests {
    use super::*;

    #[test]
    fn refused_keymap_language_refresh_retains_reason_and_existing_candidate() {
        let english = Localizer::shared(UiLanguage::English);
        let mut settings = Settings::default();
        let mut state = PreferencesState::default();
        let text = crate::keymaps::export(&settings);
        assert!(state.edit(&mut settings, PreferenceAction::ImportKeymap { text }, Platform::Gtk, &english));
        let candidate = state.keymap_import.as_ref().unwrap().applied(&settings);
        let before = settings.clone();
        for text in [format!("{}{{broken 日本語", " ".repeat(1024 * 1024)), r#"{"format":"unsupported","version":1}"#.into(), r#"{"format":"capycanvas-keymap","version":999}"#.into()] {
            assert!(!state.edit(&mut settings, PreferenceAction::ImportKeymap { text }, Platform::Gtk, &english));
            let Some(PreferenceErrorSource::KeymapImport(reason)) = state.error_source.clone() else { panic!("keymap refusal must retain its reason"); };
            for &language in SHIPPED_LANGUAGES {
                let localizer = Localizer::shared(language);
                state.set_localization(&settings, Platform::Gtk, &localizer);
                assert_eq!(state.error.as_ref(), Some(&reason.message(&localizer)));
                assert_eq!(state.keymap_import.as_ref().unwrap().applied(&settings), candidate);
                assert_eq!(settings, before);
            }
        }
    }

    #[test]
    fn language_refresh_preserves_validation_and_search_drafts() {
        let english = Localizer::shared(UiLanguage::English);
        let mut state = PreferencesState {
            page: SettingsPage::Input,
            reveal: Some(PreferenceId::PanSpeed),
            query: "Literal 日本語 🖌".into(),
            searching: true,
            search_choice: Some(12),
            shortcut_query: "User text 日本語".into(),
            ..Default::default()
        };
        let mut settings = Settings::default();
        let action = PreferenceAction::Edit { id: PreferenceId::PanSpeed, value: PreferenceValue::Text("１，５".into()) };
        state.edit(&mut settings, action.clone(), Platform::Gtk, &english);
        let error = state.error.clone().unwrap();
        let before = settings.clone();
        for language in [UiLanguage::Japanese, UiLanguage::Korean, UiLanguage::English] {
            let l = Localizer::shared(language);
            state.set_localization(&settings, Platform::Gtk, &l);
            let mut expected = PreferencesState::default();
            expected.edit(&mut settings.clone(), action.clone(), Platform::Gtk, &l);
            assert_eq!(state.error, expected.error);
            assert_eq!(settings, before);
            assert_eq!(state.page, SettingsPage::Input);
            assert_eq!(state.reveal, Some(PreferenceId::PanSpeed));
            assert_eq!(state.query, "Literal 日本語 🖌");
            assert!(state.searching);
            assert_eq!(state.search_choice, Some(12));
            assert_eq!(state.shortcut_query, "User text 日本語");
        }
        assert!(state.edit(&mut settings, PreferenceAction::Edit { id: PreferenceId::Language, value: PreferenceValue::Choice(2) }, Platform::Gtk, &english));
        assert_eq!(state.error.as_ref(), Some(&error));
        state.set_error(MessageId::SETTINGS_NATIVE_PREDICTION_UNAVAILABLE, &english);
        let japanese = Localizer::shared(UiLanguage::Japanese);
        state.set_localization(&settings, Platform::Gtk, &japanese);
        assert_eq!(state.error.as_ref().unwrap(), &japanese.text(MessageId::SETTINGS_NATIVE_PREDICTION_UNAVAILABLE).to_string());
        let key = KeyChord::new("enter", Default::default());
        state.edit(&mut settings, PreferenceAction::SearchShortcutKey { chord: key.clone().into() }, Platform::Gtk, &english);
        state.shortcut_page.context = Some(ToolCategory::Drawing);
        state.shortcut_page.show = crate::ShortcutShow::Customized;
        state.set_localization(&settings, Platform::Gtk, &japanese);
        assert_eq!(state.shortcut_query, key.localized_label(Platform::Gtk, &japanese));
        assert_eq!(state.shortcut_page.key, Some(key));
        assert_eq!(state.shortcut_page.context, Some(ToolCategory::Drawing));
        assert_eq!(state.shortcut_page.show, crate::ShortcutShow::Customized);
    }

    #[test]
    fn language_refresh_keeps_shortcut_conflicts_and_confirmation() {
        let english = Localizer::shared(UiLanguage::English);
        for platform in [Platform::Gtk, Platform::Web, Platform::Android, Platform::Windows] {
            let mut settings = Settings::default();
            let mut state = PreferencesState::default();
            state.edit(&mut settings, PreferenceAction::BeginShortcut { id: CommandId::Redo.shortcut_id() }, platform, &english);
            let chord = settings.keys(&CommandId::Undo.shortcut_id()).first().unwrap().clone();
            state.record(&mut settings, chord.clone(), platform, &english);
            state.edit(&mut settings, PreferenceAction::ConfirmShortcut { replace: false, shown: None }, platform, &english);
            let before = settings.clone();
            for &language in SHIPPED_LANGUAGES {
                let l = Localizer::shared(language);
                state.set_localization(&settings, platform, &l);
                let capture = state.capture.as_ref().unwrap();
                assert_eq!(capture.chord.as_ref(), Some(&chord));
                assert_eq!(capture.label, CommandId::Redo.localized_label(&l).to_string());
                assert_eq!(capture.conflict.as_ref().unwrap(), &CommandId::Undo.localized_label(&l).to_string());
                let view = state.view(&settings, &crate::DockLayout::default(), platform, true, None, true, &l);
                assert_eq!(view.capture_icon, Some(crate::ShortcutCaptureIcon::Warning));
                assert_eq!(view.capture.unwrap().notice, state.error.clone().unwrap());
                assert_eq!(settings, before);
            }
            state.set_localization(&settings, platform, &english);
            let confirm = state.capture.as_ref().unwrap().confirm_action();
            state.edit(&mut settings, confirm, platform, &english);
            assert!(state.error.is_none());
            assert!(state.capture.is_none());
            assert!(settings.keys(&CommandId::Redo.shortcut_id()).contains(&chord));
            assert!(!settings.keys(&CommandId::Undo.shortcut_id()).contains(&chord));
        }
    }

    #[test]
    fn language_refresh_keeps_rejected_keys_and_enter_escape_behavior() {
        let english = Localizer::shared(UiLanguage::English);
        let japanese = Localizer::shared(UiLanguage::Japanese);
        let mut settings = Settings::default();
        let mut state = PreferencesState::default();
        let id = CommandId::Undo.shortcut_id();
        state.edit(&mut settings, PreferenceAction::BeginShortcut { id: id.clone() }, Platform::Web, &english);
        state.set_localization(&settings, Platform::Web, &japanese);
        assert_eq!(state.capture.as_ref().unwrap().shortcut, japanese.text(MessageId::SETTINGS_PRESS_A_NEW_KEY_COMBINATION).to_string());
        let reserved = KeyChord::new("w", crate::Modifiers { command: true, ..Default::default() });
        state.record(&mut settings, reserved.clone(), Platform::Web, &english);
        state.set_localization(&settings, Platform::Web, &japanese);
        let capture = state.capture.as_ref().unwrap();
        assert!(capture.chord.is_none());
        assert_eq!(capture.error.as_ref().unwrap(), &japanese.text(MessageId::SETTINGS_THIS_SHORTCUT_IS_RESERVED_BY_THE_BROWSER).to_string());
        assert_eq!(capture.shortcut, reserved.localized_label(Platform::Web, &japanese));
        let enter = KeyChord::new("enter", Default::default());
        state.record(&mut settings, enter.clone(), Platform::Web, &japanese);
        state.set_localization(&settings, Platform::Web, &english);
        assert_eq!(state.capture.as_ref().unwrap().chord.as_ref(), Some(&enter));
        let confirm = state.capture.as_ref().unwrap().confirm_action();
        state.edit(&mut settings, confirm, Platform::Web, &english);
        assert!(settings.keys(&id).contains(&enter));
        state.edit(&mut settings, PreferenceAction::BeginShortcut { id }, Platform::Web, &english);
        state.set_localization(&settings, Platform::Web, &japanese);
        state.record(&mut settings, KeyChord::new("escape", Default::default()), Platform::Web, &japanese);
        assert!(state.capture.is_none());
    }

    #[test]
    fn language_refresh_preserves_refused_picker_and_modifier_drafts() {
        let english = Localizer::shared(UiLanguage::English);
        let japanese = Localizer::shared(UiLanguage::Japanese);
        let mut settings = Settings::default();
        let mut state = PreferencesState::default();
        let action = PreferenceAction::ChooseAction { id: "literal unknown action 日本語".into() };
        for pen in [true, false] {
            if pen {
                state.edit(&mut settings, PreferenceAction::OpenPenButtonPicker { trigger: "pen.button.primary".into(), category: Some(ToolCategory::Drawing) }, Platform::Gtk, &english);
            } else {
                let key = settings.hold_keys(Platform::Gtk).first().unwrap().key.clone();
                state.edit(&mut settings, PreferenceAction::OpenModifierPicker { key, category: Some(ToolCategory::Drawing) }, Platform::Gtk, &english);
            }
            state.edit(&mut settings, PreferenceAction::SearchActionPicker { query: "literal 日本語".into() }, Platform::Gtk, &english);
            state.edit(&mut settings, action.clone(), Platform::Gtk, &english);
            assert!(state.error.is_some());
            let picker = state.shortcut_page.picker.clone();
            let pen_picker = state.shortcut_page.pen_picker.clone();
            let modifier_picker = state.shortcut_page.modifier_picker.clone();
            state.set_localization(&settings, Platform::Gtk, &japanese);
            assert_eq!(state.shortcut_page.picker, picker);
            assert_eq!(state.shortcut_page.pen_picker, pen_picker);
            assert_eq!(state.shortcut_page.modifier_picker, modifier_picker);
            state.edit(&mut settings, PreferenceAction::CloseActionPicker, Platform::Gtk, &japanese);
        }
        state.edit(&mut settings, PreferenceAction::AddModifierKey, Platform::Gtk, &english);
        let key = settings.hold_keys(Platform::Gtk).first().unwrap().key.clone();
        state.record(&mut settings, key.clone(), Platform::Gtk, &english);
        state.set_localization(&settings, Platform::Gtk, &japanese);
        let capture = state.capture.as_ref().unwrap();
        assert!(capture.existing);
        assert_eq!(capture.chord.as_ref(), Some(&key));
        assert_eq!(capture.label, japanese.text(MessageId::SETTINGS_NEW_MODIFIER_KEY).to_string());
        let view = state.view(&settings, &crate::DockLayout::default(), Platform::Gtk, true, None, true, &japanese);
        assert_eq!(view.capture_icon, Some(crate::ShortcutCaptureIcon::Information));
        assert_eq!(view.capture.unwrap().notice, japanese.text(MessageId::SETTINGS_ALREADY_A_MODIFIER_KEY).to_string());
    }

    #[test]
    fn launch_icon_reads_only_a_saved_zen_icon() {
        for (icon, _) in ZenIcon::CHOICES {
            let saved = serde_json::to_string(&Settings { zen_icon: icon, ..Settings::default() }).unwrap();
            assert_eq!(Settings::launch_icon(&saved), icon);
        }
        for saved in ["", "{", "[]", r#"{"zen_icon":"dancing"}"#, r#"{"zen_icon":3}"#] {
            assert_eq!(Settings::launch_icon(saved), ZenIcon::LookingUp);
        }
        assert_eq!(Settings::launch_icon(&format!(r#"{{"zen_icon":"sleeping","pad":"{}"}}"#, "x".repeat(Settings::MAX_FILE_BYTES))), ZenIcon::LookingUp);
    }

    #[test]
    fn language_preferences_restore_only_shipped_choices() {
        assert_eq!(Settings::default().language, LanguagePreference::System);
        let mut settings = Settings::default();
        for &language in SHIPPED_LANGUAGES {
            settings.language = LanguagePreference::Explicit(language);
            let saved = serde_json::to_string(&settings).unwrap();
            assert_eq!(Settings::restore(&saved), settings);
        }
        assert_eq!(Settings::restore(r#"{"language":{"Explicit":"unknown"}}"#).language, LanguagePreference::System);
        for language in UiLanguage::ALL.into_iter().filter(|language| !SHIPPED_LANGUAGES.contains(language)) {
            let saved = serde_json::json!({"language": LanguagePreference::Explicit(language)}).to_string();
            assert_eq!(Settings::restore(&saved).language, LanguagePreference::System);
        }
    }

    #[test]
    fn language_edit_and_reset_preserve_active_context() {
        let localizer = Localizer::shared(UiLanguage::English);
        let mut state = PreferencesState::default();
        let mut settings = Settings::default();
        for (index, &language) in SHIPPED_LANGUAGES.iter().enumerate() {
            state.edit(&mut settings, PreferenceAction::Edit { id: PreferenceId::Language, value: PreferenceValue::Choice(index as u32 + 1) }, Platform::Gtk, &localizer);
            assert!(state.error.is_none());
            assert_eq!(settings.language, LanguagePreference::Explicit(language));
            assert_eq!(localizer.language(), UiLanguage::English);
            let row = settings.localized_field(PreferenceId::Language, Platform::Gtk, &localizer).unwrap();
            assert!(row.reset.unwrap().enabled);
        }
        state.edit(&mut settings, PreferenceAction::Reset { id: PreferenceId::Language }, Platform::Gtk, &localizer);
        assert_eq!(settings.language, LanguagePreference::System);
        assert!(!settings.localized_field(PreferenceId::Language, Platform::Gtk, &localizer).unwrap().reset.unwrap().enabled);
    }

    #[test]
    fn preference_search_matches_translated_and_canonical_labels() {
        let localizer = Localizer::shared(UiLanguage::Japanese);
        for query in ["言語", "ＬＡＮＧＵＡＧＥ"] {
            let state = PreferencesState { query: query.into(), ..Default::default() };
            let view = state.view(&Settings::default(), &crate::DockLayout::default(), Platform::Gtk, true, None, true, &localizer);
            assert!(view.search_results.iter().any(|result| result.title == "言語"));
        }
    }

    #[test]
    fn preference_search_keeps_canonical_shortcut_and_trigger_actions() {
        let localizer = Localizer::shared(UiLanguage::Japanese);
        let mut settings = Settings::default();
        crate::shortcut_page::set_pen_button_localized(&mut settings, Platform::Gtk, "pen.button.primary", None, "command.Eyedropper", &localizer).unwrap();
        for query in ["Undo", "元に戻す"] {
            let state = PreferencesState { query: query.into(), ..Default::default() };
            let view = state.view(&settings, &crate::DockLayout::default(), Platform::Gtk, true, None, true, &localizer);
            let opens = |result: &PreferenceSearchResult, target: PreferenceAction| matches!(&result.action, PreferenceAction::OpenResult { action, .. } if **action == target);
            assert!(view.search_results.iter().any(|result| opens(result, PreferenceAction::EditShortcut { id: crate::CommandId::Undo.shortcut_id() })));
            let trigger = view.shortcut_page.triggers.iter().find(|trigger| trigger.id == "touch.tap.2").unwrap();
            assert!(view.search_results.iter().any(|result| result.title == trigger.label && opens(result, PreferenceAction::Page { page: SettingsPage::Touch })));
        }
        for query in ["Sample color", "色を取得"] {
            let state = PreferencesState { query: query.into(), ..Default::default() };
            let view = state.view(&settings, &crate::DockLayout::default(), Platform::Gtk, true, None, true, &localizer);
            let trigger = view.shortcut_page.triggers.iter().find(|trigger| trigger.id == "pen.button.primary").unwrap();
            assert!(view.search_results.iter().any(|result| result.title == trigger.label && matches!(&result.action,
                PreferenceAction::OpenResult { action, .. } if **action == PreferenceAction::Page { page: SettingsPage::Input })));
        }
    }

    #[test]
    fn preference_search_normalizes_compatibility_characters() {
        let localizer = Localizer::shared(UiLanguage::English);
        let state = PreferencesState { query: "ＣＯＬＯＲ ＴＨＥＭＥ".into(), ..Default::default() };
        let view = state.view(&Settings::default(), &crate::DockLayout::default(), Platform::Gtk, true, None, true, &localizer);
        assert!(view.search_results.iter().any(|result| result.title == "Color theme"));
    }
}

#[cfg(test)]
mod launch_language_tests {
    use super::Settings;
    use crate::{LanguagePreference, UiLanguage};
    #[test]
    fn saved_launch_preference_is_data_only_and_matches_fieldwise_salvage() {
        for saved in ["", "broken", "[]", "{}", r#"{"language":"broken"}"#, r#"{"language":{"Explicit":"unknown"}}"#] {
            assert_eq!(Settings::language_preference(saved), LanguagePreference::System);
        }
        for saved in [r#"{"language":{"Explicit":"en"},"pan_speed":"broken"}"#, r#"{"language":{"Explicit":"en"},"pan_speed":-5,"version":999}"#] {
            assert_eq!(Settings::language_preference(saved), LanguagePreference::Explicit(UiLanguage::English));
        }
        for language in UiLanguage::ALL {
            let expected = if crate::localization::SHIPPED_LANGUAGES.contains(&language) { LanguagePreference::Explicit(language) } else { LanguagePreference::System };
            for other_fields in [serde_json::json!({}), serde_json::json!({"zoom_speed": "broken", "pan_speed": -1, "new_document": null, "version": 999})] {
                let mut fields = other_fields;
                fields["language"] = serde_json::to_value(LanguagePreference::Explicit(language)).unwrap();
                let saved = fields.to_string();
                assert_eq!(Settings::language_preference(&saved), expected);
                assert_eq!(Settings::restore(&saved).language, expected);
            }
        }
    }
}

#[cfg(test)]
mod numeric_input_tests {
    use super::*;

    #[test]
    fn settings_numeric_text_accepts_width_and_keeps_invalid_edits_unchanged() {
        let localization = Localizer::shared(UiLanguage::English);
        let mut settings = Settings::default();
        let before = settings.clone();
        for text in ["２３", "１２３", "５", "１＋１", "１，５", "２ ×", "ＮａＮ", "ｉｎｆ", "ﷺﷺﷺﷺﷺﷺﷺﷺﷺﷺﷺﷺ"] {
            assert!(settings.localized_edit(PreferenceId::PanSpeed, PreferenceValue::Text(text.into()), Platform::Gtk, &localization).is_err(), "{text}");
            assert_eq!(settings, before);
        }
        for text in ["1.5", "１．５", "１。５"] {
            settings.localized_edit(PreferenceId::PanSpeed, PreferenceValue::Text(text.into()), Platform::Gtk, &localization).unwrap();
            assert_eq!(settings.pan_speed, 1.5);
        }
        settings.validate_localized(&localization).unwrap();
    }
}

#[cfg(test)]
mod watercolor_drying_saved_state_tests {
    use super::*;

    #[test]
    fn watercolor_drying_omits_default_round_trips_and_salvages_invalid_or_newer_values() {
        let defaults = Settings::default();
        assert_eq!(defaults.watercolor_drying, WatercolorDrying::default());
        assert_eq!(defaults.watercolor_drying.evaporation().to_bits(), 1.0f32.to_bits());
        let saved_default = serde_json::to_value(&defaults).unwrap();
        assert!(saved_default.get("watercolor_drying").is_none());

        let custom = Settings { watercolor_drying: WatercolorDrying::timed(45.0), wheel_zoom: true, ..Settings::default() };
        let saved_custom = serde_json::to_string(&custom).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&saved_custom).unwrap()["watercolor_drying"],
            serde_json::json!({"mode": "timed", "seconds": 45.0})
        );
        let restored = Settings::restore(&saved_custom);
        assert_eq!(restored.watercolor_drying, WatercolorDrying::timed(45.0));
        assert!(restored.wheel_zoom);

        let max_valid = Settings { watercolor_drying: WatercolorDrying::timed(300.0), wheel_zoom: true, ..Settings::default() };
        let saved_max = serde_json::to_string(&max_valid).unwrap();
        let restored_max = Settings::restore(&saved_max);
        assert_eq!(restored_max.watercolor_drying, WatercolorDrying::timed(300.0));
        assert!(restored_max.wheel_zoom);

        let with_extra = Settings::restore(r#"{"watercolor_drying":{"mode":"timed","seconds":60.0,"extra":true},"wheel_zoom":true}"#);
        assert_eq!(with_extra.watercolor_drying, WatercolorDrying::timed(60.0));
        assert!(with_extra.wheel_zoom);

        let missing = Settings::restore(r#"{"wheel_zoom":true}"#);
        assert_eq!(missing.watercolor_drying, WatercolorDrying::default());
        assert!(missing.wheel_zoom);

        for invalid in [
            r#"{"watercolor_drying":{"mode":"never"},"wheel_zoom":true}"#,
            r#"{"watercolor_drying":{"mode":"timed","seconds":0.0},"wheel_zoom":true}"#,
            r#"{"watercolor_drying":{"mode":"timed","seconds":2.9},"wheel_zoom":true}"#,
            r#"{"watercolor_drying":{"mode":"timed","seconds":301.0},"wheel_zoom":true}"#,
            r#"{"watercolor_drying":{"mode":"timed","seconds":"fast"},"wheel_zoom":true}"#,
            r#"{"watercolor_drying":{"mode":"future"},"wheel_zoom":true}"#,
            r#"{"watercolor_drying":null,"wheel_zoom":true}"#,
            r#"{"watercolor_drying":42,"wheel_zoom":true}"#,
        ] {
            let salvaged = Settings::restore(invalid);
            assert_eq!(salvaged.watercolor_drying, WatercolorDrying::default(), "{invalid}");
            assert!(salvaged.wheel_zoom, "{invalid}");
        }
    }

    #[test]
    fn saved_added_folder_constructor_matches_reader_and_accepts_apple_bookmarks_and_drive_roots() {
        let apple_bookmark = format!("bookmark:{}", "ab".repeat(3072));
        assert!(apple_bookmark.len() > 4096);
        let folder = SavedAddedFolder::new(
            crate::gallery::FolderId("added-apple".into()),
            "Comics".into(),
            Some("iCloud".into()),
            apple_bookmark.clone(),
        )
        .unwrap();
        let drive = SavedAddedFolder::new(
            crate::gallery::FolderId("added-drive".into()),
            "E:".into(),
            None,
            r"E:\".into(),
        )
        .unwrap();
        let settings = Settings {
            gallery_added_folders: vec![folder.clone(), drive.clone()],
            ..Settings::default()
        };
        let saved = serde_json::to_string(&settings).unwrap();
        let restored = Settings::restore(&saved);
        assert_eq!(restored.gallery_added_folders, vec![folder, drive]);

        assert!(
            SavedAddedFolder::new(
                crate::gallery::FolderId("added-empty".into()),
                "   ".into(),
                None,
                r"E:\".into(),
            )
            .is_err()
        );
        assert!(
            SavedAddedFolder::new(
                crate::gallery::FolderId("added-huge".into()),
                "Huge".into(),
                None,
                "a".repeat(SAVED_ADDED_FOLDER_MAX_TOKEN_LEN + 1),
            )
            .is_err()
        );
    }

    #[test]
    fn palm_rejection_settings_default_leniently_and_show_on_touch_page() {
        let missing = Settings::restore(r#"{"version":1,"finger_drawing":"off"}"#);
        assert_eq!(missing.drawing_hand, DrawingHand::Auto);
        assert!(!missing.ignore_fingers_on_controls);

        let unknown = Settings::restore(r#"{"version":1,"drawing_hand":"ambidextrous","ignore_fingers_on_controls":"yes"}"#);
        assert_eq!(unknown.drawing_hand, DrawingHand::Auto);
        assert!(!unknown.ignore_fingers_on_controls);

        let valid = Settings::restore(r#"{"version":1,"drawing_hand":"left","ignore_fingers_on_controls":true}"#);
        assert_eq!(valid.drawing_hand, DrawingHand::Left);
        assert!(valid.ignore_fingers_on_controls);

        let default_json = serde_json::to_string(&Settings::default()).unwrap();
        assert!(!default_json.contains("drawing_hand") && !default_json.contains("ignore_fingers_on_controls"));

        let loc = Localizer::shared(UiLanguage::English);
        let touch_page = Settings::default()
            .localized_pages(Platform::Ios, &loc)
            .into_iter()
            .find(|p| p.id == SettingsPage::Touch)
            .unwrap();
        assert_eq!(touch_page.groups[1].title, "Palm rejection");
        let ids: Vec<_> = touch_page.groups[1].rows.iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![PreferenceId::IgnoreFingersOnControls, PreferenceId::DrawingHand]);
        assert!(Settings::default().localized_field(PreferenceId::DrawingHand, Platform::Mac, &loc).is_err());
    }
}
