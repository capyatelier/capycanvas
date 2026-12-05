export function createDocumentRecovery({app,message,restore,remember=async()=>{},settled=()=>{},ready=()=>true,canAsk=()=>true,canCheckpoint=()=>true,handles=()=>[],order=()=>{},failed=async()=>'later',reserve=()=>{}}) {
  let initialization,job,pending,opening,windowStore,startup=null,storageKept=false,keepingStorage;
  const tabs=()=>app.document_tabs(0),same=(a,b)=>String(a)===String(b),placeholder=tabs().selected;
  const irreplaceable=tab=>tab.uri==null&&tab.modified;
  const fail=error=>message(()=>app.document_recovery_unavailable(String(error)));
  const until=async condition=>{while(!condition())await new Promise(resolve=>setTimeout(resolve,50));};
  const ensure=id=>({id,key:app.session_binding(BigInt(id??tabs().selected),null)});
  const pristine=tab=>{try{return startup!=null&&!!windowStore?.replaceable(BigInt(tab.id))&&app.session_can_replace_startup(startup);}catch{return false;}};
  const live=()=>tabs().tabs.filter(tab=>!pristine(tab));
  const liveKeys=()=>app.session_live_drawings().map(drawing=>drawing.key);
  function keepStorage() {
    return keepingStorage??=(async()=>{
      if(!navigator.storage?.persist)return;
      storageKept=await navigator.storage.persisted()||await navigator.storage.persist();
    })().catch(()=>{});
  }
  function current() {
    return opening??=(async()=>{
      const store=await app.open_session_window(null);
      if(!store)throw Error('Session storage is already open');
      await store.claim(BigInt(placeholder));
      return windowStore=store;
    })().catch(error=>{opening=null;throw error;});
  }
  async function stage() {
    const store=await current();await store.stage(live().map(tab=>ensure(tab.id)),BigInt(tabs().selected));
  }
  async function publish(clean_exit) {
    const store=await current();await store.checkpoint(live().map(tab=>ensure(tab.id)),BigInt(tabs().selected),clean_exit);
  }
  const wet=id=>{try{return app.session_wet(BigInt(id));}catch{return true;}};
  const durable=id=>{try{return app.session_durable(BigInt(id));}catch{return false;}};
  async function captureOne(tab,force=false) {
    const owner=ensure(tab.id);
    if(force||!app.session_current(BigInt(tab.id))||wet(tab.id)) {
      if(!windowStore.published()?.drawings.some(drawing=>drawing.key===owner.key))await stage();
      await remember(handles(tab.id));
      await app.checkpoint_session(BigInt(tab.id),force);
    }
    if(tabs().tabs.some(row=>same(row.id,tab.id)&&irreplaceable(row)))await keepStorage();
  }
  function autosave(clean_exit=false,force=clean_exit) {
    if(job){
      if(force||clean_exit){pending??={force:false,clean_exit:false};pending.force||=force;pending.clean_exit||=clean_exit;}
      return job;
    }
    job=(async()=>{
      try{
        await current();let request={force,clean_exit},failure;
        do{
          for(const tab of live())try{await captureOne(tab,request.force);}catch(error){failure??=error;}
          await publish(request.clean_exit&&live().every(tab=>durable(tab.id)));await settled();app.session_maintenance();request=pending;pending=null;
        }while(request);
        if(failure)throw failure;
      }finally{job=null;pending=null;}
    })();
    return job;
  }
  async function retire(id,commit) {
    if(job)await job;
    const {key}=ensure(id),store=await current();await app.prepare_session_retirement(key);
    await store.close(key);
    commit();
    await app.collect_session_stores();
  }
  async function transfer(entry) {
    const open=liveKeys();
    for(const {key} of entry.origin.members()) {
      if(!open.includes(key)||entry.unsent.has(key))continue;
      entry.restored.add(key);
      try{await stage();}catch(error){entry.unsent.add(key);fail(error);continue;}
      await entry.origin.close(key);
    }
  }
  async function attempt(entry,drawing) {
    reserve(entry.origin.members().map(member=>member.id));
    await until(ready);
    const ticket=await entry.origin.begin(drawing.key);
    if(!ticket)return;
    let id,cause='';
    try{id=await restore(drawing.key,!entry.claimed.clean_exit,startup,()=>drawing.key===entry.active&&windowStore.replaceable(BigInt(tabs().selected)),drawing.id);}
    catch(error){cause=String(error);fail(error);}
    finally{try{await entry.origin.end(ticket,id==null?undefined:BigInt(id),cause);}catch(error){fail(error);}ticket.free();}
  }
  async function ask(entry,{drawing,cause}) {
    await until(canAsk);
    let decision=await failed(cause??undefined);
    if(decision==='discard')try{await app.prepare_session_retirement(drawing.key);}catch(error){fail(error);decision='later';}
    await entry.origin.choose(drawing.key,decision==='retry'||decision==='discard'?decision:'later');
    if(decision==='discard')await app.collect_session_stores();
  }
  async function schedule(entries) {
    for(;;) {
      const steps=[];
      for(const entry of entries.filter(entry=>!entry.stopped)) {
        try{await transfer(entry);steps.push([entry,entry.origin.next(liveKeys())]);}catch(error){fail(error);entry.stopped=true;}
      }
      const [entry,step]=steps.find(([,step])=>step.type==='attempt')??steps.find(([,step])=>step.type==='choose')??[];
      if(!entry)return;
      try{if(step.type==='attempt')await attempt(entry,step.drawing);else await ask(entry,step.choices[0]);}
      catch(error){fail(error);entry.stopped=true;}
    }
  }
  async function initialize() {
    const entries=[];
    try {
      startup=app.session_stamp_for(BigInt(placeholder));
      const own=await current();
      await until(ready);
      try{for(const warning of await app.import_legacy_sessions())fail(warning);}catch(error){fail(error);}
      for(const key of await app.session_windows()) {
        if(key===own.key)continue;
        let origin;
        try {
          origin=await app.open_session_window(key);if(!origin)continue;
          const claimed=await origin.claim(undefined);
          if(claimed.set_aside!=null)fail(claimed.set_aside);
          if(!claimed.drawings?.length){origin.free();continue;}
          reserve(claimed.drawings.map(drawing=>drawing.id));
          entries.push({origin,claimed,active:claimed.drawings.find(drawing=>same(drawing.id,claimed.active))?.key,restored:new Set(),unsent:new Set()});
        }catch(error){fail(error);origin?.free();}
      }
      await schedule(entries);
      const ids=new Map(app.session_live_drawings().map(drawing=>[drawing.key,drawing.id]));
      const restored=entries.flatMap(entry=>entry.claimed.drawings.flatMap(drawing=>entry.restored.has(drawing.key)&&ids.has(drawing.key)?[ids.get(drawing.key)]:[]));
      const moved=new Set(restored.map(String));
      order([...tabs().tabs.filter(tab=>!moved.has(String(tab.id))).map(tab=>tab.id),...restored]);
      for(const tab of live())await captureOne(tab);
      await publish(false);
    }finally{for(const {origin} of entries)origin.free();await settled();}
  }
  const protectedSession=()=>{
    if(job)return false;
    try {
      const listed=live();if(!listed.length)return true;
      const saved=windowStore.published();
      return !!saved&&listed.map(tab=>String(tab.id)).join()===saved.drawings.map(drawing=>String(drawing.id)).join()
        &&same(tabs().selected,saved.active)&&listed.every(tab=>durable(tab.id)&&(storageKept||!irreplaceable(tab)));
    }catch{return false;}
  };
  setInterval(()=>{if(canCheckpoint())autosave().catch(fail);},app.session_checkpoint_interval());
  document.addEventListener('visibilitychange',()=>{app.session_background(document.hidden);if(document.hidden)autosave(false,true).catch(fail);});
  window.addEventListener('pagehide',()=>{autosave(true,true).catch(fail);});
  window.addEventListener('beforeunload',event=>{if(!protectedSession()){event.preventDefault();event.returnValue='';}});
  return {ensure,capture:()=>autosave(),retire,autosave,start:()=>initialization??=initialize(),protected:protectedSession};
}
