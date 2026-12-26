use crate::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OwnerSignal {
    Ask { id: String, owner: Owner, fence: u64, request: String },
    Keeping { id: String, owner: Owner, fence: u64, request: String },
    Released { id: String, owner: Owner, fence: u64 },
}

/// One asynchronous record protocol; native and browser implementations provide
/// transport without duplicating application decisions or workspace semantics.
#[allow(async_fn_in_trait)]
pub trait WorkspaceStore {
    /// Native transports retire a window's locks after accepted requests drain.
    /// Browser transports may leave cleanup to their expiring leases. This is
    /// teardown only, never a replacement for close() and its acknowledged save.
    fn retire_owner(&self, _owner: &Owner) {}
    fn watch_signals(&self, _owner: &Owner, _wake: std::sync::Arc<dyn Fn() + Send + Sync>) {}
    fn drain_signals(&self, _owner: &Owner) -> Vec<OwnerSignal> { Vec::new() }
    fn send_signal(&self, _from: &Owner, _signal: OwnerSignal) {}
    async fn holder_changed(&self, _workspace: String, _holder: Claim) -> Result<(), StoreError> { std::future::pending().await }
    async fn execute(&self, request: StoreRequest) -> Result<StoreResponse, StoreError>;
}

pub fn content_id(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        text.push(HEX[(byte >> 4) as usize] as char);
        text.push(HEX[(byte & 15) as usize] as char);
    }
    text
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum NamePolicy {
    #[default]
    Exact,
    Unique,
}
pub fn available_name(
    stem: &str,
    mut exists: impl FnMut(&str) -> Result<bool, StoreError>,
) -> Result<String, StoreError> {
    validate_name(stem)?;
    if !exists(&name_key(stem))? {
        return Ok(stem.into());
    }
    for n in 2..100_000 {
        let suffix = format!(" ({n})");
        let prefix: String = stem.chars().take(100 - suffix.len()).collect();
        let candidate = format!("{prefix}{suffix}");
        if !exists(&name_key(&candidate))? {
            return Ok(candidate);
        }
    }
    Err(StoreError::invalid("Too many items have this name."))
}

#[derive(Clone, Debug)]
pub enum Mutation {
    Create {
        entity: Entity,
        claim: bool,
        name_policy: NamePolicy,
    },
    Update {
        id: String,
        generations: Generations,
        fence: u64,
        metadata: Option<Metadata>,
        content: Option<ItemContent>,
        layout: Option<Box<layer_ui::LayoutEdit>>,
        working: Option<layer_ui::WorkspaceWorkingState>,
        name_policy: NamePolicy,
    },
    Delete {
        id: String,
        generations: Generations,
        fence: u64,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct PreparedWrite {
    pub id: String,
    pub create: bool,
    pub delete: bool,
    pub claim: bool,
    pub name_policy: NamePolicy,
    pub expected: Generations,
    #[serde(with = "model::counter")]
    pub fence: u64,
    pub metadata: Option<Metadata>,
    pub metadata_json: Option<String>,
    pub content_json: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_json: Option<String>,
    pub working_json: Option<String>,
}
/// Immutable validated bytes are prepared before the backend opens a transaction.
/// The browser can perform the complete comparison/write without a Rust round trip.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommitBatch {
    pub operation_id: String,
    pub owner: Owner,
    pub(crate) editing_json: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) editing_fields: Option<Vec<String>>,
    pub(crate) writes: Vec<PreparedWrite>,
    pub(crate) components: BTreeMap<String, String>,
    pub bindings: Vec<(String, Option<String>)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub abandon_operations: Vec<String>,
    /// Pin these newly created workspaces in the same transaction as their content.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) pin_workspaces: Vec<String>,
}
impl CommitBatch {
    pub fn prepare(owner: Owner, mutations: Vec<Mutation>) -> Result<Self, StoreError> {
        let mut batch = Self {
            operation_id: new_id(),
            owner,
            editing_json: None,
            editing_fields: None,
            writes: Vec::new(),
            components: BTreeMap::new(),
            bindings: Vec::new(),
            abandon_operations: Vec::new(),
            pin_workspaces: Vec::new(),
        };
        for mutation in mutations {
            let (id, create, delete, claim, expected, fence, metadata, content, layout, working, name_policy) = match mutation {
                Mutation::Create { entity, claim, name_policy } => {
                    entity.validate()?;
                    (entity.id, true, false, claim, Generations::default(), 0, Some(entity.metadata), Some(entity.content), None, entity.working, name_policy)
                }
                Mutation::Update { id, generations, fence, metadata, content, layout, working, name_policy } => {
                    (id, false, false, false, generations, fence, metadata, content, layout, working, name_policy)
                }
                Mutation::Delete { id, generations, fence } => {
                    (id, false, true, false, generations, fence, None, None, None, None, NamePolicy::Exact)
                }
            };
            if let Some(metadata) = &metadata {
                metadata.validate()?;
            }
            if let Some(content) = &content {
                content.validate()?;
            }
            if let Some(working) = &working {
                layer_ui::WorkspaceCapture {
                    history: layer_ui::LayoutEdit::starting(&layer_ui::DockLayout::default()),
                    working: working.clone(),
                }
                .validate_structure()
                .map_err(StoreError::workspace)?;
            }
            let metadata_json = metadata.as_ref().map(serde_json::to_string).transpose()?;
            let content_json = content
                .map(|c| pack(serde_json::to_value(c)?, &mut batch.components))
                .transpose()?
                .map(|c| serde_json::to_string(&c))
                .transpose()?;
            let layout_json = layout
                .map(|edit| {
                    let delta = crate::stored_workspace::StoredHistory::delta(&edit)?;
                    Ok::<_, StoreError>(serde_json::to_string(&pack(serde_json::to_value(delta)?, &mut batch.components)?)?)
                })
                .transpose()?;
            let working_json = working.as_ref().map(serde_json::to_string).transpose()?;
            if batch.writes.iter().any(|w| w.id == id) {
                return Err(StoreError::invalid(
                    "An item may only be written once in one operation.",
                ));
            }
            batch.writes.push(PreparedWrite {
                id,
                create,
                delete,
                claim,
                expected,
                fence,
                metadata,
                metadata_json,
                content_json,
                layout_json,
                working_json,
                name_policy,
            });
        }
        Ok(batch)
    }
    pub fn encoded(&self) -> Result<String, StoreError> {
        validate_switcher_ids(&self.pin_workspaces)?;
        for id in &self.pin_workspaces {
            if !self.writes.iter().any(|w| {
                w.id == *id
                    && w.create
                    && w.metadata
                        .as_ref()
                        .is_some_and(|m| m.kind == ItemKind::Workspace)
            }) {
                return Err(StoreError::invalid(
                    "Only newly created workspaces can be pinned with creation.",
                ));
            }
        }
        let text = serde_json::to_string(self)?;
        if text.len() > MAX_PACKAGE_BYTES {
            return Err(StoreError::invalid(
                "Workspace operation exceeds the supported size.",
            ));
        }
        Ok(text)
    }
}
fn intern(value: Value, components: &mut BTreeMap<String, String>) -> Result<Value, StoreError> {
    let json = serde_json::to_string(&value)?;
    let id = content_id(json.as_bytes());
    components.entry(id.clone()).or_insert(json);
    Ok(serde_json::json!({ "$workspace_component": id }))
}
pub(crate) fn pack(
    value: Value,
    components: &mut BTreeMap<String, String>,
) -> Result<Value, StoreError> {
    match value {
        Value::Object(mut object) => {
            if object.contains_key("bands")
                && object.contains_key("panels")
                && object.contains_key("next_id")
            {
                if let Some(Value::Array(panels)) = object.get_mut("panels") {
                    for panel in panels {
                        *panel = intern(panel.take(), components)?;
                    }
                }
                return intern(Value::Object(object), components);
            }
            if let Some(definition) = object.get_mut("definition") {
                *definition = intern(definition.take(), components)?;
            }
            for value in object.values_mut() {
                *value = pack(value.take(), components)?;
            }
            Ok(Value::Object(object))
        }
        Value::Array(values) => Ok(Value::Array(
            values
                .into_iter()
                .map(|v| pack(v, components))
                .collect::<Result<_, _>>()?,
        )),
        value => Ok(value),
    }
}
pub(crate) fn unpack(
    text: &str,
    read: impl FnMut(&str) -> Result<String, StoreError>,
) -> Result<ItemContent, StoreError> {
    ItemContent::read(resolve(text, read)?)
}
pub(crate) fn resolve(
    text: &str,
    mut read: impl FnMut(&str) -> Result<String, StoreError>,
) -> Result<Value, StoreError> {
    fn follow(
        value: Value,
        read: &mut impl FnMut(&str) -> Result<String, StoreError>,
        depth: usize,
        remaining: &mut usize,
    ) -> Result<Value, StoreError> {
        if depth > 96 {
            return Err(StoreError::invalid(
                "Workspace content is nested too deeply.",
            ));
        }
        match value {
            Value::Object(mut object) => {
                if object.len() == 1
                    && let Some(id) = object.get("$workspace_component").and_then(Value::as_str)
                {
                    let json = read(id)?;
                    *remaining = remaining.checked_sub(json.len()).ok_or_else(|| {
                        StoreError::invalid("Workspace content exceeds supported limits.")
                    })?;
                    if content_id(json.as_bytes()) != id {
                        return Err(StoreError::invalid("A workspace resource is corrupt."));
                    }
                    return follow(serde_json::from_str(&json)?, read, depth + 1, remaining);
                }
                for v in object.values_mut() {
                    *v = follow(v.take(), read, depth + 1, remaining)?;
                }
                Ok(Value::Object(object))
            }
            Value::Array(values) => Ok(Value::Array(
                values
                    .into_iter()
                    .map(|v| follow(v, read, depth + 1, remaining))
                    .collect::<Result<_, _>>()?,
            )),
            v => Ok(v),
        }
    }
    if text.len() > MAX_PACKAGE_BYTES {
        return Err(StoreError::invalid(
            "Workspace content exceeds supported limits.",
        ));
    }
    let mut remaining = MAX_PACKAGE_BYTES;
    follow(serde_json::from_str(text)?, &mut read, 0, &mut remaining)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommitReceipt {
    pub operation_id: String,
    pub items: Vec<(String, Generations)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editing_generation: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum StructuralOp {
    Brush {
        op: Box<layer_ui::BrushLibraryOp>,
        language: layer_ui::UiLanguage,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PendingStructuralOp {
    pub operation_id: String,
    pub owner: Owner,
    pub op: StructuralOp,
    pub now: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum StructuralOpResult {
    Brush {
        receipt: Box<layer_ui::BrushLibraryReceipt>,
        editing_generation: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportedPackage {
    pub id: Option<String>,
    pub name: String,
    pub kind: PackageKind,
    pub bytes: Vec<u8>,
}

pub trait ImportSource: Send + Sync + std::fmt::Debug {
    fn read_bounded(&self, limit: usize) -> Result<Vec<u8>, StoreError>;
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum ImportPayload {
    #[default]
    Detached,
    Path(String),
    #[serde(skip)]
    Handle(std::sync::Arc<dyn ImportSource>),
    #[cfg(target_arch = "wasm32")]
    #[serde(skip)]
    JsFile(web_sys::File),
}
impl ImportPayload {
    fn is_detached(&self) -> bool { matches!(self, Self::Detached) }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StoreRequest {
    Editing { language: layer_ui::UiLanguage },
    Tools { language: layer_ui::UiLanguage },
    List,
    Switcher,
    UpdateSwitcher {
        expected: Option<Vec<String>>,
        ids: Vec<String>,
    },
    WorkspaceOrder,
    UpdateWorkspaceOrder {
        expected: Option<Vec<String>>,
        ids: Vec<String>,
    },
    Load {
        id: String,
    },
    Item {
        id: String,
    },
    Revision {
        id: String,
        revision: String,
    },
    Versions {
        id: String,
    },
    Claim {
        id: String,
        owner: Owner,
    },
    Renew {
        id: String,
        owner: Owner,
        fence: String,
    },
    Release {
        id: String,
        owner: Owner,
        fence: String,
    },
    Select {
        id: String,
        owner: Owner,
        fence: String,
        #[serde(default)]
        last_used_ms: Option<u64>,
        #[serde(default)]
        keys: Vec<String>,
    },
    Commit {
        batch: CommitBatch,
    },
    ApplyOp {
        operation_id: String,
        owner: Owner,
        op: StructuralOp,
        now: u64,
    },
    Acknowledge {
        operation_id: String,
    },
    Receipt {
        operation_id: String,
    },
    Binding {
        key: String,
    },
    Pending,
    PendingOps,
    DiscardPendingOp {
        operation_id: String,
    },
    Maintenance {
        owner: Option<Owner>,
        clear_older: bool,
    },
    Reopen,
    SetAside,
    Adopted,
    ExportPackage {
        operation_id: String,
        owner: Owner,
        id: Option<String>,
        entity: Option<Box<Entity>>,
        platform: layer_ui::Platform,
        language: layer_ui::UiLanguage,
        now: u64,
    },
    ImportPackage {
        operation_id: String,
        owner: Owner,
        #[serde(default, skip_serializing_if = "ImportPayload::is_detached")]
        payload: ImportPayload,
        expected: PackageKind,
        now: u64,
        language: layer_ui::UiLanguage,
        bind_window: bool,
    },
}
impl StoreRequest {
    pub fn needs_snapshots(&self) -> bool {
        matches!(self, Self::SetAside)
    }
    pub(crate) fn is_browser_read_only(&self) -> bool {
        matches!(
            self,
            Self::Editing { .. }
                | Self::Tools { .. }
                | Self::List
                | Self::Load { .. }
                | Self::Item { .. }
                | Self::Revision { .. }
                | Self::Versions { .. }
                | Self::Receipt { .. }
                | Self::Binding { .. }
                | Self::Pending
                | Self::PendingOps
                | Self::Reopen
                | Self::Adopted
                | Self::Switcher
                | Self::WorkspaceOrder
        )
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum StoreResponse {
    SetAside { restored: bool },
    Editing {
        state: Option<Box<layer_ui::EditingState>>,
        generation: u64,
    },
    Tools {
        tools: Box<layer_ui::ToolMemory>,
        tool_slots: layer_ui::ToolSlotMemory,
        generation: u64,
    },
    Switcher(Option<Vec<String>>),
    WorkspaceOrder(Option<Vec<String>>),
    List(Vec<ItemSummary>),
    Entity(Box<StoredEntity>),
    Item(Box<Entity>),
    Revision(Box<layer_ui::LayoutRevision>),
    Versions(Vec<LayoutVersion>),
    Claim(Claim),
    Committed(CommitReceipt),
    OpApplied(Box<StructuralOpResult>),
    Receipt(Option<CommitReceipt>),
    Binding(Option<String>),
    Pending(Vec<CommitBatch>),
    PendingOps(Vec<PendingStructuralOp>),
    ExportedPackage {
        name: String,
        kind: PackageKind,
        bytes: Vec<u8>,
        editing_generation: u64,
    },
    ImportedPackage {
        stored: Option<Box<StoredEntity>>,
        id: String,
        notes: Vec<String>,
    },
    Done,
}

#[cfg(test)]
mod content_id_tests {
    #[test]
    fn stored_content_ids_remain_lowercase_sha256() {
        assert_eq!(super::content_id(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(super::content_id(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    }
}
