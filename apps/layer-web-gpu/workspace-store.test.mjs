import assert from "node:assert/strict";
import {readFile} from "node:fs/promises";

// Rust generates the same operation stream against SQLite and BrowserDatabase.
// Run it again here through actual IndexedDB transaction completion callbacks.
export async function checkWorkspaceStore({evaluate}) {
  const fixtures = JSON.parse(await readFile(process.env.CAPY_STORE_CONTRACT_FIXTURE || "/tmp/capy-workspace-store-contract.json", "utf8"));
  const result = await evaluate(`(async () => {
    const resources = performance.getEntriesByType('resource').map(r => r.name);
    const glue = await import(resources.find(n => /layer_web_gpu\\.[a-f0-9]+\\.js$/.test(n)) || './pkg/layer_web_gpu.js');
    const {createWorkspaceStore} = await import(resources.find(n => /workspace-store\\.[a-f0-9]+\\.js$/.test(n)) || './workspace-store.js');
    const name = 'capycanvas.contract.' + crypto.randomUUID();
    let now = 1000;
    const reduce = (snapshot, request, pending, _now, _live, _at, compatibility, decode, bytes) => glue.workspace_database(snapshot, request, pending, now, undefined, 0, compatibility, decode, bytes);
    const store = createWorkspaceStore(reduce, {name});
    const normalize = reply => {
      if (reply.type === 'list') reply.value.sort((a,b) => a.id.localeCompare(b.id));
      if (reply.type === 'pending') reply.value.sort((a,b) => a.operation_id.localeCompare(b.operation_id));
      return {ok:reply};
    };
    const results = [];
    try {
      for (const fixture of ${JSON.stringify(fixtures)}) {
        now = fixture.now;
        const req = fixture.request.type === 'import_package' && fixture.request.payload?.kind === 'bytes'
          ? { header: JSON.stringify({ ...fixture.request, payload: undefined }), bytes: new Uint8Array(fixture.request.payload.value) }
          : JSON.stringify(fixture.request);
        try { results.push(normalize(JSON.parse(await store.execute(req)))); }
        catch (e) { results.push({error:JSON.parse(e).kind}); }
      }
      // A cached read must still reject an invalid pending-delivery request.
      glue.workspace_database(undefined, '{"type":"list"}', false, now);
      let invalidPending;
      try { glue.workspace_database(undefined, '{"type":"list"}', true, now); }
      catch(e) { invalidPending=JSON.parse(e).kind; }
      // Successful individual requests do not acknowledge a transaction that
      // subsequently aborts. The previous database bytes must remain intact.
      let abortNext = true;
      const aborted = createWorkspaceStore((...args) => {
        const result = reduce(...args);
        if (abortNext && JSON.parse(args[1]).type === 'release') { abortNext = false; throw JSON.stringify({kind:'failed_write',message:'Injected abort after validation'}); }
        return result;
      }, {name});
      const first = ${JSON.stringify(fixtures[0].request.batch)};
      const list = await store.execute('{"type":"list"}');
      let abortError;
      try { await aborted.execute(JSON.stringify({type:'release', id:first.writes[0].id, owner:first.owner, fence:'1'})); }
      catch (e) { abortError = JSON.parse(e).kind; }
      const unchanged = list === await store.execute('{"type":"list"}');
      aborted.close();
      // Version upgrades close existing connections; a newer database must not
      // be recreated or silently replaced by this adapter.
      store.close();
      await new Promise((resolve,reject) => { const r=indexedDB.open(name,2); r.onsuccess=()=>{r.result.close();resolve();};r.onerror=()=>reject(r.error); });
      let upgradeError;
      try { await store.execute('{"type":"list"}'); } catch(e) { upgradeError = JSON.parse(e).kind; }
      const unavailable = createWorkspaceStore(reduce, {indexedDB:{open(){throw new DOMException('Storage disabled','SecurityError');}}});
      let unavailableError; try { await unavailable.execute('{"type":"list"}'); } catch(e) { unavailableError=JSON.parse(e).kind; }
      const quota = createWorkspaceStore(reduce, {indexedDB:{open(){throw new DOMException('Storage is full','QuotaExceededError');}}});
      let quotaError; try { await quota.execute('{"type":"list"}'); } catch(e) { quotaError=JSON.parse(e).kind; }
      return {results, invalidPending, abortError, unchanged, upgradeError, unavailableError, quotaError};
    } finally { store.close(); indexedDB.deleteDatabase(name); }
  })().catch(e=>{throw new Error(typeof e==='string'?e:(e?.stack||String(e)));})`);
  // Native serde_json::Value expands f32 to f64; direct Wasm JSON uses the
  // shortest f32 spelling. Compare the typed float values, retaining exact
  // string counters/fences and integer identities.
  const floats = value => JSON.parse(JSON.stringify(value, (_, v) => typeof v === "number" && !Number.isInteger(v) ? Math.fround(v) : v));
  assert.deepEqual(floats(result.results), floats(fixtures.map(f=>f.expected)));
  assert.equal(result.invalidPending, "invalid_data");
  assert.equal(result.abortError, "failed_write"); assert.ok(result.unchanged);
  assert.equal(result.upgradeError, "unsupported_schema");
  assert.equal(result.unavailableError, "unavailable"); assert.equal(result.quotaError, "storage_full");
  console.log(`PASS: ${fixtures.length} IndexedDB/SQLite contract cases, aborted transaction, newer database, unavailable storage and quota errors`);
  await checkBrushLibraryIndexedDb(evaluate, fixtures[0].request);
  const snapshotCommit = structuredClone(fixtures[0].request);
  delete snapshotCommit.batch.editing_json;
  delete snapshotCommit.batch.editing_fields;
  await checkWorkspaceSnapshots(evaluate, snapshotCommit);
}

async function checkBrushLibraryIndexedDb(evaluate, initialCommit) {
  const result = await evaluate(`(async () => {
    const resources = performance.getEntriesByType('resource').map(r => r.name);
    const glue = await import(resources.find(n => /layer_web_gpu\\.[a-f0-9]+\\.js$/.test(n)) || './pkg/layer_web_gpu.js');
    const {createWorkspaceStore} = await import(resources.find(n => /workspace-store\\.[a-f0-9]+\\.js$/.test(n)) || './workspace-store.js');
    const name = 'capycanvas.brush-ops.' + crypto.randomUUID();
    let now = 10000;
    const reduce = (snapshot, request, pending, _now, _live, _at, compatibility, decode, bytes) =>
      glue.workspace_database(snapshot, request, pending, now, undefined, 0, compatibility, decode, bytes);
    const store = createWorkspaceStore(reduce, {name});
    const decodedStore = createWorkspaceStore(reduce, {name, decode: true});
    const ownerA = {id: 'win-a', epoch: '1'};
    const ownerB = {id: 'win-b', epoch: '1'};
    const exec = async (req, target = store) => JSON.parse(await target.execute(JSON.stringify(req)));
    const expectErr = async (req, target = store) => {
      try { await target.execute(JSON.stringify(req)); return null; }
      catch (e) { return JSON.parse(e).kind; }
    };
    const editDb = async mutator => {
      const db = await new Promise((resolve, reject) => {
        const r = indexedDB.open(name, 1);
        r.onsuccess = () => resolve(r.result); r.onerror = () => reject(r.error);
      });
      try {
        await new Promise((resolve, reject) => {
          const tx = db.transaction('workspace', 'readwrite');
          const os = tx.objectStore('workspace');
          const rd = os.get('database');
          rd.onsuccess = () => {
            const parsed = JSON.parse(rd.result.snapshot);
            mutator(parsed);
            os.put({id: 'database', snapshot: JSON.stringify(parsed)});
          };
          tx.oncomplete = () => resolve();
          tx.onabort = () => reject(tx.error);
        });
      } finally { db.close(); }
    };
    const readDb = async () => {
      const db = await new Promise((resolve, reject) => {
        const r = indexedDB.open(name, 1);
        r.onsuccess = () => resolve(r.result); r.onerror = () => reject(r.error);
      });
      try {
        return await new Promise((resolve, reject) => {
          const rd = db.transaction('workspace').objectStore('workspace').get('database');
          rd.onsuccess = () => resolve(JSON.parse(rd.result.snapshot));
          rd.onerror = () => reject(rd.error);
        });
      } finally { db.close(); }
    };
    try {
      const seed = ${JSON.stringify(initialCommit)};
      const wsId = seed.batch.writes[0].id;
      const wsOwner = seed.batch.owner;
      await exec(seed);

      const dupA = await exec({
        type: 'apply_op', operation_id: 'op-dup-a', owner: ownerA, now,
        op: {kind: 'brush', value: {op: {op: 'duplicate_brush', value: {id: 1, save_as_new: false}}, language: 'en'}}
      });
      const dupAResend = await exec({
        type: 'apply_op', operation_id: 'op-dup-a', owner: ownerA, now: now + 5,
        op: {kind: 'brush', value: {op: {op: 'duplicate_brush', value: {id: 1, save_as_new: false}}, language: 'en'}}
      });
      const dupAConflict = await expectErr({
        type: 'apply_op', operation_id: 'op-dup-a', owner: ownerA, now: now + 6,
        op: {kind: 'brush', value: {op: {op: 'new_set', value: {tool: 'pen'}}, language: 'en'}}
      });
      const dupB = await exec({
        type: 'apply_op', operation_id: 'op-dup-b', owner: ownerB, now: now + 10,
        op: {kind: 'brush', value: {op: {op: 'duplicate_brush', value: {id: 1, save_as_new: false}}, language: 'en'}}
      });
      const idA = dupA.value.value.receipt.effect.value;
      const idB = dupB.value.value.receipt.effect.value;

      let abortSecond = true;
      const crashed = createWorkspaceStore((...args) => {
        if (abortSecond && !args[2] && JSON.parse(args[1]).type === 'apply_op') {
          abortSecond = false;
          throw JSON.stringify({kind: 'failed_write', message: 'Simulated crash after journal'});
        }
        return reduce(...args);
      }, {name});
      const crashOp = {
        type: 'apply_op', operation_id: 'op-crash-set', owner: ownerA, now: now + 20,
        op: {kind: 'brush', value: {op: {op: 'new_set', value: {tool: 'pen'}}, language: 'en'}}
      };
      const crashErr = await expectErr(crashOp, crashed);
      crashed.close();
      const pendingBefore = await exec({type: 'pending_ops'});
      const recovered = await exec(crashOp);
      const pendingAfter = await exec({type: 'pending_ops'});
      const setKey = recovered.value.value.receipt.effect.value[1];

      const rawEditing = (await readDb()).editing;
      const structuralRefusals = [];
      for (const fields of [[''], ['/tools'], ['/tools/brushes/' + idA], ['/tools/pins'], null]) {
        structuralRefusals.push(await expectErr({
          type: 'commit',
          batch: {
            operation_id: 'bad-leaf-' + structuralRefusals.length,
            owner: ownerA, editing_json: rawEditing, editing_fields: fields,
            writes: [], components: {}, bindings: []
          }
        }));
      }

      await editDb(db => {
        const ed = JSON.parse(db.editing);
        ed.colors = 'corrupt';
        ed.tools.preview_size = 'corrupt';
        db.editing = JSON.stringify(ed);
      });
      await exec({
        type: 'apply_op', operation_id: 'op-pin', owner: ownerA, now: now + 30,
        op: {kind: 'brush', value: {op: {op: 'set_pin', value: {id: 1, pinned: true}}, language: 'en'}}
      });
      const edAfterOp = JSON.parse((await readDb()).editing);
      const leafState = JSON.parse(rawEditing);
      leafState.tools.overrides[String(idB)] = {spacing: 0.44};
      await exec({
        type: 'commit',
        batch: {
          operation_id: 'leaf-ok', owner: ownerA,
          editing_json: JSON.stringify(leafState),
          editing_fields: ['/tools/overrides/' + idB + '/spacing'],
          writes: [], components: {}, bindings: []
        }
      });
      const edAfterLeaf = JSON.parse((await readDb()).editing);

      await exec({
        type: 'apply_op', operation_id: 'op-del-a', owner: ownerB, now: now + 40,
        op: {kind: 'brush', value: {op: {op: 'delete_brush', value: {id: idA}}, language: 'en'}}
      });
      const tombLeaf = JSON.parse(rawEditing);
      tombLeaf.tools.overrides[String(idA)] = {spacing: 0.5};
      const tombErr = await expectErr({
        type: 'commit',
        batch: {
          operation_id: 'leaf-tomb', owner: ownerA,
          editing_json: JSON.stringify(tombLeaf),
          editing_fields: ['/tools/overrides/' + idA + '/spacing'],
          writes: [], components: {}, bindings: []
        }
      });

      const addTile = await exec({
        type: 'apply_op', operation_id: 'op-tile-add', owner: wsOwner, now: now + 50,
        op: {kind: 'set_library_tile', value: {
          workspace_id: wsId, fence: '1',
          expected: {metadata: '1', layout: '1', working: '0'},
          set: setKey, add: true, now: now + 50, language: 'en'
        }}
      });
      await exec({
        type: 'apply_op', operation_id: 'op-del-set', owner: ownerB, now: now + 60,
        op: {kind: 'brush', value: {op: {op: 'delete_set', value: {set: setKey, mode: {mode: 'delete_own_return_builtins'}}}, language: 'en'}}
      });
      const tileDeletedAddErr = await expectErr({
        type: 'apply_op', operation_id: 'op-tile-add-dead', owner: wsOwner, now: now + 70,
        op: {kind: 'set_library_tile', value: {
          workspace_id: wsId, fence: '1',
          expected: addTile.value.value.generations,
          set: setKey, add: true, now: now + 70, language: 'en'
        }}
      });
      const tileRemoveAfterDelete = await exec({
        type: 'apply_op', operation_id: 'op-tile-rm-dead', owner: wsOwner, now: now + 80,
        op: {kind: 'set_library_tile', value: {
          workspace_id: wsId, fence: '1',
          expected: addTile.value.value.generations,
          set: setKey, add: false, now: now + 80, language: 'en'
        }}
      });

      const exported = await exec({
        type: 'export_package', operation_id: 'op-exp', owner: wsOwner,
        id: wsId, entity: null, language: 'en', now: now + 90
      });
      const pkgFile = new Blob([new Uint8Array(exported.value.bytes)]);
      const importHeader = JSON.stringify({
        type: 'import_package', operation_id: 'op-imp', owner: ownerB,
        expected: 'workspace_backup', now: now + 100, language: 'en', bind_window: true
      });
      const importedDecoded = await decodedStore.execute({ header: importHeader, file: pkgFile });
      const toolsDecoded = await decodedStore.execute(JSON.stringify({type: 'tools', language: 'en'}));
      const editingDecoded = await decodedStore.execute(JSON.stringify({type: 'editing', language: 'en'}));

      now = now + 7 * 24 * 60 * 60 * 1000 + 5000;
      await exec({type: 'maintenance', owner: null, clear_older: false});
      const afterAgePrune = Object.keys((await readDb()).op_results || {}).length;

      await editDb(db => {
        db.op_results = {};
        for (let i = 0; i < 4102; i++) {
          db.op_results['bulk-' + i] = {
            hash: 'h',
            result: {kind: 'brush', value: {receipt: {changed: false, label: '', target_brush: null, target_set: null, patch: {}, slot_changes: [], effect: {kind: 'none'}}, editing_generation: 0}},
            recorded_at_ms: now + i,
            seq: i
          };
        }
      });
      now += 5000;
      await exec({
        type: 'apply_op', operation_id: 'op-count-prune', owner: ownerA, now,
        op: {kind: 'brush', value: {op: {op: 'set_pin', value: {id: 1, pinned: false}}, language: 'en'}}
      });
      const afterCountDb = await readDb();
      const afterCountPrune = Object.keys(afterCountDb.op_results || {}).length;
      const oldestDropped = !('bulk-0' in afterCountDb.op_results);
      const newestKept = 'op-count-prune' in afterCountDb.op_results;

      return {
        sameId: JSON.stringify(dupA) === JSON.stringify(dupAResend),
        uniqueIds: idA !== idB,
        dupAConflict,
        crashErr,
        pendingBeforeCount: pendingBefore.value.length,
        pendingAfterCount: pendingAfter.value.length,
        structuralRefusals,
        malformedOpOk: edAfterOp.colors === 'corrupt' && edAfterOp.tools.preview_size === 'corrupt',
        malformedLeafOk: edAfterLeaf.colors === 'corrupt' && edAfterLeaf.tools.preview_size === 'corrupt',
        tombErr,
        tileDeletedAddErr,
        tileRemoved: tileRemoveAfterDelete.value.value.head != null,
        importedDecodedType: typeof importedDecoded === 'object' ? importedDecoded.type : null,
        toolsDecodedType: typeof toolsDecoded === 'object' ? toolsDecoded.type : null,
        editingDecodedType: typeof editingDecoded === 'object' ? editingDecoded.type : null,
        toolsDecodedBrushesPlain: typeof toolsDecoded?.value?.tools?.brushes === 'object'
          && !(toolsDecoded.value.tools.brushes instanceof Map)
          && String(idB) in toolsDecoded.value.tools.brushes,
        afterAgePrune,
        afterCountPrune,
        oldestDropped,
        newestKept
      };
    } finally { store.close(); decodedStore.close(); indexedDB.deleteDatabase(name); }
  })().catch(e => { throw new Error(typeof e === 'string' ? e : (e?.stack || String(e))); })`);
  assert.equal(result.sameId, true);
  assert.equal(result.uniqueIds, true);
  assert.equal(result.dupAConflict, "invalid_data");
  assert.equal(result.crashErr, "failed_write");
  assert.equal(result.pendingBeforeCount, 1);
  assert.equal(result.pendingAfterCount, 0);
  assert.deepEqual(result.structuralRefusals, ["invalid_data", "invalid_data", "invalid_data", "invalid_data", "invalid_data"]);
  assert.equal(result.malformedOpOk, true);
  assert.equal(result.malformedLeafOk, true);
  assert.equal(result.tombErr, "conflict");
  assert.equal(result.tileDeletedAddErr, "invalid_data");
  assert.equal(result.tileRemoved, true);
  assert.equal(result.importedDecodedType, "imported_package");
  assert.equal(result.toolsDecodedType, "tools");
  assert.equal(result.editingDecodedType, "editing");
  assert.equal(result.toolsDecodedBrushesPlain, true);
  assert.equal(result.afterAgePrune, 0);
  assert.equal(result.afterCountPrune, 4096);
  assert.equal(result.oldestDropped, true);
  assert.equal(result.newestKept, true);
  console.log("PASS: real IndexedDB brush ops, idempotency, crash recovery, leaf/tombstone guards, malformed fields, atomic tiles, Uint8Array import, decoded worker replies, and op_results pruning");
}

async function checkWorkspaceSnapshots(evaluate, commit) {
  const released = await readFile(new URL("../../crates/layer-workspace/tests/compat/1.0.15/browser.json", import.meta.url), "utf8");
  const result = await evaluate(`(async () => {
    const resources = performance.getEntriesByType('resource').map(r => r.name);
    const glue = await import(resources.find(n => /layer_web_gpu\\.[a-f0-9]+\\.js$/.test(n)) || './pkg/layer_web_gpu.js');
    const {createWorkspaceStore} = await import(resources.find(n => /workspace-store\\.[a-f0-9]+\\.js$/.test(n)) || './workspace-store.js');
    const name = 'capycanvas.snapshots.' + crypto.randomUUID();
    const connection = await new Promise((resolve,reject) => {
      const open = indexedDB.open(name,1);
      open.onupgradeneeded = () => open.result.createObjectStore('workspace',{keyPath:'id'});
      open.onsuccess = () => resolve(open.result); open.onerror = () => reject(open.error);
    });
    const records = async (values = []) => new Promise((resolve,reject) => {
      const tx = connection.transaction('workspace',values.length ? 'readwrite' : 'readonly'), store = tx.objectStore('workspace');
      for (const value of values) store.put(value);
      const read = store.getAll();
      tx.oncomplete = () => resolve(read.result.sort((a,b) => a.id.localeCompare(b.id)));
      tx.onabort = () => reject(tx.error);
    });
    const encoded = value => JSON.stringify(value,(_key,value) => typeof value==='bigint' ? value.toString() : value);
    const original = ${JSON.stringify(released)}, legacy = 'legacy unreadable bytes';
    await records([{id:'database',snapshot:original},{id:'unreadable',snapshot:legacy},{id:'version',value:{version:'1.0.14',unreadable_identity:null,copies:[]}}]);
    const reduce = (...args) => glue.workspace_database(...args);
    const store = createWorkspaceStore(reduce,{name});
    let aborted, quota;
    try {
      await store.execute('{"type":"reopen"}');
      const first = await records(), copies = first.filter(row => row.id.startsWith('snapshot:'));
      await store.execute('{"type":"reopen"}');
      const repeated = await records();
      for (const version of ['99.0.0',...Array(10).fill('1.0.14')]) {
        const marker = (await records()).find(row => row.id==='version');
        marker.value.version = version; await records([marker]);
        await store.execute('{"type":"reopen"}');
      }
      const beforeAdoption = (await records()).filter(row => row.id.startsWith('snapshot:')).length;
      await store.execute('{"type":"adopted"}');
      const kept = await records();
      const marker = kept.find(row => row.id==='version'); marker.value.version='99.0.0'; await records([marker]);
      const beforeAbort = await records();
      aborted = createWorkspaceStore((...args) => {
        const result = reduce(...args);
        return {...result,get snapshot() { throw JSON.stringify({kind:'failed_write',message:'Abort after queued version copy'}); }};
      },{name});
      let abortError;
      try { await aborted.execute('{"type":"reopen"}'); } catch(error) { abortError=JSON.parse(error).kind; }
      const unchanged = encoded(beforeAbort)===encoded(await records());
      let attempts = 0;
      quota = createWorkspaceStore(reduce,{name,indexedDB:{open(...args) {
        const request = indexedDB.open(...args);
        request.addEventListener('success',() => {
          const db = request.result, transaction = db.transaction.bind(db);
          db.transaction = (...args) => {
            const tx = transaction(...args), objectStore = tx.objectStore.bind(tx);
            tx.objectStore = (...args) => {
              const store = objectStore(...args), put = store.put.bind(store);
              store.put = row => {
                if (row.id.startsWith('snapshot:')) { attempts++; throw new DOMException('Copy quota exhausted','QuotaExceededError'); }
                return put(row);
              };
              return store;
            };
            return tx;
          };
        });
        return request;
      }}});
      await quota.execute(${JSON.stringify(JSON.stringify(commit))});
      const afterQuota = await records();
      const quotaMarkerUnchanged = encoded(afterQuota.find(row=>row.id==='version'))===encoded(beforeAbort.find(row=>row.id==='version'));
      const quotaSaved = !!JSON.parse(afterQuota.find(row=>row.id==='database').snapshot).items[${JSON.stringify(commit.batch.writes[0].id)}];
      quota.close();
      await store.execute('{"type":"reopen"}');
      const quotaRetried = (await records()).filter(row=>row.id.startsWith('snapshot:')).length===kept.filter(row=>row.id.startsWith('snapshot:')).length+1;
      const restoreMarker = (await records()).find(row=>row.id==='version');
      restoreMarker.value.version='';
      const restoredCopy = kept.find(row => row.snapshot===original);
      await records([{id:'database',snapshot:restoredCopy.snapshot},restoreMarker]);
      await store.execute('{"type":"reopen"}');
      const restored = (await records()).find(row => row.id==='database').snapshot===original;
      await store.execute('{"type":"adopted"}');
      const restoredCount = (await records()).filter(row => row.id.startsWith('snapshot:')).length;
      const beforeAside=await records(),versionCopies=beforeAside.find(row=>row.id==='version').value.copies;
      const readable=id=>{try{return JSON.parse(beforeAside.find(row=>row.id===id).snapshot).schema!=null;}catch{return false;}};
      const newest=[...versionCopies].reverse().find(copy=>readable(copy.id)).id;
      const truncated=original.slice(0,original.length>>1);
      await records([{id:'database',snapshot:truncated}]);
      const aside=JSON.parse(await store.execute('{"type":"set_aside"}'));
      const afterAside=await records();
      const installed=JSON.parse(afterAside.find(row=>row.id==='database').snapshot);
      const asideInstalled=aside.value.restored&&Object.keys(installed.items).join()===Object.keys(JSON.parse(beforeAside.find(row=>row.id===newest).snapshot).items).join();
      const asideConsumed=!afterAside.some(row=>row.id===newest)&&!afterAside.find(row=>row.id==='version').value.copies.some(copy=>copy.id===newest);
      const asideKept=afterAside.filter(row=>row.id.startsWith('damaged:')).map(row=>row.snapshot).join()===truncated;
      return {copies:copies.map(row => row.snapshot).sort(),repeated:encoded(first)===encoded(repeated),
        beforeAdoption,kept:kept.filter(row => row.id.startsWith('snapshot:')).length,
        metadata:kept.find(row => row.id==='version').value.copies.length,
        abortError,unchanged,attempts,quotaMarkerUnchanged,quotaSaved,quotaRetried,restored,restoredCount,asideInstalled,asideConsumed,asideKept};
    } finally { store.close(); aborted?.close(); quota?.close(); connection.close(); indexedDB.deleteDatabase(name); }
  })()`);
  assert.deepEqual(result.copies, [released, "legacy unreadable bytes"].sort());
  assert.ok(result.repeated);
  assert.equal(result.beforeAdoption, 13);
  assert.equal(result.kept, 10); assert.equal(result.metadata, 10);
  assert.equal(result.abortError, "failed_write"); assert.ok(result.unchanged);
  assert.equal(result.attempts, 1); assert.ok(result.quotaMarkerUnchanged); assert.ok(result.quotaSaved); assert.ok(result.quotaRetried);
  assert.ok(result.restored); assert.equal(result.restoredCount, 10);
  assert.ok(result.asideInstalled);assert.ok(result.asideConsumed);assert.ok(result.asideKept);
  console.log("PASS: Web version copies preserve released and legacy bytes, survive downgrade, prune after adoption, roll back queued copies on abort, restore by hand, and replace a damaged store with the newest readable copy once");
}

export async function checkStaleStorageStartup({evaluate, reload}) {
  const wait = async predicate => {
    for (let i = 0; i < 300; i++) { try { if (await evaluate(predicate)) return; } catch {} await new Promise(r => setTimeout(r, 100)); }
    throw Error(`Startup timed out: ${await evaluate("layerApp.app.workspace_view()")}`);
  };
  const ready = 'window.layerApp?.startupTimes.complete != null && JSON.parse(layerApp.app.workspace_view())?.ready && !JSON.parse(layerApp.app.workspace_view()).busy';
  const restart = async () => {
    await evaluate('(async()=>{await layerApp.documents.startRecovery();await layerApp.documents.autosave(true)})()');
    await reload();
    await wait(ready);
    await evaluate('layerApp.documents.startRecovery()');
  };
  const snapshot = edit => `new Promise((resolve, reject) => {
    const open = indexedDB.open("capycanvas.workspaces", 1);
    open.onerror = () => reject(open.error);
    open.onsuccess = () => {
      const tx = open.result.transaction("workspace", "readwrite"), store = tx.objectStore("workspace"), read = store.get("database");
      let result;
      read.onsuccess = () => { const database = JSON.parse(read.result.snapshot); result = (${edit})(database); store.put({id: "database", snapshot: JSON.stringify(database)}); };
      tx.oncomplete = () => { open.result.close(); resolve(result); };
      tx.onerror = () => reject(tx.error);
    };
  })`;
  const workspaceRecord = id => `new Promise((resolve, reject) => {
    const open = indexedDB.open("capycanvas.workspaces", 1);
    open.onerror = () => reject(open.error);
    open.onsuccess = () => {
      const read = open.result.transaction("workspace").objectStore("workspace").get(${JSON.stringify(id)});
      read.onsuccess = () => { open.result.close(); resolve(read.result?.snapshot ?? null); };
      read.onerror = () => reject(read.error);
    };
  })`;
  const keptProfile = `new Promise((resolve, reject) => {
    const open = indexedDB.open("capy-color-preferences");
    open.onerror = () => reject(open.error);
    open.onsuccess = () => {
      const read = open.result.transaction("profiles").objectStore("profiles").get("kept-profile");
      read.onsuccess = () => { open.result.close(); resolve(read.result ? Array.from(read.result) : null); };
      read.onerror = () => reject(read.error);
    };
  })`;
  const olderColorPreferences = `new Promise((resolve, reject) => {
    const removed = indexedDB.deleteDatabase("capy-color-preferences");
    removed.onblocked = () => reject(new Error("color preferences are open"));
    removed.onerror = () => reject(removed.error);
    removed.onsuccess = () => {
      const open = indexedDB.open("capy-color-preferences", 1);
      open.onupgradeneeded = () => { open.result.createObjectStore("values"); open.result.createObjectStore("profiles"); };
      open.onerror = () => reject(open.error);
      open.onsuccess = () => {
        const tx = open.result.transaction(["values", "profiles"], "readwrite"), values = tx.objectStore("values");
        values.put(new TextEncoder().encode('{"destinations":[null,null,null,null],"named":[]}'), "export-presets");
        values.put({hidden: ["not a list"]}, "profile-menu-hidden");
        tx.objectStore("profiles").put(new Uint8Array([1, 2, 3]), "kept-profile");
        tx.oncomplete = () => { open.result.close(); resolve(true); };
        tx.onerror = () => reject(tx.error);
      };
    };
  })`;
  await wait(ready);
  await evaluate('layerApp.documents.startRecovery()');
  await wait('(() => { const workspace = JSON.parse(layerApp.app.workspace_view()); return !workspace.dirty && !workspace.saving; })()');
  const stale = await evaluate(snapshot(`database => Object.values(database.items).map(item => { item.entity.content = {}; item.claim = null; return item.entity.id; })`));
  assert.ok(stale.length >= 3);
  const unreadable = await evaluate(workspaceRecord("database"));
  const stored = item => ({content: item.entity.content, working: item.entity.working});
  const previousCopy = await evaluate(workspaceRecord("unreadable"));
  await evaluate(`localStorage.setItem("layer.preferences.v1", JSON.stringify({...layerApp.state().settings, pan_speed: 2, tip_lock: true, prediction_algorithm: "kalman", zoom_speed: "fast"}))`);
  await evaluate(`sessionStorage.setItem("capy.workspace.owner", JSON.stringify({id: 7, epoch: "stale", extra: true}))`);
  assert.equal(await evaluate(olderColorPreferences), true);
  await restart();
  const view = JSON.parse(await evaluate("layerApp.app.workspace_view()"));
  assert.equal(view.error, null);
  assert.ok(stale.includes(view.id));
  assert.equal(await evaluate("layerApp.state().notice?.text ?? null"), null);
  assert.equal(await evaluate('document.querySelector("#status").textContent'), "");
  assert.equal(await evaluate('[...document.querySelectorAll("dialog")].some(d => d.open)'), false);
  assert.equal(await evaluate(workspaceRecord("unreadable")), previousCopy);
  const retained = JSON.parse(await evaluate(workspaceRecord("database")));
  for (const id of stale) assert.deepEqual(stored(retained.items[id]), stored(JSON.parse(unreadable).items[id]));
  assert.equal(Object.keys(retained.items).length, stale.length);
  assert.equal(await evaluate("layerApp.state().settings.pan_speed"), 2);
  assert.equal(await evaluate("layerApp.state().settings.zoom_speed"), 1);
  const zen = await evaluate(snapshot(`database => Object.values(database.items).map(item => item.entity.working.zen_mode)`));
  assert.ok(zen.length >= 3 && zen.every(value => typeof value === "boolean"));
  assert.equal(await evaluate("(async () => Array.isArray(await layerApp.app.profile_library('list')))()"), true);
  assert.equal(await evaluate("(async () => (await layerApp.app.load_export_dialog()) instanceof Uint8Array)()"), true);
  assert.deepEqual(await evaluate(keptProfile), [1, 2, 3], "Upgrading color preferences keeps stored profiles");
  await wait('!layerApp.documents.busy() && layerApp.state().commands.find(c => c.id === "export_document")?.enabled');
  await evaluate("layerApp.dispatch({type: 'invoke', command: 'export_document'})");
  await wait('!!document.querySelector(\'dialog[open] .dropdown[aria-label="Format"]\')');
  await evaluate(`[...document.querySelectorAll("dialog[open]")].forEach(d => d.close())`);
  await evaluate(`new Promise((resolve, reject) => {
    const open = indexedDB.open("capy-color-preferences", 2);
    open.onerror = () => reject(open.error);
    open.onsuccess = () => {
      const tx = open.result.transaction("values", "readwrite"), values = tx.objectStore("values");
      values.put('{"destinations":[]}', "export-presets");
      values.put({hidden: 7}, "profile-menu-hidden");
      tx.oncomplete = () => { open.result.close(); resolve(true); };
      tx.onerror = () => reject(tx.error);
    };
  })`);
  assert.equal(await evaluate("(async () => Array.isArray(await layerApp.app.profile_library('list')))()"), true);
  assert.equal(await evaluate("(async () => (await layerApp.app.load_export_dialog()) instanceof Uint8Array)()"), true);
  await restart();
  assert.equal(JSON.parse(await evaluate("layerApp.app.workspace_view()")).error, null);
  assert.equal(await evaluate("!!layerApp.state().notice"), false);
  assert.equal(JSON.parse(await evaluate("layerApp.app.workspace_view()")).id, view.id);
  const restarted = JSON.parse(await evaluate(workspaceRecord("database")));
  assert.equal(Object.keys(restarted.items).length, stale.length);
  for (const id of stale) assert.deepEqual(stored(restarted.items[id]), stored(JSON.parse(unreadable).items[id]));
  assert.equal(await evaluate('document.querySelector("#status").textContent'), "");
  assert.equal(await evaluate("layerApp.state().settings.pan_speed"), 2);
  const released = JSON.parse(await readFile(new URL("../../crates/layer-workspace/tests/compat/1.0.15/browser.json", import.meta.url), "utf8"));
  await evaluate(snapshot(`database => { Object.assign(database, ${JSON.stringify(released)}); return true; }`));
  await reload();
  await wait(ready);
  assert.equal(await evaluate('layerApp.state().color_library.palettes.some(p => p.name === "Release palette" && p.swatches.some(s => s.name === "Release blue"))'), true);
  assert.equal(await evaluate('layerApp.state().brush.diameter'), 37);
  assert.equal(await evaluate('!!layerApp.state().notice'), false);
  console.log(`PASS: startup read stale preferences, opened ${stale.length} unreadable workspaces without rewriting them, upgraded older color preferences without losing data, and opened Export without a message`);
}
