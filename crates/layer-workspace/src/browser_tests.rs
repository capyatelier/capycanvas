use crate::test_support::*;
use crate::*;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
fn normalize(result: Result<StoreResponse, StoreError>) -> serde_json::Value {
    let result = result.map(|mut r| {
        match &mut r {
            StoreResponse::List(items) => items.sort_by(|a, b| a.id.cmp(&b.id)),
            StoreResponse::Pending(items) => {
                items.sort_by(|a, b| a.operation_id.cmp(&b.operation_id))
            }
            _ => {}
        }
        r
    });
    match result {
        Ok(r) => {
            let mut reply = serde_json::json!({"ok":r});
            open_recipes(&mut reply);
            reply
        }
        Err(e) => serde_json::json!({"error":e.kind}),
    }
}
fn open_recipes(value: &mut serde_json::Value) {
    use serde_json::Value;
    match value {
        Value::Array(items) => items.iter_mut().for_each(open_recipes),
        Value::Object(members) => for (key, value) in members {
            if let (Value::String(text), "recipe") = (&mut *value, key.as_str()) {
                let mut recipe: Value = serde_json::from_str(text).unwrap();
                recipe["id"] = Value::Null;
                *value = recipe;
            }
            open_recipes(value);
        },
        _ => {}
    }
}
#[test]
fn browser_claims_of_closed_documents_are_released_without_waiting_for_the_lease() {
    let mut browser = BrowserDatabase::default();
    let closed = Owner::fresh();
    let reopened = Owner::fresh();
    let entity = workspace("Browser lock");
    let id = entity.id.clone();
    let batch = CommitBatch::prepare(closed.clone(), vec![create(entity)]).unwrap();
    browser
        .execute(StoreRequest::Commit { batch }, 1000)
        .unwrap();
    let claim = StoreRequest::Claim {
        id: id.clone(),
        owner: reopened.clone(),
    };
    assert!(!browser.release_unlocked(std::slice::from_ref(&closed.id), 1001));
    assert!(
        !browser.release_unlocked(&[], 999),
        "A claim made after the lock query stays"
    );
    assert_eq!(
        browser.execute(claim.clone(), 1002).unwrap_err().kind,
        ErrorKind::OwnedElsewhere
    );
    assert!(browser.release_unlocked(std::slice::from_ref(&reopened.id), 1001));
    let StoreResponse::Entity(successor) = browser.execute(claim, 1002).unwrap() else {
        panic!()
    };
    assert_eq!(successor.claim.as_ref().unwrap().owner, reopened);
    assert_eq!(successor.claim.as_ref().unwrap().fence, 2);
    assert_eq!(
        browser
            .execute(
                StoreRequest::Renew {
                    id,
                    owner: closed,
                    fence: "1".into()
                },
                1003
            )
            .unwrap_err()
            .kind,
        ErrorKind::Conflict
    );
}
#[test]
fn browser_leases_still_expire_and_fence_stale_writers() {
    let mut browser = BrowserDatabase::default();
    let owner = Owner::fresh();
    let other = Owner::fresh();
    let entity = workspace("Browser lease");
    let id = entity.id.clone();
    let batch = CommitBatch::prepare(owner.clone(), vec![create(entity)]).unwrap();
    browser
        .execute(StoreRequest::Commit { batch }, 1000)
        .unwrap();
    let request = StoreRequest::Claim {
        id: id.clone(),
        owner: other.clone(),
    };
    assert_eq!(
        browser.execute(request.clone(), 1001).unwrap_err().kind,
        ErrorKind::OwnedElsewhere
    );
    let StoreResponse::Entity(successor) = browser.execute(request, 1000 + OWNER_LEASE_MS).unwrap()
    else {
        panic!()
    };
    assert_eq!(successor.claim.as_ref().unwrap().fence, 2);
    assert_eq!(
        browser
            .execute(
                StoreRequest::Renew {
                    id: id.clone(),
                    owner: owner.clone(),
                    fence: "1".into()
                },
                1000 + OWNER_LEASE_MS
            )
            .unwrap_err()
            .kind,
        ErrorKind::Conflict
    );
    browser
        .execute(
            StoreRequest::Release {
                id: id.clone(),
                owner,
                fence: "1".into(),
            },
            1000 + OWNER_LEASE_MS,
        )
        .unwrap();
    let StoreResponse::Entity(current) = browser
        .execute(StoreRequest::Load { id }, 1000 + OWNER_LEASE_MS)
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(current.claim, successor.claim);
}

#[test]
fn browser_transactions_match_sqlite_contract() {
    let directory = temp_dir("browser-contract");
    let clock = Arc::new(TestClock(AtomicU64::new(1000)));
    let mut sqlite = SqliteStore::with_clock(&directory.join("db.sqlite3"), clock.clone()).unwrap();
    let mut browser = BrowserDatabase::default();
    let mut fixture = Vec::new();
    let mut execute = |request: StoreRequest, now: u64| {
        clock.0.store(now, Ordering::SeqCst);
        let expected = normalize(sqlite.handle(request.clone()));
        let result = match &request {
            StoreRequest::Commit { batch } => browser
                .prepare_delivery(batch)
                .and_then(|()| browser.execute(request.clone(), now)),
            StoreRequest::ApplyOp { operation_id, owner, op, now: op_now } => browser
                .prepare_op_delivery(operation_id, owner, op, *op_now)
                .and_then(|()| browser.execute(request.clone(), now)),
            _ => browser.execute(request.clone(), now),
        };
        assert_eq!(normalize(result), expected, "{request:?}");
        fixture.push(serde_json::json!({"request":request,"now":now,"expected":expected}));
        expected
    };
    let owner = Owner::fresh();
    let other = Owner::fresh();
    let first = workspace("Drawing");
    let second = workspace("Painting");
    let create = |entity: Entity, claim| Mutation::Create {
        entity,
        claim,
        name_policy: NamePolicy::Exact,
    };
    let mut batch = CommitBatch::prepare(
        owner.clone(),
        vec![create(first.clone(), true), create(second.clone(), false)],
    )
    .unwrap();
    let mut editing = layer_ui::EditingState::default();
    editing.tools.set_override(editing.preset, "size", 91., &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
    batch.editing_json = Some(serde_json::to_string(&editing).unwrap());
    let request = StoreRequest::Commit { batch: batch.clone() };
    let decoded: StoreRequest = serde_json::from_str(&serde_json::to_string(&request).unwrap()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), serde_json::to_value(request).unwrap());
    batch
        .bindings
        .push(("last_workspace".into(), Some(first.id.clone())));
    execute(
        StoreRequest::Commit {
            batch: batch.clone(),
        },
        1000,
    );
    execute(
        StoreRequest::Commit {
            batch: batch.clone(),
        },
        1001,
    );
    execute(StoreRequest::Editing {language:layer_ui::UiLanguage::English}, 1001);
    let mut later = layer_ui::EditingState::default();
    later.colors.set_rgba([0.4,0.2,0.7,1.]).unwrap();
    let mut colour_save = CommitBatch::prepare(other.clone(), vec![]).unwrap();
    colour_save.editing_json = Some(serde_json::to_string(&later).unwrap());
    colour_save.editing_fields = Some(vec!["/colors".into()]);
    execute(StoreRequest::Commit {batch:colour_save.clone()}, 1002);
    editing.colors = later.colors;
    let stored = execute(StoreRequest::Editing {language:layer_ui::UiLanguage::English}, 1002);
    assert_eq!(serde_json::from_value::<layer_ui::EditingState>(stored["ok"]["value"]["state"].clone()).unwrap(), editing);
    later = editing.clone();
    later.colors.set_rgba([0.7,0.1,0.3,1.]).unwrap();
    let mut newer = CommitBatch::prepare(owner.clone(), vec![]).unwrap();
    newer.editing_json = Some(serde_json::to_string(&later).unwrap());
    newer.editing_fields = Some(vec!["/colors".into()]);
    execute(StoreRequest::Commit {batch:newer},1003);
    execute(StoreRequest::Commit {batch:colour_save},1004);
    let stored = execute(StoreRequest::Editing {language:layer_ui::UiLanguage::English},1004);
    assert_eq!(serde_json::from_value::<layer_ui::EditingState>(stored["ok"]["value"]["state"].clone()).unwrap(),later);
    execute(StoreRequest::List, 1001);
    type PreferenceUpdate = fn(Option<Vec<String>>, Vec<String>) -> StoreRequest;
    for (read, update, ids, replacements) in [
        (StoreRequest::WorkspaceOrder,
            (|expected, ids| StoreRequest::UpdateWorkspaceOrder { expected, ids }) as PreferenceUpdate,
            vec![first.id.clone(), second.id.clone()],
            vec![vec!["missing".into()], vec![second.id.clone(), first.id.clone()]]),
        (StoreRequest::Switcher,
            (|expected, ids| StoreRequest::UpdateSwitcher { expected, ids }) as PreferenceUpdate,
            vec![second.id.clone(), first.id.clone()], vec![vec![]]),
    ] {
        execute(read.clone(), 1001);
        for (expected, replacement) in [
            (None, ids.clone()), (None, ids.clone()), (None, vec![]),
            (Some(ids.clone()), vec![first.id.clone(), first.id.clone()]),
        ].into_iter().chain(replacements.into_iter().map(|ids2| (Some(ids.clone()), ids2))) {
            execute(update(expected, replacement), 1001);
        }
        execute(read, 1001);
    }
    execute(
        StoreRequest::Load {
            id: first.id.clone(),
        },
        1001,
    );
    execute(
        StoreRequest::Receipt {
            operation_id: batch.operation_id.clone(),
        },
        1001,
    );
    execute(StoreRequest::Pending, 1001);
    execute(
        StoreRequest::Acknowledge {
            operation_id: batch.operation_id.clone(),
        },
        1001,
    );
    execute(StoreRequest::Pending, 1001);
    execute(
        StoreRequest::Binding {
            key: "last_workspace".into(),
        },
        1001,
    );
    // Operation identity binds immutable content, including bindings.
    batch.bindings.clear();
    execute(StoreRequest::Commit { batch }, 1002);
    execute(
        StoreRequest::Claim {
            id: first.id.clone(),
            owner: other.clone(),
        },
        1002,
    );
    execute(
        StoreRequest::Release {
            id: first.id.clone(),
            owner: other.clone(),
            fence: "1".into(),
        },
        1002,
    );
    execute(
        StoreRequest::Renew {
            id: first.id.clone(),
            owner: owner.clone(),
            fence: "1".into(),
        },
        1002,
    );
    let generations = Generations {
        metadata: 1,
        layout: 1,
        working: 1,
    };
    let update = |metadata, working| Mutation::Update {
        id: first.id.clone(),
        generations,
        fence: 1,
        metadata,
        content: None,
        layout: None,
        working,
        name_policy: NamePolicy::Exact,
    };
    let mut working = first.working.clone().unwrap();
    working.zen_mode = true;
    let batch =
        CommitBatch::prepare(owner.clone(), vec![update(None, Some(working.clone()))]).unwrap();
    execute(StoreRequest::Commit { batch }, 1003);
    // Metadata and working generations are independent.
    let mut metadata = first.metadata.clone();
    metadata.name = "Ink".into();
    let batch = CommitBatch::prepare(owner.clone(), vec![update(Some(metadata), None)]).unwrap();
    execute(StoreRequest::Commit { batch }, 1003);
    let fresh = workspace("Should roll back");
    let batch = CommitBatch::prepare(
        owner.clone(),
        vec![
            create(fresh.clone(), false),
            update(None, Some(working.clone())),
        ],
    )
    .unwrap();
    execute(
        StoreRequest::Commit {
            batch: batch.clone(),
        },
        1004,
    );
    execute(
        StoreRequest::Load {
            id: fresh.id.clone(),
        },
        1004,
    );
    let pending = execute(StoreRequest::Pending, 1004);
    assert!(!pending["ok"]["value"].as_array().unwrap().iter().any(|entry| entry["operation_id"] == batch.operation_id));
    // A live native OS lock never expires. Exercise common release/takeover
    // here; browser-only timeout behavior has its own regression below.
    execute(
        StoreRequest::Release {
            id: first.id.clone(),
            owner: owner.clone(),
            fence: "1".into(),
        },
        1004,
    );
    execute(
        StoreRequest::Claim {
            id: first.id.clone(),
            owner: other.clone(),
        },
        32000,
    );
    let stale = CommitBatch::prepare(owner.clone(), vec![update(None, Some(working))]).unwrap();
    let stale_id = stale.operation_id.clone();
    execute(StoreRequest::Commit { batch: stale }, 32000);
    let pending_after_stale = execute(StoreRequest::Pending, 32000);
    assert!(!pending_after_stale["ok"]["value"].as_array().unwrap().iter().any(|entry| entry["operation_id"] == stale_id));
    execute(
        StoreRequest::Select {
            id: first.id.clone(),
            owner: owner.clone(),
            fence: "1".into(),
            last_used_ms: Some(32000),
            keys: vec!["last_workspace".into()],
        },
        32000,
    );
    execute(
        StoreRequest::Release {
            id: first.id.clone(),
            owner,
            fence: "1".into(),
        },
        32000,
    );
    execute(
        StoreRequest::Renew {
            id: first.id.clone(),
            owner: other.clone(),
            fence: "2".into(),
        },
        32001,
    );
    execute(
        StoreRequest::Select {
            id: first.id.clone(),
            owner: other.clone(),
            fence: "2".into(),
            last_used_ms: Some(32001),
            keys: vec!["last_workspace".into()],
        },
        32001,
    );
    execute(
        StoreRequest::Load {
            id: first.id.clone(),
        },
        32001,
    );
    // Pinning shares creation's transaction, rollback and idempotent receipt.
    let third = workspace("Sketching");
    let mut pinned =
        CommitBatch::prepare(other.clone(), vec![create(third.clone(), true)]).unwrap();
    pinned.pin_workspaces.push(third.id.clone());
    let mut failed =
        CommitBatch::prepare(other.clone(), vec![create(third.clone(), true)]).unwrap();
    failed.pin_workspaces.push(third.id.clone());
    failed
        .bindings
        .push(("last_workspace".into(), Some("missing".into())));
    execute(StoreRequest::Commit { batch: failed }, 32002);
    execute(
        StoreRequest::Load {
            id: third.id.clone(),
        },
        32002,
    );
    assert_eq!(
        execute(StoreRequest::Switcher, 32002),
        normalize(Ok(StoreResponse::Switcher(Some(vec![]))))
    );
    execute(
        StoreRequest::Commit {
            batch: pinned.clone(),
        },
        32003,
    );
    execute(
        StoreRequest::Commit {
            batch: pinned.clone(),
        },
        32004,
    );
    assert_eq!(
        execute(StoreRequest::Switcher, 32004),
        normalize(Ok(StoreResponse::Switcher(Some(vec![third.id.clone()]))))
    );
    execute(
        StoreRequest::UpdateSwitcher {
            expected: Some(vec![third.id.clone()]),
            ids: vec![],
        },
        32005,
    );
    execute(StoreRequest::Commit { batch: pinned }, 32006);
    assert_eq!(
        execute(StoreRequest::Switcher, 32006),
        normalize(Ok(StoreResponse::Switcher(Some(vec![]))))
    );
    let mut invalid = CommitBatch::prepare(other.clone(), vec![]).unwrap();
    invalid.pin_workspaces.push(first.id.clone());
    execute(StoreRequest::Commit { batch: invalid }, 32007);
    let delete = |fence| {
        let mutation = Mutation::Delete {
            id: third.id.clone(),
            generations,
            fence,
        };
        CommitBatch::prepare(other.clone(), vec![mutation]).unwrap()
    };
    execute(StoreRequest::Commit { batch: delete(2) }, 32008);
    execute(StoreRequest::Commit { batch: delete(1) }, 32008);
    execute(
        StoreRequest::Load {
            id: third.id.clone(),
        },
        32008,
    );
    let batch = CommitBatch::prepare(other.clone(), vec![create(third, true)]).unwrap();
    execute(StoreRequest::Commit { batch }, 32009);
    let pin_op = StructuralOp::Brush {
        op: Box::new(layer_ui::BrushLibraryOp::SetPin { id: 1, pinned: true }),
        language: layer_ui::UiLanguage::English,
    };
    execute(
        StoreRequest::ApplyOp {
            operation_id: "contract-pin-1".into(),
            owner: other.clone(),
            op: pin_op.clone(),
            now: 32010,
        },
        32010,
    );
    execute(
        StoreRequest::ApplyOp {
            operation_id: "contract-pin-1".into(),
            owner: other.clone(),
            op: pin_op,
            now: 32011,
        },
        32011,
    );
    execute(
        StoreRequest::ApplyOp {
            operation_id: "contract-pin-1".into(),
            owner: other.clone(),
            op: StructuralOp::Brush {
                op: Box::new(layer_ui::BrushLibraryOp::SetPin { id: 2, pinned: true }),
                language: layer_ui::UiLanguage::English,
            },
            now: 32012,
        },
        32012,
    );
    execute(StoreRequest::Tools { language: layer_ui::UiLanguage::English }, 32013);
    execute(StoreRequest::PendingOps, 32013);
    let mut bad_leaf = CommitBatch::prepare(other.clone(), vec![]).unwrap();
    bad_leaf.editing_json = Some(serde_json::to_string(&layer_ui::EditingState::default()).unwrap());
    bad_leaf.editing_fields = Some(vec!["/tools/pins".into()]);
    execute(StoreRequest::Commit { batch: bad_leaf }, 32014);
    let mut whole_leaf = CommitBatch::prepare(other.clone(), vec![]).unwrap();
    whole_leaf.editing_json = Some(serde_json::to_string(&layer_ui::EditingState::default()).unwrap());
    execute(StoreRequest::Commit { batch: whole_leaf }, 32015);

    let gpen = layer_core::DefaultBrushPreset::GPen as u32;
    let dup_reply = execute(
        StoreRequest::ApplyOp {
            operation_id: "contract-dup".into(),
            owner: other.clone(),
            op: StructuralOp::Brush {
                op: Box::new(layer_ui::BrushLibraryOp::DuplicateBrush { id: gpen, save_as_new: false }),
                language: layer_ui::UiLanguage::English,
            },
            now: 32016,
        },
        32016,
    );
    let own_id = dup_reply["ok"]["value"]["value"]["receipt"]["effect"]["value"].as_u64().unwrap() as u32;
    execute(
        StoreRequest::ApplyOp {
            operation_id: "contract-rename".into(),
            owner: other.clone(),
            op: StructuralOp::Brush {
                op: Box::new(layer_ui::BrushLibraryOp::RenameBrush { id: own_id, name: "Contract Mist".into() }),
                language: layer_ui::UiLanguage::English,
            },
            now: 32017,
        },
        32017,
    );
    let new_set_reply = execute(
        StoreRequest::ApplyOp {
            operation_id: "contract-new-set".into(),
            owner: other.clone(),
            op: StructuralOp::Brush {
                op: Box::new(layer_ui::BrushLibraryOp::NewSet { tool: layer_ui::Tool::Brush, library: layer_ui::LibraryKey::Main, keep_tool: false, brushes: Vec::new() }),
                language: layer_ui::UiLanguage::English,
            },
            now: 32018,
        },
        32018,
    );
    let own_set: layer_ui::SetKey = serde_json::from_value(
        new_set_reply["ok"]["value"]["value"]["receipt"]["effect"]["value"][1].clone(),
    )
    .unwrap();
    execute(
        StoreRequest::ApplyOp {
            operation_id: "contract-move".into(),
            owner: other.clone(),
            op: StructuralOp::Brush {
                op: Box::new(layer_ui::BrushLibraryOp::MoveBrushes {
                    ids: vec![own_id],
                    destination: own_set,
                    index: None,
                    family: None,
                }),
                language: layer_ui::UiLanguage::English,
            },
            now: 32019,
        },
        32019,
    );
    let current_ed = execute(StoreRequest::Editing { language: layer_ui::UiLanguage::English }, 32020);
    let mut bad_place_val = current_ed["ok"]["value"]["state"].clone();
    bad_place_val["tools"]["tools"]["pen"] = serde_json::json!(own_id);
    let mut bad_place = CommitBatch::prepare(other.clone(), vec![]).unwrap();
    bad_place.editing_json = Some(bad_place_val.to_string());
    bad_place.editing_fields = Some(vec!["/tools/tools/pen".into()]);
    execute(StoreRequest::Commit { batch: bad_place }, 32020);

    let del_reply = execute(
        StoreRequest::ApplyOp {
            operation_id: "contract-del-brush".into(),
            owner: other.clone(),
            op: StructuralOp::Brush {
                op: Box::new(layer_ui::BrushLibraryOp::DeleteBrush { id: own_id }),
                language: layer_ui::UiLanguage::English,
            },
            now: 32022,
        },
        32022,
    );
    let del_receipt: layer_ui::BrushLibraryReceipt = serde_json::from_value(del_reply["ok"]["value"]["value"]["receipt"].clone()).unwrap();
    let mut tomb_val = current_ed["ok"]["value"]["state"].clone();
    tomb_val["tools"]["overrides"][own_id.to_string()] = serde_json::json!({"spacing": 0.5});
    let mut bad_tomb = CommitBatch::prepare(other.clone(), vec![]).unwrap();
    bad_tomb.editing_json = Some(tomb_val.to_string());
    bad_tomb.editing_fields = Some(vec![format!("/tools/overrides/{own_id}/spacing")]);
    execute(StoreRequest::Commit { batch: bad_tomb }, 32023);

    execute(
        StoreRequest::ApplyOp {
            operation_id: "contract-undo-del".into(),
            owner: other.clone(),
            op: StructuralOp::Brush {
                op: Box::new(layer_ui::BrushLibraryOp::ApplyHistory {
                    redo: false,
                    step_id: 1,
                    label: del_receipt.label.clone(),
                    target_brush: del_receipt.target_brush,
                    target_set: del_receipt.target_set,
                    patch: Box::new(del_receipt.patch.clone()),
                    slot_changes: del_receipt.slot_changes.clone(),
                }),
                language: layer_ui::UiLanguage::English,
            },
            now: 32024,
        },
        32024,
    );
    execute(
        StoreRequest::ApplyOp {
            operation_id: "contract-redo-del".into(),
            owner: other.clone(),
            op: StructuralOp::Brush {
                op: Box::new(layer_ui::BrushLibraryOp::ApplyHistory {
                    redo: true,
                    step_id: 1,
                    label: del_receipt.label,
                    target_brush: del_receipt.target_brush,
                    target_set: del_receipt.target_set,
                    patch: Box::new(del_receipt.patch),
                    slot_changes: del_receipt.slot_changes,
                }),
                language: layer_ui::UiLanguage::English,
            },
            now: 32025,
        },
        32025,
    );
    execute(
        StoreRequest::ApplyOp {
            operation_id: "contract-del-set".into(),
            owner: other.clone(),
            op: StructuralOp::Brush {
                op: Box::new(layer_ui::BrushLibraryOp::DeleteSet { set: own_set, brushes: vec![own_id] }),
                language: layer_ui::UiLanguage::English,
            },
            now: 32026,
        },
        32026,
    );
    execute(
        StoreRequest::ExportPackage {
            operation_id: "contract-export".into(),
            owner: other.clone(),
            id: Some(first.id.clone()),
            entity: None,
            platform: layer_ui::Platform::Gtk,
            language: layer_ui::UiLanguage::English,
            now: 32029,
        },
        32029,
    );
    let bad_path = std::env::temp_dir().join(format!("capy-contract-bad-{}.capyworkspace", new_id()));
    std::fs::write(&bad_path, b"not-a-valid-package").unwrap();
    execute(
        StoreRequest::ImportPackage {
            operation_id: "contract-bad-import".into(),
            owner: other.clone(),
            payload: ImportPayload::Path(bad_path.to_string_lossy().into_owned()),
            expected: PackageKind::WorkspaceBackup,
            now: 32030,
            language: layer_ui::UiLanguage::English,
            bind_window: false,
        },
        32030,
    );
    let _ = std::fs::remove_file(&bad_path);
    let after_retention = 32030 + 8 * 24 * 60 * 60 * 1000;
    execute(StoreRequest::Maintenance { owner: None, clear_older: false }, after_retention);
    execute(
        StoreRequest::ApplyOp {
            operation_id: "contract-pin-1".into(),
            owner: other,
            op: StructuralOp::Brush {
                op: Box::new(layer_ui::BrushLibraryOp::SetPin { id: 2, pinned: true }),
                language: layer_ui::UiLanguage::English,
            },
            now: after_retention + 1,
        },
        after_retention + 1,
    );
    if let Ok(path) = std::env::var("CAPY_STORE_CONTRACT_FIXTURE") {
        std::fs::write(path, serde_json::to_string(&fixture).unwrap()).unwrap();
    }
    drop(sqlite);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn browser_stores_of_older_or_unknown_schemas_count_as_damaged() {
    let mut db = BrowserDatabase::default();
    let batch = CommitBatch::prepare(Owner::fresh(), vec![create(workspace("Older"))]).unwrap();
    db.execute(StoreRequest::Commit { batch }, 1).unwrap();
    let mut encoded: serde_json::Value = serde_json::from_str(&db.encoded().unwrap()).unwrap();
    for schema in [serde_json::json!(SCHEMA_VERSION - 1), serde_json::Value::Null] {
        encoded["schema"] = schema;
        assert_eq!(BrowserDatabase::decode(&encoded.to_string()).err().unwrap().kind, ErrorKind::DamagedStorage);
    }
}

#[test]
fn browser_preserves_newer_schemas_and_exact_large_counters() {
    let owner = Owner::fresh();
    let entity = workspace("Drawing");
    let id = entity.id.clone();
    let mut db = BrowserDatabase::default();
    let batch = CommitBatch::prepare(owner.clone(), vec![create(entity)]).unwrap();
    db.execute(StoreRequest::Commit { batch }, 1).unwrap();
    let mut encoded: serde_json::Value = serde_json::from_str(&db.encoded().unwrap()).unwrap();
    encoded["schema"] = serde_json::json!(999);
    assert_eq!(BrowserDatabase::decode(&encoded.to_string()).err().unwrap().kind, ErrorKind::UnsupportedSchema);
    encoded["schema"] = serde_json::json!(SCHEMA_VERSION);
    encoded["fences"][&id] = serde_json::json!("9007199254740993");
    encoded["items"][&id]["claim"]["fence"] = serde_json::json!("9007199254740993");
    let mut db = BrowserDatabase::decode(&encoded.to_string()).unwrap();
    let StoreResponse::Entity(s) = db
        .execute(StoreRequest::Claim { id, owner }, 100000)
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(s.claim.unwrap().fence, 9007199254740994);
}

#[test]
fn browser_records_that_cannot_be_read_leave_the_rest_of_the_store_readable() {
    let owner = Owner::fresh();
    let (good, bad) = (workspace("Good"), workspace("Bad"));
    let mut db = BrowserDatabase::default();
    let batch = CommitBatch::prepare(owner, vec![create(good.clone()), create(bad.clone())]).unwrap();
    db.execute(StoreRequest::Commit { batch }, 1).unwrap();
    let mut encoded: serde_json::Value = serde_json::from_str(&db.encoded().unwrap()).unwrap();
    encoded["items"][&bad.id]["generations"] = serde_json::json!("newer");
    encoded["future_envelope_field"] = serde_json::json!({"kept": true});
    let mut db = BrowserDatabase::decode(&encoded.to_string()).unwrap();
    let StoreResponse::List(items) = db.execute(StoreRequest::List, 2).unwrap() else { panic!() };
    assert_eq!(items.iter().map(|item| &item.id).collect::<Vec<_>>(), [&good.id]);
}

#[test]
fn a_stored_change_that_cannot_be_read_leaves_the_store_open() {
    let mut db = BrowserDatabase::default();
    let owner = Owner::fresh();
    let batch = CommitBatch::prepare(owner.clone(), vec![create(workspace("Kept"))]).unwrap();
    db.execute(StoreRequest::Commit { batch }, 1).unwrap();
    let pin = |operation_id: &str, id| StoreRequest::ApplyOp {
        operation_id: operation_id.into(),
        owner: owner.clone(),
        op: StructuralOp::Brush {
            op: Box::new(layer_ui::BrushLibraryOp::SetPin { id, pinned: true }),
            language: layer_ui::UiLanguage::English,
        },
        now: 2,
    };
    let applied = normalize(db.execute(pin("first", 1), 2));
    let reopened = db.encoded().unwrap();
    assert_eq!(normalize(BrowserDatabase::decode(&reopened).unwrap().execute(pin("first", 1), 3)), applied);

    let newer = serde_json::json!({"kind": "brush", "value": {"receipt": "newer"}});
    let mut stored: serde_json::Value = serde_json::from_str(&reopened).unwrap();
    stored["op_results"]["first"]["result"] = newer.clone();
    let mut db = BrowserDatabase::decode(&stored.to_string()).unwrap();
    assert!(matches!(db.execute(StoreRequest::List, 3), Ok(StoreResponse::List(items)) if items.len() == 1));
    assert_eq!(db.execute(pin("first", 1), 3).unwrap_err().kind, ErrorKind::InvalidData);
    db.execute(pin("second", 2), 3).unwrap();
    let stored = serde_json::to_value(&db).unwrap();
    assert_eq!(stored["op_results"]["first"]["result"], newer);
    let editing: serde_json::Value = serde_json::from_str(stored["editing"].as_str().unwrap()).unwrap();
    assert_eq!(editing["tools"]["pins"], serde_json::json!([1, 2]));
}

#[test]
fn a_reloaded_document_keeps_its_saved_owner_and_other_documents_start_fresh() {
    let saved = Owner::fresh();
    let text = serde_json::to_string(&saved).unwrap();
    assert_eq!(Owner::reloaded(true, Some(&text)), saved);
    assert_ne!(Owner::reloaded(false, Some(&text)), saved);
    assert_ne!(Owner::reloaded(true, None), saved);
    let unreadable = Owner::reloaded(true, Some(r#"{"id":"kept"}"#));
    assert_ne!(unreadable.id, "kept");
}
