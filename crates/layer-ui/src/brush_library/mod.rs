use crate::localization::{Localizer, MessageId};
use crate::tools::{Tool, ToolGroup, ToolMemory};
use crate::UiAction;
use layer_core::authored::PortableId;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

mod history;
mod memory;
mod ops;
mod resolved;
mod view;

pub use history::{BrushFieldChanges, BrushHistoryPatch, BrushValuesDelta, MapDelta, OrderDelta, OrderSlot};
pub(crate) use history::{same_own_brush, BrushWindowHistory, DrawingPoint, QueuedBrushInput};
pub(crate) use memory::LibraryFaces;
pub use ops::{BrushLibraryAction, BrushLibraryOp, BrushLibraryReceipt, BrushOpEffect};
pub(crate) use ops::{count_name, counted, SlotDelta};
pub use resolved::ResolvedLibrary;
pub use view::{
    AboutBrushField, BrushLibrarySheetView, BrushLibraryView, LibraryBrushRow, LibraryHeading, LibraryRename, LibrarySetRow,
    LibraryReveal, LibrarySideRow, RowMark, RowPlace, RowSteps, SideDrop,
};
pub(crate) use view::{lib_action, BrushLibrarySheet};

pub const OWN_SET_FIRST: u32 = 1;
pub const MAX_RECENT_BRUSHES: usize = 8;
pub const SET_NAME_LIMIT: usize = 60;
pub(crate) const ERASER_HOME: SetKey = SetKey::Builtin(ToolGroup::Eraser);

pub const LIBRARY_TOOLS: [Tool; 8] = [
    Tool::Pen, Tool::Pencil, Tool::Brush, Tool::Airbrush,
    Tool::Eraser, Tool::Blend, Tool::Liquify, Tool::Clone,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushSetFamily {
    Drawing,
    Sculpt,
    Eraser,
}

impl BrushSetFamily {
    pub const ALL: [Self; 2] = [Self::Drawing, Self::Sculpt];

    pub fn of_tool(tool: Tool) -> Option<Self> {
        match library_tool(tool) {
            Tool::Pen | Tool::Pencil | Tool::Brush | Tool::Airbrush => Some(Self::Drawing),
            Tool::Blend | Tool::Liquify | Tool::Clone => Some(Self::Sculpt),
            _ => None,
        }
    }

    pub fn tools(self) -> &'static [Tool] {
        match self {
            Self::Drawing => &[Tool::Pen, Tool::Pencil, Tool::Brush, Tool::Airbrush],
            Self::Sculpt => &[Tool::Blend, Tool::Liquify, Tool::Clone],
            Self::Eraser => &[Tool::Eraser],
        }
    }

    pub fn default_tool(self) -> Tool {
        match self {
            Self::Drawing => Tool::Brush,
            Self::Sculpt => Tool::Blend,
            Self::Eraser => Tool::Eraser,
        }
    }

    pub fn default_builtins(self) -> &'static [ToolGroup] {
        match self {
            Self::Drawing => &[
                ToolGroup::Pencil,
                ToolGroup::Pen,
                ToolGroup::Ink,
                ToolGroup::Marker,
                ToolGroup::Charcoal,
                ToolGroup::Pastel,
                ToolGroup::Watercolor,
                ToolGroup::Paint,
                ToolGroup::Oil,
                ToolGroup::Airbrush,
                ToolGroup::Texture,
            ],
            Self::Sculpt => &[
                ToolGroup::Blend,
                ToolGroup::WetPaint,
                ToolGroup::Effects,
                ToolGroup::Liquify,
                ToolGroup::Retouch,
            ],
            Self::Eraser => &[ToolGroup::Eraser],
        }
    }

    pub fn default_set(self) -> SetKey {
        SetKey::Builtin(self.default_builtins()[0])
    }

    pub fn title(self, l: &Localizer) -> Arc<str> {
        l.text(match self {
            Self::Drawing => MessageId::BRUSH_LIBRARY_TITLE,
            Self::Sculpt => MessageId::BRUSH_LIBRARY_BLENDERS_TITLE,
            Self::Eraser => MessageId::BRUSH_LIBRARY_ERASERS_TITLE,
        })
    }
}

pub fn library_tool(tool: Tool) -> Tool {
    match tool { Tool::Heal | Tool::SpotHeal => Tool::Clone, other => other }
}

pub fn library_tool_label(tool: Tool, l: &Localizer) -> Arc<str> {
    match library_tool(tool) {
        Tool::Clone => ToolGroup::Retouch.localized_label(l),
        other => other.command().localized_label(l),
    }
}

pub fn library_tool_icon(tool: Tool) -> &'static str {
    match library_tool(tool) {
        Tool::Pen => ToolGroup::Pen.icon(),
        Tool::Pencil => ToolGroup::Pencil.icon(),
        Tool::Brush => ToolGroup::Paint.icon(),
        Tool::Airbrush => ToolGroup::Airbrush.icon(),
        Tool::Eraser => ToolGroup::Eraser.icon(),
        Tool::Blend => ToolGroup::Blend.icon(),
        Tool::Liquify => ToolGroup::Liquify.icon(),
        Tool::Clone | Tool::Heal | Tool::SpotHeal => ToolGroup::Retouch.icon(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SetKey { Builtin(ToolGroup), Own(u32) }

impl SetKey {
    pub fn is_own(self) -> bool { matches!(self, Self::Own(_)) }
    pub fn is_valid_id(self) -> bool {
        match self { Self::Builtin(_) => true, Self::Own(id) => (OWN_SET_FIRST..u32::MAX).contains(&id) }
    }
    pub fn key_string(self) -> String { self.to_string() }
}

impl fmt::Display for SetKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Builtin(group) => {
                let raw = serde_json::to_value(group).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
                write!(f, "builtin:{raw}")
            }
            Self::Own(id) => write!(f, "own:{id}"),
        }
    }
}

impl FromStr for SetKey {
    type Err = &'static str;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if let Some(name) = value.strip_prefix("builtin:") {
            serde_json::from_value::<ToolGroup>(serde_json::Value::String(name.into()))
                .map(Self::Builtin).map_err(|_| "Invalid built-in set key")
        } else if let Some(rest) = value.strip_prefix("own:") {
            let id: u32 = rest.parse().map_err(|_| "Invalid own set key")?;
            (OWN_SET_FIRST..u32::MAX).contains(&id).then_some(Self::Own(id)).ok_or("Invalid own set key")
        } else {
            Err("Invalid set key")
        }
    }
}

impl Serialize for SetKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> { serializer.collect_str(self) }
}

impl<'de> Deserialize<'de> for SetKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?.parse().map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LibraryKey { #[default] Main, Own(PortableId) }

impl LibraryKey {
    pub fn is_main(&self) -> bool { *self == Self::Main }
    pub fn own(self) -> Option<PortableId> {
        match self { Self::Main => None, Self::Own(id) => Some(id) }
    }
}

impl fmt::Display for LibraryKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self { Self::Main => f.write_str("main"), Self::Own(id) => write!(f, "uid:{id}") }
    }
}

impl FromStr for LibraryKey {
    type Err = &'static str;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value == "main" { return Ok(Self::Main); }
        value.strip_prefix("uid:").and_then(|id| id.parse().ok()).map(Self::Own).ok_or("Invalid brush library key")
    }
}

impl Serialize for LibraryKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> { serializer.collect_str(self) }
}

impl<'de> Deserialize<'de> for LibraryKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?.parse().map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnLibrary { pub name: String }

pub(crate) fn valid_library_name(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= SET_NAME_LIMIT
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnSet {
    pub id: u32,
    pub tool: Tool,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::or_default")]
    pub show_under: Option<Tool>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::or_default")]
    pub origin: Option<ToolGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::or_default")]
    pub uid: Option<PortableId>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "crate::tools::is_zero")]
    pub generation: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrushMeta {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::or_default")]
    pub maker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::or_default")]
    pub pack: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::or_default")]
    pub original_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::or_default")]
    pub source_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::or_default")]
    pub source_uid: Option<PortableId>,
}

impl BrushMeta {
    pub fn is_empty(&self) -> bool {
        self.maker.is_none() && self.pack.is_none() && self.original_name.is_none()
            && self.source_file.is_none() && self.source_uid.is_none()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LibraryPage { Library, #[default] Brush }

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LibrarySource { Set { set: SetKey }, Recent, Search { query: String } }

impl Default for LibrarySource {
    fn default() -> Self { Self::Set { set: SetKey::Builtin(ToolGroup::Pen) } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushSwipeTone { Standard, Destructive }

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushSwipeAction {
    pub id: &'static str,
    pub label: Arc<str>,
    pub tone: BrushSwipeTone,
    pub enabled: bool,
    pub action: UiAction,
}

fn swipe_action(id: &'static str, label: Arc<str>, tone: BrushSwipeTone, action: UiAction) -> BrushSwipeAction {
    BrushSwipeAction { id, label, tone, enabled: true, action }
}

impl BrushSwipeAction {
    pub fn brush_actions(id: u32, own: bool, share_preferred: bool, l: &Localizer) -> Vec<BrushSwipeAction> {
        let menu = |action| UiAction::BrushSettings { action: crate::BrushSettingsAction::Menu { id, action } };
        let lib = |action| UiAction::BrushLibrary { action };
        let mut actions = vec![
            swipe_action(
                if share_preferred { "share" } else { "export" },
                l.text(if share_preferred { MessageId::BRUSH_LIBRARY_SHARE_ACTION } else { MessageId::BRUSH_LIBRARY_EXPORT_ACTION }),
                BrushSwipeTone::Standard,
                lib(BrushLibraryAction::RequestExport { target: crate::brush_pack::BrushExportTarget::Brush { id } }),
            ),
            swipe_action("duplicate", l.text(MessageId::BRUSH_MENU_DUPLICATE), BrushSwipeTone::Standard, menu(crate::brush_settings::BrushMenuAction::Duplicate)),
        ];
        if own {
            actions.push(swipe_action("delete", l.text(MessageId::BRUSH_MENU_DELETE), BrushSwipeTone::Destructive, menu(crate::brush_settings::BrushMenuAction::Delete)));
        }
        actions
    }
    pub fn recent_brush_actions(id: u32, pinned: bool, in_set: bool, l: &Localizer) -> Vec<BrushSwipeAction> {
        let lib = |action| UiAction::BrushLibrary { action };
        let pin = if pinned {
            swipe_action("unpin", l.text(MessageId::BRUSH_LIBRARY_UNPIN_SHORT), BrushSwipeTone::Standard, lib(BrushLibraryAction::UnpinBrush { id }))
        } else {
            swipe_action("pin", l.text(MessageId::BRUSH_LIBRARY_PIN_SHORT), BrushSwipeTone::Standard, lib(BrushLibraryAction::PinBrush { id }))
        };
        let show = in_set.then(|| swipe_action("show", l.text(MessageId::BRUSH_LIBRARY_SHOW_SHORT), BrushSwipeTone::Standard, lib(BrushLibraryAction::ShowInLibrary { id })));
        std::iter::once(pin).chain(show).collect()
    }
    pub fn set_actions(set: SetKey, brushes: &[u32], l: &Localizer) -> Vec<BrushSwipeAction> {
        let lib = |action| UiAction::BrushLibrary { action };
        let mut actions = vec![
            swipe_action("duplicate", l.text(MessageId::BRUSH_MENU_DUPLICATE), BrushSwipeTone::Standard, lib(BrushLibraryAction::DuplicateSet { set })),
        ];
        if set.is_own() {
            actions.push(swipe_action("delete", l.text(MessageId::BRUSH_MENU_DELETE), BrushSwipeTone::Destructive, lib(BrushLibraryAction::DeleteSet { set, brushes: brushes.into() })));
        }
        actions
    }
}

pub(crate) fn default_set_order(memory: &ToolMemory) -> Vec<SetKey> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for family in BrushSetFamily::ALL {
        for &group in family.default_builtins() {
            let key = SetKey::Builtin(group);
            if seen.insert(key) { out.push(key); }
        }
    }
    for group in ToolGroup::ALL {
        let key = SetKey::Builtin(group);
        if seen.insert(key) { out.push(key); }
    }
    for &id in memory.sets.keys() {
        if (OWN_SET_FIRST..u32::MAX).contains(&id) {
            let key = SetKey::Own(id);
            if seen.insert(key) { out.push(key); }
        }
    }
    out
}

pub(crate) fn seed_set_order_from_legacy(
    memory: &ToolMemory,
    family_layouts: &BTreeMap<BrushSetFamily, Vec<SetKey>>,
    layouts: &BTreeMap<Tool, Vec<SetKey>>,
) -> Vec<SetKey> {
    let mut known = BTreeSet::new();
    for group in ToolGroup::ALL { known.insert(SetKey::Builtin(group)); }
    for &id in memory.sets.keys() {
        if (OWN_SET_FIRST..u32::MAX).contains(&id) { known.insert(SetKey::Own(id)); }
    }
    let mut explicit = BTreeSet::new();
    for family in BrushSetFamily::ALL {
        if let Some(saved) = family_layouts.get(&family) {
            for &key in saved {
                if known.contains(&key) { explicit.insert(key); }
            }
        } else {
            for &tool in family.tools() {
                for &key in layouts.get(&tool).into_iter().flatten() {
                    if known.contains(&key) { explicit.insert(key); }
                }
            }
        }
    }
    for &key in layouts.get(&Tool::Eraser).into_iter().flatten() {
        if known.contains(&key) { explicit.insert(key); }
    }
    let mut out = Vec::with_capacity(known.len());
    let mut seen = BTreeSet::new();
    let push_if = |key: SetKey, allow_explicit: bool, seen: &mut BTreeSet<SetKey>, out: &mut Vec<SetKey>| {
        if known.contains(&key) && (allow_explicit || !explicit.contains(&key)) && seen.insert(key) {
            out.push(key);
        }
    };
    for family in BrushSetFamily::ALL {
        if let Some(saved) = family_layouts.get(&family) {
            for &key in saved { push_if(key, true, &mut seen, &mut out); }
            for &group in family.default_builtins() { push_if(SetKey::Builtin(group), false, &mut seen, &mut out); }
            for (&id, own) in &memory.sets {
                if BrushSetFamily::of_tool(own.tool) == Some(family) { push_if(SetKey::Own(id), false, &mut seen, &mut out); }
            }
        } else if family.tools().iter().any(|t| layouts.contains_key(t)) {
            for &tool in family.tools() {
                for &key in layouts.get(&tool).into_iter().flatten() { push_if(key, true, &mut seen, &mut out); }
                for group in ToolGroup::ALL {
                    if library_tool(group.tool()) == tool { push_if(SetKey::Builtin(group), false, &mut seen, &mut out); }
                }
                for (&id, own) in &memory.sets {
                    if library_tool(own.tool) == tool { push_if(SetKey::Own(id), false, &mut seen, &mut out); }
                }
            }
        } else {
            for &group in family.default_builtins() { push_if(SetKey::Builtin(group), false, &mut seen, &mut out); }
            for (&id, own) in &memory.sets {
                if BrushSetFamily::of_tool(own.tool) == Some(family) { push_if(SetKey::Own(id), false, &mut seen, &mut out); }
            }
        }
    }
    for &key in layouts.get(&Tool::Eraser).into_iter().flatten() { push_if(key, true, &mut seen, &mut out); }
    for key in default_set_order(memory) { push_if(key, true, &mut seen, &mut out); }
    out
}
