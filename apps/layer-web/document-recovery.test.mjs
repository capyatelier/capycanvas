import assert from 'node:assert/strict';
import test from 'node:test';
import {createDocumentRecovery} from './document-recovery.js';

const same=(a,b)=>String(a)===String(b);
function sessionWindow(key,disk,{log,fails=()=>null}) {
  let manifest={generation:0,drawings:[],active:0,clean_exit:false,restoring:[],blocked:[]},published=null,placeholder=null,plan=[],tail=Promise.resolve();
  const attempted=new Set(),later=new Set(),failures=new Map();
  const row=drawing=>manifest.drawings.find(member=>member.key===drawing);
  const change=update=>{manifest=structuredClone(manifest);manifest.generation++;update(manifest);return structuredClone(manifest);};
  const publish=snapshot=>tail=tail.catch(()=>{}).then(()=>{
    log.push(`${key}:publish:${snapshot.drawings.map(drawing=>drawing.key).join('+')}`);
    const error=fails(snapshot);if(error)throw error;
    disk.windows.set(key,structuredClone(snapshot));published=snapshot;
  });
  const admit=(live,active)=>{
    if(live.some(drawing=>same(drawing.id,placeholder)))placeholder=null;
    for(const drawing of live)if(!manifest.drawings.some(member=>same(member.id,drawing.id)))manifest.drawings.push({id:drawing.id,key:drawing.key});
    if(live.some(drawing=>same(drawing.id,active)))manifest.active=active;
    else if(!manifest.drawings.some(member=>same(member.id,manifest.active)))manifest.active=manifest.drawings[0]?.id??0;
  };
  const close=drawing=>publish(change(next=>{
    const id=row(drawing)?.id;next.drawings=next.drawings.filter(member=>member.key!==drawing);next.blocked=next.blocked.filter(blocked=>!same(blocked,id));
    if(same(next.active,id))next.active=next.drawings[0]?.id??0;failures.delete(drawing);later.delete(drawing);
  }));
  return {key,free(){log.push(`${key}:free`);},
    async claim(id) {
      log.push(`${key}:claim`);
      if(disk.unreadable.has(key))throw 'Storage is temporarily unavailable';
      if(disk.damaged.has(key)){disk.damaged.delete(key);disk.windows.delete(key);log.push(`${key}:set_aside`);return {set_aside:'Saved session metadata checksum failed'};}
      const saved=disk.windows.get(key);placeholder=id??null;
      if(!saved)return structuredClone(manifest);
      manifest=structuredClone(saved);manifest.generation++;
      manifest.blocked=[...new Set([...manifest.blocked,...manifest.restoring.map(ticket=>ticket.id)])];manifest.restoring=[];
      plan=[...manifest.drawings.filter(drawing=>same(drawing.id,manifest.active)),...manifest.drawings.filter(drawing=>!same(drawing.id,manifest.active))].map(drawing=>drawing.key);
      await publish(structuredClone(manifest));return structuredClone(manifest);
    },
    members:()=>structuredClone(manifest.drawings),published:()=>published,replaceable:id=>placeholder!=null&&same(placeholder,id),
    next(live) {
      if(manifest.restoring.length)return {type:'busy'};
      const waiting=drawing=>!live.includes(drawing.key)&&!later.has(drawing.key),blocked=drawing=>manifest.blocked.some(id=>same(id,drawing.id));
      const drawing=plan.map(row).find(drawing=>drawing&&waiting(drawing)&&!blocked(drawing)&&!attempted.has(drawing.key));
      if(drawing)return {type:'attempt',drawing:structuredClone(drawing)};
      const choices=manifest.drawings.filter(drawing=>waiting(drawing)&&(failures.has(drawing.key)||blocked(drawing)))
        .map(drawing=>({drawing:structuredClone(drawing),cause:failures.get(drawing.key)??null}));
      return choices.length?{type:'choose',choices}:{type:'done'};
    },
    async begin(drawing) {
      const begun=change(next=>{next.restoring=[{id:row(drawing).id,generation:next.generation}];});
      const ticket={key:drawing,generation:begun.generation,freed:false,free(){this.freed=true;}};disk.tickets.push(ticket);
      attempted.add(drawing);failures.delete(drawing);
      try{await publish(begun);}catch(error){failures.set(drawing,String(error));await publish(change(next=>{next.restoring=[];}));return null;}
      return ticket;
    },
    end(ticket,id,cause) {
      assert.equal(manifest.restoring[0]?.generation,ticket.generation,'Each attempt ends exactly once');
      if(id==null)failures.set(ticket.key,cause);
      return publish(change(next=>{next.restoring=[];const member=next.drawings.find(member=>member.key===ticket.key);if(id!=null)member.id=Number(id);}));
    },
    async choose(drawing,choice) {
      log.push(`${key}:${choice}`);
      if(choice==='discard')return close(drawing);
      if(choice==='later'){later.add(drawing);return;}
      manifest.blocked=manifest.blocked.filter(id=>!same(id,row(drawing).id));for(const set of [attempted,later,failures])set.delete(drawing);
    },
    close,
    stage(live,active){return publish(change(()=>admit(live,active)));},
    checkpoint(live,active,clean_exit){return publish(change(next=>{admit(live,active);next.clean_exit=clean_exit;}));},
  };
}

function fixture(t,{origins={abandoned:{drawings:[{id:1,key:'saved-drawing'}],active:1}},broken=[],decisions=[],failed,destinationError,removalError}={}) {
  const previous={document:globalThis.document,window:globalThis.window};
  globalThis.document={addEventListener(){},hidden:false};globalThis.window={addEventListener(){}};
  t.after(()=>{globalThis.document=previous.document;globalThis.window=previous.window;});
  let interval;t.mock.method(globalThis,'setInterval',callback=>{interval=callback;return 0;});
  const disk={windows:new Map(),damaged:new Set(),unreadable:new Set(),tickets:[]};
  for(const [key,saved] of Object.entries(origins))disk.windows.set(key,{generation:1,clean_exit:false,restoring:[],blocked:[],...saved});
  const operations=[],messages=[],asked=[],attempts=[],tabs=[{id:100,uri:null,modified:false}],bound=new Map();
  let revision=0,own=0,pending=null,opening=null;
  const app={session_maintenance(){},document_tabs:()=>({tabs,selected:tabs[0].id}),session_stamp_for:()=>({revision}),session_checkpoint_interval:()=>2000,
    session_binding:id=>{if(!bound.has(String(id)))bound.set(String(id),`drawing-${id}`);return bound.get(String(id));},
    session_live_drawings:()=>tabs.flatMap(tab=>bound.has(String(tab.id))?[{id:tab.id,key:bound.get(String(tab.id))}]:[]),
    session_can_replace_startup:stamp=>stamp.revision===revision&&tabs.length===1,session_current:()=>revision===0,session_wet:()=>false,session_durable:()=>true,
    async checkpoint_session(id){operations.push(`checkpoint:${id}`);return true;},
    open_session_window:async key=>{
      if(key==null)await opening;
      return sessionWindow(key??`own-${own++}`,disk,{log:operations,fails:snapshot=>key==null
        ?destinationError&&snapshot.drawings.some(drawing=>drawing.key!=='drawing-100')?destinationError:null
        :removalError&&!snapshot.drawings.length?removalError:null});
    },
    session_windows:async()=>[...disk.windows.keys()],
    import_legacy_sessions:async()=>{operations.push('import_legacy');return [];},
    prepare_session_retirement:async key=>operations.push(`prepare_retirement:${key}`),
    collect_session_stores:async()=>operations.push('collect'),document_recovery_unavailable:detail=>detail};
  const restore=async(key,recovered,initial,replace,identity)=>{
    const attempt={key};attempts.push(attempt);await pending;attempt.replace=replace();
    if(broken.includes(key))throw Error(`${key} is damaged`);
    operations.push(`adopt:${key}`);const id=Number(identity)+8;tabs.push({id,uri:null,modified:true});bound.set(String(id),key);return id;
  };
  const load=()=>createDocumentRecovery({app,restore,message:reader=>messages.push(reader()),
    failed:failed??(async detail=>{asked.push(detail);return decisions.shift()??'later';})});
  const held=()=>{let release;return [new Promise(resolve=>{release=resolve;}),release];};
  return {load,disk,operations,messages,asked,attempts,tabs,tick:()=>interval(),edit(){revision++;},saved:key=>disk.windows.get(key),
    hold(){let release;[pending,release]=held();return release;},holdOpen(){let release;[opening,release]=held();return release;}};
}
const within=(promise,label)=>Promise.race([promise,new Promise((_,reject)=>setTimeout(()=>reject(Error(`${label} did not finish`)),2000).unref())]);
const until=async condition=>{while(!condition())await new Promise(resolve=>setImmediate(resolve));};

test('dismissing an interrupted drawing keeps its checkpoint without retrying or discarding',async t=>{
  const f=fixture(t,{origins:{abandoned:{drawings:[{id:1,key:'saved-drawing'}],active:1,restoring:[{id:1,generation:1}]}}});
  await f.load().start();
  assert.deepEqual(f.asked,[undefined]);assert.deepEqual(f.attempts,[]);assert.deepEqual(f.messages,[]);
  assert.equal(f.operations.filter(operation=>operation==='import_legacy').length,1);
  assert.equal(f.operations.some(operation=>/retire|collect|discard/.test(operation)),false);
  assert.deepEqual(f.saved('abandoned').drawings,[{id:1,key:'saved-drawing'}]);assert.deepEqual(f.saved('abandoned').blocked,[1]);
  assert.ok(f.operations.includes('abandoned:free'));
});

test('a permanently failing drawing is offered once per launch without looping and is attempted again at the next start',async t=>{
  const f=fixture(t,{broken:['saved-drawing']});
  await within(f.load().start(),'First start');
  assert.equal(f.attempts.length,1);assert.deepEqual(f.asked,['Error: saved-drawing is damaged']);
  assert.deepEqual(f.saved('abandoned').drawings,[{id:1,key:'saved-drawing'}]);
  assert.deepEqual(f.saved('abandoned').blocked,[]);assert.deepEqual(f.saved('abandoned').restoring,[]);
  assert.ok(f.disk.tickets.every(ticket=>ticket.freed));
  await within(f.load().start(),'Second start');
  assert.equal(f.attempts.length,2,'The next start attempts the drawing again');assert.equal(f.asked.length,2);
  assert.equal(f.operations.some(operation=>/retire|collect/.test(operation)),false);
});

test('Retry attempts the failed drawing again in the same launch',async t=>{
  const f=fixture(t,{broken:['saved-drawing'],decisions:['retry','later']});
  await within(f.load().start(),'Start');
  assert.equal(f.attempts.length,2);assert.equal(f.asked.length,2);assert.deepEqual(f.saved('abandoned').blocked,[]);
});

test('a pending choice for one origin never stalls another origin',async t=>{
  let answer,offered=false;
  const f=fixture(t,{origins:{failing:{drawings:[{id:1,key:'damaged'}],active:1},healthy:{drawings:[{id:2,key:'healthy'}],active:2}},broken:['damaged'],
    failed:()=>{offered=true;return new Promise(resolve=>{answer=resolve;});}});
  const started=f.load().start();
  await until(()=>offered);
  assert.ok(f.operations.includes('adopt:healthy'),'The healthy origin restores before the other origin is answered');
  assert.deepEqual(f.saved('healthy').drawings,[],'The healthy origin transfers its drawing before the other origin is answered');
  answer('later');await within(started,'Start');
  assert.deepEqual(f.saved('failing').drawings,[{id:1,key:'damaged'}]);
});

test('discarding a drawing that is not open removes its row and leaves retirement to the collector',async t=>{
  const f=fixture(t,{broken:['saved-drawing'],decisions:['discard']});
  await within(f.load().start(),'Start');
  const prepare=f.operations.indexOf('prepare_retirement:saved-drawing'),removed=f.operations.lastIndexOf('abandoned:publish:'),collect=f.operations.indexOf('collect');
  assert.ok(prepare>=0&&prepare<removed&&removed<collect,f.operations.join(' '));
  assert.deepEqual(f.saved('abandoned').drawings,[]);
});

test('adoption followed by destination publication failure keeps the source row and ends the attempt without failing it',async t=>{
  const error=Error('Destination publication failed'),f=fixture(t,{destinationError:error});
  await assert.rejects(f.load().start(),result=>result===error);
  assert.deepEqual(f.attempts.map(attempt=>attempt.key),['saved-drawing']);assert.ok(f.operations.includes('adopt:saved-drawing'));
  assert.deepEqual(f.saved('abandoned').drawings,[{id:9,key:'saved-drawing'}]);
  assert.deepEqual(f.saved('abandoned').blocked,[]);assert.deepEqual(f.saved('abandoned').restoring,[]);
  assert.equal(f.operations.some(operation=>/retire|collect|abandoned:publish:$/.test(operation)),false);
  assert.deepEqual(f.asked,[]);assert.ok(f.messages.some(message=>message.includes('Destination publication failed')));
  assert.ok(f.operations.includes('abandoned:free'));
});

test('successful adoption removes source membership only after destination publication is durable',async t=>{
  const f=fixture(t);await f.load().start();
  const destination=f.operations.findIndex(operation=>/^own-0:publish:.*saved-drawing/.test(operation)),removed=f.operations.indexOf('abandoned:publish:');
  assert.ok(destination>=0&&destination<removed,f.operations.join(' '));
  assert.deepEqual(f.saved('abandoned').drawings,[]);assert.ok(f.saved('own-0').drawings.some(drawing=>drawing.key==='saved-drawing'));
  assert.equal(f.operations.some(operation=>/retire|collect/.test(operation)),false);assert.deepEqual(f.messages,[]);
});

test('checkpoints continue while a restore is pending and leave out the untouched startup drawing',async t=>{
  const f=fixture(t),release=f.hold(),recovery=f.load(),started=recovery.start();
  await until(()=>f.attempts.length===1);
  f.tick();await recovery.autosave();
  assert.equal(f.operations.includes('checkpoint:100'),false);assert.deepEqual(f.saved('own-0').drawings,[]);
  assert.equal(recovery.protected(),true,'An untouched startup drawing needs no exit warning');
  f.edit();f.tick();await recovery.autosave();
  assert.ok(f.operations.includes('checkpoint:100'));assert.deepEqual(f.saved('own-0').drawings,[{id:100,key:'drawing-100'}]);
  release();await within(started,'Start');
  assert.deepEqual(f.attempts,[{key:'saved-drawing',replace:false}],'An edited startup drawing is never replaced');
});

test('closing a restored drawing whose origin removal failed leaves its copy to the reference-aware collector',async t=>{
  const error=Error('Origin removal failed'),f=fixture(t,{removalError:error}),recovery=f.load();
  await within(recovery.start(),'Start');
  assert.deepEqual(f.saved('abandoned').drawings,[{id:9,key:'saved-drawing'}]);assert.ok(f.messages.includes('Error: Origin removal failed'));
  let committed=-1;
  await within(recovery.retire(9,()=>{committed=f.operations.length;f.tabs.splice(f.tabs.findIndex(tab=>tab.id===9),1);}),'Close');
  const prepare=f.operations.indexOf('prepare_retirement:saved-drawing'),removed=f.operations.findLastIndex(operation=>/^own-0:publish:/.test(operation)),collect=f.operations.lastIndexOf('collect');
  assert.ok(prepare>=0&&prepare<removed&&removed<committed&&committed<=collect,f.operations.join(' '));
  assert.equal(f.saved('own-0').drawings.some(drawing=>drawing.key==='saved-drawing'),false);
  assert.deepEqual(f.saved('abandoned').drawings,[{id:9,key:'saved-drawing'}],'The origin keeps its durable reference for the collector to honour');
});

test('an edited startup drawing is saved when storage opens only after the page is hidden',async t=>{
  const f=fixture(t,{origins:{}}),release=f.holdOpen(),recovery=f.load(),started=recovery.start();
  f.edit();const hidden=recovery.autosave(false,true);release();
  await within(hidden,'Hidden checkpoint');
  assert.ok(f.operations.includes('checkpoint:100'));assert.deepEqual(f.saved('own-0').drawings,[{id:100,key:'drawing-100'}]);
  await within(started,'Start');assert.equal(recovery.protected(),true);
});

test('an unreadable drawing list is set aside by the load that finds it and later loads stay silent',async t=>{
  const f=fixture(t);f.disk.damaged.add('abandoned');
  for(let load=0;load<3;load++)await f.load().start();
  assert.deepEqual(f.messages,['Saved session metadata checksum failed']);
  assert.equal(f.operations.filter(operation=>operation==='abandoned:set_aside').length,1);assert.deepEqual(f.attempts,[]);
});

test('a drawing list that cannot be read now is kept and read again at the next start',async t=>{
  const f=fixture(t);f.disk.unreadable.add('abandoned');
  await f.load().start();
  assert.deepEqual(f.messages,['Storage is temporarily unavailable']);assert.equal(f.operations.some(operation=>operation.endsWith('set_aside')),false);
  assert.ok(f.operations.includes('abandoned:free'));assert.deepEqual(f.saved('abandoned').drawings,[{id:1,key:'saved-drawing'}]);
  f.disk.unreadable.clear();await f.load().start();
  assert.ok(f.operations.includes('adopt:saved-drawing'));assert.deepEqual(f.saved('abandoned').drawings,[]);
});

test('already durable restored drawings observe kept storage without another checkpoint',async t=>{
  const previous=Object.getOwnPropertyDescriptor(globalThis,'navigator');let observations=0;
  Object.defineProperty(globalThis,'navigator',{configurable:true,value:{storage:{async persisted(){observations++;return true;},async persist(){assert.fail('Kept storage does not need another request');}}}});
  t.after(()=>{if(previous)Object.defineProperty(globalThis,'navigator',previous);else delete globalThis.navigator;});
  const f=fixture(t),recovery=f.load();await recovery.start();
  assert.equal(observations,1);assert.equal(recovery.protected(),true);
  await recovery.autosave();assert.equal(observations,1);assert.equal(recovery.protected(),true);
});

function lifecycleFixture(t,{held=false,stamped=false,wet=false,fails=false}={}) {
  const previous={document:globalThis.document,window:globalThis.window},documentEvents=new Map(),windowEvents=new Map();
  const document={hidden:false,addEventListener:(name,callback)=>documentEvents.set(name,callback)};
  globalThis.document=document;globalThis.window={addEventListener:(name,callback)=>windowEvents.set(name,callback)};
  t.after(()=>{globalThis.document=previous.document;globalThis.window=previous.window;});
  let interval,current=stamped,release,started;
  const pending=new Promise(resolve=>{release=resolve;}),begun=new Promise(resolve=>{started=resolve;});
  t.mock.method(globalThis,'setInterval',callback=>{interval=callback;return 0;});
  const checkpoints=[],published=[],messages=[],background=[];
  const store={key:'private-window',async claim(){return {drawings:[]};},replaceable:()=>false,published:()=>published.at(-1)??null,
    async stage(drawings,active){published.push({drawings,active,clean_exit:false});},async checkpoint(drawings,active,clean_exit){published.push({drawings,active,clean_exit});}};
  const app={session_maintenance(){},document_tabs:()=>({selected:1,tabs:[{id:1,uri:'file:///private.capy',modified:true}]}),
    session_background:hidden=>background.push(hidden),session_binding:()=> 'private-drawing',session_current:()=>current,session_wet:()=>wet,session_durable:()=>current&&!wet,session_checkpoint_interval:()=>2000,
    open_session_window:async()=>store,
    async checkpoint_session(id,force){assert.equal(id,1n);checkpoints.push(force);started();if(fails)throw Error('write failed');if(held&&checkpoints.length===1)await pending;if(force)current=true;return force;},
    document_recovery_unavailable:detail=>detail};
  const recovery=createDocumentRecovery({app,message:reader=>messages.push(reader())});
  return {recovery,checkpoints,published,messages,background,begun,release,
    tick:()=>interval(),hide(){document.hidden=true;documentEvents.get('visibilitychange')();},pagehide:()=>windowEvents.get('pagehide')()};
}

test('hiding the page forces its drawing checkpoint without marking a clean exit',async t=>{
  const f=lifecycleFixture(t);f.hide();await f.recovery.autosave();
  assert.deepEqual(f.checkpoints,[true]);assert.equal(f.published.at(-1).clean_exit,false);assert.deepEqual(f.messages,[]);assert.deepEqual(f.background,[true]);
});

test('the ordinary recovery interval keeps checkpoint cadence',async t=>{
  const f=lifecycleFixture(t);f.tick();await f.recovery.autosave();
  assert.deepEqual(f.checkpoints,[false]);assert.equal(f.published.at(-1).clean_exit,false);assert.deepEqual(f.messages,[]);
});

test('pagehide forces its drawing checkpoint and marks a clean exit',async t=>{
  const f=lifecycleFixture(t);f.pagehide();await f.recovery.autosave();
  assert.deepEqual(f.checkpoints,[true]);assert.equal(f.published.at(-1).clean_exit,true);assert.deepEqual(f.messages,[]);
});

test('pagehide checkpoints a wet drawing with a current stamp and leaves the exit unclean',async t=>{
  const f=lifecycleFixture(t,{stamped:true,wet:true});f.pagehide();await f.recovery.autosave();
  assert.deepEqual(f.checkpoints,[true]);assert.equal(f.published.at(-1).clean_exit,false);assert.deepEqual(f.messages,[]);
});

test('the ordinary interval checkpoints a wet drawing whose stamp is current',async t=>{
  const f=lifecycleFixture(t,{stamped:true,wet:true});f.tick();await f.recovery.autosave();
  assert.deepEqual(f.checkpoints,[false]);assert.equal(f.recovery.protected(),false,'a wet drawing is not durably covered');
});

test('pagehide leaves the exit unclean when a checkpoint fails',async t=>{
  const f=lifecycleFixture(t,{fails:true});f.pagehide();await assert.rejects(f.recovery.autosave(),/write failed/);
  assert.equal(f.published.at(-1).clean_exit,false);
});

test('a forced hide is retained while an ordinary checkpoint is running',async t=>{
  const f=lifecycleFixture(t,{held:true});f.tick();await f.begun;f.hide();f.release();await f.recovery.autosave();
  assert.deepEqual(f.checkpoints,[false,true]);assert.equal(f.published.at(-1).clean_exit,false);assert.deepEqual(f.messages,[]);
});
