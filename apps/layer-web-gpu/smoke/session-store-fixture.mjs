export function installSessionStoreFixture(evaluate) {
  return evaluate(sessionStoreFixtureSource);
}
export const sessionStoreFixtureSource=`(${install.toString()})()`;

function install() {
  const decoder=new TextDecoder(),encoder=new TextEncoder();
  const table=Uint32Array.from({length:256},(_,index)=>{
    let crc=index;for(let bit=0;bit<8;bit++)crc=(crc>>>1)^((crc&1)?0xedb88320:0);return crc>>>0;
  });
  function head(bytes,slot) {
    if(bytes.length!==2048||decoder.decode(bytes.subarray(0,8))!=='CAPYSH01')return null;
    const view=new DataView(bytes.buffer,bytes.byteOffset,bytes.byteLength),sequence=Number(view.getBigUint64(8,true)),length=view.getUint32(16,true);
    if(!Number.isSafeInteger(sequence)||sequence===0||sequence%2!==slot||length>2024)return null;
    if(checksum(bytes)!==view.getUint32(20,true))return null;
    return {sequence,...JSON.parse(decoder.decode(bytes.subarray(24,24+length)))};
  }
  function checksum(bytes) {
    let crc=0xffffffff;
    for(const [begin,end] of [[8,20],[24,bytes.length]])for(let at=begin;at<end;at++)crc=(crc>>>8)^table[(crc^bytes[at])&255];
    return (crc^0xffffffff)>>>0;
  }
  const sha256=async data=>Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',data)),byte=>byte.toString(16).padStart(2,'0')).join('');
  async function directory(path,create=false) {
    let root=await(await navigator.storage.getDirectory()).getDirectoryHandle('capy-session-store',{create});
    for(const part of path.split('/').filter(Boolean))root=await root.getDirectoryHandle(part,{create});return root;
  }
  async function bytes(root,path) {
    const names=path.split('/'),leaf=names.pop();for(const name of names)root=await root.getDirectoryHandle(name);
    return new Uint8Array(await(await(await root.getFileHandle(leaf)).getFile()).arrayBuffer());
  }
  async function files(key,resourcesOnly=false) {
    let root;try{root=await directory(`drawings/${key}`);}catch(error){if(error.name==='NotFoundError')return {};throw error;}
    const result={};
    async function visit(dir,prefix='') {
      const entries=[];for await(const entry of dir.entries())entries.push(entry);entries.sort(([a],[b])=>a<b?-1:a>b?1:0);
      for(const [name,entry] of entries) {
        const path=prefix+name;
        if(entry.kind==='directory')await visit(entry,path+'/');
        else if(!resourcesOnly||path.startsWith('packs/')||path.startsWith('resources/'))result[path]=Array.from(await bytes(root,path));
      }
    }
    await visit(root);return result;
  }
  async function index(path) {
    let root;try{root=await directory(path);}catch(error){if(error.name==='NotFoundError')return null;throw error;}
    const heads=[];
    for(const slot of [0,1])try{const value=head(await bytes(root,`head.${slot}`),slot);if(value)heads.push(value);}catch(error){if(error.name!=='NotFoundError')throw error;}
    heads.sort((a,b)=>b.sequence-a.sequence);if(!heads.length)return null;
    async function generation(reference) {
      if(!reference)return null;
      const data=await bytes(root,`generations/${reference.id}.json`);
      if(await sha256(data)!==reference.sha256)throw Error('Checkpoint metadata checksum failed');
      const packed=JSON.parse(decoder.decode(data));return {...reference,metadata:packed.session??packed};
    }
    return {sequence:heads[0].sequence,mark:heads[0].mark??null,current:await generation(heads[0].current),previous:await generation(heads[0].previous)};
  }
  const snapshot=key=>index(`drawings/${key}`);
  async function drawing(id) {
    const key=layerApp.app.session_binding(BigInt(id),null);return {key,record:await snapshot(key)};
  }
  async function windows() {
    const result=[];
    for await(const [key,handle] of (await directory('windows')).entries())if(handle.kind==='directory')result.push({key,manifest:(await index(`windows/${key}`))?.current.metadata??null});
    return result;
  }
  async function write(path,data) {
    const names=path.split('/'),leaf=names.pop(),stream=await(await(await directory(names.join('/'),true)).getFileHandle(leaf,{create:true})).createWritable();
    try{await stream.write(data);await stream.close();}catch(error){await stream.abort();throw error;}
  }
  async function remove(path) {
    const names=path.split('/'),leaf=names.pop();
    try{await(await directory(names.join('/'))).removeEntry(leaf,{recursive:true});}catch(error){if(error.name!=='NotFoundError')throw error;}
  }
  async function publish(path,value) {
    await remove(path);const data=encoder.encode(JSON.stringify(value)),id=crypto.randomUUID().replaceAll('-','');
    await write(`${path}/generations/${id}.json`,data);
    const reference=encoder.encode(JSON.stringify({current:{id,sha256:await sha256(data)},previous:null}));
    for(const sequence of [1,2]) {
      const slot=new Uint8Array(2048),view=new DataView(slot.buffer);
      slot.set(encoder.encode('CAPYSH01'));slot.set(reference,24);view.setBigUint64(8,BigInt(sequence),true);view.setUint32(16,reference.length,true);
      view.setUint32(20,checksum(slot),true);await write(`${path}/head.${sequence%2}`,slot);
    }
  }
  async function copy(source,target) {
    if(source===target)throw Error('Test drawing copies need distinct owners');
    const input=await files(source),destination=await directory(`drawings/${target}`,true);
    for await(const _entry of destination.entries())throw Error('Test drawing destination already exists');
    for(const [path,data] of Object.entries(input))await write(`drawings/${target}/${path}`,new Uint8Array(data));
  }
  async function checkpoint() {
    await layerApp.documents.autosave();
    for(const tab of layerApp.app.document_tabs(0).tabs)if(!layerApp.app.session_current(tab.id))await layerApp.app.checkpoint_session(tab.id,true);
    await layerApp.documents.autosave();
  }
  window.sessionStoreFixture={snapshot,index,drawing,windows,files,copy,checkpoint,publish,remove,write};
}
