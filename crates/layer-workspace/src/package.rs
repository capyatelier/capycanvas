use crate::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

fn package_kind(entity: &Entity) -> PackageKind {
    match entity.metadata.kind {
        ItemKind::Workspace => PackageKind::WorkspaceBackup,
        ItemKind::Toolbar => PackageKind::Toolbar,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortableIdentityMode {
    UniqueMatch,
    FreshCopy,
}

#[derive(Clone, Debug, Default)]
pub struct PortableUidIndex {
    brushes: HashMap<layer_ui::PortableId, Vec<u32>>,
    sets: HashMap<layer_ui::PortableId, Vec<u32>>,
}

impl PortableUidIndex {
    pub fn from_tools(tools: &layer_ui::ToolMemory) -> Self {
        let mut index = Self::default();
        for (id, uid) in tools.own_brush_uids() { index.brushes.entry(uid).or_default().push(id); }
        for (id, uid) in tools.own_set_uids() { index.sets.entry(uid).or_default().push(id); }
        index
    }

    fn resolve(
        map: &HashMap<layer_ui::PortableId, Vec<u32>>,
        uid: layer_ui::PortableId,
        mode: PortableIdentityMode,
        ambiguous: &'static str,
    ) -> Result<Option<u32>, StoreError> {
        match mode {
            PortableIdentityMode::FreshCopy => Ok(None),
            PortableIdentityMode::UniqueMatch => match map.get(&uid).map(Vec::as_slice) {
                None | Some([]) => Ok(None),
                Some(&[id]) => Ok(Some(id)),
                Some(_) => Err(StoreError::refusal(ErrorKind::InvalidData, ambiguous)),
            },
        }
    }

    pub fn resolve_brush(&self, uid: layer_ui::PortableId, mode: PortableIdentityMode) -> Result<Option<u32>, StoreError> {
        Self::resolve(&self.brushes, uid, mode, "Multiple local brushes share the same portable identity.")
    }

    pub fn resolve_set(&self, uid: layer_ui::PortableId, mode: PortableIdentityMode) -> Result<Option<u32>, StoreError> {
        Self::resolve(&self.sets, uid, mode, "Multiple local brush sets share the same portable identity.")
    }
}

#[derive(Serialize, Deserialize)]
struct Package {
    format: String,
    version: u32,
    kind: PackageKind,
    metadata: Metadata,
    content: serde_json::Value,
    #[serde(default, deserialize_with = "layer_ui::WorkspaceWorkingState::deserialize_option")]
    working: Option<layer_ui::WorkspaceWorkingState>,
    components: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    portable_brushes: BTreeMap<u32, layer_ui::PortableId>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    portable_sets: BTreeMap<u32, layer_ui::PortableId>,
}

fn map_control(
    slot: &mut layer_ui::ToolbarControl,
    visit: &mut impl FnMut(layer_ui::ToolbarControl) -> Option<layer_ui::ToolbarControl>,
) -> bool {
    match visit(*slot) {
        Some(next) => { *slot = next; true }
        None => false,
    }
}

fn visit_layout_controls_mut(
    layout: &mut layer_ui::DockLayout,
    visit: &mut impl FnMut(layer_ui::ToolbarControl) -> Option<layer_ui::ToolbarControl>,
) {
    for panel in &mut layout.panels {
        if let layer_ui::PanelContent::Toolbar { tiles, .. } = &mut panel.content {
            tiles.retain_mut(|tile| map_control(&mut tile.control, visit));
        }
    }
    for zone in &mut layout.header.zones {
        zone.retain_mut(|entry| match &mut entry.item {
            layer_ui::HeaderItem::Tool { control } => map_control(control, visit),
            _ => true,
        });
    }
    if let Some(phone) = &mut layout.phone {
        phone.retain_mut(|tile| map_control(&mut tile.control, visit));
    }
    layout.bubbles.bubbles.retain_mut(|b| match &mut b.source {
        layer_ui::BubbleSource::Control { control } => map_control(control, visit),
        _ => true,
    });
    layout.bubbles.kept.retain_mut(|k| match &mut k.source {
        layer_ui::BubbleSource::Control { control } => map_control(control, visit),
        _ => true,
    });
    layout.bubbles.rings.retain_mut(|ring| {
        if ring.brush < layer_ui::OWN_BRUSH_FIRST { return true; }
        match visit(layer_ui::ToolbarControl::Brush { id: ring.brush }) {
            Some(layer_ui::ToolbarControl::Brush { id }) => { ring.brush = id; true }
            _ => false,
        }
    });
}

fn visit_entity_controls_mut(
    content: &mut ItemContent,
    visit: &mut impl FnMut(layer_ui::ToolbarControl) -> Option<layer_ui::ToolbarControl>,
) {
    match content {
        ItemContent::Toolbar { definition } => {
            definition.tiles.retain_mut(|tile| map_control(&mut tile.control, visit));
        }
        ItemContent::Workspace { history, baseline } => {
            for revision in history.revisions.values_mut() {
                visit_layout_controls_mut(&mut revision.layout, visit);
                let control = match &mut revision.description {
                    layer_ui::LayoutChange::Bubble { source: layer_ui::BubbleSource::Control { control }, .. }
                    | layer_ui::LayoutChange::HeaderAdded { item: layer_ui::HeaderItem::Tool { control } }
                    | layer_ui::LayoutChange::HeaderRemoved { item: layer_ui::HeaderItem::Tool { control } } => Some(control),
                    _ => None,
                };
                if let Some(control) = control && !map_control(control, visit) {
                    revision.description = layer_ui::LayoutChange::default();
                }
            }
            visit_layout_controls_mut(baseline, visit);
        }
    }
}

pub fn export_package(entity: &Entity) -> Result<Vec<u8>, StoreError> {
    export_package_localized(entity, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English))
}

pub fn export_package_localized(entity: &Entity, localization: &layer_ui::Localizer) -> Result<Vec<u8>, StoreError> {
    Ok(export_package_with_tools(entity, localization, None)?.0)
}

pub fn export_package_with_tools(
    entity: &Entity,
    localization: &layer_ui::Localizer,
    mut tools: Option<&mut layer_ui::ToolMemory>,
) -> Result<(Vec<u8>, bool), StoreError> {
    entity.validate()?;
    let mut content = entity.content.clone();
    let mut portable_brushes = BTreeMap::new();
    let mut portable_sets = BTreeMap::new();
    let mut allocated = false;
    let mut missing_tools_ref = false;
    let mut record_uid = |map: &mut BTreeMap<u32, layer_ui::PortableId>, id: u32, is_set: bool| match tools.as_deref_mut() {
        Some(tools) if !map.contains_key(&id) && if is_set { tools.has_own_set(id) } else { tools.has_own_brush(id) } => {
            let had = if is_set { tools.own_set_uid(id) } else { tools.own_brush_uid(id) }.is_some();
            if let Some(uid) = if is_set { tools.ensure_set_uid(id) } else { tools.ensure_brush_uid(id) } {
                allocated |= !had;
                map.insert(id, uid);
            }
        }
        None => missing_tools_ref = true,
        _ => {}
    };
    visit_entity_controls_mut(&mut content, &mut |control| {
        match control {
            layer_ui::ToolbarControl::Brush { id } if id >= layer_ui::OWN_BRUSH_FIRST => record_uid(&mut portable_brushes, id, false),
            layer_ui::ToolbarControl::BrushSet { set: layer_ui::SetKey::Own(set_id) } => record_uid(&mut portable_sets, set_id, true),
            _ => {}
        }
        Some(control)
    });
    if missing_tools_ref {
        return Err(StoreError::refusal(ErrorKind::InvalidData, "Brush library is required to export custom brush references."));
    }
    let mut metadata = entity.metadata.clone();
    metadata.name = workspace_display_name(&entity.id, &metadata, localization);
    metadata.builtin = false;
    let mut components = BTreeMap::new();
    let mut value = serde_json::to_value(&content)?;
    if let Some(history) = value.get_mut("history") { history["generation"] = "0".into(); }
    let content = protocol::pack(value, &mut components)?;
    let bytes = serde_json::to_vec(&Package {
        format: "capycanvas-workspace".into(),
        version: 3,
        kind: package_kind(entity),
        metadata,
        content,
        working: entity.working.clone(),
        components,
        portable_brushes,
        portable_sets,
    })?;
    if bytes.len() > MAX_PACKAGE_BYTES {
        return Err(StoreError::invalid("The package exceeds the supported size."));
    }
    Ok((bytes, allocated))
}

pub fn import_package(bytes: &[u8], expected: PackageKind, now: u64) -> Result<Entity, StoreError> {
    Ok(import_package_with_tools(bytes, expected, now, None)?.0)
}

pub fn import_package_with_tools(
    bytes: &[u8],
    expected: PackageKind,
    now: u64,
    tools: Option<&layer_ui::ToolMemory>,
) -> Result<(Entity, Vec<String>), StoreError> {
    import_package_with_tools_localized(
        bytes,
        expected,
        now,
        tools,
        PortableIdentityMode::UniqueMatch,
        &layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
    )
}

fn check_unique_uids(uids: impl Iterator<Item = layer_ui::PortableId>, message: &'static str) -> Result<(), StoreError> {
    let mut seen = HashSet::new();
    for uid in uids {
        if !seen.insert(uid) {
            return Err(StoreError::refusal(ErrorKind::InvalidData, message));
        }
    }
    Ok(())
}

pub fn import_package_with_tools_localized(
    bytes: &[u8],
    expected: PackageKind,
    now: u64,
    tools: Option<&layer_ui::ToolMemory>,
    mode: PortableIdentityMode,
    localization: &layer_ui::Localizer,
) -> Result<(Entity, Vec<String>), StoreError> {
    if bytes.len() > MAX_PACKAGE_BYTES {
        return Err(StoreError::invalid("The package exceeds the supported size."));
    }
    let header: serde_json::Value = serde_json::from_slice(bytes)?;
    if header.get("format").and_then(|v| v.as_str()) != Some("capycanvas-workspace")
        || header.get("version").and_then(|v| v.as_u64()).is_none()
    {
        return Err(StoreError::new(
            ErrorKind::UnsupportedSchema,
            "This package needs a supported version of Capy Canvas. The original file has been preserved.",
        ));
    }
    let package: Package = serde_json::from_value(header)?;
    if package.kind != expected {
        return Err(StoreError::invalid(format!("Choose a {} file.", expected.label())));
    }
    for (id, json) in &package.components {
        if content_id(json.as_bytes()) != *id {
            return Err(StoreError::invalid("A packaged resource is corrupt."));
        }
    }
    let mut used = std::collections::BTreeSet::new();
    let mut content = protocol::unpack(&serde_json::to_string(&package.content)?, |id| {
        used.insert(id.to_string());
        package.components.get(id).cloned().ok_or_else(|| {
            StoreError::invalid("A required resource is missing. Obtain a complete export from the source application before importing.")
        })
    })?;
    if used.len() != package.components.len() {
        return Err(StoreError::invalid("The package contains unreferenced resources."));
    }
    check_unique_uids(package.portable_brushes.values().copied(), "The package defines duplicate portable brush identities.")?;
    check_unique_uids(package.portable_sets.values().copied(), "The package defines duplicate portable brush set identities.")?;
    let index = tools.map(PortableUidIndex::from_tools);
    let mut brush_map = HashMap::with_capacity(package.portable_brushes.len());
    for (&local_id, &uid) in &package.portable_brushes {
        brush_map.insert(local_id, index.as_ref().map(|i| i.resolve_brush(uid, mode)).transpose()?.flatten());
    }
    let mut set_map = HashMap::with_capacity(package.portable_sets.len());
    for (&local_id, &uid) in &package.portable_sets {
        set_map.insert(local_id, index.as_ref().map(|i| i.resolve_set(uid, mode)).transpose()?.flatten());
    }
    let mut skipped_refs = 0usize;
    visit_entity_controls_mut(&mut content, &mut |control| match control {
        layer_ui::ToolbarControl::Brush { id } if id >= layer_ui::OWN_BRUSH_FIRST => {
            brush_map.get(&id).copied().flatten().map(|target| layer_ui::ToolbarControl::Brush { id: target })
                .or_else(|| { skipped_refs += 1; None })
        }
        layer_ui::ToolbarControl::BrushSet { set: layer_ui::SetKey::Own(set_id) } => {
            set_map.get(&set_id).copied().flatten().map(|target| layer_ui::ToolbarControl::BrushSet { set: layer_ui::SetKey::Own(target) })
                .or_else(|| { skipped_refs += 1; None })
        }
        other => Some(other),
    });
    let notes = match skipped_refs {
        0 => Vec::new(),
        1 => vec![localization.text(layer_ui::MessageId::BRUSH_LIBRARY_IMPORT_SKIPPED_ONE).to_string()],
        n => vec![message(localization, layer_ui::MessageId::BRUSH_LIBRARY_IMPORT_SKIPPED_MANY, &[("count", n.to_string())])],
    };
    if let ItemContent::Workspace { history, .. } = &mut content {
        let mapping: BTreeMap<_, _> = history.revisions.keys().map(|id| (id.clone(), new_id())).collect();
        history.current = mapping[&history.current].clone();
        for id in history.undo.iter_mut().chain(&mut history.redo) { *id = mapping[id].clone(); }
        history.revisions = std::mem::take(&mut history.revisions).into_iter().map(|(id, mut r)| {
            r.id = mapping[&id].clone();
            (r.id.clone(), r)
        }).collect();
        history.generation = 0;
    }
    let mut metadata = package.metadata;
    metadata.builtin = false;
    metadata.last_used_ms = now;
    let entity = Entity { id: new_id(), metadata, content, working: package.working };
    if package_kind(&entity) != expected {
        return Err(StoreError::invalid("The package contents do not match its type."));
    }
    entity.validate()?;
    Ok((entity, notes))
}

impl<S: WorkspaceStore> WorkspaceManager<S> {
    async fn export_package_request(&self, id: Option<String>, entity: Option<Box<Entity>>) -> Result<ExportedPackage, StoreError> {
        self.flush().await?;
        let StoreResponse::ExportedPackage { name, kind, bytes, editing_generation } = self
            .execute(StoreRequest::ExportPackage {
                operation_id: new_id(), owner: self.owner.clone(), id: id.clone(), entity,
                language: self.localization().language(), now: self.clock.get(),
            })
            .await?
        else {
            return Err(StoreError::invalid("Unexpected package export reply."));
        };
        if editing_generation > self.editing_generation() {
            let _ = self.reload_tools().await;
        }
        Ok(ExportedPackage { id, name, kind, bytes })
    }

    pub async fn export_package_portable(&self, entity: &Entity) -> Result<Vec<u8>, StoreError> {
        Ok(self.export_package_request(None, Some(Box::new(entity.clone()))).await?.bytes)
    }

    pub async fn export_item_package(&self, id: &str) -> Result<ExportedPackage, StoreError> {
        self.export_package_request(Some(id.into()), None).await
    }

    pub async fn export_item(&self, id: &str) -> Result<Vec<u8>, StoreError> {
        Ok(self.export_item_package(id).await?.bytes)
    }

    async fn import_package_payload(
        &self,
        payload: ImportPayload,
        expected: PackageKind,
        now: u64,
        bind_window: bool,
    ) -> Result<(Option<Box<StoredEntity>>, String, Vec<String>), StoreError> {
        self.flush().await?;
        let StoreResponse::ImportedPackage { stored, id, notes } = self
            .execute(StoreRequest::ImportPackage {
                operation_id: new_id(), owner: self.owner.clone(), payload, expected,
                now, language: self.localization().language(), bind_window,
            })
            .await?
        else {
            return Err(StoreError::invalid("Unexpected package import reply."));
        };
        self.refresh().await?;
        if bind_window { self.refresh_switcher().await?; }
        Ok((stored, id, notes))
    }

    pub async fn import_reusable_payload_detailed(&self, payload: ImportPayload, kind: PackageKind, now: u64) -> Result<(String, Vec<String>), StoreError> {
        if kind == PackageKind::WorkspaceBackup { return Err(StoreError::invalid("Use Import Workspace Backup.")); }
        let (_, id, notes) = self.import_package_payload(payload, kind, now, false).await?;
        Ok((id, notes))
    }

    pub async fn import_reusable_package(&self, bytes: &[u8], kind: PackageKind, now: u64) -> Result<String, StoreError> {
        Ok(self.import_reusable_payload_detailed(ImportPayload::Bytes(bytes.to_vec()), kind, now).await?.0)
    }

    pub async fn import_workspace_payload_detailed(&self, payload: ImportPayload, now: u64) -> Result<(StoredEntity, Vec<String>), StoreError> {
        let (stored, _, notes) = self.import_package_payload(payload, PackageKind::WorkspaceBackup, now, true).await?;
        Ok((*stored.ok_or_else(|| StoreError::invalid("Unexpected package import reply."))?, notes))
    }

    pub async fn import_workspace_package(&self, bytes: &[u8], now: u64) -> Result<StoredEntity, StoreError> {
        Ok(self.import_workspace_payload_detailed(ImportPayload::Bytes(bytes.to_vec()), now).await?.0)
    }
}
