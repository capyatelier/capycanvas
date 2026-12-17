use crate::WorkspaceRefusal;
use super::*;

#[derive(Clone)]
pub(crate) struct InterruptedChange {
    pub id: String,
    names: Vec<Option<(String, Metadata)>>,
}
impl InterruptedChange {
    pub fn label(&self, localization: &layer_ui::Localizer) -> String {
        let names = self.names.iter().map(|name| match name {
            Some((id, metadata)) => workspace_display_name(id, metadata, localization),
            None => localization.text(layer_ui::MessageId::WORKSPACE_CHANGES).to_string(),
        }).collect::<Vec<_>>();
        name_list(localization, &names)
    }
}
impl<S: WorkspaceStore> WorkspaceManager<S> {
    async fn interrupted_batches(&self) -> Result<Vec<CommitBatch>> {
        let StoreResponse::Pending(mut batches) = self.execute(StoreRequest::Pending).await? else {
            return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::UnexpectedInterruptedChangeReply));
        };
        if let Some(batch) = self.state.borrow().failed_operation.clone()
            && !batches.iter().any(|b| b.operation_id == batch.operation_id)
        {
            batches.push(batch);
        }
        for batch in &self.state.borrow().older_failed_operations {
            if !batches.iter().any(|b| b.operation_id == batch.operation_id) {
                batches.push(batch.clone());
            }
        }
        Ok(batches)
    }
    pub async fn interrupted_changes(&self, now: u64) -> Result<Vec<(String, String)>> {
        Ok(self.interrupted_change_sources(now).await?.into_iter()
            .map(|change| (change.id.clone(), change.label(&self.localization()))).collect())
    }
    pub async fn replay_pending_ops(&self, now: u64) -> Result<bool> {
        let StoreResponse::PendingOps(ops) = self.execute(StoreRequest::PendingOps).await? else {
            return Err(StoreError::invalid("Unexpected pending operations reply."));
        };
        if ops.is_empty() {
            return Ok(false);
        }
        let mut replayed = false;
        for pending in ops {
            if pending.owner != self.owner
                && self.items().iter().any(|i| {
                    i.claim
                        .as_ref()
                        .is_some_and(|c| c.owner == pending.owner && c.expires_at_ms > now)
                })
            {
                continue;
            }
            match self
                .execute(StoreRequest::ApplyOp {
                    operation_id: pending.operation_id.clone(),
                    owner: pending.owner,
                    op: pending.op,
                    now: pending.now,
                })
                .await
            {
                Ok(StoreResponse::OpApplied(_)) => replayed = true,
                Ok(_) => return Err(StoreError::invalid("Unexpected structural operation reply.")),
                Err(error)
                    if matches!(
                        error.kind,
                        ErrorKind::InvalidData
                            | ErrorKind::Conflict
                            | ErrorKind::NotFound
                            | ErrorKind::NameCollision
                            | ErrorKind::OwnedElsewhere
                    ) =>
                {
                    let _ = self
                        .execute(StoreRequest::DiscardPendingOp {
                            operation_id: pending.operation_id,
                        })
                        .await;
                }
                Err(error) => return Err(error),
            }
        }
        if replayed {
            let _ = self.reload_tools().await;
        }
        Ok(replayed)
    }
    pub(crate) async fn interrupted_change_sources(&self, now: u64) -> Result<Vec<InterruptedChange>> {
        let _ = self.replay_pending_ops(now).await;
        let batches = self.interrupted_batches().await?;
        let superseded: std::collections::BTreeSet<_> = batches
            .iter()
            .flat_map(|b| b.abandon_operations.iter().cloned())
            .collect();
        let pending_save = self
            .state
            .borrow()
            .pending
            .as_ref()
            .map(|p| p.batch.operation_id.clone());
        let mut choices = Vec::new();
        for batch in batches {
            if superseded.contains(&batch.operation_id) {
                continue;
            }
            if pending_save.as_ref() == Some(&batch.operation_id) {
                continue;
            }
            if batch.writes.is_empty()
                && batch.bindings.is_empty()
                && batch.pin_workspaces.is_empty()
                && batch.editing_fields.as_ref().is_some_and(|fields| {
                    fields.iter().all(|path| crate::store_rules::is_structural_editing_path(path))
                })
            {
                if let Ok(mut cleanup) = CommitBatch::prepare(self.owner.clone(), Vec::new()) {
                    cleanup.abandon_operations.push(batch.operation_id);
                    let _ = self.publish(cleanup).await;
                }
                continue;
            }
            if batch.owner != self.owner
                && self.items().iter().any(|i| {
                    i.claim
                        .as_ref()
                        .is_some_and(|c| c.owner == batch.owner && c.expires_at_ms > now)
                })
            {
                continue;
            }
            if matches!(
                self.execute(StoreRequest::Receipt {
                    operation_id: batch.operation_id.clone()
                })
                .await?,
                StoreResponse::Receipt(Some(_))
            ) {
                let _ = self
                    .execute(StoreRequest::Acknowledge {
                        operation_id: batch.operation_id,
                    })
                    .await;
                continue;
            }
            let names: Vec<_> = self.rebuild(&batch, now).await.into_iter().map(|(source, _)| Some(source)).collect();
            let names = if names.is_empty() && batch.editing_json.is_some() { vec![None] } else { names };
            if !names.is_empty() {
                choices.push(InterruptedChange { id: batch.operation_id, names });
            }
        }
        Ok(choices)
    }
    async fn rebuild(&self, batch: &CommitBatch, now: u64) -> Vec<((String, Metadata), Entity)> {
        let mut rebuilt = Vec::new();
        for write in batch.writes.iter().filter(|write| !(write.delete || write.create && model::is_default_item(&write.id))) {
            if let Ok(entity) = self.rebuild_write(batch, write, now).await { rebuilt.push(entity); }
        }
        rebuilt
    }
    async fn rebuild_write(&self, batch: &CommitBatch, write: &PreparedWrite, now: u64) -> Result<((String, Metadata), Entity)> {
        let base = if write.create { None } else { Some(self.load(&write.id).await?.entity) };
        let stored = if base.is_none() || write.content_json.is_some() { None } else { self.item(&write.id).await.ok() };
        let component = |id: &str| batch.components.get(id).cloned().ok_or_else(|| StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::AnInterruptedResourceIsMissing));
        let content = match (&write.content_json, &write.layout_json, stored, &base) {
            (Some(content), _, _, _) => protocol::unpack(content, component)?,
            (None, Some(layout), Some(Entity { content: ItemContent::Workspace { history, baseline }, .. }), _) => ItemContent::Workspace {
                history: stored_workspace::applied(&history, stored_workspace::StoredHistory::parse(layout)?.resolved(component)?)?,
                baseline,
            },
            (None, None, Some(stored), _) => stored.content,
            (None, None, None, Some(base)) => base.content.clone().into(),
            _ => return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::TheInterruptedItemIsMissingItsLayout)),
        };
        let mut entity=Entity {
            id: write.id.clone(),
            metadata:write.metadata.clone().or_else(||base.as_ref().map(|e|e.metadata.clone())).ok_or_else(||StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::TheInterruptedItemIsMissingMetadata))?,
            content,
            working:if let Some(working)=&write.working_json {Some(serde_json::from_str(working)?)} else {base.as_ref().and_then(|e|e.working.clone())},
        };
        let source = (write.id.clone(), entity.metadata.clone());
        entity.resolve_phone()?;
        entity.resolve_settings_presentation();
        entity.id = new_id();
        entity.metadata.name = message(&self.localization(), layer_ui::MessageId::WORKSPACE_RECOVERED_NAME,
            &[("name", self.display_name(&write.id, &entity.metadata).chars().take(90).collect())])
            .chars().take(100).collect();
        entity.metadata.builtin = false;
        entity.metadata.created_at_ms = now;
        entity.metadata.last_used_ms = now;
        entity.validate()?;
        Ok((source, entity))
    }
    pub async fn recover_interrupted(
        &self,
        operation: &str,
        now: u64,
    ) -> Result<Option<StoredEntity>> {
        let batch = self
            .interrupted_batches()
            .await?
            .into_iter()
            .find(|b| b.operation_id == operation)
            .ok_or_else(|| {
                StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::TheseChangesHaveAlreadyBeenRecoveredOrSaved)
            })?;
        self.flush().await?;
        let entities: Vec<_> = self.rebuild(&batch, now).await.into_iter().map(|(_, entity)| entity).collect();
        if entities.is_empty() && batch.editing_json.is_none() {
            return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::NoRecoverableItemsWereFound));
        }
        let incoming = entities
            .iter()
            .find(|e| e.metadata.kind == ItemKind::Workspace)
            .map(|e| e.id.clone());
        let mutations = entities
            .into_iter()
            .map(|entity| Mutation::Create {
                claim: incoming.as_ref() == Some(&entity.id),
                entity,
                name_policy: NamePolicy::Unique,
            })
            .collect();
        let mut recovery = CommitBatch::prepare(self.owner.clone(), mutations)?;
        recovery.editing_json = batch.editing_json;
        recovery.editing_fields = batch.editing_fields;
        let restores_editing = recovery.editing_json.is_some();
        recovery.abandon_operations = batch.abandon_operations;
        recovery.abandon_operations.push(operation.into());
        if let Some(id) = &incoming {
            self.bind_window(&mut recovery, id);
        }
        match self.publish(recovery.clone()).await {
            Ok(_) => {}
            Err(error)
                if error.known == Some(WorkspaceRefusal::BrushesChangedInAnotherWindow)
                    || error.kind == ErrorKind::InvalidData =>
            {
                let StoreResponse::Editing { state: remote, .. } = self
                    .execute(StoreRequest::Editing { language: self.localization().language() })
                    .await?
                else { return Err(error); };
                let remote = remote.map(|s| *s).unwrap_or_else(|| layer_ui::EditingState::new_localized(&self.localization()));
                let failed_id = recovery.operation_id.clone();
                let mut filtered = recovery;
                filtered.operation_id = new_id();
                filtered.abandon_operations.push(failed_id);
                if let (Some(fields), Some(raw_json)) = (filtered.editing_fields.take(), filtered.editing_json.take())
                    && let Ok(incoming_val) = serde_json::from_str::<serde_json::Value>(&raw_json)
                    && let Ok(Some(merged)) = overlay_repaired_editing(&remote, &incoming_val, &fields)
                    && let (Ok(remote_val), Ok(merged_val)) = (serde_json::to_value(&remote), serde_json::to_value(&merged))
                {
                    let kept: Vec<String> = crate::store_rules::changed_editing_paths(&remote_val, &merged_val)
                        .into_iter()
                        .filter(|p| !crate::store_rules::is_structural_editing_path(p) && !crate::store_rules::is_brush_generation_path(p))
                        .collect();
                    if !kept.is_empty() {
                        filtered.editing_json = Some(serde_json::to_string(&merged)?);
                        filtered.editing_fields = Some(kept);
                    }
                }
                self.publish(filtered).await?;
            }
            Err(error) => return Err(error),
        }
        if restores_editing { self.load_editing().await?; }
        self.forget_operation(operation);
        self.refresh().await?;
        match incoming {
            Some(id) => self.load(&id).await.map(Some),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod localization_tests {
    use super::*;
    #[test]
    fn interrupted_labels_reproject_names_without_changing_recovery_identity() {
        let english = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let source = Entity::included_workspace(DEFAULT_WORKSPACES[0].0, Platform::Web, 1000).unwrap();
        let change = InterruptedChange {
            id: "operation-id".into(),
            names: vec![Some((source.id.clone(), source.metadata.clone())), None],
        };
        let label = change.label(&english);
        for language in layer_ui::UiLanguage::ALL.into_iter().filter(|language| *language != layer_ui::UiLanguage::English) {
            let localization = layer_ui::Localizer::shared(language);
            assert_ne!(change.label(&localization), label);
            assert!(change.label(&localization).contains(&workspace_display_name(&source.id, &source.metadata, &localization)));
            assert_eq!(change.id, "operation-id");
            assert_eq!(change.names[0].as_ref().unwrap().1, source.metadata);
        }
    }
}
