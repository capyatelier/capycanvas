import test from 'node:test';
import assert from 'node:assert/strict';
import {createFileHandleStore,writeDocumentFile} from './file-handles.js';
import {createLegacyRestartReader} from './legacy-restart-store.js';
import {createWorkspaceStore} from './workspace-store.js';

function fixture() {
  let bytes='original',staged,closed=0,aborted=0;
  const handle={async isSameEntry(other){return other===handle;},async createWritable(){return {
    async write(value){staged=value;},async close(){closed++;bytes=staged;},async abort(){aborted++;},
  };}};
  return {handle,get bytes(){return bytes;},get closed(){return closed;},get aborted(){return aborted;}};
}

test('Save over a live source waits for its existing Store copy before committing',async()=>{
  const f=fixture(),copy=Promise.withResolvers(),entered=Promise.withResolvers();let calls=0;
  const saving=writeDocumentFile(f.handle,'saved',[{id:7,handle:f.handle}],async id=>{assert.equal(id,7);calls++;entered.resolve();await copy.promise;});
  await Promise.race([entered.promise,saving]);
  assert.equal(calls,1);assert.equal(f.closed,0);assert.equal(f.bytes,'original');
  copy.resolve();await saving;
  assert.equal(f.closed,1);assert.equal(f.aborted,0);assert.equal(f.bytes,'saved');
});

for(const reason of ['quota exceeded','IO failed'])test(`Save-over refusal keeps the original file: ${reason}`,async()=>{
  const f=fixture();
  await assert.rejects(writeDocumentFile(f.handle,'saved',[{id:7,handle:f.handle}],async()=>{throw Error(reason);}),{message:reason});
  assert.equal(f.bytes,'original');assert.equal(f.closed,0);assert.equal(f.aborted,1);
});

test('Save As to a different entry does not wait for a package copy',async()=>{
  const f=fixture();await writeDocumentFile(f.handle,'saved',[{id:7,handle:{}}],()=>assert.fail('Unrelated source'));
  assert.equal(f.bytes,'saved');assert.equal(f.closed,1);
});

function blockedOnce() {
  let opens=0;
  const indexedDB={open(){
    const request={};opens++;
    queueMicrotask(()=>opens===1?request.onblocked():(request.result={transaction(){throw Error('opened');},close(){}},request.onsuccess()));
    return request;
  }};
  return {indexedDB,opens:()=>opens};
}

test('T6: a blocked file destination store rejects with its notice and the next request opens again',async()=>{
  const f=blockedOnce(),store=createFileHandleStore({indexedDB:f.indexedDB});
  await assert.rejects(store.read('browser:painting'),{message:'File destination storage is unavailable'});
  await assert.rejects(store.read('browser:painting'),{message:'opened'});
  assert.equal(f.opens(),2);
});

test('T6: a blocked saved-session store rejects with its notice and the next read opens again',async()=>{
  const f=blockedOnce(),reader=createLegacyRestartReader({indexedDB:f.indexedDB});
  await assert.rejects(reader.windows(),{message:'Session storage is unavailable'});
  await assert.rejects(reader.windows());
  assert.equal(f.opens(),2);
});

test('T6: a blocked workspace store rejects the request with its notice and the next request opens again',async()=>{
  const f=blockedOnce();
  globalThis.navigator??={};
  const store=createWorkspaceStore(()=>assert.fail('a blocked open reaches no reducer'),{indexedDB:f.indexedDB});
  await assert.rejects(store.execute('{"type":"list"}'),reason=>JSON.parse(reason).message.startsWith('Close older CapyCanvas tabs'));
  await assert.rejects(store.execute('{"type":"list"}'));
  assert.equal(f.opens(),2);
});
