import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';
import {createRasterWorker} from './raster-worker-client.js';
import {postTransferred,releaseTransferred,backingOffer} from './raster-transfer.js';
import {observeColorWorkers,waitForColorCapture} from '../../tools/visual/color-panel.mjs';

function fixture(module) {
  const original=Object.fromEntries(['Worker','setTimeout','clearTimeout','setInterval','clearInterval'].map(k=>[k,globalThis[k]]));
  let now=0,next=0;const timers=new Map(),workers=[];
  const schedule=(callback,delay,interval=false)=>{const id=++next;timers.set(id,{callback,at:now+delay,interval:interval?delay:0});return id;};
  globalThis.setTimeout=(f,d)=>schedule(f,d);globalThis.setInterval=(f,d)=>schedule(f,d,true);
  globalThis.clearTimeout=globalThis.clearInterval=id=>timers.delete(id);
  globalThis.Worker=class {
    constructor(){this.messages=[];this.terminated=false;workers.push(this);}
    postMessage(message,transfer){assert.equal(this.terminated,false);if(this.postError)throw this.postError;this.messages.push(message);(this.transfers??=[]).push(transfer);}
    terminate(){this.terminated=true;}
    addEventListener(name,callback){(this.listeners??=[]).push([name,callback]);}
    reply(result,extra={}){const event={data:{id:this.messages.at(-1).id,result,...extra}};for(const [name,callback]of this.listeners??[])if(name==='message')callback(event);this.onmessage(event);}
    error(){this.onerror({preventDefault(){},message:'worker failed'});}
  };
  const events=[],run=createRasterWorker(module,event=>events.push(event));
  return {run,workers,events,async flush(){for(let i=0;i<4;i++)await Promise.resolve();},
    async advance(delay){const end=now+delay;while(true){const ready=[...timers].filter(([,t])=>t.at<=end).sort((a,b)=>a[1].at-b[1].at)[0];if(!ready)break;const [id,t]=ready;now=t.at;if(!t.interval)timers.delete(id);t.callback();if(t.interval&&timers.has(id))t.at+=t.interval;await this.flush();}now=end;},
    close(){for(const [k,v]of Object.entries(original))globalThis[k]=v;}};
}
async function withFixture(body){const f=fixture();try{await body(f);}finally{f.close();}}
const request=(operation='snapshot',extra={})=>({operation,metadata:'{}',buffers:[],...(operation==='read'?{file:new Blob(['input'])}:{}),...extra});

for(const fail of [false,true])test(`wire reservations release after ${fail?'failed':'successful'} postMessage`,()=>{
  const buffers=[new Uint8Array(4)];let released=0,posted=false;
  buffers.admission={release(){assert.equal(posted,true);released++;}};
  const post=()=>{assert.equal('admission' in buffers,false);posted=true;if(fail)throw Error('post failed');return 'posted';};
  if(fail)assert.throws(()=>postTransferred(buffers,post),/post failed/);
  else assert.equal(postTransferred(buffers,post),'posted');
  assert.equal(released,1);
});

for(const failure of ['cleanup','transfer-list','post',null])test(`worker packed output releases its reservation after ${failure??'success'}`,async()=>{
  let released=0,closed=0,unlocked=0;const replies=[],buffers=[new Uint8Array(4)];
  buffers.admission={release(){released++;}};
  const result={buffers};if(failure==='transfer-list')Object.defineProperty(result,'preview',{get(){throw Error('transfer-list failed');}});
  const scope={Uint8Array,postTransferred,releaseTransferred,backingOffer,init:async()=>({memory:{buffer:new ArrayBuffer(8)}}),wasm:{configure_gpu_diagnostics(){},async raster_worker_output(){return result;}},
    self:{postMessage(message){if(failure==='post'&&message.result)throw Error('post failed');replies.push(message);}},
    job:{offset:16,raw:{close(){closed++;}},root:{async removeEntry(){if(failure==='cleanup')throw Error('cleanup failed');}},release(){unlocked++;}}};
  const source=readFileSync(new URL('./raster-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,'');
  runInNewContext(source+'\noutputs.set("output",job);globalThis.executeOutput=execute;',scope);
  await scope.executeOutput({id:1,request:{operation:'output-encode',metadata:JSON.stringify({token:'output',extent:[1,1],preview:true}),buffers:[]}});
  assert.equal(released,1,'Every produced packed result releases its reservation exactly once');
  assert.equal(closed,1);assert.equal(unlocked,1);assert.equal(replies.length,1);
  if(failure)assert.match(replies[0].error,new RegExp(failure+' failed'));else assert.equal(replies[0].result,result);
});

test('export preset worker rejects a stale expected library without replacing current storage',async()=>{
  let current=new Uint8Array([2]),writes=0,aborts=0;
  const database={objectStoreNames:{contains:()=>true},close(){},transaction(){
    const transaction={error:null,abort(){aborts++;queueMicrotask(()=>transaction.onabort());}};
    const store={transaction,get(){
      const request={result:current,error:null};queueMicrotask(()=>request.onsuccess());
      queueMicrotask(()=>{if(!aborts)transaction.oncomplete();});return request;
    },put(next){writes++;current=next;}};
    transaction.objectStore=()=>store;return transaction;
  }};
  const scope={Uint8Array,queueMicrotask,indexedDB:{open(){
    const request={result:database};queueMicrotask(()=>request.onsuccess());return request;
  }},wasm:{raster_worker_export_presets(_metadata,[stored,expected,next]){
    if(stored[0]!==expected[0])throw {color_feature_error:'PresetChanged'};
    return next;
  }},self:{postMessage(){}}};
  const source=readFileSync(new URL('./raster-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,'');
  runInNewContext(source+'\nglobalThis.writeExportPresets=exportPresets;',scope);
  await assert.rejects(scope.writeExportPresets('{"operation":"write"}',[new Uint8Array([1]),new Uint8Array([3])]),error=>error.color_feature_error==='PresetChanged');
  assert.equal(writes,0);assert.equal(aborts,1);assert.equal(current[0],2);
});

test('sender reservations release before a raster worker replies',()=>withFixture(async f=>{
  const buffers=[new Uint8Array(4)];let released=0;
  buffers.admission={release(){released++;}};
  const pending=f.run(request('snapshot',{buffers}));
  assert.equal(released,1);assert.equal('admission' in f.workers[0].messages[0].request.buffers,false);
  f.workers[0].reply('result');assert.equal(await pending,'result');assert.equal(released,1);
}));

test('encoded inputs clone their Blob without a whole-input buffer transfer',()=>withFixture(async f=>{
  const file=new Blob([new Uint8Array(9*1024*1024)]);
  file.arrayBuffer=()=>{throw Error('Whole file read');};
  const pending=f.run(request('read',{file})),worker=f.workers[0];
  assert.equal(worker.messages[0].request.file,file);
  assert.deepEqual(worker.messages[0].request.buffers,[]);
  assert.deepEqual(worker.transfers[0],[]);
  worker.reply('opened');assert.equal(await pending,'opened');
  assert.equal(worker.terminated,true);
}));

test('invalid Blob inputs fail before a file worker is created',()=>withFixture(async f=>{
  await assert.rejects(f.run(request('read',{file:{size:4}})),/Invalid file read input/);
  assert.equal(f.workers.length,0);
}));

test('each worker receives the shared compiled module once, including idle replacements',async()=>{
  const module=new WebAssembly.Module(new Uint8Array([0,97,115,109,1,0,0,0])),f=fixture(module);
  try{
    const first=f.run(request());assert.equal(f.workers[0].messages[0].module,module);f.workers[0].reply('first');await first;
    const repeated=f.run(request());assert.equal(f.workers[0].messages[1].module,undefined);f.workers[0].reply('repeat');await repeated;
    await f.advance(5000);
    const next=f.run(request());assert.equal(f.workers[1].messages[0].module,module);f.workers[1].reply('next');await next;
    const file=f.run(request('fingerprint'));assert.equal(f.workers[2].messages[0].module,module);f.workers[2].reply('fingerprint');assert.equal(await file,'fingerprint');
  }finally{f.close();}
});

for(const kind of ['device_lost','out_of_memory','panic'])test(`${kind} reports the worker cause and rejects immediately without retiring a parallel output`,()=>withFixture(async f=>{
  const role=kind==='panic'?'runtime':'worker',message=kind==='panic'?'Pipeline used before preparation':'allocation failure';
  const output=f.run(request('output-begin'));f.workers[0].reply('output');await output;
  const pending=f.run(request()),worker=f.workers[1];
  const rejected=assert.rejects(pending,{message:`Raster worker ${kind==='panic'?'runtime':'GPU'} stopped: ${message}`});
  worker.onmessage({data:{gpu_event:{role,kind,message,wasm_bytes:1000}}});
  await rejected;
  assert.equal(worker.terminated,true);
  assert.equal(f.workers[0].terminated,false);
  assert.deepEqual(f.events[0],{role,kind,message,wasm_bytes:1000,worker:'analysis:3',operations:['snapshot']});
  worker.reply('late');
  const retry=f.run(request());f.workers[2].reply('recovered');assert.equal(await retry,'recovered');
}));

test('validation events retain diagnostics while an otherwise successful worker continues',()=>withFixture(async f=>{
  const pending=f.run(request()),worker=f.workers[0];
  worker.onmessage({data:{gpu_event:{role:'worker',kind:'validation',message:'shader details'}}});
  assert.equal(worker.terminated,false);assert.equal(f.events.length,1);
  worker.reply('result');assert.equal(await pending,'result');
}));

test('a late failure cannot detach a replacement worker with the same role',()=>withFixture(async f=>{
  const first=f.run(request('encode')),old=f.workers[0];
  const rejected=assert.rejects(first,/worker failed/);old.error();await rejected;
  const next=f.run(request('encode')),current=f.workers[1];
  old.error();current.reply('next');assert.equal(await next,'next');
  const last=f.run(request('encode'));assert.equal(f.workers.length,2);
  current.reply('last');assert.equal(await last,'last');
}));

test('idle retirement ignores late errors after the file worker is replaced',()=>withFixture(async f=>{
  const first=f.run(request('fingerprint')),old=f.workers[0];
  old.reply('first',{retire:true});await first;await f.advance(5000);
  assert.equal(old.terminated,true);
  const next=f.run(request('fingerprint')),current=f.workers[1];
  old.error();current.reply('next');assert.equal(await next,'next');
  const last=f.run(request('fingerprint'));assert.equal(f.workers.length,2);
  current.reply('last');assert.equal(await last,'last');
}));

test('successful idle analysis worker is reused and expires after five seconds',()=>withFixture(async f=>{
  const first=f.run(request());f.workers[0].reply('first');assert.equal(await first,'first');assert.equal(f.workers[0].terminated,false);
  await f.advance(4999);const second=f.run(request());assert.equal(f.workers.length,1);f.workers[0].reply('second');assert.equal(await second,'second');
  await f.advance(5000);assert.equal(f.workers[0].terminated,true);
  const third=f.run(request());assert.equal(f.workers.length,2);f.workers[1].reply('third');assert.equal(await third,'third');
}));

test('concurrent analysis jobs have separate ownership and retain at most one idle worker',()=>withFixture(async f=>{
  const first=f.run(request()),second=f.run(request());assert.equal(f.workers.length,2);
  f.workers[1].reply('second');assert.equal(await second,'second');assert.equal(f.workers[0].terminated,false);
  f.workers[0].reply('first');assert.equal(await first,'first');assert.equal(f.workers.filter(w=>!w.terminated).length,1);
}));

test('analysis cancellation retires only its worker and ignores late replies',()=>withFixture(async f=>{
  let cancelled=false;const first=f.run(request('snapshot',{cancelled:()=>cancelled}));const rejected=assert.rejects(first,{name:'AbortError'});
  const second=f.run(request());cancelled=true;await f.advance(50);await rejected;assert.equal(f.workers[0].terminated,true);assert.equal(f.workers[1].terminated,false);
  f.workers[0].reply('late');f.workers[1].reply('second');assert.equal(await second,'second');
  const third=f.run(request());assert.equal(f.workers.length,2);f.workers[1].reply('third');assert.equal(await third,'third');
}));

test('failed oversized and timed out analysis workers are never reused',()=>withFixture(async f=>{
  for(const reason of ['reply','crash','oversized','timeout']) {
    const index=f.workers.length;const pending=f.run(request());const worker=f.workers.at(-1);
    const result=reason==='oversized'?pending:assert.rejects(pending);
    if(reason==='reply')worker.reply(undefined,{error:'bad result'});else if(reason==='crash')worker.error();else if(reason==='oversized')worker.reply('large',{retire:true});else await f.advance(180000);
    await result;assert.equal(worker.terminated,true,reason);
    const next=f.run(request());assert.equal(f.workers.length,index+2,reason);f.workers.at(-1).reply('small',{retire:true});await next;
  }
}));

test('analysis cancellation leaves an independent output job usable',()=>withFixture(async f=>{
  const output=f.run(request('output-begin'));f.workers[0].reply('owned-output');assert.equal(await output,'owned-output');
  let cancelled=false;const analysis=f.run(request('snapshot',{cancelled:()=>cancelled}));const rejected=assert.rejects(analysis,{name:'AbortError'});cancelled=true;await f.advance(50);await rejected;assert.equal(f.workers[0].terminated,false);
  const encoded=f.run(request('output-encode',{metadata:JSON.stringify({token:'owned-output'})}));assert.equal(f.workers.length,2);assert.equal(f.workers[0].messages.at(-1).request.operation,'output-encode');f.workers[0].reply('bytes');assert.equal(await encoded,'bytes');
  const closed=f.run(request('output-close',{metadata:'owned-output'}));f.workers[0].reply(true);assert.equal(await closed,true);assert.equal(f.workers[0].terminated,true);
}));

test('failed postMessage preserves its error and never retires another active job',()=>withFixture(async f=>{
  const warm=f.run(request());f.workers[0].reply('warm');await warm;
  const error=new Error('transfer rejected');f.workers[0].postError=error;
  await assert.rejects(f.run(request()),e=>e===error);assert.equal(f.workers[0].terminated,true);
  const active=f.run(request());const failed=f.run(request());const rejection=assert.rejects(failed,{message:'worker failed'});
  f.workers[2].error();await rejection;assert.equal(f.workers[1].terminated,false);
  f.workers[1].reply('active');assert.equal(await active,'active');
}));

test('already cancelled analysis sends nothing and preserves a parallel output owner',()=>withFixture(async f=>{
  const output=f.run(request('output-begin'));f.workers[0].reply('output');await output;
  await assert.rejects(f.run(request('snapshot',{cancelled:()=>true})),{name:'AbortError'});
  assert.equal(f.workers[1].messages.length,0);assert.equal(f.workers[1].terminated,true);
  assert.equal(f.workers[0].terminated,false);
  const encoded=f.run(request('output-encode',{metadata:JSON.stringify({token:'output'})}));
  f.workers[0].reply('encoded');assert.equal(await encoded,'encoded');
  const next=f.run(request());assert.equal(f.workers.length,3);f.workers[2].reply('next');assert.equal(await next,'next');
}));


test('manual save retains its output owner until publication completes',()=>withFixture(async f=>{
  const pending=f.run(request('write')),worker=f.workers[0];worker.reply({token:'archive',blob:new Blob(['exact archive'])});
  const output=await pending;assert.equal(worker.terminated,false);assert.equal(await output.blob.text(),'exact archive');
  const closed=f.run(request('output-close',{metadata:output.token}));worker.reply(true);assert.equal(await closed,true);
  assert.deepEqual(worker.messages.map(m=>m.request.operation),['write','output-close']);assert.equal(worker.terminated,true);
}));

test('separate save outputs retain independent owners',()=>withFixture(async f=>{
  const first=f.run(request('write')),a=f.workers[0];a.reply({token:'first',blob:new Blob(['first'])});await first;
  const second=f.run(request('write')),b=f.workers[1];b.reply({token:'second',blob:new Blob(['second'])});await second;
  await assert.rejects(f.run(request('write')),/Finish the current output/);
  const closeFirst=f.run(request('output-close',{metadata:'first'}));a.reply(true);await closeFirst;
  assert.equal(a.terminated,true);assert.equal(b.terminated,false);
  const closeSecond=f.run(request('output-close',{metadata:'second'}));b.reply(true);await closeSecond;assert.equal(b.terminated,true);
}));

test('failed saves release archive workers and file operations reuse their owner',()=>withFixture(async f=>{
  const pending=f.run(request('write'));const rejected=assert.rejects(pending,/Publication failed/);
  f.workers[0].reply(undefined,{error:'Publication failed'});await rejected;assert.equal(f.workers[0].terminated,true);
  const fingerprint=f.run(request('fingerprint'));f.workers[1].reply('digest');assert.equal(await fingerprint,'digest');assert.equal(f.workers[1].terminated,false);
  const properties=f.run(request('properties'));f.workers[1].reply({width:32});assert.deepEqual(await properties,{width:32});assert.equal(f.workers.length,2);
}));

for(const operation of ['image-decode','nearest-coordinates','alpha-image'])test(`${operation} failure leaves file and compression workers usable`,()=>withFixture(async f=>{
  const image=f.run(request(operation,operation==='alpha-image'?{metadata:{size:2},buffers:[new Uint8Array(4)]}:{})),file=f.run(request('fingerprint')),encode=f.run(request('encode'));
  assert.equal(f.workers.length,3);
  const refused=assert.rejects(image,{message:'image decode failed'});
  f.workers[0].reply(undefined,{error:'image decode failed'});await refused;
  f.workers[1].reply('file');f.workers[2].reply('encoded');
  assert.equal(await file,'file');assert.equal(await encode,'encoded');
  const retry=f.run(request(operation==='image-decode'?'nearest-coordinates':'image-decode'));
  f.workers[0].reply('prepared');assert.equal(await retry,'prepared');
}));

test('brush alpha transfers to image preparation and returns caller-owned bitmap',()=>withFixture(async f=>{
  const alpha=new Uint8Array([0,127,255,31]),port={};
  const storage=()=>Promise.resolve();storage.connect=()=>({port,close(){}});
  const run=createRasterWorker(undefined,()=>{},storage),pending=run(request('alpha-image',{metadata:{size:2},buffers:[alpha]})),worker=f.workers[0];
  assert.equal(worker.messages[0].request.buffers[0],alpha);assert.equal(worker.messages[0].storagePort,port);assert.deepEqual(worker.transfers[0],[alpha.buffer,port]);
  const bitmap={closed:0,close(){this.closed++;}};worker.reply(bitmap);assert.equal(await pending,bitmap);assert.equal(bitmap.closed,0);
  const next=run(request('image-decode'));assert.equal(f.workers.length,1);assert.equal(worker.messages[1].storagePort,undefined);worker.reply('image');assert.equal(await next,'image');
  bitmap.close();assert.equal(bitmap.closed,1);
  let transport,initialized=0,connected=0;const replies=[];
  const scope={Uint8Array,postTransferred,releaseTransferred,backingOffer,
    ImageData:class {constructor(size){this.data=new Uint8Array(size*size*4);}},createImageBitmap:async()=>bitmap,
    createPortTransport(received){assert.equal(received,port);connected++;return async()=>Uint8Array.of(11,23);},
    init:async()=>{initialized++;return {memory:{buffer:new ArrayBuffer(8)}};},
    wasm:{configure_gpu_diagnostics(){},configure_store_transport(value){transport=value;},async raster_worker_read(){return {buffers:[await transport({operation:'read_source'})]};}},
    self:{postMessage(message){replies.push(message);}}};
  const source=readFileSync(new URL('./raster-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,'');
  runInNewContext(source+'\nglobalThis.executeRequest=execute;',scope);
  await scope.executeRequest(worker.messages[0]);assert.equal(initialized,0);assert.equal(connected,0);
  await scope.executeRequest({id:2,request:request('read')});
  assert.equal(initialized,1);assert.equal(connected,1);assert.equal(replies[1].error,undefined);assert.deepEqual(replies[1].result.buffers[0],Uint8Array.of(11,23));
}));

test('Color capture keeps duplicate metadata bound to each production worker module',()=>withFixture(async f=>{
  const modules=new WeakMap(),pending=new Set(),failures=[],events=[],bytes=Uint8Array.of(20,40,60,255);
  const first=new WebAssembly.Module(Uint8Array.of(0,97,115,109,1,0,0,0)),second=structuredClone(first);
  const captures=[first,second].map(module=>{const capture={item:{field_request:'opaque-color-field',field_side:1},bytes,completed:0,lastRequested:'opaque-color-field',panels:{flushPaint(){}}};modules.set(module,capture);return capture;});
  const observer=observeColorWorkers(globalThis.Worker,modules,pending,failures,events),raf=globalThis.requestAnimationFrame;
  globalThis.Worker=observer.Worker;globalThis.requestAnimationFrame=callback=>queueMicrotask(callback);
  try{
    const one=createRasterWorker(first)(request('color-field',{metadata:'opaque-color-field'})),two=createRasterWorker(second)(request('color-field',{metadata:'opaque-color-field'}));
    assert.equal(f.workers.length,2);assert.equal(f.workers[0].messages[0].module,first);assert.equal(f.workers[1].messages[0].module,second);
    f.workers[1].reply(bytes);assert.strictEqual(await two,bytes);assert.equal(captures[0].completed,0);assert.equal(captures[1].completed,1);
    const deliver=f.workers[0].onmessage;f.workers[0].onmessage=event=>{assert.equal(captures[0].completed,1);deliver(event);};
    f.workers[0].reply(bytes);assert.strictEqual(await one,bytes);await waitForColorCapture(captures,pending,failures,events);
    assert.equal(pending.size,0);assert.deepEqual(failures,[]);assert.equal(captures[0].lastCompleted,captures[0].lastRequested);
  }finally{observer.close();globalThis.requestAnimationFrame=raf;}
  assert(f.workers.every(worker=>worker.terminated));
}));

test('Color capture refuses wrong bytes without replacing the production result or admitting readiness',()=>withFixture(async f=>{
  const module=new WebAssembly.Module(Uint8Array.of(0,97,115,109,1,0,0,0)),modules=new WeakMap(),pending=new Set(),failures=[],events=[];
  const capture={item:{field_request:'opaque-color-field',field_side:1},bytes:Uint8Array.of(20,40,60,255),completed:0,lastRequested:'opaque-color-field',panels:{flushPaint(){}}};modules.set(module,capture);
  const observer=observeColorWorkers(globalThis.Worker,modules,pending,failures,events),raf=globalThis.requestAnimationFrame;
  globalThis.Worker=observer.Worker;globalThis.requestAnimationFrame=callback=>queueMicrotask(callback);
  try{
    const run=createRasterWorker(module),wrong=Uint8Array.of(21,40,60,255),result=run(request('color-field',{metadata:'opaque-color-field'}));
    f.workers[0].reply(wrong);assert.strictEqual(await result,wrong);await f.flush();
    assert.equal(capture.completed,0);assert.equal(pending.size,0);assert.match(failures[0],/differs at byte 0/);
    await assert.rejects(waitForColorCapture([capture],pending,failures,events),/Color capture not ready/);
    const next=run(request('color-field',{metadata:'opaque-color-field'}));assert.equal(f.workers[0].messages[1].module,undefined);
    f.workers[0].reply(capture.bytes);assert.strictEqual(await next,capture.bytes);await f.flush();assert.equal(capture.completed,1);
    await assert.rejects(waitForColorCapture([capture],pending,failures,events),/Color capture not ready/);
  }finally{observer.close();globalThis.requestAnimationFrame=raf;}
}));

test('panel projections retain their warm worker independently of file and analysis jobs',()=>withFixture(async f=>{
  const first=f.run(request('panel-vectors')),vector=f.workers[0];vector.reply('first');assert.equal(await first,'first');
  await f.advance(10000);assert.equal(vector.terminated,false);
  const file=f.run(request('fingerprint')),analysis=f.run(request());assert.equal(f.workers.length,3);
  const second=f.run(request('panel-vectors'));assert.equal(f.workers.length,3);assert.equal(vector.messages.length,2);
  f.workers[1].reply('file',{retire:true});f.workers[2].reply('analysis');vector.reply('second');
  assert.equal(await file,'file');assert.equal(await analysis,'analysis');assert.equal(await second,'second');
  await f.advance(5000);assert.equal(f.workers[1].terminated,true);assert.equal(f.workers[2].terminated,true);assert.equal(vector.terminated,false);
  const third=f.run(request('panel-vectors'));vector.reply('third');assert.equal(await third,'third');assert.equal(f.workers.length,3);
}));

test('a parser offer is claimed before its port closes',()=>withFixture(async f=>{
  const events=[],claim=Promise.withResolvers(),port={};
  const storage=async request=>{
    events.push(request.operation);
    if(request.operation==='register_blob')return {key:'blob:generation',lease:'initial'};
    if(request.operation==='claim_sources')await claim.promise;
  };
  storage.connect=()=>({port,close(){events.push('disconnect');}});
  const run=createRasterWorker(undefined,()=>{},storage),pending=run(request('read',{source_key:'blob:generation'}));
  await f.flush();const worker=f.workers[0];
  assert.equal(worker.messages[0].storagePort,port);assert.equal(worker.messages[0].request.source_key,'blob:generation');
  worker.reply({metadata:JSON.stringify({offer:'offered'}),buffers:[]});await f.flush();
  assert.equal(worker.terminated,false);assert.deepEqual(events,['claim_sources']);
  claim.resolve();await pending;
  assert.equal(worker.terminated,true);assert.deepEqual(events,['claim_sources','disconnect']);
}));

test('storage death rejects raster jobs and closes their single-owner connection',()=>withFixture(async f=>{
  let storageFailure,closed=0;
  const storage=()=>Promise.resolve();storage.connect=fail=>{storageFailure=fail;return {port:{},close(){closed++;}};};
  const run=createRasterWorker(undefined,()=>{},storage),pending=run(request());
  const failure=assert.rejects(pending,{message:'Storage stopped'});storageFailure(Error('Storage stopped'));await failure;
  assert.equal(f.workers[0].terminated,true);assert.equal(closed,1);
}));

test('paperLibrary lists papers and tips in one transaction and drops damaged entries',async()=>{
  const goodId='a'.repeat(64),missingPng='b'.repeat(64),badName='c'.repeat(64);
  const rows=[
    [goodId,{name:'Cotton',png:new Uint8Array([1,2,3]),preview:new Uint8Array([4,5])}],
    [missingPng,{name:'Missing',preview:new Uint8Array([6])}],
    [badName,{name:42,png:new Uint8Array([7]),preview:new Uint8Array([8])}],
    ['d'.repeat(64),null],
  ];
  let transactions=0;
  const database={objectStoreNames:{contains:()=>true},close(){},transaction(_name,_mode){
    transactions++;
    const transaction={error:null};
    const store={
      transaction,
      openCursor(){
        let index=0;
        const request={result:null,error:null};
        const step=()=>{
          if(index<rows.length){
            const [key,value]=rows[index++];
            request.result={key,value,continue(){queueMicrotask(step);}};
            request.onsuccess?.();
          }else{
            request.result=null;
            request.onsuccess?.();
            queueMicrotask(()=>transaction.oncomplete?.());
          }
        };
        queueMicrotask(step);
        return request;
      },
    };
    transaction.objectStore=()=>store;
    return transaction;
  }};
  const scope={Uint8Array,queueMicrotask,indexedDB:{open(){
    const request={result:database};queueMicrotask(()=>request.onsuccess());return request;
  }},wasm:{},self:{postMessage(){}}};
  const source=readFileSync(new URL('./raster-worker.js',import.meta.url),'utf8').replace(/^import .*;\n/gm,'');
  runInNewContext(source+'\nglobalThis.runPaperLibrary=paperLibrary;',scope);
  const listed=await scope.runPaperLibrary({operation:'list_tips'},[],null);
  assert.equal(transactions,1,'listing opens a single readonly transaction');
  assert.deepEqual(JSON.parse(JSON.stringify(listed.entries)),[{id:goodId,name:'Cotton',bytes:3}]);
  assert.equal(listed.previews.length,1);
  assert.deepEqual([...listed.previews[0]],[4,5]);
});
