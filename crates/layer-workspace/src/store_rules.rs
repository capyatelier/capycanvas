use crate::protocol::{PreparedWrite, unpack};
use crate::stored_workspace::StoredHistory;
use crate::*;

type Result<T> = std::result::Result<T, StoreError>;

pub(crate) fn read_import_bytes(payload: ImportPayload) -> Result<Vec<u8>> {
    let bytes = match payload {
        #[cfg(not(target_arch = "wasm32"))]
        ImportPayload::Path(path) => {
            use std::io::Read;
            let mut buf = Vec::new();
            let file = std::fs::File::open(&path).map_err(|e| StoreError::new(ErrorKind::Unavailable, e.to_string()))?;
            file.take(MAX_PACKAGE_BYTES as u64 + 1).read_to_end(&mut buf).map_err(|e| StoreError::new(ErrorKind::Unavailable, e.to_string()))?;
            buf
        }
        ImportPayload::Handle(source) => source.read_bounded(MAX_PACKAGE_BYTES)?,
        _ => return Err(StoreError::invalid("Missing package payload.")),
    };
    if bytes.len() > MAX_PACKAGE_BYTES { return Err(StoreError::invalid("The package exceeds the supported size.")); }
    Ok(bytes)
}

pub(crate) fn advance(value: u64) -> Result<u64> {
    value
        .checked_add(1)
        .ok_or_else(|| StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::WorkspaceGenerationExhausted))
}
pub(crate) fn parse_counter(text: &str) -> Result<u64> {
    text.parse()
        .map_err(|_| StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::InvalidWorkspaceGeneration))
}
pub(crate) fn not_found() -> StoreError {
    StoreError::known(ErrorKind::NotFound, WorkspaceRefusal::ThisWorkspaceItemIsNoLongerAvailable)
}
pub(crate) fn missing_resource() -> StoreError {
    StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::AReferencedWorkspaceResourceIsMissing)
}
pub(crate) fn recovered_elsewhere() -> StoreError {
    StoreError::known(ErrorKind::Conflict, WorkspaceRefusal::TheseInterruptedChangesWereAlreadyRecoveredIntoAnIndependentItem)
}
pub(crate) fn already_saved() -> StoreError {
    StoreError::known(ErrorKind::Conflict, WorkspaceRefusal::TheInterruptedChangesAlreadyFinishedSaving)
}
pub(crate) fn newer_schema() -> StoreError {
    StoreError::known(ErrorKind::UnsupportedSchema, WorkspaceRefusal::ANewerVersionOfCapyCanvasUpdatedWorkspaceStorage)
}
pub(crate) fn owned_elsewhere() -> StoreError {
    StoreError::known(ErrorKind::OwnedElsewhere, WorkspaceRefusal::ThisWorkspaceIsOpenInAnotherWindow)
}
pub(crate) fn claim_fence(
    claim: Option<&Claim>,
    owner: &Owner,
    fence: u64,
    now: u64,
) -> Result<u64> {
    match claim.filter(|c| c.expires_at_ms > now) {
        Some(c) if &c.owner != owner => Err(owned_elsewhere()),
        Some(_) => Ok(fence),
        None => advance(fence),
    }
}
pub(crate) fn check_claim(
    claim: Option<&Claim>,
    owner: &Owner,
    fence: u64,
    now: u64,
) -> Result<()> {
    if claim.is_none_or(|c| &c.owner != owner || c.fence != fence || c.expires_at_ms <= now) {
        return Err(StoreError::conflict());
    }
    Ok(())
}
pub(crate) fn update_preference(
    current: Option<&Vec<String>>,
    expected: Option<Vec<String>>,
    ids: &[String],
    mut is_workspace: impl FnMut(&str) -> Result<bool>,
) -> Result<bool> {
    validate_switcher_ids(ids)?;
    if current.is_some_and(|current| current == ids) {
        return Ok(false);
    }
    if current != expected.as_ref() {
        return Err(StoreError::known(ErrorKind::Conflict, WorkspaceRefusal::WorkspacePreferencesChangedInAnotherWindow));
    }
    for id in ids {
        if !is_workspace(id)? {
            return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::ThisWorkspaceIsNoLongerAvailable));
        }
    }
    Ok(true)
}
pub(crate) const OP_RESULT_MAX_AGE_MS: u64 = 7 * 24 * 60 * 60 * 1000;
pub(crate) const OP_RESULT_MAX_COUNT: usize = 4096;

pub(crate) const LEAF_BRUSH_SECTIONS: &[&str] = &["overrides", "eraser_values", "colors", "curves", "tips", "second_tips", "textures", "brush_types", "panel"];
const STRUCTURAL_COLLECTION_KEYS: &[&str] = &[
    "brushes", "sets", "layouts", "members", "hidden_sets", "hidden_brushes",
    "pins", "deleted", "deletion_epochs", "deleted_brush_uids", "deleted_set_uids",
    "libraries", "library_order", "set_libraries", "main_library_name",
];
const STRUCTURAL_COUNTER_KEYS: &[&str] = &["next_brush", "next_set", "next_deletion"];

fn escape_pointer(segment: &str) -> String { segment.replace('~', "~0").replace('/', "~1") }

fn is_tagged_brush_value(path: &str) -> bool {
    let mut parts = path.split('/').skip(1);
    parts.next() == Some("tools") && matches!(parts.next(), Some("tips" | "second_tips" | "textures"))
        && parts.next().is_some() && parts.next().is_none()
}

fn is_nested_leaf_tools_map(path: &str) -> bool {
    let mut parts = path.split('/').skip(1);
    parts.next() == Some("tools") && matches!(parts.next(), Some("overrides" | "eraser_values" | "colors" | "curves"))
        && parts.next().is_some() && parts.next().is_none()
}

pub(crate) fn is_brush_generation_path(path: &str) -> bool {
    let mut parts = path.split('/').skip(1);
    parts.next() == Some("tools") && parts.next() == Some("brushes")
        && parts.next().and_then(|s| s.parse::<u32>().ok()).is_some()
        && parts.next() == Some("generation") && parts.next().is_none()
}

fn is_leaf_sparse_tools_map(path: &str) -> bool {
    path.strip_prefix("/tools/").is_some_and(|k| LEAF_BRUSH_SECTIONS.contains(&k) || k == "remembered_sets")
}

fn is_sparse_tools_map(path: &str) -> bool {
    is_nested_leaf_tools_map(path) || is_leaf_sparse_tools_map(path)
        || matches!(path, "/tools/brushes" | "/tools/sets" | "/tools/layouts" | "/tools/members")
}

pub(crate) fn is_structural_editing_path(path: &str) -> bool {
    path.is_empty() || path == "/tools"
        || path.strip_prefix("/tools/").is_some_and(|rest| {
            let key = rest.split('/').next().unwrap_or("");
            STRUCTURAL_COLLECTION_KEYS.contains(&key) || STRUCTURAL_COUNTER_KEYS.contains(&key)
        })
}

fn has_structural_tools_data(value: &serde_json::Value) -> bool {
    let Some(tools) = value.get("tools").and_then(serde_json::Value::as_object) else { return false };
    STRUCTURAL_COLLECTION_KEYS.iter().any(|k| match tools.get(*k) {
        Some(serde_json::Value::Object(m)) => !m.is_empty(),
        Some(serde_json::Value::Array(l)) => !l.is_empty(),
        Some(serde_json::Value::Null) | None => false,
        Some(_) => true,
    }) || tools.get("next_brush").is_some_and(|v| !v.is_null() && v.as_u64() != Some(u64::from(layer_ui::OWN_BRUSH_FIRST)))
        || tools.get("next_set").is_some_and(|v| !v.is_null() && v.as_u64() != Some(u64::from(layer_ui::OWN_SET_FIRST)))
        || tools.get("next_deletion").is_some_and(|v| !v.is_null() && v.as_u64() != Some(0))
}

pub(crate) fn structural_write_refused() -> StoreError {
    StoreError::refusal(ErrorKind::InvalidData, "Brush sets can only be changed by an operation.")
}

pub(crate) fn tombstoned_brush_refused() -> StoreError {
    StoreError::known(ErrorKind::Conflict, WorkspaceRefusal::BrushesChangedInAnotherWindow)
}

pub(crate) fn read_tools_response(json: Option<&str>, language: layer_ui::UiLanguage) -> StoreResponse {
    let generation = editing_generation(json);
    let loc = layer_ui::Localizer::shared(language);
    let state = json.map(|raw| layer_ui::EditingState::restore(raw, &loc))
        .unwrap_or_else(|| layer_ui::EditingState::new_localized(&loc));
    StoreResponse::Tools { tools: Box::new(state.tools), tool_slots: state.tool_slots, generation }
}

pub(crate) fn changed_editing_paths(previous: &serde_json::Value, incoming: &serde_json::Value) -> Vec<String> {
    fn collect(previous: Option<&serde_json::Value>, incoming: Option<&serde_json::Value>, path: String, paths: &mut Vec<String>) {
        if previous == incoming { return; }
        match (previous, incoming) {
            (Some(serde_json::Value::Object(previous)), Some(serde_json::Value::Object(incoming))) if !is_tagged_brush_value(&path) => {
                for key in previous.keys().chain(incoming.keys().filter(|key| !previous.contains_key(*key))) {
                    collect(previous.get(key), incoming.get(key), format!("{path}/{}", escape_pointer(key)), paths);
                }
            }
            (None, Some(serde_json::Value::Object(map))) | (Some(serde_json::Value::Object(map)), None) if is_sparse_tools_map(&path) => {
                for (key, value) in map {
                    let (p, i) = if previous.is_none() { (None, Some(value)) } else { (Some(value), None) };
                    collect(p, i, format!("{path}/{}", escape_pointer(key)), paths);
                }
            }
            _ => paths.push(path),
        }
    }
    let mut paths = Vec::new();
    collect(Some(previous), Some(incoming), String::new(), &mut paths);
    paths
}
pub(crate) const EDITING_GENERATION_KEY: &str = "editing_generation";

pub(crate) fn editing_generation(current: Option<&str>) -> u64 {
    current
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
        .and_then(|value| value.get(EDITING_GENERATION_KEY)?.as_u64())
        .unwrap_or(0)
}

fn own_brush_ids(value: &serde_json::Value, ptr: &str) -> std::collections::BTreeSet<u32> {
    value.pointer(ptr).and_then(serde_json::Value::as_object)
        .map(|m| m.keys().filter_map(|k| k.parse::<u32>().ok()).filter(|&id| id >= layer_ui::OWN_BRUSH_FIRST).collect())
        .unwrap_or_default()
}

fn parse_leaf_brush_target(path: &str) -> Option<(u32, &'static str, Option<&str>)> {
    let mut parts = path.split('/').skip(1);
    if parts.next()? != "tools" { return None; }
    let raw = parts.next()?;
    let &section = LEAF_BRUSH_SECTIONS.iter().find(|&&s| s == raw)?;
    Some((parts.next()?.parse::<u32>().ok()?, section, parts.next()))
}

fn leaf_edit_bumps_generation(base: &serde_json::Value, incoming: &serde_json::Value, path: &str, section: &str, key: Option<&str>) -> bool {
    if base.pointer(path) == incoming.pointer(path) { return false; }
    if section == "eraser_values" { return false; }
    if section != "overrides" { return true; }
    if let Some(setting) = key { return !layer_ui::is_working_setting(setting); }
    let (bp, ip) = (base.pointer(path), incoming.pointer(path));
    bp.and_then(serde_json::Value::as_object).into_iter().flat_map(|o| o.keys())
        .chain(ip.and_then(serde_json::Value::as_object).into_iter().flat_map(|o| o.keys()))
        .any(|k| !layer_ui::is_working_setting(k) && bp.and_then(|v| v.get(k)) != ip.and_then(|v| v.get(k)))
}

fn validate_touched_editing_dependents(merged: &serde_json::Value, expanded: &[String]) -> Result<()> {
    if !expanded.iter().any(|p| p == "/preset" || p == "/eraser_active" || p == "/tool_slots" || p.starts_with("/tool_slots/") || p.starts_with("/tools/")) {
        return Ok(());
    }
    let tools: layer_ui::ToolMemory = match merged.get("tools") {
        Some(v) => serde_json::from_value(v.clone()).map_err(|_| StoreError::invalid("Invalid tools state."))?,
        None => layer_ui::ToolMemory::default(),
    };
    let resolved = layer_ui::ResolvedLibrary::of(&tools);
    for path in expanded {
        if path == "/preset" {
            let preset = merged.get("preset").and_then(serde_json::Value::as_u64).and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| StoreError::invalid("Invalid active brush."))?;
            if !tools.exists(preset) { return Err(tombstoned_brush_refused()); }
        } else if path == "/eraser_active" {
            if let Some(val) = merged.get("eraser_active") && !val.is_null() {
                let id = val.as_u64().and_then(|v| u32::try_from(v).ok())
                    .ok_or_else(|| StoreError::invalid("Invalid active eraser."))?;
                if !tools.can_erase(id) { return Err(tombstoned_brush_refused()); }
            }
        } else if path == "/tool_slots" || path == "/tool_slots/choices" {
            if let Some(v) = merged.get("tool_slots") {
                let slots: layer_ui::ToolSlotMemory = serde_json::from_value(v.clone()).map_err(|_| StoreError::invalid("Invalid tool slot memory."))?;
                if slots.choices.iter().any(|(&slot, &var)| slot.member_in_library(var, &tools, &resolved).is_none()) {
                    return Err(tombstoned_brush_refused());
                }
            }
        } else if let Some(slot_key) = path.strip_prefix("/tool_slots/choices/").and_then(|rest| rest.split('/').next()) {
            let slot: layer_ui::ToolSlotId = serde_json::from_value(slot_key.into()).map_err(|_| StoreError::invalid("Invalid tool slot."))?;
            if let Some(val) = merged.pointer(&format!("/tool_slots/choices/{slot_key}")) {
                let variant: layer_ui::ToolVariant = serde_json::from_value(val.clone()).map_err(|_| StoreError::invalid("Invalid tool variant."))?;
                if slot.member_in_library(variant, &tools, &resolved).is_none() { return Err(tombstoned_brush_refused()); }
            }
        } else if let Some((id, section, _)) = parse_leaf_brush_target(path) {
            if merged.pointer(path).is_some() {
                if !tools.exists(id) { return Err(tombstoned_brush_refused()); }
                if section == "eraser_values" {
                    tools.validate_eraser_values(id).map_err(StoreError::invalid)?;
                } else {
                    tools.brush(id).map_err(StoreError::invalid)?;
                }
            }
        } else if (path.starts_with("/tools/tools/") || path.starts_with("/tools/groups/")
            || path.starts_with("/tools/remembered_sets/") || matches!(path.as_str(), "/tools/drawing" | "/tools/sculpt" | "/tools/eraser" | "/tools/recent" | "/tools/eraser_recent"))
            && let Some(val) = merged.pointer(path)
            && !tools.accepts_remembered_path(&resolved, path, val)
        {
            return Err(tombstoned_brush_refused());
        }
    }
    Ok(())
}

pub(crate) fn merge_editing(current: Option<&str>, batch: &CommitBatch) -> Result<Option<(String, u64)>> {
    let Some(incoming) = &batch.editing_json else { return Ok(None); };
    let next_gen = advance(editing_generation(current))?;
    let incoming_value: serde_json::Value = serde_json::from_str(incoming)?;
    let existing = current.and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok()).filter(serde_json::Value::is_object);
    let mut merged = if let Some(fields) = &batch.editing_fields {
        if fields.iter().any(|p| is_structural_editing_path(p)) { return Err(structural_write_refused()); }
        let mut base = match existing {
            Some(base) => base,
            None => serde_json::to_value(layer_ui::EditingState::default())?,
        };
        let mut expanded = Vec::with_capacity(fields.len());
        for path in fields {
            if is_leaf_sparse_tools_map(path)
                && let Some(serde_json::Value::Object(obj)) = incoming_value.pointer(path).or_else(|| base.pointer(path))
            {
                expanded.extend(obj.keys().map(|key| format!("{path}/{}", escape_pointer(key))));
            } else {
                expanded.push(path.clone());
            }
        }
        let touched = expanded.iter().filter_map(|path| Some(parse_leaf_brush_target(path)?.0));
        if let Some(tools) = base.get_mut("tools") { layer_ui::brush_recipes::adopt_recipes(tools, touched); }
        let (live, tombstoned) = (own_brush_ids(&base, "/tools/brushes"), own_brush_ids(&base, "/tools/deleted"));
        let mut bumped_brushes = std::collections::BTreeSet::new();
        for path in &expanded {
            if is_structural_editing_path(path) { return Err(structural_write_refused()); }
            if let Some((id, section, key)) = parse_leaf_brush_target(path) {
                if tombstoned.contains(&id) || (id >= layer_ui::OWN_BRUSH_FIRST && !live.contains(&id) && incoming_value.pointer(path).is_some()) {
                    return Err(tombstoned_brush_refused());
                }
                if id >= layer_ui::OWN_BRUSH_FIRST && live.contains(&id) && leaf_edit_bumps_generation(&base, &incoming_value, path, section, key) {
                    bumped_brushes.insert(id);
                }
            }
        }
        let mut merged = overlay_editing(base, &incoming_value, &expanded)?;
        for id in bumped_brushes {
            if let Some(own) = merged.pointer_mut(&format!("/tools/brushes/{id}")).and_then(serde_json::Value::as_object_mut) {
                let brush_gen = own.get("generation").and_then(serde_json::Value::as_u64).unwrap_or(0);
                own.insert("generation".into(), serde_json::json!(brush_gen.wrapping_add(1)));
            }
        }
        validate_touched_editing_dependents(&merged, &expanded)?;
        merged
    } else {
        if current.is_some() || has_structural_tools_data(&incoming_value) { return Err(structural_write_refused()); }
        incoming_value
    };
    if let Some(object) = merged.as_object_mut() {
        object.insert(EDITING_GENERATION_KEY.into(), serde_json::json!(next_gen));
    }
    Ok(Some((serde_json::to_string(&merged)?, next_gen)))
}

pub(crate) fn overlay_editing(mut merged: serde_json::Value, incoming_value: &serde_json::Value, fields: &[String]) -> Result<serde_json::Value> {
    for path in fields {
        if path.is_empty() || !path.starts_with('/') || path.split('~').skip(1).any(|part| !part.starts_with('0') && !part.starts_with('1')) {
            return Err(StoreError::invalid("Invalid editing-state path."));
        }
        let (parent_path, key) = path.rsplit_once('/').unwrap();
        let key = key.replace("~1", "/").replace("~0", "~");
        if let Some(value) = incoming_value.pointer(path) {
            let mut parent = &mut merged;
            for token in parent_path.split('/').skip(1) {
                if !parent.is_object() { *parent = serde_json::json!({}); }
                parent = &mut parent[token.replace("~1", "/").replace("~0", "~")];
            }
            if !parent.is_object() { *parent = serde_json::json!({}); }
            parent[key] = value.clone();
        } else if let Some(parent) = merged.pointer_mut(parent_path).and_then(serde_json::Value::as_object_mut) {
            parent.remove(&key);
            if parent.is_empty()
                && is_nested_leaf_tools_map(parent_path)
                && let Some((grand_path, parent_key)) = parent_path.rsplit_once('/')
                && let Some(grand) = merged.pointer_mut(grand_path).and_then(serde_json::Value::as_object_mut)
            {
                let parent_key = parent_key.replace("~1", "/").replace("~0", "~");
                grand.remove(&parent_key);
            }
        }
    }
    Ok(merged)
}

pub(crate) fn op_payload_hash(owner: &Owner, op: &StructuralOp) -> Result<String> {
    Ok(content_id(&serde_json::to_vec(&(owner, op))?))
}

fn raw_editing_object(current: Option<&str>, loc: &layer_ui::Localizer) -> Result<(serde_json::Value, layer_ui::EditingState)> {
    let raw_obj = current
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
        .filter(serde_json::Value::is_object);
    let restored = current
        .map(|text| layer_ui::EditingState::restore(text, loc))
        .unwrap_or_else(|| layer_ui::EditingState::new_localized(loc));
    let base = match raw_obj {
        Some(obj) => obj,
        None => serde_json::to_value(&restored)?,
    };
    Ok((base, restored))
}

fn publish_editing_patch(
    raw_json: serde_json::Value,
    before: &layer_ui::EditingState,
    after: &layer_ui::EditingState,
    current_gen: u64,
) -> Result<(Option<String>, u64)> {
    let paths = changed_editing_paths(&serde_json::to_value(before)?, &serde_json::to_value(after)?);
    if paths.is_empty() {
        return Ok((None, current_gen));
    }
    let next_gen = advance(current_gen)?;
    let mut patched = overlay_editing(raw_json, &serde_json::to_value(after)?, &paths)?;
    if let Some(obj) = patched.as_object_mut() {
        obj.insert(EDITING_GENERATION_KEY.into(), serde_json::json!(next_gen));
    }
    Ok((Some(serde_json::to_string(&patched)?), next_gen))
}

pub(crate) fn apply_structural_editing_op(
    current: Option<&str>,
    op: &StructuralOp,
) -> Result<(Option<String>, u64, StructuralOpResult)> {
    let current_gen = editing_generation(current);
    match op {
        StructuralOp::Brush { op, language } => {
            let loc = layer_ui::Localizer::shared(*language);
            let (raw_json, before) = raw_editing_object(current, &loc)?;
            let mut after = before.clone();
            let receipt = op.apply_editing(&mut after, &loc).map_err(|e| StoreError::refusal(ErrorKind::InvalidData, e))?;
            after.tools.validate().map_err(StoreError::workspace)?;
            let (editing, next_gen) = publish_editing_patch(raw_json, &before, &after, current_gen)?;
            Ok((
                editing,
                next_gen,
                StructuralOpResult::Brush {
                    receipt: Box::new(receipt),
                    editing_generation: next_gen,
                },
            ))
        }
    }
}

pub(crate) struct ExportedPackageWrite {
    pub editing: Option<String>,
    pub editing_generation: u64,
    pub name: String,
    pub kind: PackageKind,
    pub bytes: Vec<u8>,
}

pub(crate) fn apply_export_package(
    current: Option<&str>,
    mut entity: Entity,
    platform: layer_ui::Platform,
    language: layer_ui::UiLanguage,
) -> Result<ExportedPackageWrite> {
    entity.detach(platform);
    let loc = layer_ui::Localizer::shared(language);
    let current_gen = editing_generation(current);
    let (raw_json, before) = raw_editing_object(current, &loc)?;
    let mut after = before.clone();
    let (bytes, allocated) = package::export_package_with_tools(&entity, &loc, Some(&mut after.tools))?;
    let name = workspace_display_name(&entity.id, &entity.metadata, &loc);
    let kind = match entity.metadata.kind {
        ItemKind::Workspace => PackageKind::WorkspaceBackup,
        ItemKind::Toolbar => PackageKind::Toolbar,
    };
    let (editing, editing_generation) = if allocated {
        publish_editing_patch(raw_json, &before, &after, current_gen)?
    } else {
        (None, current_gen)
    };
    Ok(ExportedPackageWrite { editing, editing_generation, name, kind, bytes })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_import_batch(
    editing_raw: Option<&str>,
    bytes: &[u8],
    operation_id: String,
    owner: &Owner,
    expected: PackageKind,
    now: u64,
    language: layer_ui::UiLanguage,
    bind_window: bool,
) -> Result<(CommitBatch, String, Vec<String>)> {
    if bytes.len() > MAX_PACKAGE_BYTES {
        return Err(StoreError::invalid("The package exceeds the supported size."));
    }
    let loc = layer_ui::Localizer::shared(language);
    let tools = editing_raw.map(|raw| layer_ui::EditingState::restore(raw, &loc).tools);
    let (entity, notes) = package::import_package_with_tools_localized(
        bytes,
        expected,
        now,
        tools.as_ref(),
        package::PortableIdentityMode::UniqueMatch,
        &loc,
    )?;
    let id = entity.id.clone();
    let mut batch = CommitBatch::prepare(
        owner.clone(),
        vec![Mutation::Create { entity, claim: bind_window, name_policy: NamePolicy::Unique }],
    )?;
    batch.operation_id = operation_id;
    if bind_window {
        batch.bindings.push(("last_workspace".into(), Some(id.clone())));
        batch.bindings.push((format!("window:{}", owner.id), Some(id.clone())));
        batch.pin_workspaces.push(id.clone());
    }
    Ok((batch, id, notes))
}

pub(crate) fn validate_payload(
    batch: &CommitBatch,
    mut lookup: impl FnMut(&str) -> Result<String>,
) -> Result<()> {
    if let Some(json) = &batch.editing_json { serde_json::from_str::<layer_ui::EditingState>(json)?.validate().map_err(StoreError::workspace)?; }
    for (id, json) in &batch.components {
        if content_id(json.as_bytes()) != *id {
            return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::InvalidWorkspaceComponent));
        }
    }
    let mut ids = std::collections::BTreeSet::new();
    for write in &batch.writes {
        if !ids.insert(&write.id) {
            return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::AnItemMayOnlyBeWrittenOnceInOneOperation));
        }
        if let Some(metadata) = &write.metadata {
            metadata.validate()?;
            if write.metadata_json.as_deref() != Some(&serde_json::to_string(metadata)?) {
                return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::InconsistentMetadataPayload));
            }
        }
        let mut component = |id: &str| match batch.components.get(id) {
            Some(json) => Ok(json.clone()),
            None => lookup(id),
        };
        if let Some(content) = &write.content_json {
            unpack(content, &mut component)?;
        }
        if let Some(layout) = &write.layout_json {
            StoredHistory::parse(layout)?.validate(&mut component)?;
        }
    }
    Ok(())
}
pub(crate) fn check_update(
    stored: &Metadata,
    generations: Generations,
    write: &PreparedWrite,
) -> Result<()> {
    if write.delete {
        if write.expected != generations {
            return Err(StoreError::conflict());
        }
        if stored.builtin {
            return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::IncludedWorkspacesCannotBeDeleted));
        }
        return Ok(());
    }
    if (write.metadata.is_some() && write.expected.metadata != generations.metadata)
        || ((write.content_json.is_some() || write.layout_json.is_some()) && write.expected.layout != generations.layout)
        || (write.working_json.is_some() && write.expected.working != generations.working)
    {
        return Err(StoreError::conflict());
    }
    if let Some(metadata) = &write.metadata {
        if metadata.kind != stored.kind || metadata.builtin != stored.builtin {
            return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::ItemTypeCannotChange));
        }
        if stored.builtin && metadata.name != stored.name {
            return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::IncludedWorkspacesCannotBeRenamed));
        }
    }
    if write.working_json.is_some() && stored.kind != ItemKind::Workspace {
        return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::ReusableItemsCannotStoreWorkingValues));
    }
    Ok(())
}
pub(crate) fn apply_name_policy(
    mut metadata: Metadata,
    policy: NamePolicy,
    mut exists: impl FnMut(&str) -> Result<bool>,
) -> Result<Metadata> {
    match policy {
        NamePolicy::Unique => metadata.name = available_name(&metadata.name, exists)?,
        NamePolicy::Exact => {
            if exists(&name_key(&metadata.name))? {
                return Err(StoreError::known(ErrorKind::NameCollision, WorkspaceRefusal::AnItemWithThisNameAlreadyExists));
            }
        }
    }
    Ok(metadata)
}
pub(crate) fn check_binding(
    workspace: bool,
    claim: Option<&Claim>,
    owner: &Owner,
    now: u64,
) -> Result<()> {
    if !workspace {
        return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::TheReplacementWorkspaceIsUnavailable));
    }
    let fence = claim.ok_or_else(StoreError::conflict)?.fence;
    check_claim(claim, owner, fence, now)
}

pub(crate) fn is_deterministic_refusal(kind: &ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::InvalidData
            | ErrorKind::Conflict
            | ErrorKind::NotFound
            | ErrorKind::NameCollision
            | ErrorKind::OwnedElsewhere
    )
}

pub(crate) fn metadata_has_painter_changes(stored: &Metadata, incoming: &Metadata) -> bool {
    let Metadata {
        kind,
        name,
        description,
        builtin,
        created_at_ms,
        modified_at_ms: _,
        last_used_ms: _,
    } = incoming;
    (kind, name, description, builtin, created_at_ms)
        != (&stored.kind, &stored.name, &stored.description, &stored.builtin, &stored.created_at_ms)
}

pub(crate) fn write_has_painter_work(
    write: &PreparedWrite,
    stored_metadata: Option<&Metadata>,
) -> bool {
    if write.delete || (write.create && model::is_default_item(&write.id)) {
        return false;
    }
    if write.create
        || write.content_json.is_some()
        || write.layout_json.is_some()
        || write.working_json.is_some()
    {
        return true;
    }
    match (&write.metadata, stored_metadata) {
        (Some(incoming), Some(stored)) => metadata_has_painter_changes(stored, incoming),
        _ => false,
    }
}

pub(crate) fn batch_has_non_structural_editing(batch: &CommitBatch) -> bool {
    batch.editing_json.is_some()
        && !batch
            .editing_fields
            .as_ref()
            .is_some_and(|fields| fields.iter().all(|path| is_structural_editing_path(path)))
}

pub(crate) fn batch_is_prunable_pending(
    batch: &CommitBatch,
    has_receipt: bool,
    mut stored_metadata: impl FnMut(&str) -> Option<Metadata>,
) -> bool {
    if has_receipt {
        return true;
    }
    if !batch.pin_workspaces.is_empty() || batch_has_non_structural_editing(batch) {
        return false;
    }
    batch.writes.iter().all(|write| {
        if write.delete || (write.create && model::is_default_item(&write.id)) {
            return true;
        }
        let stored = (!write.create && write.metadata.is_some())
            .then(|| stored_metadata(&write.id))
            .flatten();
        if !write.create && write.metadata.is_some() && stored.is_none() {
            return false;
        }
        !write_has_painter_work(write, stored.as_ref())
    })
}
