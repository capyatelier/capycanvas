use crate::brush_library::{
    default_set_order, library_tool, seed_set_order_from_legacy, BrushMeta, BrushSetFamily, OwnSet,
    ResolvedLibrary, SetKey, SET_NAME_LIMIT,
};
use crate::brush_settings::{BrushType, SavedBrushImages, SavedBrushTexture, SavedBrushTip};
use crate::localization::{Localizer, MessageId};
use crate::paper_library::{valid_paper_id, BrushAssetCapacity, BrushAssetKind};
use crate::tools::{self, OwnBrush, Tool, ToolGroup, ToolMemory, OWN_BRUSH_FIRST};
use layer_core::authored::PortableId;
use layer_core::color::RgbColor;
use layer_core::recipe::{Recipe, SavedRecipe};
use layer_core::DefaultBrushPreset;
use layer_core::recipe::table::MainOnly;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::{fmt, str::FromStr};

pub const BRUSH_ARCHIVE_FORMAT: &str = "capy.brushes";
pub const BRUSH_ARCHIVE_VERSION: u32 = 1;
pub const BRUSH_ARCHIVE_SECOND_TIP_VERSION: u32 = 2;
pub const BRUSH_ARCHIVE_SETTING_CURVE_VERSION: u32 = 3;
pub const BRUSH_ARCHIVE_EXTENDED_VERSION: u32 = 4;
pub const MAX_BRUSH_ARCHIVE_METADATA: usize = 16 * 1024 * 1024;
pub const MAX_BRUSH_ARCHIVE_ENTRIES: usize = 2_050;
pub const MAX_BRUSH_JOB_BRUSHES: usize = 20_000;

pub fn canonical_asset_path(kind: BrushAssetKind, id: &str) -> String {
    match kind {
        BrushAssetKind::Tip => format!("assets/tips/{id}.png"),
        BrushAssetKind::Texture => format!("assets/textures/{id}.png"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortableIdentityMode { UniqueMatch, FreshCopy }

#[derive(Clone, Debug, Default)]
pub struct PortableUidIndex {
    brushes: HashMap<PortableId, Vec<u32>>,
    sets: HashMap<PortableId, Vec<u32>>,
}

impl PortableUidIndex {
    pub fn from_tools(tools: &ToolMemory) -> Self {
        let mut index = Self::default();
        for (id, uid) in tools.own_brush_uids() { index.brushes.entry(uid).or_default().push(id); }
        for (id, uid) in tools.own_set_uids() { index.sets.entry(uid).or_default().push(id); }
        index
    }
    fn resolve(map: &HashMap<PortableId, Vec<u32>>, uid: PortableId, mode: PortableIdentityMode, err: &'static str) -> Result<Option<u32>, &'static str> {
        match mode {
            PortableIdentityMode::FreshCopy => Ok(None),
            PortableIdentityMode::UniqueMatch => match map.get(&uid).map(Vec::as_slice) {
                None | Some([]) => Ok(None),
                Some(&[id]) => Ok(Some(id)),
                Some(_) => Err(err),
            },
        }
    }
    pub fn resolve_brush(&self, uid: PortableId, mode: PortableIdentityMode) -> Result<Option<u32>, &'static str> {
        Self::resolve(&self.brushes, uid, mode, "Multiple local brushes share the same portable identity.")
    }
    pub fn resolve_set(&self, uid: PortableId, mode: PortableIdentityMode) -> Result<Option<u32>, &'static str> {
        Self::resolve(&self.sets, uid, mode, "Multiple local brush sets share the same portable identity.")
    }
    pub fn has_ambiguous_brush(&self, uid: PortableId) -> bool { self.brushes.get(&uid).is_some_and(|v| v.len() > 1) }
    pub fn has_ambiguous_set(&self, uid: PortableId) -> bool { self.sets.get(&uid).is_some_and(|v| v.len() > 1) }
}

pub fn check_unique_uids(uids: impl IntoIterator<Item = PortableId>) -> bool {
    let mut seen = HashSet::new();
    uids.into_iter().all(|uid| seen.insert(uid))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortableBrushRef { Builtin(DefaultBrushPreset), Own(PortableId) }

impl std::hash::Hash for PortableBrushRef {
    fn hash<H: std::hash::Hasher>(&self, s: &mut H) { match self { Self::Builtin(p) => (0u8, *p as u32).hash(s), Self::Own(u) => (1u8, u).hash(s) } }
}
impl PartialOrd for PortableBrushRef { fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> { Some(self.cmp(other)) } }
impl Ord for PortableBrushRef {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self, other) {
            (Self::Builtin(a), Self::Builtin(b)) => (*a as u32).cmp(&(*b as u32)),
            (Self::Builtin(_), Self::Own(_)) => std::cmp::Ordering::Less,
            (Self::Own(_), Self::Builtin(_)) => std::cmp::Ordering::Greater,
            (Self::Own(a), Self::Own(b)) => a.cmp(b),
        }
    }
}
impl fmt::Display for PortableBrushRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { match self { Self::Builtin(p) => write!(f, "builtin:{p:?}"), Self::Own(u) => write!(f, "uid:{u}") } }
}
impl FromStr for PortableBrushRef {
    type Err = &'static str;
    fn from_str(v: &str) -> Result<Self, Self::Err> {
        if let Some(n) = v.strip_prefix("builtin:") { DefaultBrushPreset::ALL.into_iter().find(|p| format!("{p:?}") == n).map(Self::Builtin).ok_or("Unknown built-in brush") }
        else if let Some(h) = v.strip_prefix("uid:") { h.parse::<PortableId>().map(Self::Own).map_err(|_| "Invalid brush UID") }
        else { Err("Invalid portable brush reference") }
    }
}
impl Serialize for PortableBrushRef { fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { s.collect_str(self) } }
impl<'de> Deserialize<'de> for PortableBrushRef { fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> { String::deserialize(d)?.parse().map_err(serde::de::Error::custom) } }

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PortableSetRef { Builtin(ToolGroup), Own(PortableId) }

impl fmt::Display for PortableSetRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Builtin(g) => write!(f, "builtin:{}", serde_json::to_value(g).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()),
            Self::Own(u) => write!(f, "uid:{u}"),
        }
    }
}
impl FromStr for PortableSetRef {
    type Err = &'static str;
    fn from_str(v: &str) -> Result<Self, Self::Err> {
        if let Some(n) = v.strip_prefix("builtin:") { serde_json::from_value::<ToolGroup>(serde_json::Value::String(n.into())).map(Self::Builtin).map_err(|_| "Unknown built-in brush set") }
        else if let Some(h) = v.strip_prefix("uid:") { h.parse::<PortableId>().map(Self::Own).map_err(|_| "Invalid brush set UID") }
        else { Err("Invalid portable brush set reference") }
    }
}
impl Serialize for PortableSetRef { fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { s.collect_str(self) } }
impl<'de> Deserialize<'de> for PortableSetRef { fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> { String::deserialize(d)?.parse().map_err(serde::de::Error::custom) } }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushArchiveKind { Pack, Backup }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackSet {
    pub uid: PortableId, pub tool: Tool, pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub origin: Option<ToolGroup>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackBrush {
    pub uid: PortableId, pub base: PortableBrushRef, pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub set: Option<PortableSetRef>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub settings: BTreeMap<String, f32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub colors: BTreeMap<String, RgbColor>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub curves: crate::CurveOverrides,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub tip: Option<SavedBrushTip>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub second_tip: Option<SavedBrushTip>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub texture: Option<SavedBrushTexture>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub brush_type: Option<BrushType>,
    #[serde(default, skip_serializing_if = "is_absent_options")] pub options: Option<layer_core::BrushOptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub meta: Option<BrushMeta>,
}

impl PackBrush {
    pub fn base_preset(&self) -> Result<DefaultBrushPreset, String> {
        match self.base { PortableBrushRef::Builtin(p) => Ok(p), PortableBrushRef::Own(_) => Err("Brush base must be a built-in preset".into()) }
    }
    pub fn required_assets(&self) -> BTreeSet<(BrushAssetKind, String)> { let mut out = BTreeSet::new(); collect_assets(self.images(), &mut out); out }
    pub fn images(&self) -> SavedBrushImages<'_> { SavedBrushImages { tip: self.tip.as_ref(), second_tip: self.second_tip.as_ref(), texture: self.texture.as_ref() } }
}

impl PackBrushOverride {
    pub fn images(&self) -> SavedBrushImages<'_> { SavedBrushImages { tip: self.tip.as_ref(), second_tip: self.second_tip.as_ref(), texture: self.texture.as_ref() } }
}

fn uses_second_tip(settings: &BTreeMap<String, f32>, second_tip: Option<&SavedBrushTip>) -> bool {
    second_tip.is_some() || settings.keys().any(|key| key.starts_with(SECOND_TIP_PREFIX))
}

const SECOND_TIP_PREFIX: &str = "second_";

fn uses_setting_curves(curves: &crate::CurveOverrides) -> bool {
    curves.keys().any(|key| key.is_setting())
}

pub(crate) fn has_extended_options(options: Option<&layer_core::BrushOptions>) -> bool {
    options.is_some_and(|o| !o.is_default())
}

pub(crate) fn is_absent_options(options: &Option<layer_core::BrushOptions>) -> bool {
    !has_extended_options(options.as_ref())
}

fn uses_v4(settings: &BTreeMap<String, f32>, curves: &crate::CurveOverrides, options: Option<&layer_core::BrushOptions>) -> bool {
    has_extended_options(options)
        || settings.iter().any(|(k, &v)| crate::tool_settings::is_v4_setting(k, v))
        || curves.iter().any(|(k, _)| {
            k.is_channel()
                || k.input() == crate::PenInput::Distance
                || matches!(k, crate::BrushCurveKey::Setting(key) if crate::tool_settings::is_v4_setting(key, 0.0))
        })
}

fn strict_setting_curves(item: &serde_json::Value, version: u64) -> Result<(), ManifestError> {
    let curves = item.get("curves").and_then(serde_json::Value::as_object).into_iter().flatten();
    let setting_key = |key: &str| crate::BrushCurveKey::parse(key).is_none_or(|k| k.is_setting() || k.is_channel());
    if version < u64::from(BRUSH_ARCHIVE_SETTING_CURVE_VERSION) && curves.clone().any(|(key, _)| setting_key(key)) {
        return Err(ManifestError::Invalid("This brush file version can't hold a curve for one setting".into()));
    }
    Ok(())
}

fn strict_second_tip(item: &serde_json::Value, version: u64) -> Result<(), ManifestError> {
    let settings = item.get("settings").and_then(serde_json::Value::as_object).into_iter().flatten()
        .filter(|(key, _)| key.starts_with(SECOND_TIP_PREFIX));
    if version == u64::from(BRUSH_ARCHIVE_VERSION) {
        return if item.get("second_tip").is_some() || settings.clone().next().is_some() {
            Err(ManifestError::Invalid("This brush file version can't hold a second tip".into()))
        } else {
            Ok(())
        };
    }
    let fields: &[&str] = match item.get("second_tip").map(|tip| (tip, tip.get("kind").and_then(serde_json::Value::as_str))) {
        None | Some((serde_json::Value::Null, _)) => &[],
        Some((_, Some("round"))) => &["kind"],
        Some((_, Some("image"))) => &["kind", "asset"],
        Some((_, Some("images"))) => &["kind", "assets", "order"],
        Some(_) => return Err(ManifestError::Invalid("Invalid second tip".into())),
    };
    if item.get("second_tip").and_then(serde_json::Value::as_object).is_some_and(|tip| tip.keys().any(|key| !fields.contains(&key.as_str()))) {
        return Err(ManifestError::Invalid("Invalid second tip".into()));
    }
    for (key, value) in settings {
        if !value.as_f64().is_some_and(|value| crate::tool_settings::readable_second_tip_value(key, value)) {
            return Err(ManifestError::Invalid(format!("Invalid second tip setting {key}")));
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackBrushOverride {
    pub target: PortableBrushRef,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub settings: BTreeMap<String, f32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub colors: BTreeMap<String, RgbColor>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub curves: crate::CurveOverrides,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub tip: Option<SavedBrushTip>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub second_tip: Option<SavedBrushTip>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub texture: Option<SavedBrushTexture>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub brush_type: Option<BrushType>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub panel: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackAsset { pub kind: BrushAssetKind, pub id: String, pub path: String, pub sha256: String, pub bytes: u64 }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackWorkspaceTiles {
    pub workspace_id: String, pub workspace_name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub sets: Vec<PortableSetRef>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrushArchiveManifest {
    pub format: String, pub version: u32, pub kind: BrushArchiveKind,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub sets: Vec<PackSet>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub brushes: Vec<PackBrush>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub assets: Vec<PackAsset>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub set_order: Vec<PortableSetRef>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub layouts: BTreeMap<Tool, Vec<PortableSetRef>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub family_layouts: BTreeMap<BrushSetFamily, Vec<PortableSetRef>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub members: BTreeMap<PortableSetRef, Vec<PortableBrushRef>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub overrides: Vec<PackBrushOverride>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub pins: Vec<PortableBrushRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub hidden_sets: Vec<PortableSetRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub hidden_brushes: Vec<PortableBrushRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub tiles: Vec<PackWorkspaceTiles>,
}

impl BrushArchiveManifest {
    pub fn empty(kind: BrushArchiveKind) -> Self {
        Self {
            format: BRUSH_ARCHIVE_FORMAT.into(), version: BRUSH_ARCHIVE_VERSION, kind, name: None,
            sets: Vec::new(), brushes: Vec::new(), assets: Vec::new(), set_order: Vec::new(), layouts: BTreeMap::new(), family_layouts: BTreeMap::new(), members: BTreeMap::new(),
            overrides: Vec::new(), pins: Vec::new(), hidden_sets: Vec::new(), hidden_brushes: Vec::new(), tiles: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "target", rename_all = "snake_case")]
pub enum BrushExportTarget { Brush { id: u32 }, Set { set: SetKey }, LibraryBackup }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreBackupMode { Merge, Replace }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestError { DuplicateBrushUid, DuplicateSetUid, DuplicateKey, UnsupportedVersion, Invalid(String) }

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateBrushUid => f.write_str("This brush file has two brushes with the same identity"),
            Self::DuplicateSetUid => f.write_str("This brush file has two sets with the same identity"),
            Self::DuplicateKey => f.write_str("This brush file has duplicate keys"),
            Self::UnsupportedVersion => f.write_str("This brush file requires a newer version of Capy Canvas"),
            Self::Invalid(detail) => f.write_str(detail),
        }
    }
}

fn collect_assets(images: SavedBrushImages, out: &mut BTreeSet<(BrushAssetKind, String)>) {
    for asset in images.tip.into_iter().chain(images.second_tip).flat_map(|t| t.assets()) {
        if let Some(id) = layer_core::tip_masks::tip_id_from_asset(asset) { out.insert((BrushAssetKind::Tip, id.to_string())); }
    }
    if let Some(raw) = images.texture.and_then(|t| t.asset()).and_then(layer_core::paper::paper_id_from_asset)
        && layer_core::paper::built_in_paper(raw).is_none() && valid_paper_id(raw)
    {
        out.insert((BrushAssetKind::Texture, raw.to_string()));
    }
}

impl PackBrush {
    pub fn validate_authored(&self) -> Result<(), String> {
        self.to_snapshot().map(|_| ())
    }

    pub fn to_snapshot(&self) -> Result<layer_core::BrushSnapshot, String> {
        let PortableBrushRef::Builtin(base) = self.base else {
            return Err("Brush must be based on a built-in preset".into());
        };
        validate_authored(base, tools::baseline(base, [(&self.settings, self.images(), self.brush_type)]), &self.settings, None, &self.colors, &self.curves, None, self.images(), self.brush_type, self.options.as_ref())
            .map(|mut brush| {
                brush.prepare_motion_kernels(None);
                crate::tool_settings::settled(base as u32, brush)
            })
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_authored(
    base: DefaultBrushPreset, baseline: layer_core::BrushSnapshot, settings: &BTreeMap<String, f32>,
    saved_settings: Option<&BTreeMap<String, f32>>, colors: &BTreeMap<String, RgbColor>,
    curves: &crate::CurveOverrides, saved_curves: Option<&crate::CurveOverrides>, images: SavedBrushImages, brush_type: Option<BrushType>,
    options: Option<&layer_core::BrushOptions>,
) -> Result<layer_core::BrushSnapshot, String> {
    for (k, c) in colors { if k != "secondary_color" { return Err("Unknown brush color setting".into()); } c.validate_working_spaces()?; }
    let natural = settings.get("curve_evaluator")
        .map_or(baseline.curve_evaluator == layer_core::CurveEvaluator::NaturalTable, |&v| v == 1.0);
    if !curves.iter().all(|(&key, choice)| crate::brush_settings::valid_curve_choice(key, choice, saved_curves.is_some(), natural)) {
        return Err("Invalid brush curve points".into());
    }
    if images.tip.into_iter().chain(images.second_tip).any(|t| !t.is_valid()) { return Err("Invalid brush tip image".into()); }
    if images.texture.is_some_and(|t| !t.is_valid()) { return Err("Invalid brush texture image".into()); }
    if brush_type.is_some() && BrushType::of(&tools::defaults(base)).is_none() { return Err("This brush cannot change brush type".into()); }
    ToolMemory::configured(base as u32, baseline, settings, saved_settings, colors, curves, saved_curves, images, brush_type, options, layer_core::color::RgbSpace::Srgb)
}

impl BrushArchiveManifest {
    pub fn canonicalize(&mut self) {
        for b in &mut self.brushes {
            if !has_extended_options(b.options.as_ref()) {
                b.options = None;
            }
        }
    }
    pub fn required_assets(&self) -> BTreeSet<(BrushAssetKind, String)> {
        let mut out = BTreeSet::new();
        for b in &self.brushes { collect_assets(b.images(), &mut out); }
        for o in &self.overrides { collect_assets(o.images(), &mut out); }
        out
    }

    pub fn abr_assets(&self) -> BTreeSet<(BrushAssetKind, String)> {
        let mut out = BTreeSet::new();
        for b in &self.brushes { collect_assets(SavedBrushImages { second_tip: None, ..b.images() }, &mut out); }
        out
    }

    pub fn required_version(&self) -> u32 {
        let extended = self.brushes.iter().any(|b| uses_v4(&b.settings, &b.curves, b.options.as_ref()))
            || self.overrides.iter().any(|o| uses_v4(&o.settings, &o.curves, None));
        let setting_curves = self.brushes.iter().map(|b| &b.curves).chain(self.overrides.iter().map(|o| &o.curves)).any(uses_setting_curves);
        let second_tip = self.brushes.iter().any(|b| uses_second_tip(&b.settings, b.second_tip.as_ref()))
            || self.overrides.iter().any(|o| uses_second_tip(&o.settings, o.second_tip.as_ref()));
        if extended {
            BRUSH_ARCHIVE_EXTENDED_VERSION
        } else if setting_curves {
            BRUSH_ARCHIVE_SETTING_CURVE_VERSION
        } else if second_tip {
            BRUSH_ARCHIVE_SECOND_TIP_VERSION
        } else {
            BRUSH_ARCHIVE_VERSION
        }
    }

    pub fn validate(&self) -> Result<(), ManifestError> {
        let inv = |msg: &str| ManifestError::Invalid(msg.into());
        if self.format != BRUSH_ARCHIVE_FORMAT { return Err(inv("Not a Capy Canvas brush file")); }
        if !(BRUSH_ARCHIVE_VERSION..=BRUSH_ARCHIVE_EXTENDED_VERSION).contains(&self.version) { return Err(ManifestError::UnsupportedVersion); }
        if self.required_version() > self.version { return Err(inv("This brush file version can't hold these brush settings")); }
        if self.brushes.len() > MAX_BRUSH_JOB_BRUSHES { return Err(inv("Brush file exceeds brush limit")); }
        if self.kind == BrushArchiveKind::Pack && (!self.layouts.is_empty() || !self.family_layouts.is_empty() || !self.overrides.is_empty() || !self.pins.is_empty() || !self.hidden_sets.is_empty() || !self.hidden_brushes.is_empty() || !self.tiles.is_empty()) {
            return Err(inv("Brush pack contains backup-only fields"));
        }
        let mut set_uids = HashSet::new();
        for s in &self.sets {
            if !set_uids.insert(s.uid) { return Err(ManifestError::DuplicateSetUid); }
            if library_tool(s.tool) != s.tool { return Err(inv("Brush set has an unsupported tool")); }
            if s.name.trim().is_empty() || s.name.chars().count() > SET_NAME_LIMIT { return Err(inv("Brush set has an invalid name")); }
        }
        let mut baselines = HashMap::with_capacity(self.brushes.len());
        for b in &self.brushes {
            if baselines.contains_key(&b.uid) { return Err(ManifestError::DuplicateBrushUid); }
            if b.name.trim().is_empty() { return Err(inv("Brush name is empty")); }
            let base = b.base_preset().map_err(ManifestError::Invalid)?;
            if let Some(PortableSetRef::Own(u)) = b.set && !set_uids.contains(&u) {
                return Err(inv("Brush references a missing set"));
            }
            let baseline = validate_authored(base, tools::baseline(base, [(&b.settings, b.images(), b.brush_type)]), &b.settings, None, &b.colors, &b.curves, None, b.images(), b.brush_type, b.options.as_ref()).map_err(ManifestError::Invalid)?;
            baselines.insert(b.uid, (base, baseline, &b.settings, &b.curves));
        }
        let check_set = |r: PortableSetRef| match r { PortableSetRef::Builtin(_) => Ok(()), PortableSetRef::Own(u) if set_uids.contains(&u) => Ok(()), _ => Err(inv("Manifest references an unknown set")) };
        let check_brush = |r: PortableBrushRef| match r { PortableBrushRef::Builtin(_) => Ok(()), PortableBrushRef::Own(u) if baselines.contains_key(&u) => Ok(()), _ => Err(inv("Manifest references an unknown brush")) };
        for (&tool, sets) in &self.layouts {
            if library_tool(tool) != tool { return Err(inv("Layout references an unsupported tool")); }
            let mut seen = HashSet::new();
            for &r in sets { check_set(r)?; if !seen.insert(r) { return Err(ManifestError::DuplicateSetUid); } }
        }
        for sets in self.family_layouts.values() {
            let mut seen = HashSet::new();
            for &r in sets { check_set(r)?; if !seen.insert(r) { return Err(ManifestError::DuplicateSetUid); } }
        }
        let mut seen_order = HashSet::new();
        for &r in &self.set_order {
            check_set(r)?;
            if !seen_order.insert(r) { return Err(ManifestError::DuplicateSetUid); }
        }
        for (&sr, brushes) in &self.members {
            check_set(sr)?;
            let mut seen = HashSet::new();
            for &r in brushes { check_brush(r)?; if !seen.insert(r) { return Err(ManifestError::DuplicateBrushUid); } }
        }
        let mut ov_targets = HashSet::new();
        let empty = crate::CurveOverrides::new();
        for ov in &self.overrides {
            check_brush(ov.target)?;
            if !ov_targets.insert(ov.target) { return Err(ManifestError::DuplicateBrushUid); }
            let (base, baseline, saved_s, saved_c) = match ov.target {
                PortableBrushRef::Builtin(p) => (p, tools::baseline(p, [(&ov.settings, ov.images(), ov.brush_type)]), None, &empty),
                PortableBrushRef::Own(u) => { let (b, s, sv, cv) = &baselines[&u]; (*b, s.clone(), Some(*sv), *cv) }
            };
            validate_authored(base, baseline, &ov.settings, saved_s, &ov.colors, &ov.curves,
                Some(saved_c), ov.images(), ov.brush_type, None).map_err(ManifestError::Invalid)?;
        }
        for &r in self.pins.iter().chain(&self.hidden_brushes) { check_brush(r)?; }
        for &r in &self.hidden_sets { check_set(r)?; }
        let mut ws_ids = HashSet::new();
        for ws in &self.tiles {
            if ws.workspace_id.trim().is_empty() || !ws_ids.insert(&ws.workspace_id) { return Err(inv("Duplicate or empty workspace tile entry")); }
            for &r in &ws.sets { check_set(r)?; }
        }
        let (mut declared, mut paths) = (BTreeSet::new(), HashSet::new());
        for a in &self.assets {
            if !valid_paper_id(&a.id) || !valid_paper_id(&a.sha256) { return Err(inv("Invalid brush asset hash")); }
            if a.path != canonical_asset_path(a.kind, &a.id) { return Err(inv("Noncanonical brush asset path")); }
            if !declared.insert((a.kind, a.id.clone())) || !paths.insert(a.path.clone()) { return Err(inv("Duplicate brush asset entry")); }
        }
        if !self.required_assets().is_subset(&declared) { return Err(inv("Brush file is missing a referenced tip or texture")); }
        Ok(())
    }

    pub fn referenced_uids(&self) -> (BTreeSet<PortableId>, BTreeSet<PortableId>) {
        let mut brushes: BTreeSet<_> = self.brushes.iter().map(|b| b.uid).collect();
        let mut sets: BTreeSet<_> = self.sets.iter().map(|s| s.uid).collect();
        for r in self.pins.iter().chain(&self.hidden_brushes).chain(self.members.values().flatten()).chain(self.overrides.iter().map(|o| &o.target)) { if let PortableBrushRef::Own(u) = *r { brushes.insert(u); } }
        for r in self.hidden_sets.iter().chain(&self.set_order).chain(self.layouts.values().flatten()).chain(self.family_layouts.values().flatten()).chain(self.members.keys()).chain(self.tiles.iter().flat_map(|t| &t.sets)) { if let PortableSetRef::Own(u) = *r { sets.insert(u); } }
        (brushes, sets)
    }
}

pub fn parse_manifest_strict(bytes: &[u8]) -> Result<BrushArchiveManifest, ManifestError> {
    let mut value = layer_core::package::parse_json(bytes, MAX_BRUSH_ARCHIVE_METADATA).map_err(|e| {
        let text = e.to_string();
        if text.contains("Duplicate JSON key") { ManifestError::DuplicateKey } else { ManifestError::Invalid(format!("Invalid brush manifest: {text}")) }
    })?;
    let obj = value.as_object_mut().ok_or_else(|| ManifestError::Invalid("Brush manifest must be a JSON object".into()))?;
    if obj.get("format").and_then(|v| v.as_str()) != Some(BRUSH_ARCHIVE_FORMAT) { return Err(ManifestError::Invalid("Not a Capy Canvas brush file".into())); }
    let version = match obj.get("version").and_then(|v| v.as_u64()) {
        Some(v) if (u64::from(BRUSH_ARCHIVE_VERSION)..=u64::from(BRUSH_ARCHIVE_EXTENDED_VERSION)).contains(&v) => v,
        Some(_) => return Err(ManifestError::UnsupportedVersion),
        None => return Err(ManifestError::Invalid("Missing brush manifest version".into())),
    };
    for item in ["brushes", "overrides"].into_iter().filter_map(|section| obj.get(section).and_then(|v| v.as_array())).flatten() {
        strict_second_tip(item, version)?;
        strict_setting_curves(item, version)?;
    }
    let valid_mix = |v: f32| layer_core::ColorMixSpace::ALL.iter().any(|s| f32::from(*s as u8) == v);
    let valid_second_color = |v: f32| layer_core::SecondColorSource::ALL.iter().any(|s| f32::from(*s as u8) == v);
    for section in ["brushes", "overrides"] {
        if let Some(items) = obj.get_mut(section).and_then(|v| v.as_array_mut()) {
            for item in items {
                if let Some(settings) = item.get_mut("settings").and_then(|v| v.as_object_mut()) {
                    if let Some(raw) = settings.get(crate::tool_settings::COLOR_MIXING)
                        && !raw.as_f64().is_some_and(|n| valid_mix(n as f32))
                    {
                        settings.remove(crate::tool_settings::COLOR_MIXING);
                    }
                    if let Some(raw) = settings.get(crate::tool_settings::SECOND_COLOR_SOURCE)
                        && !raw.as_f64().is_some_and(|n| valid_second_color(n as f32))
                    {
                        settings.remove(crate::tool_settings::SECOND_COLOR_SOURCE);
                    }
                }
            }
        }
    }
    let mut manifest: BrushArchiveManifest = serde_json::from_value(value).map_err(|e| ManifestError::Invalid(format!("Invalid brush manifest: {e}")))?;
    let drop_unknown_choices = |settings: &mut BTreeMap<String, f32>| {
        if let Some(&v) = settings.get(crate::tool_settings::COLOR_MIXING) && !valid_mix(v) {
            settings.remove(crate::tool_settings::COLOR_MIXING);
        }
        if let Some(&v) = settings.get(crate::tool_settings::SECOND_COLOR_SOURCE) && !valid_second_color(v) {
            settings.remove(crate::tool_settings::SECOND_COLOR_SOURCE);
        }
    };
    let typed = |brush: layer_core::BrushSnapshot, brush_type: Option<BrushType>| match brush_type {
        Some(target) => crate::brush_settings::rebase_brush_for_type(&brush, target),
        None => brush,
    };
    let mut bases = BTreeMap::new();
    for b in &mut manifest.brushes {
        drop_unknown_choices(&mut b.settings);
        if let Ok(preset) = b.base_preset() {
            let brush = typed(tools::baseline(preset, [(&b.settings, b.images(), b.brush_type)]), b.brush_type);
            crate::tool_settings::read_old_stamp_edges(preset, &brush, &mut b.settings);
            bases.insert(b.uid, (preset, brush));
        }
    }
    for ov in &mut manifest.overrides {
        drop_unknown_choices(&mut ov.settings);
        let base = match ov.target {
            PortableBrushRef::Builtin(preset) => Some((preset, tools::baseline(preset, [(&ov.settings, ov.images(), ov.brush_type)]))),
            PortableBrushRef::Own(uid) => bases.get(&uid).cloned(),
        };
        if let Some((preset, brush)) = base {
            crate::tool_settings::read_old_stamp_edges(preset, &typed(brush, ov.brush_type), &mut ov.settings);
        }
    }
    manifest.validate()?;
    manifest.canonicalize();
    Ok(manifest)
}

impl ToolMemory {
    pub fn configured_for_export(
        base: u32, settings: &BTreeMap<String, f32>, colors: &BTreeMap<String, RgbColor>,
        curves: &crate::CurveOverrides, images: SavedBrushImages, brush_type: Option<BrushType>,
    ) -> Result<layer_core::BrushSnapshot, String> {
        Self::configured(base, tools::baseline(tools::preset(base)?, [(settings, images, brush_type)]), settings, None, colors, curves, None, images, brush_type, None, layer_core::color::RgbSpace::Srgb)
            .map(|brush| crate::tool_settings::settled(base, brush))
    }

    pub fn collect_referenced_brush_assets(&self) -> BTreeSet<(BrushAssetKind, String)> {
        let mut out = BTreeSet::new();
        for own in self.brushes.values() { collect_assets(own.images(), &mut out); }
        for tip in self.tips.values().chain(self.second_tips.values()) { collect_assets(SavedBrushImages { tip: Some(tip), ..SavedBrushImages::default() }, &mut out); }
        for tex in self.textures.values() { collect_assets(SavedBrushImages { texture: Some(tex), ..SavedBrushImages::default() }, &mut out); }
        out
    }

    pub fn ids_needing_uids(&self, target: &BrushExportTarget) -> (Vec<u32>, Vec<u32>) {
        let (mut brushes, mut sets) = (Vec::new(), Vec::new());
        let mut push_brush = |id: u32| { if id >= OWN_BRUSH_FIRST && self.has_own_brush(id) && self.own_brush_uid(id).is_none() && !brushes.contains(&id) { brushes.push(id); } };
        match target {
            BrushExportTarget::Brush { id } => push_brush(*id),
            BrushExportTarget::Set { set } => {
                if let SetKey::Own(sid) = *set && self.has_own_set(sid) && self.own_set_uid(sid).is_none() { sets.push(sid); }
                ResolvedLibrary::of(self).brushes_of(*set).iter().copied().for_each(push_brush);
            }
            BrushExportTarget::LibraryBackup => {
                self.brushes.keys().copied().for_each(push_brush);
                sets.extend(self.sets.iter().filter(|(_, s)| s.uid.is_none()).map(|(&id, _)| id));
            }
        }
        (brushes, sets)
    }

    fn effective_pack_brush(&self, id: u32, set: Option<PortableSetRef>, l: &Localizer) -> Result<PackBrush, String> {
        let (own, rebased) = (self.brushes.get(&id), self.brush_types.contains_key(&id));
        let merge_map = |base: Option<&BTreeMap<_, _>>, ov: Option<&BTreeMap<_, _>>| {
            let mut m = if rebased { BTreeMap::new() } else { base.cloned().unwrap_or_default() };
            if let Some(ov) = ov { m.extend(ov.clone()); }
            m
        };
        let mut colors = if rebased { BTreeMap::new() } else { own.map_or_else(BTreeMap::new, |o| o.colors.clone()) };
        if let Some(ov) = self.colors.get(&id) { colors.extend(ov.clone()); }
        let empty = crate::CurveOverrides::new();
        let saved_curves = if rebased { &empty } else { own.map_or(&empty, |o| &o.curves) };
        let curves = tools::merged_curves(saved_curves, self.curves.get(&id).unwrap_or(&empty));
        Ok(PackBrush {
            uid: own.and_then(|o| o.uid).unwrap_or_else(PortableId::random),
            base: PortableBrushRef::Builtin(self.base(id)?),
            name: self.label(id, l).ok_or("Unknown brush")?.to_string(),
            set, settings: merge_map(own.map(|o| &o.settings), self.overrides.get(&id)), colors, curves,
            tip: self.tips.get(&id).cloned().or_else(|| (!rebased).then(|| own.and_then(|o| o.tip.clone())).flatten()),
            second_tip: self.second_tips.get(&id).cloned().or_else(|| (!rebased).then(|| own.and_then(|o| o.second_tip.clone())).flatten()),
            texture: self.textures.get(&id).cloned().or_else(|| (!rebased).then(|| own.and_then(|o| o.texture.clone())).flatten()),
            brush_type: self.brush_types.get(&id).copied().or_else(|| own.and_then(|o| o.brush_type)),
            options: (!rebased).then(|| own.and_then(|o| o.options.clone())).flatten(),
            meta: own.and_then(|o| o.meta.clone()),
        })
    }

    pub fn portable_brush_ref(&self, id: u32) -> Result<PortableBrushRef, String> {
        if id < OWN_BRUSH_FIRST { Ok(PortableBrushRef::Builtin(tools::preset(id)?)) } else { Ok(PortableBrushRef::Own(self.own_brush_uid(id).ok_or("Own brush has no portable UID")?)) }
    }

    pub fn portable_set_ref(&self, set: SetKey) -> Result<PortableSetRef, String> {
        match set { SetKey::Builtin(g) => Ok(PortableSetRef::Builtin(g)), SetKey::Own(id) => Ok(PortableSetRef::Own(self.own_set_uid(id).ok_or("Own brush set has no portable UID")?)) }
    }

    pub fn capture_brush_pack(&self, target: &BrushExportTarget, l: &Localizer) -> Result<BrushArchiveManifest, String> {
        let mut manifest = self.capture_pack_inner(target, l, true)?;
        manifest.canonicalize();
        manifest.version = manifest.required_version();
        Ok(manifest)
    }

    pub fn capture_abr_pack(&self, target: &BrushExportTarget, l: &Localizer) -> Result<BrushArchiveManifest, String> {
        if matches!(target, BrushExportTarget::LibraryBackup) { return Err("Choose a brush or set to export".into()); }
        let manifest = self.capture_pack_inner(target, l, false)?;
        if manifest.brushes.is_empty() { return Err("Choose at least one brush to export".into()); }
        Ok(manifest)
    }

    fn capture_pack_inner(&self, target: &BrushExportTarget, l: &Localizer, require_set_uid: bool) -> Result<BrushArchiveManifest, String> {
        let resolved = ResolvedLibrary::of(self);
        if matches!(target, BrushExportTarget::LibraryBackup) {
            let mut out = BrushArchiveManifest::empty(BrushArchiveKind::Backup);
            for s in self.sets.values() {
                let tool = resolved.primary_tool_of_set(SetKey::Own(s.id)).unwrap_or_else(|| library_tool(s.tool));
                out.sets.push(PackSet { uid: s.uid.ok_or("Own brush set has no portable UID")?, tool, name: s.name.clone(), origin: s.origin });
            }
            for (&id, own) in &self.brushes {
                out.brushes.push(PackBrush {
                    uid: own.uid.ok_or("Own brush has no portable UID")?, base: PortableBrushRef::Builtin(tools::preset(own.base)?),
                    name: own.name.clone(), set: resolved.set_of(id).map(|s| self.portable_set_ref(s)).transpose()?,
                    settings: own.settings.clone(), colors: own.colors.clone(), curves: own.curves.clone(),
                    tip: own.tip.clone(), second_tip: own.second_tip.clone(), texture: own.texture.clone(), brush_type: own.brush_type, options: own.options.clone(), meta: own.meta.clone(),
                });
            }
            out.set_order = resolved.all_sets().iter().filter_map(|&sk| self.portable_set_ref(sk).ok()).collect();
            for (&sk, list) in &self.members { if let Ok(sr) = self.portable_set_ref(sk) { out.members.insert(sr, list.iter().filter_map(|&id| self.portable_brush_ref(id).ok()).collect()); } }
            let ov_ids: BTreeSet<u32> = self.overrides.keys().chain(self.colors.keys()).chain(self.curves.keys())
                .chain(self.tips.keys()).chain(self.second_tips.keys()).chain(self.textures.keys()).chain(self.brush_types.keys()).chain(self.panel.keys()).copied().filter(|&id| self.exists(id)).collect();
            for id in ov_ids {
                let Ok(target) = self.portable_brush_ref(id) else { continue };
                let ov = PackBrushOverride {
                    target, settings: self.overrides.get(&id).cloned().unwrap_or_default(), colors: self.colors.get(&id).cloned().unwrap_or_default(),
                    curves: self.curves.get(&id).cloned().unwrap_or_default(), tip: self.tips.get(&id).cloned(), second_tip: self.second_tips.get(&id).cloned(), texture: self.textures.get(&id).cloned(),
                    brush_type: self.brush_types.get(&id).copied(), panel: self.panel.get(&id).cloned(),
                };
                if !ov.settings.is_empty() || !ov.colors.is_empty() || !ov.curves.is_empty() || ov.tip.is_some() || ov.second_tip.is_some() || ov.texture.is_some() || ov.brush_type.is_some() || ov.panel.is_some() { out.overrides.push(ov); }
            }
            out.pins = self.pins.iter().filter_map(|&id| self.portable_brush_ref(id).ok()).collect();
            return Ok(out);
        }
        let (groups, pack_name, include_sets, require_uid) = match target {
            BrushExportTarget::Brush { id } => {
                if !self.exists(*id) { return Err("Unknown brush".into()); }
                (vec![(None, vec![*id])], Some(self.label(*id, l).ok_or("Unknown brush")?.to_string()), false, false)
            }
            BrushExportTarget::Set { set } => {
                if !resolved.has_set(*set) { return Err("Unknown brush set".into()); }
                (vec![(Some(*set), resolved.brushes_of(*set).to_vec())], Some(resolved.set_label(self, *set, l).to_string()), true, require_set_uid)
            }
            BrushExportTarget::LibraryBackup => unreachable!(),
        };
        let mut out = BrushArchiveManifest { name: pack_name, ..BrushArchiveManifest::empty(BrushArchiveKind::Pack) };
        for (set_key, ids) in groups {
            let sr = if let Some(sk) = set_key.filter(|_| include_sets) {
                let tool = resolved.primary_tool_of_set(sk).ok_or("Unknown brush set")?;
                let uid = match sk {
                    SetKey::Own(sid) if require_uid => self.own_set_uid(sid).ok_or("Own brush set has no portable UID")?,
                    SetKey::Own(sid) => self.own_set_uid(sid).unwrap_or_else(PortableId::random),
                    SetKey::Builtin(_) => PortableId::random(),
                };
                let origin = match sk { SetKey::Builtin(g) => Some(g), SetKey::Own(sid) => self.sets.get(&sid).and_then(|s| s.origin) };
                out.sets.push(PackSet { uid, tool, name: resolved.set_label(self, sk, l).to_string(), origin });
                Some(PortableSetRef::Own(uid))
            } else { None };
            let mut order = Vec::with_capacity(ids.len());
            for id in ids { let b = self.effective_pack_brush(id, sr, l)?; order.push(PortableBrushRef::Own(b.uid)); out.brushes.push(b); }
            if let Some(sr) = sr { out.members.insert(sr, order); }
        }
        Ok(out)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportedPack {
    pub name: Option<String>,
    pub sets: Vec<ImportedSet>,
    pub brushes: Vec<ImportedBrush>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportedSet {
    pub name: String,
    pub tool: Tool,
    pub origin: Option<ToolGroup>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportedBrush {
    pub recipe: SavedRecipe,
    pub set: Option<usize>,
    pub meta: BrushMeta,
}

impl From<&Recipe> for ImportedBrush {
    fn from(recipe: &Recipe) -> Self { Self { recipe: recipe.into(), set: None, meta: BrushMeta::default() } }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportPackFilePlan {
    pub source_name: String,
    pub manifest: BrushArchiveManifest,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<BrushImportNote>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportPackSkipped {
    pub source_name: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BrushImportNote {
    TipsScaledDown,
    SecondBrushSettingsLeftOff { settings: Vec<MainOnly> },
    SecondBrushLinearHeight,
    SecondBrushOlderNormal,
    SecondBrushUnknownJoin { brush: String, join: String },
    SecondBrushMissing { brush: String },
    AbrDamagedSections { file: String },
    AbrUnsupportedDynamics,
    AbrBristleTipsRound,
    AbrColorPurityLeftOff,
    AbrWetEdgesApproximate,
    AbrTipNoiseLeftOff,
    AbrUnsupportedBlendMode,
    AbrMissingTips { count: usize },
    AbrMissingTextures { count: usize },
    SutSkippedNonBrushes { count: usize },
    SutMissingMaterials,
    SutPhysicalSizeDefaultPpi,
    SutPreviewTips,
    SutWatercolorEdgesLeftOff,
    SutDualBrushLeftOut,
    SutBrushLimit { limit: usize },
    ProcreateDamagedBrushes { count: usize },
    ProcreateUnsupportedVersions { count: usize },
    ProcreateStockAssetsReplaced,
    ProcreateDamagedImages,
    ProcreateMaterialsLeftOut,
    ProcreateWetMixApproximate,
    ProcreateEdgesApproximate,
    ProcreateBrushLimit { limit: usize },
    ProcreateMemoryBudgetPartial { count: usize },
}

impl BrushImportNote {
    pub fn message(&self, l: &Localizer) -> String {
        let count_arg = |count: usize| {
            let mut a = fluent_bundle::FluentArgs::new();
            a.set("count", count as i64);
            a
        };
        match self {
            Self::TipsScaledDown => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_TIPS_SCALED_DOWN).to_string(),
            Self::SecondBrushSettingsLeftOff { settings } => {
                let names = settings.iter().filter_map(|setting| Some(l.text(match setting {
                    MainOnly::Color => MessageId::BRUSH_SETTINGS_SECTION_COLOR,
                    MainOnly::Edge => MessageId::TOOL_SETTING_BURNT_EDGE,
                    MainOnly::Mixing => MessageId::TOOL_SETTING_GROUP_MIXING,
                    MainOnly::Path => MessageId::TOOL_SETTING_SMOOTHING,
                    MainOnly::Picture => MessageId::RESOURCES_BLEND_MODE,
                    MainOnly::Depth => MessageId::TOOL_SETTING_WET_EDGE,
                    MainOnly::Preview | MainOnly::Size => return None,
                })));
                let mut a = fluent_bundle::FluentArgs::new();
                a.set("settings", names.collect::<Vec<_>>().join(", "));
                l.format(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_SECOND_BRUSH_SETTINGS, &a)
            }
            Self::SecondBrushLinearHeight => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_SECOND_BRUSH_LINEAR_HEIGHT).to_string(),
            Self::SecondBrushOlderNormal => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_SECOND_BRUSH_OLDER_NORMAL).to_string(),
            Self::SecondBrushUnknownJoin { brush, join } => {
                let mut a = fluent_bundle::FluentArgs::new();
                a.set("brush", brush.as_str());
                a.set("mode", join.as_str());
                l.format(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_SECOND_BRUSH_UNKNOWN_MODE, &a)
            }
            Self::SecondBrushMissing { brush } => {
                let mut a = fluent_bundle::FluentArgs::new();
                a.set("brush", brush.as_str());
                l.format(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_SECOND_BRUSH_MISSING, &a)
            }
            Self::AbrDamagedSections { file } => {
                let mut a = fluent_bundle::FluentArgs::new();
                a.set("file", file.as_str());
                l.format(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_ABR_DAMAGED_SECTIONS, &a)
            }
            Self::AbrUnsupportedDynamics => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_ABR_UNSUPPORTED_DYNAMICS).to_string(),
            Self::AbrBristleTipsRound => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_ABR_BRISTLE_TIPS).to_string(),
            Self::AbrColorPurityLeftOff => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_ABR_COLOR_PURITY).to_string(),
            Self::AbrWetEdgesApproximate => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_ABR_WET_EDGES).to_string(),
            Self::AbrTipNoiseLeftOff => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_ABR_TIP_NOISE).to_string(),
            Self::AbrUnsupportedBlendMode => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_ABR_BLEND_MODE).to_string(),
            Self::AbrMissingTips { count } => l.format(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_ABR_MISSING_TIPS, &count_arg(*count)),
            Self::AbrMissingTextures { count } => l.format(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_ABR_MISSING_TEXTURES, &count_arg(*count)),
            Self::SutSkippedNonBrushes { count } => l.format(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_SUT_NON_BRUSHES, &count_arg(*count)),
            Self::SutMissingMaterials => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_SUT_MISSING_MATERIALS).to_string(),
            Self::SutPhysicalSizeDefaultPpi => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_SUT_MM_PPI).to_string(),
            Self::SutPreviewTips => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_SUT_PREVIEW_TIPS).to_string(),
            Self::SutWatercolorEdgesLeftOff => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_SUT_WATERCOLOR_EDGES).to_string(),
            Self::SutDualBrushLeftOut => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_SUT_DUAL_BRUSH).to_string(),
            Self::SutBrushLimit { limit } => {
                let mut a = fluent_bundle::FluentArgs::new();
                a.set("limit", *limit as i64);
                l.format(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_SUT_BRUSH_LIMIT, &a)
            }
            Self::ProcreateDamagedBrushes { count } => l.format(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_PROCREATE_DAMAGED_BRUSHES, &count_arg(*count)),
            Self::ProcreateUnsupportedVersions { count } => l.format(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_PROCREATE_UNSUPPORTED_VERSIONS, &count_arg(*count)),
            Self::ProcreateStockAssetsReplaced => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_PROCREATE_STOCK_ASSETS).to_string(),
            Self::ProcreateDamagedImages => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_PROCREATE_DAMAGED_IMAGES).to_string(),
            Self::ProcreateMaterialsLeftOut => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_PROCREATE_MATERIALS).to_string(),
            Self::ProcreateWetMixApproximate => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_PROCREATE_WET_MIX).to_string(),
            Self::ProcreateEdgesApproximate => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_PROCREATE_EDGES).to_string(),
            Self::ProcreateBrushLimit { limit } => {
                let mut a = fluent_bundle::FluentArgs::new();
                a.set("limit", *limit as i64);
                l.format(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_PROCREATE_BRUSH_LIMIT, &a)
            }
            Self::ProcreateMemoryBudgetPartial { count } => l.format(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_PROCREATE_MEMORY_PARTIAL, &count_arg(*count)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushImportRefusal {
    Unreadable,
    Cancelled,
    MemoryBudget,
    TooManyFiles,
    TooManyBrushes,
    TooManyAssets,
    UnsupportedVersion,
    DamagedFile,
    MissingAsset,
    InvalidImage,
    NoImportableBrushes,
    ExportNoBrushes,
}

impl BrushImportRefusal {
    pub fn message(self, l: &Localizer) -> String {
        l.text(match self {
            Self::Unreadable => MessageId::BRUSH_LIBRARY_IMPORT_UNREADABLE,
            Self::Cancelled => MessageId::BRUSH_LIBRARY_IMPORT_REFUSAL_CANCELLED,
            Self::MemoryBudget => MessageId::BRUSH_LIBRARY_IMPORT_REFUSAL_MEMORY_BUDGET,
            Self::TooManyFiles => MessageId::BRUSH_LIBRARY_IMPORT_REFUSAL_TOO_MANY_FILES,
            Self::TooManyBrushes => MessageId::BRUSH_LIBRARY_IMPORT_REFUSAL_TOO_MANY_BRUSHES,
            Self::TooManyAssets => MessageId::BRUSH_LIBRARY_IMPORT_REFUSAL_TOO_MANY_ASSETS,
            Self::UnsupportedVersion => MessageId::BRUSH_LIBRARY_IMPORT_REFUSAL_UNSUPPORTED_VERSION,
            Self::DamagedFile => MessageId::BRUSH_LIBRARY_IMPORT_REFUSAL_DAMAGED_FILE,
            Self::MissingAsset => MessageId::BRUSH_LIBRARY_IMPORT_REFUSAL_MISSING_ASSET,
            Self::InvalidImage => MessageId::BRUSH_LIBRARY_IMPORT_REFUSAL_INVALID_IMAGE,
            Self::NoImportableBrushes => MessageId::BRUSH_LIBRARY_IMPORT_REFUSAL_NO_BRUSHES,
            Self::ExportNoBrushes => MessageId::BRUSH_LIBRARY_EXPORT_REFUSAL_NO_BRUSHES,
        })
        .to_string()
    }
}

pub fn abr_export_loss_notes(manifest: &BrushArchiveManifest, l: &Localizer) -> Vec<String> {
    let mut notes = Vec::new();
    let mut add = |id: MessageId| {
        let text = l.text(id).to_string();
        if !notes.contains(&text) { notes.push(text); }
    };
    for b in &manifest.brushes {
        let Ok(base) = b.base_preset() else { continue };
        let Ok(snap) = ToolMemory::configured_for_export(base as u32, &b.settings, &b.colors, &b.curves, b.images(), b.brush_type) else { continue };
        if !snap.is_stamp() || snap.contact.is_some() { add(MessageId::BRUSH_LIBRARY_EXPORT_ABR_LOSS_ENGINE); }
        if matches!(snap.tip, layer_core::BrushTip::Masks { ref assets, .. } if assets.len() > 1) { add(MessageId::BRUSH_LIBRARY_EXPORT_ABR_LOSS_MULTI_TIP); }
        if !b.curves.is_empty() { add(MessageId::BRUSH_LIBRARY_EXPORT_ABR_LOSS_CURVES); }
        if snap.taper.mode != layer_core::TaperMode::Off { add(MessageId::BRUSH_LIBRARY_EXPORT_ABR_LOSS_TAPER); }
        if !b.colors.is_empty() { add(MessageId::BRUSH_LIBRARY_EXPORT_ABR_LOSS_SECONDARY_COLOR); }
        if uses_second_tip(&b.settings, b.second_tip.as_ref()) { add(MessageId::BRUSH_LIBRARY_EXPORT_ABR_LOSS_SECOND_TIP); }
        if let Some(grain) = &snap.grain && grain.depth > 0.0
            && grain.texture.as_ref().is_none_or(|a| layer_core::paper::paper_id_from_asset(&a.0).is_none_or(|id| layer_core::paper::built_in_paper(id).is_some()))
        {
            add(MessageId::BRUSH_LIBRARY_EXPORT_ABR_LOSS_BUILTIN_PAPER);
        }
    }
    notes
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedBrushBackup {
    pub token: u64, pub source_name: String, pub asset_count: usize, pub asset_bytes: u64,
    pub capacity: BrushAssetCapacity, pub mixed_other_files: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BrushLibraryHostRequest {
    PickImport,
    CommitRestoreBackup { token: u64, mode: RestoreBackupMode },
    Export { target: BrushExportTarget },
    ExportAbr { target: BrushExportTarget },
}

pub fn file_stem_set_name(source_name: &str, fallback: &str) -> String {
    std::path::Path::new(source_name).file_stem().and_then(|s| s.to_str()).map(str::trim)
        .filter(|s| !s.is_empty()).unwrap_or(fallback).chars().take(SET_NAME_LIMIT).collect()
}

pub fn check_local_uid_ambiguity(
    tools: &ToolMemory, ref_brushes: impl IntoIterator<Item = PortableId>, ref_sets: impl IntoIterator<Item = PortableId>, l: &Localizer,
) -> Result<PortableUidIndex, String> {
    let index = PortableUidIndex::from_tools(tools);
    if ref_brushes.into_iter().any(|u| index.has_ambiguous_brush(u)) || ref_sets.into_iter().any(|u| index.has_ambiguous_set(u)) {
        return Err(l.text(MessageId::BRUSH_LIBRARY_AMBIGUOUS_UID).to_string());
    }
    Ok(index)
}

fn validate_manifests_for_commit<'a>(
    tools: &ToolMemory, manifests: impl IntoIterator<Item = &'a BrushArchiveManifest>, expected: BrushArchiveKind, wrong_kind: &str, l: &Localizer,
) -> Result<PortableUidIndex, String> {
    let (mut ref_b, mut ref_s) = (BTreeSet::new(), BTreeSet::new());
    for m in manifests {
        m.validate().map_err(|e| e.to_string())?;
        if m.kind != expected { return Err(wrong_kind.into()); }
        let (b, s) = m.referenced_uids();
        ref_b.extend(b); ref_s.extend(s);
    }
    check_local_uid_ambiguity(tools, ref_b, ref_s, l)
}

fn unique_name_in_taken(base: &str, taken: &HashSet<String>) -> String {
    let clean: String = base.trim().chars().take(SET_NAME_LIMIT).collect();
    let root = if clean.is_empty() { "Brush".to_string() } else { clean };
    if !taken.contains(&root.to_lowercase()) { return root; }
    for suffix in 2u32..=10_000 {
        let tail = format!(" {suffix}");
        let prefix: String = root.chars().take(SET_NAME_LIMIT.saturating_sub(tail.chars().count())).collect();
        let candidate = format!("{}{tail}", prefix.trim_end());
        if !taken.contains(&candidate.to_lowercase()) { return candidate; }
    }
    root
}

fn allocate_unique_own_set(tools: &mut ToolMemory, tool: Tool, desired: &str, origin: Option<ToolGroup>, uid: PortableId, l: &Localizer) -> Result<SetKey, String> {
    let tool = library_tool(tool);
    let resolved = ResolvedLibrary::of(tools);
    let taken: HashSet<String> = resolved.all_sets().iter().map(|&s| resolved.set_label(tools, s, l).trim().to_lowercase()).collect();
    let id = tools.alloc_set_id()?;
    let key = SetKey::Own(id);
    tools.sets.insert(id, OwnSet { id, tool, name: unique_name_in_taken(desired, &taken), origin, uid: Some(uid), generation: 1 });
    if !tools.set_order.is_empty() {
        tools.set_order.push(key);
    }
    tools.members.insert(key, Vec::new());
    Ok(key)
}

fn own_brush_from_pack(base: u32, name: String, pb: &PackBrush, uid: PortableId, meta: Option<BrushMeta>) -> OwnBrush {
    OwnBrush {
        base, name, original: None, settings: pb.settings.clone(), colors: pb.colors.clone(), curves: pb.curves.clone(),
        tip: pb.tip.clone(), second_tip: pb.second_tip.clone(), texture: pb.texture.clone(), brush_type: pb.brush_type, options: pb.options.clone(), meta, uid: Some(uid), generation: 1,
    }
}

pub(crate) struct ImportPackResult { pub created_sets: Vec<SetKey>, pub created_brushes: Vec<u32>, pub target_sets: Vec<SetKey> }

pub(crate) fn apply_import_pack(tools: &mut ToolMemory, plans: &[ImportPackFilePlan], l: &Localizer) -> Result<ImportPackResult, String> {
    if plans.is_empty() { return Err("Choose at least one brush to import".into()); }
    validate_manifests_for_commit(tools, plans.iter().map(|p| &p.manifest), BrushArchiveKind::Pack, "Choose a brush pack file to import", l)?;
    let (mut created_sets, mut created_brushes, mut target_sets) = (Vec::new(), Vec::new(), Vec::new());
    let default_set_name = l.text(MessageId::BRUSH_LIBRARY_NEW_SET);
    for plan in plans {
        let pack_sets: HashMap<_, _> = plan.manifest.sets.iter().map(|s| (s.uid, s)).collect();
        let by_uid: HashMap<_, _> = plan.manifest.brushes.iter().map(|b| (b.uid, b)).collect();
        let (mut ordered, mut seen) = (Vec::new(), HashSet::new());
        for uid in plan.manifest.members.values().flatten().filter_map(|r| match *r { PortableBrushRef::Own(u) => Some(u), _ => None })
            .chain(plan.manifest.brushes.iter().map(|b| b.uid))
        {
            if by_uid.contains_key(&uid) && seen.insert(uid) { ordered.push(uid); }
        }
        if ordered.is_empty() { continue; }
        let keep_pack_sets = plan.manifest.sets.len() > 1;
        let file_name = plan.manifest.sets.first().map(|s| s.name.trim()).filter(|s| !s.is_empty()).map(str::to_owned)
            .or_else(|| plan.manifest.name.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned))
            .unwrap_or_else(|| file_stem_set_name(&plan.source_name, &default_set_name));
        let file_tool = plan.manifest.sets.first().map(|s| library_tool(s.tool)).unwrap_or(Tool::Brush);
        let file_origin = plan.manifest.sets.first().and_then(|s| s.origin);
        let mut pack_set_map = BTreeMap::new();
        let mut file_set = None;
        for uid in ordered {
            let Some(&pb) = by_uid.get(&uid) else { continue };
            let dest_set = if keep_pack_sets && let Some(sr) = pb.set {
                if let Some(&set) = pack_set_map.get(&sr) { set } else {
                    let (tool, name, origin) = match sr {
                        PortableSetRef::Own(su) => pack_sets.get(&su).map_or_else(
                            || (Tool::Brush, file_stem_set_name(&plan.source_name, &default_set_name), None),
                            |ps| (library_tool(ps.tool), ps.name.clone(), ps.origin),
                        ),
                        PortableSetRef::Builtin(g) => (library_tool(g.tool()), g.localized_label(l).to_string(), Some(g)),
                    };
                    let set = allocate_unique_own_set(tools, tool, &name, origin, PortableId::random(), l)?;
                    pack_set_map.insert(sr, set);
                    created_sets.push(set);
                    set
                }
            } else if let Some(set) = file_set {
                set
            } else {
                let set = allocate_unique_own_set(tools, file_tool, &file_name, file_origin, PortableId::random(), l)?;
                file_set = Some(set);
                created_sets.push(set);
                set
            };
            let mut meta = pb.meta.clone().unwrap_or_default();
            meta.original_name.get_or_insert_with(|| pb.name.clone());
            if meta.pack.is_none() { meta.pack = plan.manifest.name.clone(); }
            (meta.source_file, meta.source_uid) = (Some(plan.source_name.clone()), Some(pb.uid));
            let resolved = ResolvedLibrary::of(tools);
            let taken: HashSet<String> = resolved.brushes_of(dest_set).iter().filter_map(|&id| tools.label(id, l)).map(|s| s.trim().to_lowercase()).collect();
            let id = tools.alloc_brush_id()?;
            tools.brushes.insert(id, own_brush_from_pack(pb.base_preset()? as u32, unique_name_in_taken(&pb.name, &taken), pb, PortableId::random(), Some(meta)));
            tools.refresh_compiled_curves(id);
            let mut members = resolved.brushes_of(dest_set).to_vec();
            members.push(id);
            tools.members.insert(dest_set, members);
            created_brushes.push(id);
            if !target_sets.contains(&dest_set) { target_sets.push(dest_set); }
        }
    }
    if created_brushes.is_empty() { return Err("Choose at least one brush to import".into()); }
    Ok(ImportPackResult { created_sets, created_brushes, target_sets })
}

pub(crate) struct RestoreBackupResult { pub changed: bool, pub touched_pins: Vec<u32> }

pub(crate) fn apply_restore_backup(tools: &mut ToolMemory, manifest: &BrushArchiveManifest, mode: RestoreBackupMode, l: &Localizer) -> Result<RestoreBackupResult, String> {
    let uid_index = validate_manifests_for_commit(tools, [manifest], BrushArchiveKind::Backup, "Choose a brush backup file to restore", l)?;
    let (before_tools, before_pins) = (tools.clone(), tools.pins.clone());
    let mut set_map: BTreeMap<_, _> = ToolGroup::ALL.into_iter().map(|g| (PortableSetRef::Builtin(g), SetKey::Builtin(g))).collect();
    let mut matched_sets = BTreeSet::new();
    for ps in &manifest.sets {
        let tool = library_tool(ps.tool);
        let id = match uid_index.resolve_set(ps.uid, PortableIdentityMode::UniqueMatch).map_err(str::to_string)? {
            Some(local_id) => {
                if let Some(ex) = tools.sets.get_mut(&local_id) && (ex.tool != tool || ex.name != ps.name || ex.origin != ps.origin) {
                    (ex.tool, ex.name, ex.origin, ex.generation) = (tool, ps.name.clone(), ps.origin, ex.generation.wrapping_add(1));
                }
                local_id
            }
            None => { let id = tools.alloc_set_id()?; tools.sets.insert(id, OwnSet { id, tool, name: ps.name.clone(), origin: ps.origin, uid: Some(ps.uid), generation: 1 }); id }
        };
        matched_sets.insert(id); set_map.insert(PortableSetRef::Own(ps.uid), SetKey::Own(id));
    }
    let mut brush_map: BTreeMap<_, _> = DefaultBrushPreset::ALL.into_iter().map(|p| (PortableBrushRef::Builtin(p), p as u32)).collect();
    let mut matched_brushes = BTreeSet::new();
    for pb in &manifest.brushes {
        let updated = own_brush_from_pack(pb.base_preset()? as u32, pb.name.clone(), pb, pb.uid, pb.meta.clone());
        let id = match uid_index.resolve_brush(pb.uid, PortableIdentityMode::UniqueMatch).map_err(str::to_string)? {
            Some(local_id) => {
                if let Some(ex) = tools.brushes.get_mut(&local_id)
                    && (ex.base != updated.base || ex.name != updated.name || ex.settings != updated.settings || ex.colors != updated.colors
                        || ex.curves != updated.curves || ex.tip != updated.tip || ex.second_tip != updated.second_tip || ex.texture != updated.texture || ex.brush_type != updated.brush_type || ex.options != updated.options || ex.meta != updated.meta)
                { *ex = OwnBrush { generation: ex.generation.wrapping_add(1), ..updated }; }
                local_id
            }
            None => { let id = tools.alloc_brush_id()?; tools.brushes.insert(id, updated); id }
        };
        matched_brushes.insert(id); brush_map.insert(PortableBrushRef::Own(pb.uid), id);
    }
    let replace = mode == RestoreBackupMode::Replace;
    let unmatched_own: Vec<u32> = if replace {
        for sid in tools.sets.keys().copied().filter(|id| !matched_sets.contains(id)).collect::<Vec<_>>() {
            if let Some(r) = tools.sets.remove(&sid) { tools.record_set_tombstone(sid, r.uid); }
        }
        tools.overrides.clear(); tools.colors.clear(); tools.curves.clear(); tools.tips.clear(); tools.second_tips.clear();
        tools.textures.clear(); tools.brush_types.clear(); tools.panel.clear(); tools.set_order.clear(); tools.members.clear();
        tools.brushes.keys().copied().filter(|id| !matched_brushes.contains(id)).collect()
    } else { Vec::new() };
    for ov in &manifest.overrides {
        let Some(&id) = brush_map.get(&ov.target) else { continue };
        set_or_remove(&mut tools.overrides, id, (!ov.settings.is_empty()).then(|| ov.settings.clone()));
        set_or_remove(&mut tools.colors, id, (!ov.colors.is_empty()).then(|| ov.colors.clone()));
        set_or_remove(&mut tools.curves, id, (!ov.curves.is_empty()).then(|| ov.curves.clone()));
        set_or_remove(&mut tools.tips, id, ov.tip.clone());
        set_or_remove(&mut tools.second_tips, id, ov.second_tip.clone());
        set_or_remove(&mut tools.textures, id, ov.texture.clone());
        set_or_remove(&mut tools.brush_types, id, ov.brush_type);
        set_or_remove(&mut tools.panel, id, ov.panel.clone());
    }
    let current_res = ResolvedLibrary::of(tools);
    if !manifest.set_order.is_empty() {
        let backup_order: Vec<SetKey> = manifest.set_order.iter().filter_map(|r| set_map.get(r).copied()).collect();
        let defaults = default_set_order(tools);
        let mut seen = BTreeSet::new();
        let mut seeded = Vec::with_capacity(defaults.len());
        for sk in backup_order {
            if seen.insert(sk) { seeded.push(sk); }
        }
        if !replace {
            for &sk in current_res.all_sets() {
                if seen.insert(sk) { seeded.push(sk); }
            }
        }
        for sk in defaults {
            if seen.insert(sk) { seeded.push(sk); }
        }
        tools.write_set_order(seeded);
    } else if !manifest.family_layouts.is_empty() || !manifest.layouts.is_empty() {
        let family_layouts: BTreeMap<BrushSetFamily, Vec<SetKey>> = manifest.family_layouts.iter()
            .map(|(&f, list)| (f, list.iter().filter_map(|r| set_map.get(r).copied()).collect())).collect();
        let layouts: BTreeMap<Tool, Vec<SetKey>> = manifest.layouts.iter()
            .map(|(&t, list)| (library_tool(t), list.iter().filter_map(|r| set_map.get(r).copied()).collect())).collect();
        let mut seeded = seed_set_order_from_legacy(tools, &family_layouts, &layouts);
        if !replace {
            let mut merged = Vec::with_capacity(seeded.len());
            let mut seen = BTreeSet::new();
            let backup_listed: BTreeSet<SetKey> = family_layouts.values().flatten().chain(layouts.values().flatten()).copied().collect();
            for &sk in &seeded {
                if backup_listed.contains(&sk) && seen.insert(sk) { merged.push(sk); }
            }
            for &sk in current_res.all_sets() {
                if seen.insert(sk) { merged.push(sk); }
            }
            for sk in seeded {
                if seen.insert(sk) { merged.push(sk); }
            }
            seeded = merged;
        }
        tools.write_set_order(seeded);
    }
    let (mut placed, mut target_member_sets) = (BTreeSet::new(), BTreeSet::new());
    for (&sr, backup_brushes) in &manifest.members {
        let Some(&sk) = set_map.get(&sr) else { continue };
        target_member_sets.insert(sk);
        let mut next: Vec<u32> = backup_brushes.iter().filter_map(|r| brush_map.get(r).copied()).collect();
        placed.extend(next.iter().copied());
        if !replace { for &ex in current_res.brushes_of(sk) { if !next.contains(&ex) { next.push(ex); } } }
        tools.members.insert(sk, next);
    }
    if !replace {
        for (&sk, list) in &mut tools.members { if !target_member_sets.contains(&sk) { list.retain(|id| !placed.contains(id)); } }
    }
    for pb in &manifest.brushes {
        if let Some(&id) = brush_map.get(&PortableBrushRef::Own(pb.uid)) && !placed.contains(&id)
            && let Some(sk) = pb.set.and_then(|sr| set_map.get(&sr).copied())
        {
            let fallback = (!tools.members.contains_key(&sk)).then(|| ResolvedLibrary::of(tools).brushes_of(sk).to_vec());
            let list = tools.members.entry(sk).or_insert_with(|| fallback.unwrap_or_default());
            if !list.contains(&id) { list.push(id); }
        }
    }
    let backup_pins: Vec<u32> = manifest.pins.iter().filter_map(|r| brush_map.get(r).copied()).collect();
    if replace {
        tools.pins = backup_pins;
        if !unmatched_own.is_empty() {
            let title = l.text(MessageId::BRUSH_LIBRARY_KEPT_SET);
            let kept = allocate_unique_own_set(tools, Tool::Brush, &title, None, PortableId::random(), l)?;
            tools.members.insert(kept, unmatched_own);
        }
    } else {
        let mut pins = backup_pins;
        for &id in &tools.pins { if !pins.contains(&id) && !matched_brushes.contains(&id) { pins.push(id); } }
        tools.pins = pins;
    }
    deduplicate_names(tools, l);
    tools.reconcile_remembered();
    tools.refresh_all_compiled_curves();
    let changed = *tools != before_tools;
    let mut touched_pins = before_pins;
    for &id in &tools.pins { if !touched_pins.contains(&id) { touched_pins.push(id); } }
    Ok(RestoreBackupResult { changed, touched_pins })
}

fn set_or_remove<K: Ord, V>(map: &mut BTreeMap<K, V>, key: K, val: Option<V>) {
    if let Some(v) = val { map.insert(key, v); } else { map.remove(&key); }
}

fn deduplicate_names(tools: &mut ToolMemory, l: &Localizer) {
    let resolved = ResolvedLibrary::of(tools);
    let mut taken: HashSet<String> = resolved.all_sets().iter().filter_map(|s| match s { SetKey::Builtin(g) => Some(g.localized_label(l).trim().to_lowercase()), _ => None }).collect();
    for &set in resolved.all_sets() {
        if let SetKey::Own(id) = set && let Some(own) = tools.sets.get_mut(&id) {
            let next = unique_name_in_taken(&own.name, &taken);
            if next != own.name { (own.name, own.generation) = (next.clone(), own.generation.wrapping_add(1)); }
            taken.insert(next.trim().to_lowercase());
        }
    }
    for list in ResolvedLibrary::of(tools).set_brushes.values() {
        let mut taken: HashSet<String> = list.iter().filter(|&&id| id < OWN_BRUSH_FIRST).filter_map(|&id| tools.label(id, l)).map(|s| s.trim().to_lowercase()).collect();
        for &id in list {
            if id >= OWN_BRUSH_FIRST && let Some(own) = tools.brushes.get_mut(&id) {
                let next = unique_name_in_taken(&own.name, &taken);
                if next != own.name { (own.name, own.generation) = (next.clone(), own.generation.wrapping_add(1)); }
                taken.insert(next.trim().to_lowercase());
            }
        }
    }
}
