import assert from 'node:assert/strict';
import {test} from 'node:test';
import {createWorkspaceClient, createWorkspaceStore} from './workspace-store.js';

const fakeIndexedDB=finish=>({
  open() {
    const req={};
    queueMicrotask(() => {
      req.result={
        transaction() {
          const tx={
            objectStore() {
              return {
                get() {
                  const r={};
                  queueMicrotask(() => r.onsuccess?.());
                  return r;
                },
                put() {},
                delete() {},
              };
            },
            abort() { queueMicrotask(() => tx.onabort?.()); },
          };
          queueMicrotask(() => queueMicrotask(() => finish(tx)));
          return tx;
        },
        close() {},
      };
      req.onsuccess?.();
    });
    return req;
  },
});

test('storage completion wakes the controller after replies, errors and reconnect', async () => {
  const previous=globalThis.Worker, workers=[];
  class Worker {
    requests=[];
    constructor() { workers.push(this); }
    postMessage(request) { this.requests.push(request); }
    terminate() { this.terminated=true; }
    reply(value, error) {
      const {id}=this.requests.shift();
      this.onmessage({data:{id,response:value,error}});
    }
  }
  globalThis.Worker=Worker;
  let wakes=0;
  const client=createWorkspaceClient('workspace-worker.js',{onSettled:()=>{wakes++;}});
  const execute=type=>client.execute(JSON.stringify({type}));
  try {
    const first=execute('reopen');
    assert.equal(wakes,0);
    workers[0].reply('opened');
    assert.equal(wakes,0,'Never reenter Wasm inside the worker message handler');
    assert.equal(await first,'opened'); assert.equal(wakes,1);

    const rejected=execute('claim');
    workers[0].reply(null,'owned_elsewhere');
    await assert.rejects(rejected,error=>error==='owned_elsewhere');
    assert.equal(wakes,2,'Rejected operations must advance recovery state');

    const reads=[execute('list'),execute('binding')];
    workers[0].onerror({message:'lost worker'});
    assert.equal(workers[0].terminated,true);
    const results=await Promise.allSettled(reads);
    assert.ok(results.every(r=>r.status==='rejected'&&JSON.parse(r.reason).kind==='unavailable'));
    assert.equal(wakes,4,'Worker failure wakes all outstanding operations');
    await assert.rejects(execute('list'),error=>JSON.parse(error).kind==='unavailable');
    assert.equal(wakes,5);
    assert.equal(workers.length,1,'Only explicit reopen reconnects a failed worker');

    const reopened=execute('reopen');
    assert.equal(workers.length,2);
    workers[1].reply('reconnected');
    assert.equal(await reopened,'reconnected'); assert.equal(wakes,6);
    const next=execute('list');workers[1].reply('items');
    assert.equal(await next,'items'); assert.equal(wakes,7);
  } finally { globalThis.Worker=previous; }
});

test('preloaded storage receives its compiled module and reuses it after reconnect', async () => {
  const previous=globalThis.Worker, workers=[];
  class Worker {
    requests=[];
    constructor() { workers.push(this); }
    postMessage(request) { this.requests.push(request); }
    terminate() {}
  }
  globalThis.Worker=Worker;
  const module=new WebAssembly.Module(new Uint8Array([0,97,115,109,1,0,0,0]));
  try {
    const client=createWorkspaceClient('workspace-worker.js',{preload:true});
    assert.equal(workers.length,1,'Load storage modules while Wasm compiles');
    assert.deepEqual(workers[0].requests,[]);
    client.initialize(module);
    assert.deepEqual(workers[0].requests,[{module}]);
    const failed=client.execute('{"type":"list"}');
    workers[0].onerror({message:'worker lost'});
    await assert.rejects(failed);
    const reopened=client.execute('{"type":"reopen"}');
    assert.equal(workers.length,2);
    const [init,request]=workers[1].requests;
    assert.equal(init.module,module,'Reconnect retains the compiled application');
    workers[1].onmessage({data:{id:request.id,response:'ready'}});
    assert.equal(await reopened,'ready');
  } finally { globalThis.Worker=previous; }
});

test('file-handle import requests send the File handle without reading bytes on the editor thread and reject oversized files in the worker before allocation', async () => {
  const previous=globalThis.Worker, workers=[];
  class Worker {
    posted=[];
    constructor() { workers.push(this); }
    postMessage(message, transfer) { this.posted.push({message, transfer}); }
    terminate() {}
  }
  globalThis.Worker=Worker;
  try {
    const client=createWorkspaceClient('workspace-worker.js');
    const header=JSON.stringify({type:'import_package',operation_id:'op-1',expected:'workspace_backup'});
    let readOnEditor=0;
    const handle={
      size: 128 * 1024 * 1024 + 1,
      arrayBuffer() { readOnEditor++; throw new Error('editor thread must not read file bytes'); },
    };
    const pending=client.execute({header, file: handle});
    assert.equal(readOnEditor,0);
    assert.equal(workers.length,1);
    assert.equal(workers[0].posted.length,1);
    assert.equal(workers[0].posted[0].message.request,header);
    assert.ok(workers[0].posted[0].message.request.length < 256);
    assert.equal(workers[0].posted[0].message.file,handle);
    assert.equal(workers[0].posted[0].transfer,undefined);
    const decoded={type:'imported_package',value:{id:'ws-1',notes:[]}};
    workers[0].onmessage({data:{id:workers[0].posted[0].message.id,response:decoded}});
    assert.deepEqual(await pending,decoded);
  } finally { globalThis.Worker=previous; }
});

test('worker-side readImportPayload rejects oversized File handles before calling arrayBuffer', async () => {
  const {readImportPayload}=await import('./workspace-store.js');
  let reads=0;
  const oversized={size: 128 * 1024 * 1024 + 1, arrayBuffer() { reads++; return Promise.resolve(new ArrayBuffer(0)); }};
  await assert.rejects(
    readImportPayload(oversized),
    error => JSON.parse(error).kind === 'invalid_data',
  );
  assert.equal(reads,0);
  const okBytes=new Uint8Array([123,125]);
  const valid={size: 2, arrayBuffer() { reads++; return Promise.resolve(okBytes.buffer); }};
  assert.deepEqual(await readImportPayload(valid), okBytes);
  assert.equal(reads,1);
});

test('createWorkspaceStore broadcasts Released only after release commits and never on abort', async () => {
  const previousBC=globalThis.BroadcastChannel, previousNav=globalThis.navigator;
  const channels=[];
  class FakeBroadcastChannel {
    constructor(name) { this.name=name; this.onmessage=null; this.closed=false; channels.push(this); }
    postMessage(msg) {
      for (const peer of channels) {
        if (peer !== this && !peer.closed && peer.name === this.name) peer.onmessage?.({data: msg});
      }
    }
    close() { this.closed=true; }
  }
  let mode='commit', finishTx;
  const indexedDB=fakeIndexedDB(tx => {
    if (mode === 'abort') tx.onabort?.();
    else if (mode === 'hold') finishTx=() => tx.oncomplete?.();
    else tx.oncomplete?.();
  });
  globalThis.BroadcastChannel=FakeBroadcastChannel;
  Object.defineProperty(globalThis,'navigator',{value:{locks:{async query(){return {held:[],pending:[]};}}},configurable:true});
  try {
    const storeA=createWorkspaceStore((_snap, _req, _pending, _now, _live, _at, compat) => ({
      response: '{"type":"done"}',
      snapshot: '{}',
      compatibility: compat ? {copies:[],remove:[],marker:'v1'} : undefined,
    }), {indexedDB});
    const peerB=new BroadcastChannel('capy-workspace-signals');
    const receivedByB=[];
    peerB.onmessage=ev => receivedByB.push(ev.data);
    const releaseReq=JSON.stringify({type:'release',id:'ws-1',owner:{id:'own-1',epoch:'ep-1'},fence:'7'});

    mode='abort';
    await assert.rejects(storeA.execute(releaseReq));
    assert.deepEqual(receivedByB, [], 'aborted release must never broadcast');

    mode='hold';
    const pendingRelease=storeA.execute(releaseReq);
    while (!finishTx) await new Promise(r => setTimeout(r, 0));
    assert.deepEqual(receivedByB, [], 'release must not broadcast before transaction commits');
    finishTx();
    await pendingRelease;
    assert.deepEqual(receivedByB, [{type:'released',id:'ws-1',owner:{id:'own-1',epoch:'ep-1'},fence:7}]);

    peerB.close();
    storeA.close();
    assert.ok(channels.every(c => c.closed));
  } finally {
    globalThis.BroadcastChannel=previousBC;
    Object.defineProperty(globalThis,'navigator',{value:previousNav,configurable:true});
  }
});

test('owner observations settle only after the holder releases its lock and stop when aborted', async () => {
  const client=createWorkspaceClient('workspace-worker.js'), settled=[];
  let release;
  const holder=navigator.locks.request('capy-workspace-owner:b',() => new Promise(r => { release=r; }));
  const observe=(id, signal) => client.observeOwner(id, signal).then(() => settled.push(id));
  const first=observe('b'), second=observe('b'), abort=new AbortController(), cancelled=observe('b', abort.signal);
  await observe('gone');
  assert.deepEqual(settled,['gone'],'An owner that already left settles at once');
  abort.abort();
  await assert.rejects(cancelled,{name:'AbortError'});
  await new Promise(r => setTimeout(r, 10));
  assert.deepEqual(settled,['gone'],'A held owner lock keeps observers waiting');
  release();
  await Promise.all([first, second, holder]);
  assert.deepEqual(settled,['gone','b','b']);
  assert.deepEqual(await navigator.locks.query(),{held:[],pending:[]},'Observers hold no lock once settled');
});

test('the reducer sees only exclusive owner locks, held or pending', async () => {
  const releases=[], hold=(name, mode) => navigator.locks.request(name,{mode},() => new Promise(r => releases.push(r)));
  const locks=[hold('capy-workspace-owner:b','exclusive'), hold('capy-workspace-owner:b','exclusive'),
    hold('capy-workspace-owner:b','shared'), hold('capy-workspace-owner:d','shared'), hold('capy-workspace-owner:d','exclusive'), hold('other','exclusive')];
  let live;
  const store=createWorkspaceStore((_snap, _req, _pending, _now, owners, _at, compat) => {
    live=owners;
    return {response:'{"type":"done"}', compatibility: compat ? {copies:[],remove:[],marker:'v1'} : undefined};
  }, {indexedDB: fakeIndexedDB(tx => tx.oncomplete?.())});
  await store.execute('{"type":"list"}');
  assert.deepEqual(live.sort(),['b','b','d'],'Shared waiters never keep a holder looking alive');
  while (releases.length) { releases.shift()(); await new Promise(r => setTimeout(r, 0)); }
  await Promise.all(locks);
  store.close();
});

test('createWorkspaceStore commits cleaned snapshot on deterministic refusal and skips Tx 1 for select', async () => {
  const writes = [], pendingCalls = [];
  const indexedDB = {
    open() {
      const req = {};
      queueMicrotask(() => {
        req.result = {
          transaction() {
            const tx = {
              objectStore() {
                return {
                  get() { const r = {}; queueMicrotask(() => r.onsuccess?.()); return r; },
                  put(row) { writes.push(row); },
                  delete() {},
                };
              },
              abort() { queueMicrotask(() => tx.onabort?.()); },
            };
            queueMicrotask(() => queueMicrotask(() => tx.oncomplete?.()));
            return tx;
          },
          close() {},
        };
        req.onsuccess?.();
      });
      return req;
    },
  };
  const refusedError = JSON.stringify({ kind: 'conflict', message: 'Stale claim' });
  const store = createWorkspaceStore((_snap, req, pending, _now, _live, _at, compat) => {
    pendingCalls.push({ type: JSON.parse(req).type, pending });
    if (pending) return { response: '{"type":"done"}', snapshot: '{"pending":{"op1":{}}}', compatibility: compat ? { copies: [], remove: [], marker: 'v1' } : undefined };
    if (JSON.parse(req).type === 'commit') return { snapshot: '{"pending":{}}', refused: refusedError };
    return { response: '{"type":"done"}', snapshot: '{"selected":true}' };
  }, { indexedDB });
  await assert.rejects(store.execute('{"type":"commit","batch":{}}'), err => err === refusedError);
  assert.ok(writes.some(row => row.id === 'database' && row.snapshot === '{"pending":{}}'));
  await store.execute('{"type":"select","id":"ws-1","owner":{"id":"o","epoch":"1"},"fence":"1","last_used_ms":10,"keys":[]}');
  assert.deepEqual(pendingCalls, [
    { type: 'commit', pending: true },
    { type: 'commit', pending: false },
    { type: 'select', pending: false },
  ]);
  store.close();
});
