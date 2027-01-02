import {createSourceRegistry} from './store-sources.js';
import {createLegacyRestartReader} from './legacy-restart-store.js';
import {createFileHandleStore} from './file-handles.js';

const MAX_RANGE_BYTES=8*1024*1024,THUMB_HEADER_BYTES=13,THUMB_LIST_CONCURRENCY=16;
const reads=[],writes=[],files=new Map(),ports=new Map();
const sources=createSourceRegistry({file,parts,connected:owner=>owner==='page'||ports.has(owner)});
const legacy=createLegacyRestartReader();
const destinations=createFileHandleStore();
let root,galleryRoot,thumbRoot,galleryNonce=0,scheduled=false,active=false;
const channel=new MessageChannel();
channel.port1.onmessage=()=>drain();
const crcTable=Uint32Array.from({length:256},(_,index)=>{
  let crc=index;for(let bit=0;bit<8;bit++)crc=(crc>>>1)^((crc&1)?0xedb88320:0);return crc>>>0;
});
const damaged=message=>Object.assign(Error(message),{name:'DataError'});
function verify(bytes,expected) {
  let crc=0xffffffff;
  for(const byte of bytes)crc=(crc>>>8)^crcTable[(crc^byte)&255];
  if(((crc^0xffffffff)>>>0)!==expected)throw damaged('Recovery resource checksum failed');
}

function parts(name,empty=false) {
  if(empty&&name==='')return [];
  if(typeof name!=='string'||!name||name.length>1024||/[\\\0:]/.test(name))throw Error('Invalid drawing store member');
  const result=name.split('/');
  if(result.some(part=>!part||part==='.'||part==='..'))throw Error('Invalid drawing store member');
  return result;
}
async function directory(name,create=false) {
  let current=await (root??=navigator.storage.getDirectory().then(root=>root.getDirectoryHandle('capy-session-store',{create:true})).catch(error=>{root=undefined;throw error;}));
  for(const part of parts(name,true))current=await current.getDirectoryHandle(part,{create});
  return current;
}
async function readSmall(dir,name,max) {
  try {const file=await (await dir.getFileHandle(name)).getFile();return file.size>max?new Uint8Array(max+1):new Uint8Array(await file.arrayBuffer());}
  catch(error){if(error.name==='NotFoundError')return null;if(error.name==='TypeMismatchError')return new Uint8Array(0);throw error;}
}
async function parent(name,create=false) {
  const names=parts(name),leaf=names.pop();
  return [await directory(names.join('/'),create),leaf];
}
async function thumbRootHandle() {
  return thumbRoot??=navigator.storage.getDirectory().then(base=>base.getDirectoryHandle('capy-thumbnails',{create:true})).catch(error=>{thumbRoot=undefined;throw error;});
}
function thumbLeaf(name) {
  const names=parts(name);
  if(names.length!==1)throw Error('Invalid thumbnail cache member');
  return names[0];
}
async function writeOpfsAtomic(dir,leaf,bytes,checkTarget=async()=>{}) {
  const tempName=`.tmp-${Date.now().toString(36)}-${(++galleryNonce).toString(36)}`;
  const tempHandle=await dir.getFileHandle(tempName,{create:true});
  try {
    await writeSyncOrWritable(tempHandle,bytes,true);
    await checkTarget();
    if(typeof tempHandle.move==='function') {
      await tempHandle.move(dir,leaf);
    } else {
      const existed=Boolean(await galleryExists(dir,leaf));
      const targetHandle=await dir.getFileHandle(leaf,{create:true});
      try {await writeSyncOrWritable(targetHandle,bytes,true);}
      catch(error){if(!existed)await dir.removeEntry(leaf).catch(()=>{});throw error;}
      await dir.removeEntry(tempName).catch(()=>{});
    }
  } catch(error) {
    await dir.removeEntry(tempName).catch(()=>{});
    throw error;
  }
}
async function galleryRootHandle(dirKey=null) {
  if(!dirKey) {
    return galleryRoot??=navigator.storage.getDirectory().then(base=>base.getDirectoryHandle('capy-gallery',{create:true})).catch(error=>{galleryRoot=undefined;throw error;});
  }
  const handle=await destinations.read(dirKey);
  if(!handle||handle.kind!=='directory')throw Object.assign(Error('Added folder is unavailable'),{name:'NotFoundError'});
  if(typeof handle.queryPermission==='function') {
    const perm=await handle.queryPermission({mode:'readwrite'});
    if(perm!=='granted')throw Object.assign(Error('Added folder permission required'),{name:'NotAllowedError'});
  }
  return handle;
}
async function galleryDir(name='',create=false,dirKey=null) {
  let current=await galleryRootHandle(dirKey);
  for(const part of parts(name,true))current=await current.getDirectoryHandle(part,{create});
  return current;
}
async function galleryParent(name,create=false,dirKey=null) {
  const names=parts(name),leaf=names.pop();
  return [await galleryDir(names.join('/'),create,dirKey),leaf];
}
async function galleryExists(dir,leaf) {
  try {await dir.getFileHandle(leaf);return 'file';}
  catch(error){if(error.name!=='NotFoundError'&&error.name!=='TypeMismatchError')throw error;}
  try {await dir.getDirectoryHandle(leaf);return 'directory';}
  catch(error){if(error.name!=='NotFoundError'&&error.name!=='TypeMismatchError')throw error;}
  return null;
}
async function writeSyncOrWritable(handle,bytes,allowSync=true,checkTarget=async()=>{}) {
  if(allowSync&&typeof handle.createSyncAccessHandle==='function') {
    const sync=await handle.createSyncAccessHandle();
    try {
      sync.truncate(0);
      if(bytes.byteLength>0&&sync.write(bytes,{at:0})!==bytes.byteLength)throw Error('Incomplete gallery file write');
      sync.flush();
    } finally {sync.close();}
    return;
  }
  const writable=await handle.createWritable();
  try {await writable.write(bytes);await checkTarget();await writable.close();}
  catch(error){try{await writable.abort();}catch{}throw error;}
}
async function sha256Hex(bytes) {
  const digest=new Uint8Array(await crypto.subtle.digest('SHA-256',bytes));
  return Array.from(digest,byte=>byte.toString(16).padStart(2,'0')).join('');
}
async function galleryWriteAtomic(name,bytes,noReplace=false,expected=null,dirKey=null) {
  const [dir,leaf]=await galleryParent(name,!expected,dirKey);
  if(noReplace&&await galleryExists(dir,leaf))throw Object.assign(Error('Gallery entry already exists'),{name:'AlreadyExistsError'});
  const checkTarget=async()=>{
    if(!expected)return;
    const current=await (await dir.getFileHandle(leaf)).getFile();
    if(current.size!==expected.bytes||await sha256Hex(await current.arrayBuffer())!==expected.sha256)throw Object.assign(Error('Gallery entry changed'),{name:'ConflictError'});
  };
  if(dirKey) {
    const existed=Boolean(await galleryExists(dir,leaf));
    const targetHandle=await dir.getFileHandle(leaf,{create:!expected});
    try {
      await writeSyncOrWritable(targetHandle,bytes,false,checkTarget);
    } catch(error) {
      if(!existed)await dir.removeEntry(leaf).catch(()=>{});
      throw error;
    }
  } else {
    await writeOpfsAtomic(dir,leaf,bytes,checkTarget);
  }
  const finalHandle=await dir.getFileHandle(leaf);
  const info=await finalHandle.getFile();
  return {size:info.size,modified_ms:Math.max(0,Math.trunc(info.lastModified||Date.now()))};
}
const GALLERY_TRASH_DIR='.recently-deleted',GALLERY_MAX_DEPTH=8,GALLERY_MAX_FOLDERS=2000;
async function galleryListTree(dir,prefix,depth,out,walked={folders:0}) {
  for await(const [name,entry] of dir.entries()) {
    if(name.startsWith('.tmp-'))continue;
    const path=prefix?`${prefix}/${name}`:name;
    if(entry.kind==='directory') {
      out.push({path,directory:true,size:0,modified_ms:0});
      const walks=(!name.startsWith('.')||(depth===0&&name===GALLERY_TRASH_DIR))&&depth<GALLERY_MAX_DEPTH&&walked.folders<GALLERY_MAX_FOLDERS;
      if(walks){walked.folders++;await galleryListTree(entry,path,depth+1,out,walked);}
    } else {
      const info=await entry.getFile();
      out.push({path,directory:false,size:info.size,modified_ms:Math.max(0,Math.trunc(info.lastModified||0))});
    }
  }
}
function isCapyFile(name) {
  return !name.startsWith('.tmp-')&&name.length>5&&name.toLowerCase().endsWith('.capy');
}
async function galleryMoveFile(fromDir,fromLeaf,toDir,toLeaf,allowSync=true) {
  const handle=await fromDir.getFileHandle(fromLeaf);
  if(typeof handle.move==='function') {
    try {
      await handle.move(toDir,toLeaf);
      return;
    } catch(error) {
      if(error.name!=='InvalidStateError'&&error.name!=='NotSupportedError'&&error.name!=='TypeError')throw error;
    }
  }
  const file=await handle.getFile();
  const existed=Boolean(await galleryExists(toDir,toLeaf));
  const target=await toDir.getFileHandle(toLeaf,{create:true});
  try {
    if(typeof target.createWritable==='function') {
      const writable=await target.createWritable();
      try {await writable.write(file);await writable.close();}
      catch(error){try{await writable.abort();}catch{}throw error;}
    } else if(allowSync&&typeof target.createSyncAccessHandle==='function') {
      const sync=await target.createSyncAccessHandle();
      try {
        sync.truncate(0);
        let offset=0;
        const chunkSize=1024*1024;
        while(offset<file.size) {
          const chunk=new Uint8Array(await file.slice(offset,Math.min(file.size,offset+chunkSize)).arrayBuffer());
          if(chunk.byteLength>0&&sync.write(chunk,{at:offset})!==chunk.byteLength)throw Error('Incomplete gallery file write');
          offset+=chunk.byteLength;
        }
        sync.flush();
      } finally {sync.close();}
    } else {
      throw Error('Gallery file destination is not writable');
    }
  } catch(error) {
    if(!existed)await toDir.removeEntry(toLeaf).catch(()=>{});
    throw error;
  }
  await fromDir.removeEntry(fromLeaf);
}
async function galleryMoveStackDrawings(srcSub,dstSub,allowSync) {
  const drawingsToMove=[],foldersToMove=[];
  let hasOtherEntries=false;
  for await(const [childName,childEntry] of srcSub.entries()) {
    if(childEntry.kind==='file'&&isCapyFile(childName))drawingsToMove.push(childName);
    else if(childEntry.kind==='directory'&&!childName.startsWith('.'))foldersToMove.push(childName);
    else hasOtherEntries=true;
  }
  for(const childName of drawingsToMove)await galleryMoveFile(srcSub,childName,dstSub,childName,allowSync);
  for(const childName of foldersToMove) {
    const dst=await dstSub.getDirectoryHandle(childName,{create:true});
    if(await galleryMoveStackDrawings(await srcSub.getDirectoryHandle(childName),dst,allowSync)) {
      await srcSub.removeEntry(childName,{recursive:false});
    } else {
      hasOtherEntries=true;
      if(await galleryDirEmpty(dst))await dstSub.removeEntry(childName,{recursive:false});
    }
  }
  return !hasOtherEntries;
}
async function galleryDirEmpty(dir) {
  for await(const _ of dir.entries())return false;
  return true;
}
async function file(name) {
  parts(name);let handle=files.get(name);
  if(!handle) {const [dir,leaf]=await parent(name);handle=await (await dir.getFileHandle(leaf)).createSyncAccessHandle();files.set(name,handle);}
  return handle;
}
function close(name) {const handle=files.get(name);if(handle){files.delete(name);handle.close();}}
function range(offset,length) {
  if(!Number.isSafeInteger(offset)||offset<0||!Number.isSafeInteger(length)||length<0||length>MAX_RANGE_BYTES||!Number.isSafeInteger(offset+length))throw Error('Drawing store range exceeds limit');
}
async function execute(request,owner,accepted) {
  const {operation,metadata:meta={},buffers=[],handles=[]}=request;
  if(operation==='read_source')return sources.read(accepted);
  if(['register_blob','release_source','offer_sources','claim_sources','cancel_sources','adopt_sources'].includes(operation))return sources.execute(request,owner);
  switch(operation) {
    case 'estimate': {
      const {quota,usage}=await navigator.storage.estimate();
      return {epoch:meta.epoch,scope:self.location.origin,available_bytes:Number.isSafeInteger(quota)&&Number.isSafeInteger(usage)&&quota>=usage?quota-usage:null};
    }
    case 'legacy-windows': return legacy.windows();
    case 'legacy-manifest': return legacy.manifest(meta.key);
    case 'legacy-snapshot': return legacy.snapshot(meta.key);
    case 'legacy-range': return {buffers:[await legacy.range(meta.key,meta.resource,meta.offset,meta.length)]};
    case 'remember-handles': return destinations.remember(handles);
    case 'read-handle': return destinations.read(meta.uri);
    case 'forget-handle': return destinations.forget(meta.uri);
    case 'open': {
      const {name,access}=meta;parts(name);
      if(!['read','write','create'].includes(access))throw Error('Invalid drawing store access');
      if(files.has(name)) {if(access==='create')throw Error('Drawing store member already exists');return name;}
      const [dir,leaf]=await parent(name,access==='create');
      if(access==='create') {
        try {await dir.getFileHandle(leaf);throw Error('Drawing store member already exists');}
        catch(error) {if(error.name!=='NotFoundError')throw error;}
      }
      const entry=await dir.getFileHandle(leaf,{create:access==='create'}),handle=await entry.createSyncAccessHandle();
      files.set(name,handle);return name;
    }
    case 'close': {const waiting=sources.after(meta.name);return {deferred:waiting.deferred.then(()=>close(meta.name))};}
    case 'close_tree': {
      parts(meta.name);
      return {deferred:sources.after(meta.name,true).deferred.then(()=>{for(const name of files.keys())if(name.startsWith(`${meta.name}/`))close(name);})};
    }
    case 'len': return (await file(meta.name)).getSize();
    case 'copy_read_at':
    case 'read_at': {
      range(meta.offset,meta.length);const bytes=new Uint8Array(meta.length);
      if((await file(meta.name)).read(bytes,{at:meta.offset})!==bytes.length)throw damaged('Incomplete drawing store read');
      if(meta.crc!==undefined&&meta.crc!==null)verify(bytes,meta.crc);
      return {buffers:[bytes]};
    }
    case 'write_at': {
      const bytes=buffers[0];range(meta.offset,bytes?.byteLength);
      if((await file(meta.name)).write(bytes,{at:meta.offset})!==bytes.byteLength)throw Error('Incomplete drawing store write');return;
    }
    case 'flush': (await file(meta.name)).flush();return;
    case 'list': {
      let dir;try {dir=await directory(meta.name??'');}catch(error){if(error.name==='NotFoundError')return [];throw error;}
      const entries=[];for await(const [name,entry] of dir.entries())entries.push({name,directory:entry.kind==='directory'});
      return entries.sort((a,b)=>a.name<b.name?-1:a.name>b.name?1:0);
    }
    case 'remove': {
      if(sources.held(meta.name))return {deferred:sources.after(meta.name).deferred.then(()=>execute(request,owner))};
      const opened=files.get(meta.name);let bytes=opened?.getSize()??0;close(meta.name);
      try {
        const [dir,leaf]=await parent(meta.name);
        if(!opened)try {bytes=(await (await dir.getFileHandle(leaf)).getFile()).size;}
        catch(error){if(error.name!=='TypeMismatchError')throw error;}
        await dir.removeEntry(leaf);return {scope:self.location.origin,bytes};
      } catch(error){if(error.name!=='NotFoundError')throw error;return {scope:self.location.origin,bytes:0};}
    }
    case 'gallery-probe-dir': {
      const handle=await destinations.read(meta.dir_key);
      if(!handle||handle.kind!=='directory')return {access:'unreachable'};
      const granted=async mode=>typeof handle.queryPermission!=='function'||await handle.queryPermission({mode})==='granted';
      const access=await granted('readwrite')?'ready':await granted('read')?'readonly':'unreachable';
      if(access!=='unreachable')await handle.entries().next();
      return {access};
    }
    case 'gallery-list': {
      const base=await galleryDir('',!meta.dir_key,meta.dir_key??null),entries=[];
      await galleryListTree(base,'',0,entries);
      entries.sort((a,b)=>a.path<b.path?-1:a.path>b.path?1:0);
      return {entries};
    }
    case 'gallery-read': {
      const [dir,leaf]=await galleryParent(meta.path,false,meta.dir_key??null);
      const handle=await dir.getFileHandle(leaf);
      const info=await handle.getFile();
      const bytes=new Uint8Array(await info.arrayBuffer());
      return {buffers:[bytes],size:bytes.byteLength,modified_ms:Math.max(0,Math.trunc(info.lastModified||0))};
    }
    case 'gallery-file': {
      const [dir,leaf]=await galleryParent(meta.path,false,meta.dir_key??null);
      const file=await (await dir.getFileHandle(leaf)).getFile();
      return {file,modified_ms:Math.max(0,Math.trunc(file.lastModified||0))};
    }
    case 'gallery-write': {
      const bytes=buffers[0]??new Uint8Array(0);
      return galleryWriteAtomic(meta.path,bytes,Boolean(meta.no_replace),meta.expected??null,meta.dir_key??null);
    }
    case 'gallery-rename': {
      const dirKey=meta.dir_key??null;
      const [fromDir,fromLeaf]=await galleryParent(meta.from,false,dirKey);
      const [toDir,toLeaf]=await galleryParent(meta.to,true,dirKey);
      const noReplace=meta.no_replace!==false;
      if(noReplace&&await galleryExists(toDir,toLeaf))throw Object.assign(Error('Gallery entry already exists'),{name:'AlreadyExistsError'});
      const kind=await galleryExists(fromDir,fromLeaf);
      if(!kind)throw Object.assign(Error('Gallery entry not found'),{name:'NotFoundError'});
      if(kind==='file') {
        await galleryMoveFile(fromDir,fromLeaf,toDir,toLeaf,!dirKey);
      } else {
        const srcSub=await fromDir.getDirectoryHandle(fromLeaf);
        const dstSub=await toDir.getDirectoryHandle(toLeaf,{create:true});
        const drained=await galleryMoveStackDrawings(srcSub,dstSub,!dirKey);
        if(drained)await fromDir.removeEntry(fromLeaf,{recursive:false});
      }
      return {ok:true};
    }
    case 'gallery-remove': {
      try {
        const [dir,leaf]=await galleryParent(meta.path,false,meta.dir_key??null);
        await dir.removeEntry(leaf,{recursive:Boolean(meta.recursive)});
      } catch(error){if(error.name!=='NotFoundError')throw error;}
      return {ok:true};
    }
    case 'gallery-mkdir': {
      await galleryDir(meta.path,true,meta.dir_key??null);
      return {ok:true};
    }
    case 'thumb-list': {
      const scan=async cleanTmp=>{
        const dir=await thumbRootHandle(),files=[],stale=[];
        for await(const [name,entry] of dir.entries()) {
          if(name.startsWith('.tmp-')) {
            if(cleanTmp)stale.push(name);
            continue;
          }
          if(entry.kind==='file')files.push([name,entry]);
        }
        const runPool=async(items,fn)=>{
          let next=0;
          const worker=async()=>{while(next<items.length){const index=next++;await fn(items[index],index);}};
          await Promise.all(Array.from({length:Math.min(THUMB_LIST_CONCURRENCY,items.length)},worker));
        };
        if(stale.length)await runPool(stale,name=>dir.removeEntry(name).catch(()=>{}));
        const entries=new Array(files.length);
        await runPool(files,async([name,entry],index)=>{
          try {
            const info=await entry.getFile();
            const header=new Uint8Array(await info.slice(0,THUMB_HEADER_BYTES).arrayBuffer());
            entries[index]={name,size:info.size,modified_ms:Math.max(0,Math.trunc(info.lastModified||0)),header:Array.from(header)};
          } catch(error){if(error.name!=='NotFoundError')throw error;}
        });
        return {entries:entries.filter(Boolean)};
      };
      if(typeof navigator?.locks?.request==='function') {
        return navigator.locks.request('capy-thumbnails-write',{mode:'exclusive',ifAvailable:true},lock=>scan(Boolean(lock)));
      }
      return scan(true);
    }
    case 'thumb-read': {
      const leaf=thumbLeaf(meta.name),dir=await thumbRootHandle();
      let handle;
      try {handle=await dir.getFileHandle(leaf);}
      catch(error){if(error.name==='NotFoundError')return {found:false};throw error;}
      const info=await handle.getFile();
      if(meta.max_bytes!=null&&info.size>meta.max_bytes)return {found:true,oversized:true};
      const bytes=new Uint8Array(await info.arrayBuffer());
      return {found:true,buffers:[bytes]};
    }
    case 'thumb-write': {
      const leaf=thumbLeaf(meta.name),bytes=buffers[0]??new Uint8Array(0);
      const write=async()=>{
        const dir=await thumbRootHandle();
        await writeOpfsAtomic(dir,leaf,bytes);
        const info=await (await dir.getFileHandle(leaf)).getFile();
        return {modified_ms:Math.max(0,Math.trunc(info.lastModified||Date.now()))};
      };
      if(typeof navigator?.locks?.request==='function') {
        return navigator.locks.request('capy-thumbnails-write',{mode:'shared'},write);
      }
      return write();
    }
    case 'thumb-remove': {
      const leaf=thumbLeaf(meta.name),dir=await thumbRootHandle();
      try {await dir.removeEntry(leaf);}
      catch(error){if(error.name!=='NotFoundError')throw error;}
      return {ok:true};
    }
    case 'thumb-touch': {
      const leaf=thumbLeaf(meta.name),dir=await thumbRootHandle();
      let handle;
      try {handle=await dir.getFileHandle(leaf);}
      catch(error){if(error.name==='NotFoundError')return {ok:false};throw error;}
      if(typeof handle.createSyncAccessHandle==='function') {
        const sync=await handle.createSyncAccessHandle();
        try {
          if(sync.getSize()>0) {
            const first=new Uint8Array(1);
            if(sync.read(first,{at:0})===1){sync.write(first,{at:0});sync.flush();}
          }
        } finally {sync.close();}
      }
      return {ok:true};
    }
    case 'read_heads': {
      let dir; try {dir=await directory('drawings',false);} catch(e){if(e.name==='NotFoundError')return {entries:[]};throw e;}
      const skip=new Set(Array.isArray(meta.skip)?meta.skip:[]),dirs=[];
      for await(const [key,entry] of dir.entries()) if(entry.kind==='directory'&&!skip.has(key)) dirs.push([key,entry]);
      const has=async(sub,name)=>{try{await sub.getFileHandle(name);return true;}catch(e){if(e.name==='NotFoundError'||e.name==='TypeMismatchError')return false;throw e;}};
      const entries=new Array(dirs.length);let next=0;
      const run=async()=>{while(next<dirs.length){const i=next++,[key,sub]=dirs[i];try{
        if(await has(sub,'.retired')){let empty=true;for await(const [n] of sub.entries()) if(n!=='.retired'&&n!=='.lock'){empty=false;break;}
          entries[i]={key,empty_retired:empty,retiring:!empty,head0:null,head1:null,legacy:null};continue;}
        if(await has(sub,'.retiring')){entries[i]={key,empty_retired:false,retiring:true,head0:null,head1:null,legacy:null};continue;}
        const head0=await readSmall(sub,'head.0',meta.slot_bytes),head1=await readSmall(sub,'head.1',meta.slot_bytes);
        entries[i]={key,empty_retired:false,retiring:false,head0,head1,legacy:head0===null||head1===null?await readSmall(sub,'head.json',meta.legacy_bytes):null};
      }catch{}}};
      await Promise.all(Array.from({length:Math.min(THUMB_LIST_CONCURRENCY,dirs.length)},run));
      return {entries:entries.filter(Boolean)};
    }
    case 'read_metadata': {
      const dir=await directory(meta.name),head0=await readSmall(dir,'head.0',meta.slot_bytes),head1=await readSmall(dir,'head.1',meta.slot_bytes);
      const set_aside=await readSmall(dir,'.damaged',0)!==null,generations=[];
      if(head0||head1) {
        const folder=await dir.getDirectoryHandle('generations');
        for await(const [name] of folder.entries())generations.push({name,bytes:await readSmall(folder,name,meta.generation_bytes)??new Uint8Array(0)});
      }
      return {head0,head1,set_aside,generations};
    }
    default: throw Error('Unknown drawing store operation');
  }
}
function schedule() {
  if(scheduled||active||(!reads.length&&!writes.length))return;
  scheduled=true;channel.port2.postMessage(null);
}
function disconnect(id) {
  const port=ports.get(id);sources.disconnect(id);
  try {port?.postMessage({fatal:'Drawing storage connection closed'});}catch{}
  port?.close();ports.delete(id);
}
function reply(item,result,error) {
  const message=error?{id:item.id,error:String(error.message??error),errorName:error.name}:{id:item.id,result};
  try {item.port.postMessage(message,(result?.buffers??[]).map(bytes=>bytes.buffer));}catch{if(item.owner!=='page')disconnect(item.owner);}
}
async function drain() {
  scheduled=false;if(active)return;
  const item=reads.shift()??writes.shift();if(!item)return;active=true;
  try {
    if(item.owner!=='page'&&!ports.has(item.owner)&&!item.accepted)throw Error('Drawing storage connection closed');
    const result=await execute(item.request,item.owner,item.accepted);
    if(result?.deferred)result.deferred.then(value=>reply(item,value),error=>reply(item,undefined,error));
    else reply(item,result);
  }catch(error){reply(item,undefined,error);}
  finally {item.accepted?.release();active=false;schedule();}
}
function enqueue(data,port,owner) {
  try {
    const operation=data.request?.operation,accepted=sources.accept(data.request,owner);
    const priority=operation==='read_source'||operation==='read_at'||operation==='read_heads'||operation==='read_metadata'||operation==='len'||operation==='gallery-list'||operation==='gallery-read'||operation==='gallery-file'||operation==='thumb-list'||operation==='thumb-read'||operation?.startsWith('legacy-')||(operation==='open'&&data.request.metadata?.access==='read');
    (priority?reads:writes).push({...data,port,owner,accepted});schedule();
  }catch(error){reply({...data,port},undefined,error);}
}
self.onmessage=({data})=> {
  if(data.connect) {
    const {id,port}=data.connect;if(ports.has(id))throw Error('Duplicate storage connection');
    ports.set(id,port);port.onmessage=({data})=>enqueue(data,port,id);port.onmessageerror=()=>disconnect(id);port.start();return;
  }
  if(data.disconnect) {
    disconnect(data.disconnect);return;
  }
  enqueue(data,self,'page');
};
