import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';
import {createSourceRegistry} from './store-sources.js';
import {createStoreWorker,createPortTransport} from './store-worker-client.js';
import {createLegacyRestartReader} from './legacy-restart-store.js';
import {createFileHandleStore} from './file-handles.js';

const request=(operation,metadata={},buffers=[])=>({operation,metadata,buffers});
const deferred=()=>Promise.withResolvers();

function fixture() {
  const originalWorker=globalThis.Worker,originalNavigator=Object.getOwnPropertyDescriptor(globalThis,'navigator');
  const workers=[],locks=new Map(),waiting=new Map(),releases=[],events=[];
  Object.defineProperty(globalThis,'navigator',{configurable:true,value:{locks:{request(name,options,callback) {
    assert.notEqual(Boolean(options.ifAvailable),Boolean(options.signal));
    if(locks.has(name)&&options.ifAvailable)return Promise.resolve().then(()=>callback(null));
    if(locks.has(name))return new Promise((resolve,reject)=>{
      waiting.set(name,()=>resolve(this.request(name,{ifAvailable:true},callback)));
      options.signal.onabort=()=>{waiting.delete(name);reject(options.signal.reason);};
    });
    const token={},completion=deferred();locks.set(name,token);events.push(['claim',name]);
    Promise.resolve().then(()=>callback(token)).then(()=>{
      releases.push(()=>{assert.equal(locks.get(name),token);locks.delete(name);events.push(['release',name]);completion.resolve();waiting.get(name)?.();});
    },completion.reject);
    return completion.promise;
  }}}});
  globalThis.Worker=class {
    constructor(){this.messages=[];this.transfers=[];this.terminated=false;workers.push(this);}
    postMessage(message,transfer){assert.equal(this.terminated,false);if(this.postError)throw this.postError;this.messages.push(message);this.transfers.push(transfer);}
    terminate(){this.terminated=true;events.push(['terminate']);}
    reply(message,result,error,errorName){this.onmessage({data:{id:message.id,result,error,errorName}});}
    error(message='worker failed'){this.onerror({preventDefault(){},message});}
  };
  const run=createStoreWorker(()=>events.push(['wake']));
  return {run,workers,locks,waiting,releases,events,
    async flush(){for(let i=0;i<8;i++)await Promise.resolve();},
    releaseLocks(){for(const release of releases.splice(0))release();},
    close(){globalThis.Worker=originalWorker;if(originalNavigator)Object.defineProperty(globalThis,'navigator',originalNavigator);else delete globalThis.navigator;},
  };
}
async function withFixture(body){const f=fixture();try{await body(f);}finally{f.close();}}
function channels(tasks) {
  return class {constructor(){this.port1={};this.port2={postMessage:()=>tasks.push(()=>this.port1.onmessage({data:null}))};}};
}

test('a full origin can register an incoming File without allocating or sampling disk',async()=>{
  const tasks=[],replies=[],file=new Blob(['unread drawing']);
  const scope={navigator:{storage:{async estimate(){return {quota:0,usage:0};},getDirectory(){assert.fail('Open must not write OPFS');}}},Blob,Uint8Array,Number,
    createSourceRegistry,createLegacyRestartReader,createFileHandleStore,MessageChannel:channels(tasks),self:{postMessage:reply=>replies.push(reply)}};
  runInNewContext(readFileSync(new URL('./store-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,''),scope);
  scope.self.onmessage({data:{id:1,request:{operation:'register_blob',metadata:{lease:'full-origin'},file}}});await tasks.shift()();
  assert.equal(replies[0].error,undefined);assert.equal(replies[0].result.file,file);assert.equal(replies[0].result.length,file.size);
  assert.equal('snapshot_bytes' in replies[0].result,false);assert.equal(tasks.length,0);
});

test('store RPC replies bind to their request and transfer payload buffers without a Wasm module',()=>withFixture(async f=>{
  const bytes=Uint8Array.of(1,2,3),first=f.run(request('write_at',{name:'drawing/pack'},[bytes]));
  const second=f.run(request('read_at',{name:'drawing/pack',offset:0,length:3})),worker=f.workers[0];
  assert.equal(Object.hasOwn(worker.messages[0],'module'),false);assert.equal(Object.hasOwn(worker.messages[1],'module'),false);
  assert.deepEqual(worker.transfers,[[bytes.buffer],[]]);
  worker.reply(worker.messages[1],{buffers:[bytes]});assert.deepEqual(await second,{buffers:[bytes]});
  worker.reply(worker.messages[0],'written');assert.equal(await first,'written');
  worker.reply({id:999},'unknown');worker.reply(worker.messages[1],'duplicate');
  assert.deepEqual(f.events,[['wake']]);assert.equal(worker.terminated,false);
}));

test('a store operation error rejects only its own RPC and wakes a failed read',()=>withFixture(async f=>{
  const first=f.run(request('read_at')),second=f.run(request('flush')),worker=f.workers[0];
  const rejected=assert.rejects(first,{message:'Incomplete drawing store read'});
  worker.reply(worker.messages[0],undefined,'Incomplete drawing store read');await rejected;
  worker.reply(worker.messages[1],'flushed');assert.equal(await second,'flushed');
  assert.deepEqual(f.events,[['wake']]);assert.equal(worker.terminated,false);
}));

for(const event of ['error','messageerror'])test(`store ${event} rejects every outstanding RPC and future request`,()=>withFixture(async f=>{
  const first=f.run(request('read_at')),second=f.run(request('flush')),worker=f.workers[0],errors=[];
  const results=[first,second].map(promise=>promise.catch(error=>{errors.push(error);return 'rejected';}));
  if(event==='error')worker.error();else worker.onmessageerror();
  assert.deepEqual(await Promise.all(results),['rejected','rejected']);assert.equal(errors[0],errors[1]);
  await assert.rejects(f.run(request('list')),error=>error===errors[0]);
  assert.equal(worker.terminated,true);assert.equal(worker.messages.length,2);assert.deepEqual(f.events,[['terminate'],['wake']]);
}));

test('a postMessage error leaves another outstanding store RPC intact',()=>withFixture(async f=>{
  const first=f.run(request('list')),worker=f.workers[0],error=Error('transfer rejected');worker.postError=error;
  await assert.rejects(f.run(request('write_at')),result=>result===error);
  worker.postError=undefined;worker.reply(worker.messages[0],['head.1']);assert.deepEqual(await first,['head.1']);
  assert.equal(worker.terminated,false);
}));

test('release waits for close_tree before returning its drawing WebLock',()=>withFixture(async f=>{
  assert.equal(await f.run(request('claim',{name:'drawing'})),'drawing');
  const worker=f.workers[0],release=f.run(request('release',{name:'drawing'}));
  assert.equal(worker.messages.at(-1).request.operation,'close_tree');
  await f.flush();assert.equal(f.locks.size,1);assert.equal(f.releases.length,0);
  worker.reply(worker.messages.at(-1));await f.flush();
  assert.equal(f.releases.length,1);f.releaseLocks();await release;assert.equal(f.locks.size,0);
}));

test('immediate reclaim waits for the previous WebLock release to complete',()=>withFixture(async f=>{
  await f.run(request('claim',{name:'drawing'}));const worker=f.workers[0];
  const release=f.run(request('release',{name:'drawing'}));
  const reclaim=f.run(request('claim',{name:'drawing'}));
  const outcome=reclaim.then(value=>({value}),error=>({error}));
  worker.reply(worker.messages.at(-1));await f.flush();
  assert.equal(f.releases.length,1);f.releaseLocks();await release;await f.flush();
  const result=await outcome;assert.equal(result.error,undefined);assert.equal(result.value,'drawing');assert.equal(f.locks.size,1);
  const cleanup=f.run(request('release',{name:'drawing'}));worker.reply(worker.messages.at(-1));await f.flush();f.releaseLocks();await cleanup;
}));

test('a failed close_tree terminates the transport and keeps its drawing locked',()=>withFixture(async f=>{
  await f.run(request('claim',{name:'drawing'}));const worker=f.workers[0];
  const release=f.run(request('release',{name:'drawing'}));
  const rejected=assert.rejects(release,{message:'Drawing handle close failed'});
  worker.reply(worker.messages.at(-1),undefined,'Drawing handle close failed');await rejected;await f.flush();
  assert.equal(worker.terminated,true);
  assert.equal(f.locks.size,1);assert.equal(f.releases.length,0);
  await assert.rejects(f.run(request('claim',{name:'drawing'})),{message:'Drawing handle close failed'});
  assert.equal(f.events.filter(([event])=>event==='release').length,0);
}));

test('busy drawing ownership is reported without acquiring or releasing the foreign lock',()=>withFixture(async f=>{
  const foreign={};f.locks.set('capy-session-store:busy',foreign);
  assert.equal(await f.run(request('claim',{name:'busy'})),null);
  await f.run(request('release',{name:'busy'}));assert.equal(f.locks.get('capy-session-store:busy'),foreign);
  assert.equal(f.workers[0].messages.length,0);
}));

test('a claim that may wait gets the lock once its holder lets go and gives up after its time',()=>withFixture(async f=>{
  const other=createStoreWorker(()=>{}),lists={name:'.away',wait:60000};
  assert.equal(await other(request('claim',lists)),'.away');
  const claimed=f.run(request('claim',lists));await f.flush();assert.equal(f.waiting.size,1);
  const release=other(request('release',lists)),worker=f.workers[1];
  worker.reply(worker.messages.at(-1));await f.flush();f.releaseLocks();await release;
  assert.equal(await claimed,'.away');
  const alive=setTimeout(()=>{},60000);
  try {assert.equal(await other(request('claim',{...lists,wait:10})),null);}finally{clearTimeout(alive);}
  assert.equal(f.waiting.size,0);assert.equal(f.locks.size,1);
}));

test('one page writes at a time and a wait that is given up lets the next one go',{timeout:5000},async()=>{
  const originalWorker=globalThis.Worker;globalThis.Worker=class {postMessage(){assert.fail('A turn needs no worker');}};
  const held=async()=>(await navigator.locks.query()).held.length;let went=false;
  try {
    const [one,two]=[createStoreWorker(()=>{}),createStoreWorker(()=>{})],turn=n=>({turn:n});
    await one(request('take-turn',turn(0)));
    const given=two(request('take-turn',turn(0))),next=two(request('take-turn',turn(1)));
    const gone=assert.rejects(given,{name:'AbortError'});next.then(()=>{went=true;});
    await two(request('end-turn',turn(0)));await gone;
    assert.deepEqual([await held(),went],[1,false],'a running write keeps its turn');
    await one(request('end-turn',turn(0)));await next;
    assert.equal(await held(),1);
    await two(request('end-turn',turn(1)));await two(request('end-turn',turn(1)));
    await navigator.locks.request('capy-write-turn',()=>{});
    assert.equal(await held(),0);
  } finally {globalThis.Worker=originalWorker;}
});

test('released drawing and window claims preserve the released lock names and need no OPFS close',()=>withFixture(async f=>{
  for(const legacy of ['drawing','window'])assert.equal(await f.run(request('claim',{name:'released',legacy})),'released');
  assert.deepEqual([...f.locks.keys()],['capy-session:drawing:released','capy-session:window:released']);
  for(const legacy of ['drawing','window']) {
    const release=f.run(request('release',{name:'released',legacy}));await f.flush();f.releaseLocks();await release;
  }
  assert.equal(f.locks.size,0);assert.equal(f.workers[0].messages.length,0);
}));

test('worker legacy RPCs use the real read-only reader without opening OPFS files',async()=>{
  const modes=[],manifest={generation:7,drawings:[{id:1,key:'drawing'}]},snapshot={current:{generation:2,metadata:'{}'},previous:null};
  const rows={windows:new Map([['window',manifest]]),sessions:new Map([['drawing',snapshot]]),resources:new Map([[JSON.stringify(['drawing','tile-0']),Uint8Array.of(3,5,7)]])};
  const indexedDB={open(name){
    assert.equal(name,'capy-session-restart');const opening={};
    queueMicrotask(()=>{opening.result={version:1,objectStoreNames:{contains:name=>name in rows},close(){},transaction(name,mode){
      modes.push(mode);const tx={objectStore(){return {
        get(key){const read={};queueMicrotask(()=>{read.result=rows[name].get(Array.isArray(key)?JSON.stringify(key):key);read.onsuccess();tx.oncomplete();});return read;},
        getAllKeys(){const read={};queueMicrotask(()=>{read.result=[...rows[name].keys()];read.onsuccess();tx.oncomplete();});return read;},
      };}};return tx;
    }};opening.onsuccess();});return opening;
  }};
  const timers=[],replies=[],scope={navigator:{storage:{getDirectory(){assert.fail('Legacy reads must not open OPFS');}}},
    createSourceRegistry,createLegacyRestartReader:options=>createLegacyRestartReader({...options,indexedDB}),createFileHandleStore,
    MessageChannel:channels(timers),self:{postMessage:(message,transfers)=>replies.push({message,transfers})},Uint8Array,Number};
  runInNewContext(readFileSync(new URL('./store-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,''),scope);
  async function run(operation,metadata={}){scope.self.onmessage({data:{id:replies.length+1,request:request(operation,metadata)}});await timers.shift()();const reply=replies.at(-1);assert.equal(reply.message.error,undefined);return reply;}
  assert.deepEqual((await run('legacy-windows')).message.result,['window']);
  assert.deepEqual((await run('legacy-manifest',{key:'window'})).message.result,manifest);
  assert.deepEqual((await run('legacy-snapshot',{key:'drawing'})).message.result,snapshot);
  const ranged=await run('legacy-range',{key:'drawing',resource:'tile',offset:1,length:2});
  assert.deepEqual(Array.from(ranged.message.result.buffers[0]),[5,7]);assert.equal(ranged.transfers.length,1);assert.equal(ranged.transfers[0],ranged.message.result.buffers[0].buffer);
  assert.deepEqual(modes,['readonly','readonly','readonly','readonly']);
});

test('worker close_tree closes only the released drawing handles before its acknowledgement',async()=>{
  const source=readFileSync(new URL('./store-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,'');
  const timers=[],replies=[],closed=[];
  const directory={async *entries(){},async getDirectoryHandle(){return this;},async getFileHandle(name){
    return {async createSyncAccessHandle(){let released=false;return {close(){released=true;closed.push(name);},getSize(){assert.equal(released,false);return 12;}};}};
  }};
  const scope={navigator:{storage:{async getDirectory(){return directory;}}},MessageChannel:channels(timers),
    self:{postMessage(message){replies.push({message,closed:[...closed]});}},Uint8Array,Number,createLegacyRestartReader,createFileHandleStore,createSourceRegistry};
  runInNewContext(source,scope);
  async function run(id,operation,name) {scope.self.onmessage({data:{id,request:request(operation,{name,access:'read'})}});await timers.shift()();return replies.at(-1);}
  await run(1,'open','drawing/head.0');await run(2,'open','drawing/pack');await run(3,'open','drawing-other/head.1');
  const reply=await run(4,'close_tree','drawing');
  assert.equal(reply.message.id,4);assert.equal(reply.message.error,undefined);
  assert.deepEqual(reply.closed,['head.0','pack']);
  const stillOpen=await run(5,'len','drawing-other/head.1');assert.equal(stillOpen.message.result,12);
});

test('worker replies name missing and truncated store data as damage and keep storage failure names for retry',async()=>{
  const timers=[],replies=[],failure=name=>Object.assign(Error(name),{name}),members={'head.0':Uint8Array.of(1,2,3),'head.1':Uint8Array.of(4)};let busy=false;
  const directory={async *entries(){},async getDirectoryHandle(){return this;},async getFileHandle(name){
    if(!(name in members))throw failure('NotFoundError');
    return {async createSyncAccessHandle(){
      if(busy)throw failure('NoModificationAllowedError');const bytes=members[name];
      return {getSize:()=>bytes.length,read(target,{at}){const part=bytes.subarray(at,at+target.length);target.set(part);return part.length;},close(){}};
    }};
  }};
  const scope={navigator:{storage:{async getDirectory(){return directory;}}},MessageChannel:channels(timers),
    self:{postMessage:message=>replies.push(message)},Uint8Array,Number,createLegacyRestartReader,createFileHandleStore,createSourceRegistry};
  runInNewContext(readFileSync(new URL('./store-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,''),scope);
  async function run(operation,metadata){scope.self.onmessage({data:{id:replies.length+1,request:request(operation,metadata)}});await timers.shift()();return replies.at(-1);}
  const missing=await run('open',{name:'windows/w/generations/gone.json',access:'read'});
  assert.equal(missing.errorName,'NotFoundError');
  assert.equal((await run('open',{name:'windows/w/head.0',access:'read'})).error,undefined);
  const truncated=await run('read_at',{name:'windows/w/head.0',offset:0,length:8});
  assert.deepEqual([truncated.error,truncated.errorName],['Incomplete drawing store read','DataError']);
  const corrupt=await run('read_at',{name:'windows/w/head.0',offset:0,length:3,crc:0});
  assert.deepEqual([corrupt.error,corrupt.errorName],['Recovery resource checksum failed','DataError']);
  busy=true;
  const transient=await run('open',{name:'windows/w/head.1',access:'read'});
  assert.equal(transient.errorName,'NoModificationAllowedError');
});

test('queued source reads precede writes and each channel task completes one bounded operation',async()=>{
  const tasks=[],replies=[],pixels=Uint8Array.of(1,2,3),handle={
    read(target,{at}){target.set(pixels.subarray(at,at+target.length));return target.length;},
    write(source,{at}){pixels.set(source,at);return source.length;},close(){},
  };
  const directory={async *entries(){},async getDirectoryHandle(){return this;},async getFileHandle(){return {async createSyncAccessHandle(){return handle;}};}};
  const scope={navigator:{storage:{async getDirectory(){return directory;}}},MessageChannel:channels(tasks),
    self:{postMessage:message=>replies.push(message)},Uint8Array,Number,createLegacyRestartReader,createFileHandleStore,createSourceRegistry};
  runInNewContext(readFileSync(new URL('./store-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,''),scope);
  const enqueue=(id,operation,metadata,buffers=[])=>scope.self.onmessage({data:{id,request:request(operation,metadata,buffers)}});
  enqueue(0,'open',{name:'drawing/page',access:'read'});await tasks.shift()();replies.length=0;
  enqueue(1,'write_at',{name:'drawing/page',offset:0},[Uint8Array.of(9)]);
  enqueue(2,'read_at',{name:'drawing/page',offset:0,length:3});
  enqueue(3,'write_at',{name:'drawing/page',offset:1},[Uint8Array.of(8)]);
  enqueue(4,'read_at',{name:'drawing/page',offset:0,length:2});
  assert.equal(tasks.length,1);
  for(let completed=1;completed<=4;completed++){await tasks.shift()();assert.equal(replies.length,completed);}
  assert.deepEqual(replies.map(reply=>reply.id),[2,4,1,3]);assert.ok(replies.every(reply=>reply.error===undefined));
  assert.deepEqual(Array.from(replies[0].result.buffers[0]),[1,2,3]);assert.deepEqual(Array.from(replies[1].result.buffers[0]),[1,2]);
  assert.deepEqual(Array.from(pixels),[9,8,3]);assert.equal(tasks.length,0);
});

function destinationFixture() {
  const rows=new Map(),queued=[],waiting=[];let opens=0;
  const indexedDB={open(name,version){
    assert.equal(name,'private-destinations');assert.equal(version,1);opens++;const request={};
    queueMicrotask(()=>{request.result={transaction(name,mode){
      assert.equal(name,'handles');const draft=new Map(rows),reads=[];
      const tx={mode,aborted:false,objectStore(){return {
        put(handle,uri){draft.set(uri,structuredClone(handle));},
        get(uri){const read={};reads.push([read,uri]);return read;},
      };},abort(){this.aborted=true;queueMicrotask(()=>tx.onabort());},complete(){
        assert.equal(this.aborted,false);
        if(mode==='readwrite'){rows.clear();for(const [key,value] of draft)rows.set(key,value);}
        for(const [read,key] of reads)read.onsuccess({target:{result:structuredClone(rows.get(key))}});tx.oncomplete();
      }};
      if(waiting.length)waiting.shift()(tx);else queued.push(tx);return tx;
    }};request.onsuccess();});return request;
  }};
  return {store:createFileHandleStore({indexedDB,name:'private-destinations'}),rows,opens:()=>opens,
    transaction:()=>queued.length?Promise.resolve(queued.shift()):new Promise(resolve=>waiting.push(resolve))};
}

test('destination handles publish on transaction completion and reopen through a readonly transaction',async()=>{
  const f=destinationFixture();await f.store.remember([]);assert.equal(f.opens(),0);
  const handle={kind:'file',name:'painting.capy'},writing=f.store.remember([{uri:'browser:painting',handle}]);
  let completed=false;writing.then(()=>{completed=true;});
  const write=await f.transaction();assert.equal(write.mode,'readwrite');assert.equal(completed,false);assert.equal(f.rows.size,0);
  write.complete();await writing;handle.name='changed caller copy';
  const reading=f.store.read('browser:painting'),read=await f.transaction();assert.equal(read.mode,'readonly');read.complete();
  assert.deepEqual(await reading,{kind:'file',name:'painting.capy'});assert.equal(f.opens(),1);
});

test('invalid destination batches abort without partially publishing handles and storage failure rejects',async()=>{
  const f=destinationFixture(),valid={uri:'browser:painting',handle:{kind:'file',name:'painting.capy'}};
  const invalid=assert.rejects(f.store.remember([valid,{uri:'file:foreign',handle:{kind:'file'}}]),{message:'Invalid file destination'});
  const rejected=await f.transaction();await invalid;assert.equal(rejected.aborted,true);assert.equal(f.rows.size,0);
  const error=Error('Destination storage full'),failure=assert.rejects(f.store.remember([valid]),result=>result===error);
  const write=await f.transaction();write.error=error;write.abort();await failure;assert.equal(f.rows.size,0);
});

test('quota refusal remains an error even when the browser supplies no message',()=>withFixture(async f=>{
  const write=f.run(request('write_at',{name:'drawing/page',offset:0},[Uint8Array.of(1)]));
  const rejected=assert.rejects(write,{name:'QuotaExceededError',message:''});
  f.workers[0].reply(f.workers[0].messages.at(-1),undefined,'','QuotaExceededError');await rejected;
}));

test('worker quota estimates carry their sampling epoch and never override a failed write',async()=>{
  const tasks=[],replies=[],estimates=[{quota:1000,usage:100},{quota:400,usage:300}];
  const handle={write(){const error=Error('');error.name='QuotaExceededError';throw error;},close(){}};
  const directory={async *entries(){},async getDirectoryHandle(){return this;},async getFileHandle(){return {async createSyncAccessHandle(){return handle;}};}};
  const scope={navigator:{storage:{async estimate(){return estimates.shift();},async getDirectory(){return directory;}}},MessageChannel:channels(tasks),
    self:{location:{origin:'https://private.example'},postMessage:reply=>replies.push(reply)},Uint8Array,Number,createLegacyRestartReader,createFileHandleStore,createSourceRegistry};
  runInNewContext(readFileSync(new URL('./store-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,''),scope);
  async function run(operation,metadata,buffers=[]){scope.self.onmessage({data:{id:replies.length+1,request:request(operation,metadata,buffers)}});await tasks.shift()();return replies.at(-1);}
  const first=await run('estimate',{epoch:7});assert.equal(first.result.epoch,7);assert.equal(first.result.scope,'https://private.example');assert.equal(first.result.available_bytes,900);
  const write=await run('write_at',{name:'drawing/page',offset:0},[Uint8Array.of(1)]);assert.equal(write.errorName,'QuotaExceededError');assert.equal(write.error,'');
  const next=await run('estimate',{epoch:8});assert.equal(next.result.epoch,8);assert.equal(next.result.available_bytes,100);
});


test('a worker port binds replies, wakes failed reads and rejects everything on disconnect',async()=>{
  const messages=[],events=[],port={start(){},close(){events.push('close');},postMessage(message,transfer){messages.push({message,transfer});}};
  const run=createPortTransport(port,()=>events.push('wake'));
  const first=run(request('read_source',{lease:'tile',offset:0,length:2})),second=run(request('len'));
  const failure=assert.rejects(first,{message:'Read failed'});
  port.onmessage({data:{id:messages[0].message.id,error:'Read failed'}});await failure;
  assert.deepEqual(events,['wake']);
  const disconnected=assert.rejects(second,{message:'Connection stopped'});
  port.onmessage({data:{fatal:'Connection stopped'}});await disconnected;
  await assert.rejects(run(request('read_source')),{message:'Connection stopped'});
  assert.deepEqual(events,['wake','close','wake']);assert.equal(messages.length,2);
});

function memoryOpfsRoot({external=false}={}) {
  function makeDir(name='') {
    const dirs=new Map(),files=new Map();
    const dir={
      kind:'directory',name,
      async *entries(){
        for(const [k,v] of dirs)yield [k,v];
        for(const [k,v] of files)yield [k,v];
      },
      async getDirectoryHandle(child,{create=false}={}){
        if(files.has(child))throw Object.assign(Error('Type mismatch'),{name:'TypeMismatchError'});
        if(!dirs.has(child)){if(!create)throw Object.assign(Error('Not found'),{name:'NotFoundError'});dirs.set(child,makeDir(child));}
        return dirs.get(child);
      },
      async getFileHandle(child,{create=false}={}){
        if(dirs.has(child))throw Object.assign(Error('Type mismatch'),{name:'TypeMismatchError'});
        if(!files.has(child)){
          if(!create)throw Object.assign(Error('Not found'),{name:'NotFoundError'});
          const entry={bytes:new Uint8Array(0),modified:Date.now(),openSync:0,maxOpenSync:0,writableCloses:0,writableBlobWrites:0,fileArrayBufferCalls:0};
          const handle={
            kind:'file',name:child,_entry:entry,
            async getFile(){
              const snapshot=entry.bytes.slice();
              const fileObj={
                size:snapshot.byteLength,
                lastModified:entry.modified,
                _isMockFile:true,
                _bytes:snapshot,
                slice(start=0,end=snapshot.byteLength){
                  const part=snapshot.slice(start,end);
                  return {size:part.byteLength,async arrayBuffer(){return part.slice().buffer;}};
                },
                async arrayBuffer(){
                  entry.fileArrayBufferCalls++;
                  return snapshot.slice().buffer;
                },
              };
              return fileObj;
            },
            async createSyncAccessHandle(){
              if(external)throw Object.assign(Error('SyncAccessHandle is only available in OPFS'),{name:'InvalidStateError'});
              entry.openSync++;entry.maxOpenSync=Math.max(entry.maxOpenSync,entry.openSync);
              return {
                getSize(){return entry.bytes.byteLength;},
                read(target,{at=0}={}){const part=entry.bytes.subarray(at,at+target.length);target.set(part);return part.length;},
                truncate(size){entry.bytes=entry.bytes.slice(0,size);},
                write(buf,{at=0}={}){const next=new Uint8Array(Math.max(entry.bytes.length,at+buf.byteLength));next.set(entry.bytes,0);next.set(buf,at);entry.bytes=next;entry.modified=Date.now();return buf.byteLength;},
                flush(){},
                close(){entry.openSync--;},
              };
            },
            async createWritable(){
              if(dir._failWritableFor?.has(child))throw Object.assign(Error('Disk full'),{name:'QuotaExceededError'});
              let staged=new Uint8Array(0),closed=false;
              return {
                async write(buf){
                  if(dir._failWriteFor?.has(child))throw Object.assign(Error('Write interrupted'),{name:'QuotaExceededError'});
                  if(buf&&buf._isMockFile){
                    entry.writableBlobWrites++;
                    staged=buf._bytes.slice();
                  } else {
                    staged=new Uint8Array(buf);
                  }
                },
                async close(){if(closed)return;closed=true;entry.bytes=staged;entry.modified=Date.now();entry.writableCloses++;},
                async abort(){closed=true;},
              };
            },
            async move(targetDir,newName){
              if(external)throw Object.assign(Error('move is only available in OPFS'),{name:'InvalidStateError'});
              files.delete(handle.name);
              handle.name=newName;
              targetDir._files.set(newName,handle);
            },
          };
          files.set(child,handle);
        }
        return files.get(child);
      },
      async removeEntry(child,{recursive=false}={}){
        if(files.delete(child))return;
        if(dirs.has(child)){if(!recursive&&(dirs.get(child)._files.size>0||dirs.get(child)._dirs.size>0))throw Error('Not empty');dirs.delete(child);return;}
        throw Object.assign(Error('Not found'),{name:'NotFoundError'});
      },
      _files:files,_dirs:dirs,
    };
    return dir;
  }
  return makeDir('');
}

test('OPFS gallery worker supports atomic write, no-replace, list, read, rename, remove and closes SyncAccessHandles',async()=>{
  const tasks=[],replies=[],opfs=memoryOpfsRoot();
  const scope={navigator:{storage:{async getDirectory(){return opfs;}}},crypto:globalThis.crypto,MessageChannel:channels(tasks),
    self:{location:{origin:'https://gallery.example'},postMessage:reply=>replies.push(reply)},Uint8Array,Number,Date,Math,Error,Object,Set,Map,
    createLegacyRestartReader,createFileHandleStore,createSourceRegistry};
  runInNewContext(readFileSync(new URL('./store-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,''),scope);
  async function run(operation,metadata={},buffers=[]){
    scope.self.onmessage({data:{id:replies.length+1,request:request(operation,metadata,buffers)}});
    await tasks.shift()();
    return replies.at(-1);
  }
  const bytes=new TextEncoder().encode('capy-drawing-v1');
  const written=await run('gallery-write',{path:'Sketch.capy',no_replace:true},[bytes]);
  assert.equal(written.error,undefined);assert.equal(written.result.size,bytes.byteLength);
  const gallery=await opfs.getDirectoryHandle('capy-gallery');
  const sketchHandle=await gallery.getFileHandle('Sketch.capy');
  assert.equal(sketchHandle._entry.openSync,0,'SyncAccessHandle must be closed before write returns');

  const collision=await run('gallery-write',{path:'Sketch.capy',no_replace:true},[bytes]);
  assert.equal(collision.errorName,'AlreadyExistsError');

  const copied=await run('gallery-write',{path:'Studies/Sketch Copy.capy',no_replace:true},[bytes]);
  assert.equal(copied.error,undefined);assert.equal(copied.result.size,bytes.byteLength);

  const renamed=await run('gallery-rename',{from:'Studies',to:'Portraits',no_replace:true});
  assert.equal(renamed.error,undefined);

  const listed=await run('gallery-list',{});
  assert.deepEqual(Array.from(listed.result.entries,e=>[e.path,e.directory]),[
    ['Portraits',true],
    ['Portraits/Sketch Copy.capy',false],
    ['Sketch.capy',false],
  ]);

  const read=await run('gallery-read',{path:'Portraits/Sketch Copy.capy'});
  assert.equal(new TextDecoder().decode(read.result.buffers[0]),'capy-drawing-v1');
  const opened=await run('gallery-file',{path:'Portraits/Sketch Copy.capy'});
  assert.equal(new TextDecoder().decode(await opened.result.file.arrayBuffer()),'capy-drawing-v1');

  const removed=await run('gallery-remove',{path:'Portraits',recursive:true});
  assert.equal(removed.error,undefined);
  const after=await run('gallery-list',{});
  assert.deepEqual(Array.from(after.result.entries,e=>e.path),['Sketch.capy']);
});

test('OPFS gallery list walks folders eight deep, skips hidden folders and renames a folder with its subfolders',async()=>{
  const tasks=[],replies=[],opfs=memoryOpfsRoot();
  const scope={navigator:{storage:{async getDirectory(){return opfs;}}},crypto:globalThis.crypto,MessageChannel:channels(tasks),
    self:{location:{origin:'https://gallery.example'},postMessage:reply=>replies.push(reply)},Uint8Array,Number,Date,Math,Error,Object,Set,Map,
    createLegacyRestartReader,createFileHandleStore,createSourceRegistry};
  runInNewContext(readFileSync(new URL('./store-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,''),scope);
  async function run(operation,metadata={},buffers=[]){
    scope.self.onmessage({data:{id:replies.length+1,request:request(operation,metadata,buffers)}});
    await tasks.shift()();
    return replies.at(-1);
  }
  const bytes=new TextEncoder().encode('capy-drawing-v1');
  const deep=Array.from({length:9},(_,i)=>`L${i+1}`);
  for(const path of [`${deep.slice(0,8).join('/')}/Eighth.capy`,`${deep.join('/')}/Ninth.capy`,'.cache/inner/Hidden.capy','.recently-deleted/Gone.capy','Studies/Faces/Eyes/Iris.capy']) {
    assert.equal((await run('gallery-write',{path,no_replace:true},[bytes])).error,undefined);
  }
  const paths=Array.from((await run('gallery-list',{})).result.entries,e=>e.path);
  assert.ok(paths.includes(`${deep.slice(0,8).join('/')}/Eighth.capy`));
  assert.ok(paths.includes(deep.join('/')));
  assert.ok(!paths.includes(`${deep.join('/')}/Ninth.capy`));
  assert.ok(paths.includes('.recently-deleted/Gone.capy'));
  assert.ok(paths.includes('.cache')&&!paths.some(path=>path.startsWith('.cache/')));
  assert.equal((await run('gallery-rename',{from:'Studies',to:'Sketches',no_replace:true})).error,undefined);
  const renamed=Array.from((await run('gallery-list',{})).result.entries,e=>e.path).filter(path=>/^(Studies|Sketches)/.test(path));
  assert.deepEqual(renamed,['Sketches','Sketches/Faces','Sketches/Faces/Eyes','Sketches/Faces/Eyes/Iris.capy']);
});

test('gallery mutations serialize under capy-gallery navigator lock and broadcast changes',async()=>{
  const originalWorker=globalThis.Worker,originalNavigator=Object.getOwnPropertyDescriptor(globalThis,'navigator'),originalBc=globalThis.BroadcastChannel;
  const workers=[],lockLog=[],broadcasts=[];
  let lockChain=Promise.resolve();
  Object.defineProperty(globalThis,'navigator',{configurable:true,value:{locks:{request(name,optionsOrCb,maybeCb){
    const cb=typeof optionsOrCb==='function'?optionsOrCb:maybeCb;
    const run=lockChain.then(async()=>{lockLog.push(['enter',name]);try{return await cb({});}finally{lockLog.push(['exit',name]);}});
    lockChain=run.catch(()=>{});
    return run;
  }}}});
  globalThis.BroadcastChannel=class {
    constructor(name){this.name=name;}
    postMessage(msg){broadcasts.push([this.name,msg]);}
  };
  globalThis.Worker=class {
    constructor(){this.messages=[];workers.push(this);}
    postMessage(message){this.messages.push(message);}
    terminate(){}
    reply(message,result){this.onmessage({data:{id:message.id,result}});}
  };
  try {
    const run=createStoreWorker(()=>{});
    const first=run(request('gallery-write',{path:'A.capy'},[Uint8Array.of(1)]));
    const second=run(request('gallery-rename',{from:'A.capy',to:'B.capy'}));
    for(let i=0;i<6;i++)await Promise.resolve();
    assert.equal(workers[0].messages.length,1,'second mutation must wait for capy-gallery lock');
    workers[0].reply(workers[0].messages[0],{size:1,modified_ms:10});
    await first;
    for(let i=0;i<6;i++)await Promise.resolve();
    assert.equal(workers[0].messages.length,2,'second mutation starts after first exits lock');
    workers[0].reply(workers[0].messages[1],{ok:true});
    await second;
    assert.deepEqual(lockLog,[['enter','capy-gallery'],['exit','capy-gallery'],['enter','capy-gallery'],['exit','capy-gallery']]);
    assert.deepEqual(broadcasts,[['capy-gallery',{type:'changed'}],['capy-gallery',{type:'changed'}]]);
  } finally {
    globalThis.Worker=originalWorker;
    if(originalNavigator)Object.defineProperty(globalThis,'navigator',originalNavigator);else delete globalThis.navigator;
    if(originalBc)globalThis.BroadcastChannel=originalBc;else delete globalThis.BroadcastChannel;
  }
});

test('two tabs racing gallery-write with the same expected fingerprint preserve first writer and reject second with ConflictError',async()=>{
  const originalWorker=globalThis.Worker,originalNavigator=Object.getOwnPropertyDescriptor(globalThis,'navigator'),originalBc=globalThis.BroadcastChannel;
  const opfs=memoryOpfsRoot(),broadcasts=[];
  let lockChain=Promise.resolve();
  Object.defineProperty(globalThis,'navigator',{configurable:true,value:{locks:{request(_name,optionsOrCb,maybeCb){
    const cb=typeof optionsOrCb==='function'?optionsOrCb:maybeCb;
    const run=lockChain.then(()=>cb({}));
    lockChain=run.catch(()=>{});
    return run;
  }}}});
  globalThis.BroadcastChannel=class {
    constructor(name){this.name=name;}
    postMessage(msg){broadcasts.push([this.name,msg]);}
  };
  const workerSource=readFileSync(new URL('./store-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,'');
  globalThis.Worker=class {
    constructor(){
      const tasks=[];
      this.scope={navigator:{storage:{async getDirectory(){return opfs;}}},crypto:globalThis.crypto,MessageChannel:channels(tasks),
        self:{location:{origin:'https://gallery.example'},postMessage:data=>queueMicrotask(()=>this.onmessage?.({data}))},
        Uint8Array,Number,Date,Math,Error,Object,Set,Map,createLegacyRestartReader,createFileHandleStore,createSourceRegistry};
      runInNewContext(workerSource,this.scope);
      this.tasks=tasks;
    }
    postMessage(message){
      this.scope.self.onmessage({data:message});
      queueMicrotask(()=>{const task=this.tasks.shift();if(task)void task();});
    }
    terminate(){}
  };
  async function fingerprint(bytes){
    const digest=new Uint8Array(await globalThis.crypto.subtle.digest('SHA-256',bytes));
    return {bytes:bytes.byteLength,sha256:Array.from(digest,b=>b.toString(16).padStart(2,'0')).join('')};
  }
  try {
    const tabA=createStoreWorker(()=>{});
    const tabB=createStoreWorker(()=>{});
    const v1=new TextEncoder().encode('capy-drawing-v1');
    const vA=new TextEncoder().encode('capy-drawing-tab-a-edit');
    const vB=new TextEncoder().encode('capy-drawing-tab-b-edit');
    const vA2=new TextEncoder().encode('capy-drawing-tab-a-followup');

    await tabA(request('gallery-write',{path:'Shared.capy',no_replace:true},[v1.slice()]));
    const fp1=await fingerprint(v1);

    const [outcomeA,outcomeB]=await Promise.allSettled([
      tabA(request('gallery-write',{path:'Shared.capy',no_replace:false,expected:fp1},[vA.slice()])),
      tabB(request('gallery-write',{path:'Shared.capy',no_replace:false,expected:fp1},[vB.slice()])),
    ]);
    assert.equal(outcomeA.status,'fulfilled');
    assert.equal(outcomeB.status,'rejected');
    assert.equal(outcomeB.reason.name,'ConflictError');

    const stored=await tabB(request('gallery-read',{path:'Shared.capy'}));
    assert.equal(new TextDecoder().decode(stored.buffers[0]),'capy-drawing-tab-a-edit');

    const fpA=await fingerprint(vA);
    await tabA(request('gallery-write',{path:'Shared.capy',no_replace:false,expected:fpA},[vA2.slice()]));
    const updated=await tabA(request('gallery-read',{path:'Shared.capy'}));
    assert.equal(new TextDecoder().decode(updated.buffers[0]),'capy-drawing-tab-a-followup');

    await tabA(request('gallery-mkdir',{path:'.recently-deleted'}));
    await assert.rejects(tabA(request('gallery-read',{path:'.recently-deleted/.meta.json'})),{name:'NotFoundError'});
    await assert.rejects(tabA(request('gallery-read',{path:'Missing.capy'})),{name:'NotFoundError'});

    for(const path of ['Deleted.capy','Deleted stack/Page.capy']) {
      await assert.rejects(tabA(request('gallery-write',{path,no_replace:false,expected:fp1},[vB.slice()])),{name:'NotFoundError'});
    }
    const {entries}=await tabA(request('gallery-list'));
    assert.deepEqual(Array.from(entries,entry=>entry.path),['.recently-deleted','Shared.capy']);
    assert.ok(broadcasts.length>=3);
  } finally {
    globalThis.Worker=originalWorker;
    if(originalNavigator)Object.defineProperty(globalThis,'navigator',originalNavigator);else delete globalThis.navigator;
    if(originalBc)globalThis.BroadcastChannel=originalBc;else delete globalThis.BroadcastChannel;
  }
});

test('added directory handle supports probe permission states, write, rename, mkdir and list via createWritable',async()=>{
  const tasks=[],replies=[],opfs=memoryOpfsRoot(),extraDir=memoryOpfsRoot({external:true}),storedHandles=new Map();
  let permRw='granted',permRo='granted';
  extraDir.queryPermission=async({mode})=>mode==='readwrite'?permRw:permRo;
  const fakeIdb={
    open(){
      const req={};
      queueMicrotask(()=>{
        req.result={
          createObjectStore(){},
          transaction(_name,_mode){
            const tx={
              objectStore(){
                return {
                  put(val,key){storedHandles.set(key,val);},
                  get(key){const getReq={};queueMicrotask(()=>{getReq.result=storedHandles.get(key);getReq.onsuccess?.({target:getReq});});return getReq;},
                  delete(key){storedHandles.delete(key);},
                };
              },
            };
            queueMicrotask(()=>queueMicrotask(()=>tx.oncomplete?.()));
            return tx;
          },
          close(){},
        };
        req.onsuccess?.();
      });
      return req;
    },
  };
  const scope={navigator:{storage:{async getDirectory(){return opfs;}}},crypto:globalThis.crypto,MessageChannel:channels(tasks),
    self:{location:{origin:'https://gallery.example'},postMessage:reply=>replies.push(reply)},Uint8Array,Number,Date,Math,Error,Object,Set,Map,
    createLegacyRestartReader,
    createFileHandleStore:()=>createFileHandleStore({indexedDB:fakeIdb}),
    createSourceRegistry};
  runInNewContext(readFileSync(new URL('./store-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,''),scope);
  async function run(operation,metadata={},buffers=[],handles=[]){
    scope.self.onmessage({data:{id:replies.length+1,request:{...request(operation,metadata,buffers),handles}}});
    await tasks.shift()();
    return replies.at(-1);
  }

  const remembered=await run('remember-handles',{},[], [{uri:'dir:comics',handle:extraDir}]);
  assert.equal(remembered.error,undefined);
  assert.equal((await run('read-handle',{uri:'dir:comics'})).result,extraDir);
  assert.equal((await run('gallery-probe-dir',{dir_key:'dir:comics'})).result.access,'ready');

  const bytes=new TextEncoder().encode('comic-page-1');
  const updatedBytes=new TextEncoder().encode('comic-page-1-v2');
  assert.equal((await run('gallery-mkdir',{dir_key:'dir:comics',path:'Issue 1'})).error,undefined);
  assert.equal((await run('gallery-write',{dir_key:'dir:comics',path:'Issue 1/Page.capy',no_replace:true},[bytes])).error,undefined);
  assert.equal((await run('gallery-write',{dir_key:'dir:comics',path:'Issue 1/Page.capy',no_replace:false},[updatedBytes])).error,undefined);
  assert.equal((await run('gallery-rename',{dir_key:'dir:comics',from:'Issue 1/Page.capy',to:'Issue 1/Cover.capy',no_replace:true})).error,undefined);
  assert.equal((await run('gallery-rename',{dir_key:'dir:comics',from:'Issue 1',to:'Chapter 1',no_replace:true})).error,undefined);
  const listed=await run('gallery-list',{dir_key:'dir:comics'});
  assert.deepEqual(Array.from(listed.result.entries,e=>[e.path,e.directory]),[
    ['Chapter 1',true],
    ['Chapter 1/Cover.capy',false],
  ]);
  const readBack=await run('gallery-read',{dir_key:'dir:comics',path:'Chapter 1/Cover.capy'});
  assert.equal(new TextDecoder().decode(readBack.result.buffers[0]),'comic-page-1-v2');
  const opened=await run('gallery-file',{dir_key:'dir:comics',path:'Chapter 1/Cover.capy'});
  assert.equal(opened.result.buffers,undefined);
  assert.equal(new TextDecoder().decode(await opened.result.file.arrayBuffer()),'comic-page-1-v2');
  const chapterDir=await extraDir.getDirectoryHandle('Chapter 1');
  const coverHandle=await chapterDir.getFileHandle('Cover.capy');
  assert.ok(coverHandle._entry.writableCloses>=1);

  permRw='prompt';permRo='granted';
  assert.equal((await run('gallery-probe-dir',{dir_key:'dir:comics'})).result.access,'readonly');
  permRw='prompt';permRo='prompt';
  assert.equal((await run('gallery-probe-dir',{dir_key:'dir:comics'})).result.access,'unreachable');
  const blockedWrite=await run('gallery-write',{dir_key:'dir:comics',path:'Blocked.capy',no_replace:true},[bytes]);
  assert.equal(blockedWrite.errorName,'NotAllowedError');
  assert.equal((await run('gallery-probe-dir',{dir_key:'dir:missing'})).result.access,'unreachable');
  permRw=permRo='granted';
  const entries=extraDir.entries;
  extraDir.entries=async function*(){throw Object.assign(Error('Gone'),{name:'NotFoundError'});};
  assert.notEqual((await run('gallery-probe-dir',{dir_key:'dir:comics'})).result?.access,'ready','a folder that was unplugged or removed can’t be reached');
  extraDir.entries=entries;

  assert.equal((await run('forget-handle',{uri:'dir:comics'})).error,undefined);
  assert.equal((await run('read-handle',{uri:'dir:comics'})).result,undefined);
  assert.equal((await run('gallery-probe-dir',{dir_key:'dir:comics'})).result.access,'unreachable');
});

test('added folder failed write cleans up new empty entry, preserves existing file, streams moves and leaves user files untouched',async()=>{
  const tasks=[],replies=[],opfs=memoryOpfsRoot(),extraDir=memoryOpfsRoot({external:true}),storedHandles=new Map();
  extraDir.queryPermission=async()=>'granted';
  const fakeIdb={
    open(){
      const req={};
      queueMicrotask(()=>{
        req.result={
          createObjectStore(){},
          transaction(){
            const tx={
              objectStore(){
                return {
                  put(val,key){storedHandles.set(key,val);},
                  get(key){const getReq={};queueMicrotask(()=>{getReq.result=storedHandles.get(key);getReq.onsuccess?.({target:getReq});});return getReq;},
                  delete(key){storedHandles.delete(key);},
                };
              },
            };
            queueMicrotask(()=>queueMicrotask(()=>tx.oncomplete?.()));
            return tx;
          },
          close(){},
        };
        req.onsuccess?.();
      });
      return req;
    },
  };
  const scope={navigator:{storage:{async getDirectory(){return opfs;}}},crypto:globalThis.crypto,MessageChannel:channels(tasks),
    self:{location:{origin:'https://gallery.example'},postMessage:reply=>replies.push(reply)},Uint8Array,Number,Date,Math,Error,Object,Set,Map,Boolean,
    createLegacyRestartReader,
    createFileHandleStore:()=>createFileHandleStore({indexedDB:fakeIdb}),
    createSourceRegistry};
  runInNewContext(readFileSync(new URL('./store-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,''),scope);
  async function run(operation,metadata={},buffers=[],handles=[]){
    scope.self.onmessage({data:{id:replies.length+1,request:{...request(operation,metadata,buffers),handles}}});
    await tasks.shift()();
    return replies.at(-1);
  }

  assert.equal((await run('remember-handles',{},[], [{uri:'dir:work',handle:extraDir}])).error,undefined);

  extraDir._failWriteFor=new Set(['FailedNew.capy']);
  const failedNew=await run('gallery-write',{dir_key:'dir:work',path:'FailedNew.capy',no_replace:true},[new TextEncoder().encode('partial')]);
  assert.equal(failedNew.errorName,'QuotaExceededError');
  assert.equal(extraDir._files.has('FailedNew.capy'),false,'failed new write must not leave an empty file behind');

  const originalBytes=new TextEncoder().encode('original-drawing');
  assert.equal((await run('gallery-write',{dir_key:'dir:work',path:'Keep.capy',no_replace:true},[originalBytes])).error,undefined);
  extraDir._failWriteFor=new Set(['Keep.capy']);
  const failedOverwrite=await run('gallery-write',{dir_key:'dir:work',path:'Keep.capy',no_replace:false},[new TextEncoder().encode('broken')]);
  assert.equal(failedOverwrite.errorName,'QuotaExceededError');
  assert.equal(extraDir._files.has('Keep.capy'),true,'failed overwrite must preserve existing file');
  const readKept=await run('gallery-read',{dir_key:'dir:work',path:'Keep.capy'});
  assert.equal(new TextDecoder().decode(readKept.result.buffers[0]),'original-drawing');
  extraDir._failWriteFor.clear();

  const keepBeforeMove=await extraDir.getFileHandle('Keep.capy');
  const keepEntryBeforeMove=keepBeforeMove._entry;
  keepEntryBeforeMove.fileArrayBufferCalls=0;
  assert.equal((await run('gallery-rename',{dir_key:'dir:work',from:'Keep.capy',to:'Streamed.capy',no_replace:true})).error,undefined);
  assert.equal(keepEntryBeforeMove.fileArrayBufferCalls,0,'galleryMoveFile must stream the File/Blob instead of reading arrayBuffer into RAM');
  const movedHandle=await extraDir.getFileHandle('Streamed.capy');
  assert.equal(movedHandle._entry.writableBlobWrites,1);

  assert.equal((await run('gallery-mkdir',{dir_key:'dir:work',path:'Chapter 1'})).error,undefined);
  assert.equal((await run('gallery-write',{dir_key:'dir:work',path:'Chapter 1/Page.capy',no_replace:true},[new TextEncoder().encode('page-one')])).error,undefined);
  const chapterDir=await extraDir.getDirectoryHandle('Chapter 1');
  const notesHandle=await chapterDir.getFileHandle('notes.txt',{create:true});
  const notesWritable=await notesHandle.createWritable();
  await notesWritable.write(new TextEncoder().encode('user-notes'));
  await notesWritable.close();
  const refsDir=await chapterDir.getDirectoryHandle('refs',{create:true});
  const refHandle=await refsDir.getFileHandle('hero.jpg',{create:true});
  const refWritable=await refHandle.createWritable();
  await refWritable.write(new TextEncoder().encode('user-photo'));
  await refWritable.close();
  notesHandle._entry.fileArrayBufferCalls=0;
  refHandle._entry.fileArrayBufferCalls=0;

  assert.equal((await run('gallery-rename',{dir_key:'dir:work',from:'Chapter 1',to:'Chapter 2',no_replace:true})).error,undefined);
  const chapter2Dir=await extraDir.getDirectoryHandle('Chapter 2');
  assert.equal(chapter2Dir._files.has('Page.capy'),true);
  assert.equal(chapter2Dir._files.has('notes.txt'),false,'stack rename must not copy non-drawing user files');
  assert.equal(chapter2Dir._dirs.has('refs'),false,'stack rename must not recurse into user subdirectories');
  assert.equal(extraDir._dirs.has('Chapter 1'),true,'old folder stays when non-drawing user files remain');
  assert.equal(chapterDir._files.has('notes.txt'),true);
  assert.equal(chapterDir._dirs.has('refs'),true);
  assert.equal(refsDir._files.has('hero.jpg'),true);
  assert.equal(notesHandle._entry.fileArrayBufferCalls,0);
  assert.equal(refHandle._entry.fileArrayBufferCalls,0);

  const opfsFile=await run('gallery-write',{path:'PreserveTime.capy',no_replace:true},[new TextEncoder().encode('opfs-bytes')]);
  assert.equal(opfsFile.error,undefined);
  const galleryDir=await opfs.getDirectoryHandle('capy-gallery');
  const opfsHandle=await galleryDir.getFileHandle('PreserveTime.capy');
  opfsHandle._entry.modified=1_700_000_000_000;
  assert.equal((await run('gallery-rename',{from:'PreserveTime.capy',to:'PreservedTime.capy',no_replace:true})).error,undefined);
  const renamedOpfs=await galleryDir.getFileHandle('PreservedTime.capy');
  assert.equal(renamedOpfs._entry.modified,1_700_000_000_000,'OPFS move must preserve modified timestamp');
});

test('a file changed while it is written is left alone in an added folder and in browser storage',async()=>{
  const tasks=[],replies=[],opfs=memoryOpfsRoot(),added=memoryOpfsRoot({external:true});
  added.queryPermission=async()=>'granted';
  const scope={navigator:{storage:{async getDirectory(){return opfs;}}},crypto:globalThis.crypto,MessageChannel:channels(tasks),
    self:{location:{origin:'https://gallery.example'},postMessage:reply=>replies.push(reply)},Uint8Array,Number,Date,Math,Error,Object,Set,Map,Boolean,
    createLegacyRestartReader,createFileHandleStore:()=>({read:async()=>added}),createSourceRegistry};
  runInNewContext(readFileSync(new URL('./store-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,''),scope);
  const encode=text=>new TextEncoder().encode(text);
  const expected={bytes:6,sha256:Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',encode('opened'))),byte=>byte.toString(16).padStart(2,'0')).join('')};
  async function write(folder,dirKey) {
    scope.self.onmessage({data:{id:replies.length+1,request:request('gallery-write',{dir_key:dirKey,path:'Harbour.capy',no_replace:false,expected},[encode('from the canvas')])}});
    await tasks.shift()();
    const held=folder._files.get('Harbour.capy');
    return [replies.at(-1).errorName,held&&new TextDecoder().decode(held._entry.bytes),[...folder._files.keys()].filter(name=>name.startsWith('.tmp-')).length];
  }
  for(const [folder,dirKey] of [[added,'dir:work'],[await opfs.getDirectoryHandle('capy-gallery',{create:true}),null]]) {
    const {_entry:file}=await folder.getFileHandle('Harbour.capy',{create:true});
    file.bytes=encode('opened');
    const changeWhileWritten=change=>{
      const getFileHandle=folder.getFileHandle;
      folder.getFileHandle=async(name,options)=>{
        const handle=await getFileHandle(name,options);
        const open=dirKey?'createWritable':'createSyncAccessHandle',original=handle[open];
        handle[open]=async()=>{handle[open]=original;folder.getFileHandle=getFileHandle;const output=await original();change();return output;};
        return handle;
      };
    };
    changeWhileWritten(()=>{file.bytes=encode('from another app');});
    assert.deepEqual(await write(folder,dirKey),['ConflictError','from another app',0]);
    file.bytes=encode('opened');
    changeWhileWritten(()=>folder._files.delete('Harbour.capy'));
    assert.deepEqual(await write(folder,dirKey),['NotFoundError',undefined,0]);
  }
});

test('OPFS thumbnail cache RPCs store headers, prioritize reads, touch mtime and bypass gallery locks',async()=>{
  const tasks=[],replies=[],opfs=memoryOpfsRoot();
  const scope={navigator:{storage:{async getDirectory(){return opfs;}}},crypto:globalThis.crypto,MessageChannel:channels(tasks),
    self:{location:{origin:'https://gallery.example'},postMessage:reply=>replies.push(reply)},Uint8Array,Array,Number,Date,Math,Error,Object,Set,Map,Boolean,
    createLegacyRestartReader,createFileHandleStore,createSourceRegistry};
  runInNewContext(readFileSync(new URL('./store-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,''),scope);
  async function run(operation,metadata={},buffers=[]){
    scope.self.onmessage({data:{id:replies.length+1,request:request(operation,metadata,buffers)}});
    await tasks.shift()();
    return replies.at(-1);
  }

  const payload=Uint8Array.of(67,84,72,50,1,0,0,0,2,0,0,0,3,9,8,7,6);
  const name='000000000000002a_1000_512.thumb';
  const written=await run('thumb-write',{name},[payload.slice()]);
  assert.equal(written.error,undefined);
  assert.ok(Number.isSafeInteger(written.result.modified_ms));

  const thumbsDir=await opfs.getDirectoryHandle('capy-thumbnails');
  const handle=await thumbsDir.getFileHandle(name);
  assert.equal(handle._entry.openSync,0);
  handle._entry.fileArrayBufferCalls=0;
  await thumbsDir.getFileHandle('.tmp-crashed-write',{create:true});

  const listed=await run('thumb-list',{});
  assert.equal(listed.error,undefined);
  assert.equal(listed.result.entries.length,1);
  assert.equal(listed.result.entries[0].name,name);
  assert.equal(listed.result.entries[0].size,payload.byteLength);
  assert.deepEqual(listed.result.entries[0].header,Array.from(payload.slice(0,13)));
  assert.equal(handle._entry.fileArrayBufferCalls,0,'thumb-list must read only the 13-byte header slice');
  assert.equal(thumbsDir._files.has('.tmp-crashed-write'),false,'thumb-list must remove leftover .tmp- files when no write is in flight');

  let sharedHeld=true;
  scope.navigator.locks={request(lockName,options,cb){
    assert.equal(lockName,'capy-thumbnails-write');
    if(options.mode==='exclusive'&&options.ifAvailable)return Promise.resolve(cb(sharedHeld?null:{}));
    return Promise.resolve(cb({}));
  }};
  await thumbsDir.getFileHandle('.tmp-other-tab-write',{create:true});
  const whileBusy=await run('thumb-list',{});
  assert.equal(whileBusy.result.entries.length,1);
  assert.equal(thumbsDir._files.has('.tmp-other-tab-write'),true,'thumb-list must leave .tmp- files alone while another tab holds the shared write lock');
  sharedHeld=false;
  const afterIdle=await run('thumb-list',{});
  assert.equal(afterIdle.result.entries.length,1);
  assert.equal(thumbsDir._files.has('.tmp-other-tab-write'),false,'thumb-list removes .tmp- leftovers once no tab holds the shared write lock');
  delete scope.navigator.locks;

  const hit=await run('thumb-read',{name,max_bytes:1024});
  assert.equal(hit.error,undefined);
  assert.equal(hit.result.found,true);
  assert.deepEqual(Array.from(hit.result.buffers[0]),Array.from(payload));

  const oversized=await run('thumb-read',{name,max_bytes:8});
  assert.equal(oversized.result.found,true);
  assert.equal(oversized.result.oversized,true);

  const missing=await run('thumb-read',{name:'00000000000000ff_1_1.thumb',max_bytes:1024});
  assert.equal(missing.result.found,false);

  handle._entry.modified=1_000;
  const touched=await run('thumb-touch',{name});
  assert.equal(touched.error,undefined);
  assert.equal(handle._entry.openSync,0);
  assert.ok(handle._entry.modified>1_000,'thumb-touch must advance lastModified');
  const afterTouch=await run('thumb-read',{name,max_bytes:1024});
  assert.deepEqual(Array.from(afterTouch.result.buffers[0]),Array.from(payload));

  const nested=await run('thumb-read',{name:'sub/bad.thumb',max_bytes:1024});
  assert.equal(nested.error,'Invalid thumbnail cache member');

  replies.length=0;
  scope.self.onmessage({data:{id:1,request:request('thumb-write',{name:'0000000000000002_1_1.thumb'},[payload.slice()])}});
  scope.self.onmessage({data:{id:2,request:request('thumb-read',{name,max_bytes:1024})}});
  scope.self.onmessage({data:{id:3,request:request('thumb-list',{})}});
  for(let i=0;i<3;i++)await tasks.shift()();
  assert.deepEqual(replies.map(r=>r.id),[2,3,1],'thumb reads and lists must preempt queued thumb writes');

  assert.equal((await run('thumb-remove',{name})).error,undefined);
  assert.equal((await run('thumb-read',{name,max_bytes:1024})).result.found,false);

  const manyNames=[];
  for(let i=0;i<24;i++) {
    const entryName=`${(i+10).toString(16).padStart(16,'0')}_2000_128.thumb`;
    manyNames.push(entryName);
    const bytes=payload.slice();bytes[4]=i;
    assert.equal((await run('thumb-write',{name:entryName},[bytes])).error,undefined);
  }
  let inFlight=0,maxInFlight=0;
  const pendingReads=[];
  for(const entryName of manyNames) {
    const fileHandle=await thumbsDir.getFileHandle(entryName);
    const origGetFile=fileHandle.getFile.bind(fileHandle);
    fileHandle.getFile=async()=>{
      inFlight++;maxInFlight=Math.max(maxInFlight,inFlight);
      await new Promise(resolve=>pendingReads.push(resolve));
      inFlight--;
      return origGetFile();
    };
  }
  scope.self.onmessage({data:{id:replies.length+1,request:request('thumb-list',{})}});
  const parallelRun=tasks.shift()();
  for(let turn=0;turn<200&&pendingReads.length<16;turn++)await Promise.resolve();
  assert.equal(maxInFlight,16,'thumb-list must bound header reads to 16 in flight');
  while(pendingReads.length) {
    const release=pendingReads.pop();
    release();
    for(let turn=0;turn<10;turn++)await Promise.resolve();
  }
  await parallelRun;
  assert.equal(maxInFlight,16,'thumb-list must never exceed 16 concurrent header reads');
  const parallelReply=replies.at(-1);
  assert.equal(parallelReply.error,undefined);
  assert.deepEqual(
    parallelReply.result.entries.map(e=>e.name),
    ['0000000000000002_1_1.thumb',...manyNames],
    'parallel thumb-list must preserve directory iteration order even when later entries finish first',
  );

  const originalWorker=globalThis.Worker,originalNavigator=Object.getOwnPropertyDescriptor(globalThis,'navigator'),originalBc=globalThis.BroadcastChannel;
  const locks=[],broadcasts=[],workers=[];
  Object.defineProperty(globalThis,'navigator',{configurable:true,value:{locks:{request(lockName,_o,cb){locks.push(lockName);return (typeof _o==='function'?_o:cb)({});}}}});
  globalThis.BroadcastChannel=class {postMessage(msg){broadcasts.push(msg);}};
  globalThis.Worker=class {
    constructor(){this.messages=[];workers.push(this);}
    postMessage(message){this.messages.push(message);queueMicrotask(()=>this.onmessage({data:{id:message.id,result:{ok:true}}}));}
    terminate(){}
  };
  try {
    const client=createStoreWorker(()=>{});
    await client(request('thumb-write',{name},[payload.slice()]));
    await client(request('thumb-remove',{name}));
    assert.deepEqual(locks,[],'thumbnail cache operations must not take the capy-gallery lock');
    assert.deepEqual(broadcasts,[],'thumbnail cache operations must not broadcast gallery mutations');
  } finally {
    globalThis.Worker=originalWorker;
    if(originalNavigator)Object.defineProperty(globalThis,'navigator',originalNavigator);else delete globalThis.navigator;
    if(originalBc)globalThis.BroadcastChannel=originalBc;else delete globalThis.BroadcastChannel;
  }
});

test('worker read_heads skips listed and empty retired dirs and caps legacy reads',async()=>{
  const tasks=[],replies=[],opfs=memoryOpfsRoot();
  const scope={navigator:{storage:{async getDirectory(){return opfs;}}},crypto:globalThis.crypto,MessageChannel:channels(tasks),
    self:{location:{origin:'https://heads.example'},postMessage:reply=>replies.push(reply)},Uint8Array,Array,Number,Date,Math,Error,Object,Set,Map,Boolean,
    createLegacyRestartReader,createFileHandleStore,createSourceRegistry};
  runInNewContext(readFileSync(new URL('./store-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,''),scope);
  async function run(operation,metadata={},buffers=[]){
    scope.self.onmessage({data:{id:replies.length+1,request:request(operation,metadata,buffers)}});
    await tasks.shift()();
    return replies.at(-1);
  }
  const writeFile=async(dir,name,bytes)=>{
    const h=await dir.getFileHandle(name,{create:true});
    const w=await h.createSyncAccessHandle();w.write(bytes,{at:0});w.close();
  };
  const storeRoot=await opfs.getDirectoryHandle('capy-session-store',{create:true});
  const drawings=await storeRoot.getDirectoryHandle('drawings',{create:true});
  const live=await drawings.getDirectoryHandle('live',{create:true});
  await writeFile(live,'head.0',Uint8Array.of(1,2,3));
  const emptyRet=await drawings.getDirectoryHandle('retired_empty',{create:true});
  await writeFile(emptyRet,'.retired',new Uint8Array(0));
  await writeFile(emptyRet,'.lock',new Uint8Array(0));
  const dirtyRet=await drawings.getDirectoryHandle('retired_dirty',{create:true});
  await writeFile(dirtyRet,'.retired',new Uint8Array(0));
  await writeFile(dirtyRet,'head.1',Uint8Array.of(9));
  const retiring=await drawings.getDirectoryHandle('retiring',{create:true});
  await writeFile(retiring,'.retiring',Uint8Array.of(1));
  const normal=await drawings.getDirectoryHandle('normal',{create:true});
  await writeFile(normal,'head.0',Uint8Array.of(10,11));
  await writeFile(normal,'head.1',Uint8Array.of(12,13));
  await writeFile(normal,'head.json',Uint8Array.of(99));
  const upgrade=await drawings.getDirectoryHandle('upgrade',{create:true});
  await writeFile(upgrade,'head.1',Uint8Array.of(5));
  await writeFile(upgrade,'head.json',Uint8Array.of(7,8));
  const oversized=await drawings.getDirectoryHandle('oversized',{create:true});
  await writeFile(oversized,'head.json',new Uint8Array(2000));
  const overHandle=await oversized.getFileHandle('head.json');
  overHandle._entry.fileArrayBufferCalls=0;

  const res=await run('read_heads',{skip:['live'],slot_bytes:2048,legacy_bytes:1024});
  assert.equal(res.error,undefined);
  const byKey=new Map(res.result.entries.map(e=>[e.key,e]));
  assert.equal(byKey.has('live'),false);
  assert.deepEqual({...byKey.get('retired_empty')},{key:'retired_empty',empty_retired:true,retiring:false,head0:null,head1:null,legacy:null});
  assert.deepEqual({...byKey.get('retired_dirty')},{key:'retired_dirty',empty_retired:false,retiring:true,head0:null,head1:null,legacy:null});
  assert.deepEqual({...byKey.get('retiring')},{key:'retiring',empty_retired:false,retiring:true,head0:null,head1:null,legacy:null});
  assert.deepEqual(Array.from(byKey.get('normal').head0),[10,11]);
  assert.deepEqual(Array.from(byKey.get('normal').head1),[12,13]);
  assert.equal(byKey.get('normal').legacy,null);
  assert.deepEqual(Array.from(byKey.get('upgrade').head1),[5]);
  assert.deepEqual(Array.from(byKey.get('upgrade').legacy),[7,8]);
  assert.equal(byKey.get('oversized').legacy.byteLength,1025);
  assert.equal(overHandle._entry.fileArrayBufferCalls,0,'oversized head.json must not read file body');
});

test('worker read_heads skips unreadable folder without stopping other folders',async()=>{
  const tasks=[],replies=[],opfs=memoryOpfsRoot();
  const scope={navigator:{storage:{async getDirectory(){return opfs;}}},crypto:globalThis.crypto,MessageChannel:channels(tasks),
    self:{location:{origin:'https://heads.example'},postMessage:reply=>replies.push(reply)},Uint8Array,Array,Number,Date,Math,Error,Object,Set,Map,Boolean,
    createLegacyRestartReader,createFileHandleStore,createSourceRegistry};
  runInNewContext(readFileSync(new URL('./store-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,''),scope);
  async function run(operation,metadata={},buffers=[]){
    scope.self.onmessage({data:{id:replies.length+1,request:request(operation,metadata,buffers)}});
    await tasks.shift()();
    return replies.at(-1);
  }
  const writeFile=async(dir,name,bytes)=>{
    const h=await dir.getFileHandle(name,{create:true});
    const w=await h.createSyncAccessHandle();w.write(bytes,{at:0});w.close();
  };
  const storeRoot=await opfs.getDirectoryHandle('capy-session-store',{create:true});
  const drawings=await storeRoot.getDirectoryHandle('drawings',{create:true});
  const good1=await drawings.getDirectoryHandle('good1',{create:true});
  await writeFile(good1,'head.0',Uint8Array.of(1,2));
  const broken=await drawings.getDirectoryHandle('broken',{create:true});
  await writeFile(broken,'head.0',Uint8Array.of(3,4));
  const brokenHandle=await broken.getFileHandle('head.0');
  brokenHandle.getFile=async()=>{throw Object.assign(new Error('disk read failed'),{name:'NotReadableError'});};
  const good2=await drawings.getDirectoryHandle('good2',{create:true});
  await writeFile(good2,'head.1',Uint8Array.of(5,6));

  const res=await run('read_heads',{skip:[],slot_bytes:2048,legacy_bytes:1024});
  assert.equal(res.error,undefined,'unreadable folder must not fail read_heads');
  const byKey=new Map(res.result.entries.map(e=>[e.key,e]));
  assert.equal(byKey.has('broken'),false,'unreadable folder is omitted');
  assert.deepEqual(Array.from(byKey.get('good1').head0),[1,2]);
  assert.deepEqual(Array.from(byKey.get('good2').head1),[5,6]);
});

test('worker read_metadata returns both slots and every generation of a list another tab holds',async()=>{
  const tasks=[],replies=[],opfs=memoryOpfsRoot();
  const scope={navigator:{storage:{async getDirectory(){return opfs;}}},crypto:globalThis.crypto,MessageChannel:channels(tasks),
    self:{location:{origin:'https://lists.example'},postMessage:reply=>replies.push(reply)},Uint8Array,Array,Number,Date,Math,Error,Object,Set,Map,Boolean,
    createLegacyRestartReader,createFileHandleStore,createSourceRegistry};
  runInNewContext(readFileSync(new URL('./store-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,''),scope);
  async function read(name){
    scope.self.onmessage({data:{id:replies.length+1,request:request('read_metadata',{name,slot_bytes:4,generation_bytes:3})}});
    await tasks.shift()();
    return replies.at(-1);
  }
  const writeFile=async(dir,name,bytes)=>{const file=await dir.getFileHandle(name,{create:true}),handle=await file.createSyncAccessHandle();handle.write(bytes,{at:0});handle.close();};
  const windows=await (await opfs.getDirectoryHandle('capy-session-store',{create:true})).getDirectoryHandle('windows',{create:true});
  const plain=value=>JSON.parse(JSON.stringify(value,(_,entry)=>ArrayBuffer.isView(entry)?Array.from(entry):entry));

  await windows.getDirectoryHandle('new',{create:true});
  assert.deepEqual(plain((await read('windows/new')).result),{head0:null,head1:null,set_aside:false,generations:[]});

  const busy=await windows.getDirectoryHandle('busy',{create:true}),generations=await busy.getDirectoryHandle('generations',{create:true});
  await writeFile(busy,'head.0',Uint8Array.of(1,2,3,4));await writeFile(busy,'head.1',Uint8Array.of(5,6,7,8,9,10));
  await writeFile(generations,'a.json',Uint8Array.of(1,2));await writeFile(generations,'b.json',Uint8Array.of(1,2,3,4,5));
  assert.deepEqual(plain((await read('windows/busy')).result),{head0:[1,2,3,4],head1:[0,0,0,0,0],set_aside:false,
    generations:[{name:'a.json',bytes:[1,2]},{name:'b.json',bytes:[0,0,0,0]}]});
  await writeFile(busy,'.damaged',new Uint8Array(0));
  assert.equal((await read('windows/busy')).result.set_aside,true);
  assert.notEqual((await read('windows/gone')).error,undefined);
});
