use crate::brush_library::{
    default_set_order, library_tool, seed_set_order_from_legacy, valid_library_name, BrushMeta, BrushSetFamily,
    LibraryKey, OwnLibrary, OwnSet, ResolvedLibrary, SetKey, SET_NAME_LIMIT,
};
use crate::brush_recipes::{Look, NEEDS_NEWER, OldBrush, brush_type, recipe_tool, saved, saved_curves};
use crate::brush_settings::{BrushFields, BrushType, SavedBrushImages, SavedBrushTexture, SavedBrushTip};
use crate::lenient;
use crate::localization::{Localizer, MessageId};
use crate::paper_library::{valid_paper_id, BrushAssetCapacity, BrushAssetKind, BRUSH_ASSET_ENTRIES};
use crate::tools::{self, OwnBrush, Tool, ToolGroup, ToolMemory, OWN_BRUSH_FIRST};
use crate::OWN_SET_FIRST;
use layer_core::authored::PortableId;
use layer_core::color::RgbColor;
use layer_core::recipe::{table::MainOnly, Engine, PictureUse, Recipe, SavedRecipe};
use layer_core::DefaultBrushPreset;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value as Json;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::{fmt, str::FromStr};

pub const BRUSH_ARCHIVE_FORMAT: &str = "capy.brushes";
pub const BRUSH_ARCHIVE_VERSION: u32 = 1;
pub const BRUSH_ARCHIVE_RECIPE_VERSION: u32 = 5;
pub const BRUSH_ARCHIVE_RECIPE_V2_VERSION: u32 = 6;
pub const BRUSH_ARCHIVE_COLOR_TIP_VERSION: u32 = 7;
pub const MAX_BRUSH_ARCHIVE_METADATA: usize = 16 * 1024 * 1024;
pub const MAX_BRUSH_JOB_BRUSHES: usize = 20_000;
pub const MAX_BRUSH_ARCHIVE_ENTRIES: usize = 2 + MAX_BRUSH_JOB_BRUSHES + BRUSH_ASSET_ENTRIES;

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
pub enum BrushArchiveKind { Pack, Backup, Library }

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
    pub fn required_assets(&self) -> BTreeSet<(BrushAssetKind, String)> {
        let mut out = BTreeSet::new();
        collect_assets(self.images(), &mut out);
        out
    }
    pub fn images(&self) -> SavedBrushImages<'_> { SavedBrushImages { tip: self.tip.as_ref(), second_tip: self.second_tip.as_ref(), texture: self.texture.as_ref(), second_texture: None } }
}

impl PackBrushOverride {
    fn fields(&self) -> BrushFields {
        BrushFields {
            settings: self.settings.clone(), colors: self.colors.clone(), curves: self.curves.clone(), tip: self.tip.clone(),
            second_tip: self.second_tip.clone(), texture: self.texture.clone(), brush_type: self.brush_type, ..BrushFields::default()
        }
    }
    pub fn images(&self) -> SavedBrushImages<'_> { SavedBrushImages { tip: self.tip.as_ref(), second_tip: self.second_tip.as_ref(), texture: self.texture.as_ref(), second_texture: None } }
}

pub(crate) fn is_absent_options(options: &Option<layer_core::BrushOptions>) -> bool {
    options.as_ref().is_none_or(layer_core::BrushOptions::is_default)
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
    #[serde(skip)] pub skipped: BTreeSet<String>,
}

impl BrushArchiveManifest {
    pub fn empty(kind: BrushArchiveKind) -> Self {
        Self {
            format: BRUSH_ARCHIVE_FORMAT.into(), version: BRUSH_ARCHIVE_VERSION, kind, name: None,
            sets: Vec::new(), brushes: Vec::new(), assets: Vec::new(), set_order: Vec::new(), layouts: BTreeMap::new(), family_layouts: BTreeMap::new(), members: BTreeMap::new(),
            overrides: Vec::new(), pins: Vec::new(), hidden_sets: Vec::new(), hidden_brushes: Vec::new(), tiles: Vec::new(), skipped: BTreeSet::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "target", rename_all = "snake_case")]
pub enum BrushExportTarget { Brush { id: u32 }, Set { set: SetKey }, Library { library: LibraryKey }, LibraryBackup }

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

fn collect_picture_uses(images: SavedBrushImages, out: &mut BTreeSet<(PictureUse, String)>) {
    if let Some(tip) = images.tip {
        for (i, asset) in tip.assets().iter().enumerate() {
            if let Some(id) = layer_core::tip_masks::tip_id_from_asset(asset) {
                out.insert((PictureUse::tip(tip.color_at(i)), id.to_string()));
            }
        }
    }
    if let Some(second_tip) = images.second_tip {
        for asset in second_tip.assets() {
            if let Some(id) = layer_core::tip_masks::tip_id_from_asset(asset) {
                out.insert((PictureUse::Tip, id.to_string()));
            }
        }
    }
    let textures = [(images.texture, images.texture.and_then(|texture| texture.color())), (images.second_texture, None)];
    for (texture, color) in textures {
        if let Some(raw) = texture.and_then(|texture| texture.asset()).and_then(layer_core::paper::paper_id_from_asset)
            && layer_core::paper::built_in_paper(raw).is_none()
            && valid_paper_id(raw)
        {
            out.insert((PictureUse::texture(color), raw.to_string()));
        }
    }
}

fn collect_assets(images: SavedBrushImages, out: &mut BTreeSet<(BrushAssetKind, String)>) {
    let mut uses = BTreeSet::new();
    collect_picture_uses(images, &mut uses);
    out.extend(uses.into_iter().map(|(used, id)| {
        (if used.is_texture() { BrushAssetKind::Texture } else { BrushAssetKind::Tip }, id)
    }));
}

impl PackBrush {
    pub fn validate_authored(&self) -> Result<(), String> {
        self.to_snapshot().map(|_| ())
    }

    pub fn to_snapshot(&self) -> Result<layer_core::BrushSnapshot, String> {
        let PortableBrushRef::Builtin(base) = self.base else {
            return Err("Brush must be based on a built-in preset".into());
        };
        let mut brush = validate_authored(base, tools::baseline(base, [(&self.settings, self.images(), self.brush_type)]), &self.settings, None, &self.colors, &self.curves, None, self.images(), self.brush_type, self.options.as_ref())?;
        brush.prepare_motion_kernels(None);
        Ok(crate::tool_settings::settled(base as u32, brush))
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
    let natural = crate::tool_settings::words::natural_in(settings, crate::brush_settings::natural_parts(&baseline));
    if !curves.iter().all(|(&key, choice)| crate::brush_settings::valid_curve_choice(key, choice, saved_curves.is_some(), natural)) {
        return Err("Invalid brush curve points".into());
    }
    if images.tip.into_iter().chain(images.second_tip).any(|t| !t.is_valid()) { return Err("Invalid brush tip image".into()); }
    if images.texture.into_iter().chain(images.second_texture).any(|t| !t.is_valid()) { return Err("Invalid brush texture image".into()); }
    if brush_type.is_some() && BrushType::of(&tools::defaults(base)).is_none() { return Err("This brush cannot change brush type".into()); }
    ToolMemory::configured(base as u32, baseline, settings, saved_settings, colors, curves, saved_curves, images, brush_type, options, layer_core::color::RgbSpace::Srgb)
}

impl BrushArchiveManifest {
    pub fn required_assets(&self) -> BTreeSet<(BrushAssetKind, String)> {
        let mut out = BTreeSet::new();
        for b in &self.brushes { out.append(&mut b.required_assets()); }
        for o in &self.overrides { collect_assets(o.images(), &mut out); }
        out
    }

    pub fn validate(&self) -> Result<(), ManifestError> {
        let inv = |msg: &str| ManifestError::Invalid(msg.into());
        if self.format != BRUSH_ARCHIVE_FORMAT { return Err(inv("Not a Capy Canvas brush file")); }
        if !(BRUSH_ARCHIVE_VERSION..BRUSH_ARCHIVE_RECIPE_VERSION).contains(&self.version) { return Err(ManifestError::UnsupportedVersion); }
        if self.brushes.len() > MAX_BRUSH_JOB_BRUSHES { return Err(inv("Brush file exceeds brush limit")); }
        if self.kind != BrushArchiveKind::Backup && (!self.layouts.is_empty() || !self.family_layouts.is_empty() || !self.overrides.is_empty() || !self.pins.is_empty() || !self.hidden_sets.is_empty() || !self.hidden_brushes.is_empty() || !self.tiles.is_empty()) {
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
            let baseline = validate_authored(base, tools::baseline(base, [(&b.settings, b.images(), b.brush_type)]), &b.settings, None, &b.colors, &b.curves, None, b.images(), b.brush_type, b.options.as_ref())
                .map_err(ManifestError::Invalid)?;
            baselines.insert(b.uid, (base, baseline, Some(&b.settings), &b.curves));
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
                PortableBrushRef::Own(u) => { let (b, s, sv, cv) = &baselines[&u]; (*b, s.clone(), *sv, *cv) }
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

    pub fn into_pack(self) -> Result<BrushPack, String> {
        let mut library = PackedLibrary { members: self.members, pins: self.pins, ..PackedLibrary::default() };
        library.set_order = if self.set_order.is_empty() { old_set_order(&self.sets, &self.family_layouts, &self.layouts) } else { self.set_order };
        for ov in self.overrides {
            library.brushes.insert(ov.target, LibraryBrush { changes: ov.fields(), panel: ov.panel, ..LibraryBrush::default() });
        }
        let mut brushes = Vec::with_capacity(self.brushes.len());
        let listed: Vec<_> = library.members.values().flatten().copied().collect();
        let place: HashMap<_, _> = listed.into_iter().enumerate().rev().map(|(place, brush)| (brush, place)).collect();
        for old in self.brushes {
            let (id, base) = (PortableBrushRef::Own(old.uid), old.base_preset()? as u32);
            let changes = library.brushes.get(&id).map(|known| known.changes.clone()).unwrap_or_default();
            let own = OwnBrush {
                base, name: old.name.clone(), settings: old.settings, colors: old.colors, curves: old.curves, tip: old.tip, second_tip: old.second_tip,
                texture: old.texture, brush_type: old.brush_type, options: old.options, uid: Some(old.uid), ..OwnBrush::default()
            };
            let OldBrush { recipe, woken, .. } = own.converted(OWN_BRUSH_FIRST, &changes)?;
            if woken != BrushFields::default() { library.brushes.entry(id).or_default().changes = woken.added_to(&changes); }
            let set = self.sets.iter().position(|set| old.set == Some(PortableSetRef::Own(set.uid)));
            brushes.push((place.get(&id).copied().unwrap_or(usize::MAX), PackedBrush { recipe: (&recipe).try_into()?, name: old.name, base, set, meta: old.meta.unwrap_or_default() }));
        }
        brushes.sort_by_key(|(place, _)| *place);
        Ok(BrushPack {
            name: self.name,
            sets: self.sets.into_iter().map(|set| PackedSet { id: set.uid, name: set.name, tool: set.tool, origin: set.origin, show_under: None }).collect(),
            brushes: brushes.into_iter().map(|(_, brush)| brush).collect(),
            library: (self.kind == BrushArchiveKind::Backup).then_some(library),
            makes_library: false,
        })
    }
}

fn old_set_order(sets: &[PackSet], families: &BTreeMap<BrushSetFamily, Vec<PortableSetRef>>, layouts: &BTreeMap<Tool, Vec<PortableSetRef>>) -> Vec<PortableSetRef> {
    if families.is_empty() && layouts.is_empty() { return Vec::new(); }
    let ids: Vec<_> = (OWN_SET_FIRST..).zip(sets).collect();
    let mut memory = ToolMemory::default();
    memory.sets.extend(ids.iter().map(|&(id, set)| (id, OwnSet { id, tool: set.tool, name: set.name.clone(), origin: set.origin, uid: Some(set.uid), generation: 0, show_under: None })));
    let local = |set: &PortableSetRef| match *set {
        PortableSetRef::Builtin(group) => Some(SetKey::Builtin(group)),
        PortableSetRef::Own(uid) => ids.iter().find(|(_, set)| set.uid == uid).map(|(id, _)| SetKey::Own(*id)),
    };
    let listed = |sets: &Vec<PortableSetRef>| sets.iter().filter_map(local).collect::<Vec<_>>();
    let order = seed_set_order_from_legacy(&memory, &families.iter().map(|(family, sets)| (*family, listed(sets))).collect(), &layouts.iter().map(|(tool, sets)| (library_tool(*tool), listed(sets))).collect());
    order.into_iter().filter_map(|set| Some(match set {
        SetKey::Builtin(group) => PortableSetRef::Builtin(group),
        SetKey::Own(own) => PortableSetRef::Own(ids.iter().find(|(id, _)| *id == own)?.1.uid),
    })).collect()
}

fn drop_references(json: &mut Json, gone: &mut impl FnMut(&str) -> bool) {
    match json {
        Json::Array(items) => {
            items.retain(|item| !item.as_str().or_else(|| item["target"].as_str()).is_some_and(&mut *gone));
            for item in items { drop_references(item, gone); }
        }
        Json::Object(members) => {
            members.retain(|key, _| !gone(key));
            for value in members.values_mut() { drop_references(value, gone); }
        }
        _ => {}
    }
}

fn drop_unknown_built_ins(json: &mut Json, skipped: &mut BTreeSet<String>) {
    drop_references(json, &mut |reference| {
        let Some(name) = reference.strip_prefix("builtin:").filter(|name| !name.contains('/')) else { return false };
        if reference.parse::<PortableBrushRef>().is_ok() || reference.parse::<PortableSetRef>().is_ok() { return false; }
        if name.starts_with(|first: char| first.is_ascii_uppercase()) { skipped.insert(split_words(name)); }
        true
    });
}

fn split_words(name: &str) -> String {
    let mut words = String::new();
    for letter in name.chars() {
        if letter.is_uppercase() && !words.is_empty() { words.push(' '); }
        words.push(letter);
    }
    words
}

fn parse_manifest(bytes: &[u8]) -> Result<Json, ManifestError> {
    let json = layer_core::package::parse_json(bytes, MAX_BRUSH_ARCHIVE_METADATA).map_err(|e| {
        let text = e.to_string();
        if text.contains("Duplicate JSON key") { ManifestError::DuplicateKey } else { ManifestError::Invalid(format!("Invalid brush manifest: {text}")) }
    })?;
    if json["format"] != BRUSH_ARCHIVE_FORMAT { return Err(ManifestError::Invalid("Not a Capy Canvas brush file".into())); }
    Ok(json)
}

pub fn manifest_version(bytes: &[u8]) -> Option<u32> {
    #[derive(Deserialize)]
    struct Versioned { version: u32 }
    serde_json::from_slice::<Versioned>(bytes).ok().map(|manifest| manifest.version)
}

pub fn parse_manifest_strict(bytes: &[u8]) -> Result<BrushArchiveManifest, ManifestError> {
    let mut value = parse_manifest(bytes)?;
    let mut skipped = BTreeSet::new();
    let mut gone = BTreeSet::new();
    if let Some(brushes) = value.get_mut("brushes").and_then(Json::as_array_mut) {
        brushes.retain(|brush| {
            let unknown = brush["base"].as_str().is_some_and(|base| base.starts_with("builtin:") && base.parse::<PortableBrushRef>().is_err());
            if unknown {
                skipped.extend(brush["name"].as_str().map(str::to_owned));
                gone.extend(brush["uid"].as_str().map(|uid| format!("uid:{uid}")));
            }
            !unknown
        });
    }
    drop_references(&mut value, &mut |reference| gone.contains(reference));
    drop_unknown_built_ins(&mut value, &mut skipped);
    let known = |setting: &str, value: &Json| match setting {
        crate::tool_settings::COLOR_MIXING => layer_core::ColorMixSpace::ALL.iter().any(|&mix| value.as_f64() == Some(f64::from(mix as u8))),
        crate::tool_settings::SECOND_COLOR_SOURCE => layer_core::SecondColorSource::ALL.iter().any(|&source| value.as_f64() == Some(f64::from(source as u8))),
        _ => true,
    };
    for section in ["brushes", "overrides"] {
        for item in value.get_mut(section).and_then(Json::as_array_mut).into_iter().flatten() {
            if let Some(settings) = item.get_mut("settings").and_then(Json::as_object_mut) { settings.retain(|setting, value| known(setting, value)); }
        }
    }
    let mut manifest: BrushArchiveManifest = serde_json::from_value(value).map_err(|e| ManifestError::Invalid(format!("Invalid brush manifest: {e}")))?;
    let typed = |brush: layer_core::BrushSnapshot, brush_type: Option<BrushType>| match brush_type {
        Some(target) => crate::brush_settings::rebase_brush_for_type(&brush, target),
        None => brush,
    };
    let mut bases = BTreeMap::new();
    for b in &mut manifest.brushes {
        if let Ok(preset) = b.base_preset() {
            let brush = typed(tools::baseline(preset, [(&b.settings, b.images(), b.brush_type)]), b.brush_type);
            crate::tool_settings::read_old_stamp_edges(preset, &brush, &mut b.settings);
            bases.insert(b.uid, (preset, brush));
        }
    }
    for ov in &mut manifest.overrides {
        let base = match ov.target {
            PortableBrushRef::Builtin(preset) => Some((preset, tools::baseline(preset, [(&ov.settings, ov.images(), ov.brush_type)]))),
            PortableBrushRef::Own(uid) => bases.get(&uid).cloned(),
        };
        if let Some((preset, brush)) = base {
            crate::tool_settings::read_old_stamp_edges(preset, &typed(brush, ov.brush_type), &mut ov.settings);
        }
    }
    manifest.validate()?;
    manifest.skipped = skipped;
    Ok(manifest)
}

impl ToolMemory {
    pub fn collect_referenced_brush_assets(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for own in self.brushes.values() { collect_assets(own.images(), &mut out); }
        for tip in self.tips.values().chain(self.second_tips.values()) { collect_assets(SavedBrushImages { tip: Some(tip), ..SavedBrushImages::default() }, &mut out); }
        for tex in self.textures.values().chain(self.second_textures.values()) { collect_assets(SavedBrushImages { texture: Some(tex), ..SavedBrushImages::default() }, &mut out); }
        let pictures = self.brushes.values().filter_map(|own| own.recipe.as_ref()).flat_map(SavedRecipe::pictures);
        pictures.map(|(_, name)| name).chain(out.into_iter().map(|(_, id)| id)).collect()
    }

    pub fn sets_needing_uids(&self, target: &BrushExportTarget) -> Vec<u32> {
        let unnamed = |id: &u32| self.sets.get(id).is_some_and(|set| set.uid.is_none());
        match target {
            BrushExportTarget::Set { set: SetKey::Own(id) } => Some(*id).filter(unnamed).into_iter().collect(),
            BrushExportTarget::Library { library } => {
                let sets = ResolvedLibrary::of(self).library_sets.remove(library).unwrap_or_default();
                sets.into_iter().filter_map(|set| if let SetKey::Own(id) = set { Some(id) } else { None }).filter(unnamed).collect()
            }
            BrushExportTarget::LibraryBackup => self.sets.keys().copied().filter(unnamed).collect(),
            _ => Vec::new(),
        }
    }

    fn packed(&self, id: u32, l: &Localizer) -> Result<PackedBrush, String> {
        let name = self.label(id, l).ok_or("Unknown brush")?.to_string();
        let own = self.brushes.get(&id);
        let meta = own.and_then(|own| own.meta.clone()).unwrap_or_default();
        let recipe = match (self.recipe_with(id, |_| true), self.look(id)) {
            (Ok(mut recipe), _) => {
                recipe.name.clone_from(&name);
                if let Some(maker) = &meta.maker { recipe.info.entry("author").or_insert_with(|| maker.as_str().into()); }
                saved(&recipe, l)?
            }
            (Err(why), Some(look)) if why == NEEDS_NEWER => look.saved.clone(),
            (Err(why), _) => return Err(why),
        };
        Ok(PackedBrush { recipe, name, base: self.base(id)? as u32, set: None, meta })
    }

    pub fn portable_brush_ref(&self, id: u32) -> Result<PortableBrushRef, String> {
        if id < OWN_BRUSH_FIRST { Ok(PortableBrushRef::Builtin(tools::preset(id)?)) } else { Ok(PortableBrushRef::Own(self.own_brush_uid(id).ok_or("Own brush has no portable UID")?)) }
    }

    pub fn portable_set_ref(&self, set: SetKey) -> Result<PortableSetRef, String> {
        match set { SetKey::Builtin(g) => Ok(PortableSetRef::Builtin(g)), SetKey::Own(id) => Ok(PortableSetRef::Own(self.own_set_uid(id).ok_or("Own brush set has no portable UID")?)) }
    }

    pub fn capture_brush_pack(&self, target: &BrushExportTarget, l: &Localizer) -> Result<BrushPack, String> {
        if *target == BrushExportTarget::LibraryBackup { self.capture_backup(l) } else { Ok(self.capture_shared(target, l)?.0) }
    }

    pub(crate) fn capture_shared(&self, target: &BrushExportTarget, l: &Localizer) -> Result<(BrushPack, Option<String>), String> {
        let mut pack = self.capture_sets(target, l)?;
        let kept: Vec<_> = pack.brushes.extract_if(.., |brush| brush.recipe.engine().is_some_and(Engine::stays_in_the_app)).map(|brush| brush.name).collect();
        if kept.is_empty() { return Ok((pack, None)); }
        let mut names = fluent_bundle::FluentArgs::new();
        names.set("brushes", kept.join(", "));
        let note = l.format(MessageId::BRUSH_LIBRARY_EXPORT_NOT_SHARED, &names);
        if pack.brushes.is_empty() { Err(note) } else { Ok((pack, Some(note))) }
    }

    pub fn capture_abr_pack(&self, target: &BrushExportTarget, l: &Localizer) -> Result<BrushPack, String> {
        let pack = self.capture_sets(target, l)?;
        if pack.brushes.is_empty() { return Err("Choose at least one brush to export".into()); }
        Ok(pack)
    }

    fn capture_sets(&self, target: &BrushExportTarget, l: &Localizer) -> Result<BrushPack, String> {
        let resolved = ResolvedLibrary::of(self);
        let (name, sets) = match *target {
            BrushExportTarget::Brush { id } => {
                let brush = self.packed(id, l)?;
                return Ok(BrushPack { name: Some(brush.name.clone()), brushes: vec![brush], ..BrushPack::default() });
            }
            BrushExportTarget::Set { set } => (resolved.set_label(self, set, l), vec![set]),
            BrushExportTarget::Library { library } if resolved.has_library(library) => (resolved.library_label(self, library, l), resolved.sets_of_library(library).to_vec()),
            BrushExportTarget::Library { .. } => return Err("Unknown brush library".into()),
            BrushExportTarget::LibraryBackup => return Err("Choose a brush or set to export".into()),
        };
        let mut pack = BrushPack { name: Some(name.to_string()), makes_library: matches!(target, BrushExportTarget::Library { .. }), ..BrushPack::default() };
        for (index, set) in sets.into_iter().enumerate() {
            let (tool, id, origin, show_under) = match set {
                SetKey::Builtin(group) => (resolved.primary_tool_of_set(set).ok_or("Unknown brush set")?, None, Some(group), None),
                SetKey::Own(id) => {
                    let own = self.sets.get(&id).ok_or("Unknown brush set")?;
                    (library_tool(own.tool), self.own_set_uid(id), own.origin, own.show_under)
                }
            };
            pack.sets.push(PackedSet { id: id.unwrap_or_else(PortableId::random), name: resolved.set_label(self, set, l).to_string(), tool, origin, show_under });
            for &id in resolved.brushes_of(set) { pack.brushes.push(PackedBrush { set: Some(index), ..self.packed(id, l)? }); }
        }
        Ok(pack)
    }

    fn capture_backup(&self, l: &Localizer) -> Result<BrushPack, String> {
        let mut woken = self.clone();
        for &id in self.brushes.keys() { woken.wake(id); }
        let resolved = ResolvedLibrary::of(self);
        let mut pack = BrushPack::default();
        for set in self.sets.values() {
            pack.sets.push(PackedSet { id: set.uid.ok_or("Own brush set has no portable UID")?, tool: library_tool(set.tool), name: set.name.clone(), origin: set.origin, show_under: None });
        }
        for (&id, own) in &woken.brushes {
            let set = resolved.set_of(id).and_then(|key| self.sets.keys().position(|&set| key == SetKey::Own(set)));
            pack.brushes.push(PackedBrush { recipe: own.recipe_named(id, &own.name, l)?, name: own.name.clone(), base: own.base, set, meta: own.meta.clone().unwrap_or_default() });
        }
        let listed = |ids: &Vec<u32>| ids.iter().filter_map(|&id| self.portable_brush_ref(id).ok()).collect();
        let mut library = PackedLibrary {
            set_order: resolved.all_sets().iter().filter_map(|&set| self.portable_set_ref(set).ok()).collect(),
            members: self.members.iter().filter_map(|(&set, ids)| Some((self.portable_set_ref(set).ok()?, listed(ids)))).collect(),
            pins: listed(&self.pins),
            show_under: self.sets.values().filter_map(|set| Some((PortableSetRef::Own(set.uid?), set.show_under?))).collect(),
            libraries: self.libraries.clone(),
            library_order: self.library_order.clone(),
            set_libraries: self.set_libraries.iter().filter_map(|(&set, &library)| Some((self.portable_set_ref(set).ok()?, library))).collect(),
            main_library_name: self.main_library_name.clone(),
            brushes: BTreeMap::new(),
        };
        for id in DefaultBrushPreset::ALL.into_iter().map(|preset| preset as u32).chain(self.brushes.keys().copied()) {
            let values = woken.values(id);
            let brush = LibraryBrush { changes: values.overrides, panel: self.panel.get(&id).cloned(), eraser_values: values.eraser_values, ..LibraryBrush::default() };
            if brush != LibraryBrush::default() { library.brushes.insert(self.portable_brush_ref(id)?, brush); }
        }
        pack.library = Some(library);
        Ok(pack)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BrushPack {
    pub name: Option<String>,
    pub sets: Vec<PackedSet>,
    pub brushes: Vec<PackedBrush>,
    pub library: Option<PackedLibrary>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub makes_library: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PackedSet {
    pub id: PortableId,
    pub name: String,
    pub tool: Tool,
    pub origin: Option<ToolGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_under: Option<Tool>,
}

impl PackedSet {
    fn blank() -> Self { Self { id: PortableId::random(), name: String::new(), tool: Tool::Brush, origin: None, show_under: None } }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PackedBrush {
    pub recipe: SavedRecipe,
    pub name: String,
    pub base: u32,
    pub set: Option<usize>,
    pub meta: BrushMeta,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PackedLibrary {
    #[serde(default, deserialize_with = "lenient::vec")] pub set_order: Vec<PortableSetRef>,
    #[serde(default, deserialize_with = "lenient::map", skip_serializing_if = "BTreeMap::is_empty")] pub show_under: BTreeMap<PortableSetRef, Tool>,
    #[serde(default, deserialize_with = "lenient::map_of_vecs", skip_serializing_if = "BTreeMap::is_empty")] pub members: BTreeMap<PortableSetRef, Vec<PortableBrushRef>>,
    #[serde(default, deserialize_with = "lenient::vec", skip_serializing_if = "Vec::is_empty")] pub pins: Vec<PortableBrushRef>,
    #[serde(default, deserialize_with = "lenient::map", skip_serializing_if = "BTreeMap::is_empty")] pub libraries: BTreeMap<PortableId, OwnLibrary>,
    #[serde(default, deserialize_with = "lenient::vec", skip_serializing_if = "Vec::is_empty")] pub library_order: Vec<LibraryKey>,
    #[serde(default, deserialize_with = "lenient::map", skip_serializing_if = "BTreeMap::is_empty")] pub set_libraries: BTreeMap<PortableSetRef, PortableId>,
    #[serde(default, deserialize_with = "lenient::or_default", skip_serializing_if = "Option::is_none")] pub main_library_name: Option<String>,
    #[serde(default, deserialize_with = "lenient::map", skip_serializing_if = "BTreeMap::is_empty")] pub brushes: BTreeMap<PortableBrushRef, LibraryBrush>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LibraryBrush {
    #[serde(default, deserialize_with = "lenient::or_default", skip_serializing_if = "Option::is_none")] pub base: Option<PortableBrushRef>,
    #[serde(default, deserialize_with = "lenient::or_default", skip_serializing_if = "Option::is_none")] pub name: Option<String>,
    #[serde(default, deserialize_with = "lenient::or_default", skip_serializing_if = "BrushMeta::is_empty")] pub meta: BrushMeta,
    #[serde(default, deserialize_with = "lenient::or_default", skip_serializing_if = "is_unchanged")] pub changes: BrushFields,
    #[serde(default, deserialize_with = "lenient::or_default", skip_serializing_if = "Option::is_none")] pub panel: Option<Vec<String>>,
    #[serde(default, deserialize_with = "lenient::map", skip_serializing_if = "BTreeMap::is_empty")] pub eraser_values: BTreeMap<String, f32>,
}

fn is_unchanged(changes: &BrushFields) -> bool { *changes == BrushFields::default() }

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackManifest {
    format: String,
    version: u32,
    kind: BrushArchiveKind,
    #[serde(default, skip_serializing_if = "Option::is_none")] name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")] sets: Vec<ListedSet>,
    #[serde(default, skip_serializing_if = "Option::is_none")] library: Option<PackedLibrary>,
    #[serde(skip)] pub skipped: BTreeSet<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListedSet {
    id: PortableId,
    name: String,
    tool: Tool,
    #[serde(default, deserialize_with = "lenient::or_default", skip_serializing_if = "Option::is_none")] origin: Option<ToolGroup>,
    #[serde(default, deserialize_with = "lenient::or_default", skip_serializing_if = "Option::is_none")] show_under: Option<Tool>,
    #[serde(default)] brushes: Vec<PortableId>,
}

impl PackManifest {
    pub fn read(bytes: &[u8]) -> Result<Self, ManifestError> {
        let mut json = parse_manifest(bytes)?;
        if !matches!(json["version"].as_u64(), Some(v) if (u64::from(BRUSH_ARCHIVE_RECIPE_VERSION)..=u64::from(BRUSH_ARCHIVE_COLOR_TIP_VERSION)).contains(&v)) {
            return Err(ManifestError::UnsupportedVersion);
        }
        let mut skipped = BTreeSet::new();
        if let Some(library) = json.get_mut("library") { drop_unknown_built_ins(library, &mut skipped); }
        let manifest: Self = serde_json::from_value(json).map_err(|e| ManifestError::Invalid(format!("Invalid brush manifest: {e}")))?;
        if manifest.library.is_some() != manifest.is_backup() { return Err(ManifestError::Invalid("Only a backup holds a library".into())); }
        if !check_unique_uids(manifest.sets.iter().map(|set| set.id)) { return Err(ManifestError::DuplicateSetUid); }
        if !check_unique_uids(manifest.listed()) { return Err(ManifestError::DuplicateBrushUid); }
        Ok(Self { skipped, ..manifest })
    }

    pub fn is_backup(&self) -> bool { self.kind == BrushArchiveKind::Backup }

    pub fn listed(&self) -> impl Iterator<Item = PortableId> { self.sets.iter().flat_map(|set| set.brushes.iter().copied()) }

    pub fn pack(mut self, mut recipes: BTreeMap<PortableId, (String, SavedRecipe)>) -> BrushPack {
        let mut library = self.library.take();
        let listed: BTreeSet<_> = self.listed().collect();
        let order: Vec<_> = self.sets.iter().enumerate().flat_map(|(set, listed)| listed.brushes.iter().map(move |id| (Some(set), *id))).collect();
        let loose: Vec<_> = recipes.keys().filter(|id| !listed.contains(id)).map(|id| (None, *id)).collect();
        let brushes = order.into_iter().chain(loose).filter_map(|(set, id)| {
            let (name, recipe) = recipes.remove(&id)?;
            let known = library.as_mut().and_then(|library| library.brushes.get_mut(&PortableBrushRef::Own(id)));
            let (base, renamed, meta) = known.map(|known| (known.base.take(), known.name.take(), std::mem::take(&mut known.meta))).unwrap_or_default();
            let base = if let Some(PortableBrushRef::Builtin(base)) = base { base as u32 } else { base_of(&recipe) };
            Some(PackedBrush { recipe, name: renamed.unwrap_or(name), base, set, meta })
        }).collect();
        let sets = self.sets.into_iter().map(|set| PackedSet {
            id: set.id, name: set.name, tool: library_tool(set.tool), origin: set.origin,
            show_under: set.show_under.filter(|tool| BrushSetFamily::Drawing.tools().contains(tool)),
        }).collect();
        BrushPack { name: self.name, sets, brushes, library, makes_library: self.kind == BrushArchiveKind::Library }
    }
}

pub(crate) fn base_of(recipe: &SavedRecipe) -> u32 {
    let (tool, kind) = (recipe.tool(), recipe.engine().and_then(brush_type));
    let of_tool = |preset: &DefaultBrushPreset| tool == Some(recipe_tool(tools::tool(*preset as u32)));
    let of_kind = |preset: &DefaultBrushPreset| BrushType::of(&tools::defaults(*preset)) == kind;
    let usual = tool.into_iter().flat_map(|tool| Tool::ALL.into_iter().filter(move |own| recipe_tool(*own) == tool)).filter_map(|tool| tools::preset(tool.default_preset()).ok());
    let first: Vec<_> = kind.map(BrushType::template_preset).into_iter().chain(usual).chain(DefaultBrushPreset::ALL).collect();
    let fits = first.iter().find(|preset| of_tool(preset) && of_kind(preset)).or_else(|| first.iter().find(|preset| of_tool(preset)));
    fits.copied().unwrap_or(DefaultBrushPreset::Paintbrush) as u32
}

impl BrushPack {
    pub fn manifest(&self) -> Result<Vec<u8>, String> {
        let id = |brush: &PackedBrush| brush.recipe.id().ok_or("A brush has no ID");
        let mut library = self.library.clone();
        let mut own_types = BTreeMap::new();
        if let Some(library) = &mut library {
            for brush in &self.brushes {
                let own = PortableBrushRef::Own(id(brush)?);
                let known = library.brushes.entry(own).or_default();
                if !known.changes.settings.is_empty() { own_types.insert(own, brush.recipe.engine().and_then(brush_type)); }
                (known.base, known.meta) = (tools::preset(brush.base).ok().map(PortableBrushRef::Builtin), brush.meta.clone());
                known.name = brush.recipe.read("").is_none().then(|| brush.name.clone());
            }
        }
        let sets = self.sets.iter().enumerate().map(|(index, set)| Ok(ListedSet {
            id: set.id, name: set.name.clone(), tool: set.tool, origin: set.origin, show_under: set.show_under,
            brushes: self.brushes.iter().filter(|brush| brush.set == Some(index)).map(id).collect::<Result<_, _>>()?,
        }));
        let needs_color = self.brushes.iter().any(|brush| brush.recipe.uses_picture_color())
            || library.as_ref().is_some_and(|lib| lib.brushes.values().any(|known| known.changes.uses_picture_color()));
        let needs_v2 = library.as_ref().is_some_and(|lib| {
            lib.brushes.iter().any(|(brush, LibraryBrush { changes, .. })| {
                let kind = changes.brush_type.or_else(|| match brush {
                    PortableBrushRef::Builtin(preset) => BrushType::of(&tools::baseline(*preset, [(&changes.settings, changes.images(), None)])),
                    own => own_types.get(own).copied().flatten(),
                });
                let engine = if kind == Some(BrushType::Ink) { Engine::Ink } else { Engine::Stamp };
                changes.settings.iter().any(|(id, value)| {
                    layer_core::recipe::table::version_of(engine, id) > 1
                        || id == "second_mode"
                            && value.fract() == 0.0
                            && (0.0..=255.0).contains(value)
                            && layer_core::SecondBrushJoin::from_code(*value as u8).is_some_and(|join| join.version() > 1)
                })
            })
        });
        let version = if needs_color {
            BRUSH_ARCHIVE_COLOR_TIP_VERSION
        } else if needs_v2 {
            BRUSH_ARCHIVE_RECIPE_V2_VERSION
        } else {
            BRUSH_ARCHIVE_RECIPE_VERSION
        };
        let manifest = PackManifest {
            format: BRUSH_ARCHIVE_FORMAT.into(), version, name: self.name.clone(), sets: sets.collect::<Result<_, String>>()?,
            kind: if library.is_some() { BrushArchiveKind::Backup } else if self.makes_library { BrushArchiveKind::Library } else { BrushArchiveKind::Pack },
            library, skipped: BTreeSet::new(),
        };
        serde_json::to_vec(&manifest).map_err(|error| error.to_string())
    }

    pub fn picture_uses(&self) -> impl Iterator<Item = (PictureUse, String)> + '_ {
        let mut found = BTreeSet::new();
        for changed in self.library.iter().flat_map(|library| library.brushes.values()) {
            collect_picture_uses(changed.changes.images(), &mut found);
        }
        let painted = self.brushes.iter().flat_map(|brush| brush.recipe.pictures());
        painted.chain(found)
    }

    pub fn pictures(&self) -> BTreeMap<String, BrushAssetKind> {
        self.picture_uses().map(|(used, name)| (name, if used.is_texture() { BrushAssetKind::Texture } else { BrushAssetKind::Tip })).collect()
    }

    pub fn rename_pictures(&mut self, names: &BTreeMap<String, String>) -> Result<(), String> {
        for brush in &mut self.brushes {
            let Some(mut recipe) = brush.recipe.read(&brush.name).filter(|recipe| recipe.pictures().any(|(_, name)| names.contains_key(name))) else { continue };
            recipe.rename_pictures(names);
            brush.recipe = (&recipe).try_into()?;
        }
        for known in self.library.iter_mut().flat_map(|library| library.brushes.values_mut()) { known.changes.rename_pictures(names); }
        Ok(())
    }

    pub fn keep_changes_with(&mut self, mut usable: impl FnMut(PictureUse, &str) -> bool) {
        let mut there = |images: SavedBrushImages| {
            let mut needed = BTreeSet::new();
            collect_picture_uses(images, &mut needed);
            needed.iter().all(|(used, name)| usable(*used, name))
        };
        for BrushFields { tip, second_tip, texture, second_texture, .. } in self.library.iter_mut().flat_map(|library| library.brushes.values_mut()).map(|known| &mut known.changes) {
            tip.take_if(|tip| !there(SavedBrushImages { tip: Some(tip), ..SavedBrushImages::default() }));
            second_tip.take_if(|tip| !there(SavedBrushImages { second_tip: Some(tip), ..SavedBrushImages::default() }));
            texture.take_if(|texture| !there(SavedBrushImages { texture: Some(texture), ..SavedBrushImages::default() }));
            second_texture.take_if(|texture| !there(SavedBrushImages { second_texture: Some(texture), ..SavedBrushImages::default() }));
        }
    }

    pub fn abr_assets(&self) -> BTreeSet<(BrushAssetKind, String)> {
        let mut out = BTreeSet::new();
        for brush in self.brushes.iter().filter_map(|brush| brush.painted().ok()) {
            let (tip, texture) = (SavedBrushTip::from_tip(&brush.tip), SavedBrushTexture::from_grain(brush.grain.as_ref()));
            collect_assets(SavedBrushImages { tip: Some(&tip), texture: Some(&texture), ..SavedBrushImages::default() }, &mut out);
            out.extend(brush.tip.assets().iter().filter_map(|asset| layer_core::recipe::built_in_picture_name(&asset.0)).map(|name| (BrushAssetKind::Tip, name.to_owned())));
        }
        out
    }

    fn ids(&self) -> (BTreeSet<PortableId>, BTreeSet<PortableId>) {
        let own = |brush: &PortableBrushRef| if let PortableBrushRef::Own(id) = brush { Some(*id) } else { None };
        let own_set = |set: &PortableSetRef| if let PortableSetRef::Own(id) = set { Some(*id) } else { None };
        let mut brushes: BTreeSet<_> = self.brushes.iter().filter_map(|brush| brush.recipe.id()).collect();
        let mut sets: BTreeSet<_> = self.sets.iter().map(|set| set.id).collect();
        if let Some(library) = &self.library {
            brushes.extend(library.pins.iter().chain(library.brushes.keys()).chain(library.members.values().flatten()).filter_map(own));
            sets.extend(library.set_order.iter().chain(library.members.keys()).filter_map(own_set));
        }
        (brushes, sets)
    }
}

impl PackedBrush {
    pub fn painted(&self) -> Result<layer_core::BrushSnapshot, String> {
        Ok(crate::tool_settings::settled(self.base, Look::read(&self.recipe, &self.name)?.brush))
    }

    fn own(&self, name: String, id: PortableId, meta: BrushMeta, l: &Localizer) -> Result<OwnBrush, String> {
        let recipe = match self.recipe.read(&self.name) {
            Some(recipe) => Some(saved(&Recipe { id: id.to_string(), name: name.clone(), ..recipe }, l)?),
            None => self.recipe.with_id(id),
        };
        Ok(OwnBrush { base: self.base, name, recipe: Some(recipe.ok_or(NEEDS_NEWER)?), meta: Some(meta).filter(|meta| !meta.is_empty()), generation: 1, ..OwnBrush::default() })
    }
}

impl TryFrom<&Recipe> for PackedBrush {
    type Error = &'static str;

    fn try_from(recipe: &Recipe) -> Result<Self, Self::Error> {
        let (name, recipe) = (recipe.name.clone(), SavedRecipe::try_from(recipe)?);
        Ok(Self { base: base_of(&recipe), recipe, name, set: None, meta: BrushMeta::default() })
    }
}

pub(crate) fn waiting_pack<'de, D: serde::Deserializer<'de>, P: From<BrushPack>>(input: D) -> Result<P, D::Error> {
    use serde::de::Error;
    let json = Json::deserialize(input)?;
    let pack = if json.get("format").is_some() {
        serde_json::from_value::<BrushArchiveManifest>(json).map_err(D::Error::custom)?.into_pack().map_err(D::Error::custom)?
    } else {
        serde_json::from_value(json).map_err(D::Error::custom)?
    };
    Ok(P::from(pack))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportPackFilePlan {
    pub source_name: String,
    #[serde(alias = "manifest", deserialize_with = "waiting_pack")]
    pub pack: BrushPack,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<BrushImportNote>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportPackSkipped {
    pub source_name: String,
    pub reason: String,
}

impl fmt::Display for ImportPackSkipped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, "{}: {}", self.source_name, self.reason) }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BrushImportNote {
    TipsScaledDown,
    SecondBrushSettingsLeftOff { settings: Vec<MainOnly> },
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
    SutPixelEdgesLeftOff,
    SutDualBrushLeftOut,
    SutRibbonColorLeftOff,
    ProcreateDamagedBrushes { count: usize },
    ProcreateUnsupportedVersions { count: usize },
    ProcreateStockAssetsReplaced,
    ProcreateDamagedImages,
    ProcreateMaterialsLeftOut,
    ProcreateWetMixApproximate,
    ProcreateEdgesApproximate,
    ProcreateGrainsCapped,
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
            Self::SutPixelEdgesLeftOff => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_SUT_PIXEL_EDGES).to_string(),
            Self::SutDualBrushLeftOut => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_SUT_DUAL_BRUSH).to_string(),
            Self::SutRibbonColorLeftOff => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_SUT_RIBBON_COLOR).to_string(),
            Self::ProcreateDamagedBrushes { count } => l.format(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_PROCREATE_DAMAGED_BRUSHES, &count_arg(*count)),
            Self::ProcreateUnsupportedVersions { count } => l.format(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_PROCREATE_UNSUPPORTED_VERSIONS, &count_arg(*count)),
            Self::ProcreateStockAssetsReplaced => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_PROCREATE_STOCK_ASSETS).to_string(),
            Self::ProcreateDamagedImages => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_PROCREATE_DAMAGED_IMAGES).to_string(),
            Self::ProcreateMaterialsLeftOut => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_PROCREATE_MATERIALS).to_string(),
            Self::ProcreateWetMixApproximate => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_PROCREATE_WET_MIX).to_string(),
            Self::ProcreateEdgesApproximate => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_PROCREATE_EDGES).to_string(),
            Self::ProcreateGrainsCapped => l.text(MessageId::BRUSH_LIBRARY_IMPORT_NOTE_PROCREATE_GRAINS_CAPPED).to_string(),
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

pub fn abr_export_loss_notes(pack: &BrushPack, l: &Localizer) -> Vec<String> {
    let mut notes = Vec::new();
    let mut add = |id: MessageId| {
        let text = l.text(id).to_string();
        if !notes.contains(&text) { notes.push(text); }
    };
    for b in &pack.brushes {
        let (Ok(snap), Some(recipe)) = (b.painted(), b.recipe.read(&b.name)) else { continue };
        if !snap.is_stamp() || snap.contact.is_some() { add(MessageId::BRUSH_LIBRARY_EXPORT_ABR_LOSS_ENGINE); }
        if matches!(snap.tip, layer_core::BrushTip::Masks { ref assets, .. } if assets.len() > 1) { add(MessageId::BRUSH_LIBRARY_EXPORT_ABR_LOSS_MULTI_TIP); }
        if !saved_curves(&recipe).is_empty() { add(MessageId::BRUSH_LIBRARY_EXPORT_ABR_LOSS_CURVES); }
        if snap.taper.mode != layer_core::TaperMode::Off { add(MessageId::BRUSH_LIBRARY_EXPORT_ABR_LOSS_TAPER); }
        if recipe.second_color.is_some() { add(MessageId::BRUSH_LIBRARY_EXPORT_ABR_LOSS_SECONDARY_COLOR); }
        if recipe.second.is_some() || recipe.main.tip.second_color.is_some() { add(MessageId::BRUSH_LIBRARY_EXPORT_ABR_LOSS_SECOND_TIP); }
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

fn check_packs<'a>(tools: &ToolMemory, packs: impl IntoIterator<Item = &'a BrushPack>, l: &Localizer) -> Result<PortableUidIndex, String> {
    let (brushes, sets): (Vec<_>, Vec<_>) = packs.into_iter().map(BrushPack::ids).unzip();
    check_local_uid_ambiguity(tools, brushes.into_iter().flatten(), sets.into_iter().flatten(), l)
}

pub(crate) fn unique_name_in_taken(base: &str, taken: &HashSet<String>) -> String {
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

pub fn fit_library_pictures(
    packs: &mut [BrushPack],
    pictures: &mut BTreeMap<String, Vec<u8>>,
    capacity: BrushAssetCapacity,
    existing: &HashSet<String>,
) -> Result<(usize, u64), (usize, u64)> {
    let mut working = HashSet::new();
    let mut originals_order = Vec::new();
    let mut seen_originals = HashSet::new();
    for (used, name) in packs.iter().flat_map(BrushPack::picture_uses) {
        if used == PictureUse::Original {
            if seen_originals.insert(name.clone()) { originals_order.push(name); }
        } else {
            working.insert(name);
        }
    }
    let (mut needed_entries, mut needed_bytes) = (0usize, 0u64);
    for (name, png) in pictures.iter() {
        if working.contains(name) && !existing.contains(name) {
            needed_entries += 1;
            needed_bytes = needed_bytes.saturating_add(png.len() as u64);
        }
    }
    if !capacity.fits(needed_entries, needed_bytes) {
        return Err((needed_entries, needed_bytes));
    }
    let mut rem_entries = capacity.remaining_entries().saturating_sub(needed_entries);
    let mut rem_bytes = capacity.remaining_bytes().saturating_sub(needed_bytes);
    let mut dropped = HashSet::new();
    for name in originals_order {
        if working.contains(&name) || existing.contains(&name) { continue; }
        let Some(png) = pictures.get(&name) else { continue };
        let len = png.len() as u64;
        if rem_entries >= 1 && rem_bytes >= len {
            rem_entries -= 1;
            rem_bytes -= len;
            needed_entries += 1;
            needed_bytes = needed_bytes.saturating_add(len);
        } else {
            dropped.insert(name);
        }
    }
    pictures.retain(|name, _| !dropped.contains(name) && (working.contains(name) || seen_originals.contains(name)));
    if !dropped.is_empty() {
        for pack in packs.iter_mut() {
            for brush in &mut pack.brushes {
                let Some(mut recipe) = brush.recipe.read(&brush.name) else { continue };
                let Some(source) = &mut recipe.source else { continue };
                let mut changed = false;
                for told in std::iter::once(&mut source.original).chain(source.second.as_mut()) {
                    let before = told.images.len();
                    told.images.retain(|[id, name]| {
                        if dropped.contains(name) {
                            if !told.missing.contains(id) && told.missing.len() < layer_core::recipe::table::SOURCE_IMAGES {
                                told.missing.push(id.clone());
                            }
                            false
                        } else {
                            true
                        }
                    });
                    changed |= told.images.len() != before;
                }
                if changed && let Ok(saved) = SavedRecipe::try_from(&recipe) {
                    brush.recipe = saved;
                }
            }
        }
    }
    Ok((needed_entries, needed_bytes))
}

fn names_in(resolved: &ResolvedLibrary, tools: &ToolMemory, library: LibraryKey, l: &Localizer) -> HashSet<String> {
    resolved.sets_of_library(library).iter().map(|&set| resolved.set_label(tools, set, l).trim().to_lowercase()).collect()
}

fn allocate_own_set(tools: &mut ToolMemory, set: &PackedSet, library: LibraryKey, taken: &mut HashSet<String>) -> Result<SetKey, String> {
    let name = unique_name_in_taken(&set.name, taken);
    taken.insert(name.trim().to_lowercase());
    let id = tools.alloc_set_id()?;
    let key = SetKey::Own(id);
    tools.sets.insert(id, OwnSet { id, tool: library_tool(set.tool), show_under: set.show_under, name, origin: set.origin, uid: Some(PortableId::random()), generation: 1 });
    if !tools.set_order.is_empty() {
        tools.set_order.push(key);
    }
    tools.put_in_library(key, library);
    tools.members.insert(key, Vec::new());
    Ok(key)
}

fn name_order(name: &str) -> Vec<(String, u64)> {
    let (mut runs, mut text, mut number) = (Vec::new(), String::new(), None::<u64>);
    for c in name.trim().to_lowercase().chars() {
        if let Some(digit) = c.to_digit(10) {
            number = Some(number.unwrap_or(0).saturating_mul(10).saturating_add(digit.into()));
        } else {
            if let Some(number) = number.take() { runs.push((std::mem::take(&mut text), number)); }
            text.push(c);
        }
    }
    runs.push((text, number.unwrap_or(0)));
    runs
}

#[derive(Default)]
pub(crate) struct ImportPackResult { pub created_libraries: Vec<LibraryKey>, pub created_sets: Vec<SetKey>, pub created_brushes: Vec<u32> }

pub(crate) fn apply_import_pack(tools: &mut ToolMemory, plans: &[ImportPackFilePlan], library: LibraryKey, l: &Localizer) -> Result<ImportPackResult, String> {
    if plans.is_empty() { return Err("Choose at least one brush to import".into()); }
    if plans.iter().any(|plan| plan.pack.library.is_some()) { return Err("Choose a brush pack file to import".into()); }
    check_packs(tools, plans.iter().map(|plan| &plan.pack), l)?;
    let library = Some(library).filter(|&library| tools.has_library(library)).unwrap_or_default();
    let resolved = ResolvedLibrary::of(tools);
    let mut taken_libraries: HashSet<String> = resolved.libraries.iter().map(|&library| resolved.library_label(tools, library, l).trim().to_lowercase()).collect();
    let mut taken_here = names_in(&resolved, tools, library, l);
    let default_set_name = l.text(MessageId::BRUSH_LIBRARY_NEW_SET);
    let mut created = ImportPackResult::default();
    let mut taken_by_set: HashMap<SetKey, HashSet<String>> = HashMap::new();
    let loose = |plan: &ImportPackFilePlan| plan.pack.sets.is_empty() && plan.pack.brushes.len() == 1;
    let share = plans.iter().filter(|plan| loose(plan)).count() > 1;
    let mut plans: Vec<_> = plans.iter().map(|plan| (share && loose(plan), plan)).collect();
    plans.sort_by_cached_key(|(shared, plan)| shared.then(|| name_order(&plan.pack.brushes[0].name)));
    let mut set_map = BTreeMap::new();
    for (index, (shared, ImportPackFilePlan { source_name, pack, .. })) in plans.into_iter().enumerate() {
        let own_name = |name: &str| Some(name.trim()).filter(|name| !name.is_empty()).map(str::to_owned);
        let pack_name = || own_name(pack.name.as_deref()?);
        let first = pack.sets.first();
        let file_name = if shared { l.text(MessageId::BRUSH_LIBRARY_IMPORTED_SET).to_string() } else {
            first.and_then(|set| own_name(&set.name)).or_else(pack_name).unwrap_or_else(|| file_stem_set_name(source_name, &default_set_name))
        };
        let file_set = PackedSet { name: file_name, ..first.cloned().unwrap_or_else(PackedSet::blank) };
        let mut taken_inside = HashSet::new();
        let (home, taken_sets) = if pack.makes_library {
            let name = unique_name_in_taken(&pack_name().unwrap_or_else(|| file_stem_set_name(source_name, &l.text(MessageId::BRUSH_LIBRARY_NEW_LIBRARY))), &taken_libraries);
            taken_libraries.insert(name.trim().to_lowercase());
            let own = tools.add_library(name);
            created.created_libraries.push(own);
            (own, &mut taken_inside)
        } else {
            (library, &mut taken_here)
        };
        let set_of = |index: Option<usize>| index.filter(|_| pack.sets.len() > 1);
        let empty_too = pack.sets.iter().enumerate().filter(|_| pack.makes_library).map(|(set, _)| set_of(Some(set)));
        for set in empty_too.chain(pack.brushes.iter().map(|brush| set_of(brush.set))) {
            let std::collections::btree_map::Entry::Vacant(place) = set_map.entry(((!shared).then_some(index), set)) else { continue };
            let set = set.and_then(|index| pack.sets.get(index)).unwrap_or(&file_set);
            created.created_sets.push(*place.insert(allocate_own_set(tools, set, home, taken_sets)?));
        }
        for brush in &pack.brushes {
            let dest_set = set_map[&((!shared).then_some(index), set_of(brush.set))];
            let mut meta = brush.meta.clone();
            meta.original_name.get_or_insert_with(|| brush.name.clone());
            if meta.pack.is_none() { meta.pack.clone_from(&pack.name); }
            if meta.maker.is_none() { meta.maker = brush.recipe.read("").and_then(|recipe| Some(recipe.info.get("author")?.as_str()?.to_owned())); }
            (meta.source_file, meta.source_uid) = (Some(source_name.clone()), brush.recipe.id());
            let taken = taken_by_set.entry(dest_set).or_default();
            let name = unique_name_in_taken(&brush.name, taken);
            taken.insert(name.trim().to_lowercase());
            let id = tools.alloc_brush_id()?;
            tools.brushes.insert(id, brush.own(name, PortableId::random(), meta, l)?);
            tools.members.entry(dest_set).or_default().push(id);
            created.created_brushes.push(id);
        }
    }
    if created.created_brushes.is_empty() { return Err("Choose at least one brush to import".into()); }
    Ok(created)
}

struct RestoredPlaces { set_order: Vec<SetKey>, set_libraries: BTreeMap<SetKey, PortableId>, members: BTreeMap<SetKey, Vec<u32>>, pins: Vec<u32>, kept: Vec<u32> }

impl RestoredPlaces {
    fn of(
        now: &ToolMemory, pack: &BrushPack, library: &PackedLibrary,
        (sets, brushes): (&BTreeMap<PortableSetRef, SetKey>, &BTreeMap<PortableBrushRef, u32>), replace: bool,
    ) -> Self {
        let resolved = ResolvedLibrary::of(now);
        let mut members: BTreeMap<SetKey, Vec<u32>> = library.members.keys().filter_map(|set| Some((*sets.get(set)?, Vec::new()))).collect();
        let mut known = BTreeSet::new();
        let listed = library.set_order.iter().chain(library.members.keys()).flat_map(|set| library.members.get(set).into_iter().flatten().map(move |&brush| (*set, brush)));
        let packed = pack.brushes.iter().filter_map(|brush| Some((PortableSetRef::Own(pack.sets.get(brush.set?)?.id), PortableBrushRef::Own(brush.recipe.id()?))));
        for (set, brush) in listed.chain(packed) {
            if let (Some(&set), Some(&id)) = (sets.get(&set), brushes.get(&brush)) && known.insert(id) { members.entry(set).or_default().push(id); }
        }
        let own: BTreeSet<u32> = brushes.values().copied().filter(|&id| id >= OWN_BRUSH_FIRST).collect();
        known.extend(&own);
        let mut pins: Vec<u32> = library.pins.iter().filter_map(|brush| brushes.get(brush).copied()).collect();
        let mut set_libraries = BTreeMap::new();
        if !replace {
            let stays = |set, id: &u32| !known.contains(id) && resolved.set_of(*id) == Some(set);
            for (&set, list) in &mut members { list.extend(resolved.brushes_of(set).iter().filter(|id| stays(set, id))); }
            for (&set, list) in &now.members { members.entry(set).or_insert_with(|| list.iter().copied().filter(|id| stays(set, id)).collect()); }
            let pinned: BTreeSet<u32> = pins.iter().copied().collect();
            pins.extend(now.pins.iter().filter(|id| !pinned.contains(id) && !own.contains(id)));
            set_libraries.clone_from(&now.set_libraries);
        }
        if !library.libraries.is_empty() {
            for set in pack.sets.iter().map(|set| PortableSetRef::Own(set.id)).chain(library.set_order.iter().copied()) {
                let Some(&key) = sets.get(&set) else { continue };
                match library.set_libraries.get(&set).filter(|&id| library.libraries.contains_key(id)) {
                    Some(&id) => { set_libraries.insert(key, id); }
                    None => { set_libraries.remove(&key); }
                }
            }
        }
        let rest = if replace { default_set_order(&ToolMemory::default()) } else { resolved.all_sets().to_vec() };
        let mut seen = BTreeSet::new();
        let set_order = if !library.set_order.is_empty() {
            library.set_order.iter().filter_map(|set| sets.get(set).copied()).chain(rest).chain(sets.values().copied()).filter(|&set| seen.insert(set)).collect()
        } else if replace { Vec::new() } else { now.set_order.clone() };
        let kept = now.brushes.keys().copied().filter(|id| replace && !own.contains(id)).collect();
        Self { set_order, set_libraries, members, pins, kept }
    }
}

pub(crate) struct RestoreBackupResult { pub changed: bool, pub touched_pins: Vec<u32> }

pub(crate) fn restore_backup_conflicts(tools: &ToolMemory, pack: &BrushPack, mode: RestoreBackupMode, held: &[u32], l: &Localizer) -> bool {
    if held.is_empty() { return false; }
    if mode == RestoreBackupMode::Replace { return true; }
    let Some(library) = pack.library.as_ref() else { return false; };
    let Ok(uid_index) = check_packs(tools, [pack], l) else { return false; };
    let resolve = |r: &PortableBrushRef| match *r {
        PortableBrushRef::Builtin(p) => Some(p as u32),
        PortableBrushRef::Own(uid) => uid_index.resolve_brush(uid, PortableIdentityMode::UniqueMatch).ok().flatten(),
    };
    if pack.brushes.iter().filter_map(|b| b.recipe.id()).any(|uid| resolve(&PortableBrushRef::Own(uid)).is_some_and(|id| held.contains(&id))) { return true; }
    if library.brushes.iter().filter(|(_, k)| **k != LibraryBrush::default()).any(|(r, _)| resolve(r).is_some_and(|id| held.contains(&id))) { return true; }
    let mut sets: BTreeMap<_, _> = ToolGroup::ALL.into_iter().map(|g| (PortableSetRef::Builtin(g), SetKey::Builtin(g))).collect();
    for s in &pack.sets { if let Ok(Some(id)) = uid_index.resolve_set(s.id, PortableIdentityMode::UniqueMatch) { sets.insert(PortableSetRef::Own(s.id), SetKey::Own(id)); } }
    let resolved = ResolvedLibrary::of(tools);
    library.members.iter().any(|(set, list)| list.iter().any(|r| resolve(r).is_some_and(|id| held.contains(&id) && sets.get(set).copied() != resolved.set_of(id))))
}

pub(crate) fn apply_restore_backup(tools: &mut ToolMemory, pack: &BrushPack, mode: RestoreBackupMode, l: &Localizer) -> Result<RestoreBackupResult, String> {
    let library = pack.library.as_ref().ok_or("Choose a brush backup file to restore")?;
    let uid_index = check_packs(tools, [pack], l)?;
    let before = tools.clone();
    let replace = mode == RestoreBackupMode::Replace;
    let mut sets: BTreeMap<_, _> = ToolGroup::ALL.into_iter().map(|group| (PortableSetRef::Builtin(group), SetKey::Builtin(group))).collect();
    for set in &pack.sets {
        let id = match uid_index.resolve_set(set.id, PortableIdentityMode::UniqueMatch)? { Some(id) => id, None => tools.alloc_set_id()? };
        sets.insert(PortableSetRef::Own(set.id), SetKey::Own(id));
    }
    let mut brushes: BTreeMap<_, _> = DefaultBrushPreset::ALL.into_iter().map(|preset| (PortableBrushRef::Builtin(preset), preset as u32)).collect();
    for brush in &pack.brushes {
        let uid = brush.recipe.id().ok_or("A brush has no ID")?;
        let id = match uid_index.resolve_brush(uid, PortableIdentityMode::UniqueMatch)? { Some(id) => id, None => tools.alloc_brush_id()? };
        brushes.insert(PortableBrushRef::Own(uid), id);
    }
    let places = RestoredPlaces::of(&before, pack, library, (&sets, &brushes), replace);

    for set in &pack.sets {
        let reference = PortableSetRef::Own(set.id);
        let (tool, show_under, Some(&SetKey::Own(id))) = (library_tool(set.tool), library.show_under.get(&reference).copied(), sets.get(&reference)) else { continue };
        if let Some(own) = tools.sets.get_mut(&id) {
            if own.tool != tool || own.show_under != show_under || own.name != set.name || own.origin != set.origin {
                (own.tool, own.show_under, own.name, own.origin, own.generation) = (tool, show_under, set.name.clone(), set.origin, own.generation.wrapping_add(1));
            }
        } else {
            tools.sets.insert(id, OwnSet { id, tool, show_under, name: set.name.clone(), origin: set.origin, uid: Some(set.id), generation: 1 });
        }
    }
    for brush in &pack.brushes {
        let uid = brush.recipe.id().ok_or("A brush has no ID")?;
        let id = brushes[&PortableBrushRef::Own(uid)];
        let updated = brush.own(brush.name.clone(), uid, brush.meta.clone(), l)?;
        let kept = tools.brushes.get(&id).map(|own| (own.generation, OwnBrush { generation: updated.generation, ..own.clone() }));
        if !kept.as_ref().is_some_and(|(_, own)| crate::brush_library::same_own_brush(id, own, &updated)) {
            let generation = kept.map_or(updated.generation, |(generation, _)| generation.wrapping_add(1));
            tools.brushes.insert(id, OwnBrush { generation, ..updated });
        }
    }
    if replace {
        for id in tools.sets.keys().copied().filter(|&id| !sets.values().any(|&set| set == SetKey::Own(id))).collect::<Vec<_>>() {
            if let Some(removed) = tools.sets.remove(&id) { tools.record_set_tombstone(id, removed.uid); }
        }
        for &id in brushes.values() { tools.clear_brush_overrides(id); tools.panel.remove(&id); }
        tools.libraries.clear(); tools.library_order.clear(); tools.main_library_name = None;
    }
    for (target, known) in library.brushes.iter().filter(|(_, known)| **known != LibraryBrush::default()) {
        let Some(&id) = brushes.get(target) else { continue };
        tools.set_changes(id, known.changes.clone());
        set_or_remove(&mut tools.panel, id, known.panel.clone());
        set_or_remove(&mut tools.eraser_values, id, Some(known.eraser_values.clone()).filter(|values| !values.is_empty()));
    }
    restore_library_names(tools, library, l);
    (tools.members, tools.pins, tools.set_libraries) = (places.members, places.pins, places.set_libraries);
    tools.write_set_order(places.set_order);
    tools.drop_unreadable();
    (tools.folded_libraries, tools.shown_library) = (before.folded_libraries.clone(), before.shown_library);
    if !places.kept.is_empty() {
        let mut taken = names_in(&ResolvedLibrary::of(tools), tools, LibraryKey::Main, l);
        let set = PackedSet { name: l.text(MessageId::BRUSH_LIBRARY_KEPT_SET).to_string(), ..PackedSet::blank() };
        let kept = allocate_own_set(tools, &set, LibraryKey::Main, &mut taken)?;
        tools.members.insert(kept, places.kept);
    }
    let restored = ResolvedLibrary::of(tools);
    let from_backup: BTreeSet<SetKey> = sets.into_values().collect();
    for &library in &restored.libraries { tools.number_taken_names(&restored, library, &from_backup, l); }
    deduplicate_brush_names(tools, &restored, l);
    tools.reconcile_remembered();
    tools.refresh_all_compiled_curves();
    let changed = *tools != before;
    let touched_pins = before.pins.into_iter().chain(tools.pins.iter().copied()).collect::<BTreeSet<_>>().into_iter().collect();
    Ok(RestoreBackupResult { changed, touched_pins })
}

pub(crate) fn set_or_remove<K: Ord, V>(map: &mut BTreeMap<K, V>, key: K, val: Option<V>) {
    if let Some(v) = val { map.insert(key, v); } else { map.remove(&key); }
}

fn restore_library_names(tools: &mut ToolMemory, backup: &PackedLibrary, l: &Localizer) {
    let there: Vec<LibraryKey> = tools.ordered_libraries();
    let arriving: BTreeSet<LibraryKey> = backup.libraries.keys().map(|&id| LibraryKey::Own(id)).chain(backup.main_library_name.iter().map(|_| LibraryKey::Main)).collect();
    let resolved = ResolvedLibrary::of(tools);
    let mut taken: HashSet<String> = there.iter().filter(|library| !arriving.contains(library)).map(|&library| resolved.library_label(tools, library, l).trim().to_lowercase()).collect();
    let mut free = |name: &String| {
        let name = unique_name_in_taken(name, &taken);
        taken.insert(name.trim().to_lowercase());
        name
    };
    if let Some(name) = backup.main_library_name.as_ref().filter(|name| valid_library_name(name)) { tools.main_library_name = Some(free(name)); }
    for (&id, own) in backup.libraries.iter().filter(|(_, own)| valid_library_name(&own.name)) { tools.libraries.insert(id, OwnLibrary { name: free(&own.name) }); }
    if !backup.libraries.is_empty() { tools.library_order = backup.library_order.iter().copied().chain(there).collect(); }
}

fn deduplicate_brush_names(tools: &mut ToolMemory, resolved: &ResolvedLibrary, l: &Localizer) {
    for list in resolved.set_brushes.values() {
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
