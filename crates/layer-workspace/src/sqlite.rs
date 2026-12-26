use crate::protocol::PreparedWrite;
use crate::stored_workspace::{StoredHistory, StoredWorkspace};
use crate::store_rules::*;
use crate::*;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{
    path::Path,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, StoreError>;
const MAX_ROW_BYTES: usize = MAX_PACKAGE_BYTES + 64 * 1024;
#[path = "sqlite_ownership.rs"]
pub(crate) mod ownership;
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;
}
pub(crate) struct SystemClock;
impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    }
}
impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        let kind = match error.sqlite_error_code() {
            Some(rusqlite::ErrorCode::CannotOpen | rusqlite::ErrorCode::PermissionDenied) => {
                ErrorKind::Unavailable
            }
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
                ErrorKind::Conflict
            }
            Some(rusqlite::ErrorCode::ConstraintViolation) => {
                if matches!(&error,rusqlite::Error::SqliteFailure(code,_) if code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE)
                {
                    ErrorKind::NameCollision
                } else {
                    ErrorKind::FailedWrite
                }
            }
            Some(rusqlite::ErrorCode::DiskFull) => ErrorKind::StorageFull,
            Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase) => {
                ErrorKind::DamagedStorage
            }
            _ => ErrorKind::FailedWrite,
        };
        Self::new(kind, format!("Workspace storage: {error}"))
    }
}

/// Use on a storage worker only. One transaction publishes each prepared batch.
pub struct SqliteStore {
    connection: Connection,
    clock: Arc<dyn Clock>,
    ownership: ownership::Ownership,
    newer: bool,
    snapshots_ready: bool,
}
impl SqliteStore {
    pub fn open(path: &Path) -> Result<Self> {
        Self::with_clock(path, Arc::new(SystemClock))
    }
    pub fn with_clock(path: &Path, clock: Arc<dyn Clock>) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder
                .create(parent)
                .map_err(|e| StoreError::new(ErrorKind::Unavailable, e.to_string()))?;
        }
        let unavailable =
            |e: std::io::Error| StoreError::new(ErrorKind::Unavailable, e.to_string());
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(path).map_err(unavailable)?;
        let mut connection = Connection::open(std::fs::canonicalize(path).map_err(unavailable)?)?;
        use rusqlite::config::DbConfig;
        harden(&connection)?;
        connection.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        connection.pragma_update(None, "synchronous", "FULL")?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        connection.pragma_update(None, "wal_autocheckpoint", 1000)?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let snapshots_ready = snapshots::protect(&tx).is_ok();
        let newer = match tx.pragma_query_value(None, "user_version", |r| r.get(0))? {
            SCHEMA_VERSION => false,
            0 if table_names(&tx)?.is_empty() => {
                create_schema(&tx)?;
                false
            }
            version if version > SCHEMA_VERSION => true,
            version => return Err(StoreError::new(ErrorKind::DamagedStorage, format!("Workspace storage schema {version}"))),
        };
        tx.commit()?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, false)?;
        Ok(Self {
            connection,
            clock,
            ownership: ownership::Ownership::new(path)?,
            newer,
            snapshots_ready,
        })
    }
    pub fn handle(&mut self, request: StoreRequest) -> Result<StoreResponse> {
        if self.newer {
            return Err(newer_schema());
        }
        match request {
            StoreRequest::Adopted => {
                let tx = self.connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
                if self.snapshots_ready { snapshots::prune(&tx)?; }
                tx.commit()?;
                Ok(StoreResponse::Done)
            }
            StoreRequest::Editing { language } => {
                let json = read_editing(&self.connection)?;
                let generation = editing_generation(json.as_deref());
                let state = json.map(|json| Box::new(layer_ui::EditingState::restore(&json, &layer_ui::Localizer::shared(language))));
                Ok(StoreResponse::Editing { state, generation })
            }
            StoreRequest::Tools { language } => Ok(read_tools_response(read_editing(&self.connection)?.as_deref(), language)),
            StoreRequest::SetAside => Err(StoreError::new(ErrorKind::Unavailable,"Only a damaged database can be set aside.")),
            StoreRequest::Switcher => self
                .preference_ids("workspace_switcher")
                .map(StoreResponse::Switcher),
            StoreRequest::UpdateSwitcher { expected, ids } => self
                .update_preference_ids("workspace_switcher", expected, ids)
                .map(StoreResponse::Switcher),
            StoreRequest::WorkspaceOrder => self
                .preference_ids("workspace_order")
                .map(StoreResponse::WorkspaceOrder),
            StoreRequest::UpdateWorkspaceOrder { expected, ids } => self
                .update_preference_ids("workspace_order", expected, ids)
                .map(StoreResponse::WorkspaceOrder),
            StoreRequest::List => self.list().map(StoreResponse::List),
            StoreRequest::Maintenance { owner, clear_older } => {
                self.maintenance(owner.as_ref(), clear_older)?;
                Ok(StoreResponse::Done)
            }
            StoreRequest::Load { id } => self.load(&id).map(Box::new).map(StoreResponse::Entity),
            StoreRequest::Item { id } => self.read(|tx| item(tx, &id)).map(Box::new).map(StoreResponse::Item),
            StoreRequest::Revision { id, revision } => self
                .read(|tx| workspace_content(tx, &id)?.revision(&revision, &mut |id| component(tx, id)))
                .map(Box::new)
                .map(StoreResponse::Revision),
            StoreRequest::Versions { id } => self
                .read(|tx| Ok(workspace_content(tx, &id)?.versions()))
                .map(StoreResponse::Versions),
            StoreRequest::Claim { id, owner } => self
                .claim(&id, owner)
                .map(Box::new)
                .map(StoreResponse::Entity),
            StoreRequest::Renew { id, owner, fence } => self
                .renew(&id, &owner, parse_counter(&fence)?)
                .map(StoreResponse::Claim),
            StoreRequest::Release { id, owner, fence } => {
                self.release(&id, &owner, parse_counter(&fence)?)?;
                Ok(StoreResponse::Done)
            }
            StoreRequest::Select { id, owner, fence, last_used_ms, keys } => {
                self.select(&id, &owner, parse_counter(&fence)?, last_used_ms, keys)?;
                Ok(StoreResponse::Done)
            }
            StoreRequest::Commit { batch } => {
                let result = self.commit(batch.clone());
                if result
                    .as_ref()
                    .is_err_and(|e| e.kind == ErrorKind::StorageFull)
                {
                    // The immutable delivery retains its ID and bytes. Defer
                    // every live owner, including the target of this write, so
                    // cleanup cannot invalidate its expected generations.
                    let _ = self.maintenance(None, true);
                    self.commit(batch).map(StoreResponse::Committed)
                } else {
                    result.map(StoreResponse::Committed)
                }
            }
            StoreRequest::Acknowledge { operation_id } => {
                let tx = self
                    .connection
                    .transaction_with_behavior(TransactionBehavior::Immediate)?;
                tx.execute(
                    "UPDATE receipts SET acknowledged=1 WHERE id=?1",
                    [&operation_id],
                )?;
                tx.execute("DELETE FROM pending WHERE id=?1 AND EXISTS (SELECT 1 FROM receipts WHERE id=?1)", [&operation_id])?;
                tx.execute("DELETE FROM receipts WHERE id IN (SELECT id FROM receipts WHERE acknowledged=1 AND NOT EXISTS(SELECT 1 FROM pending WHERE pending.id=receipts.id) ORDER BY rowid DESC LIMIT -1 OFFSET 256)",[])?;
                tx.commit()?;
                Ok(StoreResponse::Done)
            }
            StoreRequest::Receipt { operation_id } => Ok(StoreResponse::Receipt(
                receipt(&self.connection, &operation_id)?.map(|(_, receipt)| receipt),
            )),
            StoreRequest::Binding { key } => Ok(StoreResponse::Binding(
                self.connection
                    .query_row("SELECT item_id FROM bindings WHERE key=?1", [key], |r| {
                        r.get(0)
                    })
                    .optional()?,
            )),
            StoreRequest::Pending => {
                let mut statement = self
                    .connection
                    .prepare("SELECT payload FROM pending ORDER BY rowid")?;
                let texts = statement
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                Ok(StoreResponse::Pending(
                    texts
                        .iter()
                        .filter_map(|v| serde_json::from_str(v).ok())
                        .filter(|batch| validate_payload(batch, |id| component(&self.connection, id)).is_ok())
                        .collect(),
                ))
            }
            StoreRequest::ApplyOp { operation_id, owner, op, now } => {
                self.apply_op(operation_id, owner, op, now).map(Box::new).map(StoreResponse::OpApplied)
            }
            StoreRequest::PendingOps => {
                if !table_exists(&self.connection, "pending_ops")? {
                    return Ok(StoreResponse::PendingOps(Vec::new()));
                }
                let has_results = table_exists(&self.connection, "op_results")?;
                let sql = if has_results {
                    "SELECT payload FROM pending_ops WHERE NOT EXISTS(SELECT 1 FROM op_results WHERE op_results.id=pending_ops.id) ORDER BY rowid"
                } else {
                    "SELECT payload FROM pending_ops ORDER BY rowid"
                };
                let mut statement = self.connection.prepare(sql)?;
                let texts = statement
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                Ok(StoreResponse::PendingOps(
                    texts.iter().filter_map(|v| serde_json::from_str(v).ok()).collect(),
                ))
            }
            StoreRequest::DiscardPendingOp { operation_id } => {
                if table_exists(&self.connection, "pending_ops")? {
                    self.connection.execute("DELETE FROM pending_ops WHERE id=?1", [&operation_id])?;
                }
                Ok(StoreResponse::Done)
            }
            StoreRequest::Reopen => {
                self.connection
                    .execute_batch("PRAGMA wal_checkpoint(PASSIVE)")?;
                Ok(StoreResponse::Done)
            }
            StoreRequest::ExportPackage { operation_id: _, owner: _, id, entity, platform, language, now: _ } => {
                self.export_package(id, entity.map(|e| *e), platform, language)
            }
            StoreRequest::ImportPackage { operation_id, owner, payload, expected, now, language, bind_window } => {
                self.import_package(operation_id, owner, payload, expected, now, language, bind_window)
            }
        }
    }
    pub fn load(&mut self, id: &str) -> Result<StoredEntity> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.ownership.reconcile(&tx, self.clock.now_ms())?;
        let result = load(&tx, id)?;
        tx.commit()?;
        Ok(result)
    }
    pub(crate) fn holder_changed(&mut self, id: &str, holder: &Claim) -> Result<bool> {
        let tx = self.connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = tx
            .query_row("SELECT owner,epoch,fence FROM items WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)))
            .optional()?;
        let watched = (Some(holder.owner.id.clone()), Some(holder.owner.epoch.clone()), holder.fence.to_string());
        Ok(row != Some(watched) || !self.ownership.locked(id)?)
    }
    fn read<T>(&mut self, read: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let tx = self.connection.transaction()?;
        let result = read(&tx)?;
        tx.commit()?;
        Ok(result)
    }
    fn update_preference_ids(
        &mut self,
        table: &str,
        expected: Option<Vec<String>>,
        ids: Vec<String>,
    ) -> Result<Option<Vec<String>>> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: Option<String> = tx
            .query_row(
                &format!("SELECT workspace_ids FROM {table} WHERE id=1"),
                [],
                |r| r.get(0),
            )
            .optional()?;
        let current = current.and_then(|s| serde_json::from_str(&s).ok()).and_then(manager::readable_ids);
        if update_preference(current.as_ref(), expected, &ids, |id| {
            Ok(header(&tx, id)?.kind == "workspace")
        })? {
            tx.execute(&format!("INSERT INTO {table}(id,workspace_ids) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET workspace_ids=excluded.workspace_ids"), [serde_json::to_string(&ids)?])?;
        }
        tx.commit()?;
        Ok(Some(ids))
    }
    fn preference_ids(&self, table: &str) -> Result<Option<Vec<String>>> {
        let json: Option<String> = self
            .connection
            .query_row(
                &format!("SELECT workspace_ids FROM {table} WHERE id=1"),
                [],
                |r| r.get(0),
            )
            .optional()?;
        let ids = json.and_then(|s| serde_json::from_str(&s).ok()).and_then(manager::readable_ids);
        Ok(ids)
    }
    pub fn list(&mut self) -> Result<Vec<ItemSummary>> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.ownership.reconcile(&tx, self.clock.now_ms())?;
        let ids = {
            let mut statement = tx.prepare("SELECT id FROM items ORDER BY name_key,id")?;
            statement
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        let values = ids
            .into_iter()
            .filter_map(|id| {
                let summary = header(&tx, &id).and_then(|row| {
                    let metadata: Metadata = serde_json::from_str(&row.metadata)?;
                    metadata.validate()?;
                    let phone_grid = if metadata.kind == ItemKind::Workspace {
                        workspace_content(&tx, &id)
                            .ok()
                            .and_then(|ws| ws.phone_grid(&mut |cid| component(&tx, cid)))
                    } else {
                        None
                    };
                    Ok(ItemSummary { id, metadata, generations: row.generations, claim: row.claim, phone_grid })
                });
                match summary {
                    Err(error) if error.kind == ErrorKind::InvalidData => None,
                    summary => Some(summary),
                }
            })
            .collect::<Result<Vec<_>>>()?;
        tx.commit()?;
        Ok(values)
    }
    pub fn claim(&mut self, id: &str, owner: Owner) -> Result<StoredEntity> {
        let now = self.clock.now_ms();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.ownership.reconcile(&tx, now)?;
        let row = header(&tx, id)?;
        let fence = claim_fence(row.claim.as_ref(), &owner, row.fence, now)?;
        let mut result = load(&tx, id)?;
        let guard = self.ownership.acquire(id, &owner)?;
        tx.execute(
            "UPDATE items SET owner=?2,epoch=?3,fence=?4,lease_until=?5 WHERE id=?1",
            params![
                id,
                owner.id,
                owner.epoch,
                fence.to_string(),
                now.saturating_add(OWNER_LEASE_MS).to_string()
            ],
        )?;
        result.claim = Some(Claim {
            owner: owner.clone(),
            fence,
            expires_at_ms: now.saturating_add(OWNER_LEASE_MS),
        });
        tx.commit()?;
        self.ownership.publish(id, &owner, fence, guard);
        Ok(result)
    }
    pub fn renew(&mut self, id: &str, owner: &Owner, fence: u64) -> Result<Claim> {
        let now = self.clock.now_ms();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.ownership.reconcile(&tx, now)?;
        check_claim(header(&tx, id)?.claim.as_ref(), owner, fence, now)?;
        let claim = Claim {
            owner: owner.clone(),
            fence,
            expires_at_ms: now.saturating_add(OWNER_LEASE_MS),
        };
        tx.execute(
            "UPDATE items SET lease_until=?2 WHERE id=?1",
            params![id, claim.expires_at_ms.to_string()],
        )?;
        tx.commit()?;
        Ok(claim)
    }
    pub fn release(&mut self, id: &str, owner: &Owner, fence: u64) -> Result<()> {
        // A delayed release must never clear a successor's claim.
        self.connection.execute("UPDATE items SET owner=NULL,epoch=NULL,lease_until=NULL WHERE id=?1 AND owner=?2 AND epoch=?3 AND fence=?4", params![id, owner.id, owner.epoch, fence.to_string()])?;
        self.ownership.release(id, owner, fence);
        Ok(())
    }
    pub fn select(
        &mut self,
        id: &str,
        owner: &Owner,
        fence: u64,
        last_used_ms: Option<u64>,
        keys: Vec<String>,
    ) -> Result<()> {
        let now = self.clock.now_ms();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.ownership.reconcile(&tx, now)?;
        let row = header(&tx, id)?;
        check_claim(row.claim.as_ref(), owner, fence, now)?;
        if row.kind != "workspace" {
            return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::TheReplacementWorkspaceIsUnavailable));
        }
        if let Some(ms) = last_used_ms {
            let mut metadata: Metadata = serde_json::from_str(&row.metadata)?;
            metadata.last_used_ms = ms;
            tx.execute(
                "UPDATE items SET metadata=?2 WHERE id=?1",
                params![id, serde_json::to_string(&metadata)?],
            )?;
        }
        for key in keys {
            tx.execute(
                "INSERT INTO bindings(key,item_id) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET item_id=excluded.item_id",
                params![key, id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn retire_owner(&mut self, owner: &Owner) {
        // The window no longer exists. Even a failed database cleanup must not
        // pin its kernel locks in a worker shared by the surviving windows.
        // A subsequent transaction reclaims any leftover row; pending deliveries
        // and receipts remain available for recovery.
        let _ = self.connection.execute(
            "UPDATE items SET owner=NULL,epoch=NULL,lease_until=NULL WHERE owner=?1 AND epoch=?2",
            params![owner.id, owner.epoch],
        );
        self.ownership.retire(owner);
    }
    #[allow(clippy::type_complexity)]
    fn apply_batch_in_tx(
        ownership: &ownership::Ownership,
        tx: &Connection,
        batch: &CommitBatch,
        hash: &str,
        now: u64,
        acknowledged: bool,
    ) -> Result<(CommitReceipt, Vec<(String, Option<std::fs::File>)>, Vec<(String, u64)>)> {
        insert_components(tx, &batch.components)?;
        let mut result = CommitReceipt { operation_id: batch.operation_id.clone(), items: Vec::new(), editing_generation: None };
        for id in &batch.abandon_operations {
            if id == &batch.operation_id || id.len() > 128 { return Err(StoreError::invalid("Invalid recovery delivery.")); }
            if receipt(tx, id)?.is_some() { return Err(already_saved()); }
            if let Some(original) = tx.query_row("SELECT payload FROM pending WHERE id=?1", [id], |r| r.get::<_, String>(0)).optional()? {
                let original: CommitBatch = serde_json::from_str(&original)?;
                let live: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM items WHERE owner=?1 AND epoch=?2 AND CAST(lease_until AS INTEGER)>?3)",
                    params![original.owner.id, original.owner.epoch, now as i64],
                    |r| r.get(0),
                )?;
                if original.owner != batch.owner && live {
                    return Err(StoreError::new(ErrorKind::OwnedElsewhere, "The source window is still saving these changes."));
                }
            }
            tx.execute("INSERT OR IGNORE INTO cancelled_operations(id) VALUES(?1)", [id])?;
            tx.execute("DELETE FROM pending WHERE id=?1", [id])?;
        }
        let (mut guards, mut released) = (Vec::new(), Vec::new());
        for write in &batch.writes {
            if write.create && write.claim {
                guards.push((write.id.clone(), ownership.acquire(&write.id, &batch.owner)?));
            }
            let generations = apply_write(tx, write, &batch.owner, now)?;
            if write.delete || (!write.create && header(tx, &write.id)?.claim.is_none()) {
                released.push((write.id.clone(), write.fence));
            }
            result.items.push((write.id.clone(), generations));
        }
        if !batch.pin_workspaces.is_empty() {
            let pins = tx.query_row("SELECT workspace_ids FROM workspace_switcher WHERE id=1", [], |row| row.get::<_, String>(0)).optional()?
                .and_then(|s| serde_json::from_str(&s).ok()).and_then(manager::readable_ids);
            let pins = with_created_pins(pins, &batch.pin_workspaces)?;
            tx.execute("INSERT INTO workspace_switcher(id,workspace_ids) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET workspace_ids=excluded.workspace_ids", [serde_json::to_string(&pins)?])?;
        }
        for (key, id) in &batch.bindings {
            if let Some(id) = id {
                let row = header(tx, id)?;
                check_binding(row.kind == "workspace", row.claim.as_ref(), &batch.owner, now)?;
                tx.execute("INSERT INTO bindings(key,item_id) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET item_id=excluded.item_id", params![key, id])?;
            } else {
                tx.execute("DELETE FROM bindings WHERE key=?1", [key])?;
            }
        }
        let current = if batch.editing_json.is_some() { read_editing(tx)? } else { None };
        if let Some((editing, generation)) = merge_editing(current.as_deref(), batch)? {
            write_editing(tx, &editing)?;
            result.editing_generation = Some(generation);
        }
        tx.execute(
            "INSERT INTO receipts(id,hash,receipt,owner,epoch,acknowledged) VALUES(?1,?2,?3,?4,?5,?6)",
            params![batch.operation_id, hash, serde_json::to_string(&result)?, batch.owner.id, batch.owner.epoch, i32::from(acknowledged)],
        )?;
        Ok((result, guards, released))
    }
    pub fn commit(&mut self, batch: CommitBatch) -> Result<CommitReceipt> {
        let encoded = batch.encoded()?;
        let hash = content_id(encoded.as_bytes());
        if is_cancelled(&self.connection, &batch.operation_id)? { return Err(recovered_elsewhere()); }
        if let Some(original) = check_existing_result(receipt(&self.connection, &batch.operation_id)?, &hash, "An operation ID cannot be reused for a different change.")? {
            return Ok(original);
        }
        validate_payload(&batch, |id| component(&self.connection, id))?;
        record_pending(&self.connection, "pending", &batch.operation_id, &hash, &encoded)?;
        let now = self.clock.now_ms();
        let mut tx = self.connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.ownership.reconcile(&tx, now)?;
        if is_cancelled(&tx, &batch.operation_id)? {
            tx.execute("DELETE FROM pending WHERE id=?1 AND hash=?2", params![&batch.operation_id, &hash])?;
            tx.commit()?;
            return Err(recovered_elsewhere());
        }
        if let Some(original) = check_existing_result(receipt(&tx, &batch.operation_id)?, &hash, "Conflicting operation receipt.")? {
            return Ok(original);
        }
        let outcome = {
            let mut sp = tx.savepoint()?;
            match Self::apply_batch_in_tx(&self.ownership, &sp, &batch, &hash, now, false) {
                Ok(applied) => {
                    sp.commit()?;
                    Ok(applied)
                }
                Err(error) => {
                    sp.rollback()?;
                    Err(error)
                }
            }
        };
        match outcome {
            Ok((result, guards, released)) => {
                tx.commit()?;
                for (id, guard) in guards { self.ownership.publish(&id, &batch.owner, 1, guard); }
                for (id, fence) in released { self.ownership.release(&id, &batch.owner, fence); }
                Ok(result)
            }
            Err(error) => {
                if is_deterministic_refusal(&error.kind) {
                    tx.execute("DELETE FROM pending WHERE id=?1 AND hash=?2", params![&batch.operation_id, &hash])?;
                    tx.commit()?;
                }
                Err(error)
            }
        }
    }
    pub fn apply_op(&mut self, operation_id: String, owner: Owner, op: StructuralOp, now: u64) -> Result<StructuralOpResult> {
        if operation_id.is_empty() || operation_id.len() > 128 { return Err(StoreError::invalid("Invalid operation ID.")); }
        let hash = op_payload_hash(&owner, &op)?;
        ensure_op_tables(&self.connection)?;
        if let Some(original) = check_existing_result(op_result(&self.connection, &operation_id)?, &hash, "An operation ID cannot be reused for a different change.")? {
            return Ok(original);
        }
        let encoded = serde_json::to_string(&PendingStructuralOp { operation_id: operation_id.clone(), owner: owner.clone(), op: op.clone(), now })?;
        record_pending(&self.connection, "pending_ops", &operation_id, &hash, &encoded)?;
        let outcome = self.apply_op_tx(&operation_id, &owner, &op, &hash);
        if let Err(error) = &outcome && is_deterministic_refusal(&error.kind) {
            let _ = self.connection.execute("DELETE FROM pending_ops WHERE id=?1", [&operation_id]);
        }
        outcome
    }
    fn apply_op_tx(&mut self, operation_id: &str, _owner: &Owner, op: &StructuralOp, hash: &str) -> Result<StructuralOpResult> {
        let tx_now = self.clock.now_ms();
        let tx = self.connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.ownership.reconcile(&tx, tx_now)?;
        if let Some(original) = check_existing_result(op_result(&tx, operation_id)?, hash, "Conflicting operation receipt.")? {
            tx.execute("DELETE FROM pending_ops WHERE id=?1", [operation_id])?;
            tx.commit()?;
            return Ok(original);
        }
        let result = match op {
            StructuralOp::Brush { .. } => {
                let (next_editing, _, result) = apply_structural_editing_op(read_editing(&tx)?.as_deref(), op)?;
                if let Some(editing) = next_editing { write_editing(&tx, &editing)?; }
                result
            }
        };
        tx.execute("INSERT INTO op_results(id,hash,result,recorded_at_ms) VALUES(?1,?2,?3,?4)", params![operation_id, hash, serde_json::to_string(&result)?, tx_now as i64])?;
        tx.execute("DELETE FROM pending_ops WHERE id=?1", [operation_id])?;
        prune_op_results(&tx, tx_now)?;
        tx.commit()?;
        Ok(result)
    }
    fn export_package(&mut self, id: Option<String>, entity: Option<Entity>, platform: layer_ui::Platform, language: layer_ui::UiLanguage) -> Result<StoreResponse> {
        let tx = self.connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let entity = match (id, entity) {
            (Some(id), _) => item(&tx, &id)?,
            (None, Some(entity)) => entity,
            (None, None) => return Err(StoreError::invalid("Missing item to export.")),
        };
        let exported = apply_export_package(read_editing(&tx)?.as_deref(), entity, platform, language)?;
        if let Some(editing) = exported.editing { write_editing(&tx, &editing)?; }
        tx.commit()?;
        Ok(StoreResponse::ExportedPackage { name: exported.name, kind: exported.kind, bytes: exported.bytes, editing_generation: exported.editing_generation })
    }
    #[allow(clippy::too_many_arguments)]
    fn import_package(&mut self, operation_id: String, owner: Owner, payload: ImportPayload, expected: PackageKind, now: u64, language: layer_ui::UiLanguage, bind_window: bool) -> Result<StoreResponse> {
        let bytes = read_import_bytes(payload)?;
        let tx_now = self.clock.now_ms();
        let tx = self.connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.ownership.reconcile(&tx, tx_now)?;
        let (batch, id, notes) = prepare_import_batch(read_editing(&tx)?.as_deref(), &bytes, operation_id, &owner, expected, now, language, bind_window)?;
        let hash = content_id(batch.encoded()?.as_bytes());
        let (_, guards, _) = Self::apply_batch_in_tx(&self.ownership, &tx, &batch, &hash, tx_now, true)?;
        let stored = if bind_window { Some(Box::new(load(&tx, &id)?)) } else { None };
        tx.commit()?;
        for (item_id, guard) in guards { self.ownership.publish(&item_id, &owner, 1, guard); }
        Ok(StoreResponse::ImportedPackage { stored, id, notes })
    }
}
fn insert_components(tx: &Connection, components: &std::collections::BTreeMap<String, String>) -> Result<()> {
    for (id, json) in components {
        tx.execute("INSERT INTO components(id,json) VALUES(?1,?2) ON CONFLICT(id) DO NOTHING", params![id, json])?;
    }
    Ok(())
}
fn is_cancelled(connection: &Connection, id: &str) -> Result<bool> {
    Ok(connection.query_row("SELECT EXISTS(SELECT 1 FROM cancelled_operations WHERE id=?1)", [id], |r| r.get(0))?)
}
fn read_editing(connection: &Connection) -> Result<Option<String>> {
    Ok(connection.query_row("SELECT json FROM editing WHERE id=1", [], |r| r.get(0)).optional()?)
}
fn write_editing(connection: &Connection, json: &str) -> Result<()> {
    connection.execute("INSERT INTO editing(id,json) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET json=excluded.json", [json])?;
    Ok(())
}
fn check_existing_result<T>(existing: Option<(String, T)>, hash: &str, msg: &str) -> Result<Option<T>> {
    match existing {
        Some((original_hash, original)) if original_hash == hash => Ok(Some(original)),
        Some(_) => Err(StoreError::invalid(msg)),
        None => Ok(None),
    }
}
fn record_pending(connection: &Connection, table: &str, id: &str, hash: &str, payload: &str) -> Result<()> {
    connection.execute(&format!("INSERT INTO {table}(id,hash,payload) VALUES(?1,?2,?3) ON CONFLICT(id) DO NOTHING"), params![id, hash, payload])?;
    let saved_hash: String = connection.query_row(&format!("SELECT hash FROM {table} WHERE id=?1"), [id], |r| r.get(0))?;
    if saved_hash != hash { return Err(StoreError::invalid("An operation ID is already bound to another payload.")); }
    Ok(())
}
pub(crate) fn install_newest_copy(path: &Path) -> Result<bool> {
    snapshots::install(path)
}
fn harden(connection: &Connection) -> Result<()> {
    use rusqlite::{config::DbConfig, limits::Limit};
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
    connection.set_limit(Limit::SQLITE_LIMIT_LENGTH, MAX_ROW_BYTES as i32)?;
    connection.set_limit(Limit::SQLITE_LIMIT_SQL_LENGTH, 64 * 1024)?;
    Ok(())
}
fn table_names(connection: &Connection) -> Result<Vec<String>> {
    Ok(connection
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}
fn create_schema(connection: &Connection) -> Result<()> {
    connection.execute_batch("CREATE TABLE items (
        id TEXT PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL, name_key TEXT NOT NULL,
        metadata TEXT NOT NULL, content TEXT NOT NULL, working TEXT,
        metadata_generation TEXT NOT NULL, layout_generation TEXT NOT NULL, working_generation TEXT NOT NULL,
        builtin INTEGER NOT NULL,
        fence TEXT NOT NULL DEFAULT '0', owner TEXT, epoch TEXT, lease_until TEXT);
        CREATE UNIQUE INDEX item_names ON items(kind,name_key);
        CREATE TABLE components (id TEXT PRIMARY KEY, json TEXT NOT NULL);
        CREATE TABLE receipts (id TEXT PRIMARY KEY, hash TEXT NOT NULL, receipt TEXT NOT NULL,
            owner TEXT NOT NULL, epoch TEXT NOT NULL, acknowledged INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE pending (id TEXT PRIMARY KEY, hash TEXT NOT NULL, payload TEXT NOT NULL);
        CREATE TABLE bindings (key TEXT PRIMARY KEY, item_id TEXT NOT NULL);
        CREATE TABLE tombstones (id TEXT PRIMARY KEY, fence TEXT NOT NULL);
        CREATE TABLE cancelled_operations (id TEXT PRIMARY KEY);
        CREATE TABLE workspace_switcher (id INTEGER PRIMARY KEY CHECK(id=1), workspace_ids TEXT NOT NULL);
        CREATE TABLE workspace_order (id INTEGER PRIMARY KEY CHECK(id=1), workspace_ids TEXT NOT NULL);
        CREATE TABLE editing (id INTEGER PRIMARY KEY CHECK(id=1), json TEXT NOT NULL);
        CREATE TABLE op_results (id TEXT PRIMARY KEY, hash TEXT NOT NULL, result TEXT NOT NULL, recorded_at_ms INTEGER NOT NULL);
        CREATE TABLE pending_ops (id TEXT PRIMARY KEY, hash TEXT NOT NULL, payload TEXT NOT NULL);")?;
    connection.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(())
}
fn table_exists(connection: &Connection, name: &str) -> Result<bool> {
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [name],
        |r| r.get(0),
    )?)
}
fn ensure_op_tables(connection: &Connection) -> Result<()> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS op_results (id TEXT PRIMARY KEY, hash TEXT NOT NULL, result TEXT NOT NULL, recorded_at_ms INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS pending_ops (id TEXT PRIMARY KEY, hash TEXT NOT NULL, payload TEXT NOT NULL);",
    )?;
    Ok(())
}
fn op_result(connection: &Connection, id: &str) -> Result<Option<(String, StructuralOpResult)>> {
    connection
        .query_row("SELECT hash,result FROM op_results WHERE id=?1", [id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .optional()?
        .map(|(hash, text)| Ok((hash, serde_json::from_str(&text)?)))
        .transpose()
}
pub(super) fn prune_op_results(connection: &Connection, now: u64) -> Result<()> {
    let cutoff = now.saturating_sub(OP_RESULT_MAX_AGE_MS) as i64;
    connection.execute("DELETE FROM op_results WHERE recorded_at_ms < ?1", [cutoff])?;
    connection.execute(
        "DELETE FROM op_results WHERE id IN (SELECT id FROM op_results ORDER BY recorded_at_ms DESC, rowid DESC LIMIT -1 OFFSET ?1)",
        [OP_RESULT_MAX_COUNT as i64],
    )?;
    Ok(())
}
struct Header {
    metadata: String,
    kind: String,
    generations: Generations,
    fence: u64,
    claim: Option<Claim>,
}
fn header(connection: &Connection, id: &str) -> Result<Header> {
    let row = connection.query_row("SELECT metadata,kind,metadata_generation,layout_generation,working_generation,fence,owner,epoch,lease_until FROM items WHERE id=?1", [id], |r| Ok((
        r.get::<_, String>(0)?,r.get::<_, String>(1)?,
        r.get::<_, String>(2)?,r.get::<_, String>(3)?,r.get::<_, String>(4)?,r.get::<_, String>(5)?,
        r.get::<_, Option<String>>(6)?,r.get::<_, Option<String>>(7)?,r.get::<_, Option<String>>(8)?,
    ))).optional()?.ok_or_else(not_found)?;
    let fence = parse_counter(&row.5)?;
    let claim = match (row.6, row.7, row.8) {
        (Some(id), Some(epoch), Some(until)) => Some(Claim {
            owner: Owner { id, epoch },
            fence,
            expires_at_ms: parse_counter(&until)?,
        }),
        (None, None, None) => None,
        _ => return Err(StoreError::invalid("Invalid workspace ownership record.")),
    };
    Ok(Header {
        metadata: row.0,
        kind: row.1,
        generations: Generations {
            metadata: parse_counter(&row.2)?,
            layout: parse_counter(&row.3)?,
            working: parse_counter(&row.4)?,
        },
        fence,
        claim,
    })
}
fn component(connection: &Connection, id: &str) -> Result<String> {
    connection
        .query_row("SELECT json FROM components WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .optional()?
        .ok_or_else(missing_resource)
}
fn stored(connection: &Connection, id: &str) -> Result<(Header, String, Option<serde_json::Value>)> {
    let row = header(connection, id)?;
    let (content, working): (String, Option<String>) =
        connection.query_row("SELECT content,working FROM items WHERE id=?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    Ok((row, content, working.and_then(|working| serde_json::from_str(&working).ok())))
}
fn load(connection: &Connection, id: &str) -> Result<StoredEntity> {
    let (row, content, working) = stored(connection, id)?;
    StoredEntity::read(id.into(), serde_json::from_str(&row.metadata)?, &content, working, row.generations, row.claim, |id| component(connection, id))
}
fn item(connection: &Connection, id: &str) -> Result<Entity> {
    let (row, content, working) = stored(connection, id)?;
    Entity::read(id.into(), serde_json::from_str(&row.metadata)?, &content, working, |id| component(connection, id))
}
fn workspace_content(connection: &Connection, id: &str) -> Result<StoredWorkspace> {
    let content: String = connection
        .query_row("SELECT content FROM items WHERE id=?1", [id], |r| r.get(0))
        .optional()?
        .ok_or_else(not_found)?;
    StoredWorkspace::parse(&content)
}
fn receipt(connection: &Connection, id: &str) -> Result<Option<(String, CommitReceipt)>> {
    connection
        .query_row("SELECT hash,receipt FROM receipts WHERE id=?1", [id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .optional()?
        .map(|(hash, text)| Ok((hash, serde_json::from_str(&text)?)))
        .transpose()
}
fn apply_write(
    connection: &Connection,
    write: &PreparedWrite,
    owner: &Owner,
    now: u64,
) -> Result<Generations> {
    if write.create {
        let metadata = write
            .metadata
            .as_ref()
            .ok_or_else(|| StoreError::invalid("A new item needs metadata."))?;
        let content = write
            .content_json
            .as_ref()
            .ok_or_else(|| StoreError::invalid("A new item needs content."))?;
        let exists: bool = connection.query_row("SELECT EXISTS(SELECT 1 FROM items WHERE id=?1 UNION SELECT 1 FROM tombstones WHERE id=?1)", [&write.id], |r| r.get(0))?;
        if exists {
            return Err(StoreError::conflict());
        }
        let metadata = resolve_name(connection, metadata.clone(), &write.id, write.name_policy)?;
        let generations = Generations {
            metadata: 1,
            layout: 1,
            working: u64::from(write.working_json.is_some()),
        };
        connection.execute("INSERT INTO items(id,kind,name,name_key,metadata,content,working,metadata_generation,layout_generation,working_generation,builtin,fence,owner,epoch,lease_until) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)", params![
            write.id, metadata.kind.key(), metadata.name, name_key(&metadata.name), serde_json::to_string(&metadata)?, content, write.working_json,
            generations.metadata.to_string(), generations.layout.to_string(), generations.working.to_string(), metadata.builtin,
            if write.claim { "1" } else { "0" }, write.claim.then_some(&owner.id), write.claim.then_some(&owner.epoch), write.claim.then(|| now.saturating_add(OWNER_LEASE_MS).to_string()),
        ])?;
        return Ok(generations);
    }
    let row = header(connection, &write.id)?;
    check_claim(row.claim.as_ref(), owner, write.fence, now)?;
    check_update(
        &serde_json::from_str(&row.metadata)?,
        row.generations,
        write,
    )?;
    if write.delete {
        remove(connection, &write.id, row.fence)?;
        return Ok(row.generations);
    }
    let mut generations = row.generations;
    if let Some(metadata) = &write.metadata {
        let metadata = resolve_name(connection, metadata.clone(), &write.id, write.name_policy)?;
        generations.metadata = advance(generations.metadata)?;
        connection.execute(
            "UPDATE items SET name=?2,name_key=?3,metadata=?4,metadata_generation=?5 WHERE id=?1",
            params![
                write.id,
                metadata.name,
                name_key(&metadata.name),
                serde_json::to_string(&metadata)?,
                generations.metadata.to_string()
            ],
        )?;
    }
    if let Some(content) = &write.content_json {
        generations.layout = advance(generations.layout)?;
        connection.execute(
            "UPDATE items SET content=?2,layout_generation=?3 WHERE id=?1",
            params![write.id, content, generations.layout.to_string()],
        )?;
    }
    if let Some(layout) = &write.layout_json {
        let mut content = workspace_content(connection, &write.id)?;
        content.apply(StoredHistory::parse(layout)?)?;
        generations.layout = advance(generations.layout)?;
        connection.execute(
            "UPDATE items SET content=?2,layout_generation=?3 WHERE id=?1",
            params![write.id, content.encode()?, generations.layout.to_string()],
        )?;
    }
    if let Some(working) = &write.working_json {
        generations.working = advance(generations.working)?;
        connection.execute(
            "UPDATE items SET working=?2,working_generation=?3 WHERE id=?1",
            params![write.id, working, generations.working.to_string()],
        )?;
    }
    Ok(generations)
}
fn remove(connection: &Connection, id: &str, fence: u64) -> Result<()> {
    connection.execute("INSERT INTO tombstones(id,fence) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET fence=excluded.fence",params![id,advance(fence)?.to_string()])?;
    connection.execute("DELETE FROM bindings WHERE item_id=?1", [id])?;
    connection.execute("DELETE FROM items WHERE id=?1", [id])?;
    Ok(())
}
fn resolve_name(
    connection: &Connection,
    metadata: Metadata,
    id: &str,
    policy: NamePolicy,
) -> Result<Metadata> {
    let kind = metadata.kind.key();
    apply_name_policy(metadata, policy, |key| {
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM items WHERE kind=?1 AND name_key=?2 AND id!=?3)",
            params![kind, key, id],
            |r| r.get(0),
        )?)
    })
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;

#[path = "sqlite_maintenance.rs"]
mod maintenance;

#[path = "sqlite_snapshots.rs"]
mod snapshots;
